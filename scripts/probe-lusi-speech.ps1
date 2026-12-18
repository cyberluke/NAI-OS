# Live LUSI TTS probe: discovery -> /v1/health -> /v1/models -> /v1/audio/speech.
# Reads the gateway token from the discovery record in-process; never prints it.
# Read-only against LUSI (synthesis only); never starts, stops or repairs LUSI.
[CmdletBinding()]
param(
    [string]$DiscoveryPath = (Join-Path $env:LOCALAPPDATA 'LUSI\ModelsGateway\models.json'),
    [string]$Text = 'NAI OS narration check. This audio was synthesized by the local LUSI gateway.',
    [string]$Model = '',
    [string]$Voice = '',
    [string]$Language = 'en',
    [string]$OutFile = (Join-Path $env:TEMP 'nai-lusi-speech-probe.wav'),
    [switch]$InspectOnly
)

$ErrorActionPreference = 'Stop'

if (-not (Test-Path -LiteralPath $DiscoveryPath)) {
    throw "LUSI discovery record not found: $DiscoveryPath"
}
$discovery = Get-Content -LiteralPath $DiscoveryPath -Raw | ConvertFrom-Json
if (-not $discovery.port) {
    throw 'LUSI discovery record has no port.'
}
$base = "http://127.0.0.1:$($discovery.port)"
$headers = @{}
if ($discovery.token) {
    $headers['Authorization'] = "Bearer $($discovery.token)"
}

Write-Output "lusi.base=$base tokenPresent=$([bool]$discovery.token) state=$($discovery.state) version=$($discovery.version)"

$health = Invoke-RestMethod -Uri "$base/v1/health" -Headers $headers -TimeoutSec 15
Write-Output "health.ok=$($health.ok) product=$($health.product) version=$($health.version)"

$models = Invoke-RestMethod -Uri "$base/v1/models" -Headers $headers -TimeoutSec 30
$tts = $models.capabilities.tts
Write-Output "models.tts.model=$($tts.model) available=$($tts.available) backend=$($tts.backend) device=$($tts.device) detail=$($tts.detail)"
Write-Output "models.voiceModels.normal.voice=$($models.voiceModels.normal.voice)"

$voiceCatalog = $null
try {
    $voiceCatalog = Invoke-RestMethod -Uri "$base/v1/audio/voices" -Headers $headers -TimeoutSec 30
} catch {
    Write-Output "voices.probe.error=$($_.Exception.Message)"
}
if ($null -ne $voiceCatalog) {
    Write-Output "voices.keys=$(($voiceCatalog.PSObject.Properties.Name) -join ',')"
    if ($voiceCatalog.default) { Write-Output "voices.default=$($voiceCatalog.default)" }
    if ($voiceCatalog.voices) {
        $ids = @($voiceCatalog.voices | ForEach-Object {
            if ($_.id) { [string]$_.id } elseif ($_.voice) { [string]$_.voice } elseif ($_.name) { [string]$_.name }
        } | Where-Object { $_ })
        $firstIds = ($ids | Select-Object -First 8) -join ','
        Write-Output "voices.count=$($ids.Count) first=$firstIds"
    }
    if ($voiceCatalog.normal) {
        Write-Output "voices.normal.model=$($voiceCatalog.normal.model) voice=$($voiceCatalog.normal.voice)"
    }
}

if ($InspectOnly) {
    exit 0
}

# Resolve from live LUSI data (never a hardcoded identity); explicit args win.
if (-not $Model) {
    $Model = [string]$tts.model
}
if (-not $Model -and $models.capabilities.speech.defaults.tts) {
    $Model = [string]$models.capabilities.speech.defaults.tts
}
if (-not $Voice) {
    $Voice = [string]$models.voiceModels.normal.voice
}
if (-not $Voice -and $voiceCatalog -and $voiceCatalog.normal) {
    $Voice = [string]$voiceCatalog.normal.voice
}
if (-not $Voice -and $voiceCatalog) {
    if ($voiceCatalog.default) {
        $Voice = [string]$voiceCatalog.default
    } elseif ($voiceCatalog.voices) {
        $first = $voiceCatalog.voices | Select-Object -First 1
        if ($first.id) { $Voice = [string]$first.id } elseif ($first.voice) { $Voice = [string]$first.voice }
    }
}

$body = [ordered]@{
    input           = $Text
    model           = $Model
    voice           = $Voice
    response_format = 'wav'
}
if ($Language) { $body['language'] = $Language }

Write-Output "request.model=$($body.model) request.voice=$($body.voice) request.language=$($body.language) request.chars=$($Text.Length)"

$started = Get-Date
$response = Invoke-WebRequest -Uri "$base/v1/audio/speech" -Method Post -Headers $headers `
    -ContentType 'application/json' -Body ($body | ConvertTo-Json -Compress) `
    -OutFile $OutFile -PassThru -SkipHttpErrorCheck -TimeoutSec 300
$elapsed = [int]((Get-Date) - $started).TotalMilliseconds

$status = [int]$response.StatusCode
$contentType = [string]$response.Headers['Content-Type']
Write-Output "response.status=$status content.type=$contentType elapsed.ms=$elapsed"

if ($status -lt 200 -or $status -ge 300) {
    $errorText = ''
    if (Test-Path -LiteralPath $OutFile) {
        $errorText = Get-Content -LiteralPath $OutFile -Raw -ErrorAction SilentlyContinue
    }
    Write-Output "response.error=$($errorText.Substring(0, [Math]::Min(300, $errorText.Length)))"
    exit 1
}

$bytes = [System.IO.File]::ReadAllBytes($OutFile)
$riff = ($bytes.Length -ge 12 -and
    [System.Text.Encoding]::ASCII.GetString($bytes, 0, 4) -eq 'RIFF' -and
    [System.Text.Encoding]::ASCII.GetString($bytes, 8, 4) -eq 'WAVE')

Write-Output "audio.file=$OutFile bytes=$($bytes.Length) riffWave=$riff"
foreach ($header in @('X-LUSI-TTS-Model', 'X-LUSI-TTS-Provider', 'X-LUSI-TTS-Voice', 'X-LUSI-TTS-Language', 'X-LUSI-TTS-Duration', 'X-LUSI-TTS-Latency-Ms', 'X-LUSI-TTS-Format', 'X-LUSI-TTS-Path')) {
    $value = [string]$response.Headers[$header]
    if ($value) { Write-Output "header.$header=$value" }
}

if (-not $riff) {
    Write-Output 'response.error=NOT_A_WAV'
    exit 1
}
exit 0
