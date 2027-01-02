# Wire Protocol (v6, compatible with v5)

## Transport Split

| Channel | Transport | Purpose | Characteristics |
| :--- | :--- | :--- | :--- |
| **Pointer motion** | UDP | Mouse moves and other continuous input | Lowest latency, no head-of-line blocking, 1ms coalescing, sliding-window anti-replay |
| **Keys, clicks, control & bulk** | TCP | Key/button transitions, handshake, topology sync, clipboard, file transfer, heartbeats | Ordered, reliable, length-prefixed framing |

## Discovery, Network Selection & Multi-Transport Backends

- **LAN IP backend (`ip`, macOS & Windows)**:
  - Zero-config LAN discovery via `mDNS` (`_rimless._tcp.local.`).
  - Users can pin a preferred network interface or address (e.g. Ethernet over Wi-Fi) and configure direct peer IP fallback for routed networks where multicast mDNS is unavailable.
- **macOS AWDL P2P backend (`awdl`, macOS ↔ macOS)**:
  - Uses Apple's `Network.framework` with `includePeerToPeer = true` over Bonjour `_rimless-awdl._tcp` (peer-to-peer flag enabled; LAN discovery uses `_rimless._tcp.local.`).
  - Automatically discovers nearby Macs via BLE and establishes a direct 5GHz peer-to-peer Wi-Fi (`awdl0`) link **without requiring the same Wi-Fi network, same Apple ID, or any VPN/virtual NIC**, while preferring standard LAN automatically when both Macs share a network.
  - Carries the exact same `Noise_XX` handshake, TCP `ControlFrame` channel, and UDP `InputDatagram` channel (`nw_service_class_signaling` QoS). During session setup, the initiator sends Noise-authenticated empty-event `InputDatagram` punch packets to the responder's negotiated P2P UDP listener until an authenticated empty-event ACK is returned, establishing bidirectional UDP flow state over `awdl0`. See [ADR-002](ADR/002-macos-awdl-p2p-transport.md).

## Protocol Versioning, Extensibility & Encryption

- **Wire version window & rolling upgrades**:
  - `PROTOCOL_VERSION = 6`, `MIN_PROTOCOL_VERSION = 5`.
  - Every TCP control frame begins with a 4-byte magic prefix (`b"RMLS"`) and a big-endian `u16` wire version.
  - **Protocol v6 control plane (long-term extensible baseline)**:
    - After the 6-byte `[RMLS][0x00, 0x06]` header, every frame carries an explicit stable 2-byte `frame_type: u16` followed by a self-describing CBOR map payload (`ciborium` + raw `serde_bytes` for binary chunks).
    - Receivers silently ignore unknown CBOR fields inside known frames and transparently skip unknown future `frame_type` IDs without tearing down the TCP stream, so new optional fields and features can ship without bumping `PROTOCOL_VERSION`.
    - Authenticated `Hello` frames exchange a `capabilities: u64` bitmask (`ProtocolCapabilities`), and both peers intersect `local & remote` to gate optional features (e.g. `CONTEXT_PULL`).
  - **Protocol v5 rolling compatibility**:
    - Listeners accept preambles in `MIN_PROTOCOL_VERSION..=PROTOCOL_VERSION` (`5..=6`) and cryptographically bind the exact accepted version into the `Noise_XX` prologue (`RMLS || version`) and encrypted `Hello.version` check, preventing preamble tampering or downgrade outside the safe window.
    - Discovery dialers connect directly with `min(peer.ver, PROTOCOL_VERSION)`; manual IP dialers automatically retry once if a peer responds with a supported version notice inside `5..=6`, and refuse any version outside the safe window.
    - When connected to a v5 peer, all v5 capabilities (KVM, gestures, clipboard sync/history, file transfers) work seamlessly while v6-only capabilities (e.g. on-demand window grab) are gated off cleanly.
- **UDP data plane**:
  - High-frequency pointer/input datagrams (`InputDatagram`) remain compact fixed-layout binary (`bincode`) to stay well under a single MTU at 1000Hz+. Future optional UDP event variants are gated by TCP-negotiated `ProtocolCapabilities`.
- **Session encryption & mesh auth**: Default mesh sessions use `Noise_XX_25519_ChaChaPoly_SHA256` (`PairingAuth::MeshPairCode`, binding `RMLS || negotiated_version` as prologue) so already-trusted peers reconnect automatically by pinned X25519 static key even if pairing codes rotate, while untrusted peers prove knowledge of the pairing code via `Hello.pair_proof` bound to the Noise handshake hash (or receive `PairingCodeRequired` on mismatch). TCP control chunks use nonces `0 .. (1 << 62) - 1` (transparently chunked at `<= 65,500` plaintext bytes per Noise message), while UDP input datagrams use domain-separated nonces `(1 << 62) | seq` with wire header `[u32 be session_id][u64 be seq][ciphertext]`. No cloud accounts or external PKI required.
- **UDP anti-replay**: Every `InputDatagram` carries a 64-bit monotonic `seq` validated against a 64-packet sliding replay window (`ReplayWindow`) so minor Wi-Fi packet reordering does not drop valid pointer movement. Receivers check `ReplayWindow::would_accept(seq)` before AEAD verification and commit `ReplayWindow::check_and_accept(seq)` only after ChaCha20-Poly1305 authentication succeeds, preventing spoofed sequence numbers from advancing the window.

## Input Coalescing & Fail-Safe Heartbeats

- **High-polling-rate coalescing**: Pointer moves captured at 1000Hz+ are coalesced per ~1ms tick (summing relative `dx`/`dy`) into a single UDP `InputDatagram`. Key and mouse-button transitions travel on the ordered TCP control channel so a delayed press cannot arrive after its matching release.
- **TCP fallback**: If UDP is unavailable, continuous input also uses the same TCP FIFO.
- **Heartbeat fail-safe**: TCP heartbeats (`Ping`/`Pong`) run continuously while a remote host owns control. If no response arrives within **1200ms** on LAN IP or **1500ms** on AWDL (or TCP disconnects), both peers trigger `ReleaseAllKeys` via `StuckKeyGuard` and return control safely to the local host.
- **File transfer approval**: The sender snapshots the selected file, hashes that snapshot, and offers `FileTransferStart`. Payload is written only after `FileTransferAccept`. A decline is `FileTransferReject`. After the receiver verifies SHA-256 and publishes the file it answers `FileTransferSaved`. Replies are accepted only from the same peer and connection generation. Trusted peers can be configured to auto-accept.

## Frame Definitions

- `InputDatagram { seq: u64, events: Vec<InputEvent> }`
- `ControlFrame`:
  - `Hello { version, host_id, host_name, os, displays, pair_proof, capabilities }` *(v6+ includes `ProtocolCapabilities` bitmask)*
  - `PairingCodeRequired`
  - `UdpEndpoint { port, session_id }`
  - `Enter { epoch, target_display_id, x, y }`
  - `Leave { epoch, source_display_id, edge, offset_mm }`
  - `Handoff { epoch, target_host_id, target_display_id, x, y }` *(3+ host A→B→C direct relay handoff)*
  - `ForegroundAppChanged { app_id: String }`
  - `ReleaseAllKeys`
  - `ClipboardText(String)`
  - `ClipboardHtml { html, plain_text }`
  - `ClipboardImageChunk { transfer_id, chunk_index, total_chunks, mime, data }` *(chunked PNG image clipboard sync)*
  - `MacOsRawGesture(Vec<u8>)`
  - `Ping(u64)` / `Pong(u64)`
  - `InputBatch(InputDatagram)` *(ordered key/button transitions, plus fallback input when UDP is unavailable)*
  - `TopologySync { origins }`
  - `DisplaysChanged { displays }`
  - `LockKeyState { caps_lock, num_lock, scroll_lock }`
  - `ScreenLock { locked }`
  - `HostNameChanged { host_name }`
  - `FileTransferStart { transfer_id, file_name, total_bytes, sha256 }`
  - `FileTransferAccept { transfer_id }`
  - `FileTransferReject { transfer_id, reason }`
  - `FileTransferChunk { transfer_id, offset, data }`
  - `FileTransferComplete { transfer_id }`
  - `FileTransferSaved { transfer_id }`
  - `FileTransferAbort { transfer_id, reason }`
  - `ContextPullRequest { request_id, scope, max_width }` *(on-demand remote window/display metadata or single-frame PNG pull; denied unless peer-authorized)*
  - `ContextPullMeta { request_id, app_id, window_title, display_id, logical_rect, dpi_scale, mime, total_bytes, total_chunks, sha256 }`
  - `ContextPullChunk { request_id, chunk_index, data }` *(chunked PNG payload <= 48 KiB/chunk)*
  - `ContextPullDenied { request_id, reason }`
