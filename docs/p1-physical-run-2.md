# P1 — Physical RTX 3070 run 2 (P1-R fixture)

**Verdict: PASS.** All 10 numerical fixtures passed on the RTX 3070 with the Debug Layer, GBV and DRED on. There were no debug-layer errors or warnings in any workload, no stops, no device removal and no driver events. The revised C2 fixture is **accepted**. **Exact reference conformance is 32 of 36.** All four deviations are `0x55` (anisotropic, linear mips) at quarter LODs.

## Authorization and integrity (rechecked before the run)

| Check | Result |
| --- | --- |
| Source | `47a2c8e75d0ae977ecd8a23aa7877ef3690dd1b2` (tree `b7c45ff5…`). The checkout is at report `f084dce2…`, which differs from the source only in `docs/`. Clean, and equal to the remote |
| Worker | `victory_gpu-p1-47a2c8e75d0a.exe`, SHA-256 `F97F995C…4A6F78`, matching. The supervisor also verified it under a read lock |
| Supervisor | last changed in `227071c`, SHA-256 `bcf7b13c…cf2a54`, matching |
| Adapter (device-only probe) | index 0 `10DE:2488`, RTX 3070, LUID `0x0000AF11`. The device's LUID matches, `software=false` |
| Diagnostics | `ID3D12Debug1` + GBV, `InfoQueue1`, `DebugDevice1`, DRED all present. `AnisoFilterWithPointMipSupported=1` |
| Driver / GPU at start | 610.88, unchanged. 48 °C, 11 % utilization, 1.6 GiB in use. 555 GiB free on the records drive |

Authorized scope: P1 only, with no retries. P2, P3 and M2H were not run.

## P1 results (validation pass: Debug Layer + GBV + DRED)

Every process logged `P1_ADAPTER 10DE:2488 luid=…AF11 software=false` and registered the InfoQueue callback. Each one accepted exactly the two expected view-heap probe refusals (20 in all) and nothing else.

| # | Fixture | Result | Fence | Debug-layer messages | Counters |
| --- | --- | --- | ---: | ---: | --- |
| 1 | M3E-V I1 | pass | 8 | 0 | — |
| 2 | M3E-V V2 | pass | 5 | 0 | `REFUSED[Format]` +1, its designed control |
| 3 | M3E-V I2 | pass | 3 | 0 | — |
| 4 | M3E-V I3 | pass | 2 | 0 | — |
| 5 | M3E-C C3 filtering and addressing | pass | 8 | 0 | — |
| 6 | M3E-C C3 border colour | pass | 3 | 0 | — |
| 7 | M3E-C C3 mips, LOD bounds, bias | pass | 11 | 0 | — |
| 8 | M3E-C C3 comparison and reduction | pass | 6 | 0 | — |
| 9 | M3E-C C2 out-of-range normalized | pass | 9 | 0 | `NORMALIZED` `[2,1,2,1,2]`, as designed |
| 10 | M3E-C C2 anisotropic (P1-R) | **pass** | 13 | 0 | — |

## C2: all 36 `M3EC_C2_OBS` observations

Each row gives the value got / the D3D11.3 reference. **✗** marks a deviation from the reference. Level `m` holds `m + 1`.

| Call | `0x54` aniso, point mip | `0x55` aniso, linear mip | `0x15` trilinear | `0x01` point min/mag, linear mip |
| --- | --- | --- | --- | --- |
| SampleLevel 0.25 (quarter) | 1 / 1 | **1 / 1.25 ✗** | 1.25 / 1.25 | 1.25 / 1.25 |
| SampleLevel 1.75 (quarter) | 3 / 3 | **3 / 2.75 ✗** | 2.75 / 2.75 | 2.75 / 2.75 |
| SampleLevel 0.5 (midpoint) | 2 / 2 | 1.5 / 1.5 | 1.5 / 1.5 | 1.5 / 1.5 |
| SampleLevel 1.5 (midpoint) | 3 / 3 | 2.5 / 2.5 | 2.5 / 2.5 | 2.5 / 2.5 |
| SampleLevel 1.0 | 2 / 2 | 2 / 2 | 2 / 2 | 2 / 2 |
| SampleGrad isotropic 0.25 | 1 / 1 | **1 / 1.25 ✗** | 1.25 / 1.25 | 1.25 / 1.25 |
| SampleGrad isotropic 1.75 | 3 / 3 | **3 / 2.75 ✗** | 2.75 / 2.75 | 2.75 / 2.75 |
| SampleGrad 8:1 footprint | 1 / 1 | 1 / 1 | 4 / 4 | 4 / 4 |
| min/mag, u 0.4375 | 22.5 / 22.5 | 22.5 / 22.5 | 22.5 / 22.5 | 20 / 20 |

### Fixture acceptance vs reference conformance

- **Fixture acceptance: pass.** Every selection check holds:
  - `0x54` returns exact levels (midpoints 2 and 3), so it is a point-mip filter;
  - `0x55`, `0x15` and `0x01` blend at the midpoints (1.5 and 2.5), so they are linear-mip filters;
  - the 8:1 footprint gives 1 for both anisotropic filters and 4 for both non-anisotropic ones;
  - min/mag gives 22.5 for linear and 20 for point.
  
  The four filters are told apart as designed. The quarter-LOD values of `0x55` lie within their adjacent-level bounds, so the reference observations are recorded, not failed.
- **Reference conformance: 32 of 36.** The deviations are confined to `0x55` at quarter LODs, with both explicit LOD (`SampleLevel`) and derivative LOD (`SampleGrad`). Each returned the **nearer level** (1 at 0.25, 3 at 1.75), with a delta of ±0.25.

### What the observations establish

- The RTX 3070 **blends mips under anisotropic filtering**, and blends exactly at the midpoint, but returns the nearer level at a quarter fraction. This is consistent with a **narrowed blend band** around the midpoint. D3D11.3 §7.18.10 says LOD snapping violates the spec, so this is a deviation from the reference arithmetic.
- It is **specific to the anisotropic linear-mip filter**. `0x15` (standard trilinear) and `0x01` conform exactly at the same LODs.
- It does **not depend on explicit vs derivative LOD**.
- It does **not indicate a translation defect**. The filter selected for each description behaves as its class requires. Run 1's failure (`0x55`, LOD 0.25, 1.0 vs 1.25) is reproduced exactly and is now characterized.
- **Not established:** whether the band comes from NVIDIA's trilinear or anisotropic sample optimization, its exact width, and whether it changes with driver settings. No driver setting was read or changed.

## Device health, memory and abort conditions

- **Health.** No `P1_STOP`, no device removal, and 0 debug-layer errors or warnings in any workload. No Display 4101 or `nvlddmkm` events occurred since the run started (checked by the supervisor, and once more afterwards). The GPU peaked at 52 °C and 10 % utilization. Processes took 0.9–1.6 s; the whole run took 12 s.
- **Memory** (per process, at the fixture's end): private 276–471 MiB, peak commit ≤ 633 MiB, local video memory 17.6–209.6 MiB. C2 peaked at **240.2 MiB** local, against a limit of begin + 512 MiB. All values are within the limits (2 GiB private, +512 MiB local).
- **Abort conditions.** None of these occurred: numerical mismatch, device removal, debug-layer error, completion timeout, watchdog, heartbeat, memory budget, driver event, temperature, free space. Nothing was retried.

## Records (local, not committed)

`target/p1-runs/physical-P1-run2/` holds 10 process logs (with every `M3EC_C2_OBS` line), 10 telemetry CSVs, `supervisor.log` and `summary.json`. The pre-run device probe is `target/p1-preflight/device-probe-run2.txt`.

| File | SHA-256 |
| --- | --- |
| `hashes.txt` (22 files) | `11f8ef881f2d70c3d9da39d68a8b17a3cc175360e15698a1cc67bedb59bf80aa` |
| `summary.json` | `6d2da890ba48b8a9a774b57feb7eb4bba0a5129cf3b5977e54128ef71e202dcc` |
| `supervisor.log` | `1da9a1c5f7c52357918c3b15d81323f92ded5d03d66f91911922e8aa76b245b5` |

## Remaining limitations

- Evidence covers the synthetic fixtures only.
- The `0x55` quarter-LOD deviation is characterized but its mechanism is unconfirmed.
- P2 (lifecycle and GBV memory, including the P1 report's §3.6 decisions), P3 and M2H have not run.
- No source changed for this run.
