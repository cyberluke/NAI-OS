# Copyright (c) NAI OS / NANOTRIK.AI
# Licensed under the MIT License.
#
# scoop.ps1 — generate a scoop bucket manifest for NAI OS hosted on the sovereign
# R2 bucket (https://www.nai-haus.com). Scoop is the most distro-native,
# anti-lock-in friendly channel: users install your full product from a zip in
# your own bucket with `scoop install naios`.
#
# Design notes:
#   - Uses a portable `.zip` (autoupdate-friendly), NOT the MSIX, because scoop's
#     model is zip + shim. The MSIX stays the winget/Store path.
#   - Reads `latest.json` (written by r2-release.ps1 with `-Latest`) so the
#     bucket manifest autoupdates to the exact published zip + sha256.
#
# Usage:
#   pwsh ./scripts/release/scoop.ps1 -Version 2.8.73 -ZipSha256 <sha256>
#   pwsh ./scripts/release/scoop.ps1 -Version 2.8.73 -LatestJsonPath ./latest.json -OutDir ./scoop-bucket

param(
    [Parameter(Mandatory = $true)]
    [string]$Version,

    [string]$ZipSha256 = "",            # sha256 of the portable zip
    [string]$LatestJsonPath = "",       # optional local latest.json written by r2-release.ps1
    [ValidateSet('x64', 'arm64')]
    [string]$Arch = 'x64',
    [string]$OutDir = "",               # defaults to <repo>/dist/scoop
    [switch]$Clean
)

$ErrorActionPreference = "Stop"
$repo = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path

if ($LatestJsonPath -and (Test-Path $LatestJsonPath)) {
    $latest = Get-Content $LatestJsonPath -Raw | ConvertFrom-Json
    if (-not $ZipSha256 -and $latest.artifacts.zip) { $ZipSha256 = $latest.artifacts.zip.sha256 }
}

$version = ($Version.Trim() -replace '^v', '')
$url = "https://www.nai-haus.com/nai-os/$version/NAI.OS_${version}_${Arch}.zip"
if (-not $ZipSha256) { throw "ZipSha256 is required (pass it or provide latest.json with a zip artifact)." }

$outDir = if ($OutDir) { $OutDir } else { Join-Path $repo "dist\scoop" }
New-Item -ItemType Directory -Path $outDir -Force | Out-Null
if ($Clean -and (Test-Path (Join-Path $outDir "naios.json"))) { Remove-Item -LiteralPath (Join-Path $outDir "naios.json") -Force }

$manifest = @"
{
  "version": "$version",
  "description": "Decentralizable ambient desktop environment for Windows: N-Pilot, NAI suite, on-device AI.",
  "homepage": "https://www.nai-haus.com/naios/",
  "license": "MIT",
  "url": "$url",
  "hash": "$ZipSha256",
  "bin": [
    [ "NAI-OS.exe", "nai-os" ],
    [ "nai-os-cli.exe", "nai-os-cli" ]
  ],
  "shortcuts": [
    [ "NAI-OS.exe", "NAI OS" ]
  ],
  "checkver": {
    "url": "https://www.nai-haus.com/latest.json",
    "jsonpath": "$.version"
  },
  "autoupdate": {
    "url": "https://www.nai-haus.com/nai-os/`$version/NAI.OS_`$version_$Arch.zip",
    "hash": {
      "url": "https://www.nai-haus.com/nai-os/`$version/NAI.OS_`$version_$Arch.zip.sha256"
    }
  }
}
"@
$target = Join-Path $outDir "naios.json"
Set-Content -LiteralPath $target -Value $manifest -Encoding ascii

Write-Host "Scoop manifest written to: $target"
Write-Host "  URL  : $url"
Write-Host "  SHA256: $ZipSha256"
Write-Host "Install: scoop install $outDir"