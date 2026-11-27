#requires -Version 7.0
[CmdletBinding(DefaultParameterSetName='Warp')]
param(
    [Parameter(Mandatory,ParameterSetName='Physical')][switch]$Physical,
    [Parameter(Mandatory,ParameterSetName='Physical')][ValidatePattern('^[0-9A-Fa-f]{16}$')][string]$AdapterLuid,
    [Parameter(Mandatory,ParameterSetName='Physical')][ValidatePattern('^[0-9A-Fa-f]{4}$')][string]$DeviceId,
    [Parameter(Mandatory,ParameterSetName='Physical')][ValidatePattern('^[0-9A-Fa-f]{64}$')][string]$WorkerSha256
)
$ErrorActionPreference='Stop'
if ($Physical -and $env:VICTORY_TEST_HARDWARE_GPU -cne '1') {
    throw 'Physical validation requires separate owner authorization and VICTORY_TEST_HARDWARE_GPU=1.'
}
$root=Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    $target=Join-Path $root 'target/m2h'
    $artifacts = cargo +1.98.1 test --locked -p victory-shader --lib --no-run --target-dir $target --message-format=json-render-diagnostics
    if ($LASTEXITCODE) { throw 'Worker compilation failed' }
    $worker=@($artifacts | ConvertFrom-Json | Where-Object { $_.target.name -eq 'victory_shader' -and $_.profile.test -and $_.executable })
    if ($worker.Count -ne 1) {throw 'Expected exactly one compiled shader test worker'}
    $digest=(Get-FileHash -LiteralPath $worker[0].executable -Algorithm SHA256).Hash
    if ($Physical -and $digest -ne $WorkerSha256) {throw "Worker differs from approved SHA-256 ($digest)"}
    $mode=if ($Physical) {'physical'} else {'warp'}
    $case="emit::host::m2h::${mode}_session"
    $dir=New-Item -ItemType Directory -Path (Join-Path $target ([guid]::NewGuid().ToString()))
    $log=Join-Path $dir 'worker.log'
    $start=[Diagnostics.ProcessStartInfo]::new($worker[0].executable)
    $start.UseShellExecute=$false
    $start.RedirectStandardOutput=$true
    $start.RedirectStandardError=$true
    foreach ($key in @($start.Environment.Keys)) {
        if ($key -match '^(VICTORY_|M2H_|RUST_TEST_)') {[void]$start.Environment.Remove($key)}
    }
    if ($Physical) {
        $start.Environment['VICTORY_TEST_HARDWARE_GPU']='1'
        $start.Environment['M2H_ADAPTER_LUID']=$AdapterLuid
        $start.Environment['M2H_DEVICE_ID']=$DeviceId
    } else {
        $start.Environment['VICTORY_D3D12_WARP']='1'
    }
    foreach ($arg in @($case,'--ignored','--exact','--nocapture','--test-threads=1')) {$start.ArgumentList.Add($arg)}
    Write-Host "Worker evidence: $dir"
    "worker_sha256=$digest mode=$mode" | Set-Content (Join-Path $dir 'session.txt')
    $out=[IO.File]::Create((Join-Path $dir 'harness.log'))
    try {
        $err=[IO.File]::Create($log)
        try {
            $process=[Diagnostics.Process]::Start($start)
            try {
                $stdout=$process.StandardOutput.BaseStream.CopyToAsync($out)
                $stderr=$process.StandardError.BaseStream.CopyToAsync($err)
                if (!$process.WaitForExit(600000)) {throw 'Ten-minute session deadline'}
                $stdout.GetAwaiter().GetResult() | Out-Null
                $stderr.GetAwaiter().GetResult() | Out-Null
                if ($process.ExitCode -ne 0) {throw "Worker exited $($process.ExitCode). See $log"}
            } finally {
                if (!$process.HasExited) {$process.Kill($true); $process.WaitForExit()}
                $process.Dispose()
            }
        } finally {$err.Dispose()}
    } finally {$out.Dispose()}
    $passes=@(Select-String -Path $log -Pattern '^M2H_PASS (.+)$' | ForEach-Object {$_.Matches[0].Groups[1].Value})
    $expected=@('scalar_shift_scc','scalar_minmax_scc','fp16_nan','fp16_rounding','samplers_and_resources','3d_offsets','array_lod')
    if ($passes.Count -ne 7 -or (Compare-Object $passes $expected) -or
        !(Select-String -Quiet -Path (Join-Path $dir 'harness.log') -Pattern 'test result: ok\. 1 passed;') -or
        (Select-String -Quiet -Path $log -Pattern 'VICTORY_UNAVAILABLE|M2H_STOP')) {throw 'Incomplete numerical validation'}
    Write-Host "Passed 7 case groups on $mode. Worker SHA-256 $digest"
} finally {Pop-Location}
