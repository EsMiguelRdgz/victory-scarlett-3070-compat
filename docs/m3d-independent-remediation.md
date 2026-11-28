# M3D-R — Independent queue and subresource remediation

## Provenance

| Item | Commit |
| --- | --- |
| Approved integration (baseline) | `5439e1f63841b13186e646e7d553e42b0d10553c` |
| Antigravity candidate source | `e6ed0fb8a77c1237dfb620367f3673185b921d33` |
| Antigravity candidate report head (parent of this branch) | `027f133ea8f8238298e8c93cc8b6a2727988bdb1` |
| Review branch | `claude/m3d-independent-remediation` (isolated worktree, not merged) |
| Remediated source | `a28ba60e42ce2d1cd7ba885bf246eb1282b10c7a` |
| Report commit | the commit that adds this file (`git log -1 -- docs/m3d-independent-remediation.md`) |

| Commit | Content |
| --- | --- |
| `0f3d364` | P1: callers record every transition; `alias` copies a mixed-state source; render-target clear uses `ensure_state` |
| `d9d9c70` | P1 (removal of the lossy wrapper, invalid index rejection), P2 (twin sync per subresource, legacy-state readers), P3 (relay fetch ordering protocol) |
| `456486c` | P4: ahead-upload lifecycle |
| `4e8e3cd` | Production-path regression tests (P1–P3) |
| `a28ba60` | Benchmark correction and mixed-state case |

Scope: original synthetic fixtures and WARP only. No proprietary title was launched, no protected asset inspected, no launcher or OS setting changed, no physical-GPU workload run. The descriptor publication gate (M3C-2V) and the dynamic allocator (M3C-2AR) are untouched. Texture format conversion (M3E) was not entered.

## Verdict

**Ready for integration review.** Integrate this branch rather than the bare candidate.

- All four priority areas contained confirmed defects in the candidate, and each is corrected without changing the accepted descriptor-gate and allocator architecture:
  - P1: lost mixed-state transitions, including a skipped alias copy.
  - P2: twin copies moved from the legacy whole-texture state.
  - P3: relay fetch publication that was racy, left the main shadow-buffer writer unordered, and was published before submission.
  - P4: an unregistered PENDING upload treated as idle, and its fence published before submission.
- Each defect has a production-path regression test that fails when the defect is re-introduced.
- Performance is at parity with the candidate.

Open limitations:
- State correctness on WARP is shown structurally, not by the Debug Layer, which is unavailable here.
- The full relay landing path runs only with `VICTORY_RELAY=1` and a title-driven card plan. It is covered through the protocol functions it calls.
- The candidate's deferred items P6-S1 (enhanced barrier groups) and P6-S2 (COMMON buffer promotion) remain deferred.

## A limit every numerical claim here shares

WARP does not validate resource states, and on this host the D3D12 Debug Layer / `ID3D12InfoQueue` is unavailable. A barrier with the wrong `StateBefore`, or one that is missing, does not change what WARP reads back. Numerical readback therefore proves state-tracking correctness only where a tracking defect changes **which commands are recorded**, as in P1's skipped alias copy. Everywhere else this review asserts the exact transitions the production code emitted. Two mechanisms support those assertions: the transitions `ensure_*` now returns, and a test-only capture of the prelude's barriers (`host::PRELUDE_BARRIERS`). The candidate's fixtures 1, 2 and 5–8 read back texels correctly regardless of their barriers. Their tracker assertions are what test the state machine.

## Priority 1 — Discarded mixed-state transitions — **confirmed, fixed**

**Defect.** `HostList::transition` (candidate `host.rs:7576`) called `transition_subresource(ALL)` and returned a barrier only when exactly one `ALL_SUBRESOURCES` transition resulted. For a texture in mixed states, `transition_subresource` correctly updates the list's state to `wanted` for every subresource and returns one transition per differing subresource. The wrapper dropped all of them, so the tracker believed the texture was in `wanted` while the list held no barrier.

**Production callers.**

| Caller | Effect of the defect | Fix |
| --- | --- | --- |
| `list.rs:1537` `clear_rtv` | Missing barriers to `RENDER_TARGET` for a mixed-state target | `ensure_state(list, resource, RENDER_TARGET)` |
| `texture.rs:309` `alias` | Missing barriers to `COPY_SOURCE`, and the empty result read as "unchanged since the last copy": the copy was skipped and the placed view kept stale texels. Restoring a render-target/UAV source used only the single whole state | `ensure_state` returns every transition. The copy runs if any moved, and each moved subresource is restored to its own state |

The wrapper is removed. `ensure_subresource_state` and `ensure_state` now return the `(subresource, before)` transitions they recorded, so a caller can never receive a partial answer. No other production caller of the wrapper existed (`grep '\.transition('`).

**Invalid indices.** `transition_subresource` treated `subresource >= count` as `ALL_SUBRESOURCES`. It now returns `None`: nothing is tracked or emitted, the case is counted in `INVALID_SUBRESOURCE` and logged once. The guest barrier path (`list::host_barriers`) and every internal caller go through it. D3D12 itself rejects such a barrier.

**Tests.**

| Test | Kind | What it shows |
| --- | --- | --- |
| `m3dr_tests::p1_alias_copies_a_source_left_in_mixed_states` | Production path, numerical | The production `texture::alias` runs on a source whose level 1 was rewritten while level 0 was sampled. The placed view's level 1 reads `0xB1B1_0001`; with the candidate's wrapper it read the stale `0xA1A1_0001` |
| `p1_whole_move_of_a_mixed_texture_records_every_subresource` | Production path, structural and numerical | Back to whole-resource use: exactly one transition per differing level, an `ALL` transition once uniform, tracker uniform after execution, every level's texels intact |
| `p1_an_invalid_subresource_index_is_rejected` | Structural | Two invalid indices are rejected and counted, and nothing is tracked |

## Priority 2 — Twin synchronization — **confirmed, fixed**

**Defect.** In `HostList::prelude`, the twin-copy path (`syncs`) read the legacy `HostTexture::state`. Once subresources diverge, that field mirrors subresource 0. It then emitted one whole-resource barrier from that state into the copy state, and for textures the list does not track, one whole barrier back. With a depth plane in `DEPTH_WRITE` and a stencil plane in `DEPTH_READ`, the copy was entered from the wrong state for the stencil plane. Afterwards both planes were left in `DEPTH_WRITE`, while the tracker kept `[DEPTH_WRITE, DEPTH_READ]`. That is a lasting disagreement between the tracker and the GPU.

**Fix.** The twin copy reads each texture's `SubresourceStates`. A uniform texture still gets one whole barrier. A divergent one gets one barrier per subresource from its own state (`host::twin_copy_moves`) and is restored to that state. Textures the list does track go through the existing per-subresource arm, with the copy state as their real state.

**Other readers of the legacy field.**

| Reader | Finding | Change |
| --- | --- | --- |
| `texture/ahead.rs::claim` eligibility (`state != COMMON`) | Accepted a texture whose subresource 0 was `COMMON` while others were not | Requires every subresource `COMMON` (`SubresourceStates::uniform() == Some(0)`) |
| `capture.rs::dump_targets` (diagnostics) | Whole move from the mirror | A target in mixed states is skipped, not moved from a wrong state |
| `queue/behind.rs` present | Presented back buffers have one subresource, which cannot diverge | Unchanged, documented |
| Close-time twin copies (`twin_copy`, `pass_plane` via `HostList::settle`) | Already per-subresource through the list's own tracking | Unchanged; covered by the test below |

The only remaining writer of `state` is the prelude, which keeps it as the mirror (uniform state, or subresource 0's).

**Tests.**

| Test | Kind | What it shows |
| --- | --- | --- |
| `resource::tests::a_twin_copy_moves_each_plane_from_its_own_state` | Production path, structural and numerical | A real R24G8 depth texture with a colour twin, its planes in `DEPTH_WRITE` / `DEPTH_READ`, and a list that reads the depth side after the twin was written. The prelude's captured barriers are exactly `(0, DEPTH_WRITE→COPY_DEST)`, `(1, DEPTH_READ→COPY_DEST)` and back. The tracker is unchanged, and the stencil plane reads the twin's pattern |
| `m3dr_tests::p2_twin_copy_moves_follow_the_subresource_states` | Structural | Uniform → one `ALL` move; divergent → one per subresource; `uniform()` |

The existing `a_stencil_planes_twin_reaches_the_plane`, `a_depth_texture_and_its_twin_copy_into_each_other` and `a_depth_planes_twin_is_drawn_into_the_plane` still pass. Array-slice and mip divergence share the same code path: `twin_copy_moves` indexes every subresource. Twins exist only for single-level, single-slice depth textures, so the numerical twin fixture covers the plane case.

## Priority 3 — Relay dependency publication — **confirmed (worse than described), fixed**

**Defects.**

1. *The interleaving in the brief.* `submit_locked` read `RELAY_COPY_PENDING` under `Host::submitted`. `relay_card_back` publishes from the relay thread, which does not hold `submitted`. A direct submission could find nothing and then reach the queue after the fetch was sent.
2. *The main writer was not covered at all.* The direct-queue work that writes `shadow.buffer` is `card_before`'s sends into the card copies (`host.rs` `card_before`, `ExecuteCommandLists` of the card passes). Those sends run **before** the candidate's check in `submit_locked`. They were never ordered behind a fetch still reading the same buffers.
3. *Publication before submission.* The fetch was published before `ExecuteCommandLists` and `Signal`. A failure in between left later direct-queue waits on a value never signalled. The failure path is terminal, but the hang came first.
4. *An obvious fix deadlocks.* Taking `submitted` in the relay thread would close the window, but `settle` holds `submitted` while it waits, through `relay_wait`, for the relay thread to finish landing.

**Protocol.** Both sides already use `QUEUE_ORDER`, the lock under which card sends are numbered and put on the queue, and under which the direct-queue relay fetch goes to the queue. Publication and checking now both happen under it.

- **Relay thread.** Under `QUEUE_ORDER`, `relay_fetch_on_copy_queue` does the following, in order:
  1. Puts the copy-queue `Wait` on the direct fence for the landed flights, if they are not yet complete. Landing only takes flights whose fence has completed, so this is normally a no-op.
  2. Calls `ExecuteCommandLists`.
  3. Signals the fetch fence.
  4. Only then publishes `(fence, sent)`.

  The CPU wait for the fetch happens after the lock is released, followed by `relay_fetch_done`.
- **Direct writers.**
  - `card_before` calls `order_behind_relay_fetch` immediately before its `ExecuteCommandLists`, under the `QUEUE_ORDER` guard it already holds.
  - `submit_locked`, in relay mode, takes `QUEUE_ORDER`, checks, and lets go right after its lists are on the queue: after the first group in the timed path, and never across a CPU wait for the card.
- **Ordering argument.** Every direct writer either reached the queue before the fetch was published, and is one of the sends that the fetch's `behind` and `after` bookkeeping already treats as earlier, or it observes the publication and puts a GPU `Wait` ahead of itself.
- **No cycles.** The fetch waits only on completed direct-queue values. The direct queue waits only on the fetch. The mapping queue waits on nothing, and the ahead copy queue waits only on the mapping queue.
- **Lock order.** The order is `submitted` → `QUEUE_ORDER`, as before. The relay thread takes only `QUEUE_ORDER`.
- **Fence values.** Waits use the native values of the fetch's own fence. The direct fence's values are the submission numbers it is signalled with (`signal_descriptor_submission(*submitted)`), so the logical and native values coincide by construction.

**Tests.**

| Test | Kind | What it shows |
| --- | --- | --- |
| `m3dr_tests::p3_a_published_relay_fetch_orders_later_direct_writes` | Production path (`relay_fetch_on_copy_queue`, `order_behind_relay_fetch`, `relay_fetch_done`), numerical, deterministic | A gate holds the fetch on a real copy queue. A later direct write that checks waits, so its fence does not advance while the fetch is held, and the fetch reads the earlier value. **Control:** without the check, the direct write lands first and the fetch reads the later value. The hazard is real on WARP |
| `p3_a_check_racing_a_publication_observes_it` | Production path, deterministic interleaving | A writer's check started while the relay holds the order mid-publication blocks, then observes the fetch and puts a wait on the queue |

Not covered by an executed test: the full `relay_card_back` landing path. It runs only with `VICTORY_RELAY=1` and a title-driven card plan, and the tests drive the protocol functions it now calls.

## Priority 4 — Ahead-upload lifecycle — **confirmed, fixed**

| Question | Finding | Change |
| --- | --- | --- |
| PENDING published before ON_THEIR_WAY registration | **Defect.** `claim` sets `PENDING` and then makes the staging before registering the job. In that window a second `claim` returned `None` ("the list's"), so that list recorded its own upload into a texture the copy queue was about to write. `listed()` saw nothing on its way and proceeded. `sync_on_queue` returned `Ok(false)` and the prelude transitioned the texture without waiting | `in_flight` = `PENDING` *or* on its way. `claim` waits in `registered()` until the job is registered or the claim is given up. Registration and giving up both notify `LANDED` under the waiters' lock |
| Dependency published before successful native submission and signalling | **Defect.** `AHEAD_PENDING` was filled before `ExecuteCommandLists` | Published by `publish_pending` only after `Signal` succeeded |
| Pre-submission failure after a dependency became observable | **Defect,** as above. `revert_unsubmitted` removed the entry, but a prelude could already have put a direct-queue `Wait` on a value nobody would signal | Fixed by the ordering above. `revert_unsubmitted` now asserts nothing was published, reverts under the waiters' lock and wakes them. Its duplicated block is removed |
| Timeout paths returning with outstanding jobs | `drain()` returns after 2 s with jobs still on their way. Benign: `finish()` applies their slot flips itself (`flip_now`). `listed()` waits 1 s, then `sync_on_queue` puts a GPU wait or, after 2 s more without a published point, enters the terminal failure. It never records over a copy in flight | Unchanged, documented |
| Direct-queue waits outside the submission lock | `listed()` → `sync_on_queue` at record time puts a direct-queue `Wait` outside `submitted`. It is still ahead of the list's own submission, and the copy queue waits only on the mapping queue, so no cycle exists. The prelude's call is under `submitted` | Unchanged, documented |
| Resource and allocator ownership after failure | Before `ExecuteCommandLists`, the jobs, with their staging and the texture `Arc`, drop after revert. The worker's allocator and list are reset at the next batch. After `ExecuteCommandLists`, the jobs are kept alive and `host::fail` ends execution; nothing is reverted or finished | Unchanged (correct), now tested |

**Tests** (in `texture::ahead::tests`, against the production `claim`, `send` and copy-queue workers):

| Test | Kind | What it shows |
| --- | --- | --- |
| `a_claimed_upload_not_yet_registered_is_waited_for` | Deterministic interleaving | With `PENDING` set and nothing registered, `sync_on_queue` and `registered` both block. When the claim is given up they return `Ok(false)` / `None` |
| `a_batch_failing_before_submission_publishes_nothing_and_reverts` | Injected failure before `ExecuteCommandLists`, executed | Never published, reverted to `NONE`, no callback run, texture claimable again; the retry lands |
| `a_batch_failing_after_submission_is_terminal` | Injected `Signal` failure after `ExecuteCommandLists`, child process | Job stays `PENDING` (never reverted or done), and the process ends in the terminal failure naming the batch |

The existing `a_placed_texture_is_filled_ahead_of_the_lists` and `drain_waits_until_then_callbacks_have_run` still pass.

**Mutation check.** Each defect was re-introduced in the remediated tree, and the corresponding test failed every time:

| Mutation | Detected by |
| --- | --- |
| Lossy wrapper in `alias` | `p1_alias_copies_a_source_left_in_mixed_states` |
| Twin sync from the legacy mirror | `a_twin_copy_moves_each_plane_from_its_own_state` |
| Publication before `ExecuteCommandLists` | `a_batch_failing_before_submission_publishes_nothing_and_reverts` |
| Unregistered `PENDING` taken as idle | `a_claimed_upload_not_yet_registered_is_waited_for` |
| Invalid index taken as `ALL` | `p1_an_invalid_subresource_index_is_rejected` |

## Priority 5 — The ten M3D fixtures

| # | Fixture | What it executes | Classification |
| ---: | --- | --- | --- |
| 1 | independent mip levels | `ensure_subresource_state`, prelude, raw copies, readback | Structural (tracker) plus native copies. The readback holds even with wrong barriers on WARP |
| 2 | independent array slices | as 1 | as 1 |
| 3 | COPY → DIRECT dependency | Raw `Signal`/`Wait` on its own queues | **Native D3D12 only.** None of the production relay or ahead code runs |
| 4 | DIRECT → COPY dependency | as 3 | **Native D3D12 only** |
| 5 | same-texture distinct subresources | `ensure_subresource_state` and a raw `CopyTextureRegion` | Structural. Does **not** run the production `copy_texture_region` that P6-C2 changed |
| 6 | partial update | as 1 | Structural plus native copies |
| 7 | depth and stencil planes | `depth_plane_states` (unit) plus a native `ClearDepthStencilView` | Structural unit plus native |
| 8 | repeated closed-list execution | One `HostList` executed twice through the prelude | Executed production path (prelude re-transition) |
| 9 | delayed retirement | `HostList` keeps the `HostTexture` across guest `Release` | Executed production path |
| 10 | unconfirmed fence completion | `Host::confirmed_wait` | Executed production function (unit) |

None of the ten would fail on any of the P1–P4 defects above, which is why this review adds the production-path tests listed per priority. Fixtures 3 and 4 show that WARP honours cross-queue `Wait`, which this review's P3 test relies on, through its control case.

## Release benchmarks

Release mode, WARP, 16 logical CPUs. Each side ran in three independent processes in the order baseline, candidate, remediated, repeated three times, with three repetitions per process: nine per-repetition statistics per cell, medians shown.

The candidate's harness was corrected identically in all three trees (`a28ba60`):
- Its watchdog check was inverted. The child returned at once and the body ran in the parent with no deadline.
- Iterations are now ten times longer: 640, 250 and 160 timed samples.
- The cross-queue throughput window now excludes warmup.

M3D.4, a mixed-state record-and-submit case, is new. It cannot run on the baseline, which has no per-subresource tracking.

| Workload | Baseline `5439e1f` median / P95 µs (reps) | Candidate `e6ed0fb` median / P95 µs (reps) | Remediated median / P95 µs (reps) | Rem / Base median | Rem / Cand median |
| --- | ---: | ---: | ---: | ---: | ---: |
| `M3D.1_whole_transitions_32tex` | 29.5 / 41.9 (9) | 31.9 / 44.1 (9) | 31.8 / 43.8 (9) | 1.08× | 1.00× |
| `M3D.2_direct_submit_8tex_prelude` | 67.8 / 83.7 (9) | 70.2 / 83.0 (9) | 69.8 / 85.4 (9) | 1.03× | 0.99× |
| `M3D.3_copy_to_direct_1mib_xfer` | 718.2 / 875.1 (9) | 718.6 / 875.4 (9) | 720.3 / 875.1 (9) | 1.00× | 1.00× |
| `M3D.4_mixed_record_32tex` | n/a | 27.0 / 30.9 (9) | 27.5 / 34.4 (9) | — | 1.02× |
| `M3D.4_mixed_submit_32tex` | n/a | 74.9 / 88.3 (9) | 75.4 / 90.3 (9) | — | 1.01× |

| Cross-queue throughput | Baseline `5439e1f` | Candidate `e6ed0fb` | Remediated |
| --- | ---: | ---: | ---: |
| `M3D.3` (median of reps, warmup excluded) | 1323.0 MiB/s | 1327.8 MiB/s | 1315.7 MiB/s |

| File | Rows | SHA-256 |
| --- | ---: | --- |
| `base-1.jsonl` | 9 | `0e0400eeee3043357dcff7d4e932f3b4e7539a773e3d807bc7c4ab9c2f02c556` |
| `base-2.jsonl` | 9 | `3787357ad99dbefe1c3d900038d8ae5f193ebe555ee19aa0a5c0547688ebc719` |
| `base-3.jsonl` | 9 | `1e129f58be899b6e020ee193c686b0d116c044cd7fe8248b58033dbdc7a27890` |
| `cand-1.jsonl` | 15 | `76031d959e4d4ecd6a731af3f6432ab62acdf415ad0731e0e241d1c1f038ed71` |
| `cand-2.jsonl` | 15 | `227b257ca32a55db80c450149e23f7f82e218e1aafe284ca1c596ddf2dd77aab` |
| `cand-3.jsonl` | 15 | `dfa9183774d5fc28306c654e10e88ee02f8372ab4d2866fa068d67d77292ff1f` |
| `rem-1.jsonl` | 15 | `c281f1e585d3844fe8eee7686fb5b50fbc41c66c35e381c47f7723e8a226ce71` |
| `rem-2.jsonl` | 15 | `081070d42f54d3d35ffbb96e3e26057a57e0a28e23fc6558cca14f4beaacadd6` |
| `rem-3.jsonl` | 15 | `8d25880bcc8533569127879c8457942191fa704ced3a91a7566e9a78c9d16c33` |

- Whole-resource transitions cost 8 % more than the baseline, about 75 ns per 32-texture pass. Submission with prelude costs 3 % more. Both match the candidate within 1 %, so this is the price of per-subresource tracking, not of this remediation.
- The remediation's per-subresource changes (returned transition vectors, per-subresource twin moves) are within 2 % of the candidate on the mixed-state case.
- The cross-queue workload is native D3D12 (its own queues and fences) and is unchanged at 1.32 GB/s.
- Relay-mode ordering (`QUEUE_ORDER` held from check to `ExecuteCommandLists`) is not exercised by any of these workloads, because the relay is off in synthetic runs. Its cost is one uncontended mutex acquisition per submission and per card send, plus a GPU `Wait` only while a fetch is actually reading.

## Standardized validation

The validated source is `a28ba60e42ce2d1cd7ba885bf246eb1282b10c7a`, run with Rust 1.98.1 and WARP through the serial wrappers (`--test-threads=1`, inherited `VICTORY_*`/`RUST_TEST_*` cleared). Counts come from each run's `report.json`. A test that printed `VICTORY_UNAVAILABLE` counts as unavailable, not passed; no marker line counts are subtracted. *Unique* is the number of distinct `binary::test` names (entered + ignored).

| Suite | Unique | Entered | Executed | Passed | Failed | Ignored | Unavailable | Cargo exit / complete | Report under `target/m1b-reports` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- | --- |
| Default (`tools/test-synthetic.ps1 -TargetDir target/m3dr`) | 1,192 | 1,134 | 1,102 | 1,102 | 0 | 58 | 32 | 0 / true | `1a9b0d62-2e66-43f5-ab32-fe107a79d2f2` |
| All features (`-Diagnostics`) | 1,252 | 1,193 | 1,161 | 1,161 | 0 | 59 | 32 | 0 / true | `3bd04f3c-bac1-436c-ad33-8c1602ab5cc4` |

Against the candidate's report (1,092 and 1,151 executed; 58 and 59 ignored), both suites gained exactly this review's ten tests:
- six in `m3dr_tests`;
- three in `texture::ahead::tests`;
- one in `resource::tests`.

The 32 unavailable cases are identical in both suites:
- 20 SM 6.6 hardware-device cases;
- 4 physical-GPU cases;
- 4 console or PC compiler cases;
- 2 Debug Layer / InfoQueue cases;
- 1 wave-size / row-width case;
- 1 RDNA-card case.

| Check | Result |
| --- | --- |
| `xtask policy` (whole tree) | `asset policy: 393 files ok` |
| Pre-commit policy hook on each review commit | ok |
| `git diff --check 027f133..HEAD` | clean |
| Release benchmark processes (9) | all exited 0 inside the (now effective) 600 s watchdog |

## Reproduction

```powershell
git worktree add --detach ..\vs-m3dr-baseline 5439e1f63841b13186e646e7d553e42b0d10553c
git -C ..\vs-m3dr-baseline cherry-pick -n aae4a34
git worktree add --detach ..\vs-m3dr-candidate e6ed0fb8a77c1237dfb620367f3673185b921d33
# Apply the same benchmark correction as a28ba60 to both (baseline without the M3D.4 mixed case).
$env:VICTORY_D3D12_WARP = '1'
$env:VICTORY_BENCH_JSONL = "$PWD\target\m3dr-bench\run.jsonl"
cargo +1.98.1 test --release --locked -p victory-gpu --lib --target-dir target/m3dr-rel perf_audit::perf_audit_m3d_queue_and_subresource -- --exact --ignored --nocapture --test-threads=1
pwsh -NoProfile -File tools/test-synthetic.ps1 -TargetDir target/m3dr
pwsh -NoProfile -File tools/test-synthetic.ps1 -Diagnostics -TargetDir target/m3dr
cargo +1.98.1 run --locked -p xtask --target-dir target/m3dr-xtask -- policy
git diff --check 027f133..HEAD
```
