# Fetches the latest yt-dlp.exe release into the bundled static resources
# (src/static/yt-dlp/yt-dlp.exe). The binary ships with the app: it is bundled
# into the installer via the Tauri `resources` map (`static` -> `static`) and
# resolved at runtime from the resource dir, so playback never depends on a
# machine-level yt-dlp install.
#
# Run this whenever the bundled yt-dlp needs refreshing:
#   pwsh ./scripts/fetch-yt-dlp.ps1
#
# Source of truth: https://github.com/yt-dlp/yt-dlp/releases/latest

$ErrorActionPreference = "Stop"

$targetDir = Join-Path $PSScriptRoot "..\src\static\yt-dlp"
$target = Join-Path $targetDir "yt-dlp.exe"
$url = "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe"

New-Item -ItemType Directory -Path $targetDir -Force | Out-Null
Invoke-WebRequest -Uri $url -OutFile $target -UseBasicParsing

$version = & $target --version 2>&1
if ($LASTEXITCODE -ne 0) {
    Remove-Item -LiteralPath $target -Force
    throw "Downloaded yt-dlp failed its --version probe: $version"
}

$size = (Get-Item -LiteralPath $target).Length
Write-Host "OK: bundled yt-dlp $version ($size bytes) at $target"