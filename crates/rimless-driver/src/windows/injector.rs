use std::mem::size_of;

use rimless_proto::{InputEvent, KeyState, LogicalRect, MouseButton, ScrollDelta, RIMLESS_MAGIC_TAG};
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetSystemMetrics, SetCursorPos, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, WHEEL_DELTA,
};

use crate::windows::keymap::physical_key_to_scancode;
use crate::{DriverError, Result};

pub struct WinInjector {
    cursor_x: i32,
    cursor_y: i32,
    display_bounds: Vec<LogicalRect>,
}

impl WinInjector {
    pub fn new() -> Result<Self> {
        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }
        Ok(Self {
            cursor_x: pt.x,
            cursor_y: pt.y,
            display_bounds: Vec::new(),
        })
    }

    pub fn set_display_bounds(&mut self, bounds: Vec<LogicalRect>) {
        self.display_bounds = bounds;
    }

    pub fn set_cursor_pos(&mut self, x: i32, y: i32) {
        self.cursor_x = x;
        self.cursor_y = y;
    }

    pub fn cursor_pos(&self) -> (i32, i32) {
        let mut pt = POINT::default();
        if unsafe { GetCursorPos(&mut pt) }.is_ok() {
            (pt.x, pt.y)
        } else {
            (self.cursor_x, self.cursor_y)
        }
    }

    fn send_key(scancode: u32, pressed: bool) -> Result<()> {
        let mut flags = KEYEVENTF_SCANCODE;
        if !pressed {
            flags |= KEYEVENTF_KEYUP;
        }
        // Extended scancodes (0xe0xx) require KEYEVENTF_EXTENDEDKEY + low byte scan code.
        if (scancode & 0xff00) == 0xe000 {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        let input = [INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(0),
                    wScan: (scancode & 0x00ff) as u16,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: RIMLESS_MAGIC_TAG as usize,
                },
            },
        }];
        let sent = unsafe { SendInput(&input, size_of::<INPUT>() as i32) };
        if sent != 1 {
            return Err(DriverError::Platform("SendInput(keyboard) failed".into()));
        }
        Ok(())
    }

    fn send_mouse(flags: MOUSE_EVENT_FLAGS, data: u32, dx: i32, dy: i32) -> Result<()> {
        let input = [INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx,
                    dy,
                    mouseData: data,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: RIMLESS_MAGIC_TAG as usize,
                },
            },
        }];
        let sent = unsafe { SendInput(&input, size_of::<INPUT>() as i32) };
        if sent != 1 {
            return Err(DriverError::Platform("SendInput(mouse) failed".into()));
        }
        Ok(())
    }

    pub fn inject(&mut self, event: InputEvent) -> Result<()> {
        match event {
            InputEvent::MouseMoveRel { dx, dy } => {
                Self::send_mouse(MOUSEEVENTF_MOVE, 0, dx.round() as i32, dy.round() as i32)?;
            }
            InputEvent::MouseMoveAbs { x, y } => {
                let vx = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
                let vy = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
                let vw = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) }.max(1);
                let vh = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) }.max(1);
                let norm_x = (((x - vx) as f64 / (vw - 1).max(1) as f64) * 65535.0).round() as i32;
                let norm_y = (((y - vy) as f64 / (vh - 1).max(1) as f64) * 65535.0).round() as i32;
                Self::send_mouse(
                    MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
                    0,
                    norm_x,
                    norm_y,
                )?;
            }
            InputEvent::MouseButton { button, state } => {
                let (flags, data) = match (button, state) {
                    (MouseButton::Left, KeyState::Pressed) => (MOUSEEVENTF_LEFTDOWN, 0),
                    (MouseButton::Left, KeyState::Released) => (MOUSEEVENTF_LEFTUP, 0),
                    (MouseButton::Right, KeyState::Pressed) => (MOUSEEVENTF_RIGHTDOWN, 0),
                    (MouseButton::Right, KeyState::Released) => (MOUSEEVENTF_RIGHTUP, 0),
                    (MouseButton::Middle, KeyState::Pressed) => (MOUSEEVENTF_MIDDLEDOWN, 0),
                    (MouseButton::Middle, KeyState::Released) => (MOUSEEVENTF_MIDDLEUP, 0),
                    (MouseButton::Back, KeyState::Pressed) => (MOUSEEVENTF_XDOWN, 1),
                    (MouseButton::Back, KeyState::Released) => (MOUSEEVENTF_XUP, 1),
                    (MouseButton::Forward, KeyState::Pressed) => (MOUSEEVENTF_XDOWN, 2),
                    (MouseButton::Forward, KeyState::Released) => (MOUSEEVENTF_XUP, 2),
                    (MouseButton::Other(n), KeyState::Pressed) => (MOUSEEVENTF_XDOWN, n as u32),
                    (MouseButton::Other(n), KeyState::Released) => (MOUSEEVENTF_XUP, n as u32),
                };
                Self::send_mouse(flags, data, 0, 0)?;
            }
            InputEvent::Scroll { delta, .. } | InputEvent::ScrollPhased { delta, .. } => {
                // Preserve fractional precision rather than truncating to integer lines first.
                let (wx, wy) = match delta {
                    ScrollDelta::Line { dx, dy } => (
                        (dx * WHEEL_DELTA as f32).round() as i32,
                        (dy * WHEEL_DELTA as f32).round() as i32,
                    ),
                    ScrollDelta::Pixel { dx, dy } => (
                        (dx * (WHEEL_DELTA as f32 / 36.0)).round() as i32,
                        (dy * (WHEEL_DELTA as f32 / 36.0)).round() as i32,
                    ),
                };
                if wx != 0 {
                    Self::send_mouse(MOUSEEVENTF_HWHEEL, wx as u32, 0, 0)?;
                }
                if wy != 0 {
                    Self::send_mouse(MOUSEEVENTF_WHEEL, wy as u32, 0, 0)?;
                }
            }
            InputEvent::TrackpadGesture(_) => {}
            InputEvent::Key { key, state } => {
                if let Some(sc) = physical_key_to_scancode(key) {
                    Self::send_key(sc, state.is_pressed())?;
                }
            }
        }
        Ok(())
    }
}

pub fn warp_cursor(x: i32, y: i32) {
    unsafe {
        let _ = SetCursorPos(x, y);
    }
}
