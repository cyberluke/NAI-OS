# NAI catalog one-click uninstall lane.
#
# Runs through the same package worker queue as installs. The plan comes from
# the app's real Windows uninstall registration (MSI product code, NSIS
# uninstaller or a portable directory); the catalog supplies only fallbacks.
#
# Silent behaviour:
# - MSI: `msiexec /x {ProductCode} /quiet /norestart`
# - NSIS/Electron: the registered uninstaller with `/S`
# - Portable ZIP: remove the declared per-user install directory
#
# Per-machine MSI/NSIS entries require elevation; `-Elevated` uses
# `Start-Process -Verb RunAs`, which shows the normal Windows UAC prompt.

[CmdletBinding()]
param(
    [string]$MsiProductCode = '',
    [string]$UninstallerPath = '',
    [string]$UninstallArgs = '',
    [string]$InstallDir = '',
    [switch]$Portable,
    [switch]$Elevated
)

$ErrorActionPreference = 'Stop'

function Start-ProcessWithMode {
    param(
        [Parameter(Mandatory = $true)][string]$FilePath,
        [string[]]$Arguments = @()
    )
    if ($Elevated) {
        Write-Host "NAI_UNINSTALL_ELEVATED $FilePath"
        return Start-Process -FilePath $FilePath -ArgumentList $Arguments -Verb RunAs -Wait -PassThru
    }
    return Start-Process -FilePath $FilePath -ArgumentList $Arguments -Wait -PassThru
}

function Test-AllowedInstallDir {
    param([string]$Path)
    if ([string]::IsNullOrWhiteSpace($Path)) { return $false }
    $expanded = [Environment]::ExpandEnvironmentVariables($Path).Trim().TrimEnd('\')
    if ([string]::IsNullOrWhiteSpace($expanded)) { return $false }
    $full = [IO.Path]::GetFullPath($expanded)
    $allowed = @(
        [Environment]::GetFolderPath('LocalApplicationData'),
        $env:ProgramFiles,
        ${env:ProgramFiles(x86)}
    ) | Where-Object { -not [string]::IsNullOrWhiteSpace($_) }
    foreach ($root in $allowed) {
        $rootFull = [IO.Path]::GetFullPath($root).TrimEnd('\')
        if ($full.Equals($rootFull, [StringComparison]::OrdinalIgnoreCase)) { return $false }
        if ($full.StartsWith($rootFull + '\', [StringComparison]::OrdinalIgnoreCase)) { return $true }
    }
    return $false
}

if ($MsiProductCode) {
    $arguments = @('/x', $MsiProductCode, '/quiet', '/norestart')
    Write-Host ("NAI_UNINSTALL_MSI " + ($arguments -join ' '))
    $process = Start-ProcessWithMode -FilePath 'msiexec.exe' -Arguments $arguments
    if ($null -ne $process.ExitCode -and $process.ExitCode -ne 0 -and $process.ExitCode -ne 3010) {
        throw "NAI_UNINSTALL_MSI_FAILED exit=$($process.ExitCode) code=$MsiProductCode"
    }
    Write-Host "NAI_UNINSTALL_MSI_OK exit=$($process.ExitCode)"
    exit 0
}

if ($UninstallerPath) {
    if (-not (Test-Path -LiteralPath $UninstallerPath)) {
        throw "NAI_UNINSTALLER_MISSING $UninstallerPath"
    }
    $arguments = @()
    if ($UninstallArgs) {
        $arguments = @($UninstallArgs -split '\s+' | Where-Object { $_ })
    }
    if (-not ($arguments | Where-Object { $_ -match '^(/S|/silent|/quiet|--uninstall)$' })) {
        $arguments += '/S'
    }
    Write-Host ("NAI_UNINSTALL_EXE " + $UninstallerPath + ' ' + ($arguments -join ' '))
    $process = Start-ProcessWithMode -FilePath $UninstallerPath -Arguments $arguments
    if ($null -ne $process.ExitCode -and $process.ExitCode -ne 0 -and $process.ExitCode -ne 3010) {
        throw "NAI_UNINSTALL_EXE_FAILED exit=$($process.ExitCode) file=$UninstallerPath"
    }
    Write-Host "NAI_UNINSTALL_EXE_OK exit=$($process.ExitCode)"
    exit 0
}

if ($Portable -or $InstallDir) {
    if (-not (Test-AllowedInstallDir -Path $InstallDir)) {
        throw "NAI_UNINSTALL_DIR_REFUSED $InstallDir"
    }
    $expanded = [Environment]::ExpandEnvironmentVariables($InstallDir)
    Write-Host "NAI_UNINSTALL_PORTABLE $expanded"
    if (Test-Path -LiteralPath $expanded) {
        Remove-Item -LiteralPath $expanded -Recurse -Force
    }
    Write-Host 'NAI_UNINSTALL_PORTABLE_OK'
    exit 0
}

throw 'NAI_UNINSTALL_PLAN_EMPTY'
