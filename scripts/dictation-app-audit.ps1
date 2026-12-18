# Read-only dictation target audit.
#
# While you focus each app and click into a text field, this polls the running
# NAI OS focus journal (`nai dictation-target`) and records what the backend
# actually sees: process, window class, isWeb, caret, UIA text/password verdict,
# pin provenance and hwnd. It NEVER types, pastes or moves focus.
#
# Use it before changing the universal insertion strategy: it tells us which
# apps are captured correctly and which UIA verdicts are trustworthy.
#
#   pwsh -File scripts/dictation-app-audit.ps1 -DurationSec 600
#
# Then focus Notepad++, a browser input, Word, LibreOffice, a WinUI3 app, an
# Electron chat/PWA, a terminal, Explorer search, etc. Hold each for ~3 s with
# the caret inside the text control. Results: %TEMP%\nai-dictation-app-audit.jsonl
param(
    [string]$Cli = '',
    [int]$DurationSec = 600,
    [int]$IntervalMs = 1000,
    [string]$OutFile = ''
)

$ErrorActionPreference = 'Stop'

function Resolve-Cli([string]$explicit) {
    if ($explicit) {
        if (-not (Test-Path -LiteralPath $explicit)) { throw "CLI not found: $explicit" }
        return $explicit
    }
    $proc = Get-Process -Name 'NAI-OS' -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($proc -and $proc.Path) {
        $candidate = Join-Path (Split-Path -Parent $proc.Path) 'nai-os-cli.exe'
        if (Test-Path -LiteralPath $candidate) { return $candidate }
    }
    $candidate = Get-ChildItem "$env:ProgramFiles\WindowsApps" -Filter 'NAI.NAIOS_*\nai-os-cli.exe' -ErrorAction SilentlyContinue |
        Sort-Object FullName -Descending |
        Select-Object -First 1
    if ($candidate) { return $candidate.FullName }
    throw 'nai-os-cli.exe not found. Start NAI OS or pass -Cli <path>.'
}

$Cli = Resolve-Cli $Cli
if (-not $OutFile) { $OutFile = Join-Path $env:TEMP 'nai-dictation-app-audit.jsonl' }
Remove-Item -LiteralPath $OutFile -ErrorAction SilentlyContinue

Write-Host "NAI OS CLI : $Cli"
Write-Host "Audit file : $OutFile"
Write-Host 'Focus each app, click into a text field, hold ~3 s. Ctrl+C stops early.'
Write-Host ''

$deadline = (Get-Date).AddSeconds($DurationSec)
$seen = @{}
$lastLine = ''
$probe = $null
while ((Get-Date) -lt $deadline) {
    try {
        $raw = & $Cli --json nai dictation-target 2>$null
        $probe = if ($raw) { $raw | ConvertFrom-Json } else { $null }
    } catch {
        # A transient CLI/pipe failure is not a target change; keep polling.
        $probe = $null
    }

    if ($probe -and $probe.hwnd) {
        $key = [string]$probe.hwnd
        $sig = '{0}|{1}|{2}|{3}|{4}|{5}|{6}' -f `
            $probe.process, $probe.class, $probe.title,
            $probe.isWeb, $probe.caret, $probe.textCapable, $probe.isPassword
        if ($seen[$key] -ne $sig) {
            $seen[$key] = $sig
            $record = [ordered]@{
                observedAt  = (Get-Date).ToString('o')
                hwnd        = $probe.hwnd
                pid         = $probe.pid
                process     = $probe.process
                class       = $probe.class
                title       = $probe.title
                isWeb       = $probe.isWeb
                caret       = $probe.caret
                textCapable = $probe.textCapable
                isPassword  = $probe.isPassword
                pinned      = $probe.pinned
                ageMs       = $probe.ageMs
            }
            ($record | ConvertTo-Json -Compress) | Add-Content -LiteralPath $OutFile -Encoding utf8
            $line = '{0} | {1} | {2} | web={3} caret={4} text={5} pwd={6} hwnd={7}' -f `
                $probe.process, $probe.class, $probe.title,
                $probe.isWeb, $probe.caret, $probe.textCapable, $probe.isPassword, $probe.hwnd
            if ($line -ne $lastLine) {
                Write-Host $line
                $lastLine = $line
            }
        }
    }

    Start-Sleep -Milliseconds $IntervalMs
}

Write-Host ''
Write-Host ("Audit complete. Distinct targets: {0}" -f $seen.Count)
Write-Host ("File: {0}" -f $OutFile)
