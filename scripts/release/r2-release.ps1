# Copyright (c) NAI OS / NANOTRIK.AI
# Licensed under the MIT License.
#
# r2-release.ps1 — publish a signed NAI OS release to the sovereign Cloudflare R2
# bucket served at `s4.nai-haus.com` (free internet egress, no GitHub release
# asset dependency, De-Google / anti-lock-in distribution).
#
# What it does for one version:
#   1. Copies the signed MSIX (+ optional portable .zip for scoop) and their
#      SHA-256 sums into an immutable, versioned path:
#        s3://<bucket>/nai-os/<version>/<asset>            (immutable, cached long)
#   2. Writes `latest.json` at the bucket root so winget/scoop/choco (and your
#      own updater) always resolve the current stable version without a manifest
#      bump per channel:
#        s3://<bucket>/latest.json                          (mutable, short TTL)
#   3. Prints the canonical public URLs for the given version.
#
# Third-party packages installed by this portal (winget/scoop/chocolatey) never
# pull from GitHub: they all point at https://www.nai-haus.com/... directly.
#
# Requirements:
#   - AWS CLI with R2 S3 endpoint (see docs/RELEASING.md) or an S3-compatible client.
#   - Credentials exposed as standard AWS env vars (AWS_ACCESS_KEY_ID / AWS_SECRET_ACCESS_KEY)
#     scoped to the R2 token with `ObjectRead`/`ObjectWrite` on this bucket only.
#
# Usage:
#   $env:CLOUDFLARE_R2_BUCKET        = "nai-os-dist"
#   $env:CLOUDFLARE_R2_ENDPOINT      = "https://<accountid>.r2.cloudflarestorage.com"
#   pwsh ./scripts/release/r2-release.ps1 -Version 2.8.73 -Msix target/release/bundle/msix/NAI.OS_2.8.73_x64.msix
#   pwsh ./scripts/release/r2-release.ps1 -Version 2.8.73 -Msix <path> -Zip <path> -Latest

param(
    [Parameter(Mandatory = $true)]
    [string]$Version,                       # e.g. 2.8.73 (also carries pre-release like 2.8.73-nightly.20261112)

    [Parameter(Mandatory = $true)]
    [string]$Msix,                          # path to the signed .msix artifact

    [string]$Zip = "",                      # optional path to a signed portable .zip (for scoop)

    [string]$Channel = "latest",            # label of the stable pointer section to update

    [switch]$Latest,                        # also update latest.json for this version
    [switch]$SkipUpload                     # dry-run: only print what would be pushed
)

$ErrorActionPreference = "Stop"
$bucket   = $env:CLOUDFLARE_R2_BUCKET
$endpoint = $env:CLOUDFLARE_R2_ENDPOINT
if (-not $bucket -or -not $endpoint) {
    throw "Set CLOUDFLARE_R2_BUCKET and CLOUDFLARE_R2_ENDPOINT before running."
}

# ---- versions are semver-ish; normalize leading 'v' if present -------------
$version = $Version.Trim()
if ($version.StartsWith("v")) { $version = $version.Substring(1) }

$msix   = [IO.Path]::GetFullPath($Msix)
if (-not (Test-Path -LiteralPath $msix -PathType Leaf)) { throw "MSIX not found: $Msix" }
if ($Zip) {
    $zip = [IO.Path]::GetFullPath($Zip)
    if (-not (Test-Path -LiteralPath $zip -PathType Leaf)) { throw "Zip not found: $Zip" }
}

function Get-Sha256([string]$path) {
    (Get-FileHash -Algorithm SHA256 -LiteralPath $path).Hash.ToLowerInvariant()
}

# ---- immutable versioned object keys ----------------------------------------
function R2-Key([string]$asset) { "nai-os/$version/$asset" }

$msixKey = R2-Key ([IO.Path]::GetFileName($msix))
$assets = [System.Collections.ArrayList]::new()
$null = $assets.Add([pscustomobject]@{ Key=$msixKey; Path=$msix; Kind='msix' })
if ($Zip) {
    $null = $assets.Add([pscustomobject]@{ Key=(R2-Key ([IO.Path]::GetFileName($zip))); Path=$zip; Kind='zip' })
}

Write-Host "==> Publishing NAI OS v$version to s4.nai-haus.com ($bucket)"
foreach ($a in $assets) {
    Write-Host "  - $($a.Key)  ($([math]::Round((Get-Item -LiteralPath $a.Path).Length/1MB,1)) MB, sha256 $((Get-Sha256 $a.Path).Substring(0,16))...)"
}

# ---- SHA-256 sidecar files (one per asset) ----------------------------------
$sumsDir = Join-Path $env:TEMP "naios-r2-$(Get-Random)"
New-Item -ItemType Directory -Path $sumsDir -Force | Out-Null
try {
    foreach ($a in $assets) {
        $base = [IO.Path]::GetFileNameWithoutExtension($a.Path)
        $sum = Join-Path $sumsDir "$($base).sha256"
        $hash = Get-Sha256 $a.Path
        "$hash  $([IO.Path]::GetFileName($a.Path))" | Set-Content -LiteralPath $sum -Encoding ascii
        $null = $assets.Add([pscustomobject]@{ Key="$($a.Key).sha256"; Path=$sum; Kind='sha' })
    }

    # ---- latest.json -------------------------------------------------------
    $latest = [ordered]@{
        schemaVersion = 1
        channel       = $Channel
        version       = $version
        publishedAt   = [DateTime]::UtcNow.ToString("o")
        artifacts     = [ordered]@{
            msix = [ordered]@{
                uri      = "https://www.nai-haus.com/$($assets | Where-Object Kind -eq 'msix' | Select-Object -First 1 -ExpandProperty Key)"
                sha256   = (Get-Sha256 $msix)
                size     = (Get-Item -LiteralPath $msix).Length
            }
        }
    }
    if ($Zip) {
        $latest.artifacts.zip = [ordered]@{
            uri    = "https://www.nai-haus.com/$($assets | Where-Object Kind -eq 'zip' | Select-Object -First 1 -ExpandProperty Key)"
            sha256 = (Get-Sha256 $zip)
            size   = (Get-Item -LiteralPath $zip).Length
        }
    }
    $latestPath = Join-Path $sumsDir "latest.json"
    ($latest | ConvertTo-Json -Depth 6) | Set-Content -LiteralPath $latestPath -Encoding utf8

    if (-not $SkipUpload) {
        Write-Host "==> Uploading $($assets.Count) immutable assets + latest.json"
        foreach ($a in $assets) {
            & aws s3 cp "$($a.Path)" "s3://$bucket/$($a.Key)" `
                --endpoint-url $endpoint --quiet
            if ($LASTEXITCODE -ne 0) { throw "R2 upload failed for $($a.Key)" }
        }
        if ($Latest) {
            & aws s3 cp "$latestPath" "s3://$bucket/latest.json" `
                --endpoint-url $endpoint --quiet --cache-control "no-cache"
            if ($LASTEXITCODE -ne 0) { throw "latest.json upload failed" }
            Write-Host "==> latest.json updated -> Channel: $Channel, Version: $version"
        }
    } else {
        Write-Host "==> [dry-run] would upload:"
        foreach ($a in $assets) { Write-Host "    aws s3 cp $($a.Path) s3://$bucket/$($a.Key)" }
        if ($Latest) { Write-Host "    aws s3 cp $latestPath s3://$bucket/latest.json --cache-control no-cache" }
    }

    Write-Host ""
    Write-Host "Release available at:"
    Write-Host "  MSIX : https://www.nai-haus.com/$($assets | Where-Object Kind -eq 'msix' | Select-Object -First 1 -ExpandProperty Key)"
    Write-Host "  SUM  : https://www.nai-haus.com/$($assets | Where-Object Kind -eq 'msix' | Select-Object -First 1 -ExpandProperty Key).sha256"
    if ($Zip) {
        Write-Host "  ZIP  : https://www.nai-haus.com/$($assets | Where-Object Kind -eq 'zip' | Select-Object -First 1 -ExpandProperty Key)"
    }
    Write-Host "  INDEX: https://www.nai-haus.com/latest.json  (updated when -Latest is set)"
}
finally {
    Remove-Item -LiteralPath $sumsDir -Recurse -Force -ErrorAction SilentlyContinue
}