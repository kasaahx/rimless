mod peer;

use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use clap::{Parser, Subcommand, ValueEnum};
#[cfg(target_os = "macos")]
use rimless_net::{
    accept_peer_awdl, connect_peer_awdl_auto, connect_peer_awdl_service, discover_awdl_peers,
    run_awdl_bench_client, run_awdl_bench_server, run_awdl_loopback_bench, AwdlControlListener,
};
use rimless_net::{
    accept_peer, connect_peer, discover_peers, run_bench_client, run_bench_server,
    run_loopback_bench, BenchConfig, MdnsAdvertiser, NetError, PairingAuth, PeerAdvertisement,
    StaticKeypair, TcpControlConfig, TcpControlListener,
};
use tracing_subscriber::EnvFilter;

use crate::peer::{build_local_peer_info, run_peer_session, PeerRuntimeOptions};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum CliTransport {
    /// Standard LAN / routed IP transport (TCP + UDP + mDNS).
    Ip,
    /// macOS Network.framework peer-to-peer transport (BLE discovery + AWDL / LAN).
    Awdl,
}

#[derive(Debug, Parser)]
#[command(
    name = "rimless",
    version,
    about = "One desk, zero borders — low-latency software KVM for macOS & Windows"
)]
struct Cli {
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
    /// Passively monitor local OS input events without swallowing (for driver diagnostics).
    Monitor,
    /// Discover Rimless peers via LAN mDNS (`--transport ip`) or macOS BLE+AWDL (`--transport awdl`).
    Discover {
        /// Transport backend used for discovery.
        #[arg(long, value_enum, default_value_t = CliTransport::Ip)]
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
        /// Transport backend (`ip` or `awdl` on macOS).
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
    /// Listen for an encrypted Rimless peer connection (TCP control + clipboard + UDP input).
    Serve {
        /// Transport backend (`ip` or `awdl` on macOS).
        #[arg(long, value_enum, default_value_t = CliTransport::Ip)]
        transport: CliTransport,
        /// TCP listen address (used with `--transport ip`).
        #[arg(long, default_value = "0.0.0.0:24800")]
        bind: String,
        /// Bonjour P2P service name to advertise (used with `--transport awdl`).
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
        /// Plain-text clipboard polling interval in milliseconds.
        #[arg(long, default_value_t = 300)]
        clipboard_poll_ms: u64,
        /// Disable OS plain-text clipboard synchronization.
        #[arg(long)]
        no_clipboard: bool,
    },
    /// Connect to a remote Rimless daemon (TCP control + clipboard + UDP input).
    Connect {
        /// Target peer (`<ip:port>` for IP; optional Bonjour service name or `auto` for AWDL).
        target: Option<String>,
        /// Transport backend (`ip` or `awdl` on macOS).
        #[arg(long, value_enum, default_value_t = CliTransport::Ip)]
        transport: CliTransport,
        /// Discovery timeout in milliseconds when auto-discovering with `--transport awdl`.
        #[arg(long, default_value_t = 5000)]
        discover_timeout_ms: u64,
        /// 6-digit pairing code used for `Noise_XXpsk3` authentication.
        #[arg(long, default_value = "123456")]
        pair_code: String,
        /// Override local host name reported in `Hello`.
        #[arg(long)]
        host_name: Option<String>,
        /// Plain-text clipboard polling interval in milliseconds.
        #[arg(long, default_value_t = 300)]
        clipboard_poll_ms: u64,
        /// Disable OS plain-text clipboard synchronization.
        #[arg(long)]
        no_clipboard: bool,
    },
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .init();

    let cli = Cli::parse();
    match cli.command {
        Commands::Displays { json } => run_displays(json),
        Commands::Monitor => run_monitor(),
        Commands::Discover {
            transport,
            timeout_ms,
            advertise,
            port,
            host_name,
            json,
        } => {
            if let Err(err) =
                run_discover(transport, timeout_ms, advertise, port, host_name, json).await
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
            bind,
            service_name,
            pair_code,
            advertise,
            host_name,
            clipboard_poll_ms,
            no_clipboard,
        } => {
            let opts = PeerRuntimeOptions {
                enable_clipboard: !no_clipboard,
                clipboard_poll_interval: Duration::from_millis(clipboard_poll_ms),
            };
            if let Err(err) = run_serve(
                transport,
                &bind,
                service_name,
                &pair_code,
                advertise,
                host_name,
                opts,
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
            discover_timeout_ms,
            pair_code,
            host_name,
            clipboard_poll_ms,
            no_clipboard,
        } => {
            let opts = PeerRuntimeOptions {
                enable_clipboard: !no_clipboard,
                clipboard_poll_interval: Duration::from_millis(clipboard_poll_ms),
            };
            if let Err(err) = run_connect(
                transport,
                target,
                discover_timeout_ms,
                &pair_code,
                host_name,
                opts,
            )
            .await
            {
                eprintln!("connect failed: {err}");
                std::process::exit(1);
            }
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

async fn run_discover(
    transport: CliTransport,
    timeout_ms: u64,
    advertise: bool,
    port: u16,
    host_name: Option<String>,
    json: bool,
) -> rimless_net::Result<()> {
    let info = build_local_peer_info(host_name);
    let self_filter = if advertise {
        None
    } else {
        Some(info.host_id.as_str())
    };

    match transport {
        CliTransport::Ip => {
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
    let report = match transport {
        CliTransport::Ip => {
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

async fn run_serve(
    transport: CliTransport,
    bind: &str,
    service_name: Option<String>,
    pair_code: &str,
    advertise: bool,
    host_name: Option<String>,
    opts: PeerRuntimeOptions,
) -> rimless_net::Result<()> {
    let keypair = StaticKeypair::generate()?;
    let auth = PairingAuth::from_code(pair_code);
    let local_info = build_local_peer_info(host_name);

    match transport {
        CliTransport::Ip => {
            let listener =
                TcpControlListener::bind(bind, keypair.clone(), auth, TcpControlConfig::default())
                    .await?;
            let local_addr = listener.local_addr()?;

            let _advertiser = if advertise {
                let ad = PeerAdvertisement::new(
                    &local_info.host_id,
                    &local_info.host_name,
                    local_info.os,
                    local_addr.port(),
                );
                let advertiser = MdnsAdvertiser::register(&ad)?;
                println!("Advertising mDNS service: {}", advertiser.fullname());
                Some(advertiser)
            } else {
                None
            };

            println!(
                "Rimless daemon listening on {} (key fingerprint: {}, waiting for peer...)",
                local_addr,
                keypair.fingerprint_hex()
            );

            let session = accept_peer(&listener, local_info).await?;
            run_peer_session(session, opts).await;
            Ok(())
        }
        CliTransport::Awdl => {
            #[cfg(target_os = "macos")]
            {
                let svc = service_name.unwrap_or_else(|| format!("rimless-{}", local_info.host_id));
                let listener = AwdlControlListener::bind(
                    0,
                    Some(&svc),
                    &local_info,
                    keypair.clone(),
                    auth,
                    TcpControlConfig::default(),
                )
                .await?;
                println!(
                    "Rimless AWDL P2P daemon advertising '{}' on port {} (key fingerprint: {}, waiting for peer...)",
                    svc,
                    listener.local_port(),
                    keypair.fingerprint_hex()
                );

                let session = accept_peer_awdl(&listener, local_info).await?;
                run_peer_session(session, opts).await;
                Ok(())
            }
            #[cfg(not(target_os = "macos"))]
            {
                let _ = (bind, service_name, advertise, opts);
                Err(NetError::Awdl(
                    "AWDL P2P transport is only supported on macOS".into(),
                ))
            }
        }
    }
}

async fn run_connect(
    transport: CliTransport,
    target: Option<String>,
    discover_timeout_ms: u64,
    pair_code: &str,
    host_name: Option<String>,
    opts: PeerRuntimeOptions,
) -> rimless_net::Result<()> {
    let keypair = StaticKeypair::generate()?;
    let auth = PairingAuth::from_code(pair_code);
    let local_info = build_local_peer_info(host_name);

    match transport {
        CliTransport::Ip => {
            let addr = target.ok_or_else(|| {
                NetError::Io(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "target `<ip:port>` is required when using `--transport ip`",
                ))
            })?;
            println!(
                "Connecting to {} (key fingerprint: {})...",
                addr,
                keypair.fingerprint_hex()
            );
            let session = connect_peer(
                &addr,
                &keypair,
                &auth,
                &TcpControlConfig::default(),
                local_info,
            )
            .await?;
            run_peer_session(session, opts).await;
            Ok(())
        }
        CliTransport::Awdl => {
            #[cfg(target_os = "macos")]
            {
                let svc_opt = target
                    .as_deref()
                    .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("auto"));
                let session = match svc_opt {
                    Some(svc) => {
                        println!(
                            "Connecting to AWDL P2P service '{}' (key fingerprint: {})...",
                            svc,
                            keypair.fingerprint_hex()
                        );
                        connect_peer_awdl_service(
                            svc,
                            &keypair,
                            &auth,
                            &TcpControlConfig::default(),
                            local_info,
                        )
                        .await?
                    }
                    None => {
                        println!(
                            "Discovering nearby Rimless AWDL P2P peer (timeout {} ms, key fingerprint: {})...",
                            discover_timeout_ms,
                            keypair.fingerprint_hex()
                        );
                        connect_peer_awdl_auto(
                            Duration::from_millis(discover_timeout_ms),
                            &keypair,
                            &auth,
                            &TcpControlConfig::default(),
                            local_info,
                        )
                        .await?
                    }
                };
                run_peer_session(session, opts).await;
                Ok(())
            }
            #[cfg(not(target_os = "macos"))]
            {
                let _ = (target, discover_timeout_ms, opts);
                Err(NetError::Awdl(
                    "AWDL P2P transport is only supported on macOS".into(),
                ))
            }
        }
    }
}
