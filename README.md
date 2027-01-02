# Rimless

English · [简体中文](README.zh-CN.md)

**One keyboard and mouse for Mac and Windows.** Put a Windows monitor above a MacBook beside a portrait display. Move right near the top to reach Windows, or lower down to reach the MacBook. Your keyboard follows the pointer. Share text, images and files over LAN without a cloud account or video streaming.

**Download [v0.2.0-beta.6](https://github.com/kasaahx/rimless/releases/tag/v0.2.0-beta.6)** · [Mac (Apple silicon)](https://github.com/kasaahx/rimless/releases/download/v0.2.0-beta.6/Rimless_0.2.0-beta.6_arm64.dmg) · [Mac (Intel)](https://github.com/kasaahx/rimless/releases/download/v0.2.0-beta.6/Rimless_0.2.0-beta.6_x86_64.dmg) · [Windows x64](https://github.com/kasaahx/rimless/releases/download/v0.2.0-beta.6/Rimless_0.2.0-beta.6_x64-setup.exe) · [All releases and checksums](https://github.com/kasaahx/rimless/releases)

These beta builds are unsigned and the Mac builds are not notarized. **0.2.0-beta.6 uses protocol 6.** Upgrade both computers together. Check **General** on each computer and follow the [upgrade notes](CHANGELOG.md) if you previously used an older version.

## Three computers, four displays

![The upper part of the portrait display’s right edge leads to Windows and the lower part to the MacBook. Both green displays belong to one PC.](docs/images/rimless-layout-en.png)

Arrange display groups on the millimeter canvas in **Desk Layout**. Orange lines preview where you can cross. Each display has its own edges. Displays on one computer move together, so change their relative positions in that computer’s display settings.

![Illustration of moving the pointer, copying text and sending a file between Mac and Windows](docs/images/sharing.gif)

## Connect two computers

1. Install **Rimless** on each computer and open it. On macOS, drag the app from the DMG to Applications first. On Windows, choose either the MSI or the setup EXE. For a source build, see [Building and checking releases](docs/RELEASING.md).
2. Connect both computers to the same local network. Check **System** for permissions. On macOS, allow Accessibility, Input Monitoring and local network access when prompted. On Windows, allow Rimless through the firewall on your trusted network.
3. In **Devices & Links**, either match the six-character pairing code for automatic LAN discovery or connect by IP (entering the remote device's pairing code once if they differ). Verify the device names and security codes, then approve the request. Once paired, trusted peers reconnect automatically via their pinned X25519 static keys even if you later change or randomize your pairing code.
4. Open **Desk Layout** and drag each computer's display group into its real physical position, preview the orange crossing seams, and click **Save & Sync**. Press Esc three times to recall control.

Press **Ctrl+Alt+P** (Control+Option+P on Mac) or use the sidebar or tray menu to pause and resume sharing on this computer. Pausing returns control locally, cancels transfers and stops clipboard sync while keeping connections open. The pause setting survives restarts. Change the shortcut under **Keyboard & Input**.

Closing settings keeps sharing active. Click the tray or menu bar icon to reopen settings. Right-click it to switch directly to a connected device, copy your pairing code, lock the cursor, stop sharing, or choose **Quit Rimless and stop sharing** to close both processes.

## How do you configure a multi-monitor desk?

These are documented setup workflows, not performance benchmarks.

| Tool | How you define crossings |
| --- | --- |
| [Rimless](crates/rimless-topology/src/graph.rs) | Move display groups on a millimeter canvas, preview individual display edges and sync the layout. |
| [Synergy 1 / 3](https://support.symless.com/hc/en-us/articles/51545616912145-Arranging-your-computers-in-Synergy) | Monitors on one computer form a single surface. Synergy 1 also supports [edge ranges in a configuration file](https://support.symless.com/hc/en-us/articles/35726025831697-Multiple-monitor-and-custom-monitor-positioning-support). |
| [Deskflow](https://github.com/deskflow/deskflow/blob/master/docs/Configuration.md) | Define screen links on the server. Configuration files can map different ranges of one edge to different computers. |
| [Barrier](https://github.com/debauchee/barrier#usage) | Place clients in the server layout and match screen names to client names. |

## Find a setting

![Desk Layout preview with three computers. Orange edges show where the pointer can cross.](docs/images/desk-layout.png)

| Page | What you can change |
| --- | --- |
| Devices & Links | View device connection topology, randomize or edit your pairing code, connect nearby or by IP, rename devices, set per-peer control direction, file sharing, and on-demand window grab permissions. |
| Desk Layout | Arrange color-coded display groups on a millimeter canvas (multiple monitors of the same computer move together), preview crossing seams, and save & sync atomically. |
| Crossing Behavior | Choose edge crossing resistance or hold-modifier crossing, dead corners, fullscreen protection, incoming file download folder, and lock synchronization. |
| Clipboard | Configure cross-machine clipboard sync direction and size limits, persistent cross-device clipboard history, popup shortcut (`Shift+Cmd+V` / `Ctrl+Shift+V`), and privacy ignored-app rules. |
| Keyboard & Hotkeys | Switch between Key Type, Key Position, and Custom modifier presets globally or per device, configure cross-OS chords, and press-to-record global hotkeys (including remote window grab `Ctrl+Alt+G`). |
| Pointer & Trackpad | Tune pointer speed multiplier, mouse wheel and trackpad scroll profiles, discrete or continuous trackpad gestures (globally or per device), pointer speed normalization, and shake-to-recall. |
| Activity & Logs | Inspect structured filterable logs with expandable Key-Value details, view raw text/JSON logs, or open the live pointer & keystroke translation visualizer. |
| General | Check permissions, configure login startup, tray behavior and update checks, manage the daemon, or copy redacted diagnostics. |

**File transfer.** Choose a connected device and send a regular file up to 256 MiB. Rimless encrypts the transfer and verifies its SHA-256 digest. Incoming files wait for local approval before being saved to your configured download folder (`Downloads/Rimless` by default). To automatically send copied files or accept incoming files without a prompt, enable the per-device switches in **Devices & Links**. Replacing a device key clears those authorizations. The 1–64 MiB clipboard limit applies to each copied file. Text and image sync has its own switch.

## How it runs

The desktop installer ships one Rimless executable. It runs the tray and launches itself with `--daemon` for input handling and networking. Closing the window releases the WebView. Optional update checks in System contact GitHub Releases at most once a day while the settings window is open. Checks are off by default. Beta builds include beta releases. Downloads and installation remain manual. A standalone `rimless` CLI is also available for headless use.

- Peers discover each other over LAN mDNS. The mesh uses encrypted TCP for control, keys, clicks, and file transfer, plus coalesced UDP pointer motion. Mac-to-Mac AWDL discovery is opt-in via `start --awdl`.
- macOS multi-finger gesture modes use private Apple APIs. The desktop uses the saved gesture mode, including `off`. These modes are unsuitable for Mac App Store distribution.
- On Windows, controlling apps running as administrator may require starting Rimless with elevated privileges. Enabling login startup launches the tray at normal permissions and the engine through a separate elevated task. On macOS, a LaunchAgent starts the desktop app. Re-enable login startup once after upgrading an older service-only installation. Control of the secure desktop or sign-in screen is not guaranteed.

## Local development

From the repository root, use `scripts/dev.sh` (macOS) or `scripts/dev.ps1` (Windows PowerShell) to stop any stale local daemon and launch a fresh build with live logs:

```sh
./scripts/dev.sh                # Hot-reload desktop UI + newly built daemon (default)
./scripts/dev.sh run --pull     # Pull latest commits and run the release desktop binary
./scripts/dev.sh daemon         # Run the headless daemon in the foreground
./scripts/dev.sh ui             # Attach the dev UI to an already-running daemon
./scripts/dev.sh install        # Build and install the desktop app locally
./scripts/dev.sh stop           # Stop local Rimless daemon and desktop app
```

On Windows PowerShell, use `.\scripts\dev.ps1` with `-Pull` / `-Release` flags (run `.\scripts\dev.ps1 -Help` for all options).

## Command line

From the repository root, build the standalone CLI with `cargo build --release -p rimless-daemon`. The examples assume `target/release` is on your PATH. Skip `start` if the desktop app is already running.

```sh
rimless start                   # Runs in the foreground using the saved configuration
# Run the following in a second terminal
rimless status
rimless pause
rimless resume
rimless displays
# Set PEER_ID to the host ID shown by status before approving or sending
rimless approve "$PEER_ID"       # Verify the pending request on both computers first
rimless send-file ./notes.txt --target "$PEER_ID"
rimless logs --limit 50
rimless diagnostics
rimless stop
```

Use the desktop pairing screen or `start --pair-code` with six case-sensitive ASCII letters or digits on each machine. A code passed on the command line may remain in shell history. Avoid posting raw status output, which includes the pairing code.

For a public bug report, use **System & Help → Copy Redacted Diagnostics** or `rimless diagnostics` with the updated daemon. Keep raw logs, status and configuration private. If you posted a report from an earlier version, [review the security guidance](SECURITY.md).

## Platform Scope

Linux and Wayland support are outside the current v0.x scope.

## Workspace Layout

- `crates/rimless-proto` — Cross-platform input events, `bincode` wire framing, and 64-slot anti-replay window.
- `crates/rimless-topology` — Physical millimeter display graph, edge projection, `StuckKeyGuard`, and `ShakeDetector`.
- `crates/rimless-pipeline` — Source-aware scroll pipeline and 4-stage cross-OS keymap & IME chord engine.
- `crates/rimless-net` — `Noise_XX` encryption, TCP control/clipboard transport, 1ms coalesced UDP input channel, LAN mDNS, macOS AWDL P2P C shim, and benchmark suite.
- `crates/rimless-driver` — Native macOS (`CGEventTap`, `MultitouchSupport`, `NSPasteboard`, EDID) and Windows (`WH_KEYBOARD_LL`/`WH_MOUSE_LL`, `SendInput`, EDID registry, cursor hiding, PNG clipboard) drivers.
- `crates/rimless-daemon` — Headless daemon, symmetric P2P `PeerHub`, local IPC (Unix socket / Windows Named Pipe), and CLI.
- `apps/desktop` — Tauri v2 lightweight system tray + on-demand React/TypeScript/SVG desk layout & Keymap/IME Studio.

## Documentation

- [Building and checking releases](docs/RELEASING.md)
- [Architecture](docs/ARCHITECTURE.md)
- [Wire Protocol](docs/PROTOCOL.md)
- [Core Architecture Decisions (ADR-001)](docs/ADR/001-core-decisions.md)
- [macOS AWDL P2P Transport (ADR-002)](docs/ADR/002-macos-awdl-p2p-transport.md)
- [KVM Session Safety & Routing (ADR-003)](docs/ADR/003-kvm-session-safety-and-routing.md)
- [Security Policy](SECURITY.md)
- [Contributing](CONTRIBUTING.md)

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE).
