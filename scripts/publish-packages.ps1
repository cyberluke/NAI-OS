param(
    [string]$Tag = "",
    [string]$Repo = "cyberluke/NAI-OS",
    [string]$Id = "",
    [string]$OutDir = "target/packages",
    [string]$TargetBranch = "nai"
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

$repoRoot = Split-Path -Parent $PSScriptRoot
Push-Location $repoRoot
try {
    $pkgVersion = (Get-Content -LiteralPath "package.json" -Raw | ConvertFrom-Json).version
    if (-not $Tag) {
        $Tag = "pkg-$pkgVersion"
    }
    $baseUrl = "https://github.com/$Repo/releases/download/$Tag"

    $argsList = @("tsx", "scripts/build-packages.ts", "--out", $OutDir, "--index-base-url", $baseUrl)
    if ($Id) { $argsList += @("--id", $Id) }

    & npx @argsList
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    $assets = @((Join-Path $OutDir "packages-index.json"))
    $index = Get-Content -LiteralPath (Join-Path $OutDir "packages-index.json") -Raw | ConvertFrom-Json
    foreach ($entry in $index.packages) {
        if (-not $Id -or ($Id.Split(",") -contains $entry.id)) {
            $archive = Join-Path $OutDir "$($entry.id)-$($entry.version).nai-pkg"
            if (Test-Path -LiteralPath $archive) {
                $assets += $archive
            }
        }
    }

    Write-Host "[publish-packages] uploading $($assets.Count) assets to $Repo release $Tag..." -ForegroundColor Cyan
    $exists = $true
    try {
        & gh release view $Tag --repo $Repo | Out-Null
    } catch {
        $exists = $false
    }
    if (-not $exists) {
        & gh release create $Tag @assets --repo $Repo --target $TargetBranch --title "NAI OS Component Packages $pkgVersion" --notes "Modular split component packages (.nai-pkg) and packages-index.json"
    } else {
        & gh release upload $Tag @assets --repo $Repo --clobber
    }
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
} finally {
    Pop-Location
}
