use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;

use core_foundation::runloop::CFRunLoop;
use core_foundation_sys::runloop::kCFRunLoopCommonModes;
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
use crate::{CaptureHandle, CapturedEvent, DriverError, Result};

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGEventTapEnable(tap: *const c_void, enable: bool);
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
    let pointer_abs = Some((pt.x.round() as i32, pt.y.round() as i32));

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

pub fn start_capture(
    tx: Sender<CapturedEvent>,
    swallowing: Arc<AtomicBool>,
) -> Result<CaptureHandle> {
    let swallow_flag = Arc::clone(&swallowing);
    let (ready_tx, ready_rx) = crossbeam_channel::bounded::<Result<()>>(1);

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

            let tap_port_ptr: Arc<std::sync::atomic::AtomicUsize> =
                Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let tap_port_for_cb = Arc::clone(&tap_port_ptr);
            let swallow_for_cb = Arc::clone(&swallow_flag);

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

                    if let Some(captured) = convert_event(ev_type, cg_event) {
                        // Strictly non-blocking send to keep EventTap callback < 10us.
                        let _ = tx.try_send(captured);
                    }

                    if swallow_for_cb.load(Ordering::Relaxed) {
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
            run_loop.add_source(&loop_source, unsafe { kCFRunLoopCommonModes });
            event_tap.enable();
            debug!("macOS CGEventTap active");
            let _ = ready_tx.send(Ok(()));

            CFRunLoop::run_current();
        })
        .map_err(|e| DriverError::Platform(format!("failed to spawn capture thread: {e}")))?;

    ready_rx
        .recv()
        .map_err(|e| DriverError::Platform(format!("capture thread exited early: {e}")))??;

    Ok(CaptureHandle { swallowing })
}
