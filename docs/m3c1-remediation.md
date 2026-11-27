# SCARLETT — M3C-1R: Descriptor Binding Remediation

- **Branch:** `antigravity/m3c1-descriptor-heap-integrity`
- **Incoming tip:** `2fe37caa57f7dae95f5178e2ec519f1bf785a095`
- **Validation environment:** Serial WARP (`VICTORY_D3D12_WARP=1`, `--test-threads=1`), Rust `1.98.1`, Windows 11 Pro. No physical GPU execution, proprietary title execution, proprietary asset inspection, launcher changes, or OS modifications occurred.

---

## 1. Remediation Decisions and Evidence

### R1 — Fallback Heap Capacity Mismatch (`a4b6667f49a985d753527b5bd64996b90db6f63c`)
- **Confirmed defect:** `Host::fallback_view_heap` (`crates/victory-gpu/src/host.rs:6694`) and `Host::fallback_sampler_heap` allocate 1-descriptor shader-visible heaps. When no guest view heap was bound (`self.heaps[0] == 0`), `State::host_word(USER_VIEW_COUNT)` returned `0`, causing `clamp_guest_view_index` to redirect every `ResourceHeap` index to `view_heap_limit()` (e.g., `999_999` or `2_097_151`, or `2 * raw - 1` with raw twins) — indexing far outside the 1-descriptor fallback heap. Similarly, `SamplerHeap` clamps to `2047` against a 1-descriptor fallback sampler heap. Additionally, if a prior non-accessing draw bound `[0, 0]` and cached `self.host_heaps_set = true`, a subsequent accessing draw with `[0, 0]` would bypass the heap check on the fast path.
- **Correction (`crates/victory-gpu/src/draw.rs`):**
  - Added `shader_heap_requirements(host: &HostShader, used: &[UsedResource]) -> (bool, bool)` and `pipeline_heap_requirements(p: &HostPipeline) -> (bool, bool)` to determine whether any stage accesses the view heap (`RootType::ResourceHeap`, `USER_VIEW_COUNT`, non-sampler `RootType::Table`, or `SLOT_STRIDES`/`SLOT_TABLE_STRIDES`/`SLOT_MEMORY`) or the sampler heap (`RootType::SamplerHeap` or sampler `RootType::Table`).
  - Updated `State::bind_descriptor_heaps(&mut self, list, need_view, need_sampler)` to reject `(need_view && self.heaps[0] == 0)` and `(need_sampler && self.heaps[1] == 0)` **before** the `self.host_heaps_set && self.host_heaps == self.heaps` cache check, returning `false` (dropping the draw) instead of binding a 1-descriptor fallback heap.
  - Preserved legitimate fallback heap binding when `!need_view && self.heaps[0] == 0` or `!need_sampler && self.heaps[1] == 0`.
- **Regression:** `draw::tests::fallback_heap_rejected_when_shader_accesses_heap_and_allowed_otherwise` verifies shader requirement classification, legitimate fallback binding for `(false, false)`, rejection of `(true, false)` and `(false, true)` even after `host_heaps_set` was cached for `[0, 0]`, and acceptance once a full-capacity guest heap is bound.

### R2 — Remaining Fail-Open Table Paths (`e1a843370b1fcf99a75157abdc1f660d6ae940e8`)
- **Confirmed defect:**
  1. In `State::tables` (`crates/victory-gpu/src/draw.rs`), fresh/snapshot table loops executed `continue` without pushing `(slot, u32::MAX)` when `roots_ref` was missing/non-`Root::Table`, `heap_of(table)` was `None`, `heap.samplers()` was `true`, or `(table - heap.start) % 32 != 0`.
  2. Directly mirrored tables (`!selected_slot(&fresh, group.slot)`) had no fail-closed validation at all; `table_entry` silently returned on missing/invalid handles, incompatible heap kinds, misaligned offsets, or out-of-bounds entries.
  3. `State::bind_rest` then fell back to `State::user_value`, which returned `0` for invalid or missing `RootType::Table` arguments — binding descriptor slot `0` instead of dropping the draw.
- **Correction (`crates/victory-gpu/src/draw.rs`):**
  - Added `has_sampler` and `has_view` to `TableGroup` (populated in `TablePlan::new`).
  - Added `State::validate_table_group` (verifying `Root::Table`, `heap_of`, heap-kind compatibility, 32-byte view / 16-byte sampler alignment, and initialized `heap.host()`) and `State::table_user_value -> Option<u32>`.
  - Updated `State::tables` to validate **every** required `group` in `plan.groups` (both fresh/snapshot and directly mirrored, including sampler-table bounds), recording `(slot, u32::MAX)` and incrementing `DYNAMIC_DROPS` on any failure while leaving unused root slots untouched.
  - Updated `State::bind_rest` (and `ambient`) to use `table_user_value` for required `RootType::Table` user-data words, returning `false` on `None` instead of substituting `0`.
- **Regression:** `draw::tests::invalid_fresh_and_direct_tables_fail_closed_without_rejecting_unused_roots` covers missing root arguments, wrong root kinds (`Root::View`), out-of-bound-heaps handles, incompatible heap kinds (sampler heap for view table and vice versa), misaligned handles, and verifies that invalid/garbage unused root slots do not reject valid required tables.

---

## 2. Additional Verification (`5e29b0b5d5a2e013360a0e83455d22720d58ee0b`)

- **Scalar & per-lane descriptor indexing + raw twin null-slot mapping:**
  - Scalar (`Source::Loaded` / `heap_index`): covered by `emit::valu_tests::guest_bindless_indices_are_isolated_from_dynamic_tables_on_warp` (`raw_base = 0` and `raw_base = 16`, preserving dynamic `RootType::Table` access).
  - Per-lane (`Source::Fetched` / `fetched_index` via `global_load_dwordx4` waterfall loop): added `emit::valu_tests::per_lane_guest_bindless_indices_isolated_from_dynamic_slots_on_warp` on WARP (`raw_base = 0` and `raw_base = 16`, 4 threads: lanes `0..1` read valid guest slots, lanes `2..3 >= guest_count` resolve to null slot `15` / raw twin null slot `31 = 16 | 15`, DXIL validated).
- **Shader cache compatibility:** `shader_cache::tests::entries_round_trip_and_reject_damage` confirms `RootType::Other(USER_VIEW_COUNT)` round-trips cleanly and `VICTORY_TRANSLATOR` invalidates older cache entries.
- **Lock-order and concurrent `Heap::host()` / pending replay review:**
  - Lock hierarchy audited in `crates/victory-gpu/src/descriptor.rs`:
    - `descriptor::mirror`: `SHADER_HEAPS (read)` -> `heap.pending` -> (drop `pending`) -> `host.mirror`.
    - `Heap::host`: `heap.pending` -> `HostHeap::new` (`GPU_RANGES`, `PLACED_SPANS`) -> `h.mirror` -> `self.host.set(h)`.
    - `Heap::drop`: `SHADER_HEAPS (write)` (exclusive).
    - Neither `HostHeap::new` nor `h.mirror` acquires `SHADER_HEAPS` or `heap.pending`; no lock-order inversion exists.
  - Added `descriptor::tests::concurrent_host_init_and_pending_mirror_have_no_lost_writes_or_deadlock`: verifies transient `FAIL_FILL_NULL` preserves `pending`, then races 4 initializer threads and 4 `mirror()` threads concurrently with zero deadlocks, a single published `HostHeap` instance across all callers, and `pending` completely drained.

---

## 3. Validation Results

Executed with `VICTORY_D3D12_WARP=1`, `CARGO_BUILD_JOBS=4`, `cargo +1.98.1 test --workspace --locked --no-fail-fast --lib --bins --tests [--all-features] -- --test-threads=1 --show-output --color never`, tallied with the `tools/test-synthetic.ps1` status parser (17/17 harnesses complete):

| Suite | Incoming Baseline (`2fe37ca`) | M3C-1R Result (`5e29b0b`) | Delta |
| :--- | :--- | :--- | :--- |
| **Default** | `1,048 passed, 0 failed, 51 ignored, 32 unavailable` | **`1,052 passed, 0 failed, 51 ignored, 32 unavailable`** | `+4 passed`, `0` regressions |
| **All features** | `1,107 passed, 0 failed, 52 ignored, 32 unavailable` | **`1,111 passed, 0 failed, 52 ignored, 32 unavailable`** | `+4 passed`, `0` regressions |

- **Repository asset policy (`cargo +1.98.1 xtask policy`):** `asset policy: 379 files ok`.
- **Unavailable capabilities:** D3D12 Debug Layer / `ID3D12InfoQueue` remains unavailable on this Windows host (32 unavailable tests total, including `draw::tests::debug_layer_checks_descriptor_heap_integrity` and `host::batch::debug_layer_checks_barriers_and_prelude`, which explicitly emit `VICTORY_UNAVAILABLE: enabled D3D12 Debug Layer and InfoQueue required`).
- **Observed pre-existing non-deterministic test note:** During the first `--all-features` run, pre-existing test `descriptor::host::tests::views_off_their_elements_get_a_copy_of_their_bytes` failed once (`left: 4194304, right: 2048`) due to a 1-in-57 OS heap alignment coincidence where `(start + 8) % 456 == 0` on a 4096-byte-aligned `Vec`. It passed in isolation and on the full `--all-features` re-run (`1,111 passed, 0 failed`); it was left untouched as out-of-scope.

---

## 4. Exact M3C-1R Commit Hashes (`antigravity/m3c1-descriptor-heap-integrity`)

1. `a4b6667f49a985d753527b5bd64996b90db6f63c` — `gpu: reject 1-descriptor fallback heap when shader accesses that heap (M3C-1R R1)`
2. `e1a843370b1fcf99a75157abdc1f660d6ae940e8` — `gpu: fail closed on invalid required fresh and direct descriptor tables (M3C-1R R2)`
3. `5e29b0b5d5a2e013360a0e83455d22720d58ee0b` — `test: add per-lane bindless isolation and concurrent Heap::host tests (M3C-1R)`
4. *(Documentation commit)* — `docs: add M3C-1R descriptor binding remediation report`
