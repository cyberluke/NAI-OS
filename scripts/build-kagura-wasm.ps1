<#
.SYNOPSIS
    Compile C / LLVM IR frontend math modules into Kagura Matryoshka-hardened WebAssembly (`.wasm`).

.DESCRIPTION
    Executes the 3-stage WebAssembly protection pipeline:
      1. `clang.exe --target=wasm32-unknown-unknown -O1 -Xclang -disable-llvm-passes -S -emit-llvm`
      2. `kagura-opt.exe -mtriple=wasm32-unknown-unknown -kagura-spaghetti-vm -kagura-spaghetti-all -kagura-fla -kagura-bcf -kagura-sub -kagura-moka`
      3. `clang.exe --target=wasm32-unknown-unknown -O2 -nostdlib -Wl,--no-entry ... -o <OutputWasm>`

    Supports explicit `-ClangPath` / `-KaguraOptPath`, environment variables
    (`NAI_LLVM_CLANG`, `NAI_LLVM_BIN`, `NAI_KAGURA_OPT`), or automatic local
    toolchain discovery. Pass `-SelfTest` to run an end-to-end compilation,
    string-hygiene, and Node `WebAssembly.instantiate` parity check.
#>
#requires -Version 7

[CmdletBinding()]
param(
    [string]$InputSource = "",
    [string]$OutputWasm = "",
    [string]$ClangPath = "",
    [string]$KaguraOptPath = "",
    [string]$ComponentId = "nai.ui.wasm.math",
    [string]$CustomerSeed = "",
    [string]$BuildId = "",
    [string[]]$ExportSymbols = @(),
    [string[]]$ExtraClangArgs = @(),
    [switch]$StripSymbols,
    [switch]$KeepIntermediates,
    [switch]$SelfTest
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

function Get-LocalDriveCandidateDirs {
    param([string]$AnchorDir)
    $driveRoot = [System.IO.Path]::GetPathRoot($AnchorDir)
    if ([string]::IsNullOrWhiteSpace($driveRoot) -or -not (Test-Path -LiteralPath $driveRoot)) {
        return @()
    }
    $results = [System.Collections.Generic.List[string]]::new()
    $lvl1 = @(Get-ChildItem -LiteralPath $driveRoot -Directory -ErrorAction SilentlyContinue)
    foreach ($d1 in $lvl1) {
        $results.Add($d1.FullName)
        $lvl2 = @(Get-ChildItem -LiteralPath $d1.FullName -Directory -ErrorAction SilentlyContinue)
        foreach ($d2 in $lvl2) {
            $results.Add($d2.FullName)
            $lvl3 = @(Get-ChildItem -LiteralPath $d2.FullName -Directory -ErrorAction SilentlyContinue)
            foreach ($d3 in $lvl3) {
                $results.Add($d3.FullName)
            }
        }
    }
    return $results
}

function Resolve-ClangWasmTool {
    param([string]$ExplicitPath, [string[]]$SearchRoots)
    $candidates = [System.Collections.Generic.List[string]]::new()
    if (-not [string]::IsNullOrWhiteSpace($ExplicitPath)) {
        $candidates.Add($ExplicitPath)
    }
    foreach ($envVal in @($env:NAI_WASM_CLANG, $env:NAI_LLVM_CLANG)) {
        if (-not [string]::IsNullOrWhiteSpace($envVal)) {
            $candidates.Add($envVal)
        }
    }
    if (-not [string]::IsNullOrWhiteSpace($env:NAI_LLVM_BIN)) {
        $candidates.Add((Join-Path $env:NAI_LLVM_BIN "clang.exe"))
    }
    foreach ($c in $candidates) {
        if (Test-Path -LiteralPath $c -PathType Leaf) {
            return (Resolve-Path -LiteralPath $c).Path
        }
    }

    foreach ($root in $SearchRoots) {
        $tcDir = Join-Path $root "toolchain"
        if (Test-Path -LiteralPath $tcDir -PathType Container) {
            $llvmMatches = @(
                Get-ChildItem -LiteralPath $tcDir -Directory -Filter "llvm-22*" -ErrorAction SilentlyContinue |
                Sort-Object Name -Descending
            )
            foreach ($m in $llvmMatches) {
                $exe = Join-Path $m.FullName "bin\clang.exe"
                if (Test-Path -LiteralPath $exe -PathType Leaf) {
                    return $exe
                }
            }
        }
    }

    $cmd = Get-Command "clang.exe" -ErrorAction SilentlyContinue
    if ($cmd -and $cmd.Source) {
        return $cmd.Source
    }
    throw "Unable to locate LLVM 22 clang.exe (pass -ClangPath or set NAI_LLVM_BIN)."
}

function Resolve-KaguraOptTool {
    param([string]$ExplicitPath, [string[]]$SearchRoots)
    $candidates = [System.Collections.Generic.List[string]]::new()
    if (-not [string]::IsNullOrWhiteSpace($ExplicitPath)) {
        $candidates.Add($ExplicitPath)
    }
    if (-not [string]::IsNullOrWhiteSpace($env:NAI_KAGURA_OPT)) {
        $candidates.Add($env:NAI_KAGURA_OPT)
    }
    foreach ($c in $candidates) {
        if (Test-Path -LiteralPath $c -PathType Leaf) {
            return (Resolve-Path -LiteralPath $c).Path
        }
    }

    foreach ($root in $SearchRoots) {
        foreach ($rel in @(
            "kagura\build-win-llvm22\bin\kagura-opt.exe",
            "build-win-llvm22\bin\kagura-opt.exe"
        )) {
            $exe = Join-Path $root $rel
            if (Test-Path -LiteralPath $exe -PathType Leaf) {
                return $exe
            }
        }
    }

    $cmd = Get-Command "kagura-opt.exe" -ErrorAction SilentlyContinue
    if ($cmd -and $cmd.Source) {
        return $cmd.Source
    }
    throw "Unable to locate kagura-opt.exe (pass -KaguraOptPath or set NAI_KAGURA_OPT)."
}

function Invoke-StepChecked {
    param(
        [Parameter(Mandatory)][string]$Executable,
        [Parameter(Mandatory)][string[]]$Arguments,
        [Parameter(Mandatory)][string]$StepLabel
    )
    $output = & $Executable @Arguments 2>&1
    if ($LASTEXITCODE -ne 0) {
        $joined = ($output | Out-String).Trim()
        throw "[$StepLabel] failed (exit $LASTEXITCODE):`n$joined"
    }
    return ($output | Out-String).Trim()
}

function Build-KaguraMatryoshkaWasm {
    param(
        [Parameter(Mandatory)][string]$SourceFile,
        [Parameter(Mandatory)][string]$DestinationWasm,
        [Parameter(Mandatory)][string]$ClangExe,
        [Parameter(Mandatory)][string]$KaguraExe,
        [string]$CompId = "nai.ui.wasm.math",
        [string]$Seed = "",
        [string]$BuildTag = "",
        [string[]]$Exports = @(),
        [string[]]$ClangFlags = @(),
        [bool]$Strip = $false,
        [bool]$PreserveIr = $false
    )

    if (-not (Test-Path -LiteralPath $SourceFile -PathType Leaf)) {
        throw "Input source file does not exist: $SourceFile"
    }
    $resolvedSrc = (Resolve-Path -LiteralPath $SourceFile).Path
    $outParent = Split-Path -Parent ([System.IO.Path]::GetFullPath($DestinationWasm))
    if (-not [string]::IsNullOrWhiteSpace($outParent)) {
        New-Item -ItemType Directory -Force -Path $outParent | Out-Null
    }
    $resolvedOut = [System.IO.Path]::GetFullPath($DestinationWasm)

    $workDir = Join-Path ([System.IO.Path]::GetTempPath()) ("nai-kagura-wasm-" + [System.Guid]::NewGuid().ToString("N"))
    New-Item -ItemType Directory -Force -Path $workDir | Out-Null

    try {
        $ext = [System.IO.Path]::GetExtension($resolvedSrc).ToLowerInvariant()
        $rawIr = Join-Path $workDir "stage1_input.ll"
        $obfIr = Join-Path $workDir "stage2_matryoshka.ll"

        if ($ext -eq ".ll" -or $ext -eq ".bc") {
            Copy-Item -LiteralPath $resolvedSrc -Destination $rawIr -Force
        } else {
            $emitArgs = @(
                "--target=wasm32-unknown-unknown",
                "-O1",
                "-Xclang", "-disable-llvm-passes",
                "-fno-builtin",
                "-S",
                "-emit-llvm"
            ) + $ClangFlags + @($resolvedSrc, "-o", $rawIr)
            Invoke-StepChecked -Executable $ClangExe -Arguments $emitArgs -StepLabel "clang emit-llvm (wasm32)" | Out-Null
        }

        $optArgs = @(
            "-S",
            "-mtriple=wasm32-unknown-unknown",
            "-kagura-spaghetti-vm",
            "-kagura-spaghetti-all",
            "-kagura-fla",
            "-kagura-bcf",
            "-kagura-sub",
            "-kagura-moka"
        )
        if (-not [string]::IsNullOrWhiteSpace($CompId)) {
            $optArgs += "-kagura-component-id=$CompId"
        }
        if (-not [string]::IsNullOrWhiteSpace($Seed)) {
            $optArgs += "-kagura-customer-seed=$Seed"
        }
        if (-not [string]::IsNullOrWhiteSpace($BuildTag)) {
            $optArgs += "-kagura-build-id=$BuildTag"
        }
        $optArgs += @($rawIr, "-o", $obfIr)

        Invoke-StepChecked -Executable $KaguraExe -Arguments $optArgs -StepLabel "kagura-opt matryoshka wasm32" | Out-Null

        $linkArgs = @(
            "--target=wasm32-unknown-unknown",
            "-O2",
            "-nostdlib",
            "-Wl,--no-entry"
        )
        if ($Exports.Count -gt 0) {
            foreach ($sym in $Exports) {
                $trimmedSym = $sym.Trim()
                if ($trimmedSym) {
                    $linkArgs += "-Wl,--export=$trimmedSym"
                }
            }
        } else {
            $linkArgs += "-Wl,--export-all"
        }
        if ($Strip) {
            $linkArgs += "-Wl,--strip-all"
        }
        $linkArgs += @($obfIr, "-o", $resolvedOut)

        Invoke-StepChecked -Executable $ClangExe -Arguments $linkArgs -StepLabel "clang wasm-ld link" | Out-Null

        $obfIrText = Get-Content -LiteralPath $obfIr -Raw
        $hasSpaghettiVm = $obfIrText -match '@__nai_spaghetti_interp_'

        if ($PreserveIr) {
            Copy-Item -LiteralPath $obfIr -Destination ($resolvedOut + ".obf.ll") -Force
        }

        $wasmBytes = [System.IO.File]::ReadAllBytes($resolvedOut)
        $sha256 = [System.BitConverter]::ToString(
            [System.Security.Cryptography.SHA256]::HashData($wasmBytes)
        ).Replace("-", "").ToLowerInvariant()

        return [pscustomobject]@{
            ok                = $true
            input             = $resolvedSrc
            output            = $resolvedOut
            sizeBytes         = $wasmBytes.Length
            sha256            = $sha256
            spaghettiVmActive = [bool]$hasSpaghettiVm
            clang             = $ClangExe
            kaguraOpt         = $KaguraExe
        }
    } finally {
        if (Test-Path -LiteralPath $workDir) {
            Remove-Item -LiteralPath $workDir -Recurse -Force -ErrorAction SilentlyContinue
        }
    }
}

$searchDirs = @(Get-LocalDriveCandidateDirs -AnchorDir $PSScriptRoot)
$clangResolved = Resolve-ClangWasmTool -ExplicitPath $ClangPath -SearchRoots $searchDirs
$kaguraResolved = Resolve-KaguraOptTool -ExplicitPath $KaguraOptPath -SearchRoots $searchDirs

if ($SelfTest) {
    $testDir = Join-Path ([System.IO.Path]::GetTempPath()) ("nai-kagura-wasm-selftest-" + [System.Guid]::NewGuid().ToString("N"))
    New-Item -ItemType Directory -Force -Path $testDir | Out-Null
    try {
        $cSource = @'
#include <stdint.h>

static const char kProtectedSalt[] = "NAI_WASM_LAYOUT_GUARD_TOKEN_88312";

typedef int32_t (*mix_fn)(int32_t, int32_t);

__attribute__((noinline))
static int32_t step_rot(int32_t x, int32_t k) {
    uint32_t ux = (uint32_t)x;
    uint32_t s = ((uint32_t)k & 15U) + 1U;
    return (int32_t)(((ux << s) | (ux >> (32U - s))) ^ 0x9E3779B9U);
}

__attribute__((noinline))
static int32_t step_affine(int32_t x, int32_t k) {
    return (int32_t)((uint32_t)x * 0x85EBCA6BU + ((uint32_t)k ^ 0xC2B2AE35U));
}

__attribute__((noinline))
static uint32_t salt_digest(void) {
    uint32_t h = 2166136261U;
    for (unsigned i = 0; kProtectedSalt[i] != '\0'; ++i) {
        h ^= (uint8_t)kProtectedSalt[i];
        h *= 16777619U;
    }
    return h;
}

__attribute__((visibility("default")))
int32_t clamp_dock_coord(int32_t pos, int32_t min_bound, int32_t max_bound, int32_t pad) {
    int32_t lo = min_bound + pad;
    int32_t hi = max_bound - pad;
    if (hi < lo) {
        return lo;
    }
    if (pos < lo) {
        return lo;
    }
    if (pos > hi) {
        return hi;
    }
    return pos;
}

__attribute__((visibility("default")))
uint32_t mix_layout_signature(uint32_t seed, uint32_t rounds) {
    int32_t acc = (int32_t)(seed ^ salt_digest());
    for (uint32_t i = 0; i < rounds; ++i) {
        mix_fn fn = ((i & 1U) == 0U) ? step_rot : step_affine;
        acc = fn(acc, (int32_t)i);
    }
    return (uint32_t)acc;
}
'@
        $srcPath = Join-Path $testDir "math_kernel.c"
        $baseWasm = Join-Path $testDir "baseline.wasm"
        $obfWasm = Join-Path $testDir "matryoshka.wasm"
        $runnerMjs = Join-Path $testDir "verify_wasm.mjs"

        Set-Content -LiteralPath $srcPath -Value $cSource -Encoding UTF8

        Invoke-StepChecked -Executable $clangResolved -StepLabel "baseline wasm compile" -Arguments @(
            "--target=wasm32-unknown-unknown",
            "-O2",
            "-nostdlib",
            "-Wl,--no-entry",
            "-Wl,--export=clamp_dock_coord",
            "-Wl,--export=mix_layout_signature",
            $srcPath,
            "-o",
            $baseWasm
        ) | Out-Null

        $built = Build-KaguraMatryoshkaWasm `
            -SourceFile $srcPath `
            -DestinationWasm $obfWasm `
            -ClangExe $clangResolved `
            -KaguraExe $kaguraResolved `
            -CompId "nai.ui.wasm.selftest" `
            -Seed "selftest-seed-v1" `
            -Exports @("clamp_dock_coord", "mix_layout_signature") `
            -Strip $true

        if (-not $built.spaghettiVmActive) {
            throw "SpaghettiVM interpreter (@__nai_spaghetti_interp_) was not synthesized!"
        }

        $rawObfText = [System.Text.Encoding]::ASCII.GetString([System.IO.File]::ReadAllBytes($obfWasm))
        if ($rawObfText.Contains("NAI_WASM_LAYOUT_GUARD_TOKEN_88312")) {
            throw "Plaintext secret literal leaked into obfuscated .wasm!"
        }

        $nodeVerify = @'
import fs from "node:fs";
const [basePath, obfPath] = process.argv.slice(2);
const base = (await WebAssembly.instantiate(fs.readFileSync(basePath))).instance.exports;
const obf = (await WebAssembly.instantiate(fs.readFileSync(obfPath))).instance.exports;

const clampCases = [
  [-50, 0, 1920, 16],
  [960, 0, 1920, 16],
  [2400, 0, 1920, 16],
  [100, 500, 400, 20],
];
for (const [pos, minB, maxB, pad] of clampCases) {
  const b = base.clamp_dock_coord(pos, minB, maxB, pad) | 0;
  const o = obf.clamp_dock_coord(pos, minB, maxB, pad) | 0;
  if (b !== o) throw new Error(`clamp mismatch: ${b} !== ${o}`);
}

for (const [seed, rounds] of [[42, 19], [1337, 48], [0xDEADBEEF >>> 0, 33]]) {
  const b = base.mix_layout_signature(seed, rounds) >>> 0;
  const o = obf.mix_layout_signature(seed, rounds) >>> 0;
  if (b !== o) throw new Error(`mix mismatch: ${b.toString(16)} !== ${o.toString(16)}`);
}
console.log("SELFTEST_PARITY_OK");
'@
        Set-Content -LiteralPath $runnerMjs -Value $nodeVerify -Encoding UTF8
        $parityOut = Invoke-StepChecked -Executable "node" -Arguments @($runnerMjs, $baseWasm, $obfWasm) -StepLabel "Node WebAssembly parity"
        if ($parityOut -notmatch "SELFTEST_PARITY_OK") {
            throw "Unexpected self-test output: $parityOut"
        }

        Write-Output ($built | ConvertTo-Json -Depth 4)
        exit 0
    } finally {
        if (Test-Path -LiteralPath $testDir) {
            Remove-Item -LiteralPath $testDir -Recurse -Force -ErrorAction SilentlyContinue
        }
    }
}

if ([string]::IsNullOrWhiteSpace($InputSource) -or [string]::IsNullOrWhiteSpace($OutputWasm)) {
    throw "Specify -InputSource <file.c|file.ll> and -OutputWasm <out.wasm>, or pass -SelfTest."
}

$result = Build-KaguraMatryoshkaWasm `
    -SourceFile $InputSource `
    -DestinationWasm $OutputWasm `
    -ClangExe $clangResolved `
    -KaguraExe $kaguraResolved `
    -CompId $ComponentId `
    -Seed $CustomerSeed `
    -BuildTag $BuildId `
    -Exports $ExportSymbols `
    -ClangFlags $ExtraClangArgs `
    -Strip ([bool]$StripSymbols) `
    -PreserveIr ([bool]$KeepIntermediates)

Write-Output ($result | ConvertTo-Json -Depth 4)
