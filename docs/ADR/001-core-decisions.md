# ADR-001: Core Architecture Decisions

## 1. Native macOS / Windows Drivers Instead of `rdev` + `enigo`

- **Decision**: Implement capture and injection directly via CoreGraphics (`CGEventTap`) on macOS and Win32 (`SetWindowsHookEx` + `SendInput`) on Windows.
- **Rationale**: Generic wrappers hide signals required for Universal Control–grade ergonomics: continuous trackpad vs. notched wheel flags, per-key `FlagsChanged` device masks, extended `0xe0xx` scancodes, magic-tag loopback suppression, and macOS background cursor hiding (`SetsCursorInBackground`).

## 2. Per-Display Physical Millimeter Coordinates Instead of Per-Host Grids

- **Decision**: Model each physical monitor as an independent node positioned in millimeters (`mm`).
- **Rationale**: Per-host bounding boxes (Synergy/Deskflow) cannot represent interleaved multi-monitor setups and create dead zones across mixed DPIs (Retina next to 1080p/4K Windows). Millimeter-scale projection aligns physical cursor transitions 1:1.

## 3. Separate UDP Input and TCP Control/Bulk Channels

- **Decision**: Route coalesced pointer/keyboard batches over UDP (with 64-slot sliding-window anti-replay) and control/clipboard payloads over TCP, encrypted with `Noise_XX`.
- **Rationale**: Prevents clipboard transfers or TCP retransmissions from inducing head-of-line cursor stutter while remaining resilient to minor Wi-Fi reordering.

## 4. Headless Rust Daemon + On-Demand Tauri v2 UI

- **Decision**: Keep capture, networking, and state machines in a headless Rust daemon (`<15 MB` resident) and treat the Tauri v2 + React canvas UI as an on-demand settings window destroyed on close.
- **Rationale**: Avoids permanent Electron/Chromium memory overhead while delivering an Apple-grade 2D drag-and-drop display arrangement canvas.

## 5. App-Aware Key Translation with In-Flight Release Symmetry

- **Decision**: Apply cross-OS `Super <-> Control` translation conditioned on the remote host's event-driven foreground app name, and map every pressed physical key in an `in_flight` table until release.
- **Rationale**: Hardcoded modifier swaps break terminal/IDE `Ctrl+C` workflows, and stateless app-aware swaps risk stuck modifiers if focus shifts mid-keystroke.

## 6. Built-In `diagnose` and `bench` Subcommands

- **Decision**: Ship latency benchmarking (`rimless bench`) and sanitized diagnostic collection (`rimless diagnose`) in the core binary.
- **Rationale**: Lowers long-term maintenance overhead for cross-OS hardware/display/firewall bug reports and makes performance claims verifiable.

## 7. Unsigned Open-Source Distribution UX (Early Releases)

- **Decision**: Distribute early open-source releases via Homebrew Cask, Scoop, and GitHub Releases with clear one-time OS security approval instructions and guided macOS Accessibility permission checks, deferring paid code-signing certificates until community adoption warrants them.
- **Rationale**: Eliminates recurring certificate costs during v0.x while preventing first-run user drop-off.
