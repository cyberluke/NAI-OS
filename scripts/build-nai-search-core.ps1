[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent (Split-Path -Parent $PSCommandPath)
$workspaceParent = Split-Path -Parent $root
$remap = @(
  "--remap-path-prefix=$env:USERPROFILE=<build>",
  "--remap-path-prefix=$workspaceParent=<build>"
)
$previous = $env:RUSTFLAGS
Push-Location $root
try {
  $env:RUSTFLAGS = (@($previous) + $remap | Where-Object { $_ }) -join ' '
  cargo build -p nai-search-core --release
  $target = Join-Path $root 'target\x86_64-pc-windows-msvc\release'
  if (-not (Test-Path -LiteralPath (Join-Path $target 'nai_search_core.dll'))) {
    $target = Join-Path $root 'target\release'
  }
  $dll = Join-Path $target 'nai_search_core.dll'
  if (-not (Test-Path -LiteralPath $dll)) { throw "nai_search_core.dll not found under $target" }
  $lib = @('nai_search_core.dll.lib','nai_search_core.lib') |
    ForEach-Object { Join-Path $target $_ } |
    Where-Object { Test-Path -LiteralPath $_ } |
    Select-Object -First 1
  $destination = Join-Path $root 'libs\nai-search-core\artifacts\x64'
  New-Item -ItemType Directory -Force -Path $destination | Out-Null
  Copy-Item -LiteralPath $dll -Destination (Join-Path $destination 'nai_search_core.dll') -Force
  if ($lib) { Copy-Item -LiteralPath $lib -Destination (Join-Path $destination 'nai_search_core.lib') -Force }
  Write-Host "Published clean nai_search_core.dll to $destination"
}
finally {
  $env:RUSTFLAGS = $previous
  Pop-Location
}