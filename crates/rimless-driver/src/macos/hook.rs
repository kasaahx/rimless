use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use core_foundation::base::TCFType;
use core_foundation::mach_port::CFMachPort;
use core_foundation::runloop::CFRunLoop;
use core_foundation_sys::base::CFRelease;
use core_foundation_sys::mach_port::CFMachPortRef;
use core_foundation_sys::runloop::{kCFRunLoopCommonModes, CFRunLoopRef, CFRunLoopStop};
use core_graphics::event::{
    CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement, CGEventTapProxy, CGEventType,
    EventField,
};
use crossbeam_channel::Sender;
use rimless_proto::{
    InputEvent, KeyState, MouseButton, ScrollDelta, ScrollSource, RIMLESS_MAGIC_TAG,
};
use tracing::{debug, warn};

use crate::macos::cursor::{warp_cursor, CGPointFfi};
use crate::macos::keymap::{modifier_state_from_flags, scancode_to_physical_key};
use crate::safety::{monotonic_now_ms, CaptureSafety, EmergencyEscapeTracker};
use crate::{CaptureHandle, CapturedEvent, DriverError, Result};

type RawCGEventRef = *mut c_void;
type CGEventTapCallBack = unsafe extern "C" fn(
    proxy: CGEventTapProxy,
    ev_type: CGEventType,
    event: RawCGEventRef,
    user_info: *mut c_void,
) -> RawCGEventRef;

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGEventTapCreate(
        tap: CGEventTapLocation,
        place: CGEventTapPlacement,
        options: CGEventTapOptions,
        events_of_interest: u64,
        callback: CGEventTapCallBack,
        user_info: *mut c_void,
    ) -> CFMachPortRef;
    fn CGEventTapEnable(tap: *const c_void, enable: bool);
    fn CGEventGetLocation(event: *const c_void) -> CGPointFfi;
    fn CGEventGetIntegerValueField(event: *const c_void, field: u32) -> i64;
    fn CGEventGetDoubleValueField(event: *const c_void, field: u32) -> f64;
    fn CGEventGetFlags(event: *const c_void) -> u64;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRetain(cf: *const c_void) -> *const c_void;
}

struct TapContext {
    tx: Sender<CapturedEvent>,
    safety: CaptureSafety,
    tap_port_ptr: Arc<AtomicUsize>,
    escape_tracker: Mutex<EmergencyEscapeTracker>,
    last_local_pt: Mutex<Option<(f64, f64)>>,
}

unsafe fn other_mouse_button(raw_event: RawCGEventRef) -> MouseButton {
    match CGEventGetIntegerValueField(raw_event, EventField::MOUSE_EVENT_BUTTON_NUMBER) {
        2 => MouseButton::Middle,
        3 => MouseButton::Back,
        4 => MouseButton::Forward,
        n => MouseButton::Other(n.max(0) as u16),
    }
}

unsafe fn convert_event(
    ev_type: CGEventType,
    raw_event: RawCGEventRef,
    swallowing: bool,
    recently_warped: bool,
    last_local_pt: &Mutex<Option<(f64, f64)>>,
) -> Option<CapturedEvent> {
    let pt = CGEventGetLocation(raw_event);
    // Use `floor()` rather than `round()`: on 2x Retina displays macOS reports edge positions
    // up to `width - 0.004` (e.g. 2559.5 or 1106.996), which `round()` pushes outside `[0, width)`.
    let pointer_abs = Some((pt.x.floor() as i32, pt.y.floor() as i32));

    let event = match ev_type {
        CGEventType::LeftMouseDown => InputEvent::MouseButton {
            button: MouseButton::Left,
            state: KeyState::Pressed,
        },
        CGEventType::LeftMouseUp => InputEvent::MouseButton {
            button: MouseButton::Left,
            state: KeyState::Released,
        },
        CGEventType::RightMouseDown => InputEvent::MouseButton {
            button: MouseButton::Right,
            state: KeyState::Pressed,
        },
        CGEventType::RightMouseUp => InputEvent::MouseButton {
            button: MouseButton::Right,
            state: KeyState::Released,
        },
        CGEventType::OtherMouseDown => InputEvent::MouseButton {
            button: other_mouse_button(raw_event),
            state: KeyState::Pressed,
        },
        CGEventType::OtherMouseUp => InputEvent::MouseButton {
            button: other_mouse_button(raw_event),
            state: KeyState::Released,
        },
        CGEventType::MouseMoved
        | CGEventType::LeftMouseDragged
        | CGEventType::RightMouseDragged
        | CGEventType::OtherMouseDragged => {
            let mut dx =
                CGEventGetIntegerValueField(raw_event, EventField::MOUSE_EVENT_DELTA_X) as f32;
            let mut dy =
                CGEventGetIntegerValueField(raw_event, EventField::MOUSE_EVENT_DELTA_Y) as f32;
            if recently_warped {
                // Never compute fallback delta across a synthetic cursor warp, and suppress any
                // impossible warp-jump spike macOS may attach to the first post-warp event.
                if let Ok(mut guard) = last_local_pt.lock() {
                    *guard = Some((pt.x, pt.y));
                }
                if dx.abs() > 200.0 || dy.abs() > 200.0 {
                    return None;
                }
            } else if !swallowing {
                if let Ok(mut guard) = last_local_pt.lock() {
                    if let Some((px, py)) = *guard {
                        // On slow trackpad pushes near screen edges, integer delta can truncate to 0.
                        if dx == 0.0 && (pt.x - px).abs() > 0.01 && (pt.x - px).abs() < 80.0 {
                            dx = (pt.x - px) as f32;
                        }
                        if dy == 0.0 && (pt.y - py).abs() > 0.01 && (pt.y - py).abs() < 80.0 {
                            dy = (pt.y - py) as f32;
                        }
                    }
                    *guard = Some((pt.x, pt.y));
                }
            } else if let Ok(mut guard) = last_local_pt.lock() {
                *guard = None;
            }
            InputEvent::MouseMoveRel { dx, dy }
        }
        CGEventType::ScrollWheel => {
            let is_continuous =
                CGEventGetIntegerValueField(raw_event, EventField::SCROLL_WHEEL_EVENT_IS_CONTINUOUS)
                    != 0;
            if is_continuous {
                let dy = CGEventGetDoubleValueField(
                    raw_event,
                    EventField::SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS_1,
                ) as f32;
                let dx = CGEventGetDoubleValueField(
                    raw_event,
                    EventField::SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS_2,
                ) as f32;
                InputEvent::Scroll {
                    source: ScrollSource::Trackpad,
                    delta: ScrollDelta::Pixel { dx, dy },
                }
            } else {
                let dy = CGEventGetIntegerValueField(
                    raw_event,
                    EventField::SCROLL_WHEEL_EVENT_DELTA_AXIS_1,
                ) as f32;
                let dx = CGEventGetIntegerValueField(
                    raw_event,
                    EventField::SCROLL_WHEEL_EVENT_DELTA_AXIS_2,
                ) as f32;
                InputEvent::Scroll {
                    source: ScrollSource::MouseWheel,
                    delta: ScrollDelta::Line { dx, dy },
                }
            }
        }
        CGEventType::KeyDown => {
            let sc =
                CGEventGetIntegerValueField(raw_event, EventField::KEYBOARD_EVENT_KEYCODE) as u32;
            InputEvent::Key {
                key: scancode_to_physical_key(sc),
                state: KeyState::Pressed,
            }
        }
        CGEventType::KeyUp => {
            let sc =
                CGEventGetIntegerValueField(raw_event, EventField::KEYBOARD_EVENT_KEYCODE) as u32;
            InputEvent::Key {
                key: scancode_to_physical_key(sc),
                state: KeyState::Released,
            }
        }
        CGEventType::FlagsChanged => {
            let sc =
                CGEventGetIntegerValueField(raw_event, EventField::KEYBOARD_EVENT_KEYCODE) as u32;
            let key = scancode_to_physical_key(sc);
            let raw_flags = CGEventGetFlags(raw_event);
            let state = modifier_state_from_flags(key, raw_flags)?;
            InputEvent::Key { key, state }
        }
        _ => return None,
    };

    Some(CapturedEvent { event, pointer_abs })
}

/// Raw CoreGraphics event tap callback returning a true `NULL` pointer when suppressing events.
///
/// Unlike `core-graphics`'s `CGEventTap::new` wrapper (which cannot return `NULL` and only
/// mutates the event type to `kCGEventNull`), returning `NULL` cleanly suppresses HID delivery
/// for both external mice and built-in MacBook trackpads so the local cursor never moves in
/// tandem with the remote cursor.
unsafe extern "C" fn raw_event_tap_callback(
    _proxy: CGEventTapProxy,
    ev_type: CGEventType,
    raw_event: RawCGEventRef,
    user_info: *mut c_void,
) -> RawCGEventRef {
    if user_info.is_null() {
        return raw_event;
    }
    let ctx = &*(user_info as *const TapContext);

    // Auto-recover if macOS temporarily disabled the tap due to load.
    if matches!(
        ev_type,
        CGEventType::TapDisabledByTimeout | CGEventType::TapDisabledByUserInput
    ) {
        let ptr = ctx.tap_port_ptr.load(Ordering::Acquire) as *const c_void;
        if !ptr.is_null() {
            warn!("CGEventTap disabled by macOS ({ev_type:?}); re-enabling");
            CGEventTapEnable(ptr, true);
        }
        return raw_event;
    }

    if raw_event.is_null() {
        return raw_event;
    }

    // Bypass events injected by Rimless itself via magic user-data tag.
    let user_data = CGEventGetIntegerValueField(raw_event, EventField::EVENT_SOURCE_USER_DATA);
    if user_data == RIMLESS_MAGIC_TAG as i64 {
        return raw_event;
    }

    let now_ms = monotonic_now_ms();
    // Layer 2 & 5: Hook-level atomic watchdog and optional auto-release deadline.
    if ctx.safety.enforce_deadlines_at(now_ms) {
        warn!("CGEventTap watchdog/deadline forced local input recovery");
        return raw_event;
    }

    let swallowing_now = ctx.safety.swallowing.load(Ordering::Acquire);
    let recently_warped = ctx.safety.recently_warped(now_ms, 40);

    if let Some(captured) = convert_event(
        ev_type,
        raw_event,
        swallowing_now,
        recently_warped,
        &ctx.last_local_pt,
    ) {
        // Layer 1: Synchronous zero-async emergency escape hotkey inside the OS hook.
        if let InputEvent::Key { key, state } = captured.event {
            let triggered = ctx
                .escape_tracker
                .lock()
                .map(|mut t| t.on_key(key, state, swallowing_now, now_ms))
                .unwrap_or(false);
            if triggered {
                warn!("Emergency escape hotkey triggered in CGEventTap; restoring local control immediately");
                ctx.safety.emergency_disengage();
                // Drop this Escape key so it does not dismiss a local window/dialog.
                return std::ptr::null_mut();
            }
        }

        // Strictly non-blocking send to keep EventTap callback < 10us.
        let _ = ctx.tx.try_send(captured);
    }

    if ctx.safety.swallowing.load(Ordering::Acquire) {
        // Pin the hidden local cursor to the interior anchor if a MacBook trackpad or
        // third-party driver moved it despite CGAssociateMouseAndMouseCursorPosition(false).
        if matches!(
            ev_type,
            CGEventType::MouseMoved
                | CGEventType::LeftMouseDragged
                | CGEventType::RightMouseDragged
                | CGEventType::OtherMouseDragged
        ) {
            if let Some((ax, ay)) = ctx.safety.cursor_anchor() {
                let pt = CGEventGetLocation(raw_event);
                if (pt.x - ax as f64).abs() > 1.0 || (pt.y - ay as f64).abs() > 1.0 {
                    ctx.safety.mark_warp();
                    warp_cursor(ax as f64, ay as f64);
                }
            }
        }
        std::ptr::null_mut()
    } else {
        raw_event
    }
}

pub fn start_capture(tx: Sender<CapturedEvent>, safety: CaptureSafety) -> Result<CaptureHandle> {
    let safety_for_thread = safety.clone();
    let (ready_tx, ready_rx) = crossbeam_channel::bounded::<Result<(usize, usize)>>(1);

    thread::Builder::new()
        .name("rimless-macos-tap".into())
        .spawn(move || {
            use CGEventType::*;
            let interests = [
                LeftMouseDown,
                LeftMouseUp,
                RightMouseDown,
                RightMouseUp,
                MouseMoved,
                LeftMouseDragged,
                RightMouseDragged,
                KeyDown,
                KeyUp,
                FlagsChanged,
                ScrollWheel,
                OtherMouseDown,
                OtherMouseUp,
                OtherMouseDragged,
            ];
            let event_mask: u64 = interests
                .iter()
                .fold(0u64, |mask, &et| mask | (1u64 << (et as u32)));

            let tap_port_ptr = Arc::new(AtomicUsize::new(0));
            let ctx = Box::new(TapContext {
                tx,
                safety: safety_for_thread,
                tap_port_ptr: Arc::clone(&tap_port_ptr),
                escape_tracker: Mutex::new(EmergencyEscapeTracker::new()),
                last_local_pt: Mutex::new(None),
            });
            let ctx_ptr = Box::into_raw(ctx);

            let mach_port_ref = unsafe {
                CGEventTapCreate(
                    CGEventTapLocation::HID,
                    CGEventTapPlacement::HeadInsertEventTap,
                    CGEventTapOptions::Default,
                    event_mask,
                    raw_event_tap_callback,
                    ctx_ptr as *mut c_void,
                )
            };

            if mach_port_ref.is_null() {
                unsafe {
                    drop(Box::from_raw(ctx_ptr));
                }
                let _ = ready_tx.send(Err(DriverError::PermissionDenied));
                return;
            }

            let mach_port = unsafe { CFMachPort::wrap_under_create_rule(mach_port_ref) };
            let mach_port_raw = mach_port.as_concrete_TypeRef() as usize;
            tap_port_ptr.store(mach_port_raw, Ordering::Release);

            let Ok(loop_source) = mach_port.create_runloop_source(0) else {
                unsafe {
                    drop(Box::from_raw(ctx_ptr));
                }
                let _ = ready_tx.send(Err(DriverError::Platform(
                    "failed to create CFRunLoopSource".into(),
                )));
                return;
            };

            let run_loop = CFRunLoop::get_current();
            let run_loop_raw = run_loop.as_concrete_TypeRef() as usize;
            unsafe {
                CFRetain(run_loop_raw as *const c_void);
            }
            run_loop.add_source(&loop_source, unsafe { kCFRunLoopCommonModes });
            unsafe {
                CGEventTapEnable(mach_port_raw as *const c_void, true);
            }
            debug!("macOS CGEventTap active (true NULL suppression enabled)");
            let _ = ready_tx.send(Ok((run_loop_raw, mach_port_raw)));

            CFRunLoop::run_current();
            unsafe {
                CGEventTapEnable(mach_port_raw as *const c_void, false);
                drop(mach_port);
                drop(Box::from_raw(ctx_ptr));
            }
            debug!("macOS CGEventTap stopped");
        })
        .map_err(|e| DriverError::Platform(format!("failed to spawn capture thread: {e}")))?;

    let (run_loop_raw, tap_port_raw) = ready_rx
        .recv()
        .map_err(|e| DriverError::Platform(format!("capture thread exited early: {e}")))??;

    Ok(CaptureHandle {
        safety,
        run_loop_raw,
        tap_port_raw,
    })
}

pub(crate) fn stop_capture_handle(run_loop_raw: usize, tap_port_raw: usize) {
    unsafe {
        if tap_port_raw != 0 {
            CGEventTapEnable(tap_port_raw as *const c_void, false);
        }
        if run_loop_raw != 0 {
            CFRunLoopStop(run_loop_raw as CFRunLoopRef);
            CFRelease(run_loop_raw as *const c_void);
        }
    }
}
