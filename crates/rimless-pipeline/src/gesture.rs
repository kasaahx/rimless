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

/// Pure OS-free gesture translation engine.
#[derive(Debug, Clone, Default)]
pub struct GestureRuleEngine {
    config: GestureRuleConfig,
}

impl GestureRuleEngine {
    pub fn new(config: GestureRuleConfig) -> Self {
        Self { config }
    }

    pub fn set_config(&mut self, config: GestureRuleConfig) {
        self.config = config;
    }

    pub fn config(&self) -> &GestureRuleConfig {
        &self.config
    }

    pub fn translate(&self, gesture: TrackpadGesture) -> GestureTranslation {
        if let TrackpadGesture::DockSwipeProgress { axis, delta, .. } = gesture {
            let (neg_trigger, pos_trigger) = match axis {
                rimless_proto::SwipeAxis::Horizontal => {
                    (GestureTrigger::SwipeLeft, GestureTrigger::SwipeRight)
                }
                rimless_proto::SwipeAxis::Vertical => {
                    (GestureTrigger::SwipeDown, GestureTrigger::SwipeUp)
                }
                rimless_proto::SwipeAxis::Pinch => {
                    (GestureTrigger::Launchpad, GestureTrigger::ShowDesktop)
                }
            };
            let neg_disabled = matches!(
                self.config.mappings.get(&neg_trigger),
                Some(GestureAction::Disabled)
            );
            let pos_disabled = matches!(
                self.config.mappings.get(&pos_trigger),
                Some(GestureAction::Disabled)
            );
            if (neg_disabled && pos_disabled)
                || (delta < 0.0 && neg_disabled)
                || (delta > 0.0 && pos_disabled)
            {
                return GestureTranslation::Drop;
            }
            return GestureTranslation::PassThrough(gesture);
        }

        let Some(trigger) = GestureTrigger::from_gesture(gesture) else {
            return GestureTranslation::PassThrough(gesture);
        };
        match self.config.mappings.get(&trigger) {
            None | Some(GestureAction::Default) => GestureTranslation::PassThrough(gesture),
            Some(GestureAction::Disabled) => GestureTranslation::Drop,
            Some(GestureAction::Chord { chord }) => {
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
        let eng = GestureRuleEngine::default();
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
        let eng = GestureRuleEngine::new(cfg);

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
    fn disabled_rules_filter_continuous_dock_swipe_progress() {
        let mut cfg = GestureRuleConfig::default();
        cfg.mappings
            .insert(GestureTrigger::SwipeLeft, GestureAction::Disabled);
        cfg.mappings
            .insert(GestureTrigger::SwipeRight, GestureAction::Disabled);
        cfg.mappings
            .insert(GestureTrigger::ShowDesktop, GestureAction::Disabled);
        let eng = GestureRuleEngine::new(cfg);

        // Both horizontal triggers disabled -> continuous Horizontal progress is dropped.
        assert_eq!(
            eng.translate(TrackpadGesture::DockSwipeProgress {
                axis: SwipeAxis::Horizontal,
                phase: GesturePhase::Changed,
                delta: 0.2,
                progress: 0.5,
            }),
            GestureTranslation::Drop
        );
        // Vertical is still enabled -> passes through.
        let vertical = TrackpadGesture::DockSwipeProgress {
            axis: SwipeAxis::Vertical,
            phase: GesturePhase::Changed,
            delta: 0.2,
            progress: 0.5,
        };
        assert_eq!(
            eng.translate(vertical),
            GestureTranslation::PassThrough(vertical)
        );
        // Pinch with one trigger disabled (ShowDesktop) still passes through because Launchpad is enabled.
        let pinch = TrackpadGesture::DockSwipeProgress {
            axis: SwipeAxis::Pinch,
            phase: GesturePhase::Changed,
            delta: -0.1,
            progress: 0.2,
        };
        assert_eq!(eng.translate(pinch), GestureTranslation::PassThrough(pinch));
    }
}
