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
        match self.inner.get_text() {
            Ok(text) => Ok(Some(text)),
            Err(ArboardError::ContentNotAvailable) => Ok(None),
            Err(err) => Err(DriverError::Platform(format!("clipboard read: {err}"))),
        }
    }

    /// Writes plain UTF-8 text to the OS clipboard.
    pub fn set_text(&mut self, text: &str) -> Result<()> {
        self.inner
            .set_text(text.to_owned())
            .map_err(|err| DriverError::Platform(format!("clipboard write: {err}")))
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
