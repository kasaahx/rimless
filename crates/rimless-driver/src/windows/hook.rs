use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use crossbeam_channel::Sender;
use rimless_proto::{
    InputEvent, KeyState, MouseButton, ScrollDelta, ScrollSource, RIMLESS_MAGIC_TAG,
};
use tracing::debug;
use windows::Win32::Foundation::{LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThread, GetCurrentThreadId, SetPriorityClass, SetThreadPriority,
    HIGH_PRIORITY_CLASS, THREAD_PRIORITY_TIME_CRITICAL,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::safety::{monotonic_now_ms, CaptureSafety, EmergencyEscapeTracker};
use crate::windows::keymap::scancode_to_physical_key;
use crate::{CaptureHandle, CapturedEvent, DriverError, Result};

fn is_rimless_injected(extra_info: usize) -> bool {
    extra_info == RIMLESS_MAGIC_TAG as usize || (extra_info as u32) == (RIMLESS_MAGIC_TAG as u32)
}

struct HookState {
    tx: Sender<CapturedEvent>,
    safety: CaptureSafety,
    escape_tracker: Mutex<EmergencyEscapeTracker>,
    last_x: AtomicI32,
    last_y: AtomicI32,
    has_last: AtomicBool,
}

static HOOK_STATE: Mutex<Option<Arc<HookState>>> = Mutex::new(None);

fn current_hook_state() -> Option<Arc<HookState>> {
    HOOK_STATE.lock().ok().and_then(|g| g.clone())
}

/// Signals the Win32 low-level hook message loop thread to unhook and exit cleanly,
/// allowing unlimited clean reconnects without ever failing with "already initialized".
pub fn stop_capture_handle(thread_id: u32) {
    if let Ok(mut guard) = HOOK_STATE.lock() {
        *guard = None;
    }
    if thread_id != 0 {
        unsafe {
            let _ = PostThreadMessageW(thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
}

unsafe extern "system" fn keyboard_hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code < 0 {
        return CallNextHookEx(None, code, wparam, lparam);
    }

    let kb = *(lparam.0 as *const KBDLLHOOKSTRUCT);

    // Loopback protection via magic tag (Windows win32k truncates `dwExtraInfo` to 32 bits on
    // `SendInput` -> `WH_KEYBOARD_LL`/`WH_MOUSE_LL`, so match the 32-bit tag as well).
    if is_rimless_injected(kb.dwExtraInfo) {
        return CallNextHookEx(None, code, wparam, lparam);
    }

    let Some(state) = current_hook_state() else {
        return CallNextHookEx(None, code, wparam, lparam);
    };

    // Reconstruct 0xe000 prefix for extended keys (arrows, Win, right Ctrl/Alt, Delete, etc.).
    // Windows sets `LLKHF_EXTENDED` on Right Shift (`0x36`), even though Right Shift is NOT an
    // extended scancode (same quirk handled in Deskflow `MSWindowsHook.cpp`).
    let base_sc = kb.scanCode & 0x00ff;
    let extended = (kb.flags.0 & LLKHF_EXTENDED.0) != 0 && base_sc != 0x36;
    let full_scancode = if extended { 0xe000 | base_sc } else { base_sc };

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

    if is_rimless_injected(mouse.dwExtraInfo) {
        return CallNextHookEx(None, code, wparam, lparam);
    }

    let Some(state) = current_hook_state() else {
        return CallNextHookEx(None, code, wparam, lparam);
    };

    let now_ms = monotonic_now_ms();
    if state.safety.enforce_deadlines_at(now_ms) {
        return CallNextHookEx(None, code, wparam, lparam);
    }

    let swallowing_now = state.safety.swallowing.load(Ordering::Acquire);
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
            // Let our own `SetCursorPos(anchor)` warp pass through to Windows even if `swallowing`
            // is already set, so the Windows cursor actually moves off the bottom taskbar to the
            // center anchor without generating a bogus relative jump!
            if state.safety.recently_warped(now_ms, 40) {
                let is_anchor_warp = state
                    .safety
                    .cursor_anchor()
                    .is_some_and(|(ax, ay)| mouse.pt.x == ax && mouse.pt.y == ay);
                if is_anchor_warp || !swallowing_now {
                    state.last_x.store(mouse.pt.x, Ordering::Relaxed);
                    state.last_y.store(mouse.pt.y, Ordering::Relaxed);
                    state.has_last.store(true, Ordering::Relaxed);
                    return CallNextHookEx(None, code, wparam, lparam);
                }
            }

            if swallowing_now {
                // Returning `LRESULT(1)` keeps the hardware cursor pinned at its actual current
                // `GetCursorPos` coordinate (`cur`). Computing `mouse.pt - cur` directly yields
                // the exact per-event relative delta without any drift even if the OS or a lock
                // screen moved the cursor away from the nominal anchor.
                let mut cur = POINT::default();
                let (ax, ay) = if GetCursorPos(&mut cur).is_ok() {
                    (cur.x, cur.y)
                } else {
                    state.safety.cursor_anchor().unwrap_or((
                        state.last_x.load(Ordering::Relaxed),
                        state.last_y.load(Ordering::Relaxed),
                    ))
                };
                let dx = (mouse.pt.x - ax) as f32;
                let dy = (mouse.pt.y - ay) as f32;
                if dx == 0.0 && dy == 0.0 {
                    None
                } else {
                    Some(InputEvent::MouseMoveRel { dx, dy })
                }
            } else {
                // `WH_MOUSE_LL` fires BEFORE Windows clamps `mouse.pt` to the desktop monitor
                // bounds, while `GetCursorPos` returns the current already-clamped cursor position.
                // Computing `(dx, dy)` relative to `cur` preserves true outward bezel push deltas
                // instead of zeroing or inverting when pushing repeatedly against a monitor edge.
                let mut cur = POINT::default();
                let have_cur = GetCursorPos(&mut cur).is_ok();
                let (dx, dy) = if have_cur {
                    ((mouse.pt.x - cur.x) as f32, (mouse.pt.y - cur.y) as f32)
                } else if state.has_last.swap(true, Ordering::Relaxed) {
                    let lx = state.last_x.load(Ordering::Relaxed);
                    let ly = state.last_y.load(Ordering::Relaxed);
                    ((mouse.pt.x - lx) as f32, (mouse.pt.y - ly) as f32)
                } else {
                    (0.0, 0.0)
                };
                if have_cur {
                    state.last_x.store(cur.x, Ordering::Relaxed);
                    state.last_y.store(cur.y, Ordering::Relaxed);
                    state.has_last.store(true, Ordering::Relaxed);
                } else {
                    state.last_x.store(mouse.pt.x, Ordering::Relaxed);
                    state.last_y.store(mouse.pt.y, Ordering::Relaxed);
                }
                Some(InputEvent::MouseMoveRel { dx, dy })
            }
        }
        WM_MOUSEWHEEL => {
            let raw = (mouse.mouseData >> 16) as i16;
            let is_precision_touchpad = raw.unsigned_abs() % (WHEEL_DELTA as u16) != 0;
            if is_precision_touchpad {
                // Precision touchpad fractional high-resolution scroll -> Pixel trackpad event.
                let dy = (raw as f32) * (36.0 / WHEEL_DELTA as f32);
                Some(InputEvent::Scroll {
                    source: ScrollSource::Trackpad,
                    delta: ScrollDelta::Pixel { dx: 0.0, dy },
                })
            } else {
                let dy = (raw as f32) / (WHEEL_DELTA as f32);
                Some(InputEvent::Scroll {
                    source: ScrollSource::MouseWheel,
                    delta: ScrollDelta::Line { dx: 0.0, dy },
                })
            }
        }
        WM_MOUSEHWHEEL => {
            let raw = (mouse.mouseData >> 16) as i16;
            let is_precision_touchpad = raw.unsigned_abs() % (WHEEL_DELTA as u16) != 0;
            if is_precision_touchpad {
                let dx = (raw as f32) * (36.0 / WHEEL_DELTA as f32);
                Some(InputEvent::Scroll {
                    source: ScrollSource::Trackpad,
                    delta: ScrollDelta::Pixel { dx, dy: 0.0 },
                })
            } else {
                let dx = (raw as f32) / (WHEEL_DELTA as f32);
                Some(InputEvent::Scroll {
                    source: ScrollSource::MouseWheel,
                    delta: ScrollDelta::Line { dx, dy: 0.0 },
                })
            }
        }
        _ => None,
    };

    if let Some(ev) = event {
        let _ = state.tx.try_send(CapturedEvent {
            event: ev,
            pointer_abs: Some((mouse.pt.x, mouse.pt.y)),
        });
    }

    if swallowing_now {
        LRESULT(1)
    } else {
        CallNextHookEx(None, code, wparam, lparam)
    }
}

pub fn start_capture(tx: Sender<CapturedEvent>, safety: CaptureSafety) -> Result<CaptureHandle> {
    let new_state = Arc::new(HookState {
        tx,
        safety: safety.clone(),
        escape_tracker: Mutex::new(EmergencyEscapeTracker::new()),
        last_x: AtomicI32::new(0),
        last_y: AtomicI32::new(0),
        has_last: AtomicBool::new(false),
    });

    {
        let mut guard = HOOK_STATE
            .lock()
            .map_err(|_| DriverError::Platform("HOOK_STATE lock poisoned".into()))?;
        *guard = Some(new_state);
    }

    let (ready_tx, ready_rx) = crossbeam_channel::bounded::<Result<u32>>(1);
    thread::Builder::new()
        .name("rimless-win32-hook".into())
        .spawn(move || unsafe {
            // Ensure Windows Task Scheduler (`schtasks` defaults to `BelowNormal`) never starves
            // our system-wide `WH_MOUSE_LL` / `WH_KEYBOARD_LL` hook thread.
            let _ = SetPriorityClass(GetCurrentProcess(), HIGH_PRIORITY_CLASS);
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);

            let tid = GetCurrentThreadId();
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

            debug!(thread_id = tid, "Windows low-level hooks active");
            let _ = ready_tx.send(Ok(tid));

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            let _ = UnhookWindowsHookEx(kb_hook);
            let _ = UnhookWindowsHookEx(mouse_hook);
        })
        .map_err(|e| DriverError::Platform(format!("failed to spawn hook thread: {e}")))?;

    let thread_id = ready_rx
        .recv()
        .map_err(|e| DriverError::Platform(format!("hook thread exited early: {e}")))??;

    Ok(CaptureHandle { safety, thread_id })
}
