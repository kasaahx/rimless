use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use crossbeam_channel::Sender;
use rimless_proto::{DisplayDescriptor, InputEvent, LogicalRect, OsKind};
use thiserror::Error;

#[cfg(all(feature = "native", not(any(native_macos, native_windows))))]
mod clipboard;
pub mod edid;
pub mod raw_motion;
mod safety;
#[cfg_attr(not(native_windows), allow(dead_code))]
mod win_inject;

#[cfg(native_macos)]
mod macos;

#[cfg(native_windows)]
mod windows;

#[cfg(not(feature = "native"))]
pub fn get_clipboard_text() -> Result<Option<String>> {
    Err(DriverError::UnsupportedPlatform)
}
#[cfg(not(feature = "native"))]
pub fn set_clipboard_text(_: &str) -> Result<()> {
    Err(DriverError::UnsupportedPlatform)
}
#[cfg(all(feature = "native", not(any(native_macos, native_windows))))]
pub use clipboard::{get_clipboard_text, set_clipboard_text};
#[cfg(native_macos)]
pub use macos::gesture::{
    is_notification_center_open, probe_notification_center_clock_ax, toggle_notification_center_ax,
    CG_EVENT_TYPE_DOCK_CONTROL, CG_EVENT_TYPE_GESTURE,
};
#[cfg(native_macos)]
pub use macos::multitouch::{
    start_multitouch_gestures, start_multitouch_gestures_with_raw_tap, MultitouchHandle,
    MultitouchOutputMode, RawMultitouchFrame, ThreeFingerSwipeEngine,
};
#[cfg(native_macos)]
pub use macos::pasteboard::{get_clipboard_text, set_clipboard_text};
pub use safety::{
    install_cursor_panic_hook, monotonic_now_ms, CaptureSafety, EmergencyEscapeTracker,
};
#[cfg(native_windows)]
pub use windows::clipboard::{get_clipboard_text, set_clipboard_text};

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

pub const MODIFIER_MASK_CTRL: u8 = 1 << 0;
pub const MODIFIER_MASK_ALT: u8 = 1 << 1;
pub const MODIFIER_MASK_SHIFT: u8 = 1 << 2;
pub const MODIFIER_MASK_SUPER: u8 = 1 << 3;

/// Event captured from the host OS input hook.
#[derive(Debug, Clone, Copy)]
pub struct CapturedEvent {
    pub event: InputEvent,
    /// Current OS logical cursor coordinates when applicable.
    pub pointer_abs: Option<(i32, i32)>,
    /// Transition epoch at capture time (used by the hub to drop stale pre-transition moves).
    pub capture_epoch: u64,
    /// Live OS modifier bitmask (`MODIFIER_MASK_*`) sampled directly from the pointer event
    /// when supported by the platform hook, preventing stale modifier state after sleep/lock.
    pub modifier_mask: Option<u8>,
}

impl CapturedEvent {
    pub fn new(event: InputEvent, pointer_abs: Option<(i32, i32)>) -> Self {
        Self {
            event,
            pointer_abs,
            capture_epoch: 0,
            modifier_mask: None,
        }
    }

    pub fn with_epoch(
        event: InputEvent,
        pointer_abs: Option<(i32, i32)>,
        capture_epoch: u64,
    ) -> Self {
        Self {
            event,
            pointer_abs,
            capture_epoch,
            modifier_mask: None,
        }
    }
}

/// Handle to a running OS input capture thread. Dropping cleanly disables the hook and
/// unconditionally restores local cursor visibility and mouse-cursor association.
pub struct CaptureHandle {
    pub(crate) safety: CaptureSafety,
    #[cfg(native_macos)]
    pub(crate) run_loop_raw: usize,
    #[cfg(native_macos)]
    pub(crate) tap_port_raw: usize,
    #[cfg(native_macos)]
    pub(crate) session_tap_port_raw: usize,
    #[cfg(native_windows)]
    pub(crate) thread_id: u32,
}

impl CaptureHandle {
    pub fn safety(&self) -> &CaptureSafety {
        &self.safety
    }

    /// Re-enables the OS input hook if the OS disabled it (e.g. macOS display sleep / lock).
    /// Returns `true` when a disabled hook was recovered.
    pub fn ensure_tap_enabled(&self) -> bool {
        #[cfg(native_macos)]
        {
            macos::hook::ensure_tap_enabled(self.tap_port_raw, self.session_tap_port_raw)
        }
        #[cfg(not(native_macos))]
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
        #[cfg(native_macos)]
        macos::hook::stop_capture_handle(
            self.run_loop_raw,
            self.tap_port_raw,
            self.session_tap_port_raw,
        );
        #[cfg(native_windows)]
        windows::hook::stop_capture_handle(self.thread_id);
    }
}

/// Platform-native input injector.
pub struct InputInjector {
    #[cfg(native_macos)]
    inner: macos::injector::MacInjector,
    #[cfg(native_windows)]
    inner: windows::injector::WinInjector,
}

impl InputInjector {
    pub fn new() -> Result<Self> {
        #[cfg(native_macos)]
        {
            Ok(Self {
                inner: macos::injector::MacInjector::new()?,
            })
        }
        #[cfg(native_windows)]
        {
            Ok(Self {
                inner: windows::injector::WinInjector::new()?,
            })
        }
        #[cfg(not(any(native_macos, native_windows)))]
        {
            Err(DriverError::UnsupportedPlatform)
        }
    }

    pub fn set_display_bounds(&mut self, bounds: Vec<LogicalRect>) {
        #[cfg(any(native_macos, native_windows))]
        self.inner.set_display_bounds(bounds);
        #[cfg(not(any(native_macos, native_windows)))]
        let _ = bounds;
    }

    pub fn set_cursor_pos(&mut self, x: i32, y: i32) {
        #[cfg(any(native_macos, native_windows))]
        self.inner.set_cursor_pos(x, y);
        #[cfg(not(any(native_macos, native_windows)))]
        let _ = (x, y);
    }

    pub fn cursor_pos(&self) -> (i32, i32) {
        #[cfg(any(native_macos, native_windows))]
        {
            self.inner.cursor_pos()
        }
        #[cfg(not(any(native_macos, native_windows)))]
        {
            (0, 0)
        }
    }

    pub fn reset_modifiers(&mut self) {
        #[cfg(any(native_macos, native_windows))]
        self.inner.reset_modifiers();
    }

    pub fn inject(&mut self, event: InputEvent) -> Result<()> {
        self.inject_with_sender_os(event, None)
    }

    /// Injects an [`InputEvent`] with knowledge of the originating host OS so platform-asymmetric
    /// keys like `CapsLock` (macOS state-transition flags vs Windows momentary tap) behave
    /// consistently across Mac↔Win, Mac↔Mac, and Win↔Win links.
    pub fn inject_with_sender_os(
        &mut self,
        event: InputEvent,
        sender_os: Option<OsKind>,
    ) -> Result<()> {
        #[cfg(any(native_macos, native_windows))]
        {
            self.inner.inject_with_sender_os(event, sender_os)
        }
        #[cfg(not(any(native_macos, native_windows)))]
        {
            let _ = (event, sender_os);
            Err(DriverError::UnsupportedPlatform)
        }
    }
}

/// Enumerates all active physical displays with logical bounds, DPI scale, and physical mm size.
pub fn enumerate_displays() -> Result<Vec<DisplayDescriptor>> {
    #[cfg(native_macos)]
    {
        macos::display::enumerate_displays()
    }
    #[cfg(native_windows)]
    {
        windows::display::enumerate_displays()
    }
    #[cfg(not(any(native_macos, native_windows)))]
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
    #[cfg(native_macos)]
    {
        macos::hook::start_capture(tx, safety)
    }
    #[cfg(native_windows)]
    {
        windows::hook::start_capture(tx, safety)
    }
    #[cfg(not(any(native_macos, native_windows)))]
    {
        let _ = (tx, safety);
        Err(DriverError::UnsupportedPlatform)
    }
}

/// Runs the macOS AppKit accessory event loop on Thread 0 so the transparent cursor shield
/// can reliably hide & lock the cursor on macOS 15/26 (no-op on non-macOS).
pub fn run_macos_app_loop() {
    #[cfg(native_macos)]
    macos::cursor::run_macos_app_loop();
}

/// Stops the macOS AppKit event loop when the daemon shuts down (no-op on non-macOS).
pub fn stop_macos_app_loop() {
    #[cfg(native_macos)]
    macos::cursor::stop_macos_app_loop();
}

/// Hides and disassociates the local cursor while control is handed to a remote host.
pub fn hide_cursor() {
    #[cfg(native_macos)]
    macos::cursor::hide_cursor();
    #[cfg(native_windows)]
    windows::cursor::hide_cursor();
}

/// Hides and disassociates the local cursor anchored at `(x, y)` (activates the invisible
/// macOS cursor shield when the main AppKit loop is running).
pub fn hide_cursor_at(anchor: (i32, i32)) {
    #[cfg(not(any(native_macos, native_windows)))]
    let _ = anchor;
    #[cfg(native_macos)]
    macos::cursor::hide_cursor_at(Some(anchor));
    #[cfg(native_windows)]
    windows::cursor::hide_cursor_at(Some(anchor));
}

/// Lightweight off-callback maintenance keeping the local cursor hidden & disassociated while swallowing.
pub fn maintain_hidden_cursor(anchor: Option<(i32, i32)>, safety: Option<&CaptureSafety>) {
    #[cfg(native_macos)]
    macos::cursor::maintain_hidden_cursor(anchor, safety);
    #[cfg(native_windows)]
    windows::cursor::maintain_hidden_cursor(anchor, safety);
    #[cfg(not(any(native_macos, native_windows)))]
    let _ = (anchor, safety);
}

/// Declares local user activity to wake a sleeping display when remote control enters this host.
pub fn wake_display() {
    #[cfg(native_macos)]
    macos::cursor::wake_display();
    #[cfg(native_windows)]
    windows::cursor::wake_display();
}

/// Hides the stationary cursor on an inactive host without disassociating local mouse input.
pub fn hide_inactive_cursor() {
    hide_inactive_cursor_at(None);
}

/// Hides the inactive cursor and, on Windows, parks the Deskflow-style hider at `anchor`.
pub fn hide_inactive_cursor_at(anchor: Option<(i32, i32)>) {
    #[cfg(native_macos)]
    {
        let _ = anchor;
        macos::cursor::hide_inactive_cursor();
    }
    #[cfg(native_windows)]
    windows::cursor::hide_inactive_cursor_at(anchor);
    #[cfg(not(any(native_macos, native_windows)))]
    let _ = anchor;
}

/// Fast OS clipboard change counter when available (avoids re-reading unchanged payloads).
pub fn clipboard_change_count() -> Option<i64> {
    #[cfg(native_macos)]
    {
        macos::pasteboard::clipboard_change_count()
    }
    #[cfg(native_windows)]
    {
        windows::clipboard::clipboard_change_count()
    }
    #[cfg(not(any(native_macos, native_windows)))]
    {
        None
    }
}

/// Returns `true` when the current OS clipboard item is marked concealed/transient by a
/// password manager (macOS `org.nspasteboard.ConcealedType` / `TransientType` / `AutoGeneratedType`,
/// Windows `ExcludeClipboardContentFromMonitorProcessing` / `CanIncludeInClipboardHistory == 0`).
pub fn is_clipboard_concealed() -> bool {
    #[cfg(native_macos)]
    {
        macos::pasteboard::is_clipboard_concealed()
    }
    #[cfg(native_windows)]
    {
        windows::clipboard::is_clipboard_concealed()
    }
    #[cfg(not(any(native_macos, native_windows)))]
    {
        false
    }
}

/// Synthesizes a native OS paste chord (`Cmd+V` on macOS, `Ctrl+V` on Windows) tagged with
/// `RIMLESS_MAGIC_TAG` so Rimless's own input hook ignores the synthetic shortcut.
pub fn trigger_paste() -> Result<()> {
    #[cfg(any(native_macos, native_windows))]
    {
        use rimless_proto::{KeyCode, KeyState, PhysicalKey};

        let mut injector = InputInjector::new()?;
        #[cfg(native_macos)]
        let modifier = KeyCode::SuperLeft;
        #[cfg(native_windows)]
        let modifier = KeyCode::ControlLeft;

        let sequence = [
            InputEvent::Key {
                key: PhysicalKey::Code(modifier),
                state: KeyState::Pressed,
            },
            InputEvent::Key {
                key: PhysicalKey::Code(KeyCode::KeyV),
                state: KeyState::Pressed,
            },
            InputEvent::Key {
                key: PhysicalKey::Code(KeyCode::KeyV),
                state: KeyState::Released,
            },
            InputEvent::Key {
                key: PhysicalKey::Code(modifier),
                state: KeyState::Released,
            },
        ];

        for ev in sequence {
            if let Err(err) = injector.inject(ev) {
                injector.reset_modifiers();
                return Err(err);
            }
        }
        Ok(())
    }
    #[cfg(not(any(native_macos, native_windows)))]
    {
        Err(DriverError::UnsupportedPlatform)
    }
}

/// Reads a PNG image from the OS clipboard when present (macOS `public.png`, Windows `"PNG"`).
pub fn get_clipboard_image_png() -> Result<Option<Vec<u8>>> {
    #[cfg(native_macos)]
    {
        macos::pasteboard::get_clipboard_image_png()
    }
    #[cfg(native_windows)]
    {
        windows::clipboard::get_clipboard_image_png()
    }
    #[cfg(not(any(native_macos, native_windows)))]
    {
        Ok(None)
    }
}

/// Writes a PNG image to the OS clipboard (macOS `public.png`, Windows `"PNG"`).
pub fn set_clipboard_image_png(png: &[u8]) -> Result<()> {
    #[cfg(native_macos)]
    {
        macos::pasteboard::set_clipboard_image_png(png)
    }
    #[cfg(native_windows)]
    {
        windows::clipboard::set_clipboard_image_png(png)
    }
    #[cfg(not(any(native_macos, native_windows)))]
    {
        let _ = png;
        Ok(())
    }
}

/// Reads UTF-8 rich-text HTML from the OS clipboard when present (`public.html` on macOS,
/// `"HTML Format"` / `CF_HTML` on Windows).
pub fn get_clipboard_html() -> Result<Option<String>> {
    #[cfg(native_macos)]
    {
        macos::pasteboard::get_clipboard_html()
    }
    #[cfg(native_windows)]
    {
        windows::clipboard::get_clipboard_html()
    }
    #[cfg(not(any(native_macos, native_windows)))]
    {
        Ok(None)
    }
}

/// Writes UTF-8 rich-text HTML (plus optional plain-text fallback) atomically to the OS clipboard.
pub fn set_clipboard_html(html: &str, plain_text: Option<&str>) -> Result<()> {
    #[cfg(native_macos)]
    {
        macos::pasteboard::set_clipboard_html(html, plain_text)
    }
    #[cfg(native_windows)]
    {
        windows::clipboard::set_clipboard_html(html, plain_text)
    }
    #[cfg(not(any(native_macos, native_windows)))]
    {
        let _ = (html, plain_text);
        Ok(())
    }
}

/// Restores local cursor visibility and mouse-cursor association.
pub fn show_cursor() {
    #[cfg(native_macos)]
    macos::cursor::show_cursor();
    #[cfg(native_windows)]
    windows::cursor::show_cursor();
}

/// Unconditionally restores local cursor association and visibility (alias for [`show_cursor`]).
pub fn restore_local_cursor() {
    show_cursor();
}

/// Wakes and ensures the local hardware cursor is visible when receiving remote input.
pub fn ensure_cursor_visible() {
    #[cfg(native_macos)]
    macos::cursor::ensure_cursor_visible();
    #[cfg(native_windows)]
    windows::cursor::ensure_cursor_visible();
}

/// Warps the local cursor to logical coordinates `(x, y)`.
///
/// On Windows this also injects a tagged absolute `SendInput` move so Explorer dismisses
/// taskbar hover previews that `SetCursorPos` alone would leave stuck on screen.
pub fn warp_cursor(x: i32, y: i32) {
    #[cfg(not(any(native_macos, native_windows)))]
    let _ = (x, y);
    #[cfg(native_macos)]
    macos::cursor::warp_cursor(x as f64, y as f64);
    #[cfg(native_windows)]
    windows::injector::warp_cursor(x, y);
}

/// Current hardware cursor position in logical pixels, if the OS reports one.
pub fn cursor_position() -> Option<(i32, i32)> {
    #[cfg(native_macos)]
    {
        let (x, y) = macos::cursor::current_cursor_pos();
        Some((x.round() as i32, y.round() as i32))
    }
    #[cfg(native_windows)]
    {
        windows::injector::cursor_position()
    }
    #[cfg(not(any(native_macos, native_windows)))]
    {
        None
    }
}

/// Returns the foreground application's process/bundle identifier when available.
pub fn foreground_app() -> Option<String> {
    #[cfg(native_macos)]
    {
        macos::display::foreground_app()
    }
    #[cfg(native_windows)]
    {
        windows::display::foreground_app()
    }
    #[cfg(not(any(native_macos, native_windows)))]
    {
        None
    }
}

/// Active native OS foreground-app / active-Space notification handle. Dropping stops observation.
pub struct ForegroundWatchHandle {
    #[cfg(native_macos)]
    _inner: macos::display::MacForegroundWatchHandle,
    #[cfg(native_windows)]
    _inner: windows::display::WinForegroundWatchHandle,
}

/// Starts native OS foreground-app change notifications (macOS `NSWorkspace`, Windows
/// `SetWinEventHook`) instead of timer polling. Returns `None` on unsupported platforms.
pub fn start_foreground_watcher<F: Fn() + Send + Sync + 'static>(
    on_change: F,
) -> Option<ForegroundWatchHandle> {
    #[cfg(native_macos)]
    {
        Some(ForegroundWatchHandle {
            _inner: macos::display::start_foreground_watcher(on_change),
        })
    }
    #[cfg(native_windows)]
    {
        windows::display::start_foreground_watcher(on_change)
            .map(|_inner| ForegroundWatchHandle { _inner })
    }
    #[cfg(not(any(native_macos, native_windows)))]
    {
        let _ = on_change;
        None
    }
}

/// Returns `true` when the currently focused foreground window occupies a full display
/// (e.g. fullscreen game, fullscreen video, or macOS native fullscreen Space), excluding desktop shells.
pub fn is_foreground_fullscreen() -> bool {
    #[cfg(native_macos)]
    {
        macos::display::is_foreground_fullscreen()
    }
    #[cfg(native_windows)]
    {
        windows::display::is_foreground_fullscreen()
    }
    #[cfg(not(any(native_macos, native_windows)))]
    {
        false
    }
}

/// Returns `true` if OS input-capture / accessibility permissions are granted.
pub fn is_accessibility_trusted() -> bool {
    #[cfg(native_macos)]
    {
        macos::display::is_accessibility_trusted()
    }
    #[cfg(not(native_macos))]
    {
        true
    }
}

/// Returns `true` if OS global keyboard/mouse monitoring permission is granted (macOS Input Monitoring).
pub fn is_input_monitoring_trusted() -> bool {
    #[cfg(native_macos)]
    {
        macos::display::is_input_monitoring_trusted()
    }
    #[cfg(not(native_macos))]
    {
        true
    }
}

/// Triggers the native OS input-capture permission prompt when needed (macOS Accessibility dialog).
pub fn prompt_accessibility_permission() -> bool {
    #[cfg(native_macos)]
    {
        macos::display::prompt_accessibility_permission()
    }
    #[cfg(not(native_macos))]
    {
        true
    }
}

/// Prompts macOS Input Monitoring permission when not yet granted.
pub fn prompt_input_monitoring_permission() -> bool {
    #[cfg(native_macos)]
    {
        macos::display::prompt_input_monitoring_permission()
    }
    #[cfg(not(native_macos))]
    {
        true
    }
}

/// Hardware keyboard lock-key indicator state synced across hosts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LockKeyStates {
    pub caps_lock: bool,
    pub num_lock: bool,
    pub scroll_lock: bool,
}

/// Reads the local OS hardware lock-key state (Caps Lock / Num Lock / Scroll Lock).
pub fn get_lock_key_state() -> LockKeyStates {
    #[cfg(native_macos)]
    {
        macos::injector::get_lock_key_state()
    }
    #[cfg(native_windows)]
    {
        windows::injector::get_lock_key_state()
    }
    #[cfg(not(any(native_macos, native_windows)))]
    {
        LockKeyStates::default()
    }
}

/// Synchronizes local OS lock-key indicators to match `target`.
pub fn sync_lock_key_state(target: LockKeyStates) {
    sync_lock_key_state_for_source(target, true);
}

/// Synchronizes local OS lock-key indicators to match `target`, optionally preserving local
/// NumLock / ScrollLock when the sender OS (e.g. macOS) does not report those indicators.
pub fn sync_lock_key_state_for_source(target: LockKeyStates, sync_num_and_scroll: bool) {
    #[cfg(native_macos)]
    {
        let _ = sync_num_and_scroll;
        macos::injector::sync_lock_key_state(target);
    }
    #[cfg(native_windows)]
    windows::injector::sync_lock_key_state_for_source(target, sync_num_and_scroll);
    #[cfg(not(any(native_macos, native_windows)))]
    let _ = (target, sync_num_and_scroll);
}

/// Returns `true` when the local OS desktop session is currently locked.
pub fn is_screen_locked() -> bool {
    #[cfg(native_macos)]
    {
        macos::display::is_screen_locked()
    }
    #[cfg(native_windows)]
    {
        windows::display::is_screen_locked()
    }
    #[cfg(not(any(native_macos, native_windows)))]
    {
        false
    }
}

/// Locks the local OS screen/session (used when screen-lock synchronization is enabled).
pub fn lock_screen() -> Result<()> {
    #[cfg(native_macos)]
    {
        macos::display::lock_screen()
    }
    #[cfg(native_windows)]
    {
        windows::display::lock_screen()
    }
    #[cfg(not(any(native_macos, native_windows)))]
    {
        Err(DriverError::UnsupportedPlatform)
    }
}

/// Returns `true` when the daemon has elevated OS privileges (Windows Admin/SYSTEM token
/// enabling UAC/Administrator window injection; macOS Accessibility + Input Monitoring granted).
pub fn is_process_elevated() -> bool {
    #[cfg(native_windows)]
    {
        windows::display::is_process_elevated()
    }
    #[cfg(native_macos)]
    {
        is_accessibility_trusted() && is_input_monitoring_trusted()
    }
    #[cfg(not(any(native_macos, native_windows)))]
    {
        false
    }
}

/// Reads copied file paths from the OS clipboard (`public.file-url` on macOS, `CF_HDROP` on Windows).
pub fn get_clipboard_files() -> Result<Vec<std::path::PathBuf>> {
    #[cfg(native_macos)]
    {
        macos::pasteboard::get_clipboard_files()
    }
    #[cfg(native_windows)]
    {
        windows::clipboard::get_clipboard_files()
    }
    #[cfg(not(any(native_macos, native_windows)))]
    {
        Ok(Vec::new())
    }
}

/// Writes received file paths onto the OS clipboard (`public.file-url` on macOS, `CF_HDROP` on Windows)
/// so the user can immediately Cmd+V / Ctrl+V them into Finder, Explorer, Desktop, or any app.
pub fn set_clipboard_files(paths: &[std::path::PathBuf]) -> Result<()> {
    #[cfg(native_macos)]
    {
        macos::pasteboard::set_clipboard_files(paths)
    }
    #[cfg(native_windows)]
    {
        windows::clipboard::set_clipboard_files(paths)
    }
    #[cfg(not(any(native_macos, native_windows)))]
    {
        let _ = paths;
        Ok(())
    }
}

/// Result of an on-demand foreground window or display capture.
#[derive(Debug, Clone, PartialEq)]
pub struct CapturedContext {
    pub app_id: Option<String>,
    pub window_title: Option<String>,
    pub display_id: Option<String>,
    pub logical_rect: Option<LogicalRect>,
    pub dpi_scale: f32,
    pub png_bytes: Option<Vec<u8>>,
}

/// Non-prompting check for OS screen-recording permission (`CGPreflightScreenCaptureAccess`
/// on macOS; always `true` on Windows interactive desktop sessions).
pub fn is_screen_capture_trusted() -> bool {
    #[cfg(native_macos)]
    {
        macos::capture::is_screen_capture_trusted()
    }
    #[cfg(native_windows)]
    {
        windows::capture::is_screen_capture_trusted()
    }
    #[cfg(not(any(native_macos, native_windows)))]
    {
        false
    }
}

/// Explicitly requests OS screen-recording permission (macOS System Settings prompt).
/// Never called automatically on daemon startup.
pub fn prompt_screen_capture_permission() -> bool {
    #[cfg(native_macos)]
    {
        macos::capture::prompt_screen_capture_permission()
    }
    #[cfg(native_windows)]
    {
        windows::capture::prompt_screen_capture_permission()
    }
    #[cfg(not(any(native_macos, native_windows)))]
    {
        false
    }
}

/// Captures foreground window metadata and (for pixel scopes) a single-frame PNG.
/// Always run inside a blocking worker thread (`tokio::task::spawn_blocking`).
pub fn capture_context(
    scope: &rimless_proto::ContextScope,
    max_width: Option<u32>,
) -> Result<CapturedContext> {
    #[cfg(native_macos)]
    {
        macos::capture::capture_context(scope, max_width)
    }
    #[cfg(native_windows)]
    {
        windows::capture::capture_context(scope, max_width)
    }
    #[cfg(not(any(native_macos, native_windows)))]
    {
        let _ = (scope, max_width);
        Err(DriverError::UnsupportedPlatform)
    }
}

/// Returns `true` when macOS Secure Event Input is currently active (password field, Terminal
/// Secure Keyboard Entry, or login window), which blocks global keyboard capture on macOS.
pub fn is_secure_input_enabled() -> bool {
    #[cfg(native_macos)]
    {
        macos::display::is_secure_input_enabled()
    }
    #[cfg(not(native_macos))]
    {
        false
    }
}

/// On macOS, dismisses local Notification Center if WindowServer's internal right-edge fluid
/// gesture controller opened it while Rimless was forwarding the swipe to a remote peer.
pub fn dismiss_local_notification_center_if_opened() {
    #[cfg(native_macos)]
    macos::gesture::dismiss_local_notification_center_if_opened();
}

#[cfg(feature = "virtual-driver")]
pub mod virtual_driver;

/// Output boundary shared by native injection and in-memory KVM tests.
pub trait InputSink {
    fn deliver(&mut self, event: InputEvent, sender: Option<OsKind>) -> Result<()>;
    fn cursor(&self) -> (i32, i32);
    fn reset_modifiers(&mut self);
}

impl InputSink for InputInjector {
    fn deliver(&mut self, event: InputEvent, sender: Option<OsKind>) -> Result<()> {
        self.inject_with_sender_os(event, sender)
    }
    fn cursor(&self) -> (i32, i32) {
        self.cursor_pos()
    }
    fn reset_modifiers(&mut self) {
        InputInjector::reset_modifiers(self);
    }
}
