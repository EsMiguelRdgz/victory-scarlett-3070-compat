# P1 — Controlled physical RTX 3070 synthetic validation

**Status: preconditions met; corrected harness awaiting operator review. No physical GPU workload has been executed.**

The first attempt (report commit `5aa3161`) was blocked because the D3D12 Debug Layer was missing. The operator has since installed Graphics Tools. This revision covers:
- the rerun P0 preflight;
- the test-only harness that closes the four gaps that report identified;
- its validation on WARP;
- the worker digest for approval.

Sections 4–9 stay empty until an approved run takes place.

## 1. Baseline, harness and worker digest

| | Reference |
| --- | --- |
| Repository | `EsMiguelRdgz/victory-scarlett-3070-compat` (private) |
| Approved baseline | `integration/m2-validated-candidate` at `5900b6a770356c06aeed7100572a7b6574980c82`, tree `f3826f080867b76a038c7f0ec15fb00c69e02d27` (verified) |
| Branch | `claude/p1-physical-synthetic-validation` |
| Harness commits | `23eed1013011df79a67388cb50beb1f95315612b` (tree `d785d6eb9315506ed078028acf0a58300bd67a9a`): the worker source and all tools. `227071c72878129640e974ecbed082fb14d44a1b` adds the supervisor's free-space guard; it changes the supervisor only, so the worker and its digest are unchanged |
| **Worker** | `target/p1-worker/victory_gpu-p1-23eed1013011.exe`: the `victory-gpu` lib test binary, built by `tools/p1/build-worker.ps1` from the clean harness commit with `--features diagnostics`, test (debug) profile, Rust 1.98.1, 32,715,264 bytes |
| **Worker SHA-256** | `60A9136462D298DDA882DA8E9CE2D748747A8F6D6BED1ABB4F819967582B2D0A` |
| Production changes | **None.** See §3.2 for the exact diff |

## 2. Adapter and driver identification

| Property | Value | Source |
| --- | --- | --- |
| Adapter | NVIDIA GeForce RTX 3070, 8,018 MiB dedicated | DXGI `GetDesc1` (device probe) |
| Vendor / device / subsystem / revision | `10DE` / `2488` / `88251043` / 161 (A1) | DXGI `GetDesc1` |
| **LUID** | `0x00000000:0x0000AF11`. It is **confirmed through DXGI**, and the created device's own `GetAdapterLuid` matches it. A LUID holds for one boot only, so the probe must be rerun after any restart | `tools/p1/device-probe.ps1` |
| Other adapter | Microsoft Basic Render Driver (WARP), `1414:008C`, LUID `0x0000C1ED`, software | DXGI |
| Driver | 610.88 (32.0.16.1088) | `nvidia-smi`, WMI |
| OS / D3D12 runtime and SDK layers | Windows 11 Pro 10.0.26300 / `D3D12.dll`, `D3D12Core.dll`, `d3d12SDKLayers.dll` 10.0.26100.9818 | file versions |
| System memory | 31.9 GiB | WMI |

## 3. Preflight results and the corrected harness

### 3.1 P0 preflight (rerun)

| # | Check | Result |
| --- | --- | --- |
| 1 | Commit and tree integrity | **PASS** |
| 2 | Physical adapter by LUID, vendor, device | **PASS.** DXGI and the device agree on `0x0000AF11` (`10DE:2488`) |
| 3 | Driver, Windows build, memory | **PASS** (§2) |
| 4 | Feature capabilities the fixtures depend on | **PASS** (device probe, see the table below) |
| 5 | Graphics Tools, Debug Layer, GBV, DRED, InfoQueue | **PASS.** `D3D12GetDebugInterface`: `ID3D12Debug`, `ID3D12Debug1` (GBV) and `ID3D12Debug3` all `S_OK`. `d3d12SDKLayers.dll` is present. A Debug Layer + GBV device on the RTX 3070 exposes `ID3D12InfoQueue`, **`ID3D12InfoQueue1`** (message callback), `ID3D12DebugDevice1`, `ID3D12DeviceRemovedExtendedData` and `ID3D12Device5` |
| 6 | Device-health and Event Log monitoring | **PASS.** The System log is readable, and the Display 4101 and `nvlddmkm` queries run (none found). The supervisor treats any other query failure as a stop |
| 7 | Watchdogs can terminate the worker | **PASS.** The heartbeat, per-process, in-process and temperature stops were all exercised against the worker in the self-test (§3.4) |
| 8 | Bounds and worker SHA-256 | **PASS** (§1, §3.5) |
| 9 | No substantial unrelated GPU load | **PASS at preflight**: 0–2 % utilization, 47–48 °C. The supervisor re-checks before a physical run (≤ 20 %) |

Capabilities from the device-only probe:

| Capability | RTX 3070 | Relevance |
| --- | --- | --- |
| `ResourceBindingTier` / `ResourceHeapTier` / `TiledResourcesTier` | 3 / 2 / 4 | — |
| `OPTIONS3.CastingFullyTypedFormatSupported` | 1 | I2 (relaxed sRGB cast) |
| `OPTIONS19.AnisoFilterWithPointMipSupported` | 1 | M3E-C C2 anisotropic point-mip runs, rather than being skipped |
| `OPTIONS19.MaxViewDescriptorHeapSize` | 1,000,000 | The host's view-heap probe will be refused twice (§3.3) |
| `TypedUAVLoadAdditionalFormats` | 1 | TD-M3EB-3 |
| Typed UAV load/store: R8G8B8A8_UNORM, R32_FLOAT, R16G16B16A16_FLOAT, R32G32B32A32_FLOAT, **R11G11B10_FLOAT**, R10G10B10A2_UNORM | yes | TD-M3EB-3: R11G11B10_FLOAT typed UAVs are reported as supported. The null-UAV behaviour is still untested |
| R8G8B8A8_UNORM_SRGB typed UAV | no | Expected: sRGB UAVs are not allowed |

The probe created only the device. It created no queue, allocator, list or resource, and submitted nothing. The worker has not run on the physical adapter.

### 3.2 What changed (test-only)

`git diff --stat 5900b6a..23eed10`:

| File | Change |
| --- | --- |
| `crates/victory-gpu/src/p1_probe.rs` (new) | The in-process gate and watchdog: a test-only child of `crate::host` that observes the host's device, fence, submission lock, InfoQueue and adapter |
| `crates/victory-gpu/src/descriptor/p1_tests.rs` (new) | The workloads, all `#[ignore]`, plus one non-ignored test |
| `crates/victory-gpu/src/host.rs`, `descriptor/host.rs` | A 5-line `#[cfg(all(test, windows))]` module declaration each |
| `descriptor/m3ev_tests.rs`, `descriptor/m3ec_tests.rs` | **Visibility only**: `fn` → `pub(super) fn` on the ten reviewed fixture bodies (I1, V2, I2, I3 and six M3E-C), so that the wrappers call them unchanged |
| `tools/p1/supervisor.ps1`, `build-worker.ps1`, `device-probe.ps1` (new) | Supervisor, reproducible worker build, device-only probe |

No production function, constant or data path changed.

### 3.3 The four gaps

**1. Silent WARP substitution is prevented.**
- **Configuration gate.** `p1_probe::config` stops a process *before any device exists* in any of these cases:
  - `VICTORY_D3D12_WARP` is set (a diagnostics build honours it);
  - physical mode lacks `VICTORY_TEST_HARDWARE_GPU=1`;
  - the self-test sets `VICTORY_TEST_HARDWARE_GPU`;
  - a self-test switch appears in physical mode;
  - a limit is raised above its hard value.
- **Adapter gate.** `p1_probe::identity` then refuses a software adapter, and checks the device and LUID (point 2).
- **Unit tests.** `p1_config_refuses_what_would_weaken_the_run` and `p1_identity_refuses_software_and_other_adapters` cover both gates, as does `p1_the_real_software_adapter_is_refused_for_a_physical_run`, which runs on the suite's real WARP adapter.
- **Self-test.** N1 and N2 stop, and their logs show the adapter was never reached.
- **V3 replaced.** M3E-V V3 is not used, because its parent forces `VICTORY_D3D12_WARP=1` on its child. `p1_lifecycle` runs V3's round body in the gated process instead.
- **Process isolation.** The supervisor removes every inherited `VICTORY_*`, `P1_*` and `RUST_TEST_*` variable and sets only the run's own.

**2. Physical adapter identity and LUID.**
- **Before the workload.** `begin` reads DXGI `GetDesc1` of the host's adapter and the device's `GetAdapterLuid`. It requires that the two LUIDs agree, that the adapter is not software, that vendor and device equal the approved `10DE:2488`, and that the LUID equals the approved one passed by the supervisor (`-AdapterLuid`). Otherwise it prints `P1_STOP` and exits, so no fixture code runs. The `P1_ADAPTER` line is logged in every process.
- **Worker digest.** The supervisor opens the worker read-locked (it cannot be replaced while the run is in progress), hashes it, and refuses a digest other than the approved one (verified).

**3. Diagnostic and memory monitoring.**
- **Validation pass (P1, P2).** This pass requires a diagnostics build with `VICTORY_D3D12_DEBUG`, `VICTORY_D3D12_GBV` and `VICTORY_D3D12_DRED`. `begin` requires the InfoQueue, `ID3D12DebugDevice1` and DRED to be present.
- **Message callback.** It registers an **`ID3D12InfoQueue1` message callback**, which sees every message as it is produced. This matters because the host's own `log_messages` drains and clears the queue on submission paths, so a harness that only read the queue would miss errors. Any ERROR or CORRUPTION message stops the run. The test thread also runs with the host's `ASSERT_DEBUG_MESSAGES` set.
- **Creation and probe messages.** `begin` stops on any error stored at device creation. It then runs the host's view-heap limit probe (`descriptor::host::probe_view_limit`) itself, before the workload. That probe finds the largest shader-visible view heap by *attempting* creation, so a capped device refuses the 4,194,304 and 2,097,152 attempts, each with debug-layer error 645. **Only those exact refusals are accepted** (`expected_probe_error`, unit-tested), and each is logged as `P1_DIAG expected_probe_refusal`. This finding is why the allowlist exists: the first self-test stopped on it.
- **GBV evidence.** GBV is requested through the host's existing path. `ID3D12DebugDevice1` reports shader patch mode 2 (guarded validation). The host enables GBV with state tracking disabled, as before.
- **Timing pass (P3).** Diagnostics must be off.
- **Memory, every second (heartbeat) and every lifecycle round:**
  - private commit, working set, peak commit;
  - local and non-local video memory (`QueryVideoMemoryInfo`, per process);
  - limits: +512 MiB local video memory from `begin`, 2 GiB private, and 64 MiB private growth after round 50 (lifecycle).
- **After release.** After the lifecycle loop, the heaps are released. 70 empty submissions then retire buried objects (the host buries releases for 64 submissions), and a `P1_POST_RELEASE` sample is taken.
- **Counters.** `REFUSED` and `sampler::NORMALIZED` are logged at begin and end. The lifecycle stops if they change during a round.
- **Supervisor telemetry.** The supervisor records private bytes and working set from outside every second, and `nvidia-smi` temperature, utilization and adapter memory every 2 s, in a per-process CSV.

**4. Enforceable completion timeouts and independent watchdogs.**

`Host::execute` waits on its fence with `INFINITE` while holding the submission lock, so a stuck GPU shows up as that lock being held. Inside the worker, the watchdog thread runs every 25 ms. It stops the process when:
- the submission lock is held for more than **2 s**, or a signalled fence value stays incomplete for more than 2 s;
- the device is removed (a DRED summary is printed);
- a debug-layer error arrives;
- a memory limit is exceeded;
- the process is older than **300 s**.

The supervisor is a separate process. It kills the worker and starts nothing further when any of these happens:
- no output for **10 s** (the worker prints `P1_HEARTBEAT` every second);
- the process is older than **300 s**, or the run is older than **30 min**;
- external private bytes exceed **2 GiB**;
- a **Display 4101** or **`nvlddmkm` error** event appears since the run started;
- the **GPU temperature is ≥ 85 °C**. This stop is added beyond the protocol and only makes it more restrictive;
- `nvidia-smi` telemetry is lost during a physical run;
- the records drive has less than **2 GiB** free. A run needs 10 GiB free to start. This guard was added in `227071c`, after a transient full disk on D: (§10) broke a suite build; without it, a run could lose its records;
- the outcome is not the expected one.

Failure handling:
- Event Log query failures fail closed.
- An internal error in the supervisor also kills the worker.
- Nothing is ever retried.
- Windows TDR stays at its defaults (read only, no overrides).

Limits can only be lowered. The supervisor's parameter ranges and the probe's `config` both reject higher values (N13).

### 3.4 Validation evidence (WARP; no physical GPU)

**Unit tests.** 7 / 7 `p1_` tests pass (`cargo test --features diagnostics … p1_`):
- configuration refusals;
- identity refusals;
- the probe-message allowlist;
- the real WARP adapter refused for a physical run;
- three pre-existing `m3dr_tests::p1_*` tests, whose names happen to match the filter.

**Self-test.** `supervisor.ps1 -SelfTest -Rounds 1000 -LifecyclePass timing -TimingProcesses 3` against the **frozen worker** `60A91364…`: **PASS, 34 of 34 processes ended exactly as expected.** It ran first with the supervisor at `23eed10` (`target/p1-runs/selftest-23eed10/`, `hashes.txt` SHA-256 `fe0584bcc6303fa2c89d3d0ade1404dd1c375b802c2fdfe3c9d5c8e5d7efaa10`). It was rerun with the final supervisor at `227071c` (`target/p1-runs/selftest-final/`, `hashes.txt` SHA-256 `7044a1fc821087b58b6682001ca161d1d95f288be01c28dd1ed92c1feff2eeec`), with the same outcomes. Neither record is committed. The figures below come from the first run.

| Cases | Expected and observed |
| --- | --- |
| P1 ×10 (I1, V2, I2, I3, six M3E-C), with Debug Layer + GBV + DRED | pass; 0 debug-layer errors and 0 warnings in the workload. I1's process reached fence 8. V2 shows `REFUSED[Format]=1`, which is its designed cross-family control |
| P2 ×5 (5 × 200 = 1,000 rounds, timing pass) | pass. Private memory was 364.9 → 365.6 MiB from round 50 to round 199, local video memory 200.1 MiB, and post-release private memory 349.2 MiB |
| P3 ×3 (timing, `P1_N=2000`) | pass; all eight measurements were emitted |
| N1 `VICTORY_D3D12_WARP=1` | stop before the adapter: "the host would use the software adapter" |
| N2 physical mode without authorization | stop before the adapter |
| N3 submission lock held 4 s | stop: "completion timeout: submission lock held 2021 ms (> 2000 ms)" |
| N4 an ERROR through the InfoQueue | stop: "D3D12 debug layer error" |
| N5 `RemoveDevice` | stop: "device removed (0x887A0005)", with `P1_DRED` lines |
| N6 deliberate numerical mismatch | test failed, run stopped |
| N7 in-process 3 s deadline | stop: "process watchdog: 3 s" |
| N8 heartbeat muted | the supervisor killed it after 10 s |
| N9 supervisor 5 s deadline | killed at 5 s |
| N10, N10b private-bytes limits (64, 340 MiB) | stop, at begin and during a run respectively |
| N11 video memory +1 MiB | stop: "29.6 MiB grew more than 1 MiB" |
| N12 timing pass with the Debug Layer | stop |
| N13 fence limit 2001 ms | stop: "outside 1..=2000" |
| N14 temperature stop at 40 °C | killed: "GPU temperature 47 C" |
| **F1 lifecycle with GBV on (validation pass)** | **stop: local video memory 538.1 MiB grew more than 512 MiB** (§3.6) |

Before starting any process, the supervisor also refuses:
- physical mode without `VICTORY_TEST_HARDWARE_GPU=1`;
- a wrong worker digest;
- a records drive with less free space than required (verified with `-MinFreeStartGiB 1000`).

No worker process was left running.

**Not exercised by the self-test** (code review only):
- the round-50 growth stop;
- the free-space floor during a run;
- a counter change during the lifecycle;
- a real Display 4101 or `nvlddmkm` event, which can't be injected without administrator rights. The query path and its "none found" answer are exercised.

### 3.5 Physical workload inventory and enforced limits (for approval)

| Phase | Processes | Workload | Pass |
| --- | --- | --- | --- |
| P1 | 10 | I1, V2, I2, I3 (M3E-V) and the six M3E-C fixtures (C3 filtering, border, mips, comparison; C2 normalized, anisotropic point-mip). One fixture per fresh process | validation (Debug Layer + GBV + DRED) |
| P2 | 5 | `p1_lifecycle`, 5 × 200 = 1,000 rounds: 16×16×2 RGBA8, upload, SRV + sampler, one dispatch, exact readback, release | `-LifecyclePass` (§3.6) |
| P3 | 3 | `p1_timing`: 20,000 descriptor and sampler creations, 1,000 one-dispatch lists with GPU timestamps, 1,000 allocations and releases, 1,000 fixture rounds | timing (no debug layer) |

Bounds:
- every dispatch is 1 × 1 × 1 thread groups;
- textures are at most 16 × 16, far below 1920 × 1080 and 16 MiB;
- live synthetic resources are well under 64 MiB.

**M2H worker groups are excluded.** Their separately approved worker uses a 5 s fence timeout and no Debug Layer or InfoQueue, and Section 11's more restrictive 2 s and Debug Layer requirements apply. Bringing it into line would be a separate change.

The command, only after approval. The operator sets the variable; the LUID must be re-checked with `tools/p1/device-probe.ps1` after any reboot.

```powershell
$env:VICTORY_TEST_HARDWARE_GPU = '1'
pwsh -NoProfile -File tools/p1/supervisor.ps1 -Worker target/p1-worker/victory_gpu-p1-23eed1013011.exe -WorkerSha256 60A9136462D298DDA882DA8E9CE2D748747A8F6D6BED1ABB4F819967582B2D0A -Physical -AdapterLuid 000000000000AF11 -VendorId 10DE -DeviceId 2488 -Phases P1
```

P2 (`-Phases P2`) and P3 (`-Phases P3`) are run separately, each only after the previous phase passes.

### 3.6 Decisions for the operator

1. **GBV and the +512 MiB budget in P2.** With GBV on, the lifecycle's process-local video memory grows in 64 MiB steps from about round 40 (WARP: 17 → 538 MiB by round 42). Private memory then plateaus: on WARP, V3 with GBV is at 1,473 MiB at round 50 and 1,475 MiB at round 200, against 674 MiB with the Debug Layer alone and 365 MiB with neither. This is GBV's instrumentation memory, not a leak in the workload, but on WARP it exceeds the protocol's budget.
   - With `-LifecyclePass validation` (the protocol's literal reading, and the default), P2 is likely to stop on the budget on the RTX 3070 too. Whether it does there is unknown.
   - With `-LifecyclePass timing`, P2 runs without the Debug Layer, so its memory telemetry is free of GBV overhead, but P2 then has no debug-layer coverage. P1 keeps full coverage either way.
   - No limit is changed either way.
2. **P3 build profile.** The worker is a debug-profile test binary. Its CPU timings (T1 is 1.5 µs on WARP, against 0.3 µs in M3E-V's release bench) are **not comparable** to the M3E-A, M3E-C and M3E-V release measurements. A release-profile worker for P3 would need its own digest and approval.

## 4–9. Executed workloads, results, diagnostics, memory, performance, aborts

**Not yet executed.** These sections will hold the approved run's results.

## 10. Remaining limitations

- **Completion check.** The 2 s check is coarse. Submission-lock hold time includes CPU submission work, so a slow CPU submission could also trigger it; that is the safe direction.
- **In-process watchdog.** It cannot preempt a driver call that never returns. The supervisor (10 s heartbeat, 300 s) and Windows TDR (default 2 s) cover that case.
- **Heartbeat.** It proves the worker process is alive, not that the test thread is making progress. Progress is bounded by the 2 s completion check and the 300 s deadline.
- **GBV.** GBV runs with state tracking disabled (the host's existing setting), so resource-state errors are not reported.
- **DRED.** The summary is minimal: breadcrumb node count, incomplete lists, page-fault VA.
- **Video memory.** It is per-process (`QueryVideoMemoryInfo`). Adapter-wide usage is only recorded (`nvidia-smi`), not limited.
- **Self-test gaps.** The cases in §3.4 marked "not exercised" are reviewed but untested.
- **Transient full disk.** During this work drive D: was briefly full: 0 GiB free, with about 540 GiB released again shortly afterwards by a writer I could not identify. My own build caches account for only about 24 GiB. The full disk broke the first all-features suite build (a `rustc` heap-corruption crash and a PDB write failure); the harness did not cause it. The supervisor now guards the records drive.
- **Unanswered.** The hardware questions of M3E-V §10 and the unresolved 1,023 MiB WARP transient remain open until P2 runs.

## 11. Source and report SHAs

- Harness source: `23eed1013011df79a67388cb50beb1f95315612b` (tree `d785d6eb9315506ed078028acf0a58300bd67a9a`), which is the worker's source; final supervisor `227071c72878129640e974ecbed082fb14d44a1b`.
- Worker: SHA-256 `60A9136462D298DDA882DA8E9CE2D748747A8F6D6BED1ABB4F819967582B2D0A`.
- Report: the branch commit that adds this revision (given in the delivery message).
- Local, uncommitted records:

| File | SHA-256 |
| --- | --- |
| `target/p1-preflight/preflight.txt` (first attempt) | `76ed97b528734eed54cc549e80773f1425eaee69486491f02064db1cdfd1c9ff` |
| `target/p1-preflight/nvidia-smi-q.txt` | `028c823f3e6d9526ce09eca4ffdac7185e5b03303912dca8399c9f63ee30088a` |
| `target/p1-preflight/device-probe.txt` | `996e2796c6c30a1daf9cbb4cfa0113bce16293858b4850c8dc5bbe10e801a913` |
| `target/p1-runs/selftest-23eed10/hashes.txt` (70 files) | `fe0584bcc6303fa2c89d3d0ade1404dd1c375b802c2fdfe3c9d5c8e5d7efaa10` |
| `target/p1-runs/selftest-final/hashes.txt` (70 files) | `7044a1fc821087b58b6682001ca161d1d95f288be01c28dd1ed92c1feff2eeec` |

## 12. Verdict

**Not yet reached.** The preconditions that blocked the first attempt are now met: the Debug Layer, GBV, InfoQueue (with callback) and DRED are verified on the RTX 3070. The corrected harness has been validated on WARP. Execution waits on the operator's review and approval of:
- the harness commits `23eed10` (worker source) and `227071c` (supervisor);
- worker digest `60A91364…2B2D0A`;
- adapter `10DE:2488`, LUID `0x0000AF11`;
- the workload inventory and limits in §3.5;
- the two decisions in §3.6.

## Standardized validation (WARP)

These ran on source `227071c`, which is the worker source `23eed10` plus the supervisor change; the crate is identical. Rust 1.98.1, WARP, serial wrappers (`tools/test-synthetic.ps1`), with counts taken from each run's `report.json`.

| Suite | Unique | Entered | Executed | Passed | Failed | Ignored | Unavailable | Cargo exit / complete |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| Default | 1,248 | 1,171 | 1,139 | 1,139 | 0 | 77 | 32 | 0 / true |
| All features (`-Diagnostics`) | 1,308 | 1,230 | 1,198 | 1,198 | 0 | 78 | 32 | 0 / true |

The integrated baseline at `5900b6a` was 1,135 / 1,194 passed, 59 / 60 ignored and 32 unavailable. Both suites gained exactly the harness's 22 tests:
- **4 passed:** the three `host::p1_probe::tests` and `p1_the_real_software_adapter_is_refused_for_a_physical_run`;
- **18 ignored:** the `#[ignore]` workload and self-test wrappers, which run only under the supervisor.

Unavailable is unchanged. No physical GPU was used; the suites run on WARP.

The first all-features attempt failed to build. `rustc` crashed with `STATUS_HEAP_CORRUPTION`, and `link.exe` failed with LNK1318 (a PDB file-system error) on `victory-hle`. Both happened while drive D: was transiently full (§10). The rerun counted above passed once space was available.

| Check | Result |
| --- | --- |
| Targeted unit tests (`p1_`, diagnostics) | 7 / 7 passed |
| WARP self-test against the frozen worker | 34 / 34 as expected (§3.4) |
| Asset policy (`xtask policy`, after this report) | `asset policy: 425 files ok` |
| `git diff --check 5900b6a..HEAD` | clean |
| Rustfmt (new Rust files) | applied (`--edition 2024`, repository `rustfmt.toml`) |
| Clippy (`-p victory-gpu --lib --tests --features diagnostics`, short format, line numbers stripped) | 82 findings on both `5900b6a` and `23eed10`: the same set, none new |
| Pre-commit policy hook on each commit | ok |

The local reports are `target/m1b-reports/2695f6eb-38eb-4616-acd1-881f5cc0f916` (default) and `target/m1b-reports/2bbed034-6785-4c23-bdd8-62e8412b860a` (all features). They were not committed.
