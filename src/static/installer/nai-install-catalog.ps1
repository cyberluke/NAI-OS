# NAI catalog one-click installer lane.
#
# This is the ONLY download/run path used by the AI Apps catalog for entries
# whose distributor publishes a direct Windows installer (EXE/MSI) or a portable
# ZIP. It is invoked by `store::install` through the existing package worker
# queue, so the UI still receives a job id, progress state, and a terminal
# receipt.
#
# Design rules:
# - No dynamically constructed or encoded payloads. The script is committed
#   source and receives only literal arguments from the catalog entry.
# - Download to the user's temp directory, verify SHA-256 when the release
#   publishes one, then run the installer and wait for its exit code.
# - Never delete an existing application directory for ZIP installs: overlay
#   the new build so user data and settings survive.
# - Exit non-zero on every failure; the worker queue records stdout/stderr and
#   the post-install detection is the final authority.

[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$Url,

    [ValidateSet('exe', 'msi', 'zip')]
    [string]$InstallerKind = 'exe',

    [string]$Sha256 = '',

    [string]$SilentArgs = '',

    [string]$InstallDir = '',

    [string]$FileName = '',

    [switch]$Elevated
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

function Resolve-FileName {
    param([string]$RawUrl, [string]$Requested)
    if ($Requested) { return $Requested }
    $path = ([Uri]$RawUrl).AbsolutePath
    $name = [IO.Path]::GetFileName($path)
    if (-not $name) { $name = 'installer.exe' }
    return ($name -replace '[\\/:*?"<>|]', '_')
}

$tempRoot = Join-Path $env:TEMP 'nai-catalog-install'
New-Item -ItemType Directory -Force -Path $tempRoot | Out-Null
$name = Resolve-FileName -RawUrl $Url -Requested $FileName
$target = Join-Path $tempRoot $name

Write-Host "NAI_INSTALL_DOWNLOAD $Url"
Invoke-WebRequest -Uri $Url -OutFile $target -UseBasicParsing
$size = (Get-Item -LiteralPath $target).Length
Write-Host "NAI_INSTALL_DOWNLOADED $name $size bytes"

if ($Sha256) {
    $actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $target).Hash.ToLowerInvariant()
    $expected = $Sha256.ToLowerInvariant()
    if ($actual -ne $expected) {
        throw "NAI_INSTALL_SHA256_MISMATCH expected=$expected actual=$actual"
    }
    Write-Host "NAI_INSTALL_SHA256_OK $actual"
}

function Invoke-Msi {
    param([string]$Path, [string]$Args)
    $log = Join-Path $tempRoot ('msi-' + [IO.Path]::GetFileNameWithoutExtension($Path) + '.log')
    $arguments = @('/i', $Path, '/norestart', '/L*v', $log)
    if ($Args) {
        $arguments += ($Args -split '\s+' | Where-Object { $_ })
    } else {
        $arguments += '/quiet'
    }
    Write-Host ("NAI_INSTALL_MSI " + ($arguments -join ' '))
    if ($Elevated) {
        Write-Host 'NAI_INSTALL_MSI_ELEVATED'
        $process = Start-Process -FilePath 'msiexec.exe' -ArgumentList $arguments -Verb RunAs -Wait -PassThru
    } else {
        $process = Start-Process -FilePath 'msiexec.exe' -ArgumentList $arguments -Wait -PassThru
    }
    if ($null -ne $process.ExitCode -and $process.ExitCode -ne 0 -and $process.ExitCode -ne 3010) {
        throw "NAI_INSTALL_MSI_FAILED exit=$($process.ExitCode) log=$log"
    }
    Write-Host "NAI_INSTALL_MSI_OK exit=$($process.ExitCode) log=$log"
}

function Invoke-Zip {
    param([string]$Path, [string]$Destination)
    if (-not $Destination) {
        throw 'NAI_INSTALL_ZIP_DESTINATION_MISSING'
    }
    New-Item -ItemType Directory -Force -Path $Destination | Out-Null
    Write-Host "NAI_INSTALL_ZIP_EXTRACT $Destination"
    Expand-Archive -LiteralPath $Path -DestinationPath $Destination -Force
    Write-Host "NAI_INSTALL_ZIP_OK $Destination"
}

switch ($InstallerKind.ToLowerInvariant()) {
    'msi' {
        Invoke-Msi -Path $target -Args $SilentArgs
    }
    'zip' {
        Invoke-Zip -Path $target -Destination $InstallDir
    }
    default {
        $arguments = @()
        if ($SilentArgs) {
            $arguments = @($SilentArgs -split '\s+' | Where-Object { $_ })
            Write-Host ("NAI_INSTALL_EXE_SILENT " + ($arguments -join ' '))
        }
        if ($Elevated) {
            Write-Host 'NAI_INSTALL_EXE_ELEVATED'
            $process = Start-Process -FilePath $target -ArgumentList $arguments -Verb RunAs -Wait -PassThru
        } else {
            $process = Start-Process -FilePath $target -ArgumentList $arguments -Wait -PassThru
        }
        if ($null -ne $process.ExitCode -and $process.ExitCode -ne 0 -and $process.ExitCode -ne 3010) {
            throw "NAI_INSTALL_EXE_FAILED exit=$($process.ExitCode) file=$target"
        }
        Write-Host "NAI_INSTALL_EXE_OK exit=$($process.ExitCode)"
    }
}

Write-Host 'NAI_INSTALL_OK'
exit 0
