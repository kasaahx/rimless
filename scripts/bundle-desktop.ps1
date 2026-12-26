$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
Set-Location $Root

$BinDir = Join-Path $Root "apps\desktop\src-tauri\binaries"
if (Test-Path $BinDir) {
    Remove-Item -Recurse -Force $BinDir
}

Write-Host "==> [1/2] Building frontend dist..."
Set-Location (Join-Path $Root "apps\desktop")
if (Get-Command pnpm -ErrorAction SilentlyContinue) {
    pnpm build
    Write-Host "==> [2/2] Building unified single-binary Windows MSI + NSIS installer..."
    pnpm tauri build --features custom-protocol
} else {
    npm run build
    Write-Host "==> [2/2] Building unified single-binary Windows MSI + NSIS installer..."
    npx tauri build --features custom-protocol
}

Write-Host "==> Bundle artifacts (single unified binary):"
Get-ChildItem -Recurse (Join-Path $Root "apps\desktop\src-tauri\target\release\bundle") -Include *.msi,*.exe -ErrorAction SilentlyContinue | Select-Object FullName, Length
