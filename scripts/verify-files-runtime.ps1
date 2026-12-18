#requires -Version 5.1
<#
.SYNOPSIS
Opt-in acceptance checks for an already running native MSIX Files window.
.DESCRIPTION
Group (alias Mode): Inspect (default), Assistant, Fuzzy, or Prepare. No app launch,
desktop enumeration, document opening, provider calls, pairing, or settings changes.
Use -ProcessId if more than one Files process has a main window. Captions are not
selectors: localized titles such as 'Nastavení - Files' are supported.

Fuzzy requires an existing FixturePath beneath the fixed test-only root below,
containing three synthetic files (one name containing 'Žluťoučký') and optionally
CandyFolder. Reuses the uniquely named fixture tab. -NewFixtureTab explicitly
allows creating one only when no fixture tab exists. Test tabs remain open.
-UseLoadedFixture requires that existing tab and never resubmits its path. Reused
tabs must initially show all fixture entries (not an old search-results view).
-FocusFiles explicitly permits restoring/foregrounding only this Files window.
Do not use the keyboard/mouse during an interactive test.
Inspect remains read-only unless -FocusFiles or -CloseTestHomeTabRuntimeId is
explicit. The latter closes only one caller-identified Domov/fixture test tab by
its exact UIA runtime ID and its own CloseButton. Never pass a user tab's ID.
Prepare navigates only to the validated fixture and stops before searching.
-ReuseTestHomeTabRuntimeId permits using an explicitly identified failed test
Home tab instead of creating another one. Exact path equality is checked twice
before Enter; a differing observed value is reported, never submitted.

ScreenshotPath is optional, PNG only, never overwritten, with an existing parent.
SyntheticContentOnly explicitly attests that EVERYTHING visible in this Files
window (including tabs/sidebar) is safe synthetic test content. Capture uses only
that window's PrintWindow(PW_RENDERFULLCONTENT = 2), never a desktop fallback.
WinUI may return a blank capture even when PrintWindow succeeds; no visual-quality
assertion is made. Polling is bounded, but an unresponsive native UIA provider or
PrintWindow call can itself block; this script does not kill processes to recover.
.EXAMPLE
pwsh -STA -File ./scripts/verify-files-runtime.ps1 -Group Inspect
.EXAMPLE
pwsh -STA -File ./scripts/verify-files-runtime.ps1 -Group Assistant -ProcessId 1234
.EXAMPLE
pwsh -STA -File ./scripts/verify-files-runtime.ps1 -Group Fuzzy -FocusFiles -UseLoadedFixture -FixturePath <home>\AppData\Local\Temp\kilo\nai-files-acceptance
#>
[CmdletBinding()]
param(
    [Alias('Mode')]
    [ValidateSet('Inspect', 'Assistant', 'Fuzzy', 'Prepare')]
    [string]$Group = 'Inspect',
    [ValidateRange(1, 2147483647)]
    [int]$ProcessId,
    [string]$FixturePath,
    [string]$ScreenshotPath,
    [switch]$SyntheticContentOnly,
    [switch]$FocusFiles,
    [switch]$InspectNavigation,
    [switch]$InspectTabs,
    [switch]$NewFixtureTab,
    [switch]$UseLoadedFixture,
    [Alias('CloseTestTabRuntimeId')][string]$CloseTestHomeTabRuntimeId,
    [string]$ReuseTestHomeTabRuntimeId,
    [ValidateRange(2, 60)]
    [int]$WaitSeconds = 15
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Assert-Test([bool]$Condition, [string]$Message) {
    if (-not $Condition) { throw "FAIL [$Group]: $Message" }
}

function Wait-Test([string]$Description, [scriptblock]$Probe) {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    do {
        try {
            Assert-Window
            $value = & $Probe
            if ($value) { return $value }
        } catch [System.Windows.Automation.ElementNotAvailableException] {
            # A WinUI re-render may invalidate a peer; reacquire on the next poll.
        }
        Start-Sleep -Milliseconds 150
    } while ($clock.Elapsed.TotalSeconds -lt $WaitSeconds)
    throw "FAIL [$Group]: Timed out after ${WaitSeconds}s: $Description"
}

Assert-Test ($env:OS -eq 'Windows_NT') 'Windows is required.'
Assert-Test ([Threading.Thread]::CurrentThread.ApartmentState -eq 'STA') 'Run using pwsh -STA or powershell.exe -STA.'
Assert-Test (-not $CloseTestHomeTabRuntimeId -or $Group -eq 'Inspect') 'Explicit test-tab cleanup is only available in Inspect.'
Assert-Test ((-not $NewFixtureTab -and -not $UseLoadedFixture -and -not $ReuseTestHomeTabRuntimeId) -or $Group -in @('Fuzzy','Prepare')) 'Fixture tab options require Group Fuzzy or Prepare.'
Assert-Test (-not ($NewFixtureTab -and $UseLoadedFixture)) 'Choose new-tab permission or loaded-fixture requirement, not both.'

# Validate all filesystem inputs before any UI action. Never create fixtures.
$fixtureRoot = '<home>\AppData\Local\Temp\kilo\nai-files-acceptance'
$fixtureFiles = @()
if ($Group -in @('Fuzzy','Prepare')) {
    Assert-Test (-not [string]::IsNullOrWhiteSpace($FixturePath)) 'Fuzzy requires explicit -FixturePath.'
    $fixture = Get-Item -LiteralPath $FixturePath -Force
    Assert-Test ($fixture -is [IO.DirectoryInfo]) 'FixturePath must be an existing directory.'
    $FixturePath = $fixture.FullName.TrimEnd('\')
    Assert-Test (($FixturePath -ieq $fixtureRoot) -or $FixturePath.StartsWith($fixtureRoot + '\', [StringComparison]::OrdinalIgnoreCase)) 'FixturePath is outside the approved test-only folder.'
    # Reject junctions/symlinks in the full ancestor chain, not just the final path.
    for ($ancestor = $fixture; $null -ne $ancestor; $ancestor = $ancestor.Parent) {
        Assert-Test (($ancestor.Attributes -band [IO.FileAttributes]::ReparsePoint) -eq 0) 'Fixture ancestry must not contain reparse points.'
    }
    $fixtureEntries = @(Get-ChildItem -LiteralPath $FixturePath -Force)
    foreach ($directory in @($fixtureEntries | Where-Object { $_ -is [IO.DirectoryInfo] })) {
        Assert-Test ($directory.Name -eq 'CandyFolder' -and (($directory.Attributes -band [IO.FileAttributes]::ReparsePoint) -eq 0)) 'Unexpected fixture subdirectory.'
    }
    $fixtureFiles = @($fixtureEntries | Where-Object { $_ -is [IO.FileInfo] })
    Assert-Test ($fixtureFiles.Count -eq 3) 'Expected exactly three pre-created synthetic files.'
    foreach ($file in $fixtureFiles) {
        Assert-Test (($file -is [IO.FileInfo]) -and (($file.Attributes -band [IO.FileAttributes]::ReparsePoint) -eq 0)) 'Fixtures must be regular files, not directories or links.'
    }
    $accented = @($fixtureFiles | Where-Object { $_.Name.Contains('Žluťoučký') })
    Assert-Test ($accented.Count -eq 1) 'Exactly one fixture filename must contain Žluťoučký.'
    $otherFixtures = @($fixtureEntries | Where-Object { $_.FullName -ne $accented[0].FullName })
    foreach ($file in $otherFixtures) {
        $folded = $file.Name.Normalize([Text.NormalizationForm]::FormD) -replace '\p{Mn}', ''
        Assert-Test ($folded -notmatch 'zlutoucky') 'Other fixture names must not match the acceptance query.'
    }
} else {
    Assert-Test ([string]::IsNullOrEmpty($FixturePath)) 'FixturePath is only used with Group Fuzzy.'
}
if ($ScreenshotPath) {
    Assert-Test $SyntheticContentOnly.IsPresent 'Screenshots require -SyntheticContentOnly attestation for the entire window.'
    $ScreenshotPath = [IO.Path]::GetFullPath($ScreenshotPath)
    Assert-Test ([IO.Path]::GetExtension($ScreenshotPath) -ieq '.png') 'ScreenshotPath must end in .png.'
    Assert-Test (Test-Path -LiteralPath ([IO.Path]::GetDirectoryName($ScreenshotPath)) -PathType Container) 'Screenshot parent must already exist.'
    Assert-Test (-not (Test-Path -LiteralPath $ScreenshotPath)) 'Refusing to overwrite a screenshot or another file.'
}

Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
if (-not ('NaiFilesAcceptance.Native' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Text;
namespace NaiFilesAcceptance {
    public static class Native {
        [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
        [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr window);
        [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr window, int command);
        [DllImport("user32.dll", SetLastError = true)] private static extern bool AttachThreadInput(uint from, uint to, bool attach);
        [DllImport("kernel32.dll")] private static extern uint GetCurrentThreadId();
        [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr window, out uint pid);
        [DllImport("user32.dll")] public static extern bool IsWindow(IntPtr window);
        [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr window);
        [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr window, out RECT rect);
        [DllImport("user32.dll", SetLastError = true)] public static extern bool PrintWindow(IntPtr window, IntPtr dc, uint flags);
        [DllImport("user32.dll")] private static extern short GetAsyncKeyState(int key);
        [DllImport("user32.dll", SetLastError = true)] private static extern uint SendInput(uint count, INPUT[] inputs, int size);
        [DllImport("kernel32.dll", SetLastError = true)] private static extern IntPtr OpenProcess(uint access, bool inherit, uint pid);
        [DllImport("kernel32.dll")] private static extern bool CloseHandle(IntPtr handle);
        [DllImport("kernel32.dll", CharSet = CharSet.Unicode, ExactSpelling = true)] private static extern int GetPackageFullName(IntPtr process, ref uint length, StringBuilder name);
        [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
        [StructLayout(LayoutKind.Sequential)] private struct INPUT { public uint type; public UNION data; }
        [StructLayout(LayoutKind.Explicit)] private struct UNION {
            [FieldOffset(0)] public KEYBOARD keyboard;
            [FieldOffset(0)] public MOUSE mouse;
        }
        [StructLayout(LayoutKind.Sequential)] private struct KEYBOARD { public ushort key, scan; public uint flags, time; public UIntPtr extra; }
        [StructLayout(LayoutKind.Sequential)] private struct MOUSE { public int x, y; public uint data, flags, time; public UIntPtr extra; }
        public static string PackageName(uint pid) {
            IntPtr process = OpenProcess(0x1000, false, pid);
            if (process == IntPtr.Zero) throw new Win32Exception(Marshal.GetLastWin32Error());
            try {
                uint length = 0;
                int result = GetPackageFullName(process, ref length, null);
                if (result != 122) throw new InvalidOperationException("Files must have a readable MSIX package identity; error " + result);
                var name = new StringBuilder((int)length);
                result = GetPackageFullName(process, ref length, name);
                if (result != 0) throw new Win32Exception(result);
                return name.ToString();
            } finally { CloseHandle(process); }
        }
        private static INPUT Key(ushort key, bool up) {
            return new INPUT { type = 1, data = new UNION { keyboard = new KEYBOARD { key = key, flags = up ? 2u : 0u } } };
        }
        public static void FocusWindow(IntPtr window) {
            if (GetForegroundWindow() == window && !IsIconic(window)) return;
            ShowWindow(window, 9);
            if (SetForegroundWindow(window) || GetForegroundWindow() == window) return;
            // Windows may deny background callers foreground activation. Briefly
            // join the foreground input queue; never send keys to that window.
            uint ignored;
            uint foregroundThread = GetWindowThreadProcessId(GetForegroundWindow(), out ignored);
            uint callerThread = GetCurrentThreadId();
            bool attached = foregroundThread != 0 && foregroundThread != callerThread && AttachThreadInput(callerThread, foregroundThread, true);
            try { SetForegroundWindow(window); }
            finally { if (attached) AttachThreadInput(callerThread, foregroundThread, false); }
        }
        public static void SendKey(IntPtr expectedWindow, ushort key, bool control) {
            if (GetForegroundWindow() != expectedWindow) throw new InvalidOperationException("Files lost foreground; no key sent.");
            foreach (int modifier in new[] { 0x10, 0x11, 0x12, 0x5B, 0x5C })
                if ((GetAsyncKeyState(modifier) & 0x8000) != 0) throw new InvalidOperationException("Release physical modifier keys before testing.");
            // Model a short physical chord, not an instantaneous down/up batch.
            // These durations shape input, not application-readiness waits.
            bool controlDown = false, keyDown = false;
            try {
                if (control) {
                    controlDown = true;
                    SendOne(Key(0x11, false));
                    System.Threading.Thread.Sleep(60);
                }
                if (GetForegroundWindow() != expectedWindow) throw new InvalidOperationException("Files lost foreground during chord; no target key sent.");
                keyDown = true;
                SendOne(Key(key, false));
                System.Threading.Thread.Sleep(80);
            } finally {
                // Always release only the keys this call pressed, even on failure.
                try { if (keyDown) SendOne(Key(key, true)); }
                finally { if (controlDown) SendOne(Key(0x11, true)); }
            }
        }
        private static void SendOne(INPUT input) {
            if (SendInput(1, new[] { input }, Marshal.SizeOf(typeof(INPUT))) != 1)
                throw new InvalidOperationException("SendInput failed (possibly UIPI); stop testing.");
        }
    }
}
'@
}

$candidates = @(Get-Process -Name Files -ErrorAction SilentlyContinue | Where-Object {
    $_.MainWindowHandle -ne [IntPtr]::Zero -and (-not $ProcessId -or $_.Id -eq $ProcessId)
})
Assert-Test ($candidates.Count -eq 1) 'Expected one running Files main window; use -ProcessId to disambiguate. This harness never launches Files.'
$filesProcess = $candidates[0]
$windowHandle = $filesProcess.MainWindowHandle
$package = [NaiFilesAcceptance.Native]::PackageName([uint32]$filesProcess.Id)
$window = [System.Windows.Automation.AutomationElement]::FromHandle($windowHandle)
$descendants = [System.Windows.Automation.TreeScope]::Descendants
$ids = @('NaiOperation', 'NaiModel', 'NaiQuestion', 'NaiContentPreview', 'NaiContentConsent',
    'NaiResult', 'NaiGenerate', 'NaiConnect', 'NaiDisconnect', 'NaiMarkUnopened')

function Assert-Window([switch]$Foreground) {
    [uint32]$owner = 0
    [void][NaiFilesAcceptance.Native]::GetWindowThreadProcessId($windowHandle, [ref]$owner)
    Assert-Test (([NaiFilesAcceptance.Native]::IsWindow($windowHandle)) -and $owner -eq $filesProcess.Id -and -not $filesProcess.HasExited) 'Original Files window is no longer valid.'
    Assert-Test ($window.Current.ProcessId -eq $filesProcess.Id) 'UIA root does not belong to the selected Files process.'
    if ($Foreground) {
        Assert-Test (-not [NaiFilesAcceptance.Native]::IsIconic($windowHandle)) 'Files must not be minimized.'
        $actualForeground = [NaiFilesAcceptance.Native]::GetForegroundWindow()
        [uint32]$foregroundOwner = 0
        [void][NaiFilesAcceptance.Native]::GetWindowThreadProcessId($actualForeground, [ref]$foregroundOwner)
        Assert-Test ($actualForeground -eq $windowHandle) "Files foreground required; expected=$windowHandle actual=$actualForeground owner=$foregroundOwner; no input sent."
    }
}

function Find-Id($Scope, [string]$Id) {
    $condition = [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::AutomationIdProperty, $Id)
    $found = $Scope.FindAll($descendants, $condition)
    Assert-Test ($found.Count -le 1) "Ambiguous AutomationId: $Id"
    if ($found.Count -eq 1) { return $found[0] }
}

function Get-Pattern($Element, $Pattern) {
    Assert-Test ($null -ne $Element) 'Required UIA element is missing.'
    $value = $null
    Assert-Test ($Element.TryGetCurrentPattern($Pattern, [ref]$value)) "Required UIA pattern unavailable: $($Pattern.ProgrammaticName)"
    return $value
}

function Send-FilesKey([uint16]$Key, [bool]$Control) {
    Assert-Window
    if ($FocusFiles) { [NaiFilesAcceptance.Native]::FocusWindow($windowHandle) }
    Assert-Window -Foreground
    [NaiFilesAcceptance.Native]::SendKey($windowHandle, $Key, $Control)
}

function Get-Items($Scope) {
    $list = [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ControlTypeProperty, [System.Windows.Automation.ControlType]::ListItem)
    $data = [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ControlTypeProperty, [System.Windows.Automation.ControlType]::DataItem)
    return $Scope.FindAll($descendants, [System.Windows.Automation.OrCondition]::new($list, $data))
}

function Test-FixtureRow([string]$Name, $File) {
    # Details-layout peers append a localized type (e.g. "name.md, Složka").
    $pattern = '^(?:' + [regex]::Escape($File.Name) + '|' + [regex]::Escape($File.BaseName) + ')(?:,|$)'
    return $Name -match $pattern
}

function Get-FocusedEditor([ValidateSet('Path', 'Search')][string]$Mode) {
    Assert-Window -Foreground
    $editor = [System.Windows.Automation.AutomationElement]::FocusedElement
    if ($null -eq $editor -or $editor.Current.ProcessId -ne $filesProcess.Id -or
        $editor.Current.ControlType -ne [System.Windows.Automation.ControlType]::Edit -or
        -not $editor.Current.HasKeyboardFocus -or -not $editor.Current.IsEnabled) { return }
    if ($editor.Current.AutomationId -ne 'PART_TextBox') { return }
    # Files reuses the SAME textbox for both modes. Mode readiness, not runtime
    # identity, distinguishes search from address input. NaiSearchHint preserves
    # these query operators across locales; never submit search text in path mode.
    $isSearch = $editor.Current.Name.Contains('unread:') -and $editor.Current.Name.Contains('content:')
    if (($Mode -eq 'Search' -and -not $isSearch) -or ($Mode -eq 'Path' -and $isSearch)) { return }
    # Walk only this focused peer's ancestry, never enumerate the desktop tree.
    $peer = $editor
    for ($depth = 0; $depth -lt 64 -and $null -ne $peer; $depth++) {
        if ([System.Windows.Automation.Automation]::Compare($peer, $window)) { return $editor }
        $peer = [System.Windows.Automation.TreeWalker]::RawViewWalker.GetParent($peer)
    }
}

function Set-Editor($Editor, [string]$Value, [string]$Mode) {
    Assert-Window -Foreground
    Assert-Test ($Editor.Current.ProcessId -eq $filesProcess.Id) 'Editor no longer belongs to Files.'
    $Editor.SetFocus()
    $Editor = Wait-Test "focused $Mode editor after asynchronous SetFocus" { Get-FocusedEditor $Mode }
    $pattern = Get-Pattern $Editor ([System.Windows.Automation.ValuePattern]::Pattern)
    Assert-Test (-not $pattern.Current.IsReadOnly) 'Focused editor is read-only.'
    $pattern.SetValue($Value)
    Write-Output "INFO: $Mode editor accepted test value; id=$($Editor.Current.AutomationId); name=$($Editor.Current.Name)"
    Assert-Test ($pattern.Current.Value -ceq $Value) 'Focused editor did not accept the exact test value.'
    Assert-Window -Foreground
    $Editor = Wait-Test "focused $Mode editor before Enter" { Get-FocusedEditor $Mode }
    $actual = (Get-Pattern $Editor ([System.Windows.Automation.ValuePattern]::Pattern)).Current.Value
    Assert-Test ($actual -ceq $Value) "Editor text changed before Enter; requested=[$Value]; actual=[$actual]; refusing to submit."
    # Never reactivate here: activation may redirect focus to a selected file.
    # Enter must go to the still-focused editor, not a newly foregrounded list.
    Assert-Window -Foreground
    Assert-Test $Editor.Current.HasKeyboardFocus 'Editor lost focus at submission boundary; no Enter sent.'
    Write-Output "INFO: submitting $Mode editor with Enter"
    [NaiFilesAcceptance.Native]::SendKey($windowHandle, 0x0D, $false)
}

function Save-Screenshot {
    if (-not $ScreenshotPath) { return }
    Assert-Window
    Assert-Test (-not [NaiFilesAcceptance.Native]::IsIconic($windowHandle)) 'Cannot capture a minimized Files window.'
    Add-Type -AssemblyName System.Drawing
    $rect = [NaiFilesAcceptance.Native+RECT]::new()
    Assert-Test ([NaiFilesAcceptance.Native]::GetWindowRect($windowHandle, [ref]$rect)) 'Cannot obtain Files window rectangle.'
    $width = $rect.Right - $rect.Left
    $height = $rect.Bottom - $rect.Top
    Assert-Test ($width -gt 0 -and $height -gt 0 -and $width -le 16384 -and $height -le 16384) 'Unexpected screenshot dimensions.'
    $bitmap = [Drawing.Bitmap]::new($width, $height)
    $graphics = $null
    $stream = $null
    try {
        $graphics = [Drawing.Graphics]::FromImage($bitmap)
        $dc = $graphics.GetHdc()
        try { Assert-Test ([NaiFilesAcceptance.Native]::PrintWindow($windowHandle, $dc, 2)) 'PrintWindow(2) failed; no desktop fallback.' }
        finally { $graphics.ReleaseHdc($dc) }
        # CreateNew also prevents a race from overwriting an existing file.
        $stream = [IO.File]::Open($ScreenshotPath, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::None)
        $bitmap.Save($stream, [Drawing.Imaging.ImageFormat]::Png)
    } finally {
        if ($null -ne $stream) { $stream.Dispose() }
        if ($null -ne $graphics) { $graphics.Dispose() }
        $bitmap.Dispose()
    }
    Write-Output 'PASS: window-only PNG saved (pixel readability not asserted).'
}

Assert-Window
Write-Output "INFO: Files hwnd=$windowHandle enabled=$($window.Current.IsEnabled) minimized=$([NaiFilesAcceptance.Native]::IsIconic($windowHandle))"
if ($FocusFiles) {
    [NaiFilesAcceptance.Native]::FocusWindow($windowHandle)
    if ([NaiFilesAcceptance.Native]::GetForegroundWindow() -ne $windowHandle) {
        $focusTarget = Find-Id $window 'NaiAssistantButton'
        if ($null -ne $focusTarget -and $focusTarget.Current.IsKeyboardFocusable) { $focusTarget.SetFocus() }
    }
    [void](Wait-Test 'Files foreground activation' { [NaiFilesAcceptance.Native]::GetForegroundWindow() -eq $windowHandle })
}
Write-Output "PASS: scoped Files MSIX window found; PID=$($filesProcess.Id); package=$package"
switch ($Group) {
    'Inspect' {
        # Only allowlisted control metadata; never dump names, values, or file content.
        foreach ($id in @('NaiAssistantButton', 'NaiAssistantDialog') + $ids) {
            $element = Find-Id $window $id
            if ($null -eq $element) { Write-Output "INFO: $id not currently exposed" }
            else { Write-Output "INFO: $id type=$($element.Current.ControlType.ProgrammaticName) enabled=$($element.Current.IsEnabled) offscreen=$($element.Current.IsOffscreen)" }
        }
        if ($InspectNavigation -or $InspectTabs) {
            $types = @([System.Windows.Automation.ControlType]::TabItem)
            if ($InspectNavigation) { $types += @([System.Windows.Automation.ControlType]::Edit, [System.Windows.Automation.ControlType]::Button) }
            foreach ($type in $types) {
                $condition = [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ControlTypeProperty, $type)
                foreach ($element in $window.FindAll($descendants, $condition)) {
                    if (-not $element.Current.IsOffscreen) {
                        Write-Output "NAV: type=$($type.ProgrammaticName) id=$($element.Current.AutomationId) name=$($element.Current.Name) focus=$($element.Current.HasKeyboardFocus) runtime=$($element.GetRuntimeId() -join ',')"
                    }
                }
            }
            $tabCondition = [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ControlTypeProperty, [System.Windows.Automation.ControlType]::TabItem)
            $safeTab = @($window.FindAll($descendants, $tabCondition) | Where-Object {
                $_.Current.Name -ceq 'nai-files-acceptance' -and (Get-Pattern $_ ([System.Windows.Automation.SelectionItemPattern]::Pattern)).Current.IsSelected
            })
            if ($safeTab.Count -eq 1) {
                foreach ($item in (Get-Items $window)) {
                    if (-not $item.Current.IsOffscreen -and $item.Current.Name -match '^(CandyFolder|0[123]-)') {
                        Write-Output "FIXTURE ITEM: id=$($item.Current.AutomationId) name=$($item.Current.Name) focus=$($item.Current.HasKeyboardFocus)"
                    }
                }
            }
        }
        if ($CloseTestHomeTabRuntimeId) {
            Assert-Window -Foreground
            $tabCondition = [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ControlTypeProperty, [System.Windows.Automation.ControlType]::TabItem)
            $tabs = @($window.FindAll($descendants, $tabCondition))
            $targets = @($tabs | Where-Object { ($_.GetRuntimeId() -join ',') -ceq $CloseTestHomeTabRuntimeId -and $_.Current.Name -in @('Domov','nai-files-acceptance') })
            Assert-Test ($targets.Count -eq 1 -and $tabs.Count -gt 1) 'Explicit test tab identity not found; no tab closed.'
            $close = Find-Id $targets[0] 'CloseButton'
            (Get-Pattern $close ([System.Windows.Automation.InvokePattern]::Pattern)).Invoke()
            [void](Wait-Test 'identified test Home tab removed' {
                @($window.FindAll($descendants, $tabCondition) | Where-Object { ($_.GetRuntimeId() -join ',') -ceq $CloseTestHomeTabRuntimeId }).Count -eq 0
            })
            Write-Output "PASS: closed only explicitly identified test tab $CloseTestHomeTabRuntimeId"
        }
        Save-Screenshot
        Write-Output 'PASS [Inspect]: bounded window inspection complete; absence of a closed dialog is not a failure.'
    }
    'Assistant' {
        Assert-Test ($null -eq (Find-Id $window 'NaiAssistantDialog')) 'An assistant dialog is already open; refusing to take ownership or close it.'
        $button = Wait-Test 'NaiAssistantButton' { Find-Id $window 'NaiAssistantButton' }
        Assert-Test $button.Current.IsEnabled 'Assistant button is disabled.'
        $opened = $false
        $ownedDialog = $null
        $failure = $null
        $expansion = $null
        try {
            (Get-Pattern $button ([System.Windows.Automation.InvokePattern]::Pattern)).Invoke()
            $opened = $true
            $dialog = Wait-Test 'NaiAssistantDialog' { Find-Id $window 'NaiAssistantDialog' }
            $ownedDialog = $dialog
            $controls = @{}
            foreach ($id in $ids) { $controls[$id] = Wait-Test $id { Find-Id $dialog $id } }
            $consent = Get-Pattern $controls.NaiContentConsent ([System.Windows.Automation.TogglePattern]::Pattern)
            Assert-Test ($consent.Current.ToggleState -eq [System.Windows.Automation.ToggleState]::Off) 'Content consent must default to Off.'
            Assert-Test (-not $controls.NaiGenerate.Current.IsEnabled) 'Generate must initially be disabled.'
            Write-Output 'PASS: all assistant IDs present; consent Off; Generate disabled.'
            Assert-Test ($controls.NaiOperation.Current.ControlType -eq [System.Windows.Automation.ControlType]::ComboBox) 'NaiOperation must be a combo box.'
            Assert-Test ($controls.NaiModel.Current.ControlType -eq [System.Windows.Automation.ControlType]::ComboBox) 'NaiModel must be a combo box.'
            $expansion = Get-Pattern $controls.NaiOperation ([System.Windows.Automation.ExpandCollapsePattern]::Pattern)
            $expansion.Expand()
            $count = Wait-Test 'at least 11 operation choices owned by NaiOperation' {
                $choices = @{}
                foreach ($item in (Get-Items $controls.NaiOperation)) { $choices[($item.GetRuntimeId() -join ',')] = $true }
                # WinUI popup peers can be siblings of the combo. Accept only peers
                # whose SelectionContainer is this combo, still inside this window.
                foreach ($item in (Get-Items $window)) {
                    $selection = $null
                    if ($item.TryGetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern, [ref]$selection)) {
                        $container = $selection.Current.SelectionContainer
                        if ($null -ne $container -and [System.Windows.Automation.Automation]::Compare($container, $controls.NaiOperation)) {
                            $choices[($item.GetRuntimeId() -join ',')] = $true
                        }
                    }
                }
                if ($choices.Count -ge 11) { return $choices.Count }
            }
            $expansion.Collapse()
            $expansion = $null
            Assert-Test ($consent.Current.ToggleState -eq [System.Windows.Automation.ToggleState]::Off) 'Inspecting choices changed consent.'
            Assert-Test (-not $controls.NaiGenerate.Current.IsEnabled) 'Inspecting choices enabled Generate.'
            Write-Output "PASS: operation choices=$count; no selection, model, pairing, or generation action performed."
            Save-Screenshot
        } catch { $failure = $_ }
        finally {
            if ($null -ne $expansion) {
                try { $expansion.Collapse() } catch { Write-Warning "Could not collapse operation popup: $($_.Exception.Message)" }
            }
            if ($opened) {
                try {
                    Assert-Window
                    $dialog = Find-Id $window 'NaiAssistantDialog'
                    if ($null -ne $dialog) {
                        Assert-Test ($null -ne $ownedDialog -and [System.Windows.Automation.Automation]::Compare($dialog, $ownedDialog)) 'Cannot confirm ownership of the current dialog; leaving it untouched.'
                        $close = Find-Id $dialog 'CloseButton'
                        Assert-Test ($null -ne $close -and $close.Current.ControlType -eq [System.Windows.Automation.ControlType]::Button -and $close.Current.IsEnabled) 'Dialog-scoped CloseButton is unavailable; no other close mechanism will be used.'
                        (Get-Pattern $close ([System.Windows.Automation.InvokePattern]::Pattern)).Invoke()
                        [void](Wait-Test 'assistant dialog to close' { $null -eq (Find-Id $window 'NaiAssistantDialog') })
                        Write-Output 'PASS: closed only NaiAssistantDialog.CloseButton.'
                    }
                } catch {
                    if ($null -eq $failure) { $failure = $_ }
                    else { Write-Warning "Dialog cleanup also failed: $($_.Exception.Message)" }
                }
            }
        }
        if ($null -ne $failure) { throw $failure }
        Write-Output 'PASS [Assistant]: acceptance checks complete.'
    }
    { $_ -in @('Fuzzy','Prepare') } {
        if ($FocusFiles) { [NaiFilesAcceptance.Native]::FocusWindow($windowHandle) }
        Assert-Window -Foreground
        Assert-Test ($null -eq (Find-Id $window 'NaiAssistantDialog')) 'Close the assistant dialog before a separate Fuzzy run.'
        $tabCondition = [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::ControlTypeProperty, [System.Windows.Automation.ControlType]::TabItem)
        $tabsBefore = $window.FindAll($descendants, $tabCondition).Count
        $fixtureTabs = @($window.FindAll($descendants, $tabCondition) | Where-Object { $_.Current.Name -ceq $fixture.Name })
        Assert-Test ($fixtureTabs.Count -le 1) 'Multiple fixture tabs; refusing an ambiguous selection.'
        Assert-Test (-not $UseLoadedFixture -or $fixtureTabs.Count -eq 1) '-UseLoadedFixture requires the existing fixture tab; it never creates a tab.'
        if ($fixtureTabs.Count -eq 1) {
            $selection = Get-Pattern $fixtureTabs[0] ([System.Windows.Automation.SelectionItemPattern]::Pattern)
            if (-not $selection.Current.IsSelected) { $selection.Select() }
            [void](Wait-Test 'existing fixture tab selected' { $selection.Current.IsSelected })
            Write-Output "PASS: reused fixture tab runtime=$($fixtureTabs[0].GetRuntimeId() -join ','); tabs=$tabsBefore"
        } elseif ($ReuseTestHomeTabRuntimeId) {
            $testHome = @($window.FindAll($descendants, $tabCondition) | Where-Object {
                ($_.GetRuntimeId() -join ',') -ceq $ReuseTestHomeTabRuntimeId -and $_.Current.Name -ceq 'Domov'
            })
            Assert-Test ($testHome.Count -eq 1) 'Exact authorized test Home tab not found.'
            $selection = Get-Pattern $testHome[0] ([System.Windows.Automation.SelectionItemPattern]::Pattern)
            if (-not $selection.Current.IsSelected) { $selection.Select() }
            [void](Wait-Test 'test Home tab selected' { $selection.Current.IsSelected })
            Write-Output "PASS: reused explicit test Home tab $ReuseTestHomeTabRuntimeId"
        } else {
            Assert-Test $NewFixtureTab.IsPresent 'No uniquely named fixture tab. Explicit -NewFixtureTab is required to create one.'
            Send-FilesKey 0x54 $true # Ctrl+T
            [void](Wait-Test 'new Files tab' {
                Assert-Window -Foreground
                $window.FindAll($descendants, $tabCondition).Count -gt $tabsBefore
            })
        }
        if ($fixtureTabs.Count -eq 0) {
            Write-Output 'INFO: sending Ctrl+L to selected fixture tab'
            Send-FilesKey 0x4C $true # Ctrl+L
            $address = Wait-Test 'focused Files address editor' { Get-FocusedEditor 'Path' }
            Write-Output "INFO: path mode focused; name=$($address.Current.Name)"
            Set-Editor $address $FixturePath 'Path'
        }
        # Establish all three fixture peers before searching; this also prevents
        # treating the old unfiltered accented filename as a successful search.
        [void](Wait-Test 'all synthetic fixture entries in the selected folder' {
            Assert-Window
            $names = @((Get-Items $window) | Where-Object { -not $_.Current.IsOffscreen } | ForEach-Object { $_.Current.Name })
            $present = 0
            foreach ($file in $fixtureEntries) {
                if (@($names | Where-Object { Test-FixtureRow $_ $file }).Count -gt 0) { $present++ }
            }
            $present -eq $fixtureEntries.Count
        })
        Write-Output "PASS: fixture listing contains all $($fixtureEntries.Count) expected entries before search."
        if ($Group -eq 'Prepare') {
            Write-Output 'PASS [Prepare]: controlled fixture directory is ready; no search or document open performed.'
            break
        }
        # MainPage intentionally gives textbox input precedence over global
        # shortcuts. Move focus to the selected fixture tab before Ctrl+F.
        $selectedTab = @($window.FindAll($descendants, $tabCondition) | Where-Object {
            (Get-Pattern $_ ([System.Windows.Automation.SelectionItemPattern]::Pattern)).Current.IsSelected
        })
        Assert-Test ($selectedTab.Count -eq 1) 'Cannot identify the selected fixture tab.'
        if ($FocusFiles) { [NaiFilesAcceptance.Native]::FocusWindow($windowHandle) }
        Assert-Window -Foreground
        $selectedTab[0].SetFocus()
        [void](Wait-Test 'fixture tab keyboard focus before search shortcut' { $selectedTab[0].Current.HasKeyboardFocus })
        Send-FilesKey 0x46 $true # Ctrl+F
        $search = Wait-Test 'focused Files search-mode editor (NaiSearchHint)' { Get-FocusedEditor 'Search' }
        Write-Output "PASS: search mode confirmed by UIA placeholder=$($search.Current.Name); runtime=$($search.GetRuntimeId() -join ',')"
        Set-Editor $search 'zlutoucky' 'Search'
        [void](Wait-Test 'filtered result containing Žluťoučký with nonmatching fixtures removed' {
            Assert-Window -Foreground
            $names = @((Get-Items $window) | Where-Object { -not $_.Current.IsOffscreen } | ForEach-Object { $_.Current.Name })
            $match = @($names | Where-Object { Test-FixtureRow $_ $accented[0] }).Count -gt 0
            foreach ($file in $otherFixtures) {
                if (@($names | Where-Object { Test-FixtureRow $_ $file }).Count -gt 0) { return $false }
            }
            return $match
        })
        Write-Output "PASS: result=$($accented[0].Name); excluded=$($otherFixtures.Name -join ', ')"
        Save-Screenshot
        Write-Output 'PASS [Fuzzy]: zlutoucky matched the expected Žluťoučký list/data item; synthetic test tab left open.'
    }
}
