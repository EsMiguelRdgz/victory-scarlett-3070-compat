# P2 — Physical RTX 3070 lifecycle run 1 (validation pass)

**Verdict: FAIL (budget stop).** P2 stopped in its first process, during round 45 of 200. The cause was the protocol's local video-memory budget: local video memory reached 560.1 MiB, more than 512 MiB above the 16.4 MiB at begin. The supervisor started no further process and nothing was retried.
- Rounds 0–44 were numerically exact.
- The device stayed healthy, with no debug-layer errors or warnings in the workload and no driver events.
- The stop reproduces on hardware what the P1 report (§3.6) predicted from WARP: GBV's instrumentation memory exceeds the +512 MiB budget in the lifecycle.

## Authorization and integrity (rechecked before the run)

| Check | Result |
| --- | --- |
| Checkout | report `8f16b348…`, clean and equal to the remote. `crates/` and `tools/` are identical to source `47a2c8e` |
| Worker | `victory_gpu-p1-47a2c8e75d0a.exe`, SHA-256 `F97F995C…4A6F78`, matching. The supervisor also verified it under a read lock |
| Supervisor | SHA-256 `bcf7b13c…cf2a54` (`227071c`), matching |
| Adapter (device-only probe) | `10DE:2488`, RTX 3070, LUID `0x0000AF11`. The device's LUID matches, `software=false` |
| Diagnostics | `ID3D12Debug1` + GBV, `InfoQueue1`, `DebugDevice1`, DRED all present |
| Driver / GPU at start | 610.88, unchanged. 48 °C, 2–5 % utilization. 555 GiB free on the records drive |
| Command | `-Physical -Phases P2 -Rounds 1000 -LifecyclePass validation` (5 × 200 rounds planned). Every limit was at its default |

Authorized scope: P2 only. P3 and M2H were not run.

## Process 1 (`p1_lifecycle`, 200 rounds planned)

**Gate.**
- `P1_CONFIG mode=Physical pass=Validation`, and `P1_ADAPTER 10DE:2488 luid=…AF11 software=false`.
- Debug Layer on, InfoQueue1 callback registered, `DebugDevice1` and DRED present.
- GBV patch mode 2 (guarded validation).
- The two expected view-heap probe refusals (id 645) and nothing else.
- Device creation reported only the runtime's informational message that GBV is enabled (severity 4, id 1016).

**Each round** does the following, and stops at the first deviation:
- 16×16×2 RGBA8 texture, with level 1 uploaded;
- SRV and point/clamp sampler made by `make_at`;
- one 1×1×1 dispatch;
- **exact readback**, then a check that `REFUSED` and `NORMALIZED` are unchanged;
- release.

| Measure | Result |
| --- | --- |
| Numerical correctness | **Rounds 0–44: all exact** (45 `P1_ROUND` lines, each written only after an exact readback and unchanged counters). Round 45 was interrupted by the stop |
| Debug layer / InfoQueue during the workload | **0 messages, 0 warnings, 0 errors** (both heartbeats, and the callback saw nothing) |
| At process exit (after `P1_STOP`) | the runtime's live-object report only: 108 severity-2 lines (id 0, "Process is terminating", 105 live objects). This is expected after a forced exit with live objects, as in P1 run 1 |
| Device health | no device removal and no `P1_DRED`. The stop was the memory budget |
| Fence completion | 39 fences completed by the 1 s heartbeat, with no completion-timeout stop (2 s limit). The fence value at the stop is not logged |
| Duration | 2.0 s |

**Memory, per round** (in-process, MiB):

| Round | Private | Working set | Peak commit | Local video | Non-local video |
| ---: | ---: | ---: | ---: | ---: | ---: |
| baseline (before the device's workload) | 153.6 | 118.7 | 153.6 | 16.4 | 60.3 |
| 0 | 552.6 | 377.4 | 554.6 | 176.1 | 140.0 |
| 1–40 | 616.9–618.2 | 377.5–379.3 | 619.7–620.6 | **240.1, flat** | 140.0 |
| 41 | 682.7 | 379.7 | 683.0 | 304.1 | 140.0 |
| 42 | 746.9 | 379.8 | 747.3 | 368.1 | 140.0 |
| 43 | 810.4 | 379.7 | 812.5 | 432.1 | 140.0 |
| 44 | 873.9 | 379.2 | 874.9 | 496.1 | 140.0 |
| stop (round 45) | — | — | — | **560.1 > 16.4 + 512** | — |

- **Pattern.** From round 41, local video memory and private commit each grow by exactly **64 MiB per round**, while the working set stays flat. This matches the WARP finding (64 MiB steps from about round 40). It is consistent with GBV instrumentation allocations rather than with the workload's own resources, which are a few KiB per round and are released each round.
- **Not observed.** Whether the growth would plateau below the limit, as private memory did on WARP at about 1.47 GiB, could not be observed: the budget stop came first.
- **External telemetry.** The supervisor recorded 618.0 MiB private and 378.7 MiB working set externally.
- **Not reached.** The 2 GiB private limit and the round-50 growth check were not reached.
- **Post-release memory: not reached.** Release, retirement and `P1_POST_RELEASE` run only after the loop completes.

**Temperature and driver events.**
- `nvidia-smi` read 48 °C, 1 % utilization and 1,586 MiB adapter memory. With a 2 s cadence, the 2 s process yielded one sample.
- No Display 4101 or `nvlddmkm` errors since the run started, checked by the supervisor and once more afterwards.
- No worker process was left running.

## Abort conditions

| Condition | Occurred |
| --- | --- |
| **Local video-memory budget (+512 MiB)** | **yes.** The run was stopped by the in-process watchdog, and the supervisor started nothing further |
| Numerical mismatch | no (rounds 0–44 exact) |
| Device removal | no |
| Debug-layer error | no |
| Completion timeout / watchdog / heartbeat / deadline | no |
| Private bytes (2 GiB) | no |
| Driver event / temperature / free space | no |

## Interpretation and the decision it returns to the operator

On the RTX 3070, as on WARP, **P2 in the validation pass cannot complete under the +512 MiB budget**. The growth starts at about round 41 and goes in 64 MiB steps, the signature of GBV instrumentation. No evidence here points to a workload leak:
- the first 40 rounds are flat;
- each round reads back exactly;
- the counters are unchanged;
- the working set is flat.

That conclusion is an inference, not proven. The post-release measurement that would confirm it was not reached.

P1 report §3.6 left this to the operator. No limit was changed, GBV was not disabled, and nothing was retried. Options for a separately authorized run:
1. **`-LifecyclePass timing`.** P2 runs without the Debug Layer and GBV, giving memory telemetry free of GBV overhead (WARP: 365 MiB, flat) and reaching post-release. It loses debug-layer coverage in P2; P1 already has it.
2. **Keep the validation pass with a different video-memory budget.** This would be a protocol change, which only the operator can make.

## Records (local, not committed)

`target/p1-runs/physical-P2-run1/` holds the process log, the telemetry CSV, `supervisor.log` and `summary.json`. The pre-run device probe is `target/p1-preflight/device-probe-p2.txt`.

| File | SHA-256 |
| --- | --- |
| `hashes.txt` (4 files) | `50790831125257d197be7cb736b5e13463af0407a778aa174bb704b44ea898bd` |
| `summary.json` | `55ed941deb02251c3d14879ad31a5754b0fc8b3678e654589eb3070022f5b79c` |
| `supervisor.log` | `416ebcc047047daca720b3de9f85a18b3c12333b828bd6bed039ce4bc56e9588` |

## Remaining limitations

- Post-release memory and rounds 45–999 are unmeasured on hardware.
- Whether the GBV growth plateaus on the RTX 3070 is unknown.
- The 1,023 MiB WARP transient is still not investigated on hardware.
- P3 and M2H have not run.
- No source, limit or setting changed for this run.
