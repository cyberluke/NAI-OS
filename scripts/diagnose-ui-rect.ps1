# diagnose-ui-rect.ps1 — measure a live UI element's screen rectangle through
# Windows UI Automation (read-only). Used to prove/disprove "the list jumps on
# click": click the element, re-measure, and compare the rectangles.
#
#   pwsh ./scripts/diagnose-ui-rect.ps1 -ProcessName NAI-OS -Match "Pulse"
#   pwsh ./scripts/diagnose-ui-rect.ps1 -ProcessName NAI-OS -Name "Open" -Click
#
# Notes:
# - UI Automation splits a webview's accessibility tree into panes/buttons; the
#   match is case-insensitive across Name, AutomationId and HelpText.
# - `-Click` uses InvokePattern (not a synthetic mouse click), so it exercises
#   the same control path without moving the cursor.
param(
    [string]$ProcessName = "NAI-OS",
    [string]$Match = "",
    [string]$Name = "",
    [switch]$Click,
    [int]$MaxDepth = 40,
    [string]$ControlType = "",
    [string]$SetValue = "",
    [int]$Index = 0,
    [switch]$ScrollIntoView
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
Add-Type -AssemblyName WindowsBase

function Get-Rect($element) {
    $r = $element.Current.BoundingRectangle
    if ($r.IsEmpty) { return "empty" }
    return ("x={0} y={1} w={2} h={3}" -f [int]$r.X, [int]$r.Y, [int]$r.Width, [int]$r.Height)
}

$processes = @(Get-Process -Name $ProcessName -ErrorAction SilentlyContinue)
if (-not $processes) { throw "process '$ProcessName' is not running" }
$pids = $processes | ForEach-Object { $_.Id }

$root = [System.Windows.Automation.AutomationElement]::RootElement
$windows = $root.FindAll(
    [System.Windows.Automation.TreeScope]::Children,
    [System.Windows.Automation.Condition]::TrueCondition
)

$targets = @()
foreach ($window in $windows) {
    $pidValue = $window.Current.ProcessId
    if ($pids -notcontains $pidValue) { continue }
    Write-Output ("window: [{0}] pid={1} class={2} rect={3}" -f $window.Current.Name, $pidValue, $window.Current.ClassName, (Get-Rect $window))
    $targets += $window
}

if ($targets.Count -eq 0) {
    Write-Output "no top-level windows for $ProcessName (launcher closed?)"
    exit 2
}

$needle = if ($Name) { $Name } else { $Match }
$typeNeedle = if ($ControlType) { "ControlType.$ControlType" } else { "" }
$condition = [System.Windows.Automation.Condition]::TrueCondition
$found = @()
foreach ($window in $targets) {
    $all = $window.FindAll([System.Windows.Automation.TreeScope]::Descendants, $condition)
    foreach ($element in $all) {
        $current = $element.Current
        $text = @($current.Name, $current.AutomationId, $current.HelpText) -join " | "
        if ($typeNeedle -and $current.ControlType.ProgrammaticName -ne $typeNeedle) { continue }
        if ($needle -and $text -notmatch [regex]::Escape($needle)) { continue }
        $found += [pscustomobject]@{
            Name = $current.Name
            ControlType = $current.ControlType.ProgrammaticName
            Rect = Get-Rect $element
            Element = $element
        }
    }
}

if ($found.Count -eq 0) {
    Write-Output "no element matched '$needle'"
    exit 3
}

$found | Select-Object -First 20 Name, ControlType, Rect | Format-Table -AutoSize

if ($ScrollIntoView) {
    $first = $found[[Math]::Min($Index, $found.Count - 1)]
    $scrollPattern = $null
    if ($first.Element.TryGetCurrentPattern([System.Windows.Automation.ScrollItemPattern]::Pattern, [ref]$scrollPattern)) {
        $scrollPattern.ScrollIntoView()
        Write-Output "scrolled into view: $($first.Name)"
        Start-Sleep -Milliseconds 500
    } else {
        Write-Output "element has no ScrollItemPattern"
    }
}

if ($SetValue -ne "") {
    $edit = $found | Where-Object { $_.ControlType -eq "ControlType.Edit" } | Select-Object -First 1
    if (-not $edit) { Write-Output "no Edit control matched '$needle'"; exit 4 }
    $valuePattern = $null
    if ($edit.Element.TryGetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern, [ref]$valuePattern)) {
        $valuePattern.SetValue($SetValue)
        Write-Output "set '$($edit.Name)' = '$SetValue'"
        Start-Sleep -Milliseconds 600
    } else {
        Write-Output "edit '$($edit.Name)' has no ValuePattern"
        exit 5
    }
}

if ($Click) {
    $first = $found[[Math]::Min($Index, $found.Count - 1)]
    $pattern = $null
    if ($first.Element.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$pattern)) {
        Write-Output "invoking '$($first.Name)' (before: $($first.Rect))"
        $pattern.Invoke()
        Start-Sleep -Milliseconds 400
        Write-Output "after: $(Get-Rect $first.Element)"
    } else {
        Write-Output "element '$($first.Name)' has no InvokePattern"
    }
}
