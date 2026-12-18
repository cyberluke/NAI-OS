#requires -Version 7.0
<#
.SYNOPSIS
Stage a complete offline NAI Lattice provisioning payload inside the NAI OS
package before MSIX resource hashing.

.DESCRIPTION
Reuses the NAI-Lattice signed delivery and its accepted provisioner. It does not
run the provisioner, activate a host, or download anything. The resulting
static/lattice tree is packaged by the existing MSIX resource stage.

Canonical extension overlays are explicit signed package paths. The immutable
host/dashboard delivery is copied unchanged; extension package identities remain
independent from the external LUSI/Beehive runtime identities.

Optional LUSI model staging is explicit: required NLLB is copied only when
-NllbSource is supplied; optional Whisper stays an optional provisioning
component and is never downloaded by this script.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$LatticeRepo,
    [Parameter(Mandatory = $true)]
    [string]$Delivery,
    [string]$Destination = 'src/static/lattice',
    [string]$LusiExtension = '',
    [string]$RuntimePulseExtension = '',
    [string]$NllbSource = '',
    [switch]$Force
)

$ErrorActionPreference = 'Stop'
$deliveryPath = (Resolve-Path -LiteralPath $Delivery).Path
$deliveryJson = Join-Path $deliveryPath 'DELIVERY.json'
if (-not (Test-Path -LiteralPath $deliveryJson -PathType Leaf)) {
    throw "signed delivery is missing DELIVERY.json: $deliveryPath"
}
$deliveryMeta = Get-Content -LiteralPath $deliveryJson -Raw | ConvertFrom-Json
if ([string]$deliveryMeta.product -ne 'NAI-Lattice') {
    throw "unexpected delivery product: $($deliveryMeta.product)"
}
$version = [string]$deliveryMeta.version
if ($version -notmatch '^[0-9A-Za-z][0-9A-Za-z._-]*$') {
    throw "unsafe delivery version: $version"
}
$destinationPath = if ([System.IO.Path]::IsPathRooted($Destination)) {
    [System.IO.Path]::GetFullPath($Destination)
} else {
    [System.IO.Path]::GetFullPath((Join-Path (Get-Location) $Destination))
}
$deliveryTarget = Join-Path $destinationPath 'delivery'
$provisionTarget = Join-Path $destinationPath 'provision\scripts'
$publicKey = 'c59c5adbfb915787aab05f0363cf1f324c887414daaee6635297aab0f0ef1e47'
$verifier = Join-Path $LatticeRepo 'scripts\extensions\verify-extension.mjs'

if ($Force -and (Test-Path -LiteralPath $deliveryTarget)) {
    Remove-Item -LiteralPath $deliveryTarget -Recurse -Force
}
if ($Force -and (Test-Path -LiteralPath $provisionTarget)) {
    Remove-Item -LiteralPath $provisionTarget -Recurse -Force
}

New-Item -ItemType Directory -Path $deliveryTarget -Force | Out-Null
New-Item -ItemType Directory -Path $provisionTarget -Force | Out-Null
foreach ($entry in @('host', 'extensions', 'cli', 'npm', 'tools')) {
    $source = Join-Path $deliveryPath $entry
    if (Test-Path -LiteralPath $source) {
        Copy-Item -LiteralPath $source -Destination $deliveryTarget -Recurse -Force
    }
}
Copy-Item -LiteralPath (Join-Path $deliveryPath 'DELIVERY.json') -Destination $deliveryTarget -Force
Copy-Item -LiteralPath (Join-Path $LatticeRepo 'scripts\extensions') -Destination (Join-Path $provisionTarget 'extensions') -Recurse -Force
Copy-Item -LiteralPath (Join-Path $LatticeRepo 'scripts\provision') -Destination (Join-Path $provisionTarget 'provision') -Recurse -Force

function Add-ExtensionOverlay([string]$PackagePath) {
    if ([string]::IsNullOrWhiteSpace($PackagePath)) { return $null }
    $resolved = Resolve-Path -LiteralPath $PackagePath
    $manifestFile = Join-Path $resolved.Path 'module.json'
    if (-not (Test-Path -LiteralPath $manifestFile -PathType Leaf)) {
        throw "extension overlay has no module.json: $PackagePath"
    }
    & node $verifier --package $resolved.Path --public-key-hex $publicKey | Out-Null
    if ($LASTEXITCODE -ne 0) {
        throw "extension overlay failed signature/integrity: $PackagePath"
    }
    $manifest = Get-Content -LiteralPath $manifestFile -Raw | ConvertFrom-Json
    $id = [string]$manifest.id
    $packageVersion = [string]$manifest.version
    $target = Join-Path $deliveryTarget ("extensions\" + $id + "\" + $packageVersion)
    if (Test-Path -LiteralPath $target) {
        Remove-Item -LiteralPath $target -Recurse -Force
    }
    New-Item -ItemType Directory -Path (Split-Path -Parent $target) -Force | Out-Null
    Copy-Item -LiteralPath $resolved.Path -Destination $target -Recurse -Force
    $existing = @($deliveryMeta.extensions | Where-Object {
        -not ([string]$_.id -eq $id -and [string]$_.version -eq $packageVersion)
    })
    $entry = [pscustomobject]@{
        id = $id
        version = $packageVersion
        path = "extensions/$id/$packageVersion"
        publisherKeyId = [string]$manifest.publisher.keyId
        manifestSha256 = (Get-FileHash -LiteralPath (Join-Path $target 'module.json') -Algorithm SHA256).Hash.ToLowerInvariant()
    }
    $existing += $entry
    $deliveryMeta.extensions = @($existing)
    return $entry
}

$lusiEntry = Add-ExtensionOverlay $LusiExtension
$runtimePulseEntry = Add-ExtensionOverlay $RuntimePulseExtension
$deliveryMeta | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath (Join-Path $deliveryTarget 'DELIVERY.json') -Encoding utf8NoBOM

if (-not [string]::IsNullOrWhiteSpace($NllbSource)) {
    $nllb = Resolve-Path -LiteralPath $NllbSource
    $lusiStaticRoot = Join-Path (Split-Path -Parent $destinationPath) 'lusi'
    $nllbTarget = Join-Path $lusiStaticRoot 'models\speech\translation\pipeline\nllb-200-distilled-600m'
    New-Item -ItemType Directory -Path (Split-Path -Parent $nllbTarget) -Force | Out-Null
    if (Test-Path -LiteralPath $nllbTarget) {
        Remove-Item -LiteralPath $nllbTarget -Recurse -Force
    }
    Copy-Item -LiteralPath $nllb.Path -Destination $nllbTarget -Recurse -Force
}

$stageManifest = [ordered]@{
    schema = 'nai.lattice.provisioning-stage/v1'
    deliveryVersion = $version
    deliveryManifestSha256 = (Get-FileHash -LiteralPath (Join-Path $deliveryTarget 'DELIVERY.json') -Algorithm SHA256).Hash.ToLowerInvariant()
    hostManifestSha256 = (Get-FileHash -LiteralPath (Join-Path $deliveryTarget 'host\host-manifest.json') -Algorithm SHA256).Hash.ToLowerInvariant()
    canonicalExtensions = @(
        if ($null -ne $lusiEntry) { $lusiEntry }
        if ($null -ne $runtimePulseEntry) { $runtimePulseEntry }
    )
    extensions = @($deliveryMeta.extensions | ForEach-Object {
        [ordered]@{ id = $_.id; version = $_.version; manifestSha256 = $_.manifestSha256 }
    })
    lusi = [ordered]@{
        nllbRequired = -not [string]::IsNullOrWhiteSpace($NllbSource)
        whisperOptional = $true
        excluded = @('moss-sfx', 'diarization')
    }
    provisioner = 'provision/scripts/provision/provision-lattice.ps1'
    generatedAt = (Get-Date).ToUniversalTime().ToString('o')
}
$stageManifest | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath (Join-Path $destinationPath 'stage-manifest.json') -Encoding utf8NoBOM
Write-Output ($stageManifest | ConvertTo-Json -Depth 8)
