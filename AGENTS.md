# Rimless Agent Guidelines

## Mandatory Checks Before Finishing or Committing

Whenever you modify Rust code in this workspace, always run the full CI check suite before finishing or committing:

```bash
./scripts/ci-local.sh --fast   # also run by .githooks/pre-push (fmt root+Tauri, clippy/test native + virtual-driver, Windows cross-check, Tauri)
# Or run the full integration suite (including tests/run.py and tests/integration/reconnect.py) before releases:
./scripts/ci-local.sh --full
```

If running commands individually:

```bash
cargo fmt --all
cargo fmt --all -- --check
cargo fmt --manifest-path apps/desktop/src-tauri/Cargo.toml --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo test --workspace --no-default-features --features virtual-driver
```

- Whenever you modify macOS driver, gesture, hook, or injection code (`crates/rimless-driver/src/macos/*`), also run the automated real-macOS WindowServer / AppKit / `CGEventTap` self-test suite on macOS before finishing or asking the user to test:

```bash
python3 tests/system/macos/driver.py
# When the macOS desktop is unlocked, also run:
python3 tests/system/macos/driver.py --live-desktop --system-gestures
```

- Never commit or push unformatted Rust code (`cargo fmt --all -- --check` is enforced in CI and `.githooks`).
- If working on a fresh clone, enable the repo git hooks with:

```bash
git config core.hooksPath .githooks
```

## Workspace Notes

- Root Cargo workspace crates live under `crates/` (`rimless-proto`, `rimless-topology`, `rimless-pipeline`, `rimless-net`, `rimless-driver`, `rimless-daemon`).
- `apps/desktop/src-tauri` is excluded from the root Cargo workspace; changes there must be verified separately inside `apps/desktop/`.
- Follow the architectural boundaries and commit conventions documented in `CONTRIBUTING.md`:
  - Keep `rimless-proto`, `rimless-topology`, and `rimless-pipeline` OS-free.
  - Keep OS hook callbacks (`CGEventTap`, `WH_KEYBOARD_LL`, `WH_MOUSE_LL`) non-blocking.
  - Use Conventional Commits (`feat(...)`, `fix(...)`, `style(...)`, `chore(...)`, etc.).
- If an untracked `AGENTS.local.md` exists in the repository root (or the main git worktree when working in a linked worktree), consult it for local machine setup, deployment, and restart/update workflows.
