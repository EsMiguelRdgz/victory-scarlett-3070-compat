# Read-only observations. The physical worker embeds this script and runs it under its workload lease.
$ErrorActionPreference = 'Stop'
$issues = [Collections.Generic.List[string]]::new()
$settings = Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\GraphicsDrivers'
$level = if ($null -eq $settings.TdrLevel) {3} else {[int]$settings.TdrLevel}
$delay = if ($null -eq $settings.TdrDelay) {2} else {[int]$settings.TdrDelay}
$debugMode=if ($null -eq $settings.TdrDebugMode) {2} else {[int]$settings.TdrDebugMode}
Write-Output "TdrLevel=$level TdrDelay=$delay TdrDebugMode=$debugMode (absent values use Windows defaults)"
if ($debugMode -ne 2 -or $level -ne 3 -or $delay -le 0 -or $delay -gt 5) {$issues.Add('TDR recovery level or delay outside admission limits')}
$drivers = @(Get-CimInstance Win32_VideoController | Select-Object Name,PNPDeviceID,DriverVersion)
$drivers | ConvertTo-Json -Compress
if (!@($drivers | Where-Object { $_.Name -eq 'NVIDIA GeForce RTX 3070' -and $_.DriverVersion -and $_.PNPDeviceID -like 'PCI\VEN_10DE*' }).Count) {$issues.Add('RTX driver identity unavailable')}
$boot=(Get-CimInstance Win32_OperatingSystem).LastBootUpTime
$since=($boot,(Get-Date).AddDays(-7) | Sort-Object | Select-Object -First 1)
Write-Output "boot=$($boot.ToUniversalTime().ToString('o')) events_since=$($since.ToUniversalTime().ToString('o'))"
foreach ($provider in 'Microsoft-Windows-Kernel-Power','Microsoft-Windows-WHEA-Logger','Display') {
    $filter=@{LogName='System';ProviderName=$provider;StartTime=$since}
    if ($provider -eq 'Microsoft-Windows-Kernel-Power') {$filter.Id=41}
    if ($provider -eq 'Display') {$filter.Id=4101}
    try {$events=@(Get-WinEvent -FilterHashtable $filter -ErrorAction Stop)}
    catch {if ($_.FullyQualifiedErrorId -notlike 'NoMatchingEventsFound*') {throw}; $events=@()}
    Write-Output "$provider count=$($events.Count)"
    foreach ($ev in $events) {
        Write-Output "event=$($ev.Id) record=$($ev.RecordId) time=$($ev.TimeCreated.ToUniversalTime().ToString('o'))"
        if ($provider -eq 'Microsoft-Windows-Kernel-Power' -and "$($ev.RecordId)" -ceq $env:M2H_ACCEPTED_SHUTDOWN_RECORD) {continue}
        $issues.Add("stability investigation required for $provider record $($ev.RecordId)")
    }
}
$workerPid=if ($env:M2H_WORKER_PID) {[int]$env:M2H_WORKER_PID} else {-1}
foreach ($p in Get-Process -Name victory,'victory_shader-*' -ErrorAction SilentlyContinue) {
    if ($p.Id -ne $workerPid) {$issues.Add("competing process $($p.ProcessName) PID $($p.Id)")}
}
# Conservative across adapters when a target LUID is unavailable to this standalone observation.
for ($sample=0;$sample -lt 2;$sample++) {
    $engines=@(Get-CimInstance Win32_PerfFormattedData_GPUPerformanceCounters_GPUEngine)
    if (!$engines.Count) {$issues.Add('GPU engine telemetry unavailable'); break}
    $active=@($engines | Where-Object {[double]$_.UtilizationPercentage -gt 0})
    Write-Output "engine_sample=$sample engines=$($engines.Count) active=$($active.Count)"
    foreach ($engine in $active) {
        if ($engine.Name -notmatch "^pid_${workerPid}_") {$issues.Add("active engine $($engine.Name) usage=$($engine.UtilizationPercentage)")}
    }
    if (!$sample) {Start-Sleep -Seconds 1}
}
foreach ($issue in $issues) {Write-Output "REFUSE $issue"}
if ($issues.Count) {exit 3}
Write-Output 'PREFLIGHT_PASS'
