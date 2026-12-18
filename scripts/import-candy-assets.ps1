# Copyright (c) NAI OS
# Licensed under the MIT License.
#
# Imports the canonical upstream SVG assets (real files only) from a local
# checkout of https://github.com/EliverLara/candy-icons and
# https://github.com/EliverLara/Sweet-folders into src/static/iconpacks.
#
# Symlinks are NOT copied as files. Every upstream symlink (alias) is recorded
# in <pack>/aliases.json mapping alias name -> canonical imported asset path so
# the runtime can resolve freedesktop-style icon names without understanding
# Unix symlinks.
#
# Usage:
#   pwsh ./scripts/import-candy-assets.ps1 -Upstream <candy-icons checkout> [-SweetFolders <Sweet-folders checkout>]
#
# The script is idempotent: existing identical assets are left untouched and
# renamed/stale files from previous imports are not deleted automatically.

param(
    [Parameter(Mandatory = $true)]
    [string]$Upstream,
    [string]$SweetFolders = ""
)

$ErrorActionPreference = "Stop"

$packRoot = Join-Path $PSScriptRoot "..\src\static\iconpacks\candy-icons"
$packRoot = [System.IO.Path]::GetFullPath($packRoot)

if (-not (Test-Path (Join-Path $Upstream ".git"))) {
    throw "Upstream path is not a git checkout of candy-icons: $Upstream"
}

# ---------------------------------------------------------------------------
# 1. Collect upstream real files + symlinks per category
# ---------------------------------------------------------------------------

# category dirs in upstream (first path segment after the size dir, if any)
$categories = @{
    "apps"        = "apps/scalable"
    "mimetypes"   = "mimetypes/scalable"
    "devices"     = "devices/scalable"
    "preferences" = "preferences/scalable"
    "status"      = "status/scalable"
    "places"      = $null # handled separately (16/48 size dirs)
}

function Get-UpstreamEntries([string]$subPath) {
    $entries = git -C $Upstream ls-tree -r HEAD -- $subPath
    if ($LASTEXITCODE -ne 0) { throw "git ls-tree failed for $subPath" }
    return $entries
}

$allAliases = @{}   # alias basename -> canonical relative asset path (forward slashes)
$imported = @{}     # canonical relative path -> absolute source path

foreach ($cat in $categories.Keys) {
    $sub = $categories[$cat]
    if ($null -eq $sub) { continue }
    $entries = Get-UpstreamEntries $sub
    $dest = Join-Path $packRoot $cat
    New-Item -ItemType Directory -Force -Path $dest | Out-Null

    foreach ($line in $entries) {
        $parts = $line -split "\s+"
        $mode = $parts[0]
        $relPath = $parts[3]
        $name = ($relPath -split "/")[-1]

        if ($mode -eq "100644") {
            # real file -> import by basename (flat layout, collision-free by convention)
            $src = Join-Path $Upstream ($relPath -replace "/", "\")
            $target = Join-Path $dest $name
            if (-not (Test-Path $target) -or
                (Get-FileHash $src -Algorithm SHA256).Hash -ne (Get-FileHash $target -Algorithm SHA256).Hash) {
                Copy-Item -LiteralPath $src -Destination $target -Force
            }
            $imported["$cat/$name"] = $relPath
        }
        elseif ($mode -eq "120000") {
            $allAliases[$name] = $null # target resolved later
        }
    }
    Write-Output "imported $cat : $(Get-ChildItem -LiteralPath $dest -Filter *.svg | Measure-Object | Select-Object -ExpandProperty Count) svg files"
}

# ---------------------------------------------------------------------------
# 2. places (size dirs: 48 first, then 16 only when a name has no 48px real file)
# ---------------------------------------------------------------------------

$placesDest = Join-Path $packRoot "places"
New-Item -ItemType Directory -Force -Path $placesDest | Out-Null

foreach ($size in @("48", "16")) {
    $entries = Get-UpstreamEntries "places/$size"
    foreach ($line in $entries) {
        $parts = $line -split "\s+"
        $mode = $parts[0]
        $relPath = $parts[3]
        $name = ($relPath -split "/")[-1]
        if ($mode -ne "100644") { continue }
        $target = Join-Path $placesDest $name
        # prefer the 48px artwork when both sizes exist as real files
        if ($size -eq "16" -and (Test-Path $target)) { continue }
        $src = Join-Path $Upstream ($relPath -replace "/", "\")
        if (-not (Test-Path $target) -or
            (Get-FileHash $src -Algorithm SHA256).Hash -ne (Get-FileHash $target -Algorithm SHA256).Hash) {
            Copy-Item -LiteralPath $src -Destination $target -Force
        }
        $imported["places/$name"] = $relPath
    }
}
Write-Output "imported places : $(Get-ChildItem -LiteralPath $placesDest -Filter *.svg | Measure-Object | Select-Object -ExpandProperty Count) svg files"

# ---------------------------------------------------------------------------
# 3. Resolve symlink chains to canonical imported assets and write aliases.json
# ---------------------------------------------------------------------------

# build name -> canonical upstream path map for imported assets (per category)
$canonicalByName = @{}
foreach ($entry in $imported.GetEnumerator()) {
    $name = ($entry.Key -split "/")[-1]
    if (-not $canonicalByName.ContainsKey($name.ToLowerInvariant())) {
        $canonicalByName[$name.ToLowerInvariant()] = $entry.Key
    }
}

# resolve every symlink: alias name -> upstream target path -> imported asset
$resolved = @{}
$unresolved = @()

foreach ($cat in $categories.Keys) {
    $sub = $categories[$cat]
    if ($null -eq $sub) { continue }
    foreach ($line in (Get-UpstreamEntries $sub)) {
        $parts = $line -split "\s+"
        if ($parts[0] -ne "120000") { continue }
        $relPath = $parts[3]
        $name = ($relPath -split "/")[-1]
        $target = $parts[4]
        $targetName = ($target -split "/")[-1]
        $key = $targetName.ToLowerInvariant()
        if ($canonicalByName.ContainsKey($key)) {
            $resolved[$name] = $canonicalByName[$key]
        }
        else {
            $unresolved += "$relPath -> $target"
        }
    }
}

foreach ($size in @("48", "16")) {
    foreach ($line in (Get-UpstreamEntries "places/$size")) {
        $parts = $line -split "\s+"
        if ($parts[0] -ne "120000") { continue }
        $relPath = $parts[3]
        $name = ($relPath -split "/")[-1]
        $target = $parts[4]
        $targetName = ($target -split "/")[-1]
        $key = $targetName.ToLowerInvariant()
        if ($canonicalByName.ContainsKey($key)) {
            if (-not $resolved.ContainsKey($name)) {
                $resolved[$name] = $canonicalByName[$key]
            }
        }
        else {
            $unresolved += "$relPath -> $target"
        }
    }
}

$aliases = $resolved.GetEnumerator() | Sort-Object Name | ForEach-Object {
    [PSCustomObject]@{ alias = $_.Key; asset = $_.Value }
}
$aliasesPath = Join-Path $packRoot "aliases.json"
$aliases | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath $aliasesPath -Encoding utf8
Write-Output "aliases.json: $($aliases.Count) aliases written ($($unresolved.Count) unresolved: $($unresolved -join '; '))"

# ---------------------------------------------------------------------------
# 4. Sweet-Rainbow folders (48px set + 16px semantic/color variants)
# ---------------------------------------------------------------------------

if ($SweetFolders -and (Test-Path (Join-Path $SweetFolders ".git"))) {
    $rainbowDest = Join-Path $PSScriptRoot "..\src\static\iconpacks\sweet-rainbow\folders"
    $rainbowDest = [System.IO.Path]::GetFullPath($rainbowDest)
    New-Item -ItemType Directory -Force -Path $rainbowDest | Out-Null

    $seen = @{}
    foreach ($size in @("48", "16")) {
        $entries = git -C $SweetFolders ls-tree -r HEAD -- "Sweet-Rainbow/Places/$size"
        foreach ($line in $entries) {
            $parts = $line -split "\s+"
            if ($parts[0] -ne "100644") { continue }
            $relPath = $parts[3]
            $name = ($relPath -split "/")[-1]
            if ($seen.ContainsKey($name.ToLowerInvariant())) { continue }
            $seen[$name.ToLowerInvariant()] = $true
            $src = Join-Path $SweetFolders ($relPath -replace "/", "\")
            Copy-Item -LiteralPath $src -Destination (Join-Path $rainbowDest $name) -Force
        }
    }
    Write-Output "sweet-rainbow folders : $(Get-ChildItem -LiteralPath $rainbowDest -Filter *.svg | Measure-Object | Select-Object -ExpandProperty Count) svg files"
}
else {
    Write-Output "sweet-rainbow: skipped (no -SweetFolders checkout provided)"
}