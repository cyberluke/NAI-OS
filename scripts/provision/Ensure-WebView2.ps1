# Ensures the Microsoft Edge WebView2 Evergreen Runtime is installed.
#
# The NAI OS shell renders inside WebView2, so this is a BOOT prerequisite:
# the elevated product installer must run it before the first launch (or the
# MSIX must declare a pinned WebView2 framework PackageDependency). The runtime
# provisioning component `webview2-evergreen` is the repair path for an already
# running shell.
#
# Usage:
#   pwsh ./scripts/provision/Ensure-WebView2.ps1            # current user
#   pwsh ./scripts/provision/Ensure-WebView2.ps1 -Elevated  # UAC / installer

param(
    [switch]$Elevated
)

$ErrorActionPreference = "Stop"

function Test-WebView2 {
    $paths = @(
        "${env:ProgramFiles(x86)}\Microsoft\EdgeWebView\Application",
        "$env:ProgramFiles\Microsoft\EdgeWebView\Application"
    )
    foreach ($path in $paths) {
        if ($path -and (Get-ChildItem -LiteralPath $path -Directory -ErrorAction SilentlyContinue)) {
            return $true
        }
    }
    $keys = @(
        "HKLM:\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}",
        "HKLM:\SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}",
        "HKCU:\SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"
    )
    foreach ($key in $keys) {
        if (Test-Path $key) { return $true }
    }
    return $false
}

if (Test-WebView2) {
    Write-Host "[webview2] runtime present"
    exit 0
}

$url = "https://go.microsoft.com/fwlink/p/?LinkId=2124703"
$installer = Join-Path $env:TEMP "MicrosoftEdgeWebView2Setup.exe"
Write-Host "[webview2] downloading Evergreen bootstrapper"
Invoke-WebRequest -Uri $url -OutFile $installer -UseBasicParsing

try {
    if ($Elevated) {
        $process = Start-Process -FilePath $installer -ArgumentList "/silent", "/install" -Verb RunAs -Wait -PassThru
    } else {
        $process = Start-Process -FilePath $installer -ArgumentList "/silent", "/install" -Wait -PassThru
    }
    $code = $process.ExitCode
} finally {
    Remove-Item -LiteralPath $installer -Force -ErrorAction SilentlyContinue
}

if (-not (Test-WebView2)) {
    throw "WebView2 bootstrapper exited $code but the runtime is still not registered"
}

Write-Host "[webview2] installed"
exit 0
