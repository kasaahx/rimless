//! Short interactive Windows test. The older observer hooks consume the
//! probes after production capture, except during focused window verification.
#[cfg(not(native_windows))]
fn main() {
    eprintln!("Requires Windows with the native feature");
    std::process::exit(2);
}

#[cfg(native_windows)]
fn main() {
    let (live, window) = match std::env::args().nth(1).as_deref() {
        None => (false, false),
        Some("--live-desktop") => (true, false),
        Some("--window") => (true, true),
        _ => {
            eprintln!("Usage: windows_selftest [--live-desktop | --window]");
            std::process::exit(2);
        }
    };
    win::run(live, window).expect("Windows native driver self-test failed");
}

#[cfg(native_windows)]
mod win {
    use rimless_driver::{enumerate_displays, start_capture, InputInjector};
    use rimless_proto::{
        InputEvent, KeyCode, KeyState, PhysicalKey, ScrollDelta, ScrollSource, RIMLESS_MAGIC_TAG,
    };
    use std::{
        sync::{
            atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering},
            Arc,
        },
        thread,
        time::Duration,
    };
    use windows::Win32::{
        Foundation::{LPARAM, LRESULT, WPARAM},
        System::StationsAndDesktops::*,
        UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    };

    const PROBE: usize = 0x524d5453;
    const MAGIC: usize = RIMLESS_MAGIC_TAG as u32 as usize;
    static TARGET: AtomicUsize = AtomicUsize::new(0);
    static SEEN: AtomicU32 = AtomicU32::new(0);

    // Only consume our F24 and fractional wheel markers. Never record or
    // suppress hardware events or enable global swallowing in the driver.
    unsafe extern "system" fn observe(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
        if code == 0 {
            let marker = match w.0 as u32 {
                WM_KEYDOWN | WM_KEYUP => {
                    let k = &*(l.0 as *const KBDLLHOOKSTRUCT);
                    (k.scanCode == 0x76 && k.flags.contains(LLKHF_INJECTED))
                        .then_some((k.dwExtraInfo, if w.0 as u32 == WM_KEYDOWN { 1 } else { 2 }))
                }
                WM_MOUSEWHEEL => {
                    let m = &*(l.0 as *const MSLLHOOKSTRUCT);
                    (m.mouseData >> 16 == 17 && m.flags & LLMHF_INJECTED != 0)
                        .then_some((m.dwExtraInfo, 4))
                }
                _ => None,
            };
            if let Some((tag, bit)) = marker {
                if tag == PROBE || tag == MAGIC {
                    SEEN.fetch_or(if tag == PROBE { bit } else { bit << 3 }, Ordering::SeqCst);
                    // Pass only marked driver events to our own focused window.
                    let target = TARGET.load(Ordering::Acquire);
                    if tag == MAGIC
                        && target != 0
                        && GetForegroundWindow().0 as usize == target
                        && (bit != 4
                            || WindowFromPoint((*(l.0 as *const MSLLHOOKSTRUCT)).pt).0 as usize
                                == target)
                    {
                        return CallNextHookEx(None, code, w, l);
                    }
                    return LRESULT(1);
                }
            }
        }
        CallNextHookEx(None, code, w, l)
    }

    struct ProbeWindow(windows::Win32::Foundation::HWND);
    impl ProbeWindow {
        fn open() -> windows::core::Result<Self> {
            unsafe {
                let mut pt = windows::Win32::Foundation::POINT::default();
                GetCursorPos(&mut pt)?;
                // WindowFromPoint skips static labels. Use a real control for wheel hit testing.
                let hwnd = CreateWindowExW(
                    WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                    windows::core::w!("BUTTON"),
                    windows::core::w!("Rimless input test"),
                    WS_POPUP | WS_VISIBLE | WS_BORDER,
                    pt.x - 100,
                    pt.y - 35,
                    200,
                    70,
                    None,
                    None,
                    None,
                    None,
                )?;
                let window = Self(hwnd);
                let _ = SetForegroundWindow(hwnd);
                assert_eq!(
                    GetForegroundWindow(),
                    window.0,
                    "test window did not acquire focus"
                );
                TARGET.store(hwnd.0 as usize, Ordering::Release);
                Ok(window)
            }
        }

        fn verify(&self) {
            let mut seen = Vec::new();
            let mut msg = MSG::default();
            let until = std::time::Instant::now() + Duration::from_secs(2);
            while seen.len() < 3 && std::time::Instant::now() < until {
                unsafe {
                    if PeekMessageW(&mut msg, Some(self.0), 0, 0, PM_REMOVE).as_bool() {
                        if GetMessageExtraInfo().0 as u32 == MAGIC as u32 {
                            match msg.message {
                                WM_KEYDOWN | WM_KEYUP if msg.wParam.0 == VK_F24.0 as usize => {
                                    seen.push(msg.message)
                                }
                                WM_MOUSEWHEEL if (msg.wParam.0 >> 16) as u16 == 17 => {
                                    seen.push(msg.message)
                                }
                                _ => (),
                            }
                        }
                        DispatchMessageW(&msg);
                    } else {
                        thread::sleep(Duration::from_millis(5));
                    }
                }
            }
            assert_eq!(seen, [WM_KEYDOWN, WM_KEYUP, WM_MOUSEWHEEL]);
            println!("PASS foreground window received F24 down/up and wheel");
        }
    }
    impl Drop for ProbeWindow {
        fn drop(&mut self) {
            TARGET.store(0, Ordering::Release);
            unsafe {
                let _ = DestroyWindow(self.0);
            }
        }
    }

    fn check_desktop() -> windows::core::Result<()> {
        unsafe {
            let desk = OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS)?;
            let mut name = [0u16; 64];
            let query = GetUserObjectInformationW(
                windows::Win32::Foundation::HANDLE(desk.0),
                UOI_NAME,
                Some(name.as_mut_ptr().cast()),
                std::mem::size_of_val(&name) as u32,
                None,
            );
            CloseDesktop(desk)?;
            query?;
            let end = name.iter().position(|x| *x == 0).unwrap_or(name.len());
            assert!(
                String::from_utf16_lossy(&name[..end]).eq_ignore_ascii_case("Default"),
                "requires unlocked Default desktop"
            );
        }
        Ok(())
    }

    pub fn run(live: bool, window: bool) -> Result<(), Box<dyn std::error::Error>> {
        let displays = enumerate_displays()?;
        assert!(!displays.is_empty());
        println!("PASS display enumeration ({})", displays.len());
        if !live {
            let (tx, _rx) = crossbeam_channel::bounded(1);
            let capture = start_capture(tx, Arc::new(AtomicBool::new(false)))?;
            drop(capture);
            println!("PASS low-level keyboard and mouse hook registration (no injection)");
            return Ok(());
        }
        check_desktop()?;
        let (ready, wait) = std::sync::mpsc::channel();
        // A dedicated pump keeps the observer responsive during SendInput.
        // Windows removes these thread hooks when this short-lived process exits.
        thread::spawn(move || unsafe {
            let _keyboard = SetWindowsHookExW(WH_KEYBOARD_LL, Some(observe), None, 0).unwrap();
            let _mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(observe), None, 0).unwrap();
            let mut msg = MSG::default();
            let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
            ready.send(()).unwrap();
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {}
        });
        wait.recv_timeout(Duration::from_secs(3))?;
        let (tx, rx) = crossbeam_channel::bounded(256);
        let _capture = start_capture(tx, Arc::new(AtomicBool::new(false)))?;
        let mut injector = InputInjector::new()?;
        let key = |state| InputEvent::Key {
            key: PhysicalKey::Code(KeyCode::F24),
            state,
        };
        let wheel = InputEvent::Scroll {
            source: ScrollSource::Trackpad,
            delta: ScrollDelta::Pixel {
                dx: 0.,
                dy: 17. * (36. / 120.),
            },
        };
        let expected = [key(KeyState::Pressed), key(KeyState::Released), wheel];
        let keyboard = |extra| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wScan: 0x76,
                    dwFlags: KEYEVENTF_SCANCODE | extra,
                    dwExtraInfo: PROBE,
                    ..Default::default()
                },
            },
        };
        let raw = [
            keyboard(KEYBD_EVENT_FLAGS(0)),
            keyboard(KEYEVENTF_KEYUP),
            INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 {
                    mi: MOUSEINPUT {
                        dwFlags: MOUSEEVENTF_WHEEL,
                        mouseData: 17,
                        dwExtraInfo: PROBE,
                        ..Default::default()
                    },
                },
            },
        ];
        check_desktop()?;
        let count = unsafe { SendInput(&raw, std::mem::size_of::<INPUT>() as i32) };
        assert_eq!(count, 3);
        let observed = || {
            rx.try_iter()
                .filter_map(|e| expected.contains(&e.event).then_some(e.event))
                .collect::<Vec<_>>()
        };
        thread::sleep(Duration::from_millis(150));
        assert_eq!(
            SEEN.load(Ordering::SeqCst),
            7,
            "observer missed control events"
        );
        assert_eq!(observed(), expected, "capture sequence");
        println!("PASS WH_KEYBOARD_LL F24 down/up and WH_MOUSE_LL fractional wheel capture");
        check_desktop()?;
        let target = window.then(ProbeWindow::open).transpose()?;
        for event in &expected {
            injector.inject(*event)?;
        }
        thread::sleep(Duration::from_millis(150));
        assert_eq!(
            SEEN.load(Ordering::SeqCst),
            63,
            "missing marked SendInput events"
        );
        assert!(
            observed().is_empty(),
            "marked events echoed through capture"
        );
        if let Some(target) = target {
            target.verify();
        }
        println!("PASS native injection, magic tag and echo suppression");
        Ok(())
    }
}
