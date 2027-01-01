# System tests

Run from the repository root. Crate-local Rust tests stay with their owners. Desktop UI tests stay in apps/desktop. See the [strategy](docs/STRATEGY.md) for scope and planned work.

- Run `cargo test --workspace` for Rust coverage.
- Build with `cargo build -p rimless-daemon`, then run `python3 tests/integration/reconnect.py target/debug/rimless` (Windows uses `py -3` and a binary ending in .exe). This uses temporary profiles and loopback only.
- On macOS run `python3 tests/system/macos/driver.py`. On a dedicated unlocked desktop add `--live-desktop --system-gestures` to exercise real input. These checks can move the pointer and trigger system UI.
- Legacy scripts under scripts/ forward to these entry points.

The macOS CLI and desktop retain AWDL by default. To exercise only IP networking use `cargo test -p rimless-net --no-default-features`. The runtime flag `--no-awdl` keeps the compiled implementation available while suppressing startup.

For an isolated build use `cargo test --workspace --no-default-features`. This also disables the native desktop backend. Enable only native desktop support with `cargo check -p rimless-daemon --no-default-features --features native`. Normal builds include native support. The driver build script defines native_macos and native_windows only when both the target and feature match.

## Virtual desktop

Run `cargo test -p rimless-daemon --no-default-features --features virtual-driver virtual_desk`. Set RIMLESS_TEST_SEED (default 42) and RIMLESS_TEST_STEPS (default 128) to replay a sequence with the same source revision. Each round switches between two of three devices, holds a key and mouse button, then pauses, disconnects or returns. It checks release events as well as final state. The mixed-DPI test drives a physical seam in both directions and checks Unicode clipboard echo suppression.

These tests use the private engine and synchronous in-memory messages. They do not measure transport latency or OS delivery. The virtual driver rounds relative motion to logical pixels and does not model native acceleration.

## Two-process virtual input

Use a separate target directory if you also build the native app. From the repository root:

```sh
cargo build --locked -p rimless-daemon --no-default-features --features virtual-driver --target-dir target/virtual
python3 tests/run.py --binary target/virtual/debug/rimless --steps 7
```

On Windows use Python 3.12 and append `.exe`. Without `--binary` the runner expects a virtual-only executable in target/debug. It verifies the test-only CLI flag before launching either peer. A build with no features has neither a physical nor a simulated display and cannot exercise real handoffs.

Each step holds Shift and the left mouse button across a handoff. The first seven actions cover normal return, pausing each end, killing each end, a TCP stall in both directions and a one-way stall. Later actions use `--seed` (default 42). A killed receiver has no surviving input state to inspect. After crashes and stalls the peers must reconnect with the same identities and switch again. The default run relays TCP only. The roles emulate macOS and Windows inside two processes on the current OS. Native clipboard and hooks are disabled.

- For a sustained run replace `--steps 7` with `--duration 28800` (seconds). Add `--steady` to use only normal return and pauses so memory samples cover the same two processes. The current action runs to completion. The watchdog allows 60 seconds per step by default.
- Add `--metrics` with psutil installed, for example via `uv run --with psutil python tests/run.py --metrics --steps 7`. Metrics include RSS in bytes, cumulative CPU seconds, thread count and handles or file descriptors per PID. New PIDs mark new process lifetimes.
- Each run prints its directory under target/stability. Use `--replay target/stability/RUN_ID/actions.jsonl` in place of the length option. The trace records role and action before execution. Replaying it does not reproduce networking or OS scheduling. Startup failures may have no trace.
- summary.json records the binary hash, outcome and completed count. events.jsonl records completed steps and optional metrics. Local confirmation time includes disconnection polling. Recovery time includes reconnection and a fresh control cycle where applicable. Neither is end-to-end input latency.

See the [coverage and release checklist](docs/COVERAGE.md).

## UDP probes

Use `--udp` instead of `--steps` to run six cases in both directions. The virtual build directs outbound loopback datagrams to separate test sockets. The relay forwards opaque bytes, learns both endpoints during the normal session probes and records actual packet counts. No system routing changes are needed.

Check one dropped movement while a key press and release still arrive over TCP, then verify the next movement. Reverse two distinct datagrams and check arrival order. Finally restart both processes with one UDP direction blocked during negotiation and verify movement still arrives despite zero forwarded packets in that direction. This checks negotiation-time TCP fallback. It does not require a live UDP session to renegotiate after a lost packet.

## Clipboard probes

Run `python3 tests/run.py --clipboard` against the virtual-only build. Each daemon keeps a private clipboard. The normal poller, policy checks, network transfer and apply queue remain active. Twelve cases check both directions with Unicode text, HTML plus plain text, a PNG spanning four chunks, policy changes and file transfer. The probe checks digests, rejects unexpected writes and compares the saved file byte for byte in the temporary recipient profile.

The policy probe blocks writes while paused, disabled, receive-only at the source or send-only at the destination. After restoring both directions it explicitly copies the same text again. Platforms without a clipboard change counter retain digest-only suppression. Native clipboard formats and pasting into applications still need OS tests.

## Paced endurance run

After building the virtual-only daemon, use the same command on each host with Python and psutil installed.

```sh
python3 tests/run.py --steady --metrics --duration 28800 --interval-ms 1000
```

Use 1800 seconds for a 30-minute check, 28800 for eight hours or 86400 for a full day. With this setting the runner waits one second between operations. The delay counts toward the requested duration and is excluded from the operation timeout. Leave it out for an unpaced run. Keep the host awake and the session active.

With metrics enabled, progress.json is replaced after the first sample and roughly every ten seconds. For each role it tracks the latest PID, sample count, first and latest readings and peak sampled RSS for that PID. Check that the same two PIDs remain alive and inspect events.jsonl for growth after warm-up. A PASS in summary.json means the action assertions passed. It does not impose a memory or CPU budget. A RUNNING snapshot can become stale if the supervisor is killed.

## Concurrent activity

Use `python3 tests/run.py --complex` with the virtual-only build. The five cases share the normal watchdog, event log and action replay. A complete run needs three short-lived daemon processes and temporary space for a 16 MiB fixture and its copies.

- Transfer a 16 MiB file in each direction through a paced TCP relay. After at least 1 MiB of traffic, press Shift and the left mouse button, recall control and verify both releases before the file finishes. Check the sender's completion acknowledgement and compare the saved bytes. The relay counter includes protocol overhead and both directions.
- Repeat five control cycles per direction with varying delays of 1 to 80 ms per relay read. Check actual delayed reads, event order and final held state. This models TCP delivery jitter at the application boundary. Read sizes and scheduling vary between runs.
- Connect two macOS profiles to a Windows profile. Check 20 round trips, then switch directly between targets in both directions while holding input. Finally let each client take over the hub while the other client holds input. Verify the displaced device returns to local control, held inputs are released and the new controller can send fresh input. These profiles run on the same host OS.

## Two physical hosts

Run `tests/cross_host.py` on macOS with a trusted Windows machine reachable via noninteractive SSH. The remote shell must be PowerShell with `uv python find --offline 3.13` available. Use the same source revision on both hosts. From the repository root on the Mac and from a fresh source tree under the Windows user's TEMP directory, build the test executable on each host.

```sh
cargo build --locked -p rimless-daemon --no-default-features --features virtual-driver
```

For example, with SSH alias `windows-host` and the Windows tree under `$env:TEMP/rimless-test`, run on macOS

```sh
python3 tests/cross_host.py windows-host rimless-test --windows-listen --cycles 50
python3 tests/cross_host.py windows-host rimless-test --tunnel
```

The first command uses SSH for orchestration. Rimless connects directly over the private IPv4 addresses seen by SSH. Use `--addresses MAC_IP WINDOWS_IP` for another private route. Omit `--windows-listen` to listen on macOS. Use a trusted network because the direct listener enables discovery and automatically accepts peers with the ephemeral pairing code. The second command uses loopback listeners and SSH reverse forwarding for TCP. It exercises fallback without carrying UDP over the tunnel. Neither command changes firewall rules.

Each cycle drives both directions. The runner checks the peer addresses, reciprocal identities, OS profiles, mouse movement, ordered key and button presses, and release on recall. It checks both directions of text, HTML, PNG and file copying. It then kills each controlling test process in turn, verifies release on the survivor, restarts with the same profile and checks a fresh handoff. The source PNG digest is authoritative because zlib versions can emit different streams for identical pixels.

The printed directory contains events.jsonl. Source 0 is macOS and 1 is Windows. Check the final PASS record and the per-action udp_sent deltas to distinguish direct UDP delivery tests from TCP fallback. The runner allows fallback on either route. A failed SSH connection or interrupted run may leave an incomplete trace. The temporary profiles are separate from the installed desktop. Native hooks, physical cursor capture, OS clipboard formats and AWDL are outside this test.

## Native driver checks

Use a dedicated user session with no active cross-host control. These probes exercise OS APIs. They do not need a paired peer or access to the system clipboard.

### macOS

Run `python3 scripts/test-macos-driver.py` for the WindowServer tap matrix, cross-process AppKit delivery and capture safety checks. Check the first failure even if later attempts pass. The LookUp check requires both D key transitions with Control and Command and reports the injection duration on failure.

Run `python3 scripts/test-macos-driver.py --live-desktop --system-gestures` on an unlocked idle desktop. Start with Mission Control, Show Desktop and Notification Center closed. The probe verifies that each opens and closes before continuing. This can move the cursor, open Mission Control and affect visible windows. Exit 77 means desktop coverage was skipped because the screen was locked. Exit 2 indicates missing permissions or an unsupported environment.

### Windows

Run these commands from an interactive Windows user session at the repository root. Use the normal native feature set.

```powershell
cargo run --locked -p rimless-driver --example windows_selftest
cargo run --locked -p rimless-driver --example windows_selftest -- --live-desktop
cargo run --locked -p rimless-driver --example windows_selftest -- --window
```

The first command enumerates displays and registers the production keyboard and mouse hooks without injecting input. The second requires access to the Default input desktop. Use an idle machine because the test sends synthetic F24 down/up and a fractional wheel tick through SendInput. The observer consumes the tagged test events after the driver hook sees them. The driver must capture the control sequence and ignore the sequence injected by Rimless. No text, clicks or clipboard writes are generated. Running the executable directly in an SSH service session does not validate the interactive desktop.

The third command also opens a temporary foreground Win32 control under the pointer. Keep the pointer still while it checks the order and tags of the F24 down/up and fractional wheel messages in the window queue. It does not establish that a particular application processes the events, that elevated windows accept them or that physical hardware behaves identically.

## Mixed endurance run

Build the virtual-only daemon first. With psutil installed, run from the repository root.

```sh
python3 tests/run.py --mixed --metrics --duration 86400 --interval-ms 1000
```

Use `--mixed` alone for a 14-step smoke run or `--mixed --steps 134` to exercise the start of a second block in the opposite direction. Each 120-step block begins with control and pause cycles, clipboard text, HTML, PNG, file and policy checks, TCP jitter, a 16 MiB transfer with concurrent input, then bidirectional and one-way TCP stalls with recovery checks. Remaining steps repeat seeded control and pause operations. The next block reverses the source for each scripted action. Received files are removed after verification to bound temporary storage. Allow for repeated disk writes throughout the run.

Both daemons remain alive. The relay affects only the test connections. Process kills, UDP faults, native desktop hooks and real network conditions have separate tests. Progress and summary include per-action counts. Mixed action traces carry a `mixed/` prefix so `--replay` automatically enables the virtual clipboard. The first failed assertion or timeout stops the run and preserves the trace. A successful run checks behavior, not resource growth limits.

Mixed runs issue clipboard probes without a blanket post-resume delay. For the original rapid-pause sequence use `--mixed --steps 134 --seed 43`. The dedicated `clip_resume` cases in `--clipboard` check both directions after one or three pauses. They verify that paused text stays private and that an explicit copy immediately after the local resume acknowledgement reaches the receiver. Other policy changes still have their own settling intervals.

The `clip_publish` cases clear the virtual clipboard and publish text 180 ms later without another counter increment. With a 100 ms poll interval, this exposes the empty state before publication. A second case crosses a pause/resume boundary while empty and verifies that a late write to that old revision stays local. The watcher retries an empty revision on at most three subsequent polls. A new revision replaces it, and reading any supported format ends retries even if the data is suppressed as an echo.
