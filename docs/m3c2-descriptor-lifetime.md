# SCARLETT — M3C-2: In-Flight Descriptor Ownership and Reuse

- **Repository:** `EsMiguelRdgz/victory-scarlett-3070-compat`
- **Integration base:** `integration/m2-validated-candidate` (`ea02c0aabb28372fed139049ad82c7bef12f5182`)
- **Worktree branch:** `antigravity/m3c2-descriptor-lifetime`
- **Audit reference:** `antigravity/m3a-sync-descriptor-audit` (`6dbc5d9c9cae10ed52577ce61e170f59d374cf8a`)
- **Validation environment:** Rust `1.98.1`, serial WARP (`VICTORY_D3D12_WARP=1`, `--test-threads=1`), no physical GPU execution.

## Summary of Commits

Each independently verified correction is committed separately on `antigravity/m3c2-descriptor-lifetime`:

| Commit | Scope | Summary |
| --- | --- | --- |
| `f9126f7` | Test reliability | Make `descriptor::host::tests::views_off_their_elements_get_a_copy_of_their_bytes` alignment deterministic against the 456-byte stride modulo. |
| `89ce753` | **P2-1** | Reset `State::recording = 0` in `State::replay` so cut lists independently retain resources on new `HostList`s; clear `kept` slots in `HostHeap::release`. |
| `7cebd83` | **P2-2** | Share `HostList`, `uploads`, and `State` via `Arc` between guest `List` and submitted `Detached` flights; preserve closed lists for repeated submissions without `Reset()`. |
| `53b0975` | **P2-3** | Clear `fresh_tables`, `entry_memo`, `view_memo`, `last_bind`, and `fresh_contents` in `State::replay`; gate memo hits on monotonic `descriptor_generation()` bumped on `HostHeap::unmake`, `descriptor::forget`, and `Heap::drop`. |
| `2747814` | **P2-4** | Skip speculative `sync_early` passes while `execute_late` GPU work is in flight; defer destructive overwrites of already-mirrored live shader-visible slots in `sync_heaps` until `Host::settle` confirms completion, then flush via `flush_deferred_heaps()`. |
| `89157ca` | **P3-2** | Track live RTV/DSV guest resources in a monotonic generation registry invalidated by `descriptor::forget`; reject stale/ABA RTV/DSV records in `rtv_record`/`dsv_record` and include generation in `RtvRecord::key()`. |
| `07f1ce5` | **P2-5** | Assign each `Heap` a monotonic `id: u64`; key `State::dynamic`, `root_srv_slots`, `root_uav_slots`, `release_dynamic`, `constant_slot`, and `card_steps::FillTo::Slot` by `heap_id` instead of raw `Heap` pointers to eliminate heap-address ABA. |

*(The report commit follows `07f1ce5`.)*

---

## Detailed Findings, Ownership Invariants, and Corrections

### 1. Test Reliability: `views_off_their_elements_get_a_copy_of_their_bytes` (`f9126f7`)

- **Root cause:** `off_elements(offset, 456, false, 0)` checks `!offset.is_multiple_of(16) && !offset.is_multiple_of(456)`. Because `456 = 8 * 57`, a 4096-byte-aligned `start` has a 1-in-57 chance of yielding `((start + 8) - shadow_base) % 456 == 0`, making `start + 8` element-aligned relative to the 4 MiB shadow window and causing `view_home` to return the shadow window instead of a 2048-byte aligned copy.
- **Correction:** In `crates/victory-gpu/src/descriptor/host.rs`, query `shadow_base = crate::shadow::find(start, 4096).unwrap().span().0` and deterministically select `off_structured` from `[8u64, 24u64]` such that `!rel.is_multiple_of(16) && !rel.is_multiple_of(456)`.

### 2. P2-1 — Resource Retention Across Cut Command Lists and Recording Epochs (`89ce753`)

- **Source evidence:**
  - `crates/victory-gpu/src/draw.rs` (`State::replay`): Cutting a guest list at a memory wait (`list::cut`) creates a brand-new `HostList`, but `State::replay` preserved `self.recording`. Subsequent calls to `HostHeap::make_listed_in` saw the pre-cut recording ID and skipped `list.keep(...)` on the post-cut `HostList`, leaving part 1 without independent `ID3D12Resource` ownership if part 0 retired first.
  - `crates/victory-gpu/src/descriptor/host.rs` (`HostHeap::release`): Releasing dynamic descriptor slots `[first, first + n)` cleared the free bitmap without clearing `self.kept[self.count + i]`, leaking pinned `ID3D12Resource` references in idle dynamic slots until overwritten.
- **Ownership invariant:** Every `HostList` (including post-cut continuations) starts its own `recording` epoch and independently pins every resource its descriptors reference; releasing dynamic slots immediately releases `HostHeap::kept` references.
- **Regression test:** `draw::tests::cut_list_replay_resets_recording_epoch_and_retains_resources` (WARP, PASSED).
- **Overhead:** Negligible (single `u64` reset on rare cut-list replay; slot `Option::take()` on dynamic slot release outside the `next` mutex).

### 3. P2-2 — Descriptor Ownership Across Repeated Command-List Submissions (`7cebd83`)

- **Source evidence:**
  - `crates/victory-gpu/src/list.rs` (`List`, `Part`, `Detached`, `detach`, `detach_parts`, `reset`, `recycle`): Previously, `detach`/`detach_parts` moved `HostList`, `uploads`, and `State` out of `List` and replaced `List.host` with an empty closed list; `queue.rs` also called `list::tables_done` immediately after synchronous `host.execute`. Under D3D12, a closed command list may legally be submitted multiple times without `Reset()`. Stripping `List` or freeing dynamic descriptor slots on submission #1 corrupted or emptied submission #2.
- **Ownership invariant:** `List` and each submitted `Detached` share `Arc<HostList>`, `Arc<Mutex<Vec<Upload>>>`, and `Arc<Mutex<State>>`:
  - `detach`/`detach_parts` clone `Arc`s without stripping `List`, leaving closed lists intact for repeated submissions.
  - `Detached::release_tables` only calls `State::tables_done()` when `Arc::strong_count(&self._state) == 1` (i.e., `List` has been reset/dropped and no other in-flight submission still owns that recording).
  - `list::recycle` uses `Arc::try_unwrap(host)` so a `HostList` is reset and returned to `IDLE` only when no guest `List` or other submission holds it.
  - `list::reset` replaces `uploads`/`state` with fresh `Arc`s and allocates a new `HostList` whenever an in-flight `Detached` still holds the previous `Arc<HostList>`.
  - Removed premature `list::tables_done` calls in `crates/victory-gpu/src/queue.rs`.
- **Regression test:** `list::tests::repeated_submission_without_reset_preserves_host_list_and_dynamic_slots` (WARP, PASSED).
- **Overhead:** Atomic `Arc` clone/drop per submitted list; zero GPU stalls.

### 4. P2-3 — Stale Table and Descriptor Memoization (`53b0975`)

- **Source evidence:**
  - `crates/victory-gpu/src/draw.rs` (`State::replay`, `entry_begin`, `entry_end`, `root_view_memo`, `root_ready_memo`, `State::tables`, `last_bind`): `State::replay` did not clear `entry_memo`, `view_memo`, `fresh_tables`, or `last_bind` across cut-list replay. In addition, `entry_begin` ran before `HostHeap::mirror` and did not observe external slot/resource invalidation (`HostHeap::unmake`, `descriptor::forget`, `Heap::drop`) when guest descriptor bytes and `HostList::epoch` remained unchanged.
- **Ownership invariant:** Per-list memos never span cut-list `HostList` boundaries, host-slot unmake events, resource destruction, or shader-visible heap drops.
- **Correction:**
  - Cleared `fresh_tables`, `entry_memo`, `view_memo`, `last_bind`, and `fresh_contents` in `State::replay` (and `last_bind` in `State::tables_done`).
  - Added lock-free monotonic `descriptor::descriptor_generation()` bumped in `HostHeap::unmake`, `descriptor::forget`, and `Heap::drop`, and validated it in `entry_memo`, `view_memo`, `FreshTable`, and `last_bind`.
- **Regression test:** `draw::tests::memo_invalidated_across_cut_replay_and_descriptor_generation` (WARP, PASSED).
- **Overhead:** One `Acquire` atomic `u64` load per memo check; no locks, no GPU waits.

### 5. P2-4 — Descriptor Mutation While Referenced by In-Flight GPU Work (`2747814`)

- **Source evidence:**
  - `crates/victory-gpu/src/descriptor.rs` (`begin_sync_heaps`, `sync_heaps`): The `victory-heap-sync` background thread ran speculative `sync_early` passes every 4 ms and submission sync passes without checking whether `execute_late` flights were still in flight (`host::flying()`). Calling `HostHeap::mirror` on an already-mirrored live shader-visible slot (`!host.shows_none(index)`) mutated the descriptor in place while in-flight GPU work could still read it.
- **Ownership invariant:** Speculative background sync never mutates descriptors while asynchronous GPU work is in flight; destructive overwrites of already-mirrored live shader-visible slots are deferred until in-flight GPU work settles, while populating previously-empty (`shows_none`) slots proceeds without stalling.
- **Correction:**
  - Exposed `host::has_in_flight_work()` (wrapping `flying()`).
  - Skipped `!asked` (`sync_early`) rounds when `has_in_flight_work()` is true.
  - Added `HostHeap::defer_sync` / `take_deferred_sync` and `DEFERRED_SYNC`; during `sync_heaps()`, slots with `in_flight && !host.shows_none(index)` are deferred rather than overwritten in place.
  - In `crates/victory-gpu/src/host.rs`, `heaps_synced.finish()` returns whether live overwrites were deferred; only when `true` does the submitting thread (already holding `&mut submitted`, preventing any lock-order deadlock) call `self.settle(&mut submitted, WHY_SYNC)` followed by `crate::descriptor::flush_deferred_heaps()`.
- **Regression test:** `descriptor::tests::in_flight_work_defers_live_slot_overwrite_without_blocking_empty_slots` (WARP, PASSED).
- **Overhead:** Zero GPU synchronization when no flights are in flight or when only empty slots are populated; targeted settle only on actual live-slot overwrite during active flights.

### 6. P3-2 — Stale RTV/DSV Records After Guest-Resource Destruction (`89157ca`)

- **Source evidence:**
  - `crates/victory-gpu/src/descriptor.rs` (`RtvRecord`, `create_rtv`, `create_dsv`, `rtv_record`, `dsv_record`, `forget`): `RtvRecord` embedded a raw `This` resource pointer with no invalidation in `descriptor::forget(resource)`. After `Resource::drop`, `rtv_record`/`dsv_record` continued returning dangling `RtvRecord`s, and `RtvRecord::key()` used raw pointer addresses vulnerable to ABA in `State::host_targets`.
- **Ownership invariant:** Every non-null `RtvRecord` carries a monotonic resource generation validated against `RTV_RESOURCES` (invalidated in `descriptor::forget`); typed null RTV/DSV records (`resource.is_null()`, `generation == 0`) remain valid; `RtvRecord::key()` includes `generation`.
- **Regression test:** `descriptor::tests::rtv_and_dsv_records_invalidate_on_resource_forget_without_aba` (WARP, PASSED).
- **Overhead:** `RwLock` read lookup on RTV/DSV bind/clear; `write` insert on first RTV/DSV per resource and remove on `forget`.

### 7. P2-5 (Confirmed & Fixed) and P1-4 (Investigated — No Defect Established)

- **P2-5 (`07f1ce5` — Confirmed raw-pointer ABA):** `State::dynamic`, `root_srv_slots`, `root_uav_slots`, `release_dynamic`, `constant_slot`, and `card_steps::FillTo::Slot` previously keyed shader-visible heaps by raw `*const Heap as usize`. If a guest `Heap` was dropped while an un-reset `List` or in-flight `Detached` still referenced it and a new `Heap` reused the freed address, `release_dynamic` or `constant_slot` could release or overwrite live dynamic slots in the new heap.
  - **Correction:** Added monotonic `Heap::id: u64` (`NEXT_HEAP_ID`), stored it in `SHADER_HEAPS`, and keyed all dynamic-slot release and deferred constant-slot paths by `heap_id: u64`.
  - **Regression test:** `descriptor::tests::stale_heap_id_cannot_release_recreated_heap_dynamic_slots` (WARP, PASSED).
- **P1-4 (Investigated — No defect established):** Re-verified `HostHeap::staged()` (`crates/victory-gpu/src/descriptor/host.rs`). The staging heap is a fixed-capacity, non-shader-visible CPU descriptor heap used solely as a synchronous `CopyDescriptorsSimple` source under lock; it is never bound to a GPU pipeline and does not exhibit a lifetime or capacity defect. No production change was made.

---

## Stage 3 Validation Results

All validation ran serially on WARP (`VICTORY_D3D12_WARP=1`, `--test-threads=1`, `CARGO_BUILD_JOBS=4`) with no physical GPU workloads:

| Suite | Incoming Baseline (`ea02c0a`) | M3C-2 (`07f1ce5`) | Delta |
| --- | --- | --- | --- |
| `cargo +1.98.1 xtask policy` | Pass | **Pass** (`380 files ok`) | Clean |
| Default workspace (`--lib --bins --tests`) | `1,052 passed, 0 failed, 51 ignored, 32 unavailable` | **`1,058 passed, 0 failed, 51 ignored, 32 unavailable`** | **+6 passed, 0 failed** |
| `--all-features` workspace (`--lib --bins --tests`) | `1,111 passed, 0 failed, 52 ignored, 32 unavailable` | **`1,117 passed, 0 failed, 52 ignored, 32 unavailable`** | **+6 passed, 0 failed** |

### Unavailable Capabilities and Remaining Limitations

- **D3D12 Debug Layer / `ID3D12InfoQueue`:** Not installed on this Windows host (`host.messages` is `None`). All 32 tests requiring an enabled D3D12 Debug Layer emit `VICTORY_UNAVAILABLE:` and are reported explicitly as `unavailable` (never counted as passes).
- **Physical GPU execution:** Not executed per project constraints; all GPU validation ran on WARP.
- **Direct guest-API `mirror()` during active `execute_late` flights:** P2-4 guards `sync_early` and `sync_heaps` (write-watch raw CPU descriptor copies) against overwriting live mirrored slots while GPU flights are active. Direct guest `Create*View` API calls (`descriptor::mirror`) on a shader-visible slot that a guest illegally overwrites while still referenced by an in-flight command list remain governed by D3D12 guest synchronization rules.
