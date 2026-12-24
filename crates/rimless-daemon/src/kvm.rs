use rimless_driver::CapturedEvent;
use rimless_pipeline::{
    KeyRuleConfig, KeyRuleEngine, ScrollPipeline, ScrollProfile, TargetScrollOutput,
};
use rimless_proto::{
    ControlFrame, Edge, InputEvent, KeyCode, OsKind, PhysicalKey, ScrollDelta, TrackpadGesture,
};
use rimless_topology::{CanvasPointMm, DisplayGraph, ShakeConfig, ShakeDetector, StuckKeyGuard};

use crate::config::{GestureMode, PeerDirection};

/// Cooldown after a screen transition before edge crossing or local reclaim may re-trigger.
const CROSSING_COOLDOWN_MS: u64 = 250;
/// Pixel band near a display outer edge where crossing is evaluated.
const EDGE_THRESHOLD_PX: i32 = 2;
/// Minimum deliberate local physical mouse delta (px) required to reclaim control while Receiving.
const LOCAL_RECLAIM_MIN_DELTA: f32 = 8.0;
/// Sentinel `offset_mm` indicating a non-edge Leave (e.g. local physical reclaim) so the sender
/// restores its last pre-exit cursor position instead of projecting an arbitrary edge offset.
const NON_EDGE_LEAVE_OFFSET_MM: f32 = -1.0;

/// Symmetric 3-state control lease for bidirectional peer KVM sessions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlState {
    /// Local physical HID input controls this machine normally.
    Local,
    /// Local physical HID input is swallowed and forwarded to the remote peer.
    Sending {
        epoch: u64,
        remote_display_id: String,
    },
    /// Incoming remote HID events are being injected on this machine.
    Receiving {
        epoch: u64,
        local_display_id: String,
    },
}

/// Side-effect actions emitted by [`KvmEngine`] for the daemon runtime to execute.
#[derive(Debug, Clone, PartialEq)]
pub enum KvmAction {
    EnterRemoteSwallowing {
        anchor: (i32, i32),
        from: (i32, i32),
        to: (i32, i32),
    },
    ExitRemoteSwallowing { warp_to: Option<(i32, i32)> },
    WarpLocalCursor(i32, i32),
    HideInactiveCursor,
    EnsureLocalCursorVisible,
    NotifyCursorLockChanged(bool),
    ResetLocalInjectorModifiers,
    SendControl(ControlFrame),
    SendUdpInput(InputEvent),
    InjectLocalInput(InputEvent),
    InjectRawMacOsGesture(Vec<u8>),
}

const HOTKEY_MOD_CTRL: u8 = 1 << 0;
const HOTKEY_MOD_ALT: u8 = 1 << 1;

/// Pure, deterministic bidirectional KVM routing engine combining display topology,
/// epoch tie-breaking, stuck-key guard, shake-to-recall, and key/scroll pipelines.
pub struct KvmEngine {
    local_host_id: String,
    remote_host_id: String,
    direction: PeerDirection,
    gesture_mode: GestureMode,
    graph: DisplayGraph,
    state: ControlState,
    next_epoch: u64,
    last_transition_ms: u64,
    /// Last local logical cursor coordinates right before crossing out to the remote peer.
    last_exit_pos: Option<(i32, i32)>,
    /// Outward push distance (px) required at a seam before crossing (`0.0` = instant).
    edge_push_px: f32,
    edge_push_accum: f32,
    edge_push_last_ms: u64,
    edge_push_edge: Option<Edge>,
    /// Whether to scale relative pointer deltas by `target_px_per_mm / source_px_per_mm`.
    normalize_pointer_speed: bool,
    active_speed_ratio: f32,
    /// When `true`, automatic edge crossing is suppressed (`Ctrl+Option+L`).
    cursor_locked: bool,
    /// Tracks whether the local stationary cursor is currently hidden after handing control back.
    inactive_cursor_hidden: bool,
    /// Held physical Ctrl/Alt modifiers for daemon global hotkeys (`Ctrl+Option+Tab`, `Ctrl+Option+L`).
    local_held_mods: u8,
    sent_guard: StuckKeyGuard,
    received_guard: StuckKeyGuard,
    shake_enabled: bool,
    shake_detector: ShakeDetector,
    key_engine: KeyRuleEngine,
    scroll_pipeline: ScrollPipeline,
}

impl KvmEngine {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        local_host_id: String,
        remote_host_id: String,
        local_os: OsKind,
        remote_os: OsKind,
        direction: PeerDirection,
        gesture_mode: GestureMode,
        graph: DisplayGraph,
        shake_enabled: bool,
        edge_push_px: f32,
        normalize_pointer_speed: bool,
        key_rules: KeyRuleConfig,
        mouse_wheel_scroll: ScrollProfile,
        trackpad_scroll: ScrollProfile,
    ) -> Self {
        let mut scroll_pipeline = ScrollPipeline::new(local_os);
        scroll_pipeline.mouse_wheel = mouse_wheel_scroll;
        scroll_pipeline.trackpad = trackpad_scroll;

        Self {
            local_host_id,
            remote_host_id,
            direction,
            gesture_mode,
            graph,
            state: ControlState::Local,
            next_epoch: 1,
            last_transition_ms: 0,
            last_exit_pos: None,
            edge_push_px: edge_push_px.max(0.0),
            edge_push_accum: 0.0,
            edge_push_last_ms: 0,
            edge_push_edge: None,
            normalize_pointer_speed,
            active_speed_ratio: 1.0,
            cursor_locked: false,
            inactive_cursor_hidden: false,
            local_held_mods: 0,
            sent_guard: StuckKeyGuard::new(),
            received_guard: StuckKeyGuard::new(),
            shake_enabled,
            shake_detector: ShakeDetector::new(ShakeConfig::default()),
            key_engine: KeyRuleEngine::new(local_os, remote_os, key_rules),
            scroll_pipeline,
        }
    }

    #[cfg(test)]
    pub fn state(&self) -> &ControlState {
        &self.state
    }

    pub fn is_sending(&self) -> bool {
        matches!(self.state, ControlState::Sending { .. })
    }

    #[cfg(test)]
    pub fn is_receiving(&self) -> bool {
        matches!(self.state, ControlState::Receiving { .. })
    }

    pub fn state_label(&self) -> &'static str {
        match self.state {
            ControlState::Local => "local",
            ControlState::Sending { .. } => "sending",
            ControlState::Receiving { .. } => "receiving",
        }
    }

    pub fn cursor_locked(&self) -> bool {
        self.cursor_locked
    }

    pub fn edge_push_px(&self) -> f32 {
        self.edge_push_px
    }

    pub fn graph(&self) -> &DisplayGraph {
        &self.graph
    }

    /// Sets or toggles Cursor Lock (used by both `Ctrl+Option+L` and IPC `SetCursorLock`).
    pub fn set_cursor_lock(&mut self, locked: Option<bool>) -> Vec<KvmAction> {
        self.cursor_locked = locked.unwrap_or(!self.cursor_locked);
        self.edge_push_accum = 0.0;
        vec![KvmAction::NotifyCursorLockChanged(self.cursor_locked)]
    }

    /// Live hot-updates `edge_push_px` without restarting the session.
    pub fn set_edge_push_px(&mut self, px: f32) {
        self.edge_push_px = px.max(0.0);
        self.edge_push_accum = 0.0;
    }

    /// Live hot-updates a display's physical millimeter origin on the unified 2D canvas.
    /// Returns `true` if the matching `(host_id, display_id)` node was found and updated.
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

    /// Triggers an instant host switch (`Local <-> Sending`), used by `Ctrl+Option+Tab` and IPC.
    pub fn trigger_instant_switch(
        &mut self,
        pointer_abs: Option<(i32, i32)>,
        now_ms: u64,
    ) -> Vec<KvmAction> {
        let mut actions = Vec::new();
        match self.state {
            ControlState::Local if self.direction.allows_outgoing() => {
                if let Some((remote_id, rx, ry)) = self.remote_primary_center() {
                    let epoch = self.allocate_epoch();
                    let from = pointer_abs
                        .or_else(|| self.local_center_fallback())
                        .unwrap_or((100, 100));
                    let anchor = self.local_center_fallback().unwrap_or(from);
                    self.active_speed_ratio = if self.normalize_pointer_speed {
                        self.local_primary_id()
                            .map(|lid| {
                                self.graph.pointer_speed_ratio(
                                    &self.local_host_id,
                                    &lid,
                                    &self.remote_host_id,
                                    &remote_id,
                                )
                            })
                            .unwrap_or(1.0)
                    } else {
                        1.0
                    };
                    self.state = ControlState::Sending {
                        epoch,
                        remote_display_id: remote_id.clone(),
                    };
                    self.last_transition_ms = now_ms;
                    self.last_exit_pos = Some(from);
                    self.inactive_cursor_hidden = false;
                    self.shake_detector.reset();
                    self.key_engine.clear_in_flight();
                    actions.push(KvmAction::EnterRemoteSwallowing {
                        anchor,
                        from,
                        to: (rx, ry),
                    });
                    actions.push(KvmAction::SendControl(ControlFrame::Enter {
                        epoch,
                        target_display_id: remote_id,
                        x: rx,
                        y: ry,
                    }));
                }
            }
            ControlState::Sending { .. } => {
                let warp = self.last_exit_pos.or_else(|| self.local_center_fallback());
                self.finish_sending_to_local(now_ms, warp, &mut actions);
            }
            _ => {}
        }
        actions
    }

    /// Processes a physical input event captured from the local OS hook.
    pub fn on_local_captured(&mut self, captured: CapturedEvent, now_ms: u64) -> Vec<KvmAction> {
        let mut actions = Vec::new();

        // Update local modifier tracker & evaluate global convenience hotkeys:
        // - `Ctrl + Option + L`: toggle Cursor Lock (suppresses edge crossing while keeping hotkeys)
        // - `Ctrl + Option + Tab`: instant one-key host switch (Local <-> Sending)
        if let InputEvent::Key {
            key: PhysicalKey::Code(code),
            state,
        } = captured.event
        {
            match code {
                KeyCode::ControlLeft | KeyCode::ControlRight => {
                    if state.is_pressed() {
                        self.local_held_mods |= HOTKEY_MOD_CTRL;
                    } else {
                        self.local_held_mods &= !HOTKEY_MOD_CTRL;
                    }
                }
                KeyCode::AltLeft | KeyCode::AltRight => {
                    if state.is_pressed() {
                        self.local_held_mods |= HOTKEY_MOD_ALT;
                    } else {
                        self.local_held_mods &= !HOTKEY_MOD_ALT;
                    }
                }
                KeyCode::KeyL
                    if state.is_pressed()
                        && (self.local_held_mods & (HOTKEY_MOD_CTRL | HOTKEY_MOD_ALT))
                            == (HOTKEY_MOD_CTRL | HOTKEY_MOD_ALT) =>
                {
                    return self.set_cursor_lock(None);
                }
                KeyCode::Tab
                    if state.is_pressed()
                        && (self.local_held_mods & (HOTKEY_MOD_CTRL | HOTKEY_MOD_ALT))
                            == (HOTKEY_MOD_CTRL | HOTKEY_MOD_ALT) =>
                {
                    return self.trigger_instant_switch(captured.pointer_abs, now_ms);
                }
                _ => {}
            }
        }

        match self.state.clone() {
            ControlState::Local => {
                // Single active cursor: restore visibility immediately on any local physical input.
                if self.inactive_cursor_hidden {
                    self.inactive_cursor_hidden = false;
                    actions.push(KvmAction::EnsureLocalCursorVisible);
                }
                if self.cursor_locked || !self.direction.allows_outgoing() {
                    return actions;
                }
                if now_ms.saturating_sub(self.last_transition_ms) < CROSSING_COOLDOWN_MS {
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
                    self.edge_push_accum = 0.0;
                    self.edge_push_edge = None;
                    return actions;
                };
                if crossing.target_host_id != self.remote_host_id {
                    self.edge_push_accum = 0.0;
                    self.edge_push_edge = None;
                    return actions;
                }
                if !moving_toward_edge(crossing.exit_edge, dx, dy) {
                    self.edge_push_accum = 0.0;
                    self.edge_push_edge = None;
                    return actions;
                }

                // Edge Push-Through pressure: prevents accidental hops when clicking Dock/Menu Bar.
                if self.edge_push_px > 0.0 {
                    if self.edge_push_edge != Some(crossing.exit_edge)
                        || now_ms.saturating_sub(self.edge_push_last_ms) > 400
                    {
                        self.edge_push_accum = 0.0;
                    }
                    self.edge_push_edge = Some(crossing.exit_edge);
                    self.edge_push_last_ms = now_ms;
                    self.edge_push_accum += outward_delta(crossing.exit_edge, dx, dy);
                    if self.edge_push_accum < self.edge_push_px {
                        return actions;
                    }
                }
                self.edge_push_accum = 0.0;
                self.edge_push_edge = None;

                let epoch = self.allocate_epoch();
                self.active_speed_ratio = if self.normalize_pointer_speed {
                    self.graph.pointer_speed_ratio(
                        &self.local_host_id,
                        &crossing.source_display_id,
                        &self.remote_host_id,
                        &crossing.target_display_id,
                    )
                } else {
                    1.0
                };
                self.state = ControlState::Sending {
                    epoch,
                    remote_display_id: crossing.target_display_id.clone(),
                };
                self.last_transition_ms = now_ms;
                self.last_exit_pos = Some((px, py));
                self.shake_detector.reset();
                self.key_engine.clear_in_flight();

                // Pin hidden local cursor 32px inward from the exit point (avoiding a huge
                // warp to screen center that could trigger synthetic macOS delta spikes).
                let anchor = inset_anchor_from_edge((px, py), crossing.exit_edge, 32);

                actions.push(KvmAction::EnterRemoteSwallowing {
                    anchor,
                    from: (px, py),
                    to: (crossing.entry_x, crossing.entry_y),
                });
                actions.push(KvmAction::SendControl(ControlFrame::Enter {
                    epoch,
                    target_display_id: crossing.target_display_id,
                    x: crossing.entry_x,
                    y: crossing.entry_y,
                }));
            }
            ControlState::Sending { .. } => {
                if let InputEvent::MouseMoveRel { dx, .. } = captured.event {
                    if self.shake_enabled && self.shake_detector.feed(dx, now_ms) {
                        let fallback = self.last_exit_pos.or_else(|| self.local_center_fallback());
                        self.finish_sending_to_local(now_ms, fallback, &mut actions);
                        return actions;
                    }
                }

                let outbound = match captured.event {
                    // Multitouch gestures are routed via `on_multitouch_gesture` instead of CGEventTap.
                    InputEvent::TrackpadGesture(_) => return actions,
                    InputEvent::MouseMoveRel { dx, dy } => InputEvent::MouseMoveRel {
                        dx: dx * self.active_speed_ratio,
                        dy: dy * self.active_speed_ratio,
                    },
                    InputEvent::Key { key, state } => {
                        let translated = self.key_engine.translate(key, state);
                        InputEvent::Key {
                            key: translated,
                            state,
                        }
                    }
                    other => other,
                };
                self.sent_guard.observe(&outbound);
                actions.push(KvmAction::SendUdpInput(outbound));
            }
            ControlState::Receiving {
                epoch,
                local_display_id,
            } => {
                // Ignore synthetic/residual pointer motion immediately following `Enter` warp.
                if now_ms.saturating_sub(self.last_transition_ms) < CROSSING_COOLDOWN_MS {
                    return actions;
                }
                // Local physical user intentionally moved their own mouse/keyboard: reclaim local
                // control immediately so the local machine is never locked by a remote peer.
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
                    self.release_received_inputs(&mut actions);
                    self.state = ControlState::Local;
                    self.last_transition_ms = now_ms;
                    actions.push(KvmAction::SendControl(ControlFrame::Leave {
                        epoch,
                        source_display_id: local_display_id,
                        edge: Edge::Left,
                        offset_mm: NON_EDGE_LEAVE_OFFSET_MM,
                    }));
                }
            }
        }

        actions
    }

    /// Processes a reliable TCP [`ControlFrame`] received from the remote peer.
    pub fn on_remote_control(&mut self, frame: ControlFrame, now_ms: u64) -> Vec<KvmAction> {
        let mut actions = Vec::new();
        match frame {
            ControlFrame::Enter {
                epoch,
                target_display_id,
                x,
                y,
            } => {
                self.next_epoch = self.next_epoch.max(epoch + 1);
                if !self.direction.allows_incoming() {
                    actions.push(KvmAction::SendControl(ControlFrame::Leave {
                        epoch,
                        source_display_id: target_display_id,
                        edge: Edge::Left,
                        offset_mm: 0.0,
                    }));
                    return actions;
                }

                if let ControlState::Sending {
                    epoch: my_epoch, ..
                } = self.state
                {
                    // Deterministic simultaneous-crossing tie-breaker: higher epoch wins;
                    // equal epoch breaks by lexicographically greater host_id.
                    let remote_wins = epoch > my_epoch
                        || (epoch == my_epoch && self.remote_host_id > self.local_host_id);
                    if !remote_wins {
                        return actions;
                    }
                    // Yield to remote peer cleanly.
                    for rel in self.sent_guard.release_all() {
                        actions.push(KvmAction::SendUdpInput(rel));
                    }
                    self.key_engine.clear_in_flight();
                    actions.push(KvmAction::ExitRemoteSwallowing { warp_to: None });
                }

                self.release_received_inputs(&mut actions);
                self.scroll_pipeline.reset_remainder();
                self.state = ControlState::Receiving {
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
                self.next_epoch = self.next_epoch.max(epoch + 1);
                if let ControlState::Sending {
                    epoch: my_epoch, ..
                } = self.state
                {
                    if epoch >= my_epoch {
                        let warp_to = self
                            .graph
                            .resolve_return_position(
                                &self.local_host_id,
                                &self.remote_host_id,
                                &source_display_id,
                                edge,
                                offset_mm,
                            )
                            .or(self.last_exit_pos);
                        self.finish_sending_to_local(now_ms, warp_to, &mut actions);
                    }
                }
            }
            ControlFrame::ReleaseAllKeys => {
                self.release_received_inputs(&mut actions);
                // If the sender disengaged (e.g. watchdog, shake recall, or emergency escape),
                // ensure the receiver also cleanly returns to `Local` so both peers stay in sync.
                if matches!(self.state, ControlState::Receiving { .. }) {
                    self.state = ControlState::Local;
                    self.last_transition_ms = now_ms;
                }
            }
            ControlFrame::ForegroundAppChanged { app_id } => {
                self.key_engine.set_foreground_app(Some(app_id));
            }
            ControlFrame::MacOsRawGesture(bytes)
                if matches!(self.state, ControlState::Receiving { .. })
                    && self.gesture_mode == GestureMode::MultitouchDock =>
            {
                actions.push(KvmAction::InjectRawMacOsGesture(bytes));
            }
            _ => {}
        }
        actions
    }

    /// Processes one decrypted UDP [`InputEvent`] arriving from the remote peer while in
    /// [`ControlState::Receiving`], returning local injection actions.
    ///
    /// After executing any returned [`KvmAction::InjectLocalInput`] for `MouseMoveRel`, call
    /// [`Self::check_receiving_return_edge`] with the injector's updated cursor position.
    pub fn on_remote_udp_event(&mut self, event: InputEvent) -> Vec<KvmAction> {
        let mut actions = Vec::new();
        if !matches!(self.state, ControlState::Receiving { .. }) {
            return actions;
        }

        let transformed = match event {
            InputEvent::Scroll { source, delta } => {
                match self.scroll_pipeline.process(source, delta) {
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
                    Some(TargetScrollOutput::WindowsWheelUnits { dx, dy }) => InputEvent::Scroll {
                        source,
                        delta: ScrollDelta::Line {
                            dx: dx as f32 / 120.0,
                            dy: dy as f32 / 120.0,
                        },
                    },
                    None => return actions,
                }
            }
            InputEvent::ScrollPhased {
                source,
                delta,
                scroll_phase,
                momentum_phase,
            } => {
                let is_boundary =
                    matches!(scroll_phase, 1 | 4 | 8 | 128) || matches!(momentum_phase, 1 | 3);
                match self.scroll_pipeline.process(source, delta) {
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
                    Some(TargetScrollOutput::WindowsWheelUnits { dx, dy }) => InputEvent::Scroll {
                        source,
                        delta: ScrollDelta::Line {
                            dx: dx as f32 / 120.0,
                            dy: dy as f32 / 120.0,
                        },
                    },
                    None if is_boundary => InputEvent::ScrollPhased {
                        source,
                        delta: ScrollDelta::Pixel { dx: 0.0, dy: 0.0 },
                        scroll_phase,
                        momentum_phase,
                    },
                    None => return actions,
                }
            }
            other => other,
        };

        self.received_guard.observe(&transformed);
        actions.push(KvmAction::InjectLocalInput(transformed));
        actions
    }

    /// Evaluates whether an injected relative pointer move hit a return seam back to the
    /// remote sender, emitting `Leave` and releasing any held injected keys/buttons.
    pub fn check_receiving_return_edge(
        &mut self,
        dx: f32,
        dy: f32,
        cursor_pos: (i32, i32),
        now_ms: u64,
    ) -> Vec<KvmAction> {
        let mut actions = Vec::new();
        let ControlState::Receiving { epoch, .. } = self.state else {
            return actions;
        };
        if now_ms.saturating_sub(self.last_transition_ms) < CROSSING_COOLDOWN_MS {
            return actions;
        }
        let (cx, cy) = cursor_pos;
        if let Some(crossing) =
            self.graph
                .check_crossing(&self.local_host_id, cx, cy, EDGE_THRESHOLD_PX)
        {
            if crossing.target_host_id == self.remote_host_id
                && moving_toward_edge(crossing.exit_edge, dx, dy)
            {
                self.release_received_inputs(&mut actions);
                self.state = ControlState::Local;
                self.last_transition_ms = now_ms;
                // Single active cursor: hide this host's stationary cursor once control returns
                // to the remote sender (without disassociating local mouse input).
                self.inactive_cursor_hidden = true;
                actions.push(KvmAction::HideInactiveCursor);
                actions.push(KvmAction::SendControl(ControlFrame::Leave {
                    epoch,
                    source_display_id: crossing.source_display_id,
                    edge: crossing.exit_edge,
                    offset_mm: crossing.display_offset_mm,
                }));
            }
        }
        actions
    }

    /// Routes a 3-finger gesture detected by `MultitouchSupport.framework` to the remote peer
    /// while `Sending`.
    ///
    /// When `Local`, our Session `CGEventTap` lets macOS handle native trackpad gestures
    /// directly without double-injecting synthetic events (eliminating local flicker and
    /// avoiding any need to change macOS System Settings -> Trackpad).
    pub fn on_multitouch_gesture(&self, gesture: TrackpadGesture) -> Vec<KvmAction> {
        if self.gesture_mode == GestureMode::Off {
            return Vec::new();
        }
        match self.state {
            ControlState::Sending { .. } => vec![KvmAction::SendUdpInput(
                InputEvent::TrackpadGesture(gesture),
            )],
            ControlState::Local | ControlState::Receiving { .. } => Vec::new(),
        }
    }

    /// Handles emergency escape, heartbeat timeout, or disconnect: unconditionally returns to
    /// [`ControlState::Local`] and releases all held remote and locally-injected inputs.
    pub fn on_emergency_or_disconnect(&mut self, now_ms: u64) -> Vec<KvmAction> {
        let mut actions = Vec::new();
        match self.state {
            ControlState::Sending { .. } => {
                self.finish_sending_to_local(now_ms, None, &mut actions);
            }
            ControlState::Receiving { .. } => {
                self.release_received_inputs(&mut actions);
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

    fn finish_sending_to_local(
        &mut self,
        now_ms: u64,
        warp_to: Option<(i32, i32)>,
        actions: &mut Vec<KvmAction>,
    ) {
        for rel in self.sent_guard.release_all() {
            actions.push(KvmAction::SendUdpInput(rel));
        }
        self.key_engine.clear_in_flight();
        self.shake_detector.reset();
        self.state = ControlState::Local;
        self.last_transition_ms = now_ms;
        actions.push(KvmAction::SendControl(ControlFrame::ReleaseAllKeys));
        actions.push(KvmAction::ExitRemoteSwallowing { warp_to });
    }

    fn release_received_inputs(&mut self, actions: &mut Vec<KvmAction>) {
        let released = self.received_guard.release_all();
        if !released.is_empty() {
            for ev in released {
                actions.push(KvmAction::InjectLocalInput(ev));
            }
        }
        actions.push(KvmAction::ResetLocalInjectorModifiers);
    }

    fn local_center_fallback(&self) -> Option<(i32, i32)> {
        self.graph
            .displays()
            .iter()
            .find(|d| d.host_id == self.local_host_id)
            .map(|d| {
                (
                    d.logical_rect.x + (d.logical_rect.width as i32) / 2,
                    d.logical_rect.y + (d.logical_rect.height as i32) / 2,
                )
            })
    }

    fn local_primary_id(&self) -> Option<String> {
        self.graph
            .displays()
            .iter()
            .find(|d| d.host_id == self.local_host_id)
            .map(|d| d.display_id.clone())
    }

    fn remote_primary_center(&self) -> Option<(String, i32, i32)> {
        self.graph
            .displays()
            .iter()
            .find(|d| d.host_id == self.remote_host_id)
            .map(|d| {
                (
                    d.display_id.clone(),
                    d.logical_rect.x + (d.logical_rect.width as i32) / 2,
                    d.logical_rect.y + (d.logical_rect.height as i32) / 2,
                )
            })
    }
}

fn moving_toward_edge(edge: Edge, dx: f32, dy: f32) -> bool {
    outward_delta(edge, dx, dy) > 0.0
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
    use std::collections::HashMap;

    use rimless_proto::{
        DisplayDescriptor, KeyCode, KeyState, LogicalRect, PhysicalKey, PhysicalSizeMm,
    };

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
        let graph = DisplayGraph::build_adjacent_layout(
            local,
            &local_d,
            remote,
            &remote_d,
            side,
            &HashMap::new(),
        );
        KvmEngine::new(
            local.into(),
            remote.into(),
            OsKind::MacOS,
            OsKind::MacOS,
            dir,
            GestureMode::Multitouch,
            graph,
            true,
            0.0,
            true,
            KeyRuleConfig::default(),
            ScrollProfile::default(),
            ScrollProfile::default(),
        )
    }

    #[test]
    fn crossing_edge_enters_sending_and_leave_warps_back() {
        let mut eng = make_engine("mac-a", "mac-b", Edge::Right, PeerDirection::Bidirectional);

        // Moving LEFT while sitting at the right edge must NOT cross.
        let none = eng.on_local_captured(
            CapturedEvent {
                event: InputEvent::MouseMoveRel { dx: -2.0, dy: 0.0 },
                pointer_abs: Some((1999, 500)),
            },
            500,
        );
        assert!(none.is_empty());
        assert_eq!(*eng.state(), ControlState::Local);

        // Moving RIGHT at the right edge triggers Enter + swallowing.
        let actions = eng.on_local_captured(
            CapturedEvent {
                event: InputEvent::MouseMoveRel { dx: 4.0, dy: 0.0 },
                pointer_abs: Some((1999, 500)),
            },
            510,
        );
        assert!(eng.is_sending());
        assert!(actions
            .iter()
            .any(|a| matches!(a, KvmAction::EnterRemoteSwallowing { .. })));
        let enter_epoch = actions
            .iter()
            .find_map(|a| match a {
                KvmAction::SendControl(ControlFrame::Enter { epoch, .. }) => Some(*epoch),
                _ => None,
            })
            .expect("expected Enter frame");

        // Press Shift while sending -> recorded in StuckKeyGuard.
        let key_actions = eng.on_local_captured(
            CapturedEvent {
                event: InputEvent::Key {
                    key: PhysicalKey::Code(KeyCode::ShiftLeft),
                    state: KeyState::Pressed,
                },
                pointer_abs: None,
            },
            550,
        );
        assert!(key_actions.contains(&KvmAction::SendUdpInput(InputEvent::Key {
            key: PhysicalKey::Code(KeyCode::ShiftLeft),
            state: KeyState::Pressed,
        })));

        // Remote sends Leave -> releases held Shift and exits swallowing with warp back!
        let leave_actions = eng.on_remote_control(
            ControlFrame::Leave {
                epoch: enter_epoch,
                source_display_id: "d2".into(),
                edge: Edge::Left,
                offset_mm: 150.0,
            },
            700,
        );
        assert_eq!(*eng.state(), ControlState::Local);
        assert!(leave_actions.contains(&KvmAction::SendUdpInput(InputEvent::Key {
            key: PhysicalKey::Code(KeyCode::ShiftLeft),
            state: KeyState::Released,
        })));
        assert!(leave_actions
            .iter()
            .any(|a| matches!(a, KvmAction::ExitRemoteSwallowing { warp_to: Some(_) })));
    }

    #[test]
    fn simultaneous_bidirectional_crossing_breaks_tie_deterministically() {
        let mut mac_a = make_engine("mac-a", "mac-b", Edge::Right, PeerDirection::Bidirectional);
        let mut mac_b = make_engine("mac-b", "mac-a", Edge::Left, PeerDirection::Bidirectional);

        // Both cross at the same instant with epoch = 1!
        let a_out = mac_a.on_local_captured(
            CapturedEvent {
                event: InputEvent::MouseMoveRel { dx: 5.0, dy: 0.0 },
                pointer_abs: Some((1999, 500)),
            },
            500,
        );
        let b_out = mac_b.on_local_captured(
            CapturedEvent {
                event: InputEvent::MouseMoveRel { dx: -5.0, dy: 0.0 },
                pointer_abs: Some((0, 500)),
            },
            500,
        );
        let a_enter = a_out
            .into_iter()
            .find_map(|a| match a {
                KvmAction::SendControl(f) => Some(f),
                _ => None,
            })
            .unwrap();
        let b_enter = b_out
            .into_iter()
            .find_map(|a| match a {
                KvmAction::SendControl(f) => Some(f),
                _ => None,
            })
            .unwrap();

        // Deliver cross-entering frames: "mac-b" > "mac-a", so mac-b stays Sending and mac-a yields to Receiving!
        let a_res = mac_a.on_remote_control(b_enter, 510);
        let b_res = mac_b.on_remote_control(a_enter, 510);

        assert!(mac_a.is_receiving());
        assert!(mac_b.is_sending());
        assert!(a_res
            .iter()
            .any(|a| matches!(a, KvmAction::ExitRemoteSwallowing { .. })));
        assert!(b_res.is_empty());
    }

    #[test]
    fn incoming_only_direction_blocks_outgoing_crossing() {
        let mut eng = make_engine("mac-a", "mac-b", Edge::Right, PeerDirection::IncomingOnly);
        let actions = eng.on_local_captured(
            CapturedEvent {
                event: InputEvent::MouseMoveRel { dx: 10.0, dy: 0.0 },
                pointer_abs: Some((1999, 500)),
            },
            500,
        );
        assert!(actions.is_empty());
        assert_eq!(*eng.state(), ControlState::Local);
    }

    #[test]
    fn shake_to_recall_pulls_control_back_to_local() {
        let mut eng = make_engine("mac-a", "mac-b", Edge::Right, PeerDirection::Bidirectional);
        let _ = eng.on_local_captured(
            CapturedEvent {
                event: InputEvent::MouseMoveRel { dx: 5.0, dy: 0.0 },
                pointer_abs: Some((1999, 500)),
            },
            500,
        );
        assert!(eng.is_sending());

        let mut recalled = false;
        for (idx, dx) in [60.0f32, -60.0, 60.0, -60.0, 60.0].into_iter().enumerate() {
            let acts = eng.on_local_captured(
                CapturedEvent {
                    event: InputEvent::MouseMoveRel { dx, dy: 0.0 },
                    pointer_abs: None,
                },
                600 + idx as u64 * 40,
            );
            if acts
                .iter()
                .any(|a| matches!(a, KvmAction::ExitRemoteSwallowing { .. }))
            {
                recalled = true;
                break;
            }
        }
        assert!(recalled);
        assert_eq!(*eng.state(), ControlState::Local);
    }

    #[test]
    fn edge_push_through_blocks_light_bump_and_crosses_on_sustained_push() {
        let local_d = vec![make_display("d1", 2560, 1440, 599.3, 340.2)];
        let remote_d = vec![make_display("d2", 1710, 1107, 326.6, 211.4)];
        let graph = DisplayGraph::build_adjacent_layout(
            "mac-a",
            &local_d,
            "mac-b",
            &remote_d,
            Edge::Right,
            &HashMap::new(),
        );
        let mut eng = KvmEngine::new(
            "mac-a".into(),
            "mac-b".into(),
            OsKind::MacOS,
            OsKind::MacOS,
            PeerDirection::Bidirectional,
            GestureMode::Multitouch,
            graph,
            true,
            16.0, // require 16px outward push
            true,
            KeyRuleConfig::default(),
            ScrollProfile::default(),
            ScrollProfile::default(),
        );

        // Light 6px bump at edge must NOT cross yet.
        let a1 = eng.on_local_captured(
            CapturedEvent {
                event: InputEvent::MouseMoveRel { dx: 6.0, dy: 0.0 },
                pointer_abs: Some((2559, 720)),
            },
            500,
        );
        assert!(a1.is_empty());
        assert_eq!(*eng.state(), ControlState::Local);

        // Continued 12px push (total 18px >= 16px) crosses cleanly!
        let a2 = eng.on_local_captured(
            CapturedEvent {
                event: InputEvent::MouseMoveRel { dx: 12.0, dy: 0.0 },
                pointer_abs: Some((2559, 720)),
            },
            520,
        );
        assert!(eng.is_sending());
        assert!(a2
            .iter()
            .any(|a| matches!(a, KvmAction::EnterRemoteSwallowing { .. })));

        // Outgoing pointer delta is physically normalized from 27" (4.27 px/mm) to 15" (5.24 px/mm) -> ~1.226x!
        let moved = eng.on_local_captured(
            CapturedEvent {
                event: InputEvent::MouseMoveRel { dx: 10.0, dy: 0.0 },
                pointer_abs: None,
            },
            530,
        );
        let sent_dx = moved
            .iter()
            .find_map(|a| match a {
                KvmAction::SendUdpInput(InputEvent::MouseMoveRel { dx, .. }) => Some(*dx),
                _ => None,
            })
            .unwrap();
        assert!((sent_dx - 12.26).abs() < 0.2, "expected ~12.26, got {sent_dx}");

        // Multitouch 3-finger gesture routes remotely while Sending...
        let g = TrackpadGesture::DockSwipe {
            direction: rimless_proto::SwipeDirection::Up,
        };
        assert_eq!(
            eng.on_multitouch_gesture(g),
            vec![KvmAction::SendUdpInput(InputEvent::TrackpadGesture(g))]
        );

        // ...and lets macOS handle local gestures natively once back in Local (no double-inject!).
        let _ = eng.on_emergency_or_disconnect(600);
        assert!(eng.on_multitouch_gesture(g).is_empty());
    }

    #[test]
    fn hotkeys_toggle_cursor_lock_and_instant_host_switch() {
        let mut eng = make_engine("mac-a", "mac-b", Edge::Right, PeerDirection::Bidirectional);

        // Press Ctrl + Option + L -> locks cursor on local host.
        let _ = eng.on_local_captured(
            CapturedEvent {
                event: InputEvent::Key {
                    key: PhysicalKey::Code(KeyCode::ControlLeft),
                    state: KeyState::Pressed,
                },
                pointer_abs: None,
            },
            400,
        );
        let _ = eng.on_local_captured(
            CapturedEvent {
                event: InputEvent::Key {
                    key: PhysicalKey::Code(KeyCode::AltLeft),
                    state: KeyState::Pressed,
                },
                pointer_abs: None,
            },
            410,
        );
        let lock_acts = eng.on_local_captured(
            CapturedEvent {
                event: InputEvent::Key {
                    key: PhysicalKey::Code(KeyCode::KeyL),
                    state: KeyState::Pressed,
                },
                pointer_abs: None,
            },
            420,
        );
        assert_eq!(lock_acts, vec![KvmAction::NotifyCursorLockChanged(true)]);

        // Edge crossing is suppressed while locked.
        let blocked = eng.on_local_captured(
            CapturedEvent {
                event: InputEvent::MouseMoveRel { dx: 10.0, dy: 0.0 },
                pointer_abs: Some((1999, 500)),
            },
            500,
        );
        assert!(blocked.is_empty());
        assert_eq!(*eng.state(), ControlState::Local);

        // Ctrl + Option + Tab still switches hosts instantly!
        let switch_out = eng.on_local_captured(
            CapturedEvent {
                event: InputEvent::Key {
                    key: PhysicalKey::Code(KeyCode::Tab),
                    state: KeyState::Pressed,
                },
                pointer_abs: Some((500, 500)),
            },
            520,
        );
        assert!(eng.is_sending());
        assert!(switch_out
            .iter()
            .any(|a| matches!(a, KvmAction::EnterRemoteSwallowing { .. })));

        // Pressing Ctrl + Option + Tab again snaps control right back to Local.
        let switch_back = eng.on_local_captured(
            CapturedEvent {
                event: InputEvent::Key {
                    key: PhysicalKey::Code(KeyCode::Tab),
                    state: KeyState::Pressed,
                },
                pointer_abs: None,
            },
            600,
        );
        assert_eq!(*eng.state(), ControlState::Local);
        assert!(switch_back
            .iter()
            .any(|a| matches!(a, KvmAction::ExitRemoteSwallowing { .. })));
    }
}
