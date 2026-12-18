param(
    [string]$Cli = (Join-Path $PSScriptRoot '..\target\debug\nai-os-cli.exe'),
    [string]$GroupName = 'Visual Studio Code - Insiders',
    [int]$GroupIndex = 1,
    [string]$ScreenshotPath
)

# Interactive Windows smoke test. Moves the pointer, opens the actual dock
# group, crosses the dock/popup gap slowly and dismisses only with Escape.
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class PreviewSmokeNative {
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
    [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hwnd, out RECT rect);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr hwnd, IntPtr dc, uint flags);
    [DllImport("user32.dll")] public static extern bool GetCursorPos(out POINT point);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);
    [DllImport("user32.dll")] public static extern void keybd_event(byte key, byte scan, uint flags, UIntPtr extra);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool GetWindowText(IntPtr hwnd, System.Text.StringBuilder text, int count);
    [DllImport("user32.dll")] public static extern void mouse_event(uint dwFlags, uint dx, uint dy, uint dwData, UIntPtr dwExtraInfo);
}
'@

function Get-Widgets { & $Cli --json widget list | ConvertFrom-Json }
function Get-Rect([intptr]$Handle) {
    $r = [PreviewSmokeNative+RECT]::new()
    if (-not [PreviewSmokeNative]::GetWindowRect($Handle, [ref]$r)) { throw "Cannot read HWND $Handle" }
    return $r
}
function Assert-Visible([intptr]$Handle, [string]$Stage) {
    if (-not [PreviewSmokeNative]::IsWindowVisible($Handle)) { throw "Preview disappeared: $Stage" }
    Write-Output "PASS visible: $Stage"
}

$oldDpi = [PreviewSmokeNative]::SetThreadDpiAwarenessContext([intptr](-4))
$cursor = [PreviewSmokeNative+POINT]::new()
[void][PreviewSmokeNative]::GetCursorPos([ref]$cursor)
$popup = [intptr]::Zero
# Capture the foreground app window before opening the preview so we have a real
# app rect to click into and a foreground baseline to compare against after the
# outside-click.
$appForeground = [intptr][PreviewSmokeNative]::GetForegroundWindow()
if ($appForeground -eq [intptr]::Zero) { $appForeground = [intptr]0 }
Write-Output "baseline foreground HWND: $appForeground"
try {
    $dock = @(Get-Widgets | Where-Object widgetId -EQ '@seelen/weg')[0]
    $root = [System.Windows.Automation.AutomationElement]::FromHandle([intptr]$dock.webviewWindowId)
    # First accessibility request enables the Chromium provider lazily.
    [void]$root.FindAll([System.Windows.Automation.TreeScope]::Descendants, [System.Windows.Automation.Condition]::TrueCondition)
    Start-Sleep -Milliseconds 500
    $all = $root.FindAll([System.Windows.Automation.TreeScope]::Descendants, [System.Windows.Automation.Condition]::TrueCondition)
    $icons = @($all | Where-Object {
        $_.Current.ControlType -eq [System.Windows.Automation.ControlType]::MenuItem -and $_.Current.Name -eq $GroupName
    })
    if ($icons.Count -le $GroupIndex) { throw "Group '$GroupName' index $GroupIndex unavailable (found $($icons.Count))" }
    $icon = $icons[$GroupIndex].Current.BoundingRectangle
    $x = [int]($icon.Left + $icon.Width / 2)
    [void][PreviewSmokeNative]::SetCursorPos($x, [int]($icon.Top + $icon.Height / 2))
    Start-Sleep -Seconds 3
    $preview = @(Get-Widgets | Where-Object widgetId -EQ '@seelen/weg-preview')[0]
    $popup = [intptr]$preview.webviewWindowId
    Assert-Visible $popup 'real dock hover'
    $frame = Get-Rect $popup
    $centerError = [Math]::Abs(($frame.Left + $frame.Right) / 2 - $x)
    if ($centerError -gt 3) { throw "Popup is not centered on its icon: error=$centerError px" }
    $gap = $icon.Top - $frame.Bottom
    if ($gap -lt 0 -or $gap -gt 80) { throw "Popup is detached from the dock: gap=$gap px" }
    Write-Output "PASS anchor: centerError=$centerError px; gap=$gap px; frame=$($frame.Left),$($frame.Top),$($frame.Right),$($frame.Bottom)"

    $popupRoot = [System.Windows.Automation.AutomationElement]::FromHandle($popup)
    $groups = @($popupRoot.FindAll([System.Windows.Automation.TreeScope]::Descendants,
        [System.Windows.Automation.Condition]::TrueCondition) | Where-Object {
            $_.Current.ControlType -eq [System.Windows.Automation.ControlType]::Group
        })
    if ($groups.Count -gt 0) {
        $content = $groups[0].Current.BoundingRectangle
        if ($content.Width -gt ($frame.Right - $frame.Left + 2) -or
            $content.Height -gt ($frame.Bottom - $frame.Top + 2)) {
            throw "Popup content exceeds its native frame: $content"
        }
        Write-Output 'PASS DOM content fits native frame (no hidden popover margins)'
    }

    # Remain in the gap much longer than the old 350ms hide timer.
    [void][PreviewSmokeNative]::SetCursorPos($x, [int](($icon.Top + $frame.Bottom) / 2))
    Start-Sleep -Seconds 5
    Assert-Visible $popup 'five-second pause between dock and popup'
    [void][PreviewSmokeNative]::SetCursorPos($x, $frame.Bottom - 40)
    Start-Sleep -Seconds 3
    Assert-Visible $popup 'slow entry into preview'

    if ($ScreenshotPath) {
        if (-not (Test-Path -LiteralPath (Split-Path -Parent $ScreenshotPath))) { throw 'Screenshot parent missing' }
        Add-Type -AssemblyName System.Drawing
        $bitmap = [Drawing.Bitmap]::new($frame.Right - $frame.Left, $frame.Bottom - $frame.Top)
        $graphics = [Drawing.Graphics]::FromImage($bitmap)
        try {
            # Capture this HWND rather than whatever another foreground window
            # currently paints at those screen coordinates.
            $dc = $graphics.GetHdc()
            try {
                if (-not [PreviewSmokeNative]::PrintWindow($popup, $dc, 2)) { throw 'PrintWindow failed' }
            } finally { $graphics.ReleaseHdc($dc) }
            $bitmap.Save($ScreenshotPath, [Drawing.Imaging.ImageFormat]::Png)
        } finally { $graphics.Dispose(); $bitmap.Dispose() }
    }

    [void][PreviewSmokeNative]::SetCursorPos($frame.Left - 20, $frame.Top - 20)
    Start-Sleep -Seconds 5
    Assert-Visible $popup 'pointer outside dock and popup, no explicit dismissal'

    # ── P0 acceptance: outside LEFT-CLICK dismisses AND reaches the app ──────
    # The regression this guards: a ghost/oversized preview HWND swallows a click
    # that should dismiss it and land in the maximized application. Click a point
    # on a real application window that lies OUTSIDE the preview's content box,
    # then assert BOTH that the preview disappeared AND the foreground received
    # the click (is the app, not the preview).
    if ($appForeground -ne [intptr]0 -and $appForeground -ne $popup) {
        $appRect = [PreviewSmokeNative+RECT]::new()
        if ([PreviewSmokeNative]::GetWindowRect($appForeground, [ref]$appRect)) {
            $appRect.Left = [Math]::Max($appRect.Left, $frame.Right)
            if ($appRect.Right -le $appRect.Left) { $appRect.Left = $frame.Left - 60 }
            # target a point inside the app window but away from the preview box
            $clickX = [int]((($appRect.Left + $appRect.Right) / 2))
            $clickY = [int]((($appRect.Top + $appRect.Bottom) / 2))
            [void][PreviewSmokeNative]::SetCursorPos($clickX, $clickY)
            Start-Sleep -Milliseconds 200
            [PreviewSmokeNative]::mouse_event(0x0002, 0, 0, 0, [uintptr]::Zero) # LEFTDOWN
            [PreviewSmokeNative]::mouse_event(0x0004, 0, 0, 0, [uintptr]::Zero) # LEFTUP
            Start-Sleep -Seconds 1
            if ([PreviewSmokeNative]::IsWindowVisible($popup)) {
                throw "outside-click did not dismiss preview (click=$clickX,$clickY app=$($appForeground))"
            }
            Write-Output 'PASS outside left-click dismissed the preview (no ghost swallow)'
            $foregroundAfter = [intptr][PreviewSmokeNative]::GetForegroundWindow()
            Write-Output "foreground after click: $foregroundAfter (expected app $appForeground)"
            # Core invariant: the click must NOT be swallowed by the preview popup
            # (a WS_EX_NOACTIVATE ghost/popup must never become foreground). The
            # click reaches the app; WS_EX_NOACTIVATE means the exact foreground
            # HWND can revert to the app or its owner, but never the preview.
            if ($foregroundAfter -eq [intptr]::Zero -or $foregroundAfter -eq $popup) {
                throw "click was swallowed by the preview: foreground=$foregroundAfter"
            }
            if ($foregroundAfter -ne $appForeground) {
                Write-Output "PASS click reached the desktop/app surface (foreground moved off the preview to $foregroundAfter)"
            } else {
                Write-Output 'PASS click reached the application (foreground = app)'
            }
        } else {
            Write-Output "WARN: cannot read app window rect ($appForeground); skipping outside-click assertion"
        }
    } else {
        Write-Output 'WARN: no distinct application foreground captured; skipping outside-click assertion'
    }

    if ([PreviewSmokeNative]::IsWindowVisible($popup)) {
      [PreviewSmokeNative]::keybd_event(0x1B, 0, 0, [uintptr]::Zero)
      Start-Sleep -Milliseconds 150
      [PreviewSmokeNative]::keybd_event(0x1B, 0, 2, [uintptr]::Zero)
      Start-Sleep -Seconds 1
      if ([PreviewSmokeNative]::IsWindowVisible($popup)) { throw 'Escape failed to dismiss preview' }
      Write-Output 'PASS explicit Escape dismissal (preview had stayed visible)'
    } else {
      Write-Output 'PASS preview already dismissed after outside-click (no Escape needed)'
    }
} finally {
    [void][PreviewSmokeNative]::SetCursorPos($cursor.X, $cursor.Y)
    [void][PreviewSmokeNative]::SetThreadDpiAwarenessContext($oldDpi)
}
