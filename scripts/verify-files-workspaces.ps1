# Native, PID/HWND-scoped acceptance for a new synthetic Files window.
# Never opens documents, requests image analysis or kills a process.
# PairWithKelvin is an explicit, separately authorized native pairing action.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$FixturePath,
    [Parameter(Mandatory)][string]$ExpectedVersion,
    [int]$OwnedProcessId,
    [long]$OwnedWindowHandle,
    [DateTimeOffset]$OwnedStartedAt,
    [string]$EvidencePng,
    [switch]$PairWithKelvin,
    [switch]$VerifyKelvinConnection,
    [switch]$PairingOnly,
    [switch]$SemanticAcceptance,
    [switch]$AllowOwnerSnapshots,
    [switch]$CloseOwnedWindow
)
$ErrorActionPreference = 'Stop'
if ([Threading.Thread]::CurrentThread.ApartmentState -ne 'STA') { throw 'Run with pwsh -STA.' }
$fixture = Get-Item -LiteralPath $FixturePath
$allowed = Join-Path ([IO.Path]::GetTempPath()) 'kilo'
if ($fixture -isnot [IO.DirectoryInfo] -or -not $fixture.FullName.StartsWith($allowed + '\', [StringComparison]::OrdinalIgnoreCase) -or
    ($SemanticAcceptance -and $fixture.Name -notmatch '^nai-files-semantic-[a-f0-9]{32}$') -or
    (-not $SemanticAcceptance -and $fixture.Name -notmatch '^nai-files-native-[a-f0-9]{32}$')) {
    throw 'Only the native test runner synthetic fixture is allowed.'
}
for ($ancestor = $fixture; $null -ne $ancestor; $ancestor = $ancestor.Parent) {
    if ($ancestor.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Reparse point in fixture ancestry.' }
}
$entries = @(Get-ChildItem -LiteralPath $fixture.FullName -Force)
if ($SemanticAcceptance) {
    $expectedNames = @('0001.txt','0002.txt','0003.txt')
    if ($entries.Count -ne 3 -or @($entries | Where-Object { $_ -isnot [IO.FileInfo] -or $_.Name -notin $expectedNames -or $_.Attributes -band [IO.FileAttributes]::ReparsePoint }).Count) { throw 'Semantic fixture contains unexpected entries.' }
    foreach ($entry in $entries) { if ($entry.Length -gt 1000 -or (Get-Content -LiteralPath $entry.FullName -Raw) -notmatch 'This is a synthetic test document\.$') { throw 'Semantic fixture provenance marker missing.' } }
} elseif ($entries.Count -ne 10001 -or @($entries | Where-Object { $_ -isnot [IO.FileInfo] -or $_.Name -notmatch '^fixture-\d{5}\.png$' -or $_.Attributes -band [IO.FileAttributes]::ReparsePoint }).Count) {
    throw 'Synthetic large-folder contents differ from the native fixture contract.'
}
$package = @(Get-AppxPackage -Name NAI.Files)
if ($package.Count -ne 1 -or [string]$package[0].Version -ne $ExpectedVersion) { throw 'The required built package is not the active registration.' }
$expectedPackage = $package[0].PackageFullName
if ($EvidencePng) {
    $EvidencePng = [IO.Path]::GetFullPath($EvidencePng)
    if (-not $EvidencePng.StartsWith($allowed + '\', [StringComparison]::OrdinalIgnoreCase) -or
        [IO.Path]::GetExtension($EvidencePng) -ne '.png' -or (Test-Path -LiteralPath $EvidencePng) -or
        -not (Test-Path -LiteralPath ([IO.Path]::GetDirectoryName($EvidencePng)))) { throw 'Evidence must be a new PNG under the preapproved temporary directory.' }
}
$installRoot = $package[0].InstallLocation.TrimEnd('\') + '\'
$before = @(Get-Process -Name Files -ErrorAction SilentlyContinue)
if (-not $OwnedProcessId -and @($before | Where-Object { $_.Path -and $_.Path.StartsWith($installRoot, [StringComparison]::OrdinalIgnoreCase) }).Count) {
    throw 'An existing NAI Files process could be resumed. No user window was touched.'
}
$beforeIds = @($before | Where-Object Id -ne $OwnedProcessId | ForEach-Object Id)
$startedAt = [DateTime]::UtcNow
$activation = [Diagnostics.ProcessStartInfo]::new()
$activation.FileName = 'nai-files:?folder=' + [Uri]::EscapeDataString($fixture.FullName)
$activation.UseShellExecute = $true
if (-not $OwnedProcessId) { [void][Diagnostics.Process]::Start($activation) }
$clock = [Diagnostics.Stopwatch]::StartNew()
$owned = $null
if ($OwnedProcessId) {
    # These values must come from this harness's prior OWNED_WINDOW result,
    # not discovery of an arbitrary user window.
    $owned = Get-Process -Id $OwnedProcessId -ErrorAction Stop
    if ($OwnedWindowHandle -eq 0 -or $owned.MainWindowHandle.ToInt64() -ne $OwnedWindowHandle -or
        $owned.StartTime.ToUniversalTime() -ne $OwnedStartedAt.UtcDateTime -or -not $owned.Path.StartsWith($installRoot, [StringComparison]::OrdinalIgnoreCase)) {
        throw 'Previously owned test-window tuple no longer matches.'
    }
}
do {
    if ($owned) { break }
    $found = @(Get-Process -Name Files -ErrorAction SilentlyContinue | Where-Object {
        $_.Id -notin $beforeIds -and $_.StartTime.ToUniversalTime() -ge $startedAt.AddSeconds(-1) -and $_.MainWindowHandle -ne [IntPtr]::Zero -and
        $_.Path -and $_.Path.StartsWith($installRoot, [StringComparison]::OrdinalIgnoreCase)
    })
    if ($found.Count -gt 1) { throw 'Ambiguous new Files windows; none will be closed.' }
    if ($found.Count -eq 1) { $owned = $found[0]; break }
    Start-Sleep -Milliseconds 200
} while ($clock.Elapsed.TotalSeconds -lt 60)
if (-not $owned) { throw 'No uniquely owned new NAI Files window appeared.' }
$ownedPid = $owned.Id; $ownedStart = $owned.StartTime.ToUniversalTime(); $ownedHwnd = $owned.MainWindowHandle
$naiOwnership = [pscustomobject]@{ Id = [int]$ownedPid; StartUtcTicks = [long]$ownedStart.Ticks; Handle = [long]$ownedHwnd.ToInt64(); OtherPids = [int[]]$beforeIds; Package = [string]$expectedPackage }
"OWNED_WINDOW pid=$ownedPid hwnd=$ownedHwnd start=$($ownedStart.ToString('o')) package=$expectedPackage"

# Reuse the guarded native/UIA primitives, not an unscoped SendKeys or desktop search.
. (Join-Path $PSScriptRoot 'verify-files-runtime.ps1') -Group Inspect -ProcessId $ownedPid -FocusFiles -WaitSeconds 45
Assert-Test ($package -eq $expectedPackage) 'Loaded process identity must match the just-built package.'
# Only this recorded test window is resized/restored. The shared inspection
# harness intentionally never restores an arbitrary minimized user window.
[NaiFilesAcceptance.Native]::FocusWindow($windowHandle)
"WINDOW_STATE_AFTER_FOCUS iconic=$([NaiFilesAcceptance.Native]::IsIconic($windowHandle))"
$restoreClock = [Diagnostics.Stopwatch]::StartNew()
while ([NaiFilesAcceptance.Native]::IsIconic($windowHandle) -and $restoreClock.Elapsed.TotalSeconds -lt 5) { Start-Sleep -Milliseconds 50 }
Assert-Test (-not [NaiFilesAcceptance.Native]::IsIconic($windowHandle)) 'Owned test window did not acknowledge restore.'
[void][NaiFilesAcceptance.Native]::ShowWindow($windowHandle, 3) # SW_MAXIMIZE on the verified HWND
"WINDOW_STATE_AFTER_MAXIMIZE iconic=$([NaiFilesAcceptance.Native]::IsIconic($windowHandle))"

function Invoke-Candidates([string[]]$names) {
    $element = Wait-Test ('control ' + ($names -join '/')) {
        foreach ($name in $names) {
            $candidate = Find-Id $window $name
            if ($candidate) { return $candidate }
        }
    }
    Assert-Window
    $scroll = $null
    if ($element.TryGetCurrentPattern([Windows.Automation.ScrollItemPattern]::Pattern, [ref]$scroll)) { $scroll.ScrollIntoView() }
    (Get-Pattern $element ([Windows.Automation.InvokePattern]::Pattern)).Invoke()
}
function Show-Fixture([switch]$AlreadyActivated) {
    if (-not $AlreadyActivated) {
        # Use Files' existing Listary/UIA physical-path entry point. Global shell
        # shortcuts can intercept Ctrl+L; never send replacement chords blindly.
        $editor = Wait-Test 'owned physical-path integration' { Find-Id $window 'CurrentPathSet' }
        $value = Get-Pattern $editor ([Windows.Automation.ValuePattern]::Pattern)
        Assert-Test (-not $value.Current.IsReadOnly) 'Physical-path integration is read-only.'
        # TextChanged is edge-triggered; repeating the identical value does not
        # navigate again after a virtual page. Both variants name this same folder.
        $requested = if ($value.Current.Value -ceq $fixture.FullName) { $fixture.FullName + '\' } else { $fixture.FullName }
        $value.SetValue($requested)
    }
    $null = Wait-Test 'synthetic folder ready' {
        if ((Find-Id $window 'NaiVisionGallery') -or (Find-Id $window 'NaiWorkspaceResults') -or (Find-Id $window 'NaiEmailOverviewRows') -or (Find-Id $window 'NaiSemanticResults')) { return }
        $value = Find-Id $window 'CurrentPathGet'
        if ($value) {
            $pattern = $null
            if ($value.TryGetCurrentPattern([Windows.Automation.ValuePattern]::Pattern, [ref]$pattern) -and $pattern.Current.Value.TrimEnd('\') -ieq $fixture.FullName) { return $true }
        }
    }
}

function Capture-SyntheticResults {
    if (-not $EvidencePng) { return }
    Assert-Window -Foreground
    $list = Find-Id $window 'NaiWorkspaceResults'
    $bounds = $list.Current.BoundingRectangle
    $rect = [NaiFilesAcceptance.Native+RECT]::new()
    Assert-Test ([NaiFilesAcceptance.Native]::GetWindowRect($windowHandle,[ref]$rect)) 'Owned window rectangle missing.'
    Add-Type -AssemblyName System.Drawing
    $bitmap = [Drawing.Bitmap]::new($rect.Right-$rect.Left,$rect.Bottom-$rect.Top)
    $graphics = [Drawing.Graphics]::FromImage($bitmap)
    try {
        $dc=$graphics.GetHdc()
        try { Assert-Test ([NaiFilesAcceptance.Native]::PrintWindow($windowHandle,$dc,2)) 'Owned-window paint capture failed; no desktop fallback.' }
        finally { $graphics.ReleaseHdc($dc) }
        $region=[Drawing.Rectangle]::new([int]($bounds.X-$rect.Left),[int]($bounds.Y-$rect.Top),[int]$bounds.Width,[int]$bounds.Height)
        Assert-Test ($region.X-ge0 -and $region.Y-ge0 -and $region.Width-gt0 -and $region.Height-gt0 -and $region.Right-le$bitmap.Width -and $region.Bottom-le$bitmap.Height) 'Synthetic results crop is outside the owned window.'
        $crop=$bitmap.Clone($region,$bitmap.PixelFormat)
        try { $crop.Save($EvidencePng,[Drawing.Imaging.ImageFormat]::Png) } finally { $crop.Dispose() }
        "PAINT_EVIDENCE=$EvidencePng window=$($bitmap.Width)x$($bitmap.Height) crop=$($region.Width)x$($region.Height) package=$expectedPackage"
    } finally { $graphics.Dispose();$bitmap.Dispose() }
}

$success = $false
try {
    if ($OwnedProcessId) { Show-Fixture } else { Show-Fixture -AlreadyActivated }
    if ($SemanticAcceptance) {
        Invoke-Candidates @('NaiSemanticIndexButton')
        $null = Wait-Test 'semantic index scope' { Find-Id $window 'NaiSemanticFolder' }
        $scopeValue = Get-Pattern (Find-Id $window 'NaiSemanticFolder') ([Windows.Automation.ValuePattern]::Pattern)
        Assert-Test ($scopeValue.Current.Value.TrimEnd('\') -ieq $fixture.FullName) 'Semantic UI escaped the approved synthetic folder.'
        $consent = Get-Pattern (Find-Id $window 'NaiSemanticConsent') ([Windows.Automation.TogglePattern]::Pattern)
        if ($consent.Current.ToggleState -ne [Windows.Automation.ToggleState]::On) { $consent.Toggle() }
        Invoke-Candidates @('NaiSemanticIndex')
        $dialog = Wait-Test 'exact-files index approval' {
            $condition = [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::ClassNameProperty,'ContentDialog')
            $dialogs = $window.FindAll($descendants,$condition)
            if ($dialogs.Count -eq 1) { return $dialogs[0] }
        }
        $previewEditors = $dialog.FindAll($descendants,[Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::ControlTypeProperty,[Windows.Automation.ControlType]::Edit))
        Assert-Test ($previewEditors.Count -eq 1) 'Index approval preview is ambiguous.'
        $previewText = (Get-Pattern $previewEditors[0] ([Windows.Automation.ValuePattern]::Pattern)).Current.Value
        foreach ($name in $expectedNames) { Assert-Test ($previewText.Contains($name)) 'Index preview omitted a synthetic source.' }
        (Get-Pattern (Find-Id $dialog 'PrimaryButton') ([Windows.Automation.InvokePattern]::Pattern)).Invoke()
        $null = Wait-Test 'completed native index operation' {
            $button = Find-Id $window 'NaiSemanticIndex'
            if ($button -and $button.Current.IsEnabled) { return $true }
        }
        $query = Get-Pattern (Find-Id $window 'NaiSemanticQuery') ([Windows.Automation.ValuePattern]::Pattern)
        $query.SetValue('oprava brzdy jízdního kola')
        Invoke-Candidates @('NaiSemanticSearch')
        $null = Wait-Test 'real semantic-only result' {
            $list = Find-Id $window 'NaiSemanticResults'
            if ($list) { $items = @(Get-Items $list); if ($items.Count -gt 0 -and $items[0].Current.Name.Contains('0001.txt')) { return $true } }
        }
        'PASS native semantic-only Czech query returns the English bicycle receipt with a neutral filename'
        # The operation must also use the normal Files result path, not only a
        # special demo page. Return to the same physical folder before submitting.
        Show-Fixture
        Invoke-Candidates @('NaiFuzzySearchButton')
        $editor = Wait-Test 'normal Files search editor' { Get-FocusedEditor Search }
        Set-Editor $editor 'semantic: oprava brzdy jízdního kola' Search
        $null = Wait-Test 'normal result-view NPU relevance provenance' {
            $texts = $window.FindAll($descendants,[Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::ControlTypeProperty,[Windows.Automation.ControlType]::Text))
            foreach ($text in $texts) {
                if ($text.Current.Name -match '^(NPU relevance order:|Pořadí relevance NPU:|Poradie relevancie NPU:|Theo độ liên quan NPU:)') { return $true }
            }
        }
        $null = Wait-Test 'normal Files semantic result' {
            $condition = [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::NameProperty,'0001.txt')
            $items = $window.FindAll($descendants,$condition)
            if ($items.Count -gt 0) { return $true }
        }
        'PASS ordinary Files search result path consumes NPU semantic matches without lexical prefilter'
        Show-Fixture
        Invoke-Candidates @('NaiSemanticIndexButton')
        Invoke-Candidates @('NaiSemanticForget')
        $dialog = Wait-Test 'scoped index removal approval' {
            $dialogs = $window.FindAll($descendants,[Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::ClassNameProperty,'ContentDialog'))
            if ($dialogs.Count -eq 1) { return $dialogs[0] }
        }
        (Get-Pattern (Find-Id $dialog 'PrimaryButton') ([Windows.Automation.InvokePattern]::Pattern)).Invoke()
        $null = Wait-Test 'exact semantic index cleanup' { $button = Find-Id $window 'NaiSemanticForget'; if ($button -and $button.Current.IsEnabled) { return $true } }
        Show-Fixture
        $success=$true
        'PASS real native semantic indexing, ranked search and consented exact-ID cleanup'
        return
    }
    if ($PairWithKelvin -or $VerifyKelvinConnection) {
        Invoke-Candidates @('NaiAssistantButton')
        $assistant = Wait-Test 'owned native assistant' { Find-Id $window 'NaiAssistantDialog' }
        $connect = $null
        if ($PairWithKelvin) {
            $connect = Wait-Test 'native Files connect action' { Find-Id $assistant 'NaiConnect' }
            Assert-Test $connect.Current.IsEnabled 'Native connect action is disabled.'
            (Get-Pattern $connect ([Windows.Automation.InvokePattern]::Pattern)).Invoke()
        }
        $successLabels = @()
        $pinnedPatterns = @()
        foreach ($language in @('en-US','cs-CZ','sk-SK','vi')) {
            $resource = Join-Path $PSScriptRoot "..\..\Files\src\Files.App\Strings\$language\Resources.resw"
            $xml = [xml](Get-Content -LiteralPath $resource -Raw)
            $successLabels += @($xml.root.data | Where-Object name -in @('NaiAiConnected','NaiNoCompatibleModel') | ForEach-Object { [string]$_.value })
            $pinnedPatterns += @($xml.root.data | Where-Object name -eq 'NaiPinnedModelUnavailable' | ForEach-Object { [regex]::Escape([string]$_.value).Replace('\{0}', '.*') })
        }
        $null = Wait-Test 'native credential persistence and authenticated model discovery' {
            $status = Find-Id $assistant 'NaiConnectionStatus'
            if ($status -and (-not $PairWithKelvin -or $connect.Current.IsEnabled)) {
                $text = $status.Current.Name
                if ($text -in $successLabels -or @($pinnedPatterns | Where-Object { $text -match "^$_`$" }).Count) { return $true }
            }
        }
        if ($PairWithKelvin) { 'PASS corrected native PairAsync, own credential storage and authenticated model discovery' }
        else { 'PASS native credential survives a new process; authenticated model discovery succeeded without re-pairing' }
        $close = Find-Id $assistant 'CloseButton'
        Assert-Test ($null -ne $close) 'Owned assistant close control missing.'
        (Get-Pattern $close ([Windows.Automation.InvokePattern]::Pattern)).Invoke()
        if ($PairingOnly) { $success = $true; 'PASS native Files pairing acceptance completed'; return }
    }
    $null = Wait-Test 'live resource sidebar' {
        foreach ($name in @('Resources','Systémové prostředky','Systémové prostriedky','Tài nguyên hệ thống')) {
            $condition = [Windows.Automation.AndCondition]::new(
                [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::NameProperty,$name),
                [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::ControlTypeProperty,[Windows.Automation.ControlType]::Button))
            $found = $window.FindAll($descendants,$condition)
            if ($found.Count -eq 1 -and -not $found[0].Current.IsOffscreen) { return $true }
        }
    }
    'PASS native large-folder navigation and resource sidebar'
    Invoke-Candidates @('Image intelligence','Obrázky s AI','Obrázky s AI','Trí tuệ hình ảnh')
    $null = Wait-Test 'offline gallery search' { Find-Id $window 'NaiVisionSearch' }
    $null = Wait-Test 'offline gallery' { Find-Id $window 'NaiVisionGallery' }
    'PASS real image-gallery route (no model selection or analysis invoked)'
    # A virtual route is not a folder scope. Re-establish the synthetic path
    # rather than allowing the next page to fall back to a saved user folder.
    Show-Fixture
    Invoke-Candidates @('Files workspace','Pracovní prostor souborů','Pracovný priestor súborov','Không gian làm việc tệp')
    Invoke-Candidates @('NaiWorkspaceStorage')
    $null = Wait-Test 'bounded real storage review results' {
        $list = Find-Id $window 'NaiWorkspaceResults'
        if ($list) { $rows = @(Get-Items $list); if ($rows.Count -gt 0) { return $true } }
    }
    'PASS real file-workspace storage review on the 10,001-image fixture'
    Capture-SyntheticResults
    if ($AllowOwnerSnapshots) {
        # Existing owner-approved grants only. No pairing/approval is performed;
        # no result rows, model names, mailbox text or credentials are printed.
        Invoke-Candidates @('Kelvin topology and queue','Topologie a fronta Kelvin','Topológia a front Kelvin','Cấu trúc và hàng đợi Kelvin')
        $runtimeButton = Wait-Test 'runtime refresh' {
            foreach ($name in @('Refresh snapshot','Obnovit snímek','Obnoviť snímku','Làm mới trạng thái')) {
                $condition = [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::NameProperty, $name)
                $found = $window.FindAll($descendants, $condition)
                if ($found.Count -eq 1) { return $found[0] }
            }
        }
        Assert-Test $runtimeButton.Current.IsEnabled 'Runtime manual refresh remains available.'
        'PASS real runtime overview route; no response content exported'
        Invoke-Candidates @('NAI E-MAIL overview','Přehled NAI E-MAIL','Prehľad NAI E-MAIL','Tổng quan NAI E-MAIL')
        $null = Wait-Test 'read-only mail overview' { Find-Id $window 'NaiEmailOverviewRows' }
        'PASS real E-Mail overview route; no approval, owner links or mailbox rows exported'
    }
    Show-Fixture
    $success = $true
    'PASS native workspace acceptance completed'
}
catch {
    "ACCEPTANCE_FAILURE_STACK=$($_.ScriptStackTrace)"
    throw
}
finally {
    if ($CloseOwnedWindow -and $success) {
        $current = Get-Process -Id $naiOwnership.Id -ErrorAction Stop
        $current.Refresh()
        $identityMatches = $current.Id -notin $naiOwnership.OtherPids -and $current.StartTime.ToUniversalTime().Ticks -eq $naiOwnership.StartUtcTicks -and $current.MainWindowHandle.ToInt64() -eq $naiOwnership.Handle
        Assert-Test $identityMatches "Test-window ownership changed; refusing close. pid=$($current.Id), ticks=$($current.StartTime.ToUniversalTime().Ticks)/$($naiOwnership.StartUtcTicks), hwnd=$($current.MainWindowHandle.ToInt64())/$($naiOwnership.Handle)"
        Assert-Test ([NaiFilesAcceptance.Native]::PackageName([uint32]$naiOwnership.Id) -eq $naiOwnership.Package) 'Package ownership changed; refusing close.'
        Assert-Test ($current.CloseMainWindow()) 'Graceful close was refused; no process was killed.'
        'PASS graceful close requested for the owned test window only'
    }
}
