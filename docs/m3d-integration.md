# M3D integration — queue dependency and per-subresource state

M3D-V is integrated into `integration/m2-validated-candidate`, approved with non-blocking technical debt (`docs/technical-debt.md`, TD-M3D-1 to TD-M3D-7). This report keeps the evidence of the independent integration gate.

## Provenance

| Item | Commit |
| --- | --- |
| Previous approved integration | `5439e1f63841b13186e646e7d553e42b0d10553c` (Merge pull request #9) |
| M3D-R report head | `3d11d83e64ff7a97adb03b0bb00f3ad50429c620` |
| Approved M3D-V source | `c2f35d1e6474a20c39b527969ec5ed2a0f44b9a7` |
| Approved M3D-V report head (reviewed) | `3dc095fac936242d3a5fb8686c49b6684a175680` |
| Integration head branch | `claude/m3d-final-integration` = the reviewed head plus this report, the debt register and the two gate tools |

## Repository ancestry

- The history is linear. `5439e1f` → M3D (`aae4a34`…`027f133`) → M3D-R (`0f3d364`…`3d11d83`) → `c2f35d1` → `3dc095f`. Each commit is an ancestor of the next. `origin/antigravity/m3d-final-validation` resolved to exactly `3dc095f` when fetched.
- `cb769ec`, the head of `m1-compat`, is an ancestor of `5439e1f`, 69 commits behind it. `origin/scarlett-fox` is also an ancestor of `5439e1f`. Neither is the integration branch: milestones #2–#9 were all merged into `integration/m2-validated-candidate`.
- At integration time `integration/m2-validated-candidate` was still at `5439e1f`. Nothing had diverged, so the merge's first parent is the previous integration and no history is rewritten.
- M3D-V (`3d11d83..3dc095f`) changes only `host.rs`, `texture/ahead.rs`, `m3dr_tests.rs` and its report. In the existing M3D-R tests only the arguments of the changed `relay_fetch_on_copy_queue` signature were adapted.
- All five M3D-R mutants are still detected on the reviewed head (below), so the M3D-R fixes are intact.

## What M3D-V changed, and the gate's review

| Finding | Change | Review |
| --- | --- | --- |
| 1. Relay fetch vs direct work already dispatched | `relay_fetch_on_copy_queue`, under `QUEUE_ORDER`, signals a dedicated `direct_sync` fence (one per `RelayFetch`) on the direct queue. The copy queue waits on it, then executes and signals; `(fence, sent)` is published after that | Correct. The values (`sent`) rise monotonically and are scoped to one fence, which only the relay thread signals. No cycle: direct-queue `Wait`s target only the relay fetch fence, the page-mapping fence and the ahead copy fence, and none of those waits on direct-queue progress. Title fence waits are handled on the CPU, not on the host queue. A failure before the copy `Signal` publishes nothing and is terminal. `QUEUE_ORDER` is released before the CPU wait. The fence is a COM clone owned by `RelayFetch` |
| 2. Later submission groups | In `submit_locked`'s group loop, each group `i > 0` takes `QUEUE_ORDER` again, checks for a fetch and calls `pages_ready` before its `ExecuteCommandLists`. The lock is released before `wait_fence_on` | Correct. More than one group occurs only with `VICTORY_GPU_TIMING` (diagnostics) |
| 3. Ahead registration | `REGISTER_TIMEOUT` (2 s) bounds `registered()`. `ClaimGuard` restores `LISTED` and notifies on an early exit or unwind. The CAS loser that sees `Err(PENDING)` joins the winner's job | Correct. A timeout writes nothing, so it cannot corrupt the winner's claim, and its caller falls back to the list's upload, where `listed()` still waits or fails terminally. The guard stores only while the claimant alone owns `PENDING`. Waiters re-check every 5 ms, so a notification is never lost indefinitely |

## Targeted regressions: 26 of 26 pass (WARP, debug, serial)

- `m3dr_tests` (8):
  - `p1_alias_copies_a_source_left_in_mixed_states`
  - `p1_whole_move_of_a_mixed_texture_records_every_subresource`
  - `p1_an_invalid_subresource_index_is_rejected`
  - `p2_twin_copy_moves_follow_the_subresource_states`
  - `p3_a_published_relay_fetch_orders_later_direct_writes`
  - `p3_a_check_racing_a_publication_observes_it`
  - `m3dv_1_relay_fetch_waits_for_previously_dispatched_direct_write`
  - `m3dv_2_multi_group_submission_orders_subsequent_groups_behind_relay_fetch`
- `texture::ahead::tests` (7):
  - `a_placed_texture_is_filled_ahead_of_the_lists`
  - `drain_waits_until_then_callbacks_have_run`
  - `a_claimed_upload_not_yet_registered_is_waited_for`
  - `a_batch_failing_before_submission_publishes_nothing_and_reverts`
  - `a_batch_failing_after_submission_is_terminal`
  - `m3dv_3a_registered_times_out_boundedly_when_pending_never_registers`
  - `m3dv_3b_competing_claim_cas_loser_joins_pending_job`
- `resource::tests::a_twin_copy_moves_each_plane_from_its_own_state` (1).
- `m3d_tests::m3d_1` … `m3d_10` (10).

The 17 the M3D-V brief names are the 8 + 7 above plus the twin test and one fixture. The full set adds the remaining M3D fixtures.

## Mutation check

`tools/m3dv/mutate.ps1` re-introduces each defect, runs its regression under a 240 s watchdog and restores the file. After the run, `git diff --quiet` confirmed the tree matched `3dc095f` exactly.

| Mutant | Result |
| --- | --- |
| V1: Finding 1 reverted (fetch waits only on the landed flights) | **Detected:** `m3dv_1` fails |
| V2: Finding 2 reverted (later groups not re-ordered) | **Not detected:** `m3dv_2` re-implements the group loop in the test instead of running `submit_locked` (TD-M3D-1) |
| V3a: no registration timeout | **Detected:** `m3dv_3a` hangs past the watchdog |
| V3b: CAS loser turned down instead of joining | **Not detected:** `m3dv_3b` performs the CAS itself instead of calling `claim()` (TD-M3D-2) |
| V3c: `ClaimGuard` disarmed | **Not detected:** no test covers the guard (TD-M3D-3) |
| R1–R5: lossy alias transitions, twin sync from the legacy mirror, ahead published before submission, unregistered `PENDING` taken as idle, invalid subresource taken as `ALL` | **All detected** by their M3D-R regressions |

The undetected mutants are coverage debt, not defects: the gate reviewed the three code changes and found them correct.

## Relay-mode benchmark

**Method.** The relay landing path needs `VICTORY_RELAY=1` and a card plan driven by a title, so it cannot be exercised synthetically. The benchmark instead runs the production protocol functions on real WARP queues (source in `tools/m3dv/relay-bench.rs`):

- `base` reproduces the baseline `5439e1f` copy-queue fetch: copy-queue `ExecuteCommandLists` and `Signal`, then a CPU-confirmed wait.
- `m3dv` runs `relay_fetch_on_copy_queue` under `queue_order()`, the same wait, `relay_fetch_done`, and `order_behind_relay_fetch` before each direct submission.

Each fetch is 4 MiB; the busy case puts a 64 MiB direct-queue copy in flight just before the fetch. Release build, 16 logical CPUs, three processes (each under a 900 s watchdog) × three repetitions, 200 operations per point (50 for the busy and pending cases). Each cell is the median of the nine repetitions.

| Measure | Baseline | M3D-V | Ratio |
| --- | ---: | ---: | ---: |
| Time to put the fetch on the queue (p50) | 18.3 µs | 24.8 µs | 1.36× |
| Fetch completion with the direct queue idle (p50 / p95) | 1,300 / 1,493 µs | 1,301 / 1,545 µs | 1.00× / 1.03× |
| Cross-queue throughput (4 MiB fetches, back to back) | 3,187 MiB/s | 3,172 MiB/s | 1.00× |
| Fetch completion with a 64 MiB direct copy in flight (p50 / p95) | 1,549 / 2,547 µs | 16,884 / 17,771 µs | 10.9× / 7.0× |
| Wall time for that copy and the fetch together (p50) | 15.9 ms | 16.9 ms | 1.07× |
| CPU submission latency of a direct list, no fetch pending (p50 / p95) | 19.5 / 26.0 µs | 19.8 / 25.6 µs | 1.02× / 0.98× |
| CPU submission latency, a fetch pending (p50 / p95) | 19.1 / 27.1 µs | 18.5 / 23.3 µs | 0.97× / 0.86× |

**Default versus optional relay modes.**

- With the relay on and `VICTORY_RELAY_COPY` unset (the default), the fetch goes to the direct queue, behind all earlier work, as it always did. M3D-V adds only the uncontended `QUEUE_ORDER` checks: no measurable CPU submission cost, and no change to GPU ordering.
- With `VICTORY_RELAY_COPY=1` (opt-in, off by default and kept off), the copy-queue fetch now waits for direct work already in flight. That is the price of Finding 1's correctness. Its completion grows by that work (about 11× here), while the total for the work plus the fetch grows about 7%. The mode now has the default mode's ordering. Getting back the overlap without the hazard is TD-M3D-7.
- WARP runs queues on CPU threads. These numbers measure ordering and CPU cost on WARP and say nothing about GPU concurrency on physical hardware; nothing here is extrapolated to it.

The raw JSONL files stayed local (`target/m3dv-bench`, not committed). SHA-256:
- `run-1`: `8a51992849965161fd2180e40dd85e76975e6e78f7cc648101457e3346d571f1`
- `run-2`: `2846961a35944ba43a5a09afe38a2a5939bd52239f2d52481f62ecfb40d2109e`
- `run-3`: `bb69289a3980f7cac91e61119a6d3412b4007067343cf85b70864ecb5fcca299`

## Unavailable hardware and capabilities

Thirty-two tests in each suite report `VICTORY_UNAVAILABLE` and are counted apart from passes. The identical set was recorded at M3D-R and is re-recorded for the integrated source below:

| Count | Reason |
| ---: | --- |
| 20 | SM 6.6 hardware device |
| 4 | physical GPU (three need an authorized physical GPU, one `VICTORY_TEST_HARDWARE_GPU=1`) |
| 4 | console or PC shader compiler |
| 2 | D3D12 Debug Layer / `ID3D12InfoQueue` |
| 1 | dispatch with the required wave size and row width |
| 1 | RDNA card |

No physical-GPU workload was run. Because the Debug Layer is unavailable, barrier correctness rests on the structural assertions in the regressions, not on runtime validation.

## Integrated validation

The suites ran on the integration merge built from `5439e1f` and the head branch at `6be764e`, the tree this report commit then extends by this section alone (`git diff` between the validated tree and the integrated one: `docs/m3d-integration.md` only). Rust 1.98.1, WARP, serial wrappers (`--test-threads=1`, inherited `VICTORY_*`/`RUST_TEST_*` cleared), each suite under an independent 90-minute `timeout` watchdog. Counts are from each run's `report.json`. A test that printed `VICTORY_UNAVAILABLE` counts as unavailable, not passed. *Unique* is the number of distinct `binary::test` names.

| Suite | Unique | Entered | Executed | Passed | Failed | Ignored | Unavailable | Cargo exit / complete |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| Default (`tools/test-synthetic.ps1`) | 1,196 | 1,138 | 1,106 | 1,106 | 0 | 58 | 32 | 0 / true |
| All features (`-Diagnostics`) | 1,256 | 1,197 | 1,165 | 1,165 | 0 | 59 | 32 | 0 / true |

These are exactly the counts M3D-V reported (1,106 / 1,165); the integration added no test. Asset policy on the integrated tree: `asset policy: 399 files ok`. `git diff --check 5439e1f..HEAD`: clean. The local reports are `target/m1b-reports/64004d9f-6d1d-4d08-819d-475966b307de` (default) and `target/m1b-reports/388f628a-bc82-4773-b382-b9f772914553` (all features); they were not committed.

## Verdict

**ACCEPT WITH NON-BLOCKING NOTES.**

- No correctness, stability or repository-integrity blocker was found.
- There is no performance regression in the default configuration.
- The opt-in copy-queue relay pays the documented latency for its new ordering.
- Test-coverage and hardening debt is recorded as TD-M3D-1 to TD-M3D-7.
