use std::cell::Cell;
use std::sync::OnceLock;
use std::thread;
use std::time::Duration;

use crossbeam_channel::{unbounded, Receiver, Sender};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateCursor, CreateWindowExW, DefWindowProcW, DispatchMessageW, PeekMessageW, RegisterClassW,
    SetCursor, SetLayeredWindowAttributes, SetWindowPos, ShowWindow, TranslateMessage, CS_HREDRAW,
    CS_VREDRAW, HCURSOR, HWND_TOPMOST, LWA_ALPHA, MSG, PM_REMOVE, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    SW_HIDE, WINDOW_EX_STYLE, WINDOW_STYLE, WM_SETCURSOR, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

enum HiderCmd {
    Show { x: i32, y: i32 },
    Hide,
}

static HIDER_TX: OnceLock<Sender<HiderCmd>> = OnceLock::new();

thread_local! {
    static BLANK_CURSOR: Cell<HCURSOR> = const { Cell::new(HCURSOR(std::ptr::null_mut())) };
}

unsafe extern "system" fn hider_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_SETCURSOR {
        // Keep the pointer invisible even if a system cursor briefly reappears.
        unsafe {
            let _ = SetCursor(Some(blank_cursor()));
        }
        return LRESULT(1);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

fn blank_cursor() -> HCURSOR {
    BLANK_CURSOR.with(|slot| {
        let existing = slot.get();
        if !existing.is_invalid() {
            return existing;
        }
        let and_mask = [0xFFu8; 4];
        let xor_mask = [0x00u8; 4];
        let created = unsafe {
            CreateCursor(
                None,
                0,
                0,
                1,
                1,
                and_mask.as_ptr() as *const _,
                xor_mask.as_ptr() as *const _,
            )
        }
        .unwrap_or_default();
        slot.set(created);
        created
    })
}

fn create_hider_window() -> Option<HWND> {
    let class_name: Vec<u16> = "RimlessCursorHider\0".encode_utf16().collect();
    let cursor = blank_cursor();
    unsafe {
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(hider_wnd_proc),
            hCursor: cursor,
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(
                WS_EX_TOPMOST.0 | WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0 | WS_EX_LAYERED.0,
            ),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(class_name.as_ptr()),
            WINDOW_STYLE(WS_POPUP.0),
            0,
            0,
            1,
            1,
            None,
            None,
            None,
            None,
        )
        .ok()?;
        let _ = SetLayeredWindowAttributes(hwnd, Default::default(), 1, LWA_ALPHA);
        Some(hwnd)
    }
}

fn pump_messages() {
    unsafe {
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn apply_cmd(hwnd: HWND, cmd: HiderCmd) {
    unsafe {
        match cmd {
            HiderCmd::Show { x, y } => {
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_TOPMOST),
                    x,
                    y,
                    1,
                    1,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
            HiderCmd::Hide => {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
    }
}

fn hider_thread(rx: Receiver<HiderCmd>) {
    let Some(hwnd) = create_hider_window() else {
        return;
    };
    loop {
        pump_messages();
        match rx.recv_timeout(Duration::from_millis(16)) {
            Ok(mut cmd) => {
                while let Ok(next) = rx.try_recv() {
                    cmd = next;
                }
                apply_cmd(hwnd, cmd);
            }
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
        }
    }
    unsafe {
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
}

fn hider_tx() -> &'static Sender<HiderCmd> {
    HIDER_TX.get_or_init(|| {
        let (tx, rx) = unbounded();
        let _ = thread::Builder::new()
            .name("rimless-win-cursor-hider".into())
            .spawn(move || hider_thread(rx));
        tx
    })
}

/// Initialize off the hook callback. Only park the window after a KVM handoff.
pub fn ensure_started() {
    let _ = hider_tx();
}

/// Places Deskflow-style 1x1 topmost hider under the parked pointer so a briefly
/// visible cursor sits on Rimless's blank-cursor window instead of the taskbar.
pub fn show_at(x: i32, y: i32) {
    let _ = hider_tx().send(HiderCmd::Show { x, y });
}

/// Hides the hider window when local control returns.
pub fn hide() {
    let _ = hider_tx().send(HiderCmd::Hide);
}
