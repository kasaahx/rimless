use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, AtomicUsize, Ordering};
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
    InputEvent, KeyCode, KeyState, MouseButton, PhysicalKey, ScrollDelta, ScrollSource,
    RIMLESS_MAGIC_TAG,
};
use tracing::{debug, warn};

use crate::macos::cursor::{warp_cursor_fast, CGPointFfi};
use crate::macos::gesture::{
    CG_SCROLL_WHEEL_EVENT_MOMENTUM_PHASE, CG_SCROLL_WHEEL_EVENT_SCROLL_PHASE,
};
use crate::macos::keymap::{modifier_state_from_flags, scancode_to_physical_key};
use crate::safety::{monotonic_now_ms, CaptureSafety, EmergencyEscapeTracker};
use crate::{CaptureHandle, CapturedEvent, DriverError, Result};

type RawCGEventRef = *mut c_void;
/// Raw callback using `u32` for `ev_type` so undocumented CoreGraphics types like
/// `NSEventTypeGesture (29)` never cause invalid Rust enum discriminants.
type CGEventTapCallBack = unsafe extern "C" fn(
    proxy: CGEventTapProxy,
    ev_type: u32,
    event: RawCGEventRef,
    user_info: *mut c_void,
) -> RawCGEventRef;

const EV_LEFT_MOUSE_DOWN: u32 = CGEventType::LeftMouseDown as u32;
const EV_LEFT_MOUSE_UP: u32 = CGEventType::LeftMouseUp as u32;
const EV_RIGHT_MOUSE_DOWN: u32 = CGEventType::RightMouseDown as u32;
const EV_RIGHT_MOUSE_UP: u32 = CGEventType::RightMouseUp as u32;
const EV_MOUSE_MOVED: u32 = CGEventType::MouseMoved as u32;
const EV_LEFT_MOUSE_DRAGGED: u32 = CGEventType::LeftMouseDragged as u32;
const EV_RIGHT_MOUSE_DRAGGED: u32 = CGEventType::RightMouseDragged as u32;
const EV_KEY_DOWN: u32 = CGEventType::KeyDown as u32;
const EV_KEY_UP: u32 = CGEventType::KeyUp as u32;
const EV_FLAGS_CHANGED: u32 = CGEventType::FlagsChanged as u32;
const EV_SYSTEM_DEFINED: u32 = 14;
const EV_SCROLL_WHEEL: u32 = CGEventType::ScrollWheel as u32;
const EV_OTHER_MOUSE_DOWN: u32 = CGEventType::OtherMouseDown as u32;
const EV_OTHER_MOUSE_UP: u32 = CGEventType::OtherMouseUp as u32;
const EV_OTHER_MOUSE_DRAGGED: u32 = CGEventType::OtherMouseDragged as u32;
const EV_TAP_DISABLED_BY_TIMEOUT: u32 = CGEventType::TapDisabledByTimeout as u32;
const EV_TAP_DISABLED_BY_USER_INPUT: u32 = CGEventType::TapDisabledByUserInput as u32;

/// All macOS CoreGraphics gesture, swipe, smart-magnify, dock-control, and fluid-touch event
/// types (`18..=20` Rotate/BeginGesture/EndGesture, `29..=39` Gesture/DockControl/Swipe/
/// SmartMagnify/DirectTouch/FluidTouchGesture) that must be swallowed while sending remotely.
fn is_macos_gesture_event(ev_type: u32) -> bool {
    matches!(ev_type, 18..=20 | 29..=39)
}

const MACOS_GESTURE_EVENT_MASK: u64 = (1u64 << 18)
    | (1u64 << 19)
    | (1u64 << 20)
    | (1u64 << 29)
    | (1u64 << 30)
    | (1u64 << 31)
    | (1u64 << 32)
    | (1u64 << 33)
    | (1u64 << 34)
    | (1u64 << 35)
    | (1u64 << 36)
    | (1u64 << 37)
    | (1u64 << 38)
    | (1u64 << 39);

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
    fn CGEventTapIsEnabled(tap: *const c_void) -> bool;
    fn CGEventGetLocation(event: *const c_void) -> CGPointFfi;
    fn CGEventGetIntegerValueField(event: *const c_void, field: u32) -> i64;
    fn CGEventGetDoubleValueField(event: *const c_void, field: u32) -> f64;
    fn CGEventGetFlags(event: *const c_void) -> u64;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRetain(cf: *const c_void) -> *const c_void;
}

extern "C" {
    fn rimless_parse_sysdefined(
        cg_event: RawCGEventRef,
        out_key_type: *mut i32,
        out_is_down: *mut bool,
    ) -> bool;
    fn rimless_set_caps_lock_remap_sync(enabled: bool) -> bool;
    fn rimless_set_caps_lock_remap_async(enabled: bool);
    fn rimless_caps_lock_remap_is_active() -> bool;
}

static CAPTURE_LIVE: AtomicBool = AtomicBool::new(false);
static REMOTE_CAPS_ON: AtomicBool = AtomicBool::new(false);

/// Enables or disables temporary IOHID CapsLock -> F19 remapping while swallowing remote input.
/// Only arms when a live macOS capture tap is active; always permits disarming.
pub(crate) fn set_caps_lock_remap(enabled: bool) {
    if enabled && !CAPTURE_LIVE.load(Ordering::Acquire) {
        return;
    }
    if enabled {
        let local_caps = crate::macos::injector::get_lock_key_state().caps_lock;
        REMOTE_CAPS_ON.store(local_caps, Ordering::Release);
    }
    unsafe {
        rimless_set_caps_lock_remap_async(enabled);
    }
}

/// Synchronously strips Rimless's temporary CapsLock -> F19 mapping (used on startup self-heal,
/// clean shutdown, and panic recovery).
pub(crate) fn restore_caps_lock_remap_sync() {
    unsafe {
        let _ = rimless_set_caps_lock_remap_sync(false);
    }
}

fn nx_keytype_to_keycode(key_type: i32) -> Option<KeyCode> {
    match key_type {
        0 => Some(KeyCode::AudioVolumeUp),
        1 => Some(KeyCode::AudioVolumeDown),
        2 => Some(KeyCode::BrightnessUp),
        3 => Some(KeyCode::BrightnessDown),
        7 => Some(KeyCode::AudioVolumeMute),
        16 => Some(KeyCode::MediaPlayPause),
        17 | 19 => Some(KeyCode::MediaTrackNext),
        18 | 20 => Some(KeyCode::MediaTrackPrevious),
        _ => None,
    }
}

struct TapContext {
    tx: Sender<CapturedEvent>,
    safety: CaptureSafety,
    tap_port_ptr: Arc<AtomicUsize>,
    session_tap_port_ptr: Arc<AtomicUsize>,
    escape_tracker: Mutex<EmergencyEscapeTracker>,
    last_local_pt: Mutex<Option<(f64, f64)>>,
    last_caps_alpha: AtomicBool,
    caps_short_down: AtomicBool,
    caps_short_ms: AtomicU64,
    caps_f19_down_ms: AtomicU64,
    caps_f19_long_fired: AtomicBool,
    caps_last_switch_ms: AtomicU64,
    caps_short_suppressed: AtomicBool,
    /// Exact 8-bit bitmask of individual modifier keys actually forwarded while swallowing.
    swallow_phys_mods: AtomicU8,
    /// 4-bit family mask synthesized from keycode-less `EV_FLAGS_CHANGED` while swallowing.
    swallow_flags_mods: AtomicU8,
    /// 4-bit family mask synthesized on `EV_KEY_DOWN` when third-party tools (e.g. Logi Options+)
    /// stamp modifier flags directly onto a key event without preceding `FlagsChanged`.
    swallow_synth_mods: AtomicU8,
}

fn mod_key_bit(code: KeyCode) -> Option<u8> {
    match code {
        KeyCode::ControlLeft => Some(1 << 0),
        KeyCode::ControlRight => Some(1 << 1),
        KeyCode::AltLeft => Some(1 << 2),
        KeyCode::AltRight => Some(1 << 3),
        KeyCode::ShiftLeft => Some(1 << 4),
        KeyCode::ShiftRight => Some(1 << 5),
        KeyCode::SuperLeft => Some(1 << 6),
        KeyCode::SuperRight => Some(1 << 7),
        _ => None,
    }
}

fn phys_mods_to_family_mask(bits: u8) -> u8 {
    let mut mask = 0u8;
    if (bits & ((1 << 0) | (1 << 1))) != 0 {
        mask |= crate::MODIFIER_MASK_CTRL;
    }
    if (bits & ((1 << 2) | (1 << 3))) != 0 {
        mask |= crate::MODIFIER_MASK_ALT;
    }
    if (bits & ((1 << 4) | (1 << 5))) != 0 {
        mask |= crate::MODIFIER_MASK_SHIFT;
    }
    if (bits & ((1 << 6) | (1 << 7))) != 0 {
        mask |= crate::MODIFIER_MASK_SUPER;
    }
    mask
}

fn cg_flags_to_mod_mask(raw_flags: u64) -> u8 {
    let mut mask = 0u8;
    if (raw_flags & 0x0004_0000) != 0 {
        mask |= crate::MODIFIER_MASK_CTRL;
    }
    if (raw_flags & 0x0008_0000) != 0 {
        mask |= crate::MODIFIER_MASK_ALT;
    }
    if (raw_flags & 0x0002_0000) != 0 {
        mask |= crate::MODIFIER_MASK_SHIFT;
    }
    if (raw_flags & 0x0010_0000) != 0 {
        mask |= crate::MODIFIER_MASK_SUPER;
    }
    mask
}

fn emit_synthetic_mod_mask(ctx: &TapContext, mask: u8, state: KeyState, epoch: u64) {
    const MAP: [(u8, KeyCode); 4] = [
        (crate::MODIFIER_MASK_CTRL, KeyCode::ControlLeft),
        (crate::MODIFIER_MASK_ALT, KeyCode::AltLeft),
        (crate::MODIFIER_MASK_SHIFT, KeyCode::ShiftLeft),
        (crate::MODIFIER_MASK_SUPER, KeyCode::SuperLeft),
    ];
    for (bit, code) in MAP {
        if (mask & bit) != 0 {
            let mut ev = CapturedEvent::new(
                InputEvent::Key {
                    key: PhysicalKey::Code(code),
                    state,
                },
                None,
            );
            ev.capture_epoch = epoch;
            ctx.safety.forward_capture(&ctx.tx, ev);
        }
    }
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
    ev_type: u32,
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
        EV_LEFT_MOUSE_DOWN => InputEvent::MouseButton {
            button: MouseButton::Left,
            state: KeyState::Pressed,
        },
        EV_LEFT_MOUSE_UP => InputEvent::MouseButton {
            button: MouseButton::Left,
            state: KeyState::Released,
        },
        EV_RIGHT_MOUSE_DOWN => InputEvent::MouseButton {
            button: MouseButton::Right,
            state: KeyState::Pressed,
        },
        EV_RIGHT_MOUSE_UP => InputEvent::MouseButton {
            button: MouseButton::Right,
            state: KeyState::Released,
        },
        EV_OTHER_MOUSE_DOWN => InputEvent::MouseButton {
            button: other_mouse_button(raw_event),
            state: KeyState::Pressed,
        },
        EV_OTHER_MOUSE_UP => InputEvent::MouseButton {
            button: other_mouse_button(raw_event),
            state: KeyState::Released,
        },
        EV_MOUSE_MOVED
        | EV_LEFT_MOUSE_DRAGGED
        | EV_RIGHT_MOUSE_DRAGGED
        | EV_OTHER_MOUSE_DRAGGED => {
            // Prefer double-precision deltas to preserve smooth sub-pixel trackpad motion;
            // fall back to integer delta when double field is zero.
            let raw_dx = CGEventGetDoubleValueField(raw_event, EventField::MOUSE_EVENT_DELTA_X);
            let raw_dy = CGEventGetDoubleValueField(raw_event, EventField::MOUSE_EVENT_DELTA_Y);
            let mut dx = if raw_dx != 0.0 {
                raw_dx as f32
            } else {
                CGEventGetIntegerValueField(raw_event, EventField::MOUSE_EVENT_DELTA_X) as f32
            };
            let mut dy = if raw_dy != 0.0 {
                raw_dy as f32
            } else {
                CGEventGetIntegerValueField(raw_event, EventField::MOUSE_EVENT_DELTA_Y) as f32
            };
            if recently_warped {
                // Never compute fallback delta across a synthetic cursor warp, and suppress any
                // impossible warp-jump spike macOS may attach to the first post-warp event.
                if let Ok(mut guard) = last_local_pt.lock() {
                    *guard = if swallowing { None } else { Some((pt.x, pt.y)) };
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
        EV_SCROLL_WHEEL => {
            let is_continuous = CGEventGetIntegerValueField(
                raw_event,
                EventField::SCROLL_WHEEL_EVENT_IS_CONTINUOUS,
            ) != 0;
            let scroll_phase =
                CGEventGetIntegerValueField(raw_event, CG_SCROLL_WHEEL_EVENT_SCROLL_PHASE).max(0)
                    as u32;
            let momentum_phase =
                CGEventGetIntegerValueField(raw_event, CG_SCROLL_WHEEL_EVENT_MOMENTUM_PHASE).max(0)
                    as u32;

            let (source, delta) = if is_continuous {
                // `kCGScrollWheelEventPointDeltaAxis1/2` are integer pixel fields in CoreGraphics;
                // fall back to `FixedPtDelta` (16.16 double) if sub-pixel point delta truncated to 0.
                let pt_y = CGEventGetIntegerValueField(
                    raw_event,
                    EventField::SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS_1,
                ) as f32;
                let dy = if pt_y != 0.0 {
                    pt_y
                } else {
                    (CGEventGetDoubleValueField(
                        raw_event,
                        EventField::SCROLL_WHEEL_EVENT_FIXED_POINT_DELTA_AXIS_1,
                    ) * 10.0) as f32
                };
                // Standardize wire convention: positive dx scrolls right (matches Windows HWHEEL).
                let pt_x = CGEventGetIntegerValueField(
                    raw_event,
                    EventField::SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS_2,
                ) as f32;
                let dx = if pt_x != 0.0 {
                    -pt_x
                } else {
                    -(CGEventGetDoubleValueField(
                        raw_event,
                        EventField::SCROLL_WHEEL_EVENT_FIXED_POINT_DELTA_AXIS_2,
                    ) * 10.0) as f32
                };
                (ScrollSource::Trackpad, ScrollDelta::Pixel { dx, dy })
            } else {
                let dy = CGEventGetIntegerValueField(
                    raw_event,
                    EventField::SCROLL_WHEEL_EVENT_DELTA_AXIS_1,
                ) as f32;
                let dx = -(CGEventGetIntegerValueField(
                    raw_event,
                    EventField::SCROLL_WHEEL_EVENT_DELTA_AXIS_2,
                ) as f32);
                (ScrollSource::MouseWheel, ScrollDelta::Line { dx, dy })
            };

            if scroll_phase != 0 || momentum_phase != 0 {
                InputEvent::ScrollPhased {
                    source,
                    delta,
                    scroll_phase,
                    momentum_phase,
                }
            } else {
                InputEvent::Scroll { source, delta }
            }
        }
        EV_KEY_DOWN => {
            let sc =
                CGEventGetIntegerValueField(raw_event, EventField::KEYBOARD_EVENT_KEYCODE) as u32;
            InputEvent::Key {
                key: scancode_to_physical_key(sc),
                state: KeyState::Pressed,
            }
        }
        EV_KEY_UP => {
            let sc =
                CGEventGetIntegerValueField(raw_event, EventField::KEYBOARD_EVENT_KEYCODE) as u32;
            InputEvent::Key {
                key: scancode_to_physical_key(sc),
                state: KeyState::Released,
            }
        }
        EV_FLAGS_CHANGED => {
            let sc =
                CGEventGetIntegerValueField(raw_event, EventField::KEYBOARD_EVENT_KEYCODE) as u32;
            let key = scancode_to_physical_key(sc);
            let raw_flags = CGEventGetFlags(raw_event);
            let state = modifier_state_from_flags(key, raw_flags)?;
            InputEvent::Key { key, state }
        }
        _ => return None,
    };

    let mut captured = CapturedEvent::new(event, pointer_abs);
    if matches!(
        ev_type,
        EV_MOUSE_MOVED | EV_LEFT_MOUSE_DRAGGED | EV_RIGHT_MOUSE_DRAGGED | EV_OTHER_MOUSE_DRAGGED
    ) {
        captured.modifier_mask = Some(cg_flags_to_mod_mask(CGEventGetFlags(raw_event)));
    }
    Some(captured)
}

/// Raw CoreGraphics event tap callback returning a true `NULL` pointer when suppressing events.
unsafe extern "C" fn raw_event_tap_callback(
    _proxy: CGEventTapProxy,
    ev_type: u32,
    raw_event: RawCGEventRef,
    user_info: *mut c_void,
) -> RawCGEventRef {
    if user_info.is_null() {
        return raw_event;
    }
    let ctx = &*(user_info as *const TapContext);

    // Auto-recover if macOS temporarily disabled either the HID or Session tap due to load.
    if ev_type == EV_TAP_DISABLED_BY_TIMEOUT || ev_type == EV_TAP_DISABLED_BY_USER_INPUT {
        let hid_ptr = ctx.tap_port_ptr.load(Ordering::Acquire) as *const c_void;
        let session_ptr = ctx.session_tap_port_ptr.load(Ordering::Acquire) as *const c_void;
        warn!(ev_type, "CGEventTap disabled by macOS; re-enabling");
        if !hid_ptr.is_null() {
            CGEventTapEnable(hid_ptr, true);
        }
        if !session_ptr.is_null() {
            CGEventTapEnable(session_ptr, true);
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

    // Multi-touch trackpad gesture events (`18..=20`, `29..=39` including Gesture, DockControl,
    // Swipe, SmartMagnify, and fluid-touch Notification Center events):
    // - While local or receiving, pass straight through untouched so local gestures and
    //   remotely injected DockSwipes reach macOS Dock cleanly.
    // - While swallowing (Sending), swallow locally so Mission Control / Spaces / Notification
    //   Center never trigger on the sending Mac!
    if is_macos_gesture_event(ev_type) {
        if !swallowing_now {
            return raw_event;
        }
        return std::ptr::null_mut();
    }

    // macOS media & brightness keys (`NSEventTypeSystemDefined`, subtype 8) are delivered
    // outside normal `KeyDown`/`KeyUp`. Pass through locally, forward & swallow when remote.
    if ev_type == EV_SYSTEM_DEFINED {
        if !swallowing_now {
            return raw_event;
        }
        let mut key_type: i32 = 0;
        let mut is_down = false;
        if rimless_parse_sysdefined(raw_event, &mut key_type, &mut is_down) {
            if let Some(code) = nx_keytype_to_keycode(key_type) {
                let mut captured = CapturedEvent::new(
                    InputEvent::Key {
                        key: PhysicalKey::Code(code),
                        state: if is_down {
                            KeyState::Pressed
                        } else {
                            KeyState::Released
                        },
                    },
                    None,
                );
                captured.capture_epoch = ctx.safety.capture_epoch();
                ctx.safety.forward_capture(&ctx.tx, captured);
                return std::ptr::null_mut();
            }
        }
        return raw_event;
    }

    // While swallowing remote input, IOHID remaps physical CapsLock -> F19 (`0x50`) so macOS
    // HIToolbox never consumes CapsLock locally. Translate F19 press/release back into a clean
    // short-tap `InputSourceSwitch` (< 350ms when CapsLock-IME is enabled) or long-press `CapsLock`.
    if swallowing_now
        && matches!(ev_type, EV_KEY_DOWN | EV_KEY_UP)
        && rimless_caps_lock_remap_is_active()
    {
        let sc = CGEventGetIntegerValueField(raw_event, EventField::KEYBOARD_EVENT_KEYCODE) as u32;
        if sc == 0x50 {
            if ev_type == EV_KEY_DOWN {
                let is_repeat =
                    CGEventGetIntegerValueField(raw_event, EventField::KEYBOARD_EVENT_AUTOREPEAT)
                        != 0;
                if !is_repeat {
                    ctx.caps_f19_down_ms.store(now_ms, Ordering::Release);
                    ctx.caps_f19_long_fired.store(false, Ordering::Release);
                } else if !ctx.caps_f19_long_fired.load(Ordering::Acquire) {
                    let down_ms = ctx.caps_f19_down_ms.load(Ordering::Acquire);
                    if down_ms > 0 && now_ms.saturating_sub(down_ms) >= 350 {
                        ctx.caps_f19_long_fired.store(true, Ordering::Release);
                        let next_on = !REMOTE_CAPS_ON.load(Ordering::Acquire);
                        REMOTE_CAPS_ON.store(next_on, Ordering::Release);
                        ctx.last_caps_alpha.store(next_on, Ordering::Release);
                        let mut captured = CapturedEvent::new(
                            InputEvent::Key {
                                key: PhysicalKey::Code(KeyCode::CapsLock),
                                state: if next_on {
                                    KeyState::Pressed
                                } else {
                                    KeyState::Released
                                },
                            },
                            None,
                        );
                        captured.capture_epoch = ctx.safety.capture_epoch();
                        ctx.safety.forward_capture(&ctx.tx, captured);
                    }
                }
            } else {
                let down_ms = ctx.caps_f19_down_ms.swap(0, Ordering::AcqRel);
                let already_fired = ctx.caps_f19_long_fired.swap(false, Ordering::AcqRel);
                if down_ms > 0 && !already_fired {
                    let held_ms = now_ms.saturating_sub(down_ms);
                    let epoch = ctx.safety.capture_epoch();
                    let caps_currently_on = REMOTE_CAPS_ON.load(Ordering::Acquire);
                    if !caps_currently_on && held_ms < 350 {
                        // Debounce rapid bounce/chatter so one physical tap never switches twice.
                        let prev = ctx.caps_last_switch_ms.load(Ordering::Acquire);
                        if now_ms.saturating_sub(prev) >= 180 {
                            ctx.caps_last_switch_ms.store(now_ms, Ordering::Release);
                            // Let the receiver decide whether a short CapsLock tap switches its
                            // input source or toggles CapsLock based on enabled non-ASCII sources.
                            for state in [KeyState::Pressed, KeyState::Released] {
                                let mut captured = CapturedEvent::new(
                                    InputEvent::Key {
                                        key: PhysicalKey::Code(KeyCode::InputSourceSwitch),
                                        state,
                                    },
                                    None,
                                );
                                captured.capture_epoch = epoch;
                                ctx.safety.forward_capture(&ctx.tx, captured);
                            }
                        }
                    } else {
                        let next_on = !caps_currently_on;
                        REMOTE_CAPS_ON.store(next_on, Ordering::Release);
                        ctx.last_caps_alpha.store(next_on, Ordering::Release);
                        let mut captured = CapturedEvent::new(
                            InputEvent::Key {
                                key: PhysicalKey::Code(KeyCode::CapsLock),
                                state: if next_on {
                                    KeyState::Pressed
                                } else {
                                    KeyState::Released
                                },
                            },
                            None,
                        );
                        captured.capture_epoch = epoch;
                        ctx.safety.forward_capture(&ctx.tx, captured);
                    }
                }
            }
            return std::ptr::null_mut();
        }
    }

    // macOS CapsLock short-press with "Use Caps Lock to switch ABC/IME" leaves `AlphaShift`
    // unset on `FlagsChanged (0x39)`. Detect that tap and emit `InputSourceSwitch` instead of
    // dropping it as a duplicate `CapsLock::Released`.
    if ev_type == EV_FLAGS_CHANGED && !rimless_caps_lock_remap_is_active() {
        let sc = CGEventGetIntegerValueField(raw_event, EventField::KEYBOARD_EVENT_KEYCODE) as u32;
        if sc == 0x39 {
            let alpha_on = (CGEventGetFlags(raw_event) & 0x0001_0000) != 0;
            let prev_alpha = ctx.last_caps_alpha.swap(alpha_on, Ordering::AcqRel);
            if swallowing_now && !alpha_on && !prev_alpha {
                let prev_ms = ctx.caps_short_ms.load(Ordering::Acquire);
                let is_release = ctx.caps_short_down.load(Ordering::Acquire)
                    && now_ms.saturating_sub(prev_ms) < 300;
                if is_release {
                    ctx.caps_short_down.store(false, Ordering::Release);
                    if ctx.caps_short_suppressed.swap(false, Ordering::AcqRel) {
                        return std::ptr::null_mut();
                    }
                    let mut captured = CapturedEvent::new(
                        InputEvent::Key {
                            key: PhysicalKey::Code(KeyCode::InputSourceSwitch),
                            state: KeyState::Released,
                        },
                        None,
                    );
                    captured.capture_epoch = ctx.safety.capture_epoch();
                    ctx.safety.forward_capture(&ctx.tx, captured);
                    return std::ptr::null_mut();
                } else {
                    ctx.caps_short_down.store(true, Ordering::Release);
                    ctx.caps_short_ms.store(now_ms, Ordering::Release);
                    let last_sw = ctx.caps_last_switch_ms.load(Ordering::Acquire);
                    if now_ms.saturating_sub(last_sw) < 180 {
                        // Mark suppressed so the matching key-up resets `caps_short_down`
                        // cleanly without inverting press/release phase.
                        ctx.caps_short_suppressed.store(true, Ordering::Release);
                        return std::ptr::null_mut();
                    }
                    ctx.caps_short_suppressed.store(false, Ordering::Release);
                    ctx.caps_last_switch_ms.store(now_ms, Ordering::Release);
                    let mut captured = CapturedEvent::new(
                        InputEvent::Key {
                            key: PhysicalKey::Code(KeyCode::InputSourceSwitch),
                            state: KeyState::Pressed,
                        },
                        None,
                    );
                    captured.capture_epoch = ctx.safety.capture_epoch();
                    ctx.safety.forward_capture(&ctx.tx, captured);
                    return std::ptr::null_mut();
                }
            }
            if !swallowing_now {
                ctx.caps_short_down.store(false, Ordering::Release);
                ctx.caps_short_suppressed.store(false, Ordering::Release);
            }
        }
    }

    if !swallowing_now {
        ctx.swallow_phys_mods.store(0, Ordering::Release);
        ctx.swallow_flags_mods.store(0, Ordering::Release);
        ctx.swallow_synth_mods.store(0, Ordering::Release);
    }

    let recently_warped = ctx.safety.recently_warped(now_ms, 40);

    if let Some(mut captured) = convert_event(
        ev_type,
        raw_event,
        swallowing_now,
        recently_warped,
        &ctx.last_local_pt,
    ) {
        let epoch = ctx.safety.capture_epoch();
        captured.capture_epoch = epoch;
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
                return std::ptr::null_mut();
            }
        }

        // While a 3-finger multitouch swipe is active during remote control, drop stray pointer
        // jitter so cursor warps never fight Dock's Spaces / Mission Control animation.
        if swallowing_now
            && ctx.safety.multitouch_active.load(Ordering::Acquire)
            && matches!(captured.event, InputEvent::MouseMoveRel { .. })
        {
            return std::ptr::null_mut();
        }

        // Track individual modifier keys we actually forward so synthetic flag synthesis
        // never gets suppressed by dropped/malformed `EV_FLAGS_CHANGED` events.
        let mut is_forwarded_mod = false;
        if swallowing_now {
            if let InputEvent::Key {
                key: PhysicalKey::Code(code),
                state,
            } = captured.event
            {
                if let Some(bit) = mod_key_bit(code) {
                    is_forwarded_mod = true;
                    if state.is_pressed() {
                        ctx.swallow_phys_mods.fetch_or(bit, Ordering::AcqRel);
                    } else {
                        ctx.swallow_phys_mods.fetch_and(!bit, Ordering::AcqRel);
                    }
                }
            }
        }

        // Synthesize missing modifiers when third-party tools (Logi Options+, BetterTouchTool,
        // macro pads) post shortcuts like Ctrl+Left with modifier flags stamped on `KeyDown`
        // without preceding `FlagsChanged` events.
        let mut release_synth_after: u8 = 0;
        if swallowing_now && !is_forwarded_mod && matches!(ev_type, EV_KEY_DOWN | EV_KEY_UP) {
            let event_mods = cg_flags_to_mod_mask(CGEventGetFlags(raw_event));
            let held_family =
                phys_mods_to_family_mask(ctx.swallow_phys_mods.load(Ordering::Acquire))
                    | ctx.swallow_flags_mods.load(Ordering::Acquire);
            if ev_type == EV_KEY_DOWN {
                let extra = event_mods & !held_family;
                let prev_synth = ctx.swallow_synth_mods.swap(extra, Ordering::AcqRel);
                let stale = prev_synth & !extra;
                if stale != 0 {
                    emit_synthetic_mod_mask(ctx, stale, KeyState::Released, epoch);
                }
                let needed = extra & !prev_synth;
                if needed != 0 {
                    emit_synthetic_mod_mask(ctx, needed, KeyState::Pressed, epoch);
                }
            } else {
                release_synth_after = ctx.swallow_synth_mods.swap(0, Ordering::AcqRel);
            }
        }

        // Strictly non-blocking send to keep EventTap callback < 10us.
        ctx.safety.forward_capture(&ctx.tx, captured);

        if release_synth_after != 0 {
            emit_synthetic_mod_mask(ctx, release_synth_after, KeyState::Released, epoch);
        }
    } else if swallowing_now && ev_type == EV_FLAGS_CHANGED {
        // Synthetic `FlagsChanged` with a dummy/non-modifier keycode (e.g. 0x00 or 0xFFFF):
        // diff device-independent modifier flags and synthesize Press/Release so subsequent
        // chord keys inherit the modifier even though macOS never saw the swallowed event.
        let epoch = ctx.safety.capture_epoch();
        let event_mods = cg_flags_to_mod_mask(CGEventGetFlags(raw_event));
        let phys_family = phys_mods_to_family_mask(ctx.swallow_phys_mods.load(Ordering::Acquire));
        let desired = event_mods & !phys_family;
        let prev = ctx.swallow_flags_mods.swap(desired, Ordering::AcqRel);
        let released = prev & !desired;
        if released != 0 {
            emit_synthetic_mod_mask(ctx, released, KeyState::Released, epoch);
        }
        let pressed = desired & !prev;
        if pressed != 0 {
            emit_synthetic_mod_mask(ctx, pressed, KeyState::Pressed, epoch);
        }
    }

    if ctx.safety.swallowing.load(Ordering::Acquire) {
        if matches!(
            ev_type,
            EV_MOUSE_MOVED
                | EV_LEFT_MOUSE_DRAGGED
                | EV_RIGHT_MOUSE_DRAGGED
                | EV_OTHER_MOUSE_DRAGGED
        ) {
            if let Some((ax, ay)) = ctx.safety.cursor_anchor() {
                let pt = CGEventGetLocation(raw_event);
                if (pt.x - ax as f64).abs() > 2.0 || (pt.y - ay as f64).abs() > 2.0 {
                    // Keep the HID tap strictly non-blocking: only issue a single fast warp here;
                    // cursor disassociation maintenance runs off-callback in the daemon timer.
                    ctx.safety.mark_warp();
                    warp_cursor_fast(ax as f64, ay as f64);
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
    let (ready_tx, ready_rx) = crossbeam_channel::bounded::<Result<(usize, usize, usize)>>(1);

    thread::Builder::new()
        .name("rimless-macos-tap".into())
        .spawn(move || {
            let interests: [u32; 15] = [
                EV_LEFT_MOUSE_DOWN,
                EV_LEFT_MOUSE_UP,
                EV_RIGHT_MOUSE_DOWN,
                EV_RIGHT_MOUSE_UP,
                EV_MOUSE_MOVED,
                EV_LEFT_MOUSE_DRAGGED,
                EV_RIGHT_MOUSE_DRAGGED,
                EV_KEY_DOWN,
                EV_KEY_UP,
                EV_FLAGS_CHANGED,
                EV_SYSTEM_DEFINED,
                EV_SCROLL_WHEEL,
                EV_OTHER_MOUSE_DOWN,
                EV_OTHER_MOUSE_UP,
                EV_OTHER_MOUSE_DRAGGED,
            ];
            let event_mask: u64 = interests
                .iter()
                .fold(MACOS_GESTURE_EVENT_MASK, |mask, &et| mask | (1u64 << et));
            let session_gesture_mask: u64 = MACOS_GESTURE_EVENT_MASK;

            let tap_port_ptr = Arc::new(AtomicUsize::new(0));
            let session_tap_port_ptr = Arc::new(AtomicUsize::new(0));
            let ctx = Box::new(TapContext {
                tx,
                safety: safety_for_thread,
                tap_port_ptr: Arc::clone(&tap_port_ptr),
                session_tap_port_ptr: Arc::clone(&session_tap_port_ptr),
                escape_tracker: Mutex::new(EmergencyEscapeTracker::new()),
                last_local_pt: Mutex::new(None),
                last_caps_alpha: AtomicBool::new(
                    crate::macos::injector::get_lock_key_state().caps_lock,
                ),
                caps_short_down: AtomicBool::new(false),
                caps_short_ms: AtomicU64::new(0),
                caps_f19_down_ms: AtomicU64::new(0),
                caps_f19_long_fired: AtomicBool::new(false),
                caps_last_switch_ms: AtomicU64::new(0),
                caps_short_suppressed: AtomicBool::new(false),
                swallow_phys_mods: AtomicU8::new(0),
                swallow_flags_mods: AtomicU8::new(0),
                swallow_synth_mods: AtomicU8::new(0),
            });
            let ctx_ptr = Box::into_raw(ctx);

            // Insert at the tail of `kCGHIDEventTap` so third-party HID remappers (Logi Options+,
            // BetterTouchTool, Karabiner, LinearMouse) finish rewriting keycodes/modifier flags
            // before Rimless captures and swallows them ahead of WindowServer / Dock / apps.
            let mach_port_ref = unsafe {
                CGEventTapCreate(
                    CGEventTapLocation::HID,
                    CGEventTapPlacement::TailAppendEventTap,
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

            // Companion Session-level tap specifically for WindowServer-synthesized
            // `CGEventType = 29` (Gesture) and `30` (DockControl) right before Dock sees them.
            let session_tap_ref = unsafe {
                CGEventTapCreate(
                    CGEventTapLocation::Session,
                    CGEventTapPlacement::HeadInsertEventTap,
                    CGEventTapOptions::Default,
                    session_gesture_mask,
                    raw_event_tap_callback,
                    ctx_ptr as *mut c_void,
                )
            };
            let session_mach_port = if !session_tap_ref.is_null() {
                Some(unsafe { CFMachPort::wrap_under_create_rule(session_tap_ref) })
            } else {
                None
            };

            let Ok(loop_source) = mach_port.create_runloop_source(0) else {
                unsafe {
                    drop(session_mach_port);
                    drop(mach_port);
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
            let _session_source = session_mach_port
                .as_ref()
                .and_then(|sp| sp.create_runloop_source(0).ok())
                .inspect(|src| {
                    run_loop.add_source(src, unsafe { kCFRunLoopCommonModes });
                });
            let session_tap_port_raw = session_mach_port
                .as_ref()
                .map(|sp| sp.as_concrete_TypeRef() as usize)
                .unwrap_or(0);
            session_tap_port_ptr.store(session_tap_port_raw, Ordering::Release);
            unsafe {
                // Retain both CFMachPortRefs for `CaptureHandle` so `ensure_tap_enabled` and
                // `stop_capture_handle` can never dereference freed ports if the tap thread exits.
                CFRetain(mach_port_raw as *const c_void);
                if session_tap_port_raw != 0 {
                    CFRetain(session_tap_port_raw as *const c_void);
                }
                CGEventTapEnable(mach_port_raw as *const c_void, true);
                if session_tap_port_raw != 0 {
                    CGEventTapEnable(session_tap_port_raw as *const c_void, true);
                }
            }
            debug!("macOS CGEventTap active (HID input + Session DockControl 29/30)");
            // Self-heal if a prior process crash left our temporary CapsLock -> F19 mapping behind.
            restore_caps_lock_remap_sync();
            CAPTURE_LIVE.store(true, Ordering::Release);
            let _ = ready_tx.send(Ok((run_loop_raw, mach_port_raw, session_tap_port_raw)));

            CFRunLoop::run_current();
            CAPTURE_LIVE.store(false, Ordering::Release);
            restore_caps_lock_remap_sync();
            unsafe {
                CGEventTapEnable(mach_port_raw as *const c_void, false);
                if let Some(ref sp) = session_mach_port {
                    CGEventTapEnable(sp.as_concrete_TypeRef() as *const c_void, false);
                }
                drop(session_mach_port);
                drop(mach_port);
                drop(Box::from_raw(ctx_ptr));
            }
            debug!("macOS CGEventTap stopped");
        })
        .map_err(|e| DriverError::Platform(format!("failed to spawn capture thread: {e}")))?;

    let (run_loop_raw, tap_port_raw, session_tap_port_raw) = ready_rx
        .recv()
        .map_err(|e| DriverError::Platform(format!("capture thread exited early: {e}")))??;

    Ok(CaptureHandle {
        safety,
        run_loop_raw,
        tap_port_raw,
        session_tap_port_raw,
    })
}

/// Checks whether macOS disabled either event tap (e.g. during display sleep / screen lock)
/// and re-enables them immediately so capture resumes automatically after wake.
pub(crate) fn ensure_tap_enabled(tap_port_raw: usize, session_tap_port_raw: usize) -> bool {
    let mut reenabled = false;
    unsafe {
        if tap_port_raw != 0 && !CGEventTapIsEnabled(tap_port_raw as *const c_void) {
            CGEventTapEnable(tap_port_raw as *const c_void, true);
            reenabled = true;
        }
        if session_tap_port_raw != 0 && !CGEventTapIsEnabled(session_tap_port_raw as *const c_void)
        {
            CGEventTapEnable(session_tap_port_raw as *const c_void, true);
            reenabled = true;
        }
    }
    reenabled
}

pub(crate) fn stop_capture_handle(
    run_loop_raw: usize,
    tap_port_raw: usize,
    session_tap_port_raw: usize,
) {
    unsafe {
        if tap_port_raw != 0 {
            CGEventTapEnable(tap_port_raw as *const c_void, false);
        }
        if session_tap_port_raw != 0 {
            CGEventTapEnable(session_tap_port_raw as *const c_void, false);
        }
        if run_loop_raw != 0 {
            CFRunLoopStop(run_loop_raw as CFRunLoopRef);
            CFRelease(run_loop_raw as *const c_void);
        }
        if tap_port_raw != 0 {
            CFRelease(tap_port_raw as *const c_void);
        }
        if session_tap_port_raw != 0 {
            CFRelease(session_tap_port_raw as *const c_void);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caps_lock_hid_remap_roundtrip_restores_clean_state() {
        unsafe {
            let _ = rimless_set_caps_lock_remap_sync(true);
            assert!(rimless_set_caps_lock_remap_sync(false));
            assert!(!rimless_caps_lock_remap_is_active());
        }
    }
}
