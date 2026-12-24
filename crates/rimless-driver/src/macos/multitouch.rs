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
    fn CFRetain(cf: *const c_void) -> *const c_void;
    fn CFRelease(cf: *const c_void);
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

/// Pure, deterministic 3-finger trackpad swipe recognizer with EMA centroid smoothing,
/// 3-frame contact-dip debounce, and 12ms output pacing for butter-smooth DockSwipe animation.
#[derive(Debug)]
pub struct ThreeFingerSwipeEngine {
    mode: MultitouchOutputMode,
    active: bool,
    emitted_began: bool,
    fired_discrete: bool,
    axis: Option<SwipeAxis>,
    miss_frames: u8,
    start_x: f32,
    start_y: f32,
    smooth_x: f32,
    smooth_y: f32,
    last_sent_x: f32,
    last_sent_y: f32,
    last_emit_ms: u64,
    total_x: f32,
    total_y: f32,
    /// Two-finger right-edge swipe state (for Notification Center).
    edge2_active: bool,
    edge2_fired: bool,
    edge2_start_x: f32,
    edge2_start_y: f32,
    /// Two-finger pinch-to-zoom state (strictly discriminated from parallel 2-finger scrolling).
    pinch_active: bool,
    pinch_locked: bool,
    pinch_start_dist: f32,
    pinch_last_step_dist: f32,
    pinch_start_cx: f32,
    pinch_start_cy: f32,
}

impl ThreeFingerSwipeEngine {
    /// Minimum centroid travel (fraction of trackpad) to lock axis and begin a swipe.
    const BEGIN_THRESHOLD: f32 = 0.025;
    /// Cumulative travel required to trigger a discrete 3-finger switch mid-swipe.
    const DISCRETE_TRIGGER: f32 = 0.11;
    /// Minimum travel on finger lift to commit a swipe rather than cancel it.
    const COMMIT_ON_END: f32 = 0.075;
    /// Gain mapping trackpad travel (`~0.38`) to full DockSwipe progress (`1.0`).
    const DOCK_PROGRESS_GAIN: f32 = 2.4;
    /// EMA smoothing factor (`0.55` smooths raw 120Hz contact jitter without adding noticeable lag).
    const SMOOTH_ALPHA: f32 = 0.55;
    /// Number of consecutive non-3-finger frames tolerated before ending an active swipe
    /// (prevents a 1-frame pressure dip from aborting & restarting Dock animation mid-swipe).
    const LIFT_DEBOUNCE_FRAMES: u8 = 3;
    /// Minimum milliseconds between consecutive `Changed` frames (~80Hz clean pacing over AWDL).
    const CHANGED_PACING_MS: u64 = 12;
    /// Right-edge zone (`x >= 0.82`) where a 2-finger left swipe triggers Notification Center.
    const RIGHT_EDGE_START_X: f32 = 0.82;
    const RIGHT_EDGE_SWIPE_DX: f32 = -0.09;
    /// Two-finger pinch lock threshold (normalized finger distance delta) and step size per zoom tick.
    const PINCH_LOCK_DELTA: f32 = 0.045;
    const PINCH_STEP_DELTA: f32 = 0.055;

    pub fn new(mode: MultitouchOutputMode) -> Self {
        Self {
            mode,
            active: false,
            emitted_began: false,
            fired_discrete: false,
            axis: None,
            miss_frames: 0,
            start_x: 0.0,
            start_y: 0.0,
            smooth_x: 0.0,
            smooth_y: 0.0,
            last_sent_x: 0.0,
            last_sent_y: 0.0,
            last_emit_ms: 0,
            total_x: 0.0,
            total_y: 0.0,
            edge2_active: false,
            edge2_fired: false,
            edge2_start_x: 0.0,
            edge2_start_y: 0.0,
            pinch_active: false,
            pinch_locked: false,
            pinch_start_dist: 0.0,
            pinch_last_step_dist: 0.0,
            pinch_start_cx: 0.0,
            pinch_start_cy: 0.0,
        }
    }

    pub fn is_active(&self) -> bool {
        self.active || self.pinch_locked
    }

    /// Feeds one contact frame of currently touching normalized `(x, y)` finger positions.
    pub fn feed_frame(
        &mut self,
        touching_points: &[(f32, f32)],
        now_ms: u64,
        out: &mut Vec<TrackpadGesture>,
    ) {
        // Two-finger gestures: right-edge Notification Center swipe & pinch-to-zoom.
        if !self.active && touching_points.len() == 2 {
            let p0 = touching_points[0];
            let p1 = touching_points[1];
            let cx = (p0.0 + p1.0) * 0.5;
            let cy = (p0.1 + p1.1) * 0.5;
            let dist = (p1.0 - p0.0).hypot(p1.1 - p0.1);

            // 1. Right-edge Notification Center swipe
            if !self.edge2_active && !self.pinch_locked {
                if p0.0 >= Self::RIGHT_EDGE_START_X && p1.0 >= Self::RIGHT_EDGE_START_X {
                    self.edge2_active = true;
                    self.edge2_fired = false;
                    self.edge2_start_x = cx;
                    self.edge2_start_y = cy;
                }
            } else if self.edge2_active && !self.edge2_fired {
                let dx = cx - self.edge2_start_x;
                let dy = cy - self.edge2_start_y;
                if dx <= Self::RIGHT_EDGE_SWIPE_DX && dx.abs() > dy.abs() * 1.5 {
                    self.edge2_fired = true;
                    out.push(TrackpadGesture::NotificationCenter);
                    return;
                }
            }

            // 2. Two-finger pinch-to-zoom (discriminated from parallel 2-finger scrolling:
            //    distance change must clearly exceed centroid translation).
            if !self.edge2_active {
                if !self.pinch_active {
                    self.pinch_active = true;
                    self.pinch_locked = false;
                    self.pinch_start_dist = dist;
                    self.pinch_last_step_dist = dist;
                    self.pinch_start_cx = cx;
                    self.pinch_start_cy = cy;
                } else {
                    let dist_change = dist - self.pinch_start_dist;
                    let centroid_move = (cx - self.pinch_start_cx).hypot(cy - self.pinch_start_cy);
                    if !self.pinch_locked
                        && dist_change.abs() >= Self::PINCH_LOCK_DELTA
                        && dist_change.abs() > centroid_move * 1.2
                    {
                        self.pinch_locked = true;
                    }
                    if self.pinch_locked {
                        let step = dist - self.pinch_last_step_dist;
                        if step.abs() >= Self::PINCH_STEP_DELTA {
                            self.pinch_last_step_dist = dist;
                            out.push(TrackpadGesture::Magnify { delta: step });
                        }
                    }
                }
            }
            return;
        } else if touching_points.len() != 2 {
            self.edge2_active = false;
            self.edge2_fired = false;
            self.pinch_active = false;
            self.pinch_locked = false;
        }
        if touching_points.len() != 3 {
            if self.active {
                // If all fingers lifted (0 touching), finish immediately; if 1-2 or 4 fingers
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
        let raw_cx = (touching_points[0].0 + touching_points[1].0 + touching_points[2].0) / 3.0;
        let raw_cy = (touching_points[0].1 + touching_points[1].1 + touching_points[2].1) / 3.0;

        if !self.active {
            self.active = true;
            self.emitted_began = false;
            self.fired_discrete = false;
            self.axis = None;
            self.start_x = raw_cx;
            self.start_y = raw_cy;
            self.smooth_x = raw_cx;
            self.smooth_y = raw_cy;
            self.last_sent_x = raw_cx;
            self.last_sent_y = raw_cy;
            self.last_emit_ms = now_ms;
            self.total_x = 0.0;
            self.total_y = 0.0;
            return;
        }

        // Smooth raw centroid to eliminate contact-ellipse micro-jitter.
        self.smooth_x = Self::SMOOTH_ALPHA * raw_cx + (1.0 - Self::SMOOTH_ALPHA) * self.smooth_x;
        self.smooth_y = Self::SMOOTH_ALPHA * raw_cy + (1.0 - Self::SMOOTH_ALPHA) * self.smooth_y;
        self.total_x = self.smooth_x - self.start_x;
        self.total_y = self.smooth_y - self.start_y;

        if self.axis.is_none() {
            if self.total_x.abs().max(self.total_y.abs()) < Self::BEGIN_THRESHOLD {
                return;
            }
            let locked = if self.total_x.abs() >= self.total_y.abs() {
                SwipeAxis::Horizontal
            } else {
                SwipeAxis::Vertical
            };
            self.axis = Some(locked);
            // Reset start point slightly toward current position so `Began` starts smoothly at 0.0.
            self.last_sent_x = self.smooth_x;
            self.last_sent_y = self.smooth_y;
            self.last_emit_ms = now_ms;
            if self.mode == MultitouchOutputMode::ContinuousDockSwipe {
                self.emitted_began = true;
                out.push(TrackpadGesture::DockSwipeProgress {
                    axis: locked,
                    phase: GesturePhase::Began,
                    delta: 0.0,
                    progress: 0.0,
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
                let (d, p) = self.axis_delta_and_progress(axis, dx, dy);
                if d.abs() > 0.002 {
                    self.last_sent_x = self.smooth_x;
                    self.last_sent_y = self.smooth_y;
                    self.last_emit_ms = now_ms;
                    out.push(TrackpadGesture::DockSwipeProgress {
                        axis,
                        phase: GesturePhase::Changed,
                        delta: d,
                        progress: p,
                    });
                }
            }
            MultitouchOutputMode::DiscreteShortcut => {
                let travel = match axis {
                    SwipeAxis::Horizontal => self.total_x,
                    SwipeAxis::Vertical => self.total_y,
                };
                if !self.fired_discrete && travel.abs() >= Self::DISCRETE_TRIGGER {
                    self.fired_discrete = true;
                    out.push(TrackpadGesture::DockSwipe {
                        direction: direction_from_travel(axis, travel),
                    });
                }
            }
        }
    }

    fn finish_swipe(&mut self, out: &mut Vec<TrackpadGesture>) {
        if let Some(axis) = self.axis {
            let travel = match axis {
                SwipeAxis::Horizontal => self.total_x,
                SwipeAxis::Vertical => self.total_y,
            };
            match self.mode {
                MultitouchOutputMode::ContinuousDockSwipe if self.emitted_began => {
                    let phase = if travel.abs() >= Self::COMMIT_ON_END {
                        GesturePhase::Ended
                    } else {
                        GesturePhase::Cancelled
                    };
                    let dx = self.smooth_x - self.last_sent_x;
                    let dy = self.smooth_y - self.last_sent_y;
                    let (d, p) = self.axis_delta_and_progress(axis, dx, dy);
                    out.push(TrackpadGesture::DockSwipeProgress {
                        axis,
                        phase,
                        delta: d,
                        progress: p,
                    });
                }
                MultitouchOutputMode::DiscreteShortcut
                    if !self.fired_discrete && travel.abs() >= Self::COMMIT_ON_END =>
                {
                    out.push(TrackpadGesture::DockSwipe {
                        direction: direction_from_travel(axis, travel),
                    });
                }
                _ => {}
            }
        }
        self.active = false;
        self.emitted_began = false;
        self.fired_discrete = false;
        self.miss_frames = 0;
        self.axis = None;
    }

    /// Maps normalized finger travel to macOS 26 DockSwipe delta & progress.
    ///
    /// Note: macOS 26 horizontal DockSwipe uses the opposite sign to raw normalized `x`
    /// (`total_x < 0` dragging left -> positive progress revealing the Space on the right).
    fn axis_delta_and_progress(&self, axis: SwipeAxis, dx: f32, dy: f32) -> (f32, f32) {
        match axis {
            SwipeAxis::Horizontal => (
                -dx * Self::DOCK_PROGRESS_GAIN,
                (-self.total_x * Self::DOCK_PROGRESS_GAIN).clamp(-1.0, 1.0),
            ),
            SwipeAxis::Vertical => (
                dy * Self::DOCK_PROGRESS_GAIN,
                (self.total_y * Self::DOCK_PROGRESS_GAIN).clamp(-1.0, 1.0),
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
        SwipeAxis::Vertical => {
            if travel >= 0.0 {
                SwipeDirection::Up
            } else {
                SwipeDirection::Down
            }
        }
    }
}

struct GlobalMtState {
    tx: Sender<TrackpadGesture>,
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
    let mut points = [(0.0f32, 0.0f32); 16];
    let mut count = 0usize;
    for finger in slice {
        if finger.state == MT_TOUCH_STATE_TOUCHING && count < points.len() {
            points[count] = (finger.normalized.position.x, finger.normalized.position.y);
            count += 1;
        }
    }

    let now_ms = monotonic_now_ms();
    if let Ok(mut guard) = mt_state_cell().lock() {
        if let Some(state) = guard.as_mut() {
            let mut emitted = Vec::with_capacity(2);
            state
                .engine
                .feed_frame(&points[..count], now_ms, &mut emitted);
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

impl Drop for MultitouchHandle {
    fn drop(&mut self) {
        self.active_flag.store(false, Ordering::Release);
        if let Ok(mut guard) = mt_state_cell().lock() {
            *guard = None;
        }
        if let Some(api) = load_mt_api() {
            for dev_raw in self.devices.drain(..) {
                let dev = dev_raw as *mut c_void;
                unsafe {
                    (api.unregister_cb)(dev, mt_contact_callback);
                    (api.stop)(dev);
                    CFRelease(dev as *const c_void);
                }
            }
        }
        debug!("stopped MultitouchSupport trackpad gesture listener");
    }
}

/// Starts user-space 3-finger trackpad gesture detection via `MultitouchSupport.framework`.
pub fn start_multitouch_gestures(
    tx: Sender<TrackpadGesture>,
    mode: MultitouchOutputMode,
    active_flag: Arc<AtomicBool>,
) -> Result<MultitouchHandle> {
    let Some(api) = load_mt_api() else {
        return Err(DriverError::Platform(
            "MultitouchSupport.framework unavailable on this host".into(),
        ));
    };

    if let Ok(mut guard) = mt_state_cell().lock() {
        *guard = Some(GlobalMtState {
            tx,
            engine: ThreeFingerSwipeEngine::new(mode),
            active_flag: Arc::clone(&active_flag),
        });
    }

    let mut devices = Vec::new();
    unsafe {
        let arr = (api.create_list)();
        if arr.is_null() {
            return Err(DriverError::Platform(
                "MTDeviceCreateList returned null".into(),
            ));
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
            } if progress == 0.0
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

        // 2 fingers start near right edge (x >= 0.82) and swipe left
        eng.feed_frame(&[(0.90, 0.45), (0.94, 0.55)], 10, &mut out);
        eng.feed_frame(&[(0.84, 0.45), (0.88, 0.55)], 25, &mut out);
        assert!(out.is_empty());
        eng.feed_frame(&[(0.78, 0.45), (0.82, 0.55)], 40, &mut out);
        assert_eq!(out, vec![TrackpadGesture::NotificationCenter]);

        // Further movement in same swipe must not double-fire
        out.clear();
        eng.feed_frame(&[(0.70, 0.45), (0.74, 0.55)], 55, &mut out);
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

        // Spread 2 fingers apart (distance grows from 0.10 -> 0.22) -> Magnify { delta > 0 }!
        eng.feed_frame(&[(0.45, 0.50), (0.55, 0.50)], 100, &mut out);
        eng.feed_frame(&[(0.41, 0.50), (0.59, 0.50)], 115, &mut out);
        assert_eq!(out.len(), 1);
        assert!(matches!(
            out[0],
            TrackpadGesture::Magnify { delta } if delta > 0.0
        ));

        // Pinch 2 fingers back together -> Magnify { delta < 0 }!
        out.clear();
        eng.feed_frame(&[(0.45, 0.50), (0.55, 0.50)], 135, &mut out);
        assert_eq!(out.len(), 1);
        assert!(matches!(
            out[0],
            TrackpadGesture::Magnify { delta } if delta < 0.0
        ));
    }
}
