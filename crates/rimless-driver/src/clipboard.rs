use std::time::{Duration, Instant};

use arboard::{Clipboard, Error as ArboardError};

use crate::{DriverError, Result};

const CLIPBOARD_RETRY_BUDGET: Duration = Duration::from_millis(250);
const CLIPBOARD_RETRY_SLEEP: Duration = Duration::from_millis(25);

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
        let deadline = Instant::now() + CLIPBOARD_RETRY_BUDGET;
        loop {
            match self.inner.get_text() {
                Ok(text) => return Ok(Some(text)),
                Err(ArboardError::ContentNotAvailable) => return Ok(None),
                Err(err) => {
                    if Instant::now() >= deadline {
                        return Err(DriverError::Platform(format!("clipboard read: {err}")));
                    }
                    std::thread::sleep(CLIPBOARD_RETRY_SLEEP);
                }
            }
        }
    }

    /// Writes plain UTF-8 text to the OS clipboard with a bounded 250ms retry budget.
    pub fn set_text(&mut self, text: &str) -> Result<()> {
        let deadline = Instant::now() + CLIPBOARD_RETRY_BUDGET;
        loop {
            match self.inner.set_text(text.to_owned()) {
                Ok(()) => return Ok(()),
                Err(err) => {
                    if Instant::now() >= deadline {
                        return Err(DriverError::Platform(format!("clipboard write: {err}")));
                    }
                    std::thread::sleep(CLIPBOARD_RETRY_SLEEP);
                }
            }
        }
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
