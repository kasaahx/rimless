# ADR-002: Transport Abstraction & macOS AWDL P2P Backend

## Status

Accepted (v0.1.x — Phase 2 Transport Extension)

## Context

Rimless's initial Phase 2 network stack (`rimless-net`) assumes both peers are mutually reachable over standard LAN IP (mDNS `_rimless._tcp.local.` + TCP control + UDP input).

In real-world enterprise environments—especially dual-Mac setups (e.g., a corporate MacBook alongside a personal MacBook)—this assumption frequently breaks down:

1. **Separate or isolated Wi-Fi networks**: The two machines may be connected to different SSIDs, or corporate Wi-Fi enforces AP Client Isolation.
2. **Corporate VPN / MDM restrictions**: Full-tunnel enterprise VPNs suppress LAN routing, and MDM/EDR policies prohibit third-party VPN/TUN virtual network adapters (such as Tailscale or WireGuard).
3. **Apple Universal Control limitations**: Apple's built-in Universal Control requires both Macs to be signed into the **same Apple ID**, which is often prohibited on corporate-managed Macs.

Meanwhile, Apple's **Continuity / Handoff / AirDrop** stack works reliably in these environments because macOS uses **BLE discovery** to wake up **AWDL (`awdl0`)**—an OS/firmware-level peer-to-peer Wi-Fi link that time-division-multiplexes the Wi-Fi radio without disconnecting either Mac from its existing Wi-Fi network.

Crucially, Apple exposes this P2P capability to third-party apps via the public C API of `Network.framework` (`nw_parameters_set_include_peer_to_peer(params, true)`), **without requiring the same Apple ID**.

## Decision

### 1. Keep Wire Protocol & Cryptography 100% Transport-Agnostic

- `rimless-proto` (`ControlFrame`, `InputDatagram`, `ReplayWindow`) and `rimless-net::crypto` (`Noise_XX` / `Noise_XXpsk3` with 6-digit pairing code and domain-separated TCP/UDP nonces) remain completely unchanged.
- Both `Ip` and `Awdl` backends speak the exact same framed wire protocol and security guarantees.

### 2. Introduce Lightweight Enum-Dispatched Transport Abstraction in `rimless-net`

Rather than threading complex generic type parameters through the daemon and benchmark layers, `rimless-net` uses internal enum dispatch (`TransportKind::{Ip, Awdl}`):

- **`TcpControlReader` / `TcpControlWriter`**: Internally wrap either `tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf}` (`Ip`) or `AwdlStreamReader` / `AwdlStreamWriter` (`Awdl`). All preamble validation, `Noise_XX` 3-way handshake, and multi-chunk AEAD framing in `tcp.rs` are shared verbatim.
- **`UdpInputSender` / `UdpInputReceiver`**: Internally dispatch raw encrypted datagrams over either `tokio::net::UdpSocket` (`Ip`) or `AwdlUdpConnection` (`Awdl`). All `encode_packet`, `decode_packet`, `ReplayWindow` anti-replay protection, and `InputCoalescer` logic in `udp.rs` are shared verbatim.
- **`PeerSession`**: Gains `transport: TransportKind` and `interface_name: Option<String>` (e.g. `Some("awdl0")`, `Some("en0")`, `Some("lo0")`) so diagnostics and benchmarks transparently report the active link.

### 3. Implement macOS AWDL P2P via Minimal C FFI Shim to `Network.framework`

On `#[cfg(target_os = "macos")]`, `crates/rimless-net/src/awdl/` compiles a small, self-contained C shim (`nw_shim.c` with `-fblocks`, linked against `-framework Network`) via `build.rs`, avoiding Swift runtime dependencies or external crates:

- **Discovery & Advertising**:
  - Responder binds a P2P TCP `nw_listener` (`include_peer_to_peer = true`, `TLS disabled`, `TCP_NODELAY = true`, `nw_service_class_responsive_data`) advertising Bonjour service `_rimless._tcp` with Rimless TXT metadata (`ver`, `id`, `name`, `os`).
  - Initiator browses `_rimless._tcp` via `nw_browser` (`include_peer_to_peer = true`) or connects directly by Bonjour service name (`nw_endpoint_create_bonjour_service`).
  - When both Macs share a LAN, macOS automatically prefers the LAN path; when on different or isolated Wi-Fi networks, macOS automatically wakes `awdl0` over BLE.

- **Bidirectional P2P UDP Input Channel Negotiation**:
  - Raw BSD `UdpSocket` cannot reliably wake or maintain `awdl0` routes. Both TCP and UDP channels must be owned by `Network.framework`.
  - After `Noise_XX` completes on the P2P TCP `nw_connection`, the responder starts a per-session P2P UDP `nw_listener` (`include_peer_to_peer = true`, `nw_service_class_signaling` for low-latency WMM QoS) and advertises its bound port in the existing `ControlFrame::UdpEndpoint { port, session_id }`.
  - The initiator reads the peer's resolved `sockaddr` (preserving IPv6 link-local `sin6_scope_id` for `awdl0`) from `nw_connection_copy_current_path` → `nw_path_copy_effective_remote_endpoint`, substitutes `port`, and opens a P2P UDP `nw_connection`.
  - **Authenticated UDP Punch-and-ACK**: To establish the responder's bidirectional UDP `nw_connection` immediately (even before either side moves the mouse), the initiator transmits periodic Noise-authenticated empty-event `InputDatagram { seq, events: [] }` punch packets until the responder authenticates one, accepts that UDP `nw_connection`, replies with an authenticated empty-event ACK, and closes the temporary UDP listener.
  - `UdpInputReceiver::recv_datagram()` transparently consumes authenticated empty-event datagrams (updating the replay window without surfacing them to upper layers or benchmark counters).

### 4. Memory Safety Across Async Apple Blocks & Tokio

`Network.framework` delivers callbacks asynchronously on a serial `dispatch_queue_t`, and cancellation (`nw_*_cancel`) completes asynchronously via `state_cancelled`.

To eliminate use-after-free races:
- Every C wrapper (`RimlessNwConn`, `RimlessNwListener`, `RimlessNwBrowser`) uses an atomic reference count: Rust holds one reference, and the `Network.framework` state handler holds one reference released **only** inside `state_cancelled`.
- One-shot send/receive completions own a single-use callback token guaranteed by `Network.framework` to fire exactly once (on success, error, or cancellation).
- Incoming stream chunks and datagrams are pushed into bounded/unbounded `tokio::sync::mpsc` channels so the dispatch queue never blocks.

### 5. macOS 15+ Local Network Privacy Support

`crates/rimless-daemon/build.rs` embeds a minimal `Info.plist` into the Mach-O `__TEXT,__info_plist` section on macOS containing:
- `NSLocalNetworkUsageDescription`
- `NSBonjourServices` (`_rimless._tcp`, `_rimless._udp`)

This ensures macOS 15+ properly presents the Local Network permission prompt instead of silently suppressing Bonjour P2P discovery.

### 6. Heartbeat & Jitter Considerations

AWDL time-division-multiplexes the Wi-Fi radio between the primary SSID and the P2P channel. Under heavy background Wi-Fi load, occasional 10–30 ms channel-switch spikes can occur. While the 64-slot `ReplayWindow` absorbs reordering seamlessly, interactive daemon sessions over AWDL should use a slightly wider heartbeat failure threshold (500–600 ms instead of 300 ms) to prevent false `StuckKeyGuard` disconnects.

## Future Extensibility

The same `TransportKind` enum and split stream/datagram abstraction cleanly accommodates a future **Classic Bluetooth RFCOMM** fallback backend for **macOS ↔ Windows** environments without LAN access, without changing `rimless-proto`, `rimless-pipeline`, `rimless-topology`, or `rimless-daemon`.

## Consequences

- **Positive**: Dual-Mac users on separate/isolated corporate Wi-Fi networks get Universal-Control-grade wireless sharing (1–3 ms typical latency, zero VPN/virtual NIC, no shared Apple ID required) using the exact same encrypted Rimless protocol.
- **Negative / Trade-offs**: Adds a ~450-line macOS-only C shim (`nw_shim.c`) built via `clang` in `build.rs`; AWDL remains macOS-to-macOS only (Windows continues using `ip` transport, with Bluetooth RFCOMM reserved for future cross-OS offline fallback).
