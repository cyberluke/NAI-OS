# Fetches the latest FFmpeg 9 release (Gyan "essentials" build) into the bundled
# static resources (src/static/ffmpeg/ffmpeg.exe + ffprobe.exe). The binaries ship
# with the app: they are bundled into the installer via the Tauri `resources` map
# (`static` -> `static`) and resolved at runtime from the resource dir, so media
# tooling never depends on a machine-level FFmpeg install.
#
# The same stage directory feeds the bundled Files file manager: build-files-app.ps1
# copies these binaries into the Files checkout so the Pulse trim feature works inside
# the packaged Files app as well.
#
# Run this whenever the bundled FFmpeg needs refreshing:
#   pwsh ./scripts/fetch-ffmpeg.ps1
#
# Source of truth: https://www.gyan.dev/ffmpeg/builds/ (ffmpeg-release-essentials.zip
# tracks the latest stable release line; the script refuses to stage a major version
# other than 9 so "latest FFmpeg 9" stays pinned).

[CmdletBinding()]
param(
    [string]$ExpectedMajor = "9"
)

$ErrorActionPreference = "Stop"

$targetDir = Join-Path $PSScriptRoot "..\src\static\ffmpeg"
$stageDir = Join-Path $env:TEMP "nai-os-ffmpeg-stage"
$zipPath = Join-Path $stageDir "ffmpeg-release-essentials.zip"

New-Item -ItemType Directory -Path $targetDir -Force | Out-Null
New-Item -ItemType Directory -Path $stageDir -Force | Out-Null

Write-Host "Downloading FFmpeg release essentials build (https://www.gyan.dev/ffmpeg/builds/)..."
# curl.exe resumes an interrupted download; Invoke-WebRequest cannot.
& curl.exe -L -C - -o $zipPath "https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-essentials.zip" --retry 5 --retry-delay 3 -sS
if ($LASTEXITCODE -ne 0) { throw "FFmpeg download failed (curl exit $LASTEXITCODE)." }

$extractDir = Join-Path $stageDir "extract"
if (Test-Path -LiteralPath $extractDir) { Remove-Item -LiteralPath $extractDir -Recurse -Force }
Expand-Archive -LiteralPath $zipPath -DestinationPath $extractDir -Force

$binDir = Get-ChildItem -LiteralPath $extractDir -Directory | Select-Object -First 1
if (-not $binDir) { throw "FFmpeg archive has no root directory." }
$binDir = Join-Path $binDir.FullName "bin"

foreach ($tool in @("ffmpeg", "ffprobe")) {
    $source = Join-Path $binDir "$tool.exe"
    if (-not (Test-Path -LiteralPath $source)) { throw "FFmpeg archive is missing $tool.exe." }
    Copy-Item -LiteralPath $source -Destination (Join-Path $targetDir "$tool.exe") -Force
}

# Verify both binaries and capture the version string
$version = & (Join-Path $targetDir "ffmpeg.exe") -version 2>&1 | Select-Object -First 1
if ($LASTEXITCODE -ne 0) {
    Remove-Item -LiteralPath (Join-Path $targetDir "ffmpeg.exe") -Force
    Remove-Item -LiteralPath (Join-Path $targetDir "ffprobe.exe") -Force
    throw "Downloaded ffmpeg.exe failed its -version probe: $version"
}
& (Join-Path $targetDir "ffprobe.exe") -version 2>&1 | Out-Null
if ($LASTEXITCODE -ne 0) {
    Remove-Item -LiteralPath (Join-Path $targetDir "ffprobe.exe") -Force
    throw "Downloaded ffprobe.exe failed its -version probe."
}

if ($version -notmatch "ffmpeg version $ExpectedMajor\.") {
    Remove-Item -LiteralPath (Join-Path $targetDir "ffmpeg.exe") -Force
    Remove-Item -LiteralPath (Join-Path $targetDir "ffprobe.exe") -Force
    throw "Expected FFmpeg $ExpectedMajor (latest of the $ExpectedMajor line), got: $version. Update ExpectedMajor or the source URL."
}

$ffmpegSize = (Get-Item -LiteralPath (Join-Path $targetDir "ffmpeg.exe")).Length
$ffprobeSize = (Get-Item -LiteralPath (Join-Path $targetDir "ffprobe.exe")).Length
Remove-Item -LiteralPath $stageDir -Recurse -Force
Write-Host "OK: bundled $version"
Write-Host "    ffmpeg.exe  ($ffmpegSize bytes)  -> $targetDir\ffmpeg.exe"
Write-Host "    ffprobe.exe ($ffprobeSize bytes) -> $targetDir\ffprobe.exe"