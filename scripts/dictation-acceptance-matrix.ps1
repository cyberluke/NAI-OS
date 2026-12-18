# Interactive external-dictation acceptance matrix.
#
# Run ONLY after the release agent deploys the build that contains the i18n +
# confirmed/unverified dictation changes (2.8.190 or newer). This script never
# builds, deploys, or changes the app. It reads the focus-journal target, leases
# it through the product CLI, delivers a harmless unique marker, and records the
# user-observed result + the native receipt status per app.
#
# Key rule: `dispatched_unverified` is NOT success. The flyout must keep the
# transcript recoverable and must not retry, auto-submit, or silently move it
# into the composer. A case passes if the marker landed exactly once AND the
# status is delivered or dispatched_unverified; negatives must be blocked.
#
#   pwsh -File scripts/dictation-acceptance-matrix.ps1
#
# Use disposable documents/fields. Browser tests use the generated local HTML
# page; never dictate into real credentials. The final Msty Studio step uses the
# real flyout voice action with the COMBO Aion Xiao HA Voice configuration.
param(
    [string]$Cli = '',
    [string]$MinVersion = '2.8.190',
    [string]$OutFile = '',
    [switch]$MstyOnly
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

function Invoke-NaiJson([string]$cli, [string[]]$arguments) {
    try {
        $raw = & $cli @arguments 2>$null
        if (-not $raw) { return $null }
        return ($raw | ConvertFrom-Json)
    } catch {
        return $null
    }
}

$Cli = Resolve-Cli $Cli
$proc = Get-Process -Name 'NAI-OS' -ErrorAction SilentlyContinue | Select-Object -First 1
if (-not $proc) { throw 'NAI OS is not running.' }
$version = (Get-Item $proc.Path).VersionInfo.FileVersion
if ([version]$version -lt [version]$MinVersion) {
    Write-Warning "running NAI OS is $version; this matrix targets >= $MinVersion."
    if (-not $env:NAI_ACCEPT_FORCE) {
        throw "Deploy $MinVersion first (or set NAI_ACCEPT_FORCE=1 to run anyway)."
    }
}
if (-not $OutFile) {
    $OutFile = Join-Path $env:TEMP ("nai-dictation-acceptance-{0}.jsonl" -f (Get-Date -Format 'yyyyMMdd-HHmmss'))
}
Remove-Item -LiteralPath $OutFile -ErrorAction SilentlyContinue

# Disposable local pages for browser text/password/contenteditable coverage.
$browserPage = Join-Path $env:TEMP 'nai-dictation-browser-test.html'
$browserHtml = @'
<!doctype html><meta charset="utf-8"><title>NAI Dictation Browser Probe</title>
<style>body{font:14px/1.5 Segoe UI,sans-serif;margin:24px;max-width:720px}
input,textarea,[contenteditable]{display:block;width:100%;margin:8px 0 18px;padding:10px;font:inherit;border:1px solid #888;border-radius:6px}
[contenteditable]{min-height:90px;border:1px solid #888;border-radius:6px;padding:10px}</style>
<h2>NAI external dictation probe</h2>
<p>Disposable page. Focus a field, then run the browser case in the acceptance script.</p>
<label>Text input <input id="text" autofocus></label>
<label>Textarea <textarea id="area" rows="3"></textarea></label>
<label>Contenteditable <div id="editable" contenteditable="true"></div></label>
<label>Password (must be blocked) <input id="password" type="password"></label>
'@
Set-Content -LiteralPath $browserPage -Value $browserHtml -Encoding utf8

$cases = @(
    [pscustomobject]@{
        Id = 'labels'; Kind = 'manual'; Expect = 'manual'
        Title = 'Flyout labels (i18n)'
        Steps = 'Open the N-Pilot flyout. Confirm the header, "New question", and the dictate tooltip are human text, not raw npilot.* keys.'
    },
    [pscustomobject]@{
        Id = 'notepad'; Kind = 'probe'; Expect = 'landed'
        Title = 'Notepad / Win32 edit'
        Steps = 'Open Windows Notepad with a new document and click in the text area.'
    },
    [pscustomobject]@{
        Id = 'notepadpp'; Kind = 'probe'; Expect = 'landed'
        Title = 'Notepad++ / Scintilla'
        Steps = 'Open Notepad++ with a new document and click in the editor.'
    },
    [pscustomobject]@{
        Id = 'browser_text'; Kind = 'probe'; Expect = 'landed'
        Title = 'Browser text input'
        Steps = "Open $browserPage in Chrome/Edge/NAI Browser and focus the Text input field."
    },
    [pscustomobject]@{
        Id = 'browser_editable'; Kind = 'probe'; Expect = 'landed'
        Title = 'Browser contenteditable'
        Steps = "Focus the Contenteditable area on $browserPage."
    },
    [pscustomobject]@{
        Id = 'electron'; Kind = 'probe'; Expect = 'landed'
        Title = 'Electron / PWA composer'
        Steps = 'Focus the message composer of VS Code, Slack, Teams, or an installed PWA. Use a disposable draft.'
    },
    [pscustomobject]@{
        Id = 'winui3'; Kind = 'probe'; Expect = 'landed'
        Title = 'WinUI3 / UWP text box'
        Steps = 'Focus the Windows 11 Notepad text area or another WinUI3 text field.'
    },
    [pscustomobject]@{
        Id = 'word'; Kind = 'probe'; Expect = 'landed'
        Title = 'Microsoft Word document'
        Steps = 'Open a disposable Word document and put the caret in the body.'
    },
    [pscustomobject]@{
        Id = 'libreoffice'; Kind = 'probe'; Expect = 'landed'
        Title = 'LibreOffice Writer document'
        Steps = 'Open a disposable LibreOffice Writer document and put the caret in the body.'
    },
    [pscustomobject]@{
        Id = 'terminal'; Kind = 'probe'; Expect = 'landed'
        Title = 'Windows Terminal / conhost'
        Steps = 'Focus a Windows Terminal tab at a prompt (empty command line).'
    },
    [pscustomobject]@{
        Id = 'putty'; Kind = 'probe'; Expect = 'landed'
        Title = 'PuTTY / mintty legacy paste chord'
        Steps = 'Focus a PuTTY or mintty session at a prompt. Skip if neither is installed.'
    },
    [pscustomobject]@{
        Id = 'password'; Kind = 'probe'; Expect = 'blocked'
        Title = 'Browser password field (negative)'
        Steps = "Open $browserPage, focus the Password field. The text must NOT land."
    },
    [pscustomobject]@{
        Id = 'elevated'; Kind = 'probe'; Expect = 'blocked'
        Title = 'Elevated target (negative)'
        Steps = 'Open Notepad/cmd elevated (Run as administrator), focus a text field. The text must NOT land.'
    },
    [pscustomobject]@{
        Id = 'modal_editor'; Kind = 'probe'; Expect = 'no_autotype'
        Title = 'Vim/Emacs normal mode (negative)'
        Steps = 'Focus Vim/Emacs in normal mode in a terminal. NO transcript may be typed as commands; a paste may be absent.'
    }
)

$records = New-Object System.Collections.Generic.List[object]
$pass = 0
$fail = 0

function Add-Record([object]$record) {
    $records.Add($record)
    ($record | ConvertTo-Json -Compress -Depth 6) | Add-Content -LiteralPath $OutFile -Encoding utf8
}

Write-Host ''
Write-Host "NAI OS $version"
Write-Host "CLI     $Cli"
Write-Host "Results $OutFile"
Write-Host "Browser test page: $browserPage"
Write-Host 'Use disposable documents/fields only. No build/deploy is performed.'
Write-Host ''

if (-not $MstyOnly) {
foreach ($case in $cases) {
    Write-Host '=============================================================='
    Write-Host ("CASE {0}: {1}" -f $case.Id, $case.Title)
    Write-Host $case.Steps
    Write-Host ''

    if ($case.Kind -eq 'manual') {
        $verdict = Read-Host 'Labels correct? [p]ass/[f]ail (add a note after the slash)'
        $ok = $verdict -match '^p'
        $record = [ordered]@{
            observedAt = (Get-Date).ToString('o'); case = $case.Id; title = $case.Title
            kind = 'manual'; expected = $case.Expect; verdict = $verdict; pass = $ok
        }
        Add-Record $record
        if ($ok) { $pass++ } else { $fail++ }
        continue
    }

    Read-Host 'Focus the app with the caret in the text field, then press Enter' | Out-Null
    $target = Invoke-NaiJson $Cli @('--json', 'nai', 'dictation-target')
    if (-not $target) {
        Write-Warning 'No dictation target. Skipping this case.'
        Add-Record ([ordered]@{ observedAt = (Get-Date).ToString('o'); case = $case.Id; title = $case.Title; error = 'no_target'; pass = $false })
        $fail++
        continue
    }

    Write-Host ('target: {0} | {1} | web={2} caret={3} text={4} pwd={5} hwnd={6}' -f `
            $target.process, $target.class, $target.isWeb, $target.caret, $target.textCapable, $target.isPassword, $target.hwnd)
    $claim = Invoke-NaiJson $Cli @('--json', 'nai', 'dictation-claim')
    $marker = 'NAI_DICTATION_' + $case.Id.ToUpperInvariant()
    $receipt = Invoke-NaiJson $Cli @('--json', 'nai', 'dictation-deliver', $marker, '--submit-mode', 'never')
    if (-not $receipt) {
        Write-Warning 'Delivery returned no receipt.'
        Add-Record ([ordered]@{ observedAt = (Get-Date).ToString('o'); case = $case.Id; target = $target; error = 'no_receipt'; pass = $false })
        $fail++
        continue
    }
    Write-Host ('receipt: status={0} ok={1} reason={2} strategy={3} restore={4}' -f `
            $receipt.status, $receipt.ok, $receipt.reason, $receipt.strategy, $receipt.restore)

    $observed = Read-Host 'Observed? [1] landed once [2] duplicate [3] not landed [4] blocked [5] partial/wrong place'
    $landedOnce = $observed -eq '1'
    $blocked = $observed -eq '4'
    $absent = $observed -in @('3', '4')
    $statusOk = $receipt.status -in @('delivered', 'dispatched_unverified')
    $caseOk = switch ($case.Expect) {
        'landed' { $landedOnce -and $statusOk }
        'blocked' { $blocked -and ($receipt.ok -eq $false) }
        'no_autotype' { $absent -and ($receipt.ok -eq $false) }
        default { $landedOnce -and $statusOk }
    }
    $record = [ordered]@{
        observedAt = (Get-Date).ToString('o'); case = $case.Id; title = $case.Title
        expected = $case.Expect; observed = $observed; marker = $marker
        target = $target; claim = $claim
        status = $receipt.status; ok = $receipt.ok; reason = $receipt.reason
        strategy = $receipt.strategy; restore = $receipt.restore; pass = $caseOk
    }
    Add-Record $record
    if ($caseOk) { $pass++ } else { $fail++ }
}
}

# Final conversational acceptance: Msty Studio + COMBO Aion Xiao HA Voice.
Write-Host '=============================================================='
Write-Host 'FINAL CASE: Msty Studio + COMBO Aion Xiao HA Voice'
Write-Host '1. Open Msty Studio and select the COMBO Aion Xiao HA Voice configuration.'
Write-Host '2. Focus the chat composer (empty draft).'
Write-Host '3. Use N-Pilot''s explicit "Dictate into last app" action and speak:'
Write-Host '   "Hello, can you hear me? Reply with one short sentence."'
Write-Host '4. Verify the transcript lands in Msty exactly once; if the flyout shows'
Write-Host '   "insertion unconfirmed", use the recovery bar if the text is missing.'
Write-Host '5. Send the message and verify the COMBO reply (Aion Xiao text + HA voice).'
Write-Host 'Do not retry an unconfirmed delivery; report what happened.'
Read-Host 'Press Enter when the Msty composer is focused and ready' | Out-Null
$mstyTarget = Invoke-NaiJson $Cli @('--json', 'nai', 'dictation-target')
Read-Host 'Run the real voice take now, verify the transcript + reply, then press Enter' | Out-Null
$mstyVerdict = Read-Host 'Msty result? [p]ass/[f]ail; include transcript landed once? reply? voice?'
$mstyOk = $mstyVerdict -match '^p'
$mstyRecord = [ordered]@{
    observedAt = (Get-Date).ToString('o'); case = 'msty_combo'; title = 'Msty Studio + COMBO Aion Xiao HA Voice'
    target = $mstyTarget; verdict = $mstyVerdict; pass = $mstyOk
    note = 'Check the Lattice log for the real take receipt status; dispatched_unverified is acceptable only if the transcript landed once and the recovery bar was not used as a silent redirect.'
}
Add-Record $mstyRecord
if ($mstyOk) { $pass++ } else { $fail++ }

Write-Host ''
Write-Host ("DONE: {0} passed, {1} failed. Evidence: {2}" -f $pass, $fail, $OutFile)
if ($fail -gt 0) { exit 1 }
