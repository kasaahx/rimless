use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

/// Matches `rimless_topology::CanvasPointMm` wire schema (`{ "x": f32, "y": f32 }`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CanvasPointMm {
    pub x: f32,
    pub y: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DisplayOriginUpdate {
    pub host_id: String,
    pub display_id: String,
    pub origin_mm: CanvasPointMm,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "snake_case")]
pub enum IpcRequest {
    Status,
    SetPaused {
        paused: Option<bool>,
    },
    SetFileSharing {
        host_id: Option<String>,
        enabled: bool,
    },
    SetIncomingFileSharing {
        host_id: String,
        enabled: bool,
    },
    AcceptIncomingFile {
        peer_host_id: String,
        transfer_id: u64,
    },
    RejectIncomingFile {
        peer_host_id: String,
        transfer_id: u64,
    },
    SwitchHost {
        #[serde(default)]
        target_host_id: Option<String>,
    },
    SetCursorLock {
        locked: Option<bool>,
    },
    SetDisplayOrigin {
        host_id: String,
        display_id: String,
        origin_mm: CanvasPointMm,
    },
    SetDisplayOrigins {
        origins: Vec<DisplayOriginUpdate>,
    },
    SetEdgePushPx {
        px: f32,
    },
    SetGestureMode {
        mode: String,
    },
    SetGestureRules {
        gesture_rules: serde_json::Value,
    },
    SetKeyRules {
        key_rules: serde_json::Value,
    },
    SetPeerDirection {
        host_id: String,
        direction: String,
    },
    SetPeerInputOverride {
        host_id: String,
        #[serde(default)]
        input_override: Option<serde_json::Value>,
    },
    SetDeviceName {
        #[serde(default)]
        host_id: Option<String>,
        display_name: String,
    },
    SetPeerDisabled {
        host_id: String,
        disabled: bool,
    },
    SetScrollProfiles {
        mouse_wheel: serde_json::Value,
        trackpad: serde_json::Value,
    },
    SetSafety {
        #[serde(skip_serializing_if = "Option::is_none")]
        edge_push_px: Option<f32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        dead_corner_mm: Option<f32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        switch_delay_ms: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        double_tap_to_switch: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        crossing_modifier: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        shake_to_recall: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        prevent_fullscreen_crossing: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        normalize_pointer_speed: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        clipboard_enabled: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        clipboard_mode: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        clipboard_max_mb: Option<u32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        sync_lock_keys: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        sync_screen_lock: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        start_minimized: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        file_save_dir: Option<String>,
    },
    SetHotkeys {
        hotkeys: serde_json::Value,
    },
    SetPairCode {
        pair_code: String,
    },
    SetAwdl {
        enabled: bool,
    },
    ConnectPeer {
        addr: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pair_code: Option<String>,
    },
    ApprovePeer {
        #[serde(default)]
        host_id: Option<String>,
    },
    RejectPeer {
        host_id: String,
    },
    RevokePeer {
        host_id: String,
    },
    SendFile {
        #[serde(default)]
        target_host_id: Option<String>,
        path: String,
    },
    GetLogs {
        #[serde(default)]
        since_seq: u64,
        #[serde(default)]
        limit: usize,
    },
    ClearLogs,
    GetInputActivity {
        #[serde(default)]
        since_seq: u64,
        #[serde(default)]
        limit: usize,
        #[serde(default)]
        enable_capture: bool,
    },
    ExportDiagnostics,
    ResetLayout,
    Shutdown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum IpcResponse {
    Ok {
        #[serde(skip_serializing_if = "Option::is_none")]
        snapshot: Option<serde_json::Value>,
        #[serde(skip_serializing_if = "Option::is_none")]
        message: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        logs: Option<serde_json::Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        activity: Option<serde_json::Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        diagnostics: Option<String>,
    },
    Error {
        message: String,
    },
}

/// Returns the default local IPC endpoint matching `rimless-daemon`:
/// `~/.config/rimless/rimless.sock` on macOS/Linux, `\\.\pipe\rimless-ipc` on Windows.
pub fn default_ipc_path() -> PathBuf {
    #[cfg(windows)]
    {
        PathBuf::from(r"\\.\pipe\rimless-ipc")
    }
    #[cfg(not(windows))]
    {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("rimless").join("rimless.sock")
    }
}

pub async fn send_ipc_request(path: &Path, request: &IpcRequest) -> io::Result<IpcResponse> {
    #[cfg(unix)]
    {
        use tokio::net::UnixStream;

        let stream = tokio::time::timeout(Duration::from_secs(2), UnixStream::connect(path))
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "IPC connect timed out"))??;
        let (read_half, mut write_half) = stream.into_split();
        let mut encoded = serde_json::to_string(request)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        encoded.push('\n');
        write_half.write_all(encoded.as_bytes()).await?;
        write_half.flush().await?;

        let mut reader = BufReader::new(read_half);
        let mut line = String::new();
        tokio::time::timeout(Duration::from_secs(2), reader.read_line(&mut line))
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "IPC response timed out"))??;
        serde_json::from_str(line.trim()).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }

    #[cfg(windows)]
    {
        use tokio::net::windows::named_pipe::ClientOptions;

        let pipe_name = path.to_string_lossy().into_owned();
        let client = ClientOptions::new().open(&pipe_name)?;
        let (read_half, mut write_half) = tokio::io::split(client);
        let mut encoded = serde_json::to_string(request)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        encoded.push('\n');
        write_half.write_all(encoded.as_bytes()).await?;
        write_half.flush().await?;

        let mut reader = BufReader::new(read_half);
        let mut line = String::new();
        tokio::time::timeout(Duration::from_secs(2), reader.read_line(&mut line))
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "IPC response timed out"))??;
        serde_json::from_str(line.trim()).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipc_request_json_matches_daemon_wire_contract() {
        let req = IpcRequest::SetDisplayOrigin {
            host_id: "mac-a".into(),
            display_id: "cg-1".into(),
            origin_mm: CanvasPointMm { x: 597.0, y: 12.5 },
        };
        let v = serde_json::to_value(&req).unwrap();
        assert_eq!(v["method"], "set_display_origin");
        assert_eq!(v["host_id"], "mac-a");
        assert_eq!(v["display_id"], "cg-1");
        assert_eq!(v["origin_mm"]["x"], 597.0);
        assert_eq!(v["origin_mm"]["y"], 12.5);
        assert!(v["origin_mm"].get("x_mm").is_none());

        let status = serde_json::to_value(IpcRequest::Status).unwrap();
        assert_eq!(status["method"], "status");

        let sw = serde_json::to_value(IpcRequest::SwitchHost {
            target_host_id: Some("win-b".into()),
        })
        .unwrap();
        assert_eq!(sw["method"], "switch_host");
        assert_eq!(sw["target_host_id"], "win-b");

        let gm = serde_json::to_value(IpcRequest::SetGestureMode {
            mode: "multitouch-dock".into(),
        })
        .unwrap();
        assert_eq!(gm["method"], "set_gesture_mode");
        assert_eq!(gm["mode"], "multitouch-dock");

        let safety = serde_json::to_value(IpcRequest::SetSafety {
            edge_push_px: Some(8.0),
            dead_corner_mm: Some(10.0),
            switch_delay_ms: Some(150),
            double_tap_to_switch: Some(false),
            crossing_modifier: None,
            shake_to_recall: Some(true),
            prevent_fullscreen_crossing: Some(true),
            normalize_pointer_speed: None,
            clipboard_enabled: Some(true),
            clipboard_mode: Some("send-only".into()),
            clipboard_max_mb: Some(16),
            sync_lock_keys: Some(true),
            sync_screen_lock: Some(false),
            start_minimized: Some(false),
            file_save_dir: None,
        })
        .unwrap();
        assert_eq!(safety["method"], "set_safety");
        assert_eq!(safety["prevent_fullscreen_crossing"], true);
        assert_eq!(safety["switch_delay_ms"], 150);
        assert_eq!(safety["clipboard_mode"], "send-only");
        assert!(safety.get("normalize_pointer_speed").is_none());

        let awdl = serde_json::to_value(IpcRequest::SetAwdl { enabled: true }).unwrap();
        assert_eq!(awdl["method"], "set_awdl");
        assert_eq!(awdl["enabled"], true);

        let cp = serde_json::to_value(IpcRequest::ConnectPeer {
            addr: "192.0.2.29".into(),
            pair_code: None,
        })
        .unwrap();
        assert_eq!(cp["method"], "connect_peer");
        assert_eq!(cp["addr"], "192.0.2.29");

        let reset = serde_json::to_value(IpcRequest::ResetLayout).unwrap();
        assert_eq!(reset["method"], "reset_layout");
    }

    #[test]
    fn ipc_response_deserializes_daemon_snake_case_payloads() {
        let ok: IpcResponse = serde_json::from_str(
            r#"{"status":"ok","message":"updated","snapshot":{"host_id":"m1"}}"#,
        )
        .unwrap();
        assert!(matches!(ok, IpcResponse::Ok { .. }));

        let err: IpcResponse =
            serde_json::from_str(r#"{"status":"error","message":"not found"}"#).unwrap();
        assert!(matches!(err, IpcResponse::Error { .. }));
    }
}
