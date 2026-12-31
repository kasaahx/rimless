use std::fmt;
#[cfg(all(target_os = "macos", feature = "awdl"))]
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

use rimless_proto::{
    ControlFrame, InputEvent, KeyCode, KeyState, PhysicalKey, ScrollDelta, ScrollSource,
};
use serde::{Deserialize, Serialize};
use tokio::net::ToSocketAddrs;
use tokio::sync::mpsc;

#[cfg(all(target_os = "macos", feature = "awdl"))]
use crate::awdl::RawSockAddr;
use crate::coalesce::CoalesceConfig;
use crate::crypto::{PairingAuth, StaticKeypair};
use crate::error::{NetError, Result};
use crate::session::{accept_peer, connect_peer, PeerInfo, PeerSession, TransportKind};
#[cfg(all(target_os = "macos", feature = "awdl"))]
use crate::session::{
    accept_peer_awdl, connect_peer_awdl_addr, connect_peer_awdl_auto, connect_peer_awdl_service,
    AwdlControlListener,
};
use crate::tcp::{TcpControlConfig, TcpControlListener};
use crate::udp::spawn_coalesced_sender;

const BENCH_STATS_PREFIX: &str = "__rimless_bench_stats__:";
const PROBE_MARKER_Y: i32 = -777_777;

/// Configuration for the Phase 2 network, encryption, and UDP coalescing benchmark.
#[derive(Debug, Clone)]
pub struct BenchConfig {
    pub auth: PairingAuth,
    /// Number of encrypted TCP `Ping`/`Pong` RTT probes.
    pub tcp_pings: usize,
    /// Plain-text clipboard payload size in KiB sent over encrypted TCP.
    pub clipboard_kb: usize,
    /// Number of encrypted UDP RTT probes.
    pub udp_latency_probes: usize,
    /// Total input events injected into the UDP coalescing pipeline during stress test.
    pub udp_events: usize,
    /// Target input polling rate in Hz (`0` = unthrottled burst).
    pub udp_rate_hz: u32,
    /// UDP coalescing window in microseconds (`0` = flush immediately per event).
    pub coalesce_us: u64,
}

impl Default for BenchConfig {
    fn default() -> Self {
        Self {
            auth: PairingAuth::from_code("123456"),
            tcp_pings: 100,
            clipboard_kb: 128,
            udp_latency_probes: 200,
            udp_events: 2_000,
            udp_rate_hz: 2_000,
            coalesce_us: 1_000,
        }
    }
}

/// Summary percentile statistics in microseconds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LatencyStats {
    pub samples: usize,
    pub min_us: f64,
    pub p50_us: f64,
    pub p95_us: f64,
    pub p99_us: f64,
    pub max_us: f64,
    pub mean_us: f64,
}

impl LatencyStats {
    pub fn from_samples_us(mut samples: Vec<f64>) -> Self {
        if samples.is_empty() {
            return Self {
                samples: 0,
                min_us: 0.0,
                p50_us: 0.0,
                p95_us: 0.0,
                p99_us: 0.0,
                max_us: 0.0,
                mean_us: 0.0,
            };
        }
        samples.sort_by(|a, b| a.total_cmp(b));
        let n = samples.len();
        let sum: f64 = samples.iter().sum();
        Self {
            samples: n,
            min_us: samples[0],
            p50_us: percentile(&samples, 0.50),
            p95_us: percentile(&samples, 0.95),
            p99_us: percentile(&samples, 0.99),
            max_us: samples[n - 1],
            mean_us: sum / n as f64,
        }
    }
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    let idx = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ServerUdpSummary {
    datagrams_received: u64,
    events_received: u64,
    bytes_received: u64,
    replay_drops: u64,
    auth_failures: u64,
}

/// Complete Phase 2 benchmark report covering Noise_XX handshake, TCP control/clipboard,
/// and coalesced encrypted UDP input stress testing.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BenchReport {
    pub transport: TransportKind,
    pub interface_name: Option<String>,
    pub handshake_ms: f64,
    pub sas_code: String,
    pub tcp_rtt: LatencyStats,
    pub clipboard_bytes: usize,
    pub clipboard_ms: f64,
    pub clipboard_mb_per_sec: f64,
    pub udp_rtt: LatencyStats,
    pub udp_events_sent: u64,
    pub udp_coalesced_events_sent: u64,
    pub udp_events_received: u64,
    pub udp_datagrams_sent: u64,
    pub udp_datagrams_received: u64,
    pub udp_loss_pct: f64,
    pub udp_coalesce_ratio: f64,
    pub udp_duration_ms: f64,
    pub udp_throughput_events_per_sec: f64,
    pub udp_throughput_mbps: f64,
    pub udp_replay_drops: u64,
    pub udp_auth_failures: u64,
}

impl fmt::Display for BenchReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "=== Rimless Phase 2 Benchmark Report ===")?;
        match &self.interface_name {
            Some(iface) => writeln!(
                f,
                "Transport          : {} (interface: {})",
                self.transport, iface
            )?,
            None => writeln!(f, "Transport          : {}", self.transport)?,
        }
        writeln!(
            f,
            "Noise_XX Handshake : {:.2} ms (SAS: {})",
            self.handshake_ms, self.sas_code
        )?;
        writeln!(
            f,
            "TCP Control RTT    : p50={:.1}us  p95={:.1}us  p99={:.1}us  max={:.1}us  (n={})",
            self.tcp_rtt.p50_us,
            self.tcp_rtt.p95_us,
            self.tcp_rtt.p99_us,
            self.tcp_rtt.max_us,
            self.tcp_rtt.samples
        )?;
        writeln!(
            f,
            "TCP Clipboard      : {} bytes in {:.2} ms ({:.2} MB/s)",
            self.clipboard_bytes, self.clipboard_ms, self.clipboard_mb_per_sec
        )?;
        writeln!(
            f,
            "UDP Input RTT      : p50={:.1}us  p95={:.1}us  p99={:.1}us  max={:.1}us  (n={})",
            self.udp_rtt.p50_us,
            self.udp_rtt.p95_us,
            self.udp_rtt.p99_us,
            self.udp_rtt.max_us,
            self.udp_rtt.samples
        )?;
        writeln!(
            f,
            "UDP Stress Stream  : raw={} -> coalesced={} sent / {} recv ({:.2}% datagram loss)",
            self.udp_events_sent,
            self.udp_coalesced_events_sent,
            self.udp_events_received,
            self.udp_loss_pct
        )?;
        writeln!(
            f,
            "UDP Coalescing     : {} datagrams sent / {} recv ({:.2} events/datagram)",
            self.udp_datagrams_sent, self.udp_datagrams_received, self.udp_coalesce_ratio
        )?;
        writeln!(
            f,
            "UDP Throughput     : {:.0} events/s  ({:.2} Mbps, {:.1} ms)",
            self.udp_throughput_events_per_sec, self.udp_throughput_mbps, self.udp_duration_ms
        )?;
        write!(
            f,
            "UDP Security       : replay_drops={}  auth_failures={}",
            self.udp_replay_drops, self.udp_auth_failures
        )
    }
}

/// Runs a self-contained localhost (`127.0.0.1`) benchmark spawning both responder and initiator.
pub async fn run_loopback_bench(config: BenchConfig) -> Result<BenchReport> {
    let server_kp = StaticKeypair::generate()?;
    let listener = TcpControlListener::bind(
        "127.0.0.1:0",
        server_kp,
        config.auth.clone(),
        TcpControlConfig::default(),
    )
    .await?;
    let addr = listener.local_addr()?;

    let server_task = tokio::spawn(async move { serve_one_bench_client(&listener).await });
    let report = run_bench_client(addr, config).await?;
    server_task
        .await
        .map_err(|e| NetError::Io(std::io::Error::other(e)))??;
    Ok(report)
}

/// Runs a standalone benchmark responder listening on `bind_addr` for one benchmark client.
pub async fn run_bench_server<A: ToSocketAddrs>(bind_addr: A, auth: PairingAuth) -> Result<()> {
    let server_kp = StaticKeypair::generate()?;
    let listener =
        TcpControlListener::bind(bind_addr, server_kp, auth, TcpControlConfig::default()).await?;
    let local = listener.local_addr()?;
    tracing::info!(%local, "bench server listening");
    serve_one_bench_client(&listener).await
}

/// Runs a self-contained macOS AWDL (`Network.framework` P2P) loopback benchmark.
#[cfg(all(target_os = "macos", feature = "awdl"))]
pub async fn run_awdl_loopback_bench(config: BenchConfig) -> Result<BenchReport> {
    let server_kp = StaticKeypair::generate()?;
    let server_info = bench_server_info();
    let listener = AwdlControlListener::bind(
        0,
        None,
        &server_info,
        server_kp,
        config.auth.clone(),
        TcpControlConfig::default(),
    )
    .await?;
    let port = listener.local_port();

    let server_task = tokio::spawn(async move {
        let session = accept_peer_awdl(&listener, server_info).await?;
        serve_bench_session(session).await
    });

    let client_kp = StaticKeypair::generate()?;
    let target =
        RawSockAddr::from_socket_addr(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port));
    let hs_start = Instant::now();
    let session = connect_peer_awdl_addr(
        &target,
        &client_kp,
        &config.auth,
        &TcpControlConfig::default(),
        bench_client_info(),
    )
    .await?;
    let handshake_ms = hs_start.elapsed().as_secs_f64() * 1_000.0;
    let report = run_bench_session(session, handshake_ms, config).await?;

    server_task
        .await
        .map_err(|e| NetError::Io(std::io::Error::other(e)))??;
    Ok(report)
}

/// Runs a standalone macOS AWDL P2P benchmark responder advertising `_rimless._tcp`.
#[cfg(all(target_os = "macos", feature = "awdl"))]
pub async fn run_awdl_bench_server(service_name: &str, auth: PairingAuth) -> Result<()> {
    let server_kp = StaticKeypair::generate()?;
    let server_info = bench_server_info();
    let listener = AwdlControlListener::bind(
        0,
        Some(service_name),
        &server_info,
        server_kp,
        auth,
        TcpControlConfig::default(),
    )
    .await?;
    tracing::info!(
        service = service_name,
        port = listener.local_port(),
        "AWDL P2P bench server listening"
    );
    let session = accept_peer_awdl(&listener, server_info).await?;
    serve_bench_session(session).await
}

/// Connects to a macOS AWDL P2P benchmark responder (by Bonjour `service_name`, or auto-discovered
/// when `service_name` is `None`) and executes the full Phase 2 benchmark suite.
#[cfg(all(target_os = "macos", feature = "awdl"))]
pub async fn run_awdl_bench_client(
    service_name: Option<&str>,
    discover_timeout: Duration,
    config: BenchConfig,
) -> Result<BenchReport> {
    let client_kp = StaticKeypair::generate()?;
    let info = bench_client_info();

    let hs_start = Instant::now();
    let session = match service_name {
        Some(name) => {
            connect_peer_awdl_service(
                name,
                &client_kp,
                &config.auth,
                &TcpControlConfig::default(),
                info,
            )
            .await?
        }
        None => {
            connect_peer_awdl_auto(
                discover_timeout,
                &client_kp,
                &config.auth,
                &TcpControlConfig::default(),
                info,
            )
            .await?
        }
    };
    let handshake_ms = hs_start.elapsed().as_secs_f64() * 1_000.0;
    run_bench_session(session, handshake_ms, config).await
}

fn bench_server_info() -> PeerInfo {
    PeerInfo {
        host_id: "bench-server".into(),
        host_name: "Rimless Bench Server".into(),
        os: PeerInfo::current_os(),
        displays: vec![],
    }
}

fn bench_client_info() -> PeerInfo {
    PeerInfo {
        host_id: "bench-client".into(),
        host_name: "Rimless Bench Client".into(),
        os: PeerInfo::current_os(),
        displays: vec![],
    }
}

async fn serve_one_bench_client(listener: &TcpControlListener) -> Result<()> {
    let session = accept_peer(listener, bench_server_info()).await?;
    serve_bench_session(session).await
}

async fn serve_bench_session(mut session: PeerSession) -> Result<()> {
    let mut udp_rx = session.udp_receiver;
    let udp_tx = session.udp_sender.clone();
    let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();

    // Dedicated UDP echo/sink task: echoes RTT probes and counts stress-stream datagrams.
    let udp_task = tokio::spawn(async move {
        let mut stress_dgrams = 0u64;
        let mut stress_events = 0u64;
        let mut stress_bytes = 0u64;

        loop {
            tokio::select! {
                biased;
                _ = &mut stop_rx => break,
                res = udp_rx.recv_datagram() => {
                    match res {
                        Ok((dgram, _)) => {
                            if dgram.events.len() == 1 {
                                if let InputEvent::MouseMoveAbs { x, y } = dgram.events[0] {
                                    if y == PROBE_MARKER_Y {
                                        let _ = udp_tx.send_events(vec![InputEvent::MouseMoveAbs { x, y }]).await;
                                        continue;
                                    }
                                }
                            }
                            stress_dgrams += 1;
                            stress_events += dgram.events.len() as u64;
                            stress_bytes = udp_rx.stats().bytes_received;
                        }
                        Err(_) => break,
                    }
                }
            }
        }

        let stats = udp_rx.stats();
        ServerUdpSummary {
            datagrams_received: stress_dgrams,
            events_received: stress_events,
            bytes_received: stress_bytes,
            replay_drops: stats.replay_drops,
            auth_failures: stats.auth_failures,
        }
    });

    let mut stop_tx = Some(stop_tx);
    while let Some(frame) = session.tcp_reader.recv().await? {
        match frame {
            ControlFrame::Ping(ts) => {
                session.tcp_writer.send(&ControlFrame::Pong(ts)).await?;
            }
            ControlFrame::ClipboardText(text) => {
                session
                    .tcp_writer
                    .send(&ControlFrame::Pong(text.len() as u64))
                    .await?;
            }
            ControlFrame::ReleaseAllKeys => {
                // Allow a short drain window for any final in-flight UDP packets.
                tokio::time::sleep(Duration::from_millis(40)).await;
                if let Some(tx) = stop_tx.take() {
                    let _ = tx.send(());
                }
                let summary = udp_task
                    .await
                    .map_err(|e| NetError::Io(std::io::Error::other(e)))?;
                let payload = format!(
                    "{BENCH_STATS_PREFIX}{}:{}:{}:{}:{}",
                    summary.datagrams_received,
                    summary.events_received,
                    summary.bytes_received,
                    summary.replay_drops,
                    summary.auth_failures
                );
                session
                    .tcp_writer
                    .send(&ControlFrame::ClipboardText(payload))
                    .await?;
                return Ok(());
            }
            _ => {}
        }
    }

    if let Some(tx) = stop_tx.take() {
        let _ = tx.send(());
    }
    let _ = udp_task.await;
    Ok(())
}

/// Connects to a benchmark server at `connect_addr` and executes the full Phase 2 suite.
pub async fn run_bench_client<A: ToSocketAddrs>(
    connect_addr: A,
    config: BenchConfig,
) -> Result<BenchReport> {
    let client_kp = StaticKeypair::generate()?;

    // 1. Handshake + Hello + UdpEndpoint negotiation
    let hs_start = Instant::now();
    let session = connect_peer(
        connect_addr,
        &client_kp,
        &config.auth,
        &TcpControlConfig::default(),
        bench_client_info(),
    )
    .await?;
    let handshake_ms = hs_start.elapsed().as_secs_f64() * 1_000.0;
    run_bench_session(session, handshake_ms, config).await
}

async fn run_bench_session(
    mut session: PeerSession,
    handshake_ms: f64,
    config: BenchConfig,
) -> Result<BenchReport> {
    let transport = session.transport;
    let interface_name = session.interface_name.clone();
    let sas_code = session.noise.sas_code();

    // 2. TCP Control RTT
    let mut tcp_rtts = Vec::with_capacity(config.tcp_pings);
    for i in 0..config.tcp_pings as u64 {
        let t0 = Instant::now();
        session.tcp_writer.send(&ControlFrame::Ping(i)).await?;
        match session.tcp_reader.recv().await? {
            Some(ControlFrame::Pong(echo)) if echo == i => {
                tcp_rtts.push(t0.elapsed().as_secs_f64() * 1_000_000.0);
            }
            _ => return Err(NetError::UnexpectedFrame("expected matching Pong")),
        }
    }
    let tcp_rtt = LatencyStats::from_samples_us(tcp_rtts);

    // 3. TCP Encrypted Plain-Text Clipboard Throughput
    let clipboard_bytes = config.clipboard_kb.saturating_mul(1024);
    let (clipboard_ms, clipboard_mb_per_sec) = if clipboard_bytes > 0 {
        let mut text = String::with_capacity(clipboard_bytes);
        let pattern = "0123456789abcdefRIMLESS-CLIPBOARD-BENCHMARK\n";
        while text.len() + pattern.len() <= clipboard_bytes {
            text.push_str(pattern);
        }
        while text.len() < clipboard_bytes {
            text.push('x');
        }
        let t0 = Instant::now();
        session
            .tcp_writer
            .send(&ControlFrame::ClipboardText(text))
            .await?;
        match session.tcp_reader.recv().await? {
            Some(ControlFrame::Pong(len)) if len as usize == clipboard_bytes => {}
            _ => {
                return Err(NetError::UnexpectedFrame(
                    "clipboard acknowledgement length mismatch",
                ))
            }
        }
        let elapsed = t0.elapsed();
        let ms = elapsed.as_secs_f64() * 1_000.0;
        let mb_s = (clipboard_bytes as f64 / (1024.0 * 1024.0)) / elapsed.as_secs_f64().max(1e-9);
        (ms, mb_s)
    } else {
        (0.0, 0.0)
    };

    // 4. Encrypted UDP Round-Trip Latency Probes
    let mut udp_rtts = Vec::with_capacity(config.udp_latency_probes);
    for probe_id in 0..config.udp_latency_probes as i32 {
        let t0 = Instant::now();
        session
            .udp_sender
            .send_events(vec![InputEvent::MouseMoveAbs {
                x: probe_id,
                y: PROBE_MARKER_Y,
            }])
            .await?;
        match tokio::time::timeout(
            Duration::from_millis(500),
            session.udp_receiver.recv_datagram(),
        )
        .await
        {
            Ok(Ok((dgram, _)))
                if dgram.events.first()
                    == Some(&InputEvent::MouseMoveAbs {
                        x: probe_id,
                        y: PROBE_MARKER_Y,
                    }) =>
            {
                udp_rtts.push(t0.elapsed().as_secs_f64() * 1_000_000.0);
            }
            _ => {
                // UDP probe lost or mismatched; continue remaining probes cleanly.
            }
        }
    }
    let udp_rtt = LatencyStats::from_samples_us(udp_rtts);

    // 5. Coalesced High-Rate Encrypted UDP Input Stress Stream
    let bytes_before = session.udp_sender.stats().bytes_sent;
    let dgrams_before = session.udp_sender.stats().datagrams_sent;

    let (tx, rx) = mpsc::channel(4096);
    let coalesce_cfg = CoalesceConfig {
        window: Duration::from_micros(config.coalesce_us),
        flush_on_discrete: true,
        ..Default::default()
    };
    let sender_handle = spawn_coalesced_sender(session.udp_sender.clone(), rx, coalesce_cfg);

    let stress_start = Instant::now();
    let interval_ns = if config.udp_rate_hz > 0 {
        Some(1_000_000_000u64 / config.udp_rate_hz as u64)
    } else {
        None
    };

    for idx in 0..config.udp_events {
        let ev = synthetic_bench_event(idx);
        tx.send(ev)
            .await
            .map_err(|_| NetError::UnexpectedEof("coalesced sender channel"))?;

        if let Some(step_ns) = interval_ns {
            let target = stress_start + Duration::from_nanos(step_ns * (idx as u64 + 1));
            let now = Instant::now();
            if target > now {
                tokio::time::sleep(target - now).await;
            }
        }
    }
    drop(tx);

    let coalesce_stats = sender_handle
        .await
        .map_err(|e| NetError::Io(std::io::Error::other(e)))??;
    let stress_elapsed = stress_start.elapsed();

    let udp_datagrams_sent = session.udp_sender.stats().datagrams_sent - dgrams_before;
    let udp_bytes_sent = session.udp_sender.stats().bytes_sent - bytes_before;

    // Signal end of stream and collect server-side verified counters.
    session
        .tcp_writer
        .send(&ControlFrame::ReleaseAllKeys)
        .await?;
    let summary = match session.tcp_reader.recv().await? {
        Some(ControlFrame::ClipboardText(payload)) => parse_server_summary(&payload)?,
        _ => return Err(NetError::UnexpectedFrame("expected bench summary")),
    };

    let udp_events_sent = coalesce_stats.events_in;
    let udp_loss_pct = if udp_datagrams_sent == 0 {
        0.0
    } else {
        let lost = udp_datagrams_sent.saturating_sub(summary.datagrams_received);
        (lost as f64 / udp_datagrams_sent as f64) * 100.0
    };
    let udp_duration_ms = stress_elapsed.as_secs_f64() * 1_000.0;
    let secs = stress_elapsed.as_secs_f64().max(1e-9);

    Ok(BenchReport {
        transport,
        interface_name,
        handshake_ms,
        sas_code,
        tcp_rtt,
        clipboard_bytes,
        clipboard_ms,
        clipboard_mb_per_sec,
        udp_rtt,
        udp_events_sent,
        udp_coalesced_events_sent: coalesce_stats.events_out,
        udp_events_received: summary.events_received,
        udp_datagrams_sent,
        udp_datagrams_received: summary.datagrams_received,
        udp_loss_pct,
        udp_coalesce_ratio: coalesce_stats.events_per_datagram(),
        udp_duration_ms,
        udp_throughput_events_per_sec: udp_events_sent as f64 / secs,
        udp_throughput_mbps: (udp_bytes_sent as f64 * 8.0) / (secs * 1_000_000.0),
        udp_replay_drops: summary.replay_drops,
        udp_auth_failures: summary.auth_failures,
    })
}

fn synthetic_bench_event(idx: usize) -> InputEvent {
    match idx % 50 {
        48 => InputEvent::Key {
            key: PhysicalKey::Code(KeyCode::KeyA),
            state: KeyState::Pressed,
        },
        49 => InputEvent::Key {
            key: PhysicalKey::Code(KeyCode::KeyA),
            state: KeyState::Released,
        },
        24 | 25 => InputEvent::Scroll {
            source: ScrollSource::Trackpad,
            delta: ScrollDelta::Pixel { dx: 0.0, dy: -2.5 },
        },
        _ => InputEvent::MouseMoveRel {
            dx: ((idx % 7) as f32) - 3.0 + 0.5,
            dy: ((idx % 5) as f32) - 2.0 + 0.25,
        },
    }
}

fn parse_server_summary(payload: &str) -> Result<ServerUdpSummary> {
    let body = payload
        .strip_prefix(BENCH_STATS_PREFIX)
        .ok_or(NetError::UnexpectedFrame("invalid bench summary prefix"))?;
    let parts: Vec<&str> = body.split(':').collect();
    if parts.len() != 5 {
        return Err(NetError::UnexpectedFrame("malformed bench summary"));
    }
    let parse_u64 = |s: &str| {
        s.parse::<u64>()
            .map_err(|_| NetError::UnexpectedFrame("invalid bench counter"))
    };
    Ok(ServerUdpSummary {
        datagrams_received: parse_u64(parts[0])?,
        events_received: parse_u64(parts[1])?,
        bytes_received: parse_u64(parts[2])?,
        replay_drops: parse_u64(parts[3])?,
        auth_failures: parse_u64(parts[4])?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn loopback_bench_completes_with_zero_auth_or_replay_errors() {
        let report = run_loopback_bench(BenchConfig {
            auth: PairingAuth::from_code("424242"),
            tcp_pings: 20,
            clipboard_kb: 96,
            udp_latency_probes: 20,
            udp_events: 400,
            udp_rate_hz: 0, // unthrottled fast test
            coalesce_us: 500,
        })
        .await
        .unwrap();

        assert_eq!(report.tcp_rtt.samples, 20);
        assert_eq!(report.clipboard_bytes, 96 * 1024);
        assert!(report.clipboard_mb_per_sec > 0.0);
        assert_eq!(report.udp_rtt.samples, 20);
        assert_eq!(report.udp_events_sent, 400);
        assert!(report.udp_datagrams_sent > 0);
        assert!(report.udp_coalesce_ratio >= 1.0);
        assert_eq!(report.udp_replay_drops, 0);
        assert_eq!(report.udp_auth_failures, 0);
    }

    #[cfg(all(target_os = "macos", feature = "awdl"))]
    #[tokio::test]
    async fn awdl_loopback_bench_completes_with_zero_auth_or_replay_errors() {
        let report = run_awdl_loopback_bench(BenchConfig {
            auth: PairingAuth::from_code("717171"),
            tcp_pings: 20,
            clipboard_kb: 96,
            udp_latency_probes: 20,
            udp_events: 400,
            udp_rate_hz: 0,
            coalesce_us: 500,
        })
        .await
        .unwrap();

        assert_eq!(report.transport, TransportKind::Awdl);
        assert_eq!(report.tcp_rtt.samples, 20);
        assert_eq!(report.clipboard_bytes, 96 * 1024);
        assert!(report.clipboard_mb_per_sec > 0.0);
        assert_eq!(report.udp_rtt.samples, 20);
        assert_eq!(report.udp_events_sent, 400);
        assert!(report.udp_datagrams_sent > 0);
        assert_eq!(report.udp_replay_drops, 0);
        assert_eq!(report.udp_auth_failures, 0);
    }
}
