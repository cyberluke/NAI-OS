#requires -Version 7.0
<#
.SYNOPSIS
  Install an already-verified, staged NAI OS MSIX and wait for the coordinated
  Lattice activation. Production deployment is explicitly gated by
  -AuthorizeProductionDeployment.

.DESCRIPTION
  This script does NOT build or modify anything. It:
    1. verifies the MSIX SHA-256, Authenticode signer, package identity/version
       and the exact packaged Lattice host + manifest + dashboard identity;
    2. stops the running shell/service and restores the native taskbar;
    3. removes the prior NAI.NAIOS package and installs the staged MSIX;
    4. preserves the Pulse desktop key and the existing auto-start task;
    5. launches the new package and waits for the corrected supervisor to
       activate the bundled Lattice runtime;
    6. prints the post-activation state (active release, hold, endpoint).

  It does not roll back automatically. If activation fails, use
  rollback-lattice-runtime.ps1.

.EXAMPLE
  pwsh ./scripts/install-staged-msix.ps1 `
    -Msix target/x86_64-pc-windows-msvc/release/bundle/msix/NAI.OS_2.8.175.0_x64.msix `
    -MsixSha256 <sha256> `
    -ExpectedVersion 2.8.175.0 `
    -ExpectedHostSha256 9d163f... `
    -ExpectedManifestSha256 3788834... `
    -ExpectedDashboardBlake3 80f1c19... `
    -AuthorizeProductionDeployment
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$Msix,
    [Parameter(Mandatory = $true)][string]$MsixSha256,
    [Parameter(Mandatory = $true)][string]$ExpectedVersion,
    [Parameter(Mandatory = $true)][string]$ExpectedHostSha256,
    [Parameter(Mandatory = $true)][string]$ExpectedManifestSha256,
    [string]$ExpectedDashboardBlake3 = '06bc5ca2967535f6a3413aee99a16a35768a483b1c0b26c53043006dc31174c0',
    [string]$ExpectedActiveVersion = '0.1.35',
    [int]$ActivationTimeoutSeconds = 180,
    [switch]$AuthorizeProductionDeployment
)

$ErrorActionPreference = 'Stop'
if (-not $AuthorizeProductionDeployment) {
    throw 'Production deployment is not authorized. Re-run with -AuthorizeProductionDeployment only after explicit CTO authorization.'
}
$Msix = (Resolve-Path -LiteralPath $Msix).Path
$repo = Split-Path -Parent $PSScriptRoot
$verifier = Join-Path $PSScriptRoot 'verify-staged-msix.ps1'
$evidence = Join-Path (Split-Path -Parent $Msix) 'install-preflight-evidence.json'

& pwsh -NoProfile -ExecutionPolicy Bypass -File $verifier `
    -Msix $Msix `
    -ExpectedHostSha256 $ExpectedHostSha256 `
    -ExpectedManifestSha256 $ExpectedManifestSha256 `
    -ExpectedDashboardBlake3 $ExpectedDashboardBlake3 `
    -ExpectedVersion $ExpectedVersion `
    -ExpectedHostVersion $ExpectedActiveVersion `
    -OutFile $evidence
if ($LASTEXITCODE -ne 0) { throw 'staged MSIX verification failed; refusing to install' }

$actualMsixSha = (Get-FileHash -LiteralPath $Msix -Algorithm SHA256).Hash.ToLowerInvariant()
if ($actualMsixSha -ne $MsixSha256.Trim().ToLowerInvariant()) {
    throw "MSIX SHA-256 mismatch: expected $($MsixSha256.Trim().ToLowerInvariant()), got $actualMsixSha"
}

$installed = Get-AppxPackage -Name 'NAI.NAIOS' -ErrorAction SilentlyContinue
$publisher = 'CN=NAI OS, O=NANOTRIK.AI'
if ($installed -and $installed.Publisher -ne $publisher) {
    throw "installed NAI.NAIOS publisher '$($installed.Publisher)' does not match '$publisher'"
}

$sideloadedService = Join-Path $env:LOCALAPPDATA 'Microsoft\WindowsApps\nai-os-service.exe'

Write-Host '[install] stopping NAI OS shell and service'
Get-Process -Name 'NAI-OS', 'nai-os-service' -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Seconds 2

$taskbarRestored = $false
if (Test-Path -LiteralPath $sideloadedService) {
    try {
        & $sideloadedService restore-taskbar | Out-Host
        $taskbarRestored = ($LASTEXITCODE -eq 0)
    } catch {
        Write-Warning "native taskbar restore via service failed: $_"
    }
}
if (-not $taskbarRestored) {
    $diagnoseTaskbar = Join-Path $PSScriptRoot 'diagnose-taskbar-state.ps1'
    if (-not (Test-Path -LiteralPath $diagnoseTaskbar)) {
        throw 'direct native taskbar restore helper missing; aborting before removing the package'
    }
    & pwsh -NoProfile -File $diagnoseTaskbar -ForceShow | Out-Host
    if ($LASTEXITCODE -ne 0) { throw 'direct native taskbar restore failed; aborting before removing the package' }
}

if ($installed) {
    Write-Host "[install] removing prior package $($installed.PackageFullName)"
    Remove-AppxPackage -Package $installed.PackageFullName -ErrorAction Stop
    Start-Sleep -Seconds 2
}

Write-Host "[install] adding $Msix"
Add-AppxPackage -Path $Msix -ErrorAction Stop
$package = Get-AppxPackage -Name 'NAI.NAIOS'
if (-not $package) { throw 'NAI.NAIOS package is not registered after Add-AppxPackage' }
if ([string]$package.Version -ne $ExpectedVersion) {
    throw "installed version $($package.Version) does not match expected $ExpectedVersion"
}
Write-Host "[install] installed $($package.PackageFullName)"

$provisionPulse = Join-Path $PSScriptRoot 'provision-pulse-desktop-key.ps1'
if (Test-Path -LiteralPath $provisionPulse) {
    try { & $provisionPulse | Out-Host } catch { Write-Warning "Pulse desktop key provisioning failed: $_" }
}

$serviceTask = Get-ScheduledTask -TaskPath '\NAI OS\' -TaskName 'NAI OS Service' -ErrorAction SilentlyContinue
if ($serviceTask -and $serviceTask.State -ne 'Disabled') {
    Write-Host "[install] auto-start task already registered ($($serviceTask.State))"
} elseif (Test-Path -LiteralPath $sideloadedService) {
    Write-Host '[install] registering auto-start task (may prompt UAC)'
    Start-Process -FilePath $sideloadedService -ArgumentList 'install' -Verb RunAs -Wait
} else {
    Write-Warning 'auto-start task not registered: service alias missing'
}

# MSIX has no uninstall hook. Arm the out-of-package wallpaper cleanup now
# (elevated) so a Settings uninstall triggers the AppX removal event; the
# service also writes an HKCU logon fallback that works without elevation.
$wallpaperTask = Get-ScheduledTask -TaskPath '\NAI OS\' -TaskName 'NAI OS Wallpaper Cleanup' -ErrorAction SilentlyContinue
if ((-not $wallpaperTask) -and (Test-Path -LiteralPath $sideloadedService)) {
    Write-Host '[install] arming wallpaper uninstall cleanup (may prompt UAC)'
    try {
        Start-Process -FilePath $sideloadedService -ArgumentList 'install-wallpaper-cleanup' -Verb RunAs -Wait
    } catch {
        Write-Warning "wallpaper uninstall cleanup was not armed: $_"
    }
}

$apps = @((Get-AppxPackageManifest $package).Package.Applications.Application)
$shellApp = $apps | Where-Object { [string]$_.Executable -eq 'NAI-OS.exe' } | Select-Object -First 1
if (-not $shellApp) {
    $shellApp = $apps | Where-Object { [string]$_.Id -eq 'App' } | Select-Object -First 1
}
if (-not $shellApp) {
    throw "package $($package.PackageFullName) has no NAI-OS.exe application entry"
}
$appId = [string]$shellApp.Id
$aumid = "$($package.PackageFamilyName)!$appId"
Write-Host "[install] launching $aumid"
Start-Process "shell:AppsFolder\$aumid"

$activePath = Join-Path $env:LOCALAPPDATA 'NAI\Lattice\active.json'
$endpointPath = Join-Path $env:LOCALAPPDATA 'NAI\Lattice\v1\endpoint.json'
$deadline = (Get-Date).AddSeconds($ActivationTimeoutSeconds)
$activated = $false
while ((Get-Date) -lt $deadline) {
    if (Test-Path -LiteralPath $activePath) {
        try {
            $active = Get-Content -LiteralPath $activePath -Raw | ConvertFrom-Json
            $activeVersion = $null
            $isAtLeast = [version]::TryParse([string]$active.version, [ref]$activeVersion) -and
                ($activeVersion -ge [version]$ExpectedActiveVersion)
            if ($isAtLeast) {
                if (Test-Path -LiteralPath $endpointPath) {
                    $endpoint = Get-Content -LiteralPath $endpointPath -Raw | ConvertFrom-Json
                    if ($endpoint.pid -and (Get-Process -Id $endpoint.pid -ErrorAction SilentlyContinue)) {
                        $activated = $true
                        break
                    }
                }
            }
        } catch { }
    }
    Start-Sleep -Milliseconds 500
}

$state = [ordered]@{
    installedPackage = $package.PackageFullName
    installedVersion = [string]$package.Version
    msix = $Msix
    msixSha256 = $actualMsixSha
    active = $(if (Test-Path -LiteralPath $activePath) { Get-Content -LiteralPath $activePath -Raw | ConvertFrom-Json } else { $null })
    endpoint = $(if (Test-Path -LiteralPath $endpointPath) { Get-Content -LiteralPath $endpointPath -Raw | ConvertFrom-Json } else { $null })
    activated = $activated
}
$state | ConvertTo-Json -Depth 8
if (-not $activated) {
    throw "Lattice activation did not reach at least $ExpectedActiveVersion within ${ActivationTimeoutSeconds}s; use rollback-lattice-runtime.ps1"
}
