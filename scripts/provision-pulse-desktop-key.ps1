# Provisions the NAI Pulse **Tier 2 desktop key** into a per-user DPAPI blob.
#
# The key is never written to the repo, the MSIX, or logs. Source precedence:
#   1. $env:NAI_PULSE_DESKTOP_KEY
#   2. -KeyFile (default: %USERPROFILE%\.config\nai\secrets\ai-pulse-desktop.key)
#
# Output: %LOCALAPPDATA%\NAI\secrets\pulse-desktop.dpapi (CurrentUser DPAPI,
# ACL: current user + SYSTEM + Administrators). NAI OS reads/decrypts it at
# search time; the file survives MSIX updates because LocalAppData is outside
# the package.
param(
    [string]$KeyFile = (Join-Path $env:USERPROFILE ".config\nai\secrets\ai-pulse-desktop.key"),
    [switch]$Force
)

$ErrorActionPreference = "Stop"

$dir = Join-Path $env:LOCALAPPDATA "NAI\secrets"
$out = Join-Path $dir "pulse-desktop.dpapi"

# An already-provisioned blob is the normal reinstall/update state: it survives
# MSIX updates, so do not require the plaintext source again.
if ((Test-Path -LiteralPath $out) -and -not $Force) {
    Write-Output "NAI Pulse desktop key already provisioned (use -Force to rotate)"
    exit 0
}

$key = if ($env:NAI_PULSE_DESKTOP_KEY) {
    $env:NAI_PULSE_DESKTOP_KEY.Trim()
} elseif (Test-Path -LiteralPath $KeyFile) {
    (Get-Content -LiteralPath $KeyFile -Raw).Trim()
} else {
    ""
}

if (-not $key) {
    Write-Output "NAI Pulse desktop key: no source available (skipped)"
    exit 0
}
if (-not $key.StartsWith("nd_") -or $key.Length -lt 20) {
    throw "NAI Pulse desktop key has an unexpected format (expected nd_…)"
}

New-Item -ItemType Directory -Force -Path $dir | Out-Null

$bytes = [System.Text.Encoding]::UTF8.GetBytes($key)
$blob = [System.Security.Cryptography.ProtectedData]::Protect(
    $bytes,
    $null,
    [System.Security.Cryptography.DataProtectionScope]::CurrentUser
)
[System.IO.File]::WriteAllBytes($out, $blob)

$identity = [System.Security.Principal.WindowsIdentity]::GetCurrent().Name
icacls $out /inheritance:r /grant:r "$($identity):F" "SYSTEM:F" "BUILTIN\Administrators:F" | Out-Null

Write-Output ("NAI Pulse desktop key provisioned: {0} bytes (DPAPI CurrentUser; secret not printed)" -f $blob.Length)
