#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod native;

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
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::TrayIconBuilder;
#[cfg(not(target_os = "macos"))]
use tauri::tray::{MouseButton, MouseButtonState, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder};

use rimless_daemon::config::{DaemonConfig, PeerDirection};
use rimless_daemon::ipc::{
    default_socket_path as default_ipc_path, send_ipc_request, DaemonStatusSnapshot, IpcRequest,
    IpcResponse,
};

async fn call_daemon(request: IpcRequest) -> Result<IpcResponse, String> {
    let path = default_ipc_path();
    match send_ipc_request(&path, &request).await {
        Ok(resp @ IpcResponse::Ok { .. }) => Ok(resp),
        Ok(IpcResponse::Error { message }) => Err(message),
        Err(err) => Err(format!("Daemon unreachable at {} ({err})", path.display())),
    }
}

async fn fetch_daemon_snapshot() -> Option<Box<DaemonStatusSnapshot>> {
    match call_daemon(IpcRequest::Status).await {
        Ok(IpcResponse::Ok { snapshot, .. }) => snapshot,
        _ => None,
    }
}

#[tauri::command]
async fn daemon_rpc(app: AppHandle, request: IpcRequest) -> Result<IpcResponse, String> {
    let should_sync_hotkey = matches!(
        request,
        IpcRequest::SetHotkeys { .. } | IpcRequest::SetClipboardHistoryConfig { .. }
    );
    // File paths and shutdown must go through their dedicated native commands.
    let res = match &request {
        IpcRequest::SendFile { .. } | IpcRequest::Shutdown => {
            Err("Use the dedicated desktop command".into())
        }
        IpcRequest::SetSafety {
            file_save_dir: Some(path),
            ..
        } if !path.is_empty() => Err("Select the download folder using the native picker".into()),
        IpcRequest::ExportDiagnostics => {
            let reply = call_daemon(request).await?;
            if !matches!(&reply, IpcResponse::Ok { diagnostics: Some(report), .. }
                if rimless_daemon::is_public_report(report))
            {
                return Err("Restart the updated daemon before exporting diagnostics.".into());
            }
            Ok(reply)
        }
        _ => call_daemon(request).await,
    };
    if should_sync_hotkey && res.is_ok() {
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            sync_clipboard_hotkey_from_disk(&handle);
        });
    }
    res
}

#[tauri::command]
async fn pick_and_send_file(target_host_id: Option<String>) -> Result<serde_json::Value, String> {
    let picked = tokio::task::spawn_blocking(pick_local_file_path)
        .await
        .map_err(|e| format!("file picker failed: {e}"))??;
    let Some(path) = picked else {
        return Ok(serde_json::json!({ "cancelled": true }));
    };
    let resp = call_daemon(IpcRequest::SendFile {
        target_host_id,
        path,
    })
    .await?;
    serde_json::to_value(resp).map_err(|e| e.to_string())
}

#[tauri::command]
async fn pick_file_save_dir() -> Result<serde_json::Value, String> {
    let picked = tokio::task::spawn_blocking(pick_local_folder_path)
        .await
        .map_err(|e| format!("folder picker failed: {e}"))??;
    let Some(dir) = picked else {
        return Ok(serde_json::json!({ "cancelled": true }));
    };
    let resp = call_daemon(IpcRequest::SetSafety {
        edge_push_px: None,
        dead_corner_mm: None,
        crossing_modifier: None,
        shake_to_recall: None,
        prevent_fullscreen_crossing: None,
        normalize_pointer_speed: None,
        pointer_speed: None,
        clipboard_mode: None,
        clipboard_max_mb: None,
        sync_lock_keys: None,
        sync_screen_lock: None,
        start_minimized: None,
        file_save_dir: Some(dir),
    })
    .await?;
    serde_json::to_value(resp).map_err(|e| e.to_string())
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
        while fetch_daemon_snapshot().await.is_none() {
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
    if fetch_daemon_snapshot().await.is_some() {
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

/// Restarts the background `rimless-daemon` with Windows Administrator privileges (UAC)
/// so UIPI-protected windows (Task Manager, elevated terminals, installers) can be controlled
/// immediately without logging out or restarting the desktop WebView2 UI.
#[tauri::command]
async fn restart_daemon_elevated() -> Result<String, String> {
    #[cfg(not(windows))]
    {
        Err("Administrator restart is only supported on Windows".into())
    }

    #[cfg(windows)]
    {
        let _guard = DAEMON_ACTION.lock().await;
        if fetch_daemon_snapshot().await.is_some_and(|s| s.elevated) {
            return Ok("Rimless engine is already running with Administrator privileges".into());
        }

        stop_daemon_unlocked().await;

        // If the elevated Task Scheduler logon task is already installed, run it directly
        // without prompting UAC again.
        let ran_task = tokio::task::spawn_blocking(|| {
            let mut q = Command::new("schtasks.exe");
            q.creation_flags(CREATE_NO_WINDOW)
                .args(["/Query", "/TN", "RimlessMeshDaemon"]);
            if !q.output().is_ok_and(|o| o.status.success()) {
                return false;
            }
            let mut run = Command::new("schtasks.exe");
            run.creation_flags(CREATE_NO_WINDOW)
                .args(["/Run", "/TN", "RimlessMeshDaemon"]);
            run.output().is_ok_and(|o| o.status.success())
        })
        .await
        .unwrap_or(false);

        if ran_task
            && wait_for_daemon(Duration::from_secs(5), Duration::from_millis(75)).await
            && fetch_daemon_snapshot().await.is_some_and(|s| s.elevated)
        {
            return Ok("Restarted Rimless engine with Administrator privileges".into());
        }

        // Otherwise prompt Windows UAC (`-Verb RunAs`) for the background daemon only,
        // keeping the desktop WebView2 tray at standard integrity.
        let bin = resolve_daemon_binary();
        let exe_escaped = bin.display().to_string().replace('\'', "''");
        let ps_cmd = format!(
            "Start-Process -FilePath '{exe_escaped}' -ArgumentList '--daemon','start' -Verb RunAs -WindowStyle Hidden"
        );
        let uac_ok = tokio::task::spawn_blocking(move || {
            let mut ps = Command::new("powershell.exe");
            ps.creation_flags(CREATE_NO_WINDOW).args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                &ps_cmd,
            ]);
            ps.output().is_ok_and(|o| o.status.success())
        })
        .await
        .unwrap_or(false);

        if !uac_ok {
            let _ = start_daemon_unlocked().await;
            return Err("Administrator elevation was cancelled; resumed standard engine".into());
        }

        if wait_for_daemon(Duration::from_secs(8), Duration::from_millis(100)).await {
            if fetch_daemon_snapshot().await.is_some_and(|s| s.elevated) {
                return Ok("Restarted Rimless engine with Administrator privileges".into());
            }
            return Err(
                "Rimless engine restarted, but Windows did not grant Administrator privileges"
                    .into(),
            );
        }

        let _ = start_daemon_unlocked().await;
        Err("Timed out waiting for elevated Rimless engine to start".into())
    }
}

/// Triggers the native macOS Accessibility prompt in-process (so TCC registers `Rimless.app`)
/// and opens Privacy -> Accessibility settings.
#[tauri::command]
async fn request_accessibility() -> Result<String, String> {
    #[cfg(target_os = "macos")]
    {
        let trusted = tokio::task::spawn_blocking(rimless_driver::prompt_accessibility_permission)
            .await
            .map_err(|err| format!("Failed to join accessibility check ({err})"))?;
        if let Ok(mut child) = Command::new("open")
            .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
            .spawn()
        {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
        Ok(if trusted {
            "Accessibility permission already granted".into()
        } else {
            "Opened macOS Accessibility settings".into()
        })
    }
    #[cfg(not(target_os = "macos"))]
    {
        Ok("Accessibility permission is only required on macOS".into())
    }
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

/// Registers `Rimless.app` in macOS Input Monitoring in-process and opens Privacy -> Input Monitoring.
#[tauri::command]
async fn open_input_monitoring_settings() -> Result<String, String> {
    #[cfg(target_os = "macos")]
    {
        let granted =
            tokio::task::spawn_blocking(rimless_driver::prompt_input_monitoring_permission)
                .await
                .map_err(|err| format!("Failed to join input monitoring check ({err})"))?;
        if let Ok(mut child) = Command::new("open")
            .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent")
            .spawn()
        {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
        Ok(if granted {
            "Input Monitoring permission already granted".into()
        } else {
            "Opened macOS Input Monitoring settings".into()
        })
    }
    #[cfg(not(target_os = "macos"))]
    {
        Ok("Input Monitoring permission is only required on macOS".into())
    }
}

/// Explicitly requests macOS Screen Recording permission for optional on-demand remote window
/// grabs and opens System Settings -> Privacy & Security -> Screen & System Audio Recording.
#[tauri::command]
async fn open_screen_capture_settings() -> Result<String, String> {
    #[cfg(target_os = "macos")]
    {
        let granted = tokio::task::spawn_blocking(rimless_driver::prompt_screen_capture_permission)
            .await
            .map_err(|err| format!("Failed to join screen capture check ({err})"))?;
        if !granted {
            if let Ok(mut child) = Command::new("open")
                .arg(
                    "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture",
                )
                .spawn()
            {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            }
        }
        Ok(if granted {
            "Screen Recording permission already granted".into()
        } else {
            "Opened macOS Screen Recording settings".into()
        })
    }
    #[cfg(not(target_os = "macos"))]
    {
        Ok("Screen Recording permission is only required on macOS".into())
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
        cmd.args(["install-service", "--desktop", "--apply"]);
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
    #[derive(serde::Deserialize)]
    struct MinimizedCfg {
        #[serde(default)]
        safety: rimless_daemon::config::SafetyConfig,
    }
    serde_json::from_str::<MinimizedCfg>(&raw)
        .map(|cfg| cfg.safety.start_minimized)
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
            while let Ok((stream, _)) = listener.accept().await {
                let handle = app.clone();
                tauri::async_runtime::spawn(async move {
                    use tokio::io::{AsyncBufReadExt, BufReader};
                    let mut reader = BufReader::new(stream);
                    let mut line = String::new();
                    let _ = tokio::time::timeout(
                        Duration::from_millis(150),
                        reader.read_line(&mut line),
                    )
                    .await;
                    let cmd = line.trim().to_owned();
                    let _ = handle.run_on_main_thread({
                        let h = handle.clone();
                        move || match cmd.as_str() {
                            "CLIPBOARD" => toggle_clipboard_popup(&h),
                            _ => open_or_focus_settings(&h),
                        }
                    });
                });
            }
        });
    }
    #[cfg(windows)]
    {
        tauri::async_runtime::spawn(async move {
            use tokio::io::{AsyncBufReadExt, BufReader};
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
                    let mut reader = BufReader::new(server);
                    let mut line = String::new();
                    let _ = tokio::time::timeout(
                        Duration::from_millis(150),
                        reader.read_line(&mut line),
                    )
                    .await;
                    let cmd = line.trim().to_owned();
                    let handle = app.clone();
                    let _ = app.run_on_main_thread(move || match cmd.as_str() {
                        "CLIPBOARD" => toggle_clipboard_popup(&handle),
                        _ => open_or_focus_settings(&handle),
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

const CLIPBOARD_POPUP_LABEL: &str = "clipboard-popup";
const CLIPBOARD_PREVIEW_LABEL: &str = "clipboard-preview";
const CLIPBOARD_POPUP_WIDTH: f64 = 344.0;
const CLIPBOARD_POPUP_MIN_HEIGHT: f64 = 152.0;
const CLIPBOARD_POPUP_HEIGHT: f64 = 468.0;
const CLIPBOARD_PREVIEW_WIDTH: f64 = 320.0;
const CLIPBOARD_PREVIEW_MIN_HEIGHT: f64 = 156.0;
const CLIPBOARD_PREVIEW_HEIGHT: f64 = 440.0;

static CLIPBOARD_POPUP_OPEN: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

struct PreviousFrontmostApp(std::sync::Mutex<Option<i64>>);

fn schedule_clipboard_focus_dismiss(handle: AppHandle) {
    // Defer briefly so focus transitions between `clipboard-popup` and `clipboard-preview`
    // settle without dismissing both; if neither window holds focus afterward, hide both.
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        let h2 = handle.clone();
        let _ = handle.run_on_main_thread(move || {
            let main_focused = h2
                .get_webview_window(CLIPBOARD_POPUP_LABEL)
                .and_then(|w| w.is_focused().ok())
                .unwrap_or(false);
            let preview_focused = h2
                .get_webview_window(CLIPBOARD_PREVIEW_LABEL)
                .and_then(|w| w.is_focused().ok())
                .unwrap_or(false);
            if !main_focused && !preview_focused {
                hide_clipboard_popup_inner(&h2, false);
            }
        });
    });
}

fn ensure_clipboard_preview_window(app: &AppHandle) -> Option<tauri::WebviewWindow> {
    if let Some(win) = app.get_webview_window(CLIPBOARD_PREVIEW_LABEL) {
        return Some(win);
    }
    let builder = WebviewWindowBuilder::new(
        app,
        CLIPBOARD_PREVIEW_LABEL,
        WebviewUrl::App("index.html?view=clipboard-preview".into()),
    )
    .title("Rimless Preview")
    .inner_size(CLIPBOARD_PREVIEW_WIDTH, CLIPBOARD_PREVIEW_HEIGHT)
    .resizable(false)
    .decorations(false)
    .skip_taskbar(true)
    .always_on_top(true)
    .visible(false);
    #[cfg(windows)]
    let builder = builder.transparent(true);

    let win = builder.build().ok()?;
    native::configure_popup_window(&win);
    native::resize_popup_height(&win, CLIPBOARD_PREVIEW_WIDTH, CLIPBOARD_PREVIEW_HEIGHT);

    let handle = app.clone();
    win.on_window_event(move |event| {
        if let tauri::WindowEvent::Focused(false) = event {
            schedule_clipboard_focus_dismiss(handle.clone());
        }
    });
    Some(win)
}

fn ensure_clipboard_popup_window(app: &AppHandle) -> Option<tauri::WebviewWindow> {
    if let Some(win) = app.get_webview_window(CLIPBOARD_POPUP_LABEL) {
        return Some(win);
    }
    let builder = WebviewWindowBuilder::new(
        app,
        CLIPBOARD_POPUP_LABEL,
        WebviewUrl::App("index.html?view=clipboard-popup".into()),
    )
    .title("Rimless Clipboard")
    .inner_size(CLIPBOARD_POPUP_WIDTH, CLIPBOARD_POPUP_HEIGHT)
    .resizable(false)
    .decorations(false)
    .skip_taskbar(true)
    .always_on_top(true)
    .visible(false);
    #[cfg(windows)]
    let builder = builder.transparent(true);

    let win = builder.build().ok()?;
    native::configure_popup_window(&win);
    native::resize_popup_height(&win, CLIPBOARD_POPUP_WIDTH, CLIPBOARD_POPUP_HEIGHT);

    let handle = app.clone();
    win.on_window_event(move |event| match event {
        tauri::WindowEvent::Focused(false) => {
            schedule_clipboard_focus_dismiss(handle.clone());
        }
        tauri::WindowEvent::CloseRequested { .. } | tauri::WindowEvent::Destroyed => {
            CLIPBOARD_POPUP_OPEN.store(false, std::sync::atomic::Ordering::SeqCst);
            if let Some(preview) = handle.get_webview_window(CLIPBOARD_PREVIEW_LABEL) {
                native::hide_window(&preview);
            }
        }
        _ => {}
    });
    let _ = ensure_clipboard_preview_window(app);
    Some(win)
}

fn toggle_clipboard_popup(app: &AppHandle) {
    if let Some(win) = app.get_webview_window(CLIPBOARD_POPUP_LABEL) {
        if CLIPBOARD_POPUP_OPEN.load(std::sync::atomic::Ordering::SeqCst)
            || win.is_visible().unwrap_or(false)
        {
            hide_clipboard_popup_inner(app, true);
            return;
        }
    }

    let prev = native::capture_previous_frontmost_app();
    if let Some(prev_token) = prev {
        *app.state::<PreviousFrontmostApp>()
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(prev_token);
    }

    if let Some(preview) = app.get_webview_window(CLIPBOARD_PREVIEW_LABEL) {
        native::hide_window(&preview);
    }

    let Some(win) = ensure_clipboard_popup_window(app) else {
        return;
    };
    let centered = CLIPBOARD_POPUP_CENTERED.load(std::sync::atomic::Ordering::Acquire);
    native::position_popup(&win, centered);
    CLIPBOARD_POPUP_OPEN.store(true, std::sync::atomic::Ordering::SeqCst);
    native::show_popup_fast(&win);
    let _ = win.emit("clipboard-popup-opened", ());
}

#[tauri::command]
fn show_clipboard_preview(app: AppHandle, entry_id: u64, row_top: f64) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let Some(main_win) = handle.get_webview_window(CLIPBOARD_POPUP_LABEL) else {
            return;
        };
        let main_open = CLIPBOARD_POPUP_OPEN.load(std::sync::atomic::Ordering::SeqCst)
            && main_win.is_visible().unwrap_or(false);
        let main_focused = main_win.is_focused().unwrap_or(false);
        let preview_focused = handle
            .get_webview_window(CLIPBOARD_PREVIEW_LABEL)
            .and_then(|w| w.is_focused().ok())
            .unwrap_or(false);
        if !main_open || (!main_focused && !preview_focused) {
            if let Some(preview_win) = handle.get_webview_window(CLIPBOARD_PREVIEW_LABEL) {
                native::hide_window(&preview_win);
            }
            return;
        }
        let Some(preview_win) = ensure_clipboard_preview_window(&handle) else {
            return;
        };
        native::position_preview_beside_popup(&main_win, &preview_win, row_top);
        let _ = preview_win.emit("clipboard-preview-entry", entry_id);
        native::show_window_no_focus(&preview_win);
    });
}

#[tauri::command]
fn hide_clipboard_preview(app: AppHandle) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Some(preview_win) = handle.get_webview_window(CLIPBOARD_PREVIEW_LABEL) {
            native::hide_window(&preview_win);
        }
    });
}

#[tauri::command]
fn resize_clipboard_popup(app: AppHandle, height: f64) {
    if !height.is_finite() {
        return;
    }
    let clamped = height.clamp(CLIPBOARD_POPUP_MIN_HEIGHT, CLIPBOARD_POPUP_HEIGHT);
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Some(win) = handle.get_webview_window(CLIPBOARD_POPUP_LABEL) {
            native::resize_popup_height(&win, CLIPBOARD_POPUP_WIDTH, clamped);
        }
    });
}

#[tauri::command]
fn resize_clipboard_preview(app: AppHandle, height: f64) {
    if !height.is_finite() {
        return;
    }
    let clamped = height.clamp(CLIPBOARD_PREVIEW_MIN_HEIGHT, CLIPBOARD_PREVIEW_HEIGHT);
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Some(win) = handle.get_webview_window(CLIPBOARD_PREVIEW_LABEL) {
            native::resize_popup_height(&win, CLIPBOARD_PREVIEW_WIDTH, clamped);
        }
    });
}

fn hide_clipboard_popup_inner(app: &AppHandle, restore_focus: bool) {
    CLIPBOARD_POPUP_OPEN.store(false, std::sync::atomic::Ordering::SeqCst);
    if let Some(preview) = app.get_webview_window(CLIPBOARD_PREVIEW_LABEL) {
        native::hide_window(&preview);
    }
    if let Some(win) = app.get_webview_window(CLIPBOARD_POPUP_LABEL) {
        let _ = win.emit("clipboard-popup-hidden", ());
        native::hide_window(&win);
    }
    if restore_focus {
        let prev = app
            .state::<PreviousFrontmostApp>()
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(token) = prev {
            native::restore_previous_frontmost_app(token);
        }
    }
}

static CLIPBOARD_POPUP_CENTERED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

fn sync_clipboard_hotkey_from_disk(app: &AppHandle) {
    let cfg_path = DaemonConfig::default_path();
    let cfg = DaemonConfig::load_or_create(&cfg_path, None).ok();
    let enabled = cfg
        .as_ref()
        .map(|c| c.clipboard_history.enabled)
        .unwrap_or(true);
    let centered = cfg
        .as_ref()
        .map(|c| {
            c.clipboard_history.popup_position
                == rimless_daemon::config::ClipboardPopupPosition::Center
        })
        .unwrap_or(false);
    let hover_preview = cfg
        .as_ref()
        .map(|c| c.clipboard_history.hover_preview)
        .unwrap_or(true);
    CLIPBOARD_POPUP_CENTERED.store(centered, std::sync::atomic::Ordering::Release);
    let binding = cfg
        .as_ref()
        .map(|c| c.hotkeys.clipboard_history.clone())
        .unwrap_or_else(rimless_daemon::config::HotkeyBinding::default_clipboard_history);

    if enabled {
        let _ = native::register_clipboard_hotkey(app, &binding, toggle_clipboard_popup);
        if let Some(win) = ensure_clipboard_popup_window(app) {
            let _ = win.emit(
                "clipboard-config-updated",
                serde_json::json!({ "hover_preview": hover_preview }),
            );
        }
    } else {
        native::unregister_clipboard_hotkey();
        if let Some(preview) = app.get_webview_window(CLIPBOARD_PREVIEW_LABEL) {
            let _ = preview.close();
        }
        if let Some(win) = app.get_webview_window(CLIPBOARD_POPUP_LABEL) {
            let _ = win.close();
        }
    }
}

#[tauri::command]
fn hide_clipboard_popup(app: AppHandle, restore_focus: bool) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        hide_clipboard_popup_inner(&handle, restore_focus);
    });
}

#[tauri::command]
fn open_clipboard_popup(app: AppHandle) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        toggle_clipboard_popup(&handle);
    });
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = *chunk.get(1).unwrap_or(&0);
        let b2 = *chunk.get(2).unwrap_or(&0);
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(b2 & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[tauri::command]
async fn read_clipboard_image_data_url(path: String) -> Result<String, String> {
    static IMAGE_DATA_URL_CACHE: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<String, String>>,
    > = std::sync::OnceLock::new();

    let cache = IMAGE_DATA_URL_CACHE
        .get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    if let Some(hit) = cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&path)
        .cloned()
    {
        return Ok(hit);
    }

    let key = path.clone();
    let encoded = tokio::task::spawn_blocking(move || {
        let blobs_root =
            rimless_daemon::config::clipboard_history_dir_for(&DaemonConfig::default_path())
                .join("blobs");
        let canonical_root = std::fs::canonicalize(&blobs_root)
            .map_err(|_| "clipboard image directory unavailable".to_owned())?;
        let canonical_target = std::fs::canonicalize(&path)
            .map_err(|_| "clipboard image file not found".to_owned())?;
        if !canonical_target.starts_with(&canonical_root) {
            return Err("access denied outside clipboard blob directory".into());
        }
        let meta = std::fs::metadata(&canonical_target)
            .map_err(|e| format!("failed to inspect clipboard image: {e}"))?;
        if meta.len() > 16 * 1024 * 1024 {
            return Err("clipboard image too large for inline preview".into());
        }
        let bytes = std::fs::read(&canonical_target)
            .map_err(|e| format!("failed to read clipboard image: {e}"))?;
        Ok::<String, String>(format!("data:image/png;base64,{}", encode_base64(&bytes)))
    })
    .await
    .map_err(|e| format!("clipboard image task failed: {e}"))??;

    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    if guard.len() >= 32 {
        guard.clear();
    }
    guard.insert(key, encoded.clone());
    Ok(encoded)
}

#[tauri::command]
fn open_clipboard_image(app: AppHandle, path: String) -> Result<(), String> {
    let cfg_path = DaemonConfig::default_path();
    let blobs_root = rimless_daemon::config::clipboard_history_dir_for(&cfg_path).join("blobs");
    let grabs_root = rimless_daemon::config::context_grabs_dir_for(&cfg_path);
    let canonical_target =
        std::fs::canonicalize(&path).map_err(|_| "clipboard image file not found".to_owned())?;
    let in_blobs = std::fs::canonicalize(&blobs_root)
        .map(|root| canonical_target.starts_with(&root))
        .unwrap_or(false);
    let in_grabs = std::fs::canonicalize(&grabs_root)
        .map(|root| canonical_target.starts_with(&root))
        .unwrap_or(false);
    if !in_blobs && !in_grabs {
        return Err("access denied outside Rimless image directories".into());
    }
    let is_png = canonical_target
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("png"))
        .unwrap_or(false);
    if !is_png {
        return Err("only PNG clipboard images can be opened externally".into());
    }

    #[cfg(target_os = "macos")]
    {
        // Prefer native Quick Look (`QLPreviewPanel`) so Esc / Space closes immediately
        // without launching full Preview.app, and restore the prior app if Settings isn't focused.
        let settings_focused = app
            .get_webview_window("settings")
            .and_then(|w| w.is_focused().ok())
            .unwrap_or(false);
        let restore_token = if settings_focused {
            None
        } else {
            app.state::<PreviousFrontmostApp>()
                .0
                .lock()
                .ok()
                .and_then(|mut g| g.take())
                .or_else(native::capture_previous_frontmost_app)
        };
        let target = canonical_target.clone();
        let _ = app.run_on_main_thread(move || {
            if !native::preview_image_quicklook(&target, restore_token) {
                let _ = Command::new("/usr/bin/open").arg(&target).spawn();
            }
        });
        Ok(())
    }
    #[cfg(windows)]
    {
        let _ = app;
        // Strip the Win32 verbatim `\\?\` prefix returned by `canonicalize` so Explorer / Photos
        // resolves the registered default image viewer cleanly.
        let raw = canonical_target.to_string_lossy();
        let cleaned = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
        Command::new("explorer.exe")
            .arg(cleaned)
            .spawn()
            .map_err(|e| format!("Failed to open image in default viewer ({e})"))?;
        Ok(())
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = app;
        Command::new("xdg-open")
            .arg(&canonical_target)
            .spawn()
            .map_err(|e| format!("Failed to open image ({e})"))?;
        Ok(())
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

    let builder = WebviewWindowBuilder::new(app, "settings", WebviewUrl::App("index.html".into()))
        .title("Rimless")
        .inner_size(1120.0, 760.0)
        .min_inner_size(880.0, 600.0)
        .center();
    #[cfg(target_os = "macos")]
    let builder = builder
        .title_bar_style(tauri::TitleBarStyle::Overlay)
        .hidden_title(true);
    let _ = builder.build();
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
    fn from_snapshot(snapshot: Option<&DaemonStatusSnapshot>) -> Self {
        let Some(s) = snapshot else {
            return Self::Stopped;
        };
        if s.paused {
            Self::Paused
        } else if !s.capture_active {
            Self::NeedsAttention
        } else if s.connected {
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
    connected: bool,
    paused_locally: bool,
    remote_paused: bool,
    awaiting_approval: bool,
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
    fn from_snapshot(snapshot: Option<&DaemonStatusSnapshot>) -> Self {
        let status = SharingStatus::from_snapshot(snapshot);
        #[cfg(windows)]
        let light_taskbar = windows_uses_light_taskbar();
        #[cfg(not(windows))]
        let light_taskbar = false;

        let Some(s) = snapshot else {
            return Self {
                status,
                light_taskbar,
                ..Default::default()
            };
        };
        let mut peers: Vec<TrayPeerItem> = s
            .peers
            .iter()
            .map(|p| TrayPeerItem {
                host_id: p.host_id.clone(),
                host_name: p.host_name.clone(),
                can_focus: p.direction != PeerDirection::IncomingOnly
                    && !p.remote_paused
                    && !p.awaiting_approval,
                connected: true,
                paused_locally: false,
                remote_paused: p.remote_paused,
                awaiting_approval: p.awaiting_approval,
            })
            .collect();
        for known in &s.known_peers {
            if !known.disabled || peers.iter().any(|p| p.host_id == known.host_id) {
                continue;
            }
            peers.push(TrayPeerItem {
                host_id: known.host_id.clone(),
                host_name: known.host_name.clone(),
                can_focus: false,
                connected: false,
                paused_locally: true,
                remote_paused: false,
                awaiting_approval: false,
            });
        }

        Self {
            status,
            local_host_id: s.host_id.clone(),
            local_host_name: if s.host_name.is_empty() {
                "Rimless".into()
            } else {
                s.host_name.clone()
            },
            peers,
            active_target: s.active_target_host_id.clone(),
            control_state: s.control_state.clone(),
            pending_peers: s.pending_peers.len(),
            pending_files: s.pending_incoming_files.len(),
            cursor_locked: s.cursor_locked,
            pair_code: s.pair_code.clone(),
            light_taskbar,
        }
    }
}

fn copy_text_to_clipboard(text: &str) {
    let _ = rimless_driver::set_clipboard_text(text);
}

fn format_pair_code_display(code: &str) -> String {
    let digits: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    if digits.is_ascii() && digits.len() == 6 {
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
        item("quit", "退出 Rimless", "Quit Rimless")?
    };

    let connected_count = snap
        .peers
        .iter()
        .filter(|p| p.connected && !p.awaiting_approval)
        .count();
    let status_label = if state == SharingStatus::Connected && connected_count > 0 {
        if english {
            if connected_count == 1 {
                "Connected · 1 device".to_owned()
            } else {
                format!("Connected · {connected_count} devices")
            }
        } else {
            format!("已连接 · {connected_count} 台设备")
        }
    } else {
        state.label(english).to_owned()
    };

    let menu = Menu::new(app)?;
    menu.append(&MenuItem::with_id(
        app,
        "state",
        status_label,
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
    menu.append(&item(
        "clipboard_history",
        "剪贴板历史…",
        "Clipboard history…",
    )?)?;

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
            "{} ({})",
            snap.local_host_name,
            if english { "This device" } else { "本机" }
        );
        menu.append(&CheckMenuItem::with_id(
            app,
            format!("focus:{}", snap.local_host_id),
            local_label,
            state != SharingStatus::Paused,
            local_active,
            None::<&str>,
        )?)?;
        for peer in &snap.peers {
            let active = snap.active_target.as_deref() == Some(peer.host_id.as_str());
            let title = if peer.awaiting_approval {
                format!(
                    "{} ({})",
                    peer.host_name,
                    if english {
                        "Awaiting approval"
                    } else {
                        "等待对方确认"
                    }
                )
            } else if peer.paused_locally {
                format!(
                    "{} ({})",
                    peer.host_name,
                    if english { "Paused" } else { "已暂停" }
                )
            } else if peer.remote_paused {
                format!(
                    "{} ({})",
                    peer.host_name,
                    if english {
                        "Paused by peer"
                    } else {
                        "对方已暂停"
                    }
                )
            } else {
                peer.host_name.clone()
            };
            let sub = Submenu::new(app, title, true)?;
            if peer.connected {
                sub.append(&CheckMenuItem::with_id(
                    app,
                    format!("focus:{}", peer.host_id),
                    if english {
                        "Switch to device"
                    } else {
                        "切换到此设备"
                    },
                    state != SharingStatus::Paused && peer.can_focus,
                    active,
                    None::<&str>,
                )?)?;
                sub.append(&MenuItem::with_id(
                    app,
                    format!("send_file:{}", peer.host_id),
                    if english {
                        "Send file…"
                    } else {
                        "发送文件…"
                    },
                    state != SharingStatus::Paused
                        && !peer.remote_paused
                        && !peer.awaiting_approval,
                    None::<&str>,
                )?)?;
                sub.append(&MenuItem::with_id(
                    app,
                    format!("grab_window:{}", peer.host_id),
                    if english {
                        "Grab active window"
                    } else {
                        "抓取当前窗口"
                    },
                    state != SharingStatus::Paused
                        && !peer.remote_paused
                        && !peer.awaiting_approval,
                    None::<&str>,
                )?)?;
                sub.append(&MenuItem::with_id(
                    app,
                    format!("grab_display:{}", peer.host_id),
                    if english {
                        "Grab full screen"
                    } else {
                        "抓取整屏"
                    },
                    state != SharingStatus::Paused
                        && !peer.remote_paused
                        && !peer.awaiting_approval,
                    None::<&str>,
                )?)?;
                sub.append(&PredefinedMenuItem::separator(app)?)?;
                sub.append(&MenuItem::with_id(
                    app,
                    format!("pause_peer:{}", peer.host_id),
                    if english {
                        "Pause device"
                    } else {
                        "暂停此设备"
                    },
                    true,
                    None::<&str>,
                )?)?;
            } else {
                sub.append(&MenuItem::with_id(
                    app,
                    format!("resume_peer:{}", peer.host_id),
                    if english {
                        "Resume device"
                    } else {
                        "恢复此设备"
                    },
                    true,
                    None::<&str>,
                )?)?;
            }
            menu.append(&sub)?;
        }
    }

    menu.append(&PredefinedMenuItem::separator(app)?)?;
    if state == SharingStatus::Stopped {
        menu.append(&item("start_daemon", "启动服务", "Start service")?)?;
    } else {
        menu.append(&if state == SharingStatus::Paused {
            item("pause", "恢复共享", "Resume sharing")?
        } else {
            item("pause", "暂停共享", "Pause sharing")?
        })?;

        menu.append(&CheckMenuItem::with_id(
            app,
            "lock",
            if english {
                "Lock cursor locally"
            } else {
                "锁定指针在本机"
            },
            true,
            snap.cursor_locked,
            None::<&str>,
        )?)?;
        menu.append(&item("restart_daemon", "重启服务", "Restart service")?)?;
    }

    menu.append(&PredefinedMenuItem::separator(app)?)?;
    menu.append(&quit)?;
    Ok(menu)
}

struct TrayEnglish(std::sync::atomic::AtomicBool);
struct TrayQuitFailed(std::sync::atomic::AtomicBool);

async fn refresh_tray_now(app: &AppHandle) {
    refresh_tray_with_menu(app, false).await;
}

async fn refresh_tray_with_menu(app: &AppHandle, force_menu: bool) {
    // Menu actions and the timer can overlap. Keep fetch, event and menu in the same order.
    static REFRESH: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = REFRESH.lock().await;
    let daemon_snap = fetch_daemon_snapshot().await;
    let snap_locale = daemon_snap.as_ref().and_then(|s| s.ui.locale.clone());
    if let Some(win) = app.get_webview_window("settings") {
        let _ = win.emit("daemon-status", daemon_snap.as_deref());
    }
    let snap =
        tokio::task::spawn_blocking(move || TraySnapshot::from_snapshot(daemon_snap.as_deref()))
            .await
            .unwrap_or_default();
    let locale_changed = match snap_locale.as_deref() {
        Some("en") => !app
            .state::<TrayEnglish>()
            .0
            .swap(true, std::sync::atomic::Ordering::Relaxed),
        Some("zh") => app
            .state::<TrayEnglish>()
            .0
            .swap(false, std::sync::atomic::Ordering::Relaxed),
        _ => false,
    };
    let cleared_failure = snap.status == SharingStatus::Stopped
        && app
            .state::<TrayQuitFailed>()
            .0
            .swap(false, std::sync::atomic::Ordering::Relaxed);
    let (changed, new_pending_peer) = {
        let state = app.state::<std::sync::Mutex<TraySnapshot>>();
        let mut previous = state.lock().unwrap();
        let prev_pending = previous.pending_peers;
        let diff = std::mem::replace(&mut *previous, snap.clone()) != snap;
        (diff, snap.pending_peers > prev_pending)
    };
    if new_pending_peer {
        open_or_focus_settings(app);
        if let Some(win) = app.get_webview_window("settings") {
            let _ = win.emit("open-section", "devices");
        }
    }
    if changed || cleared_failure || force_menu || locale_changed {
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
fn reveal_in_folder(path: String) -> Result<(), String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("Missing file path".into());
    }
    let target = PathBuf::from(trimmed);
    let canonical = std::fs::canonicalize(&target)
        .map_err(|_| format!("File no longer exists: {}", target.display()))?;
    #[cfg(target_os = "macos")]
    {
        let mut cmd = Command::new("open");
        if canonical.is_dir() {
            cmd.arg(&canonical);
        } else {
            cmd.arg("-R").arg(&canonical);
        }
        cmd.spawn()
            .map_err(|e| format!("Failed to open Finder ({e})"))?;
        Ok(())
    }
    #[cfg(windows)]
    {
        let mut cmd = Command::new("explorer");
        if canonical.is_dir() {
            cmd.arg(&canonical);
        } else {
            cmd.arg(format!("/select,{}", canonical.display()));
        }
        cmd.spawn()
            .map_err(|e| format!("Failed to open Explorer ({e})"))?;
        Ok(())
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let dir = if canonical.is_dir() {
            canonical
        } else {
            canonical.parent().unwrap_or(&canonical).to_path_buf()
        };
        Command::new("xdg-open")
            .arg(&dir)
            .spawn()
            .map_err(|e| format!("Failed to open folder ({e})"))?;
        Ok(())
    }
}

#[tauri::command]
fn open_config_dir() -> Result<(), String> {
    let cfg_path = DaemonConfig::default_path();
    let dir = cfg_path
        .parent()
        .ok_or_else(|| "Unable to resolve Rimless config directory".to_string())?;
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("Failed to prepare config directory ({e})"))?;
    reveal_in_folder(dir.display().to_string())
}

async fn stop_daemon_unlocked() {
    let _ = tokio::time::timeout(Duration::from_secs(4), shutdown_at(&default_ipc_path())).await;
}

async fn start_daemon_unlocked() -> Result<String, String> {
    if fetch_daemon_snapshot().await.is_some() {
        return Ok("Rimless is already running".into());
    }

    #[cfg(windows)]
    {
        // Prefer restarting via the elevated scheduled task if installed so UIPI crossing stays active.
        let mut q = Command::new("schtasks.exe");
        q.creation_flags(CREATE_NO_WINDOW)
            .args(["/Query", "/TN", "RimlessMeshDaemon"]);
        if q.output().is_ok_and(|o| o.status.success()) {
            let mut run = Command::new("schtasks.exe");
            run.creation_flags(CREATE_NO_WINDOW)
                .args(["/Run", "/TN", "RimlessMeshDaemon"]);
            if run.output().is_ok_and(|o| o.status.success())
                && wait_for_daemon(Duration::from_secs(4), Duration::from_millis(75)).await
            {
                return Ok("Rimless started".into());
            }
        }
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

fn clear_os_app_caches(include_logs: bool) {
    #[cfg(target_os = "macos")]
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        let _ =
            std::fs::remove_dir_all(home.join("Library/Caches/io.github.kasaahx.rimless.desktop"));
        let _ =
            std::fs::remove_dir_all(home.join("Library/WebKit/io.github.kasaahx.rimless.desktop"));
        if include_logs {
            let _ = std::fs::remove_dir_all(home.join("Library/Logs/Rimless"));
        }
    }

    #[cfg(windows)]
    {
        let _ = include_logs;
        if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
            let _ = std::fs::remove_dir_all(local.join("io.github.kasaahx.rimless.desktop"));
        }
    }

    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = include_logs;
    }
}

#[cfg(target_os = "macos")]
fn find_macos_app_bundle(exe: &std::path::Path) -> Option<PathBuf> {
    let mut cur = exe.parent()?;
    while let Some(parent) = cur.parent() {
        if cur
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("app"))
            && cur.join("Contents/MacOS").is_dir()
        {
            return Some(cur.to_path_buf());
        }
        cur = parent;
    }
    None
}

#[cfg(windows)]
fn remove_windows_auxiliary_entries() {
    let _ = set_login_ui(false);
    for task in ["RimlessRestartDesktop", "RimlessLaunchUI"] {
        let mut cmd = Command::new("schtasks.exe");
        cmd.creation_flags(CREATE_NO_WINDOW)
            .args(["/Delete", "/TN", task, "/F"]);
        let _ = cmd.output();
    }
    if let Some(appdata) = std::env::var_os("APPDATA").map(PathBuf::from) {
        let _ = std::fs::remove_file(
            appdata.join(r"Microsoft\Windows\Start Menu\Programs\Rimless.lnk"),
        );
    }
}

fn schedule_app_removal_after_exit() -> &'static str {
    let exe = resolve_daemon_binary();

    #[cfg(target_os = "macos")]
    {
        if let Some(bundle) = find_macos_app_bundle(&exe) {
            let _ = Command::new("/bin/sh")
                .args([
                    "-c",
                    r#"sleep 0.6; /usr/bin/osascript -e 'on run argv' -e 'tell application "Finder" to delete POSIX file (item 1 of argv)' -e 'end run' "$1""#,
                    "rimless-uninstall",
                    &bundle.display().to_string(),
                ])
                .spawn();
            return "trashed-bundle";
        }
        "cleared-only"
    }

    #[cfg(windows)]
    {
        if let Some(dir) = exe.parent() {
            let uninstaller = dir.join("uninstall.exe");
            if uninstaller.is_file() {
                let _ = Command::new(&uninstaller).spawn();
                return "launched-uninstaller";
            }
            let is_dedicated_install_dir = dir
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case("rimless"));
            if is_dedicated_install_dir {
                let exe_s = exe.display().to_string();
                let bak_s = format!("{exe_s}.bak");
                let dir_s = dir.display().to_string();
                let cache_s = std::env::var_os("LOCALAPPDATA")
                    .map(|l| {
                        PathBuf::from(l)
                            .join("io.github.kasaahx.rimless.desktop")
                            .display()
                            .to_string()
                    })
                    .unwrap_or_default();
                let mut cmdline = format!(
                    "ping -n 3 127.0.0.1 >nul & del /f /q \"{exe_s}\" & del /f /q \"{bak_s}\""
                );
                if !cache_s.is_empty() {
                    cmdline.push_str(&format!(" & rmdir /s /q \"{cache_s}\""));
                }
                cmdline.push_str(&format!(" & rmdir /q \"{dir_s}\""));
                let mut cmd = Command::new("cmd.exe");
                cmd.creation_flags(CREATE_NO_WINDOW).args(["/C", &cmdline]);
                let _ = cmd.spawn();
                return "scheduled-self-delete";
            }
        }
        "cleared-only"
    }

    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = exe;
        "cleared-only"
    }
}

/// Tier 1: Reset all global and per-peer preferences to defaults while keeping device identity
/// and trusted peer pairings intact.
#[tauri::command]
async fn reset_settings(app: AppHandle) -> Result<String, String> {
    let _guard = DAEMON_ACTION.lock().await;
    stop_daemon_unlocked().await;
    tokio::task::spawn_blocking(|| {
        DaemonConfig::reset_preferences_at(&DaemonConfig::default_path())
    })
    .await
    .map_err(|e| format!("Failed to join reset_settings ({e})"))?
    .map_err(|e| format!("Failed to reset settings ({e})"))?;
    start_daemon_unlocked().await?;
    refresh_tray_now(&app).await;
    Ok("Settings reset to defaults".into())
}

/// Tier 2: Clear all Rimless local data (config, cryptographic identity, pairings, caches)
/// and reinitialize cleanly with a fresh device identity.
#[tauri::command]
async fn reset_local_data(app: AppHandle) -> Result<String, String> {
    let _guard = DAEMON_ACTION.lock().await;
    stop_daemon_unlocked().await;
    tokio::task::spawn_blocking(|| {
        DaemonConfig::clear_local_data_at(&DaemonConfig::default_path())
            .map_err(|e| format!("Failed to clear local data ({e})"))?;
        clear_os_app_caches(false);
        Ok::<(), String>(())
    })
    .await
    .map_err(|e| format!("Failed to join reset_local_data ({e})"))??;
    start_daemon_unlocked().await?;
    refresh_tray_now(&app).await;
    Ok("Local data cleared and reinitialized".into())
}

/// Tier 3: Remove OS auto-start & firewall rules, clear all Rimless local data & caches,
/// schedule removal of the application bundle/binary, and exit cleanly.
#[tauri::command]
async fn clear_data_and_uninstall(app: AppHandle) -> Result<String, String> {
    let _guard = DAEMON_ACTION.lock().await;
    stop_daemon_unlocked().await;

    tokio::task::spawn_blocking(|| {
        let _ = daemon_command().arg("uninstall-service").output();
        #[cfg(windows)]
        remove_windows_auxiliary_entries();
        DaemonConfig::clear_local_data_at(&DaemonConfig::default_path())
            .map_err(|e| format!("Failed to clear local data ({e})"))?;
        clear_os_app_caches(true);
        Ok::<(), String>(())
    })
    .await
    .map_err(|e| format!("Failed to join uninstall cleanup ({e})"))??;

    let mode = schedule_app_removal_after_exit();
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(180)).await;
        handle.exit(0);
    });
    Ok(mode.into())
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
            daemon_rpc,
            set_tray_locale,
            hide_clipboard_popup,
            open_clipboard_popup,
            show_clipboard_preview,
            hide_clipboard_preview,
            resize_clipboard_popup,
            resize_clipboard_preview,
            read_clipboard_image_data_url,
            open_clipboard_image,
            pick_and_send_file,
            pick_file_save_dir,
            reveal_in_folder,
            open_config_dir,
            reset_settings,
            reset_local_data,
            clear_data_and_uninstall,
            open_releases,
            release_platform,
            start_daemon,
            stop_daemon,
            restart_daemon_elevated,
            request_accessibility,
            open_input_monitoring_settings,
            open_screen_capture_settings,
            get_autostart_status,
            install_autostart,
            uninstall_autostart,
        ])
        .setup(|app| {
            let saved_locale = DaemonConfig::read_ui_prefs(&DaemonConfig::default_path()).locale;
            let english = match saved_locale.as_deref() {
                Some("en") => true,
                Some("zh") => false,
                _ => sys_locale::get_locale().is_some_and(|lang| lang.starts_with("en")),
            };
            app.manage(TrayEnglish(std::sync::atomic::AtomicBool::new(english)));
            app.manage(TrayQuitFailed(std::sync::atomic::AtomicBool::new(false)));
            app.manage(PreviousFrontmostApp(std::sync::Mutex::new(None)));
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
                            // Always rebuild native CheckMenuItem state so clicking the already-active
                            // host does not leave its OS checkmark toggled off.
                            refresh_tray_with_menu(&app_handle, true).await;
                        });
                        return;
                    }
                    if let Some(host_id) = id.strip_prefix("pause_peer:") {
                        let host_id = host_id.to_owned();
                        let app_handle = app.clone();
                        tauri::async_runtime::spawn(async move {
                            let _ = call_daemon(IpcRequest::SetPeerDisabled {
                                host_id,
                                disabled: true,
                            })
                            .await;
                            refresh_tray_now(&app_handle).await;
                        });
                        return;
                    }
                    if let Some(host_id) = id.strip_prefix("resume_peer:") {
                        let host_id = host_id.to_owned();
                        let app_handle = app.clone();
                        tauri::async_runtime::spawn(async move {
                            let _ = call_daemon(IpcRequest::SetPeerDisabled {
                                host_id,
                                disabled: false,
                            })
                            .await;
                            refresh_tray_now(&app_handle).await;
                        });
                        return;
                    }
                    if let Some(host_id) = id.strip_prefix("send_file:") {
                        let host_id = host_id.to_owned();
                        let app_handle = app.clone();
                        tauri::async_runtime::spawn(async move {
                            if let Err(err) = pick_and_send_file(Some(host_id)).await {
                                eprintln!("Tray send_file failed: {err}");
                            }
                            refresh_tray_now(&app_handle).await;
                        });
                        return;
                    }
                    if let Some(host_id) = id.strip_prefix("grab_window:") {
                        let host_id = host_id.to_owned();
                        tauri::async_runtime::spawn(async move {
                            match call_daemon(IpcRequest::PullRemoteContext {
                                target_host_id: Some(host_id),
                                scope: rimless_proto::ContextScope::ActiveWindow,
                                max_width: None,
                                copy_to_clipboard: true,
                                save_path: None,
                            })
                            .await
                            {
                                Ok(IpcResponse::Ok { message, .. }) => {
                                    if let Some(msg) = message {
                                        eprintln!("Tray grab_window ok: {msg}");
                                    }
                                }
                                Ok(IpcResponse::Error { message }) => {
                                    eprintln!("Tray grab_window denied: {message}");
                                }
                                Err(err) => {
                                    eprintln!("Tray grab_window failed: {err}");
                                }
                            }
                        });
                        return;
                    }
                    if let Some(host_id) = id.strip_prefix("grab_display:") {
                        let host_id = host_id.to_owned();
                        tauri::async_runtime::spawn(async move {
                            match call_daemon(IpcRequest::PullRemoteContext {
                                target_host_id: Some(host_id),
                                scope: rimless_proto::ContextScope::Display { display_id: None },
                                max_width: None,
                                copy_to_clipboard: true,
                                save_path: None,
                            })
                            .await
                            {
                                Ok(IpcResponse::Ok { message, .. }) => {
                                    if let Some(msg) = message {
                                        eprintln!("Tray grab_display ok: {msg}");
                                    }
                                }
                                Ok(IpcResponse::Error { message }) => {
                                    eprintln!("Tray grab_display denied: {message}");
                                }
                                Err(err) => {
                                    eprintln!("Tray grab_display failed: {err}");
                                }
                            }
                        });
                        return;
                    }
                    match id {
                        "open" => open_or_focus_settings(app),
                        "clipboard_history" => toggle_clipboard_popup(app),
                        "open_pending" => {
                            open_or_focus_settings(app);
                            if let Some(win) = app.get_webview_window("settings") {
                                let _ = win.emit("open-section", "devices");
                            }
                        }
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
                                refresh_tray_with_menu(&app_handle, true).await;
                            });
                        }
                        "pause" => {
                            let app_handle = app.clone();
                            tauri::async_runtime::spawn(async move {
                                let _ = call_daemon(IpcRequest::SetPaused { paused: None }).await;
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
                        "restart_daemon" => {
                            let app_handle = app.clone();
                            tauri::async_runtime::spawn(async move {
                                let _ = stop_daemon().await;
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
            // Register OS-swallowing clipboard history shortcut and pre-warm hidden popup window.
            sync_clipboard_hotkey_from_disk(app.handle());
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
            native::unregister_clipboard_hotkey();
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
    fn tray_formats_pair_codes_without_slicing_legacy_unicode() {
        assert_eq!(format_pair_code_display("Ab12Cd"), "Ab1 2Cd");
        assert_eq!(format_pair_code_display("ééé"), "ééé");
    }

    #[test]
    fn tray_reports_pause_and_permission_errors_even_when_connected() {
        use SharingStatus::*;
        let make_snap = |connected: bool, paused: bool, capture_active: bool| {
            let v = serde_json::json!({
                "version": "0.2.0",
                "host_id": "local",
                "host_name": "Local",
                "os": "MacOS",
                "fingerprint": "abc",
                "accessibility_trusted": true,
                "capture_active": capture_active,
                "connected": connected,
                "peers": [],
                "control_state": "local",
                "cursor_locked": false,
                "paused": paused,
                "gesture_mode": "off",
                "edge_push_px": 6.0,
                "normalize_pointer_speed": true,
                "pointer_speed": 1.0,
                "udp_datagrams_sent": 0,
                "udp_datagrams_received": 0,
                "udp_replay_drops": 0,
                "udp_auth_failures": 0,
                "displays": [],
                "uptime_secs": 0
            });
            serde_json::from_value::<DaemonStatusSnapshot>(v).unwrap()
        };
        for (snap, state) in [
            (None, Stopped),
            (Some(make_snap(false, false, true)), Waiting),
            (Some(make_snap(true, false, true)), Connected),
            (Some(make_snap(true, true, true)), Paused),
            (Some(make_snap(true, false, false)), NeedsAttention),
        ] {
            assert_eq!(SharingStatus::from_snapshot(snap.as_ref()), state);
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
