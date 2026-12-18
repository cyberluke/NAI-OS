#requires -Version 7.0
<#
.SYNOPSIS
  Isolated qualification of the NAI OS Lattice supervisor activation/rollback
  transaction.

.DESCRIPTION
  Runs the release NAI-OS.exe's hidden `--lattice-activation` entry point against
  a scratch lattice root seeded with COPIED production storage. It never writes
  to the production root and never launches the shell.

  Scenarios:
    1. clean forward activation (0.1.8 -> 0.1.11)
    2. interruption at staging, rollback_captured, active_promoted, active_written
    3. clean intentional rollback (0.1.11 -> 0.1.8) with a durable hold
    4. repeated supervisor recovery must NOT re-promote 0.1.11
    5. interrupted rollback (rollback_captured / rollback_promoted)
    6. candidate startup failure -> explicit rollback
    7. real signed extension catalog + asset checks (HTTP)
    8. ledger preservation across every scenario

  Evidence is written to <ScratchRoot>\evidence.json and results/*.json.

.PARAMETER AppExe
  Release NAI-OS.exe built by scripts/build-release-local.ps1.

.PARAMETER CandidateHostDir
  Directory containing the exact frozen host + manifest
  (dist/0.1.11-restricted-failclosed/host).

.PARAMETER ProductionRoot
  Live %LOCALAPPDATA%\NAI\Lattice, used only as a READ source for copied state.

.PARAMETER ScratchRoot
  Isolated root. Defaults to target/lattice-qualification/<timestamp>.
#>
[CmdletBinding()]
param(
    [string]$AppExe = (Join-Path (Split-Path -Parent $PSScriptRoot) 'target\x86_64-pc-windows-msvc\release\NAI-OS.exe'),
    [string]$CandidateHostDir = $(if ($env:NAI_LATTICE_CANDIDATE_HOST_DIR) { $env:NAI_LATTICE_CANDIDATE_HOST_DIR } else { Join-Path (Split-Path -Parent (Split-Path -Parent $PSScriptRoot)) 'NAI-Lattice\dist\latest\host' }),
    [string]$ProductionRoot = (Join-Path $env:LOCALAPPDATA 'NAI\Lattice'),
    [string]$ScratchRoot = (Join-Path (Split-Path -Parent $PSScriptRoot) ('target\lattice-qualification\' + (Get-Date -Format 'yyyyMMdd-HHmmss'))),
    [string]$RollbackVersion = '0.1.8',
    [string]$RollbackSha256 = '59d46b139f05d85d2f4c5d8724d6f17fb7d49e331f32f0dc6f8d821f9f9e771a',
    [int]$ControlPort = 0,
    [string]$Instance = '',
    [switch]$KeepHosts
)

$ErrorActionPreference = 'Stop'
$AppExe = (Resolve-Path -LiteralPath $AppExe).Path
$CandidateHostDir = (Resolve-Path -LiteralPath $CandidateHostDir).Path
$ProductionRoot = (Resolve-Path -LiteralPath $ProductionRoot).Path
if ([string]::IsNullOrWhiteSpace($Instance)) {
    # The host validates NAI_LATTICE_INSTANCE as [A-Za-z0-9_-]{1,24}; keep the
    # isolated name short and unique so it can never collide with another QA
    # instance's singleton.
    $Instance = 'nlq-' + (Get-Date -Format 'HHmmss') + '-' + (Get-Random -Minimum 1000 -Maximum 9999)
}
if ($Instance -notmatch '^[A-Za-z0-9_-]{1,24}$') {
    throw "Instance '$Instance' must match [A-Za-z0-9_-]{1,24} (host singleton contract)"
}
$ScratchRoot = [System.IO.Path]::GetFullPath($ScratchRoot)
$root = Join-Path $ScratchRoot 'NAI\Lattice'
$localAppData = Join-Path $ScratchRoot 'LocalAppData'
$extensions = Join-Path $ScratchRoot 'extensions'
$results = Join-Path $ScratchRoot 'results'
$baseline = Join-Path $ScratchRoot 'baseline'
if ($ControlPort -le 0) {
    $probe = [System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback, 0)
    $probe.Start()
    $ControlPort = [int]$probe.LocalEndpoint.Port
    $probe.Stop()
    Write-Host "[qual] selected free control port $ControlPort"
}
$baseUrl = "http://127.0.0.1:$ControlPort"

$evidence = [ordered]@{
    schema = 'nai.lattice.activation-qualification.v1'
    startedAt = [DateTime]::UtcNow.ToString('o')
    appExe = $AppExe
    appExeSha256 = (Get-FileHash -LiteralPath $AppExe -Algorithm SHA256).Hash.ToLowerInvariant()
    candidateHostDir = $CandidateHostDir
    candidateHostSha256 = (Get-FileHash -LiteralPath (Join-Path $CandidateHostDir 'nai-fabric-host.exe') -Algorithm SHA256).Hash.ToLowerInvariant()
    candidateManifestSha256 = (Get-FileHash -LiteralPath (Join-Path $CandidateHostDir 'host-manifest.json') -Algorithm SHA256).Hash.ToLowerInvariant()
    scratchRoot = $ScratchRoot
    baseUrl = $baseUrl
    scenarios = [System.Collections.Generic.List[object]]::new()
}

function Record([string]$name, [bool]$ok, $detail) {
    $entry = [ordered]@{ scenario = $name; ok = $ok; detail = $detail; at = [DateTime]::UtcNow.ToString('o') }
    $script:evidence.scenarios.Add($entry)
    $color = if ($ok) { 'Green' } else { 'Red' }
    Write-Host ("[{0}] {1}" -f $(if ($ok) { 'PASS' } else { 'FAIL' }), $name) -ForegroundColor $color
    if (-not $ok) { Write-Host ($detail | ConvertTo-Json -Depth 8) -ForegroundColor DarkRed }
}

function Assert-True([bool]$condition, [string]$message) {
    if (-not $condition) { throw "ASSERT: $message" }
}

function Assert-Equal($actual, $expected, [string]$label) {
    if ("$actual" -ne "$expected") { throw "ASSERT $label : expected '$expected', got '$actual'" }
}

function Write-JsonFile([string]$path, $value) {
    $parent = Split-Path -Parent $path
    if ($parent) { New-Item -ItemType Directory -Path $parent -Force | Out-Null }
    $value | ConvertTo-Json -Depth 12 | Set-Content -LiteralPath $path -Encoding utf8NoBOM
}

# ── environment (restored before this script exits) ─────────────────────────
$envKeys = @('LOCALAPPDATA', 'NAI_LATTICE_ROOT', 'NAI_LATTICE_INSTANCE', 'NAI_LATTICE_EXTENSIONS_DIR', 'LEGACY_EXTERNAL_CTRL_PORT', 'NAI_LATTICE_REMOTE_APPS')
$savedEnv = @{}
foreach ($key in $envKeys) { $savedEnv[$key] = [Environment]::GetEnvironmentVariable($key, 'Process') }

function Set-QualificationEnv {
    $env:LOCALAPPDATA = $localAppData
    $env:NAI_LATTICE_ROOT = (Join-Path $root 'v1')
    $env:NAI_LATTICE_INSTANCE = $Instance
    $env:NAI_LATTICE_EXTENSIONS_DIR = $extensions
    $env:LEGACY_EXTERNAL_CTRL_PORT = "$ControlPort"
    $env:NAI_LATTICE_REMOTE_APPS = '0'
}

function Restore-Env {
    foreach ($key in $envKeys) {
        [Environment]::SetEnvironmentVariable($key, $savedEnv[$key], 'Process')
    }
}

# ── scratch preparation ─────────────────────────────────────────────────────
function Copy-Tree([string]$source, [string]$destination, [string[]]$excludeFiles = @(), [string[]]$excludeDirs = @()) {
    $arguments = @($source, $destination, '/E', '/NFL', '/NDL', '/NJH', '/NJS', '/R:1', '/W:1')
    if ($excludeFiles.Count -gt 0) { $arguments += '/XF'; $arguments += $excludeFiles }
    if ($excludeDirs.Count -gt 0) { $arguments += '/XD'; $arguments += $excludeDirs }
    & robocopy.exe @arguments | Out-Null
    if ($LASTEXITCODE -gt 7) { throw "robocopy failed ($LASTEXITCODE): $source -> $destination" }
}

New-Item -ItemType Directory -Path $root, $localAppData, $extensions, $results, $baseline -Force | Out-Null

$productionActive = Join-Path $ProductionRoot 'active.json'
$productionPrevious = Join-Path $ProductionRoot 'previous.json'
$productionRuntime = Join-Path $ProductionRoot ("runtime\" + $RollbackVersion)
Assert-True (Test-Path -LiteralPath $productionActive) "production active.json is missing"
Assert-True (Test-Path -LiteralPath $productionRuntime) "production runtime $RollbackVersion is missing"
Assert-True (Test-Path -LiteralPath (Join-Path $ProductionRoot 'v1\ledger')) "production ledger is missing"

Copy-Item -LiteralPath $productionActive -Destination (Join-Path $baseline 'active.json') -Force
if (Test-Path -LiteralPath $productionPrevious) {
    Copy-Item -LiteralPath $productionPrevious -Destination (Join-Path $baseline 'previous.json') -Force
}
Copy-Item -LiteralPath (Join-Path $baseline 'active.json') -Destination (Join-Path $root 'active.json') -Force
if (Test-Path -LiteralPath (Join-Path $baseline 'previous.json')) {
    Copy-Item -LiteralPath (Join-Path $baseline 'previous.json') -Destination (Join-Path $root 'previous.json') -Force
}

Write-Host "[qual] copying production runtime $RollbackVersion -> $root\runtime\$RollbackVersion"
New-Item -ItemType Directory -Path (Join-Path $root 'runtime') -Force | Out-Null
Copy-Tree $productionRuntime (Join-Path $root ("runtime\" + $RollbackVersion))

Write-Host "[qual] copying production ledger (read-only source, hotstore excluded: live lock) -> $root\v1"
New-Item -ItemType Directory -Path (Join-Path $root 'v1') -Force | Out-Null
Copy-Tree (Join-Path $ProductionRoot 'v1') (Join-Path $root 'v1') `
    @('endpoint.json', 'nai-fabric-host.exe', 'host-restart.log', 'json-bridge.token') `
    @((Join-Path $ProductionRoot 'v1\hot'))

if (Test-Path -LiteralPath (Join-Path $ProductionRoot 'extensions')) {
    Write-Host "[qual] copying installed signed extensions -> $extensions"
    Copy-Tree (Join-Path $ProductionRoot 'extensions') $extensions
}

$ledgerBefore = (Get-ChildItem -LiteralPath (Join-Path $root 'v1\ledger') -Recurse -File | Measure-Object Length -Sum)
$evidence.ledger = [ordered]@{ beforeBytes = $ledgerBefore.Sum; beforeFiles = $ledgerBefore.Count }

# ── isolated host control ───────────────────────────────────────────────────
function Get-IsolatedHostProcesses {
    @(Get-CimInstance Win32_Process -Filter "Name='nai-fabric-host.exe'" -ErrorAction SilentlyContinue |
        Where-Object { $_.ExecutablePath -and $_.ExecutablePath.StartsWith($ScratchRoot, [StringComparison]::OrdinalIgnoreCase) })
}

function Stop-IsolatedHost {
    for ($attempt = 0; $attempt -lt 10; $attempt++) {
        $processes = Get-IsolatedHostProcesses
        if ($processes.Count -eq 0) { return }
        # monitor first (it would otherwise respawn the worker)
        $pids = @($processes | Where-Object { $_.ParentProcessId -notin $processes.ProcessId } | ForEach-Object { $_.ProcessId })
        $pids += @($processes | ForEach-Object { $_.ProcessId })
        foreach ($pidValue in ($pids | Select-Object -Unique)) {
            Stop-Process -Id $pidValue -Force -ErrorAction SilentlyContinue
        }
        Start-Sleep -Milliseconds 500
    }
    $left = Get-IsolatedHostProcesses
    if ($left.Count -gt 0) {
        throw "isolated host processes did not stop: $(@($left | ForEach-Object { $_.ProcessId }) -join ',')"
    }
}

function Reset-Baseline {
    Stop-IsolatedHost
    foreach ($name in @('activation.json', 'activation-hold.json', 'active.json', 'previous.json')) {
        Remove-Item -LiteralPath (Join-Path $root $name) -Force -ErrorAction SilentlyContinue
    }
    Remove-Item -LiteralPath (Join-Path $root 'v1\endpoint.json') -Force -ErrorAction SilentlyContinue
    $runtime = Join-Path $root 'runtime\0.1.11'
    for ($attempt = 0; $attempt -lt 8; $attempt++) {
        if (-not (Test-Path -LiteralPath $runtime)) { break }
        try {
            Remove-Item -LiteralPath $runtime -Recurse -Force -ErrorAction Stop
        } catch {
            Stop-IsolatedHost
            Start-Sleep -Milliseconds 500
        }
    }
    if (Test-Path -LiteralPath $runtime) {
        throw "could not remove the isolated 0.1.11 runtime; a worker still holds the image: $runtime"
    }
    Copy-Item -LiteralPath (Join-Path $baseline 'active.json') -Destination (Join-Path $root 'active.json') -Force
    if (Test-Path -LiteralPath (Join-Path $baseline 'previous.json')) {
        Copy-Item -LiteralPath (Join-Path $baseline 'previous.json') -Destination (Join-Path $root 'previous.json') -Force
    }
}

# ── qualification requests ──────────────────────────────────────────────────
$requestSeq = 0
function New-Request([string]$operation, [hashtable]$extra) {
    $script:requestSeq += 1
    $name = '{0:D2}-{1}' -f $script:requestSeq, $operation
    $requestPath = Join-Path $results ($name + '.request.json')
    $resultPath = Join-Path $results ($name + '.result.json')
    $request = [ordered]@{
        schema = 'nai.lattice.qualification.request.v1'
        operation = $operation
        root = $root
        bundle = $CandidateHostDir
        result_path = $resultPath
        allow_production = $false
    }
    foreach ($key in $extra.Keys) { $request[$key] = $extra[$key] }
    Write-JsonFile $requestPath $request
    return [pscustomobject]@{ name = $name; requestPath = $requestPath; resultPath = $resultPath }
}

function Invoke-Request($request, [int]$timeoutMs = 600000) {
    Remove-Item -LiteralPath $request.resultPath -Force -ErrorAction SilentlyContinue
    $arguments = "--lattice-activation `"$($request.requestPath)`""
    $process = Start-Process -FilePath $AppExe -ArgumentList $arguments -PassThru
    if (-not $process.WaitForExit($timeoutMs)) {
        Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue
        throw "qualification request '$($request.name)' timed out after ${timeoutMs}ms"
    }
    $report = $null
    if (Test-Path -LiteralPath $request.resultPath) {
        $report = Get-Content -LiteralPath $request.resultPath -Raw | ConvertFrom-Json
    }
    return [pscustomobject]@{ exitCode = $process.ExitCode; report = $report; name = $request.name }
}

function Invoke-RequestWithInterruption($request, [string]$phase, [int]$timeoutMs = 120000) {
    # The supervisor's qualification pause is what makes the transaction
    # boundary deterministic: without it the phase can be overwritten in
    # milliseconds and the harness would race the journal.
    $payload = Get-Content -LiteralPath $request.requestPath -Raw | ConvertFrom-Json
    $payload | Add-Member -NotePropertyName pause_after_phase -NotePropertyValue $phase -Force
    $payload | Add-Member -NotePropertyName pause_seconds -NotePropertyValue 120 -Force
    $payload | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath $request.requestPath -Encoding utf8NoBOM

    Remove-Item -LiteralPath $request.resultPath -Force -ErrorAction SilentlyContinue
    $arguments = "--lattice-activation `"$($request.requestPath)`""
    $process = Start-Process -FilePath $AppExe -ArgumentList $arguments -PassThru
    $deadline = (Get-Date).AddSeconds(60)
    $seen = $false
    while ((Get-Date) -lt $deadline) {
        if ($process.HasExited) { break }
        $journalPath = Join-Path $root 'activation.json'
        if (Test-Path -LiteralPath $journalPath) {
            try {
                $journal = Get-Content -LiteralPath $journalPath -Raw | ConvertFrom-Json
                if ($journal.phase -eq $phase) { $seen = $true; break }
            } catch { }
        }
        Start-Sleep -Milliseconds 80
    }
    if (-not $seen) {
        if (-not $process.HasExited) {
            Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue
            throw "interruption phase '$phase' was not reached by '$($request.name)'"
        }
        throw "process exited before interruption phase '$phase' (exit $($process.ExitCode))"
    }
    Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 400
    return [pscustomobject]@{ interruptedAt = $phase; name = $request.name }
}

# ── state / HTTP assertions ─────────────────────────────────────────────────
function Read-Journal {
    $path = Join-Path $root 'activation.json'
    if (Test-Path -LiteralPath $path) { Get-Content -LiteralPath $path -Raw | ConvertFrom-Json } else { $null }
}

function Read-Hold {
    $path = Join-Path $root 'activation-hold.json'
    if (Test-Path -LiteralPath $path) { Get-Content -LiteralPath $path -Raw | ConvertFrom-Json } else { $null }
}

function Read-Active {
    Get-Content -LiteralPath (Join-Path $root 'active.json') -Raw | ConvertFrom-Json
}

function Wait-HostReady([int]$timeoutSec = 90) {
    $deadline = (Get-Date).AddSeconds($timeoutSec)
    while ((Get-Date) -lt $deadline) {
        # Never accept an answer from a foreign host that happens to own the
        # configured control port (leftover QA instances from other sessions).
        $endpointPath = Join-Path $root 'v1\endpoint.json'
        $endpoint = $null
        if (Test-Path -LiteralPath $endpointPath) {
            try { $endpoint = Get-Content -LiteralPath $endpointPath -Raw | ConvertFrom-Json } catch { $endpoint = $null }
        }
        if ($endpoint -and [int]$endpoint.pid -ne 0) {
            $listener = Get-NetTCPConnection -LocalPort $ControlPort -State Listen -ErrorAction SilentlyContinue |
                Select-Object -First 1
            if ($listener -and ([int]$listener.OwningProcess -ne [int]$endpoint.pid)) {
                throw "control port $ControlPort is owned by pid $($listener.OwningProcess), expected isolated worker $($endpoint.pid)"
            }
        }
        try {
            $summary = Invoke-RestMethod -Uri "$baseUrl/lattice/api/summary" -TimeoutSec 2
            if ($summary.version.host) { return $summary }
        } catch { }
        Start-Sleep -Milliseconds 500
    }
    throw "isolated host did not become ready at $baseUrl"
}

function Get-Json([string]$path) {
    (Invoke-WebRequest -UseBasicParsing -Uri "$baseUrl$path" -TimeoutSec 60).Content | ConvertFrom-Json
}

function Get-Status([string]$path) {
    $response = Invoke-WebRequest -UseBasicParsing -SkipHttpErrorCheck -Uri "$baseUrl$path" -TimeoutSec 60
    [pscustomobject]@{ status = [int]$response.StatusCode; headers = $response.Headers; content = $response.Content }
}

function Wait-HostVersion([string]$version, [int]$timeoutSec = 120) {
    # Readiness is the shared contract: the endpoint pid is alive and its image
    # path names the exact runtime version. The HTTP summary is a bonus probe;
    # 0.1.8 does not expose the 0.1.11 dashboard API, and that must not make a
    # correct rollback look failed.
    $deadline = (Get-Date).AddSeconds($timeoutSec)
    while ((Get-Date) -lt $deadline) {
        $endpointPath = Join-Path $root 'v1\endpoint.json'
        if (Test-Path -LiteralPath $endpointPath) {
            $endpoint = $null
            try { $endpoint = Get-Content -LiteralPath $endpointPath -Raw | ConvertFrom-Json } catch { $endpoint = $null }
            if ($endpoint -and [int]$endpoint.pid -ne 0) {
                $process = Get-Process -Id $endpoint.pid -ErrorAction SilentlyContinue
                if ($process -and $process.Path -match "\\runtime\\$([regex]::Escape($version))\\") {
                    $summary = $null
                    try { $summary = Invoke-RestMethod -Uri "$baseUrl/lattice/api/summary" -TimeoutSec 2 } catch { }
                    return [pscustomobject]@{
                        version = $version
                        pid = [int]$endpoint.pid
                        image = $process.Path
                        summary = $summary
                    }
                }
            }
        }
        Start-Sleep -Milliseconds 500
    }
    throw "host $version did not become live at $baseUrl within ${timeoutSec}s"
}

function Assert-HealthyState([string]$version, [string]$journalPhase) {
    $active = Read-Active
    Assert-Equal $active.version $version 'active.version'
    $journal = Read-Journal
    if ($journalPhase) { Assert-Equal $journal.phase $journalPhase 'journal.phase' }
    $running = Wait-HostVersion $version 120
    return [pscustomobject]@{
        active = $active
        journal = $journal
        summary = $running.summary
        runningVersion = $running.version
        runningPid = $running.pid
    }
}

function Assert-ExtensionPositiveControl {
    $catalog = Get-Json '/lattice/api/extensions'
    $lusi = @($catalog.modules | Where-Object { $_.id -eq 'nai.lusi.engine' -and $_.version -eq '1.1.3' })
    Assert-True ($lusi.Count -eq 1) "expected exactly one nai.lusi.engine@1.1.3 catalog entry, got $($lusi.Count)"
    $entry = $lusi[0]
    Assert-True ([bool]$entry.loadable) "LUSI extension is not loadable: $($entry.error)"
    Assert-True ([bool]$entry.integrity.verified) 'LUSI extension integrity is not verified'
    Assert-True ([bool]$entry.publisher.verified) 'LUSI extension publisher is not verified'
    Assert-True (@($entry.manifest.capabilities) -contains 'telemetry.read') 'LUSI extension lacks telemetry.read'
    $asset = Get-Status '/lattice/extensions/nai.lusi.engine/1.1.3/index.html'
    Assert-Equal $asset.status 200 'LUSI index.html status'
    Assert-True ($asset.content -match 'LUSI ENGINE') 'LUSI index.html body does not identify the module'
    return $entry
}

# ── run ─────────────────────────────────────────────────────────────────────
Set-QualificationEnv
try {
    Write-Host "[qual] scratch: $ScratchRoot"
    Write-Host "[qual] app:     $AppExe"

    # 0. baseline status -----------------------------------------------------
    Reset-Baseline
    $status = Invoke-Request (New-Request 'status' @{}) 60000
    Assert-Equal $status.exitCode 0 'baseline status exit'
    Assert-Equal $status.report.active.version $RollbackVersion 'baseline active'
    Assert-True ($null -eq $status.report.hold) 'baseline must have no hold'
    Record 'baseline-status' $true $status.report

    # 1. clean forward activation -------------------------------------------
    Reset-Baseline
    $activation = Invoke-Request (New-Request 'activate' @{}) 240000
    Assert-Equal $activation.exitCode 0 'clean activation exit'
    $state = Assert-HealthyState '0.1.11' 'complete'
    $null = Wait-HostReady 60
    $policy = Get-Json '/lattice/api/interop/policy'
    Assert-Equal $policy.remoteApplicationsEnabled $false 'remoteApplicationsEnabled'
    Assert-True ($null -eq $policy.previewUrl) 'previewUrl must be null when restricted'
    $preview = Get-Status '/lattice/api/interop/preview?appId=AdapTable'
    Assert-Equal $preview.status 403 'restricted preview status'
    $dashboard = Get-Status '/lattice/'
    Assert-Equal $dashboard.status 200 'dashboard status'
    Assert-True ("$($dashboard.headers['Content-Security-Policy'])" -match "frame-src 'self'") 'dashboard CSP frame-src self'
    $extension = Assert-ExtensionPositiveControl
    Record 'clean-activation-0.1.11' $true ([ordered]@{
        active = $state.active.version
        journal = $state.journal.phase
        running = $state.runningVersion
        remoteApplicationsEnabled = $policy.remoteApplicationsEnabled
        previewStatus = $preview.status
        dashboardCsp = "$($dashboard.headers['Content-Security-Policy'])"
        extension = [ordered]@{
            id = $extension.id; version = $extension.version; loadable = $extension.loadable
            integrity = $extension.integrity.verified; publisher = $extension.publisher.verified
            capabilities = @($extension.manifest.capabilities)
        }
    })

    # 1b. child restart recovery (monitor respawns the worker) --------------
    $endpointBefore = Get-Content -LiteralPath (Join-Path $root 'v1\endpoint.json') -Raw | ConvertFrom-Json
    Stop-Process -Id $endpointBefore.pid -Force
    Start-Sleep -Seconds 1
    $summaryAfterRestart = Wait-HostReady 120
    $endpointAfter = Get-Content -LiteralPath (Join-Path $root 'v1\endpoint.json') -Raw | ConvertFrom-Json
    Assert-True ($endpointAfter.pid -ne $endpointBefore.pid) 'worker pid did not change after the forced child restart'
    Assert-Equal $summaryAfterRestart.version.host '0.1.11' 'restarted worker version'
    $catalogAfterRestart = Get-Json '/lattice/api/extensions'
    $lusiAfterRestart = @($catalogAfterRestart.modules | Where-Object { $_.id -eq 'nai.lusi.engine' -and $_.version -eq '1.1.3' })
    Assert-True ($lusiAfterRestart.Count -eq 1) 'extension registration duplicated after restart'
    Record 'child-restart-recovery' $true ([ordered]@{
        beforePid = $endpointBefore.pid
        afterPid = $endpointAfter.pid
        running = $summaryAfterRestart.version.host
        lusiCatalogEntries = $lusiAfterRestart.Count
    })

    # 2. interruption at staging --------------------------------------------
    Reset-Baseline
    $null = Invoke-RequestWithInterruption (New-Request 'activate' @{}) 'staging'
    Assert-Equal (Read-Active).version $RollbackVersion 'staging interruption left old active'
    Assert-Equal (Read-Journal).phase 'staging' 'staging interruption journal'
    $recovery = Invoke-Request (New-Request 'recover' @{}) 240000
    Assert-Equal $recovery.exitCode 0 'staging recovery exit'
    $state = Assert-HealthyState '0.1.11' 'complete'
    Record 'interrupt-staging-recovery' $true ([ordered]@{ active = $state.active.version; journal = $state.journal.phase; running = $state.runningVersion })

    # 3. interruption at rollback_captured (forward activation) --------------
    Reset-Baseline
    $null = Invoke-RequestWithInterruption (New-Request 'activate' @{}) 'rollback_captured'
    Assert-Equal (Read-Active).version $RollbackVersion 'rollback_captured interruption left old active'
    Assert-Equal (Read-Journal).phase 'rollback_captured' 'rollback_captured journal'
    $recovery = Invoke-Request (New-Request 'recover' @{}) 240000
    Assert-Equal $recovery.exitCode 0 'rollback_captured recovery exit'
    $state = Assert-HealthyState '0.1.11' 'complete'
    Record 'interrupt-rollback-captured-recovery' $true ([ordered]@{ active = $state.active.version; journal = $state.journal.phase; running = $state.runningVersion })

    # 4. interruption at active_promoted (after pointer, before journal) -----
    Reset-Baseline
    $null = Invoke-RequestWithInterruption (New-Request 'activate' @{}) 'active_promoted'
    Assert-Equal (Read-Active).version '0.1.11' 'active_promoted wrote the candidate'
    Assert-Equal (Read-Journal).phase 'active_promoted' 'active_promoted journal'
    $recovery = Invoke-Request (New-Request 'recover' @{}) 240000
    Assert-Equal $recovery.exitCode 0 'active_promoted recovery exit'
    $state = Assert-HealthyState '0.1.11' 'complete'
    Record 'interrupt-active-promoted-recovery' $true ([ordered]@{ active = $state.active.version; journal = $state.journal.phase; running = $state.runningVersion })

    # 5. interruption at active_written -------------------------------------
    Reset-Baseline
    $null = Invoke-RequestWithInterruption (New-Request 'activate' @{}) 'active_written'
    Assert-Equal (Read-Active).version '0.1.11' 'active_written wrote the candidate'
    Assert-Equal (Read-Journal).phase 'active_written' 'active_written journal'
    $recovery = Invoke-Request (New-Request 'recover' @{}) 240000
    Assert-Equal $recovery.exitCode 0 'active_written recovery exit'
    $state = Assert-HealthyState '0.1.11' 'complete'
    Record 'interrupt-active-written-recovery' $true ([ordered]@{ active = $state.active.version; journal = $state.journal.phase; running = $state.runningVersion })

    # 6. clean intentional rollback -----------------------------------------
    $beforeRollback = Get-Json '/lattice/api/summary'
    $rollback = Invoke-Request (New-Request 'rollback' @{ version = $RollbackVersion; sha256 = $RollbackSha256; reason = 'qualification intentional rollback' }) 240000
    Assert-Equal $rollback.exitCode 0 'rollback exit'
    $state = Assert-HealthyState $RollbackVersion 'rollback_complete'
    $hold = Read-Hold
    Assert-True ($null -ne $hold -and $hold.hold) 'rollback must leave a durable hold'
    Assert-Equal $hold.ceiling $RollbackVersion 'hold ceiling'
    Assert-Equal $hold.ceiling_sha256 $RollbackSha256 'hold ceiling sha256'
    $afterRollback = Get-Json '/lattice/api/summary'
    Record 'clean-rollback-0.1.8' $true ([ordered]@{
        active = $state.active.version
        journal = $state.journal.phase
        running = $state.runningVersion
        hold = $hold
        beforeHost = $beforeRollback.version.host
        afterHost = $afterRollback.version.host
    })

    # 7. no automatic reactivation -----------------------------------------
    $recovery1 = Invoke-Request (New-Request 'recover' @{}) 180000
    $recovery2 = Invoke-Request (New-Request 'recover' @{}) 180000
    $recovery3 = Invoke-Request (New-Request 'recover' @{}) 180000
    Assert-Equal $recovery1.exitCode 0 'recovery #1 exit'
    Assert-Equal $recovery2.exitCode 0 'recovery #2 exit'
    Assert-Equal $recovery3.exitCode 0 'recovery #3 exit'
    Assert-Equal (Read-Active).version $RollbackVersion 'no-reactivation active'
    $state = Assert-HealthyState $RollbackVersion 'rollback_complete'
    Assert-True ($state.runningVersion -eq $RollbackVersion) 'no-reactivation running version'
    Record 'no-automatic-reactivation' $true ([ordered]@{
        active = $state.active.version
        running = $state.runningVersion
        outcomes = @($recovery1.report.outcome, $recovery2.report.outcome, $recovery3.report.outcome)
    })

    # 8. interrupted rollback at rollback_captured --------------------------
    Reset-Baseline
    $null = Invoke-Request (New-Request 'activate' @{}) 240000
    $null = Invoke-RequestWithInterruption (New-Request 'rollback' @{ version = $RollbackVersion; sha256 = $RollbackSha256; reason = 'qualification interrupted rollback' }) 'rollback_captured'
    Assert-Equal (Read-Active).version '0.1.11' 'interrupted rollback kept old active'
    $hold = Read-Hold
    Assert-True ($null -ne $hold -and $hold.hold) 'interrupted rollback committed the hold before stopping'
    $recovery = Invoke-Request (New-Request 'recover' @{}) 240000
    Assert-Equal $recovery.exitCode 0 'interrupted rollback recovery exit'
    $state = Assert-HealthyState $RollbackVersion 'rollback_complete'
    Record 'interrupt-rollback-captured-recovery' $true ([ordered]@{ active = $state.active.version; journal = $state.journal.phase; running = $state.runningVersion })

    # 9. interrupted rollback after the pointer move ------------------------
    Reset-Baseline
    $null = Invoke-Request (New-Request 'activate' @{}) 240000
    $null = Invoke-RequestWithInterruption (New-Request 'rollback' @{ version = $RollbackVersion; sha256 = $RollbackSha256; reason = 'qualification interrupted rollback promotion' }) 'rollback_promoted'
    Assert-Equal (Read-Active).version $RollbackVersion 'rollback_promoted wrote the rollback target'
    Assert-Equal (Read-Journal).phase 'rollback_promoted' 'rollback_promoted journal'
    $recovery = Invoke-Request (New-Request 'recover' @{}) 240000
    Assert-Equal $recovery.exitCode 0 'rollback_promoted recovery exit'
    $state = Assert-HealthyState $RollbackVersion 'rollback_complete'
    Record 'interrupt-rollback-promoted-recovery' $true ([ordered]@{ active = $state.active.version; journal = $state.journal.phase; running = $state.runningVersion })

    # 10. candidate startup failure -> rollback -----------------------------
    Reset-Baseline
    # The host validates NAI_LATTICE_INSTANCE as [A-Za-z0-9_-]{1,24} and fails
    # closed. Use a deliberately invalid instance for this one launch so the
    # promoted candidate cannot start, then restore the valid instance.
    $savedInstance = $env:NAI_LATTICE_INSTANCE
    $env:NAI_LATTICE_INSTANCE = 'invalid-instance-name-way-too-long'
    try {
        $failed = Invoke-Request (New-Request 'activate' @{}) 240000
        Assert-True ($failed.exitCode -ne 0) 'activation with an invalid instance must fail'
        Assert-Equal (Read-Active).version '0.1.11' 'failed startup still promoted the candidate pointer'
        $failedJournal = Read-Journal
        Assert-True ($failedJournal.phase -in @('active_written', 'active_promoted')) "failed startup journal phase was $($failedJournal.phase)"
    } finally {
        $env:NAI_LATTICE_INSTANCE = $savedInstance
    }
    $rollbackAfterFailure = Invoke-Request (New-Request 'rollback' @{ version = $RollbackVersion; sha256 = $RollbackSha256; reason = 'qualification rollback after candidate startup failure' }) 240000
    Assert-Equal $rollbackAfterFailure.exitCode 0 'rollback after failed startup exit'
    $state = Assert-HealthyState $RollbackVersion 'rollback_complete'
    Record 'candidate-startup-failure-rollback' $true ([ordered]@{
        failedActivationExit = $failed.exitCode
        promotedPointer = '0.1.11'
        failedJournalPhase = $failedJournal.phase
        rollbackActive = $state.active.version
        rollbackRunning = $state.runningVersion
    })

    # 11. ledger preservation ----------------------------------------------
    $ledgerAfter = (Get-ChildItem -LiteralPath (Join-Path $root 'v1\ledger') -Recurse -File | Measure-Object Length -Sum)
    Assert-True ($ledgerAfter.Sum -ge $ledgerBefore.Sum) 'ledger bytes decreased during qualification'
    $summary = $null
    try { $summary = Wait-HostReady 15 } catch { }
    Record 'ledger-preserved' $true ([ordered]@{
        beforeBytes = $ledgerBefore.Sum
        afterBytes = $ledgerAfter.Sum
        beforeFiles = $ledgerBefore.Count
        afterFiles = $ledgerAfter.Count
        appliedSequence = $summary.storage.appliedSequence
        ledgerHighWater = $summary.storage.ledgerHighWater
    })

    # 12. explicit hold release -> forward activation ----------------------
    $release = Invoke-Request (New-Request 'release-hold' @{}) 240000
    Assert-Equal $release.exitCode 0 'release-hold exit'
    $activationAfterRelease = Invoke-Request (New-Request 'activate' @{}) 240000
    Assert-Equal $activationAfterRelease.exitCode 0 'forward activation after release exit'
    $state = Assert-HealthyState '0.1.11' 'complete'
    $holdAfterRelease = Read-Hold
    Assert-True ($null -eq $holdAfterRelease -or -not $holdAfterRelease.hold) 'hold must be cleared after release'
    Record 'release-hold-forward-activation' $true ([ordered]@{
        active = $state.active.version
        journal = $state.journal.phase
        running = $state.runningVersion
        hold = $holdAfterRelease
    })
}
catch {
    Record 'qualification-aborted' $false ([ordered]@{ error = $_.Exception.Message; stack = $_.ScriptStackTrace })
    $evidence.failures = 1
}
finally {
    if (-not $KeepHosts) { Stop-IsolatedHost }
    Restore-Env
    $evidence.finishedAt = [DateTime]::UtcNow.ToString('o')
    $failed = @($evidence.scenarios | Where-Object { -not $_.ok }).Count
    $evidence.failures = $failed
    Write-JsonFile (Join-Path $ScratchRoot 'evidence.json') $evidence
    Write-Host ("[qual] evidence -> {0} (failures={1})" -f (Join-Path $ScratchRoot 'evidence.json'), $failed)
    if ($failed -gt 0) { exit 2 }
}



