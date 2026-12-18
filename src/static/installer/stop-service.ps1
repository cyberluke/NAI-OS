param([Parameter(Mandatory = $true)][string]$InstallDir)

$ErrorActionPreference = 'Stop'
$servicePath = [IO.Path]::GetFullPath((Join-Path $InstallDir 'nai-os-service.exe'))
$running = @(Get-CimInstance -ClassName Win32_Process -Filter "Name = 'nai-os-service.exe'" | ForEach-Object {
    if (-not $_.ExecutablePath) { throw "Cannot determine ownership of service process $($_.ProcessId); refusing to replace locked files." }
    if ([StringComparer]::OrdinalIgnoreCase.Equals($_.ExecutablePath, $servicePath)) {
        Get-Process -Id $_.ProcessId -ErrorAction SilentlyContinue
    }
})
if ($running.Count -eq 0) { exit 0 }

# Keep handles to the installation's actual processes and await their exit;
# acknowledging a Stop request does not mean the executable is unlocked yet.
if (Test-Path -LiteralPath $servicePath) {
    $start = [Diagnostics.ProcessStartInfo]::new()
    $start.FileName = $servicePath
    $start.Arguments = 'stop'
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $request = [Diagnostics.Process]::Start($start)
    try {
        if (-not $request.WaitForExit(5000)) {
            try { $request.Kill() } catch [InvalidOperationException] { }
            if (-not $request.WaitForExit(5000)) { throw 'The stop request process did not exit.' }
        }
    } finally { $request.Dispose() }
}

foreach ($process in $running) {
    try {
        if (-not $process.WaitForExit(15000)) {
            Write-Error "NAI OS Service did not stop; installation files were left intact. PID: $($process.Id)"
            exit 1
        }
    } catch [InvalidOperationException] {
        # The process exited before WaitForExit could acquire its handle.
    } finally {
        $process.Dispose()
    }
}
exit 0
