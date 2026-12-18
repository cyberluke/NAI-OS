param([string]$FilesRoot = (Join-Path $PSScriptRoot '..\..\Files'), [switch]$IncludeUntranslated)
$ErrorActionPreference = 'Stop'
$basePath = Join-Path $FilesRoot 'src\Files.App\Strings'
[xml]$english = Get-Content -LiteralPath (Join-Path $basePath 'en-US\Resources.resw') -Raw
$names = @($english.root.data | ForEach-Object { $_.name })
foreach ($language in @('cs-CZ', 'sk-SK', 'vi')) {
    [xml]$resource = Get-Content -LiteralPath (Join-Path $basePath "$language\Resources.resw") -Raw
    $entries = @{}
    foreach ($entry in $resource.root.data) { $entries[$entry.name] = [string]$entry.value }
    $missing = @($names | Where-Object { -not $entries.ContainsKey($_) -or [string]::IsNullOrWhiteSpace($entries[$_]) })
    [pscustomobject]@{
        language = $language
        englishCount = $names.Count
        localizedCount = $entries.Count
        missing = $missing
    } | ConvertTo-Json -Depth 5 -Compress
    if ($IncludeUntranslated) {
        foreach ($entry in $english.root.data) {
            if ($entries[$entry.name] -ceq [string]$entry.value) {
                [pscustomobject]@{ language=$language; key=$entry.name; english=[string]$entry.value } | ConvertTo-Json -Compress
            }
        }
    }
}
