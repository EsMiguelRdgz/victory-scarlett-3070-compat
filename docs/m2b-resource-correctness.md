# M2b: graphics format and resource correctness (2026-11-27)

Branch `claude/m2b-resource-correctness`, from `m1-compat` at `cb769ec`.
Not merged into `m1-compat`.

Every result here comes from generated data: colour ramps, gradients,
constants, bit patterns and shaders written for the tests. They ran on the
software adapter (WARP). No title was started, no title asset or runtime
log was read, and no workload ran on the physical GPU. Nothing below
claims an effect on any title's picture.

## Summary

| | |
|---|---|
| Confirmed defects fixed | 3 (below), each with a regression that failed before the fix and passes after |
| Checked, no defect | copyable footprints (201 descriptions), same-family and reinterpret copies, uploads and readbacks, missing-channel reads, R9G9B9E5 decode, state legality, view lifetime |
| Remaining limitations | 9 (below), including the RGBA16F stand-in's range, sign and NaN gap to R9G9B9E5 |
| `victory-gpu` unit tests (WARP) | baseline `cb769ec`: 382 passed, 0 failed, 34 ignored. Now: **399 passed, 0 failed, 35 ignored** (+17 tests, +1 ignored measurement) |
| Workspace (WARP) | 1,050 passed, 1 failed (the known upstream policy test from M1), 48 ignored |

## Commits

| commit | content |
|---|---|
| `7178b4e` | `crate::fixture`: shared WARP fixture interface and the numerical references (tests only) |
| `b51fa8d` | Fix 1: views of typed textures keep same-family casts that D3D12 allows |
| `b098255` | Fix 2: views of an R9G9B9E5 target's RGBA16F stand-in read alpha 1 |
| `5c8964e` | Fix 3: blending into an R9G9B9E5 target's stand-in takes destination alpha 1 |
| (this report) | `docs/m2b-resource-correctness.md` |

Each commit builds on its own, and its tests pass at that commit.

## Specification basis

The sources were read before any defect was classified. "Verbatim" means
the text was read. "Summary" means only a summary of that section was
reachable, so WARP measurements back those claims (marked "WARP").

| rule | source | status |
|---|---|---|
| Blend factors: DEST_ALPHA = Ad; INV_DEST_ALPHA = 1 − Ad; SRC_ALPHA_SAT = (f,f,f,1), f = min(As, 1 − Ad) | D3D11.3 functional spec §17.1; `D3D12_BLEND` reference | verbatim |
| A target without alpha has alpha implied 1 | D3D11.3 §19.3.4 (R11G11B10) | summary; **WARP**: R11G11B10 blends as Ad = 1 |
| Missing components read 0, alpha 1 | D3D11.3 §19.1.3.3 | summary; **WARP**: 6 formats |
| Conversion to a lower-range float rounds toward zero; finite overflow becomes the largest finite value (not INF); NaN stays NaN only where the format encodes it, else 0; INF stays INF only where encoded | D3D11.3 §3.2.2; D3D10 data conversion rules | verbatim; **WARP** agrees |
| float11/float10 have no sign: results below zero clamp to 0 | D3D11.3 §3.1.6 | verbatim; **WARP** agrees |
| R9G9B9E5: no sign, no NaN or INF, largest value 65408 | DXGI_FORMAT reference (no sign bit); D3D11.3 §19.3.2 | partly verbatim; **WARP**: NaN → 0, INF → 65408 |
| FLOAT → UNORM: NaN → 0, clamp to [0,1], then `c·(2^n−1) + 0.5` truncated | D3D11.3 §3.2.3.6 | verbatim |
| Fully typed resources may be viewed in any typed format of their family, except float with non-float and SNORM with UNORM; reported by `OPTIONS3.CastingFullyTypedFormatSupported` (all RS2+ drivers) | D3D12 Relaxed Format Casting v1.3 | verbatim; **WARP** reports true |
| Copies: same format or same type group; reinterpret pairs include R32_UINT/SINT ↔ R9G9B9E5; R9G9B9E5 ↔ R16G16B16A16_FLOAT is **not** a legal copy | `CopyResource`, `CopyTextureRegion` reference | verbatim |
| `D3D12_TEXTURE_DATA_PITCH_ALIGNMENT` = 256, `…_PLACEMENT_ALIGNMENT` = 512 | D3D12 constants | verbatim |
| sRGB: blending writes by the sRGB rules for `_SRGB` targets; compute typed UAV stores do not convert | D3D11.3 §17.4, §18.6.8.9 | verbatim; whether blending happens in linear space was not found |

Not verified: the rounding mode the spec requires for render-target writes
(§3.2.2 says RTZ for conversions; §3.1.5 and §3.1.6 say RNE for
arithmetic), and R9G9B9E5's own rounding rule.

## Precision is not equivalence

M1 compared stand-ins by **precision**: mantissa bits, worst relative
error, levels per octave. Precision says how close the stand-in can get.
**Equivalence** asks whether every operation on the stand-in gives the
title's format's result. A stand-in can have more precision and still be
non-equivalent: it can keep a sign, a NaN, an INF or an alpha channel
that the original discards. Each operation below was established
separately for that reason.

## Numerical reference results (WARP)

Tests live in `crates/victory-gpu/src/fixture/references.rs`. Run them
with `cargo test -p victory-gpu --lib fixture -- --test-threads=1 --nocapture`.

### Missing channels (SRV `Load`)

| format | stored | read (r, g, b, a) |
|---|---|---|
| R32_FLOAT (41) | 0.75 | 0.75, 0, 0, **1** |
| R16G16_FLOAT (34) | 0.5, 0.25 | 0.5, 0.25, 0, **1** |
| R11G11B10_FLOAT (26) | 0.5, 0.25, 0.125 | 0.5, 0.25, 0.125, **1** |
| R9G9B9E5 (67) | 0.5, 0.25, 0.125 | 0.5, 0.25, 0.125, **1** |
| R8_UNORM (61) | 1 | 1, 0, 0, **1** |
| B5G6R5_UNORM (85) | all ones | 1, 1, 1, **1** |

### R9G9B9E5 decode

2,048 generated words, covering all 32 exponents and spread mantissas.
Shader reads match `victory_formats::packed_float::decode_rgb9e5` bit
for bit (worst relative difference 0).

### What a write keeps

The same value was written by a render-target write and by a typed UAV
store; the two agreed for every value and format. Values are decoded
from the stored bits.

| written | RGBA16F (10) | R11G11B10 (26) | R9G9B9E5 (67) |
|---|---|---|---|
| −1 | **−1** | 0 | 0 |
| NaN | **NaN** | NaN | 0 |
| +INF | **+INF** | +INF | 65408 |
| −INF | **−INF** | 0 | 0 |
| 70000 | **65504** | 65024 | 65408 |
| 65504 | 65504 | 65024 | 65408 |
| 65408 | 65408 | 65024 | 65408 |
| 1 + 3·2⁻¹² (nearer the upper step) | 1 | 1 | 1 |
| 1 + 2⁻¹¹ (a tie) | 1 | 1 | 1 |
| 1e-8 | 0 | 0 | 0 |
| −0 | +0 | 0 | 0 |

- **WARP rounds float writes toward zero.** For 1 + 3·2⁻¹² in RGBA16F,
  round-to-nearest-even gives 1.0009766 and WARP stores 1. This follows
  §3.2.2. M1's precision table used round-to-nearest-even encoders, so
  its worst errors are about half of what an RTZ implementation gives
  (one full step rather than half a step). The hardware's rounding was
  not measured (no physical GPU workloads).
- Finite overflow saturates (70000 → 65504 in RGBA16F). It does not
  become INF.
- **RGBA16F is not equivalent to R9G9B9E5 in range or sign.** It keeps
  negatives, NaN and ±INF, and allows up to 65504 where R9G9B9E5 clamps
  to 0, 0 and 65408. R11G11B10 matches R9G9B9E5's sign rule but keeps
  NaN and INF, and its largest finite value is 65024.

### Blending with destination alpha

The target was cleared to (0.25, 0.5, 0.75, alpha 0). The source colour
is (1, 0.5, 0.25, 0.5).

| blend | R11G11B10 (no alpha) | RGBA16F (alpha 0 stored) |
|---|---|---|
| src·DEST_ALPHA | 1, 0.5, 0.25 | 0, 0, 0 |
| dst·INV_DEST_ALPHA | 0, 0, 0 | 0.25, 0.5, 0.75 |
| src·SRC_ALPHA_SAT + dst | 0.25, 0.5, 0.75 | 0.75, 0.75, 0.875 |

### Casts and copies

- `CastingFullyTypedFormatSupported` is true on WARP. A typed
  R8G8B8A8_UNORM texture read through an `_SRGB` view follows the ideal
  sRGB curve within 1.2e-7. Alpha is not converted. An R8G8B8A8_UINT
  view of the same texture reads the bytes as integers.
- CopyTextureRegion R8G8B8A8_UNORM → UNORM_SRGB, R9G9B9E5 → R32_UINT and
  R32_UINT → R9G9B9E5 are all bit-exact.

### 16-bit colour against the RGBA8 stand-in

Generated ramp of 64 texels. WARP renders both 16-bit formats natively.

| format | worst difference, r/g/b | alpha |
|---|---|---|
| B5G5R5A1 (86) | 0.0164 / 0.0164 / 0.0168 (about half a 5-bit step) | native keeps 0 or 1 (0.4 → 0, per §3.2.3.6); the stand-in keeps the fraction: worst difference **0.494** |
| B4G4R4A4 (115) | 0.0314 (half a 4-bit step, 1/30) | 0.0314 |

### Footprints

On 201 generated descriptions, `resource::copyable_footprints` (what the
title gets from the device) equals the adapter's
`GetCopyableFootprints` in offsets, formats, sizes, row pitches, row
counts, row sizes and totals. The descriptions cover 22 formats,
including BC1–BC7, R9G9B9E5 and B4G4R4A4; 2D and 3D; mips and arrays;
and odd sizes. No difference was found.

## Confirmed defects, fixed

### Fix 1: same-family views of typed textures lost their format (`b51fa8d`)

`descriptor/host.rs` `fits` gave every SRV/UAV of a fully typed host
texture the texture's own format. An sRGB view of a UNORM texture read
without its decode, a UNORM view of an sRGB texture decoded anyway, and
a UINT view read normalized floats. RTVs of the same texture already
kept the title's format. D3D12 allows these casts (relaxed casting), so
this was a defect, not a host limit.

**Correction.** A view keeps its format when `resource::cast_allowed`
holds (same family, both typed colour formats, not float with non-float,
not SNORM with UNORM) and the host reports
`CastingFullyTypedFormatSupported` (asked once). Every other view behaves
as before. No resource is recreated, copied or made typeless.

**Regression.** `warp_a_view_of_a_typed_texture_keeps_an_allowed_cast`.
- Before: 28→29 gave 28, 29→28 gave 29, 87→91 gave 87, 28→30 gave 28.
- After: all four kept their format. The sRGB view of a generated ramp is
  within 1.2e-7 of the sRGB curve. The refused casts 41→42 (float→uint)
  and 28→31 (UNORM→SNORM) still take the texture's format.

### Fix 2: stand-in alpha read where R9G9B9E5 has none (`b098255`)

On a host that does not render R9G9B9E5 (NVIDIA; WARP does render it),
the target lives in RGBA16F. Shader views returned the stand-in's stored
alpha, while R9G9B9E5 reads 1.

**Correction.** Views of a host copy where `resource::alpha_implied(title,
host)` holds have every component the title's mapping takes from alpha
set to FORCE_VALUE_1. A view without a description gets the whole-texture
view D3D12 would make, with that mapping. Only the descriptor changes.

**Regression.** `warp_views_of_an_rgb9e5_stand_in_read_alpha_one`. The
stand-in holds alpha 0.25; the reference is a native R9G9B9E5 texture.
- Before: `[0.5, 0.25, 2.0, 0.25]` against `[0.5, 0.25, 2.0, 1.0]`. With
  a mapping that takes red from alpha: red 0.25 against 1.0.
- After: identical for the identity mapping, the alpha-into-red mapping
  and a view without description.

### Fix 3: blending read the stand-in's alpha as destination alpha (`5c8964e`)

**Correction.** `GraphicsState::take_targets` notes the slots whose alpha
is implied. After the pipeline stream is read, `implied_alpha_blended`
rewrites those slots' factors to their values with Ad = 1:
- colour factors: DEST_ALPHA → ONE, INV_DEST_ALPHA → ZERO,
  SRC_ALPHA_SAT → ZERO;
- alpha factors: DEST_ALPHA, DEST_COLOR and SRC_ALPHA_SAT → ONE;
  INV_DEST_ALPHA and INV_DEST_COLOR → ZERO.

A shared blend is first split per target, so other targets keep theirs.
The rewritten blend is part of the pipeline's description and key.

**Regression.** `warp_blend_into_an_rgb9e5_stand_in_takes_destination_alpha_one`.
Before, the three blends in the destination-alpha table above differed
(stand-in against a target without alpha). After, all are equal. The
control blend SRC_ALPHA/INV_SRC_ALPHA, which does not read destination
alpha, was equal before and after.
`only_targets_with_implied_alpha_change_their_blend` checks that an RGBA8
target sharing the blend keeps DEST_ALPHA.

None of the three corrections adds copies, allocations, barriers or
synchronization.

## Allocation measurements

The title's own size is the console layout (`resource::allocation_info`).
Host sizes are WARP's `GetResourceAllocationInfo` for a render target.
A card's sizes may differ in alignment; the texel sizes are 4 bytes
(R9G9B9E5, R11G11B10, RGBA8), 8 bytes (RGBA16F) and 2 bytes (the 16-bit
formats).

| title format → stand-in | 1280×720 | 1920×1080 | 2560×1440 | 3840×2160 | stand-in / title |
|---|---|---|---|---|---|
| R9G9B9E5 → RGBA16F (default), title / stand-in bytes | 3,932,160 / 7,405,568 | 8,847,360 / 16,646,144 | 15,728,640 / 29,491,200 | 33,423,360 / 66,387,968 | 1.88–1.99 |
| R9G9B9E5 → R11G11B10 (`VICTORY_RGB9E5_STAND_IN=r11g11b10`) | 3,932,160 / 3,735,552 | 8,847,360 / 8,323,072 | 15,728,640 / 14,745,600 | 33,423,360 / 33,226,752 | 0.94–0.99 |
| B5G5R5A1 or B4G4R4A4 → RGBA8 | 1,966,080 / 3,735,552 | 4,718,592 / 8,323,072 | 7,864,320 / 14,745,600 | 16,711,680 / 33,226,752 | 1.76–1.99 |

A native R9G9B9E5 target on WARP would take 3,735,552 to 33,226,752
bytes, the same as R11G11B10. So the default stand-in costs about
+8.3 MB at 1080p and +33 MB at 2160p for each such target.

## Conversion costs

1920×1080, best of several runs, release build. WARP emulates the GPU on
the CPU, so its times only compare passes with each other.

| conversion | cost |
|---|---|
| CPU reference encode, 3 floats → R9G9B9E5 (`packed_float::encode_rgb9e5`, one thread) | 61.9 ms (29.9 ns/texel) |
| CPU reference decode R9G9B9E5 → 3 floats | 14.1 ms |
| CPU reference encode, 3 floats → 3 halves | 112.7 ms |
| WARP compute pass RGBA16F → R9G9B9E5 (typed UAV store, 8×8 groups) | 4.9 ms |
| WARP compute pass RGBA16F → RGBA16F (same format, for comparison) | 5.4 ms |

The three fixes cost nothing per frame. They change a descriptor's mapping
or format, or a pipeline's blend factors, and are computed once when the
view or pipeline is made.

## Review of the abstraction

| area | finding |
|---|---|
| Resource creation (`host_texture_as`) | Formats go through `pc_format` (console depth formats → D24S8), then `target_format` for targets and UAVs, then typeless for depth that shaders read and for sRGB with UAV. Flags are kept to the PC set; depth loses its UAV flag (to a colour twin). The stand-ins are reviewed under limitations. |
| Typed and typeless views | **Fix 1.** Typeless host copies get the title's format (`view_format`). See limitation 6 for views without a description. |
| Shader component mapping | Texture views pass the title's mapping through. Buffer views reset it, because the console has none. **Fix 2.** |
| Missing-channel semantics | Native formats follow DXGI (table above). Stand-ins: **Fix 2** for alpha; limitation 2 for B5G5R5A1 alpha. |
| Range, sign, NaN, INF | Measured per format (table above). The stand-in gap is limitation 1. |
| Render-target and UAV writes | Measured to agree with each other on WARP for all three float formats. |
| Blend factors | **Fix 3.** Integer targets already had blending turned off (`integer_targets_unblended`). |
| Uploads and readbacks | Footprints match the adapter. Upload and readback of generated ramps are bit-exact. |
| Cross-format copies | Same family and the documented reinterpret pairs are bit-exact. Copies between a stand-in and title-format texels are skipped (limitation 3). |
| Resource barriers | `host::legal_for` removes states a resource's flags forbid (RT, UAV, depth, denied SRV), as D3D12 requires. No fixture showed a missing or wrong barrier, so nothing changed. |
| Resource lifetime | Descriptor slots keep a reference to the host resource they view (`Kept`), and the fixture keeps its own objects alive until its list has run. No defect was demonstrated, so nothing changed. |

## Remaining limitations

1. **RGBA16F stand-in range.** Writes keep negatives, NaN, ±INF and up
   to 65504, where R9G9B9E5 stores 0, 0, 0 or 65408 and at most 65408.
   No resource-side state can clamp a write. Matching R9G9B9E5 needs
   `clamp(isnan(x) ? 0 : x, 0, 65408)` on the output (SV_Target or typed
   UAV store) of translated shaders writing such targets. That is a
   shader translator change, which belongs to Antigravity's M2a work.
   Note it is not a precision difference: the stand-in is more precise.
2. **B5G5R5A1 one-bit alpha in its RGBA8 stand-in.** The stand-in keeps
   a written alpha of 0.4 (worst difference 0.494 measured), where the
   format keeps 0 or 1. That alpha then also reaches DEST_ALPHA blends.
   Colour channels differ by half a 5-bit or 4-bit step (quantization
   only). The same output quantization in the translator would remove
   both differences.
3. **Copies between a stand-in and title-format texels are skipped**
   (`list.rs` `unlike`). D3D12 has no R9G9B9E5 ↔ RGBA16F copy, so this
   needs a conversion pass in the list. One such pass measures 4.9 ms
   per 1080p target on WARP. No synthetic fixture yet drives a title
   copy through the list, so it was left as it is.
4. **Float↔integer and SNORM↔UNORM views** of typed textures still get
   the texture's format (for example an R32_UINT UAV of an R32_FLOAT
   texture, used for atomics): they read numbers, not the bits
   reinterpreted. D3D12 refuses these casts on typed resources. A fix
   would make such host copies typeless when made, which can cost colour
   compression on some cards; no fixture of a title-side failure exists.
5. **Write rounding on the card is not measured.** WARP rounds toward
   zero. M1's precision table assumed round-to-nearest-even. Measuring a
   card needs the shared GPU safety infrastructure, which is not yet
   verified.
6. **Render target views without a description** of a typeless host
   copy are made as a 2D view of mip 0 (`descriptor.rs`,
   `RtvRecord::host_desc`). An array target would get slice 0 only,
   where D3D12 makes a view of every slice. This was found in review;
   there is no fixture yet, because it needs a title-side RTV record.
7. **Fix 3 and per-draw target formats.** If a draw binds a view whose
   format differs from the one the pipeline declares (`with_formats`),
   the blend rewritten for the declared R9G9B9E5 slot is kept. That is
   right for any bound format without alpha, but not for a bound format
   with real alpha in that slot. Not seen in any fixture.
8. **`resolve`** passes the title's format without `pc_format`. It
   matters only for the console's depth formats 118–120, which a resolve
   should not get. Found in review; unverified.
9. **R9G9B9E5 rounding** in D3D's own rule was not found in the spec
   text. WARP's results (RTZ-like, all 1 here) are recorded, not
   asserted against a spec.

## Shared test interface (for Codex, M2 coordination)

`crates/victory-gpu/src/fixture.rs`, compiled for tests only:

- `Warp::new() -> Option<Warp>`: a WARP device, queue and list, holding
  `indirect::tests::warp_turn()` so that only one test uses the adapter
  at a time. `None` means no WARP, and the test returns.
- Resources: `tex_desc`, `Warp::texture(desc, state, clear)`,
  `Warp::buffer(size, UPLOAD | READBACK | CUSTOM)`.
- Data: `Warp::upload(texture, sub, tight_rows, state)`,
  `Warp::read(texture, sub, state) -> tight_rows`, `Warp::bytes(buffer)`.
- Work: `Warp::compute(hlsl_with_root_signature, &[Bound::Shader | Bound::Unordered], groups)`,
  `Warp::draw(ps, target, format, blend)`, `Warp::clear`,
  `Warp::copy_texture`, `Warp::load_texels(texture, srv) -> Vec<[f32; 4]>`,
  `Warp::supports(format, support1)`.
- References: `f16_to_f32` / `f32_to_f16` (RNE, every finite half
  round-trips), `hlsl(f32)` for exact shader literals, `blend`, `opaque`,
  `constant_ps`, `srv_2d`, `uav_2d`, `uav_structured`.

All data is generated by the test. Nothing reads files.

## Test runs

- Baseline `cb769ec`, `cargo test -p victory-gpu --lib -- --test-threads=1`:
  382 passed, 0 failed, 34 ignored.
- `5c8964e`, same command: 399 passed, 0 failed, 35 ignored.
- Before-fix runs, saved for Fixes 1–3 and quoted above: 5 failed (3
  views, 2 blend). After: 7 of 7 passed.
- Workspace (`cargo test --workspace -- --test-threads=1`): 1,050 passed, 1 failed, 48 ignored. The one failure is `xtask` `policy::tests::repository_passes_policy`, the upstream `tools/` files M1 already recorded (M1: 1,028 passed, 1 failed, 46 ignored).
- Measurements: `cargo test --release -p victory-gpu --lib -- --ignored --nocapture measure_stand_in --test-threads=1`.

## Not done, by the task's rules

- No title was started, no title asset or log was read, and nothing was
  tuned from a title.
- Nothing ran on the physical GPU.
- No general shader translator change was made (Antigravity's area); the
  output clamp and quantization in limitations 1 and 2 are left there.
- No barrier or synchronization was changed, because no fixture showed a
  failure.
