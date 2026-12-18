. "$PSScriptRoot\verify-files-runtime.ps1" -Group Inspect -FocusFiles
$fixtureTab = @($window.FindAll($descendants, [System.Windows.Automation.PropertyCondition]::new(
    [System.Windows.Automation.AutomationElement]::ControlTypeProperty, [System.Windows.Automation.ControlType]::TabItem)) |
    Where-Object { $_.Current.Name -eq 'nai-files-acceptance' })
Assert-Test ($fixtureTab.Count -eq 1) 'One existing synthetic fixture tab is required.'
$historyPath = Join-Path $env:LOCALAPPDATA 'Packages\NAI.Files_w1kma8hx1t516\LocalState\nai-document-history.json'
$history = Get-Content -LiteralPath $historyPath -Raw | ConvertFrom-Json -AsHashtable
$document = '<home>\AppData\Local\Temp\kilo\nai-files-acceptance\03-unopened.txt'
Assert-Test ($history.ContainsKey($document) -and $history[$document].count -gt 0) 'Synthetic document must have a recorded Files launch.'

foreach ($case in @(@{Query='read:03'; Present=$true}, @{Query='unread:03'; Present=$false})) {
    (Get-Pattern $fixtureTab[0] ([System.Windows.Automation.SelectionItemPattern]::Pattern)).Select()
    $fixtureTab[0].SetFocus()
    Send-FilesKey 0x46 $true
    $editor = Wait-Test 'Search editor ready' { Get-FocusedEditor -Mode Search }
    Set-Editor $editor $case.Query 'Search'
    Start-Sleep -Seconds 2
    $rows = @(Get-Items $window | Where-Object { $_.Current.Name -match '^03-unopened(?:\.txt)?(?:,|$)' })
    Assert-Test (($rows.Count -gt 0) -eq $case.Present) "Unexpected result for $($case.Query): $($rows.Count) rows"
    "PASS persisted document filter $($case.Query): $($rows.Count) matching rows"
}
'PASS history is persistent and read/unread queries use it.'
