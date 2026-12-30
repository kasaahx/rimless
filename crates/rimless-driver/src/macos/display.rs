use std::ffi::{c_char, c_void, CStr};
use std::sync::OnceLock;

use core_graphics::display::{CGDirectDisplayID, CGDisplay};
use rimless_proto::{DisplayDescriptor, LogicalRect, PhysicalSizeMm};

use crate::{DriverError, Result};

#[link(name = "AppKit", kind = "framework")]
#[link(name = "objc")]
extern "C" {
    fn objc_getClass(name: *const c_char) -> *const c_void;
    fn sel_registerName(name: *const c_char) -> *const c_void;
    fn objc_msgSend();
}

unsafe fn msg_send_ptr(obj: *const c_void, sel_name: &CStr) -> *const c_void {
    if obj.is_null() {
        return std::ptr::null();
    }
    let sel = sel_registerName(sel_name.as_ptr());
    let f: unsafe extern "C" fn(*const c_void, *const c_void) -> *const c_void =
        std::mem::transmute(objc_msgSend as *const ());
    f(obj, sel)
}

unsafe fn msg_send_i32(obj: *const c_void, sel_name: &CStr) -> i32 {
    if obj.is_null() {
        return 0;
    }
    let sel = sel_registerName(sel_name.as_ptr());
    let f: unsafe extern "C" fn(*const c_void, *const c_void) -> i32 =
        std::mem::transmute(objc_msgSend as *const ());
    f(obj, sel)
}

fn frontmost_app_pid_and_bundle() -> Option<(i32, Option<String>)> {
    unsafe {
        let pool_cls = objc_getClass(c"NSAutoreleasePool".as_ptr());
        let pool = msg_send_ptr(msg_send_ptr(pool_cls, c"alloc"), c"init");

        let cls = objc_getClass(c"NSWorkspace".as_ptr());
        let workspace = msg_send_ptr(cls, c"sharedWorkspace");
        let app = msg_send_ptr(workspace, c"frontmostApplication");
        let result = if app.is_null() {
            None
        } else {
            let pid = msg_send_i32(app, c"processIdentifier");
            let mut ns_str = msg_send_ptr(app, c"bundleIdentifier");
            if ns_str.is_null() {
                ns_str = msg_send_ptr(app, c"localizedName");
            }
            let utf8 = msg_send_ptr(ns_str, c"UTF8String") as *const c_char;
            let bundle = if utf8.is_null() {
                None
            } else {
                let s = CStr::from_ptr(utf8).to_string_lossy().into_owned();
                if s.is_empty() {
                    None
                } else {
                    Some(s)
                }
            };
            Some((pid, bundle))
        };

        if !pool.is_null() {
            let _ = msg_send_ptr(pool, c"drain");
        }
        result
    }
}

/// Returns the frontmost macOS application's bundle identifier (falling back to localized name).
pub fn foreground_app() -> Option<String> {
    frontmost_app_pid_and_bundle().and_then(|(_, bundle)| bundle)
}

extern "C" {
    fn rimless_start_foreground_observer(cb: extern "C" fn(*mut c_void), ctx: *mut c_void);
    fn rimless_stop_foreground_observer();
}

extern "C" fn foreground_observer_trampoline(ctx: *mut c_void) {
    if ctx.is_null() {
        return;
    }
    let cb = unsafe { &*(ctx as *const Box<dyn Fn() + Send + Sync>) };
    cb();
}

/// Active macOS `NSWorkspace` foreground-app & active-Space notification observer.
pub struct MacForegroundWatchHandle {
    ctx_ptr: *mut Box<dyn Fn() + Send + Sync>,
}

unsafe impl Send for MacForegroundWatchHandle {}
unsafe impl Sync for MacForegroundWatchHandle {}

impl Drop for MacForegroundWatchHandle {
    fn drop(&mut self) {
        unsafe {
            rimless_stop_foreground_observer();
            if !self.ctx_ptr.is_null() {
                drop(Box::from_raw(self.ctx_ptr));
                self.ctx_ptr = std::ptr::null_mut();
            }
        }
    }
}

/// Starts a native `NSWorkspace` observer firing `on_change` immediately whenever the
/// foreground app or active Space changes (zero polling overhead when idle).
pub fn start_foreground_watcher<F: Fn() + Send + Sync + 'static>(
    on_change: F,
) -> MacForegroundWatchHandle {
    let boxed: Box<Box<dyn Fn() + Send + Sync>> = Box::new(Box::new(on_change));
    let ctx_ptr = Box::into_raw(boxed);
    unsafe {
        rimless_start_foreground_observer(foreground_observer_trampoline, ctx_ptr.cast());
    }
    MacForegroundWatchHandle { ctx_ptr }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
struct CGPointFfi {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
struct CGSizeFfi {
    width: f64,
    height: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
struct CGRectFfi {
    origin: CGPointFfi,
    size: CGSizeFfi,
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGDisplayScreenSize(display: CGDirectDisplayID) -> CGSizeFfi;
    fn CGDisplayVendorNumber(display: CGDirectDisplayID) -> u32;
    fn CGDisplayModelNumber(display: CGDirectDisplayID) -> u32;
    fn CGDisplaySerialNumber(display: CGDirectDisplayID) -> u32;
    fn CGDisplayUnitNumber(display: CGDirectDisplayID) -> u32;
    fn CGGetOnlineDisplayList(
        max_displays: u32,
        online_displays: *mut CGDirectDisplayID,
        display_count: *mut u32,
    ) -> i32;
    fn CGWindowListCopyWindowInfo(
        option: u32,
        relative_to_window: u32,
    ) -> core_foundation_sys::array::CFArrayRef;
    fn CGRectMakeWithDictionaryRepresentation(
        dict: core_foundation_sys::dictionary::CFDictionaryRef,
        rect: *mut CGRectFfi,
    ) -> bool;
}

const K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY: u32 = 1 << 0;
const K_CG_WINDOW_LIST_EXCLUDE_DESKTOP_ELEMENTS: u32 = 1 << 4;

fn cf_dict_get_i64(
    dict: core_foundation_sys::dictionary::CFDictionaryRef,
    key: &str,
) -> Option<i64> {
    use core_foundation::base::TCFType;
    use core_foundation::string::CFString;
    use core_foundation_sys::dictionary::CFDictionaryGetValue;
    use core_foundation_sys::number::{kCFNumberSInt64Type, CFNumberGetValue, CFNumberRef};

    let cf_key = CFString::new(key);
    let val = unsafe { CFDictionaryGetValue(dict, cf_key.as_concrete_TypeRef() as *const c_void) };
    if val.is_null() {
        return None;
    }
    let mut out: i64 = 0;
    let ok = unsafe {
        CFNumberGetValue(
            val as CFNumberRef,
            kCFNumberSInt64Type,
            (&mut out as *mut i64) as *mut c_void,
        )
    };
    ok.then_some(out)
}

/// Returns `true` when `pid` currently owns an on-screen window (`alpha > 0.1`) at least
/// `min_height` logical points tall (used to detect open Notification Center panels).
pub fn has_tall_onscreen_window(pid: i32, min_height: f64) -> bool {
    use core_foundation::base::TCFType;
    use core_foundation::string::CFString;
    use core_foundation_sys::array::{CFArrayGetCount, CFArrayGetValueAtIndex};
    use core_foundation_sys::base::CFRelease;
    use core_foundation_sys::dictionary::{CFDictionaryGetValue, CFDictionaryRef};
    use core_foundation_sys::number::{kCFNumberFloat64Type, CFNumberGetValue, CFNumberRef};

    if pid <= 0 {
        return false;
    }
    let list = unsafe {
        CGWindowListCopyWindowInfo(
            K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY | K_CG_WINDOW_LIST_EXCLUDE_DESKTOP_ELEMENTS,
            0,
        )
    };
    if list.is_null() {
        return false;
    }
    let k_bounds = CFString::new("kCGWindowBounds");
    let k_alpha = CFString::new("kCGWindowAlpha");
    let count = unsafe { CFArrayGetCount(list) };
    let mut found = false;

    for idx in 0..count {
        let dict = unsafe { CFArrayGetValueAtIndex(list, idx) as CFDictionaryRef };
        if dict.is_null() {
            continue;
        }
        if cf_dict_get_i64(dict, "kCGWindowOwnerPID") != Some(pid as i64) {
            continue;
        }
        // Desktop widgets also belong to `NotificationCenter` at negative desktop layers
        // (e.g. `kCGDesktopWindowLevel`); ignore anything below normal window layer `0`.
        if cf_dict_get_i64(dict, "kCGWindowLayer").unwrap_or(-1) < 0 {
            continue;
        }
        let alpha_val =
            unsafe { CFDictionaryGetValue(dict, k_alpha.as_concrete_TypeRef() as *const c_void) };
        let mut alpha = 1.0_f64;
        if !alpha_val.is_null() {
            let _ = unsafe {
                CFNumberGetValue(
                    alpha_val as CFNumberRef,
                    kCFNumberFloat64Type,
                    (&mut alpha as *mut f64) as *mut c_void,
                )
            };
        }
        if alpha <= 0.1 {
            continue;
        }
        let bounds_val =
            unsafe { CFDictionaryGetValue(dict, k_bounds.as_concrete_TypeRef() as *const c_void) };
        if bounds_val.is_null() {
            continue;
        }
        let mut rect = CGRectFfi::default();
        if unsafe {
            CGRectMakeWithDictionaryRepresentation(bounds_val as CFDictionaryRef, &mut rect)
        } && rect.size.height >= min_height
        {
            found = true;
            break;
        }
    }

    unsafe {
        CFRelease(list as *const c_void);
    }
    found
}

/// Returns `true` when the active macOS foreground application has an on-screen window
/// covering an entire display (macOS native Spaces fullscreen or borderless fullscreen game).
pub fn is_foreground_fullscreen() -> bool {
    use core_foundation::base::TCFType;
    use core_foundation::string::CFString;
    use core_foundation_sys::array::{CFArrayGetCount, CFArrayGetValueAtIndex};
    use core_foundation_sys::base::CFRelease;
    use core_foundation_sys::dictionary::{CFDictionaryGetValue, CFDictionaryRef};

    let Some((pid, bundle)) = frontmost_app_pid_and_bundle() else {
        return false;
    };
    if pid <= 0 {
        return false;
    }
    if let Some(ref id) = bundle {
        if matches!(
            id.as_str(),
            "com.apple.finder"
                | "com.apple.dock"
                | "com.apple.loginwindow"
                | "com.apple.WindowManager"
                | "com.apple.notificationcenterui"
                | "com.apple.controlcenter"
        ) {
            return false;
        }
    }

    let Ok(display_ids) = CGDisplay::active_displays() else {
        return false;
    };
    let display_bounds: Vec<(f64, f64, f64, f64)> = display_ids
        .into_iter()
        .map(|id| {
            let b = CGDisplay::new(id).bounds();
            (b.origin.x, b.origin.y, b.size.width, b.size.height)
        })
        .filter(|(_, _, w, h)| *w > 100.0 && *h > 100.0)
        .collect();
    if display_bounds.is_empty() {
        return false;
    }

    let list = unsafe {
        CGWindowListCopyWindowInfo(
            K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY | K_CG_WINDOW_LIST_EXCLUDE_DESKTOP_ELEMENTS,
            0,
        )
    };
    if list.is_null() {
        return false;
    }

    let bounds_key = CFString::new("kCGWindowBounds");
    let count = unsafe { CFArrayGetCount(list) };
    let mut found = false;

    for i in 0..count {
        let dict = unsafe { CFArrayGetValueAtIndex(list, i) } as CFDictionaryRef;
        if dict.is_null() {
            continue;
        }
        let Some(owner_pid) = cf_dict_get_i64(dict, "kCGWindowOwnerPID") else {
            continue;
        };
        if owner_pid != pid as i64 {
            continue;
        }
        let layer = cf_dict_get_i64(dict, "kCGWindowLayer").unwrap_or(-1);
        if layer < 0 {
            continue;
        }

        let bounds_val = unsafe {
            CFDictionaryGetValue(dict, bounds_key.as_concrete_TypeRef() as *const c_void)
        } as CFDictionaryRef;
        if bounds_val.is_null() {
            continue;
        }
        let mut rect = CGRectFfi::default();
        if !unsafe { CGRectMakeWithDictionaryRepresentation(bounds_val, &mut rect) } {
            continue;
        }

        if display_bounds.iter().any(|&(dx, dy, dw, dh)| {
            (rect.origin.x - dx).abs() <= 2.0
                && (rect.origin.y - dy).abs() <= 2.0
                && rect.size.width >= dw - 2.0
                && rect.size.height >= dh - 2.0
        }) {
            found = true;
            break;
        }
    }

    unsafe {
        CFRelease(list as *const c_void);
    }
    found
}

fn online_displays() -> Result<Vec<CGDirectDisplayID>> {
    let mut ids = vec![0u32; 32];
    let mut count: u32 = 0;
    let err = unsafe { CGGetOnlineDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut count) };
    if err != 0 {
        return Err(DriverError::Platform(format!(
            "CGGetOnlineDisplayList failed: {err}"
        )));
    }
    ids.truncate(count as usize);
    Ok(ids)
}

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXIsProcessTrustedWithOptions(
        options: core_foundation_sys::dictionary::CFDictionaryRef,
    ) -> bool;
    static kAXTrustedCheckOptionPrompt: core_foundation_sys::string::CFStringRef;
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGPreflightListenEventAccess() -> bool;
    fn CGRequestListenEventAccess() -> bool;
}

#[link(name = "Carbon", kind = "framework")]
extern "C" {
    fn IsSecureEventInputEnabled() -> bool;
}

/// Returns `true` when macOS Secure Event Input is currently active (e.g. a password field,
/// Terminal's Secure Keyboard Entry, 1Password, or the macOS login/lock screen), during which
/// the macOS kernel prevents global `CGEventTap` hooks from receiving keydown/keyup events.
pub fn is_secure_input_enabled() -> bool {
    unsafe { IsSecureEventInputEnabled() }
}

/// Returns `true` when the current process (or its host terminal) holds macOS Accessibility
/// permission required for `CGEventTap` input capture and injection.
pub fn is_accessibility_trusted() -> bool {
    unsafe { AXIsProcessTrusted() }
}

/// Returns `true` when the current process (or its host terminal) holds macOS Input Monitoring
/// (`kTCCServiceListenEvent`) permission required for global `CGEventTap` capture.
pub fn is_input_monitoring_trusted() -> bool {
    unsafe { CGPreflightListenEventAccess() }
}

/// Prompts macOS Input Monitoring permission when not yet granted.
pub fn prompt_input_monitoring_permission() -> bool {
    unsafe { CGRequestListenEventAccess() }
}

/// Checks macOS Accessibility trust and, when untrusted, triggers the native macOS
/// Accessibility permission prompt pointing directly to System Settings.
pub fn prompt_accessibility_permission() -> bool {
    use core_foundation_sys::base::CFRelease;
    use core_foundation_sys::base::TCFTypeRef;
    use core_foundation_sys::dictionary::{
        kCFTypeDictionaryKeyCallBacks, kCFTypeDictionaryValueCallBacks, CFDictionaryCreate,
    };
    use core_foundation_sys::number::kCFBooleanTrue;

    unsafe {
        let keys = [kAXTrustedCheckOptionPrompt.as_void_ptr()];
        let values = [kCFBooleanTrue.as_void_ptr()];
        let dict = CFDictionaryCreate(
            std::ptr::null(),
            keys.as_ptr(),
            values.as_ptr(),
            1,
            &kCFTypeDictionaryKeyCallBacks,
            &kCFTypeDictionaryValueCallBacks,
        );
        if dict.is_null() {
            return AXIsProcessTrusted();
        }
        let trusted = AXIsProcessTrustedWithOptions(dict);
        CFRelease(dict.as_void_ptr());
        trusted
    }
}

#[derive(Clone, Copy)]
struct DisplayCandidate {
    id: CGDirectDisplayID,
    primary: bool,
    rect: LogicalRect,
    mirrored: bool,
    mirrors: CGDirectDisplayID,
}

fn desktop_tiles(mut displays: Vec<DisplayCandidate>) -> Vec<DisplayCandidate> {
    // During sleep the online list can contain both mirrors with no reported source.
    // Prefer the main display in that case. Equal geometry alone is not a mirror signal.
    displays.sort_by_key(|d| !d.primary);
    let mut tiles: Vec<DisplayCandidate> = Vec::new();
    for d in &displays {
        if d.mirrors != 0 && displays.iter().any(|source| source.id == d.mirrors) {
            continue;
        }
        if d.mirrored && tiles.iter().any(|t| t.mirrored && t.rect == d.rect) {
            continue;
        }
        tiles.push(*d);
    }
    tiles
}

/// Enumerates all active macOS displays including EDID physical dimensions (mm)
/// and exact Retina DPI scaling factors.
pub fn enumerate_displays() -> Result<Vec<DisplayDescriptor>> {
    let mut ids = CGDisplay::active_displays()
        .map_err(|code| DriverError::Platform(format!("CGGetActiveDisplayList failed: {code}")))?;
    if ids.is_empty() {
        ids = online_displays()?;
    }

    let candidates = ids
        .into_iter()
        .map(|id| {
            let disp = CGDisplay::new(id);
            let bounds = disp.bounds();
            DisplayCandidate {
                id,
                primary: disp.is_main(),
                rect: LogicalRect {
                    x: bounds.origin.x.round() as i32,
                    y: bounds.origin.y.round() as i32,
                    width: bounds.size.width.round().max(1.0) as u32,
                    height: bounds.size.height.round().max(1.0) as u32,
                },
                mirrored: disp.is_in_mirror_set(),
                mirrors: disp.mirrors_display(),
            }
        })
        .collect();
    let tiles = desktop_tiles(candidates);
    let mut out = Vec::with_capacity(tiles.len());
    for (idx, tile) in tiles.into_iter().enumerate() {
        let id = tile.id;
        let disp = CGDisplay::new(id);
        let dpi_scale = disp
            .display_mode()
            .map(|mode| {
                let pw = mode.pixel_width() as f32;
                let lw = mode.width().max(1) as f32;
                (pw / lw).max(1.0)
            })
            .unwrap_or(1.0);

        let raw_mm = unsafe { CGDisplayScreenSize(id) };
        let (width_mm, height_mm) = if raw_mm.width > 10.0 && raw_mm.height > 10.0 {
            (raw_mm.width as f32, raw_mm.height as f32)
        } else {
            // Fallback estimate at 96 logical PPI if EDID is missing (e.g. virtual display).
            (
                tile.rect.width as f32 * 25.4 / 96.0,
                tile.rect.height as f32 * 25.4 / 96.0,
            )
        };

        let primary = tile.primary;
        out.push(DisplayDescriptor {
            display_id: macos_stable_display_id(id),
            name: if primary {
                format!("Display {} (Main)", idx + 1)
            } else {
                format!("Display {}", idx + 1)
            },
            primary,
            logical_rect: tile.rect,
            dpi_scale,
            physical_mm: PhysicalSizeMm {
                width_mm,
                height_mm,
            },
        });
    }

    Ok(out)
}

/// Hardware identity that survives `CGDirectDisplayID` changes across reboot or cable swaps.
pub fn macos_stable_display_id(id: CGDirectDisplayID) -> String {
    let vendor = unsafe { CGDisplayVendorNumber(id) };
    let model = unsafe { CGDisplayModelNumber(id) };
    let serial = unsafe { CGDisplaySerialNumber(id) };
    let unit = unsafe { CGDisplayUnitNumber(id) };
    if vendor != 0 || model != 0 || serial != 0 {
        format!("mac-{vendor:04x}-{model:04x}-{serial:08x}-{unit}")
    } else {
        format!("cg-{id}")
    }
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGSessionCopyCurrentDictionary() -> core_foundation_sys::dictionary::CFDictionaryRef;
}

/// Returns `true` when the macOS user session screen is currently locked (`CGSSessionScreenIsLocked`).
pub fn is_screen_locked() -> bool {
    use core_foundation::base::TCFType;
    use core_foundation::string::CFString;
    use core_foundation_sys::base::CFRelease;
    use core_foundation_sys::dictionary::CFDictionaryGetValue;
    use core_foundation_sys::number::kCFBooleanTrue;

    unsafe {
        let dict = CGSessionCopyCurrentDictionary();
        if dict.is_null() {
            return false;
        }
        let key = CFString::new("CGSSessionScreenIsLocked");
        let val = CFDictionaryGetValue(dict, key.as_concrete_TypeRef() as *const c_void);
        let locked = val == (kCFBooleanTrue as *const c_void);
        CFRelease(dict as *const c_void);
        locked
    }
}

/// Locks the macOS screen immediately using `login.framework`'s `SACLockScreenImmediate`,
/// falling back to `pmset displaysleepnow` (reaped on a helper thread so no zombie remains).
pub fn lock_screen() -> Result<()> {
    static LOCK_FN: OnceLock<Option<extern "C" fn()>> = OnceLock::new();
    let lock_fn = *LOCK_FN.get_or_init(|| {
        extern "C" {
            fn dlopen(filename: *const std::ffi::c_char, flag: std::ffi::c_int) -> *mut c_void;
            fn dlsym(handle: *mut c_void, symbol: *const std::ffi::c_char) -> *mut c_void;
        }
        const RTLD_LAZY: std::ffi::c_int = 0x1;
        unsafe {
            let handle = dlopen(
                c"/System/Library/PrivateFrameworks/login.framework/Versions/Current/login"
                    .as_ptr(),
                RTLD_LAZY,
            );
            if handle.is_null() {
                return None;
            }
            let sym = dlsym(handle, c"SACLockScreenImmediate".as_ptr());
            if sym.is_null() {
                return None;
            }
            Some(std::mem::transmute::<*mut c_void, extern "C" fn()>(sym))
        }
    });
    if let Some(f) = lock_fn {
        f();
        return Ok(());
    }
    std::thread::Builder::new()
        .name("rimless-macos-lock".into())
        .spawn(|| {
            let _ = std::process::Command::new("pmset")
                .arg("displaysleepnow")
                .status();
        })
        .map_err(|e| DriverError::Platform(format!("pmset displaysleepnow failed: {e}")))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(id: u32) -> DisplayCandidate {
        DisplayCandidate {
            id,
            primary: id == 1,
            rect: LogicalRect {
                x: 0,
                y: 0,
                width: 1728,
                height: 1117,
            },
            mirrored: true,
            mirrors: 0,
        }
    }

    #[test]
    fn sleeping_mirrors_keep_main_and_separate_desktops() {
        let mut extended = display(4);
        extended.rect.x = 1728;
        let independent = DisplayCandidate {
            mirrored: false,
            ..display(5)
        };
        let tiles = desktop_tiles(vec![display(3), display(1), extended, independent]);
        assert_eq!(tiles.iter().map(|t| t.id).collect::<Vec<_>>(), [1, 4, 5]);
    }

    #[test]
    fn explicit_mirror_source_wins_even_with_different_bounds() {
        let mut secondary = display(3);
        secondary.mirrors = 2;
        secondary.rect.width = 1920;
        let tiles = desktop_tiles(vec![secondary, display(2)]);
        assert_eq!(tiles.len(), 1);
        assert_eq!(tiles[0].id, 2);
        assert_eq!(desktop_tiles(vec![secondary]).len(), 1);
    }

    #[test]
    fn foreground_app_query_executes_without_crashing() {
        // May return Some(bundle_id) on desktop sessions or None in headless CI.
        let _ = foreground_app();
        let _ = is_foreground_fullscreen();
        let _ = is_secure_input_enabled();
        let _ = is_accessibility_trusted();
        let _ = is_screen_locked();
    }
}
