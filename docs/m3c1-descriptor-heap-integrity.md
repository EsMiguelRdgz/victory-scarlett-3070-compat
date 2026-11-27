# SCARLETT — M3C-1: Descriptor Heap Isolation and Allocation Integrity

- **Repository:** `EsMiguelRdgz/victory-scarlett-3070-compat`
- **Integration base:** `integration/m2-validated-candidate` (`f34d7971fbe6d70dc1f2cd94357f158b46dff47f`)
- **Audit reference:** `antigravity/m3a-sync-descriptor-audit` (`6dbc5d9c9cae10ed52577ce61e170f59d374cf8a`) and `docs/m3b-independent-remediation.md`
- **Implementation branch:** `antigravity/m3c1-descriptor-heap-integrity`
- **Validation environment:** Serial WARP (`VICTORY_D3D12_WARP=1`, `--test-threads=1`), Rust `1.98.1`, Windows 11 Pro. No physical GPU execution, proprietary title execution, or proprietary asset inspection occurred.

---

## 1. Finding-by-Finding Decisions

| Finding | Classification | Decision | Commit |
| :--- | :--- | :--- | :--- |
| **P1-1** | Confirmed defect | **Fixed & verified** — Isolate guest-originated bindless indices (`RootType::ResourceHeap`) at or past `USER_VIEW_COUNT` (`HostHeap::count()`) to `view_heap_limit()` without clamping legitimate `RootType::Table` dynamic allocations; handle differing heap capacities, raw twins, indexed views (`TableGroup::needs_snapshot`), checked heap arithmetic, and shader cache compatibility. | `63b298b80fdb8fd727eadf3083399504af0bc1e8` |
| **P1-2** | Confirmed defect | **Fixed & verified** — Compare table spans against `host.dynamic_count()` with checked arithmetic, fail closed with `(slot, u32::MAX)` on oversized/out-of-span/missing-host/fragmented/exhausted allocations, log and count `DYNAMIC_DROPS` across `tables`, `root_uav`, and `root_srv_table`, and saturate `HostHeap::release` end indices. | `3aa38eb4faa57deae0f1fefd7203a1d249922a9a` |
| **P1-3** | Confirmed defect | **Fixed & verified** — Reject uninitialized `HostHeap` when `fill_null` fails (deferring `GPU_RANGES`/`PLACED_SPANS` registration until after null-init succeeds), switch `Heap::host` to non-poisoning `OnceLock<HostHeap>`, and refuse fallback heap substitution in `State::bind_descriptor_heaps` whenever a bound guest heap has `host() == None`. | `765cd0fb1040905ed1ef3c4e167f990ded261814` |
| **P1-4** | Suspected / Not a confirmed defect | **Investigated; no production change** — See P1-4 assessment below. | — |

### P1-4 Investigation (`staged()` Fallback to In-Place Shader-Visible Writes)
- **Source locations:** `crates/victory-gpu/src/descriptor/host.rs` (`staged`, `HostHeap::at`, `HostHeap::put`, `HostHeap::twin`, `HostHeap::put_twin`, `HostHeap::copy_to`).
- **Assessment:** `staged()` allocates a CPU-only staging heap of `2 * 4096` descriptors (2 slots per OS thread, returned to `PLACES` on thread exit) and intentionally falls back to in-place writes when `VICTORY_VIEW_COPY=0` is requested or when >4,096 concurrent descriptor-writing threads exist simultaneously. Within any thread, `STAGE` (`OnceLock`) and `PLACE` (`thread_local!`) are consistent between `at()`/`twin()` and `put()`/`put_twin()`, so there is no mismatched copy or corruption on the normal path. Because no concrete failure or invariant violation was established under realistic concurrency, no speculative change was made.

---

## 2. Original Failure Evidence

Before implementing each fix, original synthetic fixtures demonstrated the defects:

- **P1-1 (`draw::tests::indexed_view_past_host_count_requires_snapshot`):**
  ```text
  TableGroup::needs_snapshot must return true when indexed views can reach >= host_count
  ```
  Additionally, in `crates/victory-shader/src/emit/lower.rs`, `heap_index` and `fetched_index` emitted no guest-capacity check for `RootType::ResourceHeap`, allowing guest bindless indices in `[HostHeap::count()..view_heap_limit())` to alias directly into live dynamic descriptor tables.
- **P1-2 (`draw::tests::oversized_and_fragmented_dynamic_tables_fail_closed`):**
  ```text
  oversized descriptor table must fail closed with (slot, u32::MAX), got []
  ```
  `State::tables` executed `continue` without pushing `(slot, u32::MAX)` when `n > DYNAMIC` or `last` fell outside `heap`, allowing `bind_rest` to proceed with un-snapshotted raw title offsets.
- **P1-3 (`descriptor::host::format_view_tests::failed_null_initialization_rejects_uninitialized_heap`):**
  ```text
  HostHeap::new must return None when fill_null fails instead of exposing uninitialized descriptor memory
  ```
  `HostHeap::new` logged a warning on `fill_null` failure and still returned `Some(h)` with uninitialized descriptor memory, while `bind_rest` substituted `fallback_view_heap()` / `fallback_sampler_heap()` for bound guest heaps whose `host()` returned `None`.

---

## 3. Architectural Decisions and Corrective Implementation

### P1-1 — Guest vs. Dynamic Descriptor Isolation (`63b298b8`)
- **Runtime per-heap guest capacity (`USER_VIEW_COUNT`):** Added `pub const USER_VIEW_COUNT: u32 = 0x109` in `crates/victory-shader/src/emit/shader.rs` (re-exported from `victory_shader::emit`). `State::host_word` in `crates/victory-gpu/src/draw.rs` supplies the currently bound host view heap's `HostHeap::count()` dynamically per draw/dispatch, supporting independent heap capacities without recompiling shaders.
- **Distinguishing guest-originated vs. dynamic indices:** In `crates/victory-shader/src/emit/lower.rs`, `clamp_guest_view_index` is applied exclusively to `RootType::ResourceHeap` leaves in `heap_index` and `fetched_index` (when `!sampler && view_heap_limit() != 0`), redirecting `index >= USER_VIEW_COUNT` to `view_heap_limit()` (the dedicated null slot). `RootType::Table` indices bypass `clamp_guest_view_index`, preserving legitimate dynamic descriptor tables allocated in `[count..count + dynamic)` while keeping them bounded by `view_heap_limit()`.
- **Raw twins (`raw_views`):** Because `clamp_guest_view_index` executes before `raw_twin`, any out-of-range guest `ResourceHeap` buffer index becomes `null = raw - 1`, which `raw_twin` maps to `(raw - 1) | raw = 2 * raw - 1` (the dedicated null raw buffer view).
- **Indexed views & overflow guards:** `TableGroup::needs_snapshot` now forces snapshotting when `!self.indexed.is_empty() && heap.count() > host_count`, when any computed indexed slot is `>= host_count` or out of `heap`, or when `index_at(self.max_dword)` overflows past `heap`. `HostHeap::new` uses `checked_add` / `checked_mul` / `saturating_sub`.
- **Shader cache compatibility:** `shader_cache.rs` encodes/decodes `RootType::Other(USER_VIEW_COUNT)` seamlessly (`6 + 0x109`), and `VICTORY_TRANSLATOR` (BLAKE3 of `victory-shader` sources) automatically invalidates stale cached entries lacking `USER_VIEW_COUNT` clamping.

### P1-2 — Dynamic Allocation Exhaustion and Fragmentation (`3aa38eb4`)
- Added `HostHeap::dynamic_count()` and switched `State::tables` to check `n <= host.dynamic_count()` with `checked_add(1)`.
- Every failure path in `State::tables` (missing `heap.host()`, oversized `n`, out-of-heap span, or `host.dynamic(n)` exhaustion/fragmentation after `settle_for_fence()`) now pushes `(slot, u32::MAX)` and increments `DYNAMIC_DROPS`, ensuring `bind_rest` returns `false` and never executes an invalid or partially bound draw.
- `State::root_uav` and `State::root_srv_table` now log `once!` and increment `DYNAMIC_DROPS` before returning `false` on `host.dynamic(1)` exhaustion.
- `HostHeap::release` uses `at.saturating_add(n)`.

### P1-3 — Heap Initialization and Fallback Rejection (`765cd0fb`)
- `HostHeap::new` now returns `None` if `h.fill_null(kind, size)` returns `Err`, and defers `GPU_RANGES` / `PLACED_SPANS` registration until after `fill_null` succeeds. `fill_null` returns `Err(E_FAIL)` if `host()` is `None`.
- Changed `Heap::host` (`crates/victory-gpu/src/descriptor.rs`) from `OnceLock<Option<HostHeap>>` to `OnceLock<HostHeap>`, so a transient initialization failure leaves `host` unset and preserves `pending` descriptor writes rather than permanently poisoning the heap.
- Extracted `State::bind_descriptor_heaps` in `crates/victory-gpu/src/draw.rs`: when the guest bound a heap (`h != 0`) and `title_heap.host()` is `None`, it refuses fallback substitution, leaves `self.host_heaps_set` unchanged, and returns `false` (dropping the draw). Fallback heaps are bound only when the guest did not bind a heap of that kind (`h == 0`).

---

## 4. Regression and Validation Results

### New M3C-1 Regression Tests

| Test | Crate | Scope | Result |
| :--- | :--- | :--- | :--- |
| `emit::valu_tests::guest_bindless_indices_are_isolated_from_dynamic_tables_on_warp` | `victory-shader` | P1-1 WARP execution: boundary isolation (`idx == count`), OOB indices, dynamic table preservation, differing capacities with same PSO, `raw_views = 0` and `raw_views = 16`, DXIL validation | **PASS** |
| `draw::tests::indexed_view_past_host_count_requires_snapshot` | `victory-gpu` | P1-1 `TableGroup::needs_snapshot` with `RootIndexedView` (capped & OOB vs. in-range) | **PASS** |
| `draw::tests::host_word_reports_independent_bound_heap_capacities` | `victory-gpu` | P1-1 `State::host_word(USER_VIEW_COUNT)` across independent heaps (`64` vs `128`) | **PASS** |
| `shader_cache::tests::entries_round_trip_and_reject_damage` | `victory-gpu` | P1-1 cache round-trip with `RootType::Other(USER_VIEW_COUNT)` | **PASS** |
| `draw::tests::oversized_and_fragmented_dynamic_tables_fail_closed` | `victory-gpu` | P1-2 oversized span, `dynamic(cap + 1)`, exhaustion, fragmentation (`free = 2`, max run `= 1`), `State::tables` fail-closed `(slot, u32::MAX)`, and coalescing recovery after `release` | **PASS** |
| `descriptor::host::format_view_tests::failed_null_initialization_rejects_uninitialized_heap` | `victory-gpu` | P1-3 deterministic `FAIL_FILL_NULL` fault injection -> `HostHeap::new` returns `None` | **PASS** |
| `draw::tests::failed_bound_heap_rejects_fallback_substitution` | `victory-gpu` | P1-3 fallback rejection for failed bound heap, non-poisoning recovery, and legitimate fallback binding when unbound | **PASS** |
| `draw::tests::debug_layer_checks_descriptor_heap_integrity` | `victory-gpu` | Explicit Debug Layer + `ID3D12InfoQueue` check | **UNAVAILABLE** (see below) |

### Serial WARP Workspace Suites vs. Baseline

Executed with `VICTORY_D3D12_WARP=1`, `CARGO_BUILD_JOBS=4`, `cargo +1.98.1 test --workspace --locked --no-fail-fast --lib --bins --tests [--all-features] -- --test-threads=1 --show-output --color never`, tallied with the `tools/test-synthetic.ps1` parser (17/17 test harnesses complete):

| Suite | M3C-1 Baseline (`f34d797`) | M3C-1 Result (`765cd0f`) | Delta |
| :--- | :--- | :--- | :--- |
| **Default** | `1,042 passed, 0 failed, 51 ignored, 31 unavailable` | **`1,048 passed, 0 failed, 51 ignored, 32 unavailable`** | `+6 passed`, `+1 unavailable` (explicit Debug Layer check), `0` regressions |
| **All features** | `1,101 passed, 0 failed, 52 ignored, 31 unavailable` | **`1,107 passed, 0 failed, 52 ignored, 32 unavailable`** | `+6 passed`, `+1 unavailable` (explicit Debug Layer check), `0` regressions |

- **Repository asset policy (`cargo +1.98.1 xtask policy`):** `asset policy: 378 files ok`.

### D3D12 Debug Layer and `ID3D12InfoQueue` Availability

With `VICTORY_D3D12_WARP=1` and `VICTORY_D3D12_DEBUG=1` explicitly set on `--all-features`, `draw::tests::debug_layer_checks_descriptor_heap_integrity` emitted:
```text
VICTORY_UNAVAILABLE: enabled D3D12 Debug Layer and InfoQueue required
```
Consistent with `docs/m3b-independent-remediation.md`, the Windows Graphics Tools / D3D12 Debug Layer optional feature is not installed on this host, so `ID3D12InfoQueue` validation was **unavailable** and is explicitly reported as unavailable rather than as a pass.

---

## 5. Remaining Limitations

1. **D3D12 Debug Layer unavailable on this host:** End-to-end `ID3D12InfoQueue` validation of the M3C-1 descriptor fixtures requires a host with Windows Graphics Tools installed.
2. **WARP-only execution:** Per M3C-1 restrictions, no physical GPU workloads (such as 1M-capped NVIDIA heaps) were executed; capped-heap isolation was verified on WARP using thread-local `VIEW_LIMIT_HERE` / `RAW_VIEWS_HERE` overrides and `USER_VIEW_COUNT`.
3. **Out-of-scope M3A findings:** Descriptor reuse while GPU work remains in flight (Priority 2: P2-1, P2-2, P2-3), guest `RtvRecord`/`DsvRecord` invalidation (P3-2), cross-queue synchronization (Priority 4), subresource barriers (Priority 6), and null/view edge cases (Priorities 8–9) remain separate milestones.

---

## 6. Exact Commit Hashes (`antigravity/m3c1-descriptor-heap-integrity`)

1. `63b298b80fdb8fd727eadf3083399504af0bc1e8` — `gpu,shader: isolate guest bindless indices from dynamic host descriptor slots (P1-1)`
2. `3aa38eb4faa57deae0f1fefd7203a1d249922a9a` — `gpu: fail closed on oversized, exhausted, or fragmented dynamic descriptor tables (P1-2)`
3. `765cd0fb1040905ed1ef3c4e167f990ded261814` — `gpu: reject uninitialized host heaps and fallback substitution on bound-heap failure (P1-3)`
4. *(Documentation commit)* — `docs: add M3C-1 descriptor heap isolation and allocation integrity report`
