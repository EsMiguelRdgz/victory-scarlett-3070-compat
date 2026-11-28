# Scarlett — Physical RTX 3070 Synthetic Validation Independent Review Record

Preserves the independent acceptance audit of the controlled physical NVIDIA GeForce RTX 3070 (`10DE:2488`, LUID `0x0000AF11`, driver `610.88`) synthetic correctness (**P1**) and bounded lifecycle stability (**P2**) validation phase prior to integration into `integration/m2-validated-candidate`.

## 1. Exact Audited References & Source Integrity

- **Repository:** `EsMiguelRdgz/victory-scarlett-3070-compat` (private)
- **Integration baseline:** `integration/m2-validated-candidate` at `5900b6a770356c06aeed7100572a7b6574980c82` (verified ancestor)
- **Physical validation branch:** `claude/p1-r-anisotropic-fixture`
- **Approved candidate head:** `c21bea6c776b61f415e59c4392f23db6511216a4`
- **Validated test-only worker source:** `47a2c8e75d0ae977ecd8a23aa7877ef3690dd1b2`
- **Frozen worker reference:** `victory_gpu-p1-47a2c8e75d0a.exe`, SHA-256 `F97F995CC3183E8898E90C8CF1CDED9A81856D1241FA8648C94C7C1A7D4A6F78` (supplied digest; verified under read lock by `supervisor.ps1` at execution time)
- **Supervisor (`tools/p1/supervisor.ps1`):** Unchanged since `227071c72878129640e974ecbed082fb14d44a1b`, independently verified SHA-256 `bcf7b13c260eb66e1180481c0dbee93669d93be072eeadbc47e9b4e429cf2a54`.
- **Production implementation changes:** **Zero.** All `crates/` changes between `5900b6a7` and `c21bea6c` are strictly test-only (`#[cfg(all(test, windows))]` modules `p1_probe.rs`, `p1_tests.rs`, `m3ec_tests.rs`, `m3ev_tests.rs`, and 5-line test-only module declarations in `host.rs` and `descriptor/host.rs`).

## 2. Supplied Physical RTX 3070 Evidence Summary

- **Physical P1 Run 2 (`docs/p1-physical-run-2.md`, Debug Layer + GBV + DRED):**
  - **10/10** physical numerical fixtures passed (all 4 M3E-V integrated texture fixtures + all 6 M3E-C sampler fixtures).
  - **0** workload Debug Layer errors or warnings; **0** device removals or driver resets; peak GPU temperature **52 °C**.
  - **Exact sampler reference conformance: 32/36.** All four deviations are documented and confined to `0x55` (anisotropic linear-mip) at quarter LODs (`0.25 → 1.0`, `1.75 → 3.0`, under both `SampleLevel` and `SampleGrad`), while `0x55` blended exactly (`1.5`, `2.5`) at midpoints and `0x15` (standard trilinear) and `0x01` conformed `100%` at all LODs.
- **Physical P2 Run 1 (`docs/p2-physical-run-1.md`, Debug Layer + GBV + DRED):**
  - **45** numerically exact rounds (`0–44`) with `0` Debug Layer errors, followed by an in-process memory-budget stop at round 45 when local video memory reached `560.1 MiB` (`> 16.4 + 512 MiB` budget) after `+64 MiB/round` steps starting at round 41.
- **Physical P2 Run 2 (`docs/p2-physical-run-2-timing.md`, documented protocol amendment `-LifecyclePass timing`):**
  - **1,000/1,000** numerically exact rounds across 5 independent fresh processes × 200 rounds.
  - Local video memory plateau: **235.6 MiB** (flat from round 1 through round 199).
  - Post-release local video memory: **205.0 MiB** (`-30.6 MiB` after 70 retiring submissions).
  - Private committed memory growth after warmup (round 50 to round 199): **no more than 0.3 MiB** (`344.1–345.5 → 344.4–345.5 MiB`, post-release `340.4–341.5 MiB`).
  - **Zero** device removals or driver resets; peak GPU temperature **52 °C**.

## 3. Protocol Amendment, Memory Attribution & Coverage Boundaries

- **Timing-mode coverage boundary:** P2 Run 2 (`-LifecyclePass timing`) lacks **Debug Layer**, **GBV**, and **DRED** coverage for rounds `45–999` (Debug Layer + GBV + DRED covered P1 Run 2 and P2 Run 1 rounds `0–44`). All numerical assertions, memory budgets, completion timeouts, watchdogs, temperature limits, and driver-event checks remained armed.
- **Memory growth conclusion:** **No sustained workload memory growth was observed in the bounded timing-mode test.** The `+64 MiB/round` memory growth observed in P2 Run 1 is absent in timing mode.
- **Diagnostic attribution boundary:** Because P2 Run 1 enabled Debug Layer, GBV, and DRED together and P2 Run 2 disabled all three together, diagnostic memory growth attribution remains **configuration-specific**; the individual diagnostic component responsible has **not** been conclusively isolated.

## 4. Remaining Limitations & Deferred Phases

- **P3** (hardware timing/performance benchmarks) and **M2H** remain deferred.
- **Actual runtime rendering, title workloads, shader-translator / draw-path execution, and FPS remain unverified.**
- The mechanism behind the four `0x55` quarter-LOD deviations on the RTX 3070 (`32/36` reference conformance) is documented and unconfirmed (no driver settings were inspected or altered).
- `TD-M3EB-3` physical null-UAV creation behavior remains untested (preflight `CheckFeatureSupport` confirmed `R11G11B10_FLOAT` typed UAV support only).
- The single `1,023 MiB` WARP benchmark transient did not occur on the RTX 3070 (`peak commit <= 345.9 MiB` in P2 Run 2) and remains not reproduced / unresolved on WARP.
- Inherited Clippy `-D warnings` CI debt remains deferred.

## 5. Final Verdict

**ACCEPT WITH NON-BLOCKING NOTES** — Planned physical RTX 3070 synthetic correctness (P1) and bounded lifecycle stability (P2) validation is complete and accepted for integration into `integration/m2-validated-candidate`.
