# Security Policy

## Reporting a Vulnerability

Please **do not** open a public GitHub issue for security vulnerabilities (authentication bypass, memory corruption in C FFI/unsafe code, privilege escalation, or local IPC hijacking).

Instead, report vulnerabilities privately via GitHub Security Advisories on this repository (`Security -> Advisories -> Report a vulnerability`). If the private reporting button is unavailable, open an issue asking only for a private security contact. Leave out all vulnerability details and attachments until a private channel is available. We aim to acknowledge reports within 72 hours.

## Sharing diagnostics

Use **Copy Redacted Diagnostics** or `rimless diagnostics` from 0.2.0-beta.1 or later with the matching daemon. Review the report before posting. Earlier `diagnose --json` reports may include your pairing code. If you shared one, remove the attachment, change the code on all devices and review approved devices. Keep raw logs, status output and configuration files private.

## Threat Model & Security Boundaries

Rimless is a local-network / peer-to-peer software KVM that captures and injects keyboard, mouse, and clipboard data across trusted personal machines.

### What Rimless Protects Against
- **Passive eavesdropping & active MITM on LAN / Wi-Fi / AWDL**: All TCP control frames, clipboard transfers, and UDP input datagrams are authenticated and encrypted using `Noise_XXpsk3_25519_ChaChaPoly_SHA256` with domain-separated nonces (`TCP` vs `UDP`).
- **UDP replay & spoofing**: Every UDP `InputDatagram` is validated against a 64-slot sliding replay window *after* AEAD verification so spoofed sequence numbers cannot advance the window.
- **Unauthenticated network peers**: Freshly initialized hosts generate an independent 6-digit CSPRNG pairing code stored in `0600`-protected `config.json` (never derived from the static public key and never placed in service `argv`/plist files).
- **Local multi-user snooping (Unix)**: `~/.config/rimless` (`0700`), `config.json` (`0600`), and `rimless.sock` (`0600`) are restricted to the owning user.

### Out of Scope / Platform Trust Boundaries
- **Compromised local OS user or Administrator**: Any local process already running with macOS Accessibility permissions or Windows Administrator privileges can capture/inject input directly at the OS level.
- **macOS Private APIs (Optional Gestures)**: Multi-finger trackpad gesture forwarding (`--gesture-mode multitouch|multitouch-dock`) uses undocumented macOS frameworks (`MultitouchSupport.framework`, `CoreDockSendNotification`, private `CGEvent` fields). Gesture forwarding defaults to `off` in `config.json` and can be disabled at any time without affecting core keyboard/mouse KVM.
- **Windows UIPI**: Windows blocks synthetic `SendInput` into elevated (Administrator) windows unless Rimless runs elevated (e.g. via the `RimlessMeshDaemon` Task Scheduler logon task). Windows Firewall rules installed by `rimless install-service` are scoped to `private,domain` profiles only.
