# Copyright (c) NAI OS
# Licensed under the MIT License.
#
# Stage the NAF/1 Python client wheel into the NAI OS package payload.
#
# WHY: LUSI fabric telemetry imports `nai_lattice_client` from the managed LUSI
# venv. The package is owned by NAI-Lattice and is NOT published on PyPI, so a
# `requirements.txt` spec would either 404 or silently omit it. The Lattice
# owner already builds the wheel under `packages/naf-client-py/dist`; this
# stage copies that exact wheel into `src/static/lattice/python`, records its
# SHA-256 in PROVENANCE.json, and the provisioning manifest
# (`lattice-python-client`) installs that pinned wheel into the venv.
#
# The destination is generated (see .gitignore); a clean checkout stages it
# before the MSIX snapshot is taken, exactly like the fabric host.
#
# Usage:
#   pwsh ./scripts/stage-lattice-python-client.ps1
#   pwsh ./scripts/stage-lattice-python-client.ps1 -LatticeRepo ..\NAI-Lattice
#   pwsh ./scripts/stage-lattice-python-client.ps1 -FailIfMissing   # release gate

[CmdletBinding()]
param(
    [string]$LatticeRepo = $(if ($env:NAI_LATTICE_SRC) { $env:NAI_LATTICE_SRC } else { Join-Path (Split-Path -Parent (Split-Path -Parent $PSScriptRoot)) 'NAI-Lattice' }),

    [string]$Destination = 'src/static/lattice/python',

    [string]$ExpectedSha256 = '',

    # Release builds set this so a missing Lattice checkout cannot silently
    # publish a package whose telemetry provisioning step has no wheel.
    [switch]$FailIfMissing
)

$ErrorActionPreference = 'Stop'

function Fail-Or-Warn([string]$Message) {
    if ($FailIfMissing) { throw $Message }
    Write-Warning "$Message - LUSI telemetry provisioning will be unavailable in this package"
    exit 0
}

$repoRoot = Split-Path -Parent $PSScriptRoot
$destinationPath = if ([System.IO.Path]::IsPathRooted($Destination)) {
    [System.IO.Path]::GetFullPath($Destination)
} else {
    [System.IO.Path]::GetFullPath((Join-Path $repoRoot $Destination))
}

if (-not (Test-Path -LiteralPath (Join-Path $LatticeRepo 'Cargo.toml'))) {
    Fail-Or-Warn "stage-lattice-python-client: NAI-Lattice workspace not found at $LatticeRepo (set NAI_LATTICE_SRC)"
}

$wheelRoot = Join-Path $LatticeRepo 'packages\naf-client-py\dist'
if (-not (Test-Path -LiteralPath $wheelRoot)) {
    Fail-Or-Warn "stage-lattice-python-client: wheel directory not found at $wheelRoot"
}

$wheelCandidates = Get-ChildItem -LiteralPath $wheelRoot -Filter 'nai_lattice_client-*.whl' -File |
    ForEach-Object {
        if ($_.Name -match '^nai_lattice_client-(?<version>[0-9]+(?:\.[0-9]+)*)-') {
            [pscustomobject]@{ File = $_; Version = [version]$Matches.version }
        }
    } |
    Sort-Object -Property Version -Descending
$wheel = if ($wheelCandidates) { $wheelCandidates[0].File } else { $null }
if (-not $wheel) {
    Fail-Or-Warn "stage-lattice-python-client: no nai_lattice_client-*.whl under $wheelRoot"
}

$version = ''
if ($wheel.Name -match '^nai_lattice_client-(?<version>[0-9]+(?:\.[0-9]+)*)-') {
    $version = $Matches.version
}
if (-not $version) {
    throw "stage-lattice-python-client: cannot parse a version from $($wheel.Name)"
}

Add-Type -AssemblyName System.IO.Compression.FileSystem
$zip = [System.IO.Compression.ZipFile]::OpenRead($wheel.FullName)
try {
    $entry = $zip.Entries | Where-Object { $_.FullName -eq 'nai_lattice_client/__init__.py' } | Select-Object -First 1
} finally {
    $zip.Dispose()
}
if (-not $entry) {
    throw "stage-lattice-python-client: $($wheel.Name) is not a nai_lattice_client wheel"
}

$actualSha256 = (Get-FileHash -LiteralPath $wheel.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
if ($ExpectedSha256 -and $actualSha256 -ne $ExpectedSha256.Trim().ToLowerInvariant()) {
    throw "stage-lattice-python-client: wheel sha256 $actualSha256 does not match the authorized $ExpectedSha256"
}

New-Item -ItemType Directory -Path $destinationPath -Force | Out-Null
$target = Join-Path $destinationPath $wheel.Name
Copy-Item -LiteralPath $wheel.FullName -Destination $target -Force

$provenance = [ordered]@{
    schema = 'nai.lattice.python-client-stage/v1'
    name = 'nai-lattice-client'
    version = $version
    wheel = $wheel.Name
    sha256 = $actualSha256
    sizeBytes = $wheel.Length
    source = 'NAI-Lattice/packages/naf-client-py/dist'
    stagedAt = (Get-Date).ToUniversalTime().ToString('o')
}
$provenance | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath (Join-Path $destinationPath 'PROVENANCE.json') -Encoding utf8NoBOM

Write-Host "lattice-python-client: staged $($wheel.Name) (sha256 $actualSha256)"
exit 0

