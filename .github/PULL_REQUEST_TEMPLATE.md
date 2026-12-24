## Summary

<!-- Describe what this PR changes and why. -->

## Verification

- [ ] `cargo fmt --all -- --check`
- [ ] `cargo clippy --workspace --all-targets -- -D warnings`
- [ ] `cargo test --workspace`
- [ ] If touching `apps/desktop`: `pnpm build` and `cargo test --manifest-path apps/desktop/src-tauri/Cargo.toml`
- [ ] If touching unsafe / FFI / driver code: documented `// SAFETY:` invariants and tested on target OS
