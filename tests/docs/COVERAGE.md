# Coverage and release checklist

| Check | Evidence | Exclusions |
| --- | --- | --- |
| Private KVM engine and virtual endpoints | Mixed-DPI round trip, Unicode clipboard echo, seeded three-device held-input recovery | No OS, real time or network |
| Isolated CLI regression | 500 handoffs, persistence, file bytes, pause, restart, stale session | Capture and clipboard disabled, suspension only on macOS |
| Virtual daemon pair | Real hub, loopback sessions, Shift and click delivery, release, TCP faults, same-ID recovery | Simulated OS profiles, no physical capture |
| Virtual clipboard pair | Unicode, HTML fallback, chunked PNG, file bytes, pause, direction policies, text recopy | No OS format conversion, paste or permission dialogs |
| Concurrent activity | 16 MiB transfer with held input, varying TCP delays, two clients sharing one hub, controller eviction | No real Wi-Fi, native injection or latency guarantee |
| macOS driver suite | WindowServer, AppKit and event-tap observations | Locked sessions exclude live desktop and system gestures |
| Windows driver example | Display enumeration, hook registration, F24 transitions, fractional wheel, injection tag, echo suppression and foreground Win32 test window delivery | No physical HID, third-party app delivery, elevated windows or secure desktop |

Follow [the commands](../README.md) and record commit, OS, build features, elapsed time, sample count, first failure and skipped checks. A skip leaves required coverage open.

- [ ] Run workspace formatting, clippy and tests with production defaults and virtual-only CI checks on macOS and Windows. Confirm production CLI lacks the synthetic input option.
- [ ] Run prolonged tests on dedicated hosts and inspect memory and handle trends within each process lifetime. Crash-heavy runs alone cannot rule out leaks in long-lived sessions.
- [ ] Verify installer upgrades, permissions, lock/unlock and uninstall in clean OS sessions. Disable shared clipboard and pointer integration in VMs.
- [ ] On isolated unlocked desktops verify cursor crossing, shortcut, click, Unicode and image paste in both directions. Disconnect with held input and confirm release at the receiver, including the next local keystroke. Keep an independent escape path.
- [ ] Check real gestures, sleep/wake, display unplug and two-Mac AWDL separately. Verify default macOS packaging includes AWDL even when disabled in preferences.

The UDP probe additionally checks loss, reordering and one-way negotiation failure. Future coverage includes automated VM reset, Windows third-party application probes and latency measurement. Do not infer these from virtual test passes.

## Cross-host run on 2027-01-01

Daemon revision `bb9d4eb`, debug builds with only virtual-driver on macOS and Windows 11 x64. Windows listened on the Tailscale interface. In 17.59 seconds the direct run completed 50 cycles per direction, eight clipboard checks, two forced sender restarts and two post-restart handoffs. Each of 104 input sequences recorded one outgoing UDP datagram and matching remote motion. The SSH reverse tunnel run completed five cycles per direction and the same clipboard and restart checks in 11.27 seconds with zero outgoing UDP datagrams across 14 sequences.

Initial connection attempts timed out with macOS listening over Tailscale and with either host listening over local Wi-Fi. The cause was not established. The passing routes do not establish LAN reachability or incoming firewall behavior on a fresh install.
