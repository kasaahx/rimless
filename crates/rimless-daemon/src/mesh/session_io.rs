//! Per-connection control and input tasks.
use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn spawn_peer_io(
    conn_gen: u64,
    initiated_locally: bool,
    first_time_pairing: bool,
    session: AdmitSessionParts,
    direction: PeerDirection,
    watchdog_ms: u64,
    swallowing: Arc<AtomicBool>,
    hb_notify: Arc<Notify>,
    inbound_tx: mpsc::Sender<PeerInbound>,
) -> ActivePeer {
    let core = session.core;
    let host_id = core.remote_info.host_id.clone();
    let remote_info = core.remote_info;
    let protocol_version = core.protocol_version;
    let capabilities = core.capabilities;
    let sas_code = core.noise.sas_code();
    let transport = core.transport;
    let interface_name = core.interface_name;
    let remote_addr =
        (!core.peer_tcp_addr.ip().is_unspecified()).then(|| core.peer_tcp_addr.to_string());
    #[cfg(all(target_os = "macos", feature = "awdl"))]
    let awdl_udp_listener = core._awdl_udp_listener;

    let (tcp_tx, mut tcp_rx) = mpsc::channel::<ControlFrame>(2048);
    let (file_tx, mut file_rx) = mpsc::channel::<ControlFrame>(8);
    let stalled = Arc::new(Notify::new());
    let writer_stalled = stalled.clone();
    let writer_events = inbound_tx.clone();
    let writer_host = host_id.clone();
    let (udp_out_tx, udp_out_rx) = mpsc::channel::<InputEvent>(2048);
    let udp_sender_metrics = core.udp_sender.clone();
    let mut tcp_writer = core.tcp_writer;
    let mut tcp_reader_source = session.tcp_reader;
    let mut udp_receiver = core.udp_receiver;
    let buffered_task_abort = match &tcp_reader_source {
        TcpReaderSource::Buffered { task, .. } => Some(task.abort_handle()),
        TcpReaderSource::Direct(_) => None,
    };

    let rx_dgrams = Arc::new(AtomicU64::new(0));
    let rx_replay_drops = Arc::new(AtomicU64::new(0));
    let rx_auth_failures = Arc::new(AtomicU64::new(0));

    let writer_task = tokio::spawn(async move {
        let write = async {
            let mut pending = None;
            let mut coalescer = InputCoalescer::new(CoalesceConfig {
                window: Duration::from_micros(TCP_FALLBACK_COALESCE_US),
                max_events_per_datagram: 64,
                max_datagram_bytes: 4096,
                flush_on_discrete: true,
            });
            let mut ready_batches = Vec::new();
            loop {
                let first = match pending.take() {
                    Some(f) => f,
                    None => tokio::select! {
                        biased;
                        frame = tcp_rx.recv() => match frame { Some(frame) => frame, None => break },
                        Some(frame) = file_rx.recv() => frame,
                    },
                };
                match first {
                    ControlFrame::InputBatch(batch) => {
                        let mut last_seq = batch.seq;
                        let deadline = tokio::time::Instant::now()
                            + Duration::from_micros(TCP_FALLBACK_COALESCE_US);
                        for ev in batch.events {
                            coalescer.push(ev, &mut ready_batches);
                        }
                        while ready_batches.is_empty()
                            && !coalescer.is_empty()
                            && tokio::time::Instant::now() < deadline
                        {
                            match tokio::time::timeout_at(deadline, tcp_rx.recv()).await {
                                Ok(Some(ControlFrame::InputBatch(next))) => {
                                    last_seq = next.seq;
                                    for ev in next.events {
                                        coalescer.push(ev, &mut ready_batches);
                                    }
                                }
                                Ok(Some(other)) => {
                                    pending = Some(other);
                                    break;
                                }
                                _ => break,
                            }
                        }
                        if let Some(rest) = coalescer.flush() {
                            ready_batches.push(rest);
                        }
                        for events in ready_batches.drain(..) {
                            let frame = ControlFrame::InputBatch(InputDatagram {
                                seq: last_seq,
                                events,
                            });
                            if let Err(err) = tcp_writer.send(&frame).await {
                                return err.to_string();
                            }
                        }
                    }
                    frame => {
                        if let Err(err) = tcp_writer.send(&frame).await {
                            return err.to_string();
                        }
                    }
                }
            }
            "control queue closed".to_owned()
        };
        let reason = tokio::select! {
            biased;
            _ = writer_stalled.notified() => "control queue saturated".to_owned(),
            reason = write => reason,
        };
        drop(tcp_writer);
        let _ = writer_events
            .send(PeerInbound::Disconnected {
                host_id: writer_host,
                conn_gen,
                reason,
            })
            .await;
    });

    let tcp_in_tx = inbound_tx.clone();
    let hid_tcp = host_id.clone();
    let d_ctr_tcp = Arc::clone(&rx_dgrams);
    let file_chunk_permits = Arc::new(Semaphore::new(FILE_READ_WINDOW_CHUNKS));
    let tcp_reader_task = tokio::spawn(async move {
        loop {
            let next_res = match &mut tcp_reader_source {
                TcpReaderSource::Direct(reader) => reader.recv().await,
                TcpReaderSource::Buffered { rx, .. } => match rx.recv().await {
                    Some(res) => res,
                    None => Ok(None),
                },
            };
            match next_res {
                Ok(Some(ControlFrame::InputBatch(dgram))) => {
                    d_ctr_tcp.fetch_add(1, Ordering::Relaxed);
                    if tcp_in_tx
                        .send(PeerInbound::InputBatch {
                            host_id: hid_tcp.clone(),
                            conn_gen,
                            dgram,
                        })
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                Ok(Some(ControlFrame::FileTransferChunk {
                    transfer_id,
                    offset,
                    data,
                })) => {
                    let Ok(permit) = file_chunk_permits.clone().acquire_owned().await else {
                        break;
                    };
                    if tcp_in_tx
                        .send(PeerInbound::FileChunk {
                            host_id: hid_tcp.clone(),
                            conn_gen,
                            transfer_id,
                            offset,
                            data,
                            permit,
                        })
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                Ok(Some(frame)) => {
                    if tcp_in_tx
                        .send(PeerInbound::TcpFrame {
                            host_id: hid_tcp.clone(),
                            conn_gen,
                            frame,
                        })
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                Ok(None) => {
                    let _ = tcp_in_tx
                        .send(PeerInbound::Disconnected {
                            host_id: hid_tcp,
                            conn_gen,
                            reason: "clean EOF".into(),
                        })
                        .await;
                    break;
                }
                Err(err) => {
                    let _ = tcp_in_tx
                        .send(PeerInbound::Disconnected {
                            host_id: hid_tcp,
                            conn_gen,
                            reason: err.to_string(),
                        })
                        .await;
                    break;
                }
            }
        }
    });

    let udp_in_tx = inbound_tx;
    let hid_udp = host_id;
    let d_ctr = Arc::clone(&rx_dgrams);
    let r_ctr = Arc::clone(&rx_replay_drops);
    let a_ctr = Arc::clone(&rx_auth_failures);
    let udp_reader_task = tokio::spawn(async move {
        loop {
            match udp_receiver.recv_datagram().await {
                Ok((dgram, _)) => {
                    // Key/button transitions are legal only on the ordered TCP stream.
                    if dgram.events.iter().any(input_event_is_reliable) {
                        continue;
                    }
                    let st = udp_receiver.stats();
                    d_ctr.fetch_add(1, Ordering::Relaxed);
                    r_ctr.store(st.replay_drops, Ordering::Relaxed);
                    a_ctr.store(st.auth_failures, Ordering::Relaxed);
                    if udp_in_tx
                        .send(PeerInbound::InputBatch {
                            host_id: hid_udp.clone(),
                            conn_gen,
                            dgram,
                        })
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                Err(err) => {
                    eprintln!("[Mesh] UDP receiver for '{hid_udp}' stopped: {err}");
                    break;
                }
            }
        }
    });

    let mut tasks = vec![
        writer_task.abort_handle(),
        tcp_reader_task.abort_handle(),
        udp_reader_task.abort_handle(),
    ];
    if let Some(bg_abort) = buffered_task_abort {
        tasks.push(bg_abort);
    }
    let motion = if core.udp_tx_ready {
        tasks.push(
            spawn_coalesced_sender(core.udp_sender, udp_out_rx, CoalesceConfig::default())
                .abort_handle(),
        );
        Some(udp_out_tx)
    } else {
        None
    };
    let output = PeerOutput {
        control: tcp_tx.clone(),
        motion,
        stalled,
        seq: AtomicU64::new(1),
    };

    let hb_tx = tcp_tx.clone();
    let active_hb = Duration::from_millis(crate::config::ACTIVE_HEARTBEAT_MS);
    let idle_hb = Duration::from_millis(crate::config::IDLE_HEARTBEAT_MS);
    let hb_task = tokio::spawn(async move {
        loop {
            let step = if swallowing.load(Ordering::Acquire) {
                active_hb
            } else {
                idle_hb
            };
            tokio::select! {
                _ = tokio::time::sleep(step) => {}
                _ = hb_notify.notified() => {}
            }
            if hb_tx.send(ControlFrame::Ping(now_micros())).await.is_err() {
                break;
            }
        }
    });

    tasks.push(hb_task.abort_handle());
    ActivePeer {
        conn_gen,
        initiated_locally,
        remote_info,
        protocol_version,
        capabilities,
        sas_code,
        transport,
        interface_name,
        remote_addr,
        direction,
        watchdog_ms,
        tcp_tx,
        output,
        file_tx,
        udp_sender_metrics,
        rx_dgrams,
        rx_replay_drops,
        rx_auth_failures,
        last_rtt_us: None,
        last_rx_ms: monotonic_now_ms(),
        admitted_at: Instant::now(),
        first_time_pairing,
        awaiting_remote_approval: initiated_locally && first_time_pairing,
        remote_paused: false,
        received_any_frame: false,
        #[cfg(all(target_os = "macos", feature = "awdl"))]
        _awdl_udp_listener: awdl_udp_listener,
        tasks,
    }
}
