//! Records real Apple `MultitouchSupport.framework` 120Hz trackpad contact frames to JSON
//! alongside live `ThreeFingerSwipeEngine` recognition output.
//!
//! Usage:
//!   cargo run -p rimless-driver --example macos_record_trace -- --seconds 5 --out /tmp/trace.json

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("macos_record_trace is only supported on macOS");
}

#[cfg(target_os = "macos")]
fn main() {
    if let Err(err) = macos_impl::run() {
        eprintln!("ERROR: {err}");
        std::process::exit(1);
    }
}

#[cfg(target_os = "macos")]
mod macos_impl {
    use std::fs::File;
    use std::io::Write;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use rimless_driver::{
        start_multitouch_gestures_with_raw_tap, MultitouchOutputMode, RawMultitouchFrame,
    };
    use serde::Serialize;

    #[derive(Serialize)]
    struct TraceContact {
        id: i32,
        x: f32,
        y: f32,
    }

    #[derive(Serialize)]
    struct TraceFrame {
        t_ms: u64,
        contacts: Vec<TraceContact>,
    }

    #[derive(Serialize)]
    struct RecordedTrace {
        mode: String,
        frames: Vec<TraceFrame>,
        recognized: Vec<String>,
    }

    pub fn run() -> Result<(), String> {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let mut secs: u64 = 5;
        let mut out_path: Option<String> = None;
        let mut mode = MultitouchOutputMode::ContinuousDockSwipe;
        let mut i = 0;
        while i < args.len() {
            match args[i].as_str() {
                "--seconds" if i + 1 < args.len() => {
                    secs = args[i + 1]
                        .parse()
                        .map_err(|e| format!("bad --seconds: {e}"))?;
                    i += 2;
                }
                "--out" if i + 1 < args.len() => {
                    out_path = Some(args[i + 1].clone());
                    i += 2;
                }
                "--discrete" => {
                    mode = MultitouchOutputMode::DiscreteShortcut;
                    i += 1;
                }
                _ => i += 1,
            }
        }

        let (g_tx, g_rx) = crossbeam_channel::bounded(512);
        let (raw_tx, raw_rx) = crossbeam_channel::bounded::<RawMultitouchFrame>(4096);
        let active = Arc::new(AtomicBool::new(false));
        let _handle = start_multitouch_gestures_with_raw_tap(g_tx, Some(raw_tx), mode, active)
            .map_err(|e| format!("start_multitouch_gestures_with_raw_tap: {e}"))?;

        eprintln!("Recording real trackpad contacts for {secs}s (mode={mode:?})...");
        let start = Instant::now();
        let mut t0: Option<u64> = None;
        let mut frames = Vec::new();
        let mut recognized = Vec::new();

        while start.elapsed() < Duration::from_secs(secs) {
            while let Ok(raw) = raw_rx.try_recv() {
                let base = *t0.get_or_insert(raw.timestamp_ms);
                frames.push(TraceFrame {
                    t_ms: raw.timestamp_ms.saturating_sub(base),
                    contacts: raw
                        .contacts
                        .into_iter()
                        .map(|(id, x, y)| TraceContact { id, x, y })
                        .collect(),
                });
            }
            while let Ok(g) = g_rx.try_recv() {
                let desc = format!("{g:?}");
                eprintln!("  [RECOGNIZED] {desc}");
                recognized.push(desc);
            }
            std::thread::sleep(Duration::from_millis(5));
        }

        let trace = RecordedTrace {
            mode: format!("{mode:?}"),
            frames,
            recognized,
        };
        let json = serde_json::to_string_pretty(&trace).map_err(|e| format!("serialize: {e}"))?;
        if let Some(path) = out_path {
            let mut f = File::create(&path).map_err(|e| format!("create {path}: {e}"))?;
            f.write_all(json.as_bytes())
                .map_err(|e| format!("write {path}: {e}"))?;
            eprintln!(
                "Saved {} frames and {} recognized gestures to {path}",
                trace.frames.len(),
                trace.recognized.len()
            );
        } else {
            println!("{json}");
        }
        Ok(())
    }
}
