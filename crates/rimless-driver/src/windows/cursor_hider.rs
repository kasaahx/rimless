use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::OnceLock;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateCursor, CreateWindowExW, DefWindowProcW, DestroyWindow, PostMessageW, RegisterClassW,
    SetCursor, SetLayeredWindowAttributes, SetWindowPos, ShowWindow, CS_HREDRAW, CS_VREDRAW,
    HCURSOR, HWND_TOPMOST, LWA_ALPHA, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE, WINDOW_EX_STYLE,
    WINDOW_STYLE, WM_APP, WM_SETCURSOR, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

const SHOW: u32 = WM_APP + 1;
const HIDE: u32 = WM_APP + 2;
static WINDOW: AtomicPtr<std::ffi::c_void> = AtomicPtr::new(std::ptr::null_mut());

unsafe extern "system" fn hider_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == SHOW {
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            wparam.0 as i32,
            lparam.0 as i32,
            1,
            1,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        return LRESULT(0);
    }
    if msg == HIDE {
        let _ = ShowWindow(hwnd, SW_HIDE);
        return LRESULT(0);
    }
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
    // Window classes are process-wide and outlive individual hook threads.
    static CURSOR: OnceLock<usize> = OnceLock::new();
    HCURSOR(*CURSOR.get_or_init(|| {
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
        created.0 as usize
    }) as *mut _)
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

/// Owned by the low-level hook thread and dispatched by its existing message loop.
pub(super) struct Hider(HWND);
impl Hider {
    pub(super) fn install() -> Option<Self> {
        let hwnd = create_hider_window()?;
        WINDOW.store(hwnd.0, Ordering::Release);
        Some(Self(hwnd))
    }
}
impl Drop for Hider {
    fn drop(&mut self) {
        let _ = WINDOW.compare_exchange(
            self.0 .0,
            std::ptr::null_mut(),
            Ordering::AcqRel,
            Ordering::Acquire,
        );
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}

fn post(msg: u32, x: i32, y: i32) {
    let hwnd = WINDOW.load(Ordering::Acquire);
    if !hwnd.is_null() {
        unsafe {
            let _ = PostMessageW(
                Some(HWND(hwnd)),
                msg,
                WPARAM(x as usize),
                LPARAM(y as isize),
            );
        }
    }
}

pub fn show_at(x: i32, y: i32) {
    post(SHOW, x, y);
}
pub fn hide() {
    post(HIDE, 0, 0);
}
