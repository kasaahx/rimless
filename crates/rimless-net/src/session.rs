use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
#[cfg(target_os = "macos")]
use std::time::{Duration, Instant};

use rimless_proto::{ControlFrame, DisplayDescriptor, OsKind, PROTOCOL_VERSION};
use serde::{Deserialize, Serialize};
use tokio::net::ToSocketAddrs;

#[cfg(target_os = "macos")]
use crate::awdl::{
    AwdlBrowser, AwdlDiscoveryEvent, AwdlTcpConnection, AwdlTcpListener, AwdlUdpConnection,
    AwdlUdpListener, RawSockAddr,
};
use crate::crypto::{NoiseSession, PairingAuth, StaticKeypair};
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
    /// `true` when bidirectional UDP datagrams were verified (or assumed on standard IP);
    /// `false` when one direction of UDP was blocked (e.g. corporate firewall / asymmetric AWDL),
    /// telling the daemon to automatically carry coalesced input over encrypted `TCP_NODELAY`.
    pub udp_bidirectional: bool,
    /// Keeps the per-session macOS `Network.framework` UDP `nw_listener` alive for the full
    /// session lifetime so cancelling it does not tear down `awdl0` UDP port delivery.
    #[cfg(target_os = "macos")]
    pub _awdl_udp_listener: Option<AwdlUdpListener>,
}

/// Accepts one incoming peer on `listener`, completes `Noise_XX` authentication, and
/// negotiates `Hello` + `UdpEndpoint`.
pub async fn accept_peer(
    listener: &TcpControlListener,
    local_info: PeerInfo,
) -> Result<PeerSession> {
    let conn = listener.accept().await?;
    negotiate_session(conn, local_info).await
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
    negotiate_session(conn, local_info).await
}

async fn negotiate_session(
    conn: TcpControlConnection,
    local_info: PeerInfo,
) -> Result<PeerSession> {
    let peer_tcp_addr = conn.peer_addr();
    let (mut tcp_reader, mut tcp_writer, noise) = conn.split();

    // Bind local UDP socket on the matching IP family (using loopback when peer is loopback
    // to avoid unnecessary OS firewall prompts during local benchmarks and tests).
    let udp_bind_addr = select_udp_bind_addr(peer_tcp_addr.ip());
    let udp_channel = UdpInputChannel::bind(udp_bind_addr, noise.clone()).await?;
    let local_udp_addr = udp_channel.local_addr()?;

    let local_hello = ControlFrame::Hello {
        version: PROTOCOL_VERSION,
        host_id: local_info.host_id.clone(),
        host_name: local_info.host_name.clone(),
        os: local_info.os,
        displays: local_info.displays.clone(),
    };
    let local_udp = ControlFrame::UdpEndpoint {
        port: local_udp_addr.port(),
        session_id: noise.session_id(),
    };

    // Send both small setup frames before awaiting peer frames (single-RTT negotiation).
    tcp_writer.send(&local_hello).await?;
    tcp_writer.send(&local_udp).await?;

    let remote_info = recv_remote_hello(&mut tcp_reader).await?;
    let remote_udp_port = recv_remote_udp_port(&mut tcp_reader, noise.session_id()).await?;

    let peer_udp_addr = SocketAddr::new(peer_tcp_addr.ip(), remote_udp_port);
    let (udp_sender, udp_receiver) = udp_channel.split(peer_udp_addr);

    Ok(PeerSession {
        local_info,
        remote_info,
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
        udp_bidirectional: true,
        #[cfg(target_os = "macos")]
        _awdl_udp_listener: None,
    })
}

async fn recv_remote_hello(tcp_reader: &mut TcpControlReader) -> Result<PeerInfo> {
    let remote_hello = tcp_reader
        .recv()
        .await?
        .ok_or(NetError::UnexpectedEof("peer Hello"))?;
    match remote_hello {
        ControlFrame::Hello {
            version,
            host_id,
            host_name,
            os,
            displays,
        } => {
            if version != PROTOCOL_VERSION {
                return Err(NetError::Proto(
                    rimless_proto::ProtoError::UnsupportedVersion(version),
                ));
            }
            Ok(PeerInfo {
                host_id,
                host_name,
                os,
                displays,
            })
        }
        _ => Err(NetError::UnexpectedFrame("expected Hello")),
    }
}

async fn recv_remote_udp_port(
    tcp_reader: &mut TcpControlReader,
    expected_session_id: u32,
) -> Result<u16> {
    let remote_udp = tcp_reader
        .recv()
        .await?
        .ok_or(NetError::UnexpectedEof("peer UdpEndpoint"))?;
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
    let tcp_conn = listener
        .listener
        .accept(listener.config.handshake_timeout)
        .await?;
    let tcp_path = tcp_conn.path_info();
    let interface_name = tcp_path.interface_name.clone();
    let conn = accept_awdl_control(
        tcp_conn,
        &listener.local_keypair,
        &listener.auth,
        &listener.config,
    )
    .await?;

    let peer_tcp_addr = conn.peer_addr();
    let (mut tcp_reader, mut tcp_writer, noise) = conn.split();

    let udp_listener = AwdlUdpListener::bind(0).await?;
    let local_udp_port = udp_listener.local_port();

    let local_hello = ControlFrame::Hello {
        version: PROTOCOL_VERSION,
        host_id: local_info.host_id.clone(),
        host_name: local_info.host_name.clone(),
        os: local_info.os,
        displays: local_info.displays.clone(),
    };
    let local_udp = ControlFrame::UdpEndpoint {
        port: local_udp_port,
        session_id: noise.session_id(),
    };

    tcp_writer.send(&local_hello).await?;
    tcp_writer.send(&local_udp).await?;

    let remote_info = recv_remote_hello(&mut tcp_reader).await?;
    let _remote_udp_hint = recv_remote_udp_port(&mut tcp_reader, noise.session_id()).await?;

    // Wait for an authenticated UDP punch datagram from the initiator on the P2P UDP listener.
    let deadline = Instant::now() + listener.config.handshake_timeout;
    let (udp_sender, udp_receiver, peer_udp_addr, local_udp_addr, udp_iface) = loop {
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
                // Authenticated! Send 4 empty-event UDP ACKs across 60ms so the initiator can
                // verify whether the return AWDL UDP path is open, plus TCP Pong(0) confirmation.
                for delay_ms in [0u64, 15, 20, 25] {
                    if delay_ms > 0 {
                        tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                    }
                    let _ = udp_sender.send_events(Vec::new()).await;
                }
                tcp_writer.send(&ControlFrame::Pong(0)).await?;
                break (
                    udp_sender,
                    udp_receiver,
                    remote_addr,
                    local_addr,
                    udp_path.interface_name,
                );
            }
            Ok(Err(err)) => {
                tracing::debug!(%err, "ignoring non-session incoming AWDL UDP flow");
                continue;
            }
            Err(_) => return Err(NetError::HandshakeTimeout),
        }
    };

    // Receive initiator's bidirectional UDP probe verdict (`Ping(1)` = UDP OK, `Ping(0)` = use TCP input fallback).
    let udp_bidirectional =
        match tokio::time::timeout(Duration::from_millis(800), tcp_reader.recv()).await {
            Ok(Ok(Some(ControlFrame::Ping(flag)))) => flag != 0,
            _ => false,
        };

    Ok(PeerSession {
        local_info,
        remote_info,
        transport: TransportKind::Awdl,
        interface_name: udp_iface.or(interface_name),
        peer_tcp_addr,
        peer_udp_addr,
        local_udp_addr,
        noise,
        tcp_reader,
        tcp_writer,
        udp_sender,
        udp_receiver,
        udp_bidirectional,
        _awdl_udp_listener: Some(udp_listener),
    })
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

    let local_hello = ControlFrame::Hello {
        version: PROTOCOL_VERSION,
        host_id: local_info.host_id.clone(),
        host_name: local_info.host_name.clone(),
        os: local_info.os,
        displays: local_info.displays.clone(),
    };
    tcp_writer.send(&local_hello).await?;

    let remote_info = recv_remote_hello(&mut tcp_reader).await?;
    let remote_udp_port = recv_remote_udp_port(&mut tcp_reader, noise.session_id()).await?;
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
    let punch_task = tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_millis(40));
        loop {
            ticker.tick().await;
            if punch_sender.send_events(Vec::new()).await.is_err() {
                break;
            }
        }
    });

    let confirm_res = tokio::time::timeout(config.handshake_timeout, tcp_reader.recv()).await;
    punch_task.abort();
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

    // Verify whether responder's UDP ACKs actually reached us over the return AWDL path.
    // If blocked (e.g. corporate firewall / asymmetric awdl0), report `Ping(0)` so both sides
    // cleanly switch coalesced input batches to the encrypted TCP_NODELAY channel.
    let udp_bidirectional = matches!(
        tokio::time::timeout(Duration::from_millis(300), udp_receiver.recv_any_datagram()).await,
        Ok(Ok(_))
    );
    tcp_writer
        .send(&ControlFrame::Ping(u64::from(udp_bidirectional)))
        .await?;

    Ok(PeerSession {
        local_info,
        remote_info,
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
        udp_bidirectional,
        #[cfg(target_os = "macos")]
        _awdl_udp_listener: None,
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
