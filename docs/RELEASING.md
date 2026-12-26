# Building and checking releases

The desktop package contains one Rimless executable with UI, daemon and CLI entry points. The standalone headless CLI is an optional separate download.

## Build locally

Use stable Rust with rustfmt and Clippy, Node.js 22 and pnpm 10. Install the Xcode command-line tools on macOS or MSVC C++ build tools and the Windows SDK on Windows. Run from the repository root.

```sh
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

Run `python3 scripts/test-reconnect.py` on macOS or `py -3 scripts/test-reconnect.py` on Windows after building the release CLI. Pass the path to a packaged desktop executable as the first argument to test its embedded daemon instead. This starts two loopback peers with temporary profiles and separate IPC endpoints. Capture, injection and OS clipboard polling stay disabled. The test compares manual file contents, checks pause and device permissions, kills and restarts both sides, and compares the full saved configuration. On macOS it also suspends the peer until the idle timeout, then checks recovery. In a noninteractive Windows session (session 0) it performs 100 control handoffs, including 20 returns via pause, then kills each peer during active control. Interactive desktops skip these cursor operations.

For input load, run `rimless bench --transport ip --rate-hz 8000 --events 40000 --json` and repeat at 1000 and 2000 Hz with five seconds of events per run. Compare requested and achieved rates, datagram loss, authentication failures and replay drops. The benchmark measures RTT with separate probes before the high-rate stream. These figures do not measure physical input-to-display latency.

## Release workflow

Keep the app, workspace and package versions aligned before tagging. The [release workflow](../.github/workflows/release.yml) builds target-specific CLI binaries and desktop bundles, then generates SHA-256 manifests. A manual run uploads verified artifacts for Apple Silicon, Intel macOS and Windows x64. The build fails if the native architecture, a required installer or a checksum is wrong. Manual runs never publish a release. A pushed `v*` tag also triggers GitHub Release publication. Check each expected installer and checksum in the artifacts before distributing them.

The local scripts do not provision signing certificates or notarization credentials. Verify the published app’s signature, notarization or Authenticode status separately before describing it as signed.
