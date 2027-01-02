# Changelog

## 0.2.0-beta.7 — protocol 6

### Upgrading from 0.2.0-beta.6

- **Protocol 6 compatible:** `0.2.0-beta.7` stays fully compatible with `0.2.0-beta.6` (upgrading both computers is recommended to receive all clipboard deduplication, full-resolution capture, and discovery improvements). Existing trusted peers, pairing codes, desk layouts, and preferences carry over automatically.

### Highlights

- **Pixel-level PNG deduplication & third-party clipboard coexistence:** Replaces raw container-byte hashing with streaming canonical decoded RGBA pixel SHA-256 across both `ClipboardSync` and `ClipboardHistoryStore`, eliminating duplicate rows and ping-pong echoes when OS pasteboards or third-party sync tools re-encode screenshots across `RGB`/`RGBA`, zlib levels, or PNG metadata chunks. Also prioritizes bitmap pixels over single temporary image files, deduplicates cross-format PNG echoes, and promotes genuine ephemeral cache PNGs into image entries while keeping regular temp files eligible for file sync.
- **Native Quick Look, popup placement & hover preview controls:** Pressing **Space** on a clipboard image (or clicking **View full image** on the remote-grab toast) opens macOS native `QLPreviewPanel` (**Esc** / **Space** closes immediately and restores focus) or Windows' default image viewer. Adds configurable **Popup Position** (**At Cursor** / **Screen Center** on the active monitor) and **Hover Auto-Preview** toggle in **Clipboard**, places the local host tab first labeled **Local**, and clarifies Windows shortcut hints (`Alt+P`, `Shift+Enter`, `Alt+Del`).
- **Native full-resolution window & full-screen capture:** Defaults `rimless grab`, hotkey, tray, and UI captures to native full resolution (Retina / 4K, with bilinear downscaling when `--max-width` is specified or auto-fallback above 16 MiB) and adds **Grab full screen** actions in the tray submenu and **Devices & Links**.
- **Smarter LAN discovery & trusted-only auto-dial:** Auto-dials trusted peers by default (avoiding background dial spam to untrusted nearby machines unless explicitly connecting or during a pairing-code probe window), updates live mDNS advertisements after host rename, cleans up ghost connecting entries, and adds a manual **Refresh** scan action in **Devices & Links**.

## 0.2.0-beta.6 — protocol 6

### Upgrading from 0.2.0-beta.5 or earlier

- **Protocol 6 requires upgrading both computers together.** Protocol 6 introduces extensible TLV+CBOR control framing and capability negotiation so future additive features can roll out cleanly without breaking older clients. Existing trusted peers, pairing codes, desk layouts, and preferences carry over automatically—no re-pairing is needed.

### Highlights

- **Cross-machine clipboard history & native popup:** Adds privacy-filtered (`ConcealedType` / `ExcludeClipboardContentFromMonitorProcessing` / secure-input / configurable ignored-app list) persistent clipboard history that works offline and syncs source host + app provenance across Mac and Windows. Includes a fast native-shell popup (`Shift+Cmd+V` / `Ctrl+Shift+V`) with floating preview popover, adaptive window height, pinned items, instant auto-paste, third-party clipboard echo guard, and a dedicated **Clipboard** settings tab (side navigation organized into 3 clear groups).
- **On-demand remote window context pull (Protocol 6):** Press **Ctrl+Alt+G** (customizable), click **Grab window** in **Devices & Links** or the tray submenu, or run `rimless grab --json` to pull a single active-window PNG + metadata from an explicitly authorized peer straight into your local clipboard and history. Disabled by default per peer, guarded by 6 privacy gates (peer authorization, pause state, lock screen, secure input, ignored apps, and lazy screen-capture permission with zero startup prompts).
- **Pointer speed multiplier & cross-OS scaling:** Adds configurable global and per-peer `pointer_speed` multiplier alongside normalized cross-OS / mixed-DPI pointer scaling in **Pointer & Trackpad**.
- **AI-friendly CLI & built-in Skill:** Expands the multi-call `rimless` CLI with structured `--json` subcommands for `clipboard`, `grab`, `allow-grab`, `activity`, `keymap`, `safety`, and `skill print` (shipping `docs/skills/rimless/SKILL.md`), plus one-click elevated restart on Windows.

## 0.2.0-beta.5 — protocol 5

### Upgrading from 0.2.0-beta.4

- **Protocol 5 compatible:** `0.2.0-beta.5` remains compatible with `0.2.0-beta.4`, though upgrading both computers together is recommended to receive all clipboard and macOS input fixes. Existing trusted peers, pairing codes, desk layouts, and preferences carry over automatically.

### Highlights

- **Clipboard sync timing & policy fixes:** Snapshots the clipboard change counter synchronously on resume so immediate post-resume copies are never dropped; retries empty revisions briefly when macOS apps clear and publish pasteboard data under the same change counter; and allows re-syncing identical text copied after pausing or changing direction policies.
- **macOS input & third-party remapper compatibility:** Places the macOS HID `CGEventTap` at the tail so third-party remappers (such as Logi Options+) apply modifier flags before capture, and handles synthetic `FlagsChanged` events without hardware side bits or modifier keycodes.
- **Identity, reset & device list polish:** Fresh device identities use a 16-character public-key fingerprint `host_id`; adds 3-tier reset & uninstall actions in **General**; keeps offline trusted peers listed as offline instead of reappearing as nearby available devices; separates system logs from the live input monitor with coalesced gestures, OS key labels, and stale dial error cleanup.
- **Automated stability & driver testing infrastructure:** Adds isolated virtual-driver multi-process regression, UDP fault, clipboard, 16 MiB concurrent transfer, and paced endurance suites (`tests/`), alongside native Windows self-test and macOS live-desktop/system-gesture verification.

## 0.2.0-beta.4 — protocol 5

### Upgrading from 0.2.0-beta.3 or earlier

- **Protocol 5 requires upgrading both computers together.** Existing trusted peers, pairing codes, desk layouts, and preferences carry over automatically—no re-pairing is needed.
- **Versioned config migration (`v0 -> v1`):** On first launch, Rimless backs up your previous `config.json` to `config.v0.bak.json`, moves your device cryptographic keypair into a dedicated `identity.json` (`0600`), cleans up obsolete fields, and protects future config schemas from being overwritten by older builds.

### Highlights

- **Redesigned 7-tab desktop UI & native tray submenus:** Opens on **Devices & Links**, adds top-level Global / per-device scope switching for **Keyboard & Hotkeys** and **Pointer & Trackpad**, macOS overlay titlebar, and native aligned tray menus with per-device actions (Switch, Send File, Pause/Resume) and Restart Service.
- **Simpler edge crossing:** Streamlined into two clear modes—push across edge (`0 / 120 / 300 px` resistance tiers) or hold-modifier crossing (enforced in both directions)—with real macOS & Windows live modifier state tracking.
- **macOS input & gesture fixes:** Dynamic user-space IOHID CapsLock handling + native `SymbolicHotKey` input source switching (fixes CJK IME lockups), captures synthetic embedded modifier flags from third-party mouse drivers (such as Logi Options+ side buttons), and prevents two-finger swipe false triggers on Notification Center.
- **Windows driver & clipboard overhaul:** Replaced `arboard` with native macOS/Windows clipboard bridges (preserving UTF-8 filenames, HTML, and PNG/DIB images) and moved Windows cursor hiding into the existing hook message loop (removing the 60 Hz background thread).
- **Hardened stability, pairing & file transfers:** Unified mutual `pair_proof` handshake, progressive auth backoff, immediate 8 s stale-link eviction after sleep, atomic config writes, clipboard backpressure isolation, unilateral peer revocation sync, persistent remote-paused indicators, and unified UI/tray preferences in `config.json`.

## 0.2.0-beta.3 — protocol 4

- The desktop waits for two failed polls before showing the service as offline and avoids overlapping activity requests.
- Windows retries busy IPC pipes briefly, bounds startup waits and reserves more stack space for CLI startup.
- Enable automatic update checks in System to see new GitHub releases while settings are open. Downloads remain manual.

## 0.2.0-beta.2 — protocol 4

- The macOS application menu now shows Rimless when launched directly from the release executable.
- Upgrade both computers together. Protocol 4 requires a compatible peer.
- Reconnects skip connected peers and back off after failed attempts. Background retries no longer show manual connection alerts.
- Update links now open the kasaahx/rimless releases page. On macOS, disable login startup in the previous app before upgrading, then re-enable it and recheck Accessibility and Input Monitoring permissions in the new app.

## 0.2.0-beta.1 — protocol 3

### Upgrading from 0.1.1

1. Pause sharing and fully quit Rimless on **each** computer. Closing the settings window leaves the service running. Stop any standalone CLI daemon too.
2. Install the same beta on both computers, then check **System & Help → Version and updates**. Protocol 3 cannot connect to protocol 1. A direct connection to an old listener may close before the listener reports its version.
3. Keep the existing configuration. Device identity, trusted peers, layout, hotkeys and file sending preferences carry over. Existing peers need local confirmation for incoming files unless you explicitly allow automatic receipt. A changed device key requires verification again.
4. Recheck system permissions, enable sharing, and test both crossing directions. If upgrading a legacy service-only installation, disable and re-enable login startup once. To roll back, quit both copies and restore the older build on both computers together.

### Changes

- File transfers now wait for recipient approval and report completion after the receiver verifies and saves the file.
- Key and button transitions use ordered delivery. Edge switching supports a quick return across the same seam, and the layout remembers offline displays.
- Nearby incompatible devices show the remote protocol version and which computer needs updating. Manual update checks open the project’s GitHub Releases page in the default browser.
- Diagnostics omit device identifiers, addresses, paths, pairing and security codes, clipboard data, file names and raw logs. Older diagnostic reports can include a pairing code. See [Security](SECURITY.md) before filing a bug.
- Headless tests can exchange control frames with capture, injection, cursor changes and lock synchronization disabled.
