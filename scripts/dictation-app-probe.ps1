# One-app dictation paste probe (interactive, writes a marker into the target).
#
# This exercises the SAME native insertion path a finished voice take uses:
# it reads the currently journaled external target, then delivers a harmless
# marker string with the configured paste path and optional Enter.
#
#   pwsh -File scripts/dictation-app-probe.ps1
#
# Before pressing Enter: focus the app, put the caret inside a disposable text
# field, and make sure the printed target belongs to that app. Use a scratch
# document/tab — the probe WILL type into whatever app/target is foreground.
#
# The script prints the target identity and the full delivery receipt. If the
# text does not appear in the app, report the app name + the printed target.
param(
    [string]$Cli = '',
    [string]$Text = 'NAI_DICTATION_PROBE',
    [ValidateSet('never', 'smart', 'always')]
    [string]$SubmitMode = 'never',
    [switch]$Yes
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
$target = (& $Cli --json nai dictation-target 2>$null) | ConvertFrom-Json
if (-not $target) {
    throw 'No dictation target. Focus the app + put the caret in a text field, then rerun.'
}

Write-Host ''
Write-Host 'Target the backend will paste into:'
Write-Host ('  process={0}  class={1}' -f $target.process, $target.class)
Write-Host ('  title="{0}"' -f $target.title)
Write-Host ('  web={0} caret={1} textCapable={2} password={3} pinned={4} hwnd={5}' -f `
        $target.isWeb, $target.caret, $target.textCapable, $target.isPassword, $target.pinned, $target.hwnd)
Write-Host ''
Write-Host 'Use a disposable text field. The probe will type:'
Write-Host ('  "{0}"  (submit={1})' -f $Text, $SubmitMode)
Write-Host ''

if (-not $Yes) {
    Read-Host 'Focus that app with the caret in the text field, then press Enter to paste (or Ctrl+C to abort)' | Out-Null
}

$receipt = (& $Cli --json nai dictation-deliver $Text --submit-mode $SubmitMode 2>$null) | ConvertFrom-Json
Write-Host ''
Write-Host ('deliver status={0} ok={1} reason={2} strategy={3} restore={4} submit={5}' -f `
        $receipt.status, $receipt.ok, $receipt.reason, $receipt.strategy, $receipt.restore, $receipt.submit)
if ($receipt.target) {
    Write-Host ('receipt target process={0} class={1} hwnd={2}' -f `
            $receipt.target.process, $receipt.target.class, $receipt.target.hwnd)
}
Write-Host ''
Write-Host 'Now check the app: did the marker text appear exactly once, at the caret?'
Write-Host 'Report: app name + whether it landed + the target line above.'
