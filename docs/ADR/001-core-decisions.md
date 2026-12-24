# ADR-001: Core Architecture Decisions

## 1. Native macOS / Windows Drivers Instead of `rdev` + `enigo`

- **Decision**: Implement capture and injection directly via CoreGraphics (`CGEventTap`) on macOS and Win32 (`SetWindowsHookEx` + `SendInput`) on Windows.
- **Rationale**: Generic wrappers hide critical signals needed for Universal Control–grade ergonomics: continuous trackpad vs. notched wheel flags, per-key `FlagsChanged` masks, extended `0xe0xx` scancodes, magic-tag loopback suppression, and macOS background cursor hiding.

## 2. Per-Display Physical Millimeter Coordinates Instead of Per-Host Grids

- **Decision**: Model each physical monitor as an independent node positioned in millimeters (`mm`).
- **Rationale**: Per-host bounding boxes (Synergy/Deskflow) cannot represent interleaved multi-monitor setups and create dead zones across mixed DPIs (Retina 5K next to 1080p/4K Windows). Millimeter-scale projection aligns physical cursor transitions 1:1.

## 3. Separate UDP Input and TCP Control/Bulk Channels

- **Decision**: Route real-time pointer/keyboard batches over UDP and control/clipboard payloads over TCP.
- **Rationale**: Prevents large clipboard payloads or TCP retransmissions from inducing head-of-line cursor stutter.

## 4. Headless Rust Daemon + On-Demand Tauri UI

- **Decision**: Keep input capture, networking, and state machines in a headless Rust daemon (`<15 MB` resident) and treat the Tauri v2 canvas UI as an optional settings window destroyed on close.
- **Rationale**: Avoids permanent Electron/Chromium memory overhead while still enabling a rich 2D drag-and-drop display arrangement canvas.
