#[cfg(all(target_os = "macos", feature = "awdl"))]
pub mod awdl;
pub mod bench;
pub mod clipboard;
pub mod coalesce;
pub mod crypto;
pub mod discovery;
pub mod error;
pub mod session;
pub mod tcp;
pub mod udp;

#[cfg(all(target_os = "macos", feature = "awdl"))]
pub use awdl::{
    discover_awdl_peers, AwdlBrowser, AwdlDiscoveryEvent, AwdlPathInfo, AwdlPeer,
    AwdlTcpConnection, AwdlTcpListener, AwdlUdpConnection, AwdlUdpListener, RawSockAddr,
    AWDL_SERVICE_TYPE,
};
#[cfg(all(target_os = "macos", feature = "awdl"))]
pub use bench::{run_awdl_bench_client, run_awdl_bench_server, run_awdl_loopback_bench};
pub use bench::{
    run_bench_client, run_bench_server, run_loopback_bench, BenchConfig, BenchReport, LatencyStats,
};
pub use clipboard::{ClipboardSync, DEFAULT_MAX_CLIPBOARD_BYTES};
pub use coalesce::{CoalesceConfig, CoalesceStats, InputCoalescer};
pub use crypto::{
    compute_pair_proof, derive_pairing_psk, verify_pair_proof, NoiseSession, PairingAuth,
    StaticKeypair, DOMAIN_UDP_BIT, NOISE_PATTERN_XX,
};
pub use discovery::{
    discover_peers, DiscoveredPeer, DiscoveryEvent, MdnsAdvertiser, MdnsBrowser, PeerAdvertisement,
    SERVICE_TYPE,
};
pub use error::{NetError, Result};
pub use session::{
    accept_peer, accept_peer_live, accept_pending_ip, connect_peer, connect_peer_with_version,
    PeerInfo, PeerSession, PendingIpAccept, TransportKind,
};
#[cfg(all(target_os = "macos", feature = "awdl"))]
pub use session::{
    accept_peer_awdl, accept_peer_awdl_live, accept_pending_awdl, connect_peer_awdl_addr,
    connect_peer_awdl_auto, connect_peer_awdl_service, connect_peer_awdl_service_with_version,
    AwdlControlListener, PendingAwdlAccept,
};
pub use tcp::{
    connect_control, connect_control_with_version, TcpControlConfig, TcpControlConnection,
    TcpControlListener, TcpControlReader, TcpControlWriter, DEFAULT_HANDSHAKE_TIMEOUT,
    DEFAULT_MAX_CONTROL_FRAME_BYTES,
};
pub use udp::{
    spawn_coalesced_sender, UdpDropReason, UdpInputChannel, UdpInputReceiver, UdpInputSender,
    UdpRecvStats, UdpSendStats, UDP_HEADER_LEN,
};
