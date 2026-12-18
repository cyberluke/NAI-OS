# Copyright (c) NAI OS
# Licensed under the MIT License.
#
# bump-version.ps1  —  automated, atomic NAI OS version bump across every file
#
# WHY THIS EXISTS (read before editing by hand):
# Windows reference-counts an installed MSIX by its identity+version. Shipping a
# build at the SAME version string as the running install means the OS keeps the
# stale binary and NO fix ever runs. Every delivery MUST ship a bumped version,
# and the bump MUST be applied to ALL version files together so they never drift.
# The five files are: package.json (canonical, read by src/tauri.conf.json),
# src/Cargo.toml (Rust binary), libs/core/Cargo.toml (seelen-core crate),
# libs/core/deno.json (TS lib), and Cargo.lock (NAI-OS + seelen-core entries,
# which cargo regenerates — never string-replace the lock).
#
# This script is the ONLY sanctioned way to bump. Do not hand-edit versions.
#
# Usage:
#   pwsh ./scripts/bump-version.ps1              # -- version unchanged, just show current + sync Cargo.lock
#   pwsh ./scripts/bump-version.ps1 -NewVersion 2.8.90         # bump 2.8.89 -> 2.8.90 everywhere
#   pwsh ./scripts/bump-version.ps1 -NewVersion 2.8.90 -SkipLockCheck   # bump, don't wait for a cargo lock verify

param(
    [string]$NewVersion,
    [switch]$SkipLockCheck
)

$ErrorActionPreference = "Stop"
$repo = Split-Path -Parent $PSScriptRoot
Set-Location $repo

# --- canonical source of the current version ---------------------------------
$packageJson = Get-Content -Raw (Join-Path $repo "package.json")
$current = ([regex]'"version"\s*:\s*"([^"]+)"').Match($packageJson).Groups[1].Value
if (-not $current) { throw "could not read current version from package.json" }

Write-Output "current version: $current"

# --- the four principal files that hold the plain version --------------------
# (src/tauri.conf.json reads "../package.json" so it needs no change itself.)
$targets = @(
    (Join-Path $repo "package.json"),
    (Join-Path $repo "src\Cargo.toml"),
    (Join-Path $repo "libs\core\Cargo.toml"),
    (Join-Path $repo "libs\core\deno.json")
)

foreach ($f in $targets) {
    if (-not (Test-Path -LiteralPath $f)) { throw "missing version file: $f" }
    $raw = Get-Content -Raw $f
    $shown = $null
    if ($raw -match '"version"\s*:\s*"([^"]+)"') { $shown = $Matches[1] }
    elseif ($raw -match '^version\s*=\s*"([^"]+)"') { $shown = $Matches[1] }
    Write-Output ("  {0} -> {1}" -f (Split-Path $f -Leaf), ($shown -or "n/a"))
}

if ($NewVersion) {
    if ($NewVersion -notmatch '^\d+\.\d+\.\d+$') {
        throw "NewVersion must be of the form X.Y.Z (got '$NewVersion')"
    }
    Write-Output "bumping -> $NewVersion in every version file (normalizes any drift)..."

    # Per-file: replace whatever X.Y.Z that file currently holds with NewVersion.
    # This is robust against a partially-bumped tree (e.g. an interrupted run that
    # touched package.json + deno.json but not the Cargo manifsets).
    $targets | ForEach-Object {
        $f = $_
        $raw = Get-Content -Raw $f
        $fileCurrent = $null
        if ($raw -match '"version"\s*:\s*"([^"]+)"')       { $fileCurrent = $Matches[1] }
        elseif ($raw -match '(?m)^version\s*=\s*"([^"]+)"') { $fileCurrent = $Matches[1] }

        # JSON files: "version": "X.Y.Z"  |  TOML files: version = "X.Y.Z"
        $patternJSON = '"version"\s*:\s*"'  + ([regex]::Escape($fileCurrent)) + '"'
        $patternTOML = '(?m)^version\s*=\s*"' + ([regex]::Escape($fileCurrent)) + '"'

        $newRaw = $raw
        if ($newRaw -match $patternJSON) { $newRaw = $newRaw -replace $patternJSON, ('"version": "' + $NewVersion + '"') }
        if ($newRaw -match $patternTOML) { $newRaw = $newRaw -replace $patternTOML, ('version = "' + $NewVersion + '"') }

        if ($newRaw -ne $raw) {
            $newRaw | Set-Content -NoNewline $f
            Write-Output ("  bumped: {0}  ({1} -> {2})" -f (Split-Path $f -Leaf), $fileCurrent, $NewVersion)
        } else {
            Write-Output ("  skip:   {0}  (already at {1})" -f (Split-Path $f -Leaf), $fileCurrent)
        }
    }

    $current = $NewVersion
}

Write-Output "`n--- verifying all files agree on $current ---"
foreach ($f in $targets) {
    $raw = Get-Content -Raw $f
    if ($raw -match [regex]::Escape($current)) { Write-Output ("  OK  {0}" -f (Split-Path $f -Leaf)) }
    else {
        $shown = $null
        if ($raw -match '"version"\s*:\s*"([^"]+)"') { $shown = $Matches[1] }
        elseif ($raw -match '^version\s*=\s*"([^"]+)"') { $shown = $Matches[1] }
        Write-Output ("  !!  {0} does not contain {1} (has: {2})" -f (Split-Path $f -Leaf), $current, $shown)
        Write-Error "version drift detected — fix before building"
    }
}

# --- Cargo.lock ---------------------------------------------------------------
# Regenerate the lock entries by asking cargo, exactly like a build would. Never
# string-replace Cargo.lock (the repo forbids it: it can write garbage into the
# NAI-OS / seelen-core entries and break the whole lock).
try {
    $lockBefore = (Get-FileHash Cargo.lock).Hash
    Write-Output "`nregenerating Cargo.lock so it tracks the bump (cargo update -p NAI-OS libs, not string-replace)..."
    cargo update -p NAI-OS -p seelen-core *> $null
    Write-Output "  cargo update exit: $LASTEXITCODE"
    if ($SkipLockCheck) {
        Write-Output "  (skip lock verify requested)"
    } else {
        Start-Sleep -Seconds 1
        $lockAfter = (Get-FileHash Cargo.lock).Hash
        if ($lockBefore -ne $lockAfter) { Write-Output "  Cargo.lock changed (regenerated)" }
        else { Write-Output "  Cargo.lock unchanged (already consistent or cargo update was a no-op)" }
        Write-Output "  lock NAI-OS entry:"
        Select-String -Path Cargo.lock -Pattern 'name = "NAI-OS"' -Context 0,2 | ForEach-Object { $_.Context.PostContext }
        Write-Output "  lock seelen-core entry:"
        Select-String -Path Cargo.lock -Pattern 'name = "seelen-core"' -Context 0,2 | ForEach-Object { $_.Context.PostContext }
    }
} catch {
    Write-Warning "cargo update failed: $_  (Cargo.lock may need the delivery build itself to regenerate it)"
}

Write-Output "`ndone. Heaviest verification is to run the delivery build:"
Write-Output "  pwsh ./scripts/build-release-local.ps1 -Install"