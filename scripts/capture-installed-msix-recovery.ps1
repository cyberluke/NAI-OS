#requires -Version 7.0
<#
.SYNOPSIS
  Capture the currently installed NAI OS MSIX payload as a signed recovery
  artifact with the same package identity/version.

.DESCRIPTION
  Windows does not keep the original .msix after a sideload. This script copies
  the installed package payload (read-only), repacks it with the canonical
  AppxManifest.xml, and signs it with the local NAI OS test certificate so the
  exact installed version can be restored with:

      Add-AppxPackage -Path <artifact> -ForceUpdateFromAnyVersion

  It verifies:
    - installed package identity/version/publisher/architecture;
    - the repacked manifest identity/version match the installed package;
    - the Authenticode signature is Valid and signed by the expected publisher;
    - the artifact SHA-256 is recorded in RECOVERY.json.

  It never uninstalls, installs or restarts anything. Creating the artifact is
  a read-only operation on the installed package; packing/signing writes only
  to -OutDir.

.EXAMPLE
  pwsh ./scripts/capture-installed-msix-recovery.ps1 `
    -OutDir .\recovery\latest
#>
[CmdletBinding()]
param(
    [string]$PackageName = 'NAI.NAIOS',
    [string]$ExpectedVersion = '',
    [Parameter(Mandatory = $true)]
    [string]$OutDir,
    [string]$Pfx = (Join-Path (Split-Path -Parent $PSScriptRoot) '.cert\NAIOS.pfx'),
    [string]$PwdFile = (Join-Path (Split-Path -Parent $PSScriptRoot) '.cert\NAIOS.pfx.pwd'),
    [switch]$Force,
    # Reuse an already-copied payload directory (avoids a 7 GB recopy after a
    # pack/sign failure). The manifest is always refreshed from the installed
    # package.
    [switch]$ReusePayload,
    # Stage the installed payload as hardlinks on the install volume instead of
    # copying 7 GB. makeappx reads the linked bytes; the installed files are
    # never modified.
    [switch]$HardLink
)

$ErrorActionPreference = 'Stop'
$OutDir = [System.IO.Path]::GetFullPath($OutDir)
if ((Test-Path -LiteralPath $OutDir) -and -not $Force) {
    $existing = Get-ChildItem -LiteralPath $OutDir -Filter '*.msix' -ErrorAction SilentlyContinue
    if ($existing) { throw "output already contains an MSIX; pass -Force to replace: $OutDir" }
}
New-Item -ItemType Directory -Path $OutDir -Force | Out-Null

function Resolve-MakeAppx {
    $root = 'C:\Program Files (x86)\Windows Kits\10\bin'
    $sdk = Get-ChildItem -LiteralPath $root -Directory -ErrorAction SilentlyContinue |
        Where-Object { $_.Name -match '^\d+\.\d+\.\d+\.\d+$' } |
        Sort-Object { [version]$_.Name } -Descending |
        Select-Object -First 1
    if (-not $sdk) { throw 'Windows SDK not found (makeappx.exe)' }
    $makeappx = Join-Path $sdk.FullName 'x64\makeappx.exe'
    $signtool = Join-Path $sdk.FullName 'x64\signtool.exe'
    if (-not (Test-Path -LiteralPath $makeappx)) { throw "makeappx.exe not found under $($sdk.FullName)" }
    if (-not (Test-Path -LiteralPath $signtool)) { throw "signtool.exe not found under $($sdk.FullName)" }
    return [pscustomobject]@{ MakeAppx = $makeappx; SignTool = $signtool; Sdk = $sdk.Name }
}

$package = Get-AppxPackage -Name $PackageName
if (-not $package) { throw "installed package not found: $PackageName" }
if ($ExpectedVersion -and ([string]$package.Version -ne $ExpectedVersion)) {
    throw "installed version $($package.Version) does not match expected $ExpectedVersion"
}
$install = $package.InstallLocation
if (-not (Test-Path -LiteralPath $install)) { throw "install location is unreadable: $install" }

$manifestPath = Join-Path $install 'AppxManifest.xml'
if (-not (Test-Path -LiteralPath $manifestPath)) { throw "installed AppxManifest.xml is missing: $manifestPath" }
[xml]$manifest = Get-Content -LiteralPath $manifestPath -Raw
$identity = $manifest.Package.Identity
$installedIdentity = [ordered]@{
    name = [string]$identity.Name
    publisher = [string]$identity.Publisher
    version = [string]$identity.Version
    architecture = [string]$identity.ProcessorArchitecture
}
if ($installedIdentity.name -ne [string]$package.Name -or
    $installedIdentity.version -ne [string]$package.Version -or
    $installedIdentity.publisher -ne [string]$package.Publisher) {
    throw "installed manifest identity does not match Get-AppxPackage: $($installedIdentity | ConvertTo-Json -Compress)"
}

$sdk = Resolve-MakeAppx
if ($HardLink) {
    $staging = Join-Path $env:TEMP ("nai-msix-recovery-" + [guid]::NewGuid().ToString('N'))
} else {
    $staging = Join-Path $OutDir 'payload'
}
if (-not $ReusePayload) {
    if (Test-Path -LiteralPath $staging) { Remove-Item -LiteralPath $staging -Recurse -Force }
    New-Item -ItemType Directory -Path $staging -Force | Out-Null
} elseif (-not (Test-Path -LiteralPath $staging)) {
    throw "ReusePayload was requested but the payload directory is missing: $staging"
}

$skipNames = [System.Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
foreach ($name in @('AppxBlockMap.xml', 'AppxSignature.p7x', 'AppxMetadata', 'microsoft.system.package.metadata', 'AppxManifest.xml')) {
    [void]$skipNames.Add($name)
}

function Copy-Payload([string]$source, [string]$destination) {
    foreach ($entry in Get-ChildItem -LiteralPath $source -Force) {
        if ($skipNames.Contains($entry.Name)) { continue }
        $target = Join-Path $destination $entry.Name
        if ($entry.PSIsContainer) {
            New-Item -ItemType Directory -Path $target -Force | Out-Null
            Copy-Payload $entry.FullName $target
        } elseif ($HardLink) {
            New-Item -ItemType HardLink -Path $target -Target $entry.FullName -ErrorAction Stop | Out-Null
        } else {
            Copy-Item -LiteralPath $entry.FullName -Destination $target -Force
        }
    }
}
if (-not $ReusePayload) {
    Copy-Payload $install $staging
} elseif (-not (Test-Path -LiteralPath $staging)) {
    throw "ReusePayload was requested but the payload directory is missing: $staging"
}

# Pack the directory directly. A /f mapping file is fragile for the very deep
# node_modules tree in the installed payload (makeappx 0x8007000b); /d packs
# the same bytes without a separate mapping.
Copy-Item -LiteralPath $manifestPath -Destination (Join-Path $staging 'AppxManifest.xml') -Force
if ($HardLink) {
    # The hardlink staging must live on the install volume (C:), but makeappx
    # output/scratch must live where there is room for the 5.6 GB package.
    $makeTemp = Join-Path $OutDir 'makeappx-temp'
    New-Item -ItemType Directory -Path $makeTemp -Force | Out-Null
    $env:TEMP = $makeTemp
    $env:TMP = $makeTemp
}
$artifact = Join-Path $OutDir ("{0}_{1}_{2}_recovery.msix" -f $package.Name, $package.Version, $package.Architecture)
if (Test-Path -LiteralPath $artifact) { Remove-Item -LiteralPath $artifact -Force }
& $sdk.MakeAppx pack /d $staging /p $artifact /nv /o
if ($LASTEXITCODE -ne 0 -or -not (Test-Path -LiteralPath $artifact)) { throw "makeappx pack failed ($LASTEXITCODE)" }

# Sign with the local NAI OS certificate (same publisher as the installed package).
$thumbprint = $env:NAI_MSIX_SIGNING_THUMBPRINT
if (-not $thumbprint -and (Test-Path -LiteralPath $Pfx)) {
    $ensure = Join-Path $PSScriptRoot 'ensure-msix-cert.ps1'
    if (Test-Path -LiteralPath $ensure) {
        $thumbprint = (& pwsh -NoProfile -ExecutionPolicy Bypass -File $ensure -Pfx $Pfx -PwdFile $PwdFile).Trim()
    }
}
if (-not $thumbprint -or $thumbprint -notmatch '^[0-9A-Fa-f]{40}$') {
    throw 'no MSIX signing certificate thumbprint (set NAI_MSIX_SIGNING_THUMBPRINT or provide .cert/NAIOS.pfx + pwd)'
}
& $sdk.SignTool sign /fd SHA256 /sha1 $thumbprint /tr http://time.certum.pl /td sha256 $artifact
if ($LASTEXITCODE -ne 0) { throw "signtool sign failed ($LASTEXITCODE)" }

$signature = Get-AuthenticodeSignature -LiteralPath $artifact
if ($signature.Status -ne 'Valid') { throw "recovery artifact signature is $($signature.Status), not Valid" }
if ($signature.SignerCertificate.Subject -notlike "*$($installedIdentity.publisher)*") {
    throw "recovery signer '$($signature.SignerCertificate.Subject)' does not match publisher '$($installedIdentity.publisher)'"
}

# Verify the packaged manifest identity/version (read from the MSIX, not staging).
Add-Type -AssemblyName System.IO.Compression.FileSystem
$zip = [System.IO.Compression.ZipFile]::OpenRead($artifact)
try {
    $entry = $zip.Entries | Where-Object { $_.FullName -eq 'AppxManifest.xml' } | Select-Object -First 1
    if (-not $entry) { throw 'packed MSIX has no AppxManifest.xml' }
    $reader = [System.IO.StreamReader]::new($entry.Open())
    try { [xml]$packed = $reader.ReadToEnd() } finally { $reader.Dispose() }
} finally {
    $zip.Dispose()
}
$packedIdentity = $packed.Package.Identity
if ([string]$packedIdentity.Name -ne $installedIdentity.name -or
    [string]$packedIdentity.Version -ne $installedIdentity.version -or
    [string]$packedIdentity.Publisher -ne $installedIdentity.publisher -or
    [string]$packedIdentity.ProcessorArchitecture -ne $installedIdentity.architecture) {
    throw 'packed manifest identity does not match the installed package identity'
}

$hash = (Get-FileHash -LiteralPath $artifact -Algorithm SHA256).Hash.ToLowerInvariant()
$record = [ordered]@{
    schema = 'nai.os.msix-recovery-artifact.v1'
    capturedAt = [DateTime]::UtcNow.ToString('o')
    sourcePackageFullName = $package.PackageFullName
    sourceInstallLocation = $install
    package = $installedIdentity
    artifact = (Split-Path -Leaf $artifact)
    artifactSha256 = $hash
    artifactBytes = (Get-Item -LiteralPath $artifact).Length
    signature = [ordered]@{
        status = [string]$signature.Status
        subject = $signature.SignerCertificate.Subject
        thumbprint = $signature.SignerCertificate.Thumbprint
    }
    restoreCommand = "Add-AppxPackage -Path '$artifact' -ForceUpdateFromAnyVersion"
    sdk = $sdk.Sdk
}
$record | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath (Join-Path $OutDir 'RECOVERY.json') -Encoding utf8NoBOM
$record | ConvertTo-Json -Depth 8
if ($HardLink) {
    if (Test-Path -LiteralPath $staging) { Remove-Item -LiteralPath $staging -Recurse -Force -ErrorAction SilentlyContinue }
    $makeTemp = Join-Path $OutDir 'makeappx-temp'
    if (Test-Path -LiteralPath $makeTemp) { Remove-Item -LiteralPath $makeTemp -Recurse -Force -ErrorAction SilentlyContinue }
}
Write-Host "recovery artifact -> $artifact"
Write-Host "sha256 -> $hash"


