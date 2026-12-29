use std::collections::HashMap;
use std::mem::size_of;
use std::path::Path;

use rimless_proto::{DisplayDescriptor, LogicalRect, PhysicalSizeMm};
use windows::core::HSTRING;
use windows::Win32::Devices::Display::{
    DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QueryDisplayConfig,
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
    DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO,
    DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME, QDC_ONLY_ACTIVE_PATHS,
};
use windows::Win32::Foundation::{CloseHandle, BOOL, HANDLE, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, MonitorFromWindow, HDC, HMONITOR, MONITORINFO,
    MONITORINFOEXW, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ,
    REG_VALUE_TYPE,
};
use windows::Win32::System::RemoteDesktop::{
    WTSFreeMemory, WTSQuerySessionInformationW, WTSSessionInfoEx, WTSINFOEXW,
    WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION, WTS_SESSIONSTATE_LOCK,
};
use windows::Win32::System::Shutdown::LockWorkStation;
use windows::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, QueryFullProcessImageNameW,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::HiDpi::{
    GetDpiForMonitor, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    MDT_EFFECTIVE_DPI,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetDesktopWindow, GetForegroundWindow, GetShellWindow, GetWindowLongW,
    GetWindowRect, GetWindowThreadProcessId, IsZoomed, GWL_STYLE, MONITORINFOF_PRIMARY, WS_CAPTION,
    WS_THICKFRAME,
};

use crate::edid::{parse_edid_identity, parse_edid_physical_mm};
use crate::{DriverError, Result};

struct EdidLookup {
    friendly_name: Option<String>,
    physical_mm: Option<PhysicalSizeMm>,
    stable_id: Option<String>,
}

/// Reads the monitor's EDID blob from `HKLM\SYSTEM\CurrentControlSet\Enum\DISPLAY\...`
/// given the `\\?\DISPLAY#<vendor>#<instance>#{guid}` device interface path.
fn read_edid_from_registry(monitor_device_path: &str) -> Option<Vec<u8>> {
    let trimmed = monitor_device_path.trim_start_matches(r"\\?\");
    let parts: Vec<&str> = trimmed.split('#').collect();
    if parts.len() < 3 {
        return None;
    }
    let subkey = format!(
        r"SYSTEM\CurrentControlSet\Enum\{}\{}\{}\Device Parameters",
        parts[0], parts[1], parts[2]
    );
    let mut hkey = HKEY::default();
    let subkey_w = HSTRING::from(subkey);
    let status =
        unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, &subkey_w, Some(0), KEY_READ, &mut hkey) };
    if status.is_err() {
        return None;
    }

    let val_name = HSTRING::from("EDID");
    let mut reg_type = REG_VALUE_TYPE::default();
    let mut buf = [0u8; 256];
    let mut len = buf.len() as u32;
    let query_ok = unsafe {
        RegQueryValueExW(
            hkey,
            &val_name,
            None,
            Some(&mut reg_type),
            Some(buf.as_mut_ptr()),
            Some(&mut len),
        )
    }
    .is_ok();
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    if !query_ok || (len as usize) < 128 {
        return None;
    }
    Some(buf[..len as usize].to_vec())
}

fn windows_stable_display_id(
    monitor_device_path: &str,
    edid: Option<&[u8]>,
    fallback: &str,
) -> String {
    if let Some(identity) = edid.and_then(parse_edid_identity) {
        if identity.serial != 0 {
            return identity.stable_id();
        }
        let instance = monitor_device_path
            .trim_start_matches(r"\\?\")
            .split('#')
            .nth(2)
            .unwrap_or("unknown");
        return format!("{}-{}", identity.stable_id(), instance.to_ascii_lowercase());
    }
    if !monitor_device_path.is_empty() {
        return format!(
            "win-{}",
            monitor_device_path
                .trim_start_matches(r"\\?\")
                .replace(['\\', '#', '{', '}'], "-")
                .to_ascii_lowercase()
        );
    }
    fallback.to_owned()
}

/// Queries active Win32 DisplayConfig paths to map GDI device names (`\\.\DISPLAY1`)
/// to friendly monitor names and real EDID physical dimensions.
fn query_edid_map() -> HashMap<String, EdidLookup> {
    let mut map = HashMap::new();
    let mut num_paths = 0u32;
    let mut num_modes = 0u32;
    if unsafe { GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut num_paths, &mut num_modes) }
        .is_err()
    {
        return map;
    }
    let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); num_paths as usize];
    let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); num_modes as usize];
    if unsafe {
        QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut num_paths,
            paths.as_mut_ptr(),
            &mut num_modes,
            modes.as_mut_ptr(),
            None,
        )
    }
    .is_err()
    {
        return map;
    }

    for path in &paths[..num_paths as usize] {
        let mut src_name = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                adapterId: path.sourceInfo.adapterId,
                id: path.sourceInfo.id,
            },
            ..Default::default()
        };
        if unsafe { DisplayConfigGetDeviceInfo(&mut src_name.header) } != 0 {
            continue;
        }
        let gdi_len = src_name
            .viewGdiDeviceName
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(src_name.viewGdiDeviceName.len());
        let gdi_name = String::from_utf16_lossy(&src_name.viewGdiDeviceName[..gdi_len]);

        let mut tgt_name = DISPLAYCONFIG_TARGET_DEVICE_NAME {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
                size: size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
                adapterId: path.targetInfo.adapterId,
                id: path.targetInfo.id,
            },
            ..Default::default()
        };
        if unsafe { DisplayConfigGetDeviceInfo(&mut tgt_name.header) } != 0 {
            continue;
        }
        let friendly_len = tgt_name
            .monitorFriendlyDeviceName
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(tgt_name.monitorFriendlyDeviceName.len());
        let friendly_raw =
            String::from_utf16_lossy(&tgt_name.monitorFriendlyDeviceName[..friendly_len]);
        let friendly_name = (!friendly_raw.is_empty()).then_some(friendly_raw);

        let path_len = tgt_name
            .monitorDevicePath
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(tgt_name.monitorDevicePath.len());
        let dev_path = String::from_utf16_lossy(&tgt_name.monitorDevicePath[..path_len]);
        let edid = read_edid_from_registry(&dev_path);
        let physical_mm = edid.as_deref().and_then(parse_edid_physical_mm);
        let stable_id = Some(windows_stable_display_id(
            &dev_path,
            edid.as_deref(),
            &gdi_name,
        ));

        map.insert(
            gdi_name,
            EdidLookup {
                friendly_name,
                physical_mm,
                stable_id,
            },
        );
    }
    map
}

struct EnumContext {
    displays: Vec<DisplayDescriptor>,
    edid_map: HashMap<String, EdidLookup>,
}

unsafe extern "system" fn enum_monitor_cb(
    hmon: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    let ctx = &mut *(lparam.0 as *mut EnumContext);
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;

    if GetMonitorInfoW(hmon, &mut info.monitorInfo as *mut _ as *mut _).as_bool() {
        let rc = info.monitorInfo.rcMonitor;
        let width = (rc.right - rc.left).max(1) as u32;
        let height = (rc.bottom - rc.top).max(1) as u32;
        let primary = (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0;

        let mut dpi_x: u32 = 96;
        let mut dpi_y: u32 = 96;
        let _ = GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
        let dpi_scale = (dpi_x.max(96) as f32) / 96.0;

        let end = info
            .szDevice
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(info.szDevice.len());
        let dev_name = String::from_utf16_lossy(&info.szDevice[..end]);

        let edid = ctx.edid_map.get(&dev_name);
        let physical_mm = edid.and_then(|e| e.physical_mm).unwrap_or(PhysicalSizeMm {
            width_mm: (width as f32 / dpi_x.max(96) as f32) * 25.4,
            height_mm: (height as f32 / dpi_y.max(96) as f32) * 25.4,
        });
        let display_name = edid
            .and_then(|e| e.friendly_name.clone())
            .unwrap_or_else(|| dev_name.clone());

        ctx.displays.push(DisplayDescriptor {
            display_id: edid
                .and_then(|e| e.stable_id.clone())
                .unwrap_or_else(|| dev_name.clone()),
            name: display_name,
            primary,
            logical_rect: LogicalRect {
                x: rc.left,
                y: rc.top,
                width,
                height,
            },
            dpi_scale,
            physical_mm,
        });
    }
    BOOL(1)
}

pub fn enumerate_displays() -> Result<Vec<DisplayDescriptor>> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let mut ctx = EnumContext {
            displays: Vec::new(),
            edid_map: query_edid_map(),
        };
        let ok = EnumDisplayMonitors(
            None,
            None,
            Some(enum_monitor_cb),
            LPARAM(&mut ctx as *mut EnumContext as isize),
        );
        if !ok.as_bool() {
            return Err(DriverError::Platform("EnumDisplayMonitors failed".into()));
        }
        Ok(ctx.displays)
    }
}

/// Returns the executable file name of the currently focused Windows application.
pub fn foreground_app() -> Option<String> {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            return None;
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return None;
        }
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(handle);
        if !ok || len == 0 {
            return None;
        }
        let full = String::from_utf16_lossy(&buf[..len as usize]);
        Path::new(&full)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
    }
}

/// Returns `true` when the currently focused Windows window covers an entire monitor
/// (e.g. exclusive/borderless fullscreen game or video), ignoring desktop and taskbar shells.
pub fn is_foreground_fullscreen() -> bool {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() || hwnd == GetDesktopWindow() || hwnd == GetShellWindow() {
            return false;
        }
        let mut cls = [0u16; 64];
        let cls_len = GetClassNameW(hwnd, &mut cls);
        if cls_len > 0 {
            let class_name = String::from_utf16_lossy(&cls[..cls_len as usize]);
            if matches!(
                class_name.as_str(),
                "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
            ) {
                return false;
            }
        }
        let mut win_rect = RECT::default();
        if GetWindowRect(hwnd, &mut win_rect).is_err() {
            return false;
        }
        let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(hmon, &mut mi).as_bool() {
            return false;
        }
        // Normal maximized windows (with a title bar / sizing frame) can cover `rcMonitor`
        // when the Windows taskbar is set to auto-hide; do not misclassify them as fullscreen.
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        if IsZoomed(hwnd).as_bool() && (style & (WS_CAPTION.0 | WS_THICKFRAME.0)) != 0 {
            return false;
        }
        let m = mi.rcMonitor;
        win_rect.left <= m.left
            && win_rect.top <= m.top
            && win_rect.right >= m.right
            && win_rect.bottom >= m.bottom
    }
}

/// Returns `true` when this Windows process is running elevated (Administrator / SYSTEM token),
/// enabling `SendInput` into elevated apps and UAC prompts without UIPI drops.
pub fn is_process_elevated() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut ret_len: u32 = 0;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elevation as *mut _ as *mut _),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && elevation.TokenIsElevated != 0
    }
}

/// Returns `true` when the active Windows session is actually locked (not merely displaying
/// a UAC secure-desktop elevation prompt).
pub fn is_screen_locked() -> bool {
    unsafe {
        let mut ptr = windows::core::PWSTR::null();
        let mut bytes: u32 = 0;
        if WTSQuerySessionInformationW(
            Some(WTS_CURRENT_SERVER_HANDLE),
            WTS_CURRENT_SESSION,
            WTSSessionInfoEx,
            &mut ptr,
            &mut bytes,
        )
        .is_ok()
            && !ptr.0.is_null()
            && (bytes as usize) >= size_of::<WTSINFOEXW>()
        {
            let info = &*(ptr.0 as *const WTSINFOEXW);
            let locked = info.Level == 1
                && info.Data.WTSInfoExLevel1.SessionFlags == WTS_SESSIONSTATE_LOCK as i32;
            WTSFreeMemory(ptr.0 as *mut _);
            return locked;
        }
        if !ptr.0.is_null() {
            WTSFreeMemory(ptr.0 as *mut _);
        }
        false
    }
}

/// Locks the Windows workstation immediately via `LockWorkStation()`.
pub fn lock_screen() -> Result<()> {
    unsafe {
        LockWorkStation().map_err(|e| DriverError::Platform(format!("LockWorkStation failed: {e}")))
    }
}

/// Active Windows `SetWinEventHook(EVENT_SYSTEM_FOREGROUND)` notification observer.
pub struct WinForegroundWatchHandle {
    thread_id: u32,
    join: Option<std::thread::JoinHandle<()>>,
}

impl Drop for WinForegroundWatchHandle {
    fn drop(&mut self) {
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_QUIT};
        if self.thread_id != 0 {
            unsafe {
                let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
    }
}

/// Starts a native `SetWinEventHook` listener firing `on_change` immediately whenever
/// the Windows foreground window changes (zero polling overhead when idle).
pub fn start_foreground_watcher<F: Fn() + Send + Sync + 'static>(
    on_change: F,
) -> Option<WinForegroundWatchHandle> {
    use std::cell::RefCell;
    use std::sync::mpsc;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, GetMessageW, TranslateMessage, EVENT_SYSTEM_FOREGROUND, MSG,
        WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
    };

    thread_local! {
        static FG_CALLBACK: RefCell<Option<Box<dyn Fn() + Send + Sync>>> = const { RefCell::new(None) };
    }

    unsafe extern "system" fn win_event_proc(
        _hook: HWINEVENTHOOK,
        _event: u32,
        _hwnd: HWND,
        _id_object: i32,
        _id_child: i32,
        _event_thread: u32,
        _event_time: u32,
    ) {
        FG_CALLBACK.with(|cell| {
            if let Some(cb) = cell.borrow().as_ref() {
                cb();
            }
        });
    }

    let (tid_tx, tid_rx) = mpsc::channel::<Option<u32>>();
    let join = std::thread::Builder::new()
        .name("rimless-win-fg-watch".into())
        .spawn(move || {
            let tid = unsafe { GetCurrentThreadId() };
            FG_CALLBACK.with(|cell| {
                *cell.borrow_mut() = Some(Box::new(on_change));
            });
            let hook = unsafe {
                SetWinEventHook(
                    EVENT_SYSTEM_FOREGROUND,
                    EVENT_SYSTEM_FOREGROUND,
                    None,
                    Some(win_event_proc),
                    0,
                    0,
                    WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                )
            };
            if hook.is_invalid() {
                FG_CALLBACK.with(|cell| {
                    *cell.borrow_mut() = None;
                });
                let _ = tid_tx.send(None);
                return;
            }
            let _ = tid_tx.send(Some(tid));
            let mut msg = MSG::default();
            unsafe {
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                let _ = UnhookWinEvent(hook);
            }
            FG_CALLBACK.with(|cell| {
                *cell.borrow_mut() = None;
            });
        })
        .ok()?;

    match tid_rx.recv().ok().flatten() {
        Some(thread_id) => Some(WinForegroundWatchHandle {
            thread_id,
            join: Some(join),
        }),
        None => {
            let _ = join.join();
            None
        }
    }
}
