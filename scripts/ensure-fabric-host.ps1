# Copyright (c) NAI OS
# Licensed under the MIT License.
#
# Build the NAI-Lattice fabric host (`nai-fabric-host`) and stage it either into
# the NAI OS package resources or into the legacy per-user runtime root.
#
# Why this exists: `nai-fabric-host` is an independent, always-on per-user
# process that NAI OS discovers over its per-user named pipe. A delivery must
# never ship without the host, and must never leave the build machine's old
# hand-built host as the only copy.
#
#   -Stage Package     -> src/static/lattice/host/{nai-fabric-host.exe,host-manifest.json}
#                         The MSIX bundles this; NAI OS verifies the SHA-256,
#                         installs it into the shared runtime root
#                         (%LOCALAPPDATA%\NAI\Lattice\runtime\<version>) and
#                         starts it (src/background/obs/lattice_host.rs).
#   -Stage LocalAppData -> %LOCALAPPDATA%\NAI\Lattice\v1\nai-fabric-host.exe
#                         Legacy dev-machine staging only (no versioning).
#   -Stage Both        -> both of the above.
#   -Stage None        -> build only.
#
# Release builds MUST use:
#   pwsh ./scripts/ensure-fabric-host.ps1 -Stage Package -RequireHost
# `-RequireHost` makes a missing NAI-Lattice checkout or a failed build a hard
# error instead of silently publishing a host-less installer.
#
# Env overrides (all optional):
#   NAI_LATTICE_SRC     - path to the NAI-Lattice workspace (default: sibling checkout)
#   NAI_LATTICE_STAGE   - legacy LocalAppData target dir (default %LOCALAPPDATA%\NAI\Lattice\v1)

param(
    [ValidateSet('x86_64-pc-windows-msvc', 'aarch64-pc-windows-msvc')]
    [string]$Target = 'x86_64-pc-windows-msvc',

    [ValidateSet('LocalAppData', 'Package', 'Both', 'None')]
    [string]$Stage = 'LocalAppData',

    [switch]$RequireHost,

    # Release signing. Defaults to the sibling NAI-Lattice leaf, which is the
    # identity the NAI OS host runtime pins.
    [string]$SigningPfx = $env:NAI_FABRIC_SIGNING_PFX,

    [string]$SigningPasswordFile = $env:NAI_FABRIC_SIGNING_PASSWORD_FILE,

    [string[]]$AllowedSignerThumbprints = @(),

    [switch]$RequireSignature,

    # Use a host supplied by the NAI-Lattice owner (staged into
    # src/static/lattice/host) without building or modifying the Lattice
    # workspace. The staged exe is still hash-verified against its manifest and
    # signature-verified when -RequireSignature is set.
    [switch]$ReuseStaged,

    # Independently authorized identities (release authorization / change
    # ticket). When set, the supplied host and manifest bytes must match these
    # values exactly. The manifest is never regenerated in ReuseStaged mode:
    # re-serializing it would change the authorized bytes.
    [string]$ExpectedHostSha256 = $env:NAI_FABRIC_EXPECTED_SHA256,

    [string]$ExpectedManifestSha256 = $env:NAI_FABRIC_EXPECTED_MANIFEST_SHA256
)

$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
$latticeSrc = if ($env:NAI_LATTICE_SRC) { $env:NAI_LATTICE_SRC } else { Join-Path (Split-Path -Parent $repoRoot) "NAI-Lattice" }

if (-not (Test-Path (Join-Path $latticeSrc "Cargo.toml"))) {
    $message = "ensure-fabric-host: NAI-Lattice workspace not found at $latticeSrc (set NAI_LATTICE_SRC)"
    if ($RequireHost) { throw "$message - a release build cannot ship without the bundled host" }
    Write-Warning "$message - skipping fabric host build/stage"
    exit 0
}

$hostExe = "nai-fabric-host.exe"
$targetRoot = if ($env:CARGO_TARGET_DIR) {
    if ([System.IO.Path]::IsPathRooted($env:CARGO_TARGET_DIR)) {
        $env:CARGO_TARGET_DIR
    } else {
        Join-Path $latticeSrc $env:CARGO_TARGET_DIR
    }
} else {
    Join-Path $latticeSrc "target"
}
$srcExe = Join-Path $targetRoot "$Target\release\$hostExe"

# ── release signature identity ──────────────────────────────────────────────
# The host must be signed by the NAI Lattice leaf. The runtime pins that leaf.
# Dev builds may be unsigned; release builds pass -RequireSignature.
$signingPfxPath = if ($SigningPfx) {
    $SigningPfx
} else {
    Join-Path $latticeSrc '.cert\NAILattice.pfx'
}
$signingPasswordPath = if ($SigningPasswordFile) {
    $SigningPasswordFile
} else {
    Join-Path $latticeSrc '.cert\NAILattice.pfx.pwd'
}
$allowedSigners = if ($AllowedSignerThumbprints.Count -gt 0) {
    @($AllowedSignerThumbprints)
} elseif ($env:NAI_FABRIC_SIGNER_SHA1) {
    @($env:NAI_FABRIC_SIGNER_SHA1 -split ';' | ForEach-Object { $_.Trim() } | Where-Object { $_ })
} else {
    @('9C6CBCF11016FD17ABCA7F7816A16E7ECBDE861D')
}

function Resolve-Signtool {
    $sdkRoot = 'C:\Program Files (x86)\Windows Kits\10\bin'
    $sdk = Get-ChildItem -LiteralPath $sdkRoot -Directory -ErrorAction SilentlyContinue |
        Where-Object { $_.Name -match '^\d+\.\d+\.\d+\.\d+$' } |
        Sort-Object { [version]$_.Name } -Descending |
        Select-Object -First 1
    if (-not $sdk) { return $null }
    $candidate = Join-Path $sdk.FullName 'x64\signtool.exe'
    if (Test-Path -LiteralPath $candidate) { return $candidate }
    return $null
}

function Assert-HostSignature([string]$Path) {
    $sig = Get-AuthenticodeSignature -LiteralPath $Path
    if ($sig.Status -ne 'Valid') {
        throw "ensure-fabric-host: $Path is not Authenticode-Valid ($($sig.Status))."
    }
    if (-not $sig.SignerCertificate) {
        throw "ensure-fabric-host: $Path has no signer certificate."
    }
    $azureOid = '1.3.6.1.4.1.311.97.407695125.916501784.65740412.670524888'
    $ekuExt = $sig.SignerCertificate.Extensions | Where-Object { $_ -is [System.Security.Cryptography.X509Certificates.X509EnhancedKeyUsageExtension] }
    $hasAzureOid = $ekuExt -and (@($ekuExt.EnhancedKeyUsages | ForEach-Object { $_.Value }) -contains $azureOid)
    if (($allowedSigners -notcontains $sig.SignerCertificate.Thumbprint) -and -not $hasAzureOid) {
        throw "ensure-fabric-host: unexpected signer $($sig.SignerCertificate.Thumbprint) on $Path (allowed: $($allowedSigners -join ', ') or Azure NAIPublic $azureOid)."
    }
    return $sig
}

# ── version (single source of truth: the host package's Cargo metadata) ──────
$metaJson = & cargo metadata --no-deps --format-version 1 --manifest-path (Join-Path $latticeSrc "Cargo.toml") 2>$null
if ($LASTEXITCODE -ne 0 -or -not $metaJson) {
    throw "ensure-fabric-host: cargo metadata failed for $latticeSrc"
}
$meta = ($metaJson | Out-String) | ConvertFrom-Json
$package = $meta.packages | Where-Object { $_.name -eq "nai-fabric-host" } | Select-Object -First 1
if (-not $package -or -not $package.version) {
    throw "ensure-fabric-host: could not resolve nai-fabric-host version from cargo metadata"
}
$version = [string]$package.version
$gitDesc = (& git -C $latticeSrc rev-parse --short HEAD 2>$null)
if (-not $gitDesc) { $gitDesc = "unknown" }

# ── stage cache ─────────────────────────────────────────────────────────────
# A delivery must not recompile NAI OS just because the host was re-signed.
# The staged host changes the static hash, which invalidates the whole app
# crate. On a CLEAN Lattice checkout with the same HEAD/version/signer and a
# verified staged artifact, reuse the signed host. Any local edit (dirty tree)
# forces a real build, so a stale host can never ship. The marker lives in
# target/ (not packaged, not hashed by build.rs).
$stageMarker = Join-Path $repoRoot "target\fabric-host-stage.json"
$packageDirEarly = Join-Path $repoRoot "src\static\lattice\host"
$packageExeEarly = Join-Path $packageDirEarly $hostExe
$manifestPathEarly = Join-Path $packageDirEarly "host-manifest.json"
$headFull = (& git -C $latticeSrc rev-parse HEAD 2>$null)
$porcelain = ((& git -C $latticeSrc status --porcelain 2>$null) -join "`n")
$fingerprintPayload = @(
    "head=$headFull"
    "target=$Target"
    "version=$version"
    "signers=$($allowedSigners -join ',')"
    "dirty=$porcelain"
) -join "`n"
$sha = [System.Security.Cryptography.SHA256]::Create()
$fingerprint = -join ($sha.ComputeHash([System.Text.Encoding]::UTF8.GetBytes($fingerprintPayload)) | ForEach-Object { $_.ToString("x2") })

$cacheHit = $false
if (
    $Stage -in @('Package', 'Both') -and
    $headFull -and
    $porcelain -eq "" -and
    (Test-Path -LiteralPath $stageMarker) -and
    (Test-Path -LiteralPath $packageExeEarly) -and
    (Test-Path -LiteralPath $manifestPathEarly)
) {
    try {
        $marker = Get-Content -LiteralPath $stageMarker -Raw | ConvertFrom-Json
        if ($marker.fingerprint -eq $fingerprint) {
            if ($RequireSignature) {
                $stagedSignature = Assert-HostSignature $packageExeEarly
                if (-not $stagedSignature -or $stagedSignature.Status -ne 'Valid') {
                    throw "staged host signature is not Valid"
                }
            }
            $stagedManifest = Get-Content -LiteralPath $manifestPathEarly -Raw | ConvertFrom-Json
            $stagedHash = (Get-FileHash -LiteralPath $packageExeEarly -Algorithm SHA256).Hash.ToLowerInvariant()
            if ($stagedManifest.sha256 -ne $stagedHash) {
                throw "staged host hash does not match its manifest"
            }
            $cacheHit = $true
        }
    }
    catch {
        Write-Warning "ensure-fabric-host: ignoring the stage cache ($_)"
    }
}

if ($cacheHit) {
    Write-Host "[fabric-host] reusing staged signed host v$version ($gitDesc) - source fingerprint unchanged"
    if ($Stage -eq 'Both') {
        $stageDir = if ($env:NAI_LATTICE_STAGE) { $env:NAI_LATTICE_STAGE } else { Join-Path $env:LOCALAPPDATA "NAI\Lattice\v1" }
        New-Item -ItemType Directory -Path $stageDir -Force | Out-Null
        try {
            Copy-Item -LiteralPath $packageExeEarly -Destination (Join-Path $stageDir $hostExe) -Force -ErrorAction Stop
        }
        catch {
            Write-Warning "ensure-fabric-host: could not refresh the legacy dev host copy ($_)"
        }
    }
    exit 0
}

# Externally supplied host (NAI-Lattice owner). Verify the staged manifest and
# signature, reuse it verbatim, and never build or modify the Lattice workspace.
if ($ReuseStaged) {
    if ($Stage -notin @('Package', 'Both')) {
        throw "ensure-fabric-host: -ReuseStaged requires -Stage Package or Both"
    }
    if (-not (Test-Path -LiteralPath $packageExeEarly) -or -not (Test-Path -LiteralPath $manifestPathEarly)) {
        $message = "ensure-fabric-host: -ReuseStaged was requested but no supplied host exists at $packageDirEarly"
        if ($RequireHost) { throw $message } else { Write-Warning $message; exit 0 }
    }
    $suppliedManifest = Get-Content -LiteralPath $manifestPathEarly -Raw | ConvertFrom-Json
    $suppliedHash = (Get-FileHash -LiteralPath $packageExeEarly -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($suppliedManifest.sha256 -ne $suppliedHash) {
        throw "ensure-fabric-host: supplied staged host hash does not match its manifest"
    }
    $suppliedManifestHash = (Get-FileHash -LiteralPath $manifestPathEarly -Algorithm SHA256).Hash.ToLowerInvariant()
    if (-not [string]::IsNullOrWhiteSpace($ExpectedHostSha256)) {
        if ($suppliedHash -ne $ExpectedHostSha256.Trim().ToLowerInvariant()) {
            throw "ensure-fabric-host: supplied host SHA-256 $suppliedHash does not match the authorized $($ExpectedHostSha256.Trim().ToLowerInvariant())"
        }
    }
    if (-not [string]::IsNullOrWhiteSpace($ExpectedManifestSha256)) {
        if ($suppliedManifestHash -ne $ExpectedManifestSha256.Trim().ToLowerInvariant()) {
            throw "ensure-fabric-host: supplied manifest SHA-256 $suppliedManifestHash does not match the authorized $($ExpectedManifestSha256.Trim().ToLowerInvariant())"
        }
    }
    $suppliedSignature = Get-AuthenticodeSignature -LiteralPath $packageExeEarly
    if ($RequireSignature) {
        # Release gate: the supplied host must already carry the pinned NAI
        # Lattice signer. Never sign externally supplied content here; doing so
        # would launder an unverified binary into a production-signed host.
        $suppliedSignature = Assert-HostSignature $packageExeEarly
        if ($suppliedManifest.signature_status -notin @('Signed', 'Valid')) {
            throw "ensure-fabric-host: supplied manifest signature_status '$($suppliedManifest.signature_status)' is not a signed status"
        }
        if ($suppliedManifest.signer_thumbprint -ne $suppliedSignature.SignerCertificate.Thumbprint) {
            throw "ensure-fabric-host: supplied manifest signer '$($suppliedManifest.signer_thumbprint)' does not match the actual signer '$($suppliedSignature.SignerCertificate.Thumbprint)'"
        }
    }
    # Preserve the supplied manifest bytes verbatim. The signed delivery's
    # manifest hash is part of the authorized identity; re-serializing it here
    # would silently produce a different artifact than the one that was
    # verified and authorized.
    Write-Host "[fabric-host] reusing supplied signed host v$($suppliedManifest.version) (Lattice workspace and manifest bytes untouched)"
    if ($Stage -in @('LocalAppData', 'Both')) {
        $stageDir = if ($env:NAI_LATTICE_STAGE) { $env:NAI_LATTICE_STAGE } else { Join-Path $env:LOCALAPPDATA "NAI\Lattice\v1" }
        New-Item -ItemType Directory -Path $stageDir -Force | Out-Null
        Copy-Item -LiteralPath $packageExeEarly -Destination (Join-Path $stageDir $hostExe) -Force -ErrorAction Stop
    }
    exit 0
}

Write-Host "[fabric-host] building $hostExe v$version ($gitDesc) from $latticeSrc..."

# Scope the fast-release profile overrides to THIS host build. If we leak them
# into the parent process they would silently disable a requested LTO build of
# NAI OS itself.
$profileKeys = @(
    "CARGO_PROFILE_RELEASE_LTO",
    "CARGO_PROFILE_RELEASE_CODEGEN_UNITS",
    "CARGO_PROFILE_RELEASE_OPT_LEVEL",
    "CARGO_PROFILE_RELEASE_INCREMENTAL"
)
$savedProfile = @{}
foreach ($key in $profileKeys) {
    $savedProfile[$key] = [Environment]::GetEnvironmentVariable($key, 'Process')
}

try {
    if (-not $env:CARGO_PROFILE_RELEASE_LTO) {
        $env:CARGO_PROFILE_RELEASE_LTO = "off"
        $env:CARGO_PROFILE_RELEASE_CODEGEN_UNITS = "16"
        $env:CARGO_PROFILE_RELEASE_OPT_LEVEL = "1"
        $env:CARGO_PROFILE_RELEASE_INCREMENTAL = "true"
    }

    Push-Location $latticeSrc
    try {
        cargo build --release -p nai-fabric-host --target $Target
        if ($LASTEXITCODE -ne 0) {
            throw "ensure-fabric-host: cargo build -p nai-fabric-host failed (exit $LASTEXITCODE)"
        }
    }
    finally {
        Pop-Location
    }
}
finally {
    foreach ($key in $profileKeys) {
        [Environment]::SetEnvironmentVariable($key, $savedProfile[$key], 'Process')
    }
}

if (-not (Test-Path $srcExe)) {
    throw "ensure-fabric-host: built host not found at $srcExe (expected after cargo build)"
}

# ── sign before hashing/staging ─────────────────────────────────────────────
# The manifest must describe the signed bytes, and the runtime pins the NAI
# Lattice leaf. Signing the source here keeps the package copy and manifest in
# sync.
$signature = $null
if (Test-Path -LiteralPath $signingPfxPath) {
    $pfxPassword = if ($env:NAI_CA_PASSWORD) {
        $env:NAI_CA_PASSWORD
    } elseif (Test-Path -LiteralPath $signingPasswordPath) {
        (Get-Content -LiteralPath $signingPasswordPath -Raw).Trim()
    } else {
        $null
    }

    if (-not $pfxPassword) {
        if ($RequireSignature) {
            throw "ensure-fabric-host: signing PFX found at $signingPfxPath but no password (set NAI_CA_PASSWORD or $signingPasswordPath)."
        }
        Write-Warning "ensure-fabric-host: signing PFX found but no password; host will be unsigned (dev only)."
    } else {
        $signtool = Resolve-Signtool
        if (-not $signtool) {
            throw "ensure-fabric-host: signtool.exe not found (Windows SDK)."
        }

        $pfxCert = Get-PfxCertificate -FilePath $signingPfxPath -Password (ConvertTo-SecureString $pfxPassword -AsPlainText -Force)
        $rootCer = Join-Path $latticeSrc 'certs\NAI-Sovereign-Root-CA.cer'
        $interCer = Join-Path $latticeSrc 'certs\NAI-Code-Signing-CA.cer'
        if (Test-Path -LiteralPath $rootCer) {
            & certutil.exe -user -addstore -f Root $rootCer | Out-Null
        }
        if (Test-Path -LiteralPath $interCer) {
            & certutil.exe -user -addstore -f CA $interCer | Out-Null
        }

        # Sign by the certificate already in the CurrentUser\My store. Passing
        # the PFX password straight to signtool would put the secret on a
        # command line; Import-PfxCertificate keeps it in a SecureString and
        # the key stays in the store (this box already ships the sovereign CA).
        $keyedCert = Get-ChildItem Cert:\CurrentUser\My |
            Where-Object { $_.Thumbprint -eq $pfxCert.Thumbprint } |
            Select-Object -First 1
        if (-not $keyedCert) {
            Import-PfxCertificate -FilePath $signingPfxPath `
                -CertStoreLocation Cert:\CurrentUser\My `
                -Password (ConvertTo-SecureString $pfxPassword -AsPlainText -Force) | Out-Null
        }

        & $signtool sign /fd SHA256 /sha1 $pfxCert.Thumbprint `
            /tr http://timestamp.digicert.com /td SHA256 $srcExe
        if ($LASTEXITCODE -ne 0) {
            throw "ensure-fabric-host: signtool sign failed (exit $LASTEXITCODE)."
        }
        $signature = Assert-HostSignature $srcExe
        Write-Host ("[fabric-host] signed by {0} ({1})" -f $signature.SignerCertificate.Subject, $signature.SignerCertificate.Thumbprint)
    }
} elseif ($RequireSignature) {
    throw "ensure-fabric-host: signing PFX not found at $signingPfxPath, but -RequireSignature was set."
} else {
    Write-Warning "ensure-fabric-host: no signing PFX at $signingPfxPath; host will be unsigned (dev only)."
}

if ($RequireSignature -and (-not $signature -or $signature.Status -ne 'Valid')) {
    throw "ensure-fabric-host: release build requires a Valid host signature."
}

$srcHash = (Get-FileHash -LiteralPath $srcExe -Algorithm SHA256).Hash
$srcSizeMb = [math]::Round((Get-Item -LiteralPath $srcExe).Length / 1MB, 1)

# ── package staging (bundled into the MSIX) ─────────────────────────────────
if ($Stage -in @('Package', 'Both')) {
    $packageDir = Join-Path $repoRoot "src\static\lattice\host"
    New-Item -ItemType Directory -Path $packageDir -Force | Out-Null
    $packageExe = Join-Path $packageDir $hostExe

    Copy-Item -LiteralPath $srcExe -Destination $packageExe -Force -ErrorAction Stop
    $packageHash = (Get-FileHash -LiteralPath $packageExe -Algorithm SHA256).Hash
    if ($packageHash -ne $srcHash) {
        throw "ensure-fabric-host: package copy hash mismatch ($packageHash != $srcHash)"
    }

    # The protocol range is the host's published NAF handshake range (endpoint.json
    # writes {min:1,max:1}). Bump this together with lattice-protocol changes.
    $manifest = [ordered]@{
        version         = $version
        protocol_min    = 1
        protocol_max    = 1
        target          = $Target
        sha256          = $packageHash.ToLowerInvariant()
        built_at_unix_ms = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
        source          = "NAI-Lattice"
        git             = $gitDesc
        signature_status = if ($signature) { [string]$signature.Status } else { "NotSigned" }
        signer_subject  = if ($signature) { $signature.SignerCertificate.Subject } else { "" }
        signer_thumbprint = if ($signature) { $signature.SignerCertificate.Thumbprint } else { "" }
    }
    $manifestJson = $manifest | ConvertTo-Json -Depth 4
    $manifestPath = Join-Path $packageDir "host-manifest.json"
    $manifestTmp = Join-Path $packageDir "host-manifest.json.tmp"
    [System.IO.File]::WriteAllText($manifestTmp, $manifestJson, [System.Text.UTF8Encoding]::new($false))
    [System.IO.File]::Move($manifestTmp, $manifestPath, $true)

    Write-Host ("[fabric-host] packaged {0} v{1} ({2} MB) -> {3}  sha256={4}" -f $hostExe, $version, $srcSizeMb, $packageExe, $packageHash.Substring(0, 12))
    Write-Host ("[fabric-host] manifest -> {0}" -f $manifestPath)

    # Remember the source fingerprint so the next delivery can reuse this signed
    # artifact instead of changing the static hash and rebuilding the app crate.
    $markerParent = Split-Path -Parent $stageMarker
    New-Item -ItemType Directory -Path $markerParent -Force | Out-Null
    $markerJson = [ordered]@{
        fingerprint       = $fingerprint
        head              = $headFull
        target            = $Target
        version           = $version
        sha256            = $packageHash.ToLowerInvariant()
        git               = $gitDesc
        staged_at_unix_ms = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
    } | ConvertTo-Json -Depth 3
    [System.IO.File]::WriteAllText($stageMarker, $markerJson, [System.Text.UTF8Encoding]::new($false))
}

# ── legacy LocalAppData staging (dev machines only) ──────────────────────────
if ($Stage -in @('LocalAppData', 'Both')) {
    $stageDir = if ($env:NAI_LATTICE_STAGE) { $env:NAI_LATTICE_STAGE } else { Join-Path $env:LOCALAPPDATA "NAI\Lattice\v1" }
    $stageExe = Join-Path $stageDir $hostExe
    New-Item -ItemType Directory -Path $stageDir -Force | Out-Null
    try {
        Copy-Item -LiteralPath $srcExe -Destination $stageExe -Force -ErrorAction Stop
        Write-Host ("[fabric-host] staged {0} ({1} MB) -> {2}  sha256={3}" -f $hostExe, $srcSizeMb, $stageExe, $srcHash.Substring(0, 12))
    }
    catch {
        # A running host holds this exe open; that is not a delivery blocker for
        # the legacy dev path (the packaged path above is the real delivery).
        Write-Warning ("ensure-fabric-host: could not overwrite {0} ({1}) - the host is running; the packaged release is unaffected." -f $stageExe, $_.Exception.Message)
    }
}

Write-Host "[fabric-host] done: v$version ($gitDesc) target=$Target stage=$Stage"
