mod config;
mod kvm;
mod peer;
mod transport;

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use clap::{Parser, Subcommand, ValueEnum};
#[cfg(target_os = "macos")]
use rimless_net::{
    discover_awdl_peers, run_awdl_bench_client, run_awdl_bench_server, run_awdl_loopback_bench,
    AwdlControlListener,
};
use rimless_net::{
    discover_peers, run_bench_client, run_bench_server, run_loopback_bench, BenchConfig,
    MdnsAdvertiser, NetError, PairingAuth, PeerAdvertisement, StaticKeypair, TcpControlConfig,
};
use rimless_proto::Edge;
use rimless_topology::SeamAlign;
use tracing_subscriber::EnvFilter;

use crate::config::{DaemonConfig, GestureMode, PeerDirection, TransportPreference};
use crate::peer::{build_local_peer_info, run_peer_session, PeerRuntimeOptions, SessionOutcome};
use crate::transport::TransportManager;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum CliTransport {
    /// Automatically choose the highest-priority reachable transport from config.
    Auto,
    /// Standard LAN / routed IP transport (TCP + UDP + mDNS).
    Ip,
    /// macOS Network.framework peer-to-peer transport (BLE discovery + AWDL / LAN).
    Awdl,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum CliSide {
    Left,
    Right,
    Top,
    Bottom,
}

impl From<CliSide> for Edge {
    fn from(side: CliSide) -> Self {
        match side {
            CliSide::Left => Edge::Left,
            CliSide::Right => Edge::Right,
            CliSide::Top => Edge::Top,
            CliSide::Bottom => Edge::Bottom,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum CliAlign {
    /// Center along the shared seam (default).
    Center,
    /// Align left edges (for `top`/`bottom`) or top edges (for `left`/`right`) flush.
    Start,
    /// Align right edges (for `top`/`bottom`) or bottom edges (for `left`/`right`) flush.
    End,
}

impl From<CliAlign> for SeamAlign {
    fn from(align: CliAlign) -> Self {
        match align {
            CliAlign::Center => SeamAlign::Center,
            CliAlign::Start => SeamAlign::Start,
            CliAlign::End => SeamAlign::End,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum CliGestureMode {
    /// Disable managed 3-finger gestures (2-finger inertial scrolling & browser nav remain active).
    Off,
    /// User-space MultitouchSupport 3-finger swipes -> reliable `Ctrl + Arrow` shortcuts on active Mac.
    #[value(alias = "shortcut")]
    Multitouch,
    /// User-space MultitouchSupport 3-finger continuous progress -> synthesized `DockSwipe` frames on active Mac.
    #[value(alias = "native")]
    MultitouchDock,
}

impl From<CliGestureMode> for GestureMode {
    fn from(mode: CliGestureMode) -> Self {
        match mode {
            CliGestureMode::Off => GestureMode::Off,
            CliGestureMode::Multitouch => GestureMode::Multitouch,
            CliGestureMode::MultitouchDock => GestureMode::MultitouchDock,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum CliDirection {
    /// Both peers can push keyboard & mouse across the shared screen seam.
    Bidirectional,
    /// Only this host may push control to the remote peer.
    SendOnly,
    /// Only the remote peer may push control to this host.
    ReceiveOnly,
}

impl From<CliDirection> for PeerDirection {
    fn from(dir: CliDirection) -> Self {
        match dir {
            CliDirection::Bidirectional => PeerDirection::Bidirectional,
            CliDirection::SendOnly => PeerDirection::OutgoingOnly,
            CliDirection::ReceiveOnly => PeerDirection::IncomingOnly,
        }
    }
}

#[derive(Debug, Parser)]
#[command(
    name = "rimless",
    version,
    about = "One desk, zero borders — low-latency software KVM for macOS & Windows"
)]
struct Cli {
    /// Override persistent config file path (defaults to `~/.config/rimless/config.json`).
    #[arg(long, global = true)]
    config: Option<PathBuf>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Print detected physical displays (EDID mm dimensions, logical bounds, DPI scale).
    Displays {
        /// Output machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Show or initialize the persistent Rimless configuration file (`config.json`).
    Config,
    /// Passively monitor local OS input events without swallowing (for driver diagnostics).
    Monitor,
    /// Discover Rimless peers via LAN mDNS (`--transport ip`) or macOS BLE+AWDL (`--transport awdl`).
    Discover {
        /// Transport backend used for discovery (`auto`, `ip`, or `awdl`).
        #[arg(long, value_enum, default_value_t = CliTransport::Auto)]
        transport: CliTransport,
        /// Scan window in milliseconds.
        #[arg(long, default_value_t = 2000)]
        timeout_ms: u64,
        /// Also advertise this host during discovery (useful for self-test).
        #[arg(long)]
        advertise: bool,
        /// TCP port to advertise when `--advertise` is set (IP transport).
        #[arg(long, default_value_t = 24800)]
        port: u16,
        /// Override local advertised host name.
        #[arg(long)]
        host_name: Option<String>,
        /// Output machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Run Phase 2 network benchmark (Noise_XX handshake, TCP RTT/clipboard, UDP coalescing stress).
    Bench {
        /// Transport backend (`auto`, `ip`, or `awdl` on macOS).
        #[arg(long, value_enum, default_value_t = CliTransport::Ip)]
        transport: CliTransport,
        /// Listen as a remote benchmark responder (`<ip:port>` for IP, or `<service-name|auto>` for AWDL).
        #[arg(long, conflicts_with = "connect")]
        listen: Option<String>,
        /// Connect to a remote benchmark responder (`<ip:port>` for IP, or `<service-name|auto>` for AWDL).
        #[arg(long, conflicts_with = "listen")]
        connect: Option<String>,
        /// Discovery timeout in milliseconds when using `--transport awdl --connect auto`.
        #[arg(long, default_value_t = 5000)]
        discover_timeout_ms: u64,
        /// 6-digit pairing code used for `Noise_XXpsk3` authentication.
        #[arg(long, default_value = "123456")]
        pair_code: String,
        /// Number of TCP `Ping`/`Pong` RTT probes.
        #[arg(long, default_value_t = 100)]
        pings: usize,
        /// Plain-text clipboard payload size in KiB sent over encrypted TCP.
        #[arg(long, default_value_t = 128)]
        clipboard_kb: usize,
        /// Number of encrypted UDP RTT probes.
        #[arg(long, default_value_t = 200)]
        udp_probes: usize,
        /// Total synthetic input events sent through the UDP coalescer.
        #[arg(long, default_value_t = 2000)]
        events: usize,
        /// Target input polling rate in Hz (`0` = unthrottled burst).
        #[arg(long, default_value_t = 2000)]
        rate_hz: u32,
        /// UDP coalescing window in microseconds (`0` = immediate flush per event).
        #[arg(long, default_value_t = 1000)]
        coalesce_us: u64,
        /// Output machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Listen for an encrypted Rimless peer connection (bidirectional KVM + clipboard).
    Serve {
        /// Transport backend (`auto`, `ip`, or `awdl` on macOS).
        #[arg(long, value_enum, default_value_t = CliTransport::Auto)]
        transport: CliTransport,
        /// Comma-separated transport priority override (e.g. `awdl,lan,direct`).
        #[arg(long)]
        transport_priority: Option<String>,
        /// TCP listen address (used with `--transport ip`).
        #[arg(long, default_value = "0.0.0.0:24800")]
        bind: String,
        /// Bonjour P2P service name to advertise (used with `--transport awdl`/`auto`).
        #[arg(long)]
        service_name: Option<String>,
        /// 6-digit pairing code used for `Noise_XXpsk3` authentication.
        #[arg(long, default_value = "123456")]
        pair_code: String,
        /// Advertise this daemon over LAN mDNS (`_rimless._tcp.local.`, IP transport).
        #[arg(long)]
        advertise: bool,
        /// Override local host name reported in `Hello` and discovery TXT metadata.
        #[arg(long)]
        host_name: Option<String>,
        /// Physical side of this host where the remote peer's display sits.
        #[arg(long, value_enum, default_value_t = CliSide::Right)]
        side: CliSide,
        /// Seam alignment (`center`, `start` = left/top flush, `end` = right/bottom flush).
        #[arg(long, value_enum, default_value_t = CliAlign::Center)]
        align: CliAlign,
        /// Control direction policy (`bidirectional`, `send-only`, or `receive-only`).
        #[arg(long, value_enum)]
        direction: Option<CliDirection>,
        /// Trackpad multi-finger gesture forwarding mode (`off`, `multitouch`, or `multitouch-dock`).
        #[arg(long, value_enum)]
        gesture_mode: Option<CliGestureMode>,
        /// Outward push distance (px) at screen seam before crossing (`0` = instant; default `16`).
        #[arg(long)]
        edge_push_px: Option<f32>,
        /// Disable automatic physical mm/px pointer speed normalization across mixed-size monitors.
        #[arg(long)]
        no_speed_norm: bool,
        /// Optional safety valve: automatically release remote control after N seconds (`0` = disabled).
        #[arg(long, default_value_t = 0)]
        auto_release_secs: u64,
        /// Disable keyboard/mouse capture & injection (heartbeat + clipboard only).
        #[arg(long)]
        no_kvm: bool,
        /// Plain-text clipboard polling interval in milliseconds.
        #[arg(long, default_value_t = 300)]
        clipboard_poll_ms: u64,
        /// Disable OS plain-text clipboard synchronization.
        #[arg(long)]
        no_clipboard: bool,
        /// Exit after one peer disconnects instead of waiting for reconnection.
        #[arg(long)]
        once: bool,
    },
    /// Connect to a remote Rimless daemon (bidirectional KVM + clipboard).
    Connect {
        /// Target peer (`<ip:port>` for IP; optional Bonjour service name or `auto` for AWDL/auto).
        target: Option<String>,
        /// Transport backend (`auto`, `ip`, or `awdl` on macOS).
        #[arg(long, value_enum, default_value_t = CliTransport::Auto)]
        transport: CliTransport,
        /// Comma-separated transport priority override (e.g. `awdl,lan,direct`).
        #[arg(long)]
        transport_priority: Option<String>,
        /// Discovery timeout in milliseconds when auto-discovering peers.
        #[arg(long, default_value_t = 5000)]
        discover_timeout_ms: u64,
        /// 6-digit pairing code used for `Noise_XXpsk3` authentication.
        #[arg(long, default_value = "123456")]
        pair_code: String,
        /// Override local host name reported in `Hello`.
        #[arg(long)]
        host_name: Option<String>,
        /// Physical side of this host where the remote peer's display sits (defaults to `left` to match `serve --side right`).
        #[arg(long, value_enum, default_value_t = CliSide::Left)]
        side: CliSide,
        /// Seam alignment (`center`, `start` = left/top flush, `end` = right/bottom flush).
        #[arg(long, value_enum, default_value_t = CliAlign::Center)]
        align: CliAlign,
        /// Control direction policy (`bidirectional`, `send-only`, or `receive-only`).
        #[arg(long, value_enum)]
        direction: Option<CliDirection>,
        /// Trackpad multi-finger gesture forwarding mode (`off`, `multitouch`, or `multitouch-dock`).
        #[arg(long, value_enum)]
        gesture_mode: Option<CliGestureMode>,
        /// Outward push distance (px) at screen seam before crossing (`0` = instant; default `16`).
        #[arg(long)]
        edge_push_px: Option<f32>,
        /// Disable automatic physical mm/px pointer speed normalization across mixed-size monitors.
        #[arg(long)]
        no_speed_norm: bool,
        /// Optional safety valve: automatically release remote control after N seconds (`0` = disabled).
        #[arg(long, default_value_t = 0)]
        auto_release_secs: u64,
        /// Disable keyboard/mouse capture & injection (heartbeat + clipboard only).
        #[arg(long)]
        no_kvm: bool,
        /// Plain-text clipboard polling interval in milliseconds.
        #[arg(long, default_value_t = 300)]
        clipboard_poll_ms: u64,
        /// Disable OS plain-text clipboard synchronization.
        #[arg(long)]
        no_clipboard: bool,
        /// Exit after one session instead of automatically reconnecting on disconnect.
        #[arg(long)]
        once: bool,
    },
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .init();

    let cli = Cli::parse();
    let config_path = cli.config.unwrap_or_else(DaemonConfig::default_path);

    match cli.command {
        Commands::Displays { json } => run_displays(json),
        Commands::Config => run_show_config(&config_path),
        Commands::Monitor => run_monitor(),
        Commands::Discover {
            transport,
            timeout_ms,
            advertise,
            port,
            host_name,
            json,
        } => {
            if let Err(err) = run_discover(
                &config_path,
                transport,
                timeout_ms,
                advertise,
                port,
                host_name,
                json,
            )
            .await
            {
                eprintln!("discovery failed: {err}");
                std::process::exit(1);
            }
        }
        Commands::Bench {
            transport,
            listen,
            connect,
            discover_timeout_ms,
            pair_code,
            pings,
            clipboard_kb,
            udp_probes,
            events,
            rate_hz,
            coalesce_us,
            json,
        } => {
            let config = BenchConfig {
                auth: PairingAuth::from_code(pair_code),
                tcp_pings: pings,
                clipboard_kb,
                udp_latency_probes: udp_probes,
                udp_events: events,
                udp_rate_hz: rate_hz,
                coalesce_us,
            };
            if let Err(err) =
                run_bench(transport, listen, connect, discover_timeout_ms, config, json).await
            {
                eprintln!("benchmark failed: {err}");
                std::process::exit(1);
            }
        }
        Commands::Serve {
            transport,
            transport_priority,
            bind,
            service_name,
            pair_code,
            advertise,
            host_name,
            side,
            align,
            direction,
            gesture_mode,
            edge_push_px,
            no_speed_norm,
            auto_release_secs,
            no_kvm,
            clipboard_poll_ms,
            no_clipboard,
            once,
        } => {
            if let Err(err) = run_serve(
                &config_path,
                transport,
                transport_priority,
                &bind,
                service_name,
                &pair_code,
                advertise,
                host_name,
                side.into(),
                align.into(),
                direction.map(Into::into),
                gesture_mode.map(Into::into),
                edge_push_px,
                no_speed_norm,
                auto_release_secs,
                !no_kvm,
                !no_clipboard,
                Duration::from_millis(clipboard_poll_ms),
                once,
            )
            .await
            {
                eprintln!("serve failed: {err}");
                std::process::exit(1);
            }
        }
        Commands::Connect {
            target,
            transport,
            transport_priority,
            discover_timeout_ms,
            pair_code,
            host_name,
            side,
            align,
            direction,
            gesture_mode,
            edge_push_px,
            no_speed_norm,
            auto_release_secs,
            no_kvm,
            clipboard_poll_ms,
            no_clipboard,
            once,
        } => {
            if let Err(err) = run_connect(
                &config_path,
                transport,
                transport_priority,
                target,
                discover_timeout_ms,
                &pair_code,
                host_name,
                side.into(),
                align.into(),
                direction.map(Into::into),
                gesture_mode.map(Into::into),
                edge_push_px,
                no_speed_norm,
                auto_release_secs,
                !no_kvm,
                !no_clipboard,
                Duration::from_millis(clipboard_poll_ms),
                once,
            )
            .await
            {
                eprintln!("connect failed: {err}");
                std::process::exit(1);
            }
        }
    }
}

fn run_show_config(path: &std::path::Path) {
    match DaemonConfig::load_or_create(path, None) {
        Ok(cfg) => {
            println!("# Config path: {}", path.display());
            println!(
                "{}",
                serde_json::to_string_pretty(&cfg).expect("serialize config")
            );
        }
        Err(err) => {
            eprintln!("failed to load config: {err}");
            std::process::exit(1);
        }
    }
}

fn run_displays(json: bool) {
    match rimless_driver::enumerate_displays() {
        Ok(displays) => {
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&displays).expect("serialize displays")
                );
            } else {
                for d in displays {
                    println!(
                        "{} [{}] logical={}x{}@({},{}) dpi={:.2}x physical={:.1}x{:.1}mm{}",
                        d.name,
                        d.display_id,
                        d.logical_rect.width,
                        d.logical_rect.height,
                        d.logical_rect.x,
                        d.logical_rect.y,
                        d.dpi_scale,
                        d.physical_mm.width_mm,
                        d.physical_mm.height_mm,
                        if d.primary { " *PRIMARY*" } else { "" }
                    );
                }
            }
        }
        Err(err) => {
            eprintln!("failed to enumerate displays: {err}");
            std::process::exit(1);
        }
    }
}

fn run_monitor() {
    let (tx, rx) = crossbeam_channel::bounded(1024);
    let swallowing = Arc::new(AtomicBool::new(false));
    match rimless_driver::start_capture(tx, swallowing) {
        Ok(_handle) => {
            println!("Monitoring local input events (Ctrl+C to stop)...");
            while let Ok(ev) = rx.recv() {
                println!("{ev:?}");
            }
        }
        Err(err) => {
            eprintln!("failed to start capture: {err}");
            std::process::exit(1);
        }
    }
}

fn resolve_discover_transport(transport: CliTransport) -> CliTransport {
    match transport {
        CliTransport::Auto => {
            #[cfg(target_os = "macos")]
            {
                CliTransport::Awdl
            }
            #[cfg(not(target_os = "macos"))]
            {
                CliTransport::Ip
            }
        }
        other => other,
    }
}

async fn run_discover(
    config_path: &std::path::Path,
    transport: CliTransport,
    timeout_ms: u64,
    advertise: bool,
    port: u16,
    host_name: Option<String>,
    json: bool,
) -> rimless_net::Result<()> {
    let cfg = DaemonConfig::load_or_create(config_path, host_name.as_deref())?;
    let info = build_local_peer_info(&cfg);
    let self_filter = if advertise {
        None
    } else {
        Some(info.host_id.as_str())
    };

    match resolve_discover_transport(transport) {
        CliTransport::Ip | CliTransport::Auto => {
            let _advertiser = if advertise {
                let ad = PeerAdvertisement::new(&info.host_id, &info.host_name, info.os, port);
                Some(MdnsAdvertiser::register(&ad)?)
            } else {
                None
            };

            let peers = discover_peers(Duration::from_millis(timeout_ms), self_filter).await?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&peers).expect("serialize discovered peers")
                );
            } else if peers.is_empty() {
                println!("No Rimless IP/mDNS peers found within {timeout_ms} ms.");
            } else {
                for peer in peers {
                    let addrs: Vec<String> = peer.addresses.iter().map(ToString::to_string).collect();
                    println!(
                        "{} [{}] os={:?} v{} tcp={} udp={} addrs=[{}]",
                        peer.host_name,
                        peer.host_id,
                        peer.os,
                        peer.protocol_version,
                        peer.tcp_port,
                        peer.udp_port
                            .map(|p| p.to_string())
                            .unwrap_or_else(|| "-".into()),
                        addrs.join(", ")
                    );
                }
            }
            Ok(())
        }
        CliTransport::Awdl => {
            #[cfg(target_os = "macos")]
            {
                let _listener = if advertise {
                    let kp = StaticKeypair::generate()?;
                    let svc_name = format!("rimless-{}", info.host_id);
                    Some(
                        AwdlControlListener::bind(
                            0,
                            Some(&svc_name),
                            &info,
                            kp,
                            PairingAuth::Unauthenticated,
                            TcpControlConfig::default(),
                        )
                        .await?,
                    )
                } else {
                    None
                };

                let peers =
                    discover_awdl_peers(Duration::from_millis(timeout_ms), self_filter).await?;
                if json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&peers).expect("serialize awdl peers")
                    );
                } else if peers.is_empty() {
                    println!("No Rimless AWDL P2P peers found within {timeout_ms} ms.");
                } else {
                    for peer in peers {
                        println!(
                            "{} [{}] name='{}' os={:?} v{} ifaces=[{}]",
                            peer.service_name,
                            peer.host_id.as_deref().unwrap_or("-"),
                            peer.host_name.as_deref().unwrap_or("-"),
                            peer.os,
                            peer.protocol_version.unwrap_or(1),
                            peer.interfaces.join(", ")
                        );
                    }
                }
                Ok(())
            }
            #[cfg(not(target_os = "macos"))]
            {
                let _ = (timeout_ms, advertise, port, json, self_filter);
                Err(NetError::Awdl(
                    "AWDL P2P transport is only supported on macOS".into(),
                ))
            }
        }
    }
}

async fn run_bench(
    transport: CliTransport,
    listen: Option<String>,
    connect: Option<String>,
    discover_timeout_ms: u64,
    config: BenchConfig,
    json: bool,
) -> rimless_net::Result<()> {
    let resolved = resolve_discover_transport(transport);
    let report = match resolved {
        CliTransport::Ip | CliTransport::Auto => {
            if let Some(bind_addr) = listen {
                println!("Listening for Rimless IP benchmark client on {bind_addr}...");
                return run_bench_server(bind_addr, config.auth).await;
            }
            if let Some(remote_addr) = connect {
                run_bench_client(remote_addr, config).await?
            } else {
                run_loopback_bench(config).await?
            }
        }
        CliTransport::Awdl => {
            #[cfg(target_os = "macos")]
            {
                if let Some(listen_name) = listen {
                    let svc = if listen_name.eq_ignore_ascii_case("auto") {
                        "rimless-bench".to_owned()
                    } else {
                        listen_name
                    };
                    println!(
                        "Listening for Rimless AWDL P2P benchmark client (Bonjour service: '{svc}')..."
                    );
                    return run_awdl_bench_server(&svc, config.auth).await;
                }
                if let Some(connect_target) = connect {
                    let svc_opt = if connect_target.eq_ignore_ascii_case("auto") {
                        None
                    } else {
                        Some(connect_target.as_str())
                    };
                    run_awdl_bench_client(
                        svc_opt,
                        Duration::from_millis(discover_timeout_ms),
                        config,
                    )
                    .await?
                } else {
                    run_awdl_loopback_bench(config).await?
                }
            }
            #[cfg(not(target_os = "macos"))]
            {
                let _ = (listen, connect, discover_timeout_ms, config, json);
                return Err(NetError::Awdl(
                    "AWDL P2P transport is only supported on macOS".into(),
                ));
            }
        }
    };

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).expect("serialize bench report")
        );
    } else {
        println!("{report}");
    }
    Ok(())
}

fn apply_priority_override(
    cfg: &mut DaemonConfig,
    override_csv: Option<&str>,
) -> rimless_net::Result<()> {
    if let Some(csv) = override_csv {
        let mut parsed = Vec::new();
        for token in csv.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            let pref = TransportPreference::parse_str(token).ok_or_else(|| {
                NetError::Io(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!("unknown transport preference '{token}' (expected: wired,lan,awdl,direct,wifi-direct,bluetooth)"),
                ))
            })?;
            parsed.push(pref);
        }
        if !parsed.is_empty() {
            cfg.transport.priority = parsed;
        }
    }
    Ok(())
}

fn explicit_transport_pref(transport: CliTransport) -> Option<TransportPreference> {
    match transport {
        CliTransport::Auto => None,
        CliTransport::Ip => Some(TransportPreference::Lan),
        CliTransport::Awdl => Some(TransportPreference::Awdl),
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_serve(
    config_path: &std::path::Path,
    transport: CliTransport,
    transport_priority: Option<String>,
    bind: &str,
    service_name: Option<String>,
    pair_code: &str,
    advertise: bool,
    host_name: Option<String>,
    side: Edge,
    align: SeamAlign,
    direction_override: Option<PeerDirection>,
    gesture_mode_override: Option<GestureMode>,
    edge_push_px_override: Option<f32>,
    no_speed_norm: bool,
    auto_release_secs: u64,
    enable_kvm: bool,
    enable_clipboard: bool,
    clipboard_poll_interval: Duration,
    once: bool,
) -> rimless_net::Result<()> {
    let mut cfg = DaemonConfig::load_or_create(config_path, host_name.as_deref())?;
    apply_priority_override(&mut cfg, transport_priority.as_deref())?;
    let keypair = cfg.keypair()?;
    let auth = PairingAuth::from_code(pair_code);
    let mgr = TransportManager::new(cfg.transport.clone());
    let backend = mgr.resolve_serve_backend(
        explicit_transport_pref(transport),
        bind,
        service_name,
        advertise,
    )?;

    let mut backoff = Duration::from_secs(1);
    loop {
        let local_info = build_local_peer_info(&cfg);
        let accept_fut = mgr.accept_one(&backend, local_info, &keypair, &auth);
        let session = tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                println!("Stopping daemon...");
                return Ok(());
            }
            res = accept_fut => match res {
                Ok(s) => {
                    backoff = Duration::from_secs(1);
                    s
                }
                Err(err) => {
                    eprintln!("Accept failed: {err}");
                    if once {
                        return Err(err);
                    }
                    tokio::time::sleep(backoff).await;
                    backoff = (backoff * 2).min(Duration::from_secs(5));
                    continue;
                }
            }
        };

        cfg.remember_peer(
            &session.remote_info.host_id,
            &session.remote_info.host_name,
            session.noise.remote_static_key(),
            side,
            align,
        );
        let _ = cfg.save(config_path);

        let peer_dir = direction_override
            .or_else(|| {
                cfg.trusted_peers
                    .get(&session.remote_info.host_id)
                    .map(|p| p.direction)
            })
            .unwrap_or(cfg.direction);
        let display_overrides = cfg.display_origin_overrides(&session.remote_info.host_id);

        let mut safety_cfg = cfg.safety.clone();
        if let Some(px) = edge_push_px_override {
            safety_cfg.edge_push_px = px.max(0.0);
        }
        if no_speed_norm {
            safety_cfg.normalize_pointer_speed = false;
        }

        let opts = PeerRuntimeOptions {
            enable_kvm,
            enable_clipboard,
            clipboard_poll_interval,
            remote_side: side,
            remote_align: align,
            direction: peer_dir,
            gesture_mode: gesture_mode_override.unwrap_or(cfg.gesture_mode),
            safety: safety_cfg,
            auto_release_secs,
            key_rules: cfg.key_rules.clone(),
            mouse_wheel_scroll: cfg.mouse_wheel_scroll,
            trackpad_scroll: cfg.trackpad_scroll,
            display_overrides,
        };

        let outcome = run_peer_session(session, opts).await;
        if once || outcome == SessionOutcome::UserShutdown {
            return Ok(());
        }
        println!("Waiting for peer to reconnect...");
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_connect(
    config_path: &std::path::Path,
    transport: CliTransport,
    transport_priority: Option<String>,
    target: Option<String>,
    discover_timeout_ms: u64,
    pair_code: &str,
    host_name: Option<String>,
    side: Edge,
    align: SeamAlign,
    direction_override: Option<PeerDirection>,
    gesture_mode_override: Option<GestureMode>,
    edge_push_px_override: Option<f32>,
    no_speed_norm: bool,
    auto_release_secs: u64,
    enable_kvm: bool,
    enable_clipboard: bool,
    clipboard_poll_interval: Duration,
    once: bool,
) -> rimless_net::Result<()> {
    let mut cfg = DaemonConfig::load_or_create(config_path, host_name.as_deref())?;
    apply_priority_override(&mut cfg, transport_priority.as_deref())?;
    let keypair = cfg.keypair()?;
    let auth = PairingAuth::from_code(pair_code);
    let mgr = TransportManager::new(cfg.transport.clone());
    let plan = mgr.resolve_connect_plan(explicit_transport_pref(transport), target.as_deref())?;

    let mut backoff = Duration::from_secs(1);
    loop {
        let local_info = build_local_peer_info(&cfg);
        let connect_fut = mgr.connect_first(
            &plan,
            Duration::from_millis(discover_timeout_ms),
            local_info,
            &keypair,
            &auth,
        );
        let session = tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                println!("Stopping daemon...");
                return Ok(());
            }
            res = connect_fut => match res {
                Ok(s) => {
                    backoff = Duration::from_secs(1);
                    s
                }
                Err(err) => {
                    eprintln!("Connect attempt failed: {err}");
                    if once {
                        return Err(err);
                    }
                    println!("Retrying in {}s...", backoff.as_secs());
                    tokio::select! {
                        _ = tokio::signal::ctrl_c() => return Ok(()),
                        _ = tokio::time::sleep(backoff) => {}
                    }
                    backoff = (backoff * 2).min(Duration::from_secs(5));
                    continue;
                }
            }
        };

        cfg.remember_peer(
            &session.remote_info.host_id,
            &session.remote_info.host_name,
            session.noise.remote_static_key(),
            side,
            align,
        );
        let _ = cfg.save(config_path);

        let peer_dir = direction_override
            .or_else(|| {
                cfg.trusted_peers
                    .get(&session.remote_info.host_id)
                    .map(|p| p.direction)
            })
            .unwrap_or(cfg.direction);
        let display_overrides = cfg.display_origin_overrides(&session.remote_info.host_id);

        let mut safety_cfg = cfg.safety.clone();
        if let Some(px) = edge_push_px_override {
            safety_cfg.edge_push_px = px.max(0.0);
        }
        if no_speed_norm {
            safety_cfg.normalize_pointer_speed = false;
        }

        let opts = PeerRuntimeOptions {
            enable_kvm,
            enable_clipboard,
            clipboard_poll_interval,
            remote_side: side,
            remote_align: align,
            direction: peer_dir,
            gesture_mode: gesture_mode_override.unwrap_or(cfg.gesture_mode),
            safety: safety_cfg,
            auto_release_secs,
            key_rules: cfg.key_rules.clone(),
            mouse_wheel_scroll: cfg.mouse_wheel_scroll,
            trackpad_scroll: cfg.trackpad_scroll,
            display_overrides,
        };

        let outcome = run_peer_session(session, opts).await;
        if once || outcome == SessionOutcome::UserShutdown {
            return Ok(());
        }
        println!("Reconnecting in {}s...", backoff.as_secs());
        tokio::select! {
            _ = tokio::signal::ctrl_c() => return Ok(()),
            _ = tokio::time::sleep(backoff) => {}
        }
    }
}
