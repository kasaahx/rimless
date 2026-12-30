use std::cell::RefCell;
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Instant;

use crossbeam_channel::Sender;
use rimless_proto::{
    InputEvent, KeyState, LogicalRect, MouseButton, ScrollDelta, ScrollSource, RIMLESS_MAGIC_TAG,
};
use tracing::{debug, warn};
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{MonitorFromPoint, MONITOR_DEFAULTTOPRIMARY};
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, REG_VALUE_TYPE,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThread, GetCurrentThreadId, SetPriorityClass, SetThreadPriority,
    HIGH_PRIORITY_CLASS, THREAD_PRIORITY_TIME_CRITICAL,
};
use windows::Win32::UI::HiDpi::{
    GetDpiForMonitor, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    MDT_EFFECTIVE_DPI,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::Input::{
    GetRawInputData, RegisterRawInputDevices, HRAWINPUT, MOUSE_MOVE_ABSOLUTE, RAWINPUT,
    RAWINPUTDEVICE, RAWINPUTHEADER, RIDEV_INPUTSINK, RID_INPUT, RIM_TYPEMOUSE,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::raw_motion::{
    filter_ll_pinned_delta, is_interior_to_displays, RawMotionTracker, WindowsPointerProfile,
};
use crate::safety::{monotonic_now_ms, CaptureSafety, EmergencyEscapeTracker};
use crate::win_inject::is_windows_win_chord_companion;
use crate::windows::display::enumerate_displays;
use crate::windows::keymap::scancode_to_physical_key;
use crate::{CaptureHandle, CapturedEvent, DriverError, Result};

unsafe fn sample_windows_modifier_mask() -> u8 {
    let mut mask = 0u8;
    if (GetAsyncKeyState(i32::from(VK_CONTROL.0)) as u16 & 0x8000) != 0 {
        mask |= crate::MODIFIER_MASK_CTRL;
    }
    if (GetAsyncKeyState(i32::from(VK_MENU.0)) as u16 & 0x8000) != 0 {
        mask |= crate::MODIFIER_MASK_ALT;
    }
    if (GetAsyncKeyState(i32::from(VK_SHIFT.0)) as u16 & 0x8000) != 0 {
        mask |= crate::MODIFIER_MASK_SHIFT;
    }
    if ((GetAsyncKeyState(i32::from(VK_LWIN.0)) as u16
        | GetAsyncKeyState(i32::from(VK_RWIN.0)) as u16)
        & 0x8000)
        != 0
    {
        mask |= crate::MODIFIER_MASK_SUPER;
    }
    mask
}

#[link(name = "winmm")]
extern "system" {
    fn timeBeginPeriod(uperiod: u32) -> u32;
    fn timeEndPeriod(uperiod: u32) -> u32;
}

/// RAII guard raising Windows' system timer resolution to 1 ms while input capture is active so
/// Tokio's 1 ms UDP coalescing deadline wakes on schedule instead of stalling for 15.6 ms ticks.
struct HighResTimerGuard {
    active: bool,
}

impl HighResTimerGuard {
    fn enable_1ms() -> Self {
        let active = unsafe { timeBeginPeriod(1) == 0 };
        Self { active }
    }
}

impl Drop for HighResTimerGuard {
    fn drop(&mut self) {
        if self.active {
            unsafe {
                let _ = timeEndPeriod(1);
            }
        }
    }
}

static MONOTONIC_US_EPOCH: OnceLock<Instant> = OnceLock::new();

fn monotonic_now_us() -> u64 {
    MONOTONIC_US_EPOCH
        .get_or_init(Instant::now)
        .elapsed()
        .as_micros() as u64
}

fn is_rimless_injected(extra_info: usize) -> bool {
    extra_info == RIMLESS_MAGIC_TAG as usize || (extra_info as u32) == (RIMLESS_MAGIC_TAG as u32)
}

fn query_windows_pointer_profile() -> WindowsPointerProfile {
    let mut profile = WindowsPointerProfile::default();
    unsafe {
        let mut speed: i32 = 10;
        if SystemParametersInfoW(
            SPI_GETMOUSESPEED,
            0,
            Some(&mut speed as *mut i32 as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_ok()
        {
            profile.sensitivity = speed.clamp(1, 20);
        }

        let mut mouse_params = [0i32; 3];
        if SystemParametersInfoW(
            SPI_GETMOUSE,
            0,
            Some(mouse_params.as_mut_ptr() as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_ok()
        {
            profile.enhance_precision = mouse_params[2] != 0;
        }

        let hmon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        if !hmon.is_invalid() {
            let mut dpi_x: u32 = 96;
            let mut dpi_y: u32 = 96;
            if GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).is_ok()
                && dpi_x >= 96
            {
                profile.dpi_scale = (dpi_x as f32 / 96.0).clamp(1.0, 4.0);
            }
        }

        let mut hkey = HKEY::default();
        let subkey = HSTRING::from(r"Control Panel\Mouse");
        if RegOpenKeyExW(HKEY_CURRENT_USER, &subkey, Some(0), KEY_READ, &mut hkey).is_ok() {
            let mut buf = [0u8; 64];
            let mut reg_type = REG_VALUE_TYPE::default();

            let mut len = buf.len() as u32;
            let x_name = HSTRING::from("SmoothMouseXCurve");
            if RegQueryValueExW(
                hkey,
                &x_name,
                None,
                Some(&mut reg_type),
                Some(buf.as_mut_ptr()),
                Some(&mut len),
            )
            .is_ok()
            {
                if let Some(curve) =
                    WindowsPointerProfile::decode_smooth_curve(&buf[..len as usize])
                {
                    profile.smooth_x = curve;
                }
            }

            let mut len = buf.len() as u32;
            let y_name = HSTRING::from("SmoothMouseYCurve");
            if RegQueryValueExW(
                hkey,
                &y_name,
                None,
                Some(&mut reg_type),
                Some(buf.as_mut_ptr()),
                Some(&mut len),
            )
            .is_ok()
            {
                if let Some(curve) =
                    WindowsPointerProfile::decode_smooth_curve(&buf[..len as usize])
                {
                    profile.smooth_y = curve;
                }
            }

            let _ = RegCloseKey(hkey);
        }
    }
    profile
}

struct HookThreadLocal {
    raw_motion: RawMotionTracker,
    display_bounds: Vec<LogicalRect>,
}

impl HookThreadLocal {
    fn new() -> Self {
        let profile = query_windows_pointer_profile();
        let display_bounds = enumerate_displays()
            .map(|ds| ds.into_iter().map(|d| d.logical_rect).collect())
            .unwrap_or_default();
        Self {
            raw_motion: RawMotionTracker::new(profile),
            display_bounds,
        }
    }

    fn refresh(&mut self) {
        self.raw_motion.set_profile(query_windows_pointer_profile());
        if let Ok(ds) = enumerate_displays() {
            self.display_bounds = ds.into_iter().map(|d| d.logical_rect).collect();
        }
    }
}

thread_local! {
    /// Accessed exclusively on the single `rimless-win32-hook` thread (both `WH_MOUSE_LL` and
    /// `WM_INPUT` dispatch sequentially on this thread, requiring zero locks on the hot path).
    static THREAD_MOTION: RefCell<Option<HookThreadLocal>> = const { RefCell::new(None) };
}

struct HookState {
    tx: Sender<CapturedEvent>,
    safety: CaptureSafety,
    escape_tracker: Mutex<EmergencyEscapeTracker>,
    last_x: AtomicI32,
    last_y: AtomicI32,
    has_last: AtomicBool,
}

thread_local! {
    static HOOK_STATE: RefCell<Option<Arc<HookState>>> = const { RefCell::new(None) };
}

fn current_hook_state() -> Option<Arc<HookState>> {
    HOOK_STATE.with(|state| state.borrow().clone())
}

/// Signals the Win32 low-level hook message loop thread to unhook and exit cleanly,
/// allowing unlimited clean reconnects without ever failing with "already initialized".
pub fn stop_capture_handle(thread_id: u32) {
    if thread_id != 0 {
        unsafe {
            let _ = PostThreadMessageW(thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
}

unsafe extern "system" fn raw_input_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_INPUT => {
            let Some(state) = current_hook_state() else {
                return DefWindowProcW(hwnd, msg, wparam, lparam);
            };
            let now_ms = monotonic_now_ms();
            if state.safety.enforce_deadlines_at(now_ms) {
                return LRESULT(0);
            }

            let mut raw = RAWINPUT::default();
            let mut size = size_of::<RAWINPUT>() as u32;
            let got = GetRawInputData(
                HRAWINPUT(lparam.0 as *mut c_void),
                RID_INPUT,
                Some(&mut raw as *mut RAWINPUT as *mut c_void),
                &mut size,
                size_of::<RAWINPUTHEADER>() as u32,
            );
            if got == u32::MAX || raw.header.dwType != RIM_TYPEMOUSE.0 {
                return LRESULT(0);
            }
            // Ignore synthetic `SendInput` events (Windows stamps `hDevice == NULL` on injected input).
            if raw.header.hDevice.is_invalid() {
                return LRESULT(0);
            }

            let mouse = raw.data.mouse;
            if (mouse.usFlags.0 & MOUSE_MOVE_ABSOLUTE.0) != 0 {
                return LRESULT(0);
            }
            let raw_dx = mouse.lLastX;
            let raw_dy = mouse.lLastY;
            if raw_dx == 0 && raw_dy == 0 {
                return LRESULT(0);
            }

            let swallowing_now = state.safety.swallowing.load(Ordering::Acquire);
            let now_us = monotonic_now_us();
            let recently_warped = state.safety.recently_warped(now_ms, 60);
            let lx = state.last_x.load(Ordering::Relaxed);
            let ly = state.last_y.load(Ordering::Relaxed);

            let maybe_delta = THREAD_MOTION.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let tl = borrow.get_or_insert_with(HookThreadLocal::new);
                let interior = !swallowing_now
                    && !recently_warped
                    && is_interior_to_displays(lx, ly, &tl.display_bounds, 8);
                tl.raw_motion
                    .on_raw_move(raw_dx, raw_dy, now_us, now_ms, swallowing_now, interior)
            });

            if let Some((dx, dy)) = maybe_delta {
                let epoch = state.safety.capture_epoch();
                state.safety.forward_capture(
                    &state.tx,
                    CapturedEvent::with_epoch(InputEvent::MouseMoveRel { dx, dy }, None, epoch),
                );
            }
            LRESULT(0)
        }
        WM_SETTINGCHANGE | WM_DISPLAYCHANGE => {
            THREAD_MOTION.with(|cell| {
                if let Some(tl) = cell.borrow_mut().as_mut() {
                    tl.refresh();
                }
            });
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn create_raw_input_window() -> Option<HWND> {
    let class_name: Vec<u16> = "RimlessRawInputSink\0".encode_utf16().collect();
    let wc = WNDCLASSW {
        lpfnWndProc: Some(raw_input_wnd_proc),
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };
    let _ = RegisterClassW(&wc);
    let hwnd = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        PCWSTR(class_name.as_ptr()),
        PCWSTR(class_name.as_ptr()),
        WINDOW_STYLE(0),
        0,
        0,
        0,
        0,
        Some(HWND_MESSAGE),
        None,
        None,
        None,
    )
    .ok()?;

    let device = RAWINPUTDEVICE {
        usUsagePage: 0x01, // HID_USAGE_PAGE_GENERIC
        usUsage: 0x02,     // HID_USAGE_GENERIC_MOUSE
        dwFlags: RIDEV_INPUTSINK,
        hwndTarget: hwnd,
    };
    if let Err(err) = RegisterRawInputDevices(&[device], size_of::<RAWINPUTDEVICE>() as u32) {
        warn!(%err, "RegisterRawInputDevices failed; falling back to WH_MOUSE_LL deltas");
        let _ = DestroyWindow(hwnd);
        return None;
    }
    Some(hwnd)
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

    // Win+Ctrl+Arrow virtual-desktop chords rewrite `dwExtraInfo` on companion downs and inject
    // VK 0xE8. Let those events reach Windows, but do not enqueue them: a captured `Key` while
    // `Receiving` is treated as local reclaim and would snap control back to the sender.
    if is_windows_win_chord_companion(kb.vkCode, kb.dwExtraInfo, kb.flags.0) {
        if state.safety.swallowing.load(Ordering::Acquire) {
            return LRESULT(1);
        }
        return CallNextHookEx(None, code, wparam, lparam);
    }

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
        state.safety.forward_capture(
            &state.tx,
            CapturedEvent::with_epoch(event, None, state.safety.capture_epoch()),
        );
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
            let recently_warped = state.safety.recently_warped(now_ms, 40);
            if recently_warped {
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
                // When physical `WM_INPUT` (Raw Input) is active, it delivers lossless hardware
                // relative deltas immune to `SetCursorPos(anchor)` warp races and `LRESULT(1)`
                // sub-pixel truncation. Only fall back to `mouse.pt - GetCursorPos()` if a
                // non-raw pointing device (e.g. Precision Touchpad / RDP) is driving movement.
                let use_ll_fallback = THREAD_MOTION.with(|cell| {
                    let mut borrow = cell.borrow_mut();
                    let tl = borrow.get_or_insert_with(HookThreadLocal::new);
                    tl.raw_motion.on_ll_swallowed_move()
                });
                if !use_ll_fallback {
                    None
                } else {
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
                    filter_ll_pinned_delta(dx, dy, recently_warped)
                        .map(|(dx, dy)| InputEvent::MouseMoveRel { dx, dy })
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
                    let calib_ok = !state.safety.recently_warped(now_ms, 60);
                    THREAD_MOTION.with(|cell| {
                        let mut borrow = cell.borrow_mut();
                        let tl = borrow.get_or_insert_with(HookThreadLocal::new);
                        let interior = calib_ok
                            && is_interior_to_displays(cur.x, cur.y, &tl.display_bounds, 8)
                            && is_interior_to_displays(
                                mouse.pt.x,
                                mouse.pt.y,
                                &tl.display_bounds,
                                8,
                            );
                        tl.raw_motion.on_ll_local_move(dx, dy, now_ms, interior);
                    });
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
        let mut captured = CapturedEvent::with_epoch(
            ev,
            Some((mouse.pt.x, mouse.pt.y)),
            state.safety.capture_epoch(),
        );
        if !swallowing_now && matches!(captured.event, InputEvent::MouseMoveRel { .. }) {
            captured.modifier_mask = Some(sample_windows_modifier_mask());
        }
        state.safety.forward_capture(&state.tx, captured);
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

    let (ready_tx, ready_rx) = crossbeam_channel::bounded::<Result<u32>>(1);
    thread::Builder::new()
        .name("rimless-win32-hook".into())
        .spawn(move || unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            // Ensure Windows Task Scheduler (`schtasks` defaults to `BelowNormal`) never starves
            // our system-wide `WH_MOUSE_LL` / `WH_KEYBOARD_LL` / `WM_INPUT` hook thread.
            let _ = SetPriorityClass(GetCurrentProcess(), HIGH_PRIORITY_CLASS);
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
            let _timer_guard = HighResTimerGuard::enable_1ms();

            THREAD_MOTION.with(|cell| {
                *cell.borrow_mut() = Some(HookThreadLocal::new());
            });
            HOOK_STATE.with(|state| *state.borrow_mut() = Some(new_state));
            let raw_hwnd = create_raw_input_window();

            let tid = GetCurrentThreadId();
            let kb_hook = match SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook_proc), None, 0)
            {
                Ok(h) => h,
                Err(e) => {
                    if let Some(hwnd) = raw_hwnd {
                        let _ = DestroyWindow(hwnd);
                    }
                    let _ = ready_tx.send(Err(DriverError::Platform(e.to_string())));
                    return;
                }
            };
            let mouse_hook = match SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook_proc), None, 0) {
                Ok(h) => h,
                Err(e) => {
                    let _ = UnhookWindowsHookEx(kb_hook);
                    if let Some(hwnd) = raw_hwnd {
                        let _ = DestroyWindow(hwnd);
                    }
                    let _ = ready_tx.send(Err(DriverError::Platform(e.to_string())));
                    return;
                }
            };

            debug!(
                thread_id = tid,
                raw_input = raw_hwnd.is_some(),
                "Windows low-level hooks + Raw Input active"
            );
            let _hider = crate::windows::cursor_hider::Hider::install();
            let _ = ready_tx.send(Ok(tid));

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            let _ = UnhookWindowsHookEx(kb_hook);
            let _ = UnhookWindowsHookEx(mouse_hook);
            if let Some(hwnd) = raw_hwnd {
                let _ = DestroyWindow(hwnd);
            }
            THREAD_MOTION.with(|cell| {
                *cell.borrow_mut() = None;
            });
        })
        .map_err(|e| DriverError::Platform(format!("failed to spawn hook thread: {e}")))?;

    let thread_id = ready_rx
        .recv()
        .map_err(|e| DriverError::Platform(format!("hook thread exited early: {e}")))??;

    Ok(CaptureHandle { safety, thread_id })
}
