# Building and checking releases

The desktop package contains one Rimless executable with UI, daemon and CLI entry points. The standalone headless CLI is an optional separate download.

## Build locally

Use stable Rust with rustfmt and Clippy, Node.js 22 and pnpm 10. Install the Xcode command-line tools on macOS or MSVC C++ build tools and the Windows SDK on Windows. Run from the repository root.

```sh
python3 scripts/check-version.py
cd apps/desktop
pnpm install --frozen-lockfile
pnpm build
cd ../..
cargo fmt --all
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cd apps/desktop/src-tauri
cargo fmt --all -- --check
cargo clippy --all-targets --features custom-protocol -- -D warnings
cargo test --features custom-protocol
cd ../../..
```

Use the native script for your platform. Both scripts run the frontend build through Tauri and write under `apps/desktop/src-tauri/target/release/bundle/`.

| Platform | Command from repository root | Expected files relative to the bundle directory |
| --- | --- | --- |
| macOS | `./scripts/bundle-desktop.sh` | `macos/Rimless.app`, `dmg/Rimless_<version>_<arch>.dmg` |
| Windows PowerShell | `.\scripts\bundle-desktop.ps1` | `msi/*.msi`, `nsis/*-setup.exe` |

The macOS script uses the native machine architecture and `hdiutil`. On Windows, use a separate build directory if the release executable is running. The first bundle build needs access to GitHub Releases for WiX, NSIS and the NSIS helper plugin. A successful Cargo build alone does not verify installer generation.

## Check the artifacts

1. On macOS, run `hdiutil verify <image.dmg>` and mount the image read-only. Check the Applications link and that `Rimless.app/Contents/MacOS/` contains only `rimless-desktop`. Launch the installed app and check permissions.
2. On Windows, confirm both installers were generated in the current build. Test each separately on a clean user profile or VM. Check that it installs, launches and uninstalls, and verify elevated login startup separately if enabled.
3. Pair two computers, verify both approval prompts, move the cursor across a shared edge and transfer a small file. Compare SHA-256 digests on both computers. Check that mirrored displays occupy one tile and extended displays stay separate.
4. Close settings and confirm sharing continues. Reopen the app, change the language and check the tray menu. Stop sharing, start it again, then quit from the tray. Check that both the UI and the daemon exit, including when quitting with sharing already stopped.
5. If upgrading an older macOS LaunchAgent with unconditional `KeepAlive`, disable and re-enable login startup once in System & Help to regenerate the plist. The new agent restarts a failed process and leaves a clean shutdown alone until the next login or manual start.

## Check reconnects and settings

Run `python3 tests/integration/reconnect.py` on macOS or `py -3 tests/integration/reconnect.py` on Windows after building the release CLI. An optional first argument selects the packaged desktop executable. Two loopback peers use temporary profiles and separate IPC endpoints. The script checks both diagnostic commands while a file is pending, rejects an offer, approves a second offer, compares bytes and waits for the sender’s save confirmation. It verifies 500 control handoffs, 100 pause returns, process crashes on both sides, trust and settings persistence, and recovery after process suspension on macOS. It verifies that both peers disabled KVM before switching control. No real keyboard or mouse is needed.

### Two-computer acceptance

Use the same build on an isolated Mac and Windows PC. Record OS versions, scaling, display arrangement, network, build and failures without posting machine identifiers or raw logs.

- Pair from clean profiles, check both prompts, then repeat with a profile from the previous version. Confirm that the newer client explains an incompatible nearby peer.
- Cross each shared edge slowly, quickly and with an immediate reversal. Check the entry point, small jitter, diagonal motion, changed DPI, and the first click. Repeat with an external monitor unplugged and reconnected. Automated geometry coverage runs in `fast_mixed_dpi_crossings_return_across_all_four_seams`.
- Type in a scratch document with English and Chinese IMEs. Check repeated keys and held modifiers, and interrupt a drag with pause and triple Esc. Check that typing returns to the correct computer and all modifiers release.
- Interrupt the link while controlling the other host, reconnect Wi-Fi, sleep and resume each host, and terminate the remote process during control. Check local recovery and automatic reconnection. Run 24–72 hours of normal use and record resource use and any missed input or manual restarts.
- Keep physical acceptance separate from loopback and simulated display changes. For a live display protocol test, run the ignored `live_peer_displays_changed_hotplug` probe against an isolated `serve --no-kvm --no-clipboard` receiver. Supply a temporary endpoint and code via `RIMLESS_LIVE_PEER` and `RIMLESS_LIVE_PAIR`. Trigger a switch on the receiver after the second display appears.

For input load, run `rimless bench --transport ip --rate-hz 8000 --events 40000 --json` and repeat at 1000 and 2000 Hz with five seconds of events per run. Compare requested and achieved rates, datagram loss, authentication failures and replay drops. The benchmark measures RTT with separate probes before the high-rate stream. These figures do not measure physical input-to-display latency.

## Release workflow

Run `python3 scripts/check-version.py` before tagging. The script checks both Cargo locks, package versions, WiX version and any GitHub tag. For `0.2.0-beta.3`, WiX uses numeric `0.2.0.3`. Update this value for subsequent betas and remove the override for a stable release. Tags with a prerelease suffix produce GitHub prereleases.

Before making the repository public, scan reachable history with `gitleaks git --log-opts="--all --full-history" --redact`. Review personal paths and contact details in old fixtures separately. Once public, enable private vulnerability reporting and check the report button from a non-maintainer account. Confirm that GitHub Actions can actually start jobs before tagging.

The [release workflow](../.github/workflows/release.yml) validates the version and creates the release on a tag push. Each [platform workflow](../.github/workflows/release-platform.yml) checks the native architecture, runs the tests, packages its CLI and installers, and verifies a platform-specific SHA-256 manifest. Each successful platform uploads its files independently. The release page may appear before downloads are ready. A manual run only creates Actions artifacts.

### Recovering a missing platform

1. Check the run's commit against the published tag. Re-run a failed job to retry that platform. If a runner remains unavailable, build from a clean checkout of the same tag and follow the artifact checks above.
2. Use the filenames from the platform workflow. Include the CLI, installers and one checksum manifest per target. For example, from a directory containing only the Apple Silicon CLI and DMG for beta.3, run the following commands with an authenticated GitHub CLI.

```sh
shasum -a 256 rimless-aarch64-apple-darwin Rimless_0.2.0-beta.3_arm64.dmg > SHA256SUMS-aarch64-apple-darwin.txt
shasum -a 256 -c SHA256SUMS-aarch64-apple-darwin.txt
gh release upload v0.2.0-beta.3 --repo kasaahx/rimless rimless-aarch64-apple-darwin Rimless_0.2.0-beta.3_arm64.dmg SHA256SUMS-aarch64-apple-darwin.txt
```

3. Compare the uploaded digests with the local files. A retry skips a complete set of existing filenames. For a partial upload, recover only missing files from the original verified artifact. Keep existing downloads and tags unchanged.

The local scripts do not provision signing certificates or notarization credentials. Verify the published app’s signature, notarization or Authenticode status separately before describing it as signed.
