<#
.SYNOPSIS
  Probes the two BORDERLESS window pixel sources for a window: PrintWindow
  (PW_RENDERFULLCONTENT) and a GDI BitBlt of the composed desktop cropped to the
  window rect.

.DESCRIPTION
  Windows 11 always draws the yellow capture border for Windows.Graphics.Capture
  unless the app holds the restricted `graphicsCaptureWithoutBorder` capability
  and the user granted borderless access — NAI OS holds neither, so WGC is not a
  borderless option at all. What remains is PrintWindow and a desktop BitBlt.

  The previews pipeline used to skip PrintWindow whenever the window carried
  WS_EX_NOREDIRECTIONBITMAP (Chromium/Electron: VS Code, Chrome) and fell back to
  WGC, which is exactly where the border came from. This probe measures whether
  PrintWindow actually works for those windows anyway, and what a desktop crop
  would look like, so the provider order is decided on evidence.

.EXAMPLE
  pwsh -NoProfile -File scripts/diagnose-printwindow.ps1 -TitleMatch "InsiderV4"
  pwsh -NoProfile -File scripts/diagnose-printwindow.ps1 -Hwnd 0x8069e -OutDir $env:TEMP
#>
param(
  [string]$TitleMatch = "",
  [string]$Hwnd = "",
  [string]$OutDir = "$env:TEMP\nai-capture-probe",
  # Optional widget id to trigger through the NAI OS CLI right before capturing.
  # Trigger + capture must happen in ONE process: transient popups hide on focus
  # loss, so a second pwsh startup loses the frame.
  [string]$TriggerWidget = "",
  [int]$DelayMs = 900,
  [string]$Cli = ""
)

Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;

public static class WinPw {
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
  [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
  public delegate bool EnumWindowsProc(IntPtr hWnd, IntPtr lParam);

  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr context);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumWindowsProc cb, IntPtr lParam);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hWnd);
  [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr hWnd);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr hWnd, StringBuilder text, int count);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassNameW(IntPtr hWnd, StringBuilder text, int count);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint pid);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hWnd, out RECT rect);
  [DllImport("user32.dll")] public static extern IntPtr GetWindowLongPtrW(IntPtr hWnd, int index);
  [DllImport("user32.dll")] public static extern IntPtr WindowFromPoint(POINT point);
  [DllImport("user32.dll")] public static extern IntPtr GetAncestor(IntPtr hWnd, uint flags);
  [DllImport("user32.dll")] public static extern IntPtr GetDC(IntPtr hWnd);
  [DllImport("user32.dll")] public static extern int ReleaseDC(IntPtr hWnd, IntPtr hdc);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr hWnd, IntPtr hdc, uint flags);
  [DllImport("gdi32.dll")] public static extern IntPtr CreateCompatibleDC(IntPtr hdc);
  [DllImport("gdi32.dll")] public static extern IntPtr CreateCompatibleBitmap(IntPtr hdc, int w, int h);
  [DllImport("gdi32.dll")] public static extern IntPtr SelectObject(IntPtr hdc, IntPtr obj);
  [DllImport("gdi32.dll")] public static extern bool DeleteObject(IntPtr obj);
  [DllImport("gdi32.dll")] public static extern bool DeleteDC(IntPtr hdc);
  [DllImport("gdi32.dll")] public static extern bool BitBlt(IntPtr dst, int x, int y, int w, int h, IntPtr src, int sx, int sy, uint rop);
  [DllImport("gdi32.dll")] public static extern int GetDIBits(IntPtr hdc, IntPtr bmp, uint start, uint lines, byte[] bits, ref BITMAPINFO bmi, uint usage);
  [DllImport("dwmapi.dll")] public static extern int DwmGetWindowAttribute(IntPtr hWnd, int attr, out RECT value, int size);
  [DllImport("dwmapi.dll")] public static extern int DwmGetWindowAttribute(IntPtr hWnd, int attr, out int value, int size);
  [DllImport("user32.dll")] public static extern int GetSystemMetrics(int index);

  [StructLayout(LayoutKind.Sequential)]
  public struct BITMAPINFOHEADER {
    public uint biSize; public int biWidth; public int biHeight; public ushort biPlanes; public ushort biBitCount;
    public uint biCompression; public uint biSizeImage; public int biXPelsPerMeter; public int biYPelsPerMeter;
    public uint biClrUsed; public uint biClrImportant;
  }
  [StructLayout(LayoutKind.Sequential)]
  public struct BITMAPINFO { public BITMAPINFOHEADER bmiHeader; public uint bmiColors; }

  public const uint PW_RENDERFULLCONTENT = 0x2;
  public const uint SRCCOPY = 0x00CC0020;
  public const int DWMWA_EXTENDED_FRAME_BOUNDS = 9;
  public const int DWMWA_CLOAKED = 14;
  public const uint GA_ROOT = 2;
  public const int SM_XVIRTUALSCREEN = 76, SM_YVIRTUALSCREEN = 77, SM_CXVIRTUALSCREEN = 78, SM_CYVIRTUALSCREEN = 79;

  public static bool Cloaked(IntPtr h) {
    int value;
    if (DwmGetWindowAttribute(h, DWMWA_CLOAKED, out value, sizeof(int)) != 0) return false;
    return value != 0;
  }
  public static bool NoRedir(IntPtr h) { return (GetWindowLongPtrW(h, -20).ToInt64() & 0x00200000L) != 0; }
  public static RECT Frame(IntPtr h) {
    RECT r;
    if (DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS, out r, Marshal.SizeOf(typeof(RECT))) != 0) GetWindowRect(h, out r);
    return r;
  }
  public static string Exe(IntPtr h) {
    uint pid; GetWindowThreadProcessId(h, out pid);
    try { return System.Diagnostics.Process.GetProcessById((int)pid).ProcessName; } catch { return "?"; }
  }
  public static string Class(IntPtr h) {
    var sb = new StringBuilder(256); GetClassNameW(h, sb, sb.Capacity); return sb.ToString();
  }
  public static string Title(IntPtr h) {
    var sb = new StringBuilder(512); GetWindowTextW(h, sb, sb.Capacity); return sb.ToString();
  }

  public class Probe {
    public string Kind;
    public bool Ok;
    public int Width, Height;
    public double VisibleRatio;
    public double DistinctColors;
    public string Error;
    public byte[] Bgra; // top-down BGRA
  }

  static Probe Shot(IntPtr hwnd, bool printWindow, RECT rect) {
    var probe = new Probe { Kind = printWindow ? "PrintWindow(PW_RENDERFULLCONTENT)" : "BitBlt(desktop)" };
    int w = rect.Right - rect.Left, h = rect.Bottom - rect.Top;
    if (w <= 0 || h <= 0) { probe.Error = "empty rect"; return probe; }
    probe.Width = w; probe.Height = h;
    IntPtr screen = GetDC(IntPtr.Zero);
    if (screen == IntPtr.Zero) { probe.Error = "GetDC failed"; return probe; }
    IntPtr mem = CreateCompatibleDC(screen);
    IntPtr bmp = CreateCompatibleBitmap(screen, w, h);
    if (mem == IntPtr.Zero || bmp == IntPtr.Zero) { probe.Error = "GDI alloc failed"; return probe; }
    IntPtr old = SelectObject(mem, bmp);
    bool drew;
    if (printWindow) {
      drew = PrintWindow(hwnd, mem, PW_RENDERFULLCONTENT);
      if (!drew) probe.Error = "PrintWindow returned false";
    } else {
      drew = BitBlt(mem, 0, 0, w, h, screen, rect.Left, rect.Top, SRCCOPY);
      if (!drew) probe.Error = "BitBlt returned false";
    }
    SelectObject(mem, old);
    var bmi = new BITMAPINFO();
    bmi.bmiHeader.biSize = (uint)Marshal.SizeOf(typeof(BITMAPINFOHEADER));
    bmi.bmiHeader.biWidth = w;
    bmi.bmiHeader.biHeight = -h; // top-down
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = 0; // BI_RGB
    var buf = new byte[w * h * 4];
    int lines = GetDIBits(mem, bmp, 0, (uint)h, buf, ref bmi, 0);
    DeleteObject(bmp);
    DeleteDC(mem);
    ReleaseDC(IntPtr.Zero, screen);
    if (lines == 0) { probe.Error = (probe.Error ?? "") + " GetDIBits failed"; return probe; }
    probe.Ok = drew;
    probe.Bgra = buf;
    long visible = 0, total = 0;
    var colors = new HashSet<int>();
    for (int i = 0; i < buf.Length; i += 4) {
      total++;
      if (buf[i] > 8 || buf[i + 1] > 8 || buf[i + 2] > 8) visible++;
      if (colors.Count < 4096) colors.Add(buf[i] | (buf[i + 1] << 8) | (buf[i + 2] << 16));
    }
    probe.VisibleRatio = total == 0 ? 0 : (double)visible / total;
    probe.DistinctColors = colors.Count;
    return probe;
  }

  static readonly uint[] CrcTable = BuildCrcTable();
  static uint[] BuildCrcTable() {
    var table = new uint[256];
    for (uint n = 0; n < 256; n++) {
      uint c = n;
      for (int k = 0; k < 8; k++) c = (c & 1) != 0 ? 0xEDB88320u ^ (c >> 1) : c >> 1;
      table[n] = c;
    }
    return table;
  }
  static uint Crc(byte[] data) {
    uint c = 0xFFFFFFFFu;
    foreach (var b in data) c = CrcTable[(c ^ b) & 0xFF] ^ (c >> 8);
    return c ^ 0xFFFFFFFFu;
  }
  static void WriteChunk(System.IO.Stream s, string type, byte[] payload) {
    var data = new byte[4 + payload.Length];
    System.Text.Encoding.ASCII.GetBytes(type, 0, 4, data, 0);
    System.Buffer.BlockCopy(payload, 0, data, 4, payload.Length);
    var len = BitConverter.GetBytes(payload.Length);
    if (BitConverter.IsLittleEndian) Array.Reverse(len);
    s.Write(len, 0, 4);
    s.Write(data, 0, data.Length);
    var crc = BitConverter.GetBytes(Crc(data));
    if (BitConverter.IsLittleEndian) Array.Reverse(crc);
    s.Write(crc, 0, 4);
  }
  /// PNG writer (BGRA top-down in, RGBA PNG out) with no System.Drawing dependency.
  public static void WritePng(byte[] bgra, int w, int h, string path) {
    using (var fs = System.IO.File.Create(path)) {
      fs.Write(new byte[] { 137, 80, 78, 71, 13, 10, 26, 10 }, 0, 8);
      var ihdr = new byte[13];
      var bw = BitConverter.GetBytes(w); var bh = BitConverter.GetBytes(h);
      if (BitConverter.IsLittleEndian) { Array.Reverse(bw); Array.Reverse(bh); }
      System.Buffer.BlockCopy(bw, 0, ihdr, 0, 4);
      System.Buffer.BlockCopy(bh, 0, ihdr, 4, 4);
      ihdr[8] = 8; ihdr[9] = 6; // 8-bit RGBA
      WriteChunk(fs, "IHDR", ihdr);
      using (var raw = new System.IO.MemoryStream()) {
        for (int y = 0; y < h; y++) {
          raw.WriteByte(0); // filter: none
          int row = y * w * 4;
          for (int x = 0; x < w * 4; x += 4) {
            raw.WriteByte(bgra[row + x + 2]);
            raw.WriteByte(bgra[row + x + 1]);
            raw.WriteByte(bgra[row + x]);
            raw.WriteByte(255);
          }
        }
        using (var z = new System.IO.MemoryStream()) {
          using (var zs = new System.IO.Compression.ZLibStream(z, System.IO.Compression.CompressionLevel.Fastest, true)) {
            var bytes = raw.ToArray();
            zs.Write(bytes, 0, bytes.Length);
          }
          WriteChunk(fs, "IDAT", z.ToArray());
        }
      }
      WriteChunk(fs, "IEND", new byte[0]);
    }
  }

  public static List<string> Run(string titleMatch, string hwndText, string outDir) {
    var results = new List<string>();
    var targets = new List<IntPtr>();
    if (hwndText.Length > 0) {
      long v = Convert.ToInt64(hwndText.Replace("0x", ""), 16);
      targets.Add(new IntPtr(v));
    } else {
      EnumWindows((h, l) => {
        if (!IsWindowVisible(h) || IsIconic(h)) return true;
        var t = Title(h);
        if (t.Length == 0) return true;
        if (titleMatch.Length > 0 && t.IndexOf(titleMatch, StringComparison.OrdinalIgnoreCase) < 0) return true;
        targets.Add(h);
        return true;
      }, IntPtr.Zero);
    }
    System.IO.Directory.CreateDirectory(outDir);
    foreach (var h in targets) {
      RECT outer; GetWindowRect(h, out outer);
      RECT frame = Frame(h);
      results.Add(String.Format("hwnd=0x{0:x} exe={1} class={2} noredir={3} cloak={4}",
        h.ToInt64(), Exe(h), Class(h), NoRedir(h) ? "YES" : "no", Cloaked(h) ? "YES" : "no"));
      results.Add(String.Format("  title=\"{0}\"", Title(h)));
      results.Add(String.Format("  outer=({0},{1})-({2},{3}) {4}x{5}  frame={6}x{7}",
        outer.Left, outer.Top, outer.Right, outer.Bottom, outer.Right - outer.Left, outer.Bottom - outer.Top,
        frame.Right - frame.Left, frame.Bottom - frame.Top));
      foreach (var pw in new[] { true, false }) {
        var p = Shot(h, pw, outer);
        string path = System.IO.Path.Combine(outDir, String.Format("{0:x}-{1}.png", h.ToInt64(), pw ? "printwindow" : "desktop"));
        if (p.Bgra != null) WritePng(p.Bgra, p.Width, p.Height, path);
        results.Add(String.Format("  {0}: ok={1} {2}x{3} visible={4:P1} distinctColors={5}{6} -> {7}",
          p.Kind, p.Ok, p.Width, p.Height, p.VisibleRatio, p.DistinctColors,
          p.Error == null ? "" : " err=" + p.Error, path));
      }
    }
    return results;
  }
}
'@

[WinPw]::SetProcessDpiAwarenessContext([IntPtr](-4)) | Out-Null

if ($TriggerWidget) {
  if (-not $Cli) {
    $repo = Split-Path -Parent $PSScriptRoot
    $Cli = Join-Path $repo "target\x86_64-pc-windows-msvc\release\nai-os-cli.exe"
  }
  Write-Output "triggering $TriggerWidget via $Cli"
  & $Cli widget trigger $TriggerWidget | Out-Null
  Start-Sleep -Milliseconds $DelayMs
}

[WinPw]::Run($TitleMatch, $Hwnd, $OutDir) | ForEach-Object { Write-Output $_ }
Write-Output ""
Write-Output "images: $OutDir"
