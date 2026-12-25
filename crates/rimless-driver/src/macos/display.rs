use std::ffi::{c_char, c_void, CStr};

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

/// Returns the frontmost macOS application's bundle identifier (falling back to localized name).
pub fn foreground_app() -> Option<String> {
    unsafe {
        let pool_cls = objc_getClass(c"NSAutoreleasePool".as_ptr());
        let pool = msg_send_ptr(msg_send_ptr(pool_cls, c"alloc"), c"init");

        let cls = objc_getClass(c"NSWorkspace".as_ptr());
        let workspace = msg_send_ptr(cls, c"sharedWorkspace");
        let app = msg_send_ptr(workspace, c"frontmostApplication");
        let result = if app.is_null() {
            None
        } else {
            let mut ns_str = msg_send_ptr(app, c"bundleIdentifier");
            if ns_str.is_null() {
                ns_str = msg_send_ptr(app, c"localizedName");
            }
            let utf8 = msg_send_ptr(ns_str, c"UTF8String") as *const c_char;
            if utf8.is_null() {
                None
            } else {
                let s = CStr::from_ptr(utf8).to_string_lossy().into_owned();
                if s.is_empty() {
                    None
                } else {
                    Some(s)
                }
            }
        };

        if !pool.is_null() {
            let _ = msg_send_ptr(pool, c"drain");
        }
        result
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct CGSizeFfi {
    width: f64,
    height: f64,
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGDisplayScreenSize(display: CGDirectDisplayID) -> CGSizeFfi;
    fn CGGetOnlineDisplayList(
        max_displays: u32,
        online_displays: *mut CGDirectDisplayID,
        display_count: *mut u32,
    ) -> i32;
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

/// Enumerates all active macOS displays including EDID physical dimensions (mm)
/// and exact Retina DPI scaling factors.
pub fn enumerate_displays() -> Result<Vec<DisplayDescriptor>> {
    let mut ids = CGDisplay::active_displays()
        .map_err(|code| DriverError::Platform(format!("CGGetActiveDisplayList failed: {code}")))?;
    if ids.is_empty() {
        ids = online_displays()?;
    }

    let mut out = Vec::with_capacity(ids.len());
    for (idx, id) in ids.into_iter().enumerate() {
        let disp = CGDisplay::new(id);
        let bounds = disp.bounds();
        let logical_w = bounds.size.width.round().max(1.0) as u32;
        let logical_h = bounds.size.height.round().max(1.0) as u32;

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
                logical_w as f32 * 25.4 / 96.0,
                logical_h as f32 * 25.4 / 96.0,
            )
        };

        let primary = disp.is_main();
        out.push(DisplayDescriptor {
            display_id: format!("cg-{id}"),
            name: if primary {
                format!("Display {} (Main)", idx + 1)
            } else {
                format!("Display {}", idx + 1)
            },
            primary,
            logical_rect: LogicalRect {
                x: bounds.origin.x.round() as i32,
                y: bounds.origin.y.round() as i32,
                width: logical_w,
                height: logical_h,
            },
            dpi_scale,
            physical_mm: PhysicalSizeMm {
                width_mm,
                height_mm,
            },
        });
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn foreground_app_query_executes_without_crashing() {
        // May return Some(bundle_id) on desktop sessions or None in headless CI.
        let _ = foreground_app();
        let _ = is_accessibility_trusted();
    }
}
