use std::collections::BTreeSet;

use core_graphics::event::{
    CGEvent, CGEventFlags, CGEventTapLocation, CGEventType, CGMouseButton, EventField,
    ScrollEventUnit,
};
use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
use core_graphics::geometry::CGPoint;
use rimless_proto::{
    InputEvent, KeyCode, KeyState, LogicalRect, MouseButton, PhysicalKey, ScrollDelta,
    SwipeDirection, TrackpadGesture, RIMLESS_MAGIC_TAG,
};

use crate::macos::cursor::{current_cursor_pos, disable_warp_suppression, warp_cursor};
use crate::macos::gesture::{
    post_synthesized_dock_swipe, toggle_notification_center, trigger_app_expose,
    trigger_mission_control, CG_SCROLL_WHEEL_EVENT_MOMENTUM_PHASE,
    CG_SCROLL_WHEEL_EVENT_SCROLL_PHASE,
};
use crate::macos::keymap::physical_key_to_scancode;
use crate::{DriverError, Result};

pub struct MacInjector {
    source: CGEventSource,
    cursor_x: f64,
    cursor_y: f64,
    held_buttons: BTreeSet<MouseButton>,
    held_modifiers: BTreeSet<KeyCode>,
    display_bounds: Vec<LogicalRect>,
}

impl MacInjector {
    pub fn new() -> Result<Self> {
        disable_warp_suppression();
        let source = CGEventSource::new(CGEventSourceStateID::HIDSystemState)
            .map_err(|_| DriverError::Platform("CGEventSource::new failed".into()))?;
        let (cursor_x, cursor_y) = current_cursor_pos();
        Ok(Self {
            source,
            cursor_x,
            cursor_y,
            held_buttons: BTreeSet::new(),
            held_modifiers: BTreeSet::new(),
            display_bounds: Vec::new(),
        })
    }

    pub fn set_display_bounds(&mut self, bounds: Vec<LogicalRect>) {
        self.display_bounds = bounds;
    }

    pub fn set_cursor_pos(&mut self, x: i32, y: i32) {
        self.cursor_x = x as f64;
        self.cursor_y = y as f64;
    }

    pub fn cursor_pos(&self) -> (i32, i32) {
        (self.cursor_x.round() as i32, self.cursor_y.round() as i32)
    }

    pub fn reset_modifiers(&mut self) {
        self.held_modifiers.clear();
        self.held_buttons.clear();
    }

    fn tag_and_post(cg_event: CGEvent) {
        cg_event
            .set_integer_value_field(EventField::EVENT_SOURCE_USER_DATA, RIMLESS_MAGIC_TAG as i64);
        cg_event.post(CGEventTapLocation::HID);
    }

    fn current_flags(&self) -> CGEventFlags {
        modifier_flags_from_held(&self.held_modifiers)
    }

    fn active_move_event_type(&self) -> (CGEventType, CGMouseButton) {
        if self.held_buttons.contains(&MouseButton::Left) {
            (CGEventType::LeftMouseDragged, CGMouseButton::Left)
        } else if self.held_buttons.contains(&MouseButton::Right) {
            (CGEventType::RightMouseDragged, CGMouseButton::Right)
        } else if !self.held_buttons.is_empty() {
            (CGEventType::OtherMouseDragged, CGMouseButton::Center)
        } else {
            (CGEventType::MouseMoved, CGMouseButton::Left)
        }
    }

    fn clamp_to_displays(&self, x: f64, y: f64) -> (f64, f64) {
        if self.display_bounds.is_empty() {
            return (x, y);
        }
        // If inside any active display rect, keep as-is.
        for r in &self.display_bounds {
            let min_x = r.x as f64;
            let max_x = (r.x + r.width as i32 - 1).max(r.x) as f64;
            let min_y = r.y as f64;
            let max_y = (r.y + r.height as i32 - 1).max(r.y) as f64;
            if x >= min_x && x <= max_x && y >= min_y && y <= max_y {
                return (x, y);
            }
        }
        // Otherwise project onto the closest point of the nearest display rect.
        let mut best = (x, y);
        let mut best_dist = f64::INFINITY;
        for r in &self.display_bounds {
            let min_x = r.x as f64;
            let max_x = (r.x + r.width as i32 - 1).max(r.x) as f64;
            let min_y = r.y as f64;
            let max_y = (r.y + r.height as i32 - 1).max(r.y) as f64;
            let cx = x.clamp(min_x, max_x);
            let cy = y.clamp(min_y, max_y);
            let dist = (cx - x).powi(2) + (cy - y).powi(2);
            if dist < best_dist {
                best_dist = dist;
                best = (cx, cy);
            }
        }
        best
    }

    pub fn inject(&mut self, event: InputEvent) -> Result<()> {
        match event {
            InputEvent::MouseMoveAbs { x, y } => {
                let (cx, cy) = self.clamp_to_displays(x as f64, y as f64);
                self.cursor_x = cx;
                self.cursor_y = cy;
                if self.held_buttons.is_empty() {
                    warp_cursor(self.cursor_x, self.cursor_y);
                }
                let (ev_type, btn) = self.active_move_event_type();
                let cg = CGEvent::new_mouse_event(
                    self.source.clone(),
                    ev_type,
                    CGPoint::new(self.cursor_x, self.cursor_y),
                    btn,
                )
                .map_err(|_| DriverError::Platform("new_mouse_event failed".into()))?;
                cg.set_flags(self.current_flags());
                Self::tag_and_post(cg);
            }
            InputEvent::MouseMoveRel { dx, dy } => {
                let (cx, cy) =
                    self.clamp_to_displays(self.cursor_x + dx as f64, self.cursor_y + dy as f64);
                self.cursor_x = cx;
                self.cursor_y = cy;
                // Keep the visible hardware cursor strictly synced on macOS 15+ even when
                // injecting from a background CLI process or after local typing auto-hid it.
                if self.held_buttons.is_empty() {
                    warp_cursor(self.cursor_x, self.cursor_y);
                }
                let (ev_type, btn) = self.active_move_event_type();
                let cg = CGEvent::new_mouse_event(
                    self.source.clone(),
                    ev_type,
                    CGPoint::new(self.cursor_x, self.cursor_y),
                    btn,
                )
                .map_err(|_| DriverError::Platform("new_mouse_event failed".into()))?;
                cg.set_flags(self.current_flags());
                cg.set_integer_value_field(EventField::MOUSE_EVENT_DELTA_X, dx.round() as i64);
                cg.set_integer_value_field(EventField::MOUSE_EVENT_DELTA_Y, dy.round() as i64);
                Self::tag_and_post(cg);
            }
            InputEvent::MouseButton { button, state } => {
                match state {
                    KeyState::Pressed => {
                        self.held_buttons.insert(button);
                    }
                    KeyState::Released => {
                        self.held_buttons.remove(&button);
                    }
                }
                let pt = CGPoint::new(self.cursor_x, self.cursor_y);
                let (ev_type, cg_btn, extra_btn_num) = match (button, state) {
                    (MouseButton::Left, KeyState::Pressed) => {
                        (CGEventType::LeftMouseDown, CGMouseButton::Left, None)
                    }
                    (MouseButton::Left, KeyState::Released) => {
                        (CGEventType::LeftMouseUp, CGMouseButton::Left, None)
                    }
                    (MouseButton::Right, KeyState::Pressed) => {
                        (CGEventType::RightMouseDown, CGMouseButton::Right, None)
                    }
                    (MouseButton::Right, KeyState::Released) => {
                        (CGEventType::RightMouseUp, CGMouseButton::Right, None)
                    }
                    (MouseButton::Middle, KeyState::Pressed) => {
                        (CGEventType::OtherMouseDown, CGMouseButton::Center, Some(2))
                    }
                    (MouseButton::Middle, KeyState::Released) => {
                        (CGEventType::OtherMouseUp, CGMouseButton::Center, Some(2))
                    }
                    (MouseButton::Back, KeyState::Pressed) => {
                        (CGEventType::OtherMouseDown, CGMouseButton::Center, Some(3))
                    }
                    (MouseButton::Back, KeyState::Released) => {
                        (CGEventType::OtherMouseUp, CGMouseButton::Center, Some(3))
                    }
                    (MouseButton::Forward, KeyState::Pressed) => {
                        (CGEventType::OtherMouseDown, CGMouseButton::Center, Some(4))
                    }
                    (MouseButton::Forward, KeyState::Released) => {
                        (CGEventType::OtherMouseUp, CGMouseButton::Center, Some(4))
                    }
                    (MouseButton::Other(n), KeyState::Pressed) => (
                        CGEventType::OtherMouseDown,
                        CGMouseButton::Center,
                        Some(n as i64),
                    ),
                    (MouseButton::Other(n), KeyState::Released) => (
                        CGEventType::OtherMouseUp,
                        CGMouseButton::Center,
                        Some(n as i64),
                    ),
                };

                let cg = CGEvent::new_mouse_event(self.source.clone(), ev_type, pt, cg_btn)
                    .map_err(|_| DriverError::Platform("new_mouse_event failed".into()))?;
                cg.set_flags(self.current_flags());
                if let Some(num) = extra_btn_num {
                    cg.set_integer_value_field(EventField::MOUSE_EVENT_BUTTON_NUMBER, num);
                }
                Self::tag_and_post(cg);
            }
            InputEvent::Scroll { delta, .. } => {
                self.inject_scroll(delta, 0, 0)?;
            }
            InputEvent::ScrollPhased {
                delta,
                scroll_phase,
                momentum_phase,
                ..
            } => {
                self.inject_scroll(delta, scroll_phase, momentum_phase)?;
            }
            InputEvent::TrackpadGesture(gesture) => {
                self.inject_semantic_gesture(gesture)?;
            }
            InputEvent::Key { key, state } => {
                let Some(scancode) = physical_key_to_scancode(key) else {
                    return Ok(());
                };
                let is_mod = is_modifier_key(key);
                if let PhysicalKey::Code(code) = key {
                    if is_mod {
                        match state {
                            KeyState::Pressed => {
                                self.held_modifiers.insert(code);
                            }
                            KeyState::Released => {
                                self.held_modifiers.remove(&code);
                            }
                        }
                    }
                }
                let cg =
                    CGEvent::new_keyboard_event(self.source.clone(), scancode, state.is_pressed())
                        .map_err(|_| DriverError::Platform("new_keyboard_event failed".into()))?;
                if is_mod {
                    cg.set_type(CGEventType::FlagsChanged);
                }
                let extra = match key {
                    PhysicalKey::Code(code) => key_extra_flags(code),
                    PhysicalKey::Unidentified(_) => CGEventFlags::CGEventFlagNull,
                };
                cg.set_flags(self.current_flags() | extra);
                Self::tag_and_post(cg);
            }
        }
        Ok(())
    }

    fn inject_scroll(
        &self,
        delta: ScrollDelta,
        scroll_phase: u32,
        momentum_phase: u32,
    ) -> Result<()> {
        let (unit, dx, dy) = match delta {
            ScrollDelta::Pixel { dx, dy } => {
                (ScrollEventUnit::PIXEL, dx.round() as i32, dy.round() as i32)
            }
            ScrollDelta::Line { dx, dy } => {
                (ScrollEventUnit::LINE, dx.round() as i32, dy.round() as i32)
            }
        };
        // Wire convention has positive dx scrolling right; macOS AXIS_2 uses positive-left.
        let cg = CGEvent::new_scroll_event(self.source.clone(), unit, 2, dy, -dx, 0)
            .map_err(|_| DriverError::Platform("new_scroll_event failed".into()))?;
        cg.set_flags(self.current_flags());
        if scroll_phase != 0 {
            cg.set_integer_value_field(CG_SCROLL_WHEEL_EVENT_SCROLL_PHASE, scroll_phase as i64);
        }
        if momentum_phase != 0 {
            cg.set_integer_value_field(
                CG_SCROLL_WHEEL_EVENT_MOMENTUM_PHASE,
                momentum_phase as i64,
            );
        }
        Self::tag_and_post(cg);
        Ok(())
    }

    fn inject_semantic_gesture(&mut self, gesture: TrackpadGesture) -> Result<()> {
        match gesture {
            TrackpadGesture::DockSwipeProgress {
                axis,
                phase,
                delta,
                progress,
            } => post_synthesized_dock_swipe(axis, phase, delta, progress),
            TrackpadGesture::DockSwipe { direction } => {
                match direction {
                    SwipeDirection::Up => {
                        trigger_mission_control();
                        return Ok(());
                    }
                    SwipeDirection::Down => {
                        trigger_app_expose();
                        return Ok(());
                    }
                    SwipeDirection::Left | SwipeDirection::Right => {}
                }
                let arrow = match direction {
                    // Natural macOS swipe: dragging left reveals the Space on the right (`Ctrl+Right`).
                    SwipeDirection::Left => KeyCode::ArrowRight,
                    SwipeDirection::Right => KeyCode::ArrowLeft,
                    SwipeDirection::Up => KeyCode::ArrowUp,
                    SwipeDirection::Down => KeyCode::ArrowDown,
                };
                let Some(scancode) = physical_key_to_scancode(PhysicalKey::Code(arrow)) else {
                    return Ok(());
                };
                let flags = CGEventFlags::CGEventFlagControl
                    | CGEventFlags::CGEventFlagNumericPad
                    | CGEventFlags::CGEventFlagSecondaryFn;
                for pressed in [true, false] {
                    let cg = CGEvent::new_keyboard_event(self.source.clone(), scancode, pressed)
                        .map_err(|_| {
                            DriverError::Platform("new_keyboard_event(gesture) failed".into())
                        })?;
                    cg.set_flags(flags);
                    Self::tag_and_post(cg);
                }
                Ok(())
            }
            TrackpadGesture::NotificationCenter => {
                toggle_notification_center();
                Ok(())
            }
            TrackpadGesture::Magnify { delta } => {
                let zoom_key = if delta >= 0.0 {
                    KeyCode::Equal
                } else {
                    KeyCode::Minus
                };
                let Some(scancode) = physical_key_to_scancode(PhysicalKey::Code(zoom_key)) else {
                    return Ok(());
                };
                for pressed in [true, false] {
                    let cg = CGEvent::new_keyboard_event(self.source.clone(), scancode, pressed)
                        .map_err(|_| {
                            DriverError::Platform("new_keyboard_event(magnify) failed".into())
                        })?;
                    cg.set_flags(CGEventFlags::CGEventFlagCommand);
                    Self::tag_and_post(cg);
                }
                Ok(())
            }
            TrackpadGesture::SmartMagnify => Ok(()),
        }
    }
}

fn is_modifier_key(key: PhysicalKey) -> bool {
    matches!(
        key,
        PhysicalKey::Code(
            KeyCode::ControlLeft
                | KeyCode::ControlRight
                | KeyCode::ShiftLeft
                | KeyCode::ShiftRight
                | KeyCode::AltLeft
                | KeyCode::AltRight
                | KeyCode::SuperLeft
                | KeyCode::SuperRight
                | KeyCode::CapsLock
                | KeyCode::Fn
        )
    )
}

/// Computes combined macOS `CGEventFlags` from the currently held modifier keys so synthetic
/// shortcuts (`Cmd+C`, `Cmd+Tab`, `Shift+Click`, etc.) work identically to physical HID input.
pub fn modifier_flags_from_held(held: &BTreeSet<KeyCode>) -> CGEventFlags {
    let mut flags = CGEventFlags::CGEventFlagNull;
    for key in held {
        match key {
            KeyCode::ShiftLeft | KeyCode::ShiftRight => flags |= CGEventFlags::CGEventFlagShift,
            KeyCode::ControlLeft | KeyCode::ControlRight => {
                flags |= CGEventFlags::CGEventFlagControl
            }
            KeyCode::AltLeft | KeyCode::AltRight => flags |= CGEventFlags::CGEventFlagAlternate,
            KeyCode::SuperLeft | KeyCode::SuperRight => flags |= CGEventFlags::CGEventFlagCommand,
            KeyCode::CapsLock => flags |= CGEventFlags::CGEventFlagAlphaShift,
            KeyCode::Fn => flags |= CGEventFlags::CGEventFlagSecondaryFn,
            _ => {}
        }
    }
    flags
}

/// macOS HID keyboards attach `NumericPad | SecondaryFn` on arrow keys and `SecondaryFn` on
/// navigation/function keys; system hotkeys like `Ctrl+Left/Right` (Spaces) expect these bits.
pub fn key_extra_flags(code: KeyCode) -> CGEventFlags {
    match code {
        KeyCode::ArrowLeft
        | KeyCode::ArrowRight
        | KeyCode::ArrowUp
        | KeyCode::ArrowDown => {
            CGEventFlags::CGEventFlagNumericPad | CGEventFlags::CGEventFlagSecondaryFn
        }
        KeyCode::Home
        | KeyCode::End
        | KeyCode::PageUp
        | KeyCode::PageDown
        | KeyCode::Delete
        | KeyCode::Insert
        | KeyCode::F1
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
        | KeyCode::F20 => CGEventFlags::CGEventFlagSecondaryFn,
        _ => CGEventFlags::CGEventFlagNull,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modifier_flags_synthesizes_cmd_shift_combination() {
        let mut held = BTreeSet::new();
        held.insert(KeyCode::SuperLeft);
        held.insert(KeyCode::ShiftRight);
        let flags = modifier_flags_from_held(&held);
        assert!(flags.contains(CGEventFlags::CGEventFlagCommand));
        assert!(flags.contains(CGEventFlags::CGEventFlagShift));
        assert!(!flags.contains(CGEventFlags::CGEventFlagControl));
    }

    #[test]
    fn arrow_keys_carry_numeric_pad_and_secondary_fn_flags_for_macos_spaces() {
        let flags = key_extra_flags(KeyCode::ArrowLeft);
        assert!(flags.contains(CGEventFlags::CGEventFlagNumericPad));
        assert!(flags.contains(CGEventFlags::CGEventFlagSecondaryFn));
        assert_eq!(key_extra_flags(KeyCode::KeyA), CGEventFlags::CGEventFlagNull);
    }
}
