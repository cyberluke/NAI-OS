# NAI OS installer hook: register the bundled SAP 72 font family (and 72 Mono)
# with the Windows font store so the family is usable system-wide — by WebView2
# widgets (NAI OS core UI) and by the WinUI Files app (ContentControlThemeFontFamily).
#
# Machine-wide when run elevated (the NSIS installer is perMachine): writes
# HKLM and %WINDIR%\Fonts. Otherwise falls back to the per-user font store
# (HKCU + %LOCALAPPDATA%\Microsoft\Windows\Fonts), which requires no elevation.
# Idempotent: files are copied only when the source is newer, and registry
# values are only written when missing or stale.

$ErrorActionPreference = "Stop"

$sourceDir = Join-Path $PSScriptRoot "..\fonts\72"
if (-not (Test-Path -LiteralPath $sourceDir)) {
    Write-Output "FONT-SKIP: source dir not found: $sourceDir"
    exit 0
}

# ── target store: machine-wide (elevated) or per-user (fallback) ─────────────
$principal = New-Object Security.Principal.WindowsPrincipal(
    [Security.Principal.WindowsIdentity]::GetCurrent()
)
$isElevated = $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if ($isElevated) {
    $fontDir = Join-Path $env:WINDIR "Fonts"
    $regPath = "HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Fonts"
    $store = "machine"
} else {
    $fontDir = Join-Path $env:LOCALAPPDATA "Microsoft\Windows\Fonts"
    New-Item -ItemType Directory -Force -Path $fontDir | Out-Null
    $regPath = "HKCU:\Software\Microsoft\Windows NT\CurrentVersion\Fonts"
    $store = "user"
}
Write-Output "FONT-STORE: $store ($fontDir)"

# Value name -> font file name. Machine store uses the standard Windows font
# store convention "Family Style (TrueType)" -> file name in %WINDIR%\Fonts.
# Per-user store (no elevation) uses file name -> absolute path, matching how
# Windows itself registers per-user fonts.
$fonts = @(
    @{ RegName = "72 (TrueType)";             File = "72-Regular.ttf" },
    @{ RegName = "72 Bold (TrueType)";        File = "72-Bold.ttf" },
    @{ RegName = "72 Italic (TrueType)";      File = "72-Italic.ttf" },
    @{ RegName = "72 Bold Italic (TrueType)"; File = "72-BoldItalic.ttf" },
    @{ RegName = "72 Light (TrueType)";       File = "72-Light.ttf" },
    @{ RegName = "72 Semibold (TrueType)";    File = "72-Semibold.ttf" },
    @{ RegName = "72 Black (TrueType)";       File = "72-Black.ttf" },
    @{ RegName = "72 Mono (TrueType)";        File = "72Mono-Regular.ttf" },
    @{ RegName = "72 Mono Bold (TrueType)";   File = "72Mono-Bold.ttf" }
)

$changed = $false
foreach ($font in $fonts) {
    $src = Join-Path $sourceDir $font.File
    if (-not (Test-Path -LiteralPath $src)) {
        Write-Output "FONT-WARN: missing $($font.File), skipping"
        continue
    }
    $dst = Join-Path $fontDir $font.File
    $copy = $false
    if (-not (Test-Path -LiteralPath $dst)) {
        $copy = $true
    } else {
        $srcInfo = Get-Item -LiteralPath $src
        $dstInfo = Get-Item -LiteralPath $dst
        if ($srcInfo.Length -ne $dstInfo.Length -or $srcInfo.LastWriteTime -gt $dstInfo.LastWriteTime) {
            $copy = $true
        }
    }
    if ($copy) {
        Copy-Item -LiteralPath $src -Destination $dst -Force
        Write-Output "FONT-COPIED: $($font.File)"
        $changed = $true
    }

    $regName = if ($store -eq "machine") { $font.RegName } else { $font.File }
    $regValue = if ($store -eq "machine") { $font.File } else { $dst }
    $current = (Get-ItemProperty -Path $regPath -Name $regName -ErrorAction SilentlyContinue).$regName
    if ($current -ne $regValue) {
        New-ItemProperty -Path $regPath -Name $regName -Value $regValue -PropertyType String -Force | Out-Null
        Write-Output "FONT-REGISTERED: $regName = $regValue"
        $changed = $true
    }
}

# Notify running applications (Explorer, WebView2 processes, Files) that the
# font store changed, so newly-launched UI picks the family up without reboot.
if ($changed) {
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class FontChangeNotify {
    [DllImport("gdi32.dll", CharSet = CharSet.Unicode)]
    public static extern int AddFontResource(string lpFileName);
    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern IntPtr SendMessageTimeout(IntPtr hWnd, uint Msg, IntPtr wParam, IntPtr lParam, uint fuFlags, uint uTimeout, out IntPtr lpdwResult);
    public const uint WM_FONTCHANGE = 0x001D;
    public const uint SMTO_ABORTIFHUNG = 0x0002;
}
'@
    # Register each file explicitly so AddFontResource returns >0; a result of 0
    # merely means "already loaded" after a prior call in the same session.
    Get-ChildItem -LiteralPath $sourceDir -Filter "*.ttf" | ForEach-Object {
        [FontChangeNotify]::AddFontResource($_.FullName) | Out-Null
    }
    $null = [FontChangeNotify]::SendMessageTimeout(
        [IntPtr]::new(0xffff),  # HWND_BROADCAST
        [FontChangeNotify]::WM_FONTCHANGE,
        [IntPtr]::Zero,
        [IntPtr]::Zero,
        [FontChangeNotify]::SMTO_ABORTIFHUNG,
        3000,
        [ref][IntPtr]::Zero
    )
    Write-Output "FONT-NOTIFY: WM_FONTCHANGE broadcast"
}

Write-Output "FONT-OK"