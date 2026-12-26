use std::path::{Path, PathBuf};
use std::time::Duration;

use rimless_pipeline::{KeyRuleConfig, ScrollProfile};
use rimless_proto::OsKind;
use rimless_topology::{CanvasPointMm, DisplayNode};
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot};

#[cfg(not(windows))]
use crate::config::DaemonConfig;
use crate::config::{GestureMode, HotkeysConfig, PeerDirection};

/// Summary of a connected remote peer exposed over local IPC (supports 1..N mesh peers).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RemotePeerSummary {
    pub host_id: String,
    pub host_name: String,
    pub os: OsKind,
    pub sas_code: String,
    pub transport: String,
    pub interface_name: Option<String>,
    pub direction: PeerDirection,
    pub last_heartbeat_rtt_us: Option<u64>,
    pub udp_datagrams_sent: u64,
    pub udp_datagrams_received: u64,
    pub udp_replay_drops: u64,
    pub udp_auth_failures: u64,
}

/// Summary of a newly-authenticated peer awaiting explicit local user approval before it is
/// allowed into the KVM mesh (prevents brute-forcing the 6-digit pairing code over LAN).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PendingPeerSummary {
    pub host_id: String,
    pub host_name: String,
    pub os: OsKind,
    pub sas_code: String,
    pub fingerprint: String,
    pub transport: String,
    pub remote_addr: String,
    pub key_changed: bool,
    pub waiting_secs: u64,
}

/// Single structured log record retained in the daemon's in-memory ring buffer for UI inspection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LogEntrySummary {
    pub seq: u64,
    pub timestamp_ms: u64,
    pub level: String,
    pub target: String,
    pub message: String,
}

/// Progress and completion summary for an encrypted cross-machine file transfer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileTransferSummary {
    pub transfer_id: u64,
    pub peer_host_id: String,
    pub file_name: String,
    pub direction: String,
    pub transferred_bytes: u64,
    pub total_bytes: u64,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saved_path: Option<String>,
}

/// Live snapshot of the running `rimless-daemon` returned by `IpcRequest::Status`.
///
/// Designed as the stable contract consumed by CLI commands (`rimless status`),
/// Raycast/automation scripts, and the Phase 3 Tauri v2 tray & N-host 2D millimeter canvas.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DaemonStatusSnapshot {
    pub version: String,
    pub host_id: String,
    pub host_name: String,
    pub os: OsKind,
    pub fingerprint: String,
    pub accessibility_trusted: bool,
    #[serde(default)]
    pub input_monitoring_trusted: bool,
    #[serde(default)]
    pub capture_active: bool,
    #[serde(default)]
    pub secure_input_active: bool,
    #[serde(default)]
    pub elevated: bool,
    pub connected: bool,
    /// All currently connected peers in the P2P mesh (empty when idle).
    pub peers: Vec<RemotePeerSummary>,
    /// Authenticated peers awaiting explicit local user approval before joining the mesh.
    #[serde(default)]
    pub pending_peers: Vec<PendingPeerSummary>,
    /// Convenience alias for the active/primary peer (kept for single-peer display).
    pub remote_peer: Option<RemotePeerSummary>,
    pub active_target_host_id: Option<String>,
    pub transport: Option<String>,
    pub interface_name: Option<String>,
    pub control_state: String,
    pub cursor_locked: bool,
    #[serde(default)]
    pub paused: bool,
    #[serde(default)]
    pub auto_send_files: bool,
    #[serde(default)]
    pub auto_file_peers: Vec<String>,
    pub gesture_mode: GestureMode,
    pub direction: PeerDirection,
    pub edge_push_px: f32,
    pub normalize_pointer_speed: bool,
    pub last_heartbeat_rtt_us: Option<u64>,
    pub udp_datagrams_sent: u64,
    pub udp_datagrams_received: u64,
    pub udp_replay_drops: u64,
    pub udp_auth_failures: u64,
    pub displays: Vec<DisplayNode>,
    #[serde(default)]
    pub key_rules: KeyRuleConfig,
    #[serde(default)]
    pub hotkeys: HotkeysConfig,
    #[serde(default)]
    pub pair_code: String,
    #[serde(default)]
    pub shake_to_recall: bool,
    #[serde(default)]
    pub prevent_fullscreen_crossing: bool,
    #[serde(default)]
    pub fullscreen_active: bool,
    #[serde(default)]
    pub mouse_wheel_scroll: ScrollProfile,
    #[serde(default)]
    pub trackpad_scroll: ScrollProfile,
    #[serde(default)]
    pub manual_peers: Vec<String>,
    #[serde(default)]
    pub dead_corner_mm: f32,
    #[serde(default)]
    pub switch_delay_ms: u64,
    #[serde(default)]
    pub double_tap_to_switch: bool,
    #[serde(default)]
    pub clipboard_enabled: bool,
    #[serde(default)]
    pub clipboard_max_mb: u32,
    #[serde(default)]
    pub sync_lock_keys: bool,
    #[serde(default)]
    pub sync_screen_lock: bool,
    #[serde(default)]
    pub start_minimized: bool,
    #[serde(default)]
    pub recent_transfers: Vec<FileTransferSummary>,
    pub uptime_secs: u64,
}

/// JSON-RPC request sent by a local UI or CLI client over the daemon's local IPC socket.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "snake_case")]
pub enum IpcRequest {
    /// Query current live daemon status, link health, connected peers, and 2D millimeter canvas.
    Status,
    SetPaused {
        paused: Option<bool>,
    },
    SetFileSharing {
        host_id: Option<String>,
        enabled: bool,
    },
    /// Instantly switch active input focus (`target_host_id: None` cycles Local -> Peer1 -> ...).
    SwitchHost {
        #[serde(default)]
        target_host_id: Option<String>,
    },
    /// Set or toggle (`locked: None`) Cursor Lock (`Ctrl+Option+L`).
    SetCursorLock {
        locked: Option<bool>,
    },
    /// Hot-update a display's millimeter origin on the live 2D canvas and persist to config.
    SetDisplayOrigin {
        host_id: String,
        display_id: String,
        origin_mm: CanvasPointMm,
    },
    /// Hot-update edge push-through distance in logical pixels and persist to config.
    SetEdgePushPx {
        px: f32,
    },
    /// Hot-update gesture forwarding mode (`off`, `multitouch`, `multitouch-dock`).
    SetGestureMode {
        mode: GestureMode,
    },
    /// Hot-update cross-OS modifier & shortcut/IME chord rules and persist to config.
    SetKeyRules {
        key_rules: KeyRuleConfig,
    },
    /// Hot-update mouse wheel and trackpad scroll direction/speed profiles and persist to config.
    SetScrollProfiles {
        mouse_wheel: ScrollProfile,
        trackpad: ScrollProfile,
    },
    /// Hot-update crossing ergonomics and safety toggles (Game Mode, Shake-to-Recall, edge resistance,
    /// edge dwell delay, double-tap, dead corner, clipboard policy, lock-key & screen-lock sync).
    SetSafety {
        #[serde(default)]
        edge_push_px: Option<f32>,
        #[serde(default)]
        dead_corner_mm: Option<f32>,
        #[serde(default)]
        switch_delay_ms: Option<u64>,
        #[serde(default)]
        double_tap_to_switch: Option<bool>,
        #[serde(default)]
        shake_to_recall: Option<bool>,
        #[serde(default)]
        prevent_fullscreen_crossing: Option<bool>,
        #[serde(default)]
        normalize_pointer_speed: Option<bool>,
        #[serde(default)]
        clipboard_enabled: Option<bool>,
        #[serde(default)]
        clipboard_max_mb: Option<u32>,
        #[serde(default)]
        sync_lock_keys: Option<bool>,
        #[serde(default)]
        sync_screen_lock: Option<bool>,
        #[serde(default)]
        start_minimized: Option<bool>,
    },
    /// Hot-update global switch-host and cursor-lock hotkeys and persist to config.
    SetHotkeys {
        hotkeys: HotkeysConfig,
    },
    /// Update the 6-digit pairing code persisted in `config.json`.
    SetPairCode {
        pair_code: String,
    },
    /// Manually dial and remember a peer IP address (`ip` or `ip:port`, defaulting to `:24820`).
    ConnectPeer {
        addr: String,
    },
    /// Approve a pending pairing request (`host_id: None` approves all currently pending peers).
    ApprovePeer {
        #[serde(default)]
        host_id: Option<String>,
    },
    /// Reject and disconnect a pending pairing request.
    RejectPeer {
        host_id: String,
    },
    /// Revoke trust for a previously paired peer and disconnect it if active.
    RevokePeer {
        host_id: String,
    },
    /// Send a local file over the encrypted TCP session to a connected peer (`~/Downloads/Rimless` + clipboard).
    SendFile {
        #[serde(default)]
        target_host_id: Option<String>,
        path: String,
    },
    /// Fetch live structured daemon log entries from the in-memory ring buffer.
    GetLogs {
        #[serde(default)]
        since_seq: u64,
        #[serde(default)]
        limit: usize,
    },
    /// Export a sanitized JSON diagnostics report (no private keys) for troubleshooting.
    ExportDiagnostics,
    /// Reset all display millimeter origins to clean default side-snapped positions and sync peers.
    ResetLayout,
    /// Gracefully shut down the running daemon.
    Shutdown,
}

/// JSON-RPC response returned by the running daemon.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum IpcResponse {
    Ok {
        #[serde(skip_serializing_if = "Option::is_none")]
        snapshot: Option<Box<DaemonStatusSnapshot>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        message: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        logs: Option<Vec<LogEntrySummary>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        diagnostics: Option<String>,
    },
    Error {
        message: String,
    },
}

impl IpcResponse {
    pub fn ok(snapshot: Option<Box<DaemonStatusSnapshot>>, message: Option<String>) -> Self {
        Self::Ok {
            snapshot,
            message,
            logs: None,
            diagnostics: None,
        }
    }
}

/// In-process command envelope forwarded from [`IpcServer`] into the daemon session loop.
pub struct IpcCommand {
    pub request: IpcRequest,
    pub reply: oneshot::Sender<IpcResponse>,
}

/// Default local IPC endpoint path (`~/.config/rimless/rimless.sock` on Unix,
/// `\\.\pipe\rimless-ipc` on Windows).
pub fn default_socket_path() -> PathBuf {
    #[cfg(windows)]
    {
        PathBuf::from(r"\\.\pipe\rimless-ipc")
    }
    #[cfg(not(windows))]
    {
        DaemonConfig::default_path()
            .parent()
            .map(|p| p.join("rimless.sock"))
            .unwrap_or_else(|| PathBuf::from("rimless.sock"))
    }
}

/// Local IPC server handle. Automatically removes Unix socket file (only if it still points
/// to this server's own inode, preventing a dying daemon from unlinking a restarted daemon's
/// socket) and aborts the listener on Drop.
pub struct IpcServer {
    #[allow(dead_code)]
    socket_path: PathBuf,
    #[cfg(unix)]
    socket_inode: Option<(u64, u64)>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for IpcServer {
    fn drop(&mut self) {
        self.task.abort();
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let same_inode = self.socket_inode.is_none_or(|(dev, ino)| {
                std::fs::symlink_metadata(&self.socket_path)
                    .map(|m| m.dev() == dev && m.ino() == ino)
                    .unwrap_or(false)
            });
            if same_inode {
                let _ = std::fs::remove_file(&self.socket_path);
            }
        }
    }
}

async fn handle_ipc_line(line: &str, tx: &mpsc::Sender<IpcCommand>) -> IpcResponse {
    match serde_json::from_str::<IpcRequest>(line.trim()) {
        Ok(request) => {
            let (reply_tx, reply_rx) = oneshot::channel();
            if tx
                .send(IpcCommand {
                    request,
                    reply: reply_tx,
                })
                .await
                .is_err()
            {
                IpcResponse::Error {
                    message: "daemon event loop unavailable".into(),
                }
            } else {
                tokio::time::timeout(Duration::from_secs(2), reply_rx)
                    .await
                    .ok()
                    .and_then(std::result::Result::ok)
                    .unwrap_or_else(|| IpcResponse::Error {
                        message: "daemon reply timed out".into(),
                    })
            }
        }
        Err(err) => IpcResponse::Error {
            message: format!("invalid IPC request JSON: {err}"),
        },
    }
}

#[cfg(unix)]
impl IpcServer {
    /// Binds a Unix Domain Socket at `socket_path` and forwards incoming JSON-RPC commands
    /// to `cmd_tx`.
    pub fn bind(socket_path: PathBuf, cmd_tx: mpsc::Sender<IpcCommand>) -> std::io::Result<Self> {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        use tokio::net::UnixListener;

        if let Some(parent) = socket_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let listener = match UnixListener::bind(&socket_path) {
            Err(err) if err.kind() == std::io::ErrorKind::AddrInUse => {
                use std::os::unix::fs::FileTypeExt;
                if !std::fs::symlink_metadata(&socket_path)?
                    .file_type()
                    .is_socket()
                {
                    return Err(err);
                }
                // A second launcher must not unlink the active daemon's socket.
                match std::os::unix::net::UnixStream::connect(&socket_path) {
                    Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
                        std::fs::remove_file(&socket_path)?;
                        UnixListener::bind(&socket_path)?
                    }
                    _ => return Err(err),
                }
            }
            result => result?,
        };
        let socket_inode = {
            use std::os::unix::fs::{MetadataExt, PermissionsExt};
            let _ = std::fs::set_permissions(&socket_path, std::fs::Permissions::from_mode(0o600));
            std::fs::symlink_metadata(&socket_path)
                .ok()
                .map(|m| (m.dev(), m.ino()))
        };
        let task = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let tx = cmd_tx.clone();
                tokio::spawn(async move {
                    let (read_half, mut write_half) = stream.into_split();
                    let mut reader = BufReader::new(read_half);
                    let mut line = String::new();
                    if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                        return;
                    }
                    let response = handle_ipc_line(&line, &tx).await;
                    if let Ok(mut encoded) = serde_json::to_string(&response) {
                        encoded.push('\n');
                        let _ = write_half.write_all(encoded.as_bytes()).await;
                        let _ = write_half.flush().await;
                    }
                });
            }
        });

        Ok(Self {
            socket_path,
            socket_inode,
            task,
        })
    }
}

#[cfg(windows)]
impl IpcServer {
    /// Binds a Windows Named Pipe server at `socket_path` (e.g. `\\.\pipe\rimless-ipc`).
    pub fn bind(socket_path: PathBuf, cmd_tx: mpsc::Sender<IpcCommand>) -> std::io::Result<Self> {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        use tokio::net::windows::named_pipe::ServerOptions;

        let pipe_name = socket_path.to_string_lossy().into_owned();
        let mut server = ServerOptions::new()
            .first_pipe_instance(true)
            .create(&pipe_name)?;

        let task = tokio::spawn(async move {
            loop {
                if server.connect().await.is_err() {
                    break;
                }
                let connected = server;
                server = match ServerOptions::new().create(&pipe_name) {
                    Ok(next) => next,
                    Err(_) => break,
                };
                let tx = cmd_tx.clone();
                tokio::spawn(async move {
                    let (read_half, mut write_half) = tokio::io::split(connected);
                    let mut reader = BufReader::new(read_half);
                    let mut line = String::new();
                    if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                        return;
                    }
                    let response = handle_ipc_line(&line, &tx).await;
                    if let Ok(mut encoded) = serde_json::to_string(&response) {
                        encoded.push('\n');
                        let _ = write_half.write_all(encoded.as_bytes()).await;
                        let _ = write_half.flush().await;
                    }
                });
            }
        });

        Ok(Self { socket_path, task })
    }
}

/// Sends one JSON-RPC [`IpcRequest`] to a running daemon and awaits its [`IpcResponse`].
#[cfg(unix)]
pub async fn send_ipc_request(
    socket_path: &Path,
    req: &IpcRequest,
) -> std::io::Result<IpcResponse> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixStream;

    let stream = tokio::time::timeout(Duration::from_secs(2), UnixStream::connect(socket_path))
        .await
        .map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::TimedOut, "IPC connect timed out")
        })??;

    let (read_half, mut write_half) = stream.into_split();
    let mut encoded = serde_json::to_string(req)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    encoded.push('\n');
    write_half.write_all(encoded.as_bytes()).await?;
    write_half.flush().await?;

    let mut reader = BufReader::new(read_half);
    let mut line = String::new();
    let n = tokio::time::timeout(Duration::from_secs(2), reader.read_line(&mut line))
        .await
        .map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::TimedOut, "IPC response timed out")
        })??;
    if n == 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            "daemon closed IPC connection without reply",
        ));
    }
    serde_json::from_str::<IpcResponse>(line.trim())
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

#[cfg(windows)]
pub async fn send_ipc_request(
    socket_path: &Path,
    req: &IpcRequest,
) -> std::io::Result<IpcResponse> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::windows::named_pipe::ClientOptions;

    let pipe_name = socket_path.to_string_lossy().into_owned();
    let client = ClientOptions::new().open(&pipe_name)?;
    let (read_half, mut write_half) = tokio::io::split(client);

    let mut encoded = serde_json::to_string(req)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    encoded.push('\n');
    write_half.write_all(encoded.as_bytes()).await?;
    write_half.flush().await?;

    let mut reader = BufReader::new(read_half);
    let mut line = String::new();
    let n = tokio::time::timeout(Duration::from_secs(2), reader.read_line(&mut line))
        .await
        .map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::TimedOut, "IPC response timed out")
        })??;
    if n == 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            "daemon closed IPC pipe without reply",
        ));
    }
    serde_json::from_str::<IpcResponse>(line.trim())
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn unix_socket_ipc_roundtrips_requests_and_responses() {
        let sock =
            std::env::temp_dir().join(format!("rimless-ipc-test-{}.sock", std::process::id()));
        let (tx, mut rx) = mpsc::channel::<IpcCommand>(16);
        let _server = IpcServer::bind(sock.clone(), tx).unwrap();

        let (second, _) = mpsc::channel(1);
        assert!(
            matches!(IpcServer::bind(sock.clone(), second), Err(e) if e.kind() == std::io::ErrorKind::AddrInUse)
        );

        let handler = tokio::spawn(async move {
            while let Some(cmd) = rx.recv().await {
                match cmd.request {
                    IpcRequest::SetCursorLock { locked } => {
                        let _ = cmd.reply.send(IpcResponse::Ok {
                            snapshot: None,
                            message: Some(format!("locked={locked:?}")),
                            logs: None,
                            diagnostics: None,
                        });
                    }
                    IpcRequest::Shutdown => {
                        let _ = cmd.reply.send(IpcResponse::Ok {
                            snapshot: None,
                            message: Some("bye".into()),
                            logs: None,
                            diagnostics: None,
                        });
                        break;
                    }
                    _ => {
                        let _ = cmd.reply.send(IpcResponse::Error {
                            message: "unsupported in test".into(),
                        });
                    }
                }
            }
        });

        let r1 = send_ipc_request(&sock, &IpcRequest::SetCursorLock { locked: Some(true) })
            .await
            .unwrap();
        assert_eq!(
            r1,
            IpcResponse::Ok {
                snapshot: None,
                message: Some("locked=Some(true)".into()),
                logs: None,
                diagnostics: None,
            }
        );

        let r2 = send_ipc_request(&sock, &IpcRequest::Shutdown)
            .await
            .unwrap();
        assert_eq!(
            r2,
            IpcResponse::Ok {
                snapshot: None,
                message: Some("bye".into()),
                logs: None,
                diagnostics: None,
            }
        );

        handler.await.unwrap();
    }
}
