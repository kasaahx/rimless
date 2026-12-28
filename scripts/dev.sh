#!/usr/bin/env bash
set -euo pipefail

# Local development & testing launcher for Rimless (macOS / Unix)
# Run from anywhere; automatically operates on this repository root.

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DESKTOP_DIR="${ROOT}/apps/desktop"
TAURI_DIR="${DESKTOP_DIR}/src-tauri"

usage() {
  cat <<'EOF'
Usage: ./scripts/dev.sh [mode] [options] [-- daemon_args...]

Modes:
  dev       Hot-reload desktop UI + newly compiled daemon (default)
  run       Build & run release desktop binary directly (fast, no DMG step)
  daemon    Run foreground headless daemon with live terminal logs
  ui        Run desktop dev UI attached to an already-running daemon
  install   Build macOS .app/.dmg, replace /Applications/Rimless.app, and launch
  stop      Stop any running local Rimless daemon and desktop app

Options:
  --pull       Run `git pull --ff-only` before building/starting
  --release    Use release build for `daemon` mode
  -h, --help   Show this help

Environment:
  RUST_LOG             Log filter (default: rimless_daemon=debug,rimless_net=debug,rimless_driver=info)
  RIMLESS_CODESIGN_ID  Optional codesign identity used in `install` mode

Examples:
  ./scripts/dev.sh
  ./scripts/dev.sh run --pull
  ./scripts/dev.sh daemon -- --pair-code 123456
  ./scripts/dev.sh daemon --release -- --awdl
  ./scripts/dev.sh ui
  ./scripts/dev.sh install --pull
  ./scripts/dev.sh stop
EOF
}

MODE="dev"
MODE_SET=0
DO_PULL=0
USE_RELEASE=0
EXTRA_ARGS=()

while [[ $# -gt 0 ]]; do
  case "$1" in
    dev|run|daemon|ui|install|stop)
      if [[ "${MODE_SET}" -eq 0 ]]; then
        MODE="$1"
        MODE_SET=1
        shift
      else
        EXTRA_ARGS+=("$1")
        shift
      fi
      ;;
    --pull)
      DO_PULL=1
      shift
      ;;
    --release)
      USE_RELEASE=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    --)
      shift
      EXTRA_ARGS+=("$@")
      break
      ;;
    *)
      EXTRA_ARGS+=("$1")
      shift
      ;;
  esac
done

export RUST_LOG="${RUST_LOG:-rimless_daemon=debug,rimless_net=debug,rimless_driver=info}"

find_cli_binary() {
  local candidates=(
    "${TAURI_DIR}/target/release/rimless-desktop"
    "${TAURI_DIR}/target/debug/rimless-desktop"
    "${ROOT}/target/release/rimless"
    "${ROOT}/target/debug/rimless"
    "/Applications/Rimless.app/Contents/MacOS/rimless-desktop"
    "${HOME}/.local/bin/rimless"
  )
  local bin
  for bin in "${candidates[@]}"; do
    if [[ -x "${bin}" ]]; then
      printf '%s\n' "${bin}"
      return 0
    fi
  done
  if command -v rimless >/dev/null 2>&1; then
    command -v rimless
    return 0
  fi
  return 1
}

wait_for_exit() {
  local name="$1"
  local i
  for i in $(seq 1 20); do
    if ! pgrep -x "${name}" >/dev/null 2>&1; then
      return 0
    fi
    sleep 0.1
  done
  return 1
}

stop_local_daemon() {
  local bin
  if bin="$(find_cli_binary)"; then
    "${bin}" stop >/dev/null 2>&1 || true
  fi
  if pgrep -x rimless >/dev/null 2>&1; then
    pkill -TERM -x rimless >/dev/null 2>&1 || true
    wait_for_exit rimless || true
  fi
}

stop_local_desktop() {
  if pgrep -x rimless-desktop >/dev/null 2>&1; then
    pkill -TERM -x rimless-desktop >/dev/null 2>&1 || true
    wait_for_exit rimless-desktop || true
  fi
}

stop_local_all() {
  echo "==> Stopping existing local Rimless processes..."
  stop_local_daemon
  stop_local_desktop
}

ensure_frontend_deps() {
  if ! command -v pnpm >/dev/null 2>&1; then
    echo "Error: pnpm is required for desktop builds (install via corepack enable or npm i -g pnpm)." >&2
    exit 1
  fi
  if [[ ! -d "${DESKTOP_DIR}/node_modules" || "${DESKTOP_DIR}/pnpm-lock.yaml" -nt "${DESKTOP_DIR}/node_modules/.modules.yaml" ]]; then
    echo "==> Installing desktop frontend dependencies..."
    (cd "${DESKTOP_DIR}" && pnpm install --frozen-lockfile)
  fi
}

if [[ "${DO_PULL}" -eq 1 ]]; then
  echo "==> Pulling latest commits (git pull --ff-only)..."
  git -C "${ROOT}" pull --ff-only
fi

case "${MODE}" in
  stop)
    stop_local_all
    echo "==> Done."
    ;;

  daemon)
    stop_local_daemon
    CARGO_ARGS=(run -p rimless-daemon)
    if [[ "${USE_RELEASE}" -eq 1 ]]; then
      CARGO_ARGS+=(--release)
    fi
    CARGO_ARGS+=(-- start)
    if [[ ${#EXTRA_ARGS[@]} -gt 0 ]]; then
      CARGO_ARGS+=("${EXTRA_ARGS[@]}")
    fi
    echo "==> Starting foreground daemon (RUST_LOG=${RUST_LOG})..."
    cd "${ROOT}"
    exec cargo "${CARGO_ARGS[@]}"
    ;;

  ui)
    stop_local_desktop
    ensure_frontend_deps
    echo "==> Launching desktop dev UI (keeping existing daemon)..."
    cd "${DESKTOP_DIR}"
    exec env RIMLESS_RESTART_DAEMON=0 pnpm tauri dev
    ;;

  dev)
    stop_local_all
    ensure_frontend_deps
    cleanup() {
      stop_local_daemon
    }
    trap cleanup EXIT INT TERM
    echo "==> Starting desktop dev mode (RUST_LOG=${RUST_LOG})..."
    cd "${DESKTOP_DIR}"
    RIMLESS_RESTART_DAEMON=1 pnpm tauri dev
    ;;

  run)
    stop_local_all
    ensure_frontend_deps
    echo "==> Building desktop frontend..."
    (cd "${DESKTOP_DIR}" && pnpm build)
    cleanup() {
      stop_local_daemon
    }
    trap cleanup EXIT INT TERM
    echo "==> Running release desktop binary (RUST_LOG=${RUST_LOG})..."
    cd "${TAURI_DIR}"
    RIMLESS_RESTART_DAEMON=1 cargo run --release --features custom-protocol
    ;;

  install)
    ensure_frontend_deps
    "${ROOT}/scripts/bundle-desktop.sh"
    APP_SRC="${TAURI_DIR}/target/release/bundle/macos/Rimless.app"
    APP_DEST="/Applications/Rimless.app"
    stop_local_all
    echo "==> Installing ${APP_SRC} -> ${APP_DEST}..."
    rm -rf "${APP_DEST}"
    cp -R "${APP_SRC}" "${APP_DEST}"
    if [[ -n "${RIMLESS_CODESIGN_ID:-}" ]]; then
      echo "==> Signing ${APP_DEST} with identity '${RIMLESS_CODESIGN_ID}'..."
      codesign --force --deep --sign "${RIMLESS_CODESIGN_ID}" "${APP_DEST}"
    fi
    echo "==> Launching ${APP_DEST}..."
    open -a "${APP_DEST}"
    ;;
esac
