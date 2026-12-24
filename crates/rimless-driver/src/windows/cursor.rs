use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::UI::WindowsAndMessaging::{
    CreateCursor, SetSystemCursor, SystemParametersInfoW, OCR_APPSTARTING, OCR_CROSS, OCR_HAND,
    OCR_IBEAM, OCR_NO, OCR_NORMAL, OCR_SIZEALL, OCR_SIZENESW, OCR_SIZENS, OCR_SIZENWSE,
    OCR_SIZEWE, OCR_WAIT, SPIF_SENDCHANGE, SPI_SETCURSORS, SYSTEM_CURSOR_ID,
};

static CURSOR_HIDDEN: AtomicBool = AtomicBool::new(false);

const SYSTEM_CURSORS: [SYSTEM_CURSOR_ID; 12] = [
    OCR_NORMAL,
    OCR_IBEAM,
    OCR_WAIT,
    OCR_CROSS,
    OCR_HAND,
    OCR_SIZENWSE,
    OCR_SIZENESW,
    OCR_SIZEWE,
    OCR_SIZENS,
    OCR_SIZEALL,
    OCR_NO,
    OCR_APPSTARTING,
];

/// Replaces standard Windows system cursors with a 1x1 transparent cursor so only ONE active
/// cursor is visible across the entire multi-computer desk.
///
/// Always paired with [`show_cursor`] (which calls `SystemParametersInfoW(SPI_SETCURSORS)`),
/// invoked unconditionally on `CaptureHandle::Drop`, emergency escape, and panic hook.
pub fn hide_cursor() {
    if CURSOR_HIDDEN.swap(true, Ordering::SeqCst) {
        return;
    }
    // 1x1 transparent monochrome cursor: AND mask = 0xFF (preserve screen), XOR mask = 0x00.
    let and_mask = [0xFFu8; 4];
    let xor_mask = [0x00u8; 4];
    unsafe {
        for cursor_id in SYSTEM_CURSORS {
            // Each `SetSystemCursor` takes ownership of the passed HCURSOR and destroys it later,
            // so we create a fresh 1x1 transparent cursor handle per slot.
            if let Ok(blank) = CreateCursor(
                None,
                0,
                0,
                1,
                1,
                and_mask.as_ptr() as *const _,
                xor_mask.as_ptr() as *const _,
            ) {
                let _ = SetSystemCursor(blank, cursor_id);
            }
        }
    }
}

/// Hides the stationary Windows cursor when another host owns active input focus.
pub fn hide_inactive_cursor() {
    hide_cursor();
}

/// Unconditionally restores all standard Windows system cursors from the active OS scheme.
pub fn show_cursor() {
    if CURSOR_HIDDEN.swap(false, Ordering::SeqCst) {
        unsafe {
            let _ = SystemParametersInfoW(SPI_SETCURSORS, 0, None, SPIF_SENDCHANGE);
        }
    }
}

/// Ensures the Windows hardware cursor is visible when receiving remote input.
pub fn ensure_cursor_visible() {
    show_cursor();
}
