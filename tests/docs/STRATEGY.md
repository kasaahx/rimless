# Stability test plan

Design and acceptance goals. See [current commands](../README.md) and [coverage](COVERAGE.md) for the implemented subset.

## Baseline

[Platform CI](../../.github/workflows/ci-platform.yml) and [release builds](../../.github/workflows/release-platform.yml) invoke [test-reconnect.py](../integration/reconnect.py) with a binary path. Keep that interface and the existing assertions. macOS and Windows run two isolated loopback daemons with KVM, clipboard and AWDL disabled. The script exercises pairing, persistence, manual file transfer, 500 handoffs including 100 pause returns, crashes and recovery. Only macOS runs the process suspension case. [The macOS driver suite](../system/macos/driver.py) separately exercises local input behavior.

## Milestone 1 — reproducible daemon failures

Deliver in three independently reviewable changes. Use Python and real daemon binaries. No production test RPCs or new service required.

1. **Bound and observe the existing run.** Share launch, RPC and cleanup helpers. Use a parent watchdog with a wall-clock deadline independent of RPC progress, including Windows named-pipe reads. Keep a registry of owned children and clean them up after failure, timeout or interruption. Give every run unique homes, IPC endpoints and ports. Record a monotonic timeline and flush on each transition. Verify with an intentionally blocked worker and a failed assertion. Both must exit nonzero, preserve evidence and leave no test daemons. Run the original script on both platforms.
2. **Add deterministic fault scenarios.** Start with the matrix below. Assert both peers after each transition using bounded polling. For recovery, require a fresh handoff and return after reconnection. Run each scenario alone and in sequence. Exercise both directions where supported. Report unsupported cases as skipped with a reason.
3. **Mix valid actions and replay.** Choose from actions allowed by the current model state. Save the resolved action sequence, logical peer roles, timing and seed. Replay actions against fresh identities. Stop at the first violated expectation. Replay reproduces the stimulus, not OS scheduling. Verify by inserting a test-only failing expectation and locating the same step on replay.

| Starting state | Action | Required result |
|---|---|---|
| Connected, local | Switch A to B, return | A sending and B receiving, then both local |
| A controls B | Pause either peer | Both local, no automatic takeover after resume |
| A controls B | Kill A or B separately | Survivor returns local, same trusted peer reconnects after restart |
| A controls B | Suspend B beyond the stale timeout on macOS | A evicts B and returns local, resume restores the link |
| Connected | Stop a peer through a retry | No manual dial alert from background retry, recovery needs no pairing |

Initial deadlines follow the current script where applicable. Record separately the time from fault to local control, from restart or resume to reconnection, and from reconnection to successful control. Use a single monotonic observer per interval. Report sample counts and timeouts alongside percentiles. Do not treat daemon state transitions as input latency.

### Virtual-only invocation

The original CLI regression remains separate from the virtual input runner.

```sh
cargo build -p rimless-daemon --no-default-features --features virtual-driver
python3 tests/run.py --seed 42 --steps 7
python3 tests/run.py --replay target/stability/RUN_ID/actions.jsonl
```

Replace the run ID with the failing run's directory name. Target reporting contract for future work. Write artifacts outside temporary homes under target/stability. Include summary.json (version, commit when known, binary hash, OS, preset, seed, elapsed time, counts and first failure), actions.jsonl and events.jsonl (step, relative time, role, expected and observed states). Use an allowlist. Exclude raw RPC payloads, private keys, pairing codes, personal paths, clipboard contents and transferred data. Test redaction with sentinel values. Preserve reports on failure before removing test homes.

## Milestone 2 — sustained load and network faults

- Add a loopback transport relay to interrupt traffic without killing either daemon. Confirm traffic traverses the relay before counting a trial. Test one-way stalls, full stalls and recovery, then concurrent file transfers with content verification. Keep OS network settings intact.
- Sample per-daemon CPU, resident memory, threads and handles or descriptors every 10 seconds. Separate restarts by process lifetime. Establish idle and active baselines before setting regression thresholds.
- Run a fixed seed plus rotating seeds manually for 30 minutes, then 8 hours on a dedicated machine. Track successful handoffs and fault cycles separately. Target 10,000 handoffs cumulatively with zero incorrect states, unplanned crashes or recovery timeouts. Report incomplete coverage explicitly.
- Keep quick checks on pull requests. Schedule longer runs only after cleanup and artifact handling pass on both operating systems. Investigate failures before enabling new release gates.

## Milestone 3 — Mac and Windows end to end

Start with a short supervised test on isolated unlocked desktops. Use a dedicated receiver window that records only synthetic test events. Abort on focus loss, watchdog expiry or emergency recall. Release held input and restore local control on exit. Keep an independent local escape path. Do not run unattended input injection on a working desktop.

1. In each direction, verify pointer crossing, a click, a shortcut and a typed marker in the receiving app. Confirm the source did not also receive the action. Document where events originate and whether hardware capture was exercised.
2. Disconnect while holding a modifier or mouse button. Verify release in the receiver and a clean subsequent keystroke or click. Repeat with pause and emergency recall.
3. Check Unicode text and image clipboard payloads, file-transfer contention, sleep/wake and display changes. Test AWDL separately on two Macs. Record hardware-only checks as manual until automated.
4. Require a 24-hour daemon run and a separate passing real-device checklist before claiming daily-use readiness. Report untested combinations. Set latency targets only after validating clock synchronization or a single-clock measurement method.

## Architecture and acceptance boundaries

1. Simulate independent devices in memory. Feed captured events and explicit time into the production KVM engine. Route emitted actions to peers and check the resulting virtual desktop state independently. Device identity, OS and display geometry belong to each instance. Keep the private engine inside the daemon crate.
2. Exercise production binaries over loopback for IPC, network, file operations and process lifetime. A virtual driver must never fall through to native capture or injection. Keep simulation controls out of release builds. A disabled KVM run cannot validate input.
3. Use isolated OS sessions or VM snapshots for installation, upgrade, permissions and native application probes. Disable host clipboard sharing. Compare observable behavior against the same driver contracts where supported.
4. Reserve physical hardware for radio links, physical input capture, gestures, display changes and latency. Revalidate after changes to input scheduling or release paths even when driver code stays unchanged.

Keep AWDL opt-out at build time and independently controllable at runtime. Keep network backends in net, desktop behavior in driver and service management in daemon. Scenarios should use logical device IDs and declare required capabilities. Report pass, failure, infrastructure error, timeout and skip separately. A skipped required platform leaves release coverage incomplete.
