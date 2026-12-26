#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

ARCH="$(uname -m)"

echo "==> [1/2] Building unified single-binary macOS Rimless.app bundle ($ARCH)..."
cd apps/desktop
pnpm tauri build --features custom-protocol --bundles app

echo "==> [2/2] Packaging Rimless_${ARCH}.dmg via hdiutil (no Finder AppleScript needed)..."
APP_PATH="src-tauri/target/release/bundle/macos/Rimless.app"
DMG_DIR="src-tauri/target/release/bundle/dmg"
VERSION="$(node -p "require('./src-tauri/tauri.conf.json').version")"
DMG_OUT="${DMG_DIR}/Rimless_${VERSION}_${ARCH}.dmg"
STAGE_DIR="$(mktemp -d)"
trap 'rm -rf "$STAGE_DIR"' EXIT
cp -R "$APP_PATH" "$STAGE_DIR/Rimless.app"
ln -s /Applications "$STAGE_DIR/Applications"
mkdir -p "$DMG_DIR"
hdiutil create -volname "Rimless" -srcfolder "$STAGE_DIR" -ov -format UDZO "$DMG_OUT" >/dev/null

echo "==> Bundle artifacts (single unified binary):"
ls -lh "$APP_PATH/Contents/MacOS/" "$DMG_OUT"
