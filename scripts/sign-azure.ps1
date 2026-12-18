# Copyright (c) NAI OS / NANOTRIK.AI
# Licensed under the MIT License.
#
# sign-azure.ps1 — Authenticode-sign Windows binaries, installers, or VBS enclaves
# using Azure Artifact Signing (`NAI2` / `polandcentral`).
#
# Uses the active Azure CLI login (`az login`) by default, signs with SHA-256 +
# Microsoft RFC-3161 timestamp (`http://timestamp.acs.microsoft.com`), and verifies
# that every output carries a Valid signature from the expected profile EKU.
#
# Usage:
#   # Sign payload binaries with NAIPublic
#   pwsh ./scripts/sign-azure.ps1 -Path target/x86_64-pc-windows-msvc/release/NAI-OS.exe
#
#   # Sign all NAI OS release payloads + MSIX in release dir
#   pwsh ./scripts/sign-azure.ps1 -ReleasePayloads -TargetDir target/x86_64-pc-windows-msvc/release
#
#   # Sign a VBS enclave DLL with NAIVbsEnclave
#   pwsh ./scripts/sign-azure.ps1 -Profile VbsEnclave -Path path\to\enclave.dll

[CmdletBinding()]
param(
    [string[]]$Path = @(),

    [switch]$ReleasePayloads,

    [string]$TargetDir = 'target/x86_64-pc-windows-msvc/release',

    [ValidateSet('Public', 'VbsEnclave')]
    [string]$Profile = 'Public',

    [string]$Endpoint = 'https://plc.codesigning.azure.net/',

    [string]$AccountName = 'NAI2',

    [string]$TimestampUrl = 'http://timestamp.acs.microsoft.com'
)

$ErrorActionPreference = 'Stop'

$profileConfig = switch ($Profile) {
    'Public' {
        @{
            Name        = 'NAIPublic'
            ExpectedOid = '1.3.6.1.4.1.311.97.407695125.916501784.65740412.670524888'
        }
    }
    'VbsEnclave' {
        @{
            Name        = 'NAIVbsEnclave'
            ExpectedOid = '1.3.6.1.4.1.311.76.57.1.17'
        }
    }
}

$repoRoot = Split-Path -Parent $PSScriptRoot
$targets = [System.Collections.Generic.List[string]]::new()

foreach ($p in $Path) {
    $resolved = Resolve-Path -LiteralPath $p -ErrorAction Stop
    foreach ($r in $resolved) { $targets.Add($r.Path) }
}

if ($ReleasePayloads) {
    $releaseDir = Join-Path $repoRoot $TargetDir
    foreach ($name in @('NAI-OS.exe', 'nai-os-cli.exe', 'nai-os-service.exe', 'sluhk.dll')) {
        $candidate = Join-Path $releaseDir $name
        if (Test-Path -LiteralPath $candidate -PathType Leaf) {
            $targets.Add((Resolve-Path -LiteralPath $candidate).Path)
        }
    }
}

$uniqueFiles = @($targets | Select-Object -Unique)
if ($uniqueFiles.Count -eq 0) {
    throw 'Pass -Path <file...> or -ReleasePayloads to select files to sign.'
}

$moduleVersion = '0.5.8'
$module = Get-Module -ListAvailable -Name TrustedSigning |
    Where-Object { $_.Version -eq [version]$moduleVersion } |
    Select-Object -First 1

if (-not $module) {
    Write-Host "==> Installing TrustedSigning $moduleVersion for CurrentUser..."
    try {
        Install-PackageProvider -Name NuGet -MinimumVersion 2.8.5.201 -Force -Scope CurrentUser | Out-Null
    } catch {
        Write-Verbose "NuGet provider bootstrap skipped: $($_.Exception.Message)"
    }
    Install-Module -Name TrustedSigning -RequiredVersion $moduleVersion -Force -Repository PSGallery -Scope CurrentUser
}

Import-Module TrustedSigning -RequiredVersion $moduleVersion -Force

Write-Host "==> Signing $($uniqueFiles.Count) file(s) via Azure Artifact Signing ($AccountName / $($profileConfig.Name))..."
Invoke-TrustedSigning `
    -Endpoint $Endpoint `
    -CodeSigningAccountName $AccountName `
    -CertificateProfileName $profileConfig.Name `
    -Files ($uniqueFiles -join ',') `
    -FileDigest 'SHA256' `
    -TimestampDigest 'SHA256' `
    -TimestampRfc3161 $TimestampUrl `
    -ExcludeEnvironmentCredential `
    -ExcludeWorkloadIdentityCredential `
    -ExcludeManagedIdentityCredential `
    -ExcludeSharedTokenCacheCredential `
    -ExcludeVisualStudioCredential `
    -ExcludeVisualStudioCodeCredential `
    -ExcludeAzureCliCredential:$false `
    -ExcludeAzurePowerShellCredential `
    -ExcludeAzureDeveloperCliCredential `
    -ExcludeInteractiveBrowserCredential

foreach ($file in $uniqueFiles) {
    $sig = Get-AuthenticodeSignature -LiteralPath $file
    if ($sig.Status -ne 'Valid' -or $null -eq $sig.SignerCertificate -or $null -eq $sig.TimeStamperCertificate) {
        throw "Authenticode verification failed for $($file): $($sig.Status) — $($sig.StatusMessage)"
    }
    $ekuExt = $sig.SignerCertificate.Extensions |
        Where-Object { $_ -is [System.Security.Cryptography.X509Certificates.X509EnhancedKeyUsageExtension] }
    $oids = @($ekuExt.EnhancedKeyUsages | ForEach-Object { $_.Value })
    if ($oids -notcontains $profileConfig.ExpectedOid) {
        throw "Signer EKU mismatch for $($file): expected $($profileConfig.ExpectedOid), got $($oids -join ', ')"
    }
    Write-Host "    OK: $($sig.Status) | thumb=$($sig.SignerCertificate.Thumbprint) | subject=$($sig.SignerCertificate.Subject) | $file"
}
$global:LASTEXITCODE = 0
