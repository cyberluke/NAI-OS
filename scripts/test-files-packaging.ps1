[CmdletBinding()]
param()
$ErrorActionPreference = 'Stop'
$scriptPath = Join-Path $PSScriptRoot 'build-files-app.ps1'
$parseErrors = $null; $tokens = $null
$ast = [System.Management.Automation.Language.Parser]::ParseFile($scriptPath, [ref]$tokens, [ref]$parseErrors)
if ($parseErrors.Count) { throw ($parseErrors | ForEach-Object Message | Join-String -Separator '; ') }
# Evaluate only the pure version helper, never the packaging script's body.
$function = $ast.Find({ param($node) $node -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -eq 'Get-NextPackageVersion' }, $true)
if (-not $function) { throw 'Version helper missing' }
. ([scriptblock]::Create($function.Extent.Text))
function Assert-Equal($actual, $expected) { if ($actual -ne $expected) { throw "Expected $expected, got $actual" }; "PASS package-version $actual" }
Assert-Equal (Get-NextPackageVersion ([version]'4.3.0.0') @()) '4.3.0.1'
Assert-Equal (Get-NextPackageVersion ([version]'4.3.0.0') @([version]'4.3.0.40000', [version]'4.3.0.65000')) '4.3.0.65001'
Assert-Equal (Get-NextPackageVersion ([version]'4.3.0.0') @([version]'4.3.0.65535')) '4.3.1.0'
Assert-Equal (Get-NextPackageVersion ([version]'4.4.0.0') @([version]'4.3.10.65535')) '4.4.0.1'
$rejected = $false
try { Get-NextPackageVersion ([version]'4.3.0.0') @([version]'4.4.0.0') | Out-Null } catch { $rejected = $true }
if (-not $rejected) { throw 'A source downgrade was accepted' }
'PASS package downgrade refused; no signing, registration or user-data changes performed'
