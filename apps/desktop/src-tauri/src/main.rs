#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ipc;

use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn daemon_command(bin: &PathBuf) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(bin);
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder};

use crate::ipc::{default_ipc_path, send_ipc_request, CanvasPointMm, IpcRequest, IpcResponse};

async fn call_daemon(request: IpcRequest) -> Result<serde_json::Value, String> {
    let path = default_ipc_path();
    match send_ipc_request(&path, &request).await {
        Ok(IpcResponse::Ok { snapshot, message }) => Ok(serde_json::json!({
            "snapshot": snapshot,
            "message": message,
        })),
        Ok(IpcResponse::Error { message }) => Err(message),
        Err(err) => Err(format!("Daemon unreachable at {} ({err})", path.display())),
    }
}

#[tauri::command]
async fn get_status() -> Result<serde_json::Value, String> {
    call_daemon(IpcRequest::Status).await
}

#[tauri::command]
async fn switch_host(target_host_id: Option<String>) -> Result<serde_json::Value, String> {
    call_daemon(IpcRequest::SwitchHost { target_host_id }).await
}

#[tauri::command]
async fn set_cursor_lock(locked: Option<bool>) -> Result<serde_json::Value, String> {
    call_daemon(IpcRequest::SetCursorLock { locked }).await
}

#[tauri::command]
async fn set_display_origin(
    host_id: String,
    display_id: String,
    x: f32,
    y: f32,
) -> Result<serde_json::Value, String> {
    call_daemon(IpcRequest::SetDisplayOrigin {
        host_id,
        display_id,
        origin_mm: CanvasPointMm { x, y },
    })
    .await
}

#[tauri::command]
async fn set_edge_push_px(px: f32) -> Result<serde_json::Value, String> {
    call_daemon(IpcRequest::SetEdgePushPx { px }).await
}

#[tauri::command]
async fn set_gesture_mode(mode: String) -> Result<serde_json::Value, String> {
    call_daemon(IpcRequest::SetGestureMode { mode }).await
}

#[tauri::command]
async fn set_key_rules(key_rules: serde_json::Value) -> Result<serde_json::Value, String> {
    call_daemon(IpcRequest::SetKeyRules { key_rules }).await
}

#[tauri::command]
async fn set_scroll_profiles(
    mouse_wheel: serde_json::Value,
    trackpad: serde_json::Value,
) -> Result<serde_json::Value, String> {
    call_daemon(IpcRequest::SetScrollProfiles {
        mouse_wheel,
        trackpad,
    })
    .await
}

#[tauri::command]
async fn set_safety(
    edge_push_px: Option<f32>,
    shake_to_recall: Option<bool>,
    prevent_fullscreen_crossing: Option<bool>,
    normalize_pointer_speed: Option<bool>,
) -> Result<serde_json::Value, String> {
    call_daemon(IpcRequest::SetSafety {
        edge_push_px,
        shake_to_recall,
        prevent_fullscreen_crossing,
        normalize_pointer_speed,
    })
    .await
}

#[tauri::command]
async fn set_hotkeys(hotkeys: serde_json::Value) -> Result<serde_json::Value, String> {
    call_daemon(IpcRequest::SetHotkeys { hotkeys }).await
}

#[tauri::command]
async fn set_pair_code(pair_code: String) -> Result<serde_json::Value, String> {
    call_daemon(IpcRequest::SetPairCode { pair_code }).await
}

#[tauri::command]
async fn connect_peer(addr: String) -> Result<serde_json::Value, String> {
    call_daemon(IpcRequest::ConnectPeer { addr }).await
}

#[tauri::command]
async fn approve_peer(host_id: Option<String>) -> Result<serde_json::Value, String> {
    call_daemon(IpcRequest::ApprovePeer { host_id }).await
}

#[tauri::command]
async fn reject_peer(host_id: String) -> Result<serde_json::Value, String> {
    call_daemon(IpcRequest::RejectPeer { host_id }).await
}

#[tauri::command]
async fn revoke_peer(host_id: String) -> Result<serde_json::Value, String> {
    call_daemon(IpcRequest::RevokePeer { host_id }).await
}

#[tauri::command]
async fn reset_layout() -> Result<serde_json::Value, String> {
    call_daemon(IpcRequest::ResetLayout).await
}

#[tauri::command]
async fn stop_daemon() -> Result<serde_json::Value, String> {
    let reply = call_daemon(IpcRequest::Shutdown).await?;
    // Wait briefly until the daemon finishes tearing down its IPC endpoint and TCP port so an
    // immediate restart (e.g. changing pairing code) never races on the socket or port 24820.
    let path = default_ipc_path();
    for _ in 0..30 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        if send_ipc_request(&path, &IpcRequest::Status).await.is_err() {
            break;
        }
    }
    Ok(reply)
}

/// Spawns `rimless start` in the background using either the explicitly provided pair code
/// or the pair code already persisted in `config.json`.
#[tauri::command]
async fn start_daemon(pair_code: Option<String>) -> Result<String, String> {
    let bin = resolve_daemon_binary();
    let mut cmd = daemon_command(&bin);
    cmd.args(["start", "--gesture-mode", "multitouch"]);
    if let Some(code) = pair_code
        .as_deref()
        .map(str::trim)
        .filter(|c| !c.is_empty())
    {
        cmd.args(["--pair-code", code]);
    }
    cmd.spawn()
        .map_err(|err| format!("Failed to spawn '{}' ({err})", bin.display()))?;

    Ok(format!("Spawned Rimless mesh daemon ({})", bin.display()))
}

/// Triggers the native macOS Accessibility prompt and opens Privacy -> Accessibility settings.
#[tauri::command]
async fn request_accessibility() -> Result<String, String> {
    let bin = resolve_daemon_binary();
    let out = daemon_command(&bin)
        .arg("prompt-accessibility")
        .output()
        .map_err(|err| format!("Failed to invoke '{}' ({err})", bin.display()))?;

    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("open")
            .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
            .spawn();
    }

    let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    Ok(if text.is_empty() {
        "Opened OS Accessibility settings".into()
    } else {
        text
    })
}

/// Opens macOS Privacy & Security -> Input Monitoring directly (no-op on Windows).
#[tauri::command]
async fn open_input_monitoring_settings() -> Result<String, String> {
    #[cfg(target_os = "macos")]
    {
        let bin = resolve_daemon_binary();
        let _ = Command::new(&bin).arg("prompt-accessibility").spawn();
        let _ = Command::new("open")
            .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent")
            .spawn();
        Ok("Opened macOS Input Monitoring settings".into())
    }
    #[cfg(not(target_os = "macos"))]
    {
        Ok("Input Monitoring permission is only required on macOS".into())
    }
}

/// Installs and activates OS auto-start & firewall rules (macOS LaunchAgent + launchctl;
/// Windows Defender Firewall allow rule + elevated Task Scheduler logon task).
#[tauri::command]
async fn install_autostart(pair_code: Option<String>) -> Result<String, String> {
    let bin = resolve_daemon_binary();
    let mut cmd = daemon_command(&bin);
    cmd.args(["install-service", "--role", "start", "--apply"]);
    if let Some(code) = pair_code
        .as_deref()
        .map(str::trim)
        .filter(|c| !c.is_empty())
    {
        cmd.args(["--pair-code", code]);
    }
    let out = cmd
        .output()
        .map_err(|err| format!("Failed to run install-service ({err})"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        Err(if stderr.is_empty() {
            "install-service exited with non-zero status".into()
        } else {
            stderr
        })
    }
}

/// Removes the installed macOS LaunchAgent or Windows auto-start Scheduled Task & Firewall rule.
#[tauri::command]
async fn uninstall_autostart() -> Result<String, String> {
    let bin = resolve_daemon_binary();
    let out = daemon_command(&bin)
        .arg("uninstall-service")
        .output()
        .map_err(|err| format!("Failed to run uninstall-service ({err})"))?;
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn resolve_daemon_binary() -> PathBuf {
    let candidates_in_dir: &[&str] = if cfg!(windows) {
        &["rimless.exe", "rimless-x86_64-pc-windows-msvc.exe"]
    } else if cfg!(target_arch = "aarch64") {
        &["rimless", "rimless-aarch64-apple-darwin"]
    } else {
        &["rimless", "rimless-x86_64-apple-darwin"]
    };

    let exe_name = if cfg!(windows) {
        "rimless.exe"
    } else {
        "rimless"
    };

    if let Ok(cur) = std::env::current_exe() {
        if let Some(dir) = cur.parent() {
            for name in candidates_in_dir {
                let sibling = dir.join(name);
                if sibling.exists() {
                    return sibling;
                }
            }
            // Also search ancestor workspace `target/{release,debug}` so launching directly from
            // `apps/desktop/src-tauri/target/release/rimless-desktop(.exe)` works regardless of CWD
            // (e.g. Explorer double-click, Start Menu shortcut, or Windows Task Scheduler).
            for anc in dir.ancestors().skip(1).take(6) {
                for rel in ["target/release", "target/debug"] {
                    let candidate = anc.join(rel).join(exe_name);
                    if candidate.exists() {
                        return candidate;
                    }
                }
            }
        }
    }

    for candidate in [
        PathBuf::from("../../../target/release").join(exe_name),
        PathBuf::from("../../../target/debug").join(exe_name),
        PathBuf::from("target/release").join(exe_name),
        PathBuf::from("target/debug").join(exe_name),
    ] {
        if candidate.exists() {
            return candidate;
        }
    }

    PathBuf::from(exe_name)
}

/// Ensures the background `rimless` mesh daemon is running when the desktop app starts.
fn ensure_daemon_running() {
    tauri::async_runtime::spawn(async {
        if call_daemon(IpcRequest::Status).await.is_ok() {
            return;
        }
        let bin = resolve_daemon_binary();
        let _ = daemon_command(&bin)
            .args(["start", "--gesture-mode", "multitouch"])
            .spawn();
    });
}

/// Opens (or focuses) the on-demand React/SVG settings & 2D desk layout WebView window.
/// Closing the window completely destroys the WebView so only the lightweight Rust tray remains.
fn open_or_focus_settings(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("settings") {
        let _ = win.show();
        let _ = win.set_focus();
        return;
    }

    let _ = WebviewWindowBuilder::new(app, "settings", WebviewUrl::App("index.html".into()))
        .title("Rimless")
        .inner_size(1060.0, 740.0)
        .min_inner_size(860.0, 600.0)
        .center()
        .build();
}

fn main() {
    let app = tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            get_status,
            switch_host,
            set_cursor_lock,
            set_display_origin,
            set_edge_push_px,
            set_gesture_mode,
            set_key_rules,
            set_scroll_profiles,
            set_safety,
            set_hotkeys,
            set_pair_code,
            connect_peer,
            approve_peer,
            reject_peer,
            revoke_peer,
            reset_layout,
            start_daemon,
            stop_daemon,
            request_accessibility,
            open_input_monitoring_settings,
            install_autostart,
            uninstall_autostart,
        ])
        .setup(|app| {
            let open_item = MenuItem::with_id(
                app,
                "open",
                "Open Desk Layout & Settings",
                true,
                None::<&str>,
            )?;
            let switch_item =
                MenuItem::with_id(app, "switch", "Switch Active Host", true, None::<&str>)?;
            let lock_item =
                MenuItem::with_id(app, "lock", "Toggle Cursor Lock", true, None::<&str>)?;
            let sep1 = PredefinedMenuItem::separator(app)?;
            let start_item =
                MenuItem::with_id(app, "start_daemon", "Start Mesh Daemon", true, None::<&str>)?;
            let stop_item =
                MenuItem::with_id(app, "stop_daemon", "Stop Mesh Daemon", true, None::<&str>)?;
            let sep2 = PredefinedMenuItem::separator(app)?;
            let quit_item =
                MenuItem::with_id(app, "quit", "Quit Rimless Tray", true, None::<&str>)?;

            let menu = Menu::with_items(
                app,
                &[
                    &open_item,
                    &switch_item,
                    &lock_item,
                    &sep1,
                    &start_item,
                    &stop_item,
                    &sep2,
                    &quit_item,
                ],
            )?;

            let icon = Image::from_bytes(include_bytes!("../icons/icon.png"))
                .expect("valid bundled tray PNG icon");

            TrayIconBuilder::with_id("rimless-tray")
                .icon(icon)
                .tooltip("Rimless — One Desk, Zero Borders")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        open_or_focus_settings(tray.app_handle());
                    }
                })
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "open" => open_or_focus_settings(app),
                    "switch" => {
                        tauri::async_runtime::spawn(async {
                            let _ = call_daemon(IpcRequest::SwitchHost {
                                target_host_id: None,
                            })
                            .await;
                        });
                    }
                    "lock" => {
                        tauri::async_runtime::spawn(async {
                            let _ = call_daemon(IpcRequest::SetCursorLock { locked: None }).await;
                        });
                    }
                    "start_daemon" => {
                        let bin = resolve_daemon_binary();
                        let _ = daemon_command(&bin)
                            .args(["start", "--gesture-mode", "multitouch"])
                            .spawn();
                    }
                    "stop_daemon" => {
                        tauri::async_runtime::spawn(async {
                            let _ = call_daemon(IpcRequest::Shutdown).await;
                        });
                    }
                    "quit" => {
                        app.exit(0);
                    }
                    _ => {}
                })
                .build(app)?;

            // Auto-start the local mesh daemon if it is not already running.
            ensure_daemon_running();
            // Open the settings window once on launch; closing it destroys the WebView
            // while keeping the pure Rust tray resident.
            open_or_focus_settings(app.handle());

            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building Rimless desktop application");

    app.run(|_app_handle, event| {
        if let RunEvent::ExitRequested { api, code, .. } = event {
            if code.is_none() {
                api.prevent_exit();
            }
        }
    });
}
