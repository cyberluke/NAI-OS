# diagnose-taskbar-state.ps1 — report (and optionally restore) the native Windows taskbar.
#
# NAI OS hides `Shell_TrayWnd` / `Shell_SecondaryTrayWnd` while it runs. A shell
# that is force-killed (crash, taskkill, MSIX update) skips its restore path, so
# the desktop can be left with no taskbar at all. This probe shows the real
# window state plus the durable hide marker, and can force the same restore the
# service performs on boot.
#
#   pwsh ./scripts/diagnose-taskbar-state.ps1           # report only
#   pwsh ./scripts/diagnose-taskbar-state.ps1 -Restore  # force-restore via the service, then report
#   pwsh ./scripts/diagnose-taskbar-state.ps1 -ForceShow # restore directly (works with no service)
param(
    [switch]$Restore,
    [switch]$ForceShow
)

$ErrorActionPreference = 'Stop'

if (-not ('NativeTaskbarProbe' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;

public static class NativeTaskbarProbe
{
    private delegate bool EnumWindowsProc(IntPtr hWnd, IntPtr lParam);

    [DllImport("user32.dll")]
    private static extern bool EnumWindows(EnumWindowsProc callback, IntPtr lParam);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern int GetClassNameW(IntPtr hWnd, StringBuilder text, int count);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern int GetWindowTextW(IntPtr hWnd, StringBuilder text, int count);

    [DllImport("user32.dll")]
    private static extern bool IsWindowVisible(IntPtr hWnd);

    public static List<string> Report()
    {
        var rows = new List<string>();
        ForEachTaskbar(hWnd =>
        {
            var className = new StringBuilder(256);
            GetClassNameW(hWnd, className, className.Capacity);
            var title = new StringBuilder(256);
            GetWindowTextW(hWnd, title, title.Capacity);
            rows.Add(String.Format(
                "hwnd=0x{0:X} class={1} visible={2} title='{3}'",
                hWnd.ToInt64(), className.ToString(), IsWindowVisible(hWnd), title.ToString()));
        });
        return rows;
    }

    // Direct restore that needs neither the service nor IPC: clears the
    // auto-hide bit (ABM_SETSTATE) and shows every native taskbar. This is the
    // bootstrap path for a package that predates the `restore-taskbar` command.
    public static int ForceShow()
    {
        int shown = 0;
        ForEachTaskbar(hWnd =>
        {
            var data = new APPBARDATA();
            data.cbSize = (uint)Marshal.SizeOf(typeof(APPBARDATA));
            data.hWnd = hWnd;
            data.lParam = (IntPtr)ABS_ALWAYSONTOP;
            SHAppBarMessage(ABM_SETSTATE, ref data);
            ShowWindow(hWnd, SW_SHOWNORMAL);
            shown++;
        });
        return shown;
    }

    private static void ForEachTaskbar(Action<IntPtr> action)
    {
        EnumWindows((hWnd, lParam) =>
        {
            var className = new StringBuilder(256);
            GetClassNameW(hWnd, className, className.Capacity);
            var name = className.ToString();
            if (name == "Shell_TrayWnd" || name == "Shell_SecondaryTrayWnd")
            {
                action(hWnd);
            }
            return true;
        }, IntPtr.Zero);
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct RECT
    {
        public int left;
        public int top;
        public int right;
        public int bottom;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct APPBARDATA
    {
        public uint cbSize;
        public IntPtr hWnd;
        public uint uCallbackMessage;
        public uint uEdge;
        public RECT rc;
        public IntPtr lParam;
    }

    private const uint ABM_SETSTATE = 0xA;
    private const int ABS_ALWAYSONTOP = 0x2;
    private const int SW_SHOWNORMAL = 1;

    [DllImport("shell32.dll")]
    private static extern UIntPtr SHAppBarMessage(uint dwMessage, ref APPBARDATA pData);

    [DllImport("user32.dll")]
    private static extern bool ShowWindow(IntPtr hWnd, int nCmdShow);
}
'@
}

function Show-TaskbarState {
    $rows = [NativeTaskbarProbe]::Report()
    if ($rows.Count -eq 0) {
        Write-Output 'native taskbar: NOT FOUND (explorer not running?)'
    }
    foreach ($row in $rows) {
        Write-Output "native taskbar: $row"
    }
    # An MSIX-packaged process may see its AppData writes redirected into the
    # package's LocalCache, so check both the real and the packaged path.
    $markers = @(Join-Path $env:LOCALAPPDATA 'NAI\OS\state\native-taskbar-hidden')
    $packages = Join-Path $env:LOCALAPPDATA 'Packages'
    if (Test-Path -LiteralPath $packages) {
        $markers += Get-ChildItem -LiteralPath $packages -Directory -Filter 'NAI.NAIOS_*' -ErrorAction SilentlyContinue |
            ForEach-Object { Join-Path $_.FullName 'LocalCache\Local\NAI\OS\state\native-taskbar-hidden' }
    }
    $found = $markers | Where-Object { Test-Path -LiteralPath $_ }
    if ($found) {
        foreach ($marker in $found) {
            Write-Output "hide marker:    present ($marker)"
            Get-Content -LiteralPath $marker | ForEach-Object { Write-Output "  $_" }
        }
    } else {
        Write-Output 'hide marker:    absent'
    }
}

Show-TaskbarState

if ($Restore) {
    $service = Join-Path $env:LOCALAPPDATA 'Microsoft\WindowsApps\nai-os-service.exe'
    if (-not (Test-Path -LiteralPath $service)) {
        throw "service alias not found at $service; cannot force-restore (use -ForceShow)"
    }
    Write-Output "restoring via:  $service restore-taskbar"
    & $service restore-taskbar
    Start-Sleep -Milliseconds 300
    Show-TaskbarState
}

if ($ForceShow) {
    $shown = [NativeTaskbarProbe]::ForceShow()
    Write-Output "force-show:     showed $shown taskbar window(s)"
    Start-Sleep -Milliseconds 300
    Show-TaskbarState
}
