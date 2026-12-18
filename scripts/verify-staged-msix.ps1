#requires -Version 7.0
<#
.SYNOPSIS
  Verify the actual bytes of a staged NAI OS MSIX before any installation.

.DESCRIPTION
  Reads the MSIX as a zip (no extraction of the whole package), hashes the exact
  packaged fabric host + manifest, checks the authorized SHA-256 pins, verifies
  the host manifest policy/version/protocol/storage and the embedded dashboard
  identity, then verifies the MSIX Authenticode signature and package identity.

  Read-only. It never installs the package.

.EXAMPLE
  pwsh ./scripts/verify-staged-msix.ps1 `
    -Msix target/x86_64-pc-windows-msvc/release/bundle/msix/NAI.OS_2.8.175.0_x64.msix `
    -ExpectedHostSha256 9d163f... `
    -ExpectedManifestSha256 3788834... `
    -ExpectedDashboardBlake3 80f1c19...
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$Msix,
    [Parameter(Mandatory = $true)]
    [string]$ExpectedHostSha256,
    [Parameter(Mandatory = $true)]
    [string]$ExpectedManifestSha256,
    [string]$ExpectedDashboardBlake3 = '',
    [string]$ExpectedVersion = '',
    [string]$ExpectedHostVersion = '0.1.35',
    [string]$OutFile = ''
)

$ErrorActionPreference = 'Stop'
$Msix = (Resolve-Path -LiteralPath $Msix).Path
$failures = 0
$gates = [System.Collections.Generic.List[object]]::new()

function Gate([string]$name, [bool]$ok, [string]$detail) {
    $script:gates.Add([ordered]@{ gate = $name; ok = $ok; detail = $detail })
    if (-not $ok) { $script:failures += 1 }
    Write-Host ("{0} {1}: {2}" -f $(if ($ok) { 'PASS' } else { 'FAIL' }), $name, $detail)
}

function Sha256([string]$path) { (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant() }

Add-Type -AssemblyName System.IO.Compression.FileSystem
$zip = [System.IO.Compression.ZipFile]::OpenRead($Msix)
$temp = Join-Path ([System.IO.Path]::GetTempPath()) ("nai-msix-verify-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $temp -Force | Out-Null
try {
    function Extract-Entry([string]$name, [string]$destination) {
        $entry = $zip.Entries | Where-Object { $_.FullName -eq $name } | Select-Object -First 1
        if (-not $entry) { return $null }
        New-Item -ItemType Directory -Path (Split-Path -Parent $destination) -Force | Out-Null
        [System.IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $destination, $true)
        return $destination
    }

    $hostPath = Extract-Entry 'static/lattice/host/nai-fabric-host.exe' (Join-Path $temp 'nai-fabric-host.exe')
    $manifestPath = Extract-Entry 'static/lattice/host/host-manifest.json' (Join-Path $temp 'host-manifest.json')
    $appManifestPath = Extract-Entry 'AppxManifest.xml' (Join-Path $temp 'AppxManifest.xml')
    $appExePath = Extract-Entry 'NAI-OS.exe' (Join-Path $temp 'NAI-OS.exe')

    Gate 'package.host_entry' ($null -ne $hostPath) 'static/lattice/host/nai-fabric-host.exe'
    Gate 'package.host_manifest_entry' ($null -ne $manifestPath) 'static/lattice/host/host-manifest.json'
    Gate 'package.app_exe_entry' ($null -ne $appExePath) 'NAI-OS.exe'
    Gate 'package.appx_manifest_entry' ($null -ne $appManifestPath) 'AppxManifest.xml'

    if ($hostPath) {
        $hostSha = Sha256 $hostPath
        Gate 'package.host_sha_authorized' ($hostSha -eq $ExpectedHostSha256.Trim().ToLowerInvariant()) "authorized=$($ExpectedHostSha256.Trim().ToLowerInvariant()), packaged=$hostSha"
    }
    if ($manifestPath) {
        $manifestSha = Sha256 $manifestPath
        Gate 'package.manifest_sha_authorized' ($manifestSha -eq $ExpectedManifestSha256.Trim().ToLowerInvariant()) "authorized=$($ExpectedManifestSha256.Trim().ToLowerInvariant()), packaged=$manifestSha"
        $manifest = Get-Content -LiteralPath $manifestPath -Raw | ConvertFrom-Json
        Gate 'manifest.version' ($manifest.version -eq $ExpectedHostVersion) "version=$($manifest.version) expected=$ExpectedHostVersion"
        Gate 'manifest.protocol' ([int]$manifest.protocol_min -eq 1 -and [int]$manifest.protocol_max -eq 1) "protocol=$($manifest.protocol_min)..$($manifest.protocol_max)"
        Gate 'manifest.storage' ([int]$manifest.storage_schema -eq 1) "storage=$($manifest.storage_schema)"
        # A missing/null remote_apps field is the disabled state in the 0.1.29
        # host manifest; only an explicit different value is a failure.
        $remoteApps = if ([string]::IsNullOrWhiteSpace([string]$manifest.remote_apps)) { 'disabled' } else { [string]$manifest.remote_apps }
        Gate 'manifest.remote_apps' ($remoteApps -eq 'disabled') "remote_apps=$remoteApps"
        if ($ExpectedDashboardBlake3) {
            Gate 'manifest.dashboard_blake3' ($manifest.dashboard_bundle_blake3 -eq $ExpectedDashboardBlake3.Trim().ToLowerInvariant()) "expected=$($ExpectedDashboardBlake3.Trim().ToLowerInvariant()), manifest=$($manifest.dashboard_bundle_blake3)"
        }
        if ($hostPath) {
            Gate 'manifest.host_sha_matches_packaged' ($manifest.sha256 -eq (Sha256 $hostPath)) "manifest=$($manifest.sha256)"
        }
        Gate 'manifest.signer_thumbprint' ($manifest.signer_thumbprint -eq '9C6CBCF11016FD17ABCA7F7816A16E7ECBDE861D') "signer=$($manifest.signer_thumbprint)"
    }

    if ($appManifestPath) {
        [xml]$appx = Get-Content -LiteralPath $appManifestPath -Raw
        $identity = $appx.Package.Identity
        Gate 'package.identity_name' ([string]$identity.Name -eq 'NAI.NAIOS') "name=$($identity.Name)"
        Gate 'package.identity_publisher' ([string]$identity.Publisher -eq 'CN=NAI OS, O=NANOTRIK.AI') "publisher=$($identity.Publisher)"
        if ($ExpectedVersion) {
            Gate 'package.identity_version' ([string]$identity.Version -eq $ExpectedVersion) "expected=$ExpectedVersion, packaged=$($identity.Version)"
        }
    }
} finally {
    $zip.Dispose()
    Remove-Item -LiteralPath $temp -Recurse -Force -ErrorAction SilentlyContinue
}

$signature = Get-AuthenticodeSignature -LiteralPath $Msix
Gate 'package.authenticode' ($signature.Status -eq 'Valid') "status=$($signature.Status)"
Gate 'package.signer_subject' ($signature.SignerCertificate.Subject -eq 'CN=NAI OS, O=NANOTRIK.AI') "subject=$($signature.SignerCertificate.Subject)"
$msixHash = Sha256 $Msix
$evidence = [ordered]@{
    schema = 'nai.os.staged-msix-verification.v1'
    verifiedAt = [DateTime]::UtcNow.ToString('o')
    msix = $Msix
    msixSha256 = $msixHash
    msixBytes = (Get-Item -LiteralPath $Msix).Length
    signature = [ordered]@{
        status = [string]$signature.Status
        subject = $signature.SignerCertificate.Subject
        thumbprint = $signature.SignerCertificate.Thumbprint
    }
    gates = $gates
    failures = $failures
}
if ($OutFile) {
    $parent = Split-Path -Parent $OutFile
    if ($parent) { New-Item -ItemType Directory -Path $parent -Force | Out-Null }
    $evidence | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath $OutFile -Encoding utf8NoBOM
}
$evidence | ConvertTo-Json -Depth 8
if ($failures -gt 0) { exit 2 }
