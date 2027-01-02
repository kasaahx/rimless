//! Public reports are projections, never serialized IPC snapshots or free-form logs.
use crate::ipc::{DaemonStatusSnapshot, IpcResponse};
use rimless_proto::{DisplayDescriptor, LogicalRect, OsKind, PhysicalSizeMm};
use serde::Serialize;

#[derive(Debug, Serialize)]
pub(crate) struct Display {
    pub logical_rect: LogicalRect,
    pub physical_mm: PhysicalSizeMm,
    pub dpi_scale: f32,
    pub primary: bool,
}

impl From<DisplayDescriptor> for Display {
    fn from(d: DisplayDescriptor) -> Self {
        Self {
            logical_rect: d.logical_rect,
            physical_mm: d.physical_mm,
            dpi_scale: d.dpi_scale,
            primary: d.primary,
        }
    }
}

#[derive(Debug, Serialize)]
pub(crate) struct Status {
    version: String,
    protocol_version: Option<u16>,
    os: OsKind,
    arch: &'static str,
    pub connected: bool,
    pub capture_active: bool,
    pub control_state: &'static str,
    paused: bool,
    accessibility_trusted: bool,
    input_monitoring_trusted: bool,
    secure_input_active: bool,
    elevated: bool,
    peer_count: usize,
    pending_peer_count: usize,
    incompatible_peer_count: usize,
    display_count: usize,
    pending_file_count: usize,
    last_heartbeat_rtt_us: Option<u64>,
    udp_datagrams_sent: u64,
    udp_datagrams_received: u64,
    udp_replay_drops: u64,
    udp_auth_failures: u64,
    uptime_secs: u64,
}

impl From<&DaemonStatusSnapshot> for Status {
    fn from(s: &DaemonStatusSnapshot) -> Self {
        Self {
            version: s.version.clone(),
            protocol_version: s.protocol_version,
            os: s.os,
            arch: std::env::consts::ARCH,
            connected: s.connected,
            capture_active: s.capture_active,
            control_state: match s.control_state.as_str() {
                "local" => "local",
                "sending" => "sending",
                "receiving" => "receiving",
                _ => "unknown",
            },
            paused: s.paused,
            accessibility_trusted: s.accessibility_trusted,
            input_monitoring_trusted: s.input_monitoring_trusted,
            secure_input_active: s.secure_input_active,
            elevated: s.elevated,
            peer_count: s.peers.len(),
            pending_peer_count: s.pending_peers.len(),
            incompatible_peer_count: s
                .known_peers
                .iter()
                .filter(|p| p.presence == "incompatible")
                .count(),
            display_count: s.displays.len(),
            pending_file_count: s.pending_incoming_files.len(),
            last_heartbeat_rtt_us: s.last_heartbeat_rtt_us,
            udp_datagrams_sent: s.udp_datagrams_sent,
            udp_datagrams_received: s.udp_datagrams_received,
            udp_replay_drops: s.udp_replay_drops,
            udp_auth_failures: s.udp_auth_failures,
            uptime_secs: s.uptime_secs,
        }
    }
}

pub(crate) fn export(s: &DaemonStatusSnapshot) -> IpcResponse {
    let report = serde_json::json!({ "schema": 1, "snapshot": Status::from(s) });
    IpcResponse::Ok {
        snapshot: None,
        message: None,
        logs: None,
        activity: None,
        diagnostics: Some(
            serde_json::to_string_pretty(&report).expect("serialize diagnostic counters"),
        ),
        clipboard_history: None,
        clipboard_entry: None,
        context_pull: None,
    }
}
