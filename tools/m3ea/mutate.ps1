#requires -Version 7.0
# M3E-A: mutation check of the view translation, validation and typed-null
# regressions.
#
# Re-introduces each corrected defect (or removes one rule) in turn, runs the
# production-path regression that guards it on WARP under a per-run watchdog,
# and restores the file exactly. A mutant is DETECTED when its test fails or
# hangs past the watchdog. Ends by checking `git diff --quiet`.
#
#   pwsh -NoProfile -File tools/m3ea/mutate.ps1 -TargetDir target/m3ea
#
# Results: docs/m3e-a-view-correctness.md.
param(
    [ValidateNotNullOrEmpty()][string]$TargetDir = 'target/m3ea',
    [int]$WatchdogSeconds = 300,
    # Run only the mutants whose name starts with this (e.g. 'M11').
    [string]$Only = ''
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$src = Join-Path $root 'crates/victory-gpu/src'
$t = 'descriptor::host::m3ea_tests::'

$mutants = @(
    @{ Name = 'M1 2D array views not rebased (E1)'; File = 'descriptor/views.rs'
       Old = "            D3D12_SRV_DIMENSION_TEXTURE2DARRAY => {`n                let t = &mut d.Anonymous.Texture2DArray;`n                shift("
       New = "            D3D12_SRV_DIMENSION_BUFFER => {`n                let t = &mut d.Anonymous.Texture2DArray;`n                shift("
       Test = "${t}e1_a_2d_array_view_of_a_held_copy_reads_the_level_it_names" },
    @{ Name = 'M2 2D array views ask for level 0 (E1)'; File = 'resource.rs'
       Old = '        [_, TEXTURE_2D_VIEW | TEXTURE_2D_ARRAY_VIEW, _, _, first, ..] => first.min(15),'
       New = '        [_, TEXTURE_2D_VIEW, _, _, first, ..] => first.min(15),'
       Test = "${t}e1_a_2d_array_view_asks_for_the_levels_it_starts_at" },
    @{ Name = 'M3 mip ranges not checked (E2)'; File = 'descriptor/views.rs'
       Old = '    need(fits, Refusal::Mips)'
       New = '    need(fits || true, Refusal::Mips)'
       Test = "${t}e2_shader_views_at_and_past_their_bounds" },
    @{ Name = 'M4 slice ranges not checked (E2)'; File = 'descriptor/views.rs'
       Old = "        *size >= 1 && u64::from(first) + u64::from(*size) <= u64::from(s.array),"
       New = "        true,"
       Test = "${t}e2_shader_views_at_and_past_their_bounds" },
    @{ Name = 'M5 planes not checked (E2)'; File = 'descriptor/views.rs'
       Old = '    let fits = plane < s.planes && (s.planes < 2 || reads.is_none_or(|p| p == plane));'
       New = '    let fits = reads.is_none_or(|p| p == plane) || true;'
       Test = "${t}e2_shader_views_at_and_past_their_bounds" },
    @{ Name = 'M6 3D depth ranges not checked (E2)'; File = 'descriptor/views.rs'
       Old = '    need(fits, Refusal::Depth)'
       New = '    need(fits || true, Refusal::Depth)'
       Test = "${t}e2_unordered_views_at_and_past_their_bounds" },
    @{ Name = 'M7 target views not checked (E2)'; File = 'host.rs'
       Old = "                views::refused(views::ViewKind::Target, why, dimension);`n                return None;"
       New = "                let _ = (why, dimension);"
       Test = "${t}e2_target_and_depth_views_at_and_past_their_bounds" },
    @{ Name = 'M8 depth views not checked (E2)'; File = 'host.rs'
       Old = "            views::refused(views::ViewKind::Depth, why, dimension);`n            return None;"
       New = "            let _ = (why, dimension);"
       Test = "${t}e2_target_and_depth_views_at_and_past_their_bounds" },
    @{ Name = 'M9 description-less views of typeless resources not refused (E2)'; File = 'descriptor/views.rs'
       Old = '    need(!s.typeless, Refusal::Typeless)'
       New = '    need(!s.typeless || true, Refusal::Typeless)'
       Test = "${t}e2_target_and_depth_views_at_and_past_their_bounds" },
    @{ Name = 'M10 whole-texture null is 2D (E4)'; File = 'descriptor/host.rs'
       Old = "            return crate::resource::whole_view_words(*r as crate::object::This).map_or(NullKind::Unknown, |w| texture(&w));"
       New = "            let _ = r;`n            return NullKind::Unknown;"
       Test = "${t}e4_typed_null_views_follow_the_declared_dimension" },
    @{ Name = 'M11 typed nulls always RGBA8 (E4)'; File = 'descriptor/host.rs'
       Old = '    desc.Format = if crate::resource::numbers(typed).is_some() { DXGI_FORMAT(typed as i32) } else { DXGI_FORMAT_R8G8B8A8_UNORM };'
       New = "    let _ = typed;`n    desc.Format = DXGI_FORMAT_R8G8B8A8_UNORM;"
       Test = "${t}e4_typed_null_views_follow_the_declared_dimension" }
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
            $testArgs = @('+1.98.1', 'test', '--locked', '-p', 'victory-gpu', '--lib', '--target-dir', $TargetDir, '--', $m.Test, '--exact', '--test-threads=1')
            $log = [IO.Path]::GetTempFileName()
            $proc = Start-Process cargo -ArgumentList $testArgs -NoNewWindow -PassThru -RedirectStandardOutput $log -RedirectStandardError "$log.err"
            if (-not $proc.WaitForExit($WatchdogSeconds * 1000)) {
                $proc | Stop-Process -Force
                Get-Process victory_gpu-* -ErrorAction SilentlyContinue | Stop-Process -Force
                $verdict = "DETECTED (hung past the $WatchdogSeconds s watchdog)"
            } else {
                $out = (Get-Content $log -Raw) + (Get-Content "$log.err" -Raw)
                $verdict = if ($out -match 'could not compile') { 'COMPILE ERROR' }
                    elseif ($out -match 'test result: FAILED' -or $out -match 'process didn''t exit successfully') { 'DETECTED (test failed)' }
                    elseif ($out -match '1 passed') { 'NOT DETECTED' }
                    else { 'UNKNOWN (see log)' }
            }
            Remove-Item $log, "$log.err" -ErrorAction SilentlyContinue
            Write-Host "$($m.Name): $verdict [$($m.Test)]"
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
