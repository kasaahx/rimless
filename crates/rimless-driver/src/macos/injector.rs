use std::collections::BTreeSet;

use core_graphics::event::{
    CGEvent, CGEventTapLocation, CGEventType, CGMouseButton, EventField, ScrollEventUnit,
};
use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
use core_graphics::geometry::CGPoint;
use rimless_proto::{InputEvent, KeyState, MouseButton, ScrollDelta, RIMLESS_MAGIC_TAG};

use crate::macos::cursor::current_cursor_pos;
use crate::macos::keymap::physical_key_to_scancode;
use crate::{DriverError, Result};

pub struct MacInjector {
    source: CGEventSource,
    cursor_x: f64,
    cursor_y: f64,
    held_buttons: BTreeSet<MouseButton>,
}

impl MacInjector {
    pub fn new() -> Result<Self> {
        let source = CGEventSource::new(CGEventSourceStateID::HIDSystemState)
            .map_err(|_| DriverError::Platform("CGEventSource::new failed".into()))?;
        let (cursor_x, cursor_y) = current_cursor_pos();
        Ok(Self {
            source,
            cursor_x,
            cursor_y,
            held_buttons: BTreeSet::new(),
        })
    }

    fn tag_and_post(cg_event: CGEvent) {
        cg_event
            .set_integer_value_field(EventField::EVENT_SOURCE_USER_DATA, RIMLESS_MAGIC_TAG as i64);
        cg_event.post(CGEventTapLocation::HID);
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

    pub fn inject(&mut self, event: InputEvent) -> Result<()> {
        match event {
            InputEvent::MouseMoveAbs { x, y } => {
                self.cursor_x = x as f64;
                self.cursor_y = y as f64;
                let (ev_type, btn) = self.active_move_event_type();
                let cg = CGEvent::new_mouse_event(
                    self.source.clone(),
                    ev_type,
                    CGPoint::new(self.cursor_x, self.cursor_y),
                    btn,
                )
                .map_err(|_| DriverError::Platform("new_mouse_event failed".into()))?;
                Self::tag_and_post(cg);
            }
            InputEvent::MouseMoveRel { dx, dy } => {
                self.cursor_x += dx as f64;
                self.cursor_y += dy as f64;
                let (ev_type, btn) = self.active_move_event_type();
                let cg = CGEvent::new_mouse_event(
                    self.source.clone(),
                    ev_type,
                    CGPoint::new(self.cursor_x, self.cursor_y),
                    btn,
                )
                .map_err(|_| DriverError::Platform("new_mouse_event failed".into()))?;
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
                if let Some(num) = extra_btn_num {
                    cg.set_integer_value_field(EventField::MOUSE_EVENT_BUTTON_NUMBER, num);
                }
                Self::tag_and_post(cg);
            }
            InputEvent::Scroll { delta, .. } => {
                let (unit, dx, dy) = match delta {
                    ScrollDelta::Pixel { dx, dy } => {
                        (ScrollEventUnit::PIXEL, dx.round() as i32, dy.round() as i32)
                    }
                    ScrollDelta::Line { dx, dy } => {
                        (ScrollEventUnit::LINE, dx.round() as i32, dy.round() as i32)
                    }
                };
                let cg = CGEvent::new_scroll_event(self.source.clone(), unit, 2, dy, dx, 0)
                    .map_err(|_| DriverError::Platform("new_scroll_event failed".into()))?;
                Self::tag_and_post(cg);
            }
            InputEvent::Key { key, state } => {
                let Some(scancode) = physical_key_to_scancode(key) else {
                    return Ok(());
                };
                let cg =
                    CGEvent::new_keyboard_event(self.source.clone(), scancode, state.is_pressed())
                        .map_err(|_| DriverError::Platform("new_keyboard_event failed".into()))?;
                Self::tag_and_post(cg);
            }
        }
        Ok(())
    }
}
