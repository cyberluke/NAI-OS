# NAI OS installer hook: on a FRESH install, set the bundled desktop wallpaper
# and make the NAI OS wallpaper showcase use it as a single static background
# (no slideshow).
#
# Runs de-elevated as the interactive user (invoked via RunAsUser from
# installer-hooks.nsh) so it writes the user's HKCU keys and AppData config.
#
# Fresh-config only: when a settings.json already exists the user has a working
# configuration (wallpaper choice, showcase on/off), and an update must not
# revert it. The hook therefore runs on every install (including /UPDATE) but
# becomes a no-op as soon as a config exists. The existing file is never read
# back and re-serialized here: Windows PowerShell 5.1 round-trips JSON lossily
# (ISO-8601 strings become `\/Date()\/`, `-Encoding UTF8` adds a BOM) and a BOM
# alone makes the Rust loader report the settings as corrupted.

param(
    [string]$WallpaperPath = (Join-Path $PSScriptRoot "nai_os_wallpaper_3.png"),
    # Explicit user-requested application; never reserialize existing settings.
    [switch]$ApplyWallpaper
)

$ErrorActionPreference = "Stop"

$cfg = Join-Path $env:APPDATA "com.naios.nai-os\settings.json"
$existingConfig = Test-Path -LiteralPath $cfg
if ($existingConfig -and -not $ApplyWallpaper) {
    Write-Output "WALLPAPER-SKIP: existing config, user choices preserved: $cfg"
    exit 0
}

# ---------------------------------------------------------------------------
# 1) Set the Windows native desktop wallpaper (SystemParametersInfo + registry)
# ---------------------------------------------------------------------------
if (-not (Test-Path -LiteralPath $WallpaperPath)) {
    Write-Output "WALLPAPER-ERROR: file not found: $WallpaperPath"
    exit 1
}

Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class WallpaperNative {
    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern int SystemParametersInfo(int uAction, int uParam, string lpvParam, int fuWinIni);
    public const int SPI_SETDESKWALLPAPER = 0x0014;
    public const int SPIF_UPDATEINIFILE = 0x01;
    public const int SPIF_SENDCHANGE = 0x02;
}
'@

# Keep the wallpaper valid across an uninstall/update or a moved checkout.
$assetDir = Join-Path $env:APPDATA "com.naios.nai-os\defaults"
New-Item -ItemType Directory -Force -Path $assetDir | Out-Null
$destination = Join-Path $assetDir "nai_os_wallpaper_3.png"
if ([IO.Path]::GetFullPath($WallpaperPath) -ne [IO.Path]::GetFullPath($destination)) {
    Copy-Item -LiteralPath $WallpaperPath -Destination $destination -Force
}
$WallpaperPath = $destination

# Fill preserves the image aspect ratio; no tiling.
$desk = "HKCU:\Control Panel\Desktop"
Set-ItemProperty -Path $desk -Name "Wallpaper" -Value $WallpaperPath -Type String
Set-ItemProperty -Path $desk -Name "WallpaperStyle" -Value "10" -Type String
Set-ItemProperty -Path $desk -Name "TileWallpaper" -Value "0" -Type String

$applied = [WallpaperNative]::SystemParametersInfo(
    [WallpaperNative]::SPI_SETDESKWALLPAPER,
    0,
    $WallpaperPath,
    [WallpaperNative]::SPIF_UPDATEINIFILE -bor [WallpaperNative]::SPIF_SENDCHANGE
)
if ($applied -eq 0) {
    throw [System.ComponentModel.Win32Exception]::new([Runtime.InteropServices.Marshal]::GetLastWin32Error())
}

Write-Output "WALLPAPER-SET: $WallpaperPath"
if ($existingConfig) { exit 0 }

# ---------------------------------------------------------------------------
# 2) Seed the NAI OS config with the wallpaper showcase slideshow OFF
#    The fresh-install default has the showcase ON (SeelenWallSettings.enabled
#    defaults true); the wallpaper-manager widget owns the slideshow painting,
#    so it is turned off so no rotating background runs over the wallpaper.
# ---------------------------------------------------------------------------
$dir = Split-Path -Parent $cfg
New-Item -ItemType Directory -Force -Path $dir | Out-Null
$seed = [pscustomobject]@{
    byWidget = [pscustomobject]@{
        '@seelen/wallpaper-manager' = [pscustomobject]@{ enabled = $false }
    }
}
# BOM-less UTF-8: `Set-Content -Encoding UTF8` under Windows PowerShell 5.1 emits a
# BOM, which serde_json rejects ("expected value") and the app then treats the
# settings file as corrupted.
$utf8NoBom = New-Object System.Text.UTF8Encoding($false)
[System.IO.File]::WriteAllText($cfg, ($seed | ConvertTo-Json -Depth 20), $utf8NoBom)
Write-Output "WALLPAPER-SHOWCASE-SEEDED-OFF: $cfg"

Write-Output "WALLPAPER-OK"
