# Copyright (c) NAI OS / NANOTRIK.AI
# Licensed under the MIT License.
#
# chocolatey.ps1 — generate a Chocolatey package (nuspec + tool/install.ps1) for
# NAI OS hosted on the sovereign R2 bucket (https://www.nai-haus.com). Gives you a
# `choco install nai-os` path for server/admin-first customers, independent of
# the Store and GitHub.
#
# The package embeds the download URL + SHA-256 so choco validates integrity at
# install time (recommended over shipping a binary in the nupkg, which bloats
# the package and complicates versioning).
#
# Usage:
#   pwsh ./scripts/release/chocolatey.ps1 -Version 2.8.73 -MsixSha256 <sha256>
#   pwsh ./scripts/release/chocolatey.ps1 -Version 2.8.73 -LatestJsonPath ./latest.json -OutDir ./dist/choco

param(
    [Parameter(Mandatory = $true)]
    [string]$Version,

    [string]$MsixSha256 = "",           # sha256 of the MSIX
    [string]$LatestJsonPath = "",       # optional local latest.json written by r2-release.ps1
    [ValidateSet('x64', 'arm64')]
    [string]$Arch = 'x64',
    [string]$OutDir = "",               # defaults to <repo>/dist/choco
    [switch]$Clean
)

$ErrorActionPreference = "Stop"
$repo = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path

if ($LatestJsonPath -and (Test-Path $LatestJsonPath)) {
    $latest = Get-Content $LatestJsonPath -Raw | ConvertFrom-Json
    if (-not $MsixSha256 -and $latest.artifacts.msix) { $MsixSha256 = $latest.artifacts.msix.sha256 }
}

$version = ($Version.Trim() -replace '^v', '')
$url = "https://www.nai-haus.com/nai-os/$version/NAI.OS_${version}_${Arch}.msix"
if (-not $MsixSha256) { throw "MsixSha256 is required (pass it or provide latest.json)." }

$outDir = if ($OutDir) { $OutDir } else { Join-Path $repo "dist\choco" }
$pkgDir = Join-Path $outDir "nai-os"
if ($Clean -and (Test-Path $pkgDir)) { Remove-Item -LiteralPath $pkgDir -Recurse -Force }
New-Item -ItemType Directory -Path $pkgDir -Force | Out-Null

# --- nai-os.nuspec -----------------------------------------------------------
$nuspec = @"
<?xml version="1.0"?>
<package xmlns="http://schemas.microsoft.com/packaging/2015/06/nuspec.xsd">
  <metadata>
    <id>nai-os</id>
    <version>$version</version>
    <title>NAI OS</title>
    <authors>NANOTRIK.AI</authors>
    <owners>NANOTRIK.AI</owners>
    <projectUrl>https://www.nai-haus.com/naios/</projectUrl>
    <iconUrl>https://www.nai-haus.com/naios.png</iconUrl>
    <licenseUrl>https://github.com/cyberluke/NAI-OS/blob/main/LICENSE</licenseUrl>
    <requireLicenseAcceptance>true</requireLicenseAcceptance>
    <description>Decentralizable ambient desktop environment for Windows: N-Pilot, NAI suite, and on-device AI. Installs the signed MSIX from s4.nai-haus.com.</description>
    <summary>NAI OS Windows shell and NAI application suite with on-device AI.</summary>
    <tags>nai npilot shell desktop ambient ai windows</tags>
  </metadata>
</package>
"@
Set-Content -LiteralPath (Join-Path $pkgDir "nai-os.nuspec") -Value $nuspec -Encoding ascii

# --- tools/install.ps1 -------------------------------------------------------
$install = @'
$ErrorActionPreference = "Stop"

$version = "$env:packageVersion"
$arch = "$env:packageArchitecture"   # passed at pack time

# Resolved from R2 immutable path; keep in sync with the nuspec summary.
$url = "https://www.nai-haus.com/nai-os/$version/NAI.OS_${version}_${arch}.msix"
$hash = "$env:packageChecksum"

$pkgPath = Join-Path $env:TEMP "naios-$version-$arch.msix"
try {
    if (Test-Path $pkgPath) { Remove-Item -LiteralPath $pkgPath -Force }
    Get-ChocolateyWebFile -PackageName "nai-os" `
        -FileFullPath $pkgPath `
        -Url $url `
        -Checksum $hash `
        -ChecksumType "sha256"

    Get-PackageParameters
    # Sideload the signed MSIX. Requires the signing cert to be trusted (or the
    # user to have Developer Mode enabled). For a Store-signed MSIX this is
    # silent; for the self-signed R2 build the admin must trust the certificate.
    Add-AppxPackage -Path $pkgPath -ErrorAction Stop
    Write-Host "NAI OS $version installed."
} finally {
    if (Test-Path $pkgPath) { Remove-Item -LiteralPath $pkgPath -Force -ErrorAction SilentlyContinue }
}
'@
$toolsDir = Join-Path $pkgDir "tools"
New-Item -ItemType Directory -Path $toolsDir -Force | Out-Null
Set-Content -LiteralPath (Join-Path $toolsDir "install.ps1") -Value $install -Encoding ascii

# --- build with choco pack ---------------------------------------------------
Write-Host "Chocolatey package layout written to: $pkgDir"
Write-Host "  URL   : $url"
Write-Host "  SHA256: $MsixSha256"
Write-Host ""
Write-Host "Pack:  choco pack '$pkgDir\nai-os.nuspec' --outdir '$outDir'"
Write-Host "Push :  choco push '$outDir\nai-os.$version.nupkg' --source https://push.chocolatey.org/ (community) or your internal feed"
Write-Host ""
Write-Host "NOTE: For admin/server installs, preferably feed the STORE-signed MSIX."