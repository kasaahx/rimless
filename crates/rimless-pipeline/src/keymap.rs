use std::collections::{HashMap, HashSet};

use rimless_proto::{KeyCode, KeyState, OsKind, PhysicalKey};
use serde::{Deserialize, Serialize};

fn default_true() -> bool {
    true
}

/// Which OS direction a shortcut/chord rule applies to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DirectionScope {
    /// Applies to every peer regardless of OS.
    Any,
    /// Applies whenever `source_os != target_os`.
    #[default]
    CrossOs,
    /// Applies only when controlling a Windows host from macOS.
    MacToWindows,
    /// Applies only when controlling a macOS host from Windows.
    WindowsToMac,
    /// Applies only when `source_os == target_os`.
    SameOs,
}

impl DirectionScope {
    pub fn matches(self, source_os: OsKind, target_os: OsKind) -> bool {
        match self {
            DirectionScope::Any => true,
            DirectionScope::CrossOs => source_os != target_os,
            DirectionScope::MacToWindows => {
                source_os == OsKind::MacOS && target_os == OsKind::Windows
            }
            DirectionScope::WindowsToMac => {
                source_os == OsKind::Windows && target_os == OsKind::MacOS
            }
            DirectionScope::SameOs => source_os == target_os,
        }
    }
}

/// Modifier mask used by [`ChordSpec`] for matching raw source modifiers or synthesizing
/// target modifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ModMask {
    #[serde(default)]
    pub ctrl: bool,
    #[serde(default)]
    pub alt: bool,
    #[serde(default)]
    pub shift: bool,
    #[serde(default)]
    pub super_key: bool,
}

impl ModMask {
    pub fn from_held_keys(held: &HashSet<KeyCode>) -> Self {
        Self {
            ctrl: held.contains(&KeyCode::ControlLeft) || held.contains(&KeyCode::ControlRight),
            alt: held.contains(&KeyCode::AltLeft) || held.contains(&KeyCode::AltRight),
            shift: held.contains(&KeyCode::ShiftLeft) || held.contains(&KeyCode::ShiftRight),
            super_key: held.contains(&KeyCode::SuperLeft) || held.contains(&KeyCode::SuperRight),
        }
    }

    pub fn is_empty(self) -> bool {
        !self.ctrl && !self.alt && !self.shift && !self.super_key
    }

    pub fn to_left_keycodes(self) -> Vec<KeyCode> {
        let mut out = Vec::with_capacity(4);
        if self.ctrl {
            out.push(KeyCode::ControlLeft);
        }
        if self.alt {
            out.push(KeyCode::AltLeft);
        }
        if self.shift {
            out.push(KeyCode::ShiftLeft);
        }
        if self.super_key {
            out.push(KeyCode::SuperLeft);
        }
        out
    }

    fn contains_modifier_key(self, code: KeyCode) -> bool {
        match code {
            KeyCode::ControlLeft | KeyCode::ControlRight => self.ctrl,
            KeyCode::AltLeft | KeyCode::AltRight => self.alt,
            KeyCode::ShiftLeft | KeyCode::ShiftRight => self.shift,
            KeyCode::SuperLeft | KeyCode::SuperRight => self.super_key,
            _ => false,
        }
    }
}

/// A concrete key combination (`mods + key`). Setting `mods` empty with a modifier `key`
/// (e.g. `KeyCode::ShiftLeft`) represents a clean single modifier tap — useful for Windows
/// Microsoft Pinyin / Sogou / Rime Chinese-English IME toggling.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChordSpec {
    #[serde(default)]
    pub mods: ModMask,
    pub key: KeyCode,
}

/// User-configurable shortcut / IME switching rule.
///
/// `trigger` is matched against the user's **raw physical keys** on the source keyboard
/// (independent of modifier remapping), and `target` is atomically emitted on the remote OS
/// while cleanly lifting any conflicting remote modifiers to guarantee zero stuck keys.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChordRule {
    pub id: String,
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub direction: DirectionScope,
    pub trigger: ChordSpec,
    pub target: ChordSpec,
    /// Optional case-insensitive foreground app substrings on the target OS; empty = all apps.
    #[serde(default)]
    pub app_filter: Vec<String>,
}

/// High-level cross-OS modifier mapping preset selected by the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum KeymapPresetMode {
    /// Match by key name: `Ctrl -> Ctrl`, `Option <-> Alt`, `Cmd <-> Win`.
    #[default]
    ByName,
    /// Match by thumb position beside Space: `Ctrl -> Ctrl`, `Cmd <-> Alt`, `Option <-> Win`.
    ByPosition,
    /// User-defined modifier remaps preserved independently of built-in presets.
    Custom,
}

/// Configurable 4-stage keyboard & IME mapping rules.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyRuleConfig {
    /// Active cross-OS modifier preset (`by-name`, `by-position`, or `custom`).
    /// When `None` (older configs), falls back to legacy `mac_to_windows_remaps` / `windows_to_mac_remaps`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset_mode: Option<KeymapPresetMode>,
    /// Stage 1: unconditional physical remaps applied to all peers (e.g. `CapsLock -> ControlLeft`).
    #[serde(default)]
    pub physical_remaps: HashMap<KeyCode, KeyCode>,
    /// Stage 2a: explicit per-key remaps when sending from macOS -> Windows (takes priority over
    /// `swap_super_control_cross_os`, e.g. `SuperLeft -> AltLeft`, `AltLeft -> SuperLeft`).
    #[serde(default)]
    pub mac_to_windows_remaps: HashMap<KeyCode, KeyCode>,
    /// Stage 2b: explicit per-key remaps when sending from Windows -> macOS (takes priority over
    /// `swap_super_control_cross_os`, e.g. `AltLeft -> SuperLeft`, `SuperLeft -> AltLeft`).
    #[serde(default)]
    pub windows_to_mac_remaps: HashMap<KeyCode, KeyCode>,
    /// Remembered user custom remaps for macOS -> Windows so switching to a built-in preset
    /// and back to `Custom` restores previous custom entries intact.
    #[serde(default)]
    pub custom_mac_to_windows_remaps: HashMap<KeyCode, KeyCode>,
    /// Remembered user custom remaps for Windows -> macOS.
    #[serde(default)]
    pub custom_windows_to_mac_remaps: HashMap<KeyCode, KeyCode>,
    /// Stage 3: optional legacy cross-OS swap of `Super` and `Control` for any key not explicitly
    /// overridden in Stage 2. Disabled by default so `Ctrl` always stays `Ctrl` across OSes.
    #[serde(default)]
    pub swap_super_control_cross_os: bool,
    /// Stage 3b: foreground app process/bundle substrings where native `Control` stays `Control`
    /// so terminal/IDE `Ctrl+C` SIGINT remains intact.
    #[serde(default = "default_preserve_native_ctrl_apps")]
    pub preserve_native_ctrl_apps: Vec<String>,
    /// Stage 4: user-configurable shortcut & IME switching chord rules.
    #[serde(default)]
    pub chord_rules: Vec<ChordRule>,
}

fn default_preserve_native_ctrl_apps() -> Vec<String> {
    vec![
        "windowsterminal".into(),
        "wt.exe".into(),
        "wezterm".into(),
        "alacritty".into(),
        "ghostty".into(),
        "iterm".into(),
        "terminal".into(),
        "code".into(),
        "cursor".into(),
    ]
}

impl Default for KeyRuleConfig {
    fn default() -> Self {
        Self {
            preset_mode: None,
            physical_remaps: HashMap::new(),
            mac_to_windows_remaps: HashMap::new(),
            windows_to_mac_remaps: HashMap::new(),
            custom_mac_to_windows_remaps: HashMap::new(),
            custom_windows_to_mac_remaps: HashMap::new(),
            swap_super_control_cross_os: false,
            preserve_native_ctrl_apps: default_preserve_native_ctrl_apps(),
            chord_rules: Vec::new(),
        }
    }
}

impl KeyRuleConfig {
    /// Preset: aligns physical thumb key positions between Mac and Windows keyboards
    /// (`Cmd <-> Alt`, `Option <-> Win`) while leaving `Ctrl` untouched.
    pub fn physical_position_preset() -> Self {
        let mut mac_to_win = HashMap::new();
        mac_to_win.insert(KeyCode::SuperLeft, KeyCode::AltLeft);
        mac_to_win.insert(KeyCode::SuperRight, KeyCode::AltRight);
        mac_to_win.insert(KeyCode::AltLeft, KeyCode::SuperLeft);
        mac_to_win.insert(KeyCode::AltRight, KeyCode::SuperRight);

        let mut win_to_mac = HashMap::new();
        win_to_mac.insert(KeyCode::AltLeft, KeyCode::SuperLeft);
        win_to_mac.insert(KeyCode::AltRight, KeyCode::SuperRight);
        win_to_mac.insert(KeyCode::SuperLeft, KeyCode::AltLeft);
        win_to_mac.insert(KeyCode::SuperRight, KeyCode::AltRight);

        Self {
            preset_mode: Some(KeymapPresetMode::ByPosition),
            physical_remaps: HashMap::new(),
            mac_to_windows_remaps: mac_to_win,
            windows_to_mac_remaps: win_to_mac,
            custom_mac_to_windows_remaps: HashMap::new(),
            custom_windows_to_mac_remaps: HashMap::new(),
            swap_super_control_cross_os: false,
            preserve_native_ctrl_apps: default_preserve_native_ctrl_apps(),
            chord_rules: Vec::new(),
        }
    }
}

fn is_modifier_keycode(code: KeyCode) -> bool {
    matches!(
        code,
        KeyCode::ControlLeft
            | KeyCode::ControlRight
            | KeyCode::AltLeft
            | KeyCode::AltRight
            | KeyCode::ShiftLeft
            | KeyCode::ShiftRight
            | KeyCode::SuperLeft
            | KeyCode::SuperRight
    )
}

/// Stateful app-aware key, modifier, and shortcut/IME chord translation engine.
///
/// Tracks every in-flight physical key AND exact remote held key state so that:
/// - Mid-keystroke foreground app switches never leak mismatched key releases.
/// - Matched chord/IME rules atomically release conflicting remote modifiers before emitting
///   the target chord (so `Mac Ctrl+Space -> Win Win+Space` or `Win Shift tap` never leaves
///   `Ctrl` or `Win` stuck on the remote machine).
#[derive(Debug, Clone)]
pub struct KeyRuleEngine {
    pub source_os: OsKind,
    pub target_os: OsKind,
    pub config: KeyRuleConfig,
    foreground_app: Option<String>,
    in_flight: HashMap<PhysicalKey, PhysicalKey>,
    raw_held: HashSet<KeyCode>,
    remote_held: HashSet<KeyCode>,
    suppressed_raw_releases: HashSet<KeyCode>,
}

impl KeyRuleEngine {
    pub fn new(source_os: OsKind, target_os: OsKind, config: KeyRuleConfig) -> Self {
        Self {
            source_os,
            target_os,
            config,
            foreground_app: None,
            in_flight: HashMap::new(),
            raw_held: HashSet::new(),
            remote_held: HashSet::new(),
            suppressed_raw_releases: HashSet::new(),
        }
    }

    pub fn set_config(&mut self, config: KeyRuleConfig) {
        self.config = config;
    }

    pub fn set_foreground_app(&mut self, app_id: Option<String>) {
        self.foreground_app = app_id.map(|s| s.to_ascii_lowercase());
    }

    pub fn foreground_app(&self) -> Option<&str> {
        self.foreground_app.as_deref()
    }

    pub fn clear_in_flight(&mut self) {
        self.in_flight.clear();
        self.raw_held.clear();
        self.remote_held.clear();
        self.suppressed_raw_releases.clear();
    }

    fn is_ctrl_preserved_app(&self) -> bool {
        let Some(app) = &self.foreground_app else {
            return false;
        };
        self.config
            .preserve_native_ctrl_apps
            .iter()
            .any(|pattern| app.contains(&pattern.to_ascii_lowercase()))
    }

    fn app_filter_matches(&self, filter: &[String]) -> bool {
        if filter.is_empty() {
            return true;
        }
        let Some(app) = &self.foreground_app else {
            return false;
        };
        filter
            .iter()
            .any(|pat| app.contains(&pat.to_ascii_lowercase()))
    }

    fn directional_remap(&self, code: KeyCode) -> Option<KeyCode> {
        match self.config.preset_mode {
            Some(KeymapPresetMode::ByName) => None,
            Some(KeymapPresetMode::ByPosition) => match (self.source_os, self.target_os) {
                (OsKind::MacOS, OsKind::Windows) | (OsKind::Windows, OsKind::MacOS) => match code {
                    KeyCode::SuperLeft => Some(KeyCode::AltLeft),
                    KeyCode::SuperRight => Some(KeyCode::AltRight),
                    KeyCode::AltLeft => Some(KeyCode::SuperLeft),
                    KeyCode::AltRight => Some(KeyCode::SuperRight),
                    _ => None,
                },
                _ => None,
            },
            Some(KeymapPresetMode::Custom) => match (self.source_os, self.target_os) {
                (OsKind::MacOS, OsKind::Windows) => {
                    if !self.config.custom_mac_to_windows_remaps.is_empty() {
                        self.config.custom_mac_to_windows_remaps.get(&code).copied()
                    } else {
                        self.config.mac_to_windows_remaps.get(&code).copied()
                    }
                }
                (OsKind::Windows, OsKind::MacOS) => {
                    if !self.config.custom_windows_to_mac_remaps.is_empty() {
                        self.config.custom_windows_to_mac_remaps.get(&code).copied()
                    } else {
                        self.config.windows_to_mac_remaps.get(&code).copied()
                    }
                }
                _ => None,
            },
            None => match (self.source_os, self.target_os) {
                (OsKind::MacOS, OsKind::Windows) => {
                    self.config.mac_to_windows_remaps.get(&code).copied()
                }
                (OsKind::Windows, OsKind::MacOS) => {
                    self.config.windows_to_mac_remaps.get(&code).copied()
                }
                _ => None,
            },
        }
    }

    fn map_key(&self, key: PhysicalKey) -> PhysicalKey {
        let PhysicalKey::Code(mut code) = key else {
            return key;
        };

        // Stage 1: global physical remap.
        if let Some(&remapped) = self.config.physical_remaps.get(&code) {
            code = remapped;
        }

        // Stage 2: explicit per-direction cross-OS remap (always takes precedence over Stage 3).
        if let Some(dir_mapped) = self.directional_remap(code) {
            return PhysicalKey::Code(dir_mapped);
        }

        // Stage 3: cross-OS semantic Super <-> Control mapping with terminal/IDE awareness.
        // Skipped when an explicit `ByName` or `ByPosition` preset is selected so neither
        // preset silently mutates Control into Super when legacy `swap_super_control_cross_os` is set.
        let cross_os = self.source_os != self.target_os;
        if cross_os
            && self.config.swap_super_control_cross_os
            && !matches!(
                self.config.preset_mode,
                Some(KeymapPresetMode::ByName | KeymapPresetMode::ByPosition)
            )
        {
            if !self.is_ctrl_preserved_app() {
                code = match code {
                    KeyCode::SuperLeft => KeyCode::ControlLeft,
                    KeyCode::SuperRight => KeyCode::ControlRight,
                    KeyCode::ControlLeft => KeyCode::SuperLeft,
                    KeyCode::ControlRight => KeyCode::SuperRight,
                    other => other,
                };
            } else if self.source_os == OsKind::MacOS && self.target_os == OsKind::Windows {
                code = match code {
                    KeyCode::SuperLeft => KeyCode::ControlLeft,
                    KeyCode::SuperRight => KeyCode::ControlRight,
                    other => other,
                };
            }
        }

        PhysicalKey::Code(code)
    }

    fn find_matching_chord(&self, raw_code: KeyCode, active_mods: ModMask) -> Option<ChordRule> {
        self.config
            .chord_rules
            .iter()
            .find(|rule| {
                rule.enabled
                    && rule.direction.matches(self.source_os, self.target_os)
                    && rule.trigger.key == raw_code
                    && rule.trigger.mods == active_mods
                    && self.app_filter_matches(&rule.app_filter)
            })
            .cloned()
    }

    fn emit_chord(&mut self, target: &ChordSpec) -> Vec<(PhysicalKey, KeyState)> {
        let mut out = Vec::new();

        // 1. Temporarily lift any currently-held remote modifiers that would conflict with `target.mods`.
        let to_lift: Vec<KeyCode> = self
            .remote_held
            .iter()
            .copied()
            .filter(|&k| is_modifier_keycode(k) && !target.mods.contains_modifier_key(k))
            .collect();
        for m in to_lift {
            self.remote_held.remove(&m);
            out.push((PhysicalKey::Code(m), KeyState::Released));
        }

        // 2. Press target modifiers not already held on the remote host.
        let mut temp_pressed_mods = Vec::new();
        for m in target.mods.to_left_keycodes() {
            if !self.remote_held.contains(&m) {
                self.remote_held.insert(m);
                temp_pressed_mods.push(m);
                out.push((PhysicalKey::Code(m), KeyState::Pressed));
            }
        }

        // 3. Emit a clean press + release tap of `target.key`.
        out.push((PhysicalKey::Code(target.key), KeyState::Pressed));
        out.push((PhysicalKey::Code(target.key), KeyState::Released));

        // 4. Release only the temporary target modifiers we pressed in step 2.
        for m in temp_pressed_mods.into_iter().rev() {
            self.remote_held.remove(&m);
            out.push((PhysicalKey::Code(m), KeyState::Released));
        }

        out
    }

    /// Translates an incoming physical key event into 0, 1, or more remote key events.
    ///
    /// Normal keys emit a single `(PhysicalKey, KeyState)` event; matched shortcut/IME chord
    /// rules atomically lift conflicting remote modifiers and emit the target chord without
    /// ever leaving modifiers stuck.
    pub fn translate_events(
        &mut self,
        key: PhysicalKey,
        state: KeyState,
    ) -> Vec<(PhysicalKey, KeyState)> {
        self.translate_events_traced(key, state).0
    }

    /// Same as [`Self::translate_events`], additionally returning the name of the rule or remap
    /// stage that transformed the key (if any) for live input inspection.
    pub fn translate_events_traced(
        &mut self,
        key: PhysicalKey,
        state: KeyState,
    ) -> (Vec<(PhysicalKey, KeyState)>, Option<String>) {
        let PhysicalKey::Code(raw_code) = key else {
            return (vec![(key, state)], None);
        };

        match state {
            KeyState::Pressed => {
                // Compute active raw modifiers BEFORE inserting `raw_code` so modifier+key chords
                // match cleanly while avoiding self-matching.
                let active_mods = ModMask::from_held_keys(&self.raw_held);
                self.raw_held.insert(raw_code);

                if let Some(rule) = self.find_matching_chord(raw_code, active_mods) {
                    // On macOS, CapsLock is a toggle `FlagsChanged` event (odd taps emit Pressed,
                    // even taps emit Released), so do not swallow the subsequent Released edge.
                    if !(raw_code == KeyCode::CapsLock && self.source_os == OsKind::MacOS) {
                        self.suppressed_raw_releases.insert(raw_code);
                    }
                    let rule_name = rule.name.clone();
                    return (self.emit_chord(&rule.target), Some(rule_name));
                }

                let mapped = if let Some(&existing) = self.in_flight.get(&key) {
                    existing
                } else {
                    let m = self.map_key(key);
                    self.in_flight.insert(key, m);
                    m
                };
                if let PhysicalKey::Code(mc) = mapped {
                    self.remote_held.insert(mc);
                }
                let reason = (mapped != key).then(|| "modifier-remap".to_owned());
                (vec![(mapped, KeyState::Pressed)], reason)
            }
            KeyState::Released => {
                self.raw_held.remove(&raw_code);

                if self.suppressed_raw_releases.remove(&raw_code) {
                    return (Vec::new(), Some("chord-release-suppressed".to_owned()));
                }

                // Special macOS CapsLock IME toggle handling: even taps emit `FlagsChanged` Released,
                // so fire the matching CapsLock chord rule on the toggle-off edge as well.
                if raw_code == KeyCode::CapsLock && self.source_os == OsKind::MacOS {
                    let active_mods = ModMask::from_held_keys(&self.raw_held);
                    if let Some(rule) = self.find_matching_chord(raw_code, active_mods) {
                        let rule_name = rule.name.clone();
                        return (self.emit_chord(&rule.target), Some(rule_name));
                    }
                }

                let mapped = self
                    .in_flight
                    .remove(&key)
                    .unwrap_or_else(|| self.map_key(key));
                if let PhysicalKey::Code(mc) = mapped {
                    // If a chord rule already lifted this modifier on the remote host, do not send
                    // a duplicate Release event.
                    if is_modifier_keycode(mc) && !self.remote_held.remove(&mc) {
                        return (Vec::new(), None);
                    }
                    self.remote_held.remove(&mc);
                }
                let reason = (mapped != key).then(|| "modifier-remap".to_owned());
                (vec![(mapped, KeyState::Released)], reason)
            }
        }
    }

    /// Single-key translation helper preserving backwards compatibility with non-chord callers.
    pub fn translate(&mut self, key: PhysicalKey, state: KeyState) -> PhysicalKey {
        match state {
            KeyState::Pressed => {
                if let Some(&existing) = self.in_flight.get(&key) {
                    return existing;
                }
                let mapped = self.map_key(key);
                self.in_flight.insert(key, mapped);
                mapped
            }
            KeyState::Released => self
                .in_flight
                .remove(&key)
                .unwrap_or_else(|| self.map_key(key)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_keeps_ctrl_as_ctrl_and_native_modifiers_cross_os() {
        let mut m2w = KeyRuleEngine::new(OsKind::MacOS, OsKind::Windows, KeyRuleConfig::default());
        assert_eq!(
            m2w.translate(PhysicalKey::Code(KeyCode::ControlLeft), KeyState::Pressed),
            PhysicalKey::Code(KeyCode::ControlLeft)
        );
        assert_eq!(
            m2w.translate(PhysicalKey::Code(KeyCode::AltLeft), KeyState::Pressed),
            PhysicalKey::Code(KeyCode::AltLeft)
        );
        assert_eq!(
            m2w.translate(PhysicalKey::Code(KeyCode::SuperLeft), KeyState::Pressed),
            PhysicalKey::Code(KeyCode::SuperLeft)
        );

        let mut w2m = KeyRuleEngine::new(OsKind::Windows, OsKind::MacOS, KeyRuleConfig::default());
        assert_eq!(
            w2m.translate(PhysicalKey::Code(KeyCode::ControlLeft), KeyState::Pressed),
            PhysicalKey::Code(KeyCode::ControlLeft)
        );
        assert_eq!(
            w2m.translate(PhysicalKey::Code(KeyCode::AltLeft), KeyState::Pressed),
            PhysicalKey::Code(KeyCode::AltLeft)
        );
        assert_eq!(
            w2m.translate(PhysicalKey::Code(KeyCode::SuperLeft), KeyState::Pressed),
            PhysicalKey::Code(KeyCode::SuperLeft)
        );
    }

    #[test]
    fn swaps_cmd_to_ctrl_in_browser_but_preserves_ctrl_in_terminal() {
        let cfg = KeyRuleConfig {
            swap_super_control_cross_os: true,
            ..Default::default()
        };
        let mut engine = KeyRuleEngine::new(OsKind::MacOS, OsKind::Windows, cfg);

        // Browser: Cmd -> Ctrl
        engine.set_foreground_app(Some("chrome.exe".into()));
        assert_eq!(
            engine.translate(PhysicalKey::Code(KeyCode::SuperLeft), KeyState::Pressed),
            PhysicalKey::Code(KeyCode::ControlLeft)
        );
        assert_eq!(
            engine.translate(PhysicalKey::Code(KeyCode::SuperLeft), KeyState::Released),
            PhysicalKey::Code(KeyCode::ControlLeft)
        );

        // Windows Terminal / Cursor / VS Code: native Ctrl stays ControlLeft (Ctrl+C SIGINT),
        // while Mac Cmd (`SuperLeft`) still maps to `ControlLeft` (Cmd+S/C/P works seamlessly!).
        engine.set_foreground_app(Some("WindowsTerminal.exe".into()));
        assert_eq!(
            engine.translate(PhysicalKey::Code(KeyCode::ControlLeft), KeyState::Pressed),
            PhysicalKey::Code(KeyCode::ControlLeft)
        );
        assert_eq!(
            engine.translate(PhysicalKey::Code(KeyCode::ControlLeft), KeyState::Released),
            PhysicalKey::Code(KeyCode::ControlLeft)
        );
        assert_eq!(
            engine.translate(PhysicalKey::Code(KeyCode::SuperLeft), KeyState::Pressed),
            PhysicalKey::Code(KeyCode::ControlLeft)
        );
        assert_eq!(
            engine.translate(PhysicalKey::Code(KeyCode::SuperLeft), KeyState::Released),
            PhysicalKey::Code(KeyCode::ControlLeft)
        );
    }

    #[test]
    fn mid_keystroke_app_switch_never_leaks_mismatched_release() {
        let cfg = KeyRuleConfig {
            swap_super_control_cross_os: true,
            ..Default::default()
        };
        let mut engine = KeyRuleEngine::new(OsKind::MacOS, OsKind::Windows, cfg);

        // Press SuperLeft while Chrome is focused -> emits ControlLeft down.
        engine.set_foreground_app(Some("chrome.exe".into()));
        assert_eq!(
            engine.translate(PhysicalKey::Code(KeyCode::SuperLeft), KeyState::Pressed),
            PhysicalKey::Code(KeyCode::ControlLeft)
        );

        // Focus shifts to WindowsTerminal BEFORE user releases SuperLeft!
        engine.set_foreground_app(Some("WindowsTerminal.exe".into()));

        // Releasing SuperLeft MUST still release ControlLeft, not SuperLeft.
        assert_eq!(
            engine.translate(PhysicalKey::Code(KeyCode::SuperLeft), KeyState::Released),
            PhysicalKey::Code(KeyCode::ControlLeft)
        );
    }

    #[test]
    fn physical_position_preset_maps_cmd_alt_and_win_option_cross_os_only() {
        let cfg = KeyRuleConfig::physical_position_preset();

        // Mac -> Windows: Cmd -> Alt, Option -> Win, Ctrl -> Ctrl
        let mut m2w = KeyRuleEngine::new(OsKind::MacOS, OsKind::Windows, cfg.clone());
        assert_eq!(
            m2w.translate_events(PhysicalKey::Code(KeyCode::SuperLeft), KeyState::Pressed),
            vec![(PhysicalKey::Code(KeyCode::AltLeft), KeyState::Pressed)]
        );
        assert_eq!(
            m2w.translate_events(PhysicalKey::Code(KeyCode::AltLeft), KeyState::Pressed),
            vec![(PhysicalKey::Code(KeyCode::SuperLeft), KeyState::Pressed)]
        );
        assert_eq!(
            m2w.translate_events(PhysicalKey::Code(KeyCode::ControlLeft), KeyState::Pressed),
            vec![(PhysicalKey::Code(KeyCode::ControlLeft), KeyState::Pressed)]
        );

        // Mac -> Mac: unaffected!
        let mut m2m = KeyRuleEngine::new(OsKind::MacOS, OsKind::MacOS, cfg);
        assert_eq!(
            m2m.translate_events(PhysicalKey::Code(KeyCode::SuperLeft), KeyState::Pressed),
            vec![(PhysicalKey::Code(KeyCode::SuperLeft), KeyState::Pressed)]
        );
    }

    #[test]
    fn ime_chord_rule_maps_mac_ctrl_space_to_win_space_without_stuck_modifiers() {
        let mut cfg = KeyRuleConfig::default();
        cfg.chord_rules.push(ChordRule {
            id: "ime-ctrl-space".into(),
            name: "Mac Ctrl+Space -> Win+Space".into(),
            enabled: true,
            direction: DirectionScope::MacToWindows,
            trigger: ChordSpec {
                mods: ModMask {
                    ctrl: true,
                    ..Default::default()
                },
                key: KeyCode::Space,
            },
            target: ChordSpec {
                mods: ModMask {
                    super_key: true,
                    ..Default::default()
                },
                key: KeyCode::Space,
            },
            app_filter: Vec::new(),
        });

        let mut engine = KeyRuleEngine::new(OsKind::MacOS, OsKind::Windows, cfg);

        // 1. Hold physical Ctrl -> under default config, remote receives ControlLeft down
        assert_eq!(
            engine.translate_events(PhysicalKey::Code(KeyCode::ControlLeft), KeyState::Pressed),
            vec![(PhysicalKey::Code(KeyCode::ControlLeft), KeyState::Pressed)]
        );

        // 2. Press Space -> chord lifts conflicting ControlLeft and emits clean Win+Space tap
        assert_eq!(
            engine.translate_events(PhysicalKey::Code(KeyCode::Space), KeyState::Pressed),
            vec![
                (PhysicalKey::Code(KeyCode::ControlLeft), KeyState::Released),
                (PhysicalKey::Code(KeyCode::SuperLeft), KeyState::Pressed),
                (PhysicalKey::Code(KeyCode::Space), KeyState::Pressed),
                (PhysicalKey::Code(KeyCode::Space), KeyState::Released),
                (PhysicalKey::Code(KeyCode::SuperLeft), KeyState::Released),
            ]
        );
        // Releasing Space is swallowed cleanly
        assert!(engine
            .translate_events(PhysicalKey::Code(KeyCode::Space), KeyState::Released)
            .is_empty());

        // 3. Releasing physical Ctrl does not emit a duplicate release since ControlLeft was already lifted
        assert!(engine
            .translate_events(PhysicalKey::Code(KeyCode::ControlLeft), KeyState::Released)
            .is_empty());
    }

    #[test]
    fn ime_chord_rule_lifts_conflicting_modifier_for_windows_shift_tap() {
        let mut cfg = KeyRuleConfig::physical_position_preset();
        cfg.chord_rules.push(ChordRule {
            id: "ime-shift-tap".into(),
            name: "Mac Ctrl+Space -> Win Shift Tap".into(),
            enabled: true,
            direction: DirectionScope::MacToWindows,
            trigger: ChordSpec {
                mods: ModMask {
                    ctrl: true,
                    ..Default::default()
                },
                key: KeyCode::Space,
            },
            target: ChordSpec {
                mods: ModMask::default(),
                key: KeyCode::ShiftLeft,
            },
            app_filter: Vec::new(),
        });

        let mut engine = KeyRuleEngine::new(OsKind::MacOS, OsKind::Windows, cfg);

        // Hold Ctrl -> remote receives ControlLeft down
        assert_eq!(
            engine.translate_events(PhysicalKey::Code(KeyCode::ControlLeft), KeyState::Pressed),
            vec![(PhysicalKey::Code(KeyCode::ControlLeft), KeyState::Pressed)]
        );

        // Press Space -> lifts ControlLeft FIRST, then emits pure ShiftLeft press+release!
        assert_eq!(
            engine.translate_events(PhysicalKey::Code(KeyCode::Space), KeyState::Pressed),
            vec![
                (PhysicalKey::Code(KeyCode::ControlLeft), KeyState::Released),
                (PhysicalKey::Code(KeyCode::ShiftLeft), KeyState::Pressed),
                (PhysicalKey::Code(KeyCode::ShiftLeft), KeyState::Released),
            ]
        );

        // Releasing Space -> swallowed; releasing Ctrl -> no duplicate release!
        assert!(engine
            .translate_events(PhysicalKey::Code(KeyCode::Space), KeyState::Released)
            .is_empty());
        assert!(engine
            .translate_events(PhysicalKey::Code(KeyCode::ControlLeft), KeyState::Released)
            .is_empty());
    }

    #[test]
    fn mac_capslock_ime_rule_fires_on_both_toggle_edges_without_toggling_win_capslock() {
        let mut cfg = KeyRuleConfig::default();
        cfg.chord_rules.push(ChordRule {
            id: "capslock-ime".into(),
            name: "Mac CapsLock -> Win Shift Tap".into(),
            enabled: true,
            direction: DirectionScope::MacToWindows,
            trigger: ChordSpec {
                mods: ModMask::default(),
                key: KeyCode::CapsLock,
            },
            target: ChordSpec {
                mods: ModMask::default(),
                key: KeyCode::ShiftLeft,
            },
            app_filter: Vec::new(),
        });

        let mut engine = KeyRuleEngine::new(OsKind::MacOS, OsKind::Windows, cfg);

        // First tap on macOS emits CapsLock FlagsChanged Pressed -> Win Shift tap
        assert_eq!(
            engine.translate_events(PhysicalKey::Code(KeyCode::CapsLock), KeyState::Pressed),
            vec![
                (PhysicalKey::Code(KeyCode::ShiftLeft), KeyState::Pressed),
                (PhysicalKey::Code(KeyCode::ShiftLeft), KeyState::Released),
            ]
        );
        // Second tap on macOS emits CapsLock FlagsChanged Released -> ALSO triggers Win Shift tap!
        assert_eq!(
            engine.translate_events(PhysicalKey::Code(KeyCode::CapsLock), KeyState::Released),
            vec![
                (PhysicalKey::Code(KeyCode::ShiftLeft), KeyState::Pressed),
                (PhysicalKey::Code(KeyCode::ShiftLeft), KeyState::Released),
            ]
        );
    }

    #[test]
    fn normal_ascii_typing_passes_through_unmodified_with_zero_stuck_keys() {
        let keys = [
            KeyCode::KeyR,
            KeyCode::KeyI,
            KeyCode::KeyM,
            KeyCode::KeyL,
            KeyCode::KeyE,
            KeyCode::KeyS,
            KeyCode::KeyS,
            KeyCode::Digit4,
            KeyCode::Digit2,
        ];
        for (src, dst) in [
            (OsKind::MacOS, OsKind::Windows),
            (OsKind::Windows, OsKind::MacOS),
        ] {
            let mut engine = KeyRuleEngine::new(src, dst, KeyRuleConfig::default());
            for &k in &keys {
                assert_eq!(
                    engine.translate_events(PhysicalKey::Code(k), KeyState::Pressed),
                    vec![(PhysicalKey::Code(k), KeyState::Pressed)]
                );
                assert_eq!(
                    engine.translate_events(PhysicalKey::Code(k), KeyState::Released),
                    vec![(PhysicalKey::Code(k), KeyState::Released)]
                );
            }
            // Shift + R uppercase test
            assert_eq!(
                engine.translate_events(PhysicalKey::Code(KeyCode::ShiftLeft), KeyState::Pressed),
                vec![(PhysicalKey::Code(KeyCode::ShiftLeft), KeyState::Pressed)]
            );
            assert_eq!(
                engine.translate_events(PhysicalKey::Code(KeyCode::KeyR), KeyState::Pressed),
                vec![(PhysicalKey::Code(KeyCode::KeyR), KeyState::Pressed)]
            );
            assert_eq!(
                engine.translate_events(PhysicalKey::Code(KeyCode::KeyR), KeyState::Released),
                vec![(PhysicalKey::Code(KeyCode::KeyR), KeyState::Released)]
            );
            assert_eq!(
                engine.translate_events(PhysicalKey::Code(KeyCode::ShiftLeft), KeyState::Released),
                vec![(PhysicalKey::Code(KeyCode::ShiftLeft), KeyState::Released)]
            );
            assert!(engine.in_flight.is_empty());
            assert!(engine.raw_held.is_empty());
            assert!(engine.remote_held.is_empty());
        }
    }

    #[test]
    fn preset_mode_switches_active_mapping_while_preserving_custom_remaps() {
        let mut cfg = KeyRuleConfig::default();
        cfg.custom_mac_to_windows_remaps
            .insert(KeyCode::CapsLock, KeyCode::Escape);
        cfg.custom_mac_to_windows_remaps
            .insert(KeyCode::SuperLeft, KeyCode::ControlLeft);

        // ByName: CapsLock stays CapsLock, Super stays Super, custom map preserved
        cfg.preset_mode = Some(KeymapPresetMode::ByName);
        let mut eng = KeyRuleEngine::new(OsKind::MacOS, OsKind::Windows, cfg.clone());
        assert_eq!(
            eng.translate(PhysicalKey::Code(KeyCode::SuperLeft), KeyState::Pressed),
            PhysicalKey::Code(KeyCode::SuperLeft)
        );
        assert_eq!(
            eng.translate(PhysicalKey::Code(KeyCode::CapsLock), KeyState::Pressed),
            PhysicalKey::Code(KeyCode::CapsLock)
        );

        // ByPosition: Super -> Alt, CapsLock untouched
        cfg.preset_mode = Some(KeymapPresetMode::ByPosition);
        eng.set_config(cfg.clone());
        eng.clear_in_flight();
        assert_eq!(
            eng.translate(PhysicalKey::Code(KeyCode::SuperLeft), KeyState::Pressed),
            PhysicalKey::Code(KeyCode::AltLeft)
        );

        // Back to Custom: previous custom remaps immediately active again!
        cfg.preset_mode = Some(KeymapPresetMode::Custom);
        eng.set_config(cfg);
        eng.clear_in_flight();
        assert_eq!(
            eng.translate(PhysicalKey::Code(KeyCode::SuperLeft), KeyState::Pressed),
            PhysicalKey::Code(KeyCode::ControlLeft)
        );
        assert_eq!(
            eng.translate(PhysicalKey::Code(KeyCode::CapsLock), KeyState::Pressed),
            PhysicalKey::Code(KeyCode::Escape)
        );
    }

    #[test]
    fn by_position_preset_ignores_legacy_swap_super_control_flag() {
        let cfg = KeyRuleConfig {
            preset_mode: Some(KeymapPresetMode::ByPosition),
            swap_super_control_cross_os: true,
            ..Default::default()
        };
        let mut eng = KeyRuleEngine::new(OsKind::MacOS, OsKind::Windows, cfg);
        assert_eq!(
            eng.translate(PhysicalKey::Code(KeyCode::ControlLeft), KeyState::Pressed),
            PhysicalKey::Code(KeyCode::ControlLeft)
        );
        assert_eq!(
            eng.translate(PhysicalKey::Code(KeyCode::AltLeft), KeyState::Pressed),
            PhysicalKey::Code(KeyCode::SuperLeft)
        );
        assert_eq!(
            eng.translate(PhysicalKey::Code(KeyCode::SuperLeft), KeyState::Pressed),
            PhysicalKey::Code(KeyCode::AltLeft)
        );
    }
}
