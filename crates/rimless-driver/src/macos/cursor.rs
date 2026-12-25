use std::ffi::{c_char, c_int, c_void};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Once;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct CGPointFfi {
    pub x: f64,
    pub y: f64,
}

type CFTypeRef = *const c_void;
type CFStringRef = *const c_void;

/// Ensures `CGDisplayHideCursor` and `CGDisplayShowCursor` remain strictly 1:1 balanced.
///
/// IMPORTANT: On macOS, `CGDisplayHideCursor(display)` ignores the display ID and increments
/// ONE single process-wide hide counter across all displays. Calling it once per monitor in a
/// multi-monitor setup corrupts the hide counter and leaves the cursor permanently invisible.
static CURSOR_HIDDEN: AtomicBool = AtomicBool::new(false);
static WINDOW_SERVER_INIT: Once = Once::new();
/// Reused IOKit user-activity assertion ID for waking sleeping displays on remote `Enter`.
static WAKE_ASSERTION_ID: AtomicU32 = AtomicU32::new(0);

#[link(name = "AppKit", kind = "framework")]
extern "C" {
    fn NSApplicationLoad() -> bool;
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGMainDisplayID() -> u32;
    fn CGWarpMouseCursorPosition(p: CGPointFfi) -> i32;
    fn CGEventCreate(source: *const c_void) -> *const c_void;
    fn CGEventGetLocation(event: *const c_void) -> CGPointFfi;
    fn CGDisplayHideCursor(display: u32) -> i32;
    fn CGDisplayShowCursor(display: u32) -> i32;
    /// macOS SDK declares `boolean_t` (`typedef int`), NOT 1-byte `bool`.
    fn CGAssociateMouseAndMouseCursorPosition(connected: c_int) -> i32;
    fn CGSetLocalEventsSuppressionInterval(seconds: f64) -> i32;
    fn _CGSDefaultConnection() -> i32;
    fn CGSSetConnectionProperty(cid: i32, target: i32, key: CFStringRef, value: CFTypeRef) -> i32;
}

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    fn IOPMAssertionDeclareUserActivity(
        assertion_name: CFStringRef,
        user_type: u32,
        assertion_id: *mut u32,
    ) -> i32;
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

/// Ensures CLI processes initialize an AppKit/WindowServer connection once so background
/// cursor properties (`SetsCursorInBackground`), cursor hiding, and warp suppression work.
fn ensure_window_server_setup() {
    WINDOW_SERVER_INIT.call_once(|| {
        unsafe {
            let _ = NSApplicationLoad();
        }
        enable_background_cursor_control();
        disable_warp_suppression();
    });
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

/// Declares local user activity via IOKit to wake a sleeping macOS display (息屏唤醒) when
/// remote KVM control enters this host.
pub fn wake_display() {
    unsafe {
        let reason = CFStringCreateWithCString(
            std::ptr::null(),
            c"Rimless remote KVM input".as_ptr(),
            0x0800_0100, // kCFStringEncodingUTF8
        );
        if !reason.is_null() {
            let mut id = WAKE_ASSERTION_ID.load(Ordering::Relaxed);
            // kIOPMUserActiveLocal = 0
            if IOPMAssertionDeclareUserActivity(reason, 0, &mut id) == 0 {
                WAKE_ASSERTION_ID.store(id, Ordering::Relaxed);
            }
            CFRelease(reason);
        }
    }
}

/// Hides the local cursor (strictly once) and disassociates mouse motion from the local
/// cursor position while routing input remotely.
pub fn hide_cursor() {
    ensure_window_server_setup();
    enable_background_cursor_control();
    unsafe {
        let _ = CGAssociateMouseAndMouseCursorPosition(0);
        if !CURSOR_HIDDEN.swap(true, Ordering::AcqRel) {
            let _ = CGDisplayHideCursor(CGMainDisplayID());
        }
    }
}

/// Lightweight off-callback maintenance called periodically while swallowing to counter
/// foreground apps or third-party mouse drivers (e.g. Logi Options+) that re-associate the
/// hardware cursor. Never called inside the HID `CGEventTap` callback.
pub fn maintain_hidden_cursor() {
    if !CURSOR_HIDDEN.load(Ordering::Acquire) {
        return;
    }
    unsafe {
        let _ = CGAssociateMouseAndMouseCursorPosition(0);
    }
}

/// Hides a stationary cursor on an inactive host WITHOUT disassociating the mouse so the
/// unified desk displays only a single active cursor while physical local input stays free.
pub fn hide_inactive_cursor() {
    ensure_window_server_setup();
    enable_background_cursor_control();
    unsafe {
        if !CURSOR_HIDDEN.swap(true, Ordering::AcqRel) {
            let _ = CGDisplayHideCursor(CGMainDisplayID());
        }
    }
}

/// Re-associates mouse motion with the local cursor and balances any prior [`hide_cursor`].
pub fn show_cursor() {
    ensure_window_server_setup();
    enable_background_cursor_control();
    unsafe {
        let _ = CGAssociateMouseAndMouseCursorPosition(1);
        if CURSOR_HIDDEN.swap(false, Ordering::AcqRel) {
            let _ = CGDisplayShowCursor(CGMainDisplayID());
        }
    }
}

/// Explicitly wakes and ensures the hardware cursor is visible when receiving remote control
/// (handles macOS's `setHiddenUntilMouseMoves` auto-hide after local typing).
pub fn ensure_cursor_visible() {
    ensure_window_server_setup();
    enable_background_cursor_control();
    disable_warp_suppression();
    unsafe {
        let _ = CGAssociateMouseAndMouseCursorPosition(1);
        CURSOR_HIDDEN.store(false, Ordering::Release);
        let _ = CGDisplayShowCursor(CGMainDisplayID());
    }
}

/// Fast single-call warp safe for hot paths (injector / event tap) without repeating global
/// WindowServer suppression-interval IPC on every frame.
pub fn warp_cursor_fast(x: f64, y: f64) {
    unsafe {
        let _ = CGWarpMouseCursorPosition(CGPointFfi { x, y });
    }
}

pub fn warp_cursor(x: f64, y: f64) {
    ensure_window_server_setup();
    warp_cursor_fast(x, y);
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
