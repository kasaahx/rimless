use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub use rimless_pipeline::{GestureRuleConfig, KeyRuleConfig, ScrollProfile};
use rimless_proto::{ContextScope, LogicalRect, OsKind};
pub use rimless_topology::{CanvasPointMm, DisplayNode};
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot};

pub use crate::clipboard_history::{
    ClipboardEntryDetail, ClipboardEntryKind, ClipboardEntrySummary,
};
#[cfg(not(windows))]
use crate::config::DaemonConfig;
use crate::config::{
    ClipboardHistoryConfig, ClipboardMode, CrossingModifier, GestureMode, HotkeysConfig,
    PeerDirection, PeerInputOverride, UiPrefs,
};

/// Summary of a connected remote peer exposed over local IPC (supports 1..N mesh peers).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RemotePeerSummary {
    pub host_id: String,
    pub host_name: String,
    pub os: OsKind,
    pub sas_code: String,
    pub transport: String,
    pub interface_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_addr: Option<String>,
    pub direction: PeerDirection,
    #[serde(default)]
    pub has_input_override: bool,
    #[serde(default)]
    pub awaiting_approval: bool,
    #[serde(default)]
    pub remote_paused: bool,
    #[serde(default)]
    pub protocol_version: u16,
    #[serde(default)]
    pub supports_context_pull: bool,
    pub last_heartbeat_rtt_us: Option<u64>,
    pub udp_datagrams_sent: u64,
    pub udp_datagrams_received: u64,
    pub udp_replay_drops: u64,
    pub udp_auth_failures: u64,
}

/// A peer currently visible on LAN mDNS or macOS AWDL discovery.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredPeerRecord {
    pub protocol_version: Option<u16>,
    pub host_id: String,
    pub host_name: String,
    pub os: OsKind,
    pub addresses: Vec<String>,
    pub tcp_port: u16,
    /// mDNS fullname or AWDL service name used to match later removal events.
    #[serde(default)]
    pub fullname: String,
    /// Active macOS AWDL Bonjour service name when also discovered over P2P AWDL.
    #[serde(default, skip_serializing)]
    pub awdl_service: Option<String>,
}

/// Returns `true` when a discovery-removal `fullname` refers to this cached peer.
pub fn discovery_removal_matches(peer_fullname: &str, peer_host_id: &str, removed: &str) -> bool {
    if !peer_fullname.is_empty() && peer_fullname == removed {
        return true;
    }
    let removed_instance = removed.split('.').next().unwrap_or(removed);
    removed_instance == peer_host_id
        || removed_instance == format!("rimless-{peer_host_id}")
        || removed_instance.strip_prefix("rimless-") == Some(peer_host_id)
}

/// Presence of a nearby, connecting, pending, connected, or remembered offline peer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KnownPeerSummary {
    #[serde(default)]
    pub protocol_version: Option<u16>,
    pub host_id: String,
    pub host_name: String,
    pub os: OsKind,
    /// `incompatible`, `connected`, `pending`, `connecting`, `available`, `paused`, `remote_paused`, or `offline`.
    pub presence: String,
    pub trusted: bool,
    #[serde(default)]
    pub disabled: bool,
    #[serde(default)]
    pub remote_paused: bool,
    #[serde(default)]
    pub last_addr: Option<String>,
    #[serde(default)]
    pub awdl_available: bool,
    #[serde(default)]
    pub key_changed: bool,
}

/// Summary of a newly-authenticated peer awaiting explicit local user approval before it is
/// allowed into the KVM mesh (prevents brute-forcing the 6-digit pairing code over LAN).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PendingPeerSummary {
    pub host_id: String,
    pub host_name: String,
    pub os: OsKind,
    pub sas_code: String,
    pub fingerprint: String,
    pub transport: String,
    pub remote_addr: String,
    pub key_changed: bool,
    pub waiting_secs: u64,
}

fn default_repeat_one() -> u32 {
    1
}

/// Single structured log record retained in the daemon's in-memory ring buffer for UI inspection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LogEntrySummary {
    pub seq: u64,
    pub timestamp_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_timestamp_ms: Option<u64>,
    pub level: String,
    pub target: String,
    #[serde(default)]
    pub category: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer_id: Option<String>,
    #[serde(default = "default_repeat_one")]
    pub repeat_count: u32,
    pub message: String,
}

/// Opt-in, time-window aggregated input telemetry entry for live visualization & activity inspection.
/// High-frequency mouse move and scroll events are coalesced in 250ms buckets with exact counts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InputActivitySummary {
    pub seq: u64,
    pub timestamp_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_timestamp_ms: Option<u64>,
    /// `mouse_move`, `scroll`, `mouse_button`, `key`, `gesture`, or `crossing`.
    pub kind: String,
    /// `local`, `outgoing`, or `incoming`.
    pub direction: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer_host_id: Option<String>,
    #[serde(default = "default_repeat_one")]
    pub count: u32,
    #[serde(default)]
    pub dx: f32,
    #[serde(default)]
    pub dy: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_key: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mapped_keys: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foreground_app: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Progress and completion summary for an encrypted cross-machine file transfer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileTransferSummary {
    pub transfer_id: u64,
    pub peer_host_id: String,
    pub file_name: String,
    pub direction: String,
    pub transferred_bytes: u64,
    pub total_bytes: u64,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saved_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ManualDialIssue {
    pub address: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_id: Option<String>,
    pub remote_version: Option<u16>,
    #[serde(default)]
    pub needs_pair_code: bool,
}

/// Structured result returned by [`IpcRequest::PullRemoteContext`] (`rimless grab --json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContextPullResult {
    pub peer_host_id: String,
    pub peer_host_name: String,
    pub peer_os: OsKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logical_rect: Option<LogicalRect>,
    pub dpi_scale: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime: Option<String>,
    pub byte_size: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_dims: Option<(u32, u32)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved_path: Option<String>,
    pub copied_to_clipboard: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clipboard_entry_id: Option<u64>,
}

/// Live snapshot of the running `rimless-daemon` returned by `IpcRequest::Status`.
///
/// Designed as the stable contract consumed by CLI commands (`rimless status`),
/// Raycast/automation scripts, and the Phase 3 Tauri v2 tray & N-host 2D millimeter canvas.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DaemonStatusSnapshot {
    /// Absent on older daemons where --no-kvm could still warp a real cursor.
    #[serde(default)]
    pub kvm_enabled: Option<bool>,
    #[serde(default)]
    pub manual_dial_issue: Option<ManualDialIssue>,
    #[serde(default)]
    pub protocol_version: Option<u16>,
    pub version: String,
    pub host_id: String,
    pub host_name: String,
    pub os: OsKind,
    pub fingerprint: String,
    pub accessibility_trusted: bool,
    #[serde(default)]
    pub input_monitoring_trusted: bool,
    #[serde(default)]
    pub screen_capture_trusted: bool,
    #[serde(default)]
    pub capture_active: bool,
    #[serde(default)]
    pub secure_input_active: bool,
    #[serde(default)]
    pub elevated: bool,
    pub connected: bool,
    /// All currently connected peers in the P2P mesh (empty when idle).
    pub peers: Vec<RemotePeerSummary>,
    /// Authenticated peers awaiting explicit local user approval before joining the mesh.
    #[serde(default)]
    pub pending_peers: Vec<PendingPeerSummary>,
    /// Nearby, connecting, pending, connected, and remembered offline computers.
    #[serde(default)]
    pub known_peers: Vec<KnownPeerSummary>,
    /// Remembered screens from paired computers that are currently offline.
    #[serde(default)]
    pub offline_displays: Vec<DisplayNode>,
    /// `true` when the current canvas reused a previously saved arrangement.
    #[serde(default)]
    pub layout_restored: bool,
    /// Convenience alias for the active/primary peer (kept for single-peer display).
    pub remote_peer: Option<RemotePeerSummary>,
    pub active_target_host_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_source_host_id: Option<String>,
    pub transport: Option<String>,
    pub interface_name: Option<String>,
    pub control_state: String,
    pub cursor_locked: bool,
    #[serde(default)]
    pub paused: bool,
    #[serde(default)]
    pub auto_file_peers: Vec<String>,
    #[serde(default)]
    pub auto_accept_file_peers: Vec<String>,
    /// Peer `host_id`s explicitly authorized to pull on-demand single-frame window context from this host.
    #[serde(default)]
    pub context_pull_peers: Vec<String>,
    #[serde(default)]
    pub pending_incoming_files: Vec<FileTransferSummary>,
    pub gesture_mode: GestureMode,
    #[serde(default)]
    pub ui: UiPrefs,
    pub edge_push_px: f32,
    pub normalize_pointer_speed: bool,
    #[serde(default = "crate::config::default_pointer_speed")]
    pub pointer_speed: f32,
    pub last_heartbeat_rtt_us: Option<u64>,
    pub udp_datagrams_sent: u64,
    pub udp_datagrams_received: u64,
    pub udp_replay_drops: u64,
    pub udp_auth_failures: u64,
    pub displays: Vec<DisplayNode>,
    #[serde(default)]
    pub key_rules: KeyRuleConfig,
    #[serde(default)]
    pub gesture_rules: GestureRuleConfig,
    #[serde(default)]
    pub peer_overrides: HashMap<String, PeerInputOverride>,
    #[serde(default)]
    pub peer_directions: HashMap<String, PeerDirection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_foreground_app: Option<String>,
    #[serde(default)]
    pub hotkeys: HotkeysConfig,
    #[serde(default)]
    pub pair_code: String,
    #[serde(default)]
    pub shake_to_recall: bool,
    #[serde(default)]
    pub prevent_fullscreen_crossing: bool,
    #[serde(default)]
    pub fullscreen_active: bool,
    #[serde(default)]
    pub mouse_wheel_scroll: ScrollProfile,
    #[serde(default)]
    pub trackpad_scroll: ScrollProfile,
    #[serde(default)]
    pub manual_peers: Vec<String>,
    #[serde(default)]
    pub dead_corner_mm: f32,
    #[serde(default)]
    pub crossing_modifier: CrossingModifier,
    #[serde(default)]
    pub clipboard_mode: ClipboardMode,
    #[serde(default)]
    pub clipboard_max_mb: u32,
    #[serde(default)]
    pub clipboard_history: ClipboardHistoryConfig,
    #[serde(default)]
    pub sync_lock_keys: bool,
    #[serde(default)]
    pub sync_screen_lock: bool,
    #[serde(default)]
    pub start_minimized: bool,
    #[serde(default)]
    pub file_save_dir: String,
    #[serde(default)]
    pub file_save_dir_custom: bool,
    #[serde(default)]
    pub awdl_enabled: bool,
    #[serde(default)]
    pub recent_transfers: Vec<FileTransferSummary>,
    pub uptime_secs: u64,
}

/// Single display coordinate entry inside [`IpcRequest::SetDisplayOrigins`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DisplayOriginUpdate {
    pub host_id: String,
    pub display_id: String,
    pub origin_mm: CanvasPointMm,
}

/// JSON-RPC request sent by a local UI or CLI client over the daemon's local IPC socket.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "snake_case")]
pub enum IpcRequest {
    /// Query current live daemon status, link health, connected peers, and 2D millimeter canvas.
    Status,
    SetPaused {
        paused: Option<bool>,
    },
    SetFileSharing {
        host_id: Option<String>,
        enabled: bool,
    },
    /// Allow or deny writing incoming files from a trusted peer without a prompt.
    SetIncomingFileSharing {
        host_id: String,
        enabled: bool,
    },
    /// Accept a pending incoming file offer and begin writing it to disk.
    AcceptIncomingFile {
        peer_host_id: String,
        transfer_id: u64,
    },
    /// Decline a pending incoming file offer.
    RejectIncomingFile {
        peer_host_id: String,
        transfer_id: u64,
    },
    /// Instantly switch active input focus (`target_host_id: None` cycles Local -> Peer1 -> ...).
    SwitchHost {
        #[serde(default)]
        target_host_id: Option<String>,
    },
    /// Set or toggle (`locked: None`) Cursor Lock (`Ctrl+Option+L`).
    SetCursorLock {
        locked: Option<bool>,
    },
    /// Atomically batch-update multiple display millimeter origins, save once, and broadcast once.
    SetDisplayOrigins {
        origins: Vec<DisplayOriginUpdate>,
    },
    /// Hot-update gesture forwarding mode (`off`, `multitouch`, `multitouch-dock`).
    SetGestureMode {
        mode: GestureMode,
    },
    /// Hot-update global discrete gesture remappings and persist to config.
    SetGestureRules {
        gesture_rules: GestureRuleConfig,
    },
    /// Hot-update cross-OS modifier & shortcut/IME chord rules and persist to config.
    SetKeyRules {
        key_rules: KeyRuleConfig,
    },
    /// Hot-update per-peer control direction (`bidirectional`, `outgoing-only`, `incoming-only`).
    SetPeerDirection {
        host_id: String,
        direction: PeerDirection,
    },
    /// Hot-update or clear (`input_override: None`) per-peer keymap/scroll/gesture overrides.
    SetPeerInputOverride {
        host_id: String,
        #[serde(default)]
        input_override: Option<PeerInputOverride>,
    },
    /// Set a custom display name for the local device (`host_id: None`) or a trusted peer.
    /// Passing an empty `display_name` restores the default OS hostname.
    SetDeviceName {
        #[serde(default)]
        host_id: Option<String>,
        display_name: String,
    },
    /// Temporarily pause/disable (or resume) a trusted peer without revoking its X25519 trust.
    SetPeerDisabled {
        host_id: String,
        disabled: bool,
    },
    /// Hot-update mouse wheel and trackpad scroll direction/speed profiles and persist to config.
    SetScrollProfiles {
        mouse_wheel: ScrollProfile,
        trackpad: ScrollProfile,
    },
    /// Hot-update crossing ergonomics and safety toggles (Game Mode, Shake-to-Recall, edge resistance,
    /// crossing modifier, dead corner, clipboard policy, lock-key & screen-lock sync).
    SetSafety {
        #[serde(default)]
        edge_push_px: Option<f32>,
        #[serde(default)]
        dead_corner_mm: Option<f32>,
        #[serde(default)]
        crossing_modifier: Option<CrossingModifier>,
        #[serde(default)]
        shake_to_recall: Option<bool>,
        #[serde(default)]
        prevent_fullscreen_crossing: Option<bool>,
        #[serde(default)]
        normalize_pointer_speed: Option<bool>,
        #[serde(default)]
        pointer_speed: Option<f32>,
        #[serde(default)]
        clipboard_mode: Option<ClipboardMode>,
        #[serde(default)]
        clipboard_max_mb: Option<u32>,
        #[serde(default)]
        sync_lock_keys: Option<bool>,
        #[serde(default)]
        sync_screen_lock: Option<bool>,
        #[serde(default)]
        start_minimized: Option<bool>,
        /// Custom directory for received files; pass empty string `""` to reset to default.
        #[serde(default)]
        file_save_dir: Option<String>,
    },
    /// Hot-update desktop UI & tray preferences (`locale`, `theme`, `check_updates`) in `config.json`.
    SetUiPrefs {
        #[serde(default)]
        locale: Option<String>,
        #[serde(default)]
        theme: Option<String>,
        #[serde(default)]
        check_updates: Option<bool>,
    },
    /// Hot-update global switch-host and cursor-lock hotkeys and persist to config.
    SetHotkeys {
        hotkeys: HotkeysConfig,
    },
    /// Update the 6-digit pairing code persisted in `config.json`.
    SetPairCode {
        pair_code: String,
    },
    /// Hot-toggle macOS Apple P2P (AWDL) discovery & listener and persist to `config.json`.
    SetAwdl {
        enabled: bool,
    },
    /// Force a fresh LAN/AWDL peer discovery scan and reset reconnect backoff for offline peers.
    RefreshDiscovery,
    /// Manually dial a peer IP address (`ip` or `ip:port`, defaulting to `:24820`) or a nearby
    /// discovered peer by `host_id` (e.g. macOS AWDL), optionally presenting a one-time remote
    /// `pair_code` when the peer uses a different code.
    ConnectPeer {
        #[serde(default)]
        addr: String,
        #[serde(default)]
        host_id: Option<String>,
        #[serde(default)]
        pair_code: Option<String>,
    },
    /// Remove a previously saved manual peer IP address from `transport.direct_addrs`.
    RemoveDirectAddr {
        addr: String,
    },
    /// Approve one pending pairing request. A missing `host_id` is rejected so a single
    /// click cannot admit every waiting device.
    ApprovePeer {
        #[serde(default)]
        host_id: Option<String>,
    },
    /// Reject and disconnect a pending pairing request.
    RejectPeer {
        host_id: String,
    },
    /// Revoke trust for a previously paired peer and disconnect it if active.
    RevokePeer {
        host_id: String,
    },
    /// Send a local file over the encrypted TCP session to a connected peer (`~/Downloads/Rimless` + clipboard).
    SendFile {
        #[serde(default)]
        target_host_id: Option<String>,
        path: String,
    },
    /// Fetch live structured daemon log entries from the in-memory ring buffer.
    GetLogs {
        #[serde(default)]
        since_seq: u64,
        #[serde(default)]
        limit: usize,
    },
    /// Clear the in-memory daemon log and activity buffers.
    ClearLogs,
    /// Poll opt-in aggregated input telemetry for the live input visualizer / activity log.
    /// Passing `enable_capture: true` keeps lightweight daemon telemetry active for 5s.
    GetInputActivity {
        #[serde(default)]
        since_seq: u64,
        #[serde(default)]
        limit: usize,
        #[serde(default)]
        enable_capture: bool,
    },
    /// Export a sanitized JSON diagnostics report (no private keys) for troubleshooting.
    ExportDiagnostics,
    /// Reset all display millimeter origins to clean default side-snapped positions and sync peers.
    ResetLayout,
    /// Query persistent local + cross-machine clipboard history with optional fuzzy search & filters.
    GetClipboardHistory {
        #[serde(default)]
        query: Option<String>,
        #[serde(default)]
        kind: Option<String>,
        #[serde(default)]
        source_host_id: Option<String>,
        #[serde(default)]
        pinned_only: bool,
        #[serde(default)]
        limit: usize,
    },
    /// Fetch full text & metadata for a single clipboard history entry by `id`.
    GetClipboardEntry {
        id: u64,
    },
    /// Write a clipboard history entry back to the OS clipboard and optionally trigger `Cmd+V` / `Ctrl+V`.
    PasteClipboardEntry {
        id: u64,
        #[serde(default)]
        plain_text_only: bool,
        #[serde(default)]
        trigger_paste: Option<bool>,
    },
    /// Pin, unpin, or toggle (`pinned: None`) a clipboard history entry.
    PinClipboardEntry {
        id: u64,
        #[serde(default)]
        pinned: Option<bool>,
    },
    /// Delete a single clipboard history entry by `id`.
    DeleteClipboardEntry {
        id: u64,
    },
    /// Clear clipboard history (`include_pinned: false` preserves pinned items).
    ClearClipboardHistory {
        #[serde(default)]
        include_pinned: bool,
    },
    /// Update persistent clipboard history settings and persist to `config.json`.
    SetClipboardHistoryConfig {
        config: ClipboardHistoryConfig,
    },
    /// Enable or disable on-demand remote window/display context pulls from a trusted peer.
    SetContextPullPermission {
        host_id: String,
        enabled: bool,
    },
    /// Request an on-demand foreground window/display metadata or single-frame PNG pull from a
    /// connected peer over encrypted TCP, optionally saving it to disk and copying to local clipboard.
    PullRemoteContext {
        #[serde(default)]
        target_host_id: Option<String>,
        scope: ContextScope,
        #[serde(default)]
        max_width: Option<u32>,
        #[serde(default)]
        copy_to_clipboard: bool,
        #[serde(default)]
        save_path: Option<String>,
    },
    /// Gracefully shut down the running daemon.
    Shutdown,
}

/// JSON-RPC response returned by the running daemon.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum IpcResponse {
    Ok {
        #[serde(skip_serializing_if = "Option::is_none")]
        snapshot: Option<Box<DaemonStatusSnapshot>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        message: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        logs: Option<Vec<LogEntrySummary>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        activity: Option<Vec<InputActivitySummary>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        diagnostics: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        clipboard_history: Option<Vec<ClipboardEntrySummary>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        clipboard_entry: Option<Box<ClipboardEntryDetail>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context_pull: Option<Box<ContextPullResult>>,
    },
    Error {
        message: String,
    },
}

impl IpcResponse {
    pub fn ok(snapshot: Option<Box<DaemonStatusSnapshot>>, message: Option<String>) -> Self {
        Self::Ok {
            snapshot,
            message,
            logs: None,
            activity: None,
            diagnostics: None,
            clipboard_history: None,
            clipboard_entry: None,
            context_pull: None,
        }
    }
}

/// In-process command envelope forwarded from [`IpcServer`] into the daemon session loop.
pub struct IpcCommand {
    pub deadline: tokio::time::Instant,
    pub request: IpcRequest,
    pub reply: oneshot::Sender<IpcResponse>,
}

/// Default local IPC endpoint path (`~/.config/rimless/rimless.sock` on Unix,
/// `\\.\pipe\rimless-ipc` on Windows).
pub fn default_socket_path() -> PathBuf {
    #[cfg(windows)]
    {
        PathBuf::from(r"\\.\pipe\rimless-ipc")
    }
    #[cfg(not(windows))]
    {
        DaemonConfig::default_path()
            .parent()
            .map(|p| p.join("rimless.sock"))
            .unwrap_or_else(|| PathBuf::from("rimless.sock"))
    }
}

/// Sends a lightweight one-line wake command (e.g. `"FOCUS"` or `"CLIPBOARD"`) to the
/// running `rimless-desktop` single-instance socket/named pipe.
pub fn notify_desktop_ui(socket_path: &Path, command: &str) -> bool {
    let payload = format!("{command}\n");
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::net::UnixStream;
        let ui_sock = socket_path
            .parent()
            .map(|p| p.join("desktop-ui.sock"))
            .unwrap_or_else(|| PathBuf::from("desktop-ui.sock"));
        if let Ok(mut stream) = UnixStream::connect(&ui_sock) {
            let _ = stream.set_write_timeout(Some(Duration::from_millis(250)));
            return stream.write_all(payload.as_bytes()).is_ok();
        }
        false
    }
    #[cfg(windows)]
    {
        use std::fs::OpenOptions;
        use std::io::Write;
        let _ = socket_path;
        let user = std::env::var("USERNAME")
            .unwrap_or_else(|_| "user".into())
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect::<String>();
        let pipe_name = format!(r"\\.\pipe\rimless-desktop-ui-{user}");
        if let Ok(mut pipe) = OpenOptions::new().write(true).open(&pipe_name) {
            return pipe.write_all(payload.as_bytes()).is_ok();
        }
        false
    }
}

/// Local IPC server handle. Automatically removes Unix socket file (only if it still points
/// to this server's own inode, preventing a dying daemon from unlinking a restarted daemon's
/// socket) and aborts the listener on Drop.
pub struct IpcServer {
    #[allow(dead_code)]
    socket_path: PathBuf,
    #[cfg(unix)]
    socket_inode: Option<(u64, u64)>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for IpcServer {
    fn drop(&mut self) {
        self.task.abort();
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let same_inode = self.socket_inode.is_none_or(|(dev, ino)| {
                std::fs::symlink_metadata(&self.socket_path)
                    .map(|m| m.dev() == dev && m.ino() == ino)
                    .unwrap_or(false)
            });
            if same_inode {
                let _ = std::fs::remove_file(&self.socket_path);
            }
        }
    }
}

const IPC_BUDGET_MS: u64 = 1800;
const IPC_CONTEXT_PULL_BUDGET_MS: u64 = 10_000;

fn request_budget_ms(req: &IpcRequest) -> u64 {
    match req {
        IpcRequest::PullRemoteContext { .. } => IPC_CONTEXT_PULL_BUDGET_MS,
        _ => IPC_BUDGET_MS,
    }
}

fn unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

// Include time spent waiting in the OS socket/pipe backlog. Older clients
// without a deadline still get a bounded budget upon receipt.
fn encode_request(req: &IpcRequest) -> std::io::Result<String> {
    let mut value = serde_json::to_value(req).map_err(std::io::Error::other)?;
    value["deadline_ms"] = serde_json::Value::from(unix_ms() + request_budget_ms(req));
    Ok(value.to_string())
}

async fn handle_ipc_line(line: &str, tx: &mpsc::Sender<IpcCommand>) -> IpcResponse {
    let Ok(mut value) = serde_json::from_str::<serde_json::Value>(line) else {
        return IpcResponse::Error {
            message: "invalid IPC request JSON".into(),
        };
    };
    let max_budget = if value.get("cmd").and_then(|v| v.as_str()) == Some("pull_remote_context") {
        IPC_CONTEXT_PULL_BUDGET_MS
    } else {
        IPC_BUDGET_MS
    };
    let budget = value
        .as_object_mut()
        .and_then(|map| map.remove("deadline_ms"))
        .and_then(|d| d.as_u64())
        .map_or(max_budget, |d| d.saturating_sub(unix_ms()).min(max_budget));
    if budget == 0 {
        return IpcResponse::Error {
            message: "expired IPC request".into(),
        };
    }
    match serde_json::from_value::<IpcRequest>(value) {
        Ok(request) => {
            let (reply_tx, reply_rx) = oneshot::channel();
            let deadline = tokio::time::Instant::now() + Duration::from_millis(budget);
            let command = IpcCommand {
                request,
                reply: reply_tx,
                deadline,
            };
            match tokio::time::timeout_at(deadline, tx.send(command)).await {
                Ok(Ok(())) => tokio::time::timeout_at(deadline, reply_rx)
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .unwrap_or_else(|| IpcResponse::Error {
                        message: "daemon reply timed out; check state before retrying".into(),
                    }),
                _ => IpcResponse::Error {
                    message: "daemon queue unavailable".into(),
                },
            }
        }
        Err(err) => IpcResponse::Error {
            message: format!("invalid IPC request JSON: {err}"),
        },
    }
}

#[cfg(unix)]
impl IpcServer {
    /// Binds a Unix Domain Socket at `socket_path` and forwards incoming JSON-RPC commands
    /// to `cmd_tx`.
    pub fn bind(socket_path: PathBuf, cmd_tx: mpsc::Sender<IpcCommand>) -> std::io::Result<Self> {
        use tokio::net::UnixListener;

        if let Some(parent) = socket_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let listener = match UnixListener::bind(&socket_path) {
            Err(err) if err.kind() == std::io::ErrorKind::AddrInUse => {
                use std::os::unix::fs::FileTypeExt;
                if !std::fs::symlink_metadata(&socket_path)?
                    .file_type()
                    .is_socket()
                {
                    return Err(err);
                }
                // A second launcher must not unlink the active daemon's socket.
                match std::os::unix::net::UnixStream::connect(&socket_path) {
                    Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
                        std::fs::remove_file(&socket_path)?;
                        UnixListener::bind(&socket_path)?
                    }
                    _ => return Err(err),
                }
            }
            result => result?,
        };
        let socket_inode = {
            use std::os::unix::fs::{MetadataExt, PermissionsExt};
            let _ = std::fs::set_permissions(&socket_path, std::fs::Permissions::from_mode(0o600));
            std::fs::symlink_metadata(&socket_path)
                .ok()
                .map(|m| (m.dev(), m.ino()))
        };
        let task = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let tx = cmd_tx.clone();
                tokio::spawn(serve_ipc_stream(stream, tx));
            }
        });

        Ok(Self {
            socket_path,
            socket_inode,
            task,
        })
    }
}

async fn serve_ipc_stream<S>(stream: S, tx: mpsc::Sender<IpcCommand>)
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let (read_half, mut write_half) = tokio::io::split(stream);
    let mut reader = BufReader::new(read_half);
    let mut line = String::new();
    if !matches!(
        tokio::time::timeout(Duration::from_secs(2), reader.read_line(&mut line)).await,
        Ok(Ok(n)) if n > 0
    ) {
        return;
    }
    let response = handle_ipc_line(&line, &tx).await;
    if let Ok(mut encoded) = serde_json::to_string(&response) {
        encoded.push('\n');
        let _ = write_half.write_all(encoded.as_bytes()).await;
        let _ = write_half.flush().await;
    }
}

async fn roundtrip_ipc_stream<S>(stream: S, req: &IpcRequest) -> std::io::Result<IpcResponse>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let (read_half, mut write_half) = tokio::io::split(stream);
    let mut encoded = encode_request(req)?;
    encoded.push('\n');
    tokio::time::timeout(Duration::from_secs(2), async {
        write_half.write_all(encoded.as_bytes()).await?;
        write_half.flush().await
    })
    .await
    .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "IPC write timed out"))??;

    let mut reader = BufReader::new(read_half);
    let mut line = String::new();
    let read_timeout = Duration::from_millis(request_budget_ms(req) + 500);
    let n = tokio::time::timeout(read_timeout, reader.read_line(&mut line))
        .await
        .map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::TimedOut, "IPC response timed out")
        })??;
    if n == 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            "daemon closed IPC connection without reply",
        ));
    }
    serde_json::from_str::<IpcResponse>(line.trim())
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

#[cfg(windows)]
fn create_user_only_pipe(
    pipe_name: &str,
    first_instance: bool,
) -> std::io::Result<tokio::net::windows::named_pipe::NamedPipeServer> {
    use std::ffi::c_void;
    use tokio::net::windows::named_pipe::ServerOptions;
    use windows::core::{HSTRING, PWSTR};
    use windows::Win32::Foundation::{CloseHandle, LocalFree, HANDLE, HLOCAL};
    use windows::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        SDDL_REVISION_1,
    };
    use windows::Win32::Security::{
        GetTokenInformation, TokenUser, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY,
        TOKEN_USER,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    fn win_err(err: windows::core::Error) -> std::io::Error {
        std::io::Error::other(err.to_string())
    }

    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).map_err(win_err)?;
        let mut needed = 0u32;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut needed);
        let mut buf = vec![0u8; needed as usize];
        GetTokenInformation(
            token,
            TokenUser,
            Some(buf.as_mut_ptr().cast()),
            needed,
            &mut needed,
        )
        .map_err(win_err)?;
        let token_user = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut sid_str = PWSTR::null();
        ConvertSidToStringSidW(token_user.User.Sid, &mut sid_str).map_err(win_err)?;
        let sid = sid_str
            .to_string()
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        let _ = LocalFree(Some(HLOCAL(sid_str.0 as _)));
        let _ = CloseHandle(token);

        let sddl = HSTRING::from(format!("D:P(A;;GA;;;{sid})"));
        let mut sd = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(&sddl, SDDL_REVISION_1, &mut sd, None)
            .map_err(win_err)?;
        let mut sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0,
            bInheritHandle: false.into(),
        };
        let mut opts = ServerOptions::new();
        if first_instance {
            opts.first_pipe_instance(true);
        }
        let created =
            opts.create_with_security_attributes_raw(pipe_name, &mut sa as *mut _ as *mut c_void);
        let _ = LocalFree(Some(HLOCAL(sd.0)));
        created
    }
}

#[cfg(windows)]
impl IpcServer {
    /// Binds a Windows Named Pipe server at `socket_path` (e.g. `\\.\pipe\rimless-ipc`).
    pub fn bind(socket_path: PathBuf, cmd_tx: mpsc::Sender<IpcCommand>) -> std::io::Result<Self> {
        let pipe_name = socket_path.to_string_lossy().into_owned();
        let mut server = create_user_only_pipe(&pipe_name, true)?;

        let task = tokio::spawn(async move {
            loop {
                if server.connect().await.is_err() {
                    break;
                }
                let connected = server;
                server = match create_user_only_pipe(&pipe_name, false) {
                    Ok(next) => next,
                    Err(_) => break,
                };
                let tx = cmd_tx.clone();
                tokio::spawn(serve_ipc_stream(connected, tx));
            }
        });

        Ok(Self { socket_path, task })
    }
}

/// Sends one JSON-RPC [`IpcRequest`] to a running daemon and awaits its [`IpcResponse`].
#[cfg(unix)]
pub async fn send_ipc_request(
    socket_path: &Path,
    req: &IpcRequest,
) -> std::io::Result<IpcResponse> {
    use tokio::net::UnixStream;

    let stream = tokio::time::timeout(Duration::from_secs(2), UnixStream::connect(socket_path))
        .await
        .map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::TimedOut, "IPC connect timed out")
        })??;
    roundtrip_ipc_stream(stream, req).await
}

#[cfg(windows)]
fn is_retryable_pipe_error(err: &std::io::Error) -> bool {
    matches!(err.raw_os_error(), Some(2 | 231)) // ERROR_FILE_NOT_FOUND, ERROR_PIPE_BUSY
}

#[cfg(windows)]
async fn open_ipc_pipe(
    pipe_name: &str,
) -> std::io::Result<tokio::net::windows::named_pipe::NamedPipeClient> {
    use tokio::net::windows::named_pipe::ClientOptions;

    // Only bridge short gaps between pipe instances. Startup has its own deadline.
    let deadline = tokio::time::Instant::now() + Duration::from_millis(100);
    loop {
        match ClientOptions::new().open(pipe_name) {
            Ok(client) => return Ok(client),
            Err(err) if is_retryable_pipe_error(&err) && tokio::time::Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            Err(err) => return Err(err),
        }
    }
}

#[cfg(windows)]
pub async fn send_ipc_request(
    socket_path: &Path,
    req: &IpcRequest,
) -> std::io::Result<IpcResponse> {
    let pipe_name = socket_path.to_string_lossy().into_owned();
    let client = open_ipc_pipe(&pipe_name).await?;
    roundtrip_ipc_stream(client, req).await
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn unix_socket_ipc_roundtrips_requests_and_responses() {
        let sock =
            std::env::temp_dir().join(format!("rimless-ipc-test-{}.sock", std::process::id()));
        let (tx, mut rx) = mpsc::channel::<IpcCommand>(16);
        let _server = IpcServer::bind(sock.clone(), tx).unwrap();

        let (second, _) = mpsc::channel(1);
        assert!(
            matches!(IpcServer::bind(sock.clone(), second), Err(e) if e.kind() == std::io::ErrorKind::AddrInUse)
        );

        let handler = tokio::spawn(async move {
            while let Some(cmd) = rx.recv().await {
                match cmd.request {
                    IpcRequest::SetCursorLock { locked } => {
                        let _ = cmd.reply.send(IpcResponse::Ok {
                            snapshot: None,
                            message: Some(format!("locked={locked:?}")),
                            logs: None,
                            activity: None,
                            diagnostics: None,
                            clipboard_history: None,
                            clipboard_entry: None,
                            context_pull: None,
                        });
                    }
                    IpcRequest::Shutdown => {
                        let _ = cmd.reply.send(IpcResponse::Ok {
                            snapshot: None,
                            message: Some("bye".into()),
                            logs: None,
                            activity: None,
                            diagnostics: None,
                            clipboard_history: None,
                            clipboard_entry: None,
                            context_pull: None,
                        });
                        break;
                    }
                    _ => {
                        let _ = cmd.reply.send(IpcResponse::Error {
                            message: "unsupported in test".into(),
                        });
                    }
                }
            }
        });

        let r1 = send_ipc_request(&sock, &IpcRequest::SetCursorLock { locked: Some(true) })
            .await
            .unwrap();
        assert_eq!(
            r1,
            IpcResponse::Ok {
                snapshot: None,
                message: Some("locked=Some(true)".into()),
                logs: None,
                activity: None,
                diagnostics: None,
                clipboard_history: None,
                clipboard_entry: None,
                context_pull: None,
            }
        );

        let r2 = send_ipc_request(&sock, &IpcRequest::Shutdown)
            .await
            .unwrap();
        assert_eq!(
            r2,
            IpcResponse::Ok {
                snapshot: None,
                message: Some("bye".into()),
                logs: None,
                activity: None,
                diagnostics: None,
                clipboard_history: None,
                clipboard_entry: None,
                context_pull: None,
            }
        );

        handler.await.unwrap();
    }
}

#[cfg(test)]
mod discovery_match_tests {
    use super::discovery_removal_matches;

    #[test]
    fn mdns_removal_matches_fullname_not_unrelated_substring() {
        assert!(discovery_removal_matches(
            "rimless-desktop-00000002._rimless._tcp.local.",
            "desktop-00000002",
            "rimless-desktop-00000002._rimless._tcp.local."
        ));
        assert!(discovery_removal_matches(
            "",
            "desktop-00000002",
            "rimless-desktop-00000002._rimless._tcp.local."
        ));
        // A shorter host_id must not match a longer instance name via substring.
        assert!(!discovery_removal_matches(
            "rimless-desk-aaa._rimless._tcp.local.",
            "desk-aaa",
            "rimless-desk-aaaa._rimless._tcp.local."
        ));
        assert!(!discovery_removal_matches(
            "rimless-host-win-01._rimless._tcp.local.",
            "host-win-01",
            "rimless-host-win-010._rimless._tcp.local."
        ));
    }
}

#[cfg(all(test, windows))]
mod pipe_tests {
    use super::*;

    #[tokio::test]
    async fn pipe_open_retries_only_transient_errors_and_stops() {
        for code in [2, 231] {
            assert!(is_retryable_pipe_error(&std::io::Error::from_raw_os_error(
                code
            )));
        }
        assert!(!is_retryable_pipe_error(
            &std::io::Error::from_raw_os_error(5)
        ));
        let name = format!(r"\\.\pipe\rimless-missing-{}", std::process::id());
        let start = tokio::time::Instant::now();
        let result = tokio::time::timeout(Duration::from_secs(1), open_ipc_pipe(&name))
            .await
            .expect("pipe retry exceeded budget");
        assert_eq!(result.unwrap_err().raw_os_error(), Some(2));
        assert!(start.elapsed() >= Duration::from_millis(100));
    }
}

impl IpcCommand {
    pub fn expired(&self) -> bool {
        self.reply.is_closed() || tokio::time::Instant::now() >= self.deadline
    }
}
#[test]
fn expired_or_cancelled_ipc_never_starts() {
    let (reply, rx) = oneshot::channel();
    let mut cmd = IpcCommand {
        reply,
        request: IpcRequest::Shutdown,
        deadline: tokio::time::Instant::now(),
    };
    assert!(cmd.expired());
    cmd.deadline += Duration::from_secs(5);
    assert!(!cmd.expired());
    drop(rx);
    assert!(cmd.expired());
}

#[tokio::test]
async fn expired_ipc_in_socket_backlog_is_not_enqueued() {
    let (tx, mut rx) = mpsc::channel(1);
    let reply = handle_ipc_line(r#"{"method":"shutdown","deadline_ms":1}"#, &tx).await;
    assert!(matches!(reply, IpcResponse::Error { .. }));
    assert!(rx.try_recv().is_err());
}
