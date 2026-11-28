#requires -Version 7.0
# M3E-V: behavioural mutation check of the integrated synthetic fixtures.
#
# For each mutant: apply it, build the test binary (a compile failure is
# reported as such and never counts as a detection), run the guarding
# integrated production-path fixture on WARP under a watchdog, report the
# panic text, and restore the file exactly. Ends with `git diff --quiet`.
#
#   pwsh -NoProfile -File tools/m3ev/mutate.ps1 -TargetDir target/m3ev
param(
    [ValidateNotNullOrEmpty()][string]$TargetDir = 'target/m3ev',
    [int]$WatchdogSeconds = 300,
    [string]$Only = ''
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$src = Join-Path $root 'crates/victory-gpu/src'
$t = 'descriptor::host::m3ev_tests::'

$mutants = @(
    @{ Name = 'MV1 same-family typeless views refused (M3E-B-R R1 disabled)'; File = 'descriptor/host.rs'
       Old = '        if !typeless && family(view) == family(own) {'
       New = '        if false && !typeless && family(view) == family(own) {'
       Test = "${t}v2_normalized_format_views_read_through_the_production_descriptor" },
    @{ Name = 'MV2 typeless view format passed to the native descriptor (R1 not normalizing)'; File = 'descriptor/host.rs'
       Old = "        if !typeless && family(view) == family(own) {`n            if let Some(format) = format {`n                *format = d.Format;"
       New = "        if !typeless && family(view) == family(own) {`n            if let Some(format) = format {`n                let _ = &format;"
       Test = "${t}v2_normalized_format_views_read_through_the_production_descriptor" },
    @{ Name = 'MV3 relaxed casts refused (sRGB view of UNORM, M3E-B E3)'; File = 'descriptor/host.rs'
       Old = '        && !(crate::resource::cast_allowed(view, own) && casts_typed(texture))'
       New = '        && !(false && crate::resource::cast_allowed(view, own) && casts_typed(texture))'
       Test = "${t}v1_srgb_view_of_a_unorm_texture_decodes" },
    @{ Name = 'MV4 console address modes all clamp (M3E-C)'; File = 'sampler.rs'
       Old = '        1..=5 => D3D12_TEXTURE_ADDRESS_MODE(mode as i32),'
       New = '        1..=5 => D3D12_TEXTURE_ADDRESS_MODE_CLAMP,'
       Test = "${t}v1_array_level_typeless_view_and_samplers_end_to_end" },
    @{ Name = 'MV5 console magnification filter always point (M3E-C)'; File = 'sampler.rs'
       Old = '            linear(self.min) << 4 | linear(self.mag) << 2 | u32::from(self.mip == 2)'
       New = '            linear(self.min) << 4 | linear(0) << 2 | u32::from(self.mip == 2)'
       Test = "${t}v1_array_level_typeless_view_and_samplers_end_to_end" },
    @{ Name = 'MV6 shader-view format refusals counted as typeless (M3E-B counters)'; File = 'descriptor/host.rs'
       Old = "                        super::views::ViewKind::Shader,`n                        super::views::Refusal::Format,"
       New = "                        super::views::ViewKind::Shader,`n                        super::views::Refusal::Typeless,"
       Test = "${t}v2_normalized_format_views_read_through_the_production_descriptor" }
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
