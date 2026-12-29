use rimless_net::PeerInfo;

use crate::config::DaemonConfig;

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
