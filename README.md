# Rimless

**One desk, zero borders.** An open-source, low-latency software KVM for **macOS** and **Windows**, written in Rust.

Rimless treats every **physical display**—not just every computer—as a first-class tile on a shared millimeter-scale canvas, bringing Universal Control–style spatial arrangement, macOS AWDL peer-to-peer direct links, source-aware scroll handling, and flexible cross-OS keymap & IME switching to mixed macOS + Windows desks.

## Implemented Capabilities

- **Symmetric N-Host P2P Mesh (`rimless start`)**: No client/server role split—every Mac and Windows PC runs the same peer command, automatically discovers peers over LAN mDNS (`_rimless._tcp.local.`) and macOS AWDL (`_rimless-awdl._tcp`), and supports seamless 3+ host A→B→C relay handoffs (`ControlFrame::Handoff`).
- **macOS AWDL Peer-to-Peer Direct Transport**: Uses Apple's `Network.framework` (`includePeerToPeer = true`) for BLE discovery and direct 5GHz `awdl0` connections between Macs—even on separate Wi-Fi networks, without requiring the same Apple ID or any cloud relay (~2–2.5 ms one-way encrypted UDP latency, 0% loss at 2000Hz).
- **Per-Display Physical Millimeter Topology**: Reads monitor EDID physical dimensions (mm) and per-monitor DPI on both macOS (`CGDisplayScreenSize`) and Windows (`QueryDisplayConfig` + registry EDID) so displays from different hosts can be freely interleaved with physical pointer speed parity (`px/mm`), Dead Corner suppression, and adjustable seam push resistance.
- **4-Stage Cross-OS Keymap & IME Engine**:
  - Global physical remaps + independent `Mac → Windows` and `Windows → Mac` modifier matrices (e.g. `Cmd ↔ Ctrl` semantic preset or `Cmd ↔ Alt` / `Option ↔ Win` physical thumb preset).
  - Foreground-app aware terminal/IDE protection (`WindowsTerminal`, `VS Code`, `Cursor`, `iTerm`, etc. preserve native `Ctrl+C` SIGINT).
  - Configurable shortcut & IME chord rules (`Mac Ctrl+Space → Win+Space`, `Mac Ctrl+Space / CapsLock → Win Shift tap`, `Cmd+Q → Alt+F4`, `Cmd+Space → Alt+Space`, etc.) with atomic zero-stuck-key modifier handling.
- **Source-Aware Scroll & Clipboard Sync**: Distinguishes continuous trackpad pixels from notched mouse wheel detents with Windows sub-detent fractional accumulation, plus encrypted plain-text and chunked PNG image clipboard sync across all connected peers.
- **5-Layer Host Fail-Safe**: Hook-thread zero-async emergency escape (`Ctrl+Option+Esc` or `3× Esc`), atomic heartbeat watchdog (`400ms` IP / `1500ms` AWDL), `ShakeDetector` recall, `StuckKeyGuard`, `Panic`/`Drop` cursor restoration, and single active cursor hiding on both macOS and Windows.
- **Lightweight Tauri v2 Desktop App (`apps/desktop`)**: Pure Rust system tray that auto-starts the local daemon and destroys its WebView window on close—featuring a 1:1 physical millimeter drag-and-drop SVG desk canvas with 0.0 mm seam snapping, live peer/RTT health panel, **Keymap & IME Studio**, and one-click setup checklist.
- **Built-In Diagnostics & Benchmarks**: `rimless displays`, `rimless status`, `rimless diagnose`, `rimless bench`, and cross-platform `rimless install-service` (macOS LaunchAgent + Windows Firewall & elevated logon task).

## Platform Notes & Transparency

- **macOS Permissions**: Input capture/injection requires macOS Accessibility permission (`System Settings -> Privacy & Security -> Accessibility`). Peer discovery requires Local Network permission.
- **Optional macOS Multi-Finger Gestures**: `--gesture-mode multitouch|multitouch-dock` uses undocumented Apple APIs (`MultitouchSupport.framework`, `CoreDockSendNotification`, private `CGEvent` fields). Gesture forwarding defaults to `off` in `config.json` and cannot be distributed via the Mac App Store.
- **Windows UIPI**: Windows blocks synthetic `SendInput` into elevated (Administrator) windows unless Rimless runs elevated (handled automatically by `rimless install-service --apply` via an elevated Task Scheduler logon task).

## Planned Roadmap

- Display hot-plug & sleep/wake automatic topology re-enumeration
- Game Mode (automatic fullscreen crossing suppression) & hold-modifier-to-cross gating
- Event-driven foreground app hooks (`NSWorkspace` notifications / `SetWinEventHook`) replacing 300ms polling
- Desktop UI controls for per-host scroll profiles & shared IPC schema crate

## Non-Goals

- Linux / Wayland support in v0.x (use [Lan Mouse](https://github.com/feschber/lan-mouse) for Wayland-first desks).
- Remote video streaming / remote desktop.
- Cloud accounts or cloud relays.

## Workspace Layout

- `crates/rimless-proto` — Cross-platform input events, `bincode` wire framing, and 64-slot anti-replay window.
- `crates/rimless-topology` — Physical millimeter display graph, edge projection, `StuckKeyGuard`, and `ShakeDetector`.
- `crates/rimless-pipeline` — Source-aware scroll pipeline and 4-stage cross-OS keymap & IME chord engine.
- `crates/rimless-net` — `Noise_XXpsk3` encryption, TCP control/clipboard transport, 1ms coalesced UDP input channel, LAN mDNS, macOS AWDL P2P C shim, and benchmark suite.
- `crates/rimless-driver` — Native macOS (`CGEventTap`, `MultitouchSupport`, `NSPasteboard`, EDID) and Windows (`WH_KEYBOARD_LL`/`WH_MOUSE_LL`, `SendInput`, EDID registry, cursor hiding, PNG clipboard) drivers.
- `crates/rimless-daemon` — Headless daemon, symmetric P2P `PeerHub`, local IPC (Unix socket / Windows Named Pipe), and CLI.
- `apps/desktop` — Tauri v2 lightweight system tray + on-demand React/TypeScript/SVG desk layout & Keymap/IME Studio.

## Quick Start

```bash
# Run all workspace tests
cargo test --workspace

# Start symmetric P2P mesh daemon on every Mac & Windows PC
# (Uses the CSPRNG pair_code saved in 0600-protected config.json, or pass --pair-code once to sync)
cargo run --release -p rimless-daemon -- start --pair-code 849201 --gesture-mode multitouch

# Inspect live mesh status, displays, or run encrypted network benchmarks
rimless status
rimless diagnose
rimless bench

# One-command auto-start & firewall setup
./scripts/setup-macos.sh            # macOS (builds, signs, prompts Accessibility, installs LaunchAgent)
.\scripts\setup-windows.ps1         # Windows elevated PowerShell (builds, adds private/domain firewall rule + elevated logon task)

# Launch the Tauri v2 tray & 2D millimeter layout UI
cd apps/desktop && pnpm install && pnpm tauri dev
```

## Documentation

- [Architecture](docs/ARCHITECTURE.md)
- [Wire Protocol](docs/PROTOCOL.md)
- [Core Architecture Decisions (ADR-001)](docs/ADR/001-core-decisions.md)
- [macOS AWDL P2P Transport (ADR-002)](docs/ADR/002-macos-awdl-p2p-transport.md)
- [KVM Session Safety & Routing (ADR-003)](docs/ADR/003-kvm-session-safety-and-routing.md)
- [Security Policy](SECURITY.md)
- [Contributing](CONTRIBUTING.md)

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE).
