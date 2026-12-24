# Architecture

## Design Priorities

1. **Zero perceived input lag**: Dedicated non-blocking hook callbacks feeding a UDP input path with high-polling-rate coalescing.
2. **Physical display parity**: Every monitor is modeled independently in millimeters (`mm`) on a shared 2D canvas, decoupling logical DPI scaling from physical desk geometry.
3. **Fail-safe input reliability**: No stuck modifier keys, no runaway cursor loops, and automatic recovery from macOS `CGEventTap` timeouts or network drops.
4. **Testability first**: Core protocol, topology math, and input transformation live in pure-Rust crates with full headless test coverage.

## Crate Dependency Graph

```text
                ┌──────────────────┐
                │  rimless-daemon  │  (CLI, networking, IPC, runtime wiring)
                └───────┬──────────┘
         ┌──────────────┼──────────────┬────────────────┐
         ▼              ▼              ▼                ▼
┌─────────────────┐ ┌───────────┐ ┌──────────┐ ┌────────────────┐
│rimless-topology │ │rimless-   │ │rimless-  │ │ rimless-driver │
│(EDID graph,     │ │pipeline   │ │proto     │ │(macOS CG /     │
│ stuck-key guard,│ │(scroll +  │ │(events,  │ │ Win32 hooks,   │
│ shake recall)   │ │ app-aware │ │ framing) │ │ EDID, fg app)  │
└────────┬────────┘ │ keymap)   │ └────▲─────┘ └───────┬────────┘
         └──────────┴─────┬─────┘      │               │
                          └────────────┴───────────────┘
```

## Key Subsystems

### 1. Per-Display Physical Topology (`rimless-topology`)

Traditional software KVMs model each host as a single rectangular bounding box, making interleaved multi-monitor layouts impossible and causing vertical jumps between mismatched DPIs.

Rimless models each monitor as a `DisplayNode`:
- `host_id` & `display_id`
- `logical_rect`: OS logical coordinate box (`x, y, width, height`)
- `dpi_scale`: monitor scale factor
- `physical_mm`: real screen width and height in millimeters (from `CGDisplayScreenSize` on macOS, EDID / DPI fallback on Windows)
- `canvas_origin_mm`: user-placed top-left position on the unified 2D desk canvas (in mm)

When a pointer hits an outer edge of a local display:
1. The hit coordinate along the edge is converted to its **physical millimeter offset** on the canvas.
2. Any adjacent display from another host whose opposing edge overlaps that millimeter span (outside configured dead-corner margins) becomes the target.
3. The millimeter coordinate is projected back into the target display's **logical pixel coordinates**.

### 2. Source-Aware Scroll & App-Aware Key Pipeline (`rimless-pipeline`)

- **Scroll**: Carries `ScrollSource::{MouseWheel, Trackpad}` and `ScrollUnit::{Line, Pixel}`. Each target host applies independent inversion, multiplier, and sub-pixel/sub-detent remainder accumulation so fractional trackpad deltas are never truncated to zero on Windows.
- **Keymap**: Applies a 3-stage pipeline:
  1. Physical key remap (e.g. `CapsLock -> ControlLeft`)
  2. OS semantic shortcut translation (`macOS <-> Windows` `Super <-> Control`)
  3. Foreground app exceptions (e.g. preserve native `Control+C` inside `WindowsTerminal`, `iTerm2`, `Code`, `Alacritty`, `WezTerm`, `Ghostty`)

### 3. Native Driver Guarantees (`rimless-driver`)

- **Magic-tag loopback prevention**: All synthetic events carry `RIMLESS_MAGIC_TAG` (`0x5249_4D4C_5353_0001`). Hook callbacks drop or bypass tagged events atomically with zero race conditions.
- **macOS invisible capture**: Uses private `SetsCursorInBackground` connection property + `CGSetLocalEventsSuppressionInterval(0.0)` and handles `TapDisabledByTimeout` by re-enabling immediately.
- **macOS per-key modifier tracking**: Tracks `FlagsChanged` via device-dependent modifier masks rather than comparing the aggregate `CGEventFlags` bitmask.
- **Windows extended scancodes**: Reconstructs `0xe000` prefix from `LLKHF_EXTENDED` on capture and emits `KEYEVENTF_EXTENDEDKEY` on `SendInput`.
- **Windows hook return polarity**: Returns `CallNextHookEx` to pass local events through and `LRESULT(1)` **only** when actively swallowing input routed to a remote host.

### 4. Deterministic Stuck-Key Guard (`rimless-topology::StuckKeyGuard`)

Every `Pressed` key forwarded to a remote host is recorded in a bounded key set. Any `Leave`, heartbeat timeout, sleep event, or `ShakeToRecall` trigger produces synthetic `Released` events for every remaining held key.
