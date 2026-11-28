# P1 — Controlled physical RTX 3070 synthetic validation

**Verdict: BLOCKED BY PRECONDITIONS.** The mandatory D3D12 Debug Layer is not available on this host. GPU-based validation and the InfoQueue depend on it, so they are unavailable too. The M3E-V Section 11 protocol makes all three mandatory for the first pass. The brief forbids installing components, so the run stopped at preflight:
- no physical GPU workload was submitted;
- no worker was built, hashed or launched;
- no confirmation was requested.

## 1. Baseline and worker digest

| | Reference |
| --- | --- |
| Repository | `EsMiguelRdgz/victory-scarlett-3070-compat` (private) |
| Integration branch | `integration/m2-validated-candidate`, whose remote head is `5900b6a770356c06aeed7100572a7b6574980c82` |
| Approved SHA / tree | `5900b6a770356c06aeed7100572a7b6574980c82` / `f3826f080867b76a038c7f0ec15fb00c69e02d27`, both verified (`git rev-parse`; the worktree checked out clean at this exact commit) |
| Validation branch | `claude/p1-physical-synthetic-validation`, created at the approved SHA |
| Protocol read | `docs/m3e-v-integrated-validation.md` §11, `docs/m3e-v-independent-review.md` (which itself flags this precondition in §6), `docs/technical-debt.md` |
| Worker digest | **Not produced.** The worker was not built because preflight failed before step 8 was reached (see §3) |

## 2. Adapter and driver identification

| Property | Value | Source |
| --- | --- | --- |
| Adapter | NVIDIA GeForce RTX 3070, 8,192 MiB | `Win32_VideoController`, `nvidia-smi` |
| Vendor / device / subsystem | `VEN_10DE` / `DEV_2488` / `SUBSYS_88251043`, rev A1 | PnP hardware ID |
| LUID (this boot) | `0x00000000:0x0000AF11` | `GPU Adapter Memory` counter instances: this is the only instance with dedicated usage, matching `nvidia-smi`'s 1.6 GiB in use. The second instance, `0x0000C1ED`, has 0 bytes and is presumably the Basic Render / WARP adapter. **Not yet confirmed through `IDXGIAdapter::GetDesc1`**: a DXGI probe was not built once the run was blocked |
| Driver | 610.88 (Windows driver version 32.0.16.1088, dated 2026-07-21) | `nvidia-smi`, WMI |
| OS | Windows 11 Pro 10.0.26300 (AtlasOS-modified install) | WMI |
| System memory | 31.9 GiB total, 18.4 GiB free at preflight | WMI |
| D3D12 runtime | `D3D12.dll` / `D3D12Core.dll` 10.0.26100.9818 | file versions |

## 3. Preflight results

| # | Check | Result |
| --- | --- | --- |
| 1 | Commit and tree integrity | **PASS.** SHA and tree are exactly the approved values |
| 2 | Physical adapter by LUID, vendor and device | **PARTIAL.** Vendor, device and subsystem are confirmed. The LUID is identified through performance counters only, with no DXGI confirmation (see §2) |
| 3 | Driver, Windows build, system memory | **PASS** (see §2) |
| 4 | D3D12 feature capabilities for the fixtures | **NOT RUN.** This needs a device-creating probe (`CheckFeatureSupport` for OPTIONS3 relaxed casting, OPTIONS19 anisotropic point-mip, typed UAV formats), which was not run once item 5 failed |
| 5 | Graphics Tools, Debug Layer, GBV, DRED, InfoQueue | **FAIL.** See below |
| 6 | Device-health and Event Log monitoring | **PASS for the Event Log.** The `EventLog` service is running and the System log is readable. The query for source `Display`, event 4101, runs and returns no events in the last 30 days. **PASS for VRAM telemetry:** the `GPU Adapter Memory`, `GPU Process Memory` and `GPU Engine` performance counter sets are present. `GetDeviceRemovedReason` is in every fixture already |
| 7 | Independent watchdogs can terminate the worker | **PASS** for capability: a child process was started and force-terminated, then confirmed exited. No worker existed to test against |
| 8 | Workload bounds and worker SHA-256 | **NOT REACHED** |
| 9 | No substantial unrelated GPU load | **PASS at preflight.** 2 % GPU utilization, 5 % memory controller, 48 °C, 17.7 W. Only ordinary desktop processes hold GPU contexts (shell, browsers, chat and editor apps); there is no game or compute workload |
| — | TDR settings | Read only: no `TdrLevel` / `TdrDelay` / `TdrDdiDelay` overrides, so the Windows defaults apply. Nothing was changed |

**The precondition failure (item 5):**
- `D3D12GetDebugInterface(IID_ID3D12Debug)` returns `0x887A002D`, which is `DXGI_ERROR_SDK_COMPONENT_MISSING`. `%SystemRoot%\System32\d3d12SDKLayers.dll` is absent, and no copy exists in the repository or the user's NuGet cache. The Windows optional feature *Graphics Tools* (`Tools.Graphics.DirectX`) provides it. Its install state could not be queried, because `Get-WindowsCapability` requires elevation, but the missing DLL and the HRESULT are conclusive.
- **Consequences:**
  - The Debug Layer cannot be enabled.
  - GPU-based validation (`ID3D12Debug1::SetEnableGPUBasedValidation`) needs the layer, so it is unavailable.
  - The InfoQueue (`ID3D12InfoQueue`, which the host queries only after `EnableDebugLayer` succeeds) does not exist, so the "drain after each fixture" stop condition cannot be evaluated.
- `D3D12GetDebugInterface(IID_ID3D12DeviceRemovedExtendedDataSettings)` returns `S_OK`, so **DRED is available**.

The brief prohibits installing components and changing the OS, so this cannot be fixed here.

## 4. Executed workloads

**None.** No I1, V2, I2, I3, M3E-C sampler or M2H worker workload was submitted to the physical adapter. Nothing ran on WARP as a substitute.

## 5. Numerical correctness results

Not applicable: nothing was executed.

## 6. Device-health and diagnostic results

The only device interaction was the two `D3D12GetDebugInterface` probes; no device was created. The Event Log shows no Display 4101 (TDR) events in the preceding 30 days.

## 7. Memory telemetry

Not applicable to a workload. At preflight, the RTX 3070 had 1.6 GiB of 8 GiB dedicated memory in use by the desktop session. This figure would be the pre-run reference for the +512 MiB video-memory budget.

## 8. Synthetic performance measurements

None. P3 requires P1 and P2 to succeed first.

## 9. Abort conditions encountered

There was no runtime abort. The run stopped on a precondition failure, which the brief requires: "If mandatory diagnostics are unavailable, stop and report the exact precondition failure." There is no automatic retry and no fallback to WARP.

## 10. Remaining limitations and items to resolve before a rerun

**Operator action needed (outside this agent's permissions).** Install the Windows optional feature *Graphics Tools* (Settings → System → Optional features, or elevated `DISM /Online /Add-Capability /CapabilityName:Tools.Graphics.DirectX~~~~0.0.1.0`). Afterwards, `D3D12GetDebugInterface(IID_ID3D12Debug)` should return `S_OK`. AtlasOS may have removed or blocked optional features, and whether it allows this install is not known.

**Harness gaps found while reading the integrated code.** These would need test-only work, with no production changes, before an approved run:
- **Adapter pinning.** Under `VICTORY_TEST_HARDWARE_GPU=1` the host calls `D3D12CreateDevice(None, …)`, the default adapter, not a named LUID (`host.rs`, `create`). A worker must assert that `GetAdapterLuid()` equals the approved LUID and that the adapter is not the software adapter before its first submission.
- **Silent WARP substitution in V3.** The Debug Layer, GBV and DRED are enabled only in `diagnostics` builds (`VICTORY_D3D12_DEBUG`, `VICTORY_D3D12_GBV`, `VICTORY_D3D12_DRED`). In such a build, the V3 fixture's parent hard-sets `VICTORY_D3D12_WARP=1` for its child (`m3ev_tests.rs`). So in pass 1 the stability child would run on **WARP**, not the RTX 3070. V3 cannot be used as-is for pass 1, and a physical lifecycle fixture is needed: the same rounds, plus a per-round `QueryVideoMemoryInfo` sample, a heartbeat line per round, and the adapter assertion.
- **InfoQueue drain.** No fixture drains the InfoQueue. A post-fixture check in the same process is needed.
- **Fence timeout.** `Host::execute` and several host waits use `WaitForSingleObject(…, INFINITE)`. The protocol's 2 s fence timeout therefore cannot be enforced inside the worker. It can only be enforced by the supervisor's heartbeat and Windows' default TDR (2 s). This must be stated in the run's safety limits, or enforced by a test-side bounded wait.
- **GBV mode.** The host enables GBV with `D3D12_GPU_BASED_VALIDATION_FLAGS_DISABLE_STATE_TRACKING`, so resource-state errors would not be reported even with GBV on.
- **Hardware lease.** `hardware_gpu::acquire` requires `--exact` and `--test-threads=1` and takes a machine-wide lock. The supervisor must launch one exact test per process, which fits the fresh-process batch rule.

The hardware-dependent questions listed in M3E-V §10 remain unanswered: TD-M3EB-3, relaxed casts, OPTIONS19, TD-M3EA-4, TD-M3D-7, and the unresolved 1,023 MiB WARP transient.

## 11. Exact source and report SHAs

- **Source:** `5900b6a770356c06aeed7100572a7b6574980c82`, tree `f3826f080867b76a038c7f0ec15fb00c69e02d27`. No source changes were made on this branch.
- **Report:** the `claude/p1-physical-synthetic-validation` commit that adds this file (its SHA is given in the delivery message).
- **Raw preflight logs** (kept locally under `target/p1-preflight/`, not committed, because they contain machine-identifying details such as the PnP instance path and the process list):
  - `preflight.txt`: `76ed97b528734eed54cc549e80773f1425eaee69486491f02064db1cdfd1c9ff`
  - `nvidia-smi-q.txt`: `028c823f3e6d9526ce09eca4ffdac7185e5b03303912dca8399c9f63ee30088a`

## 12. Final verdict

**BLOCKED BY PRECONDITIONS.** The D3D12 Debug Layer is missing (`DXGI_ERROR_SDK_COMPONENT_MISSING`), so GPU-based validation and the InfoQueue are missing too, and all three are mandatory under Section 11. No physical workload was executed. No hardware correctness, stability or performance claim is made.

A rerun needs:
- Graphics Tools installed by the operator;
- the §10 harness gaps resolved and reviewed;
- a new worker digest;
- the operator's confirmation of the adapter, SHA, digest, workload inventory and limits, which the brief requires before execution.
