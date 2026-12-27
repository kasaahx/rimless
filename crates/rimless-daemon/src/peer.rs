use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rimless_net::{PeerInfo, PeerSession};
use rimless_proto::Edge;
use rimless_topology::SeamAlign;
use tokio::sync::{mpsc, Mutex};

use crate::config::{DaemonConfig, GestureMode, PeerDirection, SafetyConfig};
use crate::ipc::IpcCommand;
use crate::mesh::{run_peer_hub, HubOptions, HubOutcome, IncomingSession};

/// Reason a live peer session ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionOutcome {
    PeerDisconnected,
    UserShutdown,
}

/// Options controlling a single-peer legacy `serve`/`connect` session (backed by [`run_peer_hub`]).
#[derive(Debug, Clone)]
pub struct PeerRuntimeOptions {
    pub config_path: PathBuf,
    pub key_fingerprint: String,
    pub daemon_started_at: Instant,
    pub enable_kvm: bool,
    pub enable_clipboard: bool,
    pub clipboard_poll_interval: Duration,
    pub remote_side: Edge,
    pub remote_align: SeamAlign,
    pub direction: PeerDirection,
    pub gesture_mode: GestureMode,
    pub safety: SafetyConfig,
    pub auto_release_secs: u64,
}

/// Builds local [`PeerInfo`] from persisted config identity and live EDID displays.
pub fn build_local_peer_info(cfg: &DaemonConfig) -> PeerInfo {
    let displays = rimless_driver::enumerate_displays().unwrap_or_default();
    PeerInfo {
        host_id: cfg.host_id.clone(),
        host_name: cfg.host_name.clone(),
        os: PeerInfo::current_os(),
        displays,
    }
}

/// Runs a single encrypted peer session on top of the unified multi-peer [`run_peer_hub`].
pub async fn run_peer_session(
    cfg: DaemonConfig,
    session: PeerSession,
    opts: PeerRuntimeOptions,
    ipc_rx: &mut mpsc::Receiver<IpcCommand>,
) -> SessionOutcome {
    let local_info = session.local_info.clone();
    let (tx, rx) = mpsc::channel::<IncomingSession>(4);
    let _ = tx
        .send(IncomingSession {
            session,
            initiated_locally: false,
        })
        .await;
    drop(tx);

    let hub_opts = HubOptions {
        config_path: opts.config_path,
        key_fingerprint: opts.key_fingerprint,
        daemon_started_at: opts.daemon_started_at,
        enable_kvm: opts.enable_kvm,
        enable_clipboard: opts.enable_clipboard,
        clipboard_poll_interval: opts.clipboard_poll_interval,
        default_side: opts.remote_side,
        default_align: opts.remote_align,
        direction_override: Some(opts.direction),
        gesture_mode: opts.gesture_mode,
        safety: opts.safety,
        auto_release_secs: opts.auto_release_secs,
        auto_approve: true,
        exit_on_last_disconnect: true,
    };

    let connected_ids = Arc::new(Mutex::new(HashSet::new()));
    match run_peer_hub(
        cfg,
        local_info,
        hub_opts,
        connected_ids,
        rx,
        ipc_rx,
        None,
        Arc::new(Mutex::new(HashMap::new())),
        Arc::new(Mutex::new(HashSet::new())),
    )
    .await
    {
        HubOutcome::LastPeerDisconnected => SessionOutcome::PeerDisconnected,
        HubOutcome::UserShutdown => SessionOutcome::UserShutdown,
    }
}
