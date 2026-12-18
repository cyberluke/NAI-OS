# Copyright (c) NAI OS
# Seamless MSIX installation/upgrade helper:
#   1. Ensures Windows Desktop Shell (Shell_TrayWnd / Progman) is alive BEFORE stopping NAI OS.
#   2. Gracefully hands back the native taskbar and exits NAI OS so WebView2/EBWebView
#      locks close cleanly and the desktop never hits a taskbar-less blackout.
#   3. Performs in-place MSIX upgrade (or replaces matching-version package cleanly).
#   4. Immediately restarts NAI OS Service + NAI OS shell and proves widgetsReady + dockVisible.

[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$MsixPath,

    [string]$PackageName = 'NAI.NAIOS',
    [string]$PackageFamilyName = 'NAI.NAIOS_0kmxdvg8axcr2',
    [int]$ReadyTimeoutSeconds = 30,
    [switch]$ForceReinstall,
    [switch]$SkipRelaunch,
    [switch]$LaunchOnly
)

$ErrorActionPreference = 'Stop'

if (-not (Test-Path -LiteralPath $MsixPath)) {
    throw "MSIX package not found: $MsixPath"
}

$resolvedMsix = (Resolve-Path -LiteralPath $MsixPath).Path
$sideloadedService = Join-Path $env:LOCALAPPDATA 'Microsoft\WindowsApps\nai-os-service.exe'
$diagnoseTaskbar = Join-Path $PSScriptRoot 'diagnose-taskbar-state.ps1'

function Get-MonitorWorkAreas {
    Add-Type -TypeDefinition @"
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;

public static class NaiWorkAreaGuard {
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
    [StructLayout(LayoutKind.Sequential)] public struct MONITORINFO { public uint cbSize; public RECT rcMonitor; public RECT rcWork; public uint dwFlags; }
    public delegate bool MonitorEnumProc(IntPtr hMonitor, IntPtr hdcMonitor, ref RECT lprcMonitor, IntPtr dwData);
    [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr value);
    [DllImport("user32.dll")] public static extern bool EnumDisplayMonitors(IntPtr hdc, IntPtr lprcClip, MonitorEnumProc lpfnEnum, IntPtr dwData);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern bool GetMonitorInfoW(IntPtr hMonitor, ref MONITORINFO lpmi);
    [DllImport("user32.dll")] public static extern bool SystemParametersInfoW(uint uiAction, uint uiParam, ref RECT pvParam, uint fWinIni);

    public static RECT GetPrimaryWorkArea() {
        SetProcessDpiAwarenessContext(new IntPtr(-4));
        RECT rc = new RECT();
        SystemParametersInfoW(0x0030 /* SPI_GETWORKAREA */, 0, ref rc, 0);
        return rc;
    }

    public static void PinWorkAreaIfChanged(RECT expected) {
        if (expected.Right <= expected.Left || expected.Bottom <= expected.Top) return;
        SetProcessDpiAwarenessContext(new IntPtr(-4));
        RECT cur = new RECT();
        if (SystemParametersInfoW(0x0030, 0, ref cur, 0)) {
            if (cur.Left != expected.Left || cur.Top != expected.Top || cur.Right != expected.Right || cur.Bottom != expected.Bottom) {
                SystemParametersInfoW(0x002F /* SPI_SETWORKAREA */, 0, ref expected, 0);
            }
        }
    }
}
"@ -ErrorAction SilentlyContinue
    return [NaiWorkAreaGuard]::GetPrimaryWorkArea()
}

function Restore-WorkAreaIfChanged($ExpectedRect) {
    if ($null -eq $ExpectedRect) { return }
    try { [NaiWorkAreaGuard]::PinWorkAreaIfChanged($ExpectedRect) } catch {}
}

function Ensure-WindowsDesktopShell {
    if (Test-Path -LiteralPath $sideloadedService) {
        try {
            & $sideloadedService ensure-shell | Out-Host
        } catch {
            Write-Warning "nai-os-service ensure-shell failed: $_"
        }
    }

    Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public static class NaiSeamlessShell {
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    public static extern IntPtr FindWindowW(string cls, string title);
    [DllImport("user32.dll")]
    public static extern IntPtr GetShellWindow();
}
"@ -ErrorAction SilentlyContinue

    $hasShell = ([NaiSeamlessShell]::GetShellWindow() -ne [IntPtr]::Zero) -or
                ([NaiSeamlessShell]::FindWindowW('Shell_TrayWnd', $null) -ne [IntPtr]::Zero)
    if (-not $hasShell) {
        Write-Output '[seamless] Windows Desktop Shell missing; starting explorer.exe shell...'
        $explorerExe = Join-Path $env:SystemRoot 'explorer.exe'
        Start-Process -FilePath $explorerExe | Out-Null
        for ($i = 0; $i -lt 40; $i++) {
            Start-Sleep -Milliseconds 100
            if (([NaiSeamlessShell]::GetShellWindow() -ne [IntPtr]::Zero) -or
                ([NaiSeamlessShell]::FindWindowW('Shell_TrayWnd', $null) -ne [IntPtr]::Zero)) {
                break
            }
        }
    }
}

function Restore-NativeTaskbarSafe {
    $restored = $false
    if (Test-Path -LiteralPath $sideloadedService) {
        try {
            & $sideloadedService restore-taskbar | Out-Host
            $restored = ($LASTEXITCODE -eq 0)
        } catch {
            Write-Warning "native taskbar restore via service failed: $_"
        }
    }
    if (-not $restored) {
        if (-not (Test-Path -LiteralPath $diagnoseTaskbar)) {
            throw 'direct native taskbar restore helper missing (scripts/diagnose-taskbar-state.ps1); aborting before package mutation'
        }
        & pwsh -NoProfile -File $diagnoseTaskbar -ForceShow | Out-Host
        if ($LASTEXITCODE -ne 0) {
            throw "direct native taskbar restore failed (exit $LASTEXITCODE); aborting before package mutation"
        }
    }
}

function Stop-NaiOsGracefully {
    if (Test-Path -LiteralPath $sideloadedService) {
        # Hold native taskbar un-hiding and stop service first so exiting NAI OS
        # does not flash Shell_TrayWnd or shift maximized browser windows by 80px.
        try { & $sideloadedService upgrade-hold | Out-Null } catch {}
        try { & $sideloadedService stop | Out-Null } catch {}
        for ($i = 0; $i -lt 15 -and (Get-Process -Name 'nai-os-service' -ErrorAction SilentlyContinue); $i++) {
            Start-Sleep -Milliseconds 100
        }
        try { & $sideloadedService quit-app | Out-Host } catch {}
    }

    for ($i = 0; $i -lt 20; $i++) {
        if (-not (Get-Process -Name 'NAI-OS', 'nai-os-service' -ErrorAction SilentlyContinue)) {
            break
        }
        Start-Sleep -Milliseconds 200
    }

    $stragglers = @(Get-Process -Name 'nai-os-service', 'NAI-OS' -ErrorAction SilentlyContinue)
    if ($stragglers.Count -gt 0) {
        Write-Output "[seamless] stopping remaining processes: $($stragglers.Name -join ', ')"
        Get-Process -Name 'nai-os-service' -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
        for ($i = 0; $i -lt 15 -and (Get-Process -Name 'nai-os-service' -ErrorAction SilentlyContinue); $i++) {
            Start-Sleep -Milliseconds 200
        }
        Get-Process -Name 'NAI-OS' -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
        for ($i = 0; $i -lt 15 -and (Get-Process -Name 'NAI-OS' -ErrorAction SilentlyContinue); $i++) {
            Start-Sleep -Milliseconds 200
        }
    }

    $stillRunning = @(Get-Process -Name 'NAI-OS', 'nai-os-service' -ErrorAction SilentlyContinue)
    if ($stillRunning.Count -gt 0) {
        throw "NAI OS is still running ($($stillRunning.Name -join ', ')); stop the 'NAI OS Service' scheduled task and retry"
    }
}

function Invoke-PackagedAppActivate([string]$Aumid) {
    Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;

public static class NaiAppActivator {
    [ComImport, Guid("45BA127D-10A8-46EA-8AB7-56EA9078943C")]
    private class ApplicationActivationManager {}

    [ComImport, InterfaceType(ComInterfaceType.InterfaceIsIUnknown), Guid("2E941141-7F97-4756-BA1D-9DECDE894A3D")]
    private interface IApplicationActivationManager {
        int ActivateApplication([MarshalAs(UnmanagedType.LPWStr)] string appUserModelId,
                                [MarshalAs(UnmanagedType.LPWStr)] string arguments,
                                uint options,
                                out uint processId);
    }

    public static uint Activate(string aumid) {
        var mgr = (IApplicationActivationManager)(new ApplicationActivationManager());
        uint pid = 0;
        int hr = mgr.ActivateApplication(aumid, null, 0, out pid);
        if (hr < 0) Marshal.ThrowExceptionForHR(hr);
        return pid;
    }
}
"@ -ErrorAction SilentlyContinue
    return [NaiAppActivator]::Activate($Aumid)
}

if (-not $LaunchOnly) {
    $existingPkg = Get-AppxPackage -Name $PackageName -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($existingPkg -and $existingPkg.Status -ne 'Ok') {
        throw "Windows AppXSvc has a pending/wedged deployment for $($existingPkg.PackageFullName) (Status: $($existingPkg.Status)). Clear AppXSvc BEFORE installing; running shell was left untouched."
    }

    $targetPkgVersion = $null
    try {
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        $zip = [System.IO.Compression.ZipFile]::OpenRead($resolvedMsix)
        $manifestEntry = $zip.GetEntry('AppxManifest.xml')
        if ($manifestEntry) {
            $reader = [System.IO.StreamReader]::new($manifestEntry.Open())
            $manifestXml = [xml]$reader.ReadToEnd()
            $reader.Dispose()
            $targetPkgVersion = $manifestXml.Package.Identity.Version
        }
        $zip.Dispose()
    } catch {
        Write-Warning "could not inspect target MSIX version from manifest: $_"
    }

    $useInPlaceUpgrade = $false
    if ($existingPkg -and -not $ForceReinstall -and $targetPkgVersion -and $existingPkg.PackageFamilyName -eq $PackageFamilyName) {
        try {
            if ([version]$targetPkgVersion -gt [version]$existingPkg.Version) {
                $useInPlaceUpgrade = $true
            }
        } catch {}
    }

    Write-Output "[seamless] preparing work-area-preserving upgrade (target=$targetPkgVersion)..."
    $savedWorkArea = Get-MonitorWorkAreas
    Ensure-WindowsDesktopShell
    try {
        Stop-NaiOsGracefully
        Restore-WorkAreaIfChanged $savedWorkArea

        if ($existingPkg -and -not $useInPlaceUpgrade) {
            Write-Output "[seamless] removing prior package $($existingPkg.PackageFullName)..."
            Remove-AppxPackage -Package $existingPkg.PackageFullName -ErrorAction Stop
            Start-Sleep -Milliseconds 300
            Add-AppxPackage -Path $resolvedMsix -ErrorAction Stop
        } else {
            if ($existingPkg) {
                Write-Output "[seamless] upgrading $($existingPkg.PackageFullName) -> $targetPkgVersion in-place..."
            }
            Add-AppxPackage -Path $resolvedMsix -ForceApplicationShutdown -ErrorAction Stop
        }
        Restore-WorkAreaIfChanged $savedWorkArea
    } catch {
        Write-Warning "[seamless] MSIX swap failed; restoring native Windows taskbar safety net..."
        try { Restore-NativeTaskbarSafe } catch {}
        throw
    }

    $installedPkg = Get-AppxPackage -Name $PackageName -ErrorAction SilentlyContinue | Select-Object -First 1
    if (-not $installedPkg) {
        try { Restore-NativeTaskbarSafe } catch {}
        throw "Package $PackageName not present after Add-AppxPackage"
    }
    Write-Output "[seamless] installed: $($installedPkg.PackageFullName) ($($installedPkg.Version))"
}

if (-not $SkipRelaunch) {
    Ensure-WindowsDesktopShell

    $serviceTask = Get-ScheduledTask -TaskPath '\NAI OS\' -TaskName 'NAI OS Service' -ErrorAction SilentlyContinue
    if ($serviceTask) {
        try {
            Start-ScheduledTask -TaskPath '\NAI OS\' -TaskName 'NAI OS Service' -ErrorAction Stop
            Write-Output '[seamless] started scheduled task \NAI OS\NAI OS Service'
        } catch {
            Write-Warning "could not start scheduled task directly: $_"
        }
    } elseif (Test-Path -LiteralPath $sideloadedService) {
        Start-Process -FilePath $sideloadedService -ArgumentList '--startup' -WindowStyle Hidden | Out-Null
        Write-Output '[seamless] started nai-os-service --startup'
    }

    $aumid = "${PackageFamilyName}!App"
    try {
        $appPid = Invoke-PackagedAppActivate $aumid
        Write-Output "[seamless] activated $aumid (pid=$appPid)"
    } catch {
        Write-Warning "IApplicationActivationManager activation failed ($_); falling back to shell:AppsFolder"
        Start-Process -FilePath (Join-Path $env:SystemRoot 'explorer.exe') -ArgumentList "shell:AppsFolder\$aumid" | Out-Null
    }

    if (Test-Path -LiteralPath $sideloadedService) {
        Write-Output "[seamless] waiting up to ${ReadyTimeoutSeconds}s for widgetsReady + dockVisible..."
        & $sideloadedService wait-dock-ready --timeout-secs $ReadyTimeoutSeconds | Out-Host
        if ($LASTEXITCODE -ne 0) {
            try { Restore-NativeTaskbarSafe } catch {}
            throw "NAI OS did not report healthy Dock/widgets within ${ReadyTimeoutSeconds}s (exit $LASTEXITCODE)"
        }
        try { & $sideloadedService upgrade-hold --clear | Out-Null } catch {}
    }
}
