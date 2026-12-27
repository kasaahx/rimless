# ADR-003: Bidirectional KVM State Machine, 5-Layer Host Safety & Multi-Transport Routing

## Status

Accepted (v0.1.x — Phase 2.5 Core KVM Control Loop)

## Context

With Phase 2 networking (`Noise_XXpsk3` TCP/UDP) and macOS AWDL P2P (`Network.framework`) verified live across separate Wi-Fi networks (`interface: awdl0`, ~2.5 ms one-way UDP latency, 0% loss at 2000Hz), the next milestone is wiring `rimless-driver`, `rimless-topology`, and `rimless-pipeline` into `rimless-daemon` for real cross-screen keyboard & mouse control.

Taking over local OS input (`CGEventTap` / `SetWindowsHookEx`) introduces two critical engineering requirements:
1. **Deadlock-free bidirectional control**: Dual-Mac users expect Universal-Control–like peer symmetry (able to push from either machine) while still allowing explicit one-way restrictions per peer.
2. **Absolute host safety**: Even if the network drops, the remote host crashes, or the async runtime stalls, the local host's keyboard and mouse must never remain trapped.

## Decision

### 1. Symmetric Bidirectional Control Model with Deterministic Epoch Arbitration

Each peer runs an identical 3-state machine (`KvmEngine`):
- `Local`: Local HID input controls the local OS normally (`swallowing = false`).
- `Sending { epoch, remote_display_id }`: Local input is swallowed (`swallowing = true`), local cursor is hidden & disassociated, pointer motion is routed over coalesced UDP, and key/button transitions travel on the ordered TCP control channel.
- `Receiving { epoch, local_display_id }`: Incoming remote events are transformed via `ScrollPipeline` and `KeyRuleEngine` and injected locally; hitting a return edge sends `ControlFrame::Leave` to hand control back. Moving the local physical mouse/keyboard while `Receiving` immediately allows local reclaim.

Each peer configuration carries `PeerDirection::{Bidirectional, OutgoingOnly, IncomingOnly}` (default `Bidirectional`).

`ControlFrame::Enter` and `ControlFrame::Leave` carry a monotonic `epoch: u64`. If both peers cross toward each other simultaneously on the same `epoch`, deterministic tie-breaking selects the peer with the lexicographically greater `host_id` as sender; the losing peer immediately transitions to `Receiving` and flushes `ReleaseAllKeys`.

### 2. Five-Layer Fail-Safe Host Protection

To guarantee the host machine never becomes unusable under any failure mode:

1. **Layer 1 — Synchronous Hook-Level Emergency Escape (Zero Async Dependency)**:
   - Evaluated directly inside the OS input hook callback (`CGEventTap` / Win32 hook) using lock-free atomic state (`EmergencyEscapeTracker`).
   - Triggered by **`Ctrl + Option(Alt) + Esc`** OR **triple-pressing `Esc` within 1.5 s** while `swallowing == true`.
   - Synchronously executes `swallowing.store(false, SeqCst)` and `restore_local_cursor()` (`CGAssociateMouseAndMouseCursorPosition(true)` + `CGDisplayShowCursor`) inside the callback thread before returning, and flags `emergency_triggered` so the daemon sends `ReleaseAllKeys` to the peer.
   - Never forwarded to the remote host and cannot be disabled by config.
2. **Layer 2 — Hook-Level Atomic Heartbeat Watchdog**:
   - The daemon updates an atomic monotonic timestamp (`last_healthy_ms`) on every `ControlFrame::Pong`.
   - On every input event while `swallowing == true`, the hook callback checks `now_ms - last_healthy_ms > watchdog_timeout_ms` (default `1200 ms` on IP, `1500 ms` on AWDL). On expiration, the hook immediately disengages swallowing and restores the cursor even if the async runtime is stalled.
3. **Layer 3 — Shake to Recall (`ShakeDetector`)**:
   - Rapid horizontal back-and-forth mouse movement (`>= 5` reversals within `450 ms`) snaps control back to `Local` and releases all held remote inputs via `StuckKeyGuard`.
4. **Layer 4 — Process Lifecycle Cleanup**:
   - `CaptureHandle::Drop` disables the event tap, stops its runloop, and calls `restore_local_cursor()`.
   - A global `std::panic::set_hook` and `Ctrl+C` / `SIGTERM` handler unconditionally restore cursor association and visibility.
5. **Layer 5 — Optional Testing Safety Valve (`--auto-release-secs`)**:
   - Hook-enforced absolute deadline automatically returns control to `Local` after `N` seconds for risk-free initial testing on new hardware.

### 3. macOS Native Driver Completeness

- **Cursor Disassociation**: Entering remote control calls `CGAssociateMouseAndMouseCursorPosition(false)` + `CGDisplayHideCursor`; returning calls `CGAssociateMouseAndMouseCursorPosition(true)` + `CGDisplayShowCursor` + `CGWarpMouseCursorPosition`.
- **Modifier Flag Synthesis in `MacInjector`**: Tracks held modifier keys and applies accurate `CGEventFlags` (`Command`, `Control`, `Option`, `Shift`, `CapsLock`, `Fn`) on every injected keyboard, mouse button, and scroll event, emitting `CGEventType::FlagsChanged` for modifier key transitions so shortcuts like `Cmd+C`, `Cmd+Tab`, and `Cmd+Click` work natively.
- **Display-Clamped Relative Motion**: Clamps injected cursor coordinates to the union of active local displays and surfaces edge hits for `Leave` transitions.
- **macOS Foreground App Detection**: Queries `NSWorkspace.sharedWorkspace.frontmostApplication.bundleIdentifier` (falling back to `localizedName`) so App-Aware key rules work on macOS targets as well as Windows.

### 4. Multi-Transport Routing (`TransportManager`) & Persistent Config

- Configuration persists at `~/.config/rimless/config.json` (overridable via `--config`), storing a stable `host_id`, X25519 `StaticKeypair`, per-peer `PeerDirection` / layout side / millimeter offsets, safety parameters, and `[transport]` policy (`mode: auto | manual`, ordered `priority` list across `awdl`, `lan`, `direct`, with future slots for `wired`, `wifi_direct`, `bluetooth`).
- `rimless-daemon` runs an automatic reconnect loop (disableable with `--once`) so sleep/wake, Wi-Fi switches, or peer restarts recover seamlessly without restarting the daemon.
- `rimless-daemon` IPC contract (Phase 3) will expose JSON-RPC over Unix Domain Socket / Named Pipe so either a native macOS SwiftUI frontend or cross-platform Tauri v2 frontend can attach without changing the daemon core.
