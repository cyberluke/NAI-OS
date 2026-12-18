# Read-only GPU engine attribution. Run once with each monitor's app window active:
# pwsh -File scripts/diagnose-dual-gpu.ps1 -Label Intel -Samples 15 -CsvPath intel.csv
# pwsh -File scripts/diagnose-dual-gpu.ps1 -Label RTX   -Samples 15 -CsvPath rtx.csv
[CmdletBinding()]
param(
 [ValidateRange(1,120)][int]$Samples=15,
 [ValidateRange(1,10)][int]$IntervalSeconds=1,
 [string]$Label="measurement",
 [string]$NamePattern='(?i)code|chatgpt|msedge|electron|nai|browser|cursor',
 [string]$CsvPath
)
$ErrorActionPreference='Stop'
$processes=@{}
Get-CimInstance Win32_Process | Where-Object { $_.Name -match $NamePattern } | ForEach-Object {
 $processes[[int]$_.ProcessId] = [pscustomobject]@{
   Name=$_.Name; Path=$_.ExecutablePath; CommandLine=$_.CommandLine
 }
}
Write-Host ("Snapshot: {0}; samples: {1}; tracked PIDs: {2}" -f $Label,$Samples,$processes.Count)
Write-Host 'Counter values are GPU ENGINE utilization, not total GPU occupancy.'
$observations=[System.Collections.Generic.List[object]]::new()
try {
 $counterSets=Get-Counter -Counter '\GPU Engine(*)\Utilization Percentage' -SampleInterval $IntervalSeconds -MaxSamples $Samples
} catch {
 throw "GPU Engine counter missing (check localized Windows counter names or driver support): $_"
}
foreach($set in $counterSets) {
 foreach($sample in $set.CounterSamples) {
  $name=$sample.InstanceName
  if($name -notmatch '^pid_(?<pid>\d+)_luid_(?<luid>.+?)_phys_(?<physical>\d+)_eng_(?<engine>\d+)_engtype_(?<kind>.+)$') {continue}
  $id=[int]$Matches['pid']
  if(-not $processes.ContainsKey($id)) {continue}
  $observations.Add([pscustomobject]@{
   Label=$Label; Timestamp=$set.Timestamp; Pid=$id; Process=$processes[$id].Name
   AdapterLuid=$Matches['luid']; Physical=$Matches['physical']; Engine=$Matches['kind']
   EngineIndex=$Matches['engine']; UtilizationPct=[math]::Max(0,[double]$sample.CookedValue)
  })
 }
}
$rows=@($observations | Group-Object Pid,AdapterLuid,Physical,Engine | ForEach-Object {
 $one=$_.Group[0]
 $s=$_.Group | Measure-Object -Property UtilizationPct -Average -Maximum
 [pscustomobject]@{
  Label=$Label; Process=$one.Process; Pid=$one.Pid; AdapterLuid=$one.AdapterLuid
  Physical=$one.Physical; Engine=$one.Engine; AveragePct=[math]::Round($s.Average,2)
  PeakPct=[math]::Round($s.Maximum,2); Samples=$s.Count
 }
} | Sort-Object AveragePct -Descending)
$rows | Format-Table -AutoSize
if($CsvPath) {
 $rows | Export-Csv -LiteralPath $CsvPath -NoTypeInformation -Encoding utf8
 Write-Host "Wrote $CsvPath"
}
Get-CimInstance Win32_VideoController | Select-Object Name,PNPDeviceID,DriverVersion | Format-Table -AutoSize
# Adapter LUIDs are not derivable from the Win32_VideoController list ordering.
