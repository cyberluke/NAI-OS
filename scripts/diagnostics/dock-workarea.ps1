#requires -Version 7
<#
.SYNOPSIS
  Inspect (and optionally repair) the primary-monitor work area reservation used
  by the NAI OS dock AppBar.

.DESCRIPTION
  The dock (@seelen/weg) reserves its strip through the Windows Shell AppBar
  API. When a previous NAI OS process is hard-killed (service stop, MSIX
  update, watchdog) the Shell can keep a stale reservation and clamp the new
  dock bar to an invalid rect (observed 2068..2064). The dock then reserves
  nothing and maximized windows slide under it.

  This script:
    * prints the primary monitor rect and the current work area,
    * reports maximized/visible top-level windows that overflow the work area
      (i.e. sit under the dock strip),
    * locates the dock webview window by title/class,
    * with -ReserveBottom <px> forces the primary work area to end at <px>
      (the live stopgap; SPI_SETWORKAREA),
    * with -ResetToMonitor restores the full monitor rect,
    * with -WatchdogIntervalSeconds <n> keeps re-asserting -ReserveBottom if
      the Shell recomputes the work area and drops the reservation.

  The runtime stopgap does not register an AppBar; it only forces the work
  area. The durable fix lives in src/background/windows_api/app_bar.rs.

.EXAMPLE
  pwsh -NoProfile -File scripts/diagnostics/dock-workarea.ps1

.EXAMPLE
  pwsh -NoProfile -File scripts/diagnostics/dock-workarea.ps1 -ReserveBottom 2068
#>
param(
  [int]$ReserveBottom = 0,
  [switch]$ResetToMonitor,
  [switch]$RepairBar,
  [switch]$DropBar,
  [switch]$HideNativeTaskbar,
  [switch]$ShowNativeTaskbar,
  [switch]$TestBar,
  [int]$WatchdogIntervalSeconds = 0,
  [switch]$Json
)

$ErrorActionPreference = 'Stop'

if (-not ('NaiWorkArea' -as [type])) {
  Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;

public static class NaiWorkArea
{
    public const uint SPI_GETWORKAREA = 0x0030;
    public const uint SPI_SETWORKAREA = 0x0031;
    public const uint SPIF_SENDCHANGE = 0x0002;
    public const uint MONITOR_DEFAULTTOPRIMARY = 0x00000001;

    [StructLayout(LayoutKind.Sequential)]
    public struct RECT { public int Left, Top, Right, Bottom; }

    [StructLayout(LayoutKind.Sequential)]
    public struct MONITORINFO
    {
        public uint cbSize;
        public RECT rcMonitor;
        public RECT rcWork;
        public uint dwFlags;
    }

    [StructLayout(LayoutKind.Sequential)]
    public struct POINT { public int X, Y; }

    [DllImport("user32.dll", SetLastError = true)]
    public static extern bool SystemParametersInfo(uint uiAction, uint uiParam, ref RECT pvParam, uint fWinIni);

    [DllImport("user32.dll", SetLastError = true)]
    public static extern bool SystemParametersInfo(uint uiAction, uint uiParam, IntPtr pvParam, uint fWinIni);

    [DllImport("user32.dll")]
    public static extern IntPtr MonitorFromPoint(POINT pt, uint dwFlags);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    public static extern bool GetMonitorInfo(IntPtr hMonitor, ref MONITORINFO lpmi);

    public delegate bool EnumWindowsProc(IntPtr hWnd, IntPtr lParam);

    [DllImport("user32.dll")]
    public static extern bool EnumWindows(EnumWindowsProc lpEnumFunc, IntPtr lParam);

    [DllImport("user32.dll")]
    public static extern bool IsWindowVisible(IntPtr hWnd);

    [DllImport("user32.dll")]
    public static extern bool IsZoomed(IntPtr hWnd);

    [DllImport("user32.dll")]
    public static extern bool GetWindowRect(IntPtr hWnd, out RECT lpRect);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    public static extern int GetWindowText(IntPtr hWnd, StringBuilder lpString, int nMaxCount);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    public static extern int GetClassName(IntPtr hWnd, StringBuilder lpClassName, int nMaxCount);

    [DllImport("user32.dll")]
    public static extern bool ShowWindow(IntPtr hWnd, int nCmdShow);

    [DllImport("user32.dll", SetLastError = true)]
    public static extern bool SetProcessDPIAware();

    [DllImport("dwmapi.dll")]
    public static extern int DwmGetWindowAttribute(IntPtr hwnd, int attr, out RECT value, int size);

    public const int DWMWA_EXTENDED_FRAME_BOUNDS = 9;

    /** The visible frame (excludes the DWM resize border of maximized windows). */
    public static bool TryGetVisibleRect(IntPtr hwnd, out RECT rc)
    {
        rc = new RECT();
        return DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, out rc, Marshal.SizeOf<RECT>()) == 0;
    }

    public const uint ABS_AUTOHIDE = 0x00000001;
    public const uint ABS_ALWAYSONTOP = 0x00000002;
    public const int SW_HIDE = 0;
    public const int SW_SHOWNORMAL = 1;

    public static bool SetBarState(IntPtr hwnd, uint state)
    {
        APPBARDATA data = new APPBARDATA();
        data.cbSize = (uint)Marshal.SizeOf<APPBARDATA>();
        data.hWnd = hwnd;
        data.lParam = new IntPtr(state);
        UIntPtr res = SHAppBarMessage(0x00000004 /* ABM_SETSTATE */, ref data);
        return res != UIntPtr.Zero;
    }

    [DllImport("user32.dll")]
    public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint lpdwProcessId);

    [DllImport("user32.dll")]
    public static extern bool IsIconic(IntPtr hWnd);

    [StructLayout(LayoutKind.Sequential)]
    public struct APPBARDATA
    {
        public uint cbSize;
        public IntPtr hWnd;
        public uint uCallbackMessage;
        public uint uEdge;
        public RECT rc;
        public IntPtr lParam;
    }

    public const uint ABM_NEW = 0x00000000;
    public const uint ABM_REMOVE = 0x00000001;
    public const uint ABM_SETPOS = 0x00000003;
    public const uint ABE_LEFT = 0;
    public const uint ABE_TOP = 1;
    public const uint ABE_RIGHT = 2;
    public const uint ABE_BOTTOM = 3;

    [DllImport("shell32.dll", SetLastError = true)]
    public static extern UIntPtr SHAppBarMessage(uint dwMessage, ref APPBARDATA pData);

    public static bool SetBarPos(IntPtr hwnd, uint edge, RECT rc)
    {
        APPBARDATA data = new APPBARDATA();
        data.cbSize = (uint)Marshal.SizeOf<APPBARDATA>();
        data.hWnd = hwnd;
        data.uEdge = edge;
        data.rc = rc;
        UIntPtr res = SHAppBarMessage(ABM_SETPOS, ref data);
        return res != UIntPtr.Zero;
    }

    public static bool NewBar(IntPtr hwnd)
    {
        APPBARDATA data = new APPBARDATA();
        data.cbSize = (uint)Marshal.SizeOf<APPBARDATA>();
        data.hWnd = hwnd;
        UIntPtr res = SHAppBarMessage(ABM_NEW, ref data);
        return res != UIntPtr.Zero;
    }

    public static bool RemoveBar(IntPtr hwnd)
    {
        APPBARDATA data = new APPBARDATA();
        data.cbSize = (uint)Marshal.SizeOf<APPBARDATA>();
        data.hWnd = hwnd;
        UIntPtr res = SHAppBarMessage(ABM_REMOVE, ref data);
        return res != UIntPtr.Zero;
    }

    public class WindowInfo
    {
        public long Hwnd;
        public string Title = "";
        public string ClassName = "";
        public uint Pid;
        public string Process = "";
        public int Left, Top, Right, Bottom;
        public bool Zoomed;
        public bool Visible;
        public bool Iconic;
        public int VisibleLeft, VisibleTop, VisibleRight, VisibleBottom;
    }

    public static RECT GetWorkArea()
    {
        RECT rc = new RECT();
        if (!SystemParametersInfo(SPI_GETWORKAREA, 0, ref rc, 0))
            throw new System.ComponentModel.Win32Exception(Marshal.GetLastWin32Error());
        return rc;
    }

    public static bool SetWorkArea(RECT rc)
    {
        IntPtr ptr = Marshal.AllocHGlobal(Marshal.SizeOf<RECT>());
        try
        {
            Marshal.StructureToPtr(rc, ptr, false);
            return SystemParametersInfo(SPI_SETWORKAREA, 0, ptr, SPIF_SENDCHANGE);
        }
        finally { Marshal.FreeHGlobal(ptr); }
    }

    public static MONITORINFO GetPrimaryMonitor()
    {
        POINT pt = new POINT { X = 0, Y = 0 };
        IntPtr mon = MonitorFromPoint(pt, MONITOR_DEFAULTTOPRIMARY);
        MONITORINFO mi = new MONITORINFO();
        mi.cbSize = (uint)Marshal.SizeOf<MONITORINFO>();
        if (!GetMonitorInfo(mon, ref mi))
            throw new System.ComponentModel.Win32Exception(Marshal.GetLastWin32Error());
        return mi;
    }

    public static List<WindowInfo> GetTopLevelWindows()
    {
        var list = new List<WindowInfo>();
        EnumWindows((h, l) =>
        {
            if (!IsWindowVisible(h)) return true;
            RECT rc;
            if (!GetWindowRect(h, out rc)) return true;
            if (rc.Right - rc.Left <= 0 || rc.Bottom - rc.Top <= 0) return true;
            var sbT = new StringBuilder(512);
            GetWindowText(h, sbT, sbT.Capacity);
            var sbC = new StringBuilder(256);
            GetClassName(h, sbC, sbC.Capacity);
            uint pid;
            GetWindowThreadProcessId(h, out pid);
            string proc = "";
            try { proc = System.Diagnostics.Process.GetProcessById((int)pid).ProcessName; } catch { }
            RECT visible;
            bool hasVisible = TryGetVisibleRect(h, out visible);
            list.Add(new WindowInfo {
                Hwnd = h.ToInt64(),
                Title = sbT.ToString(),
                ClassName = sbC.ToString(),
                Pid = pid,
                Process = proc,
                Left = rc.Left, Top = rc.Top, Right = rc.Right, Bottom = rc.Bottom,
                Zoomed = IsZoomed(h),
                Visible = true,
                Iconic = IsIconic(h),
                VisibleLeft = hasVisible ? visible.Left : rc.Left,
                VisibleTop = hasVisible ? visible.Top : rc.Top,
                VisibleRight = hasVisible ? visible.Right : rc.Right,
                VisibleBottom = hasVisible ? visible.Bottom : rc.Bottom,
            });
            return true;
        }, IntPtr.Zero);
        return list;
    }
    public static List<WindowInfo> GetWindowsByClass(string[] classNames)
    {
        var wanted = new HashSet<string>(classNames, StringComparer.Ordinal);
        var list = new List<WindowInfo>();
        EnumWindows((h, l) =>
        {
            var sbC = new StringBuilder(256);
            GetClassName(h, sbC, sbC.Capacity);
            string cls = sbC.ToString();
            if (!wanted.Contains(cls)) return true;
            RECT rc;
            if (!GetWindowRect(h, out rc)) return true;
            var sbT = new StringBuilder(512);
            GetWindowText(h, sbT, sbT.Capacity);
            uint pid;
            GetWindowThreadProcessId(h, out pid);
            string proc = "";
            try { proc = System.Diagnostics.Process.GetProcessById((int)pid).ProcessName; } catch { }
            list.Add(new WindowInfo {
                Hwnd = h.ToInt64(),
                Title = sbT.ToString(),
                ClassName = cls,
                Pid = pid,
                Process = proc,
                Left = rc.Left, Top = rc.Top, Right = rc.Right, Bottom = rc.Bottom,
                Zoomed = IsZoomed(h),
                Visible = IsWindowVisible(h),
                Iconic = IsIconic(h),
            });
            return true;
        }, IntPtr.Zero);
        return list;
    }
}
'@
}

# The dock is a per-monitor-DPI-aware window; a DPI-unaware probe sees the
# 3840x2160 primary as 1920x1080 and can never compare against the physical
# AppBar rect. Declare awareness before the first monitor or window query.
[void][NaiWorkArea]::SetProcessDPIAware()

function Get-State {
  $mon = [NaiWorkArea]::GetPrimaryMonitor()
  $work = [NaiWorkArea]::GetWorkArea()
  $windows = [NaiWorkArea]::GetTopLevelWindows()
  $nativeTaskbars = @([NaiWorkArea]::GetWindowsByClass([string[]]@('Shell_TrayWnd', 'Shell_SecondaryTrayWnd')))

  # Windows whose VISIBLE frame extends below/right of the work area and that
  # are maximized (native zoom) => they would render under the dock strip.
  # The outer rect of a maximized window includes the DWM resize border
  # (typically 13px at 200% DPI) that is clipped by the monitor, so only the
  # extended frame bounds prove real underflow.
  $underflow = @($windows | Where-Object {
    $_.Zoomed -and -not $_.Iconic -and (
      $_.VisibleBottom -gt $work.Bottom + 2 -or $_.VisibleRight -gt $work.Right + 2
    )
  } | Sort-Object { $_.VisibleBottom } -Descending)

  # The dock surface: title contains the widget label (webview title) or the
  # NAI-OS process owns a full-width bottom strip.
  $dock = @($windows | Where-Object {
    $_.Title -like '*@seelen/weg*' -or (
      $_.Process -eq 'NAI-OS' -and ($_.Right - $_.Left) -ge ($mon.rcMonitor.Right - $mon.rcMonitor.Left) -and
      $_.Bottom -ge $work.Bottom -and $_.Bottom -le $mon.rcMonitor.Bottom
    )
  })

  [pscustomobject]@{
    Monitor = [pscustomobject]@{
      Left = $mon.rcMonitor.Left; Top = $mon.rcMonitor.Top
      Right = $mon.rcMonitor.Right; Bottom = $mon.rcMonitor.Bottom
    }
    WorkArea = [pscustomobject]@{
      Left = $work.Left; Top = $work.Top; Right = $work.Right; Bottom = $work.Bottom
    }
    ReservedBottom = $mon.rcMonitor.Bottom - $work.Bottom
    ReservedTop = $work.Top - $mon.rcMonitor.Top
    DockWindows = @($dock | ForEach-Object {
      [pscustomobject]@{
        Hwnd = ('0x{0:x}' -f $_.Hwnd); Title = $_.Title; Class = $_.ClassName
        Process = $_.Process
        Rect = "$($_.Left),$($_.Top),$($_.Right),$($_.Bottom)"
      }
    })
    UnderflowWindows = @($underflow | ForEach-Object {
      [pscustomobject]@{
        Hwnd = ('0x{0:x}' -f $_.Hwnd); Process = $_.Process; Title = $_.Title
        Rect = "$($_.Left),$($_.Top),$($_.Right),$($_.Bottom)"
        VisibleRect = "$($_.VisibleLeft),$($_.VisibleTop),$($_.VisibleRight),$($_.VisibleBottom)"
      }
    })
    NativeTaskbars = @($nativeTaskbars | ForEach-Object {
      [pscustomobject]@{
        Hwnd = ('0x{0:x}' -f $_.Hwnd); Class = $_.ClassName; Process = $_.Process
        Visible = $_.Visible
        Rect = "$($_.Left),$($_.Top),$($_.Right),$($_.Bottom)"
      }
    })
  }
}

function Write-State($state) {
  Write-Host ''
  Write-Host "Primary monitor : $($state.Monitor.Left),$($state.Monitor.Top),$($state.Monitor.Right),$($state.Monitor.Bottom)"
  Write-Host "Work area       : $($state.WorkArea.Left),$($state.WorkArea.Top),$($state.WorkArea.Right),$($state.WorkArea.Bottom)"
  Write-Host "Reserved top    : $($state.ReservedTop)px   reserved bottom: $($state.ReservedBottom)px"
  Write-Host "Dock windows    : $($state.DockWindows.Count)"
  foreach ($d in $state.DockWindows) {
    Write-Host "  $($d.Hwnd) [$($d.Process)] $($d.Rect) class=$($d.Class) title=$($d.Title)"
  }
  Write-Host "Underflow windows (maximized below/right of work area): $($state.UnderflowWindows.Count)"
  foreach ($w in $state.UnderflowWindows) {
    Write-Host "  $($w.Hwnd) [$($w.Process)] outer=$($w.Rect) visible=$($w.VisibleRect) $($w.Title)"
  }
  Write-Host "Native taskbars (Shell_TrayWnd): $($state.NativeTaskbars.Count)"
  foreach ($t in $state.NativeTaskbars) {
    Write-Host "  $($t.Hwnd) $($t.Class) [$($t.Process)] visible=$($t.Visible) rect=$($t.Rect)"
  }
  Write-Host ''
}

function Get-DockAppBarRequest {
  <#
    The dock hitbox rect is not a window: it is the AppBar rect the dock asked
    for. Its last request is logged verbatim (`Shell Bar request: rect=... edge=...`),
    so recover the exact live request instead of re-deriving settings/DPI.
  #>
  $log = Join-Path $env:LOCALAPPDATA 'com.naios.nai-os\logs\NAI OS.log'
  if (-not (Test-Path -LiteralPath $log)) { return $null }
  $match = Select-String -LiteralPath $log -Pattern '\[@seelen/weg[^\]]*\].*Shell Bar request: rect=(-?\d+),(-?\d+),(-?\d+),(-?\d+) edge=(\w+)' |
    Select-Object -Last 1
  if (-not $match) { return $null }
  $m = $match.Matches[0]
  $edges = @{ Left = 0; Top = 1; Right = 2; Bottom = 3 }
  [pscustomobject]@{
    Left = [int]$m.Groups[1].Value
    Top = [int]$m.Groups[2].Value
    Right = [int]$m.Groups[3].Value
    Bottom = [int]$m.Groups[4].Value
    Edge = [int]$edges[$m.Groups[5].Value]
    EdgeName = $m.Groups[5].Value
  }
}

function Invoke-DropBar {
  $dock = @([NaiWorkArea]::GetTopLevelWindows() | Where-Object {
    $_.Title -eq 'Dock/Taskbar' -and $_.Process -eq 'NAI-OS' -and $_.ClassName -eq 'Tauri Window'
  }) | Select-Object -First 1
  if (-not $dock) { throw 'Dock window (Tauri Window "Dock/Taskbar", NAI-OS) not found' }
  Write-Host "Removing dock AppBar: hwnd=0x$('{0:x}' -f $dock.Hwnd)"
  if (-not [NaiWorkArea]::RemoveBar([IntPtr]$dock.Hwnd)) {
    throw 'SHAppBarMessage(ABM_REMOVE) failed for the dock window'
  }
  Start-Sleep -Milliseconds 300
  $work = [NaiWorkArea]::GetWorkArea()
  Write-Host "Work area after ABM_REMOVE: $($work.Left),$($work.Top),$($work.Right),$($work.Bottom)"
}

function Invoke-BarRepair {
  $dock = @([NaiWorkArea]::GetTopLevelWindows() | Where-Object {
    $_.Title -eq 'Dock/Taskbar' -and $_.Process -eq 'NAI-OS' -and $_.ClassName -eq 'Tauri Window'
  }) | Select-Object -First 1
  if (-not $dock) { throw 'Dock window (Tauri Window "Dock/Taskbar", NAI-OS) not found' }
  $request = Get-DockAppBarRequest
  if (-not $request) { throw 'No @seelen/weg Shell Bar request found in the NAI OS log' }
  $hwnd = [IntPtr]$dock.Hwnd
  $rc = New-Object NaiWorkArea+RECT
  $rc.Left = $request.Left; $rc.Top = $request.Top; $rc.Right = $request.Right; $rc.Bottom = $request.Bottom
  Write-Host "Re-applying dock AppBar: hwnd=0x$('{0:x}' -f $dock.Hwnd) edge=$($request.EdgeName) rect=$($request.Left),$($request.Top),$($request.Right),$($request.Bottom)"
  $new = [NaiWorkArea]::NewBar($hwnd)
  Write-Host "  ABM_NEW=$new (false means the Shell still lists this hwnd as a bar)"
  if (-not ([NaiWorkArea]::SetBarPos($hwnd, $request.Edge, $rc))) {
    throw 'SHAppBarMessage(ABM_SETPOS) failed for the dock window'
  }
  Start-Sleep -Milliseconds 300
  $work = [NaiWorkArea]::GetWorkArea()
  Write-Host "Work area after bar re-apply: $($work.Left),$($work.Top),$($work.Right),$($work.Bottom)"
}

function Invoke-NativeTaskbar {
  param([bool]$Hide)
  $bars = @([NaiWorkArea]::GetWindowsByClass([string[]]@('Shell_TrayWnd', 'Shell_SecondaryTrayWnd')))
  if ($bars.Count -eq 0) { throw 'No native taskbar windows found' }
  foreach ($bar in $bars) {
    $hwnd = [IntPtr]$bar.Hwnd
    if ($Hide) {
      [void][NaiWorkArea]::SetBarState($hwnd, [NaiWorkArea]::ABS_AUTOHIDE)
      [void][NaiWorkArea]::ShowWindow($hwnd, [NaiWorkArea]::SW_HIDE)
      Write-Host "Hid native taskbar 0x$('{0:x}' -f $bar.Hwnd) ($($bar.ClassName))"
    } else {
      [void][NaiWorkArea]::SetBarState($hwnd, [NaiWorkArea]::ABS_ALWAYSONTOP)
      [void][NaiWorkArea]::ShowWindow($hwnd, [NaiWorkArea]::SW_SHOWNORMAL)
      Write-Host "Showed native taskbar 0x$('{0:x}' -f $bar.Hwnd) ($($bar.ClassName))"
    }
  }
  Start-Sleep -Milliseconds 250
}

function Invoke-TestBar {
  <#
    Proves whether the Shell AppBar engine itself still reserves a strip.
    Registers a throwaway 1px-wide window as a bottom AppBar spanning the same
    rect the dock asked for, checks the work area, then removes it. If this
    test reserves the strip but the dock does not, the dock's bar registration
    is the broken part; if this also fails, the Shell AppBar service is wedged
    and only a Shell/Explorer restart can clear it.
  #>
  Add-Type -AssemblyName System.Windows.Forms
  Add-Type -AssemblyName System.Drawing
  $mon = [NaiWorkArea]::GetPrimaryMonitor()
  $before = [NaiWorkArea]::GetWorkArea()
  $request = Get-DockAppBarRequest
  $top = if ($request -and $request.Edge -eq 3) { $request.Top } else { $before.Bottom - 92 }
  $rc = New-Object NaiWorkArea+RECT
  $rc.Left = $mon.rcMonitor.Left
  $rc.Top = $top
  $rc.Right = $mon.rcMonitor.Right
  $rc.Bottom = $mon.rcMonitor.Bottom

  $form = New-Object System.Windows.Forms.Form
  $form.FormBorderStyle = [System.Windows.Forms.FormBorderStyle]::None
  $form.ShowInTaskbar = $false
  $form.StartPosition = [System.Windows.Forms.FormStartPosition]::Manual
  $form.Bounds = New-Object System.Drawing.Rectangle($rc.Left, $rc.Top, 1, ($rc.Bottom - $rc.Top))
  $form.Show()
  [System.Windows.Forms.Application]::DoEvents()

  $hwnd = $form.Handle
  $new = [NaiWorkArea]::NewBar($hwnd)
  $set = [NaiWorkArea]::SetBarPos($hwnd, [NaiWorkArea]::ABE_BOTTOM, $rc)
  Start-Sleep -Milliseconds 400
  $after = [NaiWorkArea]::GetWorkArea()
  Write-Host "Test AppBar: ABM_NEW=$new ABM_SETPOS=$set rect=$($rc.Left),$($rc.Top),$($rc.Right),$($rc.Bottom)"
  Write-Host "  work before=$($before.Left),$($before.Top),$($before.Right),$($before.Bottom) after=$($after.Left),$($after.Top),$($after.Right),$($after.Bottom)"

  [void][NaiWorkArea]::RemoveBar($hwnd)
  $form.Close()
  $form.Dispose()
  Start-Sleep -Milliseconds 400
  $restored = [NaiWorkArea]::GetWorkArea()
  Write-Host "  work after ABM_REMOVE=$($restored.Left),$($restored.Top),$($restored.Right),$($restored.Bottom)"
}

function Invoke-Repair {
  if ($TestBar) {
    Invoke-TestBar
    return
  }
  if ($DropBar) {
    Invoke-DropBar
    return
  }
  if ($HideNativeTaskbar -or $ShowNativeTaskbar) {
    Invoke-NativeTaskbar -Hide:$HideNativeTaskbar
    return
  }
  if ($RepairBar) {
    Invoke-BarRepair
    return
  }
  $mon = [NaiWorkArea]::GetPrimaryMonitor()
  if ($ResetToMonitor) {
    $rc = $mon.rcMonitor
    if (-not [NaiWorkArea]::SetWorkArea($rc)) { throw 'SPI_SETWORKAREA (reset) failed' }
    Write-Host "Work area reset to full monitor: $($rc.Left),$($rc.Top),$($rc.Right),$($rc.Bottom)"
    return
  }
  if ($ReserveBottom -gt 0) {
    $rc = $mon.rcMonitor
    $rc.Bottom = [Math]::Min($ReserveBottom, $rc.Bottom)
    if (-not [NaiWorkArea]::SetWorkArea($rc)) { throw 'SPI_SETWORKAREA (reserve) failed' }
    Write-Host "Work area set: $($rc.Left),$($rc.Top),$($rc.Right),$($rc.Bottom) (reserved bottom $($mon.rcMonitor.Bottom - $rc.Bottom)px)"
  }
}

function Test-BarReserved {
  $request = Get-DockAppBarRequest
  if (-not $request) { return $false }
  $work = [NaiWorkArea]::GetWorkArea()
  switch ($request.Edge) {
    0 { return $work.Left -ge $request.Right }   # ABE_LEFT
    1 { return $work.Top -ge $request.Bottom }   # ABE_TOP
    2 { return $work.Right -le $request.Left }   # ABE_RIGHT
    default { return $work.Bottom -le $request.Top } # ABE_BOTTOM
  }
}

if ($WatchdogIntervalSeconds -gt 0 -and $ReserveBottom -le 0 -and -not $ResetToMonitor -and -not $RepairBar -and -not $HideNativeTaskbar) {
  throw '-WatchdogIntervalSeconds requires -RepairBar, -HideNativeTaskbar, -ReserveBottom or -ResetToMonitor'
}

$state = Get-State
if ($Json) { $state | ConvertTo-Json -Depth 5; exit 0 }
Write-State $state

Invoke-Repair
if ($RepairBar -or $TestBar -or $DropBar -or $HideNativeTaskbar -or $ShowNativeTaskbar -or $ReserveBottom -gt 0 -or $ResetToMonitor) {
  Start-Sleep -Milliseconds 250
  $state = Get-State
  Write-State $state
}

if ($WatchdogIntervalSeconds -gt 0) {
  Write-Host "Watchdog: re-asserting every $WatchdogIntervalSeconds s (Ctrl+C to stop)..."
  while ($true) {
    Start-Sleep -Seconds $WatchdogIntervalSeconds
    try {
      if ($HideNativeTaskbar) {
        $dockAlive = @([NaiWorkArea]::GetTopLevelWindows() | Where-Object {
          $_.Title -eq 'Dock/Taskbar' -and $_.Process -eq 'NAI-OS' -and $_.Visible
        }).Count -gt 0
        if (-not $dockAlive) {
          # The dock is gone: never hide the native taskbar with nothing to
          # replace it. The service restores it on its own.
          continue
        }
        $visibleTaskbars = @([NaiWorkArea]::GetWindowsByClass([string[]]@('Shell_TrayWnd', 'Shell_SecondaryTrayWnd')) |
          Where-Object { $_.Visible })
        if ($visibleTaskbars.Count -gt 0) {
          Write-Host "[$(Get-Date -Format 'HH:mm:ss')] native taskbar visible again ($($visibleTaskbars.Count) window(s)); hiding"
          Invoke-NativeTaskbar -Hide $true
        }
      }
      if ($RepairBar) {
        if (-not (Test-BarReserved)) {
          $work = [NaiWorkArea]::GetWorkArea()
          Write-Host "[$(Get-Date -Format 'HH:mm:ss')] dock strip not reserved (work=$($work.Left),$($work.Top),$($work.Right),$($work.Bottom)); re-applying dock AppBar"
          Invoke-BarRepair
        }
        continue
      }
      if ($ReserveBottom -le 0 -and -not $ResetToMonitor) { continue }
      $mon = [NaiWorkArea]::GetPrimaryMonitor()
      $work = [NaiWorkArea]::GetWorkArea()
      if ($ResetToMonitor) {
        if ($work.Left -ne $mon.rcMonitor.Left -or $work.Top -ne $mon.rcMonitor.Top -or
            $work.Right -ne $mon.rcMonitor.Right -or $work.Bottom -ne $mon.rcMonitor.Bottom) {
          Invoke-Repair
        }
      } elseif ($work.Bottom -ne [Math]::Min($ReserveBottom, $mon.rcMonitor.Bottom)) {
        Write-Host "[$(Get-Date -Format 'HH:mm:ss')] work area drifted back to $($work.Left),$($work.Top),$($work.Right),$($work.Bottom); re-asserting"
        Invoke-Repair
      }
    } catch {
      Write-Host "[$(Get-Date -Format 'HH:mm:ss')] watchdog repair failed: $($_.Exception.Message)"
    }
  }
}
