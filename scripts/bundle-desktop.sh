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

echo "==> [3/4] Building frontend dist..."
cd apps/desktop
npm run build

echo "==> [4/4] Building macOS Rimless.app + .dmg bundle..."
npx tauri build --config src-tauri/tauri.sidecar.json --features custom-protocol --bundles app,dmg

echo "==> Bundle artifacts:"
ls -lh src-tauri/target/release/bundle/macos/ src-tauri/target/release/bundle/dmg/ 2>/dev/null || true
