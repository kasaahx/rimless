#!/usr/bin/env bash
set -euo pipefail

# Rimless one-command macOS installer & auto-start setup
# Usage: ./scripts/setup-macos.sh [PAIR_CODE] [GESTURE_MODE]
#   PAIR_CODE     default: saved or generated pairing code
#   GESTURE_MODE  default: saved preference (off | multitouch | multitouch-dock)

PAIR_CODE="${1:-}"
GESTURE_MODE="${2:-}"
SIGN_ID="${RIMLESS_CODESIGN_ID:--}"
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
INSTALL_DIR="${HOME}/.local/bin"
BIN_DEST="${INSTALL_DIR}/rimless"

echo "==> [1/5] Building release rimless daemon..."
cd "${ROOT_DIR}"
cargo build --release -p rimless-daemon

echo "==> [2/5] Installing binary to ${BIN_DEST}..."
mkdir -p "${INSTALL_DIR}"
"${BIN_DEST}" stop >/dev/null 2>&1 || true
cp "${ROOT_DIR}/target/release/rimless" "${BIN_DEST}"
chmod +x "${BIN_DEST}"

echo "==> [3/5] Signing binary (identity: ${SIGN_ID})..."
codesign --force --sign "${SIGN_ID}" "${BIN_DEST}"

echo "==> [4/5] Checking macOS Accessibility permission..."
if ! "${BIN_DEST}" diagnose --json | grep -q '"accessibility_trusted": true'; then
  echo "    Accessibility not yet granted — opening macOS permission prompt..."
  "${BIN_DEST}" prompt-accessibility || true
  open "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility" || true
  echo "    Please enable '${BIN_DEST}' (or your terminal) in System Settings -> Accessibility."
else
  echo "    Accessibility permission already GRANTED."
fi

echo "==> [5/5] Installing & activating LaunchAgent auto-start service..."
SERVICE_ARGS=(install-service --role start --apply)
if [[ -n "${GESTURE_MODE}" ]]; then
  SERVICE_ARGS+=(--gesture-mode "${GESTURE_MODE}")
fi
if [[ -n "${PAIR_CODE}" ]]; then
  SERVICE_ARGS+=(--pair-code "${PAIR_CODE}")
fi
"${BIN_DEST}" "${SERVICE_ARGS[@]}"

sleep 1.5
echo ""
echo "==> Live daemon status:"
"${BIN_DEST}" status || true
echo ""
echo "Done! Add ${INSTALL_DIR} to PATH if not already present."
echo "Optional: run 'cd apps/desktop && pnpm tauri dev' to open the 2D millimeter desk canvas."
