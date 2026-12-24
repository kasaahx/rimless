# Wire Protocol (v1 Draft)

## Transport Split

| Channel | Transport | Purpose | Characteristics |
| :--- | :--- | :--- | :--- |
| **Input** | UDP | Mouse moves (coalesced), clicks, scrolls, key presses/releases | Lowest latency, no head-of-line blocking, sliding-window anti-replay |
| **Control & Bulk** | TCP | Handshake, topology sync, foreground app updates, clipboard (text/image), heartbeats | Ordered, reliable, length-prefixed framing |

## Protocol Versioning

Every TCP control handshake begins with a 4-byte magic prefix (`b"RMLS"`) and a `u16` protocol version (`PROTOCOL_VERSION = 1`). Peers negotiate capabilities before starting the UDP input channel.

## Encryption

- **Handshake**: `Noise_XX_25519_ChaChaPoly_SHA256` authenticated with a user-paired 6-digit pairing code / pre-shared key.
- **UDP Anti-Replay**: 64-bit monotonic sequence number (`seq`) validated against a 64-packet sliding replay window so minor Wi-Fi reordering does not drop valid input frames.

## Frame Encoding

Payloads use compact binary serialization (`bincode`) with explicit versioned enums:

- `InputDatagram { seq: u64, events: Vec<InputEvent> }`
- `ControlFrame`:
  - `Hello { version, host_id, os, displays }`
  - `Enter { target_display_id, x, y }`
  - `Leave { source_display_id, edge, offset_mm }`
  - `ForegroundAppChanged { app_id: String }`
  - `ReleaseAllKeys`
  - `ClipboardText(String)`
  - `Ping(u64)` / `Pong(u64)`
