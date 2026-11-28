# Scarlett M3C-2P — Descriptor Synchronization and Performance Audit

- **Repository:** `EsMiguelRdgz/victory-scarlett-3070-compat`
- **Frozen integration baseline (M3C-1R):** `ea02c0aabb28372fed139049ad82c7bef12f5182`
- **Codex remediated source (M3C-2R):** `bb928a6e8d1bd012358844be7341db986d6166ab`
- **Codex remediation report head:** `18a3de80cf059e307e05c364727e3e9083372fa3`
- **Audit branch:** `antigravity/m3c2-performance-audit` (based on `18a3de80cf059e307e05c364727e3e9083372fa3`)
- **Scope:** Investigation milestone only — no production algorithms were modified.
- **Methodology:** Identical original synthetic WARP workloads (`crates/victory-gpu/src/perf_audit.rs`) compiled with Rust `1.98.1` (`--release --locked`), `VICTORY_D3D12_WARP=1`, `--test-threads=1`, with warmup iterations and full latency distributions (median, P95, P99, max, mean). No physical GPU workloads were executed.

---

## Executive Summary

1. **Investigation A (Descriptor Publication Gate — Critical Performance & Liveness Regression in M3C-2R):**
   - `DESCRIPTOR_ACCESS` (`crates/victory-gpu/src/host.rs:1367-1417`) introduces a **single process-wide gate** that serializes all descriptor writes across all heaps (including unrelated heaps and fresh, unreferenced dynamic slots) against every direct-queue GPU submission.
   - Under **1–2 concurrent producer threads** writing fresh dynamic slots on an **unrelated heap**, M3C-2R collapses producer throughput by **182×–190×** (`10.46M → 57.4K writes/s` at 1 thread; `12.94M → 67.9K writes/s` at 2 threads) and inflates producer P99 latency by **2,920×–13,124×** (`0.10 µs → 1,312.40 µs`).
   - Under **4 concurrent producer threads**, M3C-2R reproduces **severe submission starvation** on live WARP submissions: a `1.49 ms` baseline submission balloons to **`42.93 ms` median, `111.02 ms` P95, and `202.61 ms` max** (up to `380.67 ms` max across runs — **28.8×–91.8× slower**), because `send_with_descriptors` has no fairness/admission-stop flag and no timeout contract.
   - Source inspection also confirmed a **lock-ordering inversion** (`self.made.lock(index)` vs `DESCRIPTOR_ACCESS`), **nested `descriptor_write()` re-entry** (which would self-deadlock if a naive `sender_waiting` flag were added), **holding `DESCRIPTOR_ACCESS` across `WaitForSingleObject(60_000)`**, and **unconditional `fence_point` publication before `Signal()`**.
2. **Investigation B (Dynamic Descriptor Allocator — Severe Pre-Existing Cliff at ≥99% Occupancy):**
   - `HostHeap::dynamic` (`crates/victory-gpu/src/descriptor/host.rs:1831-1885`) uses a single mutex (`self.next`) guarding a linear $O(D)$ scan over `Vec<bool>` (capacity `1,048,576` slots on uncapped WARP heaps).
   - At 25%–95% occupancy with available holes, release-mode latency remains low (`0.06–1.90 µs` P95). At **99% fragmented occupancy** (`33.3%` refusal rate), every interleaved `HostHeap::release` resets `too_long = u32::MAX` (`descriptor/host.rs:2953`), forcing each refused `n=32`/`n=64` request to rescan all `1,048,576` slots: **P95 spikes 11,588× to `1,158.80 µs`** single-threaded, and **P99 reaches `7,077.40 µs` (max `21,725.30 µs`)** across 4 concurrent producers.
   - This is pre-existing in M3C-1R (M3C-1R showed `1,115.20 µs` P95 / `34,428.00 µs` 4-thread max), though M3C-2R's per-slot `kept` mutex clearing in `HostHeap::release` adds ~`0.30 µs` to steady-state `n=64` release/reacquire pairs (`0.10 µs → 0.40 µs`).
3. **Investigation C (Recording Lifetime — Bounded Per-Op Overhead, Amplifies Occupancy Pressure):**
   - M3C-2R's `Arc`-shared `HostList`/`State`/`uploads` correctly retains `4,096` dynamic slots across repeated un-reset submissions of 64 closed lists (`+10.5 MiB` private commit, `+5.6 MiB` working set) where M3C-1R illegally freed them on submission #1 (`0` retained).
   - Reset (`1.70 µs` median) and delayed-retirement reclamation (`0.90 µs` median) overhead is small, and peak overlap across 100 delayed-retirement cycles stays bounded at `2×` (`128` slots, `0` leaked). However, workloads keeping large pools of closed command lists alive simultaneously push dynamic heap occupancy toward the Investigation B cliff.

---

## Investigation A — Descriptor Publication Gate

### Confirmed Defects (with Exact File and Line References)

| ID | Severity | Location | Confirmed Defect |
| --- | --- | --- | --- |
| **A1** | **Critical** | `crates/victory-gpu/src/host.rs:1371-1399` | **Global serialization across unrelated heaps & mutex held during GPU wait:** `DESCRIPTOR_ACCESS` is a single process-wide `(Mutex<DescriptorAccess>, Condvar)`. When `state.fence_point != 0`, `descriptor_write()` holds `DESCRIPTOR_ACCESS.0.lock()` across `CreateEventW`, `SetEventOnCompletion`, `WaitForSingleObject(event, 60_000)`, and `CloseHandle`, blocking every other CPU producer on every heap (and every submitter) for the full GPU execution duration and creating/destroying a Win32 kernel event per wait. |
| **A2** | **Critical** | `crates/victory-gpu/src/descriptor/host.rs:2963, 2999, 3098, 3168, 3199, 3212, 3246, 3293, 6289` | **Fresh dynamic descriptors stall on prior GPU work:** `make_at`, `make_listed_in`, `make_null`, `raw_at`, `null_raw_at`, `raw_uav_at`, `null_raw_uav_at`, `constant_at`, and `flush_copies` unconditionally call `descriptor_write()`. Freshly allocated dynamic slots (`HostHeap::dynamic`) are exclusively owned by the recording list and cannot be read by any prior GPU flight. Gating them on `fence_point` collapses asynchronous `execute_late` CPU/GPU pipelining into synchronous GPU stalls. Additionally, `make_listed_in` (`2999`) acquires `descriptor_write()` even when `batch.now == false` (queued to `batch.copies`), and `flush_copies` (`6289`) acquires it a second time. |
| **A3** | **Critical** | `crates/victory-gpu/src/host.rs:1375-1417` | **Submission starvation under sustained concurrent production:** `send_with_descriptors` sleeps in `wait_while(state, |s| s.producers != 0)` with no `sender_waiting` flag. New producers entering `descriptor_write()` see `fence_point == 0` and freely increment `producers`, starving `send_with_descriptors` indefinitely while the submitter holds `Host::submitted.lock()` (stalling `settle`, `present`, and fence progress). |
| **A4** | **High** | `crates/victory-gpu/src/host.rs:1412-1417, 6386-6401, 6448-6455` | **Unbounded producer-drain wait & premature `fence_point` publication:** `send_with_descriptors` has no timeout or bounded failure contract on `wait_while(|s| s.producers != 0)` (unlike `descriptor_write()`'s 60 s deadline). Moreover, `state.fence_point = point` (`1415`) is stored *before* `send()` executes `self.queue.Signal(&self.fence, *submitted)`. If `Signal` fails, `fence_point` remains poisoned with an unsignalled value. |
| **A5** | **Medium** | `crates/victory-gpu/src/descriptor/host.rs:2346-2365, 2404-2430, 2562-2589, 2688, 3098, 3482-3496` | **Lock-ordering inversion & nested writer admission:** `mirror` (`3482` → `3483` → `3496` → `3098`), `publish_uploaded_slot` (`2562` → `2567` → `2589` → `2688`), and `show_later` (`2404` → `2407` → `unmake_stale` → `2688`) acquire `DescriptorWrite`, then `self.made.lock(index)`, then re-enter `descriptor_write()`. Conversely, `texture_slot_gone` (`2346` → `2365` → `2688`) acquires `self.made.lock(index)` *first* and then calls `descriptor_write()`, sleeping up to 60 s on the GPU fence while holding a slot lock. Crucially, nested re-entry means any naive `sender_waiting` fairness flag in `descriptor_write()` will **self-deadlock**. |
| **A6** | **Medium** | `crates/victory-gpu/src/host.rs:6448-6465` | **Redundant fence check after synchronous completion:** Synchronous `Host::submit(..., late = false)` sets `state.fence_point = *submitted` in `send_with_descriptors`, immediately confirms completion via `wait_fence_on(*submitted, ...)`, and never clears `state.fence_point`. The next producer still takes the slow path under `DESCRIPTOR_ACCESS.0` to query `fence.GetCompletedValue()`. |
| **A7** | **Low** | `crates/victory-gpu/src/host.rs:4999, 5357, 5370, 5665`; `book.rs:295`, `compose.rs:164` | **Publication path audit:** `host.rs:4999/5357/5370/5665` only issue `CopyBufferRegion` (no shader-visible descriptor reads), and `book.rs`/`compose.rs`/`host.rs:1943` write to private internal heaps — safe for guest descriptor correctness, though `HostHeap::put`/`clear_twin`/`twin_made` lack debug assertions verifying writer admission. |

### A/B Benchmark Results — Investigation A (`--release`, WARP, 4 MiB `CopyBufferRegion` GPU submissions)

| Workload | Metric | M3C-1R (`ea02c0aa`) | M3C-2R (`18a3de80`) | Delta (M3C-2R vs M3C-1R) |
| --- | --- | ---: | ---: | ---: |
| **A.1** Uncontended `null_raw_at` (5,000 ops) | Median / P95 / P99 / Max | `0.10 / 0.10 / 0.10 / 0.50 µs` | `0.10 / 0.10 / 0.10 / 0.40 µs` | Parity |
| **A.2a** Sync submit, 0 producers (30 ops) | Median / P95 / P99 / Max | `1,400.5 / 1,572.9 / 1,671.7 / 1,688.1 µs` | `1,267.2 / 1,781.1 / 1,796.3 / 2,073.9 µs` | Parity |
| **A.2b (1p)** Unrelated-heap producer | Median / P95 / P99 / Max | `0.10 / 0.10 / 0.10 / 3.40 µs` | `0.10 / 0.20 / 1,312.40 / 1,683.60 µs` | **13,124× P99** |
| **A.2b (1p)** Unrelated-heap throughput | Writes / sec | `10,456,832 /s` | `57,371 /s` | **182× slower** |
| **A.2b (2p)** Unrelated-heap producer | Median / P95 / P99 / Max | `0.10 / 0.30 / 0.50 / 19.30 µs` | `0.20 / 0.50 / 1,460.20 / 2,880.10 µs` | **2,920× P99** |
| **A.2b (2p)** Unrelated-heap throughput | Writes / sec | `12,939,554 /s` | `67,930 /s` | **190× slower** |
| **A.2b (4p)** **GPU submit latency** | **Median / P95 / P99 / Max** | `1,493.0 / 2,001.9 / 2,038.2 / 2,206.4 µs` | **`42,930.5 / 111,017.1 / 114,641.2 / 202,611.7 µs`** | **28.8× median, 91.8× max** |
| **A.2b (4p)** Wall time for 25 submits | Seconds | `0.037 s` | **`1.310 s`** | **35.4× slower** |

---

## Investigation B — Dynamic Descriptor Allocator

### Confirmed Defect (`crates/victory-gpu/src/descriptor/host.rs:1831-1885, 2920-2958`)

- **B1 (High Severity — Pre-existing, amplified under high retention):** `HostHeap::dynamic(n)` acquires `self.next.lock()` and performs a byte-by-byte linear scan over `Vec<bool>` (up to `1,048,576` entries on uncapped heaps; `262,144` on capped heaps). `self.too_long` caches the smallest refused run length, but `HostHeap::release` (`2953`) unconditionally resets `self.too_long.store(u32::MAX, Relaxed)` on *every* release regardless of how small the freed range is. Under ≥99% fragmented occupancy with interleaved small releases, every larger request (`n = 32, 64`) rescans the entire `1,048,576`-slot ring under the mutex before refusing.
- This directly explains Codex's debug-build observation (`272.9 µs` for 1,000 pairs with free capacity vs `17.32 s` under near-full occupancy): in release builds a single full-ring scan costs ~`1.16 ms`; in unoptimized debug builds with `Iterator::chain` and bounds checks, 1,000 full-ring scans cost ~`17 s`.

### A/B Benchmark Results — Investigation B (`--release`, WARP, `dynamic_capacity = 1,048,576`)

#### B.1 Contiguous & Wrap-Around Release/Reacquire Pairs

| Occupancy | B.1 Tail-Free `n=8` Median / Max (M3C-1R vs M3C-2R) | B.1b Wrap `n=64` Median / Max (M3C-1R vs M3C-2R) |
| --- | --- | --- |
| **25%** | `0.00 / 0.20 µs` vs `0.10 / 0.40 µs` | `0.10 / 0.20 µs` vs `0.40 / 0.50 µs` |
| **50%** | `0.10 / 0.20 µs` vs `0.10 / 0.30 µs` | `0.10 / 0.20 µs` vs `0.40 / 0.50 µs` |
| **75%** | `0.00 / 0.10 µs` vs `0.10 / 0.30 µs` | `0.10 / 0.20 µs` vs `0.50 / 0.90 µs` |
| **90%** | `0.10 / 0.10 µs` vs `0.10 / 0.10 µs` | `0.10 / 0.20 µs` vs `0.40 / 0.60 µs` |
| **95%** | `0.00 / 0.10 µs` vs `0.10 / 0.20 µs` | `0.10 / 0.20 µs` vs `0.40 / 0.60 µs` |
| **99%** | `0.00 / 0.10 µs` vs `0.10 / 0.10 µs` | `0.10 / 970.80 µs` vs `0.40 / 1,218.90 µs` |

#### B.2 Fragmented Heap, Variable-Sized `n ∈ {1, 4, 8, 16, 32, 64}` (300 ops, interleaved release every 3rd op)

| Occupancy | Refusal Rate | M3C-1R Median / P95 / P99 / Max (Recovery `n=64`) | M3C-2R Median / P95 / P99 / Max (Recovery `n=64`) |
| --- | ---: | --- | --- |
| **25%** | `0.0%` | `0.10 / 0.10 / 0.60 / 0.60 µs` (`0.20 µs`) | `0.10 / 0.10 / 0.50 / 0.60 µs` (`0.20 µs`) |
| **50%** | `0.0%` | `0.10 / 0.10 / 1.00 / 5.30 µs` (`0.20 µs`) | `0.00 / 0.10 / 1.00 / 1.10 µs` (`0.10 µs`) |
| **75%** | `0.0%` | `0.10 / 1.30 / 1.30 / 1.40 µs` (`0.10 µs`) | `0.10 / 1.40 / 1.50 / 1.50 µs` (`0.40 µs`) |
| **90%** | `0.0%` | `0.10 / 1.50 / 1.50 / 1.60 µs` (`0.10 µs`) | `0.10 / 1.80 / 1.90 / 1.90 µs` (`0.20 µs`) |
| **95%** | `0.0%` | `0.10 / 1.60 / 1.60 / 1.60 µs` (`1.60 µs`) | `0.10 / 1.90 / 2.00 / 2.80 µs` (`1.90 µs`) |
| **99%** | **`33.3%`** | `1.50 / 1,115.20 / 1,629.80 / 4,107.00 µs` (`1,744.70 µs`) | **`0.10 / 1,158.80 / 1,176.20 / 1,237.60 µs`** (`938.30 µs`) |

#### B.3 Concurrent Producers (4 Threads × 150 ops, `n ∈ {1, 4, 8, 16, 32}`)

| Occupancy | Refusal Rate | M3C-1R Median / P95 / P99 / Max | M3C-2R Median / P95 / P99 / Max |
| --- | ---: | --- | --- |
| **75%** | `0.0%` | `0.20 / 3.20 / 6.10 / 12.50 µs` | `0.20 / 4.00 / 8.90 / 19.40 µs` |
| **90%** | `0.0%` | `0.10 / 3.60 / 12.10 / 42.90 µs` | `0.10 / 4.00 / 15.50 / 26.40 µs` |
| **95%** | `0.0%` | `0.10 / 5.40 / 14.20 / 29.90 µs` | `0.10 / 8.10 / 28.70 / 66.30 µs` |
| **99%** | **`20.0%`** | `1.50 / 1,063.40 / 1,311.10 / 34,428.00 µs` | **`1.80 / 1,248.70 / 7,077.40 / 21,725.30 µs`** |

---

## Investigation C — Recording Lifetime

### A/B Benchmark Results — Investigation C (`--release`, WARP)

| Workload | Metric | M3C-1R (`ea02c0aa`) | M3C-2R (`18a3de80`) | Notes |
| --- | --- | ---: | ---: | --- |
| **C.1** 64 closed lists × 64 slots + 64 KiB upload | Retained slots after record | `4,096` | `4,096` | Parity |
| **C.1** After submit #1 & #2 (un-reset) | Retained slots | `0` *(bug: premature free)* | **`4,096`** *(correct)* | Required for legal D3D12 replay |
| **C.1** Memory delta (64 closed lists) | Private commit / Working set | `+10,664 / +5,616 KiB` | `+10,468 / +5,576 KiB` | Parity |
| **C.1** `Reset()` 64 closed lists | Median / P95 / P99 / Max | `1.00 / 1.30 / 1.60 / 14.60 µs` | `1.70 / 2.50 / 8.20 / 36.60 µs` | `+0.70 µs` median (`Arc` + slot release) |
| **C.1** After `Reset()` all 64 lists | Retained slots | `0` | `0` | Full reclamation |
| **C.2** 100 delayed-retirement cycles | Peak / Final retained slots | `128 / 0` | `128 / 0` | Bounded 2× overlap, zero leaks |
| **C.2** `Reset()` while in flight (100×) | Median / P95 / P99 / Max | `0.50 / 0.60 / 0.60 / 3.80 µs` | `0.30 / 0.30 / 0.50 / 34.70 µs` | Reuses `IDLE` pool cleanly |
| **C.2** `recycle()` reclamation (100×) | Median / P95 / P99 / Max | `0.60 / 0.70 / 0.80 / 1.90 µs` | `0.90 / 1.00 / 1.20 / 9.70 µs` | `+0.30 µs` median |
| **C.2** Memory delta after 100 cycles | Private commit / Working set | `+10,984 / +5,984 KiB` | `+8,700 / +4,808 KiB` | No unbounded growth |

---

## Ranked Remediation Recommendations (Without Weakening Any Correctness Invariant)

1. **Rank 1 (Critical — Fixes A1, A2, A3, A4, A5, A6):** Redesign the descriptor publication gate (`host.rs` + `descriptor/host.rs`):
   - **Exempt fresh, unreferenced dynamic slots** (`raw_at`, `null_raw_at`, `raw_uav_at`, `null_raw_uav_at`, `constant_at`, `make_at`, `make_listed_in`, `flush_copies`) from waiting on `fence_point` — their exclusive dynamic allocation already proves no prior GPU flight can read them. Keep them out of the live-slot overwrite gate (or only synchronize on heap-visible live slot overwrites).
   - **Scope the gate per `HostHeap` (or per bound heap)** instead of a single global `DESCRIPTOR_ACCESS`, eliminating cross-heap serialization (`182×–190×` throughput recovery on unrelated heaps).
   - **Add a `waiting_senders: usize` fairness counter + bounded timeout** in `send_with_descriptors` (matching `descriptor_write()`'s 60 s failure contract) *after* eliminating all nested `descriptor_write()` calls (`mirror` → `make_null_locked`, `publish_uploaded_slot`/`show_later` → `unmake_locked`, and lifting `descriptor_write()` *above* `self.made.lock(index)` in `texture_slot_gone`).
   - **Drop the gate mutex before `WaitForSingleObject`** (using a pooled/reusable event or thread-local event instead of `CreateEventW`/`CloseHandle` per wait), **only publish `fence_point` after `Signal()` returns `Ok(())`**, and **clear `fence_point` immediately after synchronous `wait_fence_on()` succeeds**.
2. **Rank 2 (High — Fixes B1):** Replace `HostHeap`'s $O(D)$ `Vec<bool>` linear scan with a **hierarchical 64-bit word bitmap or segregated free-list / interval tree** (e.g., `Vec<u64>` with a 2-level summary bitmap or size-class free lists with coalescing):
   - Reduces allocation and refusal detection from $O(10^6)$ byte loads (`~1.16 ms` in release, `~17 ms` in debug) to $O(\log D)$ or $O(1)$ (`<1 µs` even at 99% fragmented occupancy), and eliminates the `too_long = u32::MAX` thundering-herd reset on small releases.
   - Store `kept` ownership per dynamic range (or clear only non-`None` slots tracked by a bitmask) rather than locking `n` individual `Mutex<Option<ID3D12Resource>>` slots on every `release(first, n)`.
3. **Rank 3 (Medium — Mitigates C × B interaction):** Add telemetry/diagnostics for long-lived un-reset closed command lists holding dynamic descriptor slots, so dynamic heap exhaustion caused by retained closed-list pools is immediately observable and bounded by Rank 2's $O(\log D)$ allocator.

---

## Reproduction Commands

```powershell
$env:VICTORY_D3D12_WARP = '1'
$env:CARGO_BUILD_JOBS = '4'
cargo +1.98.1 test --release --locked -p victory-gpu --lib perf_audit -- --ignored --nocapture --test-threads=1
cargo +1.98.1 xtask policy
git diff --check
```

## Unavailable Capabilities

- **D3D12 Debug Layer / `ID3D12InfoQueue`:** Not installed on this Windows host; no Debug Layer validation was credited.
- **Physical GPU execution:** Not executed per milestone constraints; all measurements were collected on software WARP (`VICTORY_D3D12_WARP=1`).
