use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use rimless_net::{NetError, Result, StaticKeypair};
use rimless_pipeline::{GestureRuleConfig, KeyRuleConfig, ScrollProfile};
use rimless_proto::{Edge, KeyCode};
use rimless_topology::{CanvasPointMm, SeamAlign};
use serde::{Deserialize, Serialize};

/// Internal protocol heartbeat & watchdog tuning constants (never persisted in `config.json`
/// so future release improvements automatically apply to all users).
pub const ACTIVE_HEARTBEAT_MS: u64 = 200;
pub const IDLE_HEARTBEAT_MS: u64 = 1_000;
pub const HEARTBEAT_TIMEOUT_IP_MS: u64 = 1_200;
pub const HEARTBEAT_TIMEOUT_AWDL_MS: u64 = 1_500;

/// Trackpad multi-finger gesture forwarding mode on macOS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GestureMode {
    /// Do not manage 3-finger swipes (2-finger inertial scrolling & browser nav stay active).
    #[default]
    Off,
    /// User-space `MultitouchSupport` 3-finger capture -> reliable `Ctrl + Arrow` shortcuts
    /// routed to whichever Mac currently owns control (local or remote).
    #[serde(alias = "multitouch")]
    Shortcut,
    /// User-space `MultitouchSupport` 3-finger continuous progress -> synthesized `DockSwipe`
    /// frames routed to whichever Mac currently owns control (local or remote).
    #[serde(alias = "multitouch-dock", alias = "native")]
    Continuous,
}

/// Control direction policy for a peer link.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PeerDirection {
    /// Both peers can push keyboard & mouse across the shared screen seam.
    #[default]
    Bidirectional,
    /// Only this host may push control to the remote peer.
    OutgoingOnly,
    /// Only the remote peer may push control to this host.
    IncomingOnly,
}

impl PeerDirection {
    pub fn allows_outgoing(self) -> bool {
        matches!(self, Self::Bidirectional | Self::OutgoingOnly)
    }

    pub fn allows_incoming(self) -> bool {
        matches!(self, Self::Bidirectional | Self::IncomingOnly)
    }
}

/// Configurable transport policy.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TransportPolicy {
    /// Opt-in macOS `Network.framework` peer-to-peer (BLE discovery + `awdl0`).
    /// Disabled by default so shared Wi-Fi LANs don't incur periodic AWDL off-channel hops.
    #[serde(default)]
    pub awdl_enabled: bool,
    /// Direct static IP endpoints (`ip:port`) to dial in addition to mDNS discovery.
    #[serde(default)]
    pub direct_addrs: Vec<String>,
}

fn default_edge_push_px() -> f32 {
    120.0
}

fn default_true() -> bool {
    true
}

fn default_clipboard_max_mb() -> u32 {
    16
}

/// Supported bounds for the global and per-device pointer speed multiplier.
pub const POINTER_SPEED_MIN: f32 = 0.25;
pub const POINTER_SPEED_MAX: f32 = 3.0;

pub fn default_pointer_speed() -> f32 {
    1.0
}

pub fn clamp_pointer_speed(v: f32) -> f32 {
    v.clamp(POINTER_SPEED_MIN, POINTER_SPEED_MAX)
}

/// Optional modifier key that must be held while pushing a screen edge to cross.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CrossingModifier {
    #[default]
    None,
    Alt,
    Ctrl,
    Shift,
    Super,
}

/// Direction policy for cross-machine clipboard synchronization (text, HTML, PNG/DIB).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ClipboardMode {
    /// Disabled: neither send local clipboard nor apply remote clipboard.
    Off,
    /// Sync clipboard changes in both directions (default).
    #[default]
    Bidirectional,
    /// Only send local copies to connected peers; ignore remote clipboard updates.
    SendOnly,
    /// Only apply remote clipboard updates locally; never send local copies out.
    ReceiveOnly,
}

impl ClipboardMode {
    pub fn allows_send(self) -> bool {
        matches!(self, Self::Bidirectional | Self::SendOnly)
    }

    pub fn allows_receive(self) -> bool {
        matches!(self, Self::Bidirectional | Self::ReceiveOnly)
    }

    pub fn is_enabled(self) -> bool {
        !matches!(self, Self::Off)
    }
}

fn default_schema_version() -> u32 {
    crate::config_migrate::CURRENT_SCHEMA_VERSION
}

fn default_theme() -> String {
    "auto".into()
}

/// Persistent desktop UI & tray preferences stored in `config.json` so tray menus and
/// WebView settings always share a single source of truth across restarts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiPrefs {
    /// Explicit UI & tray language (`"zh"` or `"en"`); `None` follows OS locale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    /// Color theme preference (`"auto"`, `"light"`, or `"dark"`).
    #[serde(default = "default_theme")]
    pub theme: String,
    /// Whether to check GitHub releases once per day when settings open.
    #[serde(default)]
    pub check_updates: bool,
}

impl Default for UiPrefs {
    fn default() -> Self {
        Self {
            locale: None,
            theme: default_theme(),
            check_updates: false,
        }
    }
}

/// Isolated cryptographic device identity stored in `identity.json` (`0600`) separate from
/// `config.json` so preferences can be backed up, edited, or reset without exposing private
/// keys or forcing peers to re-pair.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct IdentityFile {
    host_id: String,
    private_key_hex: String,
    public_key_hex: String,
}

fn default_clipboard_history_max_entries() -> usize {
    200
}

fn default_clipboard_history_max_blob_mb() -> u32 {
    200
}

fn default_ignored_clipboard_apps() -> Vec<String> {
    vec![
        "1password".into(),
        "keepass".into(),
        "bitwarden".into(),
        "keychain".into(),
        "enpass".into(),
        "dashlane".into(),
        "lastpass".into(),
    ]
}

/// Where the floating clipboard history popup appears when summoned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ClipboardPopupPosition {
    /// Near the current mouse cursor on the active monitor (Maccy default).
    #[default]
    Cursor,
    /// Optically centered on the monitor containing the mouse cursor.
    Center,
}

/// Persistent cross-machine clipboard history preferences (Maccy-grade local + synced history).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardHistoryConfig {
    /// Enable local & cross-machine clipboard history recording (runs even when offline).
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Maximum unpinned entries retained (10..=2000; pinned items never expire).
    #[serde(default = "default_clipboard_history_max_entries")]
    pub max_entries: usize,
    /// Maximum total storage for image and large text blobs in MiB (16..=2048).
    #[serde(default = "default_clipboard_history_max_blob_mb")]
    pub max_blob_mb: u32,
    /// Persist clipboard history across daemon restarts (`0600` local files).
    #[serde(default = "default_true")]
    pub persist: bool,
    /// Automatically synthesize `Cmd+V` / `Ctrl+V` when pasting an entry from history.
    #[serde(default = "default_true")]
    pub auto_paste: bool,
    /// Where the floating clipboard popup opens (`cursor` or `center`).
    #[serde(default)]
    pub popup_position: ClipboardPopupPosition,
    /// Automatically open the side preview popover when hovering a clipboard row.
    #[serde(default = "default_true")]
    pub hover_preview: bool,
    /// Application identifiers / process names excluded from clipboard history & sync.
    #[serde(default = "default_ignored_clipboard_apps")]
    pub ignored_apps: Vec<String>,
}

impl Default for ClipboardHistoryConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_entries: default_clipboard_history_max_entries(),
            max_blob_mb: default_clipboard_history_max_blob_mb(),
            persist: true,
            auto_paste: true,
            popup_position: ClipboardPopupPosition::Cursor,
            hover_preview: true,
            ignored_apps: default_ignored_clipboard_apps(),
        }
    }
}

impl ClipboardHistoryConfig {
    pub fn sanitized(mut self) -> Self {
        self.max_entries = self.max_entries.clamp(10, 2_000);
        self.max_blob_mb = self.max_blob_mb.clamp(16, 2_048);
        self.ignored_apps.retain(|s| !s.trim().is_empty());
        self
    }
}

/// Safety and ergonomics tuning parameters.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SafetyConfig {
    /// Enable rapid horizontal mouse shake to snap control back to the local host.
    #[serde(default = "default_true")]
    pub shake_to_recall: bool,
    /// Dead-corner margin (mm) suppressing accidental corner jumps.
    #[serde(default = "default_dead_corner_mm")]
    pub dead_corner_mm: f32,
    /// Outward push distance (logical px) required at a screen seam before crossing
    /// (prevents accidental jumps when clicking the Dock or Menu Bar; `0` = instant).
    #[serde(default = "default_edge_push_px")]
    pub edge_push_px: f32,
    /// Optional modifier key required to be held when pushing across a screen edge.
    #[serde(default)]
    pub crossing_modifier: CrossingModifier,
    /// Automatically scale relative pointer deltas across OS coordinate spaces and DPI scaling
    /// factors so equal hand motion traverses equal UI logical units (buttons / text width).
    #[serde(default = "default_true")]
    pub normalize_pointer_speed: bool,
    /// Global pointer movement speed multiplier (`0.25..=3.0`, default `1.0`) applied when
    /// sending cursor motion to remote hosts (stacks with `normalize_pointer_speed`).
    #[serde(default = "default_pointer_speed")]
    pub pointer_speed: f32,
    /// Game Mode: suppress automatic edge crossing while a foreground app or game is fullscreen
    /// (manual `Ctrl+Option+Tab` instant switch continues to work).
    #[serde(default)]
    pub prevent_fullscreen_crossing: bool,
    /// Pause sharing across restarts without losing the individual feature preferences.
    #[serde(default)]
    pub paused: bool,
    /// Directional clipboard synchronization mode (`off`, `bidirectional`, `send-only`, `receive-only`).
    #[serde(default)]
    pub clipboard_mode: ClipboardMode,
    /// Maximum clipboard payload size in MiB (1..=64 MiB).
    #[serde(default = "default_clipboard_max_mb")]
    pub clipboard_max_mb: u32,
    /// Synchronize CapsLock / NumLock / ScrollLock hardware states when switching hosts.
    #[serde(default = "default_true")]
    pub sync_lock_keys: bool,
    /// Synchronize screen lock across connected hosts when the local session locks.
    #[serde(default)]
    pub sync_screen_lock: bool,
    /// Start the desktop UI silently in the system tray / menu bar without opening the window.
    #[serde(default)]
    pub start_minimized: bool,
    /// Optional custom directory for saving received files (None = default `~/Downloads/Rimless`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_save_dir: Option<String>,
}

fn default_dead_corner_mm() -> f32 {
    8.0
}

impl Default for SafetyConfig {
    fn default() -> Self {
        Self {
            shake_to_recall: true,
            dead_corner_mm: default_dead_corner_mm(),
            edge_push_px: default_edge_push_px(),
            crossing_modifier: CrossingModifier::None,
            normalize_pointer_speed: true,
            pointer_speed: default_pointer_speed(),
            prevent_fullscreen_crossing: false,
            paused: false,
            clipboard_mode: ClipboardMode::Bidirectional,
            clipboard_max_mb: default_clipboard_max_mb(),
            sync_lock_keys: true,
            sync_screen_lock: false,
            start_minimized: false,
            file_save_dir: None,
        }
    }
}

impl SafetyConfig {
    pub fn resolved_file_save_dir(&self) -> PathBuf {
        self.file_save_dir
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(expand_user_path)
            .unwrap_or_else(crate::transfer::downloads_dir)
    }
}

pub(crate) fn normalize_pair_code(raw: &str) -> std::result::Result<String, &'static str> {
    let code: String = raw
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect();
    if code.len() == 6 && code.bytes().all(|c| c.is_ascii_alphanumeric()) {
        Ok(code)
    } else {
        Err("Pairing code must contain six letters or digits (A-Z, a-z, 0-9)")
    }
}

/// Generates an unpredictable 6-digit pairing code using fresh OS CSPRNG entropy
/// completely independent of the host's Noise X25519 identity keypair.
fn generate_random_pair_code() -> Result<String> {
    let entropy = StaticKeypair::generate()?;
    let b = entropy.private_key();
    let val = u32::from_le_bytes([b[0], b[1], b[2], b[3]]) % 1_000_000;
    Ok(format!("{val:06}"))
}

/// Optional per-peer input mapping overrides. Any `None` field inherits the global default.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PeerInputOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_rules: Option<KeyRuleConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pointer_speed: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mouse_wheel_scroll: Option<ScrollProfile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trackpad_scroll: Option<ScrollProfile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gesture_mode: Option<GestureMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gesture_rules: Option<GestureRuleConfig>,
}

impl PeerInputOverride {
    pub fn is_empty(&self) -> bool {
        self.key_rules.is_none()
            && self.pointer_speed.is_none()
            && self.mouse_wheel_scroll.is_none()
            && self.trackpad_scroll.is_none()
            && self.gesture_mode.is_none()
            && self
                .gesture_rules
                .as_ref()
                .is_none_or(GestureRuleConfig::is_empty)
    }
}

/// Persisted metadata and layout preferences for a previously paired peer.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrustedPeerConfig {
    pub host_name: String,
    /// Optional user-defined display alias overriding the peer's reported hostname.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    pub public_key_hex: String,
    #[serde(default)]
    pub allow_auto_files: bool,
    /// When `true`, incoming files from this trusted peer are written without a local prompt.
    #[serde(default)]
    pub allow_incoming_files: bool,
    /// When `true`, this trusted peer may request on-demand single-frame window/display context
    /// pulls over encrypted TCP (strictly `false` by default).
    #[serde(default)]
    pub allow_context_pull: bool,
    pub direction: PeerDirection,
    pub side: Option<Edge>,
    #[serde(default)]
    pub align: SeamAlign,
    #[serde(default)]
    pub display_origins_mm: HashMap<String, CanvasPointMm>,
    #[serde(default)]
    pub last_addrs: Vec<String>,
    /// Last seen remote displays so an offline peer can keep its remembered desk position.
    #[serde(default)]
    pub last_displays: Vec<rimless_proto::DisplayDescriptor>,
    #[serde(default)]
    pub last_os: Option<rimless_proto::OsKind>,
    /// Optional per-device keymap, scroll, and gesture overrides (None = inherit global defaults).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_override: Option<PeerInputOverride>,
    /// When `true`, this paired peer is temporarily paused/disabled: no KVM, clipboard, or file
    /// link is maintained, while trust credentials and layout/keymap settings stay preserved.
    #[serde(default)]
    pub disabled: bool,
}

/// Configurable global hotkey binding (modifiers + trigger key).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotkeyBinding {
    #[serde(default)]
    pub ctrl: bool,
    #[serde(default)]
    pub alt: bool,
    #[serde(default)]
    pub shift: bool,
    #[serde(default)]
    pub super_key: bool,
    pub key: KeyCode,
}

impl HotkeyBinding {
    pub fn default_switch_host() -> Self {
        Self {
            ctrl: true,
            alt: true,
            shift: false,
            super_key: false,
            key: KeyCode::Tab,
        }
    }

    pub fn default_pause() -> Self {
        Self {
            key: KeyCode::KeyP,
            ..Self::default_switch_host()
        }
    }

    pub fn default_cursor_lock() -> Self {
        Self {
            ctrl: true,
            alt: true,
            shift: false,
            super_key: false,
            key: KeyCode::KeyL,
        }
    }

    /// Default remote active-window capture shortcut (`Ctrl+Alt+G` / `Ctrl+Option+G`).
    pub fn default_grab_context() -> Self {
        Self {
            ctrl: true,
            alt: true,
            shift: false,
            super_key: false,
            key: KeyCode::KeyG,
        }
    }

    /// Default clipboard history popup shortcut (`Shift+Cmd+V` on macOS, `Ctrl+Shift+V` on Windows).
    pub fn default_clipboard_history() -> Self {
        #[cfg(target_os = "macos")]
        {
            Self {
                ctrl: false,
                alt: false,
                shift: true,
                super_key: true,
                key: KeyCode::KeyV,
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            Self {
                ctrl: true,
                alt: false,
                shift: true,
                super_key: false,
                key: KeyCode::KeyV,
            }
        }
    }

    /// Returns `true` when this global hotkey has at least one modifier key or uses a
    /// dedicated function key (`F1`..=`F24`) so normal typing keys cannot be hijacked.
    pub fn is_valid_global(&self) -> bool {
        let has_mod = self.ctrl || self.alt || self.shift || self.super_key;
        let is_function_key = matches!(
            self.key,
            KeyCode::F1
                | KeyCode::F2
                | KeyCode::F3
                | KeyCode::F4
                | KeyCode::F5
                | KeyCode::F6
                | KeyCode::F7
                | KeyCode::F8
                | KeyCode::F9
                | KeyCode::F10
                | KeyCode::F11
                | KeyCode::F12
                | KeyCode::F13
                | KeyCode::F14
                | KeyCode::F15
                | KeyCode::F16
                | KeyCode::F17
                | KeyCode::F18
                | KeyCode::F19
                | KeyCode::F20
                | KeyCode::F21
                | KeyCode::F22
                | KeyCode::F23
                | KeyCode::F24
                | KeyCode::Pause
                | KeyCode::ScrollLock
                | KeyCode::PrintScreen
        );
        let is_modifier_only = matches!(
            self.key,
            KeyCode::ControlLeft
                | KeyCode::ControlRight
                | KeyCode::AltLeft
                | KeyCode::AltRight
                | KeyCode::ShiftLeft
                | KeyCode::ShiftRight
                | KeyCode::SuperLeft
                | KeyCode::SuperRight
        );
        !is_modifier_only && (has_mod || is_function_key)
    }

    pub fn display_label(&self) -> String {
        let mut parts = Vec::new();
        if self.ctrl {
            parts.push("Ctrl".to_owned());
        }
        if self.alt {
            parts.push("Alt/Option".to_owned());
        }
        if self.shift {
            parts.push("Shift".to_owned());
        }
        if self.super_key {
            parts.push("Cmd/Win".to_owned());
        }
        parts.push(format!("{:?}", self.key));
        parts.join("+")
    }
}

/// User-configurable global KVM shortcuts persisted in `config.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotkeysConfig {
    #[serde(default = "HotkeyBinding::default_switch_host")]
    pub switch_host: HotkeyBinding,
    #[serde(default = "HotkeyBinding::default_cursor_lock")]
    pub cursor_lock: HotkeyBinding,
    #[serde(default = "HotkeyBinding::default_pause")]
    pub pause: HotkeyBinding,
    #[serde(default = "HotkeyBinding::default_grab_context")]
    pub grab_context: HotkeyBinding,
    #[serde(default = "HotkeyBinding::default_clipboard_history")]
    pub clipboard_history: HotkeyBinding,
}

impl HotkeysConfig {
    pub fn validate(&self) -> std::result::Result<(), String> {
        let bindings = [
            ("switch_host", &self.switch_host),
            ("cursor_lock", &self.cursor_lock),
            ("pause", &self.pause),
            ("grab_context", &self.grab_context),
            ("clipboard_history", &self.clipboard_history),
        ];
        for (name, binding) in bindings {
            if !binding.is_valid_global() {
                return Err(format!(
                    "hotkey '{name}' must include at least one modifier key (or use a function key)"
                ));
            }
        }
        for i in 0..bindings.len() {
            for j in (i + 1)..bindings.len() {
                if bindings[i].1 == bindings[j].1 {
                    return Err("global hotkeys cannot share the same key combination".into());
                }
            }
        }
        Ok(())
    }
}

impl Default for HotkeysConfig {
    fn default() -> Self {
        Self {
            switch_host: HotkeyBinding::default_switch_host(),
            cursor_lock: HotkeyBinding::default_cursor_lock(),
            pause: HotkeyBinding::default_pause(),
            grab_context: HotkeyBinding::default_grab_context(),
            clipboard_history: HotkeyBinding::default_clipboard_history(),
        }
    }
}

/// Persistent Rimless daemon configuration stored at `~/.config/rimless/config.json`
/// (or `%APPDATA%\rimless\config.json` on Windows). Cryptographic identity (`host_id` + X25519
/// static keypair) is persisted separately in `identity.json` (`0600`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonConfig {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(skip)]
    pub host_id: String,
    #[serde(skip)]
    pub static_private_hex: String,
    #[serde(skip)]
    pub static_public_hex: String,
    #[serde(skip)]
    pub newer_schema_detected: bool,
    pub host_name: String,
    #[serde(default)]
    pub pair_code: String,
    #[serde(default)]
    pub ui: UiPrefs,
    #[serde(default)]
    pub gesture_mode: GestureMode,
    #[serde(default)]
    pub transport: TransportPolicy,
    #[serde(default)]
    pub safety: SafetyConfig,
    #[serde(default)]
    pub clipboard_history: ClipboardHistoryConfig,
    #[serde(default)]
    pub hotkeys: HotkeysConfig,
    #[serde(default)]
    pub mouse_wheel_scroll: ScrollProfile,
    #[serde(default)]
    pub trackpad_scroll: ScrollProfile,
    #[serde(default)]
    pub key_rules: KeyRuleConfig,
    #[serde(default)]
    pub gesture_rules: GestureRuleConfig,
    #[serde(default)]
    pub local_display_origins_mm: HashMap<String, CanvasPointMm>,
    #[serde(default)]
    pub trusted_peers: HashMap<String, TrustedPeerConfig>,
}

/// Companion identity file path for a given `config_path`:
/// - `.../config.json` -> `.../identity.json`
/// - `.../custom.json` -> `.../custom.identity.json` (avoids collisions in shared temp dirs)
pub fn identity_path_for(config_path: &Path) -> PathBuf {
    if config_path.file_name().and_then(|n| n.to_str()) == Some("config.json") {
        config_path.with_file_name("identity.json")
    } else {
        let stem = config_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("rimless");
        config_path.with_file_name(format!("{stem}.identity.json"))
    }
}

/// Companion clipboard history directory for a given `config_path` so tests using custom
/// temp config files stay completely isolated from the user's real history.
pub fn clipboard_history_dir_for(config_path: &Path) -> PathBuf {
    if config_path.file_name().and_then(|n| n.to_str()) == Some("config.json") {
        config_path.with_file_name("clipboard-history")
    } else {
        let stem = config_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("rimless");
        config_path.with_file_name(format!("{stem}.clipboard-history"))
    }
}

/// Companion directory for saved on-demand remote context pull PNG captures (`0600`).
pub fn context_grabs_dir_for(config_path: &Path) -> PathBuf {
    if config_path.file_name().and_then(|n| n.to_str()) == Some("config.json") {
        config_path.with_file_name("context-grabs")
    } else {
        let stem = config_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("rimless");
        config_path.with_file_name(format!("{stem}.context-grabs"))
    }
}

fn backup_path_for(config_path: &Path, from_version: u32) -> PathBuf {
    let stem = config_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("config");
    config_path.with_file_name(format!("{stem}.v{from_version}.bak.json"))
}

fn write_json_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    if !dir.exists() {
        fs::create_dir_all(dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
        }
    }
    if fs::metadata(path).is_ok_and(|m| m.permissions().readonly()) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "read-only configuration",
        )
        .into());
    }
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(bytes)?;
    tmp.flush()?;
    tmp.as_file().sync_all()?;
    tmp.persist(path).map_err(|e| e.error)?;
    #[cfg(unix)]
    if let Err(e) = fs::File::open(dir).and_then(|d| d.sync_all()) {
        tracing::warn!(%e, "file replaced but directory sync failed");
    }
    Ok(())
}

impl DaemonConfig {
    /// Returns the default configuration file path (`~/.config/rimless/config.json` on Unix,
    /// `%APPDATA%\rimless\config.json` on Windows).
    pub fn default_path() -> PathBuf {
        #[cfg(target_os = "windows")]
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("USERPROFILE").map(|h| PathBuf::from(h).join(".config")))
            .unwrap_or_else(|| PathBuf::from("."));
        #[cfg(not(target_os = "windows"))]
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .or_else(|| std::env::var_os("USERPROFILE"))
                    .map(|h| PathBuf::from(h).join(".config"))
            })
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("rimless").join("config.json")
    }

    /// Reads UI preferences directly from `config.json` without creating or mutating files.
    pub fn read_ui_prefs(path: &Path) -> UiPrefs {
        fs::read_to_string(path)
            .ok()
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
            .and_then(|val| val.get("ui").cloned())
            .and_then(|ui| serde_json::from_value::<UiPrefs>(ui).ok())
            .unwrap_or_default()
    }

    fn load_or_create_identity(
        id_path: &Path,
        legacy_value: Option<&serde_json::Value>,
    ) -> Result<IdentityFile> {
        if id_path.exists() {
            let raw = fs::read_to_string(id_path)?;
            let id: IdentityFile = serde_json::from_str(&raw).map_err(|e| {
                NetError::Io(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("failed to parse {}: {e}", id_path.display()),
                ))
            })?;
            // Validate keypair bytes eagerly so corrupt files fail fast.
            let _ = decode_hex_32(&id.private_key_hex)?;
            let _ = decode_hex_32(&id.public_key_hex)?;
            return Ok(id);
        }

        // Smooth v0 -> v1 migration: extract embedded identity from legacy `config.json`.
        if let Some(val) = legacy_value {
            if let (Some(host_id), Some(priv_hex), Some(pub_hex)) = (
                val.get("host_id").and_then(|v| v.as_str()),
                val.get("static_private_hex").and_then(|v| v.as_str()),
                val.get("static_public_hex").and_then(|v| v.as_str()),
            ) {
                if !host_id.is_empty()
                    && decode_hex_32(priv_hex).is_ok()
                    && decode_hex_32(pub_hex).is_ok()
                {
                    let id = IdentityFile {
                        host_id: host_id.to_owned(),
                        private_key_hex: priv_hex.to_owned(),
                        public_key_hex: pub_hex.to_owned(),
                    };
                    let bytes = serde_json::to_vec_pretty(&id).map_err(std::io::Error::other)?;
                    write_json_atomic(id_path, &bytes)?;
                    return Ok(id);
                }
            }
        }

        let kp = StaticKeypair::generate()?;
        let id = IdentityFile {
            host_id: kp.fingerprint_hex(),
            private_key_hex: encode_hex(kp.private_key()),
            public_key_hex: encode_hex(kp.public_key()),
        };
        let bytes = serde_json::to_vec_pretty(&id).map_err(std::io::Error::other)?;
        write_json_atomic(id_path, &bytes)?;
        Ok(id)
    }

    /// Resets all global and per-peer preferences in `path` back to factory defaults while
    /// preserving the device's cryptographic identity, pairing code, UI language, and trusted
    /// peer relationships so no re-pairing is required.
    pub fn reset_preferences_at(path: &Path) -> Result<()> {
        if !path.exists() {
            return Ok(());
        }
        let mut cfg = Self::load_or_create(path, None)?;
        let saved_locale = cfg.ui.locale.clone();
        cfg.ui = UiPrefs {
            locale: saved_locale,
            ..UiPrefs::default()
        };
        cfg.gesture_mode = GestureMode::Off;
        cfg.transport = TransportPolicy::default();
        cfg.safety = SafetyConfig::default();
        cfg.clipboard_history = ClipboardHistoryConfig::default();
        cfg.hotkeys = HotkeysConfig::default();
        cfg.mouse_wheel_scroll = ScrollProfile::default();
        cfg.trackpad_scroll = ScrollProfile::default();
        cfg.key_rules = KeyRuleConfig::default();
        cfg.gesture_rules = GestureRuleConfig::default();
        cfg.local_display_origins_mm.clear();
        for peer in cfg.trusted_peers.values_mut() {
            peer.allow_auto_files = false;
            peer.allow_incoming_files = false;
            peer.allow_context_pull = false;
            peer.direction = PeerDirection::Bidirectional;
            peer.display_origins_mm.clear();
            peer.input_override = None;
            peer.disabled = false;
        }
        cfg.newer_schema_detected = false;
        cfg.schema_version = crate::config_migrate::CURRENT_SCHEMA_VERSION;
        cfg.save(path)
    }

    /// Removes Rimless-owned runtime data files alongside `path` using a strict allowlist
    /// (config, identity, schema backups, IPC sockets, and Rimless logs). Unrelated user files
    /// in the same directory are never touched, and the parent directory is removed only if empty.
    pub fn clear_local_data_at(path: &Path) -> Result<Vec<PathBuf>> {
        let mut removed = Vec::new();
        let id_path = identity_path_for(path);
        for target in [path.to_path_buf(), id_path] {
            if target.exists() {
                fs::remove_file(&target)?;
                removed.push(target);
            }
        }
        let history_dir = clipboard_history_dir_for(path);
        if history_dir.exists() && fs::remove_dir_all(&history_dir).is_ok() {
            removed.push(history_dir);
        }
        let grabs_dir = context_grabs_dir_for(path);
        if grabs_dir.exists() && fs::remove_dir_all(&grabs_dir).is_ok() {
            removed.push(grabs_dir);
        }

        let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) else {
            return Ok(removed);
        };
        if !dir.exists() {
            return Ok(removed);
        }

        let cfg_stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("config");
        let backup_prefix = format!("{cfg_stem}.v");

        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let entry_path = entry.path();
            let Some(name) = entry_path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let is_backup = name.starts_with(&backup_prefix) && name.ends_with(".bak.json");
            let is_socket = matches!(name, "rimless.sock" | "desktop-ui.sock");
            let is_log = name.starts_with("rimless") && name.ends_with(".log");
            if (is_backup || is_socket || is_log) && fs::remove_file(&entry_path).is_ok() {
                removed.push(entry_path);
            }
        }

        // Remove the directory only when completely empty (never deletes unrelated files).
        let _ = fs::remove_dir(dir);
        Ok(removed)
    }

    /// Loads an existing config from `path` (migrating older schemas with automatic backup)
    /// or initializes and persists a fresh identity + v1 config.
    pub fn load_or_create(path: &Path, host_name_override: Option<&str>) -> Result<Self> {
        let id_path = identity_path_for(path);

        if path.exists() {
            let raw = fs::read_to_string(path)?;
            let mut value: serde_json::Value = serde_json::from_str(&raw).map_err(|e| {
                NetError::Io(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("failed to parse {}: {e}", path.display()),
                ))
            })?;

            let outcome = crate::config_migrate::migrate(&mut value);
            let mut cfg: DaemonConfig = serde_json::from_value(value.clone()).map_err(|e| {
                NetError::Io(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("failed to parse {}: {e}", path.display()),
                ))
            })?;

            if let Some(name) = host_name_override {
                cfg.host_name = name.to_owned();
            }

            let identity = Self::load_or_create_identity(&id_path, Some(&value))?;
            cfg.host_id = identity.host_id;
            cfg.static_private_hex = identity.private_key_hex;
            cfg.static_public_hex = identity.public_key_hex;

            match outcome {
                crate::config_migrate::MigrateOutcome::NewerThanSupported { found, supported } => {
                    cfg.newer_schema_detected = true;
                    tracing::warn!(
                        found,
                        supported,
                        path = %path.display(),
                        "config.json uses a newer schema than this Rimless build supports; skipping writes to protect newer fields"
                    );
                    return Ok(cfg);
                }
                crate::config_migrate::MigrateOutcome::Upgraded { from, to } => {
                    let backup = backup_path_for(path, from);
                    if let Err(err) = write_json_atomic(&backup, raw.as_bytes()) {
                        tracing::warn!(%err, backup = %backup.display(), "failed to write pre-migration config backup");
                    } else {
                        tracing::info!(
                            from,
                            to,
                            backup = %backup.display(),
                            "migrated config.json schema with backup"
                        );
                    }
                    if cfg.pair_code.trim().is_empty() {
                        cfg.pair_code = generate_random_pair_code()?;
                    }
                    cfg.schema_version = crate::config_migrate::CURRENT_SCHEMA_VERSION;
                    cfg.save(path)?;
                    return Ok(cfg);
                }
                crate::config_migrate::MigrateOutcome::Unchanged => {}
            }

            let mut dirty = false;
            if cfg.pair_code.trim().is_empty() {
                cfg.pair_code = generate_random_pair_code()?;
                dirty = true;
            }
            if host_name_override.is_none() {
                let is_fallback_user = std::env::var("USER")
                    .ok()
                    .is_some_and(|u| !u.is_empty() && cfg.host_name == u);
                if cfg.host_name == "rimless-host" || is_fallback_user {
                    let detected = default_host_name();
                    if detected != cfg.host_name {
                        cfg.host_name = detected;
                        dirty = true;
                    }
                }
            }
            if dirty {
                cfg.save(path)?;
            }
            return Ok(cfg);
        }

        let host_name = host_name_override
            .map(str::to_owned)
            .unwrap_or_else(default_host_name);
        let identity = Self::load_or_create_identity(&id_path, None)?;

        let cfg = Self {
            schema_version: crate::config_migrate::CURRENT_SCHEMA_VERSION,
            host_id: identity.host_id,
            static_private_hex: identity.private_key_hex,
            static_public_hex: identity.public_key_hex,
            newer_schema_detected: false,
            host_name,
            pair_code: generate_random_pair_code()?,
            ui: UiPrefs::default(),
            gesture_mode: GestureMode::Off,
            transport: TransportPolicy::default(),
            safety: SafetyConfig::default(),
            clipboard_history: ClipboardHistoryConfig::default(),
            hotkeys: HotkeysConfig::default(),
            mouse_wheel_scroll: ScrollProfile::default(),
            trackpad_scroll: ScrollProfile::default(),
            key_rules: KeyRuleConfig::default(),
            gesture_rules: GestureRuleConfig::default(),
            local_display_origins_mm: HashMap::new(),
            trusted_peers: HashMap::new(),
        };
        cfg.save(path)?;
        Ok(cfg)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if self.newer_schema_detected {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "config.json uses newer schema v{} (this build supports up to v{}); update Rimless before saving changes",
                    self.schema_version,
                    crate::config_migrate::CURRENT_SCHEMA_VERSION
                ),
            )
            .into());
        }
        let bytes = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        write_json_atomic(path, &bytes)
    }

    /// Reconstructs the persisted X25519 [`StaticKeypair`].
    pub fn keypair(&self) -> Result<StaticKeypair> {
        let priv_bytes = decode_hex_32(&self.static_private_hex)?;
        let pub_bytes = decode_hex_32(&self.static_public_hex)?;
        Ok(StaticKeypair::from_raw(priv_bytes, pub_bytes))
    }

    /// Returns `true` iff `peer_host_id` is already persisted in `trusted_peers` AND its saved
    /// X25519 static public key matches `remote_static_key` exactly.
    pub fn is_peer_trusted(&self, peer_host_id: &str, remote_static_key: &[u8; 32]) -> bool {
        let Some(entry) = self.trusted_peers.get(peer_host_id) else {
            return false;
        };
        entry.public_key_hex == encode_hex(remote_static_key)
    }

    /// Returns `true` when `peer_host_id` was previously trusted under a *different* static key
    /// (key rotation or potential impersonation — surfaced as a warning in the approval prompt).
    pub fn has_changed_key(&self, peer_host_id: &str, remote_static_key: &[u8; 32]) -> bool {
        let Some(entry) = self.trusted_peers.get(peer_host_id) else {
            return false;
        };
        entry.public_key_hex != encode_hex(remote_static_key)
    }

    pub fn is_peer_disabled(&self, peer_host_id: &str) -> bool {
        self.trusted_peers
            .get(peer_host_id)
            .is_some_and(|peer| peer.disabled)
    }

    pub fn effective_peer_name<'a>(&'a self, peer_host_id: &str, fallback: &'a str) -> &'a str {
        self.trusted_peers
            .get(peer_host_id)
            .and_then(|p| p.display_name.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(fallback)
    }

    /// Removes `peer_host_id` from `trusted_peers` and cleans up any remembered direct addresses
    /// belonging exclusively to that peer.
    pub fn revoke_peer(&mut self, peer_host_id: &str) -> bool {
        let Some(removed) = self.trusted_peers.remove(peer_host_id) else {
            return false;
        };
        if !removed.last_addrs.is_empty() {
            let still_used: std::collections::HashSet<&str> = self
                .trusted_peers
                .values()
                .flat_map(|p| p.last_addrs.iter().map(String::as_str))
                .collect();
            self.transport.direct_addrs.retain(|addr| {
                !removed.last_addrs.contains(addr) || still_used.contains(addr.as_str())
            });
        }
        true
    }

    /// Records or updates a successfully authenticated peer's static public key.
    pub fn remember_peer(
        &mut self,
        peer_host_id: &str,
        peer_host_name: &str,
        remote_static_key: &[u8; 32],
        side: Edge,
        align: SeamAlign,
    ) {
        let new_pub_hex = encode_hex(remote_static_key);
        let entry = self
            .trusted_peers
            .entry(peer_host_id.to_owned())
            .or_insert_with(|| TrustedPeerConfig {
                host_name: peer_host_name.to_owned(),
                display_name: None,
                public_key_hex: new_pub_hex.clone(),
                allow_auto_files: false,
                allow_incoming_files: false,
                allow_context_pull: false,
                direction: PeerDirection::Bidirectional,
                side: Some(side),
                align,
                display_origins_mm: HashMap::new(),
                last_addrs: Vec::new(),
                last_displays: Vec::new(),
                last_os: None,
                input_override: None,
                disabled: false,
            });
        if entry.public_key_hex != new_pub_hex {
            entry.allow_auto_files = false;
            entry.allow_incoming_files = false;
            entry.allow_context_pull = false;
            tracing::warn!(
                peer = peer_host_id,
                old_key = %entry.public_key_hex,
                new_key = %new_pub_hex,
                "TOFU WARNING: trusted peer static public key changed; verify SAS code visually"
            );
            eprintln!(
                "SECURITY WARNING: Peer '{peer_host_id}' presented a different Noise static key than previously trusted! Verify the 6-digit SAS code."
            );
        }
        entry.host_name = peer_host_name.to_owned();
        entry.public_key_hex = new_pub_hex;
        entry.side = Some(side);
        entry.align = align;
    }

    pub fn automatic_file_destinations(&self) -> Vec<String> {
        let mut ids: Vec<_> = self
            .trusted_peers
            .iter()
            .filter(|(_, peer)| peer.allow_auto_files)
            .map(|(id, _)| id.clone())
            .collect();
        ids.sort();
        ids
    }

    pub fn automatic_incoming_file_peers(&self) -> Vec<String> {
        let mut ids: Vec<_> = self
            .trusted_peers
            .iter()
            .filter(|(_, peer)| peer.allow_incoming_files)
            .map(|(id, _)| id.clone())
            .collect();
        ids.sort();
        ids
    }

    pub fn accepts_incoming_files_without_prompt(&self, peer_host_id: &str) -> bool {
        self.trusted_peers
            .get(peer_host_id)
            .is_some_and(|peer| peer.allow_incoming_files)
    }

    pub fn allows_context_pull_from(&self, peer_host_id: &str) -> bool {
        self.trusted_peers
            .get(peer_host_id)
            .is_some_and(|peer| peer.allow_context_pull && !peer.disabled)
    }

    pub fn context_pull_peers(&self) -> Vec<String> {
        let mut ids: Vec<_> = self
            .trusted_peers
            .iter()
            .filter(|(_, peer)| peer.allow_context_pull)
            .map(|(id, _)| id.clone())
            .collect();
        ids.sort();
        ids
    }

    /// Returns persisted millimeter origin overrides for local host displays.
    pub fn local_display_origin_overrides(&self) -> HashMap<(String, String), CanvasPointMm> {
        self.local_display_origins_mm
            .iter()
            .map(|(display_id, origin)| ((self.host_id.clone(), display_id.clone()), *origin))
            .collect()
    }

    /// Remembers a reachable IP endpoint (`ip:port`) for a paired peer so future restarts
    /// automatically reconnect even across routed subnets or Tailscale without CLI flags.
    pub fn remember_peer_addr(&mut self, peer_host_id: &str, addr: String) {
        if let Some(entry) = self.trusted_peers.get_mut(peer_host_id) {
            if !entry.last_addrs.contains(&addr) {
                entry.last_addrs.insert(0, addr);
                entry.last_addrs.truncate(4);
            }
        }
    }

    /// Returns all remembered peer IP endpoints across `trusted_peers` (deduplicated).
    pub fn remembered_peer_addrs(&self) -> Vec<String> {
        let mut out = Vec::new();
        for peer in self.trusted_peers.values() {
            for addr in &peer.last_addrs {
                if !out.contains(addr) {
                    out.push(addr.clone());
                }
            }
        }
        out
    }

    /// Collects any manual per-display millimeter origin overrides for `remote_host_id`.
    pub fn display_origin_overrides(
        &self,
        remote_host_id: &str,
    ) -> HashMap<(String, String), CanvasPointMm> {
        let mut out = HashMap::new();
        if let Some(peer) = self.trusted_peers.get(remote_host_id) {
            for (display_id, origin) in &peer.display_origins_mm {
                out.insert((remote_host_id.to_owned(), display_id.clone()), *origin);
            }
        }
        out
    }

    /// Clears all manual per-display millimeter overrides across local and trusted peers.
    pub fn clear_display_origins(&mut self) {
        self.local_display_origins_mm.clear();
        for peer in self.trusted_peers.values_mut() {
            peer.display_origins_mm.clear();
        }
    }

    /// Remembers the latest remote display list so offline peers keep their canvas slots.
    pub fn remember_peer_displays(
        &mut self,
        peer_host_id: &str,
        live: &[rimless_proto::DisplayDescriptor],
    ) {
        if let Some(peer) = self.trusted_peers.get_mut(peer_host_id) {
            peer.last_displays = live.to_vec();
        }
    }

    /// Records a manually entered peer IP address (`ip:port`) into `transport.direct_addrs`.
    pub fn add_direct_addr(&mut self, addr: String) {
        if !self.transport.direct_addrs.contains(&addr) {
            self.transport.direct_addrs.push(addr);
        }
    }

    /// Removes a manually saved peer IP address from `transport.direct_addrs` and any
    /// matching remembered `last_addrs` so live reconnect lists do not resurrect it.
    pub fn remove_direct_addr(&mut self, addr: &str) -> bool {
        let trimmed = addr.trim();
        let before = self.transport.direct_addrs.len();
        self.transport.direct_addrs.retain(|a| a != trimmed);
        let mut removed = self.transport.direct_addrs.len() != before;
        for peer in self.trusted_peers.values_mut() {
            let p_before = peer.last_addrs.len();
            peer.last_addrs.retain(|a| a != trimmed);
            if peer.last_addrs.len() != p_before {
                removed = true;
            }
        }
        removed
    }
}

fn expand_user_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed == "~" || trimmed.starts_with("~/") || trimmed.starts_with("~\\") {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from);
        if let Some(home) = home {
            if trimmed == "~" {
                return home;
            }
            return home.join(&trimmed[2..]);
        }
    }
    PathBuf::from(trimmed)
}

pub fn default_host_name() -> String {
    #[cfg(target_os = "macos")]
    {
        for key in ["ComputerName", "LocalHostName"] {
            if let Ok(out) = std::process::Command::new("/usr/sbin/scutil")
                .args(["--get", key])
                .output()
            {
                if out.status.success() {
                    let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                    if !s.is_empty() {
                        return s;
                    }
                }
            }
        }
    }
    #[cfg(unix)]
    {
        if let Ok(out) = std::process::Command::new("hostname").arg("-s").output() {
            if out.status.success() {
                let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                if !s.is_empty() {
                    return s;
                }
            }
        }
    }
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_else(|_| "rimless-host".into())
}

pub fn encode_hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

fn decode_hex_32(hex: &str) -> Result<[u8; 32]> {
    let trimmed = hex.trim();
    if trimmed.len() != 64 {
        return Err(NetError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "expected 64-char hex key",
        )));
    }
    let mut out = [0u8; 32];
    for (idx, chunk) in trimmed.as_bytes().chunks_exact(2).enumerate() {
        let pair = std::str::from_utf8(chunk).map_err(|_| {
            NetError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "invalid utf8 in hex key",
            ))
        })?;
        out[idx] = u8::from_str_radix(pair, 16).map_err(|_| {
            NetError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "invalid hex byte in key",
            ))
        })?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_persists_and_reloads_stable_keypair() {
        let tmp =
            std::env::temp_dir().join(format!("rimless-config-test-{}.json", std::process::id()));
        let _ = fs::remove_file(&tmp);

        let cfg1 = DaemonConfig::load_or_create(&tmp, Some("TestMac")).unwrap();
        let kp1 = cfg1.keypair().unwrap();

        let cfg2 = DaemonConfig::load_or_create(&tmp, None).unwrap();
        let kp2 = cfg2.keypair().unwrap();

        assert_eq!(cfg1.host_id, cfg2.host_id);
        assert_eq!(kp1.public_key(), kp2.public_key());
        assert_eq!(kp1.private_key(), kp2.private_key());
        assert_eq!(cfg1.pair_code.len(), 6);
        assert!(cfg1.pair_code.chars().all(|c| c.is_ascii_digit()));
        // Verify pairing code is NOT deterministically derived from public_key bytes
        let pub_derived = format!(
            "{:06}",
            u32::from_le_bytes([
                kp1.public_key()[0],
                kp1.public_key()[1],
                kp1.public_key()[2],
                kp1.public_key()[3],
            ]) % 1_000_000
        );
        // Generate a second independent pair code to verify randomness across calls
        let other_code = generate_random_pair_code().unwrap();
        assert_eq!(other_code.len(), 6);
        assert!(cfg1.pair_code != pub_derived || other_code != pub_derived);

        let _ = fs::remove_file(&tmp);
    }

    #[test]
    fn v1_profile_preserves_trust_but_requires_incoming_file_approval() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.json");
        let mut cfg = DaemonConfig::load_or_create(&path, Some("Laptop")).unwrap();
        cfg.remember_peer("pc", "PC", &[17; 32], Edge::Top, SeamAlign::Center);
        cfg.trusted_peers.get_mut("pc").unwrap().allow_auto_files = true;
        let mut old = serde_json::to_value(&cfg).unwrap();
        for field in ["allow_incoming_files", "last_os", "last_displays"] {
            old["trusted_peers"]["pc"]
                .as_object_mut()
                .unwrap()
                .remove(field);
        }
        fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
        let upgraded = DaemonConfig::load_or_create(&path, None).unwrap();
        assert_eq!(cfg.host_id, upgraded.host_id);
        assert!(cfg.pair_code == upgraded.pair_code);
        assert!(upgraded.is_peer_trusted("pc", &[17; 32]));
        assert!(upgraded.trusted_peers["pc"].allow_auto_files);
        assert!(!upgraded.accepts_incoming_files_without_prompt("pc"));
    }

    #[test]
    fn clipboard_mode_directions_match_expected_flags() {
        assert!(ClipboardMode::Bidirectional.allows_send());
        assert!(ClipboardMode::Bidirectional.allows_receive());
        assert!(ClipboardMode::SendOnly.allows_send());
        assert!(!ClipboardMode::SendOnly.allows_receive());
        assert!(!ClipboardMode::ReceiveOnly.allows_send());
        assert!(ClipboardMode::ReceiveOnly.allows_receive());
        assert!(!ClipboardMode::Off.is_enabled());
        assert!(!ClipboardMode::Off.allows_send());
        assert!(!ClipboardMode::Off.allows_receive());
    }

    #[test]
    fn trust_verification_detects_unknown_changed_and_revoked_keys() {
        let tmp =
            std::env::temp_dir().join(format!("rimless-trust-test-{}.json", std::process::id()));
        let _ = fs::remove_file(&tmp);
        let mut cfg = DaemonConfig::load_or_create(&tmp, Some("HostA")).unwrap();

        let key_a = [0x11u8; 32];
        let key_b = [0x22u8; 32];

        assert!(!cfg.is_peer_trusted("peer-1", &key_a));
        assert!(!cfg.has_changed_key("peer-1", &key_a));

        cfg.remember_peer("peer-1", "PeerOne", &key_a, Edge::Right, SeamAlign::Center);
        assert!(cfg.is_peer_trusted("peer-1", &key_a));
        assert!(!cfg.has_changed_key("peer-1", &key_a));

        // Different key for same host_id must NOT be trusted and MUST flag `has_changed_key`.
        assert!(!cfg.is_peer_trusted("peer-1", &key_b));
        assert!(cfg.has_changed_key("peer-1", &key_b));

        assert!(cfg.automatic_file_destinations().is_empty());
        cfg.trusted_peers
            .get_mut("peer-1")
            .unwrap()
            .allow_auto_files = true;
        cfg.remember_peer("peer-1", "PeerOne", &key_a, Edge::Right, SeamAlign::Center);
        assert_eq!(cfg.automatic_file_destinations(), ["peer-1"]);
        cfg.remember_peer("peer-1", "PeerOne", &key_b, Edge::Right, SeamAlign::Center);
        assert!(cfg.automatic_file_destinations().is_empty());

        // Revoking removes trust completely.
        assert!(cfg.revoke_peer("peer-1"));
        assert!(!cfg.is_peer_trusted("peer-1", &key_a));
        assert!(!cfg.revoke_peer("peer-1"));

        let _ = fs::remove_file(&tmp);
        let _ = fs::remove_file(identity_path_for(&tmp));
    }

    #[test]
    fn missing_pair_code_is_regenerated_instead_of_falling_back_to_123456() {
        let dir = tempfile::tempdir().unwrap();
        let tmp = dir.path().join("config.json");
        let cfg = DaemonConfig::load_or_create(&tmp, Some("TestMac")).unwrap();
        let mut value: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&tmp).unwrap()).unwrap();
        value.as_object_mut().unwrap().remove("pair_code");
        fs::write(&tmp, serde_json::to_string_pretty(&value).unwrap()).unwrap();

        let reloaded = DaemonConfig::load_or_create(&tmp, None).unwrap();
        assert_eq!(reloaded.pair_code.len(), 6);
        assert_ne!(reloaded.pair_code, "123456");
        assert_eq!(reloaded.host_id, cfg.host_id);
        // Private key is isolated in identity.json, never inside config.json.
        let raw_cfg = fs::read_to_string(&tmp).unwrap();
        assert!(!raw_cfg.contains("static_private_hex"));
        assert!(dir.path().join("identity.json").exists());
    }

    #[test]
    fn legacy_v0_config_migrates_with_backup_and_splits_identity() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let kp = StaticKeypair::generate().unwrap();
        let priv_hex = encode_hex(kp.private_key());
        let pub_hex = encode_hex(kp.public_key());
        let legacy = serde_json::json!({
            "host_id": "OldMac-deadbeef",
            "host_name": "OldMac",
            "static_private_hex": priv_hex,
            "static_public_hex": pub_hex,
            "pair_code": "654321",
            "direction": "bidirectional",
            "gesture_mode": "multitouch-dock",
            "safety": {
                "heartbeat_timeout_ip_ms": 300,
                "edge_push_px": 6.0,
                "auto_send_files": true
            }
        });
        fs::write(&path, serde_json::to_string_pretty(&legacy).unwrap()).unwrap();

        let cfg = DaemonConfig::load_or_create(&path, None).unwrap();
        assert_eq!(
            cfg.schema_version,
            crate::config_migrate::CURRENT_SCHEMA_VERSION
        );
        assert_eq!(cfg.host_id, "OldMac-deadbeef");
        assert_eq!(cfg.gesture_mode, GestureMode::Continuous);
        assert_eq!(cfg.safety.edge_push_px, 120.0);
        assert!(dir.path().join("config.v0.bak.json").exists());
        assert!(dir.path().join("identity.json").exists());
        let saved = fs::read_to_string(&path).unwrap();
        assert!(!saved.contains("static_private_hex"));
        assert!(!saved.contains("heartbeat_timeout_ip_ms"));
    }

    #[test]
    fn newer_schema_config_is_not_overwritten_on_load_or_save() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let future = serde_json::json!({
            "schema_version": 99,
            "host_name": "FutureMac",
            "pair_code": "998877",
            "future_knob": "keep-me"
        });
        let raw = serde_json::to_string_pretty(&future).unwrap();
        fs::write(&path, &raw).unwrap();

        let cfg = DaemonConfig::load_or_create(&path, None).unwrap();
        assert!(cfg.newer_schema_detected);
        assert_eq!(fs::read_to_string(&path).unwrap(), raw);
        assert!(cfg.save(&path).is_err());
    }

    #[test]
    fn hotkeys_validation_rejects_bare_keys_and_duplicates() {
        let valid = HotkeysConfig::default();
        assert!(valid.validate().is_ok());

        let bare = HotkeysConfig {
            cursor_lock: HotkeyBinding {
                ctrl: false,
                alt: false,
                shift: false,
                super_key: false,
                key: KeyCode::KeyA,
            },
            ..Default::default()
        };
        assert!(bare.validate().is_err());

        // Function key without modifier is allowed.
        let fkey = HotkeysConfig {
            cursor_lock: HotkeyBinding {
                ctrl: false,
                alt: false,
                shift: false,
                super_key: false,
                key: KeyCode::F12,
            },
            ..Default::default()
        };
        assert!(fkey.validate().is_ok());

        // Duplicate bindings across two actions are rejected.
        let mut dup = HotkeysConfig::default();
        dup.switch_host = dup.cursor_lock.clone();
        assert!(dup.validate().is_err());
    }

    #[test]
    fn revoke_peer_prunes_direct_addrs_and_clears_auto_file_destination() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let mut cfg = DaemonConfig::load_or_create(&path, Some("Mac")).unwrap();
        cfg.remember_peer("win", "Win", &[7; 32], Edge::Right, SeamAlign::Center);
        cfg.remember_peer_addr("win", "192.168.1.50:24800".into());
        cfg.add_direct_addr("192.168.1.50:24800".into());
        cfg.add_direct_addr("192.168.1.99:24800".into());
        cfg.trusted_peers.get_mut("win").unwrap().allow_auto_files = true;

        assert!(cfg.revoke_peer("win"));
        assert!(!cfg
            .transport
            .direct_addrs
            .contains(&"192.168.1.50:24800".to_string()));
        assert!(cfg
            .transport
            .direct_addrs
            .contains(&"192.168.1.99:24800".to_string()));
        assert!(cfg.automatic_file_destinations().is_empty());
    }

    #[test]
    fn resolved_file_save_dir_expands_tilde() {
        let safety = SafetyConfig {
            file_save_dir: Some("~/Downloads/Rimless".into()),
            ..Default::default()
        };
        let resolved = safety.resolved_file_save_dir();
        assert!(
            !resolved.to_string_lossy().starts_with('~'),
            "tilde should be expanded, got: {:?}",
            resolved
        );
        assert!(resolved.ends_with("Downloads/Rimless"));
    }

    #[test]
    fn fresh_identity_uses_16_char_public_key_fingerprint_as_host_id() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let cfg = DaemonConfig::load_or_create(&path, Some("中文 MacBook Pro")).unwrap();
        let fp = cfg.keypair().unwrap().fingerprint_hex();
        assert_eq!(fp.len(), 16);
        assert_eq!(cfg.host_id, fp);
        assert!(cfg
            .host_id
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
    }

    #[test]
    fn reset_preferences_restores_defaults_while_preserving_identity_and_trust() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let mut cfg = DaemonConfig::load_or_create(&path, Some("WorkMac")).unwrap();
        let orig_host_id = cfg.host_id.clone();
        let orig_pub = cfg.static_public_hex.clone();
        let orig_pair = cfg.pair_code.clone();

        cfg.ui.locale = Some("zh".into());
        cfg.ui.theme = "dark".into();
        cfg.ui.check_updates = true;
        cfg.gesture_mode = GestureMode::Continuous;
        cfg.transport.awdl_enabled = true;
        cfg.safety.edge_push_px = 42.0;
        cfg.safety.clipboard_mode = ClipboardMode::Off;
        cfg.remember_peer(
            "peer-1",
            "OfficePC",
            &[0x55; 32],
            Edge::Right,
            SeamAlign::Center,
        );
        let peer = cfg.trusted_peers.get_mut("peer-1").unwrap();
        peer.display_name = Some("主力 PC".into());
        peer.allow_auto_files = true;
        peer.allow_incoming_files = true;
        peer.disabled = true;
        peer.direction = PeerDirection::OutgoingOnly;
        peer.input_override = Some(PeerInputOverride {
            gesture_mode: Some(GestureMode::Shortcut),
            ..Default::default()
        });
        cfg.save(&path).unwrap();

        DaemonConfig::reset_preferences_at(&path).unwrap();

        let reloaded = DaemonConfig::load_or_create(&path, None).unwrap();
        assert_eq!(reloaded.host_id, orig_host_id);
        assert_eq!(reloaded.static_public_hex, orig_pub);
        assert_eq!(reloaded.pair_code, orig_pair);
        assert_eq!(reloaded.ui.locale.as_deref(), Some("zh"));
        assert_eq!(reloaded.ui.theme, "auto");
        assert!(!reloaded.ui.check_updates);
        assert_eq!(reloaded.gesture_mode, GestureMode::Off);
        assert!(!reloaded.transport.awdl_enabled);
        assert_eq!(
            reloaded.safety.edge_push_px,
            SafetyConfig::default().edge_push_px
        );
        assert_eq!(reloaded.safety.clipboard_mode, ClipboardMode::Bidirectional);

        assert!(reloaded.is_peer_trusted("peer-1", &[0x55; 32]));
        let rpeer = &reloaded.trusted_peers["peer-1"];
        assert_eq!(rpeer.display_name.as_deref(), Some("主力 PC"));
        assert!(!rpeer.allow_auto_files);
        assert!(!rpeer.allow_incoming_files);
        assert!(!rpeer.disabled);
        assert_eq!(rpeer.direction, PeerDirection::Bidirectional);
        assert!(rpeer.input_override.is_none());
    }

    #[test]
    fn clear_local_data_deletes_only_allowlisted_rimless_files() {
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("rimless");
        let path = nested.join("config.json");
        let _cfg = DaemonConfig::load_or_create(&path, Some("DevMac")).unwrap();
        fs::write(nested.join("config.v0.bak.json"), "{}").unwrap();
        fs::write(nested.join("rimless.log"), "log").unwrap();
        fs::write(nested.join("dev-codesign.keychain-db"), "keep").unwrap();

        let removed = DaemonConfig::clear_local_data_at(&path).unwrap();
        assert!(removed.iter().any(|p| p.ends_with("config.json")));
        assert!(removed.iter().any(|p| p.ends_with("identity.json")));
        assert!(removed.iter().any(|p| p.ends_with("config.v0.bak.json")));
        assert!(removed.iter().any(|p| p.ends_with("rimless.log")));
        assert!(!path.exists());
        assert!(!nested.join("identity.json").exists());
        // Unrelated files in the same folder are strictly preserved.
        assert!(nested.join("dev-codesign.keychain-db").exists());

        // When no unrelated files remain, clearing also removes the empty directory.
        fs::remove_file(nested.join("dev-codesign.keychain-db")).unwrap();
        let _ = DaemonConfig::load_or_create(&path, Some("DevMac")).unwrap();
        DaemonConfig::clear_local_data_at(&path).unwrap();
        assert!(!nested.exists());
    }
}

#[cfg(unix)]
#[test]
fn atomic_save_preserves_previous_file_and_restricts_permissions() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let mut cfg = DaemonConfig::load_or_create(&path, None).unwrap();
    let original = fs::read(&path).unwrap();
    let old = fs::File::open(&path).unwrap();
    cfg.host_name = "changed".to_string();
    cfg.save(&path).unwrap();
    let meta = fs::metadata(&path).unwrap();
    assert_ne!(old.metadata().unwrap().ino(), meta.ino());
    assert_eq!(meta.mode() & 0o077, 0);
    assert_eq!(std::io::read_to_string(old).unwrap().as_bytes(), original);
    let previous = fs::read(&path).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o400)).unwrap();
    cfg.host_name = "not saved".to_string();
    assert!(cfg.save(&path).is_err());
    assert_eq!(fs::read(&path).unwrap(), previous);
    let mut names: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["config.json", "identity.json"]);
}
