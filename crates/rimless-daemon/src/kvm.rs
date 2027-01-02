use std::collections::{BTreeMap, HashMap};

use rimless_driver::CapturedEvent;
use rimless_pipeline::{
    GestureRuleConfig, GestureRuleEngine, GestureTranslation, KeyRuleConfig, KeyRuleEngine,
    ScrollPipeline, ScrollProfile, TargetScrollOutput,
};
use rimless_proto::{
    ControlFrame, DisplayDescriptor, Edge, InputEvent, KeyCode, KeyState, OsKind, PhysicalKey,
    ScrollDelta, ScrollSource, SyncedDisplayOrigin, TrackpadGesture,
};
use rimless_topology::{
    CanvasPointMm, DisplayGraph, SeamAlign, ShakeConfig, ShakeDetector, StuckKeyGuard,
};

use crate::config::{
    clamp_pointer_speed, default_pointer_speed, CrossingModifier, GestureMode, HotkeyBinding,
    HotkeysConfig, PeerDirection, PeerInputOverride,
};
use crate::logbuf;

/// Guard against accidental handoffs and local reclaim. A deliberate reversal across the same seam is allowed.
const CROSSING_COOLDOWN_MS: u64 = 250;
/// Pixel band near a display outer edge where crossing is evaluated.
const EDGE_THRESHOLD_PX: i32 = 2;
/// Minimum deliberate local physical mouse delta (px) required to reclaim control while Receiving.
const LOCAL_RECLAIM_MIN_DELTA: f32 = 8.0;
/// Sentinel `offset_mm` indicating a non-edge Leave (e.g. local physical reclaim).
const NON_EDGE_LEAVE_OFFSET_MM: f32 = -1.0;

fn format_physical_key(key: PhysicalKey) -> String {
    match key {
        PhysicalKey::Code(c) => format!("{c:?}"),
        PhysicalKey::Unidentified(r) => format!("{r:?}"),
    }
}

fn format_key_state(state: KeyState) -> &'static str {
    match state {
        KeyState::Pressed => "down",
        KeyState::Released => "up",
    }
}

fn format_scroll_source(source: ScrollSource) -> &'static str {
    match source {
        ScrollSource::MouseWheel => "mouse_wheel",
        ScrollSource::Trackpad => "trackpad",
    }
}

fn scroll_xy(delta: ScrollDelta) -> (f32, f32) {
    match delta {
        ScrollDelta::Line { dx, dy } | ScrollDelta::Pixel { dx, dy } => (dx, dy),
    }
}

fn format_gesture_label(gesture: TrackpadGesture) -> String {
    match gesture {
        TrackpadGesture::DockSwipe { direction } => format!("Swipe {direction:?}"),
        TrackpadGesture::DockSwipeProgress { axis, phase, .. } => {
            format!("SwipeProgress {axis:?} ({phase:?})")
        }
        TrackpadGesture::Magnify { .. } => "Pinch Magnify".into(),
        TrackpadGesture::MagnifyPhased { phase, .. } => format!("Pinch Magnify ({phase:?})"),
        TrackpadGesture::Rotate { phase, .. } => format!("Rotate ({phase:?})"),
        TrackpadGesture::SmartMagnify => "Smart Magnify".into(),
        TrackpadGesture::NotificationCenter => "Notification Center".into(),
        TrackpadGesture::ShowDesktop => "Show Desktop".into(),
        TrackpadGesture::Launchpad => "Launchpad".into(),
        TrackpadGesture::LookUp => "Look Up".into(),
    }
}

fn record_local_telemetry(event: InputEvent) {
    if !logbuf::is_activity_capture_active() {
        return;
    }
    match event {
        InputEvent::MouseMoveRel { dx, dy } => {
            logbuf::record_mouse_move("local", None, dx, dy);
        }
        InputEvent::Scroll { source, delta } | InputEvent::ScrollPhased { source, delta, .. } => {
            let (dx, dy) = scroll_xy(delta);
            logbuf::record_scroll("local", None, format_scroll_source(source), dx, dy);
        }
        InputEvent::MouseButton { button, state } => {
            logbuf::record_mouse_button(
                "local",
                None,
                &format!("{button:?}"),
                format_key_state(state),
            );
        }
        InputEvent::Key { key, state } => {
            let raw = format_physical_key(key);
            logbuf::record_key(
                "local",
                None,
                raw.clone(),
                vec![raw],
                format_key_state(state),
                None,
                None,
            );
        }
        InputEvent::TrackpadGesture(g) => {
            logbuf::record_gesture("local", None, format_gesture_label(g), None);
        }
        InputEvent::MouseMoveAbs { .. } => {}
    }
}

const HOTKEY_MOD_CTRL: u8 = 1 << 0;
const HOTKEY_MOD_ALT: u8 = 1 << 1;
const HOTKEY_MOD_SHIFT: u8 = 1 << 2;
const HOTKEY_MOD_SUPER: u8 = 1 << 3;

const HELD_MOD_LCTRL: u8 = 1 << 0;
const HELD_MOD_RCTRL: u8 = 1 << 1;
const HELD_MOD_LALT: u8 = 1 << 2;
const HELD_MOD_RALT: u8 = 1 << 3;
const HELD_MOD_LSHIFT: u8 = 1 << 4;
const HELD_MOD_RSHIFT: u8 = 1 << 5;
const HELD_MOD_LSUPER: u8 = 1 << 6;
const HELD_MOD_RSUPER: u8 = 1 << 7;

fn held_mod_bit(code: KeyCode) -> Option<u8> {
    match code {
        KeyCode::ControlLeft => Some(HELD_MOD_LCTRL),
        KeyCode::ControlRight => Some(HELD_MOD_RCTRL),
        KeyCode::AltLeft => Some(HELD_MOD_LALT),
        KeyCode::AltRight => Some(HELD_MOD_RALT),
        KeyCode::ShiftLeft => Some(HELD_MOD_LSHIFT),
        KeyCode::ShiftRight => Some(HELD_MOD_RSHIFT),
        KeyCode::SuperLeft => Some(HELD_MOD_LSUPER),
        KeyCode::SuperRight => Some(HELD_MOD_RSUPER),
        _ => None,
    }
}

fn held_mods_mask(held_keys: u8) -> u8 {
    let mut mods = 0u8;
    if held_keys & (HELD_MOD_LCTRL | HELD_MOD_RCTRL) != 0 {
        mods |= HOTKEY_MOD_CTRL;
    }
    if held_keys & (HELD_MOD_LALT | HELD_MOD_RALT) != 0 {
        mods |= HOTKEY_MOD_ALT;
    }
    if held_keys & (HELD_MOD_LSHIFT | HELD_MOD_RSHIFT) != 0 {
        mods |= HOTKEY_MOD_SHIFT;
    }
    if held_keys & (HELD_MOD_LSUPER | HELD_MOD_RSUPER) != 0 {
        mods |= HOTKEY_MOD_SUPER;
    }
    mods
}

fn hotkey_matches(binding: &HotkeyBinding, code: KeyCode, held_mods: u8) -> bool {
    if binding.key != code {
        return false;
    }
    let mut required = 0u8;
    if binding.ctrl {
        required |= HOTKEY_MOD_CTRL;
    }
    if binding.alt {
        required |= HOTKEY_MOD_ALT;
    }
    if binding.shift {
        required |= HOTKEY_MOD_SHIFT;
    }
    if binding.super_key {
        required |= HOTKEY_MOD_SUPER;
    }
    held_mods == required
}

/// Symmetric 3-state control lease supporting 2, 3, or N peer-to-peer mesh hosts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlState {
    /// Local physical HID input controls this machine normally.
    Local,
    /// Local physical HID input is swallowed and forwarded to `target_host_id`.
    Sending {
        target_host_id: String,
        epoch: u64,
        remote_display_id: String,
    },
    /// Incoming remote HID events from `source_host_id` are being injected locally.
    Receiving {
        source_host_id: String,
        epoch: u64,
        local_display_id: String,
    },
}

/// Side-effect actions emitted by [`KvmEngine`] for the daemon runtime / `PeerHub` to execute.
#[derive(Debug, Clone, PartialEq)]
pub enum KvmAction {
    EnterRemoteSwallowing {
        target_host_id: String,
        anchor: (i32, i32),
        from: (i32, i32),
        to: (i32, i32),
    },
    /// Emitted when already swallowing and switching active remote target (3-host Handoff or
    /// peer-to-peer hotkey jump) so runtime updates watchdog timeout, lock keys, and gesture mode.
    SwitchSendingTarget {
        target_host_id: String,
    },
    ExitRemoteSwallowing {
        warp_to: Option<(i32, i32)>,
    },
    WarpLocalCursor(i32, i32),
    HideInactiveCursor {
        park_at: Option<(i32, i32)>,
    },
    EnsureLocalCursorVisible,
    NotifyCursorLockChanged(bool),
    ResetLocalInjectorModifiers,
    SendControl {
        target_host_id: String,
        frame: ControlFrame,
    },
    SendInput {
        target_host_id: String,
        event: InputEvent,
    },
    InjectLocalInput(InputEvent),
    /// Triggered by the global grab-context hotkey to pull a single active-window frame from the
    /// active (or first capable) connected peer into the local clipboard and history.
    PullRemoteContext,
}

/// Per-peer translation pipeline and safety guard stored inside [`KvmEngine`].
struct PeerKvmContext {
    remote_os: OsKind,
    direction: PeerDirection,
    displays: Vec<DisplayDescriptor>,
    side: Edge,
    align: SeamAlign,
    input_override: Option<PeerInputOverride>,
    key_engine: KeyRuleEngine,
    gesture_engine: GestureRuleEngine,
    scroll_pipeline: ScrollPipeline,
    sent_guard: StuckKeyGuard,
    received_guard: StuckKeyGuard,
    remote_paused: bool,
}

/// Only one physical edge can be armed at a time.
#[derive(Default)]
enum CrossingGate {
    #[default]
    Idle,
    Push {
        edge: Edge,
        last: u64,
        distance: f32,
    },
}

impl CrossingGate {
    fn leave_edge(&mut self) {
        *self = Self::Idle;
    }

    fn allows(&mut self, edge: Edge, now: u64, outward: f32, threshold: f32) -> bool {
        if threshold > 0.0 {
            let distance = outward
                + match self {
                    Self::Push {
                        edge: armed,
                        last,
                        distance,
                    } if *armed == edge && now.saturating_sub(*last) <= 400 => *distance,
                    _ => 0.0,
                };
            if distance < threshold {
                *self = Self::Push {
                    edge,
                    last: now,
                    distance,
                };
                return false;
            }
        }
        *self = Self::Idle;
        true
    }
}

/// Pure, deterministic N-host bidirectional KVM routing engine combining multi-monitor
/// physical millimeter topology, simultaneous-crossing epoch tie-breaking, A->B->C relay
/// handoff, stuck-key guard, shake-to-recall, global hotkeys, and per-peer pipelines.
pub struct KvmEngine {
    local_host_id: String,
    local_os: OsKind,
    local_displays: Vec<DisplayDescriptor>,
    gesture_mode: GestureMode,
    gesture_rules: GestureRuleConfig,
    key_rules: KeyRuleConfig,
    mouse_wheel_scroll: ScrollProfile,
    trackpad_scroll: ScrollProfile,
    graph: DisplayGraph,
    peers: BTreeMap<String, PeerKvmContext>,
    state: ControlState,
    next_epoch: u64,
    last_transition_ms: u64,
    last_entry_edge: Option<Edge>,
    local_return_edge: Option<Edge>,
    last_exit_pos: Option<(i32, i32)>,
    edge_push_px: f32,
    gate: CrossingGate,
    crossing_modifier: CrossingModifier,
    normalize_pointer_speed: bool,
    pointer_speed: f32,
    prevent_fullscreen_crossing: bool,
    fullscreen_active: bool,
    active_speed_ratio: f32,
    cursor_locked: bool,
    paused: bool,
    pause_key_down: bool,
    cursor_lock_key_down: bool,
    switch_host_key_down: bool,
    grab_context_key_down: bool,
    inactive_cursor_hidden: bool,
    hotkeys: HotkeysConfig,
    local_held_mod_keys: u8,
    shake_enabled: bool,
    shake_detector: ShakeDetector,
}

impl KvmEngine {
    #[allow(clippy::too_many_arguments)]
    pub fn new_hub(
        local_host_id: String,
        local_os: OsKind,
        local_displays: Vec<DisplayDescriptor>,
        gesture_mode: GestureMode,
        dead_corner_mm: f32,
        shake_enabled: bool,
        edge_push_px: f32,
        normalize_pointer_speed: bool,
        key_rules: KeyRuleConfig,
        mouse_wheel_scroll: ScrollProfile,
        trackpad_scroll: ScrollProfile,
    ) -> Self {
        let mut graph = DisplayGraph::new();
        graph.dead_corner_mm = dead_corner_mm;
        graph.set_local_host_displays(&local_host_id, &local_displays, &HashMap::new());

        Self {
            local_host_id,
            local_os,
            local_displays,
            gesture_mode,
            gesture_rules: GestureRuleConfig::default(),
            key_rules,
            mouse_wheel_scroll,
            trackpad_scroll,
            graph,
            peers: BTreeMap::new(),
            state: ControlState::Local,
            next_epoch: 1,
            last_transition_ms: 0,
            last_entry_edge: None,
            local_return_edge: None,
            last_exit_pos: None,
            edge_push_px: edge_push_px.max(0.0),
            gate: CrossingGate::Idle,
            crossing_modifier: CrossingModifier::None,
            normalize_pointer_speed,
            pointer_speed: default_pointer_speed(),
            prevent_fullscreen_crossing: false,
            fullscreen_active: false,
            active_speed_ratio: 1.0,
            cursor_locked: false,
            paused: false,
            pause_key_down: false,
            cursor_lock_key_down: false,
            switch_host_key_down: false,
            grab_context_key_down: false,
            inactive_cursor_hidden: false,
            hotkeys: HotkeysConfig::default(),
            local_held_mod_keys: 0,
            shake_enabled,
            shake_detector: ShakeDetector::new(ShakeConfig::default()),
        }
    }

    /// Applies persisted millimeter origin overrides for local displays onto the canvas.
    pub fn apply_local_display_overrides(
        &mut self,
        overrides: &HashMap<(String, String), CanvasPointMm>,
    ) {
        if !overrides.is_empty() {
            self.graph.set_local_host_displays(
                &self.local_host_id,
                &self.local_displays,
                overrides,
            );
        }
    }

    pub fn hotkeys(&self) -> &HotkeysConfig {
        &self.hotkeys
    }

    pub fn set_hotkeys(&mut self, hotkeys: HotkeysConfig) {
        self.pause_key_down = false;
        self.cursor_lock_key_down = false;
        self.switch_host_key_down = false;
        self.grab_context_key_down = false;
        self.hotkeys = hotkeys;
    }

    /// Returns the originating OS of the remote host currently injecting input locally, if any.
    pub fn active_receiving_os(&self) -> Option<OsKind> {
        let ControlState::Receiving {
            ref source_host_id, ..
        } = self.state
        else {
            return None;
        };
        self.peers.get(source_host_id).map(|ctx| ctx.remote_os)
    }

    /// Registers or updates a connected peer in the multi-host mesh and snaps its displays
    /// onto the unified physical millimeter canvas.
    #[allow(clippy::too_many_arguments)]
    pub fn add_peer(
        &mut self,
        peer_host_id: String,
        remote_os: OsKind,
        remote_displays: &[DisplayDescriptor],
        direction: PeerDirection,
        remote_side: Edge,
        remote_align: SeamAlign,
        origin_overrides: &HashMap<(String, String), CanvasPointMm>,
    ) {
        self.graph.add_peer_displays(
            &self.local_host_id,
            &self.local_displays,
            &peer_host_id,
            remote_displays,
            remote_side,
            remote_align,
            origin_overrides,
        );
        if !origin_overrides.is_empty() && !self.graph.host_has_any_seam(&peer_host_id) {
            let empty = HashMap::new();
            self.graph.remove_host(&peer_host_id);
            self.graph.add_peer_displays(
                &self.local_host_id,
                &self.local_displays,
                &peer_host_id,
                remote_displays,
                remote_side,
                remote_align,
                &empty,
            );
        }

        // Run scroll translation on the SENDING side targeting `remote_os`, matching Keymap
        // and Gesture rules so local & per-device scroll preferences take effect when controlling
        // this peer.
        let mut scroll_pipeline = ScrollPipeline::new(remote_os);
        scroll_pipeline.mouse_wheel = self.mouse_wheel_scroll;
        scroll_pipeline.trackpad = self.trackpad_scroll;

        self.peers.insert(
            peer_host_id,
            PeerKvmContext {
                remote_os,
                direction,
                displays: remote_displays.to_vec(),
                side: remote_side,
                align: remote_align,
                input_override: None,
                key_engine: KeyRuleEngine::new(self.local_os, remote_os, self.key_rules.clone()),
                gesture_engine: GestureRuleEngine::new(self.gesture_rules.clone()),
                scroll_pipeline,
                sent_guard: StuckKeyGuard::new(),
                received_guard: StuckKeyGuard::new(),
                remote_paused: false,
            },
        );
    }

    /// Hot-updates the control direction policy for a connected peer, cleanly returning control
    /// to local if an active session is no longer permitted by the new direction.
    pub fn set_peer_direction(
        &mut self,
        peer_host_id: &str,
        direction: PeerDirection,
        now_ms: u64,
    ) -> Vec<KvmAction> {
        let mut actions = Vec::new();
        if let Some(ctx) = self.peers.get_mut(peer_host_id) {
            ctx.direction = direction;
        } else {
            return actions;
        }
        match self.state.clone() {
            ControlState::Sending { target_host_id, .. }
                if target_host_id == peer_host_id && !direction.allows_outgoing() =>
            {
                let warp = self.last_exit_pos.or_else(|| self.local_center_fallback());
                self.finish_sending_to_local(now_ms, warp, &mut actions);
            }
            ControlState::Receiving {
                source_host_id,
                epoch,
                local_display_id,
            } if source_host_id == peer_host_id && !direction.allows_incoming() => {
                self.release_received_inputs(&source_host_id, &mut actions);
                self.state = ControlState::Local;
                self.last_transition_ms = now_ms;
                actions.push(KvmAction::SendControl {
                    target_host_id: source_host_id,
                    frame: ControlFrame::Leave {
                        epoch,
                        source_display_id: local_display_id,
                        edge: Edge::Left,
                        offset_mm: NON_EDGE_LEAVE_OFFSET_MM,
                    },
                });
            }
            _ => {}
        }
        actions
    }

    /// Hot-updates (or clears when `None`) per-peer keymap, scroll, and gesture overrides.
    pub fn set_peer_input_override(
        &mut self,
        peer_host_id: &str,
        input_override: Option<PeerInputOverride>,
    ) {
        let cleaned = input_override.filter(|ov| !ov.is_empty());
        let Some(ctx) = self.peers.get_mut(peer_host_id) else {
            return;
        };
        let effective_keys = cleaned
            .as_ref()
            .and_then(|ov| ov.key_rules.clone())
            .unwrap_or_else(|| self.key_rules.clone());
        let effective_wheel = cleaned
            .as_ref()
            .and_then(|ov| ov.mouse_wheel_scroll)
            .unwrap_or(self.mouse_wheel_scroll);
        let effective_trackpad = cleaned
            .as_ref()
            .and_then(|ov| ov.trackpad_scroll)
            .unwrap_or(self.trackpad_scroll);
        let effective_gestures = cleaned
            .as_ref()
            .and_then(|ov| ov.gesture_rules.clone())
            .unwrap_or_else(|| self.gesture_rules.clone());

        ctx.key_engine.set_config(effective_keys);
        ctx.scroll_pipeline.mouse_wheel = effective_wheel;
        ctx.scroll_pipeline.trackpad = effective_trackpad;
        ctx.gesture_engine.set_config(effective_gestures);
        ctx.input_override = cleaned;
        self.refresh_active_speed_ratio();
    }

    pub fn active_foreground_app(&self) -> Option<&str> {
        let target = self.active_target_host_id()?;
        self.peers
            .get(target)
            .and_then(|ctx| ctx.key_engine.foreground_app())
    }

    /// Removes a disconnected peer from the mesh, releasing any held inputs and recovering
    /// to `Local` if that peer was actively involved in `Sending` or `Receiving`.
    pub fn remove_peer(&mut self, peer_host_id: &str, now_ms: u64) -> Vec<KvmAction> {
        let mut actions = Vec::new();
        match &self.state {
            ControlState::Sending { target_host_id, .. } if target_host_id == peer_host_id => {
                self.finish_sending_to_local(now_ms, None, &mut actions);
            }
            ControlState::Receiving { source_host_id, .. } if source_host_id == peer_host_id => {
                let src = source_host_id.clone();
                self.release_received_inputs(&src, &mut actions);
                self.state = ControlState::Local;
                self.last_transition_ms = now_ms;
            }
            _ => {}
        }
        self.peers.remove(peer_host_id);
        self.graph.remove_host(peer_host_id);
        actions
    }

    #[cfg(test)]
    pub fn state(&self) -> &ControlState {
        &self.state
    }

    pub fn is_sending(&self) -> bool {
        matches!(self.state, ControlState::Sending { .. })
    }

    pub fn active_target_host_id(&self) -> Option<&str> {
        match &self.state {
            ControlState::Sending { target_host_id, .. } => Some(target_host_id.as_str()),
            _ => None,
        }
    }

    pub fn active_source_host_id(&self) -> Option<&str> {
        match &self.state {
            ControlState::Receiving { source_host_id, .. } => Some(source_host_id.as_str()),
            _ => None,
        }
    }

    pub fn state_label(&self) -> &'static str {
        match self.state {
            ControlState::Local => "local",
            ControlState::Sending { .. } => "sending",
            ControlState::Receiving { .. } => "receiving",
        }
    }

    pub fn paused(&self) -> bool {
        self.paused
    }

    pub fn set_paused(&mut self, paused: bool, now_ms: u64) -> Vec<KvmAction> {
        if self.paused == paused {
            return Vec::new();
        }
        self.paused = paused;
        self.local_return_edge = None;
        self.last_transition_ms = now_ms;
        self.clear_crossing_gates();
        let mut actions = Vec::new();
        if let ControlState::Receiving {
            source_host_id,
            epoch,
            local_display_id,
        } = &self.state
        {
            actions.push(KvmAction::SendControl {
                target_host_id: source_host_id.clone(),
                frame: ControlFrame::Leave {
                    epoch: *epoch,
                    source_display_id: local_display_id.clone(),
                    edge: Edge::Left,
                    offset_mm: NON_EDGE_LEAVE_OFFSET_MM,
                },
            });
        }
        actions.extend(self.on_emergency_or_disconnect(now_ms));
        if self.inactive_cursor_hidden {
            self.inactive_cursor_hidden = false;
            actions.push(KvmAction::EnsureLocalCursorVisible);
        }
        actions
    }

    pub fn cursor_locked(&self) -> bool {
        self.cursor_locked
    }

    pub fn edge_push_px(&self) -> f32 {
        self.edge_push_px
    }

    pub fn gesture_mode(&self) -> GestureMode {
        self.gesture_mode
    }

    pub fn set_gesture_mode(&mut self, mode: GestureMode) {
        self.gesture_mode = mode;
    }

    pub fn gesture_rules(&self) -> &GestureRuleConfig {
        &self.gesture_rules
    }

    /// Hot-reloads global discrete gesture remappings for peers that inherit defaults.
    pub fn set_gesture_rules(&mut self, rules: GestureRuleConfig) {
        self.gesture_rules = rules.clone();
        for ctx in self.peers.values_mut() {
            let has_override = ctx
                .input_override
                .as_ref()
                .and_then(|ov| ov.gesture_rules.as_ref())
                .is_some_and(|g| !g.is_empty());
            if !has_override {
                ctx.gesture_engine.set_config(rules.clone());
            }
        }
    }

    pub fn key_rules(&self) -> &KeyRuleConfig {
        &self.key_rules
    }

    /// Hot-reloads key, modifier, and IME/shortcut chord rules across peers inheriting global rules.
    pub fn set_key_rules(&mut self, rules: KeyRuleConfig) {
        self.key_rules = rules.clone();
        for ctx in self.peers.values_mut() {
            let has_override = ctx
                .input_override
                .as_ref()
                .is_some_and(|ov| ov.key_rules.is_some());
            if !has_override {
                ctx.key_engine.set_config(rules.clone());
            }
        }
    }

    pub fn graph(&self) -> &DisplayGraph {
        &self.graph
    }

    fn clear_crossing_gates(&mut self) {
        self.gate = CrossingGate::Idle;
    }

    #[cfg_attr(not(all(target_os = "macos", feature = "native")), allow(dead_code))]
    pub fn effective_gesture_mode_for(&self, host_id: &str) -> GestureMode {
        self.peers
            .get(host_id)
            .and_then(|ctx| ctx.input_override.as_ref())
            .and_then(|ov| ov.gesture_mode)
            .unwrap_or(self.gesture_mode)
    }

    pub fn set_cursor_lock(&mut self, locked: Option<bool>) -> Vec<KvmAction> {
        self.cursor_locked = locked.unwrap_or(!self.cursor_locked);
        self.clear_crossing_gates();
        vec![KvmAction::NotifyCursorLockChanged(self.cursor_locked)]
    }

    /// Live hot-updates `edge_push_px` without restarting the session.
    pub fn set_edge_push_px(&mut self, px: f32) {
        self.edge_push_px = px.max(0.0);
        self.clear_crossing_gates();
    }

    pub fn dead_corner_mm(&self) -> f32 {
        self.graph.dead_corner_mm
    }

    pub fn set_dead_corner_mm(&mut self, mm: f32) {
        self.graph.dead_corner_mm = mm.clamp(0.0, 60.0);
    }

    pub fn crossing_modifier(&self) -> CrossingModifier {
        self.crossing_modifier
    }

    pub fn set_peer_remote_paused(
        &mut self,
        host_id: &str,
        paused: bool,
        now_ms: u64,
    ) -> Vec<KvmAction> {
        let mut actions = Vec::new();
        if let Some(ctx) = self.peers.get_mut(host_id) {
            ctx.remote_paused = paused;
        }
        if paused {
            if let ControlState::Sending { target_host_id, .. } = &self.state {
                if target_host_id == host_id {
                    let fallback = self.last_exit_pos.or_else(|| self.local_center_fallback());
                    self.finish_sending_to_local(now_ms, fallback, &mut actions);
                }
            }
        }
        actions
    }

    pub fn set_crossing_modifier(&mut self, modifier: CrossingModifier) {
        self.crossing_modifier = modifier;
        self.clear_crossing_gates();
    }

    fn modifier_matches(modifier: CrossingModifier, held_mask: u8) -> bool {
        match modifier {
            CrossingModifier::None => true,
            CrossingModifier::Alt => (held_mask & HOTKEY_MOD_ALT) != 0,
            CrossingModifier::Ctrl => (held_mask & HOTKEY_MOD_CTRL) != 0,
            CrossingModifier::Shift => (held_mask & HOTKEY_MOD_SHIFT) != 0,
            CrossingModifier::Super => (held_mask & HOTKEY_MOD_SUPER) != 0,
        }
    }

    fn crossing_modifier_satisfied(&mut self, live_modifier_mask: Option<u8>) -> bool {
        if let Some(mask) = live_modifier_mask {
            if mask == 0 {
                self.local_held_mod_keys = 0;
            }
            return Self::modifier_matches(self.crossing_modifier, mask);
        }
        Self::modifier_matches(
            self.crossing_modifier,
            held_mods_mask(self.local_held_mod_keys),
        )
    }

    fn received_crossing_modifier_satisfied(&self, source_host_id: &str) -> bool {
        if self.crossing_modifier == CrossingModifier::None {
            return true;
        }
        let Some(ctx) = self.peers.get(source_host_id) else {
            return false;
        };
        let held = |a: KeyCode, b: KeyCode| {
            ctx.received_guard.is_key_held(PhysicalKey::Code(a))
                || ctx.received_guard.is_key_held(PhysicalKey::Code(b))
        };
        match self.crossing_modifier {
            CrossingModifier::None => true,
            CrossingModifier::Alt => held(KeyCode::AltLeft, KeyCode::AltRight),
            CrossingModifier::Ctrl => held(KeyCode::ControlLeft, KeyCode::ControlRight),
            CrossingModifier::Shift => held(KeyCode::ShiftLeft, KeyCode::ShiftRight),
            CrossingModifier::Super => held(KeyCode::SuperLeft, KeyCode::SuperRight),
        }
    }

    pub fn shake_to_recall(&self) -> bool {
        self.shake_enabled
    }

    pub fn set_shake_to_recall(&mut self, enabled: bool) {
        self.shake_enabled = enabled;
        self.shake_detector.reset();
    }

    pub fn prevent_fullscreen_crossing(&self) -> bool {
        self.prevent_fullscreen_crossing
    }

    pub fn set_prevent_fullscreen_crossing(&mut self, enabled: bool) {
        self.prevent_fullscreen_crossing = enabled;
    }

    pub fn fullscreen_active(&self) -> bool {
        self.fullscreen_active
    }

    pub fn set_fullscreen_active(&mut self, active: bool) {
        self.fullscreen_active = active;
        if active && self.prevent_fullscreen_crossing {
            self.clear_crossing_gates();
        }
    }

    pub fn normalize_pointer_speed(&self) -> bool {
        self.normalize_pointer_speed
    }

    pub fn set_normalize_pointer_speed(&mut self, enabled: bool) {
        self.normalize_pointer_speed = enabled;
        self.refresh_active_speed_ratio();
    }

    pub fn pointer_speed(&self) -> f32 {
        self.pointer_speed
    }

    pub fn set_pointer_speed(&mut self, multiplier: f32) {
        if multiplier.is_finite() {
            self.pointer_speed = clamp_pointer_speed(multiplier);
            self.refresh_active_speed_ratio();
        }
    }

    fn effective_pointer_speed_for(&self, target_host_id: &str) -> f32 {
        let raw = self
            .peers
            .get(target_host_id)
            .and_then(|ctx| ctx.input_override.as_ref())
            .and_then(|ov| ov.pointer_speed)
            .unwrap_or(self.pointer_speed);
        clamp_pointer_speed(raw)
    }

    fn compute_active_speed_ratio(
        &self,
        source_display_id: Option<&str>,
        target_host_id: &str,
        target_display_id: &str,
    ) -> f32 {
        let auto_ratio = if self.normalize_pointer_speed {
            let target_os = self.peers.get(target_host_id).map(|ctx| ctx.remote_os);
            match (source_display_id, target_os) {
                (Some(sid), Some(tos)) => self.graph.ui_pointer_speed_ratio(
                    &self.local_host_id,
                    sid,
                    self.local_os,
                    target_host_id,
                    target_display_id,
                    tos,
                ),
                _ => 1.0,
            }
        } else {
            1.0
        };
        auto_ratio * self.effective_pointer_speed_for(target_host_id)
    }

    pub fn mouse_wheel_scroll(&self) -> ScrollProfile {
        self.mouse_wheel_scroll
    }

    pub fn trackpad_scroll(&self) -> ScrollProfile {
        self.trackpad_scroll
    }

    /// Hot-reloads mouse wheel & trackpad scroll profiles across peers inheriting global defaults.
    pub fn set_scroll_profiles(&mut self, mouse_wheel: ScrollProfile, trackpad: ScrollProfile) {
        self.mouse_wheel_scroll = mouse_wheel;
        self.trackpad_scroll = trackpad;
        for ctx in self.peers.values_mut() {
            if ctx
                .input_override
                .as_ref()
                .and_then(|ov| ov.mouse_wheel_scroll)
                .is_none()
            {
                ctx.scroll_pipeline.mouse_wheel = mouse_wheel;
            }
            if ctx
                .input_override
                .as_ref()
                .and_then(|ov| ov.trackpad_scroll)
                .is_none()
            {
                ctx.scroll_pipeline.trackpad = trackpad;
            }
        }
    }

    /// Exports every display's current millimeter origin for [`ControlFrame::TopologySync`].
    pub fn exported_display_origins(&self) -> Vec<SyncedDisplayOrigin> {
        self.graph
            .displays()
            .iter()
            .map(|d| SyncedDisplayOrigin {
                host_id: d.host_id.clone(),
                display_id: d.display_id.clone(),
                origin_x_mm: d.canvas_origin_mm.x,
                origin_y_mm: d.canvas_origin_mm.y,
            })
            .collect()
    }

    /// Applies an incoming [`ControlFrame::TopologySync`] payload while keeping this host's
    /// primary display anchored at `(0, 0)` so relative millimeter geometry matches 1:1 across
    /// every peer without canvas drift. Returns all updated `(host_id, display_id, origin_mm)`.
    pub fn apply_synced_topology(
        &mut self,
        synced: &[SyncedDisplayOrigin],
    ) -> Vec<(String, String, CanvasPointMm)> {
        if synced.is_empty()
            || synced
                .iter()
                .any(|s| !s.origin_x_mm.is_finite() || !s.origin_y_mm.is_finite())
        {
            return Vec::new();
        }
        // Compute translation vector anchoring our primary local display at (0, 0).
        let anchor_id = self
            .local_displays
            .iter()
            .find(|d| d.primary)
            .or_else(|| self.local_displays.first())
            .map(|d| d.display_id.as_str());
        let synced_anchor = anchor_id
            .and_then(|aid| {
                synced
                    .iter()
                    .find(|s| s.host_id == self.local_host_id && s.display_id == aid)
            })
            .or_else(|| synced.iter().find(|s| s.host_id == self.local_host_id));
        let (shift_x, shift_y) = synced_anchor
            .map(|s| (-s.origin_x_mm, -s.origin_y_mm))
            .unwrap_or((0.0, 0.0));

        let mut updated = Vec::new();
        for item in synced {
            let shifted = CanvasPointMm {
                x: item.origin_x_mm + shift_x,
                y: item.origin_y_mm + shift_y,
            };
            if self.update_display_origin(&item.host_id, &item.display_id, shifted) {
                updated.push((item.host_id.clone(), item.display_id.clone(), shifted));
            }
        }
        updated
    }

    /// Hot-updates the local host's display list (monitor plug/unplug or resolution change)
    /// while preserving persisted millimeter overrides for local and remote displays.
    /// Automatically re-snaps any peer whose stale override would leave a seam gap after a
    /// monitor size or scaling change.
    pub fn update_local_displays(
        &mut self,
        displays: Vec<DisplayDescriptor>,
        local_overrides: &HashMap<(String, String), CanvasPointMm>,
        peer_overrides: &HashMap<String, HashMap<(String, String), CanvasPointMm>>,
    ) {
        self.local_displays = displays;
        let dead_corner = self.graph.dead_corner_mm;
        let mut graph = DisplayGraph::new();
        graph.dead_corner_mm = dead_corner;
        graph.set_local_host_displays(&self.local_host_id, &self.local_displays, local_overrides);
        let empty = HashMap::new();
        for (peer_id, ctx) in &self.peers {
            let ov = peer_overrides.get(peer_id).unwrap_or(&empty);
            graph.add_peer_displays(
                &self.local_host_id,
                &self.local_displays,
                peer_id,
                &ctx.displays,
                ctx.side,
                ctx.align,
                ov,
            );
            if !ov.is_empty() && !graph.host_has_any_seam(peer_id) {
                graph.remove_host(peer_id);
                graph.add_peer_displays(
                    &self.local_host_id,
                    &self.local_displays,
                    peer_id,
                    &ctx.displays,
                    ctx.side,
                    ctx.align,
                    &empty,
                );
            }
        }
        self.graph = graph;
        self.refresh_active_speed_ratio();
    }

    /// Hot-updates a connected peer's display list upon receiving [`ControlFrame::DisplaysChanged`].
    /// Automatically re-snaps the peer if a stale persisted override would detach its crossing seam.
    pub fn update_peer_displays(
        &mut self,
        peer_host_id: &str,
        displays: Vec<DisplayDescriptor>,
        overrides: &HashMap<(String, String), CanvasPointMm>,
    ) {
        let Some(ctx) = self.peers.get_mut(peer_host_id) else {
            return;
        };
        ctx.displays = displays;
        let side = ctx.side;
        let align = ctx.align;
        let peer_displays = ctx.displays.clone();
        self.graph.remove_host(peer_host_id);
        self.graph.add_peer_displays(
            &self.local_host_id,
            &self.local_displays,
            peer_host_id,
            &peer_displays,
            side,
            align,
            overrides,
        );
        if !overrides.is_empty() && !self.graph.host_has_any_seam(peer_host_id) {
            let empty = HashMap::new();
            self.graph.remove_host(peer_host_id);
            self.graph.add_peer_displays(
                &self.local_host_id,
                &self.local_displays,
                peer_host_id,
                &peer_displays,
                side,
                align,
                &empty,
            );
        }
        self.refresh_active_speed_ratio();
    }

    fn refresh_active_speed_ratio(&mut self) {
        if let ControlState::Sending {
            ref target_host_id,
            ref remote_display_id,
            ..
        } = self.state
        {
            let src_id = self
                .local_displays
                .iter()
                .find(|d| d.primary)
                .or_else(|| self.local_displays.first())
                .map(|d| d.display_id.as_str());
            self.active_speed_ratio =
                self.compute_active_speed_ratio(src_id, target_host_id, remote_display_id);
        }
    }

    /// Resets all displays back to clean default side-snapped millimeter positions.
    pub fn reset_layout(&mut self) {
        let dead_corner = self.graph.dead_corner_mm;
        let mut graph = DisplayGraph::new();
        graph.dead_corner_mm = dead_corner;
        let empty = HashMap::new();
        graph.set_local_host_displays(&self.local_host_id, &self.local_displays, &empty);
        for (peer_id, ctx) in &self.peers {
            graph.add_peer_displays(
                &self.local_host_id,
                &self.local_displays,
                peer_id,
                &ctx.displays,
                ctx.side,
                ctx.align,
                &empty,
            );
        }
        self.graph = graph;
    }

    /// Live hot-updates a display's physical millimeter origin on the unified 2D canvas.
    pub fn update_display_origin(
        &mut self,
        host_id: &str,
        display_id: &str,
        origin_mm: CanvasPointMm,
    ) -> bool {
        let maybe_node = self
            .graph
            .displays()
            .iter()
            .find(|d| d.host_id == host_id && d.display_id == display_id)
            .cloned();
        if let Some(mut node) = maybe_node {
            node.canvas_origin_mm = origin_mm;
            self.graph.add_display(node);
            true
        } else {
            false
        }
    }

    /// Switches control instantaneously (`target_host_id: Some(id)` jumps directly to `id`;
    /// `None` cycles `Local -> Peer 1 -> Peer 2 -> ... -> Local`).
    pub fn trigger_instant_switch(
        &mut self,
        pointer_abs: Option<(i32, i32)>,
        target_host_id: Option<&str>,
        now_ms: u64,
    ) -> Vec<KvmAction> {
        let mut actions = Vec::new();
        if self.paused {
            return actions;
        }
        let outgoing_peers: Vec<String> = self
            .peers
            .iter()
            .filter(|(_, ctx)| ctx.direction.allows_outgoing() && !ctx.remote_paused)
            .map(|(id, _)| id.clone())
            .collect();

        if let Some(explicit) = target_host_id {
            if explicit == self.local_host_id {
                match self.state.clone() {
                    ControlState::Sending { .. } => {
                        let warp = self.last_exit_pos.or_else(|| self.local_center_fallback());
                        self.finish_sending_to_local(now_ms, warp, &mut actions);
                    }
                    ControlState::Receiving {
                        source_host_id,
                        epoch,
                        local_display_id,
                    } => {
                        self.release_received_inputs(&source_host_id, &mut actions);
                        self.state = ControlState::Local;
                        self.last_transition_ms = now_ms;
                        self.inactive_cursor_hidden = false;
                        actions.push(KvmAction::EnsureLocalCursorVisible);
                        actions.push(KvmAction::SendControl {
                            target_host_id: source_host_id,
                            frame: ControlFrame::Leave {
                                epoch,
                                source_display_id: local_display_id,
                                edge: Edge::Left,
                                offset_mm: NON_EDGE_LEAVE_OFFSET_MM,
                            },
                        });
                    }
                    ControlState::Local => {}
                }
                return actions;
            }
            if outgoing_peers.iter().any(|p| p == explicit) {
                self.switch_sending_to_peer(explicit, pointer_abs, now_ms, &mut actions);
            }
            return actions;
        }

        // Cycle mode: Local -> Peer[0] -> Peer[1] -> ... -> Local
        match &self.state {
            ControlState::Local => {
                if let Some(first) = outgoing_peers.first().cloned() {
                    self.switch_sending_to_peer(&first, pointer_abs, now_ms, &mut actions);
                }
            }
            ControlState::Sending { target_host_id, .. } => {
                let current = target_host_id.clone();
                if let Some(idx) = outgoing_peers.iter().position(|p| p == &current) {
                    if let Some(next_peer) = outgoing_peers.get(idx + 1).cloned() {
                        self.switch_sending_to_peer(&next_peer, pointer_abs, now_ms, &mut actions);
                        return actions;
                    }
                }
                let warp = self.last_exit_pos.or_else(|| self.local_center_fallback());
                self.finish_sending_to_local(now_ms, warp, &mut actions);
            }
            ControlState::Receiving {
                source_host_id,
                epoch,
                local_display_id,
            } => {
                let source = source_host_id.clone();
                let ev_epoch = *epoch;
                let disp = local_display_id.clone();
                self.release_received_inputs(&source, &mut actions);
                self.state = ControlState::Local;
                self.last_transition_ms = now_ms;
                self.inactive_cursor_hidden = false;
                actions.push(KvmAction::EnsureLocalCursorVisible);
                actions.push(KvmAction::SendControl {
                    target_host_id: source,
                    frame: ControlFrame::Leave {
                        epoch: ev_epoch,
                        source_display_id: disp,
                        edge: Edge::Left,
                        offset_mm: NON_EDGE_LEAVE_OFFSET_MM,
                    },
                });
            }
        }
        actions
    }

    fn switch_sending_to_peer(
        &mut self,
        target_host_id: &str,
        pointer_abs: Option<(i32, i32)>,
        now_ms: u64,
        actions: &mut Vec<KvmAction>,
    ) {
        let Some((remote_display_id, rx, ry)) = self.host_primary_center(target_host_id) else {
            return;
        };

        // If already sending to another peer, release held inputs on the previous peer cleanly.
        // If currently receiving from another peer, release injected inputs and send Leave so
        // the previous sender immediately exits Sending.
        match self.state.clone() {
            ControlState::Sending {
                target_host_id: prev_target,
                ..
            } => {
                if prev_target == target_host_id {
                    return;
                }
                self.release_sending_peer(&prev_target, true, actions);
            }
            ControlState::Receiving {
                source_host_id,
                epoch: prev_epoch,
                local_display_id,
            } => {
                self.release_received_inputs(&source_host_id, actions);
                actions.push(KvmAction::SendControl {
                    target_host_id: source_host_id,
                    frame: ControlFrame::Leave {
                        epoch: prev_epoch,
                        source_display_id: local_display_id,
                        edge: Edge::Left,
                        offset_mm: NON_EDGE_LEAVE_OFFSET_MM,
                    },
                });
            }
            ControlState::Local => {}
        }

        let already_swallowing = self.is_sending();
        let epoch = self.allocate_epoch();
        let from = pointer_abs
            .or(self.last_exit_pos)
            .or_else(|| self.local_center_fallback())
            .unwrap_or((100, 100));
        let anchor = self
            .local_bezel_park_anchor()
            .or_else(|| self.local_center_fallback())
            .unwrap_or(from);

        let lid = self.local_primary_id();
        self.active_speed_ratio =
            self.compute_active_speed_ratio(lid.as_deref(), target_host_id, &remote_display_id);
        self.state = ControlState::Sending {
            target_host_id: target_host_id.to_owned(),
            epoch,
            remote_display_id: remote_display_id.clone(),
        };
        self.last_transition_ms = now_ms;
        if !already_swallowing {
            self.last_exit_pos = Some(from);
            self.inactive_cursor_hidden = false;
            actions.push(KvmAction::EnterRemoteSwallowing {
                target_host_id: target_host_id.to_owned(),
                anchor,
                from,
                to: (rx, ry),
            });
        } else {
            actions.push(KvmAction::SwitchSendingTarget {
                target_host_id: target_host_id.to_owned(),
            });
        }
        self.shake_detector.reset();
        if let Some(ctx) = self.peers.get_mut(target_host_id) {
            ctx.key_engine.clear_in_flight();
            ctx.scroll_pipeline.reset_remainder();
            ctx.gesture_engine.reset_continuous_state();
        }
        actions.push(KvmAction::SendControl {
            target_host_id: target_host_id.to_owned(),
            frame: ControlFrame::Enter {
                epoch,
                target_display_id: remote_display_id,
                x: rx,
                y: ry,
            },
        });
    }

    /// Processes a physical input event captured from the local OS hook.
    pub fn on_local_captured(&mut self, captured: CapturedEvent, now_ms: u64) -> Vec<KvmAction> {
        let mut actions = Vec::new();

        if let InputEvent::Key {
            key: PhysicalKey::Code(code),
            state,
        } = captured.event
        {
            if let Some(bit) = held_mod_bit(code) {
                if state.is_pressed() {
                    self.local_held_mod_keys |= bit;
                } else {
                    self.local_held_mod_keys &= !bit;
                }
            }
            let held_mods = held_mods_mask(self.local_held_mod_keys);
            if code == self.hotkeys.pause.key {
                if !state.is_pressed() && self.pause_key_down {
                    self.pause_key_down = false;
                    return actions;
                }
                if state.is_pressed()
                    && (self.pause_key_down || hotkey_matches(&self.hotkeys.pause, code, held_mods))
                {
                    if self.pause_key_down {
                        return actions;
                    }
                    self.pause_key_down = true;
                    return self.set_paused(!self.paused, now_ms);
                }
            }
            if code == self.hotkeys.cursor_lock.key {
                if !state.is_pressed() && self.cursor_lock_key_down {
                    self.cursor_lock_key_down = false;
                    return actions;
                }
                if !self.paused
                    && state.is_pressed()
                    && (self.cursor_lock_key_down
                        || hotkey_matches(&self.hotkeys.cursor_lock, code, held_mods))
                {
                    if self.cursor_lock_key_down {
                        return actions;
                    }
                    self.cursor_lock_key_down = true;
                    return self.set_cursor_lock(None);
                }
            }
            if code == self.hotkeys.switch_host.key {
                if !state.is_pressed() && self.switch_host_key_down {
                    self.switch_host_key_down = false;
                    return actions;
                }
                if !self.paused
                    && state.is_pressed()
                    && (self.switch_host_key_down
                        || hotkey_matches(&self.hotkeys.switch_host, code, held_mods))
                {
                    if self.switch_host_key_down {
                        return actions;
                    }
                    self.switch_host_key_down = true;
                    return self.trigger_instant_switch(captured.pointer_abs, None, now_ms);
                }
            }
            if code == self.hotkeys.grab_context.key {
                if !state.is_pressed() && self.grab_context_key_down {
                    self.grab_context_key_down = false;
                    return actions;
                }
                if !self.paused
                    && state.is_pressed()
                    && (self.grab_context_key_down
                        || hotkey_matches(&self.hotkeys.grab_context, code, held_mods))
                {
                    if self.grab_context_key_down {
                        return actions;
                    }
                    self.grab_context_key_down = true;
                    return vec![KvmAction::PullRemoteContext];
                }
            }
        }

        if self.paused {
            return actions;
        }
        match self.state.clone() {
            ControlState::Local => {
                record_local_telemetry(captured.event);
                if self.inactive_cursor_hidden {
                    self.inactive_cursor_hidden = false;
                    actions.push(KvmAction::EnsureLocalCursorVisible);
                }
                if self.cursor_locked
                    || (self.prevent_fullscreen_crossing && self.fullscreen_active)
                {
                    self.clear_crossing_gates();
                    return actions;
                }
                let InputEvent::MouseMoveRel { dx, dy } = captured.event else {
                    return actions;
                };
                let Some((px, py)) = captured.pointer_abs else {
                    return actions;
                };
                let Some(crossing) =
                    self.graph
                        .check_crossing(&self.local_host_id, px, py, EDGE_THRESHOLD_PX)
                else {
                    self.gate.leave_edge();
                    return actions;
                };
                if now_ms.saturating_sub(self.last_transition_ms) < CROSSING_COOLDOWN_MS
                    && self.local_return_edge != Some(crossing.exit_edge)
                {
                    return actions;
                }
                let Some(peer_ctx) = self.peers.get(&crossing.target_host_id) else {
                    self.clear_crossing_gates();
                    return actions;
                };
                if !peer_ctx.direction.allows_outgoing()
                    || peer_ctx.remote_paused
                    || !self.crossing_modifier_satisfied(captured.modifier_mask)
                {
                    self.clear_crossing_gates();
                    return actions;
                }
                let outward = outward_delta(crossing.exit_edge, dx, dy);
                if outward <= 0.0 {
                    // Only reset accumulated bezel push when moving back *inward* into the screen;
                    // pure tangential jitter along the seam (e.g. `dx=1, dy=0` on a Top/Bottom seam)
                    // should not wipe out an in-progress push within the 400ms window.
                    if outward_delta(crossing.exit_edge.opposite(), dx, dy) > 0.0 {
                        self.gate.leave_edge();
                    }
                    return actions;
                }

                // In Hold-Modifier mode, holding the required modifier crosses immediately
                // without requiring extra push resistance or clobbering `edge_push_px`.
                let threshold = if self.crossing_modifier != CrossingModifier::None {
                    0.0
                } else {
                    self.edge_push_px
                };
                if !self
                    .gate
                    .allows(crossing.exit_edge, now_ms, outward, threshold)
                {
                    return actions;
                }

                let epoch = self.allocate_epoch();
                let target_host_id = crossing.target_host_id.clone();
                self.active_speed_ratio = self.compute_active_speed_ratio(
                    Some(&crossing.source_display_id),
                    &target_host_id,
                    &crossing.target_display_id,
                );
                self.state = ControlState::Sending {
                    target_host_id: target_host_id.clone(),
                    epoch,
                    remote_display_id: crossing.target_display_id.clone(),
                };
                self.last_transition_ms = now_ms;
                self.last_exit_pos = Some((px, py));
                self.shake_detector.reset();
                if let Some(ctx) = self.peers.get_mut(&target_host_id) {
                    ctx.key_engine.clear_in_flight();
                    ctx.scroll_pipeline.reset_remainder();
                    ctx.gesture_engine.reset_continuous_state();
                }

                let anchor = self
                    .local_bezel_park_anchor()
                    .unwrap_or_else(|| inset_anchor_from_edge((px, py), crossing.exit_edge, 32));
                logbuf::push_log_with_meta(
                    "INFO",
                    "rimless::crossing",
                    Some("crossing"),
                    Some(&target_host_id),
                    format!(
                        "Crossed {:?} edge -> {} ({})",
                        crossing.exit_edge, target_host_id, crossing.target_display_id
                    ),
                );
                logbuf::record_crossing(
                    "outgoing",
                    Some(&target_host_id),
                    format!("Edge {:?} -> {}", crossing.exit_edge, target_host_id),
                );
                actions.push(KvmAction::EnterRemoteSwallowing {
                    target_host_id: target_host_id.clone(),
                    anchor,
                    from: (px, py),
                    to: (crossing.entry_x, crossing.entry_y),
                });
                actions.push(KvmAction::SendControl {
                    target_host_id,
                    frame: ControlFrame::Enter {
                        epoch,
                        target_display_id: crossing.target_display_id,
                        x: crossing.entry_x,
                        y: crossing.entry_y,
                    },
                });
            }
            ControlState::Sending { target_host_id, .. } => {
                if let InputEvent::MouseMoveRel { dx, .. } = captured.event {
                    if self.shake_enabled && self.shake_detector.feed(dx, now_ms) {
                        let fallback = self.last_exit_pos.or_else(|| self.local_center_fallback());
                        self.finish_sending_to_local(now_ms, fallback, &mut actions);
                        return actions;
                    }
                }

                let Some(ctx) = self.peers.get_mut(&target_host_id) else {
                    self.finish_sending_to_local(now_ms, None, &mut actions);
                    return actions;
                };

                if let InputEvent::Key { key, state } = captured.event {
                    let (translated, rule_name) =
                        ctx.key_engine.translate_events_traced(key, state);
                    if logbuf::is_activity_capture_active() {
                        let mapped_labels: Vec<String> = translated
                            .iter()
                            .filter(|(_, s)| *s == KeyState::Pressed || translated.len() == 1)
                            .map(|(k, _)| format_physical_key(*k))
                            .collect();
                        logbuf::record_key(
                            "outgoing",
                            Some(&target_host_id),
                            format_physical_key(key),
                            mapped_labels,
                            format_key_state(state),
                            rule_name,
                            ctx.key_engine.foreground_app().map(str::to_owned),
                        );
                    }
                    for (translated_key, translated_state) in translated {
                        let ev = InputEvent::Key {
                            key: translated_key,
                            state: translated_state,
                        };
                        ctx.sent_guard.observe(&ev);
                        actions.push(KvmAction::SendInput {
                            target_host_id: target_host_id.clone(),
                            event: ev,
                        });
                    }
                    return actions;
                }

                let outbound = match captured.event {
                    InputEvent::TrackpadGesture(_) => return actions,
                    InputEvent::MouseMoveRel { dx, dy } => {
                        let sdx = dx * self.active_speed_ratio;
                        let sdy = dy * self.active_speed_ratio;
                        logbuf::record_mouse_move("outgoing", Some(&target_host_id), sdx, sdy);
                        InputEvent::MouseMoveRel { dx: sdx, dy: sdy }
                    }
                    InputEvent::Scroll { source, delta } => {
                        let transformed = match ctx.scroll_pipeline.process(source, delta) {
                            Some(TargetScrollOutput::MacOSScroll {
                                continuous_pixels,
                                dx,
                                dy,
                            }) => InputEvent::Scroll {
                                source,
                                delta: if continuous_pixels {
                                    ScrollDelta::Pixel {
                                        dx: dx as f32,
                                        dy: dy as f32,
                                    }
                                } else {
                                    ScrollDelta::Line {
                                        dx: dx as f32,
                                        dy: dy as f32,
                                    }
                                },
                            },
                            Some(TargetScrollOutput::WindowsWheelUnits { dx, dy }) => {
                                InputEvent::Scroll {
                                    source,
                                    delta: ScrollDelta::Line {
                                        dx: dx as f32 / 120.0,
                                        dy: dy as f32 / 120.0,
                                    },
                                }
                            }
                            None => return actions,
                        };
                        if let InputEvent::Scroll { delta: out_d, .. } = transformed {
                            let (sdx, sdy) = scroll_xy(out_d);
                            logbuf::record_scroll(
                                "outgoing",
                                Some(&target_host_id),
                                format_scroll_source(source),
                                sdx,
                                sdy,
                            );
                        }
                        transformed
                    }
                    InputEvent::ScrollPhased {
                        source,
                        delta,
                        scroll_phase,
                        momentum_phase,
                    } => {
                        let is_boundary = matches!(scroll_phase, 1 | 4 | 8 | 128)
                            || matches!(momentum_phase, 1 | 3);
                        let transformed = match ctx.scroll_pipeline.process(source, delta) {
                            Some(TargetScrollOutput::MacOSScroll {
                                continuous_pixels,
                                dx,
                                dy,
                            }) => InputEvent::ScrollPhased {
                                source,
                                delta: if continuous_pixels {
                                    ScrollDelta::Pixel {
                                        dx: dx as f32,
                                        dy: dy as f32,
                                    }
                                } else {
                                    ScrollDelta::Line {
                                        dx: dx as f32,
                                        dy: dy as f32,
                                    }
                                },
                                scroll_phase,
                                momentum_phase,
                            },
                            Some(TargetScrollOutput::WindowsWheelUnits { dx, dy }) => {
                                InputEvent::Scroll {
                                    source,
                                    delta: ScrollDelta::Line {
                                        dx: dx as f32 / 120.0,
                                        dy: dy as f32 / 120.0,
                                    },
                                }
                            }
                            None if is_boundary => InputEvent::ScrollPhased {
                                source,
                                delta: ScrollDelta::Pixel { dx: 0.0, dy: 0.0 },
                                scroll_phase,
                                momentum_phase,
                            },
                            None => return actions,
                        };
                        match transformed {
                            InputEvent::Scroll { delta: out_d, .. }
                            | InputEvent::ScrollPhased { delta: out_d, .. } => {
                                let (sdx, sdy) = scroll_xy(out_d);
                                logbuf::record_scroll(
                                    "outgoing",
                                    Some(&target_host_id),
                                    format_scroll_source(source),
                                    sdx,
                                    sdy,
                                );
                            }
                            _ => {}
                        }
                        transformed
                    }
                    InputEvent::MouseButton { button, state } => {
                        logbuf::record_mouse_button(
                            "outgoing",
                            Some(&target_host_id),
                            &format!("{button:?}"),
                            format_key_state(state),
                        );
                        InputEvent::MouseButton { button, state }
                    }
                    other => other,
                };
                ctx.sent_guard.observe(&outbound);
                actions.push(KvmAction::SendInput {
                    target_host_id,
                    event: outbound,
                });
            }
            ControlState::Receiving {
                source_host_id,
                epoch,
                local_display_id,
            } => {
                if now_ms.saturating_sub(self.last_transition_ms) < CROSSING_COOLDOWN_MS {
                    return actions;
                }
                let meaningful_motion = match captured.event {
                    InputEvent::MouseMoveRel { dx, dy } => {
                        dx.abs() >= LOCAL_RECLAIM_MIN_DELTA || dy.abs() >= LOCAL_RECLAIM_MIN_DELTA
                    }
                    InputEvent::Key { .. }
                    | InputEvent::MouseButton { .. }
                    | InputEvent::Scroll { .. }
                    | InputEvent::ScrollPhased { .. }
                    | InputEvent::TrackpadGesture(_) => true,
                    InputEvent::MouseMoveAbs { .. } => false,
                };
                if meaningful_motion {
                    self.release_received_inputs(&source_host_id, &mut actions);
                    self.state = ControlState::Local;
                    self.last_transition_ms = now_ms;
                    actions.push(KvmAction::SendControl {
                        target_host_id: source_host_id,
                        frame: ControlFrame::Leave {
                            epoch,
                            source_display_id: local_display_id,
                            edge: Edge::Left,
                            offset_mm: NON_EDGE_LEAVE_OFFSET_MM,
                        },
                    });
                }
            }
        }

        actions
    }

    /// Processes a reliable TCP [`ControlFrame`] received from `from_host_id`.
    pub fn on_remote_control(
        &mut self,
        from_host_id: &str,
        frame: ControlFrame,
        now_ms: u64,
    ) -> Vec<KvmAction> {
        let mut actions = Vec::new();
        match frame {
            ControlFrame::Enter {
                epoch,
                target_display_id,
                x,
                y,
            } => {
                self.next_epoch = self.next_epoch.max(epoch.saturating_add(1));
                let allows_in = self
                    .peers
                    .get(from_host_id)
                    .is_some_and(|ctx| ctx.direction.allows_incoming());
                if self.paused || !allows_in {
                    actions.push(KvmAction::SendControl {
                        target_host_id: from_host_id.to_owned(),
                        frame: ControlFrame::Leave {
                            epoch,
                            source_display_id: target_display_id,
                            edge: Edge::Left,
                            offset_mm: NON_EDGE_LEAVE_OFFSET_MM,
                        },
                    });
                    return actions;
                }

                if let ControlState::Sending {
                    target_host_id: prev_target,
                    epoch: my_epoch,
                    ..
                } = self.state.clone()
                {
                    let remote_wins = epoch > my_epoch
                        || (epoch == my_epoch && from_host_id > self.local_host_id.as_str());
                    if !remote_wins {
                        // In a 3-host mesh, a 3rd peer `from_host_id` that lost the tie never
                        // received an `Enter` from us — reply `Leave` so it exits `Sending`.
                        if prev_target != from_host_id {
                            actions.push(KvmAction::SendControl {
                                target_host_id: from_host_id.to_owned(),
                                frame: ControlFrame::Leave {
                                    epoch,
                                    source_display_id: target_display_id,
                                    edge: Edge::Left,
                                    offset_mm: NON_EDGE_LEAVE_OFFSET_MM,
                                },
                            });
                        }
                        return actions;
                    }
                    self.release_sending_peer(
                        &prev_target,
                        prev_target != from_host_id,
                        &mut actions,
                    );
                    actions.push(KvmAction::ExitRemoteSwallowing { warp_to: None });
                } else if let ControlState::Receiving {
                    source_host_id,
                    epoch: prev_epoch,
                    local_display_id,
                } = self.state.clone()
                {
                    self.release_received_inputs(&source_host_id, &mut actions);
                    // Notify the evicted sender so it immediately exits `Sending` instead of
                    // staying stuck swallowing local input while we now receive from `from_host_id`.
                    if source_host_id != from_host_id {
                        actions.push(KvmAction::SendControl {
                            target_host_id: source_host_id,
                            frame: ControlFrame::Leave {
                                epoch: prev_epoch,
                                source_display_id: local_display_id,
                                edge: Edge::Left,
                                offset_mm: NON_EDGE_LEAVE_OFFSET_MM,
                            },
                        });
                    }
                }

                self.inactive_cursor_hidden = false;
                self.local_return_edge = None;
                self.clear_crossing_gates();
                // A hotkey switch lands in the center and gets no seam reversal edge.
                self.last_entry_edge = self
                    .graph
                    .find_display(&self.local_host_id, x, y)
                    .filter(|display| display.display_id == target_display_id)
                    .and_then(|display| display.hit_edge(x, y, self.graph.entry_inset_px));
                self.state = ControlState::Receiving {
                    source_host_id: from_host_id.to_owned(),
                    epoch,
                    local_display_id: target_display_id,
                };
                self.last_transition_ms = now_ms;
                actions.push(KvmAction::ResetLocalInjectorModifiers);
                actions.push(KvmAction::WarpLocalCursor(x, y));
            }
            ControlFrame::Leave {
                epoch,
                source_display_id,
                edge,
                offset_mm,
            } => {
                self.next_epoch = self.next_epoch.max(epoch.saturating_add(1));
                if let ControlState::Sending {
                    target_host_id,
                    epoch: my_epoch,
                    ..
                } = self.state.clone()
                {
                    if target_host_id == from_host_id && epoch >= my_epoch {
                        let warp_to = self.graph.resolve_return_position(
                            &self.local_host_id,
                            from_host_id,
                            &source_display_id,
                            edge,
                            offset_mm,
                        );
                        self.finish_sending_to_local(
                            now_ms,
                            warp_to.or(self.last_exit_pos),
                            &mut actions,
                        );
                        if warp_to.is_some() && offset_mm >= 0.0 {
                            self.local_return_edge = Some(edge.opposite());
                        }
                    }
                }
            }
            ControlFrame::Handoff {
                epoch,
                target_host_id: next_host_id,
                target_display_id,
                x,
                y,
            } => {
                self.next_epoch = self.next_epoch.max(epoch.saturating_add(1));
                if let ControlState::Sending {
                    target_host_id: cur_target,
                    epoch: my_epoch,
                    ..
                } = self.state.clone()
                {
                    if cur_target == from_host_id && epoch >= my_epoch {
                        // Seamless A -> B -> C direct mesh handoff!
                        let can_reach_next = self
                            .peers
                            .get(&next_host_id)
                            .is_some_and(|c| c.direction.allows_outgoing() && !c.remote_paused);
                        if can_reach_next {
                            self.release_sending_peer(&cur_target, true, &mut actions);

                            let next_epoch = self.allocate_epoch();
                            let lid = self.local_primary_id();
                            self.active_speed_ratio = self.compute_active_speed_ratio(
                                lid.as_deref(),
                                &next_host_id,
                                &target_display_id,
                            );
                            self.shake_detector.reset();
                            if let Some(ctx) = self.peers.get_mut(&next_host_id) {
                                ctx.key_engine.clear_in_flight();
                                ctx.scroll_pipeline.reset_remainder();
                                ctx.gesture_engine.reset_continuous_state();
                            }
                            self.state = ControlState::Sending {
                                target_host_id: next_host_id.clone(),
                                epoch: next_epoch,
                                remote_display_id: target_display_id.clone(),
                            };
                            self.last_transition_ms = now_ms;
                            actions.push(KvmAction::SwitchSendingTarget {
                                target_host_id: next_host_id.clone(),
                            });
                            if let Some(ctx) = self.peers.get_mut(&next_host_id) {
                                ctx.key_engine.clear_in_flight();
                            }
                            actions.push(KvmAction::SendControl {
                                target_host_id: next_host_id,
                                frame: ControlFrame::Enter {
                                    epoch: next_epoch,
                                    target_display_id,
                                    x,
                                    y,
                                },
                            });
                        } else {
                            // Third host not directly connected -> safely return to Local.
                            let warp = self.last_exit_pos.or_else(|| self.local_center_fallback());
                            self.finish_sending_to_local(now_ms, warp, &mut actions);
                        }
                    }
                }
            }
            ControlFrame::ReleaseAllKeys => {
                self.release_received_inputs(from_host_id, &mut actions);
                if matches!(&self.state, ControlState::Receiving { source_host_id, .. } if source_host_id == from_host_id)
                {
                    self.state = ControlState::Local;
                    self.last_transition_ms = now_ms;
                }
            }
            ControlFrame::ForegroundAppChanged { app_id } => {
                if let Some(ctx) = self.peers.get_mut(from_host_id) {
                    ctx.key_engine.set_foreground_app(Some(app_id));
                }
            }
            _ => {}
        }
        actions
    }

    /// Processes one decrypted [`InputEvent`] arriving from `from_host_id`.
    pub fn on_remote_input(&mut self, from_host_id: &str, event: InputEvent) -> Vec<KvmAction> {
        let mut actions = Vec::new();
        let ControlState::Receiving {
            ref source_host_id, ..
        } = self.state
        else {
            return actions;
        };
        if source_host_id != from_host_id {
            return actions;
        }
        let Some(ctx) = self.peers.get_mut(from_host_id) else {
            return actions;
        };

        // Scroll translation runs on the sending host so global and per-device scroll settings
        // match keymap and gesture semantics. Pass received scroll events straight to injection.
        let transformed = event;

        if logbuf::is_activity_capture_active() {
            match transformed {
                InputEvent::MouseMoveRel { dx, dy } => {
                    logbuf::record_mouse_move("incoming", Some(from_host_id), dx, dy);
                }
                InputEvent::Scroll { source, delta }
                | InputEvent::ScrollPhased { source, delta, .. } => {
                    let (dx, dy) = scroll_xy(delta);
                    logbuf::record_scroll(
                        "incoming",
                        Some(from_host_id),
                        format_scroll_source(source),
                        dx,
                        dy,
                    );
                }
                InputEvent::MouseButton { button, state } => {
                    logbuf::record_mouse_button(
                        "incoming",
                        Some(from_host_id),
                        &format!("{button:?}"),
                        format_key_state(state),
                    );
                }
                InputEvent::Key { key, state } => {
                    let label = format_physical_key(key);
                    logbuf::record_key(
                        "incoming",
                        Some(from_host_id),
                        label.clone(),
                        vec![label],
                        format_key_state(state),
                        None,
                        None,
                    );
                }
                InputEvent::TrackpadGesture(g) => {
                    logbuf::record_gesture(
                        "incoming",
                        Some(from_host_id),
                        format_gesture_label(g),
                        None,
                    );
                }
                InputEvent::MouseMoveAbs { .. } => {}
            }
        }
        ctx.received_guard.observe(&transformed);
        actions.push(KvmAction::InjectLocalInput(transformed));
        actions
    }

    /// Evaluates whether an injected pointer move hit an outer seam while `Receiving`:
    /// - If the adjacent display belongs to the current `source_host_id`, emits `Leave` back.
    /// - If it belongs to a 3rd mesh host `C`, emits `Handoff` to `source_host_id` so `A`
    ///   seamlessly transitions directly to `C` (1-hop mesh routing)!
    pub fn check_receiving_return_edge(
        &mut self,
        dx: f32,
        dy: f32,
        cursor_pos: (i32, i32),
        now_ms: u64,
    ) -> Vec<KvmAction> {
        let mut actions = Vec::new();
        let ControlState::Receiving {
            source_host_id,
            epoch,
            ..
        } = self.state.clone()
        else {
            return actions;
        };
        if self.prevent_fullscreen_crossing && self.fullscreen_active {
            self.clear_crossing_gates();
            return actions;
        }
        let (cx, cy) = cursor_pos;
        let Some(crossing) =
            self.graph
                .check_crossing(&self.local_host_id, cx, cy, EDGE_THRESHOLD_PX)
        else {
            self.clear_crossing_gates();
            return actions;
        };
        // During the guard period, only an outward push back across the
        // entry edge can return control. Keep the configured push threshold.
        if now_ms.saturating_sub(self.last_transition_ms) < CROSSING_COOLDOWN_MS
            && (crossing.target_host_id != source_host_id
                || self.last_entry_edge != Some(crossing.exit_edge))
        {
            self.clear_crossing_gates();
            return actions;
        }
        if !self.received_crossing_modifier_satisfied(&source_host_id) {
            self.clear_crossing_gates();
            return actions;
        }
        let outward = outward_delta(crossing.exit_edge, dx, dy);
        if outward <= 0.0 {
            if outward_delta(crossing.exit_edge.opposite(), dx, dy) > 0.0 {
                self.clear_crossing_gates();
            }
            return actions;
        }
        let threshold = if self.crossing_modifier != CrossingModifier::None {
            0.0
        } else {
            self.edge_push_px
        };
        if !self
            .gate
            .allows(crossing.exit_edge, now_ms, outward, threshold)
        {
            return actions;
        }

        if crossing.target_host_id == source_host_id {
            self.release_received_inputs(&source_host_id, &mut actions);
            self.state = ControlState::Local;
            self.last_transition_ms = now_ms;
            self.inactive_cursor_hidden = true;
            actions.push(KvmAction::HideInactiveCursor {
                park_at: self.local_inactive_park_anchor(),
            });
            actions.push(KvmAction::SendControl {
                target_host_id: source_host_id,
                frame: ControlFrame::Leave {
                    epoch,
                    source_display_id: crossing.source_display_id,
                    edge: crossing.exit_edge,
                    offset_mm: crossing.display_offset_mm,
                },
            });
        } else if crossing.target_host_id != self.local_host_id
            && self
                .peers
                .get(&crossing.target_host_id)
                .is_none_or(|c| !c.remote_paused)
        {
            // Crossed off B directly into a 3rd host C -> request A->C handoff!
            self.release_received_inputs(&source_host_id, &mut actions);
            self.state = ControlState::Local;
            self.last_transition_ms = now_ms;
            self.inactive_cursor_hidden = true;
            actions.push(KvmAction::HideInactiveCursor {
                park_at: self.local_inactive_park_anchor(),
            });
            actions.push(KvmAction::SendControl {
                target_host_id: source_host_id,
                frame: ControlFrame::Handoff {
                    epoch,
                    target_host_id: crossing.target_host_id,
                    target_display_id: crossing.target_display_id,
                    x: crossing.entry_x,
                    y: crossing.entry_y,
                },
            });
        }
        actions
    }

    /// Routes a 3-finger / 2-finger gesture detected by `MultitouchSupport.framework` to the
    /// active remote peer while `Sending` (leaving `Local` 100% native to macOS), applying
    /// per-peer gesture mode and discrete gesture rule overrides.
    pub fn on_multitouch_gesture(&mut self, gesture: TrackpadGesture) -> Vec<KvmAction> {
        let ControlState::Sending { target_host_id, .. } = self.state.clone() else {
            return Vec::new();
        };
        let Some(ctx) = self.peers.get_mut(&target_host_id) else {
            return Vec::new();
        };
        let effective_mode = ctx
            .input_override
            .as_ref()
            .and_then(|ov| ov.gesture_mode)
            .unwrap_or(self.gesture_mode);
        if effective_mode == GestureMode::Off {
            return Vec::new();
        }
        match ctx.gesture_engine.translate(gesture) {
            GestureTranslation::PassThrough(g) => {
                logbuf::record_gesture(
                    "outgoing",
                    Some(&target_host_id),
                    format_gesture_label(g),
                    None,
                );
                vec![KvmAction::SendInput {
                    target_host_id,
                    event: InputEvent::TrackpadGesture(g),
                }]
            }
            GestureTranslation::EmitKeys(keys) => {
                if logbuf::is_activity_capture_active() {
                    let labels: Vec<String> = keys
                        .iter()
                        .filter(|(_, s)| *s == KeyState::Pressed)
                        .map(|(k, _)| format_physical_key(*k))
                        .collect();
                    logbuf::record_gesture(
                        "outgoing",
                        Some(&target_host_id),
                        format!("{} → {}", format_gesture_label(gesture), labels.join("+")),
                        Some("gesture-chord".into()),
                    );
                }
                keys.into_iter()
                    .map(|(key, state)| KvmAction::SendInput {
                        target_host_id: target_host_id.clone(),
                        event: InputEvent::Key { key, state },
                    })
                    .collect()
            }
            GestureTranslation::Drop => {
                logbuf::record_gesture(
                    "outgoing",
                    Some(&target_host_id),
                    format!("{} (disabled)", format_gesture_label(gesture)),
                    Some("gesture-disabled".into()),
                );
                Vec::new()
            }
        }
    }

    /// Handles emergency escape, heartbeat timeout, or shutdown: unconditionally returns to
    /// [`ControlState::Local`] and releases all held remote and locally-injected inputs.
    pub fn on_emergency_or_disconnect(&mut self, now_ms: u64) -> Vec<KvmAction> {
        let mut actions = Vec::new();
        match self.state.clone() {
            ControlState::Sending { .. } => {
                self.finish_sending_to_local(now_ms, None, &mut actions);
            }
            ControlState::Receiving { source_host_id, .. } => {
                self.release_received_inputs(&source_host_id, &mut actions);
                self.state = ControlState::Local;
                self.last_transition_ms = now_ms;
            }
            ControlState::Local => {}
        }
        actions
    }

    fn allocate_epoch(&mut self) -> u64 {
        let e = self.next_epoch;
        self.next_epoch = self.next_epoch.saturating_add(1);
        e
    }

    fn release_sending_peer(
        &mut self,
        target_host_id: &str,
        send_release_all_keys: bool,
        actions: &mut Vec<KvmAction>,
    ) {
        if let Some(ctx) = self.peers.get_mut(target_host_id) {
            for rel in ctx.sent_guard.release_all() {
                actions.push(KvmAction::SendInput {
                    target_host_id: target_host_id.to_owned(),
                    event: rel,
                });
            }
            ctx.key_engine.clear_in_flight();
            ctx.gesture_engine.reset_continuous_state();
        }
        if send_release_all_keys {
            actions.push(KvmAction::SendControl {
                target_host_id: target_host_id.to_owned(),
                frame: ControlFrame::ReleaseAllKeys,
            });
        }
    }

    fn finish_sending_to_local(
        &mut self,
        now_ms: u64,
        warp_to: Option<(i32, i32)>,
        actions: &mut Vec<KvmAction>,
    ) {
        if let ControlState::Sending { target_host_id, .. } = self.state.clone() {
            self.release_sending_peer(&target_host_id, true, actions);
        }
        self.shake_detector.reset();
        self.local_return_edge = None;
        self.state = ControlState::Local;
        self.last_transition_ms = now_ms;
        actions.push(KvmAction::ExitRemoteSwallowing { warp_to });
    }

    fn release_received_inputs(&mut self, source_host_id: &str, actions: &mut Vec<KvmAction>) {
        if let Some(ctx) = self.peers.get_mut(source_host_id) {
            for ev in ctx.received_guard.release_all() {
                actions.push(KvmAction::InjectLocalInput(ev));
            }
        }
        actions.push(KvmAction::ResetLocalInjectorModifiers);
    }

    fn local_center_fallback(&self) -> Option<(i32, i32)> {
        self.host_primary_center(&self.local_host_id)
            .map(|(_, x, y)| (x, y))
    }

    /// Parks the inactive cursor when remote control leaves this host (e.g. crossing back down
    /// off Windows's bottom taskbar or macOS's Dock) at the far-right bezel midpoint so neither
    /// the Windows taskbar preview popups nor macOS Dock / Hot Corners are triggered.
    fn local_inactive_park_anchor(&self) -> Option<(i32, i32)> {
        self.graph
            .displays()
            .iter()
            .filter(|d| d.host_id == self.local_host_id)
            .max_by_key(|d| d.logical_rect.x + d.logical_rect.width as i32)
            .map(|d| {
                let max_x = d.logical_rect.x + d.logical_rect.width as i32 - 1;
                let mid_y = d.logical_rect.y + (d.logical_rect.height as i32) / 2;
                (max_x, mid_y)
            })
    }

    /// Parks the local cursor while swallowing:
    /// - On Windows, system cursors are already hidden via 1x1 transparent `SetSystemCursor`, so
    ///   parking at the primary display center gives maximum unclamped room in all 4 directions
    ///   for `WH_MOUSE_LL` relative delta computation.
    /// - On macOS, parks at the far-right bezel midpoint so the arrow sprite extends off-screen
    ///   even if macOS 26 / third-party mouse drivers un-hide it, while staying clear of Hot Corners.
    fn local_bezel_park_anchor(&self) -> Option<(i32, i32)> {
        if self.local_os == OsKind::Windows {
            return self.local_center_fallback();
        }
        self.local_inactive_park_anchor()
    }

    fn local_primary_id(&self) -> Option<String> {
        self.local_displays
            .iter()
            .find(|d| d.primary)
            .or_else(|| self.local_displays.first())
            .map(|d| d.display_id.clone())
            .or_else(|| {
                self.graph
                    .displays()
                    .iter()
                    .find(|d| d.host_id == self.local_host_id)
                    .map(|d| d.display_id.clone())
            })
    }

    fn host_primary_center(&self, host_id: &str) -> Option<(String, i32, i32)> {
        let primary_id = if host_id == self.local_host_id {
            self.local_displays
                .iter()
                .find(|d| d.primary)
                .map(|d| d.display_id.as_str())
        } else {
            self.peers
                .get(host_id)
                .and_then(|p| p.displays.iter().find(|d| d.primary))
                .map(|d| d.display_id.as_str())
        };
        primary_id
            .and_then(|pid| {
                self.graph
                    .displays()
                    .iter()
                    .find(|d| d.host_id == host_id && d.display_id == pid)
            })
            .or_else(|| self.graph.displays().iter().find(|d| d.host_id == host_id))
            .map(|d| {
                (
                    d.display_id.clone(),
                    d.logical_rect.x + (d.logical_rect.width as i32) / 2,
                    d.logical_rect.y + (d.logical_rect.height as i32) / 2,
                )
            })
    }
}

fn outward_delta(edge: Edge, dx: f32, dy: f32) -> f32 {
    match edge {
        Edge::Right => dx.max(0.0),
        Edge::Left => (-dx).max(0.0),
        Edge::Bottom => dy.max(0.0),
        Edge::Top => (-dy).max(0.0),
    }
}

fn inset_anchor_from_edge((px, py): (i32, i32), exit_edge: Edge, inset: i32) -> (i32, i32) {
    match exit_edge {
        Edge::Right => (px - inset, py),
        Edge::Left => (px + inset, py),
        Edge::Bottom => (px, py - inset),
        Edge::Top => (px, py + inset),
    }
}

#[cfg(test)]
mod tests {
    use rimless_proto::{KeyState, LogicalRect, PhysicalSizeMm};

    use super::*;

    fn make_display(id: &str, w: u32, h: u32, w_mm: f32, h_mm: f32) -> DisplayDescriptor {
        DisplayDescriptor {
            display_id: id.into(),
            name: id.into(),
            primary: true,
            logical_rect: LogicalRect {
                x: 0,
                y: 0,
                width: w,
                height: h,
            },
            dpi_scale: 2.0,
            physical_mm: PhysicalSizeMm {
                width_mm: w_mm,
                height_mm: h_mm,
            },
        }
    }

    fn make_engine(local: &str, remote: &str, side: Edge, dir: PeerDirection) -> KvmEngine {
        let local_d = vec![make_display("d1", 2000, 1000, 600.0, 300.0)];
        let remote_d = vec![make_display("d2", 2000, 1000, 600.0, 300.0)];
        let mut eng = KvmEngine::new_hub(
            local.into(),
            OsKind::MacOS,
            local_d,
            GestureMode::Shortcut,
            8.0,
            true,
            0.0,
            true,
            KeyRuleConfig::default(),
            ScrollProfile::default(),
            ScrollProfile::default(),
        );
        eng.add_peer(
            remote.into(),
            OsKind::MacOS,
            &remote_d,
            dir,
            side,
            SeamAlign::Center,
            &HashMap::new(),
        );
        eng
    }

    #[test]
    fn crossing_edge_enters_sending_and_leave_warps_back() {
        let mut eng = make_engine("mac-a", "mac-b", Edge::Right, PeerDirection::Bidirectional);

        let none = eng.on_local_captured(
            CapturedEvent {
                event: InputEvent::MouseMoveRel { dx: -2.0, dy: 0.0 },
                pointer_abs: Some((1999, 500)),
                capture_epoch: 0,
                modifier_mask: None,
            },
            500,
        );
        assert!(none.is_empty());

        let actions = eng.on_local_captured(
            CapturedEvent {
                event: InputEvent::MouseMoveRel { dx: 4.0, dy: 0.0 },
                pointer_abs: Some((1999, 500)),
                capture_epoch: 0,
                modifier_mask: None,
            },
            510,
        );
        assert!(eng.is_sending());
        let enter_epoch = actions
            .iter()
            .find_map(|a| match a {
                KvmAction::SendControl {
                    frame: ControlFrame::Enter { epoch, .. },
                    ..
                } => Some(*epoch),
                _ => None,
            })
            .expect("expected Enter frame");

        let _ = eng.on_local_captured(
            CapturedEvent {
                event: InputEvent::Key {
                    key: PhysicalKey::Code(KeyCode::ShiftLeft),
                    state: KeyState::Pressed,
                },
                pointer_abs: None,
                capture_epoch: 0,
                modifier_mask: None,
            },
            550,
        );

        let leave_actions = eng.on_remote_control(
            "mac-b",
            ControlFrame::Leave {
                epoch: enter_epoch,
                source_display_id: "d2".into(),
                edge: Edge::Left,
                offset_mm: 150.0,
            },
            700,
        );
        assert_eq!(*eng.state(), ControlState::Local);
        assert!(leave_actions.contains(&KvmAction::SendInput {
            target_host_id: "mac-b".into(),
            event: InputEvent::Key {
                key: PhysicalKey::Code(KeyCode::ShiftLeft),
                state: KeyState::Released,
            },
        }));
    }

    fn test_key(code: KeyCode, state: KeyState) -> CapturedEvent {
        CapturedEvent {
            event: InputEvent::Key {
                key: PhysicalKey::Code(code),
                state,
            },
            pointer_abs: None,
            capture_epoch: 0,
            modifier_mask: None,
        }
    }

    #[test]
    fn replacing_receiving_peer_releases_keys_and_buttons_once() {
        let mut eng = make_engine("a", "b", Edge::Right, PeerDirection::Bidirectional);
        eng.state = ControlState::Receiving {
            source_host_id: "b".into(),
            epoch: 1,
            local_display_id: "d1".into(),
        };
        let button = |state| InputEvent::MouseButton {
            button: rimless_proto::MouseButton::Left,
            state,
        };
        let guard = &mut eng.peers.get_mut("b").unwrap().received_guard;
        guard.observe(&test_key(KeyCode::ShiftLeft, KeyState::Pressed).event);
        guard.observe(&button(KeyState::Pressed));
        let actions = eng.remove_peer("b", 100);
        assert!(actions.contains(&KvmAction::InjectLocalInput(button(KeyState::Released))));
        assert!(actions.contains(&KvmAction::InjectLocalInput(
            test_key(KeyCode::ShiftLeft, KeyState::Released).event
        )));
        assert_eq!(eng.state(), &ControlState::Local);
        assert!(eng.remove_peer("b", 101).is_empty());
    }

    #[test]
    fn repeated_crossings_release_held_inputs_on_return_pause_and_crash() {
        let mut eng = make_engine("a", "b", Edge::Right, PeerDirection::Bidirectional);
        for round in 1..=100 {
            let now = round * 1000;
            let actions = eng.on_local_captured(
                CapturedEvent {
                    event: InputEvent::MouseMoveRel { dx: 4.0, dy: 0.0 },
                    pointer_abs: Some((1999, 500)),
                    capture_epoch: 0,
                    modifier_mask: None,
                },
                now,
            );
            assert!(eng.is_sending());
            let epoch = actions
                .iter()
                .find_map(|a| match a {
                    KvmAction::SendControl {
                        frame: ControlFrame::Enter { epoch, .. },
                        ..
                    } => Some(*epoch),
                    _ => None,
                })
                .unwrap();
            eng.on_local_captured(test_key(KeyCode::ShiftLeft, KeyState::Pressed), now + 1);
            let returned = match round % 3 {
                0 => eng.on_remote_control(
                    "b",
                    ControlFrame::Leave {
                        epoch,
                        source_display_id: "d2".into(),
                        edge: Edge::Left,
                        offset_mm: 150.0,
                    },
                    now + 300,
                ),
                1 => eng.on_emergency_or_disconnect(now + 300),
                _ => eng.set_paused(true, now + 300),
            };
            assert_eq!(*eng.state(), ControlState::Local);
            assert!(returned
                .iter()
                .any(|a| matches!(a, KvmAction::ExitRemoteSwallowing { .. })));
            assert!(returned.contains(&KvmAction::SendInput {
                target_host_id: "b".into(),
                event: test_key(KeyCode::ShiftLeft, KeyState::Released).event,
            }));
            eng.on_local_captured(test_key(KeyCode::ShiftLeft, KeyState::Released), now + 301);
            eng.set_paused(false, now + 302);
        }
    }

    #[test]
    fn pause_shortcut_ignores_repeat_and_rejects_remote_control() {
        let mut eng = make_engine("a", "b", Edge::Right, PeerDirection::Bidirectional);
        let enter = || ControlFrame::Enter {
            epoch: 1,
            target_display_id: "d1".into(),
            x: 50,
            y: 100,
        };
        eng.on_remote_control("b", enter(), 500);
        assert_eq!(eng.state_label(), "receiving");
        let button = |state| InputEvent::MouseButton {
            button: rimless_proto::MouseButton::Left,
            state,
        };
        eng.on_remote_input("b", button(KeyState::Pressed));
        eng.on_remote_input("b", test_key(KeyCode::ShiftLeft, KeyState::Pressed).event);
        eng.on_local_captured(test_key(KeyCode::ControlLeft, KeyState::Pressed), 600);
        eng.on_local_captured(test_key(KeyCode::AltLeft, KeyState::Pressed), 610);
        let actions = eng.on_local_captured(test_key(KeyCode::KeyP, KeyState::Pressed), 620);
        assert!(actions.contains(&KvmAction::InjectLocalInput(button(KeyState::Released))));
        assert!(actions.contains(&KvmAction::InjectLocalInput(
            test_key(KeyCode::ShiftLeft, KeyState::Released).event
        )));
        assert!(actions.contains(&KvmAction::ResetLocalInjectorModifiers));
        eng.on_local_captured(test_key(KeyCode::KeyP, KeyState::Pressed), 630);
        assert!(eng.paused());
        assert!(eng
            .on_remote_control("b", enter(), 640)
            .iter()
            .any(|a| matches!(
                a,
                KvmAction::SendControl {
                    frame: ControlFrame::Leave { .. },
                    ..
                }
            )));
        assert_eq!(*eng.state(), ControlState::Local);
        eng.on_local_captured(test_key(KeyCode::KeyP, KeyState::Released), 650);
        eng.on_local_captured(test_key(KeyCode::KeyP, KeyState::Pressed), 660);
        assert!(!eng.paused());
    }

    #[test]
    fn simultaneous_bidirectional_crossing_breaks_tie_deterministically() {
        let mut mac_a = make_engine("mac-a", "mac-b", Edge::Right, PeerDirection::Bidirectional);
        let mut mac_b = make_engine("mac-b", "mac-a", Edge::Left, PeerDirection::Bidirectional);

        let a_enter = mac_a
            .on_local_captured(
                CapturedEvent {
                    event: InputEvent::MouseMoveRel { dx: 5.0, dy: 0.0 },
                    pointer_abs: Some((1999, 500)),
                    capture_epoch: 0,
                    modifier_mask: None,
                },
                500,
            )
            .into_iter()
            .find_map(|a| match a {
                KvmAction::SendControl { frame, .. } => Some(frame),
                _ => None,
            })
            .unwrap();
        let b_enter = mac_b
            .on_local_captured(
                CapturedEvent {
                    event: InputEvent::MouseMoveRel { dx: -5.0, dy: 0.0 },
                    pointer_abs: Some((0, 500)),
                    capture_epoch: 0,
                    modifier_mask: None,
                },
                500,
            )
            .into_iter()
            .find_map(|a| match a {
                KvmAction::SendControl { frame, .. } => Some(frame),
                _ => None,
            })
            .unwrap();

        let _ = mac_a.on_remote_control("mac-b", b_enter, 510);
        let _ = mac_b.on_remote_control("mac-a", a_enter, 510);

        assert!(matches!(mac_a.state(), ControlState::Receiving { .. }));
        assert!(mac_b.is_sending());
    }

    #[test]
    fn three_host_mesh_supports_seamless_a_to_b_to_c_handoff_and_hotkey_cycling() {
        // Desk: [Mac A (0..600)] [Mac B (600..1200)] [Win C (1200..1800)]
        let d_a = vec![make_display("da", 2000, 1000, 600.0, 300.0)];
        let d_b = vec![make_display("db", 2000, 1000, 600.0, 300.0)];
        let d_c = vec![make_display("dc", 2000, 1000, 600.0, 300.0)];

        let mut mac_a = KvmEngine::new_hub(
            "mac-a".into(),
            OsKind::MacOS,
            d_a.clone(),
            GestureMode::Shortcut,
            8.0,
            true,
            0.0,
            true,
            KeyRuleConfig::default(),
            ScrollProfile::default(),
            ScrollProfile::default(),
        );
        mac_a.add_peer(
            "mac-b".into(),
            OsKind::MacOS,
            &d_b,
            PeerDirection::Bidirectional,
            Edge::Right,
            SeamAlign::Center,
            &HashMap::new(),
        );
        let mut c_override = HashMap::new();
        c_override.insert(
            ("win-c".into(), "dc".into()),
            CanvasPointMm { x: 1200.0, y: 0.0 },
        );
        mac_a.add_peer(
            "win-c".into(),
            OsKind::Windows,
            &d_c,
            PeerDirection::Bidirectional,
            Edge::Right,
            SeamAlign::Center,
            &c_override,
        );

        let mut mac_b = KvmEngine::new_hub(
            "mac-b".into(),
            OsKind::MacOS,
            d_b.clone(),
            GestureMode::Shortcut,
            8.0,
            true,
            0.0,
            true,
            KeyRuleConfig::default(),
            ScrollProfile::default(),
            ScrollProfile::default(),
        );
        mac_b.add_peer(
            "mac-a".into(),
            OsKind::MacOS,
            &d_a,
            PeerDirection::Bidirectional,
            Edge::Left,
            SeamAlign::Center,
            &HashMap::new(),
        );
        mac_b.add_peer(
            "win-c".into(),
            OsKind::Windows,
            &d_c,
            PeerDirection::Bidirectional,
            Edge::Right,
            SeamAlign::Center,
            &HashMap::new(),
        );

        // 1. Mac A crosses right -> Mac B
        let a_to_b = mac_a
            .on_local_captured(
                CapturedEvent {
                    event: InputEvent::MouseMoveRel { dx: 10.0, dy: 0.0 },
                    pointer_abs: Some((1999, 500)),
                    capture_epoch: 0,
                    modifier_mask: None,
                },
                500,
            )
            .into_iter()
            .find_map(|a| match a {
                KvmAction::SendControl { frame, .. } => Some(frame),
                _ => None,
            })
            .unwrap();
        assert_eq!(mac_a.active_target_host_id(), Some("mac-b"));

        let _ = mac_b.on_remote_control("mac-a", a_to_b, 510);

        // 2. While Mac B is Receiving from Mac A, cursor reaches Mac B's right edge -> Handoff to Win C!
        let handoff = mac_b
            .check_receiving_return_edge(10.0, 0.0, (1999, 500), 900)
            .into_iter()
            .find_map(|a| match a {
                KvmAction::SendControl {
                    target_host_id,
                    frame,
                } if target_host_id == "mac-a" => Some(frame),
                _ => None,
            })
            .expect("expected Handoff frame back to mac-a");
        assert!(matches!(
            handoff,
            ControlFrame::Handoff {
                ref target_host_id,
                ..
            } if target_host_id == "win-c"
        ));

        // 3. Mac A receives Handoff -> seamlessly switches Sending directly to Win C!
        let switched = mac_a.on_remote_control("mac-b", handoff, 910);
        assert_eq!(mac_a.active_target_host_id(), Some("win-c"));
        assert!(switched.iter().any(|a| matches!(
            a,
            KvmAction::SendControl {
                target_host_id,
                frame: ControlFrame::Enter { .. }
            } if target_host_id == "win-c"
        )));

        // 4. Instant switch cycles from last peer ("win-c") back to Local, then Mac B, then Win C!
        let _ = mac_a.trigger_instant_switch(None, None, 1200);
        assert_eq!(*mac_a.state(), ControlState::Local);
        let _ = mac_a.trigger_instant_switch(None, None, 1500);
        assert_eq!(mac_a.active_target_host_id(), Some("mac-b"));
        let _ = mac_a.trigger_instant_switch(None, None, 1800);
        assert_eq!(mac_a.active_target_host_id(), Some("win-c"));
    }

    #[test]
    fn edge_push_survives_tangential_jitter_and_unclamped_windows_overshoot() {
        let win_d = vec![make_display("win-1", 3840, 2160, 597.0, 336.0)];
        let mac_d = vec![make_display("mac-1", 1728, 1117, 344.2, 222.5)];
        let mut win = KvmEngine::new_hub(
            "win".into(),
            OsKind::Windows,
            win_d,
            GestureMode::Off,
            8.0,
            true,
            6.0,
            true,
            KeyRuleConfig::default(),
            ScrollProfile::default(),
            ScrollProfile::default(),
        );
        win.add_peer(
            "mac".into(),
            OsKind::MacOS,
            &mac_d,
            PeerDirection::Bidirectional,
            Edge::Bottom,
            SeamAlign::Center,
            &HashMap::new(),
        );

        // Push 1: unclamped bottom overshoot `y = 2163`, `dy = 4.0` (< 6px threshold).
        let _ = win.on_local_captured(
            CapturedEvent {
                event: InputEvent::MouseMoveRel { dx: 0.0, dy: 4.0 },
                pointer_abs: Some((1920, 2163)),
                capture_epoch: 0,
                modifier_mask: None,
            },
            500,
        );
        assert!(!win.is_sending());

        // Tangential micro-jitter along the seam (`dx = 1.0, dy = 0.0`) must NOT reset accum.
        let _ = win.on_local_captured(
            CapturedEvent {
                event: InputEvent::MouseMoveRel { dx: 1.0, dy: 0.0 },
                pointer_abs: Some((1921, 2159)),
                capture_epoch: 0,
                modifier_mask: None,
            },
            505,
        );
        assert!(!win.is_sending());

        // Push 2: another `dy = 3.0` (`4 + 3 = 7 >= 6`) crosses into Mac!
        let _ = win.on_local_captured(
            CapturedEvent {
                event: InputEvent::MouseMoveRel { dx: 0.0, dy: 3.0 },
                pointer_abs: Some((1921, 2162)),
                capture_epoch: 0,
                modifier_mask: None,
            },
            510,
        );
        assert!(win.is_sending());
        assert_eq!(win.active_target_host_id(), Some("mac"));
    }

    #[test]
    fn receiving_return_edge_honors_edge_push_threshold() {
        let win_d = vec![make_display("win-1", 3840, 2160, 597.0, 336.0)];
        let mac_d = vec![make_display("mac-1", 1728, 1117, 344.2, 222.5)];
        let mut win = KvmEngine::new_hub(
            "win".into(),
            OsKind::Windows,
            win_d,
            GestureMode::Off,
            8.0,
            true,
            6.0,
            true,
            KeyRuleConfig::default(),
            ScrollProfile::default(),
            ScrollProfile::default(),
        );
        win.add_peer(
            "mac".into(),
            OsKind::MacOS,
            &mac_d,
            PeerDirection::Bidirectional,
            Edge::Bottom,
            SeamAlign::Center,
            &HashMap::new(),
        );
        let _ = win.on_remote_control(
            "mac",
            ControlFrame::Enter {
                epoch: 1,
                target_display_id: "win-1".into(),
                x: 1920,
                y: 2152,
            },
            100,
        );
        // After cooldown, a light 2px downward brush on the taskbar must NOT eject back to Mac.
        let light = win.check_receiving_return_edge(0.0, 2.0, (1920, 2159), 500);
        assert!(light.is_empty());
        assert!(matches!(win.state(), ControlState::Receiving { .. }));

        // Deliberate extra 5px push (total 7px >= 6px) cleanly returns to Mac via Leave.
        let leave = win.check_receiving_return_edge(0.0, 5.0, (1920, 2159), 520);
        assert!(leave.iter().any(|a| matches!(
            a,
            KvmAction::SendControl {
                target_host_id,
                frame: ControlFrame::Leave { edge: Edge::Bottom, .. }
            } if target_host_id == "mac"
        )));
        assert_eq!(*win.state(), ControlState::Local);
    }

    #[test]
    fn game_mode_blocks_edge_crossing_while_fullscreen_but_allows_hotkey_switch() {
        let mut eng = make_engine("mac-a", "mac-b", Edge::Right, PeerDirection::Bidirectional);
        eng.set_prevent_fullscreen_crossing(true);
        eng.set_fullscreen_active(true);

        // Automatic edge crossing is suppressed while a fullscreen game/app is active.
        let blocked = eng.on_local_captured(
            CapturedEvent {
                event: InputEvent::MouseMoveRel { dx: 10.0, dy: 0.0 },
                pointer_abs: Some((1999, 500)),
                capture_epoch: 0,
                modifier_mask: None,
            },
            500,
        );
        assert!(blocked.is_empty());
        assert!(!eng.is_sending());

        // Manual Ctrl+Option+Tab instant switch still works during fullscreen.
        let switched = eng.trigger_instant_switch(Some((1000, 500)), None, 520);
        assert!(!switched.is_empty());
        assert_eq!(eng.active_target_host_id(), Some("mac-b"));

        // Returning to local and leaving fullscreen re-enables normal edge crossing.
        let _ = eng.trigger_instant_switch(None, Some("mac-a"), 900);
        assert!(!eng.is_sending());
        eng.set_fullscreen_active(false);
        let allowed = eng.on_local_captured(
            CapturedEvent {
                event: InputEvent::MouseMoveRel { dx: 10.0, dy: 0.0 },
                pointer_abs: Some((1999, 500)),
                capture_epoch: 0,
                modifier_mask: None,
            },
            1300,
        );
        assert!(!allowed.is_empty());
        assert!(eng.is_sending());
    }

    #[test]
    fn topology_sync_preserves_exact_relative_millimeter_layout_across_peers() {
        let mac_d = vec![make_display("mac-1", 1728, 1117, 344.0, 222.0)];
        let win_d = vec![make_display("win-1", 3840, 2160, 600.0, 340.0)];

        let mut mac = KvmEngine::new_hub(
            "mac".into(),
            OsKind::MacOS,
            mac_d.clone(),
            GestureMode::Off,
            8.0,
            true,
            0.0,
            true,
            KeyRuleConfig::default(),
            ScrollProfile::default(),
            ScrollProfile::default(),
        );
        mac.add_peer(
            "win".into(),
            OsKind::Windows,
            &win_d,
            PeerDirection::Bidirectional,
            Edge::Right,
            SeamAlign::Center,
            &HashMap::new(),
        );

        let mut win = KvmEngine::new_hub(
            "win".into(),
            OsKind::Windows,
            win_d.clone(),
            GestureMode::Off,
            8.0,
            true,
            0.0,
            true,
            KeyRuleConfig::default(),
            ScrollProfile::default(),
            ScrollProfile::default(),
        );
        win.add_peer(
            "mac".into(),
            OsKind::MacOS,
            &mac_d,
            PeerDirection::Bidirectional,
            Edge::Left,
            SeamAlign::Center,
            &HashMap::new(),
        );

        // User drags Windows monitor directly ABOVE Mac on Mac's UI canvas:
        // Mac is at (0, 0) [344x222]; place Win at (-128, -340) [600x340] so Win bottom y=0 touches Mac top y=0.
        assert!(mac.update_display_origin(
            "win",
            "win-1",
            CanvasPointMm {
                x: -128.0,
                y: -340.0
            }
        ));
        let exported = mac.exported_display_origins();
        let applied = win.apply_synced_topology(&exported);
        assert_eq!(applied.len(), 2);

        // On Windows, Win primary stays anchored at (0, 0) and Mac moves to (+128, +340) (directly BELOW Win)!
        let win_node = win
            .graph()
            .displays()
            .iter()
            .find(|d| d.host_id == "win")
            .unwrap();
        let mac_node = win
            .graph()
            .displays()
            .iter()
            .find(|d| d.host_id == "mac")
            .unwrap();
        assert!((win_node.canvas_origin_mm.x - 0.0).abs() < 0.01);
        assert!((win_node.canvas_origin_mm.y - 0.0).abs() < 0.01);
        assert!((mac_node.canvas_origin_mm.x - 128.0).abs() < 0.01);
        assert!((mac_node.canvas_origin_mm.y - 340.0).abs() < 0.01);

        // Crossing Windows bottom edge now lands on Mac!
        let cross = win.on_local_captured(
            CapturedEvent {
                event: InputEvent::MouseMoveRel { dx: 0.0, dy: 5.0 },
                pointer_abs: Some((1920, 2159)),
                capture_epoch: 0,
                modifier_mask: None,
            },
            500,
        );
        assert!(!cross.is_empty());
        assert_eq!(win.active_target_host_id(), Some("mac"));

        // Reset layout restores default side-snapped positions.
        win.reset_layout();
        let mac_reset = win
            .graph()
            .displays()
            .iter()
            .find(|d| d.host_id == "mac")
            .unwrap();
        assert!((mac_reset.canvas_origin_mm.x + 344.0).abs() < 0.5);
    }

    #[test]
    fn custom_hotkeys_trigger_switch_and_cursor_lock_and_replace_defaults() {
        let mut engine = KvmEngine::new_hub(
            "mac".into(),
            OsKind::MacOS,
            vec![make_display("m0", 1728, 1117, 344.0, 222.0)],
            GestureMode::Off,
            0.0,
            false,
            0.0,
            false,
            KeyRuleConfig::default(),
            ScrollProfile::default(),
            ScrollProfile::default(),
        );
        engine.add_peer(
            "win".into(),
            OsKind::Windows,
            &[make_display("w0", 3840, 2160, 698.0, 392.0)],
            PeerDirection::Bidirectional,
            Edge::Top,
            SeamAlign::Center,
            &HashMap::new(),
        );

        engine.set_hotkeys(HotkeysConfig {
            pause: HotkeyBinding::default_pause(),
            switch_host: HotkeyBinding {
                ctrl: false,
                alt: true,
                shift: true,
                super_key: false,
                key: KeyCode::KeyS,
            },
            cursor_lock: HotkeyBinding {
                ctrl: false,
                alt: false,
                shift: false,
                super_key: false,
                key: KeyCode::ScrollLock,
            },
            ..HotkeysConfig::default()
        });

        let key_ev = |code: KeyCode, pressed: bool| CapturedEvent {
            event: InputEvent::Key {
                key: PhysicalKey::Code(code),
                state: if pressed {
                    rimless_proto::KeyState::Pressed
                } else {
                    rimless_proto::KeyState::Released
                },
            },
            pointer_abs: Some((500, 500)),
            capture_epoch: 0,
            modifier_mask: None,
        };

        // Old default Ctrl+Alt+Tab should NOT switch anymore
        engine.on_local_captured(key_ev(KeyCode::ControlLeft, true), 100);
        engine.on_local_captured(key_ev(KeyCode::AltLeft, true), 110);
        engine.on_local_captured(key_ev(KeyCode::Tab, true), 120);
        assert_eq!(engine.state_label(), "local");
        engine.on_local_captured(key_ev(KeyCode::Tab, false), 130);
        engine.on_local_captured(key_ev(KeyCode::ControlLeft, false), 140);

        // Custom Alt+Shift+S switches to "win"
        engine.on_local_captured(key_ev(KeyCode::ShiftLeft, true), 150);
        engine.on_local_captured(key_ev(KeyCode::KeyS, true), 160);
        assert_eq!(engine.state_label(), "sending");
        assert_eq!(engine.active_target_host_id(), Some("win"));
        engine.on_local_captured(key_ev(KeyCode::KeyS, false), 170);
        engine.on_local_captured(key_ev(KeyCode::ShiftLeft, false), 180);
        engine.on_local_captured(key_ev(KeyCode::AltLeft, false), 190);

        // Custom single-key ScrollLock toggles cursor lock
        assert!(!engine.cursor_locked());
        engine.on_local_captured(key_ev(KeyCode::ScrollLock, true), 200);
        assert!(engine.cursor_locked());
    }

    #[test]
    fn grab_context_hotkey_emits_pull_once_and_ignores_key_repeat() {
        let mut engine = KvmEngine::new_hub(
            "mac".into(),
            OsKind::MacOS,
            vec![make_display("m0", 1728, 1117, 344.0, 222.0)],
            GestureMode::Off,
            0.0,
            false,
            0.0,
            true,
            KeyRuleConfig::default(),
            ScrollProfile::default(),
            ScrollProfile::default(),
        );
        let key_ev = |code: KeyCode, pressed: bool| CapturedEvent {
            event: InputEvent::Key {
                key: PhysicalKey::Code(code),
                state: if pressed {
                    rimless_proto::KeyState::Pressed
                } else {
                    rimless_proto::KeyState::Released
                },
            },
            pointer_abs: Some((500, 500)),
            capture_epoch: 0,
            modifier_mask: None,
        };

        // Default Ctrl+Alt+G emits PullRemoteContext once on press, ignores key repeat, and resets on release.
        engine.on_local_captured(key_ev(KeyCode::ControlLeft, true), 100);
        engine.on_local_captured(key_ev(KeyCode::AltLeft, true), 110);
        let first = engine.on_local_captured(key_ev(KeyCode::KeyG, true), 120);
        assert_eq!(first, vec![KvmAction::PullRemoteContext]);
        let repeat = engine.on_local_captured(key_ev(KeyCode::KeyG, true), 150);
        assert!(repeat.is_empty());
        let release = engine.on_local_captured(key_ev(KeyCode::KeyG, false), 180);
        assert!(release.is_empty());
        // Pressing again after release triggers again.
        let second = engine.on_local_captured(key_ev(KeyCode::KeyG, true), 200);
        assert_eq!(second, vec![KvmAction::PullRemoteContext]);
        engine.on_local_captured(key_ev(KeyCode::KeyG, false), 220);

        // Paused engine suppresses grab_context hotkey.
        engine.set_paused(true, 230);
        let paused_hit = engine.on_local_captured(key_ev(KeyCode::KeyG, true), 240);
        assert!(paused_hit.is_empty());
    }

    #[test]
    fn display_hotplug_updates_crossing_boundaries_and_auto_resnaps_stale_overrides() {
        let mut engine = KvmEngine::new_hub(
            "mac".into(),
            OsKind::MacOS,
            vec![make_display("m0", 1728, 1117, 344.0, 222.0)],
            GestureMode::Off,
            0.0,
            false,
            0.0,
            true,
            KeyRuleConfig::default(),
            ScrollProfile::default(),
            ScrollProfile::default(),
        );
        // Initially PC has a 698x392mm 4K display above Mac with persisted override y = -392.0
        let mut stale_ov = HashMap::new();
        stale_ov.insert(
            ("win".into(), "w0".into()),
            CanvasPointMm {
                x: -177.0,
                y: -392.0,
            },
        );
        engine.add_peer(
            "win".into(),
            OsKind::Windows,
            &[make_display("w0", 3840, 2160, 698.0, 392.0)],
            PeerDirection::Bidirectional,
            Edge::Top,
            SeamAlign::Center,
            &stale_ov,
        );

        // Hot-plug / resolution change: PC switches to a 2560x1440 (527x296mm) monitor + second 1920x1080 display!
        // With stale y = -392.0, bottom edge would be -96mm (detached!). Auto-resnap MUST keep crossing alive!
        let mut second = make_display("w1", 1920, 1080, 476.0, 268.0);
        second.primary = false;
        second.logical_rect.x = 2560;
        engine.update_peer_displays(
            "win",
            vec![make_display("w0", 2560, 1440, 527.0, 296.0), second],
            &stale_ov,
        );

        assert_eq!(engine.graph().displays().len(), 3);
        let w0 = engine
            .graph()
            .displays()
            .iter()
            .find(|d| d.display_id == "w0")
            .unwrap();
        assert!(
            (w0.canvas_origin_mm.y + 296.0).abs() < 0.5,
            "expected auto-resnap to y=-296mm, got {}",
            w0.canvas_origin_mm.y
        );

        // Crossing Mac top edge must now land inside the new 2560x1440 bounds (y <= 1439)!
        let actions = engine.on_local_captured(
            CapturedEvent {
                event: InputEvent::MouseMoveRel { dx: 0.0, dy: -4.0 },
                pointer_abs: Some((864, 0)),
                capture_epoch: 0,
                modifier_mask: None,
            },
            500,
        );
        let enter_to = actions.iter().find_map(|a| match a {
            KvmAction::EnterRemoteSwallowing { to, .. } => Some(*to),
            _ => None,
        });
        let (rx, ry) = enter_to.expect("expected crossing after display hot-plug");
        assert!(
            (0..2560).contains(&rx) && (1425..1440).contains(&ry),
            "entry ({rx},{ry}) outside updated 2560x1440 bottom edge!"
        );
    }

    #[test]
    fn add_peer_auto_resnaps_when_persisted_override_is_detached_by_monitor_swap() {
        // Real-world monitor swap between sessions: PC previously used a 698x392mm TV and saved
        // Mac at y=392mm, then restarted on a 597x336mm 27" 4K monitor. `add_peer` must detect the
        // 56mm gap and auto-resnap Mac flush to y=336mm so bottom-edge crossing works immediately.
        let mut engine = KvmEngine::new_hub(
            "win".into(),
            OsKind::Windows,
            vec![make_display("w0", 3840, 2160, 597.0, 336.0)],
            GestureMode::Off,
            0.0,
            false,
            0.0,
            true,
            KeyRuleConfig::default(),
            ScrollProfile::default(),
            ScrollProfile::default(),
        );
        let mut stale_tv_ov = HashMap::new();
        stale_tv_ov.insert(
            ("mac".into(), "m0".into()),
            CanvasPointMm {
                x: 176.88,
                y: 392.0,
            },
        );
        engine.add_peer(
            "mac".into(),
            OsKind::MacOS,
            &[make_display("m0", 1728, 1117, 344.2, 222.5)],
            PeerDirection::Bidirectional,
            Edge::Bottom,
            SeamAlign::Center,
            &stale_tv_ov,
        );

        let mac_node = engine
            .graph()
            .displays()
            .iter()
            .find(|d| d.host_id == "mac")
            .unwrap();
        assert!(
            (mac_node.canvas_origin_mm.y - 336.0).abs() < 0.5,
            "expected auto-resnap to y=336mm, got {}",
            mac_node.canvas_origin_mm.y
        );
        let actions = engine.on_local_captured(
            CapturedEvent {
                event: InputEvent::MouseMoveRel { dx: 0.0, dy: 7.0 },
                pointer_abs: Some((1920, 2165)),
                capture_epoch: 0,
                modifier_mask: None,
            },
            500,
        );
        assert_eq!(engine.active_target_host_id(), Some("mac"));
        assert!(!actions.is_empty());
    }

    #[test]
    fn receiving_leave_parks_windows_cursor_off_bottom_taskbar() {
        let mut engine = KvmEngine::new_hub(
            "win".into(),
            OsKind::Windows,
            vec![make_display("w0", 3840, 2160, 597.0, 336.0)],
            GestureMode::Off,
            0.0,
            false,
            0.0,
            true,
            KeyRuleConfig::default(),
            ScrollProfile::default(),
            ScrollProfile::default(),
        );
        engine.add_peer(
            "mac".into(),
            OsKind::MacOS,
            &[make_display("m0", 1728, 1117, 344.2, 222.5)],
            PeerDirection::Bidirectional,
            Edge::Bottom,
            SeamAlign::Center,
            &HashMap::new(),
        );
        let _ = engine.on_remote_control(
            "mac",
            ControlFrame::Enter {
                epoch: 1,
                target_display_id: "w0".into(),
                x: 1920,
                y: 2150,
            },
            100,
        );
        let actions = engine.check_receiving_return_edge(0.0, 12.0, (1920, 2159), 500);
        let park_at = actions.iter().find_map(|a| match a {
            KvmAction::HideInactiveCursor { park_at } => *park_at,
            _ => None,
        });
        assert_eq!(
            park_at,
            Some((3839, 1080)),
            "Windows inactive cursor must park at right bezel midpoint (off bottom taskbar), got {park_at:?}"
        );
    }

    #[test]
    fn sending_from_windows_parks_cursor_off_bottom_taskbar() {
        let mut engine = KvmEngine::new_hub(
            "win".into(),
            OsKind::Windows,
            vec![make_display("w0", 3840, 2160, 597.0, 336.0)],
            GestureMode::Off,
            0.0,
            false,
            0.0,
            true,
            KeyRuleConfig::default(),
            ScrollProfile::default(),
            ScrollProfile::default(),
        );
        engine.add_peer(
            "mac".into(),
            OsKind::MacOS,
            &[make_display("m0", 1728, 1117, 344.2, 222.5)],
            PeerDirection::Bidirectional,
            Edge::Bottom,
            SeamAlign::Center,
            &HashMap::new(),
        );
        let actions = engine.on_local_captured(
            CapturedEvent {
                event: InputEvent::MouseMoveRel { dx: 0.0, dy: 7.0 },
                pointer_abs: Some((1920, 2159)),
                capture_epoch: 0,
                modifier_mask: None,
            },
            500,
        );
        let anchor = actions.iter().find_map(|a| match a {
            KvmAction::EnterRemoteSwallowing { anchor, .. } => Some(*anchor),
            _ => None,
        });
        assert_eq!(
            anchor,
            Some((1920, 1080)),
            "Windows sending cursor must park at primary display center (off bottom taskbar), got {anchor:?}"
        );
        let epoch = actions.iter().find_map(|a| match a {
            KvmAction::SendControl {
                frame: ControlFrame::Enter { epoch, .. },
                ..
            } => Some(*epoch),
            _ => None,
        });
        let returned = engine.on_remote_control(
            "mac",
            ControlFrame::Leave {
                epoch: epoch.expect("enter epoch"),
                source_display_id: "m0".into(),
                edge: Edge::Top,
                offset_mm: 172.1,
            },
            800,
        );
        let warp_to = returned.iter().find_map(|a| match a {
            KvmAction::ExitRemoteSwallowing { warp_to } => *warp_to,
            _ => None,
        });
        let (rx, ry) = warp_to.expect("Windows return must warp off the parked center");
        assert!(
            ry > 2000,
            "Windows return must land on the bottom seam, not the parked center, got ({rx},{ry})"
        );
        assert_ne!(
            (rx, ry),
            (1920, 1080),
            "Windows return must not reuse the hidden center park position"
        );
    }

    #[test]
    fn crossing_gate_expires_and_never_combines_edges() {
        let mut gate = CrossingGate::Idle;
        assert!(!gate.allows(Edge::Left, 0, 7.0, 10.0));
        assert!(!gate.allows(Edge::Right, 1, 7.0, 10.0));
        assert!(!gate.allows(Edge::Right, 402, 7.0, 10.0));
        assert!(gate.allows(Edge::Right, 802, 3.0, 10.0));
        assert!(gate.allows(Edge::Left, 900, 1.0, 0.0));
    }

    #[test]
    fn fast_mixed_dpi_crossings_return_across_all_four_seams() {
        let mut win = make_display("pc-panel", 3840, 2160, 597.0, 336.0);
        win.dpi_scale = 1.5;
        let mac = make_display("mac-panel", 1728, 1117, 344.0, 222.0);
        for (edge, pos, delta, entry, reverse) in [
            (
                Edge::Left,
                (0, 1080),
                (-125.0, 0.0),
                (1719, 558),
                (1727, 558),
            ),
            (Edge::Right, (3839, 1080), (125.0, 0.0), (8, 558), (0, 558)),
            (
                Edge::Top,
                (1920, 0),
                (0.0, -125.0),
                (864, 1108),
                (864, 1116),
            ),
            (Edge::Bottom, (1920, 2159), (0.0, 125.0), (864, 8), (864, 0)),
        ] {
            let mut a = KvmEngine::new_hub(
                "pc".into(),
                OsKind::Windows,
                vec![win.clone()],
                GestureMode::Off,
                8.0,
                false,
                6.0,
                true,
                KeyRuleConfig::default(),
                ScrollProfile::default(),
                ScrollProfile::default(),
            );
            let mut b = KvmEngine::new_hub(
                "mac".into(),
                OsKind::MacOS,
                vec![mac.clone()],
                GestureMode::Off,
                8.0,
                false,
                6.0,
                true,
                KeyRuleConfig::default(),
                ScrollProfile::default(),
                ScrollProfile::default(),
            );
            a.add_peer(
                "mac".into(),
                OsKind::MacOS,
                std::slice::from_ref(&mac),
                PeerDirection::Bidirectional,
                edge,
                SeamAlign::Center,
                &HashMap::new(),
            );
            b.add_peer(
                "pc".into(),
                OsKind::Windows,
                std::slice::from_ref(&win),
                PeerDirection::Bidirectional,
                edge.opposite(),
                SeamAlign::Center,
                &HashMap::new(),
            );

            for round in 1..=125 {
                let t = round * 500;
                let outgoing = a.on_local_captured(
                    CapturedEvent {
                        event: InputEvent::MouseMoveRel {
                            dx: delta.0,
                            dy: delta.1,
                        },
                        pointer_abs: Some(pos),
                        capture_epoch: 0,
                        modifier_mask: None,
                    },
                    t,
                );
                let enter = outgoing
                    .into_iter()
                    .find_map(|action| match action {
                        KvmAction::SendControl {
                            frame: f @ ControlFrame::Enter { .. },
                            ..
                        } => Some(f),
                        _ => None,
                    })
                    .expect("pointer crossed the shared edge");
                let arriving = b.on_remote_control("pc", enter, t + 1);
                assert!(arriving.iter().any(|action| matches!(action,
                    KvmAction::WarpLocalCursor(x,y) if (*x-entry.0).abs()<=1 && (*y-entry.1).abs()<=1
                )), "incorrect entry on {edge:?}: {arriving:?}");
                assert!(b
                    .check_receiving_return_edge(-delta.0 / 100.0, -delta.1 / 100.0, reverse, t + 2)
                    .is_empty());
                let returning = b.check_receiving_return_edge(-delta.0, -delta.1, reverse, t + 12);
                let leave = returning
                    .into_iter()
                    .find_map(|action| match action {
                        KvmAction::SendControl {
                            frame: f @ ControlFrame::Leave { .. },
                            ..
                        } => Some(f),
                        _ => None,
                    })
                    .expect("immediate reversal");
                a.on_remote_control("mac", leave, t + 13);
                assert_eq!(*a.state(), ControlState::Local);
                assert_eq!(*b.state(), ControlState::Local);
            }
        }
    }

    #[test]
    fn immediate_reversal_across_entry_seam_is_allowed_while_forward_speed_is_unthrottled() {
        let mac_displays = vec![make_display("cg-1", 1728, 1117, 344.2, 222.5)];
        let win_displays = vec![make_display("win-1", 3840, 2160, 597.0, 336.0)];
        let mut engine = KvmEngine::new_hub(
            "mac".into(),
            OsKind::MacOS,
            mac_displays,
            GestureMode::Off,
            8.0,
            false,
            10.0,
            true,
            KeyRuleConfig::default(),
            ScrollProfile::default(),
            ScrollProfile::default(),
        );
        engine.add_peer(
            "win".into(),
            OsKind::Windows,
            &win_displays,
            PeerDirection::Bidirectional,
            Edge::Top,
            SeamAlign::Center,
            &HashMap::new(),
        );

        // Windows crosses downward into Mac's top edge at (864, 8).
        let enter_actions = engine.on_remote_control(
            "win",
            ControlFrame::Enter {
                epoch: 1,
                target_display_id: "cg-1".into(),
                x: 864,
                y: 8,
            },
            1_000,
        );
        assert!(enter_actions.contains(&KvmAction::WarpLocalCursor(864, 8)));

        // Forward motion immediately after entry must NOT be artificially slowed down.
        let forward_actions =
            engine.on_remote_input("win", InputEvent::MouseMoveRel { dx: 0.0, dy: 42.0 });
        assert_eq!(
            forward_actions,
            vec![KvmAction::InjectLocalInput(InputEvent::MouseMoveRel {
                dx: 0.0,
                dy: 42.0,
            })]
        );

        // Small micro-jitter back toward the top seam (< edge_push_px) within 250ms must NOT bounce.
        let jitter = engine.check_receiving_return_edge(0.0, -4.0, (864, 0), 1_050);
        assert!(jitter.is_empty());

        // Deliberate reversal pushing >= edge_push_px back across the entry seam within 250ms
        // returns control immediately instead of trapping the cursor for 250ms.
        let reverse = engine.check_receiving_return_edge(0.0, -7.0, (864, 0), 1_070);
        assert!(reverse.iter().any(|a| matches!(
            a,
            KvmAction::SendControl {
                target_host_id,
                frame: ControlFrame::Leave { edge: Edge::Top, .. }
            } if target_host_id == "win"
        )));
    }

    #[test]
    fn peer_direction_hot_update_revokes_active_sending_and_blocks_crossing() {
        let mut eng = make_engine("mac-a", "mac-b", Edge::Right, PeerDirection::Bidirectional);
        let sw = eng.trigger_instant_switch(Some((500, 500)), Some("mac-b"), 1_000);
        assert!(sw
            .iter()
            .any(|a| matches!(a, KvmAction::EnterRemoteSwallowing { .. })));
        assert!(eng.is_sending());

        // Switching to IncomingOnly must immediately return control locally.
        let revoked = eng.set_peer_direction("mac-b", PeerDirection::IncomingOnly, 1_100);
        assert!(!eng.is_sending());
        assert!(revoked
            .iter()
            .any(|a| matches!(a, KvmAction::ExitRemoteSwallowing { .. })));

        // Subsequent instant switch to mac-b must be blocked.
        let blocked = eng.trigger_instant_switch(Some((500, 500)), Some("mac-b"), 1_500);
        assert!(blocked.is_empty());
        assert!(!eng.is_sending());
    }

    #[test]
    fn per_peer_input_override_isolates_keymap_and_gesture_rules() {
        use rimless_pipeline::{ChordSpec, GestureAction, GestureTrigger, ModMask};
        use rimless_proto::SwipeDirection;

        let mut eng = KvmEngine::new_hub(
            "mac-a".into(),
            OsKind::MacOS,
            vec![make_display("d1", 2000, 1000, 600.0, 300.0)],
            GestureMode::Shortcut,
            8.0,
            true,
            0.0,
            true,
            KeyRuleConfig::default(),
            ScrollProfile::default(),
            ScrollProfile::default(),
        );
        eng.add_peer(
            "win-b".into(),
            OsKind::Windows,
            &[make_display("d2", 2000, 1000, 600.0, 300.0)],
            PeerDirection::Bidirectional,
            Edge::Right,
            SeamAlign::Center,
            &HashMap::new(),
        );

        let mut custom_keys = KeyRuleConfig {
            preset_mode: rimless_pipeline::KeymapPresetMode::Custom,
            ..Default::default()
        };
        custom_keys
            .mac_to_windows_remaps
            .insert(KeyCode::CapsLock, KeyCode::Escape);
        let mut custom_gestures = GestureRuleConfig::default();
        custom_gestures.mappings.insert(
            GestureTrigger::SwipeLeft,
            GestureAction::Chord {
                chord: ChordSpec {
                    mods: ModMask {
                        ctrl: true,
                        ..Default::default()
                    },
                    key: KeyCode::Tab,
                },
            },
        );
        eng.set_peer_input_override(
            "win-b",
            Some(PeerInputOverride {
                key_rules: Some(custom_keys),
                gesture_rules: Some(custom_gestures),
                ..Default::default()
            }),
        );

        let _ = eng.trigger_instant_switch(Some((500, 500)), Some("win-b"), 1_000);
        let key_actions = eng.on_local_captured(
            CapturedEvent {
                event: InputEvent::Key {
                    key: PhysicalKey::Code(KeyCode::CapsLock),
                    state: KeyState::Pressed,
                },
                pointer_abs: None,
                capture_epoch: 0,
                modifier_mask: None,
            },
            1_050,
        );
        assert!(key_actions.iter().any(|a| matches!(
            a,
            KvmAction::SendInput {
                event: InputEvent::Key {
                    key: PhysicalKey::Code(KeyCode::Escape),
                    state: KeyState::Pressed,
                },
                ..
            }
        )));

        let gesture_actions = eng.on_multitouch_gesture(TrackpadGesture::DockSwipe {
            direction: SwipeDirection::Left,
        });
        assert_eq!(gesture_actions.len(), 4);
    }

    #[test]
    fn crossing_modifier_blocks_edge_until_held_then_crosses() {
        let mut eng = make_engine("mac-a", "mac-b", Edge::Right, PeerDirection::Bidirectional);
        eng.set_crossing_modifier(CrossingModifier::Alt);

        // Without holding Alt, pushing hard past the right edge must NOT cross.
        let blocked = eng.on_local_captured(
            CapturedEvent {
                event: InputEvent::MouseMoveRel { dx: 40.0, dy: 0.0 },
                pointer_abs: Some((1999, 500)),
                capture_epoch: 0,
                modifier_mask: None,
            },
            1_000,
        );
        assert!(!eng.is_sending());
        assert!(blocked.is_empty());

        // Hold AltLeft -> next push crosses immediately.
        let _ = eng.on_local_captured(
            CapturedEvent {
                event: InputEvent::Key {
                    key: PhysicalKey::Code(KeyCode::AltLeft),
                    state: KeyState::Pressed,
                },
                pointer_abs: None,
                capture_epoch: 0,
                modifier_mask: None,
            },
            1_010,
        );
        let crossed = eng.on_local_captured(
            CapturedEvent {
                event: InputEvent::MouseMoveRel { dx: 40.0, dy: 0.0 },
                pointer_abs: Some((1999, 500)),
                capture_epoch: 0,
                modifier_mask: None,
            },
            1_020,
        );
        assert!(eng.is_sending());
        assert!(crossed
            .iter()
            .any(|a| matches!(a, KvmAction::EnterRemoteSwallowing { .. })));
    }

    #[test]
    fn scroll_translation_runs_on_sender_for_remote_os_not_receiver() {
        let mut eng = make_engine("mac-a", "win-b", Edge::Right, PeerDirection::Bidirectional);
        // Replace peer win-b with Windows OS and inverted mouse wheel scroll.
        eng.remove_peer("win-b", 500);
        eng.add_peer(
            "win-b".into(),
            OsKind::Windows,
            &[make_display("w1", 2000, 1000, 600.0, 300.0)],
            PeerDirection::Bidirectional,
            Edge::Right,
            SeamAlign::Center,
            &HashMap::new(),
        );
        let wheel = ScrollProfile {
            invert_vertical: true,
            multiplier: 2.0,
            ..Default::default()
        };
        eng.set_scroll_profiles(wheel, ScrollProfile::default());

        let _ = eng.trigger_instant_switch(Some((500, 500)), Some("win-b"), 1_000);
        let sent = eng.on_local_captured(
            CapturedEvent {
                event: InputEvent::Scroll {
                    source: ScrollSource::MouseWheel,
                    delta: ScrollDelta::Line { dx: 0.0, dy: 1.0 },
                },
                pointer_abs: None,
                capture_epoch: 0,
                modifier_mask: None,
            },
            1_050,
        );
        // Sender converts 1.0 * 2.0 inverted line into -2.0 line units (Windows wheel -240 / 120).
        assert!(sent.iter().any(|a| matches!(
            a,
            KvmAction::SendInput {
                event: InputEvent::Scroll {
                    delta: ScrollDelta::Line { dy, .. },
                    ..
                },
                ..
            } if (*dy + 2.0).abs() < 0.01
        )));

        // When receiving scroll from remote, receiver passes it through without double-inverting.
        let _ = eng.on_emergency_or_disconnect(1_100);
        let _ = eng.on_remote_control(
            "win-b",
            ControlFrame::Enter {
                epoch: 10,
                target_display_id: "d1".into(),
                x: 500,
                y: 500,
            },
            1_200,
        );
        let injected = eng.on_remote_input(
            "win-b",
            InputEvent::Scroll {
                source: ScrollSource::MouseWheel,
                delta: ScrollDelta::Line { dx: 0.0, dy: 1.0 },
            },
        );
        assert!(injected.iter().any(|a| matches!(
            a,
            KvmAction::InjectLocalInput(InputEvent::Scroll {
                delta: ScrollDelta::Line { dy, .. },
                ..
            }) if (*dy - 1.0).abs() < 0.01
        )));
    }

    #[test]
    fn crossing_modifier_bypasses_edge_push_and_enforces_return_edge() {
        let mut eng = make_engine("mac-a", "mac-b", Edge::Right, PeerDirection::Bidirectional);
        eng.set_edge_push_px(160.0);
        eng.set_crossing_modifier(CrossingModifier::Alt);

        // Holding Alt crosses on a tiny 5px move even though `edge_push_px` is 160px.
        let mut move_with_alt = CapturedEvent::new(
            InputEvent::MouseMoveRel { dx: 5.0, dy: 0.0 },
            Some((1999, 500)),
        );
        move_with_alt.modifier_mask = Some(rimless_driver::MODIFIER_MASK_ALT);
        let crossed = eng.on_local_captured(move_with_alt, 1_000);
        assert!(eng.is_sending());
        assert!(crossed
            .iter()
            .any(|a| matches!(a, KvmAction::EnterRemoteSwallowing { .. })));

        // On receiving side with Alt crossing modifier, return edge blocks without Alt
        // and crosses immediately once remote Alt is held.
        let mut recv = make_engine("mac-b", "mac-a", Edge::Left, PeerDirection::Bidirectional);
        recv.set_edge_push_px(160.0);
        recv.set_crossing_modifier(CrossingModifier::Alt);
        let _ = recv.on_remote_control(
            "mac-a",
            ControlFrame::Enter {
                epoch: 1,
                target_display_id: "d0".into(),
                x: 20,
                y: 500,
            },
            1_000,
        );
        let blocked = recv.check_receiving_return_edge(-200.0, 0.0, (0, 500), 1_500);
        assert!(blocked.is_empty());
        let _ = recv.on_remote_input(
            "mac-a",
            InputEvent::Key {
                key: PhysicalKey::Code(KeyCode::AltLeft),
                state: KeyState::Pressed,
            },
        );
        let returned = recv.check_receiving_return_edge(-5.0, 0.0, (0, 500), 1_510);
        assert!(returned.iter().any(|a| matches!(
            a,
            KvmAction::SendControl {
                frame: ControlFrame::Leave { .. },
                ..
            }
        )));
    }

    #[test]
    fn three_host_receiving_preemption_notifies_evicted_sender_with_leave() {
        let mut eng = make_engine("host-b", "host-a", Edge::Left, PeerDirection::Bidirectional);
        eng.add_peer(
            "host-c".into(),
            OsKind::MacOS,
            &[make_display("d3", 2000, 1000, 600.0, 300.0)],
            PeerDirection::Bidirectional,
            Edge::Right,
            SeamAlign::Center,
            &HashMap::new(),
        );

        let _ = eng.on_remote_control(
            "host-a",
            ControlFrame::Enter {
                epoch: 5,
                target_display_id: "d1".into(),
                x: 400,
                y: 500,
            },
            1_000,
        );
        assert_eq!(eng.active_source_host_id(), Some("host-a"));

        // host-c preempts host-b -> host-a must receive ControlFrame::Leave so it stops swallowing.
        let actions = eng.on_remote_control(
            "host-c",
            ControlFrame::Enter {
                epoch: 7,
                target_display_id: "d1".into(),
                x: 1600,
                y: 500,
            },
            1_200,
        );
        assert_eq!(eng.active_source_host_id(), Some("host-c"));
        assert!(actions.iter().any(|a| matches!(
            a,
            KvmAction::SendControl {
                target_host_id,
                frame: ControlFrame::Leave { epoch: 5, .. },
            } if target_host_id == "host-a"
        )));
    }

    #[test]
    fn hotkeys_ignore_key_repeat_and_track_left_right_modifiers_independently() {
        let mut eng = make_engine("mac-a", "mac-b", Edge::Right, PeerDirection::Bidirectional);

        // Press CtrlLeft + CtrlRight, release CtrlLeft -> Ctrl is STILL held!
        let _ = eng.on_local_captured(
            CapturedEvent {
                event: InputEvent::Key {
                    key: PhysicalKey::Code(KeyCode::ControlLeft),
                    state: KeyState::Pressed,
                },
                pointer_abs: None,
                capture_epoch: 0,
                modifier_mask: None,
            },
            1_000,
        );
        let _ = eng.on_local_captured(
            CapturedEvent {
                event: InputEvent::Key {
                    key: PhysicalKey::Code(KeyCode::ControlRight),
                    state: KeyState::Pressed,
                },
                pointer_abs: None,
                capture_epoch: 0,
                modifier_mask: None,
            },
            1_010,
        );
        let _ = eng.on_local_captured(
            CapturedEvent {
                event: InputEvent::Key {
                    key: PhysicalKey::Code(KeyCode::ControlLeft),
                    state: KeyState::Released,
                },
                pointer_abs: None,
                capture_epoch: 0,
                modifier_mask: None,
            },
            1_020,
        );
        let _ = eng.on_local_captured(
            CapturedEvent {
                event: InputEvent::Key {
                    key: PhysicalKey::Code(KeyCode::AltLeft),
                    state: KeyState::Pressed,
                },
                pointer_abs: None,
                capture_epoch: 0,
                modifier_mask: None,
            },
            1_030,
        );
        // Default cursor_lock hotkey is Ctrl+Alt+KeyL.
        let _ = eng.on_local_captured(
            CapturedEvent {
                event: InputEvent::Key {
                    key: PhysicalKey::Code(KeyCode::KeyL),
                    state: KeyState::Pressed,
                },
                pointer_abs: None,
                capture_epoch: 0,
                modifier_mask: None,
            },
            1_040,
        );
        assert!(eng.cursor_locked());

        // OS key-repeat Pressed(KeyL) while still held must NOT toggle cursor_locked back off!
        let _ = eng.on_local_captured(
            CapturedEvent {
                event: InputEvent::Key {
                    key: PhysicalKey::Code(KeyCode::KeyL),
                    state: KeyState::Pressed,
                },
                pointer_abs: None,
                capture_epoch: 0,
                modifier_mask: None,
            },
            1_080,
        );
        assert!(eng.cursor_locked());

        // Release KeyL and press again -> now toggles off cleanly.
        let _ = eng.on_local_captured(
            CapturedEvent {
                event: InputEvent::Key {
                    key: PhysicalKey::Code(KeyCode::KeyL),
                    state: KeyState::Released,
                },
                pointer_abs: None,
                capture_epoch: 0,
                modifier_mask: None,
            },
            1_120,
        );
        let _ = eng.on_local_captured(
            CapturedEvent {
                event: InputEvent::Key {
                    key: PhysicalKey::Code(KeyCode::KeyL),
                    state: KeyState::Pressed,
                },
                pointer_abs: None,
                capture_epoch: 0,
                modifier_mask: None,
            },
            1_160,
        );
        assert!(!eng.cursor_locked());
    }

    #[test]
    fn three_host_sending_preemption_notifies_both_losing_and_evicted_third_hosts() {
        let mut eng = make_engine(
            "host-b",
            "host-c",
            Edge::Right,
            PeerDirection::Bidirectional,
        );
        eng.add_peer(
            "host-a".into(),
            OsKind::MacOS,
            &[make_display("d3", 2000, 1000, 600.0, 300.0)],
            PeerDirection::Bidirectional,
            Edge::Left,
            SeamAlign::Center,
            &HashMap::new(),
        );

        // host-b starts sending to host-c at epoch 10 (bump next_epoch via a high Leave first).
        let _ = eng.on_remote_control(
            "host-c",
            ControlFrame::Leave {
                epoch: 9,
                source_display_id: "d2".into(),
                edge: Edge::Left,
                offset_mm: -1.0,
            },
            900,
        );
        let _ = eng.trigger_instant_switch(Some((500, 500)), Some("host-c"), 1_000);
        assert_eq!(eng.active_target_host_id(), Some("host-c"));

        // 1. 3rd host-a sends lower epoch (2) -> host-b stays Sending to host-c AND replies Leave to host-a!
        let rejected = eng.on_remote_control(
            "host-a",
            ControlFrame::Enter {
                epoch: 2,
                target_display_id: "d1".into(),
                x: 200,
                y: 500,
            },
            1_100,
        );
        assert_eq!(eng.active_target_host_id(), Some("host-c"));
        assert!(rejected.iter().any(|a| matches!(
            a,
            KvmAction::SendControl {
                target_host_id,
                frame: ControlFrame::Leave { epoch: 2, .. },
            } if target_host_id == "host-a"
        )));

        // 2. 3rd host-a sends higher epoch (20) -> host-b transitions to Receiving from host-a
        //    AND notifies evicted prev_target host-c with ReleaseAllKeys!
        let preempted = eng.on_remote_control(
            "host-a",
            ControlFrame::Enter {
                epoch: 20,
                target_display_id: "d1".into(),
                x: 200,
                y: 500,
            },
            1_200,
        );
        assert_eq!(eng.active_source_host_id(), Some("host-a"));
        assert!(preempted.iter().any(|a| matches!(
            a,
            KvmAction::SendControl {
                target_host_id,
                frame: ControlFrame::ReleaseAllKeys,
            } if target_host_id == "host-c"
        )));

        // 3. Explicit switch to local while Receiving sends Leave to host-a and returns to Local.
        let reclaimed = eng.trigger_instant_switch(None, Some("host-b"), 1_300);
        assert_eq!(eng.active_source_host_id(), None);
        assert!(reclaimed.iter().any(|a| matches!(
            a,
            KvmAction::SendControl {
                target_host_id,
                frame: ControlFrame::Leave { epoch: 20, .. },
            } if target_host_id == "host-a"
        )));
    }

    #[test]
    fn pointer_speed_multiplier_stacks_with_normalization_and_supports_peer_override() {
        let win_disp = DisplayDescriptor {
            display_id: "win-4k".into(),
            name: "DELL 27".into(),
            primary: true,
            logical_rect: LogicalRect {
                x: 0,
                y: 0,
                width: 3840,
                height: 2160,
            },
            dpi_scale: 1.75,
            physical_mm: PhysicalSizeMm {
                width_mm: 597.0,
                height_mm: 336.0,
            },
        };
        let mac_disp = DisplayDescriptor {
            display_id: "mac-16".into(),
            name: "MacBook Pro".into(),
            primary: true,
            logical_rect: LogicalRect {
                x: 0,
                y: 0,
                width: 1728,
                height: 1117,
            },
            dpi_scale: 2.0,
            physical_mm: PhysicalSizeMm {
                width_mm: 344.2447,
                height_mm: 222.52393,
            },
        };

        let mut eng = KvmEngine::new_hub(
            "win".into(),
            OsKind::Windows,
            vec![win_disp],
            GestureMode::Off,
            8.0,
            false,
            0.0,
            true,
            KeyRuleConfig::default(),
            ScrollProfile::default(),
            ScrollProfile::default(),
        );
        eng.add_peer(
            "mac".into(),
            OsKind::MacOS,
            &[mac_disp],
            PeerDirection::Bidirectional,
            Edge::Bottom,
            SeamAlign::Center,
            &HashMap::new(),
        );
        let expected_ui_ratio = 1.0 / 1.75;

        // Switch to Mac with default global pointer_speed = 1.0 -> UI-logical parity (~0.571).
        let _ = eng.trigger_instant_switch(Some((1920, 1080)), Some("mac"), 100);
        let sent_default = eng.on_local_captured(
            CapturedEvent::new(InputEvent::MouseMoveRel { dx: 100.0, dy: 0.0 }, None),
            120,
        );
        let dx_default = sent_default
            .iter()
            .find_map(|a| match a {
                KvmAction::SendInput {
                    event: InputEvent::MouseMoveRel { dx, .. },
                    ..
                } => Some(*dx),
                _ => None,
            })
            .expect("outbound mouse move");
        assert!((dx_default - 100.0 * expected_ui_ratio).abs() < 0.05);

        // Hot-update global pointer_speed to 0.8 -> stacks immediately while Sending.
        eng.set_pointer_speed(0.8);
        let sent_global = eng.on_local_captured(
            CapturedEvent::new(InputEvent::MouseMoveRel { dx: 100.0, dy: 0.0 }, None),
            140,
        );
        let dx_global = sent_global
            .iter()
            .find_map(|a| match a {
                KvmAction::SendInput {
                    event: InputEvent::MouseMoveRel { dx, .. },
                    ..
                } => Some(*dx),
                _ => None,
            })
            .expect("outbound mouse move");
        assert!((dx_global - 100.0 * expected_ui_ratio * 0.8).abs() < 0.05);

        // Per-peer override (0.6x) overrides global (0.8x) immediately while Sending.
        eng.set_peer_input_override(
            "mac",
            Some(PeerInputOverride {
                pointer_speed: Some(0.6),
                ..Default::default()
            }),
        );
        let sent_peer = eng.on_local_captured(
            CapturedEvent::new(InputEvent::MouseMoveRel { dx: 100.0, dy: 0.0 }, None),
            160,
        );
        let dx_peer = sent_peer
            .iter()
            .find_map(|a| match a {
                KvmAction::SendInput {
                    event: InputEvent::MouseMoveRel { dx, .. },
                    ..
                } => Some(*dx),
                _ => None,
            })
            .expect("outbound mouse move");
        assert!((dx_peer - 100.0 * expected_ui_ratio * 0.6).abs() < 0.05);

        // Disabling normalize_pointer_speed keeps per-peer multiplier active (1.0 * 0.6 = 60.0).
        eng.set_normalize_pointer_speed(false);
        let sent_unnorm = eng.on_local_captured(
            CapturedEvent::new(InputEvent::MouseMoveRel { dx: 100.0, dy: 0.0 }, None),
            180,
        );
        let dx_unnorm = sent_unnorm
            .iter()
            .find_map(|a| match a {
                KvmAction::SendInput {
                    event: InputEvent::MouseMoveRel { dx, .. },
                    ..
                } => Some(*dx),
                _ => None,
            })
            .expect("outbound mouse move");
        assert!((dx_unnorm - 60.0).abs() < 0.05);

        // Clearing override falls back to global (0.8x -> 80.0).
        eng.set_peer_input_override("mac", None);
        let sent_fallback = eng.on_local_captured(
            CapturedEvent::new(InputEvent::MouseMoveRel { dx: 100.0, dy: 0.0 }, None),
            200,
        );
        let dx_fallback = sent_fallback
            .iter()
            .find_map(|a| match a {
                KvmAction::SendInput {
                    event: InputEvent::MouseMoveRel { dx, .. },
                    ..
                } => Some(*dx),
                _ => None,
            })
            .expect("outbound mouse move");
        assert!((dx_fallback - 80.0).abs() < 0.05);
    }
}

#[cfg(all(test, feature = "virtual-driver"))]
mod virtual_desk;
