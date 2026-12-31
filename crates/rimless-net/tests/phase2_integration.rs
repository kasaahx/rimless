use std::time::Duration;

use rimless_net::{
    accept_peer, connect_peer, discover_peers, run_loopback_bench, spawn_coalesced_sender,
    BenchConfig, ClipboardSync, CoalesceConfig, MdnsAdvertiser, NetError, PairingAuth,
    PeerAdvertisement, PeerInfo, StaticKeypair, TcpControlConfig, TcpControlListener,
};
#[cfg(all(target_os = "macos", feature = "awdl"))]
use rimless_net::{
    accept_peer_awdl, connect_peer_awdl_addr, discover_awdl_peers, run_awdl_loopback_bench,
    AwdlControlListener, RawSockAddr, TransportKind,
};
use rimless_proto::{
    ControlFrame, DisplayDescriptor, GesturePhase, InputDatagram, InputEvent, KeyCode, KeyState,
    LogicalRect, MouseButton, OsKind, PhysicalKey, PhysicalSizeMm, ProtoError, ScrollDelta,
    ScrollSource, SwipeAxis, TrackpadGesture,
};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;
use tokio::sync::mpsc;

#[tokio::test]
async fn end_to_end_encrypted_clipboard_and_coalesced_udp_session() {
    let srv_kp = StaticKeypair::generate().unwrap();
    let cli_kp = StaticKeypair::generate().unwrap();
    let auth = PairingAuth::from_code("849-201");

    let listener = TcpControlListener::bind(
        "127.0.0.1:0",
        srv_kp,
        auth.clone(),
        TcpControlConfig::default(),
    )
    .await
    .unwrap();
    let addr = listener.local_addr().unwrap();

    let srv_info = PeerInfo {
        host_id: "windows-pc".into(),
        host_name: "Windows Gaming PC".into(),
        os: OsKind::Windows,
        displays: vec![],
    };
    let cli_info = PeerInfo {
        host_id: "macos-laptop".into(),
        host_name: "MacBook Pro".into(),
        os: OsKind::MacOS,
        displays: vec![],
    };

    let srv_task = tokio::spawn(async move { accept_peer(&listener, srv_info).await.unwrap() });
    let mut client = connect_peer(addr, &cli_kp, &auth, &TcpControlConfig::default(), cli_info)
        .await
        .unwrap();
    let mut server = srv_task.await.unwrap();

    assert_eq!(client.noise.sas_code(), server.noise.sas_code());

    // 1. Bidirectional plain-text clipboard sync with multi-chunk UTF-8 payload & echo suppression
    let mut cli_clip = ClipboardSync::default();
    let mut srv_clip = ClipboardSync::default();

    let unicode_payload = "Rimless 跨端剪贴板同步测试 — café 🚀\n".repeat(3_500);
    assert!(unicode_payload.len() > 120_000);

    let out_frame = cli_clip.on_local_change(&unicode_payload).unwrap();
    client.tcp_writer.send(&out_frame).await.unwrap();

    let recv_frame = server.tcp_reader.recv().await.unwrap().unwrap();
    let ControlFrame::ClipboardText(text) = recv_frame else {
        panic!("expected ClipboardText frame");
    };
    let applied = srv_clip.on_remote_text(&text).unwrap();
    assert_eq!(applied, unicode_payload);
    // Re-observing applied text locally on server must NOT echo back.
    assert!(srv_clip.on_local_change(&applied).is_none());

    // Server copies a new reply -> client receives it cleanly.
    let reply_frame = srv_clip.on_local_change("reply from windows").unwrap();
    server.tcp_writer.send(&reply_frame).await.unwrap();
    let cli_recv = client.tcp_reader.recv().await.unwrap().unwrap();
    assert_eq!(
        cli_recv,
        ControlFrame::ClipboardText("reply from windows".into())
    );
    if let ControlFrame::ClipboardText(t) = cli_recv {
        assert_eq!(
            cli_clip.on_remote_text(&t).as_deref(),
            Some("reply from windows")
        );
        assert!(cli_clip.on_local_change("reply from windows").is_none());
    }

    // 2. Coalesced high-polling-rate UDP stream
    let (tx, rx) = mpsc::channel(512);
    let sender_task = spawn_coalesced_sender(
        client.udp_sender.clone(),
        rx,
        CoalesceConfig {
            window: Duration::from_millis(2),
            flush_on_discrete: true,
            ..Default::default()
        },
    );

    // Send 40 moves, 1 click, 20 trackpad scroll events, 1 key release
    for _ in 0..40 {
        tx.send(InputEvent::MouseMoveRel { dx: 1.0, dy: 0.5 })
            .await
            .unwrap();
    }
    tx.send(InputEvent::MouseButton {
        button: MouseButton::Left,
        state: KeyState::Pressed,
    })
    .await
    .unwrap();
    for _ in 0..20 {
        tx.send(InputEvent::Scroll {
            source: ScrollSource::Trackpad,
            delta: ScrollDelta::Pixel { dx: 0.0, dy: -1.5 },
        })
        .await
        .unwrap();
    }
    tx.send(InputEvent::Key {
        key: PhysicalKey::Code(KeyCode::Escape),
        state: KeyState::Released,
    })
    .await
    .unwrap();
    drop(tx);

    let cstats = sender_task.await.unwrap().unwrap();
    assert_eq!(cstats.events_in, 62);
    assert!(cstats.events_per_datagram() > 1.0);

    let mut sum_dx = 0.0f32;
    let mut sum_scroll_dy = 0.0f32;
    let mut saw_click = false;
    let mut saw_escape = false;
    while !saw_escape {
        let (dgram, _) =
            tokio::time::timeout(Duration::from_secs(2), server.udp_receiver.recv_datagram())
                .await
                .unwrap()
                .unwrap();
        for ev in dgram.events {
            match ev {
                InputEvent::MouseMoveRel { dx, .. } => sum_dx += dx,
                InputEvent::MouseButton {
                    button: MouseButton::Left,
                    state: KeyState::Pressed,
                } => saw_click = true,
                InputEvent::Scroll {
                    source: ScrollSource::Trackpad,
                    delta: ScrollDelta::Pixel { dy, .. },
                } => sum_scroll_dy += dy,
                InputEvent::Key {
                    key: PhysicalKey::Code(KeyCode::Escape),
                    state: KeyState::Released,
                } => saw_escape = true,
                _ => {}
            }
        }
    }

    assert!(saw_click);
    assert!((sum_dx - 40.0).abs() < 1e-3);
    assert!((sum_scroll_dy - (-30.0)).abs() < 1e-3);
    assert_eq!(server.udp_receiver.stats().auth_failures, 0);
    assert_eq!(server.udp_receiver.stats().replay_drops, 0);
}

#[tokio::test]
async fn tcp_listener_rejects_bad_protocol_magic_and_version() {
    let srv_kp = StaticKeypair::generate().unwrap();
    let listener = TcpControlListener::bind(
        "127.0.0.1:0",
        srv_kp,
        PairingAuth::from_code("123456"),
        TcpControlConfig::default(),
    )
    .await
    .unwrap();
    let addr = listener.local_addr().unwrap();

    // Bad magic
    let mut raw = TcpStream::connect(addr).await.unwrap();
    raw.write_all(b"NOPE\x00\x01").await.unwrap();
    let err = listener.accept().await.err().unwrap();
    assert!(matches!(err, NetError::Proto(ProtoError::InvalidMagic)));

    // Unsupported version
    let mut raw2 = TcpStream::connect(addr).await.unwrap();
    raw2.write_all(b"RMLS\x00\x63").await.unwrap();
    let err2 = listener.accept().await.err().unwrap();
    assert!(matches!(
        err2,
        NetError::Proto(ProtoError::UnsupportedVersion(99))
    ));
}

#[tokio::test]
async fn mdns_advertise_and_discover_local_service() {
    let unique_id = format!("rimless-test-{}", std::process::id());
    let ad =
        PeerAdvertisement::new(&unique_id, "TestMac", OsKind::MacOS, 24899).with_udp_port(24900);

    let Ok(advertiser) = MdnsAdvertiser::register(&ad) else {
        // Multicast sockets may be unavailable in restricted CI sandboxes.
        return;
    };

    let peers = discover_peers(Duration::from_millis(1200), None)
        .await
        .unwrap();
    advertiser.shutdown().unwrap();

    if let Some(found) = peers.iter().find(|p| p.host_id == unique_id) {
        assert_eq!(found.host_name, "TestMac");
        assert_eq!(found.os, OsKind::MacOS);
        assert_eq!(found.tcp_port, 24899);
        assert_eq!(found.udp_port, Some(24900));
    }
}

#[tokio::test]
async fn loopback_bench_produces_complete_metrics() {
    let report = run_loopback_bench(BenchConfig {
        auth: PairingAuth::from_code("555555"),
        tcp_pings: 15,
        clipboard_kb: 64,
        udp_latency_probes: 15,
        udp_events: 300,
        udp_rate_hz: 0,
        coalesce_us: 300,
    })
    .await
    .unwrap();

    let formatted = report.to_string();
    assert!(formatted.contains("Noise_XX Handshake"));
    assert!(formatted.contains("UDP Coalescing"));
    assert_eq!(report.clipboard_bytes, 64 * 1024);
    assert_eq!(report.udp_auth_failures, 0);
    assert_eq!(report.udp_replay_drops, 0);
}

#[cfg(all(target_os = "macos", feature = "awdl"))]
#[tokio::test]
async fn awdl_bonjour_advertise_discover_and_connect_session() {
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};

    let srv_kp = StaticKeypair::generate().unwrap();
    let cli_kp = StaticKeypair::generate().unwrap();
    let auth = PairingAuth::from_code("618-033");
    let unique_svc = format!("rimless-awdl-test-{}", std::process::id());

    let srv_info = PeerInfo {
        host_id: format!("mac-srv-{}", std::process::id()),
        host_name: "AWDL Test Server".into(),
        os: OsKind::MacOS,
        displays: vec![],
    };
    let cli_info = PeerInfo {
        host_id: format!("mac-cli-{}", std::process::id()),
        host_name: "AWDL Test Client".into(),
        os: OsKind::MacOS,
        displays: vec![],
    };

    let listener = AwdlControlListener::bind(
        0,
        Some(&unique_svc),
        &srv_info,
        srv_kp,
        auth.clone(),
        TcpControlConfig::default(),
    )
    .await
    .unwrap();
    let port = listener.local_port();

    // 1. Verify Bonjour P2P browser discovers the advertised service and decodes TXT metadata.
    let peers = discover_awdl_peers(Duration::from_millis(1500), None)
        .await
        .unwrap();
    if let Some(found) = peers.iter().find(|p| p.service_name == unique_svc) {
        assert_eq!(found.host_id.as_deref(), Some(srv_info.host_id.as_str()));
        assert_eq!(found.host_name.as_deref(), Some("AWDL Test Server"));
        assert_eq!(found.os, Some(OsKind::MacOS));
        assert!(!found.interfaces.is_empty());
    }

    // 2. Establish a full Noise_XX + bidirectional P2P UDP session over Network.framework
    // using loopback address (non-loopback inbound connections on unsigned test binaries may
    // be blocked by macOS Application Firewall / Local Network Privacy in headless test runs).
    let srv_task =
        tokio::spawn(async move { accept_peer_awdl(&listener, srv_info).await.unwrap() });
    let target =
        RawSockAddr::from_socket_addr(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port));
    let mut client = connect_peer_awdl_addr(
        &target,
        &cli_kp,
        &auth,
        &TcpControlConfig::default(),
        cli_info,
    )
    .await
    .unwrap();
    let mut server = srv_task.await.unwrap();

    assert_eq!(client.transport, TransportKind::Awdl);
    assert_eq!(client.noise.sas_code(), server.noise.sas_code());

    // Encrypted TCP clipboard roundtrip
    let payload = "AWDL P2P 剪贴板测试 🚀\n".repeat(2_000);
    client
        .tcp_writer
        .send(&ControlFrame::ClipboardText(payload.clone()))
        .await
        .unwrap();
    assert_eq!(
        server.tcp_reader.recv().await.unwrap(),
        Some(ControlFrame::ClipboardText(payload))
    );

    // Bidirectional encrypted UDP input roundtrip
    client
        .udp_sender
        .send_events(vec![InputEvent::MouseMoveRel { dx: 9.0, dy: -4.5 }])
        .await
        .unwrap();
    let (dgram, _) =
        tokio::time::timeout(Duration::from_secs(2), server.udp_receiver.recv_datagram())
            .await
            .unwrap()
            .unwrap();
    assert_eq!(
        dgram.events,
        vec![InputEvent::MouseMoveRel { dx: 9.0, dy: -4.5 }]
    );

    server
        .udp_sender
        .send_events(vec![InputEvent::Key {
            key: PhysicalKey::Code(KeyCode::KeyA),
            state: KeyState::Pressed,
        }])
        .await
        .unwrap();
    let (reply, _) =
        tokio::time::timeout(Duration::from_secs(2), client.udp_receiver.recv_datagram())
            .await
            .unwrap()
            .unwrap();
    assert_eq!(
        reply.events,
        vec![InputEvent::Key {
            key: PhysicalKey::Code(KeyCode::KeyA),
            state: KeyState::Pressed,
        }]
    );
}

#[cfg(all(target_os = "macos", feature = "awdl"))]
#[tokio::test]
async fn awdl_loopback_bench_produces_complete_metrics() {
    let report = run_awdl_loopback_bench(BenchConfig {
        auth: PairingAuth::from_code("987654"),
        tcp_pings: 15,
        clipboard_kb: 64,
        udp_latency_probes: 15,
        udp_events: 300,
        udp_rate_hz: 0,
        coalesce_us: 300,
    })
    .await
    .unwrap();

    let formatted = report.to_string();
    assert!(formatted.contains("Transport          : awdl"));
    assert!(formatted.contains("Noise_XX Handshake"));
    assert_eq!(report.transport, TransportKind::Awdl);
    assert_eq!(report.clipboard_bytes, 64 * 1024);
    assert_eq!(report.udp_auth_failures, 0);
    assert_eq!(report.udp_replay_drops, 0);
}

/// Optional dual-machine live probe (`--ignored`) that connects to a real remote `rimless`
/// daemon (`RIMLESS_LIVE_PEER=ip:port`, `RIMLESS_LIVE_PAIR=<temporary-code>`), sends real encrypted
/// `ControlFrame::DisplaysChanged` plug & unplug frames, and verifies `ControlEnter` entry
/// coordinates adapt to the hot-plugged resolution.
#[tokio::test]
#[ignore = "requires a live remote rimless daemon specified via RIMLESS_LIVE_PEER"]
async fn live_peer_displays_changed_hotplug() {
    let addr = std::env::var("RIMLESS_LIVE_PEER").expect("set RIMLESS_LIVE_PEER=<ip:port>");
    let pair =
        std::env::var("RIMLESS_LIVE_PAIR").expect("set RIMLESS_LIVE_PAIR on an isolated test pair");
    let kp = StaticKeypair::generate().unwrap();
    let initial = DisplayDescriptor {
        display_id: "hotplug-1".into(),
        name: "Mac Initial".into(),
        primary: true,
        logical_rect: LogicalRect {
            x: 0,
            y: 0,
            width: 1728,
            height: 1117,
        },
        dpi_scale: 2.0,
        physical_mm: PhysicalSizeMm {
            width_mm: 344.0,
            height_mm: 222.0,
        },
    };
    let local_info = PeerInfo {
        host_id: "hotplug-probe-mac".into(),
        host_name: "HotplugProbe".into(),
        os: OsKind::MacOS,
        displays: vec![initial.clone()],
    };
    let mut sess = connect_peer(
        &addr,
        &kp,
        &PairingAuth::from_code(&pair),
        &TcpControlConfig::default(),
        local_info,
    )
    .await
    .expect("connect to live peer");

    // Keep-alive reader / state reporter coordinated via marker file if requested
    let stage_file = std::env::var("RIMLESS_HOTPLUG_STAGE").ok();
    let wait_stage = |expected: &str| {
        if let Some(ref path) = stage_file {
            for _ in 0..100 {
                if std::fs::read_to_string(path)
                    .map(|s| s.trim() == expected)
                    .unwrap_or(false)
                {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    };
    let write_ack = |ack: &str| {
        if let Some(ref path) = stage_file {
            let _ = std::fs::write(format!("{path}.ack"), ack);
        }
    };

    write_ack("connected");
    wait_stage("send_plug");

    // Stage 1: Hot-plug resolution/DPI change + 2nd external display
    let resized = DisplayDescriptor {
        display_id: "hotplug-1".into(),
        name: "Mac 5K Scaled".into(),
        primary: true,
        logical_rect: LogicalRect {
            x: 0,
            y: 0,
            width: 2560,
            height: 1440,
        },
        dpi_scale: 2.0,
        physical_mm: PhysicalSizeMm {
            width_mm: 527.0,
            height_mm: 296.0,
        },
    };
    let second = DisplayDescriptor {
        display_id: "hotplug-2".into(),
        name: "Studio External".into(),
        primary: false,
        logical_rect: LogicalRect {
            x: 2560,
            y: 0,
            width: 1920,
            height: 1080,
        },
        dpi_scale: 1.0,
        physical_mm: PhysicalSizeMm {
            width_mm: 476.0,
            height_mm: 268.0,
        },
    };
    sess.tcp_writer
        .send(&ControlFrame::DisplaysChanged {
            displays: vec![resized, second],
        })
        .await
        .expect("send DisplaysChanged plug");
    write_ack("plugged");

    // Pump control frames while remote triggers `rimless switch` and verify Enter lands in 2560x1440!
    let mut saw_enter: Option<(String, i32, i32)> = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(12);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Ok(Some(frame))) =
            tokio::time::timeout(Duration::from_millis(200), sess.tcp_reader.recv()).await
        {
            match frame {
                ControlFrame::Ping(ts) => {
                    let _ = sess.tcp_writer.send(&ControlFrame::Pong(ts)).await;
                }
                ControlFrame::Enter {
                    target_display_id,
                    x,
                    y,
                    ..
                } => {
                    saw_enter = Some((target_display_id, x, y));
                    write_ack(&format!("entered:{x},{y}"));
                }
                _ => {}
            }
        }
        if let Some(ref path) = stage_file {
            if std::fs::read_to_string(path)
                .map(|s| s.trim() == "send_unplug")
                .unwrap_or(false)
            {
                break;
            }
        }
    }

    let (disp_id, ex, ey) = saw_enter.expect("expected ControlFrame::Enter from live Windows peer");
    assert_eq!(disp_id, "hotplug-1");
    assert!(
        (0..2560).contains(&ex) && (0..1440).contains(&ey),
        "Enter ({ex},{ey}) outside hot-plugged 2560x1440 display!"
    );

    // Stage 2: Unplug 2nd monitor & restore original display
    sess.tcp_writer
        .send(&ControlFrame::DisplaysChanged {
            displays: vec![initial],
        })
        .await
        .expect("send DisplaysChanged unplug");
    write_ack("unplugged");
    wait_stage("done");
}

#[tokio::test]
async fn end_to_end_encrypted_ordered_trackpad_gesture_stream() {
    let srv_kp = StaticKeypair::generate().unwrap();
    let cli_kp = StaticKeypair::generate().unwrap();
    let auth = PairingAuth::from_code("404-919");

    let listener = TcpControlListener::bind(
        "127.0.0.1:0",
        srv_kp,
        auth.clone(),
        TcpControlConfig::default(),
    )
    .await
    .unwrap();
    let addr = listener.local_addr().unwrap();

    let srv_info = PeerInfo {
        host_id: "mac-air".into(),
        host_name: "MacBook Air".into(),
        os: OsKind::MacOS,
        displays: vec![],
    };
    let cli_info = PeerInfo {
        host_id: "mac-pro".into(),
        host_name: "MacBook Pro".into(),
        os: OsKind::MacOS,
        displays: vec![],
    };

    let srv_task = tokio::spawn(async move { accept_peer(&listener, srv_info).await.unwrap() });
    let mut client = connect_peer(addr, &cli_kp, &auth, &TcpControlConfig::default(), cli_info)
        .await
        .unwrap();
    let mut server = srv_task.await.unwrap();

    let stream = vec![
        TrackpadGesture::DockSwipeProgress {
            axis: SwipeAxis::Vertical,
            phase: GesturePhase::Began,
            delta: 0.14,
            progress: 0.14,
        },
        TrackpadGesture::DockSwipeProgress {
            axis: SwipeAxis::Vertical,
            phase: GesturePhase::Changed,
            delta: 0.36,
            progress: 0.50,
        },
        TrackpadGesture::DockSwipeProgress {
            axis: SwipeAxis::Vertical,
            phase: GesturePhase::Ended,
            delta: 0.30,
            progress: 0.80,
        },
        TrackpadGesture::DockSwipeProgress {
            axis: SwipeAxis::Pinch,
            phase: GesturePhase::Began,
            delta: 0.18,
            progress: 0.18,
        },
        TrackpadGesture::DockSwipeProgress {
            axis: SwipeAxis::Pinch,
            phase: GesturePhase::Ended,
            delta: 0.42,
            progress: 0.60,
        },
        TrackpadGesture::Rotate {
            phase: GesturePhase::Began,
            degrees: 0.0,
        },
        TrackpadGesture::Rotate {
            phase: GesturePhase::Changed,
            degrees: 18.0,
        },
        TrackpadGesture::Rotate {
            phase: GesturePhase::Ended,
            degrees: 0.0,
        },
        TrackpadGesture::SmartMagnify,
        TrackpadGesture::LookUp,
        TrackpadGesture::NotificationCenter,
    ];

    for (idx, g) in stream.iter().copied().enumerate() {
        let frame = ControlFrame::InputBatch(InputDatagram {
            seq: idx as u64 + 1,
            events: vec![InputEvent::TrackpadGesture(g)],
        });
        client.tcp_writer.send(&frame).await.unwrap();
    }

    let mut received = Vec::with_capacity(stream.len());
    for expected_seq in 1..=(stream.len() as u64) {
        let frame = server.tcp_reader.recv().await.unwrap().unwrap();
        let ControlFrame::InputBatch(dg) = frame else {
            panic!("expected ControlFrame::InputBatch, got {frame:?}");
        };
        assert_eq!(dg.seq, expected_seq);
        assert_eq!(dg.events.len(), 1);
        let InputEvent::TrackpadGesture(g) = dg.events[0] else {
            panic!("expected TrackpadGesture, got {:?}", dg.events[0]);
        };
        received.push(g);
    }

    assert_eq!(received, stream);
}
