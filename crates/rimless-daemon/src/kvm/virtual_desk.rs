//! Deterministic, synchronous routing between production engines. No sockets or native hooks.
use super::*;
use rimless_driver::{virtual_driver::VirtualDriver, InputSink};
use rimless_net::ClipboardSync;
use rimless_proto::{KeyState, LogicalRect, MouseButton, PhysicalSizeMm};
use std::collections::VecDeque;

struct Device {
    engine: KvmEngine,
    driver: VirtualDriver,
    clipboard: ClipboardSync,
}

#[derive(Default)]
struct Desk {
    now: u64,
    devices: BTreeMap<String, Device>,
}

impl Desk {
    fn add(&mut self, id: &str, os: OsKind, width: u32) {
        let displays = vec![DisplayDescriptor {
            display_id: id.into(),
            name: id.into(),
            primary: true,
            logical_rect: LogicalRect {
                x: 0,
                y: 0,
                width,
                height: width / 2,
            },
            dpi_scale: width as f32 / 1000.0,
            physical_mm: PhysicalSizeMm {
                width_mm: 600.,
                height_mm: 300.,
            },
        }];
        let engine = KvmEngine::new_hub(
            id.into(),
            os,
            displays.clone(),
            GestureMode::Shortcut,
            8.,
            false,
            0.,
            false,
            KeyRuleConfig::default(),
            ScrollProfile::default(),
            ScrollProfile::default(),
        );
        let driver = VirtualDriver::new(os, displays);
        assert!(self
            .devices
            .insert(
                id.into(),
                Device {
                    engine,
                    driver,
                    clipboard: ClipboardSync::new(4096)
                }
            )
            .is_none());
    }

    fn link(&mut self, left: &str, right: &str) {
        for (a, b, side) in [(left, right, Edge::Right), (right, left, Edge::Left)] {
            let remote = &self.devices[b].driver;
            let (os, displays) = (remote.os, remote.displays.clone());
            self.devices.get_mut(a).unwrap().engine.add_peer(
                b.into(),
                os,
                &displays,
                PeerDirection::Bidirectional,
                side,
                SeamAlign::Center,
                &HashMap::new(),
            );
        }
    }

    fn capture(&mut self, id: &str, event: InputEvent, at: Option<(i32, i32)>) {
        let d = self.devices.get_mut(id).unwrap();
        d.engine.set_fullscreen_active(d.driver.fullscreen);
        let captured = d.driver.capture(event, at);
        let actions = d.engine.on_local_captured(captured, self.now);
        self.route(id, actions);
    }

    fn route(&mut self, source: &str, actions: Vec<KvmAction>) {
        let mut queue = VecDeque::from([(source.to_owned(), actions)]);
        let mut budget = 128;
        while let Some((id, actions)) = queue.pop_front() {
            assert!(budget > 0, "control feedback loop at {id}");
            budget -= 1;
            for action in actions {
                match action {
                    KvmAction::SendControl {
                        target_host_id,
                        frame,
                    } => {
                        let dst = self.devices.get_mut(&target_host_id).unwrap();
                        let next = dst.engine.on_remote_control(&id, frame, self.now);
                        queue.push_back((target_host_id, next));
                    }
                    KvmAction::SendInput {
                        target_host_id,
                        event,
                    } => {
                        let dst = self.devices.get_mut(&target_host_id).unwrap();
                        let next = dst.engine.on_remote_input(&id, event);
                        queue.push_back((target_host_id, next));
                    }
                    KvmAction::InjectLocalInput(event) => {
                        let d = self.devices.get_mut(&id).unwrap();
                        d.driver
                            .deliver(event, d.engine.active_receiving_os())
                            .unwrap();
                        if let InputEvent::MouseMoveRel { dx, dy } = event {
                            let more = d.engine.check_receiving_return_edge(
                                dx,
                                dy,
                                d.driver.cursor(),
                                self.now,
                            );
                            queue.push_back((id.clone(), more));
                        }
                    }
                    KvmAction::WarpLocalCursor(x, y)
                    | KvmAction::ExitRemoteSwallowing {
                        warp_to: Some((x, y)),
                    } => {
                        self.devices
                            .get_mut(&id)
                            .unwrap()
                            .driver
                            .deliver(InputEvent::MouseMoveAbs { x, y }, None)
                            .unwrap();
                    }
                    KvmAction::ResetLocalInjectorModifiers => {
                        self.devices.get_mut(&id).unwrap().driver.reset_modifiers()
                    }
                    // These affect native cursor visibility, capture and notifications only.
                    KvmAction::EnterRemoteSwallowing { .. }
                    | KvmAction::SwitchSendingTarget { .. }
                    | KvmAction::HideInactiveCursor { .. }
                    | KvmAction::EnsureLocalCursorVisible
                    | KvmAction::NotifyCursorLockChanged(_)
                    | KvmAction::ExitRemoteSwallowing { warp_to: None }
                    | KvmAction::PullRemoteContext => {}
                }
            }
        }
    }

    fn disconnect(&mut self, a: &str, b: &str) {
        for (id, remote) in [(a, b), (b, a)] {
            let mut actions = self
                .devices
                .get_mut(id)
                .unwrap()
                .engine
                .remove_peer(remote, self.now);
            // The link is down. Recovery cannot rely on receiving a final key-up.
            actions.retain(|act| {
                !matches!(
                    act,
                    KvmAction::SendInput { .. } | KvmAction::SendControl { .. }
                )
            });
            self.route(id, actions);
        }
    }

    fn sync_text(&mut self, from: &str, to: &str) -> bool {
        let d = self.devices.get_mut(from).unwrap();
        let Some(ControlFrame::ClipboardText(text)) = d
            .clipboard
            .on_local_change(d.driver.clipboard.as_deref().unwrap())
        else {
            return false;
        };
        let dst = self.devices.get_mut(to).unwrap();
        dst.driver.clipboard = dst.clipboard.on_remote_text(&text);
        true
    }
}

#[test]
fn crossing_between_mixed_dpi_hosts_and_clipboard_echo() {
    let mut desk = Desk::default();
    desk.add("mac", OsKind::MacOS, 2000);
    desk.add("pc", OsKind::Windows, 3000);
    desk.link("mac", "pc");
    desk.now = 500;
    desk.capture(
        "mac",
        InputEvent::MouseMoveRel { dx: 8., dy: 0. },
        Some((1999, 500)),
    );
    assert_eq!(
        desk.devices["mac"].engine.active_target_host_id(),
        Some("pc")
    );
    let pc = &desk.devices["pc"];
    assert_eq!(pc.engine.state_label(), "receiving");
    let (x, y) = pc.driver.cursor();
    assert!((0..50).contains(&x) && (y - 750).abs() <= 2, "{x},{y}");
    desk.now += 500;
    desk.capture("mac", InputEvent::MouseMoveRel { dx: -100., dy: 0. }, None);
    for d in desk.devices.values() {
        assert_eq!(d.engine.state(), &ControlState::Local);
    }
    desk.devices.get_mut("mac").unwrap().driver.clipboard = Some("你好 🙌".into());
    assert!(desk.sync_text("mac", "pc"));
    assert_eq!(
        desk.devices["pc"].driver.clipboard.as_deref(),
        Some("你好 🙌")
    );
    assert!(!desk.sync_text("pc", "mac"));
}

// Each round starts local. Alternate peers, roles and recovery paths reproducibly.
#[test]
fn seeded_handoffs_release_held_inputs() {
    let mut desk = Desk::default();
    desk.add("a", OsKind::MacOS, 2000);
    desk.add("b", OsKind::Windows, 3000);
    desk.add("c", OsKind::MacOS, 1600);
    desk.link("a", "b");
    desk.link("b", "c");
    let seed = std::env::var("RIMLESS_TEST_SEED")
        .unwrap_or_else(|_| "42".into())
        .parse::<u64>()
        .unwrap();
    let steps = std::env::var("RIMLESS_TEST_STEPS")
        .unwrap_or_else(|_| "128".into())
        .parse::<usize>()
        .unwrap();
    assert!(steps > 0);
    let mut rng = seed;
    for step in 0..steps {
        rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
        let (left, right) = if rng >> 63 == 0 {
            ("a", "b")
        } else {
            ("b", "c")
        };
        let (src, dst) = if (rng >> 60) & 1 == 0 {
            (left, right)
        } else {
            (right, left)
        };
        let fault = (rng >> 32) % 3;
        let context = format!("seed={seed} step={step} {src}->{dst} recovery={fault}");
        desk.now += 1000;
        let actions = desk
            .devices
            .get_mut(src)
            .unwrap()
            .engine
            .trigger_instant_switch(None, Some(dst), desk.now);
        desk.route(src, actions);
        assert_eq!(
            desk.devices[dst].engine.active_source_host_id(),
            Some(src),
            "{context}"
        );
        assert_eq!(
            desk.devices[src].engine.active_target_host_id(),
            Some(dst),
            "{context}"
        );
        let key = PhysicalKey::Code(KeyCode::KeyJ);
        let button = MouseButton::Left;
        let inputs = |state| {
            [
                InputEvent::Key { key, state },
                InputEvent::MouseButton { button, state },
            ]
        };
        for event in inputs(KeyState::Pressed) {
            desk.capture(src, event, None);
        }
        let receiver = &desk.devices[dst].driver;
        assert!(
            receiver.held_keys().contains(&key) && receiver.held_buttons().contains(&button),
            "{context}"
        );
        desk.now += 300;
        match fault {
            0 => {
                desk.disconnect(src, dst);
                desk.link(left, right);
            }
            1 => {
                for paused in [true, false] {
                    let actions = desk
                        .devices
                        .get_mut(dst)
                        .unwrap()
                        .engine
                        .set_paused(paused, desk.now);
                    desk.route(dst, actions);
                }
            }
            _ => {
                let actions = desk
                    .devices
                    .get_mut(src)
                    .unwrap()
                    .engine
                    .trigger_instant_switch(None, Some(src), desk.now);
                desk.route(src, actions);
            }
        }
        for (id, d) in &mut desk.devices {
            assert_eq!(
                d.engine.state(),
                &ControlState::Local,
                "{context} host={id}"
            );
            assert!(
                d.driver.held_keys().is_empty() && d.driver.held_buttons().is_empty(),
                "{context} host={id}"
            );
            let output = d.driver.take_output();
            if id == dst {
                for event in inputs(KeyState::Released) {
                    assert!(
                        output.iter().any(|(e, _)| *e == event),
                        "missing {event:?} {context}"
                    );
                }
            }
        }
        for event in inputs(KeyState::Released) {
            desk.capture(src, event, None);
        }
    }
}
