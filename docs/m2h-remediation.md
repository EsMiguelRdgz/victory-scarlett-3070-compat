# M2H-R independent-review remediation

**Recommendation.** Submit the corrected test-only harness for independent integration review. The owner accepts the uncertainty of the isolated shutdown. P0 no longer blocks integration. Physical validation still requires independent approval of this implementation, separate owner authorization for the exact worker and adapter, and a passing preflight. The live preflight refused admission because another GPU engine was active.

## Revisions and artifacts

| Item | Identity |
| --- | --- |
| Implementation reviewed by Claude | `8e07b113a2d608d04c97555408281100e6c25285` |
| Validated remediation source | `67a24f749e2f41b4be16e02a3ec9adf83a0af86e` |
| Claude review read in full | `3ac6154fdfe8f90a0c4745132623d5d561e422ca`, `docs/m2h-independent-review.md` on `claude/m2h-independent-review` |
| Local evidence | `target/m2h/bef85323-f8e6-4e2c-b4ca-1812253ec4d7` in the remediation worktree |
| Dedicated worker SHA-256 | `e594ad11777698a85d72f126aadf1427011c784be2c5aadc3829b64489b998d7` |
| Successful WARP receipt SHA-256 | `9569e74f1e96a4ff85fae995990a54a1a7558ae6a45ed30b7f24cb0b32e94819` |
| Preserved M2 integration release | 11,443,200 bytes, SHA-256 `f9f356ef3f35d66b5628dba10b84f4dee73c4a34794b517e53b8f632da7c181d` |

## Combined serial validation

| Suite | Passed | Failed | Ignored | Unavailable | Complete harnesses | Local report ID |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| Default | 1,034 | 0 | 51 | 30 | 17 | `a130d900-0ab8-48f6-bf11-f38e56782b70` |
| All features | 1,093 | 0 | 52 | 30 | 17 | `9bd0186d-e321-4598-bf42-243c7506d2f0` |

Both Cargo exits were zero. Comparing test names and statuses to M2V-B found five additional passes and three additional ignored entry points in each configuration. All previous outcomes were retained. Relative to the original M2H default run, remediation added two passing regressions and one ignored CPU receipt probe. The positive and negative receipt trials ran separately.

An earlier default run completed successfully in Cargo while the reporter marked one harness incomplete. Cargo announced its next executable on stderr before the preceding libtest summary arrived on stdout. The reporter now pairs announcements and runs by their order within each stream and reconciles each harness's counts. Replaying that exact log succeeded, and a deliberately truncated log still failed the completeness check. The table records fresh runs using the corrected reporter.

## Finding decisions

| Finding | Acceptance | Correction and evidence |
| --- | --- | --- |
| C1 | Accepted | The worker reports the median and **maximum** of five repeats at each submission index. The first fixture pass is timed. There is no separate warm-up, five rounds of fifty samples, or paired p95 regression threshold. These small dispatches characterize overhead. |
| C2 | Accepted | The evidence below separates observed execution, injected conditions, and untested hardware behavior. |
| C3 | Accepted | All seven shared case bodies can run translation, optimized IR checks where applicable, and DXIL validation with an absent host. Only the PSO and numerical dispatch need a device. A new regression invokes all seven bodies with no host. Missing device or validator capability remains explicitly reportable. |
| C4 | Accepted | An active session rejects the separate graphics draw path before it allocates or creates a queue. The dedicated worker checks that refusal on the real session. Its compute path retains allocation admission, shared queue and bounded fence. |
| P1 | Accepted | Fatal watchdog and removal paths write the stop reason and terminate the current disposable worker via Win32 `TerminateProcess`. Child probes observed exit 2. The supervisor kills only its owned process tree on timeout and bounds its confirmation wait to five seconds. |
| P2 | Accepted with limitations | The read-only preflight records effective TDR recovery level, delay and debug mode, driver identity/version, boot time, Kernel-Power 41, WHEA and Display 4101 records since boot or seven days ago, whichever is earlier. Missing telemetry or unsafe TDR settings refuse admission. A process-local System event subscription precedes physical preflight. Observed registration and cleanup with a disposable CPU-only parent. Live event delivery on a real fault remains untested. |
| P3 | Accepted with limitations | Two disposable WARP devices were deliberately removed via `ID3D12Device5::RemoveDevice`. One had a queued submission held behind an unsignalled fence. One had completed its first submission. Both reported HRESULT `0x887a0005`, the respective completed indices 0 and 1, DRED availability, and exit 2. Breadcrumb output was available without a reported breadcrumb node. Page-fault VA was zero with empty allocation lists. No driver reset or hardware error was induced. |
| P4 | Accepted with limitations | Worker session limit 600 s, supervisor limit 660 s. The parent opens the binary with read-only sharing before hashing and holds it through execution. A successful WARP run emits a receipt binding the worker, both raw logs, the case count and the loaded dependency manifest. The physical worker itself checks the externally approved receipt digest, actual executable digest, logs, dependencies and selected validator path before opening the adapter. The validator file stays pinned. Changes to the loaded module roster trigger another integrity check before submission. Physical-only NVIDIA modules require a valid NVIDIA or Microsoft hardware-compatibility signature. The operator supplies trusted approval digests. Physical driver signature checks have source-level evidence only. |
| P5 | Accepted with limitations | Both local and nonlocal usage must stay below 80% of the current budget. Admission requires usage plus the conservative plan below 70%. The physical path rejects a missing nonlocal budget. WARP reported a nonlocal usage/budget pair of 0/0, so only verified software mode accepts this absent segment. Threshold and refusal branches passed with injected inputs. Genuine memory pressure was not induced. |
| P6 | Accepted | Copy readback compares BGR for X8 and all four channels for BGRA. Sampling uses exactly representable UV (5/8, 1/2). Sizes 68×65, 516×513 and 1924×1081 place that coordinate at a texel centre in both axes. The separate 2×1 sampler fixture uses an interior point away from the point-sampler tie. Point yields `0x44004200`. The linear interpolation yields (2.5, 3.5), packed `0x43004100`. WARP executed all 54 resource readbacks. |
| P7 | Accepted with limitations | The physical worker holds the shared machine-wide lease before preflight. Preflight rejects a running Victory process, another shader worker, missing engine telemetry, or active foreign GPU-engine usage in either of two read-only samples one second apart. The observation covers all adapters conservatively. A background desktop client can refuse admission. An unrelated process could become active after sampling. |

## Observed, simulated and untested behavior

**Observed WARP and CPU execution.** The exact dedicated worker passed all seven numerical groups in 5.41 seconds on Microsoft Basic Render Driver, vendor/device `1414:008c`, LUID `000000000000c079`, SM 6.6. It completed 150 fenced submissions, 48 translations, 42 PSO measurements and 54 resource readbacks. Peak planned allocation was 38,207,488 bytes. For the array LOD fixture, repeat dispatch median/maximum were 849.8/1,069.8 µs and CPU submission median/maximum were 221.3/227.4 µs. Real software-device removal was observed in separate child processes. The production host-feature build passed `cargo check`.

The positive receipt probe accepted the measured worker. Four independent negative trials rejected a wrong receipt digest, different approved worker hash, altered dependency hash, and modified copy of the worker log. The WARP receipt records paths and SHA-256 for the loaded DXIL validator, DXGI, D3D12, D3D12Core and WARP DLL. The validator digest was `db108ffef7bcecb984bdccf2b4725719d65b2ce7f1ebc40019dbe6c5a7016e09`. No separate DXC compiler DLL appeared in this fixture path. The receipt covers the selected graphics dependencies, not every module in Windows.

**Observed read-only preflight.** Recovery level 3, TDR delay 2 seconds, TDR debug mode 2, RTX driver version `32.0.16.1088`. The scan found one Kernel-Power 41 record (2025), zero WHEA records and zero Display 4101 records in its window. Naming the owner-accepted shutdown record exempted that single historical incident. Both engine samples still found foreign 3D utilisation of 4%, and preflight exited 3. No process was stopped to force an idle result. Windows documents the absent-value TDR defaults and the process-local device removal API. [TDR registry defaults](https://learn.microsoft.com/en-us/windows-hardware/drivers/display/tdr-registry-keys) · [RemoveDevice](https://learn.microsoft.com/en-us/windows/win32/api/d3d12/nf-d3d12-id3d12device5-removedevice)

**Simulated conditions.** Nine CPU-only preflight fixtures covered clean admission, disabled TDR, excessive delay, ignored timeouts, a new shutdown, a hardware error, active GPU use, missing engine telemetry, and a competing Victory process. Watchdog children used injected timestamps for the five-second fence, 60-second case and ten-minute session expirations. They exercised real termination logic. Commit, budget and adapter mismatch tests used synthetic values.

**Unmeasured.** Physical-device creation and execution, real TDR, thermal or power faults, genuine system memory exhaustion, sustained hardware contention, and RTX timings. The physical path retains the 512 MiB allocation cap, 25 GiB start headroom, graceful stop after two sub-5 GiB samples and emergency stop below 2 GiB. Recovery from an unexpected shutdown cannot be established from a WARP pass.

A future physical worker arms a persistent per-user hold before creating the device. Full successful completion clears it. An unexpected shutdown or a failed physical session leaves the hold in place. A new hardware or reset event, physical device removal, or loss of the event subscription stops the worker. Suspend physical testing and reopen the stability investigation after any new incident. Clearance requires an owner decision. There is no automatic retry or hold reset.

## Reproduction and future approval

Run in PowerShell 7 from the isolated branch. All graphics validation performed for this report used WARP. Each runner uses Rust 1.98.1 and the locked dependency set.

```powershell
pwsh -NoProfile -File tools/test-m2h-preflight.ps1
pwsh -NoProfile -File tools/test-m2h.ps1
pwsh -NoProfile -File tools/test-synthetic.ps1 -TargetDir target/m2hr-workspace
pwsh -NoProfile -File tools/test-synthetic.ps1 -TargetDir target/m2hr-workspace -Diagnostics
cargo +1.98.1 check --locked -p victory-shader --features host --target-dir target/m2h
```

The worker and raw logs are local artifacts. A rebuild can have a different digest. Obtain independent approval of the corrected harness and separate owner authorization for the precise worker, WARP receipt, physical adapter and session. The following command is a future execution template. It was not executed.

```powershell
$env:VICTORY_TEST_HARDWARE_GPU = '1'
try {
    pwsh -NoProfile -File tools/test-m2h.ps1 -Physical -AdapterLuid $ApprovedLuid -DeviceId $ApprovedDeviceId -WorkerSha256 $ApprovedWorkerSha256 -WarpReceipt $ApprovedReceiptPath -WarpReceiptSha256 $ApprovedReceiptSha256 -AcceptedShutdownRecord $PreviouslyReviewedRecord
    if ($LASTEXITCODE) { throw 'Stop and review the physical session evidence.' }
} finally {
    Remove-Item Env:VICTORY_TEST_HARDWARE_GPU -ErrorAction SilentlyContinue
}
```

Supply the two approved digests through the independent approval record. Computing them afresh from an unreviewed local file would defeat that approval step. The historical shutdown record parameter applies only to the individually reviewed Kernel-Power 41 event. It cannot exempt WHEA or Display events.
