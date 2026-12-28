//! Realistic 120Hz trackpad gesture trace corpus & wire/coalescer roundtrip regression suite.
//!
//! Simulates real capacitive trackpad dynamics that simple 3-frame unit tests miss:
//! - 120Hz (8ms) contact frame cadence with deterministic micro-jitter
//! - Staggered finger landings (`0 -> 1 -> 2 -> 3 -> 4 -> 5`) and lifts (`4 -> 3 -> 2 -> 1 -> 0`)
//! - Hardware finger ID array permutations mid-gesture (verifying ID sorting)
//! - Transient single-frame pressure dips during active multi-finger swipes
//! - Anti-false-positive discrimination (parallel scroll vs pinch/rotate, slow hold vs tap)
//! - Full `rimless-proto` wire serialization + `rimless-net` `InputCoalescer` preservation

use rimless_net::{CoalesceConfig, InputCoalescer};
use rimless_proto::{
    ControlFrame, GesturePhase, InputDatagram, InputEvent, SwipeAxis, SwipeDirection,
    TrackpadGesture,
};

fn all_canonical_gestures() -> Vec<TrackpadGesture> {
    vec![
        TrackpadGesture::DockSwipe {
            direction: SwipeDirection::Left,
        },
        TrackpadGesture::DockSwipe {
            direction: SwipeDirection::Right,
        },
        TrackpadGesture::DockSwipe {
            direction: SwipeDirection::Up,
        },
        TrackpadGesture::DockSwipe {
            direction: SwipeDirection::Down,
        },
        TrackpadGesture::DockSwipeProgress {
            axis: SwipeAxis::Horizontal,
            phase: GesturePhase::Began,
            delta: 0.12,
            progress: 0.12,
        },
        TrackpadGesture::DockSwipeProgress {
            axis: SwipeAxis::Horizontal,
            phase: GesturePhase::Changed,
            delta: 0.28,
            progress: 0.40,
        },
        TrackpadGesture::DockSwipeProgress {
            axis: SwipeAxis::Horizontal,
            phase: GesturePhase::Ended,
            delta: 0.25,
            progress: 0.65,
        },
        TrackpadGesture::DockSwipeProgress {
            axis: SwipeAxis::Vertical,
            phase: GesturePhase::Began,
            delta: 0.10,
            progress: 0.10,
        },
        TrackpadGesture::DockSwipeProgress {
            axis: SwipeAxis::Vertical,
            phase: GesturePhase::Changed,
            delta: 0.35,
            progress: 0.45,
        },
        TrackpadGesture::DockSwipeProgress {
            axis: SwipeAxis::Vertical,
            phase: GesturePhase::Ended,
            delta: 0.30,
            progress: 0.75,
        },
        TrackpadGesture::DockSwipeProgress {
            axis: SwipeAxis::Pinch,
            phase: GesturePhase::Began,
            delta: 0.12,
            progress: 0.12,
        },
        TrackpadGesture::DockSwipeProgress {
            axis: SwipeAxis::Pinch,
            phase: GesturePhase::Ended,
            delta: 0.35,
            progress: 0.65,
        },
        TrackpadGesture::Magnify { delta: 0.20 },
        TrackpadGesture::MagnifyPhased {
            phase: GesturePhase::Began,
            delta: 0.0,
        },
        TrackpadGesture::MagnifyPhased {
            phase: GesturePhase::Changed,
            delta: 0.18,
        },
        TrackpadGesture::MagnifyPhased {
            phase: GesturePhase::Ended,
            delta: 0.0,
        },
        TrackpadGesture::Rotate {
            phase: GesturePhase::Began,
            degrees: 0.0,
        },
        TrackpadGesture::Rotate {
            phase: GesturePhase::Changed,
            degrees: 14.5,
        },
        TrackpadGesture::Rotate {
            phase: GesturePhase::Ended,
            degrees: 0.0,
        },
        TrackpadGesture::SmartMagnify,
        TrackpadGesture::LookUp,
        TrackpadGesture::ShowDesktop,
        TrackpadGesture::Launchpad,
        TrackpadGesture::NotificationCenter,
    ]
}

#[test]
fn all_gesture_variants_survive_tcp_udp_wire_and_coalescer_in_exact_order() {
    let gestures = all_canonical_gestures();

    // 1. Reliable TCP ControlFrame::InputBatch roundtrip
    for (i, g) in gestures.iter().copied().enumerate() {
        let frame = ControlFrame::InputBatch(InputDatagram {
            seq: i as u64 + 1,
            events: vec![InputEvent::TrackpadGesture(g)],
        });
        let encoded = frame.encode().expect("encode ControlFrame::InputBatch");
        let decoded = ControlFrame::decode(&encoded).expect("decode ControlFrame::InputBatch");
        assert_eq!(decoded, frame);
    }

    // 2. UDP InputDatagram roundtrip
    let datagram = InputDatagram {
        seq: 42,
        events: gestures
            .iter()
            .copied()
            .map(InputEvent::TrackpadGesture)
            .collect(),
    };
    let encoded_dg = datagram.encode().expect("encode InputDatagram");
    let decoded_dg = InputDatagram::decode(&encoded_dg).expect("decode InputDatagram");
    assert_eq!(decoded_dg, datagram);

    // 3. Coalescer must preserve every single gesture phase without dropping or reordering
    let mut coalescer = InputCoalescer::new(CoalesceConfig::default());
    let mut ready = Vec::new();
    for g in &gestures {
        coalescer.push(InputEvent::TrackpadGesture(*g), &mut ready);
    }
    if let Some(batch) = coalescer.flush() {
        ready.push(batch);
    }
    let out: Vec<InputEvent> = ready.into_iter().flatten().collect();
    let expected: Vec<InputEvent> = gestures
        .into_iter()
        .map(InputEvent::TrackpadGesture)
        .collect();
    assert_eq!(out, expected);
}

#[cfg(target_os = "macos")]
mod macos_120hz_corpus {
    use rimless_driver::{MultitouchOutputMode, ThreeFingerSwipeEngine};
    use rimless_proto::{GesturePhase, SwipeAxis, SwipeDirection, TrackpadGesture};

    const FRAME_MS: u64 = 8; // 125Hz / ~120Hz Apple Force Touch trackpad cadence

    /// Deterministic sub-millimeter capacitive jitter (~+-0.0015 normalized units).
    fn jitter(step: usize, finger_id: i32) -> (f32, f32) {
        let h = ((step as u32)
            .wrapping_mul(2_654_435_761)
            .wrapping_add((finger_id as u32).wrapping_mul(224_682_251)))
            >> 16;
        let jx = ((h & 0xff) as f32 / 255.0 - 0.5) * 0.003;
        let jy = (((h >> 8) & 0xff) as f32 / 255.0 - 0.5) * 0.003;
        (jx, jy)
    }

    type ContactFrame = (u64, Vec<(i32, f32, f32)>);

    fn replay(
        mode: MultitouchOutputMode,
        three_finger_drag: bool,
        frames: &[ContactFrame],
    ) -> Vec<TrackpadGesture> {
        let mut eng = ThreeFingerSwipeEngine::new(mode).with_three_finger_drag(three_finger_drag);
        let mut out = Vec::new();
        for (ts, contacts) in frames {
            eng.feed_identified_contacts(contacts, *ts, &mut out);
        }
        out
    }

    #[test]
    fn realistic_120hz_vertical_swipes_emit_non_zero_began_smooth_changed_and_ended() {
        for (upward, expected_sign) in [(true, 1.0_f32), (false, -1.0_f32)] {
            let mut frames = Vec::new();
            let mut t = 1000u64;
            // Staggered 1 -> 2 -> 3 finger landing
            frames.push((t, vec![(10, 0.42, 0.50)]));
            t += FRAME_MS;
            frames.push((t, vec![(10, 0.42, 0.50), (11, 0.50, 0.52)]));
            t += FRAME_MS;

            // 18 frames (~144ms) of smooth vertical movement with jitter + 1-frame pressure dip
            for step in 0..18usize {
                let frac = step as f32 / 17.0;
                let dy = if upward { 0.28 * frac } else { -0.28 * frac };
                let mut contacts = vec![
                    (10, 0.42, 0.50 + dy),
                    (11, 0.50, 0.52 + dy),
                    (12, 0.58, 0.50 + dy),
                ];
                if step == 9 {
                    // Single-frame pressure dip: only 2 fingers touching
                    contacts.pop();
                }
                for c in &mut contacts {
                    let (jx, jy) = jitter(step, c.0);
                    c.1 += jx;
                    c.2 += jy;
                }
                frames.push((t, contacts));
                t += FRAME_MS;
            }
            // Staggered 3 -> 2 -> 1 -> 0 lift
            let end_y = if upward { 0.78 } else { 0.22 };
            frames.push((t, vec![(10, 0.42, end_y), (11, 0.50, end_y + 0.02)]));
            t += FRAME_MS;
            frames.push((t, vec![(11, 0.50, end_y + 0.02)]));
            t += FRAME_MS;
            frames.push((t, vec![]));

            let out = replay(MultitouchOutputMode::ContinuousDockSwipe, false, &frames);
            assert!(
                out.len() >= 4,
                "expected Began + multiple Changed + Ended, got {out:?}"
            );
            // Critical macOS 26 Dock invariant: Began MUST carry non-zero progress with right sign!
            assert!(
                matches!(
                    out[0],
                    TrackpadGesture::DockSwipeProgress {
                        axis: SwipeAxis::Vertical,
                        phase: GesturePhase::Began,
                        progress,
                        ..
                    } if progress * expected_sign > 0.01
                ),
                "bad Began frame: {:?}",
                out[0]
            );
            assert!(
                out[1..out.len() - 1].iter().all(|g| matches!(
                    g,
                    TrackpadGesture::DockSwipeProgress {
                        axis: SwipeAxis::Vertical,
                        phase: GesturePhase::Changed,
                        progress,
                        ..
                    } if *progress * expected_sign > 0.0
                )),
                "unexpected mid-gesture frames: {out:?}"
            );
            assert!(
                matches!(
                    out.last(),
                    Some(TrackpadGesture::DockSwipeProgress {
                        axis: SwipeAxis::Vertical,
                        phase: GesturePhase::Ended,
                        progress,
                        ..
                    }) if *progress * expected_sign > 0.25
                ),
                "bad Ended frame: {:?}",
                out.last()
            );
        }
    }

    #[test]
    fn realistic_120hz_staggered_five_finger_spread_and_pinch_for_show_desktop_and_launchpad() {
        for (spread, expected_sign, expected_discrete) in [
            (true, 1.0_f32, TrackpadGesture::ShowDesktop),
            (false, -1.0_f32, TrackpadGesture::Launchpad),
        ] {
            let mut frames = Vec::new();
            let mut t = 2000u64;
            let base_angles = [0.0_f32, 1.25, 2.5, 3.8, 5.1];
            let r_start = if spread { 0.09_f32 } else { 0.24_f32 };
            let r_end = if spread { 0.24_f32 } else { 0.08_f32 };

            let make_ring = |count: usize, r: f32, step: usize| -> Vec<(i32, f32, f32)> {
                (0..count)
                    .map(|i| {
                        let id = 20 + i as i32;
                        let (jx, jy) = jitter(step, id);
                        (
                            id,
                            0.50 + r * base_angles[i].cos() + jx,
                            0.50 + r * base_angles[i].sin() + jy,
                        )
                    })
                    .collect()
            };

            // Staggered 2 -> 3 -> 4 -> 5 landing (real thumb + 4 fingers)
            for n in [2usize, 3, 4, 5] {
                frames.push((t, make_ring(n, r_start, n)));
                t += FRAME_MS;
            }
            for step in 0..16usize {
                let frac = step as f32 / 15.0;
                let r = r_start + (r_end - r_start) * frac;
                frames.push((t, make_ring(5, r, step + 10)));
                t += FRAME_MS;
            }
            // Staggered lift 4 -> 2 -> 0
            frames.push((t, make_ring(4, r_end, 40)));
            t += FRAME_MS;
            frames.push((t, make_ring(2, r_end, 41)));
            t += FRAME_MS;
            frames.push((t, vec![]));

            let cont = replay(MultitouchOutputMode::ContinuousDockSwipe, false, &frames);
            assert!(
                matches!(
                    cont.first(),
                    Some(TrackpadGesture::DockSwipeProgress {
                        axis: SwipeAxis::Pinch,
                        phase: GesturePhase::Began,
                        progress,
                        ..
                    }) if *progress * expected_sign > 0.01
                ),
                "spread={spread} bad Began: {cont:?}"
            );
            assert!(
                matches!(
                    cont.last(),
                    Some(TrackpadGesture::DockSwipeProgress {
                        axis: SwipeAxis::Pinch,
                        phase: GesturePhase::Ended,
                        progress,
                        ..
                    }) if *progress * expected_sign > 0.25
                ),
                "spread={spread} bad Ended: {cont:?}"
            );

            let disc = replay(MultitouchOutputMode::DiscreteShortcut, false, &frames);
            assert_eq!(disc, vec![expected_discrete]);
        }
    }

    #[test]
    fn realistic_120hz_two_finger_rotation_survives_shuffled_hardware_finger_ids() {
        let mut frames = Vec::new();
        let mut t = 3000u64;
        let r = 0.14_f32;
        for step in 0..24usize {
            let deg = step as f32 * 2.0; // 0 -> 46 deg CCW
            let rad = deg.to_radians();
            let dx = r * rad.cos();
            let dy = r * rad.sin();
            let (jx0, jy0) = jitter(step, 7);
            let (jx1, jy1) = jitter(step, 9);
            let c0 = (7, 0.50 - dx + jx0, 0.50 - dy + jy0);
            let c1 = (9, 0.50 + dx + jx1, 0.50 + dy + jy1);
            // Alternate array order every frame to mimic MultitouchSupport unordered contact arrays!
            let contacts = if step % 2 == 0 {
                vec![c0, c1]
            } else {
                vec![c1, c0]
            };
            frames.push((t, contacts));
            t += FRAME_MS;
        }
        frames.push((t, vec![]));

        let out = replay(MultitouchOutputMode::ContinuousDockSwipe, false, &frames);
        assert!(matches!(
            out.first(),
            Some(TrackpadGesture::Rotate {
                phase: GesturePhase::Began,
                ..
            })
        ));
        assert!(matches!(
            out.last(),
            Some(TrackpadGesture::Rotate {
                phase: GesturePhase::Ended,
                ..
            })
        ));
        let changed_deltas: Vec<f32> = out
            .iter()
            .filter_map(|g| match *g {
                TrackpadGesture::Rotate {
                    phase: GesturePhase::Changed,
                    degrees,
                } => Some(degrees),
                _ => None,
            })
            .collect();
        assert!(
            changed_deltas.len() >= 4,
            "expected smooth rotation frames, got {out:?}"
        );
        // Every incremental step must stay strictly positive (no +-180 deg sign flip!).
        assert!(
            changed_deltas.iter().all(|&d| d > 0.0 && d < 30.0),
            "rotation suffered jump/flip: {changed_deltas:?}"
        );
    }

    #[test]
    fn realistic_120hz_staggered_taps_and_slow_press_rejection() {
        // 1. Two-finger double-tap with realistic staggered 0->1->2->1->0 twice
        let mut frames = Vec::new();
        let mut t = 4000u64;
        for tap_idx in 0..2 {
            frames.push((t, vec![(1, 0.44, 0.50)]));
            t += FRAME_MS;
            for s in 0..5 {
                let (jx, jy) = jitter(s + tap_idx * 10, 1);
                frames.push((t, vec![(1, 0.44 + jx, 0.50 + jy), (2, 0.56, 0.50)]));
                t += FRAME_MS;
            }
            frames.push((t, vec![(2, 0.56, 0.50)]));
            t += FRAME_MS;
            frames.push((t, vec![]));
            t += 90; // gap between taps
        }
        assert_eq!(
            replay(MultitouchOutputMode::ContinuousDockSwipe, false, &frames),
            vec![TrackpadGesture::SmartMagnify]
        );

        // 2. Three-finger single-tap with staggered 0->1->2->3->2->1->0
        let mut f3 = Vec::new();
        t = 5000;
        f3.push((t, vec![(1, 0.40, 0.50)]));
        t += FRAME_MS;
        f3.push((t, vec![(1, 0.40, 0.50), (2, 0.50, 0.52)]));
        t += FRAME_MS;
        for s in 0..6 {
            let (jx, jy) = jitter(s, 3);
            f3.push((
                t,
                vec![(1, 0.40 + jx, 0.50 + jy), (2, 0.50, 0.52), (3, 0.60, 0.50)],
            ));
            t += FRAME_MS;
        }
        f3.push((t, vec![(1, 0.40, 0.50), (2, 0.50, 0.52)]));
        t += FRAME_MS;
        f3.push((t, vec![(2, 0.50, 0.52)]));
        t += FRAME_MS;
        f3.push((t, vec![]));
        assert_eq!(
            replay(MultitouchOutputMode::ContinuousDockSwipe, false, &f3),
            vec![TrackpadGesture::LookUp]
        );

        // 3. Slow 3-finger rest (>350ms) MUST NOT trigger LookUp
        let slow = vec![
            (6000, vec![(1, 0.4, 0.5), (2, 0.5, 0.5), (3, 0.6, 0.5)]),
            (6400, vec![(1, 0.4, 0.5), (2, 0.5, 0.5), (3, 0.6, 0.5)]),
            (6420, vec![]),
        ];
        assert!(replay(MultitouchOutputMode::ContinuousDockSwipe, false, &slow).is_empty());
    }

    #[test]
    fn realistic_120hz_right_edge_notification_center_and_aborted_swipe_cancellation() {
        // Right-edge staggered bezel entry (`1 -> 2` fingers) triggers Notification Center cleanly
        // with compact native-feel travel (~0.055 total).
        let mut edge = Vec::new();
        let mut t = 7000u64;
        edge.push((t, vec![(2, 0.94, 0.52)]));
        t += FRAME_MS;
        for step in 0..8usize {
            let dx = -(step as f32) * 0.010;
            edge.push((t, vec![(1, 0.78 + dx, 0.48), (2, 0.92 + dx, 0.52)]));
            t += FRAME_MS;
        }
        edge.push((t, vec![]));
        assert_eq!(
            replay(MultitouchOutputMode::ContinuousDockSwipe, false, &edge),
            vec![TrackpadGesture::NotificationCenter]
        );

        // Fast light 3-finger flick (~0.044 travel in 40ms, vel ~1.1/s) MUST commit (Ended)!
        let mut flick = Vec::new();
        t = 7500;
        for step in 0..6usize {
            let dx = (step as f32) * 0.0088;
            flick.push((
                t,
                vec![
                    (1, 0.40 + dx, 0.50),
                    (2, 0.50 + dx, 0.50),
                    (3, 0.60 + dx, 0.50),
                ],
            ));
            t += FRAME_MS;
        }
        flick.push((t, vec![]));
        let flick_out = replay(MultitouchOutputMode::ContinuousDockSwipe, false, &flick);
        assert!(
            matches!(
                flick_out.last(),
                Some(TrackpadGesture::DockSwipeProgress {
                    axis: SwipeAxis::Horizontal,
                    phase: GesturePhase::Ended,
                    ..
                })
            ),
            "fast light flick should commit Ended, got {flick_out:?}"
        );

        // Slow hesitating short 3-finger nudge (~0.032 travel, paused before lift) must emit Cancelled
        let mut short = Vec::new();
        t = 8000;
        for step in 0..6usize {
            let dx = (step as f32) * 0.0064;
            short.push((
                t,
                vec![
                    (1, 0.40 + dx, 0.50),
                    (2, 0.50 + dx, 0.50),
                    (3, 0.60 + dx, 0.50),
                ],
            ));
            t += 25; // slow drag (~0.25/s)
        }
        // Brief pause before lifting -> zero release velocity
        short.push((
            t + 40,
            vec![(1, 0.432, 0.50), (2, 0.532, 0.50), (3, 0.632, 0.50)],
        ));
        short.push((t + 55, vec![]));
        let out = replay(MultitouchOutputMode::ContinuousDockSwipe, false, &short);
        assert!(matches!(
            out.first(),
            Some(TrackpadGesture::DockSwipeProgress {
                axis: SwipeAxis::Horizontal,
                phase: GesturePhase::Began,
                ..
            })
        ));
        assert!(matches!(
            out.last(),
            Some(TrackpadGesture::DockSwipeProgress {
                axis: SwipeAxis::Horizontal,
                phase: GesturePhase::Cancelled,
                ..
            })
        ));

        // 3-finger drag enabled: 3-finger swipe ignored, 4-finger swipe works
        let mut four = Vec::new();
        t = 9000;
        for step in 0..14usize {
            let dx = (step as f32) * 0.018;
            four.push((
                t,
                vec![
                    (1, 0.30 + dx, 0.50),
                    (2, 0.38 + dx, 0.50),
                    (3, 0.46 + dx, 0.50),
                    (4, 0.54 + dx, 0.50),
                ],
            ));
            t += FRAME_MS;
        }
        four.push((t, vec![]));
        assert_eq!(
            replay(MultitouchOutputMode::DiscreteShortcut, true, &four),
            vec![TrackpadGesture::DockSwipe {
                direction: SwipeDirection::Right
            }]
        );
    }
}
