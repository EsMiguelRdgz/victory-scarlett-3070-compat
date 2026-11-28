# M3C-2V independent scoped synchronization validation

## Review scope

The frozen reference is `ea02c0aabb28372fed139049ad82c7bef12f5182`. The candidate source is `f979649d28f97ff5f5276cb01414385445c8d8fd`. The fetched report head and parent of this remediation is `cf96d5f51cb071ea5267e6ca8d0ec4c0cbcc907f`. The review branch is `codex/m3c2-scoped-validation`.

## Finding decisions

| Priority | Candidate finding | Decision and correction |
| --- | --- | --- |
| 1 | The epoch test sampled allocation history before the native descriptor write. A first submission could start between those operations. A bare index also carries no identity for the recording that reserved it. | **Rejected as an isolation proof.** Before the heap's first submission, writers hold a striped read guard for the entire operation. The first submitter closes this path and drains every stripe before dispatch. Every subsequent mutation uses the normal per-heap gate, including writes to newly allocated or recycled slots. Unrelated heaps stay independent. |
| 1 | Dynamic slots belong to the recorded command stream. | **Accepted with limitations.** Root views and fresh tables record heap ID, offset and length in draw state. Each detached flight owns that state. Reset replaces it, and retirement requires the previous flight's completion. Release detaches the old COM owner under the allocator lock before making the range available. The allocator and its search algorithm are unchanged. Production callers must own the recording while preparing and flushing its tables. |
| 1 | Guest-index clamping alone protects all dynamic descriptors. | **Rejected as a general argument.** The guest count bounds translated guest indexing, while a recorded root table can deliberately address a dynamic slot. Raw twins, per-slot strides, resource holds and direct descriptor writes all participate in publication. After first exposure the gate covers the full heap, independent of the shader index or its access width. |
| 2 | A batch can remember `needs_gate` from preparation until flush. | **Rejected.** Submission can intervene. The candidate also updated stride/twin state during preparation. Deferred work now pins the CPU source heap and records the destination heap identity. Flush validates the destination and publishes the native copies, twin state and strides under one guard. A recording change gets fresh staging if a pending batch still owns the prior heap. Guest SRV/UAV lookups used to construct listed views retain the validated resources during construction. |
| 3 | Failed queue signaling should allow a subsequent producer to proceed immediately. | **Rejected.** Execute may already have handed the list to D3D12. Each referenced gate enters a terminal state before its sender reservation is released. Producers and later sends encountering it follow the runtime failure contract. A nonexistent fence point is never presented as completion. |
| 4 | Per-heap tracking, canonical ordering and bounded waits isolate unrelated work. | **Accepted within the tested scope.** The submission collects every gate recorded when a heap was bound, including switched heaps, then drains them in ID order. A waiting sender stops new admissions. CPU-only copy sources and independent heaps remain available. Actual WARP execution, a native queue hold, and structural concurrency tests cover different parts of this claim. |

### Ownership and interleavings

In `descriptor/host.rs`, `dynamic` reserves a range under the bitmap mutex and `release` clears resource ownership before returning it. Neither operation confers permission to bypass a GPU reader. The remediation removes two per-dynamic-slot atomic arrays (16 bytes per slot on this build). A gate instead has 16 cache-line-aligned writer lanes. Allocation release and reallocation are safe in the recording paths because the recording outlives its CPU writers and its detached submissions. Passing a stale integer slot to an internal method after surrendering that ownership would still be a caller error.

In `host.rs`, a writer rechecks heap exposure while holding its lane. A concurrent first sender either observes the writer's release or waits for it. A writer arriving after that lane was drained sees exposure and takes the ordinary gate. The heap stays exposed for its remaining lifetime. A later recording can therefore submit descriptors from a previous allocation without a new epoch-based exemption. The direct queue's submission lock serializes production senders. Producers wait for the exact native fence outside the gate mutex. The first-exposure drain has a deadline, as do published-fence and admission waits.

In `draw.rs`, table construction owns the destinations through `State::dynamic` and flushes its batch before returning those tables. A detached list retains the state, uploads and host recording. In `list.rs`, reset replaces the guest's owners and leaves the outstanding flight intact. A deferred constant update resolves the owning heap ID and writes under its gate. An exposed heap can consequently stall a new writer targeting an unused slot. This is an intentional cost of bounding protection to a heap without depending on predicted shader access.

## Evidence by execution type

- **Numerical WARP shader.** A closed compute list binds a real view heap and sampler heap. An original shader reads a raw buffer SRV and writes a word to a UAV. A deferred production `make_listed_batched` prepares a replacement SRV. Another recording reuses the thread-local staging path before flush. A private queue fence holds the old dispatch while a concurrent publisher reaches the native completion wait. The first readback must be `0xCAFE0001` and the next must be `0x1234ABCD`. A five-second independent CPU release bounds the queue hold even if publication fails.
- **Same-heap contention and replay.** Two producers write distinct dynamic slots in that same view heap while 32 dispatches reuse one closed recording and alternate `0xCAFE0001` and `0xBEEF0002`. A final asynchronous dispatch reads `0xCAFE0001`. The fixture checks that the view and sampler gates carry the same pending point, the native fence is below it, and a guest reset preserves the allocated slot count. A 30-second parent watchdog bounds the entire child. The shader samples only the SRV. The sampler evidence establishes binding and fence association.
- **Failure injection.** Two child cases call the synchronous and late submission paths with a real empty WARP list. Immediately after native execution, a test seam supplies a signal error. The runtime failure callback observes a terminal gate, zero completion watermark and an untouched deferred completion word. A separate child attempts mutation after the injected signal error and enters the terminal contract. These are injected errors, not spontaneous WARP failures.
- **Structural concurrency.** The first-exposure regression holds a live writer guard while another thread enters submission. It observes closure of the fast path, verifies dispatch has not started, then releases the guard and observes dispatch. The reallocation fixture returns the same offset and verifies it uses regular admission after exposure. Existing cases exercise reverse multi-heap order, competing producers, a bounded drain timeout and retirement.
- **Performance evidence.** The unchanged release benchmark bodies exercise real WARP copies and compute dispatches with unrelated producers. The C workloads measure CPU bookkeeping with synthetic retirement. Their results do not measure GPU retirement time. The release shader benchmark asserts two boundary values plus 120 measured results across both load levels. The inherited harness reports A workloads for three repetitions and C workloads for one.

## Release benchmark comparison

The comparison uses the archived M3C-1R and M3C-2S JSONL files whose SHA-256 hashes match the candidate report. The independent run uses the committed M3C-2V source. The historical binaries were not rebuilt for this comparison. All A rows use the median of the three per-repetition statistics. P95 ratios compare the medians of per-repetition P95 values.

| Unrelated-heap workload | M3C-1R writes/s | M3C-2S writes/s | M3C-2V writes/s | V / baseline |
| --- | ---: | ---: | ---: | ---: |
| A.2b_producer_write_1p_unrelated_heap | 8,444,649 | 8,498,011 | 8,330,593 | 98.6% |
| A.2b_producer_write_2p_unrelated_heap | 11,030,790 | 10,729,896 | 8,975,849 | 81.4% |
| A.2b_producer_write_4p_unrelated_heap | 5,571,923 | 5,632,616 | 5,709,584 | 102.5% |
| A.3_producer_write_4p_unrelated_heap | 5,276,894 | 4,636,933 | 5,257,428 | 99.6% |

| Workload | M3C-1R median / P95 µs | M3C-2S median / P95 µs | M3C-2V median / P95 µs | Median / P95 ratio to baseline |
| --- | ---: | ---: | ---: | ---: |
| A.1_uncontended_null_raw_at | 0.1 / 0.1 | 0.1 / 0.1 | 0.1 / 0.1 | 1.00× / 1.00× |
| A.2a_submit_sync_0p | 1,409.1 / 1,585.7 | 1,416.7 / 1,559.3 | 1,396.3 / 1,594.2 | 0.99× / 1.01× |
| A.2b_submit_sync_1p_unrelated_heap | 1,533.1 / 1,832.4 | 1,325.2 / 1,716.1 | 1,444.5 / 1,706.6 | 0.94× / 0.93× |
| A.2b_submit_sync_2p_unrelated_heap | 1,542.3 / 1,841.2 | 1,382.0 / 1,743.4 | 1,477.2 / 2,299.2 | 0.96× / 1.25× |
| A.2b_submit_sync_4p_unrelated_heap | 1,492.3 / 1,968.4 | 1,523.6 / 2,042.7 | 1,477.6 / 1,947.7 | 0.99× / 0.99× |
| A.3_shader_dispatch_0p_unrelated_heap | 55.5 / 64.1 | 69.6 / 77.2 | 51.0 / 61.1 | 0.92× / 0.95× |
| A.3_shader_dispatch_4p_unrelated_heap | 73.9 / 93.2 | 77.1 / 106.3 | 67.9 / 90.7 | 0.92× / 0.97× |
| C.1_reset_64_closed_lists | 0.5 / 0.7 | 1.7 / 2.7 | 1.8 / 2.7 | 3.60× / 3.86× |
| C.2_delayed_retirement_reset_100x | 0.5 / 0.5 | 0.3 / 0.4 | 0.3 / 0.4 | 0.60× / 0.80× |
| C.2_delayed_retirement_reclaim_100x | 0.6 / 0.6 | 0.9 / 1.0 | 0.8 / 0.9 | 1.33× / 1.50× |

All four throughput cases exceeded 80%. The largest submission median ratio was 0.99× and the largest P95 ratio was 1.25×, against limits of 2× and 3×. The 2-producer copy case had the smallest throughput margin at 81.4%. The earlier development run of the same benchmarks measured 94.7% in that case. These short windows do not establish a guaranteed minimum across machines or longer sessions. All three benchmark children finished within their watchdogs. The deliberate timeout regression exercised its expected terminal path. No unexpected starvation timeouts or numerical mismatches occurred.

The unrelated producer heap in the benchmark has never been submitted. A heap used by an earlier submission remains on the ordinary gate even after completion. Throughput for that distinct workload, very long queues and peak hardware residency remain unmeasured. Bindless indexing and raw-twin boundaries also have source and inherited fixture evidence. The new numerical test reads a native SRV by table and does not numerically exercise every translated index or sample from the sampler heap.

C.1 retained 4,096 dynamic slots after each simulated submission round. C.2 peaked at 128 retained slots. The recorded changes were 9,852 KiB private memory and 5,136 KiB working set in that single C.2 run. These process-wide deltas include the test harness.

| Release JSONL | SHA-256 |
| --- | --- |
| Archived M3C-1R | `456c8c20d33d2a6847c0e4ac9fc7872f0fc3aa8060a4f6647aa7ad2f54c0dd7c` |
| Archived M3C-2S | `08f447c313bac763c7da77e7dd62a227f1a46be19c2aa7f589dc4abf0705345c` |
| M3C-2V (36 rows) | `355a80ca1775dc1e116ddbf27df7986a6f8dbba82a0619600432146fa045bbc1` |

## Workspace and asset policy

Validated source commit **`e8bac15f8016d02dc2273be44e80d25416d88205`**. Rust 1.98.1 ran the locked default and all-feature workspaces serially with WARP. The runner counts entered tests with a capability marker as unavailable. The separate ignored count comes from libtest.

| Suite | Entered | Executed | Passed | Failed | Ignored | Unavailable | Local JSON directory under `target/m1b-reports` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| Default | 1105 | 1073 | 1073 | 0 | 54 | 32 | `43e4dc46-21d9-4f00-beb8-b09d8ce5db78` |
| All features | 1164 | 1132 | 1132 | 0 | 55 | 32 | `11eeaf42-c3ba-45c6-bdf0-7ab732645da6` |

The candidate reported 1,071 default and 1,130 all-feature passes. Both final rosters gained two passing tests. Several existing cases gained more assertions. The 32 unavailable cases comprised 25 physical-adapter or hardware-capability cases, four reference-compiler cases, one wave/row-width case, and two Debug Layer checks. An additional targeted run with the Debug Layer explicitly requested again marked both InfoQueue cases unavailable. Physical execution was outside scope.

The staged source policy check covered all three modified Rust files. The report-stage check passed for this Markdown file, and the whole-tree check passed for all 386 tracked files. Reproduce both stages with the commands below.

## Reproduction

In PowerShell, start from the validated source on this branch. Use a fresh JSONL filename because the benchmark appends rows. The release test runs three ignored benchmark harnesses explicitly. The workspace wrappers clear inherited test overrides and pass `--test-threads=1`.

```powershell
$env:VICTORY_D3D12_WARP='1'
$env:VICTORY_BENCH_TAG='m3c2v-final'
$env:VICTORY_BENCH_JSONL=Join-Path $PWD ('target/m3c2v-' + [guid]::NewGuid() + '.jsonl')
cargo +1.98.1 test --release --locked -p victory-gpu --lib --target-dir target/m3c2v perf_audit -- --ignored --nocapture --test-threads=1
pwsh -NoProfile -File tools/test-synthetic.ps1 -TargetDir target/m3c2v
pwsh -NoProfile -File tools/test-synthetic.ps1 -Diagnostics -TargetDir target/m3c2v
$env:VICTORY_D3D12_DEBUG='1'
cargo +1.98.1 test --locked -p victory-gpu --all-features --lib --target-dir target/m3c2v debug_layer_checks -- --test-threads=1 --nocapture
cargo +1.98.1 run --locked -p xtask --target-dir target/m3c2v -- policy --staged
cargo +1.98.1 run --locked -p xtask --target-dir target/m3c2v -- policy
git log -1 --format=%H origin/codex/m3c2-scoped-validation -- docs/m3c2-scoped-validation.md
```

## Recommendation

Advance the remediated source to independent integration review. The original epoch exemption and failed-signal behavior should stay out of integration. The measured release thresholds and numerical WARP checks passed. Debug Layer coverage and throughput of previously exposed unrelated heaps remain open limitations.
