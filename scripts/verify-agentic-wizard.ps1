# Copyright (c) NAI OS
# Licensed under the MIT License.
#
# E2E wizard test: drives the NAI Agentic Apps Enhancer pipeline through the
# real NAI OS process (real manifest, real prefs, real installed app) using
# the CLI surface added for the wizard steps:
#
#   agentic-discover -> agentic-inspect -> agentic-check-update
#     -> agentic-reconcile -> agentic-probe -> agentic-handoff
#     -> agentic-instance
#
# Usage:
#   pwsh ./scripts/verify-agentic-wizard.ps1            # FreeCAD (or -AppId)
#   pwsh ./scripts/verify-agentic-wizard.ps1 -SkipReconcile
#
# Exit code 0 = the wizard chain completed with the expected terminal state;
# the step artifacts land in scripts/.wizard-e2e/ for inspection.

param(
    [string]$AppId = "freecad",
    [switch]$SkipReconcile,
    [switch]$KeepRunning
)

$ErrorActionPreference = "Stop"
$repo = Split-Path -Parent $PSScriptRoot
$cli = Join-Path $repo "target/release/nai-os-cli.exe"
$nai = Join-Path $repo "target/release/NAI-OS.exe"
$out = Join-Path $PSScriptRoot ".wizard-e2e"
New-Item -ItemType Directory -Force -Path $out | Out-Null

if (-not (Test-Path $cli) -or -not (Test-Path $nai)) {
    Write-Error "release binaries missing — run the release build first"
}

function Invoke-Nai([string[]]$ArgsList) {
    $json = & $cli --json nai @ArgsList 2>&1
    if ($LASTEXITCODE -ne 0) {
        throw "nai $($ArgsList -join ' ') failed: $($json -join ' ')"
    }
    return ($json -join "`n") | ConvertFrom-Json
}

# ---- 0. ensure the instance is up ----
$started = $false
if (-not (Get-Process -Name "NAI-OS" -ErrorAction SilentlyContinue)) {
    Write-Host "starting NAI OS..."
    Start-Process -FilePath $nai
    $started = $true
}
$ready = $false
for ($i = 0; $i -lt 60; $i++) {
    Start-Sleep -Seconds 2
    try {
        $null = Invoke-Nai @("apps")
        $ready = $true
        break
    } catch {
        # instance not accepting commands yet
    }
}
if (-not $ready) {
    throw "NAI OS instance did not come up on the IPC pipe within 120s"
}
Write-Host "instance ready"

$results = [ordered]@{}

# ---- 1. DISCOVER ----
Write-Host "== discover $AppId =="
$discover = Invoke-Nai @("agentic-discover", $AppId)
$results.discover = $discover
$valid = @($discover.candidates | Where-Object { $_.valid })
if ($valid.Count -eq 0) {
    throw "discover found no valid install for $AppId (candidates: $($discover.candidates.Count))"
}
$root = $valid[0].path
Write-Host "install root: $root"

# ---- 2. INSPECT ----
Write-Host "== inspect $AppId =="
$inspect = Invoke-Nai @("agentic-inspect", $AppId, $root)
$results.inspect = $inspect
if (-not $inspect.version -and -not $inspect.instance.installation.path) {
    throw "inspect returned no version/path"
}
Write-Host "version: $($inspect.version)"

# ---- 3. CHECK UPDATE ----
Write-Host "== check-update $AppId =="
$update = Invoke-Nai @("agentic-check-update", $AppId)
$results.checkUpdate = $update
if (-not $update.strategy) {
    throw "check-update returned no strategy"
}
Write-Host "strategy: $($update.strategy) state: $($update.state) available: $($update.updateAvailable)"

# ---- 4. RECONCILE (agentize) ----
if (-not $SkipReconcile) {
    Write-Host "== reconcile $AppId =="
    # The strategy ladder (managed uv bootstrap, source checkouts) legitimately
    # runs for minutes, so the CLI invocation must not block the harness on the
    # IPC read timeout: run it detached and poll the instance record instead.
    $reconcileOut = Join-Path $out "reconcile-$AppId.out.json"
    $reconcileErr = Join-Path $out "reconcile-$AppId.err.log"
    $before = $null
    try { $before = Invoke-Nai @("agentic-instance", $AppId) } catch {}
    $beforeStamp = "$($before.agentization.lastReconciledAt)"
    $quotedRoot = "`"$root`""
    $reconcileProc = Start-Process -FilePath $cli -ArgumentList @("--json", "nai", "agentic-reconcile", $AppId, $quotedRoot) `
        -RedirectStandardOutput $reconcileOut -RedirectStandardError $reconcileErr -PassThru -WindowStyle Hidden
    $reconcile = $null
    $status = "unknown"
    $deadline = (Get-Date).AddMinutes(20)
    while ((Get-Date) -lt $deadline) {
        Start-Sleep -Seconds 15
        try {
            $probeInst = Invoke-Nai @("agentic-instance", $AppId)
            $status = "$($probeInst.agentization.status)"
            $stamp = "$($probeInst.agentization.lastReconciledAt)"
            # terminal status AND a fresh reconcile stamp (the app keeps
            # reconciling even if the CLI hit its IPC read timeout)
            if (($status -match "ready|error|partial|ok") -and $stamp -ne "" -and $stamp -ne $beforeStamp) {
                $reconcile = $probeInst
                break
            }
        } catch {
            # instance not written yet — keep waiting
        }
    }
    if (-not $reconcile) {
        # The CLI process usually exits on its IPC read timeout before the
        # ladder finishes; the polled instance record is the source of truth.
        # Only fall back to the CLI stdout when the poll found nothing.
        if (Test-Path $reconcileOut) {
            try {
                $parsed = Get-Content $reconcileOut -Raw | ConvertFrom-Json
                if ($parsed) { $reconcile = $parsed }
            } catch {}
        }
    }
    if (-not $reconcile) {
        $errText = if (Test-Path $reconcileErr) { Get-Content $reconcileErr -Raw } else { "" }
        throw "reconcile produced no result (poll status: $status) — $errText"
    }
    $results.reconcile = $reconcile
    $rec = if ($reconcile.agentization) { $reconcile.agentization } else { $reconcile }
    Write-Host "status: $($rec.status) steps: $($rec.steps.Count) errors: $($rec.errors.Count)"
    $rec.steps | ForEach-Object { Write-Host ("  {0,-30} {1} — {2}" -f $_.id, $_.state, $_.detail) }
} else {
    Write-Host "== reconcile skipped (-SkipReconcile) =="
}

# ---- 5. PROBE ----
Write-Host "== probe $AppId =="
$probe = Invoke-Nai @("agentic-probe", $AppId)
$results.probe = $probe
Write-Host "api: $($probe.probes.api) skills: $($probe.probes.skills)"

# ---- 6. HANDOFF ----
Write-Host "== handoff $AppId =="
$handoff = Invoke-Nai @("agentic-handoff", $AppId)
$results.handoff = $handoff
if (-not $handoff.hash -or -not $handoff.markdown) {
    throw "handoff returned no hash/markdown"
}
foreach ($p in @($handoff.paths.json, $handoff.paths.markdown)) {
    if (-not (Test-Path $p)) {
        throw "handoff artifact missing on disk: $p"
    }
    Write-Host "artifact: $p"
}
Write-Host "hash: $($handoff.hash)"

# ---- 7. INSTANCE RECORD ----
Write-Host "== instance $AppId =="
$instance = Invoke-Nai @("agentic-instance", $AppId)
$results.instance = $instance
if (-not $instance.installation.path) {
    throw "instance record lost the installation path"
}
if (-not $instance.handoff.hash) {
    throw "instance record lost the handoff hash"
}
Write-Host "agentization: $($instance.agentization.status) handoff: $($instance.handoff.hash.Substring(0, [Math]::Min(10, $instance.handoff.hash.Length)))"

$results | ConvertTo-Json -Depth 12 | Set-Content -Path (Join-Path $out "$AppId.json") -Encoding utf8
Write-Host ""
Write-Host "E2E WIZARD PASSED ($AppId) — artifacts in scripts/.wizard-e2e/$AppId.json"

if (-not $KeepRunning) {
    Write-Host "stopping NAI OS (started by this script)"
    Stop-Process -Name "nai-os-service" -Force -ErrorAction SilentlyContinue
    Start-Sleep -Seconds 1
    Stop-Process -Name "NAI-OS" -Force -ErrorAction SilentlyContinue
}