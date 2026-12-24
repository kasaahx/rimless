# Wire Protocol (v1 Draft)

## Transport Split

| Channel | Transport | Purpose | Characteristics |
| :--- | :--- | :--- | :--- |
| **Input** | UDP | Mouse moves, clicks, scrolls, key presses/releases | Lowest latency, no head-of-line blocking, 1ms coalescing, sliding-window anti-replay |
| **Control & Bulk** | TCP | Handshake, topology sync, foreground app updates, clipboard, heartbeats | Ordered, reliable, length-prefixed framing |

## Discovery, Network Selection & Multi-Transport Backends

- **LAN IP backend (`ip`, macOS & Windows)**:
  - Zero-config LAN discovery via `mDNS` (`_rimless._tcp.local.`).
  - Users can pin a preferred network interface or address (e.g. Ethernet over Wi-Fi) and configure direct peer IP fallback for routed networks where multicast mDNS is unavailable.
- **macOS AWDL P2P backend (`awdl`, macOS ↔ macOS)**:
  - Uses Apple's `Network.framework` with `includePeerToPeer = true` over Bonjour `_rimless-awdl._tcp` (distinct from LAN mDNS `_rimless._tcp.local.` to prevent cross-transport handshake collisions).
  - Automatically discovers nearby Macs via BLE and establishes a direct 5GHz peer-to-peer Wi-Fi (`awdl0`) link **without requiring the same Wi-Fi network, same Apple ID, or any VPN/virtual NIC**, while preferring standard LAN automatically when both Macs share a network.
  - Carries the exact same `Noise_XX` handshake, TCP `ControlFrame` channel, and UDP `InputDatagram` channel (`nw_service_class_signaling` QoS). During session setup, the initiator sends Noise-authenticated empty-event `InputDatagram` punch packets to the responder's negotiated P2P UDP listener until an authenticated empty-event ACK is returned, establishing bidirectional UDP flow state over `awdl0`. See [ADR-002](ADR/002-macos-awdl-p2p-transport.md).

## Protocol Versioning & Encryption

- Every TCP control frame begins with a 4-byte magic prefix (`b"RMLS"`) and a big-endian `u16` protocol version (`PROTOCOL_VERSION = 1`).
- **Session encryption**: `Noise_XXpsk3_25519_ChaChaPoly_SHA256` (or `Noise_XX_25519_ChaChaPoly_SHA256` in unauthenticated SAS mode, via `snow`), binding `RMLS || PROTOCOL_VERSION` as the Noise prologue and deriving a 32-byte PSK from the 6-digit pairing code. TCP control chunks use nonces `0 .. (1 << 62) - 1` (transparently chunked at `<= 65,500` plaintext bytes per Noise message), while UDP input datagrams use domain-separated nonces `(1 << 62) | seq` with wire header `[u32 be session_id][u64 be seq][ciphertext]`. No cloud accounts or external PKI required.
- **UDP anti-replay**: Every `InputDatagram` carries a 64-bit monotonic `seq` validated against a 64-packet sliding replay window (`ReplayWindow`) so minor Wi-Fi packet reordering does not drop valid pointer movement. Receivers check `ReplayWindow::would_accept(seq)` before AEAD verification and commit `ReplayWindow::check_and_accept(seq)` only after ChaCha20-Poly1305 authentication succeeds, preventing spoofed sequence numbers from advancing the window.

## Input Coalescing & Fail-Safe Heartbeats

- **High-polling-rate coalescing**: Pointer moves captured at 1000Hz+ are coalesced per ~1ms tick (summing relative `dx`/`dy`) into a single `InputDatagram` batch while preserving ordering of clicks and key transitions.
- **Heartbeat fail-safe**: TCP heartbeats (`Ping`/`Pong`) run continuously while a remote host owns control. If no response arrives within **300ms** (or TCP disconnects), both peers trigger `ReleaseAllKeys` via `StuckKeyGuard` and return control safely to the primary host.

## Frame Definitions

- `InputDatagram { seq: u64, events: Vec<InputEvent> }`
- `ControlFrame`:
  - `Hello { version, host_id, host_name, os, displays }`
  - `UdpEndpoint { port, session_id }`
  - `Enter { epoch, target_display_id, x, y }`
  - `Leave { epoch, source_display_id, edge, offset_mm }`
  - `Handoff { epoch, target_host_id, target_display_id, x, y }` *(3+ host A→B→C direct relay handoff)*
  - `ForegroundAppChanged { app_id: String }`
  - `ReleaseAllKeys`
  - `ClipboardText(String)`
  - `ClipboardImageChunk { transfer_id, chunk_index, total_chunks, mime, data }` *(chunked PNG image clipboard sync)*
  - `MacOsRawGesture(Vec<u8>)`
  - `Ping(u64)` / `Pong(u64)`
