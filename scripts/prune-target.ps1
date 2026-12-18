# Copyright (c) NAI OS / NANOTRIK.AI
# Licensed under the MIT License.
#
# prune-target.ps1 — enforce the "preserve only one single latest build" policy
# on the Cargo target tree so `target/` can never balloon to 100 GB+.
#
# WHY:
#   Every full MSIX delivery drops a ~5.6 GB installer into
#   `target/<triple>/release/bundle/msix/` and NEVER removes the previous ones.
#   Across 8+ version bumps that alone is 45 GB, and stale `build-<ver>.log`
#   files accumulate on top. The green ci/agent "manual `cargo build`" path has
#   the same hole (bundle.msix.ts writes without pruning).
#
#   The OPPOSITE of the runaway is the incremental cache: `target/.../release/
#   build/` and `.../incremental/` are WHAT make incremental builds fast. We
#   MUST keep those (deleting them would force a 30+ min LTO cold link and
#   break the incremental-build doctrine). This script prunes only the
#   independently-recreatable, strictly monotonically-growing deliverables:
#     - old `.msix` installers (+ their `.files.json` receipts) in every
#       `bundle/msix` dir — keep only the newest per target root / arch;
#     - stale `build-*.log` files at the target root — keep only the newest.
#
#   The single entrypoint also accepts explicit `-TargetRoot` so agents can
#   point it at the active carriage root (`target/x86_64-pc-windows-msvc`)
#   without touching whichever inactive roots exist.
#
# USAGE (idempotent, safe to run any time, never blocks delivery):
#   pwsh ./scripts/prune-target.ps1                       # default: repo target/
#   pwsh ./scripts/prune-target.ps1 -TargetRoot target/x86_64-pc-windows-msvc
#   npm run build:prune                                    # convenience wrapper
#
# EXIT: 0 always (pruning is best-effort cleanup, never fails a build).

[CmdletBinding()]
param(
    # Target root to prune. Defaults to the repo `target/` (the parent of the
    # active `x86_64-pc-windows-msvc/` triple root). Pass the explicit triple
    # root (`target/x86_64-pc-windows-msvc`) to scope pruning to the active
    # delivery root only.
    [string]$TargetRoot,
    # Print a per-removal summary (default $true in an interactive shell).
    [switch]$Quiet,
    # Report what WOULD be removed without removing anything (dry-run).
    [switch]$DryRun
)

$ErrorActionPreference = "Stop"
$repo = Split-Path -Parent $PSScriptRoot

if (-not $TargetRoot) {
    $TargetRoot = Join-Path $repo "target"
}
if (-not (Test-Path -LiteralPath $TargetRoot -PathType Container)) {
    Write-Host "prune-target: no target tree at $TargetRoot - nothing to prune." -ForegroundColor DarkGray
    exit 0
}
$root = (Resolve-Path $TargetRoot).Path

function Write-Removed([string]$kind, [string]$path) {
    if (-not $Quiet) {
        Write-Host "  prune: removed $kind $path" -ForegroundColor DarkGray
    }
}
function Write-Score([string]$msg) {
    if (-not $Quiet) { Write-Host "  prune: $msg" -ForegroundColor DarkGreen }
}

$removedMb = [long]0
$removedFiles = [long]0
$kept = @()

# ---- (1) prune every bundle/msix dir to its newest .msix only ---------------
# Search the whole target root so inactive roots (debug, bare host, other
# triples) are also held to the one-latest rule without extra agent work.
$msixDirs = Get-ChildItem -LiteralPath $root -Directory -Recurse -ErrorAction SilentlyContinue |
    Where-Object { $_.Name -eq "msix" -and (Split-Path -Leaf $_.FullName) -eq "msix" } |
    ForEach-Object { if (Get-ChildItem -LiteralPath $_.FullName -Filter "*.msix" -File -ErrorAction SilentlyContinue) { $_ } }

foreach ($dir in $msixDirs) {
    # Only real packages count. A concurrent MakeAppx/AV/installer can leave a
    # zero-byte 8.3 alias (`~1I.OS_...msix`) whose mtime is newer than the real
    # package; keeping it deleted the freshly signed MSIX and left a 0-byte
    # "newest" file. Ignore aliases/empty files and clear the junk.
    Get-ChildItem -LiteralPath $dir.FullName -Filter "~*.msix" -File -Force -ErrorAction SilentlyContinue |
        Remove-Item -Force -ErrorAction SilentlyContinue
    $msixFiles = Get-ChildItem -LiteralPath $dir.FullName -Filter "*.msix" -File |
        Where-Object { $_.Length -gt 0 -and $_.Name -notlike "~*" } |
        Sort-Object LastWriteTime -Descending
    if ($msixFiles.Count -le 1) { continue }

    $newest = $msixFiles[0]
    $kept += $newest.Name
    foreach ($old in $msixFiles[1..($msixFiles.Count - 1)]) {
        # companion receipt (`.msix.files.json`) left by the same build
        $receipt = $old.FullName + ".files.json"
        $removedFiles += 1
        $removedMb += [long]([math]::Ceiling($old.Length / 1MB))
        if ($DryRun) {
            Write-Removed "(dry) msix" $old.FullName
        } else {
            Remove-Item -LiteralPath $old.FullName -Force
            Write-Removed "msix" $old.FullName
        }
        if (Test-Path -LiteralPath $receipt) {
            $removedFiles += 1
            if ($DryRun) {
                Write-Removed "(dry) msix receipt" $receipt
            } else {
                Remove-Item -LiteralPath $receipt -Force
                Write-Removed "msix receipt" $receipt
            }
        }
    }
    Write-Score "bundle\msix ($($dir.FullName.Replace($root, '.'))): kept newest '$($newest.Name)'"
}

# ---- (2) prune stale build-*.log at the target root (keep newest) -----------
$logs = Get-ChildItem -LiteralPath $root -Filter "build-*.log" -File -ErrorAction SilentlyContinue |
    Sort-Object LastWriteTime -Descending
if ($logs.Count -gt 1) {
    $newestLog = $logs[0]
    $kept += $newestLog.Name
    foreach ($old in $logs[1..($logs.Count - 1)]) {
        $removedFiles += 1
        $removedMb += [long]([math]::Ceiling($old.Length / 1MB))
        if ($DryRun) {
            Write-Removed "(dry) log" $old.FullName
        } else {
            Remove-Item -LiteralPath $old.FullName -Force
            Write-Removed "log" $old.FullName
        }
    }
    Write-Score "build logs: kept newest '$($newestLog.Name)'"
}

# ---- report ----------------------------------------------------------------
$verb = if ($DryRun) { "would remove" } else { "removed" }
if ($removedFiles -gt 0) {
    Write-Host "prune-target: $verb $removedFiles file(s), ~$removedMb MB (kept: $($kept -join ', '))" -ForegroundColor Green
} else {
    Write-Score "target already at the single-latest-build state (nothing to $verb)."
}
exit 0