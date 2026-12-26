#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

ARCH="$(uname -m)"
if [[ "$ARCH" == "arm64" ]]; then
  TRIPLE="aarch64-apple-darwin"
else
  TRIPLE="x86_64-apple-darwin"
fi

echo "==> [1/4] Building release rimless daemon ($TRIPLE)..."
cargo build --release -p rimless-daemon

echo "==> [2/4] Staging daemon as Tauri sidecar..."
mkdir -p apps/desktop/src-tauri/binaries
cp target/release/rimless "apps/desktop/src-tauri/binaries/rimless-${TRIPLE}"
codesign --force --sign - "apps/desktop/src-tauri/binaries/rimless-${TRIPLE}"

echo "==> [3/4] Building macOS Rimless.app bundle..."
cd apps/desktop
npx tauri build --config src-tauri/tauri.sidecar.json --features custom-protocol --bundles app

echo "==> [4/4] Packaging Rimless_${ARCH}.dmg via hdiutil (no Finder AppleScript needed)..."
APP_PATH="src-tauri/target/release/bundle/macos/Rimless.app"
DMG_DIR="src-tauri/target/release/bundle/dmg"
DMG_OUT="${DMG_DIR}/Rimless_0.1.0_${ARCH}.dmg"
STAGE_DIR="$(mktemp -d)"
trap 'rm -rf "$STAGE_DIR"' EXIT
cp -R "$APP_PATH" "$STAGE_DIR/Rimless.app"
ln -s /Applications "$STAGE_DIR/Applications"
mkdir -p "$DMG_DIR"
rm -f "$DMG_OUT"
hdiutil create -volname "Rimless" -srcfolder "$STAGE_DIR" -ov -format UDZO "$DMG_OUT" >/dev/null

echo "==> Bundle artifacts:"
ls -lh "$APP_PATH/Contents/MacOS/" "$DMG_OUT"
