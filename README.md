# Rimless

**One desk, zero borders.** An open-source, low-latency software KVM for **macOS** and **Windows**, written in Rust.

Rimless treats every **physical display**—not just every computer—as a first-class tile on a shared millimeter-scale canvas, bringing Universal Control–style spatial arrangement, source-aware scroll handling, and app-aware cross-OS shortcut mapping to mixed macOS + Windows desks.

## Core Capabilities (v0.1 Roadmap)

- **Per-Display Physical Topology**: Reads monitor EDID physical dimensions (mm) and per-monitor DPI so displays from different hosts can be freely interleaved (e.g. a Mac display placed *between* two Windows monitors) without dead zones or jump offsets.
- **Source-Aware Scroll Pipeline**: Distinguishes continuous trackpad pixel scrolling from notched mouse wheel detents, with independent per-host direction, speed, and fractional remainder accumulation.
- **App-Aware Cross-OS Key Mapping**: Translates `Cmd ↔ Ctrl` shortcuts seamlessly across macOS and Windows while automatically preserving native shortcuts inside terminals and IDEs (`WindowsTerminal`, `Code`, `iTerm2`, etc.).
- **Deterministic Stuck-Key Guard & Shake to Recall**: Tracks pressed physical keys and automatically releases held inputs on screen leave, 300ms heartbeat timeout, or sleep—plus rapid mouse shake to snap control back to the primary screen, Cursor Lock, and Game Mode.
- **Native Low-Latency Hooks & Direct LAN/Tailscale**: Direct macOS CoreGraphics EventTap and Windows Win32 low-level hooks—no `rdev`/`enigo` wrappers—paired with 1ms UDP input coalescing, `Noise_XX` end-to-end encryption, mDNS discovery, and preferred-NIC / Tailscale direct IP fallback.
- **Built-In Diagnostics & Benchmarks**: Headless `<15 MB` Rust daemon with on-demand Tauri v2 UI, plus `rimless displays`, `rimless diagnose`, and `rimless bench` for verifiable latency and low-friction issue reporting.

## Non-Goals

To keep the codebase lean and maintainable, Rimless explicitly avoids:

- Linux / Wayland support in v0.x (use [Lan Mouse](https://github.com/feschber/lan-mouse) for Wayland-first desks).
- Remote video streaming / remote desktop.
- Cloud accounts or cloud relays (LAN / Tailscale direct only).
- General-purpose game macro / auto-clicker scripting.

## Workspace Layout

- `crates/rimless-proto` — Platform-agnostic input events, wire frames, and protocol constants.
- `crates/rimless-topology` — Physical millimeter display graph, edge projection, stuck-key guard, and shake-to-recall detection.
- `crates/rimless-pipeline` — Per-host/source scroll pipeline and app-aware shortcut rule engine.
- `crates/rimless-net` — `Noise_XX` / `Noise_XXpsk3` encryption, TCP control/clipboard transport, coalesced UDP input channel with anti-replay, mDNS discovery, and benchmark suite.
- `crates/rimless-driver` — Native macOS (CoreGraphics) and Windows (Win32) capture, injection, plain-text clipboard, display EDID, and foreground app hooks.
- `crates/rimless-daemon` — Headless background daemon and CLI diagnostics (`displays`, `monitor`, `discover`, `bench`, `serve`, `connect`).

## Quick Verification (Development)

```bash
# Run all headless unit and integration tests
cargo test --workspace

# Inspect detected physical displays (EDID mm dimensions + logical bounds + DPI)
cargo run -p rimless-daemon -- displays

# Discover peers on LAN via mDNS (pass --advertise to test local visibility)
cargo run -p rimless-daemon -- discover --advertise

# Run Phase 2 loopback benchmark (Noise_XX + TCP RTT/clipboard + coalesced UDP stress)
cargo run -p rimless-daemon -- bench
```

## Documentation

- [Architecture](docs/ARCHITECTURE.md)
- [Wire Protocol](docs/PROTOCOL.md)
- [Core Architecture Decisions (ADR-001)](docs/ADR/001-core-decisions.md)
- [Contributing](CONTRIBUTING.md)

## License

Dual-licensed under [MIT](LICENSE-MIT) or Apache-2.0.
