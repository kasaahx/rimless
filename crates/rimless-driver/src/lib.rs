use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use crossbeam_channel::Sender;
use rimless_proto::{DisplayDescriptor, InputEvent, LogicalRect};
use thiserror::Error;

mod clipboard;
pub mod edid;
mod safety;

#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "windows")]
mod windows;

pub use clipboard::{get_clipboard_text, set_clipboard_text, ClipboardDriver};
#[cfg(target_os = "macos")]
pub use macos::multitouch::{
    start_multitouch_gestures, MultitouchHandle, MultitouchOutputMode, ThreeFingerSwipeEngine,
};
pub use safety::{
    install_cursor_panic_hook, monotonic_now_ms, CaptureSafety, EmergencyEscapeTracker,
};

#[derive(Debug, Error)]
pub enum DriverError {
    #[error("accessibility or input capture permission denied")]
    PermissionDenied,
    #[error("platform API error: {0}")]
    Platform(String),
    #[error("unsupported platform")]
    UnsupportedPlatform,
}

pub type Result<T> = std::result::Result<T, DriverError>;

/// Event captured from the host OS input hook.
#[derive(Debug, Clone, Copy)]
pub struct CapturedEvent {
    pub event: InputEvent,
    /// Current OS logical cursor coordinates when applicable.
    pub pointer_abs: Option<(i32, i32)>,
}

/// Handle to a running OS input capture thread. Dropping cleanly disables the hook and
/// unconditionally restores local cursor visibility and mouse-cursor association.
pub struct CaptureHandle {
    pub(crate) safety: CaptureSafety,
    #[cfg(target_os = "macos")]
    pub(crate) run_loop_raw: usize,
    #[cfg(target_os = "macos")]
    pub(crate) tap_port_raw: usize,
    #[cfg(target_os = "macos")]
    pub(crate) session_tap_port_raw: usize,
    #[cfg(target_os = "windows")]
    pub(crate) thread_id: u32,
}

impl CaptureHandle {
    pub fn safety(&self) -> &CaptureSafety {
        &self.safety
    }

    /// Re-enables the OS input hook if the OS disabled it (e.g. macOS display sleep / lock).
    /// Returns `true` when a disabled hook was recovered.
    pub fn ensure_tap_enabled(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            macos::hook::ensure_tap_enabled(self.tap_port_raw, self.session_tap_port_raw)
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    }
}

impl Drop for CaptureHandle {
    fn drop(&mut self) {
        self.safety
            .swallowing
            .store(false, std::sync::atomic::Ordering::SeqCst);
        restore_local_cursor();
        #[cfg(target_os = "macos")]
        macos::hook::stop_capture_handle(
            self.run_loop_raw,
            self.tap_port_raw,
            self.session_tap_port_raw,
        );
        #[cfg(target_os = "windows")]
        windows::hook::stop_capture_handle(self.thread_id);
    }
}

/// Platform-native input injector.
pub struct InputInjector {
    #[cfg(target_os = "macos")]
    inner: macos::injector::MacInjector,
    #[cfg(target_os = "windows")]
    inner: windows::injector::WinInjector,
}

impl InputInjector {
    pub fn new() -> Result<Self> {
        #[cfg(target_os = "macos")]
        {
            Ok(Self {
                inner: macos::injector::MacInjector::new()?,
            })
        }
        #[cfg(target_os = "windows")]
        {
            Ok(Self {
                inner: windows::injector::WinInjector::new()?,
            })
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            Err(DriverError::UnsupportedPlatform)
        }
    }

    pub fn set_display_bounds(&mut self, bounds: Vec<LogicalRect>) {
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        self.inner.set_display_bounds(bounds);
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        let _ = bounds;
    }

    pub fn set_cursor_pos(&mut self, x: i32, y: i32) {
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        self.inner.set_cursor_pos(x, y);
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        let _ = (x, y);
    }

    pub fn cursor_pos(&self) -> (i32, i32) {
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        {
            self.inner.cursor_pos()
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            (0, 0)
        }
    }

    pub fn reset_modifiers(&mut self) {
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        self.inner.reset_modifiers();
    }

    pub fn inject(&mut self, event: InputEvent) -> Result<()> {
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        {
            self.inner.inject(event)
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            let _ = event;
            Err(DriverError::UnsupportedPlatform)
        }
    }

    /// Injects a serialized macOS `CGEventCreateData` gesture frame (`NSEventTypeGesture = 29`)
    /// tagged with `RIMLESS_MAGIC_TAG` to prevent loopback.
    pub fn inject_macos_raw_gesture(&mut self, bytes: &[u8]) -> Result<()> {
        #[cfg(target_os = "macos")]
        {
            macos::gesture::post_serialized_cg_event(bytes)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = bytes;
            Ok(())
        }
    }
}

/// Enumerates all active physical displays with logical bounds, DPI scale, and physical mm size.
pub fn enumerate_displays() -> Result<Vec<DisplayDescriptor>> {
    #[cfg(target_os = "macos")]
    {
        macos::display::enumerate_displays()
    }
    #[cfg(target_os = "windows")]
    {
        windows::display::enumerate_displays()
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        Err(DriverError::UnsupportedPlatform)
    }
}

/// Starts non-blocking OS input capture using a default [`CaptureSafety`] wrapper.
pub fn start_capture(
    tx: Sender<CapturedEvent>,
    swallowing: Arc<AtomicBool>,
) -> Result<CaptureHandle> {
    start_capture_with_safety(tx, CaptureSafety::new(swallowing))
}

/// Starts non-blocking OS input capture with hook-level emergency escape and atomic watchdog.
pub fn start_capture_with_safety(
    tx: Sender<CapturedEvent>,
    safety: CaptureSafety,
) -> Result<CaptureHandle> {
    #[cfg(target_os = "macos")]
    {
        macos::hook::start_capture(tx, safety)
    }
    #[cfg(target_os = "windows")]
    {
        windows::hook::start_capture(tx, safety)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (tx, safety);
        Err(DriverError::UnsupportedPlatform)
    }
}

/// Runs the macOS AppKit accessory event loop on Thread 0 so the transparent cursor shield
/// can reliably hide & lock the cursor on macOS 15/26 (no-op on non-macOS).
pub fn run_macos_app_loop() {
    #[cfg(target_os = "macos")]
    macos::cursor::run_macos_app_loop();
}

/// Stops the macOS AppKit event loop when the daemon shuts down (no-op on non-macOS).
pub fn stop_macos_app_loop() {
    #[cfg(target_os = "macos")]
    macos::cursor::stop_macos_app_loop();
}

/// Hides and disassociates the local cursor while control is handed to a remote host.
pub fn hide_cursor() {
    #[cfg(target_os = "macos")]
    macos::cursor::hide_cursor();
    #[cfg(target_os = "windows")]
    windows::cursor::hide_cursor();
}

/// Hides and disassociates the local cursor anchored at `(x, y)` (activates the invisible
/// macOS cursor shield when the main AppKit loop is running).
pub fn hide_cursor_at(anchor: (i32, i32)) {
    #[cfg(target_os = "macos")]
    macos::cursor::hide_cursor_at(Some(anchor));
    #[cfg(target_os = "windows")]
    {
        let _ = anchor;
        windows::cursor::hide_cursor();
    }
}

/// Lightweight off-callback maintenance keeping the local cursor hidden & disassociated while swallowing.
pub fn maintain_hidden_cursor(anchor: Option<(i32, i32)>) {
    #[cfg(target_os = "macos")]
    macos::cursor::maintain_hidden_cursor(anchor);
    #[cfg(not(target_os = "macos"))]
    let _ = anchor;
}

/// Declares local user activity to wake a sleeping display when remote control enters this host.
pub fn wake_display() {
    #[cfg(target_os = "macos")]
    macos::cursor::wake_display();
    #[cfg(target_os = "windows")]
    windows::cursor::wake_display();
}

/// Hides the stationary cursor on an inactive host without disassociating local mouse input.
pub fn hide_inactive_cursor() {
    #[cfg(target_os = "macos")]
    macos::cursor::hide_inactive_cursor();
    #[cfg(target_os = "windows")]
    windows::cursor::hide_inactive_cursor();
}

/// Fast OS clipboard change counter when available (avoids re-reading unchanged payloads).
pub fn clipboard_change_count() -> Option<i64> {
    #[cfg(target_os = "macos")]
    {
        macos::pasteboard::clipboard_change_count()
    }
    #[cfg(target_os = "windows")]
    {
        windows::clipboard::clipboard_change_count()
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        None
    }
}

/// Reads a PNG image from the OS clipboard when present (macOS `public.png`, Windows `"PNG"`).
pub fn get_clipboard_image_png() -> Result<Option<Vec<u8>>> {
    #[cfg(target_os = "macos")]
    {
        macos::pasteboard::get_clipboard_image_png()
    }
    #[cfg(target_os = "windows")]
    {
        windows::clipboard::get_clipboard_image_png()
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        Ok(None)
    }
}

/// Writes a PNG image to the OS clipboard (macOS `public.png`, Windows `"PNG"`).
pub fn set_clipboard_image_png(png: &[u8]) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        macos::pasteboard::set_clipboard_image_png(png)
    }
    #[cfg(target_os = "windows")]
    {
        windows::clipboard::set_clipboard_image_png(png)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = png;
        Ok(())
    }
}

/// Reads UTF-8 rich-text HTML from the OS clipboard when present (`public.html` on macOS,
/// `"HTML Format"` / `CF_HTML` on Windows).
pub fn get_clipboard_html() -> Result<Option<String>> {
    #[cfg(target_os = "macos")]
    {
        macos::pasteboard::get_clipboard_html()
    }
    #[cfg(target_os = "windows")]
    {
        windows::clipboard::get_clipboard_html()
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        Ok(None)
    }
}

/// Writes UTF-8 rich-text HTML (plus optional plain-text fallback) atomically to the OS clipboard.
pub fn set_clipboard_html(html: &str, plain_text: Option<&str>) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        macos::pasteboard::set_clipboard_html(html, plain_text)
    }
    #[cfg(target_os = "windows")]
    {
        windows::clipboard::set_clipboard_html(html, plain_text)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (html, plain_text);
        Ok(())
    }
}

/// Restores local cursor visibility and mouse-cursor association.
pub fn show_cursor() {
    #[cfg(target_os = "macos")]
    macos::cursor::show_cursor();
    #[cfg(target_os = "windows")]
    windows::cursor::show_cursor();
}

/// Unconditionally restores local cursor association and visibility (alias for [`show_cursor`]).
pub fn restore_local_cursor() {
    show_cursor();
}

/// Wakes and ensures the local hardware cursor is visible when receiving remote input.
pub fn ensure_cursor_visible() {
    #[cfg(target_os = "macos")]
    macos::cursor::ensure_cursor_visible();
    #[cfg(target_os = "windows")]
    windows::cursor::ensure_cursor_visible();
}

/// Warps the local cursor to logical coordinates `(x, y)`.
pub fn warp_cursor(x: i32, y: i32) {
    #[cfg(target_os = "macos")]
    macos::cursor::warp_cursor(x as f64, y as f64);
    #[cfg(target_os = "windows")]
    windows::injector::warp_cursor(x, y);
}

/// Returns the foreground application's process/bundle identifier when available.
pub fn foreground_app() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        macos::display::foreground_app()
    }
    #[cfg(target_os = "windows")]
    {
        windows::display::foreground_app()
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        None
    }
}

/// Returns `true` when the currently focused foreground window occupies a full display
/// (e.g. fullscreen game, fullscreen video, or macOS native fullscreen Space), excluding desktop shells.
pub fn is_foreground_fullscreen() -> bool {
    #[cfg(target_os = "macos")]
    {
        macos::display::is_foreground_fullscreen()
    }
    #[cfg(target_os = "windows")]
    {
        windows::display::is_foreground_fullscreen()
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        false
    }
}

/// Returns `true` if OS input-capture / accessibility permissions are granted.
pub fn is_accessibility_trusted() -> bool {
    #[cfg(target_os = "macos")]
    {
        macos::display::is_accessibility_trusted()
    }
    #[cfg(not(target_os = "macos"))]
    {
        true
    }
}

/// Returns `true` if OS global keyboard/mouse monitoring permission is granted (macOS Input Monitoring).
pub fn is_input_monitoring_trusted() -> bool {
    #[cfg(target_os = "macos")]
    {
        macos::display::is_input_monitoring_trusted()
    }
    #[cfg(not(target_os = "macos"))]
    {
        true
    }
}

/// Triggers the native OS input-capture permission prompt when needed (macOS Accessibility dialog).
pub fn prompt_accessibility_permission() -> bool {
    #[cfg(target_os = "macos")]
    {
        macos::display::prompt_accessibility_permission()
    }
    #[cfg(not(target_os = "macos"))]
    {
        true
    }
}

/// Prompts macOS Input Monitoring permission when not yet granted.
pub fn prompt_input_monitoring_permission() -> bool {
    #[cfg(target_os = "macos")]
    {
        macos::display::prompt_input_monitoring_permission()
    }
    #[cfg(not(target_os = "macos"))]
    {
        true
    }
}

/// Returns `true` when macOS Secure Event Input is currently active (password field, Terminal
/// Secure Keyboard Entry, or login window), which blocks global keyboard capture on macOS.
pub fn is_secure_input_enabled() -> bool {
    #[cfg(target_os = "macos")]
    {
        macos::display::is_secure_input_enabled()
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}
