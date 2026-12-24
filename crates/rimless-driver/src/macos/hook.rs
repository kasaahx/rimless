use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use core_foundation::runloop::CFRunLoop;
use core_foundation_sys::base::CFRelease;
use core_foundation_sys::runloop::{kCFRunLoopCommonModes, CFRunLoopRef, CFRunLoopStop};
use core_graphics::event::{
    CGEvent, CGEventTap, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement,
    CGEventTapProxy, CGEventType, EventField,
};
use crossbeam_channel::Sender;
use rimless_proto::{
    InputEvent, KeyState, MouseButton, ScrollDelta, ScrollSource, RIMLESS_MAGIC_TAG,
};
use tracing::{debug, warn};

use crate::macos::keymap::{modifier_state_from_flags, scancode_to_physical_key};
use crate::safety::{monotonic_now_ms, CaptureSafety, EmergencyEscapeTracker};
use crate::{CaptureHandle, CapturedEvent, DriverError, Result};

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGEventTapEnable(tap: *const c_void, enable: bool);
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRetain(cf: *const c_void) -> *const c_void;
}

fn other_mouse_button(cg_event: &CGEvent) -> MouseButton {
    match cg_event.get_integer_value_field(EventField::MOUSE_EVENT_BUTTON_NUMBER) {
        2 => MouseButton::Middle,
        3 => MouseButton::Back,
        4 => MouseButton::Forward,
        n => MouseButton::Other(n.max(0) as u16),
    }
}

fn convert_event(ev_type: CGEventType, cg_event: &CGEvent) -> Option<CapturedEvent> {
    let pt = cg_event.location();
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
            button: other_mouse_button(cg_event),
            state: KeyState::Pressed,
        },
        CGEventType::OtherMouseUp => InputEvent::MouseButton {
            button: other_mouse_button(cg_event),
            state: KeyState::Released,
        },
        CGEventType::MouseMoved
        | CGEventType::LeftMouseDragged
        | CGEventType::RightMouseDragged
        | CGEventType::OtherMouseDragged => {
            let dx = cg_event.get_integer_value_field(EventField::MOUSE_EVENT_DELTA_X) as f32;
            let dy = cg_event.get_integer_value_field(EventField::MOUSE_EVENT_DELTA_Y) as f32;
            InputEvent::MouseMoveRel { dx, dy }
        }
        CGEventType::ScrollWheel => {
            let is_continuous =
                cg_event.get_integer_value_field(EventField::SCROLL_WHEEL_EVENT_IS_CONTINUOUS) != 0;
            if is_continuous {
                let dy = cg_event
                    .get_double_value_field(EventField::SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS_1)
                    as f32;
                let dx = cg_event
                    .get_double_value_field(EventField::SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS_2)
                    as f32;
                InputEvent::Scroll {
                    source: ScrollSource::Trackpad,
                    delta: ScrollDelta::Pixel { dx, dy },
                }
            } else {
                let dy = cg_event
                    .get_integer_value_field(EventField::SCROLL_WHEEL_EVENT_DELTA_AXIS_1)
                    as f32;
                let dx = cg_event
                    .get_integer_value_field(EventField::SCROLL_WHEEL_EVENT_DELTA_AXIS_2)
                    as f32;
                InputEvent::Scroll {
                    source: ScrollSource::MouseWheel,
                    delta: ScrollDelta::Line { dx, dy },
                }
            }
        }
        CGEventType::KeyDown => {
            let sc = cg_event.get_integer_value_field(EventField::KEYBOARD_EVENT_KEYCODE) as u32;
            InputEvent::Key {
                key: scancode_to_physical_key(sc),
                state: KeyState::Pressed,
            }
        }
        CGEventType::KeyUp => {
            let sc = cg_event.get_integer_value_field(EventField::KEYBOARD_EVENT_KEYCODE) as u32;
            InputEvent::Key {
                key: scancode_to_physical_key(sc),
                state: KeyState::Released,
            }
        }
        CGEventType::FlagsChanged => {
            let sc = cg_event.get_integer_value_field(EventField::KEYBOARD_EVENT_KEYCODE) as u32;
            let key = scancode_to_physical_key(sc);
            let raw_flags = cg_event.get_flags().bits();
            let state = modifier_state_from_flags(key, raw_flags)?;
            InputEvent::Key { key, state }
        }
        _ => return None,
    };

    Some(CapturedEvent { event, pointer_abs })
}

pub fn start_capture(tx: Sender<CapturedEvent>, safety: CaptureSafety) -> Result<CaptureHandle> {
    let safety_for_thread = safety.clone();
    let (ready_tx, ready_rx) = crossbeam_channel::bounded::<Result<(usize, usize)>>(1);

    thread::Builder::new()
        .name("rimless-macos-tap".into())
        .spawn(move || {
            use CGEventType::*;
            let interests = vec![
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

            let tap_port_ptr = Arc::new(AtomicUsize::new(0));
            let tap_port_for_cb = Arc::clone(&tap_port_ptr);
            let safety_for_cb = safety_for_thread.clone();
            let escape_tracker = Mutex::new(EmergencyEscapeTracker::new());

            let tap = CGEventTap::new(
                CGEventTapLocation::HID,
                CGEventTapPlacement::HeadInsertEventTap,
                CGEventTapOptions::Default,
                interests,
                move |_proxy: CGEventTapProxy, ev_type: CGEventType, cg_event: &CGEvent| {
                    // Auto-recover if macOS temporarily disabled the tap due to load.
                    if matches!(
                        ev_type,
                        CGEventType::TapDisabledByTimeout | CGEventType::TapDisabledByUserInput
                    ) {
                        let ptr = tap_port_for_cb.load(Ordering::Acquire) as *const c_void;
                        if !ptr.is_null() {
                            warn!("CGEventTap disabled by macOS ({ev_type:?}); re-enabling");
                            unsafe { CGEventTapEnable(ptr, true) };
                        }
                        return None;
                    }

                    // Bypass events injected by Rimless itself via magic user-data tag.
                    let user_data =
                        cg_event.get_integer_value_field(EventField::EVENT_SOURCE_USER_DATA);
                    if user_data == RIMLESS_MAGIC_TAG as i64 {
                        return None;
                    }

                    let now_ms = monotonic_now_ms();
                    // Layer 2 & 5: Hook-level atomic watchdog and optional auto-release deadline.
                    if safety_for_cb.enforce_deadlines_at(now_ms) {
                        warn!("CGEventTap watchdog/deadline forced local input recovery");
                        return None;
                    }

                    let swallowing_now = safety_for_cb.swallowing.load(Ordering::Acquire);

                    if let Some(captured) = convert_event(ev_type, cg_event) {
                        // Layer 1: Synchronous zero-async emergency escape hotkey inside the OS hook.
                        if let InputEvent::Key { key, state } = captured.event {
                            let triggered = escape_tracker
                                .lock()
                                .map(|mut t| t.on_key(key, state, swallowing_now, now_ms))
                                .unwrap_or(false);
                            if triggered {
                                warn!("Emergency escape hotkey triggered in CGEventTap; restoring local control immediately");
                                safety_for_cb.emergency_disengage();
                                // Consume the Escape key event so it doesn't close a local dialog.
                                cg_event.set_type(CGEventType::Null);
                                return Some(cg_event.to_owned());
                            }
                        }

                        // Strictly non-blocking send to keep EventTap callback < 10us.
                        let _ = tx.try_send(captured);
                    }

                    if safety_for_cb.swallowing.load(Ordering::Acquire) {
                        cg_event.set_type(CGEventType::Null);
                        Some(cg_event.to_owned())
                    } else {
                        None
                    }
                },
            );

            let Ok(event_tap) = tap else {
                let _ = ready_tx.send(Err(DriverError::PermissionDenied));
                return;
            };

            let mach_port_raw =
                core_foundation::base::TCFType::as_concrete_TypeRef(&event_tap.mach_port) as usize;
            tap_port_ptr.store(mach_port_raw, Ordering::Release);

            let Ok(loop_source) = event_tap.mach_port.create_runloop_source(0) else {
                let _ = ready_tx.send(Err(DriverError::Platform(
                    "failed to create CFRunLoopSource".into(),
                )));
                return;
            };

            let run_loop = CFRunLoop::get_current();
            let run_loop_raw =
                core_foundation::base::TCFType::as_concrete_TypeRef(&run_loop) as usize;
            unsafe {
                CFRetain(run_loop_raw as *const c_void);
            }
            run_loop.add_source(&loop_source, unsafe { kCFRunLoopCommonModes });
            event_tap.enable();
            debug!("macOS CGEventTap active");
            let _ = ready_tx.send(Ok((run_loop_raw, mach_port_raw)));

            CFRunLoop::run_current();
            unsafe {
                CGEventTapEnable(mach_port_raw as *const c_void, false);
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
