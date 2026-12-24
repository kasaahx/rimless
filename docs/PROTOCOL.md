# Wire Protocol (v1 Draft)

## Transport Split

| Channel | Transport | Purpose | Characteristics |
| :--- | :--- | :--- | :--- |
| **Input** | UDP | Mouse moves, clicks, scrolls, key presses/releases | Lowest latency, no head-of-line blocking, 1ms coalescing, sliding-window anti-replay |
| **Control & Bulk** | TCP | Handshake, topology sync, foreground app updates, clipboard, heartbeats | Ordered, reliable, length-prefixed framing |

## Discovery, Network Selection & Direct Fallback

- **Zero-config LAN discovery**: Peers advertise and browse over `mDNS` (`_rimless._tcp.local.`).
- **Preferred interface / IP priority**: Users can pin a preferred network interface or address (e.g. Ethernet over Wi-Fi) and configure direct peer IP fallback for VPN/overlay networks such as Tailscale where multicast mDNS is unavailable.

## Protocol Versioning & Encryption

- Every TCP control frame begins with a 4-byte magic prefix (`b"RMLS"`) and a big-endian `u16` protocol version (`PROTOCOL_VERSION = 1`).
- **Session encryption**: `Noise_XX_25519_ChaChaPoly_SHA256` (via `snow`), authenticated out-of-band with a 6-digit pairing code / shared passphrase (PSK). No cloud accounts or external PKI required.
- **UDP anti-replay**: Every `InputDatagram` carries a 64-bit monotonic `seq` validated against a 64-packet sliding replay window (`ReplayWindow`) so minor Wi-Fi packet reordering does not drop valid pointer movement.

## Input Coalescing & Fail-Safe Heartbeats

- **High-polling-rate coalescing**: Pointer moves captured at 1000Hz+ are coalesced per ~1ms tick (summing relative `dx`/`dy`) into a single `InputDatagram` batch while preserving ordering of clicks and key transitions.
- **Heartbeat fail-safe**: TCP heartbeats (`Ping`/`Pong`) run continuously while a remote host owns control. If no response arrives within **300ms** (or TCP disconnects), both peers trigger `ReleaseAllKeys` via `StuckKeyGuard` and return control safely to the primary host.

## Frame Definitions

- `InputDatagram { seq: u64, events: Vec<InputEvent> }`
- `ControlFrame`:
  - `Hello { version, host_id, host_name, os, displays }`
  - `Enter { target_display_id, x, y }`
  - `Leave { source_display_id, edge, offset_mm }`
  - `ForegroundAppChanged { app_id: String }`
  - `ReleaseAllKeys`
  - `ClipboardText(String)` *(v0.1; chunked clipboard image transfer planned next)*
  - `Ping(u64)` / `Pong(u64)`
