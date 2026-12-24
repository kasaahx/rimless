# Rimless one-command Windows 10/11 installer, Firewall & elevated auto-start setup
# Usage (run in elevated PowerShell):
#   .\scripts\setup-windows.ps1 [-PairCode 123456] [-SkipService]

param(
    [string]$PairCode = "",
    [switch]$SkipService
)

$ErrorActionPreference = "Stop"
$RootDir = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
$InstallDir = Join-Path $env:LOCALAPPDATA "Rimless"
$BinDest = Join-Path $InstallDir "rimless.exe"

# Resolve real MSVC rustup toolchain bin directly (avoids OpenSSH symlink traversal issues)
$ToolchainBin = Join-Path $env:USERPROFILE ".rustup\toolchains\stable-x86_64-pc-windows-msvc\bin"
if (Test-Path (Join-Path $ToolchainBin "cargo.exe")) {
    $env:PATH = "$ToolchainBin;$env:PATH"
    $env:RUSTC = Join-Path $ToolchainBin "rustc.exe"
    $CargoExe = Join-Path $ToolchainBin "cargo.exe"
} else {
    $CargoExe = "cargo"
}

Write-Host "==> [1/4] Building release rimless.exe..." -ForegroundColor Cyan
Push-Location $RootDir
try {
    & $CargoExe build --release -p rimless-daemon
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
} finally {
    Pop-Location
}

Write-Host "==> [2/4] Installing rimless.exe to $BinDest..." -ForegroundColor Cyan
New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
if (Test-Path $BinDest) {
    & $BinDest stop 2>$null | Out-Null
    Start-Sleep -Milliseconds 400
}
Copy-Item -Force (Join-Path $RootDir "target\release\rimless.exe") $BinDest

if (-not $SkipService) {
    Write-Host "==> [3/4] Configuring Windows Defender Firewall & elevated logon task..." -ForegroundColor Cyan
    $svcArgs = @("install-service", "--role", "start", "--apply")
    if ($PairCode) { $svcArgs += @("--pair-code", $PairCode) }
    & $BinDest @svcArgs
    if ($LASTEXITCODE -ne 0) {
        Write-Warning "Auto-start task requires an elevated (Administrator) PowerShell. Starting daemon in background instead."
        $startArgs = @("start")
        if ($PairCode) { $startArgs += @("--pair-code", $PairCode) }
        Start-Process -FilePath $BinDest -ArgumentList $startArgs -WindowStyle Hidden
    }
} else {
    Write-Host "==> [3/4] Skipping auto-start installation (-SkipService)." -ForegroundColor Yellow
}

Start-Sleep -Seconds 2
Write-Host "==> [4/4] Live daemon status:" -ForegroundColor Cyan
& $BinDest status
Write-Host ""
Write-Host "Done! Rimless installed at $BinDest" -ForegroundColor Green
