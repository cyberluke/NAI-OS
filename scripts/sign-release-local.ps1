# Copyright (c) NAI OS / NANOTRIK.AI
# Licensed under the MIT License.
#
# sign-release-local.ps1 — Authenticode-sign NAI OS payload binaries with the
# local test certificate (`.cert/NAIOS.pfx`) so local/dev MSIX packages do not
# ship `NotSigned` executables.
#
# BACKGROUND / IMPORTANT
#   The official store/release pipeline (the OneDev `job: release`, formerly a
#   GitHub workflow) already signs the payload binaries with SignPath (a
#   commercial, EV-class signing service) — this script is NOT a replacement for
#   that pipeline. It exists so that LOCAL development builds and the unsigned
#   / sideload path also carry a valid Authenticode signature from the NAI OS
#   dev cert, which removes the `NotSigned` state for local testing, EDR/AV
#   behavioural analysis, and developer machines before the MSIX is packaged.
#
#   Signing MUST happen BEFORE the TS/Bundle step writes the bundle type into
#   the exe (same rule the OneDev release job enforces with its "Set NSIS bundle
#   type before signing" step). For the MSIX path, sign the four payload
#   binaries in `target/<triple>/release/` BEFORE `npx tsx scripts/bundle.msix.ts`.
#
# Usage:
#   # sign a specific release dir with the dev cert
#   pwsh ./scripts/sign-release-local.ps1 -TargetDir target/x86_64-pc-windows-msvc/release
#
# # Recommend: run it after `npm run build:local` produced the release binaries
#   and before `npx tsx scripts/bundle.msix.ts --target x86_64-pc-windows-msvc`.

param(
    [string]$Repo = (Split-Path -Parent $PSScriptRoot),
    [string]$TargetDir = "target/x86_64-pc-windows-msvc/release",
    [string]$Cert = ".cert/NAIOS.pfx",
    [string]$PswFile = ".cert/NAIOS.pfx.pwd",
    [string]$Psw = "",                                   # optional; otherwise read PswFile
    [string]$TimestampUrl = "http://timestamp.digicert.com",  # public RFC3161 timestamp
    [switch]$SkipTimestamp
)

$ErrorActionPreference = "Stop"
$repoAbs = (Resolve-Path $Repo).Path
$release = Join-Path $repoAbs $TargetDir
if (-not (Test-Path -LiteralPath $release -PathType Container)) {
    throw "Release dir not found: $release. Run npm run build:local first (or pass -TargetDir)."
}
$pfx = Join-Path $repoAbs $Cert
$pwdFile = Join-Path $repoAbs $PswFile
if (-not (Test-Path $pfx)) { throw "Signing PFX not found: $pfx" }
if (-not $Psw -and -not (Test-Path $pwdFile)) {
    throw "Password file not found ($pwdFile). Pass -Psw or provide .cert/NAIOS.pfx.pwd."
}

# The four payload binaries (same set bundle.msix.ts packages).
$payload = @('NAI-OS.exe', 'nai-os-cli.exe', 'nai-os-service.exe', 'sluhk.dll')

# Locate signtool from the newest installed Windows SDK.
$sdkBinRoot = "C:\Program Files (x86)\Windows Kits\10\bin"
$sdkVersion = Get-ChildItem -LiteralPath $sdkBinRoot -Directory -ErrorAction SilentlyContinue |
    Where-Object { $_.Name -match '^\d+\.\d+\.\d+\.\d+$' } |
    Sort-Object { [version]$_.Name } -Descending |
    Select-Object -First 1
if (-not $sdkVersion) { throw "Windows SDK not found under $sdkBinRoot" }
$signtool = Join-Path $sdkVersion.FullName "x64\signtool.exe"
if (-not (Test-Path $signtool)) { throw "signtool.exe not found: $signtool" }

# Import the product leaf once and sign by thumbprint. The password never
# appears on a command line, and the PFX chain is not offered to signtool as a
# certificate-selection list ("multiple certificates found").
$password = if ($Psw) { $Psw } else { (Get-Content -LiteralPath $pwdFile -Raw).TrimEnd() }
if ([string]::IsNullOrEmpty($password)) { throw 'Signing password is empty.' }

$before = @(Get-ChildItem -Path 'Cert:\CurrentUser\My' | ForEach-Object { $_.Thumbprint })
$securePassword = ConvertTo-SecureString -String $password -AsPlainText -Force
$importedCertificates = @(Import-PfxCertificate -FilePath $pfx -CertStoreLocation 'Cert:\CurrentUser\My' -Password $securePassword)
$leaf = $importedCertificates | Where-Object { $_.HasPrivateKey } | Select-Object -First 1
if ($null -eq $leaf) { throw "The PFX has no private-key certificate: $pfx" }
$importedThumbprints = @($importedCertificates | Where-Object { $_.Thumbprint -notin $before } | ForEach-Object { $_.Thumbprint })

try {
    foreach ($file in $payload) {
        $target = Join-Path $release $file
        if (-not (Test-Path -LiteralPath $target -PathType Leaf)) {
            Write-Warning "skip (not present): $file"
            continue
        }

        $signArgs = @('sign', '/fd', 'SHA256', '/sha1', $leaf.Thumbprint)
        if (-not $SkipTimestamp -and $TimestampUrl) { $signArgs += @('/tr', $TimestampUrl, '/td', 'SHA256') }
        $signArgs += $target

        Write-Host "==> Signing $file ..."
        & $signtool @signArgs
        if ($LASTEXITCODE -ne 0) {
            throw "signtool failed for $file (exit $LASTEXITCODE). Never log the password."
        }
        $sig = Get-AuthenticodeSignature -LiteralPath $target
        if ($sig.Status -ne 'Valid') {
            throw "Signature verification failed for $($file): $($sig.StatusMessage)"
        }
        if ($sig.SignerCertificate.Thumbprint -ne $leaf.Thumbprint) {
            throw "Signer mismatch for $file"
        }
        Write-Host "    OK: $($sig.Status) — $($sig.SignerCertificate.Subject)"
    }
}
finally {
    foreach ($thumbprint in $importedThumbprints) {
        Remove-Item -LiteralPath (Join-Path 'Cert:\CurrentUser\My' $thumbprint) -Force -ErrorAction SilentlyContinue
    }
}

Write-Host ""
Write-Host "All payload binaries in $release are now Authenticode-signed."
Write-Host "You can now run: npx tsx scripts/bundle.msix.ts --target <triple>"