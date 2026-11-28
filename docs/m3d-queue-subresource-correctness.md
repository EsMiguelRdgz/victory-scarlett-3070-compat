# Scarlett M3D — Queue Synchronization and Texture Subresource Correctness

## 1. Provenance & Scope

- **Repository:** `EsMiguelRdgz/victory-scarlett-3070-compat`
- **Approved Integration Base:** `5439e1f63841b13186e646e7d553e42b0d10553c` (`integration/m2-validated-candidate`)
- **Isolated Worktree & Branch:** `antigravity/m3d-queue-subresource-correctness` (not merged; primary `m1-compat` at `cb769ec` untouched)
- **Commits on Branch:**
  1. `aae4a34` — `test(m3d): add Phase 5 queue sync and subresource transition baseline benchmark`
  2. `ea47995` — `feat(m3d): fix cross-queue synchronization and per-subresource texture state tracking`
  3. `a54b432` — `feat(m3d): harden ahead copy-queue error handling and page-mapping fence sync`
  4. `e6ed0fb` — `test(m3d): add 10 numerical WARP queue-sync and subresource fixtures`
  5. Final report commit — `docs(m3d): publish queue synchronization and texture subresource report`
- **Scope:** Original synthetic fixtures and WARP (`VICTORY_D3D12_WARP=1`) exclusively. Accepted dynamic descriptor allocator (`M3C-2AR`) and scoped descriptor publication gate (`M3C-2V`) were not redesigned.

---

## 2. Phase 1 — Reevaluation of M3A P4 & P6 Findings at `5439e1f6`

| ID | M3A Finding | Status at `5439e1f6` | M3D Disposition |
| :--- | :--- | :--- | :--- |
| **P4-1** | `relay_card_back` on `COPY` queue reads `shadow.buffer` concurrently with `DIRECT`-queue writes without cross-queue `Signal`/`Wait` | **Confirmed (Critical)** | **Fixed** (`ea47995`): `copy_queue.Wait(&self.fence, landed_fence)` for `DIRECT -> COPY` and `RELAY_COPY_PENDING` drained via GPU-side `self.queue.Wait(&fence, sent)` under `Host::submitted` for `COPY -> DIRECT` (no CPU stall). |
| **P4-2** | `texture::ahead` copy-queue worker ignores `copy()` errors (still calls `finish(jobs)` and resets allocator), times out while in flight in `listed()`/`drain()`, and lacks `HostList` transition sync | **Confirmed (High)** | **Fixed** (`a54b432`, `ea47995`): `Worker::copy` verifies `GetCompletedValue() >= value && != u64::MAX`; post-submit failures keep jobs alive and enter `host::fail` instead of calling `finish(jobs)` or resetting `self.allocator`; pre-submit failures revert cleanly; `ahead::sync_on_queue` issues GPU-side `queue.Wait` in `HostList::prelude()` and `ahead::listed()`. |
| **P4-3** | `pool::pages::map_jobs` discards `queue.Signal` errors and `pages::texture` calls `host.queue().Wait` outside `host.submitted` | **Confirmed (Medium)** | **Fixed** (`a54b432`, `ea47995`): `map_jobs` checks `queue.Signal` and calls `host::fail` on error; `pages::ready_on` checks `GetCompletedValue()` and `queue.Wait` `HRESULT`; direct-queue `Wait` is serialized under `Host::submitted` right before `ExecuteCommandLists`. |
| **P6-C1** | Whole-resource barrier collapse (`ALL_SUBRESOURCES`) in `host_barrier`, `HostList::transition`, `HostList::states`, `HostTexture::state`, `ensure_state`, partial uploads | **Confirmed (Critical)** | **Fixed** (`ea47995`): Implemented `SubresourceStates` (`Uniform(u32)` / `PerSubresource(Vec<u32>)`) on `HostTexture` and `ListTextureState` (`Whole` / `PerSubresource`) on `HostList` with zero-allocation fast path, auto-collapse on convergence, and per-subresource `host_barriers`, `ensure_subresource_state`, and partial-upload transitions. |
| **P6-C2** | Same-texture `copy_texture_region` and `resolve` between distinct subresources `A != B` clobber `src` state when transitioning `dst` | **Confirmed (High)** | **Fixed** (`ea47995`): `copy_texture_region` and `resolve` call `ensure_subresource_state` with `src_sub` and `dst_sub` independently. |
| **P6-C3** | Split depth-read / stencil-write (`READ_ONLY_DEPTH`) and typeless 1-plane depth detection (`R32_TYPELESS = 39`, `R16_TYPELESS = 53`) in `draw.rs::depth_state` | **Confirmed (High)** | **Fixed** (`ea47995`): Added `39` and `53` to `ONE_PLANE` and introduced `depth_plane_states()` so 2-plane depth-stencil textures (`D24S8`/`D32S8`/`R24G8_TYPELESS`/`R32G8X24_TYPELESS`) transition plane 0 (depth) and plane 1 (stencil) independently. |
| **P6-S1** | Enhanced barriers (`barrier_groups`) ignore `_groups` and emit only a global UAV barrier | **Confirmed (Medium, structural)** | **Deferred**: All host texture uses already emit explicit state transitions via `ensure_state`/`ensure_subresource_state`; global UAV barrier preserves compute/buffer ordering without speculative console enhanced-barrier ABI parsing. |
| **P6-S2** | `COMMON` buffer implicit-promotion on intra-list UAV write → Root SRV read (`indirect::clamp`, `indirect::batch::record`, `host::card_compare`) | **Suspected (Medium)** | **Deferred**: Cannot be verified via D3D12 Debug Layer on this host (`ID3D12InfoQueue` unavailable); WARP executes cleanly. |

---

## 3. Phase 2 & Phase 3 — Architecture & Production Changes

- **Cross-Queue Synchronization ([host.rs](file:///D:/Victory%20Scarlett/Source/vs-m3d-queue-subresource/crates/victory-gpu/src/host.rs), [ahead.rs](file:///D:/Victory%20Scarlett/Source/vs-m3d-queue-subresource/crates/victory-gpu/src/texture/ahead.rs), [pages.rs](file:///D:/Victory%20Scarlett/Source/vs-m3d-queue-subresource/crates/victory-gpu/src/pool/pages.rs)):**
  - All three cross-queue dependencies (`relay_card_back` COPY ↔ DIRECT, `texture::ahead` COPY → DIRECT, and `pool::pages` mapping queue → DIRECT) now use explicit GPU-side `ID3D12CommandQueue::Wait` serialized under `Host::submitted` (zero unconditional CPU waits; asynchronous execution preserved).
  - Unconfirmed or failed `Signal` / `Wait` / `GetCompletedValue() == u64::MAX` paths enter the runtime's fatal GPU error contract (`host::fail`), preventing allocator resets or premature completion marking.
- **Per-Subresource State Tracking ([resource.rs](file:///D:/Victory%20Scarlett/Source/vs-m3d-queue-subresource/crates/victory-gpu/src/resource.rs), [host.rs](file:///D:/Victory%20Scarlett/Source/vs-m3d-queue-subresource/crates/victory-gpu/src/host.rs), [list.rs](file:///D:/Victory%20Scarlett/Source/vs-m3d-queue-subresource/crates/victory-gpu/src/list.rs), [texture.rs](file:///D:/Victory%20Scarlett/Source/vs-m3d-queue-subresource/crates/victory-gpu/src/texture.rs), [draw.rs](file:///D:/Victory%20Scarlett/Source/vs-m3d-queue-subresource/crates/victory-gpu/src/draw.rs)):**
  - `HostTexture` caches `(mip_levels, array_size, planes, subresources)` at creation and tracks `subresource_states: Mutex<SubresourceStates>` (`Uniform(u32)` fast path, promoting to `PerSubresource(Vec<u32>)` on divergence and auto-collapsing back to `Uniform` when all subresources converge).
  - `HostList::states` tracks `ListTextureState` (`Whole` fast path vs `PerSubresource(Vec<Option<(first, current)>>)`), leaving untouched subresources unbarriered in `HostList::prelude()` and cleanly supporting repeated execution of closed command lists.

---

## 4. Phase 4 — Numerical WARP Regression Fixtures ([m3d_tests.rs](file:///D:/Victory%20Scarlett/Source/vs-m3d-queue-subresource/crates/victory-gpu/src/m3d_tests.rs))

All 10 fixtures execute inside independent child processes guarded by 30-second watchdogs under `VICTORY_D3D12_WARP=1`:

| # | Test Name | Coverage Type | Verified Behavior |
|---:|---|---|---|
| 1 | `m3d_1_independent_mip_levels_numerical_warp` | Native WARP readback + structural | 4-mip RGBA8 texture with distinct patterns; per-mip state divergence (`COPY_DEST` vs `PIXEL_SHADER_RESOURCE`) and exact readback of all 4 mips. |
| 2 | `m3d_2_independent_array_slices_numerical_warp` | Native WARP readback + structural | 4-slice × 2-mip array texture (8 subresources); slice 2 transitioned independently; exact readback of all 8 subresources. |
| 3 | `m3d_3_copy_to_direct_queue_dependency_numerical_warp` | Native WARP readback | `COPY` queue writes `0xCAFE_BEEF`, signals `copy_fence`; `DIRECT` queue waits on GPU (`queue.Wait`) and reads back `0xCAFE_BEEF`. |
| 4 | `m3d_4_direct_to_copy_queue_dependency_numerical_warp` | Native WARP readback | `DIRECT` queue writes `0xDEAD_C0DE`, signals `direct_fence`; `COPY` queue waits on GPU and reads back `0xDEAD_C0DE`. |
| 5 | `m3d_5_same_texture_distinct_subresource_copy_numerical_warp` | Native WARP readback + structural | Same-texture slice 0 → slice 1 copy (`P6-C2`); verifies slice 0 remains `COPY_SOURCE` while slice 1 is `COPY_DEST` and both read back `0xA1B2_C3D4`. |
| 6 | `m3d_6_partial_update_preserves_untouched_subresources_numerical_warp` | Native WARP readback + structural | Updates only mip 2 (`0xF0F0_F0F0`); verifies mips 0, 1, 3 keep both `PIXEL_SHADER_RESOURCE` state and original texels. |
| 7 | `m3d_7_depth_and_stencil_plane_handling_numerical_warp` | Structural + Native WARP readback | Verifies `depth_plane_states` on `R32_TYPELESS`, `R16_TYPELESS`, `D32_FLOAT`, `D16_UNORM`, and 2-plane `D24_UNORM_S8_UINT` (`P6-C3`); executes WARP `ClearDepthStencilView(0.25, 0x5A)`, splits plane 0/1 states, and reads back depth (`~0x400000`) and stencil (`0x5A`). |
| 8 | `m3d_8_repeated_command_list_execution_numerical_warp` | Native WARP readback | Re-executes one closed command list twice with payloads `0x1111_2222` and `0x3333_4444`; verifies prelude re-transitions subresource 0 cleanly. |
| 9 | `m3d_9_delayed_resource_retirement_numerical_warp` | Native WARP readback + structural | Releases guest COM texture and local `Arc` before `host.execute`; verifies `HostList` retains `HostTexture` through numerical readback (`0x5A5A_A5A5`) and drops on `reset()`. |
| 10 | `m3d_10_unconfirmed_fence_completion_rejected_warp` | Native WARP fence contract | Verifies `Host::confirmed_wait` rejects a pre-signaled event wake when `GetCompletedValue() (0) < target (1)` and accepts once signaled to `1`. |

---

## 5. Phase 5 — Performance Comparison (`5439e1f6` Baseline vs M3D `e6ed0fb`)

Release-mode WARP (`--release --locked`, `VICTORY_D3D12_WARP=1`, 3 repetitions, median of 3 repetitions reported, 120 s child watchdog):

| Workload | Baseline Median / P95 (µs) | M3D Median / P95 (µs) | Ratio (Med / P95) | Notes |
|---|---:|---:|---:|---|
| `M3D.1_whole_transitions_32tex` | 28.6 / 38.1 | 30.4 / 37.1 | 1.06× / 0.97× | ~56 ns/transition delta on `Uniform`/`Whole` fast path |
| `M3D.2_direct_submit_8tex_prelude` | 66.8 / 78.6 | 68.7 / 81.1 | 1.03× / 1.03× | Includes `RELAY_COPY_PENDING` + `pages_ready` checks under `submitted` |
| `M3D.3_copy_to_direct_1mib_xfer` | 703.1 / 847.9 | 743.1 / 888.6 | 1.06× / 1.05× | Throughput `1,272.7 → 1,261.5 MiB/s` (99.1%) |

- **Raw JSONL Evidence Digests:**
  - `baseline.jsonl`: `D37C5535F71C5BDA5BF45714B7EE07FEDEDF769302E2844702A97D161B8EF23F`
  - `optimized.jsonl`: `6133071DE26DF5A92455457523B8C974F6E8B320AF52C96E3DE1DE3CBC795384`

---

## 6. Phase 6 — Standardized Workspace Validation & Remaining Limitations

| Check | Entered | Executed | Passed | Failed | Ignored | Unavailable |
|---|---:|---:|---:|---:|---:|---:|
| Default serial WARP workspace (`--locked --test-threads=1`) | 1,124 | 1,092 | **1,092** | **0** | 58 | 32 |
| `--all-features` serial WARP workspace (`--locked --test-threads=1`) | 1,183 | 1,151 | **1,151** | **0** | 59 | 32 |
| `cargo +1.98.1 xtask policy` | — | — | **390 files ok** | 0 | — | — |
| `git diff --check 5439e1f6..HEAD` | — | — | **Clean** | 0 | — | — |

### Explicit Disclosure of Unavailable Capabilities & Remaining Limitations
- **32 unavailable tests** (excluded from executed/passed counts): physical GPU / SM 6.6 / RDNA tests gated by `VICTORY_TEST_HARDWARE_GPU=1`, console/PC shader compiler tests, and 2 D3D12 Debug Layer / `ID3D12InfoQueue` tests (Debug Layer not enabled on this host).
- **Deferred items:** `P6-S1` (enhanced barrier `D3D12_BARRIER_GROUP` parsing) and `P6-S2` (`COMMON` buffer UAV-write → Root SRV promotion verification, which requires an active D3D12 Debug Layer `ID3D12InfoQueue`).
- Texture format conversion, mip-view interpretation, and typed-null descriptor validation remain scoped to **M3E**.
