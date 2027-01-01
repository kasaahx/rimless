use rimless_net::PeerInfo;

use crate::config::DaemonConfig;

/// Builds local [`PeerInfo`] from persisted config identity and live EDID displays.
pub fn build_local_peer_info(cfg: &DaemonConfig) -> PeerInfo {
    #[cfg(virtual_only)]
    let (os, displays) = crate::virtual_io::profile();
    #[cfg(not(virtual_only))]
    let (os, displays) = (
        PeerInfo::current_os(),
        rimless_driver::enumerate_displays().unwrap_or_default(),
    );
    PeerInfo {
        host_id: cfg.host_id.clone(),
        host_name: cfg.host_name.clone(),
        os,
        displays,
    }
}
