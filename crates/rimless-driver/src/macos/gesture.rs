use std::ffi::c_void;

use core_graphics::event::{CGEventTapLocation, EventField};
use rimless_proto::{
    GesturePhase, SwipeAxis, SwipeDirection, TrackpadGesture, RIMLESS_MAGIC_TAG,
};

use crate::{DriverError, Result};

/// Undocumented-but-stable CoreGraphics `CGEventType` for macOS trackpad multi-touch gestures
/// (`NSEventTypeGesture`).
pub const CG_EVENT_TYPE_GESTURE: u32 = 29;

/// Public CoreGraphics `CGEventField` IDs for scroll phase and momentum phase.
pub const CG_SCROLL_WHEEL_EVENT_SCROLL_PHASE: u32 = 99;
pub const CG_SCROLL_WHEEL_EVENT_MOMENTUM_PHASE: u32 = 123;

/// Internal macOS gesture event fields on `CGEventType = 29`.
const GESTURE_FIELD_HID_TYPE: u32 = 110;
const GESTURE_FIELD_PROGRESS: u32 = 119;
const GESTURE_FIELD_MOTION: u32 = 123;
const GESTURE_FIELD_PHASE: u32 = 132;

const IOHID_EVENT_TYPE_DOCK_SWIPE: i64 = 23;
const IOHID_EVENT_TYPE_NAVIGATION_SWIPE: i64 = 16;

const GESTURE_MOTION_HORIZONTAL: i64 = 1;
const GESTURE_MOTION_VERTICAL: i64 = 2;

const GESTURE_PHASE_BEGAN: i64 = 1;
const GESTURE_PHASE_CHANGED: i64 = 2;
const GESTURE_PHASE_ENDED: i64 = 4;
const GESTURE_PHASE_CANCELLED: i64 = 8;

/// Maximum serialized `CGEventCreateData` payload allowed for a single gesture frame.
pub const MAX_RAW_GESTURE_BYTES: usize = 4096;

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGEventCreate(source: *const c_void) -> *const c_void;
    fn CGEventSetType(event: *mut c_void, ev_type: u32);
    fn CGEventCreateData(allocator: *const c_void, event: *const c_void) -> *const c_void;
    fn CGEventCreateFromData(allocator: *const c_void, data: *const c_void) -> *mut c_void;
    fn CGEventSetIntegerValueField(event: *mut c_void, field: u32, value: i64);
    fn CGEventSetDoubleValueField(event: *mut c_void, field: u32, value: f64);
    fn CGEventGetIntegerValueField(event: *const c_void, field: u32) -> i64;
    fn CGEventGetDoubleValueField(event: *const c_void, field: u32) -> f64;
    fn CGEventPost(tap: CGEventTapLocation, event: *mut c_void);
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFDataCreate(allocator: *const c_void, bytes: *const u8, length: isize) -> *const c_void;
    fn CFDataGetLength(the_data: *const c_void) -> isize;
    fn CFDataGetBytePtr(the_data: *const c_void) -> *const u8;
    fn CFRelease(cf: *const c_void);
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

/// Reconstructs a serialized macOS `CGEvent` via `CGEventCreateFromData`, stamps `RIMLESS_MAGIC_TAG`
/// for loopback prevention, and posts it to `kCGHIDEventTap`.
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
        CGEventPost(CGEventTapLocation::HID, raw_ev);
        CFRelease(raw_ev as *const c_void);
    }
    Ok(())
}

/// Synthesizes a macOS `DockSwipe` (`CGEventType = 29`, `kIOHIDEventTypeDockSwipe = 23`)
/// frame pair tagged with `RIMLESS_MAGIC_TAG` to drive continuous finger-following Spaces
/// and Mission Control animations on macOS.
pub fn post_synthesized_dock_swipe(
    axis: SwipeAxis,
    phase: GesturePhase,
    delta: f32,
    progress: f32,
) -> Result<()> {
    let phase_val = match phase {
        GesturePhase::Began => GESTURE_PHASE_BEGAN,
        GesturePhase::Changed => GESTURE_PHASE_CHANGED,
        GesturePhase::Ended => GESTURE_PHASE_ENDED,
        GesturePhase::Cancelled => GESTURE_PHASE_CANCELLED,
    };
    let motion_val = match axis {
        SwipeAxis::Horizontal => GESTURE_MOTION_HORIZONTAL,
        SwipeAxis::Vertical => GESTURE_MOTION_VERTICAL,
    };

    unsafe {
        // Paired DockSwipe event structure used by macOS Dock / Mac Mouse Fix:
        // Event 1: outer gesture envelope (`type = 29`, `field 110 = 23`, `phase`, `progress`, `motion`).
        // Event 2: companion gesture notification (`type = 29`, `field 55 = 29`, `field 132 = phase`).
        let ev1 = CGEventCreate(std::ptr::null()) as *mut c_void;
        if ev1.is_null() {
            return Err(DriverError::Platform("CGEventCreate(dock_swipe) failed".into()));
        }
        CGEventSetType(ev1, CG_EVENT_TYPE_GESTURE);
        CGEventSetIntegerValueField(ev1, GESTURE_FIELD_HID_TYPE, IOHID_EVENT_TYPE_DOCK_SWIPE);
        CGEventSetIntegerValueField(ev1, GESTURE_FIELD_PHASE, phase_val);
        CGEventSetIntegerValueField(ev1, GESTURE_FIELD_MOTION, motion_val);
        CGEventSetDoubleValueField(ev1, GESTURE_FIELD_PROGRESS, progress as f64);
        CGEventSetDoubleValueField(ev1, 124, delta as f64);
        CGEventSetIntegerValueField(
            ev1,
            EventField::EVENT_SOURCE_USER_DATA,
            RIMLESS_MAGIC_TAG as i64,
        );

        let ev2 = CGEventCreate(std::ptr::null()) as *mut c_void;
        if !ev2.is_null() {
            CGEventSetType(ev2, CG_EVENT_TYPE_GESTURE);
            CGEventSetIntegerValueField(ev2, 55, CG_EVENT_TYPE_GESTURE as i64);
            CGEventSetIntegerValueField(ev2, GESTURE_FIELD_PHASE, phase_val);
            CGEventSetIntegerValueField(
                ev2,
                EventField::EVENT_SOURCE_USER_DATA,
                RIMLESS_MAGIC_TAG as i64,
            );
            CGEventPost(CGEventTapLocation::HID, ev2);
            CFRelease(ev2 as *const c_void);
        }

        CGEventPost(CGEventTapLocation::HID, ev1);
        CFRelease(ev1 as *const c_void);
    }
    Ok(())
}

/// Stateful detector converting macOS `CGEventType = 29` (`DockSwipe`) streams into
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

    /// Reads internal gesture fields from a `CGEventType = 29` event and feeds [`Self::feed_fields`].
    pub unsafe fn on_cg_gesture(&mut self, raw_event: *const c_void) -> Option<TrackpadGesture> {
        if raw_event.is_null() {
            return None;
        }
        let hid_type = CGEventGetIntegerValueField(raw_event, GESTURE_FIELD_HID_TYPE);
        let phase = CGEventGetIntegerValueField(raw_event, GESTURE_FIELD_PHASE);
        let motion = CGEventGetIntegerValueField(raw_event, GESTURE_FIELD_MOTION);
        let progress = CGEventGetDoubleValueField(raw_event, GESTURE_FIELD_PROGRESS);
        tracing::trace!(hid_type, phase, motion, progress, "macOS gesture event");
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
        GESTURE_MOTION_HORIZONTAL => Some(if accum >= 0.0 {
            SwipeDirection::Right
        } else {
            SwipeDirection::Left
        }),
        GESTURE_MOTION_VERTICAL => Some(if accum >= 0.0 {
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
    fn dock_swipe_detector_emits_once_per_three_finger_swipe() {
        let mut det = DockSwipeDetector::new();

        // Horizontal swipe right (Spaces switch)
        assert_eq!(det.feed_fields(23, 1, 1, 0.02), None);
        assert_eq!(det.feed_fields(23, 2, 1, 0.08), None);
        assert_eq!(
            det.feed_fields(23, 2, 1, 0.08),
            Some(TrackpadGesture::DockSwipe {
                direction: SwipeDirection::Right
            })
        );
        // Further changed/ended packets in the same gesture must not double-fire.
        assert_eq!(det.feed_fields(23, 2, 1, 0.15), None);
        assert_eq!(det.feed_fields(23, 4, 1, 0.0), None);

        // Vertical swipe up (Mission Control) finishing just past end threshold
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
        assert_eq!(det.feed_fields(8, 2, 1, 0.5), None); // Zoom, not DockSwipe
        assert_eq!(det.feed_fields(23, 1, 2, -0.05), None);
        assert_eq!(det.feed_fields(23, 8, 2, 0.0), None); // Cancelled
        assert_eq!(det.feed_fields(23, 4, 2, 0.0), None);
    }
}
