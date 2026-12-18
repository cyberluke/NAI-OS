param(
    [string]$Id = "",
    [switch]$All,
    [string]$Version = "",
    [string]$OutDir = "target/packages",
    [switch]$SkipBuild,
    [switch]$IncludeRuntime,
    [switch]$Rollback
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

$repoRoot = Split-Path -Parent $PSScriptRoot
Push-Location $repoRoot
try {
    $pkg = Get-AppxPackage "NAI.NAIOS" | Select-Object -First 1
    if (-not $pkg) {
        throw "NAI.NAIOS is not installed; install core MSIX first."
    }
    $cli = Join-Path $pkg.InstallLocation "nai-os-cli.exe"
    if (-not (Test-Path -LiteralPath $cli)) {
        $cli = Join-Path $pkg.InstallLocation "nai-os-service.exe"
    }
    if (-not (Test-Path -LiteralPath $cli)) {
        $cli = Join-Path $env:LOCALAPPDATA "Microsoft\WindowsApps\nai-os-service.exe"
    }
    if (-not (Test-Path -LiteralPath $cli)) {
        throw "Neither nai-os-cli.exe nor nai-os-service.exe was found for $($pkg.InstallLocation)"
    }

    if ($Rollback) {
        if (-not $Id) { throw "-Id is required with -Rollback" }
        Write-Host "[deploy-package] rolling back $Id..." -ForegroundColor Yellow
        & $cli package rollback $Id
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        return
    }

    if (-not $All -and -not $Id) {
        throw "Specify -Id <package-id> (e.g. apps-launcher, store-catalog, fancy-toolbar) or -All"
    }

    $coreSemver = ($pkg.Version.Split('.') | Select-Object -First 3) -join '.'
    $argsList = @("tsx", "scripts/build-packages.ts", "--out", $OutDir, "--min-core-version", $coreSemver)
    if ($Id) { $argsList += @("--id", $Id) }
    if ($Version) { $argsList += @("--pkg-version", $Version) }
    if ($SkipBuild) { $argsList += "--skip-build" }
    if ($IncludeRuntime) { $argsList += "--include-runtime" }

    Write-Host "[deploy-package] building split package(s)..." -ForegroundColor Cyan
    & npx @argsList
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    $indexFile = Join-Path $OutDir "packages-index.json"
    $index = Get-Content -LiteralPath $indexFile -Raw | ConvertFrom-Json
    $targetIds = if ($Id) { $Id.Split(",") | ForEach-Object { $_.Trim() } | Where-Object { $_ } } else { $index.packages | ForEach-Object { $_.id } }

    foreach ($pkgId in $targetIds) {
        $entry = $index.packages | Where-Object { $_.id -eq $pkgId } | Select-Object -First 1
        if (-not $entry) {
            throw "Package '$pkgId' missing from $indexFile"
        }
        $fileProp = $entry.PSObject.Properties['fileName']
        if (-not $fileProp) { $fileProp = $entry.PSObject.Properties['file'] }
        $relFile = if ($fileProp -and $fileProp.Value) { [string]$fileProp.Value } else { "$($entry.id)-$($entry.version).nai-pkg" }
        $localPkg = Join-Path (Resolve-Path -LiteralPath $OutDir).Path $relFile
        $urlProp = $entry.PSObject.Properties['url']
        $installTarget = if (Test-Path -LiteralPath $localPkg -PathType Leaf) { $localPkg } elseif ($urlProp -and $urlProp.Value) { [string]$urlProp.Value } else { throw "No local file or URL for '$pkgId'" }
        Write-Host "[deploy-package] hot-installing $($entry.id)@$($entry.version) into live NAI OS..." -ForegroundColor Green
        & $cli package install $installTarget
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    }
} finally {
    Pop-Location
}
