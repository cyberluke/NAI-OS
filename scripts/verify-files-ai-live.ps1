#requires -Version 5.1
<#
Live, opt-in native Files acceptance against ONLY the pre-existing synthetic
nai-files-acceptance tab. No pairing, clipboard, file opens, renames, or provider
lifecycle actions. -ApplyReviewedSearch explicitly permits only the validated
final projekt/Markdown query within that fixture. Results are JSON lines on stdout;
up to 200 seconds per UI operation (including its single internal repair). Each
operation is attempted once, with fresh consent and its actual response recorded.
RESPONSE means delivery plus the explicit smoke checks, NOT a semantic-quality
pass. Read the answer: hallucinations, bad plans, and contradictory prose still
require assessment. File-operation suggestions are never applied.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory=$true)][string]$Model,
    [Parameter(Mandatory=$true)][int]$ProcessId,
    [string[]]$Operations = @('NaiActionSummary','NaiActionQuestion','NaiActionKeyPoints',
        'NaiActionTasks','NaiActionExplain','NaiActionTranslate','NaiActionCompare',
        'NaiActionName','NaiActionTags','NaiActionOrganize','NaiActionSearch'),
    [switch]$AllowSyntheticInference,
    [switch]$ResumeOwnedDialog,
    [switch]$ApplyReviewedSearch
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
if (-not $AllowSyntheticInference) { throw 'Explicit synthetic inference opt-in is required.' }
if ([Threading.Thread]::CurrentThread.ApartmentState -ne 'STA') { throw 'Use PowerShell -STA.' }
if ($Model -cne 'Qwen3-VL-4B-Instruct-int4-ov (GPU.0)') { throw 'This acceptance run permits only the explicitly authorized local GPU model.' }
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$scope = [System.Windows.Automation.TreeScope]::Descendants
$p = Get-Process -Id $ProcessId
if ($p.ProcessName -ne 'Files' -or $p.MainWindowHandle -eq [IntPtr]::Zero -or -not $p.Responding) { throw 'A responsive native Files main window is required.' }
$root = [System.Windows.Automation.AutomationElement]::FromHandle($p.MainWindowHandle)
$script:dialog = $null

function Assert-Ui([bool]$Condition, [string]$Message) {
    if (-not $Condition) { throw $Message }
}
function Wait-Ui([string]$Description, [scriptblock]$Probe, [int]$Seconds = 15) {
    $timer = [Diagnostics.Stopwatch]::StartNew()
    do {
        Assert-Ui (-not $p.HasExited -and $root.Current.ProcessId -eq $ProcessId) 'Original Files process/root lost.'
        try {
            $observed = & $Probe
            if ($observed) { return $observed }
        } catch [System.Windows.Automation.ElementNotAvailableException] { }
        Start-Sleep -Milliseconds 150
    } while ($timer.Elapsed.TotalSeconds -lt $Seconds)
    throw "Timeout (${Seconds}s): $Description"
}
function Find-Id([string]$Id, $Parent = $script:dialog) {
    if ($null -eq $Parent) { $Parent = $root }
    $matches = $Parent.FindAll($scope, [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::AutomationIdProperty, $Id))
    Assert-Ui ($matches.Count -le 1) "Ambiguous UI control: $Id"
    if ($matches.Count -eq 1) { return $matches[0] }
}
function Pattern($Element, $Kind) {
    Assert-Ui ($null -ne $Element) 'Required UI element missing.'
    return $Element.GetCurrentPattern($Kind)
}
function Invoke-Ui($Element) {
    Assert-Ui $Element.Current.IsEnabled 'Attempted to invoke a disabled control.'
    (Pattern $Element ([System.Windows.Automation.InvokePattern]::Pattern)).Invoke()
}
function Value-Ui([string]$Id) {
    return (Pattern (Find-Id $Id) ([System.Windows.Automation.ValuePattern]::Pattern)).Current.Value
}
function Choose([string]$Id, [string]$Name) {
    $combo = Find-Id $Id
    $expansion = Pattern $combo ([System.Windows.Automation.ExpandCollapsePattern]::Pattern)
    $expansion.Expand()
    try {
        $item = Wait-Ui "exact $Id choice: $Name" {
            $matches = @($root.FindAll($scope, [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::NameProperty, $Name)) | Where-Object {
                $_.Current.ControlType -eq [System.Windows.Automation.ControlType]::ListItem -and -not $_.Current.IsOffscreen
            })
            # WinUI exposes popup peers through multiple fragment paths. Runtime
            # IDs identify the same logical peer; do not treat aliases as choices.
            $unique = @{}
            foreach ($candidate in $matches) { $unique[($candidate.GetRuntimeId() -join ',')] = $candidate }
            $matches = @($unique.Values)
            $details = @($matches | ForEach-Object {
                $container = (Pattern $_ ([System.Windows.Automation.SelectionItemPattern]::Pattern)).Current.SelectionContainer
                "item=$($_.GetRuntimeId() -join ','); containerId=$($container.Current.AutomationId); containerRuntime=$($container.GetRuntimeId() -join ',')"
            })
            Assert-Ui ($matches.Count -le 1) "Ambiguous choice: $Name; $($details -join ' | '); comboRuntime=$($combo.GetRuntimeId() -join ',')"
            if ($matches.Count -eq 1) { return $matches[0] }
        }
        $selection = Pattern $item ([System.Windows.Automation.SelectionItemPattern]::Pattern)
        $selection.Select()
        [void](Wait-Ui "selected $Name" { $selection.Current.IsSelected })
    } finally { $expansion.Collapse() }
}

[xml]$resources = Get-Content -LiteralPath (Join-Path $PSScriptRoot '..\..\Files\src\Files.App\Strings\cs-CZ\Resources.resw') -Raw -Encoding UTF8
$labels = @{}
foreach ($entry in $resources.root.data) { $labels[$entry.name] = [string]$entry.value }
$allowed = @('NaiActionSummary','NaiActionQuestion','NaiActionKeyPoints','NaiActionTasks',
    'NaiActionExplain','NaiActionTranslate','NaiActionCompare','NaiActionName',
    'NaiActionTags','NaiActionOrganize','NaiActionSearch')
$Operations = @($Operations | ForEach-Object { $_ -split ',' })
foreach ($operation in $Operations) { Assert-Ui ($operation -in $allowed) 'Unsupported acceptance operation.' }
Assert-Ui (-not $ApplyReviewedSearch -or $Operations[-1] -eq 'NaiActionSearch') 'Reviewed search must be the final operation.'
$existingDialog = Find-Id 'NaiAssistantDialog' $root
Assert-Ui ($null -eq $existingDialog -or $ResumeOwnedDialog) 'An assistant dialog is already open; refusing to take ownership.'
$tabType = [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ControlTypeProperty, [System.Windows.Automation.ControlType]::TabItem)
$tabsBefore = @($root.FindAll($scope, $tabType) | ForEach-Object { $_.GetRuntimeId() -join ',' })
$fixtureTab = @($root.FindAll($scope, $tabType) | Where-Object { $_.Current.Name -ceq 'nai-files-acceptance' })
Assert-Ui ($fixtureTab.Count -eq 1) 'Exactly one prepared synthetic fixture directory tab is required.'
$tabSelection = Pattern $fixtureTab[0] ([System.Windows.Automation.SelectionItemPattern]::Pattern)
if ($null -eq $existingDialog -and -not $tabSelection.Current.IsSelected) { $tabSelection.Select() }
[void](Wait-Ui 'fixture tab selection' { $tabSelection.Current.IsSelected })
$itemType = [System.Windows.Automation.OrCondition]::new(
    [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ControlTypeProperty, [System.Windows.Automation.ControlType]::ListItem),
    [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ControlTypeProperty, [System.Windows.Automation.ControlType]::DataItem))
function Fixture-Row([string]$Name) {
    $matches = @($root.FindAll($scope, $itemType) | Where-Object {
        -not $_.Current.IsOffscreen -and $_.Current.Name -match ('^' + [regex]::Escape($Name) + '(?:,|$)')
    })
    Assert-Ui ($matches.Count -eq 1) "Expected one visible fixture row: $Name"
    return $matches[0]
}
if ($null -eq $existingDialog) {
    $first = Fixture-Row '01-Žluťoučký-projekt.md'
    $second = Fixture-Row '02-projekt-revize.md'
    $firstSelection = Pattern $first ([System.Windows.Automation.SelectionItemPattern]::Pattern)
    $secondSelection = Pattern $second ([System.Windows.Automation.SelectionItemPattern]::Pattern)
    $firstSelection.Select()
    $secondSelection.AddToSelection()
    [void](Wait-Ui 'both synthetic Markdown rows selected' { $firstSelection.Current.IsSelected -and $secondSelection.Current.IsSelected })
}
$results = [Collections.Generic.List[object]]::new()
$requestUnsettled = $false
if ($null -eq $existingDialog) { Invoke-Ui (Find-Id 'NaiAssistantButton' $root) }
try {
    $script:dialog = Wait-Ui 'owned assistant dialog' { Find-Id 'NaiAssistantDialog' $root }
    Choose 'NaiOperation' $labels['NaiActionSummary']
    [void](Wait-Ui 'synthetic text preview loaded' { (Value-Ui 'NaiContentPreview') -match '420 Kč' -and (Value-Ui 'NaiContentPreview') -match '480 Kč' })
    Choose 'NaiModel' $Model
    foreach ($operation in $Operations) {
        $clock = [Diagnostics.Stopwatch]::StartNew()
        $answer = ''
        $sent = $false
        try {
            Assert-Ui (-not $requestUnsettled) 'Prior request did not settle; no overlapping inference permitted.'
            Choose 'NaiOperation' $labels[$operation]
            $metadataOnly = $operation -in @('NaiActionOrganize','NaiActionSearch')
            $preview = Wait-Ui 'operation-specific preview ready' {
                $text = Value-Ui 'NaiContentPreview'
                if ($text -match '01-Žluťoučký-projekt' -and $text -match '02-projekt-revize' -and
                    (($metadataOnly -and $text -notmatch 'EXCERPT') -or (-not $metadataOnly -and $text -match '420 Kč' -and $text -match '480 Kč'))) { return $text }
            }
            Assert-Ui ($preview -notmatch '(?i)[a-z]:[\\/]|\\\\|file://') 'Absolute paths detected; no inference sent.'
            # WinUI ValuePattern can return CR-only paragraphs; normalize before
            # matching anchored FILE headers (dot otherwise swallows paragraphs).
            $normalizedPreview = $preview.Replace("`r`n", "`n").Replace("`r", "`n")
            $previewNames = @([regex]::Matches($normalizedPreview, '(?m)^FILE: (.+)$') | ForEach-Object { $_.Groups[1].Value.Trim() })
            $safeNames = @('01-Žluťoučký-projekt.md','02-projekt-revize.md')
            if ($operation -eq 'NaiActionOrganize') { $safeNames += @('03-unopened.txt','CandyFolder') }
            Assert-Ui ($previewNames.Count -eq $safeNames.Count -and @($previewNames | Where-Object { $_ -cnotin $safeNames }).Count -eq 0) "Preview contains an unexpected file selection: count=$($previewNames.Count); headers=$($previewNames -join ', ')"
            $prompt = switch ($operation) {
                'NaiActionQuestion' { 'Jak se mezi dokumenty změnil rozpočet a termín projektu Orchard? Odpověz nejvýše 100 slovy.' }
                'NaiActionTranslate' { 'Translate complete excerpts of BOTH documents into Vietnamese, do not summarize, preserve original names/numbers.' }
                'NaiActionCompare' { 'Porovnej rozpočty 420 Kč a 480 Kč, termíny a úkoly obou dokumentů Orchard. Cituj názvy zdrojů. Nejvýše 100 slov.' }
                'NaiActionSearch' { 'Find Markdown files whose name contains projekt. Include both md and markdown extensions. Return only the JSON schema required by this operation.' }
                default { 'Použij pouze poskytnutá syntetická data projektu Orchard. Odpověz stručně, nejvýše 100 slovy.' }
            }
            (Pattern (Find-Id 'NaiQuestion') ([System.Windows.Automation.ValuePattern]::Pattern)).SetValue($prompt)
            $consent = Pattern (Find-Id 'NaiContentConsent') ([System.Windows.Automation.TogglePattern]::Pattern)
            Assert-Ui ($consent.Current.ToggleState -eq [System.Windows.Automation.ToggleState]::Off) 'Fresh consent must initially be Off.'
            Assert-Ui (-not (Find-Id 'NaiGenerate').Current.IsEnabled) 'Generate must be disabled before consent.'
            Write-Output "PREVIEW OK: $operation; files=$($previewNames -join ','); excerptBudgets=$(-not $metadataOnly); absolutePaths=False; freshConsent=Off"
            $consent.Toggle()
            [void](Wait-Ui 'Generate enabled after explicit consent' { (Find-Id 'NaiGenerate').Current.IsEnabled })
            $requestUnsettled = $true
            Invoke-Ui (Find-Id 'NaiGenerate')
            $sent = $true
            # Completion, not the previous operation's result: Generate's finally
            # restores operation selection and resets consent after the response.
            $remaining = [Math]::Max(1, 200 - [int][Math]::Ceiling($clock.Elapsed.TotalSeconds))
            [void](Wait-Ui 'request and optional schema repair finished; consent reset' {
                (Find-Id 'NaiOperation').Current.IsEnabled -and $consent.Current.ToggleState -eq [System.Windows.Automation.ToggleState]::Off
            } $remaining)
            $requestUnsettled = $false
            $answer = Value-Ui 'NaiResult'
            if ([string]::IsNullOrWhiteSpace($answer)) {
                $errors = @($script:dialog.FindAll($scope, [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ControlTypeProperty, [System.Windows.Automation.ControlType]::Text)) | Where-Object { $_.Current.Name -like 'Požadavek se nezdařil*' } | ForEach-Object { $_.Current.Name })
                throw "No answer returned. $($errors -join ' ')"
            }
            Assert-Ui ($answer -notmatch '\uFFFD') 'Response contains Unicode replacement characters.'
            Assert-Ui ((Pattern (Find-Id 'NaiResult') ([System.Windows.Automation.ValuePattern]::Pattern)).Current.IsReadOnly) 'Assistant result must remain read-only.'
            $normalizedAnswer = $answer.Replace("`r`n", "`n").Replace("`r", "`n")
            if ($operation -in @('NaiActionSummary','NaiActionCompare')) {
                Assert-Ui ($answer -match '420' -and $answer -match '480') 'Response must ground both fixture budgets.'
            }
            if ($operation -eq 'NaiActionTranslate') {
                Assert-Ui ($answer -match '(?i)dự án|ngân sách|nhiệm vụ|tháng') 'No recognizable Vietnamese translation returned.'
                Assert-Ui ($answer -notmatch '\p{IsCyrillic}') 'Vietnamese translation contains unexpected Cyrillic text.'
                Assert-Ui ($answer -match '420' -and $answer -match '480') 'Translation lost a fixture budget.'
                foreach ($required in @('01-Žluťoučký-projekt.md','02-projekt-revize.md','Ľubomír','Đặng','Orchard')) {
                    Assert-Ui ($answer.Contains($required)) "Translation omitted or changed original source/name: $required"
                }
                foreach ($number in @('10','12','2030')) {
                    Assert-Ui ($answer -match ('(?<!\d)' + $number + '(?!\d)')) "Translation omitted date component: $number"
                }
            }
            if ($operation -eq 'NaiActionSearch') {
                Assert-Ui ($answer.StartsWith('$') -and $answer -notmatch 'System\.Kind' -and
                    $answer.Contains('System.FileName:"*projekt*"') -and
                    $answer.Contains('System.FileExtension:".md"') -and
                    $answer.Contains('System.FileExtension:".markdown"')) 'Expected locally built canonical projekt/Markdown extension query without System.Kind.'
            }
            if ($operation -eq 'NaiActionName') {
                $proposals = @([regex]::Matches($normalizedAnswer, '(?m)^([^\n]+) → ([^\n]+)$'))
                Assert-Ui ($proposals.Count -eq 2) 'Expected a new filename proposal for each selected Markdown document.'
                $sources = @()
                $destinations = @()
                foreach ($proposal in $proposals) {
                    $source = $proposal.Groups[1].Value
                    $destination = $proposal.Groups[2].Value
                    Assert-Ui ($source -cin $safeNames -and $source -cnotin $sources) 'Rename source must be a unique known file.'
                    Assert-Ui ($destination -ine $source -and [IO.Path]::GetExtension($destination) -ieq '.md' -and
                        $destination -notmatch '[<>:"/\\|?*\x00-\x1f]' -and $destination -notmatch '[. ]$' -and
                        $destination -notmatch '^(CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9])(?:\.|$)' -and
                        $destination -notin $destinations -and $destination -notin $safeNames) 'Unsafe, unchanged, colliding, or extension-changing proposed name.'
                    foreach ($year in [regex]::Matches($destination, '(?<!\d)(?:19|20|21)\d{2}(?!\d)')) {
                        Assert-Ui ($preview.Contains($year.Value)) "Proposed filename contains an unsupported year: $($year.Value)"
                    }
                    $sources += $source
                    $destinations += $destination
                }
            }
            if ($operation -eq 'NaiActionTags') {
                foreach ($name in $safeNames) {
                    Assert-Ui ($normalizedAnswer -match ('(?m)^' + [regex]::Escape($name) + ': \S.+$')) "Tags must be attributed to $name."
                }
            }
            if ($operation -eq 'NaiActionOrganize') {
                $lines = @($normalizedAnswer -split "`n" | Where-Object { $_.Trim() })
                Assert-Ui ($lines.Count -gt 0 -and $lines.Count -le 3) 'Expected only proposed moves, not folder-content claims.'
                $seen = @()
                foreach ($line in $lines) {
                    $move = [regex]::Match($line, '^(.+) → (.+)/$')
                    Assert-Ui $move.Success 'Organization output must contain only rendered proposed moves.'
                    $source = $move.Groups[1].Value
                    $destination = $move.Groups[2].Value
                    Assert-Ui ($source -cin @('01-Žluťoučký-projekt.md','02-projekt-revize.md','03-unopened.txt') -and $source -cnotin $seen) 'Organization must propose moves of unique known files, never CandyFolder itself.'
                    Assert-Ui ($destination -notmatch '(^/|[<>:"\\|?*\x00-\x1f]|(?:^|/)\.{1,2}(?:/|$)|//)') 'Organization destination must be a safe relative folder.'
                    $seen += $source
                }
            }
            if ($operation -eq 'NaiActionSearch' -and $ApplyReviewedSearch) {
                # Optional explicit action: run ONLY the already reviewed canonical
                # query in the still-selected fixture tab, never another folder.
                Assert-Ui $tabSelection.Current.IsSelected 'Fixture tab lost selection; refusing to apply search.'
                $buttons = @($script:dialog.FindAll($scope, [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::NameProperty, $labels['NaiAiApplySearch'])) | Where-Object { $_.Current.ControlType -eq [System.Windows.Automation.ControlType]::Button })
                Assert-Ui ($buttons.Count -eq 1) 'Expected one dialog-scoped reviewed-search button.'
                $reviewedEditors = @($script:dialog.FindAll($scope, [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ControlTypeProperty, [System.Windows.Automation.ControlType]::Edit)) | Where-Object {
                    $valuePattern = Pattern $_ ([System.Windows.Automation.ValuePattern]::Pattern)
                    -not $valuePattern.Current.IsReadOnly -and $valuePattern.Current.Value -ceq $answer
                })
                Assert-Ui ($reviewedEditors.Count -eq 1) 'Editable reviewed query no longer matches the validated result; refusing to apply.'
                $remainingSearch = [Math]::Min(15, [int][Math]::Floor(200 - $clock.Elapsed.TotalSeconds))
                Assert-Ui ($remainingSearch -ge 1) 'Operation reached its 200-second budget.'
                Invoke-Ui $buttons[0]
                [void](Wait-Ui 'reviewed fixture search closes assistant' { $null -eq (Find-Id 'NaiAssistantDialog' $root) } $remainingSearch)
                $remainingSearch = [Math]::Min(20, [int][Math]::Floor(200 - $clock.Elapsed.TotalSeconds))
                Assert-Ui ($remainingSearch -ge 1) 'Operation reached its 200-second budget.'
                [void](Wait-Ui 'both projekt Markdown rows present; unrelated fixtures excluded' {
                    $names = @($root.FindAll($scope, $itemType) | Where-Object { -not $_.Current.IsOffscreen } | ForEach-Object { $_.Current.Name })
                    @($names | Where-Object { $_ -match '^01-Žluťoučký-projekt\.md(?:,|$)' }).Count -eq 1 -and
                    @($names | Where-Object { $_ -match '^02-projekt-revize\.md(?:,|$)' }).Count -eq 1 -and
                    @($names | Where-Object { $_ -match '^(?:CandyFolder|03-unopened\.txt)(?:,|$)' }).Count -eq 0
                } $remainingSearch)
                Write-Output 'SEARCH UI PASS: canonical reviewed query returned exactly the two expected Markdown fixtures; unrelated fixtures excluded.'
            }
            $record = [ordered]@{ operation=$operation; status='RESPONSE'; sent=$sent; model=$Model; seconds=[math]::Round($clock.Elapsed.TotalSeconds,2); words=[regex]::Matches($answer,'\S+').Count; qualityReview='required'; answer=$answer }
        } catch {
            $record = [ordered]@{ operation=$operation; status='FAIL'; sent=$sent; model=$Model; seconds=[math]::Round($clock.Elapsed.TotalSeconds,2); error=$_.Exception.Message; answer=$answer }
        }
        $results.Add($record)
        $record | ConvertTo-Json -Compress -Depth 4
    }
} finally {
    if ($null -ne $script:dialog) {
        $current = Find-Id 'NaiAssistantDialog' $root
        if ($null -ne $current -and [System.Windows.Automation.Automation]::Compare($current, $script:dialog)) {
            Invoke-Ui (Find-Id 'CloseButton' $script:dialog)
            [void](Wait-Ui 'owned dialog closed' { $null -eq (Find-Id 'NaiAssistantDialog' $root) })
        }
    }
}
$tabsAfter = @($root.FindAll($scope, $tabType) | ForEach-Object { $_.GetRuntimeId() -join ',' })
Assert-Ui (@(Compare-Object $tabsBefore $tabsAfter).Count -eq 0) 'Tab identities changed during AI acceptance.'
$failed = @($results | Where-Object { $_.status -eq 'FAIL' }).Count
Write-Output "LIVE AI COMPLETE: attempted=$($results.Count); smokeChecksPassed=$($results.Count - $failed); failed=$failed; semanticQualityReview=required; dialog closed; tabs preserved."
if ($failed -gt 0) { throw "$failed live AI acceptance operation(s) failed; see actual per-operation records." }
