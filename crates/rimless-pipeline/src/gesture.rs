use std::collections::HashMap;

use rimless_proto::{KeyState, PhysicalKey, SwipeDirection, TrackpadGesture};
use serde::{Deserialize, Serialize};

use crate::keymap::ChordSpec;

/// Discrete multi-finger trackpad gestures that can be remapped or disabled per-device or globally.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GestureTrigger {
    SwipeLeft,
    SwipeRight,
    SwipeUp,
    SwipeDown,
    ShowDesktop,
    Launchpad,
    LookUp,
    NotificationCenter,
    SmartMagnify,
}

impl GestureTrigger {
    pub fn from_gesture(gesture: TrackpadGesture) -> Option<Self> {
        match gesture {
            TrackpadGesture::DockSwipe {
                direction: SwipeDirection::Left,
            } => Some(Self::SwipeLeft),
            TrackpadGesture::DockSwipe {
                direction: SwipeDirection::Right,
            } => Some(Self::SwipeRight),
            TrackpadGesture::DockSwipe {
                direction: SwipeDirection::Up,
            } => Some(Self::SwipeUp),
            TrackpadGesture::DockSwipe {
                direction: SwipeDirection::Down,
            } => Some(Self::SwipeDown),
            TrackpadGesture::ShowDesktop => Some(Self::ShowDesktop),
            TrackpadGesture::Launchpad => Some(Self::Launchpad),
            TrackpadGesture::LookUp => Some(Self::LookUp),
            TrackpadGesture::NotificationCenter => Some(Self::NotificationCenter),
            TrackpadGesture::SmartMagnify => Some(Self::SmartMagnify),
            TrackpadGesture::DockSwipeProgress { .. }
            | TrackpadGesture::Magnify { .. }
            | TrackpadGesture::MagnifyPhased { .. }
            | TrackpadGesture::Rotate { .. } => None,
        }
    }
}

/// Target behavior for a discrete trackpad gesture.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum GestureAction {
    /// Forward the native semantic [`TrackpadGesture`] unchanged.
    #[default]
    Default,
    /// Suppress this gesture completely for this target.
    Disabled,
    /// Translate the discrete gesture into an atomic key chord on the target host.
    Chord { chord: ChordSpec },
}

/// Configurable per-gesture action overrides (omitted entries behave as [`GestureAction::Default`]).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct GestureRuleConfig {
    #[serde(default)]
    pub mappings: HashMap<GestureTrigger, GestureAction>,
}

impl GestureRuleConfig {
    pub fn is_empty(&self) -> bool {
        self.mappings
            .values()
            .all(|action| matches!(action, GestureAction::Default))
    }
}

/// Output of translating a [`TrackpadGesture`] through [`GestureRuleEngine`].
#[derive(Debug, Clone, PartialEq)]
pub enum GestureTranslation {
    /// Pass the semantic gesture through to the remote host unchanged.
    PassThrough(TrackpadGesture),
    /// Emit a sequence of key press/release events on the remote host instead.
    EmitKeys(Vec<(PhysicalKey, KeyState)>),
    /// Drop the gesture (user disabled it for this target).
    Drop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum ContinuousAxisState {
    #[default]
    Idle,
    /// `Began` arrived with zero direction while one direction on this axis is disabled.
    Pending,
    /// Active gesture has been forwarded to the remote host; terminal `Ended`/`Cancelled` must pass.
    Forwarding,
    /// Gesture direction is disabled; suppress all frames including terminal `Ended`/`Cancelled`.
    Suppressed,
}

fn axis_index(axis: rimless_proto::SwipeAxis) -> usize {
    match axis {
        rimless_proto::SwipeAxis::Horizontal => 0,
        rimless_proto::SwipeAxis::Vertical => 1,
        rimless_proto::SwipeAxis::Pinch => 2,
    }
}

/// Pure OS-free gesture translation engine.
#[derive(Debug, Clone, Default)]
pub struct GestureRuleEngine {
    config: GestureRuleConfig,
    continuous_state: [ContinuousAxisState; 3],
}

impl GestureRuleEngine {
    pub fn new(config: GestureRuleConfig) -> Self {
        Self {
            config,
            continuous_state: [ContinuousAxisState::Idle; 3],
        }
    }

    pub fn set_config(&mut self, config: GestureRuleConfig) {
        self.config = config;
        // Preserve `Forwarding` state so any in-progress gesture can still deliver its
        // terminal `Ended`/`Cancelled` frame cleanly without stranding macOS Dock.
        for slot in &mut self.continuous_state {
            if *slot != ContinuousAxisState::Forwarding {
                *slot = ContinuousAxisState::Idle;
            }
        }
    }

    pub fn reset_continuous_state(&mut self) {
        self.continuous_state = [ContinuousAxisState::Idle; 3];
    }

    pub fn config(&self) -> &GestureRuleConfig {
        &self.config
    }

    fn emit_chord(chord: &ChordSpec) -> GestureTranslation {
        let mut out = Vec::new();
        let mods = chord.mods.to_left_keycodes();
        for &m in &mods {
            out.push((PhysicalKey::Code(m), KeyState::Pressed));
        }
        out.push((PhysicalKey::Code(chord.key), KeyState::Pressed));
        out.push((PhysicalKey::Code(chord.key), KeyState::Released));
        for &m in mods.iter().rev() {
            out.push((PhysicalKey::Code(m), KeyState::Released));
        }
        GestureTranslation::EmitKeys(out)
    }

    pub fn translate(&mut self, gesture: TrackpadGesture) -> GestureTranslation {
        if let TrackpadGesture::DockSwipeProgress {
            axis,
            phase,
            delta,
            progress,
        } = gesture
        {
            // Sign conventions match `multitouch.rs` and `windows/injector.rs`:
            // - Horizontal: Left swipe -> positive delta/progress, Right swipe -> negative.
            // - Vertical: Up swipe -> positive delta/progress, Down swipe -> negative.
            // - Pinch: ShowDesktop (spread) -> positive, Launchpad (pinch in) -> negative.
            let (neg_trigger, pos_trigger) = match axis {
                rimless_proto::SwipeAxis::Horizontal => {
                    (GestureTrigger::SwipeRight, GestureTrigger::SwipeLeft)
                }
                rimless_proto::SwipeAxis::Vertical => {
                    (GestureTrigger::SwipeDown, GestureTrigger::SwipeUp)
                }
                rimless_proto::SwipeAxis::Pinch => {
                    (GestureTrigger::Launchpad, GestureTrigger::ShowDesktop)
                }
            };
            let neg_action = self.config.mappings.get(&neg_trigger);
            let pos_action = self.config.mappings.get(&pos_trigger);
            let neg_intercepted = matches!(
                neg_action,
                Some(GestureAction::Disabled | GestureAction::Chord { .. })
            );
            let pos_intercepted = matches!(
                pos_action,
                Some(GestureAction::Disabled | GestureAction::Chord { .. })
            );
            let idx = axis_index(axis);

            let dir = if progress != 0.0 { progress } else { delta };
            let dir_intercepted = (dir < 0.0 && neg_intercepted) || (dir > 0.0 && pos_intercepted);
            // Both Windows (`progress >= 0.0`) and macOS (`exit_vel` sign `progress >= 0.0`)
            // classify `Ended` at `dir == 0.0` as the positive trigger.
            let end_trigger = if dir < 0.0 { neg_trigger } else { pos_trigger };
            let end_action = if dir < 0.0 { neg_action } else { pos_action };
            let end_intercepted = if dir < 0.0 {
                neg_intercepted
            } else {
                pos_intercepted
            };
            let _ = end_trigger;

            match phase {
                rimless_proto::GesturePhase::Began => {
                    if !neg_intercepted && !pos_intercepted {
                        self.continuous_state[idx] = ContinuousAxisState::Forwarding;
                        return GestureTranslation::PassThrough(gesture);
                    }
                    if dir == 0.0 {
                        self.continuous_state[idx] = ContinuousAxisState::Pending;
                        return GestureTranslation::Drop;
                    }
                    if dir_intercepted {
                        self.continuous_state[idx] = ContinuousAxisState::Suppressed;
                        return GestureTranslation::Drop;
                    }
                    self.continuous_state[idx] = ContinuousAxisState::Forwarding;
                    return GestureTranslation::PassThrough(gesture);
                }
                rimless_proto::GesturePhase::Changed => match self.continuous_state[idx] {
                    ContinuousAxisState::Suppressed => return GestureTranslation::Drop,
                    ContinuousAxisState::Forwarding => {
                        if neg_intercepted && pos_intercepted {
                            return GestureTranslation::Drop;
                        }
                        return GestureTranslation::PassThrough(gesture);
                    }
                    ContinuousAxisState::Pending | ContinuousAxisState::Idle => {
                        if dir == 0.0 {
                            return GestureTranslation::Drop;
                        }
                        if dir_intercepted {
                            self.continuous_state[idx] = ContinuousAxisState::Suppressed;
                            return GestureTranslation::Drop;
                        }
                        let was_pending =
                            self.continuous_state[idx] == ContinuousAxisState::Pending;
                        self.continuous_state[idx] = ContinuousAxisState::Forwarding;
                        let out = if was_pending {
                            TrackpadGesture::DockSwipeProgress {
                                axis,
                                phase: rimless_proto::GesturePhase::Began,
                                delta,
                                progress,
                            }
                        } else {
                            gesture
                        };
                        return GestureTranslation::PassThrough(out);
                    }
                },
                rimless_proto::GesturePhase::Ended | rimless_proto::GesturePhase::Cancelled => {
                    let prev = std::mem::take(&mut self.continuous_state[idx]);
                    return match prev {
                        ContinuousAxisState::Forwarding => {
                            // If a forwarded gesture ended in an intercepted direction (including
                            // `dir == 0.0` when the positive direction is intercepted), cancel
                            // cleanly instead of committing the intercepted native action.
                            if phase == rimless_proto::GesturePhase::Ended && end_intercepted {
                                GestureTranslation::PassThrough(
                                    TrackpadGesture::DockSwipeProgress {
                                        axis,
                                        phase: rimless_proto::GesturePhase::Cancelled,
                                        delta: 0.0,
                                        progress: 0.0,
                                    },
                                )
                            } else {
                                GestureTranslation::PassThrough(gesture)
                            }
                        }
                        ContinuousAxisState::Suppressed => {
                            if phase == rimless_proto::GesturePhase::Ended {
                                if let Some(GestureAction::Chord { chord }) = end_action {
                                    return Self::emit_chord(chord);
                                }
                            }
                            GestureTranslation::Drop
                        }
                        ContinuousAxisState::Pending => {
                            if phase == rimless_proto::GesturePhase::Ended && dir != 0.0 {
                                if let Some(GestureAction::Chord { chord }) = end_action {
                                    return Self::emit_chord(chord);
                                }
                            }
                            GestureTranslation::Drop
                        }
                        ContinuousAxisState::Idle => {
                            if end_intercepted {
                                if phase == rimless_proto::GesturePhase::Ended {
                                    if let Some(GestureAction::Chord { chord }) = end_action {
                                        return Self::emit_chord(chord);
                                    }
                                }
                                GestureTranslation::Drop
                            } else {
                                GestureTranslation::PassThrough(gesture)
                            }
                        }
                    };
                }
            }
        }

        let Some(trigger) = GestureTrigger::from_gesture(gesture) else {
            return GestureTranslation::PassThrough(gesture);
        };
        match self.config.mappings.get(&trigger) {
            None | Some(GestureAction::Default) => GestureTranslation::PassThrough(gesture),
            Some(GestureAction::Disabled) => GestureTranslation::Drop,
            Some(GestureAction::Chord { chord }) => Self::emit_chord(chord),
        }
    }
}

#[cfg(test)]
mod tests {
    use rimless_proto::{GesturePhase, KeyCode, SwipeAxis};

    use super::*;
    use crate::keymap::ModMask;

    #[test]
    fn default_rules_pass_through_all_gestures() {
        let mut eng = GestureRuleEngine::default();
        let g = TrackpadGesture::DockSwipe {
            direction: SwipeDirection::Left,
        };
        assert_eq!(eng.translate(g), GestureTranslation::PassThrough(g));
    }

    #[test]
    fn disabled_and_chord_rules_transform_discrete_gestures_only() {
        let mut cfg = GestureRuleConfig::default();
        cfg.mappings
            .insert(GestureTrigger::LookUp, GestureAction::Disabled);
        cfg.mappings.insert(
            GestureTrigger::SwipeUp,
            GestureAction::Chord {
                chord: ChordSpec {
                    mods: ModMask {
                        super_key: true,
                        ..Default::default()
                    },
                    key: KeyCode::Tab,
                },
            },
        );
        let mut eng = GestureRuleEngine::new(cfg);

        assert_eq!(
            eng.translate(TrackpadGesture::LookUp),
            GestureTranslation::Drop
        );
        assert_eq!(
            eng.translate(TrackpadGesture::DockSwipe {
                direction: SwipeDirection::Up,
            }),
            GestureTranslation::EmitKeys(vec![
                (PhysicalKey::Code(KeyCode::SuperLeft), KeyState::Pressed),
                (PhysicalKey::Code(KeyCode::Tab), KeyState::Pressed),
                (PhysicalKey::Code(KeyCode::Tab), KeyState::Released),
                (PhysicalKey::Code(KeyCode::SuperLeft), KeyState::Released),
            ])
        );

        let continuous = TrackpadGesture::DockSwipeProgress {
            axis: SwipeAxis::Horizontal,
            phase: GesturePhase::Changed,
            delta: 0.1,
            progress: 0.3,
        };
        assert_eq!(
            eng.translate(continuous),
            GestureTranslation::PassThrough(continuous)
        );
    }

    #[test]
    fn disabled_rules_filter_continuous_dock_swipe_progress_with_lifecycle() {
        // Disable ONLY SwipeLeft (which uses positive delta/progress in multitouch.rs).
        let mut cfg = GestureRuleConfig::default();
        cfg.mappings
            .insert(GestureTrigger::SwipeLeft, GestureAction::Disabled);
        let mut eng = GestureRuleEngine::new(cfg);

        // Leftward swipe (+progress): Began, Changed, and Ended (even with delta == 0.0!) are all dropped.
        assert_eq!(
            eng.translate(TrackpadGesture::DockSwipeProgress {
                axis: SwipeAxis::Horizontal,
                phase: GesturePhase::Began,
                delta: 0.12,
                progress: 0.12,
            }),
            GestureTranslation::Drop
        );
        assert_eq!(
            eng.translate(TrackpadGesture::DockSwipeProgress {
                axis: SwipeAxis::Horizontal,
                phase: GesturePhase::Changed,
                delta: 0.18,
                progress: 0.30,
            }),
            GestureTranslation::Drop
        );
        assert_eq!(
            eng.translate(TrackpadGesture::DockSwipeProgress {
                axis: SwipeAxis::Horizontal,
                phase: GesturePhase::Ended,
                delta: 0.0,
                progress: 0.30,
            }),
            GestureTranslation::Drop
        );

        // Rightward swipe (-progress) is enabled: Began passes through, slight backward jitter
        // during Changed stays forwarded, and Ended ALWAYS passes through so Dock never sticks.
        let began_right = TrackpadGesture::DockSwipeProgress {
            axis: SwipeAxis::Horizontal,
            phase: GesturePhase::Began,
            delta: -0.15,
            progress: -0.15,
        };
        assert_eq!(
            eng.translate(began_right),
            GestureTranslation::PassThrough(began_right)
        );
        let jitter_back = TrackpadGesture::DockSwipeProgress {
            axis: SwipeAxis::Horizontal,
            phase: GesturePhase::Changed,
            delta: 0.02,
            progress: -0.13,
        };
        assert_eq!(
            eng.translate(jitter_back),
            GestureTranslation::PassThrough(jitter_back)
        );
        let ended_right = TrackpadGesture::DockSwipeProgress {
            axis: SwipeAxis::Horizontal,
            phase: GesturePhase::Ended,
            delta: 0.01,
            progress: -0.12,
        };
        assert_eq!(
            eng.translate(ended_right),
            GestureTranslation::PassThrough(ended_right)
        );
    }

    #[test]
    fn pending_began_rewrites_first_enabled_frame_and_reversed_end_cancels() {
        // Disable SwipeLeft (+progress), keep SwipeRight (-progress) enabled.
        let mut cfg = GestureRuleConfig::default();
        cfg.mappings
            .insert(GestureTrigger::SwipeLeft, GestureAction::Disabled);
        let mut eng = GestureRuleEngine::new(cfg.clone());

        // Zero-delta Began stays Pending (dropped).
        assert_eq!(
            eng.translate(TrackpadGesture::DockSwipeProgress {
                axis: SwipeAxis::Horizontal,
                phase: GesturePhase::Began,
                delta: 0.0,
                progress: 0.0,
            }),
            GestureTranslation::Drop
        );

        // First non-zero Changed in the enabled direction (-progress) must be promoted to Began.
        assert_eq!(
            eng.translate(TrackpadGesture::DockSwipeProgress {
                axis: SwipeAxis::Horizontal,
                phase: GesturePhase::Changed,
                delta: -0.12,
                progress: -0.12,
            }),
            GestureTranslation::PassThrough(TrackpadGesture::DockSwipeProgress {
                axis: SwipeAxis::Horizontal,
                phase: GesturePhase::Began,
                delta: -0.12,
                progress: -0.12,
            })
        );

        // Live config reload mid-gesture keeps the active Forwarding lifecycle intact.
        eng.set_config(cfg);

        // Reversing all the way into the disabled (+progress) side on Ended must emit Cancelled
        // so the remote Dock cleanly aborts without triggering the disabled SwipeLeft action.
        assert_eq!(
            eng.translate(TrackpadGesture::DockSwipeProgress {
                axis: SwipeAxis::Horizontal,
                phase: GesturePhase::Ended,
                delta: 0.25,
                progress: 0.25,
            }),
            GestureTranslation::PassThrough(TrackpadGesture::DockSwipeProgress {
                axis: SwipeAxis::Horizontal,
                phase: GesturePhase::Cancelled,
                delta: 0.0,
                progress: 0.0,
            })
        );
    }

    #[test]
    fn continuous_dock_swipe_progress_supports_chord_and_cancels_zero_progress_end() {
        // Map SwipeLeft (+progress) to a custom chord; keep SwipeRight (-progress) default.
        let mut cfg = GestureRuleConfig::default();
        cfg.mappings.insert(
            GestureTrigger::SwipeLeft,
            GestureAction::Chord {
                chord: ChordSpec {
                    mods: ModMask {
                        super_key: true,
                        ..Default::default()
                    },
                    key: KeyCode::Tab,
                },
            },
        );
        let mut eng = GestureRuleEngine::new(cfg);

        // 1. Swiping left (+progress) suppresses continuous DockSwipe and emits the chord on Ended.
        assert_eq!(
            eng.translate(TrackpadGesture::DockSwipeProgress {
                axis: SwipeAxis::Horizontal,
                phase: GesturePhase::Began,
                delta: 0.08,
                progress: 0.08,
            }),
            GestureTranslation::Drop
        );
        assert_eq!(
            eng.translate(TrackpadGesture::DockSwipeProgress {
                axis: SwipeAxis::Horizontal,
                phase: GesturePhase::Changed,
                delta: 0.14,
                progress: 0.22,
            }),
            GestureTranslation::Drop
        );
        assert_eq!(
            eng.translate(TrackpadGesture::DockSwipeProgress {
                axis: SwipeAxis::Horizontal,
                phase: GesturePhase::Ended,
                delta: 0.10,
                progress: 0.32,
            }),
            GestureTranslation::EmitKeys(vec![
                (PhysicalKey::Code(KeyCode::SuperLeft), KeyState::Pressed),
                (PhysicalKey::Code(KeyCode::Tab), KeyState::Pressed),
                (PhysicalKey::Code(KeyCode::Tab), KeyState::Released),
                (PhysicalKey::Code(KeyCode::SuperLeft), KeyState::Released),
            ])
        );

        // 2. Cancelled swipe in chord direction must NOT fire the chord.
        assert_eq!(
            eng.translate(TrackpadGesture::DockSwipeProgress {
                axis: SwipeAxis::Horizontal,
                phase: GesturePhase::Began,
                delta: 0.08,
                progress: 0.08,
            }),
            GestureTranslation::Drop
        );
        assert_eq!(
            eng.translate(TrackpadGesture::DockSwipeProgress {
                axis: SwipeAxis::Horizontal,
                phase: GesturePhase::Cancelled,
                delta: 0.0,
                progress: 0.08,
            }),
            GestureTranslation::Drop
        );

        // 3. Forwarding rightward (-progress) swipe that returns to exactly 0.0 on Ended must
        // emit Cancelled instead of letting downstream `>= 0.0` trigger the intercepted SwipeLeft.
        assert_eq!(
            eng.translate(TrackpadGesture::DockSwipeProgress {
                axis: SwipeAxis::Horizontal,
                phase: GesturePhase::Began,
                delta: -0.15,
                progress: -0.15,
            }),
            GestureTranslation::PassThrough(TrackpadGesture::DockSwipeProgress {
                axis: SwipeAxis::Horizontal,
                phase: GesturePhase::Began,
                delta: -0.15,
                progress: -0.15,
            })
        );
        assert_eq!(
            eng.translate(TrackpadGesture::DockSwipeProgress {
                axis: SwipeAxis::Horizontal,
                phase: GesturePhase::Ended,
                delta: 0.0,
                progress: 0.0,
            }),
            GestureTranslation::PassThrough(TrackpadGesture::DockSwipeProgress {
                axis: SwipeAxis::Horizontal,
                phase: GesturePhase::Cancelled,
                delta: 0.0,
                progress: 0.0,
            })
        );
    }
}
