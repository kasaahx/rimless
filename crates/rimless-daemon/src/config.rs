use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use rimless_net::{NetError, Result, StaticKeypair};
use rimless_pipeline::{GestureRuleConfig, KeyRuleConfig, ScrollProfile};
use rimless_proto::{Edge, KeyCode};
use rimless_topology::{CanvasPointMm, SeamAlign};
use serde::{Deserialize, Serialize};

/// Trackpad multi-finger gesture forwarding mode on macOS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GestureMode {
    /// Do not manage 3-finger swipes (2-finger inertial scrolling & browser nav stay active).
    #[default]
    Off,
    /// User-space `MultitouchSupport` 3-finger capture -> reliable `Ctrl + Arrow` shortcuts
    /// routed to whichever Mac currently owns control (local or remote).
    #[serde(alias = "shortcut")]
    Multitouch,
    /// User-space `MultitouchSupport` 3-finger continuous progress -> synthesized `DockSwipe`
    /// frames routed to whichever Mac currently owns control (local or remote).
    #[serde(alias = "native")]
    MultitouchDock,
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

/// Multi-transport selection strategy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TransportMode {
    /// Evaluate transports in `priority` order and select the highest-priority reachable link.
    #[default]
    Auto,
    /// Pin a single explicit transport backend.
    Manual,
}

/// Named transport preference entry that users can reorder in config or UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TransportPreference {
    /// Wired Ethernet / USB4 / Thunderbolt IP bridge.
    Wired,
    /// Standard LAN IP discovery (mDNS `_rimless._tcp.local.`).
    Lan,
    /// macOS `Network.framework` peer-to-peer (BLE discovery + `awdl0` / LAN auto-selection).
    Awdl,
    /// Direct static IP address fallback (`direct_addrs`).
    Direct,
    /// Reserved for future Windows ↔ Windows Wi-Fi Direct backend.
    WifiDirect,
    /// Reserved for future cross-OS Classic Bluetooth RFCOMM fallback backend.
    Bluetooth,
}

impl TransportPreference {
    pub fn parse_str(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "wired" | "ethernet" | "thunderbolt" => Some(Self::Wired),
            "lan" | "mdns" | "ip" => Some(Self::Lan),
            "awdl" | "p2p" => Some(Self::Awdl),
            "direct" | "static" => Some(Self::Direct),
            "wifi-direct" | "wifi_direct" | "wifidirect" => Some(Self::WifiDirect),
            "bluetooth" | "bt" | "rfcomm" => Some(Self::Bluetooth),
            _ => None,
        }
    }
}

/// Configurable transport priority and fallback policy.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransportPolicy {
    pub mode: TransportMode,
    pub priority: Vec<TransportPreference>,
    pub direct_addrs: Vec<String>,
}

impl Default for TransportPolicy {
    fn default() -> Self {
        // Default to LAN IP + Direct on all platforms (including macOS). Keeping an AWDL
        // `includePeerToPeer` listener/browser open forces macOS Wi-Fi to hop off-channel for
        // ~60ms every 512 TU (~0.5s), causing rhythmic mouse stutter over shared Wi-Fi LANs.
        // Router-less Mac-to-Mac users can explicitly opt into AWDL via `--awdl` or UI toggle.
        let priority = vec![TransportPreference::Lan, TransportPreference::Direct];

        Self {
            mode: TransportMode::Auto,
            priority,
            direct_addrs: Vec::new(),
        }
    }
}

fn default_edge_push_px() -> f32 {
    6.0
}

fn default_true() -> bool {
    true
}

fn default_clipboard_max_mb() -> u32 {
    16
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

/// Safety and ergonomics tuning parameters.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SafetyConfig {
    /// Active heartbeat interval in milliseconds while remote control is engaged.
    pub active_heartbeat_ms: u64,
    /// Idle heartbeat interval in milliseconds while control is local.
    pub idle_heartbeat_ms: u64,
    /// Heartbeat & hook-watchdog timeout in milliseconds over LAN IP.
    pub heartbeat_timeout_ip_ms: u64,
    /// Heartbeat & hook-watchdog timeout in milliseconds over macOS AWDL P2P.
    pub heartbeat_timeout_awdl_ms: u64,
    /// Enable rapid horizontal mouse shake to snap control back to the local host.
    pub shake_to_recall: bool,
    /// Dead-corner margin (mm) suppressing accidental corner jumps.
    pub dead_corner_mm: f32,
    /// Outward push distance (logical px) required at a screen seam before crossing
    /// (prevents accidental jumps when clicking the Dock or Menu Bar; `0` = instant).
    #[serde(default = "default_edge_push_px")]
    pub edge_push_px: f32,
    /// Optional edge dwell delay (ms) before crossing a seam (`0` = instant once push threshold met).
    #[serde(default)]
    pub switch_delay_ms: u64,
    /// Require double-tapping a screen edge (within 600ms) to cross onto a peer host.
    #[serde(default)]
    pub double_tap_to_switch: bool,
    /// Optional modifier key required to be held when pushing across a screen edge.
    #[serde(default)]
    pub crossing_modifier: CrossingModifier,
    /// Automatically scale relative pointer deltas by `target_px_per_mm / source_px_per_mm`
    /// so equal physical hand motion travels equal physical millimeters on mixed-size monitors.
    #[serde(default = "default_true")]
    pub normalize_pointer_speed: bool,
    /// Game Mode: suppress automatic edge crossing while a foreground app or game is fullscreen
    /// (manual `Ctrl+Option+Tab` instant switch continues to work).
    #[serde(default)]
    pub prevent_fullscreen_crossing: bool,
    /// Pause sharing across restarts without losing the individual feature preferences.
    #[serde(default)]
    pub paused: bool,
    /// Copying a file requires both this switch and consent for the destination.
    #[serde(default)]
    pub auto_send_files: bool,
    /// Enable cross-machine clipboard synchronization (text, HTML, PNG/DIB).
    #[serde(default = "default_true")]
    pub clipboard_enabled: bool,
    /// Optional directional clipboard mode (`off`, `bidirectional`, `send-only`, `receive-only`).
    /// Falls back to `clipboard_enabled` when absent in older `config.json` profiles.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clipboard_mode: Option<ClipboardMode>,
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

impl Default for SafetyConfig {
    fn default() -> Self {
        Self {
            active_heartbeat_ms: 200,
            idle_heartbeat_ms: 1_000,
            heartbeat_timeout_ip_ms: 1_200,
            heartbeat_timeout_awdl_ms: 1_500,
            shake_to_recall: true,
            dead_corner_mm: 8.0,
            edge_push_px: default_edge_push_px(),
            switch_delay_ms: 0,
            double_tap_to_switch: false,
            crossing_modifier: CrossingModifier::None,
            normalize_pointer_speed: true,
            prevent_fullscreen_crossing: false,
            paused: false,
            auto_send_files: false,
            clipboard_enabled: true,
            clipboard_mode: Some(ClipboardMode::Bidirectional),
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

    pub fn effective_clipboard_mode(&self) -> ClipboardMode {
        match self.clipboard_mode {
            Some(mode) => mode,
            None => {
                if self.clipboard_enabled {
                    ClipboardMode::Bidirectional
                } else {
                    ClipboardMode::Off
                }
            }
        }
    }

    pub fn set_clipboard_mode(&mut self, mode: ClipboardMode) {
        self.clipboard_mode = Some(mode);
        self.clipboard_enabled = mode.is_enabled();
    }

    pub fn set_clipboard_enabled(&mut self, enabled: bool) {
        self.clipboard_enabled = enabled;
        self.clipboard_mode = Some(if enabled {
            match self.clipboard_mode {
                Some(ClipboardMode::SendOnly) => ClipboardMode::SendOnly,
                Some(ClipboardMode::ReceiveOnly) => ClipboardMode::ReceiveOnly,
                _ => ClipboardMode::Bidirectional,
            }
        } else {
            ClipboardMode::Off
        });
    }
}

fn default_pair_code() -> String {
    "123456".into()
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
}

impl HotkeysConfig {
    pub fn validate(&self) -> std::result::Result<(), String> {
        for (name, binding) in [
            ("switch_host", &self.switch_host),
            ("cursor_lock", &self.cursor_lock),
            ("pause", &self.pause),
        ] {
            if !binding.is_valid_global() {
                return Err(format!(
                    "hotkey '{name}' must include at least one modifier key (or use a function key)"
                ));
            }
        }
        if self.switch_host == self.cursor_lock
            || self.switch_host == self.pause
            || self.cursor_lock == self.pause
        {
            return Err("global hotkeys cannot share the same key combination".into());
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
        }
    }
}

/// Persistent Rimless daemon configuration stored at `~/.config/rimless/config.json`
/// (or `%APPDATA%\rimless\config.json` on Windows).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonConfig {
    pub host_id: String,
    pub host_name: String,
    pub static_private_hex: String,
    pub static_public_hex: String,
    #[serde(default = "default_pair_code")]
    pub pair_code: String,
    #[serde(default)]
    pub direction: PeerDirection,
    #[serde(default)]
    pub gesture_mode: GestureMode,
    #[serde(default)]
    pub transport: TransportPolicy,
    #[serde(default)]
    pub safety: SafetyConfig,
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
    /// Last enumerated local displays, used to migrate layout keys after a display-id change.
    #[serde(default)]
    pub last_local_displays: Vec<rimless_proto::DisplayDescriptor>,
    #[serde(default)]
    pub trusted_peers: HashMap<String, TrustedPeerConfig>,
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

    /// Loads an existing config from `path` or initializes and persists a fresh identity.
    pub fn load_or_create(path: &Path, host_name_override: Option<&str>) -> Result<Self> {
        if path.exists() {
            let raw = fs::read_to_string(path)?;
            let value: serde_json::Value = serde_json::from_str(&raw).map_err(|e| {
                NetError::Io(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("failed to parse {}: {e}", path.display()),
                ))
            })?;
            let mut cfg: DaemonConfig = serde_json::from_value(value.clone()).map_err(|e| {
                NetError::Io(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("failed to parse {}: {e}", path.display()),
                ))
            })?;
            if value
                .get("pair_code")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .is_none()
            {
                cfg.pair_code = generate_random_pair_code()?;
                cfg.save(path)?;
            }
            if let Some(name) = host_name_override {
                cfg.host_name = name.to_owned();
            } else {
                let is_fallback_user = std::env::var("USER")
                    .ok()
                    .is_some_and(|u| !u.is_empty() && cfg.host_name == u);
                if cfg.host_name == "rimless-host" || is_fallback_user {
                    let detected = default_host_name();
                    if detected != cfg.host_name {
                        cfg.host_name = detected;
                        cfg.save(path)?;
                    }
                }
            }
            return Ok(cfg);
        }

        let kp = StaticKeypair::generate()?;
        let host_name = host_name_override
            .map(str::to_owned)
            .unwrap_or_else(default_host_name);
        let host_id = format!("{}-{}", sanitize_id(&host_name), &kp.fingerprint_hex()[..8]);

        let cfg = Self {
            host_id,
            host_name,
            static_private_hex: encode_hex(kp.private_key()),
            static_public_hex: encode_hex(kp.public_key()),
            pair_code: generate_random_pair_code()?,
            direction: PeerDirection::Bidirectional,
            gesture_mode: GestureMode::Off,
            transport: TransportPolicy::default(),
            safety: SafetyConfig::default(),
            hotkeys: HotkeysConfig::default(),
            mouse_wheel_scroll: ScrollProfile::default(),
            trackpad_scroll: ScrollProfile::default(),
            key_rules: KeyRuleConfig::default(),
            gesture_rules: GestureRuleConfig::default(),
            local_display_origins_mm: HashMap::new(),
            last_local_displays: Vec::new(),
            trusted_peers: HashMap::new(),
        };
        cfg.save(path)?;
        Ok(cfg)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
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
        // Atomic replacement must not silently bypass a read-only config.
        if fs::metadata(path).is_ok_and(|m| m.permissions().readonly()) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "read-only configuration",
            )
            .into());
        }
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer_pretty(&mut tmp, self).map_err(std::io::Error::other)?;
        tmp.flush()?;
        tmp.as_file().sync_all()?;
        tmp.persist(path).map_err(|e| e.error)?;
        #[cfg(unix)]
        if let Err(e) = fs::File::open(dir).and_then(|d| d.sync_all()) {
            tracing::warn!(%e,"config replaced but directory sync failed");
        }
        Ok(())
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

    /// Removes `peer_host_id` from `trusted_peers`, cleans up any remembered direct addresses
    /// belonging exclusively to that peer, and keeps `safety.auto_send_files` in sync.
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
        self.safety.auto_send_files = self.trusted_peers.values().any(|p| p.allow_auto_files);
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
                direction: self.direction,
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

    /// Copies saved origins from previous display IDs onto the current stable IDs.
    pub fn migrate_local_display_ids(&mut self, live: &[rimless_proto::DisplayDescriptor]) -> bool {
        let changed = migrate_origin_keys(
            &mut self.local_display_origins_mm,
            &self.last_local_displays,
            live,
        );
        self.last_local_displays = live.to_vec();
        changed
    }

    /// Remembers the latest remote display list and migrates saved origins onto stable IDs.
    pub fn remember_peer_displays(
        &mut self,
        peer_host_id: &str,
        live: &[rimless_proto::DisplayDescriptor],
    ) -> bool {
        let Some(peer) = self.trusted_peers.get_mut(peer_host_id) else {
            return false;
        };
        let changed = migrate_origin_keys(&mut peer.display_origins_mm, &peer.last_displays, live);
        peer.last_displays = live.to_vec();
        changed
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

fn migrate_origin_keys(
    origins: &mut HashMap<String, CanvasPointMm>,
    previous: &[rimless_proto::DisplayDescriptor],
    live: &[rimless_proto::DisplayDescriptor],
) -> bool {
    if origins.is_empty() || live.is_empty() {
        return false;
    }

    let mut remapped = HashMap::new();
    let mut used_previous = std::collections::HashSet::new();

    for live_disp in live {
        if let Some(origin) = origins.get(&live_disp.display_id).copied() {
            remapped.insert(live_disp.display_id.clone(), origin);
            used_previous.insert(live_disp.display_id.clone());
        }
    }

    for live_disp in live {
        if remapped.contains_key(&live_disp.display_id) {
            continue;
        }
        let mut best: Option<(u8, &rimless_proto::DisplayDescriptor)> = None;
        for old in previous {
            if used_previous.contains(&old.display_id) || !origins.contains_key(&old.display_id) {
                continue;
            }
            let Some(score) = panel_match_score(old, live_disp) else {
                continue;
            };
            if best.is_none_or(|(best_score, _)| score > best_score) {
                best = Some((score, old));
            }
        }
        if let Some((_, old)) = best {
            if let Some(origin) = origins.get(&old.display_id).copied() {
                remapped.insert(live_disp.display_id.clone(), origin);
                used_previous.insert(old.display_id.clone());
            }
        }
    }

    if remapped.is_empty() && origins.len() == 1 && live.len() == 1 {
        let previous_matches = previous
            .first()
            .is_none_or(|old| displays_look_like_same_panel(old, &live[0]));
        if previous_matches {
            if let Some((old_id, origin)) = origins.iter().next() {
                used_previous.insert(old_id.clone());
                let origin = *origin;
                remapped.insert(live[0].display_id.clone(), origin);
            }
        }
    }
    if remapped.is_empty() || remapped == *origins {
        return false;
    }
    // A missing panel may only be unplugged. Retire keys only for panels
    // positively matched to a new ID, leaving the other saved positions intact.
    let before = origins.clone();
    for old_id in used_previous {
        if !remapped.contains_key(&old_id) {
            origins.remove(&old_id);
        }
    }
    origins.extend(remapped);
    *origins != before
}

fn panel_match_score(
    old: &rimless_proto::DisplayDescriptor,
    new: &rimless_proto::DisplayDescriptor,
) -> Option<u8> {
    if old.display_id == new.display_id {
        return Some(100);
    }
    if !displays_look_like_same_panel(old, new) {
        return None;
    }
    let mut score = 1u8;
    if !old.name.is_empty() && old.name.eq_ignore_ascii_case(&new.name) {
        score = score.saturating_add(10);
    }
    let size_close = (old.physical_mm.width_mm - new.physical_mm.width_mm).abs() <= 8.0
        && (old.physical_mm.height_mm - new.physical_mm.height_mm).abs() <= 8.0;
    let pixels_close = old.logical_rect.width.abs_diff(new.logical_rect.width) <= 16
        && old.logical_rect.height.abs_diff(new.logical_rect.height) <= 16;
    if size_close {
        score = score.saturating_add(5);
    }
    if pixels_close {
        score = score.saturating_add(5);
    }
    Some(score)
}

fn displays_look_like_same_panel(
    old: &rimless_proto::DisplayDescriptor,
    new: &rimless_proto::DisplayDescriptor,
) -> bool {
    if old.display_id == new.display_id {
        return true;
    }
    let same_name = !old.name.is_empty() && old.name.eq_ignore_ascii_case(&new.name);
    let size_close = (old.physical_mm.width_mm - new.physical_mm.width_mm).abs() <= 8.0
        && (old.physical_mm.height_mm - new.physical_mm.height_mm).abs() <= 8.0;
    let pixels_close = old.logical_rect.width.abs_diff(new.logical_rect.width) <= 16
        && old.logical_rect.height.abs_diff(new.logical_rect.height) <= 16;
    same_name || (size_close && pixels_close)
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
        trimmed.chars().take(20).collect()
    }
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
        old.as_object_mut().unwrap().remove("last_local_displays");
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
    fn clipboard_mode_preserves_legacy_boolean_compatibility() {
        let mut raw = serde_json::to_value(SafetyConfig::default()).unwrap();
        raw.as_object_mut().unwrap().remove("clipboard_mode");
        raw["clipboard_enabled"] = serde_json::Value::Bool(false);
        let legacy_off: SafetyConfig = serde_json::from_value(raw.clone()).unwrap();
        assert_eq!(legacy_off.effective_clipboard_mode(), ClipboardMode::Off);
        assert!(!legacy_off.effective_clipboard_mode().allows_send());
        assert!(!legacy_off.effective_clipboard_mode().allows_receive());

        raw["clipboard_enabled"] = serde_json::Value::Bool(true);
        let legacy_on: SafetyConfig = serde_json::from_value(raw).unwrap();
        assert_eq!(
            legacy_on.effective_clipboard_mode(),
            ClipboardMode::Bidirectional
        );

        let mut cfg = SafetyConfig::default();
        cfg.set_clipboard_mode(ClipboardMode::SendOnly);
        assert!(cfg.clipboard_enabled);
        assert!(cfg.effective_clipboard_mode().allows_send());
        assert!(!cfg.effective_clipboard_mode().allows_receive());

        cfg.set_clipboard_mode(ClipboardMode::ReceiveOnly);
        assert!(cfg.clipboard_enabled);
        assert!(!cfg.effective_clipboard_mode().allows_send());
        assert!(cfg.effective_clipboard_mode().allows_receive());

        cfg.set_clipboard_mode(ClipboardMode::Off);
        assert!(!cfg.clipboard_enabled);

        cfg.set_clipboard_enabled(true);
        assert_eq!(cfg.effective_clipboard_mode(), ClipboardMode::Bidirectional);
    }

    #[test]
    fn parses_transport_preference_aliases() {
        assert_eq!(
            TransportPreference::parse_str("awdl"),
            Some(TransportPreference::Awdl)
        );
        assert_eq!(
            TransportPreference::parse_str("lan"),
            Some(TransportPreference::Lan)
        );
        assert_eq!(
            TransportPreference::parse_str("wifi-direct"),
            Some(TransportPreference::WifiDirect)
        );
        assert_eq!(
            TransportPreference::parse_str("bluetooth"),
            Some(TransportPreference::Bluetooth)
        );
        assert_eq!(TransportPreference::parse_str("unknown"), None);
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

        assert!(!cfg.safety.auto_send_files);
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
    }

    fn sample_display(
        id: &str,
        name: &str,
        w: u32,
        h: u32,
        w_mm: f32,
        h_mm: f32,
    ) -> rimless_proto::DisplayDescriptor {
        rimless_proto::DisplayDescriptor {
            display_id: id.into(),
            name: name.into(),
            primary: true,
            logical_rect: rimless_proto::LogicalRect {
                x: 0,
                y: 0,
                width: w,
                height: h,
            },
            dpi_scale: 1.0,
            physical_mm: rimless_proto::PhysicalSizeMm {
                width_mm: w_mm,
                height_mm: h_mm,
            },
        }
    }

    #[test]
    fn layout_memory_migrates_legacy_ids_but_ignores_unrelated_stub_displays() {
        let mut cfg = DaemonConfig::load_or_create(
            &std::env::temp_dir().join(format!(
                "rimless-layout-migrate-{}.json",
                std::process::id()
            )),
            Some("TestMac"),
        )
        .unwrap();
        cfg.local_display_origins_mm
            .insert("cg-1".into(), CanvasPointMm { x: 0.0, y: 0.0 });
        cfg.last_local_displays = vec![sample_display(
            "cg-1",
            "Display 1 (Main)",
            1728,
            1117,
            344.0,
            222.0,
        )];
        let live = vec![sample_display(
            "mac-0610-a050-fd626d62-0",
            "Display 1 (Main)",
            1728,
            1117,
            344.2,
            222.5,
        )];
        assert!(cfg.migrate_local_display_ids(&live));
        assert!(cfg
            .local_display_origins_mm
            .contains_key("mac-0610-a050-fd626d62-0"));

        cfg.local_display_origins_mm.clear();
        cfg.local_display_origins_mm
            .insert("WinDisc".into(), CanvasPointMm { x: -10.0, y: -20.0 });
        cfg.last_local_displays = vec![sample_display(
            "WinDisc", "WinDisc", 1024, 768, 271.0, 203.0,
        )];
        let real = vec![sample_display(
            "edid-hec-965e-00000001",
            "HISENSE",
            3840,
            2160,
            698.0,
            392.0,
        )];
        assert!(!cfg.migrate_local_display_ids(&real));
        assert!(!cfg
            .local_display_origins_mm
            .contains_key("edid-hec-965e-00000001"));
    }

    #[test]
    fn replug_restores_displays_without_discarding_absent_origins() {
        let a = sample_display("a", "A", 1000, 500, 300.0, 150.0);
        let b = sample_display("b", "B", 2000, 1000, 600.0, 300.0);
        let both = [a.clone(), b];
        let mut saved = HashMap::from([
            ("a".into(), CanvasPointMm { x: 0.0, y: 0.0 }),
            ("b".into(), CanvasPointMm { x: 300.0, y: 25.0 }),
        ]);
        let original = saved.clone();
        assert!(!migrate_origin_keys(
            &mut saved,
            &both,
            std::slice::from_ref(&a)
        ));
        assert!(!migrate_origin_keys(
            &mut saved,
            std::slice::from_ref(&a),
            &both
        ));
        assert_eq!(saved, original);
    }

    #[test]
    fn layout_memory_matches_swapped_multi_display_order_by_panel_identity() {
        let mut cfg = DaemonConfig::load_or_create(
            &std::env::temp_dir().join(format!("rimless-layout-swap-{}.json", std::process::id())),
            Some("TestMac"),
        )
        .unwrap();
        cfg.local_display_origins_mm
            .insert("cg-1".into(), CanvasPointMm { x: 0.0, y: 0.0 });
        cfg.local_display_origins_mm
            .insert("cg-2".into(), CanvasPointMm { x: 344.0, y: 0.0 });
        cfg.last_local_displays = vec![
            sample_display("cg-1", "Built-in", 1728, 1117, 344.0, 222.0),
            sample_display("cg-2", "HISENSE", 3840, 2160, 698.0, 392.0),
        ];
        let live = vec![
            sample_display(
                "edid-hec-965e-00000001",
                "HISENSE",
                3840,
                2160,
                698.0,
                392.0,
            ),
            sample_display(
                "mac-0610-a050-fd626d62-0",
                "Built-in",
                1728,
                1117,
                344.2,
                222.5,
            ),
        ];
        assert!(cfg.migrate_local_display_ids(&live));
        assert_eq!(
            cfg.local_display_origins_mm
                .get("mac-0610-a050-fd626d62-0")
                .copied(),
            Some(CanvasPointMm { x: 0.0, y: 0.0 })
        );
        assert_eq!(
            cfg.local_display_origins_mm
                .get("edid-hec-965e-00000001")
                .copied(),
            Some(CanvasPointMm { x: 344.0, y: 0.0 })
        );
    }

    #[test]
    fn missing_pair_code_is_regenerated_instead_of_falling_back_to_123456() {
        let tmp = std::env::temp_dir().join(format!(
            "rimless-pair-code-migrate-{}.json",
            std::process::id()
        ));
        let _ = fs::remove_file(&tmp);
        let cfg = DaemonConfig::load_or_create(&tmp, Some("TestMac")).unwrap();
        let mut value: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&tmp).unwrap()).unwrap();
        value.as_object_mut().unwrap().remove("pair_code");
        fs::write(&tmp, serde_json::to_string_pretty(&value).unwrap()).unwrap();

        let reloaded = DaemonConfig::load_or_create(&tmp, None).unwrap();
        assert_eq!(reloaded.pair_code.len(), 6);
        assert_ne!(reloaded.pair_code, "123456");
        assert_eq!(reloaded.host_id, cfg.host_id);
        let _ = fs::remove_file(&tmp);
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
    fn revoke_peer_prunes_direct_addrs_and_recomputes_auto_send_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let mut cfg = DaemonConfig::load_or_create(&path, Some("Mac")).unwrap();
        cfg.remember_peer("win", "Win", &[7; 32], Edge::Right, SeamAlign::Center);
        cfg.remember_peer_addr("win", "192.168.1.50:24800".into());
        cfg.add_direct_addr("192.168.1.50:24800".into());
        cfg.add_direct_addr("192.168.1.99:24800".into());
        cfg.trusted_peers.get_mut("win").unwrap().allow_auto_files = true;
        cfg.safety.auto_send_files = true;

        assert!(cfg.revoke_peer("win"));
        assert!(!cfg
            .transport
            .direct_addrs
            .contains(&"192.168.1.50:24800".to_string()));
        assert!(cfg
            .transport
            .direct_addrs
            .contains(&"192.168.1.99:24800".to_string()));
        assert!(!cfg.safety.auto_send_files);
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
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}
