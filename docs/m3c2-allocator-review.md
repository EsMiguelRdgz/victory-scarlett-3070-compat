# M3C-2AR — Independent review of the coalescing dynamic descriptor allocator

## Provenance

| Item | Commit |
| --- | --- |
| Approved integration (baseline) | `c3840bf02f6a114692540e33218dc80996764c8b` |
| Antigravity candidate source | `2aff6fbc4b9e1b68a20e9b21bd02dee80486832e` |
| Antigravity candidate report head (parent of this review) | `ae28810212c3f28aea78acbe5c1ce269009ec1d1` |
| Review branch | `claude/m3c2-allocator-review` (isolated worktree, not merged) |
| Reviewed source (fixes + tests + benchmark) | `597dde6d285453929775d83336f014e49b55a38d` |
| Report commit | the commit that adds this file (see `git log -1 -- docs/m3c2-allocator-review.md`) |

Scope: original synthetic fixtures and WARP only. No proprietary title was launched, no protected asset inspected, no launcher or OS setting changed, no physical-GPU test run. The playtest worktree (`ea02c0a`) and the integrated reference were not touched.

## Verdict

**Accept, with the documented trade-offs.** Merge this branch rather than the bare candidate, because it carries the telemetry emission and the latency correction.

- The candidate removes the full-ring cliff it was built for. At the occupancy where the M3C-2P audit set the target (largest hole below the requested size, about 20 % refusals), P99 improves at least 29× at every thread count, and maxima fall from one second to under 0.2 ms, reproducibly.
- At the M3C-2A harness's own "99 %" label, the 5× concurrent P99 target is **not** met: 1.2× at 4 threads, and a +20 µs regression at 8. Throughput and worst-case latency still improve 3–9× and 80–300× there.
- Below 50 % occupancy, single-threaded cost rises by about 30–60 ns per operation, and saturated multi-producer tails rise by 15–30 µs. These regressions are real and reproducible, small in absolute terms, and listed as follow-up work.
- Worst-case tree memory is about 22 MiB at 1 M slots.
- No ownership, concurrency or allocator-invariant defect was found that the candidate introduced. The stale-release limitation is pre-existing and explicitly not claimed as covered. The M3C-2V gate is untouched.

## Priority 1 — Resource ownership and concurrency

### P1-1. Can the occupied bitset skip a resource that is being installed concurrently? — **No defect for owned installs; ordering hardened**

`HostHeap::keep` updates `kept[i]` and its `kept_occupied` bit under `kept[i]`'s mutex. `HostHeap::release` reads the bit with `Acquire` under the allocator lock and takes `kept[i]`'s mutex only when it is set.

- **Owned install, later release (the production order).** A recording writes descriptors into the slots it allocated, then hands the recording on (guest `Reset`/destruction, or a `Detached` flight completing). Every hand-off goes through a mutex or an `Arc` drop, so the `keep` happens-before the `release`, and the release's load observes the bit. The bitset cannot skip an install that its owner completed before giving the range back.
- **Install racing the release of the same slot.** This is outside the ownership contract: the writer no longer owns the slot. The candidate set the bit *after* storing the resource. That left an instant in which the slot held a resource while its bit was clear, so the invariant "bit clear ⇒ slot empty" did not hold at every instant. The reachable outcomes are the same as before the bitset existed, though. A release that loses the race to the per-slot mutex returns the slot empty, and the writer stores into a free slot. The resource then stays until the next owner's `keep` retires it. Ignoring the already-free ranges does not change this.
- **Change.** `keep` now sets the bit before it stores a resource and clears it after it takes one. A set bit then covers every held resource at every instant, and a release that reads "clear" is ordered before the store. This matches the pre-bitset behaviour, where the release took the mutex first. The change costs nothing and is defence in depth, not a fix for a reachable failure. The bitset is still mutated only by atomic RMW, so neighbouring slots in one word cannot lose updates.
- **Change (lock hold).** `release` now scans the bitset one 64-bit word at a time. An empty word costs one load under the allocator lock instead of 64. `release_detaches_exactly_the_range_across_bitset_words` covers ranges that start and end mid-word, cross a word boundary, cover whole words, and contain never-written slots. It checks that the bit and the held resource agree for all 400 slots after every release.

### P1-2. Production recording ownership contract

| Path | Guarantee | Enforced by |
| --- | --- | --- |
| Allocation | A range is recorded exactly once, in the allocating recording's `State::dynamic`, at the point `HostHeap::dynamic` returns it (`draw.rs` table and root-view paths) | Code structure |
| Deferred operations | Batched copies (`VICTORY_LIST_BATCH`) are flushed under the destination heap's gate before the table is returned (M3C-2V). They hold resources on the list, not in `kept` | M3C-2V, unchanged |
| Repeated closed-list execution | The guest `List` and every `Detached` flight share one `Arc<Mutex<State>>`. `Detached::release_tables` gives ranges back only when `strong_count == 1` | Code. Two flights that complete together both see a count of at least 2, so neither releases, and the final `Arc` drop releases |
| Reset | Replaces the guest's `Arc`. An in-flight flight keeps the old `State`. A `State` with no flight is dropped and releases | Code |
| Release | `State::give_back_dynamic` (new; shared by `tables_done` and `Drop`) **drains** the list, so a second `tables_done` or a later `Drop` releases nothing | Code + `recording_state_releases_each_dynamic_range_exactly_once` |
| Detachment before reuse | `release` takes every held resource out of `kept` under the allocator lock, before `insert_free_range` exposes the range, and retires it after the lock is dropped | Code + reference model + WARP numerical fixtures |
| Resource retirement | `retire_resource` defers the drop until the submissions that could read it, plus the bury lag, have finished | Unchanged |
| Heap identity | `release_dynamic` resolves the monotonic heap ID, so a stale range cannot touch a recreated heap at the same address | Existing `stale_heap_id_cannot_release_recreated_heap_dynamic_slots` |

The following are caller guarantees that nothing enforces:

1. An internal caller passing integer `(first, n)` to `HostHeap::release` must own that range. There is no allocation token.
2. A recording must not write a descriptor into its slots after giving them back. Writes go through the gate, which protects GPU readers. It does not check allocation ownership.
3. Non-owner remakers such as `texture_views_remade` write slots chosen from `made` and `placed` under the gate and the per-slot mutexes. They are serialized against `release` by `kept[i]`'s mutex, but not by allocation ownership. This is unchanged from the baseline.
4. `tables_done` keeps the shortcut "a list the title runs a second time without a reset then reads slots others may have taken (logged once)". With the M3C-2 `strong_count` guard, production reaches `tables_done` only after the guest has given up the recording.

### P1-3. Stale duplicate releases after reallocation — **limitation confirmed; not a production defect**

The allocator stores free ranges only. It has no notion of who holds an allocated range. Ignoring sub-ranges that are already free protects against a duplicate release **only while the range is still free**. After the range is handed to a new owner, a stale `release` of the same `(first, n)` frees the new owner's slots and detaches its resources. `stale_release_after_reallocation_is_not_detected_by_the_allocator` pins this behaviour. The M3C-2A report's claim that duplicate and partial releases "can never corrupt accounting" holds for the free-range trees. It does **not** give allocation identity protection, and this review does not claim it does.

No production path produces such a release: each range has one owner, which drains it once (P1-2). No fix is applied, because adding generation tokens would mean redesigning the `(heap, first, n)` ownership record. If a second owner of raw ranges is ever added, return a token from `dynamic` and check it in `release`.

### P1-4. M3C-2V publication gate — **preserved**

The candidate diff and this review's diff do not touch `DescriptorGate`, `slot_write`, `begin_write` or their call sites. `dynamic_slots_use_heap_exposure_even_after_reallocation` and the M3C-2V suites pass. See the standardized results below.

## Priority 2 — Allocator invariants

| Invariant | Finding | Evidence |
| --- | --- | --- |
| Tree consistency | `by_start` and `by_size` are always updated in pairs. Every removal removes the exact `(len, start)` key | Reference model checks the bijection, `len > 0`, bounds and disjointness every 32 operations |
| Best fit | `by_size.range((n, 0)..).next()` returns the smallest length `>= n`, with ties broken by lowest start | Reference model checks for no false refusal against the oracle's largest run. The WARP fixture checks that a 1-slot hole is reused exactly |
| Coalescing | `insert_free_range` merges the left neighbour (ending at `start`) and the right neighbour (starting at `start + len`). Ranges stay maximal | Reference model asserts `prev_end < next_start` |
| Exact accounting | `free` grows only by the length actually inserted. The defensive path subtracts sub-ranges that are already free first | Reference model compares the sum of ranges with the oracle's free count |
| Invalid ranges | `n == 0` → none. `n > free` → none. `first < count` → ignored. `at >= dynamic` → ignored. `end` is clamped. Capacity 0 has empty trees | Reference model (out-of-bounds, oversize and zero), existing `oversized_and_fragmented_dynamic_tables_fail_closed` |
| Duplicate and partial release | Only sub-ranges that are really allocated are detached and inserted | Reference model. Identity limitation in P1-3 |
| Detachment before reuse | The callback runs before `insert_free_range` for each sub-range, under the allocator lock | Reference model asserts every callback slot was taken. `release_detaches_exactly_the_range_across_bitset_words`. WARP numerical fixtures |
| Concurrent ownership | One allocator mutex. No allocation can overlap a live one | `dynamic_allocator_concurrent_stress_no_overlap_and_exact_recovery` (8 threads, atomic shadow owner table) |
| Worst-case memory | See the Priority 3 memory table | Measured |

Minor inaccuracies in the M3C-2A report (no code change):

- The "O(1) refusal" is `BTreeSet::last()`, which walks the right spine in O(log F). It is still sub-microsecond in every measurement below.
- The "zero heap allocation" fast path avoids the subtraction `Vec`, but `BTreeMap` and `BTreeSet` inserts can allocate nodes under the allocator lock. The baseline allocated nothing on this path.

New WARP numerical fixture: `perf_audit::dynamic_allocator_warp_reads_after_repeated_reuse_and_delayed_retirement`. A `cs_5_1` dispatch reads a raw SRV through a dynamic descriptor table. Over eight rounds the same dynamic slot is released after the dispatch completes, reused (best fit returns the same hole), rewritten with a new buffer and read back numerically (`0x5EED_0000 | round`). The view slot is each buffer's only owner, so every release sends the old buffer into delayed retirement. A neighbour slot in the same 64-bit occupancy word is written once with `0xC0DE_0003`, and its buffer is also owned only by the slot. It reads back correctly before and after the eight rounds, and its resource and bit stay set throughout.

## Priority 3 — Benchmark correction

### Why the M3C-2A concurrent numbers could not settle the question

- `perf_audit_b_dynamic_allocator` times **100 allocations per thread**. At 4 threads the P99 is roughly the 4th-largest of 400 samples. At 8 threads it is roughly the 8th-largest of 800. One preemption moves it by tens of microseconds.
- Its `wall_start` precedes `std::thread::spawn` and both barriers, so `ops_per_sec` included thread creation and warmup.
- It timed allocation only. Each allocation was released immediately, untimed.
- Its "99%" label is **not** the workload the 5× target was written for. In the M3C-2P audit, "99% occupancy" had **20–33% refusals**: the largest hole was below 32 slots, and refused 32/64 requests rescanned the whole ring. In the M3C-2A pattern (blocks of 16, `i % 1000 < permille`), 99% leaves 160-slot holes with **zero refusals**. The baseline's cost there is a partial scan of about 15 µs, not the full-ring cliff. M3C-2A's "99.9%" (16-slot holes, about 20% refusals) is the condition the audit called 99%. Highlighting 99.9% was therefore defensible on substance. The report should have said so, and should have reported its own 99% rows as missing the 5× target.

### Corrected harness (`perf_alloc_review.rs`)

The same file compiles against the baseline and the candidate. It calls only `HostHeap::{dynamic, release, dynamic_free, dynamic_count}`, uses the same fragmentation pattern as M3C-2A, the same size mix `{1, 4, 8, 16, 32}` and the same 1,048,576-slot WARP heap.

- Each point has a **1 s time-bounded window** with **5 repetitions per process** and **2 independent processes per side**, run in the order candidate, baseline, candidate, baseline, for 10 repetitions per point. Each repetition uses a fresh heap.
- The throughput window starts when the main thread passes the start barrier, after every producer has finished 2,000 warmup operations. It ends at the last producer's final operation. Thread creation, warmup, fill and teardown are excluded.
- Each producer keeps a FIFO of four live allocations. Allocation and release latencies are recorded separately in a log-linear histogram (bucket error below 0.8 %, exact maximum).
- Occupancy is sampled about every millisecond during the window.
- The memory case (candidate only) builds the worst state: every other slot free, giving `capacity / 2` maximal free ranges. It reports the process private-bytes delta.

### Results

B = baseline `c3840bf`, C = candidate with this review's fixes (`597dde6`). Each cell is the median of 10 per-repetition statistics (2 processes × 5 reps, 1 s window each). Release-mode WARP, 16 logical CPUs, 1,048,576 dynamic slots. Occupancy is what was measured during the window.

#### Extended benchmark, all points

| Point | Reps | Alloc P95 µs B→C | Alloc P99 µs B→C (C per-rep range) | Alloc max µs B→C (median of reps) | Release P99 µs B→C | Ops/s B→C (median) | C/B ops | Refusal % B / C | Occupancy mean % (min–max) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1t @ 25% | 10/10 | 0.1 → 0.1 | 0.1 → 0.2 (0.2–0.2) | 41 → 42 | 0.2 → 0.2 | 10.88M → 7.06M | 0.65× | 0.0 / 0.0 | 25.18 (25.18–25.18) |
| 2t @ 25% | 10/10 | 0.3 → 0.6 | 0.4 → 0.9 (0.7–1.3) | 84 → 68 | 0.6 → 1.0 | 9.96M → 5.32M | 0.53× | 0.0 / 0.0 | 25.19 (25.18–25.19) |
| 4t @ 25% | 10/10 | 2.4 → 4.6 | 4.3 → 21.4 (19.2–25.1) | 97 → 155 | 4.1 → 20.9 | 5.03M → 3.04M | 0.60× | 0.0 / 0.0 | 25.20 (25.19–25.20) |
| 8t @ 25% | 10/10 | 8.8 → 40.1 | 17.2 → 45.1 (40.2–50.4) | 224 → 242 | 15.5 → 44.2 | 4.08M → 2.88M | 0.71× | 0.0 / 0.0 | 25.22 (25.20–25.22) |
| 1t @ 50% | 10/10 | 0.1 → 0.1 | 0.1 → 0.2 (0.2–0.2) | 43 → 41 | 0.2 → 0.2 | 10.27M → 7.06M | 0.69× | 0.0 / 0.0 | 50.36 (50.36–50.36) |
| 2t @ 50% | 10/10 | 0.2 → 0.8 | 0.3 → 1.0 (0.8–1.4) | 130 → 46 | 0.4 → 1.0 | 10.32M → 4.80M | 0.47× | 0.0 / 0.0 | 50.36 (50.36–50.37) |
| 4t @ 50% | 10/10 | 2.5 → 11.1 | 5.0 → 20.9 (18.6–24.1) | 172 → 123 | 4.4 → 20.6 | 4.70M → 3.09M | 0.66× | 0.0 / 0.0 | 50.38 (50.37–50.38) |
| 8t @ 50% | 10/10 | 9.1 → 38.8 | 20.9 → 43.3 (40.4–46.8) | 230 → 177 | 17.7 → 42.4 | 3.90M → 2.75M | 0.70× | 0.0 / 0.0 | 50.40 (50.38–50.40) |
| 1t @ 75% | 10/10 | 0.1 → 0.1 | 0.1 → 0.1 (0.1–0.1) | 47 → 38 | 0.2 → 0.2 | 9.23M → 8.83M | 0.96× | 0.0 / 0.0 | 75.21 (75.21–75.21) |
| 2t @ 75% | 10/10 | 0.3 → 0.5 | 0.4 → 0.7 (0.3–0.9) | 166 → 46 | 0.5 → 0.6 | 8.56M → 7.71M | 0.90× | 0.0 / 0.0 | 75.22 (75.21–75.22) |
| 4t @ 75% | 10/10 | 2.4 → 2.7 | 17.0 → 19.3 (17.3–22.3) | 151 → 108 | 5.4 → 18.7 | 4.47M → 4.32M | 0.97× | 0.0 / 0.0 | 75.22 (75.22–75.23) |
| 8t @ 75% | 10/10 | 9.4 → 16.7 | 37.6 → 42.9 (40.2–47.6) | 210 → 211 | 31.1 → 42.1 | 3.80M → 3.91M | 1.03× | 0.0 / 0.0 | 75.25 (75.23–75.25) |
| 1t @ 90% | 10/10 | 0.1 → 0.1 | 0.1 → 0.1 (0.1–0.2) | 73 → 37 | 0.2 → 0.2 | 6.89M → 8.85M | 1.28× | 0.0 / 0.0 | 90.09 (90.08–90.09) |
| 2t @ 90% | 10/10 | 0.2 → 0.4 | 19.6 → 0.6 (0.3–0.9) | 134 → 54 | 0.5 → 0.6 | 5.83M → 7.64M | 1.31× | 0.0 / 0.0 | 90.09 (90.09–90.09) |
| 4t @ 90% | 10/10 | 2.5 → 2.7 | 26.2 → 19.1 (17.4–21.0) | 197 → 118 | 25.9 → 18.7 | 3.78M → 4.18M | 1.11× | 0.0 / 0.0 | 90.10 (90.09–90.11) |
| 8t @ 90% | 10/10 | 11.7 → 37.4 | 54.9 → 44.0 (39.9–51.2) | 331 → 196 | 51.2 → 43.0 | 3.40M → 3.03M | 0.89× | 0.0 / 0.0 | 90.12 (90.11–90.13) |
| 1t @ 95% | 10/10 | 0.1 → 0.1 | 14.1 → 0.1 (0.1–0.2) | 72 → 44 | 0.2 → 0.2 | 4.95M → 8.74M | 1.76× | 0.0 / 0.0 | 95.05 (95.04–95.05) |
| 2t @ 95% | 10/10 | 0.3 → 0.3 | 20.5 → 0.4 (0.3–0.6) | 184 → 49 | 0.8 → 0.4 | 3.88M → 8.78M | 2.26× | 0.0 / 0.0 | 95.05 (95.05–95.05) |
| 4t @ 95% | 10/10 | 3.2 → 2.3 | 36.6 → 21.0 (20.4–22.4) | 215 → 103 | 34.3 → 20.5 | 2.98M → 3.79M | 1.27× | 0.0 / 0.0 | 95.06 (95.05–95.06) |
| 8t @ 95% | 10/10 | 20.0 → 36.5 | 86.5 → 43.8 (42.2–51.2) | 641 → 176 | 76.5 → 43.0 | 2.73M → 3.09M | 1.13× | 0.0 / 0.0 | 95.08 (95.07–95.09) |
| 1t @ 99% | 10/10 | 15.0 → 0.1 | 15.2 → 0.1 (0.1–0.2) | 65 → 52 | 0.2 → 0.2 | 1.37M → 8.72M | 6.35× | 0.0 / 0.0 | 99.01 (99.01–99.01) |
| 2t @ 99% | 10/10 | 21.0 → 0.3 | 23.9 → 0.4 (0.3–0.5) | 12823 → 59 | 0.3 → 0.4 | 0.99M → 8.88M | 8.94× | 0.0 / 0.0 | 99.02 (99.01–99.02) |
| 4t @ 99% | 10/10 | 21.2 → 2.3 | 25.3 → 21.0 (20.0–22.1) | 24996 → 127 | 0.3 → 20.5 | 0.98M → 3.78M | 3.88× | 0.0 / 0.0 | 99.03 (99.02–99.03) |
| 8t @ 99% | 10/10 | 21.2 → 34.3 | 25.5 → 45.6 (43.0–48.4) | 52856 → 167 | 0.3 → 44.8 | 0.95M → 3.10M | 3.27× | 0.0 / 0.0 | 99.05 (99.03–99.06) |
| 1t @ 99.9% | 10/10 | 1318.9 → 0.2 | 1404.9 → 0.3 (0.3–0.4) | 2026 → 42 | 0.4 → 0.3 | 0.01M → 6.68M | 937.58× | 20.0 / 20.0 | 99.90 (99.90–99.91) |
| 2t @ 99.9% | 10/10 | 1298.4 → 0.6 | 1376.3 → 0.8 (0.7–0.8) | 331635 → 55 | 0.4 → 0.8 | 0.01M → 5.64M | 784.85× | 20.0 / 20.0 | 99.91 (99.91–99.91) |
| 4t @ 99.9% | 10/10 | 1286.1 → 2.3 | 1364.0 → 3.8 (3.7–4.1) | 1001137 → 130 | 0.4 → 4.1 | 0.01M → 4.02M | 553.91× | 20.0 / 20.0 | 99.91 (99.91–99.92) |
| 8t @ 99.9% | 10/10 | 1286.1 → 13.7 | 1368.1 → 46.5 (45.1–48.4) | 1002074 → 185 | 0.4 → 46.2 | 0.01M → 3.21M | 446.28× | 20.0 / 20.0 | 99.92 (99.92–99.93) |

#### Per-repetition allocation P99 at the points the brief names

| Point | Baseline per-rep alloc P99 µs | Candidate per-rep alloc P99 µs |
| --- | --- | --- |
| R_4t_occ=99% | 25.9, 26.2, 25.6, 25.6, 26.1, 25.0, 24.7, 24.8, 23.8, 24.4 | 21.5, 21.0, 20.4, 20.0, 21.4, 21.9, 21.0, 20.0, 20.1, 22.1 |
| R_8t_occ=99% | 26.1, 27.3, 25.6, 26.2, 26.2, 25.5, 25.3, 25.5, 25.0, 25.5 | 43.0, 46.3, 45.1, 45.3, 45.8, 48.4, 45.3, 44.8, 45.8, 47.1 |
| R_8t_occ=75% | 36.6, 37.4, 38.4, 36.9, 36.1, 37.9, 37.6, 37.6, 40.2, 40.2 | 47.1, 47.6, 45.3, 43.3, 46.8, 40.2, 42.0, 41.0, 42.5, 40.7 |
| R_4t_occ=99.9% | 1368.1, 1990.7, 1351.7, 1351.7, 1318.9, 1359.9, 1425.4, 1368.1, 1384.4, 1359.9 | 3.8, 3.9, 3.8, 3.9, 3.7, 3.9, 3.8, 3.8, 4.1, 3.9 |
| R_8t_occ=99.9% | 1351.7, 1368.1, 1327.1, 1351.7, 1425.4, 2015.2, 1368.1, 1368.1, 1368.1, 1376.3 | 45.1, 48.4, 45.6, 45.1, 47.6, 47.6, 46.3, 46.6, 45.6, 47.6 |

#### Original M3C-2A harness, re-run 3 times per side in alternating processes (9 repetitions per point)

| Original B.2 point | Baseline P99 µs, 9 reps (min / median / max) | Candidate P99 µs, 9 reps (min / median / max) |
| --- | --- | --- |
| B.2_conc_4t_occ=99% | 19.5 / 21.6 / 23.9 | 4.4 / 5.8 / 19.3 |
| B.2_conc_8t_occ=99% | 20.7 / 25.5 / 150.1 | 37.5 / 41.5 / 48.0 |
| B.2_conc_8t_occ=75% | 18.0 / 25.4 / 45.4 | 35.5 / 38.7 / 54.2 |
| B.2_conc_4t_occ=99.9% | 1354.6 / 1421.9 / 1574.9 | 6.0 / 21.1 / 32.9 |
| B.2_conc_8t_occ=99.9% | 1348.1 / 1436.0 / 1546.4 | 37.3 / 44.1 / 51.8 |

| Original B.2 point | Baseline P95 µs (min / median / max) | Candidate P95 µs (min / median / max) |
| --- | --- | --- |
| B.2_conc_8t_occ=75% | 6.2 / 7.9 / 9.0 | 2.5 / 9.0 / 31.0 |
| B.2_conc_8t_occ=95% | 2.3 / 4.1 / 10.6 | 3.3 / 11.3 / 18.6 |
| B.2_conc_8t_occ=99% | 16.4 / 16.6 / 18.5 | 6.9 / 11.0 / 32.2 |

The candidate's report quoted 4-thread 99% P99 as 20.7 → 13.9 µs and 8-thread as 26.0 → 43.6 µs. With nine repetitions the same harness gives a candidate 4-thread P99 between 4.4 and 19.3 µs: a 100-sample tail has a spread that wide. The 8-thread regression reproduces (median 25.5 → 41.5 µs). So does the 8-thread 75% P95 increase, though it is mostly noise (baseline 6.2–9.0 µs, candidate 2.5–31.0 µs).

#### Worst-case free-range memory (candidate only; every other slot free)

| Capacity | Rep | Free ranges | Private delta | Bytes / free range | Occupancy bitset | Baseline `Vec<bool>` | 1-slot best-fit P99 µs | Refusal P99 µs |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 262,144 | 1 | 131,072 | 5.6 MiB | 44.8 | 32 KiB | 256 KiB | 0.10 | 0.10 |
| 262,144 | 2 | 131,072 | 5.0 MiB | 40.2 | 32 KiB | 256 KiB | 0.10 | 0.10 |
| 262,144 | 3 | 131,072 | 5.3 MiB | 42.2 | 32 KiB | 256 KiB | 0.10 | 0.10 |
| 1,048,576 | 1 | 524,288 | 21.7 MiB | 43.4 | 128 KiB | 1024 KiB | 0.10 | 0.10 |
| 1,048,576 | 2 | 524,288 | 22.4 MiB | 44.8 | 128 KiB | 1024 KiB | 0.10 | 0.10 |
| 1,048,576 | 3 | 524,288 | 22.4 MiB | 44.8 | 128 KiB | 1024 KiB | 0.10 | 0.10 |

Each maximal free range costs about 40–45 bytes: one `BTreeMap<u32, u32>` entry and one `BTreeSet<(u32, u32)>` entry, at B-tree node fill. The worst case is therefore about **22 MiB** for the largest production pool (1,048,576 slots, `DYNAMIC << 2`, uncapped hosts) and about **5.3 MiB** for the 262,144-slot pool (`DYNAMIC`, capped hosts), reached only while every other slot is free. The fixed per-slot cost falls from 1 byte (`Vec<bool>`) to 1 bit (`kept_occupied`). An unfragmented pool has one range. Even in the worst state, a 1-slot best fit and a refusal both have a P99 of 0.1 µs (timer resolution).

#### Raw evidence (`target/m3c2ar-bench`, not committed)

| File | Rows | SHA-256 |
| --- | ---: | --- |
| `ext-base-r1.jsonl` | 140 | `c940d26a6f6d73bddfa5bec83c16bb5aaf965d70e3b780f69c0f51d685c2c284` |
| `ext-base-r2.jsonl` | 140 | `b51bb96dc0c81b02fbff7d18914cd93abf931b5ac59fdccd7dfb211420b4a2f8` |
| `ext-cand-r1.jsonl` | 140 | `789b7ff1b51d60bbf1b7da600fff6bdd3686831ddbc74e54dce9ef6c9dfe2d61` |
| `ext-cand-r2.jsonl` | 140 | `57aae2b215309da4c5bfcbc30bd00f158304aba4f0d412da5a562d328a06c843` |
| `mem-cand.jsonl` | 6 | `bf682829e2cb63652174778a4446b4df8c0a0e25a208af5473da9262d21be23c` |
| `orig-base-1.jsonl` | 69 | `0d83e3d98d3d1acd67cb8230aee2d1b7b40a29d433660bd0b42413a2c46856a8` |
| `orig-base-2.jsonl` | 69 | `93d96829f6e0b6fad3cf639a1b0a2f57bc32030f6e64db5b5dc0334ab080b4ae` |
| `orig-base-3.jsonl` | 69 | `9cff458a47ed29332567d15fd861e5b20050becd18fd7bcdbbe3338680c18bdf` |
| `orig-cand-1.jsonl` | 69 | `02811ab923e3f47433914663bc6d2c5945b6c07a6d287e1d6816495f644a6f94` |
| `orig-cand-2.jsonl` | 69 | `60f01716673211e4113408d58db61ce6a74857afee395cf12c38d45c60eba38d` |
| `orig-cand-3.jsonl` | 69 | `1fc4d1fd11a8eeca6579cb998acc5beefa489e64ed13cd864361e577de6c3e9c` |


### Interpretation

- **Severe fragmentation** (largest hole 16 slots, 20 % true refusals, the condition the M3C-2P target addressed). Every repetition reproduces the improvement. Allocation P99 at 1/2/4/8 threads goes from 1,364–1,405 µs to 0.3 / 0.8 / 3.8 / 46.5 µs, at least 29×. The median of per-repetition maxima falls from 1.0 s to 185 µs. Throughput rises 446–938×. Refusal rates are identical, and every refusal is a true one.
- **"99 %" in the M3C-2A pattern** (160-slot holes, no refusals). Throughput is 3.3–8.9× higher, and the median maximum falls from 13–53 ms to 59–167 µs. The P99 target of 5× is **not** met here: 4 threads go 25.3 → 21.0 µs (1.2×), and 8 threads **regress 25.5 → 45.6 µs** in all 10 repetitions. The baseline's P99 there is low because each of its allocations scans for about 15 µs, which throttles how often producers meet on the lock. The candidate's 8-thread P99 is the same about 43–47 µs that it shows at every occupancy.
- **That 20 µs / 45 µs tail is a contention floor, not an occupancy effect.** Single-thread P99 is 0.1–0.3 µs at every occupancy. With 4 and 8 producers saturating one `std::sync::Mutex` (an SRW lock), the tail is set by waiters that park in the kernel and wake again. The candidate holds the lock longer per operation (up to four B-tree updates and possible node allocation, against a short `Vec<bool>` scan), so more waiters park.
- **Low occupancy (25–50 %) is the candidate's real cost.**
  - Single-thread throughput falls from 10.3–10.9 M to 7.1 M operations/s. That is about 30 ns more per allocation and 60 ns more per release (mean 0.05 → 0.08 µs and 0.08 → 0.14 µs).
  - Under 4–8 saturating producers, P95 rises from 2.4–9.1 µs to 4.6–40.1 µs, P99 from 4.3–20.9 µs to 20.9–45.1 µs, and throughput falls to 0.47–0.71×.
  - In absolute terms, a frame of 12,500 tables costs about 1 ms more allocator CPU in total across all recording threads, uncontended.
  - The saturated figures overstate production, whose recording threads do other work between tables.
- **Moderate occupancy (75–95 %) is roughly at parity or better.** At 75 % throughput is 0.90–1.03×, and P99 is 0.4 → 0.7, 17.0 → 19.3 and 37.6 → 42.9 µs at 2, 4 and 8 threads. At 8 threads P95 is 9.4 → 16.7 µs. From 90 % the candidate wins on throughput and P99 at most thread counts.
- **Memory:** a worst case of 40–45 bytes per free range, about 22 MiB at 1,048,576 slots, against a fixed 1 MiB before. It falls back to O(1) as the pool coalesces.

Possible follow-up, not done here, per the brief's instruction not to optimize toward a ratio:
- Update `by_start` in place when coalescing with the left neighbour.
- Allocate from the end of the chosen range, so the `by_start` key survives a split. This would change slot placement and the baseline's address-based tests.
- Give each recording thread a small cache of ranges, to cut lock hold or lock traffic at low occupancy.

## Priority 4 — Diagnostic telemetry

| Finding | Decision |
| --- | --- |
| T1. `dynamic_telemetry()` and `closed_retention_telemetry()` were `#[allow(dead_code)]` and never emitted | **Fixed.** `descriptor::host::dynamic_report_line()` adds one line to the existing 5-second status report in `host.rs`. It only tries the heap registry (`with_view_heap`, never waits), takes the allocator lock once to read three O(1) tree facts, and runs nothing on the allocation or release path |
| T2. "Reclamation latency" was the duration of the release calls, not the time a closed recording held its slots | **Fixed.** `State::closed_retained` now records the `Close` instant. `give_back_dynamic` reports close→release latency (`latency_count/total/max`) separately from the release cost (`reclaim_*`) |
| T3. Retention accounting across `Close`, a second `Close`, `Reset`, `tables_done`, `Drop`, and never-closed recordings | **Verified.** One shared `give_back_dynamic` replaces two duplicated blocks. A second `Close` adds nothing. Never-closed recordings add no latency sample. `closed_retention_latency_is_measured_from_close` covers this, and the existing guest `Close` → `Reset` vtable test still passes |
| T4. Both telemetry tests compare process-global counters exactly | **Nit, unchanged.** Correct under the serial wrappers (`--test-threads=1`). Under parallel libtest another test closing a list could perturb them |
| T5. `peak_used` is a high-water mark since the heap was created and is never reset | Documented in the report line ("peak") |

Example of the line, built by `format_dynamic_report` and asserted in the test:

```
dynamic descriptor slots: 0 of 1048576 slots taken (0.0 %), peak 16 (0.0 %); largest free run 1048576, 1 free runs, fragmentation 0.0 %; 0 tables refused since the start; closed lists hold 0 slots in 0 ranges; since the start 1 closed lists given back 20.xx ms after Close on average (longest 20.x ms), 2 give-backs took 0.00x ms each (longest 0.00x ms)
```

## Priority 5 — Standardized validation

The validated source is `597dde6d285453929775d83336f014e49b55a38d`, run with Rust 1.98.1 and WARP through the serial wrappers (`--test-threads=1`, inherited `VICTORY_*` and `RUST_TEST_*` cleared). Counts come from each run's `report.json`, which libtest's results populate per test. A test that printed `VICTORY_UNAVAILABLE` is counted as unavailable rather than passed; no capability-marker line counts are subtracted from anything. *Unique* is the number of distinct `binary::test` names.

| Suite | Unique | Entered | Executed | Passed | Failed | Ignored | Unavailable | Cargo exit / complete | Local report under `target/m1b-reports` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- | --- |
| Default (`tools/test-synthetic.ps1 -TargetDir target/m3c2ar`) | 1,171 | 1,114 | 1,082 | 1,082 | 0 | 57 | 32 | 0 / true | `ee4bfc1e-8246-4e15-bda4-a93f548516e2` |
| All features (`-Diagnostics`) | 1,231 | 1,173 | 1,141 | 1,141 | 0 | 58 | 32 | 0 / true | `20dcb7dd-f0f0-4fd6-97ef-29de8d030c2c` |

Against the M3C-2V roster (1,073 and 1,132 executed, 54 and 55 ignored), the default and all-feature suites each gained 9 executed tests:
- the 4 added by the candidate;
- the 5 added here: four in `descriptor::host::format_view_tests` and one WARP numerical test in `perf_audit`.

Each suite also gained 3 ignored tests: the candidate's `perf_audit_b_dynamic_allocator` and this review's two `perf_alloc_review` benchmarks, which are run explicitly in release mode.

The 32 unavailable cases are the same in both suites:
- 20 SM 6.6 hardware-device cases;
- 4 physical-GPU cases (3 needing an authorized physical GPU, 1 needing `VICTORY_TEST_HARDWARE_GPU=1`);
- 4 console or PC compiler cases;
- 2 Debug Layer / InfoQueue cases;
- 1 wave-size / row-width case;
- 1 RDNA-card case.

Physical-GPU execution was out of scope.

| Check | Result |
| --- | --- |
| `cargo +1.98.1 run --locked -p xtask -- policy` (whole tree) | `asset policy: 389 files ok` |
| `xtask policy --staged` (this report) | `asset policy: 1 files ok` |
| Pre-commit policy hook on each review commit | ok (3, 1 and 2 files) |
| `git diff --check ae28810..HEAD` and `--cached` | clean |
| Release benchmarks (11 child processes) | all exited 0, with no watchdog timeout and no failed `dynamic_free() == cap` recovery assertion |

## Reproduction

```powershell
git worktree add -b claude/m3c2-allocator-review ..\vs-m3c2-allocator-review ae28810212c3f28aea78acbe5c1ce269009ec1d1   # then check out this branch
git worktree add --detach ..\vs-m3c2ar-baseline c3840bf02f6a114692540e33218dc80996764c8b
# In the baseline worktree: cherry-pick -n 45029d8 (the M3C-2A harness), copy
# crates/victory-gpu/src/perf_alloc_review.rs without the M3C2AR-CANDIDATE-ONLY section,
# and add `#[cfg(all(windows, test))] mod perf_alloc_review;` after `mod perf_audit;` in lib.rs.
$env:VICTORY_D3D12_WARP = '1'
$env:VICTORY_BENCH_JSONL = "$PWD\target\m3c2ar-bench\ext.jsonl"
cargo +1.98.1 test --release --locked -p victory-gpu --lib --target-dir target/m3c2ar-rel perf_alloc_review -- --ignored --nocapture --test-threads=1
cargo +1.98.1 test --release --locked -p victory-gpu --lib --target-dir target/m3c2ar-rel perf_audit::perf_audit_b_dynamic_allocator -- --exact --ignored --nocapture --test-threads=1
pwsh -NoProfile -File tools/test-synthetic.ps1 -TargetDir target/m3c2ar
pwsh -NoProfile -File tools/test-synthetic.ps1 -Diagnostics -TargetDir target/m3c2ar
cargo +1.98.1 run --locked -p xtask --target-dir target/m3c2ar -- policy
git diff --check ae28810..HEAD
```
