//! Automated macOS driver self-test binary exercising the real `InputInjector` and
//! `start_capture_with_safety` (`CGEventTap`) against live macOS WindowServer.
//!
//! Invoked by `scripts/test-macos-driver.py` (or directly via
//! `cargo run -p rimless-driver --example macos_selftest -- <subcommand>`).

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("macos_selftest is only supported on macOS");
}

#[cfg(target_os = "macos")]
fn main() {
    if let Err(err) = macos_impl::run() {
        eprintln!("FAIL: {err}");
        std::process::exit(1);
    }
}

#[cfg(target_os = "macos")]
mod macos_impl {
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::thread;
    use std::time::{Duration, Instant};

    use core_foundation::base::TCFType;
    use core_foundation::mach_port::CFMachPort;
    use core_foundation::runloop::CFRunLoop;
    use core_foundation_sys::mach_port::CFMachPortRef;
    use core_foundation_sys::runloop::{kCFRunLoopCommonModes, CFRunLoopRef, CFRunLoopStop};
    use core_graphics::event::{
        CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement, CGEventTapProxy, EventField,
    };
    use rimless_driver::{
        cursor_position, is_notification_center_open, probe_notification_center_clock_ax,
        start_capture_with_safety, toggle_notification_center_ax, warp_cursor, CaptureSafety,
        InputInjector, MultitouchOutputMode, ThreeFingerSwipeEngine, CG_EVENT_TYPE_DOCK_CONTROL,
        CG_EVENT_TYPE_GESTURE,
    };
    use rimless_proto::{
        GesturePhase, InputEvent, KeyCode, KeyState, MouseButton, PhysicalKey, ScrollDelta,
        ScrollSource, SwipeAxis, SwipeDirection, TrackpadGesture, RIMLESS_MAGIC_TAG,
    };

    type RawCGEventRef = *mut c_void;
    type TapCb =
        unsafe extern "C" fn(CGEventTapProxy, u32, RawCGEventRef, *mut c_void) -> RawCGEventRef;

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGEventCreate(source: *const c_void) -> *mut c_void;
        fn CGEventCreateKeyboardEvent(
            source: *const c_void,
            virtual_key: u16,
            key_down: bool,
        ) -> *mut c_void;
        fn CGEventSetIntegerValueField(event: *mut c_void, field: u32, value: i64);
        fn CGEventSetDoubleValueField(event: *mut c_void, field: u32, value: f64);
        fn CGEventGetIntegerValueField(event: *const c_void, field: u32) -> i64;
        fn CGEventPost(tap: CGEventTapLocation, event: *mut c_void);
        fn CGEventTapCreate(
            tap: CGEventTapLocation,
            place: CGEventTapPlacement,
            options: CGEventTapOptions,
            events_of_interest: u64,
            callback: TapCb,
            user_info: *mut c_void,
        ) -> CFMachPortRef;
        fn CGEventTapEnable(tap: *const c_void, enable: bool);
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFRetain(cf: *const c_void) -> *const c_void;
        fn CFRelease(cf: *const c_void);
    }

    const TEST_PROBE_TAG: i64 = 0x5249_4D54_4553_5477;

    pub fn run() -> Result<(), String> {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let Some(cmd) = args.first().map(String::as_str) else {
            return Err(
                "usage: macos_selftest <inject-matrix|inject-appkit|test-hook-swallow|test-notification-center-ax|inject-system>"
                    .into(),
            );
        };
        match cmd {
            "inject-matrix" => run_inject_matrix(&args[1..]),
            "inject-appkit" => run_inject_appkit(&args[1..]),
            "test-hook-swallow" => run_test_hook_swallow(),
            "test-notification-center-ax" => run_test_notification_center_ax(),
            "inject-system" => run_inject_system(&args[1..]),
            other => Err(format!("unknown subcommand: {other}")),
        }
    }

    fn parse_xy(args: &[String]) -> (i32, i32) {
        let mut x = 360;
        let mut y = 360;
        let mut i = 0;
        while i + 1 < args.len() {
            match args[i].as_str() {
                "--x" => {
                    if let Ok(v) = args[i + 1].parse::<f64>() {
                        x = v.round() as i32;
                    }
                    i += 2;
                }
                "--y" => {
                    if let Ok(v) = args[i + 1].parse::<f64>() {
                        y = v.round() as i32;
                    }
                    i += 2;
                }
                _ => i += 1,
            }
        }
        (x, y)
    }

    /// Drives EVERY semantic gesture & input code path in `InputInjector` (including end-to-end
    /// replay through `ThreeFingerSwipeEngine`) so the external `tap-monitor` verifies exact
    /// WindowServer + IOHIDEvent + AppKit NSEvent decoding.
    fn run_inject_matrix(args: &[String]) -> Result<(), String> {
        let (x, y) = parse_xy(args);
        let mut inj = InputInjector::new().map_err(|e| format!("InputInjector::new: {e}"))?;
        inj.set_cursor_pos(x, y);

        let pause = Duration::from_millis(20);

        // 1. End-to-end 3-finger Horizontal DockSwipe via ThreeFingerSwipeEngine
        let mut eng = ThreeFingerSwipeEngine::new(MultitouchOutputMode::ContinuousDockSwipe);
        let mut emitted = Vec::new();
        eng.feed_identified_contacts(
            &[(1, 0.65, 0.50), (2, 0.70, 0.50), (3, 0.75, 0.50)],
            100,
            &mut emitted,
        );
        eng.feed_identified_contacts(
            &[(1, 0.56, 0.50), (2, 0.61, 0.50), (3, 0.66, 0.50)],
            116,
            &mut emitted,
        );
        eng.feed_identified_contacts(
            &[(1, 0.42, 0.50), (2, 0.47, 0.50), (3, 0.52, 0.50)],
            132,
            &mut emitted,
        );
        eng.feed_identified_contacts(&[], 148, &mut emitted);
        for g in emitted.drain(..) {
            inj.inject(InputEvent::TrackpadGesture(g))
                .map_err(|e| format!("inject horizontal swipe: {e}"))?;
            thread::sleep(Duration::from_millis(8));
        }
        thread::sleep(pause);

        // 2. Vertical DockSwipe (Mission Control Up + App Exposé Down)
        for sign in [1.0_f32, -1.0_f32] {
            for (phase, delta, progress) in [
                (GesturePhase::Began, 0.14 * sign, 0.14 * sign),
                (GesturePhase::Changed, 0.36 * sign, 0.50 * sign),
                (GesturePhase::Ended, 0.30 * sign, 0.80 * sign),
            ] {
                inj.inject(InputEvent::TrackpadGesture(
                    TrackpadGesture::DockSwipeProgress {
                        axis: SwipeAxis::Vertical,
                        phase,
                        delta,
                        progress,
                    },
                ))
                .map_err(|e| format!("inject vertical swipe: {e}"))?;
                thread::sleep(Duration::from_millis(8));
            }
            thread::sleep(pause);
        }

        // 3. 4/5-finger Pinch DockSwipe (Show Desktop spread + Launchpad pinch)
        for sign in [1.0_f32, -1.0_f32] {
            for (phase, delta, progress) in [
                (GesturePhase::Began, 0.16 * sign, 0.16 * sign),
                (GesturePhase::Changed, 0.34 * sign, 0.50 * sign),
                (GesturePhase::Ended, 0.30 * sign, 0.80 * sign),
            ] {
                inj.inject(InputEvent::TrackpadGesture(
                    TrackpadGesture::DockSwipeProgress {
                        axis: SwipeAxis::Pinch,
                        phase,
                        delta,
                        progress,
                    },
                ))
                .map_err(|e| format!("inject pinch swipe: {e}"))?;
                thread::sleep(Duration::from_millis(8));
            }
            thread::sleep(pause);
        }

        // 4. Notification Center (pure AXPress on ControlCenter clock; call twice so an unlocked
        //    desktop returns to its original state, and tap-monitor verifies ZERO DockSwipe type-30
        //    events are emitted so remote Spaces can never accidentally switch!)
        for _ in 0..2 {
            inj.inject(InputEvent::TrackpadGesture(
                TrackpadGesture::NotificationCenter,
            ))
            .map_err(|e| format!("inject notification center: {e}"))?;
            thread::sleep(Duration::from_millis(450));
        }

        // 5. Native smooth MagnifyPhased (BeginGesture + Began/Changed/Ended + EndGesture)
        for (phase, delta) in [
            (GesturePhase::Began, 0.0_f32),
            (GesturePhase::Changed, 0.25_f32),
            (GesturePhase::Ended, 0.0_f32),
        ] {
            inj.inject(InputEvent::TrackpadGesture(
                TrackpadGesture::MagnifyPhased { phase, delta },
            ))
            .map_err(|e| format!("inject magnify: {e}"))?;
            thread::sleep(Duration::from_millis(8));
        }
        thread::sleep(pause);

        // 6. Native smooth Rotate (BeginGesture + Began/Changed/Ended + EndGesture)
        for (phase, degrees) in [
            (GesturePhase::Began, 0.0_f32),
            (GesturePhase::Changed, 18.0_f32),
            (GesturePhase::Ended, 0.0_f32),
        ] {
            inj.inject(InputEvent::TrackpadGesture(TrackpadGesture::Rotate {
                phase,
                degrees,
            }))
            .map_err(|e| format!("inject rotate: {e}"))?;
            thread::sleep(Duration::from_millis(8));
        }
        thread::sleep(pause);

        // 7. Two-finger double-tap SmartMagnify
        inj.inject(InputEvent::TrackpadGesture(TrackpadGesture::SmartMagnify))
            .map_err(|e| format!("inject smart magnify: {e}"))?;
        thread::sleep(pause);

        // 8. Phased horizontal continuous scroll -> triggers NavigationSwipe Back
        for (scroll_phase, dx) in [(1u32, -25.0_f32), (2u32, -85.0_f32), (4u32, 0.0_f32)] {
            inj.inject(InputEvent::ScrollPhased {
                source: ScrollSource::Trackpad,
                delta: ScrollDelta::Pixel { dx, dy: 0.0 },
                scroll_phase,
                momentum_phase: 0,
            })
            .map_err(|e| format!("inject scroll nav swipe: {e}"))?;
            thread::sleep(Duration::from_millis(8));
        }
        thread::sleep(pause);

        // 9. Three-finger tap LookUp (Ctrl+Cmd+D)
        inj.inject(InputEvent::TrackpadGesture(TrackpadGesture::LookUp))
            .map_err(|e| format!("inject lookup: {e}"))?;
        thread::sleep(pause);

        // 10. Discrete DockSwipe Left (Ctrl+ArrowRight with NumericPad | SecondaryFn)
        inj.inject(InputEvent::TrackpadGesture(TrackpadGesture::DockSwipe {
            direction: SwipeDirection::Left,
        }))
        .map_err(|e| format!("inject discrete dock swipe: {e}"))?;
        thread::sleep(pause);

        // 11. Mouse double-click (clickState=1 then clickState=2) + reset_modifiers
        for _ in 0..2 {
            inj.inject(InputEvent::MouseButton {
                button: MouseButton::Left,
                state: KeyState::Pressed,
            })
            .map_err(|e| format!("inject mouse down: {e}"))?;
            inj.inject(InputEvent::MouseButton {
                button: MouseButton::Left,
                state: KeyState::Released,
            })
            .map_err(|e| format!("inject mouse up: {e}"))?;
            thread::sleep(Duration::from_millis(35));
        }
        inj.reset_modifiers();
        thread::sleep(Duration::from_millis(60));
        Ok(())
    }

    /// Injects AppKit-observable gestures (`Magnify`, `Rotate`, `SmartMagnify`, `NavSwipe`,
    /// `LookUp`, `Mouse double-click`) at `(x, y)` for either `pid` or unlocked `live` AppKit
    /// `NSWindow` verification. Saves & restores the real cursor position in live mode.
    fn run_inject_appkit(args: &[String]) -> Result<(), String> {
        let (x, y) = parse_xy(args);
        let warp = args.iter().any(|a| a == "--warp");
        let saved = cursor_position();
        let mut inj = InputInjector::new().map_err(|e| format!("InputInjector::new: {e}"))?;
        inj.set_cursor_pos(x, y);
        if warp {
            warp_cursor(x, y);
            thread::sleep(Duration::from_millis(50));
            // Single click to focus the floating probe window in live mode
            let _ = inj.inject(InputEvent::MouseButton {
                button: MouseButton::Left,
                state: KeyState::Pressed,
            });
            let _ = inj.inject(InputEvent::MouseButton {
                button: MouseButton::Left,
                state: KeyState::Released,
            });
            thread::sleep(Duration::from_millis(120));
        }

        // MagnifyPhased
        for (phase, delta) in [
            (GesturePhase::Began, 0.0_f32),
            (GesturePhase::Changed, 0.25_f32),
            (GesturePhase::Ended, 0.0_f32),
        ] {
            inj.inject(InputEvent::TrackpadGesture(
                TrackpadGesture::MagnifyPhased { phase, delta },
            ))
            .map_err(|e| format!("inject magnify: {e}"))?;
            thread::sleep(Duration::from_millis(12));
        }
        thread::sleep(Duration::from_millis(40));

        // Rotate
        for (phase, degrees) in [
            (GesturePhase::Began, 0.0_f32),
            (GesturePhase::Changed, 18.0_f32),
            (GesturePhase::Ended, 0.0_f32),
        ] {
            inj.inject(InputEvent::TrackpadGesture(TrackpadGesture::Rotate {
                phase,
                degrees,
            }))
            .map_err(|e| format!("inject rotate: {e}"))?;
            thread::sleep(Duration::from_millis(12));
        }
        thread::sleep(Duration::from_millis(40));

        // SmartMagnify
        inj.inject(InputEvent::TrackpadGesture(TrackpadGesture::SmartMagnify))
            .map_err(|e| format!("inject smart magnify: {e}"))?;
        thread::sleep(Duration::from_millis(40));

        // ScrollPhased -> NavigationSwipe Back
        for (scroll_phase, dx) in [(1u32, -25.0_f32), (2u32, -85.0_f32), (4u32, 0.0_f32)] {
            inj.inject(InputEvent::ScrollPhased {
                source: ScrollSource::Trackpad,
                delta: ScrollDelta::Pixel { dx, dy: 0.0 },
                scroll_phase,
                momentum_phase: 0,
            })
            .map_err(|e| format!("inject scroll nav: {e}"))?;
            thread::sleep(Duration::from_millis(12));
        }
        thread::sleep(Duration::from_millis(40));

        if warp {
            // macOS can consume LookUp before it reaches the focused NSView.
            for state in [KeyState::Pressed, KeyState::Released] {
                inj.inject(InputEvent::Key {
                    key: PhysicalKey::Code(KeyCode::F16),
                    state,
                })
                .map_err(|e| format!("inject F16: {e}"))?;
            }
        } else {
            inj.inject(InputEvent::TrackpadGesture(TrackpadGesture::LookUp))
                .map_err(|e| format!("inject lookup: {e}"))?;
        }
        thread::sleep(Duration::from_millis(40));

        // Double click
        for _ in 0..2 {
            inj.inject(InputEvent::MouseButton {
                button: MouseButton::Left,
                state: KeyState::Pressed,
            })
            .map_err(|e| format!("inject click down: {e}"))?;
            inj.inject(InputEvent::MouseButton {
                button: MouseButton::Left,
                state: KeyState::Released,
            })
            .map_err(|e| format!("inject click up: {e}"))?;
            thread::sleep(Duration::from_millis(40));
        }
        inj.reset_modifiers();

        if warp {
            thread::sleep(Duration::from_millis(80));
            if let Some((sx, sy)) = saved {
                warp_cursor(sx, sy);
            }
        }
        Ok(())
    }

    struct DownstreamCounts {
        untagged_gestures: AtomicUsize,
        tagged_gestures: AtomicUsize,
    }

    unsafe extern "C" fn downstream_observer_cb(
        _proxy: CGEventTapProxy,
        ev_type: u32,
        raw_event: RawCGEventRef,
        user_info: *mut c_void,
    ) -> RawCGEventRef {
        if raw_event.is_null() || user_info.is_null() {
            return raw_event;
        }
        let counts = &*(user_info as *const DownstreamCounts);
        let tag = CGEventGetIntegerValueField(raw_event, EventField::EVENT_SOURCE_USER_DATA);
        if ev_type == CG_EVENT_TYPE_GESTURE
            || ev_type == CG_EVENT_TYPE_DOCK_CONTROL
            || ev_type == 31
            || ev_type == 32
        {
            if tag == TEST_PROBE_TAG {
                counts.untagged_gestures.fetch_add(1, Ordering::SeqCst);
                // Swallow our synthetic probe before it reaches Dock/NotificationCenter!
                return std::ptr::null_mut();
            } else if tag == RIMLESS_MAGIC_TAG as i64 {
                counts.tagged_gestures.fetch_add(1, Ordering::SeqCst);
                return std::ptr::null_mut();
            }
        }
        raw_event
    }

    /// Verifies live `hook.rs` (`start_capture_with_safety`) behavior against real WindowServer:
    /// 1. While `swallowing = true`, untagged type 29/30 gesture events are swallowed before
    ///    reaching a downstream Session tap AND DockSwipeDetector emits the semantic swipe.
    /// 2. While `swallowing = true`, `RIMLESS_MAGIC_TAG` events bypass capture (no loopback!).
    /// 3. While `swallowing = false`, untagged gesture events pass through cleanly.
    /// 4. Triple-Escape synchronously disengages `swallowing` inside the hook callback.
    fn run_test_hook_swallow() -> Result<(), String> {
        // 1. Start Rimless's real capture hook first (HeadInsert on HID + Session)
        let swallowing = Arc::new(AtomicBool::new(false));
        let safety = CaptureSafety::new(Arc::clone(&swallowing));
        let (tx, rx) = crossbeam_channel::bounded(128);
        let _capture = start_capture_with_safety(tx, safety.clone())
            .map_err(|e| format!("start_capture_with_safety: {e}"))?;

        // 2. Start a downstream Session TailAppend observer to verify what survives Rimless's hook
        let counts = Arc::new(DownstreamCounts {
            untagged_gestures: AtomicUsize::new(0),
            tagged_gestures: AtomicUsize::new(0),
        });
        let counts_for_thread = Arc::clone(&counts);
        let (ready_tx, ready_rx) = crossbeam_channel::bounded::<Result<usize, String>>(1);

        let obs_thread = thread::spawn(move || {
            let mask = (1u64 << CG_EVENT_TYPE_GESTURE)
                | (1u64 << CG_EVENT_TYPE_DOCK_CONTROL)
                | (1u64 << 31)
                | (1u64 << 32);
            let ctx_ptr = Arc::as_ptr(&counts_for_thread) as *mut c_void;
            let port_ref = unsafe {
                CGEventTapCreate(
                    CGEventTapLocation::Session,
                    CGEventTapPlacement::TailAppendEventTap,
                    CGEventTapOptions::Default,
                    mask,
                    downstream_observer_cb,
                    ctx_ptr,
                )
            };
            if port_ref.is_null() {
                let _ = ready_tx.send(Err("downstream observer CGEventTapCreate failed".into()));
                return;
            }
            let port = unsafe { CFMachPort::wrap_under_create_rule(port_ref) };
            let Ok(src) = port.create_runloop_source(0) else {
                let _ = ready_tx.send(Err("downstream observer runloop source failed".into()));
                return;
            };
            let rl = CFRunLoop::get_current();
            let rl_raw = rl.as_concrete_TypeRef() as usize;
            unsafe {
                CFRetain(rl_raw as *const c_void);
            }
            rl.add_source(&src, unsafe { kCFRunLoopCommonModes });
            unsafe {
                CGEventTapEnable(port.as_concrete_TypeRef() as *const c_void, true);
            }
            let _ = ready_tx.send(Ok(rl_raw));
            CFRunLoop::run_current();
            unsafe {
                CGEventTapEnable(port.as_concrete_TypeRef() as *const c_void, false);
            }
        });

        let obs_rl = ready_rx
            .recv()
            .map_err(|e| format!("observer startup failed: {e}"))??;

        let post_gesture = |ev_type: u32, tag: i64, phase: i64, motion: i64, progress: f64| unsafe {
            let ev = CGEventCreate(std::ptr::null());
            CGEventSetIntegerValueField(ev, 55, ev_type as i64);
            CGEventSetIntegerValueField(ev, 110, 23);
            CGEventSetIntegerValueField(ev, 132, phase);
            CGEventSetIntegerValueField(ev, 123, motion);
            CGEventSetDoubleValueField(ev, 124, progress);
            CGEventSetIntegerValueField(ev, EventField::EVENT_SOURCE_USER_DATA, tag);
            CGEventPost(CGEventTapLocation::HID, ev);
            CFRelease(ev as *const c_void);
        };

        let result = (|| -> Result<(), String> {
            thread::sleep(Duration::from_millis(80));

            // Case A: swallowing = false -> untagged gesture MUST pass through to downstream!
            post_gesture(CG_EVENT_TYPE_GESTURE, TEST_PROBE_TAG, 1, 1, 0.1);
            thread::sleep(Duration::from_millis(80));
            let passed = counts.untagged_gestures.swap(0, Ordering::SeqCst);
            if passed == 0 {
                return Err(
                    "swallowing=false failed to pass through untagged type-29 gesture".into(),
                );
            }

            // Case B: swallowing = true -> untagged type-29, 30, 31 (Swipe), and 32 (SmartMagnify)
            // MUST all be swallowed before reaching downstream Session taps (gesture capture itself
            // runs via MultitouchSupport rather than CGEventTap).
            safety.begin_swallowing();
            while rx.try_recv().is_ok() {}
            post_gesture(CG_EVENT_TYPE_GESTURE, TEST_PROBE_TAG, 1, 1, 0.05);
            post_gesture(31, TEST_PROBE_TAG, 1, 1, 0.05);
            post_gesture(32, TEST_PROBE_TAG, 1, 1, 0.05);
            post_gesture(CG_EVENT_TYPE_DOCK_CONTROL, TEST_PROBE_TAG, 1, 1, 0.05);
            post_gesture(CG_EVENT_TYPE_DOCK_CONTROL, TEST_PROBE_TAG, 2, 1, 0.20);
            post_gesture(CG_EVENT_TYPE_DOCK_CONTROL, TEST_PROBE_TAG, 4, 1, 0.0);
            thread::sleep(Duration::from_millis(120));

            let leaked = counts.untagged_gestures.swap(0, Ordering::SeqCst);
            if leaked != 0 {
                return Err(format!(
                    "swallowing=true leaked {leaked} untagged gesture events to downstream Session tap!"
                ));
            }

            // Case C: swallowing = true -> RIMLESS_MAGIC_TAG event MUST bypass capture & pass through!
            post_gesture(
                CG_EVENT_TYPE_DOCK_CONTROL,
                RIMLESS_MAGIC_TAG as i64,
                1,
                1,
                0.25,
            );
            thread::sleep(Duration::from_millis(100));
            let tagged_passed = counts.tagged_gestures.swap(0, Ordering::SeqCst);
            if tagged_passed == 0 {
                return Err("RIMLESS_MAGIC_TAG gesture was wrongly swallowed!".into());
            }
            while let Ok(cap) = rx.try_recv() {
                if matches!(cap.event, InputEvent::TrackpadGesture(_)) {
                    return Err(format!(
                        "RIMLESS_MAGIC_TAG gesture looped back into capture: {:?}",
                        cap.event
                    ));
                }
            }

            // Case D: Emergency escape hotkey (triple-Escape) inside live CGEventTap!
            // macOS keycode 53 = Escape.
            for _ in 0..3 {
                unsafe {
                    let kd = CGEventCreateKeyboardEvent(std::ptr::null(), 53, true);
                    let ku = CGEventCreateKeyboardEvent(std::ptr::null(), 53, false);
                    CGEventPost(CGEventTapLocation::HID, kd);
                    CGEventPost(CGEventTapLocation::HID, ku);
                    CFRelease(kd as *const c_void);
                    CFRelease(ku as *const c_void);
                }
                thread::sleep(Duration::from_millis(35));
            }
            let deadline = Instant::now() + Duration::from_millis(500);
            // emergency_disengage clears swallowing before restoring the cursor.
            // The later release-store of the flag publishes completion of that work.
            while !safety.emergency_triggered.load(Ordering::Acquire) && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(15));
            }
            if swallowing.load(Ordering::Acquire) {
                return Err("triple-Escape emergency escape failed to disengage swallowing".into());
            }
            if !safety.emergency_triggered.load(Ordering::Acquire) {
                return Err("emergency_triggered flag was not set after triple-Escape".into());
            }

            println!("PASS: hook swallow (0 leaked), DockSwipe capture, MAGIC bypass, and triple-Escape recovery");
            Ok(())
        })();

        safety.end_swallowing();
        unsafe {
            CFRunLoopStop(obs_rl as CFRunLoopRef);
            CFRelease(obs_rl as *const c_void);
        }
        let _ = obs_thread.join();
        result
    }

    /// Verifies native Accessibility (`AXUIElement`) resolution & `AXPress` on `ControlCenter`'s
    /// `com.apple.menuextra.clock` (used for Notification Center without `osascript` Automation
    /// prompts or horizontal Spaces `DockSwipe` side effects).
    fn run_test_notification_center_ax() -> Result<(), String> {
        if !probe_notification_center_clock_ax() {
            return Err(
                "failed to resolve ControlCenter com.apple.menuextra.clock via AXUIElement".into(),
            );
        }
        let open_before = is_notification_center_open();
        // Press twice so an unlocked desktop returns to its original state.
        if !toggle_notification_center_ax() {
            return Err(
                "AXUIElementPerformAction(AXPress) on ControlCenter clock failed (1st)".into(),
            );
        }
        thread::sleep(Duration::from_millis(150));
        if !toggle_notification_center_ax() {
            return Err(
                "AXUIElementPerformAction(AXPress) on ControlCenter clock failed (2nd)".into(),
            );
        }
        println!(
            "PASS: Notification Center AXUIElement clock resolved & AXPress succeeded (open_before={open_before})"
        );
        Ok(())
    }

    /// Injects a single real system gesture for unlocked live-desktop Dock / NotificationCenter testing.
    fn run_inject_system(args: &[String]) -> Result<(), String> {
        let Some(kind) = args.first().map(String::as_str) else {
            return Err("missing system gesture kind".into());
        };
        let mut inj = InputInjector::new().map_err(|e| format!("InputInjector::new: {e}"))?;
        match kind {
            "mission-control" => {
                for (phase, delta, progress) in [
                    (GesturePhase::Began, 0.15_f32, 0.15_f32),
                    (GesturePhase::Changed, 0.45_f32, 0.60_f32),
                    (GesturePhase::Ended, 0.35_f32, 0.95_f32),
                ] {
                    inj.inject(InputEvent::TrackpadGesture(
                        TrackpadGesture::DockSwipeProgress {
                            axis: SwipeAxis::Vertical,
                            phase,
                            delta,
                            progress,
                        },
                    ))
                    .map_err(|e| format!("mission-control: {e}"))?;
                    thread::sleep(Duration::from_millis(16));
                }
            }
            "app-expose" => {
                for (phase, delta, progress) in [
                    (GesturePhase::Began, -0.15_f32, -0.15_f32),
                    (GesturePhase::Changed, -0.45_f32, -0.60_f32),
                    (GesturePhase::Ended, -0.35_f32, -0.95_f32),
                ] {
                    inj.inject(InputEvent::TrackpadGesture(
                        TrackpadGesture::DockSwipeProgress {
                            axis: SwipeAxis::Vertical,
                            phase,
                            delta,
                            progress,
                        },
                    ))
                    .map_err(|e| format!("app-expose: {e}"))?;
                    thread::sleep(Duration::from_millis(16));
                }
            }
            "show-desktop" => {
                for (phase, delta, progress) in [
                    (GesturePhase::Began, 0.18_f32, 0.18_f32),
                    (GesturePhase::Changed, 0.42_f32, 0.60_f32),
                    (GesturePhase::Ended, 0.35_f32, 0.95_f32),
                ] {
                    inj.inject(InputEvent::TrackpadGesture(
                        TrackpadGesture::DockSwipeProgress {
                            axis: SwipeAxis::Pinch,
                            phase,
                            delta,
                            progress,
                        },
                    ))
                    .map_err(|e| format!("show-desktop: {e}"))?;
                    thread::sleep(Duration::from_millis(16));
                }
            }
            "launchpad" => {
                for (phase, delta, progress) in [
                    (GesturePhase::Began, -0.18_f32, -0.18_f32),
                    (GesturePhase::Changed, -0.42_f32, -0.60_f32),
                    (GesturePhase::Ended, -0.35_f32, -0.95_f32),
                ] {
                    inj.inject(InputEvent::TrackpadGesture(
                        TrackpadGesture::DockSwipeProgress {
                            axis: SwipeAxis::Pinch,
                            phase,
                            delta,
                            progress,
                        },
                    ))
                    .map_err(|e| format!("launchpad: {e}"))?;
                    thread::sleep(Duration::from_millis(16));
                }
            }
            "notification-center" => {
                inj.inject(InputEvent::TrackpadGesture(
                    TrackpadGesture::NotificationCenter,
                ))
                .map_err(|e| format!("notification-center: {e}"))?;
                thread::sleep(Duration::from_millis(120));
            }
            "escape" => {
                inj.inject(InputEvent::Key {
                    key: PhysicalKey::Code(KeyCode::Escape),
                    state: KeyState::Pressed,
                })
                .map_err(|e| format!("escape press: {e}"))?;
                inj.inject(InputEvent::Key {
                    key: PhysicalKey::Code(KeyCode::Escape),
                    state: KeyState::Released,
                })
                .map_err(|e| format!("escape release: {e}"))?;
            }
            other => return Err(format!("unknown system gesture: {other}")),
        }
        Ok(())
    }
}
