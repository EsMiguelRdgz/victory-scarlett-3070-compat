# M2A — General Shader Translator Correctness

**Branch:** `antigravity/m2a-shader-correctness` (isolated worktree from `m1-compat` at `cb769ec7da59ff6d886af14fbd6459879638ca80`)
**Scope:** General-purpose GFX10/RDNA2-to-DXIL shader translator correctness (`crates/victory-shader`), validated with original synthetic fixtures, `dxil.dll` IR validation, and WARP software execution (`VICTORY_WARP=1`).
**Restrictions Observed:** Primary working tree untouched; no proprietary titles launched, no proprietary archives inspected, no launcher/resource/OS changes, no gameplay claims.

---

## 1. Confirmed, Refined, and Deferred Audit Findings

Every shader translator finding from the independent architecture audit was re-verified against the AMD RDNA 2 Instruction Set Architecture Reference Guide, the Microsoft DXIL Specification, and the actual source code in `crates/victory-shader` before any code was modified.

| Audit ID | Finding | Stage 1 Verification Verdict | Classification | Commit |
|---|---|---|---|---|
| **F-03** | `image()` `sampler_choice` (`Source::Phi` of static samplers) + `d16` emits post-sample packing into stale block `c` | **Confirmed** — reproduced panic `forward reference outside a phi` at `bitcode.rs:849` | Implementation fix (invalid SSA / dominance violation) | `7b081a9` |
| **F-02** | `buffer_load_*` / `global_load_*` with `lds: true` silently dropped as no-ops | **Confirmed (Refined)** — `Fields::Buffer { lds: true, .. }` (MUBUF) has empty `inst.writes` and `effect == false`, silently swallowing `Err`. `Fields::Flat` (`global_load_*`) has **no `lds` field** in `gfx10/fields.rs` and writes a VGPR, so only `Fields::Buffer { lds: true, .. }` exhibits the silent drop | Detection improvement (explicit `ShaderError::Unsupported`) | `2e804a6` |
| **F-04** | `s_lshl{1,2,3,4}_add_u32` and `s_min/max_{u,i}32` set wrong `SCC` (`result != 0`) | **Confirmed** — verified both shift+add 32-bit unsigned overflow (`((a >> (32-k)) != 0) \|\| (r < b)`) and relational comparison predicate `t` | Implementation fix (scalar arithmetic & condition codes) | `acba602` |
| **F-05** | `v_writelane_b32` erroneously applies `EXEC` guard and omits lane-index masking in non-paired mode | **Confirmed** — AMD RDNA 2 `V_WRITELANE_B32` ignores `EXEC` and masks `src1` by `wave_size - 1` (`& 31` Wave32, `& 63` Wave64) | Implementation fix (wave-lane behavior) | `080f11d` |
| **F-06a** | `v_cvt_i16_f16` / `v_cvt_u16_f16` uses `fcmp uno` for NaN check despite driver fast-math folding hazard | **Confirmed** — `lower.rs:10024` emitted `pred::UNO` despite `lower.rs:4166` documenting NVIDIA fast-math folding `fcmp uno` to `false` (turning `v_cvt_i16_f16(NaN)` into `-32768`) | Implementation fix (NaN handling) | `55a7aea` |
| **F-06b** | `v_pk_*_f16` (`packed16`) and `v_fma_mixlo/hi_f16` ignore `VICTORY_F16_NEAREST` | **Confirmed** — both hardcoded `legacyF32ToF16` instead of consulting `f16_nearest_on()` like `valu16_op` | Implementation fix (half-precision rounding) | `cd8ba44` |
| **F-11a** | `image_sample*_o` / `image_gather4_*_o` drops Z texel offset (bits `16..21`) for 3D textures | **Confirmed** — both `lower.rs:11740` and `lower.rs:11839` capped offset unpacking at `offsets.min(2)` | Implementation fix (3D texture sampling offsets) | `a039531` |
| **F-11b** | `image_gather4_l` / `image_gather4_l_o` silently ignores explicit LOD on non-2D textures | **Confirmed** — fell through to mip-0 `textureGather.f32`. Implemented explicit LOD + slice clamping for `Texture2DArray` (`dim = 5`, `kind = 7`) and surfaced explicit `ShaderError::Unsupported` for unsupported dimensions (e.g. `TextureCube`) | Implementation fix (`Texture2DArray`) + Detection improvement (`TextureCube`) | `e15fe55` |
| **F-10** | Unlowered SSA joins (`VICTORY_STRICT_JOINS`) and unpaired first-half interpolation (`VICTORY_FIRST_HALF_RETRY`) | **Deferred (No speculative flip)** — both are deliberate opt-in compatibility switches (`lower.rs:10948-10955`, `13272-13278`) with existing tests (`emit::barycentric_tests::*`, ignored `a_missing_value_stays_missing_through_two_live_joins`). Fixing the underlying 40/59-shader lowering gaps requires dedicated IR/CFG design without regressing existing shaders | Deferred to dedicated follow-up | — |

---

## 2. Authoritative Specification References

1. **LLVM 3.7 / Microsoft DXIL Bitcode Specification (SSA Dominance & Block Termination):**
   - Every non-terminator instruction must belong to a non-terminated basic block, and every non-phi operand must be dominated by its definition.
2. **AMD RDNA 2 ISA Reference Guide — MUBUF (`BUFFER_LOAD_*` with `LDS=1`):**
   - When `LDS=1`, MUBUF load writes fetched dwords directly into Local Data Share at `M0 + lane_id * 4` with no VGPR destination (observable memory side effect).
3. **AMD RDNA 2 ISA Reference Guide — SOP2 (`S_LSHL{1..4}_ADD_U32`, `S_MIN_{I,U}32`, `S_MAX_{I,U}32`):**
   - `S_LSHL{k}_ADD_U32`: `temp = ((u64)S0 << k) + (u64)S1`; `D = temp[31:0]`; `SCC = (temp >= 2^32) ? 1 : 0`.
   - Exact 32-bit unsigned proof: writing `a << k = H * 2^32 + L` where `H = a >> (32 - k)` and `L = (a << k) mod 2^32`, `temp >= 2^32` iff `(H != 0) || (((L + b) mod 2^32) < b)`.
   - `S_MIN_{U,I}32` / `S_MAX_{U,I}32`: `SCC = (S0 < S1)` / `(S0 > S1)` (the relational predicate, not `D != 0`).
4. **AMD RDNA 2 ISA Reference Guide — VOP3 (`V_WRITELANE_B32`):**
   - Writes scalar `src0` into lane `src1[4:0]` (Wave32) or `src1[5:0]` (Wave64) of `vdst`. Completely ignores `EXEC` (writes even when the target lane is inactive).
5. **AMD RDNA 2 ISA Reference Guide — VOP1 (`V_CVT_I16_F16`, `V_CVT_U16_F16`) & VOP3P (`V_PK_*_F16`, `V_FMA_MIX{LO,HI}_F16`):**
   - `V_CVT_I16_F16`: converts NaN to `0`, saturates finite/Inf to `[-32768, 32767]`, rounds toward zero. Integer NaN detection (`(bits & 0x7FFF_FFFF) > 0x7F80_0000`) avoids host fast-math folding of `fcmp uno`.
   - `V_PK_*_F16` and `V_FMA_MIX{LO,HI}_F16`: default rounding mode is round-to-nearest-even (`ROUND_NEAREST_EVEN`), whereas D3D12 `dx.op.legacyF32ToF16` permits round-toward-zero.
6. **AMD RDNA 2 ISA Reference Guide — MIMG (`IMAGE_SAMPLE*_O`, `IMAGE_GATHER4_L` / `IMAGE_GATHER4_L_O`) & Microsoft DXIL Specification:**
   - `_O` offset word packs 6-bit signed texel offsets: X in `[5:0]`, Y in `[13:8]`, Z in `[21:16]`.
   - DXIL `dx.op.textureGather` has no LOD parameter (always mip 0). `dx.op.textureLoad` supports explicit mip and array slice for `Texture2D` and `Texture2DArray`, but does not support `TextureCube`.

---

## 3. Before-and-After Test Evidence

All 10 new synthetic regression tests live in `crates/victory-shader/src/emit/m2a_tests.rs`. Every test validates generated DXIL via `dxil.dll` (`C:\Program Files (x86)\Windows Kits\10\bin\10.0.26100.0\x64\dxil.dll`) and runs on WARP (`Host::new(true)` / `VICTORY_WARP=1`).

| Test Name | Before Fix (Observed Failure) | After Fix (Observed Result) |
|---|---|---|
| `sampler_phi_with_d16_emits_valid_dxil_and_samples_correctly` | `panicked at crates\victory-shader\src\emit\bitcode.rs:849:21: forward reference outside a phi` | `ok` (0.05s; `dxil.dll` valid; WARP outputs `0x4400_4200` point, `0x4200_4000` linear) |
| `buffer_load_lds_is_rejected_not_silently_dropped` | `panicked: buffer_load_dword with lds=true must not silently lower as Ok` | `ok` (0.00s; returns `Err(ShaderError::Unsupported)`) |
| `s_lshl_add_u32_sets_scc_to_unsigned_overflow` | `FAILED: case 0 (op=0x2e, a=0x1, b=0x1): got (0x3, scc=1), expected (0x3, scc=0)` | `ok` (0.03s; all 7 shift+add cases exact on WARP + `dxil.dll`) |
| `s_min_max_sets_scc_to_comparison_result` | `FAILED: case 0 (op=0x7, a=0x0, b=0x5): got (0x0, scc=0), expected (0x0, scc=1)` | `ok` (0.03s; all 9 signed/unsigned min/max cases exact on WARP + `dxil.dll`) |
| `v_writelane_b32_ignores_exec_and_masks_lane_index` | `FAILED: v_writelane_b32 must mask lane index 33 to 1 in Wave32; cmp_eq_consts=[33, 2]` (plus `guard_selects == 1`) | `ok` (0.01s; `dxil.dll` valid; `cmp_eq_consts` contains `1` not `33`; `guard_selects == 0`) |
| `v_cvt_i16_f16_uses_integer_nan_check_and_matches_isa` | `FAILED: v_cvt_i16_f16 must use integer is_nan_f32 instead of fcmp uno` | `ok` (0.03s; `dxil.dll` valid; `has_fcmp_uno == false`; all 9 boundary values exact on WARP) |
| `packed_and_mix_f16_honor_f16_nearest` | `FAILED: v_pk_add_f16 and v_fma_mixlo_f16 must emit f16_nearest when VICTORY_F16_NEAREST=1 (select_count off=0, on=0)` | `ok` (0.03s; `dxil.dll` valid; WARP outputs `0x4202_4202` and `0x4202`) |
| `image_sample_lz_o_3d_applies_z_texel_offset` | `FAILED: case 0 (offset=0x00010000): got 21, expected 37` | `ok` (0.03s; `dxil.dll` valid; WARP outputs `37.0`, `5.0`, `50.0`) |
| `image_gather4_l_2d_array_reads_explicit_mip_and_slice` | `FAILED: got [11.0, 11.0, 11.0, 11.0], right: [32.0, 33.0, 31.0, 30.0]` | `ok` (0.03s; `dxil.dll` valid; WARP outputs `[32.0, 33.0, 31.0, 30.0]`) |
| `image_gather4_l_cube_is_rejected_not_silently_dropped_to_mip0` | `panicked: image_gather4_l on cube must fail explicitly rather than silently dropping LOD` | `ok` (0.03s; returns `Err(ShaderError::Unsupported)`) |

---

## 4. Commit History & Source Changes

All commits are on isolated branch `antigravity/m2a-shader-correctness` starting from `cb769ec`:

| Commit | Summary | Files Modified |
|---|---|---|
| `7b081a9` | `shader: emit post-sample d16 packing in self.cur after sampler_choice split` | `emit/lower.rs`, `emit/mod.rs`, `emit/m2a_tests.rs` |
| `2e804a6` | `shader: treat MUBUF lds loads as side-effecting so unsupported DMA-to-LDS fails explicitly` | `emit/lower.rs`, `emit/m2a_tests.rs` |
| `acba602` | `shader: compute exact SCC for s_lshl{1..4}_add_u32 and s_min/max_{u,i}32` | `emit/lower.rs`, `emit/m2a_tests.rs` |
| `080f11d` | `shader: make v_writelane_b32 ignore EXEC guard and mask lane index to wave width` | `emit/lower.rs`, `emit/bitcode.rs` (`#[cfg(test)]` IR facts), `emit/m2a_tests.rs` |
| `55a7aea` | `shader: use integer is_nan_f32 in v_cvt_i16_f16/v_cvt_u16_f16 instead of fcmp uno` | `emit/lower.rs`, `emit/m2a_tests.rs` |
| `cd8ba44` | `shader: honor VICTORY_F16_NEAREST in v_pk_*_f16 and v_fma_mixlo/hi_f16` | `emit/lower.rs`, `emit/m2a_tests.rs` |
| `a039531` | `shader: unpack 3D Z texel offset (bits 16..21) for image_sample*_o` | `emit/lower.rs`, `emit/host.rs` (`View::Texture3D`), `emit/m2a_tests.rs` |
| `e15fe55` | `shader: support explicit LOD for Texture2DArray image_gather4_l and reject unsupported dimensions` | `emit/lower.rs`, `emit/host.rs` (`View::Texture2DArray`), `emit/m2a_tests.rs` |

---

## 5. Full `victory-shader` Test Counts & Skipped Capabilities (WARP)

Command: `VICTORY_WARP=1 cargo test -p victory-shader --lib -- --test-threads=1`

- **Total tests:** `324` (`314` baseline + `10` new M2A tests)
- **Passed:** `314` (including **10 / 10** new `emit::m2a_tests::*` tests)
- **Ignored:** `5` (pre-existing benchmarks/offline tools + `a_missing_value_stays_missing_through_two_live_joins`)
- **Failed under forced `VICTORY_WARP=1`:** `5` (all pre-existing `[WaveSize(32)]` / 32-lane hardware tests that call `Host::new(false)` and expect 32-lane waves, whereas WARP exposes 4-lane waves and rejects `[WaveSize(32)]` PSOs):
  1. `emit::valu_tests::ds_min_max_f32_order_floats_and_return_the_old_value`
  2. `emit::valu_tests::lds_subtractions_get_a_pipeline_and_stay_atomic`
  3. `emit::valu_tests::v_permlane16_and_x16_read_the_lanes_their_selectors_pick`
  4. `emit::valu_tests::whole_wave_f64_sum_and_cvt_f32_f64`
  5. `emit::wave64_tests::a_lane_mask_joined_with_a_number_is_read_as_the_number_it_is` (ballot returned `0xF` = 4 WARP lanes vs expected `0xFFFF_FFFF` = 32 lanes)
- **Parallel execution note (for Codex validation infrastructure):** Running `cargo test -p victory-shader --lib` with default multi-threading under `VICTORY_WARP=1` hit a `STATUS_ACCESS_VIOLATION` (`0xc0000005`) during concurrent WARP device/PSO creation; `--test-threads=1` ran all 324 tests cleanly without crashes.
- **Skipped capability on WARP:** `v_writelane_b32` emits `[WaveSize(32)]`, which WARP rejects at PSO creation; therefore `v_writelane_b32_ignores_exec_and_masks_lane_index` validates both the post-optimization DXIL IR (`IrFacts`) and `dxil.dll` container compliance rather than dispatching a `[WaveSize(32)]` PSO on WARP.

---

## 6. Remaining Unsupported Operations

Explicitly surfaced (or still unimplemented) in `crates/victory-shader`:
- MUBUF/MTBUF DMA-to-LDS (`lds: true`) and `tfe` (now explicitly rejected rather than silently dropped).
- `image_gather4_l` / `image_gather4_l_o` on `TextureCube` / non-2D/2DArray dimensions (now explicitly rejected rather than silently reading mip 0).
- FP mode instructions (`s_round_mode`, `s_denorm_mode`, `s_setreg_b32` targeting `MODE`) remain unmodeled.
- FP64 instructions beyond `v_cvt_f32_f64`, `v_cvt_f64_f32`, `v_add_f64`, `v_mul_f64`.
- 64-bit buffer/global/LDS atomics, `buffer_atomic_sub`, `global_atomic_cmpswap`, `ds_add_f32`, GDS.
- MSAA (`dim = 6`) and CubeArray (`dim = 7`) image ops, `image_store_mip`, partial-channel `image_store`.
- Unlowered SSA joins (`VICTORY_STRICT_JOINS`) and unpaired first-half interpolations (`VICTORY_FIRST_HALF_RETRY`).

---

## 7. Risks, CPU/GPU/Memory Implications, and Trade-Offs

- **CPU / Compile-Time Cost:** Negligible (<1% change in lowering time; `s_lshl*_add_u32` adds 5 scalar IR ops only when SCC is live; `v_cvt_i16_f16` adds 2 integer ops; `f16_nearest` is opt-in via `VICTORY_F16_NEAREST=1` and emits ~12 scalar ops per f16 result only when enabled).
- **GPU Execution Cost:** Zero impact on default shaders that do not hit these instructions; `Texture2DArray` `image_gather4_l` uses 4 `textureLoad` calls + 1 `getDimensions` (identical to the existing 2D path) and clamps out-of-bounds coordinates regardless of sampler address mode (matching the existing 2D `image_gather4_l` trade-off).
- **Memory / Cache Impact:** Zero additional VRAM. Because `victory-shader/src/emit/lower.rs` changed, `victory-gpu`'s `VICTORY_TRANSLATOR` BLAKE3 build fingerprint automatically invalidates cached DXIL translations cleanly.
- **Detection vs Implementation Trade-Off:** Rejecting `buffer_load_* lds:1` (`2e804a6`) and non-2D/2DArray `image_gather4_l` (`e15fe55`) could surface `ShaderError::Unsupported` for any shader that previously translated silently with wrong data. This is intentional: silent data corruption is replaced by explicit diagnostics so missing features can be implemented faithfully if encountered.
