#requires -Version 7.0
# M3E-C: behavioural mutation check of the sampler regressions.
#
# For each mutant: apply it, build the test binary (a compile failure is
# reported as such and never counts as a detection), run the guarding
# production-path test on WARP under a watchdog, report the panic text, and
# restore the file exactly. Ends with `git diff --quiet`.
#
#   pwsh -NoProfile -File tools/m3ec/mutate.ps1 -TargetDir target/m3ec
param(
    [ValidateNotNullOrEmpty()][string]$TargetDir = 'target/m3ec',
    [int]$WatchdogSeconds = 300,
    [string]$Only = ''
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$src = Join-Path $root 'crates/victory-gpu/src'
$t = 'descriptor::host::m3ec_tests::'

$mutants = @(
    @{ Name = 'MS1 anisotropic samplers always linear-mip (D2)'; File = 'sampler.rs'
       Old = '            if self.mip != 2 && aniso_point_mip { 0x54 } else { 0x55 }'
       New = '            if false && self.mip != 2 && aniso_point_mip { 0x54 } else { 0x55 }'
       Test = "${t}c2_anisotropic_point_mip_selects_the_nearest_level" },
    @{ Name = 'MS2 D3D12-layout samplers not normalized at all (D1)'; File = 'sampler.rs'
       Old = '    normalize(&mut desc, aniso_point_mip());'
       New = '    let _ = aniso_point_mip;'
       Test = "${t}c2_out_of_range_d3d12_samplers_are_normalized" },
    @{ Name = 'MS3 address modes not normalized (D1)'; File = 'sampler.rs'
       Old = '        if !(1..=5).contains(&a.0) {'
       New = '        if false && !(1..=5).contains(&a.0) {'
       Test = "${t}c2_out_of_range_d3d12_samplers_are_normalized" },
    @{ Name = 'MS4 filter encodings not checked (D1)'; File = 'sampler.rs'
       Old = '    if f >> 9 != 0 || !(basic || aniso) {'
       New = '    if false && (f >> 9 != 0 || !(basic || aniso)) {'
       Test = "${t}c2_out_of_range_d3d12_samplers_are_normalized" },
    @{ Name = 'MS5 anisotropy not clamped (D1)'; File = 'sampler.rs'
       Old = '    if aniso && !(1..=16).contains(&d.MaxAnisotropy) {'
       New = '    if false && aniso && !(1..=16).contains(&d.MaxAnisotropy) {'
       Test = "${t}c2_out_of_range_d3d12_samplers_are_normalized" },
    @{ Name = 'MS6 bias not clamped (D1)'; File = 'sampler.rs'
       Old = '    if bias.to_bits() != d.MipLODBias.to_bits() {'
       New = '    if false && bias.to_bits() != d.MipLODBias.to_bits() {'
       Test = "${t}c2_out_of_range_d3d12_samplers_are_normalized" },
    @{ Name = 'MS7 LOD bounds not normalized (D1)'; File = 'sampler.rs'
       Old = '    if min.to_bits() != d.MinLOD.to_bits() || max.to_bits() != d.MaxLOD.to_bits() {'
       New = '    if false && (min.to_bits() != d.MinLOD.to_bits() || max.to_bits() != d.MaxLOD.to_bits()) {'
       Test = "${t}c2_out_of_range_d3d12_samplers_are_normalized" },
    @{ Name = 'MS8 console border colour dropped (existing behaviour)'; File = 'sampler.rs'
       Old = '            BorderColor: self.border,'
       New = '            BorderColor: [0.0; 4],'
       Test = "${t}c3_border_colour_components" },
    @{ Name = 'MS9 console mip-none no longer clamps to MinLOD (existing behaviour)'; File = 'sampler.rs'
       Old = "        let max_lod = if self.mip == 0 {`n            min_lod`n        } else {"
       New = "        let max_lod = if false && self.mip == 0 {`n            min_lod`n        } else {"
       Test = "${t}c3_mip_selection_lod_bounds_and_bias" },
    @{ Name = 'MS10 console comparison reduction dropped (existing behaviour)'; File = 'sampler.rs'
       Old = '            _ => u32::from(compares),'
       New = '            _ => u32::from(compares && false),'
       Test = "${t}c3_comparison_and_reduction" }
)

function Read-Exact([string]$path) { [IO.File]::ReadAllText($path) }
function Write-Exact([string]$path, [string]$text) { [IO.File]::WriteAllText($path, $text, [Text.UTF8Encoding]::new($false)) }

$env:VICTORY_D3D12_WARP = '1'
Push-Location $root
try {
    foreach ($m in $mutants) {
        if ($Only -and -not $m.Name.StartsWith("$Only ")) { continue }
        $path = Join-Path $src $m.File
        $orig = Read-Exact $path
        $count = ([regex]::Matches($orig, [regex]::Escape($m.Old))).Count
        if ($count -ne 1) { Write-Host "$($m.Name): SKIPPED (anchor found ${count}x)"; continue }
        Write-Exact $path $orig.Replace($m.Old, $m.New)
        try {
            $build = & cargo +1.98.1 test --locked -p victory-gpu --lib --no-run --target-dir $TargetDir 2>&1
            if ($LASTEXITCODE -ne 0) { Write-Host "$($m.Name): COMPILE FAILED (not a detection)"; continue }
            $log = [IO.Path]::GetTempFileName()
            $testArgs = @('+1.98.1', 'test', '--locked', '-p', 'victory-gpu', '--lib', '--target-dir', $TargetDir, '--', $m.Test, '--exact', '--test-threads=1')
            $proc = Start-Process cargo -ArgumentList $testArgs -NoNewWindow -PassThru -RedirectStandardOutput $log -RedirectStandardError "$log.err"
            if (-not $proc.WaitForExit($WatchdogSeconds * 1000)) {
                $proc | Stop-Process -Force
                Get-Process victory_gpu-* -ErrorAction SilentlyContinue | Stop-Process -Force
                $verdict = "compiled; DETECTED (hung past the $WatchdogSeconds s watchdog)"
            } else {
                $out = (Get-Content $log -Raw) + (Get-Content "$log.err" -Raw)
                if ($out -match 'test result: FAILED') {
                    $panic = [regex]::Match($out, "panicked at ([^\r\n]+)\r?\n([^\r\n]*)")
                    $verdict = "compiled; DETECTED: $($panic.Groups[1].Value) :: $($panic.Groups[2].Value)"
                } elseif ($out -match '1 passed') { $verdict = 'compiled; NOT DETECTED' }
                else { $verdict = 'compiled; UNKNOWN (see log)' }
            }
            Remove-Item $log, "$log.err" -ErrorAction SilentlyContinue
            Write-Host "$($m.Name): $verdict"
        } finally {
            Write-Exact $path $orig
        }
    }
    git diff --quiet
    if ($LASTEXITCODE -eq 0) { Write-Host 'source restored exactly' } else { throw 'SOURCE NOT RESTORED' }
} finally {
    Remove-Item Env:VICTORY_D3D12_WARP -ErrorAction SilentlyContinue
    Pop-Location
}
