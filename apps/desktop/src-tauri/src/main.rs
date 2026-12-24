#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ipc;

use std::path::PathBuf;
use std::process::Command;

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
        Err(err) => Err(format!(
            "Daemon unreachable at {} ({err})",
            path.display()
        )),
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
    x_mm: f32,
    y_mm: f32,
) -> Result<serde_json::Value, String> {
    call_daemon(IpcRequest::SetDisplayOrigin {
        host_id,
        display_id,
        origin_mm: CanvasPointMm { x_mm, y_mm },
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
async fn stop_daemon() -> Result<serde_json::Value, String> {
    call_daemon(IpcRequest::Shutdown).await
}

/// Locates the `rimless` daemon binary alongside the desktop app or in Cargo target / PATH,
/// and spawns `rimless start --pair-code <code>` in the background.
#[tauri::command]
async fn start_daemon(pair_code: String) -> Result<String, String> {
    let bin = resolve_daemon_binary();
    let code = if pair_code.trim().is_empty() {
        "123456".to_owned()
    } else {
        pair_code.trim().to_owned()
    };

    Command::new(&bin)
        .args(["start", "--pair-code", &code, "--gesture-mode", "multitouch"])
        .spawn()
        .map_err(|err| format!("Failed to spawn '{}' ({err})", bin.display()))?;

    Ok(format!("Spawned Rimless mesh daemon ({})", bin.display()))
}

fn resolve_daemon_binary() -> PathBuf {
    let exe_name = if cfg!(windows) {
        "rimless.exe"
    } else {
        "rimless"
    };

    if let Ok(cur) = std::env::current_exe() {
        if let Some(dir) = cur.parent() {
            let sibling = dir.join(exe_name);
            if sibling.exists() {
                return sibling;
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

/// Opens (or focuses) the on-demand React/SVG settings & 2D desk layout WebView window.
/// Closing the window completely destroys the WebView so only the lightweight Rust tray remains.
fn open_or_focus_settings(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("settings") {
        let _ = win.show();
        let _ = win.set_focus();
        return;
    }

    let _ = WebviewWindowBuilder::new(app, "settings", WebviewUrl::App("index.html".into()))
        .title("Rimless — Desk Layout & Mesh Control")
        .inner_size(1140.0, 740.0)
        .min_inner_size(900.0, 620.0)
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
            start_daemon,
            stop_daemon,
        ])
        .setup(|app| {
            let open_item =
                MenuItem::with_id(app, "open", "Open Desk Layout & Settings", true, None::<&str>)?;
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
            let quit_item = MenuItem::with_id(app, "quit", "Quit Rimless Tray", true, None::<&str>)?;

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
                        let _ = Command::new(bin)
                            .args(["start", "--pair-code", "123456", "--gesture-mode", "multitouch"])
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

            // Open the settings window once on explicit dev launch or when user runs the app directly;
            // closing it destroys the WebView while keeping the pure Rust tray resident!
            open_or_focus_settings(app.handle());

            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building Rimless desktop application");

    app.run(|_app_handle, event| {
        // Keep the lightweight Rust tray alive when the on-demand WebView window is closed.
        if let RunEvent::ExitRequested { api, code, .. } = event {
            if code.is_none() {
                api.prevent_exit();
            }
        }
    });
}
