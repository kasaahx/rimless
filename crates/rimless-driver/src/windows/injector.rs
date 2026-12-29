use std::collections::HashSet;
use std::mem::size_of;
use std::sync::atomic::{AtomicU64, Ordering};

use rimless_proto::{
    GesturePhase, InputEvent, KeyCode, KeyState, LogicalRect, MouseButton, OsKind, PhysicalKey,
    ScrollDelta, SwipeAxis, SwipeDirection, TrackpadGesture, RIMLESS_MAGIC_TAG,
};
use tracing::{info, warn};
use windows::Win32::Foundation::POINT;
use windows::Win32::System::StationsAndDesktops::{
    CloseDesktop, OpenInputDesktop, SetThreadDesktop, DESKTOP_ACCESS_FLAGS, DESKTOP_CONTROL_FLAGS,
};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetSystemMetrics, SetCursorPos, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, WHEEL_DELTA,
};

use crate::safety::monotonic_now_ms;
use crate::windows::keymap::physical_key_to_scancode;
use crate::{DriverError, Result};

/// Windows `win32k` truncates `MOUSEINPUT`/`KEYBDINPUT.dwExtraInfo` to 32 bits when forwarding
/// `SendInput` events into `WH_MOUSE_LL` / `WH_KEYBOARD_LL`, so tag with the low 32 bits.
const WIN_MAGIC_TAG: usize = (RIMLESS_MAGIC_TAG as u32) as usize;

static LAST_UIPI_WARN_MS: AtomicU64 = AtomicU64::new(0);

fn warn_uipi_if_needed(kind: &str) {
    let now = monotonic_now_ms();
    let prev = LAST_UIPI_WARN_MS.load(Ordering::Relaxed);
    if now.saturating_sub(prev) >= 5_000 {
        LAST_UIPI_WARN_MS.store(now, Ordering::Relaxed);
        warn!(
            kind,
            "SendInput returned 0 — Windows UIPI likely blocked injection into an elevated (Administrator) foreground window. Run Rimless as Administrator to control elevated apps."
        );
    }
}

/// Tracks whether Windows UIPI silently dropped `SendInput` pointer movement and manages
/// temporary `SetCursorPos` fallback with automatic recovery back to native `SendInput`.
#[derive(Debug, Default)]
struct UipiFallbackTracker {
    stall_count: u8,
    fallback_remaining: u8,
    in_fallback: bool,
    probing_recovery: bool,
    probe_origin: Option<(i32, i32)>,
    last_observed_cur: (i32, i32),
    native_moves: u64,
    fallback_moves: u64,
}

impl UipiFallbackTracker {
    fn reset(&mut self) {
        self.stall_count = 0;
        self.fallback_remaining = 0;
        self.in_fallback = false;
        self.probing_recovery = false;
        self.probe_origin = None;
    }

    fn observe_cursor_position(
        &mut self,
        cur_x: i32,
        cur_y: i32,
        last_sent_x: i32,
        last_sent_y: i32,
    ) {
        self.last_observed_cur = (cur_x, cur_y);
        let diverges = (cur_x - last_sent_x).abs() > 2 || (cur_y - last_sent_y).abs() > 2;
        if diverges {
            self.stall_count = self.stall_count.saturating_add(1);
        } else {
            self.stall_count = 0;
        }
    }

    /// Returns `(use_fallback, entered_fallback, recovered_native)`.
    /// When `fallback_remaining` hits 0, sends native-only probe moves until the cursor actually
    /// displaces > 2px natively without divergence (preventing false recovery on 1-2px micro-moves).
    fn decide_fallback(&mut self, send_input_ok: bool) -> (bool, bool, bool) {
        let mut entered_fallback = false;
        let mut recovered_native = false;

        if self.probing_recovery {
            if !send_input_ok || self.stall_count > 0 {
                // Still blocked by UIPI over an elevated window — stay in fallback without
                // logging a spurious recovery/re-entry cycle.
                self.probing_recovery = false;
                self.probe_origin = None;
                self.fallback_remaining = 32;
                self.stall_count = 0;
                self.fallback_moves += 1;
                return (true, false, false);
            }
            let origin = *self.probe_origin.get_or_insert(self.last_observed_cur);
            let moved_natively = (self.last_observed_cur.0 - origin.0).abs() > 2
                || (self.last_observed_cur.1 - origin.1).abs() > 2;
            if moved_natively {
                self.probing_recovery = false;
                self.probe_origin = None;
                self.in_fallback = false;
                recovered_native = true;
            }
            self.native_moves += 1;
            return (false, false, recovered_native);
        }

        if !send_input_ok || self.stall_count >= 2 || self.fallback_remaining > 0 {
            if self.stall_count >= 2 || !send_input_ok {
                if !self.in_fallback {
                    entered_fallback = true;
                }
                self.in_fallback = true;
                self.fallback_remaining = 32;
                self.stall_count = 0;
            } else if self.fallback_remaining > 0 {
                self.fallback_remaining -= 1;
            }
            self.fallback_moves += 1;
            (true, entered_fallback, recovered_native)
        } else {
            if self.in_fallback {
                // Probe native-only moves until > 2px actual displacement confirms recovery.
                self.probing_recovery = true;
                self.probe_origin = Some(self.last_observed_cur);
            }
            self.native_moves += 1;
            (false, entered_fallback, recovered_native)
        }
    }
}

pub struct WinInjector {
    cursor_x: f64,
    cursor_y: f64,
    last_sent_x: i32,
    last_sent_y: i32,
    uipi_tracker: UipiFallbackTracker,
    display_bounds: Vec<LogicalRect>,
    held_keys: HashSet<PhysicalKey>,
    held_buttons: HashSet<MouseButton>,
    magnify_accum: f32,
}

impl WinInjector {
    pub fn new() -> Result<Self> {
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }
        Ok(Self {
            cursor_x: pt.x as f64,
            cursor_y: pt.y as f64,
            last_sent_x: pt.x,
            last_sent_y: pt.y,
            uipi_tracker: UipiFallbackTracker::default(),
            display_bounds: Vec::new(),
            held_keys: HashSet::new(),
            held_buttons: HashSet::new(),
            magnify_accum: 0.0,
        })
    }

    pub fn set_display_bounds(&mut self, bounds: Vec<LogicalRect>) {
        self.display_bounds = bounds;
    }

    pub fn set_cursor_pos(&mut self, x: i32, y: i32) {
        let (cx, cy) = self.clamp_to_displays(x, y);
        self.cursor_x = cx as f64;
        self.cursor_y = cy as f64;
        self.last_sent_x = cx;
        self.last_sent_y = cy;
        self.uipi_tracker.reset();
    }

    pub fn cursor_pos(&self) -> (i32, i32) {
        (self.cursor_x.round() as i32, self.cursor_y.round() as i32)
    }

    fn clamp_to_displays_f64(&self, x: f64, y: f64) -> (f64, f64) {
        if self.display_bounds.is_empty() {
            return (x, y);
        }
        for rect in &self.display_bounds {
            let x_min = rect.x as f64;
            let y_min = rect.y as f64;
            let x_max = (rect.x + (rect.width as i32) - 1) as f64;
            let y_max = (rect.y + (rect.height as i32) - 1) as f64;
            if x >= x_min && x <= x_max && y >= y_min && y <= y_max {
                return (x, y);
            }
        }
        let mut best = (x, y);
        let mut best_dist = f64::INFINITY;
        for rect in &self.display_bounds {
            let x_min = rect.x as f64;
            let y_min = rect.y as f64;
            let x_max = (rect.x + (rect.width as i32) - 1) as f64;
            let y_max = (rect.y + (rect.height as i32) - 1) as f64;
            let cx = x.clamp(x_min, x_max);
            let cy = y.clamp(y_min, y_max);
            let dist = (cx - x).powi(2) + (cy - y).powi(2);
            if dist < best_dist {
                best_dist = dist;
                best = (cx, cy);
            }
        }
        best
    }

    fn send_absolute_cursor(&mut self, ix: i32, iy: i32) -> Result<()> {
        self.last_sent_x = ix;
        self.last_sent_y = iy;
        inject_absolute_move(ix, iy)
    }

    fn clamp_to_displays(&self, x: i32, y: i32) -> (i32, i32) {
        if self.display_bounds.is_empty() {
            return (x, y);
        }
        for rect in &self.display_bounds {
            let x_max = rect.x + (rect.width as i32) - 1;
            let y_max = rect.y + (rect.height as i32) - 1;
            if x >= rect.x && x <= x_max && y >= rect.y && y <= y_max {
                return (x, y);
            }
        }
        let mut best = (x, y);
        let mut best_dist = i64::MAX;
        for rect in &self.display_bounds {
            let x_max = rect.x + (rect.width as i32) - 1;
            let y_max = rect.y + (rect.height as i32) - 1;
            let cx = x.clamp(rect.x, x_max);
            let cy = y.clamp(rect.y, y_max);
            let dx = (cx - x) as i64;
            let dy = (cy - y) as i64;
            let d = dx * dx + dy * dy;
            if d < best_dist {
                best_dist = d;
                best = (cx, cy);
            }
        }
        best
    }

    /// Releases every currently tracked held key and mouse button on disconnect, escape, or
    /// control leave so Windows never ends up with stuck modifiers or stuck drags.
    pub fn reset_modifiers(&mut self) {
        let to_release: Vec<PhysicalKey> = self.held_keys.drain().collect();
        for key in to_release {
            if key == PhysicalKey::Code(KeyCode::CapsLock) {
                continue;
            }
            let _ = self.inject_key_raw(key, false, None);
        }
        let buttons_to_release: Vec<MouseButton> = self.held_buttons.drain().collect();
        for button in buttons_to_release {
            let (flags, data) = match button {
                MouseButton::Left => (MOUSEEVENTF_LEFTUP, 0),
                MouseButton::Right => (MOUSEEVENTF_RIGHTUP, 0),
                MouseButton::Middle => (MOUSEEVENTF_MIDDLEUP, 0),
                MouseButton::Back => (MOUSEEVENTF_XUP, 1),
                MouseButton::Forward => (MOUSEEVENTF_XUP, 2),
                MouseButton::Other(n) => (MOUSEEVENTF_XUP, n as u32),
            };
            let _ = Self::send_mouse(flags, data, 0, 0);
        }
    }

    fn send_vk(vk: VIRTUAL_KEY, pressed: bool) -> Result<()> {
        let mut flags = KEYBD_EVENT_FLAGS(0);
        if !pressed {
            flags |= KEYEVENTF_KEYUP;
        }
        let input = [INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: WIN_MAGIC_TAG,
                },
            },
        }];
        let sent = send_single_input_with_desktop_recovery(&input);
        if sent != 1 {
            warn_uipi_if_needed("keyboard-vk");
            return Err(DriverError::Platform(
                "SendInput(keyboard-vk) failed".into(),
            ));
        }
        Ok(())
    }

    fn send_scancode(scancode: u32, pressed: bool) -> Result<()> {
        let mut flags = KEYEVENTF_SCANCODE;
        if !pressed {
            flags |= KEYEVENTF_KEYUP;
        }
        // Extended scancodes (0xe0xx) require KEYEVENTF_EXTENDEDKEY + low byte scan code.
        if (scancode & 0xff00) == 0xe000 {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        let input = [INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(0),
                    wScan: (scancode & 0x00ff) as u16,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: WIN_MAGIC_TAG,
                },
            },
        }];
        let sent = send_single_input_with_desktop_recovery(&input);
        if sent != 1 {
            warn_uipi_if_needed("keyboard-scancode");
            return Err(DriverError::Platform("SendInput(keyboard) failed".into()));
        }
        Ok(())
    }

    fn media_vk_for(key: PhysicalKey) -> Option<VIRTUAL_KEY> {
        let PhysicalKey::Code(code) = key else {
            return None;
        };
        match code {
            KeyCode::AudioVolumeUp => Some(VK_VOLUME_UP),
            KeyCode::AudioVolumeDown => Some(VK_VOLUME_DOWN),
            KeyCode::AudioVolumeMute => Some(VK_VOLUME_MUTE),
            KeyCode::MediaPlayPause => Some(VK_MEDIA_PLAY_PAUSE),
            KeyCode::MediaStop => Some(VK_MEDIA_STOP),
            KeyCode::MediaTrackNext => Some(VK_MEDIA_NEXT_TRACK),
            KeyCode::MediaTrackPrevious => Some(VK_MEDIA_PREV_TRACK),
            KeyCode::BrowserBack => Some(VK_BROWSER_BACK),
            KeyCode::BrowserForward => Some(VK_BROWSER_FORWARD),
            KeyCode::BrowserRefresh => Some(VK_BROWSER_REFRESH),
            KeyCode::BrowserHome => Some(VK_BROWSER_HOME),
            KeyCode::BrowserSearch => Some(VK_BROWSER_SEARCH),
            _ => None,
        }
    }

    fn inject_key_raw(
        &mut self,
        key: PhysicalKey,
        pressed: bool,
        sender_os: Option<OsKind>,
    ) -> Result<()> {
        // CapsLock parity:
        // - macOS sends Pressed when CapsLock turns ON and Released when OFF: mirror directly.
        // - Windows sends momentary Pressed + Released per physical tap: toggle once on Pressed.
        if key == PhysicalKey::Code(KeyCode::CapsLock) {
            if matches!(sender_os, Some(OsKind::Windows)) {
                if pressed {
                    let _ = Self::send_vk(VK_CAPITAL, true);
                    let _ = Self::send_vk(VK_CAPITAL, false);
                }
                return Ok(());
            }
            let currently_on = unsafe { (GetKeyState(VK_CAPITAL.0 as i32) & 1) != 0 };
            if currently_on != pressed {
                let _ = Self::send_vk(VK_CAPITAL, true);
                let _ = Self::send_vk(VK_CAPITAL, false);
            }
            return Ok(());
        }

        // Media & browser keys require `wVk` on Windows so system OSD and players respond reliably.
        if let Some(vk) = Self::media_vk_for(key) {
            return Self::send_vk(vk, pressed);
        }

        if let Some(sc) = physical_key_to_scancode(key) {
            Self::send_scancode(sc, pressed)?;
        }
        Ok(())
    }

    fn send_vk_chord(vks: &[VIRTUAL_KEY]) -> Result<()> {
        for &vk in vks {
            Self::send_vk(vk, true)?;
        }
        for &vk in vks.iter().rev() {
            let _ = Self::send_vk(vk, false);
        }
        Ok(())
    }

    fn send_mouse(flags: MOUSE_EVENT_FLAGS, data: u32, dx: i32, dy: i32) -> Result<()> {
        let input = [INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx,
                    dy,
                    mouseData: data,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: WIN_MAGIC_TAG,
                },
            },
        }];
        let sent = send_single_input_with_desktop_recovery(&input);
        if sent != 1 {
            warn_uipi_if_needed("mouse");
            return Err(DriverError::Platform("SendInput(mouse) failed".into()));
        }
        Ok(())
    }

    fn inject_gesture(&mut self, gesture: TrackpadGesture) -> Result<()> {
        match gesture {
            TrackpadGesture::DockSwipe { direction } => match direction {
                // Match macOS spatial muscle memory on Windows 10/11 Virtual Desktops & Task View.
                SwipeDirection::Up => Self::send_vk_chord(&[VK_LWIN, VK_TAB]),
                SwipeDirection::Down => Self::send_vk_chord(&[VK_LWIN, VK_D]),
                SwipeDirection::Left => Self::send_vk_chord(&[VK_LWIN, VK_LCONTROL, VK_RIGHT]),
                SwipeDirection::Right => Self::send_vk_chord(&[VK_LWIN, VK_LCONTROL, VK_LEFT]),
            },
            TrackpadGesture::NotificationCenter => Self::send_vk_chord(&[VK_LWIN, VK_N]),
            TrackpadGesture::Magnify { delta } => {
                if delta.abs() < 0.001 {
                    return Ok(());
                }
                let wheel = if delta > 0.0 {
                    WHEEL_DELTA as i32
                } else {
                    -(WHEEL_DELTA as i32)
                };
                Self::send_vk(VK_LCONTROL, true)?;
                let res = Self::send_mouse(MOUSEEVENTF_WHEEL, wheel as u32, 0, 0);
                let _ = Self::send_vk(VK_LCONTROL, false);
                res
            }
            TrackpadGesture::MagnifyPhased { phase, delta } => match phase {
                GesturePhase::Began | GesturePhase::Ended | GesturePhase::Cancelled => {
                    self.magnify_accum = 0.0;
                    Ok(())
                }
                GesturePhase::Changed => {
                    self.magnify_accum += delta;
                    const STEP: f32 = 0.14;
                    if self.magnify_accum.abs() < STEP {
                        return Ok(());
                    }
                    let dir = if self.magnify_accum > 0.0 { 1.0 } else { -1.0 };
                    self.magnify_accum -= dir * STEP;
                    self.inject_gesture(TrackpadGesture::Magnify { delta: dir })
                }
            },
            TrackpadGesture::ShowDesktop => Self::send_vk_chord(&[VK_LWIN, VK_D]),
            TrackpadGesture::Launchpad => Self::send_vk_chord(&[VK_LWIN]),
            TrackpadGesture::DockSwipeProgress {
                axis,
                phase: GesturePhase::Ended,
                progress,
                ..
            } => {
                // Allow macOS `multitouch-dock` senders to drive Windows Virtual Desktops /
                // Task View / Show Desktop smoothly without switching gesture modes per peer.
                match axis {
                    SwipeAxis::Horizontal => self.inject_gesture(TrackpadGesture::DockSwipe {
                        direction: if progress >= 0.0 {
                            SwipeDirection::Left
                        } else {
                            SwipeDirection::Right
                        },
                    }),
                    SwipeAxis::Vertical => self.inject_gesture(TrackpadGesture::DockSwipe {
                        direction: if progress >= 0.0 {
                            SwipeDirection::Up
                        } else {
                            SwipeDirection::Down
                        },
                    }),
                    SwipeAxis::Pinch => {
                        if progress >= 0.0 {
                            self.inject_gesture(TrackpadGesture::ShowDesktop)
                        } else {
                            self.inject_gesture(TrackpadGesture::Launchpad)
                        }
                    }
                }
            }
            TrackpadGesture::DockSwipeProgress { .. }
            | TrackpadGesture::Rotate { .. }
            | TrackpadGesture::SmartMagnify
            | TrackpadGesture::LookUp => Ok(()),
        }
    }

    pub fn inject_with_sender_os(
        &mut self,
        event: InputEvent,
        sender_os: Option<OsKind>,
    ) -> Result<()> {
        match event {
            InputEvent::MouseMoveRel { dx, dy } => {
                // Track cursor position monotonically (matching `MacInjector`), and detect when
                // Windows UIPI silently drops `SendInput` over an elevated/lock window so we fall
                // back smoothly to `SetCursorPos` without ever snapping backward or trapping focus.
                let mut cur = POINT::default();
                if unsafe { GetCursorPos(&mut cur) }.is_ok() {
                    self.uipi_tracker.observe_cursor_position(
                        cur.x,
                        cur.y,
                        self.last_sent_x,
                        self.last_sent_y,
                    );
                }
                let (nx, ny) = self
                    .clamp_to_displays_f64(self.cursor_x + dx as f64, self.cursor_y + dy as f64);
                self.cursor_x = nx;
                self.cursor_y = ny;
                let ix = nx.round() as i32;
                let iy = ny.round() as i32;
                if ix != self.last_sent_x || iy != self.last_sent_y {
                    // Use absolute virtual-desktop positioning (matching Deskflow desktop mode) to
                    // bypass Windows Pointer Ballistics / mouse acceleration for crisp 1:1 parity.
                    let res = self.send_absolute_cursor(ix, iy);
                    let (use_fallback, entered, recovered) =
                        self.uipi_tracker.decide_fallback(res.is_ok());
                    if entered {
                        warn!(
                            ix,
                            iy,
                            fallback_moves = self.uipi_tracker.fallback_moves,
                            "Windows UIPI stalled SendInput; engaging temporary SetCursorPos fallback"
                        );
                    } else if recovered {
                        info!(
                            native_moves = self.uipi_tracker.native_moves,
                            fallback_moves = self.uipi_tracker.fallback_moves,
                            "Windows pointer injection recovered to native SendInput"
                        );
                    }
                    if use_fallback {
                        // `SetCursorPos` never triggers `WH_MOUSE_LL` and still moves the cursor
                        // across elevated/UIPI-protected windows so control is never trapped.
                        unsafe {
                            let _ = SetCursorPos(ix, iy);
                        }
                        return Ok(());
                    }
                    res?;
                }
            }
            InputEvent::MouseMoveAbs { x, y } => {
                let (cx, cy) = self.clamp_to_displays(x, y);
                self.cursor_x = cx as f64;
                self.cursor_y = cy as f64;
                self.send_absolute_cursor(cx, cy)?;
            }
            InputEvent::MouseButton { button, state } => {
                if state.is_pressed() {
                    self.held_buttons.insert(button);
                } else {
                    self.held_buttons.remove(&button);
                }
                let (flags, data) = match (button, state) {
                    (MouseButton::Left, KeyState::Pressed) => (MOUSEEVENTF_LEFTDOWN, 0),
                    (MouseButton::Left, KeyState::Released) => (MOUSEEVENTF_LEFTUP, 0),
                    (MouseButton::Right, KeyState::Pressed) => (MOUSEEVENTF_RIGHTDOWN, 0),
                    (MouseButton::Right, KeyState::Released) => (MOUSEEVENTF_RIGHTUP, 0),
                    (MouseButton::Middle, KeyState::Pressed) => (MOUSEEVENTF_MIDDLEDOWN, 0),
                    (MouseButton::Middle, KeyState::Released) => (MOUSEEVENTF_MIDDLEUP, 0),
                    (MouseButton::Back, KeyState::Pressed) => (MOUSEEVENTF_XDOWN, 1),
                    (MouseButton::Back, KeyState::Released) => (MOUSEEVENTF_XUP, 1),
                    (MouseButton::Forward, KeyState::Pressed) => (MOUSEEVENTF_XDOWN, 2),
                    (MouseButton::Forward, KeyState::Released) => (MOUSEEVENTF_XUP, 2),
                    (MouseButton::Other(n), KeyState::Pressed) => (MOUSEEVENTF_XDOWN, n as u32),
                    (MouseButton::Other(n), KeyState::Released) => (MOUSEEVENTF_XUP, n as u32),
                };
                Self::send_mouse(flags, data, 0, 0)?;
            }
            InputEvent::Scroll { delta, .. } | InputEvent::ScrollPhased { delta, .. } => {
                // Preserve fractional precision rather than truncating to integer lines first.
                let (wx, wy) = match delta {
                    ScrollDelta::Line { dx, dy } => (
                        (dx * WHEEL_DELTA as f32).round() as i32,
                        (dy * WHEEL_DELTA as f32).round() as i32,
                    ),
                    ScrollDelta::Pixel { dx, dy } => (
                        (dx * (WHEEL_DELTA as f32 / 36.0)).round() as i32,
                        (dy * (WHEEL_DELTA as f32 / 36.0)).round() as i32,
                    ),
                };
                if wx != 0 {
                    Self::send_mouse(MOUSEEVENTF_HWHEEL, wx as u32, 0, 0)?;
                }
                if wy != 0 {
                    Self::send_mouse(MOUSEEVENTF_WHEEL, wy as u32, 0, 0)?;
                }
            }
            InputEvent::TrackpadGesture(gesture) => {
                self.inject_gesture(gesture)?;
            }
            InputEvent::Key { key, state } => {
                let is_repeat = if state.is_pressed() {
                    !self.held_keys.insert(key)
                } else {
                    self.held_keys.remove(&key);
                    false
                };
                if key == PhysicalKey::Code(KeyCode::CapsLock)
                    && matches!(sender_os, Some(OsKind::Windows))
                    && is_repeat
                {
                    return Ok(());
                }
                self.inject_key_raw(key, state.is_pressed(), sender_os)?;
            }
        }
        Ok(())
    }
}

/// Pixel-center mapping into Win32 `[0..65535]` virtual desktop space so every logical pixel
/// across 4K and multi-monitor desktops lands with 0px rounding error and zero acceleration.
fn absolute_virtual_desk_coords(
    ix: i32,
    iy: i32,
    vx: i32,
    vy: i32,
    vw: i32,
    vh: i32,
) -> (i32, i32) {
    let vw = vw.max(1);
    let vh = vh.max(1);
    let norm_x = ((((ix - vx) as f64 + 0.5) * 65536.0) / (vw as f64))
        .floor()
        .clamp(0.0, 65535.0) as i32;
    let norm_y = ((((iy - vy) as f64 + 0.5) * 65536.0) / (vh as f64))
        .floor()
        .clamp(0.0, 65535.0) as i32;
    (norm_x, norm_y)
}

/// Injects a tagged absolute mouse move so Explorer and the taskbar receive a real
/// `WM_MOUSEMOVE` / mouse-leave. `SetCursorPos` alone relocates the pointer without
/// notifying shell hover tracking, which leaves taskbar thumbnail previews stuck open.
fn inject_absolute_move(ix: i32, iy: i32) -> Result<()> {
    let vx = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
    let vy = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
    let vw = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
    let vh = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
    let (norm_x, norm_y) = absolute_virtual_desk_coords(ix, iy, vx, vy, vw, vh);
    WinInjector::send_mouse(
        MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
        0,
        norm_x,
        norm_y,
    )
}

/// Returns the current hardware cursor position in physical pixels.
pub fn cursor_position() -> Option<(i32, i32)> {
    let mut pt = POINT::default();
    unsafe { GetCursorPos(&mut pt).ok().map(|_| (pt.x, pt.y)) }
}

/// Moves the hardware cursor and notifies the shell so hover UI under the old position
/// (Windows taskbar button previews, tray flyouts) dismisses immediately.
///
/// Retries if the first warp is ignored, which otherwise leaves a returning pointer
/// stranded at the hidden center park position.
pub fn warp_cursor(x: i32, y: i32) {
    for _ in 0..3 {
        // Inject the absolute move first. `SetCursorPos` relocates the pointer without a
        // shell mouse-move; a following `SendInput` to the same pixel is often treated as
        // a no-op, so Explorer never dismisses the taskbar thumbnail that opened on leave.
        let _ = inject_absolute_move(x, y);
        unsafe {
            let _ = SetCursorPos(x, y);
        }
        if cursor_position().is_some_and(|(cx, cy)| (cx - x).abs() <= 2 && (cy - y).abs() <= 2) {
            return;
        }
    }
}

fn send_single_input_with_desktop_recovery(input: &[INPUT; 1]) -> u32 {
    let sent = unsafe { SendInput(input, size_of::<INPUT>() as i32) };
    if sent == 1 {
        return 1;
    }
    if attach_to_active_input_desktop() {
        return unsafe { SendInput(input, size_of::<INPUT>() as i32) };
    }
    sent
}

/// Best-effort thread desktop switch to the active input desktop (`Default` or `Winlogon`) so
/// elevated/service-launched Windows daemons can continue injecting across UAC & lock screens.
pub fn attach_to_active_input_desktop() -> bool {
    const DESKTOP_SWITCH_RIGHTS: u32 = 0x0001 | 0x0002 | 0x0040 | 0x0080 | 0x0100;
    unsafe {
        let Ok(hdesk) = OpenInputDesktop(
            DESKTOP_CONTROL_FLAGS(0),
            false,
            DESKTOP_ACCESS_FLAGS(DESKTOP_SWITCH_RIGHTS),
        ) else {
            return false;
        };
        let ok = SetThreadDesktop(hdesk).is_ok();
        let _ = CloseDesktop(hdesk);
        ok
    }
}

/// Reads Windows hardware lock-key toggle states (`CapsLock`, `NumLock`, `ScrollLock`).
pub fn get_lock_key_state() -> crate::LockKeyStates {
    unsafe {
        crate::LockKeyStates {
            caps_lock: (GetKeyState(VK_CAPITAL.0 as i32) & 1) != 0,
            num_lock: (GetKeyState(VK_NUMLOCK.0 as i32) & 1) != 0,
            scroll_lock: (GetKeyState(VK_SCROLL.0 as i32) & 1) != 0,
        }
    }
}

fn toggle_windows_vk(vk: VIRTUAL_KEY) {
    let inputs = [
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: KEYBD_EVENT_FLAGS(0),
                    time: 0,
                    dwExtraInfo: WIN_MAGIC_TAG,
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: KEYEVENTF_KEYUP,
                    time: 0,
                    dwExtraInfo: WIN_MAGIC_TAG,
                },
            },
        },
    ];
    unsafe {
        let _ = SendInput(&inputs, size_of::<INPUT>() as i32);
    }
}

/// Synchronizes Windows CapsLock (and optionally NumLock / ScrollLock) to match `target`.
///
/// When `sync_num_and_scroll` is `false` (e.g. sender is macOS, which does not expose NumLock or
/// ScrollLock hardware states), local Windows NumLock and ScrollLock are preserved untouched.
pub fn sync_lock_key_state_for_source(target: crate::LockKeyStates, sync_num_and_scroll: bool) {
    let cur = get_lock_key_state();
    if cur.caps_lock != target.caps_lock {
        toggle_windows_vk(VK_CAPITAL);
    }
    if sync_num_and_scroll {
        if cur.num_lock != target.num_lock {
            toggle_windows_vk(VK_NUMLOCK);
        }
        if cur.scroll_lock != target.scroll_lock {
            toggle_windows_vk(VK_SCROLL);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unlocked_desktop_stays_on_native_send_input_with_zero_fallback() {
        let mut tracker = UipiFallbackTracker::default();
        for i in 0..50 {
            tracker.observe_cursor_position(100 + i * 5, 200, 100 + i * 5, 200);
            let (use_fb, entered, recovered) = tracker.decide_fallback(true);
            assert!(!use_fb && !entered && !recovered);
        }
        assert_eq!(tracker.native_moves, 50);
        assert_eq!(tracker.fallback_moves, 0);
    }

    #[test]
    fn uipi_stall_engages_fallback_and_automatically_recovers_to_native_send_input() {
        let mut tracker = UipiFallbackTracker::default();
        // Move 1 & 2: UIPI stalls SendInput (cursor stuck at 1921,2151)
        tracker.observe_cursor_position(1921, 2151, 1930, 2140);
        assert_eq!(tracker.decide_fallback(true), (false, false, false));
        tracker.observe_cursor_position(1921, 2151, 1940, 2130);
        assert_eq!(tracker.decide_fallback(true), (true, true, false));

        // 32 fallback-assisted moves count down to 0
        for _ in 0..32 {
            tracker.observe_cursor_position(2000, 2000, 2000, 2000);
            let (use_fb, entered, recovered) = tracker.decide_fallback(true);
            assert!(use_fb && !entered && !recovered);
        }

        // Next move probes native SendInput (does not claim recovery yet).
        tracker.observe_cursor_position(2010, 1990, 2010, 1990);
        assert_eq!(tracker.decide_fallback(true), (false, false, false));

        // Following move confirms native SendInput tracked without divergence -> recovers cleanly!
        tracker.observe_cursor_position(2015, 1985, 2015, 1985);
        assert_eq!(tracker.decide_fallback(true), (false, false, true));

        // Subsequent moves stay strictly on native SendInput
        let fb_before = tracker.fallback_moves;
        for _ in 0..10 {
            tracker.observe_cursor_position(2020, 1980, 2020, 1980);
            assert_eq!(tracker.decide_fallback(true), (false, false, false));
        }
        assert_eq!(tracker.fallback_moves, fb_before);
    }

    #[test]
    fn absolute_virtual_desk_coords_map_pixel_centers_without_rounding_drift() {
        // Primary 1920x1080 at origin: pixel (0,0) and (1919,1079) stay inside 0..=65535.
        let (x0, y0) = absolute_virtual_desk_coords(0, 0, 0, 0, 1920, 1080);
        let (x1, y1) = absolute_virtual_desk_coords(1919, 1079, 0, 0, 1920, 1080);
        assert!(x0 < x1 && y0 < y1);
        assert!((0..=65535).contains(&x0) && (0..=65535).contains(&y0));
        assert!((0..=65535).contains(&x1) && (0..=65535).contains(&y1));

        // Secondary monitor to the left of the primary (negative virtual origin).
        let (nx, _) = absolute_virtual_desk_coords(-1920, 0, -1920, 0, 3840, 1080);
        let (px, _) = absolute_virtual_desk_coords(0, 0, -1920, 0, 3840, 1080);
        assert!(nx < px);
    }

    #[test]
    fn control_enter_reset_immediately_restores_native_send_input() {
        let mut tracker = UipiFallbackTracker::default();
        tracker.observe_cursor_position(0, 0, 100, 100);
        let _ = tracker.decide_fallback(true);
        tracker.observe_cursor_position(0, 0, 200, 200);
        assert!(tracker.decide_fallback(true).0);
        tracker.reset();
        tracker.observe_cursor_position(500, 500, 500, 500);
        assert_eq!(tracker.decide_fallback(true), (false, false, false));
    }

    #[test]
    fn uipi_probe_ignores_micro_moves_until_verified_native_displacement() {
        let mut tracker = UipiFallbackTracker::default();
        // Engage fallback via two stalled moves.
        tracker.observe_cursor_position(1000, 1000, 1010, 1000);
        let _ = tracker.decide_fallback(true);
        tracker.observe_cursor_position(1000, 1000, 1020, 1000);
        assert_eq!(tracker.decide_fallback(true), (true, true, false));

        // Exhaust fallback countdown (32 moves).
        for _ in 0..32 {
            tracker.observe_cursor_position(1050, 1050, 1050, 1050);
            assert!(tracker.decide_fallback(true).0);
        }

        // Probe starts at (1050, 1050).
        tracker.observe_cursor_position(1050, 1050, 1050, 1050);
        assert_eq!(tracker.decide_fallback(true), (false, false, false));

        // 1px micro-move over an elevated window where cursor stayed at (1050, 1050) must NOT
        // falsely claim recovery even though |target - cur| <= 2.
        tracker.observe_cursor_position(1050, 1050, 1051, 1050);
        assert_eq!(tracker.decide_fallback(true), (false, false, false));

        // Real displacement > 2px tracked by native SendInput confirms recovery.
        tracker.observe_cursor_position(1055, 1050, 1055, 1050);
        assert_eq!(tracker.decide_fallback(true), (false, false, true));
    }
}
