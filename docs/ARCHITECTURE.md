# Architecture

## Design Priorities

1. **Zero perceived input lag**: Non-blocking OS hook callbacks feeding coalesced UDP pointer motion, with key and mouse-button transitions on the ordered TCP control channel.
2. **Physical display parity**: Every monitor is modeled independently in millimeters (`mm`) on a shared 2D canvas, decoupling logical DPI scaling from physical desk geometry.
3. **Fail-safe input reliability**: No stuck modifier keys, no runaway cursor loops, instant recall on lost pointers, and automatic recovery from macOS `CGEventTap` timeouts, sleep/wake, or network drops.
4. **Testability & maintainability first**: Core protocol, topology math, and input transformation live in pure-Rust crates with full headless test coverage; diagnostics and latency benchmarks are built in.

## Crate & App Dependency Graph

```text
                ┌──────────────────────────────┐
                │   apps/desktop (Tauri v2)    │  (Tray + on-demand React 2D canvas;
                └──────────────┬───────────────┘   WebView destroyed on window close)
                               │ Local IPC (Unix socket / Named pipe)
                               ▼
                ┌──────────────────┐
                │  rimless-daemon  │  (Headless <15 MB: CLI, IPC, runtime wiring)
                └───────┬──────────┘
    ┌─────────────┬─────┴───────┬─────────────┬──────────────┐
    ▼             ▼             ▼             ▼              ▼
┌───────────┐ ┌──────────┐ ┌──────────┐ ┌───────────┐ ┌───────────────┐
│rimless-   │ │rimless-  │ │rimless-  │ │rimless-   │ │rimless-driver │
│topology   │ │pipeline  │ │net       │ │proto      │ │(macOS CG /    │
│(EDID,     │ │(scroll + │ │(Noise_XX,│ │(events,   │ │ Win32 hooks,  │
│ guard,    │ │ app-aware│ │ UDP/TCP, │ │ framing)  │ │ clipboard,    │
│ shake)    │ │ keymap)  │ │ mDNS,    │ │           │ │ EDID, fg app) │
│           │ │          │ │ bench)   │ │           │ │               │
└─────┬─────┘ └────┬─────┘ └────┬─────┘ └─────▲─────┘ └───────┬───────┘
      └────────────┴────────────┴─────────────┴───────────────┘
```

## Key Subsystems

### 1. Per-Display Physical Topology (`rimless-topology`)

Traditional software KVMs model each host as a single rectangular bounding box, making interleaved multi-monitor layouts impossible and causing vertical jumps across mixed DPIs.

Rimless models each monitor as an independent `DisplayNode`:
- `host_id` & `display_id`
- `logical_rect`: OS logical coordinate box (`x, y, width, height`)
- `dpi_scale`: per-monitor scale factor
- `physical_mm`: real screen width and height in millimeters (`CGDisplayScreenSize` with `CGGetOnlineDisplayList` sleep fallback on macOS; EDID / Per-Monitor DPI v2 fallback on Windows)
- `canvas_origin_mm`: user-placed top-left position on the unified 2D desk canvas (in mm)

When a pointer hits an outer edge of a local display:
1. The hit coordinate is converted to its **physical millimeter offset** on the canvas.
2. Any adjacent display from another host whose opposing edge overlaps that millimeter span—outside configured **Dead Corner** margins—becomes the target.
3. The millimeter coordinate is projected back into the target display's **logical pixel coordinates** with a small pixel inset to prevent immediate bounce-back.

The mesh checks for display changes every 2.5 seconds outside the input hook. A changed, nonempty list updates the injector and local topology, then travels to peers in a `DisplaysChanged` frame. On macOS the driver prefers active displays. If all displays sleep, the online list can contain multiple mirrors without an identified source. The driver keeps one tile per identical logical rectangle within the mirror set, preferring the main display.

### 2. Ergonomics & Safety Controls (`rimless-topology` + `rimless-daemon`)

- **Deterministic Stuck-Key Guard (`StuckKeyGuard`)**: Records every `Pressed` key and mouse button forwarded to a remote host. Any `Leave`, heartbeat timeout (`1200ms` IP / `1500ms` AWDL), emergency escape, or disconnect triggers synthetic `Released` events for every remaining held input.
- **Shake to Recall (`ShakeDetector`)**: Detects rapid back-and-forth horizontal mouse movement (`>= 5` reversals within `450ms`) to immediately pull control back to the local machine when the cursor is lost across screens.
- **Cursor Lock & Seam Resistance**: Supports a global hotkey (`Ctrl+Option+L`) to pin the pointer to the local host and configurable `edge_push_px` seam resistance. Fullscreen protection and hold-modifier crossing are configurable.
- **Physical Pointer Speed Normalization**: Automatically scales relative pointer deltas by `target_px_per_mm / source_px_per_mm` so equal hand motion travels equal physical millimeters across mixed-size monitors.

### 3. Source-Aware Scroll & 4-Stage Keymap / IME Pipeline (`rimless-pipeline`)

- **Scroll (`ScrollPipeline`)**: Distinguishes `ScrollSource::{MouseWheel, Trackpad}` and `ScrollUnit::{Line, Pixel}`. Each target host applies independent vertical/horizontal inversion, speed multiplier, and fractional remainder accumulation so subtle trackpad deltas are never truncated to zero on Windows.
- **Keymap & IME (`KeyRuleEngine`)**: 4-stage pipeline:
  1. Unconditional global physical remaps (e.g. `CapsLock -> ControlLeft`).
  2. Independent per-direction cross-OS modifier matrices (`mac_to_windows_remaps`, `windows_to_mac_remaps`, e.g. `Cmd <-> Alt`, `Option <-> Win`).
  3. Foreground-app aware `Super <-> Control` semantic swap (foreground app is sampled at 300ms intervals today; event-driven hooks are on the roadmap).
  4. Shortcut & IME chord rules (`chord_rules`) with atomic modifier lifting and macOS `CapsLock` dual-edge IME toggle support.

The optional semantic swap can exempt terminals and IDEs to preserve native `Control+C`. The engine tracks each pressed physical key and its translated output so an application switch during a keystroke preserves the matching release.

### 4. Native Driver Guarantees (`rimless-driver`)

- **Non-blocking hooks**: OS callbacks only inspect atomic capture state and enqueue onto bounded `crossbeam_channel` via `try_send`.
- **Magic-tag loopback prevention**: Every synthetic event carries `RIMLESS_MAGIC_TAG` (`EVENT_SOURCE_USER_DATA` on macOS, `dwExtraInfo` on Windows).
- **macOS capture & injection**: Uses `SetsCursorInBackground` + `CGSetLocalEventsSuppressionInterval(0.0)`, auto-reenables on `TapDisabledByTimeout`, tracks `FlagsChanged` via device-dependent modifier masks, and emits proper `LeftMouseDragged` / `RightMouseDragged` events while buttons are held.
- **Windows capture & injection**: Swallows (`LRESULT(1)`) strictly while routing remotely, reconstructs `0xe000` extended scancodes via `LLKHF_EXTENDED`, emits `KEYEVENTF_EXTENDEDKEY` on `SendInput`, and preserves sub-notch wheel precision.
- **Coexistence & resilience**: Designed to avoid cursor flicker when running alongside remote-desktop tools (macOS Screen Sharing, RustDesk, Parsec) and to fail cleanly when encountering elevated Windows UAC / lockscreen prompts.

### 5. Headless Daemon, On-Demand Desktop UI & Diagnostics

[ADR-004 (proposed)](ADR/004-hybrid-desktop-ui.md) describes how optional native panels and overlays could coexist with the shared React settings window.

- **Daemon** — The `rimless-daemon` crate exposes the CLI and engine to the standalone CLI and the desktop executable. It owns capture, networking, topology, clipboard and file transfers. Local commands use a Unix socket on macOS or a named pipe on Windows.
- **Desktop** — The Tauri process starts the same executable with `--daemon` when needed. Closing settings destroys the WebView. Stopping sharing leaves the tray available. Quitting from the tray sends a shutdown request and waits for IPC to close. The macOS LaunchAgent and Windows supervisor allow a clean stop without an automatic restart.
- **Built-in CLI tooling**:
  - `rimless displays` — Inspect live EDID physical mm, logical bounds, and DPI scale.
  - `rimless clipboard` — Search, inspect, pin, paste, and clear cross-machine clipboard history (`--json`).
  - `rimless activity` — Capture live physical-to-remote input translation telemetry (`--capture-secs`, `--json`).
  - `rimless keymap` / `rimless safety` — Read and hot-update cross-OS keymap rules and crossing/clipboard policies (`--json`).
  - `rimless skill print` — Print the built-in Agent Skill (`docs/skills/rimless/SKILL.md`) for Claude Code, Codex, and Cursor.
  - `rimless diagnostics` — Export a running daemon snapshot with the pairing code redacted and recent logs.
  - `rimless bench` — Measure loopback and LAN P50/P95/P99 input latency.
