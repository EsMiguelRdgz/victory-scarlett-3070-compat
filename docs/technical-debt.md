# Technical debt register

Tracked, non-blocking follow-ups. Each item has an ID, its origin, what is missing, and when it counts as done. To close an item, link the commit that closes it and move the row to **Closed**.

## Open

| ID | Origin | Item | Risk today | Done when |
| --- | --- | --- | --- | --- |
| TD-M3D-1 | M3D-V gate (mutant V2) | Production-path regression for multi-group submission ordering. `m3dv_2` re-implements `submit_locked`'s group loop in the test, so reverting the per-group `QUEUE_ORDER` check (Finding 2) goes unnoticed | Low: more than one group occurs only with `VICTORY_GPU_TIMING` (diagnostics); the code was reviewed correct | A test drives `Host::submit_locked` with more than one group and a pending relay fetch, and fails with Finding 2 reverted |
| TD-M3D-2 | M3D-V gate (mutant V3b) | Production-path regression for competing CAS claims. `m3dv_3b` performs the `NONE → PENDING` CAS itself instead of calling `claim()`, so turning the loser away again goes unnoticed | Low: reviewed correct; a turned-down loser falls back to the list's upload, which `listed()` still orders | Two producers call `ahead::claim` on one texture; the loser receives the winner's `Arc<Job>`; the test fails with the join reverted |
| TD-M3D-3 | M3D-V gate (mutant V3c) | `ClaimGuard` cleanup and panic coverage. Nothing fails when the guard is disarmed | Low: reviewed correct | Tests show that a failed staging and a panic inside `staging()` each leave the copy `LISTED`, wake waiters, and fail with the guard disarmed |
| TD-M3D-4 | M3D-V gate | `ClaimGuard::drop` could use `compare_exchange(PENDING, LISTED)` instead of an unconditional store | None known: the claimant alone owns `PENDING` while the guard is armed | The CAS is in place, or the exclusivity argument is written next to the guard |
| TD-M3D-5 | M3D-V gate | `texture::PICKING` stays `Some(there)` on the claiming thread if `staging()` panics | Low: only a later staging on that thread reads it | `PICKING` is reset by a guard on unwind, with a test |
| TD-M3D-6 | M3D-V gate | A panic between `guard.armed = false` and the push into `ON_THEIR_WAY` would leave `PENDING` with no job (that window holds only an `Arc::new` and a counter update) | Very low: bounded by `REGISTER_TIMEOUT`, after which waiters fall back | The window is closed (registration under the guard) or shown unreachable, with a test |
| TD-M3D-7 | M3D-V gate (relay benchmark) | Optional relay-copy concurrency. With `VICTORY_RELAY_COPY=1` the fetch waits for every direct submission already in flight (about 11× its completion latency behind a 64 MiB copy on WARP). Getting back overlap with flights that cannot write the fetched ranges needs proof that they don't | None for the default configuration: the mode is opt-in and stays disabled by default | A design that orders the fetch only behind writers of its ranges, with regressions and a benchmark showing the latency regained |

## Closed

None yet.
