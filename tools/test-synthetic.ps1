#requires -Version 7.0
param(
    [switch]$Diagnostics,
    [ValidateNotNullOrEmpty()][string]$TargetDir = 'target/m1b-validation'
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$root = Split-Path -Parent $PSScriptRoot
$directory = Join-Path $root "target/m1b-reports/$([guid]::NewGuid())"
New-Item -ItemType Directory $directory | Out-Null
$log = Join-Path $directory 'cargo.log'
Write-Host "Synthetic test log in $log"

$saved = @(Get-ChildItem Env:VICTORY_*, Env:RUST_TEST_*)
Push-Location $root
try {
    foreach ($variable in $saved) { Remove-Item "Env:$($variable.Name)" }
    $env:VICTORY_D3D12_WARP = '1'
    $features = @()
    if ($Diagnostics) { $features += '--all-features' }
    cargo +1.98.1 test --workspace --locked --no-fail-fast --lib --bins --tests @features --target-dir $TargetDir --color never -- --test-threads=1 --show-output --color never *> $log
    $cargoExit = $LASTEXITCODE
} finally {
    Remove-Item Env:VICTORY_D3D12_WARP -ErrorAction SilentlyContinue
    foreach ($variable in $saved) { Set-Item "Env:$($variable.Name)" $variable.Value }
    Pop-Location
}

$suites = [Collections.Generic.List[object]]::new()
$tests = [Collections.Generic.List[object]]::new()
$suite = $null
$current = $null
$pending = $null
# Cargo announces binaries on stderr; libtest writes the harnesses sequentially on stdout.
# The streams can interleave across a harness boundary. Pair them by order within each stream.
foreach ($line in Get-Content $log) {
    if ($line -match '^\s*Running (?:unittests\s+|tests[\\/]).+ \((.+)\)$') {
        $suite = [pscustomobject]@{ binary = Split-Path -Leaf $Matches[1]; complete = $false }
        $suites.Add($suite)
    }
}
$index = 0
$suite = $null
foreach ($line in Get-Content $log) {
    if ($null -eq $suite -and $line -match '^running \d+ tests?$') {
        if ($index -ge $suites.Count) { throw 'Unattributed test harness' }
        $suite = $suites[$index++]
        $rows = @{}
        $current = $null
        $pending = $null
    } elseif ($null -ne $suite -and $null -eq $pending -and $line -match '^test (.+) \.\.\.\s*$') {
        # A helper can inherit stdout between the parent harness printing a
        # test name and printing its result on a separate line.
        $pending = $Matches[1]
    } elseif ($null -ne $pending -and $line -notmatch '^(ok|FAILED|ignored)(?:, .+)?$') {
        continue
    } elseif ($null -ne $suite -and $line -match '^(?:test (.+) \.\.\. )?(ok|FAILED|ignored)(?:, .+)?$') {
        $name = if ($null -ne $pending) { $pending } else { $Matches[1] }
        if (-not $name) { throw "Unattributed test status in $($suite.binary)" }
        $pending = $null
        $status = @{ ok = 'passed'; FAILED = 'failed'; ignored = 'ignored' }[$Matches[2]]
        if ($rows.ContainsKey($name)) { throw "Duplicate result for $name in $($suite.binary)" }
        $row = [pscustomobject]@{ binary = $suite.binary; test = $name; status = $status; reasons = @() }
        $tests.Add($row)
        $rows[$name] = $row
    } elseif ($line -match '^---- (.+) stdout ----$' -and $null -ne $suite) {
        $current = $rows[$Matches[1]]
    } elseif ($line -match '^(failures|successes):$') {
        $current = $null
    } elseif ($null -ne $current -and $line -match '^VICTORY_UNAVAILABLE: (.+)$') {
        $current.reasons += $Matches[1]
        if ($current.status -eq 'passed') { $current.status = 'unavailable' }
    } elseif ($null -ne $suite -and $line -match '^test result: (?:ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored; 0 measured; 0 filtered out;') {
        $passed = [int]$Matches[1]
        $failed = [int]$Matches[2]
        $ignored = [int]$Matches[3]
        $suite.complete = $passed -eq @($rows.Values | Where-Object status -in 'passed','unavailable').Count -and
            $failed -eq @($rows.Values | Where-Object status -eq 'failed').Count -and
            $ignored -eq @($rows.Values | Where-Object status -eq 'ignored').Count
        $current = $null
        $suite = $null
    }
}

$counts = [ordered]@{ passed = 0; failed = 0; ignored = 0; unavailable = 0 }
foreach ($test in $tests) { $counts[$test.status]++ }
$complete = $suites.Count -gt 0 -and @($suites | Where-Object { -not $_.complete }).Count -eq 0
[ordered]@{
    cargoExit = $cargoExit
    complete = $complete
    entered = $counts.passed + $counts.failed + $counts.unavailable
    executed = $counts.passed + $counts.failed
    counts = $counts
    suites = $suites.ToArray()
    tests = $tests.ToArray()
} | ConvertTo-Json -Depth 6 | Set-Content (Join-Path $directory 'report.json')
Write-Host "Passed $($counts.passed), failed $($counts.failed), ignored $($counts.ignored), unavailable $($counts.unavailable)."
if (-not $complete) { throw 'Incomplete test results. Check the raw Cargo log.' }
exit $cargoExit
