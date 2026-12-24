use std::ffi::{c_char, c_int, c_void};
use std::sync::{Mutex, OnceLock};

use crossbeam_channel::Sender;
use rimless_proto::{GesturePhase, SwipeAxis, SwipeDirection, TrackpadGesture};
use tracing::{debug, warn};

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

type MtContactCallback =
    unsafe extern "C" fn(device: *mut c_void, data: *const MtFinger, n_fingers: c_int, timestamp: f64, frame: c_int) -> c_int;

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
            if p.is_null() { None } else { Some(p) }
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

/// Pure, deterministic 3-finger trackpad swipe recognizer driven by normalized `[0..1]`
/// touch centroids (where `x` increases right and `y` increases up on Apple trackpads).
#[derive(Debug)]
pub struct ThreeFingerSwipeEngine {
    mode: MultitouchOutputMode,
    active: bool,
    emitted_began: bool,
    fired_discrete: bool,
    axis: Option<SwipeAxis>,
    start_x: f32,
    start_y: f32,
    last_x: f32,
    last_y: f32,
    total_x: f32,
    total_y: f32,
}

impl ThreeFingerSwipeEngine {
    /// Minimum centroid travel (fraction of trackpad) to lock axis and begin a swipe.
    const BEGIN_THRESHOLD: f32 = 0.025;
    /// Cumulative travel required to trigger a discrete 3-finger switch mid-swipe.
    const DISCRETE_TRIGGER: f32 = 0.11;
    /// Minimum travel on finger lift to commit a swipe rather than cancel it.
    const COMMIT_ON_END: f32 = 0.075;
    /// Gain mapping trackpad fraction (`~0.35`) to full DockSwipe progress (`1.0`).
    const DOCK_PROGRESS_GAIN: f32 = 2.6;

    pub fn new(mode: MultitouchOutputMode) -> Self {
        Self {
            mode,
            active: false,
            emitted_began: false,
            fired_discrete: false,
            axis: None,
            start_x: 0.0,
            start_y: 0.0,
            last_x: 0.0,
            last_y: 0.0,
            total_x: 0.0,
            total_y: 0.0,
        }
    }

    /// Feeds one contact frame of currently touching normalized `(x, y)` finger positions.
    pub fn feed_frame(&mut self, touching_points: &[(f32, f32)], out: &mut Vec<TrackpadGesture>) {
        if touching_points.len() != 3 {
            if self.active {
                self.finish_swipe(out);
            }
            return;
        }

        let cx = (touching_points[0].0 + touching_points[1].0 + touching_points[2].0) / 3.0;
        let cy = (touching_points[0].1 + touching_points[1].1 + touching_points[2].1) / 3.0;

        if !self.active {
            self.active = true;
            self.emitted_began = false;
            self.fired_discrete = false;
            self.axis = None;
            self.start_x = cx;
            self.start_y = cy;
            self.last_x = cx;
            self.last_y = cy;
            self.total_x = 0.0;
            self.total_y = 0.0;
            return;
        }

        let dx = cx - self.last_x;
        let dy = cy - self.last_y;
        self.last_x = cx;
        self.last_y = cy;
        self.total_x = cx - self.start_x;
        self.total_y = cy - self.start_y;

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
            if self.mode == MultitouchOutputMode::ContinuousDockSwipe {
                self.emitted_began = true;
                let (d, p) = self.axis_delta_and_progress(locked, dx, dy);
                out.push(TrackpadGesture::DockSwipeProgress {
                    axis: locked,
                    phase: GesturePhase::Began,
                    delta: d,
                    progress: p,
                });
            }
            return;
        }

        let axis = self.axis.expect("axis locked");
        match self.mode {
            MultitouchOutputMode::ContinuousDockSwipe => {
                let (d, p) = self.axis_delta_and_progress(axis, dx, dy);
                if d.abs() > 0.0005 {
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
                    let (_, p) = self.axis_delta_and_progress(axis, 0.0, 0.0);
                    out.push(TrackpadGesture::DockSwipeProgress {
                        axis,
                        phase,
                        delta: 0.0,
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
        self.axis = None;
    }

    fn axis_delta_and_progress(&self, axis: SwipeAxis, dx: f32, dy: f32) -> (f32, f32) {
        match axis {
            SwipeAxis::Horizontal => (
                dx * Self::DOCK_PROGRESS_GAIN,
                (self.total_x * Self::DOCK_PROGRESS_GAIN).clamp(-1.0, 1.0),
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

    if let Ok(mut guard) = mt_state_cell().lock() {
        if let Some(state) = guard.as_mut() {
            let mut emitted = Vec::with_capacity(2);
            state.engine.feed_frame(&points[..count], &mut emitted);
            for g in emitted {
                let _ = state.tx.try_send(g);
            }
        }
    }
    0
}

/// Active handle to Apple `MultitouchSupport.framework` trackpad contact streams.
/// Unregisters callbacks and stops device streams cleanly when dropped.
pub struct MultitouchHandle {
    devices: Vec<usize>,
}

impl Drop for MultitouchHandle {
    fn drop(&mut self) {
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
        debug!(count = devices.len(), ?mode, "MultitouchSupport 3-finger engine active");
    }

    Ok(MultitouchHandle { devices })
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

        // 3 fingers swipe LEFT (x decreases by 0.14)
        eng.feed_frame(&[(0.50, 0.50), (0.55, 0.50), (0.60, 0.50)], &mut out);
        eng.feed_frame(&[(0.45, 0.50), (0.50, 0.50), (0.55, 0.50)], &mut out);
        assert!(out.is_empty());
        eng.feed_frame(&[(0.36, 0.50), (0.41, 0.50), (0.46, 0.50)], &mut out);
        assert_eq!(
            out,
            vec![TrackpadGesture::DockSwipe {
                direction: SwipeDirection::Left
            }]
        );
        // Lifting fingers must not double-fire.
        out.clear();
        eng.feed_frame(&[], &mut out);
        assert!(out.is_empty());

        // 3 fingers swipe UP (y increases by 0.09 then lift -> commits on end!)
        eng.feed_frame(&[(0.45, 0.30), (0.50, 0.30), (0.55, 0.30)], &mut out);
        eng.feed_frame(&[(0.45, 0.34), (0.50, 0.34), (0.55, 0.34)], &mut out);
        eng.feed_frame(&[(0.45, 0.39), (0.50, 0.39), (0.55, 0.39)], &mut out);
        assert!(out.is_empty());
        eng.feed_frame(&[], &mut out);
        assert_eq!(
            out,
            vec![TrackpadGesture::DockSwipe {
                direction: SwipeDirection::Up
            }]
        );
    }

    #[test]
    fn continuous_mode_emits_began_changed_ended_lifecycle() {
        let mut eng = ThreeFingerSwipeEngine::new(MultitouchOutputMode::ContinuousDockSwipe);
        let mut out = Vec::new();

        eng.feed_frame(&[(0.40, 0.50), (0.45, 0.50), (0.50, 0.50)], &mut out);
        eng.feed_frame(&[(0.44, 0.50), (0.49, 0.50), (0.54, 0.50)], &mut out);
        eng.feed_frame(&[(0.50, 0.50), (0.55, 0.50), (0.60, 0.50)], &mut out);
        eng.feed_frame(&[], &mut out);

        assert_eq!(out.len(), 3);
        assert!(matches!(
            out[0],
            TrackpadGesture::DockSwipeProgress {
                axis: SwipeAxis::Horizontal,
                phase: GesturePhase::Began,
                ..
            }
        ));
        assert!(matches!(
            out[1],
            TrackpadGesture::DockSwipeProgress {
                axis: SwipeAxis::Horizontal,
                phase: GesturePhase::Changed,
                ..
            }
        ));
        assert!(matches!(
            out[2],
            TrackpadGesture::DockSwipeProgress {
                axis: SwipeAxis::Horizontal,
                phase: GesturePhase::Ended,
                ..
            }
        ));
    }
}
