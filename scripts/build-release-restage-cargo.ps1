# Copyright (c) NAI OS
# Focused NAI-OS release build against a PRE-STAGED dist (driven when dist/runtime
# is already complete/stable). Runs ONLY the cargo release build with the proper
# NAI_LOCAL_BUILD=1 (skips MSIX signing) and fast-msix profile overrides -- the
# same env the full build-release-local.ps1 sets. Use after stage:npilot has fully
# populated dist/runtime; avoids re-running build:ui (which wipes+restages and can
# race the embed under PR7's larger npilot payload).
param([string]$Target = "x86_64-pc-windows-msvc")
$ErrorActionPreference="Stop"
Set-Location (Split-Path -Parent $PSScriptRoot)
if (-not (Test-Path "dist-runtime/npilot-agent/app/node_modules/@esbuild/win32-x64/package.json")) {
    Write-Error "dist-runtime not fully staged (missing esbuild). Run: npm run stage:npilot"
    exit 2
}
$env:NAI_LOCAL_BUILD = "1"
$env:CARGO_PROFILE_RELEASE_LTO = "off"
$env:CARGO_PROFILE_RELEASE_CODEGEN_UNITS = "16"
$env:CARGO_PROFILE_RELEASE_OPT_LEVEL = "1"
$env:CARGO_PROFILE_RELEASE_INCREMENTAL = "true"
Write-Output "NAI_LOCAL_BUILD=$($env:NAI_LOCAL_BUILD)  dist-runtime staged OK"
cargo build --release --features custom-protocol --target $Target -p NAI-OS -p sluhk
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
Write-Output "cargo release OK"
