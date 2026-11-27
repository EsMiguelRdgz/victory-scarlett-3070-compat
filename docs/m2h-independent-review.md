# M2H independent review: hardware-validation harness

Reviewed 2026-11-27 by Claude. Branch `claude/m2h-independent-review`, on
`codex/m2h-hardware-validation` at
`8e07b113a2d608d04c97555408281100e6c25285`. That commit sits directly on
the integration commit `71672c3fab117009e19e1a82b6d8459dee035fe4` and
changes exactly seven files. No branch was merged.

**Physical GPU execution was not performed and is not authorized.** The
workstation recently shut down unexpectedly for an unexplained reason.
This review is source-level. The only things executed were compilation,
four CPU-only safety tests, a check that the physical entry point refuses
to start, and one reproduction of the software-only (WARP) worker.

## Decision

| Scope | Decision |
|---|---|
| Integrating the harness as test-only code, run on WARP only | **Accepted with corrections.** C1 and C2 below are required before integration. Nothing in production builds changes. |
| Using the harness for an authorized physical RTX 3070 session | **Not accepted.** Blocked by P0, the owner's stability investigation, and by required corrections P1–P7. |

## What was reviewed

| File | Change |
|---|---|
| `crates/victory-shader/src/emit/host/m2h.rs` (new, 967 lines) | The worker: adapter opening and identity checks, a `Session` with a shared queue, allocation admission, fence-deadline submission, timestamp timing, a watchdog, commit and device monitors, the copy/sRGB/component-mapping resource case, and three safety tests |
| `crates/victory-shader/src/emit/host.rs` | `cfg(test)` hooks: a `Host::session` field, PSO timing, the `View::CopiedSrgb` view, admission inside `dispatch`'s `make`, the session queue, the timestamp bracket, and `Session::submit` in place of the busy-wait |
| `crates/victory-shader/src/emit/m2a_tests.rs` | The seven numerical M2A tests become `#[test]` wrappers around `*_case(&Host)` bodies |
| `crates/victory-shader/src/emit/intersect_tests.rs` | `build_compute_shader_timed` (translation time, measured before DXIL validation) |
| `crates/victory-shader/Cargo.toml` | dev-dependency `windows-sys`, `Win32_System_ProcessStatus` (`GetPerformanceInfo`) |
| `tools/test-m2h.ps1` (new) | Parent runner: build, hash, isolated child environment, 10-minute bound, pass parsing |
| `docs/m2h-hardware-validation.md` (new) | Codex's report |

**Production builds are unaffected.** `victory.exe` uses `emit::host`
through the `host` feature. `Dispatch`, `View`, `dispatch`, the `session`
field, the PSO-timing hook and the `m2h` module are all `cfg(test)`.
`cargo check -p victory-shader --features host` built cleanly, so the
non-test path still compiles.

## What was executed

All runs used the existing build cache (`-j 4`). Every case cleared
`VICTORY_TEST_HARDWARE_GPU`, `M2H_ADAPTER_LUID` and `M2H_DEVICE_ID`, and
no test touched a physical adapter.

| Run | Result |
|---|---|
| `cargo check -p victory-shader --features host` (production path) | built |
| `cargo test -p victory-shader --lib --no-run` | built |
| `emit::host::m2h::safety_boundaries --exact` (pure functions) | passed |
| `emit::host::m2h::physical_gates_deny_before_adapter_access --exact` (child processes, no adapter) | passed |
| `emit::host::m2h::watchdog_stops_a_stalled_worker --exact` (child processes, no adapter) | passed in 0.03 s |
| `emit::host::hardware_gpu::the_machine_wide_lease_is_exclusive_and_reusable --exact` | passed |
| `physical_session --ignored` without authorization (a broad `--ignored` sweep) | fails closed, before any DXGI call: "physical GPU requires VICTORY_TEST_HARDWARE_GPU=1" |
| `warp_session --ignored --exact --nocapture --test-threads=1`, with `VICTORY_D3D12_WARP=1` and a 180 s outer timeout | exit 0, 1 passed in 4.97 s. Worker SHA-256 `855f2f124e6f66a84eb46c69b98935f90f98db8ee01608da950d7d76cbdbd404` (this review's build, not Codex's digest) |

The WARP reproduction matches Codex's report exactly:
- 7 of 7 `M2H_PASS` lines, with no `M2H_STOP` or `VICTORY_UNAVAILABLE`;
- 150 submissions, 42 PSO measurements, 48 translation measurements, 54
  texture readbacks;
- peak planned allocation 37,683,200 bytes;
- adapter "Microsoft Basic Render Driver", `1414:008c`, LUID
  `000000000000c079`, software flag set.

The counts also follow from the source:
- **Submissions:** 1 + 1 + 9 + 1 + 11 + 1 + 1 = 25 per round, × 6 rounds
  = 150.
- **Readbacks:** 9 per round (3 sizes × 3 mappings), × 6 = 54.
- **Translations:** 42 + 6, because the rounding case lowers twice.
- **Peak plan:** four 1080p resources of 8,323,072 bytes (two textures
  and two 64 KiB-aligned staging buffers), plus 4 MiB bookkeeping, plus
  three 64 KiB buffers (the raw UAV, its readback, and the timestamp
  readback): 33,292,288 + 4,194,304 + 196,608 = 37,683,200.

The repeat timings for the array-LOD case were dispatch median 841.6 µs
and "p95" 1,038.5 µs (Codex: 853.0 and 939.6). These are software-renderer
numbers and support no hardware claim.

## Findings by area

Each finding is marked by evidence: **verified** (source plus an
execution in this review), **source** (read, not executed), **simulated**
(exercised with injected values, not the real condition) or **untested**
(it needs a physical driver or a real fault).

### Adapter identity (verified on WARP; physical path from source)

- WARP mode uses `EnumWarpAdapter`, requires the software flag, and
  compares the created device's LUID with the adapter's. **Verified.**
- Physical mode enumerates the supplied LUID only. It then requires all
  of the following, and there is no fallback adapter (**source**):
  - the hardware flag;
  - vendor `10DE`;
  - the operator-supplied PCI device ID;
  - the exact description "NVIDIA GeForce RTX 3070";
  - the created device's LUID.
- `matches_card` is unit-tested for each mismatch, including a "3070 Ti"
  description. **Simulated.**
- The device ID is checked only against the operator's own input, so the
  description check is what actually ties the adapter to an RTX 3070. A
  wrong but plausible LUID and ID pair for another NVIDIA card fails on
  the description, which fails closed. This is acceptable.

### Physical authorization (verified)

- `physical_request` requires `VICTORY_TEST_HARDWARE_GPU=1` and exactly
  the argument set `{name, --ignored, --exact, --nocapture,
  --test-threads=1}`.
- The inherited `hardware_gpu::acquire` independently requires
  authorization, `--exact` and `--test-threads=1`.
- An unauthorized `--ignored` sweep fails before DXGI (executed). Both
  denial branches pass in child processes (executed).
- The parent requires the variable and an approved 64-hex worker digest,
  and passes the LUID and device ID to the child only in physical mode.

### Cross-process workload lock (verified; scope limited)

- The lease is the named event `Global\VictoryScarlett.PhysicalGpuTests`,
  first creator wins. A holder that crashes releases it, because the
  kernel closes the handle.
- Access-denied (an elevated creator) and squatting both make
  `CreateEventW` or the `ALREADY_EXISTS` check refuse. Both fail closed.
- The lease is taken before the factory is created, and it is dropped
  after the session and the device. Field order is `session`, `device`,
  `_hardware_lease`. **Verified** (lease test executed; order from
  source).
- **Limit:** the lease excludes only cooperating test binaries.
  `victory.exe`, games, browsers and other GPU clients do not take it.
  The doc leaves this to the operator ("confirm other workloads are
  idle"). See P7.

### Memory allocation accounting (verified on WARP; source otherwise)

- Every committed resource in the session `dispatch` goes through `make`.
  `make` asks `GetResourceAllocationInfo` and then `Session::admit`. The
  admitted resources include staging, readback and the timestamp buffer.
- An adapter refusal (`SizeInBytes == u64::MAX`) overflows the cap check
  and stops the run. The 70 % rule counts current process usage plus the
  plan, which double-counts allocations already made in the same
  submission. That is conservative, and acceptable.
- The plan resets to 4 MiB after each successful submission. This is
  correct only because every resource is released when `dispatch`
  returns. A future case that keeps resources across submissions would
  escape the 512 MiB cap.
- `Host::draw` has its own allocator and queue, with no admission and no
  deadline. None of the seven cases uses it. That is a latent bypass:
  guard it or assert `session.is_none()` there (correction C4).
- Non-local (system-memory) DXGI usage is logged but never gated. Upload
  and readback heaps live there on a discrete card. See P5.

### System commit monitoring (simulated)

- `(CommitLimit − CommitTotal) × PageSize` is the correct unit
  conversion. A commit total above the limit is an error.
- The session needs 25 GiB to start, and checks this twice. Two
  consecutive samples below 5 GiB raise `stopping`, which
  `Session::check` turns into an error and a panic. A sample below 2 GiB
  stops the worker at once.
- The thresholds are tested as pure functions. Real low-commit behaviour
  was not exercised, and should not be.
- **This monitor cannot detect the class of fault that an unexpected
  shutdown usually points to:** power-supply transients, thermal trips,
  or a hardware or driver fault with no bugcheck. The harness has no
  power, temperature or clock telemetry, and none should be added by
  changing OS or driver settings. See P0.

### Fence, case and session deadlines (simulated)

- `submit` registers the event before `ExecuteCommandLists` and waits
  for the remainder of 5 s. It then checks device removal, the wait
  result, the completed value, and a `UINT64_MAX` sentinel. The watchdog
  thread also watches the in-flight start time.
- The case deadline (60 s) also covers setup, because the case clock
  starts when `Watch` is created, before validator load and device
  creation. The session deadline is 10 minutes from the same point.
- The watchdog test injects past `Instant`s into the real watchdog
  thread. All three deadlines exit with code 2 and the right reason.
  **Verified as a code path. Simulated as a condition.** No real GPU
  stall was involved.
- The 5 s fence deadline is longer than Windows' default TDR delay
  (2 s). On a healthy system, a real GPU hang reaches TDR first and the
  harness sees a removed device. The fence deadline only matters if TDR
  is disabled or lengthened, and the harness does not check that. See
  P2.
- The parent's bound (600 s) equals the session deadline, so a worker
  stalled near the end can be killed before it writes its own stop
  reason. See P4.

### Watchdog failure handling (source; one defect)

- `fail()` prints `M2H_STOP` and calls `std::process::exit(2)` from
  whichever thread notices the problem. This includes the watchdog and
  monitor threads, while the main thread may be inside D3D12 or the
  user-mode driver.
- `exit` runs `ExitProcess`, which terminates the other threads and then
  calls every DLL's process-detach. A thread killed while holding a
  driver or loader lock can make that detach hang. The process then
  keeps its GPU context until the parent kills it, up to the full
  10 minutes.
- Use an immediate termination (`TerminateProcess(GetCurrentProcess(),
  2)`) after the stop line is written. See P1.

### Device-removal detection (simulated; real removal untested)

- Removal is checked before submission, after the wait, from the
  completed value, and once a second by the monitor thread.
- Only the sentinel was tested (`fence_ready(u64::MAX)`). WARP can really
  remove its own device: `ID3D12Device5::RemoveDevice` is a supported
  test API, not an OS or driver setting. The removal path can therefore
  be tested end to end without hardware. See P3.
- The M2V plan's evidence on removal (first HRESULT,
  `GetDeviceRemovedReason`, last completed submission, memory samples,
  DRED where readily available) is only partly implemented. The HRESULT
  and the memory lines are logged. There is no DRED and no explicit
  submission index. See P3.

### Resource lifetime (verified on WARP)

- `keep`, the UAV readbacks, `CopyCheck` and `Timing` all outlive the
  synchronous `submit`. Copies are verified and timestamps read only
  after the fence completes.
- Each dispatch makes a fresh allocator and list, which are never reused.
  The fence and event are per submission, and the event is owned and
  closed.
- The copy case's barrier sequence is valid: upload, then src
  `COPY_DEST`→`COPY_SOURCE`, then `CopyResource`, then dst `COPY_SOURCE`
  for readback, then `NON_PIXEL_SHADER_RESOURCE` for the SRV.
- A case that panics unwinds after its submission has completed, and
  `Session::drop` joins the monitor.

### Numerical reference fixtures (verified on WARP)

- The seven groups reuse the M2A numerical bodies, which earlier reviews
  accepted with limitations. Every round asserts its readbacks, and
  `run` requires at least one submission per round and the same number
  every round.
- The added resource case was checked as follows:
  - The DEFAULT, ALPHA_TO_RED and FORCE_ONE_RED mappings exercise D3D12
    component mapping directly (X8's missing alpha reads 1; FORCE_ONE
    overrides a stored alpha of 17). They do not exercise the production
    `alpha_implied_view` helper, as the doc correctly says.
  - The sRGB decode is checked within 0.001, and red = 1 is checked as
    the exact half `0x3c00`.
  - Each copy is checked texel by texel at 64×64, 512×512 and 1920×1080.
- Two choices risk **false failures on hardware**. Neither can produce a
  false pass.
  1. `CopyCheck` compares all four bytes, including the X byte of the
     B8G8R8X8 formats. DXGI leaves X undefined, and a driver may not
     keep it.
  2. The shader samples exactly at u = v = 0.5, a texel boundary. The
     expected texel (W/2, H/2) depends on how the hardware rounds there.
     A neighbouring texel differs by one green level, about 0.003 after
     decode, which exceeds the 0.001 tolerance.

  See P6.
- `m2a_tests` now takes the WARP host before translation. If WARP SM 6.6
  is unavailable, the IR-fact, select-count and DXIL-validation
  assertions no longer run. Before, they ran without a host. The case is
  marked `VICTORY_UNAVAILABLE`, so it is not a silent pass, but it is a
  coverage loss. See C3.

### Timing methodology (source; documentation correction)

- The GPU time is two timestamps around the dispatch on the direct queue,
  using the queue's frequency. CPU time covers `ExecuteCommandLists` plus
  `Signal`, and the fence wait is the remainder. Translation time stops
  before DXIL validation. These are sound.
- **"p95" is the maximum.** With 5 samples, nearest-rank p95 is index
  ⌈5 × 0.95⌉ − 1 = 4. Report it as the maximum, or take enough samples
  for the percentile to differ (C1).
- The implementation deviates from the M2V plan, and the doc does not
  say so (C1):
  - no warm-up submissions (the plan asked for up to 10);
  - 5 samples per submission index, not 5 rounds of up to 50;
  - no paired-run p95 regression criterion.
- Repeat PSO and translation times include driver and OS caches, as the
  doc says. GPU clocks are not pinned, and should not be: stable power
  state changes device state. Single-group dispatches measure overhead,
  not throughput, as the doc says.

### Potential false-positive validation outcomes

The runner accepts a run only when all of the following hold:
- exit code 0;
- exactly one `test result: ok. 1 passed;`;
- exactly the seven expected `M2H_PASS` names, order-insensitive, with
  no extras;
- no `M2H_STOP` or `VICTORY_UNAVAILABLE`.

`fail()` writes to stderr, which the runner parses as `worker.log`.

No false-pass path was found:
- A skipped dispatch leaves its zeroed UAV, which fails the half-float
  checks.
- A filtered-out test gives "0 passed".
- A later failure after an earlier `M2H_PASS` fails libtest.

The residual false-pass risks are about provenance, not numbers:
- The parent hashes the worker and then starts it. The file could change
  in between (a low-risk race for the same user).
- The DXIL validator and the D3D12/driver DLLs the worker loads are not
  part of the approved digest.
- A physical run does not require that the same digest first passed on
  WARP.

See P4.

## Verified, simulated, untested

| Behaviour | Status |
|---|---|
| WARP identity, LUID match, software flag; WARP numerical groups; allocation admission and peak; lifetime and barriers; event-backed fence completion (150 submissions) | **Verified** (executed here) |
| Authorization and argument gates; lease exclusivity and reacquisition; watchdog exit path for all three deadlines | **Verified as code paths**, conditions injected |
| Identity-mismatch rules, budget, commit and fence thresholds, removal sentinel | **Simulated** (pure functions) |
| Physical adapter opening; real device removal or TDR; real fence timeout; real budget pressure; real low system commit; exit with GPU work in flight; NVIDIA copy and X8 behaviour; hardware sampling at texel boundaries; hardware timing | **Untested** |

## Required corrections

### Before integration (WARP scope)

- **C1 (doc).** Call the 5-sample "p95" the maximum, or collect enough
  samples. State the deviations from the M2V plan (warm-ups, sample
  count, no regression criterion).
- **C2 (doc).** Split the evidence statements into the verified,
  simulated and untested categories above. "Exercised device removal"
  and the deadline wording must say the conditions were injected.
- **C3 (test).** Restore translation, IR-fact and DXIL assertions that
  run without a WARP host. For example, make the timing hook take an
  `Option<&Session>` rather than requiring a `Host` before translation.
- **C4 (test).** Make `Host::draw` refuse to run, or assert, while a
  session is active, so a future case cannot bypass admission, the
  session queue and the deadlines.

### Before any authorized physical session

- **P0.** The owner's and ChatGPT's stability investigation must be
  complete. The harness bounds memory and time, not power or
  temperature, so it cannot rule out a recurrence of the shutdown.
- **P1.** Replace `std::process::exit` in `fail()` with immediate
  process termination after the stop line is written.
- **P2.** Add a read-only preflight that records `TdrLevel` and
  `TdrDelay` from the registry (reading only, no changes), the driver
  version, and Kernel-Power 41 / WHEA events since boot. Refuse to start
  when TDR is disabled or its delay exceeds the 5 s fence deadline.
- **P3.** Exercise real removal on WARP (`ID3D12Device5::RemoveDevice`
  during and between submissions). Log the last completed submission
  index. Enable DRED auto-breadcrumbs and page-fault data in-process for
  the physical session, which is a D3D12 setting of the process, not of
  the OS, and dump them on removal.
- **P4.** Make the parent bound strictly longer than the session (for
  example 11 minutes), so the child's own stop reason arrives first.
  Open the worker with write sharing denied while hashing and starting
  it. Record the hashes of the loaded DXIL validator and compiler DLLs.
  Require a recorded WARP pass of the same worker digest before the
  physical mode starts.
- **P5.** Gate non-local DXGI usage against its budget, as local usage
  already is.
- **P6.** Compare only the B, G and R bytes for X8 formats, and sample
  at texel centres, to avoid false failures on hardware.
- **P7.** Add a read-only check that refuses to start while
  `victory.exe` or another session holder is running. The lease alone
  cannot exclude them.

## Reproduction

PowerShell 7, from this worktree. Clear the overrides first. The first
two commands only build; the last runs the software adapter only.

```powershell
Get-ChildItem Env:VICTORY_*, Env:M2H_*, Env:RUST_TEST_* | ForEach-Object { Remove-Item "Env:$($_.Name)" }
cargo check --locked -p victory-shader --features host
cargo test --locked -p victory-shader --lib --no-run
# CPU-only safety tests (no adapter):
$exe = '<path printed by --no-run>'
& $exe emit::host::m2h::safety_boundaries --exact --test-threads=1
& $exe emit::host::m2h::physical_gates_deny_before_adapter_access --exact --test-threads=1
& $exe emit::host::m2h::watchdog_stops_a_stalled_worker --exact --test-threads=1
& $exe emit::host::hardware_gpu::the_machine_wide_lease_is_exclusive_and_reusable --exact --test-threads=1
# Software-only worker (WARP), as the runner starts it:
$env:VICTORY_D3D12_WARP = '1'
& $exe emit::host::m2h::warp_session --ignored --exact --nocapture --test-threads=1
```

Logs from this review: `target-m2b/m2h-review/harness.log` and
`worker.log`, in the review's shared build directory outside this
checkout. Previous worktrees, executables and history were left as they
were.
