# M3E discovery — texture formats, views and sampling

This is a read-only inventory of the integrated source, `claude/m3d-final-integration`, made in preparation for M3E. It implements nothing. It draws only on the code, original synthetic fixtures and documented D3D12 behaviour.

## Inventory

| Area | Where | What exists |
| --- | --- | --- |
| Format tables | `resource.rs` | `element` (bytes and block width per DXGI format, plus the console's 116–120, 189–191) and `pc_format` (console 16-bit depth-stencil 118–120 → 24-bit 45–47). `target_format` maps render or UAV targets the host refuses, found through `CheckFeatureSupport`: B5G5R5A1/B4G4R4A4 → RGBA8 and R9G9B9E5 → RGBA16F. `family` gives typeless families, `numbers` gives the channel interpretation, `cast_allowed` the relaxed fully-typed casts. `stores_alpha`/`lacks_alpha`/`alpha_implied` handle alpha behaviour. `SRGB` pairs R8G8B8A8, B8G8R8A8 and B8G8R8X8; `DEPTH_FORMATS` gives typed depth → typeless; `plane_count` |
| View/resource compatibility | `descriptor/host.rs::fits` | Refuses views without the resource's permission and views of typed depth. Rewrites an sRGB UAV to linear and a stand-in target view to the stand-in. Refuses cross-family views. Keeps an allowed cast only with `CastingFullyTypedFormatSupported`; any other cast takes the texture's own format |
| View construction | `descriptor/host.rs::make_twinned`, `srv_desc`, `uav_desc`, `twin_uav`, `alpha_implied_view`, `from_base`, `tiles::show_from` | The title's 40-byte description is read in host layout with `pc_format` applied. SRVs are rebased for textures held from a later level (`HostTexture::base`, `held_only`) and for levels made on demand. Depth UAVs go to colour twins. Alpha is forced to 1 for stand-ins |
| RTV / DSV | `host.rs::HostList::rtv`/`dsv`, `list.rs` clears, `draw.rs` targets | The title's description is passed to `CreateRenderTargetView`/`CreateDepthStencilView`. `draw.rs::depth_plane_states` gives per-plane depth state (M3D) |
| Null descriptors | `descriptor/host.rs::null_view`, `null_uav_desc`, `make_null` | Null UAVs keep the title's dimension (`null_uavs_keep_the_titles_dimension`). Null SRVs are always `TEXTURE2D` / `R8G8B8A8_UNORM` |
| Samplers | `sampler.rs` (`console`, `Fields::host`), `View::Sampler` | Console sampler words decoded to `D3D12_SAMPLER_DESC` with filter, mip mode, address, anisotropy, comparison, LOD and bias clamps, and border. Three decode unit tests |
| Mip and array handling | `resource.rs` (`mip_count`, `first_mip`, `read_from`), `HostTexture` geometry (M3D), `from_base`, `tiles` | Per-subresource state tracking (M3D). Level rebasing for SRV `TEXTURE2D` only |
| Numerical fixtures | `fixture/references.rs` (M2b, native WARP) | Missing channels and alpha, the R9G9B9E5 decoder, float writes, blend destination alpha, typed-family views, copy reinterpretation, 16-bit stand-ins, copyable footprints |
| More numerical fixtures | `tiles.rs` | One `SampleLevel` test of level clamping |
| More numerical fixtures | `m3d_tests`, `m3dr_tests`, `resource::tests`, `texture::ahead::tests` | Copy and readback of mips, slices, planes and aliases |
| Explicit fallbacks | `fits` (`once!` "view the host does not allow", "view format of another family") → no view. Placed-texture UAVs not mirrored (warned, null). Misaligned CBVs (none). `REFUSED_VIEWS`. Stand-in targets | Each logs once or is counted. Refused SRV/UAV slots get a null view |

## Highest-value correctness gaps

Each gap is ranked by the chance that the title reads wrong values without any sign of it, and by how directly a WARP fixture can prove the fix.

| # | Gap | Evidence | Effect |
| --- | --- | --- | --- |
| E1 | **Level rebasing covers only `TEXTURE2D` SRVs.** `from_base` returns early for other dimensions. UAV `MipSlice` and RTV/DSV mip slices are never rebased for textures held from a later level | `descriptor/host.rs::from_base`; the UAV path has no rebase | Array, cube and 3D views, and every UAV/RTV/DSV of a `base > 0` texture, name the wrong level or a level that does not exist (an invalid view, or a write to the wrong level) |
| E2 | **No bounds validation of view ranges.** Mip, slice and plane ranges in the title's description are passed straight through | `srv_desc`/`uav_desc` are raw reinterpretations, and `fits` checks format only | Out-of-range views are invalid in D3D12; the `fits` doc notes the host removes the device for some invalid views. There is no clamp-or-refuse policy |
| E3 | **A disallowed cast silently converts instead of reinterpreting.** A view whose format is in the same family but is a float↔integer or SNORM↔UNORM cast takes the texture's own format | `fits`, the "shortcut" note | A shader reading `uint` bits of a float texture gets converted numbers instead of the bit pattern |
| E4 | **Null SRVs ignore the view's dimension and format.** `null_view` is always `TEXTURE2D` RGBA8 | `descriptor/host.rs::null_view` | D3D12 defines zeros only for a null descriptor whose dimension matches the shader's declaration (Buffer, Texture2DArray, TextureCube…). A mismatch is undefined, and the results differ by driver |
| E5 | **The sRGB pair table is incomplete.** BC1/BC2/BC3/BC7 sRGB and their UNORM twins (71/72, 74/75, 77/78, 98/99) are missing from `SRGB` | `resource.rs::SRGB` | Any path that keys on `SRGB` (view-format selection for typeless host copies) misses sRGB decoding for BC textures |
| E6 | **No numerical sampling coverage of the sampler translation.** The three `sampler.rs` tests check the decoded fields, not what WARP samples | `sampler.rs` tests; `tiles.rs` has one point-sampled read | Address modes, border colour, comparison, anisotropic/min-max filters and LOD bias are unverified numerically |
| E7 | **No production-path view fixture.** M2b's references use the raw `fixture::Warp` device, not `make_twinned`/`fits` | `fixture/references.rs` | The production view translation (`pc_format`, stand-ins, casts, rebasing, alpha-implied mapping) has no end-to-end WARP readback |

## Proposed M3E scope

1. **View translation policy, covering E1–E3.** Add one function from a title view description and a host texture to an action:
   - *exact* — make the view as described;
   - *rebased* — shift every dimension's level and slice fields by `base`, clamped;
   - *converted* — make the view in another format, explicitly counted;
   - *refused* — make a typed null view.

   Apply it to SRV, UAV, RTV and DSV for every dimension. Replace the silent own-format fallback of E3 with an explicit choice: reinterpret through a typed copy where the bits must survive, or refuse and count the view.
2. **Typed null descriptors (E4).** Make null SRVs in the title view's dimension and format (with a buffer / Texture2D fallback only when the view kind is unknown), matching the existing UAV behaviour.
3. **Format table completion (E5).** Add the BC sRGB pairs. Audit `element`, `family`, `numbers` and `plane_count` against the DXGI format list, with a table-driven unit test against the documented format properties for every format.
4. **Production-path numerical fixtures (E6, E7).** Original synthetic textures are made through the guest resource and view entry points, read by small original compute shaders through the production descriptor path, and read back on WARP:
   - every SRV dimension with level and slice subsets, on a `base > 0` texture and a regular one;
   - UAV writes to a chosen level and slice;
   - RTV and DSV clears of a chosen level;
   - allowed and refused casts;
   - typed null reads per dimension;
   - sRGB decode;
   - sampler address, border, comparison and LOD behaviour with analytically known results.

Not in scope: texture data conversion of title-specific or proprietary formats, BCPack, tiling, physical-GPU behaviour, and the debt items TD-M3D-1 to TD-M3D-7.

## Acceptance criteria

- Each of E1–E5 has a regression that fails on the current source and passes after the change. The regressions drive production code, not a re-implementation, and are checked by mutation as in M3D-V.
- Every title view becomes exactly one of exact / rebased / converted / refused, and converted and refused views are counted in the periodic report.
- No view description reaches `Create*View` with a level, slice or plane outside the host resource.
- Typed null SRVs read zeros per the D3D12 null-descriptor rules for each dimension on WARP.
- Sampling fixtures match analytic expectations within the D3D12 filtering precision tolerance (exact for point sampling).
- The serial default and all-features WARP suites stay green. Asset policy and whitespace checks are clean.
- Default-configuration CPU cost of view creation stays within 5 % of the integrated baseline, measured on a synthetic view-heavy workload.

## Expected validation limitations

- WARP implements the D3D12 reference behaviour. Hardware filtering precision, anisotropic footprints and driver-specific handling of undefined views (exactly what E2/E4 avoid) cannot be observed. Results are not extrapolated to physical GPUs.
- The Debug Layer / `ID3D12InfoQueue` is unavailable on this host. Invalid-view detection relies on structural assertions and the device surviving, not on validation messages.
- SM 6.6, wave-size, RDNA and physical-GPU capability tests stay unavailable (32 in each suite).
- Title-specific view usage can only be inferred from code paths and logged categories. No proprietary title is run to confirm frequencies.
