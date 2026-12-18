# Copyright (c) NAI OS / NANOTRIK.AI
# Licensed under the MIT License.
#
# upload-and-channels.ps1 — single release-orchestration entry point that OneDev
# (or a scheduled job, or a human on a release box) invokes. It is CI-agnostic:
# no GitHub Actions, no GitHub releases. It:
#
#   1. Publishes a signed MSIX (+ optional zip) to the sovereign R2 bucket at
#      https://www.nai-haus.com and updates latest.json (r2-release.ps1).
#   2. Regenerates the winget / scoop / chocolatey manifests from that
#      latest.json so every channel resolves the exact published artifact.
#
# OneDev can call this with a single step, passing the R2 settings and the
# artifact via build parameters (see .onedev-buildspec.yml).
#
# Usage:
#   $env:CLOUDFLARE_R2_BUCKET   = "nai-os-dist"
#   $env:CLOUDFLARE_R2_ENDPOINT = "https://<accountid>.r2.cloudflarestorage.com"
#   pwsh ./scripts/release/upload-and-channels.ps1 `
#       -Version 2.8.73 -Msix target/.../NAI.OS_2.8.73_x64.msix -Zip <portable.zip> -Arch x64

param(
    [Parameter(Mandatory = $true)]
    [string]$Version,
    [Parameter(Mandatory = $true)]
    [string]$Msix,
    [string]$Zip = "",
    [ValidateSet('x64', 'arm64')]
    [string]$Arch = 'x64',
    [switch]$SkipUpload,
    [string]$Channels = "winget,scoop,chocolatey",
    [string]$OutDir = "dist/channels"
)

$ErrorActionPreference = "Stop"
$repo = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
$relDir = Join-Path $PSScriptRoot "release"
$outAbs = Join-Path $repo $OutDir
New-Item -ItemType Directory -Path $outAbs -Force | Out-Null

$version = ($Version.Trim() -replace '^v', '')

# ---- 1. R2 publish (+ latest.json) -------------------------------------------
Write-Host "==> STEP 1: R2 publish ($version)"
if ($SkipUpload) {
    & (Join-Path $relDir "r2-release.ps1") -Version $version -Msix $Msix -Zip $Zip -SkipUpload -Latest
} else {
    & (Join-Path $relDir "r2-release.ps1") -Version $version -Msix $Msix -Zip $Zip -Latest
}
if ($LASTEXITCODE -ne 0) { throw "r2-release failed" }

# ---- 2. Recompute hashes (already known from artifact) ------------------------
$msixHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $Msix).Hash.ToLowerInvariant()
$zipHash  = ""
if ($Zip) { $zipHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $Zip).Hash.ToLowerInvariant() }

# ---- 3. Channel manifests -----------------------------------------------------
foreach ($channel in $Channels.Split(',')) {
    $channel = $channel.Trim().ToLowerInvariant()
    switch ($channel) {
        'winget' {
            & (Join-Path $relDir "winget.ps1") -Version $version -MsixSha256 $msixHash -Arch $Arch -OutDir (Join-Path $outAbs "winget") -Clean
        }
        'scoop' {
            if (-not $zipHash) { Write-Warning "scoop requires a portable .zip (skipped)"; continue }
            & (Join-Path $relDir "scoop.ps1") -Version $version -ZipSha256 $zipHash -Arch $Arch -OutDir (Join-Path $outAbs "scoop") -Clean
        }
        'chocolatey' {
            & (Join-Path $relDir "chocolatey.ps1") -Version $version -MsixSha256 $msixHash -Arch $Arch -OutDir (Join-Path $outAbs "chocolatey") -Clean
        }
        default { Write-Warning "unknown channel: $channel" }
    }
    if ($LASTEXITCODE -ne 0) { throw "channel generator failed: $channel" }
}

Write-Host ""
Write-Host "==> Release published to s4.nai-haus.com and channel manifests written under $outAbs"
Write-Host "    winget      : $outAbs\winget\manifests\n\NAI OS\$version"
Write-Host "    scoop       : $outAbs\scoop\naios.json"
Write-Host "    chocolatey  : $outAbs\chocolatey\nai-os"