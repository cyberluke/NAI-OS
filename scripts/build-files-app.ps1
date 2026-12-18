# Builds the bundled "Files" file manager (files-community/Files) and stages it as
# a NAI OS static resource:
#
#   src/static/files-app/Files.msix                      sideload package (x64)
#   src/static/files-app/Microsoft.WindowsAppRuntime.msix framework dependency (x64)
#   src/static/files-app/Files.cer                        public cert the package is signed with
#   src/static/files-app/manifest.json                    identity, version, hashes, source commit
#
# By default this drives the full Files -> NAI OS offline MSIX delivery and
# verifies the embedded package bytes. -StageOnly is for the enclosing NAI
# build's dependency step; staging alone does not update an existing installer.
# The MSIX binaries are not committed (see .gitignore):
#
#   pwsh ./scripts/build-files-app.ps1             # Files + verified NAI OS installer
#   pwsh ./scripts/build-files-app.ps1 -Force      # force Files rebuild, then deliver
#   pwsh ./scripts/build-files-app.ps1 -StageOnly  # stage only, no installer delivery
#   pwsh ./scripts/build-files-app.ps1 -Register   # also register Files; never launches NAI OS
#
# Requirements: Visual Studio 2022+ with the Windows App SDK / MSIX tooling, the
# .NET SDK from the Files repo `global.json`, and the NAI OS code-signing cert
# (CN=NAI OS, O=NANOTRIK.AI) in Cert:\CurrentUser\My (the script creates a
# self-signed one with that subject when missing).
#
# Source: the Files checkout in $FilesRepo (default: sibling `Files` checkout) carries the
# NAI icon-theme integration (`Utils/Storage/Helpers/NaiIconThemeHelper.cs`).

[CmdletBinding()]
param(
    [string]$FilesRepo = $(if ($env:NAI_FILES_REPO) { $env:NAI_FILES_REPO } else { Join-Path (Split-Path (Split-Path $PSScriptRoot -Parent) -Parent) "Files" }),
    [string]$Configuration = "Release",
    [string]$Platform = "x64",
    [switch]$Force,
    [switch]$Register,
    [switch]$SkipBuild,
    [switch]$StageOnly,
    [switch]$ReuseStaged,
    [switch]$AllowApplicationShutdown,
    [switch]$TrustCertificate
)

$ErrorActionPreference = "Stop"

$repoRoot = Resolve-Path (Join-Path $PSScriptRoot "..")
if (-not $StageOnly) {
    $delivery = @{
        FilesRepo = $FilesRepo; Configuration = $Configuration; Platform = $Platform
        Force = $Force; RegisterFiles = $Register; SkipFilesBuild = $SkipBuild
        AllowApplicationShutdown = $AllowApplicationShutdown; TrustCertificate = $TrustCertificate
    }
    & (Join-Path $PSScriptRoot 'build-files-delivery.ps1') @delivery
    if ($LASTEXITCODE -ne 0) { throw "Files delivery failed ($LASTEXITCODE)" }
    return
}
$stageDir = Join-Path $repoRoot "src\static\files-app"
$manifestPath = Join-Path $stageDir "manifest.json"
$packageDir = Join-Path $FilesRepo "artifacts\AppxPackages\nai-$Configuration-$Platform"
$csproj = Join-Path $FilesRepo "src\Files.App\Files.App.csproj"
$appxManifest = Join-Path $FilesRepo "src\Files.App\Package.appxmanifest"

if (-not (Test-Path $csproj)) {
    throw "Files checkout not found at $FilesRepo (expected $csproj). Clone https://github.com/files-community/Files first."
}
if (-not (Test-Path -LiteralPath (Join-Path $FilesRepo 'src\Files.App\Utils\Storage\Helpers\NaiIconThemeHelper.cs'))) {
    throw 'The Files source must contain the NAI integrations; an unmodified upstream checkout is not a release substitute.'
}

$commit = (git -C $FilesRepo rev-parse HEAD).Trim()
$dirty = -not [string]::IsNullOrWhiteSpace((git -C $FilesRepo status --porcelain -- src))
[xml]$manifestXml = Get-Content $appxManifest
$identity = $manifestXml.Package.Identity
$version = [version]$identity.Version
$publisher = $identity.Publisher
$packageName = $identity.Name
$staged = if (Test-Path -LiteralPath $manifestPath) { Get-Content -LiteralPath $manifestPath -Raw | ConvertFrom-Json } else { $null }
$installed = Get-AppxPackage -Name $packageName -ErrorAction SilentlyContinue | Where-Object Publisher -eq $publisher

function Get-FilesInputFingerprint {
    $sourceFiles = & git -c core.quotepath=false -C $FilesRepo ls-files --cached --others --exclude-standard -- src global.json .editorconfig Directory.Build.props Directory.Build.targets Directory.Packages.props NuGet.config Files.slnx
    if ($LASTEXITCODE -ne 0) { throw 'Cannot enumerate Files source inputs.' }
    $rows = foreach ($relative in ($sourceFiles | Sort-Object -Unique)) {
        if ($relative -match '^src/Files.App/(demucs|ffmpeg|libs/nai-search-core)/' -or
            $relative -match '\.(dll|exe|pdb|lib|exp|obj)$' -or $relative -match '_i\.(c|h)$') { continue }
        $file = Join-Path $FilesRepo $relative
        if (Test-Path -LiteralPath $file -PathType Leaf) {
            "$relative`:$((Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash)"
        }
    }
    # Runtime files are immutable fetched inputs; track their full inventory, sizes and timestamps.
    foreach ($runtime in @('ffmpeg', 'demucs')) {
        $root = Join-Path $repoRoot "src\static\$runtime"
        if (-not (Test-Path -LiteralPath $root)) { throw "Required Files runtime is absent: $root" }
        $rows += [IO.Directory]::EnumerateFiles($root, '*', [IO.SearchOption]::AllDirectories) | Sort-Object | ForEach-Object {
            $file = [IO.FileInfo]::new($_)
            "$runtime/$([IO.Path]::GetRelativePath($root, $_))`:$($file.Length):$($file.LastWriteTimeUtc.Ticks)"
        }
    }
    $rows += "builder:$((Get-FileHash -LiteralPath $PSCommandPath -Algorithm SHA256).Hash)"
    return [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData([Text.Encoding]::UTF8.GetBytes(($rows -join "`n")))).ToLowerInvariant()
}
$filesInputFingerprint = Get-FilesInputFingerprint

function Get-NextPackageVersion([version]$source, [version[]]$previous) {
    $baseline = $source
    foreach ($candidate in $previous) {
        if ($candidate.Major -gt $source.Major -or ($candidate.Major -eq $source.Major -and $candidate.Minor -gt $source.Minor)) {
            throw "Installed/staged package $candidate belongs to a newer source line than $source; refusing an automatic downgrade."
        }
        if ($candidate -gt $baseline) { $baseline = $candidate }
    }
    $parts = @($baseline.Major, $baseline.Minor, $baseline.Build, $baseline.Revision)
    for ($index = 3; $index -ge 0; $index--) {
        if ($parts[$index] -lt 65535) { $parts[$index]++; return ($parts -join '.') }
        $parts[$index] = 0
    }
    throw "MSIX version space exhausted."
}

function Read-AppxManifest([string]$path) {
    $zip = [System.IO.Compression.ZipFile]::OpenRead($path)
    try {
        $entry = $zip.GetEntry("AppxManifest.xml")
        if (-not $entry -or $entry.Length -gt 1MB) { throw "Missing or oversized AppxManifest.xml in $path" }
        $reader = [System.IO.StreamReader]::new($entry.Open())
        try { return [xml]$reader.ReadToEnd() } finally { $reader.Dispose() }
    } finally { $zip.Dispose() }
}

function Publish-File([string]$source, [string]$destination) {
    $temporary = "$destination.pending-$PID"
    try { Copy-Item -LiteralPath $source -Destination $temporary -Force; [System.IO.File]::Move($temporary, $destination, $true) }
    finally { if (Test-Path -LiteralPath $temporary) { Remove-Item -LiteralPath $temporary -Force } }
}

# Keep the embedded store catalog (`src/background/modules/nai/catalog.json`,
# compiled into the binary via include_str!) coherent with the package the
# installer ships: the `version` of the `nai-files` entry must match the staged
# MSIX version. The replacement is surgical (only the version field of that one
# entry), so the rest of the committed catalog stays byte-identical.
function Sync-CatalogVersion([string]$version) {
    $catalogPath = Join-Path $repoRoot "src\background\modules\nai\catalog.json"
    if (-not (Test-Path $catalogPath)) { throw "catalog.json not found at $catalogPath" }
    $catalog = Get-Content -LiteralPath $catalogPath -Raw
    $updated = [regex]::Replace($catalog, '("id":\s*"nai-files",[\s\S]*?"version":\s*")[^"]*(")', "`${1}$version`${2}")
    if ($updated -eq $catalog) {
        if ($catalog -notmatch '"id":\s*"nai-files"') { throw "nai-files entry not found in $catalogPath" }
        Write-Host "OK: catalog.json nai-files version already $version"
        return
    }
    [System.IO.File]::WriteAllText($catalogPath, $updated, [System.Text.UTF8Encoding]::new($false))
    Write-Host "OK: catalog.json nai-files version -> $version"
}

# ---- fast incremental reuse (NO automated Files bump) ---------------------
# NAI OS incremental builds must NOT repackage + bump Files.App every time just
# to rebuild the NAI-OS Rust/UI bits. `-ReuseStaged` (the default for
# build-release-local.ps1) reuses the already-staged, verified Files payload
# verbatim: no MSBuild, no native-dialog rebuild, no version bump, no catalog
# churn. Only an explicit `-Force` (or building without `-ReuseStaged`) triggers
# a real Files repackage. The staged package + cert presence and the bundle
# stage verify are still enforced so a stale/incomplete stage is never reused.
# Placed before the kernel/fingerprint computation so incremental builds skip
# that git+hash scan entirely.
if ($ReuseStaged -and -not $Force -and -not $Register -and $staged -and -not [string]::IsNullOrWhiteSpace($staged.version)) {
    $stagedPackage = Join-Path $stageDir $staged.package
    if (-not (Test-Path -LiteralPath $stagedPackage)) { throw "Reuse requested but staged Files package is missing: $stagedPackage" }
    if (-not (Test-Path -LiteralPath (Join-Path $stageDir $staged.certificate))) { throw "Reuse requested but staged Files certificate is missing." }
    if ($staged.packageName -ne $packageName) {
        Write-Warning "Staged Files identity '$($staged.packageName)' differs from source '$packageName'. Reusing the staged payload; Files is built out-of-band and the release lane must not rebuild it. Replace src/static/files-app when the async Files build is ready."
    }
    if ($staged.publisher -ne $publisher) {
        Write-Warning "Staged Files publisher '$($staged.publisher)' differs from source '$publisher'. Reusing the staged payload; Files is built out-of-band."
    }
    $actualSha = (Get-FileHash -LiteralPath $stagedPackage -Algorithm SHA256).Hash.ToLower()
    if ($actualSha -ne $staged.packageSha256) { throw "Reuse requested but staged Files package hash mismatch (stale stage)." }
    Write-Host "OK: reusing staged Files $($staged.version) (no rebuild/bump; -Force to repackage)"
    Sync-CatalogVersion $staged.version
    $tsxCli = Join-Path $repoRoot 'node_modules\tsx\dist\cli.mjs'
    & node $tsxCli (Join-Path $PSScriptRoot 'files-bundle.ts') --stage-only
    if ($LASTEXITCODE -ne 0) { throw 'Reuse verify of staged Files payload failed.' }
    return
}

# ---- shared lexical search kernel (nai-search-core) -------------------------
# The Files MSIX carries the same kernel the NAI OS launcher executes. It is
# built from this checkout, never discovered from a mutable resource folder.
$kernelDir = Join-Path $repoRoot "libs\nai-search-core"
$kernelDll = Join-Path $kernelDir "artifacts\x64\nai_search_core.dll"
$kernelLib = Join-Path $kernelDir "artifacts\x64\nai_search_core.lib"
$kernelCommit = (git -C $repoRoot rev-parse HEAD).Trim()
$kernelDirty = -not [string]::IsNullOrWhiteSpace((git -C $repoRoot status --porcelain -- libs/nai-search-core src/background/modules/nai libs/core/src/handlers Cargo.toml Cargo.lock .cargo rust-toolchain.toml))
function Get-KernelSourceHash {
    $sources = @(Get-ChildItem -LiteralPath (Join-Path $kernelDir 'src') -File -Recurse)
    $sources += Get-Item -LiteralPath (Join-Path $kernelDir 'Cargo.toml')
    foreach ($relative in @('Cargo.toml', 'Cargo.lock', '.cargo/config.toml', 'rust-toolchain.toml')) {
        $path = Join-Path $repoRoot $relative
        if (Test-Path -LiteralPath $path -PathType Leaf) { $sources += Get-Item -LiteralPath $path }
    }
    $rows = $sources | Sort-Object FullName | ForEach-Object {
        "$($_.FullName.Substring($repoRoot.Path.Length)):$((Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash)"
    }
    $sha = [Security.Cryptography.SHA256]::Create()
    try {
        return [BitConverter]::ToString($sha.ComputeHash([Text.Encoding]::UTF8.GetBytes(($rows -join "`n")))).Replace('-', '').ToLowerInvariant().Substring(0, 12)
    } finally { $sha.Dispose() }
}
$kernelSourceHash = Get-KernelSourceHash

if (-not $Force -and -not $Register -and $staged -and
    $staged.packageName -eq $packageName -and $staged.publisher -eq $publisher -and
    $staged.filesInputFingerprint -eq $filesInputFingerprint -and $staged.kernelSourceHash -eq $kernelSourceHash -and
    $staged.configuration -eq $Configuration -and $staged.architecture -eq $Platform) {
    Sync-CatalogVersion $staged.version
    # Invoke tsx directly through the local Node so the flow does not depend on
    # the Windows `npx.ps1` shim (which can leave $NODE_EXE empty when driven
    # from a Tauri/npm LIFECYCLE-script context on this machine).
    $tsxCli = Join-Path $repoRoot 'node_modules\tsx\dist\cli.mjs'
    & node $tsxCli (Join-Path $PSScriptRoot 'files-bundle.ts') --stage-only
    if ($LASTEXITCODE -eq 0) {
        Write-Host "OK: reusing verified Files $($staged.version); source/runtime inputs are unchanged."
        return
    }
    throw 'The cached Files payload failed verification; rebuild with -Force.'
}

function Invoke-KernelBuild([string]$targetDir, [string]$profile) {
    New-Item -ItemType Directory -Path $targetDir -Force | Out-Null
    $cargoTarget = if ($env:CARGO_TARGET_DIR) {
        if ([IO.Path]::IsPathRooted($env:CARGO_TARGET_DIR)) { $env:CARGO_TARGET_DIR }
        else { Join-Path $repoRoot $env:CARGO_TARGET_DIR }
    } else { Join-Path $repoRoot 'target' }
    $arguments = @('build', '--locked', '--manifest-path', (Join-Path $kernelDir 'Cargo.toml'), '--lib',
        '--target', 'x86_64-pc-windows-msvc', '--target-dir', $cargoTarget)
    if ($profile -eq 'release') { $arguments += '--release' }
    elseif ($profile -ne 'debug') { $arguments += @('--profile', $profile) }
    & cargo @arguments
    if ($LASTEXITCODE -ne 0) { throw 'Building the packaged search kernel failed.' }
    $dllSource = Join-Path $cargoTarget "x86_64-pc-windows-msvc\$profile\nai_search_core.dll"
    $libSource = Join-Path $cargoTarget "x86_64-pc-windows-msvc\$profile\nai_search_core.dll.lib"
    if (-not (Test-Path $dllSource) -or -not (Test-Path $libSource)) {
        throw "Cargo did not produce the expected $profile kernel artifacts."
    }
    Publish-File $dllSource (Join-Path $targetDir "nai_search_core.dll")
    Publish-File $libSource (Join-Path $targetDir "nai_search_core.lib")
}

if ($SkipBuild) {
    if (-not $staged -or $staged.kernelSourceHash -ne $kernelSourceHash -or
        -not (Test-Path -LiteralPath $kernelDll) -or -not (Test-Path -LiteralPath $kernelLib) -or
        (Get-FileHash -LiteralPath $kernelDll -Algorithm SHA256).Hash -ne $staged.kernelDllSha256) {
        throw 'SkipBuild requires a previously verified kernel built from the current sources.'
    }
} else {
    Invoke-KernelBuild (Join-Path $kernelDir "artifacts\x64") "release"
}
if ((Get-KernelSourceHash) -ne $kernelSourceHash) { throw 'Kernel sources changed during compilation; refusing to stamp stale provenance.' }

# Stage the kernel into the Files checkout so its csproj Content/NativeLibrary
# entries resolve during the MSIX build below.
$filesKernelDir = Join-Path $FilesRepo "src\Files.App\libs\nai-search-core\x64"
New-Item -ItemType Directory -Path $filesKernelDir -Force | Out-Null
Publish-File $kernelDll (Join-Path $filesKernelDir "nai_search_core.dll")
Publish-File $kernelLib (Join-Path $filesKernelDir "nai_search_core.lib")

# Stage the bundled FFmpeg 9 toolset into the Files checkout so its csproj
# Content entries resolve during the MSIX build (Pulse audio trim/extract).
# This is a required delivery dependency, not an optional reduced-feature package.
$ffmpegDir = Join-Path $repoRoot "src\static\ffmpeg"
$filesFfmpegDir = Join-Path $FilesRepo "src\Files.App\ffmpeg"
$filesFfmpegExe = Join-Path $filesFfmpegDir "ffmpeg.exe"
$filesFfmpegProbe = Join-Path $filesFfmpegDir "ffprobe.exe"
if ((Test-Path (Join-Path $ffmpegDir "ffmpeg.exe")) -and (Test-Path (Join-Path $ffmpegDir "ffprobe.exe"))) {
    New-Item -ItemType Directory -Path $filesFfmpegDir -Force | Out-Null
    Publish-File (Join-Path $ffmpegDir "ffmpeg.exe") $filesFfmpegExe
    Publish-File (Join-Path $ffmpegDir "ffprobe.exe") $filesFfmpegProbe
    $ffmpegVersion = (& $filesFfmpegExe -version 2>&1 | Select-Object -First 1)
    Write-Host "OK: staged FFmpeg into Files checkout ($ffmpegVersion)"
} else {
    throw "FFmpeg 9 is required for Files delivery; run scripts/fetch-ffmpeg.ps1."
}

# Stage the bundled Demucs 4 runtime into the Files checkout so its csproj
# Content entries resolve during the MSIX build (Pulse audio split).
$demucsDir = Join-Path $repoRoot "src\static\demucs"
$filesDemucsDir = Join-Path $FilesRepo "src\Files.App\demucs"
if (Test-Path (Join-Path $demucsDir "python\python.exe")) {
    # Replace the whole runtime (python version or site-packages may have
    # changed); stale files must never survive into the package. The torch
    # include tree contains paths beyond MAX_PATH, which makes Remove-Item
    # -Recurse fail with "directory is not empty"; Directory.Delete is
    # long-path aware under pwsh 7.
    if (Test-Path -LiteralPath $filesDemucsDir) {
        [System.IO.Directory]::Delete($filesDemucsDir, $true)
    }
    New-Item -ItemType Directory -Path $filesDemucsDir -Force | Out-Null
    # robocopy copies the CONTENTS into the target (Copy-Item -Recurse into an
    # existing dir would nest demucs\demucs\...) and is long-path aware.
    # Exit codes below 8 are success (1 = files copied).
    & robocopy $demucsDir $filesDemucsDir /E /NFL /NDL /NJH /NJS /NP | Out-Null
    if ($LASTEXITCODE -ge 8) { throw "staging Demucs runtime failed (robocopy exit $LASTEXITCODE)" }
    $demucsVersion = Get-Content (Join-Path $filesDemucsDir "version.txt") -ErrorAction SilentlyContinue
    $demucsSize = [math]::Round(((Get-ChildItem -LiteralPath $filesDemucsDir -Recurse -File | Measure-Object Length -Sum).Sum / 1MB), 1)
    Write-Host "OK: staged Demucs runtime into Files checkout ($([string]::Join('; ', $demucsVersion)), $demucsSize MB)"
} else {
    throw "The bundled Demucs runtime is required for Files delivery; run scripts/fetch-demucs.ps1."
}

function Get-PublisherHash([string]$publisherDn) {
    # Package family name suffix: first 13 chars of a Crockford base32 of the
    # SHA-256 of the UTF-16LE publisher string (what the deployment stack computes).
    $bytes = [System.Text.Encoding]::Unicode.GetBytes($publisherDn)
    $hash = [System.Security.Cryptography.SHA256]::HashData($bytes)
    # 64 bits + one zero padding bit = 13 groups of 5 bits
    $bits = (-join ($hash[0..7] | ForEach-Object { [Convert]::ToString($_, 2).PadLeft(8, '0') })) + "0"
    $alphabet = "0123456789abcdefghjkmnpqrstvwxyz"
    $out = ""
    for ($i = 0; $i -lt 13; $i++) {
        $chunk = $bits.Substring($i * 5, 5)
        $out += $alphabet[[Convert]::ToInt32($chunk, 2)]
    }
    return $out
}

$familyName = "$packageName" + "_" + (Get-PublisherHash $publisher)

if (-not $Force -and (Test-Path $manifestPath) -and $staged.filesInputFingerprint -eq $filesInputFingerprint) {
    $existing = Get-Content $manifestPath -Raw | ConvertFrom-Json
    if ($existing.sourceCommit -eq $commit -and $existing.configuration -eq $Configuration -and $existing.architecture -eq $Platform -and
        $existing.kernelCommit -eq $kernelCommit -and $existing.kernelSourceHash -eq $kernelSourceHash -and
        (Test-Path (Join-Path $stageDir $existing.package)) -and (Test-Path (Join-Path $stageDir $existing.certificate))) {
        if ((Get-FileHash (Join-Path $stageDir $existing.package) -Algorithm SHA256).Hash -eq $existing.packageSha256) {
            Write-Host "OK: files-app already staged for $commit ($($existing.version)); use -Force to rebuild."
            Sync-CatalogVersion $existing.version
            if (-not $Register) { exit 0 }
            $SkipBuild = $true
        }
    }
}

$previousVersions = @($installed | ForEach-Object { [version]$_.Version })
if ($staged -and $staged.packageName -eq $packageName -and $staged.publisher -eq $publisher) { $previousVersions += [version]$staged.version }
$version = Get-NextPackageVersion $version $previousVersions

# ---- signing certificate -------------------------------------------------
$cert = Get-ChildItem Cert:\CurrentUser\My | Where-Object { $_.Subject -eq $publisher -and $_.HasPrivateKey } |
    Sort-Object NotAfter -Descending | Select-Object -First 1
if (-not $cert) {
    Write-Host "Creating self-signed packaging certificate $publisher in Cert:\CurrentUser\My"
    $cert = New-SelfSignedCertificate -Type Custom -Subject $publisher -KeyUsage DigitalSignature `
        -FriendlyName "NAI Files" -CertStoreLocation Cert:\CurrentUser\My -NotAfter (Get-Date).AddYears(3) `
        -TextExtension @("2.5.29.37={text}1.3.6.1.5.5.7.3.3", "2.5.29.19={text}")
}
Write-Host "Signing with $($cert.Subject) $($cert.Thumbprint) (expires $($cert.NotAfter))"

# ---- build + package ----------------------------------------------------
if (-not $SkipBuild) {
    # The C# project does not build the COM DLLs or the default-file-manager
    # launcher (only the solution has those dependencies). Repackaging stale
    # native assets leaves picker/protocol fixes unapplied.
    $vswhere = Join-Path ${env:ProgramFiles(x86)} "Microsoft Visual Studio\Installer\vswhere.exe"
    $vs = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    if (-not $vs) { throw "Visual C++/ATL build tools are required for the Files dialog bridge." }
    $nativeMSBuild = Join-Path $vs "MSBuild\Current\Bin\MSBuild.exe"
    $nativeTargets = @(
        @{ Project = "Files.App.OpenDialog\Files.App.OpenDialog.vcxproj"; Platform = "x64" },
        @{ Project = "Files.App.SaveDialog\Files.App.SaveDialog.vcxproj"; Platform = "x64" },
        @{ Project = "Files.App.LegacyDialog\Files.App.LegacyDialog.vcxproj"; Platform = "x64" },
        @{ Project = "Files.App.LegacyDialog\Files.App.LegacyDialog.vcxproj"; Platform = "Win32" },
        @{ Project = "Files.App.LegacyDialog\Files.App.LegacyHookHost.vcxproj"; Platform = "Win32" },
        # Packaged as Assets\FilesOpenDialog\Files.App.Launcher.exe and copied to
        # %LOCALAPPDATA%\Files when NAI Files becomes the default file manager.
        # Its PostBuildEvent drops the fresh exe into the Assets folder. The
        # project declares the upstream v145 toolset; this delivery lane builds
        # with the installed VS 2022 v143 toolset like the dialog projects.
        @{ Project = "Files.App.Launcher\Files.App.Launcher.vcxproj"; Platform = "x64"; Toolset = "v143" }
    )
    foreach ($target in $nativeTargets) {
        $project = Join-Path $FilesRepo ("src\" + $target.Project)
        $nativeArgs = @($project, '-t:Build', "-p:Configuration=$Configuration", "-p:Platform=$($target.Platform)",
            '-m:1', '-nodeReuse:false', '-nologo', '-v:minimal')
        if ($target.Toolset) { $nativeArgs += "-p:PlatformToolset=$($target.Toolset)" }
        & $nativeMSBuild @nativeArgs
        if ($LASTEXITCODE -ne 0) { throw "Native dialog build failed: $($target.Project) ($LASTEXITCODE)" }
    }

    # The Files repo pins a .NET 11 SDK (global.json) whose project system needs
    # MSBuild 18+; the SDK's own MSBuild (`dotnet msbuild`) always matches, while
    # Visual Studio 2022's MSBuild 17 cannot load it. The Windows App SDK MSIX
    # tooling (makeappx/signtool from the Windows SDK) runs fine from `dotnet`.
    #
    # .NET 11 was installed per-user via dotnet-install (<home>\.dotnet11)
    # before GA; if the default `dotnet` cannot satisfy the Files global.json,
    # prepend that install so this script works without admin elevation.
    $dotnet = Get-Command dotnet -ErrorAction SilentlyContinue
    if (-not $dotnet) { throw ".NET SDK not found (dotnet is required to build Files)." }

    $filesGlobalJson = Join-Path $FilesRepo "global.json"
    $requiredSdk = if (Test-Path $filesGlobalJson) {
        $gj = Get-Content $filesGlobalJson -Raw | ConvertFrom-Json
        $gj.sdk.version
    } else { $null }

    $resolved = & dotnet --list-sdks 2>$null | Select-String -Pattern "^$([regex]::Escape($requiredSdk))" -Quiet
    if ($requiredSdk -and -not $resolved) {
        $userDotnet = Join-Path $env:USERPROFILE ".dotnet11"
        $userDotnetExe = Join-Path $userDotnet "dotnet.exe"
        $userResolved = $false
        if (Test-Path $userDotnetExe) {
            $userResolved = & $userDotnetExe --list-sdks 2>$null | Select-String -Pattern "^$([regex]::Escape($requiredSdk))" -Quiet
        }
        if ($userResolved) {
            Write-Host "Default dotnet lacks SDK $requiredSdk; using per-user install at $userDotnet"
            $env:PATH = "$userDotnet;" + $env:PATH
            $env:DOTNET_ROOT = $userDotnet
            $dotnet = Get-Command dotnet
        }
    }
    $resolved = & dotnet --list-sdks 2>$null | Select-String -Pattern "^$([regex]::Escape($requiredSdk))" -Quiet
    if (-not $resolved) {
        throw ".NET SDK $requiredSdk not found (install it or adjust Files/global.json)."
    }
    Write-Host "Using $(& dotnet --version) SDK / MSBuild $(& dotnet msbuild -version -nologo)"

    # Retain earlier artifacts: a developer registration may still point at one.
    New-Item -ItemType Directory -Path $packageDir -Force | Out-Null

    Write-Host "Restoring Files.App ($Configuration|$Platform)"
    & dotnet msbuild $csproj -t:Restore -p:Platform=$Platform -p:Configuration=$Configuration -v:minimal -nologo
    if ($LASTEXITCODE -ne 0) { throw "restore failed ($LASTEXITCODE)" }

    # Stamp the version into the manifest for this build only (restored below), the
    # same way the upstream CD workflow configures Package.appxmanifest in place.
    $manifestBackup = [System.IO.File]::ReadAllBytes($appxManifest)
    try {
        $manifestXml.Package.Identity.Version = $version
        $manifestXml.Save($appxManifest)
        Write-Host "Building and packaging Files.App $version -> $packageDir"
        & dotnet msbuild $csproj -t:Build `
        -p:Configuration=$Configuration `
        -p:Platform=$Platform `
        -p:AppxBundlePlatforms=$Platform `
        -p:AppxBundle=Never `
        -p:GenerateAppxPackageOnBuild=true `
        -p:UapAppxPackageBuildMode=SideloadOnly `
        -p:AppxPackageDir="$packageDir\" `
        -p:AppxPackageSigningEnabled=true `
        -p:PackageCertificateThumbprint=$($cert.Thumbprint) `
        -p:PackageCertificateKeyFile= `
        -p:PackageCertificatePassword= `
        -v:minimal -nologo -consoleloggerparameters:ErrorsOnly `
        "-fileloggerparameters:LogFile=$packageDir\files-build.log;Verbosity=normal"
        if ($LASTEXITCODE -ne 0) { throw "build/package failed ($LASTEXITCODE)" }
    } finally { [System.IO.File]::WriteAllBytes($appxManifest, $manifestBackup) }
}

$msix = Get-ChildItem $packageDir -Recurse -Filter "*.msix" | Where-Object { $_.DirectoryName -notmatch '\\Dependencies\\' } |
    Sort-Object LastWriteTime -Descending | Select-Object -First 1
if (-not $msix) { throw "no .msix produced under $packageDir" }
$dependency = Get-ChildItem $packageDir -Recurse -Filter "Microsoft.WindowsAppRuntime*.msix" |
    Where-Object { $_.DirectoryName -match "\\Dependencies\\$Platform$" } | Select-Object -First 1
if (-not $dependency) { throw "Windows App Runtime dependency package not found under $packageDir" }

$builtManifest = Read-AppxManifest $msix.FullName
if ($builtManifest.Package.Identity.Name -ne $packageName -or $builtManifest.Package.Identity.Publisher -ne $publisher) { throw "Built package identity does not match this source." }
if (-not $SkipBuild -and [version]$builtManifest.Package.Identity.Version -ne [version]$version) { throw "MSIX version differs from the requested build; refusing to publish stale output." }
$version = [string]$builtManifest.Package.Identity.Version
if ($SkipBuild) {
    $prebuiltHash = (Get-FileHash -LiteralPath $msix.FullName -Algorithm SHA256).Hash
    if (-not $staged -or $staged.packageSha256 -ne $prebuiltHash -or $staged.certThumbprint -ne $cert.Thumbprint) {
        throw "SkipBuild requires a previously verified staged package and matching signer; rebuild to establish provenance."
    }
    $commit = $staged.sourceCommit; $dirty = $staged.sourceDirty
}
$dependencyXml = Read-AppxManifest $dependency.FullName
if (-not $SkipBuild -and (Get-FilesInputFingerprint) -ne $filesInputFingerprint) {
    throw 'Files source/runtime inputs changed during the build; refusing to publish mixed provenance.'
}

# Verify the native implementations in the package, not just a bumped MSIX version.
$nativeDialogs = [ordered]@{}
$archive = [System.IO.Compression.ZipFile]::OpenRead($msix.FullName)
try {
    foreach ($file in @("Files.App.OpenDialog64.dll", "Files.App.SaveDialog64.dll", "Files.App.LegacyDialog64.dll", "Files.App.LegacyDialog32.dll", "Files.App.LegacyHookHost32.exe")) {
        $asset = Join-Path $FilesRepo "src\Files.App\Assets\FilesOpenDialog\$file"
        $entry = $archive.GetEntry("Assets/FilesOpenDialog/$file")
        if (-not $entry) { throw "Native dialog asset missing from MSIX: $file" }
        $stream = $entry.Open()
        try { $packagedHash = [Convert]::ToHexString([System.Security.Cryptography.SHA256]::HashData($stream)).ToLowerInvariant() }
        finally { $stream.Dispose() }
        if ($packagedHash -ne (Get-FileHash -LiteralPath $asset -Algorithm SHA256).Hash.ToLowerInvariant()) {
            throw "Native dialog asset is stale in MSIX: $file"
        }
        $nativeDialogs[$file] = $packagedHash
    }
} finally { $archive.Dispose() }

# ---- stage ---------------------------------------------------------------
New-Item -ItemType Directory -Path $stageDir -Force | Out-Null
Publish-File $msix.FullName (Join-Path $stageDir "Files.msix")
Publish-File $dependency.FullName (Join-Path $stageDir "Microsoft.WindowsAppRuntime.msix")
$temporaryCert = Join-Path $stageDir "Files.cer.pending-$PID"
try {
    Export-Certificate -Cert $cert -FilePath $temporaryCert -Type CERT -Force | Out-Null
    [System.IO.File]::Move($temporaryCert, (Join-Path $stageDir "Files.cer"), $true)
} finally { if (Test-Path -LiteralPath $temporaryCert) { Remove-Item -LiteralPath $temporaryCert -Force } }

$manifest = [ordered]@{
    schema            = 1
    packageName       = $packageName
    publisher         = $publisher
    packageFamilyName = $familyName
    applicationId     = "App"
    aumid             = "$familyName!App"
    version           = $version
    architecture      = $Platform
    configuration     = $Configuration
    package           = "Files.msix"
    packageSha256     = (Get-FileHash (Join-Path $stageDir "Files.msix") -Algorithm SHA256).Hash.ToLower()
    certificate       = "Files.cer"
    certThumbprint    = $cert.Thumbprint.ToLower()
    dependencies      = @(
        [ordered]@{
            file    = "Microsoft.WindowsAppRuntime.msix"
            name    = $dependencyXml.Package.Identity.Name
            version = $dependencyXml.Package.Identity.Version
            sha256  = (Get-FileHash (Join-Path $stageDir "Microsoft.WindowsAppRuntime.msix") -Algorithm SHA256).Hash.ToLower()
        }
    )
    sourceRepo        = "https://github.com/files-community/Files"
    sourceCommit      = $commit
    sourceDirty       = $dirty
    filesInputFingerprint = $filesInputFingerprint
    nativeDialogs     = $nativeDialogs
    kernelRepo        = "https://github.com/cyberluke/NAI-OS"
    kernelCommit      = $kernelCommit
    kernelDirty       = $kernelDirty
    kernelSourceHash  = $kernelSourceHash
    kernelDllSha256   = (Get-FileHash $kernelDll -Algorithm SHA256).Hash.ToLower()
    kernelAbiVersion  = 1
    builtAt           = (Get-Date).ToUniversalTime().ToString("o")
}
$temporaryManifest = "$manifestPath.pending-$PID"
try {
    $manifest | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath $temporaryManifest -Encoding utf8
    [System.IO.File]::Move($temporaryManifest, $manifestPath, $true)
} finally { if (Test-Path -LiteralPath $temporaryManifest) { Remove-Item -LiteralPath $temporaryManifest -Force } }

$size = (Get-Item (Join-Path $stageDir "Files.msix")).Length / 1MB
Write-Host ("OK: staged Files {0} ({1}) {2:N1} MB -> {3}" -f $version, $familyName, $size, $stageDir)
Sync-CatalogVersion $version

# ---- optional local registration ------------------------------------------
if ($Register) {
    $trusted = Get-ChildItem Cert:\LocalMachine\TrustedPeople | Where-Object { $_.Thumbprint -eq $cert.Thumbprint }
    if (-not $trusted) {
        if (-not $TrustCertificate) { throw "Package staged, but certificate trust needs explicit approval. Rerun with -Register -SkipBuild -TrustCertificate to show the elevation prompt." }
        Write-Host "Trusting $($cert.Thumbprint) in LocalMachine\TrustedPeople (elevation prompt)"
        $cer = Join-Path $stageDir "Files.cer"
        Start-Process -Verb RunAs -Wait -FilePath "certutil.exe" -ArgumentList @("-addstore", "TrustedPeople", "`"$cer`"")
    }
    $existing = Get-AppxPackage -Name $packageName
    # Never uninstall an existing development registration: that can erase its
    # local state. Let Windows perform an identity-preserving update or fail safe.
    Write-Host "Installing $($msix.Name) for the current user"
    $registration = @{ Path = (Join-Path $stageDir "Files.msix"); DependencyPath = (Join-Path $stageDir "Microsoft.WindowsAppRuntime.msix") }
    if ($AllowApplicationShutdown) { $registration.ForceApplicationShutdown = $true }
    else { $registration.DeferRegistrationWhenPackagesAreInUse = $true }
    Add-AppxPackage @registration
    $installed = Get-AppxPackage -Name $packageName
    if (-not $installed -or [version]$installed.Version -ne [version]$version) {
        throw "Package registration is still pending; close its running windows before verifying this build."
    }
    $nativeDir = Join-Path $env:LOCALAPPDATA "Packages\$familyName\LocalState\FilesOpenDialog\$($installed.PackageFullName)"
    New-Item -ItemType Directory -Force -Path $nativeDir | Out-Null
    foreach ($asset in $nativeDialogs.Keys) {
        $source = Join-Path $installed.InstallLocation "Assets\FilesOpenDialog\$asset"
        $destination = Join-Path $nativeDir $asset
        Copy-Item -LiteralPath $source -Destination $destination -Force
        if ((Get-FileHash -LiteralPath $destination -Algorithm SHA256).Hash.ToLowerInvariant() -ne $nativeDialogs[$asset]) {
            throw "Registered dialog asset hash mismatch: $asset"
        }
    }
    # Refresh already-enabled replacements; never enable a disabled picker or replace another provider.
    $overrides = @{
        "{DC1C5A9C-E88A-4DDE-A5A1-60F82A20AEF7}" = "Files.App.OpenDialog64.dll"
        "{C0B4E2F3-BA21-4773-8DBA-335EC946EB8B}" = "Files.App.SaveDialog64.dll"
    }
    foreach ($clsid in $overrides.Keys) {
        $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey("Software\Classes\CLSID\$clsid\InprocServer32", $true)
        if (-not $key) { continue }
        try {
            $current = [string]$key.GetValue("")
            if ([IO.Path]::GetFileName($current) -eq $overrides[$clsid]) {
                $key.SetValue("", (Join-Path $nativeDir $overrides[$clsid]))
                $key.SetValue("ThreadingModel", "Apartment")
                Write-Host "OK: refreshed native dialog $clsid -> $version"
            }
        } finally { $key.Dispose() }
    }
    $installed | Format-List Name, PackageFullName, Version, InstallLocation, IsDevelopmentMode, SignatureKind
}
