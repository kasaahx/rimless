use std::collections::BTreeSet;

use rimless_proto::{InputEvent, KeyCode, KeyState, MouseButton, PhysicalKey};

/// Deterministic guard that tracks every pressed key and mouse button forwarded
/// to a remote host so any disconnect, screen leave, sleep, or recall releases
/// all held inputs cleanly with zero stuck modifiers.
#[derive(Debug, Default, Clone)]
pub struct StuckKeyGuard {
    pressed_keys: BTreeSet<PhysicalKey>,
    pressed_buttons: BTreeSet<MouseButton>,
}

impl StuckKeyGuard {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn observe(&mut self, event: &InputEvent) {
        match *event {
            InputEvent::Key { key, state } => {
                // CapsLock is a latching lock state (on macOS `Pressed` means ON with no
                // matching `Released` until toggled off), not a momentary held key.
                // Tracking it here would emit a synthetic `Released` on Leave/Handoff/Disconnect
                // and forcibly turn CapsLock OFF on the remote host.
                if key == PhysicalKey::Code(KeyCode::CapsLock) {
                    return;
                }
                match state {
                    KeyState::Pressed => {
                        self.pressed_keys.insert(key);
                    }
                    KeyState::Released => {
                        self.pressed_keys.remove(&key);
                    }
                }
            }
            InputEvent::MouseButton { button, state } => match state {
                KeyState::Pressed => {
                    self.pressed_buttons.insert(button);
                }
                KeyState::Released => {
                    self.pressed_buttons.remove(&button);
                }
            },
            _ => {}
        }
    }

    pub fn has_held_inputs(&self) -> bool {
        !self.pressed_keys.is_empty() || !self.pressed_buttons.is_empty()
    }

    pub fn is_key_held(&self, key: PhysicalKey) -> bool {
        self.pressed_keys.contains(&key)
    }

    /// Generates synthetic `Released` events for every currently held input and
    /// clears the guard state.
    pub fn release_all(&mut self) -> Vec<InputEvent> {
        let mut events = Vec::with_capacity(self.pressed_keys.len() + self.pressed_buttons.len());
        for button in std::mem::take(&mut self.pressed_buttons) {
            events.push(InputEvent::MouseButton {
                button,
                state: KeyState::Released,
            });
        }
        for key in std::mem::take(&mut self.pressed_keys) {
            events.push(InputEvent::Key {
                key,
                state: KeyState::Released,
            });
        }
        events
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ShakeConfig {
    /// Minimum horizontal travel (pixels) before a direction flip counts as a shake leg.
    pub min_leg_px: f32,
    /// Number of rapid reversals needed to trigger recall.
    pub required_reversals: u8,
    /// Time window (milliseconds) within which reversals must occur.
    pub window_ms: u64,
}

impl Default for ShakeConfig {
    fn default() -> Self {
        Self {
            min_leg_px: 80.0,
            required_reversals: 5,
            window_ms: 450,
        }
    }
}

/// Detects rapid back-and-forth horizontal mouse shakes ("Shake to Recall") to
/// immediately snap control back to the primary machine.
#[derive(Debug, Clone)]
pub struct ShakeDetector {
    cfg: ShakeConfig,
    last_dir: i8,
    accum_px: f32,
    reversal_timestamps_ms: Vec<u64>,
}

impl ShakeDetector {
    pub fn new(cfg: ShakeConfig) -> Self {
        Self {
            cfg,
            last_dir: 0,
            accum_px: 0.0,
            reversal_timestamps_ms: Vec::with_capacity(8),
        }
    }

    /// Feed a relative horizontal movement `dx` at monotonic `now_ms`.
    /// Returns `true` when a recall shake is detected (and resets state).
    pub fn feed(&mut self, dx: f32, now_ms: u64) -> bool {
        if dx.abs() < 0.5 {
            return false;
        }
        let dir = if dx > 0.0 { 1 } else { -1 };

        self.reversal_timestamps_ms
            .retain(|&ts| now_ms.saturating_sub(ts) <= self.cfg.window_ms);

        if self.last_dir == 0 {
            self.last_dir = dir;
            self.accum_px = dx.abs();
            return false;
        }

        if dir == self.last_dir {
            self.accum_px += dx.abs();
            return false;
        }

        // Direction reversed: count only if the previous leg traveled far enough.
        if self.accum_px >= self.cfg.min_leg_px {
            self.reversal_timestamps_ms.push(now_ms);
        }
        self.last_dir = dir;
        self.accum_px = dx.abs();

        if self.reversal_timestamps_ms.len() >= self.cfg.required_reversals as usize {
            self.reset();
            return true;
        }
        false
    }

    pub fn reset(&mut self) {
        self.last_dir = 0;
        self.accum_px = 0.0;
        self.reversal_timestamps_ms.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rimless_proto::KeyCode;

    #[test]
    fn stuck_key_guard_releases_only_unreleased_inputs() {
        let mut guard = StuckKeyGuard::new();
        let ctrl = PhysicalKey::Code(KeyCode::ControlLeft);
        let c = PhysicalKey::Code(KeyCode::KeyC);

        guard.observe(&InputEvent::Key {
            key: ctrl,
            state: KeyState::Pressed,
        });
        guard.observe(&InputEvent::Key {
            key: c,
            state: KeyState::Pressed,
        });
        guard.observe(&InputEvent::Key {
            key: c,
            state: KeyState::Released,
        });
        guard.observe(&InputEvent::MouseButton {
            button: MouseButton::Left,
            state: KeyState::Pressed,
        });

        let released = guard.release_all();
        assert_eq!(released.len(), 2);
        assert!(released.contains(&InputEvent::Key {
            key: ctrl,
            state: KeyState::Released,
        }));
        assert!(released.contains(&InputEvent::MouseButton {
            button: MouseButton::Left,
            state: KeyState::Released,
        }));
        assert!(!guard.has_held_inputs());
    }

    #[test]
    fn stuck_key_guard_ignores_capslock_toggle_state() {
        let mut guard = StuckKeyGuard::new();
        guard.observe(&InputEvent::Key {
            key: PhysicalKey::Code(KeyCode::CapsLock),
            state: KeyState::Pressed,
        });
        assert!(!guard.has_held_inputs());
        assert!(guard.release_all().is_empty());
    }

    #[test]
    fn shake_detector_triggers_on_rapid_reversals_only() {
        let mut detector = ShakeDetector::new(ShakeConfig::default());
        assert!(!detector.feed(90.0, 0));
        assert!(!detector.feed(-90.0, 60));
        assert!(!detector.feed(90.0, 120));
        assert!(!detector.feed(-90.0, 180));
        assert!(!detector.feed(90.0, 240));
        assert!(detector.feed(-90.0, 300));
    }

    #[test]
    fn shake_detector_ignores_slow_normal_mousing() {
        let mut detector = ShakeDetector::new(ShakeConfig::default());
        assert!(!detector.feed(60.0, 0));
        assert!(!detector.feed(-60.0, 600));
        assert!(!detector.feed(60.0, 1200));
        assert!(!detector.feed(-60.0, 1800));
        assert!(!detector.feed(60.0, 2400));
    }
}
