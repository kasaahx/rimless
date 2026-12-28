# Local development & testing launcher for Rimless (Windows PowerShell)
# Usage:
#   .\scripts\dev.ps1 [dev|run|daemon|ui|install|stop] [-Pull] [-Release] [-Help] [-- daemon_args...]

param(
    [ValidateSet("dev", "run", "daemon", "ui", "install", "stop")]
    [string]$Mode = "dev",
    [switch]$Pull,
    [switch]$Release,
    [switch]$Help,
    [Parameter(ValueFromRemainingArguments = $true)]
    [string[]]$ExtraArgs
)

$ErrorActionPreference = "Stop"

if ($Help) {
    @"
Usage: .\scripts\dev.ps1 [Mode] [-Pull] [-Release] [-Help] [-- daemon_args...]

Modes:
  dev       Hot-reload desktop UI + newly compiled daemon (default)
  run       Build & run release desktop binary directly (fast, no MSI/NSIS step)
  daemon    Run foreground headless daemon with live terminal logs
  ui        Run desktop dev UI attached to an already-running daemon
  install   Build MSI/NSIS installers via bundle-desktop.ps1 and open bundle folder
  stop      Stop any running local Rimless daemon and desktop app

Options:
  -Pull       Run 'git pull --ff-only' before building/starting
  -Release    Use release build for 'daemon' mode
  -Help       Show this help

Environment:
  RUST_LOG    Log filter (default: rimless_daemon=debug,rimless_net=debug,rimless_driver=info)

Examples:
  .\scripts\dev.ps1
  .\scripts\dev.ps1 run -Pull
  .\scripts\dev.ps1 daemon -- --pair-code 123456
  .\scripts\dev.ps1 daemon -Release
  .\scripts\dev.ps1 ui
  .\scripts\dev.ps1 install -Pull
  .\scripts\dev.ps1 stop
"@ | Write-Host
    exit 0
}

$Root = Split-Path -Parent $PSScriptRoot
$DesktopDir = Join-Path $Root "apps\desktop"
$TauriDir = Join-Path $DesktopDir "src-tauri"

# Strip optional leading '--' from pass-through args.
if ($ExtraArgs -and $ExtraArgs.Count -gt 0 -and $ExtraArgs[0] -eq "--") {
    if ($ExtraArgs.Count -gt 1) {
        $ExtraArgs = $ExtraArgs[1..($ExtraArgs.Count - 1)]
    } else {
        $ExtraArgs = @()
    }
}

# Resolve real MSVC rustup toolchain bin directly when present.
$ToolchainBin = Join-Path $env:USERPROFILE ".rustup\toolchains\stable-x86_64-pc-windows-msvc\bin"
if (Test-Path (Join-Path $ToolchainBin "cargo.exe")) {
    $env:PATH = "$ToolchainBin;$env:PATH"
    $env:RUSTC = Join-Path $ToolchainBin "rustc.exe"
    $CargoExe = Join-Path $ToolchainBin "cargo.exe"
} else {
    $CargoExe = "cargo"
}

if (-not $env:RUST_LOG) {
    $env:RUST_LOG = "rimless_daemon=debug,rimless_net=debug,rimless_driver=info"
}

function Find-CliBinary {
    $candidates = @(
        (Join-Path $TauriDir "target\release\rimless-desktop.exe"),
        (Join-Path $TauriDir "target\debug\rimless-desktop.exe"),
        (Join-Path $Root "target\release\rimless.exe"),
        (Join-Path $Root "target\debug\rimless.exe"),
        (Join-Path $env:LOCALAPPDATA "Rimless\rimless.exe")
    )
    foreach ($candidate in $candidates) {
        if (Test-Path $candidate) {
            return $candidate
        }
    }
    $cmd = Get-Command rimless -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    return $null
}

function Stop-LocalDaemon {
    $bin = Find-CliBinary
    if ($bin) {
        try { & $bin stop 2>$null | Out-Null } catch {}
    }
    $procs = Get-Process -Name "rimless" -ErrorAction SilentlyContinue
    if ($procs) {
        $procs | Stop-Process -Force -ErrorAction SilentlyContinue
    }
}

function Stop-LocalDesktop {
    $procs = Get-Process -Name "rimless-desktop" -ErrorAction SilentlyContinue
    if ($procs) {
        $procs | Stop-Process -Force -ErrorAction SilentlyContinue
        Start-Sleep -Milliseconds 300
    }
}

function Stop-LocalAll {
    Write-Host "==> Stopping existing local Rimless processes..." -ForegroundColor Cyan
    Stop-LocalDaemon
    Stop-LocalDesktop
}

function Ensure-FrontendDeps {
    $hasPnpm = [bool](Get-Command pnpm -ErrorAction SilentlyContinue)
    $nodeModules = Join-Path $DesktopDir "node_modules"
    $lockFile = Join-Path $DesktopDir "pnpm-lock.yaml"
    $modulesMarker = Join-Path $nodeModules ".modules.yaml"
    $needsInstall = (-not (Test-Path $nodeModules))
    if (-not $needsInstall -and $hasPnpm -and (Test-Path $lockFile) -and (Test-Path $modulesMarker)) {
        if ((Get-Item $lockFile).LastWriteTimeUtc -gt (Get-Item $modulesMarker).LastWriteTimeUtc) {
            $needsInstall = $true
        }
    }
    if ($needsInstall) {
        Write-Host "==> Installing desktop frontend dependencies..." -ForegroundColor Cyan
        Push-Location $DesktopDir
        try {
            if ($hasPnpm) {
                pnpm install --frozen-lockfile
            } else {
                npm install
            }
            if ($LASTEXITCODE -ne 0) { throw "Frontend dependency installation failed" }
        } finally {
            Pop-Location
        }
    }
}

function Invoke-FrontendBuild {
    Write-Host "==> Building desktop frontend..." -ForegroundColor Cyan
    Push-Location $DesktopDir
    try {
        if (Get-Command pnpm -ErrorAction SilentlyContinue) {
            pnpm build
        } else {
            npm run build
        }
        if ($LASTEXITCODE -ne 0) { throw "Frontend build failed" }
    } finally {
        Pop-Location
    }
}

function Invoke-TauriDev {
    Push-Location $DesktopDir
    try {
        if (Get-Command pnpm -ErrorAction SilentlyContinue) {
            pnpm tauri dev
        } else {
            $override = Join-Path $env:TEMP ("rimless-dev-" + [guid]::NewGuid() + ".json")
            try {
                Set-Content -Encoding Ascii -Path $override -Value '{"build":{"beforeDevCommand":"npm run dev"}}'
                npx --no-install tauri dev --config $override
            } finally {
                Remove-Item -LiteralPath $override -ErrorAction SilentlyContinue
            }
        }
        if ($LASTEXITCODE -ne 0) { throw "tauri dev exited with code $LASTEXITCODE" }
    } finally {
        Pop-Location
    }
}

if ($Pull) {
    Write-Host "==> Pulling latest commits (git pull --ff-only)..." -ForegroundColor Cyan
    & git -C $Root pull --ff-only
    if ($LASTEXITCODE -ne 0) { throw "git pull failed" }
}

switch ($Mode) {
    "stop" {
        Stop-LocalAll
        Write-Host "==> Done." -ForegroundColor Green
    }

    "daemon" {
        Stop-LocalDaemon
        $cargoArgs = @("run", "-p", "rimless-daemon")
        if ($Release) { $cargoArgs += "--release" }
        $cargoArgs += @("--", "start")
        if ($ExtraArgs) { $cargoArgs += $ExtraArgs }
        Write-Host "==> Starting foreground daemon (RUST_LOG=$($env:RUST_LOG))..." -ForegroundColor Cyan
        Push-Location $Root
        try {
            & $CargoExe @cargoArgs
            if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        } finally {
            Pop-Location
        }
    }

    "ui" {
        Stop-LocalDesktop
        Ensure-FrontendDeps
        Write-Host "==> Launching desktop dev UI (keeping existing daemon)..." -ForegroundColor Cyan
        $env:RIMLESS_RESTART_DAEMON = "0"
        Invoke-TauriDev
    }

    "dev" {
        Stop-LocalAll
        Ensure-FrontendDeps
        Write-Host "==> Starting desktop dev mode (RUST_LOG=$($env:RUST_LOG))..." -ForegroundColor Cyan
        $env:RIMLESS_RESTART_DAEMON = "1"
        try {
            Invoke-TauriDev
        } finally {
            Stop-LocalDaemon
        }
    }

    "run" {
        Stop-LocalAll
        Ensure-FrontendDeps
        Invoke-FrontendBuild
        Write-Host "==> Running release desktop binary (RUST_LOG=$($env:RUST_LOG))..." -ForegroundColor Cyan
        $env:RIMLESS_RESTART_DAEMON = "1"
        Push-Location $TauriDir
        try {
            & $CargoExe run --release --features custom-protocol
            if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        } finally {
            Pop-Location
            Stop-LocalDaemon
        }
    }

    "install" {
        Ensure-FrontendDeps
        Stop-LocalAll
        & (Join-Path $Root "scripts\bundle-desktop.ps1")
        $bundleDir = Join-Path $TauriDir "target\release\bundle"
        Write-Host "==> Installers ready in $bundleDir" -ForegroundColor Green
        Start-Process explorer.exe $bundleDir
    }
}
