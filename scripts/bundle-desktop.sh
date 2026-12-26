#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

ARCH="$(uname -m)"

echo "==> [1/2] Building unified single-binary macOS Rimless.app bundle ($ARCH)..."
rm -rf apps/desktop/src-tauri/binaries
cd apps/desktop
npx tauri build --features custom-protocol --bundles app

echo "==> [2/2] Packaging Rimless_${ARCH}.dmg via hdiutil (no Finder AppleScript needed)..."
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

echo "==> Bundle artifacts (single unified binary):"
ls -lh "$APP_PATH/Contents/MacOS/" "$DMG_OUT"
