# Scarlett M3E-B — Standard Graphics Format Correctness

## 1. References & Scope

- **Repository:** `EsMiguelRdgz/victory-scarlett-3070-compat` (private)
- **Authoritative integration baseline:** `integration/m2-validated-candidate` at `63d718cdcd8ba151299005bcd57f2b97112a0573` (PR #11; tree `9cd3a7cb01ed534ca838b342ea371bdf5e97ff0b`)
- **Implementation branch:** `antigravity/m3e-b-format-correctness`
- **Source commit:** `f7fc01718520571f4ac7eac19a9e92e25fdcaaae`
- **Scope:** Strictly restricted to Discovery findings **E3** and **E5** and M3E-A follow-up items **TD-M3EA-6** through **TD-M3EA-9**, validated exclusively on D3D12 WARP with original synthetic resources. No M3E-C work, no M3D changes, and no `m1-compat` modifications were made.

## 2. PR #11 CI Run Status (`46177998928`)

Checked via `gh run view 46177998928 --repo EsMiguelRdgz/victory-scarlett-3070-compat`:

- **Status:** `completed` / **Conclusion:** `failure`
- **Failed step:** Step 5 (`Clippy`, `cargo clippy ... -- -D warnings` on Rust `1.98.0`), reporting 108 pre-existing lint errors across untouched files (e.g., `crates/victory-gpu/src/watch.rs`, `crates/victory-gpu/src/pagekinds.rs`, `crates/victory-gpu/src/pipeline/known.rs` — `clippy::let_and_return`, `clippy::manual_is_multiple_of`, `clippy::unnecessary_cast`, `dropping_copy_types`).
- **Assessment:** Completely pre-existing and unrelated to M3E-A or M3E-B. All M3E-B additions were checked to introduce zero new warnings.

## 3. Changes Implemented

### B1 — Discovery E3: Standard D3D12 Format Compatibility

- **`crates/victory-gpu/src/resource.rs`:** Added `pub(crate) fn is_typeless(format: u32) -> bool` identifying the 22 typeless DXGI family heads.
- **`crates/victory-gpu/src/descriptor/host.rs` (`fits`):**
  - Rejects any typeless view format (`is_typeless(view)`) on texture SRVs/UAVs instead of letting a typeless view format reach `CreateShaderResourceView` / `CreateUnorderedAccessView`.
  - Refuses disallowed same-family casts on typed textures (e.g., `R32_FLOAT` viewed as `R32_UINT`, `R8G8B8A8_UNORM` viewed as `R8G8B8A8_SNORM`, or when `CastingFullyTypedFormatSupported` is false) by returning `false` so the slot receives a typed null view via `null_for`, rather than silently rewriting `*format = d.Format`.
  - Preserves legal typed views of typeless resources, legal relaxed casts (`cast_allowed` + `CastingFullyTypedFormatSupported`), sRGB-to-linear UAV normalization, and stand-in target format (`R9G9B9E5_SHAREDEXP` in `R16G16B16A16_FLOAT`).
  - Updated `warp_a_view_of_a_typed_texture_keeps_an_allowed_cast` to assert refusal of disallowed casts.

| Resource Format | View Format | Policy Result | Reason |
| --- | --- | --- | --- |
| Typeless (`R32_TYPELESS`) | Typed same-family (`R32_FLOAT`, `R32_UINT`) | Allowed (view format kept) | Legal typed view of typeless resource |
| Typeless (`R8G8B8A8_TYPELESS`) | `DXGI_FORMAT_UNKNOWN` (`0`) or typeless | Refused (`false`) | D3D12 forbids unknown/typeless view formats |
| Typed (`R8G8B8A8_UNORM`) | Allowed relaxed cast (`SRGB`, `UINT`) | Allowed (view format kept) | `cast_allowed && CastingFullyTypedFormatSupported` |
| Typed (`R32_FLOAT`, `RGBA8_UNORM`) | Disallowed cast (`R32_UINT`, `RGBA8_SNORM`) | Refused (`false` -> typed null) | E3: no silent own-format fallback |
| Any | Cross-family (`RGBA8` vs `R32`) | Refused (`false` -> typed null) | Incompatible DXGI family |
| Stand-in (`RGBA16F` for `RGB9E5`) | Title format (`R9G9B9E5_SHAREDEXP`) | Allowed (`d.Format`, alpha=1) | Stand-in target mapping preserved |
| Any UAV | sRGB format (`*_UNORM_SRGB`) | Normalized to linear twin | D3D12 forbids sRGB UAVs |

### B2 — Discovery E5: Linear and sRGB Format Pairs

- **`crates/victory-gpu/src/resource.rs`:** Expanded `SRGB` from 3 to all 7 documented DXGI sRGB/linear pairs:
  - `(29, 28)` (`R8G8B8A8_UNORM_SRGB` -> `R8G8B8A8_UNORM`)
  - `(72, 71)` (`BC1_UNORM_SRGB` -> `BC1_UNORM`)
  - `(75, 74)` (`BC2_UNORM_SRGB` -> `BC2_UNORM`)
  - `(78, 77)` (`BC3_UNORM_SRGB` -> `BC3_UNORM`)
  - `(91, 87)` (`B8G8R8A8_UNORM_SRGB` -> `B8G8R8A8_UNORM`)
  - `(93, 88)` (`B8G8R8X8_UNORM_SRGB` -> `B8G8R8X8_UNORM`)
  - `(99, 98)` (`BC7_UNORM_SRGB` -> `BC7_UNORM`)
- Added `pub(crate) fn srgb_linear(format: u32) -> Option<u32>` used by both `fits()` and `null_uav_format()`.

### B3 — Descriptor Hardening (`TD-M3EA-6` through `TD-M3EA-9`)

- **`TD-M3EA-6` (`crates/victory-gpu/src/descriptor/views.rs::rebase_srv`):** Guarded mip-count clamping with `*count != u32::MAX && *count != 0` so invalid `MipLevels == 0` on `base > 0` held copies stays `0` and is refused by `views::srv` as `Refusal::Mips`.
- **`TD-M3EA-7` (`crates/victory-gpu/src/descriptor/views.rs::rtv`, `dsv`):** Rejected `Format == DXGI_FORMAT_UNKNOWN (0)` on typeless resources (`s.typeless`) and rejected explicit typeless view formats unconditionally with `Refusal::Typeless`.
- **`TD-M3EA-8` (`crates/victory-gpu/src/host.rs::Host::null_rtv`):** Sanitized unknown (`0`), typeless, depth/stencil (`20, 40, 45, 55, 21, 22, 46, 47`), and block-compressed (`70..=84, 94..=99`) formats to `DXGI_FORMAT_R8G8B8A8_UNORM` while preserving valid typed colour formats (including `R11G11B10_FLOAT`).
- **`TD-M3EA-9` (`crates/victory-gpu/src/descriptor/host.rs::null_kind`, `null_uav_desc`, `null_uav_format`):** Resolved `View::Unordered(r, _, None)` via `resource::whole_view_words(*r)` to preserve whole-texture dimension and format, and added `null_uav_format` to preserve typed UAV-compatible formats (mapping sRGB to linear and falling back to `R32_UINT` only for unknown/typeless/BC/96-bit/BGRX formats).

## 4. B4 Regression & Numerical WARP Fixture Evidence

Added `crates/victory-gpu/src/descriptor/m3eb_tests.rs` (5 active tests + 1 `#[ignore]` release benchmark):

| Test | Decision-Layer Checks | Executed WARP GPU Readback / Native Creation | Result |
| --- | --- | --- | --- |
| `m3eb_e3_format_compatibility_matrix_and_warp_readbacks` | `fits()` accepts typeless->typed & relaxed casts; refuses 9 disallowed/cross-family/typeless cases | `R32_TYPELESS` sampled as `R32_FLOAT` (`1.0, -2.5, 0.25, 42.0`) and `R32_UINT` (exact IEEE-754 bits via CS); `RGBA8_UNORM` as `SRGB` (IEC 61966-2-1 `< 1e-3`) and `UINT` (`[128, 64, 192, 255]`); device alive | PASS |
| `m3eb_e5_bc_srgb_and_linear_warp_numerical_decoding` | All 7 `SRGB` pairs, `srgb_linear`, `family`, `is_typeless`, `cast_allowed`, typed BC relaxed cast | Original synthetic 4x4 BC1, BC2, BC3, and BC7 (Mode 6) blocks sampled on WARP via linear and sRGB SRVs (`< 1e-2` error vs reference; `linear - srgb > 0.20`); device alive | PASS |
| `m3eb_td_m3ea_6_rebase_srv_preserves_zero_mips_and_refuses` | `rebase_srv` preserves `MipLevels == 0` on 2D and 2DArray (`Err(Refusal::Mips)`); valid `MipLevels == 4` rebases to `2` (`Ok(())`) | N/A (pure descriptor validation) | PASS |
| `m3eb_td_m3ea_7_and_8_typeless_rtv_dsv_refused_and_null_rtv_safe` | `views::rtv`/`views::dsv` refuse `Format == 0` on typeless & typeless view formats | Production `Host::rtv`/`Host::dsv` on WARP typeless textures return `None` (+4 `REFUSED[Typeless]`); valid typed views succeed; `Host::null_rtv` across 7 formats keeps WARP device alive | PASS |
| `m3eb_td_m3ea_9_null_uav_preserves_format_and_whole_texture_dimension` | `null_kind` preserves typed formats & sRGB->linear across 8 explicit cases + 3D/2DArray `View::Unordered(res, 0, None)` via `whole_view_words` | WARP `CreateUnorderedAccessView(None, None, Some(&desc), slot)` succeeds for all 10 generated null UAVs; device alive | PASS |

## 5. Mutation Testing

Each representative defect was temporarily reintroduced in `f7fc01718520571f4ac7eac19a9e92e25fdcaaae`, verified to fail its guarding test on WARP, and restored (`git diff --quiet` verified clean):

| ID | Target | Mutated Defect | Guarding Test | Outcome |
| --- | --- | --- | --- | --- |
| M1 | B1 / E3 | Revert disallowed-cast refusal in `fits()` to silent `*format = d.Format` | `m3eb_e3_format_compatibility_matrix_and_warp_readbacks` | **DETECTED** (`exit=101`) |
| M2 | B1 / E3 | Disable `is_typeless(view)` guard in `fits()` | `m3eb_e3_format_compatibility_matrix_and_warp_readbacks` | **DETECTED** (`exit=101`) |
| M3 | B2 / E5 | Drop `(99, 98)` (`BC7_UNORM_SRGB`) from `resource::SRGB` | `m3eb_e5_bc_srgb_and_linear_warp_numerical_decoding` | **DETECTED** (`exit=101`) |
| M4 | TD-M3EA-6 | Remove `&& *count != 0` from `views::rebase_srv` | `m3eb_td_m3ea_6_rebase_srv_preserves_zero_mips_and_refuses` | **DETECTED** (`exit=101`) |
| M5 | TD-M3EA-7 | Remove typeless/unknown format guard in `views::rtv` | `m3eb_td_m3ea_7_and_8_typeless_rtv_dsv_refused_and_null_rtv_safe` | **DETECTED** (`exit=101`) |
| M6 | TD-M3EA-9 | Hardcode `DXGI_FORMAT_R32_UINT` in `null_uav_desc` | `m3eb_td_m3ea_9_null_uav_preserves_format_and_whole_texture_dimension` | **DETECTED** (`exit=101`) |

## 6. Performance Comparison (Release WARP)

Measured with `m3eb_perf_format_validation_and_descriptor_creation_benchmark` (`--release`, 500 warmup batches, 5,000 timed samples of 64 calls each, single-threaded WARP):

| Metric | Baseline (`63d718cd`) Median / P95 | M3E-B (`f7fc0171`) Median / P95 | Delta |
| --- | --- | --- | --- |
| `fits()` (mixed typed/typeless/BC/refused) | `31.2 ns` / `32.0 ns` per call | `36.3 ns` / `37.1 ns` per call | `+5.1 ns` median (`+5.1 ns` P95) |
| `fits() + CreateShaderResourceView` | `135.9 ns` / `139.1 ns` per call | `139.1 ns` / `140.6 ns` per call | `+3.2 ns` median (`+1.5 ns` P95, `+2.4%`) |

No heap allocations, locks, or synchronization waits were added to any format-validation or descriptor-creation hot path.

## 7. Standardized Validation Results

Executed serially on D3D12 WARP via `tools/test-synthetic.ps1` (`--test-threads=1`):

| Configuration | Entered | Executed | Passed | Failed | Ignored | Unavailable | Delta vs Baseline (`63d718cd`) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| **Default** | 1,153 | 1,121 | 1,121 | 0 | 59 | 32 | `+5 passed, +1 ignored` (`m3eb_tests`) |
| **All features (`-Diagnostics`)** | 1,212 | 1,180 | 1,180 | 0 | 60 | 32 | `+5 passed, +1 ignored` (`m3eb_tests`) |

Additional gates:
- `cargo +1.98.1 run --locked -p xtask -- policy`: **PASS** (`asset policy: 407 files ok`)
- `git diff --check 63d718cd..f7fc0171`: **PASS** (0 whitespace/conflict issues)
- `rustfmt --check crates/victory-gpu/src/descriptor/m3eb_tests.rs`: **PASS**
- Clippy on M3E-B touched lines: **0 new warnings**

## 8. Technical Debt & Remaining Scope

- Closed **TD-M3EA-6**, **TD-M3EA-7**, **TD-M3EA-8**, and **TD-M3EA-9** in `docs/technical-debt.md` referencing `f7fc01718520571f4ac7eac19a9e92e25fdcaaae`.
- M3E-C and remaining open debt items (`TD-M3D-1..7`, `TD-M3EA-1..5`) remain out of scope for M3E-B.
