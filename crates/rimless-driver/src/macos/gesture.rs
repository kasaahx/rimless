use std::ffi::{c_char, c_int, c_void};
use std::sync::OnceLock;
use std::time::Duration;

use core_graphics::event::{CGEventTapLocation, EventField};
use rimless_proto::{GesturePhase, SwipeAxis, SwipeDirection, TrackpadGesture, RIMLESS_MAGIC_TAG};

use crate::{DriverError, Result};

/// Private CoreGraphics `CGEventType` for companion gesture marker (`NSEventTypeGesture`).
pub const CG_EVENT_TYPE_GESTURE: u32 = 29;
/// Private CoreGraphics `CGEventType` for Dock / Spaces / Mission Control swipe events.
pub const CG_EVENT_TYPE_DOCK_CONTROL: u32 = 30;

/// Public CoreGraphics `CGEventField` IDs for scroll phase, count, direction, and momentum phase.
pub const CG_SCROLL_WHEEL_EVENT_SCROLL_PHASE: u32 = 99;
pub const CG_SCROLL_WHEEL_EVENT_SCROLL_COUNT: u32 = 100;
pub const CG_SCROLL_WHEEL_EVENT_MOMENTUM_PHASE: u32 = 123;
/// Private CoreGraphics field backing `NSEvent.isDirectionInvertedFromDevice` (1 = natural trackpad).
pub const CG_SCROLL_WHEEL_EVENT_IS_DIRECTION_INVERTED: u32 = 137;

/// Undocumented macOS `CGEvent` integer field IDs for gesture/Dock swipe events
/// observed on macOS 10.11 through macOS 26 (Tahoe).
const CGS_EVENT_FIELD_41: u32 = 41;
const CGS_EVENT_TYPE_FIELD: u32 = 55;
const GESTURE_FIELD_HID_TYPE: u32 = 110;
const GESTURE_FIELD_ZOOM_DELTA: u32 = 113;
const GESTURE_FIELD_ROTATION_DELTA: u32 = 114;
const GESTURE_FIELD_SCROLL_Y: u32 = 119;
const GESTURE_FIELD_MOTION: u32 = 123;
const GESTURE_FIELD_PROGRESS: u32 = 124;
const GESTURE_FIELD_VELOCITY_X: u32 = 129;
const GESTURE_FIELD_VELOCITY_Y: u32 = 130;
const GESTURE_FIELD_PHASE: u32 = 132;
const GESTURE_FIELD_PHASE_ALIAS: u32 = 134;
const GESTURE_FIELD_FLAG_BITS: u32 = 135;
const GESTURE_FIELD_INVERTED: u32 = 136;
const GESTURE_FIELD_ZOOM_DELTA_X: u32 = 139;
const GESTURE_FIELD_MOTION_ALIAS: u32 = 165;

const CGS_FIELD_41_MAGIC: f64 = 33231.0;

const IOHID_EVENT_TYPE_ROTATION: i64 = 5;
const IOHID_EVENT_TYPE_ZOOM: i64 = 8;
const IOHID_EVENT_TYPE_VELOCITY: u32 = 9;
const IOHID_EVENT_TYPE_DOCK_SWIPE: i64 = 23;
const IOHID_EVENT_TYPE_ZOOM_TOGGLE: i64 = 22;
const IOHID_EVENT_TYPE_NAVIGATION_SWIPE: i64 = 16;
const IOHID_GESTURE_SUBTYPE_BEGIN: i64 = 61;
const IOHID_GESTURE_SUBTYPE_END: i64 = 62;
const IOHID_GESTURE_FLAVOR_DOCK_PRIMARY: isize = 3;
const IOHID_FIELD_DOCK_SWIPE_MOTION: u32 = (23 << 16) | 1;
const IOHID_FIELD_DOCK_SWIPE_PROGRESS: u32 = (23 << 16) | 2;
const IOHID_FIELD_DOCK_SWIPE_FLAVOR: u32 = (23 << 16) | 5;
const IOHID_FIELD_VELOCITY_X: u32 = IOHID_EVENT_TYPE_VELOCITY << 16;
const IOHID_FIELD_VELOCITY_Y: u32 = (IOHID_EVENT_TYPE_VELOCITY << 16) | 1;
const IOHID_FIELD_VELOCITY_Z: u32 = (IOHID_EVENT_TYPE_VELOCITY << 16) | 2;
const IOHID_OPTION_PHASE_SHIFT: u32 = 24;
/// `CGEvent` integer field carrying the 4-bit direction mask for `NSEventTypeSwipe`
/// (`1 = Up`, `2 = Down`, `4 = Right / Back`, `8 = Left / Forward`).
const GESTURE_FIELD_SWIPE_MASK: u32 = 115;
const SWIPE_MASK_BACK: i64 = 4;
const SWIPE_MASK_FORWARD: i64 = 8;

const GESTURE_MOTION_HORIZONTAL: u32 = 1;
const GESTURE_MOTION_VERTICAL: u32 = 2;
const GESTURE_MOTION_PINCH: u32 = 3;

const GESTURE_PHASE_BEGAN: i64 = 1;
const GESTURE_PHASE_CHANGED: i64 = 2;
const GESTURE_PHASE_ENDED: i64 = 4;
const GESTURE_PHASE_CANCELLED: i64 = 8;

/// Maximum serialized `CGEventCreateData` payload allowed for a single gesture frame.
pub const MAX_RAW_GESTURE_BYTES: usize = 4096;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct CGPointGestureFfi {
    x: f64,
    y: f64,
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGEventCreate(source: *const c_void) -> *const c_void;
    fn CGEventCreateData(allocator: *const c_void, event: *const c_void) -> *const c_void;
    fn CGEventCreateFromData(allocator: *const c_void, data: *const c_void) -> *mut c_void;
    fn CGEventSetLocation(event: *mut c_void, location: CGPointGestureFfi);
    fn CGEventSetIntegerValueField(event: *mut c_void, field: u32, value: i64);
    fn CGEventSetDoubleValueField(event: *mut c_void, field: u32, value: f64);
    fn CGEventGetIntegerValueField(event: *const c_void, field: u32) -> i64;
    fn CGEventGetDoubleValueField(event: *const c_void, field: u32) -> f64;
    fn CGEventPost(tap: CGEventTapLocation, event: *mut c_void);
}

extern "C" {
    fn dlopen(filename: *const c_char, flag: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn mach_absolute_time() -> u64;
}

type IohidEventCreateFn = unsafe extern "C" fn(*const c_void, u32, u64, u32) -> *mut c_void;
type IohidEventSetIntFn = unsafe extern "C" fn(*mut c_void, u32, isize);
type IohidEventSetFloatFn = unsafe extern "C" fn(*mut c_void, u32, f64);
type IohidEventAppendFn = unsafe extern "C" fn(*mut c_void, *mut c_void, u32);
type SlEventSetIohidFn = unsafe extern "C" fn(*mut c_void, *mut c_void);

struct HidDockApi {
    create: IohidEventCreateFn,
    set_int: IohidEventSetIntFn,
    set_float: IohidEventSetFloatFn,
    append: IohidEventAppendFn,
    set_hid: SlEventSetIohidFn,
}

unsafe impl Send for HidDockApi {}
unsafe impl Sync for HidDockApi {}

fn load_hid_dock_api() -> Option<&'static HidDockApi> {
    static API: OnceLock<Option<HidDockApi>> = OnceLock::new();
    API.get_or_init(|| unsafe {
        const RTLD_LAZY: c_int = 0x1;
        let sl = dlopen(
            c"/System/Library/PrivateFrameworks/SkyLight.framework/SkyLight".as_ptr(),
            RTLD_LAZY,
        );
        let io = dlopen(
            c"/System/Library/Frameworks/IOKit.framework/IOKit".as_ptr(),
            RTLD_LAZY,
        );
        if sl.is_null() || io.is_null() {
            return None;
        }
        let load = |handle: *mut c_void, sym: &std::ffi::CStr| -> Option<*mut c_void> {
            let p = dlsym(handle, sym.as_ptr());
            if p.is_null() {
                None
            } else {
                Some(p)
            }
        };
        Some(HidDockApi {
            create: std::mem::transmute::<*mut c_void, IohidEventCreateFn>(load(
                io,
                c"IOHIDEventCreate",
            )?),
            set_int: std::mem::transmute::<*mut c_void, IohidEventSetIntFn>(load(
                io,
                c"IOHIDEventSetIntegerValue",
            )?),
            set_float: std::mem::transmute::<*mut c_void, IohidEventSetFloatFn>(load(
                io,
                c"IOHIDEventSetFloatValue",
            )?),
            append: std::mem::transmute::<*mut c_void, IohidEventAppendFn>(load(
                io,
                c"IOHIDEventAppendEvent",
            )?),
            set_hid: std::mem::transmute::<*mut c_void, SlEventSetIohidFn>(load(
                sl,
                c"SLEventSetIOHIDEvent",
            )?),
        })
    })
    .as_ref()
}

unsafe fn populate_dock_swipe_cg_fields(
    e30: *mut c_void,
    motion: u32,
    phase: GesturePhase,
    progress: f32,
    exit_vel: Option<f64>,
) {
    let phase_val = gesture_phase_bits(phase);
    let motion_subnormal = encode_motion_subnormal(motion);
    CGEventSetDoubleValueField(e30, CGS_EVENT_TYPE_FIELD, CG_EVENT_TYPE_DOCK_CONTROL as f64);
    CGEventSetDoubleValueField(e30, CGS_EVENT_FIELD_41, CGS_FIELD_41_MAGIC);
    CGEventSetDoubleValueField(
        e30,
        GESTURE_FIELD_HID_TYPE,
        IOHID_EVENT_TYPE_DOCK_SWIPE as f64,
    );
    CGEventSetDoubleValueField(e30, GESTURE_FIELD_PHASE, phase_val as f64);
    CGEventSetDoubleValueField(e30, GESTURE_FIELD_PHASE_ALIAS, phase_val as f64);
    CGEventSetDoubleValueField(e30, GESTURE_FIELD_PROGRESS, progress as f64);
    CGEventSetIntegerValueField(
        e30,
        GESTURE_FIELD_FLAG_BITS,
        encode_progress_flag_bits(progress),
    );
    CGEventSetDoubleValueField(e30, GESTURE_FIELD_SCROLL_Y, motion_subnormal);
    CGEventSetDoubleValueField(e30, GESTURE_FIELD_ZOOM_DELTA_X, motion_subnormal);
    // Match Mac Mouse Fix `TouchSimulator.m`: motion axis fields 123 & 165 are written as
    // double values (`1.0` horizontal, `2.0` vertical, `3.0` pinch), with field 136
    // (`invertedFromDevice`) set explicitly so Mission Control / App Exposé follows smoothly.
    CGEventSetDoubleValueField(e30, GESTURE_FIELD_MOTION, motion as f64);
    CGEventSetDoubleValueField(e30, GESTURE_FIELD_MOTION_ALIAS, motion as f64);
    CGEventSetIntegerValueField(e30, GESTURE_FIELD_INVERTED, 0);

    if let Some(vel) = exit_vel {
        CGEventSetDoubleValueField(e30, GESTURE_FIELD_VELOCITY_X, vel);
        CGEventSetDoubleValueField(e30, GESTURE_FIELD_VELOCITY_Y, vel);
    }
    CGEventSetIntegerValueField(
        e30,
        EventField::EVENT_SOURCE_USER_DATA,
        RIMLESS_MAGIC_TAG as i64,
    );
}

unsafe fn post_companion_e29() -> Result<()> {
    let e29 = CGEventCreate(std::ptr::null()) as *mut c_void;
    if e29.is_null() {
        return Err(DriverError::Platform(
            "CGEventCreate(gesture companion e29) failed".into(),
        ));
    }
    CGEventSetDoubleValueField(e29, CGS_EVENT_TYPE_FIELD, CG_EVENT_TYPE_GESTURE as f64);
    CGEventSetDoubleValueField(e29, CGS_EVENT_FIELD_41, CGS_FIELD_41_MAGIC);
    CGEventSetIntegerValueField(
        e29,
        EventField::EVENT_SOURCE_USER_DATA,
        RIMLESS_MAGIC_TAG as i64,
    );
    CGEventPost(CGEventTapLocation::Session, e29);
    CFRelease(e29 as *const c_void);
    Ok(())
}

unsafe fn post_iohid_dock_swipe(
    api: &HidDockApi,
    motion: u32,
    flavor: isize,
    phase: GesturePhase,
    progress: f32,
    exit_vel: Option<f64>,
    emit_companion_e29: bool,
) -> Result<()> {
    let phase_val = gesture_phase_bits(phase) as u32;
    let ts = mach_absolute_time();
    let hid = (api.create)(
        std::ptr::null(),
        IOHID_EVENT_TYPE_DOCK_SWIPE as u32,
        ts,
        phase_val << IOHID_OPTION_PHASE_SHIFT,
    );
    if hid.is_null() {
        return Err(DriverError::Platform(
            "IOHIDEventCreate(DockSwipe) returned null".into(),
        ));
    }
    (api.set_int)(hid, IOHID_FIELD_DOCK_SWIPE_MOTION, motion as isize);
    (api.set_int)(hid, IOHID_FIELD_DOCK_SWIPE_FLAVOR, flavor);
    (api.set_float)(hid, IOHID_FIELD_DOCK_SWIPE_PROGRESS, progress as f64);

    if let Some(vel) = exit_vel {
        let child = (api.create)(std::ptr::null(), IOHID_EVENT_TYPE_VELOCITY, ts, 0);
        if !child.is_null() {
            (api.set_float)(child, IOHID_FIELD_VELOCITY_X, vel);
            (api.set_float)(child, IOHID_FIELD_VELOCITY_Y, vel);
            (api.set_float)(child, IOHID_FIELD_VELOCITY_Z, 0.0);
            (api.append)(hid, child, 0);
            CFRelease(child as *const c_void);
        }
    }

    let e30 = CGEventCreate(std::ptr::null()) as *mut c_void;
    if e30.is_null() {
        CFRelease(hid as *const c_void);
        return Err(DriverError::Platform(
            "CGEventCreate(iohid dock_swipe) failed".into(),
        ));
    }
    // Populate BOTH the private CGEvent fields and the attached native IOHIDEvent so
    // macOS 26 SkyLight/Dock consumers and CGEvent field inspectors both see complete data.
    populate_dock_swipe_cg_fields(e30, motion, phase, progress, exit_vel);
    (api.set_hid)(e30, hid);
    CFRelease(hid as *const c_void);
    CGEventPost(CGEventTapLocation::Session, e30);
    CFRelease(e30 as *const c_void);

    if emit_companion_e29 {
        post_companion_e29()?;
    }
    Ok(())
}

/// Posts a native macOS `NSEventTypeSwipe` (`type = 29, field 110 = 16`, `Began(mask)` +
/// `Ended(0)`) at `(x, y)` so Chrome, Safari, Arc, Edge, Firefox, Finder, and Xcode trigger
/// native Back (`forward = false`) / Forward (`forward = true`) navigation reliably.
pub fn post_navigation_swipe(forward: bool, x: f64, y: f64) -> Result<()> {
    unsafe {
        let ev = CGEventCreate(std::ptr::null()) as *mut c_void;
        if ev.is_null() {
            return Err(DriverError::Platform(
                "CGEventCreate(navigation swipe) failed".into(),
            ));
        }
        CGEventSetLocation(ev, CGPointGestureFfi { x, y });
        CGEventSetIntegerValueField(ev, CGS_EVENT_TYPE_FIELD, CG_EVENT_TYPE_GESTURE as i64);
        CGEventSetDoubleValueField(ev, CGS_EVENT_FIELD_41, CGS_FIELD_41_MAGIC);
        CGEventSetIntegerValueField(
            ev,
            GESTURE_FIELD_HID_TYPE,
            IOHID_EVENT_TYPE_NAVIGATION_SWIPE,
        );
        CGEventSetIntegerValueField(ev, GESTURE_FIELD_PHASE, GESTURE_PHASE_BEGAN);
        CGEventSetIntegerValueField(
            ev,
            GESTURE_FIELD_SWIPE_MASK,
            if forward {
                SWIPE_MASK_FORWARD
            } else {
                SWIPE_MASK_BACK
            },
        );
        CGEventSetIntegerValueField(
            ev,
            EventField::EVENT_SOURCE_USER_DATA,
            RIMLESS_MAGIC_TAG as i64,
        );
        CGEventPost(CGEventTapLocation::Session, ev);

        // Follow with explicit Ended(0) frame matching Mac Mouse Fix `TouchSimulator.m`.
        CGEventSetIntegerValueField(ev, GESTURE_FIELD_SWIPE_MASK, 0);
        CGEventSetIntegerValueField(ev, GESTURE_FIELD_PHASE, GESTURE_PHASE_ENDED);
        CGEventPost(CGEventTapLocation::Session, ev);
        CFRelease(ev as *const c_void);
    }
    Ok(())
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFArrayGetCount(the_array: *const c_void) -> isize;
    fn CFArrayGetValueAtIndex(the_array: *const c_void, idx: isize) -> *const c_void;
    fn CFDataCreate(allocator: *const c_void, bytes: *const u8, length: isize) -> *const c_void;
    fn CFDataGetLength(the_data: *const c_void) -> isize;
    fn CFDataGetBytePtr(the_data: *const c_void) -> *const u8;
    fn CFStringCreateWithCString(
        alloc: *const c_void,
        s: *const std::ffi::c_char,
        encoding: u32,
    ) -> *const c_void;
    fn CFStringGetCString(
        the_string: *const c_void,
        buffer: *mut c_char,
        buffer_size: isize,
        encoding: u32,
    ) -> bool;
    fn CFBooleanGetTypeID() -> usize;
    fn CFBooleanGetValue(boolean: *const c_void) -> bool;
    fn CFGetTypeID(cf: *const c_void) -> usize;
    fn CFRetain(cf: *const c_void) -> *const c_void;
    fn CFRelease(cf: *const c_void);
}

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn CoreDockSendNotification(notification: *const c_void, unknown: *const c_void);
    fn AXUIElementCreateApplication(pid: i32) -> *mut c_void;
    fn AXUIElementCopyAttributeValue(
        element: *const c_void,
        attribute: *const c_void,
        value: *mut *const c_void,
    ) -> i32;
    fn AXUIElementPerformAction(element: *const c_void, action: *const c_void) -> i32;
    fn AXValueGetValue(value: *const c_void, value_type: i32, value_ptr: *mut c_void) -> bool;
}

extern "C" {
    fn proc_listallpids(buffer: *mut i32, buffersize: c_int) -> c_int;
    fn proc_pidpath(pid: c_int, buffer: *mut c_void, buffersize: u32) -> c_int;
}

const CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
const AX_VALUE_CGPOINT_TYPE: i32 = 1;
const AX_VALUE_CGSIZE_TYPE: i32 = 2;

fn find_process_pid_by_suffix(path_suffix: &str) -> Option<i32> {
    unsafe {
        let approx = proc_listallpids(std::ptr::null_mut(), 0);
        if approx <= 0 {
            return None;
        }
        let mut pids = vec![0i32; (approx as usize) + 64];
        let count = proc_listallpids(
            pids.as_mut_ptr(),
            (pids.len() * std::mem::size_of::<i32>()) as c_int,
        );
        if count <= 0 {
            return None;
        }
        let mut path_buf = [0u8; 4096];
        for &pid in &pids[..(count as usize).min(pids.len())] {
            if pid <= 0 {
                continue;
            }
            let len = proc_pidpath(
                pid,
                path_buf.as_mut_ptr() as *mut c_void,
                path_buf.len() as u32,
            );
            if len > 0 {
                if let Ok(path) = std::str::from_utf8(&path_buf[..len as usize]) {
                    if path.ends_with(path_suffix) {
                        return Some(pid);
                    }
                }
            }
        }
        None
    }
}

unsafe fn cf_string_to_rust(cf: *const c_void) -> Option<String> {
    if cf.is_null() {
        return None;
    }
    let mut buf = [0u8; 256];
    if CFStringGetCString(
        cf,
        buf.as_mut_ptr() as *mut c_char,
        buf.len() as isize,
        CF_STRING_ENCODING_UTF8,
    ) {
        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        Some(String::from_utf8_lossy(&buf[..end]).into_owned())
    } else {
        None
    }
}

/// Locates the `ControlCenter` menu bar Clock item (`com.apple.menuextra.clock`, falling back
/// to the rightmost visible extra item) as a retained `AXUIElementRef` using only Accessibility
/// permission (no `osascript` / Automation permission required).
unsafe fn copy_control_center_clock_ax() -> Option<*const c_void> {
    let pid = find_process_pid_by_suffix("/ControlCenter.app/Contents/MacOS/ControlCenter")?;
    let ax_app = AXUIElementCreateApplication(pid);
    if ax_app.is_null() {
        return None;
    }

    let k_extras = CFStringCreateWithCString(
        std::ptr::null(),
        c"AXExtrasMenuBar".as_ptr(),
        CF_STRING_ENCODING_UTF8,
    );
    let k_children = CFStringCreateWithCString(
        std::ptr::null(),
        c"AXChildren".as_ptr(),
        CF_STRING_ENCODING_UTF8,
    );
    let k_ident = CFStringCreateWithCString(
        std::ptr::null(),
        c"AXIdentifier".as_ptr(),
        CF_STRING_ENCODING_UTF8,
    );
    let k_pos = CFStringCreateWithCString(
        std::ptr::null(),
        c"AXPosition".as_ptr(),
        CF_STRING_ENCODING_UTF8,
    );

    let mut result: Option<*const c_void> = None;
    let mut extras_bar: *const c_void = std::ptr::null();
    if AXUIElementCopyAttributeValue(ax_app, k_extras, &mut extras_bar) == 0
        && !extras_bar.is_null()
    {
        let mut children: *const c_void = std::ptr::null();
        if AXUIElementCopyAttributeValue(extras_bar, k_children, &mut children) == 0
            && !children.is_null()
        {
            let count = CFArrayGetCount(children);
            let mut rightmost: Option<(*const c_void, f64)> = None;
            for idx in 0..count {
                let item = CFArrayGetValueAtIndex(children, idx);
                if item.is_null() {
                    continue;
                }
                let mut ident_val: *const c_void = std::ptr::null();
                if AXUIElementCopyAttributeValue(item, k_ident, &mut ident_val) == 0
                    && !ident_val.is_null()
                {
                    let is_clock = cf_string_to_rust(ident_val)
                        .as_deref()
                        .is_some_and(|s| s == "com.apple.menuextra.clock");
                    CFRelease(ident_val);
                    if is_clock {
                        CFRetain(item);
                        result = Some(item);
                        break;
                    }
                }
                let mut pos_val: *const c_void = std::ptr::null();
                if AXUIElementCopyAttributeValue(item, k_pos, &mut pos_val) == 0
                    && !pos_val.is_null()
                {
                    let mut pt = CGPointGestureFfi { x: 0.0, y: 0.0 };
                    if AXValueGetValue(
                        pos_val,
                        AX_VALUE_CGPOINT_TYPE,
                        &mut pt as *mut CGPointGestureFfi as *mut c_void,
                    ) && pt.x > 0.0
                        && rightmost.is_none_or(|(_, best_x)| pt.x > best_x)
                    {
                        rightmost = Some((item, pt.x));
                    }
                    CFRelease(pos_val);
                }
            }
            if result.is_none() {
                if let Some((item, _)) = rightmost {
                    CFRetain(item);
                    result = Some(item);
                }
            }
            CFRelease(children);
        }
        CFRelease(extras_bar);
    }

    CFRelease(k_pos);
    CFRelease(k_ident);
    CFRelease(k_children);
    CFRelease(k_extras);
    CFRelease(ax_app);
    result
}

/// Diagnostic probe returning `true` when `ControlCenter`'s `com.apple.menuextra.clock`
/// Accessibility element is resolvable on this host (used by automated self-tests).
pub fn probe_notification_center_clock_ax() -> bool {
    unsafe {
        if let Some(clock) = copy_control_center_clock_ax() {
            CFRelease(clock);
            true
        } else {
            false
        }
    }
}

/// Returns `true` when macOS Notification Center sidebar/panel is currently open, checking:
/// 1. `ControlCenter`'s `com.apple.menuextra.clock` `AXSelected` state,
/// 2. `NotificationCenter.app` on-screen `CGWindowList` panel window (`height >= 300` pt), and
/// 3. `NotificationCenter.app` Accessibility `AXWindows` (`height >= 300` pt).
pub fn is_notification_center_open() -> bool {
    // 1. ControlCenter clock menu extra highlighted (`AXSelected == true`).
    unsafe {
        if let Some(clock) = copy_control_center_clock_ax() {
            let k_selected = CFStringCreateWithCString(
                std::ptr::null(),
                c"AXSelected".as_ptr(),
                CF_STRING_ENCODING_UTF8,
            );
            let mut val: *const c_void = std::ptr::null();
            let selected = if AXUIElementCopyAttributeValue(clock, k_selected, &mut val) == 0
                && !val.is_null()
            {
                let is_true = CFGetTypeID(val) == CFBooleanGetTypeID() && CFBooleanGetValue(val);
                CFRelease(val);
                is_true
            } else {
                false
            };
            CFRelease(k_selected);
            CFRelease(clock);
            if selected {
                return true;
            }
        }
    }

    let Some(pid) =
        find_process_pid_by_suffix("/NotificationCenter.app/Contents/MacOS/NotificationCenter")
    else {
        return false;
    };

    // 2. On-screen CGWindowList panel window owned by NotificationCenter (height >= 300 pt).
    if crate::macos::display::has_tall_onscreen_window(pid, 300.0) {
        return true;
    }

    // 3. Accessibility AXWindows owned by NotificationCenter (height >= 300 pt).
    unsafe {
        let ax_app = AXUIElementCreateApplication(pid);
        if ax_app.is_null() {
            return false;
        }
        let k_windows = CFStringCreateWithCString(
            std::ptr::null(),
            c"AXWindows".as_ptr(),
            CF_STRING_ENCODING_UTF8,
        );
        let k_size = CFStringCreateWithCString(
            std::ptr::null(),
            c"AXSize".as_ptr(),
            CF_STRING_ENCODING_UTF8,
        );
        let mut wins: *const c_void = std::ptr::null();
        let mut open = false;
        if AXUIElementCopyAttributeValue(ax_app, k_windows, &mut wins) == 0 && !wins.is_null() {
            let count = CFArrayGetCount(wins);
            for idx in 0..count {
                let win = CFArrayGetValueAtIndex(wins, idx);
                if win.is_null() {
                    continue;
                }
                let mut size_val: *const c_void = std::ptr::null();
                if AXUIElementCopyAttributeValue(win, k_size, &mut size_val) == 0
                    && !size_val.is_null()
                {
                    let mut sz = CGPointGestureFfi { x: 0.0, y: 0.0 };
                    let ok = AXValueGetValue(
                        size_val,
                        AX_VALUE_CGSIZE_TYPE,
                        &mut sz as *mut CGPointGestureFfi as *mut c_void,
                    );
                    CFRelease(size_val);
                    if ok && sz.y >= 300.0 {
                        open = true;
                        break;
                    }
                }
            }
            CFRelease(wins);
        }
        CFRelease(k_size);
        CFRelease(k_windows);
        CFRelease(ax_app);
        open
    }
}

/// Toggles macOS Notification Center via `AXUIElementPerformAction(AXPress)` on
/// `ControlCenter`'s `com.apple.menuextra.clock` item (Accessibility-only, no `osascript`
/// Automation prompt, and never emits horizontal `DockSwipe` events that switch Spaces).
pub fn toggle_notification_center_ax() -> bool {
    unsafe {
        let Some(clock) = copy_control_center_clock_ax() else {
            return false;
        };
        let k_press = CFStringCreateWithCString(
            std::ptr::null(),
            c"AXPress".as_ptr(),
            CF_STRING_ENCODING_UTF8,
        );
        let err = AXUIElementPerformAction(clock, k_press);
        CFRelease(k_press);
        CFRelease(clock);
        err == 0
    }
}

/// Guard called on the **sending** Mac right after forwarding a right-edge Notification Center
/// gesture to a remote peer: if macOS WindowServer's internal `Dock` fluid gesture controller
/// bypassed `CGEventTap` and opened local Notification Center, immediately dismisses it.
pub fn dismiss_local_notification_center_if_opened() {
    std::thread::spawn(|| {
        for delay_ms in [180u64, 240u64] {
            std::thread::sleep(Duration::from_millis(delay_ms));
            if is_notification_center_open() {
                let _ = toggle_notification_center_ax();
                break;
            }
        }
    });
}

/// Sends a native macOS Dock notification via `CoreDockSendNotification` (used by `yabai`).
fn send_dock_notification(name: &std::ffi::CStr) {
    unsafe {
        let cf_str = CFStringCreateWithCString(
            std::ptr::null(),
            name.as_ptr(),
            0x0800_0100, // kCFStringEncodingUTF8
        );
        if !cf_str.is_null() {
            CoreDockSendNotification(cf_str, std::ptr::null());
            CFRelease(cf_str);
        }
    }
}

/// Opens or closes macOS Mission Control with native Dock spring animation.
pub fn trigger_mission_control() {
    send_dock_notification(c"com.apple.expose.awake");
}

/// Opens or closes macOS App Exposé (current app's window list) with native Dock animation.
pub fn trigger_app_expose() {
    send_dock_notification(c"com.apple.expose.front.awake");
}

/// Reveals or restores the macOS Desktop with native Dock animation (4/5-finger spread).
pub fn trigger_show_desktop() {
    send_dock_notification(c"com.apple.showdesktop.awake");
}

/// Opens or closes macOS Launchpad / Apps view with native Dock animation (4/5-finger pinch).
pub fn trigger_launchpad() {
    send_dock_notification(c"com.apple.launchpad.toggle");
}

fn gesture_phase_bits(phase: GesturePhase) -> i64 {
    match phase {
        GesturePhase::Began => GESTURE_PHASE_BEGAN,
        GesturePhase::Changed => GESTURE_PHASE_CHANGED,
        GesturePhase::Ended => GESTURE_PHASE_ENDED,
        GesturePhase::Cancelled => GESTURE_PHASE_CANCELLED,
    }
}

/// Posts a macOS `NSEventTypeBeginGesture` (`110 = 61`) or `NSEventTypeEndGesture` (`110 = 62`)
/// boundary event so AppKit responders such as Preview.app activate `rotateWithEvent:` /
/// `magnifyWithEvent:` cleanly.
pub fn post_gesture_boundary(begin: bool, x: f64, y: f64) -> Result<()> {
    unsafe {
        let ev = CGEventCreate(std::ptr::null()) as *mut c_void;
        if ev.is_null() {
            return Err(DriverError::Platform(
                "CGEventCreate(gesture boundary) failed".into(),
            ));
        }
        CGEventSetLocation(ev, CGPointGestureFfi { x, y });
        CGEventSetIntegerValueField(ev, CGS_EVENT_TYPE_FIELD, CG_EVENT_TYPE_GESTURE as i64);
        CGEventSetIntegerValueField(
            ev,
            GESTURE_FIELD_HID_TYPE,
            if begin {
                IOHID_GESTURE_SUBTYPE_BEGIN
            } else {
                IOHID_GESTURE_SUBTYPE_END
            },
        );
        CGEventSetIntegerValueField(
            ev,
            EventField::EVENT_SOURCE_USER_DATA,
            RIMLESS_MAGIC_TAG as i64,
        );
        CGEventPost(CGEventTapLocation::Session, ev);
        CFRelease(ev as *const c_void);
    }
    Ok(())
}

/// Posts a native macOS pinch-to-zoom event (`type = 29`, `kIOHIDEventTypeZoom = 8`, `field 113`)
/// at `(x, y)` for smooth, continuous magnification in Preview, Photos, Maps, Safari, Chrome, and Figma.
pub fn post_magnification(delta: f32, phase: GesturePhase, x: f64, y: f64) -> Result<()> {
    if phase == GesturePhase::Began {
        let _ = post_gesture_boundary(true, x, y);
    }
    unsafe {
        let ev = CGEventCreate(std::ptr::null()) as *mut c_void;
        if ev.is_null() {
            return Err(DriverError::Platform(
                "CGEventCreate(magnification) failed".into(),
            ));
        }
        CGEventSetLocation(ev, CGPointGestureFfi { x, y });
        CGEventSetIntegerValueField(ev, CGS_EVENT_TYPE_FIELD, CG_EVENT_TYPE_GESTURE as i64);
        CGEventSetIntegerValueField(ev, GESTURE_FIELD_HID_TYPE, IOHID_EVENT_TYPE_ZOOM);
        CGEventSetIntegerValueField(ev, GESTURE_FIELD_PHASE, gesture_phase_bits(phase));
        CGEventSetDoubleValueField(ev, GESTURE_FIELD_ZOOM_DELTA, delta as f64);
        CGEventSetIntegerValueField(
            ev,
            EventField::EVENT_SOURCE_USER_DATA,
            RIMLESS_MAGIC_TAG as i64,
        );
        CGEventPost(CGEventTapLocation::Session, ev);
        CFRelease(ev as *const c_void);
    }
    if matches!(phase, GesturePhase::Ended | GesturePhase::Cancelled) {
        let _ = post_gesture_boundary(false, x, y);
    }
    Ok(())
}

/// Posts a native macOS two-finger rotation event (`type = 29`, `kIOHIDEventTypeRotation = 5`, `field 114`)
/// at `(x, y)` in degrees for Preview, Photos, and design apps, bracketed by `BeginGesture` / `EndGesture`.
pub fn post_rotation(degrees: f32, phase: GesturePhase, x: f64, y: f64) -> Result<()> {
    if phase == GesturePhase::Began {
        let _ = post_gesture_boundary(true, x, y);
    }
    unsafe {
        let ev = CGEventCreate(std::ptr::null()) as *mut c_void;
        if ev.is_null() {
            return Err(DriverError::Platform(
                "CGEventCreate(rotation) failed".into(),
            ));
        }
        CGEventSetLocation(ev, CGPointGestureFfi { x, y });
        CGEventSetIntegerValueField(ev, CGS_EVENT_TYPE_FIELD, CG_EVENT_TYPE_GESTURE as i64);
        CGEventSetIntegerValueField(ev, GESTURE_FIELD_HID_TYPE, IOHID_EVENT_TYPE_ROTATION);
        CGEventSetIntegerValueField(ev, GESTURE_FIELD_PHASE, gesture_phase_bits(phase));
        CGEventSetDoubleValueField(ev, GESTURE_FIELD_ROTATION_DELTA, degrees as f64);
        CGEventSetIntegerValueField(
            ev,
            EventField::EVENT_SOURCE_USER_DATA,
            RIMLESS_MAGIC_TAG as i64,
        );
        CGEventPost(CGEventTapLocation::Session, ev);
        CFRelease(ev as *const c_void);
    }
    if matches!(phase, GesturePhase::Ended | GesturePhase::Cancelled) {
        let _ = post_gesture_boundary(false, x, y);
    }
    Ok(())
}

/// Posts a native macOS two-finger double-tap Smart Zoom event (`type = 29`, `kIOHIDEventTypeZoomToggle = 22`).
pub fn post_smart_magnify(x: f64, y: f64) -> Result<()> {
    unsafe {
        let ev = CGEventCreate(std::ptr::null()) as *mut c_void;
        if ev.is_null() {
            return Err(DriverError::Platform(
                "CGEventCreate(smart_magnify) failed".into(),
            ));
        }
        CGEventSetLocation(ev, CGPointGestureFfi { x, y });
        CGEventSetIntegerValueField(ev, CGS_EVENT_TYPE_FIELD, CG_EVENT_TYPE_GESTURE as i64);
        CGEventSetIntegerValueField(ev, GESTURE_FIELD_HID_TYPE, IOHID_EVENT_TYPE_ZOOM_TOGGLE);
        CGEventSetIntegerValueField(
            ev,
            EventField::EVENT_SOURCE_USER_DATA,
            RIMLESS_MAGIC_TAG as i64,
        );
        CGEventPost(CGEventTapLocation::Session, ev);
        CFRelease(ev as *const c_void);
    }
    Ok(())
}

/// Toggles macOS Notification Center via `ControlCenter`'s `com.apple.menuextra.clock`
/// Accessibility element (`AXPress`), requiring only Accessibility permission (no `osascript`
/// Automation prompt and zero risk of triggering horizontal Spaces `DockSwipe`).
pub fn toggle_notification_center() {
    std::thread::spawn(|| {
        let _ = toggle_notification_center_ax();
    });
}

/// Encodes a `f32` progress value into the `u32`-bit-pattern-in-`i64` format expected by
/// macOS DockSwipe `CGEventField(135)`.
fn encode_progress_flag_bits(progress: f32) -> i64 {
    progress.to_bits() as i64
}

/// Encodes `SwipeAxis` (`1 = Horizontal`, `2 = Vertical`) into the subnormal `f32` constant
/// (`1.4012985e-45` / `2.802597e-45`) expected by macOS DockSwipe fields `119` and `139`.
fn encode_motion_subnormal(motion: u32) -> f64 {
    f32::from_bits(motion) as f64
}

/// Serializes a live macOS `CGEventRef` via `CGEventCreateData` for Mac-to-Mac native gesture passthrough.
pub unsafe fn serialize_cg_event(raw_event: *const c_void) -> Option<Vec<u8>> {
    if raw_event.is_null() {
        return None;
    }
    let cf_data = CGEventCreateData(std::ptr::null(), raw_event);
    if cf_data.is_null() {
        return None;
    }
    let len = CFDataGetLength(cf_data);
    let result = if len > 0 && (len as usize) <= MAX_RAW_GESTURE_BYTES {
        let ptr = CFDataGetBytePtr(cf_data);
        if !ptr.is_null() {
            Some(std::slice::from_raw_parts(ptr, len as usize).to_vec())
        } else {
            None
        }
    } else {
        None
    };
    CFRelease(cf_data);
    result
}

/// Reconstructs a serialized macOS `CGEvent` via `CGEventCreateFromData` and posts it to `Session`.
pub fn post_serialized_cg_event(bytes: &[u8]) -> Result<()> {
    if bytes.is_empty() || bytes.len() > MAX_RAW_GESTURE_BYTES {
        return Err(DriverError::Platform(
            "raw macOS gesture payload length out of bounds".into(),
        ));
    }
    unsafe {
        let cf_data = CFDataCreate(std::ptr::null(), bytes.as_ptr(), bytes.len() as isize);
        if cf_data.is_null() {
            return Err(DriverError::Platform("CFDataCreate failed".into()));
        }
        let raw_ev = CGEventCreateFromData(std::ptr::null(), cf_data);
        CFRelease(cf_data);
        if raw_ev.is_null() {
            return Err(DriverError::Platform(
                "CGEventCreateFromData returned null".into(),
            ));
        }
        CGEventSetIntegerValueField(
            raw_ev,
            EventField::EVENT_SOURCE_USER_DATA,
            RIMLESS_MAGIC_TAG as i64,
        );
        CGEventPost(CGEventTapLocation::Session, raw_ev);
        CFRelease(raw_ev as *const c_void);
    }
    Ok(())
}

/// Synthesizes a macOS DockSwipe paired event (`e30` DockControl + `e29` Gesture companion)
/// posted to `kCGSessionEventTap` using the exact Mac Mouse Fix / `iss` private field layout
/// verified on macOS 10.11 – 26 (Tahoe) to drive real-time finger-following Spaces, Mission
/// Control, and App Exposé animations.
pub fn post_synthesized_dock_swipe(
    axis: SwipeAxis,
    phase: GesturePhase,
    delta: f32,
    progress: f32,
) -> Result<()> {
    let motion = match axis {
        SwipeAxis::Horizontal => GESTURE_MOTION_HORIZONTAL,
        SwipeAxis::Vertical => GESTURE_MOTION_VERTICAL,
        SwipeAxis::Pinch => GESTURE_MOTION_PINCH,
    };

    let exit_vel = if matches!(phase, GesturePhase::Ended | GesturePhase::Cancelled) {
        let v = if phase == GesturePhase::Ended {
            let sign = if progress >= 0.0 { 1.0 } else { -1.0 };
            (delta.abs() as f64 * 40.0).max(2.5) * sign
        } else {
            0.0
        };
        Some(v)
    } else {
        None
    };

    // On macOS 26+, attaching a native `kIOHIDEventTypeDockSwipe` via `SLEventSetIOHIDEvent`
    // alongside the private `CGEvent` DockSwipe fields and companion `e29` marker drives smooth
    // finger-following Spaces (Horizontal), Mission Control / App Exposé (Vertical), and
    // Show Desktop / Launchpad (Pinch) animations directly in Dock / WindowServer.
    if let Some(api) = load_hid_dock_api() {
        unsafe {
            return post_iohid_dock_swipe(
                api,
                motion,
                IOHID_GESTURE_FLAVOR_DOCK_PRIMARY,
                phase,
                progress,
                exit_vel,
                true,
            );
        }
    }

    unsafe {
        // 1. Primary DockControl event (type 30, HID subtype 23 = kIOHIDEventTypeDockSwipe).
        let e30 = CGEventCreate(std::ptr::null()) as *mut c_void;
        if e30.is_null() {
            return Err(DriverError::Platform(
                "CGEventCreate(dock_control e30) failed".into(),
            ));
        }
        populate_dock_swipe_cg_fields(e30, motion, phase, progress, exit_vel);
        CGEventPost(CGEventTapLocation::Session, e30);
        CFRelease(e30 as *const c_void);

        // 2. Companion Gesture marker event (type 29).
        post_companion_e29()?;
    }
    Ok(())
}

/// Stateful detector converting macOS `CGEventType = 30` (`DockSwipe`) streams into
/// one clean semantic [`TrackpadGesture::DockSwipe`] per 3/4-finger swipe.
#[derive(Debug, Default)]
pub struct DockSwipeDetector {
    active: bool,
    fired: bool,
    axis: i64,
    accum_progress: f64,
}

impl DockSwipeDetector {
    const TRIGGER_THRESHOLD: f64 = 0.14;
    const END_MIN_THRESHOLD: f64 = 0.04;

    pub fn new() -> Self {
        Self::default()
    }

    /// Reads internal gesture fields from a `CGEventType = 30` event and feeds [`Self::feed_fields`].
    pub unsafe fn on_cg_gesture(&mut self, raw_event: *const c_void) -> Option<TrackpadGesture> {
        if raw_event.is_null() {
            return None;
        }
        let hid_type = CGEventGetIntegerValueField(raw_event, GESTURE_FIELD_HID_TYPE);
        let phase = CGEventGetIntegerValueField(raw_event, GESTURE_FIELD_PHASE);
        let motion = CGEventGetIntegerValueField(raw_event, GESTURE_FIELD_MOTION);
        let progress = CGEventGetDoubleValueField(raw_event, GESTURE_FIELD_PROGRESS);
        tracing::trace!(
            hid_type,
            phase,
            motion,
            progress,
            "macOS dock-control gesture event"
        );
        self.feed_fields(hid_type, phase, motion, progress)
    }

    /// Pure unit-testable state machine for `DockSwipe` / `NavigationSwipe` gesture fields.
    pub fn feed_fields(
        &mut self,
        hid_type: i64,
        phase: i64,
        motion: i64,
        progress: f64,
    ) -> Option<TrackpadGesture> {
        if hid_type != IOHID_EVENT_TYPE_DOCK_SWIPE && hid_type != IOHID_EVENT_TYPE_NAVIGATION_SWIPE
        {
            return None;
        }

        match phase {
            GESTURE_PHASE_BEGAN => {
                self.active = true;
                self.fired = false;
                self.axis = motion;
                self.accum_progress = progress;
                None
            }
            GESTURE_PHASE_CHANGED => {
                if !self.active {
                    self.active = true;
                    self.fired = false;
                    self.axis = motion;
                    self.accum_progress = 0.0;
                }
                if self.axis == 0 && motion != 0 {
                    self.axis = motion;
                }
                self.accum_progress += progress;
                if !self.fired && self.accum_progress.abs() >= Self::TRIGGER_THRESHOLD {
                    self.fired = true;
                    return direction_from_axis(self.axis, self.accum_progress)
                        .map(|direction| TrackpadGesture::DockSwipe { direction });
                }
                None
            }
            GESTURE_PHASE_ENDED => {
                let result = if self.active
                    && !self.fired
                    && self.accum_progress.abs() >= Self::END_MIN_THRESHOLD
                {
                    direction_from_axis(self.axis, self.accum_progress)
                        .map(|direction| TrackpadGesture::DockSwipe { direction })
                } else {
                    None
                };
                self.reset();
                result
            }
            GESTURE_PHASE_CANCELLED => {
                self.reset();
                None
            }
            _ => None,
        }
    }

    pub fn reset(&mut self) {
        self.active = false;
        self.fired = false;
        self.axis = 0;
        self.accum_progress = 0.0;
    }
}

fn direction_from_axis(axis: i64, accum: f64) -> Option<SwipeDirection> {
    match axis {
        1 => Some(if accum >= 0.0 {
            SwipeDirection::Right
        } else {
            SwipeDirection::Left
        }),
        2 => Some(if accum >= 0.0 {
            SwipeDirection::Up
        } else {
            SwipeDirection::Down
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_mac_mouse_fix_dock_swipe_subnormal_and_flag_bits() {
        assert_eq!(encode_motion_subnormal(1), f32::from_bits(1) as f64);
        assert_eq!(encode_motion_subnormal(2), f32::from_bits(2) as f64);
        assert_eq!(encode_motion_subnormal(3), f32::from_bits(3) as f64);
        assert_eq!(encode_progress_flag_bits(0.5_f32), 0.5_f32.to_bits() as i64);
        // Negative progress must preserve unsigned 32-bit float bits (zero-extended into i64).
        let neg_bits = encode_progress_flag_bits(-0.5_f32);
        assert!(neg_bits > 0);
        assert_eq!(neg_bits as u32, (-0.5_f32).to_bits());
    }

    #[test]
    fn dock_swipe_detector_emits_once_per_three_finger_swipe() {
        let mut det = DockSwipeDetector::new();

        assert_eq!(det.feed_fields(23, 1, 1, 0.02), None);
        assert_eq!(det.feed_fields(23, 2, 1, 0.08), None);
        assert_eq!(
            det.feed_fields(23, 2, 1, 0.08),
            Some(TrackpadGesture::DockSwipe {
                direction: SwipeDirection::Right
            })
        );
        assert_eq!(det.feed_fields(23, 2, 1, 0.15), None);
        assert_eq!(det.feed_fields(23, 4, 1, 0.0), None);

        assert_eq!(det.feed_fields(23, 1, 2, 0.02), None);
        assert_eq!(det.feed_fields(23, 2, 2, 0.05), None);
        assert_eq!(
            det.feed_fields(23, 4, 2, 0.0),
            Some(TrackpadGesture::DockSwipe {
                direction: SwipeDirection::Up
            })
        );
    }

    #[test]
    fn dock_swipe_detector_ignores_cancelled_and_non_swipe_gestures() {
        let mut det = DockSwipeDetector::new();
        assert_eq!(det.feed_fields(8, 2, 1, 0.5), None);
        assert_eq!(det.feed_fields(23, 1, 2, -0.05), None);
        assert_eq!(det.feed_fields(23, 8, 2, 0.0), None);
        assert_eq!(det.feed_fields(23, 4, 2, 0.0), None);
    }
}
