# Scarlett M3E-C — Independent Review Record

Preserves the independent source review, production-path numerical verification, behavioral mutation testing, and standardized WARP validation of **M3E-C** prior to integration into `integration/m2-validated-candidate`.

## 1. Exact Reviewed References

- **Repository:** `EsMiguelRdgz/victory-scarlett-3070-compat` (private)
- **Integration baseline:** `integration/m2-validated-candidate` at `c32f3113cf805226014ee13e41f00fe4a95cafbf`
- **Candidate branch:** `claude/m3e-c-sampler-correctness`
- **Approved source commit:** `825df190aa57c4e0a963b842e6bc1682fd974a67`
- **Approved report head:** `cf0cd782670fa57e59ab83057723640947491141`
- **Scope verified:** 7 changed files (`crates/victory-gpu/src/sampler.rs`, `crates/victory-gpu/src/descriptor/host.rs`, `crates/victory-gpu/src/descriptor/m3ec_tests.rs`, `docs/m3e-c-sampler-correctness.md`, `docs/technical-debt.md`, `tools/m3ec/mutate.ps1`, `tools/m3ec/sampler-bench.rs`). M3D, M3E-A, and M3E-B production code is untouched.

## 2. Independently Reproduced Validation Results

All suites were executed serially on D3D12 WARP (`--test-threads=1`, Rust `1.98.1`) in an isolated detached review worktree at `cf0cd782670fa57e59ab83057723640947491141`:

| Suite / Gate | Entered | Executed | Passed | Failed | Ignored | Unavailable | Status |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| Targeted `m3ec_tests` (6 production-path numerical fixtures) | 6 | 6 | 6 | 0 | 0 | 0 | **PASS** |
| Targeted `sampler::tests` (2 new + 3 existing) | 5 | 5 | 5 | 0 | 0 | 0 | **PASS** |
| **Standardized Default WARP** (`tools/test-synthetic.ps1`) | 1,162 | 1,130 | 1,130 | 0 | 59 | 32 | **PASS** |
| **Standardized All-features WARP** (`-Diagnostics`) | 1,221 | 1,189 | 1,189 | 0 | 60 | 32 | **PASS** |
| Asset policy (`xtask policy`) | — | — | — | — | — | — | **PASS** (`413 files ok` at `cf0cd782`) |
| `git diff --check c32f3113..cf0cd782` | — | — | — | — | — | — | **PASS** |

- **11 targeted regression passes** (`6/6` `m3ec_tests` + `5/5` `sampler::tests`) independently reproduced.
- **6 production-path numerical fixtures** (`c3_filtering_and_addressing`, `c3_border_colour_components`, `c3_mip_selection_lod_bounds_and_bias`, `c3_comparison_and_reduction`, `c2_anisotropic_point_mip_selects_the_nearest_level`, `c2_out_of_range_d3d12_samplers_are_normalized`) were verified to create both views and samplers through `HostHeap::make_at` and execute original HLSL compute shaders on WARP, with all hand-derived expected outputs verified against documented D3D12 sampling rules.
- **Capability fallback distinction:** Native WARP executes the `AnisoFilterWithPointMipSupported = true` path; `sampler::tests::anisotropic_mip_filter_follows_the_description_and_the_capability` and `d3d12_descriptions_are_brought_into_range` verify the `false` fallback (`0x54 -> 0x55`) at the decision layer.

## 3. Behavioral Mutation Evidence

- **Implementation-agent mutations (Claude, `tools/m3ec/mutate.ps1`):** **10 of 10 behavioral mutations (`MS1`–`MS10`)** reported detected with compile-before-run verification.
- **Independently reproduced behavioral mutations (4 of 4):** Each mutant was verified to compile cleanly (`cargo test --no-run` exit `0`) before executing its guarding test on WARP, then restored cleanly (`git diff HEAD --quiet`):

| ID | Category | Mutated Defect | Guarding Test | Compile Exit | Test Exit | Verdict |
| --- | --- | --- | --- | ---: | ---: | --- |
| R_M1 | D2 | Force anisotropic console sampler to always use `0x55` | `c2_anisotropic_point_mip_selects_the_nearest_level` | `0` | `101` | **BEHAVIORAL_DETECTED** |
| R_M2 | D1 | Skip `normalize(...)` in `sampler::d3d12` | `c2_out_of_range_d3d12_samplers_are_normalized` | `0` | `101` | **BEHAVIORAL_DETECTED** |
| R_M3 | D1 | Disable `0x54 -> 0x55` capability fallback in `normalize` | `d3d12_descriptions_are_brought_into_range` | `0` | `101` | **BEHAVIORAL_DETECTED** |
| R_M4 | D1 | Disable `MaxAnisotropy` clamp in `normalize` | `c2_out_of_range_d3d12_samplers_are_normalized` | `0` | `101` | **BEHAVIORAL_DETECTED** |

## 4. Benchmark Methodology & Limitations

Reviewed `tools/m3ec/sampler-bench.rs` and the supplied release WARP timings (2,000 warmup + 20,000 timed calls × 3 repetitions × 3 processes, 900 s watchdog, valid samplers only):

- **Result (supplied, not rerun):** `0.10 / 0.20 / 0.20 µs` (p50 / p95 / p99) across all 6 cases (`S.1`–`S.6`) on both baseline `c32f311` and M3E-C — no measurable regression at the benchmark's `0.1 µs` timer resolution.
- **Limitations:** Measures WARP CPU descriptor-creation cost only (not physical GPU sampler cost or filtering quality), and times valid descriptors only because out-of-range D3D12 descriptors remove the WARP device on the baseline.

## 5. Technical Debt & Remaining Limitations

- **Existing M3E-C debt items (non-blocking):**
  - `TD-M3EC-1`: `ComparisonFunc` and `BorderColor` pass-through in `sampler::normalize`.
  - `TD-M3EC-2`: Static samplers with custom border colours fall back to transparent black (`victory-shader::emit::sampler`, pre-existing).
  - `TD-M3EC-3`: `replay::play` creates samplers without `sampler::normalize` (offline replay tool only).
- **New non-blocking observation recorded as `TD-M3EC-4`:**
  - `TD-M3EC-4`: In `sampler::normalize`, invalid `D3D12_FILTER` encodings with `reduction >= 4` (e.g., `0x280`, reduction `5`) mask `(reduction & 3) << 7` (yielding a valid comparison/min/max point filter) rather than resetting invalid reduction bits to standard `0`.
- **Remaining hardware & coverage limitations:**
  - Anisotropic fixtures use isotropic footprints (validating mip selection, not hardware anisotropic footprint quality).
  - `MipLODBias` is validated via compute `SampleGrad`, not pixel-shader implicit derivatives (`Sample` / `SampleBias`).
  - Min/max reduction and `AnisoFilterWithPointMipSupported` reflect WARP capabilities; physical GPU behavior is deferred.
  - D3D12 Debug Layer / `ID3D12InfoQueue` is unavailable on this host.
  - Inherited Clippy `-D warnings` CI failures remain deferred infrastructure debt (zero new warnings introduced by M3E-C).

## 6. Final Verdict

**ACCEPT WITH NON-BLOCKING NOTES**
