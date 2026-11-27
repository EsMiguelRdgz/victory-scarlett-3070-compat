# CPU-only regression cases for the read-only physical admission policy.
# Each fixture runs in a new shell. The worker embeds only the real preflight.
param([string]$Fixture)
$ErrorActionPreference='Stop'
if ($Fixture) {
    function Get-ItemProperty {
        [pscustomobject]@{TdrLevel=if ($Fixture -eq 'disabled') {0} else {3}
            TdrDelay=if ($Fixture -eq 'long-delay') {6} else {2}
            TdrDebugMode=if ($Fixture -eq 'ignore-timeouts') {1} else {2}}
    }
    function Get-CimInstance($ClassName) {
        switch ($ClassName) {
            'Win32_VideoController' {[pscustomobject]@{Name='NVIDIA GeForce RTX 3070';DriverVersion='fixture';PNPDeviceID='PCI\VEN_10DE&DEV_0000'}}
            'Win32_OperatingSystem' {[pscustomobject]@{LastBootUpTime=(Get-Date).AddHours(-2)}}
            'Win32_PerfFormattedData_GPUPerformanceCounters_GPUEngine' {
                if ($Fixture -ne 'no-engines') {[pscustomobject]@{Name='pid_444_test';UtilizationPercentage=[int]($Fixture -eq 'active-engine')}}
            }
            default {throw 'Unexpected telemetry query'}
        }
    }
    function Get-WinEvent($FilterHashtable, $ErrorAction) {
        if ($FilterHashtable.ProviderName -eq 'Microsoft-Windows-Kernel-Power') {
            [pscustomobject]@{Id=41;RecordId=if ($Fixture -eq 'new-shutdown') {2} else {1};TimeCreated=Get-Date}
        }
        if ($Fixture -eq 'hardware-error' -and $FilterHashtable.ProviderName -eq 'Microsoft-Windows-WHEA-Logger') {
            [pscustomobject]@{Id=18;RecordId=3;TimeCreated=Get-Date}
        }
    }
    function Get-Process($Name,$ErrorAction) {
        if ($Fixture -eq 'victory-running') {[pscustomobject]@{Id=444;ProcessName='victory'}}
    }
    function Start-Sleep($Seconds) {}
    $env:M2H_ACCEPTED_SHUTDOWN_RECORD='1'
    $env:M2H_WORKER_PID='999'
    & (Join-Path $PSScriptRoot 'm2h-preflight.ps1')
    exit $LASTEXITCODE
}
$cases=[ordered]@{
    clean='PREFLIGHT_PASS';disabled='TDR recovery';'long-delay'='TDR recovery';'ignore-timeouts'='TDR recovery'
    'new-shutdown'='record 2';'hardware-error'='record 3';'active-engine'='active engine'
    'no-engines'='telemetry unavailable';'victory-running'='competing process'
}
foreach ($case in $cases.Keys) {
    $result=& pwsh -NoProfile -File $PSCommandPath -Fixture $case 2>&1
    $want=if ($case -eq 'clean') {0} else {3}
    if ($LASTEXITCODE -ne $want -or !(($result -join [char]10).Contains($cases[$case]))) {
        throw "Unexpected decision for $case ($LASTEXITCODE): $result"
    }
    Write-Output "PASS $case"
}
