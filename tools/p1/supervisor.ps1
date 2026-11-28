#requires -Version 7.0
# P1: supervisor for the controlled physical synthetic validation (M3E-V §11).
#
# Launches the approved worker (the victory-gpu diagnostics test binary), one
# exact `descriptor::host::p1_tests::*` test per fresh process. It is an
# external, independent watchdog. It kills the worker and stops the whole
# run (no retry, no further process) on any of:
#   - no output for 10 s (the worker prints P1_HEARTBEAT every second);
#   - a process older than 300 s, or a run older than 30 minutes;
#   - private bytes above 2 GiB, sampled from outside every second;
#   - a Windows TDR event (System log, source Display, event 4101) or an
#     nvlddmkm error since the run started;
#   - GPU temperature at or above -StopTemperatureC (nvidia-smi);
#   - the records drive below -MinFreeRunGiB free (and -MinFreeStartGiB to start);
#   - any outcome other than the expected one: P1_STOP, a failed test, a
#     missing P1_BEGIN_OK / P1_END_OK, or an unexpected VICTORY_UNAVAILABLE.
# The worker's own in-process gate and watchdog (crate::host::p1_probe) add
# the 2 s completion timeout, the adapter identity check, the debug-layer
# callback, the video-memory budget and its own 300 s deadline.
#
# Limits may be lowered, never raised.
#
#   WARP self-test (no physical GPU):
#     pwsh -NoProfile -File tools/p1/supervisor.ps1 -Worker <exe> -WorkerSha256 <hex> -SelfTest
#   Physical, only after the operator's approval of SHA, digest, adapter and plan:
#     $env:VICTORY_TEST_HARDWARE_GPU = '1'
#     pwsh -NoProfile -File tools/p1/supervisor.ps1 -Worker <exe> -WorkerSha256 <hex> -Physical `
#         -AdapterLuid <16 hex> -VendorId 10DE -DeviceId 2488 -Phases P1
[CmdletBinding(DefaultParameterSetName = 'SelfTest')]
param(
    [Parameter(Mandatory)][string]$Worker,
    [Parameter(Mandatory)][ValidatePattern('^[0-9A-Fa-f]{64}$')][string]$WorkerSha256,
    [Parameter(Mandatory, ParameterSetName = 'SelfTest')][switch]$SelfTest,
    [Parameter(Mandatory, ParameterSetName = 'Physical')][switch]$Physical,
    [Parameter(Mandatory, ParameterSetName = 'Physical')][ValidatePattern('^[0-9A-Fa-f]{16}$')][string]$AdapterLuid,
    [Parameter(ParameterSetName = 'Physical')][ValidatePattern('^[0-9A-Fa-f]{4}$')][string]$VendorId = '10DE',
    [Parameter(ParameterSetName = 'Physical')][ValidatePattern('^[0-9A-Fa-f]{4}$')][string]$DeviceId = '2488',
    [ValidateSet('P1', 'P2', 'P3')][string[]]$Phases = @('P1', 'P2', 'P3'),
    [ValidateRange(1, 1000)][int]$Rounds = 1000,
    # P2's pass. M3E-V §11 puts the Debug Layer, GBV and DRED on the first
    # pass; with GBV the lifecycle's instrumentation memory exceeds the
    # +512 MiB video-memory budget on WARP (P1 report). The operator decides;
    # no limit changes either way.
    [ValidateSet('validation', 'timing')][string]$LifecyclePass = 'validation',
    [ValidateRange(1, 300)][int]$ProcessSeconds = 300,
    [ValidateRange(1, 30)][int]$TotalMinutes = 30,
    [ValidateRange(1, 10)][int]$HeartbeatSeconds = 10,
    [ValidateRange(1, 3)][int]$TimingProcesses = 3,
    [ValidateRange(40, 90)][int]$StopTemperatureC = 85,
    [ValidateRange(1, 50)][int]$MaxStartUtilization = 20,
    # Free space on the records drive: needed to start, and kept during the run.
    [ValidateRange(10, 1000)][int]$MinFreeStartGiB = 10,
    [ValidateRange(2, 100)][int]$MinFreeRunGiB = 2,
    [string]$OutDir = ''
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$PrivateLimit = 2GB

if ($Physical -and $env:VICTORY_TEST_HARDWARE_GPU -cne '1') {
    throw 'Physical runs require the operator to set VICTORY_TEST_HARDWARE_GPU=1 in this shell.'
}
if ($SelfTest -and $env:VICTORY_TEST_HARDWARE_GPU) {
    throw 'The WARP self-test refuses to run with VICTORY_TEST_HARDWARE_GPU set.'
}

Add-Type -TypeDefinition @'
using System; using System.Collections.Generic; using System.Diagnostics; using System.IO; using System.Threading;
public sealed class P1Runner {
    public readonly Process P; public long LastTicks; public readonly List<string> Lines = new List<string>();
    readonly StreamWriter w; readonly object gate = new object();
    public P1Runner(ProcessStartInfo psi, string log) {
        w = new StreamWriter(log, false, new System.Text.UTF8Encoding(false));
        P = new Process { StartInfo = psi };
        P.OutputDataReceived += (s, e) => On(e.Data, "out");
        P.ErrorDataReceived += (s, e) => On(e.Data, "err");
        P.Start(); LastTicks = DateTime.UtcNow.Ticks;
        P.BeginOutputReadLine(); P.BeginErrorReadLine();
    }
    void On(string d, string stream) {
        if (d == null) return;
        Interlocked.Exchange(ref LastTicks, DateTime.UtcNow.Ticks);
        lock (gate) { w.WriteLine(DateTime.UtcNow.ToString("o") + " " + stream + " " + d); w.Flush(); Lines.Add(d); }
    }
    public double Silent() { return TimeSpan.FromTicks(DateTime.UtcNow.Ticks - Interlocked.Read(ref LastTicks)).TotalSeconds; }
    public void Kill() { try { P.Kill(true); } catch { } }
    public void Finish() { P.WaitForExit(); lock (gate) { w.Flush(); w.Dispose(); } }
    public string[] Snapshot() { lock (gate) { return Lines.ToArray(); } }
}
'@

# ---- The worker: locked against replacement, digest checked ----
$workerPath = (Resolve-Path -LiteralPath $Worker).Path
$lock = [IO.File]::Open($workerPath, 'Open', 'Read', 'Read')
$digest = (Get-FileHash -InputStream $lock -Algorithm SHA256).Hash
if ($digest -ne $WorkerSha256.ToUpperInvariant()) {
    $lock.Dispose()
    throw "Worker digest $digest is not the approved $WorkerSha256"
}

$mode = if ($Physical) { 'physical' } else { 'selftest-warp' }
if (-not $OutDir) { $OutDir = Join-Path $root ("target/p1-runs/" + (Get-Date -Format 'yyyyMMdd-HHmmss') + "-$mode") }
New-Item -ItemType Directory -Force $OutDir | Out-Null
$OutDir = (Resolve-Path -LiteralPath $OutDir).Path
$supLog = Join-Path $OutDir 'supervisor.log'
function Say([string]$text) {
    $line = (Get-Date).ToUniversalTime().ToString('o') + ' ' + $text
    Add-Content -LiteralPath $supLog -Value $line
    Write-Host $text
}

$nvsmi = (Get-Command nvidia-smi -ErrorAction SilentlyContinue).Source
function Gpu-Sample {
    if (-not $nvsmi) { return $null }
    $t = & $nvsmi --query-gpu=temperature.gpu,utilization.gpu,memory.used,power.draw --format=csv,noheader,nounits 2>$null
    if ($LASTEXITCODE -ne 0 -or -not $t) { return $null }
    $f = ($t | Select-Object -First 1).Split(',') | ForEach-Object { $_.Trim() }
    [pscustomobject]@{ temp = [int]$f[0]; util = [int]$f[1]; mem_mib = [int]$f[2]; power_w = $f[3] }
}
$runStart = Get-Date
# Fails closed: "no events" is the only empty answer accepted; any other
# query failure throws, which stops the run.
function Query-Events([hashtable]$filter) {
    try { @(Get-WinEvent -FilterHashtable $filter -ErrorAction Stop) }
    catch {
        if ($_.FullyQualifiedErrorId -match 'NoMatchingEventsFound' -or $_.Exception.Message -match 'No events were found') { @() }
        else { throw "Event Log query failed: $($_.Exception.Message)" }
    }
}
function Driver-Events {
    $e = @()
    $e += Query-Events @{ LogName = 'System'; ProviderName = 'Display'; Id = 4101; StartTime = $runStart }
    # The NVIDIA kernel driver's errors (Xid and the like); a missing
    # provider on this machine counts as no events.
    $e += Query-Events @{ LogName = 'System'; ProviderName = 'nvlddmkm'; Level = 1, 2; StartTime = $runStart }
    $e
}

function Free-GiB { [math]::Round((Get-PSDrive -Name (Split-Path -Qualifier $OutDir).TrimEnd(':')).Free / 1GB, 1) }

# ---- Preflight of this run ----
if ((Free-GiB) -lt $MinFreeStartGiB) { throw "Only $(Free-GiB) GiB free on the records drive (need $MinFreeStartGiB GiB)" }
try { Get-WinEvent -LogName System -MaxEvents 1 -ErrorAction Stop | Out-Null } catch { throw "System event log not readable: $($_.Exception.Message)" }
$g0 = Gpu-Sample
if ($Physical) {
    if (-not $g0) { throw 'nvidia-smi telemetry is unavailable' }
    $u = @(1..3 | ForEach-Object { (Gpu-Sample).util; Start-Sleep -Milliseconds 500 })
    if (($u | Measure-Object -Maximum).Maximum -gt $MaxStartUtilization) { throw "GPU busy before the run (utilization $($u -join ', ') %)" }
}
Say "P1 supervisor mode=$mode worker=$workerPath sha256=$digest phases=$($Phases -join ',') rounds=$Rounds lifecycle_pass=$LifecyclePass limits: process=${ProcessSeconds}s total=${TotalMinutes}min heartbeat=${HeartbeatSeconds}s private=2GiB stop_temp=${StopTemperatureC}C"
if ($g0) { Say "GPU at start: $($g0.temp) C, $($g0.util) %, $($g0.mem_mib) MiB, $($g0.power_w) W" }

# ---- The plan ----
$t = 'descriptor::host::p1_tests::'
function Case($phase, $test, $pass, $envs = @{}, $expect = 'pass', $allowUnavailable = $null, $seconds = $ProcessSeconds, $stopTemp = $null) {
    [pscustomobject]@{ phase = $phase; test = "$t$test"; pass = $pass; env = $envs; expect = $expect; allow = $allowUnavailable; seconds = $seconds; stopTemp = $stopTemp }
}
$plan = [Collections.Generic.List[object]]::new()
$aniso = 'no anisotropic point-mip filter \(D3D12_OPTIONS19\)'
if ($Phases -contains 'P1') {
    foreach ($n in 'p1_m3ev_i1', 'p1_m3ev_v2', 'p1_m3ev_i2', 'p1_m3ev_i3', 'p1_m3ec_c3_filtering', 'p1_m3ec_c3_border', 'p1_m3ec_c3_mips', 'p1_m3ec_c3_comparison', 'p1_m3ec_c2_normalized') {
        $plan.Add((Case 'P1' $n 'validation'))
    }
    $plan.Add((Case 'P1' 'p1_m3ec_c2_aniso' 'validation' @{} 'pass' $aniso))
}
if ($Phases -contains 'P2') {
    $left = $Rounds
    while ($left -gt 0) {
        $batch = [Math]::Min(200, $left)
        $plan.Add((Case 'P2' 'p1_lifecycle' $LifecyclePass @{ P1_ROUNDS = "$batch" }))
        $left -= $batch
    }
}
if ($Phases -contains 'P3') {
    foreach ($i in 1..$TimingProcesses) {
        $plan.Add((Case 'P3' 'p1_timing' 'timing' $(if ($SelfTest) { @{ P1_N = '2000' } } else { @{} })))
    }
}
if ($SelfTest) {
    # Each case must end exactly as expected; otherwise the self-test fails.
    $plan.Add((Case 'N1 WARP switch refused' 'p1_m3ev_i1' 'validation' @{ VICTORY_D3D12_WARP = '1' } 'stop:software adapter'))
    $plan.Add((Case 'N2 physical without authorization' 'p1_m3ev_i1' 'validation' @{ P1_MODE = 'physical'; P1_VENDOR_ID = '10DE'; P1_DEVICE_ID = '2488'; P1_ADAPTER_LUID = '0000000000000001' } 'stop:requires VICTORY_TEST_HARDWARE_GPU=1'))
    $plan.Add((Case 'N3 completion stall' 'p1_selftest_stall' 'validation' @{} 'stop:completion timeout'))
    $plan.Add((Case 'N4 debug-layer error' 'p1_selftest_debug_error' 'validation' @{} 'stop:D3D12 debug layer error'))
    $plan.Add((Case 'N5 device removal' 'p1_selftest_remove_device' 'validation' @{} 'stop:device removed'))
    $plan.Add((Case 'N6 numerical mismatch' 'p1_selftest_mismatch' 'validation' @{} 'failed:deliberate'))
    $plan.Add((Case 'N7 in-process deadline' 'p1_selftest_sleep' 'validation' @{ P1_SELFTEST_SLEEP_S = '8'; P1_PROCESS_SECONDS = '3' } 'stop:process watchdog'))
    $plan.Add((Case 'N8 heartbeat loss' 'p1_selftest_sleep' 'validation' @{ P1_SELFTEST_SLEEP_S = '20'; P1_SELFTEST_MUTE = '1' } 'killed:heartbeat'))
    $plan.Add((Case 'N9 supervisor deadline' 'p1_selftest_sleep' 'validation' @{ P1_SELFTEST_SLEEP_S = '12' } 'killed:deadline' $null 5))
    $plan.Add((Case 'N10 private-bytes budget' 'p1_lifecycle' 'validation' @{ P1_ROUNDS = '60'; P1_PRIVATE_LIMIT_MIB = '64' } 'stop:private bytes'))
    $plan.Add((Case 'N10b private bytes during a run' 'p1_lifecycle' 'timing' @{ P1_ROUNDS = '200'; P1_PRIVATE_LIMIT_MIB = '340' } 'stop:private bytes'))
    # Needs the GPU at 40 C or more (it idles near 47 C here).
    $plan.Add((Case 'N14 GPU temperature' 'p1_selftest_sleep' 'validation' @{ P1_SELFTEST_SLEEP_S = '6' } 'killed:GPU temperature' $null $ProcessSeconds 40))
    $plan.Add((Case 'N11 video-memory budget' 'p1_selftest_video_memory' 'validation' @{ P1_VRAM_GROWTH_MIB = '1' } 'stop:local video memory'))
    $plan.Add((Case 'N12 timing pass with the debug layer' 'p1_timing' 'timing' @{ VICTORY_D3D12_DEBUG = '1' } 'stop:runs without diagnostics'))
    # The finding behind -LifecyclePass, reproduced: GBV's lifecycle growth trips the budget.
    $plan.Add((Case 'F1 GBV lifecycle vs video-memory budget' 'p1_lifecycle' 'validation' @{ P1_ROUNDS = '200' } 'stop:local video memory'))
    $plan.Add((Case 'N13 limit above the hard limit' 'p1_m3ev_i1' 'validation' @{ P1_FENCE_MS = '2001' } 'stop:outside 1..=2000'))
}
Say "plan: $($plan.Count) processes"

# ---- Run ----
$results = [Collections.Generic.List[object]]::new()
$failed = $false
$index = 0
foreach ($c in $plan) {
    $index++
    if (((Get-Date) - $runStart).TotalMinutes -ge $TotalMinutes) { Say "STOP total run limit before process $index"; $failed = $true; break }
    $psi = [Diagnostics.ProcessStartInfo]::new($workerPath)
    $psi.UseShellExecute = $false
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.WorkingDirectory = $root
    foreach ($k in @($psi.Environment.Keys)) { if ($k -match '^(VICTORY_|P1_|RUST_TEST_|RUST_BACKTRACE)') { [void]$psi.Environment.Remove($k) } }
    $psi.Environment['P1_MODE'] = $mode
    $psi.Environment['P1_PASS'] = $c.pass
    if ($Physical) {
        $psi.Environment['VICTORY_TEST_HARDWARE_GPU'] = '1'
        $psi.Environment['P1_ADAPTER_LUID'] = $AdapterLuid
        $psi.Environment['P1_VENDOR_ID'] = $VendorId
        $psi.Environment['P1_DEVICE_ID'] = $DeviceId
    }
    if ($c.pass -eq 'validation') {
        $psi.Environment['VICTORY_D3D12_DEBUG'] = '1'
        $psi.Environment['VICTORY_D3D12_GBV'] = '1'
        $psi.Environment['VICTORY_D3D12_DRED'] = '1'
    }
    foreach ($k in $c.env.Keys) { $psi.Environment[$k] = $c.env[$k] }
    foreach ($a in @($c.test, '--exact', '--ignored', '--nocapture', '--test-threads=1')) { $psi.ArgumentList.Add($a) }
    $name = '{0:D2}-{1}' -f $index, ($c.test -replace '^.*::', '')
    $log = Join-Path $OutDir "$name.log"
    $tele = Join-Path $OutDir "$name.telemetry.csv"
    'utc,private_mib_external,working_mib_external,gpu_temp_c,gpu_util,gpu_mem_mib' | Set-Content -LiteralPath $tele
    $started = Get-Date
    $r = [P1Runner]::new($psi, $log)
    $killed = $null
    $lastSample = [datetime]::MinValue
    $lastSlow = [datetime]::MinValue
    try {
    while (-not $r.P.HasExited) {
        Start-Sleep -Milliseconds 100
        $now = Get-Date
        if ($r.Silent() -gt $HeartbeatSeconds) { $killed = "heartbeat: no output for $HeartbeatSeconds s" }
        elseif (($now - $started).TotalSeconds -gt $c.seconds) { $killed = "deadline: process older than $($c.seconds) s" }
        elseif (($now - $runStart).TotalMinutes -gt $TotalMinutes) { $killed = "deadline: run older than $TotalMinutes min" }
        if (-not $killed -and ($now - $lastSample).TotalSeconds -ge 1) {
            $lastSample = $now
            try { $r.P.Refresh(); $priv = $r.P.PrivateMemorySize64; $ws = $r.P.WorkingSet64 } catch { $priv = 0; $ws = 0 }
            if ($priv -gt $PrivateLimit) { $killed = "private bytes $([math]::Round($priv / 1MB)) MiB above 2 GiB (external)" }
            $gs = $null
            if (($now - $lastSlow).TotalSeconds -ge 2) {
                $lastSlow = $now
                $gs = Gpu-Sample
                $stopTemp = if ($c.stopTemp) { $c.stopTemp } else { $StopTemperatureC }
                if (-not $gs -and $Physical) { $killed = 'GPU telemetry (nvidia-smi) unavailable' }
                elseif ($gs -and $gs.temp -ge $stopTemp) { $killed = "GPU temperature $($gs.temp) C (stop at $stopTemp C)" }
                if ((Free-GiB) -lt $MinFreeRunGiB) { $killed = "records drive below $MinFreeRunGiB GiB free" }
                $ev = @(Driver-Events)
                if ($ev.Count -gt 0) { $killed = "driver event: $($ev[0].ProviderName) $($ev[0].Id) at $($ev[0].TimeCreated)" }
            }
            '{0},{1:F1},{2:F1},{3},{4},{5}' -f $now.ToUniversalTime().ToString('o'), ($priv / 1MB), ($ws / 1MB), $gs.temp, $gs.util, $gs.mem_mib | Add-Content -LiteralPath $tele
        }
        if ($killed) { $r.Kill(); break }
    }
    } catch {
        # A supervisor failure (an Event Log query, say) never leaves the worker running.
        $r.Kill(); $r.Finish(); $lock.Dispose()
        Say "STOP: supervisor error during process ${index}: $($_.Exception.Message). The worker was killed."
        throw
    }
    $r.Finish()
    $lines = $r.Snapshot()
    $text = $lines -join "`n"
    $stopLine = $lines | Where-Object { $_ -match 'P1_STOP (.+)$' } | Select-Object -First 1
    $unavailable = $lines | Where-Object { $_ -match 'VICTORY_UNAVAILABLE' } | Select-Object -First 1
    $outcome =
        if ($killed) { "killed:$killed" }
        elseif ($stopLine) { 'stop:' + ($stopLine -replace '^.*P1_STOP ', '') }
        elseif ($text -match 'test result: FAILED') {
            $panic = $lines | Where-Object { $_ -match 'panicked at|assertion|deliberate' } | Select-Object -First 3
            'failed:' + ($panic -join ' | ')
        }
        elseif ($r.P.ExitCode -eq 0 -and $text -match 'P1_BEGIN_OK' -and $text -match 'P1_END_OK' -and $text -match 'test result: ok\. 1 passed') {
            if ($unavailable) { "unavailable:$unavailable" } else { 'pass' }
        }
        else { "unknown: exit $($r.P.ExitCode)" }
    $ok = switch -Regex ($c.expect) {
        '^pass$' { $outcome -eq 'pass' -or ($c.allow -and $outcome -match '^unavailable:' -and $outcome -match $c.allow) }
        '^(stop|failed|killed):(.+)$' { $outcome.StartsWith($Matches[1] + ':') -and $outcome.Contains($Matches[2]) }
    }
    # A refused process must not have reached the adapter.
    if ($ok -and $c.phase -match '^N(1|2|12|13) ' -and $text -match 'P1_ADAPTER') { $ok = $false; $outcome += ' (reached the adapter)' }
    if ($ok -and $c.phase -match '^N5 ' -and $text -notmatch 'P1_DRED') { $ok = $false; $outcome += ' (no DRED summary)' }
    $seconds = ((Get-Date) - $started).TotalSeconds
    $results.Add([pscustomobject]@{ index = $index; phase = $c.phase; test = $c.test; pass = $c.pass; expect = $c.expect; outcome = $outcome; ok = $ok; seconds = [math]::Round($seconds, 2); exit = $r.P.ExitCode; log = "$name.log" })
    Say ('{0,2} {1,-38} {2,-22} {3,6:F1}s {4} {5}' -f $index, $c.phase, ($c.test -replace '^.*::', ''), $seconds, $(if ($ok) { 'OK  ' } else { 'FAIL' }), $outcome)
    if (-not $ok) { $failed = $true; Say "STOP: process $index ended '$outcome', expected '$($c.expect)'. No further process is started."; break }
}
$lock.Dispose()

# ---- Records ----
$events = @(Driver-Events)
$summary = [ordered]@{
    schema = 1; mode = $mode; worker = $workerPath; worker_sha256 = $digest; phases = $Phases; rounds = $Rounds; lifecycle_pass = $LifecyclePass
    started_utc = $runStart.ToUniversalTime().ToString('o'); ended_utc = (Get-Date).ToUniversalTime().ToString('o')
    limits = [ordered]@{ process_s = $ProcessSeconds; total_min = $TotalMinutes; heartbeat_s = $HeartbeatSeconds; private_bytes = $PrivateLimit; stop_temp_c = $StopTemperatureC; in_process = 'fence 2000 ms, video memory +512 MiB, private 2 GiB, round-50 growth 64 MiB, process 300 s' }
    driver_events = $events.Count; result = $(if ($failed) { 'FAIL' } else { 'PASS' }); processes = $results
}
$summary | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath (Join-Path $OutDir 'summary.json')
$hashes = Get-ChildItem -LiteralPath $OutDir -File | Where-Object Name -ne 'hashes.txt' | Sort-Object Name |
    ForEach-Object { '{0}  {1}' -f (Get-FileHash $_.FullName -Algorithm SHA256).Hash.ToLowerInvariant(), $_.Name }
$hashes | Set-Content -LiteralPath (Join-Path $OutDir 'hashes.txt')
Say "result: $($summary.result) ($($results.Count) of $($plan.Count) processes run). Records: $OutDir"
if ($failed) { exit 1 }
