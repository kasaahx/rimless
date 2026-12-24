use std::ffi::{c_char, c_void};
use std::sync::atomic::{AtomicBool, Ordering};

use core_graphics::display::CGDisplay;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct CGPointFfi {
    pub x: f64,
    pub y: f64,
}

type CFTypeRef = *const c_void;
type CFStringRef = *const c_void;

/// Ensures `CGDisplayHideCursor` and `CGDisplayShowCursor` remain strictly 1:1 balanced so
/// macOS's internal cursor-hide reference counter never drifts out of sync.
static CURSOR_HIDDEN: AtomicBool = AtomicBool::new(false);

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGMainDisplayID() -> u32;
    fn CGWarpMouseCursorPosition(p: CGPointFfi) -> i32;
    fn CGEventCreate(source: *const c_void) -> *const c_void;
    fn CGEventGetLocation(event: *const c_void) -> CGPointFfi;
    fn CGDisplayHideCursor(display: u32) -> i32;
    fn CGDisplayShowCursor(display: u32) -> i32;
    fn CGAssociateMouseAndMouseCursorPosition(connected: bool) -> i32;
    fn CGSetLocalEventsSuppressionInterval(seconds: f64) -> i32;
    fn _CGSDefaultConnection() -> i32;
    fn CGSSetConnectionProperty(cid: i32, target: i32, key: CFStringRef, value: CFTypeRef) -> i32;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFStringCreateWithCString(
        alloc: *const c_void,
        s: *const c_char,
        encoding: u32,
    ) -> CFStringRef;
    fn CFRelease(cf: CFTypeRef);
    static kCFBooleanTrue: CFTypeRef;
}

/// Removes the default 250ms post-warp local event suppression delay.
pub fn disable_warp_suppression() {
    unsafe {
        let _ = CGSetLocalEventsSuppressionInterval(0.0);
    }
}

fn enable_background_cursor_control() {
    unsafe {
        let key = CFStringCreateWithCString(
            std::ptr::null(),
            c"SetsCursorInBackground".as_ptr(),
            0, // kCFStringEncodingMacRoman
        );
        if !key.is_null() {
            let conn = _CGSDefaultConnection();
            let _ = CGSSetConnectionProperty(conn, conn, key, kCFBooleanTrue);
            CFRelease(key);
        }
    }
}

fn all_active_display_ids() -> Vec<u32> {
    CGDisplay::active_displays()
        .ok()
        .filter(|ids| !ids.is_empty())
        .unwrap_or_else(|| vec![unsafe { CGMainDisplayID() }])
}

/// Hides the local cursor across all active displays and disassociates mouse motion from the
/// local cursor position so relative deltas (`MOUSE_EVENT_DELTA_X/Y`) stream cleanly without
/// moving the local cursor or triggering macOS hot corners / Dock while routing remotely.
pub fn hide_cursor() {
    enable_background_cursor_control();
    disable_warp_suppression();
    unsafe {
        let _ = CGAssociateMouseAndMouseCursorPosition(false);
        if !CURSOR_HIDDEN.swap(true, Ordering::AcqRel) {
            for id in all_active_display_ids() {
                let _ = CGDisplayHideCursor(id);
            }
        }
    }
}

/// Re-associates mouse motion with the local cursor and restores cursor visibility cleanly.
pub fn show_cursor() {
    enable_background_cursor_control();
    disable_warp_suppression();
    unsafe {
        let _ = CGAssociateMouseAndMouseCursorPosition(true);
        if CURSOR_HIDDEN.swap(false, Ordering::AcqRel) {
            for id in all_active_display_ids() {
                let _ = CGDisplayShowCursor(id);
            }
        }
    }
}

pub fn warp_cursor(x: f64, y: f64) {
    disable_warp_suppression();
    unsafe {
        let _ = CGWarpMouseCursorPosition(CGPointFfi { x, y });
    }
}

pub fn current_cursor_pos() -> (f64, f64) {
    unsafe {
        let ev = CGEventCreate(std::ptr::null());
        if ev.is_null() {
            return (0.0, 0.0);
        }
        let pt = CGEventGetLocation(ev);
        CFRelease(ev);
        (pt.x, pt.y)
    }
}
