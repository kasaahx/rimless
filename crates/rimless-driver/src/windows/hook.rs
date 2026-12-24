use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread;

use crossbeam_channel::Sender;
use rimless_proto::{
    InputEvent, KeyState, MouseButton, ScrollDelta, ScrollSource, RIMLESS_MAGIC_TAG,
};
use tracing::debug;
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::safety::{monotonic_now_ms, CaptureSafety, EmergencyEscapeTracker};
use crate::windows::keymap::scancode_to_physical_key;
use crate::{CaptureHandle, CapturedEvent, DriverError, Result};

struct HookState {
    tx: Sender<CapturedEvent>,
    safety: CaptureSafety,
    escape_tracker: Mutex<EmergencyEscapeTracker>,
    last_x: AtomicI32,
    last_y: AtomicI32,
    has_last: AtomicBool,
}

static HOOK_STATE: OnceLock<HookState> = OnceLock::new();

unsafe extern "system" fn keyboard_hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code < 0 {
        return CallNextHookEx(None, code, wparam, lparam);
    }

    let kb = *(lparam.0 as *const KBDLLHOOKSTRUCT);

    // Loopback protection via magic tag (no racy global AtomicBool).
    if kb.dwExtraInfo == RIMLESS_MAGIC_TAG as usize {
        return CallNextHookEx(None, code, wparam, lparam);
    }

    let Some(state) = HOOK_STATE.get() else {
        return CallNextHookEx(None, code, wparam, lparam);
    };

    // Reconstruct 0xe000 prefix for extended keys (arrows, Win, right Ctrl/Alt, Delete, etc.).
    let extended = (kb.flags.0 & LLKHF_EXTENDED.0) != 0;
    let full_scancode = if extended {
        0xe000 | (kb.scanCode & 0x00ff)
    } else {
        kb.scanCode & 0x00ff
    };

    let key_state = match wparam.0 as u32 {
        WM_KEYDOWN | WM_SYSKEYDOWN => Some(KeyState::Pressed),
        WM_KEYUP | WM_SYSKEYUP => Some(KeyState::Released),
        _ => None,
    };

    let now_ms = monotonic_now_ms();
    if state.safety.enforce_deadlines_at(now_ms) {
        return CallNextHookEx(None, code, wparam, lparam);
    }

    if let Some(ks) = key_state {
        let key = scancode_to_physical_key(full_scancode);
        let swallowing_now = state.safety.swallowing.load(Ordering::Acquire);
        let triggered = state
            .escape_tracker
            .lock()
            .map(|mut t| t.on_key(key, ks, swallowing_now, now_ms))
            .unwrap_or(false);
        if triggered {
            state.safety.emergency_disengage();
            return LRESULT(1);
        }
        let event = InputEvent::Key { key, state: ks };
        let _ = state.tx.try_send(CapturedEvent {
            event,
            pointer_abs: None,
        });
    }

    // Swallow local delivery ONLY while actively routing input to a remote host.
    if state.safety.swallowing.load(Ordering::Acquire) {
        LRESULT(1)
    } else {
        CallNextHookEx(None, code, wparam, lparam)
    }
}

unsafe extern "system" fn mouse_hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code < 0 {
        return CallNextHookEx(None, code, wparam, lparam);
    }

    let mouse = *(lparam.0 as *const MSLLHOOKSTRUCT);

    if mouse.dwExtraInfo == RIMLESS_MAGIC_TAG as usize {
        return CallNextHookEx(None, code, wparam, lparam);
    }

    let Some(state) = HOOK_STATE.get() else {
        return CallNextHookEx(None, code, wparam, lparam);
    };

    let msg = wparam.0 as u32;
    let xbutton = ((mouse.mouseData >> 16) & 0xffff) as u16;
    let event = match msg {
        WM_LBUTTONDOWN => Some(InputEvent::MouseButton {
            button: MouseButton::Left,
            state: KeyState::Pressed,
        }),
        WM_LBUTTONUP => Some(InputEvent::MouseButton {
            button: MouseButton::Left,
            state: KeyState::Released,
        }),
        WM_RBUTTONDOWN => Some(InputEvent::MouseButton {
            button: MouseButton::Right,
            state: KeyState::Pressed,
        }),
        WM_RBUTTONUP => Some(InputEvent::MouseButton {
            button: MouseButton::Right,
            state: KeyState::Released,
        }),
        WM_MBUTTONDOWN => Some(InputEvent::MouseButton {
            button: MouseButton::Middle,
            state: KeyState::Pressed,
        }),
        WM_MBUTTONUP => Some(InputEvent::MouseButton {
            button: MouseButton::Middle,
            state: KeyState::Released,
        }),
        WM_XBUTTONDOWN => Some(InputEvent::MouseButton {
            button: match xbutton {
                1 => MouseButton::Back,
                2 => MouseButton::Forward,
                other => MouseButton::Other(other),
            },
            state: KeyState::Pressed,
        }),
        WM_XBUTTONUP => Some(InputEvent::MouseButton {
            button: match xbutton {
                1 => MouseButton::Back,
                2 => MouseButton::Forward,
                other => MouseButton::Other(other),
            },
            state: KeyState::Released,
        }),
        WM_MOUSEMOVE => {
            let (dx, dy) = if state.has_last.swap(true, Ordering::Relaxed) {
                let lx = state.last_x.load(Ordering::Relaxed);
                let ly = state.last_y.load(Ordering::Relaxed);
                ((mouse.pt.x - lx) as f32, (mouse.pt.y - ly) as f32)
            } else {
                (0.0, 0.0)
            };
            if !state.safety.swallowing.load(Ordering::Acquire) {
                state.last_x.store(mouse.pt.x, Ordering::Relaxed);
                state.last_y.store(mouse.pt.y, Ordering::Relaxed);
            }
            Some(InputEvent::MouseMoveRel { dx, dy })
        }
        WM_MOUSEWHEEL => {
            let delta = (mouse.mouseData >> 16) as i16;
            let dy = (delta as f32) / (WHEEL_DELTA as f32);
            Some(InputEvent::Scroll {
                source: ScrollSource::MouseWheel,
                delta: ScrollDelta::Line { dx: 0.0, dy },
            })
        }
        WM_MOUSEHWHEEL => {
            let delta = (mouse.mouseData >> 16) as i16;
            let dx = (delta as f32) / (WHEEL_DELTA as f32);
            Some(InputEvent::Scroll {
                source: ScrollSource::MouseWheel,
                delta: ScrollDelta::Line { dx, dy: 0.0 },
            })
        }
        _ => None,
    };

    if state.safety.enforce_deadlines_at(monotonic_now_ms()) {
        return CallNextHookEx(None, code, wparam, lparam);
    }

    if let Some(ev) = event {
        let _ = state.tx.try_send(CapturedEvent {
            event: ev,
            pointer_abs: Some((mouse.pt.x, mouse.pt.y)),
        });
    }

    if state.safety.swallowing.load(Ordering::Acquire) {
        LRESULT(1)
    } else {
        CallNextHookEx(None, code, wparam, lparam)
    }
}

pub fn start_capture(tx: Sender<CapturedEvent>, safety: CaptureSafety) -> Result<CaptureHandle> {
    HOOK_STATE
        .set(HookState {
            tx,
            safety: safety.clone(),
            escape_tracker: Mutex::new(EmergencyEscapeTracker::new()),
            last_x: AtomicI32::new(0),
            last_y: AtomicI32::new(0),
            has_last: AtomicBool::new(false),
        })
        .map_err(|_| DriverError::Platform("Windows hook already initialized".into()))?;

    let (ready_tx, ready_rx) = crossbeam_channel::bounded::<Result<()>>(1);
    thread::Builder::new()
        .name("rimless-win32-hook".into())
        .spawn(move || unsafe {
            let kb_hook = match SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook_proc), None, 0)
            {
                Ok(h) => h,
                Err(e) => {
                    let _ = ready_tx.send(Err(DriverError::Platform(e.to_string())));
                    return;
                }
            };
            let mouse_hook = match SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook_proc), None, 0) {
                Ok(h) => h,
                Err(e) => {
                    let _ = UnhookWindowsHookEx(kb_hook);
                    let _ = ready_tx.send(Err(DriverError::Platform(e.to_string())));
                    return;
                }
            };

            debug!("Windows low-level hooks active");
            let _ = ready_tx.send(Ok(()));

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            let _ = UnhookWindowsHookEx(kb_hook);
            let _ = UnhookWindowsHookEx(mouse_hook);
        })
        .map_err(|e| DriverError::Platform(format!("failed to spawn hook thread: {e}")))?;

    ready_rx
        .recv()
        .map_err(|e| DriverError::Platform(format!("hook thread exited early: {e}")))??;

    Ok(CaptureHandle { safety })
}
