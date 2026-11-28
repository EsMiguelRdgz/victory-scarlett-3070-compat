# P1 — Physical RTX 3070 run 1

**Verdict: FAIL.** P1 stopped on a numerical mismatch in one hardware-dependent sampler fixture, and P2 was not executed. The other 9 of 10 numerical fixtures passed exactly on the RTX 3070, with the Debug Layer, GBV and DRED on and no debug-layer errors. The device stayed healthy and no driver events occurred.

## Authorization and integrity

The operator authorized the run in chat for:
- the frozen worker, SHA-256 `60A9136462D298DDA882DA8E9CE2D748747A8F6D6BED1ABB4F819967582B2D0A`;
- supervisor `227071c` and report `064e861`;
- the RTX 3070, `10DE:2488`, LUID `0x0000AF11`;
- P1 first, then P2 with the validation pass (GBV on) only if P1 passes;
- P3 and M2H deferred.

These were rechecked immediately before the run:

| Check | Result |
| --- | --- |
| Branch head and supervisor | `064e861`, with `tools/p1/supervisor.ps1` last changed in `227071c`; the tree is clean |
| Worker digest | `60A91364…2B2D0A`, matching. The supervisor also verified it under a read lock |
| Adapter | Device probe: index 0 `10DE:2488` RTX 3070, LUID `0x0000AF11`, and the device's LUID matches |
| Diagnostics | `ID3D12Debug1`, `InfoQueue1` and DRED are present |
| GPU before the run | 47 °C, 1–2 % utilization, 1.6 GiB in use |

## P1: numerical correctness (validation pass: Debug Layer + GBV + DRED)

Every process passed the gate before its fixture ran:
- `P1_ADAPTER` showed `10DE:2488`, LUID `0x0000AF11`, `software=false`;
- the InfoQueue callback was registered;
- the host's view-heap probe was refused twice, as predicted (4,194,304 and 2,097,152 descriptors against the 3070's limit of 1,000,000); these are the only accepted errors.

| # | Fixture | Result | Fence | Debug-layer messages | `REFUSED` |
| --- | --- | --- | ---: | ---: | --- |
| 1 | M3E-V I1: array level, typeless view, samplers | pass (exact) | 8 | 0 | none |
| 2 | M3E-V V2: normalized views through `make_at` | pass (exact) | 5 | 0 | `Format` +1, its designed control |
| 3 | M3E-V I2: sRGB view of UNORM | pass (≤ 1e-3) | 3 | 0 | none |
| 4 | M3E-V I3: UAV write, then SRV read | pass (exact) | 2 | 0 | none |
| 5 | M3E-C C3 filtering and addressing | pass | 8 | 0 | none |
| 6 | M3E-C C3 border colour | pass | 3 | 0 | none |
| 7 | M3E-C C3 mip selection, LOD bounds, bias | pass | 11 | 0 | none |
| 8 | M3E-C C3 comparison and reduction | pass | 6 | 0 | none |
| 9 | M3E-C C2 out-of-range samplers normalized | pass | 9 | 0 | none |
| 10 | M3E-C C2 anisotropic point-mip | **FAIL** | — | 0 errors | — |

**The failure.** In `c2_anisotropic_point_mip_selects_the_nearest_level` (`m3ec_tests.rs`), the assertion *anisotropic, linear mips, call 0* failed: **got 1.0, want 1.25 (±0.0157)**.
- The fixture's point-mip half passed before it: the 3070 reports `AnisoFilterWithPointMipSupported=1`, and the nearest level was selected.
- The failure is in the fixture's linear-mip comparison case. An anisotropic sampler with linear mips, sampled at explicit LOD 0.25 between level 0 (value 1) and level 1 (value 2), returned level 0's value. The expected 1.25 is a trilinear blend that WARP produces.
- D3D12 leaves anisotropic filtering implementation-defined, and drivers may optimize the mip blend under anisotropy. So this is a **hardware-dependent difference in the fixture's expectation**. It is not yet shown to be a defect in the sampler translation, and it is not classified as either here.
- It needs analysis before any rerun: whether the 3070 blends mips under anisotropic filtering at all with an explicit LOD, and whether the expectation or the tolerance should depend on the hardware.

**Device health.** No `P1_STOP` from the in-process watchdog in any process, and no device removal. There were 0 debug-layer errors or warnings in the workloads; the only warnings are the runtime's live-object report at process exit. No Display 4101 or `nvlddmkm` events occurred. The GPU stayed at 47–51 °C and ≤ 4 % utilization. Each process ran for 0.9–1.4 s.

**Memory** (per process, at the fixture's end): private 275–467 MiB, peak commit ≤ 618 MiB, local video memory 17.6–209.5 MiB, non-local 68 MiB. All are within the limits (2 GiB private, +512 MiB local).

## P2 and P3

- **P2** was **not executed**, because the authorization required P1 to pass. No GBV memory-budget result exists for the 3070 yet.
- **P3** and **M2H** were deferred, as instructed.

## Abort conditions

| Condition | Occurred |
| --- | --- |
| Numerical mismatch (process 10) | yes. The supervisor stopped the run, there was no retry, and diagnostics stayed on |
| Device removal | no |
| Debug-layer error | no |
| Completion timeout | no |
| Watchdog or heartbeat | no |
| Memory budget | no |
| Driver event | no |
| Temperature | no |

## Records (local, not committed)

`target/p1-runs/physical-P1/` holds 10 process logs, 10 telemetry CSVs, `supervisor.log` and `summary.json`.

| File | SHA-256 |
| --- | --- |
| `hashes.txt` | `90eb2bcf63c42e71b050aa23789d31a292d238faa216975356735bcd09b69d32` |
| `summary.json` | `e91046d2b7ed99919b59ef85580ccd8deaebcb2c98db11d8505c541f12ee5d6a` |
| `supervisor.log` | `380c286d6e81e15155d99afcaadfe9d932f9b0eb7ce7a860242213d8bed5d42b` |

The pre-run device probe is in `target/p1-preflight/device-probe-run.txt`.

## Remaining limitations

- Evidence covers these synthetic fixtures only, with nothing about title workloads.
- C2's anisotropic linear-mip behaviour is unresolved.
- P2 (lifecycle and GBV memory) has not run, so the 1,023 MiB WARP transient is still not investigated on hardware.
- P3 has not run.
- No source changed for this run. Source `23eed10` (worker) / `227071c` (supervisor).
