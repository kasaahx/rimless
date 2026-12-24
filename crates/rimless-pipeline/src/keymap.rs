use std::collections::HashMap;

use rimless_proto::{KeyCode, KeyState, OsKind, PhysicalKey};
use serde::{Deserialize, Serialize};

/// Configurable 3-stage keyboard mapping rules.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeyRuleConfig {
    /// Stage 1: unconditional physical remaps (e.g. `CapsLock -> ControlLeft`).
    pub physical_remaps: HashMap<KeyCode, KeyCode>,
    /// Stage 2: swap `Super` and `Control` when crossing between macOS and Windows
    /// so `Cmd+C/V/W` naturally maps to `Ctrl+C/V/W`.
    pub swap_super_control_cross_os: bool,
    /// Stage 3: foreground app process/bundle substrings where `Super <-> Control`
    /// semantic swapping is suspended so native terminal/IDE `Ctrl+C` stays intact.
    pub preserve_native_ctrl_apps: Vec<String>,
}

impl Default for KeyRuleConfig {
    fn default() -> Self {
        Self {
            physical_remaps: HashMap::new(),
            swap_super_control_cross_os: true,
            preserve_native_ctrl_apps: vec![
                "windowsterminal".into(),
                "wt.exe".into(),
                "wezterm".into(),
                "alacritty".into(),
                "ghostty".into(),
                "iterm".into(),
                "terminal".into(),
                "code".into(),
                "cursor".into(),
            ],
        }
    }
}

/// Stateful app-aware key translation engine.
///
/// Tracks every in-flight pressed physical key to its translated output key so
/// that if foreground focus changes *mid-keystroke* (e.g. during `Alt+Tab` or
/// `Cmd+Tab`), releasing the physical key always releases the exact translated
/// key that was sent on press.
#[derive(Debug, Clone)]
pub struct KeyRuleEngine {
    pub source_os: OsKind,
    pub target_os: OsKind,
    pub config: KeyRuleConfig,
    foreground_app: Option<String>,
    in_flight: HashMap<PhysicalKey, PhysicalKey>,
}

impl KeyRuleEngine {
    pub fn new(source_os: OsKind, target_os: OsKind, config: KeyRuleConfig) -> Self {
        Self {
            source_os,
            target_os,
            config,
            foreground_app: None,
            in_flight: HashMap::new(),
        }
    }

    pub fn set_foreground_app(&mut self, app_id: Option<String>) {
        self.foreground_app = app_id.map(|s| s.to_ascii_lowercase());
    }

    pub fn clear_in_flight(&mut self) {
        self.in_flight.clear();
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

    fn map_key(&self, key: PhysicalKey) -> PhysicalKey {
        let PhysicalKey::Code(mut code) = key else {
            return key;
        };

        // Stage 1: physical remap.
        if let Some(&remapped) = self.config.physical_remaps.get(&code) {
            code = remapped;
        }

        // Stage 2 & 3: cross-OS semantic Super <-> Control mapping.
        // - In regular apps (Chrome, Explorer, etc.): full bidirectional Super <-> Control swap.
        // - In `preserve_native_ctrl_apps` (terminals & IDEs like Windows Terminal / VS Code / Cursor):
        //   * Control stays Control so native `Ctrl+C` (SIGINT) and `Ctrl+D` always work!
        //   * When sending from macOS -> Windows, Super (`Cmd`) STILL maps to `Control` so
        //     `Cmd+C/V/S/P` works inside Windows VS Code / Cursor instead of opening Windows Search!
        let cross_os = self.source_os != self.target_os;
        if cross_os && self.config.swap_super_control_cross_os {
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

    /// Translates an incoming physical key event while preserving press/release symmetry.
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
    fn swaps_cmd_to_ctrl_in_browser_but_preserves_ctrl_in_terminal() {
        let mut engine =
            KeyRuleEngine::new(OsKind::MacOS, OsKind::Windows, KeyRuleConfig::default());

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
        let mut engine =
            KeyRuleEngine::new(OsKind::MacOS, OsKind::Windows, KeyRuleConfig::default());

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
}
