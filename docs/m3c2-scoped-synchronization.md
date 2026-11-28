# Scarlett M3C-2S — Scoped Descriptor Synchronization Redesign

- **Repository:** `EsMiguelRdgz/victory-scarlett-3070-compat`
- **Frozen integration (M3C-1R):** `ea02c0aabb28372fed139049ad82c7bef12f5182`
- **Codex validated source (M3C-2R):** `bb928a6e8d1bd012358844be7341db986d6166ab`
- **Codex report:** `18a3de80cf059e307e05c364727e3e9083372fa3`
- **Verified audit head (M3C-2P):** `8a1e6733a7bb61b07beb447f60700b68b25297dc`
- **Branch:** `antigravity/m3c2-scoped-synchronization` (based on `8a1e6733a7bb61b07beb447f60700b68b25297dc`)
- **Scope restrictions honored:** Dynamic descriptor allocator (`HostHeap::dynamic` / `Vec<bool>`) was NOT redesigned; no title-specific changes, no physical GPU tests, no merge into integration.

---

## Commit Summary

| Commit | Phase | Summary |
| --- | --- | --- |
| `364888c` | **Phase 1** | Repair benchmark methodology in `crates/victory-gpu/src/perf_audit.rs` and `fixture.rs`: post-warmup counter/latency gating, 60 s independent child-process watchdogs, 3 repetitions, machine-readable JSONL output, explicit `executed_gpu_copy`/`executed_gpu_shader`/`simulated_lifetime` labeling, and an original numerical WARP `cs_5_1` compute shader reading shader-visible descriptors. |
| `d178f5e` | **Phase 2** | Replace global `DESCRIPTOR_ACCESS` with per-heap, starvation-resistant `DescriptorGate` (`host.rs`, `descriptor/host.rs`, `draw.rs`), canonical multi-heap drain ordering, lock-free native fence waits using thread-local reusable Win32 events, `submit_epoch`-proven fresh dynamic slot isolation, and elimination of nested writer admission and lock-order inversions. |
| `f979649` | **Phase 3** | Add 8 new bounded regression tests (plus updated `descriptor_publication_waits_for_all_producers_and_its_fence`) covering unrelated heaps, canonical multi-heap draining, failed `Signal` non-poisoning, same-heap 4-producer starvation resistance, bounded timeout failure, fresh dynamic vs post-submission/guest-slot gating, nested publication paths, and numerical WARP shader descriptor boundaries. |

*(This report commit follows `f979649`.)*

---

## Synchronization Architecture (Phase 2)

### 1. Per-Heap `DescriptorGate` & Multi-Heap Canonical Ordering (`crates/victory-gpu/src/host.rs`)
- Each `HostHeap` owns an `Arc<DescriptorGate>` identified by its monotonic `HostHeap::identity: u64`.
- `HostList::descriptor_gates` records every `HostHeap` bound via `State::bind_heaps` (`draw.rs:2698`) or direct `HostList::note_descriptor_gate`, and clears on `HostList::reset()`.
- Because binding a view or sampler heap registers that entire `HostHeap`'s `DescriptorGate`, **unbounded/bindless descriptor indexing (`ResourceDescriptorHeap` / `SamplerDescriptorHeap`) is conservatively protected** for all guest-region slots `[0..self.count)` whenever the heap is bound.
- On submission (`Host::submit`, both `late` and synchronous paths), `collect_descriptor_gates(runs)` deduplicates and sorts all referenced gates by `gate.id` ascending. `send_with_descriptor_gates` drains producers across all referenced heaps in that strict canonical order, preventing ABBA deadlocks when multiple heaps (e.g., view + sampler, or switched heaps across lists) are bound simultaneously.
- Pure copy/upload lists that bind no descriptor heaps have `gates.is_empty()` and incur zero descriptor-gate overhead.

### 2. Starvation-Resistant, Bounded, Lock-Free-Wait Admission
- `GateState` tracks `{ producers: usize, waiting_senders: usize, fence_point: u64 }`.
- **Submitter drain:** Increments `waiting_senders += 1` per gate in canonical order and waits on `Condvar::wait_timeout` with a bounded 60 s deadline (`GATE_TIMEOUT_MS` in tests) until `producers == 0`. While `waiting_senders > 0`, new producers on that gate yield instead of starving the submitter. On timeout, an RAII `Rollback` guard decrements `waiting_senders`, notifies waiters, and enters the terminal `fail(...)` contract.
- **Atomic dispatch & conditional fence publication:** `ExecuteCommandLists` + `Signal(&self.fence, point)` run while `waiting_senders > 0` excludes all writers on the referenced gates. `fence_point` and `submit_epoch` are updated **only if `Signal` returns `Ok(())`**; a failed `Signal` never poisons `fence_point`.
- **Lock-free fence wait:** When a producer observes `state.fence_point != 0`, it copies `point`, **drops the gate mutex**, and waits on `host.fence` using a thread-local reusable Win32 event (`WAIT_EVENT`, closed on thread exit) with a bounded 60 s deadline. Unconfirmed completion or `u64::MAX` enters `fail(...)`.
- **Synchronous completion fast-clear:** After `wait_fence_on` succeeds in synchronous `Host::submit`, `clear_completed_descriptor_gates` clears `fence_point` immediately so the next producer skips the fence check.

### 3. Provable Fresh Dynamic Slot Isolation (`crates/victory-gpu/src/descriptor/host.rs`)
- Each dynamic slot `d = index - self.count` tracks `dynamic_alloc_epoch[d]` (set to `self.gate.submit_epoch()` under `self.next` mutex in `HostHeap::dynamic(n)`, reset to `u64::MAX` in `HostHeap::release`) and `dynamic_release_fence[d]` (set to the heap's pending `published_fence` on `release`, or `0` if idle).
- `HostHeap::is_exclusive_fresh_dynamic(index)` returns `true` **only** when:
  1. `index >= self.count && index < self.count + self.dynamic` (guest-region/bindless slots `[0..self.count)` are **never** exempt; shaders clamp guest indices to `< self.count`),
  2. `dynamic_alloc_epoch[d] == self.gate.submit_epoch()` (no submission referencing this heap has occurred since `dynamic(n)` allocated the slot), AND
  3. `dynamic_release_fence[d] == 0 || completed_direct_fence() >= dynamic_release_fence[d]` (any prior owner's fence is confirmed complete).
- The instant a submission referencing this `HostHeap` succeeds, `submit_epoch` increments, automatically gating any post-submission overwrite of that dynamic slot (e.g., repeated closed-list constant updates or shader descriptor rewrites).

### 4. Elimination of Nested Writer Admission & Lock-Order Inversions
- Split `make_null` / `make_null_locked`, `unmake_locked`, and `unmake_stale_locked`.
- `HostHeap::mirror`, `publish_uploaded_slot`, `show_later`, `texture_views_remade`, `texture_slots_flip`, and `texture_slot_gone` all acquire `self.gate.begin_write()` **first**, before any `self.made.lock(index)`, and never re-enter `begin_write()`.
- A thread-local `IN_DESCRIPTOR_WRITE` depth counter enforces `debug_assert_eq!(depth, 0)` on every `begin_write()` call.

---

## Phase 4 — Release-Mode A/B/C Performance Comparison (`--release`, WARP, 3 Reps)

Raw machine-readable JSONL evidence (stored under `D:\Victory Scarlett\Build\m3c2s-raw-results\`):
- `m3c1r.jsonl` SHA-256: `456C8C20D33D2A6847C0E4AC9FC7872F0FC3AA8060A4F6647AA7AD2F54C0DD7C`
- `m3c2r.jsonl` SHA-256: `44C621061A64DA98787AF2C5267B2BE6465A007204EFC3DEE2D951F3FAAA4C17`
- `m3c2s.jsonl` SHA-256: `08F447C313BAC763C7DA77E7DD62A227F1A46BE19C2AA7F589DC4ABF0705345C`

All numbers below are the median across 3 repetitions (`REPS = 3`, post-warmup measurement window, 60 s independent child watchdog):

| Workload (`kind`) | Metric | M3C-1R (`ea02c0a`) | M3C-2R (`8a1e673`) | M3C-2S (`f979649`) | Acceptance Target |
| --- | --- | ---: | ---: | ---: | --- |
| **A.1** Uncontended `null_raw_at` | Median / P95 | `0.10 / 0.10 µs` | `0.10 / 0.10 µs` | `0.10 / 0.10 µs` | Parity |
| **A.2a** `executed_gpu_copy` 0p submit | Median / P95 | `1,409.1 / 1,585.7 µs` | `1,396.1 / 1,601.3 µs` | `1,416.7 / 1,559.3 µs` | Baseline |
| **A.2b** `executed_gpu_copy` 1p unrelated throughput | Writes / sec | `8,444,649 /s` | `56,552 /s` (`0.67%`) | **`8,498,011 /s` (`100.6%`)** | **MET (≥80%)** |
| **A.2b** `executed_gpu_copy` 2p unrelated throughput | Writes / sec | `11,030,790 /s` | `52,931 /s` (`0.48%`) | **`10,729,896 /s` (`97.3%`)** | **MET (≥80%)** |
| **A.2b** `executed_gpu_copy` 4p unrelated throughput | Writes / sec | `5,571,923 /s` | `5,857,669 /s` *(rep 3 hung >60s)* | **`5,632,616 /s` (`101.1%`)** | **MET (≥80%)** |
| **A.2b** `executed_gpu_copy` 4p submit latency | **Median / P95** | `1,492.3 / 1,968.4 µs` | `42,884.4 / 121,653.7 µs` + **60s TIMEOUT** | **`1,523.6 / 2,042.7 µs`** (`1.02×` / `1.04×`) | **MET (≤2× / ≤3×)** |
| **A.3** `executed_gpu_shader` 0p submit | Median / P95 | `55.5 / 64.1 µs` | `55.9 / 68.0 µs` | `69.6 / 77.2 µs` | Baseline |
| **A.3** `executed_gpu_shader` 4p submit latency | **Median / P95** | `73.9 / 93.2 µs` | `33,437.7 / 164,720.4 µs` | **`77.1 / 106.3 µs`** (`1.04×` / `1.14×`) | **MET (≤2× / ≤3×)** |
| **A.3** `executed_gpu_shader` 4p unrelated throughput | Writes / sec | `5,276,894 /s` | `5,924,199 /s` *(submit starved)* | **`4,636,933 /s` (`87.9%`)** | **MET (≥80%)** |
| **A.3** Numerical WARP `cs_5_1` readbacks | Mismatches | `0 / 60` | `0 / 60` | **`0 / 60`** (`0xCAFE_0001`/`0xBEEF_0002`) | **MET (0)** |
| **C.1** `simulated_lifetime` 64 closed lists reset | Median / P95 | `0.50 / 0.70 µs` *(bug: 0 retained)* | `1.70 / 2.50 µs` (`4,096` retained) | `1.70 / 2.70 µs` (`4,096` retained) | Preserved |
| **C.2** `simulated_lifetime` 100 delayed retirements | Reset / Reclaim med | `0.50 / 0.60 µs` | `0.30 / 1.00 µs` | `0.30 / 0.90 µs` | Preserved |

---

## Full Workspace Synthetic Validation (`VICTORY_D3D12_WARP=1`, `--test-threads=1`)

| Suite | Codex M3C-2R (`18a3de8`) | M3C-2S (`f979649`) | Delta |
| --- | --- | --- | --- |
| `cargo +1.98.1 xtask policy` | Pass (`381 files ok`) | **Pass (`384 files ok`)** | Clean |
| Default workspace (`--lib --bins --tests`) | `1,063 passed, 0 failed, 51 ignored, 32 unavailable` | **`1,071 passed, 0 failed, 54 ignored, 32 unavailable`** | **+8 passed, 0 failed** (+3 ignored bench harnesses) |
| `--all-features` workspace (`--lib --bins --tests`) | `1,122 passed, 0 failed, 52 ignored, 32 unavailable` | **`1,130 passed, 0 failed, 55 ignored, 32 unavailable`** | **+8 passed, 0 failed** (+3 ignored bench harnesses) |

### Unavailable Capabilities
- **D3D12 Debug Layer / `ID3D12InfoQueue`:** Not installed on this Windows host; all 32 tests emitting `VICTORY_UNAVAILABLE:` are classified as `unavailable` (never counted as passes).
- **Physical GPU execution:** Not executed per project constraints; all GPU validation ran on software WARP (`VICTORY_D3D12_WARP=1`).
