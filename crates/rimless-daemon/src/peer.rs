use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(target_os = "macos")]
use rimless_driver::{
    start_multitouch_gestures, MultitouchHandle, MultitouchOutputMode,
};
use rimless_driver::{
    install_cursor_panic_hook, monotonic_now_ms, restore_local_cursor, start_capture_with_safety,
    CaptureHandle, CaptureSafety, CapturedEvent, InputInjector,
};
use rimless_net::{
    spawn_coalesced_sender, ClipboardSync, CoalesceConfig, PeerInfo, PeerSession, TransportKind,
    DEFAULT_MAX_CLIPBOARD_BYTES,
};
use rimless_pipeline::{KeyRuleConfig, ScrollProfile};
use rimless_proto::{ControlFrame, Edge, InputEvent, TrackpadGesture};
use rimless_topology::{CanvasPointMm, DisplayGraph, SeamAlign};
use tokio::sync::{mpsc, Mutex, Notify};

use crate::config::{DaemonConfig, GestureMode, PeerDirection, SafetyConfig};
use crate::ipc::{
    DaemonStatusSnapshot, IpcCommand, IpcRequest, IpcResponse, RemotePeerSummary,
};
use crate::kvm::{KvmAction, KvmEngine};

/// Reason a live peer session ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionOutcome {
    PeerDisconnected,
    UserShutdown,
}

/// Options controlling a live encrypted Rimless peer session.
#[derive(Debug, Clone)]
pub struct PeerRuntimeOptions {
    pub config_path: PathBuf,
    pub key_fingerprint: String,
    pub daemon_started_at: Instant,
    pub enable_kvm: bool,
    pub enable_clipboard: bool,
    pub clipboard_poll_interval: Duration,
    pub remote_side: Edge,
    pub remote_align: SeamAlign,
    pub direction: PeerDirection,
    pub gesture_mode: GestureMode,
    pub safety: SafetyConfig,
    pub auto_release_secs: u64,
    pub key_rules: KeyRuleConfig,
    pub mouse_wheel_scroll: ScrollProfile,
    pub trackpad_scroll: ScrollProfile,
    pub display_overrides: HashMap<(String, String), CanvasPointMm>,
}

/// Builds local [`PeerInfo`] from persisted config identity and live EDID displays.
pub fn build_local_peer_info(cfg: &DaemonConfig) -> PeerInfo {
    let displays = rimless_driver::enumerate_displays().unwrap_or_default();
    PeerInfo {
        host_id: cfg.host_id.clone(),
        host_name: cfg.host_name.clone(),
        os: PeerInfo::current_os(),
        displays,
    }
}

/// Runs a live encrypted peer session (bidirectional KVM input capture/injection, 5-layer safety,
/// adaptive heartbeat, local IPC control, foreground app sync, and text+PNG clipboard sync)
/// until disconnect, IPC shutdown, or Ctrl+C.
pub async fn run_peer_session(
    session: PeerSession,
    opts: PeerRuntimeOptions,
    ipc_rx: &mut mpsc::Receiver<IpcCommand>,
) -> SessionOutcome {
    install_cursor_panic_hook();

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
        "Noise_XX session established (SAS: {}, session_id: 0x{:08x}, local displays: {}, remote displays: {})",
        session.noise.sas_code(),
        session.noise.session_id(),
        session.local_info.displays.len(),
        session.remote_info.displays.len(),
    );

    let watchdog_ms = match session.transport {
        TransportKind::Ip => opts.safety.heartbeat_timeout_ip_ms,
        // Ensure AWDL watchdog tolerates real Wi-Fi TDM channel-switch jitter even if an older
        // config.json still persisted the earlier 600ms value.
        #[cfg(target_os = "macos")]
        TransportKind::Awdl => opts.safety.heartbeat_timeout_awdl_ms.max(1_500),
    };

    // Build unified physical-millimeter display topology.
    let mut graph = DisplayGraph::build_adjacent_layout_aligned(
        &session.local_info.host_id,
        &session.local_info.displays,
        &session.remote_info.host_id,
        &session.remote_info.displays,
        opts.remote_side,
        opts.remote_align,
        &opts.display_overrides,
    );
    graph.dead_corner_mm = opts.safety.dead_corner_mm;

    for node in graph.displays() {
        let (x0, x1, y0, y1) = node.bounds_mm();
        let role = if node.host_id == session.local_info.host_id {
            "local"
        } else {
            "remote"
        };
        println!(
            "  Canvas [{role}] {} [{}]: mm=({:.1}..{:.1}, {:.1}..{:.1}) logical={}x{}@({},{})",
            node.name,
            node.display_id,
            x0,
            x1,
            y0,
            y1,
            node.logical_rect.width,
            node.logical_rect.height,
            node.logical_rect.x,
            node.logical_rect.y,
        );
    }

    let mut injector: Option<InputInjector> = None;
    let swallowing = Arc::new(AtomicBool::new(false));
    let safety = CaptureSafety::new(Arc::clone(&swallowing));
    if let Some(primary) = session
        .local_info
        .displays
        .iter()
        .find(|d| d.primary)
        .or_else(|| session.local_info.displays.first())
    {
        let ax = primary.logical_rect.x + (primary.logical_rect.width as i32) / 2;
        let ay = primary.logical_rect.y + (primary.logical_rect.height as i32) / 2;
        safety.set_cursor_anchor(ax, ay);
    }
    let mut _capture_handle: Option<CaptureHandle> = None;
    #[cfg(target_os = "macos")]
    let mut _multitouch_handle: Option<MultitouchHandle> = None;
    let (cap_async_tx, mut cap_async_rx) = mpsc::channel::<CapturedEvent>(1024);
    let (mt_async_tx, mut mt_async_rx) = mpsc::channel::<TrackpadGesture>(256);

    if opts.enable_kvm {
        match InputInjector::new() {
            Ok(mut inj) => {
                let bounds = session
                    .local_info
                    .displays
                    .iter()
                    .map(|d| d.logical_rect)
                    .collect();
                inj.set_display_bounds(bounds);
                injector = Some(inj);
            }
            Err(err) => {
                eprintln!("KVM injector initialization failed ({err}); continuing without injection.");
            }
        }

        let (cap_sync_tx, cap_sync_rx) = crossbeam_channel::bounded::<CapturedEvent>(1024);
        match start_capture_with_safety(cap_sync_tx, safety.clone()) {
            Ok(handle) => {
                _capture_handle = Some(handle);
                tokio::task::spawn_blocking(move || {
                    while let Ok(ev) = cap_sync_rx.recv() {
                        if cap_async_tx.blocking_send(ev).is_err() {
                            break;
                        }
                    }
                });
                let auto_rel_msg = if opts.auto_release_secs > 0 {
                    format!(", auto-release: {}s", opts.auto_release_secs)
                } else {
                    String::new()
                };
                println!(
                    "KVM active: direction={:?}, gestures={:?}, edge_push={:.0}px, speed_norm={}, remote_side={:?}, watchdog={}ms{}",
                    opts.direction,
                    opts.gesture_mode,
                    opts.safety.edge_push_px,
                    opts.safety.normalize_pointer_speed,
                    opts.remote_side,
                    watchdog_ms,
                    auto_rel_msg
                );
                println!(
                    "Hotkeys: switch_host=Ctrl+Option+Tab | cursor_lock=Ctrl+Option+L | emergency_escape=Ctrl+Option+Esc or 3x Esc"
                );
            }
            Err(err) => {
                eprintln!(
                    "KVM capture unavailable ({err}). On macOS, grant Accessibility permission in System Settings -> Privacy & Security -> Accessibility (continuing in receive/clipboard mode)."
                );
            }
        }

        #[cfg(target_os = "macos")]
        if opts.gesture_mode != GestureMode::Off {
            let mt_mode = match opts.gesture_mode {
                GestureMode::MultitouchDock => MultitouchOutputMode::ContinuousDockSwipe,
                GestureMode::Multitouch | GestureMode::Off => MultitouchOutputMode::DiscreteShortcut,
            };
            let (mt_sync_tx, mt_sync_rx) = crossbeam_channel::bounded::<TrackpadGesture>(256);
            match start_multitouch_gestures(
                mt_sync_tx,
                mt_mode,
                Arc::clone(&safety.multitouch_active),
            ) {
                Ok(handle) => {
                    _multitouch_handle = Some(handle);
                    tokio::task::spawn_blocking(move || {
                        while let Ok(g) = mt_sync_rx.recv() {
                            if mt_async_tx.blocking_send(g).is_err() {
                                break;
                            }
                        }
                    });
                    println!(
                        "Multitouch 3-finger engine active ({:?}); local gestures stay 100% native and remote gestures forward seamlessly.",
                        opts.gesture_mode
                    );
                }
                Err(err) => {
                    tracing::warn!(%err, "MultitouchSupport 3-finger listener unavailable");
                }
            }
        } else {
            drop(mt_async_tx);
        }
        #[cfg(not(target_os = "macos"))]
        drop(mt_async_tx);
    } else {
        drop(mt_async_tx);
        println!("KVM input capture disabled (--no-kvm); running heartbeat & clipboard only.");
    }

    let mut engine = KvmEngine::new(
        session.local_info.host_id.clone(),
        session.remote_info.host_id.clone(),
        session.local_info.os,
        session.remote_info.os,
        opts.direction,
        opts.gesture_mode,
        graph,
        opts.safety.shake_to_recall,
        opts.safety.edge_push_px,
        opts.safety.normalize_pointer_speed,
        opts.key_rules.clone(),
        opts.mouse_wheel_scroll,
        opts.trackpad_scroll,
    );

    let (tx_frames, mut rx_frames) = mpsc::channel::<ControlFrame>(256);
    let (udp_out_tx, udp_out_rx) = mpsc::channel::<InputEvent>(2048);

    let mut tcp_writer = session.tcp_writer;
    let mut tcp_reader = session.tcp_reader;
    let mut udp_receiver = session.udp_receiver;
    let udp_sender_metrics = session.udp_sender.clone();
    let local_info_meta = session.local_info.clone();
    let remote_info_meta = session.remote_info.clone();
    let sas_code_meta = session.noise.sas_code();
    let transport_label = session.transport.to_string();
    let interface_meta = session.interface_name.clone();

    let udp_rx_dgrams = Arc::new(AtomicU64::new(0));
    let udp_rx_replay_drops = Arc::new(AtomicU64::new(0));
    let udp_rx_auth_failures = Arc::new(AtomicU64::new(0));

    // 1ms coalesced encrypted UDP sender across both IP and AWDL (matches 120Hz ProMotion).
    let coalesce_window = Duration::from_micros(1_000);
    let udp_sender_task = spawn_coalesced_sender(
        session.udp_sender,
        udp_out_rx,
        CoalesceConfig {
            window: coalesce_window,
            flush_on_discrete: true,
            ..Default::default()
        },
    );

    let clipboard_sync = Arc::new(Mutex::new(ClipboardSync::new(DEFAULT_MAX_CLIPBOARD_BYTES)));
    if opts.enable_clipboard {
        if let Ok(Ok(Some(initial))) =
            tokio::task::spawn_blocking(rimless_driver::get_clipboard_text).await
        {
            clipboard_sync.lock().await.seed_initial(&initial);
        }
        if let Ok(Ok(Some(initial_png))) =
            tokio::task::spawn_blocking(rimless_driver::get_clipboard_image_png).await
        {
            clipboard_sync.lock().await.seed_initial_image(&initial_png);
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

    // 1b. Dedicated inbound TCP reader task (CRITICAL: TcpControlReader::recv is NOT cancel-safe,
    // so it must never be polled directly inside tokio::select!; forwarding through mpsc makes it
    // 100% cancel-safe under high-frequency local mouse events and timers).
    let (tcp_in_tx, mut tcp_in_rx) =
        mpsc::channel::<rimless_net::Result<Option<ControlFrame>>>(128);
    let tcp_reader_task = tokio::spawn(async move {
        loop {
            let res = tcp_reader.recv().await;
            let done = matches!(res, Ok(None) | Err(_));
            if tcp_in_tx.send(res).await.is_err() || done {
                break;
            }
        }
    });

    // 1c. Dedicated inbound UDP datagram task (cancel-safe mpsc feed + atomic stats snapshot).
    let (udp_in_tx, mut udp_in_rx) = mpsc::channel::<rimless_proto::InputDatagram>(512);
    let rx_dgrams_ctr = Arc::clone(&udp_rx_dgrams);
    let rx_replay_ctr = Arc::clone(&udp_rx_replay_drops);
    let rx_auth_ctr = Arc::clone(&udp_rx_auth_failures);
    let udp_reader_task = tokio::spawn(async move {
        while let Ok((dgram, _from)) = udp_receiver.recv_datagram().await {
            let st = udp_receiver.stats();
            rx_dgrams_ctr.store(st.datagrams_received, Ordering::Relaxed);
            rx_replay_ctr.store(st.replay_drops, Ordering::Relaxed);
            rx_auth_ctr.store(st.auth_failures, Ordering::Relaxed);
            if udp_in_tx.send(dgram).await.is_err() {
                break;
            }
        }
    });

    // 2. Adaptive heartbeat task (wakes immediately via Notify when entering remote control)
    let hb_tx = tx_frames.clone();
    let hb_swallowing = Arc::clone(&swallowing);
    let hb_notify = Arc::new(Notify::new());
    let hb_notify_rx = Arc::clone(&hb_notify);
    let active_hb = Duration::from_millis(opts.safety.active_heartbeat_ms.max(50));
    let idle_hb = Duration::from_millis(opts.safety.idle_heartbeat_ms.max(250));
    let heartbeat_task = tokio::spawn(async move {
        loop {
            let step = if hb_swallowing.load(Ordering::Acquire) {
                active_hb
            } else {
                idle_hb
            };
            tokio::select! {
                _ = tokio::time::sleep(step) => {}
                _ = hb_notify_rx.notified() => {}
            }
            let ts = now_micros();
            if hb_tx.send(ControlFrame::Ping(ts)).await.is_err() {
                break;
            }
        }
    });

    // 3. Foreground app change emitter (only needed for cross-OS Cmd<->Ctrl translation)
    let fg_task = if opts.enable_kvm && session.local_info.os != session.remote_info.os {
        let fg_tx = tx_frames.clone();
        Some(tokio::spawn(async move {
            let mut last_app: Option<String> = None;
            let mut ticker = tokio::time::interval(Duration::from_millis(250));
            loop {
                ticker.tick().await;
                let current = tokio::task::spawn_blocking(rimless_driver::foreground_app)
                    .await
                    .ok()
                    .flatten();
                if current != last_app {
                    last_app = current.clone();
                    if let Some(app_id) = current {
                        if fg_tx
                            .send(ControlFrame::ForegroundAppChanged { app_id })
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                }
            }
        }))
    } else {
        None
    };

    // 4. Optional local text + PNG image clipboard watcher task (uses changeCount when available)
    let clip_task = if opts.enable_clipboard {
        let clip_tx = tx_frames.clone();
        let clip_state = Arc::clone(&clipboard_sync);
        let interval = opts.clipboard_poll_interval.max(Duration::from_millis(100));
        Some(tokio::spawn(async move {
            let mut last_change_count = rimless_driver::clipboard_change_count();
            let mut ticker = tokio::time::interval(interval);
            loop {
                ticker.tick().await;
                let current_cc = rimless_driver::clipboard_change_count();
                if current_cc.is_some() && current_cc == last_change_count {
                    continue;
                }
                last_change_count = current_cc;

                let maybe_text =
                    tokio::task::spawn_blocking(rimless_driver::get_clipboard_text).await;
                if let Ok(Ok(Some(text))) = maybe_text {
                    let outbound = clip_state.lock().await.on_local_change(&text);
                    if let Some(frame) = outbound {
                        tracing::info!(bytes = text.len(), "syncing local clipboard text to peer");
                        if clip_tx.send(frame).await.is_err() {
                            break;
                        }
                        continue;
                    }
                }

                let maybe_png =
                    tokio::task::spawn_blocking(rimless_driver::get_clipboard_image_png).await;
                if let Ok(Ok(Some(png))) = maybe_png {
                    let chunks = clip_state.lock().await.on_local_image_png(&png);
                    if let Some(frames) = chunks {
                        println!(
                            "Syncing clipboard PNG image ({} KB in {} chunks)...",
                            png.len().div_ceil(1024),
                            frames.len()
                        );
                        for frame in frames {
                            if clip_tx.send(frame).await.is_err() {
                                return;
                            }
                        }
                    }
                }
            }
        }))
    } else {
        None
    };

    let mut safety_ticker = tokio::time::interval(Duration::from_millis(50));
    let mut last_gesture_dgram_seq: u64 = 0;
    let mut last_heartbeat_rtt_us: Option<u64> = None;
    let ctrl_c = tokio::signal::ctrl_c();
    tokio::pin!(ctrl_c);

    let outcome = loop {
        tokio::select! {
            biased;
            _ = &mut ctrl_c => {
                println!("Shutting down session...");
                break SessionOutcome::UserShutdown;
            }
            maybe_ipc = ipc_rx.recv() => {
                if let Some(cmd) = maybe_ipc {
                    let now = monotonic_now_ms();
                    let build_snapshot = |eng: &KvmEngine, rtt_us: Option<u64>| DaemonStatusSnapshot {
                        version: env!("CARGO_PKG_VERSION").to_owned(),
                        host_id: local_info_meta.host_id.clone(),
                        host_name: local_info_meta.host_name.clone(),
                        os: local_info_meta.os,
                        fingerprint: opts.key_fingerprint.clone(),
                        accessibility_trusted: rimless_driver::is_accessibility_trusted(),
                        connected: true,
                        remote_peer: Some(RemotePeerSummary {
                            host_id: remote_info_meta.host_id.clone(),
                            host_name: remote_info_meta.host_name.clone(),
                            os: remote_info_meta.os,
                            sas_code: sas_code_meta.clone(),
                        }),
                        transport: Some(transport_label.clone()),
                        interface_name: interface_meta.clone(),
                        control_state: eng.state_label().to_owned(),
                        cursor_locked: eng.cursor_locked(),
                        gesture_mode: opts.gesture_mode,
                        direction: opts.direction,
                        edge_push_px: eng.edge_push_px(),
                        normalize_pointer_speed: opts.safety.normalize_pointer_speed,
                        last_heartbeat_rtt_us: rtt_us,
                        udp_datagrams_sent: udp_sender_metrics.stats().datagrams_sent,
                        udp_datagrams_received: udp_rx_dgrams.load(Ordering::Relaxed),
                        udp_replay_drops: udp_rx_replay_drops.load(Ordering::Relaxed),
                        udp_auth_failures: udp_rx_auth_failures.load(Ordering::Relaxed),
                        displays: eng.graph().displays().to_vec(),
                        uptime_secs: opts.daemon_started_at.elapsed().as_secs(),
                    };

                    match cmd.request {
                        IpcRequest::Status => {
                            let snap = build_snapshot(&engine, last_heartbeat_rtt_us);
                            let _ = cmd.reply.send(IpcResponse::Ok {
                                snapshot: Some(Box::new(snap)),
                                message: None,
                            });
                        }
                        IpcRequest::SwitchHost => {
                            let actions = engine.trigger_instant_switch(None, now);
                            execute_actions(
                                actions,
                                &safety,
                                &hb_notify,
                                watchdog_ms,
                                opts.auto_release_secs,
                                &mut injector,
                                &tx_frames,
                                &udp_out_tx,
                                &mut cap_async_rx,
                                &mut udp_in_rx,
                            ).await;
                            let snap = build_snapshot(&engine, last_heartbeat_rtt_us);
                            let _ = cmd.reply.send(IpcResponse::Ok {
                                snapshot: Some(Box::new(snap)),
                                message: Some(format!("control_state={}", engine.state_label())),
                            });
                        }
                        IpcRequest::SetCursorLock { locked } => {
                            let actions = engine.set_cursor_lock(locked);
                            execute_actions(
                                actions,
                                &safety,
                                &hb_notify,
                                watchdog_ms,
                                opts.auto_release_secs,
                                &mut injector,
                                &tx_frames,
                                &udp_out_tx,
                                &mut cap_async_rx,
                                &mut udp_in_rx,
                            ).await;
                            let snap = build_snapshot(&engine, last_heartbeat_rtt_us);
                            let _ = cmd.reply.send(IpcResponse::Ok {
                                snapshot: Some(Box::new(snap)),
                                message: Some(format!("cursor_locked={}", engine.cursor_locked())),
                            });
                        }
                        IpcRequest::SetDisplayOrigin { host_id, display_id, origin_mm } => {
                            if engine.update_display_origin(&host_id, &display_id, origin_mm) {
                                // Persist remote display override cleanly to config.json.
                                if host_id == remote_info_meta.host_id {
                                    if let Ok(mut disk_cfg) = DaemonConfig::load_or_create(&opts.config_path, None) {
                                        if let Some(peer_cfg) = disk_cfg.trusted_peers.get_mut(&host_id) {
                                            peer_cfg.display_origins_mm.insert(display_id.clone(), origin_mm);
                                            let _ = disk_cfg.save(&opts.config_path);
                                        }
                                    }
                                }
                                let snap = build_snapshot(&engine, last_heartbeat_rtt_us);
                                let _ = cmd.reply.send(IpcResponse::Ok {
                                    snapshot: Some(Box::new(snap)),
                                    message: Some(format!("updated {host_id}/{display_id} origin")),
                                });
                            } else {
                                let _ = cmd.reply.send(IpcResponse::Error {
                                    message: format!("display {host_id}/{display_id} not found"),
                                });
                            }
                        }
                        IpcRequest::SetEdgePushPx { px } => {
                            engine.set_edge_push_px(px);
                            if let Ok(mut disk_cfg) = DaemonConfig::load_or_create(&opts.config_path, None) {
                                disk_cfg.safety.edge_push_px = px.max(0.0);
                                let _ = disk_cfg.save(&opts.config_path);
                            }
                            let snap = build_snapshot(&engine, last_heartbeat_rtt_us);
                            let _ = cmd.reply.send(IpcResponse::Ok {
                                snapshot: Some(Box::new(snap)),
                                message: Some(format!("edge_push_px={:.1}", engine.edge_push_px())),
                            });
                        }
                        IpcRequest::Shutdown => {
                            let _ = cmd.reply.send(IpcResponse::Ok {
                                snapshot: None,
                                message: Some("shutting down daemon".into()),
                            });
                            println!("Shutdown requested via local IPC.");
                            break SessionOutcome::UserShutdown;
                        }
                    }
                }
            }
            _ = safety_ticker.tick() => {
                let now = monotonic_now_ms();
                let fired = safety.enforce_deadlines_at(now) || safety.take_emergency_triggered();
                if fired && engine.is_sending() {
                    println!("Safety guard disengaged remote control; restored local cursor.");
                    let actions = engine.on_emergency_or_disconnect(now);
                    execute_actions(
                        actions,
                        &safety,
                        &hb_notify,
                        watchdog_ms,
                        opts.auto_release_secs,
                        &mut injector,
                        &tx_frames,
                        &udp_out_tx,
                        &mut cap_async_rx,
                        &mut udp_in_rx,
                    ).await;
                }
            }
            maybe_mt = mt_async_rx.recv(), if opts.enable_kvm && opts.gesture_mode != GestureMode::Off => {
                let Some(gesture) = maybe_mt else {
                    continue;
                };
                let actions = engine.on_multitouch_gesture(gesture);
                execute_actions(
                    actions,
                    &safety,
                    &hb_notify,
                    watchdog_ms,
                    opts.auto_release_secs,
                    &mut injector,
                    &tx_frames,
                    &udp_out_tx,
                    &mut cap_async_rx,
                    &mut udp_in_rx,
                ).await;
            }
            maybe_cap = cap_async_rx.recv(), if opts.enable_kvm => {
                let Some(captured) = maybe_cap else {
                    continue;
                };
                let now = monotonic_now_ms();
                if safety.take_emergency_triggered() && engine.is_sending() {
                    println!("Emergency escape triggered; restored local cursor.");
                    let actions = engine.on_emergency_or_disconnect(now);
                    execute_actions(
                        actions,
                        &safety,
                        &hb_notify,
                        watchdog_ms,
                        opts.auto_release_secs,
                        &mut injector,
                        &tx_frames,
                        &udp_out_tx,
                        &mut cap_async_rx,
                        &mut udp_in_rx,
                    ).await;
                    continue;
                }
                let actions = engine.on_local_captured(captured, now);
                execute_actions(
                    actions,
                    &safety,
                    &hb_notify,
                    watchdog_ms,
                    opts.auto_release_secs,
                    &mut injector,
                    &tx_frames,
                    &udp_out_tx,
                    &mut cap_async_rx,
                    &mut udp_in_rx,
                ).await;
            }
            maybe_dgram = udp_in_rx.recv() => {
                let Some(dgram) = maybe_dgram else {
                    continue;
                };
                let now = monotonic_now_ms();
                let dgram_seq = dgram.seq;
                for ev in dgram.events {
                    // Enforce strict monotonic ordering for continuous DockSwipe progress frames
                    // so minor Wi-Fi UDP reordering never snaps the animation backwards.
                    if let InputEvent::TrackpadGesture(TrackpadGesture::DockSwipeProgress {
                        phase,
                        ..
                    }) = ev
                    {
                        if phase == rimless_proto::GesturePhase::Changed
                            && dgram_seq < last_gesture_dgram_seq
                        {
                            continue;
                        }
                        if dgram_seq > last_gesture_dgram_seq {
                            last_gesture_dgram_seq = dgram_seq;
                        }
                    }
                    let move_delta = match ev {
                        InputEvent::MouseMoveRel { dx, dy } => Some((dx, dy)),
                        _ => None,
                    };
                    let actions = engine.on_remote_udp_event(ev);
                    execute_actions(
                        actions,
                        &safety,
                        &hb_notify,
                        watchdog_ms,
                        opts.auto_release_secs,
                        &mut injector,
                        &tx_frames,
                        &udp_out_tx,
                        &mut cap_async_rx,
                        &mut udp_in_rx,
                    ).await;

                    if let (Some((dx, dy)), Some(inj)) = (move_delta, injector.as_ref()) {
                        let return_actions =
                            engine.check_receiving_return_edge(dx, dy, inj.cursor_pos(), now);
                        execute_actions(
                            return_actions,
                            &safety,
                            &hb_notify,
                            watchdog_ms,
                            opts.auto_release_secs,
                            &mut injector,
                            &tx_frames,
                            &udp_out_tx,
                            &mut cap_async_rx,
                            &mut udp_in_rx,
                        ).await;
                    }
                }
            }
            maybe_tcp = tcp_in_rx.recv() => {
                match maybe_tcp {
                    Some(Ok(Some(frame))) => {
                        let now = monotonic_now_ms();
                        match frame {
                            ControlFrame::Ping(ts) => {
                                safety.refresh_health();
                                let _ = tx_frames.send(ControlFrame::Pong(ts)).await;
                            }
                            ControlFrame::Pong(ts) => {
                                safety.refresh_health();
                                let rtt_us = now_micros().saturating_sub(ts);
                                last_heartbeat_rtt_us = Some(rtt_us);
                                tracing::debug!(rtt_us, "received heartbeat pong");
                            }
                            ControlFrame::ClipboardText(text) => {
                                handle_remote_clipboard(text, &clipboard_sync, opts.enable_clipboard).await;
                            }
                            ControlFrame::ClipboardImageChunk {
                                transfer_id,
                                chunk_index,
                                total_chunks,
                                mime,
                                data,
                            } => {
                                handle_remote_clipboard_image_chunk(
                                    transfer_id,
                                    chunk_index,
                                    total_chunks,
                                    &mime,
                                    &data,
                                    &clipboard_sync,
                                    opts.enable_clipboard,
                                )
                                .await;
                            }
                            kvm_frame => {
                                let actions = engine.on_remote_control(kvm_frame, now);
                                execute_actions(
                                    actions,
                                    &safety,
                                    &hb_notify,
                                    watchdog_ms,
                                    opts.auto_release_secs,
                                    &mut injector,
                                    &tx_frames,
                                    &udp_out_tx,
                                    &mut cap_async_rx,
                                    &mut udp_in_rx,
                                ).await;
                            }
                        }
                    }
                    Some(Ok(None)) | None => {
                        println!("Peer closed TCP control connection.");
                        break SessionOutcome::PeerDisconnected;
                    }
                    Some(Err(err)) => {
                        eprintln!("TCP control error: {err}");
                        break SessionOutcome::PeerDisconnected;
                    }
                }
            }
        }
    };

    // Unconditional cleanup: disengage swallowing, restore local cursor, release all held inputs,
    // and bound teardown so Ctrl+C always exits cleanly within <150ms and closes all sockets.
    let cleanup_actions = engine.on_emergency_or_disconnect(monotonic_now_ms());
    execute_actions(
        cleanup_actions,
        &safety,
        &hb_notify,
        watchdog_ms,
        0,
        &mut injector,
        &tx_frames,
        &udp_out_tx,
        &mut cap_async_rx,
        &mut udp_in_rx,
    )
    .await;
    safety.swallowing.store(false, Ordering::SeqCst);
    safety.close_gesture_channel();
    restore_local_cursor();
    drop(_capture_handle);
    #[cfg(target_os = "macos")]
    drop(_multitouch_handle);

    heartbeat_task.abort();
    tcp_reader_task.abort();
    udp_reader_task.abort();
    if let Some(t) = fg_task {
        t.abort();
    }
    if let Some(t) = clip_task {
        t.abort();
    }
    drop(udp_out_tx);
    let mut udp_sender_task = udp_sender_task;
    if tokio::time::timeout(Duration::from_millis(150), &mut udp_sender_task)
        .await
        .is_err()
    {
        udp_sender_task.abort();
    }
    drop(tx_frames);
    let mut writer_task = writer_task;
    if tokio::time::timeout(Duration::from_millis(150), &mut writer_task)
        .await
        .is_err()
    {
        writer_task.abort();
    }

    outcome
}

#[allow(clippy::too_many_arguments)]
async fn execute_actions(
    actions: Vec<KvmAction>,
    safety: &CaptureSafety,
    hb_notify: &Notify,
    watchdog_ms: u64,
    auto_release_secs: u64,
    injector: &mut Option<InputInjector>,
    tx_frames: &mpsc::Sender<ControlFrame>,
    udp_out_tx: &mpsc::Sender<InputEvent>,
    cap_async_rx: &mut mpsc::Receiver<CapturedEvent>,
    udp_in_rx: &mut mpsc::Receiver<rimless_proto::InputDatagram>,
) {
    for action in actions {
        match action {
            KvmAction::EnterRemoteSwallowing { anchor, from, to } => {
                safety.set_cursor_anchor(anchor.0, anchor.1);
                safety.set_watchdog_timeout_ms(watchdog_ms);
                safety.arm_auto_release(auto_release_secs);
                safety.swallowing.store(true, Ordering::SeqCst);
                hb_notify.notify_one();
                rimless_driver::hide_cursor();
                safety.mark_warp();
                rimless_driver::warp_cursor(anchor.0, anchor.1);
                // Drain pre-crossing queued local moves so old edge momentum doesn't distort remote entry.
                while cap_async_rx.try_recv().is_ok() {}
                println!(
                    "-> Control handed to remote: local ({}, {}) -> remote ({}, {})",
                    from.0, from.1, to.0, to.1
                );
            }
            KvmAction::ExitRemoteSwallowing { warp_to } => {
                safety.swallowing.store(false, Ordering::SeqCst);
                safety.set_watchdog_timeout_ms(0);
                safety.disarm_auto_release();
                restore_local_cursor();
                if let Some((x, y)) = warp_to {
                    safety.mark_warp();
                    rimless_driver::warp_cursor(x, y);
                    if let Some(inj) = injector.as_mut() {
                        inj.set_cursor_pos(x, y);
                        let _ = inj.inject(InputEvent::MouseMoveAbs { x, y });
                    }
                    println!("<- Control returned to local host at ({x}, {y})");
                } else {
                    println!("<- Control returned to local host");
                }
                while cap_async_rx.try_recv().is_ok() {}
            }
            KvmAction::WarpLocalCursor(x, y) => {
                // Drop any stale UDP packets from before this `Enter` so entry placement is exact.
                while udp_in_rx.try_recv().is_ok() {}
                rimless_driver::ensure_cursor_visible();
                safety.mark_warp();
                rimless_driver::warp_cursor(x, y);
                if let Some(inj) = injector.as_mut() {
                    inj.set_cursor_pos(x, y);
                    let _ = inj.inject(InputEvent::MouseMoveAbs { x, y });
                }
                println!("<- Receiving control from remote peer at ({x}, {y})");
            }
            KvmAction::HideInactiveCursor => {
                rimless_driver::hide_inactive_cursor();
            }
            KvmAction::EnsureLocalCursorVisible => {
                rimless_driver::ensure_cursor_visible();
            }
            KvmAction::NotifyCursorLockChanged(locked) => {
                if locked {
                    println!("Cursor LOCKED to local host (edge crossing paused; press Ctrl+Option+L to unlock)");
                } else {
                    println!("Cursor UNLOCKED (edge crossing active)");
                }
            }
            KvmAction::ResetLocalInjectorModifiers => {
                if let Some(inj) = injector.as_mut() {
                    inj.reset_modifiers();
                }
            }
            KvmAction::SendControl(frame) => {
                let _ = tx_frames.send(frame).await;
            }
            KvmAction::SendUdpInput(ev) => {
                let _ = udp_out_tx.try_send(ev);
            }
            KvmAction::InjectLocalInput(ev) => {
                if let Some(inj) = injector.as_mut() {
                    if let Err(err) = inj.inject(ev) {
                        tracing::debug!(%err, "failed to inject remote input event");
                    }
                }
            }
            KvmAction::InjectRawMacOsGesture(bytes) => {
                if let Some(inj) = injector.as_mut() {
                    if let Err(err) = inj.inject_macos_raw_gesture(&bytes) {
                        tracing::debug!(%err, "failed to inject raw macOS gesture");
                    }
                }
            }
        }
    }
}

async fn handle_remote_clipboard(
    text: String,
    clipboard_sync: &Arc<Mutex<ClipboardSync>>,
    enable_clipboard: bool,
) {
    if !enable_clipboard {
        return;
    }
    let maybe_apply = clipboard_sync.lock().await.on_remote_text(&text);
    if let Some(to_apply) = maybe_apply {
        let len = to_apply.len();
        match tokio::task::spawn_blocking(move || rimless_driver::set_clipboard_text(&to_apply))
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

async fn handle_remote_clipboard_image_chunk(
    transfer_id: u32,
    chunk_index: u32,
    total_chunks: u32,
    mime: &str,
    data: &[u8],
    clipboard_sync: &Arc<Mutex<ClipboardSync>>,
    enable_clipboard: bool,
) {
    if !enable_clipboard {
        return;
    }
    let maybe_png = clipboard_sync.lock().await.on_remote_image_chunk(
        transfer_id,
        chunk_index,
        total_chunks,
        mime,
        data,
    );
    if let Some(png) = maybe_png {
        let kb = png.len().div_ceil(1024);
        match tokio::task::spawn_blocking(move || rimless_driver::set_clipboard_image_png(&png))
            .await
        {
            Ok(Ok(())) => {
                println!("Applied remote clipboard PNG image ({kb} KB)");
            }
            Ok(Err(err)) => {
                tracing::warn!(%err, "failed to write remote clipboard PNG");
            }
            Err(err) => {
                tracing::warn!(%err, "clipboard PNG write task failed");
            }
        }
    }
}

fn now_micros() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros() as u64)
        .unwrap_or(0)
}
