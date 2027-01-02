//! LAN, AWDL and direct-address discovery and connection workers.
use super::*;

/// Duration of the opt-in same-code discovery probe window opened when the user
/// explicitly updates the local pairing code via `SetPairCode`.
pub const SAME_CODE_PROBE_WINDOW: Duration = Duration::from_secs(60);

/// Shared runtime coordination for LAN/AWDL peer discovery, trust-gated auto-dialing,
/// manual refresh, and live mDNS re-advertisement on rename.
#[derive(Clone)]
pub struct DiscoveryControl {
    trusted_ids: Arc<std::sync::RwLock<HashSet<String>>>,
    allow_untrusted_always: bool,
    untrusted_probe_until: Arc<std::sync::Mutex<Option<Instant>>>,
    wake: Arc<Notify>,
    wake_gen: Arc<AtomicU64>,
    refresh_gen: Arc<AtomicU64>,
    mdns_advertiser: Arc<std::sync::Mutex<Option<(MdnsAdvertiser, u16)>>>,
}

impl DiscoveryControl {
    pub fn new(initial_trusted: HashSet<String>, allow_untrusted_always: bool) -> Self {
        Self {
            trusted_ids: Arc::new(std::sync::RwLock::new(initial_trusted)),
            allow_untrusted_always,
            untrusted_probe_until: Arc::new(std::sync::Mutex::new(None)),
            wake: Arc::new(Notify::new()),
            wake_gen: Arc::new(AtomicU64::new(0)),
            refresh_gen: Arc::new(AtomicU64::new(0)),
            mdns_advertiser: Arc::new(std::sync::Mutex::new(None)),
        }
    }

    pub fn sync_trusted_from_config(&self, cfg: &DaemonConfig) {
        if let Ok(mut guard) = self.trusted_ids.write() {
            *guard = cfg.trusted_peers.keys().cloned().collect();
        }
    }

    pub fn is_trusted(&self, host_id: &str) -> bool {
        self.trusted_ids
            .read()
            .is_ok_and(|guard| guard.contains(host_id))
    }

    /// Returns `true` when background LAN/AWDL discovery should automatically dial `host_id`.
    ///
    /// Trusted peers always auto-reconnect. Untrusted peers are only probed automatically when
    /// running with an explicit CLI `--pair-code` / `--auto-approve` or during the temporary
    /// same-code probe window opened after `SetPairCode`, avoiding unsolicited handshakes and
    /// UI flicker against unrelated devices on shared networks.
    pub fn should_auto_dial(&self, host_id: &str, now: Instant) -> bool {
        if self.is_trusted(host_id) || self.allow_untrusted_always {
            return true;
        }
        let Ok(mut guard) = self.untrusted_probe_until.lock() else {
            return false;
        };
        match *guard {
            Some(deadline) if now < deadline => true,
            Some(_) => {
                *guard = None;
                false
            }
            None => false,
        }
    }

    /// Opens an opt-in window for probing discovered untrusted peers after the user edits
    /// the pairing code, and wakes all discovery workers immediately.
    pub fn open_same_code_probe_window(&self, duration: Duration) {
        if let Ok(mut guard) = self.untrusted_probe_until.lock() {
            *guard = Some(Instant::now() + duration);
        }
        self.wake_workers();
    }

    /// Requests a fresh LAN/AWDL discovery scan and resets reconnect backoff across workers.
    pub fn request_refresh(&self) {
        self.refresh_gen.fetch_add(1, Ordering::AcqRel);
        self.wake_workers();
    }

    pub fn wake_workers(&self) {
        self.wake_gen.fetch_add(1, Ordering::AcqRel);
        self.wake.notify_waiters();
    }

    pub(super) fn wake_gen(&self) -> u64 {
        self.wake_gen.load(Ordering::Acquire)
    }

    pub(super) fn refresh_gen(&self) -> u64 {
        self.refresh_gen.load(Ordering::Acquire)
    }

    pub(super) fn notified(&self) -> tokio::sync::futures::Notified<'_> {
        self.wake.notified()
    }

    pub(super) fn set_mdns_advertiser(&self, advertiser: MdnsAdvertiser, tcp_port: u16) {
        if let Ok(mut guard) = self.mdns_advertiser.lock() {
            *guard = Some((advertiser, tcp_port));
        }
    }

    /// Updates the live LAN mDNS advertisement metadata (e.g. after renaming the local device
    /// or refreshing discovery) without restarting the daemon.
    pub fn update_mdns_advertisement(&self, info: &PeerInfo) {
        if let Ok(mut guard) = self.mdns_advertiser.lock() {
            if let Some((ref mut adv, tcp_port)) = *guard {
                let ad = PeerAdvertisement::new(&info.host_id, &info.host_name, info.os, tcp_port);
                if let Err(err) = adv.update(&ad) {
                    tracing::debug!(%err, "failed to update mDNS advertisement");
                }
            }
        }
    }

    /// Unregisters and drops the active LAN mDNS advertiser on daemon shutdown.
    pub fn clear_mdns_advertiser(&self) {
        if let Ok(mut guard) = self.mdns_advertiser.lock() {
            *guard = None;
        }
    }
}

enum ScheduleWake<T> {
    Event(Option<T>),
    Tick,
    Notified,
}

/// Discovery wakes immediately on peer events or explicit wakeups (refresh / pair-code update).
/// A periodic tick retries offline peers with backoff and self-heals a closed browser.
struct DiscoverySchedule {
    retry: tokio::time::Interval,
    browsing: bool,
}

impl DiscoverySchedule {
    fn new() -> Self {
        let mut retry = tokio::time::interval(Duration::from_secs(3));
        retry.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        Self {
            retry,
            browsing: true,
        }
    }

    fn reset_browsing(&mut self, active: bool) {
        self.browsing = active;
    }

    #[cfg(test)]
    async fn next<T>(
        &mut self,
        discovery: impl std::future::Future<Output = Option<T>>,
    ) -> Option<T> {
        let wake = Notify::new();
        let notified = wake.notified();
        tokio::pin!(notified);
        match self.next_or_wake(discovery, notified).await {
            ScheduleWake::Event(ev) => ev,
            ScheduleWake::Tick | ScheduleWake::Notified => None,
        }
    }

    async fn next_or_wake<T>(
        &mut self,
        discovery: impl std::future::Future<Output = Option<T>>,
        wake: std::pin::Pin<&mut tokio::sync::futures::Notified<'_>>,
    ) -> ScheduleWake<T> {
        tokio::select! {
            _ = self.retry.tick() => ScheduleWake::Tick,
            _ = wake => ScheduleWake::Notified,
            event = discovery, if self.browsing => {
                if event.is_none() {
                    self.browsing = false;
                    self.retry.tick().await;
                }
                ScheduleWake::Event(event)
            }
        }
    }
}

/// Deterministic P2P tie-breaker preventing simultaneous duplicate dial races:
/// when two peers discover each other, only the lexicographically smaller `host_id` dials first.
pub fn should_initiate_dial(local_host_id: &str, remote_host_id: &str) -> bool {
    local_host_id != remote_host_id && local_host_id < remote_host_id
}

/// Extracts the canonical peer `host_id` from an AWDL Bonjour discovery record,
/// stripping the `"rimless-"` service-name prefix whenever TXT `host_id` is not yet resolved.
#[allow(dead_code)]
pub fn extract_awdl_host_id(txt_host_id: Option<&str>, service_name: &str) -> String {
    if let Some(id) = txt_host_id.filter(|s| !s.is_empty()) {
        return id.to_owned();
    }
    service_name
        .strip_prefix("rimless-")
        .unwrap_or(service_name)
        .to_owned()
}

/// Deterministic simultaneous-open tie-breaker for an already-connected peer:
/// when both sides dial each other at the exact same time, BOTH hosts keep the single
/// canonical session initiated by `min(local_host_id, remote_host_id)` and silently drop
/// the duplicate without aborting the live canonical session.
pub fn should_replace_existing_peer(
    local_host_id: &str,
    remote_host_id: &str,
    existing_initiated_locally: bool,
    incoming_initiated_locally: bool,
) -> bool {
    if existing_initiated_locally == incoming_initiated_locally {
        // Same-direction reconnect (e.g. peer restarted before old TCP EOF arrived): accept new.
        return true;
    }
    // Simultaneous mutual dial race: keep the connection initiated by the smaller host_id.
    let canonical_is_local = local_host_id < remote_host_id;
    incoming_initiated_locally == canonical_is_local
}

/// Context enabling live on-demand manual IP peer dialing (`IpcRequest::ConnectPeer`),
/// dynamic pair-code/name updates, discovery refresh, and live direct-address list sync inside [`run_peer_hub`].
#[derive(Clone)]
pub struct ManualDialContext {
    pub feedback: ManualDialFeedback,
    pub keypair: StaticKeypair,
    pub auth: Arc<std::sync::RwLock<PairingAuth>>,
    pub local_info: Arc<std::sync::RwLock<PeerInfo>>,
    pub direct_addrs: Arc<std::sync::RwLock<Vec<String>>>,
    pub cli_direct_addrs: Vec<String>,
    pub session_tx: mpsc::Sender<IncomingSession>,
    pub awdl_enabled: Arc<AtomicBool>,
    #[cfg_attr(not(all(target_os = "macos", feature = "awdl")), allow(dead_code))]
    pub awdl_generation: Arc<AtomicU64>,
    /// Untrusted peer IDs and addresses whose last outbound auto-dial had a mismatched
    /// pairing code. Background dialers skip these until `SetPairCode` or a successful
    /// manual `ConnectPeer` clears them, preventing self-triggered anti-brute-force throttling.
    pub pair_code_mismatch: Arc<Mutex<HashSet<String>>>,
    /// Shared discovery policy, trust gate, manual refresh, and live mDNS re-advertisement.
    pub discovery: DiscoveryControl,
}

impl ManualDialContext {
    pub(super) fn has_address(&self, address: &str) -> bool {
        self.direct_addrs
            .read()
            .is_ok_and(|list| list.iter().any(|item| item == address))
    }
}

pub(crate) fn rebuild_live_direct_addrs(
    cfg: &DaemonConfig,
    cli_direct_addrs: &[String],
) -> Vec<String> {
    let mut merged = Vec::new();
    for addr in cli_direct_addrs
        .iter()
        .chain(&cfg.transport.direct_addrs)
        .cloned()
        .chain(cfg.remembered_peer_addrs())
    {
        if !merged.contains(&addr) {
            merged.push(addr);
        }
    }
    merged
}

fn read_live_auth(shared: &Arc<std::sync::RwLock<PairingAuth>>) -> PairingAuth {
    shared
        .read()
        .map(|g| g.clone())
        .unwrap_or(PairingAuth::Unauthenticated)
}

fn read_live_info(shared: &Arc<std::sync::RwLock<PeerInfo>>) -> PeerInfo {
    shared
        .read()
        .map(|g| g.clone())
        .expect("local_info lock poisoned")
}

/// Spawns macOS AWDL P2P listener + browser + reconnect watchdog tasks (`_rimless-awdl._tcp`).
#[cfg(all(target_os = "macos", feature = "awdl"))]
pub(super) async fn spawn_awdl_mesh_workers(
    local_info: &PeerInfo,
    dial_ctx: &ManualDialContext,
    connected_ids: &Arc<Mutex<HashSet<String>>>,
    discovered_peers: &Arc<Mutex<HashMap<String, DiscoveredPeerRecord>>>,
) -> Vec<JoinHandle<()>> {
    let mut workers = Vec::new();
    // Per-generation AWDL in-flight dial set so toggling AWDL off/on can never leak or
    // interfere with LAN `in_flight_dials` or a newer AWDL worker generation.
    let awdl_dials: Arc<Mutex<HashSet<String>>> = Arc::new(Mutex::new(HashSet::new()));
    let initial_auth = read_live_auth(&dial_ctx.auth);
    let svc_name = format!("rimless-{}", local_info.host_id);
    match AwdlControlListener::bind(
        0,
        Some(&svc_name),
        local_info,
        dial_ctx.keypair.clone(),
        initial_auth,
        TcpControlConfig::default(),
    )
    .await
    {
        Ok(listener) => {
            println!(
                "Mesh AWDL listener ready advertising '{}' on port {} (_rimless-awdl._tcp)",
                svc_name,
                listener.local_port()
            );
            let tx = dial_ctx.session_tx.clone();
            let shared_info = Arc::clone(&dial_ctx.local_info);
            let shared_auth = Arc::clone(&dial_ctx.auth);
            let accept_slots = Arc::new(Semaphore::new(32));
            workers.push(tokio::spawn(async move {
                loop {
                    let Ok(permit) = accept_slots.clone().acquire_owned().await else {
                        break;
                    };
                    match accept_pending_awdl(&listener).await {
                        Ok(pending) => {
                            let tx2 = tx.clone();
                            let info_r = Arc::clone(&shared_info);
                            let auth_r = Arc::clone(&shared_auth);
                            tokio::spawn(async move {
                                let _permit = permit;
                                let info = read_live_info(&info_r);
                                let auth = read_live_auth(&auth_r);
                                match pending.complete(info, auth).await {
                                    Ok(sess) => {
                                        let _ = tx2.send(IncomingSession::inbound(sess)).await;
                                    }
                                    Err(err) => {
                                        tracing::debug!(%err, "mesh AWDL handshake failed");
                                    }
                                }
                            });
                        }
                        Err(err) => {
                            drop(permit);
                            tracing::debug!(%err, "mesh AWDL accept failed");
                            tokio::time::sleep(Duration::from_millis(250)).await;
                        }
                    }
                }
            }));
        }
        Err(err) => {
            tracing::warn!(%err, "mesh AWDL listener failed to bind");
        }
    }

    {
        let tx = dial_ctx.session_tx.clone();
        let shared_info = Arc::clone(&dial_ctx.local_info);
        let kp = dial_ctx.keypair.clone();
        let shared_auth = Arc::clone(&dial_ctx.auth);
        let awdl_flag = Arc::clone(&dial_ctx.awdl_enabled);
        let awdl_gen = Arc::clone(&dial_ctx.awdl_generation);
        let expected_gen = awdl_gen.load(Ordering::Acquire);
        let conn_ids = Arc::clone(connected_ids);
        let dials = Arc::clone(&awdl_dials);
        let discovered_awdl = Arc::clone(discovered_peers);
        let pair_mismatch_b = Arc::clone(&dial_ctx.pair_code_mismatch);
        let discovery_ctl = dial_ctx.discovery.clone();
        let initial_browser = AwdlBrowser::start(Some(local_info.host_id.clone()))
            .await
            .ok();
        workers.push(tokio::spawn(async move {
            let mut browser = initial_browser;
            let mut known_awdl = HashMap::<String, String>::new();
            let retries: Arc<Mutex<HashMap<String, DirectRetry>>> =
                Arc::new(Mutex::new(HashMap::new()));
            let mut schedule = DiscoverySchedule::new();
            schedule.reset_browsing(browser.is_some());
            let mut last_wake_gen = discovery_ctl.wake_gen();
            let mut last_refresh_gen = discovery_ctl.refresh_gen();
            loop {
                if !awdl_flag.load(Ordering::Acquire)
                    || awdl_gen.load(Ordering::Acquire) != expected_gen
                {
                    break;
                }
                let notified = discovery_ctl.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                let wake_kind = if discovery_ctl.wake_gen() != last_wake_gen {
                    ScheduleWake::Notified
                } else {
                    let event_fut = async {
                        match browser.as_ref() {
                            Some(b) => b.next_event().await,
                            None => std::future::pending().await,
                        }
                    };
                    schedule.next_or_wake(event_fut, notified).await
                };
                if !awdl_flag.load(Ordering::Acquire)
                    || awdl_gen.load(Ordering::Acquire) != expected_gen
                {
                    break;
                }
                last_wake_gen = discovery_ctl.wake_gen();
                let current_refresh = discovery_ctl.refresh_gen();
                if current_refresh != last_refresh_gen {
                    last_refresh_gen = current_refresh;
                    retries.lock().await.clear();
                    known_awdl.clear();
                    {
                        let mut guard = discovered_awdl.lock().await;
                        for rec in guard.values_mut() {
                            rec.awdl_service = None;
                        }
                        guard.retain(|_, rec| !rec.addresses.is_empty());
                    }
                    let local_host_id = read_live_info(&shared_info).host_id;
                    browser = AwdlBrowser::start(Some(local_host_id)).await.ok();
                    schedule.reset_browsing(browser.is_some());
                    continue;
                }

                let changed = match wake_kind {
                    ScheduleWake::Event(Some(ev)) => {
                        let peer = match ev {
                            AwdlDiscoveryEvent::Found(p) => p,
                            AwdlDiscoveryEvent::Removed { service_name } => {
                                let fallback_rid = extract_awdl_host_id(None, &service_name);
                                known_awdl.retain(|rid, svc| {
                                    svc != &service_name && rid != &fallback_rid
                                });
                                let mut guard = discovered_awdl.lock().await;
                                let mut to_remove = Vec::new();
                                for (rid, rec) in guard.iter_mut() {
                                    if rec.awdl_service.as_deref() == Some(service_name.as_str())
                                        || rid == &fallback_rid
                                    {
                                        rec.awdl_service = None;
                                        if rec.addresses.is_empty() {
                                            to_remove.push(rid.clone());
                                        }
                                    }
                                }
                                for rid in to_remove {
                                    guard.remove(&rid);
                                }
                                continue;
                            }
                        };
                        let remote_id =
                            extract_awdl_host_id(peer.host_id.as_deref(), &peer.service_name);
                        let local_host_id = read_live_info(&shared_info).host_id;
                        if remote_id == local_host_id {
                            continue;
                        }
                        {
                            // Merge without clobbering existing LAN mDNS addresses/port for dual-discovered peers.
                            let mut guard = discovered_awdl.lock().await;
                            if let Some(existing) = guard.get_mut(&remote_id) {
                                existing.awdl_service = Some(peer.service_name.clone());
                                if existing.addresses.is_empty() {
                                    existing.protocol_version = peer.protocol_version;
                                    if let Some(name) = peer.host_name.clone() {
                                        existing.host_name = name;
                                    }
                                    if let Some(os) = peer.os {
                                        existing.os = os;
                                    }
                                    existing.fullname = peer.service_name.clone();
                                }
                            } else {
                                guard.insert(
                                    remote_id.clone(),
                                    DiscoveredPeerRecord {
                                        protocol_version: peer.protocol_version,
                                        host_id: remote_id.clone(),
                                        host_name: peer
                                            .host_name
                                            .clone()
                                            .unwrap_or_else(|| remote_id.clone()),
                                        os: peer.os.unwrap_or(rimless_proto::OsKind::MacOS),
                                        addresses: Vec::new(),
                                        tcp_port: 0,
                                        fullname: peer.service_name.clone(),
                                        awdl_service: Some(peer.service_name.clone()),
                                    },
                                );
                            }
                        }
                        if peer
                            .protocol_version
                            .is_some_and(|v| v != rimless_proto::PROTOCOL_VERSION)
                        {
                            known_awdl.remove(&remote_id);
                            continue;
                        }

                        let changed_service = known_awdl
                            .get(&remote_id)
                            .is_none_or(|old| old != &peer.service_name);
                        if changed_service {
                            retries.lock().await.remove(&remote_id);
                        }
                        known_awdl.insert(remote_id.clone(), peer.service_name);
                        Some(remote_id)
                    }
                    ScheduleWake::Event(None) => {
                        browser = None;
                        None
                    }
                    ScheduleWake::Notified => {
                        retries.lock().await.clear();
                        None
                    }
                    ScheduleWake::Tick => {
                        if browser.is_none() {
                            let local_host_id = read_live_info(&shared_info).host_id;
                            browser = AwdlBrowser::start(Some(local_host_id)).await.ok();
                            schedule.reset_browsing(browser.is_some());
                        }
                        None
                    }
                };
                let local_host_id = read_live_info(&shared_info).host_id;
                let now = Instant::now();
                for (id, service) in &known_awdl {
                    if changed.as_ref().is_some_and(|target| target != id) {
                        continue;
                    }
                    let remote_id = id.clone();
                    if !awdl_flag.load(Ordering::Acquire)
                        || awdl_gen.load(Ordering::Acquire) != expected_gen
                        || !discovery_ctl.should_auto_dial(&remote_id, now)
                        || pair_mismatch_b.lock().await.contains(&remote_id)
                    {
                        continue;
                    }
                    let online = conn_ids.lock().await.contains(&remote_id);
                    if !retries
                        .lock()
                        .await
                        .entry(remote_id.clone())
                        .or_default()
                        .ready(online, now)
                    {
                        continue;
                    }
                    if !dials.lock().await.insert(remote_id.clone()) {
                        continue;
                    }
                    let primary_dialer = should_initiate_dial(&local_host_id, &remote_id);
                    spawn_awdl_peer_dial(
                        remote_id,
                        service.clone(),
                        primary_dialer,
                        if changed.is_some() { 2 } else { 1 },
                        expected_gen,
                        tx.clone(),
                        Arc::clone(&shared_info),
                        kp.clone(),
                        Arc::clone(&shared_auth),
                        Arc::clone(&awdl_flag),
                        Arc::clone(&awdl_gen),
                        Arc::clone(&conn_ids),
                        Arc::clone(&dials),
                        Arc::clone(&retries),
                    );
                }
            }
        }));
    }

    workers
}

#[cfg(all(target_os = "macos", feature = "awdl"))]
#[allow(clippy::too_many_arguments)]
fn spawn_awdl_peer_dial(
    remote_id: String,
    svc: String,
    primary_dialer: bool,
    max_attempts: usize,
    expected_gen: u64,
    tx: mpsc::Sender<IncomingSession>,
    shared_info: Arc<std::sync::RwLock<PeerInfo>>,
    kp: StaticKeypair,
    shared_auth: Arc<std::sync::RwLock<PairingAuth>>,
    awdl_flag: Arc<AtomicBool>,
    awdl_gen: Arc<AtomicU64>,
    conn_ids: Arc<Mutex<HashSet<String>>>,
    dials: Arc<Mutex<HashSet<String>>>,
    retries: Arc<Mutex<HashMap<String, DirectRetry>>>,
) {
    tokio::spawn(async move {
        let still_active = || {
            awdl_flag.load(Ordering::Acquire) && awdl_gen.load(Ordering::Acquire) == expected_gen
        };
        if !primary_dialer {
            tokio::time::sleep(Duration::from_millis(2_500)).await;
            if !still_active() || conn_ids.lock().await.contains(&remote_id) {
                dials.lock().await.remove(&remote_id);
                return;
            }
        }
        let mut connected = false;
        let mut attempted = false;
        for attempt in 1..=max_attempts.max(1) {
            if !still_active() || conn_ids.lock().await.contains(&remote_id) {
                break;
            }
            attempted = true;
            let info = read_live_info(&shared_info);
            let auth = read_live_auth(&shared_auth);
            match connect_peer_awdl_service(&svc, &kp, &auth, &TcpControlConfig::default(), info)
                .await
            {
                Ok(sess) => {
                    connected = true;
                    retries.lock().await.remove(&remote_id);
                    if still_active() && !conn_ids.lock().await.contains(&remote_id) {
                        let _ = tx.send(IncomingSession::auto_outbound(sess)).await;
                        // Brief cooldown inside worker-local `awdl_dials` prevents duplicate Found events from double-dialing.
                        tokio::time::sleep(Duration::from_millis(1_500)).await;
                    }
                    break;
                }
                Err(err) => {
                    tracing::debug!(
                        %err,
                        service = %svc,
                        attempt,
                        max_attempts,
                        "AWDL dial attempt failed"
                    );
                    if attempt < max_attempts {
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                }
            }
        }
        if attempted && !connected && still_active() && !conn_ids.lock().await.contains(&remote_id)
        {
            retries
                .lock()
                .await
                .entry(remote_id.clone())
                .or_default()
                .failed(Instant::now());
        }
        dials.lock().await.remove(&remote_id);
    });
}

/// The UI shows one prompt. Older attempts can still connect, but their
/// delayed errors must not overwrite the latest user's result.
#[derive(Clone, Default)]
pub struct ManualDialFeedback(Arc<std::sync::Mutex<DialAttempt>>);

#[derive(Default)]
struct DialAttempt {
    serial: u64,
    address: String,
    host_id: Option<String>,
    issue: Option<crate::ipc::ManualDialIssue>,
}

impl ManualDialFeedback {
    pub(super) fn begin(&self, address: &str) -> u64 {
        self.begin_target(address, None)
    }

    pub(super) fn begin_target(&self, address: &str, host_id: Option<String>) -> u64 {
        let mut current = self.0.lock().unwrap();
        current.serial = current.serial.wrapping_add(1);
        current.address = address.to_owned();
        current.host_id = host_id;
        current.issue = None;
        current.serial
    }

    pub(super) fn issue(&self) -> Option<crate::ipc::ManualDialIssue> {
        self.0.lock().unwrap().issue.clone()
    }

    pub(super) fn remove(&self, address: &str) {
        let mut current = self.0.lock().unwrap();
        if current.address == address {
            current.address.clear();
            current.host_id = None;
            current.issue = None;
        }
    }

    /// Clears any stale manual-dial error once the target peer connects (via LAN, AWDL, or inbound).
    pub(super) fn clear_for_peer(&self, host_id: &str, peer_addr: Option<&str>) {
        let mut current = self.0.lock().unwrap();
        let matches_host = current.host_id.as_deref() == Some(host_id);
        let matches_addr =
            peer_addr.is_some_and(|addr| !current.address.is_empty() && current.address == addr);
        if matches_host || matches_addr {
            current.address.clear();
            current.host_id = None;
            current.issue = None;
        }
    }

    pub(super) fn request_code_for(&self, address: &str) {
        let mut current = self.0.lock().unwrap();
        if current.address == address {
            current.issue = Some(crate::ipc::ManualDialIssue {
                address: address.to_owned(),
                host_id: current.host_id.clone(),
                remote_version: Some(rimless_proto::PROTOCOL_VERSION),
                needs_pair_code: true,
            });
        }
    }

    pub(super) fn report(&self, serial: u64, remote_version: Option<u16>, needs_pair_code: bool) {
        let mut current = self.0.lock().unwrap();
        if current.serial == serial && !current.address.is_empty() {
            current.issue = Some(crate::ipc::ManualDialIssue {
                address: current.address.clone(),
                host_id: current.host_id.clone(),
                remote_version,
                needs_pair_code,
            });
        }
    }
}

#[test]
fn late_dial_errors_cannot_replace_newer_feedback_or_restore_removed_addresses() {
    let feedback = ManualDialFeedback::default();
    let first = feedback.begin("desktop");
    let second = feedback.begin("laptop");
    feedback.report(first, None, false);
    assert!(feedback.issue().is_none());
    feedback.report(second, Some(5), true);
    assert_eq!(feedback.issue().unwrap().address, "laptop");
    feedback.remove("laptop");
    feedback.report(second, None, false);
    assert!(feedback.issue().is_none());

    let third = feedback.begin_target("MacMini", Some("peer-mini".into()));
    feedback.report(third, None, false);
    assert!(feedback.issue().is_some());
    feedback.clear_for_peer("other-peer", None);
    assert!(feedback.issue().is_some());
    feedback.clear_for_peer("peer-mini", None);
    assert!(feedback.issue().is_none());
}

/// Normalizes a user-entered peer endpoint (`"192.0.2.29"`, `"[::1]:24820"`, `"my-pc:24820"`)
/// into a dialable `host:port` string, defaulting to Rimless's standard port `24820`.
pub fn normalize_peer_addr(raw: &str) -> Option<String> {
    let addr = raw.trim();
    if let Ok(sock) = addr.parse::<SocketAddr>() {
        return (sock.port() != 0).then(|| sock.to_string());
    }
    if let Ok(ip) = addr.parse::<std::net::IpAddr>() {
        return Some(SocketAddr::new(ip, 24820).to_string());
    }
    if let Some(inner) = addr.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        return normalize_peer_addr(&format!("[{inner}]:24820"));
    }
    let (host, port) = match addr.rsplit_once(':') {
        Some((host, port)) if port.bytes().all(|b| b.is_ascii_digit()) => {
            (host, port.parse::<u16>().ok()?)
        }
        Some(_) => return None,
        None => (addr, 24820),
    };
    let name = host.strip_suffix('.').unwrap_or(host);
    if port == 0
        || name.len() > 253
        || name.split('.').any(|label| {
            label.is_empty()
                || label.len() > 63
                || label.starts_with('-')
                || label.ends_with('-')
                || !label
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_'))
        })
        || (name.contains('.')
            && name.bytes().all(|b| b.is_ascii_digit() || b == b'.')
            && name.parse::<std::net::Ipv4Addr>().is_err())
    {
        return None;
    }
    Some(format!("{host}:{port}"))
}

#[test]
fn peer_endpoint_validation_precedes_persistence() {
    for (raw, expected) in [
        (" desk.local ", "desk.local:24820"),
        ("desk:99", "desk:99"),
        ("::1", "[::1]:24820"),
        ("[::1]", "[::1]:24820"),
        ("[::1]:99", "[::1]:99"),
        ("127.0.0.1", "127.0.0.1:24820"),
    ] {
        assert_eq!(normalize_peer_addr(raw).as_deref(), Some(expected));
    }
    for raw in [
        "",
        ":123",
        "desk:0",
        "desk:65536",
        "desk:abc",
        "desk:",
        "bad host",
        "https://desk",
        "127.0.0.999",
        "a..b",
        "[bad]",
        "desk:2:3",
    ] {
        assert_eq!(normalize_peer_addr(raw), None, "{raw}");
    }
}

#[derive(Default)]
struct DirectRetry {
    failures: u32,
    next: Option<Instant>,
}

impl DirectRetry {
    fn ready(&mut self, online: bool, now: Instant) -> bool {
        if online {
            *self = Self::default();
            return false;
        }
        self.next.is_none_or(|deadline| now >= deadline)
    }

    fn failed(&mut self, now: Instant) {
        let seconds = (3_u64 << self.failures.min(5)).min(60);
        self.next = Some(now + Duration::from_secs(seconds));
        self.failures = self.failures.saturating_add(1);
    }
}

#[test]
fn reconnect_backs_off_and_resets_when_peer_connects_elsewhere() {
    let mut retry = DirectRetry::default();
    let mut now = Instant::now();
    for delay in [3, 6, 12, 24, 48, 60, 60] {
        assert!(retry.ready(false, now));
        retry.failed(now);
        now += Duration::from_secs(delay);
        assert!(!retry.ready(false, now - Duration::from_millis(1)));
    }
    retry.failed(now);
    assert!(!retry.ready(true, now));
    assert!(retry.ready(false, now));
}

#[allow(clippy::too_many_arguments)]
fn spawn_lan_peer_dial(
    pid: String,
    addrs: Vec<std::net::IpAddr>,
    tcp_port: u16,
    prefer_awdl_delay: bool,
    primary_dialer: bool,
    tx: mpsc::Sender<IncomingSession>,
    info_r: Arc<std::sync::RwLock<PeerInfo>>,
    kp: StaticKeypair,
    auth_r: Arc<std::sync::RwLock<PairingAuth>>,
    conn_ids: Arc<Mutex<HashSet<String>>>,
    dials: Arc<Mutex<HashSet<String>>>,
    retries: Arc<Mutex<HashMap<String, DirectRetry>>>,
) {
    tokio::spawn(async move {
        let delay_ms = match (prefer_awdl_delay, primary_dialer) {
            (true, true) => 3_000,
            (true, false) => 5_500,
            (false, true) => 0,
            (false, false) => 2_500,
        };
        if delay_ms > 0 {
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            if conn_ids.lock().await.contains(&pid) {
                dials.lock().await.remove(&pid);
                return;
            }
        }
        let dial_cfg = TcpControlConfig {
            handshake_timeout: Duration::from_secs(3),
            ..Default::default()
        };
        let info = read_live_info(&info_r);
        let auth = read_live_auth(&auth_r);
        let mut connected = false;
        let mut attempted = false;
        for ip in addrs {
            if ip.is_loopback() || conn_ids.lock().await.contains(&pid) {
                continue;
            }
            attempted = true;
            let target = SocketAddr::new(ip, tcp_port);
            if let Ok(sess) = connect_peer(target, &kp, &auth, &dial_cfg, info.clone()).await {
                connected = true;
                retries.lock().await.remove(&pid);
                let _ = tx.send(IncomingSession::auto_outbound(sess)).await;
                // Brief cooldown inside worker-local `lan_dials` avoids duplicate dials while hub admits.
                tokio::time::sleep(Duration::from_millis(1_500)).await;
                break;
            }
        }
        if attempted && !connected && !conn_ids.lock().await.contains(&pid) {
            retries
                .lock()
                .await
                .entry(pid.clone())
                .or_default()
                .failed(Instant::now());
        }
        dials.lock().await.remove(&pid);
    });
}

/// Spawns fully symmetric dual-stack P2P listeners (macOS AWDL `_rimless-awdl._tcp` + LAN IP
/// `_rimless._tcp.local.`) and continuous discovery browsers feeding accepted & dialed
/// [`PeerSession`]s into `session_tx`.
#[allow(clippy::too_many_arguments)]
pub async fn spawn_symmetric_mesh_workers(
    shared_local_info: Arc<std::sync::RwLock<PeerInfo>>,
    keypair: StaticKeypair,
    shared_auth: Arc<std::sync::RwLock<PairingAuth>>,
    ip_bind_addr: String,
    awdl_enabled: Arc<AtomicBool>,
    enable_lan: bool,
    shared_direct_addrs: Arc<std::sync::RwLock<Vec<String>>>,
    mut addr_to_host: HashMap<String, String>,
    connected_ids: Arc<Mutex<HashSet<String>>>,
    session_tx: mpsc::Sender<IncomingSession>,
    discovered_peers: Arc<Mutex<HashMap<String, DiscoveredPeerRecord>>>,
    pair_code_mismatch: Arc<Mutex<HashSet<String>>>,
    discovery: DiscoveryControl,
) -> rimless_net::Result<Vec<JoinHandle<()>>> {
    let mut workers = Vec::new();
    let initial_info = read_live_info(&shared_local_info);
    let initial_auth = read_live_auth(&shared_auth);

    // 1. LAN IP TCP listener + mDNS advertiser (`_rimless._tcp.local.`) — works across macOS & Windows!
    if enable_lan {
        // A loopback-only mesh must neither discover LAN peers nor fall back to a public bind.
        let loopback = ip_bind_addr
            .parse::<SocketAddr>()
            .is_ok_and(|a| a.ip().is_loopback());
        let listener_res = match TcpControlListener::bind(
            &ip_bind_addr,
            keypair.clone(),
            initial_auth.clone(),
            TcpControlConfig::default(),
        )
        .await
        {
            Ok(l) => Ok(l),
            Err(err) if loopback => return Err(err),
            Err(err) => {
                tracing::warn!(
                    %err,
                    bind = %ip_bind_addr,
                    "preferred mesh IP port unavailable (e.g. Deskflow/Synergy conflict); falling back to ephemeral port"
                );
                TcpControlListener::bind(
                    "0.0.0.0:0",
                    keypair.clone(),
                    initial_auth,
                    TcpControlConfig::default(),
                )
                .await
            }
        };
        match listener_res {
            Ok(listener) => {
                let local_addr = listener.local_addr()?;
                let ad = PeerAdvertisement::new(
                    &initial_info.host_id,
                    &initial_info.host_name,
                    initial_info.os,
                    local_addr.port(),
                );
                let adv_label = if loopback {
                    "disabled (loopback)".to_owned()
                } else if let Ok(adv) = MdnsAdvertiser::register(&ad) {
                    let fullname = adv.fullname().to_owned();
                    discovery.set_mdns_advertiser(adv, local_addr.port());
                    fullname
                } else {
                    "unavailable".to_owned()
                };
                println!(
                    "Mesh IP listener ready on {} (mDNS: {})",
                    local_addr, adv_label
                );
                let tx = session_tx.clone();
                let info_r = Arc::clone(&shared_local_info);
                let auth_r = Arc::clone(&shared_auth);
                let accept_slots = Arc::new(Semaphore::new(32));
                workers.push(tokio::spawn(async move {
                    loop {
                        let Ok(permit) = accept_slots.clone().acquire_owned().await else {
                            break;
                        };
                        match accept_pending_ip(&listener).await {
                            Ok(pending) => {
                                let tx2 = tx.clone();
                                let info_r2 = Arc::clone(&info_r);
                                let auth_r2 = Arc::clone(&auth_r);
                                tokio::spawn(async move {
                                    let _permit = permit;
                                    let info = read_live_info(&info_r2);
                                    let auth = read_live_auth(&auth_r2);
                                    match pending.complete(info, auth).await {
                                        Ok(sess) => {
                                            let _ = tx2.send(IncomingSession::inbound(sess)).await;
                                        }
                                        Err(err) => {
                                            tracing::debug!(%err, "mesh IP handshake failed");
                                        }
                                    }
                                });
                            }
                            Err(err) => {
                                drop(permit);
                                tracing::debug!(%err, "mesh IP accept failed");
                                tokio::time::sleep(Duration::from_millis(250)).await;
                            }
                        }
                    }
                }));
            }
            Err(err) => {
                tracing::warn!(%err, bind = %ip_bind_addr, "mesh IP listener failed to bind");
            }
        }

        // Continuous LAN mDNS browser + trust-gated reconnect cache with backoff & self-healing.
        if !loopback {
            type KnownLanPeerEntry = (Vec<std::net::IpAddr>, u16, rimless_proto::OsKind, String);
            let tx = session_tx.clone();
            let info_r = Arc::clone(&shared_local_info);
            let kp = keypair.clone();
            let auth_r = Arc::clone(&shared_auth);
            let conn_ids = Arc::clone(&connected_ids);
            // Worker-local background dial set so periodic background probes never hijack UI
            // `in_flight_dials` or cause "Connecting" / "Nearby" flicker.
            let lan_dials: Arc<Mutex<HashSet<String>>> = Arc::new(Mutex::new(HashSet::new()));
            let discovered_b = Arc::clone(&discovered_peers);
            let awdl_flag_b = Arc::clone(&awdl_enabled);
            let pair_mismatch_b = Arc::clone(&pair_code_mismatch);
            let discovery_ctl = discovery.clone();
            let initial_browser = MdnsBrowser::start(Some(initial_info.host_id.clone())).ok();
            workers.push(tokio::spawn(async move {
                let mut browser = initial_browser;
                let mut known_lan = HashMap::<String, KnownLanPeerEntry>::new();
                let retries: Arc<Mutex<HashMap<String, DirectRetry>>> =
                    Arc::new(Mutex::new(HashMap::new()));
                let mut schedule = DiscoverySchedule::new();
                schedule.reset_browsing(browser.is_some());
                let mut last_wake_gen = discovery_ctl.wake_gen();
                let mut last_refresh_gen = discovery_ctl.refresh_gen();
                loop {
                    let notified = discovery_ctl.notified();
                    tokio::pin!(notified);
                    notified.as_mut().enable();
                    let wake_kind = if discovery_ctl.wake_gen() != last_wake_gen {
                        ScheduleWake::Notified
                    } else {
                        let event_fut = async {
                            match browser.as_ref() {
                                Some(b) => b.next_event().await,
                                None => std::future::pending().await,
                            }
                        };
                        schedule.next_or_wake(event_fut, notified).await
                    };
                    last_wake_gen = discovery_ctl.wake_gen();
                    let current_refresh = discovery_ctl.refresh_gen();
                    if current_refresh != last_refresh_gen {
                        last_refresh_gen = current_refresh;
                        retries.lock().await.clear();
                        known_lan.clear();
                        {
                            let mut guard = discovered_b.lock().await;
                            let mut to_remove = Vec::new();
                            for (host_id, peer) in guard.iter_mut() {
                                peer.addresses.clear();
                                peer.tcp_port = 0;
                                if let Some(ref svc) = peer.awdl_service {
                                    peer.fullname = svc.clone();
                                } else {
                                    to_remove.push(host_id.clone());
                                }
                            }
                            for id in to_remove {
                                guard.remove(&id);
                            }
                        }
                        let local_host_id = read_live_info(&info_r).host_id;
                        browser = MdnsBrowser::start(Some(local_host_id)).ok();
                        schedule.reset_browsing(browser.is_some());
                        continue;
                    }

                    let changed = match wake_kind {
                        ScheduleWake::Event(Some(ev)) => {
                            let peer = match ev {
                                DiscoveryEvent::Removed { fullname } => {
                                    let mut guard = discovered_b.lock().await;
                                    let mut to_remove = Vec::new();
                                    for (host_id, peer) in guard.iter_mut() {
                                        if discovery_removal_matches(
                                            &peer.fullname,
                                            &peer.host_id,
                                            &fullname,
                                        ) {
                                            peer.addresses.clear();
                                            peer.tcp_port = 0;
                                            if let Some(ref svc) = peer.awdl_service {
                                                peer.fullname = svc.clone();
                                            } else {
                                                to_remove.push(host_id.clone());
                                            }
                                        }
                                    }
                                    for id in to_remove {
                                        guard.remove(&id);
                                    }
                                    known_lan.retain(|host_id, (_, _, _, peer_fullname)| {
                                        !discovery_removal_matches(
                                            peer_fullname,
                                            host_id,
                                            &fullname,
                                        )
                                    });
                                    continue;
                                }
                                DiscoveryEvent::Found(peer) => peer,
                            };
                            let local_host_id = read_live_info(&info_r).host_id;
                            if peer.host_id == local_host_id {
                                continue;
                            }
                            {
                                let mut guard = discovered_b.lock().await;
                                let existing_awdl = guard
                                    .get(&peer.host_id)
                                    .and_then(|r| r.awdl_service.clone());
                                guard.insert(
                                    peer.host_id.clone(),
                                    DiscoveredPeerRecord {
                                        protocol_version: Some(peer.protocol_version),
                                        host_id: peer.host_id.clone(),
                                        host_name: peer.host_name.clone(),
                                        os: peer.os,
                                        addresses: peer
                                            .addresses
                                            .iter()
                                            .map(ToString::to_string)
                                            .collect(),
                                        tcp_port: peer.tcp_port,
                                        fullname: peer.fullname.clone(),
                                        awdl_service: existing_awdl,
                                    },
                                );
                            }
                            if peer.protocol_version != rimless_proto::PROTOCOL_VERSION {
                                known_lan.remove(&peer.host_id);
                                continue;
                            }

                            let changed_endpoint = known_lan.get(&peer.host_id).is_none_or(
                                |(old_addrs, old_port, _, _)| {
                                    old_addrs != &peer.addresses || *old_port != peer.tcp_port
                                },
                            );
                            if changed_endpoint {
                                retries.lock().await.remove(&peer.host_id);
                            }
                            known_lan.insert(
                                peer.host_id.clone(),
                                (peer.addresses, peer.tcp_port, peer.os, peer.fullname),
                            );
                            Some(peer.host_id)
                        }
                        ScheduleWake::Event(None) => {
                            browser = None;
                            None
                        }
                        ScheduleWake::Notified => {
                            retries.lock().await.clear();
                            None
                        }
                        ScheduleWake::Tick => {
                            if browser.is_none() {
                                let local_host_id = read_live_info(&info_r).host_id;
                                browser = MdnsBrowser::start(Some(local_host_id)).ok();
                                schedule.reset_browsing(browser.is_some());
                            }
                            None
                        }
                    };
                    let local_host_id = read_live_info(&info_r).host_id;
                    let now = Instant::now();
                    for (id, (addrs, tcp_port, os, _)) in &known_lan {
                        if changed.as_ref().is_some_and(|target| target != id) {
                            continue;
                        }
                        let pid = id.clone();
                        if !discovery_ctl.should_auto_dial(&pid, now)
                            || pair_mismatch_b.lock().await.contains(&pid)
                        {
                            continue;
                        }
                        let online = conn_ids.lock().await.contains(&pid);
                        if !retries
                            .lock()
                            .await
                            .entry(pid.clone())
                            .or_default()
                            .ready(online, now)
                        {
                            continue;
                        }
                        if !lan_dials.lock().await.insert(pid.clone()) {
                            continue;
                        }
                        #[cfg(all(target_os = "macos", feature = "awdl"))]
                        let prefer_awdl_delay = awdl_flag_b.load(Ordering::Relaxed)
                            && *os == rimless_proto::OsKind::MacOS;
                        #[cfg(not(all(target_os = "macos", feature = "awdl")))]
                        let prefer_awdl_delay = {
                            let _ = (&awdl_flag_b, os);
                            false
                        };
                        let primary_dialer = should_initiate_dial(&local_host_id, &pid);
                        spawn_lan_peer_dial(
                            pid,
                            addrs.clone(),
                            *tcp_port,
                            prefer_awdl_delay,
                            primary_dialer,
                            tx.clone(),
                            Arc::clone(&info_r),
                            kp.clone(),
                            Arc::clone(&auth_r),
                            Arc::clone(&conn_ids),
                            Arc::clone(&lan_dials),
                            Arc::clone(&retries),
                        );
                    }
                }
            }));
        }
    }

    // 2. macOS AWDL P2P workers are managed inside `run_peer_hub` so they can be hot-toggled
    //    from the UI without restarting the daemon.
    let _ = awdl_enabled;

    // 3. Live static direct IP peer dialer (for routed VLANs / Tailscale / non-multicast links)
    {
        let tx = session_tx.clone();
        let info_r = Arc::clone(&shared_local_info);
        let kp = keypair;
        let auth_r = Arc::clone(&shared_auth);
        let direct_r = Arc::clone(&shared_direct_addrs);
        let conn_ids = Arc::clone(&connected_ids);
        let pair_mismatch_d = Arc::clone(&pair_code_mismatch);
        let discovery_d = discovery;
        workers.push(tokio::spawn(async move {
            let mut retries = HashMap::<String, DirectRetry>::new();
            let mut ticker = tokio::time::interval(Duration::from_secs(3));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let dial_cfg = TcpControlConfig {
                handshake_timeout: Duration::from_secs(4),
                ..Default::default()
            };
            let mut last_wake_gen = discovery_d.wake_gen();
            let mut last_refresh_gen = discovery_d.refresh_gen();
            loop {
                let notified = discovery_d.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if discovery_d.wake_gen() == last_wake_gen {
                    tokio::select! {
                        _ = ticker.tick() => {}
                        _ = notified => {}
                    }
                }
                last_wake_gen = discovery_d.wake_gen();
                let current_refresh = discovery_d.refresh_gen();
                if current_refresh != last_refresh_gen {
                    last_refresh_gen = current_refresh;
                    retries.clear();
                }
                let current_addrs = direct_r.read().map(|g| g.clone()).unwrap_or_default();
                if current_addrs.is_empty() {
                    retries.clear();
                    addr_to_host.clear();
                    continue;
                }
                retries.retain(|k, _| current_addrs.contains(k));
                let live_info = read_live_info(&info_r);
                let live_auth = read_live_auth(&auth_r);
                addr_to_host.retain(|addr, _| current_addrs.contains(addr));
                let mut candidates = Vec::new();
                for addr in &current_addrs {
                    let known_id = addr_to_host.get(addr);
                    let online = if let Some(id) = known_id {
                        conn_ids.lock().await.contains(id)
                    } else {
                        false
                    };
                    let mismatched = {
                        let mm = pair_mismatch_d.lock().await;
                        mm.contains(addr) || known_id.is_some_and(|id| mm.contains(id))
                    };
                    if mismatched {
                        continue;
                    }
                    let retry = retries.entry(addr.clone()).or_default();
                    if !retry.ready(online, Instant::now()) {
                        continue;
                    }
                    candidates.push(addr.clone());
                }
                // A sleeping machine must not hold up other saved endpoints.
                let mut pending = candidates.into_iter();
                let mut jobs = tokio::task::JoinSet::new();
                loop {
                    while jobs.len() < 4 {
                        let Some(addr) = pending.next() else { break };
                        if !direct_r.read().is_ok_and(|list| list.contains(&addr)) {
                            continue;
                        }
                        let (key, auth, config, info) = (
                            kp.clone(),
                            live_auth.clone(),
                            dial_cfg.clone(),
                            live_info.clone(),
                        );
                        jobs.spawn(async move {
                            let result = connect_peer(&addr, &key, &auth, &config, info).await;
                            (addr, result)
                        });
                    }
                    let Some(joined) = jobs.join_next().await else {
                        break;
                    };
                    let Ok((addr, result)) = joined else { continue };
                    if !direct_r.read().is_ok_and(|list| list.contains(&addr)) {
                        continue;
                    }
                    match result {
                        Err(err) => {
                            retries
                                .entry(addr.clone())
                                .or_default()
                                .failed(Instant::now());
                            tracing::debug!(%addr,%err,"background reconnect failed");
                        }
                        Ok(sess) => {
                            retries.remove(&addr);
                            let remote_id = sess.remote_info.host_id.clone();
                            addr_to_host.insert(addr.clone(), remote_id.clone());
                            if !conn_ids.lock().await.contains(&remote_id) {
                                let mut incoming = IncomingSession::auto_outbound(sess);
                                incoming.dial_target_addr = Some(addr);
                                incoming.require_direct_addr = true;
                                let _ = tx.send(incoming).await;
                            }
                        }
                    }
                }
            }
        }));
    }

    Ok(workers)
}

#[test]
fn discovery_control_only_auto_dials_trusted_peers_unless_explicit_or_probe_window_open() {
    let ctl = DiscoveryControl::new(HashSet::from(["trusted-mac".into()]), false);
    let now = Instant::now();
    assert!(ctl.should_auto_dial("trusted-mac", now));
    assert!(!ctl.should_auto_dial("stranger-pc", now));

    // Editing the pair code opens a bounded same-code probe window and wakes workers.
    let wake_before = ctl.wake_gen();
    ctl.open_same_code_probe_window(Duration::from_secs(30));
    assert!(ctl.wake_gen() > wake_before);
    assert!(ctl.should_auto_dial("stranger-pc", Instant::now()));
    assert!(!ctl.should_auto_dial("stranger-pc", Instant::now() + Duration::from_secs(60)));

    // Explicit CLI `--pair-code` / `--auto-approve` keeps untrusted auto-dial enabled.
    let headless = DiscoveryControl::new(HashSet::new(), true);
    assert!(headless.should_auto_dial("any-peer", Instant::now()));

    // Manual refresh bumps both refresh_gen and wake_gen.
    let ref_before = ctl.refresh_gen();
    let wake_before = ctl.wake_gen();
    ctl.request_refresh();
    assert!(ctl.refresh_gen() > ref_before);
    assert!(ctl.wake_gen() > wake_before);
}

#[tokio::test]
async fn discovery_wakes_immediately_and_closed_browser_keeps_retry_ticks() {
    use std::future::{pending, ready};
    let mut schedule = DiscoverySchedule::new();
    schedule.retry.reset();
    assert_eq!(schedule.next(ready(Some("peer"))).await, Some("peer"));
    schedule.retry.reset_immediately();
    assert_eq!(schedule.next(pending::<Option<&str>>()).await, None);
    // Closing the stream must not create a busy retry loop.
    schedule.retry.reset();
    assert!(tokio::time::timeout(
        Duration::from_millis(20),
        schedule.next(ready(None::<&str>))
    )
    .await
    .is_err());
    assert!(!schedule.browsing);
    schedule.retry.reset_immediately();
    assert_eq!(schedule.next(ready(Some("closed"))).await, None);
}
