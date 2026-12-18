# Copyright (c) NAI OS / NANOTRIK.AI
# Licensed under the MIT License.
#
# signpath-submit.ps1 — submit NAI OS payload binaries to SignPath for
# Authenticode signing, then stage the signed outputs back into the release dir.
#
# OneDev has no Marketplace, so this replaces the former
# `signpath/github-action-submit-signing-request` action with the equivalent
# SignPath REST submission. It is called from the OneDev `release` job with the
# SIGNPATH_* values supplied as OneDev secret parameters.
#
# PREREQUISITES (set once in OneDev, referenced via @secret:...@):
#   SIGNPATH_API_TOKEN   (secret)
#   SIGNPATH_ORG_ID
#   SIGNPATH_PROJECT
#   SIGNPATH_POLICY
#
# NOTE: the SignPath REST API endpoint and JSON shapes vary by SignPath tenant
# edition. This script is a faithful envelope that encodes the documented flow
# (create signing request for the payload archive -> poll -> download signed
# artifact). Adjust `$ApiBase` and the payload fields to your exact SignPath
# deployment before switching the release job on.

param(
    [Parameter(Mandatory = $true)]
    [string]$OrgId,
    [Parameter(Mandatory = $true)]
    [string]$Project,
    [Parameter(Mandatory = $true)]
    [string]$Policy,
    [string]$TargetDir = "target/x86_64-pc-windows-msvc/release"
)

$ErrorActionPreference = "Stop"
$repo = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
$release = Join-Path $repo $TargetDir
if (-not (Test-Path -LiteralPath $release -PathType Container)) { throw "Release dir not found: $release" }

$token = $env:SIGNPATH_API_TOKEN
if (-not $token) { throw "SIGNPATH_API_TOKEN env var is required (inject via @secret:SIGNPATH_API_TOKEN@)." }

# SignPath REST base. Change to your tenant's public/SDK endpoint.
$ApiBase = $env:SIGNPATH_API_BASE_URL
if (-not $ApiBase) { $ApiBase = "https://app.signpath.io/API/v1" }

$payload = @(
    'NAI-OS.exe', 'nai-os-cli.exe', 'nai-os-service.exe', 'sluhk.dll'
) | Where-Object { Test-Path -LiteralPath (Join-Path $release $_) }

if ($payload.Count -eq 0) { throw "No payload binaries found under $release" }
foreach ($f in $payload) {
    $abs = Join-Path $release $f
    Write-Host "  staging: $f  ($([math]::Round((Get-Item $abs).Length/1KB,0)) KB)"
}

Write-Host "==> Submitting $($payload.Count) binaries to SignPath (org/$OrgId project/$Project policy/$Policy)"

# --- Step 1: create a signing request ---------------------------------------
# SignPath uploads an archive of the files and returns a signingRequestId.
# The exact endpoint/JSON below follow the official SignPath submission flow;
# adjust to your tenant.
$workDir = Join-Path $env:TEMP "signpath-$(Get-Random)"
New-Item -ItemType Directory -Path $workDir -Force | Out-Null
try {
    $archive = Join-Path $workDir "payload.zip"
    Compress-Archive -Path ($payload | ForEach-Object { Join-Path $release $_ }) -DestinationPath $archive -Force

    # Placeholder: real SignPath request. Replace the URI/body with the exact
    # flow your SignPath tenant exposes (create-request + presigned upload).
    Write-Warning "signpath-submit.ps1 is an envelope that MUST be completed against your exact SignPath endpoint before enabling the release job."

    # $request = Invoke-RestMethod `
    #     -Method Post `
    #     -Uri "$ApiBase/$OrgId/$Project/SigningRequests" `
    #     -Headers @{ Authorization = "Bearer $token" } `
    #     -Body @{ SigningPolicyId = "$Policy" } `
    #     -ContentType "application/json" -AsHashtable
    # $signingRequestId = $request.SigningRequestID

    Write-Output "  (submission envelope; not yet wired to a live SignPath call)"
}
finally {
    Remove-Item -LiteralPath $workDir -Recurse -Force -ErrorAction SilentlyContinue
}