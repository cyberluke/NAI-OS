# cleanup-lattice.ps1 — compatibility wrapper for the Lattice-owned lifecycle.
#
# The lifecycle (retention, purge, backup/restore, cooperative host stop/start,
# audit) is owned by NAI-Lattice, not by NAI OS:
#
#   nai-lattice-cli maintenance ...
#   policy: NAI-Lattice/docs/MAINTENANCE.md
#
# This wrapper keeps the historical -Action surface for existing operator
# habits. It never re-implements deletion logic and never removes the shared
# runtime (`active.json` / `runtime\`), which belongs to the product runtime
# contract (NAI-Lattice/docs/PRODUCT_BUNDLING.md).
#
#   -Action Report       -> maintenance status
#   -Action Prune        -> maintenance prune --yes --stop   (bounded retention)
#   -Action PurgeData    -> maintenance purge --scope all --yes --stop
#                           (whole v1 data root; backup by default; host restarts)
#   -Action PurgeLegacy  -> maintenance purge --scope legacy --yes
#   -Action PurgeAll     -> same as PurgeData; the shared runtime is retained
#                           (use the product uninstaller for a packaged host)
#
# Destructive actions require -Force; without it the command prints its dry-run
# plan. The shared runtime is never deleted here.
param(
    [ValidateSet('Report', 'Prune', 'PurgeData', 'PurgeLegacy', 'PurgeAll')]
    [string]$Action = 'Report',
    [switch]$Force,
    [string]$CliPath = ''
)

$ErrorActionPreference = 'Stop'

function Resolve-LatticeCli {
    if ($CliPath) {
        if (-not (Test-Path -LiteralPath $CliPath)) { throw "CLI not found: $CliPath" }
        return (Resolve-Path -LiteralPath $CliPath).Path
    }
    $candidates = @()
    if ($env:NAI_LATTICE_CLI) { $candidates += $env:NAI_LATTICE_CLI }
    $latticeRoot = if ($env:NAI_LATTICE_SRC) { $env:NAI_LATTICE_SRC } else { Join-Path (Split-Path -Parent (Split-Path -Parent $PSScriptRoot)) 'NAI-Lattice' }
    $candidates += @(
        (Join-Path $latticeRoot 'target\x86_64-pc-windows-msvc\release\nai-lattice-cli.exe'),
        (Join-Path $latticeRoot 'target\release\nai-lattice-cli.exe'),
        (Join-Path $latticeRoot 'target\debug\nai-lattice-cli.exe'),
        (Join-Path $env:LOCALAPPDATA 'NAI\Lattice\tools\nai-lattice-cli.exe')
    )
    foreach ($candidate in $candidates) {
        if ($candidate -and (Test-Path -LiteralPath $candidate)) { return (Resolve-Path -LiteralPath $candidate).Path }
    }
    $resolved = Get-Command 'nai-lattice-cli' -ErrorAction SilentlyContinue
    if ($resolved) { return $resolved.Source }
    throw ('nai-lattice-cli.exe not found. Build it with ' +
        '`cargo build --release -p nai-lattice-cli` in the NAI-Lattice repo, ' +
        'set NAI_LATTICE_CLI, or pass -CliPath.')
}

$cli = Resolve-LatticeCli
$apply = [bool]$Force

$arguments = switch ($Action) {
    'Report'      { @('maintenance', 'status') }
    'Prune'       { if ($apply) { @('maintenance', 'prune', '--yes', '--stop') } else { @('maintenance', 'prune', '--dry-run') } }
    'PurgeData'   { if ($apply) { @('maintenance', 'purge', '--scope', 'all', '--yes', '--stop') } else { @('maintenance', 'purge', '--scope', 'all', '--dry-run') } }
    'PurgeLegacy' { if ($apply) { @('maintenance', 'purge', '--scope', 'legacy', '--yes') } else { @('maintenance', 'purge', '--scope', 'legacy', '--dry-run') } }
    'PurgeAll'    { if ($apply) { @('maintenance', 'purge', '--scope', 'all', '--yes', '--stop') } else { @('maintenance', 'purge', '--scope', 'all', '--dry-run') } }
}

if (-not $apply -and $Action -ne 'Report') {
    Write-Host "[lattice-maintenance] dry run (add -Force to apply):" -ForegroundColor Yellow
}
if ($Action -eq 'PurgeAll') {
    Write-Host "[lattice-maintenance] note: the shared runtime (active.json/runtime) is retained by contract." -ForegroundColor DarkGray
}

& $cli @arguments
exit $LASTEXITCODE
