# M3E-C — Standard D3D12 sampler and sampling correctness

## Provenance

| Item | Commit |
| --- | --- |
| Integration baseline (verified) | `c32f3113cf805226014ee13e41f00fe4a95cafbf` (PR #12), tree `0a9e515fb564c4148b532a6dacc5cf98e6c1328f` |
| Branch | `claude/m3e-c-sampler-correctness` (isolated worktree, not merged) |
| Source | `c240d0b` (fixes and tests), `393e933` (device check in the fixtures), `825df19` (tools) = **`825df190aa57c4e0a963b842e6bc1682fd974a67`** |
| Report | the commit that adds this file (`git log -1 -- docs/m3e-c-sampler-correctness.md`) |

Scope: discovery finding **E6**. Original synthetic textures, original compute shaders, documented D3D12 rules, WARP only. M3D, M3E-A and M3E-B behaviour is unchanged. No allocation, queue or descriptor-architecture change.

## C1 — Audit

The host makes samplers from three forms of description.

| Path | Where | Audit result |
| --- | --- | --- |
| **Static samplers** (immediate samplers in shader code) | `victory-shader::emit::sampler::StaticSampler::from_words`, `pipeline/host.rs` root signatures | **Correct, unchanged.** Filters are encoded as documented: basic `min<<4 \| mag<<2 \| mip`, reductions `<<7`, anisotropic `0x55`, and anisotropic point mip `0x54` only where `D3D12_OPTIONS19::AnisoFilterWithPointMipSupported` (else `0x55`). Comparison uses get their own slot with the comparison reduction (`filter \| 0x80`). Address modes, LOD and bias come from fixed-point fields, which cannot be NaN. Custom border colours become transparent black, a pre-existing documented shortcut (TD-M3EC-2) |
| **Console dynamic samplers** (`CreateSamplerX`, 27 words) | `sampler::console` → `Fields::host` | **One defect (D2).** Filtering, mip none (`MaxLOD = MinLOD`), comparison (functions 2..=7 make a comparison sampler; never and always are plain), min/max reduction, address modes (out of range → `CLAMP`), bias (NaN → 0, clamped), LOD bounds (finite, `MaxLOD ≥ MinLOD`), anisotropy (1..=16) and the border colour are correct. **D2:** anisotropic filtering always got linear mips (`0x55`), also where the description asks for point (or no) mips and the host has `0x54` |
| **D3D12-layout dynamic samplers** (`CreateSampler`, 13 words) | `View::Sampler` in `descriptor/host.rs::make_twinned` | **Defect (D1).** The title's description reached `CreateSampler` unchecked |

**Confirmation of D1, on WARP.** A probe created each description in its own process and then queried the device:
- **Device removed** (`DXGI_ERROR_INVALID_CALL`, `0x887A0001`):
  - `MaxAnisotropy` 17;
  - `MinLOD` NaN;
  - `MipLODBias` 40;
  - address mode 0, and address mode 9;
  - filter `0x3` (mip field 3);
  - filter `0x200` (reduction field 4).
- **Device survives:**
  - `MaxAnisotropy` 0 on an anisotropic filter;
  - `MaxLOD < MinLOD`;
  - `ComparisonFunc` 0 on a comparison filter;
  - a NaN border colour;
  - the minimum reduction;
  - `0x54`.

WARP reports `AnisoFilterWithPointMipSupported = true` and tiled resources tier 3.

## C2 — Fixes

**D1 — `sampler::d3d12` / `sampler::normalize`.** `View::Sampler` descriptions are brought into the documented D3D12 ranges before `CreateSampler`. Each changed field is counted in `sampler::NORMALIZED` by reason (`sampler::Fix`) and logged once per reason.

| Field | Documented range | Normalization |
| --- | --- | --- |
| `Filter` | Basic encodings (`min`, `mag`, `mip` ∈ {point, linear}), anisotropic `0x55` / `0x54`, each with reduction 0..=3 | An undocumented encoding becomes `MIN_MAG_MIP_POINT`, keeping its reduction when that is valid. `0x54` on a device without it becomes `0x55` (the static samplers' fallback) |
| `MaxAnisotropy` | 1..=16 for anisotropic filters | Clamped (not read otherwise) |
| `AddressU/V/W` | `WRAP`..=`MIRROR_ONCE` (1..=5) | Others become `CLAMP`, as the console path does |
| `MipLODBias` | −16..=15.99 | Clamped; NaN becomes 0 |
| `MinLOD`, `MaxLOD` | Finite, `MaxLOD ≥ MinLOD` | NaN `MinLOD` becomes 0; NaN `MaxLOD` becomes `MinLOD`; ±∞ become ±`FLT_MAX`; `MaxLOD` is raised to `MinLOD` |
| `ComparisonFunc`, `BorderColor` | — | Passed through: WARP accepts the out-of-range values (TD-M3EC-1) |

**D2 — `Fields::host_with`.** An anisotropic console sampler gets `0x54` (anisotropic, point mips) when its mip filter is point or none and `sampler::aniso_point_mip()` (OPTIONS19, asked once) reports it; otherwise `0x55`. This matches the static path.

## C3 — Numerical sampling fixtures

All `descriptor::host::m3ec_tests` fixtures are **full production-path** tests:
- every sampler is made by `HostHeap::make_at` into a host sampler heap, from `View::ConsoleSampler` or `View::Sampler`;
- every texture view is made by `HostHeap::make_at` into a host view heap;
- original compute shaders sample through both descriptor tables, and the results are read back.

Expected values are derived by hand from the D3D12 sampling rules for the synthetic texels. Point sampling and point-mip selection are checked exactly. Linear results are checked to 1/256 of the texel range (D3D12's minimum subtexel precision).

| Test | What it checks (texels → expected) |
| --- | --- |
| `c3_filtering_and_addressing` | 4×1 R32F `10, 20, 30, 40`. Point at u 0.4375 → 20; linear → 22.5. Point at u 1.125 / −0.375 / 1.625 per mode: wrap `10, 30, 30`, mirror `40, 20, 20`, clamp `40, 10, 40`, border (7) `7, 7, 7`, mirror once `40, 20, 40` |
| `c3_border_colour_components` | RGBA32F. Each component of a sample outside the texture is the border colour's (0.25, 0.5, 0.75, 0.125); inside, the texel |
| `c3_mip_selection_lod_bounds_and_bias` | 8×8 RGBA32F, 4 levels holding level + 1. `SampleLevel` LOD 0/2/0.25/1.5/3:<br>- point mips → `1, 3, 1, 3, 4`;<br>- linear mips → `1, 3, 1.25, 2.5, 4`;<br>- `MinLOD 1`, `MaxLOD 2` → `2, 3, 2, 3, 3`;<br>- mip none with `MinLOD 2` → 3 everywhere.<br>Bias through `SampleGrad` (gradients of one texel, LOD 0): bias 2 → 3; bias 2 with `MaxLOD 1` → 2; no bias → 1 |
| `c3_comparison_and_reduction` | 2×1 R32F `0.25, 0.75`, reference 0.5:<br>- point less-or-equal → `0, 1`;<br>- greater → `1, 0`;<br>- linear (PCF) between the texels → 0.5.<br>Minimum reduction between them → 0.25; maximum → 0.75 |
| `c2_anisotropic_point_mip_selects_the_nearest_level` | Anisotropic 8×, LOD 0.25 / 1.75: point mips → `1, 3` (it read `1.25, 2.75` before M3E-C); linear mips → `1.25, 2.75` |
| `c2_out_of_range_d3d12_samplers_are_normalized` | A description at every bound is unchanged and counts nothing. Past them, each case is counted for its own reason, the device survives, and the sampler samples as its normalized form says. Without M3E-C each of these removed the device:<br>- address U 9 or 0 → clamp, 40;<br>- filter `0x3` or reduction 4 → point, wrap, 10;<br>- anisotropy 17;<br>- bias 40;<br>- NaN `MinLOD`.<br>`MaxLOD < MinLOD` is counted |

Decision-level tests in `sampler::tests`:
- `anisotropic_mip_filter_follows_the_description_and_the_capability` covers the no-capability fallback, which WARP, having the filter, cannot reach in production.
- `d3d12_descriptions_are_brought_into_range` covers every bound.

The three existing console tests are unchanged and pass.

## C4 — Behavioural mutations

`pwsh -NoProfile -File tools/m3ec/mutate.ps1 -TargetDir target/m3ec`. Every mutant was **built first (compile exit 0)**, run against its production-path test, its panic text recorded, and the source restored exactly (`git diff --quiet`). A compile failure would be reported as such and not counted; none occurred. No mutant is detected by a test that restates an implementation table.

| Mutant | Detected by (actual assertion) |
| --- | --- |
| MS1 anisotropic samplers always linear-mip (D2) | `anisotropic, point mips, call 0: got 1.25, want 1` |
| MS2 D3D12-layout samplers not normalized (D1) | `the device was removed when the sampler was made` |
| MS3 address modes not normalized (D1) | the same, at the address-mode case |
| MS4 filter encodings not checked (D1) | the same, at the filter case |
| MS5 anisotropy not clamped (D1) | the same, at the anisotropy case |
| MS6 bias not clamped (D1) | the same, at the bias case |
| MS7 LOD bounds not normalized (D1) | the same, at the NaN `MinLOD` case |
| MS8 console border colour dropped (existing behaviour) | `border colour, call 0: got 0, want 0.25` |
| MS9 console mip none no longer clamps to `MinLOD` (existing) | `no mip filter, call 4: got 4, want 3` |
| MS10 console comparison reduction dropped (existing) | `point comparison, less-or-equal, call 1: got 0, want 1` |

10 of 10 were detected behaviourally. MS2–MS7 first failed one step later, at the output buffer, because the device had already been removed. The fixtures now assert that the device survives each sampler as it is made (`393e933`), and those six were re-run against that assertion.

## C5 — Performance

`tools/m3ec/sampler-bench.rs` times `HostHeap::make_at` for valid samplers only: on the baseline an out-of-range description removes the device. It builds unchanged on the baseline `c32f311` and on M3E-C. Release, WARP, 20,000 timed calls after 2,000 warmup, three repetitions per process, three processes per side, each under a 900 s watchdog. Cells are p50 / p95 / p99 in µs, at 0.1 µs timer resolution.

| Case | Baseline | M3E-C |
| --- | ---: | ---: |
| S.1 D3D12-layout linear | 0.10 / 0.20 / 0.20 | 0.10 / 0.20 / 0.20 |
| S.2 D3D12-layout anisotropic | 0.10 / 0.20 / 0.20 | 0.10 / 0.20 / 0.20 |
| S.3 D3D12-layout comparison | 0.10 / 0.20 / 0.20 | 0.10 / 0.20 / 0.20 |
| S.4 console linear | 0.10 / 0.20 / 0.20 | 0.10 / 0.20 / 0.20 |
| S.5 console anisotropic, point mips | 0.10 / 0.20 / 0.20 | 0.10 / 0.20 / 0.20 |
| S.6 console comparison | 0.10 / 0.20 / 0.20 | 0.10 / 0.20 / 0.20 |

There is no measurable difference. These are WARP CPU costs and say nothing about sampler cost or filtering quality on the RTX 3070.

The raw JSONL files stayed local (`target/m3ec-bench`, not committed). SHA-256:
- `base-1`: `1ad4becabbaa4e7e9ffe810da027acfcb9f99ac7ecc250a9e0d5dc61ed1995a9`
- `base-2`: `5737a73bc307154c0c83c8c8224f681eaa2de675fb61037a6796f94df5579ad1`
- `base-3`: `b12732cd0818432b6129bcb8c50750ae1b1d98bf3197ff0461c782bc2e331f43`
- `m3ec-1`: `a89b01c8921c40863ceabffa1b315d799300c496b68553d10316d16751cf5d8f`
- `m3ec-2`: `feb9779370c058e7b1e9f74d38a4ac3213f844b11b2cccc06af30a87fd514b3a`
- `m3ec-3`: `4d65004373c1558d38f5d02f943653cdde38eb9cad816214f214cc189c120fa8`

## Validation

Source `825df190aa57c4e0a963b842e6bc1682fd974a67`, Rust 1.98.1, WARP, serial wrappers (`--test-threads=1`, inherited `VICTORY_*`/`RUST_TEST_*` cleared), each suite under an independent 90-minute `timeout` watchdog. Counts are from each run's `report.json`. A test that printed `VICTORY_UNAVAILABLE` counts as unavailable, not passed. *Unique* is the number of distinct `binary::test` names.

| Suite | Unique | Entered | Executed | Passed | Failed | Ignored | Unavailable | Cargo exit / complete |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| Default (`tools/test-synthetic.ps1 -TargetDir target/m3ec`) | 1,221 | 1,162 | 1,130 | 1,130 | 0 | 59 | 32 | 0 / true |
| All features (`-Diagnostics`) | 1,281 | 1,221 | 1,189 | 1,189 | 0 | 60 | 32 | 0 / true |

Against the integrated baseline (1,122 / 1,181 passed), both suites gained exactly this package's 8 tests: 6 in `descriptor::host::m3ec_tests` and 2 in `sampler::tests`. Ignored and unavailable are unchanged; the benchmark is not compiled into the crate.

| Check | Result |
| --- | --- |
| Targeted: `m3ec_tests` and `sampler::tests` | 11 / 11 passed |
| Asset policy (`xtask policy`, whole tree, after this report) | `asset policy: 413 files ok` |
| `git diff --check c32f311..HEAD` | clean |
| Rustfmt (new fixture file) | applied |
| Clippy (`-p victory-gpu --lib --tests`) | 123 findings, the same set as the baseline `c32f311`, none new |
| Pre-commit policy hook on each commit | ok |

The local reports are `target/m1b-reports/ce359ba4-e8fd-4ac3-aeae-ecf2f44a63d5` (default) and `target/m1b-reports/6141e243-8005-4928-bb65-ad345fba9e8f` (all features); they were not committed.

## Limitations and technical debt

- **Anisotropic footprints are not validated.** The fixtures sample at isotropic footprints, where an anisotropic filter reduces to its mip filter: they show mip selection, not anisotropic quality. Hardware anisotropic quality and filtering precision beyond D3D12's minimums are not observable on WARP and are not claimed.
- **Bias is validated through `SampleGrad` in compute shaders.** Pixel-shader implicit-derivative LOD (`Sample`, `SampleBias`) is not exercised.
- **Min/max reduction is WARP reference behaviour.** Support on other hardware follows the device's capabilities and is not tested here.
- **No Debug Layer.** The D3D12 Debug Layer / `ID3D12InfoQueue` is unavailable on this host. "Device removed" from the WARP probe is the evidence for D1, not validation messages.
- **New debt items** in `docs/technical-debt.md`:
  - TD-M3EC-1: `ComparisonFunc` and `BorderColor` are not normalized.
  - TD-M3EC-2: custom border colours of static samplers.
  - TD-M3EC-3: the replay tool's unnormalized samplers.
- **Unchanged:** TD-M3D-1..7, TD-M3EA-1..5 and TD-M3EB-1..4.
