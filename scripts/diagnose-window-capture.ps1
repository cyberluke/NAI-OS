<#
.SYNOPSIS
  Reports the facts that decide HOW a window can be captured without the
  Windows 11 yellow privacy border.

.DESCRIPTION
  Windows.Graphics.Capture always draws the yellow capture border unless the
  app holds the restricted `graphicsCaptureWithoutBorder` capability AND the
  user granted borderless access (GraphicsCaptureAccess.RequestAccessAsync).
  NAI OS holds neither, so WGC is never a borderless option: the only
  borderless window pixel sources are
    - PrintWindow (PW_RENDERFULLCONTENT), which needs a redirection surface, and
    - a GDI BitBlt of the composed desktop cropped to the window rect, which
      needs the window to be visible on screen and not covered by another app.

  This script prints, per top-level window: whether it exposes a redirection
  surface, whether it is cloaked/minimized, its physical frame bounds, and an
  occlusion map (9 sample points resolved through WindowFromPoint + GA_ROOT).
  That is exactly the input the capture provider chain needs, so the numbers
  printed here explain why a given window falls back to which provider.

.EXAMPLE
  pwsh -NoProfile -File scripts/diagnose-window-capture.ps1
  pwsh -NoProfile -File scripts/diagnose-window-capture.ps1 -OnlyForeground
#>
param(
  [switch]$OnlyForeground,
  [string]$TitleMatch = ""
)

Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;

public static class WinCap {
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
  [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }

  // Without this the process is DPI-virtualized: GetWindowRect returns logical
  // pixels while DWM/WindowFromPoint use physical ones, so every sample misses.
  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr context);

  public static void MakeDpiAware() {
    // DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2
    SetProcessDpiAwarenessContext(new IntPtr(-4));
  }

  public delegate bool EnumWindowsProc(IntPtr hWnd, IntPtr lParam);

  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumWindowsProc cb, IntPtr lParam);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hWnd);
  [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr hWnd);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint pid);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr hWnd, StringBuilder text, int count);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassNameW(IntPtr hWnd, StringBuilder text, int count);
  [DllImport("user32.dll")] public static extern IntPtr GetWindowLongPtrW(IntPtr hWnd, int index);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hWnd, out RECT rect);
  [DllImport("user32.dll")] public static extern IntPtr WindowFromPoint(POINT point);
  [DllImport("user32.dll")] public static extern IntPtr GetAncestor(IntPtr hWnd, uint flags);
  [DllImport("dwmapi.dll")] public static extern int DwmGetWindowAttribute(IntPtr hWnd, int attr, out RECT value, int size);
  [DllImport("dwmapi.dll")] public static extern int DwmGetWindowAttribute(IntPtr hWnd, int attr, out int value, int size);

  public const int GWL_EXSTYLE = -20;
  public const long WS_EX_NOREDIRECTIONBITMAP = 0x00200000;
  public const int DWMWA_EXTENDED_FRAME_BOUNDS = 9;
  public const int DWMWA_CLOAKED = 14;
  public const uint GA_ROOT = 2;

  public static bool Cloaked(IntPtr h) {
    int value;
    if (DwmGetWindowAttribute(h, DWMWA_CLOAKED, out value, sizeof(int)) != 0) return false;
    return value != 0;
  }

  public static bool NoRedirectionSurface(IntPtr h) {
    long ex = GetWindowLongPtrW(h, GWL_EXSTYLE).ToInt64();
    return (ex & WS_EX_NOREDIRECTIONBITMAP) != 0;
  }

  public static RECT FrameBounds(IntPtr h) {
    RECT r;
    if (DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS, out r, Marshal.SizeOf(typeof(RECT))) != 0) {
      GetWindowRect(h, out r);
    }
    return r;
  }

  public static string Coverage(IntPtr h, RECT r) {
    // 3x3 sample grid at 1/6, 3/6, 5/6 of the frame: away from rounded
    // corners and resize borders, where WindowFromPoint is reliable.
    var hits = new Dictionary<string, int>();
    int self = 0, total = 0;
    for (int iy = 1; iy <= 5; iy += 2) {
      for (int ix = 1; ix <= 5; ix += 2) {
        int x = r.Left + (r.Right - r.Left) * ix / 6;
        int y = r.Top + (r.Bottom - r.Top) * iy / 6;
        IntPtr at = WindowFromPoint(new POINT { X = x, Y = y });
        IntPtr root = at == IntPtr.Zero ? IntPtr.Zero : GetAncestor(at, GA_ROOT);
        total++;
        if (root == h) { self++; continue; }
        string key = root == IntPtr.Zero ? "<desktop>" : Describe(root);
        hits[key] = hits.TryGetValue(key, out int n) ? n + 1 : 1;
      }
    }
    var sb = new StringBuilder();
    sb.Append(self).Append('/').Append(total).Append(" self");
    foreach (var kv in hits) sb.Append("; ").Append(kv.Value).Append("x ").Append(kv.Key);
    return sb.ToString();
  }

  public static string Describe(IntPtr h) {
    var cls = new StringBuilder(256);
    GetClassNameW(h, cls, cls.Capacity);
    uint pid;
    GetWindowThreadProcessId(h, out pid);
    string exe = "";
    try { exe = System.Diagnostics.Process.GetProcessById((int)pid).ProcessName; } catch { }
    return exe + ":" + cls;
  }

  public static List<string> Report(bool onlyForeground, string titleMatch) {
    var lines = new List<string>();
    IntPtr fg = GetForegroundWindow();
    EnumWindows((h, l) => {
      if (!IsWindowVisible(h)) return true;
      if (onlyForeground && h != fg) return true;
      var title = new StringBuilder(512);
      GetWindowTextW(h, title, title.Capacity);
      if (title.Length == 0) return true;
      if (titleMatch.Length > 0 && title.ToString().IndexOf(titleMatch, StringComparison.OrdinalIgnoreCase) < 0) return true;
      RECT outer;
      GetWindowRect(h, out outer);
      RECT frame = FrameBounds(h);
      int w = frame.Right - frame.Left, ht = frame.Bottom - frame.Top;
      if (w <= 0 || ht <= 0) return true;
      uint pid;
      GetWindowThreadProcessId(h, out pid);
      lines.Add(String.Format(
        "hwnd=0x{0:x} pid={1} fg={2} cloak={3} iconic={4} noredir={5} rect=({6},{7})-({8},{9}) frame={10}x{11}\n    exe={12} title=\"{13}\"\n    coverage: {14}",
        h.ToInt64(), pid, h == fg ? "YES" : "no", Cloaked(h) ? "YES" : "no", IsIconic(h) ? "YES" : "no",
        NoRedirectionSurface(h) ? "YES" : "no",
        outer.Left, outer.Top, outer.Right, outer.Bottom, w, ht,
        Describe(h), title, Coverage(h, frame)));
      return true;
    }, IntPtr.Zero);
    return lines;
  }
}
'@

[WinCap]::MakeDpiAware()
$lines = [WinCap]::Report($OnlyForeground.IsPresent, $TitleMatch)
$lines | ForEach-Object { Write-Output $_ }
Write-Output ""
Write-Output ("windows reported: {0}" -f $lines.Count)
