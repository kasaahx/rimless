# Architecture

## Design Priorities

1. **Zero perceived input lag**: Non-blocking OS hook callbacks feeding a UDP input channel with 1ms high-polling-rate coalescing.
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
4. *(Roadmap)* Display hot-plug and sleep/wake automatic topology re-enumeration and resync.

### 2. Ergonomics & Safety Controls (`rimless-topology` + `rimless-daemon`)

- **Deterministic Stuck-Key Guard (`StuckKeyGuard`)**: Records every `Pressed` key and mouse button forwarded to a remote host. Any `Leave`, heartbeat timeout (`400ms` IP / `1500ms` AWDL), emergency escape, or disconnect triggers synthetic `Released` events for every remaining held input.
- **Shake to Recall (`ShakeDetector`)**: Detects rapid back-and-forth horizontal mouse movement (`>= 4` reversals within `450ms`) to immediately pull control back to the primary machine when the cursor is lost across screens.
- **Cursor Lock & Seam Resistance**: Supports a global hotkey (`Ctrl+Option+L`) to pin the pointer to the local host and configurable `edge_push_px` seam resistance. *(Roadmap: fullscreen Game Mode auto-suppression and hold-modifier-to-cross gating.)*
- **Physical Pointer Speed Normalization**: Automatically scales relative pointer deltas by `target_px_per_mm / source_px_per_mm` so equal hand motion travels equal physical millimeters across mixed-size monitors.

### 3. Source-Aware Scroll & 4-Stage Keymap / IME Pipeline (`rimless-pipeline`)

- **Scroll (`ScrollPipeline`)**: Distinguishes `ScrollSource::{MouseWheel, Trackpad}` and `ScrollUnit::{Line, Pixel}`. Each target host applies independent vertical/horizontal inversion, speed multiplier, and fractional remainder accumulation so subtle trackpad deltas are never truncated to zero on Windows.
- **Keymap & IME (`KeyRuleEngine`)**: 4-stage pipeline:
  1. Unconditional global physical remaps (e.g. `CapsLock -> ControlLeft`).
  2. Independent per-direction cross-OS modifier matrices (`mac_to_windows_remaps`, `windows_to_mac_remaps`, e.g. `Cmd <-> Alt`, `Option <-> Win`).
  3. Foreground-app aware `Super <-> Control` semantic swap (foreground app is sampled at 300ms intervals today; event-driven hooks are on the roadmap).
  4. Shortcut & IME chord rules (`chord_rules`) with atomic modifier lifting and macOS `CapsLock` dual-edge IME toggle support.
  3. **App-Aware foreground exceptions**: Target hosts subscribe to OS focus-change events (`NSWorkspace.didActivateApplicationNotification` on macOS, `SetWinEventHook(EVENT_SYSTEM_FOREGROUND)` on Windows) and emit a single tiny `ForegroundAppChanged` frame only on app switch (zero polling). Terminals and IDEs (`WindowsTerminal`, `iTerm2`, `Code`, `Ghostty`, `WezTerm`, `Alacritty`) automatically preserve native `Control+C`.
  4. **In-flight symmetry**: Tracks every pressed physical key to its exact translated output key so switching apps *mid-keystroke* never leaks a mismatched `KeyUp`.

### 4. Native Driver Guarantees (`rimless-driver`)

- **Non-blocking hooks**: OS callbacks only inspect atomic capture state and enqueue onto bounded `crossbeam_channel` via `try_send`.
- **Magic-tag loopback prevention**: Every synthetic event carries `RIMLESS_MAGIC_TAG` (`EVENT_SOURCE_USER_DATA` on macOS, `dwExtraInfo` on Windows).
- **macOS capture & injection**: Uses `SetsCursorInBackground` + `CGSetLocalEventsSuppressionInterval(0.0)`, auto-reenables on `TapDisabledByTimeout`, tracks `FlagsChanged` via device-dependent modifier masks, and emits proper `LeftMouseDragged` / `RightMouseDragged` events while buttons are held.
- **Windows capture & injection**: Swallows (`LRESULT(1)`) strictly while routing remotely, reconstructs `0xe000` extended scancodes via `LLKHF_EXTENDED`, emits `KEYEVENTF_EXTENDEDKEY` on `SendInput`, and preserves sub-notch wheel precision.
- **Coexistence & resilience**: Designed to avoid cursor flicker when running alongside remote-desktop tools (macOS Screen Sharing, RustDesk, Parsec) and to fail cleanly when encountering elevated Windows UAC / lockscreen prompts.

### 5. Headless Daemon, On-Demand Desktop UI & Diagnostics

- **Daemon (`rimless-daemon`)**: Runs headless in the background (`<15 MB` RAM) owning capture, networking, topology, and clipboard sync, and exposes a local IPC endpoint (Unix domain socket on macOS, Named Pipe on Windows).
- **Desktop UI (`apps/desktop`, Phase 3)**: Tauri v2 + React/TS system tray app providing the snap-to-edge 2D millimeter display canvas and rule editors. Closing the settings window destroys the WebView so zero browser memory stays resident.
- **Built-in CLI tooling**:
  - `rimless displays` — Inspect live EDID physical mm, logical bounds, and DPI scale.
  - `rimless diagnose` — Emit a sanitized support bundle (display topology, permissions, active NIC, LAN RTT) for bug reports.
  - `rimless bench` — Measure loopback and LAN P50/P95/P99 input latency.
