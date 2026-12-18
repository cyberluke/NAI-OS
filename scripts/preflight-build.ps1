# NAI OS release-build preflight. Runs automatically before `npm run build`
# (npm `prebuild` hook). Catches the expensive failure modes early — missing
# signing key, unresolvable .NET SDK, missing Files checkout, low disk — so a
# 30-60 minute pipeline never dies after the first few minutes for a reason
# that was visible upfront.
#
# Exit codes: 0 = ready to build, 1 = hard prerequisite missing (build would
# fail anyway), 2 = warnings only (build can proceed; feature degradation).

[CmdletBinding()]
param(
    [string]$FilesRepo = $(if ($env:NAI_FILES_REPO) { $env:NAI_FILES_REPO } else { Join-Path (Split-Path (Split-Path $PSScriptRoot -Parent) -Parent) "Files" })
)

$ErrorActionPreference = "Stop"
$repo = Resolve-Path (Join-Path $PSScriptRoot "..")
$failures = @()
$warnings = @()

function Write-Step([string]$text) { Write-Host "==> $text" }
function Write-OK([string]$text) { Write-Host "  OK:   $text" }
function Write-Warn([string]$text) { Write-Host "  WARN: $text"; $script:warnings += $text }
function Write-Fail([string]$text) { Write-Host "  FAIL: $text"; $script:failures += $text }

Write-Step "NAI OS build preflight ($repo)"

# ---- 1. release SHA256SUMS signing key -------------------------------------
# build.rs minisign-signs SHA256SUMS in release unless NAI_LOCAL_BUILD is
# set (placeholder signature). CI exports the real secret; local machines use
# either the local-dev key or NAI_LOCAL_BUILD.
Write-Step "Signing prerequisites"
if ($env:NAI_LOCAL_BUILD) {
    Write-OK "NAI_LOCAL_BUILD is set - placeholder SHA256SUMS signature (local build)"
} elseif ($env:TAURI_SIGNING_PRIVATE_KEY) {
    Write-OK "TAURI_SIGNING_PRIVATE_KEY present ($($env:TAURI_SIGNING_PRIVATE_KEY.Length) chars)"
} else {
    Write-Fail @"
TAURI_SIGNING_PRIVATE_KEY is missing (build.rs will panic in release).
Options:
  1. CI: export the TAURI_SIGNING_PRIVATE_KEY(_PASSWORD) secrets (release.yml).
  2. Local dev key:  npx tauri signer generate -p <password> -w "$env:USERPROFILE\.tauri\NAI OS.key"
     then set:        `$env:TAURI_SIGNING_PRIVATE_KEY = (Get-Content "$env:USERPROFILE\.tauri\NAI OS.key" -Raw).Trim()
                      `$env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = "<password>"
  3. Local placeholder signature: `$env:NAI_LOCAL_BUILD = "1"` (see scripts/build-release-local.ps1)
"@
}

# ---- 2. .NET SDK for the bundled Files build -------------------------------
Write-Step ".NET SDK for Files (build:files)"
$filesGlobalJson = Join-Path $FilesRepo "global.json"
$requiredSdk = $null
if (Test-Path $filesGlobalJson) {
    $requiredSdk = (Get-Content $filesGlobalJson -Raw | ConvertFrom-Json).sdk.version
}
if (-not $requiredSdk) {
    Write-Fail "Files global.json not found at $filesGlobalJson - clone https://github.com/files-community/Files or pass -FilesRepo"
} else {
    $dotnet = Get-Command dotnet -ErrorAction SilentlyContinue
    $resolved = $false
    if ($dotnet) {
        $resolved = & dotnet --list-sdks 2>$null | Select-String -Pattern "^$([regex]::Escape($requiredSdk))" -Quiet
    }
    if (-not $resolved) {
        # Per-user .NET 11 install used before GA (see build-files-app.ps1).
        $userDotnetExe = Join-Path $env:USERPROFILE ".dotnet11\dotnet.exe"
        if (Test-Path $userDotnetExe) {
            $resolved = & $userDotnetExe --list-sdks 2>$null | Select-String -Pattern "^$([regex]::Escape($requiredSdk))" -Quiet
        }
    }
    if ($resolved) {
        Write-OK ".NET SDK $requiredSdk resolvable (auto-resolution covers the per-user install)"
    } else {
        Write-Fail ".NET SDK $requiredSdk (Files/global.json) not found. Install it or run dotnet-install per-user (build-files-app.ps1 auto-resolves .dotnet11)."
    }
}

# ---- 3. Files checkout ------------------------------------------------------
Write-Step "Bundled Files checkout"
if (Test-Path (Join-Path $FilesRepo "src\Files.App\Files.App.csproj")) {
    Write-OK "Files checkout at $FilesRepo"
} else {
    Write-Fail "Files checkout missing at $FilesRepo (build:files would throw)."
}

# ---- 4. staged/bundled payload ----------------------------------------------
Write-Step "Bundled payload"
$filesAppManifest = Join-Path $repo "src\static\files-app\manifest.json"
if (Test-Path $filesAppManifest) {
    $m = Get-Content $filesAppManifest -Raw | ConvertFrom-Json
    if ($m.packageName -eq 'NAI.Files') {
        Write-OK "files-app staged: $($m.packageName) $($m.version) (will be rebuilt by build:files)"
    } else {
        Write-Warn "files-app staged with pre-rename identity '$($m.packageName)' $($m.version): the shell installs only NAI.Files; replace src/static/files-app with a NAI.Files build."
    }
} else {
    Write-Warn "files-app not staged yet - build:files will stage it (requires the Files build to succeed)."
}
foreach ($optional in @(
    @{ Name = "FFmpeg 9 (Pulse trim)";       Path = "src\static\ffmpeg\ffmpeg.exe" },
    @{ Name = "Demucs runtime (Pulse split)"; Path = "src\static\demucs\python\python.exe" }
)) {
    if (Test-Path (Join-Path $repo $optional.Path)) { Write-OK "$($optional.Name) present" }
    else { Write-Warn "$($optional.Name) missing - the Pulse feature degrades (run the fetch-* script to enable)." }
}

# ---- 5. WebView2 offline installer cache ------------------------------------
Write-Step "WebView2 offline installer"
$webview2Cache = Get-ChildItem (Join-Path $env:LOCALAPPDATA "tauri") -Recurse -Filter "MicrosoftEdgeWebView2RuntimeInstaller*.exe" -ErrorAction SilentlyContinue | Select-Object -First 1
if ($webview2Cache) {
    Write-OK "offline installer cached ($([math]::Round($webview2Cache.Length / 1MB, 0)) MB) - tauri build embeds it offline"
} else {
    Write-Warn "WebView2 offline installer not cached - tauri build will download ~205 MB once (bundled thereafter)."
}

# ---- 6. disk space ----------------------------------------------------------
Write-Step "Disk space"
$drive = [System.IO.Path]::GetPathRoot($repo)
$freeGb = [math]::Round((Get-PSDrive ($drive.TrimEnd('\').TrimEnd(':'))).Free / 1GB, 1)
if ($freeGb -lt 3) {
    Write-Fail "only $freeGb GB free on $drive - the pipeline needs ~4-6 GB (Files MSIX + demucs + WebView2 + installer)."
} elseif ($freeGb -lt 8) {
    Write-Warn "$freeGb GB free on $drive - tight for a demucs-enabled build; consider cleaning target\ or Files\artifacts."
} else {
    Write-OK "$freeGb GB free on $drive"
}

# ---- 7. render-safety static lint (deterministic, before build) -------------
# Catches the "Cannot read properties of undefined (reading 'r')" class of
# unguarded reactive deref in the settings/dialog render paths. Runs the same
# deterministic, non-compiling AST check as `npm run check:render-safety`. It is
# advisory here (warns, never hard-blocks a release) because the lint is a
# heuristic, not a proof — run `npm run check:render-safety` to block on it.
Write-Step "Render-safety static lint (scripts/lint-render-safety.mjs)"
try {
    $lintOut = & node (Join-Path $PSScriptRoot "lint-render-safety.mjs") --all 2>&1
    $code = $LASTEXITCODE
    if ($code -eq 0) {
        Write-OK "render-safety lint clean (strongly prefer this state before shipping)"
    } else {
        Write-Warn "render-safety lint reported unguarded reactive derefs (see below). Review before shipping:"
        $lintOut | ForEach-Object { Write-Host "    $_" }
    }
} catch {
    Write-Warn "render-safety lint could not run ($($_.Exception.Message)) - not blocking the build."
}

# ---- summary ----------------------------------------------------------------
Write-Host ""
if ($failures.Count -gt 0) {
    Write-Host "PREFLIGHT FAILED ($($failures.Count) hard issue(s)):" -ForegroundColor Red
    $failures | ForEach-Object { Write-Host "  - $_" -ForegroundColor Red }
    exit 1
}
if ($warnings.Count -gt 0) {
    Write-Host "PREFLIGHT OK - $($warnings.Count) warning(s):" -ForegroundColor Yellow
    $warnings | ForEach-Object { Write-Host "  - $_" -ForegroundColor Yellow }
    exit 0
}
Write-Host "PREFLIGHT OK - ready to build." -ForegroundColor Green
exit 0
