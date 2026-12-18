# Copyright (c) NAI OS
# Licensed under the MIT License.
#
# elevated-trace.ps1  — run a kernel ETW command ELEVATED via gsudo.
#
# Kernel tracing (xperf/wpr) requires elevation; the interactive shell often is
# NOT elevated even under an admin account. gsudo elevates a single command
# (one UAC prompt). This wraps xperf -on/-stop so flags survive the elevation
# boundary as explicit argv (no fragile shell-string quoting).
#
# Usage:
#   pwsh scripts/elevated-trace.ps1 -Action start [-Etl <final path>]
#   pwsh scripts/elevated-trace.ps1 -Action stop  -Etl <final .etl path>
param(
    [ValidateSet("start", "stop")]
    [string]$Action,
    [string]$Etl = ""
)

$ErrorActionPreference = "Stop"
$xperf = "C:\Program Files (x86)\Windows Kits\10\Windows Performance Toolkit\xperf.exe"
if (-not (Test-Path $xperf)) { throw "xperf not found at: $xperf" }

$id = [Security.Principal.WindowsIdentity]::GetCurrent()
$pr = New-Object Security.Principal.WindowsPrincipal($id)
$isAdmin = $pr.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)

# The command argv we must run elevated. `Start-Process -Verb RunAs` with
# explicit arg list is the most reliable elevation boundary on Windows; gsudo is
# the fallback when the PowerShell host isn't a GUI/full profile.
$psCmd = Join-Path $PSScriptRoot "elevated-trace.ps1"  # this file
if ($Action -eq "start") {
    $script = "& '$xperf' -on `"PROC_THREAD+CSWITCH+DISK_IO+PROFILE+MEMORY+FILE_IO`" -stackwalk Profile"
} else {
    if (-not $Etl) { throw "stop requires -Etl <path>" }
    $script = "& '$xperf' -stop -d '$Etl'"
}

if ($isAdmin) {
    # Already elevated in this shell.
    Invoke-Expression $script
    exit $LASTEXITCODE
}

if (Get-Command gsudo -ErrorAction SilentlyContinue) {
    $runner = Join-Path $PSScriptRoot "_elevated_runner.ps1"
    Set-Content -Path $runner -Value $script -Encoding UTF8
    try {
        gsudo powershell -NoProfile -ExecutionPolicy Bypass -File $runner 2>&1
        $code = $LASTEXITCODE
    } finally {
        Remove-Item $runner -Force -ErrorAction SilentlyContinue
    }
    exit $code
}

# Last resort: UAC elevation via scheduled task trick requires admin session; fail
# loudly instead of silently tracing nothing.
Write-Error "gsudo not available and not elevated; install gsudo or run elevated."
exit 2