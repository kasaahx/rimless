use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rimless_net::{ClipboardSync, PeerInfo, PeerSession, DEFAULT_MAX_CLIPBOARD_BYTES};
use rimless_proto::ControlFrame;
use tokio::sync::{mpsc, Mutex};

const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(2);

/// Options controlling a live Phase 2 encrypted peer session.
#[derive(Debug, Clone)]
pub struct PeerRuntimeOptions {
    pub enable_clipboard: bool,
    pub clipboard_poll_interval: Duration,
}

/// Builds local [`PeerInfo`] from detected host displays and hostname.
pub fn build_local_peer_info(host_name: Option<String>) -> PeerInfo {
    let resolved_name = host_name.unwrap_or_else(default_host_name);
    let host_id = format!("{}-{:08x}", sanitize_id(&resolved_name), std::process::id());
    let displays = rimless_driver::enumerate_displays().unwrap_or_default();
    PeerInfo {
        host_id,
        host_name: resolved_name,
        os: PeerInfo::current_os(),
        displays,
    }
}

pub fn default_host_name() -> String {
    std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_else(|_| "rimless-host".into())
}

fn sanitize_id(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('-');
    if trimmed.is_empty() {
        "host".into()
    } else {
        trimmed.chars().take(24).collect()
    }
}

/// Runs a live encrypted peer session (heartbeat, bidirectional plain-text clipboard sync,
/// TCP control dispatch, and UDP input reception) until the peer disconnects or Ctrl+C fires.
pub async fn run_peer_session(session: PeerSession, opts: PeerRuntimeOptions) {
    let iface_label = session
        .interface_name
        .as_deref()
        .map(|i| format!(" ({i})"))
        .unwrap_or_default();
    println!(
        "Connected to '{}' [{}] ({:?}) via {}{} TCP {} / UDP {}",
        session.remote_info.host_name,
        session.remote_info.host_id,
        session.remote_info.os,
        session.transport,
        iface_label,
        session.peer_tcp_addr,
        session.peer_udp_addr,
    );
    println!(
        "Noise_XX session established (SAS: {}, session_id: 0x{:08x}, remote displays: {})",
        session.noise.sas_code(),
        session.noise.session_id(),
        session.remote_info.displays.len()
    );

    let (tx_frames, mut rx_frames) = mpsc::channel::<ControlFrame>(128);
    let mut tcp_writer = session.tcp_writer;
    let mut tcp_reader = session.tcp_reader;
    let mut udp_receiver = session.udp_receiver;

    let clipboard_sync = Arc::new(Mutex::new(ClipboardSync::new(DEFAULT_MAX_CLIPBOARD_BYTES)));
    if opts.enable_clipboard {
        if let Ok(Ok(Some(initial))) =
            tokio::task::spawn_blocking(rimless_driver::get_clipboard_text).await
        {
            clipboard_sync.lock().await.seed_initial(&initial);
        }
    }

    // 1. Outbound TCP writer task
    let writer_task = tokio::spawn(async move {
        while let Some(frame) = rx_frames.recv().await {
            if let Err(err) = tcp_writer.send(&frame).await {
                tracing::warn!(%err, "TCP control write failed");
                break;
            }
        }
    });

    // 2. Periodic Ping heartbeat task
    let hb_tx = tx_frames.clone();
    let heartbeat_task = tokio::spawn(async move {
        let mut ticker = tokio::time::interval(HEARTBEAT_INTERVAL);
        ticker.tick().await;
        loop {
            ticker.tick().await;
            let ts = now_micros();
            if hb_tx.send(ControlFrame::Ping(ts)).await.is_err() {
                break;
            }
        }
    });

    // 3. Optional local plain-text clipboard watcher task
    let clip_task = if opts.enable_clipboard {
        let clip_tx = tx_frames.clone();
        let clip_state = Arc::clone(&clipboard_sync);
        let interval = opts.clipboard_poll_interval.max(Duration::from_millis(100));
        Some(tokio::spawn(async move {
            let mut ticker = tokio::time::interval(interval);
            loop {
                ticker.tick().await;
                let current =
                    match tokio::task::spawn_blocking(rimless_driver::get_clipboard_text).await {
                        Ok(Ok(Some(text))) => text,
                        Ok(Ok(None)) => continue,
                        Ok(Err(err)) => {
                            tracing::debug!(%err, "clipboard poll failed");
                            continue;
                        }
                        Err(_) => break,
                    };
                let outbound = clip_state.lock().await.on_local_change(&current);
                if let Some(frame) = outbound {
                    tracing::info!(bytes = current.len(), "syncing local clipboard to peer");
                    if clip_tx.send(frame).await.is_err() {
                        break;
                    }
                }
            }
        }))
    } else {
        None
    };

    // 4. UDP input receiver task
    let udp_task = tokio::spawn(async move {
        while let Ok((dgram, from)) = udp_receiver.recv_datagram().await {
            tracing::debug!(
                seq = dgram.seq,
                events = dgram.events.len(),
                %from,
                "received encrypted UDP input datagram"
            );
        }
        udp_receiver.stats()
    });

    // 5. Inbound TCP control loop + Ctrl+C shutdown
    let ctrl_c = tokio::signal::ctrl_c();
    tokio::pin!(ctrl_c);

    loop {
        tokio::select! {
            _ = &mut ctrl_c => {
                println!("Shutting down session...");
                break;
            }
            res = tcp_reader.recv() => {
                match res {
                    Ok(Some(frame)) => {
                        handle_control_frame(frame, &tx_frames, &clipboard_sync, opts.enable_clipboard).await;
                    }
                    Ok(None) => {
                        println!("Peer closed TCP control connection.");
                        break;
                    }
                    Err(err) => {
                        eprintln!("TCP control error: {err}");
                        break;
                    }
                }
            }
        }
    }

    heartbeat_task.abort();
    if let Some(t) = clip_task {
        t.abort();
    }
    udp_task.abort();
    drop(tx_frames);
    let _ = writer_task.await;
}

async fn handle_control_frame(
    frame: ControlFrame,
    tx_frames: &mpsc::Sender<ControlFrame>,
    clipboard_sync: &Arc<Mutex<ClipboardSync>>,
    enable_clipboard: bool,
) {
    match frame {
        ControlFrame::Ping(ts) => {
            let _ = tx_frames.send(ControlFrame::Pong(ts)).await;
        }
        ControlFrame::Pong(ts) => {
            let rtt_us = now_micros().saturating_sub(ts);
            tracing::debug!(rtt_us, "received heartbeat pong");
        }
        ControlFrame::ClipboardText(text) => {
            if !enable_clipboard {
                return;
            }
            let maybe_apply = clipboard_sync.lock().await.on_remote_text(&text);
            if let Some(to_apply) = maybe_apply {
                let len = to_apply.len();
                match tokio::task::spawn_blocking(move || {
                    rimless_driver::set_clipboard_text(&to_apply)
                })
                .await
                {
                    Ok(Ok(())) => {
                        tracing::info!(bytes = len, "applied remote plain-text clipboard");
                    }
                    Ok(Err(err)) => {
                        tracing::warn!(%err, "failed to write remote clipboard text");
                    }
                    Err(err) => {
                        tracing::warn!(%err, "clipboard write task failed");
                    }
                }
            }
        }
        other => {
            tracing::info!(?other, "received control frame");
        }
    }
}

fn now_micros() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros() as u64)
        .unwrap_or(0)
}
