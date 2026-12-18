# Stage the bundled Files payload for NAI OS without rebuilding it every time.
#
# Default (recommended): reuse the already-staged, verified Files MSIX verbatim
# (`-ReuseStaged`) — no Files MSBuild, no native-dialog rebuild, no version bump,
# no catalog churn. Files has its own update cadence; NAI OS must not repackage it
# on every Rust/UI delivery just to ship changes it did not touch.
#
# To force a real Files rebuild + repackage (e.g. the Files source updated), set
# `$env:NAI_BUILD_FILES = "1"` (or `-BuildFiles`) — that is
# the explicit feature gate. NAI_BUILD_FILES is honored as "1"/"true"/"yes".
#
# This is the step `build:prepare` runs; it guarantees an incremental NAI OS build
# never spends time on the ~10+ min Files MSIX pipeline unless the user opted in.

[CmdletBinding()]
param(
    [switch]$BuildFiles
)

$buildFiles = $BuildFiles
if (-not $buildFiles) {
    $v = $env:NAI_BUILD_FILES
    if (-not [string]::IsNullOrWhiteSpace($v)) {
        $buildFiles = $v -match '^(1|true|on|yes)$' -or $v -eq '1'
    }
}

$scriptPath = Join-Path $PSScriptRoot 'build-files-app.ps1'
if ($buildFiles) {
    Write-Host "NAI build Files gate: ENABLED (NAI_BUILD_FILES=1) -> full Files rebuild."
    & pwsh -NoProfile -ExecutionPolicy Bypass -File $scriptPath -StageOnly
} else {
    Write-Host "NAI build Files gate: default (reuse staged payload; set NAI_BUILD_FILES=1 to rebuild Files)."
    & pwsh -NoProfile -ExecutionPolicy Bypass -File $scriptPath -StageOnly -ReuseStaged
}
exit $LASTEXITCODE