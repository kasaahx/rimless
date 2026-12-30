use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;
#[cfg(target_os = "macos")]
use std::time::Instant;

use rimless_proto::{ControlFrame, DisplayDescriptor, OsKind, PROTOCOL_VERSION};
use serde::{Deserialize, Serialize};
use tokio::net::ToSocketAddrs;

#[cfg(target_os = "macos")]
use crate::awdl::{
    AwdlBrowser, AwdlDiscoveryEvent, AwdlTcpConnection, AwdlTcpListener, AwdlUdpConnection,
    AwdlUdpListener, RawSockAddr,
};
use crate::crypto::{compute_pair_proof, NoiseSession, PairingAuth, StaticKeypair};
#[cfg(target_os = "macos")]
use crate::discovery::{build_txt_properties, PeerAdvertisement};
use crate::error::{NetError, Result};
#[cfg(target_os = "macos")]
use crate::tcp::{accept_awdl_control, initiate_awdl_control};
use crate::tcp::{
    connect_control, TcpControlConfig, TcpControlConnection, TcpControlListener, TcpControlReader,
    TcpControlWriter,
};
#[cfg(target_os = "macos")]
use crate::udp::split_awdl_udp;
use crate::udp::{validate_udp_port, UdpInputChannel, UdpInputReceiver, UdpInputSender};

/// Active transport backend carrying a [`PeerSession`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TransportKind {
    /// Standard LAN / routed IP transport (`tokio` TCP control + UDP input).
    Ip,
    /// macOS `Network.framework` peer-to-peer transport (BLE discovery + AWDL / LAN).
    #[cfg(target_os = "macos")]
    Awdl,
}

impl fmt::Display for TransportKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ip => write!(f, "ip"),
            #[cfg(target_os = "macos")]
            Self::Awdl => write!(f, "awdl"),
        }
    }
}

/// Identity and display metadata exchanged in [`ControlFrame::Hello`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PeerInfo {
    pub host_id: String,
    pub host_name: String,
    pub os: OsKind,
    pub displays: Vec<DisplayDescriptor>,
}

impl PeerInfo {
    pub fn current_os() -> OsKind {
        #[cfg(target_os = "windows")]
        {
            OsKind::Windows
        }
        #[cfg(not(target_os = "windows"))]
        {
            OsKind::MacOS
        }
    }
}

/// Fully established, Noise_XX-authenticated Rimless peer session with split TCP control
/// and UDP input channels ready for concurrent I/O.
pub struct PeerSession {
    pub local_info: PeerInfo,
    pub remote_info: PeerInfo,
    /// Optional one-time pairing-code proof presented by the remote peer inside `Hello`.
    pub remote_pair_proof: Option<[u8; 32]>,
    pub transport: TransportKind,
    /// Active OS network interface name when known (e.g. `"awdl0"`, `"en0"`, `"lo0"`).
    pub interface_name: Option<String>,
    pub peer_tcp_addr: SocketAddr,
    pub peer_udp_addr: SocketAddr,
    pub local_udp_addr: SocketAddr,
    pub noise: NoiseSession,
    pub tcp_reader: TcpControlReader,
    pub tcp_writer: TcpControlWriter,
    pub udp_sender: UdpInputSender,
    pub udp_receiver: UdpInputReceiver,
    /// `true` when outbound UDP datagrams to this peer were verified (or standard IP);
    /// `false` when outbound UDP is blocked so this host automatically carries coalesced
    /// outbound input over encrypted `TCP_NODELAY` (`ControlFrame::InputBatch`).
    pub udp_tx_ready: bool,
    /// `true` when inbound UDP datagrams from this peer were verified (or standard IP).
    pub udp_rx_ready: bool,
    /// Keeps the per-session macOS `Network.framework` UDP `nw_listener` alive for the full
    /// session lifetime so cancelling it does not tear down `awdl0` UDP port delivery.
    #[cfg(target_os = "macos")]
    pub _awdl_udp_listener: Option<AwdlUdpListener>,
}

impl PeerSession {
    /// Human-readable summary of the active input transport directions for this session.
    pub fn input_transport_label(&self) -> &'static str {
        match (self.udp_tx_ready, self.udp_rx_ready) {
            (true, true) => "udp",
            (true, false) => "udp-tx/tcp-rx",
            (false, true) => "tcp-tx/udp-rx",
            (false, false) => "tcp-fallback",
        }
    }
}

/// Accepts one incoming peer on `listener`, completes `Noise_XX` authentication, and
/// negotiates `Hello` + `UdpEndpoint`.
pub async fn accept_peer(
    listener: &TcpControlListener,
    local_info: PeerInfo,
) -> Result<PeerSession> {
    accept_peer_with_auth(listener, local_info, listener.auth()).await
}

/// Accepts one incoming peer on `listener` using an explicit live [`PairingAuth`] (for
/// hot-reloaded pairing codes without restarting the TCP listener).
pub async fn accept_peer_with_auth(
    listener: &TcpControlListener,
    local_info: PeerInfo,
    auth: &PairingAuth,
) -> Result<PeerSession> {
    let conn = listener.accept_with_auth(auth).await?;
    negotiate_session(
        conn,
        local_info,
        auth.mesh_pair_code(),
        listener.handshake_timeout(),
    )
    .await
}

/// Accepts one incoming peer on `listener`, sampling live `local_info` and `PairingAuth`
/// *after* the TCP connection arrives so hot-reloaded device names, display topologies, and
/// pairing codes immediately apply to the very next incoming connection.
pub async fn accept_peer_live<FI, FA>(
    listener: &TcpControlListener,
    local_info_fn: FI,
    auth_fn: FA,
) -> Result<PeerSession>
where
    FI: FnOnce() -> PeerInfo,
    FA: FnOnce() -> PairingAuth,
{
    let mut resolved_auth: Option<PairingAuth> = None;
    let conn = listener
        .accept_with_live_auth(|| {
            let a = auth_fn();
            resolved_auth = Some(a.clone());
            a
        })
        .await?;
    let auth = resolved_auth.unwrap_or_else(|| listener.auth().clone());
    let local_info = local_info_fn();
    negotiate_session(
        conn,
        local_info,
        auth.mesh_pair_code(),
        listener.handshake_timeout(),
    )
    .await
}

/// Connects to a remote peer, completes `Noise_XX` authentication, and negotiates
/// `Hello` + `UdpEndpoint`.
pub async fn connect_peer<A: ToSocketAddrs>(
    addr: A,
    local_keypair: &StaticKeypair,
    auth: &PairingAuth,
    config: &TcpControlConfig,
    local_info: PeerInfo,
) -> Result<PeerSession> {
    let conn = connect_control(addr, local_keypair, auth, config).await?;
    negotiate_session(
        conn,
        local_info,
        auth.mesh_pair_code(),
        config.handshake_timeout,
    )
    .await
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn negotiate_session(
    conn: TcpControlConnection,
    local_info: PeerInfo,
    pair_code_for_proof: Option<&str>,
    handshake_timeout: Duration,
) -> Result<PeerSession> {
    let peer_tcp_addr = conn.peer_addr();
    let (mut tcp_reader, mut tcp_writer, noise) = conn.split();

    // Bind local UDP socket on the matching IP family (using loopback when peer is loopback
    // to avoid unnecessary OS firewall prompts during local benchmarks and tests).
    let udp_bind_addr = select_udp_bind_addr(peer_tcp_addr.ip());
    let udp_channel = UdpInputChannel::bind(udp_bind_addr, noise.clone()).await?;
    let local_udp_addr = udp_channel.local_addr()?;

    let pair_proof =
        pair_code_for_proof.and_then(|code| compute_pair_proof(noise.handshake_hash(), code).ok());

    let local_hello = ControlFrame::Hello {
        version: PROTOCOL_VERSION,
        host_id: local_info.host_id.clone(),
        host_name: local_info.host_name.clone(),
        os: local_info.os,
        displays: local_info.displays.clone(),
        pair_proof,
    };
    let local_udp = ControlFrame::UdpEndpoint {
        port: local_udp_addr.port(),
        session_id: noise.session_id(),
    };

    // Send both small setup frames before awaiting peer frames (single-RTT negotiation).
    tcp_writer.send(&local_hello).await?;
    tcp_writer.send(&local_udp).await?;

    let (remote_info, remote_pair_proof) =
        recv_remote_hello(&mut tcp_reader, handshake_timeout).await?;
    let remote_udp_port =
        recv_remote_udp_port(&mut tcp_reader, noise.session_id(), handshake_timeout).await?;

    let peer_udp_addr = SocketAddr::new(peer_tcp_addr.ip(), remote_udp_port);
    let (udp_sender, mut udp_receiver) = udp_channel.split(peer_udp_addr);

    // Symmetric UDP hole-punch + reachability verification:
    // 1. Both peers send empty authenticated UDP probes immediately so stateful OS firewalls
    //    (e.g. macOS Application Firewall / Windows Defender Firewall) open bidirectional holes.
    // 2. Each side reports whether it actually received peer UDP via `ControlFrame::Pong(0|1)`.
    // 3. If either direction is blocked by a strict firewall, that sender automatically falls
    //    back to encrypted `TCP_NODELAY` (`ControlFrame::InputBatch`) with zero silent drops!
    let punch_sender = udp_sender.clone();
    let _punch_guard = AbortOnDrop(tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_millis(25));
        for _ in 0..20 {
            ticker.tick().await;
            if punch_sender.send_events(Vec::new()).await.is_err() {
                break;
            }
        }
    }));

    let udp_rx_ready = matches!(
        tokio::time::timeout(Duration::from_millis(350), udp_receiver.recv_any_datagram(),).await,
        Ok(Ok(_))
    );

    tcp_writer
        .send(&ControlFrame::Pong(u64::from(udp_rx_ready)))
        .await?;

    // Wait for peer's UDP reachability verdict; propagate EOF, I/O errors, or timeout
    // cleanly so we never reuse a cancelled/desynchronized `TcpControlReader`.
    let udp_tx_ready = match recv_control_with_timeout(
        &mut tcp_reader,
        Duration::from_millis(1_500),
        "peer UDP probe Pong",
    )
    .await?
    {
        ControlFrame::Pong(flag) => flag != 0,
        _ => false,
    };
    drop(_punch_guard);

    Ok(PeerSession {
        local_info,
        remote_info,
        remote_pair_proof,
        transport: TransportKind::Ip,
        interface_name: None,
        peer_tcp_addr,
        peer_udp_addr,
        local_udp_addr,
        noise,
        tcp_reader,
        tcp_writer,
        udp_sender,
        udp_receiver,
        udp_tx_ready,
        udp_rx_ready,
        #[cfg(target_os = "macos")]
        _awdl_udp_listener: None,
    })
}

async fn recv_control_with_timeout(
    tcp_reader: &mut TcpControlReader,
    timeout: Duration,
    label: &'static str,
) -> Result<ControlFrame> {
    match tokio::time::timeout(timeout, tcp_reader.recv()).await {
        Ok(Ok(Some(frame))) => Ok(frame),
        Ok(Ok(None)) => Err(NetError::UnexpectedEof(label)),
        Ok(Err(e)) => Err(e),
        Err(_) => Err(NetError::HandshakeTimeout),
    }
}

async fn recv_remote_hello(
    tcp_reader: &mut TcpControlReader,
    timeout: Duration,
) -> Result<(PeerInfo, Option<[u8; 32]>)> {
    let remote_hello = recv_control_with_timeout(tcp_reader, timeout, "peer Hello").await?;
    match remote_hello {
        ControlFrame::Hello {
            version,
            host_id,
            host_name,
            os,
            displays,
            pair_proof,
        } => {
            if version != PROTOCOL_VERSION {
                return Err(NetError::Proto(
                    rimless_proto::ProtoError::UnsupportedVersion(version),
                ));
            }
            Ok((
                PeerInfo {
                    host_id,
                    host_name,
                    os,
                    displays,
                },
                pair_proof,
            ))
        }
        _ => Err(NetError::UnexpectedFrame("expected Hello")),
    }
}

async fn recv_remote_udp_port(
    tcp_reader: &mut TcpControlReader,
    expected_session_id: u32,
    timeout: Duration,
) -> Result<u16> {
    let remote_udp = recv_control_with_timeout(tcp_reader, timeout, "peer UdpEndpoint").await?;
    match remote_udp {
        ControlFrame::UdpEndpoint { port, session_id } => {
            if session_id != expected_session_id {
                return Err(NetError::InvalidDatagram(
                    "peer UdpEndpoint session_id mismatch",
                ));
            }
            validate_udp_port(port)
        }
        _ => Err(NetError::UnexpectedFrame("expected UdpEndpoint")),
    }
}

fn select_udp_bind_addr(peer_ip: IpAddr) -> SocketAddr {
    match peer_ip {
        IpAddr::V4(v4) if v4.is_loopback() => SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        IpAddr::V4(_) => SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0),
        IpAddr::V6(v6) if v6.is_loopback() => SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), 0),
        IpAddr::V6(_) => SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 0),
    }
}

/* ---------- macOS AWDL P2P Session Support ---------- */

/// macOS `Network.framework` P2P control listener advertising `_rimless._tcp` over BLE + AWDL / LAN.
#[cfg(target_os = "macos")]
pub struct AwdlControlListener {
    listener: AwdlTcpListener,
    local_keypair: StaticKeypair,
    auth: PairingAuth,
    config: TcpControlConfig,
}

#[cfg(target_os = "macos")]
impl AwdlControlListener {
    /// Binds a P2P TCP listener (`port = 0` chooses an ephemeral port).
    ///
    /// When `service_name` is `Some`, advertises `_rimless._tcp` over Bonjour P2P with TXT
    /// metadata derived from `local_info`.
    pub async fn bind(
        port: u16,
        service_name: Option<&str>,
        local_info: &PeerInfo,
        local_keypair: StaticKeypair,
        auth: PairingAuth,
        config: TcpControlConfig,
    ) -> Result<Self> {
        let ad = PeerAdvertisement::new(
            &local_info.host_id,
            &local_info.host_name,
            local_info.os,
            port,
        );
        let txt = build_txt_properties(&ad);
        let listener = AwdlTcpListener::bind(port, service_name, &txt).await?;
        Ok(Self {
            listener,
            local_keypair,
            auth,
            config,
        })
    }

    pub fn local_port(&self) -> u16 {
        self.listener.local_port()
    }

    pub fn service_name(&self) -> Option<&str> {
        self.listener.service_name()
    }
}

/// Accepts one incoming macOS AWDL P2P peer, completes `Noise_XX` authentication, and
/// establishes a bidirectional P2P UDP input flow over `Network.framework`.
#[cfg(target_os = "macos")]
pub async fn accept_peer_awdl(
    listener: &AwdlControlListener,
    local_info: PeerInfo,
) -> Result<PeerSession> {
    accept_peer_awdl_with_auth(listener, local_info, &listener.auth).await
}

/// Accepts one incoming macOS AWDL P2P peer using an explicit live [`PairingAuth`] (for
/// hot-reloaded pairing codes without restarting the AWDL listener).
#[cfg(target_os = "macos")]
pub async fn accept_peer_awdl_with_auth(
    listener: &AwdlControlListener,
    local_info: PeerInfo,
    auth: &PairingAuth,
) -> Result<PeerSession> {
    let auth = auth.clone();
    accept_peer_awdl_live(listener, move || local_info, move || auth).await
}

/// Accepts one incoming macOS AWDL P2P peer, sampling live `local_info` and `PairingAuth`
/// *after* the AWDL connection arrives so hot-reloaded device names, display topologies, and
/// pairing codes immediately apply to the very next incoming connection.
#[cfg(target_os = "macos")]
pub async fn accept_peer_awdl_live<FI, FA>(
    listener: &AwdlControlListener,
    local_info_fn: FI,
    auth_fn: FA,
) -> Result<PeerSession>
where
    FI: FnOnce() -> PeerInfo,
    FA: FnOnce() -> PairingAuth,
{
    let tcp_conn = listener
        .listener
        .accept(listener.config.handshake_timeout)
        .await?;
    let local_info = local_info_fn();
    let auth = auth_fn();
    let tcp_path = tcp_conn.path_info();
    let interface_name = tcp_path.interface_name.clone();
    let tcp_remote_sa = tcp_path.remote_sockaddr.clone();
    let conn =
        accept_awdl_control(tcp_conn, &listener.local_keypair, &auth, &listener.config).await?;

    let peer_tcp_addr = conn.peer_addr();
    let (mut tcp_reader, mut tcp_writer, noise) = conn.split();

    let fwd_listener = AwdlUdpListener::bind(0).await?;
    let local_udp_port = fwd_listener.local_port();

    let pair_proof = auth
        .mesh_pair_code()
        .and_then(|code| compute_pair_proof(noise.handshake_hash(), code).ok());

    let local_hello = ControlFrame::Hello {
        version: PROTOCOL_VERSION,
        host_id: local_info.host_id.clone(),
        host_name: local_info.host_name.clone(),
        os: local_info.os,
        displays: local_info.displays.clone(),
        pair_proof,
    };
    let local_udp = ControlFrame::UdpEndpoint {
        port: local_udp_port,
        session_id: noise.session_id(),
    };

    tcp_writer.send(&local_hello).await?;
    tcp_writer.send(&local_udp).await?;

    let (remote_info, remote_pair_proof) =
        recv_remote_hello(&mut tcp_reader, listener.config.handshake_timeout).await?;
    let _remote_udp_hint = recv_remote_udp_port(
        &mut tcp_reader,
        noise.session_id(),
        listener.config.handshake_timeout,
    )
    .await?;

    // Phase 1: Wait for an authenticated UDP punch datagram from the initiator on `fwd_listener`.
    let fwd = accept_authenticated_awdl_udp(
        &fwd_listener,
        &noise,
        listener.config.handshake_timeout,
        &mut tcp_writer,
        0,
    )
    .await?;

    // Receive initiator's Phase 1 bidirectional UDP verdict (`Ping(1)` = forward flow OK both ways;
    // `Ping(0)` = return ACK blocked, enter Phase 2 automatic reverse UDP probe).
    let phase1_ok = match recv_control_with_timeout(
        &mut tcp_reader,
        Duration::from_millis(1_500),
        "AWDL Phase 1 UDP verdict",
    )
    .await?
    {
        ControlFrame::Ping(flag) => flag != 0,
        _ => false,
    };

    if phase1_ok {
        return Ok(PeerSession {
            local_info,
            remote_info,
            remote_pair_proof,
            transport: TransportKind::Awdl,
            interface_name: fwd.interface_name.or(interface_name),
            peer_tcp_addr,
            peer_udp_addr: fwd.remote_addr,
            local_udp_addr: fwd.local_addr,
            noise,
            tcp_reader,
            tcp_writer,
            udp_sender: fwd.sender,
            udp_receiver: fwd.receiver,
            udp_tx_ready: true,
            udp_rx_ready: true,
            _awdl_udp_listener: Some(fwd_listener),
        });
    }

    // Phase 2: Forward `A -> B` UDP already succeeded, only `B -> A` return ACK was blocked.
    // Probe reverse direction (`B` dials `A`'s temporary `AwdlUdpListener`) to recover full
    // bidirectional UDP (either via the reverse flow or split dual-flow) before falling back to TCP.
    let rev_port = match recv_control_with_timeout(
        &mut tcp_reader,
        Duration::from_millis(1_500),
        "AWDL Phase 2 reverse UdpEndpoint",
    )
    .await?
    {
        ControlFrame::UdpEndpoint { port, session_id } if session_id == noise.session_id() => port,
        _ => 0,
    };

    let mut udp_sender = fwd.sender;
    let mut udp_receiver = fwd.receiver;
    let mut peer_udp_addr = fwd.remote_addr;
    let mut local_udp_addr = fwd.local_addr;
    let mut active_iface = fwd.interface_name;
    let mut kept_listener = Some(fwd_listener);
    let mut udp_tx_ready = false;
    let udp_rx_ready = true; // Phase 1 already proved `A -> B` UDP works.

    if rev_port > 0 {
        if let Some(peer_sa) = fwd.remote_sockaddr.or(tcp_remote_sa) {
            let rev_target = peer_sa.with_port(rev_port);
            match AwdlUdpConnection::connect_raw_addr(&rev_target, Duration::from_millis(1_000))
                .await
            {
                Ok(rev_conn) => {
                    let rev_path = rev_conn.path_info();
                    let rev_peer = rev_conn.remote_addr();
                    let rev_local = rev_conn.local_addr();
                    let (rev_sender, mut rev_receiver) = split_awdl_udp(rev_conn, noise.clone());

                    let punch_tx = rev_sender.clone();
                    let _punch_guard = AbortOnDrop(tokio::spawn(async move {
                        let mut ticker = tokio::time::interval(Duration::from_millis(40));
                        for _ in 0..250 {
                            ticker.tick().await;
                            if punch_tx.send_events(Vec::new()).await.is_err() {
                                break;
                            }
                        }
                    }));
                    let rev_res = recv_control_with_timeout(
                        &mut tcp_reader,
                        Duration::from_millis(1_800),
                        "AWDL Phase 2 reverse Pong",
                    )
                    .await;
                    drop(_punch_guard);
                    let rev_confirmed = matches!(rev_res?, ControlFrame::Pong(flag) if flag != 0);

                    if rev_confirmed {
                        // Reverse `B -> A` UDP succeeded! Check if reverse return (`A -> B`) also works.
                        let rev_both_ways = matches!(
                            tokio::time::timeout(
                                Duration::from_millis(250),
                                rev_receiver.recv_any_datagram(),
                            )
                            .await,
                            Ok(Ok(_))
                        );
                        udp_tx_ready = true;
                        if rev_both_ways {
                            tcp_writer.send(&ControlFrame::Ping(2)).await?;
                            udp_sender = rev_sender;
                            udp_receiver = rev_receiver;
                            peer_udp_addr = rev_peer;
                            local_udp_addr = rev_local;
                            active_iface = rev_path.interface_name.or(active_iface);
                            kept_listener = None;
                        } else {
                            // Split dual-flow: `B -> A` uses `rev_sender`, `A -> B` keeps `fwd_receiver`.
                            tcp_writer.send(&ControlFrame::Ping(3)).await?;
                            udp_sender = rev_sender;
                            peer_udp_addr = rev_peer;
                        }
                    }
                }
                Err(err) => {
                    tracing::debug!(%err, "reverse AWDL UDP connect failed; draining peer verdict");
                    let _ = recv_control_with_timeout(
                        &mut tcp_reader,
                        Duration::from_millis(1_800),
                        "AWDL Phase 2 reverse Pong drain",
                    )
                    .await?;
                }
            }
        } else {
            let _ = recv_control_with_timeout(
                &mut tcp_reader,
                Duration::from_millis(1_800),
                "AWDL Phase 2 reverse Pong drain",
            )
            .await?;
        }
    }

    Ok(PeerSession {
        local_info,
        remote_info,
        remote_pair_proof,
        transport: TransportKind::Awdl,
        interface_name: active_iface.or(interface_name),
        peer_tcp_addr,
        peer_udp_addr,
        local_udp_addr,
        noise,
        tcp_reader,
        tcp_writer,
        udp_sender,
        udp_receiver,
        udp_tx_ready,
        udp_rx_ready,
        _awdl_udp_listener: kept_listener,
    })
}

#[cfg(target_os = "macos")]
struct AcceptedAwdlUdp {
    sender: UdpInputSender,
    receiver: UdpInputReceiver,
    remote_addr: SocketAddr,
    local_addr: SocketAddr,
    interface_name: Option<String>,
    remote_sockaddr: Option<RawSockAddr>,
}

/// Accepts and authenticates one incoming AWDL UDP punch flow on `udp_listener`, sends 4
/// return UDP ACKs across 60ms, and confirms via `ControlFrame::Pong(pong_flag)`.
#[cfg(target_os = "macos")]
async fn accept_authenticated_awdl_udp(
    udp_listener: &AwdlUdpListener,
    noise: &NoiseSession,
    timeout: Duration,
    tcp_writer: &mut TcpControlWriter,
    pong_flag: u64,
) -> Result<AcceptedAwdlUdp> {
    let deadline = Instant::now() + timeout;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(NetError::HandshakeTimeout);
        }

        let udp_conn = udp_listener.accept(remaining).await?;
        let udp_path = udp_conn.path_info();
        let remote_addr = udp_conn.remote_addr();
        let local_addr = udp_conn.local_addr();
        let (udp_sender, mut udp_receiver) = split_awdl_udp(udp_conn, noise.clone());

        let auth_wait = deadline.saturating_duration_since(Instant::now());
        match tokio::time::timeout(auth_wait, udp_receiver.recv_any_datagram()).await {
            Ok(Ok((_punch, _from))) => {
                for delay_ms in [0u64, 15, 20, 25] {
                    if delay_ms > 0 {
                        tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                    }
                    let _ = udp_sender.send_events(Vec::new()).await;
                }
                tcp_writer.send(&ControlFrame::Pong(pong_flag)).await?;
                return Ok(AcceptedAwdlUdp {
                    sender: udp_sender,
                    receiver: udp_receiver,
                    remote_addr,
                    local_addr,
                    interface_name: udp_path.interface_name,
                    remote_sockaddr: udp_path.remote_sockaddr,
                });
            }
            Ok(Err(err)) => {
                tracing::debug!(%err, "ignoring non-session incoming AWDL UDP flow");
                continue;
            }
            Err(_) => return Err(NetError::HandshakeTimeout),
        }
    }
}

/// Connects to a named Bonjour `_rimless._tcp` service over macOS `Network.framework` P2P
/// (automatically using LAN when available or BLE + AWDL across separate Wi-Fi networks).
#[cfg(target_os = "macos")]
pub async fn connect_peer_awdl_service(
    service_name: &str,
    local_keypair: &StaticKeypair,
    auth: &PairingAuth,
    config: &TcpControlConfig,
    local_info: PeerInfo,
) -> Result<PeerSession> {
    let tcp_conn =
        AwdlTcpConnection::connect_bonjour(service_name, config.handshake_timeout).await?;
    connect_awdl_established(tcp_conn, local_keypair, auth, config, local_info).await
}

/// Discovers a nearby Rimless peer over macOS Bonjour P2P (AWDL + LAN) and connects immediately
/// once the first matching peer appears, keeping the browser active during TCP resolution so
/// `awdl0` remains warm.
#[cfg(target_os = "macos")]
pub async fn connect_peer_awdl_auto(
    discover_timeout: Duration,
    local_keypair: &StaticKeypair,
    auth: &PairingAuth,
    config: &TcpControlConfig,
    local_info: PeerInfo,
) -> Result<PeerSession> {
    let browser = AwdlBrowser::start(Some(local_info.host_id.clone())).await?;
    let deadline = Instant::now() + discover_timeout;

    let target = loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(NetError::Awdl(
                "no nearby Rimless AWDL peers discovered before timeout".into(),
            ));
        }
        match tokio::time::timeout(remaining, browser.next_event()).await {
            Ok(Some(AwdlDiscoveryEvent::Found(peer))) => break peer,
            Ok(Some(AwdlDiscoveryEvent::Removed { .. })) => continue,
            Ok(None) | Err(_) => {
                return Err(NetError::Awdl(
                    "no nearby Rimless AWDL peers discovered before timeout".into(),
                ));
            }
        }
    };

    tracing::info!(
        service = %target.service_name,
        interfaces = ?target.interfaces,
        "selected discovered AWDL peer"
    );
    let session = connect_peer_awdl_service(
        &target.service_name,
        local_keypair,
        auth,
        config,
        local_info,
    )
    .await?;
    drop(browser);
    Ok(session)
}

/// Connects directly to a resolved `RawSockAddr` over `Network.framework` P2P (useful for tests & loopback bench).
#[cfg(target_os = "macos")]
pub async fn connect_peer_awdl_addr(
    addr: &RawSockAddr,
    local_keypair: &StaticKeypair,
    auth: &PairingAuth,
    config: &TcpControlConfig,
    local_info: PeerInfo,
) -> Result<PeerSession> {
    let tcp_conn = AwdlTcpConnection::connect_raw_addr(addr, config.handshake_timeout).await?;
    connect_awdl_established(tcp_conn, local_keypair, auth, config, local_info).await
}

#[cfg(target_os = "macos")]
async fn connect_awdl_established(
    tcp_conn: AwdlTcpConnection,
    local_keypair: &StaticKeypair,
    auth: &PairingAuth,
    config: &TcpControlConfig,
    local_info: PeerInfo,
) -> Result<PeerSession> {
    let tcp_path = tcp_conn.path_info();
    tracing::debug!(
        iface = ?tcp_path.interface_name,
        remote = ?tcp_path.remote_addr,
        local = ?tcp_path.local_addr,
        "client AWDL TCP connected"
    );
    let remote_sa = tcp_path.remote_sockaddr.clone().ok_or_else(|| {
        NetError::Awdl("missing resolved remote sockaddr on AWDL TCP path".into())
    })?;
    let interface_name = tcp_path.interface_name.clone();

    let conn = initiate_awdl_control(tcp_conn, local_keypair, auth, config).await?;
    tracing::debug!("client AWDL Noise_XX control handshake complete");
    let peer_tcp_addr = conn.peer_addr();
    let (mut tcp_reader, mut tcp_writer, noise) = conn.split();

    let pair_proof = auth
        .mesh_pair_code()
        .and_then(|code| compute_pair_proof(noise.handshake_hash(), code).ok());

    let local_hello = ControlFrame::Hello {
        version: PROTOCOL_VERSION,
        host_id: local_info.host_id.clone(),
        host_name: local_info.host_name.clone(),
        os: local_info.os,
        displays: local_info.displays.clone(),
        pair_proof,
    };
    tcp_writer.send(&local_hello).await?;

    let (remote_info, remote_pair_proof) =
        recv_remote_hello(&mut tcp_reader, config.handshake_timeout).await?;
    let remote_udp_port = recv_remote_udp_port(
        &mut tcp_reader,
        noise.session_id(),
        config.handshake_timeout,
    )
    .await?;
    tracing::debug!(remote_udp_port, "client negotiated AWDL UDP port");

    // Open P2P UDP connection targeting the exact peer sockaddr (preserving awdl0 sin6_scope_id).
    let udp_target = remote_sa.with_port(remote_udp_port);
    let udp_conn =
        AwdlUdpConnection::connect_raw_addr(&udp_target, config.handshake_timeout).await?;
    tracing::debug!(
        remote = %udp_conn.remote_addr(),
        local = %udp_conn.local_addr(),
        "client AWDL UDP nw_connection ready; starting punch"
    );
    let udp_path = udp_conn.path_info();
    let peer_udp_addr = udp_conn.remote_addr();
    let local_udp_addr = udp_conn.local_addr();

    let local_udp = ControlFrame::UdpEndpoint {
        port: local_udp_addr.port().max(1),
        session_id: noise.session_id(),
    };
    tcp_writer.send(&local_udp).await?;

    let (udp_sender, mut udp_receiver) = split_awdl_udp(udp_conn, noise.clone());

    // Authenticated UDP punch with reliable TCP Pong(0) confirmation: keeps punching every 40ms
    // until responder authenticates our UDP flow and confirms over TCP.
    let punch_sender = udp_sender.clone();
    let _punch_guard = AbortOnDrop(tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_millis(40));
        for _ in 0..250 {
            ticker.tick().await;
            if punch_sender.send_events(Vec::new()).await.is_err() {
                break;
            }
        }
    }));

    let confirm_res = tokio::time::timeout(config.handshake_timeout, tcp_reader.recv()).await;
    drop(_punch_guard);
    match confirm_res {
        Ok(Ok(Some(ControlFrame::Pong(_)))) => {}
        Ok(Ok(Some(other))) => {
            return Err(NetError::Awdl(format!(
                "expected Pong UDP punch confirmation, got {other:?}"
            )));
        }
        Ok(Ok(None)) => {
            return Err(NetError::Awdl(
                "peer closed TCP connection during AWDL UDP punch".into(),
            ));
        }
        Ok(Err(err)) => return Err(err),
        Err(_) => return Err(NetError::HandshakeTimeout),
    }

    // Phase 1 verdict: check whether responder's UDP ACKs reached us over the return AWDL path.
    let phase1_ok = matches!(
        tokio::time::timeout(Duration::from_millis(300), udp_receiver.recv_any_datagram()).await,
        Ok(Ok(_))
    );
    if phase1_ok {
        tcp_writer.send(&ControlFrame::Ping(1)).await?;
        return Ok(PeerSession {
            local_info,
            remote_info,
            remote_pair_proof,
            transport: TransportKind::Awdl,
            interface_name: udp_path.interface_name.or(interface_name),
            peer_tcp_addr,
            peer_udp_addr,
            local_udp_addr,
            noise,
            tcp_reader,
            tcp_writer,
            udp_sender,
            udp_receiver,
            udp_tx_ready: true,
            udp_rx_ready: true,
            #[cfg(target_os = "macos")]
            _awdl_udp_listener: None,
        });
    }

    // Phase 2: Forward `A -> B` UDP already succeeded (confirmed by `Pong(0)`), only the return
    // `B -> A` ACK was blocked. Open a reverse `AwdlUdpListener` and let `B` punch back so we
    // automatically recover bidirectional UDP (reverse flow or split dual-flow) whenever possible,
    // and otherwise still keep `A -> B` on pure UDP (`udp_tx_ready = true, udp_rx_ready = false`).
    let mut active_sender = udp_sender;
    let mut active_receiver = udp_receiver;
    let mut active_peer_udp = peer_udp_addr;
    let mut active_local_udp = local_udp_addr;
    let mut active_iface = udp_path.interface_name;
    let mut kept_listener = None;
    let udp_tx_ready = true;
    let mut udp_rx_ready = false;

    tcp_writer.send(&ControlFrame::Ping(0)).await?;
    match AwdlUdpListener::bind(0).await {
        Ok(rev_listener) => {
            let rev_port = rev_listener.local_port();
            tcp_writer
                .send(&ControlFrame::UdpEndpoint {
                    port: rev_port,
                    session_id: noise.session_id(),
                })
                .await?;

            match accept_authenticated_awdl_udp(
                &rev_listener,
                &noise,
                Duration::from_millis(1_200),
                &mut tcp_writer,
                1,
            )
            .await
            {
                Ok(rev) => {
                    // Responder punched through to us! Wait for responder's flow mode verdict:
                    // `Ping(2)` = full reverse flow; `Ping(3)` = split dual-flow.
                    let mode = match recv_control_with_timeout(
                        &mut tcp_reader,
                        Duration::from_millis(1_500),
                        "AWDL Phase 2 flow verdict",
                    )
                    .await?
                    {
                        ControlFrame::Ping(m) => m,
                        _ => 3,
                    };
                    udp_rx_ready = true;
                    kept_listener = Some(rev_listener);
                    if mode == 2 {
                        active_sender = rev.sender;
                        active_receiver = rev.receiver;
                        active_peer_udp = rev.remote_addr;
                        active_local_udp = rev.local_addr;
                        active_iface = rev.interface_name.or(active_iface);
                    } else {
                        // Split dual-flow: keep `fwd_sender` for `A -> B`, use `rev.receiver` for `B -> A`.
                        active_receiver = rev.receiver;
                        active_local_udp = rev.local_addr;
                    }
                }
                Err(_) => {
                    // Inbound UDP to initiator is blocked; inform responder so it uses TCP fallback
                    // for `B -> A` while initiator keeps pure UDP for `A -> B`.
                    let _ = tcp_writer.send(&ControlFrame::Pong(0)).await;
                }
            }
        }
        Err(_) => {
            tcp_writer
                .send(&ControlFrame::UdpEndpoint {
                    port: 0,
                    session_id: noise.session_id(),
                })
                .await?;
        }
    }

    Ok(PeerSession {
        local_info,
        remote_info,
        remote_pair_proof,
        transport: TransportKind::Awdl,
        interface_name: active_iface.or(interface_name),
        peer_tcp_addr,
        peer_udp_addr: active_peer_udp,
        local_udp_addr: active_local_udp,
        noise,
        tcp_reader,
        tcp_writer,
        udp_sender: active_sender,
        udp_receiver: active_receiver,
        udp_tx_ready,
        udp_rx_ready,
        #[cfg(target_os = "macos")]
        _awdl_udp_listener: kept_listener,
    })
}

#[cfg(test)]
mod tests {
    use rimless_proto::InputEvent;

    use super::*;

    #[tokio::test]
    async fn full_peer_session_negotiates_tcp_and_udp() {
        let server_kp = StaticKeypair::generate().unwrap();
        let client_kp = StaticKeypair::generate().unwrap();
        let auth = PairingAuth::from_code("314159");

        let listener = TcpControlListener::bind(
            "127.0.0.1:0",
            server_kp,
            auth.clone(),
            TcpControlConfig::default(),
        )
        .await
        .unwrap();
        let addr = listener.local_addr().unwrap();

        let server_info = PeerInfo {
            host_id: "win-desk".into(),
            host_name: "Windows Desk".into(),
            os: OsKind::Windows,
            displays: vec![],
        };
        let client_info = PeerInfo {
            host_id: "mac-pro".into(),
            host_name: "MacBook Pro".into(),
            os: OsKind::MacOS,
            displays: vec![],
        };

        let srv = tokio::spawn(async move { accept_peer(&listener, server_info).await.unwrap() });
        let mut client_sess = connect_peer(
            addr,
            &client_kp,
            &auth,
            &TcpControlConfig::default(),
            client_info,
        )
        .await
        .unwrap();
        let mut server_sess = srv.await.unwrap();

        assert_eq!(client_sess.transport, TransportKind::Ip);
        assert_eq!(client_sess.remote_info.host_id, "win-desk");
        assert_eq!(server_sess.remote_info.host_id, "mac-pro");
        assert_eq!(client_sess.input_transport_label(), "udp");
        assert_eq!(server_sess.input_transport_label(), "udp");
        assert_eq!(
            client_sess.noise.session_id(),
            server_sess.noise.session_id()
        );

        // Verify UDP input path works immediately after negotiation
        client_sess
            .udp_sender
            .send_events(vec![InputEvent::MouseMoveRel { dx: 7.5, dy: -3.0 }])
            .await
            .unwrap();
        let (dgram, _) = server_sess.udp_receiver.recv_datagram().await.unwrap();
        assert_eq!(
            dgram.events,
            vec![InputEvent::MouseMoveRel { dx: 7.5, dy: -3.0 }]
        );

        // Verify TCP control path works concurrently
        server_sess
            .tcp_writer
            .send(&ControlFrame::ClipboardText("synced!".into()))
            .await
            .unwrap();
        assert_eq!(
            client_sess.tcp_reader.recv().await.unwrap(),
            Some(ControlFrame::ClipboardText("synced!".into()))
        );
    }

    #[tokio::test]
    async fn ip_session_falls_back_to_tcp_when_peer_reports_blocked_udp() {
        let server_kp = StaticKeypair::generate().unwrap();
        let client_kp = StaticKeypair::generate().unwrap();
        let auth = PairingAuth::from_code("654321");

        let listener = TcpControlListener::bind(
            "127.0.0.1:0",
            server_kp,
            auth.clone(),
            TcpControlConfig::default(),
        )
        .await
        .unwrap();
        let addr = listener.local_addr().unwrap();

        // Simulate a peer behind a strict firewall that never receives UDP (`Pong(0)`).
        let srv = tokio::spawn(async move {
            let conn = listener.accept().await.unwrap();
            let (mut r, mut w, noise) = conn.split();
            let _hello = r.recv().await.unwrap().unwrap();
            let _udp = r.recv().await.unwrap().unwrap();
            w.send(&ControlFrame::Hello {
                version: PROTOCOL_VERSION,
                host_id: "firewalled-mac".into(),
                host_name: "Firewalled Mac".into(),
                os: OsKind::MacOS,
                displays: vec![],
                pair_proof: None,
            })
            .await
            .unwrap();
            w.send(&ControlFrame::UdpEndpoint {
                port: 9, // discard port -> no UDP replies
                session_id: noise.session_id(),
            })
            .await
            .unwrap();
            let _peer_verdict = r.recv().await.unwrap().unwrap();
            w.send(&ControlFrame::Pong(0)).await.unwrap();
        });

        let client_info = PeerInfo {
            host_id: "win-pc".into(),
            host_name: "Win PC".into(),
            os: OsKind::Windows,
            displays: vec![],
        };
        let sess = connect_peer(
            addr,
            &client_kp,
            &auth,
            &TcpControlConfig::default(),
            client_info,
        )
        .await
        .unwrap();
        srv.await.unwrap();

        assert!(!sess.udp_tx_ready);
        assert!(!sess.udp_rx_ready);
        assert_eq!(sess.input_transport_label(), "tcp-fallback");
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn full_awdl_peer_session_negotiates_tcp_and_bidirectional_udp() {
        let server_kp = StaticKeypair::generate().unwrap();
        let client_kp = StaticKeypair::generate().unwrap();
        let auth = PairingAuth::from_code("271828");

        let server_info = PeerInfo {
            host_id: "mac-work".into(),
            host_name: "Work MacBook".into(),
            os: OsKind::MacOS,
            displays: vec![],
        };
        let client_info = PeerInfo {
            host_id: "mac-personal".into(),
            host_name: "Personal MacBook".into(),
            os: OsKind::MacOS,
            displays: vec![],
        };

        let listener = AwdlControlListener::bind(
            0,
            None,
            &server_info,
            server_kp,
            auth.clone(),
            TcpControlConfig::default(),
        )
        .await
        .unwrap();
        let port = listener.local_port();

        let srv =
            tokio::spawn(async move { accept_peer_awdl(&listener, server_info).await.unwrap() });
        let target =
            RawSockAddr::from_socket_addr(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port));
        let mut client_sess = connect_peer_awdl_addr(
            &target,
            &client_kp,
            &auth,
            &TcpControlConfig::default(),
            client_info,
        )
        .await
        .unwrap();
        let mut server_sess = srv.await.unwrap();

        assert_eq!(client_sess.transport, TransportKind::Awdl);
        assert_eq!(server_sess.transport, TransportKind::Awdl);
        assert_eq!(client_sess.input_transport_label(), "udp");
        assert_eq!(server_sess.input_transport_label(), "udp");
        assert_eq!(client_sess.noise.sas_code(), server_sess.noise.sas_code());

        // Bidirectional UDP works immediately in both directions (client -> server and server -> client).
        client_sess
            .udp_sender
            .send_events(vec![InputEvent::MouseMoveRel { dx: 11.0, dy: -2.5 }])
            .await
            .unwrap();
        let (dgram, _) = server_sess.udp_receiver.recv_datagram().await.unwrap();
        assert_eq!(
            dgram.events,
            vec![InputEvent::MouseMoveRel { dx: 11.0, dy: -2.5 }]
        );

        server_sess
            .udp_sender
            .send_events(vec![InputEvent::MouseMoveRel { dx: -4.0, dy: 8.0 }])
            .await
            .unwrap();
        let (reply, _) = client_sess.udp_receiver.recv_datagram().await.unwrap();
        assert_eq!(
            reply.events,
            vec![InputEvent::MouseMoveRel { dx: -4.0, dy: 8.0 }]
        );

        // Concurrent encrypted TCP control frame works cleanly.
        client_sess
            .tcp_writer
            .send(&ControlFrame::ClipboardText("awdl-clipboard-sync".into()))
            .await
            .unwrap();
        assert_eq!(
            server_sess.tcp_reader.recv().await.unwrap(),
            Some(ControlFrame::ClipboardText("awdl-clipboard-sync".into()))
        );
    }
}
