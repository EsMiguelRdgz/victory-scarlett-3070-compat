# M3A — D3D12 Synchronization, Descriptor Integrity, and Resource Lifetime Audit

**Repository:** `EsMiguelRdgz/victory-scarlett-3070-compat`
**Base Integration Branch / Commit:** `integration/m2-validated-candidate` at `4e3bf499c8e14fe1cb68b48bec626b4b47e841d1`
**Audit Branch / Worktree:** `antigravity/m3a-sync-descriptor-audit` (`D:\Victory Scarlett\Source\vs-m3a-sync-descriptor-audit`)
**Scope:** Read-only source-level audit of general-purpose D3D12 synchronization, descriptor correctness, resource lifetime, queue dependencies, barriers, null descriptors, array/mip views, and synthetic regression coverage.
**Constraints Observed:** Zero production code modified; zero physical GPU workloads executed; no proprietary titles launched or assets inspected; primary working tree and all existing branches/worktrees/executables preserved untouched.

---

## Executive Summary

Auditing `crates/victory-gpu` at `4e3bf49` (which already incorporates M2A shader fixes, M2B `R9G9B9E5` alpha=1 and same-family typed-cast fixes `b098255`/`b51fa8d`, and M2H-R WARP/synthetic validation) identified **33 confirmed defects** and **6 suspected defects** (39 findings total) across Priorities 1–9, including **9 Critical** defects:

| Severity | Confirmed Defects | Suspected Defects |
|---|---:|---:|
| **Critical** | 9 (`P1-1`, `P2-1`, `P3-1`, `P3-2`, `P4-1`, `P5-1`, `P5-2`, `P5-3`, `P6-C1`) | 0 |
| **High** | 20 (`P1-2`, `P1-3`, `P2-2`, `P2-3`, `P2-4`, `P3-3`, `P3-4`, `P4-2`, `P5-4`, `P6-C2`, `P6-C3`, `P7-C1`, `P7-C2`, `P7-C3`, `P8-1`, `P8-2`, `P8-3`, `P9-1`, `P9-2`, `P9-3`) | 0 |
| **Medium** | 4 (`P3-5`, `P4-3`, `P8-4`, `P8-5`) | 5 (`P1-4`, `P2-5`, `P3-S1`, `P6-S1`, `P6-S2`) |
| **Low** | 0 | 1 (`P7-S1`) |

### Highest-Risk Findings Requiring Priority Remediation
1. **Capped-heap dynamic-slot aliasing (`P1-1`, Critical):** On 1M-capped GPUs (NVIDIA), `probe_view_limit` sets `view_heap_limit = 999_999`, while `HostHeap::new` caps mirrored title slots at `fitted = 737_855` and allocates live dynamic tables in `[737_855..999_999)`. Title bindless indices in `[fitted..null)` alias directly into unrelated draws' live dynamic descriptor tables instead of reading the null slot.
2. **GPU UAF on cut command lists under `VICTORY_LIST_HOLD`/`BATCH` (`P2-1`, Critical):** `State::replay` does not reset `self.recording` when cutting a command list onto a new `HostList`, so `made.list_kept` remains `true` from part 0 and part 1 never retains the resource in `HostList::keep`.
3. **Unsound `&'a ID3D12Resource` + missing retention in `host_barrier` (`P3-1`, Critical) and raw `RtvRecord`/`Fence` pointers (`P3-2`, `P5-3`, Critical):** `host_resource`/`twin_resource` return unbounded references after dropping `Arc<HostTexture>`/`Arc<Twin>`, `host_barrier` (`kind 1,2`) never retains them on `HostList`, `RtvRecord` is never invalidated in `descriptor::forget()`, and queued guest `Fence` pointers (`Late::Signal`, `Held::*`, `Job::*`) have no `AddRef`/`Release` (CPU UAF on guest `Release()`).
4. **Unsynchronized copy-queue relay reads (`P4-1`, Critical):** `relay_card_back` on `D3D12_COMMAND_LIST_TYPE_COPY` reads `shadow.buffer` concurrently with in-flight DIRECT-queue `UNORDERED_ACCESS`/`COPY_DEST` writes without cross-queue `Signal`/`Wait`.
5. **Fence-less allocator reuse (`P5-1`, `P5-2`, Critical):** `PreludeSlot::drop` recycles command allocators into `PRELUDE_IDLE` with no GPU fence check, and `Host::submit`/`settle`/`late_helper` ignore `Signal`/`SetEventOnCompletion` errors yet still advance `FINISHED`, call `bury()`, and permit `allocator.Reset()`.
6. **Whole-resource barrier collapse (`P6-C1`, Critical):** `host_barrier`, `HostList::transition`, `HostList::states`, and `ensure_state` collapse all subresource barriers to `ALL_SUBRESOURCES` (`0xffff_ffff`), breaking mip generation, multi-slice/cubemap transitions, same-texture `copy_texture_region` (`P6-C2`), and split depth-read/stencil-write (`P6-C3`).
7. **Testing blind spot (Priority 10):** Runtime subresource barriers, UAV barriers on `twin.plane`, aliasing barriers, in-flight retirement, overlapped fence/allocator reuse, and shader execution on null descriptors have **0% end-to-end WARP coverage**, and existing WARP tests do not fail on D3D12 Debug Layer `ID3D12InfoQueue` errors.

---

## Priority 1: Descriptor Heap Exhaustion and Allocation Failures

### P1-1 — Capped Host View Heap Aliases Title Slots `[fitted..null)` to Live Dynamic Slots Instead of Null Slot
- **Classification:** Confirmed defect | **Severity:** Critical
- **Source Location:** `crates/victory-gpu/src/descriptor/host.rs` — `probe_view_limit` (L1463–1499, L1497), `HostHeap::new` (L1560–1617, L1600–1609), `HostHeap::dynamic` (L1777–1831, L1830); `crates/victory-gpu/src/draw.rs` — `TableGroup::needs_snapshot` (L99–112)
- **Affected Invariant:** Descriptor isolation and type safety: out-of-range title descriptor indices must resolve to the dedicated null slot (`null`), never to live dynamic descriptor tables owned by other draws.
- **Evidence:** `probe_view_limit` sets `victory_shader::emit::set_view_heap_limit(views - 1)` (`999_999` on 1M-capped NVIDIA heaps). When `count + extra > null`, `HostHeap::new` logs `"views past it read a null slot"` and sets `fitted = null - extra` (e.g. `737_855`), then `HostHeap::dynamic` allocates dynamic slots at `self.count + first` (`[737_855..999_999)`). Because shader heap clamping uses `999_999` rather than `fitted`, any title index in `[fitted..null)` reads live dynamic descriptors. Additionally, `TableGroup::needs_snapshot` (`draw.rs:99–112`) checks only static `entries`/`max_dword` and ignores `self.indexed` (`RootIndexedView`), allowing indexed views `>= host_count` to skip snapshotting. `count + extra` (L1602, L1593) also uses unchecked `u32` addition.
- **Proposed Correction:** Clamp title-originated bindless indices against `fitted` (redirecting `>= fitted` to `null`) while allowing dynamic-table offsets in `[fitted..null)`; force `needs_snapshot` when `!self.indexed.is_empty() && heap.desc.count > host_count`; use `checked_add`/`saturating_sub` in `HostHeap::new`.
- **Minimal Synthetic Regression Test:** Construct a capped `HostHeap` (`null = 256`, `extra = 64`, `fitted = 192`), populate dynamic slot `192` with a non-zero buffer, and assert that a title bindless lookup for index `192` resolves to the null slot (`256`, reading 0) and that `TableGroup::needs_snapshot` returns `true` for an indexed view at slot `>= 192`.

### P1-2 — `HostHeap::dynamic(n)` Exhaustion / Fragmentation Silently Drops Draws and Binds Raw Title Offsets on Oversized Tables
- **Classification:** Confirmed defect | **Severity:** High
- **Source Location:** `crates/victory-gpu/src/descriptor/host.rs` — `HostHeap::dynamic` (L1777–1831); `crates/victory-gpu/src/draw.rs` — `State::tables` (L5004–5011, L5095–5103), `State::bind_rest` (L2610–2636), `State::root_uav` (L2967–2972), `State::root_srv_table` (L3046–3051)
- **Affected Invariant:** Command integrity on allocation failure: failed descriptor table allocation must not leave partial state on the host command list or bind un-snapshotted title offsets.
- **Evidence:** On `host.dynamic(n)` exhaustion/fragmentation after one `settle_for_fence()`, `State::tables` pushes `(slot, u32::MAX)` and `State::bind_rest` silently drops the draw (logging only once per process; `root_uav`/`root_srv_table` log nothing) while leaving prior `readable()` transitions and root/pipeline state recorded. At `draw.rs:5006–5010`, `n` is compared against the constant `DYNAMIC` (`1 << 18`) instead of `host.dynamic` (up to `1 << 21`), and on failure it executes `continue` **without** pushing `(slot, u32::MAX)` — allowing the draw to execute with un-snapshotted title offsets.
- **Proposed Correction:** Check `n > host.dynamic` at `draw.rs:5006` and push `(slot, u32::MAX)` on failure; flush/cut the command list or wait for in-flight flights before dropping on `dynamic(n)` failure, and expose a drop counter.
- **Minimal Synthetic Regression Test:** Fragment a `HostHeap` with alternating 1-slot allocations (`free >= 2`, no contiguous 2-slot run) and test `State::tables` with a 2-slot CBV table and with `n > host.dynamic`; assert `(slot, u32::MAX)` is returned in both cases and no un-snapshotted title offset is bound.

### P1-3 — `HostHeap::new` Permanent `OnceLock` Poisoning and Uninitialized Shader-Visible Heap on `fill_null` Failure
- **Classification:** Confirmed defect | **Severity:** High
- **Source Location:** `crates/victory-gpu/src/descriptor.rs` — `Heap::host` (L83–104); `crates/victory-gpu/src/descriptor/host.rs` — `HostHeap::new` (L1593–1616, L1695–1700); `crates/victory-gpu/src/draw.rs` — `State::bind_rest` (L2546–2559), `State::tables` (L4985–4987)
- **Affected Invariant:** Shader-visible descriptor heaps must be fully initialized to valid null descriptors before binding, and failed heap creation must not bind a mismatched fallback heap with raw title offsets.
- **Evidence:** `HostHeap::new` logs a warning if `h.fill_null(kind, size)` fails (64K CPU staging heap allocation failure) and still returns `Some(h)` with uninitialized descriptor memory. If `HostHeap::new` returns `None`, `Heap::host` permanently caches `None` in `OnceLock<Option<HostHeap>>`, causing `bind_rest` to bind `fallback_view_heap()` while shaders index it with raw title offsets.
- **Proposed Correction:** Fall back to direct per-slot null initialization if `fill_null`'s 64K staging heap fails (or fail `HostHeap::new`); in `bind_rest`, drop draws when a bound title heap (`self.heaps[0] != 0`) has `host() == None`.
- **Minimal Synthetic Regression Test:** Force `fill_null` staging failure (or `host() == None`) and verify on WARP that either every slot is still initialized null or `bind_rest` refuses to execute draws against `fallback_view_heap()` with title offsets.

### P1-4 — `staged()` Exhaustion (>4096 Threads or Alloc Failure) Falls Back to In-Place Shader-Visible Writes
- **Classification:** Suspected defect | **Severity:** Medium
- **Source Location:** `crates/victory-gpu/src/descriptor/host.rs` — `staged` (L3547–3618), `HostHeap::at` (L3239–3241), `HostHeap::twin` (L3017–3019)
- **Affected Invariant:** CPU descriptor writes into a live shader-visible heap should stage through a CPU-only heap before `CopyDescriptorsSimple` to avoid torn multi-dword writes.
- **Evidence:** `staged()` uses a fixed `2 * 4096` CPU heap in `OnceLock<Option<Stage>>`; if exhausted or creation fails, `at()`/`twin()` return `self.cpu(index)` directly.
- **Proposed Correction:** Provide a mutex-guarded fallback CPU staging slot when the lock-free pool is exhausted.
- **Minimal Synthetic Regression Test:** Force `staged()` to return `None` in a unit test and verify descriptor creation still stages through a CPU-only descriptor before copying into the shader-visible heap.

---

## Priority 2: Descriptor Reuse While GPU Work Remains in Flight

### P2-1 — `VICTORY_LIST_HOLD=1` / `VICTORY_LIST_BATCH=1` GPU Use-After-Free on Cut Command Lists and `kept` Pinning Leak
- **Classification:** Confirmed defect | **Severity:** Critical
- **Source Location:** `crates/victory-gpu/src/descriptor/host.rs` — `HostHeap::make_listed_in` (L2906–2989, L2954–2985); `crates/victory-gpu/src/draw.rs` — `State::replay` (L1937–1967), `State::tables` (L5129–5157, L5307–5312)
- **Affected Invariant:** Every `HostList` submitted to the GPU must independently retain every `ID3D12Resource` referenced by its descriptor tables until that `HostList`'s GPU execution completes.
- **Evidence:** In `make_listed_in`'s `Some(batch)` arm (`L2979–2984`), `made.list_kept = true` is set once per `self.recording` and the resource is pushed to `batch.keep` (part 0's `HostList`), while `self.keep(index, ...)` is **never** called. When a title command list is cut at a memory wait onto a new `HostList`, `State::replay` (`draw.rs:1937–1967`) does **not** reset `self.recording`. Part 1 sees `made.list_kept == true` and never adds the resource to part 1's `HostList::keep`. Once part 0 completes and resets, the resource can be destroyed while part 1 is still executing on the GPU. Meanwhile, `self.kept[index]` retains whatever older resource previously occupied that dynamic slot (VRAM leak).
- **Proposed Correction:** Reset `self.recording = 0` in `State::replay` on every list cut, and clear/retire `self.kept[index]` when `HostHeap::release` frees dynamic slots.
- **Minimal Synthetic Regression Test:** With `VICTORY_LIST_HOLD=1`, record a view into part 0, cut via `State::replay` onto part 1, record the same view in part 1, finish/reset part 0 and drop the guest resource, then execute part 1 on WARP with Debug Layer; assert the resource stays alive through part 1.

### P2-2 — Multi-Submit Command List Without `Reset()` Frees Dynamic Slots Before Second Submission
- **Classification:** Confirmed defect | **Severity:** High
- **Source Location:** `crates/victory-gpu/src/draw.rs` — `State::tables_done` (L1081–1101); `crates/victory-gpu/src/queue.rs` — `submit_cut` (L160–178), `execute` (L643–648); `crates/victory-gpu/src/list.rs` — `Detached::release_tables` (L247–249)
- **Affected Invariant:** D3D12 permits re-executing a closed command list multiple times without calling `Reset()`. All dynamic descriptors referenced by that list must remain valid for subsequent submissions.
- **Evidence:** `tables_done()` drains `self.dynamic` and calls `release_dynamic()` immediately after the first submission completes (`queue.rs:177, 648`), allowing other lists to overwrite those slots before a second execution. Because `self.dynamic` is drained on the first call, `if self.tables_gone && self.dynamic.is_empty() { return; }` (`L1082`) makes the warning at `L1087` unreachable dead code. On `execute_late`, `list::detach` replaces the host list with an empty closed list, so a second submission silently executes nothing.
- **Proposed Correction:** Tie dynamic slot release to `List::reset()` / `List::drop` (or detect `tables_gone` at `ExecuteCommandLists` entry and rebuild/log explicitly).
- **Minimal Synthetic Regression Test:** Record a CBV draw into a command list, close, execute once on WARP, allocate and overwrite dynamic slots from a second list, execute the first list a second time without `Reset()`, and assert it reads its original CBV values.

### P2-3 — `VICTORY_TABLE_MEMO=1` Stale Memo Hits Across Cut Command Lists (`State::replay`) and Unvalidated Host Slots
- **Classification:** Confirmed defect | **Severity:** High
- **Source Location:** `crates/victory-gpu/src/draw.rs` — `State::replay` (L1937–1967), `entry_begin` (L4725–4761), `table_entry` (L4870–4881)
- **Affected Invariant:** Per-`HostList` memoization of descriptor mirroring, resource transitions, and buffer refreshes must never span across distinct `HostList`s or skip mirroring after external slot invalidation.
- **Evidence:** `State::replay` does not clear `entry_memo`, `view_memo`, or `fresh_tables`. A cut list starts a fresh `HostList` with `epoch == 0`, matching cached epochs from part 0 and skipping `HostHeap::mirror`, `HostList::transition`, `Shadow::refresh`, and `Shadow::gpu_writes` on part 1. In `table_entry`, `entry_begin` runs before `host.mirror`, so external host-slot invalidation (`unmake_stale`/`texture_slot_gone`) without changing guest bytes is missed.
- **Proposed Correction:** Clear `entry_memo`, `view_memo`, and `fresh_tables` in `State::replay`, and include host-slot generation in memo validation.
- **Minimal Synthetic Regression Test:** With `VICTORY_TABLE_MEMO=1`, record a draw reading a texture/buffer into part 0, cut via `State::replay` onto part 1 (`epoch == 0`), record a second draw reading the same handle, and assert `readable()` / `transition()` / `refresh()` runs on part 1.

### P2-4 — `sync_heaps` / `begin_sync_heaps` Mutates Live Shader-Visible Slots While In-Flight Submissions Reference Them
- **Classification:** Confirmed defect | **Severity:** High
- **Source Location:** `crates/victory-gpu/src/descriptor.rs` — `begin_sync_heaps` (L210–269, 4 ms `sync_early` timer at L235–254), `sync_heaps` (L297–476); `crates/victory-gpu/src/descriptor/host.rs` — `HostHeap::mirror` (L3351–3468, L3448–3464)
- **Affected Invariant:** D3D12 forbids overwriting descriptors in a shader-visible heap while any in-flight GPU command list can read them; main slot, raw twin, and stride entry must remain mutually consistent.
- **Evidence:** `"victory-heap-sync"` runs `sync_heaps()` on every submission and speculatively every 4 ms (`sync_early`), calling `host.mirror()` without waiting for prior `execute_late` flights to finish. When `raw != 0`, `self.put(index)`, `self.twin_made(index, ...)`, and `write_stride` execute as three non-atomic updates.
- **Proposed Correction:** Gate destructive overwrites of mirrored slots behind fence completion of in-flight submissions (or disable speculative `sync_early` overwrites while `execute_late` flights are active).
- **Minimal Synthetic Regression Test:** Submit a compute dispatch reading a mirrored heap slot behind an unsignaled fence, overwrite the guest slot and call `sync_heaps()`, signal the fence, and assert on WARP that the in-flight dispatch reads the original resource.

### P2-5 — Raw Pointer (`usize`) ABA Hazard in `release_dynamic` and `Flip.heap`
- **Classification:** Suspected defect | **Severity:** Medium
- **Source Location:** `crates/victory-gpu/src/descriptor.rs` — `release_dynamic` (L616–624), `Heap::drop` (L661–668); `crates/victory-gpu/src/descriptor/host.rs` — `Flip` (L275)
- **Affected Invariant:** Asynchronous dynamic-slot release must identify the exact `Heap` instance, not a recycled memory address.
- **Evidence:** `State::dynamic` stores `(heap_ptr as usize, first, n)` and `release_dynamic` matches `SHADER_HEAPS` by pointer equality `h == heap`. Dropping `Heap` A while a `Detached` list is in flight and allocating `Heap` B at the same address frees `Heap` B's live dynamic slots.
- **Proposed Correction:** Key `SHADER_HEAPS`, `State::dynamic`, `constant_slot`, and `Flip` by a monotonic `u64` heap generation ID (or `Weak<HostHeap>`).
- **Minimal Synthetic Regression Test:** Allocate `Heap` A, record a dynamic allocation, drop `Heap` A, create `Heap` B with a generation-checked handle, invoke `release_dynamic` with A's ID, and assert `Heap` B's dynamic slots remain intact.

---

## Priority 3: Resource Lifetime and Retirement Tracking

### P3-1 — `host_barrier` (`kind 1, 2`) Does Not Retain `Arc<HostTexture>`/`Arc<Twin>` on `HostList` + Unsound `&'a ID3D12Resource` Return
- **Classification:** Confirmed defect | **Severity:** Critical
- **Source Location:** `crates/victory-gpu/src/list.rs` — `host_barrier` (L803–854), `barrier` (L867–905); `crates/victory-gpu/src/resource.rs` — `host_resource` (L3402–3415), `twin_resource` (L434–444)
- **Affected Invariant:** D3D12 command lists do not `AddRef` resources in `ResourceBarrier`; every barriered resource must be retained until GPU execution completes, and Rust references must not outlive their owning `Arc`.
- **Evidence:** `host_resource` and `twin_resource` return `Some(unsafe { &*std::ptr::from_ref(&host.texture) })` after dropping the `Arc<HostTexture>`/`Arc<Twin>`. `host_barrier` (`kind == 1` aliasing, `kind == 2` UAV) passes raw pointers to `ResourceBarrier` without inserting the `Arc` into `HostList::states` or `HostList::keep`. `Resource::drop` or `let_go_idle` can destroy the `ID3D12Resource` while recorded/executing.
- **Proposed Correction:** Return owned `Arc<HostTexture>` / `Arc<Twin>` (or `ID3D12Resource` clone) from `host_resource`/`twin_resource`, and retain them on `HostList` in `host_barrier` for `kind 1` and `kind 2`.
- **Minimal Synthetic Regression Test:** Record a UAV barrier (`kind == 2`) on a texture (no `kind == 0` transition), release the guest `Resource` with `VICTORY_BURY_LAG=0`, close and execute on WARP with Debug Layer; assert zero `OBJECT_DELETED_WHILE_STILL_IN_USE` errors.

### P3-2 — `RtvRecord` / `DsvRecord` Store Raw `This` Pointer Without Generation or Invalidation on `Resource::drop`
- **Classification:** Confirmed defect | **Severity:** Critical
- **Source Location:** `crates/victory-gpu/src/descriptor.rs` — `RtvRecord` (L685–702), `create_rtv`/`create_dsv` (L748–780), `forget` (L1224–1248), `rtv_record`/`dsv_record` (L1445–1465); `crates/victory-gpu/src/resource.rs` — `Drop for Resource` (L3762–3818); `crates/victory-gpu/src/list.rs` — `clear_rtv`/`clear_dsv` (L1460–1535); `crates/victory-gpu/src/draw.rs` — `set_targets` (L1808–1865)
- **Affected Invariant:** Guest RTV/DSV descriptors may outlive their `Resource`; referencing a stale handle must not dereference freed `Box<Resource>` memory or suffer ABA aliasing.
- **Evidence:** `Resource::drop` calls `descriptor::forget()`, which only invalidates `views.by_resource` (CBV/SRV/UAV) and ignores `RtvRecord`/`DsvRecord`. `clear_rtv`, `clear_dsv`, and `set_targets` pass raw `record.resource` into `hosted()`, dereferencing `&*this.cast::<Resource>()` without liveness checks, and `draw::State::host_targets` (`draw.rs:1858–1864`) caches by raw pointer.
- **Proposed Correction:** Store a generation-checked table index (matching `views.list`) in `RtvRecord`/`DsvRecord` and invalidate all RTV/DSV entries in `descriptor::forget()`.
- **Minimal Synthetic Regression Test:** Create an RTV on a render-target `Resource`, release the `Resource`, then call `clear_rtv` and `set_targets` with the stale handle; assert safe no-op with no crash/UAF and no ABA cache hit after allocating a new `Resource`.

### P3-3 — `retire` / `retire_resource` / `bury` Use Submission Counters Instead of GPU Fences, Missing `Queue::held` and Copy Queues
- **Classification:** Confirmed defect | **Severity:** High
- **Source Location:** `crates/victory-gpu/src/host.rs` — `RETIRED`/`STARTED`/`FINISHED` (L80–83), `retire` (L477–491), `retire_resource` (L494–504), `bury_lag` (L512–518), `bury` (L523–534); `crates/victory-gpu/src/queue.rs` — `queued` (L465–467), `Queue::held` (L43, L193–198, L621–624)
- **Affected Invariant:** Retired D3D12 resources must remain alive until every queue (including held submissions and copy/mapping queues) referencing them has passed its GPU fence.
- **Evidence:** When `behind::on() == false`, `queue::queued()` returns `0`, ignoring submissions parked in `Queue::held`. Secondary queues (`texture::ahead`, `relay_card_back`, `pool::pages`) are not tracked by `STARTED`/`FINISHED`. With `VICTORY_BURY_LAG=0` (or after `bury_lag` unrelated submissions), `retire_resource`/`bury` drops `ID3D12Resource` before held/copy work runs. Out-of-order pushes to `RETIRED` also stall `take_while` in `bury()`.
- **Proposed Correction:** Track retirement against actual `(direct_fence_val, copy_fence_val)` plus active `Queue::held` count, dropping entries only when `GetCompletedValue() >= val` (`!= u64::MAX`) and no held submission predates retirement.
- **Minimal Synthetic Regression Test:** With `VICTORY_BURY_LAG=0`, park a submission reading resource R in `Queue::held` behind unsignaled fence F, trigger `retire_resource(R)`, then signal F and run on WARP with Debug Layer; assert R is not destroyed before completion.

### P3-4 — Wall-Clock-Only Reclamation in `pool::texture`, `pool::pages`, and `pool::staging` (`StagingPiece`)
- **Classification:** Confirmed defect | **Severity:** High
- **Source Location:** `crates/victory-gpu/src/pool.rs` — `REST` (L135), `staging_rest` (L148–157), `Pool::give` (L714–719), `Pool::reclaim` (L766–800), `StagingPiece::drop` (L840–846), `staging` (L850–886), `Reclaim::release` (L1442–1458); `crates/victory-gpu/src/pool/pages.rs` — `Reclaim::release` (L832–849)
- **Affected Invariant:** Upload-heap staging subranges and default-heap texture/page blocks must not be zeroed (`write_bytes` at `pool.rs:883`), reused, or released (`*block = None` at `pool.rs:793`) until the GPU fence for referencing work has completed.
- **Evidence:** `StagingPiece::drop` and `Reclaim::release` push `(now + rest, piece)` and reclaim solely on `ready <= now_ms()`. Under `VICTORY_STAGING_REST_MS=0` (or slow WARP/GPU execution exceeding `REST = 2500 ms`), active staging buffers are zeroed or backing `ID3D12Heap`s are freed while in flight.
- **Proposed Correction:** Tag `resting` entries with submitted direct/copy GPU fence values and require fence completion in `Pool::reclaim()` / `pages::tick()`.
- **Minimal Synthetic Regression Test:** With `VICTORY_STAGING_REST_MS=0`, record a `CopyTextureRegion` from a `StagingPiece` on a fence-delayed submission, drop `Staging`, allocate an equal-sized `StagingPiece` (triggering `write_bytes` zeroing), signal the fence, and verify destination texels on WARP are intact.

### P3-5 — `shadow::unregister` Drops `Arc<Shadow>` Without `host::retire` and `Detached` Drop Order
- **Classification:** Confirmed defect | **Severity:** Medium
- **Source Location:** `crates/victory-gpu/src/shadow.rs` — `unregister` (L5620–5622); `crates/victory-gpu/src/list.rs` — `Detached` (L233–237)
- **Affected Invariant:** Shadow `ID3D12Resource` buffers referenced by in-flight GPU VA / root descriptors must be fence-retired on guest `Release()`.
- **Evidence:** `shadow::unregister` calls `buffers().remove(&(start, resource))`, synchronously dropping `Arc<Shadow>` on the release thread (unlike `shadow::let_go_idle` L3012 which calls `host::retire`). In `Detached`, `host: HostList` is declared before `_uploads` and `_state`, dropping `PreludeSlot` first on non-recycled drops.
- **Proposed Correction:** Extract `entry.shadow.take()` in `shadow::unregister` and pass it to `crate::host::retire`; tie `PreludeSlot` recycling to GPU fences (see `P5-1`).
- **Minimal Synthetic Regression Test:** Submit a root-SRV shader reading a `Shadow` buffer's GPU VA, call guest `Release()` while in flight, and verify with WARP Debug Layer that the `ID3D12Resource` is not destroyed early.

### P3-S1 — `let_go_idle` / `let_go_freed` TOCTOU Window with Unowned `host_resource()`
- **Classification:** Suspected defect | **Severity:** Medium
- **Source Location:** `crates/victory-gpu/src/resource.rs` — `let_go_idle` (L2294–2297, L2401–2437), `let_go_freed` (L2600–2649), `host_resource` (L3402–3415); `crates/victory-gpu/src/host.rs` — `references` (L409–420)
- **Affected Invariant:** A texture handle returned to a recording thread must not be evicted before it is retained on the command list.
- **Evidence:** Because `host_resource()` drops its `Arc` immediately, a thread preempted between `host_resource()` and recording can have `let_go_idle` see `strong_count == 1 && references == 1` and evict the texture.
- **Proposed Correction:** Resolved automatically by returning owned `Arc<HostTexture>` in `P3-1`.
- **Minimal Synthetic Regression Test:** Hold a reference from `host_resource()`, advance idle time/frames, invoke `let_go_idle()`, and verify the handle stays alive.

---

## Priority 4: Copy-Queue and Direct-Queue Dependencies

### P4-1 — `relay_card_back` on `COPY` Queue Reads `shadow.buffer` Concurrently with `DIRECT`-Queue Writes Without Cross-Queue Fence Sync
- **Classification:** Confirmed defect | **Severity:** Critical
- **Source Location:** `crates/victory-gpu/src/host.rs` — `make_relay_fetch` (L4995–5034), `relay_card_back` (L5048, L5134–5200), `card_before` (L4766–4794)
- **Affected Invariant:** D3D12 Multi-Engine Synchronization: a buffer cannot be simultaneously read (`COPY_SOURCE`) on a `COPY` queue and written (`UNORDERED_ACCESS`/`COPY_DEST`) on a `DIRECT` queue without cross-queue `Signal`/`Wait` fence synchronization.
- **Evidence:** `"victory-relay"` executes `CopyBufferRegion` from `shadow.buffer` on `copy_queue` (`D3D12_COMMAND_LIST_TYPE_COPY`) for landed flight `N` while flights `N+1, N+2, ...` are executing on `self.queue` (DIRECT) and writing the same `shadow.buffer`. Neither `copy_queue.Wait` nor `self.queue.Wait(&fetch.fence, sent)` is issued.
- **Proposed Correction:** Either execute `relay_card_back` on `self.queue` (direct queue) or synchronize with `copy_queue.Wait(&self.fence, landed_val)` and `self.queue.Wait(&fetch.fence, sent)` before subsequent direct-queue writes to `shadow.buffer`.
- **Minimal Synthetic Regression Test:** On WARP with Debug Layer, submit back-to-back DIRECT-queue UAV writes to a buffer while concurrently submitting a COPY-queue `CopyBufferRegion` read of the same buffer; verify Debug Layer catches the unsynchronized hazard and passes once `Signal`/`Wait` is added.

### P4-2 — `texture::ahead` Copy-Queue Worker Ignores `copy()` Errors, Times Out While In Flight, and Lacks `HostList::transition` Synchronization
- **Classification:** Confirmed defect | **Severity:** High
- **Source Location:** `crates/victory-gpu/src/texture/ahead.rs` — `claim` (L96–144), `drain` (L155–169), `listed` (L173–183), `Worker::work` (L238–261), `Worker::copy` (L263–285), `finish` (L315–353); `crates/victory-gpu/src/host.rs` — `HostList::transition` (L6863–6888)
- **Affected Invariant:** D3D12 Copy Queue rules: resources accessed on a COPY queue must remain in `COMMON` and must not be transitioned or accessed on a DIRECT queue until copy completion is guaranteed by a GPU `Wait` or completed CPU fence.
- **Evidence:** (1) `ahead.rs:256–259` logs `self.copy()` errors and still calls `finish(jobs)` (marking `uploaded = true`, `ahead = DONE`, flipping descriptors) and resets `self.allocator` on the next loop even if `ExecuteCommandLists` succeeded before `Signal`/`SetEventOnCompletion` failed. (2) `drain()` (2000 ms) and `listed()` (1000 ms) time out and return without issuing `direct_queue.Wait(&copy_fence, val)`. (3) `HostList::transition()` never checks `copy.ahead == PENDING`, permitting direct-queue transitions out of `COMMON` during an active copy-queue `CopyTextureRegion`.
- **Proposed Correction:** Do not mark `DONE` or reset allocator on `copy()` failure; replace timeouts in `listed()`/`drain()` with GPU-side `direct_queue.Wait(&worker_fence, val)`; synchronize in `HostList::transition()` when `ahead == PENDING`.
- **Minimal Synthetic Regression Test:** With `VICTORY_UPLOAD_AHEAD=1`, enqueue a copy-queue upload, immediately record a direct-queue transition (`COMMON -> PIXEL_SHADER_RESOURCE`) and sample on WARP with Debug Layer; assert zero cross-queue state errors and exact uploaded texels.

### P4-3 — `pool::pages::map_jobs` Discards `queue.Signal` Errors and Issues `host.queue().Wait` Outside `host.submitted` Lock
- **Classification:** Confirmed defect | **Severity:** Medium
- **Source Location:** `crates/victory-gpu/src/pool/pages.rs` — `ready_on` (L373–385), `texture` (L585–598), `map_jobs` (L676–716)
- **Affected Invariant:** Every `queue.Wait(fence, n)` must have a guaranteed corresponding `Signal(fence, n)` and must be ordered strictly before any submission referencing the mapped tiles.
- **Evidence:** `pages.rs:715` discards `queue.Signal(fence, job.n)` errors (`let _ = ...`), which would permanently deadlock `host.queue().Wait(&worker.fence, n)` (`L593`). Furthermore, `L593` calls `host.queue().Wait` outside `host.submitted`, allowing a concurrent `Host::submit` to order `ExecuteCommandLists` before `Wait`.
- **Proposed Correction:** Check `Signal`/`Wait` `HRESULT`s (reporting device removal on failure) and issue `Wait` inside `Host::submit` (or under `host.submitted`) before any submission referencing the texture.
- **Minimal Synthetic Regression Test:** Record required `worker.fence` value on a paged texture, verify `Wait` is ordered before `ExecuteCommandLists`, and verify `Signal` error propagation does not silently leave a dangling `Wait`.

---

## Priority 5: Fence Ordering and Allocator Reuse

### P5-1 — `PreludeSlot::drop` Recycles Command Allocators Into `PRELUDE_IDLE` Without GPU Fence Verification
- **Classification:** Confirmed defect | **Severity:** Critical
- **Source Location:** `crates/victory-gpu/src/host.rs` — `PRELUDE_IDLE`/`max_preludes` (L1279–1290), `PreludeSlot::drop` (L1313–1323), `Host::make_prelude` (L4448–4451), `HostList::prelude` (L7208–7230), `Host::card_before` (L4743, L4906)
- **Affected Invariant:** D3D12 forbids calling `ID3D12CommandAllocator::Reset()` while any command list recorded on that allocator is still executing on the GPU.
- **Evidence:** `PreludeSlot::drop` unconditionally pushes `(allocator, list)` into `PRELUDE_IDLE` (`L1319`) without checking any GPU fence. `Host::make_prelude()` pops from `PRELUDE_IDLE` (`L4449`) and `HostList::prelude()` immediately calls `allocator.Reset()` (`L7217`). Dropping a `HostList` before its flight finishes (e.g., `VICTORY_LATE_WAIT=1`, error path, or `Detached` drop) resets an in-flight allocator.
- **Proposed Correction:** Store the last submitted `host.fence` value on `PreludeSlot`, push `(fence_value, prelude)` into `PRELUDE_IDLE`, and only pop entries in `make_prelude()` where `host.fence.GetCompletedValue() >= fence_value && != u64::MAX`.
- **Minimal Synthetic Regression Test:** Submit a `HostList` with a populated `PreludeSlot` behind an unsignaled fence (`execute_late`), drop the `HostList`, invoke `make_prelude()` + `allocator.Reset()` on WARP with Debug Layer; assert the in-flight allocator is not reused until the fence completes.

### P5-2 — `Host::submit`, `Host::settle`, and `late_helper` Ignore `Signal`/`SetEventOnCompletion` Errors and Advance `FINISHED`
- **Classification:** Confirmed defect | **Severity:** Critical
- **Source Location:** `crates/victory-gpu/src/host.rs` — `late_helper` (L3690–3705), `Host::settle` (L5775–5866), `Host::submit` (L6240–6289), `Host::present_planes` (L10363–10378); `crates/victory-gpu/src/list.rs` — `recycle` (L312–333), `reset` (L752–785)
- **Affected Invariant:** `FINISHED`, resource burial (`bury`), and `ID3D12CommandAllocator::Reset()` must never advance unless GPU completion of the submitted fence value is actually confirmed.
- **Evidence:** `Host::submit` (`L6243–6289`), `Host::settle` (`L5776–5787, L5863–5864`), and `late_helper` (`L3691–3705`) catch `Err(e)` from `queue.Signal` / `fence.SetEventOnCompletion` with `tracing::warn!`, skip `WaitForSingleObject`, and still execute `FINISHED.store(this_submission)` and `bury(this_submission)`, allowing callers to immediately `Reset()` in-flight allocators.
- **Proposed Correction:** On `Signal`/`SetEventOnCompletion` error, check `GetDeviceRemovedReason()` (failing loudly on removal) or poll `GetCompletedValue()` until completion; never advance `FINISHED` or recycle allocators on unconfirmed waits.
- **Minimal Synthetic Regression Test:** Inject a failed wait/signal or device removal during `Host::submit`/`settle` on WARP and assert `FINISHED` does not advance and in-flight allocators are not recycled/reset.

### P5-3 — Raw `Fence` Pointer (`usize`) Queued Without `AddRef`/`Release` (CPU UAF on Guest `Fence::Release`)
- **Classification:** Confirmed defect | **Severity:** Critical
- **Source Location:** `crates/victory-gpu/src/fence.rs` — `release` (L82–84), `set` (L155–174); `crates/victory-gpu/src/queue.rs` — `Held` (L49–59), `signal` (L735), `wait` (L780); `crates/victory-gpu/src/queue/behind.rs` — `Job` (L386–401), `signal` (L812–819), `wait` (L823–826); `crates/victory-gpu/src/host.rs` — `Late::Signal` (L2977), `late_signal` (L3547–3563), `relay_land` (L5386), `settle` (L5859)
- **Affected Invariant:** In D3D12, `ID3D12CommandQueue::Signal`/`Wait` retain a reference to the `ID3D12Fence` until the queued operation executes; releasing the guest fence immediately after `Signal()` is legal.
- **Evidence:** All five pending-queue enums store raw `fence: usize` without calling `object::add_ref`. Calling `fence->Release()` frees `Box<Fence>` immediately; when `relay_land`/`settle`/`release_held`/`behind::Lane` later calls `fence::set(fence as This, value)`, it dereferences freed memory (CPU UAF).
- **Proposed Correction:** Store an RAII guest-fence wrapper calling `object::add_ref` on enqueue and `fence::release` on drop in `Held`, `Job`, and `Late::Signal`.
- **Minimal Synthetic Regression Test:** Queue `queue->Signal(fence, 1)` on a held/late-wait queue, immediately call `fence->Release()` (refcount -> 0), then drain/settle the queue on WARP; assert no crash/UAF.

### P5-4 — Regressive `fence.value.store`, `late_signal`/`send_late` Early-Signal Race, and Device-Removal False Completion
- **Classification:** Confirmed defect | **Severity:** High
- **Source Location:** `crates/victory-gpu/src/fence.rs` — `set` (L155–168); `crates/victory-gpu/src/host.rs` — `late_signal` (L3547–3563), `send_late` (L5624–5660), `relay_worker` (L3840–3859), `relay_land` (L5309–5390), `settle` (L5770–5860)
- **Affected Invariant:** Queue fence signals must never complete before prior GPU work on that queue, must not regress a newer fence value, and must not report normal completion after device removal (`GetCompletedValue() == u64::MAX`).
- **Evidence:** (1) `fence.value.store(value, Ordering::Release)` (`fence.rs:160`) regresses `2 -> 1` if a delayed `Held::Signal`/`Late::Signal(1)` lands after CPU `Signal(2)`. (2) When `behind::on() == false`, `send_late` submits to `self.queue` (`L5625–5628`) before pushing `Late::Run` into `LINE` (`L5637–5658`); a concurrent `late_signal()` sees an empty `LINE` and signals the guest fence early. (3) In `relay_land`/`settle`, if `flights.is_empty()`, `GetDeviceRemovedReason()` is skipped and `Late::Signal`s fire normally even on a removed device.
- **Proposed Correction:** Use `fetch_max` for queue-originated `fence::set`; synchronize `late_signal` with `send_late` (push `Late::Run` or hold submitting flag under `line()` lock); check `GetDeviceRemovedReason()` and `completed == u64::MAX` before signaling any `Late::Signal`.
- **Minimal Synthetic Regression Test:** (a) Park `Held::Signal(fence, 1)`, call CPU `fence->Signal(2)`, release held queue, and assert `GetCompletedValue() == 2`. (b) Under `VICTORY_LATE_WAIT=1`, concurrently submit work and call `queue->Signal(fence, 1)`; assert fence never reaches `1` before GPU writeback lands.

---

## Priority 6: Subresource State Transitions

### P6-C1 — Subresource Index Collapsed to `ALL_SUBRESOURCES` (`0xffff_ffff`) Across `host_barrier`, `HostList::transition`, `HostList::states`, and `ensure_state`
- **Classification:** Confirmed defect | **Severity:** Critical
- **Source Location:** `crates/victory-gpu/src/list.rs` — `host_barrier` (L803–824), `ensure_state` (L912–920); `crates/victory-gpu/src/host.rs` — `HostList::states` / `type States` (L1339, L1535–1538), `HostList::transition` (L6863–6888), `transition` (L11032–11050); `crates/victory-gpu/src/draw.rs` — `prepare_for_once` (L2208, L2264–2286), `readable` (L6282, L6309)
- **Affected Invariant:** D3D12 tracks resource states per subresource; distinct mips/slices/faces/planes of one texture must be able to hold different states simultaneously (e.g., mip `N` in `SHADER_RESOURCE` while mip `N+1` is in `UNORDERED_ACCESS` or `RENDER_TARGET`).
- **Evidence:** `list.rs:820` hardcodes `second: 0xffff_ffff | (u64::from(before) << 32)`, discarding `b.second as u32`. `HostList::states` (`HashMap<usize, (u32, u32, Arc<HostTexture>)>`) stores only a single `(first, last)` pair per texture. `host.rs:11044` hardcodes `D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES`. In mip-generation passes, `readable()` transitions all mips to `SHADER_RESOURCE` and then to `UNORDERED_ACCESS`/`RENDER_TARGET`, leaving the sampled mip in a write state during the dispatch/draw.
- **Proposed Correction:** Use a two-mode state tracker (`Uniform(u32)` fast path expanding to `PerSubresource(Vec<u32>)` on subresource-specific barriers/views), preserve `b.second as u32` in `host_barrier`, and pass view subresource ranges into `ensure_state`.
- **Minimal Synthetic Regression Test:** Create a 2-mip `R8G8B8A8_UNORM` UAV texture, upload mip 0, run a compute pass sampling mip 0 (`SRV`) and writing mip 1 (`UAV`) with per-subresource title barriers on WARP with Debug Layer; assert `0` debug-layer errors and exact downsampled mip 1 readback.

### P6-C2 — `copy_texture_region` Between Distinct Subresources of the Same Host Texture Leaves Source in `COPY_DEST`
- **Classification:** Confirmed defect | **Severity:** High
- **Source Location:** `crates/victory-gpu/src/list.rs` — `copy_texture_region` (L1186–1246, L1276–1284), `resolve` (L1403–1404)
- **Affected Invariant:** `CopyTextureRegion` requires source subresource in `COPY_SOURCE` and destination subresource in `COPY_DEST` simultaneously.
- **Evidence:** When copying subresource `A` to subresource `B` (`A != B`) of the same texture, `same` (`L1186`) is `false`. `ensure_state(src, COPY_SOURCE)` transitions `ALL_SUBRESOURCES` to `COPY_SOURCE`, then `ensure_state(dst, COPY_DEST)` immediately transitions `ALL_SUBRESOURCES` (including `src`!) to `COPY_DEST`, causing `D3D12_MESSAGE_ID_COPYTEXTUREREGION_INVALIDSRCRESOURCESTATE`.
- **Proposed Correction:** Transition only `src_sub` to `COPY_SOURCE` and `dst_sub` to `COPY_DEST` (and similarly in `resolve` at `list.rs:1403–1404`).
- **Minimal Synthetic Regression Test:** Create a 2-slice `Texture2DArray`, upload pattern to slice 0, call `copy_texture_region` from slice 0 to slice 1 on WARP with Debug Layer; assert `0` debug-layer errors and exact slice 1 readback.

### P6-C3 — Split Depth-Read / Stencil-Write (`READ_ONLY_DEPTH`) and Typeless 1-Plane Depth Detection Bug in `depth_state()`
- **Classification:** Confirmed defect | **Severity:** High
- **Source Location:** `crates/victory-gpu/src/draw.rs` — `depth_state` (L6098–6119), `prepare_for_once` (L2267–2286), `TESTED_DEPTH`/`readable` (L2579, L6273–6282)
- **Affected Invariant:** On D24S8/D32S8 textures, plane 0 (depth) can be `DEPTH_READ | PIXEL_SHADER_RESOURCE` while plane 1 (stencil) is `DEPTH_WRITE`. On 1-plane typeless depth textures (`R32_TYPELESS`, `R16_TYPELESS`), `READ_ONLY_DEPTH` alone suffices for `DEPTH_READ`.
- **Evidence:** `depth_state()` requires `READ_ONLY_DEPTH | READ_ONLY_STENCIL` for any format not in `ONE_PLANE = [55, 40]` (`D16_UNORM`, `D32_FLOAT`). It misses typeless 1-plane formats `39` (`R32_TYPELESS`) and `53` (`R16_TYPELESS`) when `desc.Format == UNKNOWN`, and for D24S8 with `READ_ONLY_DEPTH` + writable stencil + depth SRV, `prepare_for_once` transitions all planes to `DEPTH_WRITE`, conflicting with the bound depth SRV.
- **Proposed Correction:** Add `39` and `53` to `ONE_PLANE`, and with per-subresource tracking (`P6-C1`), transition depth plane (plane 0) and stencil plane (plane 1) independently.
- **Minimal Synthetic Regression Test:** Create `R24G8_TYPELESS`, bind DSV (`D24_UNORM_S8_UINT`, `READ_ONLY_DEPTH`) + SRV (`R24_UNORM_X8_TYPELESS`) in one draw writing stencil and sampling depth on WARP with Debug Layer; assert `0` state errors and exact output.

### P6-S1 — Enhanced Barriers (`barrier_groups`) Ignore `_groups` and Emit Only a Global UAV Barrier
- **Classification:** Suspected defect | **Severity:** Medium
- **Source Location:** `crates/victory-gpu/src/list.rs` — `barrier_groups` (L2257–2280); legacy split barriers at `list.rs:808–823, 885–891`
- **Affected Invariant:** Enhanced barrier layout transitions and discard/aliasing semantics should be respected rather than silently replaced by a UAV barrier.
- **Evidence:** `barrier_groups(this, count, _groups)` ignores `_groups` entirely and emits `UAV_BARRIER`. (Legacy split barriers on textures drop `BEGIN_ONLY` and convert `END_ONLY` to full barriers, which is D3D12-valid aside from `P6-C1`; on buffers, `BEGIN_ONLY` is not excluded, emitting duplicate `UAV_BARRIER`s.)
- **Proposed Correction:** Parse `D3D12_BARRIER_GROUP` texture/global/buffer barriers to forward layout transitions and discard/aliasing semantics.
- **Minimal Synthetic Regression Test:** Invoke `barrier_groups` with a texture layout transition group on WARP and verify the transition is recorded.

### P6-S2 — `COMMON` Buffer Implicit-Promotion State Violation on Intra-List UAV Write -> Root SRV Read
- **Classification:** Suspected defect | **Severity:** Medium
- **Source Location:** `crates/victory-gpu/src/host.rs` — `uav_buffer` (L10884–10915), `card_compare` (L4918–4940); `crates/victory-gpu/src/indirect.rs` — `clamp` (L510–549); `crates/victory-gpu/src/indirect/batch.rs` — `record` (L278–292)
- **Affected Invariant:** A `COMMON` buffer promoted to `UNORDERED_ACCESS` on first UAV write cannot be bound as a root SRV (`NON_PIXEL_SHADER_RESOURCE`) in the same `ExecuteCommandLists` batch without an explicit `UNORDERED_ACCESS -> NON_PIXEL_SHADER_RESOURCE` transition barrier.
- **Evidence:** `indirect::clamp`, `indirect::batch::record`, and `host::card_compare` emit only a `NULL` UAV barrier before binding UAV-written buffers via `SetComputeRootShaderResourceView`.
- **Proposed Correction:** Either transition buffers explicitly or bind them as read-only UAVs in `clamp`/`batch::record`/`card_compare`.
- **Minimal Synthetic Regression Test:** On WARP with Debug Layer, write a `COMMON` buffer via compute UAV, emit `uav_barrier()`, and run `indirect::clamp` reading it as `src` in the same list; assert `0` debug-layer state errors.

---

## Priority 7: Missing UAV Barriers

### P7-C1 — `host_barrier` (`kind == 2` UAV Barrier) Omits `twin.plane` on Depth-Stencil Textures
- **Classification:** Confirmed defect | **Severity:** High
- **Source Location:** `crates/victory-gpu/src/list.rs` — `host_barrier` (L838–851); `crates/victory-gpu/src/resource.rs` — `Twin` / `twin_resource` / `twin_plane_resource` (L381–398, L434–461)
- **Affected Invariant:** Per-resource UAV barriers on a depth-stencil texture with UAV access must synchronize both its stencil twin (`twin.colour`) and its depth-plane twin (`twin.plane`).
- **Evidence:** `host_barrier` (`kind == 2`) calls only `twin_resource(b.first)` (`twin.colour`) and returns a single `Option<Barrier>`, never emitting a UAV barrier for `twin_plane_resource(b.first)` (`twin.plane`). Consecutive UAV passes accessing the depth plane race without synchronization.
- **Proposed Correction:** Allow `host_barrier` to emit multiple barriers (or emit a second UAV barrier for `twin_plane_resource(b.first)` when `Some`).
- **Minimal Synthetic Regression Test:** Create a D24S8 UAV texture, run two compute passes writing/reading `twin.plane` separated by a per-resource title UAV barrier (`kind == 2`), and assert the host list records a UAV barrier on `twin.plane` and pass 2 deterministically observes pass 1's writes on WARP.

### P7-C2 — `host_barrier` (`kind == 1` Aliasing Barrier) Silently Drops All Buffer and Mixed Texture/Buffer Aliasing Barriers
- **Classification:** Confirmed defect | **Severity:** High
- **Source Location:** `crates/victory-gpu/src/list.rs` — `host_barrier` (L825–837), `barrier` (L885–891)
- **Affected Invariant:** Placed-resource aliasing barriers involving buffers must synchronize prior writes before aliased reads/writes.
- **Evidence:** `host(r)` returns `None` for buffers, so `host_barrier` (`kind == 1`) returns `None` via `?` whenever either `b.first` or `b.second` is a buffer. `list.rs:886` explicitly excludes `b.kind != 1` from the buffer `UAV_BARRIER` fallback, dropping buffer and mixed aliasing barriers completely.
- **Proposed Correction:** Substitute `NULL` for buffer operands in `kind == 1` (or emit `(NULL, NULL)` aliasing + `UAV_BARRIER`) and include `b.kind == 1` when either operand is a buffer.
- **Minimal Synthetic Regression Test:** Pass `kind == 1` barriers for `(buf_a, buf_b)`, `(tex_a, buf_b)`, and `(buf_a, tex_b)` through `list::barrier` and assert non-empty host aliasing/UAV barriers are emitted.

### P7-C3 — `VICTORY_PLANE_NOW` and `VICTORY_LIST_ALIAS_EXACT` Remain Default OFF at `4e3bf49`
- **Classification:** Confirmed defect | **Severity:** High
- **Source Location:** `crates/victory-gpu/src/host.rs` — `plane_now()` (L1517–1525), `twin_use()` (L6985–6993); `crates/victory-gpu/src/draw.rs` — `list_alias_exact()` (L894–900), `make_listed` (L5171–5205)
- **Affected Invariant:** Intra-list reads of UAV-written depth planes (`twin.plane`) and written aliased textures must observe the latest writes within the same command list.
- **Evidence:** Both switches still default to `false` (`is_some_and(|v| v == "1")`) at `4e3bf49`, leaving intra-list depth-plane sync deferred until list close and intra-list aliased texture refreshes skipped when `list.epoch()` is unchanged.
- **Proposed Correction:** Flip both defaults to ON (`is_none_or(|v| v != "0")`).
- **Minimal Synthetic Regression Test:** Under default env, (a) write `twin.plane` via UAV then depth-test against the depth texture in the same list, and (b) write source texture, sample alias, write source texture again, sample alias again in the same list; assert both reads see the updated data on WARP.

### P7-S1 — `card_compare` Loop Lacks Inter-Range UAV Barrier if `plan.ranges` Ever Overlap
- **Classification:** Suspected defect | **Severity:** Low
- **Source Location:** `crates/victory-gpu/src/host.rs` — `card_compare` (L4918–4940)
- **Affected Invariant:** Dispatches writing overlapping output ranges in `before`/`work.differs` require a UAV barrier between them.
- **Evidence:** `card_compare` emits a global UAV barrier before the `for` loop, but none between iterations; safe only while `plan.ranges` are guaranteed disjoint.
- **Proposed Correction:** Assert disjointness of `plan.ranges` in debug/tests or emit a UAV barrier when ranges overlap.
- **Minimal Synthetic Regression Test:** Unit test `card_compare` plan builder verifying all `plan.ranges` output slices are strictly disjoint.

*(Note: `ambient.rs:398–402, 463–491`, `indirect.rs:523–549`, and `indirect/batch.rs:280–295` were audited and emit proper `NULL` UAV barriers between dependent dispatches, subject only to `P6-S2`.)*

---

## Priority 8: Null Descriptor Construction

### P8-1 — `create_cbv(NULL)` Is a Silent No-Op Leaving Stale Descriptors Live
- **Classification:** Confirmed defect | **Severity:** High
- **Source Location:** `crates/victory-gpu/src/descriptor.rs` — `create_cbv` (L1295–1302)
- **Affected Invariant:** `ID3D12Device::CreateConstantBufferView(NULL, handle)` must overwrite `handle` with a valid null CBV (reads zeros).
- **Evidence:** `if let Some([lo, hi, size, _]) = words(desc)` does nothing when `desc` is null, leaving any prior descriptor live in both guest and host heaps.
- **Proposed Correction:** Record `View::Constant(0, 0)` when `desc` is null and lower `(0, 0)` to a zeroed `D3D12_CONSTANT_BUFFER_VIEW_DESC`.
- **Minimal Synthetic Regression Test:** Populate slot 0 with a non-zero CBV, overwrite with `create_cbv(dev, null(), slot_0)`, mirror, and read from a WARP compute shader; assert result is `0`.

### P8-2 — `RtvRecord::host_desc` Hardcodes `TEXTURE_2D` for `desc == NULL` on Typeless Host Copies
- **Classification:** Confirmed defect | **Severity:** High
- **Source Location:** `crates/victory-gpu/src/descriptor.rs` — `RtvRecord::desc` (L706–711), `depth_desc` (L715–720), `host_desc` (L726–744)
- **Affected Invariant:** Default (`NULL`-desc) RTVs/DSVs on typeless resources must match the resource's actual dimension, MSAA count, and array/depth extent.
- **Evidence:** When `self.described == 0`, `host_desc` constructs `[view_format, dimension, 0, 0, 0, 0]` with hardcoded `TEXTURE_2D`, failing D3D12 validation for MSAA (`TEXTURE2DMS`/`TEXTURE2DMSARRAY`), 1D, 3D, and binding only slice 0 of `TEXTURE2DARRAY`.
- **Proposed Correction:** Query `host_resource(self.resource).GetDesc()` when `described == 0` and construct the matching RTV/DSV dimension with full slice/depth extent.
- **Minimal Synthetic Regression Test:** Create a typeless 2x MSAA depth texture (`R32_TYPELESS`) and 2-slice `TEXTURE2DARRAY` sRGB target, create `NULL`-desc DSV/RTV, and verify `CreateDepthStencilView`/`CreateRenderTargetView` succeeds on WARP with Debug Layer.

### P8-3 — `make_listed_in` Breaks `move_raw` for All Unaligned Buffer Views and `buffer_uav` Installs a Null SRV in UAV Twin Slots
- **Classification:** Confirmed defect | **Severity:** High
- **Source Location:** `crates/victory-gpu/src/descriptor/host.rs` — `make_listed_in` (L2929), `buffer_srv` (L4001–4004), `buffer_uav` (L4125–4131), `move_raw` (L3857–3882)
- **Affected Invariant:** Unaligned buffer raw twins should not be silently nulled solely due to `ListViews` caching, and a fallback UAV twin must be a null UAV, never a null SRV.
- **Evidence:** `make_listed_in` passes `views.slot(at + 1)` as `twin`, so `staged(false, 1).is_some_and(|s| s.ptr == twin.ptr)` is always `false`, forcing `null_buffer_view(twin)`. Furthermore, `buffer_uav` (`L4127, L4130`) calls `null_buffer_view(twin)` which creates a **null SRV** in a UAV twin slot. (`move_raw` also relies on AMD-specific 16B CPU descriptor layout, failing on NVIDIA/Intel/WARP.)
- **Proposed Correction:** Pass a `cpu_only: bool` flag rather than comparing `twin.ptr == staged(false, 1)`, and use `null_raw_uav_at` in `buffer_uav`.
- **Minimal Synthetic Regression Test:** Trigger the fallback path in `buffer_uav` on WARP with Debug Layer and verify the twin slot contains a valid raw `D3D12_UAV_DIMENSION_BUFFER` null descriptor accepted by a `RWByteAddressBuffer` shader.

### P8-4 — `null_for` Creates Typed `R32_UINT` (`NumElements = 0`) Buffer UAVs and Always Uses `TEXTURE2D` When `desc == None`
- **Classification:** Confirmed defect | **Severity:** Medium
- **Source Location:** `crates/victory-gpu/src/descriptor/host.rs` — `null_for` (L4998–5047), `null_uav_desc` (L5053–5087), `null_like` (L5114–5137)
- **Affected Invariant:** Null descriptors must match the shader's expected resource class (raw vs typed buffer, and texture dimension).
- **Evidence:** `null_for` (`L5029–5035`) creates `Format: R32_UINT, NumElements: 0, Flags: NONE` for buffer UAVs (instead of raw `R32_TYPELESS`, `NumElements: 1`, `FLAG_RAW` like `null_raw_uav_at`), and emits `TEXTURE2D` whenever `desc == None` regardless of the resource's actual dimension. `null_like` falls back to `TEXTURE2D` for dimension `11` (RT acceleration structure).
- **Proposed Correction:** Match `null_raw_uav_at` for raw/structured null buffer UAVs and query `ResourceDesc` dimension when `desc == None`.
- **Minimal Synthetic Regression Test:** Create a `null_for` raw buffer UAV and bind to a WARP compute shader declaring `RWByteAddressBuffer` with Debug Layer; assert `0` validation errors and clean zero reads.

### P8-5 — Counter UAVs Drop `_counter` / Zero `CounterOffsetInBytes` and Placed Texture UAVs Fall Back to Null
- **Classification:** Confirmed defect | **Severity:** Medium
- **Source Location:** `crates/victory-gpu/src/descriptor/host.rs` — `make_twinned` (L4510, L4558, L4582–4611), `buffer_uav` (L4079, L4106), `placed_texture` (L4981–4993)
- **Affected Invariant:** Counter UAVs must preserve `pCounterResource` and `CounterOffsetInBytes`; placed texture UAV writes must target the placed host texture rather than a null UAV.
- **Evidence:** `View::Unordered(resource, _counter, desc)` ignores `_counter`, passes `None` to `CreateUnorderedAccessView`, and zeroes `CounterOffsetInBytes`. `placed_texture` matches only `View::Placed(false, ...)` (SRV), returning `None` (-> `null_for`) for placed texture UAVs.
- **Proposed Correction:** Resolve `_counter`'s shadow buffer and offset in `buffer_uav` (preserving structured view when counter is present); support `View::Placed(true, ...)` in `placed_texture`.
- **Minimal Synthetic Regression Test:** Create a structured buffer UAV with a counter buffer (`CounterOffsetInBytes = 4096`), dispatch `IncrementCounter()` on WARP, and assert the counter buffer reads `1`.

---

## Priority 9: Array and Mip-Level View Correctness

### P9-1 — `first_shown > 0` with `desc == None` Hardcodes `TEXTURE2D` and `tiles::show_from` Ignores Non-2D Dimensions
- **Classification:** Confirmed defect | **Severity:** High
- **Source Location:** `crates/victory-gpu/src/descriptor/host.rs` — `make_twinned` (L4467–4487); `crates/victory-gpu/src/tiles.rs` — `show_from` (L729–759)
- **Affected Invariant:** Default (`desc == None`) SRVs on tiled textures must preserve array/cube/3D/1D dimensions, and `show_from` must clamp `MostDetailedMip` on all mip-bearing dimensions.
- **Evidence:** `descriptor/host.rs:4473–4485` hardcodes `D3D12_SRV_DIMENSION_TEXTURE2D` instead of calling `whole_view(&own)`. `tiles::show_from` (`tiles.rs:746–758`) handles only `TEXTURE2D` and `TEXTURE2DARRAY`, leaving `TEXTURE1D`, `TEXTURE1DARRAY`, `TEXTURE3D`, `TEXTURECUBE`, and `TEXTURECUBEARRAY` unclamped (sampling unmapped mip 0).
- **Proposed Correction:** Use `whole_view(&own)` at `descriptor/host.rs:4473` and handle all mip-bearing SRV dimensions in `tiles::show_from`.
- **Minimal Synthetic Regression Test:** Unit-test `show_from` on `TEXTURECUBE`, `TEXTURECUBEARRAY`, `TEXTURE3D`, and `TEXTURE1DARRAY` with `first = 2, levels = 6`, and verify `desc == None` on a 4-slice `TEXTURE2DARRAY` with `first_shown = 1` preserves `ArraySize = 4`.

### P9-2 — `from_base` Skips `TEXTURE2DARRAY` Views of 1-Slice 2D Textures and Does Not Clamp to Host `MipLevels`
- **Classification:** Confirmed defect | **Severity:** High
- **Source Location:** `crates/victory-gpu/src/descriptor/host.rs` — `from_base` (L4633–4645, called at L4488–4492); `crates/victory-gpu/src/resource.rs` — `from_level` (L104–112), `base_level` (L1455–1480)
- **Affected Invariant:** Views of mip-truncated host textures (`copy.base > 0`) must shift `MostDetailedMip`/`MipLevels`/`ResourceMinLODClamp` for every compatible dimension (including `TEXTURE2DARRAY` of a 1-slice 2D texture) and clamp `MostDetailedMip + MipLevels <= host_mips`.
- **Evidence:** `from_base` returns early if `desc.ViewDimension != D3D12_SRV_DIMENSION_TEXTURE2D`, leaving `TEXTURE2DARRAY` views unshifted (out-of-range mips -> D3D12 validation failure). Even for `TEXTURE2D`, `from_base` never clamps `MostDetailedMip < host_mips` or `MipLevels <= host_mips - MostDetailedMip`.
- **Proposed Correction:** Pass `host_mips` into `from_base`, handle `TEXTURE2DARRAY` (and other mip-bearing dimensions), and clamp `MostDetailedMip` and `MipLevels` to `[0, host_mips - 1]` / `[1, host_mips - most]`.
- **Minimal Synthetic Regression Test:** Create a 1-slice 6-mip 2D texture with `base = 2` (4 host mips), run `from_base` on a `TEXTURE2DARRAY` SRV (`MostDetailedMip = 2, MipLevels = 4`) and an oversized `TEXTURE2D` SRV (`MostDetailedMip = 1, MipLevels = 8`), and verify `CreateShaderResourceView` + sampling succeeds on WARP with Debug Layer.

### P9-3 — `fits()` (Post-M2 `b098255`/`b51fa8d`) Passes Typeless View Formats on Typeless Resources and Lacks Dimension/Mip/Array Bounds Checks
- **Classification:** Confirmed defect | **Severity:** High
- **Source Location:** `crates/victory-gpu/src/descriptor/host.rs` — `fits` (L4145–4203), called at L4454, L4551
- **Affected Invariant:** D3D12 forbids creating SRVs/UAVs with a typeless `DXGI_FORMAT` or with out-of-range mip/array/dimension/MSAA parameters.
- **Evidence:** M2 commits `b098255` (`alpha_implied_view` / `whole_view`) and `b51fa8d` (`casts_typed` / `cast_allowed`) are verified intact. However, in `fits()` (`L4168, L4196–4202`), when `own` is typeless (e.g. `R8G8B8A8_TYPELESS = 27`) and the title passes a typeless `view` format (`27`), `typeless` is `true` so the `!typeless` check is bypassed and `fits()` returns **`true` with a typeless format**. `fits()` also never validates `MostDetailedMip`, `MipLevels`, `FirstArraySlice + ArraySize`, `TEXTURECUBE` (`DepthOrArraySize >= 6`), or `TEXTURE2DMS` (`SampleDesc.Count > 1`).
- **Proposed Correction:** Reject typeless `view` formats in `fits()` and validate/clamp dimension, MSAA count, mip range, and array slice bounds against `d`.
- **Minimal Synthetic Regression Test:** Assert `fits(&r8g8b8a8_typeless_tex, Some(&mut 27), false) == false`, and assert out-of-range `FirstArraySlice`, `MostDetailedMip`, `TEXTURECUBE` (`DepthOrArraySize < 6`), and `TEXTURE2DMS` (`Count == 1`) views are rejected/clamped before `CreateShaderResourceView` on WARP.

---

## Priority 10: Existing Synthetic Regression Coverage Assessment (at `4e3bf49`)

M2 commits `7178b4e`, `da4ffd2`, and `8ce7f6c` established strong WARP format/cast/footprint coverage (`fixture.rs`, `fixture/references.rs`, `descriptor/host.rs:6366, 6416`) and serial WARP execution (`tools/test-synthetic.ps1`). However, across Priorities 1–9 of `crates/victory-gpu`, major coverage gaps remain:

| Priority Area | Current Coverage at `4e3bf49` | Gap Classification |
|---|---|---|
| **1. Descriptor heap exhaustion & allocation** | Pure CPU tests (`descriptor.rs:1570–1805`, `descriptor/host.rs:5995–6037`, `6280–6306`); 2 WARP creation-only tests (`5396`, `5476`) checking only `GetDeviceRemovedReason().is_ok()` | **No end-to-end WARP shader execution**; no capped-heap aliasing or exhaustion/fragmentation draw-drop tests |
| **2. In-flight descriptor reuse** | None | **0% coverage** (`VICTORY_LIST_HOLD` cut-list UAF, multi-submit without `Reset()`, `VICTORY_TABLE_MEMO` across cut lists, `sync_heaps` race) |
| **3. Resource lifetime & retirement** | Pure CPU (`pool.rs`, `pool/pages.rs`, `descriptor.rs:1786`, `book.rs:721`, `host.rs:11155`); 1 WARP migrate test (`pool/pages/migrate.rs:747`) | **0% WARP coverage** for `RETIRED`/`bury` under `VICTORY_LATE_WAIT=1`, `host_barrier` kind 1/2 retention, `RtvRecord` staleness, `StagingPiece` fence safety |
| **4. Copy/direct queue dependencies** | Pure CPU mock (`queue/behind.rs:973–1051`); 2 WARP `texture/ahead.rs` tests (`374`, `451`, silently skip on `!pool::fresh`); 10 `host/upcheck.rs` tests all `#[ignore]` | **0% active WARP coverage** for `relay_card_back` COPY vs DIRECT hazard and `ahead` vs `HostList::transition` race |
| **5. Fence ordering & allocator reuse** | Pure CPU (`fence.rs:213, 245`, `queue.rs:1307–1369`); 2 sequential WARP reuse tests (`indirect.rs:2501, 2684`) | **0% WARP coverage** for overlapped `VICTORY_LATE_WAIT=1` allocator/`PreludeSlot` reuse, `Fence` release-while-queued UAF, or monotonic `fence::set` |
| **6. Subresource state transitions** | `replay/gpu.rs:458`, `replay/states.rs:198, 234` (replay tool only); **0 tests** of runtime `list::barrier`, `host_barrier`, `ensure_state`, `HostList::transition`, `depth_state`, `copy_texture_region` | **0% runtime coverage** (neither CPU nor WARP) |
| **7. UAV & aliasing barriers** | `indirect.rs` (12 WARP clamp/batch tests); `ambient.rs:518` (PSO build only); **0 tests** of `list::host_barrier` (`kind 1, 2`), `VICTORY_PLANE_NOW`, `VICTORY_LIST_ALIAS_EXACT` | **0% runtime barrier coverage** for `twin.plane` UAV barriers and buffer aliasing barriers |
| **8. Null descriptor construction** | 1 pure CPU (`descriptor/host.rs:5272`); 2 WARP creation-only (`5211`, `5424`) checking only `GetDeviceRemovedReason().is_ok()` | **0% WARP shader execution** on null SRV/UAV/CBV; no tests for `create_cbv(NULL)`, null-desc MSAA/array RTV/DSV, or counter UAVs |
| **9. Array & mip-level views** | M2 WARP cast/RGB9E5 tests (`descriptor/host.rs:6366, 6416`, `fixture/references.rs`); pure CPU `from_base` (`5194`) and `show_from` (`tiles.rs:1578`) | **0% WARP execution** for `MostDetailedMip > 0`, `FirstArraySlice > 0`, `TEXTURE2DARRAY` `from_base`, `TEXTURECUBE`/`3D` `show_from`, or `fits()` bounds/typeless rejection |

### Cross-Cutting Testing Infrastructure Gap
None of the existing `victory-gpu` WARP tests enable and assert **zero D3D12 Debug Layer `ID3D12InfoQueue` errors**. Because WARP tolerates many illegal resource states and descriptor mismatches without returning an error from `ExecuteCommandLists`, enabling a shared debug-layer `ID3D12InfoQueue` zero-error assertion helper in M3B/M3C synthetic WARP tests is essential to catch `P6-C1`, `P6-C2`, `P6-C3`, `P6-S2`, `P4-1`, `P5-1`, and `P9-3` deterministically.
