<#
.SYNOPSIS
  Auto-installs the classic Win apps + agentic toolchains declared in
  auto-install.json (winget) and bootstraps Chocolatey.

.DESCRIPTION
  Run detached by the NSIS installer (POSTINSTALL hook) after a fresh install.
  The installer token is elevated (perMachine), which is exactly what the
  elevation-requiring pieces need: Node.js machine MSI, the Chocolatey
  bootstrap, and any machine-scope winget package. Reads auto-install.json
  next to this script, checks each item with `winget list` and installs the
  missing ones silently. Already-installed items are skipped, so re-running is
  a no-op. Logs to %TEMP%\nai-os-auto-install.log.

  PowerShell 5.1 compatible (launched via powershell.exe from the installer).
#>
$ErrorActionPreference = "SilentlyContinue"

$manifestPath = Join-Path $PSScriptRoot "auto-install.json"
$logPath = Join-Path $env:TEMP "nai-os-auto-install.log"

function Write-Log($message) {
    $line = "[{0}] {1}" -f (Get-Date -Format "yyyy-MM-dd HH:mm:ss"), $message
    Add-Content -LiteralPath $logPath -Value $line -Encoding UTF8
}

Write-Log "NAI OS auto-install starting (winget apps + toolchains)."

try {
    $manifest = Get-Content -LiteralPath $manifestPath -Raw -Encoding UTF8 | ConvertFrom-Json
} catch {
    Write-Log "Failed to read manifest ($manifestPath): $_"
    exit 1
}

$winget = Get-Command winget -ErrorAction SilentlyContinue
if (-not $winget) {
    Write-Log "winget (App Installer) is not available; skipping winget-based auto-install."
} else {
    foreach ($item in @($manifest.apps) + @($manifest.toolchains)) {
        $id = [string]$item.wingetId
        $name = [string]$item.name
        if (-not $id) {
            continue
        }
        Write-Log "Checking $name ($id)..."
        & winget list --id $id --exact --accept-source-agreements *> $null
        if ($LASTEXITCODE -eq 0) {
            Write-Log "  already installed, skipping."
            continue
        }
        Write-Log "  installing..."
        & winget install --id $id --exact --silent --accept-package-agreements --accept-source-agreements --disable-interactivity *>> $logPath
        if ($LASTEXITCODE -eq 0) {
            Write-Log "  installed OK."
        } else {
            Write-Log "  install failed with exit code $LASTEXITCODE (see log above)."
        }
    }
}

# Chocolatey: the bootstrap (and every choco install) requires administrator
# rights. The installer token is elevated, so bootstrap here (always — nothing
# in the NAI installer is opt-in); runtime choco installs go through the
# queue's UAC wrapper. The script skips machines that already have choco.
$choco = Get-Command choco -ErrorAction SilentlyContinue
if (-not $choco) {
    Write-Log "Provisioning Chocolatey (elevated bootstrap)..."
    try {
        [System.Net.ServicePointManager]::SecurityProtocol = [System.Net.ServicePointManager]::SecurityProtocol -bor 3072
        Invoke-Expression ((New-Object System.Net.WebClient).DownloadString('https://community.chocolatey.org/install.ps1'))
        if (Get-Command choco -ErrorAction SilentlyContinue) {
            Write-Log "  chocolatey installed OK."
        } else {
            Write-Log "  chocolatey bootstrap finished but choco.exe was not found."
        }
    } catch {
        Write-Log "  chocolatey install failed: $_"
    }
} else {
    Write-Log "Chocolatey already present, skipping."
}

Write-Log "NAI OS auto-install finished."