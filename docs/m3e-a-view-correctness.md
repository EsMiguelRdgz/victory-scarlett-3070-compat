# M3E-A — Standard D3D12 view translation and bounds correctness

## Provenance

| Item | Commit |
| --- | --- |
| Integration baseline (verified) | `6303eff94ef88a2bc9b31b7f644fac7ca737394a` (PR #10), tree `f4e81d7be42c499e6475734810d5aea921395843` |
| Branch | `claude/m3e-a-view-correctness` (isolated worktree, not merged) |
| Source | `91ae3e4` (implementation and tests), `93f6f30` (mutation and benchmark tools, lint cleanups) = **`93f6f300c091b6366b99fe1c2f85697dacfa1973`** |
| Report | the commit that adds this file (`git log -1 -- docs/m3e-a-view-correctness.md`) |

Scope: discovery findings E1, E2 and E4 of `docs/m3e-discovery.md`, and their production-path regressions. E3, E5–E7 (M3E-B/C), the M3D architecture and the open TD-M3D items are untouched. Original synthetic resources, documented D3D12 rules and WARP only.

## 1. Findings and decisions

| Finding | Confirmed defect | Decision |
| --- | --- | --- |
| **E1** level rebasing | Host copies are held from a later title level only for single-slice, single-sample 2D textures without target or unordered access (`resource::base_level`, `fills`). So only shader views can name a held copy, but shaders declare such textures as `Texture2D` **or `Texture2DArray`**. `from_base` rebased only `TEXTURE2D`, and `first_mip` (the level a view asks the copy to hold) read only `TEXTURE2D`. A 2D array view of level *n* therefore read title level *n + base*, or a level the copy lacks, and never asked for the levels it starts at | `views::rebase_srv` shifts both dimensions (`MostDetailedMip`, `MipLevels`, `ResourceMinLODClamp`). `first_mip` reads both. UAV, RTV and DSV need no rebase: their textures are never held (documented in `rebase_srv`) |
| **E2** bounds validation | Title view descriptions reached `CreateShaderResourceView`/`UnorderedAccessView`/`RenderTargetView`/`DepthStencilView` unchecked. **On WARP, one SRV naming a level past its texture removes the device** (`DXGI_ERROR_INVALID_CALL`, 0x887A0001; measured on the baseline, see Performance) | `descriptor::views` checks each view, against the resource it will name, after every other translation and immediately before the native call. Refusals are counted by reason (`views::REFUSED`) and logged once per view kind |
| **E4** typed nulls | Described shader views already got a null of the title's dimension (`null_like`). Two gaps: (a) a refused **whole-texture** view (no description) got the 2D RGBA8 null whatever the texture's dimension; (b) every typed null was RGBA8 UNORM, also where the shader declares an integer type | `null_for` is split into the decision `null_kind` and its creation. (a) The dimension D3D12 gives the whole-texture view (`resource::whole_view_words`: 1D, 1D array, 2D, 2D array, 2D MS, 2D MS array or 3D; never a cube). (b) The title's format where it is a typed colour format, RGBA8 otherwise |

One normalisation is applied: `ArraySize` / `NumCubes` of `-1` is not documented for D3D12 views. It is read as "every slice from the first on" and written out as that count (counted in `views::NORMALIZED`), so the native call only receives documented values. `MipLevels` and 3D `WSize` of `-1` are documented, and passed through unchanged.

## 2. Supported and unsupported combinations

Checked against the host resource: dimension *D*, levels *L*, array size or depth *A*, samples *S*, planes *P*. The resource is the colour twin for depth UAVs.

| View | Dimensions accepted (resource) | Rules | Refused, then |
| --- | --- | --- | --- |
| SRV | 1D, 1D array (1D); 2D, 2D array (2D, S = 1); 2D MS, 2D MS array (2D, S > 1); 3D (3D); cube (2D, S = 1, A ≥ 6); cube array (2D, S = 1) | `MostDetailedMip < L`; `MipLevels ≥ 1` and `MostDetailedMip + MipLevels ≤ L`, or `-1`; `FirstArraySlice + ArraySize ≤ A`, `ArraySize ≥ 1`; `First2DArrayFace + 6·NumCubes ≤ A`; `PlaneSlice < P`, and for planar depth-stencil formats the plane the view format reads (`R24_UNORM_X8`/`R32_FLOAT_X8X24`: 0, `X24_G8_UINT`/`X32_G8X24_UINT`: 1). A buffer view of a texture is refused | Typed null of the title's view (`null_for`) |
| UAV | 1D, 1D array, 2D, 2D array (S = 1), 3D | `MipSlice < L`; slices as SRV; 3D `FirstWSlice + WSize ≤ max(1, A >> MipSlice)`, or `WSize = -1`; planes as SRV | Typed null UAV of the title's dimension |
| RTV | 1D, 1D array, 2D, 2D array (S = 1), 2D MS, 2D MS array (S > 1), 3D | As UAV | `Host::rtv` → `None`: a clear is left out (clearing a null RTV is invalid), and a draw binds `Host::null_rtv` (writes dropped) |
| DSV | 1D, 1D array, 2D, 2D array, 2D MS, 2D MS array | `MipSlice < L`; slices as SRV | `Host::dsv` → `None`: a clear is left out and the draw binds no depth view (D3D12 has no null DSV) |
| RTV/DSV without a description | Any typed resource | The resource must not be typeless | As above |
| SRV/UAV without a description | Any typed resource | Unchanged: `fits` already refuses typeless ones | Null of the whole-texture dimension (E4) |

**Unsupported, by explicit decision, each with a debt item:**
- Multisampled UAVs are refused (TD-M3EA-4).
- Depth-view `Flags` are not validated (TD-M3EA-3).
- A refused bound target gets a 2D null RTV (TD-M3EA-2).
- Slots of unknown kind keep the 2D RGBA8 null (TD-M3EA-5).
- An exhausted constant-buffer scratch keeps its pre-existing 2D null (TD-M3EA-1).
- View **formats** stay with `fits` (M3E-B).
- Buffer views, samplers, and the unmirrored placed-texture UAVs are unchanged.

## 3. Modified files

| File | Change | Why it is in scope |
| --- | --- | --- |
| `descriptor/views.rs` (new) | The rules, refusal counters, `rebase_srv`, unit tests of every boundary | E1, E2 |
| `descriptor/host.rs` | `from_base` delegates to `rebase_srv`. SRV and UAV checked before `Create*View`. `null_for` split into `null_kind`; whole-texture null; `null_srv_desc` keeps typed formats | E1, E2, E4 |
| `descriptor.rs` | `mod views` | — |
| `host.rs` | `Host::rtv`/`Host::dsv` validate and return `Option`; `Host::null_rtv`; plane pass skips a refused view (cannot happen: one level and slice) | E2 |
| `draw.rs`, `list.rs` | Bind `null_rtv` / no depth view for a refused target; leave a clear out | E2 (the refusal policy's callers) |
| `compose.rs`, `pipeline/host.rs`, `resource.rs` (test) | `.expect` on description-less views of typed targets, which are never refused | Signature change only |
| `resource.rs` | `first_mip` reads 2D array views; `whole_view_words`; `test_texture` (test helper) | E1, E4 |
| `descriptor/m3ea_tests.rs` (new) | Production-path WARP regressions | A4 |
| `tools/m3ea/mutate.ps1`, `tools/m3ea/view-bench.rs` (new) | Mutation check and benchmark, kept for re-runs (not compiled by default) | A4, performance |

There are no new allocations on the view path, no global locks or synchronization, and no infrastructure change. Validation adds one `GetDesc` per view and integer comparisons.

## 4. Production-path regression evidence

All fixtures go through production entry points:
- `HostHeap::make_at`, which makes the view, or the typed null of a refused one, into a real shader-visible host heap;
- the placed-texture path (`View::Placed` → `placed_texture` → `want_level(first_mip)` → host copy);
- the production upload (`texture::upload`);
- `Host::rtv` and `Host::dsv`.

Each check is the result of the production call, or the production decision function (`null_kind`) where WARP reads zeros through any null. Original compute shaders read the made descriptors and are read back on WARP. None of the tests re-implements the logic it guards.

| Test | Finding | Kind | What it shows |
| --- | --- | --- | --- |
| `descriptor::host::m3ea_tests::e1_a_2d_array_view_of_a_held_copy_reads_the_level_it_names` | E1 | Production path, numerical | A placed linear R8G8B8A8_UINT texture with 7 levels, level *m* holding `0x10 + m`, its copy held from level 2. Through the production upload, a 2D view of level 3 reads `0x13`, and a **2D array view of level 3 reads `0x13`** (it read `0x15` before) |
| `…e1_a_2d_array_view_asks_for_the_levels_it_starts_at` | E1 | Production path | A 2D array view from level 1 regrows the copy from level 1 (it asked for level 0 before) |
| `…e2_shader_views_at_and_past_their_bounds` | E2 | Production path, numerical | 3 levels × 2 slices. At the bounds (last level and slice, `MipLevels -1`, `ArraySize -1` normalised) the views read the subresource they name. Past them (level 3, levels 1..4, slices 1..3, plane 1, a 3D view, a cube of 2 slices), each is refused for its own reason and reads zeros, with the device alive |
| `…e2_unordered_views_at_and_past_their_bounds` | E2 | Production path | UAVs at the bounds (2D array, 3D slices of a level, `WSize -1`) are made. Past them (level, slices, 3D depth of a level, dimension) each is refused for its reason and gets a null UAV |
| `…e2_target_and_depth_views_at_and_past_their_bounds` | E2 | Production path, numerical | `Host::rtv` at the bound clears level 1 (readback `0xff0000ff`). Past it: no view, no clear, level 1 untouched. `Host::dsv` at the bound is made; past it, a 2D MS view of a 1-sample texture, and a description-less view of the typeless depth copy are each refused for their reason |
| `…e4_typed_null_views_follow_the_declared_dimension` | E4 | Production path, numerical | Refused 1D, 1D array, 3D and cube views get nulls of those dimensions and of the title's typed format, read as zeros by shaders declaring them. The whole-texture null of a typeless 3D texture is 3D. A 6-slice texture's whole view is a 2D array, never a cube |
| `descriptor::views::tests::{srv_boundaries, planes_follow_the_view_format, cubes_and_depth_ranges, rebase_covers_2d_and_2d_array_views}` | E1, E2 | Structural (the rules) | Each rule at its last valid value and its first invalid one; overflowing sums refused, not wrapped |

While this was being built, the fixtures caught one design error. Clearing a null RTV crashes WARP (0xC0000005). The first refusal policy gave a refused target a null RTV in every path, including `clear_rtv`. The policy in §2 keeps null RTVs for bound slots only.

## 5. Mutation testing

`pwsh -NoProfile -File tools/m3ea/mutate.ps1 -TargetDir target/m3ea` restores each file after its run. The tree matched the commit afterwards (`git diff --quiet`).

| Mutant | Guarding test | Result |
| --- | --- | --- |
| M1 2D array views not rebased (E1) | `e1_a_2d_array_view_of_a_held_copy_reads_the_level_it_names` | Detected |
| M2 2D array views ask for level 0 (E1) | `e1_a_2d_array_view_asks_for_the_levels_it_starts_at` | Detected |
| M3 mip ranges not checked (E2) | `e2_shader_views_at_and_past_their_bounds` | Detected |
| M4 slice ranges not checked (E2) | `e2_shader_views_at_and_past_their_bounds` | Detected |
| M5 planes not checked (E2) | `e2_shader_views_at_and_past_their_bounds` | Detected |
| M6 3D depth ranges not checked (E2) | `e2_unordered_views_at_and_past_their_bounds` | Detected |
| M7 target views not checked (E2) | `e2_target_and_depth_views_at_and_past_their_bounds` | Detected |
| M8 depth views not checked (E2) | `e2_target_and_depth_views_at_and_past_their_bounds` | Detected |
| M9 description-less views of typeless resources accepted (E2) | `e2_target_and_depth_views_at_and_past_their_bounds` | Detected |
| M10 whole-texture null is 2D (E4) | `e4_typed_null_views_follow_the_declared_dimension` | Detected |
| M11 typed nulls always RGBA8 (E4) | `e4_typed_null_views_follow_the_declared_dimension` | Detected (re-run with `-Only M11` after correcting a quoting error in the script's own mutant) |

All 11 were detected.

## 6. Synthetic performance

**Method.** `tools/m3ea/view-bench.rs` uses only APIs both trees have: `HostHeap::make_at`, and `Host::rtv` / `Host::dsv` with their results ignored. It compiles unchanged into the baseline `6303eff` and into M3E-A. Release, WARP, 16 logical CPUs, 20,000 timed calls per point after 2,000 warmup, three repetitions per process, three processes per side alternating, each under a 900 s watchdog. The texture is RGBA8 64×64 with 2 slices, 7 levels, target and UAV; the depth texture is D32 64×64 with 7 levels. Cells are p50 / p95 / p99 in µs; `Instant` resolution on this host is 0.1 µs.

| Workload | Baseline `6303eff` | M3E-A |
| --- | ---: | ---: |
| V.1 SRV 2D (levels 1..4) via `make_at` | 0.20 / 0.30 / 0.30 | 0.20 / 0.30 / 0.30 |
| V.2 SRV 2D array | 0.20 / 0.30 / 0.30 | 0.20 / 0.30 / 0.30 |
| V.3 SRV of the whole texture | 0.20 / 0.20 / 0.30 | 0.20 / 0.20 / 0.20 |
| V.4 UAV 2D array | 0.20 / 0.30 / 0.30 | 0.20 / 0.30 / 0.30 |
| V.5 RTV 2D array | 0.10 / 0.10 / 0.10 | 0.10 / 0.20 / 0.20 |
| V.6 DSV 2D | 0.10 / 0.10 / 0.10 | 0.10 / 0.20 / 0.20 |
| V.7 SRV naming a level past its texture | 2.30 / 2.40 / 2.50, and **the device is removed** (`0x887A0001`) | 0.20 / 0.20 / 0.20 (refused, typed null, device alive) |

- **Valid views** cost the same as the baseline to within one timer tick (0.1 µs at p95 for RTV and DSV: one `GetDesc` and the checks).
- **The invalid view** is the headline result. On the baseline it reaches `CreateShaderResourceView` and removes WARP's device on its first call; a check before and after V.7 showed the device `Ok` before and removed after. Every later baseline call therefore ran on a removed device, so baseline cells use repetition 1 of each process only (3 samples), and M3E-A cells use all 9.
- These are WARP CPU costs and say nothing about physical-GPU descriptor cost.

The raw JSONL files stayed local (`target/m3ea-bench`, not committed). SHA-256:
- `base-1`: `bea9920ff0bda6703a9b63d9c230af97c2e0030b26242b565157e3ad4da9c0b4`
- `base-2`: `5fc265cb0eb7513b8409300d45dc60fcb2e5e1af4c1112a95f15d2e354684476`
- `base-3`: `9563b246bb2672bb297d7da136dfa4edbbd8ee147b227ef5d0a49dd4c8c3650f`
- `m3ea-1`: `12f9d8a1baa7b1ca3c0dcf73e66b997fe73da0dc8047b81cdbab59dc30c31aab`
- `m3ea-2`: `c76969901ba02cd00c15b3bb2b6ab7cee3013e5ec32f8abd7243a85e3e1f649d`
- `m3ea-3`: `86711619cc5d083dd46aeb25b6e11514b09b9f3bcc094d3f9bdcea9f268cd2a0`

## 7. Validation

Source `93f6f300c091b6366b99fe1c2f85697dacfa1973`, Rust 1.98.1, WARP, serial wrappers (`--test-threads=1`, inherited `VICTORY_*`/`RUST_TEST_*` cleared), each suite under an independent 90-minute `timeout` watchdog. Counts are from each run's `report.json`. A test that printed `VICTORY_UNAVAILABLE` counts as unavailable, not passed. *Unique* is the number of distinct `binary::test` names.

| Suite | Unique | Entered | Executed | Passed | Failed | Ignored | Unavailable | Cargo exit / complete |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| Default (`tools/test-synthetic.ps1 -TargetDir target/m3ea`) | 1,206 | 1,148 | 1,116 | 1,116 | 0 | 58 | 32 | 0 / true |
| All features (`-Diagnostics`) | 1,266 | 1,207 | 1,175 | 1,175 | 0 | 59 | 32 | 0 / true |

Against the integrated baseline (1,106 / 1,165 passed), both suites gained exactly this package's 10 tests: 4 in `descriptor::views::tests` and 6 in `descriptor::host::m3ea_tests`. Ignored and unavailable are unchanged; the benchmark is not compiled into the crate. The 32 unavailable cases are the same set as at M3D (20 SM 6.6 hardware device, 4 physical GPU, 4 console or PC compiler, 2 Debug Layer / InfoQueue, 1 wave size, 1 RDNA card).

| Check | Result |
| --- | --- |
| Asset policy (`xtask policy`, whole tree) | `asset policy: 405 files ok` |
| `git diff --check 6303eff..HEAD` | clean |
| Rustfmt (new files) | applied |
| Clippy (`-p victory-gpu --lib --tests`) | 124 findings, the same count as the baseline `6303eff`, none in the new files |
| Pre-commit policy hook on each commit | ok |

The local reports are `target/m1b-reports/6ef78c44-ada8-4806-92a7-f7ec4f958d7a` (default) and `target/m1b-reports/70377036-5fed-4103-89b0-ad8d9594dd35` (all features); they were not committed.

## 8. Limitations and technical debt

- WARP implements the D3D12 reference rules and survives some invalid views a driver might not, and the reverse. The baseline's device removal shows WARP does reject at least out-of-range SRVs. Nothing here is extrapolated to physical GPUs.
- The D3D12 Debug Layer / `ID3D12InfoQueue` is unavailable on this host. Refusals are shown by counters, by the device surviving, and by numerical reads, not by validation messages.
- A null descriptor reads zeros through any declared dimension on WARP. The dimension and format of nulls are therefore asserted on the production decision (`null_kind`), not observed through the GPU.
- New debt items: TD-M3EA-1 to TD-M3EA-5 in `docs/technical-debt.md` (null CBV on scratch exhaustion, the dimension of null RTVs, DSV flags, multisampled UAVs, slots of unknown kind).
- TD-M3D-1 to TD-M3D-7 are unchanged.
