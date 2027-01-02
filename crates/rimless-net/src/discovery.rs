use std::collections::HashMap;
use std::net::IpAddr;
use std::time::{Duration, Instant};

use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};
use rimless_proto::{OsKind, PROTOCOL_VERSION};
use serde::{Deserialize, Serialize};

use crate::error::{NetError, Result};

/// DNS-SD service type advertised and browsed by Rimless daemons.
pub const SERVICE_TYPE: &str = "_rimless._tcp.local.";

const TXT_KEY_VERSION: &str = "ver";
const TXT_KEY_HOST_ID: &str = "id";
const TXT_KEY_HOST_NAME: &str = "name";
const TXT_KEY_OS: &str = "os";
const TXT_KEY_UDP_PORT: &str = "udp";
const TXT_KEY_TRANSPORT: &str = "tr";

/// Metadata advertised by a local Rimless daemon over LAN mDNS.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerAdvertisement {
    pub host_id: String,
    pub host_name: String,
    pub os: OsKind,
    pub tcp_port: u16,
    pub udp_port: Option<u16>,
    pub protocol_version: u16,
}

impl PeerAdvertisement {
    pub fn new(
        host_id: impl Into<String>,
        host_name: impl Into<String>,
        os: OsKind,
        tcp_port: u16,
    ) -> Self {
        Self {
            host_id: host_id.into(),
            host_name: host_name.into(),
            os,
            tcp_port,
            udp_port: None,
            protocol_version: PROTOCOL_VERSION,
        }
    }

    pub fn with_udp_port(mut self, udp_port: u16) -> Self {
        self.udp_port = Some(udp_port);
        self
    }
}

/// A Rimless peer discovered on the local network via mDNS.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredPeer {
    pub host_id: String,
    pub host_name: String,
    pub os: OsKind,
    pub addresses: Vec<IpAddr>,
    pub tcp_port: u16,
    pub udp_port: Option<u16>,
    pub protocol_version: u16,
    pub fullname: String,
}

/// Incremental peer discovery events emitted by [`MdnsBrowser`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiscoveryEvent {
    Found(DiscoveredPeer),
    Removed { fullname: String },
}

/// Builds the DNS-SD TXT property map for a [`PeerAdvertisement`].
pub fn build_txt_properties(ad: &PeerAdvertisement) -> HashMap<String, String> {
    let mut props = HashMap::new();
    props.insert(TXT_KEY_VERSION.into(), ad.protocol_version.to_string());
    props.insert(TXT_KEY_HOST_ID.into(), ad.host_id.clone());
    props.insert(TXT_KEY_HOST_NAME.into(), ad.host_name.clone());
    props.insert(TXT_KEY_OS.into(), os_to_txt(ad.os).into());
    props.insert(TXT_KEY_TRANSPORT.into(), "ip".into());
    if let Some(udp_port) = ad.udp_port {
        props.insert(TXT_KEY_UDP_PORT.into(), udp_port.to_string());
    }
    props
}

/// Parses a [`DiscoveredPeer`] from resolved mDNS fields and TXT key-value properties.
pub fn parse_peer_from_txt(
    fullname: String,
    tcp_port: u16,
    addresses: Vec<IpAddr>,
    txt: &HashMap<String, String>,
) -> Option<DiscoveredPeer> {
    let host_id = txt.get(TXT_KEY_HOST_ID)?.trim().to_owned();
    if host_id.is_empty() {
        return None;
    }
    let host_name = txt
        .get(TXT_KEY_HOST_NAME)
        .cloned()
        .unwrap_or_else(|| host_id.clone());
    let os = txt.get(TXT_KEY_OS).and_then(|v| txt_to_os(v))?;
    let protocol_version = txt
        .get(TXT_KEY_VERSION)
        .and_then(|v| v.parse::<u16>().ok())
        .unwrap_or(PROTOCOL_VERSION);
    let udp_port = txt
        .get(TXT_KEY_UDP_PORT)
        .and_then(|v| v.parse::<u16>().ok())
        .filter(|&p| p > 0);

    Some(DiscoveredPeer {
        host_id,
        host_name,
        os,
        addresses,
        tcp_port,
        udp_port,
        protocol_version,
        fullname,
    })
}

fn ip_sort_rank(ip: IpAddr) -> u8 {
    match ip {
        IpAddr::V4(v4) if !v4.is_loopback() && !v4.is_link_local() => 0,
        IpAddr::V6(v6) if !v6.is_loopback() && (v6.segments()[0] & 0xffc0) != 0xfe80 => 1,
        IpAddr::V4(v4) if !v4.is_loopback() => 2,
        IpAddr::V6(v6) if !v6.is_loopback() => 3,
        _ => 4,
    }
}

fn os_to_txt(os: OsKind) -> &'static str {
    match os {
        OsKind::MacOS => "macos",
        OsKind::Windows => "windows",
    }
}

fn txt_to_os(raw: &str) -> Option<OsKind> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "macos" | "darwin" => Some(OsKind::MacOS),
        "windows" | "win32" => Some(OsKind::Windows),
        _ => None,
    }
}

fn sanitize_mdns_label(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('-');
    if trimmed.is_empty() {
        "rimless-host".into()
    } else {
        trimmed.chars().take(48).collect()
    }
}

fn mdns_host_label(host_id: &str) -> String {
    // Scope the SRV target hostname to Rimless's own `host_id` namespace so the user-space
    // `mdns-sd` responder NEVER collides with macOS `mDNSResponder` / Bonjour's `<ComputerName>.local.`
    // record (which otherwise triggers macOS's "local hostname already in use -> renamed to -2" alert).
    format!("rimless-{}.local.", sanitize_mdns_label(host_id))
}

/// Active mDNS advertisement handle. Automatically unregisters when dropped or shut down.
pub struct MdnsAdvertiser {
    daemon: ServiceDaemon,
    fullname: String,
    unregistered: bool,
}

impl MdnsAdvertiser {
    /// Registers a `_rimless._tcp.local.` service on the local LAN.
    pub fn register(ad: &PeerAdvertisement) -> Result<Self> {
        let daemon = ServiceDaemon::new().map_err(|e| NetError::Mdns(e.to_string()))?;
        let instance_name = format!("rimless-{}", sanitize_mdns_label(&ad.host_id));
        let host_label = mdns_host_label(&ad.host_id);
        let props = build_txt_properties(ad);

        let info = ServiceInfo::new(
            SERVICE_TYPE,
            &instance_name,
            &host_label,
            (),
            ad.tcp_port,
            props,
        )
        .map_err(|e| NetError::Mdns(e.to_string()))?
        .enable_addr_auto();

        let fullname = info.get_fullname().to_owned();
        daemon
            .register(info)
            .map_err(|e| NetError::Mdns(e.to_string()))?;

        Ok(Self {
            daemon,
            fullname,
            unregistered: false,
        })
    }

    pub fn fullname(&self) -> &str {
        &self.fullname
    }

    /// Re-registers the `_rimless._tcp.local.` record with updated metadata (e.g. after renaming
    /// the local host) without restarting the daemon.
    pub fn update(&mut self, ad: &PeerAdvertisement) -> Result<()> {
        let instance_name = format!("rimless-{}", sanitize_mdns_label(&ad.host_id));
        let host_label = mdns_host_label(&ad.host_id);
        let props = build_txt_properties(ad);

        let info = ServiceInfo::new(
            SERVICE_TYPE,
            &instance_name,
            &host_label,
            (),
            ad.tcp_port,
            props,
        )
        .map_err(|e| NetError::Mdns(e.to_string()))?
        .enable_addr_auto();

        let fullname = info.get_fullname().to_owned();
        self.daemon
            .register(info)
            .map_err(|e| NetError::Mdns(e.to_string()))?;
        self.fullname = fullname;
        self.unregistered = false;
        Ok(())
    }

    /// Gracefully unregisters the mDNS service and shuts down the background daemon.
    pub fn shutdown(mut self) -> Result<()> {
        self.unregister_inner();
        let _ = self.daemon.shutdown();
        Ok(())
    }

    fn unregister_inner(&mut self) {
        if !self.unregistered {
            self.unregistered = true;
            let _ = self.daemon.unregister(&self.fullname);
        }
    }
}

impl Drop for MdnsAdvertiser {
    fn drop(&mut self) {
        self.unregister_inner();
        let _ = self.daemon.shutdown();
    }
}

/// Continuous mDNS browser for discovering Rimless peers on the LAN.
pub struct MdnsBrowser {
    daemon: ServiceDaemon,
    receiver: mdns_sd::Receiver<ServiceEvent>,
    self_host_id: Option<String>,
}

impl MdnsBrowser {
    /// Starts browsing `_rimless._tcp.local.`, optionally ignoring `self_host_id`.
    pub fn start(self_host_id: Option<String>) -> Result<Self> {
        let daemon = ServiceDaemon::new().map_err(|e| NetError::Mdns(e.to_string()))?;
        let receiver = daemon
            .browse(SERVICE_TYPE)
            .map_err(|e| NetError::Mdns(e.to_string()))?;
        Ok(Self {
            daemon,
            receiver,
            self_host_id,
        })
    }

    /// Awaits the next [`DiscoveryEvent`] asynchronously.
    pub async fn next_event(&self) -> Option<DiscoveryEvent> {
        loop {
            let ev = self.receiver.recv_async().await.ok()?;
            if let Some(mapped) = map_service_event(ev, self.self_host_id.as_deref()) {
                return Some(mapped);
            }
        }
    }

    pub fn shutdown(self) {
        let _ = self.daemon.stop_browse(SERVICE_TYPE);
        let _ = self.daemon.shutdown();
    }
}

impl Drop for MdnsBrowser {
    fn drop(&mut self) {
        let _ = self.daemon.stop_browse(SERVICE_TYPE);
        let _ = self.daemon.shutdown();
    }
}

/// Performs a bounded one-shot LAN scan for Rimless peers over mDNS.
pub async fn discover_peers(
    timeout: Duration,
    self_host_id: Option<&str>,
) -> Result<Vec<DiscoveredPeer>> {
    let browser = MdnsBrowser::start(self_host_id.map(str::to_owned))?;
    let mut peers: HashMap<String, DiscoveredPeer> = HashMap::new();
    let deadline = Instant::now() + timeout;

    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        match tokio::time::timeout(remaining, browser.next_event()).await {
            Ok(Some(DiscoveryEvent::Found(peer))) => {
                peers.insert(peer.host_id.clone(), peer);
            }
            Ok(Some(DiscoveryEvent::Removed { fullname })) => {
                peers.retain(|_, p| p.fullname != fullname);
            }
            Ok(None) | Err(_) => break,
        }
    }

    browser.shutdown();
    let mut list: Vec<DiscoveredPeer> = peers.into_values().collect();
    list.sort_by(|a, b| {
        a.host_name
            .cmp(&b.host_name)
            .then(a.host_id.cmp(&b.host_id))
    });
    Ok(list)
}

fn map_service_event(ev: ServiceEvent, self_host_id: Option<&str>) -> Option<DiscoveryEvent> {
    match ev {
        ServiceEvent::ServiceResolved(resolved) => {
            let mut txt = HashMap::new();
            for prop in resolved.get_properties().iter() {
                txt.insert(prop.key().to_owned(), prop.val_str().to_owned());
            }
            let mut addresses: Vec<IpAddr> = resolved
                .get_addresses()
                .iter()
                .map(|scoped| scoped.to_ip_addr())
                .collect();
            addresses.sort_by_key(|ip| (ip_sort_rank(*ip), *ip));
            addresses.dedup();

            let peer = parse_peer_from_txt(
                resolved.get_fullname().to_owned(),
                resolved.get_port(),
                addresses,
                &txt,
            )?;

            if self_host_id.is_some_and(|id| id == peer.host_id) {
                return None;
            }
            Some(DiscoveryEvent::Found(peer))
        }
        ServiceEvent::ServiceRemoved(_, fullname) => Some(DiscoveryEvent::Removed { fullname }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use super::*;

    #[test]
    fn txt_properties_roundtrip_peer_metadata() {
        let ad = PeerAdvertisement::new("host-win-01", "Workstation", OsKind::Windows, 24800)
            .with_udp_port(24801);
        let txt = build_txt_properties(&ad);
        let peer = parse_peer_from_txt(
            "rimless-host-win-01._rimless._tcp.local.".into(),
            24800,
            vec![IpAddr::V4(Ipv4Addr::new(192, 168, 1, 42))],
            &txt,
        )
        .unwrap();

        assert_eq!(peer.host_id, "host-win-01");
        assert_eq!(peer.host_name, "Workstation");
        assert_eq!(peer.os, OsKind::Windows);
        assert_eq!(peer.tcp_port, 24800);
        assert_eq!(peer.udp_port, Some(24801));
        assert_eq!(peer.protocol_version, PROTOCOL_VERSION);
    }

    #[test]
    fn parse_peer_rejects_missing_required_fields() {
        let mut txt = HashMap::new();
        txt.insert("name".into(), "NoId".into());
        assert!(
            parse_peer_from_txt("x._rimless._tcp.local.".into(), 24800, vec![], &txt).is_none()
        );
    }

    #[test]
    fn mdns_host_label_uses_rimless_host_id_namespace_to_avoid_os_hostname_collision() {
        let label = mdns_host_label("macair-a1b2c3d4");
        assert_eq!(label, "rimless-macair-a1b2c3d4.local.");
        assert_ne!(label, "MacAir.local.");
    }
}
