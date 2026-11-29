#requires -Version 7.0
# M4: behavioural mutation check of the adopted upstream corrections.
#
# Each mutant reverts one adopted correction with a single anchored
# replacement. For each one the script builds first (a compile failure is
# reported as such and never counts as a detection), runs the guarding test
# on WARP under a watchdog, reports the outcome, and restores the file
# exactly. It ends with `git diff --quiet`.
#
#   pwsh -NoProfile -File tools/m4/mutate.ps1 -TargetDir target/m4
param(
    [ValidateNotNullOrEmpty()][string]$TargetDir = 'target/m4',
    [int]$WatchdogSeconds = 300,
    [string]$Only = ''
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)

$mutants = @(
    @{ Name = 'MF1 multisampled block-compressed layouts accepted again (5b6955c)'; Crate = 'victory-formats'; File = 'crates/victory-formats/src/texture.rs'
       Old = '                || (d.block == 1' ; New = '                || (true'
       Test = 'texture::tests::bc_formats_reject_multisampled_layouts' },
    @{ Name = 'MF2 block-compressed 1D layouts accepted again (2430804)'; Crate = 'victory-formats'; File = 'crates/victory-formats/src/texture.rs'
       Old = '(d.height == 1 && d.block == 1))'; New = '(d.height == 1))'
       Test = 'texture::tests::bc_1d_layouts_are_rejected' },
    @{ Name = 'MG1 any view within 4 KiB makes its neighbours stale again (71add4c)'; Crate = 'victory-gpu'; File = 'crates/victory-gpu/src/descriptor/host.rs'
       Old = '                .filter(|&(&at, span)| heads_meet(at, span.0, start, end))'; New = '                .filter(|_| true)'
       Test = 'descriptor::host::tests::m4_packed_small_textures_share_no_byte' },
    @{ Name = 'MG2 aliasing barrier on every first upload again (cc3b465, adapted)'; Crate = 'victory-gpu'; File = 'crates/victory-gpu/src/texture.rs'
       Old = '        && crate::pool::may_alias(texture)'; New = '        && (true || crate::pool::may_alias(texture))'
       Test = 'texture::m4_tests::the_first_upload_into_a_committed_copy_closes' },
    @{ Name = 'MG3 a committed texture counted as aliasable'; Crate = 'victory-gpu'; File = 'crates/victory-gpu/src/pool.rs'
       Old = 'unsafe { texture.GetHeapProperties(Some(&raw mut properties), None) }.is_err()'; New = 'unsafe { texture.GetHeapProperties(Some(&raw mut properties), None) }.is_ok()'
       Test = 'pool::tests::only_placed_and_reserved_textures_may_be_aliased' },
    @{ Name = 'MG4 a partial upload keeps the whole-upload fingerprint (aec5c86, adapted)'; Crate = 'victory-gpu'; File = 'crates/victory-gpu/src/descriptor/host.rs'
       Old = "            (w.due, w.looks, w.mapped) = (due, 0, mapped.max(1));`n            w.checked = Default::default();"; New = "            (w.due, w.looks, w.mapped) = (due, 0, mapped.max(1));"
       Test = 'descriptor::host::tests::m4_a_partial_upload_forgets_the_whole_upload_fingerprint' },
    @{ Name = 'MG5 a stale read-back entry is kept, not replaced (c8f0856)'; Crate = 'victory-gpu'; File = 'crates/victory-gpu/src/host.rs'
       Old = '            Some(entry) if !entry.fresh() => {'; New = '            Some(entry) if false && !entry.fresh() => {'
       Test = 'list::tests::a_rewritten_back_texture_after_reuse_is_read_back' },
    @{ Name = 'MS1 the sample mask is not applied at draws (0938dd9)'; Crate = 'victory-gpu'; File = 'crates/victory-gpu/src/draw.rs'
       Old = '        (pixels != 0xf).then_some(pixels)'; New = '        (false && pixels != 0xf).then_some(pixels)'
       Test = 'draw::m4_sample_mask_tests::m4_the_sample_mask_keeps_pixels_by_their_sample_zero_bit' },
    @{ Name = 'MS2 the masked pixel program does not discard (0938dd9)'; Crate = 'victory-shader'; File = 'crates/victory-shader/src/emit/lower.rs'
       Old = '        if self.s.pixel && PIXEL_MASK.get() {'; New = '        if false && self.s.pixel && PIXEL_MASK.get() {'
       Test = 'emit::tests::a_pixel_mask_draws_only_its_pixels_of_each_quad' },
    @{ Name = "MS3 the pixel mask's code collides with USER_BVH_EMPTY (upstream's 0x108)"; Crate = 'victory-shader'; File = 'crates/victory-shader/src/emit/shader.rs'
       Old = 'pub const USER_PIXEL_MASK: u32 = 0x10A;'; New = 'pub const USER_PIXEL_MASK: u32 = 0x108;'
       Test = 'emit::shader::m4_user_code_tests::m4_user_data_codes_are_distinct' },
    @{ Name = 'MW1 a wave64 mask restored from split scalar copies is not recovered (9b1cb45)'; Crate = 'victory-shader'; File = 'crates/victory-shader/src/structure.rs'
       Old = "        if self.p.wave64 {`n            let source = (self.move_source(k.0), self.move_source(k.1));"; New = "        if false && self.p.wave64 {`n            let source = (self.move_source(k.0), self.move_source(k.1));"
       Test = 'structure::tests::split_scalar_copies_across_a_branch_preserve_both_words_of_a_wave64_mask' }
)

function Read-Exact([string]$path) { [IO.File]::ReadAllText($path) }
function Write-Exact([string]$path, [string]$text) { [IO.File]::WriteAllText($path, $text, [Text.UTF8Encoding]::new($false)) }

$env:VICTORY_D3D12_WARP = '1'
Push-Location $root
try {
    foreach ($m in $mutants) {
        if ($Only -and -not $m.Name.StartsWith("$Only ")) { continue }
        $path = Join-Path $root $m.File
        $orig = Read-Exact $path
        $count = ([regex]::Matches($orig, [regex]::Escape($m.Old))).Count
        if ($count -ne 1) { Write-Host "$($m.Name): SKIPPED (anchor found ${count}x)"; continue }
        Write-Exact $path $orig.Replace($m.Old, $m.New)
        try {
            $null = & cargo +1.98.1 test --locked -p $m.Crate --lib --no-run --target-dir $TargetDir 2>&1
            if ($LASTEXITCODE -ne 0) { Write-Host "$($m.Name): COMPILE FAILED (not a detection)"; continue }
            $log = [IO.Path]::GetTempFileName()
            $testArgs = @('+1.98.1', 'test', '--locked', '-p', $m.Crate, '--lib', '--target-dir', $TargetDir, '--', $m.Test, '--exact', '--test-threads=1')
            $proc = Start-Process cargo -ArgumentList $testArgs -NoNewWindow -PassThru -RedirectStandardOutput $log -RedirectStandardError "$log.err"
            if (-not $proc.WaitForExit($WatchdogSeconds * 1000)) {
                $proc | Stop-Process -Force
                $verdict = "compiled; DETECTED (hung past the $WatchdogSeconds s watchdog)"
            } else {
                $out = (Get-Content $log -Raw) + (Get-Content "$log.err" -Raw)
                if ($out -match 'test result: FAILED') {
                    $why = [regex]::Match($out, "(host GPU failure[^\r\n]*|assertion[^\r\n]*|panicked at [^\r\n]*)")
                    $verdict = "compiled; DETECTED: $($why.Value)"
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
