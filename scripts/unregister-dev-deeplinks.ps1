# Removes the HKCU deep-link registrations created by
# .\scripts\register-dev-deeplinks.ps1 for development builds.
#
# Only the exact keys that helper creates are removed:
#   HKCU\Software\Classes\nai-os
# Installed-build registrations (HKLM, installer-owned) are never touched.
#
# Usage:
#   .\scripts\unregister-dev-deeplinks.ps1
#   .\scripts\unregister-dev-deeplinks.ps1 -Schemes "nai-os"

param(
    [Parameter(Mandatory = $false)]
    [ValidateSet("all", "nai-os")]
    [string[]]$Schemes = @("all")
)

$ErrorActionPreference = "Stop"

$AllSchemes = @("nai-os")
$ToRemove = if ($Schemes -contains "all") { $AllSchemes } else { $Schemes }

foreach ($Name in $ToRemove) {
    $Root = "HKCU:\Software\Classes\$Name"
    if (Test-Path -LiteralPath $Root) {
        Remove-Item -LiteralPath $Root -Recurse -Force
        Write-Host "Removed $Root" -ForegroundColor Green
    }
    else {
        Write-Host "Not registered: $Name"
    }
}