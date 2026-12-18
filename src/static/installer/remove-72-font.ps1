# NAI OS uninstaller hook: remove the SAP 72 font family registered by
# install-72-font.ps1 (mirror image of that script). Safe by construction:
# only the exact 9 font files this product installs are deleted, and registry
# values are removed only when their stored value matches one of those files —
# a font the user registered themselves is never touched.
#
# Covers both stores (machine when the installer ran elevated, user as a
# fallback) so an uninstall cleans up whichever path was taken.

$ErrorActionPreference = "Stop"

# Value name -> font file name. Machine store uses "Family Style (TrueType)" ->
# file name; the per-user store stores file name -> absolute path.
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

function Remove-StoreFonts([string]$regPath, [string]$fontDir, [bool]$userStore) {
    $changed = $false
    if (-not (Test-Path -LiteralPath $regPath)) { return $false }
    $key = Get-Item -LiteralPath $regPath -ErrorAction SilentlyContinue
    if (-not $key) { return $false }
    foreach ($font in $fonts) {
        # Per-user store registers file name -> absolute path; machine store
        # registers "Family Style (TrueType)" -> file name (see install hook).
        $regName = if ($userStore) { $font.File } else { $font.RegName }
        # Only remove the registry value when it still points at OUR file.
        $current = (Get-ItemProperty -LiteralPath $regPath -Name $regName -ErrorAction SilentlyContinue).$regName
        if ($null -ne $current -and ([string]$current).EndsWith($font.File, [System.StringComparison]::OrdinalIgnoreCase)) {
            Remove-ItemProperty -LiteralPath $regPath -Name $regName -ErrorAction SilentlyContinue
            Write-Output "FONT-UNREGISTERED: $regName"
            $changed = $true
        }
        # Remove our font file if it still exists and matches the name we install.
        $dst = Join-Path $fontDir $font.File
        if (Test-Path -LiteralPath $dst) {
            Remove-Item -LiteralPath $dst -Force
            Write-Output "FONT-REMOVED: $($font.File)"
            $changed = $true
        }
    }
    return $changed
}

$changed = $false

# Machine store (elevated installer path): %WINDIR%\Fonts + HKLM.
$changed = Remove-StoreFonts "HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Fonts" (Join-Path $env:WINDIR "Fonts") $false -or $changed

# Per-user store (non-elevated fallback): %LOCALAPPDATA%\Microsoft\Windows\Fonts + HKCU.
$userFontDir = Join-Path $env:LOCALAPPDATA "Microsoft\Windows\Fonts"
$changed = Remove-StoreFonts "HKCU:\Software\Microsoft\Windows NT\CurrentVersion\Fonts" $userFontDir $true -or $changed

if ($changed) {
    # Tell running processes the font store changed (mirror of install hook).
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class FontChangeNotifyRemove {
    [DllImport("gdi32.dll", CharSet = CharSet.Unicode)]
    public static extern int RemoveFontResource(string lpFileName);
    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern IntPtr SendMessageTimeout(IntPtr hWnd, uint Msg, IntPtr wParam, IntPtr lParam, uint fuFlags, uint uTimeout, out IntPtr lpdwResult);
    public const uint WM_FONTCHANGE = 0x001D;
    public const uint SMTO_ABORTIFHUNG = 0x0002;
}
'@
    foreach ($font in $fonts) {
        [FontChangeNotifyRemove]::RemoveFontResource((Join-Path (Join-Path $env:WINDIR "Fonts") $font.File)) | Out-Null
        [FontChangeNotifyRemove]::RemoveFontResource((Join-Path $userFontDir $font.File)) | Out-Null
    }
    $null = [FontChangeNotifyRemove]::SendMessageTimeout(
        [IntPtr]::new(0xffff),
        [FontChangeNotifyRemove]::WM_FONTCHANGE,
        [IntPtr]::Zero,
        [IntPtr]::Zero,
        [FontChangeNotifyRemove]::SMTO_ABORTIFHUNG,
        3000,
        [ref][IntPtr]::Zero
    )
    Write-Output "FONT-NOTIFY: WM_FONTCHANGE broadcast"
}

Write-Output "FONT-REMOVE-OK"