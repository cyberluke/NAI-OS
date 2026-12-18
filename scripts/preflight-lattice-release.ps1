#Requires -Version 7.0
<#
.SYNOPSIS
  Manifest-driven preflight for an NAI Lattice host activation candidate.

.DESCRIPTION
  Validates the candidate from its signed host manifest plus an independently
  configured signing trust root. It never uses the candidate manifest as the
  sole authority for its own signer.

  Internal mode accepts an explicitly approved dirty-tree candidate with a
  preserved SOURCE-PROVENANCE.json. Public mode keeps the stronger committed,
  tagged and published-source gate.

  This script is read-only: it does not write active.json, stop the host,
  activate a candidate, install a package or publish anything.

  Exit 0 = all gates passed; 2 = one or more gates failed.

.EXAMPLE
  pwsh ./scripts/preflight-lattice-release.ps1 `
    -Mode Internal `
    -CandidateDir ..\NAI-Lattice\dist\latest `
    -LatticeRepo ..\NAI-Lattice `
    -RequireRestrictedPolicy -AllowDirtySource
#>
[CmdletBinding()]
param(
    [ValidateSet('Internal', 'Public')]
    [string]$Mode = 'Internal',

    [string]$CandidateDir = '',

    [string]$Version = '',

    [string]$BaseUrl = 'https://www.nai-haus.com/NAI-Lattice',

    [string]$LatticeRepo = $(if ($env:NAI_LATTICE_SRC) { $env:NAI_LATTICE_SRC } else { Join-Path (Split-Path -Parent (Split-Path -Parent $PSScriptRoot)) 'NAI-Lattice' }),

    [string]$NaiOsRepo = $(if ($env:NAI_OS_SRC) { $env:NAI_OS_SRC } else { Split-Path -Parent $PSScriptRoot }),

    [string]$DashboardDir = '',

    [string]$WorkDir = (Join-Path $env:TEMP "nai-os-preflight-$(Get-Date -Format yyyyMMdd-HHmmss)"),

    [string]$TrustSignerThumbprint = $(if ($env:NAI_LATTICE_TRUST_SIGNER_SHA1) { $env:NAI_LATTICE_TRUST_SIGNER_SHA1 } else { '9C6CBCF11016FD17ABCA7F7816A16E7ECBDE861D' }),

    [string]$RollbackVersion = '',

    # Independently authorized artifact identities. These must come from the
    # release authorization (CTO/change ticket), never from the candidate's own
    # manifest. With -RequirePinnedIdentity both are mandatory gates.
    [string]$ExpectedHostSha256 = '',

    [string]$ExpectedManifestSha256 = '',

    [switch]$RequirePinnedIdentity,

    [int]$MinimumDiskHeadroomGb = 5,

    [switch]$RequireRestrictedPolicy,

    [switch]$AllowDirtySource
)

$ErrorActionPreference = 'Stop'
$gates = [System.Collections.Generic.List[object]]::new()
$warnings = [System.Collections.Generic.List[object]]::new()
$failures = 0

function Gate([string]$Name, [bool]$Ok, [string]$Detail) {
    $script:gates.Add([pscustomobject]@{ gate = $Name; ok = $Ok; detail = $Detail })
    if (-not $Ok) { $script:failures += 1 }
    Write-Host ("{0} {1}: {2}" -f $(if ($Ok) { 'PASS' } else { 'FAIL' }), $Name, $Detail)
}

function Warn([string]$Name, [string]$Detail) {
    $script:warnings.Add([pscustomobject]@{ warning = $Name; detail = $Detail })
    Write-Host ("WARN {0}: {1}" -f $Name, $Detail)
}

function Sha256([string]$Path) {
    (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

function Read-Json([string]$Path) {
    Get-Content -LiteralPath $Path -Raw | ConvertFrom-Json
}

New-Item -ItemType Directory -Path $WorkDir -Force | Out-Null

if ($Mode -eq 'Internal') {
    if ([string]::IsNullOrWhiteSpace($CandidateDir)) {
        throw 'Internal mode requires -CandidateDir.'
    }
    $CandidateDir = (Resolve-Path -LiteralPath $CandidateDir).Path
    $manifestPath = Join-Path $CandidateDir 'host\host-manifest.json'
    $hostPath = Join-Path $CandidateDir 'host\nai-fabric-host.exe'
    if ([string]::IsNullOrWhiteSpace($DashboardDir)) {
        $candidateDashboard = Join-Path $CandidateDir 'dashboard'
        if (Test-Path -LiteralPath $candidateDashboard) { $DashboardDir = $candidateDashboard }
    }
}
else {
    if ([string]::IsNullOrWhiteSpace($Version)) {
        throw 'Public mode requires -Version.'
    }
    $manifestPath = Join-Path $WorkDir 'host-manifest.json'
    $hostPath = Join-Path $WorkDir 'nai-fabric-host.exe'
    Invoke-WebRequest -UseBasicParsing -Uri "$BaseUrl/$Version/host-manifest.json" -OutFile $manifestPath -TimeoutSec 120
    Invoke-WebRequest -UseBasicParsing -Uri "$BaseUrl/$Version/nai-fabric-host.exe" -OutFile $hostPath -TimeoutSec 120
}

$manifest = Read-Json $manifestPath
$resolvedVersion = if ($Version) { $Version.TrimStart('v') } else { [string]$manifest.version }
Gate 'candidate.version' ([string]$manifest.version -eq $resolvedVersion) "manifest=$($manifest.version), requested=$resolvedVersion"
Gate 'candidate.protocol' ([int]$manifest.protocol_min -eq 1 -and [int]$manifest.protocol_max -eq 1) "protocol=$($manifest.protocol_min)..$($manifest.protocol_max)"
Gate 'candidate.storage' ([int]$manifest.storage_schema -eq 1) "storage=$($manifest.storage_schema)"
Gate 'candidate.target' ($manifest.target -eq 'x86_64-pc-windows-msvc') "target=$($manifest.target)"
Gate 'candidate.policy_field' ((-not $RequireRestrictedPolicy) -or ($manifest.remote_apps -eq 'disabled')) "remote_apps=$($manifest.remote_apps), required=$([bool]$RequireRestrictedPolicy)"

$hostSha = Sha256 $hostPath
Gate 'candidate.host_sha' ($hostSha -eq ([string]$manifest.sha256).ToLowerInvariant()) "manifest=$($manifest.sha256), file=$hostSha"
$manifestSha = Sha256 $manifestPath

# Independent identity binding: a checksum computed from an untrusted manifest
# and compared with another value from the same package is not authentication.
# When pinned identities are supplied (or required), the file hashes must match
# the authorization values exactly.
if ($RequirePinnedIdentity -or $ExpectedHostSha256 -or $ExpectedManifestSha256) {
    Gate 'authorization.host_sha_pinned' (-not [string]::IsNullOrWhiteSpace($ExpectedHostSha256)) 'expected host SHA-256 is required by the authorization'
    Gate 'authorization.manifest_sha_pinned' (-not [string]::IsNullOrWhiteSpace($ExpectedManifestSha256)) 'expected manifest SHA-256 is required by the authorization'
    if (-not [string]::IsNullOrWhiteSpace($ExpectedHostSha256)) {
        Gate 'candidate.host_sha_authorized' ($hostSha -eq $ExpectedHostSha256.Trim().ToLowerInvariant()) "authorized=$($ExpectedHostSha256.Trim().ToLowerInvariant()), file=$hostSha"
    }
    if (-not [string]::IsNullOrWhiteSpace($ExpectedManifestSha256)) {
        Gate 'candidate.manifest_sha_authorized' ($manifestSha -eq $ExpectedManifestSha256.Trim().ToLowerInvariant()) "authorized=$($ExpectedManifestSha256.Trim().ToLowerInvariant()), file=$manifestSha"
    }
}

$hostSig = Get-AuthenticodeSignature -LiteralPath $hostPath
Gate 'candidate.authenticode' ($hostSig.Status -eq 'Valid') "status=$($hostSig.Status)"
Gate 'candidate.trusted_signer' ($hostSig.SignerCertificate.Thumbprint -eq $TrustSignerThumbprint) "actual=$($hostSig.SignerCertificate.Thumbprint), trust_root=$TrustSignerThumbprint"
Gate 'manifest.signer' ($manifest.signer_thumbprint -eq $TrustSignerThumbprint) "manifest=$($manifest.signer_thumbprint), trust_root=$TrustSignerThumbprint"
Gate 'manifest.signature_status' ($manifest.signature_status -in @('Signed', 'Valid')) "status=$($manifest.signature_status)"
Warn 'manifest.detached_signature' "host-manifest.json is SHA-256 pinned (${manifestSha}); trust is carried by the Authenticode-signed host, the independent trust root and the pinned manifest hash. No detached manifest signature exists."
Warn 'candidate.runtime_version' 'The host has no PE version resource or CLI flag; the exact running version is established by the isolated integration smoke test (endpoint + /lattice/api/summary), not by this read-only preflight.'

if (-not [string]::IsNullOrWhiteSpace($DashboardDir)) {
    $dashboardDirPath = (Resolve-Path -LiteralPath $DashboardDir).Path
    $bundleManifestPath = Join-Path $dashboardDirPath 'bundle-manifest.json'
    Gate 'dashboard.manifest_present' (Test-Path -LiteralPath $bundleManifestPath) $bundleManifestPath
    if (Test-Path -LiteralPath $bundleManifestPath) {
        $bundleSha = Sha256 $bundleManifestPath
        Gate 'dashboard.manifest_sha' ($bundleSha -eq ([string]$manifest.dashboard_manifest_sha256).ToLowerInvariant()) "manifest=$($manifest.dashboard_manifest_sha256), file=$bundleSha"
        $verifier = Join-Path $LatticeRepo 'scripts\release\verify-dashboard-bundle.mjs'
        $verifyOutput = & node $verifier $dashboardDirPath 2>&1
        $verifyExit = $LASTEXITCODE
        Gate 'dashboard.bundle_verify' ($verifyExit -eq 0) (($verifyOutput | Out-String).Trim())
        if ($verifyExit -eq 0) {
            $verifyJson = ($verifyOutput | Out-String).Trim() | ConvertFrom-Json
            Gate 'dashboard.entry_blake3' ($verifyJson.entryBlake3 -eq $manifest.dashboard_bundle_blake3) "manifest=$($manifest.dashboard_bundle_blake3), actual=$($verifyJson.entryBlake3)"
        }
    }
}
else {
    Gate 'dashboard.bundle_files' $false 'no dashboard directory supplied; file-level dashboard verification was not possible'
}

$sourceHead = (& git -C $LatticeRepo rev-parse --short HEAD).Trim()
$sourceFull = (& git -C $LatticeRepo rev-parse HEAD).Trim()
$sourceStatus = @(& git -C $LatticeRepo status --porcelain)
$manifestGit = [string]$manifest.git
$gitIsDirty = $sourceStatus.Count -gt 0 -or $manifestGit.Contains('+dirty')
if ($Mode -eq 'Internal') {
    Gate 'source.head_matches_manifest' ($manifestGit.StartsWith($sourceHead)) "git=$manifestGit, head=$sourceHead"
    Gate 'source.provenance_present' (Test-Path -LiteralPath (Join-Path $CandidateDir 'SOURCE-PROVENANCE.json')) 'SOURCE-PROVENANCE.json'
    if ($gitIsDirty) {
        Gate 'source.internal_dirty_authorized' ([bool]$AllowDirtySource) 'dirty shared tree requires explicit -AllowDirtySource'
    }
}
else {
    Gate 'source.clean' ($sourceStatus.Count -eq 0) "porcelain_lines=$($sourceStatus.Count)"
    Gate 'source.commit_matches_manifest' ($manifestGit -eq $sourceHead) "git=$manifestGit, head=$sourceHead"
    $tag = ''
    try { $tag = (& git -C $LatticeRepo describe --exact-match --tags HEAD 2>$null).Trim() } catch { $tag = '' }
    Gate 'source.exact_tag' (-not [string]::IsNullOrWhiteSpace($tag)) "tag=$tag"
    if ($gitIsDirty) { Gate 'source.public_clean' $false 'public mode refuses a dirty manifest or worktree' }
}

$activePath = Join-Path $env:LOCALAPPDATA 'NAI\Lattice\active.json'
$endpointPath = Join-Path $env:LOCALAPPDATA 'NAI\Lattice\v1\endpoint.json'
$active = Read-Json $activePath
$rollbackVersionResolved = if ($RollbackVersion) { $RollbackVersion } else { [string]$active.version }
$activeExe = Join-Path $env:LOCALAPPDATA "NAI\Lattice\runtime\$($active.version)\nai-fabric-host.exe"
$activeSha = Sha256 $activeExe
$activeSig = Get-AuthenticodeSignature -LiteralPath $activeExe
Gate 'production.active_sha' ($activeSha -eq ([string]$active.sha256).ToLowerInvariant()) "active=$($active.sha256), file=$activeSha"
Gate 'production.active_signature' ($activeSig.Status -eq 'Valid') "status=$($activeSig.Status)"
Gate 'production.candidate_newer' ([version]$resolvedVersion -gt [version]$active.version) "candidate=$resolvedVersion, active=$($active.version)"
Gate 'rollback.version_is_active' ($rollbackVersionResolved -eq [string]$active.version) "rollback=$rollbackVersionResolved, active=$($active.version)"
$rollbackExe = Join-Path $env:LOCALAPPDATA "NAI\Lattice\runtime\$rollbackVersionResolved\nai-fabric-host.exe"
$rollbackExists = Test-Path -LiteralPath $rollbackExe
$rollbackSha = if ($rollbackExists) { Sha256 $rollbackExe } else { '' }
$rollbackSig = if ($rollbackExists) { Get-AuthenticodeSignature -LiteralPath $rollbackExe } else { $null }
Gate 'rollback.host_present' $rollbackExists $rollbackExe
Gate 'rollback.host_sha' ($rollbackExists -and $rollbackSha -eq ([string]$active.sha256).ToLowerInvariant()) "active=$($active.sha256), rollback_file=$rollbackSha"
Gate 'rollback.host_signature' ($rollbackExists -and $rollbackSig.Status -eq 'Valid') "status=$(if ($rollbackSig) { $rollbackSig.Status } else { 'missing' })"
$previousPath = Join-Path $env:LOCALAPPDATA 'NAI\Lattice\previous.json'
if (Test-Path -LiteralPath $previousPath) {
    $previous = Read-Json $previousPath
    if ([string]$previous.version -ne [string]$active.version) {
        Warn 'rollback.previous_json_stale' "previous.json=$($previous.version), active=$($active.version); activation must capture the active runtime transactionally, not trust this file"
    }
}
if (Test-Path -LiteralPath $endpointPath) {
    $endpoint = Read-Json $endpointPath
    if ($endpoint.protocol) {
        $protocolOk = ([int]$manifest.protocol_min -le [int]$endpoint.protocol.max) -and ([int]$manifest.protocol_max -ge [int]$endpoint.protocol.min)
        Gate 'production.protocol_compatible' $protocolOk "candidate=$($manifest.protocol_min)..$($manifest.protocol_max), active=$($endpoint.protocol.min)..$($endpoint.protocol.max)"
    }
}

$diskSamplePath = if ($CandidateDir) { $CandidateDir } else { $WorkDir }
$diskRoot = [System.IO.Path]::GetPathRoot((Resolve-Path -LiteralPath $diskSamplePath).Path)
$freeGb = [math]::Round(([System.IO.DriveInfo]::new($diskRoot)).AvailableFreeSpace / 1GB, 2)
Gate 'disk.headroom' ($freeGb -ge $MinimumDiskHeadroomGb) "free=${freeGb}GB, required=${MinimumDiskHeadroomGb}GB"

$summary = [ordered]@{
    schema = 'nai.lattice.activation-preflight.v2'
    generatedAt = [DateTime]::UtcNow.ToString('o')
    mode = $Mode
    version = $resolvedVersion
    candidateDir = $CandidateDir
    host = [ordered]@{ sha256 = $hostSha; signer = $hostSig.SignerCertificate.Thumbprint; authenticode = [string]$hostSig.Status }
    manifest = [ordered]@{ sha256 = $manifestSha; git = $manifestGit; remote_apps = $manifest.remote_apps }
    authorization = [ordered]@{
        pinned = [bool]($RequirePinnedIdentity -or $ExpectedHostSha256 -or $ExpectedManifestSha256)
        expectedHostSha256 = $ExpectedHostSha256
        expectedManifestSha256 = $ExpectedManifestSha256
        trustSignerThumbprint = $TrustSignerThumbprint
    }
    source = [ordered]@{ head = $sourceFull; dirty = $gitIsDirty }
    production = [ordered]@{ version = $active.version; sha256 = $active.sha256 }
    rollback = [ordered]@{ version = $rollbackVersionResolved; sha256 = $rollbackSha }
    disk = [ordered]@{ freeGb = $freeGb; requiredGb = $MinimumDiskHeadroomGb }
    gates = $gates
    warnings = $warnings
    failures = $failures
}
$summaryPath = Join-Path $WorkDir 'preflight-summary.json'
$summary | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath $summaryPath -Encoding utf8
Write-Host "preflight-summary -> $summaryPath"
$summary | ConvertTo-Json -Depth 6
if ($failures -gt 0) { exit 2 }
