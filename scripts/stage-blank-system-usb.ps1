#requires -Version 7.0
<#
.SYNOPSIS
  Stage the NAI OS 2.8.189 blank-system kit on a USB/backup target.

.DESCRIPTION
  Copies the signed NAI OS MSIX, certificate chain, rebuilt LUSI installer,
  installer diagnostics and a GUI-only README. -Full also copies the standalone
  NAI Files package and the pinned NAI-Lattice 0.1.30 host.

  The user flow is double-click only: trust the certificates, install the MSIX,
  install LUSI, open NAI OS Settings and follow the welcome wizard.

.EXAMPLE
  pwsh scripts/stage-blank-system-usb.ps1 -Destination 'J:\NAI_OS'
  pwsh scripts/stage-blank-system-usb.ps1 -Destination 'F:\NAI_OS' -Full
#>
[CmdletBinding()]
param(
  [Parameter(Mandatory = $true)][string]$Destination,
  [string]$Msix = 'target\x86_64-pc-windows-msvc\release\bundle\msix\NAI.OS_2.8.189.0_x64.msix',
  [string]$PrereqSource = '',
  [string]$LusiInstaller = $(if ($env:NAI_LUSI_INSTALLER) { $env:NAI_LUSI_INSTALLER } else { '' }),
  [switch]$Full
)

$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$Msix = if ([IO.Path]::IsPathRooted($Msix)) { $Msix } else { Join-Path $repo $Msix }
if (-not (Test-Path -LiteralPath $Msix)) { throw "missing MSIX: $Msix" }
if (-not $LusiInstaller -or -not (Test-Path -LiteralPath $LusiInstaller)) { throw "missing LUSI installer (pass -LusiInstaller or set NAI_LUSI_INSTALLER): $LusiInstaller" }

$dest = [IO.Path]::GetFullPath($Destination).TrimEnd('\')
$destDrive = (Split-Path -Qualifier $dest).TrimEnd(':')
$drive = Get-PSDrive $destDrive -ErrorAction SilentlyContinue
if (-not $drive) { throw "destination drive not mounted: $destDrive" }

$files = [System.Collections.Generic.List[object]]::new()
$files.Add([pscustomobject]@{ Source = $Msix; Relative = 'NAI.OS_2.8.189.0_x64.msix' })
$files.Add([pscustomobject]@{ Source = "$Msix.files.json"; Relative = 'NAI.OS_2.8.189.0_x64.msix.files.json' })
$files.Add([pscustomobject]@{ Source = $LusiInstaller; Relative = 'LUSI\LUSI-Models-Gateway-0.8.1-setup.exe' })

$certDir = Join-Path $repo 'artifacts'
$certMap = @(
  @('chain-3-CN_NAI_Sovereign_Root_CA_O_NANOTRIK_AI_C_US.cer', 'certs\1-NAI-Sovereign-Root-CA.cer'),
  @('chain-2-CN_NAI_Code_Signing_CA_O_NANOTRIK_AI_C_US.cer', 'certs\2-NAI-Code-Signing-CA.cer'),
  @('chain-1-CN_NAI_OS_O_NANOTRIK_AI.cer', 'certs\3-NAI-OS.cer')
)
foreach ($pair in $certMap) {
  $source = Join-Path $certDir $pair[0]
  if (-not (Test-Path -LiteralPath $source)) { throw "missing certificate: $source" }
  $files.Add([pscustomobject]@{ Source = $source; Relative = $pair[1] })
}

foreach ($tool in @('install-staged-msix.ps1', 'verify-staged-msix.ps1', 'diagnose-taskbar-state.ps1', 'rollback-lattice-runtime.ps1')) {
  $source = Join-Path $repo "scripts\$tool"
  if (Test-Path -LiteralPath $source) {
    $files.Add([pscustomobject]@{ Source = $source; Relative = "tools\$tool" })
  }
}

if ($Full) {
  $files.Add([pscustomobject]@{ Source = (Join-Path $repo 'src\static\files-app\Files.msix'); Relative = 'Files\Files.msix' })
  $files.Add([pscustomobject]@{ Source = (Join-Path $repo 'src\static\files-app\Files.cer'); Relative = 'Files\Files.cer' })
  $files.Add([pscustomobject]@{ Source = (Join-Path $repo 'src\static\files-app\manifest.json'); Relative = 'Files\manifest.json' })
  $files.Add([pscustomobject]@{ Source = (Join-Path $repo 'src\static\files-app\Microsoft.WindowsAppRuntime.msix'); Relative = 'Files\Microsoft.WindowsAppRuntime.msix' })
  $files.Add([pscustomobject]@{ Source = (Join-Path $repo 'src\static\lattice\host\nai-fabric-host.exe'); Relative = 'Lattice\0.1.35\nai-fabric-host.exe' })
  $files.Add([pscustomobject]@{ Source = (Join-Path $repo 'src\static\lattice\host\host-manifest.json'); Relative = 'Lattice\0.1.35\host-manifest.json' })
  if (-not [string]::IsNullOrWhiteSpace($PrereqSource) -and (Test-Path -LiteralPath $PrereqSource)) {
    foreach ($name in @('VC_redist.x64.exe','python-3.13.17-amd64.exe','MicrosoftEdgeWebView2RuntimeInstallerX64.exe','manifest.json')) {
      $source = Join-Path $PrereqSource $name
      if (Test-Path -LiteralPath $source) {
        $files.Add([pscustomobject]@{ Source = $source; Relative = "Prereqs\$name" })
      }
    }
  }
}

$needed = ($files | ForEach-Object { (Get-Item -LiteralPath $_.Source).Length } | Measure-Object -Sum).Sum + 64MB
if ($drive.Free -lt $needed) {
  throw ("not enough space on {0}: need {1:N2} GB, free {2:N2} GB" -f $destDrive, ($needed / 1GB), ($drive.Free / 1GB))
}

New-Item -ItemType Directory -Path $dest -Force | Out-Null
$hashes = [System.Collections.Generic.List[string]]::new()
foreach ($item in $files) {
  if (-not (Test-Path -LiteralPath $item.Source)) { throw "missing input: $($item.Source)" }
  $target = Join-Path $dest $item.Relative
  New-Item -ItemType Directory -Path (Split-Path -Parent $target) -Force | Out-Null
  Write-Host "[stage] $($item.Relative)"
  Copy-Item -LiteralPath $item.Source -Destination $target -Force
  $sourceHash = (Get-FileHash -LiteralPath $item.Source -Algorithm SHA256).Hash.ToLowerInvariant()
  $targetHash = (Get-FileHash -LiteralPath $target -Algorithm SHA256).Hash.ToLowerInvariant()
  if ($sourceHash -ne $targetHash) { throw "hash mismatch after copy: $($item.Relative)" }
  $hashes.Add("$sourceHash  $($item.Relative -replace '\\','/')")
}

$readme = @'
NAI OS 2.8.189 — Blank System Test

What you need: Windows 11, this folder, and a few double-clicks.

What installs itself:
  - NAI OS installs the shell and NAI Lattice automatically.
  - NAI Files is included as an optional component. Install it from
    Settings → Components. If your kit has a "Files" folder, you can also
    double-click "Files\Files.msix" after step 1.
  - LUSI is a separate product; NAI OS does not install it. Step 3 installs it.

1) Trust the NAI OS certificates once
   Open the "certs" folder. For each file, double-click, choose
   "Install Certificate" → Local Machine, then:
     - 1-NAI-Sovereign-Root-CA.cer  → Trusted Root Certification Authorities
     - 2-NAI-Code-Signing-CA.cer    → Intermediate Certification Authorities
     - 3-NAI-OS.cer                 → Trusted People
   Windows may ask for confirmation. This is normal.

2) Install NAI OS
   Double-click "NAI.OS_2.8.189.0_x64.msix" and click Install.
   If Windows shows a SmartScreen prompt, choose "More info" → "Run anyway"
   only if you trust this test package.

3) Install the AI assistant
   Double-click "LUSI\LUSI-Models-Gateway-0.8.1-setup.exe" and follow the wizard.
   It keeps the assistant ready automatically.

4) Finish in NAI OS
   Open NAI OS → Settings. The welcome wizard appears:
     "Start NAI OS when I sign in"       (already on)
     "Keep my AI assistant ready"        (already on)
   Click "Finish setup", then "Start using NAI OS".

That is the whole flow. No terminal, no scripts, no settings files.

The "tools" folder is for the test engineer only (diagnostics and rollback).
It is not part of the user flow.
'@
Set-Content -LiteralPath (Join-Path $dest 'README.txt') -Value $readme -Encoding utf8
$hashes | Set-Content -LiteralPath (Join-Path $dest 'SHA256SUMS.txt') -Encoding utf8

"staged $($files.Count) files to $dest"
"needed={0:N2} GB free={1:N2} GB" -f ($needed / 1GB), ($drive.Free / 1GB)


