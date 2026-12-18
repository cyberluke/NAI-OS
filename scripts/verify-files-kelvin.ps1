# Live loopback acceptance. Never prints/persists secrets or edits Kelvin's store.
# RevokeStale is consequential and is restricted to the caller-authorized nai-files identity.
[CmdletBinding()]
param(
    [ValidateSet('RevokeStale','Probe','DirectExamples','NativeRetrieval')][string]$Mode = 'Probe',
    [string]$EvidencePath
)
$ErrorActionPreference = 'Stop'
if ($EvidencePath -and ((Test-Path -LiteralPath $EvidencePath) -or -not (Test-Path -LiteralPath (Split-Path -Parent $EvidencePath)))) {
    throw 'Evidence must be a new file in an existing caller-selected directory.'
}
$observedAt = [DateTimeOffset]::UtcNow.ToString('o')
$appId = 'nai-files'
$profileId = 'app-nai-files'
$base = 'http://127.0.0.1:8477'
$controlPath = Join-Path $env:LOCALAPPDATA 'KelvinAIWorkstation\State\control.token'
$control = (Get-Content -LiteralPath $controlPath -Raw).Trim()
if (-not $control -or $control.Length -gt 4096) { throw 'Kelvin control credential is unavailable or malformed.' }
$handler = [Net.Http.HttpClientHandler]::new()
$handler.UseProxy = $false; $handler.UseCookies = $false; $handler.AllowAutoRedirect = $false
$http = [Net.Http.HttpClient]::new($handler); $http.Timeout = [TimeSpan]::FromSeconds(90)
$required = @('embeddings','rerank','chat')
$pairBody = @{ app_id = $appId; app_name = 'NAI Files'; kind = 'desktop'; capabilities = $required }
function Call-Kelvin([string]$method, [string]$route, $payload = $null, [string]$credential = '') {
    if ($route -notmatch '^/(healthz|v1/[a-zA-Z0-9/_-]+)$') { throw 'Invalid acceptance route.' }
    $request = [Net.Http.HttpRequestMessage]::new([Net.Http.HttpMethod]::new($method), $base + $route)
    $response = $null; $stream = $null; $buffer = [IO.MemoryStream]::new()
    try {
        if ($credential) {
            $request.Headers.Authorization = [Net.Http.Headers.AuthenticationHeaderValue]::new('Bearer', $credential)
            $request.Headers.Add('X-Kelvin-Client-Id', $appId)
        }
        if ($null -ne $payload) { $request.Content = [Net.Http.StringContent]::new(($payload | ConvertTo-Json -Depth 12 -Compress), [Text.Encoding]::UTF8, 'application/json') }
        $clock = [Diagnostics.Stopwatch]::StartNew()
        $response = $http.SendAsync($request,[Net.Http.HttpCompletionOption]::ResponseHeadersRead).GetAwaiter().GetResult()
        $stream = $response.Content.ReadAsStreamAsync().GetAwaiter().GetResult()
        $chunk = [byte[]]::new(8192)
        $deadline = [Threading.CancellationTokenSource]::new([TimeSpan]::FromSeconds(90))
        try {
            while (($read = $stream.ReadAsync($chunk,0,$chunk.Length,$deadline.Token).GetAwaiter().GetResult()) -gt 0) {
                if ($buffer.Length + $read -gt 2MB) { throw 'Response exceeded acceptance budget.' }
                $buffer.Write($chunk,0,$read)
            }
        } finally { $deadline.Dispose() }
        $text = [Text.Encoding]::UTF8.GetString($buffer.ToArray())
        $json = if ($text.Trim()) { try { $text | ConvertFrom-Json -Depth 32 } catch { $null } } else { $null }
        $diagnostic = $null
        if ([int]$response.StatusCode -ge 400 -and $null -eq $json) {
            # Developer exception pages can include Authorization headers. Never
            # export them; retain only a bounded exception-type/message first line.
            $firstLine = @($text -split '[\r\n]+' | Where-Object { $_.Length -gt 0 })
            if ($firstLine.Count -gt 0 -and $firstLine[0] -match '^[A-Za-z_][A-Za-z0-9_.+`]*Exception:') {
                $diagnostic = $firstLine[0]
                foreach ($sensitive in @($credential,$control)) { if ($sensitive) { $diagnostic = $diagnostic.Replace($sensitive,'[REDACTED]') } }
                $diagnostic = $diagnostic.Substring(0,[Math]::Min(400,$diagnostic.Length))
            }
        }
        return [pscustomobject]@{ Status = [int]$response.StatusCode; Json = $json; Diagnostic=$diagnostic; Ms = [Math]::Round($clock.Elapsed.TotalMilliseconds,1) }
    } catch {
        return [pscustomobject]@{ Status=0; Json=[pscustomobject]@{error="Transport failure on $route ($($_.Exception.GetType().Name))"}; Ms=$null }
    } finally { if ($stream) { $stream.Dispose() }; if ($response) { $response.Dispose() }; $request.Dispose(); $buffer.Dispose() }
}
function Public-Error($result) {
    if ($result.Json.error -is [string]) { return $result.Json.error.Substring(0,[Math]::Min(500,$result.Json.error.Length)) }
    if ($result.Json.error.message -is [string]) { return $result.Json.error.message.Substring(0,[Math]::Min(500,$result.Json.error.message.Length)) }
    if ($result.Diagnostic) { return $result.Diagnostic }
    return "HTTP $($result.Status)"
}
try {
    $health = Call-Kelvin GET '/healthz'
    if ($health.Status -ne 200 -or $health.Json.status -ne 'ok') { throw 'Kelvin is not ready; no pairing was modified.' }
    $list = Call-Kelvin GET '/v1/pairing' $null $control
    if ($list.Status -ne 200) { throw "Cannot inspect pairing metadata: $(Public-Error $list)" }
    $entry = @($list.Json.apps | Where-Object appId -eq $appId)
    if ($entry.Count -gt 1) { throw 'Ambiguous Files identity; no changes permitted.' }
    if ($Mode -eq 'RevokeStale') {
        if ($entry.Count -eq 0) { 'PAIRING_ALREADY_ABSENT: native Files can pair fresh'; return }
        if ($entry[0].kind -ne 'desktop' -or $entry[0].appName -ne 'NAI Files') { throw 'Existing identity differs; refusing revocation.' }
        $missing = @($required | Where-Object { $_ -notin $entry[0].capabilities })
        if ($missing.Count -eq 0) { 'PAIRING_ALREADY_HAS_REQUIRED_CAPABILITIES: preserved'; return }
        "STALE_FILES_CAPABILITIES=$($entry[0].capabilities -join ',')"
        $revoked = Call-Kelvin DELETE '/v1/pairing/nai-files' $null $control
        if ($revoked.Status -ne 200) { throw "Files revocation failed: $(Public-Error $revoked)" }
        'REVOKED_ONLY_NAI_FILES: perform fresh pairing through the corrected native Files client'
        return
    }
    if ($entry.Count -ne 1) { throw 'No existing native Files pairing. This probe never creates one blindly.' }
    # Proof-of-possession readback of the existing entry, not blind registration.
    $pair = Call-Kelvin POST '/v1/pairing' $pairBody $control
    if ($pair.Status -ne 200 -or $pair.Json.app_id -ne $appId -or -not $pair.Json.re_paired) { throw 'Authorized Files pairing readback failed.' }
    if (@($required | Where-Object { $_ -notin $pair.Json.capabilities }).Count) { throw 'Native Files has not established all requested capabilities.' }
    $secret = [string]$pair.Json.client_secret
    if ($secret.Length -lt 16) { throw 'Invalid Files credential response.' }
    "PAIRING_CAPABILITIES=$($pair.Json.capabilities -join ','); secret=REDACTED"
    $verify = Call-Kelvin GET '/v1/pairing/verify' $null $secret
    if ($verify.Status -ne 200 -or $verify.Json.ok -ne $true -or $verify.Json.app_id -ne $appId) { throw "Own-credential verification failed: $(Public-Error $verify)" }
    'PASS own Files credential verification (both auth headers)'
    if ($Mode -eq 'DirectExamples') {
        # These are the literal handoff API examples, not an own-profile fallback
        # or evidence that app-nai-files indexing/search is ready.
        $embedding = Call-Kelvin POST '/v1/embeddings' @{ model='Qwen3-Embedding-0.6B-int4'; input=@('Synthetic bicycle repair receipt.') } $secret
        $ranking = Call-Kelvin POST '/v1/rerank' @{ model='Qwen3-Reranker-0.6B'; query='bicycle repair receipt'; documents=@('Synthetic bicycle brake repair receipt.','Synthetic garden watering notes.') } $secret
        @(
            [pscustomobject]@{Test='literal embeddings example';Status=$embedding.Status;Error=if($embedding.Status-ne200){Public-Error $embedding}else{$null};Device=$embedding.Json.device;ReportedModel=$embedding.Json.model},
            [pscustomobject]@{Test='literal rerank example';Status=$ranking.Status;Error=if($ranking.Status-ne200){Public-Error $ranking}else{$null};Device=$ranking.Json.device;ReportedModel=$ranking.Json.model}
        ) | ConvertTo-Json -Depth 3
        if($embedding.Status-ne200 -or $ranking.Status-ne200){throw 'Literal handoff retrieval examples failed; no model substitution was attempted.'}
        return
    }
    $catalog = Call-Kelvin GET '/v1/capabilities'
    $advertised = @($catalog.Json.capabilities | Where-Object { $_.id -in $required } | ForEach-Object { [pscustomobject]@{ Id=$_.id; Available=$_.available; Provider=$_.provider_id } })
    $advertised | ConvertTo-Json -Depth 3 -Compress
    $failures = [Collections.Generic.List[string]]::new()
    if ($Mode -eq 'NativeRetrieval') {
        $profile = Call-Kelvin POST '/v1/apps' @{app_id=$profileId;display_name='NAI Files'} $secret
        if ($profile.Status -ne 200 -or $profile.Json.profile.appId -ne $profileId) {
            throw "Own NPU profile is not ready: status=$($profile.Status) $(Public-Error $profile)"
        }
        "PASS native app profile registered/preserved: $profileId"
    }
    $emb = Call-Kelvin POST '/v1/embeddings' @{ model='Qwen3-Embedding-0.6B-int4'; app_id=$profileId; operation='query'; input=@('Find the synthetic bicycle repair receipt.','Synthetic garden watering notes.') } $secret
    if ($emb.Status -eq 200 -and @($emb.Json.data).Count -eq 2 -and @($emb.Json.data[0].embedding).Count -eq 1024 -and $emb.Json.device -eq 'NPU' -and $emb.Json.app_id -eq $profileId) {
        "PASS embeddings status=200 dimensions=1024 device=$($emb.Json.device) model=$($emb.Json.model) ms=$($emb.Ms)"
    } else { $message = "embeddings status=$($emb.Status): $(Public-Error $emb)"; $failures.Add($message); "FAIL $message" }
    $rerank = Call-Kelvin POST '/v1/rerank' @{ model='Qwen3-Reranker-0.6B'; app_id=$profileId; query='bicycle repair receipt'; documents=@(@{id='synthetic-receipt';text='Synthetic receipt for bicycle brake repair.'},@{id='synthetic-garden';text='Synthetic notes about watering tomato plants.'}); top_n=2 } $secret
    if ($rerank.Status -eq 200 -and @($rerank.Json.results).Count -eq 2 -and $rerank.Json.results[0].id -eq 'synthetic-receipt' -and $rerank.Json.device -eq 'NPU') {
        "PASS rerank status=200 relevant-document-first=true device=$($rerank.Json.device) reported-model=$($rerank.Json.model) ms=$($rerank.Ms)"
    } else { $message = "rerank status=$($rerank.Status): $(Public-Error $rerank)"; $failures.Add($message); "FAIL $message" }
    if ($Mode -ne 'NativeRetrieval') {
        $chat = Call-Kelvin POST '/v1/chat/completions' @{ model='qwen3'; stream=$false; temperature=0; max_tokens=64; chat_template_kwargs=@{enable_thinking=$false}; messages=@(@{role='user';content='Reply exactly: NAI_FILES_CONNECTION_OK /no_think'}) } $secret
        if ($chat.Status -eq 200 -and $chat.Json.choices[0].message.content -match 'NAI_FILES_CONNECTION_OK') {
            "PASS chat status=200 requested-model=qwen3 reported-model=$($chat.Json.model) expected-marker=true ms=$($chat.Ms)"
        } else { $message = "chat status=$($chat.Status): $(Public-Error $chat)"; $failures.Add($message); "FAIL $message" }
    }
    $dataset = 'nai-files-acceptance-' + [Guid]::NewGuid().ToString('N')
    $ids = @(($dataset + '-receipt'), ($dataset + '-garden'))
    $upsert = Call-Kelvin POST '/v1/index/upsert' @{ app_id=$profileId; dataset=$dataset; items=@(@{id=$ids[0];text='Synthetic receipt for bicycle brake repair.'},@{id=$ids[1];text='Synthetic notes about watering tomato plants.'}) } $secret
    try {
        if ($upsert.Status -ne 200) { $message="index/upsert status=$($upsert.Status): $(Public-Error $upsert)"; $failures.Add($message); "FAIL $message" }
        else { "PASS index/upsert app-profile=$profileId upserted=$($upsert.Json.upserted)" }
        $searchBody = @{ app_id=$profileId; dataset=$dataset; query='bicycle repair receipt'; limit=2; rerank=$true; rerank_top_n=2; filter=@{must=@(@{key='source_id';match=@{any=$ids}})} }
        $search = Call-Kelvin POST '/v1/search' $searchBody $secret
        if ($search.Status -eq 200 -and $search.Json.profile -eq $profileId -and $search.Json.results[0].id -eq $ids[0] -and $search.Json.device -eq 'NPU') {
            "PASS search owned-profile=true relevant-document-first=true device=$($search.Json.device) rerank-seconds=$($search.Json.rerank_seconds)"
        } else { $message="search status=$($search.Status): $(Public-Error $search)"; $failures.Add($message); "FAIL $message" }
    } finally {
        if ($upsert.Status -in @(0,200)) {
            # Never delete a whole dataset/profile or touch pre-existing IDs.
            $cleanup = Call-Kelvin POST '/v1/index/delete' @{ app_id=$profileId; dataset=$dataset; ids=$ids } $secret
            if ($cleanup.Status -ne 200) { $failures.Add('Acceptance-ID cleanup could not be confirmed'); 'FAIL exact-ID fixture cleanup' }
            else {
                $remaining = Call-Kelvin POST '/v1/search' @{ app_id=$profileId; dataset=$dataset; query='bicycle repair receipt'; limit=2; rerank=$false; filter=@{must=@(@{key='source_id';match=@{any=$ids}})} } $secret
                if ($remaining.Status -ne 200 -or @($remaining.Json.results).Count -ne 0 -or $remaining.Json.profile -ne $profileId) {
                    $failures.Add('Post-delete search did not prove removal of the exact acceptance IDs')
                    'FAIL post-delete exact-ID verification'
                } else { 'PASS exact-ID cleanup verified by empty scoped search; other index data preserved' }
            }
        }
    }
    "RESULT: failures=$($failures.Count); no model substitution or direct-service credential used"
    if ($EvidencePath) {
        # Only synthetic inference bodies and scoped fixture results; never the
        # pairing response, credentials, headers or another app's index data.
        $evidence = [ordered]@{
            observedAt=$observedAt; finishedAt=[DateTimeOffset]::UtcNow.ToString('o'); appId=$appId; profile=$profileId
            capabilities=$required; verifiedOwnCredential=($verify.Status-eq200); dataset=$dataset; syntheticIds=$ids
            embeddings=@{status=$emb.Status;body=$emb.Json}
            rerank=@{status=$rerank.Status;body=$rerank.Json}
            upsert=@{status=$upsert.Status;body=$upsert.Json}
            search=@{status=$search.Status;body=$search.Json}
            cleanup=@{status=$cleanup.Status;remainingSearchStatus=$remaining.Status;remainingResults=$remaining.Json.results}
            failures=@($failures); modelFallbackUsed=$false; directServiceCredentialUsed=$false
        }
        $evidence | ConvertTo-Json -Depth 20 | Set-Content -LiteralPath $EvidencePath -Encoding utf8
        "EVIDENCE=$EvidencePath"
    }
    if ($failures.Count) { throw 'Live acceptance found the failures listed above; HTTP 200 pairing alone is not retrieval proof.' }
} finally { $control=$null; $secret=$null; $http.Dispose(); $handler.Dispose() }
