#requires -Version 7.0
# M3D-V integration gate: mutation check of the M3D-R and M3D-V regressions.
#
# Re-introduces each corrected defect in turn, runs the regression that guards
# it on WARP under a per-run watchdog, and restores the file exactly. A mutant
# is DETECTED when its test fails or hangs past the watchdog. Ends by checking
# that the working tree matches HEAD again (`git diff --quiet`).
#
#   pwsh -NoProfile -File tools/m3dv/mutate.ps1 -TargetDir target/m3dv
#
# Results of the gate run: docs/m3d-integration.md.
param(
    [ValidateNotNullOrEmpty()][string]$TargetDir = 'target/m3dv',
    [int]$WatchdogSeconds = 240
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$src = Join-Path $root 'crates/victory-gpu/src'

$mutants = @(
    # --- M3D-V fixes ---
    @{ Name = 'V1 fetch waits only on landed flights (Finding 1 reverted)'; File = 'host.rs'
       Old = "        direct_queue.Signal(direct_sync, sent)?;`n        copy_queue.Wait(direct_sync, sent)?;`n"
       New = "        let _ = (direct_queue, direct_sync);`n"
       Test = 'm3dr_tests::m3dv_1_relay_fetch_waits_for_previously_dispatched_direct_write' },
    @{ Name = 'V2 later groups not re-ordered (Finding 2 reverted)'; File = 'host.rs'
       Old = "            if i > 0 {`n                // M3D-V Finding 2"
       New = "            if false && i > 0 {`n                // M3D-V Finding 2"
       Test = 'm3dr_tests::m3dv_2_multi_group_submission_orders_subsequent_groups_behind_relay_fetch' },
    @{ Name = 'V3a registration never times out (Finding 3 reverted)'; File = 'texture/ahead.rs'
       Old = "        if elapsed >= timeout {`n"
       New = "        if false && elapsed >= timeout {`n"
       Test = 'texture::ahead::tests::m3dv_3a_registered_times_out_boundedly_when_pending_never_registers' },
    @{ Name = 'V3b CAS loser turned down (Finding 3 reverted)'; File = 'texture/ahead.rs'
       Old = "            return registered(&copy).map(Taken::Known).or_else(turned_down);`n"
       New = "            return turned_down();`n"
       Test = 'texture::ahead::tests::m3dv_3b_competing_claim_cas_loser_joins_pending_job' },
    @{ Name = 'V3c ClaimGuard disarmed (no LISTED on a failed staging)'; File = 'texture/ahead.rs'
       Old = "    let mut guard = ClaimGuard { copy: &copy, armed: true };`n"
       New = "    let mut guard = ClaimGuard { copy: &copy, armed: false };`n"
       Test = 'texture::ahead::tests'; Prefix = $true },
    # --- M3D-R fixes ---
    @{ Name = 'R1 lossy wrapper in alias'; File = 'texture.rs'
       Old = "    let before = crate::list::ensure_state(list, source, COPY_SOURCE);`n"
       New = "    let before = crate::list::ensure_state(list, source, COPY_SOURCE);`n    let before: Vec<(u32, u32)> = if before.len() == 1 && before[0].0 == u32::MAX { before } else { Vec::new() };`n"
       Test = 'm3dr_tests::p1_alias_copies_a_source_left_in_mixed_states' },
    @{ Name = 'R2 twin sync from legacy mirror'; File = 'host.rs'
       Old = "                let real = texture.subresource_states.lock().unwrap_or_else(|e| e.into_inner()).clone();`n"
       New = "                let real = crate::resource::SubresourceStates::Uniform(texture.state.load(Ordering::Relaxed));`n"
       Test = 'resource::tests::a_twin_copy_moves_each_plane_from_its_own_state' },
    @{ Name = 'R3 ahead published before ExecuteCommandLists'; File = 'texture/ahead.rs'
       Old = "            let list = self.list.cast()?;`n"
       New = "            publish_pending(jobs, &self.fence, value);`n            let list = self.list.cast()?;`n"
       Test = 'texture::ahead::tests::a_batch_failing_before_submission_publishes_nothing_and_reverts' },
    @{ Name = 'R4 unregistered PENDING taken as idle'; File = 'texture/ahead.rs'
       Old = "    copy.ahead.load(Acquire) == PENDING || way.iter().any(|(serial, _)| *serial == copy.serial)`n"
       New = "    way.iter().any(|(serial, _)| *serial == copy.serial)`n"
       Test = 'texture::ahead::tests::a_claimed_upload_not_yet_registered_is_waited_for' },
    @{ Name = 'R5 invalid index taken as ALL'; File = 'host.rs'
       Old = "        if !all && subresource >= count {`n"
       New = "        if false && !all && subresource >= count {`n"
       Test = 'm3dr_tests::p1_an_invalid_subresource_index_is_rejected' }
)

function Read-Exact([string]$path) { [IO.File]::ReadAllText($path) }
function Write-Exact([string]$path, [string]$text) { [IO.File]::WriteAllText($path, $text, [Text.UTF8Encoding]::new($false)) }

$env:VICTORY_D3D12_WARP = '1'
Push-Location $root
try {
    foreach ($m in $mutants) {
        $path = Join-Path $src $m.File
        $orig = Read-Exact $path
        $count = ([regex]::Matches($orig, [regex]::Escape($m.Old))).Count
        if ($count -ne 1) { Write-Host "$($m.Name): SKIPPED (anchor found ${count}x)"; continue }
        Write-Exact $path $orig.Replace($m.Old, $m.New)
        try {
            $testArgs = @('+1.98.1', 'test', '--locked', '-p', 'victory-gpu', '--lib', '--target-dir', $TargetDir, '--', $m.Test)
            if (-not $m.Prefix) { $testArgs += '--exact' }
            $testArgs += '--test-threads=1'
            $log = [IO.Path]::GetTempFileName()
            $proc = Start-Process cargo -ArgumentList $testArgs -NoNewWindow -PassThru -RedirectStandardOutput $log -RedirectStandardError "$log.err"
            if (-not $proc.WaitForExit($WatchdogSeconds * 1000)) {
                $proc | Stop-Process -Force
                Get-Process victory_gpu-* -ErrorAction SilentlyContinue | Stop-Process -Force
                $verdict = "DETECTED (hung past the $WatchdogSeconds s watchdog)"
            } else {
                $out = (Get-Content $log -Raw) + (Get-Content "$log.err" -Raw)
                $verdict = if ($out -match 'could not compile') { 'COMPILE ERROR' }
                    elseif ($out -match 'test result: FAILED') { 'DETECTED (test failed)' }
                    else { 'NOT DETECTED' }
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
