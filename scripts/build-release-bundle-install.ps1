# Copyright (c) NAI OS
# Post-cargo bundling + install for NAI-OS, to be run AFTER the release binary is
# already built (scripts/build-release-restage-cargo.ps1) and dist/runtime is
# staged. Mirrors the tail of build-release-local.ps1 (lines 111-192) so a
# delivery that built cargo separately can still bundle + sideload correctly.
param([string]$Target = "x86_64-pc-windows-msvc")
$ErrorActionPreference = "Stop"
$repo = Split-Path -Parent $PSScriptRoot
$targetRoot = Join-Path $repo "target"
Set-Location $repo

# Fabric host build/stage (same as using build-release-local.ps1)
& (Join-Path $PSScriptRoot "ensure-fabric-host.ps1") -Target $Target
if ($LASTEXITCODE -ne 0) { Write-Error "fabric host build/stage failed"; exit $LASTEXITCODE }

# Bundle
& npx tsx scripts/files-bundle.ts --record-native (Join-Path $targetRoot "$Target/release")
if ($LASTEXITCODE -ne 0) { throw 'Native build receipt could not be recorded.' }
npx tsx scripts/bundle.msix.ts --target $Target
if ($LASTEXITCODE -ne 0) { throw "msix bundling failed" }

$msix = Get-ChildItem -LiteralPath (Join-Path $repo "target/$Target/release/bundle/msix") -Filter "*.msix" |
    Sort-Object LastWriteTime -Descending | Select-Object -First 1
if (-not $msix) { throw "no msix produced" }
Write-Output "MSIX: $($msix.FullName) ($([math]::Round($msix.Length / 1MB, 1)) MB)"
& npx tsx scripts/provenance-check.ts --installer $msix.FullName
if ($LASTEXITCODE -ne 0) { throw 'Final installer provenance validation failed.' }

& (Join-Path $PSScriptRoot "prune-target.ps1") -TargetRoot $targetRoot

# Seamless Sideload / Upgrade (stop gracefully -> restore taskbar -> upgrade)
$seamlessInstaller = Join-Path $PSScriptRoot "install-msix-seamless.ps1"
& $seamlessInstaller -MsixPath $msix.FullName -SkipRelaunch
if ($LASTEXITCODE -ne 0) {
    throw "Seamless MSIX installation failed (exit $LASTEXITCODE)"
}

# MSIX has no uninstall hook. Arm the out-of-package wallpaper cleanup now.
# The service also writes an HKCU logon fallback for unelevated installs.
$sideloadedService = Join-Path $env:LOCALAPPDATA 'Microsoft\WindowsApps\nai-os-service.exe'
$wallpaperTask = Get-ScheduledTask -TaskPath '\NAI OS\' -TaskName 'NAI OS Wallpaper Cleanup' -ErrorAction SilentlyContinue
if ((-not $wallpaperTask) -and (Test-Path -LiteralPath $sideloadedService)) {
    Write-Output "arming wallpaper uninstall cleanup (may prompt UAC)"
    try {
        Start-Process -FilePath $sideloadedService -ArgumentList 'install-wallpaper-cleanup' -Verb RunAs -Wait
    } catch {
        Write-Warning "wallpaper uninstall cleanup was not armed: $_"
    }
}

& $seamlessInstaller -MsixPath $msix.FullName -LaunchOnly
if ($LASTEXITCODE -ne 0) {
    throw "Seamless post-install relaunch failed (exit $LASTEXITCODE)"
}
