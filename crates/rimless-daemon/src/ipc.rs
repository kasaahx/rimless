use std::path::{Path, PathBuf};
use std::time::Duration;

use rimless_proto::OsKind;
use rimless_topology::{CanvasPointMm, DisplayNode};
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot};

use crate::config::{DaemonConfig, GestureMode, PeerDirection};

/// Summary of the currently connected remote peer exposed over local IPC.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RemotePeerSummary {
    pub host_id: String,
    pub host_name: String,
    pub os: OsKind,
    pub sas_code: String,
}

/// Live snapshot of the running `rimless-daemon` returned by `IpcRequest::Status`.
///
/// Designed as the stable contract consumed by CLI commands (`rimless status`),
/// Raycast/automation scripts, and the Phase 3 Tauri v2 tray & 2D millimeter canvas.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DaemonStatusSnapshot {
    pub version: String,
    pub host_id: String,
    pub host_name: String,
    pub os: OsKind,
    pub fingerprint: String,
    pub accessibility_trusted: bool,
    pub connected: bool,
    pub remote_peer: Option<RemotePeerSummary>,
    pub transport: Option<String>,
    pub interface_name: Option<String>,
    pub control_state: String,
    pub cursor_locked: bool,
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
    pub uptime_secs: u64,
}

/// JSON-RPC request sent by a local UI or CLI client over the daemon's local IPC socket.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "snake_case")]
pub enum IpcRequest {
    /// Query current live daemon status, link health, and 2D millimeter display canvas.
    Status,
    /// Instantly switch active input focus between `Local` and `Sending` (`Ctrl+Option+Tab`).
    SwitchHost,
    /// Set or toggle (`locked: None`) Cursor Lock (`Ctrl+Option+L`).
    SetCursorLock { locked: Option<bool> },
    /// Hot-update a display's millimeter origin on the live 2D canvas and persist to config.
    SetDisplayOrigin {
        host_id: String,
        display_id: String,
        origin_mm: CanvasPointMm,
    },
    /// Hot-update edge push-through distance in logical pixels and persist to config.
    SetEdgePushPx { px: f32 },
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
    },
    Error {
        message: String,
    },
}

/// In-process command envelope forwarded from [`IpcServer`] into the daemon session loop.
pub struct IpcCommand {
    pub request: IpcRequest,
    pub reply: oneshot::Sender<IpcResponse>,
}

/// Default local IPC endpoint path (`~/.config/rimless/rimless.sock` on Unix).
pub fn default_socket_path() -> PathBuf {
    DaemonConfig::default_path()
        .parent()
        .map(|p| p.join("rimless.sock"))
        .unwrap_or_else(|| PathBuf::from("rimless.sock"))
}

/// Local IPC server handle. Automatically removes the socket file and aborts listener on Drop.
pub struct IpcServer {
    socket_path: PathBuf,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for IpcServer {
    fn drop(&mut self) {
        self.task.abort();
        #[cfg(unix)]
        let _ = std::fs::remove_file(&self.socket_path);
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
        if socket_path.exists() {
            let _ = std::fs::remove_file(&socket_path);
        }

        let listener = UnixListener::bind(&socket_path)?;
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
                    let response = match serde_json::from_str::<IpcRequest>(line.trim()) {
                        Ok(request) => {
                            let (reply_tx, reply_rx) = oneshot::channel();
                            if tx.send(IpcCommand { request, reply: reply_tx }).await.is_err() {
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
                    };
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

#[cfg(not(unix))]
impl IpcServer {
    pub fn bind(socket_path: PathBuf, _cmd_tx: mpsc::Sender<IpcCommand>) -> std::io::Result<Self> {
        let task = tokio::spawn(async {});
        Ok(Self { socket_path, task })
    }
}

/// Sends one JSON-RPC [`IpcRequest`] to a running daemon and awaits its [`IpcResponse`].
#[cfg(unix)]
pub async fn send_ipc_request(socket_path: &Path, req: &IpcRequest) -> std::io::Result<IpcResponse> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixStream;

    let stream = tokio::time::timeout(Duration::from_secs(2), UnixStream::connect(socket_path))
        .await
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "IPC connect timed out"))??;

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
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "IPC response timed out"))??;
    if n == 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            "daemon closed IPC connection without reply",
        ));
    }
    serde_json::from_str::<IpcResponse>(line.trim())
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

#[cfg(not(unix))]
pub async fn send_ipc_request(
    _socket_path: &Path,
    _req: &IpcRequest,
) -> std::io::Result<IpcResponse> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "local IPC client is currently implemented for Unix domain sockets (Windows Named Pipe planned next)",
    ))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn unix_socket_ipc_roundtrips_requests_and_responses() {
        let sock = std::env::temp_dir().join(format!(
            "rimless-ipc-test-{}.sock",
            std::process::id()
        ));
        let (tx, mut rx) = mpsc::channel::<IpcCommand>(16);
        let _server = IpcServer::bind(sock.clone(), tx).unwrap();

        let handler = tokio::spawn(async move {
            while let Some(cmd) = rx.recv().await {
                match cmd.request {
                    IpcRequest::SetCursorLock { locked } => {
                        let _ = cmd.reply.send(IpcResponse::Ok {
                            snapshot: None,
                            message: Some(format!("locked={locked:?}")),
                        });
                    }
                    IpcRequest::Shutdown => {
                        let _ = cmd.reply.send(IpcResponse::Ok {
                            snapshot: None,
                            message: Some("bye".into()),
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
            }
        );

        handler.await.unwrap();
    }
}
