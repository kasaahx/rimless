//! Per-device observations at the driver boundary. No OS calls or shared state.
use crate::{CapturedEvent, DriverError, InputSink, Result};
use rimless_proto::{DisplayDescriptor, InputEvent, KeyCode, MouseButton, OsKind, PhysicalKey};
use std::collections::BTreeSet;

/// A downstream crate can inadvertently unify native features through another dependency.
pub const NATIVE_LINKED: bool = cfg!(feature = "native");

pub struct VirtualDriver {
    pub os: OsKind,
    pub displays: Vec<DisplayDescriptor>,
    pub clipboard: Option<String>,
    pub fullscreen: bool,
    pub locked: bool,
    pub foreground_app: Option<String>,
    cursor: (i32, i32),
    keys: BTreeSet<PhysicalKey>,
    buttons: BTreeSet<MouseButton>,
    output: Vec<(InputEvent, Option<OsKind>)>,
    fail_next: bool,
}

impl VirtualDriver {
    pub fn new(os: OsKind, displays: Vec<DisplayDescriptor>) -> Self {
        let cursor = displays
            .iter()
            .find(|d| d.primary)
            .or(displays.first())
            .map(|d| (d.logical_rect.x, d.logical_rect.y))
            .unwrap_or_default();
        Self {
            os,
            displays,
            clipboard: None,
            fullscreen: false,
            locked: false,
            foreground_app: None,
            cursor,
            keys: BTreeSet::new(),
            buttons: BTreeSet::new(),
            output: Vec::new(),
            fail_next: false,
        }
    }

    /// Capture receives the logical position observed by the hook, including edge overshoot.
    pub fn capture(&mut self, event: InputEvent, position: Option<(i32, i32)>) -> CapturedEvent {
        if let Some(pos) = position {
            self.cursor = pos;
        }
        CapturedEvent::new(event, position)
    }

    pub fn held_keys(&self) -> &BTreeSet<PhysicalKey> {
        &self.keys
    }
    pub fn held_buttons(&self) -> &BTreeSet<MouseButton> {
        &self.buttons
    }
    pub fn take_output(&mut self) -> Vec<(InputEvent, Option<OsKind>)> {
        std::mem::take(&mut self.output)
    }
    pub fn fail_next_injection(&mut self) {
        self.fail_next = true;
    }

    fn position(&self, x: i32, y: i32) -> Result<(i32, i32)> {
        self.displays
            .iter()
            .map(|d| d.logical_rect)
            .filter(|r| r.width > 0 && r.height > 0)
            .map(|r| {
                let end = |start: i32, len: u32| start.saturating_add_unsigned(len - 1);
                (
                    x.clamp(r.x, end(r.x, r.width)),
                    y.clamp(r.y, end(r.y, r.height)),
                )
            })
            .min_by_key(|&(px, py)| {
                i128::from(px.abs_diff(x)).pow(2) + i128::from(py.abs_diff(y)).pow(2)
            })
            .ok_or_else(|| DriverError::Platform("no virtual display".into()))
    }
}

impl InputSink for VirtualDriver {
    fn cursor(&self) -> (i32, i32) {
        self.cursor
    }

    fn reset_modifiers(&mut self) {
        use KeyCode::*;
        self.keys.retain(|key| {
            !matches!(
                key,
                PhysicalKey::Code(
                    ShiftLeft
                        | ShiftRight
                        | AltLeft
                        | AltRight
                        | SuperLeft
                        | SuperRight
                        | ControlLeft
                        | ControlRight
                )
            )
        });
    }

    fn deliver(&mut self, event: InputEvent, sender: Option<OsKind>) -> Result<()> {
        if std::mem::take(&mut self.fail_next) || self.locked {
            return Err(DriverError::Platform(
                "virtual injection unavailable".into(),
            ));
        }
        match event {
            InputEvent::MouseMoveAbs { x, y } => self.cursor = self.position(x, y)?,
            InputEvent::MouseMoveRel { dx, dy } => {
                self.cursor = self.position(
                    self.cursor.0.saturating_add(dx.round() as i32),
                    self.cursor.1.saturating_add(dy.round() as i32),
                )?
            }
            InputEvent::Key { key, state } => {
                if state.is_pressed() {
                    self.keys.insert(key);
                } else {
                    self.keys.remove(&key);
                }
            }
            InputEvent::MouseButton { button, state } => {
                if state.is_pressed() {
                    self.buttons.insert(button);
                } else {
                    self.buttons.remove(&button);
                }
            }
            _ => {}
        }
        self.output.push((event, sender));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rimless_proto::KeyState;
    #[test]
    fn failed_injection_is_atomic_and_instances_are_isolated() {
        let mut a = VirtualDriver::new(OsKind::MacOS, vec![]);
        let mut b = VirtualDriver::new(OsKind::Windows, vec![]);
        a.clipboard = Some("独立".into());
        let down = InputEvent::Key {
            key: PhysicalKey::Code(KeyCode::ShiftLeft),
            state: KeyState::Pressed,
        };
        a.fail_next_injection();
        assert!(a.deliver(down, None).is_err());
        assert!(a.take_output().is_empty() && a.held_keys().is_empty());
        a.deliver(down, Some(b.os)).unwrap();
        assert_eq!(a.take_output(), vec![(down, Some(b.os))]);
        assert_eq!(a.held_keys().len(), 1);
        assert!(b.held_keys().is_empty() && b.clipboard.is_none());
        a.reset_modifiers();
        assert!(a.held_keys().is_empty());
        b.locked = true;
        assert!(b.deliver(down, None).is_err());
    }
}
