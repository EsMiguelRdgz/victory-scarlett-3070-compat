# P2 — Physical RTX 3070 lifecycle run 2 (timing pass, protocol amendment)

**Verdict: PASS.**
- All 1,000 lifecycle rounds (5 fresh processes × 200) were numerically exact.
- There was no stop, no device removal and no driver event.
- **Memory showed no sustained growth after round 40.** Local video memory was flat from round 1 to round 199 in every process. Private commit changed by at most 0.3 MiB between round 50 and round 199, and post-release memory was reached and recorded in every process.
- **This pass has no Debug Layer and no GBV coverage** (see "Coverage").

## Protocol amendment

The operator authorized this as a **documented amendment for P2 only**, after physical P2 run 1 (validation pass, report `72d57ee`) stopped on the +512 MiB video-memory budget at round 45. The amendment changes one thing: the pass is `-LifecyclePass timing` instead of `validation`.

Everything else is retained:
- the same frozen worker and supervisor;
- the numerical assertions (exact readback every round, unchanged `REFUSED` / `NORMALIZED`);
- all memory budgets, unchanged: 2 GiB private, +512 MiB local video memory, and 64 MiB private growth after round 50;
- the independent watchdogs: 2 s completion, 300 s process, 10 s heartbeat, 30 min run;
- device-removal monitoring, the 85 °C stop and the driver-event stops.

Nothing was retried.

## Coverage: what this pass does not have

- **No D3D12 Debug Layer.** No API-validation messages exist for these rounds. The `messages / warnings / errors = 0` figures below mean no InfoQueue, not a clean InfoQueue.
- **No GPU-based validation (GBV).** Shader-side resource and descriptor validation was not performed.
- **No DRED.** DRED is enabled only with diagnostics, so a device removal would have been detected (`GetDeviceRemovedReason`) but without breadcrumbs or page-fault data. None occurred.
- **Where that coverage exists for this workload:**
  - P1 run 2 covered the numerical fixtures on this hardware with the Debug Layer, GBV and DRED.
  - P2 run 1 covered rounds 0–44 of this lifecycle with all three: 0 debug-layer messages, all exact.
  - Rounds 45–999 have no debug-layer coverage on hardware.

## Integrity (rechecked before the run)

| Check | Result |
| --- | --- |
| Checkout | `72d57ee…`, clean. `crates/` and `tools/` are identical to source `47a2c8e` |
| Worker | SHA-256 `F97F995C…4A6F78`, matching. The supervisor also verified it under a read lock |
| Supervisor | SHA-256 `bcf7b13c…cf2a54`, matching |
| Adapter (device-only probe) | `10DE:2488`, LUID `0x0000AF11`. The device's LUID matches, and every process logged `software=false` with the same LUID |
| Driver / GPU at start | 610.88. 48 °C, 0–4 % utilization |
| Command | `-Physical -Phases P2 -Rounds 1000 -LifecyclePass timing`, every limit at its default |

## Results

**Every process:**

| Measure | Result |
| --- | --- |
| Rounds | 200 of 200 (0–199), **all exact** |
| Counters | `REFUSED` and `NORMALIZED` unchanged (all zero) |
| Fence | 470 completed, with no completion-timeout stop |
| Duration | loop 0.67–0.73 s, process 1.0 s |

**Memory in MiB.** The five processes agree within 1.5 MiB; ranges are across processes.

| Point | Private | Working set | Peak commit | Local video | Non-local video |
| --- | ---: | ---: | ---: | ---: | ---: |
| Baseline (before the workload) | 97.8–99.3 | 65.3–65.4 | 97.8–99.3 | 12.0 | 23.8 |
| Round 0 | 279.7–281.1 | 96.3–96.4 | 280.1–281.5 | 171.6 | 38.9 |
| Round 1 | — | — | — | **235.6, then flat** | 38.9 |
| Round 50 | 344.1–345.5 | 96.5–96.6 | 344.5–345.9 | 235.6 | 38.9 |
| Round 199 | 344.4–345.5 | 96.6–96.7 | 344.8–345.9 | 235.6 | 38.9 |
| **Post-release** (after 70 retiring submissions) | 340.4–341.5 | 92.9–93.0 | 344.8–345.9 | 205.0 | 30.9 |

- **After round 40.** Local video memory stayed at 235.6 MiB from round 1 to 199 in all five processes, with no 64 MiB steps. Non-local video memory was constant.
- **Sustained growth.** Private commit grew by at most 0.3 MiB from round 50 to round 199 (limit 64 MiB). The working set stayed within 96.3–96.7 MiB.
- **Post-release.** Local video memory fell by 30.6 MiB, and private by about 4 MiB. What remains above baseline is presumably the host device's own persistent allocations (heaps, upload ring, pipeline state); this is not itemized. It is the same in every process and does not grow with rounds.

**Device health, temperature and driver events.**
- No `P1_STOP` and no device removal.
- The GPU peaked at 52 °C and 5 % utilization. External private bytes peaked at 45.6 MiB in the 1 s samples, far below 2 GiB.
- No Display 4101 or `nvlddmkm` errors since the run started, checked by the supervisor and once more afterwards. No worker was left running.

Every abort condition was armed, and none occurred.

## Comparison with physical P2 run 1 (validation pass)

| | Run 1: validation (Debug Layer + GBV + DRED) | Run 2: timing (no diagnostics) |
| --- | --- | --- |
| Rounds completed | 45 (0–44), then stopped | 1,000 (5 × 200) |
| Numerical result | exact through round 44 | exact, all 1,000 |
| Baseline local / private | 16.4 / 153.6 MiB | 12.0 / 98–99 MiB |
| Rounds 1–40, local | 240.1 MiB, flat | 235.6 MiB, flat |
| **After round 40, local** | **+64 MiB per round from round 41 (304 → 496), stopped at 560.1** | **flat at 235.6 to round 199** |
| After round 40, private | +64 MiB per round (618 → 874) | +0.3 MiB at most (round 50 → 199) |
| Post-release | not reached | reached: local 205.0, private 340–341 |
| Debug-layer messages | 0 in the workload | not available |

- **What the comparison shows.** The same worker, rounds and budgets gave 64 MiB-per-round growth after round 40 only with the Debug Layer and GBV enabled. Without them memory is flat through 200 rounds and reaches post-release in every process. Run 1's growth is therefore attributable to the validation layers (GBV instrumentation), **not to the workload or the translation's resource lifetime**. This supports P1 report §3.6, and it is now observed on the RTX 3070, not inferred.
- **What it does not show.** It does not show whether the GBV growth would have plateaued, or how large GBV's instrumentation gets on this hardware.

## Records (local, not committed)

`target/p1-runs/physical-P2-run2-timing/` holds 5 process logs, 5 telemetry CSVs, `supervisor.log` and `summary.json`. The pre-run device probe is `target/p1-preflight/device-probe-p2-timing.txt`.

| File | SHA-256 |
| --- | --- |
| `hashes.txt` (12 files) | `4d03ef9e54691b39018832bc45d90066ea7f51cc4e16f8ab57613695d692cd44` |
| `summary.json` | `914714e2ddbe5482050571f95eadcbed98178009ad613399d0a17328038dd5a0` |
| `supervisor.log` | `44913b2f2d148033993d2524c722bfd8c57741eb293950c090ea657d650c6673` |

## Remaining limitations

- Rounds 45–999 have no Debug Layer, GBV or DRED coverage on hardware.
- GBV's lifecycle memory behaviour past round 45 on the RTX 3070 is unknown.
- The 1,023 MiB WARP transient was not reproduced here: peak commit is ≤ 346 MiB on the RTX 3070 in this pass. Its cause on WARP is still uninvestigated.
- P3 and M2H have not run.
- No source, limit or setting changed.
