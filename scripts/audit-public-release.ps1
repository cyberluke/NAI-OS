<#
.SYNOPSIS
    Public-release gate: fail when private data would leak from the source tree
    or from the built MSIX payload.

.DESCRIPTION
    Two scans:

      1. Every git-tracked file (text, under 1 MB) for generic secret and
         private-infrastructure patterns, plus suspicious file names.
      2. The newest built MSIX (or -MsixPath): entry names, text payloads, and
         the literal strings inside NAI-OS.exe.

    Organisation-specific markers are NEVER committed to this script. Supply
    them at invocation time, for example:

        $env:NAI_PUBLIC_RELEASE_MARKERS = 'internal-host,internal-model-prefix,C:\work'
        pwsh ./scripts/audit-public-release.ps1

    or pass -ExtraMarkers 'internal-host','internal-model-prefix'.

.PARAMETER MsixPath
    Explicit MSIX to inspect. Defaults to the newest MSIX under target/.

.PARAMETER SkipMsix
    Only scan the source tree (useful before any build exists).

.PARAMETER ExtraMarkers
    Additional literal or regex markers (in addition to the env variable).

.OUTPUTS
    A findings table. Exit code 0 = clean, 1 = findings.
#>
#requires -Version 7

param(
    [string]$MsixPath = "",
    [switch]$SkipMsix,
    [string[]]$ExtraMarkers = @()
)

$ErrorActionPreference = 'Stop'

$repoCandidate = Split-Path -Parent $PSScriptRoot
$gitRootRaw = & git -C $repoCandidate rev-parse --show-toplevel 2>$null
if ($LASTEXITCODE -eq 0 -and -not [string]::IsNullOrWhiteSpace($gitRootRaw)) {
    $root = $gitRootRaw.Trim()
    $useGit = $true
} else {
    $root = (Resolve-Path -LiteralPath $repoCandidate).Path
    $useGit = $false
}

$textExtensions = '\.(json|js|mjs|cjs|ts|tsx|jsx|svelte|yml|yaml|toml|ini|cfg|conf|txt|md|ps1|psm1|rs|py|xml|html|css|scss|nsi|nsh|gitmodules)$'
$binaryExtensions = '\.(png|jpe?g|gif|ico|bmp|webp|exe|dll|msix|msixbundle|whl|onnx|onnxe|bin|zip|7z|gz|pdf|pyc|pyd|pdb|lib|so|dylib|mp4|mov|wav|mp3|flac|ogg|ttf|otf|woff2?|safetensors|nupkg)$'

# Generic markers: safe to commit, they describe classes of leak, not our data.
$generic = [ordered]@{
    'azure-foundry-host' = 'services\.ai\.azure\.com'
    'private-ip'         = '\b(?:10\.\d{1,3}|192\.168|172\.(?:1[6-9]|2\d|3[01]))\.\d{1,3}\.\d{1,3}\b'
    'google-api-key'     = 'AIza[0-9A-Za-z_-]{35}'
    'openai-style-key'   = '(?<![A-Za-z0-9_-])sk-(?:proj-|svcacct-|admin-)?[A-Za-z0-9]{20,}'
    'github-token'       = 'ghp_[A-Za-z0-9]{30,}'
    'aws-access-key'     = 'AKIA[0-9A-Z]{16}'
    'slack-token'        = 'xox[baprs]-[A-Za-z0-9-]{10,}'
    'private-key-block'  = '-----BEGIN [A-Z ]*PRIVATE KEY-----'
    'hardcoded-secret'   = '(?i)(api[_-]?key|client[_-]?secret|password)\s*[:=]\s*["''][^"'']{12,}["'']'
    'drive-root-private' = '[A-Za-z]:\\+_[A-Za-z0-9]'
}

$markers = [ordered]@{}
foreach ($key in $generic.Keys) { $markers[$key] = $generic[$key] }

$extra = @()
if ($env:NAI_PUBLIC_RELEASE_MARKERS) {
    $extra += $env:NAI_PUBLIC_RELEASE_MARKERS -split ','
}
$extra += $ExtraMarkers
$i = 0
foreach ($marker in $extra) {
    $trimmed = $marker.Trim()
    if (-not $trimmed) { continue }
    $i++
    $markers["extra-$i"] = [regex]::Escape($trimmed)
}

$findings = [System.Collections.Generic.List[object]]::new()

function Add-Finding([string]$Scope, [string]$File, [string]$Marker) {
    $findings.Add([pscustomobject]@{ Scope = $Scope; Marker = $Marker; File = $File })
}

function Test-Text([string]$text, [string]$scope, [string]$file) {
    foreach ($key in $markers.Keys) {
        if ($text -cmatch $markers[$key]) { Add-Finding $scope $file $key }
    }
}

$suspiciousName = '(?i)(^|/)(\.env(?!\.example$)(\..*)?|prefs\.json|model\.api_key|credentials?\.(json|txt|xml)|[^/]+\.(pfx|p12|pem|key))$'
$thirdParty = '(?i)(node_modules|site-packages|\.venv|/obj/|/bin/|dist-packages)'
$publicCerts = '(?i)(cacert\.pem|certifi|mozilla.*certs)'

# ── 1. Source tree (git-tracked when inside git, otherwise filesystem) ──────
if ($useGit) {
    $tracked = & git -C $root ls-files
} else {
    $ignoredDirs = '[\\/](\.git|\.cert|node_modules|target|dist|dist-runtime|vendor|\.venv|__pycache__|artifacts|\.diagnostics|\.secrets)[\\/]'
    $tracked = Get-ChildItem -Recurse -File -LiteralPath $root |
        Where-Object { $_.FullName -notmatch $ignoredDirs } |
        ForEach-Object { $_.FullName.Substring($root.Length).TrimStart('\', '/').Replace('\', '/') }
}
foreach ($rel in $tracked) {
    $full = Join-Path $root $rel
    if (-not (Test-Path -LiteralPath $full -PathType Leaf)) { continue }
    if ($rel -match $thirdParty) { continue }

    if ($rel -match $suspiciousName -and $rel -notmatch $publicCerts) {
        Add-Finding 'repo-name' $rel 'suspicious-filename'
    }
    if ($rel -notmatch $textExtensions) { continue }

    $info = Get-Item -LiteralPath $full
    if ($info.Length -gt 1MB) { continue }

    try {
        $text = Get-Content -LiteralPath $full -Raw -ErrorAction Stop
    } catch {
        continue
    }
    Test-Text $text 'repo' $rel
}

# ── 2. Built MSIX ─────────────────────────────────────────────────────────
if (-not $SkipMsix) {
    if (-not $MsixPath) {
        $MsixPath = Get-ChildItem -Recurse -File -Filter '*.msix' -Path (Join-Path $root 'target') -ErrorAction SilentlyContinue |
            Where-Object { $_.FullName -match '\\bundle\\msix\\' } |
            Sort-Object LastWriteTime -Descending |
            Select-Object -First 1 -ExpandProperty FullName
    }
    if (-not $MsixPath -or -not (Test-Path -LiteralPath $MsixPath)) {
        Write-Warning "no MSIX found; run again after a release build or pass -SkipMsix"
    } else {
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        $zip = [System.IO.Compression.ZipFile]::OpenRead($MsixPath)
        $scanned = 0
        $bytes = 0
        foreach ($entry in $zip.Entries) {
            $name = $entry.FullName
            if ($name -match $thirdParty) { continue }
            if ($name -match $suspiciousName -and $name -notmatch $publicCerts) {
                Add-Finding 'msix-name' $name 'suspicious-filename'
            }
            if ($entry.Length -eq 0 -or $entry.Length -gt 3MB) { continue }
            if ($name -eq 'AppxBlockMap.xml') { continue }
            if ($name -notmatch $textExtensions) { continue }
            if ($bytes -gt 1GB) { break }

            $reader = [System.IO.StreamReader]::new($entry.Open())
            $text = $reader.ReadToEnd()
            $reader.Dispose()
            $scanned++
            $bytes += $entry.Length
            Test-Text $text 'msix' $name
        }

        $exe = $zip.Entries | Where-Object { $_.FullName -match '(?i)(^|/)NAI[._-]?OS\.exe$' } | Select-Object -First 1
        if ($exe) {
            $stream = $exe.Open()
            $memory = [System.IO.MemoryStream]::new()
            $stream.CopyTo($memory)
            $stream.Dispose()
            $ascii = [System.Text.Encoding]::ASCII.GetString($memory.ToArray())
            $memory.Dispose()
            Test-Text $ascii 'msix-exe' $exe.FullName
        }
        $zip.Dispose()
        Write-Host "MSIX scanned: $scanned text entries, $([math]::Round($bytes / 1MB, 0)) MB ($MsixPath)"
    }
}

# ── Result ────────────────────────────────────────────────────────────────
if ($findings.Count -gt 0) {
    $findings |
        Sort-Object Scope, Marker, File |
        Format-Table -AutoSize
    Write-Host ""
    Write-Error "PUBLIC-RELEASE AUDIT FAILED: $($findings.Count) finding(s)" -ErrorAction Continue
    exit 1
}

Write-Host "PUBLIC-RELEASE AUDIT PASSED: no markers found"
exit 0
