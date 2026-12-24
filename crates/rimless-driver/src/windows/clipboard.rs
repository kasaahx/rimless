use std::ptr::copy_nonoverlapping;

use windows::core::w;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
    IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
};

use crate::{DriverError, Result};

/// Fast O(1) Windows clipboard change counter (`GetClipboardSequenceNumber`).
pub fn clipboard_change_count() -> Option<i64> {
    let seq = unsafe { GetClipboardSequenceNumber() };
    Some(seq as i64)
}

fn png_clipboard_format() -> Option<u32> {
    let fmt = unsafe { RegisterClipboardFormatW(w!("PNG")) };
    (fmt != 0).then_some(fmt)
}

struct ClipboardGuard;

impl ClipboardGuard {
    fn open() -> Result<Self> {
        // Retry briefly in case another app momentarily holds the clipboard lock.
        for _ in 0..5 {
            if unsafe { OpenClipboard(None) }.is_ok() {
                return Ok(Self);
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        Err(DriverError::Platform("OpenClipboard failed".into()))
    }
}

impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

/// Reads PNG image bytes from the Windows clipboard when the `"PNG"` format is present.
pub fn get_clipboard_image_png() -> Result<Option<Vec<u8>>> {
    let Some(fmt) = png_clipboard_format() else {
        return Ok(None);
    };
    if unsafe { IsClipboardFormatAvailable(fmt) }.is_err() {
        return Ok(None);
    }

    let _guard = ClipboardGuard::open()?;
    let handle = unsafe { GetClipboardData(fmt) }
        .map_err(|e| DriverError::Platform(format!("GetClipboardData(PNG): {e}")))?;
    if handle.0.is_null() {
        return Ok(None);
    }

    let hmem = windows::Win32::Foundation::HGLOBAL(handle.0);
    let size = unsafe { GlobalSize(hmem) };
    if size == 0 {
        return Ok(None);
    }
    let ptr = unsafe { GlobalLock(hmem) } as *const u8;
    if ptr.is_null() {
        return Ok(None);
    }
    let mut out = vec![0u8; size];
    unsafe {
        copy_nonoverlapping(ptr, out.as_mut_ptr(), size);
        let _ = GlobalUnlock(hmem);
    }
    Ok(Some(out))
}

/// Writes raw PNG bytes to the Windows clipboard under the standard `"PNG"` clipboard format.
pub fn set_clipboard_image_png(png: &[u8]) -> Result<()> {
    if png.is_empty() {
        return Ok(());
    }
    let fmt = png_clipboard_format()
        .ok_or_else(|| DriverError::Platform("RegisterClipboardFormatW(PNG) failed".into()))?;
    let _guard = ClipboardGuard::open()?;
    unsafe {
        EmptyClipboard()
            .map_err(|e| DriverError::Platform(format!("EmptyClipboard: {e}")))?;
        let hmem = GlobalAlloc(GMEM_MOVEABLE, png.len())
            .map_err(|e| DriverError::Platform(format!("GlobalAlloc: {e}")))?;
        let dst = GlobalLock(hmem) as *mut u8;
        if dst.is_null() {
            return Err(DriverError::Platform("GlobalLock failed".into()));
        }
        copy_nonoverlapping(png.as_ptr(), dst, png.len());
        let _ = GlobalUnlock(hmem);
        SetClipboardData(fmt, Some(HANDLE(hmem.0)))
            .map_err(|e| DriverError::Platform(format!("SetClipboardData(PNG): {e}")))?;
    }
    Ok(())
}
