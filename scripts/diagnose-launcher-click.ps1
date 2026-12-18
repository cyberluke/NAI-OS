<#
.SYNOPSIS
  Reproduces a real pointer click inside the NAI OS launcher and reports whether
  the handler ran and whether the viewport moved.

.DESCRIPTION
  UIA's InvokePattern dispatches a synthetic click that bypasses the pointerdown
  path, so it cannot reproduce "I click the CTA and the list jumps while the
  button does nothing". This drives real input instead:

    1. focuses the launcher window,
    2. optionally selects a launcher tab,
    3. wheel-scrolls the content,
    4. records the target button's screen rect and the viewport offset,
    5. sends a REAL left click at the button centre,
    6. reports the scroll delta and any element/state change.

  The default target is `Uninstall`, whose first click only flips the button to
  "Confirm uninstall" (a pure UI state change), so the probe never mutates the
  machine. Never point it at "Confirm uninstall".

.EXAMPLE
  pwsh -NoProfile -File scripts/diagnose-launcher-click.ps1 -Hwnd 13047514
  pwsh -NoProfile -File scripts/diagnose-launcher-click.ps1 -Hwnd 13047514 -Tab "AI Apps" -Wheel -6
#>
param(
  [Parameter(Mandatory = $true)][int]$Hwnd,
  [string]$Tab = "",
  [string]$Target = "Uninstall",
  # Foregrounding the launcher can make its own hide-on-focus-loss logic close
  # it before the probe runs, so it is opt-in; the synthetic click focuses it.
  [switch]$ForceForeground,
  # The probe process itself can steal focus at startup, which closes an
  # auto-hiding overlay before it is inspected. When these are supplied, an
  # offscreen widget is re-opened from INSIDE this process.
  [string]$Cli = "",
  [string]$Widget = "",
  [int]$Wheel = -6,
  [int]$SettleMs = 700
)

Add-Type -AssemblyName UIAutomationClient

Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class Mouse {
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint flags, int dx, int dy, int data, UIntPtr extra);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hwnd);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hwnd, out RECT rect);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hwnd);
  public const uint LEFTDOWN = 0x0002, LEFTUP = 0x0004, WHEEL = 0x0800;
  public static void Click(int x, int y) {
    SetCursorPos(x, y);
    System.Threading.Thread.Sleep(60);
    mouse_event(LEFTDOWN, 0, 0, 0, UIntPtr.Zero);
    System.Threading.Thread.Sleep(70);
    mouse_event(LEFTUP, 0, 0, 0, UIntPtr.Zero);
  }
  public static void WheelAt(int x, int y, int notches) {
    SetCursorPos(x, y);
    System.Threading.Thread.Sleep(60);
    mouse_event(WHEEL, 0, 0, notches * 120, UIntPtr.Zero);
  }
}
'@

$root = [System.Windows.Automation.AutomationElement]::FromHandle([IntPtr]::new($Hwnd))
if (-not $root) { throw "no UIA root for hwnd $Hwnd" }
if ($ForceForeground) {
  [Mouse]::SetForegroundWindow([IntPtr]::new($Hwnd)) | Out-Null
  Start-Sleep -Milliseconds 350
}

# `AutomationElement.Current` is cached at element creation, so IsOffscreen can
# be stale by the time we look; ask Win32 instead.
if (-not [Mouse]::IsWindowVisible([IntPtr]::new($Hwnd)) -and $Cli -and $Widget) {
  & $Cli widget trigger $Widget | Out-Null
  Start-Sleep -Milliseconds 1600
  # Lazy widgets are re-created on show, so the handle changes with them.
  $snapshot = (& $Cli --json widget list | Out-String) | ConvertFrom-Json
  $entry = $snapshot | Where-Object { $_.widgetId -eq $Widget } | Select-Object -First 1
  if ($entry -and $entry.webviewWindowId) {
    $Hwnd = [int]$entry.webviewWindowId
    $root = [System.Windows.Automation.AutomationElement]::FromHandle([IntPtr]::new($Hwnd))
  }
  Write-Output ("reopened widget: hwnd={0} offscreen={1}" -f $Hwnd, $root.Current.IsOffscreen)
}

function Find-ByName([string]$name) {
  $c = New-Object System.Windows.Automation.PropertyCondition(
    [System.Windows.Automation.AutomationElement]::NameProperty, $name)
  return $root.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $c)
}

if ($Tab) {
  $tabEl = Find-ByName $Tab
  if ($tabEl) {
    $tabEl.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
    Start-Sleep -Milliseconds 900
    Write-Output "tab selected: $Tab"
  } else {
    Write-Output "tab not found: $Tab"
  }
}

$win = New-Object Mouse+RECT
[Mouse]::GetWindowRect([IntPtr]::new($Hwnd), [ref]$win) | Out-Null

# Locate the button BEFORE scrolling: its rect tells us where the list actually
# is (the launcher window is a full-monitor transparent overlay, so the window
# centre is NOT the list).
# Choose only an element that is actually ON SCREEN: the list can be scrolled so
# far that the first match in the tree sits at a negative Y.
function Find-VisibleByName([string]$name) {
  $cond = New-Object System.Windows.Automation.PropertyCondition(
    [System.Windows.Automation.AutomationElement]::NameProperty, $name)
  $matches = $root.FindAll([System.Windows.Automation.TreeScope]::Descendants, $cond)
  foreach ($m in $matches) {
    $r = $m.Current.BoundingRectangle
    if (-not $m.Current.IsOffscreen -and $r.Width -gt 0 -and $r.Y -ge 0 -and $r.Y -lt 2100) {
      return $m
    }
  }
  return $null
}

if ($Wheel -ne 0) {
  # Wheel inside the PANEL, not the monitor-sized overlay: anchor on the tab
  # header and step down into the list.
  $anchor = if ($Tab) { Find-ByName $Tab } else { $null }
  if ($anchor) {
    $ar = $anchor.Current.BoundingRectangle
    $wx = [int]($ar.X + $ar.Width / 2)
    $wy = [int]($ar.Y + $ar.Height / 2 + 260)
  } else {
    $wx = [int](($win.Left + $win.Right) / 2)
    $wy = [int](($win.Top + $win.Bottom) / 2)
  }
  [Mouse]::WheelAt($wx, $wy, $Wheel)
  Start-Sleep -Milliseconds 700
  Write-Output "wheel $Wheel over ($wx,$wy)"
}

$targetEl = Find-VisibleByName $Target
if (-not $targetEl) { throw "no on-screen '$Target' button found" }

function Get-Rect([string]$n) {
  $el = Find-ByName $n
  if (-not $el) { return "" }
  $r = $el.Current.BoundingRectangle
  return ("{0}: ({1},{2}) {3}x{4}" -f $n, [int]$r.X, [int]$r.Y, [int]$r.Width, [int]$r.Height)
}
Write-Output ("layout before: " + (Get-Rect "Featured") + " | " + (Get-Rect "AI Apps") + " | " + (Get-Rect "Install"))

$rectBefore = $targetEl.Current.BoundingRectangle
$nameBefore = $targetEl.Current.Name
Write-Output ("before: '{0}' enabled={1} rect=({2},{3}) {4}x{5}" -f $nameBefore, $targetEl.Current.IsEnabled,
  [int]$rectBefore.X, [int]$rectBefore.Y, [int]$rectBefore.Width, [int]$rectBefore.Height)

$clickX = [int]($rectBefore.X + $rectBefore.Width / 2)
$clickY = [int]($rectBefore.Y + $rectBefore.Height / 2)
[Mouse]::Click($clickX, $clickY)
Start-Sleep -Milliseconds $SettleMs

# Re-resolve the SAME button: an unchanged rect + unchanged label means the
# click never reached it (or the handler ran and did nothing, which the caller
# distinguishes by the expected label).
$confirm = Find-ByName "Confirm uninstall"
if ($confirm) {
  $cr = $confirm.Current.BoundingRectangle
  Write-Output ("after:  confirm button rect=({0},{1}) moved=({2},{3})" -f [int]$cr.X, [int]$cr.Y,
    [int]($cr.X - $rectBefore.X), [int]($cr.Y - $rectBefore.Y))
} else {
  $again = Find-VisibleByName $Target
  if ($again) {
    $rectAfter = $again.Current.BoundingRectangle
    Write-Output ("after:  '{0}' rect=({1},{2})  moved=({3},{4})" -f $again.Current.Name,
      [int]$rectAfter.X, [int]$rectAfter.Y, [int]($rectAfter.X - $rectBefore.X), [int]($rectAfter.Y - $rectBefore.Y))
  } else {
    Write-Output "after:  no visible '$Target' or confirm button"
  }
}
Write-Output ("confirm-state present: {0}" -f ($confirm -ne $null))
Write-Output ("layout after:  " + (Get-Rect "Featured") + " | " + (Get-Rect "AI Apps") + " | " + (Get-Rect "Install"))
Write-Output ("clicked at ({0},{1})" -f $clickX, $clickY)
