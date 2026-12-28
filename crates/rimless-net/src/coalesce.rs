use std::time::Duration;

use rimless_proto::{InputEvent, ScrollDelta};

/// Tuning parameters for high-polling-rate UDP input coalescing.
#[derive(Debug, Clone, Copy)]
pub struct CoalesceConfig {
    /// Maximum time to accumulate continuous pointer/scroll events before flushing.
    pub window: Duration,
    /// Hard cap on events packed into a single UDP datagram (keeps payload well below MTU).
    pub max_events_per_datagram: usize,
    /// Approximate serialized byte budget for events inside one UDP datagram.
    pub max_datagram_bytes: usize,
    /// When `true`, discrete button/key events immediately flush the pending batch so
    /// clicks and keystrokes never wait on the coalescing window.
    pub flush_on_discrete: bool,
}

impl Default for CoalesceConfig {
    fn default() -> Self {
        Self {
            window: Duration::from_millis(1),
            max_events_per_datagram: 64,
            max_datagram_bytes: 1200,
            flush_on_discrete: true,
        }
    }
}

/// Telemetry counters produced by [`InputCoalescer`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CoalesceStats {
    pub events_in: u64,
    pub events_out: u64,
    pub datagrams_out: u64,
    pub moves_coalesced: u64,
    pub scrolls_coalesced: u64,
}

impl CoalesceStats {
    /// Average raw input events represented per emitted datagram.
    pub fn events_per_datagram(&self) -> f64 {
        if self.datagrams_out == 0 {
            0.0
        } else {
            self.events_in as f64 / self.datagrams_out as f64
        }
    }
}

/// Pure, deterministic UDP input coalescer.
///
/// Merges consecutive `MouseMoveRel`, `MouseMoveAbs`, and same-source/unit `Scroll` events
/// while preserving exact ordering of discrete `Key` and `MouseButton` events.
#[derive(Debug)]
pub struct InputCoalescer {
    config: CoalesceConfig,
    pending: Vec<InputEvent>,
    estimated_bytes: usize,
    stats: CoalesceStats,
}

impl InputCoalescer {
    pub fn new(config: CoalesceConfig) -> Self {
        let cap = config.max_events_per_datagram.max(1);
        Self {
            config,
            pending: Vec::with_capacity(cap),
            estimated_bytes: 0,
            stats: CoalesceStats::default(),
        }
    }

    pub fn config(&self) -> CoalesceConfig {
        self.config
    }

    pub fn stats(&self) -> CoalesceStats {
        self.stats
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    pub fn pending_len(&self) -> usize {
        self.pending.len()
    }

    /// Pushes one raw [`InputEvent`] into the coalescer, appending any immediately ready
    /// batches into `ready_batches`.
    pub fn push(&mut self, event: InputEvent, ready_batches: &mut Vec<Vec<InputEvent>>) {
        self.stats.events_in += 1;

        if self.try_merge_into_last(event) {
            return;
        }

        let event_bytes = estimate_event_bytes(&event);
        let would_overflow_count = self.pending.len() >= self.config.max_events_per_datagram.max(1);
        let would_overflow_bytes = !self.pending.is_empty()
            && self.estimated_bytes + event_bytes > self.config.max_datagram_bytes;

        if would_overflow_count || would_overflow_bytes {
            if let Some(batch) = self.flush() {
                ready_batches.push(batch);
            }
        }

        self.pending.push(event);
        self.estimated_bytes += event_bytes;

        let is_discrete = matches!(
            event,
            InputEvent::Key { .. }
                | InputEvent::MouseButton { .. }
                | InputEvent::TrackpadGesture(
                    rimless_proto::TrackpadGesture::DockSwipe { .. }
                        | rimless_proto::TrackpadGesture::Magnify { .. }
                        | rimless_proto::TrackpadGesture::SmartMagnify
                        | rimless_proto::TrackpadGesture::NotificationCenter
                        | rimless_proto::TrackpadGesture::ShowDesktop
                        | rimless_proto::TrackpadGesture::Launchpad
                        | rimless_proto::TrackpadGesture::LookUp
                        | rimless_proto::TrackpadGesture::DockSwipeProgress {
                            phase: rimless_proto::GesturePhase::Began
                                | rimless_proto::GesturePhase::Ended
                                | rimless_proto::GesturePhase::Cancelled,
                            ..
                        }
                        | rimless_proto::TrackpadGesture::MagnifyPhased {
                            phase: rimless_proto::GesturePhase::Began
                                | rimless_proto::GesturePhase::Ended
                                | rimless_proto::GesturePhase::Cancelled,
                            ..
                        }
                        | rimless_proto::TrackpadGesture::Rotate {
                            phase: rimless_proto::GesturePhase::Began
                                | rimless_proto::GesturePhase::Ended
                                | rimless_proto::GesturePhase::Cancelled,
                            ..
                        }
                )
        ) || is_scroll_phase_boundary(&event);
        if is_discrete && self.config.flush_on_discrete {
            if let Some(batch) = self.flush() {
                ready_batches.push(batch);
            }
        }
    }

    /// Flushes all pending coalesced events into a single datagram batch.
    ///
    /// Returns `None` if nothing is pending or all coalesced deltas cancelled to exact zero.
    pub fn flush(&mut self) -> Option<Vec<InputEvent>> {
        if self.pending.is_empty() {
            return None;
        }
        self.estimated_bytes = 0;

        let mut batch = Vec::with_capacity(self.pending.len());
        for ev in self.pending.drain(..) {
            if !is_zero_continuous_delta(&ev) {
                batch.push(ev);
            }
        }

        if batch.is_empty() {
            return None;
        }

        self.stats.events_out += batch.len() as u64;
        self.stats.datagrams_out += 1;
        Some(batch)
    }

    fn try_merge_into_last(&mut self, event: InputEvent) -> bool {
        let Some(last) = self.pending.last_mut() else {
            return false;
        };

        match (last, event) {
            (
                InputEvent::MouseMoveRel { dx: ldx, dy: ldy },
                InputEvent::MouseMoveRel { dx, dy },
            ) => {
                *ldx += dx;
                *ldy += dy;
                self.stats.moves_coalesced += 1;
                true
            }
            (InputEvent::MouseMoveAbs { x: lx, y: ly }, InputEvent::MouseMoveAbs { x, y }) => {
                *lx = x;
                *ly = y;
                self.stats.moves_coalesced += 1;
                true
            }
            (
                InputEvent::Scroll {
                    source: lsrc,
                    delta: ScrollDelta::Line { dx: ldx, dy: ldy },
                },
                InputEvent::Scroll {
                    source,
                    delta: ScrollDelta::Line { dx, dy },
                },
            ) if *lsrc == source => {
                *ldx += dx;
                *ldy += dy;
                self.stats.scrolls_coalesced += 1;
                true
            }
            (
                InputEvent::Scroll {
                    source: lsrc,
                    delta: ScrollDelta::Pixel { dx: ldx, dy: ldy },
                },
                InputEvent::Scroll {
                    source,
                    delta: ScrollDelta::Pixel { dx, dy },
                },
            ) if *lsrc == source => {
                *ldx += dx;
                *ldy += dy;
                self.stats.scrolls_coalesced += 1;
                true
            }
            (
                InputEvent::ScrollPhased {
                    source: lsrc,
                    delta: ScrollDelta::Pixel { dx: ldx, dy: ldy },
                    scroll_phase: lsp,
                    momentum_phase: lmp,
                },
                InputEvent::ScrollPhased {
                    source,
                    delta: ScrollDelta::Pixel { dx, dy },
                    scroll_phase: sp,
                    momentum_phase: mp,
                },
            ) if *lsrc == source
                && *lsp == sp
                && *lmp == mp
                && !is_scroll_phase_boundary_vals(sp, mp) =>
            {
                *ldx += dx;
                *ldy += dy;
                self.stats.scrolls_coalesced += 1;
                true
            }
            (
                InputEvent::TrackpadGesture(rimless_proto::TrackpadGesture::DockSwipeProgress {
                    axis: laxis,
                    phase: rimless_proto::GesturePhase::Changed,
                    delta: ldelta,
                    progress: lprog,
                }),
                InputEvent::TrackpadGesture(rimless_proto::TrackpadGesture::DockSwipeProgress {
                    axis,
                    phase: rimless_proto::GesturePhase::Changed,
                    delta,
                    progress,
                }),
            ) if *laxis == axis => {
                *ldelta += delta;
                *lprog = progress;
                true
            }
            (
                InputEvent::TrackpadGesture(rimless_proto::TrackpadGesture::MagnifyPhased {
                    phase: rimless_proto::GesturePhase::Changed,
                    delta: ldelta,
                }),
                InputEvent::TrackpadGesture(rimless_proto::TrackpadGesture::MagnifyPhased {
                    phase: rimless_proto::GesturePhase::Changed,
                    delta,
                }),
            ) => {
                *ldelta += delta;
                true
            }
            (
                InputEvent::TrackpadGesture(rimless_proto::TrackpadGesture::Rotate {
                    phase: rimless_proto::GesturePhase::Changed,
                    degrees: ldeg,
                }),
                InputEvent::TrackpadGesture(rimless_proto::TrackpadGesture::Rotate {
                    phase: rimless_proto::GesturePhase::Changed,
                    degrees,
                }),
            ) => {
                *ldeg += degrees;
                true
            }
            _ => false,
        }
    }
}

/// Returns `true` for macOS scroll phase start/end transitions (`Began=1`, `Ended=4`,
/// `Cancelled=8`, `MayBegin=128`, or momentum `Begin=1` / `End=3`), which must be delivered
/// immediately and never elided even when `dx == 0 && dy == 0`.
fn is_scroll_phase_boundary_vals(scroll_phase: u32, momentum_phase: u32) -> bool {
    matches!(scroll_phase, 1 | 4 | 8 | 128) || matches!(momentum_phase, 1 | 3)
}

fn is_scroll_phase_boundary(event: &InputEvent) -> bool {
    match *event {
        InputEvent::ScrollPhased {
            scroll_phase,
            momentum_phase,
            ..
        } => is_scroll_phase_boundary_vals(scroll_phase, momentum_phase),
        _ => false,
    }
}

fn is_zero_continuous_delta(event: &InputEvent) -> bool {
    match event {
        InputEvent::MouseMoveRel { dx, dy } => *dx == 0.0 && *dy == 0.0,
        InputEvent::Scroll {
            delta: ScrollDelta::Line { dx, dy } | ScrollDelta::Pixel { dx, dy },
            ..
        } => *dx == 0.0 && *dy == 0.0,
        InputEvent::ScrollPhased {
            delta: ScrollDelta::Line { dx, dy } | ScrollDelta::Pixel { dx, dy },
            scroll_phase,
            momentum_phase,
            ..
        } => {
            *dx == 0.0
                && *dy == 0.0
                && !is_scroll_phase_boundary_vals(*scroll_phase, *momentum_phase)
        }
        _ => false,
    }
}

/// Conservative upper-bound bincode size estimate for an [`InputEvent`].
fn estimate_event_bytes(event: &InputEvent) -> usize {
    match event {
        InputEvent::MouseMoveRel { .. } | InputEvent::MouseMoveAbs { .. } => 12,
        InputEvent::MouseButton { .. } => 12,
        InputEvent::Scroll { .. } => 20,
        InputEvent::ScrollPhased { .. } => 28,
        InputEvent::Key { .. } => 16,
        InputEvent::TrackpadGesture(_) => 16,
    }
}

#[cfg(test)]
mod tests {
    use rimless_proto::{KeyCode, KeyState, MouseButton, PhysicalKey, ScrollSource};

    use super::*;

    #[test]
    fn coalesces_moves_and_scrolls_while_preserving_discrete_order() {
        let mut coalescer = InputCoalescer::new(CoalesceConfig {
            flush_on_discrete: false,
            ..Default::default()
        });
        let mut ready = Vec::new();

        coalescer.push(InputEvent::MouseMoveRel { dx: 1.5, dy: -2.0 }, &mut ready);
        coalescer.push(InputEvent::MouseMoveRel { dx: 2.5, dy: 0.5 }, &mut ready);
        coalescer.push(
            InputEvent::MouseButton {
                button: MouseButton::Left,
                state: KeyState::Pressed,
            },
            &mut ready,
        );
        coalescer.push(InputEvent::MouseMoveRel { dx: 4.0, dy: 1.0 }, &mut ready);
        coalescer.push(InputEvent::MouseMoveRel { dx: -1.0, dy: 3.0 }, &mut ready);
        coalescer.push(
            InputEvent::Scroll {
                source: ScrollSource::Trackpad,
                delta: ScrollDelta::Pixel { dx: 0.0, dy: -4.5 },
            },
            &mut ready,
        );
        coalescer.push(
            InputEvent::Scroll {
                source: ScrollSource::Trackpad,
                delta: ScrollDelta::Pixel { dx: 1.0, dy: -5.5 },
            },
            &mut ready,
        );
        // Different scroll source must NOT merge with Trackpad
        coalescer.push(
            InputEvent::Scroll {
                source: ScrollSource::MouseWheel,
                delta: ScrollDelta::Line { dx: 0.0, dy: 1.0 },
            },
            &mut ready,
        );

        assert!(ready.is_empty());
        let batch = coalescer.flush().unwrap();
        assert_eq!(
            batch,
            vec![
                InputEvent::MouseMoveRel { dx: 4.0, dy: -1.5 },
                InputEvent::MouseButton {
                    button: MouseButton::Left,
                    state: KeyState::Pressed,
                },
                InputEvent::MouseMoveRel { dx: 3.0, dy: 4.0 },
                InputEvent::Scroll {
                    source: ScrollSource::Trackpad,
                    delta: ScrollDelta::Pixel { dx: 1.0, dy: -10.0 },
                },
                InputEvent::Scroll {
                    source: ScrollSource::MouseWheel,
                    delta: ScrollDelta::Line { dx: 0.0, dy: 1.0 },
                },
            ]
        );
        assert_eq!(coalescer.stats().events_in, 8);
        assert_eq!(coalescer.stats().moves_coalesced, 2);
        assert_eq!(coalescer.stats().scrolls_coalesced, 1);
    }

    #[test]
    fn flushes_immediately_on_discrete_key_when_enabled() {
        let mut coalescer = InputCoalescer::new(CoalesceConfig::default());
        let mut ready = Vec::new();

        coalescer.push(InputEvent::MouseMoveRel { dx: 5.0, dy: 0.0 }, &mut ready);
        coalescer.push(InputEvent::MouseMoveRel { dx: 3.0, dy: 2.0 }, &mut ready);
        assert!(ready.is_empty());

        coalescer.push(
            InputEvent::Key {
                key: PhysicalKey::Code(KeyCode::KeyA),
                state: KeyState::Pressed,
            },
            &mut ready,
        );
        assert_eq!(ready.len(), 1);
        assert_eq!(
            ready[0],
            vec![
                InputEvent::MouseMoveRel { dx: 8.0, dy: 2.0 },
                InputEvent::Key {
                    key: PhysicalKey::Code(KeyCode::KeyA),
                    state: KeyState::Pressed,
                },
            ]
        );
        assert!(coalescer.is_empty());
    }

    #[test]
    fn elides_cancelled_zero_move_deltas() {
        let mut coalescer = InputCoalescer::new(CoalesceConfig::default());
        let mut ready = Vec::new();
        coalescer.push(InputEvent::MouseMoveRel { dx: 2.0, dy: -3.0 }, &mut ready);
        coalescer.push(InputEvent::MouseMoveRel { dx: -2.0, dy: 3.0 }, &mut ready);
        assert!(coalescer.flush().is_none());
    }

    #[test]
    fn preserves_zero_delta_scroll_phase_boundaries_for_inertia_and_browser_nav() {
        let mut coalescer = InputCoalescer::new(CoalesceConfig::default());
        let mut ready = Vec::new();

        // Zero-delta `Ended` (4) phase must flush immediately and never be elided.
        let ended = InputEvent::ScrollPhased {
            source: ScrollSource::Trackpad,
            delta: ScrollDelta::Pixel { dx: 0.0, dy: 0.0 },
            scroll_phase: 4,
            momentum_phase: 0,
        };
        coalescer.push(ended, &mut ready);
        assert_eq!(ready.len(), 1);
        assert_eq!(ready[0], vec![ended]);
    }
}
