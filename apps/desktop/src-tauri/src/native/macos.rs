use std::ffi::{c_char, c_void, CString};
use std::path::Path;
use std::sync::Mutex;

use rimless_daemon::config::HotkeyBinding;
use rimless_proto::KeyCode;
use tauri::{AppHandle, WebviewWindow};

const CMD_KEY: u32 = 1 << 8;
const SHIFT_KEY: u32 = 1 << 9;
const OPTION_KEY: u32 = 1 << 11;
const CONTROL_KEY: u32 = 1 << 12;

type HotkeyCallback = extern "C" fn(*mut c_void);

extern "C" {
    fn rimless_macos_configure_popup_window(ns_window_ptr: *mut c_void);
    fn rimless_macos_show_popup_fast(ns_window_ptr: *mut c_void);
    fn rimless_macos_show_window_no_focus(ns_window_ptr: *mut c_void);
    fn rimless_macos_hide_window(ns_window_ptr: *mut c_void);
    fn rimless_macos_position_popup(ns_window_ptr: *mut c_void, centered: bool);
    fn rimless_macos_position_preview_beside(
        main_ns_window_ptr: *mut c_void,
        preview_ns_window_ptr: *mut c_void,
        row_top_logical: f64,
    );
    fn rimless_macos_resize_popup_height(
        ns_window_ptr: *mut c_void,
        width_logical: f64,
        height_logical: f64,
    );
    fn rimless_macos_frontmost_pid() -> i32;
    fn rimless_macos_activate_pid(pid: i32);
    fn rimless_macos_register_clipboard_hotkey(
        keycode: u32,
        carbon_mods: u32,
        cb: HotkeyCallback,
        ctx: *mut c_void,
    ) -> bool;
    fn rimless_macos_unregister_clipboard_hotkey();
    fn rimless_macos_quicklook_image(utf8_path: *const c_char, restore_pid: i32) -> bool;
}

static HOTKEY_APP_HANDLE: Mutex<Option<AppHandle>> = Mutex::new(None);
static HOTKEY_TRIGGER: Mutex<Option<fn(&AppHandle)>> = Mutex::new(None);

extern "C" fn on_carbon_hotkey(_ctx: *mut c_void) {
    let app = HOTKEY_APP_HANDLE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let trigger = *HOTKEY_TRIGGER.lock().unwrap_or_else(|e| e.into_inner());
    if let (Some(app), Some(trigger)) = (app, trigger) {
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            trigger(&handle);
        });
    }
}

pub fn configure_popup_window(win: &WebviewWindow) {
    if let Ok(ptr) = win.ns_window() {
        unsafe {
            rimless_macos_configure_popup_window(ptr);
        }
    }
}

pub fn show_popup_fast(win: &WebviewWindow) {
    if let Ok(ptr) = win.ns_window() {
        unsafe {
            rimless_macos_show_popup_fast(ptr);
        }
    }
}

pub fn show_window_no_focus(win: &WebviewWindow) {
    if let Ok(ptr) = win.ns_window() {
        unsafe {
            rimless_macos_show_window_no_focus(ptr);
        }
    }
}

pub fn hide_window(win: &WebviewWindow) {
    let _ = win.hide();
    if let Ok(ptr) = win.ns_window() {
        unsafe {
            rimless_macos_hide_window(ptr);
        }
    }
}

pub fn position_popup(win: &WebviewWindow, centered: bool) {
    if let Ok(ptr) = win.ns_window() {
        unsafe {
            rimless_macos_position_popup(ptr, centered);
        }
    }
}

pub fn position_preview_beside_popup(
    main_win: &WebviewWindow,
    preview_win: &WebviewWindow,
    row_top_logical: f64,
) {
    if let (Ok(main_ptr), Ok(preview_ptr)) = (main_win.ns_window(), preview_win.ns_window()) {
        unsafe {
            rimless_macos_position_preview_beside(main_ptr, preview_ptr, row_top_logical);
        }
    }
}

pub fn resize_popup_height(win: &WebviewWindow, width_logical: f64, height_logical: f64) {
    if let Ok(ptr) = win.ns_window() {
        unsafe {
            rimless_macos_resize_popup_height(ptr, width_logical, height_logical);
        }
    }
}

pub fn capture_previous_frontmost_app() -> Option<i64> {
    let pid = unsafe { rimless_macos_frontmost_pid() };
    let self_pid = std::process::id() as i32;
    (pid > 0 && pid != self_pid).then_some(i64::from(pid))
}

pub fn restore_previous_frontmost_app(token: i64) {
    if let Ok(pid) = i32::try_from(token) {
        unsafe {
            rimless_macos_activate_pid(pid);
        }
    }
}

pub fn register_clipboard_hotkey(
    app: &AppHandle,
    binding: &HotkeyBinding,
    on_trigger: fn(&AppHandle),
) -> bool {
    let Some(vk) = keycode_to_mac_vk(binding.key) else {
        return false;
    };
    let mut mods = 0u32;
    if binding.super_key {
        mods |= CMD_KEY;
    }
    if binding.shift {
        mods |= SHIFT_KEY;
    }
    if binding.alt {
        mods |= OPTION_KEY;
    }
    if binding.ctrl {
        mods |= CONTROL_KEY;
    }
    *HOTKEY_APP_HANDLE.lock().unwrap_or_else(|e| e.into_inner()) = Some(app.clone());
    *HOTKEY_TRIGGER.lock().unwrap_or_else(|e| e.into_inner()) = Some(on_trigger);
    unsafe {
        rimless_macos_register_clipboard_hotkey(vk, mods, on_carbon_hotkey, std::ptr::null_mut())
    }
}

pub fn unregister_clipboard_hotkey() {
    unsafe {
        rimless_macos_unregister_clipboard_hotkey();
    }
}

pub fn preview_image_quicklook(path: &Path, restore_token: Option<i64>) -> bool {
    let Ok(cpath) = CString::new(path.to_string_lossy().as_bytes()) else {
        return false;
    };
    let pid = restore_token
        .and_then(|t| i32::try_from(t).ok())
        .unwrap_or(0);
    unsafe { rimless_macos_quicklook_image(cpath.as_ptr(), pid) }
}

fn keycode_to_mac_vk(code: KeyCode) -> Option<u32> {
    Some(match code {
        KeyCode::KeyA => 0x00,
        KeyCode::KeyS => 0x01,
        KeyCode::KeyD => 0x02,
        KeyCode::KeyF => 0x03,
        KeyCode::KeyH => 0x04,
        KeyCode::KeyG => 0x05,
        KeyCode::KeyZ => 0x06,
        KeyCode::KeyX => 0x07,
        KeyCode::KeyC => 0x08,
        KeyCode::KeyV => 0x09,
        KeyCode::KeyB => 0x0B,
        KeyCode::KeyQ => 0x0C,
        KeyCode::KeyW => 0x0D,
        KeyCode::KeyE => 0x0E,
        KeyCode::KeyR => 0x0F,
        KeyCode::KeyY => 0x10,
        KeyCode::KeyT => 0x11,
        KeyCode::Digit1 => 0x12,
        KeyCode::Digit2 => 0x13,
        KeyCode::Digit3 => 0x14,
        KeyCode::Digit4 => 0x15,
        KeyCode::Digit6 => 0x16,
        KeyCode::Digit5 => 0x17,
        KeyCode::Equal => 0x18,
        KeyCode::Digit9 => 0x19,
        KeyCode::Digit7 => 0x1A,
        KeyCode::Minus => 0x1B,
        KeyCode::Digit8 => 0x1C,
        KeyCode::Digit0 => 0x1D,
        KeyCode::BracketRight => 0x1E,
        KeyCode::KeyO => 0x1F,
        KeyCode::KeyU => 0x20,
        KeyCode::BracketLeft => 0x21,
        KeyCode::KeyI => 0x22,
        KeyCode::KeyP => 0x23,
        KeyCode::Enter => 0x24,
        KeyCode::KeyL => 0x25,
        KeyCode::KeyJ => 0x26,
        KeyCode::Quote => 0x27,
        KeyCode::KeyK => 0x28,
        KeyCode::Semicolon => 0x29,
        KeyCode::Backslash => 0x2A,
        KeyCode::Comma => 0x2B,
        KeyCode::Slash => 0x2C,
        KeyCode::KeyN => 0x2D,
        KeyCode::KeyM => 0x2E,
        KeyCode::Period => 0x2F,
        KeyCode::Tab => 0x30,
        KeyCode::Space => 0x31,
        KeyCode::Backquote => 0x32,
        KeyCode::Backspace => 0x33,
        KeyCode::Escape => 0x35,
        KeyCode::F1 => 0x7A,
        KeyCode::F2 => 0x78,
        KeyCode::F3 => 0x63,
        KeyCode::F4 => 0x76,
        KeyCode::F5 => 0x60,
        KeyCode::F6 => 0x61,
        KeyCode::F7 => 0x62,
        KeyCode::F8 => 0x64,
        KeyCode::F9 => 0x65,
        KeyCode::F10 => 0x6D,
        KeyCode::F11 => 0x67,
        KeyCode::F12 => 0x6F,
        _ => return None,
    })
}
