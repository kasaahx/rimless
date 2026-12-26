$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent $PSScriptRoot
Push-Location (Join-Path $Root "apps\desktop")
try {
    # Tauri runs the frontend build via beforeBuildCommand.
    Write-Host "==> Building Rimless MSI and NSIS installers..."
    if (Get-Command pnpm -ErrorAction SilentlyContinue) {
        pnpm tauri build --features custom-protocol --bundles 'msi,nsis'
    } else {
        # Override the pnpm hook for npm-only environments.
        $Override = Join-Path $env:TEMP ("rimless-" + [guid]::NewGuid() + ".json")
        try {
            Set-Content -Encoding Ascii -Path $Override -Value '{"build":{"beforeBuildCommand":"npm run build"}}'
            npx --no-install tauri build --config $Override --features custom-protocol --bundles 'msi,nsis'
        } finally {
            Remove-Item -LiteralPath $Override -ErrorAction SilentlyContinue
        }
    }
    if ($LASTEXITCODE -ne 0) { throw "Tauri build failed with exit code $LASTEXITCODE" }

    $Bundle = "src-tauri\target\release\bundle"
    foreach ($pattern in 'msi\*.msi', 'nsis\*-setup.exe') {
        $files = Get-ChildItem -Path (Join-Path $Bundle $pattern) -File
        if (-not $files) { throw "Missing installer: $pattern" }
        $files | Get-FileHash -Algorithm SHA256 | Format-List Path, Hash
    }
} finally {
    Pop-Location
}
