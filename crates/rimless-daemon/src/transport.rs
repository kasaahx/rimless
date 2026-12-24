use std::time::Duration;

#[cfg(target_os = "macos")]
use rimless_net::{
    accept_peer_awdl, connect_peer_awdl_auto, connect_peer_awdl_service, AwdlControlListener,
};
use rimless_net::{
    accept_peer, connect_peer, discover_peers, MdnsAdvertiser, NetError, PairingAuth,
    PeerAdvertisement, PeerInfo, PeerSession, Result, StaticKeypair, TcpControlConfig,
    TcpControlListener,
};

use crate::config::{TransportMode, TransportPolicy, TransportPreference};

/// Resolved concrete backend selected by [`TransportManager`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolvedBackend {
    #[cfg(target_os = "macos")]
    Awdl { service_name: Option<String> },
    IpLan { bind_addr: String, advertise: bool },
    IpDirect { addr: String },
}

/// Multi-transport router that respects user-configured priority and falls back cleanly.
pub struct TransportManager {
    policy: TransportPolicy,
}

impl TransportManager {
    pub fn new(policy: TransportPolicy) -> Self {
        Self { policy }
    }

    /// Resolves ordered server-side listen strategy from policy + CLI overrides.
    pub fn resolve_serve_backend(
        &self,
        explicit_transport: Option<TransportPreference>,
        bind_addr: &str,
        service_name: Option<String>,
        advertise: bool,
    ) -> Result<ResolvedBackend> {
        #[cfg(not(target_os = "macos"))]
        let _ = &service_name;
        let candidates: Vec<TransportPreference> = match explicit_transport {
            Some(pref) => vec![pref],
            None => match self.policy.mode {
                TransportMode::Manual => self
                    .policy
                    .priority
                    .first()
                    .copied()
                    .into_iter()
                    .collect(),
                TransportMode::Auto => self.policy.priority.clone(),
            },
        };

        for pref in candidates {
            match pref {
                TransportPreference::Awdl => {
                    #[cfg(target_os = "macos")]
                    {
                        return Ok(ResolvedBackend::Awdl { service_name });
                    }
                    #[cfg(not(target_os = "macos"))]
                    {
                        if explicit_transport == Some(TransportPreference::Awdl) {
                            return Err(NetError::Awdl(
                                "AWDL P2P transport is only supported on macOS".into(),
                            ));
                        }
                    }
                }
                TransportPreference::Lan
                | TransportPreference::Wired
                | TransportPreference::Direct => {
                    return Ok(ResolvedBackend::IpLan {
                        bind_addr: bind_addr.to_owned(),
                        advertise,
                    });
                }
                TransportPreference::WifiDirect | TransportPreference::Bluetooth => {
                    if explicit_transport == Some(pref) {
                        return Err(NetError::Awdl(format!(
                            "transport `{pref:?}` is planned for a future release"
                        )));
                    }
                }
            }
        }

        Ok(ResolvedBackend::IpLan {
            bind_addr: bind_addr.to_owned(),
            advertise,
        })
    }

    /// Resolves ordered client-side connect attempts from policy + CLI overrides.
    pub fn resolve_connect_plan(
        &self,
        explicit_transport: Option<TransportPreference>,
        target: Option<&str>,
    ) -> Result<Vec<ResolvedBackend>> {
        let mut plan = Vec::new();
        let candidates: Vec<TransportPreference> = match explicit_transport {
            Some(pref) => vec![pref],
            None => match self.policy.mode {
                TransportMode::Manual => self
                    .policy
                    .priority
                    .first()
                    .copied()
                    .into_iter()
                    .collect(),
                TransportMode::Auto => self.policy.priority.clone(),
            },
        };

        for pref in candidates {
            match pref {
                TransportPreference::Awdl => {
                    #[cfg(target_os = "macos")]
                    {
                        let svc = target
                            .filter(|t| !t.is_empty() && !t.eq_ignore_ascii_case("auto"))
                            .filter(|t| t.parse::<std::net::SocketAddr>().is_err())
                            .map(str::to_owned);
                        plan.push(ResolvedBackend::Awdl { service_name: svc });
                    }
                    #[cfg(not(target_os = "macos"))]
                    if explicit_transport == Some(TransportPreference::Awdl) {
                        return Err(NetError::Awdl(
                            "AWDL P2P transport is only supported on macOS".into(),
                        ));
                    }
                }
                TransportPreference::Direct => {
                    if let Some(t) = target.filter(|t| !t.eq_ignore_ascii_case("auto")) {
                        if t.contains(':') {
                            plan.push(ResolvedBackend::IpDirect { addr: t.to_owned() });
                        }
                    }
                    for addr in &self.policy.direct_addrs {
                        plan.push(ResolvedBackend::IpDirect { addr: addr.clone() });
                    }
                }
                TransportPreference::Lan | TransportPreference::Wired => {
                    if let Some(t) = target.filter(|t| !t.eq_ignore_ascii_case("auto")) {
                        if t.contains(':') {
                            plan.push(ResolvedBackend::IpDirect { addr: t.to_owned() });
                            continue;
                        }
                    }
                    plan.push(ResolvedBackend::IpLan {
                        bind_addr: String::new(),
                        advertise: false,
                    });
                }
                TransportPreference::WifiDirect | TransportPreference::Bluetooth => {
                    if explicit_transport == Some(pref) {
                        return Err(NetError::Awdl(format!(
                            "transport `{pref:?}` is planned for a future release"
                        )));
                    }
                }
            }
        }

        if plan.is_empty() {
            return Err(NetError::Awdl(
                "no usable transport backend available for current configuration".into(),
            ));
        }
        Ok(plan)
    }

    /// Accepts one incoming session using the resolved server backend.
    pub async fn accept_one(
        &self,
        backend: &ResolvedBackend,
        local_info: PeerInfo,
        keypair: &StaticKeypair,
        auth: &PairingAuth,
    ) -> Result<PeerSession> {
        match backend {
            #[cfg(target_os = "macos")]
            ResolvedBackend::Awdl { service_name } => {
                let svc = service_name
                    .clone()
                    .unwrap_or_else(|| format!("rimless-{}", local_info.host_id));
                let listener = AwdlControlListener::bind(
                    0,
                    Some(&svc),
                    &local_info,
                    keypair.clone(),
                    auth.clone(),
                    TcpControlConfig::default(),
                )
                .await?;
                println!(
                    "Rimless AWDL P2P daemon advertising '{}' on port {} (fingerprint: {}, waiting for peer...)",
                    svc,
                    listener.local_port(),
                    keypair.fingerprint_hex()
                );
                accept_peer_awdl(&listener, local_info).await
            }
            ResolvedBackend::IpLan {
                bind_addr,
                advertise,
            } => {
                let listener = TcpControlListener::bind(
                    bind_addr,
                    keypair.clone(),
                    auth.clone(),
                    TcpControlConfig::default(),
                )
                .await?;
                let local_addr = listener.local_addr()?;
                let _advertiser = if *advertise {
                    let ad = PeerAdvertisement::new(
                        &local_info.host_id,
                        &local_info.host_name,
                        local_info.os,
                        local_addr.port(),
                    );
                    let adv = MdnsAdvertiser::register(&ad)?;
                    println!("Advertising mDNS service: {}", adv.fullname());
                    Some(adv)
                } else {
                    None
                };
                println!(
                    "Rimless IP daemon listening on {} (fingerprint: {}, waiting for peer...)",
                    local_addr,
                    keypair.fingerprint_hex()
                );
                accept_peer(&listener, local_info).await
            }
            ResolvedBackend::IpDirect { addr } => {
                let listener = TcpControlListener::bind(
                    addr,
                    keypair.clone(),
                    auth.clone(),
                    TcpControlConfig::default(),
                )
                .await?;
                accept_peer(&listener, local_info).await
            }
        }
    }

    /// Tries each backend in `plan` in priority order until one connects cleanly.
    pub async fn connect_first(
        &self,
        plan: &[ResolvedBackend],
        discover_timeout: Duration,
        local_info: PeerInfo,
        keypair: &StaticKeypair,
        auth: &PairingAuth,
    ) -> Result<PeerSession> {
        let mut last_err: Option<NetError> = None;

        for attempt in plan {
            let res = match attempt {
                #[cfg(target_os = "macos")]
                ResolvedBackend::Awdl { service_name } => match service_name {
                    Some(svc) => {
                        println!(
                            "Trying AWDL P2P service '{}' (fingerprint: {})...",
                            svc,
                            keypair.fingerprint_hex()
                        );
                        connect_peer_awdl_service(
                            svc,
                            keypair,
                            auth,
                            &TcpControlConfig::default(),
                            local_info.clone(),
                        )
                        .await
                    }
                    None => {
                        println!(
                            "Trying AWDL P2P auto-discovery (timeout {} ms, fingerprint: {})...",
                            discover_timeout.as_millis(),
                            keypair.fingerprint_hex()
                        );
                        connect_peer_awdl_auto(
                            discover_timeout,
                            keypair,
                            auth,
                            &TcpControlConfig::default(),
                            local_info.clone(),
                        )
                        .await
                    }
                },
                ResolvedBackend::IpDirect { addr } => {
                    println!(
                        "Trying direct IP {} (fingerprint: {})...",
                        addr,
                        keypair.fingerprint_hex()
                    );
                    connect_peer(
                        addr,
                        keypair,
                        auth,
                        &TcpControlConfig::default(),
                        local_info.clone(),
                    )
                    .await
                }
                ResolvedBackend::IpLan { .. } => {
                    println!(
                        "Trying LAN mDNS discovery (timeout {} ms)...",
                        discover_timeout.as_millis()
                    );
                    match discover_peers(discover_timeout, Some(&local_info.host_id)).await {
                        Ok(peers) => {
                            if let Some(peer) = peers.into_iter().next() {
                                if let Some(ip) = peer.addresses.first() {
                                    let target_addr = std::net::SocketAddr::new(*ip, peer.tcp_port);
                                    println!(
                                        "Discovered LAN peer '{}' at {}; connecting...",
                                        peer.host_name, target_addr
                                    );
                                    connect_peer(
                                        target_addr,
                                        keypair,
                                        auth,
                                        &TcpControlConfig::default(),
                                        local_info.clone(),
                                    )
                                    .await
                                } else {
                                    Err(NetError::Mdns("discovered peer has no IP addresses".into()))
                                }
                            } else {
                                Err(NetError::Mdns("no LAN mDNS peers discovered".into()))
                            }
                        }
                        Err(e) => Err(e),
                    }
                }
            };

            match res {
                Ok(session) => return Ok(session),
                Err(err) => {
                    tracing::info!(?attempt, %err, "transport attempt failed; trying next in priority");
                    last_err = Some(err);
                }
            }
        }

        Err(last_err.unwrap_or_else(|| NetError::Awdl("all transport attempts failed".into())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connect_plan_respects_user_priority_order() {
        let policy = TransportPolicy {
            mode: TransportMode::Auto,
            priority: vec![TransportPreference::Direct, TransportPreference::Lan],
            preferred_interface: None,
            direct_addrs: vec!["10.0.0.5:24800".into()],
        };
        let mgr = TransportManager::new(policy);
        let plan = mgr.resolve_connect_plan(None, None).unwrap();
        assert!(matches!(
            &plan[0],
            ResolvedBackend::IpDirect { addr } if addr == "10.0.0.5:24800"
        ));
        assert!(matches!(&plan[1], ResolvedBackend::IpLan { .. }));
    }
}
