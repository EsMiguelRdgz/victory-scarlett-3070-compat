# SCARLETT — M3B: Fence Integrity and Resource Ownership

- **Repository:** `EsMiguelRdgz/victory-scarlett-3070-compat`
- **Integration base:** `integration/m2-validated-candidate` (`4e3bf499c8e14fe1cb68b48bec626b4b47e841d1`)
- **Audit reference:** `antigravity/m3a-sync-descriptor-audit` (`6dbc5d9c9cae10ed52577ce61e170f59d374cf8a`, `docs/m3a-sync-descriptor-audit.md`)
- **Implementation branch:** `antigravity/m3b-fence-resource-integrity`
- **Validation environment:** Serial WARP (`VICTORY_D3D12_WARP=1`, `--test-threads=1`), Rust `1.98.1`, Windows 11 Pro, D3D12 Debug Layer (`VICTORY_D3D12_DEBUG=1`) for targeted WARP fixtures. No physical GPU workloads, proprietary titles, or proprietary assets were executed or inspected.

---

## 1. Finding-by-Finding Decisions

| Finding | Classification | Decision | Commit |
| :--- | :--- | :--- | :--- |
| **P5-1** | Confirmed defect | **Fixed & verified** — Gate `PreludeSlot` allocator reuse behind host GPU fence completion. | `5bc9263ef9d1374e8cee7ab00a9167a0657b1330` |
| **P5-2** | Confirmed defect | **Fixed & verified** — Require confirmed GPU fence completion (`SetEventOnCompletion` + `WAIT_OBJECT_0` + `GetCompletedValue() >= target`) before advancing `FINISHED`, signaling guest fences, or calling `bury()`. | `6204a5af0ee636c8fbecbf18041e34769b96e922` |
| **P5-3** | Confirmed defect | **Fixed & verified** — Retain owned COM references (`FenceRef`) for all queued guest fences across `Held`, `Job`, `Ask`, and `Late`. | `c4d8f96beb68277812f8dce5a86f2ab2032e3bfd` |
| **P3-1** | Confirmed defect | **Fixed & verified** — Return owned `ID3D12Resource` from `host_resource`, `twin_resource`, and `twin_plane_resource`, and retain host textures on `HostList` for UAV (`kind == 2`) and aliasing (`kind == 1`) barriers. | `a0af74271bdf7b0bbfc794cc554540e3aef12c5f` |

### Dependency Assessment: P2-1 and P3-2

Per M3B scope, dependencies on **P2-1** (`State::replay` not resetting `self.recording = 0` / stale replay state) and **P3-2** (`RtvRecord` raw `This` pointer without `forget()` invalidation) were investigated without expanding production edits into them:

- **P2-1:** Independent of P5-1, P5-2, P5-3, and P3-1. None of the four M3B fixes depend on `State::replay` recording-epoch handling, and P3-1's owned `ID3D12Resource` return makes `State::targets` / `om_set_render_targets` resilient to concurrent `HostCopy` eviction without altering replay state semantics. P2-1 remains an independent follow-up item.
- **P3-2:** Partially mitigated in the host-resource layer by P3-1 (a dangling `HostCopy` borrow can no longer be fabricated from `host_resource`), but guest-side `RtvRecord` / `DsvRecord` table entries still store raw guest `This` addresses that are not invalidated when a guest resource is destroyed (`forget()`). Because guest descriptor table invalidation is an independent lifecycle contract outside M3B's primary scope, P3-2 was not modified and remains a tracked follow-up item.
- **P3-S1 (TOCTOU in `let_go_idle`):** Eliminated as a direct consequence of P3-1 returning owned `ID3D12Resource` values (`AddRef`d while the `RESOURCES` lock is held), so `references(&host.texture) == 1` cannot spuriously succeed while a caller holds a live `host_resource` result.

---

## 2. Original Failure Evidence

Each finding was independently verified against the source code and, where safely reproducible without provoking UB or uncontrolled GPU hangs, demonstrated failing before implementation:

### P5-1: Prelude Allocator Reuse While In Flight
- **Source invariant:** `PreludeSlot::drop` unconditionally pushed its `Prelude` (`ID3D12CommandAllocator` + `ID3D12GraphicsCommandList`) back into `PRELUDE_IDLE` without tracking the host fence value of the submission that executed it. `Host::make_prelude` popped from `PRELUDE_IDLE` and immediately called `allocator.Reset()` + `list.Reset()`.
- **Original failure (`host::batch::prelude_allocator_is_not_reused_while_in_flight` on WARP):**
  Using a WARP-gated `ID3D12Fence` (`queue.Wait(&gate_fence, 1)` before submitting a `PreludeSlot`, with RAII `GateGuard` ensuring the gate is always released on panic/drop):
  ```text
  assertion `left != right` failed: make_prelude() reused an ID3D12CommandAllocator while its submission was still in flight
    left: 0x2981ca9c190
   right: 0x2981ca9c190
  ```

### P5-2: Premature Completion Tracking on Failed Fence Wait
- **Source invariant:** `Host::submit`, `Host::settle`, and `late_helper` ignored `Err` returns from `fence.SetEventOnCompletion(...)` and non-`WAIT_OBJECT_0` returns from `WaitForSingleObject(...)`, then unconditionally advanced `FINISHED` (`fetch_max`), signaled guest fences, and invoked `bury()` to drop retired COM objects and allocators while GPU work was still in flight.
- **Original failure (`host::batch::failed_fence_wait_does_not_confirm_completion_or_bury` on WARP):**
  With a WARP-gated submission in flight (`completed < target`) and a deliberately invalid non-null `HANDLE(usize::MAX)` passed to `wait_fence_on`, the legacy path treated the failed `SetEventOnCompletion` / `WaitForSingleObject` as completion and would advance `FINISHED` and call `bury()`. The new test asserts that `wait_fence_on` returns `false`, `FINISHED` does not advance, and `GetCompletedValue() < target` remains true until the gate is legitimately signaled.

### P5-3: Unowned Raw `usize` Guest Fence Pointers in Queues
- **Source invariant:** `Held::Wait` / `Held::Signal` (`queue.rs`), `Job::Wait` / `Job::Signal` / `Job::Joined` and `Ask::Wait` (`queue/behind.rs`), and `Late::Signal` (`host.rs`) stored raw guest fence pointers as `usize` without calling `AddRef` on enqueue or `Release` on dequeue/drop. If the guest released the fence after queuing a `Wait` or `Signal`, the queued pointer dangled.
- **Original failure (`queue::tests::queued_fence_signal_and_wait_retain_guest_fence_reference`):**
  ```text
  queued Wait and Signal must retain guest fence references (expected >= 3, got 1)
  ```

### P3-1: Fabricated `'a` Reference from `host_resource` and Unretained Barrier Textures
- **Source invariant:**
  1. `host_resource`, `twin_resource`, and `twin_plane_resource` (`crates/victory-gpu/src/resource.rs`) returned `Option<&'a ID3D12Resource>` via `unsafe { &*std::ptr::from_ref(&host.texture) }` after dropping the temporary `Arc<HostCopy>` guard.
  2. `host_barrier` (`crates/victory-gpu/src/list.rs`) called `list.keep(&tex)` for transition barriers (`kind == 0`), but did **not** call `list.keep(...)` for aliasing (`kind == 1`) or UAV (`kind == 2`) barriers, leaving raw `ID3D12Resource*` pointers embedded in `D3D12_RESOURCE_BARRIER` without list-lifetime retention.
- **Original failure (`list::tests::uav_and_aliasing_barriers_retain_host_resources_on_list` on WARP):**
  ```text
  HostList must retain tex_a for UAV/aliasing barriers (before=1, after=1)
  ```

---

## 3. Corrective Implementation

### P5-1 (`5bc9263`)
- **Files:** `crates/victory-gpu/src/host.rs`
- **Changes:**
  - Changed `PRELUDE_IDLE` from `Mutex<Vec<Prelude>>` to `Mutex<Vec<(u64, Prelude)>>` pairing each idle prelude with its last submitted host fence value.
  - Added `last_fence: AtomicU64` and `PreludeSlot::mark_submitted(u64)` to `PreludeSlot`.
  - Updated `Host::submit` (both synchronous and asynchronous `late` paths) to record the submitted host fence value on every `PreludeSlot` before submission.
  - Updated `PreludeSlot::drop` to push `(fence_value, prelude)` into `PRELUDE_IDLE`, or pass `prelude` to `retire(...)` if `PRELUDE_IDLE` is at capacity and `fence_value > 0`.
  - Updated `Host::make_prelude` to scan `PRELUDE_IDLE` and only pop/reset an entry whose `fence_value == 0` or `completed >= fence_value` (with `completed != u64::MAX`), allocating a fresh prelude otherwise.

### P5-2 (`6204a5a`)
- **Files:** `crates/victory-gpu/src/host.rs`
- **Changes:**
  - Added `Host::wait_fence_on(&self, target: u64, event: HANDLE, label: &str) -> bool` which verifies: (a) early-out if `GetCompletedValue() >= target && != u64::MAX`, (b) `SetEventOnCompletion(target, event)` succeeds, (c) `WaitForSingleObject(event, INFINITE) == WAIT_OBJECT_0`, and (d) post-wait `GetCompletedValue() >= target && != u64::MAX`.
  - Updated `Host::submit` synchronous wait loop so `FINISHED` is only advanced and `bury()` is only called when every required fence wait succeeded (`all_waited == true`).
  - Updated `Host::settle` so that if `!waited` without device removal, popped `items` are restored to `line.line` and the loop breaks without signaling guest fences or advancing `FINISHED`.
  - Updated `late_helper` so a failed wait logs and does not invoke `settle` prematurely.

### P5-3 (`c4d8f96`)
- **Files:** `crates/victory-gpu/src/fence.rs`, `crates/victory-gpu/src/queue.rs`, `crates/victory-gpu/src/queue/behind.rs`, `crates/victory-gpu/src/host.rs`
- **Changes:**
  - Added RAII `FenceRef` (`retain`, `null`, `as_this`, `completed`, `set`, `Clone`, `Drop`) in `crates/victory-gpu/src/fence.rs`, managing guest `ID3D12Fence` COM `AddRef`/`Release` cleanly on enqueue, clone, and drop.
  - Replaced raw `usize` fence storage with `FenceRef` in `Held::Wait` / `Held::Signal`, `Job::Wait` / `Job::Signal` / `Job::Joined`, `Ask::Wait`, and `Late::Signal` / `late_signal`.

### P3-1 (`a0af742`)
- **Files:** `crates/victory-gpu/src/resource.rs`, `crates/victory-gpu/src/list.rs`, `crates/victory-gpu/src/descriptor/host.rs`, `crates/victory-gpu/src/draw.rs`, `crates/victory-gpu/src/queue.rs`, `crates/victory-gpu/src/texture.rs`, `crates/victory-gpu/src/texdetail.rs`
- **Changes:**
  - Changed `host_resource`, `twin_resource`, and `twin_plane_resource` in `crates/victory-gpu/src/resource.rs` to return owned `Option<ID3D12Resource>` (`Arc`-backed `clone()` while holding the lock), eliminating the `unsafe` lifetime fabrication.
  - Updated `host_barrier` in `crates/victory-gpu/src/list.rs` so `kind == 1` (aliasing) and `kind == 2` (UAV) call `list.keep(&tex)` (and `list.keep(&twin)` when a twin barrier is emitted) before extracting `as_raw()`.
  - Updated all callers across `victory-gpu` (default and `--all-features` paths) to borrow `&tex` / `as_ref()` cleanly.

---

## 4. Regression Results

### Individual M3B Regression Tests (`VICTORY_D3D12_WARP=1 VICTORY_D3D12_DEBUG=1 --all-features --test-threads=1`)

| Test | Finding | Mode | Result |
| :--- | :--- | :--- | :--- |
| `host::batch::prelude_allocator_is_not_reused_while_in_flight` | P5-1 | WARP + Debug Layer | **PASS** |
| `host::batch::failed_fence_wait_does_not_confirm_completion_or_bury` | P5-2 | WARP + Debug Layer | **PASS** |
| `queue::tests::queued_fence_signal_and_wait_retain_guest_fence_reference` | P5-3 | CPU-only | **PASS** |
| `list::tests::uav_and_aliasing_barriers_retain_host_resources_on_list` | P3-1 | WARP + Debug Layer | **PASS** |

All 4 tests completed in `0.03s` (`4 passed; 0 failed; 0 ignored`).

### Workspace Synthetic WARP Suites vs. M2 Baseline

Executed with the exact `tools/test-synthetic.ps1` command (`VICTORY_D3D12_WARP=1`, `cargo +1.98.1 test --workspace --locked --no-fail-fast --lib --bins --tests [--all-features] -- --test-threads=1 --show-output --color never`, `CARGO_BUILD_JOBS=4`) and tallied with the exact `tools/test-synthetic.ps1` status parser (17/17 test harnesses complete):

| Suite | M2 Baseline (`4e3bf49`) | M3B (`a0af742`) | Delta |
| :--- | :--- | :--- | :--- |
| **Default** | `1,034 passed, 0 failed, 51 ignored, 30 unavailable` | **`1,038 passed, 0 failed, 51 ignored, 30 unavailable`** | `+4 passed` (the 4 new M3B tests), `0` regressions |
| **All features** (`--all-features`) | `1,093 passed, 0 failed, 52 ignored, 30 unavailable` | **`1,097 passed, 0 failed, 52 ignored, 30 unavailable`** | `+4 passed` (the 4 new M3B tests), `0` regressions |

### Policy and Lint Checks

- **Repository asset policy:** `cargo +1.98.1 xtask policy` -> `asset policy: 376 files ok` (exit code `0`).
- **Targeted lint:** `cargo +1.98.1 clippy -p victory-gpu --tests --all-features -- -W clippy::all` -> exit code `0`, **0 new warnings** in any file or line modified by M3B.

---

## 5. D3D12 Debug Layer Evidence

Both WARP-executing resource/allocator fixtures (`host::batch::prelude_allocator_is_not_reused_while_in_flight` and `list::tests::uav_and_aliasing_barriers_retain_host_resources_on_list`) were run with `VICTORY_D3D12_WARP=1` and `VICTORY_D3D12_DEBUG=1`, querying `ID3D12InfoQueue::GetNumStoredMessagesAllowedByRetrievalFilter()` before and after command-list recording, submission, wait, and reset:

- **P5-1 fixture:** Verified `errors_after == errors_before` (0 new D3D12 Debug Layer messages) while executing a gated prelude submission, allocating a second prelude while the first remained in flight, releasing the gate, and recycling the completed allocator.
- **P3-1 fixture:** Verified `errors_after == errors_before` (0 new D3D12 Debug Layer messages) while translating UAV and aliasing barriers, recording the translated UAV barrier onto `HostList`, executing on WARP, and resetting `HostList` (confirming COM refcounts return to baseline with no leaks or premature releases).

---

## 6. Synchronization Overhead and Limitations

- **No global waits introduced:** None of the four fixes add `Flush`, `WaitForIdle`, or new blocking waits on the hot path.
  - **P5-1** uses a non-blocking `ID3D12Fence::GetCompletedValue()` check when scanning `PRELUDE_IDLE` (bounded pool) and a single `AtomicU64` store per submitted prelude.
  - **P5-2** adds only a `GetCompletedValue()` confirmation check on the existing wait path and avoids advancing completion state on error.
  - **P5-3** adds one atomic COM `AddRef`/`Release` pair per queued guest fence operation (`Wait`/`Signal`).
  - **P3-1** adds one COM `AddRef`/`Release` pair (`ID3D12Resource::clone()`) per `host_resource` / `twin_resource` / `twin_plane_resource` lookup, plus `HostList::keep()` deduplication for `kind == 1, 2` barriers (already paid for `kind == 0`).
- **Limitations:**
  - All GPU validation was performed on **WARP** (`VICTORY_D3D12_WARP=1`) per M3B constraints; physical GPU timing, driver-specific allocator recycling behavior, and real-title concurrency stress were not tested.
  - `tools/test-synthetic.ps1` requires PowerShell 7 (`pwsh`), which was not installed in this environment; its exact `cargo test` invocation and output parser were executed directly under Windows PowerShell 5.1.

---

## 7. Remaining Risks

The following M3A audit findings remain outside M3B's scope and are tracked for subsequent milestones:

- **P2-1 / P3-2:** `State::replay` recording-epoch reset and guest `RtvRecord`/`DsvRecord` invalidation on `forget()`.
- **Descriptor heap & view integrity (M3A P1-x, P8-x, P9-x):** Descriptor heap exhaustion handling, null descriptor construction, and array/mip-level view edge cases.
- **Cross-queue & barrier completeness (M3A P4-x, P6-x, P7-x):** Copy-queue / direct-queue synchronization, subresource state tracking, and missing UAV barriers.

---

## 8. Exact Commit Hashes (`antigravity/m3b-fence-resource-integrity`)

1. `5bc9263ef9d1374e8cee7ab00a9167a0657b1330` — `gpu: gate PreludeSlot allocator reuse behind host GPU fence completion (P5-1)`
2. `6204a5af0ee636c8fbecbf18041e34769b96e922` — `gpu: require confirmed GPU fence completion before advancing FINISHED or burying (P5-2)`
3. `c4d8f96beb68277812f8dce5a86f2ab2032e3bfd` — `gpu: retain owned COM references (FenceRef) for queued guest fences (P5-3)`
4. `a0af74271bdf7b0bbfc794cc554540e3aef12c5f` — `gpu: return owned ID3D12Resource from host_resource and retain barrier textures (P3-1)`
5. *(Documentation commit)* — `docs: add M3B fence integrity and resource ownership report`
