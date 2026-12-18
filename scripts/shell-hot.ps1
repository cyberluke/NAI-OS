<#
.SYNOPSIS
    Applies the NAI OS "shell hot" policy to the running shell without a rebuild.

.DESCRIPTION
    NAI OS is a desktop shell with no foreground window, so Windows 11 (and
    Chromium's UseEcoQoSForBackgroundProcess default) treats its WebView2
    renderers as background work: NORMAL_PRIORITY_CLASS plus EcoQoS (efficient
    cores + reduced clock). The Dock and Fancy Toolbar are visible but never
    focused, so their renderers starve when the CPU is saturated.

    This script applies the same policy as
    src/background/modules/power_optimization/responsiveness.rs until the next
    build ships it natively:

      * NAI-OS host: ABOVE_NORMAL_PRIORITY_CLASS, execution-speed (EcoQoS)
        throttling off, MEMORY_PRIORITY_NORMAL;
      * every msedgewebview2.exe process below it (browser, renderers, GPU,
        utility): the same policy;
      * repeats every IntervalSeconds so newly spawned renderers are covered
        and Chromium cannot leave a renderer in EcoQoS.

    The policy is idempotent and only targets NAI-OS and its own WebView2
    children. It ends when the script is stopped; the confirmed native fix in
    the next build makes it unnecessary.

.PARAMETER IntervalSeconds
    Seconds between re-assertions while watching. Default 5.

.PARAMETER Once
    Apply once and exit (used for verification / one-shot runs).

.EXAMPLE
    pwsh -NoProfile -ExecutionPolicy Bypass -File .\scripts\shell-hot.ps1 -Once

.EXAMPLE
    pwsh -NoProfile -ExecutionPolicy Bypass -File .\scripts\shell-hot.ps1 -IntervalSeconds 5
#>
[CmdletBinding()]
param(
    [ValidateRange(1, 60)]
    [int]$IntervalSeconds = 5,

    [switch]$Once
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

if (-not ('NaiShellHot' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Runtime.InteropServices;

public static class NaiShellHot
{
    public const uint PROCESS_SET_INFORMATION = 0x0200;
    public const uint ABOVE_NORMAL_PRIORITY_CLASS = 0x8000;
    public const uint TH32CS_SNAPPROCESS = 0x00000002;
    public const uint PROCESS_POWER_THROTTLING_EXECUTION_SPEED = 0x1;
    public const uint MEMORY_PRIORITY_NORMAL = 5;
    public const int ProcessMemoryPriority = 0;
    public const int ProcessPowerThrottling = 4;
    public static readonly IntPtr InvalidHandleValue = new IntPtr(-1);

    [StructLayout(LayoutKind.Sequential)]
    public struct PROCESS_POWER_THROTTLING_STATE
    {
        public uint Version;
        public uint ControlMask;
        public uint StateMask;
    }

    [StructLayout(LayoutKind.Sequential)]
    public struct MEMORY_PRIORITY_INFORMATION
    {
        public uint MemoryPriority;
    }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    public struct PROCESSENTRY32W
    {
        public uint dwSize;
        public uint cntUsage;
        public uint th32ProcessID;
        public IntPtr th32DefaultHeapID;
        public uint th32ModuleID;
        public uint cntThreads;
        public uint th32ParentProcessID;
        public int pcPriClassBase;
        public uint dwFlags;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 260)]
        public string szExeFile;
    }

    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern IntPtr OpenProcess(uint desiredAccess, bool inheritHandle, uint processId);

    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    public static extern bool CloseHandle(IntPtr handle);

    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    public static extern bool SetPriorityClass(IntPtr process, uint priorityClass);

    [DllImport("kernel32.dll", SetLastError = true, EntryPoint = "SetProcessInformation")]
    [return: MarshalAs(UnmanagedType.Bool)]
    public static extern bool SetProcessPowerThrottling(
        IntPtr process, int informationClass, ref PROCESS_POWER_THROTTLING_STATE information, uint size);

    [DllImport("kernel32.dll", SetLastError = true, EntryPoint = "SetProcessInformation")]
    [return: MarshalAs(UnmanagedType.Bool)]
    public static extern bool SetProcessMemoryPriority(
        IntPtr process, int informationClass, ref MEMORY_PRIORITY_INFORMATION information, uint size);

    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern IntPtr CreateToolhelp32Snapshot(uint flags, uint processId);

    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode, EntryPoint = "Process32FirstW")]
    [return: MarshalAs(UnmanagedType.Bool)]
    public static extern bool Process32First(IntPtr snapshot, ref PROCESSENTRY32W entry);

    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode, EntryPoint = "Process32NextW")]
    [return: MarshalAs(UnmanagedType.Bool)]
    public static extern bool Process32Next(IntPtr snapshot, ref PROCESSENTRY32W entry);

    private static void Check(bool ok, string what)
    {
        if (!ok)
        {
            throw new Win32Exception(Marshal.GetLastWin32Error(), what);
        }
    }

    public static void ApplyToPid(uint pid)
    {
        IntPtr process = OpenProcess(PROCESS_SET_INFORMATION, false, pid);
        if (process == IntPtr.Zero)
        {
            throw new Win32Exception(Marshal.GetLastWin32Error(), "OpenProcess");
        }

        try
        {
            Check(SetPriorityClass(process, ABOVE_NORMAL_PRIORITY_CLASS), "SetPriorityClass");

            PROCESS_POWER_THROTTLING_STATE power = new PROCESS_POWER_THROTTLING_STATE();
            power.Version = 1;
            power.ControlMask = PROCESS_POWER_THROTTLING_EXECUTION_SPEED;
            power.StateMask = 0; // execution-speed (EcoQoS) throttling disabled
            Check(
                SetProcessPowerThrottling(
                    process,
                    ProcessPowerThrottling,
                    ref power,
                    (uint)Marshal.SizeOf(typeof(PROCESS_POWER_THROTTLING_STATE))),
                "SetProcessInformation(power)");

            MEMORY_PRIORITY_INFORMATION memory = new MEMORY_PRIORITY_INFORMATION();
            memory.MemoryPriority = MEMORY_PRIORITY_NORMAL;
            Check(
                SetProcessMemoryPriority(
                    process,
                    ProcessMemoryPriority,
                    ref memory,
                    (uint)Marshal.SizeOf(typeof(MEMORY_PRIORITY_INFORMATION))),
                "SetProcessInformation(memory)");
        }
        finally
        {
            CloseHandle(process);
        }
    }

    public static uint[] WebViewDescendants(uint rootPid)
    {
        List<uint> selected = new List<uint>();
        IntPtr snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if (snapshot == InvalidHandleValue)
        {
            throw new Win32Exception(Marshal.GetLastWin32Error(), "CreateToolhelp32Snapshot");
        }

        try
        {
            List<uint> pids = new List<uint>();
            List<uint> parents = new List<uint>();
            List<string> names = new List<string>();
            PROCESSENTRY32W entry = new PROCESSENTRY32W();
            entry.dwSize = (uint)Marshal.SizeOf(typeof(PROCESSENTRY32W));
            if (Process32First(snapshot, ref entry))
            {
                do
                {
                    pids.Add(entry.th32ProcessID);
                    parents.Add(entry.th32ParentProcessID);
                    names.Add(entry.szExeFile ?? "");
                }
                while (Process32Next(snapshot, ref entry));
            }

            HashSet<uint> seen = new HashSet<uint>();
            Queue<uint> queue = new Queue<uint>();
            queue.Enqueue(rootPid);
            while (queue.Count > 0)
            {
                uint parent = queue.Dequeue();
                for (int i = 0; i < pids.Count; i++)
                {
                    if (parents[i] != parent)
                    {
                        continue;
                    }

                    uint pid = pids[i];
                    if (!seen.Add(pid))
                    {
                        continue;
                    }

                    queue.Enqueue(pid);
                    if (string.Equals(names[i], "msedgewebview2.exe", StringComparison.OrdinalIgnoreCase))
                    {
                        selected.Add(pid);
                    }
                }
            }
        }
        finally
        {
            CloseHandle(snapshot);
        }

        return selected.ToArray();
    }
}
'@
}

function Get-ShellHosts {
    @(Get-Process -Name 'NAI-OS' -ErrorAction SilentlyContinue | Where-Object {
        $_.ProcessName -ne 'nai-os-service'
    })
}

$pinned = @{}
$watching = -not $Once

while ($true) {
    $hosts = @(Get-ShellHosts)
    if ($hosts.Count -eq 0) {
        if ($Once) {
            throw 'NAI-OS is not running; nothing to pin.'
        }
        Start-Sleep -Seconds $IntervalSeconds
        continue
    }

    foreach ($shell in $hosts) {
        try {
            [NaiShellHot]::ApplyToPid([uint32]$shell.Id)
            if (-not $pinned.ContainsKey([int]$shell.Id)) {
                $pinned[[int]$shell.Id] = 'host'
                Write-Output ("shell-hot: host pid {0} pinned above normal (EcoQoS off)" -f $shell.Id)
            }
        } catch {
            $key = 'err-host-' + $shell.Id
            if (-not $pinned.ContainsKey($key)) {
                $pinned[$key] = $true
                Write-Output ("WARN shell-hot: host pid {0}: {1}" -f $shell.Id, $_.Exception.Message)
            }
        }

        try {
            $webviews = [NaiShellHot]::WebViewDescendants([uint32]$shell.Id)
        } catch {
            Write-Output ("WARN shell-hot: cannot enumerate WebView2 processes for pid {0}: {1}" -f $shell.Id, $_.Exception.Message)
            $webviews = @()
        }

        foreach ($webviewPid in $webviews) {
            try {
                [NaiShellHot]::ApplyToPid([uint32]$webviewPid)
                if (-not $pinned.ContainsKey([int]$webviewPid)) {
                    $pinned[[int]$webviewPid] = 'webview'
                    Write-Output ("shell-hot: webview pid {0} pinned above normal (EcoQoS off)" -f $webviewPid)
                }
            } catch {
                $key = 'err-web-' + $webviewPid
                if (-not $pinned.ContainsKey($key)) {
                    $pinned[$key] = $true
                    Write-Output ("WARN shell-hot: webview pid {0}: {1}" -f $webviewPid, $_.Exception.Message)
                }
            }
        }
    }

    if ($pinned.Count -gt 512) {
        $pinned.Clear()
    }

    if (-not $watching) {
        break
    }
    Start-Sleep -Seconds $IntervalSeconds
}
