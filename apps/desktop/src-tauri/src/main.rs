#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Builds a command that re-executes this unified single binary in `--daemon` multicall mode
/// (suppressing any transient console window on Windows).
fn daemon_command() -> Command {
    let bin = resolve_daemon_binary();
    #[allow(unused_mut)]
    let mut cmd = Command::new(bin);
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.arg("--daemon");
    cmd
}

/// Inspects process argv and returns the forwarded CLI arguments if this invocation should run
/// the embedded `rimless-daemon` CLI/daemon entrypoint instead of launching the Tauri desktop UI.
///
/// Supported forms:
/// - `<exe> --daemon [subcommand ...]` (defaults to `start` when bare)
/// - `<exe> <daemon-subcommand> ...` (e.g. `start`, `status`, `service-supervisor`, `install-service`)
/// - `<exe> --config <path> ...` / `<exe> --socket <path> ...`
///
/// Desktop-only invocations (no args, `--minimized`, `--tray`, macOS `-psn_*`) return `None`.
fn extract_daemon_cli_args(args: &[OsString]) -> Option<Vec<OsString>> {
    let first = args.get(1)?.to_str()?;
    if first == "--daemon" {
        let mut forwarded = Vec::with_capacity(args.len().max(4));
        forwarded.push(args[0].clone());
        if args.len() > 2 {
            forwarded.extend(args[2..].iter().cloned());
        } else {
            forwarded.push(OsString::from("start"));
        }
        return Some(forwarded);
    }
    if first == "--config" || first == "--socket" || rimless_daemon::is_cli_subcommand(first) {
        return Some(args.to_vec());
    }
    None
}

use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
#[cfg(not(target_os = "macos"))]
use tauri::tray::{MouseButton, MouseButtonState, TrayIconEvent};
use tauri::{AppHandle, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder};

use rimless_daemon::config::{
    ClipboardMode, CrossingModifier, GestureMode, HotkeysConfig, PeerDirection, PeerInputOverride,
};
use rimless_daemon::ipc::{
    default_socket_path as default_ipc_path, send_ipc_request, DisplayOriginUpdate,
    GestureRuleConfig, IpcRequest, IpcResponse, KeyRuleConfig, ScrollProfile,
};

async fn call_daemon(request: IpcRequest) -> Result<serde_json::Value, String> {
    let path = default_ipc_path();
    match send_ipc_request(&path, &request).await {
        Ok(IpcResponse::Ok {
            snapshot,
            message,
            logs,
            activity,
            diagnostics,
        }) => Ok(serde_json::json!({
            "snapshot": snapshot,
            "message": message,
            "logs": logs,
            "activity": activity,
            "diagnostics": diagnostics,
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
async fn set_paused(paused: Option<bool>) -> Result<serde_json::Value, String> {
    call_daemon(IpcRequest::SetPaused { paused }).await
}

#[tauri::command]
async fn set_file_sharing(
    host_id: Option<String>,
    enabled: bool,
) -> Result<serde_json::Value, String> {
    call_daemon(IpcRequest::SetFileSharing { host_id, enabled }).await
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
async fn set_display_origins(
    origins: Vec<DisplayOriginUpdate>,
) -> Result<serde_json::Value, String> {
    call_daemon(IpcRequest::SetDisplayOrigins { origins }).await
}

#[tauri::command]
async fn set_gesture_mode(mode: GestureMode) -> Result<serde_json::Value, String> {
    call_daemon(IpcRequest::SetGestureMode { mode }).await
}

#[tauri::command]
async fn set_gesture_rules(gesture_rules: GestureRuleConfig) -> Result<serde_json::Value, String> {
    call_daemon(IpcRequest::SetGestureRules { gesture_rules }).await
}

#[tauri::command]
async fn set_key_rules(key_rules: KeyRuleConfig) -> Result<serde_json::Value, String> {
    call_daemon(IpcRequest::SetKeyRules { key_rules }).await
}

#[tauri::command]
async fn set_peer_direction(
    host_id: String,
    direction: PeerDirection,
) -> Result<serde_json::Value, String> {
    call_daemon(IpcRequest::SetPeerDirection { host_id, direction }).await
}

#[tauri::command]
async fn set_peer_input_override(
    host_id: String,
    input_override: Option<PeerInputOverride>,
) -> Result<serde_json::Value, String> {
    call_daemon(IpcRequest::SetPeerInputOverride {
        host_id,
        input_override,
    })
    .await
}

#[tauri::command]
async fn set_device_name(
    host_id: Option<String>,
    display_name: String,
) -> Result<serde_json::Value, String> {
    call_daemon(IpcRequest::SetDeviceName {
        host_id,
        display_name,
    })
    .await
}

#[tauri::command]
async fn set_peer_disabled(host_id: String, disabled: bool) -> Result<serde_json::Value, String> {
    call_daemon(IpcRequest::SetPeerDisabled { host_id, disabled }).await
}

#[tauri::command]
async fn set_scroll_profiles(
    mouse_wheel: ScrollProfile,
    trackpad: ScrollProfile,
) -> Result<serde_json::Value, String> {
    call_daemon(IpcRequest::SetScrollProfiles {
        mouse_wheel,
        trackpad,
    })
    .await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn set_safety(
    edge_push_px: Option<f32>,
    dead_corner_mm: Option<f32>,
    switch_delay_ms: Option<u64>,
    double_tap_to_switch: Option<bool>,
    crossing_modifier: Option<CrossingModifier>,
    shake_to_recall: Option<bool>,
    prevent_fullscreen_crossing: Option<bool>,
    normalize_pointer_speed: Option<bool>,
    clipboard_enabled: Option<bool>,
    clipboard_mode: Option<ClipboardMode>,
    clipboard_max_mb: Option<u32>,
    sync_lock_keys: Option<bool>,
    sync_screen_lock: Option<bool>,
    start_minimized: Option<bool>,
    file_save_dir: Option<String>,
) -> Result<serde_json::Value, String> {
    call_daemon(IpcRequest::SetSafety {
        edge_push_px,
        dead_corner_mm,
        switch_delay_ms,
        double_tap_to_switch,
        crossing_modifier,
        shake_to_recall,
        prevent_fullscreen_crossing,
        normalize_pointer_speed,
        clipboard_enabled,
        clipboard_mode,
        clipboard_max_mb,
        sync_lock_keys,
        sync_screen_lock,
        start_minimized,
        file_save_dir,
    })
    .await
}

#[tauri::command]
async fn set_hotkeys(hotkeys: HotkeysConfig) -> Result<serde_json::Value, String> {
    call_daemon(IpcRequest::SetHotkeys { hotkeys }).await
}

#[tauri::command]
async fn set_pair_code(pair_code: String) -> Result<serde_json::Value, String> {
    call_daemon(IpcRequest::SetPairCode { pair_code }).await
}

#[tauri::command]
async fn set_awdl(enabled: bool) -> Result<serde_json::Value, String> {
    call_daemon(IpcRequest::SetAwdl { enabled }).await
}

#[tauri::command]
async fn connect_peer(
    addr: String,
    pair_code: Option<String>,
) -> Result<serde_json::Value, String> {
    call_daemon(IpcRequest::ConnectPeer { addr, pair_code }).await
}

#[tauri::command]
async fn remove_direct_addr(addr: String) -> Result<serde_json::Value, String> {
    call_daemon(IpcRequest::RemoveDirectAddr { addr }).await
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
async fn set_incoming_file_sharing(
    host_id: String,
    enabled: bool,
) -> Result<serde_json::Value, String> {
    call_daemon(IpcRequest::SetIncomingFileSharing { host_id, enabled }).await
}

#[tauri::command]
async fn accept_incoming_file(
    peer_host_id: String,
    transfer_id: u64,
) -> Result<serde_json::Value, String> {
    call_daemon(IpcRequest::AcceptIncomingFile {
        peer_host_id,
        transfer_id,
    })
    .await
}

#[tauri::command]
async fn reject_incoming_file(
    peer_host_id: String,
    transfer_id: u64,
) -> Result<serde_json::Value, String> {
    call_daemon(IpcRequest::RejectIncomingFile {
        peer_host_id,
        transfer_id,
    })
    .await
}

#[tauri::command]
async fn pick_and_send_file(target_host_id: Option<String>) -> Result<serde_json::Value, String> {
    let picked = tokio::task::spawn_blocking(pick_local_file_path)
        .await
        .map_err(|e| format!("file picker failed: {e}"))??;
    let Some(path) = picked else {
        return Ok(serde_json::json!({ "cancelled": true }));
    };
    call_daemon(IpcRequest::SendFile {
        target_host_id,
        path,
    })
    .await
}

#[tauri::command]
async fn pick_file_save_dir() -> Result<serde_json::Value, String> {
    let picked = tokio::task::spawn_blocking(pick_local_folder_path)
        .await
        .map_err(|e| format!("folder picker failed: {e}"))??;
    let Some(dir) = picked else {
        return Ok(serde_json::json!({ "cancelled": true }));
    };
    call_daemon(IpcRequest::SetSafety {
        edge_push_px: None,
        dead_corner_mm: None,
        switch_delay_ms: None,
        double_tap_to_switch: None,
        crossing_modifier: None,
        shake_to_recall: None,
        prevent_fullscreen_crossing: None,
        normalize_pointer_speed: None,
        clipboard_enabled: None,
        clipboard_mode: None,
        clipboard_max_mb: None,
        sync_lock_keys: None,
        sync_screen_lock: None,
        start_minimized: None,
        file_save_dir: Some(dir),
    })
    .await
}

#[tauri::command]
async fn get_logs(
    since_seq: Option<u64>,
    limit: Option<usize>,
) -> Result<serde_json::Value, String> {
    call_daemon(IpcRequest::GetLogs {
        since_seq: since_seq.unwrap_or(0),
        limit: limit.unwrap_or(500),
    })
    .await
}

#[tauri::command]
async fn clear_logs() -> Result<serde_json::Value, String> {
    call_daemon(IpcRequest::ClearLogs).await
}

#[tauri::command]
async fn get_input_activity(
    since_seq: Option<u64>,
    limit: Option<usize>,
    enable_capture: Option<bool>,
) -> Result<serde_json::Value, String> {
    call_daemon(IpcRequest::GetInputActivity {
        since_seq: since_seq.unwrap_or(0),
        limit: limit.unwrap_or(120),
        enable_capture: enable_capture.unwrap_or(false),
    })
    .await
}

#[tauri::command]
async fn export_diagnostics() -> Result<serde_json::Value, String> {
    let reply = call_daemon(IpcRequest::ExportDiagnostics).await?;
    if !reply["diagnostics"]
        .as_str()
        .is_some_and(rimless_daemon::is_public_report)
    {
        return Err("Restart the updated daemon before exporting diagnostics.".into());
    }
    Ok(reply)
}

#[tauri::command]
async fn reset_layout() -> Result<serde_json::Value, String> {
    call_daemon(IpcRequest::ResetLayout).await
}

// Serialize tray and WebView actions, including a quit during initial daemon startup.
static DAEMON_ACTION: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn shutdown_at(path: &std::path::Path) -> Result<serde_json::Value, String> {
    let absent = |e: &std::io::Error| {
        matches!(
            e.kind(),
            std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
        )
    };
    let transient_eof = |e: &std::io::Error| {
        matches!(
            e.kind(),
            std::io::ErrorKind::BrokenPipe
                | std::io::ErrorKind::ConnectionReset
                | std::io::ErrorKind::UnexpectedEof
        )
    };
    let mut reply = None;
    for _ in 0..40 {
        let request = if reply.is_some() {
            IpcRequest::Status
        } else {
            IpcRequest::Shutdown
        };
        match send_ipc_request(path, &request).await {
            Err(e) if absent(&e) => return Ok(reply.unwrap_or(serde_json::Value::Null)),
            Err(e) if transient_eof(&e) => {
                // Daemon may close the socket mid-shutdown before flushing a reply.
                if reply.is_none() {
                    reply = Some(serde_json::Value::Null);
                }
            }
            #[cfg(windows)]
            Err(e) if e.raw_os_error() == Some(231) => {} // ERROR_PIPE_BUSY
            Err(e) => return Err(e.to_string()),
            Ok(IpcResponse::Error { .. }) if reply.is_some() => {
                // After Shutdown is acknowledged, the daemon drops its command queue before
                // unlinking the socket; keep polling until the socket disappears.
            }
            Ok(IpcResponse::Error { message }) => return Err(message),
            Ok(IpcResponse::Ok { message, .. }) if reply.is_none() => {
                reply = Some(serde_json::json!({ "message": message }));
            }
            Ok(_) => {}
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Err("Rimless is still running".into())
}

#[tauri::command]
async fn stop_daemon() -> Result<serde_json::Value, String> {
    let _guard = DAEMON_ACTION.lock().await;
    tokio::time::timeout(Duration::from_secs(4), shutdown_at(&default_ipc_path()))
        .await
        .map_err(|_| "Timed out stopping Rimless".to_string())?
}

// Bound the entire wait, including any pipe retries and slow status replies.
async fn wait_for_daemon(budget: Duration, interval: Duration) -> bool {
    tokio::time::timeout(budget, async {
        while get_status().await.is_err() {
            tokio::time::sleep(interval).await;
        }
    })
    .await
    .is_ok()
}

/// Read the saved pairing code in the child. Never expose it via the process list.
#[tauri::command]
async fn start_daemon() -> Result<String, String> {
    let _guard = DAEMON_ACTION.lock().await;
    if get_status().await.is_ok() {
        return Ok("Rimless is already running".into());
    }
    let bin = resolve_daemon_binary();
    let mut cmd = daemon_command();
    cmd.arg("start");
    let mut child = cmd
        .spawn()
        .map_err(|err| format!("Failed to spawn '{}' ({err})", bin.display()))?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });

    if wait_for_daemon(Duration::from_secs(5), Duration::from_millis(50)).await {
        return Ok("Rimless started".into());
    }
    Err("Timed out starting Rimless".into())
}

/// Triggers the native macOS Accessibility prompt and opens Privacy -> Accessibility settings.
#[tauri::command]
async fn request_accessibility() -> Result<String, String> {
    let bin = resolve_daemon_binary();
    let out = tokio::task::spawn_blocking(move || {
        daemon_command()
            .arg("prompt-accessibility")
            .output()
            .map_err(|err| format!("Failed to invoke '{}' ({err})", bin.display()))
    })
    .await
    .map_err(|err| format!("Failed to join accessibility check ({err})"))??;

    #[cfg(target_os = "macos")]
    {
        if let Ok(mut child) = Command::new("open")
            .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
            .spawn()
        {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
    }

    let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    Ok(if text.is_empty() {
        "Opened OS Accessibility settings".into()
    } else {
        text
    })
}

#[tauri::command]
fn release_platform() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Some("mac-arm64"),
        ("macos", "x86_64") => Some("mac-x64"),
        ("windows", "x86_64") => Some("windows-x64"),
        _ => None,
    }
}

/// User-triggered only. Never pass a URL supplied by a discovered peer to the OS.
#[tauri::command]
fn open_releases() -> Result<(), String> {
    const RELEASES: &str = "https://github.com/kasaahx/rimless/releases";
    #[cfg(windows)]
    let mut browser = {
        let mut cmd = Command::new("rundll32.exe");
        cmd.creation_flags(CREATE_NO_WINDOW)
            .arg("url.dll,FileProtocolHandler");
        cmd
    };
    #[cfg(target_os = "macos")]
    let mut browser = Command::new("/usr/bin/open");
    #[cfg(not(any(windows, target_os = "macos")))]
    let mut browser = Command::new("xdg-open");
    let mut child = browser
        .arg(RELEASES)
        .spawn()
        .map_err(|err| err.to_string())?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// Opens macOS Privacy & Security -> Input Monitoring directly (no-op on Windows).
#[tauri::command]
async fn open_input_monitoring_settings() -> Result<String, String> {
    #[cfg(target_os = "macos")]
    {
        if let Ok(mut child) = daemon_command().arg("prompt-accessibility").spawn() {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
        if let Ok(mut child) = Command::new("open")
            .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent")
            .spawn()
        {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
        Ok("Opened macOS Input Monitoring settings".into())
    }
    #[cfg(not(target_os = "macos"))]
    {
        Ok("Input Monitoring permission is only required on macOS".into())
    }
}

#[cfg(windows)]
fn set_login_ui(enabled: bool) -> Result<(), String> {
    // HKCU keeps WebView2 at normal integrity. Only the separate supervisor runs elevated.
    let mut reg = Command::new("reg.exe");
    reg.creation_flags(CREATE_NO_WINDOW);
    reg.args([
        if enabled { "add" } else { "delete" },
        r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
        "/v",
        "Rimless",
        "/f",
    ]);
    if enabled {
        reg.args([
            "/t",
            "REG_SZ",
            "/d",
            &format!(r#""{}" --login"#, resolve_daemon_binary().display()),
        ]);
    }
    let out = reg.output().map_err(|err| err.to_string())?;
    if !out.status.success() && enabled {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned());
    }
    Ok(())
}

/// Returns whether OS login auto-start is currently installed for Rimless.
#[tauri::command]
async fn get_autostart_status() -> Result<bool, String> {
    tokio::task::spawn_blocking(|| {
        #[cfg(target_os = "macos")]
        {
            let home = std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("."));
            Ok(home
                .join("Library/LaunchAgents/io.github.kasaahx.rimless.plist")
                .exists())
        }
        #[cfg(windows)]
        {
            let mut reg = Command::new("reg.exe");
            reg.creation_flags(CREATE_NO_WINDOW).args([
                "query",
                r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
                "/v",
                "Rimless",
            ]);
            if reg.output().is_ok_and(|o| o.status.success()) {
                return Ok(true);
            }
            let mut sch = Command::new("schtasks.exe");
            sch.creation_flags(CREATE_NO_WINDOW)
                .args(["/Query", "/TN", "RimlessMeshDaemon"]);
            Ok(sch.output().is_ok_and(|o| o.status.success()))
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            Ok(false)
        }
    })
    .await
    .map_err(|err| format!("Failed to query autostart status ({err})"))?
}

/// Installs and activates OS auto-start & firewall rules (macOS LaunchAgent + launchctl;
/// Windows Defender Firewall allow rule + elevated Task Scheduler logon task).
#[tauri::command]
async fn install_autostart() -> Result<String, String> {
    tokio::task::spawn_blocking(|| {
        let mut cmd = daemon_command();
        cmd.args(["install-service", "--role", "start", "--desktop", "--apply"]);
        let out = cmd
            .output()
            .map_err(|err| format!("Failed to run install-service ({err})"))?;
        if out.status.success() {
            #[cfg(windows)]
            set_login_ui(true)?;
            Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
        } else {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
            Err(if stderr.is_empty() {
                "install-service exited with non-zero status".into()
            } else {
                stderr
            })
        }
    })
    .await
    .map_err(|err| format!("Failed to join install-service ({err})"))?
}

/// Removes the installed macOS LaunchAgent or Windows auto-start Scheduled Task & Firewall rule.
#[tauri::command]
async fn uninstall_autostart() -> Result<String, String> {
    tokio::task::spawn_blocking(|| {
        let out = daemon_command()
            .arg("uninstall-service")
            .output()
            .map_err(|err| format!("Failed to run uninstall-service ({err})"))?;
        if !out.status.success() {
            return Err("Could not disable login startup".into());
        }
        #[cfg(windows)]
        set_login_ui(false)?;
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    })
    .await
    .map_err(|err| format!("Failed to join uninstall-service ({err})"))?
}

/// Returns the path to this unified single-binary executable for multicall daemon spawning.
fn resolve_daemon_binary() -> PathBuf {
    std::env::current_exe().unwrap_or_else(|_| {
        PathBuf::from(if cfg!(windows) {
            "rimless-desktop.exe"
        } else {
            "rimless-desktop"
        })
    })
}

fn is_truthy_env(value: Option<&str>) -> bool {
    value.is_some_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}

fn should_restart_daemon_on_launch() -> bool {
    is_truthy_env(std::env::var("RIMLESS_RESTART_DAEMON").ok().as_deref())
}

/// Ensures the background `rimless` mesh daemon is running when the desktop app starts.
fn ensure_daemon_running(login: bool) {
    let restart = !login && should_restart_daemon_on_launch();
    tauri::async_runtime::spawn(async move {
        // Give the elevated logon task up to five seconds to claim the pipe.
        if cfg!(windows)
            && login
            && wait_for_daemon(Duration::from_secs(5), Duration::from_millis(125)).await
        {
            return;
        }
        if restart {
            if let Err(err) = stop_daemon().await {
                eprintln!("Failed to stop previous Rimless daemon before restart: {err}");
            }
        }
        if let Err(err) = start_daemon().await {
            eprintln!("{err}");
        }
    });
}

fn pick_local_file_path() -> Result<Option<String>, String> {
    #[cfg(target_os = "macos")]
    {
        let out = Command::new("osascript")
            .args([
                "-e",
                r#"POSIX path of (choose file with prompt "Select a file to send via Rimless")"#,
            ])
            .output()
            .map_err(|e| format!("failed to open file picker: {e}"))?;
        if !out.status.success() {
            return Ok(None);
        }
        let path = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        Ok((!path.is_empty()).then_some(path))
    }
    #[cfg(target_os = "windows")]
    {
        let script = "Add-Type -AssemblyName System.Windows.Forms; $d = New-Object System.Windows.Forms.OpenFileDialog; $d.Title = 'Select a file to send via Rimless'; if ($d.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) { Write-Output $d.FileName }";
        let mut cmd = Command::new("powershell");
        cmd.creation_flags(CREATE_NO_WINDOW);
        let out = cmd
            .args(["-STA", "-NoProfile", "-Command", script])
            .output()
            .map_err(|e| format!("failed to open file picker: {e}"))?;
        if !out.status.success() {
            return Ok(None);
        }
        let path = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        Ok((!path.is_empty()).then_some(path))
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        Ok(None)
    }
}

fn pick_local_folder_path() -> Result<Option<String>, String> {
    #[cfg(target_os = "macos")]
    {
        let out = Command::new("osascript")
            .args([
                "-e",
                r#"POSIX path of (choose folder with prompt "Select download folder for Rimless files")"#,
            ])
            .output()
            .map_err(|e| format!("failed to open folder picker: {e}"))?;
        if !out.status.success() {
            return Ok(None);
        }
        let path = String::from_utf8_lossy(&out.stdout)
            .trim()
            .trim_end_matches('/')
            .to_owned();
        Ok((!path.is_empty()).then_some(path))
    }
    #[cfg(target_os = "windows")]
    {
        let script = "Add-Type -AssemblyName System.Windows.Forms; $d = New-Object System.Windows.Forms.FolderBrowserDialog; $d.Description = 'Select download folder for Rimless files'; if ($d.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) { Write-Output $d.SelectedPath }";
        let mut cmd = Command::new("powershell");
        cmd.creation_flags(CREATE_NO_WINDOW);
        let out = cmd
            .args(["-STA", "-NoProfile", "-Command", script])
            .output()
            .map_err(|e| format!("failed to open folder picker: {e}"))?;
        if !out.status.success() {
            return Ok(None);
        }
        let path = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        Ok((!path.is_empty()).then_some(path))
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        Ok(None)
    }
}

fn should_start_minimized() -> bool {
    if std::env::args().any(|a| a == "--minimized" || a == "--tray") {
        return true;
    }
    let cfg_path = rimless_daemon::config::DaemonConfig::default_path();
    let Ok(raw) = std::fs::read_to_string(cfg_path) else {
        return false;
    };
    serde_json::from_str::<serde_json::Value>(&raw)
        .ok()
        .and_then(|v| v.get("safety")?.get("start_minimized")?.as_bool())
        .unwrap_or(false)
}

#[cfg(unix)]
static OWNED_UI_SOCKET_INODE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[cfg(unix)]
fn single_instance_socket_path() -> PathBuf {
    default_ipc_path()
        .parent()
        .map(|p| p.join("desktop-ui.sock"))
        .unwrap_or_else(|| PathBuf::from("desktop-ui.sock"))
}

#[cfg(unix)]
fn remove_owned_single_instance_socket() {
    use std::os::unix::fs::MetadataExt;
    let owned_ino = OWNED_UI_SOCKET_INODE.load(std::sync::atomic::Ordering::Acquire);
    if owned_ino == 0 {
        return;
    }
    let sock = single_instance_socket_path();
    if std::fs::metadata(&sock).is_ok_and(|m| m.ino() == owned_ino) {
        let _ = std::fs::remove_file(&sock);
    }
}

#[cfg(windows)]
fn single_instance_pipe_name() -> String {
    let user = std::env::var("USERNAME")
        .unwrap_or_else(|_| "user".into())
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect::<String>();
    format!(r"\\.\pipe\rimless-desktop-ui-{user}")
}

/// Checks if another `rimless-desktop` instance is already running; if so, signals it to focus
/// its settings window and returns `true` so this duplicate process can exit immediately.
fn notify_existing_instance_if_running() -> bool {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::net::UnixStream;
        let sock = single_instance_socket_path();
        if let Ok(mut stream) = UnixStream::connect(&sock) {
            let _ = stream.write_all(b"FOCUS\n");
            return true;
        }
        false
    }
    #[cfg(windows)]
    {
        use std::fs::OpenOptions;
        use std::io::Write;
        let pipe_name = single_instance_pipe_name();
        for _ in 0..8 {
            match OpenOptions::new().write(true).open(&pipe_name) {
                Ok(mut pipe) => {
                    let _ = pipe.write_all(b"FOCUS\n");
                    return true;
                }
                Err(e) if e.raw_os_error() == Some(231) => {
                    // ERROR_PIPE_BUSY: wait briefly for the running instance to re-arm.
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(_) => return false,
            }
        }
        false
    }
}

/// Spawns a lightweight background listener that wakes & focuses the settings window whenever
/// a second `rimless-desktop` instance is launched (single-instance Deskflow/macOS behavior).
fn spawn_single_instance_listener(app: AppHandle) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let sock = single_instance_socket_path();
        if let Some(parent) = sock.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        tauri::async_runtime::spawn(async move {
            let listener = match tokio::net::UnixListener::bind(&sock) {
                Ok(l) => l,
                Err(err) if err.kind() == std::io::ErrorKind::AddrInUse => {
                    // Only unlink stale socket files when no live listener accepts connections.
                    match std::os::unix::net::UnixStream::connect(&sock) {
                        Ok(mut stream) => {
                            use std::io::Write;
                            let _ = stream.write_all(b"FOCUS\n");
                            app.exit(0);
                            return;
                        }
                        Err(e)
                            if matches!(
                                e.kind(),
                                std::io::ErrorKind::ConnectionRefused
                                    | std::io::ErrorKind::NotFound
                            ) =>
                        {
                            let _ = std::fs::remove_file(&sock);
                            match tokio::net::UnixListener::bind(&sock) {
                                Ok(l) => l,
                                Err(_) => return,
                            }
                        }
                        Err(_) => return,
                    }
                }
                Err(_) => return,
            };
            if let Ok(meta) = std::fs::metadata(&sock) {
                OWNED_UI_SOCKET_INODE.store(meta.ino(), std::sync::atomic::Ordering::Release);
            }
            while let Ok((_stream, _)) = listener.accept().await {
                let handle = app.clone();
                let _ = app.run_on_main_thread(move || {
                    open_or_focus_settings(&handle);
                });
            }
        });
    }
    #[cfg(windows)]
    {
        tauri::async_runtime::spawn(async move {
            use tokio::net::windows::named_pipe::ServerOptions;
            let pipe_name = single_instance_pipe_name();
            let mut opts = ServerOptions::new();
            opts.first_pipe_instance(true);
            let mut server = match opts.create(&pipe_name) {
                Ok(s) => s,
                Err(_) => {
                    if notify_existing_instance_if_running() {
                        app.exit(0);
                    }
                    return;
                }
            };
            loop {
                if server.connect().await.is_ok() {
                    let handle = app.clone();
                    let _ = app.run_on_main_thread(move || {
                        open_or_focus_settings(&handle);
                    });
                }
                loop {
                    match ServerOptions::new().create(&pipe_name) {
                        Ok(next) => {
                            server = next;
                            break;
                        }
                        Err(_) => {
                            tokio::time::sleep(Duration::from_millis(500)).await;
                        }
                    }
                }
            }
        });
    }
}

/// Opens (or focuses) the on-demand React/SVG settings & 2D desk layout WebView window.
/// Closing the window completely destroys the WebView so only the lightweight Rust tray remains.
fn open_or_focus_settings(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("settings") {
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
        return;
    }

    let _ = WebviewWindowBuilder::new(app, "settings", WebviewUrl::App("index.html".into()))
        .title("Rimless")
        .inner_size(1120.0, 760.0)
        .min_inner_size(880.0, 600.0)
        .center()
        .build();
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum SharingStatus {
    #[default]
    Stopped,
    Waiting,
    Connected,
    Paused,
    NeedsAttention,
}

impl SharingStatus {
    fn from_reply(reply: &serde_json::Value) -> Self {
        let Some(s) = reply.get("snapshot").filter(|s| s.is_object()) else {
            return Self::Stopped;
        };
        if s["paused"] == true {
            Self::Paused
        } else if s["capture_active"] == false {
            Self::NeedsAttention
        } else if s["connected"] == true {
            Self::Connected
        } else {
            Self::Waiting
        }
    }

    fn label(self, english: bool) -> &'static str {
        let (zh, en) = match self {
            Self::Stopped => ("服务已停止", "Service stopped"),
            Self::Waiting => ("等待设备连接", "Waiting for devices"),
            Self::Connected => ("已连接", "Connected"),
            Self::Paused => ("共享已暂停", "Sharing paused"),
            Self::NeedsAttention => ("请检查输入权限", "Check input permissions"),
        };
        if english {
            en
        } else {
            zh
        }
    }

    fn icon(self) -> tauri::Result<Image<'static>> {
        let bytes: &'static [u8] = match self {
            Self::Connected => include_bytes!("../icons/tray-connected.png"),
            Self::Waiting => include_bytes!("../icons/tray-waiting.png"),
            Self::Paused => include_bytes!("../icons/tray-paused.png"),
            Self::Stopped => include_bytes!("../icons/tray-stopped.png"),
            Self::NeedsAttention => include_bytes!("../icons/tray-attention.png"),
        };
        let img = Image::from_bytes(bytes)?;
        #[cfg(windows)]
        if windows_uses_light_taskbar() {
            let (w, h) = (img.width(), img.height());
            let mut pixels = img.rgba().to_vec();
            for chunk in pixels.chunks_mut(4) {
                if chunk.len() == 4 && chunk[3] > 0 {
                    // Tint white template silhouette to deep charcoal on light Windows taskbar
                    chunk[0] = 24;
                    chunk[1] = 24;
                    chunk[2] = 27;
                }
            }
            return Ok(Image::new_owned(pixels, w, h));
        }
        Ok(img)
    }
}

#[cfg(windows)]
fn windows_uses_light_taskbar() -> bool {
    use std::sync::{Mutex, OnceLock};
    use std::time::Instant;

    static CACHE: OnceLock<Mutex<Option<(Instant, bool)>>> = OnceLock::new();
    let lock = CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = lock.lock() {
        if let Some((checked_at, cached)) = *guard {
            if checked_at.elapsed() < Duration::from_secs(60) {
                return cached;
            }
        }
    }
    let mut cmd = Command::new("reg.exe");
    cmd.creation_flags(CREATE_NO_WINDOW).args([
        "query",
        r"HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
        "/v",
        "SystemUsesLightTheme",
    ]);
    let value = cmd
        .output()
        .map(|out| String::from_utf8_lossy(&out.stdout).contains("0x1"))
        .unwrap_or(false);
    if let Ok(mut guard) = lock.lock() {
        *guard = Some((Instant::now(), value));
    }
    value
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
struct TrayPeerItem {
    host_id: String,
    host_name: String,
    can_focus: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
struct TraySnapshot {
    status: SharingStatus,
    local_host_id: String,
    local_host_name: String,
    peers: Vec<TrayPeerItem>,
    active_target: Option<String>,
    control_state: String,
    pending_peers: usize,
    pending_files: usize,
    cursor_locked: bool,
    pair_code: String,
    light_taskbar: bool,
}

impl TraySnapshot {
    fn from_reply(reply: &serde_json::Value) -> Self {
        let status = SharingStatus::from_reply(reply);
        #[cfg(windows)]
        let light_taskbar = windows_uses_light_taskbar();
        #[cfg(not(windows))]
        let light_taskbar = false;

        let Some(s) = reply.get("snapshot").filter(|s| s.is_object()) else {
            return Self {
                status,
                light_taskbar,
                ..Default::default()
            };
        };
        let peers = s["peers"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|p| {
                        let host_id = p["host_id"].as_str()?.to_owned();
                        let host_name = p["host_name"].as_str().unwrap_or(&host_id).to_owned();
                        let can_focus = p["direction"].as_str() != Some("incoming-only");
                        Some(TrayPeerItem {
                            host_id,
                            host_name,
                            can_focus,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();

        let pending_peers = s["pending_peers"].as_array().map_or(0, Vec::len);
        let pending_files = s["pending_incoming_files"].as_array().map_or(0, Vec::len);

        Self {
            status,
            local_host_id: s["host_id"].as_str().unwrap_or("").to_owned(),
            local_host_name: s["host_name"].as_str().unwrap_or("Rimless").to_owned(),
            peers,
            active_target: s["active_target_host_id"].as_str().map(str::to_owned),
            control_state: s["control_state"].as_str().unwrap_or("local").to_owned(),
            pending_peers,
            pending_files,
            cursor_locked: s["cursor_locked"].as_bool().unwrap_or(false),
            pair_code: s["pair_code"].as_str().unwrap_or("").to_owned(),
            light_taskbar,
        }
    }
}

fn copy_text_to_clipboard(text: &str) {
    use std::io::Write;
    use std::process::Stdio;

    #[cfg(target_os = "macos")]
    if let Ok(mut child) = Command::new("/usr/bin/pbcopy")
        .stdin(Stdio::piped())
        .spawn()
    {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(text.as_bytes());
        }
        let _ = child.wait();
    }
    #[cfg(windows)]
    {
        let mut cmd = Command::new("clip.exe");
        cmd.creation_flags(CREATE_NO_WINDOW).stdin(Stdio::piped());
        if let Ok(mut child) = cmd.spawn() {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(text.as_bytes());
            }
            let _ = child.wait();
        }
    }
}

fn format_pair_code_display(code: &str) -> String {
    let digits: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    if digits.len() == 6 {
        format!("{} {}", &digits[..3], &digits[3..])
    } else {
        code.to_owned()
    }
}

fn tray_menu(
    app: &AppHandle,
    english: bool,
    failed: bool,
    snap: &TraySnapshot,
) -> tauri::Result<Menu<tauri::Wry>> {
    let state = snap.status;
    let item = |id: &str, zh: &str, en: &str| {
        MenuItem::with_id(app, id, if english { en } else { zh }, true, None::<&str>)
    };
    let quit = if failed {
        item(
            "quit",
            "停止失败，重试退出",
            "Couldn’t stop sharing — retry quit",
        )?
    } else {
        item(
            "quit",
            "完全退出 Rimless（停止跨屏）",
            "Quit Rimless and stop sharing",
        )?
    };

    let menu = Menu::new(app)?;
    menu.append(&MenuItem::with_id(
        app,
        "state",
        state.label(english),
        false,
        None::<&str>,
    )?)?;
    if snap.pending_peers > 0 || snap.pending_files > 0 {
        let alert_label = if english {
            match (snap.pending_peers, snap.pending_files) {
                (p, 0) => format!("● {p} pairing request(s) waiting — Open"),
                (0, f) => format!("● {f} incoming file(s) waiting — Open"),
                (p, f) => format!("● {p} pairing & {f} file request(s) — Open"),
            }
        } else {
            match (snap.pending_peers, snap.pending_files) {
                (p, 0) => format!("● {p} 个配对请求待确认 — 点击处理"),
                (0, f) => format!("● {f} 个入站文件待接收 — 点击处理"),
                (p, f) => format!("● {p} 个配对 / {f} 个文件待处理 — 点击查看"),
            }
        };
        menu.append(&MenuItem::with_id(
            app,
            "open_pending",
            alert_label,
            true,
            None::<&str>,
        )?)?;
    }
    menu.append(&item("open", "打开设置", "Open settings")?)?;

    if !snap.pair_code.is_empty() && state != SharingStatus::Stopped {
        let code_disp = format_pair_code_display(&snap.pair_code);
        let label = if english {
            format!("Copy pairing code ({code_disp})")
        } else {
            format!("复制配对码 ({code_disp})")
        };
        menu.append(&MenuItem::with_id(
            app,
            "copy_pair_code",
            label,
            true,
            None::<&str>,
        )?)?;
    }

    if !snap.peers.is_empty() && state != SharingStatus::Stopped {
        menu.append(&PredefinedMenuItem::separator(app)?)?;
        let local_active = snap.active_target.is_none() && snap.control_state != "receiving";
        let local_label = format!(
            "{}{} ({})",
            if local_active { "✓ " } else { "   " },
            snap.local_host_name,
            if english { "This device" } else { "本机" }
        );
        menu.append(&MenuItem::with_id(
            app,
            format!("focus:{}", snap.local_host_id),
            local_label,
            state != SharingStatus::Paused,
            None::<&str>,
        )?)?;
        for peer in &snap.peers {
            let active = snap.active_target.as_deref() == Some(peer.host_id.as_str());
            let label = format!("{}{}", if active { "✓ " } else { "   " }, peer.host_name);
            menu.append(&MenuItem::with_id(
                app,
                format!("focus:{}", peer.host_id),
                label,
                state != SharingStatus::Paused && peer.can_focus,
                None::<&str>,
            )?)?;
        }
    }

    menu.append(&PredefinedMenuItem::separator(app)?)?;
    if state == SharingStatus::Stopped {
        menu.append(&item("start_daemon", "启动跨屏服务", "Start sharing")?)?;
    } else {
        menu.append(&if state == SharingStatus::Paused {
            item("pause", "恢复共享", "Resume sharing")?
        } else {
            item("pause", "暂停共享", "Pause sharing")?
        })?;

        let lock_label = match (snap.cursor_locked, english) {
            (true, true) => "✓ Cursor locked locally",
            (true, false) => "✓ 已锁定指针在本机",
            (false, true) => "Lock cursor locally",
            (false, false) => "锁定指针在本机",
        };
        menu.append(&MenuItem::with_id(
            app,
            "lock",
            lock_label,
            true,
            None::<&str>,
        )?)?;
    }

    menu.append(&PredefinedMenuItem::separator(app)?)?;
    menu.append(&quit)?;
    Ok(menu)
}

struct TrayEnglish(std::sync::atomic::AtomicBool);
struct TrayQuitFailed(std::sync::atomic::AtomicBool);

async fn refresh_tray_now(app: &AppHandle) {
    let reply = get_status().await.unwrap_or_default();
    let snap = tokio::task::spawn_blocking(move || TraySnapshot::from_reply(&reply))
        .await
        .unwrap_or_default();
    let cleared_failure = snap.status == SharingStatus::Stopped
        && app
            .state::<TrayQuitFailed>()
            .0
            .swap(false, std::sync::atomic::Ordering::Relaxed);
    let changed = {
        let state = app.state::<std::sync::Mutex<TraySnapshot>>();
        let mut previous = state.lock().unwrap();
        std::mem::replace(&mut *previous, snap.clone()) != snap
    };
    if changed || cleared_failure {
        let failed = app
            .state::<TrayQuitFailed>()
            .0
            .load(std::sync::atomic::Ordering::Relaxed);
        let _ = update_tray(app, failed);
    }
}

fn watch_tray_status(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        loop {
            refresh_tray_now(&app).await;
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    });
}

fn update_tray(app: &AppHandle, failed: bool) -> tauri::Result<()> {
    app.state::<TrayQuitFailed>()
        .0
        .store(failed, std::sync::atomic::Ordering::Relaxed);
    let english = app
        .state::<TrayEnglish>()
        .0
        .load(std::sync::atomic::Ordering::Relaxed);
    if let Some(tray) = app.tray_by_id("rimless-tray") {
        let snap = app
            .state::<std::sync::Mutex<TraySnapshot>>()
            .lock()
            .unwrap()
            .clone();
        tray.set_menu(Some(tray_menu(app, english, failed, &snap)?))?;
        tray.set_tooltip(Some(format!("Rimless · {}", snap.status.label(english))))?;
        #[cfg(target_os = "macos")]
        tray.set_icon_templated(Some(snap.status.icon()?))?;
        #[cfg(not(target_os = "macos"))]
        tray.set_icon(Some(snap.status.icon()?))?;
    }
    Ok(())
}

#[tauri::command]
fn set_tray_locale(app: AppHandle, locale: String) -> Result<(), String> {
    app.state::<TrayEnglish>()
        .0
        .store(locale == "en", std::sync::atomic::Ordering::Relaxed);
    let failed = app
        .state::<TrayQuitFailed>()
        .0
        .load(std::sync::atomic::Ordering::Relaxed);
    update_tray(&app, failed).map_err(|e| e.to_string())
}

// Tauri embeds the plist in dev builds. Keep the same AppKit menu name
// when scripts/dev.sh runs the release executable outside its .app.
#[cfg(all(target_os = "macos", feature = "custom-protocol"))]
tauri::embed_plist::embed_info_plist!("../Info.plist");

fn main() {
    let raw_args: Vec<OsString> = std::env::args_os().collect();
    if let Some(daemon_args) = extract_daemon_cli_args(&raw_args) {
        rimless_daemon::run_cli_from(daemon_args);
        return;
    }

    if notify_existing_instance_if_running() {
        return;
    }

    let app = tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            get_status,
            set_paused,
            set_file_sharing,
            set_tray_locale,
            switch_host,
            set_cursor_lock,
            set_display_origins,
            set_gesture_mode,
            set_gesture_rules,
            set_key_rules,
            set_peer_direction,
            set_peer_input_override,
            set_device_name,
            set_peer_disabled,
            set_scroll_profiles,
            set_safety,
            set_hotkeys,
            set_pair_code,
            set_awdl,
            connect_peer,
            remove_direct_addr,
            approve_peer,
            reject_peer,
            revoke_peer,
            set_incoming_file_sharing,
            accept_incoming_file,
            reject_incoming_file,
            pick_and_send_file,
            pick_file_save_dir,
            get_logs,
            clear_logs,
            get_input_activity,
            export_diagnostics,
            open_releases,
            release_platform,
            reset_layout,
            start_daemon,
            stop_daemon,
            request_accessibility,
            open_input_monitoring_settings,
            get_autostart_status,
            install_autostart,
            uninstall_autostart,
        ])
        .setup(|app| {
            let english = sys_locale::get_locale().is_some_and(|lang| lang.starts_with("en"));
            app.manage(TrayEnglish(std::sync::atomic::AtomicBool::new(english)));
            app.manage(TrayQuitFailed(std::sync::atomic::AtomicBool::new(false)));
            let initial = TraySnapshot::default();
            app.manage(std::sync::Mutex::new(initial.clone()));
            let menu = tray_menu(app.handle(), english, false, &initial)?;
            let icon = initial.status.icon()?;

            let tray_builder = TrayIconBuilder::with_id("rimless-tray")
                .tooltip(format!("Rimless · {}", initial.status.label(english)))
                .menu(&menu)
                .show_menu_on_left_click(cfg!(target_os = "macos"));
            #[cfg(target_os = "macos")]
            let tray_builder = tray_builder.icon_templated(icon);
            #[cfg(not(target_os = "macos"))]
            let tray_builder = tray_builder.icon(icon);
            tray_builder
                .on_tray_icon_event(|tray, event| {
                    #[cfg(not(target_os = "macos"))]
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        open_or_focus_settings(tray.app_handle());
                    }
                    #[cfg(target_os = "macos")]
                    let _ = (tray, event);
                })
                .on_menu_event(|app, event| {
                    let id = event.id.as_ref();
                    if let Some(target) = id.strip_prefix("focus:") {
                        let target = target.to_owned();
                        let app_handle = app.clone();
                        tauri::async_runtime::spawn(async move {
                            let _ = call_daemon(IpcRequest::SwitchHost {
                                target_host_id: Some(target),
                            })
                            .await;
                            refresh_tray_now(&app_handle).await;
                        });
                        return;
                    }
                    match id {
                        "open" | "open_pending" => open_or_focus_settings(app),
                        "copy_pair_code" => {
                            let code = app
                                .state::<std::sync::Mutex<TraySnapshot>>()
                                .lock()
                                .unwrap()
                                .pair_code
                                .clone();
                            if !code.is_empty() {
                                std::thread::spawn(move || copy_text_to_clipboard(&code));
                            }
                        }
                        "lock" => {
                            let app_handle = app.clone();
                            tauri::async_runtime::spawn(async move {
                                let _ =
                                    call_daemon(IpcRequest::SetCursorLock { locked: None }).await;
                                refresh_tray_now(&app_handle).await;
                            });
                        }
                        "pause" => {
                            let app_handle = app.clone();
                            tauri::async_runtime::spawn(async move {
                                let _ = set_paused(None).await;
                                refresh_tray_now(&app_handle).await;
                            });
                        }
                        "start_daemon" => {
                            let app_handle = app.clone();
                            tauri::async_runtime::spawn(async move {
                                let _ = start_daemon().await;
                                refresh_tray_now(&app_handle).await;
                            });
                        }
                        "quit" => {
                            let app = app.clone();
                            tauri::async_runtime::spawn(async move {
                                match stop_daemon().await {
                                    Ok(_) => {
                                        #[cfg(unix)]
                                        remove_owned_single_instance_socket();
                                        app.exit(0);
                                    }
                                    Err(err) => {
                                        eprintln!("Failed to stop Rimless: {err}");
                                        let _ = update_tray(&app, true);
                                    }
                                }
                            });
                        }
                        _ => {}
                    }
                })
                .build(app)?;

            // Auto-start the local mesh daemon if it is not already running.
            ensure_daemon_running(std::env::args().any(|arg| arg == "--login"));
            watch_tray_status(app.handle().clone());
            // Listen for secondary launches so double-clicking focuses this existing instance.
            spawn_single_instance_listener(app.handle().clone());
            // Open the settings window once on launch unless start-minimized / `--minimized` is set;
            // closing it destroys the WebView while keeping the pure Rust tray resident.
            if !should_start_minimized() {
                open_or_focus_settings(app.handle());
            }

            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building Rimless desktop application");

    app.run(|_app_handle, event| match event {
        RunEvent::ExitRequested { api, code, .. } => {
            if code.is_none() {
                api.prevent_exit();
            }
        }
        RunEvent::Exit => {
            #[cfg(unix)]
            remove_owned_single_instance_socket();
        }
        _ => {}
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[tokio::test]
    async fn quit_waits_for_shutdown_and_accepts_an_already_stopped_daemon() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let path = std::env::temp_dir().join(format!("rimless-quit-{}.sock", std::process::id()));
        let listener = tokio::net::UnixListener::bind(&path).unwrap();
        let server = tokio::spawn(async move {
            for method in ["shutdown", "status"] {
                let (stream, _) = listener.accept().await.unwrap();
                let mut stream = BufReader::new(stream);
                let mut line = String::new();
                stream.read_line(&mut line).await.unwrap();
                let request: serde_json::Value = serde_json::from_str(&line).unwrap();
                assert_eq!(request["method"], method);
                stream.write_all(b"{\"status\":\"ok\"}\n").await.unwrap();
            }
        });
        shutdown_at(&path).await.unwrap();
        server.await.unwrap();
        shutdown_at(&path).await.unwrap();
        std::fs::remove_file(path).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn quit_accepts_teardown_eof_and_queue_unavailable_error() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let path =
            std::env::temp_dir().join(format!("rimless-quit-teardown-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let listener = tokio::net::UnixListener::bind(&path).unwrap();
        let server = tokio::spawn(async move {
            // 1. Initial shutdown closes the socket mid-reply (daemon exited before flushing OK).
            {
                let (stream, _) = listener.accept().await.unwrap();
                let mut stream = BufReader::new(stream);
                let mut line = String::new();
                stream.read_line(&mut line).await.unwrap();
                drop(stream);
            }
            // 2. Subsequent status poll gets a teardown IpcResponse::Error while hub drains.
            {
                let (stream, _) = listener.accept().await.unwrap();
                let mut stream = BufReader::new(stream);
                let mut line = String::new();
                stream.read_line(&mut line).await.unwrap();
                stream
                    .write_all(b"{\"status\":\"error\",\"message\":\"daemon queue unavailable\"}\n")
                    .await
                    .unwrap();
            }
            // 3. Listener drops so the next poll observes ConnectionRefused -> shutdown confirmed.
            drop(listener);
        });
        shutdown_at(&path).await.unwrap();
        server.await.unwrap();
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn tray_reports_pause_and_permission_errors_even_when_connected() {
        use SharingStatus::*;
        for (value, state) in [
            (serde_json::Value::Null, Stopped),
            (serde_json::json!({"connected":false}), Waiting),
            (serde_json::json!({"connected":true}), Connected),
            (serde_json::json!({"connected":true, "paused":true}), Paused),
            (
                serde_json::json!({"connected":true,"capture_active":false}),
                NeedsAttention,
            ),
        ] {
            assert_eq!(
                SharingStatus::from_reply(&serde_json::json!({"snapshot":value})),
                state
            );
            assert_ne!(state.label(true), state.label(false));
            assert!(state.icon().unwrap().width() > 0);
        }
    }

    fn os_vec(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    #[test]
    fn restart_daemon_env_flag_parses_truthy_values_only() {
        for truthy in ["1", "true", "TRUE", " yes ", "On"] {
            assert!(is_truthy_env(Some(truthy)));
        }
        for falsy in ["", "0", "false", "no", "off"] {
            assert!(!is_truthy_env(Some(falsy)));
        }
        assert!(!is_truthy_env(None));
    }

    #[test]
    fn multicall_dispatch_distinguishes_ui_and_daemon_invocations() {
        assert!(extract_daemon_cli_args(&os_vec(&["rimless-desktop"])).is_none());
        assert!(extract_daemon_cli_args(&os_vec(&["rimless-desktop", "--minimized"])).is_none());
        assert!(extract_daemon_cli_args(&os_vec(&["rimless-desktop", "--tray"])).is_none());
        assert!(extract_daemon_cli_args(&os_vec(&["rimless-desktop", "-psn_0_12345"])).is_none());

        assert_eq!(
            extract_daemon_cli_args(&os_vec(&["rimless-desktop", "--daemon"])),
            Some(os_vec(&["rimless-desktop", "start"]))
        );
        assert_eq!(
            extract_daemon_cli_args(&os_vec(&[
                "rimless-desktop",
                "--daemon",
                "start",
                "--pair-code",
                "123456"
            ])),
            Some(os_vec(&[
                "rimless-desktop",
                "start",
                "--pair-code",
                "123456"
            ]))
        );
        assert_eq!(
            extract_daemon_cli_args(&os_vec(&["rimless-desktop", "status", "--json"])),
            Some(os_vec(&["rimless-desktop", "status", "--json"]))
        );
        assert_eq!(
            extract_daemon_cli_args(&os_vec(&[
                "rimless-desktop",
                "service-supervisor",
                "--side",
                "right"
            ])),
            Some(os_vec(&[
                "rimless-desktop",
                "service-supervisor",
                "--side",
                "right"
            ]))
        );
        assert_eq!(
            extract_daemon_cli_args(&os_vec(&[
                "rimless-desktop",
                "--config",
                "/tmp/rimless.json",
                "start"
            ])),
            Some(os_vec(&[
                "rimless-desktop",
                "--config",
                "/tmp/rimless.json",
                "start"
            ]))
        );
    }
}
