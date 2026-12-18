#requires -Version 7.0
<#
.SYNOPSIS
  Transaction-safe rollback of the shared Lattice runtime, using the installed
  NAI OS supervisor (no bare active.json copy, no second supervisor).

.DESCRIPTION
  Verifies the exact rollback target (version + independently pinned SHA-256)
  and the installed supervisor, then drives the hidden `--lattice-activation`
  request path. The supervisor acquires the cross-product manager lock, writes
  the rollback journal and the durable activation hold, stops monitor-before-
  worker, moves active.json atomically, starts the target and records
  rollback_complete only after the endpoint reports that exact version.

  The hold prevents any product that keeps bundling 0.1.11 from re-promoting it
  on restart. Use release-hold only when a forward activation is intended.

.EXAMPLE
  pwsh ./scripts/rollback-lattice-runtime.ps1 `
    -Version 0.1.8 `
    -Sha256 59d46b139f05d85d2f4c5d8724d6f17fb7d49e331f32f0dc6f8d821f9f9e771a `
    -Reason "CTO-authorized rollback after activation regression" `
    -AuthorizeRollback
#>
[CmdletBinding()]
param(
    [string]$Version = '0.1.8',
    [string]$Sha256 = '59d46b139f05d85d2f4c5d8724d6f17fb7d49e331f32f0dc6f8d821f9f9e771a',
    [Parameter(Mandatory = $true)][string]$Reason,
    [string]$LatticeRoot = (Join-Path $env:LOCALAPPDATA 'NAI\Lattice'),
    [int]$TimeoutMs = 600000,
    [switch]$AuthorizeRollback
)
$ErrorActionPreference = 'Stop'
if (-not $AuthorizeRollback) {
    throw 'Rollback is not authorized. Re-run with -AuthorizeRollback only after the CTO or incident owner authorizes it.'
}

$package = Get-AppxPackage -Name 'NAI.NAIOS'
if (-not $package) { throw 'NAI.NAIOS is not installed; the transaction-safe supervisor is unavailable' }
$appExe = Join-Path $package.InstallLocation 'NAI-OS.exe'
if (-not (Test-Path -LiteralPath $appExe)) { throw "installed supervisor is missing: $appExe" }

$targetExe = Join-Path $LatticeRoot "runtime\$Version\nai-fabric-host.exe"
if (-not (Test-Path -LiteralPath $targetExe)) { throw "rollback runtime is not installed: $targetExe" }
$actual = (Get-FileHash -LiteralPath $targetExe -Algorithm SHA256).Hash.ToLowerInvariant()
if ($actual -ne $Sha256.Trim().ToLowerInvariant()) {
    throw "rollback runtime SHA-256 mismatch: expected $($Sha256.Trim().ToLowerInvariant()), got $actual"
}

$stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
$requestPath = Join-Path $LatticeRoot "rollback-request-$stamp.json"
$resultPath = Join-Path $LatticeRoot "rollback-result-$stamp.json"
$request = [ordered]@{
    schema = 'nai.lattice.qualification.request.v1'
    operation = 'rollback'
    root = $LatticeRoot
    version = $Version
    sha256 = $Sha256.Trim().ToLowerInvariant()
    reason = $Reason
    allow_production = $true
    result_path = $resultPath
}
$request | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath $requestPath -Encoding utf8NoBOM

Write-Host "[rollback] requesting $Version ($Sha256) through the installed supervisor"
$process = Start-Process -FilePath $appExe -ArgumentList "--lattice-activation `"$requestPath`"" -PassThru
if (-not $process.WaitForExit($TimeoutMs)) {
    Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue
    throw "rollback request timed out after ${TimeoutMs}ms; inspect $LatticeRoot\activation.json"
}
if (Test-Path -LiteralPath $resultPath) {
    $result = Get-Content -LiteralPath $resultPath -Raw | ConvertFrom-Json
    $result | ConvertTo-Json -Depth 10
}
if ($process.ExitCode -ne 0) {
    throw "rollback failed (exit $($process.ExitCode)); the journal and hold are preserved for recovery"
}

$active = Get-Content -LiteralPath (Join-Path $LatticeRoot 'active.json') -Raw | ConvertFrom-Json
$hold = if (Test-Path -LiteralPath (Join-Path $LatticeRoot 'activation-hold.json')) {
    Get-Content -LiteralPath (Join-Path $LatticeRoot 'activation-hold.json') -Raw | ConvertFrom-Json
} else { $null }
$endpoint = if (Test-Path -LiteralPath (Join-Path $LatticeRoot 'v1\endpoint.json')) {
    Get-Content -LiteralPath (Join-Path $LatticeRoot 'v1\endpoint.json') -Raw | ConvertFrom-Json
} else { $null }
if ($active.version -ne $Version) { throw "active.json is $($active.version), expected $Version" }
if (-not $hold -or -not $hold.hold -or $hold.ceiling -ne $Version) { throw 'durable rollback hold was not written' }
if (-not $endpoint -or -not $endpoint.pid) { throw 'rollback runtime did not publish an endpoint' }
$running = (Get-Process -Id $endpoint.pid -ErrorAction SilentlyContinue).Path
if (-not $running -or $running -notlike "*\runtime\$Version\*") {
    throw "endpoint pid $($endpoint.pid) is not running $Version"
}
[ordered]@{
    active = $active.version
    hold = $hold
    endpointPid = $endpoint.pid
    runningImage = $running
    result = $resultPath
} | ConvertTo-Json -Depth 8

