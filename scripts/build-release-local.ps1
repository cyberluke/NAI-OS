# Copyright (c) NAI OS
# Licensed under the MIT License.
#
# Local release build + MSIX bundle (the verified working release path).
#
# The official store/release pipeline (the OneDev `job: release`, formerly a
# GitHub workflow) signs SHA256SUMS with minisign via the
# `TAURI_SIGNING_PRIVATE_KEY(_PASSWORD)` CI secrets; those are not available on
# a dev machine, so `build.rs` skips minisign when `NAI_LOCAL_BUILD` is set
# (placeholder signature) — exactly like debug builds. The release profile
# additionally requires `--features custom-protocol` (release provenance gate).
#
# The MSIX is signed with the local NAI OS test certificate; for sideloading,
# the AppxManifest Publisher must match the certificate subject
# (`CN=NAI OS, O=NANOTRIK.AI`). The canonical template already declares that
# publisher; this helper never rewrites source identity while bundling.
#
# Usage:
#   pwsh ./scripts/build-release-local.ps1            # build + bundle only
#   pwsh ./scripts/build-release-local.ps1 -Install   # ... and sideload it
#
# For `npm run build` (the full NSIS pipeline) the same signing gate applies:
# set `TAURI_SIGNING_PRIVATE_KEY` (+ `_PASSWORD`) to a local dev key, e.g.
#   npx tauri signer generate -p <password> -w "$env:USERPROFILE\.tauri\NAI OS.key"
# then export the key content into `TAURI_SIGNING_PRIVATE_KEY` for the build.
# CI uses the real secrets (see the OneDev `job: release` build spec).
#
# Fallback (dev-mode bundles, equally functional, faster): dev-mode UI bundles
# are what `npm run build:ui` produces for the official pipeline too; a dev
# MSIX can be produced with:
#   cargo build
#   npx tsx scripts/bundle.msix.ts --target debug --outdir target/debug
# The same canonical publisher is used for sideloading.

param(
    [switch]$Install,
    # Deploy the newest already-built MSIX without rebuilding. This is the
    # normal update lane when a build outlives the caller's shell window.
    [switch]$InstallOnly,
    [switch]$PreparedFiles,
    [switch]$EmitPackages,
    [switch]$IncludeFiles,
    [switch]$IncludeDemucs,
    [switch]$ForceReinstall,
    [switch]$SlowLongLink,   # opt-out: use the full release LTO (30+ min) instead of fast-msix
    [ValidateSet('auto', 'all', 'p-cores', 'e-cores')]
    [string]$CorePolicy = 'auto',
    [switch]$IncrementalLocal,
    [switch]$AzureSign,
    [string]$PackagesIndexBaseUrl = $(if ($env:NAI_PACKAGES_INDEX_BASE_URL) { $env:NAI_PACKAGES_INDEX_BASE_URL } else { 'https://updates.example.invalid/nai-os/packages' }),
    [ValidateSet('x86_64-pc-windows-msvc', 'aarch64-pc-windows-msvc')]
    [string]$Target = 'x86_64-pc-windows-msvc',
    [string]$LatticeRepo = $env:NAI_LATTICE_REPO,
    [string]$LatticeDelivery = $env:NAI_LATTICE_DELIVERY,
    [string]$LatticeLusiExtension = $env:NAI_LATTICE_LUSI_EXTENSION,
    [string]$LatticeRuntimePulseExtension = $env:NAI_LATTICE_RUNTIME_PULSE_EXTENSION,

    # Independently authorized fabric-host identities for this package. They
    # are enforced by ensure-fabric-host.ps1 before the static tree is hashed,
    # so a package can never silently contain a different host than the one the
    # release authorization pinned.
    [string]$FabricHostSha256 = $env:NAI_FABRIC_EXPECTED_SHA256,
    [string]$FabricHostManifestSha256 = $env:NAI_FABRIC_EXPECTED_MANIFEST_SHA256
)

$ErrorActionPreference = "Stop"
# Pin the currently staged NAI-Lattice host (0.1.44) when no separately
# authorized identity is supplied. Staging is done before this script; the
# defaults keep a plain `npm run build:local` from accidentally reusing an older
# host in src/static/lattice/host.
if ([string]::IsNullOrWhiteSpace($FabricHostSha256)) {
    $FabricHostSha256 = "66b4f8b0e90af4e72d68a3bf209e7464c4350391b806cd80eee754d542a3b3a2"
}
if ([string]::IsNullOrWhiteSpace($FabricHostManifestSha256)) {
    $FabricHostManifestSha256 = "bebc4defafabb85cc5e7def28dba6f9cf01611648b9854d80426509533d944b8"
}
$repo = Split-Path -Parent $PSScriptRoot
# Cargo's target directory root. With `--target <triple>` cargo emits the
# release build under `target/<triple>/release` (see the MSIX search below).
$targetRoot = Join-Path $repo "target"
Set-Location $repo
if ($InstallOnly) { $Install = $true }
if ($IncludeFiles -or $PreparedFiles) {
    $env:NAI_BUNDLE_FILES = "1"
} elseif (-not $env:NAI_BUNDLE_FILES) {
    $env:NAI_BUNDLE_FILES = "0"
}
if ($IncludeDemucs) {
    $env:NAI_BUNDLE_DEMUCS = "1"
} elseif (-not $env:NAI_BUNDLE_DEMUCS) {
    $env:NAI_BUNDLE_DEMUCS = "0"
}

# --- Disk-space gate (fail fast, not 20 minutes in) -------------------------
$targetItem = Get-Item -LiteralPath $targetRoot -Force;
$targetPath = if ($targetItem.LinkType -or $targetItem.Target) { [string]$targetItem.Target } else { (Resolve-Path -LiteralPath $targetRoot).Path };
$targetDrive = [System.IO.Path]::GetPathRoot($targetPath)
$minFreeBytes = if ($env:NAI_BUNDLE_FILES -eq "1" -or $env:NAI_BUNDLE_DEMUCS -eq "1") { 20GB } else { 8GB }
$freeBytes = (Get-PSDrive -Name ($targetDrive.TrimEnd('\').TrimEnd(':').ToUpper()) -ErrorAction SilentlyContinue).Free
if ($null -eq $freeBytes) {
    # Fallback: drive letter may be quoted/different; use the root drive.
    $freeBytes = (Get-PSDrive C).Free
}
$freeByteG = [math]::Round($freeBytes / 1GB, 1)
if ($freeBytes -lt $minFreeBytes) {
    Write-Error ("BUILD ABORTED (fail-fast disk gate): only $freeByteG GB free on drive $targetDrive, but the release build needs >= $([math]::Round($minFreeBytes/1GB,0)) GB " +
        "(embedded static/dist assets + MSIX). Free space first (e.g. remove target\x86_64-pc-windows-msvc\debug, " +
        "target\debug, stale MSIX bundles, or release\incremental) then rerun.")
    exit 3
}
Write-Host "Disk space check: $freeByteG GB free on $targetDrive (>= $([math]::Round($minFreeBytes/1GB,0)) GB required) - OK"

if (-not $InstallOnly) {
# 1. Release binaries (slim production MSIX by default; -IncludeFiles /
#    -IncludeDemucs opt back into monolithic offline bundling).
if ($env:NAI_BUNDLE_FILES -eq "1") {
    if ($PreparedFiles) { npx tsx scripts/files-bundle.ts --stage-only }
    else { npm run build:files:stage -- -ReuseStaged }
    if ($LASTEXITCODE -ne 0) { throw 'Files runtime staging failed' }
} else {
    Write-Host "Slim MSIX mode: skipping 2.45 GB Files.msix embed (provisioned via NAI-Files.msi; pass -IncludeFiles to bake it in)"
}
if ($env:NAI_BUNDLE_DEMUCS -ne "1") {
    Write-Host "Slim MSIX mode: skipping 3.23 GB Demucs Python embed (provisioned on demand; pass -IncludeDemucs to bake it in)"
}
npm run build:ui -- --production
if ($LASTEXITCODE -ne 0) { throw 'UI build failed' }
$staleDistRuntime = Join-Path $repo "dist\runtime"
if (Test-Path -LiteralPath $staleDistRuntime) {
    Remove-Item -LiteralPath $staleDistRuntime -Recurse -Force -ErrorAction SilentlyContinue
}

# Build + stage the NAI-Lattice fabric host INTO THE PACKAGE before the Rust
# build: build.rs hashes the whole static tree into SHA256SUMS and the MSIX
# bundler copies src/static, so the host must be present before both run.
# The in-app supervisor (src/background/obs/lattice_host.rs) verifies the
# manifest SHA-256, installs the versioned release and starts it.
# `-RequireHost` makes a missing host a hard build failure: never ship an
# installer that silently omits the fabric host. Reuse the Lattice owner's
# staged release only when it is actually present; a clean checkout must build
# the host from the Lattice source instead of failing on a gitignored stage.
$fabricHostArgs = @{
    Stage = 'Package'
    RequireHost = $true
    RequireSignature = $true
    Target = $Target
    ExpectedHostSha256 = $FabricHostSha256
    ExpectedManifestSha256 = $FabricHostManifestSha256
}
if (Test-Path -LiteralPath (Join-Path $repo 'src/static/lattice/host/host-manifest.json')) {
    $fabricHostArgs.ReuseStaged = $true
}
& (Join-Path $PSScriptRoot "ensure-fabric-host.ps1") @fabricHostArgs
if ($LASTEXITCODE -ne 0) {
    Write-Error "fabric host bundling failed - fix it before shipping (see docs/nai-coordination.md)"
    exit $LASTEXITCODE
}

# LUSI fabric telemetry needs the NAF/1 Python client in the managed venv. It is
# not published on PyPI, so the Lattice owner's wheel is staged into the package
# and pinned by SHA-256 in src/static/provisioning/manifest.json.
$pythonClientArgs = @{ FailIfMissing = $true }
if (-not [string]::IsNullOrWhiteSpace($LatticeRepo)) {
    $pythonClientArgs.LatticeRepo = $LatticeRepo
}
& (Join-Path $PSScriptRoot "stage-lattice-python-client.ps1") @pythonClientArgs
if ($LASTEXITCODE -ne 0) {
    Write-Error "Lattice Python client staging failed - fix it before shipping"
    exit $LASTEXITCODE
}


if (-not [string]::IsNullOrWhiteSpace($LatticeDelivery)) {
    if ([string]::IsNullOrWhiteSpace($LatticeRepo)) {
        throw 'LatticeDelivery requires LatticeRepo (the signed NAI-Lattice source tree).'
    }
    & (Join-Path $PSScriptRoot 'stage-lattice-provisioning.ps1') `
        -LatticeRepo $LatticeRepo `
        -Delivery $LatticeDelivery `
        -Destination (Join-Path $repo 'src/static/lattice') `
        -LusiExtension $LatticeLusiExtension `
        -RuntimePulseExtension $LatticeRuntimePulseExtension `
        -Force
    if ($LASTEXITCODE -ne 0) {
        throw 'Lattice offline provisioning staging failed.'
    }
} elseif (-not (Test-Path -LiteralPath (Join-Path $repo 'src/static/lattice/delivery/DELIVERY.json'))) {
    Write-Warning 'Lattice offline delivery is not staged; the lattice-extensions provisioning component will remain unavailable. Set NAI_LATTICE_DELIVERY/NAI_LATTICE_REPO for an offline installation build.'
}

$env:NAI_LOCAL_BUILD = "1"

# Strip private build-host filesystem prefixes from panic/tracing paths baked into release binaries.
$remapFlags = "--remap-path-prefix=$repo=/nai-os"
$latticeRoot = if (-not [string]::IsNullOrWhiteSpace($LatticeRepo)) { $LatticeRepo } else { $env:NAI_LATTICE_SRC }
if (-not [string]::IsNullOrWhiteSpace($latticeRoot) -and (Test-Path -LiteralPath $latticeRoot)) {
    $resolvedLattice = (Resolve-Path -LiteralPath $latticeRoot).Path
    $remapFlags = "$remapFlags --remap-path-prefix=$resolvedLattice=/nai-lattice"
}
if ($env:RUSTFLAGS) {
    $env:RUSTFLAGS = "$($env:RUSTFLAGS) $remapFlags"
} else {
    $env:RUSTFLAGS = $remapFlags
}

# Dynamic 24-core (8P+16E) multi-agent concurrency & sccache (parallel-cpp-build-24c)
$activeCompilers = (Get-Process cl, clang-cl, clang++, clang, g++, gcc, rustc, lld-link, rust-lld -ErrorAction SilentlyContinue).Count
$totalLogical = [Environment]::ProcessorCount
$jobs = [Math]::Max(4, [Math]::Min($totalLogical, $totalLogical - $activeCompilers))
$selectedPolicy = $CorePolicy
if ($selectedPolicy -eq 'auto') {
    $selectedPolicy = if ($activeCompilers -gt 0 -and $totalLogical -ge 24) { 'e-cores' } else { 'all' }
}
$proc = [System.Diagnostics.Process]::GetCurrentProcess()
try {
    if ($selectedPolicy -eq 'e-cores' -and $totalLogical -ge 24) {
        $proc.ProcessorAffinity = [IntPtr]0x003FC3FC
        $proc.PriorityClass = [System.Diagnostics.ProcessPriorityClass]::BelowNormal
        $jobs = [Math]::Max(4, [Math]::Min(16, $jobs))
    } elseif ($selectedPolicy -eq 'p-cores' -and $totalLogical -ge 24) {
        $proc.ProcessorAffinity = [IntPtr]0x00C03C03
        $jobs = [Math]::Max(2, [Math]::Min(8, $jobs))
    }
} catch {
    Write-Warning "Could not pin process core affinity: $_"
}
$env:CARGO_BUILD_JOBS = "$jobs"
$env:CMAKE_BUILD_PARALLEL_LEVEL = "$jobs"
$env:UseMultiToolTask = "true"
$env:EnforceProcessCountAcrossBuilds = "true"
$env:CL_MPCount = "$jobs"
$env:CL = "/MP$jobs /Zf /arch:AVX2"

$sccacheExe = "C:\src\sccache\sccache.exe"
$useSccache = (-not $IncrementalLocal) -and (Test-Path -LiteralPath $sccacheExe)
if ($useSccache) {
    $env:RUSTC_WRAPPER = $sccacheExe
    $env:SCCACHE_CACHE_SIZE = "40G"
    $env:CARGO_INCREMENTAL = "0"
    $env:CMAKE_C_COMPILER_LAUNCHER = $sccacheExe
    $env:CMAKE_CXX_COMPILER_LAUNCHER = $sccacheExe
} else {
    Remove-Item Env:RUSTC_WRAPPER -ErrorAction SilentlyContinue
    $env:CARGO_INCREMENTAL = "1"
}
Write-Host "[build-release-local] policy=$selectedPolicy active=$activeCompilers jobs=$jobs sccache=$useSccache" -ForegroundColor Cyan

# Fast-dev delivery: Cargo profile overrides keep output in `release/` while
# using parallel thin/off LTO + 16 CGUs. When sccache is enabled, incremental=false
# lets sccache reuse compiled crates across agents & clean trees.
if (-not $SlowLongLink) {
    $env:CARGO_PROFILE_RELEASE_LTO = "thin"
    $env:CARGO_PROFILE_RELEASE_CODEGEN_UNITS = "16"
    $env:CARGO_PROFILE_RELEASE_OPT_LEVEL = "2"
    if ($useSccache) {
        $env:CARGO_PROFILE_RELEASE_INCREMENTAL = "false"
        $env:CARGO_PROFILE_RELEASE_DEBUG = "0"
    } else {
        $env:CARGO_PROFILE_RELEASE_INCREMENTAL = "true"
    }
}
cargo build --release --features custom-protocol --target $Target -p NAI-OS -p sluhk
$cargoExit = $LASTEXITCODE
if ($useSccache) {
    & $sccacheExe --show-stats | Select-String "Compile requests|Cache hits|Cache misses"
}
if ($cargoExit -ne 0) {
    Write-Error "release build failed (exit $cargoExit)"
    exit $cargoExit
}

# Sign the first-party payload binaries BEFORE the package is assembled. The
# MSIX must describe signed bytes; signing after bundling would invalidate every
# hash and leave the packaged executables NotSigned (Smart App Control, EDR and
# enterprise allowlists all evaluate the executable, not only the package).
$useAzureSign = $AzureSign -or ($env:NAI_AZURE_SIGN -match '^(1|true|on|yes)$')
if ($useAzureSign) {
    $env:NAI_AZURE_SIGN = "1"
    $azureSigner = Join-Path $repo 'scripts\sign-azure.ps1'
    & $azureSigner -ReleasePayloads -TargetDir "target/$Target/release"
    if ($LASTEXITCODE -ne 0) { throw "Azure payload signing failed (exit $LASTEXITCODE)" }
} else {
    $payloadSigner = Join-Path $repo 'scripts\sign-release-local.ps1'
    $payloadPfx = Join-Path $repo '.cert\NAIOS.pfx'
    if ((Test-Path -LiteralPath $payloadSigner -PathType Leaf) -and
        (Test-Path -LiteralPath $payloadPfx -PathType Leaf)) {
        & $payloadSigner -Repo $repo -TargetDir "target/$Target/release"
        if ($LASTEXITCODE -ne 0) { throw "payload signing failed (exit $LASTEXITCODE)" }
    }
    else {
        Write-Warning ('NAI OS payload signing skipped: scripts\sign-release-local.ps1 or .cert\NAIOS.pfx is missing. ' +
                       'The MSIX will contain NotSigned executables.')
    }
}
# 2. Bundle using the canonical publisher without modifying the template.
& npx tsx scripts/files-bundle.ts --record-native (Join-Path $targetRoot "$Target/release")
if ($LASTEXITCODE -ne 0) { throw 'Native build receipt could not be recorded.' }
npx tsx scripts/bundle.msix.ts --target $Target
if ($LASTEXITCODE -ne 0) {
    throw "msix bundling failed"
}

$msix = Get-ChildItem -LiteralPath (Join-Path $repo "target/$Target/release/bundle/msix") -Filter "*.msix" |
    Sort-Object LastWriteTime -Descending | Select-Object -First 1
if (-not $msix) {
    throw "no msix produced"
}
Write-Output "MSIX: $($msix.FullName) ($([math]::Round($msix.Length / 1MB, 1)) MB)"
& npx tsx scripts/provenance-check.ts --installer $msix.FullName
if ($LASTEXITCODE -ne 0) { throw 'Final installer provenance validation failed.' }

# 2.5 Enforce the "preserve only one single latest build" policy: drop every
# prior .msix (+ .files.json receipt) in the bundle dir immediately after this
# delivery, so `target/` cannot accumulate multi-GB installers across bumps.
# The `build/` / `incremental/` caches (what makes incremental builds fast) are
# left untouched. Pruning is best-effort and never blocks the delivery.
& (Join-Path $PSScriptRoot "prune-target.ps1") -TargetRoot $targetRoot

if ($EmitPackages) {
    Write-Output "[packages] emitting split component .nai-pkg archives + packages-index.json..."
    & npx tsx scripts/build-packages.ts --skip-build --out (Join-Path $targetRoot "packages") --index-base-url $PackagesIndexBaseUrl
    if ($LASTEXITCODE -ne 0) { throw "Split component package emission failed." }
}
} # end build (skipped by -InstallOnly)

# 3. Optional sideload
if ($Install) {
    $sideloadedService = Join-Path $env:LOCALAPPDATA "Microsoft\WindowsApps\nai-os-service.exe"

    if ($InstallOnly) {
        $msixDir = Join-Path $targetRoot "x86_64-pc-windows-msvc\release\bundle\msix"
        $msix = Get-ChildItem -LiteralPath $msixDir -Filter *.msix -ErrorAction SilentlyContinue |
            Sort-Object LastWriteTime -Descending | Select-Object -First 1
        if (-not $msix) { throw "InstallOnly: no MSIX found under $msixDir" }
        Write-Output "install-only: $($msix.FullName)"
    }

    # Preflight: abort BEFORE stopping the running shell if AppXSvc is already
    # wedged from an earlier pending deployment.
    $existingPkg = Get-AppxPackage -Name "NAI.NAIOS" -ErrorAction SilentlyContinue
    if ($existingPkg -and $existingPkg.Status -ne 'Ok') {
        throw "Windows AppXSvc has a pending/wedged deployment for $($existingPkg.PackageFullName) (Status: $($existingPkg.Status)). Clear AppXSvc (reboot or elevated repair) BEFORE installing; running shell was left untouched."
    }

    $seamlessInstaller = Join-Path $PSScriptRoot 'install-msix-seamless.ps1'
    & $seamlessInstaller -MsixPath $msix.FullName -ForceReinstall:$ForceReinstall -SkipRelaunch
    if ($LASTEXITCODE -ne 0) {
        throw "Seamless MSIX installation failed (exit $LASTEXITCODE)"
    }

    # Provision the NAI Pulse Tier 2 desktop key into a per-user DPAPI blob
    # (never into the package or tracked files). A missing source skips; an
    # existing blob is kept unless the provisioner is run with -Force.
    $provisionPulse = Join-Path $PSScriptRoot "provision-pulse-desktop-key.ps1"
    if (Test-Path -LiteralPath $provisionPulse) {
        try {
            & $provisionPulse | Out-Host
        } catch {
            Write-Warning "NAI Pulse desktop key provisioning failed: $_"
        }
    }

    # Register the auto-start scheduled task (same hook the NSIS installer
    # runs). The packaged service lives in the WindowsApps alias folder;
    # `install` is a no-op for machine PATH with MSIX (skipped in code).
    # Re-registering an already-existing task only pops a pointless UAC prompt
    # (and "no UAC on install" is an acceptance criterion), so skip when the
    # task is already healthy.
    # The task is registered by the service under the folder `\NAI OS\`, so a
    # root-level name lookup never finds it and the script would re-prompt UAC
    # on every delivery even when the auto-start task is healthy.
    $serviceTask = Get-ScheduledTask -TaskPath "\NAI OS\" -TaskName "NAI OS Service" -ErrorAction SilentlyContinue
    if ($serviceTask -and $serviceTask.State -ne 'Disabled') {
        Write-Output "auto-start task already registered ($($serviceTask.State)); skipping elevated registration"
    } elseif (Test-Path $sideloadedService) {
        Write-Output "registering auto-start task ($sideloadedService install)..."
        try {
            Start-Process -FilePath $sideloadedService -ArgumentList "install" -Verb RunAs -Wait
            Write-Output "auto-start task registered"
        } catch {
            Write-Warning "auto-start registration failed: $_ (run '$sideloadedService install' elevated manually)"
        }
    } else {
        Write-Warning "sideloaded service alias not found at $sideloadedService — auto-start task NOT registered"
    }

    & $seamlessInstaller -MsixPath $msix.FullName -LaunchOnly
    if ($LASTEXITCODE -ne 0) {
        throw "Seamless post-install relaunch failed (exit $LASTEXITCODE)"
    }
}

