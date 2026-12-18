# Registers NAI OS deep-link scheme (`nai-os`) under HKCU
# for a non-installed development build.
#
# The installed build owns protocol registration through the NSIS installer;
# a dev build cannot register per-machine handlers, so this helper registers
# the schemes for the current user only, pointing at an explicitly supplied
# development executable. Run it explicitly — never from normal app startup.
#
# Usage:
#   .\scripts\register-dev-deeplinks.ps1 -ExePath "D:\repo\src\target\debug\NAI-OS.exe"
#   .\scripts\register-dev-deeplinks.ps1 -ExePath "D:\repo\src\target\debug\NAI-OS.exe" -Schemes "nai-os"
#
# Reversible with .\scripts\unregister-dev-deeplinks.ps1

param(
    [Parameter(Mandatory = $true)]
    [string]$ExePath,

    [Parameter(Mandatory = $false)]
    [ValidateSet("all", "nai-os")]
    [string[]]$Schemes = @("all")
)

$ErrorActionPreference = "Stop"

$ResolvedExe = (Resolve-Path -LiteralPath $ExePath -ErrorAction Stop).Path
if (-not (Test-Path -LiteralPath $ResolvedExe -PathType Leaf)) {
    throw "Executable not found: $ResolvedExe"
}

$RegistrySchemes = @(
    @{ Name = "nai-os"; DisplayName = "NAI OS" }
)

$ToRegister = $RegistrySchemes | Where-Object {
    $Schemes -contains "all" -or $Schemes -contains $_.Name
}

if (-not $ToRegister) {
    Write-Host "No scheme to register (filtered out by -Schemes)."
    exit 0
}

foreach ($Scheme in $ToRegister) {
    $Root = "HKCU:\Software\Classes\$($Scheme.Name)"

    New-Item -Path $Root -Force | Out-Null
    New-ItemProperty -Path $Root -Name "(Default)" -Value "URL:$($Scheme.DisplayName)" -PropertyType String -Force | Out-Null
    New-ItemProperty -Path $Root -Name "URL Protocol" -Value "" -PropertyType String -Force | Out-Null

    $Command = "$Root\shell\open\command"
    New-Item -Path $Command -Force | Out-Null
    # Quote %1 so URIs with query strings are passed as a single argument.
    New-ItemProperty -Path $Command -Name "(Default)" -Value "`"$ResolvedExe`" `"%1`"" -PropertyType String -Force | Out-Null

    Write-Host "Registered $($Scheme.Name) -> $ResolvedExe" -ForegroundColor Green
}

Write-Host "Dev deep links registered under HKCU. Unregister with .\scripts\unregister-dev-deeplinks.ps1"