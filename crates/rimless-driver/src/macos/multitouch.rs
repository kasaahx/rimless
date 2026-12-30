use std::ffi::{c_char, c_int, c_void};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use crossbeam_channel::Sender;
use rimless_proto::{GesturePhase, SwipeAxis, SwipeDirection, TrackpadGesture};
use tracing::{debug, warn};

use crate::safety::monotonic_now_ms;
use crate::{DriverError, Result};

const RTLD_LAZY: c_int = 0x1;
const MT_TOUCH_STATE_TOUCHING: i32 = 4;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
struct MtPoint {
    x: f32,
    y: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
struct MtVector {
    position: MtPoint,
    velocity: MtPoint,
}

/// Apple `MultitouchSupport.framework` contact frame entry (96 bytes on 64-bit macOS).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct MtFinger {
    frame: i32,
    timestamp: f64,
    identifier: i32,
    state: i32,
    foo3: i32,
    foo4: i32,
    normalized: MtVector,
    size: f32,
    zero1: i32,
    angle: f32,
    major_axis: f32,
    minor_axis: f32,
    mm: MtVector,
    zero2: [i32; 2],
    unk2: f32,
}

type MtContactCallback = unsafe extern "C" fn(
    device: *mut c_void,
    data: *const MtFinger,
    n_fingers: c_int,
    timestamp: f64,
    frame: c_int,
) -> c_int;

type MtDeviceCreateListFn = unsafe extern "C" fn() -> *const c_void;
type MtRegisterCallbackFn = unsafe extern "C" fn(*mut c_void, MtContactCallback);
type MtUnregisterCallbackFn = unsafe extern "C" fn(*mut c_void, MtContactCallback);
type MtDeviceStartFn = unsafe extern "C" fn(*mut c_void, c_int);
type MtDeviceStopFn = unsafe extern "C" fn(*mut c_void);

extern "C" {
    fn dlopen(filename: *const c_char, flag: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFArrayGetCount(the_array: *const c_void) -> isize;
    fn CFArrayGetValueAtIndex(the_array: *const c_void, idx: isize) -> *const c_void;
    fn CFStringCreateWithCString(
        alloc: *const c_void,
        s: *const c_char,
        encoding: u32,
    ) -> *const c_void;
    fn CFPreferencesGetAppBooleanValue(
        key: *const c_void,
        application_id: *const c_void,
        key_exists_and_has_valid_format: *mut bool,
    ) -> bool;
    fn CFRetain(cf: *const c_void) -> *const c_void;
    fn CFRelease(cf: *const c_void);
}

/// Checks macOS trackpad preferences to see if Accessibility "Three-Finger Drag" is enabled.
/// When enabled, Rimless automatically restricts multi-finger swipes to 4 fingers so native
/// 3-finger dragging never conflicts with Space / Mission Control switching.
pub fn detect_macos_three_finger_drag() -> bool {
    const UTF8: u32 = 0x0800_0100;
    const DOMAINS: [&std::ffi::CStr; 2] = [
        c"com.apple.AppleMultitouchTrackpad",
        c"com.apple.driver.AppleBluetoothMultitouch.trackpad",
    ];
    unsafe {
        let key =
            CFStringCreateWithCString(std::ptr::null(), c"TrackpadThreeFingerDrag".as_ptr(), UTF8);
        if key.is_null() {
            return false;
        }
        let mut enabled = false;
        for domain_c in DOMAINS {
            let domain = CFStringCreateWithCString(std::ptr::null(), domain_c.as_ptr(), UTF8);
            if domain.is_null() {
                continue;
            }
            let mut exists = false;
            let val = CFPreferencesGetAppBooleanValue(key, domain, &mut exists);
            CFRelease(domain);
            if exists && val {
                enabled = true;
                break;
            }
        }
        CFRelease(key);
        enabled
    }
}

struct MtApi {
    create_list: MtDeviceCreateListFn,
    register_cb: MtRegisterCallbackFn,
    unregister_cb: MtUnregisterCallbackFn,
    start: MtDeviceStartFn,
    stop: MtDeviceStopFn,
}

unsafe impl Send for MtApi {}
unsafe impl Sync for MtApi {}

fn load_mt_api() -> Option<&'static MtApi> {
    static API: OnceLock<Option<MtApi>> = OnceLock::new();
    API.get_or_init(|| unsafe {
        let handle = dlopen(
            c"/System/Library/PrivateFrameworks/MultitouchSupport.framework/MultitouchSupport"
                .as_ptr(),
            RTLD_LAZY,
        );
        if handle.is_null() {
            return None;
        }
        let load = |sym: &std::ffi::CStr| -> Option<*mut c_void> {
            let p = dlsym(handle, sym.as_ptr());
            if p.is_null() {
                None
            } else {
                Some(p)
            }
        };
        Some(MtApi {
            create_list: std::mem::transmute::<*mut c_void, MtDeviceCreateListFn>(load(
                c"MTDeviceCreateList",
            )?),
            register_cb: std::mem::transmute::<*mut c_void, MtRegisterCallbackFn>(load(
                c"MTRegisterContactFrameCallback",
            )?),
            unregister_cb: std::mem::transmute::<*mut c_void, MtUnregisterCallbackFn>(load(
                c"MTUnregisterContactFrameCallback",
            )?),
            start: std::mem::transmute::<*mut c_void, MtDeviceStartFn>(load(c"MTDeviceStart")?),
            stop: std::mem::transmute::<*mut c_void, MtDeviceStopFn>(load(c"MTDeviceStop")?),
        })
    })
    .as_ref()
}

/// Output mode for [`ThreeFingerSwipeEngine`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MultitouchOutputMode {
    /// Emit one discrete [`TrackpadGesture::DockSwipe`] per 3-finger swipe (`Ctrl + Arrow`).
    DiscreteShortcut,
    /// Emit continuous real-time [`TrackpadGesture::DockSwipeProgress`] frames (`DockSwipe` animation).
    ContinuousDockSwipe,
}

/// Pure, deterministic multi-finger trackpad recognizer supporting:
/// - 3- or 4-finger horizontal/vertical swipes (Spaces, Mission Control, App Exposé)
/// - 4- or 5-finger pinch/spread (Launchpad, Show Desktop)
/// - 2-finger smooth pinch-to-zoom (`MagnifyPhased`)
/// - 2-finger smooth rotation (`Rotate`)
/// - 2-finger double-tap smart zoom (`SmartMagnify`)
/// - 2-finger right-edge swipe left (`NotificationCenter`)
#[derive(Debug)]
pub struct ThreeFingerSwipeEngine {
    mode: MultitouchOutputMode,
    /// When `true`, macOS Accessibility "Three-Finger Drag" is enabled on this host, so
    /// multi-finger swipes require 4 fingers and 3-finger drags pass through untouched.
    three_finger_drag_enabled: bool,
    active: bool,
    active_fingers: usize,
    emitted_began: bool,
    fired_discrete: bool,
    axis: Option<SwipeAxis>,
    miss_frames: u8,
    start_x: f32,
    start_y: f32,
    start_radius: f32,
    smooth_x: f32,
    smooth_y: f32,
    smooth_radius: f32,
    last_sent_x: f32,
    last_sent_y: f32,
    last_sent_radius: f32,
    last_emit_ms: u64,
    total_x: f32,
    total_y: f32,
    total_radius: f32,
    /// Un-damped raw travel & smoothed instantaneous velocity (normalized units/sec) so fast
    /// light flicks commit cleanly just like native macOS instead of getting clipped by EMA lag.
    raw_prev_x: f32,
    raw_prev_y: f32,
    raw_prev_radius: f32,
    raw_prev_ms: u64,
    raw_total_x: f32,
    raw_total_y: f32,
    raw_total_radius: f32,
    vel_x: f32,
    vel_y: f32,
    vel_radius: f32,
    /// Early single-finger right-edge entry `(x, ts_ms)` preserved when two fingers slide in
    /// staggered from the metal bezel so Notification Center triggers without extra travel.
    edge1_start: Option<(f32, u64)>,
    /// Two-finger right-edge swipe state (for Notification Center).
    edge2_active: bool,
    edge2_fired: bool,
    edge2_start_x: f32,
    edge2_start_y: f32,
    /// Two-finger pinch-to-zoom & rotation state (strictly discriminated from parallel scroll).
    two_active: bool,
    pinch_locked: bool,
    rotate_locked: bool,
    pinch_start_dist: f32,
    pinch_last_sent_dist: f32,
    two_start_cx: f32,
    two_start_cy: f32,
    two_last_emit_ms: u64,
    rotate_prev_angle_deg: f32,
    rotate_total_deg: f32,
    rotate_last_sent_deg: f32,
    /// Unified staggered-tap recognizer (`0 -> ... -> peak -> ... -> 0`) for 2-finger double-tap
    /// Smart Zoom and 3-finger single-tap Look Up on real 120Hz trackpads where fingers land and
    /// lift on different frames.
    tap_active: bool,
    tap_down_ms: u64,
    tap_peak_fingers: usize,
    tap_start_cx: f32,
    tap_start_cy: f32,
    tap_invalid: bool,
    last_tap2_up_ms: Option<u64>,
}

impl ThreeFingerSwipeEngine {
    /// Minimum centroid travel (fraction of trackpad) to lock axis and begin a swipe.
    const BEGIN_THRESHOLD: f32 = 0.018;
    /// Cumulative travel required to trigger a discrete 3/4-finger switch mid-swipe.
    const DISCRETE_TRIGGER: f32 = 0.085;
    /// Minimum travel on slow finger lift to commit a swipe rather than cancel it.
    const COMMIT_ON_END: f32 = 0.060;
    /// Lighter travel + release velocity (normalized units/sec) to commit a fast native-feel flick.
    const FLICK_MIN_TRAVEL: f32 = 0.036;
    const FLICK_MIN_VELOCITY: f32 = 0.45;
    /// Gain mapping trackpad travel (`~0.33`) to full DockSwipe progress (`1.0`).
    const DOCK_PROGRESS_GAIN: f32 = 3.0;
    /// Four/five-finger pinch/spread thresholds and gain (mean radius from centroid).
    const PINCH4_BEGIN_THRESHOLD: f32 = 0.015;
    const PINCH4_DISCRETE_TRIGGER: f32 = 0.048;
    const PINCH4_COMMIT_ON_END: f32 = 0.032;
    const PINCH4_FLICK_MIN_TRAVEL: f32 = 0.020;
    const PINCH4_FLICK_MIN_VELOCITY: f32 = 0.28;
    const PINCH4_PROGRESS_GAIN: f32 = 5.0;
    /// EMA smoothing factor (`0.68` filters 120Hz micro-jitter while keeping fast flicks crisp).
    const SMOOTH_ALPHA: f32 = 0.68;
    /// Number of consecutive non-multi-finger frames tolerated before ending an active swipe
    /// (prevents a 1-frame pressure dip from aborting & restarting Dock animation mid-swipe).
    const LIFT_DEBOUNCE_FRAMES: u8 = 3;
    /// Minimum milliseconds between consecutive `Changed` frames (~100Hz responsive pacing).
    const CHANGED_PACING_MS: u64 = 10;
    /// Right-edge zone where a 2-finger left swipe triggers Notification Center:
    /// requires one finger truly on the right rim (`>= 0.92`) and centroid near the edge (`>= 0.85`)
    /// so normal horizontal two-finger swipes never accidentally open Notification Center.
    const RIGHT_EDGE_RIM_X: f32 = 0.92;
    const RIGHT_EDGE_CENTROID_X: f32 = 0.85;
    const RIGHT_EDGE_SWIPE_DX: f32 = -0.070;
    const RIGHT_EDGE_STAGGER_WINDOW_MS: u64 = 90;
    /// Two-finger pinch lock threshold (normalized finger distance delta) and native zoom gain.
    const PINCH_LOCK_DELTA: f32 = 0.024;
    const PINCH_ZOOM_GAIN: f32 = 2.8;
    /// Two-finger rotation lock threshold, gain, and minimum step per emitted frame.
    const ROTATE_LOCK_DEG: f32 = 4.5;
    const ROTATE_STEP_DEG: f32 = 0.4;
    const ROTATE_GAIN: f32 = 1.4;
    /// Unified staggered-tap timing and drift bounds.
    const TAP_MAX_DURATION_MS: u64 = 280;
    const TAP2_DOUBLE_WINDOW_MS: u64 = 400;
    const TAP_MAX_DRIFT: f32 = 0.04;

    pub fn new(mode: MultitouchOutputMode) -> Self {
        Self {
            mode,
            three_finger_drag_enabled: false,
            active: false,
            active_fingers: 0,
            emitted_began: false,
            fired_discrete: false,
            axis: None,
            miss_frames: 0,
            start_x: 0.0,
            start_y: 0.0,
            start_radius: 0.0,
            smooth_x: 0.0,
            smooth_y: 0.0,
            smooth_radius: 0.0,
            last_sent_x: 0.0,
            last_sent_y: 0.0,
            last_sent_radius: 0.0,
            last_emit_ms: 0,
            total_x: 0.0,
            total_y: 0.0,
            total_radius: 0.0,
            raw_prev_x: 0.0,
            raw_prev_y: 0.0,
            raw_prev_radius: 0.0,
            raw_prev_ms: 0,
            raw_total_x: 0.0,
            raw_total_y: 0.0,
            raw_total_radius: 0.0,
            vel_x: 0.0,
            vel_y: 0.0,
            vel_radius: 0.0,
            edge1_start: None,
            edge2_active: false,
            edge2_fired: false,
            edge2_start_x: 0.0,
            edge2_start_y: 0.0,
            two_active: false,
            pinch_locked: false,
            rotate_locked: false,
            pinch_start_dist: 0.0,
            pinch_last_sent_dist: 0.0,
            two_start_cx: 0.0,
            two_start_cy: 0.0,
            two_last_emit_ms: 0,
            rotate_prev_angle_deg: 0.0,
            rotate_total_deg: 0.0,
            rotate_last_sent_deg: 0.0,
            tap_active: false,
            tap_down_ms: 0,
            tap_peak_fingers: 0,
            tap_start_cx: 0.0,
            tap_start_cy: 0.0,
            tap_invalid: false,
            last_tap2_up_ms: None,
        }
    }

    pub fn with_three_finger_drag(mut self, enabled: bool) -> Self {
        self.three_finger_drag_enabled = enabled;
        self
    }

    pub fn set_three_finger_drag(&mut self, enabled: bool) {
        self.three_finger_drag_enabled = enabled;
    }

    pub fn is_active(&self) -> bool {
        self.active || self.pinch_locked || self.rotate_locked
    }

    fn finish_two_finger(&mut self, out: &mut Vec<TrackpadGesture>) {
        if self.pinch_locked {
            out.push(TrackpadGesture::MagnifyPhased {
                phase: GesturePhase::Ended,
                delta: 0.0,
            });
        }
        if self.rotate_locked {
            out.push(TrackpadGesture::Rotate {
                phase: GesturePhase::Ended,
                degrees: 0.0,
            });
        }
        self.edge2_active = false;
        self.edge2_fired = false;
        self.two_active = false;
        self.pinch_locked = false;
        self.rotate_locked = false;
    }

    fn update_tap_tracker(
        &mut self,
        touching_points: &[(f32, f32)],
        now_ms: u64,
        out: &mut Vec<TrackpadGesture>,
    ) {
        let n = touching_points.len();
        if n > 0 {
            let inv_n = 1.0 / n as f32;
            let cx = touching_points.iter().map(|p| p.0).sum::<f32>() * inv_n;
            let cy = touching_points.iter().map(|p| p.1).sum::<f32>() * inv_n;
            if !self.tap_active {
                self.tap_active = true;
                self.tap_down_ms = now_ms;
                self.tap_peak_fingers = n;
                self.tap_start_cx = cx;
                self.tap_start_cy = cy;
                self.tap_invalid = false;
            } else if n > self.tap_peak_fingers {
                // Re-anchor centroid when additional fingers land on staggered frames (`1 -> 2 -> 3`).
                self.tap_peak_fingers = n;
                self.tap_start_cx = cx;
                self.tap_start_cy = cy;
            } else if n == self.tap_peak_fingers
                && (cx - self.tap_start_cx).hypot(cy - self.tap_start_cy) > Self::TAP_MAX_DRIFT
            {
                self.tap_invalid = true;
            }
            if self.axis.is_some() || self.pinch_locked || self.rotate_locked || self.edge2_fired {
                self.tap_invalid = true;
            }
        } else if self.tap_active {
            let quick = now_ms.saturating_sub(self.tap_down_ms) <= Self::TAP_MAX_DURATION_MS;
            if !self.tap_invalid && quick {
                match self.tap_peak_fingers {
                    3 => {
                        self.last_tap2_up_ms = None;
                        out.push(TrackpadGesture::LookUp);
                    }
                    2 => {
                        if let Some(prev_up) = self.last_tap2_up_ms {
                            if now_ms.saturating_sub(prev_up) <= Self::TAP2_DOUBLE_WINDOW_MS {
                                self.last_tap2_up_ms = None;
                                out.push(TrackpadGesture::SmartMagnify);
                            } else {
                                self.last_tap2_up_ms = Some(now_ms);
                            }
                        } else {
                            self.last_tap2_up_ms = Some(now_ms);
                        }
                    }
                    _ => {
                        self.last_tap2_up_ms = None;
                    }
                }
            } else {
                self.last_tap2_up_ms = None;
            }
            self.tap_active = false;
            self.tap_peak_fingers = 0;
            self.tap_invalid = false;
        }
    }

    pub fn cancel_active_swipe(&mut self) -> Option<TrackpadGesture> {
        let cancelled =
            if self.mode == MultitouchOutputMode::ContinuousDockSwipe && self.emitted_began {
                self.axis.map(|axis| TrackpadGesture::DockSwipeProgress {
                    axis,
                    phase: GesturePhase::Cancelled,
                    delta: 0.0,
                    progress: 0.0,
                })
            } else {
                None
            };
        self.active = false;
        self.active_fingers = 0;
        self.emitted_began = false;
        self.fired_discrete = false;
        self.axis = None;
        self.miss_frames = 0;
        cancelled
    }

    pub fn set_output_mode(&mut self, mode: MultitouchOutputMode) -> Option<TrackpadGesture> {
        if self.mode == mode {
            return None;
        }
        let cancelled = self.cancel_active_swipe();
        self.mode = mode;
        cancelled
    }

    /// Feeds one contact frame of hardware-identified `(finger_id, x, y)` tuples, sorting by
    /// stable finger ID first (matching the live `MultitouchSupport` callback path) before
    /// delegating to [`Self::feed_frame`].
    pub fn feed_identified_contacts(
        &mut self,
        contacts: &[(i32, f32, f32)],
        now_ms: u64,
        out: &mut Vec<TrackpadGesture>,
    ) {
        let count = contacts.len().min(16);
        let mut keyed = [(0i32, 0.0f32, 0.0f32); 16];
        keyed[..count].copy_from_slice(&contacts[..count]);
        keyed[..count].sort_unstable_by_key(|k| k.0);
        let mut points = [(0.0f32, 0.0f32); 16];
        for i in 0..count {
            points[i] = (keyed[i].1, keyed[i].2);
        }
        self.feed_frame(&points[..count], now_ms, out);
    }

    /// Feeds one contact frame of currently touching normalized `(x, y)` finger positions.
    pub fn feed_frame(
        &mut self,
        touching_points: &[(f32, f32)],
        now_ms: u64,
        out: &mut Vec<TrackpadGesture>,
    ) {
        self.update_tap_tracker(touching_points, now_ms, out);

        // Preserve early single-finger entry from the right metal bezel (`1 -> 2` fingers)
        // so Notification Center triggers without requiring extra post-landing travel.
        if touching_points.len() == 1 && !self.active && !self.two_active {
            let x0 = touching_points[0].0;
            if x0 >= Self::RIGHT_EDGE_RIM_X {
                match self.edge1_start {
                    Some((prev_x, ts))
                        if now_ms.saturating_sub(ts) <= Self::RIGHT_EDGE_STAGGER_WINDOW_MS =>
                    {
                        if x0 > prev_x {
                            self.edge1_start = Some((x0, now_ms));
                        }
                    }
                    _ => {
                        self.edge1_start = Some((x0, now_ms));
                    }
                }
            }
        } else if touching_points.len() != 2 {
            self.edge1_start = None;
        }

        // Two-finger gestures: right-edge Notification Center, smooth pinch zoom, and rotation.
        if !self.active && touching_points.len() == 2 {
            let p0 = touching_points[0];
            let p1 = touching_points[1];
            let cx = (p0.0 + p1.0) * 0.5;
            let cy = (p0.1 + p1.1) * 0.5;
            let dist = (p1.0 - p0.0).hypot(p1.1 - p0.1);
            let angle_deg = (p1.1 - p0.1).atan2(p1.0 - p0.0).to_degrees();

            // 1. Right-edge Notification Center swipe
            if !self.edge2_active && !self.pinch_locked && !self.rotate_locked {
                let early_x = self
                    .edge1_start
                    .take()
                    .filter(|(_, ts)| {
                        now_ms.saturating_sub(*ts) <= Self::RIGHT_EDGE_STAGGER_WINDOW_MS
                    })
                    .map(|(x, _)| x);
                if p0.0.max(p1.0) >= Self::RIGHT_EDGE_RIM_X && cx >= Self::RIGHT_EDGE_CENTROID_X {
                    self.edge2_active = true;
                    self.edge2_fired = false;
                    self.edge2_start_x = early_x.map_or(cx, |ex| cx.max(ex));
                    self.edge2_start_y = cy;
                }
            } else if self.edge2_active && !self.edge2_fired {
                let dx = cx - self.edge2_start_x;
                let dy = cy - self.edge2_start_y;
                if dx <= Self::RIGHT_EDGE_SWIPE_DX && dx.abs() > dy.abs() * 1.5 {
                    self.edge2_fired = true;
                    self.tap_invalid = true;
                    out.push(TrackpadGesture::NotificationCenter);
                    return;
                }
            }

            if !self.two_active {
                self.two_active = true;
                self.pinch_locked = false;
                self.rotate_locked = false;
                self.pinch_start_dist = dist;
                self.pinch_last_sent_dist = dist;
                self.two_start_cx = cx;
                self.two_start_cy = cy;
                self.two_last_emit_ms = now_ms;
                self.rotate_prev_angle_deg = angle_deg;
                self.rotate_total_deg = 0.0;
                self.rotate_last_sent_deg = 0.0;
                return;
            }

            let dist_change = dist - self.pinch_start_dist;
            let centroid_move = (cx - self.two_start_cx).hypot(cy - self.two_start_cy);

            // Unwrap incremental two-finger angle delta across +-180 deg.
            let mut d_angle = angle_deg - self.rotate_prev_angle_deg;
            while d_angle > 180.0 {
                d_angle -= 360.0;
            }
            while d_angle < -180.0 {
                d_angle += 360.0;
            }
            self.rotate_prev_angle_deg = angle_deg;
            self.rotate_total_deg += d_angle;

            if !self.edge2_active {
                // 2. Smooth two-finger pinch-to-zoom (discriminated from parallel 2-finger scroll)
                if !self.pinch_locked
                    && !self.rotate_locked
                    && dist_change.abs() >= Self::PINCH_LOCK_DELTA
                    && dist_change.abs() > centroid_move * 1.2
                {
                    self.pinch_locked = true;
                    self.tap_invalid = true;
                    self.two_last_emit_ms = now_ms;
                    out.push(TrackpadGesture::MagnifyPhased {
                        phase: GesturePhase::Began,
                        delta: 0.0,
                    });
                    let step = dist - self.pinch_last_sent_dist;
                    self.pinch_last_sent_dist = dist;
                    out.push(TrackpadGesture::MagnifyPhased {
                        phase: GesturePhase::Changed,
                        delta: step * Self::PINCH_ZOOM_GAIN,
                    });
                    return;
                }
                if self.pinch_locked {
                    let step = dist - self.pinch_last_sent_dist;
                    if step.abs() >= 0.004
                        && now_ms.saturating_sub(self.two_last_emit_ms) >= Self::CHANGED_PACING_MS
                    {
                        self.pinch_last_sent_dist = dist;
                        self.two_last_emit_ms = now_ms;
                        out.push(TrackpadGesture::MagnifyPhased {
                            phase: GesturePhase::Changed,
                            delta: step * Self::PINCH_ZOOM_GAIN,
                        });
                    }
                    return;
                }

                // 3. Smooth two-finger rotation (discriminated from scroll & pinch)
                if !self.rotate_locked
                    && !self.pinch_locked
                    && self.rotate_total_deg.abs() >= Self::ROTATE_LOCK_DEG
                    && centroid_move < 0.045
                    && dist_change.abs() < 0.06
                {
                    self.rotate_locked = true;
                    self.tap_invalid = true;
                    self.two_last_emit_ms = now_ms;
                    self.rotate_last_sent_deg = self.rotate_total_deg;
                    out.push(TrackpadGesture::Rotate {
                        phase: GesturePhase::Began,
                        degrees: 0.0,
                    });
                    out.push(TrackpadGesture::Rotate {
                        phase: GesturePhase::Changed,
                        degrees: self.rotate_total_deg * Self::ROTATE_GAIN,
                    });
                    return;
                }
                if self.rotate_locked {
                    let step = self.rotate_total_deg - self.rotate_last_sent_deg;
                    if step.abs() >= Self::ROTATE_STEP_DEG
                        && now_ms.saturating_sub(self.two_last_emit_ms) >= Self::CHANGED_PACING_MS
                    {
                        self.rotate_last_sent_deg = self.rotate_total_deg;
                        self.two_last_emit_ms = now_ms;
                        out.push(TrackpadGesture::Rotate {
                            phase: GesturePhase::Changed,
                            degrees: step * Self::ROTATE_GAIN,
                        });
                    }
                }
            }
            return;
        } else if self.two_active || self.edge2_active {
            self.finish_two_finger(out);
        }

        let n = touching_points.len();
        let min_multi_fingers = if self.three_finger_drag_enabled { 4 } else { 3 };
        if !(min_multi_fingers..=5).contains(&n) {
            if self.active {
                // If all fingers lifted (0 touching), finish immediately; if 1-2 fingers
                // momentarily register during a fast swipe, wait LIFT_DEBOUNCE_FRAMES first.
                if touching_points.is_empty() {
                    self.finish_swipe(out);
                } else {
                    self.miss_frames = self.miss_frames.saturating_add(1);
                    if self.miss_frames >= Self::LIFT_DEBOUNCE_FRAMES {
                        self.finish_swipe(out);
                    }
                }
            }
            return;
        }

        self.miss_frames = 0;
        let inv_n = 1.0 / n as f32;
        let raw_cx = touching_points.iter().map(|p| p.0).sum::<f32>() * inv_n;
        let raw_cy = touching_points.iter().map(|p| p.1).sum::<f32>() * inv_n;
        let raw_radius = touching_points
            .iter()
            .map(|p| (p.0 - raw_cx).hypot(p.1 - raw_cy))
            .sum::<f32>()
            * inv_n;

        if !self.active || (self.axis.is_none() && n > self.active_fingers) {
            // Re-anchor baseline when entering multi-finger touch or when a 4th/5th finger lands
            // before an axis locks so staggered `3 -> 4 -> 5` Show Desktop spreads measure cleanly.
            self.active = true;
            self.active_fingers = n;
            self.emitted_began = false;
            self.fired_discrete = false;
            self.axis = None;
            self.start_x = raw_cx;
            self.start_y = raw_cy;
            self.start_radius = raw_radius;
            self.smooth_x = raw_cx;
            self.smooth_y = raw_cy;
            self.smooth_radius = raw_radius;
            self.last_sent_x = raw_cx;
            self.last_sent_y = raw_cy;
            self.last_sent_radius = raw_radius;
            self.last_emit_ms = now_ms;
            self.total_x = 0.0;
            self.total_y = 0.0;
            self.total_radius = 0.0;
            self.raw_prev_x = raw_cx;
            self.raw_prev_y = raw_cy;
            self.raw_prev_radius = raw_radius;
            self.raw_prev_ms = now_ms;
            self.raw_total_x = 0.0;
            self.raw_total_y = 0.0;
            self.raw_total_radius = 0.0;
            self.vel_x = 0.0;
            self.vel_y = 0.0;
            self.vel_radius = 0.0;
            return;
        }

        // Track un-damped raw travel & instantaneous velocity (units/sec) for fast-flick commits.
        let dt_ms = now_ms.saturating_sub(self.raw_prev_ms);
        if (1..=80).contains(&dt_ms) {
            let inv_dt = 1000.0 / dt_ms as f32;
            let inst_vx = (raw_cx - self.raw_prev_x) * inv_dt;
            let inst_vy = (raw_cy - self.raw_prev_y) * inv_dt;
            let inst_vr = (raw_radius - self.raw_prev_radius) * inv_dt;
            self.vel_x = 0.6 * inst_vx + 0.4 * self.vel_x;
            self.vel_y = 0.6 * inst_vy + 0.4 * self.vel_y;
            self.vel_radius = 0.6 * inst_vr + 0.4 * self.vel_radius;
        } else if dt_ms > 80 {
            self.vel_x = 0.0;
            self.vel_y = 0.0;
            self.vel_radius = 0.0;
        }
        self.raw_prev_x = raw_cx;
        self.raw_prev_y = raw_cy;
        self.raw_prev_radius = raw_radius;
        self.raw_prev_ms = now_ms;
        self.raw_total_x = raw_cx - self.start_x;
        self.raw_total_y = raw_cy - self.start_y;
        self.raw_total_radius = raw_radius - self.start_radius;

        // Smooth raw centroid & radius to eliminate contact-ellipse micro-jitter.
        self.smooth_x = Self::SMOOTH_ALPHA * raw_cx + (1.0 - Self::SMOOTH_ALPHA) * self.smooth_x;
        self.smooth_y = Self::SMOOTH_ALPHA * raw_cy + (1.0 - Self::SMOOTH_ALPHA) * self.smooth_y;
        self.smooth_radius =
            Self::SMOOTH_ALPHA * raw_radius + (1.0 - Self::SMOOTH_ALPHA) * self.smooth_radius;
        self.total_x = self.smooth_x - self.start_x;
        self.total_y = self.smooth_y - self.start_y;
        self.total_radius = self.smooth_radius - self.start_radius;

        if self.axis.is_none() {
            let centroid_travel = self.total_x.abs().max(self.total_y.abs());
            let locked = if n >= 4
                && self.total_radius.abs() >= Self::PINCH4_BEGIN_THRESHOLD
                && (n == 5 || self.total_radius.abs() > centroid_travel * 0.85)
            {
                SwipeAxis::Pinch
            } else if n <= 4 && centroid_travel >= Self::BEGIN_THRESHOLD {
                if self.total_x.abs() >= self.total_y.abs() {
                    SwipeAxis::Horizontal
                } else {
                    SwipeAxis::Vertical
                }
            } else {
                return;
            };
            self.axis = Some(locked);
            self.tap_invalid = true;
            let (d0, p0) =
                self.axis_delta_and_progress(locked, self.total_x, self.total_y, self.total_radius);
            self.last_sent_x = self.smooth_x;
            self.last_sent_y = self.smooth_y;
            self.last_sent_radius = self.smooth_radius;
            self.last_emit_ms = now_ms;
            if self.mode == MultitouchOutputMode::ContinuousDockSwipe {
                self.emitted_began = true;
                // Emit non-zero initial progress on `Began` so macOS Dock immediately knows
                // whether a vertical swipe is Mission Control vs App Exposé and whether a
                // 4/5-finger pinch is Show Desktop vs Launchpad.
                out.push(TrackpadGesture::DockSwipeProgress {
                    axis: locked,
                    phase: GesturePhase::Began,
                    delta: d0,
                    progress: p0,
                });
            }
            return;
        }

        let axis = self.axis.expect("axis locked");
        match self.mode {
            MultitouchOutputMode::ContinuousDockSwipe => {
                if now_ms.saturating_sub(self.last_emit_ms) < Self::CHANGED_PACING_MS {
                    return;
                }
                let dx = self.smooth_x - self.last_sent_x;
                let dy = self.smooth_y - self.last_sent_y;
                let dr = self.smooth_radius - self.last_sent_radius;
                let (d, p) = self.axis_delta_and_progress(axis, dx, dy, dr);
                if d.abs() > 0.002 {
                    self.last_sent_x = self.smooth_x;
                    self.last_sent_y = self.smooth_y;
                    self.last_sent_radius = self.smooth_radius;
                    self.last_emit_ms = now_ms;
                    out.push(TrackpadGesture::DockSwipeProgress {
                        axis,
                        phase: GesturePhase::Changed,
                        delta: d,
                        progress: p,
                    });
                }
            }
            MultitouchOutputMode::DiscreteShortcut => match axis {
                SwipeAxis::Pinch => {
                    if !self.fired_discrete
                        && self.total_radius.abs() >= Self::PINCH4_DISCRETE_TRIGGER
                    {
                        self.fired_discrete = true;
                        out.push(if self.total_radius >= 0.0 {
                            TrackpadGesture::ShowDesktop
                        } else {
                            TrackpadGesture::Launchpad
                        });
                    }
                }
                SwipeAxis::Horizontal | SwipeAxis::Vertical => {
                    let travel = match axis {
                        SwipeAxis::Horizontal => self.total_x,
                        SwipeAxis::Vertical => self.total_y,
                        SwipeAxis::Pinch => unreachable!(),
                    };
                    if !self.fired_discrete && travel.abs() >= Self::DISCRETE_TRIGGER {
                        self.fired_discrete = true;
                        out.push(TrackpadGesture::DockSwipe {
                            direction: direction_from_travel(axis, travel),
                        });
                    }
                }
            },
        }
    }

    fn finish_swipe(&mut self, out: &mut Vec<TrackpadGesture>) {
        if let Some(axis) = self.axis {
            // Use un-damped raw travel + release velocity along the travel direction so quick
            // native-feel flicks commit reliably instead of getting clipped by EMA lag.
            let (travel, vel, commit_min, flick_min_travel, flick_min_vel) = match axis {
                SwipeAxis::Horizontal => (
                    self.raw_total_x,
                    self.vel_x,
                    Self::COMMIT_ON_END,
                    Self::FLICK_MIN_TRAVEL,
                    Self::FLICK_MIN_VELOCITY,
                ),
                SwipeAxis::Vertical => (
                    self.raw_total_y,
                    self.vel_y,
                    Self::COMMIT_ON_END,
                    Self::FLICK_MIN_TRAVEL,
                    Self::FLICK_MIN_VELOCITY,
                ),
                SwipeAxis::Pinch => (
                    self.raw_total_radius,
                    self.vel_radius,
                    Self::PINCH4_COMMIT_ON_END,
                    Self::PINCH4_FLICK_MIN_TRAVEL,
                    Self::PINCH4_FLICK_MIN_VELOCITY,
                ),
            };
            let vel_same_dir = if travel >= 0.0 { vel } else { -vel };
            let should_commit = travel.abs() >= commit_min
                || (travel.abs() >= flick_min_travel && vel_same_dir >= flick_min_vel);
            match self.mode {
                MultitouchOutputMode::ContinuousDockSwipe if self.emitted_began => {
                    let phase = if should_commit {
                        GesturePhase::Ended
                    } else {
                        GesturePhase::Cancelled
                    };
                    let dx = self.smooth_x - self.last_sent_x;
                    let dy = self.smooth_y - self.last_sent_y;
                    let dr = self.smooth_radius - self.last_sent_radius;
                    let (d, p) = self.axis_delta_and_progress(axis, dx, dy, dr);
                    out.push(TrackpadGesture::DockSwipeProgress {
                        axis,
                        phase,
                        delta: d,
                        progress: p,
                    });
                }
                MultitouchOutputMode::DiscreteShortcut if !self.fired_discrete && should_commit => {
                    if axis == SwipeAxis::Pinch {
                        out.push(if travel >= 0.0 {
                            TrackpadGesture::ShowDesktop
                        } else {
                            TrackpadGesture::Launchpad
                        });
                    } else {
                        out.push(TrackpadGesture::DockSwipe {
                            direction: direction_from_travel(axis, travel),
                        });
                    }
                }
                _ => {}
            }
        }
        self.active = false;
        self.active_fingers = 0;
        self.emitted_began = false;
        self.fired_discrete = false;
        self.miss_frames = 0;
        self.axis = None;
    }

    /// Maps normalized finger travel to macOS 26 DockSwipe delta & progress.
    ///
    /// Note: macOS 26 horizontal DockSwipe uses the opposite sign to raw normalized `x`
    /// (`total_x < 0` dragging left -> positive progress revealing the Space on the right).
    fn axis_delta_and_progress(&self, axis: SwipeAxis, dx: f32, dy: f32, dr: f32) -> (f32, f32) {
        match axis {
            SwipeAxis::Horizontal => (
                -dx * Self::DOCK_PROGRESS_GAIN,
                (-self.total_x * Self::DOCK_PROGRESS_GAIN).clamp(-1.0, 1.0),
            ),
            SwipeAxis::Vertical => (
                dy * Self::DOCK_PROGRESS_GAIN,
                (self.total_y * Self::DOCK_PROGRESS_GAIN).clamp(-1.0, 1.0),
            ),
            SwipeAxis::Pinch => (
                dr * Self::PINCH4_PROGRESS_GAIN,
                (self.total_radius * Self::PINCH4_PROGRESS_GAIN).clamp(-1.0, 1.0),
            ),
        }
    }
}

fn direction_from_travel(axis: SwipeAxis, travel: f32) -> SwipeDirection {
    match axis {
        SwipeAxis::Horizontal => {
            if travel >= 0.0 {
                SwipeDirection::Right
            } else {
                SwipeDirection::Left
            }
        }
        SwipeAxis::Vertical | SwipeAxis::Pinch => {
            if travel >= 0.0 {
                SwipeDirection::Up
            } else {
                SwipeDirection::Down
            }
        }
    }
}

/// Raw hardware contact frame captured from Apple `MultitouchSupport.framework`, used by the
/// trace recorder (`macos_record_trace`) to produce reproducible gesture regression fixtures.
#[derive(Debug, Clone)]
pub struct RawMultitouchFrame {
    pub timestamp_ms: u64,
    /// Touching contacts as `(hardware_finger_id, normalized_x, normalized_y)`.
    pub contacts: Vec<(i32, f32, f32)>,
}

struct GlobalMtState {
    tx: Sender<TrackpadGesture>,
    raw_tx: Option<Sender<RawMultitouchFrame>>,
    engine: ThreeFingerSwipeEngine,
    active_flag: Arc<AtomicBool>,
}

static GLOBAL_MT_STATE: OnceLock<Mutex<Option<GlobalMtState>>> = OnceLock::new();

fn mt_state_cell() -> &'static Mutex<Option<GlobalMtState>> {
    GLOBAL_MT_STATE.get_or_init(|| Mutex::new(None))
}

unsafe extern "C" fn mt_contact_callback(
    _device: *mut c_void,
    data: *const MtFinger,
    n_fingers: c_int,
    _timestamp: f64,
    _frame: c_int,
) -> c_int {
    if data.is_null() || !(0..=32).contains(&n_fingers) {
        return 0;
    }
    let slice = std::slice::from_raw_parts(data, n_fingers as usize);
    let mut keyed = [(0i32, 0.0f32, 0.0f32); 16];
    let mut count = 0usize;
    for finger in slice {
        if finger.state == MT_TOUCH_STATE_TOUCHING && count < keyed.len() {
            keyed[count] = (
                finger.identifier,
                finger.normalized.position.x,
                finger.normalized.position.y,
            );
            count += 1;
        }
    }

    let now_ms = monotonic_now_ms();
    if let Ok(mut guard) = mt_state_cell().lock() {
        if let Some(state) = guard.as_mut() {
            if let Some(ref raw_tx) = state.raw_tx {
                let _ = raw_tx.try_send(RawMultitouchFrame {
                    timestamp_ms: now_ms,
                    contacts: keyed[..count].to_vec(),
                });
            }
            let mut emitted = Vec::with_capacity(2);
            state
                .engine
                .feed_identified_contacts(&keyed[..count], now_ms, &mut emitted);
            state
                .active_flag
                .store(state.engine.is_active(), Ordering::Release);
            for g in emitted {
                let _ = state.tx.try_send(g);
            }
        }
    }
    0
}

/// Active handle to Apple `MultitouchSupport.framework` trackpad contact streams.
pub struct MultitouchHandle {
    devices: Vec<usize>,
    active_flag: Arc<AtomicBool>,
}

impl MultitouchHandle {
    /// Unregisters stale `MTDeviceRef` handles and re-attaches to all live Apple Multitouch
    /// devices (recovers callbacks silently dropped across macOS sleep/wake or Bluetooth
    /// Magic Trackpad reconnects).
    pub fn rebind_devices(&mut self) {
        let Some(api) = load_mt_api() else {
            return;
        };
        self.active_flag.store(false, Ordering::Release);
        if let Ok(mut guard) = mt_state_cell().lock() {
            if let Some(state) = guard.as_mut() {
                state
                    .engine
                    .set_three_finger_drag(detect_macos_three_finger_drag());
            }
        }
        self.unregister_all(api);
        self.devices = attach_current_mt_devices(api);
        debug!(
            count = self.devices.len(),
            "rebound MultitouchSupport trackpad devices"
        );
    }

    /// Cancels any in-flight continuous DockSwipe gesture and returns the `Cancelled`
    /// frame so the caller can deliver it to the exact peer that received `Began`.
    pub fn cancel_active_swipe(&self) -> Option<TrackpadGesture> {
        let mut guard = mt_state_cell().lock().ok()?;
        let state = guard.as_mut()?;
        let cancelled = state.engine.cancel_active_swipe();
        state
            .active_flag
            .store(state.engine.is_active(), Ordering::Release);
        cancelled
    }

    /// Switches between discrete shortcut detection and continuous DockSwipe streaming
    /// live without detaching Apple Multitouch hardware callbacks.
    ///
    /// Returns any `DockSwipeProgress::Cancelled` frame needed to abort an in-flight
    /// continuous swipe on the previous target peer.
    pub fn set_output_mode(&self, mode: MultitouchOutputMode) -> Option<TrackpadGesture> {
        let mut guard = mt_state_cell().lock().ok()?;
        let state = guard.as_mut()?;
        let cancelled = state.engine.set_output_mode(mode);
        state
            .active_flag
            .store(state.engine.is_active(), Ordering::Release);
        cancelled
    }

    fn unregister_all(&mut self, api: &MtApi) {
        for dev_raw in self.devices.drain(..) {
            let dev = dev_raw as *mut c_void;
            unsafe {
                (api.unregister_cb)(dev, mt_contact_callback);
                (api.stop)(dev);
                CFRelease(dev as *const c_void);
            }
        }
    }
}

impl Drop for MultitouchHandle {
    fn drop(&mut self) {
        self.active_flag.store(false, Ordering::Release);
        if let Ok(mut guard) = mt_state_cell().lock() {
            *guard = None;
        }
        if let Some(api) = load_mt_api() {
            self.unregister_all(api);
        }
        debug!("stopped MultitouchSupport trackpad gesture listener");
    }
}

fn attach_current_mt_devices(api: &MtApi) -> Vec<usize> {
    let mut devices = Vec::new();
    unsafe {
        let arr = (api.create_list)();
        if arr.is_null() {
            return devices;
        }
        let count = CFArrayGetCount(arr);
        for idx in 0..count {
            let dev = CFArrayGetValueAtIndex(arr, idx);
            if !dev.is_null() {
                CFRetain(dev);
                let dev_mut = dev as *mut c_void;
                (api.register_cb)(dev_mut, mt_contact_callback);
                (api.start)(dev_mut, 0);
                devices.push(dev_mut as usize);
            }
        }
        CFRelease(arr);
    }
    devices
}

/// Starts user-space multi-finger trackpad gesture detection via `MultitouchSupport.framework`.
pub fn start_multitouch_gestures(
    tx: Sender<TrackpadGesture>,
    mode: MultitouchOutputMode,
    active_flag: Arc<AtomicBool>,
) -> Result<MultitouchHandle> {
    start_multitouch_gestures_with_raw_tap(tx, None, mode, active_flag)
}

/// Starts user-space multi-finger trackpad gesture detection while also teeing raw hardware
/// contact frames (`identifier, x, y`) into `raw_tx` for deterministic trace recording.
pub fn start_multitouch_gestures_with_raw_tap(
    tx: Sender<TrackpadGesture>,
    raw_tx: Option<Sender<RawMultitouchFrame>>,
    mode: MultitouchOutputMode,
    active_flag: Arc<AtomicBool>,
) -> Result<MultitouchHandle> {
    let Some(api) = load_mt_api() else {
        return Err(DriverError::Platform(
            "MultitouchSupport.framework unavailable on this host".into(),
        ));
    };

    let three_finger_drag = detect_macos_three_finger_drag();
    if let Ok(mut guard) = mt_state_cell().lock() {
        *guard = Some(GlobalMtState {
            tx,
            raw_tx,
            engine: ThreeFingerSwipeEngine::new(mode).with_three_finger_drag(three_finger_drag),
            active_flag: Arc::clone(&active_flag),
        });
    }

    let devices = attach_current_mt_devices(api);

    if devices.is_empty() {
        warn!("no Apple Multitouch trackpad devices found");
    } else {
        debug!(
            count = devices.len(),
            ?mode,
            "MultitouchSupport 3-finger engine active"
        );
    }

    Ok(MultitouchHandle {
        devices,
        active_flag,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mt_finger_abi_size_matches_64bit_macos() {
        assert_eq!(std::mem::size_of::<MtFinger>(), 96);
    }

    #[test]
    fn discrete_mode_recognizes_three_finger_horizontal_and_vertical_swipes() {
        let mut eng = ThreeFingerSwipeEngine::new(MultitouchOutputMode::DiscreteShortcut);
        let mut out = Vec::new();

        // 3 fingers swipe LEFT (x decreases across smoothed frames)
        eng.feed_frame(&[(0.50, 0.50), (0.55, 0.50), (0.60, 0.50)], 10, &mut out);
        eng.feed_frame(&[(0.43, 0.50), (0.48, 0.50), (0.53, 0.50)], 25, &mut out);
        eng.feed_frame(&[(0.34, 0.50), (0.39, 0.50), (0.44, 0.50)], 40, &mut out);
        eng.feed_frame(&[(0.28, 0.50), (0.33, 0.50), (0.38, 0.50)], 55, &mut out);
        assert_eq!(
            out,
            vec![TrackpadGesture::DockSwipe {
                direction: SwipeDirection::Left
            }]
        );
        out.clear();
        eng.feed_frame(&[], 70, &mut out);
        assert!(out.is_empty());

        // 3 fingers swipe UP
        eng.feed_frame(&[(0.45, 0.30), (0.50, 0.30), (0.55, 0.30)], 100, &mut out);
        eng.feed_frame(&[(0.45, 0.36), (0.50, 0.36), (0.55, 0.36)], 115, &mut out);
        eng.feed_frame(&[(0.45, 0.44), (0.50, 0.44), (0.55, 0.44)], 130, &mut out);
        eng.feed_frame(&[], 145, &mut out);
        assert_eq!(
            out,
            vec![TrackpadGesture::DockSwipe {
                direction: SwipeDirection::Up
            }]
        );
    }

    #[test]
    fn continuous_mode_emits_smooth_began_changed_ended_with_debounce_and_macos26_sign() {
        let mut eng = ThreeFingerSwipeEngine::new(MultitouchOutputMode::ContinuousDockSwipe);
        let mut out = Vec::new();

        // Swipe LEFT (x decreases) -> on macOS 26 horizontal progress is positive!
        eng.feed_frame(&[(0.60, 0.50), (0.65, 0.50), (0.70, 0.50)], 100, &mut out);
        eng.feed_frame(&[(0.54, 0.50), (0.59, 0.50), (0.64, 0.50)], 115, &mut out);
        // Transient 1-frame finger pressure dip (only 2 fingers) MUST NOT abort gesture!
        eng.feed_frame(&[(0.52, 0.50), (0.57, 0.50)], 122, &mut out);
        eng.feed_frame(&[(0.45, 0.50), (0.50, 0.50), (0.55, 0.50)], 135, &mut out);
        eng.feed_frame(&[], 155, &mut out);

        assert_eq!(out.len(), 3);
        assert!(matches!(
            out[0],
            TrackpadGesture::DockSwipeProgress {
                axis: SwipeAxis::Horizontal,
                phase: GesturePhase::Began,
                progress,
                ..
            } if progress > 0.0
        ));
        assert!(matches!(
            out[1],
            TrackpadGesture::DockSwipeProgress {
                axis: SwipeAxis::Horizontal,
                phase: GesturePhase::Changed,
                progress,
                ..
            } if progress > 0.0
        ));
        assert!(matches!(
            out[2],
            TrackpadGesture::DockSwipeProgress {
                axis: SwipeAxis::Horizontal,
                phase: GesturePhase::Ended,
                progress,
                ..
            } if progress > 0.0
        ));
    }

    #[test]
    fn two_finger_right_edge_swipe_left_triggers_notification_center() {
        let mut eng = ThreeFingerSwipeEngine::new(MultitouchOutputMode::ContinuousDockSwipe);
        let mut out = Vec::new();

        // 2 fingers start truly on the right rim and swipe left deliberately
        eng.feed_frame(&[(0.91, 0.45), (0.95, 0.55)], 10, &mut out);
        eng.feed_frame(&[(0.87, 0.45), (0.91, 0.55)], 25, &mut out);
        assert!(out.is_empty());
        eng.feed_frame(&[(0.82, 0.45), (0.86, 0.55)], 40, &mut out);
        assert_eq!(out, vec![TrackpadGesture::NotificationCenter]);

        // Further movement in same swipe must not double-fire
        out.clear();
        eng.feed_frame(&[(0.70, 0.45), (0.74, 0.55)], 55, &mut out);
        assert!(out.is_empty());

        // Normal 2-finger horizontal swipe starting in the right quarter (not the rim)
        // must NOT trigger Notification Center.
        eng.feed_frame(&[], 70, &mut out);
        out.clear();
        eng.feed_frame(&[(0.78, 0.45), (0.86, 0.55)], 90, &mut out);
        eng.feed_frame(&[(0.68, 0.45), (0.76, 0.55)], 110, &mut out);
        eng.feed_frame(&[(0.58, 0.45), (0.66, 0.55)], 130, &mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn two_finger_pinch_zooms_while_parallel_scroll_does_not() {
        let mut eng = ThreeFingerSwipeEngine::new(MultitouchOutputMode::DiscreteShortcut);
        let mut out = Vec::new();

        // Parallel 2-finger scroll upward (distance stays constant ~0.10) must NOT emit Magnify.
        eng.feed_frame(&[(0.45, 0.30), (0.55, 0.30)], 10, &mut out);
        eng.feed_frame(&[(0.45, 0.45), (0.55, 0.45)], 25, &mut out);
        eng.feed_frame(&[(0.45, 0.60), (0.55, 0.60)], 40, &mut out);
        assert!(out.is_empty());
        eng.feed_frame(&[], 55, &mut out);
        assert!(out.is_empty());

        // Spread 2 fingers apart -> smooth MagnifyPhased (Began + Changed > 0)
        eng.feed_frame(&[(0.45, 0.50), (0.55, 0.50)], 100, &mut out);
        eng.feed_frame(&[(0.41, 0.50), (0.59, 0.50)], 115, &mut out);
        assert_eq!(out.len(), 2);
        assert!(matches!(
            out[0],
            TrackpadGesture::MagnifyPhased {
                phase: GesturePhase::Began,
                ..
            }
        ));
        assert!(matches!(
            out[1],
            TrackpadGesture::MagnifyPhased {
                phase: GesturePhase::Changed,
                delta
            } if delta > 0.0
        ));

        // Pinch 2 fingers back together -> Changed < 0, then lift -> Ended
        out.clear();
        eng.feed_frame(&[(0.45, 0.50), (0.55, 0.50)], 135, &mut out);
        eng.feed_frame(&[], 155, &mut out);
        assert_eq!(out.len(), 2);
        assert!(matches!(
            out[0],
            TrackpadGesture::MagnifyPhased {
                phase: GesturePhase::Changed,
                delta
            } if delta < 0.0
        ));
        assert!(matches!(
            out[1],
            TrackpadGesture::MagnifyPhased {
                phase: GesturePhase::Ended,
                ..
            }
        ));
    }

    #[test]
    fn two_finger_rotation_and_double_tap_smart_zoom() {
        let mut eng = ThreeFingerSwipeEngine::new(MultitouchOutputMode::ContinuousDockSwipe);
        let mut out = Vec::new();

        // Rotate two fingers ~25 degrees counter-clockwise around (0.5, 0.5)
        let r = 0.15_f32;
        for (i, deg) in [0.0_f32, 8.0, 18.0, 26.0].into_iter().enumerate() {
            let rad = deg.to_radians();
            let dx = r * rad.cos();
            let dy = r * rad.sin();
            eng.feed_frame(
                &[(0.5 - dx, 0.5 - dy), (0.5 + dx, 0.5 + dy)],
                100 + i as u64 * 15,
                &mut out,
            );
        }
        eng.feed_frame(&[], 175, &mut out);
        assert!(matches!(
            out.first(),
            Some(TrackpadGesture::Rotate {
                phase: GesturePhase::Began,
                ..
            })
        ));
        assert!(out.iter().any(|g| matches!(
            g,
            TrackpadGesture::Rotate {
                phase: GesturePhase::Changed,
                degrees
            } if *degrees > 0.0
        )));
        assert!(matches!(
            out.last(),
            Some(TrackpadGesture::Rotate {
                phase: GesturePhase::Ended,
                ..
            })
        ));

        // Two-finger double-tap with realistic staggered 120Hz landings/lifts (`0->1->2->1->0`)
        out.clear();
        eng.feed_frame(&[(0.45, 0.50)], 500, &mut out);
        eng.feed_frame(&[(0.45, 0.50), (0.55, 0.50)], 510, &mut out);
        eng.feed_frame(&[(0.45, 0.50)], 550, &mut out);
        eng.feed_frame(&[], 560, &mut out);
        assert!(out.is_empty());
        eng.feed_frame(&[(0.45, 0.50)], 630, &mut out);
        eng.feed_frame(&[(0.45, 0.50), (0.55, 0.50)], 640, &mut out);
        eng.feed_frame(&[(0.55, 0.50)], 690, &mut out);
        eng.feed_frame(&[], 700, &mut out);
        assert_eq!(out, vec![TrackpadGesture::SmartMagnify]);
    }

    #[test]
    fn four_finger_swipe_and_four_finger_pinch_spread_work() {
        // 4-finger parallel swipe right in discrete mode
        let mut discrete = ThreeFingerSwipeEngine::new(MultitouchOutputMode::DiscreteShortcut);
        let mut out = Vec::new();
        discrete.feed_frame(
            &[(0.30, 0.50), (0.35, 0.50), (0.40, 0.50), (0.45, 0.50)],
            10,
            &mut out,
        );
        discrete.feed_frame(
            &[(0.42, 0.50), (0.47, 0.50), (0.52, 0.50), (0.57, 0.50)],
            25,
            &mut out,
        );
        discrete.feed_frame(
            &[(0.52, 0.50), (0.57, 0.50), (0.62, 0.50), (0.67, 0.50)],
            40,
            &mut out,
        );
        discrete.feed_frame(&[], 55, &mut out);
        assert_eq!(
            out,
            vec![TrackpadGesture::DockSwipe {
                direction: SwipeDirection::Right
            }]
        );

        // 4-finger spread (Show Desktop) in continuous DockSwipe mode
        let mut cont = ThreeFingerSwipeEngine::new(MultitouchOutputMode::ContinuousDockSwipe);
        out.clear();
        cont.feed_frame(
            &[(0.45, 0.45), (0.55, 0.45), (0.45, 0.55), (0.55, 0.55)],
            100,
            &mut out,
        );
        cont.feed_frame(
            &[(0.39, 0.39), (0.61, 0.39), (0.39, 0.61), (0.61, 0.61)],
            115,
            &mut out,
        );
        cont.feed_frame(
            &[(0.33, 0.33), (0.67, 0.33), (0.33, 0.67), (0.67, 0.67)],
            135,
            &mut out,
        );
        cont.feed_frame(&[], 155, &mut out);
        assert!(matches!(
            out.first(),
            Some(TrackpadGesture::DockSwipeProgress {
                axis: SwipeAxis::Pinch,
                phase: GesturePhase::Began,
                ..
            })
        ));
        assert!(matches!(
            out.last(),
            Some(TrackpadGesture::DockSwipeProgress {
                axis: SwipeAxis::Pinch,
                phase: GesturePhase::Ended,
                progress,
                ..
            }) if *progress > 0.0
        ));

        // 4-finger pinch (Launchpad) in discrete mode
        out.clear();
        discrete.feed_frame(
            &[(0.32, 0.32), (0.68, 0.32), (0.32, 0.68), (0.68, 0.68)],
            200,
            &mut out,
        );
        discrete.feed_frame(
            &[(0.40, 0.40), (0.60, 0.40), (0.40, 0.60), (0.60, 0.60)],
            215,
            &mut out,
        );
        discrete.feed_frame(
            &[(0.46, 0.46), (0.54, 0.46), (0.46, 0.54), (0.54, 0.54)],
            230,
            &mut out,
        );
        discrete.feed_frame(&[], 245, &mut out);
        assert_eq!(out, vec![TrackpadGesture::Launchpad]);
    }

    #[test]
    fn three_finger_tap_triggers_lookup_and_three_finger_drag_defers_to_four_fingers() {
        // Stationary quick 3-finger tap with realistic staggered landings/lifts (`1->2->3->2->1->0`)
        let mut eng = ThreeFingerSwipeEngine::new(MultitouchOutputMode::ContinuousDockSwipe);
        let mut out = Vec::new();
        eng.feed_frame(&[(0.40, 0.50)], 100, &mut out);
        eng.feed_frame(&[(0.40, 0.50), (0.50, 0.50)], 110, &mut out);
        eng.feed_frame(&[(0.40, 0.50), (0.50, 0.50), (0.60, 0.50)], 120, &mut out);
        eng.feed_frame(
            &[(0.405, 0.50), (0.505, 0.50), (0.605, 0.50)],
            150,
            &mut out,
        );
        eng.feed_frame(&[(0.405, 0.50), (0.505, 0.50)], 165, &mut out);
        eng.feed_frame(&[(0.405, 0.50)], 175, &mut out);
        eng.feed_frame(&[], 185, &mut out);
        assert_eq!(out, vec![TrackpadGesture::LookUp]);

        // When macOS Three-Finger Drag is enabled, 3-finger swipes must NOT activate
        // (leaving 3-finger drag intact), while 4-finger swipes still work.
        let mut tfd = ThreeFingerSwipeEngine::new(MultitouchOutputMode::DiscreteShortcut)
            .with_three_finger_drag(true);
        out.clear();
        tfd.feed_frame(&[(0.50, 0.50), (0.55, 0.50), (0.60, 0.50)], 10, &mut out);
        tfd.feed_frame(&[(0.35, 0.50), (0.40, 0.50), (0.45, 0.50)], 30, &mut out);
        assert!(!tfd.is_active());
        tfd.feed_frame(&[], 60, &mut out);
        assert!(out.is_empty());

        tfd.feed_frame(
            &[(0.55, 0.50), (0.60, 0.50), (0.65, 0.50), (0.70, 0.50)],
            100,
            &mut out,
        );
        tfd.feed_frame(
            &[(0.40, 0.50), (0.45, 0.50), (0.50, 0.50), (0.55, 0.50)],
            120,
            &mut out,
        );
        tfd.feed_frame(&[], 150, &mut out);
        assert_eq!(
            out,
            vec![TrackpadGesture::DockSwipe {
                direction: SwipeDirection::Left
            }]
        );
    }
}
