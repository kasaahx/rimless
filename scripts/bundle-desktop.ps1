$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
Set-Location $Root

$Triple = "x86_64-pc-windows-msvc"

Write-Host "==> [1/4] Building release rimless.exe daemon ($Triple)..."
cargo build --release -p rimless-daemon

Write-Host "==> [2/4] Staging daemon as Tauri sidecar..."
$BinDir = Join-Path $Root "apps\desktop\src-tauri\binaries"
New-Item -ItemType Directory -Force -Path $BinDir | Out-Null
Copy-Item -Force (Join-Path $Root "target\release\rimless.exe") (Join-Path $BinDir "rimless-$Triple.exe")

Write-Host "==> [3/4] Building frontend dist..."
Set-Location (Join-Path $Root "apps\desktop")
if (Get-Command pnpm -ErrorAction SilentlyContinue) {
    pnpm build
    Write-Host "==> [4/4] Building Windows MSI + NSIS installer..."
    pnpm tauri build --config src-tauri/tauri.sidecar.json --features custom-protocol
} else {
    npm run build
    Write-Host "==> [4/4] Building Windows MSI + NSIS installer..."
    npx tauri build --config src-tauri/tauri.sidecar.json --features custom-protocol
}

Write-Host "==> Bundle artifacts:"
Get-ChildItem -Recurse (Join-Path $Root "apps\desktop\src-tauri\target\release\bundle") -Include *.msi,*.exe -ErrorAction SilentlyContinue | Select-Object FullName, Length
