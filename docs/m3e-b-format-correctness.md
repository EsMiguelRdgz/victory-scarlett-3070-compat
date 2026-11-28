# Scarlett M3E-B / M3E-B-R — Standard Graphics Format Correctness

## 1. References & Scope

- **Repository:** `EsMiguelRdgz/victory-scarlett-3070-compat` (private)
- **Authoritative integration baseline:** `integration/m2-validated-candidate` at `63d718cdcd8ba151299005bcd57f2b97112a0573` (PR #11; tree `9cd3a7cb01ed534ca838b342ea371bdf5e97ff0b`)
- **Original M3E-B candidate:** `antigravity/m3e-b-format-correctness` — source `f7fc01718520571f4ac7eac19a9e92e25fdcaaae`, report `4292d3b386a916919883622c1d74ba56847d6c71`
- **M3E-B-R remediation branch:** `antigravity/m3e-b-remediation`
- **M3E-B-R remediation source commit:** `290b9580527e2ebe72894a258798b9e3583818a0`
- **Rust toolchain:** `1.98.1` (`1.98.1-x86_64-pc-windows-msvc`, pinned in `rust-toolchain.toml`)
- **Scope:** Discovery findings **E3** and **E5**, M3E-A follow-ups **TD-M3EA-6** through **TD-M3EA-9**, and targeted M3E-B-R remediations **R1**–**R4**, validated exclusively on D3D12 WARP with original synthetic resources. No CI workflow changes, no M3E-C work, no M3D changes, and no `m1-compat` modifications were made.

## 2. PR #11 CI Run Status (`46177998928`)

Checked via `gh run view 46177998928 --repo EsMiguelRdgz/victory-scarlett-3070-compat`:

- **Status:** `completed` / **Conclusion:** `failure`
- **Failed step:** Step 5 (`Clippy`, `cargo clippy ... -- -D warnings` on Rust `1.98.1`), reporting 108 pre-existing lint errors in `victory-gpu (lib)` across untouched files (e.g., `watch.rs`, `pagekinds.rs`, `pipeline/known.rs`).
- **Assessment:** Completely pre-existing (inherited from `<= 6303eff`) and unrelated to M3E-A, M3E-B, or M3E-B-R. M3E-B / M3E-B-R touched lines introduce zero new warnings.

## 3. Changes Implemented

### B1 & R1 — Discovery E3: Standard D3D12 Format Compatibility

- **`crates/victory-gpu/src/resource.rs`:** Added `pub(crate) fn is_typeless(format: u32) -> bool` identifying the 22 typeless DXGI family heads.
- **`crates/victory-gpu/src/descriptor/host.rs` (`fits`):**
  - **R1 (Typed resource + same-family typeless view normalization):** When a texture resource is **typed** (`!typeless`) and a view requests the **same family's typeless format** (e.g., `R8G8B8A8_TYPELESS` over `R8G8B8A8_UNORM`, or `R32_TYPELESS` over `R32_FLOAT`), `fits()` normalizes `*format = d.Format` and returns `true` — preserving the previously supported resource-format fallback (semantically equivalent to `DXGI_FORMAT_UNKNOWN` on a typed resource) without creating a native typeless descriptor or performing an unsupported numerical conversion.
  - Rejects typeless view formats over **typeless** resources (`typeless && is_typeless(view)`) and **cross-family** typeless views (`family(view) != family(own)`).
  - Refuses disallowed same-family casts on typed textures (e.g., `R32_FLOAT` viewed as `R32_UINT`, `R8G8B8A8_UNORM` viewed as `R8G8B8A8_SNORM`, or when `CastingFullyTypedFormatSupported` is false) by returning `false` so the slot receives a typed null view via `null_for`, rather than silently rewriting `*format = d.Format`.
  - Preserves legal typed views of typeless resources, legal relaxed casts (`cast_allowed` + `CastingFullyTypedFormatSupported`), sRGB-to-linear UAV normalization, and stand-in target format (`R9G9B9E5_SHAREDEXP` in `R16G16B16A16_FLOAT`).

| Resource Format | View Format | Policy Result | Reason |
| --- | --- | --- | --- |
| Typeless (`R32_TYPELESS`) | Typed same-family (`R32_FLOAT`, `R32_UINT`) | Allowed (view format kept) | Legal typed view of typeless resource |
| Typeless (`R8G8B8A8_TYPELESS`) | `DXGI_FORMAT_UNKNOWN` (`0`) or typeless | Refused (`false`, counted) | D3D12 forbids unknown/typeless view formats on typeless resources |
| Typed (`R8G8B8A8_UNORM`, `R32_FLOAT`) | Same-family typeless (`R8G8B8A8_TYPELESS`, `R32_TYPELESS`) | Normalized (`*format = d.Format`) | R1: unambiguous concrete resource format; no native typeless descriptor |
| Typed (`R8G8B8A8_UNORM`) | Cross-family typeless (`R32_TYPELESS`) | Refused (`false`, counted) | Cross-family mismatch |
| Typed (`R8G8B8A8_UNORM`) | Allowed relaxed cast (`SRGB`, `UINT`) | Allowed (view format kept) | `cast_allowed && CastingFullyTypedFormatSupported` |
| Typed (`R32_FLOAT`, `RGBA8_UNORM`) | Disallowed cast (`R32_UINT`, `RGBA8_SNORM`) | Refused (`false`, counted -> typed null) | E3: no silent own-format fallback |
| Any | Cross-family (`RGBA8` vs `R32`) | Refused (`false`, counted -> typed null) | Incompatible DXGI family |
| Stand-in (`RGBA16F` for `RGB9E5`) | Title format (`R9G9B9E5_SHAREDEXP`) | Allowed (`d.Format`, alpha=1) | Stand-in target mapping preserved |
| Any UAV | sRGB format (`*_UNORM_SRGB`) | Normalized to linear twin | D3D12 forbids sRGB UAVs |

### R2 — Format Refusal Accounting

- **`crates/victory-gpu/src/descriptor/views.rs`:** Added `Refusal::Format = 6` and expanded `REFUSED` to `[AtomicU64; 7]`.
- **`crates/victory-gpu/src/descriptor/host.rs` (`make_twinned`):** Integrated SRV and UAV `fits()` refusals into `views::refused(ViewKind::Shader | ViewKind::Unordered, Refusal::Format, dimension)` alongside existing `views::srv` / `views::uav` refusal accounting.
- **`crates/victory-gpu/src/descriptor/m3ea_tests.rs`:** Updated `refused()` / `delta()` helper array length from `6` to `7`.

### B2 — Discovery E5: Linear and sRGB Format Pairs

- **`crates/victory-gpu/src/resource.rs`:** Expanded `SRGB` from 3 to all 7 documented DXGI sRGB/linear pairs:
  - `(29, 28)` (`R8G8B8A8_UNORM_SRGB` -> `R8G8B8A8_UNORM`)
  - `(72, 71)` (`BC1_UNORM_SRGB` -> `BC1_UNORM`)
  - `(75, 74)` (`BC2_UNORM_SRGB` -> `BC2_UNORM`)
  - `(78, 77)` (`BC3_UNORM_SRGB` -> `BC3_UNORM`)
  - `(91, 87)` (`B8G8R8A8_UNORM_SRGB` -> `B8G8R8A8_UNORM`)
  - `(93, 88)` (`B8G8R8X8_UNORM_SRGB` -> `B8G8R8X8_UNORM`)
  - `(99, 98)` (`BC7_UNORM_SRGB` -> `BC7_UNORM`)
- Added `pub(crate) fn srgb_linear(format: u32) -> Option<u32>` used by `fits()` and `null_uav_format()`.
- **Production-usage note (R3):** All seven pairs in `resource::SRGB` are accurate DXGI sRGB/linear twins, but the four newly added BC entries (`BC1`, `BC2`, `BC3`, `BC7`) currently have **no production consumer** (D3D12 forbids UAVs on block-compressed textures, so `fits()`'s UAV sRGB normalization and `resource.rs`'s `ALLOW_UNORDERED_ACCESS` path only exercise uncompressed sRGB formats). The native WARP BC1/BC2/BC3/BC7 decoding fixtures verify hardware sRGB vs linear sampling on WARP and do **not** establish production consumption of those four table entries.

### B3 — Descriptor Hardening (`TD-M3EA-6` through `TD-M3EA-9`)

- **`TD-M3EA-6` (`descriptor/views.rs::rebase_srv`):** Guarded mip-count clamping with `*count != u32::MAX && *count != 0` so invalid `MipLevels == 0` on `base > 0` held copies stays `0` and is refused by `views::srv` as `Refusal::Mips`.
- **`TD-M3EA-7` (`descriptor/views.rs::rtv`, `dsv`):** Rejected `Format == DXGI_FORMAT_UNKNOWN (0)` on typeless resources (`s.typeless`) and rejected explicit typeless view formats unconditionally with `Refusal::Typeless`.
- **`TD-M3EA-8` (`host.rs::Host::null_rtv`):** Sanitized unknown (`0`), typeless, depth/stencil (`20, 40, 45, 55, 21, 22, 46, 47`), and block-compressed (`70..=84, 94..=99`) formats to `DXGI_FORMAT_R8G8B8A8_UNORM` while preserving valid typed colour formats (including `R11G11B10_FLOAT`).
- **`TD-M3EA-9` (`descriptor/host.rs::null_kind`, `null_uav_desc`, `null_uav_format`):** Resolved `View::Unordered(r, _, None)` via `resource::whole_view_words(*r)` to preserve whole-texture dimension and format, and added `null_uav_format` to preserve typed UAV-compatible formats (mapping sRGB to linear and falling back to `R32_UINT` only for unknown/typeless/BC/96-bit/BGRX formats).

## 4. B4 & M3E-B-R Regression and Numerical WARP Fixture Evidence

`crates/victory-gpu/src/descriptor/m3eb_tests.rs` (6 active tests + 1 `#[ignore]` release benchmark):

| Test | Decision-Layer Checks | Executed WARP GPU Readback / Native Creation | Result |
| --- | --- | --- | --- |
| `m3eb_e3_format_compatibility_matrix_and_warp_readbacks` | `fits()` accepts typeless->typed & relaxed casts; refuses 9 disallowed/cross-family/typeless cases | `R32_TYPELESS` sampled as `R32_FLOAT` (`1.0, -2.5, 0.25, 42.0`) and `R32_UINT` (exact IEEE-754 bits via CS); `RGBA8_UNORM` as `SRGB` (`< 1e-3`) and `UINT` (`[128, 64, 192, 255]`); device alive | PASS |
| `m3eb_e5_bc_srgb_and_linear_warp_numerical_decoding` | All 7 `SRGB` pairs, `srgb_linear`, `family`, `is_typeless`, `cast_allowed`, typed BC relaxed cast | Native WARP sampling of synthetic 4x4 BC1, BC2, BC3, and BC7 (Mode 6) blocks via linear and sRGB SRVs (`< 1e-2` error; `linear - srgb > 0.20`); device alive *(verifies native WARP BC sRGB decode, not production consumption of BC `SRGB` entries)* | PASS |
| `m3eb_td_m3ea_6_rebase_srv_preserves_zero_mips_and_refuses` | `rebase_srv` preserves `MipLevels == 0` on 2D and 2DArray (`Err(Refusal::Mips)`); valid `MipLevels == 4` rebases to `2` (`Ok(())`) | N/A (pure descriptor validation) | PASS |
| `m3eb_td_m3ea_7_and_8_typeless_rtv_dsv_refused_and_null_rtv_safe` | `views::rtv`/`views::dsv` refuse `Format == 0` on typeless & typeless view formats | Production `Host::rtv`/`Host::dsv` on WARP typeless textures return `None` (+4 `REFUSED[Typeless]`); valid typed views succeed; `Host::null_rtv` across 7 formats keeps WARP device alive | PASS |
| `m3eb_td_m3ea_9_null_uav_preserves_format_and_whole_texture_dimension` | `null_kind` preserves typed formats & sRGB->linear across 8 explicit cases + 3D/2DArray `View::Unordered(res, 0, None)` via `whole_view_words` | WARP `CreateUnorderedAccessView(None, None, Some(&desc), slot)` succeeds for all 10 generated null UAVs; device alive | PASS |
| `m3eb_r1_typed_resource_typeless_view_normalization_and_r2_format_refusal_accounting` | R1: `fits()` normalizes same-family typeless views over typed `RGBA8_UNORM`/`R32_FLOAT` and refuses cross-family/typeless-on-typeless/disallowed casts; R2: `HostHeap::make_at` increments `REFUSED[Refusal::Format]` for SRV & UAV refusals and does not increment for normalized SRV | WARP `load_texels` reads exact uploaded RGBA8 `[64/255, 128/255, 192/255, 1.0]` and R32F `[1.5, -3.25, 0.5, 7.0]` through normalized descriptors; `HostHeap::make_at` creates native descriptors on live WARP host; both devices alive | PASS |

## 5. Corrected Mutation Testing Evidence (R3)

### Original M3E-B Candidate (`f7fc0171`) & Independent Review

- **Five original mutations detected through meaningful behavioral assertions:** `M1` (B1 disallowed cast fallback), `M2` (B1 typeless view guard), `M4` (`TD-M3EA-6` `rebase_srv` zero-mip clamp), `M5` (`TD-M3EA-7` `views::rtv` typeless/unknown check), and `M6` (`TD-M3EA-9` hardcoded `R32_UINT` in `null_uav_desc`).
- **Original `M3` excluded from behavioral count:** Original `M3` (modifying `resource::SRGB`) failed compilation and does **not** count as behavioral detection.
- **Independent reviewer mutations:** Three additional reviewer mutations were independently detected during M3E-B review.

### New M3E-B-R Behavioral Mutations (`290b9580`)

Each remediation mutation was verified to **compile cleanly (`cargo test --no-run` exit `0`)** before executing its guarding test on WARP, then restored (`git diff HEAD --quiet` verified clean):

| ID | Target | Mutated Defect | Compile Exit | Test Run Exit | Verdict |
| --- | --- | --- | ---: | ---: | --- |
| MR1 | R1 | Disable same-family typeless normalization branch in `fits()` | `0` | `101` | **BEHAVIORAL_DETECTED** |
| MR2 | R1 | Drop `!typeless &&` so typeless-on-typeless normalizes instead of refusing | `0` | `101` | **BEHAVIORAL_DETECTED** |
| MR3 | R2 | Skip `views::refused(..., Refusal::Format, ...)` on SRV `fits()` refusal in `make_twinned` | `0` | `101` | **BEHAVIORAL_DETECTED** |
| MR4 | R2 | Skip `views::refused(..., Refusal::Format, ...)` on UAV `fits()` refusal in `make_twinned` | `0` | `101` | **BEHAVIORAL_DETECTED** |

## 6. Performance Comparison (Release WARP, `f7fc0171` vs `63d718cd`)

Measured with `m3eb_perf_format_validation_and_descriptor_creation_benchmark` (`--release`, 500 warmup batches, 5,000 timed samples of 64 calls each, single-threaded WARP):

| Metric | Baseline (`63d718cd`) Median / P95 | M3E-B (`f7fc0171`) Median / P95 | Delta |
| --- | --- | --- | --- |
| `fits()` (mixed typed/typeless/BC/refused) | `31.2 ns` / `32.0 ns` per call | `36.3 ns` / `37.1 ns` per call | `+5.1 ns` median (`+5.1 ns` P95) |
| `fits() + CreateShaderResourceView` | `135.9 ns` / `139.1 ns` per call | `139.1 ns` / `140.6 ns` per call | `+3.2 ns` median (`+1.5 ns` P95, `+2.4%`) |

R1 and R2 add only a single branch on typeless views and an atomic counter increment on the cold refusal path (zero allocations or locks).

## 7. Standardized Validation Results (M3E-B-R `290b9580`)

Executed serially on D3D12 WARP via `tools/test-synthetic.ps1` (`--test-threads=1`):

| Configuration | Entered | Executed | Passed | Failed | Ignored | Unavailable | Delta vs M3E-B (`4292d3b3`) | Delta vs Baseline (`63d718cd`) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | --- | --- |
| **Default** | 1,154 | 1,122 | 1,122 | 0 | 59 | 32 | `+1 passed` | `+6 passed, +1 ignored` |
| **All features (`-Diagnostics`)** | 1,213 | 1,181 | 1,181 | 0 | 60 | 32 | `+1 passed` | `+6 passed, +1 ignored` |

Additional gates:
- `cargo +1.98.1 run --locked -p xtask -- policy`: **PASS** (`407 files ok` at M3E-B source `f7fc0171`; `408 files ok` at original report head `4292d3b3` and M3E-B-R `290b9580`)
- `git diff --check 63d718cd..HEAD`: **PASS** (0 whitespace/conflict issues)
- `rustfmt --check crates/victory-gpu/src/descriptor/m3eb_tests.rs`: **PASS** (formatting applied only to newly introduced code; two pre-existing formatting discrepancies remain in untouched lines)

## 8. Remaining Limitations (R4) & Technical Debt

- **Hardware-dependent null UAV format support (R4):** `null_uav_format` preserves typed UAV-compatible formats (including `DXGI_FORMAT_R11G11B10_FLOAT`, `R16G16B16A16_FLOAT`, `R32_FLOAT`, `R32_SINT`, `R8G8B8A8_UNORM`) and has been validated on D3D12 WARP. While D3D12 allows typed null UAV creation for formats supported by the device, typed UAV format support (particularly optional/extended formats such as `R11G11B10_FLOAT` or additional typed UAV load/store formats) varies across physical GPU tiers and driver versions. No speculative hardware compatibility logic was added; physical-GPU null UAV format behavior is deferred for later controlled synthetic validation.
- **BC `SRGB` table entries:** The four BC sRGB/linear pairs in `resource::SRGB` currently have no production consumer.
- **Technical debt closed:** `TD-M3EA-6`, `TD-M3EA-7`, `TD-M3EA-8`, and `TD-M3EA-9` remain closed in `docs/technical-debt.md`. M3E-C and remaining open debt items (`TD-M3D-1..7`, `TD-M3EA-1..5`) remain out of scope.
