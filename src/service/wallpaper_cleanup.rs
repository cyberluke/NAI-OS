//! Uninstall-time reset of the NAI OS desktop wallpaper.
//!
//! MSIX packages have **no uninstall hook**. Windows removes the package
//! (Windows Settings → Apps → Uninstall, or `Remove-AppxPackage`) without
//! running any code from it, and the NAI default wallpaper lives in the user's
//! Roaming AppData, which Windows preserves. Left alone, the desktop keeps the
//! NAI signature image forever.
//!
//! The service therefore arms two out-of-package mechanisms:
//! - an `HKCU\...\CurrentVersion\Run` entry (always writable; runs at the next
//!   logon and survives package removal), and
//! - a per-user scheduled task with an AppX-removal event trigger plus a logon
//!   trigger, which resets while the user is still logged in. Task Scheduler
//!   commonly denies task creation to standard users (`E_ACCESSDENIED`), so the
//!   task is best-effort and is normally armed by an elevated installer via
//!   `nai-os-service.exe install-wallpaper-cleanup`.
//!
//! The script no-ops while `NAI.NAIOS` is still registered (so a normal MSIX
//! update, which removes the old version before adding the new one, never
//! resets the desktop) and resets only when the current wallpaper is provably
//! the NAI default (exact SHA-256 or a path inside NAI's AppData). It removes
//! both registrations once the package is gone and the desktop is clean. The
//! explicit `nai-os-service.exe uninstall` path runs the same script with
//! `-SkipPackageCheck` because the package is still present at that moment.
//!
//! The ownership record written by `background/utils/default_wallpaper.rs`
//! (`%LOCALAPPDATA%\NAI\OS\state\wallpaper.json`) is the shared contract.
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use winreg::{RegKey, enums::HKEY_CURRENT_USER};

use crate::{
    enviroment::was_installed_using_msix, error::Result, task_scheduler::TaskSchedulerHelper,
    windows_api::WindowsApi,
};

pub(crate) const CLEANUP_TASK_NAME: &str = "NAI OS Wallpaper Cleanup";
pub(crate) const CLEANUP_TASK_FOLDER: &str = r"\NAI OS";
const CLEANUP_SCRIPT_RELATIVE: &str = r"NAI\OS\wallpaper-cleanup.ps1";
const CLEANUP_RUN_VALUE: &str = "NAI OS Wallpaper Cleanup";
/// DeploymentOperation 2 is a package remove. The script re-checks that
/// `NAI.NAIOS` is still absent, so firing for another package's removal is a
/// cheap no-op. A delay is set on the trigger to let an update's add operation
/// finish; the script also re-checks after a short wait.
pub(crate) const APPX_REMOVE_QUERY: &str = r#"<QueryList><Query Id="0" Path="Microsoft-Windows-AppXDeploymentServer/Operational"><Select Path="Microsoft-Windows-AppXDeploymentServer/Operational">*[System[Provider[@Name='Microsoft-Windows-AppXDeployment-Server'] and EventID=400]] and *[EventData[Data[@Name='DeploymentOperation']='2']]</Select></Query></QueryList>"#;

/// The exact command the task runs. Written as a real file because a scheduled
/// task cannot execute an inline script and the package will be gone.
const CLEANUP_SCRIPT: &str = r#"[CmdletBinding()]
param(
    [switch]$SkipPackageCheck,
    [switch]$SkipUpdateWait
)

$ErrorActionPreference = 'Stop'
$taskPath = '\NAI OS\'
$taskName = 'NAI OS Wallpaper Cleanup'
$stateDir = Join-Path $env:LOCALAPPDATA 'NAI\OS\state'
$statePath = Join-Path $stateDir 'wallpaper.json'
$logPath = Join-Path $env:LOCALAPPDATA 'NAI\OS\wallpaper-cleanup.log'

function Write-CleanupLog {
    param([string]$Message)
    try {
        $dir = Split-Path -Parent $logPath
        if (-not (Test-Path -LiteralPath $dir)) {
            New-Item -ItemType Directory -Path $dir -Force | Out-Null
        }
        $line = '{0:o} {1}' -f (Get-Date).ToUniversalTime(), $Message
        Add-Content -LiteralPath $logPath -Value $line -Encoding UTF8
    } catch {
    }
}

function Remove-CleanupRegistration {
    try {
        if (Get-Command Unregister-ScheduledTask -ErrorAction SilentlyContinue) {
            Unregister-ScheduledTask -TaskPath $taskPath -TaskName $taskName -Confirm:$false -ErrorAction SilentlyContinue
            # Fallback registration path when \NAI OS could not be created.
            Unregister-ScheduledTask -TaskPath '\' -TaskName $taskName -Confirm:$false -ErrorAction SilentlyContinue
        } else {
            schtasks.exe /Delete /TN '\NAI OS\NAI OS Wallpaper Cleanup' /F | Out-Null
            schtasks.exe /Delete /TN 'NAI OS Wallpaper Cleanup' /F | Out-Null
        }
    } catch {
        Write-CleanupLog "Could not remove the wallpaper cleanup task: $_"
    }
    try {
        Remove-ItemProperty -Path 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' -Name 'NAI OS Wallpaper Cleanup' -ErrorAction SilentlyContinue
    } catch {
        Write-CleanupLog "Could not remove the wallpaper cleanup logon entry: $_"
    }
}

# Fast path first: while NAI.NAIOS is installed this task runs at every logon
# and must not pay for Add-Type or a wallpaper inspection.
if (-not $SkipPackageCheck) {
    try {
        if (Get-AppxPackage -Name 'NAI.NAIOS' -ErrorAction SilentlyContinue) {
            exit 0
        }
    } catch {
        Write-CleanupLog "AppX package query failed; refusing to guess: $_"
        exit 0
    }
    # Protection for MSIX updates: Remove-AppxPackage(old) is followed by
    # Add-AppxPackage(new). Do not reset the wallpaper while that add is still
    # in flight. The logon fallback skips this wait because it runs outside an
    # update flow.
    if (-not $SkipUpdateWait) {
        Start-Sleep -Seconds 30
        if (Get-AppxPackage -Name 'NAI.NAIOS' -ErrorAction SilentlyContinue) {
            exit 0
        }
    }
}

try {
    if (-not ('NaiWallpaperNative' -as [type])) {
        Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class NaiWallpaperNative {
    [DllImport("user32.dll", EntryPoint = "SystemParametersInfoW", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern int SystemParametersInfoString(int action, int param, string value, int winIni);
    [DllImport("user32.dll", EntryPoint = "SystemParametersInfoW", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern int SystemParametersInfoBuilder(int action, int param, StringBuilder value, int winIni);
    public static bool Set(string path) {
        return SystemParametersInfoString(0x0014, 0, path, 0x0001 | 0x0002) != 0;
    }
    public static string Get() {
        StringBuilder value = new StringBuilder(1024);
        if (SystemParametersInfoBuilder(0x0073, value.Capacity, value, 0) == 0) {
            return null;
        }
        return value.ToString();
    }
}
'@
    }
} catch {
    Write-CleanupLog "Native wallpaper helper unavailable; using registry fallback: $_"
}

function Set-DesktopWallpaperPath {
    param([string]$Path)
    if ('NaiWallpaperNative' -as [type]) {
        try {
            if ([NaiWallpaperNative]::Set($Path)) {
                return $true
            }
        } catch {
        }
    }
    try {
        Set-ItemProperty -Path 'HKCU:\Control Panel\Desktop' -Name 'WallPaper' -Value $Path -Type String
        Set-ItemProperty -Path 'HKCU:\Control Panel\Desktop' -Name 'WallpaperStyle' -Value '10' -Type String
        Set-ItemProperty -Path 'HKCU:\Control Panel\Desktop' -Name 'TileWallpaper' -Value '0' -Type String
        & (Join-Path $env:SystemRoot 'System32\rundll32.exe') 'user32.dll,UpdatePerUserSystemParameters'
        Start-Sleep -Seconds 1
        $applied = (Get-ItemProperty -Path 'HKCU:\Control Panel\Desktop' -Name 'WallPaper').WallPaper
        return ($applied -eq $Path)
    } catch {
        return $false
    }
}

function Get-NaiWallpaperSha256 {
    return '7eb7e7f375de512b90a84e332b61e05f0a2aa8e0c357cd0ce275d07307662401'
}

function Test-IsNaiWallpaper {
    param([string]$Path)
    if ([string]::IsNullOrWhiteSpace($Path)) {
        return $false
    }
    $expanded = [Environment]::ExpandEnvironmentVariables($Path)
    if (-not (Test-Path -LiteralPath $expanded -PathType Leaf)) {
        return $false
    }
    $full = [IO.Path]::GetFullPath($expanded)
    $appData = Join-Path $env:APPDATA 'com.naios.nai-os'
    $defaultPath = Join-Path $appData 'defaults\nai_os_wallpaper_3.png'
    if ($full.Equals([IO.Path]::GetFullPath($defaultPath), [StringComparison]::OrdinalIgnoreCase)) {
        return $true
    }
    $appRoot = [IO.Path]::GetFullPath($appData).TrimEnd('\') + '\'
    if ($full.StartsWith($appRoot, [StringComparison]::OrdinalIgnoreCase) -and
        [IO.Path]::GetFileName($full) -ieq 'nai_os_wallpaper_3.png') {
        return $true
    }
    try {
        $hash = (Get-FileHash -LiteralPath $full -Algorithm SHA256).Hash.ToLowerInvariant()
        return ($hash -eq (Get-NaiWallpaperSha256))
    } catch {
        return $false
    }
}

# The uninstall reset must not restore another bundled NAI wallpaper (#1/#2)
# even if the user had chosen it before installing; that would still leave an
# NAI-branded desktop behind. Only a genuinely different prior wallpaper is
# restored, otherwise the neutral Windows image is used.
function Test-IsNaiBundledWallpaper {
    param([string]$Path)
    if ([string]::IsNullOrWhiteSpace($Path)) {
        return $false
    }
    $expanded = [Environment]::ExpandEnvironmentVariables($Path)
    if (-not (Test-Path -LiteralPath $expanded -PathType Leaf)) {
        return $false
    }
    $full = [IO.Path]::GetFullPath($expanded)
    $appData = Join-Path $env:APPDATA 'com.naios.nai-os'
    $appRoot = [IO.Path]::GetFullPath($appData).TrimEnd('\') + '\'
    if ($full.StartsWith($appRoot, [StringComparison]::OrdinalIgnoreCase) -and
        [IO.Path]::GetFileName($full) -match '^nai_os_wallpaper_[0-9]+\.(png|jpg|jpeg)$') {
        return $true
    }
    return (Test-IsNaiWallpaper $Path)
}

function Get-CurrentDesktopWallpaper {
    try {
        $value = [NaiWallpaperNative]::Get()
        if (-not [string]::IsNullOrEmpty($value)) {
            return $value
        }
    } catch {
    }
    try {
        return [string](Get-ItemProperty -LiteralPath 'HKCU:\Control Panel\Desktop' -Name 'WallPaper' -ErrorAction Stop).WallPaper
    } catch {
        return ''
    }
}

$state = $null
if (Test-Path -LiteralPath $statePath) {
    try {
        $state = Get-Content -LiteralPath $statePath -Raw -Encoding UTF8 | ConvertFrom-Json
    } catch {
        Write-CleanupLog "Wallpaper state unreadable: $_"
    }
}
$previous = $null
$applied = $null
if ($null -ne $state) {
    if ($state.PSObject.Properties['previousPath']) {
        $previous = [string]$state.previousPath
    }
    if ($state.PSObject.Properties['appliedPath']) {
        $applied = [string]$state.appliedPath
    }
}

$current = Get-CurrentDesktopWallpaper
if (-not (Test-IsNaiWallpaper $current)) {
    Write-CleanupLog "Current wallpaper is not the NAI OS default; leaving it untouched: '$current'"
    Remove-CleanupRegistration
    exit 0
}

# Prefer the user's pre-install wallpaper, then the neutral Windows image.
$target = $null
if (-not [string]::IsNullOrWhiteSpace($previous)) {
    $candidate = [Environment]::ExpandEnvironmentVariables($previous)
    if ((Test-Path -LiteralPath $candidate -PathType Leaf) -and -not (Test-IsNaiBundledWallpaper $candidate)) {
        $target = [IO.Path]::GetFullPath($candidate)
    }
}
if (-not $target) {
    $neutral = Join-Path $env:SystemRoot 'Web\Wallpaper\Windows\img0.jpg'
    if (Test-Path -LiteralPath $neutral -PathType Leaf) {
        $target = $neutral
    }
}
if (-not $target) {
    $wallpaperRoot = Join-Path $env:SystemRoot 'Web\Wallpaper'
    if (Test-Path -LiteralPath $wallpaperRoot) {
        $candidate = Get-ChildItem -LiteralPath $wallpaperRoot -Recurse -File -ErrorAction SilentlyContinue |
            Where-Object { $_.Extension -match '^\.(jpg|jpeg|png|bmp)$' -and -not (Test-IsNaiWallpaper $_.FullName) } |
            Select-Object -First 1
        if ($candidate) {
            $target = $candidate.FullName
        }
    }
}
if (-not $target) {
    # Last resort: leave no NAI image on the desktop even on a stripped Windows
    # image that has no stock wallpaper files. Clearing the value removes the
    # signature; the reinstall path then sees an unset wallpaper and reapplies.
    Write-CleanupLog 'No neutral Windows wallpaper image found; clearing the desktop wallpaper.'
    $target = ''
}

if (-not (Test-Path -LiteralPath $stateDir)) {
    New-Item -ItemType Directory -Path $stateDir -Force | Out-Null
}
$newState = [ordered]@{
    schema = 1
    managed = $false
    userOverride = $false
    reapplyOnInstall = $true
    appliedPath = $applied
    appliedSha256 = (Get-NaiWallpaperSha256)
    previousPath = $previous
    resetToPath = $target
    updatedAtUnix = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
}
$tmpState = "$statePath.tmp"
$utf8NoBom = [System.Text.UTF8Encoding]::new($false)
[IO.File]::WriteAllText($tmpState, (($newState | ConvertTo-Json -Depth 5) + [Environment]::NewLine), $utf8NoBom)
Move-Item -LiteralPath $tmpState -Destination $statePath -Force

if (-not (Set-DesktopWallpaperPath $target)) {
    Write-CleanupLog "Failed to reset desktop wallpaper to '$target'."
    exit 1
}
Write-CleanupLog "Reset desktop wallpaper to '$target' (previous='$previous')."

Remove-CleanupRegistration
exit 0
"#;

fn local_app_data() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| WindowsApi::known_folder(windows::Win32::UI::Shell::FOLDERID_LocalAppData).ok())
}

fn cleanup_script_path() -> Option<PathBuf> {
    local_app_data().map(|dir| dir.join(CLEANUP_SCRIPT_RELATIVE))
}

fn powershell_path() -> PathBuf {
    std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe")
}

fn write_script(path: &Path) -> Result<()> {
    if std::fs::read(path).ok().as_deref() == Some(CLEANUP_SCRIPT.as_bytes()) {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("ps1.tmp");
    std::fs::write(&tmp, CLEANUP_SCRIPT.as_bytes())?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Per-user logon fallback. Task Scheduler creation is denied to standard
/// users on some machines (E_ACCESSDENIED), but a HKCU Run entry is always
/// writable and survives MSIX removal. It runs the same idempotent script,
/// which removes the entry once the package is gone and the desktop is clean.
fn register_logon_entry(script: &Path) -> std::io::Result<()> {
    let command = format!(
        "\"{}\" -NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -File \"{}\" -SkipUpdateWait",
        powershell_path().display(),
        script.display()
    );
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (run, _) = hkcu.create_subkey(r"Software\Microsoft\Windows\CurrentVersion\Run")?;
    run.set_value(CLEANUP_RUN_VALUE, &command)?;
    Ok(())
}

/// Register (or repair) both uninstall cleanup mechanisms. Called on every
/// service start so an existing/updated install self-heals without an
/// installer hook.
pub fn ensure_registered() -> Result<()> {
    ensure_registered_inner(false)
}

/// Installer entry point (`nai-os-service.exe install-wallpaper-cleanup`).
/// The MSIX guard is bypassed because the installer is launched through the
/// execution alias and already knows it is arming a packaged install.
pub fn ensure_registered_for_installer() -> Result<()> {
    ensure_registered_inner(true)
}

fn ensure_registered_inner(force: bool) -> Result<()> {
    // A dev-spawned service must not install user tasks; packaged installs are
    // the only lane that needs an out-of-package uninstall cleanup.
    if !force && !was_installed_using_msix() {
        return Ok(());
    }
    let Some(script) = cleanup_script_path() else {
        log::warn!("Could not resolve %LOCALAPPDATA%; wallpaper uninstall cleanup is unavailable");
        return Ok(());
    };
    write_script(&script)?;
    if let Err(err) = register_logon_entry(&script) {
        log::warn!("Could not arm the wallpaper cleanup logon entry: {err}");
    }
    match TaskSchedulerHelper::register_wallpaper_cleanup(&script) {
        Ok(()) => log::info!(
            "Armed wallpaper uninstall cleanup (scheduled task + logon entry) at {}",
            script.display()
        ),
        Err(err) => log::warn!(
            "Scheduled wallpaper cleanup task unavailable ({err}); the HKCU logon entry remains armed"
        ),
    }
    Ok(())
}

/// Run the reset immediately for the explicit service uninstall path, where
/// the package (and therefore the AppX removal event) still exists.
pub fn reset_for_uninstall() {
    let Some(script) = cleanup_script_path() else {
        log::warn!("Could not resolve %LOCALAPPDATA%; wallpaper was not reset");
        return;
    };
    if let Err(err) = write_script(&script) {
        log::warn!("Could not write wallpaper cleanup script: {err}");
    }
    if !script.is_file() {
        log::warn!(
            "Wallpaper cleanup script is unavailable at {}; wallpaper was not reset",
            script.display()
        );
        return;
    }
    let powershell = powershell_path();
    log::info!("Resetting NAI OS desktop wallpaper for uninstall");
    match Command::new(&powershell)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ])
        .arg(&script)
        .arg("-SkipPackageCheck")
        .creation_flags(0x0800_0000)
        .status()
    {
        Ok(status) if status.success() => {
            log::info!("Wallpaper uninstall cleanup finished");
        }
        Ok(status) => log::warn!("Wallpaper uninstall cleanup exited with {status}"),
        Err(err) => log::warn!("Could not start the wallpaper uninstall cleanup: {err}"),
    }
}

#[cfg(test)]
mod tests {
    use sha2::{Digest, Sha256};

    use super::CLEANUP_SCRIPT;

    #[test]
    fn cleanup_script_pins_the_bundled_wallpaper_hash() {
        let bytes = include_bytes!("../static/installer/nai_os_wallpaper_3.png");
        let hash: String = Sha256::digest(bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert!(
            CLEANUP_SCRIPT.contains(&hash),
            "the out-of-package cleanup script must know the exact NAI wallpaper bytes"
        );
    }
}
