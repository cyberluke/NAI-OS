param([switch]$AllowTemporaryLanguageChanges)
$ErrorActionPreference = 'Stop'
if (-not $AllowTemporaryLanguageChanges) { throw 'Explicit temporary-language test opt-in is required.' }
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
$path = Join-Path $env:APPDATA 'com.naios.nai-os\settings.json'
$original = ([IO.File]::ReadAllText($path) | ConvertFrom-Json).language
if ($original -notin @('cs','sk','vi','en')) { throw 'Unexpected original language; refusing to alter it.' }
$expectedCurrent = $original
$changed = $false
$scope = [System.Windows.Automation.TreeScope]::Descendants
$p = Get-Process -Name Files -ErrorAction Stop
if ($p.Count -ne 1 -or $p[0].MainWindowHandle -eq 0) { throw 'Exactly one responsive Files window is required.' }
$root = [System.Windows.Automation.AutomationElement]::FromHandle($p[0].MainWindowHandle)
function Find-Id([string]$id) {
    $root.FindFirst($scope, [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::AutomationIdProperty, $id))
}
function Replace-Language([string]$expected, [string]$next) {
    $bytes = [IO.File]::ReadAllBytes($path)
    if ($bytes.Length -gt 1 -and $bytes[0] -in @(0xFF,0xFE)) { throw 'Unsupported settings encoding; no conversion performed.' }
    $text = [IO.File]::ReadAllText($path)
    if (($text | ConvertFrom-Json).language -cne $expected) { throw 'Language changed concurrently; refusing to overwrite it.' }
    $pattern = '(?m)^(  "language"\s*:\s*)"[^"\r\n]*"'
    if ([regex]::Matches($text,$pattern).Count -ne 1) { throw 'Expected one formatted root language property.' }
    $updated = [regex]::Replace($text,$pattern, { param($match) $match.Groups[1].Value + '"' + $next + '"' })
    $temporary = $path + '.' + [guid]::NewGuid().ToString('N') + '.tmp'
    try {
        $bom = $bytes.Length -ge 3 -and $bytes[0] -eq 0xEF -and $bytes[1] -eq 0xBB -and $bytes[2] -eq 0xBF
        [IO.File]::WriteAllText($temporary,$updated,[Text.UTF8Encoding]::new($bom))
        if ([Convert]::ToBase64String([IO.File]::ReadAllBytes($path)) -cne [Convert]::ToBase64String($bytes)) { throw 'Settings changed concurrently; refusing stale write.' }
        [IO.File]::Replace($temporary,$path,[NullString]::Value)
    } finally { if (Test-Path -LiteralPath $temporary) { Remove-Item -LiteralPath $temporary } }
}

$tabs = $root.FindAll($scope,[System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ControlTypeProperty,[System.Windows.Automation.ControlType]::TabItem))
$selected = @($tabs | Where-Object { ([System.Windows.Automation.SelectionItemPattern]$_.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern)).Current.IsSelected })[0]
$settings = @($tabs | Where-Object { $_.Current.Name -in @('Nastavení','Nastavenia','Cài đặt','Settings') })[0]
if (-not $settings) { throw 'Existing Settings tab required; test will not create user tabs.' }
try {
    ([System.Windows.Automation.SelectionItemPattern]$settings.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern)).Select()
    Start-Sleep -Milliseconds 400
    foreach ($language in @('sk','vi')) {
        Replace-Language $expectedCurrent $language
        $expectedCurrent = $language
        $changed = $true
        $timer = [Diagnostics.Stopwatch]::StartNew()
        $matched = $false
        do {
            Start-Sleep -Milliseconds 200
            $combo = Find-Id 'AppLanguagesComboBox'
            if (-not $combo) { continue }
            $items = ([System.Windows.Automation.SelectionPattern]$combo.GetCurrentPattern([System.Windows.Automation.SelectionPattern]::Pattern)).Current.GetSelection()
            $label = ($items | ForEach-Object { $_.Current.Name }) -join ' '
            $matched = if ($language -eq 'sk') { $label -match 'slov' } else { $label -match 'việt|vietnam' }
        } while (-not $matched -and $timer.Elapsed.TotalSeconds -lt 8)
        if (-not $matched) { throw "Files did not follow $language; selected label=$label" }
        if ($combo.Current.IsEnabled) { throw 'Files language must be managed by NAI OS, not a competing manual override.' }
        "PASS live NAI language synchronization: $language -> $label"
    }
} finally {
    if ($changed) {
        $current = ([IO.File]::ReadAllText($path) | ConvertFrom-Json).language
        if ($current -ceq $expectedCurrent) {
            Replace-Language $expectedCurrent $original
            "RESTORED original NAI language: $original"
        } else { Write-Warning 'User changed language concurrently; their new choice was preserved.' }
    }
    if ($selected) {
        try { ([System.Windows.Automation.SelectionItemPattern]$selected.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern)).Select() }
        catch { Write-Warning 'Could not restore tab selection; no tab was closed.' }
    }
}
