use std::collections::BTreeSet;
use std::ffi::c_char;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

static INJECTED_CAPS_LOCK: AtomicBool = AtomicBool::new(false);
static LAST_INPUT_SWITCH_MS: AtomicU64 = AtomicU64::new(0);

use core_graphics::event::{
    CGEvent, CGEventFlags, CGEventTapLocation, CGEventType, CGMouseButton, EventField,
    ScrollEventUnit,
};
use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
use core_graphics::geometry::CGPoint;
use rimless_proto::{
    GesturePhase, InputEvent, KeyCode, KeyState, LogicalRect, MouseButton, PhysicalKey,
    ScrollDelta, SwipeDirection, TrackpadGesture, RIMLESS_MAGIC_TAG,
};

use crate::macos::cursor::{current_cursor_pos, disable_warp_suppression, warp_cursor_fast};
use crate::macos::gesture::{
    is_notification_center_open, post_magnification, post_navigation_swipe, post_rotation,
    post_smart_magnify, post_synthesized_dock_swipe, toggle_notification_center,
    trigger_app_expose, trigger_launchpad, trigger_mission_control, trigger_show_desktop,
    CG_SCROLL_WHEEL_EVENT_IS_DIRECTION_INVERTED, CG_SCROLL_WHEEL_EVENT_MOMENTUM_PHASE,
    CG_SCROLL_WHEEL_EVENT_SCROLL_COUNT, CG_SCROLL_WHEEL_EVENT_SCROLL_PHASE,
};
use crate::macos::keymap::physical_key_to_scancode;
use crate::{DriverError, Result};

/// macOS default multi-click detection thresholds (matches standard AppKit/HID behavior).
const MULTI_CLICK_INTERVAL: Duration = Duration::from_millis(500);
const MULTI_CLICK_MAX_DISTANCE_PX: f64 = 5.0;

#[derive(Debug, Default)]
struct ClickTracker {
    last_time: Option<Instant>,
    last_button: Option<MouseButton>,
    last_pos: (f64, f64),
    count: i64,
}

impl ClickTracker {
    fn on_press(&mut self, button: MouseButton, pos: (f64, f64), now: Instant) -> i64 {
        let same_btn = self.last_button == Some(button);
        let within_time = self
            .last_time
            .is_some_and(|prev| now.saturating_duration_since(prev) <= MULTI_CLICK_INTERVAL);
        let dx = pos.0 - self.last_pos.0;
        let dy = pos.1 - self.last_pos.1;
        let within_dist = (dx * dx + dy * dy).sqrt() <= MULTI_CLICK_MAX_DISTANCE_PX;

        if same_btn && within_time && within_dist {
            self.count = self.count.saturating_add(1);
        } else {
            self.count = 1;
        }
        self.last_time = Some(now);
        self.last_button = Some(button);
        self.last_pos = pos;
        self.count
    }

    fn on_release(&self, button: MouseButton) -> i64 {
        if self.last_button == Some(button) {
            self.count.max(1)
        } else {
            1
        }
    }

    fn active_drag_count(&self) -> i64 {
        self.count.max(1)
    }

    fn reset(&mut self) {
        self.last_time = None;
        self.last_button = None;
        self.count = 0;
    }
}

/// Semantic action emitted during or at the end of a phased horizontal two-finger trackpad swipe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TwoFingerSwipeAction {
    None,
    /// Mid-swipe rightward travel crossed `MIN_DISMISS_NC_PX` (~24px) — check once whether
    /// Notification Center is open and dismiss it immediately without waiting for finger lift.
    CheckDismissNcMidSwipe,
    /// Deliberate rightward two-finger swipe completed (`Ended`): dismisses an open Notification
    /// Center if not yet checked, or posts browser Back when `qualifies_for_nav` is `true`.
    SwipeRight {
        qualifies_for_nav: bool,
    },
    /// Deliberate leftward two-finger swipe completed (`Ended`) -> browser Forward navigation.
    SwipeLeftNav,
}

/// Detects deliberate horizontal two-finger trackpad swipes (`MayBegin/Began -> Changed -> Ended`)
/// to drive native macOS `NSEventTypeSwipe` Back/Forward navigation and immediate mid-swipe
/// Notification Center dismissal without requiring unforgeable hardware `NSTouch` objects.
#[derive(Debug, Default)]
struct TwoFingerSwipeTracker {
    active: bool,
    accum_mac_dx: f32,
    accum_dy: f32,
    /// Whether we already probed `is_notification_center_open()` during this gesture.
    nc_checked: bool,
    /// Whether Notification Center was dismissed mid-swipe (suppresses Ended browser Back).
    nc_dismissed: bool,
}

impl TwoFingerSwipeTracker {
    /// Minimum horizontal travel (px) for a deliberate browser back/forward swipe.
    const MIN_SWIPE_PX: f32 = 60.0;
    /// Horizontal travel must dominate vertical travel by at least this ratio for navigation.
    const AXIS_RATIO: f32 = 2.5;
    /// Responsive rightward threshold (px) to dismiss an already-open Notification Center mid-swipe.
    const MIN_DISMISS_NC_PX: f32 = 24.0;
    const DISMISS_NC_AXIS_RATIO: f32 = 1.8;

    fn mark_nc_dismissed(&mut self) {
        self.nc_checked = true;
        self.nc_dismissed = true;
    }

    fn mark_nc_checked_closed(&mut self) {
        self.nc_checked = true;
    }

    /// Feeds one phased continuous scroll step (`mac_dx > 0` = swiping fingers right).
    fn feed(&mut self, scroll_phase: u32, mac_dx: f32, dy: f32) -> TwoFingerSwipeAction {
        match scroll_phase {
            128 | 1 => {
                // MayBegin (128) or Began (1)
                self.active = true;
                self.accum_mac_dx = mac_dx;
                self.accum_dy = dy;
                self.nc_checked = false;
                self.nc_dismissed = false;
                TwoFingerSwipeAction::None
            }
            2 => {
                // Changed (2)
                if !self.active {
                    self.active = true;
                    self.accum_mac_dx = 0.0;
                    self.accum_dy = 0.0;
                    self.nc_checked = false;
                    self.nc_dismissed = false;
                }
                self.accum_mac_dx += mac_dx;
                self.accum_dy += dy;
                if !self.nc_checked
                    && self.accum_mac_dx >= Self::MIN_DISMISS_NC_PX
                    && self.accum_mac_dx >= self.accum_dy.abs() * Self::DISMISS_NC_AXIS_RATIO
                {
                    self.nc_checked = true;
                    return TwoFingerSwipeAction::CheckDismissNcMidSwipe;
                }
                TwoFingerSwipeAction::None
            }
            4 => {
                // Ended (4)
                let dx = self.accum_mac_dx;
                let abs_dy = self.accum_dy.abs();
                let dismissed = self.nc_dismissed;
                let result = if dismissed {
                    TwoFingerSwipeAction::None
                } else if self.active
                    && dx >= Self::MIN_DISMISS_NC_PX
                    && dx >= abs_dy * Self::DISMISS_NC_AXIS_RATIO
                {
                    let qualifies_for_nav =
                        dx >= Self::MIN_SWIPE_PX && dx >= abs_dy * Self::AXIS_RATIO;
                    TwoFingerSwipeAction::SwipeRight { qualifies_for_nav }
                } else if self.active
                    && dx <= -Self::MIN_SWIPE_PX
                    && dx.abs() >= abs_dy * Self::AXIS_RATIO
                {
                    TwoFingerSwipeAction::SwipeLeftNav
                } else {
                    TwoFingerSwipeAction::None
                };
                self.reset();
                result
            }
            8 => {
                // Cancelled (8)
                self.reset();
                TwoFingerSwipeAction::None
            }
            _ => TwoFingerSwipeAction::None,
        }
    }

    fn reset(&mut self) {
        self.active = false;
        self.accum_mac_dx = 0.0;
        self.accum_dy = 0.0;
        self.nc_checked = false;
        self.nc_dismissed = false;
    }
}

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    fn IOServiceMatching(name: *const c_char) -> *const std::ffi::c_void;
    fn IOServiceGetMatchingService(main_port: u32, matching: *const std::ffi::c_void) -> u32;
    fn IOServiceOpen(service: u32, owning_task: u32, r#type: u32, connect: *mut u32) -> i32;
    fn IOServiceClose(connect: u32) -> i32;
    fn IOObjectRelease(object: u32) -> i32;
    fn IOHIDGetModifierLockState(handle: u32, selector: i32, state: *mut bool) -> i32;
    fn IOHIDSetModifierLockState(handle: u32, selector: i32, state: bool) -> i32;
}

extern "C" {
    fn mach_task_self() -> u32;
    fn rimless_post_sysdefined(key_type: i32, is_down: bool, magic_tag: i64) -> bool;
    fn rimless_caps_lock_switches_input_source() -> bool;
    fn rimless_switch_macos_input_source(magic_tag: i64) -> bool;
    fn rimless_caps_lock_enter_ascii_if_needed(magic_tag: i64);
    fn rimless_caps_lock_restore_ime_if_needed(magic_tag: i64);
}

fn keycode_to_nx_keytype(code: KeyCode) -> Option<i32> {
    match code {
        KeyCode::AudioVolumeUp => Some(0),
        KeyCode::AudioVolumeDown => Some(1),
        KeyCode::BrightnessUp => Some(2),
        KeyCode::BrightnessDown => Some(3),
        KeyCode::AudioVolumeMute => Some(7),
        KeyCode::MediaPlayPause => Some(16),
        KeyCode::MediaTrackNext => Some(17),
        KeyCode::MediaTrackPrevious => Some(18),
        _ => None,
    }
}

/// Reads the real macOS HID CapsLock state via IOKit `IOHIDGetModifierLockState`.
pub fn get_lock_key_state() -> crate::LockKeyStates {
    const K_IOHID_PARAM_CONNECT_TYPE: u32 = 1;
    const K_IOHID_CAPS_LOCK_STATE: i32 = 1;
    let mut caps_lock = false;
    unsafe {
        let matching = IOServiceMatching(c"IOHIDSystem".as_ptr());
        if !matching.is_null() {
            let service = IOServiceGetMatchingService(0, matching);
            if service != 0 {
                let mut conn: u32 = 0;
                if IOServiceOpen(
                    service,
                    mach_task_self(),
                    K_IOHID_PARAM_CONNECT_TYPE,
                    &mut conn,
                ) == 0
                    && conn != 0
                {
                    let mut state = false;
                    if IOHIDGetModifierLockState(conn, K_IOHID_CAPS_LOCK_STATE, &mut state) == 0 {
                        caps_lock = state;
                    }
                    let _ = IOServiceClose(conn);
                }
                let _ = IOObjectRelease(service);
            }
        }
    }
    crate::LockKeyStates {
        caps_lock,
        num_lock: false,
        scroll_lock: false,
    }
}

/// Synchronizes macOS HID CapsLock state to match `target.caps_lock`.
pub fn sync_lock_key_state(target: crate::LockKeyStates) {
    const K_IOHID_PARAM_CONNECT_TYPE: u32 = 1;
    const K_IOHID_CAPS_LOCK_STATE: i32 = 1;
    INJECTED_CAPS_LOCK.store(target.caps_lock, Ordering::Release);
    unsafe {
        let matching = IOServiceMatching(c"IOHIDSystem".as_ptr());
        if matching.is_null() {
            return;
        }
        let service = IOServiceGetMatchingService(0, matching);
        if service == 0 {
            return;
        }
        let mut conn: u32 = 0;
        if IOServiceOpen(
            service,
            mach_task_self(),
            K_IOHID_PARAM_CONNECT_TYPE,
            &mut conn,
        ) == 0
            && conn != 0
        {
            let mut cur = false;
            if IOHIDGetModifierLockState(conn, K_IOHID_CAPS_LOCK_STATE, &mut cur) == 0
                && cur != target.caps_lock
            {
                let _ = IOHIDSetModifierLockState(conn, K_IOHID_CAPS_LOCK_STATE, target.caps_lock);
            }
            let _ = IOServiceClose(conn);
        }
        let _ = IOObjectRelease(service);
    }
}

/// Toggles the real macOS HID CapsLock lock state (including the hardware keyboard LED)
/// via IOKit `IOHIDSetModifierLockState(kIOHIDCapsLockState)`, returning the new lock state.
fn toggle_macos_caps_lock() -> Option<bool> {
    const K_IOHID_PARAM_CONNECT_TYPE: u32 = 1;
    const K_IOHID_CAPS_LOCK_STATE: i32 = 1;
    unsafe {
        let matching = IOServiceMatching(c"IOHIDSystem".as_ptr());
        if matching.is_null() {
            return None;
        }
        let service = IOServiceGetMatchingService(0, matching);
        if service == 0 {
            return None;
        }
        let mut conn: u32 = 0;
        let next_state = if IOServiceOpen(
            service,
            mach_task_self(),
            K_IOHID_PARAM_CONNECT_TYPE,
            &mut conn,
        ) == 0
            && conn != 0
        {
            let mut state = false;
            let got = IOHIDGetModifierLockState(conn, K_IOHID_CAPS_LOCK_STATE, &mut state) == 0;
            let target = !state;
            let set = got && IOHIDSetModifierLockState(conn, K_IOHID_CAPS_LOCK_STATE, target) == 0;
            let _ = IOServiceClose(conn);
            set.then_some(target)
        } else {
            None
        };
        let _ = IOObjectRelease(service);
        if let Some(on) = next_state {
            INJECTED_CAPS_LOCK.store(on, Ordering::Release);
        }
        next_state
    }
}

pub struct MacInjector {
    source: CGEventSource,
    cursor_x: f64,
    cursor_y: f64,
    held_buttons: BTreeSet<MouseButton>,
    held_modifiers: BTreeSet<KeyCode>,
    held_keys: BTreeSet<PhysicalKey>,
    display_bounds: Vec<LogicalRect>,
    clicks: ClickTracker,
    two_finger_swipe: TwoFingerSwipeTracker,
}

impl MacInjector {
    pub fn new() -> Result<Self> {
        disable_warp_suppression();
        let source = CGEventSource::new(CGEventSourceStateID::HIDSystemState)
            .map_err(|_| DriverError::Platform("CGEventSource::new failed".into()))?;
        let (cursor_x, cursor_y) = current_cursor_pos();
        Ok(Self {
            source,
            cursor_x,
            cursor_y,
            held_buttons: BTreeSet::new(),
            held_modifiers: BTreeSet::new(),
            held_keys: BTreeSet::new(),
            display_bounds: Vec::new(),
            clicks: ClickTracker::default(),
            two_finger_swipe: TwoFingerSwipeTracker::default(),
        })
    }

    pub fn set_display_bounds(&mut self, bounds: Vec<LogicalRect>) {
        self.display_bounds = bounds;
    }

    pub fn set_cursor_pos(&mut self, x: i32, y: i32) {
        self.cursor_x = x as f64;
        self.cursor_y = y as f64;
    }

    pub fn cursor_pos(&self) -> (i32, i32) {
        (self.cursor_x.round() as i32, self.cursor_y.round() as i32)
    }

    /// Actively releases every held mouse button, key, and modifier on macOS WindowServer so
    /// disconnects, emergency escapes, or host handoffs never leave stuck keys or modifiers.
    pub fn reset_modifiers(&mut self) {
        let buttons: Vec<MouseButton> =
            std::mem::take(&mut self.held_buttons).into_iter().collect();
        for button in buttons {
            let _ = self.inject(InputEvent::MouseButton {
                button,
                state: KeyState::Released,
            });
        }
        let keys: Vec<PhysicalKey> = std::mem::take(&mut self.held_keys).into_iter().collect();
        for key in keys {
            if let Some(scancode) = physical_key_to_scancode(key) {
                if let Ok(cg) = CGEvent::new_keyboard_event(self.source.clone(), scancode, false) {
                    cg.set_flags(CGEventFlags::CGEventFlagNull);
                    Self::tag_and_post(cg);
                }
            }
        }
        let mods: Vec<KeyCode> = std::mem::take(&mut self.held_modifiers)
            .into_iter()
            .collect();
        for code in mods {
            if let Some(scancode) = physical_key_to_scancode(PhysicalKey::Code(code)) {
                if let Ok(cg) = CGEvent::new_keyboard_event(self.source.clone(), scancode, false) {
                    cg.set_type(CGEventType::FlagsChanged);
                    cg.set_flags(CGEventFlags::CGEventFlagNull);
                    Self::tag_and_post(cg);
                }
            }
        }
        self.clicks.reset();
        self.two_finger_swipe.reset();
    }

    fn tag_and_post(cg_event: CGEvent) {
        cg_event
            .set_integer_value_field(EventField::EVENT_SOURCE_USER_DATA, RIMLESS_MAGIC_TAG as i64);
        cg_event.post(CGEventTapLocation::HID);
    }

    fn current_flags(&self) -> CGEventFlags {
        let mut flags = modifier_flags_from_held(&self.held_modifiers);
        if INJECTED_CAPS_LOCK.load(Ordering::Acquire) {
            flags |= CGEventFlags::CGEventFlagAlphaShift;
        }
        flags
    }

    fn post_caps_lock_flags_changed(&self, caps_on: bool) {
        if let Ok(cg) = CGEvent::new_keyboard_event(self.source.clone(), 0x39, caps_on) {
            cg.set_type(CGEventType::FlagsChanged);
            cg.set_flags(self.current_flags());
            Self::tag_and_post(cg);
        }
    }

    fn active_move_event_type(&self) -> (CGEventType, CGMouseButton) {
        if self.held_buttons.contains(&MouseButton::Left) {
            (CGEventType::LeftMouseDragged, CGMouseButton::Left)
        } else if self.held_buttons.contains(&MouseButton::Right) {
            (CGEventType::RightMouseDragged, CGMouseButton::Right)
        } else if !self.held_buttons.is_empty() {
            (CGEventType::OtherMouseDragged, CGMouseButton::Center)
        } else {
            (CGEventType::MouseMoved, CGMouseButton::Left)
        }
    }

    fn clamp_to_displays(&self, x: f64, y: f64) -> (f64, f64) {
        if self.display_bounds.is_empty() {
            return (x, y);
        }
        // If inside any active display rect, keep as-is.
        for r in &self.display_bounds {
            let min_x = r.x as f64;
            let max_x = (r.x + r.width as i32 - 1).max(r.x) as f64;
            let min_y = r.y as f64;
            let max_y = (r.y + r.height as i32 - 1).max(r.y) as f64;
            if x >= min_x && x <= max_x && y >= min_y && y <= max_y {
                return (x, y);
            }
        }
        // Otherwise project onto the closest point of the nearest display rect.
        let mut best = (x, y);
        let mut best_dist = f64::INFINITY;
        for r in &self.display_bounds {
            let min_x = r.x as f64;
            let max_x = (r.x + r.width as i32 - 1).max(r.x) as f64;
            let min_y = r.y as f64;
            let max_y = (r.y + r.height as i32 - 1).max(r.y) as f64;
            let cx = x.clamp(min_x, max_x);
            let cy = y.clamp(min_y, max_y);
            let dist = (cx - x).powi(2) + (cy - y).powi(2);
            if dist < best_dist {
                best_dist = dist;
                best = (cx, cy);
            }
        }
        best
    }

    pub fn inject(&mut self, event: InputEvent) -> Result<()> {
        self.inject_with_sender_os(event, None)
    }

    pub fn inject_with_sender_os(
        &mut self,
        event: InputEvent,
        sender_os: Option<rimless_proto::OsKind>,
    ) -> Result<()> {
        match event {
            InputEvent::MouseMoveAbs { x, y } => {
                let (cx, cy) = self.clamp_to_displays(x as f64, y as f64);
                self.cursor_x = cx;
                self.cursor_y = cy;
                if self.held_buttons.is_empty() {
                    warp_cursor_fast(self.cursor_x, self.cursor_y);
                }
                let (ev_type, btn) = self.active_move_event_type();
                let cg = CGEvent::new_mouse_event(
                    self.source.clone(),
                    ev_type,
                    CGPoint::new(self.cursor_x, self.cursor_y),
                    btn,
                )
                .map_err(|_| DriverError::Platform("new_mouse_event failed".into()))?;
                cg.set_flags(self.current_flags());
                if !self.held_buttons.is_empty() {
                    cg.set_integer_value_field(
                        EventField::MOUSE_EVENT_CLICK_STATE,
                        self.clicks.active_drag_count(),
                    );
                }
                Self::tag_and_post(cg);
            }
            InputEvent::MouseMoveRel { dx, dy } => {
                let (cx, cy) =
                    self.clamp_to_displays(self.cursor_x + dx as f64, self.cursor_y + dy as f64);
                self.cursor_x = cx;
                self.cursor_y = cy;
                // Keep the visible hardware cursor strictly synced on macOS 15+ even when
                // injecting from a background CLI process or after local typing auto-hid it.
                if self.held_buttons.is_empty() {
                    warp_cursor_fast(self.cursor_x, self.cursor_y);
                }
                let (ev_type, btn) = self.active_move_event_type();
                let cg = CGEvent::new_mouse_event(
                    self.source.clone(),
                    ev_type,
                    CGPoint::new(self.cursor_x, self.cursor_y),
                    btn,
                )
                .map_err(|_| DriverError::Platform("new_mouse_event failed".into()))?;
                cg.set_flags(self.current_flags());
                if !self.held_buttons.is_empty() {
                    cg.set_integer_value_field(
                        EventField::MOUSE_EVENT_CLICK_STATE,
                        self.clicks.active_drag_count(),
                    );
                }
                cg.set_integer_value_field(EventField::MOUSE_EVENT_DELTA_X, dx.round() as i64);
                cg.set_integer_value_field(EventField::MOUSE_EVENT_DELTA_Y, dy.round() as i64);
                Self::tag_and_post(cg);
            }
            InputEvent::MouseButton { button, state } => {
                let click_state = match state {
                    KeyState::Pressed => {
                        self.held_buttons.insert(button);
                        self.clicks
                            .on_press(button, (self.cursor_x, self.cursor_y), Instant::now())
                    }
                    KeyState::Released => {
                        self.held_buttons.remove(&button);
                        self.clicks.on_release(button)
                    }
                };
                let pt = CGPoint::new(self.cursor_x, self.cursor_y);
                let (ev_type, cg_btn, extra_btn_num) = match (button, state) {
                    (MouseButton::Left, KeyState::Pressed) => {
                        (CGEventType::LeftMouseDown, CGMouseButton::Left, None)
                    }
                    (MouseButton::Left, KeyState::Released) => {
                        (CGEventType::LeftMouseUp, CGMouseButton::Left, None)
                    }
                    (MouseButton::Right, KeyState::Pressed) => {
                        (CGEventType::RightMouseDown, CGMouseButton::Right, None)
                    }
                    (MouseButton::Right, KeyState::Released) => {
                        (CGEventType::RightMouseUp, CGMouseButton::Right, None)
                    }
                    (MouseButton::Middle, KeyState::Pressed) => {
                        (CGEventType::OtherMouseDown, CGMouseButton::Center, Some(2))
                    }
                    (MouseButton::Middle, KeyState::Released) => {
                        (CGEventType::OtherMouseUp, CGMouseButton::Center, Some(2))
                    }
                    (MouseButton::Back, KeyState::Pressed) => {
                        (CGEventType::OtherMouseDown, CGMouseButton::Center, Some(3))
                    }
                    (MouseButton::Back, KeyState::Released) => {
                        (CGEventType::OtherMouseUp, CGMouseButton::Center, Some(3))
                    }
                    (MouseButton::Forward, KeyState::Pressed) => {
                        (CGEventType::OtherMouseDown, CGMouseButton::Center, Some(4))
                    }
                    (MouseButton::Forward, KeyState::Released) => {
                        (CGEventType::OtherMouseUp, CGMouseButton::Center, Some(4))
                    }
                    (MouseButton::Other(n), KeyState::Pressed) => (
                        CGEventType::OtherMouseDown,
                        CGMouseButton::Center,
                        Some(n as i64),
                    ),
                    (MouseButton::Other(n), KeyState::Released) => (
                        CGEventType::OtherMouseUp,
                        CGMouseButton::Center,
                        Some(n as i64),
                    ),
                };

                let cg = CGEvent::new_mouse_event(self.source.clone(), ev_type, pt, cg_btn)
                    .map_err(|_| DriverError::Platform("new_mouse_event failed".into()))?;
                cg.set_flags(self.current_flags());
                cg.set_integer_value_field(EventField::MOUSE_EVENT_CLICK_STATE, click_state);
                if let Some(num) = extra_btn_num {
                    cg.set_integer_value_field(EventField::MOUSE_EVENT_BUTTON_NUMBER, num);
                }
                Self::tag_and_post(cg);
            }
            InputEvent::Scroll { delta, .. } => {
                self.inject_scroll(delta, 0, 0)?;
            }
            InputEvent::ScrollPhased {
                delta,
                scroll_phase,
                momentum_phase,
                ..
            } => {
                self.inject_scroll(delta, scroll_phase, momentum_phase)?;
            }
            InputEvent::TrackpadGesture(gesture) => {
                self.inject_semantic_gesture(gesture)?;
            }
            InputEvent::Key { key, state } => {
                // macOS media & brightness keys (`NX_SYSDEFINED`, subtype 8).
                if let PhysicalKey::Code(code) = key {
                    if let Some(nx_type) = keycode_to_nx_keytype(code) {
                        unsafe {
                            let _ = rimless_post_sysdefined(
                                nx_type,
                                state.is_pressed(),
                                RIMLESS_MAGIC_TAG as i64,
                            );
                        }
                        return Ok(());
                    }
                    if code == KeyCode::InputSourceSwitch {
                        if state.is_pressed() {
                            let now_ms = crate::monotonic_now_ms();
                            let prev = LAST_INPUT_SWITCH_MS.load(Ordering::Acquire);
                            if now_ms.saturating_sub(prev) < 180 {
                                return Ok(());
                            }
                            LAST_INPUT_SWITCH_MS.store(now_ms, Ordering::Release);
                            // `rimless_switch_macos_input_source` switches ABC <-> CJK whenever
                            // a non-ASCII input source is enabled (without relying on global
                            // `TISRomanSwitchState`, which macOS can leave unset on external keyboards).
                            let switched = unsafe {
                                rimless_switch_macos_input_source(RIMLESS_MAGIC_TAG as i64)
                            };
                            if !switched {
                                if let Some(caps_on) = toggle_macos_caps_lock() {
                                    self.post_caps_lock_flags_changed(caps_on);
                                }
                            }
                        }
                        return Ok(());
                    }
                }
                // CapsLock parity:
                // - macOS senders emit `FlagsChanged` with Pressed = Caps ON, Released = Caps OFF.
                //   Mirror the exact target state so Mac -> Mac never gets stuck/inverted.
                // - Windows senders emit momentary Pressed + Released per physical tap.
                //   If macOS uses CapsLock for ABC/IME switching, toggle input source; otherwise
                //   toggle macOS HID CapsLock once on the initial Pressed edge.
                if key == PhysicalKey::Code(KeyCode::CapsLock) {
                    if matches!(sender_os, Some(rimless_proto::OsKind::MacOS)) {
                        let caps_on = state.is_pressed();
                        if caps_on {
                            unsafe {
                                rimless_caps_lock_enter_ascii_if_needed(RIMLESS_MAGIC_TAG as i64)
                            };
                        }
                        sync_lock_key_state(crate::LockKeyStates {
                            caps_lock: caps_on,
                            num_lock: false,
                            scroll_lock: false,
                        });
                        self.post_caps_lock_flags_changed(caps_on);
                        if !caps_on {
                            unsafe {
                                rimless_caps_lock_restore_ime_if_needed(RIMLESS_MAGIC_TAG as i64)
                            };
                        }
                    } else if state.is_pressed() {
                        if self.held_keys.insert(key) {
                            let switched = unsafe {
                                rimless_caps_lock_switches_input_source()
                                    && rimless_switch_macos_input_source(RIMLESS_MAGIC_TAG as i64)
                            };
                            if !switched {
                                if let Some(caps_on) = toggle_macos_caps_lock() {
                                    if caps_on {
                                        unsafe {
                                            rimless_caps_lock_enter_ascii_if_needed(
                                                RIMLESS_MAGIC_TAG as i64,
                                            )
                                        };
                                    }
                                    self.post_caps_lock_flags_changed(caps_on);
                                    if !caps_on {
                                        unsafe {
                                            rimless_caps_lock_restore_ime_if_needed(
                                                RIMLESS_MAGIC_TAG as i64,
                                            )
                                        };
                                    }
                                }
                            }
                        }
                    } else {
                        self.held_keys.remove(&key);
                    }
                    return Ok(());
                }
                let Some(scancode) = physical_key_to_scancode(key) else {
                    return Ok(());
                };
                let is_mod = is_modifier_key(key);
                if let PhysicalKey::Code(code) = key {
                    if is_mod {
                        match state {
                            KeyState::Pressed => {
                                self.held_modifiers.insert(code);
                            }
                            KeyState::Released => {
                                self.held_modifiers.remove(&code);
                            }
                        }
                    }
                }
                if !is_mod {
                    match state {
                        KeyState::Pressed => {
                            self.held_keys.insert(key);
                        }
                        KeyState::Released => {
                            self.held_keys.remove(&key);
                        }
                    }
                }
                let cg =
                    CGEvent::new_keyboard_event(self.source.clone(), scancode, state.is_pressed())
                        .map_err(|_| DriverError::Platform("new_keyboard_event failed".into()))?;
                if is_mod {
                    cg.set_type(CGEventType::FlagsChanged);
                }
                let extra = match key {
                    PhysicalKey::Code(code) => key_extra_flags(code),
                    PhysicalKey::Unidentified(_) => CGEventFlags::CGEventFlagNull,
                };
                cg.set_flags(self.current_flags() | extra);
                Self::tag_and_post(cg);
            }
        }
        Ok(())
    }

    fn inject_scroll(
        &mut self,
        delta: ScrollDelta,
        scroll_phase: u32,
        momentum_phase: u32,
    ) -> Result<()> {
        let is_continuous = matches!(delta, ScrollDelta::Pixel { .. });
        let (unit, dx, dy) = match delta {
            ScrollDelta::Pixel { dx, dy } => {
                (ScrollEventUnit::PIXEL, dx.round() as i32, dy.round() as i32)
            }
            ScrollDelta::Line { dx, dy } => {
                (ScrollEventUnit::LINE, dx.round() as i32, dy.round() as i32)
            }
        };

        // Wire convention has positive dx scrolling right; macOS AXIS_2 uses positive-left.
        let mac_dx = -dx;
        let cg = CGEvent::new_scroll_event(self.source.clone(), unit, 2, dy, mac_dx, 0)
            .map_err(|_| DriverError::Platform("new_scroll_event failed".into()))?;
        cg.set_flags(self.current_flags());
        if is_continuous {
            cg.set_integer_value_field(EventField::SCROLL_WHEEL_EVENT_IS_CONTINUOUS, 1);
            cg.set_integer_value_field(CG_SCROLL_WHEEL_EVENT_IS_DIRECTION_INVERTED, 1);
            cg.set_integer_value_field(CG_SCROLL_WHEEL_EVENT_SCROLL_COUNT, 1);
        }
        if scroll_phase != 0 {
            cg.set_integer_value_field(CG_SCROLL_WHEEL_EVENT_SCROLL_PHASE, scroll_phase as i64);
        }
        if momentum_phase != 0 {
            cg.set_integer_value_field(CG_SCROLL_WHEEL_EVENT_MOMENTUM_PHASE, momentum_phase as i64);
        }
        Self::tag_and_post(cg);

        if is_continuous && scroll_phase != 0 {
            match self
                .two_finger_swipe
                .feed(scroll_phase, mac_dx as f32, dy as f32)
            {
                TwoFingerSwipeAction::CheckDismissNcMidSwipe => {
                    if is_notification_center_open() {
                        self.two_finger_swipe.mark_nc_dismissed();
                        toggle_notification_center();
                    } else {
                        self.two_finger_swipe.mark_nc_checked_closed();
                    }
                }
                TwoFingerSwipeAction::SwipeRight { qualifies_for_nav } => {
                    if is_notification_center_open() {
                        toggle_notification_center();
                    } else if qualifies_for_nav {
                        let _ = post_navigation_swipe(false, self.cursor_x, self.cursor_y);
                    }
                }
                TwoFingerSwipeAction::SwipeLeftNav => {
                    let _ = post_navigation_swipe(true, self.cursor_x, self.cursor_y);
                }
                TwoFingerSwipeAction::None => {}
            }
        }
        Ok(())
    }

    fn inject_semantic_gesture(&mut self, gesture: TrackpadGesture) -> Result<()> {
        match gesture {
            TrackpadGesture::DockSwipeProgress {
                axis,
                phase,
                delta,
                progress,
            } => post_synthesized_dock_swipe(axis, phase, delta, progress),
            TrackpadGesture::DockSwipe { direction } => {
                match direction {
                    SwipeDirection::Up => {
                        trigger_mission_control();
                        return Ok(());
                    }
                    SwipeDirection::Down => {
                        trigger_app_expose();
                        return Ok(());
                    }
                    SwipeDirection::Left | SwipeDirection::Right => {}
                }
                let arrow = match direction {
                    // Natural macOS swipe: dragging left reveals the Space on the right (`Ctrl+Right`).
                    SwipeDirection::Left => KeyCode::ArrowRight,
                    SwipeDirection::Right => KeyCode::ArrowLeft,
                    SwipeDirection::Up => KeyCode::ArrowUp,
                    SwipeDirection::Down => KeyCode::ArrowDown,
                };
                let Some(scancode) = physical_key_to_scancode(PhysicalKey::Code(arrow)) else {
                    return Ok(());
                };
                let flags = CGEventFlags::CGEventFlagControl
                    | CGEventFlags::CGEventFlagNumericPad
                    | CGEventFlags::CGEventFlagSecondaryFn;
                for pressed in [true, false] {
                    let cg = CGEvent::new_keyboard_event(self.source.clone(), scancode, pressed)
                        .map_err(|_| {
                            DriverError::Platform("new_keyboard_event(gesture) failed".into())
                        })?;
                    cg.set_flags(flags);
                    Self::tag_and_post(cg);
                }
                Ok(())
            }
            TrackpadGesture::NotificationCenter => {
                toggle_notification_center();
                Ok(())
            }
            TrackpadGesture::Magnify { delta } => {
                post_magnification(0.0, GesturePhase::Began, self.cursor_x, self.cursor_y)?;
                post_magnification(delta, GesturePhase::Changed, self.cursor_x, self.cursor_y)?;
                post_magnification(0.0, GesturePhase::Ended, self.cursor_x, self.cursor_y)
            }
            TrackpadGesture::MagnifyPhased { phase, delta } => {
                post_magnification(delta, phase, self.cursor_x, self.cursor_y)
            }
            TrackpadGesture::Rotate { phase, degrees } => {
                post_rotation(degrees, phase, self.cursor_x, self.cursor_y)
            }
            TrackpadGesture::SmartMagnify => post_smart_magnify(self.cursor_x, self.cursor_y),
            TrackpadGesture::ShowDesktop => {
                trigger_show_desktop();
                Ok(())
            }
            TrackpadGesture::Launchpad => {
                trigger_launchpad();
                Ok(())
            }
            TrackpadGesture::LookUp => {
                let Some(scancode) = physical_key_to_scancode(PhysicalKey::Code(KeyCode::KeyD))
                else {
                    return Ok(());
                };
                let flags = CGEventFlags::CGEventFlagControl | CGEventFlags::CGEventFlagCommand;
                for pressed in [true, false] {
                    let cg = CGEvent::new_keyboard_event(self.source.clone(), scancode, pressed)
                        .map_err(|_| {
                            DriverError::Platform("new_keyboard_event(lookup) failed".into())
                        })?;
                    cg.set_flags(flags);
                    Self::tag_and_post(cg);
                }
                Ok(())
            }
        }
    }
}

fn is_modifier_key(key: PhysicalKey) -> bool {
    matches!(
        key,
        PhysicalKey::Code(
            KeyCode::ControlLeft
                | KeyCode::ControlRight
                | KeyCode::ShiftLeft
                | KeyCode::ShiftRight
                | KeyCode::AltLeft
                | KeyCode::AltRight
                | KeyCode::SuperLeft
                | KeyCode::SuperRight
                | KeyCode::CapsLock
                | KeyCode::Fn
        )
    )
}

/// Computes combined macOS `CGEventFlags` from the currently held modifier keys so synthetic
/// shortcuts (`Cmd+C`, `Cmd+Tab`, `Shift+Click`, etc.) work identically to physical HID input.
pub fn modifier_flags_from_held(held: &BTreeSet<KeyCode>) -> CGEventFlags {
    let mut flags = CGEventFlags::CGEventFlagNull;
    for key in held {
        match key {
            KeyCode::ShiftLeft | KeyCode::ShiftRight => flags |= CGEventFlags::CGEventFlagShift,
            KeyCode::ControlLeft | KeyCode::ControlRight => {
                flags |= CGEventFlags::CGEventFlagControl
            }
            KeyCode::AltLeft | KeyCode::AltRight => flags |= CGEventFlags::CGEventFlagAlternate,
            KeyCode::SuperLeft | KeyCode::SuperRight => flags |= CGEventFlags::CGEventFlagCommand,
            KeyCode::CapsLock => flags |= CGEventFlags::CGEventFlagAlphaShift,
            KeyCode::Fn => flags |= CGEventFlags::CGEventFlagSecondaryFn,
            _ => {}
        }
    }
    flags
}

/// macOS HID keyboards attach `NumericPad | SecondaryFn` on arrow keys and `SecondaryFn` on
/// navigation/function keys; system hotkeys like `Ctrl+Left/Right` (Spaces) expect these bits.
pub fn key_extra_flags(code: KeyCode) -> CGEventFlags {
    match code {
        KeyCode::ArrowLeft | KeyCode::ArrowRight | KeyCode::ArrowUp | KeyCode::ArrowDown => {
            CGEventFlags::CGEventFlagNumericPad | CGEventFlags::CGEventFlagSecondaryFn
        }
        KeyCode::Home
        | KeyCode::End
        | KeyCode::PageUp
        | KeyCode::PageDown
        | KeyCode::Delete
        | KeyCode::Insert
        | KeyCode::F1
        | KeyCode::F2
        | KeyCode::F3
        | KeyCode::F4
        | KeyCode::F5
        | KeyCode::F6
        | KeyCode::F7
        | KeyCode::F8
        | KeyCode::F9
        | KeyCode::F10
        | KeyCode::F11
        | KeyCode::F12
        | KeyCode::F13
        | KeyCode::F14
        | KeyCode::F15
        | KeyCode::F16
        | KeyCode::F17
        | KeyCode::F18
        | KeyCode::F19
        | KeyCode::F20 => CGEventFlags::CGEventFlagSecondaryFn,
        _ => CGEventFlags::CGEventFlagNull,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modifier_flags_synthesizes_cmd_shift_combination() {
        let mut held = BTreeSet::new();
        held.insert(KeyCode::SuperLeft);
        held.insert(KeyCode::ShiftRight);
        let flags = modifier_flags_from_held(&held);
        assert!(flags.contains(CGEventFlags::CGEventFlagCommand));
        assert!(flags.contains(CGEventFlags::CGEventFlagShift));
        assert!(!flags.contains(CGEventFlags::CGEventFlagControl));
    }

    #[test]
    fn arrow_keys_carry_numeric_pad_and_secondary_fn_flags_for_macos_spaces() {
        let flags = key_extra_flags(KeyCode::ArrowLeft);
        assert!(flags.contains(CGEventFlags::CGEventFlagNumericPad));
        assert!(flags.contains(CGEventFlags::CGEventFlagSecondaryFn));
        assert_eq!(
            key_extra_flags(KeyCode::KeyA),
            CGEventFlags::CGEventFlagNull
        );
    }

    #[test]
    fn click_tracker_synthesizes_double_and_triple_clicks_for_macos() {
        let mut tracker = ClickTracker::default();
        let t0 = Instant::now();
        assert_eq!(tracker.on_press(MouseButton::Left, (100.0, 200.0), t0), 1);
        assert_eq!(tracker.on_release(MouseButton::Left), 1);

        // Rapid second click within 5px -> double-click (clickState = 2).
        let t1 = t0 + Duration::from_millis(160);
        assert_eq!(tracker.on_press(MouseButton::Left, (102.0, 201.0), t1), 2);
        assert_eq!(tracker.on_release(MouseButton::Left), 2);
        assert_eq!(tracker.active_drag_count(), 2);

        // Rapid third click -> triple-click (clickState = 3).
        let t2 = t1 + Duration::from_millis(180);
        assert_eq!(tracker.on_press(MouseButton::Left, (101.0, 200.0), t2), 3);

        // Slow click (>500ms) or far move (>5px) or different button resets to 1.
        let t3 = t2 + Duration::from_millis(650);
        assert_eq!(tracker.on_press(MouseButton::Left, (101.0, 200.0), t3), 1);
        let t4 = t3 + Duration::from_millis(100);
        assert_eq!(tracker.on_press(MouseButton::Left, (120.0, 200.0), t4), 1);
        let t5 = t4 + Duration::from_millis(100);
        assert_eq!(tracker.on_press(MouseButton::Right, (120.0, 200.0), t5), 1);
    }

    #[test]
    fn two_finger_swipe_tracker_fires_back_and_forward_only_on_deliberate_horizontal_swipes() {
        let mut sw = TwoFingerSwipeTracker::default();
        // Deliberate swipe right (mac_dx >= 60): mid-swipe probes NC once, then Ended qualifies for Back.
        assert_eq!(sw.feed(128, 0.0, 0.0), TwoFingerSwipeAction::None);
        assert_eq!(sw.feed(1, 20.0, 2.0), TwoFingerSwipeAction::None);
        assert_eq!(
            sw.feed(2, 80.0, -5.0),
            TwoFingerSwipeAction::CheckDismissNcMidSwipe
        );
        sw.mark_nc_checked_closed();
        assert_eq!(
            sw.feed(4, 0.0, 0.0),
            TwoFingerSwipeAction::SwipeRight {
                qualifies_for_nav: true
            }
        );

        // When NC is open and dismissed mid-swipe at >= 24px, Ended must suppress browser Back!
        assert_eq!(sw.feed(1, 14.0, 0.0), TwoFingerSwipeAction::None);
        assert_eq!(
            sw.feed(2, 16.0, 2.0),
            TwoFingerSwipeAction::CheckDismissNcMidSwipe
        );
        sw.mark_nc_dismissed();
        assert_eq!(sw.feed(2, 50.0, 0.0), TwoFingerSwipeAction::None);
        assert_eq!(sw.feed(4, 0.0, 0.0), TwoFingerSwipeAction::None);

        // Deliberate swipe left (mac_dx <= -60) -> Forward.
        assert_eq!(sw.feed(1, -30.0, 0.0), TwoFingerSwipeAction::None);
        assert_eq!(sw.feed(2, -70.0, 8.0), TwoFingerSwipeAction::None);
        assert_eq!(sw.feed(4, 0.0, 0.0), TwoFingerSwipeAction::SwipeLeftNav);

        // Diagonal or tiny scroll must NOT trigger navigation or NC dismiss.
        assert_eq!(sw.feed(1, 50.0, 45.0), TwoFingerSwipeAction::None);
        assert_eq!(sw.feed(2, 50.0, 45.0), TwoFingerSwipeAction::None);
        assert_eq!(sw.feed(4, 0.0, 0.0), TwoFingerSwipeAction::None);

        assert_eq!(sw.feed(1, 8.0, 0.0), TwoFingerSwipeAction::None);
        assert_eq!(sw.feed(2, 10.0, 0.0), TwoFingerSwipeAction::None);
        assert_eq!(sw.feed(4, 0.0, 0.0), TwoFingerSwipeAction::None);
    }
}
