# Ensure the local MSIX code-signing certificate (leaf + private key) is in the
# CurrentUser\My store, then print its thumbprint. The PFX password is read from
# a file or NAI_MSIX_SIGNING_PASSWORD and never echoed or placed on a command
# line: signtool is invoked later by thumbprint only.
param(
    [string]$Pfx = ".cert/NAIOS.pfx",
    [string]$PwdFile = ".cert/NAIOS.pfx.pwd"
)

$ErrorActionPreference = "Stop"
$repo = Split-Path -Parent $PSScriptRoot
if (-not [System.IO.Path]::IsPathRooted($Pfx)) { $Pfx = Join-Path $repo $Pfx }
if (-not [System.IO.Path]::IsPathRooted($PwdFile)) { $PwdFile = Join-Path $repo $PwdFile }

if (-not (Test-Path -LiteralPath $Pfx)) {
    throw "ensure-msix-cert: PFX not found at $Pfx"
}
$passwordText = $env:NAI_MSIX_SIGNING_PASSWORD
if ([string]::IsNullOrEmpty($passwordText)) {
    if (-not (Test-Path -LiteralPath $PwdFile)) {
        throw "ensure-msix-cert: password file not found at $PwdFile (or set NAI_MSIX_SIGNING_PASSWORD)"
    }
    $passwordText = (Get-Content -LiteralPath $PwdFile -Raw).Trim()
}
if ([string]::IsNullOrEmpty($passwordText)) {
    throw "ensure-msix-cert: empty PFX password"
}
$secure = ConvertTo-SecureString $passwordText -AsPlainText -Force
$cert = Get-PfxCertificate -FilePath $Pfx -Password $secure
if (-not $cert) {
    throw "ensure-msix-cert: could not read the PFX certificate"
}

$keyed = Get-ChildItem Cert:\CurrentUser\My |
    Where-Object { $_.Thumbprint -eq $cert.Thumbprint -and $_.HasPrivateKey } |
    Select-Object -First 1
if (-not $keyed) {
    Import-PfxCertificate -FilePath $Pfx -CertStoreLocation Cert:\CurrentUser\My -Password $secure | Out-Null
    $keyed = Get-ChildItem Cert:\CurrentUser\My |
        Where-Object { $_.Thumbprint -eq $cert.Thumbprint -and $_.HasPrivateKey } |
        Select-Object -First 1
}
if (-not $keyed) {
    throw "ensure-msix-cert: certificate $($cert.Thumbprint) is not usable for signing after import"
}

# Public identity only (never the password).
Write-Output $keyed.Thumbprint
