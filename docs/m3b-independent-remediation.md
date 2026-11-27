# M3B-R independent synchronization review

Recommend the corrected source for integration review. Reject P5-2 as delivered at the incoming tip. The synchronous caller could publish guest-visible effects after an unconfirmed submission. The remediation uses the runtime's fatal GPU error contract. Functional coverage is serial WARP plus CPU ownership tests. Debug Layer coverage is reported separately below.

## Revisions

| Revision | Git commit |
|---|---|
| Integration base | `4e3bf499c8e14fe1cb68b48bec626b4b47e841d1` |
| M3A audit read for this review | `6dbc5d9c9cae10ed52577ce61e170f59d374cf8a` |
| P5-1 | `5bc9263ef9d1374e8cee7ab00a9167a0657b1330` |
| P5-2 | `6204a5af0ee636c8fbecbf18041e34769b96e922` |
| P5-3 | `c4d8f96beb68277812f8dce5a86f2ab2032e3bfd` |
| P3-1 and P3-S1 | `a0af74271bdf7b0bbfc794cc554540e3aef12c5f` |
| Reviewed M3B tip and report | `c5c01f2064bc20eed9e7611e813ead7be4b792b7` |
| Validated remediation source, parent of this report | `5f43072cbc07a188c363d4fdda691ad216460d54` |

## Decisions and evidence

**P5-2, synchronous completion. Accepted after correction.** At the incoming tip, `Host::submit` guarded only `FINISHED.store` and `bury` with `all_waited`. The remaining statements could merge readbacks, release card ranges, copy to guest memory, and execute deferred writes. Its synchronous return is normally `None`, which carries no error. Both synchronous entry points discarded it. In `queue.rs::execute`, control then reached `tables_done` and `release_held(false)`.

A signal failure or unconfirmed fence now enters `host.rs::fail` before another group, timestamp readback or completion work. `Host::confirmed_wait` queries the fence itself and rejects the device-removal sentinel. The normal synchronous path publishes `FINISHED` and calls `bury` after its readbacks and writes. Additional readback submissions on the host and relay fetch queues check their own fence before consuming data. The HLE handler in `modules/d3d12x.rs::host_gpu_failed` logs the fatal error and terminates the process. The fallback aborts. This keeps resources owned throughout failure reporting and prevents a successful return into descriptor release or allocator recycling.

The regression creates a guest queue, allocator, closed list and real writable completion word. It enters `queue::execute` with split waits disabled, submits to WARP, and injects an unconfirmed wait at the production host wait boundary. Only the registered fatal handler can produce the expected child exit. It asserts that the completion word and `FINISHED` are still zero. Suppression, normal return and a stuck child have distinct outcomes. The injection models missing confirmation even if WARP has already completed. It does not simulate a kernel hang. Descriptor release and allocator reuse on this call are excluded by control flow. Their internal counts were not instrumented.

**P5-2, late settlement and helper. Accepted after correction.** Previously `settle` cleared the write ranges and list count before waiting. Its recovery restored the item vector, added a flight count in place of the list count, and returned normally. The helper could retry indefinitely or proceed after device removal. Settlement now retains the original items, list tally, written ranges and target while waiting under the submission lock. Producers can append a signal or write during that wait. On success only the original prefix is drained. On failure the settling flag is cleared and the fatal contract runs. The helper terminates before landing or draining queues on an unconfirmed wait. The relay rejects a removed fence before calculating its landable prefix and checks its wait result.

Two child cases enter the actual settlement and helper functions with a seeded flight containing two closed host lists, a written range, an ordered completion write and a guest fence whose caller reference has been released. Each fatal handler verifies list ownership, order, range, target, settling flag, empty landed list, original fence value and untouched destination. Flight construction is a fixture. The wait branches and bookkeeper are production code. Relay removal and auxiliary readback failures were reviewed at source level.

**P5-1. Accepted after correction.** A full prelude cache used to pass the allocator to generic `retire`, which uses logical submission numbers plus queued work. Those numbers do not identify the host queue fence point. Overflow now stays in the prelude pool until the singleton direct fence confirms its own point. The cache limit applies to reusable entries. Pending entries can temporarily exceed it. Pool trimming checks that fence even when invoked by `bury`. Attached preludes check their last use before reset. Repeated list occurrences that need distinct preludes get separate slots, and diagnostic per-list groups record their own fence points.

The existing WARP gate test checks allocator identity before and after queue completion. An isolated zero-capacity pool test advances logical burial to its maximum with the direct point outstanding, checks the entry still exists, then signals that point on its isolated fence and verifies reclamation even with logical burial zero. This second test controls a fence point without submitting work on that allocator. Timing-group and repeated-list tagging were inspected in source.

**P5-3. Accepted after correction.** Queue Wait and Signal reject null at their API boundary. `FenceRef` now represents a nonzero address, retains on construction and clone, and releases on drop. The job-joining code moves vectors from Run or Joined directly, eliminating the fake null Wait. Source review traced Held Wait/Signal, Job Wait/Signal, the independently cloned readiness snapshot, Joined signals, and Late signals through ordinary settlement and relay. The held-queue test checks both null HRESULTs and reference balance after drain. Another test releases the caller reference, executes plain and joined signals, observes the wait snapshot on both sides of the threshold, then verifies the final reference count reaches zero. The late-failure fixture separately observes its retained fence.

**P3-1. Accepted for the reviewed recording paths.** An owned COM pointer keeps the native interface alive. A `HostTexture` can also own tile bookkeeping. The list now pins the exact allocation by native identity until reset, including a UAV barrier's colour twin. The list copy, readback, resolve and clear paths that acquire native textures use the same retention. A transition already retains its state-tracked allocation. The barrier fixture translates both endpoints of an aliasing barrier, checks native identities, records a UAV barrier, releases both guest textures and independent strong references, executes on WARP, and observes the list's pins released on reset.

**P3-S1. Accepted for the reviewed eviction paths.** `hosted` clones the allocation while holding `Hosted::made`. For the main texture its Arc bridges the interval through acquisition of an owned COM pointer. Idle, freed and unmapped eviction acquire the same mutex. The incoming ownership checks covered only the main texture. The shared predicate now also checks the twin, its colour and optional plane owners. In the deterministic worker-thread regression, the real idle removal operation uses zero age thresholds. It refuses eviction while the recording thread holds the returned native handle and succeeds after release. That interleaving was executed for a main texture. Twin and plane eligibility were verified in source.

**Debug Layer. Incoming assertion requires further evidence.** The incoming tests skipped the assertion when the device lacked an InfoQueue. One compared stored message counts across a submit that can drain the queue. A dedicated test now requires successful pre-device layer enablement and an InfoQueue. It monitors error/corruption messages during the functional cases, including the normal submission log drain. An unavailable capability emits the shared marker. With diagnostics and `VICTORY_D3D12_DEBUG=1` explicitly enabled, the targeted WARP run emitted `VICTORY_UNAVAILABLE: enabled D3D12 Debug Layer and InfoQueue required`. This machine provided no clean debug-message assertion.

## Validation

| Serial workspace suite | Executed | Passed | Failed | Ignored | Unavailable |
|---|---:|---:|---:|---:|---:|
| Default | 1042 | 1042 | 0 | 51 | 31 |
| All features | 1101 | 1101 | 0 | 52 | 31 |

Both final reports completed 17 harnesses. The incoming comparison is the supplied M3B baseline. Each configuration gained four passes (overflow, late failure, concurrent eviction and queued fence ownership) and one unavailable Debug Layer case. The synchronous queue regression replaced the old hand-applied completion check. The other 30 unavailable cases and the ignored tests are excluded from executed counts. Final report directories under `target/m1b-reports` are `cd4f91e8-188f-45f2-9eb9-679bd951a22c` and `55219dc9-4696-49f8-959c-efe813bf5cdf`.

Two earlier development runs (`0a0c24a5-8745-4224-9d78-49353a2e1cdb` and `6579de69-5897-46cd-9f34-f27c6a9ff2d7`) ended with incomplete GPU harnesses. The trial fixture submitted an aliasing barrier between independently allocated textures. Both GPU test processes exited with Windows status `0xc0000409`. The status alone does not establish the underlying driver cause. The corrected fixture checks both translated alias endpoints structurally and executes the valid UAV operation. Execution with two genuinely overlapping placed resources remains unverified. [Microsoft D3D12 aliasing barrier requirements](https://learn.microsoft.com/en-us/windows/win32/api/d3d12/ns-d3d12-d3d12_resource_aliasing_barrier)

Use PowerShell 7 from the isolated worktree. Rust 1.98.1 reported host `x86_64-pc-windows-msvc`. The suite wrapper clears inherited validation overrides, selects WARP, runs locked workspace targets and requests one libtest thread. The fatal-path children explicitly select WARP and have a 30-second watchdog. Validation used original synthetic inputs. No physical GPU workload, proprietary software, system configuration change or merge was part of this review.

```powershell
$env:CARGO_BUILD_JOBS = '4'
pwsh -NoProfile -File tools/test-synthetic.ps1 -TargetDir target/m3br
pwsh -NoProfile -File tools/test-synthetic.ps1 -TargetDir target/m3br -Diagnostics
$env:VICTORY_D3D12_WARP = '1'
$env:VICTORY_D3D12_DEBUG = '1'
cargo +1.98.1 test --locked --workspace --all-features -p victory-gpu --lib --target-dir target/m3br host::batch::debug_layer_checks_barriers_and_prelude -- --exact --test-threads=1 --nocapture
cargo +1.98.1 run --locked -p xtask --target-dir target/m3br -- policy --staged
cargo +1.98.1 run --locked -p xtask --target-dir target/m3br -- policy
```

The six staged source files passed the allowlist, as did all 377 tracked files at the source commit. The report is the only subsequent change. The review covers the requested M3B changes. Other M3A findings, including cross-queue resource dependencies, remain separate work.
