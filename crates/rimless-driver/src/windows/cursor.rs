use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Once, OnceLock};
use std::thread;

use crossbeam_channel::{bounded, Sender};
use rimless_proto::RIMLESS_MAGIC_TAG;
use windows::Win32::Foundation::BOOL;
use windows::Win32::System::Console::SetConsoleCtrlHandler;
use windows::Win32::System::Power::{
    SetThreadExecutionState, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_MOVE, MOUSEINPUT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateCursor, SetSystemCursor, SystemParametersInfoW, OCR_APPSTARTING, OCR_CROSS, OCR_HAND,
    OCR_IBEAM, OCR_NO, OCR_NORMAL, OCR_SIZEALL, OCR_SIZENESW, OCR_SIZENS, OCR_SIZENWSE, OCR_SIZEWE,
    OCR_WAIT, SPI_SETCURSORS, SYSTEM_CURSOR_ID, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
};

const WIN_MAGIC_TAG: usize = (RIMLESS_MAGIC_TAG as u32) as usize;

static CURSOR_DESIRED_HIDDEN: AtomicBool = AtomicBool::new(false);
static CURSOR_APPLIED_HIDDEN: AtomicBool = AtomicBool::new(false);
static CONSOLE_HANDLER_ONCE: Once = Once::new();
static CURSOR_WORKER_TX: OnceLock<Sender<()>> = OnceLock::new();

unsafe extern "system" fn console_ctrl_handler(_ctrl_type: u32) -> BOOL {
    // Always restore Windows system cursors synchronously if the console window is closed (`X`),
    // user logs off, or Ctrl+C / Ctrl+Break arrives while cursor hiding is engaged.
    show_cursor();
    BOOL(0)
}

/// Registers an idempotent Windows console control handler (`CTRL_CLOSE_EVENT`, `CTRL_LOGOFF_EVENT`,
/// `CTRL_SHUTDOWN_EVENT`, `CTRL_C_EVENT`) so system cursors are never left invisible on exit.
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

const SYSTEM_CURSORS: [SYSTEM_CURSOR_ID; 12] = [
    OCR_NORMAL,
    OCR_IBEAM,
    OCR_WAIT,
    OCR_CROSS,
    OCR_HAND,
    OCR_SIZENWSE,
    OCR_SIZENESW,
    OCR_SIZEWE,
    OCR_SIZENS,
    OCR_SIZEALL,
    OCR_NO,
    OCR_APPSTARTING,
];

fn restore_system_cursors_fast() {
    // Pass flags `0` (not `SPIF_SENDCHANGE`) so Windows reloads the cursor scheme immediately
    // without blocking 100-300ms waiting on synchronous `WM_SETTINGCHANGE` top-level broadcasts.
    unsafe {
        let _ = SystemParametersInfoW(
            SPI_SETCURSORS,
            0,
            None,
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
    }
}

fn apply_hidden_cursors_interruptible() {
    // 1x1 transparent monochrome cursor: AND mask = 0xFF (preserve screen), XOR mask = 0x00.
    let and_mask = [0xFFu8; 4];
    let xor_mask = [0x00u8; 4];
    CURSOR_APPLIED_HIDDEN.store(true, Ordering::SeqCst);
    unsafe {
        for cursor_id in SYSTEM_CURSORS {
            // Abort immediately and restore if control already returned while hiding.
            if !CURSOR_DESIRED_HIDDEN.load(Ordering::Acquire) {
                CURSOR_APPLIED_HIDDEN.store(false, Ordering::SeqCst);
                restore_system_cursors_fast();
                return;
            }
            if let Ok(blank) = CreateCursor(
                None,
                0,
                0,
                1,
                1,
                and_mask.as_ptr() as *const _,
                xor_mask.as_ptr() as *const _,
            ) {
                let _ = SetSystemCursor(blank, cursor_id);
            }
        }
    }
}

fn cursor_worker() -> &'static Sender<()> {
    CURSOR_WORKER_TX.get_or_init(|| {
        let (tx, rx) = bounded::<()>(4);
        let _ = thread::Builder::new()
            .name("rimless-win-cursor".into())
            .spawn(move || {
                while rx.recv().is_ok() {
                    // Drain coalesced notifications so rapid cross/return only applies latest state.
                    while rx.try_recv().is_ok() {}
                    let want_hidden = CURSOR_DESIRED_HIDDEN.load(Ordering::Acquire);
                    if want_hidden {
                        if !CURSOR_APPLIED_HIDDEN.load(Ordering::Acquire) {
                            apply_hidden_cursors_interruptible();
                        }
                    } else if CURSOR_APPLIED_HIDDEN.swap(false, Ordering::SeqCst) {
                        restore_system_cursors_fast();
                    }
                }
            });
        tx
    })
}

/// Replaces standard Windows system cursors with a 1x1 transparent cursor on a dedicated worker
/// thread so `EnterRemoteSwallowing` never blocks the KVM forwarding loop for 150-250ms while
/// `SetSystemCursor` runs 12 times.
///
/// Always paired with [`show_cursor`], invoked unconditionally on `CaptureHandle::Drop`,
/// emergency escape, and panic hook.
pub fn hide_cursor() {
    if CURSOR_DESIRED_HIDDEN.swap(true, Ordering::SeqCst) {
        return;
    }
    let _ = cursor_worker().try_send(());
}

/// Hides the stationary Windows cursor when another host owns active input focus.
pub fn hide_inactive_cursor() {
    hide_cursor();
}

/// Unconditionally restores all standard Windows system cursors from the active OS scheme.
pub fn show_cursor() {
    let was_desired = CURSOR_DESIRED_HIDDEN.swap(false, Ordering::SeqCst);
    let was_applied = CURSOR_APPLIED_HIDDEN.swap(false, Ordering::SeqCst);
    if was_desired || was_applied {
        restore_system_cursors_fast();
    }
}

/// Ensures the Windows hardware cursor is visible when receiving remote input.
pub fn ensure_cursor_visible() {
    show_cursor();
}
