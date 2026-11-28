# Scarlett M3D-V — Final Queue Dependency Validation

## 1. Provenance & Scope

| Item | Commit / Branch |
| :--- | :--- |
| Approved integration | `5439e1f63841b13186e646e7d553e42b0d10553c` |
| Claude M3D-R reviewed source | `a28ba60e42ce2d1cd7ba885bf246eb1282b10c7a` |
| Claude M3D-R report head (base of this branch) | `3d11d83e64ff7a97adb03b0bb00f3ad50429c620` |
| Validation branch | `antigravity/m3d-final-validation` (isolated worktree, not merged) |
| M3D-V source commit | `c2f35d1e6474a20c39b527969ec5ed2a0f44b9a7` |
| M3D-V report commit | `git log -1 --format=%H -- docs/m3d-final-validation.md` |

Scope: Narrowly scoped to Findings 1, 2, and 3 on top of M3D-R. All accepted M3D-R texture-state, alias-copy, and twin-copy fixes remain untouched. Original synthetic fixtures and WARP (`VICTORY_D3D12_WARP=1`) exclusively; primary `m1-compat` at `cb769ec` untouched.

---

## 2. Finding-by-Finding Assessment & Remediation

### Finding 1 — Previously Dispatched DIRECT Writes (`host.rs`)
- **Classification:** **Confirmed (Reachable)**
- **Root Cause:** Under `VICTORY_RELAY=1` + `VICTORY_RELAY_COPY=1`, `relay_fetch_on_copy_queue` waited only on `direct_fence >= landed` (the landed flight's fence, which is already completed when landing runs). Any previously dispatched but still-incomplete DIRECT-queue write — either a later in-flight flight `N+1` from `submit_locked` or a `card_before` upload (`host.rs:5434`, which dispatches to `self.queue` without signaling `self.fence`) — was NOT covered by `landed`, allowing the COPY-queue `CopyBufferRegion` to read `shadow.buffer` concurrently with an active DIRECT-queue write.
- **Fix ([host.rs](file:///D:/Victory%20Scarlett/Source/vs-m3d-final-validation/crates/victory-gpu/src/host.rs)):**
  - Added a dedicated `direct_sync: ID3D12Fence` to `RelayFetch` (created in `make_relay_fetch`).
  - Inside `relay_fetch_on_copy_queue` (while holding `QUEUE_ORDER`, BEFORE publishing `(fence, sent)` to `RELAY_COPY_PENDING`):
    1. `direct_queue.Signal(direct_sync, sent)?;` — captures every previously dispatched DIRECT-queue command list (landed flights, later in-flight submissions, and `card_before` uploads) without touching `self.submitted` or `self.fence`.
    2. `copy_queue.Wait(direct_sync, sent)?;` — orders the COPY-queue fetch behind all previously dispatched DIRECT writes on the GPU.
    3. `copy_queue.ExecuteCommandLists(lists); copy_queue.Signal(fence, sent)?;`
    4. Publishes `(fence.clone(), sent)` to `RELAY_COPY_PENDING` only after `copy_queue.Signal` succeeds.
  - **Deadlock Freedom (Acyclic DAG):** `Direct(pre) -> Signal(direct_sync, sent) -> CopyWait(direct_sync, sent) -> CopyFetch(sent) -> Signal(copy_fence, sent) -> DirectWait(copy_fence, sent) -> Direct(post)`. Every `Direct(pre)` can only wait on `copy_fence <= sent - 1` (already completed before landing starts `sent`), so no circular dependency is possible and no CPU wait is added to the submitting thread.
- **Verification:** `m3dr_tests::m3dv_1_relay_fetch_waits_for_previously_dispatched_direct_write` (30 s watchdog child, native WARP numerical readback). Holds a previously dispatched DIRECT writer (`0x2222_0002`) behind `direct_gate`, submits the COPY-queue relay fetch and a subsequent DIRECT writer (`0x3333_0003`), asserts neither `f.relay` nor `f.direct` completes while `direct_gate` is held, releases `direct_gate`, and asserts numerical readback `f.fetched() == 0x2222_0002`.

### Finding 2 — Multiple Submission Groups (`host.rs`)
- **Classification:** **Confirmed (Reachable under `VICTORY_GPU_TIMING=1` / `groups.len() > 1`)**
- **Root Cause:** In `submit_locked`, `relay_order` was acquired once before the synchronous `for (i, group) in groups.iter().enumerate()` loop and dropped after group `0` (`drop(relay_order.take())`). A relay fetch publishing to `RELAY_COPY_PENDING` between group `0` and group `1` was never observed by groups `i > 0`.
- **Fix ([host.rs](file:///D:/Victory%20Scarlett/Source/vs-m3d-final-validation/crates/victory-gpu/src/host.rs)):** For every subsequent group (`i > 0`), re-acquire `relay_order = relay().then(queue_order)`, call `order_behind_relay_fetch(&self.queue, order)` and `crate::pool::pages_ready(&self.queue)` ahead of `self.queue.ExecuteCommandLists(group)`, and drop `relay_order.take()` before `wait_fence_on`.
- **Verification:** `m3dr_tests::m3dv_2_multi_group_submission_orders_subsequent_groups_behind_relay_fetch` (30 s watchdog child, native WARP numerical readback). Runs group `0` (`0x4444_0004`), publishes a gated relay fetch between groups, re-acquires `queue_order` for group `1` (`0x5555_0005`), verifies group `1` waits behind the fetch, and asserts numerical readback `f.fetched() == 0x4444_0004`.

### Finding 3 — Ahead-Upload Registration (`texture/ahead.rs`)
- **Classification:** **Confirmed (Unbounded spin + competing CAS race)**
- **Root Cause:**
  1. `registered()` looped indefinitely after logging once at 1 s with no terminal deadline.
  2. Between `compare_exchange(NONE, PENDING)` and pushing to `ON_THEIR_WAY`, a panic in `super::staging()` would leave `copy.ahead == PENDING` permanently.
  3. A competing producer losing `compare_exchange(NONE, PENDING)` with `Err(PENDING)` returned `turned_down()` (`None`) instead of joining the winner's in-flight registration via `registered(&copy)`.
- **Fix ([ahead.rs](file:///D:/Victory%20Scarlett/Source/vs-m3d-final-validation/crates/victory-gpu/src/texture/ahead.rs)):**
  - Added `REGISTER_TIMEOUT` (`2 s`, matching `sync_on_queue`) and `registered_with_timeout()` so `registered()` logs an error and returns `None` on timeout rather than hanging indefinitely.
  - Added a RAII `ClaimGuard` in `claim()` that restores `copy.ahead = LISTED` under `ON_THEIR_WAY` and calls `LANDED.notify_all()` on unwind/early exit.
  - Updated `claim()`'s `compare_exchange(NONE, PENDING, AcqRel, Acquire)` to join `registered(&copy).map(Taken::Known)` on `Err(PENDING)`.
- **Verification:**
  - `texture::ahead::tests::m3dv_3a_registered_times_out_boundedly_when_pending_never_registers`: asserts `registered_with_timeout(&copy, 60ms)` returns `None` within bounded time.
  - `texture::ahead::tests::m3dv_3b_competing_claim_cas_loser_joins_pending_job`: asserts a competing thread hitting `Err(PENDING)` blocks until registration and receives the exact `Arc<Job>` (`Arc::ptr_eq`).

---

## 3. Standardized Validation Results

| Check | Entered | Executed | Passed | Failed | Ignored | Unavailable |
|---|---:|---:|---:|---:|---:|---:|
| Default serial WARP workspace (`--locked --test-threads=1`) | 1,138 | 1,106 | **1,106** | **0** | 58 | 32 |
| `--all-features` serial WARP workspace (`--locked --test-threads=1`) | 1,197 | 1,165 | **1,165** | **0** | 59 | 32 |
| `cargo +1.98.1 xtask policy` | — | — | **393 files ok** | 0 | — | — |
| `git diff --check 3d11d83e..HEAD` | — | — | **Clean** | 0 | — | — |

- All 6 M3D-R regression tests (`p1_*`, `p2_*`, `p3_*`), all 10 M3D numerical WARP fixtures (`m3d_1..10`), all 7 `texture::ahead` tests, and all 4 new M3D-V tests passed on WARP.
- **Unavailable capabilities (excluded from executed/passed counts):** 32 tests (physical GPU / SM 6.6 / RDNA tests gated by `VICTORY_TEST_HARDWARE_GPU=1`, console/PC shader compiler tests, and 2 D3D12 Debug Layer `ID3D12InfoQueue` tests).
