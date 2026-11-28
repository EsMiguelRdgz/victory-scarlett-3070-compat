# M3C-2R independent descriptor lifetime remediation

## Review target

The frozen reference is `ea02c0aabb28372fed139049ad82c7bef12f5182`. Git ancestry and the fetched remote branch put the candidate at `bea17d3e4f6a6b6a12b72e420e0a2075128a344e`. The source reviewed and tested here is `bb928a6e8d1bd012358844be7341db986d6166ab`, a direct child of the candidate. The report is a separate commit on `codex/m3c2-independent-remediation`. The command below returns its full object ID from the review ref.

```powershell
git log -1 --format=%H origin/codex/m3c2-independent-remediation -- docs/m3c2-independent-remediation.md
```

## Finding decisions

| Candidate change | Decision on remediated source | Evidence |
| --- | --- | --- |
| Alignment fixture `f9126f7` | Accepted | The fixture controls its input alignment and passes in the workspace suites. |
| P2-1 allocator release and recording epoch, `89ce753` | Accepted after correction | The old release published free slots before dropping their prior COM references. `HostHeap::release` now removes each owner under the allocator mutex, updates the bitmap and free count, then retires the detached resources outside the critical section. The contention fixture blocks detachment of a real WARP allocation and checks slot visibility and ownership before and after reuse. |
| P2-2 repeated execution, `7cebd83` | Accepted with limitations | Sharing the closed recording through an Arc preserves its instructions but also shares mutable staging. The previous occurrence now lands before the next refresh. A batch containing the same host list repeatedly runs each occurrence in order under one submission lock. `detach_parts` preserves repeated wait-bearing segments. The numerical fixture covers synchronous duplicates and separate late submissions. Multiple guest value-wait cuts and optional relay configurations have source-level coverage here. |
| P2-3 memo invalidation, `53b0975` | Accepted after correction | Bind, root-view, fresh-table and entry memos use the generation observed at construction. An invalidation during construction cannot bless stale work with a newer generation. A stale fresh-table range remains owned by its earlier draws. Entry memo hits are restricted to constant views. The removed optimization compared unowned guest and host addresses. The regression invalidates between begin and end and exercises cut replay. |
| P2-4 descriptor synchronization, `2747814` | Accepted with limitations | A flight snapshot alone leaves a race before queue dispatch and omits synchronous readers. Both direct submission paths now exclude active descriptor publishers across execution and fence publication. Producers check that exact native fence before writing. The deferred write-watch scan remains an optimization. Internal mirror, remake, flip, null, raw, constant and batched copy paths participate. The slow mirror resolves current guest bytes under its per-slot lock. Two independent concurrency fixtures cover producer exclusion and stale mirror ordering. |
| P2-5 heap identity, `07f1ce5` | Accepted after correction | Bound and borrowed guest heaps have retained references. Deferred buffer passes use the stable guest heap ID. Pending and ready flips use a host heap ID, a recording ID stable until reset, and a single claim per registration. Destruction prunes registrations and a weak lifetime check prevents later callbacks from repopulating a dead heap. Tests exercise stale heap IDs and cancellation of a previously observed flip. |
| P3-2 RTV/DSV generation, `89157ca` | Accepted after correction | Registry membership alone did not pin a resource between lookup and use. Lookup acquires a nonzero guest reference under the registry read lock. Final release unregisters before exclusive destruction. Recording retains the native texture including tile ownership. Cut replay rebuilds host views from saved allocations and descriptions. Typed nulls preserve their format. Tests rotate the generation on a live allocation, check final-owner destruction and overwrite a CPU RTV before cut replay. |
| P1-4 CPU staging heap | Accepted with limitations | Source inspection found a synchronous CPU copy source. GPU-visible destination publication and the direct-write fallback still require the submission gate. No independent driver-level staging allocation benchmark was taken. |

## Submission and lifetime audit

| Storage or operation | Owner and reuse boundary |
| --- | --- |
| Uploads, mapped refresh inputs and scratch | The guest recording and detached flights share the recording and upload owners. A recording tracks its last logical submission. Reuse settles the prior flight before `card_steps` or another CPU refresh can overwrite staging that submission still reads. Distinct recordings can remain in flight. |
| Readbacks and completion writes | The flight owns detached lists, execution order, card plan and readback ranges. Bottom-of-pipe writes enter the ordered completion line. Synchronous execution copies back after confirmation. Repeated execution waits for CPU landing as well as native completion. |
| Deferred operations | CPU refresh callbacks belong to the closed recording and run on each use. Submission-specific work taken by `card_steps` belongs to the flight. Cancellation or execution of a pending texture publication consumes its own registration once. |
| Direct allocator and prelude | Each live host recording owns its direct allocator. Recycling requires exclusive Arc ownership and confirmed completion. The existing prelude retirement path uses its direct fence point. Both synchronous and late submission mark the prelude they actually send. |
| Descriptors and textures | Draw state retains each distinct bound heap for the recording. Rebinding targets retains the currently bound guest resources, and each recorded host list independently pins its native target allocations. Reset of a guest list with an outstanding detached owner leaves the old recording intact. |

`host.rs` implements submission, landing, the publication gate and prelude retirement. `list.rs` implements detachment, recycling and numerical replay. `descriptor.rs` and `descriptor/host.rs` implement guest record validation, host slot ownership, producer synchronization and deferred publication. `object.rs` and `resource.rs` coordinate registry removal with final release. `draw.rs` implements memo and target replay changes. Existing unconfirmed-wait, prelude, fence ownership, runtime failure and eviction regressions remain in the workspace suites.

## Regression evidence

- **Numerical WARP execution.** One guest recording performed a native four-byte `CopyBufferRegion` four times. Its mapped upload supplied `0x12340001` through `0x12340004`. Prior readbacks observed at the four preparation boundaries were `0, 0x12340001, 0x12340002, 0x12340003`. A guest reset preceded final settlement. The last CPU readback equalled `0x12340004`. The parent terminates the fixture child after 30 seconds.
- **Fence and thread ordering.** Two CPU producers held publication open. One producer leaving could not admit dispatch. A subsequent writer waited across an intermediate native WARP fence value and resumed at the registered target. This fixture signals an isolated fence from the CPU and has a 30-second child watchdog. The separate numerical fixture exercises actual queue dispatch.
- **Delayed writer.** A channel pauses the real sampler mirror after it observes the first record. A second producer publishes a different sampler. Releasing the delayed writer leaves the host slot keyed to the second record. Its coordination waits are bounded.
- **Ownership and structure.** Slot contention, flip cancellation, generation rotation, typed-null cut replay and memo invalidation inspect actual production state. The typed-null regression checks the recorded format after the original CPU slot changes from format 28 to 87. None of these assertions measures rendered pixel values.
- **Limits.** The gate is global to the direct device, so it may delay a writer targeting an unrelated heap. A pending native fence wait has a 60-second deadline and enters the runtime failure contract on failure. The test suite does not establish a fairness or throughput bound across arbitrary producers. Guest-provided source memory still requires valid caller lifetime and synchronization for direct memory writes outside the descriptor API. No general-purpose workload or physical-adapter performance estimate follows from these fixtures.

## Reproduction

Run from the isolated source checkout using PowerShell 7. Each synthetic wrapper invocation clears inherited test overrides, selects WARP, and uses one libtest thread. Run the commands sequentially. The private build directory keeps prior executables and builds separate.

```powershell
cargo +1.98.1 check --locked --workspace --tests --all-features --target-dir target/m3c2r
pwsh -NoProfile -File tools/test-synthetic.ps1 -TargetDir target/m3c2r
pwsh -NoProfile -File tools/test-synthetic.ps1 -Diagnostics -TargetDir target/m3c2r
$env:VICTORY_D3D12_WARP = '1'
$env:VICTORY_D3D12_DEBUG = '1'
cargo +1.98.1 test --locked -p victory-gpu --lib --all-features --target-dir target/m3c2r debug_layer_checks -- --nocapture --test-threads=1
cargo +1.98.1 run --locked -p xtask --target-dir target/m3c2r -- policy --staged
cargo +1.98.1 run --locked -p xtask --target-dir target/m3c2r -- policy
git diff --check
```

## Final validation

Rust 1.98.1 (`48a229cea`) completed the locked all-features workspace test build. The following are observations from the committed source. The comparison uses the candidate report as its baseline.

| Configuration | Entered | Executed | Passed | Failed | Ignored | Unavailable | Passed delta |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Default | 1095 | 1063 | 1063 | 0 | 51 | 32 | +5 |
| All features | 1154 | 1122 | 1122 | 0 | 52 | 32 | +5 |

Five new cases account for the pass delta. Both runs had the same unavailable roster. The runner classifies tests that emit a capability marker separately from executed assertions and libtest ignores.

| Unavailable capability | Tests |
| --- | ---: |
| Debug Layer and InfoQueue | 2 |
| Physical adapter, authorization or hardware shader capability | 25 |
| Reference compiler | 4 |
| Wave size and dispatch row width | 1 |

With WARP and the Debug Layer explicitly requested, both dedicated debug checks emitted the InfoQueue capability marker again. The session ran software workloads only. No physical-device or debug-layer assertion is credited.

### Costs and retention

| Debug-profile sample | 1,000 release/reacquire pairs | 10,000 uncontended writer admissions |
| --- | ---: | ---: |
| Default | 272.9µs | 700.1µs |
| All features | 358.2µs | 669.2µs |

These are single wall-clock samples with a ready fence and free capacity. An exploratory default run that repeatedly searched a nearly full heap took 17.32 seconds for 1,000 pairs. Occupancy changes the meaning of the benchmark. The structural lifetime fixture retained exactly four reserved slots through recycle and reset, and recovered all four after the final detached owner retired. It also observed two distinct host recordings across that reset. Peak working set, driver allocations and contended end-to-end latency were not measured.

### Local evidence

The build directory contains complete Cargo output and the per-test JSON roster for each run. SHA-256 below identifies the original JSON files.

| Run | Directory under `target/m1b-reports` | report.json SHA-256 |
| --- | --- | --- |
| Default | `2d7bb59f-3a12-4925-ae6f-e1f35872b3ae` | `ceca4554882e704dae444c9890df7e6299dbacd466c579e59e198909bddf5dab` |
| All features | `7cc306ec-87f9-46a8-a835-1e5b89bb32e3` | `02d44b0e56fc530c3d191b38dddce4af63fc536bb87ba42bf05646915182730e` |

The source passed the staged asset-policy check for seven files and the whole-tree check for 381 tracked files. The report commit adds only this Markdown file. Git whitespace validation passed.

## Integration recommendation

Submit this branch for independent integration review. The observed software results support the lifetime and synchronization corrections. Review the global admission gate under sustained contention and the cost of retaining old heaps and ranges across long-lived closed recordings before making performance claims. A Debug Layer run on a suitably equipped machine remains outstanding.
