# Correlates visible terminal windows with the conhost/console-app that created them.
# Usage: pwsh -NoProfile -File scripts/diagnostics/terminal-spawn-watch.ps1 -Seconds 60
param(
  [int]$Seconds = 60,
  [int]$IntervalMs = 40
)

Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Text;
public class WinWatch3 {
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr l);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint p);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassName(IntPtr h, StringBuilder s, int n);
}
'@

$consoleClasses = @('ConsoleWindowClass', 'CASCADIA_HOSTING_WINDOW_CLASS', 'PseudoConsoleWindow')
$seenWindow = @{}
$seenConhost = @{}
$countWin = 0
$countCon = 0
$t0 = Get-Date
$deadline = $t0.AddSeconds($Seconds)

function Get-ProcRow([int]$id) {
  $p = Get-CimInstance Win32_Process -Filter "ProcessId = $id" -ErrorAction SilentlyContinue
  if (-not $p) { return $null }
  $cmd = if ($p.CommandLine) { ($p.CommandLine -replace '\s+', ' ') } else { '' }
  if ($cmd.Length -gt 180) { $cmd = $cmd.Substring(0, 180) }
  return ('{0} [{1}] ppid={2} {3}' -f $p.Name, $p.ProcessId, $p.ParentProcessId, $cmd)
}

# seed known conhosts
Get-CimInstance Win32_Process -Filter "Name = 'conhost.exe'" | ForEach-Object { $seenConhost[[int]$_.ProcessId] = $true }
"seeded $($seenConhost.Count) existing conhosts at $($t0.ToString('HH:mm:ss.fff'))"

while ((Get-Date) -lt $deadline) {
  $nowStamp = (Get-Date).ToString('HH:mm:ss.fff')

  # 1) new conhosts -> their parent is the console app that popped the window
  $cons = Get-CimInstance Win32_Process -Filter "Name = 'conhost.exe'" -ErrorAction SilentlyContinue
  foreach ($c in $cons) {
    $cpid = [int]$c.ProcessId
    if ($seenConhost.ContainsKey($cpid)) { continue }
    $seenConhost[$cpid] = $true
    $countCon++
    $parent = Get-ProcRow ([int]$c.ParentProcessId)
    $grand = $null
    if ($parent) {
      $pp = Get-CimInstance Win32_Process -Filter "ProcessId = $($c.ParentProcessId)" -ErrorAction SilentlyContinue
      if ($pp) { $grand = Get-ProcRow ([int]$pp.ParentProcessId) }
    }
    "[$nowStamp] CONHOST $cpid parent=$(if ($parent) { $parent } else { "pid=$($c.ParentProcessId) <exited>" })"
    if ($grand) { "             grandparent=$grand" }
  }

  # 2) visible terminal windows
  $hits = New-Object System.Collections.Generic.List[object]
  $cb = [WinWatch3+EnumProc]{
    param($h, $l)
    $wid = 0
    [void][WinWatch3]::GetWindowThreadProcessId($h, [ref]$wid)
    if ($wid -gt 0) {
      $cls = New-Object System.Text.StringBuilder 256
      [void][WinWatch3]::GetClassName($h, $cls, 256)
      $cl = $cls.ToString()
      if ($consoleClasses -contains $cl) {
        if ([WinWatch3]::IsWindowVisible($h)) {
          $key = [int64]$h
          if (-not $seenWindow.ContainsKey($key)) {
            $seenWindow[$key] = $true
            $t = New-Object System.Text.StringBuilder 256
            [void][WinWatch3]::GetWindowText($h, $t, 256)
            $hits.Add([pscustomobject]@{ Handle = $key; Class = $cl; Title = $t.ToString(); OwnerPid = [int]$wid })
          }
        }
      }
    }
    return $true
  }
  [void][WinWatch3]::EnumWindows($cb, [IntPtr]::Zero)

  foreach ($hit in $hits) {
    $countWin++
    $nowStamp = (Get-Date).ToString('HH:mm:ss.fff')
    $owner = Get-ProcRow $hit.OwnerPid
    $parent = $null
    if ($owner) {
      $op = Get-CimInstance Win32_Process -Filter "ProcessId = $($hit.OwnerPid)" -ErrorAction SilentlyContinue
      if ($op) { $parent = Get-ProcRow ([int]$op.ParentProcessId) }
    }
    "[$nowStamp] WINDOW  $($hit.Class) hwnd=0x$('{0:X}' -f $hit.Handle) owner=$($hit.OwnerPid) title=""$($hit.Title)"""
    "             owner:  $(if ($owner) { $owner } else { "<exited>" })"
    if ($parent) { "             parent: $parent" }
  }

  Start-Sleep -Milliseconds $IntervalMs
}

"--- done: $countWin window(s), $countCon new conhost(s) in ${Seconds}s ---"
