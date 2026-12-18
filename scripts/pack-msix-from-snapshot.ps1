#requires -Version 7.0
<#
.SYNOPSIS
  Pack the NAI OS MSIX from a verified snapshot of the exact package inputs.

.DESCRIPTION
  The Seelen UI tree is shared with other active builds. `bundle.msix.ts`
  generates a mapping and then packs it; another build can delete/rewrite
  `dist/runtime` or `src/static` in between, which makes makeappx fail on a
  stale mapping. This script snapshots the same inputs the bundler uses,
  verifies the snapshot against the build-generated `SHA256SUMS` (static tree)
  and the npilot runtime manifest, then packs the snapshot with makeappx and
  signs it with the NAI OS certificate.

  The resulting package has the same content as the canonical bundler would
  produce from that snapshot; it is not a different product build.

.EXAMPLE
  pwsh ./scripts/pack-msix-from-snapshot.ps1 `
    -OutMsix target/x86_64-pc-windows-msvc/release/bundle/msix/NAI.OS_2.8.175.0_x64.msix `
    -SnapshotRoot target/msix-snapshot `
    -ReleaseDir target/x86_64-pc-windows-msvc/release
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$OutMsix,
    [Parameter(Mandatory = $true)][string]$SnapshotRoot,
    [Parameter(Mandatory = $true)][string]$ReleaseDir,
    [string]$Version = '2.8.175.0',
    [string]$Arch = 'x64',
    [string]$Pfx = (Join-Path (Split-Path -Parent $PSScriptRoot) '.cert\NAIOS.pfx'),
    [string]$PwdFile = (Join-Path (Split-Path -Parent $PSScriptRoot) '.cert\NAIOS.pfx.pwd'),
    [switch]$ReuseSnapshot
)

$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$SnapshotRoot = [System.IO.Path]::GetFullPath($SnapshotRoot)
$ReleaseDir = (Resolve-Path -LiteralPath $ReleaseDir).Path
$OutMsix = [System.IO.Path]::GetFullPath($OutMsix)
$staticSrc = Join-Path $repo 'src\static'
$runtimeSrc = Join-Path $repo 'dist-runtime'
$manifestTemplate = Join-Path $repo 'src\templates\AppxManifest.xml'

function Resolve-MakeAppx {
    $root = 'C:\Program Files (x86)\Windows Kits\10\bin'
    $sdk = Get-ChildItem -LiteralPath $root -Directory -ErrorAction SilentlyContinue |
        Where-Object { $_.Name -match '^\d+\.\d+\.\d+\.\d+$' } |
        Sort-Object { [version]$_.Name } -Descending |
        Select-Object -First 1
    if (-not $sdk) { throw 'Windows SDK not found' }
    return [pscustomobject]@{
        MakeAppx = Join-Path $sdk.FullName 'x64\makeappx.exe'
        SignTool = Join-Path $sdk.FullName 'x64\signtool.exe'
        Sdk = $sdk.Name
    }
}

function Sha256([string]$path) { (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant() }

if (-not $ReuseSnapshot) {
    if (Test-Path -LiteralPath $SnapshotRoot) { Remove-Item -LiteralPath $SnapshotRoot -Recurse -Force }
    New-Item -ItemType Directory -Path $SnapshotRoot -Force | Out-Null

    Write-Host '[snapshot] copying src/static (this is the 6+ GB tree)'
    & robocopy.exe $staticSrc (Join-Path $SnapshotRoot 'static') /E /NFL /NDL /NJH /NJS /R:1 /W:1 | Out-Null
    if ($LASTEXITCODE -gt 7) { throw "robocopy static failed ($LASTEXITCODE)" }

    Write-Host '[snapshot] copying dist/runtime'
    if (-not (Test-Path -LiteralPath $runtimeSrc)) { throw 'dist/runtime is missing; run npm run stage:npilot first' }
    & robocopy.exe $runtimeSrc (Join-Path $SnapshotRoot 'runtime') /E /NFL /NDL /NJH /NJS /R:1 /W:1 | Out-Null
    if ($LASTEXITCODE -gt 7) { throw "robocopy runtime failed ($LASTEXITCODE)" }

    Write-Host '[snapshot] copying release binaries and integrity files'
    foreach ($file in @(
            'NAI-OS.exe', 'nai-os-service.exe', 'nai-os-cli.exe', 'NAI_OS.pdb',
            'sluhk.dll', 'SHA256SUMS', 'SHA256SUMS.sig', 'provenance.json', 'native-inputs.json'
        )) {
        $source = Join-Path $ReleaseDir $file
        if (-not (Test-Path -LiteralPath $source)) { throw "release input is missing: $source" }
        Copy-Item -LiteralPath $source -Destination (Join-Path $SnapshotRoot $file) -Force
    }

    $manifest = Get-Content -LiteralPath $manifestTemplate -Raw
    $manifest = $manifest.Replace('{{version}}', $Version).Replace('{{architecture}}', $Arch)
    [System.IO.File]::WriteAllText((Join-Path $SnapshotRoot 'AppxManifest.xml'), $manifest, [System.Text.UTF8Encoding]::new($false))
}

# ── verify the snapshot against the build's integrity manifest ─────────────
$sumsPath = Join-Path $SnapshotRoot 'SHA256SUMS'
if (-not (Test-Path -LiteralPath $sumsPath)) { throw 'snapshot has no SHA256SUMS' }
$mismatch = @()
$missing = @()
$checked = 0
foreach ($line in Get-Content -LiteralPath $sumsPath) {
    if ($line -notmatch '^([0-9a-fA-F]{64})\s{2}(.+)$') { continue }
    $expected = $Matches[1].ToLowerInvariant()
    $relative = $Matches[2].Replace('/', '\')
    $file = Join-Path $SnapshotRoot $relative
    if (-not (Test-Path -LiteralPath $file)) { $missing += $relative; continue }
    $checked++
    if ((Sha256 $file) -ne $expected) { $mismatch += $relative }
}
if ($missing.Count -gt 0) { throw "snapshot is missing $($missing.Count) SHA256SUMS entries (first: $($missing[0]))" }
if ($mismatch.Count -gt 0) { throw "snapshot has $($mismatch.Count) SHA256SUMS mismatches (first: $($mismatch[0]))" }
Write-Host "[verify] SHA256SUMS: $checked static files match the build manifest"

$runtimeManifest = Join-Path $SnapshotRoot 'runtime\npilot-agent\manifest.json'
if (-not (Test-Path -LiteralPath $runtimeManifest)) { throw 'snapshot is missing runtime/npilot-agent/manifest.json' }
$runtimeHashManifest = Join-Path $SnapshotRoot 'runtime\npilot-agent\hash-manifest.json'
if (Test-Path -LiteralPath $runtimeHashManifest) {
    $hashManifest = Get-Content -LiteralPath $runtimeHashManifest -Raw | ConvertFrom-Json
    # Accept either { files: { rel: sha } } or a flat map.
    $files = if ($hashManifest.PSObject.Properties.Name -contains 'files') { $hashManifest.files } else { $hashManifest }
    $runtimeChecked = 0
    foreach ($property in $files.PSObject.Properties) {
        $relative = $property.Name.Replace('/', '\')
        $file = Join-Path (Join-Path $SnapshotRoot 'runtime\npilot-agent\app') $relative
        if (-not (Test-Path -LiteralPath $file)) { throw "runtime snapshot is missing $relative" }
        if ((Sha256 $file) -ne ([string]$property.Value).ToLowerInvariant()) { throw "runtime snapshot hash mismatch: $relative" }
        $runtimeChecked++
    }
    Write-Host "[verify] npilot runtime: $runtimeChecked files match hash-manifest.json"
}

# ── pack and sign ──────────────────────────────────────────────────────────
$sdk = Resolve-MakeAppx
if (Test-Path -LiteralPath $OutMsix) { Remove-Item -LiteralPath $OutMsix -Force }
New-Item -ItemType Directory -Path (Split-Path -Parent $OutMsix) -Force | Out-Null
Write-Host "[pack] $SnapshotRoot -> $OutMsix"
& $sdk.MakeAppx pack /d $SnapshotRoot /p $OutMsix /nv /o
if ($LASTEXITCODE -ne 0 -or -not (Test-Path -LiteralPath $OutMsix)) { throw "makeappx pack failed ($LASTEXITCODE)" }

$thumbprint = $env:NAI_MSIX_SIGNING_THUMBPRINT
if (-not $thumbprint -and (Test-Path -LiteralPath $Pfx)) {
    $ensure = Join-Path $PSScriptRoot 'ensure-msix-cert.ps1'
    if (Test-Path -LiteralPath $ensure) {
        $thumbprint = (& pwsh -NoProfile -ExecutionPolicy Bypass -File $ensure -Pfx $Pfx -PwdFile $PwdFile).Trim()
    }
}
if (-not $thumbprint -or $thumbprint -notmatch '^[0-9A-Fa-f]{40}$') { throw 'no MSIX signing certificate' }
& $sdk.SignTool sign /fd SHA256 /sha1 $thumbprint /tr http://time.certum.pl /td sha256 $OutMsix
if ($LASTEXITCODE -ne 0) { throw "signtool sign failed ($LASTEXITCODE)" }

$signature = Get-AuthenticodeSignature -LiteralPath $OutMsix
if ($signature.Status -ne 'Valid') { throw "packed MSIX signature is $($signature.Status)" }
$hash = Sha256 $OutMsix
[ordered]@{
    schema = 'nai.os.msix-snapshot-package.v1'
    msix = $OutMsix
    msixSha256 = $hash
    bytes = (Get-Item -LiteralPath $OutMsix).Length
    signature = [ordered]@{
        status = [string]$signature.Status
        subject = $signature.SignerCertificate.Subject
        thumbprint = $signature.SignerCertificate.Thumbprint
    }
    snapshot = $SnapshotRoot
    staticFilesVerified = $checked
    sdk = $sdk.Sdk
} | ConvertTo-Json -Depth 8

