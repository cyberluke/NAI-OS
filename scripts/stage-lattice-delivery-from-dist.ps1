# Copyright (c) NAI OS
# Licensed under the MIT License.
#
# Assemble a complete offline NAI-Lattice delivery (DELIVERY.json + host,
# extensions, cli, npm, tools, dashboard) from a signed NAI-Lattice `dist/<version>`
# directory. This is the consumer-side packaging step for the Lattice provisioning
# contract documented in NAI-Lattice `docs/RELEASING.md`:
#
#   "Regenerate SHA256SUMS and DELIVERY.json from the staged files."
#
# The recent Lattice candidate dists (0.1.9+) ship the signed payload without a
# DELIVERY.json. `scripts/stage-lattice-provisioning.ps1` and
# `provision-lattice.ps1` require that manifest, so without this step NAI OS can
# only bundle the host binary and the required `lattice-extensions` provisioning
# component fails on a clean install.
#
# This script never builds, signs or rewrites the Lattice payload. It copies the
# staged bytes verbatim, verifies the host Authenticode signer against the pinned
# NAI Lattice leaf, verifies every extension package signature/integrity with the
# Lattice-owned verifier, and derives all hashes from the actual files.
#
# Usage:
#   pwsh ./scripts/stage-lattice-delivery-from-dist.ps1 `
#     -Dist ..\NAI-Lattice\dist\0.1.13 `
#     -Out  target/lattice-delivery-0.1.13 `
#     -Force
#
# Then build with:
#   pwsh ./scripts/build-release-local.ps1 `
#     -LatticeRepo ..\NAI-Lattice `
#     -LatticeDelivery target/lattice-delivery-0.1.13 `
#     -LatticeLusiExtension ..\LUSI-public-release\extensions\nai.lusi.engine\1.1.3

param(
    [Parameter(Mandatory = $true)]
    [string]$Dist,

    [Parameter(Mandatory = $true)]
    [string]$Out,

    [string]$LatticeRepo = $(if ($env:NAI_LATTICE_SRC) { $env:NAI_LATTICE_SRC } else { Join-Path (Split-Path -Parent (Split-Path -Parent $PSScriptRoot)) 'NAI-Lattice' }),

    [string]$ExpectedSignerThumbprint = '9C6CBCF11016FD17ABCA7F7816A16E7ECBDE861D',

    [string]$PublicKeyHex = 'c59c5adbfb915787aab05f0363cf1f324c887414daaee6635297aab0f0ef1e47',

    [switch]$Force
)

$ErrorActionPreference = 'Stop'

function Get-Sha256Hex([string]$Path) {
    (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

function Write-Utf8NoBom([string]$Path, [string]$Value) {
    [System.IO.File]::WriteAllText($Path, $Value, [System.Text.UTF8Encoding]::new($false))
}

$distPath = (Resolve-Path -LiteralPath $Dist).Path
$outPath = [System.IO.Path]::GetFullPath($Out)
$latticePath = (Resolve-Path -LiteralPath $LatticeRepo).Path
$verifier = Join-Path $latticePath 'scripts\extensions\verify-extension.mjs'
if (-not (Test-Path -LiteralPath $verifier -PathType Leaf)) {
    throw "Lattice extension verifier not found: $verifier"
}

$hostManifestPath = Join-Path $distPath 'host\host-manifest.json'
$hostExePath = Join-Path $distPath 'host\nai-fabric-host.exe'
foreach ($required in @($hostManifestPath, $hostExePath)) {
    if (-not (Test-Path -LiteralPath $required -PathType Leaf)) {
        throw "signed dist is missing $required"
    }
}
$manifest = Get-Content -LiteralPath $hostManifestPath -Raw | ConvertFrom-Json
$version = [string]$manifest.version
if ($version -notmatch '^[0-9A-Za-z][0-9A-Za-z._-]*$') {
    throw "host manifest has an unsafe version label: $version"
}
if ([string]$manifest.signature_status -notin @('Signed', 'Valid')) {
    throw "host manifest is not marked Signed (got '$($manifest.signature_status)')"
}
$hostHash = Get-Sha256Hex $hostExePath
if ($hostHash -ne ([string]$manifest.sha256).ToLowerInvariant()) {
    throw "host SHA-256 $hostHash does not match host-manifest.json $($manifest.sha256)"
}
$signature = Get-AuthenticodeSignature -LiteralPath $hostExePath
if ($signature.Status -ne 'Valid') {
    throw "host Authenticode status is $($signature.Status)"
}
if ($signature.SignerCertificate.Thumbprint -ne $ExpectedSignerThumbprint) {
    throw "host signer $($signature.SignerCertificate.Thumbprint) is not the pinned NAI Lattice leaf"
}

if ((Test-Path -LiteralPath $outPath) -and $Force) {
    Remove-Item -LiteralPath $outPath -Recurse -Force
}
if (Test-Path -LiteralPath $outPath) {
    $existing = @(Get-ChildItem -LiteralPath $outPath -Force)
    if ($existing.Count -gt 0) {
        throw "output directory is not empty: $outPath (pass -Force to replace it)"
    }
}
New-Item -ItemType Directory -Path $outPath -Force | Out-Null

foreach ($entry in @('host', 'extensions', 'cli', 'npm', 'tools', 'dashboard')) {
    $source = Join-Path $distPath $entry
    if (Test-Path -LiteralPath $source) {
        Copy-Item -LiteralPath $source -Destination $outPath -Recurse -Force
    }
}

$extensions = @()
$extensionsRoot = Join-Path $outPath 'extensions'
if (Test-Path -LiteralPath $extensionsRoot) {
    foreach ($idDir in Get-ChildItem -LiteralPath $extensionsRoot -Directory | Sort-Object Name) {
        foreach ($versionDir in Get-ChildItem -LiteralPath $idDir.FullName -Directory | Sort-Object Name) {
            $moduleJson = Join-Path $versionDir.FullName 'module.json'
            $moduleSig = Join-Path $versionDir.FullName 'module.sig'
            if (-not (Test-Path -LiteralPath $moduleJson -PathType Leaf)) { continue }
            if (-not (Test-Path -LiteralPath $moduleSig -PathType Leaf)) {
                throw "extension package has no module.sig: $($versionDir.FullName)"
            }
            & node $verifier --package $versionDir.FullName --public-key-hex $PublicKeyHex | Out-Null
            if ($LASTEXITCODE -ne 0) {
                throw "extension signature/integrity verification failed: $($versionDir.FullName)"
            }
            $module = Get-Content -LiteralPath $moduleJson -Raw | ConvertFrom-Json
            if ([string]$module.id -ne $idDir.Name -or [string]$module.version -ne $versionDir.Name) {
                throw "extension identity mismatch at $($versionDir.FullName)"
            }
            $extensions += [ordered]@{
                id              = [string]$module.id
                version         = [string]$module.version
                path            = "extensions/$($module.id)/$($module.version)"
                publisherKeyId  = [string]$module.publisher.keyId
                manifestSha256  = Get-Sha256Hex $moduleJson
            }
        }
    }
}

$npm = @()
$npmRoot = Join-Path $outPath 'npm'
if (Test-Path -LiteralPath $npmRoot) {
    foreach ($tgz in Get-ChildItem -LiteralPath $npmRoot -File -Filter '*.tgz' | Sort-Object Name) {
        $match = [regex]::Match($tgz.Name, '^(?<pkg>.+)-(?<ver>\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.-]+)?)\.tgz$')
        if (-not $match.Success) { throw "unrecognised npm tarball name: $($tgz.Name)" }
        $packageName = $match.Groups['pkg'].Value
        if ($packageName -match '^cyberluke-(.+)$') {
            $packageName = '@cyberluke/' + $Matches[1]
        }
        $npm += [ordered]@{
            name    = $packageName
            version = $match.Groups['ver'].Value
            path    = "npm/$($tgz.Name)"
            sha256  = Get-Sha256Hex $tgz.FullName
        }
    }
}

$cli = $null
$cliPath = Join-Path $outPath 'cli\nai-lattice-cli.exe'
if (Test-Path -LiteralPath $cliPath -PathType Leaf) {
    $cli = [ordered]@{
        path   = 'cli/nai-lattice-cli.exe'
        sha256 = Get-Sha256Hex $cliPath
    }
}

$tools = @()
$toolsRoot = Join-Path $outPath 'tools'
if (Test-Path -LiteralPath $toolsRoot) {
    foreach ($tool in Get-ChildItem -LiteralPath $toolsRoot -File | Sort-Object Name) {
        $purpose = switch ($tool.Name) {
            'register-host-update-task.ps1' { 'one-time per-user update task installer' }
            'update-host.ps1' { 'independent signed host updater' }
            default { 'NAI Lattice release tool' }
        }
        $tools += [ordered]@{
            path    = "tools/$($tool.Name)"
            sha256  = Get-Sha256Hex $tool.FullName
            purpose = $purpose
        }
    }
}

$dashboard = $null
$dashboardDir = Join-Path $outPath 'dashboard'
$dashboardManifestPath = Join-Path $dashboardDir 'bundle-manifest.json'
if (Test-Path -LiteralPath $dashboardManifestPath -PathType Leaf) {
    $dashboardManifest = Get-Content -LiteralPath $dashboardManifestPath -Raw | ConvertFrom-Json
    $dashboard = [ordered]@{
        version     = [string]$dashboardManifest.version
        bundleBlake3 = [string]$manifest.dashboard_bundle_blake3
        route       = '/lattice'
    }
}

$protocolMin = if ($null -ne $manifest.protocol_min) { [int]$manifest.protocol_min } else { 1 }
$protocolMax = if ($null -ne $manifest.protocol_max) { [int]$manifest.protocol_max } else { 1 }
$storageSchema = if ($null -ne $manifest.storage_schema) { [int]$manifest.storage_schema } else { 1 }

$delivery = [ordered]@{
    schema            = 1
    product           = 'NAI-Lattice'
    version           = $version
    protocol          = [ordered]@{ min = $protocolMin; max = $protocolMax }
    storageSchema     = $storageSchema
    host              = [ordered]@{
        path     = 'host/nai-fabric-host.exe'
        sha256   = $hostHash
        manifest = 'host/host-manifest.json'
    }
    cli               = $cli
    npm               = @($npm)
    dashboard         = $dashboard
    extensions        = @($extensions | ForEach-Object { [pscustomobject]$_ })
    extensionInstaller = 'scripts/extensions/install-extension.ps1'
    tools             = @($tools | ForEach-Object { [pscustomobject]$_ })
    signature         = 'Signed'
    git               = [string]$manifest.git
    builtAtUnixMs     = [long]$manifest.built_at_unix_ms
    source            = 'NAI-Lattice'
    note              = "Offline delivery assembled by NAI OS scripts/stage-lattice-delivery-from-dist.ps1 from the signed NAI-Lattice $version dist. Host and every extension were signature/integrity verified before packaging; payload bytes are unchanged."
}

$deliveryJsonPath = Join-Path $outPath 'DELIVERY.json'
Write-Utf8NoBom $deliveryJsonPath (($delivery | ConvertTo-Json -Depth 8) + "`n")

$sumLines = New-Object System.Collections.Generic.List[string]
foreach ($file in Get-ChildItem -LiteralPath $outPath -Recurse -File | Sort-Object FullName) {
    $relative = [System.IO.Path]::GetRelativePath($outPath, $file.FullName).Replace('\', '/')
    if ($relative -in @('DELIVERY.json', 'SHA256SUMS')) { continue }
    $sumLines.Add((Get-Sha256Hex $file.FullName) + '  ' + $relative)
}
Write-Utf8NoBom (Join-Path $outPath 'SHA256SUMS') (($sumLines -join "`n") + "`n")

Write-Host "[lattice-delivery] $version -> $outPath"
Write-Host ("[lattice-delivery] host {0}  extensions {1}  npm {2}  tools {3}" -f $hostHash.Substring(0, 12), $extensions.Count, $npm.Count, $tools.Count)
$delivery | ConvertTo-Json -Depth 8
