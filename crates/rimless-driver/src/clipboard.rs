use arboard::{Clipboard, Error as ArboardError};

use crate::{DriverError, Result};

/// Native OS plain-text clipboard handle.
pub struct ClipboardDriver {
    inner: Clipboard,
}

impl ClipboardDriver {
    pub fn new() -> Result<Self> {
        let inner =
            Clipboard::new().map_err(|err| DriverError::Platform(format!("clipboard: {err}")))?;
        Ok(Self { inner })
    }

    /// Reads the current plain-text clipboard contents, returning `Ok(None)` when the
    /// clipboard is empty or holds non-text data (such as an image or file list).
    pub fn get_text(&mut self) -> Result<Option<String>> {
        let mut last_err = None;
        for attempt in 0..10 {
            match self.inner.get_text() {
                Ok(text) => return Ok(Some(text)),
                Err(ArboardError::ContentNotAvailable) => return Ok(None),
                Err(ArboardError::ClipboardOccupied) if attempt < 9 => {
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
                Err(err) => {
                    last_err = Some(err);
                    if attempt < 9 {
                        std::thread::sleep(std::time::Duration::from_millis(25));
                    }
                }
            }
        }
        Err(DriverError::Platform(format!(
            "clipboard read: {}",
            last_err
                .map(|e| e.to_string())
                .unwrap_or_else(|| "clipboard occupied".into())
        )))
    }

    /// Writes plain UTF-8 text to the OS clipboard with brief lock-contention retries.
    pub fn set_text(&mut self, text: &str) -> Result<()> {
        let mut last_err = None;
        for attempt in 0..10 {
            match self.inner.set_text(text.to_owned()) {
                Ok(()) => return Ok(()),
                Err(ArboardError::ClipboardOccupied) if attempt < 9 => {
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
                Err(err) => {
                    last_err = Some(err);
                    if attempt < 9 {
                        std::thread::sleep(std::time::Duration::from_millis(25));
                    }
                }
            }
        }
        Err(DriverError::Platform(format!(
            "clipboard write: {}",
            last_err
                .map(|e| e.to_string())
                .unwrap_or_else(|| "clipboard occupied".into())
        )))
    }
}

/// Convenience one-shot read of the OS plain-text clipboard.
pub fn get_clipboard_text() -> Result<Option<String>> {
    let mut driver = ClipboardDriver::new()?;
    driver.get_text()
}

/// Convenience one-shot write to the OS plain-text clipboard.
pub fn set_clipboard_text(text: &str) -> Result<()> {
    let mut driver = ClipboardDriver::new()?;
    driver.set_text(text)
}
