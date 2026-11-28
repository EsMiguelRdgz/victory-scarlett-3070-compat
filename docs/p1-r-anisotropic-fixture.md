# P1-R — Targeted remediation of the C2 anisotropic sampler fixture

**Status: ready for a separate physical execution authorization.** The fixture change is test-only and validated on WARP. Eight production mutations were each compiled and each detected. A new frozen worker has been built and has passed the existing WARP self-test, 34 of 34. No physical GPU workload was run.

## 1. Source, worker and supervisor

| | Reference |
| --- | --- |
| Branch | `claude/p1-r-anisotropic-fixture`, from `cc04bf38105ac224708f631128c9a9cea76aa9d5` (P1 run 1 report) |
| Integrated baseline | `5900b6a770356c06aeed7100572a7b6574980c82` |
| **Fixture / worker source** | `47a2c8e75d0ae977ecd8a23aa7877ef3690dd1b2`, tree `b7c45ff593f9390685b0afa59ccbc5bbfe8af9dc` |
| Change | `crates/victory-gpu/src/descriptor/m3ec_tests.rs` only: the body of `c2_anisotropic_point_mip_selects_the_nearest_level`. There are no production, harness, wrapper or supervisor changes (`git diff --stat cc04bf3 47a2c8e`: 1 file) |
| **Worker** | `target/p1-worker/victory_gpu-p1-47a2c8e75d0a.exe`, built by `tools/p1/build-worker.ps1` from the clean commit: `--features diagnostics`, test (debug) profile, Rust 1.98.1, 32,731,648 bytes |
| **Worker SHA-256** | `F97F995CC3183E8898E90C8CF1CDED9A81856D1241FA8648C94C7C1A7D4A6F78` |
| Supervisor | `tools/p1/supervisor.ps1`, unchanged since `227071c72878129640e974ecbed082fb14d44a1b`, file SHA-256 `bcf7b13c260eb66e1180481c0dbee93669d93be072eeadbc47e9b4e429cf2a54`. `tools/` is identical to `cc04bf3` |
| Superseded worker | `60A91364…2B2D0A` (source `23eed10`). It must not be used for the rerun, because it carries the old C2 body |

All gates, diagnostics requirements, memory limits and watchdogs are unchanged:
- the configuration and adapter gates, LUID check and worker digest lock;
- the Debug Layer, GBV and DRED, and the InfoQueue1 callback;
- the 2 s completion check, the 300 s process and 30 min run deadlines, and the 10 s heartbeat;
- the 2 GiB private and +512 MiB local video-memory limits;
- the 85 °C stop, Event Log stops and free-space floors.

The supervisor's P1 plan still runs `p1_m3ec_c2_aniso` expecting `pass`, or unavailable without OPTIONS19.

## 2. Direct3D semantics used

These come from the D3D11.3 functional spec, §7.18.10–11 (the reference arithmetic D3D12 sampling inherits):

| Rule | Consequence for the fixture (level `m` holds `m + 1`) |
| --- | --- |
| Point mip: 8.8 fixed-point LOD, add 0.5, take the integer part | LOD 0.25 → 1, 0.5 → 2, 1.5 → 3, 1.75 → 3 |
| Linear mip: weight `frac(LOD)`, at least 8 fractional bits; "LOD snapping … always in violation of spec" | LOD 0.25 → 1.25, 0.5 → 1.5, 1.5 → 2.5, 1.75 → 2.75 |
| Isotropic LOD from derivatives: `log2(max(|ddx|, |ddy|))` in texels | an 8:1 footprint (8 texels in u, 1 in v) → LOD 3 → 4 |
| Anisotropic LOD: `log2(minor axis)`, ratio clamped to `MaxAnisotropy`. With `sample_l` the ratio is 1 | 8:1 footprint at `MaxAnisotropy` 8 → LOD 0 → 1. `SampleLevel` → the trilinear values |
| "Anisotropic texture filtering uses LINEAR mipmap selection" | The reference for `0x55` is the linear-mip blend |

**Where the documentation is silent or allows latitude:**
- D3D11.3 defines no anisotropic point-mip filter. `0x54` (`D3D12_FILTER_MIN_MAG_ANISOTROPIC_MIP_POINT`, gated by `D3D12_OPTIONS19::AnisoFilterWithPointMipSupported`) has no documented arithmetic on the `D3D12_FILTER` page. Its point-mip expectations here assume the D3D11.3 point-mip rule.
- The spec allows approximating the anisotropic Jacobian and says filtering is "not fully/exactly specified" (§7.18.1). It gives no 2D anisotropic quality requirement.
- **The spec does not allow the blend the RTX 3070 produced.** It returned 1.0 for `0x55` at `SampleLevel` LOD 0.25, against the reference 1.25. This report does not treat that as permitted, and the expectation was not changed to 1.0.

## 3. The updated fixture

Texture A is 8×8 RGBA32F with 4 levels, level `m` = `m + 1`. Texture B is 4×1 R32F `10, 20, 30, 40`, one level. Each filter is made by `make_at` from a console description that asks for **anisotropy 8**; non-anisotropic filters must ignore that field (see M6).

| Host filter | Console description |
| --- | --- |
| `0x54` | anisotropic, mip point |
| `0x55` | anisotropic, mip linear |
| `0x15` | linear min/mag, mip linear |
| `0x01` | point min/mag, mip linear |

### Reference values and assertion kind per call

**S** = selection check, asserted. **R** = reference observation: it is recorded as `M3EC_C2_OBS … conform=yes|no` and fails the fixture only outside the stated bound. Linear tolerance is ±0.0157 (4 × (1/256 + 1e-5)); point checks are exact.

| Call | `0x54` | `0x55` | `0x15` | `0x01` |
| --- | --- | --- | --- | --- |
| SampleLevel 0.25 *(original)* | 1, **S exact** *(original)* | 1.25, **R**, bound 1..2 *(was asserted)* | 1.25, **R**, bound 1..2 | 1.25, **S** ± tol |
| SampleLevel 1.75 *(original)* | 3, **S exact** *(original)* | 2.75, **R**, bound 2..3 *(was asserted)* | 2.75, **R**, bound 2..3 | 2.75, **S** ± tol |
| SampleLevel 0.5 *(new)* | 2, **S**: exactly 1 or 2 (a level, not a blend) | 1.5, **S**: 1.25..1.75 (a blend) | same as `0x55` | same as `0x55` |
| SampleLevel 1.5 *(new)* | 3, **S**: exactly 2 or 3 | 2.5, **S**: 2.25..2.75 | same | same |
| SampleLevel 1.0 *(new)* | 2, **S** | 2, **S** | 2, **S** | 2, **S** |
| SampleGrad isotropic 0.25 | 1, **S exact** | 1.25, **R**, bound 1..2 | same as `0x55` | same as `0x55` |
| SampleGrad isotropic 1.75 | 3, **S exact** | 2.75, **R**, bound 2..3 | same | same |
| SampleGrad 8:1 footprint | 1, **S** ≤ 3 | 1, **S** ≤ 3 | 4, **S** ≥ 3.5 | 4, **S** ≥ 3.5 |
| Texture B, u 0.4375, LOD 0 | 22.5, **R** only | 22.5, **R** only | 22.5, **S** | 20, **S exact** |

What tells each pair apart:

| Pair | Asserted discriminator |
| --- | --- |
| `0x54` vs `0x55` | midpoints: one level's value versus a blend |
| `0x55` vs `0x15`, `0x54` vs `0x15` | 8:1 footprint: ≤ 3 versus ≥ 3.5 |
| `0x15` vs `0x01` | min/mag: 22.5 versus 20 |
| `0x01` vs point mips (`0x00`) | midpoints and the quarter blend |
| `0x01` vs anisotropic | 8:1 footprint |

**Why the bounds:**
- A point-mip filter returns one level's value; a linear-mip filter at frac 0.5 that returns weight outside 0.25..0.75 is behaving as point.
- Requiring ≤ 3 on the footprint needs only that anisotropy is honoured at 2:1 or more, where the reference is 1.
- Requiring ≥ 3.5 needs the isotropic LOD to be within half a level of the reference 3.
- None of these bounds is a spec guarantee for every implementation. They are fixture design limits, chosen so that any implementation that keeps the filter's class passes.

**Why the quarter-LOD blends of `0x55` and `0x15` are reference observations.** The fixture tests the translation's filter selection. Mip-blend arithmetic at a quarter LOD is the property in question on the RTX 3070. On WARP the original assertion's own discriminating role (`0x55` vs `0x54`) is now carried by the midpoint calls, which M2 confirms. The quarter values remain in every log with their deviation from the reference, so a 3070 rerun records whether `0x55` still returns 1.0, and whether `0x15` does too.

The `0x01` quarter blend stays asserted. `c3_mip_selection_lod_bounds_and_bias` asserts the same value, and it passed on the RTX 3070.

**Why the anisotropic min/mag is recorded only.** D3D12 leaves anisotropic filtering of a magnified footprint to the implementation.

**What the SampleGrad controls add:**
- The isotropic quarter-LOD gradients show whether a deviation is specific to `SampleLevel` (explicit LOD) or also appears with derivative LOD.
- The 8:1 footprint is the only call that separates anisotropic from trilinear filtering. Under `SampleLevel` the anisotropic ratio is 1 by spec.

## 4. WARP regression results

**Targeted fixture** (`cargo +1.98.1 test -p victory-gpu --lib --features diagnostics -- c2_anisotropic`): pass, and **36 of 36 observations conform** to the reference exactly (delta 0.000000), including all four quarter-LOD blends at 1.25 / 2.75 and both footprints (1 and 4).

| Suite on WARP (serial) | diagnostics | default |
| --- | --- | --- |
| `m3ec_tests` | 6 / 6 | 6 / 6 |
| `sampler::` unit tests | 5 / 5 | 5 / 5 |
| `p1_` unit tests | 7 passed, 18 ignored (harness wrappers) | 7 passed, 18 ignored |

Other checks:
- Clippy (`--lib --tests --features diagnostics`): no findings in `m3ec_tests.rs`.
- rustfmt (`--edition 2024`): applied to `m3ec_tests.rs`, which was rustfmt-clean before the change.
- `git diff --check`: clean.
- Pre-commit asset policy: ok.

The full standardized suites (`tools/test-synthetic.ps1`) were **not** rerun. Only the one fixture body changed, and every test that calls it was run.

## 5. Mutation evidence

Each mutation was applied temporarily to the production filter selection in `crates/victory-gpu/src/sampler.rs` (`Fields::host_with`), then:
1. a non-empty diff was verified;
2. the mutant was compiled (`--no-run`); **only compiled mutants count**;
3. the fixture was run on WARP;
4. the file was restored with `git checkout`.

After the run, `sampler.rs` is clean.

| Mutant | Effect | Compiled | Result | First failing assertion |
| --- | --- | --- | --- | --- |
| M1 | anisotropic point mips → `0x55` (the D2 regression) | yes | **detected** | `anisotropic, point mips, call 0: got 1.25, want 1` |
| M2 | mip filter ignored under anisotropy (linear → `0x54`) | yes | **detected** | `0x55 SampleLevel 0.5: got 2, want 1.25..=1.75` |
| M3 | anisotropy dropped (`0x55` → `0x15`, `0x54` → `0x14`) | yes | **detected** | `0x54 SampleGrad 8:1 footprint: got 4, want 1..=3` |
| M4 | linear min/mag dropped (`0x15` → `0x01`) | yes | **detected** | `0x15 min/mag linear: got 20, want 22.5` |
| M5 | linear mip bit dropped (`0x15` → `0x14`, `0x01` → `0x00`) | yes | **detected** | `0x15 SampleLevel 0.5: got 2, want 1.25..=1.75` |
| M6 | bilinear promoted to anisotropic (`0x15` → `0x55`) | yes | **detected** | `0x15 SampleGrad 8:1 footprint: got 1, want 3.5..=4` |
| M7 | point min/mag made linear (`0x01` → `0x15`) | yes | **detected** | `0x01 min/mag point: got 22.5, want 20` |
| M8 | `MaxAnisotropy` forced to 1 | yes | **detected** | `0x54 SampleGrad 8:1 footprint: got 4, want 1..=3` |

**Finding during mutation testing.** In the first draft the `0x15` and `0x01` descriptions had anisotropy 1, and **M6 survived**: `0x55` with `MaxAnisotropy` 1 is, by spec, the same as trilinear. Both descriptions now ask for anisotropy 8, and M6 is detected. A first run of M1–M7 against the draft gave the same results for the other six mutants.

## 6. Frozen worker on the WARP self-test

`supervisor.ps1 -SelfTest -Rounds 1000 -LifecyclePass timing -TimingProcesses 3` against `F97F995C…4A6F78`: **PASS, 34 of 34 processes ended exactly as expected.** Records are in `target/p1-runs/selftest-p1r/` (not committed). `hashes.txt` covers 70 files, SHA-256 `4fdbe23f3ed7a0e69f5fd158e31f7b513e5393ec9166792f0d5a04e86bbc6ea7`; `summary.json` `614d3748…3da42`; `supervisor.log` `05d0d43b…c64f0`.
- P1 ×10, P2 ×5 and P3 ×3 passed. N1–N14 and F1 stopped as designed.
- **C2 in the gated process** (Debug Layer + GBV + DRED, software adapter):

| Measure | Value |
| --- | --- |
| Result | pass, 1.09 s |
| Fence | 13 (was 8 in the old fixture's WARP run) |
| Debug-layer messages / warnings / errors | 0 / 0 / 0 |
| `REFUSED` / `NORMALIZED` | unchanged |
| Observations | 36 of 36 conform |
| Private at end | 523 MiB |
| Peak commit | 863 MiB |
| Local video memory | 210 MiB at the end, **346 MiB at its 1 s heartbeat** (limit: begin + 512 = 529 MiB) |

## 7. Remaining uncertainties

1. **RTX 3070 midpoint behaviour is unknown.** If the driver's trilinear optimization (unconfirmed) narrows the blend band symmetrically, `0x55` and `0x15` still return about 1.5 / 2.5 at the midpoints and pass. If it snaps even at frac 0.5, the midpoint checks fail. That would be a hardware deviation from the spec, not a translation defect, and it would be reported as such. The fixture would then need a different discriminator, not a relaxed bound.
2. **`0x54` tie rounding.** LOD 0.5 / 1.5 accept either adjacent level, because no document defines `0x54`'s arithmetic.
3. **8:1 footprint on hardware.** The ≤ 3 bound assumes the 3070 honours at least 2:1 anisotropy for `SampleGrad` in a compute shader at `MaxAnisotropy` 8. The ≥ 3.5 bound assumes its isotropic LOD is within half a level of `log2(8)`. Both are expected; neither has been observed.
4. **The quarter-LOD question stays open.** Whether the RTX 3070's 1.0 comes from NVIDIA's trilinear optimization, and whether it applies to `0x15` (standard trilinear) as well as `0x55`, is exactly what the rerun's `M3EC_C2_OBS` lines will show. No driver setting is read or changed to test it.
5. **GBV video memory.** C2 now makes 8 dispatches instead of 2. On WARP its local video memory peaked at 346 MiB, 183 MiB under the limit. The 3070's figures were lower for the other fixtures (≤ 210 MiB), but C2's is unmeasured there.
6. **Debug-profile worker.** CPU timings remain incomparable with release measurements (unchanged from P1 §3.6).

## 8. Proposed physical rerun inventory (for separate authorization)

Nothing below has been executed.

| Item | Value |
| --- | --- |
| Worker | `target/p1-worker/victory_gpu-p1-47a2c8e75d0a.exe`, SHA-256 `F97F995CC3183E8898E90C8CF1CDED9A81856D1241FA8648C94C7C1A7D4A6F78`, source `47a2c8e` |
| Supervisor | `227071c`, file SHA-256 `bcf7b13c…cf2a54` (unchanged) |
| Adapter | `10DE:2488`. **Re-probe the LUID** with `tools/p1/device-probe.ps1`: `0x0000AF11` holds only for the boot it was read in |
| Phase | **P1 only**: 10 processes, Debug Layer + GBV + DRED, one fixture per fresh process, the same inventory and order as run 1. P2 and P3 only after P1 passes, each under its own authorization, with the §3.6 decisions of the P1 report still open |
| Bounds | unchanged: 1×1×1 dispatches, textures ≤ 16×16 (C2: 8×8 and 4×1), live resources well under 64 MiB, the limits in §1 |
| Evidence to record | every `M3EC_C2_OBS` line of process 10 (36 values with deviation from the D3D11.3 reference), and in particular `0x55` and `0x15` at quarter LODs, at midpoints, and under SampleGrad |

The command, once authorized. The operator sets the variable, after re-checking the LUID:

```powershell
$env:VICTORY_TEST_HARDWARE_GPU = '1'
pwsh -NoProfile -File tools/p1/supervisor.ps1 -Worker target/p1-worker/victory_gpu-p1-47a2c8e75d0a.exe -WorkerSha256 F97F995CC3183E8898E90C8CF1CDED9A81856D1241FA8648C94C7C1A7D4A6F78 -Physical -AdapterLuid 000000000000AF11 -VendorId 10DE -DeviceId 2488 -Phases P1
```

## 9. Restrictions observed

- Only original synthetic resources and documented D3D12 / HLSL APIs were used.
- No production change was committed; the mutations were temporary and reverted.
- No physical GPU workload ran: every fixture run and the self-test used WARP. `nvidia-smi` was only queried by the supervisor's telemetry.
- No driver, OS or TDR setting was changed. No title, protected asset or DRM was touched.
- Nothing was merged or pushed.

## 10. SHAs

- Fixture and worker source: `47a2c8e75d0ae977ecd8a23aa7877ef3690dd1b2`.
- Report: the branch commit that adds this file (given in the delivery message).
