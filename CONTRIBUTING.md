# Contributing to Rimless

## Architectural Boundaries

1. **Pure logic stays OS-free**: `rimless-proto`, `rimless-topology`, and `rimless-pipeline` must never depend on macOS or Windows APIs. All geometry math, edge transitions, scroll normalization, key translation, and stuck-key recovery must be verifiable via headless `cargo test --workspace`.
2. **Thin native drivers**: `rimless-driver` translates raw OS events into `rimless-proto` types and injects events back into the OS. Do not place routing, layout, or key-remapping policy inside platform hook callbacks.
3. **Non-blocking hook callbacks**: OS hook procedures (`CGEventTap` on macOS, `WH_KEYBOARD_LL`/`WH_MOUSE_LL` on Windows) must never perform blocking I/O or contend on heavy locks. Check atomic capture state and enqueue via bounded non-blocking channels (`try_send`).
4. **Loopback protection via magic tags**: Injected events must carry the `RIMLESS_MAGIC_TAG` marker (`EVENT_SOURCE_USER_DATA` on macOS, `dwExtraInfo` on Windows) rather than mutable global booleans.

## Local Checks Before Submitting

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Enable the repository git hooks to run these checks automatically before commit and push:

```bash
git config core.hooksPath .githooks
```

## Commit Convention

Follow [Conventional Commits](https://www.conventionalcommits.org/):

- `feat(topology): ...`
- `fix(driver-macos): ...`
- `refactor(pipeline): ...`
- `docs(protocol): ...`
- `test(topology): ...`
