pub mod config;
mod diagnostics;
pub mod ipc;
mod kvm;
mod logbuf;
mod mesh;
mod peer;
mod transfer;
mod transport;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};

use clap::{Parser, Subcommand, ValueEnum};
#[cfg(target_os = "macos")]
use rimless_net::{
    discover_awdl_peers, run_awdl_bench_client, run_awdl_bench_server, run_awdl_loopback_bench,
    AwdlControlListener, StaticKeypair, TcpControlConfig,
};
use rimless_net::{
    discover_peers, run_bench_client, run_bench_server, run_loopback_bench, BenchConfig,
    MdnsAdvertiser, NetError, PairingAuth, PeerAdvertisement, PeerInfo,
};
use rimless_proto::Edge;
use rimless_topology::{DisplayGraph, SeamAlign};
use serde::Serialize;
use tokio::sync::{mpsc, Mutex};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::EnvFilter;

use crate::config::{DaemonConfig, GestureMode, PeerDirection, TransportPreference};
use crate::ipc::{
    default_socket_path, send_ipc_request, DaemonStatusSnapshot, IpcCommand, IpcRequest,
    IpcResponse, IpcServer,
};
use crate::mesh::{
    run_peer_hub, spawn_symmetric_mesh_workers, HubOptions, IncomingSession, ManualDialContext,
};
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum ServiceRole {
    /// Symmetric peer-to-peer mesh daemon (`rimless start`, recommended).
    Start,
    Serve,
    Connect,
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

    /// Override local IPC socket path (defaults to `~/.config/rimless/rimless.sock`).
    #[arg(long, global = true)]
    socket: Option<PathBuf>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Start the symmetric peer-to-peer Rimless mesh daemon (supports 2, 3, or N Macs & Windows PCs).
    Start {
        /// 6-digit pairing code shared across all machines (persisted in `config.json` when provided).
        #[arg(long)]
        pair_code: Option<String>,
        /// Local TCP listen address for LAN IP peers (macOS & Windows; defaults to 24820 to avoid Deskflow/Synergy 24800).
        #[arg(long, default_value = "0.0.0.0:24820")]
        bind: String,
        /// Optional explicit remote IP peers (`<ip:port>`) to dial directly alongside mDNS/AWDL.
        #[arg(long = "peer")]
        peers: Vec<String>,
        /// Enable macOS AWDL P2P discovery & listener (`_rimless-awdl._tcp`) for router-less Mac-to-Mac setups.
        /// Disabled by default because active AWDL discovery triggers ~60ms/500ms Wi-Fi channel-hop spikes on shared LANs.
        #[arg(long)]
        awdl: bool,
        /// Explicitly disable macOS AWDL P2P discovery & listener (`_rimless-awdl._tcp`).
        #[arg(long)]
        no_awdl: bool,
        /// Disable LAN IP TCP/mDNS discovery & listener (`_rimless._tcp.local.`).
        #[arg(long)]
        no_lan: bool,
        /// Override local host name reported in `Hello` and discovery metadata.
        #[arg(long)]
        host_name: Option<String>,
        /// Default physical side for newly discovered peers not yet positioned in `config.json`.
        #[arg(long, value_enum, default_value_t = CliSide::Right)]
        side: CliSide,
        /// Default seam alignment for newly discovered peers (`center`, `start`, or `end`).
        #[arg(long, value_enum, default_value_t = CliAlign::Center)]
        align: CliAlign,
        /// Control direction policy override (`bidirectional`, `send-only`, or `receive-only`).
        #[arg(long, value_enum)]
        direction: Option<CliDirection>,
        /// Trackpad multi-finger gesture forwarding mode (`off`, `multitouch`, or `multitouch-dock`).
        #[arg(long, value_enum)]
        gesture_mode: Option<CliGestureMode>,
        /// Outward push distance (px) at screen seam before crossing (`0` = instant; default `6`).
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
        /// Clipboard polling interval in milliseconds.
        #[arg(long, default_value_t = 300)]
        clipboard_poll_ms: u64,
        /// Disable OS text & image clipboard synchronization.
        #[arg(long)]
        no_clipboard: bool,
        /// Automatically approve first-time peers with a matching pairing code without local confirmation
        /// (useful for automated E2E tests or trusted headless setups).
        #[arg(short = 'y', long = "yes", alias = "auto-approve")]
        auto_approve: bool,
    },
    /// Print detected physical displays (EDID mm dimensions, logical bounds, DPI scale).
    Displays {
        /// Output machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Show or initialize the persistent Rimless configuration file (`config.json`).
    Config,
    /// Query live status, active transport/interface, RTT, and 2D canvas from a running daemon.
    Status {
        /// Output machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Instantly switch active input focus between local and connected hosts on a running daemon.
    Switch {
        /// Optional target `host_id` (omit to cycle Local -> Peer 1 -> Peer 2 -> Local).
        target: Option<String>,
    },
    /// Toggle or explicitly set Cursor Lock on a running daemon (`--on` / `--off`).
    Lock {
        /// Lock cursor to the local host (disables automatic edge crossing).
        #[arg(long, conflicts_with = "off")]
        on: bool,
        /// Unlock cursor (enables automatic edge crossing).
        #[arg(long, conflicts_with = "on")]
        off: bool,
    },
    /// Gracefully stop a running Rimless daemon via local IPC.
    Stop,
    /// Pause this computer's sharing while retaining connections.
    Pause,
    /// Resume sharing with the previously configured settings.
    Resume,
    /// Approve one pending pairing request on a running daemon.
    Approve {
        /// Pending `host_id` to approve.
        host_id: String,
    },
    /// Accept a pending incoming file offer.
    AcceptFile {
        peer_host_id: String,
        transfer_id: u64,
    },
    /// Decline a pending incoming file offer.
    RejectFile {
        peer_host_id: String,
        transfer_id: u64,
    },
    /// Reject and disconnect a pending pairing request on a running daemon.
    Reject {
        /// Pending `host_id` to reject.
        host_id: String,
    },
    /// Revoke trust for a previously paired peer and disconnect it if active.
    Revoke {
        /// Trusted `host_id` to forget.
        host_id: String,
    },
    /// Send a local file over the encrypted control channel to a connected peer.
    SendFile {
        /// Local file path to send (up to 256 MiB, SHA-256 verified, staged in ~/Downloads/Rimless + clipboard).
        path: PathBuf,
        /// Optional target `host_id` (omit to send to the active or first connected peer).
        #[arg(long)]
        target: Option<String>,
    },
    /// View recent live daemon log entries from the in-memory ring buffer.
    Logs {
        /// Maximum number of recent entries to print.
        #[arg(long, default_value_t = 50)]
        limit: usize,
        /// Output machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Export a sanitized JSON diagnostics report from the running daemon.
    Diagnostics,
    /// Supervises `rimless start` in an auto-restarting watchdog loop (used by elevated OS services).
    ServiceSupervisor {
        /// Forwarded CLI arguments passed directly to `rimless start`.
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Emit a sanitized diagnostic report (displays, Accessibility permissions, awdl0, daemon IPC).
    Diagnose {
        /// Output machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Prompt the OS for input-capture permission when not yet granted (macOS Accessibility dialog).
    PromptAccessibility,
    /// Generate (or install & activate with `--apply`) OS auto-start & firewall rules (macOS launchd / Windows Task Scheduler + Firewall).
    InstallService {
        /// Daemon role (`start`, `serve`, or `connect`).
        #[arg(long, value_enum, default_value_t = ServiceRole::Start)]
        role: ServiceRole,
        /// Transport backend (`auto`, `ip`, or `awdl`).
        #[arg(long, value_enum, default_value_t = CliTransport::Awdl)]
        transport: CliTransport,
        /// 6-digit pairing code (defaults to `pair_code` saved in `config.json`).
        #[arg(long)]
        pair_code: Option<String>,
        /// Physical side where the remote peer sits.
        #[arg(long, value_enum, default_value_t = CliSide::Right)]
        side: CliSide,
        /// Seam alignment (`center`, `start`, or `end`).
        #[arg(long, value_enum, default_value_t = CliAlign::Center)]
        align: CliAlign,
        /// Trackpad gesture mode (`off`, `multitouch`, or `multitouch-dock`).
        #[arg(long, value_enum)]
        gesture_mode: Option<CliGestureMode>,
        /// Start the desktop UI at login alongside the engine.
        #[arg(long, hide = true)]
        desktop: bool,
        /// Apply & activate immediately (macOS LaunchAgent + launchctl; Windows Firewall + elevated logon task).
        #[arg(long)]
        apply: bool,
    },
    /// Remove the installed macOS LaunchAgent or Windows auto-start Scheduled Task & Firewall rule.
    UninstallService,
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

/// Returns `true` if `arg` is a recognized Rimless daemon/CLI subcommand or standard help/version
/// flag, allowing a single multicall desktop binary (`Rimless` / `rimless-desktop`) to dispatch
/// CLI/daemon invocations without starting the Tauri UI or triggering the UI single-instance lock.
pub fn is_cli_subcommand(arg: &str) -> bool {
    matches!(
        arg,
        "start"
            | "displays"
            | "config"
            | "status"
            | "switch"
            | "lock"
            | "stop"
            | "pause"
            | "resume"
            | "approve"
            | "reject"
            | "revoke"
            | "send-file"
            | "logs"
            | "diagnostics"
            | "service-supervisor"
            | "diagnose"
            | "prompt-accessibility"
            | "install-service"
            | "uninstall-service"
            | "monitor"
            | "discover"
            | "bench"
            | "serve"
            | "connect"
            | "help"
            | "--help"
            | "-h"
            | "--version"
            | "-V"
    )
}

/// Runs the Rimless daemon / CLI entrypoint from an explicit argument iterator.
/// Used by both the standalone `rimless` CLI binary and the unified `rimless-desktop` multicall binary.
pub fn run_cli_from<I, T>(args: I)
where
    I: IntoIterator<Item = T>,
    T: Into<std::ffi::OsString> + Clone,
{
    tracing_subscriber::registry()
        .with(EnvFilter::from_default_env())
        .with(tracing_subscriber::fmt::layer())
        .with(logbuf::RingBufferLayer)
        .init();
    logbuf::push_log(
        "INFO",
        "rimless::main",
        format!("Rimless v{} starting", env!("CARGO_PKG_VERSION")),
    );

    let cli = Cli::parse_from(args);
    let config_path = cli
        .config
        .clone()
        .unwrap_or_else(DaemonConfig::default_path);
    let socket_path = cli.socket.clone().unwrap_or_else(default_socket_path);

    let needs_macos_app_loop = cfg!(target_os = "macos")
        && matches!(
            cli.command,
            Commands::Start { .. } | Commands::Serve { .. } | Commands::Connect { .. }
        );

    if needs_macos_app_loop {
        let worker = std::thread::Builder::new()
            .name("rimless-tokio".into())
            .spawn(move || {
                let rt = tokio::runtime::Runtime::new().expect("failed to build tokio runtime");
                let exit_code = rt.block_on(async_main(cli, config_path, socket_path));
                rimless_driver::stop_macos_app_loop();
                exit_code
            })
            .expect("failed to spawn rimless-tokio thread");
        rimless_driver::run_macos_app_loop();
        let exit_code = worker.join().unwrap_or(1);
        if exit_code != 0 {
            std::process::exit(exit_code);
        }
    } else {
        let rt = tokio::runtime::Runtime::new().expect("failed to build tokio runtime");
        let exit_code = rt.block_on(async_main(cli, config_path, socket_path));
        if exit_code != 0 {
            std::process::exit(exit_code);
        }
    }
}

async fn async_main(cli: Cli, config_path: PathBuf, socket_path: PathBuf) -> i32 {
    match cli.command {
        Commands::Start {
            pair_code,
            bind,
            peers,
            awdl,
            no_awdl,
            no_lan,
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
            auto_approve,
        } => {
            if let Err(err) = run_start(
                &config_path,
                &socket_path,
                pair_code.as_deref(),
                &bind,
                peers,
                awdl,
                no_awdl,
                !no_lan,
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
                auto_approve,
            )
            .await
            {
                eprintln!("mesh daemon failed: {err}");
                return 1;
            }
        }
        Commands::Displays { json } => run_displays(json),
        Commands::Config => run_show_config(&config_path),
        Commands::Status { json } => run_ipc_status(&socket_path, json).await,
        Commands::Switch { target } => {
            run_ipc_simple(
                &socket_path,
                IpcRequest::SwitchHost {
                    target_host_id: target,
                },
            )
            .await;
        }
        Commands::Lock { on, off } => {
            let locked = if on {
                Some(true)
            } else if off {
                Some(false)
            } else {
                None
            };
            run_ipc_simple(&socket_path, IpcRequest::SetCursorLock { locked }).await;
        }
        Commands::Pause => {
            run_ipc_simple(&socket_path, IpcRequest::SetPaused { paused: Some(true) }).await
        }
        Commands::Resume => {
            run_ipc_simple(
                &socket_path,
                IpcRequest::SetPaused {
                    paused: Some(false),
                },
            )
            .await
        }
        Commands::Stop => run_ipc_simple(&socket_path, IpcRequest::Shutdown).await,
        Commands::Approve { host_id } => {
            run_ipc_simple(
                &socket_path,
                IpcRequest::ApprovePeer {
                    host_id: Some(host_id),
                },
            )
            .await;
        }
        Commands::AcceptFile {
            peer_host_id,
            transfer_id,
        } => {
            run_ipc_simple(
                &socket_path,
                IpcRequest::AcceptIncomingFile {
                    peer_host_id,
                    transfer_id,
                },
            )
            .await;
        }
        Commands::RejectFile {
            peer_host_id,
            transfer_id,
        } => {
            run_ipc_simple(
                &socket_path,
                IpcRequest::RejectIncomingFile {
                    peer_host_id,
                    transfer_id,
                },
            )
            .await;
        }
        Commands::Reject { host_id } => {
            run_ipc_simple(&socket_path, IpcRequest::RejectPeer { host_id }).await;
        }
        Commands::Revoke { host_id } => {
            run_ipc_simple(&socket_path, IpcRequest::RevokePeer { host_id }).await;
        }
        Commands::SendFile { path, target } => {
            run_ipc_simple(
                &socket_path,
                IpcRequest::SendFile {
                    target_host_id: target,
                    path: path.display().to_string(),
                },
            )
            .await;
        }
        Commands::Logs { limit, json } => run_ipc_logs(&socket_path, limit, json).await,
        Commands::Diagnostics => run_ipc_diagnostics(&socket_path).await,
        Commands::ServiceSupervisor { args } => run_service_supervisor(&args, &socket_path).await,
        Commands::Diagnose { json } => run_diagnose(&socket_path, json).await,
        Commands::PromptAccessibility => {
            let trusted = rimless_driver::prompt_accessibility_permission();
            let input_mon = rimless_driver::prompt_input_monitoring_permission();
            println!(
                "Accessibility permission: {}",
                if trusted {
                    "GRANTED"
                } else {
                    "PROMPTED (enable Rimless/terminal in System Settings -> Privacy & Security -> Accessibility)"
                }
            );
            println!(
                "Input Monitoring permission: {}",
                if input_mon {
                    "GRANTED"
                } else {
                    "PROMPTED (enable Rimless/terminal in System Settings -> Privacy & Security -> Input Monitoring)"
                }
            );
        }
        Commands::InstallService {
            role,
            transport,
            pair_code,
            side,
            align,
            gesture_mode,
            desktop,
            apply,
        } => {
            if let Ok(mut cfg) = DaemonConfig::load_or_create(&config_path, None) {
                if let Some(code) = pair_code
                    .as_deref()
                    .map(str::trim)
                    .filter(|c| !c.is_empty())
                {
                    cfg.pair_code = code.to_owned();
                    let _ = cfg.save(&config_path);
                }
            }
            run_install_service(role, transport, side, align, gesture_mode, desktop, apply);
        }
        Commands::UninstallService => run_uninstall_service(),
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
                return 1;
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
            if let Err(err) = run_bench(
                transport,
                listen,
                connect,
                discover_timeout_ms,
                config,
                json,
            )
            .await
            {
                eprintln!("benchmark failed: {err}");
                return 1;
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
                &socket_path,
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
                return 1;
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
                &socket_path,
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
                return 1;
            }
        }
    }
    0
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
                    let addrs: Vec<String> =
                        peer.addresses.iter().map(ToString::to_string).collect();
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
    config_path: &Path,
    socket_path: &Path,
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
    let fingerprint = keypair.fingerprint_hex();
    let auth = PairingAuth::from_code(pair_code);
    let mgr = TransportManager::new(cfg.transport.clone());
    let backend = mgr.resolve_serve_backend(
        explicit_transport_pref(transport),
        bind,
        service_name,
        advertise,
    )?;

    let daemon_started_at = Instant::now();
    let (ipc_tx, mut ipc_rx) = mpsc::channel::<IpcCommand>(32);
    let _ipc_server = match IpcServer::bind(socket_path.to_path_buf(), ipc_tx) {
        Ok(srv) => {
            println!("Local IPC listening on {}", socket_path.display());
            Some(srv)
        }
        Err(err) => {
            tracing::warn!(%err, path = %socket_path.display(), "local IPC bind failed");
            return Err(err.into());
        }
    };

    let mut backoff = Duration::from_secs(1);
    loop {
        let local_info = build_local_peer_info(&cfg);
        let session = {
            let accept_fut = mgr.accept_one(&backend, local_info.clone(), &keypair, &auth);
            tokio::pin!(accept_fut);
            loop {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {
                        println!("Stopping daemon...");
                        return Ok(());
                    }
                    maybe_ipc = ipc_rx.recv() => {
                        if let Some(cmd) = maybe_ipc {
                            if handle_idle_ipc(cmd, &cfg, &local_info, &fingerprint, daemon_started_at) {
                                println!("Shutdown requested via local IPC.");
                                return Ok(());
                            }
                        }
                    }
                    res = &mut accept_fut => match res {
                        Ok(s) => {
                            backoff = Duration::from_secs(1);
                            break Some(s);
                        }
                        Err(err) => {
                            eprintln!("Accept failed: {err}");
                            if once {
                                return Err(err);
                            }
                            break None;
                        }
                    }
                }
            }
        };

        let Some(session) = session else {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => return Ok(()),
                _ = tokio::time::sleep(backoff) => {}
            }
            backoff = (backoff * 2).min(Duration::from_secs(5));
            continue;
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
        let mut safety_cfg = cfg.safety.clone();
        if let Some(px) = edge_push_px_override {
            safety_cfg.edge_push_px = px.max(0.0);
        }
        if no_speed_norm {
            safety_cfg.normalize_pointer_speed = false;
        }

        let opts = PeerRuntimeOptions {
            config_path: config_path.to_path_buf(),
            key_fingerprint: fingerprint.clone(),
            daemon_started_at,
            enable_kvm,
            enable_clipboard,
            clipboard_poll_interval,
            remote_side: side,
            remote_align: align,
            direction: peer_dir,
            gesture_mode: gesture_mode_override.unwrap_or(cfg.gesture_mode),
            safety: safety_cfg,
            auto_release_secs,
        };

        let outcome = run_peer_session(cfg.clone(), session, opts, &mut ipc_rx).await;
        if once || outcome == SessionOutcome::UserShutdown {
            return Ok(());
        }
        println!("Waiting for peer to reconnect...");
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_connect(
    config_path: &Path,
    socket_path: &Path,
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
    let fingerprint = keypair.fingerprint_hex();
    let auth = PairingAuth::from_code(pair_code);
    let mgr = TransportManager::new(cfg.transport.clone());
    let plan = mgr.resolve_connect_plan(explicit_transport_pref(transport), target.as_deref())?;

    let daemon_started_at = Instant::now();
    let (ipc_tx, mut ipc_rx) = mpsc::channel::<IpcCommand>(32);
    let _ipc_server = match IpcServer::bind(socket_path.to_path_buf(), ipc_tx) {
        Ok(srv) => {
            println!("Local IPC listening on {}", socket_path.display());
            Some(srv)
        }
        Err(err) => {
            tracing::warn!(%err, path = %socket_path.display(), "local IPC bind failed");
            return Err(err.into());
        }
    };

    let mut backoff = Duration::from_secs(1);
    loop {
        let local_info = build_local_peer_info(&cfg);
        let session = {
            let connect_fut = mgr.connect_first(
                &plan,
                Duration::from_millis(discover_timeout_ms),
                local_info.clone(),
                &keypair,
                &auth,
            );
            tokio::pin!(connect_fut);
            loop {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {
                        println!("Stopping daemon...");
                        return Ok(());
                    }
                    maybe_ipc = ipc_rx.recv() => {
                        if let Some(cmd) = maybe_ipc {
                            if handle_idle_ipc(cmd, &cfg, &local_info, &fingerprint, daemon_started_at) {
                                println!("Shutdown requested via local IPC.");
                                return Ok(());
                            }
                        }
                    }
                    res = &mut connect_fut => match res {
                        Ok(s) => {
                            backoff = Duration::from_secs(1);
                            break Some(s);
                        }
                        Err(err) => {
                            eprintln!("Connect attempt failed: {err}");
                            if once {
                                return Err(err);
                            }
                            break None;
                        }
                    }
                }
            }
        };

        let Some(session) = session else {
            println!("Retrying in {}s...", backoff.as_secs());
            tokio::select! {
                _ = tokio::signal::ctrl_c() => return Ok(()),
                _ = tokio::time::sleep(backoff) => {}
            }
            backoff = (backoff * 2).min(Duration::from_secs(5));
            continue;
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

        let mut safety_cfg = cfg.safety.clone();
        if let Some(px) = edge_push_px_override {
            safety_cfg.edge_push_px = px.max(0.0);
        }
        if no_speed_norm {
            safety_cfg.normalize_pointer_speed = false;
        }

        let opts = PeerRuntimeOptions {
            config_path: config_path.to_path_buf(),
            key_fingerprint: fingerprint.clone(),
            daemon_started_at,
            enable_kvm,
            enable_clipboard,
            clipboard_poll_interval,
            remote_side: side,
            remote_align: align,
            direction: peer_dir,
            gesture_mode: gesture_mode_override.unwrap_or(cfg.gesture_mode),
            safety: safety_cfg,
            auto_release_secs,
        };

        let outcome = run_peer_session(cfg.clone(), session, opts, &mut ipc_rx).await;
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

fn should_enable_mesh_awdl(
    explicit_awdl: bool,
    no_awdl: bool,
    transport: &config::TransportPolicy,
) -> bool {
    if no_awdl {
        return false;
    }
    explicit_awdl
        || (transport.mode == config::TransportMode::Manual
            && transport.priority.first() == Some(&TransportPreference::Awdl))
}

#[allow(clippy::too_many_arguments)]
async fn run_start(
    config_path: &Path,
    socket_path: &Path,
    pair_code_override: Option<&str>,
    bind: &str,
    mut direct_peers: Vec<String>,
    explicit_awdl: bool,
    no_awdl: bool,
    enable_lan: bool,
    host_name: Option<String>,
    default_side: Edge,
    default_align: SeamAlign,
    direction_override: Option<PeerDirection>,
    gesture_mode_override: Option<GestureMode>,
    edge_push_px_override: Option<f32>,
    no_speed_norm: bool,
    auto_release_secs: u64,
    enable_kvm: bool,
    enable_clipboard: bool,
    clipboard_poll_interval: Duration,
    auto_approve: bool,
) -> rimless_net::Result<()> {
    let mut cfg = DaemonConfig::load_or_create(config_path, host_name.as_deref())?;
    if let Some(code) = pair_code_override {
        let trimmed = code.trim();
        if !trimmed.is_empty() && cfg.pair_code != trimmed {
            cfg.pair_code = trimmed.to_owned();
            let _ = cfg.save(config_path);
        }
    }
    let effective_pair_code = cfg.pair_code.clone();
    // Automatically merge persisted manual peers and remembered peer IP endpoints so restarts
    // reconnect seamlessly across routed subnets / Tailscale without passing `--peer` again.
    for addr in cfg
        .transport
        .direct_addrs
        .iter()
        .cloned()
        .chain(cfg.remembered_peer_addrs())
    {
        if !direct_peers.contains(&addr) {
            direct_peers.push(addr);
        }
    }

    let keypair = cfg.keypair()?;
    let fingerprint = keypair.fingerprint_hex();
    let auth = PairingAuth::mesh_code(&effective_pair_code);
    let shared_auth = Arc::new(std::sync::RwLock::new(auth.clone()));
    let local_info = build_local_peer_info(&cfg);
    let daemon_started_at = Instant::now();

    println!(
        "Starting Rimless symmetric mesh daemon: '{}' [{}] ({:?})",
        local_info.host_name, local_info.host_id, local_info.os
    );

    let (ipc_tx, mut ipc_rx) = mpsc::channel::<IpcCommand>(32);
    let _ipc_server = match IpcServer::bind(socket_path.to_path_buf(), ipc_tx) {
        Ok(srv) => {
            println!("Local IPC listening on {}", socket_path.display());
            Some(srv)
        }
        Err(err) => {
            tracing::warn!(%err, path = %socket_path.display(), "local IPC bind failed");
            return Err(err.into());
        }
    };

    let (session_tx, session_rx) = mpsc::channel::<IncomingSession>(16);
    let connected_ids = Arc::new(Mutex::new(
        cfg.trusted_peers
            .iter()
            .filter(|(_, peer)| peer.disabled)
            .map(|(id, _)| id.clone())
            .collect::<HashSet<_>>(),
    ));
    let address_owners = cfg
        .trusted_peers
        .iter()
        .flat_map(|(id, peer)| {
            peer.last_addrs
                .iter()
                .map(move |addr| (addr.clone(), id.clone()))
        })
        .collect();
    let discovered_peers = Arc::new(Mutex::new(HashMap::new()));
    let in_flight_dials = Arc::new(Mutex::new(HashSet::new()));
    let dial_issue = tokio::sync::watch::Sender::new(None);
    let enable_awdl = should_enable_mesh_awdl(explicit_awdl, no_awdl, &cfg.transport);
    let awdl_enabled = Arc::new(std::sync::atomic::AtomicBool::new(enable_awdl));
    let dial_ctx = ManualDialContext {
        dial_issue,
        keypair: keypair.clone(),
        auth: shared_auth,
        session_tx: session_tx.clone(),
        awdl_enabled: Arc::clone(&awdl_enabled),
    };
    let workers = spawn_symmetric_mesh_workers(
        local_info.clone(),
        keypair,
        auth,
        bind.to_owned(),
        awdl_enabled,
        enable_lan,
        direct_peers,
        address_owners,
        Arc::clone(&connected_ids),
        session_tx,
        Arc::clone(&discovered_peers),
        Arc::clone(&in_flight_dials),
    )
    .await?;

    let mut safety_cfg = cfg.safety.clone();
    if let Some(px) = edge_push_px_override {
        safety_cfg.edge_push_px = px.max(0.0);
    }
    if no_speed_norm {
        safety_cfg.normalize_pointer_speed = false;
    }

    let hub_opts = HubOptions {
        config_path: config_path.to_path_buf(),
        key_fingerprint: fingerprint,
        daemon_started_at,
        enable_kvm,
        enable_clipboard,
        clipboard_poll_interval,
        default_side,
        default_align,
        direction_override,
        gesture_mode: gesture_mode_override.unwrap_or(cfg.gesture_mode),
        safety: safety_cfg,
        auto_release_secs,
        auto_approve,
        exit_on_last_disconnect: false,
    };

    let _ = run_peer_hub(
        cfg,
        local_info,
        hub_opts,
        connected_ids,
        session_rx,
        &mut ipc_rx,
        Some(dial_ctx),
        discovered_peers,
        in_flight_dials,
    )
    .await;

    for w in workers {
        w.abort();
    }
    Ok(())
}

/// Handles IPC requests while the daemon is waiting for a peer connection.
/// Returns `true` when `Shutdown` was requested.
fn handle_idle_ipc(
    cmd: IpcCommand,
    cfg: &DaemonConfig,
    local_info: &PeerInfo,
    fingerprint: &str,
    started_at: Instant,
) -> bool {
    match cmd.request {
        IpcRequest::Status | IpcRequest::ExportDiagnostics => {
            let local_graph = DisplayGraph::build_adjacent_layout(
                &local_info.host_id,
                &local_info.displays,
                "__none__",
                &[],
                Edge::Right,
                &std::collections::HashMap::new(),
            );
            let snap = DaemonStatusSnapshot {
                kvm_enabled: Some(false),
                manual_dial_issue: None,
                protocol_version: Some(rimless_proto::PROTOCOL_VERSION),
                version: env!("CARGO_PKG_VERSION").to_owned(),
                host_id: local_info.host_id.clone(),
                host_name: local_info.host_name.clone(),
                os: local_info.os,
                fingerprint: fingerprint.to_owned(),
                accessibility_trusted: rimless_driver::is_accessibility_trusted(),
                input_monitoring_trusted: rimless_driver::is_input_monitoring_trusted(),
                capture_active: false,
                secure_input_active: rimless_driver::is_secure_input_enabled(),
                elevated: rimless_driver::is_process_elevated(),
                connected: false,
                remote_peer: None,
                peers: Vec::new(),
                pending_peers: Vec::new(),
                known_peers: cfg
                    .trusted_peers
                    .iter()
                    .map(|(host_id, peer)| crate::ipc::KnownPeerSummary {
                        protocol_version: None,
                        host_id: host_id.clone(),
                        host_name: cfg.effective_peer_name(host_id, &peer.host_name).to_owned(),
                        os: peer.last_os.unwrap_or(rimless_proto::OsKind::MacOS),
                        presence: if peer.disabled {
                            "paused".into()
                        } else {
                            "offline".into()
                        },
                        trusted: true,
                        disabled: peer.disabled,
                        last_addr: peer.last_addrs.first().cloned(),
                        key_changed: false,
                    })
                    .collect(),
                offline_displays: cfg
                    .trusted_peers
                    .iter()
                    .flat_map(|(host_id, peer)| {
                        peer.last_displays.iter().map(|desc| {
                            let origin = peer
                                .display_origins_mm
                                .get(&desc.display_id)
                                .copied()
                                .unwrap_or(rimless_topology::CanvasPointMm { x: 0.0, y: 0.0 });
                            let mut node = rimless_topology::DisplayNode::from_descriptor(
                                host_id.clone(),
                                desc.clone(),
                                origin,
                            );
                            node.online = false;
                            node
                        })
                    })
                    .collect(),
                layout_restored: !cfg.local_display_origins_mm.is_empty(),
                active_target_host_id: None,
                active_source_host_id: None,
                transport: None,
                interface_name: None,
                control_state: "local".into(),
                cursor_locked: false,
                paused: cfg.safety.paused,
                auto_send_files: cfg.safety.auto_send_files,
                auto_file_peers: cfg.automatic_file_destinations(),
                auto_accept_file_peers: cfg.automatic_incoming_file_peers(),
                pending_incoming_files: Vec::new(),
                gesture_mode: cfg.gesture_mode,
                direction: cfg.direction,
                edge_push_px: cfg.safety.edge_push_px,
                normalize_pointer_speed: cfg.safety.normalize_pointer_speed,
                last_heartbeat_rtt_us: None,
                udp_datagrams_sent: 0,
                udp_datagrams_received: 0,
                udp_replay_drops: 0,
                udp_auth_failures: 0,
                displays: local_graph.displays().to_vec(),
                key_rules: cfg.key_rules.clone(),
                gesture_rules: cfg.gesture_rules.clone(),
                peer_overrides: cfg
                    .trusted_peers
                    .iter()
                    .filter_map(|(id, p)| {
                        p.input_override
                            .as_ref()
                            .filter(|ov| !ov.is_empty())
                            .map(|ov| (id.clone(), ov.clone()))
                    })
                    .collect(),
                peer_directions: cfg
                    .trusted_peers
                    .iter()
                    .map(|(id, p)| (id.clone(), p.direction))
                    .collect(),
                active_foreground_app: None,
                hotkeys: cfg.hotkeys.clone(),
                pair_code: cfg.pair_code.clone(),
                shake_to_recall: cfg.safety.shake_to_recall,
                prevent_fullscreen_crossing: cfg.safety.prevent_fullscreen_crossing,
                fullscreen_active: false,
                mouse_wheel_scroll: cfg.mouse_wheel_scroll,
                trackpad_scroll: cfg.trackpad_scroll,
                manual_peers: cfg.transport.direct_addrs.clone(),
                dead_corner_mm: cfg.safety.dead_corner_mm,
                switch_delay_ms: cfg.safety.switch_delay_ms,
                double_tap_to_switch: cfg.safety.double_tap_to_switch,
                crossing_modifier: cfg.safety.crossing_modifier,
                clipboard_enabled: cfg.safety.effective_clipboard_mode().is_enabled(),
                clipboard_mode: cfg.safety.effective_clipboard_mode(),
                clipboard_max_mb: cfg.safety.clipboard_max_mb,
                sync_lock_keys: cfg.safety.sync_lock_keys,
                sync_screen_lock: cfg.safety.sync_screen_lock,
                start_minimized: cfg.safety.start_minimized,
                file_save_dir: cfg
                    .safety
                    .resolved_file_save_dir()
                    .to_string_lossy()
                    .into_owned(),
                file_save_dir_custom: cfg
                    .safety
                    .file_save_dir
                    .as_deref()
                    .is_some_and(|s| !s.trim().is_empty()),
                awdl_enabled: should_enable_mesh_awdl(false, false, &cfg.transport),
                recent_transfers: Vec::new(),
                uptime_secs: started_at.elapsed().as_secs(),
            };
            let reply = if matches!(cmd.request, IpcRequest::ExportDiagnostics) {
                diagnostics::export(&snap)
            } else {
                IpcResponse::ok(Some(Box::new(snap)), Some("waiting for peer".into()))
            };
            let _ = cmd.reply.send(reply);
            false
        }
        IpcRequest::GetLogs { since_seq, limit } => {
            let _ = cmd.reply.send(IpcResponse::Ok {
                snapshot: None,
                message: None,
                logs: Some(logbuf::query_logs(since_seq, limit)),
                activity: None,
                diagnostics: None,
            });
            false
        }
        IpcRequest::ClearLogs => {
            logbuf::clear_logs();
            let _ = cmd
                .reply
                .send(IpcResponse::ok(None, Some("cleared logs".into())));
            false
        }
        IpcRequest::GetInputActivity {
            since_seq,
            limit,
            enable_capture,
        } => {
            if enable_capture {
                logbuf::touch_activity_capture();
            }
            let _ = cmd.reply.send(IpcResponse::Ok {
                snapshot: None,
                message: None,
                logs: None,
                activity: Some(logbuf::query_activity(since_seq, limit)),
                diagnostics: None,
            });
            false
        }
        IpcRequest::Shutdown => {
            let _ = cmd
                .reply
                .send(IpcResponse::ok(None, Some("shutting down daemon".into())));
            true
        }
        _ => {
            let _ = cmd.reply.send(IpcResponse::Error {
                message: "daemon is waiting for a peer connection".into(),
            });
            false
        }
    }
}

async fn run_ipc_logs(socket_path: &Path, limit: usize, json: bool) {
    match send_ipc_request(
        socket_path,
        &IpcRequest::GetLogs {
            since_seq: 0,
            limit,
        },
    )
    .await
    {
        Ok(IpcResponse::Ok {
            logs: Some(entries),
            ..
        }) => {
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&entries).expect("serialize logs")
                );
            } else if entries.is_empty() {
                println!("No log entries captured yet.");
            } else {
                for e in entries {
                    println!("[#{} {}] {} — {}", e.seq, e.level, e.target, e.message);
                }
            }
        }
        Ok(IpcResponse::Error { message }) => {
            eprintln!("Daemon rejected logs request: {message}");
            std::process::exit(1);
        }
        Ok(_) => println!("No logs returned."),
        Err(err) => {
            eprintln!(
                "No running Rimless daemon reachable at {} ({err})",
                socket_path.display()
            );
            std::process::exit(1);
        }
    }
}

/// Legacy daemons returned full snapshots and raw logs. Never forward those reports.
pub fn is_public_report(report: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(report)
        .is_ok_and(|v| v["schema"] == 1 && v["snapshot"].is_object() && v.get("logs").is_none())
}

async fn run_ipc_diagnostics(socket_path: &Path) {
    match send_ipc_request(socket_path, &IpcRequest::ExportDiagnostics).await {
        Ok(IpcResponse::Ok {
            diagnostics: Some(bundle),
            ..
        }) => {
            if !is_public_report(&bundle) {
                eprintln!("Restart the updated daemon before exporting diagnostics.");
                std::process::exit(1);
            }
            println!("{bundle}");
        }
        Ok(IpcResponse::Error { message }) => {
            eprintln!("Daemon rejected diagnostics export: {message}");
            std::process::exit(1);
        }
        Ok(_) => println!("{{}}"),
        Err(err) => {
            eprintln!(
                "No running Rimless daemon reachable at {} ({err})",
                socket_path.display()
            );
            std::process::exit(1);
        }
    }
}

async fn run_service_supervisor(forwarded_args: &[String], socket_path: &Path) {
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("rimless"));
    loop {
        let mut cmd = std::process::Command::new(&exe);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        cmd.arg("--socket").arg(socket_path).arg("start");
        cmd.args(forwarded_args);
        match cmd.status() {
            Ok(status) if status.success() => {
                // Clean IPC shutdown -> stop supervising cleanly.
                break;
            }
            Ok(status) => {
                // A simultaneous desktop launch can already own this user's IPC endpoint.
                if matches!(
                    tokio::time::timeout(
                        Duration::from_secs(2),
                        send_ipc_request(socket_path, &IpcRequest::Status)
                    )
                    .await,
                    Ok(Ok(IpcResponse::Ok { .. }))
                ) {
                    break;
                }
                eprintln!("[Supervisor] rimless exited with {status}; restarting in 2 seconds...");
            }
            Err(err) => {
                eprintln!("[Supervisor] failed to spawn rimless ({err}); retrying in 2 seconds...");
            }
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

async fn run_ipc_status(socket_path: &Path, json: bool) {
    match send_ipc_request(socket_path, &IpcRequest::Status).await {
        Ok(IpcResponse::Ok {
            snapshot: Some(snap),
            ..
        }) => {
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&snap).expect("serialize status")
                );
            } else {
                println!(
                    "Rimless v{} | host='{}' [{}] ({:?}) | uptime={}s",
                    snap.version, snap.host_name, snap.host_id, snap.os, snap.uptime_secs
                );
                for peer in snap
                    .known_peers
                    .iter()
                    .filter(|p| p.presence == "incompatible")
                {
                    println!(
                        "{} uses protocol v{}. Local protocol v{}. Update the older installation.",
                        peer.host_name,
                        peer.protocol_version.unwrap_or_default(),
                        rimless_proto::PROTOCOL_VERSION
                    );
                }
                if let Some(issue) = &snap.manual_dial_issue {
                    println!(
                        "Could not connect to {}. Check versions, pairing code and network.",
                        issue.address
                    );
                }
                println!(
                    "Accessibility: {} | Input Monitoring: {} | Capture: {} | state={} | cursor_locked={} | gestures={:?} | edge_push={:.0}px{}",
                    if snap.accessibility_trusted { "granted" } else { "MISSING" },
                    if snap.input_monitoring_trusted { "granted" } else { "MISSING" },
                    if snap.capture_active { "active" } else { "INACTIVE" },
                    snap.control_state,
                    snap.cursor_locked,
                    snap.gesture_mode,
                    snap.edge_push_px,
                    if snap.secure_input_active {
                        " | SECURE_INPUT=ACTIVE (macOS blocks keyboard capture)"
                    } else {
                        ""
                    },
                );
                if !snap.pending_peers.is_empty() {
                    println!(
                        "Pending pairing approvals ({}) — run `rimless approve <host_id>` or confirm in UI:",
                        snap.pending_peers.len()
                    );
                    for p in &snap.pending_peers {
                        let warn = if p.key_changed { " [KEY CHANGED!]" } else { "" };
                        println!(
                            "  ? '{}' [{}] ({:?}) | link={} ({}) | SAS={} | fp={} | waiting={}s{}",
                            p.host_name,
                            p.host_id,
                            p.os,
                            p.transport,
                            p.remote_addr,
                            p.sas_code,
                            p.fingerprint,
                            p.waiting_secs,
                            warn,
                        );
                    }
                }
                if !snap.known_peers.is_empty() {
                    println!("Known peers ({}):", snap.known_peers.len());
                    for peer in &snap.known_peers {
                        let addr = peer.last_addr.as_deref().unwrap_or("-");
                        println!(
                            "  - '{}' [{}] ({:?}) | {} | trusted={} | addr={}",
                            peer.host_name,
                            peer.host_id,
                            peer.os,
                            peer.presence,
                            peer.trusted,
                            addr
                        );
                    }
                }
                if !snap.peers.is_empty() {
                    println!("Connected peers ({}):", snap.peers.len());
                    for peer in &snap.peers {
                        let iface = peer
                            .interface_name
                            .as_deref()
                            .map(|i| format!(" ({i})"))
                            .unwrap_or_default();
                        let rtt = peer
                            .last_heartbeat_rtt_us
                            .map(|us| format!("{:.2}ms", us as f64 / 1000.0))
                            .unwrap_or_else(|| "-".into());
                        let active = if snap.active_target_host_id.as_deref()
                            == Some(peer.host_id.as_str())
                        {
                            " *ACTIVE*"
                        } else {
                            ""
                        };
                        println!(
                            "  - '{}' [{}] ({:?}) | link={}{} | SAS={} | rtt={} | udp tx/rx={}/{}{}",
                            peer.host_name,
                            peer.host_id,
                            peer.os,
                            peer.transport,
                            iface,
                            peer.sas_code,
                            rtt,
                            peer.udp_datagrams_sent,
                            peer.udp_datagrams_received,
                            active,
                        );
                    }
                    println!(
                        "UDP totals: sent={} recv={} replay_drops={} auth_failures={}",
                        snap.udp_datagrams_sent,
                        snap.udp_datagrams_received,
                        snap.udp_replay_drops,
                        snap.udp_auth_failures
                    );
                } else {
                    println!("Peers: none connected (listening & discovering)");
                }
                for d in &snap.displays {
                    let (x0, x1, y0, y1) = d.bounds_mm();
                    println!(
                        "  Display [{}] {} [{}]: mm=({:.1}..{:.1}, {:.1}..{:.1}) {}x{}@({},{})",
                        d.host_id,
                        d.name,
                        d.display_id,
                        x0,
                        x1,
                        y0,
                        y1,
                        d.logical_rect.width,
                        d.logical_rect.height,
                        d.logical_rect.x,
                        d.logical_rect.y
                    );
                }
            }
        }
        Ok(IpcResponse::Error { message }) => {
            eprintln!("daemon error: {message}");
            std::process::exit(1);
        }
        Ok(_) => println!("Daemon responded with empty status."),
        Err(err) => {
            eprintln!(
                "No running Rimless daemon reachable at {} ({err})",
                socket_path.display()
            );
            std::process::exit(1);
        }
    }
}

async fn run_ipc_simple(socket_path: &Path, req: IpcRequest) {
    match send_ipc_request(socket_path, &req).await {
        Ok(IpcResponse::Ok { message, .. }) => {
            println!("{}", message.unwrap_or_else(|| "ok".into()));
        }
        Ok(IpcResponse::Error { message }) => {
            eprintln!("daemon error: {message}");
            std::process::exit(1);
        }
        Err(err) => {
            eprintln!(
                "Failed to contact Rimless daemon at {} ({err})",
                socket_path.display()
            );
            std::process::exit(1);
        }
    }
}

#[derive(Debug, Serialize)]
struct DiagnoseBundle {
    version: &'static str,
    os: &'static str,
    arch: &'static str,
    protocol_version: u16,
    accessibility_trusted: bool,
    input_monitoring_trusted: bool,
    secure_input_active: bool,
    awdl0_present: bool,
    displays: Vec<diagnostics::Display>,
    daemon_status: Option<diagnostics::Status>,
}

async fn run_diagnose(socket_path: &Path, json: bool) {
    let displays = rimless_driver::enumerate_displays()
        .unwrap_or_default()
        .into_iter()
        .map(diagnostics::Display::from)
        .collect();
    let awdl0_present = check_awdl0_present();
    let daemon_status = match send_ipc_request(socket_path, &IpcRequest::Status).await {
        Ok(IpcResponse::Ok { snapshot, .. }) => snapshot.as_deref().map(diagnostics::Status::from),
        _ => None,
    };

    let bundle = DiagnoseBundle {
        version: env!("CARGO_PKG_VERSION"),
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
        protocol_version: rimless_proto::PROTOCOL_VERSION,
        accessibility_trusted: rimless_driver::is_accessibility_trusted(),
        input_monitoring_trusted: rimless_driver::is_input_monitoring_trusted(),
        secure_input_active: rimless_driver::is_secure_input_enabled(),
        awdl0_present,
        displays,
        daemon_status,
    };

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&bundle).expect("serialize diagnose bundle")
        );
    } else {
        println!("=== Rimless Diagnostics ===");
        println!(
            "Version       : {} ({}/{})",
            bundle.version, bundle.os, bundle.arch
        );
        println!("Protocol      : {}", bundle.protocol_version);
        println!(
            "Accessibility : {}",
            if bundle.accessibility_trusted {
                "GRANTED"
            } else {
                "MISSING (grant in System Settings -> Privacy & Security -> Accessibility)"
            }
        );
        println!(
            "Input Monitor : {}",
            if bundle.input_monitoring_trusted {
                "GRANTED"
            } else {
                "MISSING (grant in System Settings -> Privacy & Security -> Input Monitoring)"
            }
        );
        println!(
            "Secure Input  : {}",
            if bundle.secure_input_active {
                "ACTIVE (password field / Terminal Secure Keyboard Entry / lock screen blocks macOS key capture)"
            } else {
                "inactive"
            }
        );
        println!(
            "macOS awdl0   : {}",
            if bundle.awdl0_present {
                "present"
            } else {
                "absent"
            }
        );
        println!("Displays      : {}", bundle.displays.len());
        for (index, d) in bundle.displays.iter().enumerate() {
            println!(
                "  - #{} {}x{}@({},{}) dpi={:.2}x {:.1}x{:.1}mm{}",
                index + 1,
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
        println!(
            "Live Daemon   : {}",
            match &bundle.daemon_status {
                Some(s) if s.connected => format!(
                    "running & connected (state={}, capture={})",
                    s.control_state,
                    if s.capture_active {
                        "active"
                    } else {
                        "INACTIVE"
                    },
                ),
                Some(s) => format!(
                    "running (waiting for peer, capture={})",
                    if s.capture_active {
                        "active"
                    } else {
                        "INACTIVE"
                    },
                ),
                None => "not running".into(),
            }
        );
    }
}

fn check_awdl0_present() -> bool {
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("ifconfig")
            .arg("awdl0")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn run_install_service(
    role: ServiceRole,
    transport: CliTransport,
    side: CliSide,
    align: CliAlign,
    gesture_mode: Option<CliGestureMode>,
    desktop: bool,
    apply: bool,
) {
    let exe = std::env::current_exe()
        .unwrap_or_else(|_| PathBuf::from("rimless"))
        .display()
        .to_string();
    let exe_xml = xml_escape(&exe);
    let role_str = match role {
        ServiceRole::Start => "start",
        ServiceRole::Serve => "serve",
        ServiceRole::Connect => "connect",
    };
    let transport_args = match role {
        ServiceRole::Start => String::new(),
        ServiceRole::Serve | ServiceRole::Connect => {
            let transport_str = match transport {
                CliTransport::Auto => "auto",
                CliTransport::Ip => "ip",
                CliTransport::Awdl => "awdl",
            };
            format!(
                "        <string>--transport</string>\n        <string>{transport_str}</string>\n"
            )
        }
    };
    let side_str = match side {
        CliSide::Left => "left",
        CliSide::Right => "right",
        CliSide::Top => "top",
        CliSide::Bottom => "bottom",
    };
    let align_str = match align {
        CliAlign::Center => "center",
        CliAlign::Start => "start",
        CliAlign::End => "end",
    };
    let gesture_str = gesture_mode.map(|mode| match mode {
        CliGestureMode::Off => "off",
        CliGestureMode::Multitouch => "multitouch",
        CliGestureMode::MultitouchDock => "multitouch-dock",
    });
    let gesture_xml = gesture_str
        .map(|mode| {
            format!("        <string>--gesture-mode</string>\n        <string>{mode}</string>\n")
        })
        .unwrap_or_default();
    let arguments = if desktop {
        "        <string>--login</string>\n".to_owned()
    } else {
        format!("        <string>{role_str}</string>\n{transport_args}        <string>--side</string>\n        <string>{side_str}</string>\n        <string>--align</string>\n        <string>{align_str}</string>\n{gesture_xml}")
    };

    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let log_dir = home.join("Library/Logs/Rimless");
    let out_log = xml_escape(&log_dir.join("rimless.out.log").display().to_string());
    let err_log = xml_escape(&log_dir.join("rimless.err.log").display().to_string());

    // Note: `--pair-code` is intentionally omitted from argv/plist; the daemon reads it
    // directly from 0600-protected `config.json` so it never leaks in `ps aux` or plist files.
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>io.github.kasaahx.rimless</string>
    <key>ProgramArguments</key>
    <array>
        <string>{exe_xml}</string>
{arguments}    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <dict>
        <key>SuccessfulExit</key>
        <false/>
    </dict>
    <key>StandardOutPath</key>
    <string>{out_log}</string>
    <key>StandardErrorPath</key>
    <string>{err_log}</string>
</dict>
</plist>
"#
    );

    #[cfg(target_os = "windows")]
    {
        let _ = (
            transport_args,
            plist,
            home,
            log_dir,
            out_log,
            err_log,
            exe_xml,
        );
        let gesture_args = gesture_str
            .map(|s| format!(" --gesture-mode {s}"))
            .unwrap_or_default();
        let desktop_arg = if desktop { " --desktop" } else { "" };
        let task_cmd = format!(
            "\"{exe}\" service-supervisor --side {side_str} --align {align_str}{gesture_args}"
        );
        if apply {
            // If invoked from a non-elevated UI/shell, automatically request a native Windows UAC
            // elevation prompt so the Firewall rule & High-Integrity logon supervisor install cleanly.
            if !rimless_driver::is_process_elevated() {
                let ps_args = format!(
                    "$p = Start-Process -FilePath '{}' -ArgumentList 'install-service --role {role_str} --side {side_str} --align {align_str}{gesture_args}{desktop_arg} --apply' -Verb RunAs -Wait -PassThru; exit $p.ExitCode", exe.replace('\'', "''")
                );
                match std::process::Command::new("powershell")
                    .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &ps_args])
                    .status()
                {
                    Ok(s) if s.success() => {
                        println!("Installed elevated Rimless service supervisor & Firewall rule via UAC.");
                        return;
                    }
                    _ => {
                        eprintln!("Elevation cancelled or failed; re-run as Administrator to install elevated UAC service.");
                        std::process::exit(1);
                    }
                }
            }
            let fw = std::process::Command::new("netsh")
                .args([
                    "advfirewall",
                    "firewall",
                    "delete",
                    "rule",
                    "name=Rimless Mesh Daemon",
                ])
                .status();
            let _ = fw;
            let add_fw = std::process::Command::new("netsh")
                .args([
                    "advfirewall",
                    "firewall",
                    "add",
                    "rule",
                    "name=Rimless Mesh Daemon",
                    "dir=in",
                    "action=allow",
                    &format!("program={exe}"),
                    "enable=yes",
                    "profile=private,domain",
                ])
                .status();
            match add_fw {
                Ok(s) if s.success() => println!("Added Windows Firewall inbound allow rule (private,domain) for {exe}"),
                _ => eprintln!("Warning: could not add Windows Firewall rule (re-run elevated/Administrator to configure automatically)"),
            }

            let sch = std::process::Command::new("schtasks")
                .args([
                    "/Create",
                    "/TN",
                    "RimlessMeshDaemon",
                    "/TR",
                    &task_cmd,
                    "/SC",
                    "ONLOGON",
                    "/RL",
                    "HIGHEST",
                    "/F",
                ])
                .status();
            match sch {
                Ok(s) if s.success() => {
                    println!("Installed elevated logon task 'RimlessMeshDaemon' (solves UIPI & auto-starts at login)");
                    // The desktop already owns a live engine. Avoid a second copy until next login.
                    if desktop {
                        return;
                    }
                    let _ = std::process::Command::new("schtasks")
                        .args(["/Run", "/TN", "RimlessMeshDaemon"])
                        .status();
                }
                _ => {
                    eprintln!(
                        "Failed to create scheduled task (re-run PowerShell as Administrator)"
                    );
                    std::process::exit(1);
                }
            }
        } else {
            println!("# Windows Defender Firewall rule (private & domain networks):");
            println!("netsh advfirewall firewall add rule name=\"Rimless Mesh Daemon\" dir=in action=allow program=\"{exe}\" enable=yes profile=private,domain");
            println!("# Windows Task Scheduler elevated logon task (solves UIPI; reads pair_code from config.json):");
            println!("schtasks /Create /TN RimlessMeshDaemon /TR \"{task_cmd}\" /SC ONLOGON /RL HIGHEST /F");
            println!(
                "# Pass `--apply` from an elevated terminal to install & start automatically."
            );
        }
    }

    #[cfg(not(target_os = "windows"))]
    if apply {
        let dir = home.join("Library/LaunchAgents");
        let dest = dir.join("io.github.kasaahx.rimless.plist");
        let _ = std::fs::create_dir_all(&log_dir);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&log_dir, std::fs::Permissions::from_mode(0o700));
        }
        if let Err(err) = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&dest, &plist))
        {
            eprintln!("failed to write {}: {err}", dest.display());
            std::process::exit(1);
        }
        println!("Installed LaunchAgent plist to {}", dest.display());
        if desktop {
            return;
        } // Read at next login. Keep the current UI and connection intact.
        #[cfg(target_os = "macos")]
        {
            let uid = std::process::Command::new("id")
                .arg("-u")
                .output()
                .ok()
                .and_then(|o| String::from_utf8(o.stdout).ok())
                .map(|s| s.trim().to_owned())
                .unwrap_or_else(|| "501".into());
            let domain = format!("gui/{uid}");
            let dest_str = dest.display().to_string();
            let _ = std::process::Command::new("launchctl")
                .args(["bootout", &domain, &dest_str])
                .status();
            let boot = std::process::Command::new("launchctl")
                .args(["bootstrap", &domain, &dest_str])
                .status();
            match boot {
                Ok(s) if s.success() => println!("Activated macOS LaunchAgent ({domain})"),
                _ => println!("Load manually if needed: launchctl load -w {dest_str}"),
            }
        }
    } else {
        println!("{plist}");
        println!("# Pass `--apply` to install & activate ~/Library/LaunchAgents/io.github.kasaahx.rimless.plist");
    }
}

fn run_uninstall_service() {
    #[cfg(target_os = "windows")]
    {
        if !rimless_driver::is_process_elevated() {
            let exe = std::env::current_exe().expect("current executable");
            let script = format!("$p = Start-Process -FilePath '{}' -ArgumentList 'uninstall-service' -Verb RunAs -Wait -PassThru; exit $p.ExitCode", exe.display().to_string().replace('\'', "''"));
            let result = std::process::Command::new("powershell")
                .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &script])
                .status();
            if !result.is_ok_and(|s| s.success()) {
                std::process::exit(1);
            }
            return;
        }
        // Deleting the login trigger should not stop a running sharing session.
        let _ = std::process::Command::new("schtasks")
            .args(["/Delete", "/TN", "RimlessMeshDaemon", "/F"])
            .status();
        let _ = std::process::Command::new("netsh")
            .args([
                "advfirewall",
                "firewall",
                "delete",
                "rule",
                "name=Rimless Mesh Daemon",
            ])
            .status();
        println!("Removed Windows auto-start task 'RimlessMeshDaemon' and Firewall rule.");
    }
    #[cfg(not(target_os = "windows"))]
    {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        let dest = home.join("Library/LaunchAgents/io.github.kasaahx.rimless.plist");
        #[cfg(target_os = "macos")]
        if !std::fs::read_to_string(&dest).is_ok_and(|s| s.contains("<string>--login</string>")) {
            let uid = std::process::Command::new("id")
                .arg("-u")
                .output()
                .ok()
                .and_then(|o| String::from_utf8(o.stdout).ok())
                .map(|s| s.trim().to_owned())
                .unwrap_or_else(|| "501".into());
            let domain = format!("gui/{uid}");
            let _ = std::process::Command::new("launchctl")
                .args(["bootout", &domain, &dest.display().to_string()])
                .status();
        }
        let _ = std::fs::remove_file(&dest);
        println!("Removed macOS LaunchAgent ({})", dest.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{TransportMode, TransportPolicy};

    #[test]
    fn mesh_awdl_is_opt_in_even_for_legacy_auto_configs() {
        // Legacy configs persisted `mode: auto, priority: [awdl, lan, direct]` before AWDL was
        // made opt-in to eliminate macOS 512 TU (~500ms) Wi-Fi channel-hop spikes on shared LANs.
        let legacy_auto = TransportPolicy {
            mode: TransportMode::Auto,
            priority: vec![
                TransportPreference::Awdl,
                TransportPreference::Lan,
                TransportPreference::Direct,
            ],
            preferred_interface: None,
            direct_addrs: Vec::new(),
        };
        assert!(!should_enable_mesh_awdl(false, false, &legacy_auto));
        assert!(should_enable_mesh_awdl(true, false, &legacy_auto));
        assert!(!should_enable_mesh_awdl(true, true, &legacy_auto));

        let manual_awdl = TransportPolicy {
            mode: TransportMode::Manual,
            priority: vec![TransportPreference::Awdl],
            preferred_interface: None,
            direct_addrs: Vec::new(),
        };
        assert!(should_enable_mesh_awdl(false, false, &manual_awdl));
        assert!(!should_enable_mesh_awdl(false, true, &manual_awdl));
    }
}
