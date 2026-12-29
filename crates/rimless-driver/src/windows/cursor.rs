use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Once;

use rimless_proto::RIMLESS_MAGIC_TAG;
use windows::Win32::Foundation::{BOOL, POINT};
use windows::Win32::System::Console::SetConsoleCtrlHandler;
use windows::Win32::System::Power::{
    SetThreadExecutionState, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_MOVE, MOUSEINPUT,
};
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, ShowCursor};

const WIN_MAGIC_TAG: usize = (RIMLESS_MAGIC_TAG as u32) as usize;

static CURSOR_DESIRED_HIDDEN: AtomicBool = AtomicBool::new(false);
static CONSOLE_HANDLER_ONCE: Once = Once::new();

unsafe extern "system" fn console_ctrl_handler(_ctrl_type: u32) -> BOOL {
    show_cursor();
    BOOL(0)
}

/// Registers an idempotent Windows console control handler (`CTRL_CLOSE_EVENT`, `CTRL_LOGOFF_EVENT`,
/// `CTRL_SHUTDOWN_EVENT`, `CTRL_C_EVENT`) so the hider overlay is always dismissed on exit.
pub fn install_console_ctrl_handler() {
    CONSOLE_HANDLER_ONCE.call_once(|| unsafe {
        let _ = SetConsoleCtrlHandler(Some(Some(console_ctrl_handler)), true);
    });
}

/// Wakes a sleeping Windows display when remote KVM control enters this host.
pub fn wake_display() {
    unsafe {
        let _ = SetThreadExecutionState(ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED);
        let input = [INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouseData: 0,
                    dwFlags: MOUSEEVENTF_MOVE,
                    time: 0,
                    dwExtraInfo: WIN_MAGIC_TAG,
                },
            },
        }];
        let _ = SendInput(&input, size_of::<INPUT>() as i32);
    }
}

fn hide_show_cursor_until(hidden: bool) {
    // Deskflow loops `ShowCursor` until the display counter crosses the visibility threshold.
    for _ in 0..10 {
        let counter = unsafe { ShowCursor(!hidden) };
        if hidden {
            if counter < 0 {
                return;
            }
        } else if counter >= 0 {
            return;
        }
    }
}

/// Hides the cursor safely using the Deskflow-style 1x1 blank-cursor topmost overlay window
/// plus `ShowCursor` without mutating global Windows system cursors (`SetSystemCursor`), so
/// an unexpected process crash or Task Manager termination can never leave Windows cursors
/// permanently invisible.
pub fn hide_cursor_at(anchor: Option<(i32, i32)>) {
    let (x, y) = crate::windows::injector::cursor_position()
        .or(anchor)
        .unwrap_or((0, 0));
    CURSOR_DESIRED_HIDDEN.store(true, Ordering::SeqCst);
    crate::windows::cursor_hider::show_at(x, y);
    hide_show_cursor_until(true);
    if let Some((px, py)) = anchor {
        crate::windows::cursor_hider::show_at(px, py);
    }
}

/// Hides the local Windows cursor while control is routed to a remote host.
pub fn hide_cursor() {
    hide_cursor_at(None);
}

/// Hides the inactive cursor and parks the hider at `anchor`.
pub fn hide_inactive_cursor_at(anchor: Option<(i32, i32)>) {
    hide_cursor_at(anchor);
}

/// Restores normal cursor visibility by hiding the blank-cursor overlay window.
pub fn show_cursor() {
    CURSOR_DESIRED_HIDDEN.store(false, Ordering::SeqCst);
    crate::windows::cursor_hider::hide();
    hide_show_cursor_until(false);
}

/// Ensures the Windows hardware cursor is visible when receiving remote input.
pub fn ensure_cursor_visible() {
    show_cursor();
}

/// Re-parks the hidden Windows cursor if it drifted back onto a shell hover target
/// (most commonly the bottom taskbar) while control is routed to a remote host.
pub fn maintain_hidden_cursor(anchor: Option<(i32, i32)>) {
    if !CURSOR_DESIRED_HIDDEN.load(Ordering::Acquire) {
        return;
    }
    let Some((ax, ay)) = anchor else {
        return;
    };
    let mut pt = POINT::default();
    crate::windows::cursor_hider::show_at(ax, ay);
    if unsafe { GetCursorPos(&mut pt) }.is_ok() && (pt.x != ax || pt.y != ay) {
        crate::windows::injector::warp_cursor(ax, ay);
    }
}
