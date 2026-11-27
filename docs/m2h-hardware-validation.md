# M2H hardware-validation preparation

**Ready for owner review.** The worker completed seven synthetic case groups on WARP. Physical validation requires separate approval for the worker digest, physical adapter and session. Base revision `71672c3fab117009e19e1a82b6d8459dee035fe4` includes PR #4. The new device selection, measurements and dispatch path compile only into shader tests.

## Reproduce the WARP run

Run from this worktree in PowerShell 7 on Windows with Rust 1.98.1 and the Windows SDK DXIL validator installed.

```powershell
pwsh -NoProfile -File tools/test-m2h.ps1
pwsh -NoProfile -File tools/test-synthetic.ps1 -TargetDir target/m2h-workspace
```

The first command builds the locked shader library test in `target/m2h`, obtains its executable from Cargo and launches one isolated worker. It clears inherited graphics and test overrides. It requires one exact libtest pass, all seven expected case names, and zero unavailable or stop markers. Each invocation creates a new directory under `target/m2h` containing the worker digest, raw metrics and libtest result. The second command runs the default workspace suite serially on WARP. Its normal discovery leaves the two session entry points ignored.

## Numerical matrix

Each group runs once, then repeats five times on the same device and queue. Every round checks actual readbacks.

| Group | Numerical oracle |
| --- | --- |
| Scalar shift/add and SCC | Seven instruction/input combinations check the low result and overflow flag, including intermediate shift overflow. |
| Signed and unsigned min/max and SCC | Nine combinations cover strict comparisons, a tie and negative operands. Check both the selected value and SCC. |
| FP16 to signed integer | Nine input encodings cover both NaN signs, both infinities, negative zero, fractions and maximum finite magnitudes. NaNs yield zero, infinities saturate, and fractions truncate toward zero. |
| FP16 rounding | Inspect emitted IR with nearest rounding disabled and enabled. Execute the enabled variant. Check packed result `0x42024202` and mixed low half `0x4202`. |
| Samplers and resources | Point and linear sampling give packed halves `0x44004200` and `0x42004000`. At 64×64, 512×512 and 1920×1080 compare every copied texel byte with the generated pattern. Exercise an sRGB-to-sRGB copy and UNORM-to-sRGB copies within compatible BGRX/BGRA families. Compare sampled red and green to the CPU sRGB curve within 0.001. Selecting the missing X8 alpha into red and explicitly forcing one on the stored-alpha stand-in must both give half `0x3c00` exactly. |
| 3D texture offsets | Signed Z and mixed XYZ offsets sample the generated volume at values 37, 5 and 50. |
| Explicit array LOD | Compare all four gathered components at the selected mip and slice to `[32, 33, 31, 30]`. |

The worker shares the seven numerical M2A fixture bodies and their DXIL checks. Its added resource cases exercise D3D12 copy and SRV semantics on the same device. The workspace suite separately exercises the production format-selection and missing-alpha view helpers with the existing GPU fixtures. The worker's forced-one SRV directly exercises the resulting mapping. Arbitrary cross-format conversion and rendering performance are outside this matrix.

## Safety limits

| Gate | Enforced behavior |
| --- | --- |
| Adapter and workload isolation | WARP uses explicit DXGI software enumeration and verifies the software flag. Physical mode requires the authorization variable, an exact single-thread worker invocation, and the existing machine-wide workload lease. It opens the supplied LUID and checks vendor 10DE, supplied PCI device ID, exact RTX 3070 description and hardware flag. Both modes verify the created device LUID before queue creation. One direct queue handles one submission at a time. |
| Allocation and budget | Before each committed resource, count the adapter-reported allocation size, including staging and readback, against a 512 MiB per-submission plan with a 4 MiB allowance for small supporting objects. Require current process local usage plus the accumulated plan to stay below 70% of the current budget. Stop at 80% current usage, a missing local budget, telemetry failure or allocation failure. Local and nonlocal DXGI samples are logged once per second. Driver-private allocations are visible only to the extent reported by DXGI. |
| System commit | Compute available system commit from the Windows commit limit, charge and page size. Require at least 25 GiB before creating the physical device. Sample once per second. Two consecutive samples below 5 GiB latch a graceful stop at the next safe boundary. A sample below 2 GiB terminates the worker immediately. Allocation and submission gates also check the emergency threshold. |
| Deadlines and failure | The worker watchdog covers setup and each case group at 60 seconds and the session at ten minutes. The parent independently bounds the worker at ten minutes. Register a fence event before submission, bound the wait to five seconds, and independently watch the in-flight deadline. Check device removal and the completed fence value before readback. A mismatch or API error ends the run. The runner makes one attempt. |

## Timing evidence and limitations

The worker records first and repeat translation time from IR construction through shader emission, excluding DXIL validation. It separately times compute PSO creation after root-signature creation, CPU submission through queue signal, CPU fence wait, and dispatch execution using two queue timestamps and the queue frequency. Five repeat samples yield median and nearest-rank p95 for each submission index within a group. The first pass measures the first translation of that fixture in the worker. OS and driver caches retain their existing state. GPU timestamps bracket the compute dispatch only. The large texture tiers validate copies and sampling and do not establish full-frame throughput.

WARP evidence directory `target/m2h/ac7356ca-d088-4f9e-901c-05a087122146`. Worker SHA-256 `dcb07cb7775de9da53cdcb8e3e7cd439f47c4ad427dae604077cc96d1400685f`. The exact worker passed in 4.96 seconds with 150 completed submissions, 54 complete texture readbacks, 48 translation measurements and 42 PSO measurements. Maximum planned allocation was 37,683,200 bytes. The Microsoft Basic Render Driver reported vendor/device `1414:008c`, verified LUID `000000000000c079`, SM 6.6, a 4–4 wave range, mesh tier 10 and fully typed casting support. The worker also logged per-format sampling and typed UAV flags. For the array LOD case, repeat dispatch median/p95 were 853.0/939.6 µs and CPU submission median/p95 were 255.6/272.9 µs. These are software-renderer measurements.

The default workspace run completed all 17 harnesses with **1,032 passed, 0 failed, 50 ignored and 30 unavailable**. Local report ID `75ac12e7-4895-4a9f-9004-9a20cef7a981`. Comparing test names and statuses to the M2V-B default run found three new safety-test passes and two new ignored session entry points. Every prior outcome was retained. Both instances of the shared lease test verified cross-process exclusion and reacquisition after release.

The three new tests exercised denial before adapter access, identity and memory threshold boundaries, the completed-fence removal sentinel and timeout decisions, and the actual watchdog exit path in isolated CPU-only children with injected fence, case and session start times. These tests simulated limit breaches without exhausting memory or hanging a driver. The dedicated WARP run separately exercised successful event-backed fence completion on all 150 submissions.

## Future physical session

The following command is reserved for a separately authorized session. Supply the approved 16-digit hexadecimal adapter LUID, four-digit PCI device ID and 64-digit worker SHA-256 in the three PowerShell variables. The WARP LUID above identifies a software device. The runner checks the supplied worker hash before it starts the child. Confirm other physical workloads are idle and retain the existing OS, driver and launcher settings.

```powershell
$env:VICTORY_TEST_HARDWARE_GPU = '1'
try {
    pwsh -NoProfile -File tools/test-m2h.ps1 -Physical -AdapterLuid $ApprovedLuid -DeviceId $ApprovedDeviceId -WorkerSha256 $ApprovedWorkerSha256
    if ($LASTEXITCODE) { throw 'Physical session stopped. Review the worker evidence.' }
} finally {
    Remove-Item Env:VICTORY_TEST_HARDWARE_GPU -ErrorAction SilentlyContinue
}
```

The previous 11,443,200-byte release executable retains SHA-256 `f9f356ef3f35d66b5628dba10b84f4dee73c4a34794b517e53b8f632da7c181d`. This assignment used isolated build directories and generated inputs. Physical performance, driver behavior under device removal and behavior under genuine system memory exhaustion remain unmeasured.
