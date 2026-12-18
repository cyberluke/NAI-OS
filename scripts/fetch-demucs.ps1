# Fetches a self-contained Demucs 4 source-separation runtime into the bundled
# static resources (src/static/demucs/). The runtime is a full offline Python
# 3.12 (embeddable) environment with PyTorch and the `demucs` package plus the
# pre-downloaded htdemucs model weights, so stem splitting (vocals/drums/bass/
# other) works with zero network access at runtime.
#
# Two torch variants:
#   -Variant Cpu  (default)  PyTorch CPU wheel: portable, works anywhere,
#                            htdemucs is slow on CPU (~4 s of audio per second).
#   -Variant Cuda            PyTorch cu130 wheel (NVIDIA GPU, ~30-60x faster on
#                            a discrete card; driver >= 570 recommended). The
#                            CUDA build also runs on CPU when no NVIDIA GPU or
#                            driver is present, so it is safe to ship either way.
#
# Layout:
#   src/static/demucs/python/            embeddable Python + site-packages
#   src/static/demucs/hf_home/           htdemucs weights (HuggingFace cache)
#   src/static/demucs/version.txt        demucs / torch / python versions
#
# Notes for demucs 4.1:
#   - htdemucs is loaded from the HuggingFace hub (`adefossez/HTDemucs`); the
#     weights are pre-downloaded into a bundled HF cache and resolved offline
#     via HF_HOME + HF_HUB_OFFLINE at runtime.
#   - its Windows metadata omits numpy, which its code imports unconditionally
#     (demucs/transformer.py); numpy is installed explicitly below.
#   - `pip` may pull `librosa` as a stray (nothing imports it); it is removed
#     to keep the bundle lean and `pip check` clean.
#
# The directory ships with the app through the Tauri `resources` map and is
# resolved at runtime from the resource dir; build-files-app.ps1 copies it into
# the Files checkout so the Pulse "Split" feature works in the packaged Files
# app as well.
#
# Run this whenever the bundled Demucs runtime needs refreshing:
#   pwsh ./scripts/fetch-demucs.ps1            # portable CPU runtime
#   pwsh ./scripts/fetch-demucs.ps1 -Variant Cuda   # NVIDIA GPU runtime
#
# Needs an internet connection once (python.org, PyPI, the PyTorch wheel index
# and huggingface.co). The script refuses to stage a demucs major version
# other than 4 ("latest Demucs 4" stays pinned).

[CmdletBinding()]
param(
    [ValidateSet("Cpu", "Cuda")]
    [string]$Variant = "Cpu",
    [string]$PythonVersion = "3.12.8",
    [string]$ExpectedMajor = "4"
)

$ErrorActionPreference = "Stop"

$targetDir = Join-Path $PSScriptRoot "..\src\static\demucs"
$pythonDir = Join-Path $targetDir "python"
$hfHome = Join-Path $targetDir "hf_home"
$stageDir = Join-Path $env:TEMP "nai-os-demucs-stage"
$torchIndex = if ($Variant -eq "Cuda") { "https://download.pytorch.org/whl/cu130" } else { "https://download.pytorch.org/whl/cpu" }

New-Item -ItemType Directory -Path $targetDir -Force | Out-Null
New-Item -ItemType Directory -Path $stageDir -Force | Out-Null

# ---- 1. embeddable Python -------------------------------------------------

$pythonZip = Join-Path $stageDir "python-$PythonVersion-embed-amd64.zip"
$pythonUrl = "https://www.python.org/ftp/python/$PythonVersion/python-$PythonVersion-embed-amd64.zip"
Write-Host "Downloading embeddable Python $PythonVersion ..."
& curl.exe -L -C - -o $pythonZip $pythonUrl --retry 5 --retry-delay 3 -sS
if ($LASTEXITCODE -ne 0) { throw "Python download failed (curl exit $LASTEXITCODE)." }

$extractDir = Join-Path $stageDir "python-extract"
if (Test-Path -LiteralPath $extractDir) { Remove-Item -LiteralPath $extractDir -Recurse -Force }
Expand-Archive -LiteralPath $pythonZip -DestinationPath $extractDir -Force

if (Test-Path -LiteralPath $pythonDir) { Remove-Item -LiteralPath $pythonDir -Recurse -Force }
Copy-Item -LiteralPath $extractDir -Destination $pythonDir -Recurse -Force

$python = Join-Path $pythonDir "python.exe"
if (-not (Test-Path -LiteralPath $python)) { throw "Embeddable Python archive is missing python.exe." }

# The embeddable layout disables site-packages by default ("#import site" in the
# ._pth file); demucs and its dependencies install into Lib\site-packages, so
# site handling must be on.
$pth = Get-ChildItem -LiteralPath $pythonDir -Filter "python*._pth" | Select-Object -First 1
if (-not $pth) { throw "Embeddable Python archive has no ._pth file." }
$pthContent = Get-Content -LiteralPath $pth.FullName
$pthContent = $pthContent | ForEach-Object { if ($_ -match "^#import site$") { "import site" } else { $_ } }
Set-Content -LiteralPath $pth.FullName -Value $pthContent -Encoding Ascii

# ---- 2. pip ---------------------------------------------------------------

$getPip = Join-Path $stageDir "get-pip.py"
Write-Host "Installing pip ..."
& curl.exe -L -o $getPip "https://bootstrap.pypa.io/get-pip.py" --retry 5 --retry-delay 3 -sS
if ($LASTEXITCODE -ne 0) { throw "get-pip.py download failed (curl exit $LASTEXITCODE)." }
& $python $getPip --no-warn-script-location --disable-pip-version-check --no-input
if ($LASTEXITCODE -ne 0) { throw "pip bootstrap failed (exit $LASTEXITCODE)." }

# ---- 3. PyTorch CPU + demucs ----------------------------------------------

Write-Host "Installing PyTorch ($Variant variant, $torchIndex) ..."
& $python -m pip install --no-warn-script-location --disable-pip-version-check --no-input --retries 5 --timeout 60 torch torchaudio --index-url $torchIndex
if ($LASTEXITCODE -ne 0) { throw "PyTorch install failed (exit $LASTEXITCODE)." }

Write-Host "Installing demucs (with explicit numpy: its Windows metadata omits it) ..."
& $python -m pip install --no-warn-script-location --disable-pip-version-check --no-input --retries 5 --timeout 60 demucs numpy
if ($LASTEXITCODE -ne 0) { throw "demucs install failed (exit $LASTEXITCODE)." }

# Nothing imports librosa in the separation path (demucs uses sphn/ffmpeg);
# drop the stray so the bundle stays lean and `pip check` is clean.
& $python -m pip uninstall -y librosa 2>&1 | Out-Null

# ---- 4. htdemucs model weights (offline at runtime via HF_HOME) ------------

Write-Host "Pre-downloading the htdemucs model (~80 MB) ..."
$env:HF_HOME = $hfHome
& $python -c "from demucs.pretrained import get_model; get_model('htdemucs')"
if ($LASTEXITCODE -ne 0) { throw "htdemucs model download failed (exit $LASTEXITCODE)." }

# Prove the staged cache is fully offline-capable: same load with the hub disabled.
$env:HF_HUB_OFFLINE = "1"
& $python -c "from demucs.pretrained import get_model; get_model('htdemucs')"
if ($LASTEXITCODE -ne 0) { throw "htdemucs offline cache verification failed (exit $LASTEXITCODE)." }
Remove-Item Env:HF_HUB_OFFLINE
Remove-Item Env:HF_HOME

$modelCache = Join-Path $hfHome "hub\models--adefossez--HTDemucs"
if (-not (Get-ChildItem -LiteralPath $modelCache -Recurse -Filter "*.safetensors" -ErrorAction SilentlyContinue)) {
    throw "htdemucs weights not found under $modelCache."
}

# ---- 5. verify ------------------------------------------------------------

$demucsVersion = & $python -c "import importlib.metadata as m; print(m.version('demucs'))"
if ($LASTEXITCODE -ne 0) { throw "demucs import failed in the staged runtime." }
$torchVersion = & $python -c "import torch; print(torch.__version__)"
if ($LASTEXITCODE -ne 0) { throw "torch import failed in the staged runtime." }

$device = "cpu"
if ($Variant -eq "Cuda") {
    $device = (& $python -c "import torch; print(torch.cuda.get_device_name(0) if torch.cuda.is_available() else 'cpu')")
    if ($LASTEXITCODE -ne 0 -or $device -eq "cpu") {
        Write-Warning "CUDA build staged, but no NVIDIA GPU/driver is visible on this machine; the runtime will fall back to CPU at use time."
    } else {
        Write-Host "CUDA device detected during fetch: $device"
    }
}

if ($demucsVersion -notmatch "^$ExpectedMajor\.") {
    Remove-Item -LiteralPath $targetDir -Recurse -Force
    throw "Expected Demucs $ExpectedMajor (latest of the $ExpectedMajor line), got: $demucsVersion."
}

# The CLI entry point (`python -m demucs`) must exist.
& $python -m demucs --help 2>&1 | Out-Null
if ($LASTEXITCODE -ne 0) { throw "demucs CLI failed its --help run (exit $LASTEXITCODE)." }

$versionText = @(
    "demucs=$demucsVersion",
    "torch=$torchVersion",
    "python=$PythonVersion",
    "model=htdemucs",
    "device=$device"
) -join "`n"
Set-Content -LiteralPath (Join-Path $targetDir "version.txt") -Value $versionText -Encoding Ascii

Remove-Item -LiteralPath $stageDir -Recurse -Force

$size = [math]::Round(((Get-ChildItem -LiteralPath $targetDir -Recurse -File | Measure-Object Length -Sum).Sum / 1MB), 1)
Write-Host "OK: bundled demucs $demucsVersion (torch $torchVersion, python $PythonVersion, $size MB total) -> $targetDir"