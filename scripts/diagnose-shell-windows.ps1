# diagnose-shell-windows.ps1 — inspect live NAI-OS HWNDs, Win32 styles, cloaking,
# and visible secondary-monitor windows so non-client frame / border issues can be
# pinpointed directly from live OS window state.
$ErrorActionPreference = 'Stop'

if (-not ('ShellWindowProbe' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;

public static class ShellWindowProbe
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

    [DllImport("user32.dll")]
    private static extern int GetWindowLongW(IntPtr hWnd, int nIndex);

    [DllImport("user32.dll")]
    private static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint pid);

    [DllImport("user32.dll")]
    private static extern bool GetWindowRect(IntPtr hWnd, out RECT rect);

    [DllImport("dwmapi.dll")]
    private static extern int DwmGetWindowAttribute(IntPtr hwnd, uint dwAttribute, out int pvAttribute, uint cbAttribute);

    [StructLayout(LayoutKind.Sequential)]
    public struct RECT
    {
        public int Left, Top, Right, Bottom;
    }

    public static List<string> Inspect(int naiPid)
    {
        var rows = new List<string>();
        int z = 0;
        EnumWindows((hWnd, lParam) =>
        {
            uint pid = 0;
            GetWindowThreadProcessId(hWnd, out pid);
            var cls = new StringBuilder(256);
            GetClassNameW(hWnd, cls, cls.Capacity);
            var title = new StringBuilder(256);
            GetWindowTextW(hWnd, title, title.Capacity);
            RECT r;
            GetWindowRect(hWnd, out r);
            bool vis = IsWindowVisible(hWnd);
            int style = GetWindowLongW(hWnd, -16);
            int ex = GetWindowLongW(hWnd, -20);
            int cloaked = 0;
            DwmGetWindowAttribute(hWnd, 14, out cloaked, 4);

            bool onSecondary = r.Right > 3840;
            if (pid == naiPid || (vis && onSecondary) || cls.ToString() == "NaiDwmPreviewHost")
            {
                bool hasCap = (style & 0x00C00000) == 0x00C00000;
                bool hasBorder = (style & 0x00800000) != 0;
                bool hasDlgFrame = (style & 0x00400000) != 0;
                bool hasThick = (style & 0x00040000) != 0;
                bool hasSysMenu = (style & 0x00080000) != 0;
                rows.Add(String.Format(
                    "z={0,3} pid={1,6} hwnd=0x{2:X8} vis={3,-5} clk={4} cap={5,-5} brd={6,-5} dlg={7,-5} thk={8,-5} sys={9,-5} st=0x{10:X8} ex=0x{11:X8} rect=({12},{13},{14},{15}) cls={16} title=\"{17}\"",
                    z, pid, hWnd.ToInt64(), vis, cloaked, hasCap, hasBorder, hasDlgFrame, hasThick, hasSysMenu,
                    style, ex, r.Left, r.Top, r.Right, r.Bottom, cls.ToString(), title.ToString()));
            }
            z++;
            return true;
        }, IntPtr.Zero);
        return rows;
    }
}
'@
}

$nai = Get-Process -Name "NAI-OS" -ErrorAction SilentlyContinue | Select-Object -First 1
$naiPid = if ($nai) { $nai.Id } else { 0 }
Write-Output "NAI-OS PID: $naiPid"
[ShellWindowProbe]::Inspect($naiPid) | ForEach-Object { $_ }
