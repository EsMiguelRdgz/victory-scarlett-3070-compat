# Scarlett M3C-2A — Dynamic Descriptor Allocator Optimization

## 1. Executive Summary & Provenance

- **Repository:** `EsMiguelRdgz/victory-scarlett-3070-compat`
- **Approved Integration Base:** `c3840bf02f6a114692540e33218dc80996764c8b` (`integration/m2-validated-candidate`)
- **Worktree Branch:** `antigravity/m3c2-dynamic-allocator` (isolated worktree; primary `m1-compat` at `cb769ec` unmodified; branch not merged)
- **Commits on `antigravity/m3c2-dynamic-allocator`:**
  1. `45029d8` — `test(m3c2a): add dynamic allocator occupancy and concurrency benchmark`
  2. `702c305` — `feat(m3c2a): replace dynamic descriptor linear scan with coalescing range allocator and telemetry`
  3. `fcd709d` — `test(m3c2a): add reference-model, concurrency, telemetry, and WARP reuse tests`
  4. `2aff6fb` — `fix(m3c2a): update diagnostics slot_story to query DynamicRangeAllocator::is_allocated`
  5. Final report commit — `docs(m3c2a): publish dynamic descriptor allocator optimization report`
- **Scoped Publication Gate (`DescriptorGate`):** Untouched. All M3C-2S/M3C-2V striped writer-lane and `slot_write(index)` publication semantics remain intact.

### Headline Release-Mode WARP Results (`c3840bf0` Baseline vs M3C-2A)

- **99% Fragmented Occupancy (`B.1_frag_occ=99%`):** P95 reduced from **15.6 µs → 0.3 µs** (**52.0× faster**; target ≥ 10×); P99 from **15.7 µs → 0.4 µs** (**39.2× faster**).
- **99.9% Fragmented Occupancy (`B.1_frag_occ=99.9%`):** P95 reduced from **1,106.9 µs → 0.2 µs** (**5,534.5× faster**); P99 from **1,182.6 µs → 0.3 µs** (**3,942.0× faster**); recovery after release from **314.0 µs → 0.5 µs** (**628× faster**).
- **4 Concurrent Producers at 99.9% Occupancy (`B.2_conc_4t_occ=99.9%`):** P95 reduced from **1,101.6 µs → 5.1 µs** (**216.0× faster**); P99 from **1,260.3 µs → 23.2 µs** (**54.3× faster**; target ≥ 5×); Max from **66,213.8 µs → 55.1 µs** (**1,202× faster**).
- **8 Concurrent Producers at 99.9% Occupancy (`B.2_conc_8t_occ=99.9%`):** P99 reduced from **1,548.1 µs → 42.4 µs** (**36.5× faster**); Max from **154,104.7 µs → 204.4 µs** (**754× faster**).
- **Low/Moderate Occupancy (25%, 50%, 75%):** P95 remains **0.1–0.3 µs** (sub-microsecond, within 100 ns timer granularity — no material regression).
- **False Refusals / Overlaps / Premature Reclamation:** **Zero** across 24,000 randomized reference-model operations, 12,000 8-thread concurrent operations, and all release benchmarks.

---

## 2. Phase 1 — Architecture Evaluation & Selection

Four contiguous-range allocator architectures were evaluated against Victory Scarlett's dynamic descriptor pool (`HostHeap::dynamic` / `HostHeap::release`, up to `1,048,576` dynamic slots, arbitrary variable contiguous sizes `1..N`, multi-producer contention, and strict detachment-before-reuse):

| Architecture | Alloc (`n` contiguous) | Release + Coalesce | Refusal Check | Memory Footprint | Assessment |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **Coalescing Free-Range Trees (`BTreeMap` + `BTreeSet`)** | $O(\log F)$ exact best-fit | $O(\log F)$ neighbor merge + overlap subtraction | $O(1)$ (`by_size.last()`) | $O(F)$ (~64 B idle; ~40 KiB at 99% frag) | **Selected.** Exact best-fit, zero false refusals, $O(1)$ fast refusal and `largest_available()` telemetry, built on stdlib cache-friendly B-trees. |
| Augmented Interval Tree | $O(\log F)$ | $O(\log F)$ | $O(1)$ | $O(F)$ | Rejected: identical asymptotic complexity to dual `BTreeMap`/`BTreeSet` but requires custom balanced-tree pointer/rotation maintenance. |
| Hierarchical Bitmap | $O(\log D)$ for `n=1`; degrades to $O(D/64)$ for arbitrary `n` crossing word boundaries | $O(\log D + n/64)$ | $O(1)$ only for `n=1` | $\Theta(D/8)$ (~132 KiB fixed) | Rejected: cannot guarantee $O(\log D)$ exact best-fit or $O(1)$ refusal for variable contiguous sizes (`n = 4..64+`) spanning 64-bit word boundaries. |
| Segregated Free Lists (power-of-two size classes) | $O(1)$ amortized within class, or $O(F)$ intra-bucket scan | $O(1)$ without coalescing; requires boundary tags or address tree to coalesce | $O(\log C)$ approximate | $O(F)$ | Rejected: rounding to power-of-two classes introduces internal fragmentation, while exact non-power-of-two lookup degrades to intra-bucket linear scanning. |

---

## 3. Phase 2 — Production Implementation & Ownership Invariants

Implemented in [crates/victory-gpu/src/descriptor/host.rs](file:///D:/Victory%20Scarlett/Source/vs-m3c2-dynamic-allocator/crates/victory-gpu/src/descriptor/host.rs):

1. **`DynamicRangeAllocator`:**
   - Dual ordered indices over maximal, strictly disjoint, non-adjacent free ranges in `[0..capacity)`:
     - `by_start: BTreeMap<u32, u32>` (`start -> len`)
     - `by_size: BTreeSet<(u32, u32)>` (`(len, start)`)
   - `alloc(n)` performs an $O(1)$ fast-refusal check via `by_size.last()` (`max_len < n`), then an $O(\log F)$ exact best-fit lookup via `by_size.range((n, 0)..).next()`, splitting any remainder back into both indices.
   - `release_and_detach(at, end, on_allocated)` fast-paths valid un-overlapped releases with zero heap allocation (2 `BTreeMap` probes), and falls back to exact overlap subtraction against `by_start` for duplicate, partial, or out-of-bounds releases so free accounting can never be corrupted.
2. **Preserved M3C-2R Detachment-Before-Reuse & Reduced Per-Slot Release Overhead:**
   - Added `kept_occupied: Box<[AtomicU64]>` mirroring `kept[i].is_some()`, updated under `kept[i]`'s mutex with `Ordering::Release` in `HostHeap::keep`.
   - Inside `HostHeap::release`, while holding `self.allocator.lock()` and **before** `insert_free_range` makes slots visible to future `alloc()` calls, `on_allocated` checks `kept_occupied[word].load(Acquire) & bit != 0`: empty slots skip `self.kept[abs].lock()`, while occupied slots acquire `self.kept[abs].lock()`, detach the `ID3D12Resource`, and clear the bit with `Release`.
   - Detached resources are passed to `crate::host::retire_resource` **after** releasing `self.allocator.lock()`, preventing lock-order inversion.
3. **Preserved Heap Boundaries, Raw Twins, Stride Tables, and Closed-Recording Ownership:**
   - Dynamic indices remain strictly within `[self.count .. self.count + self.dynamic)`.
   - Raw-twin (`self.raw + index`) and `SLOT_STRIDES` addressing are unchanged.
   - Closed-recording `Arc` retention (`Detached` / `State::tables_done`) and `DescriptorGate` are unchanged.

---

## 4. Phase 3 — Deterministic & WARP Correctness Verification

Added four automated regression tests (all passing on WARP):

1. `descriptor::host::format_view_tests::dynamic_range_allocator_matches_reference_model_under_randomized_ops` ([host.rs](file:///D:/Victory%20Scarlett/Source/vs-m3c2-dynamic-allocator/crates/victory-gpu/src/descriptor/host.rs)):
   - 24,000 randomized operations across 3 fixed xorshift64 seeds (`0x5CA8_1E77_0000_0001..3`) and capacities `[64, 513, 2048]` verified against a ground-truth `Vec<bool>` oracle.
   - Exercises variable-size allocations, oversized/zero requests, fragmentation, coalescing, duplicate/partial/OOB releases, detachment callback exactness, zero false refusals, tree bijection invariants, and full recovery.
2. `descriptor::host::format_view_tests::dynamic_allocator_concurrent_stress_no_overlap_and_exact_recovery` ([host.rs](file:///D:/Victory%20Scarlett/Source/vs-m3c2-dynamic-allocator/crates/victory-gpu/src/descriptor/host.rs)):
   - 8 threads × 1,500 concurrent alloc/release cycles (`sizes = [1, 2, 4, 8, 16, 32]`) on a live WARP `HostHeap` with an atomic shadow ownership table asserting zero overlapping allocations and exact 100% coalesced recovery.
3. `descriptor::host::format_view_tests::dynamic_allocator_telemetry_and_closed_recording_retention` ([host.rs](file:///D:/Victory%20Scarlett/Source/vs-m3c2-dynamic-allocator/crates/victory-gpu/src/descriptor/host.rs)):
   - Verifies `DynamicTelemetry` (`peak_used`, `largest_available`, `free_ranges`, `fragmentation_bps`, `refusals`) and `ClosedRetentionTelemetry` across guest `Close()` and `Reset()`.
4. `perf_audit::dynamic_allocator_warp_shader_reads_new_value_after_valid_reuse` ([perf_audit.rs](file:///D:/Victory%20Scarlett/Source/vs-m3c2-dynamic-allocator/crates/victory-gpu/src/perf_audit.rs)):
   - Executes a real `cs_5_1` compute shader on WARP reading dynamic slot `slot_a` (`0xCAFE_0001`), retires and releases `slot_a` after confirmed GPU completion, verifies best-fit reallocation returns the exact same `slot_a`, writes `buf_b` (`0xBEEF_0002`), and verifies numerical WARP readback equals `0xBEEF_0002`.

---

## 5. Phase 4 — Release-Mode WARP A/B Benchmarks

All measurements executed in `--release --locked` mode with `VICTORY_D3D12_WARP=1`, `--test-threads=1`, warmup before measurement, 3 repetitions per point (median of 3 repetitions reported), and independent 120 s child-process watchdog.

### Raw JSONL Evidence Digests

| Artifact | Rows | SHA-256 |
| :--- | ---: | :--- |
| `baseline.jsonl` (`c3840bf0` + `45029d8`) | 69 | `972EB93A46798AAE895828E8CD32A1764885E02CA19109255D8E76651A20EA4E` |
| `optimized.jsonl` (`fcd709d` / M3C-2A) | 69 | `C52B6A2FFA067EF81D83880BC14A9B5A49C767A85398CC81E1B19BAA27DA3674` |
| `m3c2v_regression_check.jsonl` (M3C-2V A/C checks) | — | `5AF13C23B72249108C51A086749CDC565C5937BD9748C7EB884442718ED8C1BD` |

### B.1 — Fragmented Variable-Size Allocation & Recovery (25% – 99.9% Occupancy)

| Scenario | Base P95 (µs) | Opt P95 (µs) | P95 Speedup | Base P99 (µs) | Opt P99 (µs) | Base Max (µs) | Opt Max (µs) | Refusal % (Base → Opt) | Recovery µs (Base → Opt) |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `B.1_frag_occ=25%` | 0.1 | 0.3 | 0.3×* | 0.2 | 0.3 | 0.2 | 2.4 | 0.0% → 0.0% | 0.2 → 2.3 |
| `B.1_frag_occ=50%` | 0.1 | 0.2 | 0.5×* | 0.2 | 0.4 | 0.2 | 0.5 | 0.0% → 0.0% | 0.1 → 0.4 |
| `B.1_frag_occ=75%` | 0.1 | 0.2 | 0.5×* | 0.1 | 0.2 | 11.6 | 0.2 | 0.0% → 0.0% | 0.1 → 0.3 |
| `B.1_frag_occ=90%` | 0.1 | 0.2 | 0.5×* | 13.8 | 0.3 | 14.0 | 0.8 | 0.0% → 0.0% | 0.1 → 0.3 |
| `B.1_frag_occ=95%` | 0.2 | 0.3 | 0.7×* | 16.6 | 0.3 | 16.6 | 0.8 | 0.0% → 0.0% | 0.1 → 0.3 |
| **`B.1_frag_occ=99%`** | **15.6** | **0.3** | **52.0×** | **15.7** | **0.4** | **20.8** | **0.8** | 0.0% → 0.0% | 0.2 → 0.3 |
| **`B.1_frag_occ=99.9%`** | **1,106.9** | **0.2** | **5,534.5×** | **1,182.6** | **0.3** | **1,237.3** | **0.5** | 33.3% → 33.3%† | **314.0 → 0.5 (628×)** |

*\*Sub-microsecond readings (0.1–0.3 µs) are at Windows `Instant` timer quantization (~100 ns).*
*†At 99.9% fragmentation, the largest contiguous hole is 16 slots, so 2 of 6 sizes (`32, 64` in `[1, 4, 8, 16, 32, 64]`) are mathematically unsatisfiable (exact true refusal rate = 33.33%, zero false refusals).*

### B.2 — Concurrent Producers (1, 2, 4, 8 Threads × 75%, 95%, 99%, 99.9% Occupancy)

| Scenario | Base P95 (µs) | Opt P95 (µs) | P95 Speedup | Base P99 (µs) | Opt P99 (µs) | P99 Speedup | Base Max (µs) | Opt Max (µs) |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `B.2_conc_1t_occ=75%` | 0.1 | 0.1 | 1.0× | 0.1 | 0.2 | 0.5× | 0.1 | 0.2 |
| `B.2_conc_2t_occ=75%` | 1.0 | 0.9 | 1.1× | 1.5 | 1.4 | 1.1× | 9.8 | 1.4 |
| `B.2_conc_4t_occ=75%` | 3.5 | 3.5 | 1.0× | 8.9 | 20.4 | 0.4× | 31.9 | 29.8 |
| `B.2_conc_8t_occ=75%` | 9.1 | 21.4 | 0.4× | 34.3 | 44.3 | 0.8× | 64.7 | 129.8 |
| `B.2_conc_1t_occ=95%` | 0.1 | 0.2 | 0.5× | 0.1 | 0.2 | 0.5× | 14.6 | 0.2 |
| `B.2_conc_2t_occ=95%` | 0.9 | 1.0 | 0.9× | 18.9 | 1.5 | **12.6×** | 21.6 | 1.6 |
| `B.2_conc_4t_occ=95%` | 2.2 | 3.6 | 0.6× | 36.4 | 5.7 | **6.4×** | 111.7 | 20.2 |
| `B.2_conc_8t_occ=95%` | 7.2 | 19.1 | 0.4× | 74.6 | 41.9 | **1.8×** | 284.4 | 115.1 |
| `B.2_conc_1t_occ=99%` | 15.4 | 0.1 | **154.0×** | 15.6 | 0.2 | **78.0×** | 15.6 | 0.2 |
| `B.2_conc_2t_occ=99%` | 17.2 | 1.1 | **15.6×** | 18.3 | 1.5 | **12.2×** | 155.8 | 1.9 |
| `B.2_conc_4t_occ=99%` | 17.6 | 3.6 | **4.9×** | 20.7 | 13.9 | **1.5×** | 469.4 | 25.5 |
| `B.2_conc_8t_occ=99%` | 17.0 | 21.0 | 0.8× | 26.0 | 43.6 | 0.6× | 1,085.3 | 61.8 |
| **`B.2_conc_1t_occ=99.9%`** | **1,061.1** | **0.1** | **10,611.0×** | **1,074.0** | **0.2** | **5,370.0×** | **1,091.2** | **0.2** |
| **`B.2_conc_2t_occ=99.9%`** | **1,134.3** | **1.1** | **1,031.2×** | **1,238.5** | **1.5** | **825.7×** | **22,770.2** | **10.5** |
| **`B.2_conc_4t_occ=99.9%`** | **1,101.6** | **5.1** | **216.0×** | **1,260.3** | **23.2** | **54.3×** | **66,213.8** | **55.1** |
| **`B.2_conc_8t_occ=99.9%`** | **1,114.5** | **23.5** | **47.4×** | **1,548.1** | **42.4** | **36.5×** | **154,104.7** | **204.4** |

### M3C-2V Non-Regression Check (Release WARP)

- `perf_audit_a_publication_gate`: PASS (`A.2b_producer_write_1p_unrelated_heap` median `0.10 µs`, P99 `0.10–0.20 µs`; `4p` median `0.30 µs`).
- `perf_audit_a_shader_descriptor_reads`: PASS (`A.3_shader_dispatch_0p` median `51.9–52.5 µs`; `4p` median `61.5–65.9 µs`).
- `perf_audit_c_recording_lifetime`: PASS (`C.1_reset_64_closed_lists` median `1.80 µs`, P95 `2.40 µs`; `C.2_delayed_retirement_reclaim_100x` median `0.90 µs`, P95 `0.90 µs`).

---

## 6. Phase 5 — Bounded Retention Telemetry

Exposed with zero lock-contention or formatting overhead on the hot path:

- **`HostHeap::dynamic_telemetry() -> DynamicTelemetry`** ([host.rs](file:///D:/Victory%20Scarlett/Source/vs-m3c2-dynamic-allocator/crates/victory-gpu/src/descriptor/host.rs)): reports `capacity`, `used`, `free`, `peak_used`, `largest_available` ($O(1)$), `free_ranges` ($O(1)$), `fragmentation_bps`, and `refusals`.
- **`descriptor::host::closed_retention_telemetry() -> ClosedRetentionTelemetry`** ([host.rs](file:///D:/Victory%20Scarlett/Source/vs-m3c2-dynamic-allocator/crates/victory-gpu/src/descriptor/host.rs), wired via `list.rs::close` and `draw.rs::State::tables_done`/`Drop`): reports `retained_ranges`, `retained_slots`, `reclaim_count`, `reclaim_total_ns`, and `reclaim_max_ns`.

---

## 7. Full Workspace Validation & Unavailable Capabilities

| Check | Command | Result |
| :--- | :--- | :--- |
| Asset policy | `cargo +1.98.1 xtask policy` | **PASS** (`386 files ok`) |
| Default serial WARP workspace | `cargo +1.98.1 test --workspace --locked -- --test-threads=1 --nocapture` | **EXIT 0** (`1,109` parent-level passes incl. `47` `VICTORY_UNAVAILABLE` lines; `0` failed; `55` ignored) |
| `--all-features` serial WARP workspace | `cargo +1.98.1 test --workspace --all-features --locked -- --test-threads=1 --nocapture` | **EXIT 0** (`1,168` parent-level passes incl. `47` `VICTORY_UNAVAILABLE` lines; `0` failed; `56` ignored) |

### Explicit Disclosure of Unavailable Capabilities

Under `VICTORY_D3D12_WARP=1` with `--nocapture`, 47 `VICTORY_UNAVAILABLE` lines were emitted by tests requiring capabilities not present or not authorized in this WARP environment (never counted as executed passes):
- **36 lines:** SM 6.6 / RDNA / wave-size hardware GPU device unavailable (`VICTORY_D3D12_WARP=1`).
- **4 lines:** Physical GPU tests gated by `VICTORY_TEST_HARDWARE_GPU=1`.
- **4 lines:** Console / PC shader compiler unavailable.
- **2 lines:** D3D12 Debug Layer and InfoQueue unavailable on this host.
- **1 line:** RDNA card unavailable.
