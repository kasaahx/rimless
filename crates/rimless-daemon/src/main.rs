use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use clap::{Parser, Subcommand};
use tracing_subscriber::EnvFilter;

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
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .init();

    let cli = Cli::parse();
    match cli.command {
        Commands::Displays { json } => match rimless_driver::enumerate_displays() {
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
        },
        Commands::Monitor => {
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
    }
}
