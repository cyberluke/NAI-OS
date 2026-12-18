# Copyright (c) NAI OS
# Licensed under the MIT License.
#
# capture-etw-startup.ps1  — one-time ELEVATED kernel ETW capture of NAI OS (re)start
#
# WHY: kernel ETW (`wpr`/`xperf`) requires elevation; the interactive shell is not
# elevated even under an admin user. This runs the capture THROUGH gsudo so we can
# measure context-switch/disk/CPU/IO during a fresh NAI OS boot.
#
# Usage (elevates via gsudo automatically):
#   pwsh scripts/capture-etw-startup.ps1  [-StopOnly] [-EtwMs 20] [-OutDir <dir>]
#
# Behavior:
#   - Stop any prior NAI-OS instance so we capture a CLEAN boot.
#   - Start a kernel + process ETW trace elevated (gsudo wpr -start).
#   - Launch NAI-OS, let it boot `EtwMs` ms, then stop NAI-OS + save the ETL.
#   - Leaves the .etl in OutDir for xperf/WPA analysis.

param(
    [int]$EtwMs = 20000,
    [string]$OutDir = "target/perf",
    [switch]$StopOnly
)

$ErrorActionPreference = "Stop"
$repo = Split-Path -Parent $PSScriptRoot
Set-Location $repo
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

# --- elevation: is this already elevated? ---
$id = [Security.Principal.WindowsIdentity]::GetCurrent()
$p = New-Object Security.Principal.WindowsPrincipal($id)
$isAdmin = $p.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)

function Start-ElevatedTrace { param($etlPrefix)
  $xperf = "C:\Program Files (x86)\Windows Kits\10\Windows Performance Toolkit\xperf.exe"
  if (-not (Test-Path $xperf)) { throw "xperf not found at $xperf" }
  if ($isAdmin) {
    & $xperf -on "PROC_THREAD+CSWITCH+DISK_IO+PROFILE+MEMORY+FILE_IO" -stackwalk Profile 2>&1
  } else {
    # gsudo: pass xperf as an explicit argv (no shell string) so flags survive.
    $argv = @($xperf, "-on", "PROC_THREAD+CSWITCH+DISK_IO+PROFILE+MEMORY+FILE_IO", "-stackwalk", "Profile")
    gsudo --% 2>&1 | Out-Null
    # fallback: elevate via a transient runner to avoid UAC-per-call wrapper drift
    $runner = Join-Path $env:TEMP "__nai_start_trace.ps1"
    "& '$xperf' -on `"PROC_THREAD+CSWITCH+DISK_IO+PROFILE+MEMORY+FILE_IO`" -stackwalk Profile" | Set-Content $runner -Encoding UTF8
    gsudo powershell -NoProfile -ExecutionPolicy Bypass -File $runner 2>&1
  }
  if ($LASTEXITCODE -ne 0) { throw "xperf -on failed (exit $LASTEXITCODE)" }
}

function Stop-ElevatedTrace { param($etlPath)
  $xperf = "C:\Program Files (x86)\Windows Kits\10\Windows Performance Toolkit\xperf.exe"
  if ($isAdmin) {
    & $xperf -stop -d $etlPath 2>&1
  } else {
    $runner = Join-Path $env:TEMP "__nai_stop_trace.ps1"
    "& '$xperf' -stop -d '$etlPath'" | Set-Content $runner -Encoding UTF8
    gsudo powershell -NoProfile -ExecutionPolicy Bypass -File $runner 2>&1
  }
  if ($LASTEXITCODE -ne 0) { Write-Warning "xperf -stop exit $LASTEXITCODE" }
}

# --- stop prior NAI-OS for a clean boot ---
Stop-Process -Name "NAI-OS" -Force -ErrorAction SilentlyContinue
Start-Sleep -Seconds 2

# Only stop an existing trace (used to finalize a run without relaunching).
if ($StopOnly) {
  $etlPath = Join-Path $OutDir "naios-boot.etl"
  Write-Output "stopping elevated trace -> $etlPath"
  Stop-ElevatedTrace $etlPath
  exit 0
}

# --- start the elevated trace ---
Write-Output "starting elevated kernel trace (gsudo) at $(Get-Date -Format HH:mm:ss)"
Start-ElevatedTrace

# --- launch NAI-OS ---
$app = Get-AppxPackage -Name "NAI.NAIOS" | Select-Object -First 1
if (-not $app) { Remove-Item "HKLM:..." -ErrorAction SilentlyContinue; throw "NAI.NAIOS not installed" }
$exe = Join-Path $app.InstallLocation "NAI-OS.exe"
Start-Process -FilePath $exe
Write-Output "NAI-OS launched (pid captured), tracing for $EtwMs ms..."

Start-Sleep -Milliseconds $EtwMs

# --- stop the trace (elevated) ---
$etlPath = Join-Path $OutDir "naios-boot.etl"
Write-Output "stopping elevated trace"
Stop-ElevatedTrace $etlPath
if (Test-Path $etlPath) {
  Write-Output "ETL saved: $etlPath ($([math]::Round((Get-Item $etlPath).Length/1MB,1)) MB)"
} else {
  Write-Warning "ETL not produced"
}