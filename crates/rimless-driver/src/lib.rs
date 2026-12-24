use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use crossbeam_channel::Sender;
use rimless_proto::{DisplayDescriptor, InputEvent};
use thiserror::Error;

mod clipboard;

#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "windows")]
mod windows;

pub use clipboard::{get_clipboard_text, set_clipboard_text, ClipboardDriver};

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

/// Handle to a running OS input capture thread.
pub struct CaptureHandle {
    #[allow(dead_code)]
    pub(crate) swallowing: Arc<AtomicBool>,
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

/// Starts non-blocking OS input capture.
///
/// When `swallowing` is `true`, local events are consumed (not delivered to local apps)
/// and forwarded through `tx` for remote routing.
pub fn start_capture(
    tx: Sender<CapturedEvent>,
    swallowing: Arc<AtomicBool>,
) -> Result<CaptureHandle> {
    #[cfg(target_os = "macos")]
    {
        macos::hook::start_capture(tx, swallowing)
    }
    #[cfg(target_os = "windows")]
    {
        windows::hook::start_capture(tx, swallowing)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (tx, swallowing);
        Err(DriverError::UnsupportedPlatform)
    }
}

/// Hides the local cursor while control is handed to a remote host.
pub fn hide_cursor() {
    #[cfg(target_os = "macos")]
    macos::cursor::hide_cursor();
}

/// Restores the local cursor when control returns to this host.
pub fn show_cursor() {
    #[cfg(target_os = "macos")]
    macos::cursor::show_cursor();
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
    #[cfg(target_os = "windows")]
    {
        windows::display::foreground_app()
    }
    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}
