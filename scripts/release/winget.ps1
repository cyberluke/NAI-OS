# Copyright (c) NAI OS / NANOTRIK.AI
# Licensed under the MIT License.
#
# winget.ps1 — generate a winget manifest for NAI OS hosted on the sovereign R2
# bucket (https://www.nai-haus.com). Complement to the existing `msix.yml`
# winget-releaser path (which pulls the STORE-signed MSIX from GitHub release
# assets). This variant publishes the R2-hosted MSIX directly when you want a
# fast, store-independent winget install for early customers.
#
# The bucket root `latest.json` written by r2-release.ps1 (with `-Latest`) is
# used here so the per-channel manifest stays stable across patch releases:
# re-running this generator bumps only the resolved version/SHA in winget.
#
# Output layout (winget community repo structure):
#   manifests/n/NAI OS/<Version>/NAI OS.installer.yaml
#   manifests/n/NAI OS/<Version>/NAI OS.locale.en-US.yaml
#   manifests/n/NAI OS/<Version>/NAI OS.yaml
#
# Usage:
#   pwsh ./scripts/release/winget.ps1 -Version 2.8.73 -MsixSha256 <sha256> -Arch x64
#   pwsh ./scripts/release/winget.ps1 -Version 2.8.73 -LatestJsonPath ./latest.json -Arch x64

param(
    [Parameter(Mandatory = $true)]
    [string]$Version,

    [string]$MsixSha256 = "",          # sha256 of the MSIX (reads latest.json if omitted)
    [string]$LatestJsonPath = "",      # optional local latest.json written by r2-release.ps1
    [ValidateSet('x64', 'arm64')]
    [string]$Arch = 'x64',
    [string]$OutDir = "",              # defaults to <repo>/dist/winget
    [switch]$Clean
)

$ErrorActionPreference = "Stop"
$repo = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path

if ($LatestJsonPath -and (Test-Path $LatestJsonPath)) {
    $latest = Get-Content $LatestJsonPath -Raw | ConvertFrom-Json
    if (-not $MsixSha256) { $MsixSha256 = $latest.artifacts.msix.sha256 }
}

$version = ($Version.Trim() -replace '^v', '')
$publisherDir = "NAI OS"
$id = "NAI.NAIOS"          # must match the AppxManifest <Identity Name=...>
$url = "https://www.nai-haus.com/nai-os/$version/NAI.OS_${version}_${Arch}.msix"
if (-not $MsixSha256) { throw "MsixSha256 is required (pass it or provide latest.json)." }

$outDir = if ($OutDir) { $OutDir } else { Join-Path $repo "dist\winget" }
$manifestBase = Join-Path $outDir "manifests"
$target = Join-Path $manifestBase "$publisherDir\$version"
if ($Clean -and (Test-Path $target)) { Remove-Item -LiteralPath $target -Recurse -Force }
New-Item -ItemType Directory -Path $target -Force | Out-Null

# --- NAI OS.installer.yaml ---------------------------------------------------
$installer = @"
PackageIdentifier: $id
PackageVersion: $version
InstallerType: msix
InstallerSwitches:
  Silent: /quiet
  SilentWithProgress: /quiet
Installers:
- Architecture: $Arch
  InstallerUrl: $url
  InstallerSha256: $MsixSha256
  SignatureSha256: $MsixSha256
ManifestType: installer
ManifestVersion: 1.6.0
"@
Set-Content -LiteralPath (Join-Path $target "NAI OS.installer.yaml") -Value $installer -Encoding ascii

# --- NAI OS.locale.en-US.yaml ------------------------------------------------
$locale = @"
PackageIdentifier: $id
PackageVersion: $version
PackageLocale: en-US
Publisher: NANOTRIK.AI
PublisherUrl: https://www.nai-haus.com
PublisherSupportUrl: https://github.com/cyberluke/NAI-OS/issues
PrivacyUrl: https://www.nai-haus.com/privacy
PackageName: NAI OS
PackageUrl: https://www.nai-haus.com/naios/
License: MIT
LicenseUrl: https://github.com/cyberluke/NAI-OS/blob/main/LICENSE
ShortDescription: Deterministic ambient Windows shell, N-Pilot, and the NAI suite with on-device AI.
Tags:
- shell
- desktop
- npilot
- ai
- windows
- ambient
ManifestType: defaultLocale
ManifestVersion: 1.6.0
"@
Set-Content -LiteralPath (Join-Path $target "NAI OS.locale.en-US.yaml") -Value $locale -Encoding ascii

# --- NAI OS.yaml --------------------------------------------------------------
$main = @"
PackageIdentifier: $id
PackageVersion: $version
DefaultLocale: en-US
ManifestType: version
ManifestVersion: 1.6.0
"@
Set-Content -LiteralPath (Join-Path $target "NAI OS.yaml") -Value $main -Encoding ascii

Write-Host "Winget manifests written to: $target"
Write-Host "  Installer: $url"
Write-Host "  SHA256   : $MsixSha256"
Write-Host ""
Write-Host "Submit to the community repo with a PR, or use `winget install --manifest $target` to test locally."
Write-Host "If the MSIX is store-signed, prefer the existing msix.yml winget-releaser (identifier NAI.NAIOS)."