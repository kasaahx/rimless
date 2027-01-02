use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(virtual_only)]
use crate::virtual_io::Injector as InputInjector;
use rimless_driver::{
    install_cursor_panic_hook, monotonic_now_ms, restore_local_cursor, CaptureHandle,
    CaptureSafety, CapturedEvent, InputSink,
};
#[cfg(not(virtual_only))]
use rimless_driver::{start_capture_with_safety, InputInjector};
#[cfg(all(target_os = "macos", feature = "native"))]
use rimless_driver::{start_multitouch_gestures, MultitouchHandle, MultitouchOutputMode};
#[cfg(all(target_os = "macos", feature = "awdl"))]
use rimless_net::{
    accept_pending_awdl, connect_peer_awdl_service, AwdlBrowser, AwdlControlListener,
    AwdlDiscoveryEvent,
};
use rimless_net::{
    accept_pending_ip, connect_peer, spawn_coalesced_sender, verify_pair_proof, ClipboardSync,
    CoalesceConfig, DiscoveryEvent, InputCoalescer, MdnsAdvertiser, MdnsBrowser, PairingAuth,
    PeerAdvertisement, PeerInfo, PeerSession, StaticKeypair, TcpControlConfig, TcpControlListener,
    TransportKind, UdpInputSender, DEFAULT_MAX_CLIPBOARD_BYTES,
};
use rimless_proto::{
    ControlFrame, Edge, InputDatagram, InputEvent, ProtocolCapabilities, TrackpadGesture,
};
use rimless_topology::SeamAlign;
use tokio::sync::{mpsc, Mutex, Notify, OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinHandle;

use crate::clipboard_history::{
    ClipboardEntryKind, ClipboardEntryPayload, ClipboardHistoryQuery, ClipboardHistoryStore,
    ClipboardSource,
};
use crate::config::{DaemonConfig, GestureMode, PeerDirection, SafetyConfig};
use crate::ipc::{
    discovery_removal_matches, DaemonStatusSnapshot, DiscoveredPeerRecord, FileTransferSummary,
    IpcCommand, IpcRequest, IpcResponse, KnownPeerSummary, PendingPeerSummary, RemotePeerSummary,
};
use crate::kvm::{KvmAction, KvmEngine};
use crate::logbuf;
use crate::transfer::{
    FileTransferManager, TransferReply, FILE_READ_WINDOW_CHUNKS, MAX_FILE_TRANSFER_BYTES,
};

/// Evict a half-open peer link (e.g. after display sleep / wake or AWDL radio reset) when zero
/// TCP frames or UDP datagrams arrive for 8 seconds despite 1-second heartbeats.
const PEER_IDLE_TIMEOUT_MS: u64 = 8_000;
/// Maximum number of unapproved incoming peers held concurrently in the approval queue.
const MAX_PENDING_PEERS: usize = 16;
/// Automatically expire unanswered local pairing approval requests after 2 minutes.
const PENDING_PEER_TTL: Duration = Duration::from_secs(120);
/// Cooldown after explicitly rejecting a peer so it cannot immediately spam approval prompts.
const REJECT_COOLDOWN: Duration = Duration::from_secs(30);
/// Coalescing window (4 ms = 250 Hz) used in `tcp-fallback` mode to slash TCP framing overhead
/// over `awdl0` while still exceeding 120 Hz ProMotion refresh rates (`flush_on_discrete = true`
/// guarantees 0 ms delay on clicks and key presses).
const TCP_FALLBACK_COALESCE_US: u64 = 4_000;

/// Returns `true` when a connected peer has produced no inbound traffic for longer than
/// `timeout_ms` (e.g. half-open TCP socket left behind by OS sleep/wake).
pub fn should_evict_stale_peer(last_rx_ms: u64, now_ms: u64, timeout_ms: u64) -> bool {
    last_rx_ms > 0 && timeout_ms > 0 && now_ms.saturating_sub(last_rx_ms) > timeout_ms
}

fn input_event_is_reliable(event: &InputEvent) -> bool {
    matches!(
        event,
        InputEvent::Key { .. } | InputEvent::MouseButton { .. } | InputEvent::TrackpadGesture(_)
    )
}

/// Enter, discrete input and release frames share one FIFO. If a critical
/// frame cannot queue, close this session so both sides release held keys.
struct PeerOutput {
    control: mpsc::Sender<ControlFrame>,
    motion: Option<mpsc::Sender<InputEvent>>,
    seq: AtomicU64,
    stalled: Arc<Notify>,
}

impl PeerOutput {
    fn control_sender(&self) -> mpsc::Sender<ControlFrame> {
        self.control.clone()
    }

    fn send_control(&self, frame: ControlFrame) -> bool {
        if self.control.try_send(frame).is_err() {
            self.stalled.notify_one();
            return false;
        }
        true
    }

    fn send_input(&self, event: InputEvent) {
        let reliable = input_event_is_reliable(&event);
        if !reliable {
            if let Some(tx) = &self.motion {
                let _ = tx.try_send(event);
                return;
            }
            // Reserve room for releases and control traffic in TCP fallback mode.
            if self.control.capacity() <= 32 {
                return;
            }
        }
        self.send_control(ControlFrame::InputBatch(InputDatagram {
            seq: self.seq.fetch_add(1, Ordering::Relaxed),
            events: vec![event],
        }));
    }
}

mod clipboard;
use clipboard::Clipboard;
mod dialer;
mod session_io;

pub use dialer::*;
use session_io::spawn_peer_io;

/// Envelope carrying a newly established [`PeerSession`] into [`run_peer_hub`] along with
/// whether this host initiated the outbound dial and whether it came from an explicit manual UI dial.
pub struct IncomingSession {
    pub session: PeerSession,
    pub initiated_locally: bool,
    pub manual_attempt: Option<u64>,
    pub expected_pair_code: Option<String>,
    pub dial_target_addr: Option<String>,
    pub require_direct_addr: bool,
}

impl IncomingSession {
    pub fn inbound(session: PeerSession) -> Self {
        Self {
            session,
            initiated_locally: false,
            manual_attempt: None,
            expected_pair_code: None,
            dial_target_addr: None,
            require_direct_addr: false,
        }
    }

    pub fn auto_outbound(session: PeerSession) -> Self {
        Self {
            session,
            initiated_locally: true,
            manual_attempt: None,
            expected_pair_code: None,
            dial_target_addr: None,
            require_direct_addr: false,
        }
    }

    pub fn manual_outbound(
        session: PeerSession,
        expected_pair_code: Option<String>,
        dial_target_addr: String,
        attempt: u64,
    ) -> Self {
        Self {
            session,
            initiated_locally: true,
            manual_attempt: Some(attempt),
            expected_pair_code,
            dial_target_addr: Some(dial_target_addr),
            require_direct_addr: true,
        }
    }

    pub fn manual_discovered_outbound(
        session: PeerSession,
        expected_pair_code: Option<String>,
        label: String,
        attempt: u64,
    ) -> Self {
        Self {
            session,
            initiated_locally: true,
            manual_attempt: Some(attempt),
            expected_pair_code,
            dial_target_addr: Some(label),
            require_direct_addr: false,
        }
    }
}

/// Runtime options for the unified multi-peer [`run_peer_hub`] daemon loop.
#[derive(Debug, Clone)]
pub struct HubOptions {
    pub config_path: PathBuf,
    pub key_fingerprint: String,
    pub daemon_started_at: Instant,
    pub enable_kvm: bool,
    pub enable_clipboard: bool,
    pub clipboard_poll_interval: Duration,
    pub default_side: Edge,
    pub default_align: SeamAlign,
    pub direction_override: Option<PeerDirection>,
    pub gesture_mode: GestureMode,
    pub safety: SafetyConfig,
    pub auto_release_secs: u64,
    /// When `false` (default), first-time peers whose Noise static public key is not yet in
    /// `config.trusted_peers` are held in `pending_peers` until explicitly approved via UI or CLI.
    /// Set to `true` via `-y` / `--auto-approve` for automated E2E tests or trusted headless labs.
    pub auto_approve: bool,
    pub exit_on_last_disconnect: bool,
}

enum TcpReaderSource {
    Direct(rimless_net::TcpControlReader),
    Buffered {
        rx: mpsc::Receiver<rimless_net::Result<Option<ControlFrame>>>,
        task: JoinHandle<()>,
    },
}

struct PendingReaderGuard(Option<JoinHandle<()>>);

impl PendingReaderGuard {
    fn take_handle(&mut self) -> JoinHandle<()> {
        self.0.take().expect("PendingReaderGuard handle present")
    }
}

impl Drop for PendingReaderGuard {
    fn drop(&mut self) {
        if let Some(task) = self.0.take() {
            task.abort();
        }
    }
}

/// Shared transport and crypto fields extracted once from a [`PeerSession`] and reused by
/// both [`PendingSessionParts`] and [`AdmitSessionParts`] without field duplication.
struct SessionCore {
    remote_info: PeerInfo,
    capabilities: ProtocolCapabilities,
    transport: TransportKind,
    interface_name: Option<String>,
    peer_tcp_addr: SocketAddr,
    noise: rimless_net::NoiseSession,
    tcp_writer: rimless_net::TcpControlWriter,
    udp_sender: UdpInputSender,
    udp_receiver: rimless_net::UdpInputReceiver,
    udp_tx_ready: bool,
    udp_rx_ready: bool,
    #[cfg(all(target_os = "macos", feature = "awdl"))]
    _awdl_udp_listener: Option<rimless_net::AwdlUdpListener>,
}

impl SessionCore {
    fn split_session(session: PeerSession) -> (Self, rimless_net::TcpControlReader) {
        (
            Self {
                remote_info: session.remote_info,
                capabilities: session.capabilities,
                transport: session.transport,
                interface_name: session.interface_name,
                peer_tcp_addr: session.peer_tcp_addr,
                noise: session.noise,
                tcp_writer: session.tcp_writer,
                udp_sender: session.udp_sender,
                udp_receiver: session.udp_receiver,
                udp_tx_ready: session.udp_tx_ready,
                udp_rx_ready: session.udp_rx_ready,
                #[cfg(all(target_os = "macos", feature = "awdl"))]
                _awdl_udp_listener: session._awdl_udp_listener,
            },
            session.tcp_reader,
        )
    }

    fn input_transport_label(&self) -> &'static str {
        match (self.udp_tx_ready, self.udp_rx_ready) {
            (true, true) => "udp",
            (true, false) => "udp-tx/tcp-rx",
            (false, true) => "tcp-tx/udp-rx",
            (false, false) => "tcp-fallback",
        }
    }
}

struct PendingSessionParts {
    token: u64,
    core: SessionCore,
    tcp_rx: mpsc::Receiver<rimless_net::Result<Option<ControlFrame>>>,
    tcp_reader_task: PendingReaderGuard,
}

impl std::ops::Deref for PendingSessionParts {
    type Target = SessionCore;
    fn deref(&self) -> &Self::Target {
        &self.core
    }
}

impl PendingSessionParts {
    fn from_session(
        session: PeerSession,
        token: u64,
        dead_tx: mpsc::Sender<(String, u64)>,
    ) -> Self {
        let (core, mut reader) = SessionCore::split_session(session);
        let host_id = core.remote_info.host_id.clone();
        let (tx, rx) = mpsc::channel::<rimless_net::Result<Option<ControlFrame>>>(32);
        let task = tokio::spawn(async move {
            loop {
                match reader.recv().await {
                    Ok(Some(ControlFrame::Ping(_))) => {
                        // Drop idle heartbeats while waiting in `pending_peers` so the 32-slot
                        // buffer never fills up and blocks `pending_dead_tx` disconnect detection.
                    }
                    Ok(Some(frame)) => match tx.try_send(Ok(Some(frame))) {
                        Ok(()) => {}
                        Err(mpsc::error::TrySendError::Closed(_)) => break,
                        Err(mpsc::error::TrySendError::Full(res)) => {
                            tokio::select! {
                                r = tx.send(res) => {
                                    if r.is_err() {
                                        break;
                                    }
                                }
                                _ = tx.closed() => break,
                            }
                        }
                    },
                    Ok(None) => {
                        let _ = dead_tx.try_send((host_id, token));
                        let _ = tx.try_send(Ok(None));
                        break;
                    }
                    Err(err) => {
                        let _ = dead_tx.try_send((host_id, token));
                        let _ = tx.try_send(Err(err));
                        break;
                    }
                }
            }
        });
        Self {
            token,
            core,
            tcp_rx: rx,
            tcp_reader_task: PendingReaderGuard(Some(task)),
        }
    }

    fn into_admit_parts(mut self) -> AdmitSessionParts {
        let task = self.tcp_reader_task.take_handle();
        AdmitSessionParts {
            core: self.core,
            tcp_reader: TcpReaderSource::Buffered {
                rx: self.tcp_rx,
                task,
            },
        }
    }
}

struct AdmitSessionParts {
    core: SessionCore,
    tcp_reader: TcpReaderSource,
}

impl std::ops::Deref for AdmitSessionParts {
    type Target = SessionCore;
    fn deref(&self) -> &Self::Target {
        &self.core
    }
}

impl AdmitSessionParts {
    fn from_session(session: PeerSession) -> Self {
        let (core, reader) = SessionCore::split_session(session);
        Self {
            core,
            tcp_reader: TcpReaderSource::Direct(reader),
        }
    }
}

struct PendingPeer {
    parts: PendingSessionParts,
    initiated_locally: bool,
    received_at: Instant,
    key_changed: bool,
}

impl PendingPeer {
    fn parts_ref(&self) -> &PendingSessionParts {
        &self.parts
    }

    fn into_parts(self) -> PendingSessionParts {
        self.parts
    }

    fn token(&self) -> u64 {
        self.parts.token
    }

    fn fingerprint_short(&self) -> String {
        self.parts_ref()
            .noise
            .remote_static_key()
            .iter()
            .take(8)
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    fn summary(&self) -> PendingPeerSummary {
        let p = self.parts_ref();
        PendingPeerSummary {
            host_id: p.remote_info.host_id.clone(),
            host_name: p.remote_info.host_name.clone(),
            os: p.remote_info.os,
            sas_code: p.noise.sas_code(),
            fingerprint: self.fingerprint_short(),
            transport: p.transport.to_string(),
            remote_addr: p.peer_tcp_addr.to_string(),
            key_changed: self.key_changed,
            waiting_secs: self.received_at.elapsed().as_secs(),
        }
    }
}

/// Computes progressive backoff after repeated failed Noise/PSK handshakes to defeat online
/// brute-force attempts against the 6-digit pairing code over LAN.
fn accept_failure_backoff(consecutive_failures: u32) -> Duration {
    match consecutive_failures {
        0..=3 => Duration::from_millis(250),
        4..=6 => Duration::from_secs(1),
        _ => Duration::from_secs(3),
    }
}

enum PeerInbound {
    TcpFrame {
        host_id: String,
        conn_gen: u64,
        frame: ControlFrame,
    },
    FileChunk {
        host_id: String,
        conn_gen: u64,
        transfer_id: u64,
        offset: u64,
        data: Vec<u8>,
        permit: OwnedSemaphorePermit,
    },
    InputBatch {
        host_id: String,
        conn_gen: u64,
        dgram: InputDatagram,
    },
    Disconnected {
        host_id: String,
        conn_gen: u64,
        reason: String,
    },
}

struct ActivePeer {
    conn_gen: u64,
    initiated_locally: bool,
    remote_info: PeerInfo,
    capabilities: ProtocolCapabilities,
    sas_code: String,
    transport: TransportKind,
    interface_name: Option<String>,
    remote_addr: Option<String>,
    direction: PeerDirection,
    watchdog_ms: u64,
    tcp_tx: mpsc::Sender<ControlFrame>,
    output: PeerOutput,
    file_tx: mpsc::Sender<ControlFrame>,
    udp_sender_metrics: UdpInputSender,
    rx_dgrams: Arc<AtomicU64>,
    rx_replay_drops: Arc<AtomicU64>,
    rx_auth_failures: Arc<AtomicU64>,
    last_rtt_us: Option<u64>,
    last_rx_ms: u64,
    admitted_at: Instant,
    first_time_pairing: bool,
    awaiting_remote_approval: bool,
    remote_paused: bool,
    received_any_frame: bool,
    #[cfg(all(target_os = "macos", feature = "awdl"))]
    _awdl_udp_listener: Option<rimless_net::AwdlUdpListener>,
    tasks: Vec<tokio::task::AbortHandle>,
}

impl ActivePeer {
    fn abort_tasks(&mut self) {
        for task in self.tasks.drain(..) {
            task.abort();
        }
    }

    fn summary(&self, has_input_override: bool) -> RemotePeerSummary {
        RemotePeerSummary {
            host_id: self.remote_info.host_id.clone(),
            host_name: self.remote_info.host_name.clone(),
            os: self.remote_info.os,
            sas_code: self.sas_code.clone(),
            transport: self.transport.to_string(),
            interface_name: self.interface_name.clone(),
            remote_addr: self.remote_addr.clone(),
            direction: self.direction,
            has_input_override,
            awaiting_approval: self.awaiting_remote_approval,
            remote_paused: self.remote_paused,
            protocol_version: rimless_proto::PROTOCOL_VERSION,
            supports_context_pull: self
                .capabilities
                .contains(ProtocolCapabilities::CONTEXT_PULL),
            last_heartbeat_rtt_us: self.last_rtt_us,
            udp_datagrams_sent: self.udp_sender_metrics.stats().datagrams_sent,
            udp_datagrams_received: self.rx_dgrams.load(Ordering::Relaxed),
            udp_replay_drops: self.rx_replay_drops.load(Ordering::Relaxed),
            udp_auth_failures: self.rx_auth_failures.load(Ordering::Relaxed),
        }
    }
}

/// Reason the peer hub stopped running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HubOutcome {
    LastPeerDisconnected,
    UserShutdown,
}

const REMOTE_CLIPBOARD_ECHO_WINDOW: Duration = Duration::from_secs(5);
const LOCAL_CLIPBOARD_DEDUP_WINDOW: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClipboardObservation {
    RecordAndBroadcast,
    SkipHistoryOnly,
    SuppressAll,
}

fn is_image_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "webp" | "bmp" | "gif" | "tif" | "tiff"
            )
        })
}

fn is_rimless_internal_path(path: &Path) -> bool {
    let norm = path
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    norm.contains("/clipboard-history/blobs/") || norm.contains("/context-grabs/")
}

/// Returns `true` when `path` lies inside an OS-level temporary/cache directory or Rimless's own
/// internal image directories — strictly by generic OS path semantics with zero third-party app
/// names hardcoded.
fn is_ephemeral_cache_path(path: &Path) -> bool {
    if is_rimless_internal_path(path) || path.starts_with(std::env::temp_dir()) {
        return true;
    }
    let norm = path
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    if norm.starts_with("/tmp/")
        || norm.starts_with("/private/tmp/")
        || norm.starts_with("/var/folders/")
        || norm.contains("/library/caches/")
        || norm.contains("/appdata/local/temp/")
        || norm.contains("/appdata/locallow/")
    {
        return true;
    }
    // Check parent directory segments only (never the filename itself, so e.g. `Desktop/temp.png`
    // is still treated as a genuine user file).
    let segments: Vec<&str> = norm.split('/').filter(|s| !s.is_empty()).collect();
    if segments.len() >= 2 {
        for seg in &segments[..segments.len() - 1] {
            if matches!(
                *seg,
                "temp"
                    | "tmp"
                    | "cache"
                    | "caches"
                    | "clipboardtmp"
                    | "clipboard_tmp"
                    | "clipboard-tmp"
            ) {
                return true;
            }
        }
    }
    false
}

fn read_png_file_bounded(path: &Path, max_bytes: usize) -> Option<Vec<u8>> {
    const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    let ext_ok = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("png"));
    if !ext_ok {
        return None;
    }
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() == 0 || (meta.len() as usize) > max_bytes {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    bytes.starts_with(PNG_MAGIC).then_some(bytes)
}

/// Time-windowed clipboard echo guard preventing third-party clipboard sync tools (e.g. WeType /
/// Apple Universal Clipboard) from clobbering remote host provenance, double-counting `copy_count`,
/// or bouncing identical content back over the mesh when they rewrite the OS clipboard seconds
/// after Rimless.
#[derive(Debug, Default)]
struct RecentClipboardGuard {
    suppressed: Vec<([u8; 32], Instant)>,
    last_local: Option<([u8; 32], Instant)>,
}

impl RecentClipboardGuard {
    fn prune_suppressed(&mut self, now: Instant) {
        self.suppressed
            .retain(|(_, at)| now.saturating_duration_since(*at) < REMOTE_CLIPBOARD_ECHO_WINDOW);
    }

    fn mark_suppressed(&mut self, digest: [u8; 32]) {
        self.mark_suppressed_at(digest, Instant::now());
    }

    fn mark_suppressed_at(&mut self, digest: [u8; 32], now: Instant) {
        self.prune_suppressed(now);
        self.suppressed.retain(|(d, _)| *d != digest);
        if self.suppressed.len() >= 8 {
            self.suppressed.remove(0);
        }
        self.suppressed.push((digest, now));
        self.last_local = None;
    }

    fn observe_local(&mut self, digest: [u8; 32]) -> ClipboardObservation {
        self.observe_local_at(digest, Instant::now())
    }

    /// Read-only check returning `true` when `digest` matches an image/text we just copied,
    /// synced from a remote peer, or captured within the active echo suppression window.
    /// Used for cross-format deduplication when third-party sync tools materialize a recent
    /// bitmap onto disk and republish it as `CF_HDROP`.
    fn is_recent_echo(&self, digest: [u8; 32]) -> bool {
        self.is_recent_echo_at(digest, Instant::now())
    }

    fn is_recent_echo_at(&self, digest: [u8; 32], now: Instant) -> bool {
        if self.suppressed.iter().any(|(d, at)| {
            *d == digest && now.saturating_duration_since(*at) < REMOTE_CLIPBOARD_ECHO_WINDOW
        }) {
            return true;
        }
        if let Some((local_digest, at)) = self.last_local {
            if local_digest == digest
                && now.saturating_duration_since(at) < LOCAL_CLIPBOARD_DEDUP_WINDOW
            {
                return true;
            }
        }
        false
    }

    fn observe_local_at(&mut self, digest: [u8; 32], now: Instant) -> ClipboardObservation {
        self.prune_suppressed(now);
        if self.suppressed.iter().any(|(d, _)| *d == digest) {
            return ClipboardObservation::SuppressAll;
        }
        if let Some((local_digest, at)) = self.last_local {
            if local_digest == digest
                && now.saturating_duration_since(at) < LOCAL_CLIPBOARD_DEDUP_WINDOW
            {
                return ClipboardObservation::SkipHistoryOnly;
            }
        }
        self.last_local = Some((digest, now));
        ClipboardObservation::RecordAndBroadcast
    }
}

// NSPasteboard can increment changeCount on clear and publish data later
// under the same revision. Retry only while no format has been observed.
struct ClipboardPoll {
    revision: Option<i64>,
    retries: u8,
}

impl ClipboardPoll {
    fn baseline(revision: Option<i64>) -> Self {
        Self {
            revision,
            retries: 0,
        }
    }

    fn should_read(&mut self, current: Option<i64>) -> bool {
        if current != self.revision {
            self.revision = current;
            self.retries = if current.is_some() { 3 } else { 0 };
        } else if current.is_some() {
            if self.retries == 0 {
                return false;
            }
            self.retries -= 1;
        }
        true
    }

    fn published(&mut self) {
        self.retries = 0;
    }
}

fn enabled_for_files(cfg: &DaemonConfig) -> bool {
    cfg.trusted_peers.values().any(|p| p.allow_auto_files)
}

fn build_known_peers(
    cfg: &DaemonConfig,
    peers: &HashMap<String, ActivePeer>,
    pending: &HashMap<String, PendingPeer>,
    discovered: &HashMap<String, DiscoveredPeerRecord>,
    connecting: &HashSet<String>,
    remote_paused_peers: &HashSet<String>,
) -> Vec<KnownPeerSummary> {
    let mut ids: HashSet<String> = HashSet::new();
    ids.extend(peers.keys().cloned());
    ids.extend(pending.keys().cloned());
    ids.extend(discovered.keys().cloned());
    ids.extend(cfg.trusted_peers.keys().cloned());

    let mut out = Vec::new();
    for host_id in ids {
        let trusted = cfg.trusted_peers.get(&host_id);
        let discovered_peer = discovered.get(&host_id);
        let pending_peer = pending.get(&host_id);
        let connected = peers.get(&host_id);
        let (raw_name, os) = if let Some(peer) = connected {
            (peer.remote_info.host_name.clone(), peer.remote_info.os)
        } else if let Some(peer) = pending_peer {
            (
                peer.parts_ref().remote_info.host_name.clone(),
                peer.parts_ref().remote_info.os,
            )
        } else if let Some(peer) = discovered_peer {
            (peer.host_name.clone(), peer.os)
        } else if let Some(peer) = trusted {
            (
                peer.host_name.clone(),
                peer.last_os.unwrap_or(rimless_proto::OsKind::MacOS),
            )
        } else {
            (host_id.clone(), rimless_proto::OsKind::MacOS)
        };
        let host_name = cfg.effective_peer_name(&host_id, &raw_name).to_owned();
        let protocol_version = if connected.is_some() || pending_peer.is_some() {
            Some(rimless_proto::PROTOCOL_VERSION)
        } else {
            discovered_peer.and_then(|peer| peer.protocol_version)
        };
        let is_disabled = trusted.is_some_and(|p| p.disabled);
        let is_remote_paused = connected.map_or_else(
            || remote_paused_peers.contains(&host_id),
            |p| p.remote_paused,
        );
        let presence = if is_disabled {
            "paused"
        } else if protocol_version.is_some_and(|v| v != rimless_proto::PROTOCOL_VERSION) {
            "incompatible"
        } else if pending_peer.is_some() {
            "pending"
        } else if connected.is_some() {
            "connected"
        } else if is_remote_paused {
            "remote_paused"
        } else if connecting.contains(&host_id) {
            "connecting"
        } else if discovered_peer.is_some() && trusted.is_none() {
            "available"
        } else {
            "offline"
        };
        let last_addr = discovered_peer
            .and_then(|peer| {
                peer.addresses
                    .first()
                    .and_then(|addr| addr.parse().ok())
                    .map(|ip| SocketAddr::new(ip, peer.tcp_port).to_string())
            })
            .or_else(|| trusted.and_then(|peer| peer.last_addrs.first().cloned()));
        let awdl_available = discovered_peer.is_some_and(|peer| peer.awdl_service.is_some());
        out.push(KnownPeerSummary {
            protocol_version,
            host_id,
            host_name,
            os,
            presence: presence.to_owned(),
            trusted: trusted.is_some(),
            disabled: is_disabled,
            remote_paused: is_remote_paused,
            last_addr,
            awdl_available,
            key_changed: pending_peer.is_some_and(|peer| peer.key_changed),
        });
    }
    out.sort_by(|a, b| {
        presence_rank(&a.presence)
            .cmp(&presence_rank(&b.presence))
            .then(a.host_name.cmp(&b.host_name))
    });
    out
}

fn dispatch_transfer_frames(
    peers: &HashMap<String, ActivePeer>,
    frames: Vec<(String, ControlFrame)>,
) {
    for (host_id, frame) in frames {
        if let Some(peer) = peers.get(&host_id) {
            let _ = peer.tcp_tx.try_send(frame);
        }
    }
}

fn drain_completed_receivers(
    peers: &HashMap<String, ActivePeer>,
    file_transfers: &mut FileTransferManager,
    clip_recv_flag: &AtomicBool,
    clip_generation: &AtomicU64,
    clip_apply_tx: &mpsc::Sender<(u64, ClipboardApplyJob)>,
) {
    for (host_id, transfer_id, result) in file_transfers.poll_receivers(Instant::now()) {
        let Some(peer) = peers.get(&host_id) else {
            continue;
        };
        match result {
            Ok(path) => {
                peer.output
                    .send_control(ControlFrame::FileTransferSaved { transfer_id });
                if clip_recv_flag.load(Ordering::Acquire) {
                    let _ = clip_apply_tx.try_send((
                        clip_generation.load(Ordering::Acquire),
                        ClipboardApplyJob::Files {
                            host_id,
                            paths: vec![path],
                        },
                    ));
                }
            }
            Err(reason) => {
                peer.output.send_control(ControlFrame::FileTransferReject {
                    transfer_id,
                    reason,
                });
            }
        }
    }
}

fn cancel_peer_transfers(
    peers: &HashMap<String, ActivePeer>,
    file_transfers: &mut FileTransferManager,
    peer: Option<&str>,
    reason: &str,
) {
    dispatch_transfer_frames(peers, file_transfers.cancel(peer, reason));
}

fn spawn_finalize_context_pull(
    done: crate::context_pull::CompletedContextPull,
    grabs_dir: PathBuf,
    clipboard: Clipboard,
    clipboard_sync: Arc<Mutex<ClipboardSync>>,
    clipboard_history: Arc<Mutex<ClipboardHistoryStore>>,
    history_enabled: Arc<AtomicBool>,
    suppress_history_hash: Arc<std::sync::Mutex<RecentClipboardGuard>>,
) {
    tokio::spawn(async move {
        let mut saved_path: Option<String> = None;
        let mut image_dims: Option<(u32, u32)> = None;
        let mut byte_size = 0usize;
        let mut copied = false;
        let mut clipboard_entry_id: Option<u64> = None;

        if let Some(png) = done.png_bytes {
            byte_size = png.len();
            image_dims = crate::clipboard_history::parse_png_dimensions(&png);

            let dir_clone = grabs_dir.clone();
            let explicit = done.save_path.clone();
            let peer_name = done.peer_host_name.clone();
            let png_for_disk = png.clone();
            match tokio::task::spawn_blocking(move || {
                crate::context_pull::save_grab_png(
                    &dir_clone,
                    explicit.as_deref(),
                    &peer_name,
                    &png_for_disk,
                )
            })
            .await
            {
                Ok(Ok(path)) => {
                    saved_path = Some(path.display().to_string());
                }
                Ok(Err(err)) => {
                    tracing::warn!(%err, "failed to save remote context pull PNG");
                }
                Err(_) => {}
            }

            if done.copy_to_clipboard {
                let digest = ClipboardHistoryStore::digest_image_png(&png);
                clipboard_sync.lock().await.seed_initial_image(&png);
                suppress_history_hash
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .mark_suppressed(digest);

                let png_for_clip = png.clone();
                let board = clipboard.clone();
                let write_ok =
                    tokio::task::spawn_blocking(move || board.set_image_png(&png_for_clip))
                        .await
                        .is_ok_and(|res| res.is_ok());
                if write_ok {
                    copied = true;
                    if history_enabled.load(Ordering::Acquire) {
                        clipboard_entry_id = clipboard_history.lock().await.record_image_png(
                            &png,
                            ClipboardSource {
                                host_id: done.peer_host_id.clone(),
                                host_name: done.peer_host_name.clone(),
                                os: done.peer_os,
                                app: done.app_id.clone(),
                            },
                        );
                    }
                }
            }
        }

        let summary_msg = if copied {
            format!(
                "Captured {} from {} ({} KB) and copied to clipboard",
                done.app_id.as_deref().unwrap_or("window"),
                done.peer_host_name,
                byte_size.div_ceil(1024),
            )
        } else if byte_size > 0 {
            format!(
                "Captured {} from {} ({} KB)",
                done.app_id.as_deref().unwrap_or("window"),
                done.peer_host_name,
                byte_size.div_ceil(1024),
            )
        } else {
            format!("Fetched metadata from {}", done.peer_host_name)
        };

        let result = crate::ipc::ContextPullResult {
            peer_host_id: done.peer_host_id,
            peer_host_name: done.peer_host_name,
            peer_os: done.peer_os,
            app_id: done.app_id,
            window_title: done.window_title,
            display_id: done.display_id,
            logical_rect: done.logical_rect,
            dpi_scale: done.dpi_scale,
            mime: done.mime,
            byte_size,
            image_dims,
            saved_path,
            copied_to_clipboard: copied,
            clipboard_entry_id,
        };

        let _ = done.reply.send(IpcResponse::Ok {
            snapshot: None,
            message: Some(summary_msg),
            logs: None,
            activity: None,
            diagnostics: None,
            clipboard_history: None,
            clipboard_entry: None,
            context_pull: Some(Box::new(result)),
        });
    });
}

/// Applies a remote file-transfer control signal while keeping sender->receiver
/// (`FileTransferAbort`) and receiver->sender (`FileTransferAccept`/`Reject`/`Saved`)
/// transfer ID namespaces strictly isolated.
fn handle_transfer_signal(
    file_transfers: &mut FileTransferManager,
    host_id: &str,
    conn_gen: u64,
    frame: ControlFrame,
) {
    match frame {
        ControlFrame::FileTransferAccept { transfer_id } => {
            file_transfers.reply(host_id, conn_gen, transfer_id, TransferReply::Accept);
        }
        ControlFrame::FileTransferReject {
            transfer_id,
            reason,
        } => {
            file_transfers.reply(
                host_id,
                conn_gen,
                transfer_id,
                TransferReply::Reject(reason),
            );
        }
        ControlFrame::FileTransferSaved { transfer_id } => {
            file_transfers.reply(host_id, conn_gen, transfer_id, TransferReply::Saved);
        }
        ControlFrame::FileTransferAbort {
            transfer_id,
            reason,
        } => {
            let _ = file_transfers.on_abort(host_id, transfer_id, &reason);
        }
        _ => {}
    }
}

fn presence_rank(presence: &str) -> u8 {
    match presence {
        "pending" => 0,
        "connected" => 1,
        "connecting" => 2,
        "available" => 3,
        _ => 4,
    }
}

fn persist_graph_origins(cfg: &mut DaemonConfig, engine: &KvmEngine) {
    for origin in engine.exported_display_origins() {
        let point = rimless_topology::CanvasPointMm {
            x: origin.origin_x_mm,
            y: origin.origin_y_mm,
        };
        if origin.host_id == cfg.host_id {
            cfg.local_display_origins_mm
                .insert(origin.display_id, point);
        } else if let Some(peer) = cfg.trusted_peers.get_mut(&origin.host_id) {
            peer.display_origins_mm.insert(origin.display_id, point);
        }
    }
}

fn build_offline_displays(
    cfg: &DaemonConfig,
    peers: &HashMap<String, ActivePeer>,
) -> Vec<rimless_topology::DisplayNode> {
    let mut out = Vec::new();
    for (host_id, peer) in &cfg.trusted_peers {
        if peers.contains_key(host_id) {
            continue;
        }
        for desc in &peer.last_displays {
            let origin = peer
                .display_origins_mm
                .get(&desc.display_id)
                .copied()
                .unwrap_or(rimless_topology::CanvasPointMm { x: 0.0, y: 0.0 });
            let mut node = rimless_topology::DisplayNode::from_descriptor(
                host_id.clone(),
                desc.clone(),
                origin,
            );
            node.online = false;
            out.push(node);
        }
    }
    out
}

/// Runs the unified multi-peer KVM daemon hub supporting 0, 1, 2, 3, ..., N connected peers
/// simultaneously with shared local capture/injection, clipboard broadcast, and local IPC.
#[allow(clippy::too_many_arguments)]
pub async fn run_peer_hub(
    mut cfg: DaemonConfig,
    mut local_info: PeerInfo,
    mut opts: HubOptions,
    connected_ids: Arc<Mutex<HashSet<String>>>,
    mut new_session_rx: mpsc::Receiver<IncomingSession>,
    ipc_rx: &mut mpsc::Receiver<IpcCommand>,
    dial_ctx: Option<ManualDialContext>,
    discovered_peers: Arc<Mutex<HashMap<String, DiscoveredPeerRecord>>>,
    in_flight_dials: Arc<Mutex<HashSet<String>>>,
) -> HubOutcome {
    if opts.enable_kvm {
        install_cursor_panic_hook();
    }

    let clipboard = Clipboard::default();
    let mut injector: Option<InputInjector> = None;
    let swallowing = Arc::new(AtomicBool::new(false));
    let safety = CaptureSafety::new(Arc::clone(&swallowing));
    if let Some(primary) = local_info
        .displays
        .iter()
        .find(|d| d.primary)
        .or_else(|| local_info.displays.first())
    {
        let ax = primary.logical_rect.x + (primary.logical_rect.width as i32) / 2;
        let ay = primary.logical_rect.y + (primary.logical_rect.height as i32) / 2;
        safety.set_cursor_anchor(ax, ay);
    }

    #[cfg(not(virtual_only))]
    let mut _capture_handle: Option<CaptureHandle> = None;
    #[cfg(virtual_only)]
    let _capture_handle: Option<CaptureHandle> = None;
    #[cfg(all(target_os = "macos", feature = "native"))]
    let mut _multitouch_handle: Option<MultitouchHandle> = None;
    #[cfg(all(target_os = "macos", feature = "awdl"))]
    let mut awdl_workers: Vec<JoinHandle<()>> = if let Some(ref ctx) = dial_ctx {
        if ctx.awdl_enabled.load(Ordering::Relaxed) {
            spawn_awdl_mesh_workers(&local_info, ctx, &connected_ids, &discovered_peers).await
        } else {
            Vec::new()
        }
    } else {
        Vec::new()
    };
    let (cap_async_tx, mut cap_async_rx) = mpsc::channel::<CapturedEvent>(1024);
    let (mt_async_tx, mut mt_async_rx) = mpsc::channel::<TrackpadGesture>(256);

    #[cfg(virtual_only)]
    if opts.enable_kvm {
        injector = Some(InputInjector(
            rimless_driver::virtual_driver::VirtualDriver::new(
                local_info.os,
                local_info.displays.clone(),
            ),
        ));
        crate::virtual_io::start(cap_async_tx, safety.clone(), clipboard.clone());
    }
    #[cfg(virtual_only)]
    let _ = &mt_async_tx;
    #[cfg(not(virtual_only))]
    if opts.enable_kvm {
        match InputInjector::new() {
            Ok(mut inj) => {
                inj.set_display_bounds(
                    local_info.displays.iter().map(|d| d.logical_rect).collect(),
                );
                injector = Some(inj);
            }
            Err(err) => {
                eprintln!(
                    "KVM injector initialization failed ({err}); continuing without injection."
                );
            }
        }

        let (cap_sync_tx, cap_sync_rx) = crossbeam_channel::bounded::<CapturedEvent>(1024);
        match start_capture_with_safety(cap_sync_tx, safety.clone()) {
            Ok(handle) => {
                _capture_handle = Some(handle);
                let tx_clone = cap_async_tx.clone();
                tokio::task::spawn_blocking(move || {
                    while let Ok(ev) = cap_sync_rx.recv() {
                        if tx_clone.blocking_send(ev).is_err() {
                            break;
                        }
                    }
                });
                println!(
                    "KVM hub ready: gestures={:?}, edge_push={:.0}px, speed_norm={}",
                    opts.gesture_mode,
                    opts.safety.edge_push_px,
                    opts.safety.normalize_pointer_speed
                );
                println!(
                    "Hotkeys: switch_host={} | cursor_lock={} | grab_context={} | emergency_escape=Ctrl+Option+Esc or 3x Esc",
                    cfg.hotkeys.switch_host.display_label(),
                    cfg.hotkeys.cursor_lock.display_label(),
                    cfg.hotkeys.grab_context.display_label()
                );
            }
            Err(err) => {
                eprintln!(
                    "KVM capture unavailable ({err}). Grant OS Accessibility + Input Monitoring permissions and restart your terminal/app (continuing in receive/clipboard mode)."
                );
            }
        }

        #[cfg(all(target_os = "macos", feature = "native"))]
        {
            _multitouch_handle = spawn_multitouch_for_mode(
                effective_multitouch_mode(&cfg, opts.gesture_mode),
                &safety,
                &mt_async_tx,
            );
        }
        #[cfg(not(all(target_os = "macos", feature = "native")))]
        let _ = &mt_async_tx;
    } else {
        let _ = &mt_async_tx;
    }

    let mut engine = KvmEngine::new_hub(
        local_info.host_id.clone(),
        local_info.os,
        local_info.displays.clone(),
        opts.gesture_mode,
        opts.safety.dead_corner_mm,
        opts.safety.shake_to_recall,
        opts.safety.edge_push_px,
        opts.safety.normalize_pointer_speed,
        cfg.key_rules.clone(),
        cfg.mouse_wheel_scroll,
        cfg.trackpad_scroll,
    );
    engine.set_prevent_fullscreen_crossing(opts.safety.prevent_fullscreen_crossing);
    engine.set_crossing_modifier(opts.safety.crossing_modifier);
    engine.set_pointer_speed(opts.safety.pointer_speed);
    engine.set_gesture_rules(cfg.gesture_rules.clone());
    engine.set_hotkeys(cfg.hotkeys.clone());
    engine.set_paused(cfg.safety.paused, monotonic_now_ms());
    engine.apply_local_display_overrides(&cfg.local_display_origin_overrides());
    let layout_restored = !cfg.local_display_origins_mm.is_empty()
        || cfg
            .trusted_peers
            .values()
            .any(|peer| !peer.display_origins_mm.is_empty());

    let mut peers: HashMap<String, ActivePeer> = HashMap::new();
    let mut pending_peers: HashMap<String, PendingPeer> = HashMap::new();
    let (pending_dead_tx, mut pending_dead_rx) = mpsc::channel::<(String, u64)>(32);
    let mut next_pending_token: u64 = 0;
    let mut rejected_cooldowns: HashMap<String, Instant> = HashMap::new();
    let remote_paused_peers: std::sync::Mutex<HashSet<String>> =
        std::sync::Mutex::new(HashSet::new());
    // Rate-limit failed pairing proofs per source IP (independent of self-reported `host_id`)
    // so an attacker on shared Wi-Fi cannot rotate `host_id` to bypass backoff.
    let mut pair_proof_failures: HashMap<std::net::IpAddr, (u32, Instant)> = HashMap::new();
    let mut last_foreground_app: Option<String> = None;
    // Seed disabled peer IDs into `connected_ids` so outbound mDNS/AWDL/IP dialers skip them.
    {
        let mut guard = connected_ids.lock().await;
        for (id, peer) in &cfg.trusted_peers {
            if peer.disabled {
                guard.insert(id.clone());
            }
        }
    }
    let has_connected_peers = Arc::new(AtomicBool::new(false));
    let mut file_transfers = FileTransferManager::new(cfg.safety.resolved_file_save_dir());
    let mut context_pulls = crate::context_pull::ContextPullManager::default();
    let grabs_dir = crate::config::context_grabs_dir_for(&opts.config_path);
    let (transfer_status_tx, mut transfer_status_rx) = mpsc::channel::<FileTransferSummary>(64);
    let mut next_conn_gen: u64 = 0;
    let (inbound_tx, mut inbound_rx) = mpsc::channel::<PeerInbound>(1024);
    let hb_notify = Arc::new(Notify::new());
    let mut was_screen_locked = opts.enable_kvm && rimless_driver::is_screen_locked();

    let clip_generation = Arc::new(AtomicU64::new(0));
    let files_enabled = Arc::new(AtomicBool::new(
        opts.enable_clipboard && !engine.paused() && enabled_for_files(&cfg),
    ));
    let initial_clip_mode = cfg.safety.clipboard_mode;
    let clip_send_flag = Arc::new(AtomicBool::new(
        opts.enable_clipboard && !engine.paused() && initial_clip_mode.allows_send(),
    ));
    let clip_recv_flag = Arc::new(AtomicBool::new(
        opts.enable_clipboard && !engine.paused() && initial_clip_mode.allows_receive(),
    ));
    let clip_max_bytes_limit = Arc::new(AtomicUsize::new(
        (cfg.safety.clipboard_max_mb.clamp(1, 64) as usize) * 1024 * 1024,
    ));

    // The hub is the only generation writer. Publish the counter before acknowledging
    // resume so a copy between the acknowledgement and the next poll is distinguishable
    // from content copied while paused. Never reuse this baseline for another epoch.
    let (resume_tx, resume_rx) = tokio::sync::watch::channel(None);
    let resume_clipboard = || {
        if clip_send_flag.load(Ordering::Acquire) || files_enabled.load(Ordering::Acquire) {
            let next = clip_generation.load(Ordering::Acquire).wrapping_add(1);
            resume_tx.send_replace(clipboard.change_count().map(|count| (next, count)));
        }
        clip_generation.fetch_add(1, Ordering::AcqRel);
    };

    // Shared clipboard watcher broadcasting changes to ALL connected peers.
    let initial_max_bytes = clip_max_bytes_limit.load(Ordering::Acquire);
    let clipboard_sync = Arc::new(Mutex::new(
        ClipboardSync::new(DEFAULT_MAX_CLIPBOARD_BYTES.min(initial_max_bytes))
            .with_max_image_bytes(initial_max_bytes),
    ));
    let (clip_broadcast_tx, mut clip_broadcast_rx) = mpsc::channel::<(u64, ControlFrame)>(128);
    let (clip_files_tx, mut clip_files_rx) = mpsc::channel::<(u64, Vec<PathBuf>)>(8);
    let last_applied_clip_file: Arc<Mutex<Option<PathBuf>>> = Arc::new(Mutex::new(None));
    let clipboard_history = Arc::new(Mutex::new(ClipboardHistoryStore::open(
        crate::config::clipboard_history_dir_for(&opts.config_path),
        cfg.clipboard_history.clone(),
    )));
    let history_enabled_flag = Arc::new(AtomicBool::new(
        opts.enable_clipboard && cfg.clipboard_history.enabled,
    ));
    let local_fg_app_shared: Arc<std::sync::Mutex<Option<String>>> =
        Arc::new(std::sync::Mutex::new(None));
    let local_host_name_shared: Arc<std::sync::Mutex<String>> =
        Arc::new(std::sync::Mutex::new(cfg.host_name.clone()));
    let peer_meta_shared: Arc<std::sync::Mutex<HashMap<String, (String, rimless_proto::OsKind)>>> = {
        let mut initial = HashMap::new();
        for (id, peer) in &cfg.trusted_peers {
            let name = peer
                .display_name
                .clone()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| peer.host_name.clone());
            let os = peer.last_os.unwrap_or(rimless_proto::OsKind::MacOS);
            initial.insert(id.clone(), (name, os));
        }
        Arc::new(std::sync::Mutex::new(initial))
    };
    let peer_fg_app_shared: Arc<std::sync::Mutex<HashMap<String, String>>> =
        Arc::new(std::sync::Mutex::new(HashMap::new()));
    let suppress_history_hash: Arc<std::sync::Mutex<RecentClipboardGuard>> =
        Arc::new(std::sync::Mutex::new(RecentClipboardGuard::default()));
    if opts.enable_clipboard {
        if let Ok(Ok(Some(initial))) = clipboard.read(Clipboard::text).await {
            clipboard_sync.lock().await.seed_initial(&initial);
        }
        if let Ok(Ok(Some(initial_html))) = clipboard.read(Clipboard::html).await {
            clipboard_sync.lock().await.seed_initial_html(&initial_html);
        }
        if let Ok(Ok(Some(initial_png))) = clipboard.read(Clipboard::image_png).await {
            clipboard_sync.lock().await.seed_initial_image(&initial_png);
        }
    }

    let clip_task = if opts.enable_clipboard {
        let clipboard = clipboard.clone();
        let clip_state = Arc::clone(&clipboard_sync);
        let clip_on = Arc::clone(&clip_send_flag);
        let files_on = Arc::clone(&files_enabled);
        let peers_online = Arc::clone(&has_connected_peers);
        let history_on = Arc::clone(&history_enabled_flag);
        let history_store = Arc::clone(&clipboard_history);
        let local_fg_app = Arc::clone(&local_fg_app_shared);
        let local_host_name = Arc::clone(&local_host_name_shared);
        let local_host_id = local_info.host_id.clone();
        let local_os = local_info.os;
        let suppress_hash = Arc::clone(&suppress_history_hash);
        let generation = Arc::clone(&clip_generation);
        let mut previous = generation.load(Ordering::Acquire);
        let clip_cap = Arc::clone(&clip_max_bytes_limit);
        let last_recv_file = Arc::clone(&last_applied_clip_file);
        let interval = opts.clipboard_poll_interval.max(Duration::from_millis(100));
        Some(tokio::spawn(async move {
            let mut poll = ClipboardPoll::baseline(clipboard.change_count());
            let mut ticker = tokio::time::interval(interval);
            let observe_digest = |digest: [u8; 32]| -> ClipboardObservation {
                suppress_hash
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .observe_local(digest)
            };
            let current_local_source = || ClipboardSource {
                host_id: local_host_id.clone(),
                host_name: local_host_name
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone(),
                os: local_os,
                app: local_fg_app
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone(),
            };
            loop {
                ticker.tick().await;
                let epoch = generation.load(Ordering::Acquire);
                if epoch != previous {
                    clip_state.lock().await.sync_epoch(epoch);
                    previous = epoch;
                    let baseline = *resume_rx.borrow();
                    if let Some((_, count)) = baseline.filter(|(id, _)| *id == epoch) {
                        poll = ClipboardPoll::baseline(Some(count));
                    } else {
                        // Other policy and peer changes still discard historical content.
                        poll = ClipboardPoll::baseline(clipboard.change_count());
                        continue;
                    }
                }
                let can_broadcast = peers_online.load(Ordering::Acquire)
                    && (clip_on.load(Ordering::Acquire) || files_on.load(Ordering::Acquire));
                let record_history = history_on.load(Ordering::Acquire);
                if !can_broadcast && !record_history {
                    poll = ClipboardPoll::baseline(clipboard.change_count());
                    continue;
                }
                let cur_cc = clipboard.change_count();
                let last_cc = poll.revision;
                if !poll.should_read(cur_cc) {
                    continue;
                }
                tracing::debug!(prev = ?last_cc, cur = ?cur_cc, "local clipboard change detected");
                let new_revision = last_cc.is_some() && cur_cc.is_some();

                // Privacy gate: never record or forward concealed/transient password-manager items,
                // copies made under macOS Secure Event Input, or copies from ignored apps.
                let concealed = {
                    let board = clipboard.clone();
                    tokio::task::spawn_blocking(move || board.is_concealed())
                        .await
                        .unwrap_or(false)
                };
                if concealed || rimless_driver::is_secure_input_enabled() {
                    poll.published();
                    tracing::debug!(
                        concealed,
                        "skipped concealed or secure-input clipboard update"
                    );
                    continue;
                }
                let fg_app = local_fg_app
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                if history_store.lock().await.is_ignored_app(fg_app.as_deref()) {
                    poll.published();
                    tracing::debug!(app = ?fg_app, "skipped clipboard update from ignored app");
                    continue;
                }

                // Check copied files first (up to configured clipboard_max_mb) so Cmd/Ctrl+C on
                // a small file in Finder/Explorer automatically streams to connected peers.
                //
                // Three general, app-agnostic safeguards prevent third-party IMEs / chat / screenshot
                // tools from polluting file history with temp image echoes:
                //   1. Format priority: if the clipboard carries BOTH bitmap pixels (`image_png`)
                //      and a single image file path, treat it as an image (Finder/Explorer never
                //      publish bitmap pixels on file copy).
                //   2. Cross-format content hash: if `files` is a single PNG whose SHA-256 matches
                //      a recently copied/synced/grabbed image, suppress it as an echo regardless of
                //      which folder the third-party tool wrote it to.
                //   3. OS ephemeral/cache path: files inside OS temp/cache dirs are never archived
                //      as user files; single PNGs there are promoted to proper image entries.
                let mut pre_probed_png: Option<Vec<u8>> = None;
                let mut promoted_cache_png: Option<Vec<u8>> = None;
                let mut suppressed_ephemeral = false;

                if let Ok(Ok(files)) = clipboard.read(Clipboard::files).await {
                    if !files.is_empty() {
                        let single_image_file = files.len() == 1 && is_image_extension(&files[0]);
                        let is_ephemeral_image =
                            single_image_file && is_ephemeral_cache_path(&files[0]);
                        let all_rimless_internal =
                            files.iter().all(|p| is_rimless_internal_path(p));

                        if single_image_file {
                            // Layer 1: bitmap pixels alongside a single image file -> image copy.
                            if let Ok(Ok(Some(png))) = clipboard.read(Clipboard::image_png).await {
                                pre_probed_png = Some(png);
                            } else {
                                // Layer 2: read single PNG bytes for cross-format echo check (any dir)
                                // and ephemeral-cache promotion.
                                let path_clone = files[0].clone();
                                let max_b = clip_cap.load(Ordering::Acquire);
                                if let Ok(Some(png)) = tokio::task::spawn_blocking(move || {
                                    read_png_file_bounded(&path_clone, max_b)
                                })
                                .await
                                {
                                    let img_digest = ClipboardHistoryStore::digest_image_png(&png);
                                    let is_echo = suppress_hash
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner())
                                        .is_recent_echo(img_digest);
                                    if is_echo {
                                        poll.published();
                                        continue;
                                    }
                                    if is_ephemeral_image {
                                        promoted_cache_png = Some(png);
                                    }
                                } else if is_ephemeral_image {
                                    suppressed_ephemeral = true;
                                }
                            }
                        } else if all_rimless_internal {
                            suppressed_ephemeral = true;
                        }

                        if suppressed_ephemeral {
                            poll.published();
                            continue;
                        }

                        if pre_probed_png.is_none() && promoted_cache_png.is_none() {
                            poll.published();
                            let digest = ClipboardHistoryStore::digest_files(&files);
                            let obs = observe_digest(digest);
                            if record_history && obs == ClipboardObservation::RecordAndBroadcast {
                                history_store
                                    .lock()
                                    .await
                                    .record_files(&files, current_local_source());
                            }
                            if obs == ClipboardObservation::SuppressAll {
                                continue;
                            }
                            // A file URL may also expose a text fallback. Never forward that path.
                            if !peers_online.load(Ordering::Acquire)
                                || !files_on.load(Ordering::Acquire)
                            {
                                continue;
                            }
                            let max_b = clip_cap.load(Ordering::Acquire) as u64;
                            let already_received = {
                                let guard = last_recv_file.lock().await;
                                guard
                                    .as_ref()
                                    .is_some_and(|p| files.len() == 1 && &files[0] == p)
                            };
                            if !already_received {
                                let eligible: Vec<PathBuf> = files
                                    .into_iter()
                                    .filter(|p| {
                                        std::fs::metadata(p)
                                            .map(|m| m.is_file() && m.len() <= max_b)
                                            .unwrap_or(false)
                                    })
                                    .take(5)
                                    .collect();
                                if !eligible.is_empty() {
                                    let _ = clip_files_tx.try_send((epoch, eligible));
                                    continue;
                                }
                            }
                            continue;
                        }
                    }
                }
                let broadcast_clip =
                    peers_online.load(Ordering::Acquire) && clip_on.load(Ordering::Acquire);
                if !broadcast_clip && !record_history {
                    continue;
                }

                // Check image formats first so copying an image from browsers/WeChat (which also
                // places fallback URL/alt-text on the clipboard) syncs the actual image.
                let probed_png = if let Some(png) = pre_probed_png.or(promoted_cache_png) {
                    Some(png)
                } else {
                    match clipboard.read(Clipboard::image_png).await {
                        Ok(Ok(Some(png))) => Some(png),
                        Ok(Err(err)) => {
                            tracing::debug!(%err, "local clipboard PNG probe failed");
                            None
                        }
                        _ => None,
                    }
                };
                if let Some(png) = probed_png {
                    poll.published();
                    let digest = ClipboardHistoryStore::digest_image_png(&png);
                    let obs = observe_digest(digest);
                    if record_history && obs == ClipboardObservation::RecordAndBroadcast {
                        history_store
                            .lock()
                            .await
                            .record_image_png(&png, current_local_source());
                    }
                    if broadcast_clip && obs != ClipboardObservation::SuppressAll {
                        let prepared = {
                            let mut guard = clip_state.lock().await;
                            guard.sync_epoch(epoch);
                            guard.on_local_image_png(&png)
                        };
                        if let Some(frames) = prepared {
                            tracing::debug!(
                                bytes = png.len(),
                                chunks = frames.len(),
                                "sending local clipboard PNG"
                            );
                            for frame in frames {
                                if clip_broadcast_tx.send((epoch, frame)).await.is_err() {
                                    return;
                                }
                            }
                        }
                    }
                    continue;
                }
                match clipboard.read(Clipboard::html).await {
                    Ok(Ok(Some(html))) => {
                        poll.published();
                        let plain = clipboard
                            .read(Clipboard::text)
                            .await
                            .ok()
                            .and_then(|r| r.ok())
                            .flatten();
                        let digest = ClipboardHistoryStore::digest_html(&html);
                        let obs = observe_digest(digest);
                        if record_history && obs == ClipboardObservation::RecordAndBroadcast {
                            history_store.lock().await.record_html(
                                &html,
                                plain.as_deref(),
                                current_local_source(),
                            );
                        }
                        if broadcast_clip && obs != ClipboardObservation::SuppressAll {
                            let prepared = {
                                let mut guard = clip_state.lock().await;
                                guard.sync_epoch(epoch);
                                guard.on_local_html(&html, plain.as_deref())
                            };
                            if let Some(frame) = prepared {
                                tracing::debug!(
                                    html_bytes = html.len(),
                                    has_plain = plain.is_some(),
                                    "sending local clipboard HTML"
                                );
                                if clip_broadcast_tx.send((epoch, frame)).await.is_err() {
                                    break;
                                }
                            }
                        }
                        continue;
                    }
                    Ok(Err(err)) => {
                        tracing::debug!(%err, "local clipboard HTML probe failed");
                    }
                    _ => {}
                }
                match clipboard.read(Clipboard::text).await {
                    Ok(Ok(Some(text))) => {
                        poll.published();
                        let digest = ClipboardHistoryStore::digest_text(&text);
                        let obs = observe_digest(digest);
                        if record_history && obs == ClipboardObservation::RecordAndBroadcast {
                            history_store
                                .lock()
                                .await
                                .record_text(&text, current_local_source());
                        }
                        if broadcast_clip && obs != ClipboardObservation::SuppressAll {
                            let prepared = {
                                let mut guard = clip_state.lock().await;
                                guard.sync_epoch(epoch);
                                guard.on_text_observed(&text, new_revision)
                            };
                            if let Some(frame) = prepared {
                                tracing::debug!(bytes = text.len(), "sending local clipboard text");
                                if clip_broadcast_tx.send((epoch, frame)).await.is_err() {
                                    break;
                                }
                            }
                        }
                    }
                    Ok(Err(err)) => {
                        tracing::debug!(%err, "local clipboard text probe failed");
                    }
                    _ => {}
                }
            }
        }))
    } else {
        drop(clip_broadcast_tx);
        drop(clip_files_tx);
        None
    };

    // Dedicated FIFO worker for applying incoming remote clipboard updates off the main KVM loop
    // so OS clipboard lock contention or locked-screen retries never stall mouse/keyboard/heartbeats.
    let (clip_apply_tx, mut clip_apply_rx) = mpsc::channel::<(u64, ClipboardApplyJob)>(32);
    let clip_apply_task = if opts.enable_clipboard {
        let clipboard = clipboard.clone();
        let generation = clip_generation.clone();
        let clip_on = Arc::clone(&clip_recv_flag);
        let clip_state = Arc::clone(&clipboard_sync);
        let last_recv_file = Arc::clone(&last_applied_clip_file);
        let history_on = Arc::clone(&history_enabled_flag);
        let history_store = Arc::clone(&clipboard_history);
        let peer_meta = Arc::clone(&peer_meta_shared);
        let peer_fg_app = Arc::clone(&peer_fg_app_shared);
        let suppress_hash = Arc::clone(&suppress_history_hash);
        Some(tokio::spawn(async move {
            let remote_source = |host_id: &str| -> ClipboardSource {
                let (host_name, os) = peer_meta
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(host_id)
                    .cloned()
                    .unwrap_or_else(|| (host_id.to_owned(), rimless_proto::OsKind::MacOS));
                let app = peer_fg_app
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(host_id)
                    .cloned();
                ClipboardSource {
                    host_id: host_id.to_owned(),
                    host_name,
                    os,
                    app,
                }
            };
            while let Some((epoch, job)) =
                next_clipboard_job(&mut clip_apply_rx, &generation, &clip_on, &clip_state).await
            {
                let current = generation.clone();
                let clipboard = clipboard.clone();
                match job {
                    ClipboardApplyJob::Files { host_id, paths } => {
                        if let Some(first) = paths.first() {
                            *last_recv_file.lock().await = Some(first.clone());
                        }
                        let count = paths.len();
                        let digest = ClipboardHistoryStore::digest_files(&paths);
                        suppress_hash
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .mark_suppressed(digest);
                        let paths_for_history = paths.clone();
                        match tokio::task::spawn_blocking(move || {
                            if epoch != current.load(Ordering::Acquire) {
                                return Ok(false);
                            }
                            clipboard.set_files(&paths).map(|()| true)
                        })
                        .await
                        {
                            Ok(Ok(true)) => {
                                if history_on.load(Ordering::Acquire) {
                                    history_store
                                        .lock()
                                        .await
                                        .record_files(&paths_for_history, remote_source(&host_id));
                                }
                                logbuf::push_log(
                                    "INFO",
                                    "rimless::transfer",
                                    format!("Staged {count} received file(s) from {host_id} onto OS clipboard"),
                                );
                            }
                            Ok(Ok(false)) => {}
                            Ok(Err(err)) => {
                                tracing::warn!(peer = %host_id, %err, "failed to stage received file onto OS clipboard");
                            }
                            Err(_) => {}
                        }
                    }
                    ClipboardApplyJob::Text { host_id, text } => {
                        let len = text.len();
                        let digest = ClipboardHistoryStore::digest_text(&text);
                        suppress_hash
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .mark_suppressed(digest);
                        let text_for_history = text.clone();
                        match tokio::task::spawn_blocking(move || {
                            if epoch != current.load(Ordering::Acquire) {
                                return Ok(false);
                            }
                            clipboard.set_text(&text).map(|()| true)
                        })
                        .await
                        {
                            Ok(Ok(true)) => {
                                if history_on.load(Ordering::Acquire) {
                                    history_store
                                        .lock()
                                        .await
                                        .record_text(&text_for_history, remote_source(&host_id));
                                }
                                tracing::debug!(peer = %host_id, bytes = len, "applied clipboard text");
                            }
                            Ok(Ok(false)) => {
                                clip_state.lock().await.clear_text_digest_for_epoch(epoch);
                            }
                            Ok(Err(err)) => {
                                clip_state.lock().await.clear_text_digest_for_epoch(epoch);
                                tracing::warn!(peer = %host_id, bytes = len, %err, "failed to apply clipboard text (rolled back digest for retry)");
                            }
                            Err(_) => {
                                clip_state.lock().await.clear_text_digest_for_epoch(epoch);
                            }
                        }
                    }
                    ClipboardApplyJob::Html {
                        host_id,
                        html,
                        plain_text,
                    } => {
                        let len = html.len();
                        let digest = ClipboardHistoryStore::digest_html(&html);
                        suppress_hash
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .mark_suppressed(digest);
                        let html_for_history = html.clone();
                        let plain_for_history = plain_text.clone();
                        match tokio::task::spawn_blocking(move || {
                            if epoch != current.load(Ordering::Acquire) {
                                return Ok(false);
                            }
                            clipboard
                                .set_html(&html, plain_text.as_deref())
                                .map(|()| true)
                        })
                        .await
                        {
                            Ok(Ok(true)) => {
                                if history_on.load(Ordering::Acquire) {
                                    history_store.lock().await.record_html(
                                        &html_for_history,
                                        plain_for_history.as_deref(),
                                        remote_source(&host_id),
                                    );
                                }
                                tracing::debug!(peer = %host_id, bytes = len, "applied clipboard HTML");
                            }
                            Ok(Ok(false)) => {
                                clip_state.lock().await.clear_html_digest_for_epoch(epoch);
                            }
                            Ok(Err(err)) => {
                                clip_state.lock().await.clear_html_digest_for_epoch(epoch);
                                tracing::warn!(peer = %host_id, bytes = len, %err, "failed to apply clipboard HTML (rolled back digest for retry)");
                            }
                            Err(_) => {
                                clip_state.lock().await.clear_html_digest_for_epoch(epoch);
                            }
                        }
                    }
                    ClipboardApplyJob::ImagePng { host_id, png } => {
                        let bytes = png.len();
                        let kb = bytes.div_ceil(1024);
                        let digest = ClipboardHistoryStore::digest_image_png(&png);
                        suppress_hash
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .mark_suppressed(digest);
                        let png_for_history = png.clone();
                        match tokio::task::spawn_blocking(move || {
                            if epoch != current.load(Ordering::Acquire) {
                                return Ok(false);
                            }
                            clipboard.set_image_png(&png).map(|()| true)
                        })
                        .await
                        {
                            Ok(Ok(true)) => {
                                if history_on.load(Ordering::Acquire) {
                                    history_store.lock().await.record_image_png(
                                        &png_for_history,
                                        remote_source(&host_id),
                                    );
                                }
                                println!("[Mesh] Applied clipboard PNG from {host_id} ({kb} KB)");
                            }
                            Ok(Ok(false)) => {
                                clip_state.lock().await.clear_image_digest_for_epoch(epoch);
                            }
                            Ok(Err(err)) => {
                                clip_state.lock().await.clear_image_digest_for_epoch(epoch);
                                tracing::warn!(peer = %host_id, bytes, %err, "failed to apply clipboard PNG (rolled back digest for retry)");
                            }
                            Err(_) => {
                                clip_state.lock().await.clear_image_digest_for_epoch(epoch);
                            }
                        }
                    }
                }
            }
        }))
    } else {
        None
    };

    // Event-driven foreground app & fullscreen Game Mode monitor using native OS notifications
    // (macOS NSWorkspace / Windows SetWinEventHook) with a low-frequency fallback only when needed.
    let (fg_broadcast_tx, mut fg_broadcast_rx) =
        mpsc::channel::<(Option<Option<String>>, bool)>(32);
    let fg_task = if opts.enable_kvm {
        let fg_peers_online = Arc::clone(&has_connected_peers);
        Some(tokio::spawn(async move {
            let notify = Arc::new(Notify::new());
            let notify_cb = Arc::clone(&notify);
            let watcher = rimless_driver::start_foreground_watcher(move || {
                notify_cb.notify_one();
            });
            let fallback_interval = if watcher.is_some() {
                Duration::from_secs(3)
            } else {
                Duration::from_millis(500)
            };
            // Trigger one initial probe on startup.
            notify.notify_one();

            let mut last_app: Option<String> = None;
            let mut last_fs = false;
            loop {
                tokio::select! {
                    _ = notify.notified() => {}
                    _ = tokio::time::sleep(fallback_interval) => {
                        // When native OS watcher is active and no peers are connected, skip idle probes.
                        if watcher.is_some() && !fg_peers_online.load(Ordering::Acquire) {
                            continue;
                        }
                    }
                }
                let res = tokio::task::spawn_blocking(|| {
                    (
                        rimless_driver::foreground_app(),
                        rimless_driver::is_foreground_fullscreen(),
                    )
                })
                .await;
                let Ok((cur_app, cur_fs)) = res else {
                    continue;
                };
                if cur_app != last_app || cur_fs != last_fs {
                    let app_changed = if cur_app != last_app {
                        last_app = cur_app.clone();
                        Some(cur_app)
                    } else {
                        None
                    };
                    last_fs = cur_fs;
                    if fg_broadcast_tx.send((app_changed, cur_fs)).await.is_err() {
                        break;
                    }
                }
            }
        }))
    } else {
        drop(fg_broadcast_tx);
        None
    };

    // Display hot-plug monitor task (polls EDID & logical display bounds every 2.5s off the hook thread).
    let (local_displays_tx, mut local_displays_rx) =
        mpsc::channel::<Vec<rimless_proto::DisplayDescriptor>>(8);
    let display_task = {
        let initial = local_info.displays.clone();
        tokio::spawn(async move {
            let mut last = initial;
            let mut ticker = tokio::time::interval(Duration::from_millis(2_500));
            ticker.tick().await; // skip immediate tick
            loop {
                ticker.tick().await;
                if let Ok(Ok(cur)) =
                    tokio::task::spawn_blocking(rimless_driver::enumerate_displays).await
                {
                    if !cur.is_empty() && cur != last {
                        last = cur.clone();
                        if local_displays_tx.send(cur).await.is_err() {
                            break;
                        }
                    }
                }
            }
        })
    };

    let mut safety_ticker = tokio::time::interval(Duration::from_millis(50));
    let mut safety_ticks: u64 = 0;
    let mut last_display_wake_ms: u64 = 0;
    #[cfg(all(target_os = "macos", feature = "native"))]
    let mut last_wall_check = (Instant::now(), SystemTime::now());
    let mut session_channel_open = true;
    let ctrl_c = tokio::signal::ctrl_c();
    tokio::pin!(ctrl_c);

    let transfer_done = file_transfers.completion_notifier();
    let mut config_save_retry = None::<Instant>;
    #[cfg(all(target_os = "macos", feature = "native"))]
    let mut last_applied_mt_mode: Option<GestureMode> = None;
    #[cfg(all(target_os = "macos", feature = "native"))]
    let mut last_mt_target: Option<String> = None;
    let outcome = loop {
        has_connected_peers.store(!peers.is_empty(), Ordering::Release);
        #[cfg(all(target_os = "macos", feature = "native"))]
        if let Some(ref mt) = _multitouch_handle {
            let current_target = engine.active_target_host_id().map(str::to_owned);
            let desired_mode = current_target
                .as_deref()
                .map(|id| engine.effective_gesture_mode_for(id))
                .unwrap_or_else(|| effective_multitouch_mode(&cfg, opts.gesture_mode));
            let mode_changed = last_applied_mt_mode != Some(desired_mode);
            let target_changed = last_mt_target != current_target;
            if mode_changed || target_changed {
                let out_mode = match desired_mode {
                    GestureMode::Continuous => MultitouchOutputMode::ContinuousDockSwipe,
                    GestureMode::Shortcut | GestureMode::Off => {
                        MultitouchOutputMode::DiscreteShortcut
                    }
                };
                let cancelled = if mode_changed {
                    mt.set_output_mode(out_mode)
                } else {
                    mt.cancel_active_swipe()
                };
                if let Some(cancelled) = cancelled {
                    if let Some(prev_id) = last_mt_target.as_deref() {
                        if let Some(peer) = peers.get(prev_id) {
                            peer.output
                                .send_input(InputEvent::TrackpadGesture(cancelled));
                        }
                    }
                }
                last_applied_mt_mode = Some(desired_mode);
                last_mt_target = current_target;
            }
        }
        if local_info.host_name != cfg.host_name {
            local_info.host_name = cfg.host_name.clone();
        }
        // Physical pause hotkey transitions the engine directly. Apply policy before
        // processing the next event, keeping peer heartbeats and the resume hotkey alive.
        if engine.paused() != cfg.safety.paused {
            let paused = engine.paused();
            cfg.safety.paused = paused;
            let clip_mode = cfg.safety.clipboard_mode;
            clip_send_flag.store(
                !paused && opts.enable_clipboard && clip_mode.allows_send(),
                Ordering::Release,
            );
            clip_recv_flag.store(
                !paused && opts.enable_clipboard && clip_mode.allows_receive(),
                Ordering::Release,
            );
            files_enabled.store(
                !paused && opts.enable_clipboard && enabled_for_files(&cfg),
                Ordering::Release,
            );
            if paused {
                clip_generation.fetch_add(1, Ordering::AcqRel);
            } else {
                resume_clipboard();
            }
            for peer in peers.values() {
                let _ = peer.tcp_tx.try_send(ControlFrame::PeerPaused { paused });
            }
            if paused {
                drain_completed_receivers(
                    &peers,
                    &mut file_transfers,
                    &clip_recv_flag,
                    &clip_generation,
                    &clip_apply_tx,
                );
                cancel_peer_transfers(&peers, &mut file_transfers, None, "paused");
            } else if let Some(ref app_id) = last_foreground_app {
                for peer in peers.values() {
                    let _ = peer.tcp_tx.try_send(ControlFrame::ForegroundAppChanged {
                        app_id: app_id.clone(),
                    });
                }
            }
            if let Err(err) = cfg.save(&opts.config_path) {
                config_save_retry = Some(Instant::now());
                tracing::warn!(%err, "could not save pause state");
            }
        }
        tokio::select! {
            biased;
            _ = &mut ctrl_c => {
                println!("Shutting down Rimless mesh hub...");
                break HubOutcome::UserShutdown;
            }
            maybe_session = new_session_rx.recv(), if session_channel_open => {
                let Some(IncomingSession {
                    session,
                    initiated_locally,
                    manual_attempt,
                    expected_pair_code,
                    dial_target_addr,
                    require_direct_addr,
                }) = maybe_session else {
                    session_channel_open = false;
                    continue;
                };
                // A direct IP address can be removed while TCP/Noise is in progress or queued.
                if require_direct_addr {
                    if let (Some(ctx), Some(addr)) = (&dial_ctx, &dial_target_addr) {
                        if !ctx.has_address(addr) { continue; }
                    }
                }
                let remote_id = session.remote_info.host_id.clone();

                // Reject sessions from temporarily paused/disabled trusted peers while keeping
                // their X25519 trust intact, and notify them so their UI shows "Paused by Peer"
                // instead of falling back to "Nearby + Connect".
                if cfg.is_peer_disabled(&remote_id) {
                    tracing::debug!(peer = %remote_id, "dropping session for paused/disabled peer");
                    let mut writer = session.tcp_writer;
                    tokio::spawn(async move {
                        let _ = tokio::time::timeout(
                            Duration::from_secs(1),
                            writer.send(&ControlFrame::PeerPaused { paused: true }),
                        )
                        .await;
                    });
                    continue;
                }

                // Drop peers explicitly rejected within the cooldown window so they cannot spam prompts.
                if let Some(&rejected_at) = rejected_cooldowns.get(&remote_id) {
                    if rejected_at.elapsed() < REJECT_COOLDOWN {
                        tracing::debug!(peer = %remote_id, "dropping session during post-reject cooldown");
                        continue;
                    }
                    rejected_cooldowns.remove(&remote_id);
                }

                let is_trusted = cfg.is_peer_trusted(&remote_id, session.noise.remote_static_key());
                if !is_trusted {
                    // Symmetric v5 mutual pairing-code authentication:
                    // - Trusted peers bypass this branch via their pinned X25519 static key.
                    // - Every untrusted peer (BOTH inbound AND outbound!) MUST present a valid
                    //   one-time `pair_proof` matching `expected_code` (`cfg.pair_code` by default,
                    //   or the explicit remote code entered in manual `ConnectPeer`). This defeats
                    //   rogue LAN mDNS/AWDL spoofers even with `--auto-approve`, with zero 180ms peek.
                    let fail_key = session.peer_tcp_addr.ip();
                    if !initiated_locally {
                        if let Some(&(fails, last_at)) = pair_proof_failures.get(&fail_key) {
                            let backoff = accept_failure_backoff(fails);
                            if fails >= 3 && last_at.elapsed() < backoff {
                                tracing::warn!(
                                    peer = %remote_id,
                                    ip = %fail_key,
                                    failures = fails,
                                    "throttling repeated untrusted pairing attempts"
                                );
                                continue;
                            }
                        }
                    }

                    let expected_code = expected_pair_code
                        .as_deref()
                        .unwrap_or(&cfg.pair_code);
                    let proof_valid = session.remote_pair_proof.is_some_and(|proof| {
                        verify_pair_proof(session.noise.handshake_hash(), expected_code, &proof)
                    });
                    if !proof_valid {
                        if !initiated_locally {
                            if pair_proof_failures.len() >= 256
                                && !pair_proof_failures.contains_key(&fail_key)
                            {
                                pair_proof_failures
                                    .retain(|_, (_, ts)| ts.elapsed() < Duration::from_secs(60));
                            }
                            let entry = pair_proof_failures
                                .entry(fail_key)
                                .or_insert((0, Instant::now()));
                            entry.0 = entry.0.saturating_add(1);
                            entry.1 = Instant::now();
                            if entry.0 == 5 {
                                tracing::warn!(
                                    peer = %remote_id,
                                    ip = %fail_key,
                                    failures = entry.0,
                                    "repeated invalid pair_proof attempts; engaging anti-brute-force backoff"
                                );
                            } else {
                                tracing::debug!(
                                    peer = %remote_id,
                                    has_proof = session.remote_pair_proof.is_some(),
                                    "untrusted peer missing or mismatched pair_proof; requesting pairing code"
                                );
                            }
                            // Send `PairingCodeRequired` off the hub loop with a short timeout so
                            // a stalled peer can never block KVM forwarding, IPC, or heartbeats.
                            let mut writer = session.tcp_writer;
                            tokio::spawn(async move {
                                let _ = tokio::time::timeout(
                                    Duration::from_secs(1),
                                    writer.send(&ControlFrame::PairingCodeRequired),
                                )
                                .await;
                            });
                        } else if let Some(attempt) = manual_attempt {
                            if let Some(ref ctx) = dial_ctx {
                                let addr = dial_target_addr
                                    .unwrap_or_else(|| session.peer_tcp_addr.to_string());
                                {
                                    let mut mm = ctx.pair_code_mismatch.lock().await;
                                    mm.insert(remote_id.clone());
                                    mm.insert(addr.clone());
                                    mm.insert(session.peer_tcp_addr.to_string());
                                }
                                ctx.feedback.report(attempt,Some(rimless_proto::PROTOCOL_VERSION),true);
                            }
                        } else {
                            if let Some(ref ctx) = dial_ctx {
                                let mut mm = ctx.pair_code_mismatch.lock().await;
                                mm.insert(remote_id.clone());
                                mm.insert(session.peer_tcp_addr.to_string());
                            }
                            tracing::debug!(
                                peer = %remote_id,
                                "outbound dial peer did not match local pairing code; suppressing background retries until pair code changes or manual pairing"
                            );
                        }
                        continue;
                    }

                    pair_proof_failures.remove(&fail_key);
                    if let Some(ref ctx) = dial_ctx {
                        let mut mm = ctx.pair_code_mismatch.lock().await;
                        mm.remove(&remote_id);
                        mm.remove(&session.peer_tcp_addr.to_string());
                        if let Some(ref addr) = dial_target_addr {
                            mm.remove(addr);
                        }
                    }
                    if !opts.auto_approve && manual_attempt.is_none() {
                        if peers.contains_key(&remote_id) {
                            tracing::debug!(
                                peer = %remote_id,
                                "untrusted session collided with already-connected peer; ignoring"
                            );
                            continue;
                        }
                        next_pending_token = next_pending_token.wrapping_add(1);
                        let parts = PendingSessionParts::from_session(
                            session,
                            next_pending_token,
                            pending_dead_tx.clone(),
                        );
                        enqueue_pending_peer(
                            &cfg,
                            parts,
                            initiated_locally,
                            &mut pending_peers,
                            &peers,
                            &connected_ids,
                        )
                        .await;
                        continue;
                    }
                } else {
                    if let Some(ref ctx) = dial_ctx {
                        let mut mm = ctx.pair_code_mismatch.lock().await;
                        mm.remove(&remote_id);
                        mm.remove(&session.peer_tcp_addr.to_string());
                        if let Some(ref addr) = dial_target_addr {
                            mm.remove(addr);
                        }
                    }
                    // Clear any stale pending/changed-key entry for this trusted peer so
                    // `build_known_peers` never shadows the live admitted connection.
                    pending_peers.remove(&remote_id);
                }

                if !initiated_locally || manual_attempt.is_some() {
                    remote_paused_peers.lock().unwrap().remove(&remote_id);
                }
                if let Err(err) = admit_peer(
                    AdmitSessionParts::from_session(session),
                    initiated_locally,
                    &local_info,
                    &opts,
                    &mut cfg,
                    &mut engine,
                    &mut peers,
                    &mut file_transfers,
                    &connected_ids,
                    dial_ctx.as_ref(),
                    &safety,
                    &mut injector,
                    &clip_generation,
                    &clip_recv_flag,
                    &clip_apply_tx,
                    &mut next_conn_gen,
                    &swallowing,
                    &hb_notify,
                    &inbound_tx,
                    last_foreground_app.as_deref(),
                )
                .await
                {
                    config_save_retry = Some(Instant::now());
                    tracing::warn!(%err, "failed to save config after admitting peer");
                }
            }
            Some((dead_pending_id, dead_token)) = pending_dead_rx.recv() => {
                if pending_peers
                    .get(&dead_pending_id)
                    .is_some_and(|p| p.token() == dead_token)
                {
                    pending_peers.remove(&dead_pending_id);
                    if !peers.contains_key(&dead_pending_id) {
                        connected_ids.lock().await.remove(&dead_pending_id);
                    }
                    tracing::debug!(peer = %dead_pending_id, "removed disconnected pending peer");
                }
            }
            _ = transfer_done.notified() => {
                drain_completed_receivers(
                    &peers,
                    &mut file_transfers,
                    &clip_recv_flag,
                    &clip_generation,
                    &clip_apply_tx,
                );
            }
            maybe_ipc = ipc_rx.recv() => {
                if let Some(cmd) = maybe_ipc {
                    if cmd.expired() { continue; }
                    let now = monotonic_now_ms();
                    let capture_active = _capture_handle.is_some() || (cfg!(virtual_only) && opts.enable_kvm);
                    let make_snapshot = |eng: &KvmEngine,
                                         peers_map: &HashMap<String, ActivePeer>,
                                         pending_map: &HashMap<String, PendingPeer>,
                                         transfers: &FileTransferManager,
                                         cfg_ref: &DaemonConfig| {
                        let mut peer_list: Vec<RemotePeerSummary> = peers_map
                            .values()
                            .map(|p| {
                                let has_ov = cfg_ref
                                    .trusted_peers
                                    .get(&p.remote_info.host_id)
                                    .and_then(|t| t.input_override.as_ref())
                                    .is_some_and(|ov| !ov.is_empty());
                                let mut summary = p.summary(has_ov);
                                summary.host_name = cfg_ref
                                    .effective_peer_name(&summary.host_id, &summary.host_name)
                                    .to_owned();
                                summary
                            })
                            .collect();
                        peer_list.sort_by(|a, b| a.host_id.cmp(&b.host_id));
                        let mut pending_list: Vec<PendingPeerSummary> =
                            pending_map.values().map(PendingPeer::summary).collect();
                        pending_list.sort_by(|a, b| a.host_id.cmp(&b.host_id));
                        let discovered = discovered_peers
                            .try_lock()
                            .map(|guard| guard.clone())
                            .unwrap_or_default();
                        let connecting = in_flight_dials
                            .try_lock()
                            .map(|guard| guard.clone())
                            .unwrap_or_default();
                        let remote_paused = remote_paused_peers
                            .lock()
                            .map(|guard| guard.clone())
                            .unwrap_or_default();
                        let known_peers = build_known_peers(
                            cfg_ref,
                            peers_map,
                            pending_map,
                            &discovered,
                            &connecting,
                            &remote_paused,
                        );
                        let offline_displays = build_offline_displays(cfg_ref, peers_map);
                        let primary_peer = eng
                            .active_target_host_id()
                            .and_then(|id| peer_list.iter().find(|p| p.host_id == id).cloned())
                            .or_else(|| peer_list.first().cloned());
                        let total_sent: u64 = peer_list.iter().map(|p| p.udp_datagrams_sent).sum();
                        let total_recv: u64 = peer_list.iter().map(|p| p.udp_datagrams_received).sum();
                        let total_replays: u64 = peer_list.iter().map(|p| p.udp_replay_drops).sum();
                        let total_auth: u64 = peer_list.iter().map(|p| p.udp_auth_failures).sum();

                        DaemonStatusSnapshot {
                            kvm_enabled: Some(opts.enable_kvm),
                            manual_dial_issue: dial_ctx
                                .as_ref()
                                .and_then(|ctx| ctx.feedback.issue())
                                .filter(|issue| {
                                    issue
                                        .host_id
                                        .as_deref()
                                        .is_none_or(|id| !peers_map.contains_key(id))
                                }),
                            protocol_version: Some(rimless_proto::PROTOCOL_VERSION),
                            version: env!("CARGO_PKG_VERSION").to_owned(),
                            host_id: local_info.host_id.clone(),
                            host_name: cfg_ref.host_name.clone(),
                            os: local_info.os,
                            fingerprint: opts.key_fingerprint.clone(),
                            accessibility_trusted: rimless_driver::is_accessibility_trusted(),
                            input_monitoring_trusted: rimless_driver::is_input_monitoring_trusted(),
                            screen_capture_trusted: rimless_driver::is_screen_capture_trusted(),
                            capture_active,
                            secure_input_active: rimless_driver::is_secure_input_enabled(),
                            elevated: rimless_driver::is_process_elevated(),
                            connected: !peer_list.is_empty(),
                            transport: primary_peer.as_ref().map(|p| p.transport.clone()),
                            interface_name: primary_peer.as_ref().and_then(|p| p.interface_name.clone()),
                            last_heartbeat_rtt_us: primary_peer.as_ref().and_then(|p| p.last_heartbeat_rtt_us),
                            remote_peer: primary_peer,
                            peers: peer_list,
                            pending_peers: pending_list,
                            known_peers,
                            offline_displays,
                            layout_restored,
                            active_target_host_id: eng.active_target_host_id().map(str::to_owned),
                            active_source_host_id: eng.active_source_host_id().map(str::to_owned),
                            control_state: eng.state_label().to_owned(),
                            cursor_locked: eng.cursor_locked(),
                            paused: eng.paused(),
                            auto_file_peers: cfg_ref.automatic_file_destinations(),
                            auto_accept_file_peers: cfg_ref.automatic_incoming_file_peers(),
                            context_pull_peers: cfg_ref.context_pull_peers(),
                            pending_incoming_files: transfers.pending_summaries(),
                            gesture_mode: eng.gesture_mode(),
                            edge_push_px: eng.edge_push_px(),
                            normalize_pointer_speed: eng.normalize_pointer_speed(),
                            pointer_speed: eng.pointer_speed(),
                            udp_datagrams_sent: total_sent,
                            udp_datagrams_received: total_recv,
                            udp_replay_drops: total_replays,
                            udp_auth_failures: total_auth,
                            displays: eng.graph().displays().to_vec(),
                            key_rules: eng.key_rules().clone(),
                            gesture_rules: eng.gesture_rules().clone(),
                            peer_overrides: cfg_ref
                                .trusted_peers
                                .iter()
                                .filter_map(|(id, p)| {
                                    p.input_override
                                        .as_ref()
                                        .filter(|ov| !ov.is_empty())
                                        .map(|ov| (id.clone(), ov.clone()))
                                })
                                .collect(),
                            peer_directions: cfg_ref
                                .trusted_peers
                                .iter()
                                .map(|(id, p)| (id.clone(), p.direction))
                                .collect(),
                            active_foreground_app: eng.active_foreground_app().map(str::to_owned),
                            hotkeys: eng.hotkeys().clone(),
                            pair_code: cfg_ref.pair_code.clone(),
                            shake_to_recall: eng.shake_to_recall(),
                            prevent_fullscreen_crossing: eng.prevent_fullscreen_crossing(),
                            fullscreen_active: eng.fullscreen_active(),
                            mouse_wheel_scroll: eng.mouse_wheel_scroll(),
                            trackpad_scroll: eng.trackpad_scroll(),
                            manual_peers: cfg_ref.transport.direct_addrs.clone(),
                            dead_corner_mm: eng.dead_corner_mm(),
                            crossing_modifier: eng.crossing_modifier(),
                            clipboard_mode: if opts.enable_clipboard {
                                cfg_ref.safety.clipboard_mode
                            } else {
                                crate::config::ClipboardMode::Off
                            },
                            clipboard_max_mb: cfg_ref.safety.clipboard_max_mb,
                            clipboard_history: cfg_ref.clipboard_history.clone(),
                            sync_lock_keys: cfg_ref.safety.sync_lock_keys,
                            sync_screen_lock: cfg_ref.safety.sync_screen_lock,
                            start_minimized: cfg_ref.safety.start_minimized,
                            ui: cfg_ref.ui.clone(),
                            file_save_dir: cfg_ref
                                .safety
                                .resolved_file_save_dir()
                                .to_string_lossy()
                                .into_owned(),
                            file_save_dir_custom: cfg_ref
                                .safety
                                .file_save_dir
                                .as_deref()
                                .is_some_and(|s| !s.trim().is_empty()),
                            awdl_enabled: dial_ctx
                                .as_ref()
                                .map(|ctx| ctx.awdl_enabled.load(Ordering::Relaxed))
                                .unwrap_or(false),
                            recent_transfers: transfers.recent_summaries(),
                            uptime_secs: opts.daemon_started_at.elapsed().as_secs(),
                        }
                    };

                    match cmd.request {
                        IpcRequest::Status => {
                            let snap = make_snapshot(&engine, &peers, &pending_peers, &file_transfers, &cfg);
                            let _ = cmd.reply.send(IpcResponse::ok(Some(Box::new(snap)), None));
                        }
                        IpcRequest::SetPaused { paused } => {
                            let paused = paused.unwrap_or(!engine.paused());
                            if paused == engine.paused() && paused == cfg.safety.paused {
                                let snap = make_snapshot(
                                    &engine,
                                    &peers,
                                    &pending_peers,
                                    &file_transfers,
                                    &cfg,
                                );
                                let _ = cmd.reply.send(IpcResponse::ok(
                                    Some(Box::new(snap)),
                                    Some(format!("paused={paused}")),
                                ));
                                continue;
                            }
                            if !paused {
                                let mut next = cfg.clone();
                                next.safety.paused = false;
                                if let Err(err) = next.save(&opts.config_path) {
                                    let _ = cmd.reply.send(IpcResponse::Error {
                                        message: err.to_string(),
                                    });
                                    continue;
                                }
                                cfg = next;
                                let actions = engine.set_paused(false, now);
                                execute_hub_actions(
                                    actions,
                                    &peers,
                                    &safety,
                                    &hb_notify,
                                    &opts,
                                    &mut injector,
                                )
                                .await;
                                let clip_mode = cfg.safety.clipboard_mode;
                                clip_send_flag.store(
                                    opts.enable_clipboard && clip_mode.allows_send(),
                                    Ordering::Release,
                                );
                                clip_recv_flag.store(
                                    opts.enable_clipboard && clip_mode.allows_receive(),
                                    Ordering::Release,
                                );
                                files_enabled.store(
                                    opts.enable_clipboard && enabled_for_files(&cfg),
                                    Ordering::Release,
                                );
                                resume_clipboard();
                                for peer in peers.values() {
                                    let _ = peer
                                        .tcp_tx
                                        .try_send(ControlFrame::PeerPaused { paused: false });
                                }
                                if let Some(ref app_id) = last_foreground_app {
                                    for peer in peers.values() {
                                        let _ = peer.tcp_tx.try_send(
                                            ControlFrame::ForegroundAppChanged {
                                                app_id: app_id.clone(),
                                            },
                                        );
                                    }
                                }
                                let snap = make_snapshot(
                                    &engine,
                                    &peers,
                                    &pending_peers,
                                    &file_transfers,
                                    &cfg,
                                );
                                let _ = cmd.reply.send(IpcResponse::ok(
                                    Some(Box::new(snap)),
                                    Some("paused=false".into()),
                                ));
                            } else {
                                // Pausing is a safety control: disengage immediately even if
                                // config persistence fails, then report the error and retry saving.
                                let sender_os = engine.active_receiving_os();
                                let actions = engine.set_paused(true, now);
                                execute_hub_actions_with_sender(
                                    actions,
                                    &peers,
                                    &safety,
                                    &hb_notify,
                                    &opts,
                                    &mut injector,
                                    sender_os,
                                )
                                .await;
                                cfg.safety.paused = true;
                                clip_send_flag.store(false, Ordering::Release);
                                clip_recv_flag.store(false, Ordering::Release);
                                files_enabled.store(false, Ordering::Release);
                                clip_generation.fetch_add(1, Ordering::AcqRel);
                                drain_completed_receivers(
                                    &peers,
                                    &mut file_transfers,
                                    &clip_recv_flag,
                                    &clip_generation,
                                    &clip_apply_tx,
                                );
                                cancel_peer_transfers(&peers, &mut file_transfers, None, "paused");
                                for peer in peers.values() {
                                    let _ = peer
                                        .tcp_tx
                                        .try_send(ControlFrame::PeerPaused { paused: true });
                                }
                                if let Err(err) = cfg.save(&opts.config_path) {
                                    config_save_retry = Some(Instant::now());
                                    let _ = cmd.reply.send(IpcResponse::Error {
                                        message: format!(
                                            "Paused in memory only; failed to save config. Retrying save: {err}"
                                        ),
                                    });
                                    continue;
                                }
                                let snap = make_snapshot(
                                    &engine,
                                    &peers,
                                    &pending_peers,
                                    &file_transfers,
                                    &cfg,
                                );
                                let _ = cmd.reply.send(IpcResponse::ok(
                                    Some(Box::new(snap)),
                                    Some("paused=true".into()),
                                ));
                            }
                        }
                        IpcRequest::SetIncomingFileSharing { host_id, enabled } => {
                            let mut next = cfg.clone();
                            let Some(trusted) = next.trusted_peers.get_mut(&host_id) else {
                                let _ = cmd.reply.send(IpcResponse::Error {message: "Unknown device".into()});
                                continue;
                            };
                            trusted.allow_incoming_files = enabled;
                            if let Err(err) = next.save(&opts.config_path) {
                                let _ = cmd.reply.send(IpcResponse::Error {message: err.to_string()});
                                continue;
                            }
                            cfg = next;
                            let snap = make_snapshot(&engine, &peers, &pending_peers, &file_transfers, &cfg);
                            let _ = cmd.reply.send(IpcResponse::ok(Some(Box::new(snap)), None));
                        }
                        IpcRequest::SetContextPullPermission { host_id, enabled } => {
                            let mut next = cfg.clone();
                            let Some(trusted) = next.trusted_peers.get_mut(&host_id) else {
                                let _ = cmd.reply.send(IpcResponse::Error {
                                    message: "Unknown device".into(),
                                });
                                continue;
                            };
                            trusted.allow_context_pull = enabled;
                            if let Err(err) = next.save(&opts.config_path) {
                                let _ = cmd.reply.send(IpcResponse::Error {
                                    message: err.to_string(),
                                });
                                continue;
                            }
                            cfg = next;
                            let snap = make_snapshot(&engine, &peers, &pending_peers, &file_transfers, &cfg);
                            let _ = cmd.reply.send(IpcResponse::ok(
                                Some(Box::new(snap)),
                                Some(format!("allow_context_pull={enabled}")),
                            ));
                        }
                        IpcRequest::PullRemoteContext {
                            target_host_id,
                            scope,
                            max_width,
                            copy_to_clipboard,
                            save_path,
                        } => {
                            let resolved_id = match target_host_id {
                                Some(id) if !id.trim().is_empty() => id,
                                _ => engine
                                    .active_target_host_id()
                                    .map(str::to_owned)
                                    .or_else(|| peers.keys().next().cloned())
                                    .unwrap_or_default(),
                            };
                            let Some(target_peer) = peers.get(&resolved_id) else {
                                let _ = cmd.reply.send(IpcResponse::Error {
                                    message: if resolved_id.is_empty() {
                                        "no connected peer available for remote context pull".into()
                                    } else {
                                        format!("peer '{resolved_id}' is not connected")
                                    },
                                });
                                continue;
                            };
                            if !target_peer
                                .capabilities
                                .contains(ProtocolCapabilities::CONTEXT_PULL)
                            {
                                let _ = cmd.reply.send(IpcResponse::Error {
                                    message: format!(
                                        "context_pull_denied:unsupported_peer_version (peer '{resolved_id}' does not advertise CONTEXT_PULL)"
                                    ),
                                });
                                continue;
                            }
                            let peer_name = cfg
                                .effective_peer_name(&resolved_id, &target_peer.remote_info.host_name)
                                .to_owned();
                            let peer_os = target_peer.remote_info.os;
                            let explicit_path = save_path
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(std::path::PathBuf::from);
                            let request_id = context_pulls.start(
                                resolved_id.clone(),
                                peer_name,
                                peer_os,
                                copy_to_clipboard,
                                explicit_path,
                                cmd.reply,
                            );
                            if !target_peer.output.send_control(ControlFrame::ContextPullRequest {
                                request_id,
                                scope,
                                max_width,
                            }) {
                                context_pulls.fail_peer(&resolved_id, "control channel full");
                            }
                        }
                        IpcRequest::AcceptIncomingFile { peer_host_id, transfer_id } => {
                            let Some((file_name, total_bytes, sha256)) =
                                file_transfers.take_pending_offer(&peer_host_id, transfer_id)
                            else {
                                let _ = cmd.reply.send(IpcResponse::Error {
                                    message: "no pending incoming file with that id".into(),
                                });
                                continue;
                            };
                            if let Err(err) = file_transfers.on_start(
                                &peer_host_id,
                                transfer_id,
                                &file_name,
                                total_bytes,
                                sha256,
                            ) {
                                if let Some(p) = peers.get(&peer_host_id) {
                                    p.output.send_control(ControlFrame::FileTransferReject {
                                        transfer_id,
                                        reason: err.clone(),
                                    });
                                }
                                let _ = cmd.reply.send(IpcResponse::Error { message: err });
                                continue;
                            }
                            if let Some(p) = peers.get(&peer_host_id) {
                                p.output.send_control(ControlFrame::FileTransferAccept { transfer_id });
                            }
                            let snap = make_snapshot(&engine, &peers, &pending_peers, &file_transfers, &cfg);
                            let _ = cmd.reply.send(IpcResponse::ok(
                                Some(Box::new(snap)),
                                Some(format!("receiving '{file_name}'")),
                            ));
                        }
                        IpcRequest::RejectIncomingFile { peer_host_id, transfer_id } => {
                            if !file_transfers.reject_pending(&peer_host_id, transfer_id, "declined") {
                                let _ = cmd.reply.send(IpcResponse::Error {
                                    message: "no pending incoming file with that id".into(),
                                });
                                continue;
                            }
                            if let Some(p) = peers.get(&peer_host_id) {
                                p.output.send_control(ControlFrame::FileTransferReject {
                                    transfer_id,
                                    reason: "declined".into(),
                                });
                            }
                            let snap = make_snapshot(&engine, &peers, &pending_peers, &file_transfers, &cfg);
                            let _ = cmd.reply.send(IpcResponse::ok(Some(Box::new(snap)), Some("declined incoming file".into())));
                        }
                        IpcRequest::SetFileSharing { host_id, enabled } => {
                            let mut next = cfg.clone();
                            if let Some(id) = host_id {
                                let Some(trusted) = next.trusted_peers.get_mut(&id) else {
                                    let _ = cmd.reply.send(IpcResponse::Error {message: "Unknown device".into()});
                                    continue;
                                };
                                trusted.allow_auto_files = enabled;
                            } else {
                                for trusted in next.trusted_peers.values_mut() {
                                    trusted.allow_auto_files = enabled;
                                }
                            }
                            if let Err(err) = next.save(&opts.config_path) {
                                let _ = cmd.reply.send(IpcResponse::Error {message: err.to_string()});
                                continue;
                            }
                            cfg = next;
                            clip_generation.fetch_add(1, Ordering::AcqRel);
                            files_enabled.store(opts.enable_clipboard && !engine.paused() && enabled_for_files(&cfg), Ordering::Release);
                            let snap = make_snapshot(&engine, &peers, &pending_peers, &file_transfers, &cfg);
                            let _ = cmd.reply.send(IpcResponse::ok(Some(Box::new(snap)), None));
                        }
                        IpcRequest::SwitchHost { .. } | IpcRequest::SendFile { .. } if engine.paused() => {
                            let _ = cmd.reply.send(IpcResponse::Error { message: "Sharing is paused".into() });
                        }
                        IpcRequest::SwitchHost { target_host_id } => {
                            let sender_os = engine.active_receiving_os();
                            let actions = engine.trigger_instant_switch(
                                None,
                                target_host_id.as_deref(),
                                now,
                            );
                            let sender_os = sender_os.or_else(|| engine.active_receiving_os());
                            execute_hub_actions_with_sender(
                                actions,
                                &peers,
                                &safety,
                                &hb_notify,
                                &opts,
                                &mut injector,
                                sender_os,
                            )
                            .await;
                            let snap = make_snapshot(&engine, &peers, &pending_peers, &file_transfers, &cfg);
                            let _ = cmd.reply.send(IpcResponse::ok(Some(Box::new(snap)), Some(format!("control_state={}", engine.state_label()))));
                        }
                        IpcRequest::SetCursorLock { locked } => {
                            let actions = engine.set_cursor_lock(locked);
                            let sender_os = engine.active_receiving_os();
                            execute_hub_actions_with_sender(
                                actions,
                                &peers,
                                &safety,
                                &hb_notify,
                                &opts,
                                &mut injector,
                                sender_os,
                            )
                            .await;
                            let snap = make_snapshot(&engine, &peers, &pending_peers, &file_transfers, &cfg);
                            let _ = cmd.reply.send(IpcResponse::ok(Some(Box::new(snap)), Some(format!("cursor_locked={}", engine.cursor_locked()))));
                        }
                        request @ (IpcRequest::SetDisplayOrigins { .. } | IpcRequest::ResetLayout) => {
                            let origins = match request {
                                IpcRequest::SetDisplayOrigins { origins } => Some(origins),
                                _ => None,
                            };
                            let mut next = cfg.clone();
                            if let Some(entries) = &origins {
                                let current = engine.exported_display_origins();
                                let mut seen = HashSet::new();
                                if entries.is_empty()
                                    || entries.iter().any(|e| {
                                        !e.origin_mm.x.is_finite()
                                            || !e.origin_mm.y.is_finite()
                                            || !seen.insert((&e.host_id, &e.display_id))
                                            || !current
                                                .iter()
                                                .any(|d| d.host_id == e.host_id && d.display_id == e.display_id)
                                            || (e.host_id != local_info.host_id
                                                && !next.trusted_peers.contains_key(&e.host_id))
                                    })
                                {
                                    let _ = cmd.reply.send(IpcResponse::Error {
                                        message: "Invalid or stale display layout; refresh and retry".into(),
                                    });
                                    continue;
                                }
                                for e in entries {
                                    if e.host_id == local_info.host_id {
                                        next.local_display_origins_mm
                                            .insert(e.display_id.clone(), e.origin_mm);
                                    } else if let Some(peer) = next.trusted_peers.get_mut(&e.host_id) {
                                        peer.display_origins_mm
                                            .insert(e.display_id.clone(), e.origin_mm);
                                    }
                                }
                            } else {
                                next.clear_display_origins();
                            }
                            if let Err(e) = next.save(&opts.config_path) {
                                let _ = cmd.reply.send(IpcResponse::Error {
                                    message: e.to_string(),
                                });
                                continue;
                            }
                            cfg = next;
                            if let Some(entries) = origins {
                                for e in entries {
                                    engine.update_display_origin(&e.host_id, &e.display_id, e.origin_mm);
                                }
                            } else {
                                engine.reset_layout();
                            }
                            let frame = ControlFrame::TopologySync {
                                origins: engine.exported_display_origins(),
                            };
                            let missed = peers
                                .values()
                                .filter(|p| p.tcp_tx.try_send(frame.clone()).is_err())
                                .count();
                            if missed > 0 {
                                let _ = cmd.reply.send(IpcResponse::Error {
                                    message: format!("Saved locally; delivery failed for {missed} peer(s)"),
                                });
                                continue;
                            }
                            let snap = make_snapshot(&engine, &peers, &pending_peers, &file_transfers, &cfg);
                            let _ = cmd.reply.send(IpcResponse::ok(
                                Some(Box::new(snap)),
                                Some("saved layout".into()),
                            ));
                        }
                        IpcRequest::SetGestureMode { mode } => {
                            let mut next = cfg.clone();
                            next.gesture_mode = mode;
                            if let Err(err) = next.save(&opts.config_path) {
                                let _ = cmd.reply.send(IpcResponse::Error {message: err.to_string()});
                                continue;
                            }
                            cfg = next;
                            opts.gesture_mode = mode;
                            engine.set_gesture_mode(mode);
                            #[cfg(all(target_os = "macos", feature = "native"))]
                            if opts.enable_kvm {
                                // Respect active per-device gesture overrides even when global is Off.
                                _multitouch_handle = None;
                                last_applied_mt_mode = None;
                                last_mt_target = None;
                                _multitouch_handle = spawn_multitouch_for_mode(
                                    effective_multitouch_mode(&cfg, mode),
                                    &safety,
                                    &mt_async_tx,
                                );
                            }
                            let snap = make_snapshot(&engine, &peers, &pending_peers, &file_transfers, &cfg);
                            let _ = cmd.reply.send(IpcResponse::ok(Some(Box::new(snap)), Some(format!("gesture_mode={mode:?}"))));
                        }
                        IpcRequest::SetGestureRules { gesture_rules } => {
                            let mut next = cfg.clone();
                            next.gesture_rules = gesture_rules.clone();
                            if let Err(err) = next.save(&opts.config_path) {
                                let _ = cmd.reply.send(IpcResponse::Error {
                                    message: err.to_string(),
                                });
                                continue;
                            }
                            cfg = next;
                            engine.set_gesture_rules(gesture_rules);
                            let snap = make_snapshot(&engine, &peers, &pending_peers, &file_transfers, &cfg);
                            let _ = cmd.reply.send(IpcResponse::ok(Some(Box::new(snap)), Some("updated gesture_rules".into())));
                        }
                        IpcRequest::SetKeyRules { key_rules } => {
                            let mut next = cfg.clone();
                            next.key_rules = key_rules.clone();
                            if let Err(err) = next.save(&opts.config_path) {
                                let _ = cmd.reply.send(IpcResponse::Error {
                                    message: err.to_string(),
                                });
                                continue;
                            }
                            cfg = next;
                            engine.set_key_rules(key_rules);
                            let snap = make_snapshot(&engine, &peers, &pending_peers, &file_transfers, &cfg);
                            let _ = cmd.reply.send(IpcResponse::ok(Some(Box::new(snap)), Some("updated key_rules".into())));
                        }
                        IpcRequest::SetPeerDirection { host_id, direction } => {
                            let mut next = cfg.clone();
                            if let Some(trusted) = next.trusted_peers.get_mut(&host_id) {
                                trusted.direction = direction;
                            } else if !peers.contains_key(&host_id) {
                                let _ = cmd.reply.send(IpcResponse::Error {
                                    message: format!("unknown peer '{host_id}'"),
                                });
                                continue;
                            }
                            if let Err(err) = next.save(&opts.config_path) {
                                let _ = cmd.reply.send(IpcResponse::Error {
                                    message: err.to_string(),
                                });
                                continue;
                            }
                            cfg = next;
                            if let Some(active) = peers.get_mut(&host_id) {
                                active.direction = direction;
                            }
                            let sender_os = engine.active_receiving_os();
                            let actions = engine.set_peer_direction(&host_id, direction, now);
                            let sender_os = sender_os.or_else(|| engine.active_receiving_os());
                            execute_hub_actions_with_sender(
                                actions,
                                &peers,
                                &safety,
                                &hb_notify,
                                &opts,
                                &mut injector,
                                sender_os,
                            )
                            .await;
                            logbuf::push_log_with_meta(
                                "INFO",
                                "rimless::mesh",
                                Some("network"),
                                Some(&host_id),
                                format!("Updated control direction for {host_id} -> {direction:?}"),
                            );
                            let snap = make_snapshot(&engine, &peers, &pending_peers, &file_transfers, &cfg);
                            let _ = cmd.reply.send(IpcResponse::ok(
                                Some(Box::new(snap)),
                                Some(format!("direction={direction:?}")),
                            ));
                        }
                        IpcRequest::SetPeerInputOverride {
                            host_id,
                            input_override,
                        } => {
                            let mut cleaned = input_override.filter(|ov| !ov.is_empty());
                            if let Some(ref mut ov) = cleaned {
                                let bad_scroll = ov
                                    .mouse_wheel_scroll
                                    .is_some_and(|s| !scroll_profile_is_finite(&s))
                                    || ov
                                        .trackpad_scroll
                                        .is_some_and(|s| !scroll_profile_is_finite(&s));
                                if bad_scroll {
                                    let _ = cmd.reply.send(IpcResponse::Error {
                                        message: "scroll profile values must be finite numbers".into(),
                                    });
                                    continue;
                                }
                                if let Some(speed) = ov.pointer_speed {
                                    if !speed.is_finite() {
                                        let _ = cmd.reply.send(IpcResponse::Error {
                                            message: "pointer_speed must be a finite number".into(),
                                        });
                                        continue;
                                    }
                                    ov.pointer_speed =
                                        Some(crate::config::clamp_pointer_speed(speed));
                                }
                            }
                            let mut next = cfg.clone();
                            let Some(trusted) = next.trusted_peers.get_mut(&host_id) else {
                                let _ = cmd.reply.send(IpcResponse::Error {
                                    message: format!("unknown peer '{host_id}'"),
                                });
                                continue;
                            };
                            trusted.input_override = cleaned.clone();
                            if let Err(err) = next.save(&opts.config_path) {
                                let _ = cmd.reply.send(IpcResponse::Error {
                                    message: err.to_string(),
                                });
                                continue;
                            }
                            cfg = next;
                            engine.set_peer_input_override(&host_id, cleaned.clone());
                            #[cfg(all(target_os = "macos", feature = "native"))]
                            if opts.enable_kvm {
                                let needed_mode = effective_multitouch_mode(&cfg, opts.gesture_mode);
                                _multitouch_handle = None;
                                last_applied_mt_mode = None;
                                last_mt_target = None;
                                _multitouch_handle =
                                    spawn_multitouch_for_mode(needed_mode, &safety, &mt_async_tx);
                            }
                            logbuf::push_log_with_meta(
                                "INFO",
                                "rimless::keymap",
                                Some("input"),
                                Some(&host_id),
                                if cleaned.is_some() {
                                    format!("Saved custom input profile for {host_id}")
                                } else {
                                    format!("Reset {host_id} to inherit global input defaults")
                                },
                            );
                            let snap = make_snapshot(&engine, &peers, &pending_peers, &file_transfers, &cfg);
                            let _ = cmd.reply.send(IpcResponse::ok(
                                Some(Box::new(snap)),
                                Some(format!("updated input override for {host_id}")),
                            ));
                        }
                        IpcRequest::SetDeviceName {
                            host_id,
                            display_name,
                        } => {
                            let trimmed = display_name.trim();
                            let mut next = cfg.clone();
                            match host_id {
                                None => {
                                    let resolved = if trimmed.is_empty() {
                                        crate::config::default_host_name()
                                    } else {
                                        trimmed.to_owned()
                                    };
                                    next.host_name = resolved.clone();
                                    if let Err(err) = next.save(&opts.config_path) {
                                        let _ = cmd.reply.send(IpcResponse::Error {
                                            message: err.to_string(),
                                        });
                                        continue;
                                    }
                                    cfg = next;
                                    local_info.host_name = resolved.clone();
                                    *local_host_name_shared
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner()) = resolved.clone();
                                    if let Some(ref ctx) = dial_ctx {
                                        if let Ok(mut guard) = ctx.local_info.write() {
                                            guard.host_name = resolved.clone();
                                        }
                                        ctx.discovery.update_mdns_advertisement(&local_info);
                                    }
                                    let frame = ControlFrame::HostNameChanged {
                                        host_name: resolved,
                                    };
                                    for peer in peers.values() {
                                        let _ = peer.tcp_tx.try_send(frame.clone());
                                    }
                                }
                                Some(id) => {
                                    let Some(trusted) = next.trusted_peers.get_mut(&id) else {
                                        let _ = cmd.reply.send(IpcResponse::Error {
                                            message: format!("unknown peer '{id}'"),
                                        });
                                        continue;
                                    };
                                    trusted.display_name =
                                        (!trimmed.is_empty()).then(|| trimmed.to_owned());
                                    let resolved_peer_name = trusted
                                        .display_name
                                        .clone()
                                        .unwrap_or_else(|| trusted.host_name.clone());
                                    let peer_os = peers
                                        .get(&id)
                                        .map(|p| p.remote_info.os)
                                        .or(trusted.last_os)
                                        .unwrap_or(rimless_proto::OsKind::MacOS);
                                    if let Err(err) = next.save(&opts.config_path) {
                                        let _ = cmd.reply.send(IpcResponse::Error {
                                            message: err.to_string(),
                                        });
                                        continue;
                                    }
                                    peer_meta_shared
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner())
                                        .insert(id.clone(), (resolved_peer_name, peer_os));
                                    cfg = next;
                                }
                            }
                            let snap = make_snapshot(
                                &engine,
                                &peers,
                                &pending_peers,
                                &file_transfers,
                                &cfg,
                            );
                            let _ = cmd.reply.send(IpcResponse::ok(
                                Some(Box::new(snap)),
                                Some("updated device display name".into()),
                            ));
                        }
                        IpcRequest::SetPeerDisabled { host_id, disabled } => {
                            let mut next = cfg.clone();
                            let Some(trusted) = next.trusted_peers.get_mut(&host_id) else {
                                let _ = cmd.reply.send(IpcResponse::Error {
                                    message: format!("unknown peer '{host_id}'"),
                                });
                                continue;
                            };
                            if trusted.disabled == disabled {
                                let snap = make_snapshot(
                                    &engine,
                                    &peers,
                                    &pending_peers,
                                    &file_transfers,
                                    &cfg,
                                );
                                let _ = cmd.reply.send(IpcResponse::ok(
                                    Some(Box::new(snap)),
                                    Some(format!("peer_disabled={disabled}")),
                                ));
                                continue;
                            }
                            trusted.disabled = disabled;
                            let saved_addrs = trusted.last_addrs.clone();
                            if let Err(err) = next.save(&opts.config_path) {
                                let _ = cmd.reply.send(IpcResponse::Error {
                                    message: err.to_string(),
                                });
                                continue;
                            }
                            cfg = next;

                            if disabled {
                                drain_completed_receivers(
                                    &peers,
                                    &mut file_transfers,
                                    &clip_recv_flag,
                                    &clip_generation,
                                    &clip_apply_tx,
                                );
                                cancel_peer_transfers(
                                    &peers,
                                    &mut file_transfers,
                                    Some(&host_id),
                                    "paused",
                                );
                                if let Some(mut old) = peers.remove(&host_id) {
                                    let _ = old
                                        .tcp_tx
                                        .try_send(ControlFrame::PeerPaused { paused: true });
                                    tokio::time::sleep(Duration::from_millis(30)).await;
                                    clip_generation.fetch_add(1, Ordering::AcqRel);
                                    old.abort_tasks();
                                    let sender_os = engine.active_receiving_os();
                                    let actions = engine.remove_peer(&host_id, now);
                                    execute_hub_actions_with_sender(
                                        actions,
                                        &peers,
                                        &safety,
                                        &hb_notify,
                                        &opts,
                                        &mut injector,
                                        sender_os,
                                    )
                                    .await;
                                }
                                pending_peers.remove(&host_id);
                                // Keep host_id in `connected_ids` so background dialers never auto-dial it.
                                connected_ids.lock().await.insert(host_id.clone());
                                logbuf::push_log_with_meta(
                                    "INFO",
                                    "rimless::mesh",
                                    Some("network"),
                                    Some(&host_id),
                                    format!("Paused peer '{host_id}' (trust preserved)"),
                                );
                            } else {
                                let already_present = peers.contains_key(&host_id)
                                    || pending_peers.contains_key(&host_id);
                                if !already_present {
                                    connected_ids.lock().await.remove(&host_id);
                                }
                                logbuf::push_log_with_meta(
                                    "INFO",
                                    "rimless::mesh",
                                    Some("network"),
                                    Some(&host_id),
                                    format!("Resumed peer '{host_id}'"),
                                );
                                // Immediately nudge an outbound reconnect to discovered or remembered addrs.
                                if !already_present {
                                if let Some(ctx) = dial_ctx.clone() {
                                    ctx.discovery.wake_workers();
                                    let (discovered_addr, awdl_svc) = discovered_peers
                                        .lock()
                                        .await
                                        .get(&host_id)
                                        .map(|rec| {
                                            let addr = rec
                                                .addresses
                                                .first()
                                                .and_then(|a| a.parse::<std::net::IpAddr>().ok())
                                                .map(|ip| SocketAddr::new(ip, rec.tcp_port).to_string());
                                            (addr, rec.awdl_service.clone())
                                        })
                                        .unwrap_or((None, None));
                                    let mut addrs = Vec::new();
                                    if let Some(a) = discovered_addr {
                                        addrs.push(a);
                                    }
                                    for a in saved_addrs {
                                        if !addrs.contains(&a) {
                                            addrs.push(a);
                                        }
                                    }
                                    let info = local_info.clone();
                                    let conn_ids = Arc::clone(&connected_ids);
                                    tokio::spawn(async move {
                                        let auth = ctx
                                            .auth
                                            .read()
                                            .map(|g| g.clone())
                                            .unwrap_or(PairingAuth::Unauthenticated);
                                        let dial_cfg = TcpControlConfig {
                                            handshake_timeout: Duration::from_secs(3),
                                            ..Default::default()
                                        };
                                        #[cfg(all(target_os = "macos", feature = "awdl"))]
                                        if let Some(svc) =
                                            awdl_svc.filter(|_| ctx.awdl_enabled.load(Ordering::Acquire))
                                        {
                                            if let Ok(sess) = connect_peer_awdl_service(
                                                &svc,
                                                &ctx.keypair,
                                                &auth,
                                                &dial_cfg,
                                                info.clone(),
                                            )
                                            .await
                                            {
                                                let rid = sess.remote_info.host_id.clone();
                                                if !conn_ids.lock().await.contains(&rid) {
                                                    let _ = ctx
                                                        .session_tx
                                                        .send(IncomingSession::auto_outbound(sess))
                                                        .await;
                                                }
                                                return;
                                            }
                                        }
                                        #[cfg(not(all(target_os = "macos", feature = "awdl")))]
                                        let _ = awdl_svc;
                                        for target in addrs {
                                            if let Ok(sess) = connect_peer(
                                                &target,
                                                &ctx.keypair,
                                                &auth,
                                                &dial_cfg,
                                                info.clone(),
                                            )
                                            .await
                                            {
                                                let rid = sess.remote_info.host_id.clone();
                                                if !conn_ids.lock().await.contains(&rid) {
                                                    let _ = ctx
                                                        .session_tx
                                                        .send(IncomingSession::auto_outbound(sess))
                                                        .await;
                                                }
                                                break;
                                            }
                                        }
                                    });
                                }
                                }
                            }
                            #[cfg(all(target_os = "macos", feature = "native"))]
                            if opts.enable_kvm {
                                let needed_mode = effective_multitouch_mode(&cfg, opts.gesture_mode);
                                _multitouch_handle = None;
                                last_applied_mt_mode = None;
                                last_mt_target = None;
                                _multitouch_handle =
                                    spawn_multitouch_for_mode(needed_mode, &safety, &mt_async_tx);
                            }

                            let snap = make_snapshot(
                                &engine,
                                &peers,
                                &pending_peers,
                                &file_transfers,
                                &cfg,
                            );
                            let _ = cmd.reply.send(IpcResponse::ok(
                                Some(Box::new(snap)),
                                Some(format!("peer_disabled={disabled}")),
                            ));
                        }
                        IpcRequest::SetScrollProfiles {
                            mouse_wheel,
                            trackpad,
                        } => {
                            if !scroll_profile_is_finite(&mouse_wheel)
                                || !scroll_profile_is_finite(&trackpad)
                            {
                                let _ = cmd.reply.send(IpcResponse::Error {
                                    message: "scroll profile values must be finite numbers".into(),
                                });
                                continue;
                            }
                            let mut next = cfg.clone();
                            next.mouse_wheel_scroll = mouse_wheel;
                            next.trackpad_scroll = trackpad;
                            if let Err(err) = next.save(&opts.config_path) {
                                let _ = cmd.reply.send(IpcResponse::Error {
                                    message: err.to_string(),
                                });
                                continue;
                            }
                            cfg = next;
                            engine.set_scroll_profiles(mouse_wheel, trackpad);
                            let snap = make_snapshot(&engine, &peers, &pending_peers, &file_transfers, &cfg);
                            let _ = cmd.reply.send(IpcResponse::ok(Some(Box::new(snap)), Some("updated scroll profiles".into())));
                        }
                        IpcRequest::SetSafety {
                            edge_push_px,
                            dead_corner_mm,
                            crossing_modifier,
                            shake_to_recall,
                            prevent_fullscreen_crossing,
                            normalize_pointer_speed,
                            pointer_speed,
                            clipboard_mode,
                            clipboard_max_mb,
                            sync_lock_keys,
                            sync_screen_lock,
                            start_minimized,
                            file_save_dir,
                        } => {
                            if edge_push_px.is_some_and(|v| !v.is_finite())
                                || dead_corner_mm.is_some_and(|v| !v.is_finite())
                                || pointer_speed.is_some_and(|v| !v.is_finite())
                            {
                                let _ = cmd.reply.send(IpcResponse::Error {
                                    message: "safety thresholds must be finite numbers".into(),
                                });
                                continue;
                            }
                            let mut next = cfg.clone();
                            if let Some(px) = edge_push_px {
                                next.safety.edge_push_px = px.max(0.0);
                            }
                            if let Some(mm) = dead_corner_mm {
                                next.safety.dead_corner_mm = mm.clamp(0.0, 60.0);
                            }
                            if let Some(cm) = crossing_modifier {
                                next.safety.crossing_modifier = cm;
                            }
                            if let Some(shake) = shake_to_recall {
                                next.safety.shake_to_recall = shake;
                            }
                            if let Some(fs) = prevent_fullscreen_crossing {
                                next.safety.prevent_fullscreen_crossing = fs;
                            }
                            if let Some(norm) = normalize_pointer_speed {
                                next.safety.normalize_pointer_speed = norm;
                            }
                            if let Some(speed) = pointer_speed {
                                next.safety.pointer_speed =
                                    crate::config::clamp_pointer_speed(speed);
                            }
                            if let Some(mode) = clipboard_mode {
                                next.safety.clipboard_mode = mode;
                            }
                            if let Some(mb) = clipboard_max_mb {
                                next.safety.clipboard_max_mb = mb.clamp(1, 64);
                            }
                            if let Some(lk) = sync_lock_keys {
                                next.safety.sync_lock_keys = lk;
                            }
                            if let Some(sl) = sync_screen_lock {
                                next.safety.sync_screen_lock = sl;
                            }
                            if let Some(sm) = start_minimized {
                                next.safety.start_minimized = sm;
                            }
                            let save_dir_changed = file_save_dir.is_some();
                            if let Some(dir) = file_save_dir {
                                let trimmed = dir.trim();
                                next.safety.file_save_dir =
                                    (!trimmed.is_empty()).then(|| trimmed.to_owned());
                                let resolved = next.safety.resolved_file_save_dir();
                                if resolved.exists() && !resolved.is_dir() {
                                    let _ = cmd.reply.send(IpcResponse::Error {
                                        message: format!(
                                            "file save path '{}' is not a directory",
                                            resolved.display()
                                        ),
                                    });
                                    continue;
                                }
                            }
                            if let Err(err) = next.save(&opts.config_path) {
                                let _ = cmd.reply.send(IpcResponse::Error {
                                    message: err.to_string(),
                                });
                                continue;
                            }
                            cfg = next;
                            opts.safety.sync_lock_keys = cfg.safety.sync_lock_keys;
                            if edge_push_px.is_some() {
                                engine.set_edge_push_px(cfg.safety.edge_push_px);
                            }
                            if dead_corner_mm.is_some() {
                                engine.set_dead_corner_mm(cfg.safety.dead_corner_mm);
                            }
                            if crossing_modifier.is_some() {
                                engine.set_crossing_modifier(cfg.safety.crossing_modifier);
                            }
                            if shake_to_recall.is_some() {
                                engine.set_shake_to_recall(cfg.safety.shake_to_recall);
                            }
                            if prevent_fullscreen_crossing.is_some() {
                                engine.set_prevent_fullscreen_crossing(
                                    cfg.safety.prevent_fullscreen_crossing,
                                );
                            }
                            if normalize_pointer_speed.is_some() {
                                engine.set_normalize_pointer_speed(
                                    cfg.safety.normalize_pointer_speed,
                                );
                            }
                            if pointer_speed.is_some() {
                                engine.set_pointer_speed(cfg.safety.pointer_speed);
                            }
                            if let Some(mode) = clipboard_mode {
                                clip_send_flag.store(
                                    opts.enable_clipboard && !engine.paused() && mode.allows_send(),
                                    Ordering::Release,
                                );
                                clip_recv_flag.store(
                                    opts.enable_clipboard
                                        && !engine.paused()
                                        && mode.allows_receive(),
                                    Ordering::Release,
                                );
                                clip_generation.fetch_add(1, Ordering::AcqRel);
                            }
                            if clipboard_max_mb.is_some() {
                                let bytes = (cfg.safety.clipboard_max_mb as usize) * 1024 * 1024;
                                clip_max_bytes_limit.store(bytes, Ordering::Release);
                                clipboard_sync
                                    .lock()
                                    .await
                                    .set_limits(DEFAULT_MAX_CLIPBOARD_BYTES.min(bytes), bytes);
                            }
                            if save_dir_changed {
                                file_transfers.set_dest_dir(cfg.safety.resolved_file_save_dir());
                            }
                            let snap = make_snapshot(&engine, &peers, &pending_peers, &file_transfers, &cfg);
                            let _ = cmd.reply.send(IpcResponse::ok(
                                Some(Box::new(snap)),
                                Some("updated safety settings".into()),
                            ));
                        }
                        IpcRequest::SetUiPrefs {
                            locale,
                            theme,
                            check_updates,
                        } => {
                            let mut next = cfg.clone();
                            if let Some(raw_locale) = locale {
                                let trimmed = raw_locale.trim();
                                match trimmed {
                                    "" => next.ui.locale = None,
                                    "zh" | "en" => next.ui.locale = Some(trimmed.to_owned()),
                                    _ => {
                                        let _ = cmd.reply.send(IpcResponse::Error {
                                            message: format!("unsupported locale '{trimmed}'"),
                                        });
                                        continue;
                                    }
                                }
                            }
                            if let Some(raw_theme) = theme {
                                let trimmed = raw_theme.trim();
                                match trimmed {
                                    "auto" | "light" | "dark" => {
                                        next.ui.theme = trimmed.to_owned();
                                    }
                                    _ => {
                                        let _ = cmd.reply.send(IpcResponse::Error {
                                            message: format!("unsupported theme '{trimmed}'"),
                                        });
                                        continue;
                                    }
                                }
                            }
                            if let Some(check) = check_updates {
                                next.ui.check_updates = check;
                            }
                            if let Err(err) = next.save(&opts.config_path) {
                                let _ = cmd.reply.send(IpcResponse::Error {
                                    message: err.to_string(),
                                });
                                continue;
                            }
                            cfg = next;
                            let snap = make_snapshot(&engine, &peers, &pending_peers, &file_transfers, &cfg);
                            let _ = cmd.reply.send(IpcResponse::ok(
                                Some(Box::new(snap)),
                                Some("updated UI preferences".into()),
                            ));
                        }
                        IpcRequest::SetHotkeys { hotkeys } => {
                            if let Err(message) = hotkeys.validate() {
                                let _ = cmd.reply.send(IpcResponse::Error { message });
                                continue;
                            }
                            let mut next = cfg.clone();
                            next.hotkeys = hotkeys.clone();
                            if let Err(err) = next.save(&opts.config_path) {
                                let _ = cmd.reply.send(IpcResponse::Error {
                                    message: err.to_string(),
                                });
                                continue;
                            }
                            cfg = next;
                            engine.set_hotkeys(hotkeys);
                            let snap = make_snapshot(&engine, &peers, &pending_peers, &file_transfers, &cfg);
                            let _ = cmd.reply.send(IpcResponse::ok(Some(Box::new(snap)), Some("updated global hotkeys".into())));
                        }
                        IpcRequest::SetPairCode { pair_code } => {
                            let code = match crate::config::normalize_pair_code(&pair_code) {
                                Ok(code) => code,
                                Err(message) => {
                                    let _ = cmd.reply.send(IpcResponse::Error { message: message.into() });
                                    continue;
                                }
                            };
                            {
                                let trimmed = code.as_str();
                                let mut next = cfg.clone();
                                next.pair_code = trimmed.to_owned();
                                if let Err(err) = next.save(&opts.config_path) {
                                    let _ = cmd.reply.send(IpcResponse::Error { message: err.to_string() });
                                    continue;
                                }
                                cfg = next;
                                if let Some(ref ctx) = dial_ctx {
                                    if let Ok(mut guard) = ctx.auth.write() {
                                        *guard = PairingAuth::mesh_code(trimmed);
                                    }
                                    ctx.pair_code_mismatch.lock().await.clear();
                                    ctx.discovery
                                        .open_same_code_probe_window(SAME_CODE_PROBE_WINDOW);
                                }
                                let snap = make_snapshot(&engine, &peers, &pending_peers, &file_transfers, &cfg);
                                let _ = cmd.reply.send(IpcResponse::ok(Some(Box::new(snap)), Some("pairing code updated".into())));
                            }
                        }
                        IpcRequest::RefreshDiscovery => {
                            if let Some(ref ctx) = dial_ctx {
                                ctx.discovery.update_mdns_advertisement(&local_info);
                                ctx.discovery.request_refresh();
                            }
                            let snap = make_snapshot(
                                &engine,
                                &peers,
                                &pending_peers,
                                &file_transfers,
                                &cfg,
                            );
                            let _ = cmd.reply.send(IpcResponse::ok(
                                Some(Box::new(snap)),
                                Some("refreshing peer discovery".into()),
                            ));
                        }
                        IpcRequest::SetAwdl { enabled } => {
                            #[cfg(not(all(target_os = "macos", feature = "awdl")))]
                            {
                                let _ = enabled;
                                let _ = cmd.reply.send(IpcResponse::Error {
                                    message: "Apple P2P (AWDL) requires a macOS build with AWDL support".into(),
                                });
                            }
                            #[cfg(all(target_os = "macos", feature = "awdl"))]
                            {
                                let mut next = cfg.clone();
                                next.transport.awdl_enabled = enabled;
                                if let Err(err) = next.save(&opts.config_path) {
                                    let _ = cmd.reply.send(IpcResponse::Error {
                                        message: err.to_string(),
                                    });
                                    continue;
                                }
                                cfg = next;
                                for w in awdl_workers.drain(..) {
                                    w.abort();
                                }
                                if let Some(ref ctx) = dial_ctx {
                                    ctx.awdl_generation.fetch_add(1, Ordering::AcqRel);
                                    ctx.awdl_enabled.store(enabled, Ordering::Release);
                                    if enabled {
                                        awdl_workers = spawn_awdl_mesh_workers(
                                            &local_info,
                                            ctx,
                                            &connected_ids,
                                            &discovered_peers,
                                        )
                                        .await;
                                    } else {
                                        let mut guard = discovered_peers.lock().await;
                                        for rec in guard.values_mut() {
                                            rec.awdl_service = None;
                                        }
                                        guard.retain(|_, rec| !rec.addresses.is_empty());
                                    }
                                }
                                if !enabled {
                                    let awdl_active_ids: Vec<String> = peers
                                        .iter()
                                        .filter(|(_, p)| p.transport == TransportKind::Awdl)
                                        .map(|(id, _)| id.clone())
                                        .collect();
                                    if !awdl_active_ids.is_empty() {
                                        drain_completed_receivers(
                                            &peers,
                                            &mut file_transfers,
                                            &clip_recv_flag,
                                            &clip_generation,
                                            &clip_apply_tx,
                                        );
                                        for host_id in awdl_active_ids {
                                            cancel_peer_transfers(
                                                &peers,
                                                &mut file_transfers,
                                                Some(&host_id),
                                                "awdl disabled",
                                            );
                                            if let Some(mut old) = peers.remove(&host_id) {
                                                old.abort_tasks();
                                                connected_ids.lock().await.remove(&host_id);
                                                let sender_os = engine.active_receiving_os();
                                                let actions = engine.remove_peer(&host_id, now);
                                                execute_hub_actions_with_sender(
                                                    actions,
                                                    &peers,
                                                    &safety,
                                                    &hb_notify,
                                                    &opts,
                                                    &mut injector,
                                                    sender_os,
                                                )
                                                .await;
                                            }
                                        }
                                        clip_generation.fetch_add(1, Ordering::AcqRel);
                                    }
                                    let awdl_pending_ids: Vec<String> = pending_peers
                                        .iter()
                                        .filter(|(_, p)| {
                                            p.parts_ref().transport == TransportKind::Awdl
                                        })
                                        .map(|(id, _)| id.clone())
                                        .collect();
                                    for host_id in awdl_pending_ids {
                                        pending_peers.remove(&host_id);
                                        connected_ids.lock().await.remove(&host_id);
                                    }
                                }
                                let snap = make_snapshot(
                                    &engine,
                                    &peers,
                                    &pending_peers,
                                    &file_transfers,
                                    &cfg,
                                );
                                let msg = if enabled {
                                    "Apple P2P (AWDL) enabled"
                                } else {
                                    "Apple P2P (AWDL) disabled"
                                };
                                let _ = cmd.reply.send(IpcResponse::ok(
                                    Some(Box::new(snap)),
                                    Some(msg.into()),
                                ));
                            }
                        }
                        IpcRequest::ConnectPeer {
                            addr,
                            host_id,
                            pair_code,
                        } => {
                            let explicit_code = match pair_code
                                .as_deref()
                                .map(crate::config::normalize_pair_code)
                                .transpose()
                            {
                                Ok(code) => code,
                                Err(message) => {
                                    let _ = cmd.reply.send(IpcResponse::Error {
                                        message: message.into(),
                                    });
                                    continue;
                                }
                            };
                            let target_host_id = host_id
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(str::to_owned);
                            if addr.trim().is_empty() {
                                let Some(peer_id) = target_host_id else {
                                    let _ = cmd.reply.send(IpcResponse::Error {
                                        message: "Invalid host or port. Use a hostname or IP address and an optional port (1–65535).".into(),
                                    });
                                    continue;
                                };
                                let record = discovered_peers.lock().await.get(&peer_id).cloned();
                                let Some(record) = record else {
                                    let _ = cmd.reply.send(IpcResponse::Error {
                                        message: "Device is no longer nearby; refresh or connect by IP.".into(),
                                    });
                                    continue;
                                };
                                rejected_cooldowns.remove(&peer_id);
                                remote_paused_peers.lock().unwrap().remove(&peer_id);
                                let display_label = cfg
                                    .effective_peer_name(&peer_id, &record.host_name)
                                    .to_owned();
                                let lan_target = record
                                    .addresses
                                    .first()
                                    .and_then(|a| a.parse().ok())
                                    .map(|ip| SocketAddr::new(ip, record.tcp_port).to_string());
                                let awdl_svc = record.awdl_service.clone();
                                if let Some(ctx) = dial_ctx.clone() {
                                    ctx.pair_code_mismatch.lock().await.remove(&peer_id);
                                    if let Some(ref lan) = lan_target {
                                        ctx.pair_code_mismatch.lock().await.remove(lan);
                                    }
                                    let attempt =
                                        ctx.feedback.begin_target(&display_label, Some(peer_id.clone()));
                                    let info = local_info.clone();
                                    let conn_ids = Arc::clone(&connected_ids);
                                    let dials_set = Arc::clone(&in_flight_dials);
                                    let target_label = display_label.clone();
                                    let peer_id_task = peer_id.clone();
                                    dials_set.lock().await.insert(peer_id.clone());
                                    tokio::spawn(async move {
                                        let auth = match explicit_code.as_deref() {
                                            Some(code) => PairingAuth::mesh_code(code),
                                            None => ctx
                                                .auth
                                                .read()
                                                .map(|g| g.clone())
                                                .unwrap_or(PairingAuth::Unauthenticated),
                                        };
                                        let dial_cfg = TcpControlConfig {
                                            handshake_timeout: Duration::from_secs(5),
                                            ..Default::default()
                                        };
                                        #[cfg(all(target_os = "macos", feature = "awdl"))]
                                        let result = if let Some(svc) =
                                            awdl_svc.filter(|_| ctx.awdl_enabled.load(Ordering::Acquire))
                                        {
                                            connect_peer_awdl_service(
                                                &svc,
                                                &ctx.keypair,
                                                &auth,
                                                &dial_cfg,
                                                info,
                                            )
                                            .await
                                        } else if let Some(lan) = lan_target {
                                            connect_peer(&lan, &ctx.keypair, &auth, &dial_cfg, info)
                                                .await
                                        } else {
                                            Err(rimless_net::NetError::Io(std::io::Error::new(
                                                std::io::ErrorKind::NotConnected,
                                                "AWDL is disabled and no LAN address is available",
                                            )))
                                        };
                                        #[cfg(not(all(target_os = "macos", feature = "awdl")))]
                                        let result = {
                                            let _ = awdl_svc;
                                            if let Some(lan) = lan_target {
                                                connect_peer(&lan, &ctx.keypair, &auth, &dial_cfg, info)
                                                    .await
                                            } else {
                                                Err(rimless_net::NetError::Io(std::io::Error::new(
                                                    std::io::ErrorKind::NotConnected,
                                                    "No reachable address for discovered peer",
                                                )))
                                            }
                                        };
                                        dials_set.lock().await.remove(&peer_id_task);
                                        match result {
                                            Ok(sess) => {
                                                let rid = sess.remote_info.host_id.clone();
                                                if !conn_ids.lock().await.contains(&rid) {
                                                    let _ = ctx
                                                        .session_tx
                                                        .send(
                                                            IncomingSession::manual_discovered_outbound(
                                                                sess,
                                                                explicit_code,
                                                                target_label,
                                                                attempt,
                                                            ),
                                                        )
                                                        .await;
                                                }
                                            }
                                            Err(err) => {
                                                let version = match &err {
                                                    rimless_net::NetError::Proto(
                                                        rimless_proto::ProtoError::UnsupportedVersion(v),
                                                    ) => Some(*v),
                                                    _ => None,
                                                };
                                                ctx.feedback.report(attempt, version, false);
                                                eprintln!(
                                                    "[Mesh] Manual discovered dial to '{peer_id_task}' failed: {err}"
                                                );
                                            }
                                        }
                                    });
                                }
                                let snap = make_snapshot(
                                    &engine,
                                    &peers,
                                    &pending_peers,
                                    &file_transfers,
                                    &cfg,
                                );
                                let _ = cmd.reply.send(IpcResponse::ok(
                                    Some(Box::new(snap)),
                                    Some(format!("dialing {display_label}")),
                                ));
                                continue;
                            }
                            let Some(normalized) = normalize_peer_addr(&addr) else {
                                let _ = cmd.reply.send(IpcResponse::Error {
                                    message: "Invalid host or port. Use a hostname or IP address and an optional port (1–65535).".into(),
                                });
                                continue;
                            };
                            if let Some(ref peer_id) = target_host_id {
                                rejected_cooldowns.remove(peer_id);
                            }
                            {
                                let disc = discovered_peers.lock().await;
                                for (hid, rec) in disc.iter() {
                                    if rec.addresses.iter().any(|a| {
                                        a.parse()
                                            .ok()
                                            .map(|ip| SocketAddr::new(ip, rec.tcp_port).to_string())
                                            .as_deref()
                                            == Some(normalized.as_str())
                                    }) {
                                        rejected_cooldowns.remove(hid);
                                    }
                                }
                            }
                            let mut next = cfg.clone();
                            next.add_direct_addr(normalized.clone());
                            if let Err(err) = next.save(&opts.config_path) {
                                let _ = cmd.reply.send(IpcResponse::Error {
                                    message: err.to_string(),
                                });
                                continue;
                            }
                            cfg = next;
                            if let Some(ref ctx) = dial_ctx {
                                if let Ok(mut guard) = ctx.direct_addrs.write() {
                                    *guard = rebuild_live_direct_addrs(&cfg, &ctx.cli_direct_addrs);
                                }
                            }
                            if let Some(ctx) = dial_ctx.clone() {
                                let attempt = ctx.feedback.begin(&normalized);
                                let info = local_info.clone();
                                let conn_ids = Arc::clone(&connected_ids);
                                let target = normalized.clone();
                                tokio::spawn(async move {
                                    let auth = match explicit_code.as_deref() {
                                        Some(code) => PairingAuth::mesh_code(code),
                                        None => ctx
                                            .auth
                                            .read()
                                            .map(|g| g.clone())
                                            .unwrap_or(PairingAuth::Unauthenticated),
                                    };
                                    let dial_cfg = TcpControlConfig {
                                        handshake_timeout: Duration::from_secs(4),
                                        ..Default::default()
                                    };
                                    let result = connect_peer(&target, &ctx.keypair, &auth, &dial_cfg, info).await;
                                    if !ctx.has_address(&target) { return; }
                                    match result {
                                        Ok(sess) => {
                                            let rid = sess.remote_info.host_id.clone();
                                            if !conn_ids.lock().await.contains(&rid) {
                                                let _ = ctx
                                                    .session_tx
                                                    .send(IncomingSession::manual_outbound(
                                                        sess,
                                                        explicit_code,
                                                        target,
                                                        attempt,
                                                    ))
                                                    .await;
                                            }
                                        }
                                        Err(err) => {
                                            let version = match &err {
                                                rimless_net::NetError::Proto(rimless_proto::ProtoError::UnsupportedVersion(v)) => Some(*v),
                                                _ => None,
                                            };
                                            ctx.feedback.report(attempt,version,false);
                                            eprintln!(
                                                "[Mesh] Manual dial to '{target}' failed: {err}"
                                            );
                                        }
                                    }
                                });
                            }
                            let snap = make_snapshot(&engine, &peers, &pending_peers, &file_transfers, &cfg);
                            let _ = cmd.reply.send(IpcResponse::ok(Some(Box::new(snap)), Some(format!("dialing {normalized}"))));
                        }
                        IpcRequest::RemoveDirectAddr { addr } => {
                            let raw_trimmed = addr.trim().to_owned();
                            let normalized = normalize_peer_addr(&raw_trimmed);
                            let mut next = cfg.clone();
                            let mut removed = next.remove_direct_addr(&raw_trimmed);
                            if let Some(ref norm) = normalized {
                                if norm != &raw_trimmed {
                                    removed |= next.remove_direct_addr(norm);
                                }
                            }
                            if removed {
                                if let Err(err) = next.save(&opts.config_path) {
                                    let _ = cmd.reply.send(IpcResponse::Error {
                                        message: err.to_string(),
                                    });
                                    continue;
                                }
                                cfg = next;
                                if let Some(ref ctx) = dial_ctx {
                                    if let Ok(mut guard) = ctx.direct_addrs.write() {
                                        *guard = rebuild_live_direct_addrs(&cfg, &ctx.cli_direct_addrs);
                                    }
                                    ctx.pair_code_mismatch.lock().await.remove(normalized.as_deref().unwrap_or(&raw_trimmed));
                                    ctx.feedback.remove(normalized.as_deref().unwrap_or(&raw_trimmed));
                                }
                            }
                            let snap = make_snapshot(&engine, &peers, &pending_peers, &file_transfers, &cfg);
                            let _ = cmd.reply.send(IpcResponse::ok(
                                Some(Box::new(snap)),
                                Some(if removed {
                                    format!("removed saved address {}", raw_trimmed)
                                } else {
                                    "address not found".into()
                                }),
                            ));
                        }
                        IpcRequest::ApprovePeer { host_id } => {
                            let Some(id) = host_id else {
                                let _ = cmd.reply.send(IpcResponse::Error {
                                    message: "approve requires a specific host_id".into(),
                                });
                                continue;
                            };
                            let Some(pending) = pending_peers.remove(&id) else {
                                let _ = cmd.reply.send(IpcResponse::Error {
                                    message: "pending peer not found (it may have expired)".into(),
                                });
                                continue;
                            };
                            let initiated = pending.initiated_locally;
                            let parts = pending.into_parts();
                            let name = parts.remote_info.host_name.clone();
                            remote_paused_peers.lock().unwrap().remove(&id);
                            if let Err(err) = admit_peer(
                                parts.into_admit_parts(),
                                initiated,
                                &local_info,
                                &opts,
                                &mut cfg,
                                &mut engine,
                                &mut peers,
                                &mut file_transfers,
                                &connected_ids,
                                dial_ctx.as_ref(),
                                &safety,
                                &mut injector,
                                &clip_generation,
                                &clip_recv_flag,
                                &clip_apply_tx,
                                &mut next_conn_gen,
                                &swallowing,
                                &hb_notify,
                                &inbound_tx,
                                last_foreground_app.as_deref(),
                            )
                            .await
                            {
                                config_save_retry = Some(Instant::now());
                                let _ = cmd.reply.send(IpcResponse::Error {
                                    message: format!(
                                        "Approved in memory only; failed to save trust. Retrying save: {err}"
                                    ),
                                });
                                continue;
                            }
                            let snap = make_snapshot(&engine, &peers, &pending_peers, &file_transfers, &cfg);
                            let _ = cmd.reply.send(IpcResponse::ok(
                                Some(Box::new(snap)),
                                Some(format!("approved {name} [{id}]")),
                            ));
                        }
                        IpcRequest::RejectPeer { host_id } => {
                            if let Some(pending) = pending_peers.remove(&host_id) {
                                let name = pending.parts_ref().remote_info.host_name.clone();
                                drop(pending);
                                if !peers.contains_key(&host_id) {
                                    connected_ids.lock().await.remove(&host_id);
                                }
                                rejected_cooldowns.insert(host_id.clone(), Instant::now());
                                println!("[Security] Rejected pairing request from '{name}' [{host_id}]");
                                let snap = make_snapshot(&engine, &peers, &pending_peers, &file_transfers, &cfg);
                                let _ = cmd.reply.send(IpcResponse::ok(Some(Box::new(snap)), Some(format!("rejected {name} [{host_id}]"))));
                            } else {
                                let _ = cmd.reply.send(IpcResponse::Error {
                                    message: format!("no pending peer '{host_id}'"),
                                });
                            }
                        }
                        IpcRequest::RevokePeer { host_id } => {
                            let removed_trust = cfg.revoke_peer(&host_id);
                            if removed_trust {
                                if let Some(ref ctx) = dial_ctx {
                                    ctx.discovery.sync_trusted_from_config(&cfg);
                                    if let Ok(mut guard) = ctx.direct_addrs.write() {
                                        *guard = rebuild_live_direct_addrs(&cfg, &ctx.cli_direct_addrs);
                                    }
                                }
                                clip_generation.fetch_add(1, Ordering::AcqRel);
                                files_enabled.store(opts.enable_clipboard && !engine.paused() && enabled_for_files(&cfg), Ordering::Release);
                                #[cfg(all(target_os = "macos", feature = "native"))]
                                if opts.enable_kvm {
                                    let needed_mode = effective_multitouch_mode(&cfg, opts.gesture_mode);
                                    _multitouch_handle = None;
                                    last_applied_mt_mode = None;
                                    last_mt_target = None;
                                    _multitouch_handle =
                                        spawn_multitouch_for_mode(needed_mode, &safety, &mt_async_tx);
                                }
                            }

                            drain_completed_receivers(
                                &peers,
                                &mut file_transfers,
                                &clip_recv_flag,
                                &clip_generation,
                                &clip_apply_tx,
                            );
                            cancel_peer_transfers(
                                &peers,
                                &mut file_transfers,
                                Some(&host_id),
                                "revoked",
                            );
                            context_pulls.fail_peer(&host_id, "revoked");
                            let mut disconnected = false;
                            if let Some(mut old) = peers.remove(&host_id) {
                                let _ = old.tcp_tx.try_send(ControlFrame::PeerRevoked);
                                tokio::time::sleep(Duration::from_millis(30)).await;
                                clip_generation.fetch_add(1, Ordering::AcqRel);
                                old.abort_tasks();
                                connected_ids.lock().await.remove(&host_id);
                                let sender_os = engine.active_receiving_os();
                                let actions = engine.remove_peer(&host_id, now);
                                execute_hub_actions_with_sender(
                                    actions,
                                    &peers,
                                    &safety,
                                    &hb_notify,
                                    &opts,
                                    &mut injector,
                                    sender_os,
                                )
                                .await;
                                disconnected = true;
                            }
                            if pending_peers.remove(&host_id).is_some() {
                                connected_ids.lock().await.remove(&host_id);
                                disconnected = true;
                            }
                            remote_paused_peers.lock().unwrap().remove(&host_id);
                            if removed_trust || disconnected {
                                connected_ids.lock().await.remove(&host_id);
                                if let Err(err) = cfg.save(&opts.config_path) {
                                    config_save_retry = Some(Instant::now());
                                    let _ = cmd.reply.send(IpcResponse::Error {
                                        message: format!(
                                            "Revoked in memory only; trust could return on restart. Retrying save: {err}"
                                        ),
                                    });
                                    continue;
                                }
                                println!("[Security] Revoked trust for peer '{host_id}'");
                                let snap = make_snapshot(&engine, &peers, &pending_peers, &file_transfers, &cfg);
                                let _ = cmd.reply.send(IpcResponse::ok(Some(Box::new(snap)), Some(format!("revoked trust for {host_id}"))));
                            } else {
                                let _ = cmd.reply.send(IpcResponse::Error {
                                    message: format!("unknown peer '{host_id}'"),
                                });
                            }
                        }
                        IpcRequest::SendFile {
                            target_host_id,
                            path,
                        } => {
                            let target_peer = match target_host_id.as_deref() {
                                Some(id) => peers.get(id).map(|p| {
                                    (id.to_owned(), p.conn_gen, p.file_tx.clone())
                                }),
                                None => engine
                                    .active_target_host_id()
                                    .and_then(|id| {
                                        peers.get(id).map(|p| {
                                            (id.to_owned(), p.conn_gen, p.file_tx.clone())
                                        })
                                    })
                                    .or_else(|| {
                                        peers.iter().next().map(|(id, p)| {
                                            (id.clone(), p.conn_gen, p.file_tx.clone())
                                        })
                                    }),
                            };
                            let Some((peer_id, conn_gen, file_tx)) = target_peer else {
                                let _ = cmd.reply.send(IpcResponse::Error {
                                    message: "no connected peer available for file transfer".into(),
                                });
                                continue;
                            };
                            let file_path = PathBuf::from(&path);
                            match std::fs::metadata(&file_path) {
                                Ok(meta) if meta.is_file() => {
                                    let total_bytes = meta.len();
                                    let file_name = file_path
                                        .file_name()
                                        .and_then(|s| s.to_str())
                                        .unwrap_or("file")
                                        .to_owned();
                                    logbuf::push_log(
                                        "INFO",
                                        "rimless::transfer",
                                        format!("Offering '{file_name}' ({total_bytes} B) to {peer_id}"),
                                    );
                                    if cmd.reply.is_closed() || tokio::time::Instant::now() >= cmd.deadline { continue; }
                                    file_transfers.start_send(
                                        &peer_id,
                                        conn_gen,
                                        file_path,
                                        MAX_FILE_TRANSFER_BYTES,
                                        file_tx,
                                        transfer_status_tx.clone(),
                                    );
                                    let snap =
                                        make_snapshot(&engine, &peers, &pending_peers, &file_transfers, &cfg);
                                    let _ = cmd.reply.send(IpcResponse::ok(
                                        Some(Box::new(snap)),
                                        Some(format!("sending '{file_name}' to {peer_id}")),
                                    ));
                                }
                                Ok(_) => {
                                    let _ = cmd.reply.send(IpcResponse::Error {
                                        message: format!("'{path}' is not a regular file"),
                                    });
                                }
                                Err(err) => {
                                    let _ = cmd.reply.send(IpcResponse::Error {
                                        message: format!("cannot read '{path}': {err}"),
                                    });
                                }
                            }
                        }
                        IpcRequest::GetLogs { since_seq, limit } => {
                            let logs = logbuf::query_logs(since_seq, limit);
                            let _ = cmd.reply.send(IpcResponse::Ok {
                                snapshot: None,
                                message: None,
                                logs: Some(logs),
                                activity: None,
                                diagnostics: None,
                                clipboard_history: None,
                                clipboard_entry: None,
                                context_pull: None,
                            });
                        }
                        IpcRequest::ClearLogs => {
                            logbuf::clear_logs();
                            let _ = cmd.reply.send(IpcResponse::ok(
                                None,
                                Some("cleared logs and activity".into()),
                            ));
                        }
                        IpcRequest::GetInputActivity {
                            since_seq,
                            limit,
                            enable_capture,
                        } => {
                            if enable_capture {
                                logbuf::touch_activity_capture();
                            }
                            let activity = logbuf::query_activity(since_seq, limit);
                            let _ = cmd.reply.send(IpcResponse::Ok {
                                snapshot: None,
                                message: None,
                                logs: None,
                                activity: Some(activity),
                                diagnostics: None,
                                clipboard_history: None,
                                clipboard_entry: None,
                                context_pull: None,
                            });
                        }
                        IpcRequest::GetClipboardHistory {
                            query,
                            kind,
                            source_host_id,
                            pinned_only,
                            limit,
                        } => {
                            let parsed_kind = match kind.as_deref() {
                                Some(raw) if !raw.trim().is_empty() => {
                                    match ClipboardEntryKind::parse(raw) {
                                        Some(k) => Some(k),
                                        None => {
                                            let _ = cmd.reply.send(IpcResponse::Error {
                                                message: format!(
                                                    "invalid clipboard kind '{raw}' (expected text, html, image, or files)"
                                                ),
                                            });
                                            continue;
                                        }
                                    }
                                }
                                _ => None,
                            };
                            let filter = ClipboardHistoryQuery {
                                query,
                                kind: parsed_kind,
                                source_host_id,
                                local_host_id: Some(local_info.host_id.clone()),
                                pinned_only,
                                limit,
                            };
                            let items = clipboard_history.lock().await.query(&filter);
                            let _ = cmd.reply.send(IpcResponse::Ok {
                                snapshot: None,
                                message: None,
                                logs: None,
                                activity: None,
                                diagnostics: None,
                                clipboard_history: Some(items),
                                clipboard_entry: None,
                                context_pull: None,
                            });
                        }
                        IpcRequest::GetClipboardEntry { id } => {
                            match clipboard_history.lock().await.get_detail(id) {
                                Some(detail) => {
                                    let _ = cmd.reply.send(IpcResponse::Ok {
                                        snapshot: None,
                                        message: None,
                                        logs: None,
                                        activity: None,
                                        diagnostics: None,
                                        clipboard_history: None,
                                        clipboard_entry: Some(Box::new(detail)),
                                        context_pull: None,
                                    });
                                }
                                None => {
                                    let _ = cmd.reply.send(IpcResponse::Error {
                                        message: format!("clipboard entry {id} not found"),
                                    });
                                }
                            }
                        }
                        IpcRequest::PasteClipboardEntry {
                            id,
                            plain_text_only,
                            trigger_paste,
                        } => {
                            let payload = {
                                let mut store = clipboard_history.lock().await;
                                let payload = store.get_payload(id, plain_text_only);
                                if payload.is_some() {
                                    store.touch(id);
                                }
                                payload
                            };
                            let Some(payload) = payload else {
                                let _ = cmd.reply.send(IpcResponse::Error {
                                    message: format!("clipboard entry {id} not found or payload missing"),
                                });
                                continue;
                            };

                            let digest = match &payload {
                                ClipboardEntryPayload::Text(t) => ClipboardHistoryStore::digest_text(t),
                                ClipboardEntryPayload::Html { html, .. } => ClipboardHistoryStore::digest_html(html),
                                ClipboardEntryPayload::ImagePng(png) => ClipboardHistoryStore::digest_image_png(png),
                                ClipboardEntryPayload::Files(paths) => ClipboardHistoryStore::digest_files(paths),
                            };
                            suppress_history_hash
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .mark_suppressed(digest);

                            let board = clipboard.clone();
                            let write_res = tokio::task::spawn_blocking(move || match payload {
                                ClipboardEntryPayload::Text(text) => board.set_text(&text),
                                ClipboardEntryPayload::Html { html, plain_text } => {
                                    board.set_html(&html, plain_text.as_deref())
                                }
                                ClipboardEntryPayload::ImagePng(png) => board.set_image_png(&png),
                                ClipboardEntryPayload::Files(paths) => board.set_files(&paths),
                            })
                            .await;

                            match write_res {
                                Ok(Ok(())) => {
                                    let should_paste =
                                        trigger_paste.unwrap_or(cfg.clipboard_history.auto_paste);
                                    if should_paste && opts.enable_kvm {
                                        tokio::spawn(async move {
                                            tokio::time::sleep(Duration::from_millis(25)).await;
                                            let _ = tokio::task::spawn_blocking(
                                                rimless_driver::trigger_paste,
                                            )
                                            .await;
                                        });
                                    }
                                    let _ = cmd.reply.send(IpcResponse::ok(
                                        None,
                                        Some(if should_paste {
                                            format!("pasted clipboard entry {id}")
                                        } else {
                                            format!("copied clipboard entry {id} to clipboard")
                                        }),
                                    ));
                                }
                                Ok(Err(err)) => {
                                    let _ = cmd.reply.send(IpcResponse::Error {
                                        message: format!("failed to write clipboard entry {id}: {err}"),
                                    });
                                }
                                Err(err) => {
                                    let _ = cmd.reply.send(IpcResponse::Error {
                                        message: format!("clipboard paste task failed: {err}"),
                                    });
                                }
                            }
                        }
                        IpcRequest::PinClipboardEntry { id, pinned } => {
                            match clipboard_history.lock().await.set_pinned(id, pinned) {
                                Some(now_pinned) => {
                                    let _ = cmd.reply.send(IpcResponse::ok(
                                        None,
                                        Some(format!(
                                            "clipboard entry {id} {}",
                                            if now_pinned { "pinned" } else { "unpinned" }
                                        )),
                                    ));
                                }
                                None => {
                                    let _ = cmd.reply.send(IpcResponse::Error {
                                        message: format!("clipboard entry {id} not found"),
                                    });
                                }
                            }
                        }
                        IpcRequest::DeleteClipboardEntry { id } => {
                            if clipboard_history.lock().await.delete(id) {
                                let _ = cmd.reply.send(IpcResponse::ok(
                                    None,
                                    Some(format!("deleted clipboard entry {id}")),
                                ));
                            } else {
                                let _ = cmd.reply.send(IpcResponse::Error {
                                    message: format!("clipboard entry {id} not found"),
                                });
                            }
                        }
                        IpcRequest::ClearClipboardHistory { include_pinned } => {
                            let removed = clipboard_history.lock().await.clear(include_pinned);
                            let _ = cmd.reply.send(IpcResponse::ok(
                                None,
                                Some(format!("cleared {removed} clipboard history entry(ies)")),
                            ));
                        }
                        IpcRequest::SetClipboardHistoryConfig { config } => {
                            let sanitized = config.sanitized();
                            let mut next = cfg.clone();
                            next.clipboard_history = sanitized.clone();
                            if let Err(err) = next.save(&opts.config_path) {
                                let _ = cmd.reply.send(IpcResponse::Error {
                                    message: err.to_string(),
                                });
                                continue;
                            }
                            cfg = next;
                            history_enabled_flag.store(
                                opts.enable_clipboard && sanitized.enabled,
                                Ordering::Release,
                            );
                            clipboard_history.lock().await.update_config(sanitized);
                            let snap = make_snapshot(&engine, &peers, &pending_peers, &file_transfers, &cfg);
                            let _ = cmd.reply.send(IpcResponse::ok(
                                Some(Box::new(snap)),
                                Some("updated clipboard history settings".into()),
                            ));
                        }
                        IpcRequest::ExportDiagnostics => {
                            let snap = make_snapshot(&engine, &peers, &pending_peers, &file_transfers, &cfg);
                            let _ = cmd.reply.send(crate::diagnostics::export(&snap));
                        }
                        IpcRequest::Shutdown => {
                            let _ = cmd.reply.send(IpcResponse::ok(None, Some("shutting down daemon".into())));
                            println!("Shutdown requested via local IPC.");
                            break HubOutcome::UserShutdown;
                        }
                    }
                }
            }
            _ = safety_ticker.tick() => {
                let now = monotonic_now_ms();
                safety_ticks = safety_ticks.wrapping_add(1);
                context_pulls.expire_timed_out();
                if config_save_retry.is_some_and(|t| t.elapsed() >= Duration::from_secs(5)) {
                    config_save_retry = cfg.save(&opts.config_path).err().map(|_| Instant::now());
                }
                let fired = safety.enforce_deadlines_at(now) || safety.take_emergency_triggered();
                if fired && engine.is_sending() {
                    println!("Safety guard disengaged remote control; restored local cursor.");
                    let actions = engine.on_emergency_or_disconnect(now);
                    execute_hub_actions(
                        actions,
                        &peers,
                        &safety,
                        &hb_notify,
                        &opts,
                        &mut injector,
                    )
                    .await;
                }

                // Every ~200ms while swallowing, refresh cursor disassociation off the HID tap
                // thread so foreground apps or third-party mouse drivers cannot steal the cursor.
                if opts.enable_kvm && safety_ticks % 4 == 0 && engine.is_sending() {
                    rimless_driver::maintain_hidden_cursor(safety.cursor_anchor(), Some(&safety));
                }

                // Every ~1s: recover OS input hooks disabled by display sleep/lock and evict
                // half-open zombie peers so the reconnect watchdog re-establishes fresh links.
                if safety_ticks % 20 == 0 {
                    #[cfg(not(virtual_only))]
                    let mut woke_or_rebound = false;
                    #[cfg(not(virtual_only))]
                    if let Some(ref cap) = _capture_handle {
                        if cap.ensure_tap_enabled() {
                            woke_or_rebound = true;
                            println!("[Mesh] Re-enabled OS input capture tap after wake/timeout.");
                        }
                    } else if opts.enable_kvm
                        && rimless_driver::is_accessibility_trusted()
                        && rimless_driver::is_input_monitoring_trusted()
                    {
                        if injector.is_none() {
                            if let Ok(mut inj) = InputInjector::new() {
                                inj.set_display_bounds(
                                    local_info.displays.iter().map(|d| d.logical_rect).collect(),
                                );
                                injector = Some(inj);
                            }
                        }
                        let (cap_sync_tx, cap_sync_rx) =
                            crossbeam_channel::bounded::<CapturedEvent>(1024);
                        if let Ok(handle) =
                            start_capture_with_safety(cap_sync_tx, safety.clone())
                        {
                            _capture_handle = Some(handle);
                            let tx_clone = cap_async_tx.clone();
                            tokio::task::spawn_blocking(move || {
                                while let Ok(ev) = cap_sync_rx.recv() {
                                    if tx_clone.blocking_send(ev).is_err() {
                                        break;
                                    }
                                }
                            });
                            println!("[Mesh] Input capture automatically activated after OS permission grant.");
                        }
                    }
                    #[cfg(all(target_os = "macos", feature = "native"))]
                    {
                        let mono_now = Instant::now();
                        let wall_now = SystemTime::now();
                        let mono_elapsed = mono_now.saturating_duration_since(last_wall_check.0);
                        let wall_elapsed = wall_now
                            .duration_since(last_wall_check.1)
                            .unwrap_or(Duration::ZERO);
                        last_wall_check = (mono_now, wall_now);
                        if wall_elapsed > mono_elapsed.saturating_add(Duration::from_secs(5)) {
                            woke_or_rebound = true;
                        }
                        if woke_or_rebound {
                            if let Some(ref mut mt) = _multitouch_handle {
                                mt.rebind_devices();
                                println!(
                                    "[Mesh] Rebound macOS MultitouchSupport devices after wake."
                                );
                            }
                        }
                    }
                    #[cfg(not(all(target_os = "macos", feature = "native")))]
                    #[cfg(not(virtual_only))]
                    let _ = woke_or_rebound;
                    // Drain any timed-out pending/in-flight file transfers on the 1s tick.
                    drain_completed_receivers(
                        &peers,
                        &mut file_transfers,
                        &clip_recv_flag,
                        &clip_generation,
                        &clip_apply_tx,
                    );

                    // Expire stale unanswered pending approval requests and old reject cooldowns.
                    let expired_pending: Vec<String> = pending_peers
                        .iter()
                        .filter(|(_, p)| p.received_at.elapsed() >= PENDING_PEER_TTL)
                        .map(|(id, _)| id.clone())
                        .collect();
                    for expired_id in expired_pending {
                        pending_peers.remove(&expired_id);
                        if !peers.contains_key(&expired_id) {
                            connected_ids.lock().await.remove(&expired_id);
                        }
                        println!("[Security] Pending pairing request from '{expired_id}' timed out");
                    }
                    rejected_cooldowns.retain(|_, ts| ts.elapsed() < REJECT_COOLDOWN);
                    pair_proof_failures
                        .retain(|_, (_, ts)| ts.elapsed() < Duration::from_secs(60));

                    // Optional screen-lock synchronization: when local desktop locks, notify peers.
                    let now_locked = opts.enable_kvm && rimless_driver::is_screen_locked();
                    if !engine.paused() && cfg.safety.sync_screen_lock && now_locked && !was_screen_locked {
                        logbuf::push_log(
                            "INFO",
                            "rimless::mesh",
                            "Local screen locked; broadcasting ScreenLock to connected peers",
                        );
                        for peer in peers.values() {
                            let _ = peer
                                .tcp_tx
                                .try_send(ControlFrame::ScreenLock { locked: true });
                        }
                    }
                    was_screen_locked = now_locked;

                    let stale_ids: Vec<String> = peers
                        .iter()
                        .filter(|(_, p)| {
                            // Give newly paired (previously untrusted) peers a grace period
                            // exceeding `PENDING_PEER_TTL` (120s) while waiting for the remote
                            // user to click Approve; already-trusted reconnects enforce the 8s
                            // stale-link timeout immediately.
                            if p.first_time_pairing
                                && !p.received_any_frame
                                && p.admitted_at.elapsed() < Duration::from_secs(130)
                            {
                                return false;
                            }
                            should_evict_stale_peer(p.last_rx_ms, now, PEER_IDLE_TIMEOUT_MS)
                        })
                        .map(|(id, _)| id.clone())
                        .collect();
                    let mut evicted_last = false;
                    for stale_id in stale_ids {
                        drain_completed_receivers(
                            &peers,
                            &mut file_transfers,
                            &clip_recv_flag,
                            &clip_generation,
                            &clip_apply_tx,
                        );
                        cancel_peer_transfers(
                            &peers,
                            &mut file_transfers,
                            Some(&stale_id),
                            "disconnected",
                        );
                        if let Some(mut old) = peers.remove(&stale_id) {
                            clip_generation.fetch_add(1, Ordering::AcqRel);
                            old.abort_tasks();
                            connected_ids.lock().await.remove(&stale_id);
                            if old.awaiting_remote_approval {
                                cfg.revoke_peer(&stale_id);
                                if let Some(ref ctx) = dial_ctx {
                                    ctx.discovery.sync_trusted_from_config(&cfg);
                                }
                                let _ = cfg.save(&opts.config_path);
                            }
                            println!(
                                "[Mesh] Peer timed out (stale link after sleep/network change): {stale_id}"
                            );
                            let sender_os = engine.active_receiving_os();
                            let actions = engine.remove_peer(&stale_id, now);
                            execute_hub_actions_with_sender(
                                actions,
                                &peers,
                                &safety,
                                &hb_notify,
                                &opts,
                                &mut injector,
                                sender_os,
                            )
                            .await;
                            if opts.exit_on_last_disconnect && peers.is_empty() {
                                evicted_last = true;
                                break;
                            }
                        }
                    }
                    if evicted_last {
                        break HubOutcome::LastPeerDisconnected;
                    }
                }
            }
            maybe_clip = clip_broadcast_rx.recv(), if opts.enable_clipboard => {
                if let Some((epoch, frame)) = maybe_clip {
                    if epoch == clip_generation.load(Ordering::Acquire) && clip_send_flag.load(Ordering::Acquire) {
                        for peer in peers.values() {
                            let _ = peer.tcp_tx.try_send(frame.clone());
                        }
                    }
                }
            }
            maybe_clip_files = clip_files_rx.recv(), if opts.enable_clipboard => {
                if let Some((epoch, files)) = maybe_clip_files {
                    if epoch == clip_generation.load(Ordering::Acquire) && files_enabled.load(Ordering::Acquire) {
                        for file_path in files {
                            let max_bytes = clip_max_bytes_limit.load(Ordering::Acquire) as u64;
                            for (peer_id, peer) in &peers {
                                if !cfg.trusted_peers.get(peer_id).is_some_and(|p| p.allow_auto_files) { continue; }
                                file_transfers.start_send(
                                    peer_id,
                                    peer.conn_gen,
                                    file_path.clone(),
                                    max_bytes,
                                    peer.file_tx.clone(),
                                    transfer_status_tx.clone(),
                                );
                            }
                        }
                    }
                }
            }
            maybe_xfer_summary = transfer_status_rx.recv() => {
                if let Some(summary) = maybe_xfer_summary {
                    file_transfers.send_update(summary);
                }
            }
            maybe_fg = fg_broadcast_rx.recv(), if opts.enable_kvm => {
                if let Some((app_changed, is_fs)) = maybe_fg {
                    engine.set_fullscreen_active(is_fs);
                    if let Some(maybe_app_id) = app_changed {
                        last_foreground_app = maybe_app_id.clone();
                        *local_fg_app_shared
                            .lock()
                            .unwrap_or_else(|e| e.into_inner()) = maybe_app_id.clone();
                        if !engine.paused() {
                            if let Some(app_id) = maybe_app_id {
                                for peer in peers.values() {
                                    let _ = peer.tcp_tx.try_send(
                                        ControlFrame::ForegroundAppChanged {
                                            app_id: app_id.clone(),
                                        },
                                    );
                                }
                            }
                        }
                    }
                }
            }
            maybe_local_displays = local_displays_rx.recv() => {
                if let Some(new_displays) = maybe_local_displays {
                    println!(
                        "[Mesh] Local display layout changed ({} display(s)); updating topology & notifying peers",
                        new_displays.len()
                    );
                    local_info.displays = new_displays.clone();
                    if let Some(ref ctx) = dial_ctx {
                        if let Ok(mut guard) = ctx.local_info.write() {
                            guard.displays = new_displays.clone();
                        }
                    }
                    #[cfg(not(virtual_only))]
                    if let Some(ref mut inj) = injector {
                        inj.set_display_bounds(
                            local_info.displays.iter().map(|d| d.logical_rect).collect(),
                        );
                    }
                    let local_ov = cfg.local_display_origin_overrides();
                    let peer_ov: HashMap<String, HashMap<(String, String), rimless_topology::CanvasPointMm>> =
                        peers
                            .keys()
                            .map(|pid| (pid.clone(), cfg.display_origin_overrides(pid)))
                            .collect();
                    engine.update_local_displays(new_displays.clone(), &local_ov, &peer_ov);
                    let frame = ControlFrame::DisplaysChanged {
                        displays: new_displays,
                    };
                    for peer in peers.values() {
                        let _ = peer.tcp_tx.try_send(frame.clone());
                    }
                }
            }
            maybe_mt = mt_async_rx.recv(), if opts.enable_kvm => {
                if let Some(gesture) = maybe_mt {
                    let actions = engine.on_multitouch_gesture(gesture);
                    if gesture == TrackpadGesture::NotificationCenter && !actions.is_empty() {
                        rimless_driver::dismiss_local_notification_center_if_opened();
                    }
                    execute_hub_actions(
                        actions,
                        &peers,
                        &safety,
                        &hb_notify,
                        &opts,
                        &mut injector,
                    )
                    .await;
                }
            }
            Some(captured) = cap_async_rx.recv(), if opts.enable_kvm => {
                // Drop stale pointer motion captured before the most recent Enter/Leave
                // transition (e.g. still sitting in the sync->async bridge) while preserving
                // discrete key/button release events.
                if matches!(captured.event, InputEvent::MouseMoveRel { .. })
                    && captured.capture_epoch < safety.capture_epoch()
                {
                    continue;
                }
                let now = monotonic_now_ms();
                if safety.take_emergency_triggered() && engine.is_sending() {
                    println!("Emergency escape triggered; restored local cursor.");
                    let sender_os = engine.active_receiving_os();
                    let actions = engine.on_emergency_or_disconnect(now);
                    execute_hub_actions_with_sender(
                        actions,
                        &peers,
                        &safety,
                        &hb_notify,
                        &opts,
                        &mut injector,
                        sender_os,
                    )
                    .await;
                    continue;
                }
                let sender_os = engine.active_receiving_os();
                let actions = engine.on_local_captured(captured, now);
                let mut trigger_context_pull = false;
                let mut remaining_actions = Vec::with_capacity(actions.len());
                for action in actions {
                    if matches!(action, KvmAction::PullRemoteContext) {
                        trigger_context_pull = true;
                    } else {
                        remaining_actions.push(action);
                    }
                }
                if trigger_context_pull {
                    let resolved_id = engine
                        .active_target_host_id()
                        .map(str::to_owned)
                        .or_else(|| {
                            peers
                                .iter()
                                .find(|(_, p)| {
                                    p.capabilities
                                        .contains(ProtocolCapabilities::CONTEXT_PULL)
                                })
                                .map(|(id, _)| id.clone())
                        })
                        .or_else(|| peers.keys().next().cloned())
                        .unwrap_or_default();
                    if let Some(target_peer) = peers.get(&resolved_id) {
                        if target_peer
                            .capabilities
                            .contains(ProtocolCapabilities::CONTEXT_PULL)
                        {
                            let peer_name = cfg
                                .effective_peer_name(
                                    &resolved_id,
                                    &target_peer.remote_info.host_name,
                                )
                                .to_owned();
                            let peer_os = target_peer.remote_info.os;
                            let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
                            let request_id = context_pulls.start(
                                resolved_id.clone(),
                                peer_name.clone(),
                                peer_os,
                                true,
                                None,
                                reply_tx,
                            );
                            if !target_peer.output.send_control(
                                ControlFrame::ContextPullRequest {
                                    request_id,
                                    scope: rimless_proto::ContextScope::ActiveWindow,
                                    max_width: None,
                                },
                            ) {
                                context_pulls.fail_peer(&resolved_id, "control channel full");
                            }
                            tokio::spawn(async move {
                                match reply_rx.await {
                                    Ok(IpcResponse::Ok { message, .. }) => {
                                        if let Some(msg) = message {
                                            println!("Context pull hotkey ({peer_name}): {msg}");
                                        }
                                    }
                                    Ok(IpcResponse::Error { message }) => {
                                        eprintln!(
                                            "Context pull hotkey ({peer_name}) failed: {message}"
                                        );
                                    }
                                    Err(_) => {}
                                }
                            });
                        } else {
                            eprintln!(
                                "Context pull hotkey skipped: peer '{resolved_id}' does not support CONTEXT_PULL"
                            );
                        }
                    } else {
                        eprintln!("Context pull hotkey skipped: no connected peer");
                    }
                }
                execute_hub_actions_with_sender(
                    remaining_actions,
                    &peers,
                    &safety,
                    &hb_notify,
                    &opts,
                    &mut injector,
                    sender_os,
                )
                .await;
            }
            maybe_in = inbound_rx.recv() => {
                let Some(msg) = maybe_in else {
                    continue;
                };
                let now = monotonic_now_ms();
                match msg {
                    PeerInbound::TcpFrame { host_id, conn_gen, frame } => {
                        let Some(peer) = peers.get_mut(&host_id).filter(|p| p.conn_gen == conn_gen)
                        else {
                            continue;
                        };
                        peer.last_rx_ms = now;
                        peer.received_any_frame = true;
                        peer.awaiting_remote_approval = false;
                        // Only clear `remote_paused_peers` on a fresh unpaused session, or when
                        // the peer explicitly resumes / sends active control input — never on
                        // passive keepalive Heartbeat/DisplaysChanged frames while globally paused.
                        if !peer.remote_paused
                            && !matches!(
                                frame,
                                ControlFrame::PeerPaused { paused: true }
                                    | ControlFrame::PeerRevoked
                            )
                        {
                            remote_paused_peers.lock().unwrap().remove(&host_id);
                        } else if peer.remote_paused
                            && matches!(
                                frame,
                                ControlFrame::Enter { .. } | ControlFrame::InputBatch(_)
                            )
                        {
                            peer.remote_paused = false;
                            remote_paused_peers.lock().unwrap().remove(&host_id);
                            let _ = engine.set_peer_remote_paused(&host_id, false, now);
                        }
                        match frame {
                        ControlFrame::PairingApproved => {
                            peer.awaiting_remote_approval = false;
                        }
                        ControlFrame::PeerPaused { paused } => {
                            peer.remote_paused = paused;
                            let remote_addr = peer.remote_addr.clone();
                            let actions = engine.set_peer_remote_paused(&host_id, paused, now);
                            if !actions.is_empty() {
                                execute_hub_actions(
                                    actions,
                                    &peers,
                                    &safety,
                                    &hb_notify,
                                    &opts,
                                    &mut injector,
                                )
                                .await;
                            }
                            if paused {
                                remote_paused_peers.lock().unwrap().insert(host_id.clone());
                            } else {
                                remote_paused_peers.lock().unwrap().remove(&host_id);
                                if let Some(ref ctx) = dial_ctx {
                                    let mut mm = ctx.pair_code_mismatch.lock().await;
                                    mm.remove(&host_id);
                                    if let Some(ref addr) = remote_addr {
                                        mm.remove(addr);
                                    }
                                }
                            }
                        }
                        ControlFrame::PeerRevoked => {
                            let remote_addr = peer.remote_addr.clone();
                            remote_paused_peers.lock().unwrap().remove(&host_id);
                            if let Some(ref ctx) = dial_ctx {
                                let mut mm = ctx.pair_code_mismatch.lock().await;
                                mm.insert(host_id.clone());
                                if let Some(ref addr) = remote_addr {
                                    mm.insert(addr.clone());
                                }
                            }
                            // Authenticated peer revoked trust on its side: clear our matching
                            // trust entry cleanly so both sides return to Nearby without stale
                            // half-trusted rows.
                            if cfg.revoke_peer(&host_id) {
                                if let Some(ref ctx) = dial_ctx {
                                    ctx.discovery.sync_trusted_from_config(&cfg);
                                    if let Ok(mut guard) = ctx.direct_addrs.write() {
                                        *guard = rebuild_live_direct_addrs(&cfg, &ctx.cli_direct_addrs);
                                    }
                                }
                                clip_generation.fetch_add(1, Ordering::AcqRel);
                                files_enabled.store(
                                    opts.enable_clipboard && !engine.paused() && enabled_for_files(&cfg),
                                    Ordering::Release,
                                );
                                let _ = cfg.save(&opts.config_path);
                            }
                            drain_completed_receivers(
                                &peers,
                                &mut file_transfers,
                                &clip_recv_flag,
                                &clip_generation,
                                &clip_apply_tx,
                            );
                            cancel_peer_transfers(
                                &peers,
                                &mut file_transfers,
                                Some(&host_id),
                                "revoked",
                            );
                            context_pulls.fail_peer(&host_id, "revoked");
                            if let Some(mut old) = peers.remove(&host_id) {
                                clip_generation.fetch_add(1, Ordering::AcqRel);
                                old.abort_tasks();
                                connected_ids.lock().await.remove(&host_id);
                                let sender_os = engine.active_receiving_os();
                                let actions = engine.remove_peer(&host_id, now);
                                execute_hub_actions_with_sender(
                                    actions,
                                    &peers,
                                    &safety,
                                    &hb_notify,
                                    &opts,
                                    &mut injector,
                                    sender_os,
                                )
                                .await;
                            }
                            logbuf::push_log_with_meta(
                                "INFO",
                                "rimless::mesh",
                                Some("network"),
                                Some(&host_id),
                                format!("Peer '{host_id}' revoked trust; cleared local trust entry"),
                            );
                        }
                        ControlFrame::FileTransferStart { transfer_id, .. } if engine.paused() => {
                            peer.output.send_control(ControlFrame::FileTransferReject { transfer_id, reason: "paused".into() });
                        }
                        ControlFrame::FileTransferChunk { .. } | ControlFrame::FileTransferComplete { .. }
                        | ControlFrame::ScreenLock { .. } | ControlFrame::LockKeyState { .. }
                        | ControlFrame::ReleaseAllKeys if engine.paused() => {}
                        ControlFrame::HostNameChanged { host_name } => {
                            let trimmed = host_name.trim();
                            if !trimmed.is_empty() {
                                peer.remote_info.host_name = trimmed.to_owned();
                                let peer_os = peer.remote_info.os;
                                let display_name = cfg
                                    .trusted_peers
                                    .get(&host_id)
                                    .and_then(|t| t.display_name.clone())
                                    .filter(|s| !s.trim().is_empty())
                                    .unwrap_or_else(|| trimmed.to_owned());
                                peer_meta_shared
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .insert(host_id.clone(), (display_name, peer_os));
                                if let Some(trusted) = cfg.trusted_peers.get_mut(&host_id) {
                                    trusted.host_name = trimmed.to_owned();
                                    let _ = cfg.save(&opts.config_path);
                                }
                            }
                        }
                        ControlFrame::PairingCodeRequired => {
                            if let Some(ref ctx) = dial_ctx {
                                if let Some(addr) = peer.remote_addr.clone() {
                                    ctx.feedback.request_code_for(&addr);
                                }
                            }
                        }
                        ControlFrame::Ping(ts) => {
                            if engine.active_target_host_id() == Some(host_id.as_str()) {
                                safety.refresh_health();
                            }
                            if let Some(p) = peers.get(&host_id) {
                                let _ = p.tcp_tx.try_send(ControlFrame::Pong(ts));
                            }
                        }
                        ControlFrame::Pong(ts) => {
                            if engine.active_target_host_id() == Some(host_id.as_str()) {
                                safety.refresh_health();
                            }
                            let rtt_us = now_micros().saturating_sub(ts);
                            if let Some(p) = peers.get_mut(&host_id) {
                                p.last_rtt_us = Some(rtt_us);
                            }
                        }
                        frame @ (ControlFrame::ClipboardText(_) | ControlFrame::ClipboardImageChunk { .. } | ControlFrame::ClipboardHtml { .. }) => {
                            if !clip_recv_flag.load(Ordering::Acquire) { continue; }
                            let peer_name = cfg
                                .trusted_peers
                                .get(&host_id)
                                .and_then(|t| t.display_name.clone())
                                .filter(|s| !s.trim().is_empty())
                                .unwrap_or_else(|| peer.remote_info.host_name.clone());
                            peer_meta_shared
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .insert(host_id.clone(), (peer_name, peer.remote_info.os));
                            enqueue_clipboard(&clip_apply_tx, &clipboard_sync, clip_generation.load(Ordering::Acquire), conn_gen, host_id, frame).await;
                        }
                        ControlFrame::LockKeyState {
                            caps_lock,
                            num_lock,
                            scroll_lock,
                        } => {
                            if opts.enable_kvm && cfg.safety.sync_lock_keys {
                                let sync_num_and_scroll =
                                    peer.remote_info.os != rimless_proto::OsKind::MacOS;
                                let target = rimless_driver::LockKeyStates {
                                    caps_lock,
                                    num_lock,
                                    scroll_lock,
                                };
                                drop(tokio::task::spawn_blocking(move || {
                                    rimless_driver::sync_lock_key_state_for_source(
                                        target,
                                        sync_num_and_scroll,
                                    );
                                }));
                            }
                        }
                        ControlFrame::ScreenLock { locked } => {
                            if opts.enable_kvm && locked && cfg.safety.sync_screen_lock {
                                logbuf::push_log(
                                    "INFO",
                                    "rimless::mesh",
                                    format!("Received ScreenLock from '{host_id}'; locking local screen"),
                                );
                                drop(tokio::task::spawn_blocking(rimless_driver::lock_screen));
                            }
                        }
                        ControlFrame::FileTransferStart {
                            transfer_id,
                            file_name,
                            total_bytes,
                            sha256,
                        } => {
                            if cfg.accepts_incoming_files_without_prompt(&host_id) {
                                if let Err(err) = file_transfers.on_start(
                                    &host_id,
                                    transfer_id,
                                    &file_name,
                                    total_bytes,
                                    sha256,
                                ) {
                                    tracing::warn!(peer = %host_id, transfer_id, %err, "rejected incoming file transfer");
                                    if let Some(p) = peers.get(&host_id) {
                                        p.output.send_control(ControlFrame::FileTransferReject {
                                            transfer_id,
                                            reason: err,
                                        });
                                    }
                                } else {
                                    if let Some(p) = peers.get(&host_id) {
                                        p.output.send_control(ControlFrame::FileTransferAccept { transfer_id });
                                    }
                                    logbuf::push_log(
                                        "INFO",
                                        "rimless::transfer",
                                        format!("Receiving '{file_name}' ({total_bytes} B) from {host_id}"),
                                    );
                                }
                            } else if let Err(err) = file_transfers.offer_incoming(
                                &host_id,
                                transfer_id,
                                &file_name,
                                total_bytes,
                                sha256,
                            ) {
                                if let Some(p) = peers.get(&host_id) {
                                    p.output.send_control(ControlFrame::FileTransferReject {
                                        transfer_id,
                                        reason: err,
                                    });
                                }
                            } else {
                                logbuf::push_log(
                                    "INFO",
                                    "rimless::transfer",
                                    format!(
                                        "Incoming file '{file_name}' ({total_bytes} B) from {host_id} is waiting for local approval"
                                    ),
                                );
                            }
                        }
                        frame @ (ControlFrame::FileTransferAccept { .. }
                        | ControlFrame::FileTransferReject { .. }
                        | ControlFrame::FileTransferSaved { .. }
                        | ControlFrame::FileTransferAbort { .. }) => {
                            handle_transfer_signal(&mut file_transfers, &host_id, conn_gen, frame);
                        }
                        ControlFrame::FileTransferChunk {
                            transfer_id,
                            offset,
                            data,
                        } => {
                            if let Err(err) =
                                file_transfers.on_chunk_with_permit(&host_id, transfer_id, offset, data, None)
                            {
                                let _ = file_transfers.on_abort(&host_id, transfer_id, &err);
                                if let Some(p) = peers.get(&host_id) {
                                    p.output.send_control(ControlFrame::FileTransferReject {
                                        transfer_id,
                                        reason: err,
                                    });
                                }
                            }
                        }
                        ControlFrame::FileTransferComplete { transfer_id } => {
                            if let Err(reason) = file_transfers.on_complete(&host_id, transfer_id) {
                                let _ = file_transfers.on_abort(&host_id, transfer_id, &reason);
                                peer.output.send_control(ControlFrame::FileTransferReject {
                                    transfer_id,
                                    reason,
                                });
                            }
                        }
                        ControlFrame::TopologySync { origins } => {
                            let updated = engine.apply_synced_topology(&origins);
                            if !updated.is_empty() {
                                for (hid, did, pt) in &updated {
                                    if hid == &local_info.host_id {
                                        cfg.local_display_origins_mm.insert(did.clone(), *pt);
                                    } else if let Some(peer_cfg) = cfg.trusted_peers.get_mut(hid) {
                                        peer_cfg.display_origins_mm.insert(did.clone(), *pt);
                                    }
                                }
                                let _ = cfg.save(&opts.config_path);
                                println!(
                                    "[Mesh] Synced display arrangement from '{host_id}' ({} display(s))",
                                    updated.len()
                                );
                            }
                        }
                        ControlFrame::DisplaysChanged { displays } => {
                            if let Some(p) = peers.get_mut(&host_id) {
                                p.remote_info.displays = displays.clone();
                            }
                            cfg.remember_peer_displays(&host_id, &displays);
                            let _ = cfg.save(&opts.config_path);
                            let ov = cfg.display_origin_overrides(&host_id);
                            let count = displays.len();
                            engine.update_peer_displays(&host_id, displays, &ov);
                            println!(
                                "[Mesh] Updated display geometry for '{host_id}' ({count} display(s))"
                            );
                        }
                        ControlFrame::ContextPullRequest {
                            request_id,
                            scope,
                            max_width,
                        } => {
                            let deny = |reason: &str| {
                                peer.output.send_control(ControlFrame::ContextPullDenied {
                                    request_id,
                                    reason: reason.to_owned(),
                                });
                            };
                            if !cfg.allows_context_pull_from(&host_id) {
                                deny("unauthorized");
                            } else if engine.paused() {
                                deny("paused");
                            } else if rimless_driver::is_screen_locked() {
                                deny("screen_locked");
                            } else if rimless_driver::is_secure_input_enabled() {
                                deny("secure_input");
                            } else if crate::context_pull::is_ignored_foreground_app(
                                engine.active_foreground_app(),
                                &cfg.clipboard_history.ignored_apps,
                            ) {
                                deny("ignored_app");
                            } else if !matches!(scope, rimless_proto::ContextScope::MetadataOnly)
                                && !rimless_driver::is_screen_capture_trusted()
                            {
                                deny("permission_missing");
                            } else {
                                let control_tx = peer.output.control_sender();
                                let ignored_apps = cfg.clipboard_history.ignored_apps.clone();
                                let requester_id = host_id.clone();
                                let suppress_echo = Arc::clone(&suppress_history_hash);
                                tokio::spawn(async move {
                                    let scope_retry = scope.clone();
                                    let captured = tokio::task::spawn_blocking(move || {
                                        let ctx = rimless_driver::capture_context(&scope, max_width)?;
                                        // Default grabs keep native Retina/4K resolution; only fall back
                                        // to 2560px if an unusually noisy full-res PNG exceeds 16 MiB.
                                        if max_width.is_none()
                                            && ctx.png_bytes.as_ref().is_some_and(|p| {
                                                p.len() > crate::context_pull::MAX_CONTEXT_PULL_BYTES
                                            })
                                        {
                                            return rimless_driver::capture_context(
                                                &scope_retry,
                                                Some(2560),
                                            );
                                        }
                                        Ok(ctx)
                                    })
                                    .await;
                                    let ctx = match captured {
                                        Ok(Ok(ctx)) => ctx,
                                        Ok(Err(rimless_driver::DriverError::PermissionDenied)) => {
                                            let _ = control_tx
                                                .send(ControlFrame::ContextPullDenied {
                                                    request_id,
                                                    reason: "permission_missing".into(),
                                                })
                                                .await;
                                            return;
                                        }
                                        Ok(Err(err)) => {
                                            tracing::warn!(peer = %requester_id, %err, "remote context pull capture failed");
                                            let _ = control_tx
                                                .send(ControlFrame::ContextPullDenied {
                                                    request_id,
                                                    reason: "capture_failed".into(),
                                                })
                                                .await;
                                            return;
                                        }
                                        Err(_) => {
                                            let _ = control_tx
                                                .send(ControlFrame::ContextPullDenied {
                                                    request_id,
                                                    reason: "capture_failed".into(),
                                                })
                                                .await;
                                            return;
                                        }
                                    };
                                    if crate::context_pull::is_ignored_foreground_app(
                                        ctx.app_id.as_deref(),
                                        &ignored_apps,
                                    ) {
                                        let _ = control_tx
                                            .send(ControlFrame::ContextPullDenied {
                                                request_id,
                                                reason: "ignored_app".into(),
                                            })
                                            .await;
                                        return;
                                    }
                                    if let Some(png) = ctx.png_bytes {
                                        if png.len() > crate::context_pull::MAX_CONTEXT_PULL_BYTES {
                                            let _ = control_tx
                                                .send(ControlFrame::ContextPullDenied {
                                                    request_id,
                                                    reason: "payload_too_large".into(),
                                                })
                                                .await;
                                            return;
                                        }
                                        let sha256 = crate::context_pull::sha256_bytes(&png);
                                        // Suppress third-party clipboard sync (e.g. WeType) from
                                        // bouncing our own grabbed window back onto this host.
                                        suppress_echo
                                            .lock()
                                            .unwrap_or_else(|e| e.into_inner())
                                            .mark_suppressed(
                                                ClipboardHistoryStore::digest_image_png(&png),
                                            );
                                        let chunk_sz = crate::context_pull::CONTEXT_PULL_CHUNK_BYTES;
                                        let total_chunks = png.len().div_ceil(chunk_sz) as u32;
                                        if control_tx
                                            .send(ControlFrame::ContextPullMeta {
                                                request_id,
                                                app_id: ctx.app_id,
                                                window_title: ctx.window_title,
                                                display_id: ctx.display_id,
                                                logical_rect: ctx.logical_rect,
                                                dpi_scale: ctx.dpi_scale,
                                                mime: "image/png".into(),
                                                total_bytes: png.len() as u64,
                                                total_chunks,
                                                sha256,
                                            })
                                            .await
                                            .is_err()
                                        {
                                            return;
                                        }
                                        for (idx, chunk) in png.chunks(chunk_sz).enumerate() {
                                            if control_tx
                                                .send(ControlFrame::ContextPullChunk {
                                                    request_id,
                                                    chunk_index: idx as u32,
                                                    data: chunk.to_vec(),
                                                })
                                                .await
                                                .is_err()
                                            {
                                                return;
                                            }
                                        }
                                    } else {
                                        let _ = control_tx
                                            .send(ControlFrame::ContextPullMeta {
                                                request_id,
                                                app_id: ctx.app_id,
                                                window_title: ctx.window_title,
                                                display_id: ctx.display_id,
                                                logical_rect: ctx.logical_rect,
                                                dpi_scale: ctx.dpi_scale,
                                                mime: String::new(),
                                                total_bytes: 0,
                                                total_chunks: 0,
                                                sha256: [0u8; 32],
                                            })
                                            .await;
                                    }
                                });
                            }
                        }
                        ControlFrame::ContextPullDenied { request_id, reason } => {
                            context_pulls.on_denied(&host_id, request_id, reason);
                        }
                        ControlFrame::ContextPullMeta {
                            request_id,
                            app_id,
                            window_title,
                            display_id,
                            logical_rect,
                            dpi_scale,
                            mime,
                            total_bytes,
                            total_chunks,
                            sha256,
                        } => {
                            if let Some(done) = context_pulls.on_meta(
                                &host_id,
                                request_id,
                                crate::context_pull::PendingContextMeta {
                                    app_id,
                                    window_title,
                                    display_id,
                                    logical_rect,
                                    dpi_scale,
                                    mime,
                                    total_bytes,
                                    total_chunks,
                                    sha256,
                                },
                            ) {
                                spawn_finalize_context_pull(
                                    done,
                                    grabs_dir.clone(),
                                    clipboard.clone(),
                                    Arc::clone(&clipboard_sync),
                                    Arc::clone(&clipboard_history),
                                    Arc::clone(&history_enabled_flag),
                                    Arc::clone(&suppress_history_hash),
                                );
                            }
                        }
                        ControlFrame::ContextPullChunk {
                            request_id,
                            chunk_index,
                            data,
                        } => {
                            if let Some(done) =
                                context_pulls.on_chunk(&host_id, request_id, chunk_index, data)
                            {
                                spawn_finalize_context_pull(
                                    done,
                                    grabs_dir.clone(),
                                    clipboard.clone(),
                                    Arc::clone(&clipboard_sync),
                                    Arc::clone(&clipboard_history),
                                    Arc::clone(&history_enabled_flag),
                                    Arc::clone(&suppress_history_hash),
                                );
                            }
                        }
                        kvm_frame => {
                            if let ControlFrame::ForegroundAppChanged { ref app_id } = kvm_frame {
                                let trimmed = app_id.trim();
                                if !trimmed.is_empty() {
                                    peer_fg_app_shared
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner())
                                        .insert(host_id.clone(), trimmed.to_owned());
                                }
                            }
                            let sender_os = engine.active_receiving_os();
                            let actions = engine.on_remote_control(&host_id, kvm_frame, now);
                            let sender_os = sender_os.or_else(|| engine.active_receiving_os());
                            execute_hub_actions_with_sender(
                                actions,
                                &peers,
                                &safety,
                                &hb_notify,
                                &opts,
                                &mut injector,
                                sender_os,
                            )
                            .await;
                        }
                        }
                    }
                    PeerInbound::FileChunk {
                        host_id,
                        conn_gen,
                        transfer_id,
                        offset,
                        data,
                        permit,
                    } => {
                        let Some(peer) = peers.get_mut(&host_id).filter(|p| p.conn_gen == conn_gen)
                        else {
                            continue;
                        };
                        peer.last_rx_ms = now;
                        peer.received_any_frame = true;
                        if engine.paused() {
                            continue;
                        }
                        if let Err(err) = file_transfers.on_chunk_with_permit(
                            &host_id,
                            transfer_id,
                            offset,
                            data,
                            Some(permit),
                        ) {
                            let _ = file_transfers.on_abort(&host_id, transfer_id, &err);
                            if let Some(p) = peers.get(&host_id) {
                                p.output.send_control(ControlFrame::FileTransferReject {
                                    transfer_id,
                                    reason: err,
                                });
                            }
                        }
                    }
                    PeerInbound::InputBatch { host_id, conn_gen, dgram } => {
                        let Some(peer) = peers.get_mut(&host_id).filter(|p| p.conn_gen == conn_gen)
                        else {
                            continue;
                        };
                        peer.last_rx_ms = now;
                        peer.received_any_frame = true;
                        if !opts.enable_kvm || engine.paused() {
                            continue;
                        }
                        // Wake a display that went to sleep while already in `Receiving` state
                        // (throttled to once every 5s so there is zero per-event IOKit overhead).
                        if now.saturating_sub(last_display_wake_ms) > 5_000 {
                            last_display_wake_ms = now;
                            rimless_driver::wake_display();
                        }
                        for ev in dgram.events {
                            let actions = engine.on_remote_input(&host_id, ev);
                            // Only the movement accepted for injection can drive a return.
                            let move_delta = actions.iter().find_map(|action| match action {
                                KvmAction::InjectLocalInput(InputEvent::MouseMoveRel { dx, dy }) => Some((*dx, *dy)),
                                _ => None,
                            });
                            let sender_os = engine.active_receiving_os();
                            execute_hub_actions_with_sender(
                                actions,
                                &peers,
                                &safety,
                                &hb_notify,
                                &opts,
                                &mut injector,
                                sender_os,
                            )
                            .await;

                            if let (Some((dx, dy)), Some(inj)) = (move_delta, injector.as_ref()) {
                                let return_sender_os = engine.active_receiving_os();
                                let return_actions =
                                    engine.check_receiving_return_edge(dx, dy, inj.cursor(), now);
                                execute_hub_actions_with_sender(
                                    return_actions,
                                    &peers,
                                    &safety,
                                    &hb_notify,
                                    &opts,
                                    &mut injector,
                                    return_sender_os,
                                )
                                .await;
                            }
                        }
                    }
                    PeerInbound::Disconnected { host_id, conn_gen, reason } => {
                        if peers.get(&host_id).is_none_or(|p| p.conn_gen != conn_gen) {
                            continue;
                        }
                        drain_completed_receivers(
                            &peers,
                            &mut file_transfers,
                            &clip_recv_flag,
                            &clip_generation,
                            &clip_apply_tx,
                        );
                        cancel_peer_transfers(
                            &peers,
                            &mut file_transfers,
                            Some(&host_id),
                            "disconnected",
                        );
                        context_pulls.fail_peer(&host_id, "disconnected");
                        if let Some(mut old) = peers.remove(&host_id) {
                            clip_generation.fetch_add(1, Ordering::AcqRel);
                            old.abort_tasks();
                            connected_ids.lock().await.remove(&host_id);
                            println!("[Mesh] Peer left: {host_id} ({reason})");
                            // If the remote side closed or rejected our first-time pairing request
                            // before ever approving it, do not retain a half-paired trust entry.
                            if old.awaiting_remote_approval {
                                cfg.revoke_peer(&host_id);
                                if let Some(ref ctx) = dial_ctx {
                                    ctx.discovery.sync_trusted_from_config(&cfg);
                                }
                            } else {
                                persist_graph_origins(&mut cfg, &engine);
                            }
                            let _ = cfg.save(&opts.config_path);
                            let sender_os = engine.active_receiving_os();
                            let actions = engine.remove_peer(&host_id, now);
                            execute_hub_actions_with_sender(
                                actions,
                                &peers,
                                &safety,
                                &hb_notify,
                                &opts,
                                &mut injector,
                                sender_os,
                            )
                            .await;
                            if opts.exit_on_last_disconnect && peers.is_empty() {
                                break HubOutcome::LastPeerDisconnected;
                            }
                        }
                    }
                }
            }
        }
    };

    drain_completed_receivers(
        &peers,
        &mut file_transfers,
        &clip_recv_flag,
        &clip_generation,
        &clip_apply_tx,
    );
    cancel_peer_transfers(&peers, &mut file_transfers, None, "shutdown");
    // Guaranteed clean teardown within <150ms.
    let sender_os = engine.active_receiving_os();
    let cleanup = engine.on_emergency_or_disconnect(monotonic_now_ms());
    execute_hub_actions_with_sender(
        cleanup,
        &peers,
        &safety,
        &hb_notify,
        &opts,
        &mut injector,
        sender_os,
    )
    .await;
    safety.swallowing.store(false, Ordering::SeqCst);
    if opts.enable_kvm {
        restore_local_cursor();
    }
    drop(_capture_handle);
    #[cfg(all(target_os = "macos", feature = "native"))]
    drop(_multitouch_handle);

    if let Some(t) = clip_task {
        t.abort();
    }
    if let Some(t) = clip_apply_task {
        t.abort();
    }
    if let Some(t) = fg_task {
        t.abort();
    }
    display_task.abort();
    #[cfg(all(target_os = "macos", feature = "awdl"))]
    for w in awdl_workers.drain(..) {
        w.abort();
    }
    for (_, mut p) in peers.drain() {
        p.abort_tasks();
    }
    if let Some(ref ctx) = dial_ctx {
        ctx.discovery.clear_mdns_advertiser();
    }

    outcome
}

#[allow(clippy::too_many_arguments)]
async fn admit_peer(
    session: AdmitSessionParts,
    initiated_locally: bool,
    local_info: &PeerInfo,
    opts: &HubOptions,
    cfg: &mut DaemonConfig,
    engine: &mut KvmEngine,
    peers: &mut HashMap<String, ActivePeer>,
    file_transfers: &mut FileTransferManager,
    connected_ids: &Arc<Mutex<HashSet<String>>>,
    dial_ctx: Option<&ManualDialContext>,
    safety: &CaptureSafety,
    injector: &mut Option<InputInjector>,
    generation: &AtomicU64,
    clip_recv_flag: &AtomicBool,
    clip_apply_tx: &mpsc::Sender<(u64, ClipboardApplyJob)>,
    next_conn_gen: &mut u64,
    swallowing: &Arc<AtomicBool>,
    hb_notify: &Arc<Notify>,
    inbound_tx: &mpsc::Sender<PeerInbound>,
    last_foreground_app: Option<&str>,
) -> Result<(), String> {
    let remote_id = session.remote_info.host_id.clone();
    if let Some(existing) = peers.get(&remote_id) {
        if !should_replace_existing_peer(
            &local_info.host_id,
            &remote_id,
            existing.initiated_locally,
            initiated_locally,
        ) {
            tracing::debug!(
                peer = %remote_id,
                sas = %session.noise.sas_code(),
                "dropping duplicate simultaneous-open session in favor of canonical connection"
            );
            if let TcpReaderSource::Buffered { task, .. } = session.tcp_reader {
                task.abort();
            }
            return Ok(());
        }
        generation.fetch_add(1, Ordering::AcqRel);
        drain_completed_receivers(
            peers,
            file_transfers,
            clip_recv_flag,
            generation,
            clip_apply_tx,
        );
        cancel_peer_transfers(peers, file_transfers, Some(&remote_id), "reconnected");
        if let Some(mut old) = peers.remove(&remote_id) {
            old.abort_tasks();
        }
        let sender_os = engine.active_receiving_os();
        let cleanup = engine.remove_peer(&remote_id, monotonic_now_ms());
        execute_hub_actions_with_sender(
            cleanup, peers, safety, hb_notify, opts, injector, sender_os,
        )
        .await;
    }

    // Resolve side/align/direction from trusted_peers config or pick an unoccupied side
    // so newly discovered 3rd/4th devices don't overlap on the 2D millimeter canvas.
    let first_time_pairing = !cfg.is_peer_trusted(&remote_id, session.noise.remote_static_key());
    let saved = cfg.trusted_peers.get(&remote_id).cloned();
    let preferred_side = if initiated_locally {
        opts.default_side
    } else {
        opts.default_side.opposite()
    };
    let side = saved.as_ref().and_then(|p| p.side).unwrap_or_else(|| {
        let used: HashSet<Edge> = cfg
            .trusted_peers
            .iter()
            .filter(|(id, _)| *id != &remote_id && peers.contains_key(*id))
            .filter_map(|(_, p)| p.side)
            .collect();
        [
            preferred_side,
            Edge::Right,
            Edge::Left,
            Edge::Bottom,
            Edge::Top,
        ]
        .into_iter()
        .find(|e| !used.contains(e))
        .unwrap_or(preferred_side)
    });
    let align = saved
        .as_ref()
        .map(|p| p.align)
        .unwrap_or(opts.default_align);
    let peer_dir = opts
        .direction_override
        .or_else(|| saved.as_ref().map(|p| p.direction))
        .unwrap_or(PeerDirection::Bidirectional);
    cfg.remember_peer(
        &remote_id,
        &session.remote_info.host_name,
        session.noise.remote_static_key(),
        side,
        align,
    );
    cfg.remember_peer_displays(&remote_id, &session.remote_info.displays);
    if let Some(peer) = cfg.trusted_peers.get_mut(&remote_id) {
        peer.last_os = Some(session.remote_info.os);
    }
    let overrides = cfg.display_origin_overrides(&remote_id);
    if initiated_locally
        && session.transport == TransportKind::Ip
        && !session.peer_tcp_addr.ip().is_loopback()
    {
        cfg.remember_peer_addr(&remote_id, session.peer_tcp_addr.to_string());
        if let Some(ctx) = dial_ctx {
            if let Ok(mut guard) = ctx.direct_addrs.write() {
                *guard = rebuild_live_direct_addrs(cfg, &ctx.cli_direct_addrs);
            }
        }
    }

    let iface_label = session
        .interface_name
        .as_deref()
        .map(|i| format!(" ({i})"))
        .unwrap_or_default();
    let input_mode = session.input_transport_label();
    println!(
        "[Mesh] Peer joined: '{}' [{}] ({:?}) via {}{} | input={} | SAS={} | displays={}",
        session.remote_info.host_name,
        remote_id,
        session.remote_info.os,
        session.transport,
        iface_label,
        input_mode,
        session.noise.sas_code(),
        session.remote_info.displays.len(),
    );

    engine.add_peer(
        remote_id.clone(),
        session.remote_info.os,
        &session.remote_info.displays,
        peer_dir,
        side,
        align,
        &overrides,
    );
    if let Some(ov) = cfg
        .trusted_peers
        .get(&remote_id)
        .and_then(|p| p.input_override.clone())
    {
        engine.set_peer_input_override(&remote_id, Some(ov));
    }
    logbuf::push_log_with_meta(
        "INFO",
        "rimless::mesh",
        Some("network"),
        Some(&remote_id),
        format!(
            "Peer '{}' connected via {}{} (direction={:?})",
            session.remote_info.host_name, session.transport, iface_label, peer_dir
        ),
    );
    persist_graph_origins(cfg, engine);
    let save_res = cfg.save(&opts.config_path).map_err(|e| e.to_string());
    if let Some(ctx) = dial_ctx {
        ctx.discovery.sync_trusted_from_config(cfg);
        let peer_addr = (!session.peer_tcp_addr.ip().is_unspecified())
            .then(|| session.peer_tcp_addr.to_string());
        ctx.feedback
            .clear_for_peer(&remote_id, peer_addr.as_deref());
    }
    connected_ids.lock().await.insert(remote_id.clone());

    let watchdog_ms = match session.transport {
        TransportKind::Ip => crate::config::HEARTBEAT_TIMEOUT_IP_MS,
        #[cfg(all(target_os = "macos", feature = "awdl"))]
        TransportKind::Awdl => crate::config::HEARTBEAT_TIMEOUT_AWDL_MS,
    };

    *next_conn_gen = next_conn_gen.wrapping_add(1);
    let active_peer = spawn_peer_io(
        *next_conn_gen,
        initiated_locally,
        first_time_pairing,
        session,
        peer_dir,
        watchdog_ms,
        Arc::clone(swallowing),
        Arc::clone(hb_notify),
        inbound_tx.clone(),
    );
    if !initiated_locally && first_time_pairing {
        let _ = active_peer.tcp_tx.try_send(ControlFrame::PairingApproved);
    }
    if engine.paused() {
        let _ = active_peer
            .tcp_tx
            .try_send(ControlFrame::PeerPaused { paused: true });
    }
    if !engine.paused() {
        if let Some(app_id) = last_foreground_app {
            let _ = active_peer
                .tcp_tx
                .try_send(ControlFrame::ForegroundAppChanged {
                    app_id: app_id.to_owned(),
                });
        }
    }
    if initiated_locally && first_time_pairing {
        let _ = active_peer.tcp_tx.try_send(ControlFrame::TopologySync {
            origins: engine.exported_display_origins(),
        });
    }
    peers.insert(remote_id, active_peer);
    save_res
}

async fn enqueue_pending_peer(
    cfg: &DaemonConfig,
    parts: PendingSessionParts,
    initiated_locally: bool,
    pending_peers: &mut HashMap<String, PendingPeer>,
    active_peers: &HashMap<String, ActivePeer>,
    connected_ids: &Arc<Mutex<HashSet<String>>>,
) {
    let remote_id = parts.remote_info.host_id.clone();
    let key_changed = cfg.has_changed_key(&remote_id, parts.noise.remote_static_key());
    if !pending_peers.contains_key(&remote_id) && pending_peers.len() >= MAX_PENDING_PEERS {
        if let Some(oldest_id) = pending_peers
            .iter()
            .min_by_key(|(_, p)| p.received_at)
            .map(|(id, _)| id.clone())
        {
            pending_peers.remove(&oldest_id);
            if !active_peers.contains_key(&oldest_id) {
                connected_ids.lock().await.remove(&oldest_id);
            }
        }
    }
    let pending = PendingPeer {
        parts,
        initiated_locally,
        received_at: Instant::now(),
        key_changed,
    };
    let sum = pending.summary();
    let warn_tag = if sum.key_changed {
        " [KEY CHANGED WARNING!]"
    } else {
        ""
    };
    println!(
        "[Security] Pending pairing approval{warn_tag}: '{}' [{}] ({:?}) via {} ({}) | SAS={} | fp={}",
        sum.host_name,
        sum.host_id,
        sum.os,
        sum.transport,
        sum.remote_addr,
        sum.sas_code,
        sum.fingerprint,
    );
    println!(
        "           Approve in the Rimless UI or run: rimless approve {}  (or: rimless reject {})",
        sum.host_id, sum.host_id
    );
    connected_ids.lock().await.insert(remote_id.clone());
    pending_peers.insert(remote_id, pending);
}

fn scroll_profile_is_finite(profile: &rimless_pipeline::ScrollProfile) -> bool {
    profile.multiplier.is_finite()
        && profile.multiplier > 0.0
        && profile.pixels_per_line.is_finite()
        && profile.pixels_per_line > 0.0
}

#[cfg(all(target_os = "macos", feature = "native"))]
fn effective_multitouch_mode(cfg: &DaemonConfig, global_mode: GestureMode) -> GestureMode {
    if global_mode != GestureMode::Off {
        return global_mode;
    }
    cfg.trusted_peers
        .values()
        .filter(|p| !p.disabled)
        .filter_map(|p| p.input_override.as_ref()?.gesture_mode)
        .find(|m| *m != GestureMode::Off)
        .unwrap_or(GestureMode::Off)
}

async fn execute_hub_actions(
    actions: Vec<KvmAction>,
    peers: &HashMap<String, ActivePeer>,
    safety: &CaptureSafety,
    hb_notify: &Notify,
    opts: &HubOptions,
    injector: &mut Option<InputInjector>,
) {
    execute_hub_actions_with_sender(actions, peers, safety, hb_notify, opts, injector, None).await;
}

async fn execute_hub_actions_with_sender(
    actions: Vec<KvmAction>,
    peers: &HashMap<String, ActivePeer>,
    safety: &CaptureSafety,
    hb_notify: &Notify,
    opts: &HubOptions,
    injector: &mut Option<InputInjector>,
    receiving_sender_os: Option<rimless_proto::OsKind>,
) {
    for action in actions {
        // Headless links still exchange control frames for state/reconnect testing.
        // They must never warp, hide, wake, lock or inject on the real desktop.
        if !opts.enable_kvm && !matches!(action, KvmAction::SendControl { .. }) {
            continue;
        }
        match action {
            KvmAction::EnterRemoteSwallowing {
                target_host_id,
                anchor,
                from,
                to,
            } => {
                let watchdog_ms = peers
                    .get(&target_host_id)
                    .map(|p| p.watchdog_ms)
                    .unwrap_or(1_500);
                safety.set_cursor_anchor(anchor.0, anchor.1);
                safety.set_watchdog_timeout_ms(watchdog_ms);
                safety.arm_auto_release(opts.auto_release_secs);
                // Deskflow order: hide first so the park warp is invisible, then move off the
                // seam/taskbar BEFORE enabling `swallowing`. Windows `warp_cursor` issues both
                // `SetCursorPos` and a tagged absolute `SendInput` move so Explorer receives a
                // real mouse-leave and dismisses taskbar button hover previews.
                rimless_driver::hide_cursor_at(anchor);
                safety.mark_warp();
                rimless_driver::warp_cursor(anchor.0, anchor.1);
                rimless_driver::hide_cursor_at(anchor);
                safety.begin_swallowing();
                hb_notify.notify_waiters();
                // Filter stale motion by epoch at consumption. Never drain key-up events.
                // Sync source hardware lock-key state only when enabled in safety settings.
                if opts.safety.sync_lock_keys {
                    if let Some(peer) = peers.get(&target_host_id) {
                        let lk = rimless_driver::get_lock_key_state();
                        let _ = peer.tcp_tx.try_send(ControlFrame::LockKeyState {
                            caps_lock: lk.caps_lock,
                            num_lock: lk.num_lock,
                            scroll_lock: lk.scroll_lock,
                        });
                    }
                }
                println!(
                    "-> Control handed to '{}': local ({}, {}) -> remote ({}, {})",
                    target_host_id, from.0, from.1, to.0, to.1
                );
            }
            KvmAction::SwitchSendingTarget { target_host_id } => {
                let watchdog_ms = peers
                    .get(&target_host_id)
                    .map(|p| p.watchdog_ms)
                    .unwrap_or(1_500);
                safety.set_watchdog_timeout_ms(watchdog_ms);
                hb_notify.notify_waiters();
                if opts.safety.sync_lock_keys {
                    if let Some(peer) = peers.get(&target_host_id) {
                        let lk = rimless_driver::get_lock_key_state();
                        let _ = peer.tcp_tx.try_send(ControlFrame::LockKeyState {
                            caps_lock: lk.caps_lock,
                            num_lock: lk.num_lock,
                            scroll_lock: lk.scroll_lock,
                        });
                    }
                }
                println!("-> Control switched to '{target_host_id}'");
            }
            KvmAction::ExitRemoteSwallowing { warp_to } => {
                safety.set_watchdog_timeout_ms(0);
                safety.disarm_auto_release();
                // Warp back to the return seam BEFORE showing the cursor. Windows parks the
                // hidden pointer at the primary display center while sending; revealing it
                // first made the returning pointer appear to start from the screen center.
                if let Some((x, y)) = warp_to {
                    safety.set_cursor_anchor(x, y);
                    safety.mark_warp();
                    rimless_driver::warp_cursor(x, y);
                    if let Some(inj) = injector.as_mut() {
                        inj.set_cursor_pos(x, y);
                        let _ = inj.inject(InputEvent::MouseMoveAbs { x, y });
                    }
                }
                safety.end_swallowing();
                restore_local_cursor();
                if let Some((x, y)) = warp_to {
                    safety.mark_warp();
                    rimless_driver::warp_cursor(x, y);
                    if let Some(inj) = injector.as_mut() {
                        inj.set_cursor_pos(x, y);
                    }
                    let landed = rimless_driver::cursor_position();
                    println!("<- Control returned to local host at ({x}, {y}) actual={landed:?}");
                } else {
                    println!("<- Control returned to local host");
                }
                // Keep queued key-up events (including the pause shortcut). The
                // transition cooldown already prevents immediate edge re-entry.
            }
            KvmAction::WarpLocalCursor(x, y) => {
                rimless_driver::wake_display();
                rimless_driver::ensure_cursor_visible();
                safety.mark_warp();
                rimless_driver::warp_cursor(x, y);
                if let Some(inj) = injector.as_mut() {
                    inj.set_cursor_pos(x, y);
                    let _ = inj.inject(InputEvent::MouseMoveAbs { x, y });
                }
                println!("<- Receiving control at ({x}, {y})");
            }
            KvmAction::HideInactiveCursor { park_at } => {
                // Hide before parking so the inactive pointer never flashes across the desktop.
                rimless_driver::hide_inactive_cursor_at(park_at);
                if let Some((px, py)) = park_at {
                    safety.mark_warp();
                    rimless_driver::warp_cursor(px, py);
                    if let Some(inj) = injector.as_mut() {
                        inj.set_cursor_pos(px, py);
                        let _ = inj.inject(InputEvent::MouseMoveAbs { x: px, y: py });
                    }
                    rimless_driver::hide_inactive_cursor_at(park_at);
                }
            }
            KvmAction::EnsureLocalCursorVisible => {
                rimless_driver::ensure_cursor_visible();
            }
            KvmAction::NotifyCursorLockChanged(locked) => {
                println!(
                    "Cursor {}",
                    if locked {
                        "LOCKED (edge crossing paused)"
                    } else {
                        "UNLOCKED (edge crossing active)"
                    }
                );
            }
            KvmAction::ResetLocalInjectorModifiers => {
                if let Some(inj) = injector.as_mut() {
                    inj.reset_modifiers();
                }
            }
            KvmAction::PullRemoteContext => {}
            KvmAction::SendControl {
                target_host_id,
                frame,
            } => {
                if let Some(peer) = peers.get(&target_host_id) {
                    peer.output.send_control(frame);
                }
            }
            KvmAction::SendInput {
                target_host_id,
                event,
            } => {
                if let Some(peer) = peers.get(&target_host_id) {
                    peer.output.send_input(event);
                }
            }
            KvmAction::InjectLocalInput(ev) => {
                if let Some(inj) = injector.as_mut() {
                    if matches!(
                        ev,
                        InputEvent::Key {
                            key: rimless_proto::PhysicalKey::Code(
                                rimless_proto::KeyCode::InputSourceSwitch
                            ),
                            state: rimless_proto::KeyState::Pressed,
                        }
                    ) {
                        logbuf::push_log_with_meta(
                            "INFO",
                            "rimless::input",
                            Some("input"),
                            None,
                            "Injecting InputSourceSwitch",
                        );
                    }
                    if inj.deliver(ev, receiving_sender_os).is_ok() {
                        tracing::trace!(?ev, "injected local input");
                    }
                }
            }
        }
    }
}

#[cfg(all(target_os = "macos", feature = "native"))]
fn spawn_multitouch_for_mode(
    mode: GestureMode,
    safety: &CaptureSafety,
    mt_async_tx: &mpsc::Sender<TrackpadGesture>,
) -> Option<MultitouchHandle> {
    if mode == GestureMode::Off {
        return None;
    }
    let mt_mode = match mode {
        GestureMode::Continuous => MultitouchOutputMode::ContinuousDockSwipe,
        GestureMode::Shortcut | GestureMode::Off => MultitouchOutputMode::DiscreteShortcut,
    };
    let (mt_sync_tx, mt_sync_rx) = crossbeam_channel::bounded::<TrackpadGesture>(256);
    match start_multitouch_gestures(mt_sync_tx, mt_mode, Arc::clone(&safety.multitouch_active)) {
        Ok(handle) => {
            let tx = mt_async_tx.clone();
            tokio::task::spawn_blocking(move || {
                while let Ok(g) = mt_sync_rx.recv() {
                    if tx.blocking_send(g).is_err() {
                        break;
                    }
                }
            });
            Some(handle)
        }
        Err(err) => {
            tracing::warn!(%err, "failed to start MultitouchSupport gesture engine");
            None
        }
    }
}

fn now_micros() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use rimless_proto::GesturePhase;

    use super::*;

    #[test]
    fn empty_clipboard_retries_are_bounded_and_stop_on_publication() {
        let mut poll = ClipboardPoll::baseline(Some(1));
        assert!(!poll.should_read(Some(1)));
        for _ in 0..4 {
            assert!(poll.should_read(Some(2)));
        }
        assert!(!poll.should_read(Some(2)));
        assert!(poll.should_read(Some(3)));
        assert!(poll.should_read(Some(3)));
        poll.published();
        assert!(!poll.should_read(Some(3)));
        assert!(poll.should_read(None));
        assert!(poll.should_read(None));
    }

    #[test]
    fn simultaneous_dial_tie_breaker_is_asymmetric_and_irreflexive() {
        assert!(!should_initiate_dial("mac-a", "mac-a"));
        assert!(should_initiate_dial("mac-a", "mac-b"));
        assert!(!should_initiate_dial("mac-b", "mac-a"));
        assert!(should_initiate_dial("mac-b", "win-c"));
        assert!(!should_initiate_dial("win-c", "mac-b"));
    }

    #[test]
    fn stale_peer_eviction_detects_post_sleep_zombie_links() {
        assert!(!should_evict_stale_peer(0, 10_000, PEER_IDLE_TIMEOUT_MS));
        assert!(!should_evict_stale_peer(
            5_000,
            13_000,
            PEER_IDLE_TIMEOUT_MS
        ));
        assert!(should_evict_stale_peer(5_000, 13_001, PEER_IDLE_TIMEOUT_MS));
    }

    #[test]
    fn discrete_gestures_and_swipe_boundaries_use_reliable_channel() {
        assert!(input_event_is_reliable(&InputEvent::TrackpadGesture(
            TrackpadGesture::DockSwipe {
                direction: rimless_proto::SwipeDirection::Up,
            }
        )));
        assert!(input_event_is_reliable(&InputEvent::TrackpadGesture(
            TrackpadGesture::NotificationCenter
        )));
        assert!(input_event_is_reliable(&InputEvent::TrackpadGesture(
            TrackpadGesture::DockSwipeProgress {
                axis: rimless_proto::SwipeAxis::Vertical,
                phase: GesturePhase::Began,
                delta: 0.0,
                progress: 0.0,
            }
        )));
        assert!(input_event_is_reliable(&InputEvent::TrackpadGesture(
            TrackpadGesture::DockSwipeProgress {
                axis: rimless_proto::SwipeAxis::Vertical,
                phase: GesturePhase::Ended,
                delta: 0.1,
                progress: 0.8,
            }
        )));
        assert!(input_event_is_reliable(&InputEvent::TrackpadGesture(
            TrackpadGesture::DockSwipeProgress {
                axis: rimless_proto::SwipeAxis::Vertical,
                phase: GesturePhase::Changed,
                delta: 0.05,
                progress: 0.3,
            }
        )));
        assert!(!input_event_is_reliable(&InputEvent::MouseMoveRel {
            dx: 1.0,
            dy: 2.0,
        }));
    }

    #[test]
    fn awdl_host_id_strips_rimless_service_prefix_for_tie_breaking() {
        assert_eq!(
            extract_awdl_host_id(None, "rimless-desk-0000000a"),
            "desk-0000000a"
        );
        assert_eq!(
            extract_awdl_host_id(Some("desk-0000000b"), "rimless-desk-0000000b"),
            "desk-0000000b"
        );
        // With prefix stripped, only desk-0000000a < desk-0000000b dials!
        assert!(should_initiate_dial(
            "desk-0000000a",
            &extract_awdl_host_id(None, "rimless-desk-0000000b")
        ));
        assert!(!should_initiate_dial(
            "desk-0000000b",
            &extract_awdl_host_id(None, "rimless-desk-0000000a")
        ));
    }

    #[test]
    fn simultaneous_open_keeps_exact_same_canonical_session_on_both_hosts() {
        // Suppose A ("desk-0000000a") < B ("desk-0000000b") dial each other at the exact same time:
        // Session X = initiated by A (canonical winner); Session Y = initiated by B (duplicate).
        // On A: if A already holds Session X (local=true) and receives Session Y (local=false) -> KEEP X (false)!
        assert!(!should_replace_existing_peer(
            "desk-0000000a",
            "desk-0000000b",
            true,
            false
        ));
        // On A: if A received Session Y first (local=false) and then Session X completes (local=true) -> REPLACE with X (true)!
        assert!(should_replace_existing_peer(
            "desk-0000000a",
            "desk-0000000b",
            false,
            true
        ));

        // On B: if B already holds Session Y (local=true) and receives Session X (local=false) -> REPLACE with X (true)!
        assert!(should_replace_existing_peer(
            "desk-0000000b",
            "desk-0000000a",
            true,
            false
        ));
        // On B: if B received Session X first (local=false) and then Session Y completes (local=true) -> KEEP X (false)!
        assert!(!should_replace_existing_peer(
            "desk-0000000b",
            "desk-0000000a",
            false,
            true
        ));
    }

    #[test]
    fn discrete_input_bypasses_udp_and_keeps_release_order() {
        use rimless_proto::{KeyState, MouseButton};
        let (control, mut frames) = mpsc::channel(4);
        let (motion, mut udp) = mpsc::channel(1);
        let output = PeerOutput {
            control,
            motion: Some(motion),
            seq: AtomicU64::new(1),
            stalled: Arc::new(Notify::new()),
        };
        let movement = InputEvent::MouseMoveRel { dx: 4.0, dy: 1.0 };
        output.send_input(movement);
        let key = |state| InputEvent::Key {
            key: rimless_proto::PhysicalKey::Code(rimless_proto::KeyCode::ShiftLeft),
            state,
        };
        let click = |state| InputEvent::MouseButton {
            button: MouseButton::Left,
            state,
        };
        let events = [
            key(KeyState::Pressed),
            click(KeyState::Pressed),
            click(KeyState::Released),
            key(KeyState::Released),
        ];
        for event in events {
            output.send_input(event);
        }
        assert_eq!(udp.try_recv().unwrap(), movement);
        assert!(udp.try_recv().is_err());
        let mut guard = rimless_topology::StuckKeyGuard::new();
        for event in events {
            let ControlFrame::InputBatch(batch) = frames.try_recv().unwrap() else {
                panic!()
            };
            assert_eq!(batch.events, vec![event]);
            guard.observe(&batch.events[0]);
        }
        assert!(!guard.has_held_inputs());
    }

    #[tokio::test]
    async fn full_control_queue_fails_closed_without_blocking_hub() {
        let (control, _frames) = mpsc::channel(1);
        let output = PeerOutput {
            control,
            motion: None,
            seq: AtomicU64::new(1),
            stalled: Arc::new(Notify::new()),
        };
        assert!(output.send_control(ControlFrame::Ping(1)));
        assert!(!output.send_control(ControlFrame::ReleaseAllKeys));
        tokio::time::timeout(Duration::from_millis(100), output.stalled.notified())
            .await
            .unwrap();
    }

    #[test]
    fn accept_failure_backoff_scales_progressively_against_brute_force() {
        assert_eq!(accept_failure_backoff(1), Duration::from_millis(250));
        assert_eq!(accept_failure_backoff(3), Duration::from_millis(250));
        assert_eq!(accept_failure_backoff(4), Duration::from_secs(1));
        assert_eq!(accept_failure_backoff(6), Duration::from_secs(1));
        assert_eq!(accept_failure_backoff(7), Duration::from_secs(3));
        assert_eq!(accept_failure_backoff(50), Duration::from_secs(3));
    }

    #[test]
    fn old_advertisement_is_incompatible_even_while_connecting() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = DaemonConfig::load_or_create(&tmp.path().join("config.json"), None).unwrap();
        let mut discovered = HashMap::from([(
            "pc".to_owned(),
            DiscoveredPeerRecord {
                protocol_version: Some(1),
                host_id: "pc".into(),
                host_name: "PC".into(),
                os: rimless_proto::OsKind::Windows,
                addresses: vec![],
                tcp_port: 24820,
                fullname: String::new(),
                awdl_service: None,
            },
        )]);
        for (version, expected) in [
            (1, "incompatible"),
            (rimless_proto::PROTOCOL_VERSION, "connecting"),
        ] {
            discovered.get_mut("pc").unwrap().protocol_version = Some(version);
            let known = build_known_peers(
                &cfg,
                &HashMap::new(),
                &HashMap::new(),
                &discovered,
                &HashSet::from(["pc".into()]),
                &HashSet::new(),
            );
            assert_eq!(known[0].presence, expected);
            assert_eq!(known[0].protocol_version, Some(version));
        }

        // AWDL-only nearby peers have no static IP `last_addr`, so `awdl_available` must be set.
        let awdl_only = HashMap::from([(
            "mac-air".to_owned(),
            DiscoveredPeerRecord {
                protocol_version: Some(rimless_proto::PROTOCOL_VERSION),
                host_id: "mac-air".into(),
                host_name: "MacBook Air".into(),
                os: rimless_proto::OsKind::MacOS,
                addresses: vec![],
                tcp_port: 24820,
                fullname: "rimless-mac-air".into(),
                awdl_service: Some("rimless-mac-air".into()),
            },
        )]);
        let known_awdl = build_known_peers(
            &cfg,
            &HashMap::new(),
            &HashMap::new(),
            &awdl_only,
            &HashSet::new(),
            &HashSet::new(),
        );
        assert_eq!(known_awdl[0].presence, "available");
        assert!(known_awdl[0].last_addr.is_none());
        assert!(known_awdl[0].awdl_available);

        // Once a peer is trusted, stale mDNS/AWDL discovery records after sleep must NOT
        // show it as a newly discovered "available" device; it stays cleanly "offline"
        // until background auto-reconnect succeeds.
        let mut trusted_cfg = cfg.clone();
        trusted_cfg.remember_peer(
            "mac-air",
            "MacBook Air",
            &[7u8; 32],
            Edge::Right,
            SeamAlign::Center,
        );
        let known_trusted = build_known_peers(
            &trusted_cfg,
            &HashMap::new(),
            &HashMap::new(),
            &awdl_only,
            &HashSet::new(),
            &HashSet::new(),
        );
        assert_eq!(known_trusted[0].presence, "offline");
        assert!(known_trusted[0].trusted);

        // An orphan ID present only in `connecting` (neither discovered nor trusted) must not
        // synthesize a bare host_id ghost entry in `known_peers`.
        let ghost = build_known_peers(
            &cfg,
            &HashMap::new(),
            &HashMap::new(),
            &HashMap::new(),
            &HashSet::from(["orphan-id".into()]),
            &HashSet::new(),
        );
        assert!(ghost.is_empty());
    }

    #[tokio::test]
    async fn untrusted_peer_requires_approval_and_persists_trust_after_approve() {
        let tmp =
            std::env::temp_dir().join(format!("rimless-approval-hub-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&tmp);
        let cfg = DaemonConfig::load_or_create(&tmp, Some("HostA")).unwrap();
        let kp_a = cfg.keypair().unwrap();
        let kp_b = StaticKeypair::generate().unwrap();
        let auth = PairingAuth::mesh_code(&cfg.pair_code);

        let info_a = PeerInfo {
            host_id: cfg.host_id.clone(),
            host_name: "HostA".into(),
            os: rimless_proto::OsKind::MacOS,
            displays: Vec::new(),
        };
        let info_b = PeerInfo {
            host_id: "host-b-1234".into(),
            host_name: "HostB".into(),
            os: rimless_proto::OsKind::Windows,
            displays: Vec::new(),
        };

        let listener = TcpControlListener::bind(
            "127.0.0.1:0",
            kp_a.clone(),
            auth.clone(),
            TcpControlConfig::default(),
        )
        .await
        .unwrap();
        let addr = listener.local_addr().unwrap();

        let tcp_cfg = TcpControlConfig::default();
        let accept_fut = rimless_net::accept_peer(&listener, info_a.clone());
        let connect_fut = connect_peer(addr, &kp_b, &auth, &tcp_cfg, info_b.clone());
        let (sess_a, _sess_b) = tokio::try_join!(accept_fut, connect_fut).unwrap();

        let (session_tx, session_rx) = mpsc::channel::<IncomingSession>(8);
        let (ipc_tx, mut ipc_rx) = mpsc::channel::<IpcCommand>(16);
        let connected_ids = Arc::new(Mutex::new(HashSet::new()));

        let hub_opts = HubOptions {
            config_path: tmp.clone(),
            key_fingerprint: kp_a.fingerprint_hex(),
            daemon_started_at: Instant::now(),
            enable_kvm: false,
            enable_clipboard: false,
            clipboard_poll_interval: Duration::from_secs(1),
            default_side: Edge::Right,
            default_align: SeamAlign::Center,
            direction_override: None,
            gesture_mode: GestureMode::Off,
            safety: SafetyConfig::default(),
            auto_release_secs: 0,
            auto_approve: false,
            exit_on_last_disconnect: false,
        };

        let local = tokio::task::LocalSet::new();
        local
            .run_until(async move {
                let hub = tokio::task::spawn_local(async move {
                    run_peer_hub(
                        cfg,
                        info_a,
                        hub_opts,
                        connected_ids,
                        session_rx,
                        &mut ipc_rx,
                        None,
                        Arc::new(Mutex::new(HashMap::new())),
                        Arc::new(Mutex::new(HashSet::new())),
                    )
                    .await
                });

                let call_ipc = |req: IpcRequest| {
                    let tx = ipc_tx.clone();
                    async move {
                        let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
                        tx.send(IpcCommand {
                            deadline: tokio::time::Instant::now() + Duration::from_secs(5),
                            request: req,
                            reply: reply_tx,
                        })
                        .await
                        .unwrap();
                        reply_rx.await.unwrap()
                    }
                };

                // 1. Untrusted session arrives -> must land in `pending_peers`, NOT `peers`!
                session_tx
                    .send(IncomingSession::inbound(sess_a))
                    .await
                    .unwrap();
                tokio::time::sleep(Duration::from_millis(50)).await;

                let IpcResponse::Ok {
                    snapshot: Some(snap1),
                    ..
                } = call_ipc(IpcRequest::Status).await
                else {
                    panic!("expected status snapshot");
                };
                assert!(!snap1.connected);
                assert!(snap1.peers.is_empty());
                assert_eq!(snap1.pending_peers.len(), 1);
                assert_eq!(snap1.pending_peers[0].host_id, "host-b-1234");
                assert!(!snap1.pending_peers[0].key_changed);

                // 2. Approve peer -> immediately promotes into active `peers` & saves trust in config.json!
                let IpcResponse::Ok {
                    snapshot: Some(snap2),
                    ..
                } = call_ipc(IpcRequest::ApprovePeer {
                    host_id: Some("host-b-1234".into()),
                })
                .await
                else {
                    panic!("expected approve ok");
                };
                assert!(snap2.connected);
                assert_eq!(snap2.peers.len(), 1);
                assert!(snap2.pending_peers.is_empty());

                let reloaded = DaemonConfig::load_or_create(&tmp, None).unwrap();
                assert!(reloaded.is_peer_trusted("host-b-1234", kp_b.public_key()));

                // 3. Revoke peer -> disconnects and clears persisted trust!
                let IpcResponse::Ok {
                    snapshot: Some(snap3),
                    ..
                } = call_ipc(IpcRequest::RevokePeer {
                    host_id: "host-b-1234".into(),
                })
                .await
                else {
                    panic!("expected revoke ok");
                };
                assert!(!snap3.connected);
                assert!(snap3.peers.is_empty());
                let reloaded2 = DaemonConfig::load_or_create(&tmp, None).unwrap();
                assert!(!reloaded2.is_peer_trusted("host-b-1234", kp_b.public_key()));

                let _ = call_ipc(IpcRequest::Shutdown).await;
                let _ = hub.await;
                let _ = std::fs::remove_file(&tmp);
            })
            .await;
    }

    #[tokio::test]
    async fn read_only_config_rejects_persistent_ipc_mutations_without_diverging() {
        let dir = tempfile::tempdir().unwrap();
        let cfg_path = dir.path().join("config.json");
        let cfg = DaemonConfig::load_or_create(&cfg_path, Some("RO-Host")).unwrap();
        let initial_edge_push = cfg.safety.edge_push_px;
        let kp = cfg.keypair().unwrap();
        let info = PeerInfo {
            host_id: cfg.host_id.clone(),
            host_name: cfg.host_name.clone(),
            os: rimless_proto::OsKind::MacOS,
            displays: vec![],
        };

        let mut perms = std::fs::metadata(&cfg_path).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&cfg_path, perms).unwrap();

        let (_session_tx, session_rx) = mpsc::channel::<IncomingSession>(4);
        let (ipc_tx, mut ipc_rx) = mpsc::channel::<IpcCommand>(16);
        let connected_ids = Arc::new(Mutex::new(HashSet::new()));
        let hub_opts = HubOptions {
            config_path: cfg_path.clone(),
            key_fingerprint: kp.fingerprint_hex(),
            daemon_started_at: Instant::now(),
            enable_kvm: false,
            enable_clipboard: false,
            clipboard_poll_interval: Duration::from_secs(1),
            default_side: Edge::Right,
            default_align: SeamAlign::Center,
            direction_override: None,
            gesture_mode: GestureMode::Off,
            safety: cfg.safety.clone(),
            auto_release_secs: 0,
            auto_approve: false,
            exit_on_last_disconnect: false,
        };

        let local = tokio::task::LocalSet::new();
        local
            .run_until(async move {
                let hub = tokio::task::spawn_local(async move {
                    run_peer_hub(
                        cfg,
                        info,
                        hub_opts,
                        connected_ids,
                        session_rx,
                        &mut ipc_rx,
                        None,
                        Arc::new(Mutex::new(HashMap::new())),
                        Arc::new(Mutex::new(HashSet::new())),
                    )
                    .await
                });

                let call_ipc = |req: IpcRequest| {
                    let tx = ipc_tx.clone();
                    async move {
                        let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
                        tx.send(IpcCommand {
                            deadline: tokio::time::Instant::now() + Duration::from_secs(5),
                            request: req,
                            reply: reply_tx,
                        })
                        .await
                        .unwrap();
                        reply_rx.await.unwrap()
                    }
                };

                assert!(matches!(
                    call_ipc(IpcRequest::SetSafety {
                        edge_push_px: Some(23.0),
                        dead_corner_mm: None,
                        crossing_modifier: None,
                        shake_to_recall: None,
                        prevent_fullscreen_crossing: None,
                        normalize_pointer_speed: None,
                        pointer_speed: None,
                        clipboard_mode: None,
                        clipboard_max_mb: None,
                        sync_lock_keys: None,
                        sync_screen_lock: None,
                        start_minimized: None,
                        file_save_dir: None,
                    })
                    .await,
                    IpcResponse::Error { .. }
                ));
                assert!(matches!(
                    call_ipc(IpcRequest::SetScrollProfiles {
                        mouse_wheel: rimless_pipeline::ScrollProfile {
                            invert_vertical: true,
                            ..Default::default()
                        },
                        trackpad: Default::default(),
                    })
                    .await,
                    IpcResponse::Error { .. }
                ));
                assert!(matches!(
                    call_ipc(IpcRequest::SetHotkeys {
                        hotkeys: crate::config::HotkeysConfig::default(),
                    })
                    .await,
                    IpcResponse::Error { .. }
                ));
                assert!(matches!(
                    call_ipc(IpcRequest::SetGestureRules {
                        gesture_rules: rimless_pipeline::GestureRuleConfig::default(),
                    })
                    .await,
                    IpcResponse::Error { .. }
                ));
                assert!(matches!(
                    call_ipc(IpcRequest::SetKeyRules {
                        key_rules: rimless_pipeline::KeyRuleConfig::default(),
                    })
                    .await,
                    IpcResponse::Error { .. }
                ));
                assert!(matches!(
                    call_ipc(IpcRequest::ConnectPeer {
                        addr: "127.0.0.1:19999".into(),
                        host_id: None,
                        pair_code: None,
                    })
                    .await,
                    IpcResponse::Error { .. }
                ));

                // Live daemon state must match the unchanged config on disk.
                let IpcResponse::Ok {
                    snapshot: Some(snap),
                    ..
                } = call_ipc(IpcRequest::Status).await
                else {
                    panic!("expected status snapshot");
                };
                assert_eq!(snap.edge_push_px, initial_edge_push);
                assert!(!snap.mouse_wheel_scroll.invert_vertical);
                assert!(!snap.manual_peers.contains(&"127.0.0.1:19999".to_owned()));

                // Pausing is safety-critical: it pauses in memory AND reports the save error.
                assert!(matches!(
                    call_ipc(IpcRequest::SetPaused { paused: Some(true) }).await,
                    IpcResponse::Error { .. }
                ));
                let IpcResponse::Ok {
                    snapshot: Some(snap_paused),
                    ..
                } = call_ipc(IpcRequest::Status).await
                else {
                    panic!("expected status snapshot");
                };
                assert!(snap_paused.paused);

                // Unpausing while still read-only must fail and keep paused=true.
                assert!(matches!(
                    call_ipc(IpcRequest::SetPaused {
                        paused: Some(false)
                    })
                    .await,
                    IpcResponse::Error { .. }
                ));

                let _ = call_ipc(IpcRequest::Shutdown).await;
                let _ = hub.await;
            })
            .await;

        let mut perms = std::fs::metadata(&cfg_path).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        std::fs::set_permissions(&cfg_path, perms).unwrap();
    }
}

enum ClipboardApplyJob {
    Text {
        host_id: String,
        text: String,
    },
    Html {
        host_id: String,
        html: String,
        plain_text: Option<String>,
    },
    ImagePng {
        host_id: String,
        png: Vec<u8>,
    },
    Files {
        host_id: String,
        paths: Vec<PathBuf>,
    },
}

async fn enqueue_clipboard(
    tx: &mpsc::Sender<(u64, ClipboardApplyJob)>,
    clipboard: &Mutex<ClipboardSync>,
    epoch: u64,
    conn_gen: u64,
    host_id: String,
    frame: ControlFrame,
) {
    // Reserve first: a saturated worker must never advance dedup state.
    let Ok(slot) = tx.try_reserve() else {
        return;
    };
    let mut sync = clipboard.lock().await;
    sync.sync_epoch(epoch);
    let job = match frame {
        ControlFrame::ClipboardText(text) => sync
            .on_remote_text(&text)
            .map(|text| ClipboardApplyJob::Text { host_id, text }),
        ControlFrame::ClipboardImageChunk {
            transfer_id,
            chunk_index,
            total_chunks,
            mime,
            data,
        } => sync
            .on_image_from(
                (epoch, conn_gen),
                transfer_id,
                chunk_index,
                total_chunks,
                &mime,
                &data,
            )
            .map(|png| ClipboardApplyJob::ImagePng { host_id, png }),
        ControlFrame::ClipboardHtml { html, plain_text } => sync
            .on_remote_html(&html, plain_text.as_deref())
            .map(|(html, plain_text)| ClipboardApplyJob::Html {
                host_id,
                html,
                plain_text,
            }),
        _ => return,
    };
    if let Some(job) = job {
        slot.send((epoch, job));
    }
}
#[tokio::test]
async fn full_clipboard_queue_does_not_lock_or_suppress_retry() {
    let (tx, mut rx) = mpsc::channel(1);
    let sync = Mutex::new(ClipboardSync::default());
    let enqueue = |s: &str| {
        enqueue_clipboard(
            &tx,
            &sync,
            1,
            2,
            "peer".into(),
            ControlFrame::ClipboardText(s.into()),
        )
    };
    enqueue("first").await;
    tokio::time::timeout(Duration::from_millis(100), enqueue("retry"))
        .await
        .unwrap();
    rx.recv().await.unwrap();
    enqueue("retry").await;
    assert!(matches!(rx.try_recv(),Ok((1,ClipboardApplyJob::Text{text,..})) if text=="retry"));
    drop(rx);
    enqueue("closed").await;
    assert!(sync.try_lock().is_ok());
}

async fn rollback_clipboard_job(
    clipboard: &Mutex<ClipboardSync>,
    epoch: u64,
    job: &ClipboardApplyJob,
) {
    let mut sync = clipboard.lock().await;
    match job {
        ClipboardApplyJob::Text { .. } => sync.clear_text_digest_for_epoch(epoch),
        ClipboardApplyJob::Html { .. } => sync.clear_html_digest_for_epoch(epoch),
        ClipboardApplyJob::ImagePng { .. } => sync.clear_image_digest_for_epoch(epoch),
        ClipboardApplyJob::Files { .. } => {}
    }
}

async fn next_clipboard_job(
    rx: &mut mpsc::Receiver<(u64, ClipboardApplyJob)>,
    generation: &AtomicU64,
    enabled: &AtomicBool,
    clipboard: &Mutex<ClipboardSync>,
) -> Option<(u64, ClipboardApplyJob)> {
    while let Some((epoch, job)) = rx.recv().await {
        if epoch == generation.load(Ordering::Acquire) && enabled.load(Ordering::Acquire) {
            return Some((epoch, job));
        }
        rollback_clipboard_job(clipboard, epoch, &job).await;
    }
    None
}

#[tokio::test]
async fn paused_then_resumed_discards_queued_clipboard() {
    let (tx, mut rx) = mpsc::channel(2);
    let generation = AtomicU64::new(0);
    let enabled = AtomicBool::new(true);
    let clipboard = Mutex::new(ClipboardSync::default());
    for epoch in [0, 2] {
        tx.send((
            epoch,
            ClipboardApplyJob::Text {
                host_id: "a".into(),
                text: epoch.to_string(),
            },
        ))
        .await
        .unwrap();
    }
    drop(tx);
    generation.store(2, Ordering::Release);
    let (epoch, _) = next_clipboard_job(&mut rx, &generation, &enabled, &clipboard)
        .await
        .unwrap();
    assert_eq!(epoch, 2);
    assert!(
        next_clipboard_job(&mut rx, &generation, &enabled, &clipboard)
            .await
            .is_none()
    );
}

#[tokio::test]
async fn pause_and_resume_allows_resyncing_identical_clipboard_content() {
    let (tx, mut rx) = mpsc::channel(4);
    let generation = AtomicU64::new(0);
    let enabled = AtomicBool::new(true);
    let clipboard = Mutex::new(ClipboardSync::default());

    // Epoch 0: remote sends "same", queued before worker runs.
    enqueue_clipboard(
        &tx,
        &clipboard,
        0,
        1,
        "peer-a".into(),
        ControlFrame::ClipboardText("same".into()),
    )
    .await;

    // Pause (epoch 1) then resume (epoch 2) before stale epoch-0 job is drained.
    generation.store(1, Ordering::Release);
    generation.store(2, Ordering::Release);

    // Epoch 2: remote sends the exact same text again; must NOT be suppressed by dropped epoch-0 job.
    enqueue_clipboard(
        &tx,
        &clipboard,
        2,
        1,
        "peer-a".into(),
        ControlFrame::ClipboardText("same".into()),
    )
    .await;
    drop(tx);

    let (epoch, job) = next_clipboard_job(&mut rx, &generation, &enabled, &clipboard)
        .await
        .expect("resumed identical text must produce a valid apply job");
    assert_eq!(epoch, 2);
    assert!(matches!(job, ClipboardApplyJob::Text { text, .. } if text == "same"));
    assert!(
        next_clipboard_job(&mut rx, &generation, &enabled, &clipboard)
            .await
            .is_none()
    );
    // Draining stale epoch-0 job must NOT have cleared epoch-2's echo-suppression digest.
    assert!(clipboard.lock().await.on_local_change("same").is_none());

    // Also verify discarding when disabled at the same epoch rolls back the digest for retry.
    let (tx2, mut rx2) = mpsc::channel(2);
    enabled.store(false, Ordering::Release);
    enqueue_clipboard(
        &tx2,
        &clipboard,
        2,
        1,
        "peer-a".into(),
        ControlFrame::ClipboardText("retry-after-disable".into()),
    )
    .await;
    drop(tx2);
    assert!(
        next_clipboard_job(&mut rx2, &generation, &enabled, &clipboard)
            .await
            .is_none()
    );
    enabled.store(true, Ordering::Release);
    let (tx3, mut rx3) = mpsc::channel(2);
    enqueue_clipboard(
        &tx3,
        &clipboard,
        2,
        1,
        "peer-a".into(),
        ControlFrame::ClipboardText("retry-after-disable".into()),
    )
    .await;
    drop(tx3);
    let (_, job3) = next_clipboard_job(&mut rx3, &generation, &enabled, &clipboard)
        .await
        .expect("re-enabled clipboard must accept identical text after discard");
    assert!(matches!(
        job3,
        ClipboardApplyJob::Text { text, .. } if text == "retry-after-disable"
    ));
}

#[tokio::test]
async fn bidirectional_file_transfer_abort_does_not_cancel_opposite_direction() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("outbound.txt");
    std::fs::write(&src, b"outbound payload").unwrap();
    let mut mgr = FileTransferManager::new(dir.path().join("recv"));
    let (frames_tx, mut frames_rx) = mpsc::channel(16);
    let (updates_tx, mut updates_rx) = mpsc::channel(16);

    // Local starts outgoing transfer_id = 1 to peer-b.
    let out_id = mgr.start_send(
        "peer-b",
        7,
        src,
        MAX_FILE_TRANSFER_BYTES,
        frames_tx,
        updates_tx,
    );
    assert_eq!(out_id, 1);
    let _ = frames_rx.recv().await.unwrap();

    // Concurrently, peer-b starts an incoming transfer with the SAME transfer_id = 1.
    let incoming_payload = b"inbound payload";
    let incoming_digest: [u8; 32] = <sha2::Sha256 as sha2::Digest>::digest(incoming_payload).into();
    mgr.on_start(
        "peer-b",
        1,
        "inbound.txt",
        incoming_payload.len() as u64,
        incoming_digest,
    )
    .unwrap();

    // Peer-b aborts its own send (sender -> receiver FileTransferAbort for id=1).
    handle_transfer_signal(
        &mut mgr,
        "peer-b",
        7,
        ControlFrame::FileTransferAbort {
            transfer_id: 1,
            reason: "sender cancelled".into(),
        },
    );

    // Incoming transfer id=1 must be aborted...
    let inbound_summary = mgr
        .recent_summaries()
        .into_iter()
        .find(|s| s.transfer_id == 1 && s.direction == "receive")
        .unwrap();
    assert_eq!(inbound_summary.status, "aborted: sender cancelled");

    // ...while our outgoing transfer id=1 MUST stay alive and complete normally!
    handle_transfer_signal(
        &mut mgr,
        "peer-b",
        7,
        ControlFrame::FileTransferAccept { transfer_id: 1 },
    );
    let mut sent_bytes = Vec::new();
    loop {
        match frames_rx.recv().await.unwrap() {
            ControlFrame::FileTransferChunk { data, .. } => sent_bytes.extend(data),
            ControlFrame::FileTransferComplete { transfer_id: 1 } => break,
            other => panic!("unexpected frame {other:?}"),
        }
    }
    assert_eq!(sent_bytes, b"outbound payload");
    handle_transfer_signal(
        &mut mgr,
        "peer-b",
        7,
        ControlFrame::FileTransferSaved { transfer_id: 1 },
    );
    let mut completed = false;
    while let Some(summary) = updates_rx.recv().await {
        mgr.send_update(summary.clone());
        if summary.status == "completed" {
            completed = true;
            break;
        }
    }
    assert!(completed);

    // Reverse check: FileTransferReject (receiver -> sender) must NOT abort an active incoming id=2.
    mgr.on_start(
        "peer-b",
        2,
        "inbound2.txt",
        incoming_payload.len() as u64,
        incoming_digest,
    )
    .unwrap();
    handle_transfer_signal(
        &mut mgr,
        "peer-b",
        7,
        ControlFrame::FileTransferReject {
            transfer_id: 2,
            reason: "declined".into(),
        },
    );
    mgr.on_chunk("peer-b", 2, 0, incoming_payload).unwrap();
    mgr.on_complete("peer-b", 2).unwrap();
}

#[tokio::test]
async fn auto_approve_still_rejects_missing_or_wrong_pair_proof_for_untrusted_inbound() {
    let dir = tempfile::tempdir().unwrap();
    let cfg_path = dir.path().join("config.json");
    let cfg = DaemonConfig::load_or_create(&cfg_path, Some("HostA")).unwrap();
    let kp_a = cfg.keypair().unwrap();
    let kp_b = StaticKeypair::generate().unwrap();
    let listener = TcpControlListener::bind(
        "127.0.0.1:0",
        kp_a.clone(),
        PairingAuth::mesh_code(&cfg.pair_code),
        TcpControlConfig::default(),
    )
    .await
    .unwrap();
    let addr = listener.local_addr().unwrap();

    let info_a = PeerInfo {
        host_id: cfg.host_id.clone(),
        host_name: "HostA".into(),
        os: rimless_proto::OsKind::MacOS,
        displays: Vec::new(),
    };
    let info_b = PeerInfo {
        host_id: "untrusted-b".into(),
        host_name: "Intruder".into(),
        os: rimless_proto::OsKind::Windows,
        displays: Vec::new(),
    };

    // Case 1: Untrusted peer connects with NO pair_proof (Unauthenticated).
    let tcp_cfg = TcpControlConfig::default();
    let (sess_none_a, mut sess_none_b) = tokio::try_join!(
        rimless_net::accept_peer(&listener, info_a.clone()),
        connect_peer(
            addr,
            &kp_b,
            &PairingAuth::Unauthenticated,
            &tcp_cfg,
            info_b.clone(),
        )
    )
    .unwrap();

    // Case 2: Untrusted peer connects with WRONG pair_proof.
    let wrong_code = if cfg.pair_code == "000000" {
        "999999"
    } else {
        "000000"
    };
    let wrong_auth = PairingAuth::mesh_code(wrong_code);
    let (sess_wrong_a, mut sess_wrong_b) = tokio::try_join!(
        rimless_net::accept_peer(&listener, info_a.clone()),
        connect_peer(addr, &kp_b, &wrong_auth, &tcp_cfg, info_b.clone())
    )
    .unwrap();

    // Case 3: Rogue outbound auto-dial (untrusted peer spoofing mDNS/AWDL with wrong code).
    let info_a_c3 = info_a.clone();
    let wrong_auth_c3 = wrong_auth.clone();
    let (sess_rogue_out, _sess_rogue_srv) = tokio::try_join!(
        connect_peer(addr, &kp_b, &wrong_auth, &tcp_cfg, info_b.clone()),
        rimless_net::accept_peer_live(&listener, move || info_a_c3, move || wrong_auth_c3),
    )
    .unwrap();

    let (session_tx, session_rx) = mpsc::channel::<IncomingSession>(8);
    let (ipc_tx, mut ipc_rx) = mpsc::channel::<IpcCommand>(16);
    let hub_opts = HubOptions {
        config_path: cfg_path,
        key_fingerprint: kp_a.fingerprint_hex(),
        daemon_started_at: Instant::now(),
        enable_kvm: false,
        enable_clipboard: false,
        clipboard_poll_interval: Duration::from_secs(1),
        default_side: Edge::Right,
        default_align: SeamAlign::Center,
        direction_override: None,
        gesture_mode: GestureMode::Off,
        safety: SafetyConfig::default(),
        auto_release_secs: 0,
        auto_approve: true, // Even with --auto-approve, bad/missing pair_proof MUST be rejected!
        exit_on_last_disconnect: false,
    };

    let local = tokio::task::LocalSet::new();
    local
        .run_until(async move {
            let hub = tokio::task::spawn_local(async move {
                run_peer_hub(
                    cfg,
                    info_a,
                    hub_opts,
                    Arc::new(Mutex::new(HashSet::new())),
                    session_rx,
                    &mut ipc_rx,
                    None,
                    Arc::new(Mutex::new(HashMap::new())),
                    Arc::new(Mutex::new(HashSet::new())),
                )
                .await
            });

            session_tx
                .send(IncomingSession::inbound(sess_none_a))
                .await
                .unwrap();
            let frame1 =
                tokio::time::timeout(Duration::from_secs(2), sess_none_b.tcp_reader.recv())
                    .await
                    .unwrap()
                    .unwrap();
            assert_eq!(frame1, Some(ControlFrame::PairingCodeRequired));

            session_tx
                .send(IncomingSession::inbound(sess_wrong_a))
                .await
                .unwrap();
            let frame2 =
                tokio::time::timeout(Duration::from_secs(2), sess_wrong_b.tcp_reader.recv())
                    .await
                    .unwrap()
                    .unwrap();
            assert_eq!(frame2, Some(ControlFrame::PairingCodeRequired));

            session_tx
                .send(IncomingSession::auto_outbound(sess_rogue_out))
                .await
                .unwrap();
            tokio::time::sleep(Duration::from_millis(50)).await;

            // Confirm zero peers were admitted or queued!
            let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
            ipc_tx
                .send(IpcCommand {
                    deadline: tokio::time::Instant::now() + Duration::from_secs(5),
                    request: IpcRequest::Status,
                    reply: reply_tx,
                })
                .await
                .unwrap();
            let IpcResponse::Ok {
                snapshot: Some(snap),
                ..
            } = reply_rx.await.unwrap()
            else {
                panic!("expected status snapshot");
            };
            assert!(snap.peers.is_empty());
            assert!(snap.pending_peers.is_empty());

            let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
            ipc_tx
                .send(IpcCommand {
                    deadline: tokio::time::Instant::now() + Duration::from_secs(5),
                    request: IpcRequest::Shutdown,
                    reply: reply_tx,
                })
                .await
                .unwrap();
            let _ = reply_rx.await;
            let _ = hub.await;
        })
        .await;
}

#[tokio::test]
async fn manual_discovered_connect_prompts_for_code_and_auto_admits_initiator_without_direct_addr()
{
    let dir = tempfile::tempdir().unwrap();
    let cfg_a_path = dir.path().join("a.json");
    let cfg_b_path = dir.path().join("b.json");
    let mut cfg_a = DaemonConfig::load_or_create(&cfg_a_path, Some("MacA")).unwrap();
    cfg_a.pair_code = "111222".into();
    cfg_a.save(&cfg_a_path).unwrap();
    let mut cfg_b = DaemonConfig::load_or_create(&cfg_b_path, Some("MacB")).unwrap();
    cfg_b.pair_code = "222333".into();
    cfg_b.save(&cfg_b_path).unwrap();

    let kp_a = cfg_a.keypair().unwrap();
    let kp_b = cfg_b.keypair().unwrap();
    let info_a = PeerInfo {
        host_id: cfg_a.host_id.clone(),
        host_name: "MacA".into(),
        os: rimless_proto::OsKind::MacOS,
        displays: Vec::new(),
    };
    let info_b = PeerInfo {
        host_id: cfg_b.host_id.clone(),
        host_name: "MacB".into(),
        os: rimless_proto::OsKind::MacOS,
        displays: Vec::new(),
    };

    // Real TCP listener for peer B on loopback, NOT saved in cfg_a.transport.direct_addrs!
    let listener_b = TcpControlListener::bind(
        "127.0.0.1:0",
        kp_b,
        PairingAuth::mesh_code("222333"),
        TcpControlConfig::default(),
    )
    .await
    .unwrap();
    let b_addr = listener_b.local_addr().unwrap();
    let info_b_srv = info_b.clone();
    let server_b = tokio::spawn(async move {
        let mut sessions = Vec::new();
        for _ in 0..2 {
            let sess = rimless_net::accept_peer(&listener_b, info_b_srv.clone())
                .await
                .unwrap();
            sessions.push(sess);
        }
        sessions
    });

    let (session_tx, session_rx) = mpsc::channel(16);
    let (ipc_tx, mut ipc_rx) = mpsc::channel(16);
    let discovered = Arc::new(Mutex::new(HashMap::from([(
        info_b.host_id.clone(),
        DiscoveredPeerRecord {
            protocol_version: Some(rimless_proto::PROTOCOL_VERSION),
            host_id: info_b.host_id.clone(),
            host_name: "MacB".into(),
            os: rimless_proto::OsKind::MacOS,
            addresses: vec![b_addr.ip().to_string()],
            tcp_port: b_addr.port(),
            fullname: format!("rimless-{}", info_b.host_id),
            awdl_service: None,
        },
    )])));
    let dial_ctx = ManualDialContext {
        keypair: kp_a.clone(),
        auth: Arc::new(std::sync::RwLock::new(PairingAuth::mesh_code("111222"))),
        local_info: Arc::new(std::sync::RwLock::new(info_a.clone())),
        session_tx: session_tx.clone(),
        direct_addrs: Arc::new(std::sync::RwLock::new(Vec::new())),
        cli_direct_addrs: Vec::new(),
        pair_code_mismatch: Arc::new(Mutex::new(HashSet::new())),
        feedback: ManualDialFeedback::default(),
        awdl_enabled: Arc::new(AtomicBool::new(false)),
        awdl_generation: Arc::new(AtomicU64::new(0)),
        discovery: DiscoveryControl::new(HashSet::new(), false),
    };

    let hub_opts = HubOptions {
        config_path: cfg_a_path,
        key_fingerprint: kp_a.fingerprint_hex(),
        daemon_started_at: Instant::now(),
        enable_kvm: false,
        enable_clipboard: false,
        auto_approve: false,
        exit_on_last_disconnect: false,
        default_side: Edge::Right,
        default_align: SeamAlign::Center,
        direction_override: None,
        gesture_mode: GestureMode::Off,
        safety: SafetyConfig::default(),
        auto_release_secs: 0,
        clipboard_poll_interval: Duration::from_millis(500),
    };

    let local = tokio::task::LocalSet::new();
    let b_id = info_b.host_id.clone();
    local
        .run_until(async move {
            let hub = tokio::task::spawn_local(async move {
                run_peer_hub(
                    cfg_a,
                    info_a,
                    hub_opts,
                    Arc::new(Mutex::new(HashSet::new())),
                    session_rx,
                    &mut ipc_rx,
                    Some(dial_ctx),
                    discovered,
                    Arc::new(Mutex::new(HashSet::new())),
                )
                .await
            });

            let call = |req: IpcRequest| {
                let tx = ipc_tx.clone();
                async move {
                    let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
                    tx.send(IpcCommand {
                        deadline: tokio::time::Instant::now() + Duration::from_secs(5),
                        request: req,
                        reply: reply_tx,
                    })
                    .await
                    .unwrap();
                    reply_rx.await.unwrap()
                }
            };

            // 1. Click "Connect" on nearby peer without entering B's code -> must NOT be dropped,
            //    and must report `manual_dial_issue.needs_pair_code == true` with `host_id`.
            assert!(matches!(
                call(IpcRequest::ConnectPeer {
                    addr: String::new(),
                    host_id: Some(b_id.clone()),
                    pair_code: None,
                })
                .await,
                IpcResponse::Ok { .. }
            ));

            let mut prompted = None;
            for _ in 0..40 {
                if let IpcResponse::Ok {
                    snapshot: Some(snap),
                    ..
                } = call(IpcRequest::Status).await
                {
                    if snap
                        .manual_dial_issue
                        .as_ref()
                        .is_some_and(|i| i.needs_pair_code)
                    {
                        prompted = snap.manual_dial_issue;
                        break;
                    }
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            let issue = prompted.expect("expected needs_pair_code prompt for discovered peer");
            assert_eq!(issue.host_id.as_deref(), Some(b_id.as_str()));

            // 2. Submit B's 6-digit code -> initiator must auto-admit into `peers` (no self-approval!)
            assert!(matches!(
                call(IpcRequest::ConnectPeer {
                    addr: String::new(),
                    host_id: Some(b_id.clone()),
                    pair_code: Some("222 333".into()),
                })
                .await,
                IpcResponse::Ok { .. }
            ));

            let mut connected = false;
            for _ in 0..40 {
                if let IpcResponse::Ok {
                    snapshot: Some(snap),
                    ..
                } = call(IpcRequest::Status).await
                {
                    if snap.connected && snap.peers.len() == 1 && snap.pending_peers.is_empty() {
                        connected = true;
                        break;
                    }
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            assert!(
                connected,
                "discovered peer with valid pair code should auto-admit on initiator"
            );

            let _ = call(IpcRequest::Shutdown).await;
            let _ = hub.await;
            let _ = server_b.await;
        })
        .await;
}

#[tokio::test]
async fn pairing_approval_remote_paused_and_immediate_repair_after_revoke() {
    use rimless_net::{accept_peer, connect_peer};

    let dir =
        std::env::temp_dir().join(format!("rimless-pair-pause-revoke-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path_a = dir.join("a.json");
    let path_b = dir.join("b.json");

    let mut cfg_a = DaemonConfig::load_or_create(&path_a, Some("MacA")).unwrap();
    cfg_a.pair_code = "111222".into();
    cfg_a.save(&path_a).unwrap();
    let kp_a = cfg_a.keypair().unwrap();

    let mut cfg_b = DaemonConfig::load_or_create(&path_b, Some("MacB")).unwrap();
    cfg_b.pair_code = "333444".into();
    cfg_b.save(&path_b).unwrap();
    let kp_b = cfg_b.keypair().unwrap();

    let make_disp = |id: &str| rimless_proto::DisplayDescriptor {
        display_id: id.into(),
        name: id.into(),
        primary: true,
        logical_rect: rimless_proto::LogicalRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        },
        dpi_scale: 1.0,
        physical_mm: rimless_proto::PhysicalSizeMm {
            width_mm: 520.0,
            height_mm: 290.0,
        },
    };
    let info_a = PeerInfo {
        host_id: cfg_a.host_id.clone(),
        host_name: cfg_a.host_name.clone(),
        os: rimless_proto::OsKind::MacOS,
        displays: vec![make_disp("a-disp")],
    };
    let info_b = PeerInfo {
        host_id: cfg_b.host_id.clone(),
        host_name: cfg_b.host_name.clone(),
        os: rimless_proto::OsKind::MacOS,
        displays: vec![make_disp("b-disp")],
    };

    let make_opts = |path: PathBuf| HubOptions {
        config_path: path,
        key_fingerprint: "test-fp".into(),
        daemon_started_at: Instant::now(),
        enable_kvm: false,
        enable_clipboard: false,
        auto_approve: false,
        exit_on_last_disconnect: false,
        default_side: Edge::Right,
        default_align: SeamAlign::Center,
        direction_override: None,
        gesture_mode: GestureMode::Off,
        safety: SafetyConfig::default(),
        auto_release_secs: 0,
        clipboard_poll_interval: Duration::from_millis(500),
    };

    let (sess_tx_a, sess_rx_a) = mpsc::channel::<IncomingSession>(16);
    let (sess_tx_b, sess_rx_b) = mpsc::channel::<IncomingSession>(16);
    let (ipc_tx_a, mut ipc_rx_a) = mpsc::channel::<IpcCommand>(32);
    let (ipc_tx_b, mut ipc_rx_b) = mpsc::channel::<IpcCommand>(32);

    let listener_b = TcpControlListener::bind(
        "127.0.0.1:0",
        kp_b.clone(),
        PairingAuth::mesh_code("333444"),
        TcpControlConfig {
            handshake_timeout: Duration::from_secs(4),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let b_sock = listener_b.local_addr().unwrap();
    let b_addr = b_sock.to_string();
    let b_id = info_b.host_id.clone();
    let a_id = info_a.host_id.clone();

    let disc_a = Arc::new(Mutex::new(HashMap::from([(
        b_id.clone(),
        DiscoveredPeerRecord {
            protocol_version: Some(rimless_proto::PROTOCOL_VERSION),
            host_id: b_id.clone(),
            host_name: info_b.host_name.clone(),
            os: info_b.os,
            addresses: vec!["127.0.0.1".into()],
            tcp_port: b_sock.port(),
            fullname: format!("rimless-{b_id}._rimless._tcp.local."),
            awdl_service: None,
        },
    )])));
    let disc_b = Arc::new(Mutex::new(HashMap::new()));

    let local = tokio::task::LocalSet::new();
    local
        .run_until(async move {
            let hub_a = tokio::task::spawn_local(async move {
                run_peer_hub(
                    cfg_a,
                    info_a.clone(),
                    make_opts(path_a),
                    Arc::new(Mutex::new(HashSet::new())),
                    sess_rx_a,
                    &mut ipc_rx_a,
                    None,
                    disc_a,
                    Arc::new(Mutex::new(HashSet::new())),
                )
                .await
            });
            let hub_b = tokio::task::spawn_local(async move {
                run_peer_hub(
                    cfg_b,
                    info_b.clone(),
                    make_opts(path_b),
                    Arc::new(Mutex::new(HashSet::new())),
                    sess_rx_b,
                    &mut ipc_rx_b,
                    None,
                    disc_b,
                    Arc::new(Mutex::new(HashSet::new())),
                )
                .await
            });

            let call = |tx: mpsc::Sender<IpcCommand>, req: IpcRequest| async move {
                let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
                tx.send(IpcCommand {
                    deadline: tokio::time::Instant::now() + Duration::from_secs(5),
                    request: req,
                    reply: reply_tx,
                })
                .await
                .unwrap();
                reply_rx.await.unwrap()
            };

            async fn dial_once(
                b_addr: String,
                kp_a: StaticKeypair,
                info_a: PeerInfo,
                info_b: PeerInfo,
                sess_tx_a: mpsc::Sender<IncomingSession>,
                sess_tx_b: mpsc::Sender<IncomingSession>,
                listener: &TcpControlListener,
            ) {
                let auth = PairingAuth::mesh_code("333444");
                let dial_cfg = TcpControlConfig {
                    handshake_timeout: Duration::from_secs(4),
                    ..Default::default()
                };
                let (res_b, res_a) = tokio::join!(
                    accept_peer(listener, info_b),
                    connect_peer(&b_addr, &kp_a, &auth, &dial_cfg, info_a),
                );
                let feedback = ManualDialFeedback::default();
                let attempt = feedback.begin("MacB");
                sess_tx_b
                    .send(IncomingSession::inbound(res_b.unwrap()))
                    .await
                    .unwrap();
                sess_tx_a
                    .send(IncomingSession::manual_discovered_outbound(
                        res_a.unwrap(),
                        Some("333444".into()),
                        "MacB".into(),
                        attempt,
                    ))
                    .await
                    .unwrap();
            }

            let info_a_dial = PeerInfo {
                host_id: a_id.clone(),
                host_name: "MacA".into(),
                os: rimless_proto::OsKind::MacOS,
                displays: vec![make_disp("a-disp")],
            };
            let info_b_dial = PeerInfo {
                host_id: b_id.clone(),
                host_name: "MacB".into(),
                os: rimless_proto::OsKind::MacOS,
                displays: vec![make_disp("b-disp")],
            };

            // 1. First pairing: A enters B's code -> A shows `awaiting_approval = true`, B has A in `pending_peers`.
            dial_once(
                b_addr.clone(),
                kp_a.clone(),
                info_a_dial.clone(),
                info_b_dial.clone(),
                sess_tx_a.clone(),
                sess_tx_b.clone(),
                &listener_b,
            )
            .await;

            let mut saw_awaiting = false;
            let mut saw_pending = false;
            for _ in 0..40 {
                if let IpcResponse::Ok {
                    snapshot: Some(sa), ..
                } = call(ipc_tx_a.clone(), IpcRequest::Status).await
                {
                    saw_awaiting = sa
                        .peers
                        .iter()
                        .any(|p| p.host_id == b_id && p.awaiting_approval);
                }
                if let IpcResponse::Ok {
                    snapshot: Some(sb), ..
                } = call(ipc_tx_b.clone(), IpcRequest::Status).await
                {
                    saw_pending = sb.pending_peers.iter().any(|p| p.host_id == a_id);
                }
                if saw_awaiting && saw_pending {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            assert!(
                saw_awaiting,
                "initiator must show awaiting_approval before responder approves"
            );
            assert!(
                saw_pending,
                "responder must surface pending peer with SAS code"
            );

            // 2. Responder approves -> initiator clears `awaiting_approval` via `PairingApproved`.
            assert!(matches!(
                call(
                    ipc_tx_b.clone(),
                    IpcRequest::ApprovePeer {
                        host_id: Some(a_id.clone())
                    }
                )
                .await,
                IpcResponse::Ok { .. }
            ));
            let mut cleared = false;
            for _ in 0..40 {
                if let IpcResponse::Ok {
                    snapshot: Some(sa), ..
                } = call(ipc_tx_a.clone(), IpcRequest::Status).await
                {
                    if sa
                        .peers
                        .iter()
                        .any(|p| p.host_id == b_id && !p.awaiting_approval)
                    {
                        cleared = true;
                        break;
                    }
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            assert!(
                cleared,
                "initiator should exit awaiting_approval once responder approves"
            );

            // 3. Responder pauses peer A -> A shows `presence == "remote_paused"` instead of `"available"`.
            assert!(matches!(
                call(
                    ipc_tx_b.clone(),
                    IpcRequest::SetPeerDisabled {
                        host_id: a_id.clone(),
                        disabled: true,
                    }
                )
                .await,
                IpcResponse::Ok { .. }
            ));
            let mut saw_remote_paused = false;
            for _ in 0..40 {
                if let IpcResponse::Ok {
                    snapshot: Some(sa), ..
                } = call(ipc_tx_a.clone(), IpcRequest::Status).await
                {
                    if sa.known_peers.iter().any(|k| {
                        k.host_id == b_id && k.presence == "remote_paused" && k.remote_paused
                    }) {
                        saw_remote_paused = true;
                        break;
                    }
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            assert!(
                saw_remote_paused,
                "remote peer must display remote_paused when paused by peer"
            );

            // 3b. Even if A's background dialer accidentally reconnects while B is still paused,
            //     B replies with PeerPaused and A MUST stay `remote_paused` (never flip back to `available`).
            dial_once(
                b_addr.clone(),
                kp_a.clone(),
                info_a_dial.clone(),
                info_b_dial.clone(),
                sess_tx_a.clone(),
                sess_tx_b.clone(),
                &listener_b,
            )
            .await;
            tokio::time::sleep(Duration::from_millis(120)).await;
            if let IpcResponse::Ok {
                snapshot: Some(sa), ..
            } = call(ipc_tx_a.clone(), IpcRequest::Status).await
            {
                assert!(
                    sa.known_peers.iter().any(|k| {
                        k.host_id == b_id && k.presence == "remote_paused" && k.remote_paused
                    }),
                    "outbound reconnect while remote peer is paused must keep remote_paused state"
                );
            }

            // 3c. B resumes -> reconnects -> B unilaterally revokes A while connected -> A ALSO clears trust!
            assert!(matches!(
                call(
                    ipc_tx_b.clone(),
                    IpcRequest::SetPeerDisabled {
                        host_id: a_id.clone(),
                        disabled: false,
                    }
                )
                .await,
                IpcResponse::Ok { .. }
            ));
            dial_once(
                b_addr.clone(),
                kp_a.clone(),
                info_a_dial.clone(),
                info_b_dial.clone(),
                sess_tx_a.clone(),
                sess_tx_b.clone(),
                &listener_b,
            )
            .await;
            let mut reconnected = false;
            for _ in 0..40 {
                if let IpcResponse::Ok {
                    snapshot: Some(sa), ..
                } = call(ipc_tx_a.clone(), IpcRequest::Status).await
                {
                    if sa
                        .peers
                        .iter()
                        .any(|p| p.host_id == b_id && !p.remote_paused)
                    {
                        reconnected = true;
                        break;
                    }
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            assert!(reconnected, "resumed peer should reconnect cleanly");

            // 4. Unilateral revoke on B while connected must clear trust on A too, and immediate
            //    re-pair with B's code MUST NOT hit a 60s cooldown!
            assert!(matches!(
                call(
                    ipc_tx_b.clone(),
                    IpcRequest::RevokePeer {
                        host_id: a_id.clone()
                    }
                )
                .await,
                IpcResponse::Ok { .. }
            ));
            let mut a_untrusted = false;
            for _ in 0..40 {
                if let IpcResponse::Ok {
                    snapshot: Some(sa), ..
                } = call(ipc_tx_a.clone(), IpcRequest::Status).await
                {
                    if sa.peers.is_empty()
                        && sa
                            .known_peers
                            .iter()
                            .any(|k| k.host_id == b_id && !k.trusted && k.presence == "available")
                    {
                        a_untrusted = true;
                        break;
                    }
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            assert!(
                a_untrusted,
                "unilateral revoke while online must clear trust on the connected peer too"
            );

            dial_once(
                b_addr,
                kp_a,
                info_a_dial,
                info_b_dial,
                sess_tx_a,
                sess_tx_b,
                &listener_b,
            )
            .await;

            let mut repaired_pending = false;
            for _ in 0..40 {
                if let IpcResponse::Ok {
                    snapshot: Some(sb), ..
                } = call(ipc_tx_b.clone(), IpcRequest::Status).await
                {
                    if sb.pending_peers.iter().any(|p| p.host_id == a_id) {
                        repaired_pending = true;
                        break;
                    }
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            assert!(
                repaired_pending,
                "revoking a peer must not silently drop an immediate re-pairing attempt"
            );

            let _ = call(ipc_tx_a, IpcRequest::Shutdown).await;
            let _ = call(ipc_tx_b, IpcRequest::Shutdown).await;
            let _ = hub_a.await;
            let _ = hub_b.await;
        })
        .await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn recent_clipboard_guard_suppresses_third_party_echoes_within_window() {
    let mut guard = RecentClipboardGuard::default();
    let d1 = ClipboardHistoryStore::digest_text("synced-from-remote");
    let d2 = ClipboardHistoryStore::digest_text("different-local-copy");
    let t0 = Instant::now();

    // Remote write suppresses both Rimless's own OS write and a delayed third-party rewrite (e.g. WeType).
    guard.mark_suppressed_at(d1, t0);
    assert_eq!(
        guard.observe_local_at(d1, t0 + Duration::from_millis(120)),
        ClipboardObservation::SuppressAll
    );
    assert_eq!(
        guard.observe_local_at(d1, t0 + Duration::from_secs(2)),
        ClipboardObservation::SuppressAll
    );
    // After the 5s window expires, a genuine copy of the same text is recorded again.
    assert_eq!(
        guard.observe_local_at(d1, t0 + Duration::from_secs(6)),
        ClipboardObservation::RecordAndBroadcast
    );
    // Immediate third-party rewrite of that local copy within 3s does not bump copy_count.
    assert_eq!(
        guard.observe_local_at(d1, t0 + Duration::from_secs(7)),
        ClipboardObservation::SkipHistoryOnly
    );
    // A different copy is always recorded immediately without waiting for any window.
    guard.mark_suppressed_at(d1, t0 + Duration::from_secs(10));
    assert_eq!(
        guard.observe_local_at(d2, t0 + Duration::from_secs(10) + Duration::from_millis(50)),
        ClipboardObservation::RecordAndBroadcast
    );
}

#[test]
fn ephemeral_cache_paths_are_app_agnostic_and_preserve_user_files() {
    // Generic OS cache/temp locations match regardless of third-party app name.
    assert!(is_ephemeral_cache_path(Path::new(
        r"C:\Users\Cheng\AppData\LocalLow\AnyVendor\AnyApp\ClipboardTmp\1798869352369_d.png"
    )));
    assert!(is_ephemeral_cache_path(Path::new(
        r"C:\Users\Cheng\AppData\Local\Temp\shot_01.png"
    )));
    assert!(is_ephemeral_cache_path(Path::new(
        "/Users/cheng/Library/Caches/com.example.tool/capture.png"
    )));
    assert!(is_ephemeral_cache_path(Path::new(
        "/var/folders/ab/cd/T/clipboard.png"
    )));
    assert!(is_ephemeral_cache_path(Path::new(
        "/Users/cheng/.config/rimless/clipboard-history/blobs/abc.png"
    )));
    assert!(is_ephemeral_cache_path(Path::new(
        r"C:\Users\Cheng\AppData\Roaming\rimless\context-grabs\grab-mac-1.png"
    )));
    // Genuine user files (even when the filename contains `temp` or `cache`) are preserved.
    assert!(!is_ephemeral_cache_path(Path::new(
        r"C:\Users\Cheng\Desktop\temp_screenshot.png"
    )));
    assert!(!is_ephemeral_cache_path(Path::new(
        "/Users/cheng/Downloads/cache_diagram.png"
    )));
    assert!(!is_ephemeral_cache_path(Path::new(
        "/Users/cheng/Documents/report.pdf"
    )));
}

#[test]
fn recent_clipboard_guard_detects_cross_format_image_echoes() {
    let mut guard = RecentClipboardGuard::default();
    let img_digest = ClipboardHistoryStore::digest_image_png(b"\x89PNG\r\n\x1a\nfake-png");
    let other_digest = ClipboardHistoryStore::digest_image_png(b"\x89PNG\r\n\x1a\nother-png");
    let t0 = Instant::now();

    // Local image copy is recognized as a recent echo within 3s even when re-published as CF_HDROP.
    assert_eq!(
        guard.observe_local_at(img_digest, t0),
        ClipboardObservation::RecordAndBroadcast
    );
    assert!(guard.is_recent_echo_at(img_digest, t0 + Duration::from_secs(2)));
    assert!(!guard.is_recent_echo_at(other_digest, t0 + Duration::from_secs(2)));
    assert!(!guard.is_recent_echo_at(img_digest, t0 + Duration::from_secs(4)));

    // Remote/grabbed image is recognized as a recent echo for 5s.
    guard.mark_suppressed_at(img_digest, t0 + Duration::from_secs(10));
    assert!(guard.is_recent_echo_at(img_digest, t0 + Duration::from_secs(14)));
    assert!(!guard.is_recent_echo_at(img_digest, t0 + Duration::from_secs(16)));
}
