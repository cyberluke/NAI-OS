# Build Files and publish a verified, offline NAI OS MSIX containing that exact package.
# Does not launch/install NAI OS or close any desktop application.
[CmdletBinding()]
param(
    [string]$FilesRepo = $(if ($env:NAI_FILES_REPO) { $env:NAI_FILES_REPO } else { Join-Path (Split-Path (Split-Path $PSScriptRoot -Parent) -Parent) "Files" }),
    [string]$Configuration = "Release",
    [string]$Platform = "x64",
    [switch]$Force,
    [switch]$RegisterFiles,
    [switch]$SkipFilesBuild,
    [switch]$AllowApplicationShutdown,
    [switch]$TrustCertificate
)
$ErrorActionPreference = 'Stop'
if ($Configuration -ne 'Release' -or $Platform -ne 'x64') {
    throw 'Automatic installer delivery requires Release/x64. Use -StageOnly for a non-delivery Files build.'
}
if ($SkipFilesBuild) {
    throw 'A full delivery cannot use -SkipBuild because the NAI version/lockfile changes its kernel inputs. Use -StageOnly -SkipBuild for registration-only work.'
}
$repo = Split-Path -Parent $PSScriptRoot
$stateDirectory = Join-Path $repo 'target\delivery'
New-Item -ItemType Directory -Force -Path $stateDirectory | Out-Null
$pendingPath = Join-Path $stateDirectory 'files-pending.json'
$latestPath = Join-Path $stateDirectory 'files-latest.json'
$lockPath = Join-Path $stateDirectory 'files-delivery.lock'
try { $lock = [IO.File]::Open($lockPath, 'OpenOrCreate', 'ReadWrite', 'None') }
catch { throw 'Another Files-to-NAI installer delivery is running. Do not start a competing delivery.' }
Push-Location $repo
try {
    $pfx = if ($env:NAI_MSIX_SIGNING_PFX) { $env:NAI_MSIX_SIGNING_PFX } else { '.cert/NAIOS.pfx' }
    $passwordFile = if ($env:NAI_MSIX_SIGNING_PASSWORD_FILE) { $env:NAI_MSIX_SIGNING_PASSWORD_FILE } else { '.cert/NAIOS.pfx.pwd' }
    if (-not (Test-Path -LiteralPath $pfx) -or
        ($null -eq $env:NAI_MSIX_SIGNING_PASSWORD -and -not (Test-Path -LiteralPath $passwordFile))) {
        throw 'Local MSIX signing credentials are missing. Configure the existing NAI_MSIX_SIGNING_PFX/password-file inputs before delivery.'
    }
    $current = (Get-Content -LiteralPath 'package.json' -Raw | ConvertFrom-Json).version
    $pending = if (Test-Path -LiteralPath $pendingPath) { Get-Content -LiteralPath $pendingPath -Raw | ConvertFrom-Json } else { $null }
    if ($pending -and $pending.appVersion -eq $current -and $pending.status -eq 'building') {
        $next = $current
        Write-Host "Resuming unfinished NAI OS $next delivery."
    } else {
        if ($current -notmatch '^(\d+)\.(\d+)\.(\d+)$') { throw 'Automatic patch delivery requires a stable three-part NAI OS version.' }
        $next = "$($Matches[1]).$($Matches[2]).$([int]$Matches[3] + 1)"
    }
    @{ schema = 1; status = 'building'; appVersion = $next; startedAt = [DateTime]::UtcNow.ToString('o') } |
        ConvertTo-Json | Set-Content -LiteralPath $pendingPath -Encoding utf8
    foreach ($relative in @('package.json', 'libs/core/deno.json', 'src/Cargo.toml', 'libs/core/Cargo.toml')) {
        $file = Join-Path $repo $relative
        $content = [IO.File]::ReadAllText($file)
        $pattern = if ($relative.EndsWith('.json')) { '"version"\s*:\s*"[^"]+"' } else { '(?m)^version\s*=\s*"[^"]+"' }
        $replacement = if ($relative.EndsWith('.json')) { '"version": "' + $next + '"' } else { 'version = "' + $next + '"' }
        if (-not [regex]::IsMatch($content, $pattern)) { throw "Version field missing in $relative" }
        $updated = [regex]::new($pattern).Replace($content, $replacement, 1)
        if ($content -ne $updated) { [IO.File]::WriteAllText($file, $updated, [Text.UTF8Encoding]::new($false)) }
    }
    & cargo update --offline -p NAI-OS
    if ($LASTEXITCODE -ne 0) { throw 'Cargo lockfile version synchronization failed.' }

    $files = @{
        FilesRepo = $FilesRepo; Configuration = $Configuration; Platform = $Platform; StageOnly = $true
        Force = $Force; Register = $RegisterFiles; AllowApplicationShutdown = $AllowApplicationShutdown; TrustCertificate = $TrustCertificate
    }
    & (Join-Path $PSScriptRoot 'build-files-app.ps1') @files
    if ($LASTEXITCODE -ne 0) { throw 'Files build/stage failed.' }
    & npx tsx scripts/files-bundle.ts --stage-only
    if ($LASTEXITCODE -ne 0) { throw 'Files staging verification failed.' }
    $manifest = Get-Content -LiteralPath 'src/static/files-app/manifest.json' -Raw | ConvertFrom-Json
    $target = 'x86_64-pc-windows-msvc'
    & (Join-Path $PSScriptRoot 'build-release-local.ps1') -PreparedFiles -Target $target
    if ($LASTEXITCODE -ne 0) { throw 'NAI OS installer delivery failed.' }
    $product = (Get-Content -LiteralPath 'src/tauri.conf.json' -Raw | ConvertFrom-Json).productName.Replace(' ', '.')
    $installer = Join-Path $repo "target\$target\release\bundle\msix\${product}_${next}.0_x64.msix"
    & npx tsx scripts/files-bundle.ts $installer
    if ($LASTEXITCODE -ne 0) { throw 'The final installer does not contain the required Files package.' }
    $receipt = Get-Content -LiteralPath ($installer + '.files.json') -Raw | ConvertFrom-Json
    $temporary = "$latestPath.pending-$PID"
    $receipt | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath $temporary -Encoding utf8
    [IO.File]::Move($temporary, $latestPath, $true)
    Remove-Item -LiteralPath $pendingPath -Force
    Write-Host "OK: NAI OS $next installer contains verified Files $($manifest.version): $installer"
} finally {
    Pop-Location
    $lock.Dispose()
}
