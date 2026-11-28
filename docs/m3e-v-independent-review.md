# Scarlett M3E-V — Independent Integrated Validation Review Record

Preserves the independent validation gate review of **M3E-V** and records completion of the planned M3E synthetic graphics correctness milestones (`M3E-A`, `M3E-B`, `M3E-C`, `M3E-V`).

## 1. Exact Reviewed References & Ancestry

- **Repository:** `EsMiguelRdgz/victory-scarlett-3070-compat` (private)
- **Integration baseline:** `integration/m2-validated-candidate` at `f44dee9f92056e8a31281b64f609c595d40605f3` (tree `34c5116555f4b1a52b136f6f68150d8206c5d2a5`, verified ancestor)
- **Candidate branch:** `claude/m3e-v-integrated-validation`
- **Approved validated source commit:** `0334a372c52bf6277857b235a490fc1bf26f52e9` (initial fixture commit `3acdd6710105c46461c8ce867d196e58f5f46caa`)
- **Approved report head:** `9b2c6232e9e997cba753050ae41c9d0d5681091b`
- **Production implementation changes:** **Zero.** Only test fixtures (`crates/victory-gpu/src/descriptor/m3ev_tests.rs`, plus its 5-line `#[cfg(all(test, windows))]` declaration in `descriptor/host.rs`), uncompiled review tools (`tools/m3ev/mutate.ps1`, `tools/m3ev/integrated-bench.rs`), documentation (`docs/m3e-v-integrated-validation.md`), and the debt register (`docs/technical-debt.md`) were modified.
- **Audit of commit `0334a37`:** Confirmed that piping and draining child `stdout`/`stderr` prevents interleaved libtest lines without concealing child failures (`assert!(status.success(), ...)`) or 300 s watchdog timeouts.

## 2. Independent Numerical Validation & TD-M3EB-2 Closure

All five integrated production-path fixtures in `crates/victory-gpu/src/descriptor/m3ev_tests.rs` were independently executed on WARP (`5 passed, 0 failed`, `0.79 s`) and hand-verified against documented D3D12 rules:

1. `v1_array_level_typeless_view_and_samplers_end_to_end` (I1): 2-slice × 3-mip `RGBA8_UNORM` per-subresource upload, `R8G8B8A8_TYPELESS` 2D-array SRV (mip 1, slice 1 = subresource 4) normalized via `HostHeap::make_at`, point/wrap and linear/clamp console samplers, zero refusals.
2. `v2_normalized_format_views_read_through_the_production_descriptor` (V2): `R32_TYPELESS -> R32_FLOAT` (`1.5, -3.25, 0.5, 1024.0` exact) and `R8G8B8A8_TYPELESS -> R8G8B8A8_UNORM` (`0, 60, 120, 180 / 255` exact) read directly through descriptors written by `HostHeap::make_at`; cross-family `R32_TYPELESS` on `RGBA8_UNORM` reads zeros and increments `REFUSED[Refusal::Format]` by `1`.
3. `v1_srgb_view_of_a_unorm_texture_decodes` (I2): `R8G8B8A8_UNORM_SRGB` relaxed cast via `HostHeap::make_at` decodes RGB per IEC 61966-2-1 (`< 1e-3`) while leaving alpha linear (`128/255`), with exact UNORM control.
4. `v1_uav_write_then_srv_read_of_one_level` (I3): UAV write to level 1 (4×4) of `R32_FLOAT` via `HostHeap::make_at`, state transition `UNORDERED -> SHADER_READ` through the production tracker, exact SRV readback `0.5..33.5`, final tracker state `Some(0x40)`.
5. `v3_bounded_create_use_release_cycles` (V3): 200 create/upload/view/sampler/dispatch/readback/release rounds in a watched child process (`300 s` watchdog), exact readback every round, zero refusals/normalizations, device healthy.

- **TD-M3EB-2 disposition:** Independently confirmed **closed** by `v2_normalized_format_views_read_through_the_production_descriptor` (plus I1), guarded by behavioral mutants `MV1` and `MV2`.

## 3. Behavioral Mutation Evidence

- **Implementation-agent mutations (`tools/m3ev/mutate.ps1`):** **6 of 6 behavioral mutations (`MV1`–`MV6`)** reported compiled and detected.
- **Independently reproduced behavioral mutations (5 of 5):** Each mutant compiled cleanly (`compile=0`) before failing with its guarding behavioral assertion, then restored cleanly (`git diff --quiet`):
  - `MV1` (R1 same-family typeless normalization disabled) → `R32_TYPELESS view of R32_FLOAT, value 0: got 0, want 1.5 (±0)`
  - `MV2` (native typeless view passed through) → `device removed making the descriptors`
  - `MV3` (relaxed sRGB cast refused) → `sRGB view, value 0: got 0, want 0.21586053 (±0.001)`
  - `MV4` (console address modes forced to clamp) → `point sampling, wrap, ..., value 4: got 0.72156864, want 0.627451 (±0)`
  - `MV6` (shader-view format refusals counted as `Typeless`) → `assertion left == right failed: and counted`

## 4. Standardized WARP Validation (Independently Reproduced)

Executed serially on D3D12 WARP (`tools/test-synthetic.ps1`, Rust `1.98.1`, `--test-threads=1`):

| Configuration | Entered | Executed | Passed | Failed | Ignored | Unavailable | Status |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| **Default WARP** | 1,167 | 1,135 | 1,135 | 0 | 59 | 32 | **PASS** |
| **All-features WARP (`-Diagnostics`)** | 1,226 | 1,194 | 1,194 | 0 | 60 | 32 | **PASS** |

- `xtask policy`: **PASS** (`418 files ok` at `9b2c6232`).
- `git diff --check f44dee9f..9b2c6232`: **PASS**.

## 5. Stability & Memory-Anomaly Investigation

- **200-round lifecycle test (`v3_bounded_create_use_release_cycles`, reproduced):** `0.43 s`, private bytes `364.5 MiB` at round 50 → `365.0 MiB` at round 200, peak `365.0 MiB` (`+0.5 MiB`).
- **4,500-round WARP memory investigation (`tools/m3ev/integrated-bench.rs`, 3 fresh release processes × 3 repetitions × 500 rounds, under `perf_audit::run_with_watchdog(1200)`):**
  - Private committed memory plateau across all 9 runs: **`380.7–381.9 MiB`** after warm-up.
  - Peak committed memory (`PeakPagefileUsage`): **`410.54 MiB`** maximum across all 3 processes.
  - Peak working set (`PeakWorkingSetSize`): **`193.28 MiB`** maximum.
  - Sustained post-release memory: dropped cleanly to **`365.1–366.6 MiB`** private committed / **`166.6–167.5 MiB`** working set.
- **Classification of original 1,023 MiB observation:** **Not reproduced / unresolved.** Neither a confirmed memory leak nor a dismissed measurement artifact; remains monitored by Section 11's memory budgets during controlled physical synthetic validation.

## 6. Physical Synthetic Protocol Assessment & Technical Debt

- **Protocol review (`docs/m3e-v-integrated-validation.md`, Section 11):** Covers explicit adapter identification (RTX 3070 LUID + driver version + worker digest), bounded original synthetic workloads (`<= 1,000` rounds, `<= 64 MiB` live, `<= 30 min`), device-health monitoring (`GetDeviceRemovedReason`, Debug Layer + GBV + DRED on pass 1, InfoQueue drain), memory budgets (`QueryVideoMemoryInfo <= +512 MiB`, private bytes `<= +64 MiB` growth and `<= 2 GiB`), completion timeouts (`2 s` fence), independent watchdogs (`300 s` child, `30 min` / `10 s` heartbeat supervisor, default Windows TDR monitored via Event Log 4101), clear abort conditions, reproducible hashed telemetry, and strict non-escalation (no title workloads).
- **Precondition note:** Verify that Windows Graphics Tools / D3D12 Debug Layer (`D3D12GetDebugInterface`) is installed on the target physical host prior to pass 1, or explicitly log Debug Layer unavailability as a precondition check.
- **Technical debt:** `TD-M3EB-2` closed; remaining open items (`TD-M3D-1..7`, `TD-M3EA-1..5`, `TD-M3EB-1,3,4`, `TD-M3EC-1..4`) and inherited Clippy CI debt remain accurately tracked and non-blocking for controlled synthetic validation.

## 7. Final Verdicts

- **Final Integration Verdict:** **ACCEPT WITH NON-BLOCKING NOTES**
- **M3E Closure:** Planned synthetic graphics correctness milestones **M3E-A**, **M3E-B** (with **M3E-B-R**), **M3E-C**, and **M3E-V** are complete on WARP.
- **Physical Synthetic Validation Readiness:** **READY FOR SEPARATE AUTHORIZATION OF CONTROLLED PHYSICAL SYNTHETIC VALIDATION** (using the Section 11 protocol in `docs/m3e-v-integrated-validation.md` on the integrated M3E-V commit). This record is **not** authorization to execute physical GPU workloads.
