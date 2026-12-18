# diagnose-dock-watchdog.ps1 — prove the dock-window watchdog end to end.
#
# Hides the NAI OS dock webview windows (native ShowWindow, no app cooperation)
# and checks that the app's dock watchdog restores the native Windows taskbar;
# then shows the dock again and checks that the taskbar is handed back.
#
#   pwsh ./scripts/diagnose-dock-watchdog.ps1 -Action Report
#   pwsh ./scripts/diagnose-dock-watchdog.ps1 -Action Cycle -WaitSeconds 8
#
# The dock is hidden for a few seconds by design; ask before running on a
# machine someone is actively using. Hiding a Tauri-managed window with raw
# ShowWindow can leave that monitor's dock webview blank until the shell
# restarts: this is an acceptance/diagnostic tool, never a routine check.
param(
    [ValidateSet('Report', 'Hide', 'Show', 'Cycle')]
    [string]$Action = 'Report',
    [int]$WaitSeconds = 8
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
Add-Type -AssemblyName WindowsBase

if (-not ('DockWatchdogProbe' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;

public static class DockWatchdogProbe
{
    [DllImport("user32.dll")]
    public static extern bool ShowWindow(IntPtr hWnd, int nCmdShow);
}
'@
}

function Get-DockWindows {
    $root = [System.Windows.Automation.AutomationElement]::RootElement
    $windows = $root.FindAll(
        [System.Windows.Automation.TreeScope]::Children,
        [System.Windows.Automation.Condition]::TrueCondition
    )
    $result = @()
    foreach ($window in $windows) {
        $processId = $window.Current.ProcessId
        $process = Get-Process -Id $processId -ErrorAction SilentlyContinue
        if (-not $process -or $process.ProcessName -ne 'NAI-OS') { continue }
        $name = $window.Current.Name
        if ($name -match 'Dock|Taskbar') {
            $result += $window
        }
    }
    return $result
}

function Set-DockVisibility([bool]$Visible) {
    $windows = @(Get-DockWindows)
    if ($windows.Count -eq 0) { throw 'no NAI OS dock windows found' }
    foreach ($window in $windows) {
        $hwnd = [IntPtr]$window.Current.NativeWindowHandle
        [void][DockWatchdogProbe]::ShowWindow($hwnd, $(if ($Visible) { 5 } else { 0 }))
    }
    return $windows.Count
}

function Show-TaskbarState {
    & (Join-Path $PSScriptRoot 'diagnose-taskbar-state.ps1') | Select-Object -First 4
}

Write-Output ("dock windows: {0}" -f @(Get-DockWindows).Count)
Get-DockWindows | ForEach-Object {
    $r = $_.Current.BoundingRectangle
    Write-Output ("  {0} hwnd=0x{1:X} rect=({2},{3},{4},{5})" -f `
        $_.Current.Name, $_.Current.NativeWindowHandle, `
        [int]$r.X, [int]$r.Y, [int]$r.Width, [int]$r.Height)
}

switch ($Action) {
    'Report' {
        Show-TaskbarState
    }
    'Hide' {
        Write-Output ("hidden {0} dock window(s)" -f (Set-DockVisibility $false))
        Start-Sleep -Seconds $WaitSeconds
        Show-TaskbarState
    }
    'Show' {
        Write-Output ("shown {0} dock window(s)" -f (Set-DockVisibility $true))
        Start-Sleep -Seconds $WaitSeconds
        Show-TaskbarState
    }
    'Cycle' {
        Write-Output '--- before ---'
        Show-TaskbarState
        Write-Output ("hiding {0} dock window(s); expecting the NATIVE taskbar to appear" -f (Set-DockVisibility $false))
        Start-Sleep -Seconds $WaitSeconds
        Write-Output '--- after hide (watchdog should have restored the native taskbar) ---'
        Show-TaskbarState
        Write-Output ("showing {0} dock window(s); expecting the native taskbar to hide again" -f (Set-DockVisibility $true))
        Start-Sleep -Seconds $WaitSeconds
        Write-Output '--- after show ---'
        Show-TaskbarState
    }
}
