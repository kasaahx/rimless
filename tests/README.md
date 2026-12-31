# System tests

Run from the repository root. Crate-local Rust tests stay with their owners. Desktop UI tests stay in apps/desktop. See the [strategy](docs/STRATEGY.md) for scope and planned work.

- Run `cargo test --workspace` for Rust coverage.
- Build with `cargo build -p rimless-daemon`, then run `python3 tests/integration/reconnect.py target/debug/rimless` (Windows uses `py -3` and a binary ending in .exe). This uses temporary profiles and loopback only.
- On macOS run `python3 tests/system/macos/driver.py`. On a dedicated unlocked desktop add `--live-desktop --system-gestures` to exercise real input. These checks can move the pointer and trigger system UI.
- Legacy scripts under scripts/ forward to these entry points.

The macOS CLI and desktop retain AWDL by default. To exercise only IP networking use `cargo test -p rimless-net --no-default-features`. The runtime flag `--no-awdl` keeps the compiled implementation available while suppressing startup.
