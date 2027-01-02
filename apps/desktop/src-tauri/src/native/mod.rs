//! Platform-native window shell, focus restoration, Maccy-style instant cursor placement,
//! independent preview popover positioning, and OS-swallowing global hotkeys (ADR-004).

use rimless_daemon::config::HotkeyBinding;
use tauri::{AppHandle, WebviewWindow};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

pub fn configure_popup_window(win: &WebviewWindow) {
    #[cfg(target_os = "macos")]
    macos::configure_popup_window(win);
    #[cfg(windows)]
    windows::configure_popup_window(win);
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = win;
}

pub fn show_popup_fast(win: &WebviewWindow) {
    #[cfg(target_os = "macos")]
    macos::show_popup_fast(win);
    #[cfg(windows)]
    windows::show_popup_fast(win);
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = win.show();
        let _ = win.set_focus();
    }
}

pub fn show_window_no_focus(win: &WebviewWindow) {
    #[cfg(target_os = "macos")]
    macos::show_window_no_focus(win);
    #[cfg(windows)]
    windows::show_window_no_focus(win);
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = win.show();
}

pub fn hide_window(win: &WebviewWindow) {
    #[cfg(target_os = "macos")]
    macos::hide_window(win);
    #[cfg(windows)]
    windows::hide_window(win);
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = win.hide();
}

pub fn position_popup(win: &WebviewWindow, centered: bool) {
    #[cfg(target_os = "macos")]
    macos::position_popup(win, centered);
    #[cfg(windows)]
    windows::position_popup(win, centered);
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = centered;
        let _ = win.center();
    }
}

pub fn position_preview_beside_popup(
    main_win: &WebviewWindow,
    preview_win: &WebviewWindow,
    row_top_logical: f64,
) {
    #[cfg(target_os = "macos")]
    macos::position_preview_beside_popup(main_win, preview_win, row_top_logical);
    #[cfg(windows)]
    windows::position_preview_beside_popup(main_win, preview_win, row_top_logical);
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = (main_win, preview_win, row_top_logical);
}

pub fn resize_popup_height(win: &WebviewWindow, width_logical: f64, height_logical: f64) {
    #[cfg(target_os = "macos")]
    macos::resize_popup_height(win, width_logical, height_logical);
    #[cfg(windows)]
    windows::resize_popup_height(win, width_logical, height_logical);
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = win.set_size(tauri::LogicalSize::new(width_logical, height_logical));
    }
}

pub fn capture_previous_frontmost_app() -> Option<i64> {
    #[cfg(target_os = "macos")]
    {
        macos::capture_previous_frontmost_app()
    }
    #[cfg(windows)]
    {
        windows::capture_previous_frontmost_app()
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        None
    }
}

pub fn restore_previous_frontmost_app(token: i64) {
    #[cfg(target_os = "macos")]
    macos::restore_previous_frontmost_app(token);
    #[cfg(windows)]
    windows::restore_previous_frontmost_app(token);
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = token;
}

pub fn register_clipboard_hotkey(
    app: &AppHandle,
    binding: &HotkeyBinding,
    on_trigger: fn(&AppHandle),
) -> bool {
    #[cfg(target_os = "macos")]
    {
        macos::register_clipboard_hotkey(app, binding, on_trigger)
    }
    #[cfg(windows)]
    {
        windows::register_clipboard_hotkey(app, binding, on_trigger)
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = (app, binding, on_trigger);
        false
    }
}

pub fn unregister_clipboard_hotkey() {
    #[cfg(target_os = "macos")]
    macos::unregister_clipboard_hotkey();
    #[cfg(windows)]
    windows::unregister_clipboard_hotkey();
}

#[cfg(target_os = "macos")]
pub fn preview_image_quicklook(path: &std::path::Path, restore_token: Option<i64>) -> bool {
    macos::preview_image_quicklook(path, restore_token)
}
