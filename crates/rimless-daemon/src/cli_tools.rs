use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use clap::{Args, Subcommand, ValueEnum};
use rimless_pipeline::KeyRuleConfig;
use rimless_proto::ContextScope;
use serde::{Deserialize, Serialize};

use crate::config::{ClipboardHistoryConfig, ClipboardMode, CrossingModifier, PeerInputOverride};
use crate::ipc::{send_ipc_request, DaemonStatusSnapshot, IpcRequest, IpcResponse};

/// Embedded agent skill guide printed by `rimless skill print`.
pub const RIMLESS_SKILL_MD: &str = include_str!("../../../docs/skills/rimless/SKILL.md");

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum CliClipboardMode {
    Off,
    Bidirectional,
    SendOnly,
    ReceiveOnly,
}

impl From<CliClipboardMode> for ClipboardMode {
    fn from(mode: CliClipboardMode) -> Self {
        match mode {
            CliClipboardMode::Off => ClipboardMode::Off,
            CliClipboardMode::Bidirectional => ClipboardMode::Bidirectional,
            CliClipboardMode::SendOnly => ClipboardMode::SendOnly,
            CliClipboardMode::ReceiveOnly => ClipboardMode::ReceiveOnly,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum CliCrossingModifier {
    None,
    Alt,
    Ctrl,
    Shift,
    Super,
}

impl From<CliCrossingModifier> for CrossingModifier {
    fn from(m: CliCrossingModifier) -> Self {
        match m {
            CliCrossingModifier::None => CrossingModifier::None,
            CliCrossingModifier::Alt => CrossingModifier::Alt,
            CliCrossingModifier::Ctrl => CrossingModifier::Ctrl,
            CliCrossingModifier::Shift => CrossingModifier::Shift,
            CliCrossingModifier::Super => CrossingModifier::Super,
        }
    }
}

#[derive(Debug, Subcommand)]
pub(crate) enum KeymapCommands {
    /// Print the current global or per-peer keymap & chord rules.
    Get {
        /// Optional peer `host_id` to inspect per-device overrides instead of global defaults.
        #[arg(long)]
        peer: Option<String>,
        /// Output machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Replace global or per-peer `KeyRuleConfig` from a JSON file (`-` for stdin) or inline string.
    Set {
        /// Optional peer `host_id` to set a per-device override instead of global defaults.
        #[arg(long)]
        peer: Option<String>,
        /// Path to a `KeyRuleConfig` JSON file (pass `-` to read from stdin).
        #[arg(long, conflicts_with = "json_data")]
        file: Option<PathBuf>,
        /// Inline `KeyRuleConfig` JSON string.
        #[arg(long = "json-data", conflicts_with = "file")]
        json_data: Option<String>,
        /// Output machine-readable JSON after applying.
        #[arg(long)]
        json: bool,
    },
    /// Reset global keymap rules to defaults, or remove a peer's custom keymap override.
    Reset {
        /// Optional peer `host_id` whose keymap override should be cleared to inherit global rules.
        #[arg(long)]
        peer: Option<String>,
        /// Output machine-readable JSON after resetting.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum SafetyCommands {
    /// Inspect current crossing ergonomics, clipboard sync, lock sync, and clipboard history settings.
    Get {
        /// Output machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Hot-update crossing ergonomics, clipboard sync, or lock-sync preferences on a running daemon.
    Set(SafetySetArgs),
}

#[derive(Debug, Default, Args)]
pub(crate) struct SafetySetArgs {
    /// Outward push distance (logical px) required at a screen seam before crossing (`0` = instant).
    #[arg(long)]
    pub edge_push_px: Option<f32>,
    /// Dead-corner margin in millimeters (`0` = disabled).
    #[arg(long)]
    pub dead_corner_mm: Option<f32>,
    /// Optional modifier required while pushing across a screen edge (`none`, `alt`, `ctrl`, `shift`, `super`).
    #[arg(long, value_enum)]
    pub crossing_modifier: Option<CliCrossingModifier>,
    /// Enable rapid horizontal mouse shake to recall control locally (`true` / `false`).
    #[arg(long)]
    pub shake_to_recall: Option<bool>,
    /// Pause automatic edge crossing when a foreground app or game is fullscreen (`true` / `false`).
    #[arg(long)]
    pub prevent_fullscreen_crossing: Option<bool>,
    /// Automatically adapt pointer speed to each display's OS scaling (`true` / `false`).
    #[arg(long)]
    pub normalize_pointer_speed: Option<bool>,
    /// Global remote pointer movement speed multiplier (`0.25..=3.0`, default `1.0`).
    #[arg(long)]
    pub pointer_speed: Option<f32>,
    /// Clipboard synchronization direction (`off`, `bidirectional`, `send-only`, `receive-only`).
    #[arg(long, value_enum)]
    pub clipboard_mode: Option<CliClipboardMode>,
    /// Maximum clipboard image / auto-sent file size in MiB (`1..=64`).
    #[arg(long)]
    pub clipboard_max_mb: Option<u32>,
    /// Synchronize CapsLock / NumLock states when crossing (`true` / `false`).
    #[arg(long)]
    pub sync_lock_keys: Option<bool>,
    /// Synchronize screen lock across connected hosts (`true` / `false`).
    #[arg(long)]
    pub sync_screen_lock: Option<bool>,
    /// Start desktop UI silently in the menu bar / tray (`true` / `false`).
    #[arg(long)]
    pub start_minimized: Option<bool>,
    /// Custom directory for received files (pass `""` to reset to `~/Downloads/Rimless`).
    #[arg(long)]
    pub file_save_dir: Option<String>,
    /// Optional JSON object patch matching `SetSafety` fields (explicit CLI flags override patch values).
    #[arg(long)]
    pub json_patch: Option<String>,
    /// Output machine-readable JSON after applying.
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct SafetyJsonPatch {
    edge_push_px: Option<f32>,
    dead_corner_mm: Option<f32>,
    crossing_modifier: Option<CrossingModifier>,
    shake_to_recall: Option<bool>,
    prevent_fullscreen_crossing: Option<bool>,
    normalize_pointer_speed: Option<bool>,
    pointer_speed: Option<f32>,
    clipboard_mode: Option<ClipboardMode>,
    clipboard_max_mb: Option<u32>,
    sync_lock_keys: Option<bool>,
    sync_screen_lock: Option<bool>,
    start_minimized: Option<bool>,
    file_save_dir: Option<String>,
}

#[derive(Debug, Serialize)]
struct SafetyView {
    edge_push_px: f32,
    dead_corner_mm: f32,
    crossing_modifier: CrossingModifier,
    shake_to_recall: bool,
    prevent_fullscreen_crossing: bool,
    normalize_pointer_speed: bool,
    pointer_speed: f32,
    clipboard_mode: ClipboardMode,
    clipboard_max_mb: u32,
    sync_lock_keys: bool,
    sync_screen_lock: bool,
    start_minimized: bool,
    file_save_dir: String,
    file_save_dir_custom: bool,
    clipboard_history: ClipboardHistoryConfig,
}

impl From<&DaemonStatusSnapshot> for SafetyView {
    fn from(snap: &DaemonStatusSnapshot) -> Self {
        Self {
            edge_push_px: snap.edge_push_px,
            dead_corner_mm: snap.dead_corner_mm,
            crossing_modifier: snap.crossing_modifier,
            shake_to_recall: snap.shake_to_recall,
            prevent_fullscreen_crossing: snap.prevent_fullscreen_crossing,
            normalize_pointer_speed: snap.normalize_pointer_speed,
            pointer_speed: snap.pointer_speed,
            clipboard_mode: snap.clipboard_mode,
            clipboard_max_mb: snap.clipboard_max_mb,
            sync_lock_keys: snap.sync_lock_keys,
            sync_screen_lock: snap.sync_screen_lock,
            start_minimized: snap.start_minimized,
            file_save_dir: snap.file_save_dir.clone(),
            file_save_dir_custom: snap.file_save_dir_custom,
            clipboard_history: snap.clipboard_history.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum CliContextScope {
    /// Capture foreground window pixels + app/title metadata (default).
    ActiveWindow,
    /// Capture an entire remote display (`--display-id` optional).
    Display,
    /// Fetch foreground app/title/bounds metadata only (zero pixels, no Screen Recording permission).
    Metadata,
}

#[derive(Debug, Args)]
pub(crate) struct GrabArgs {
    /// Optional target peer `host_id` (omit to grab from the active or first connected peer).
    #[arg(long)]
    pub target: Option<String>,
    /// What to capture (`active-window`, `display`, or `metadata`).
    #[arg(long, value_enum, default_value_t = CliContextScope::ActiveWindow)]
    pub scope: CliContextScope,
    /// Optional display ID when `--scope display` is selected.
    #[arg(long)]
    pub display_id: Option<String>,
    /// Maximum output width in pixels (`0` = native full resolution; default `1920`).
    #[arg(long, default_value_t = 1920)]
    pub max_width: u32,
    /// Save PNG to an explicit path instead of `~/.config/rimless/context-grabs/`.
    #[arg(long)]
    pub save: Option<PathBuf>,
    /// Do not write the captured PNG into the local OS clipboard or clipboard history.
    #[arg(long)]
    pub no_copy: bool,
    /// Output machine-readable JSON.
    #[arg(long)]
    pub json: bool,
}

pub(crate) async fn run_ipc_grab(socket_path: &Path, args: GrabArgs) {
    let scope = match args.scope {
        CliContextScope::Metadata => ContextScope::MetadataOnly,
        CliContextScope::ActiveWindow => ContextScope::ActiveWindow,
        CliContextScope::Display => ContextScope::Display {
            display_id: args.display_id,
        },
    };
    let copy_to_clipboard = !args.no_copy && !matches!(scope, ContextScope::MetadataOnly);
    let request = IpcRequest::PullRemoteContext {
        target_host_id: args.target,
        scope,
        max_width: (args.max_width > 0).then_some(args.max_width),
        copy_to_clipboard,
        save_path: args.save.map(|p| p.display().to_string()),
    };

    match send_ipc_request(socket_path, &request).await {
        Ok(IpcResponse::Ok {
            context_pull: Some(res),
            ..
        }) => {
            if args.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&res).expect("serialize context_pull")
                );
            } else {
                println!(
                    "Peer      : {} [{}] ({:?})",
                    res.peer_host_name, res.peer_host_id, res.peer_os
                );
                if let Some(app) = &res.app_id {
                    println!("App       : {app}");
                }
                if let Some(title) = &res.window_title {
                    println!("Window    : {title}");
                }
                if let Some((w, h)) = res.image_dims {
                    println!(
                        "Image     : {w}x{h} ({} KB, scale {:.2}x)",
                        res.byte_size.div_ceil(1024),
                        res.dpi_scale
                    );
                }
                if let Some(path) = &res.saved_path {
                    println!("Saved     : {path}");
                }
                if res.copied_to_clipboard {
                    println!("Clipboard : copied (entry #{:?})", res.clipboard_entry_id);
                }
            }
        }
        Ok(IpcResponse::Error { message }) => {
            eprintln!("daemon error: {message}");
            std::process::exit(1);
        }
        Ok(_) => {
            eprintln!("daemon returned empty context pull reply");
            std::process::exit(1);
        }
        Err(err) => {
            eprintln!(
                "No running Rimless daemon reachable at {} ({err})",
                socket_path.display()
            );
            std::process::exit(1);
        }
    }
}

#[derive(Debug, Subcommand)]
pub(crate) enum SkillCommands {
    /// Print the built-in Rimless Agent Skill (`SKILL.md`) to stdout.
    Print,
}

pub(crate) fn run_skill(action: SkillCommands) {
    match action {
        SkillCommands::Print => print!("{RIMLESS_SKILL_MD}"),
    }
}

pub(crate) fn build_safety_request(args: &SafetySetArgs) -> Result<IpcRequest, String> {
    let mut patch = match args.json_patch.as_deref() {
        Some(raw) => serde_json::from_str::<SafetyJsonPatch>(raw)
            .map_err(|e| format!("invalid --json-patch payload: {e}"))?,
        None => SafetyJsonPatch::default(),
    };

    if args.edge_push_px.is_some() {
        patch.edge_push_px = args.edge_push_px;
    }
    if args.dead_corner_mm.is_some() {
        patch.dead_corner_mm = args.dead_corner_mm;
    }
    if let Some(m) = args.crossing_modifier {
        patch.crossing_modifier = Some(m.into());
    }
    if args.shake_to_recall.is_some() {
        patch.shake_to_recall = args.shake_to_recall;
    }
    if args.prevent_fullscreen_crossing.is_some() {
        patch.prevent_fullscreen_crossing = args.prevent_fullscreen_crossing;
    }
    if args.normalize_pointer_speed.is_some() {
        patch.normalize_pointer_speed = args.normalize_pointer_speed;
    }
    if args.pointer_speed.is_some() {
        patch.pointer_speed = args.pointer_speed;
    }
    if let Some(mode) = args.clipboard_mode {
        patch.clipboard_mode = Some(mode.into());
    }
    if args.clipboard_max_mb.is_some() {
        patch.clipboard_max_mb = args.clipboard_max_mb;
    }
    if args.sync_lock_keys.is_some() {
        patch.sync_lock_keys = args.sync_lock_keys;
    }
    if args.sync_screen_lock.is_some() {
        patch.sync_screen_lock = args.sync_screen_lock;
    }
    if args.start_minimized.is_some() {
        patch.start_minimized = args.start_minimized;
    }
    if args.file_save_dir.is_some() {
        patch.file_save_dir = args.file_save_dir.clone();
    }

    let any_set = patch.edge_push_px.is_some()
        || patch.dead_corner_mm.is_some()
        || patch.crossing_modifier.is_some()
        || patch.shake_to_recall.is_some()
        || patch.prevent_fullscreen_crossing.is_some()
        || patch.normalize_pointer_speed.is_some()
        || patch.pointer_speed.is_some()
        || patch.clipboard_mode.is_some()
        || patch.clipboard_max_mb.is_some()
        || patch.sync_lock_keys.is_some()
        || patch.sync_screen_lock.is_some()
        || patch.start_minimized.is_some()
        || patch.file_save_dir.is_some();

    if !any_set {
        return Err(
            "no safety fields specified; pass at least one flag (e.g. --edge-push-px 120) or --json-patch"
                .into(),
        );
    }

    Ok(IpcRequest::SetSafety {
        edge_push_px: patch.edge_push_px,
        dead_corner_mm: patch.dead_corner_mm,
        crossing_modifier: patch.crossing_modifier,
        shake_to_recall: patch.shake_to_recall,
        prevent_fullscreen_crossing: patch.prevent_fullscreen_crossing,
        normalize_pointer_speed: patch.normalize_pointer_speed,
        pointer_speed: patch.pointer_speed,
        clipboard_mode: patch.clipboard_mode,
        clipboard_max_mb: patch.clipboard_max_mb,
        sync_lock_keys: patch.sync_lock_keys,
        sync_screen_lock: patch.sync_screen_lock,
        start_minimized: patch.start_minimized,
        file_save_dir: patch.file_save_dir,
    })
}

async fn fetch_snapshot_or_exit(socket_path: &Path) -> DaemonStatusSnapshot {
    match send_ipc_request(socket_path, &IpcRequest::Status).await {
        Ok(IpcResponse::Ok {
            snapshot: Some(snap),
            ..
        }) => *snap,
        Ok(IpcResponse::Error { message }) => {
            eprintln!("daemon error: {message}");
            std::process::exit(1);
        }
        Ok(_) => {
            eprintln!("daemon returned empty status snapshot");
            std::process::exit(1);
        }
        Err(err) => {
            eprintln!(
                "No running Rimless daemon reachable at {} ({err})",
                socket_path.display()
            );
            std::process::exit(1);
        }
    }
}

pub(crate) async fn run_ipc_activity(
    socket_path: &Path,
    since_seq: u64,
    limit: usize,
    capture_secs: u64,
    json: bool,
) {
    let mut cursor_seq = since_seq;
    let mut collected = Vec::new();

    if capture_secs > 0 {
        let deadline = Instant::now() + Duration::from_secs(capture_secs.min(60));
        // Enable daemon telemetry immediately and capture the starting watermark so we only
        // return events observed during the capture window (unless `--since-seq` was passed).
        match send_ipc_request(
            socket_path,
            &IpcRequest::GetInputActivity {
                since_seq: cursor_seq,
                limit,
                enable_capture: true,
            },
        )
        .await
        {
            Ok(IpcResponse::Ok {
                activity: Some(initial),
                ..
            }) => {
                if since_seq == 0 {
                    if let Some(last) = initial.last() {
                        cursor_seq = last.seq;
                    }
                } else {
                    if let Some(last) = initial.last() {
                        cursor_seq = last.seq;
                    }
                    collected.extend(initial);
                }
            }
            Ok(IpcResponse::Error { message }) => {
                eprintln!("daemon error: {message}");
                std::process::exit(1);
            }
            Ok(_) => {}
            Err(err) => {
                eprintln!(
                    "No running Rimless daemon reachable at {} ({err})",
                    socket_path.display()
                );
                std::process::exit(1);
            }
        }

        while Instant::now() < deadline && collected.len() < limit {
            let remaining = deadline.saturating_duration_since(Instant::now());
            tokio::time::sleep(remaining.min(Duration::from_millis(500))).await;
            let want = limit.saturating_sub(collected.len()).max(1);
            match send_ipc_request(
                socket_path,
                &IpcRequest::GetInputActivity {
                    since_seq: cursor_seq,
                    limit: want,
                    enable_capture: true,
                },
            )
            .await
            {
                Ok(IpcResponse::Ok {
                    activity: Some(batch),
                    ..
                }) => {
                    if let Some(last) = batch.last() {
                        cursor_seq = last.seq;
                    }
                    collected.extend(batch);
                }
                Ok(IpcResponse::Error { message }) => {
                    eprintln!("daemon error: {message}");
                    std::process::exit(1);
                }
                Ok(_) => {}
                Err(err) => {
                    eprintln!(
                        "Lost connection to Rimless daemon at {} ({err})",
                        socket_path.display()
                    );
                    std::process::exit(1);
                }
            }
        }
    } else {
        match send_ipc_request(
            socket_path,
            &IpcRequest::GetInputActivity {
                since_seq,
                limit,
                enable_capture: false,
            },
        )
        .await
        {
            Ok(IpcResponse::Ok {
                activity: Some(batch),
                ..
            }) => collected = batch,
            Ok(IpcResponse::Error { message }) => {
                eprintln!("daemon error: {message}");
                std::process::exit(1);
            }
            Ok(_) => {}
            Err(err) => {
                eprintln!(
                    "No running Rimless daemon reachable at {} ({err})",
                    socket_path.display()
                );
                std::process::exit(1);
            }
        }
    }

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&collected).unwrap_or_else(|_| "[]".into())
        );
    } else if collected.is_empty() {
        println!("No input activity captured (pass --capture-secs 3 to record live events).");
    } else {
        for item in collected {
            let mut extras = Vec::new();
            if let Some(raw) = item.raw_key {
                if item.mapped_keys.is_empty() {
                    extras.push(raw);
                } else {
                    extras.push(format!("{raw} -> {}", item.mapped_keys.join("+")));
                }
            }
            if item.dx != 0.0 || item.dy != 0.0 {
                extras.push(format!("dx={:.1} dy={:.1}", item.dx, item.dy));
            }
            if let Some(rule) = item.rule_name {
                extras.push(format!("rule={rule}"));
            }
            if let Some(app) = item.foreground_app {
                extras.push(format!("app={app}"));
            }
            if let Some(detail) = item.detail {
                extras.push(detail);
            }
            let suffix = if extras.is_empty() {
                String::new()
            } else {
                format!(" | {}", extras.join(" · "))
            };
            println!(
                "[#{} {} {} ×{}]{}",
                item.seq, item.direction, item.kind, item.count, suffix
            );
        }
    }
}

fn load_key_rules_input(
    file: Option<&Path>,
    json_data: Option<&str>,
) -> Result<KeyRuleConfig, String> {
    let raw = if let Some(inline) = json_data {
        inline.to_owned()
    } else if let Some(path) = file {
        if path == Path::new("-") {
            let mut buf = String::new();
            std::io::stdin()
                .read_to_string(&mut buf)
                .map_err(|e| format!("failed to read stdin: {e}"))?;
            buf
        } else {
            std::fs::read_to_string(path)
                .map_err(|e| format!("failed to read {}: {e}", path.display()))?
        }
    } else {
        return Err("provide either --file <path|-> or --json-data <json>".into());
    };

    serde_json::from_str::<KeyRuleConfig>(&raw)
        .map_err(|e| format!("invalid KeyRuleConfig JSON: {e}"))
}

pub(crate) async fn run_ipc_keymap(socket_path: &Path, action: KeymapCommands) {
    match action {
        KeymapCommands::Get { peer, json } => {
            let snap = fetch_snapshot_or_exit(socket_path).await;
            if let Some(host_id) = peer {
                let custom = snap
                    .peer_overrides
                    .get(&host_id)
                    .and_then(|o| o.key_rules.clone());
                let effective = custom.clone().unwrap_or_else(|| snap.key_rules.clone());
                if json {
                    let payload = serde_json::json!({
                        "scope": host_id,
                        "customized": custom.is_some(),
                        "key_rules": effective,
                    });
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&payload).expect("serialize keymap")
                    );
                } else {
                    println!(
                        "Keymap for peer '{}' ({}): preset={:?}, chords={}",
                        host_id,
                        if custom.is_some() {
                            "custom override"
                        } else {
                            "inheriting global"
                        },
                        effective.preset_mode,
                        effective.chord_rules.len()
                    );
                    for rule in &effective.chord_rules {
                        println!(
                            "  - [{}] {} ({:?}, apps={:?})",
                            if rule.enabled { "on" } else { "off" },
                            rule.name,
                            rule.direction,
                            rule.app_filter
                        );
                    }
                }
            } else if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&snap.key_rules).expect("serialize key_rules")
                );
            } else {
                println!(
                    "Global keymap: preset={:?}, mac->win remaps={}, win->mac remaps={}, chords={}",
                    snap.key_rules.preset_mode,
                    snap.key_rules.mac_to_windows_remaps.len(),
                    snap.key_rules.windows_to_mac_remaps.len(),
                    snap.key_rules.chord_rules.len()
                );
                for rule in &snap.key_rules.chord_rules {
                    println!(
                        "  - [{}] {} ({:?}, apps={:?})",
                        if rule.enabled { "on" } else { "off" },
                        rule.name,
                        rule.direction,
                        rule.app_filter
                    );
                }
            }
        }
        KeymapCommands::Set {
            peer,
            file,
            json_data,
            json,
        } => {
            let key_rules = match load_key_rules_input(file.as_deref(), json_data.as_deref()) {
                Ok(r) => r,
                Err(msg) => {
                    eprintln!("{msg}");
                    std::process::exit(1);
                }
            };
            let request = if let Some(host_id) = peer.clone() {
                let snap = fetch_snapshot_or_exit(socket_path).await;
                let mut ov = snap
                    .peer_overrides
                    .get(&host_id)
                    .cloned()
                    .unwrap_or_default();
                ov.key_rules = Some(key_rules);
                IpcRequest::SetPeerInputOverride {
                    host_id,
                    input_override: Some(ov),
                }
            } else {
                IpcRequest::SetKeyRules { key_rules }
            };
            match send_ipc_request(socket_path, &request).await {
                Ok(IpcResponse::Ok {
                    snapshot, message, ..
                }) => {
                    if json {
                        if let Some(snap) = snapshot {
                            let val = if let Some(host_id) = peer {
                                let rules = snap
                                    .peer_overrides
                                    .get(&host_id)
                                    .and_then(|o| o.key_rules.clone())
                                    .unwrap_or_else(|| snap.key_rules.clone());
                                serde_json::json!({
                                    "scope": host_id,
                                    "customized": true,
                                    "key_rules": rules,
                                })
                            } else {
                                serde_json::to_value(&snap.key_rules).unwrap_or_default()
                            };
                            println!(
                                "{}",
                                serde_json::to_string_pretty(&val).expect("serialize keymap")
                            );
                        } else {
                            println!("{{\"status\":\"ok\"}}");
                        }
                    } else {
                        println!(
                            "{}",
                            message.unwrap_or_else(|| "Updated keymap rules.".into())
                        );
                    }
                }
                Ok(IpcResponse::Error { message }) => {
                    eprintln!("daemon error: {message}");
                    std::process::exit(1);
                }
                Err(err) => {
                    eprintln!(
                        "No running Rimless daemon reachable at {} ({err})",
                        socket_path.display()
                    );
                    std::process::exit(1);
                }
            }
        }
        KeymapCommands::Reset { peer, json } => {
            let request = if let Some(host_id) = peer.clone() {
                let snap = fetch_snapshot_or_exit(socket_path).await;
                let mut ov: PeerInputOverride = snap
                    .peer_overrides
                    .get(&host_id)
                    .cloned()
                    .unwrap_or_default();
                ov.key_rules = None;
                let next = if ov.is_empty() { None } else { Some(ov) };
                IpcRequest::SetPeerInputOverride {
                    host_id,
                    input_override: next,
                }
            } else {
                IpcRequest::SetKeyRules {
                    key_rules: KeyRuleConfig::default(),
                }
            };
            match send_ipc_request(socket_path, &request).await {
                Ok(IpcResponse::Ok {
                    snapshot, message, ..
                }) => {
                    if json {
                        let out = if let Some(snap) = snapshot {
                            if let Some(host_id) = peer {
                                serde_json::json!({
                                    "scope": host_id,
                                    "customized": false,
                                    "key_rules": snap.key_rules,
                                })
                            } else {
                                serde_json::to_value(&snap.key_rules).unwrap_or_default()
                            }
                        } else {
                            serde_json::json!({ "status": "ok" })
                        };
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&out).expect("serialize keymap")
                        );
                    } else {
                        println!(
                            "{}",
                            message.unwrap_or_else(|| "Reset keymap rules.".into())
                        );
                    }
                }
                Ok(IpcResponse::Error { message }) => {
                    eprintln!("daemon error: {message}");
                    std::process::exit(1);
                }
                Err(err) => {
                    eprintln!(
                        "No running Rimless daemon reachable at {} ({err})",
                        socket_path.display()
                    );
                    std::process::exit(1);
                }
            }
        }
    }
}

pub(crate) async fn run_ipc_safety(socket_path: &Path, action: SafetyCommands) {
    match action {
        SafetyCommands::Get { json } => {
            let snap = fetch_snapshot_or_exit(socket_path).await;
            let view = SafetyView::from(&snap);
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&view).expect("serialize safety")
                );
            } else {
                println!(
                    "Crossing: edge_push={}px, dead_corner={}mm, modifier={:?}, fullscreen_guard={}, shake_to_recall={}, speed_norm={}, pointer_speed={:.2}x",
                    view.edge_push_px,
                    view.dead_corner_mm,
                    view.crossing_modifier,
                    view.prevent_fullscreen_crossing,
                    view.shake_to_recall,
                    view.normalize_pointer_speed,
                    view.pointer_speed,
                );
                println!(
                    "Clipboard: mode={:?}, max_mb={} MiB, history_enabled={}, max_entries={}, persist={}, auto_paste={}",
                    view.clipboard_mode,
                    view.clipboard_max_mb,
                    view.clipboard_history.enabled,
                    view.clipboard_history.max_entries,
                    view.clipboard_history.persist,
                    view.clipboard_history.auto_paste,
                );
                println!(
                    "Sync: lock_keys={}, screen_lock={}, file_save_dir={}",
                    view.sync_lock_keys, view.sync_screen_lock, view.file_save_dir,
                );
            }
        }
        SafetyCommands::Set(args) => {
            let request = match build_safety_request(&args) {
                Ok(req) => req,
                Err(msg) => {
                    eprintln!("{msg}");
                    std::process::exit(1);
                }
            };
            match send_ipc_request(socket_path, &request).await {
                Ok(IpcResponse::Ok {
                    snapshot, message, ..
                }) => {
                    if args.json {
                        if let Some(snap) = snapshot {
                            let view = SafetyView::from(snap.as_ref());
                            println!(
                                "{}",
                                serde_json::to_string_pretty(&view).expect("serialize safety")
                            );
                        } else {
                            println!("{{\"status\":\"ok\"}}");
                        }
                    } else {
                        println!(
                            "{}",
                            message.unwrap_or_else(|| "Updated safety settings.".into())
                        );
                    }
                }
                Ok(IpcResponse::Error { message }) => {
                    eprintln!("daemon error: {message}");
                    std::process::exit(1);
                }
                Err(err) => {
                    eprintln!(
                        "No running Rimless daemon reachable at {} ({err})",
                        socket_path.display()
                    );
                    std::process::exit(1);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safety_request_merges_json_patch_with_explicit_flags() {
        let args = SafetySetArgs {
            edge_push_px: Some(80.0),
            pointer_speed: Some(0.75),
            json_patch: Some(
                r#"{"edge_push_px": 200.0, "pointer_speed": 1.5, "shake_to_recall": false, "clipboard_mode": "send-only"}"#
                    .into(),
            ),
            ..Default::default()
        };
        let req = build_safety_request(&args).expect("valid merged safety request");
        match req {
            IpcRequest::SetSafety {
                edge_push_px,
                pointer_speed,
                shake_to_recall,
                clipboard_mode,
                ..
            } => {
                // Explicit CLI flag overrides json_patch value.
                assert_eq!(edge_push_px, Some(80.0));
                assert_eq!(pointer_speed, Some(0.75));
                assert_eq!(shake_to_recall, Some(false));
                assert_eq!(clipboard_mode, Some(ClipboardMode::SendOnly));
            }
            other => panic!("expected SetSafety, got {other:?}"),
        }
    }

    #[test]
    fn safety_request_rejects_empty_update_and_unknown_json_fields() {
        let empty = SafetySetArgs::default();
        assert!(build_safety_request(&empty).is_err());

        let unknown = SafetySetArgs {
            json_patch: Some(r#"{"nonexistent_field": true}"#.into()),
            ..Default::default()
        };
        assert!(build_safety_request(&unknown).is_err());
    }

    #[test]
    fn keymap_json_deserializes_chord_rule_with_app_filter() {
        let raw = r#"{
            "preset_mode": "by-name",
            "mac_to_windows_remaps": {},
            "windows_to_mac_remaps": {},
            "chord_rules": [
                {
                    "id": "idea-find",
                    "name": "Mac Cmd+Shift+F -> Win Ctrl+Shift+F in IDEA",
                    "enabled": true,
                    "direction": "mac-to-windows",
                    "trigger": {
                        "mods": { "ctrl": false, "alt": false, "shift": true, "super_key": true },
                        "key": "KeyF"
                    },
                    "target": {
                        "mods": { "ctrl": true, "alt": false, "shift": true, "super_key": false },
                        "key": "KeyF"
                    },
                    "app_filter": ["idea64.exe"]
                }
            ]
        }"#;
        let parsed = load_key_rules_input(None, Some(raw)).expect("valid KeyRuleConfig");
        assert_eq!(parsed.chord_rules.len(), 1);
        assert_eq!(parsed.chord_rules[0].app_filter, vec!["idea64.exe"]);
    }

    #[test]
    fn embedded_skill_doc_has_frontmatter_and_core_commands() {
        let normalized = RIMLESS_SKILL_MD.replace("\r\n", "\n");
        assert!(normalized.starts_with("---\nname: rimless\n"));
        for snippet in [
            "rimless status --json",
            "rimless clipboard history",
            "rimless activity --capture-secs",
            "rimless keymap get --json",
            "rimless safety get --json",
            "rimless skill print",
        ] {
            assert!(
                normalized.contains(snippet),
                "SKILL.md missing expected snippet: {snippet}"
            );
        }
    }
}
