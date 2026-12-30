use std::ffi::{c_char, c_int, c_void};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Once;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct CGPointFfi {
    pub x: f64,
    pub y: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct ProcessSerialNumber {
    high_long_of_psn: u32,
    low_long_of_psn: u32,
}

type CFTypeRef = *const c_void;
type CFStringRef = *const c_void;

/// Tracks exact `CGDisplayHideCursor` nesting depth so `show_cursor()` always unwinds cleanly
/// to 0 without leaving the cursor permanently invisible.
static CURSOR_HIDE_DEPTH: AtomicU32 = AtomicU32::new(0);
static WINDOW_SERVER_INIT: Once = Once::new();
/// Reused IOKit user-activity assertion ID for waking sleeping displays on remote `Enter`.
static WAKE_ASSERTION_ID: AtomicU32 = AtomicU32::new(0);

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn TransformProcessType(psn: *const ProcessSerialNumber, transform_state: u32) -> i32;
}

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
    fn CGCursorIsVisible() -> c_int;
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

/// Promotes the CLI daemon to a macOS UIElement (no Dock icon, no menu bar) and initializes
/// its AppKit/WindowServer connection once so background cursor hiding & disassociation work.
fn ensure_window_server_setup() {
    WINDOW_SERVER_INIT.call_once(|| {
        unsafe {
            let psn = ProcessSerialNumber {
                high_long_of_psn: 0,
                low_long_of_psn: 2, // kCurrentProcess
            };
            // kProcessTransformToUIElementApplication = 2 (no Dock icon / no menu bar).
            let _ = TransformProcessType(&psn, 2);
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

#[no_mangle]
pub extern "C" fn rimless_mark_cursor_shield_warp() {
    crate::safety::mark_global_warp();
}

extern "C" {
    fn rimless_cursor_shield_run_loop();
    fn rimless_cursor_shield_stop_loop();
    fn rimless_cursor_shield_is_running() -> bool;
    fn rimless_cursor_shield_engage(anchor_x: f64, anchor_y: f64);
    fn rimless_cursor_shield_maintain(has_anchor: bool, anchor_x: f64, anchor_y: f64);
    fn rimless_cursor_shield_disengage();
}

/// Runs the macOS AppKit `NSApplication` accessory event loop on Thread 0 (main thread)
/// so the invisible cursor shield can legitimately own focus & cursor hiding while `Sending`.
pub fn run_macos_app_loop() {
    unsafe {
        rimless_cursor_shield_run_loop();
    }
}

/// Gracefully stops the macOS AppKit event loop on Thread 0 when the daemon exits.
pub fn stop_macos_app_loop() {
    unsafe {
        rimless_cursor_shield_stop_loop();
    }
}

/// Hides the local cursor (strictly balanced) and disassociates mouse motion from the local
/// cursor position while routing input remotely.
pub fn hide_cursor_at(anchor: Option<(i32, i32)>) {
    if unsafe { rimless_cursor_shield_is_running() } {
        let (ax, ay) = anchor.unwrap_or((0, 0));
        unsafe {
            rimless_cursor_shield_engage(ax as f64, ay as f64);
        }
        return;
    }
    ensure_window_server_setup();
    enable_background_cursor_control();
    unsafe {
        let _ = CGAssociateMouseAndMouseCursorPosition(0);
        if CURSOR_HIDE_DEPTH
            .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            let _ = CGDisplayHideCursor(CGMainDisplayID());
        }
    }
}

pub fn hide_cursor() {
    hide_cursor_at(None);
}

/// Lightweight off-callback maintenance called periodically while swallowing to counter
/// foreground apps or third-party mouse drivers (e.g. Logi Options+) that re-associate or
/// un-hide the hardware cursor. Never called inside the HID `CGEventTap` callback.
pub fn maintain_hidden_cursor(anchor: Option<(i32, i32)>, safety: Option<&crate::CaptureSafety>) {
    if unsafe { rimless_cursor_shield_is_running() } {
        let (has_anchor, ax, ay) = match anchor {
            Some((x, y)) => (true, x as f64, y as f64),
            None => (false, 0.0, 0.0),
        };
        unsafe {
            // `cursor_shield.m` calls `rimless_mark_cursor_shield_warp()` on Thread 0 only
            // right before an actual `CGWarpMouseCursorPosition` (when `CGCursorIsVisible()`).
            rimless_cursor_shield_maintain(has_anchor, ax, ay);
        }
        return;
    }
    let depth = CURSOR_HIDE_DEPTH.load(Ordering::Acquire);
    if depth == 0 {
        return;
    }
    enable_background_cursor_control();
    unsafe {
        let _ = CGAssociateMouseAndMouseCursorPosition(0);
        if CGCursorIsVisible() != 0 {
            if depth < 3 {
                CURSOR_HIDE_DEPTH.fetch_add(1, Ordering::AcqRel);
                let _ = CGDisplayHideCursor(CGMainDisplayID());
            }
            if let Some((ax, ay)) = anchor {
                if let Some(s) = safety {
                    s.mark_warp();
                }
                warp_cursor_fast(ax as f64, ay as f64);
            }
        }
    }
}

/// Hides a stationary cursor on an inactive host WITHOUT disassociating the mouse so the
/// unified desk displays only a single active cursor while physical local input stays free.
pub fn hide_inactive_cursor() {
    ensure_window_server_setup();
    enable_background_cursor_control();
    unsafe {
        if CURSOR_HIDE_DEPTH
            .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            let _ = CGDisplayHideCursor(CGMainDisplayID());
        }
    }
}

/// Re-associates mouse motion with the local cursor and balances any prior [`hide_cursor`].
pub fn show_cursor() {
    if unsafe { rimless_cursor_shield_is_running() } {
        unsafe {
            rimless_cursor_shield_disengage();
        }
    }
    ensure_window_server_setup();
    enable_background_cursor_control();
    unsafe {
        let _ = CGAssociateMouseAndMouseCursorPosition(1);
        let depth = CURSOR_HIDE_DEPTH.swap(0, Ordering::AcqRel);
        for _ in 0..depth {
            let _ = CGDisplayShowCursor(CGMainDisplayID());
        }
    }
}

/// Explicitly wakes and ensures the hardware cursor is visible when receiving remote control
/// (handles macOS's `setHiddenUntilMouseMoves` auto-hide after local typing).
pub fn ensure_cursor_visible() {
    if unsafe { rimless_cursor_shield_is_running() } {
        unsafe {
            rimless_cursor_shield_disengage();
        }
    }
    ensure_window_server_setup();
    enable_background_cursor_control();
    disable_warp_suppression();
    unsafe {
        let _ = CGAssociateMouseAndMouseCursorPosition(1);
        let depth = CURSOR_HIDE_DEPTH.swap(0, Ordering::AcqRel).max(1);
        for _ in 0..depth {
            let _ = CGDisplayShowCursor(CGMainDisplayID());
        }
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
