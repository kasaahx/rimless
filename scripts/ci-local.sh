#!/usr/bin/env bash
set -euo pipefail

# Run GitHub CI-equivalent checks locally before pushing.
#
# Usage:
#   ./scripts/ci-local.sh [--fast | --full] [--all] [--skip-desktop] [--skip-windows-check]
#
# Modes:
#   --fast  Default (used by .githooks/pre-push): version, fmt (root + Tauri),
#           clippy + test (native & virtual-driver), Windows cross-target clippy
#           (when x86_64-pc-windows-msvc is installed), and Tauri/Desktop checks.
#   --full  Everything in --fast plus full virtual-desk stress steps (10000),
#           two-daemon virtual input/UDP/clipboard tests (tests/run.py), and
#           loopback reconnect/approval integration tests (tests/integration/reconnect.py).

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

MODE="fast"
FORCE_DESKTOP=0
SKIP_DESKTOP=0
SKIP_WINDOWS_CHECK=0

while (($# > 0)); do
  case "$1" in
    --fast) MODE="fast" ;;
    --full) MODE="full"; FORCE_DESKTOP=1 ;;
    --all) FORCE_DESKTOP=1 ;;
    --skip-desktop) SKIP_DESKTOP=1 ;;
    --skip-windows-check) SKIP_WINDOWS_CHECK=1 ;;
    -h|--help)
      sed -n '3,16p' "$0" | sed 's/^# \{0,1\}//'
      exit 0
      ;;
    *)
      echo "[ci-local] Unknown option: $1" >&2
      exit 2
      ;;
  esac
  shift
done

PYTHON="python3"
if ! command -v "$PYTHON" >/dev/null 2>&1; then
  PYTHON="python"
fi

step() {
  printf '\n[ci-local] ==> %s\n' "$1"
}

desktop_frontend_changed() {
  if ((FORCE_DESKTOP == 1)); then
    return 0
  fi
  if [[ ! -d "$ROOT/apps/desktop/dist" ]]; then
    return 0
  fi
  if ! git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
    return 0
  fi
  if git status --porcelain -- apps/desktop/src apps/desktop/tests apps/desktop/package.json apps/desktop/pnpm-lock.yaml apps/desktop/tsconfig.json apps/desktop/vite.config.ts 2>/dev/null | grep -q .; then
    return 0
  fi
  local base=""
  if git rev-parse --verify '@{upstream}' >/dev/null 2>&1; then
    base='@{upstream}'
  elif git rev-parse --verify origin/main >/dev/null 2>&1; then
    base='origin/main'
  fi
  if [[ -n "$base" ]] && git diff --name-only "$base"..HEAD -- apps/desktop/src apps/desktop/tests apps/desktop/package.json apps/desktop/pnpm-lock.yaml apps/desktop/tsconfig.json apps/desktop/vite.config.ts 2>/dev/null | grep -q .; then
    return 0
  fi
  return 1
}

step "Check versions and Rust formatting (root + Tauri)"
"$PYTHON" scripts/check-version.py
cargo fmt --all -- --check
cargo fmt --manifest-path apps/desktop/src-tauri/Cargo.toml --all -- --check

step "Workspace clippy & tests"
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace

step "Virtual-driver clippy & tests (matches headless Linux/platform CI)"
cargo clippy --locked --workspace --all-targets --no-default-features --features virtual-driver -- -D warnings
if [[ "$MODE" == "full" ]]; then
  RIMLESS_TEST_STEPS="${RIMLESS_TEST_STEPS:-10000}" \
    cargo test --locked --workspace --no-default-features --features virtual-driver
else
  RIMLESS_TEST_STEPS="${RIMLESS_TEST_STEPS:-2000}" \
    cargo test --locked --workspace --no-default-features --features virtual-driver
fi

if ((SKIP_WINDOWS_CHECK == 0)) && [[ "$(uname -s)" != MINGW* && "$(uname -s)" != MSYS* && "$(uname -s)" != CYGWIN* ]]; then
  if command -v rustup >/dev/null 2>&1 && rustup target list --installed | grep -qx "x86_64-pc-windows-msvc"; then
    step "Windows cross-target clippy (x86_64-pc-windows-msvc)"
    cargo clippy --locked --workspace --all-targets --target x86_64-pc-windows-msvc -- -D warnings
  else
    echo "[ci-local] Note: install target 'x86_64-pc-windows-msvc' (rustup target add x86_64-pc-windows-msvc) to enable local Windows compile checks."
  fi
fi

if ((SKIP_DESKTOP == 0)); then
  if desktop_frontend_changed; then
    step "Desktop frontend build & status/update tests"
    (
      cd "$ROOT/apps/desktop"
      if [[ ! -d node_modules ]]; then
        pnpm install --frozen-lockfile
      fi
      pnpm build
      node --experimental-strip-types --test tests/status-updates.mjs
    )
  fi

  step "Tauri tray host clippy & tests"
  (
    cd "$ROOT/apps/desktop/src-tauri"
    cargo clippy --locked --all-targets --features custom-protocol -- -D warnings
    cargo test --locked --features custom-protocol
  )
fi

if [[ "$MODE" == "full" ]]; then
  step "Virtual two-daemon integration tests (tests/run.py)"
  cargo build --locked -p rimless-daemon --no-default-features --features virtual-driver
  "$PYTHON" tests/run.py --steps 7
  "$PYTHON" tests/run.py --udp
  "$PYTHON" tests/run.py --clipboard
  "$PYTHON" tests/run.py --complex

  if [[ "$(uname -s)" == "Darwin" || "$(uname -s)" == MINGW* || "$(uname -s)" == MSYS* ]]; then
    step "Isolated peer reconnect & approval tests (tests/integration/reconnect.py)"
    cargo build --locked -p rimless-daemon
    binary="target/debug/rimless"
    if [[ "$(uname -s)" == MINGW* || "$(uname -s)" == MSYS* ]]; then
      binary+=".exe"
    fi
    "$PYTHON" tests/integration/reconnect.py "$binary"
  fi
fi

printf '\n[ci-local] All %s checks passed.\n' "$MODE"
