use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;

use rimless_daemon::config::HotkeyBinding;
use rimless_proto::KeyCode;
use tauri::{AppHandle, WebviewWindow};

const MOD_ALT: u32 = 0x0001;
const MOD_CONTROL: u32 = 0x0002;
const MOD_SHIFT: u32 = 0x0004;
const MOD_WIN: u32 = 0x0008;
const MOD_NOREPEAT: u32 = 0x4000;
const WM_HOTKEY: u32 = 0x0312;
const WM_QUIT: u32 = 0x0012;
const CLIPBOARD_HOTKEY_ID: i32 = 1;
const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
const DWMWCP_ROUND: u32 = 2;
const DWMWA_SYSTEMBACKDROP_TYPE: u32 = 38;
const DWMSBT_TRANSIENTWINDOW: u32 = 3; // Windows 11 Acrylic translucent blur
const SW_HIDE: i32 = 0;
const SW_SHOWNOACTIVATE: i32 = 4;
const SW_SHOW: i32 = 5;
const MONITOR_DEFAULTTONEAREST: u32 = 2;
const SWP_NOSIZE: u32 = 0x0001;
const SWP_NOZORDER: u32 = 0x0004;
const SWP_NOACTIVATE: u32 = 0x0010;
const HWND_TOPMOST: *mut c_void = -1isize as *mut c_void;

#[repr(C)]
struct Margins {
    cx_left_width: i32,
    cx_right_width: i32,
    cy_top_height: i32,
    cy_bottom_height: i32,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Point {
    x: i32,
    y: i32,
}

#[repr(C)]
struct MonitorInfo {
    cb_size: u32,
    rc_monitor: Rect,
    rc_work: Rect,
    dw_flags: u32,
}

#[repr(C)]
struct Msg {
    hwnd: *mut c_void,
    message: u32,
    w_param: usize,
    l_param: isize,
    time: u32,
    pt_x: i32,
    pt_y: i32,
}

#[link(name = "user32")]
extern "system" {
    fn GetForegroundWindow() -> *mut c_void;
    fn SetForegroundWindow(hwnd: *mut c_void) -> i32;
    fn GetCursorPos(point: *mut Point) -> i32;
    fn GetWindowRect(hwnd: *mut c_void, rect: *mut Rect) -> i32;
    fn GetDpiForWindow(hwnd: *mut c_void) -> u32;
    fn MonitorFromPoint(pt: Point, flags: u32) -> *mut c_void;
    fn MonitorFromWindow(hwnd: *mut c_void, flags: u32) -> *mut c_void;
    fn GetMonitorInfoW(hmonitor: *mut c_void, info: *mut MonitorInfo) -> i32;
    fn SetWindowPos(
        hwnd: *mut c_void,
        hwnd_insert_after: *mut c_void,
        x: i32,
        y: i32,
        cx: i32,
        cy: i32,
        flags: u32,
    ) -> i32;
    fn ShowWindow(hwnd: *mut c_void, cmd_show: i32) -> i32;
    fn RegisterHotKey(hwnd: *mut c_void, id: i32, fs_modifiers: u32, vk: u32) -> i32;
    fn UnregisterHotKey(hwnd: *mut c_void, id: i32) -> i32;
    fn GetMessageW(lp_msg: *mut Msg, hwnd: *mut c_void, min: u32, max: u32) -> i32;
    fn PostThreadMessageW(thread_id: u32, msg: u32, w_param: usize, l_param: isize) -> i32;
}

#[link(name = "dwmapi")]
extern "system" {
    fn DwmSetWindowAttribute(
        hwnd: *mut c_void,
        attribute: u32,
        pv_attribute: *const c_void,
        cb_attribute: u32,
    ) -> i32;
    fn DwmExtendFrameIntoClientArea(hwnd: *mut c_void, margins: *const Margins) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentThreadId() -> u32;
}

static HOTKEY_THREAD_ID: AtomicU32 = AtomicU32::new(0);
static HOTKEY_THREAD_JOIN: Mutex<Option<std::thread::JoinHandle<()>>> = Mutex::new(None);

pub fn configure_popup_window(win: &WebviewWindow) {
    if let Ok(hwnd) = win.hwnd() {
        let pref = DWMWCP_ROUND;
        let backdrop = DWMSBT_TRANSIENTWINDOW;
        let margins = Margins {
            cx_left_width: -1,
            cx_right_width: -1,
            cy_top_height: -1,
            cy_bottom_height: -1,
        };
        unsafe {
            let _ = DwmExtendFrameIntoClientArea(hwnd.0, &margins);
            let _ = DwmSetWindowAttribute(
                hwnd.0,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&pref as *const u32).cast::<c_void>(),
                std::mem::size_of::<u32>() as u32,
            );
            let _ = DwmSetWindowAttribute(
                hwnd.0,
                DWMWA_SYSTEMBACKDROP_TYPE,
                (&backdrop as *const u32).cast::<c_void>(),
                std::mem::size_of::<u32>() as u32,
            );
        }
    }
}

pub fn show_popup_fast(win: &WebviewWindow) {
    if let Ok(hwnd) = win.hwnd() {
        unsafe {
            let _ = ShowWindow(hwnd.0, SW_SHOW);
            let _ = SetForegroundWindow(hwnd.0);
        }
    }
    let _ = win.set_focus();
}

pub fn show_window_no_focus(win: &WebviewWindow) {
    if let Ok(hwnd) = win.hwnd() {
        unsafe {
            let _ = ShowWindow(hwnd.0, SW_SHOWNOACTIVATE);
        }
    }
}

pub fn hide_window(win: &WebviewWindow) {
    let _ = win.hide();
    if let Ok(hwnd) = win.hwnd() {
        unsafe {
            let _ = ShowWindow(hwnd.0, SW_HIDE);
        }
    }
}

/// Native Win32 physical-pixel placement (<0.05ms): reads `GetCursorPos`, `MonitorFromPoint`,
/// and `rcWork` (taskbar-aware) to place the window either at the cursor or optically centered
/// on the monitor containing the cursor without DPI double-scaling or caret drift.
pub fn position_popup(win: &WebviewWindow, centered: bool) {
    let Ok(hwnd) = win.hwnd() else {
        return;
    };
    let mut pt = Point::default();
    if unsafe { GetCursorPos(&mut pt) } == 0 {
        return;
    }
    let mut wrc = Rect::default();
    if unsafe { GetWindowRect(hwnd.0, &mut wrc) } == 0 {
        return;
    }
    let w = (wrc.right - wrc.left).max(1);
    let h = (wrc.bottom - wrc.top).max(1);

    let hmon = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) };
    let mut info = MonitorInfo {
        cb_size: std::mem::size_of::<MonitorInfo>() as u32,
        rc_monitor: Rect::default(),
        rc_work: Rect::default(),
        dw_flags: 0,
    };
    let (x, y) = if !hmon.is_null() && unsafe { GetMonitorInfoW(hmon, &mut info) } != 0 {
        let work = info.rc_work;
        let max_x = (work.right - w).max(work.left);
        let max_y = (work.bottom - h).max(work.top);
        if centered {
            let cx = work.left + ((work.right - work.left) - w) / 2;
            let cy = work.top + (((work.bottom - work.top) - h) as f64 * 0.42) as i32;
            (cx.clamp(work.left, max_x), cy.clamp(work.top, max_y))
        } else {
            (pt.x.clamp(work.left, max_x), pt.y.clamp(work.top, max_y))
        }
    } else {
        (pt.x, pt.y)
    };
    unsafe {
        let _ = SetWindowPos(
            hwnd.0,
            HWND_TOPMOST,
            x,
            y,
            0,
            0,
            SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

/// Positions the independent preview popover directly beside the main popup in native
/// Win32 physical pixels (preferring right, auto-flipping left near monitor right edge).
pub fn position_preview_beside_popup(
    main_win: &WebviewWindow,
    preview_win: &WebviewWindow,
    row_top_logical: f64,
) {
    let (Ok(main_hwnd), Ok(preview_hwnd)) = (main_win.hwnd(), preview_win.hwnd()) else {
        return;
    };
    let mut mf = Rect::default();
    let mut pf = Rect::default();
    if unsafe { GetWindowRect(main_hwnd.0, &mut mf) } == 0
        || unsafe { GetWindowRect(preview_hwnd.0, &mut pf) } == 0
    {
        return;
    }
    let pw = (pf.right - pf.left).max(1);
    let ph = (pf.bottom - pf.top).max(1);
    let scale = {
        let dpi = unsafe { GetDpiForWindow(main_hwnd.0) };
        if dpi >= 96 {
            f64::from(dpi) / 96.0
        } else {
            main_win.scale_factor().unwrap_or(1.0)
        }
    };
    let gap = (8.0 * scale).round() as i32;
    let pad = (6.0 * scale).round() as i32;

    let hmon = unsafe { MonitorFromWindow(main_hwnd.0, MONITOR_DEFAULTTONEAREST) };
    let mut info = MonitorInfo {
        cb_size: std::mem::size_of::<MonitorInfo>() as u32,
        rc_monitor: Rect::default(),
        rc_work: Rect::default(),
        dw_flags: 0,
    };
    let work = if !hmon.is_null() && unsafe { GetMonitorInfoW(hmon, &mut info) } != 0 {
        info.rc_work
    } else {
        Rect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        }
    };

    let right_x = mf.right + gap;
    let left_x = mf.left - pw - gap;
    let x = if right_x + pw <= work.right - pad {
        right_x
    } else if left_x >= work.left + pad {
        left_x
    } else {
        let max_x = (work.right - pw - pad).max(work.left + pad);
        right_x.clamp(work.left + pad, max_x)
    };

    let desired_y = mf.top + ((row_top_logical - 20.0) * scale).round() as i32;
    let max_y = (work.bottom - ph - pad).max(work.top + pad);
    let y = desired_y.clamp(work.top + pad, max_y);

    unsafe {
        let _ = SetWindowPos(
            preview_hwnd.0,
            HWND_TOPMOST,
            x,
            y,
            0,
            0,
            SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

/// Resizes a floating popup window vertically using exact single-scaled `GetDpiForWindow`
/// physical pixels (preventing Win32/WebView2 DPI double-scaling on high-DPI displays) while
/// keeping the top edge anchored and clamped inside the monitor's work area (`rcWork`).
pub fn resize_popup_height(win: &WebviewWindow, width_logical: f64, height_logical: f64) {
    let Ok(hwnd) = win.hwnd() else {
        return;
    };
    let mut rc = Rect::default();
    if unsafe { GetWindowRect(hwnd.0, &mut rc) } == 0 {
        return;
    }
    let dpi = unsafe { GetDpiForWindow(hwnd.0) };
    let scale = if dpi >= 96 {
        f64::from(dpi) / 96.0
    } else {
        win.scale_factor().unwrap_or(1.0)
    };
    let new_w = if width_logical > 0.0 {
        (width_logical * scale).round().max(1.0) as i32
    } else {
        (rc.right - rc.left).max(1)
    };
    let new_h = (height_logical * scale).round().max(1.0) as i32;
    let cur_w = rc.right - rc.left;
    let cur_h = rc.bottom - rc.top;
    if (cur_w - new_w).abs() <= 1 && (cur_h - new_h).abs() <= 1 {
        return;
    }

    let mut x = rc.left;
    let mut y = rc.top;
    let hmon = unsafe { MonitorFromWindow(hwnd.0, MONITOR_DEFAULTTONEAREST) };
    let mut info = MonitorInfo {
        cb_size: std::mem::size_of::<MonitorInfo>() as u32,
        rc_monitor: Rect::default(),
        rc_work: Rect::default(),
        dw_flags: 0,
    };
    if !hmon.is_null() && unsafe { GetMonitorInfoW(hmon, &mut info) } != 0 {
        let work = info.rc_work;
        let max_x = (work.right - new_w).max(work.left);
        let max_y = (work.bottom - new_h).max(work.top);
        x = x.clamp(work.left, max_x);
        y = y.clamp(work.top, max_y);
    }

    unsafe {
        let _ = SetWindowPos(
            hwnd.0,
            HWND_TOPMOST,
            x,
            y,
            new_w,
            new_h,
            SWP_NOACTIVATE | SWP_NOZORDER,
        );
    }
}

pub fn capture_previous_frontmost_app() -> Option<i64> {
    let hwnd = unsafe { GetForegroundWindow() };
    (!hwnd.is_null()).then_some(hwnd as isize as i64)
}

pub fn restore_previous_frontmost_app(token: i64) {
    if token != 0 {
        let hwnd = token as isize as *mut c_void;
        unsafe {
            let _ = SetForegroundWindow(hwnd);
        }
    }
}

pub fn unregister_clipboard_hotkey() {
    let tid = HOTKEY_THREAD_ID.swap(0, Ordering::SeqCst);
    if tid != 0 {
        unsafe {
            let _ = PostThreadMessageW(tid, WM_QUIT, 0, 0);
        }
    }
    if let Some(handle) = HOTKEY_THREAD_JOIN
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
    {
        let _ = handle.join();
    }
}

pub fn register_clipboard_hotkey(
    app: &AppHandle,
    binding: &HotkeyBinding,
    on_trigger: fn(&AppHandle),
) -> bool {
    unregister_clipboard_hotkey();
    let Some(vk) = keycode_to_win_vk(binding.key) else {
        return false;
    };
    let mut mods = MOD_NOREPEAT;
    if binding.alt {
        mods |= MOD_ALT;
    }
    if binding.ctrl {
        mods |= MOD_CONTROL;
    }
    if binding.shift {
        mods |= MOD_SHIFT;
    }
    if binding.super_key {
        mods |= MOD_WIN;
    }

    let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<bool>(1);
    let app_handle = app.clone();
    let join = std::thread::spawn(move || {
        let tid = unsafe { GetCurrentThreadId() };
        let ok =
            unsafe { RegisterHotKey(std::ptr::null_mut(), CLIPBOARD_HOTKEY_ID, mods, vk) } != 0;
        if ok {
            HOTKEY_THREAD_ID.store(tid, Ordering::SeqCst);
        }
        let _ = ready_tx.send(ok);
        if !ok {
            return;
        }
        let mut msg = Msg {
            hwnd: std::ptr::null_mut(),
            message: 0,
            w_param: 0,
            l_param: 0,
            time: 0,
            pt_x: 0,
            pt_y: 0,
        };
        while unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) } > 0 {
            if msg.message == WM_HOTKEY && msg.w_param == CLIPBOARD_HOTKEY_ID as usize {
                let handle = app_handle.clone();
                let _ = app_handle.run_on_main_thread(move || {
                    on_trigger(&handle);
                });
            }
        }
        unsafe {
            let _ = UnregisterHotKey(std::ptr::null_mut(), CLIPBOARD_HOTKEY_ID);
        }
    });

    let registered = ready_rx.recv().unwrap_or(false);
    if registered {
        *HOTKEY_THREAD_JOIN.lock().unwrap_or_else(|e| e.into_inner()) = Some(join);
    }
    registered
}

fn keycode_to_win_vk(code: KeyCode) -> Option<u32> {
    Some(match code {
        KeyCode::KeyA => 0x41,
        KeyCode::KeyB => 0x42,
        KeyCode::KeyC => 0x43,
        KeyCode::KeyD => 0x44,
        KeyCode::KeyE => 0x45,
        KeyCode::KeyF => 0x46,
        KeyCode::KeyG => 0x47,
        KeyCode::KeyH => 0x48,
        KeyCode::KeyI => 0x49,
        KeyCode::KeyJ => 0x4A,
        KeyCode::KeyK => 0x4B,
        KeyCode::KeyL => 0x4C,
        KeyCode::KeyM => 0x4D,
        KeyCode::KeyN => 0x4E,
        KeyCode::KeyO => 0x4F,
        KeyCode::KeyP => 0x50,
        KeyCode::KeyQ => 0x51,
        KeyCode::KeyR => 0x52,
        KeyCode::KeyS => 0x53,
        KeyCode::KeyT => 0x54,
        KeyCode::KeyU => 0x55,
        KeyCode::KeyV => 0x56,
        KeyCode::KeyW => 0x57,
        KeyCode::KeyX => 0x58,
        KeyCode::KeyY => 0x59,
        KeyCode::KeyZ => 0x5A,
        KeyCode::Digit0 => 0x30,
        KeyCode::Digit1 => 0x31,
        KeyCode::Digit2 => 0x32,
        KeyCode::Digit3 => 0x33,
        KeyCode::Digit4 => 0x34,
        KeyCode::Digit5 => 0x35,
        KeyCode::Digit6 => 0x36,
        KeyCode::Digit7 => 0x37,
        KeyCode::Digit8 => 0x38,
        KeyCode::Digit9 => 0x39,
        KeyCode::Space => 0x20,
        KeyCode::Tab => 0x09,
        KeyCode::Enter => 0x0D,
        KeyCode::Escape => 0x1B,
        KeyCode::Backspace => 0x08,
        KeyCode::F1 => 0x70,
        KeyCode::F2 => 0x71,
        KeyCode::F3 => 0x72,
        KeyCode::F4 => 0x73,
        KeyCode::F5 => 0x74,
        KeyCode::F6 => 0x75,
        KeyCode::F7 => 0x76,
        KeyCode::F8 => 0x77,
        KeyCode::F9 => 0x78,
        KeyCode::F10 => 0x79,
        KeyCode::F11 => 0x7A,
        KeyCode::F12 => 0x7B,
        _ => return None,
    })
}
