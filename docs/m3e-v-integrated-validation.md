# M3E-V — Integrated synthetic graphics validation

This is a validation milestone. It does not redesign anything: the candidate adds test fixtures, two uncompiled review tools and this report, and changes **no production code**. Every resource, shader and sampler is original and synthetic. Only publicly documented D3D12 APIs are used, and everything ran on WARP. No physical GPU workload was run.

## 1. Baseline and candidate references

| | Reference |
| --- | --- |
| Repository | `EsMiguelRdgz/victory-scarlett-3070-compat` (private) |
| Baseline branch | `integration/m2-validated-candidate` |
| Baseline commit / tree | `f44dee9f92056e8a31281b64f609c595d40605f3` / `34c5116555f4b1a52b136f6f68150d8206c5d2a5` (M3E-A, M3E-B and M3E-C integrated through PRs #11, #12 and #13) |
| Candidate branch | `claude/m3e-v-integrated-validation` |
| Fixture commit / tree | `3acdd6710105c46461c8ce867d196e58f5f46caa` / `1485d4c4bf65c64063ec343b9d94fd79638d55c3` (fixtures and mutation tool; mutations and benchmarks ran here) |
| Validated commit / tree | `0334a372c52bf6277857b235a490fc1bf26f52e9` / `271d2a37c3928dc8f95c4bcde0ff2194360d3b6e` (the V3 parent captures its child's output; see section 9) |
| Report commit | the branch head that adds this file (fixtures and tools are unchanged by it) |
| Toolchain | Rust 1.98.1 (`rust-toolchain.toml`), Windows 11 Pro 10.0.26300, WARP (`VICTORY_D3D12_WARP=1`) |

`git diff --stat f44dee9..0334a37` touches only these:
- `crates/victory-gpu/src/descriptor/m3ev_tests.rs`, which is new and test-only (`#[cfg(all(test, windows))]`);
- a five-line module declaration in `descriptor/host.rs`;
- `tools/m3ev/mutate.ps1`.

The report commit adds `tools/m3ev/integrated-bench.rs` (not compiled), this report and a debt-register update.

## 2. Integrated fixture inventory

The fixtures are in `crates/victory-gpu/src/descriptor/m3ev_tests.rs`, a child module of `descriptor::host`. Each fixture combines the production pieces below. The only test code in the path is the shader, the dispatch and the readback.

| Production piece | API used | From |
| --- | --- | --- |
| Title resource creation | `resource::test_texture_2d`: the title's `CreateCommittedResource` path, host copy included | M2/M3 |
| Upload per subresource | `list::ensure_subresource_state(COPY_DEST)` with `CopyTextureRegion` from `GetCopyableFootprints` | M3D |
| State transitions before use | `list::ensure_state` (production tracker, whole-resource and per-subresource) | M3D |
| Texture view | `HostHeap::make_at(View::Shader / View::Unordered)`: title words, then `views::srv/uav` validation, then `fits()` format normalization or refusal, then `Create*View` or a typed null | M3E-A, M3E-B, M3E-B-R |
| Sampler | `HostHeap::make_at(View::ConsoleSampler)`: `sampler::console`, then `normalize`, then `CreateSampler` | M3E-C |
| Descriptor lifetime | `HostHeap::dynamic` / `release`, and `note_descriptor_gate` on each list | M3C |
| Submission | `Host::new_list`, `Host::execute` (waits for the list's fence) | M3B/M3D |

| Fixture | Test | Combines |
| --- | --- | --- |
| I1 | `v1_array_level_typeless_view_and_samplers_end_to_end` | 2-slice × 3-level RGBA8_UNORM texture; all six subresources uploaded individually; a 2D-array SRV in **`R8G8B8A8_TYPELESS`** (normalized by R1), selecting level 1 of slice 1; point/wrap and linear/clamp console samplers |
| V2 | `v2_normalized_format_views_read_through_the_production_descriptor` | `R32_TYPELESS` view of R32_FLOAT and `R8G8B8A8_TYPELESS` view of R8G8B8A8_UNORM, both made by `make_at` and read with `Load`; plus a cross-family control (`R32_TYPELESS` on RGBA8) that is refused and counted |
| I2 | `v1_srgb_view_of_a_unorm_texture_decodes` | `R8G8B8A8_UNORM_SRGB` view of an RGBA8_UNORM texture (a relaxed cast kept by M3E-B E3), point console sampler; the same texels through a UNORM view as a control |
| I3 | `v1_uav_write_then_srv_read_of_one_level` | UAV of level 1 of an R32_FLOAT `ALLOW_UNORDERED_ACCESS` texture made by `make_at`; a compute write; a tracker transition `UNORDERED_ACCESS → shader read`; an SRV of level 1 made by `make_at`, point-sampled; the tracker's final state is checked |
| V3 | `v3_bounded_create_use_release_cycles` | 200 rounds of create, upload, view, sampler, dispatch, readback and release, in a child process under an independent 300 s watchdog |

## 3. Numerical results and expected values

The expected values are derived by hand from the synthetic texel functions and the documented D3D12 rules:
- UNORM is n/255;
- sRGB decoding follows IEC 61966-2-1;
- point sampling selects texel ⌊u·w⌋;
- wrap reduces the texel index modulo the width;
- explicit LOD 0 uses the magnification filter;
- bilinear weights are 0.5 halfway between two texel centres.

None of them is read from the code under test. All values below passed.

| Fixture | Input | Expected | Tolerance and justification |
| --- | --- | --- | --- |
| I1 point/wrap | Level 1 of slice 1 is subresource 4. Texel (x, y) = `[4·40 + 8x, 16y + 4, 200 − 4·30, 255]`. Sampled at (0.125, 0.125) and at (1.125, 0.125) | Both give texel (0, 0) = (160, 4, 80, 255)/255 = (0.627451, 0.015686, 0.313725, 1.0). Wrap maps u = 1.125 on a 4-wide level to texel 4 mod 4 = 0 | 0, because point sampling of UNORM8 is an exact conversion |
| I1 linear/clamp | u = 0.25, halfway between the centres of texels 0 (0.125) and 1 (0.375) of row 0 | Mean of (160, 4, 80, 255) and (168, 4, 80, 255) /255, so red 164/255 = 0.643137 | 1/256 + 1e-5: D3D12 filtering weights carry limited sub-texel fixed-point precision, and this allows one 8-bit step |
| V2 R32 | Texels 1.5, −3.25, 0.5, 1024.0 through an `R32_TYPELESS` view | Same four floats, bit-exact | 0 (`Load` of a 32-bit float) |
| V2 RGBA8 | Red channel 0, 60, 120, 180 through an `R8G8B8A8_TYPELESS` view | 0, 0.235294, 0.470588, 0.705882 | 0 |
| V2 control | `R32_TYPELESS` view of the RGBA8 texture (another family) | Zeros (typed null SRV), and `REFUSED[Format]` up by exactly 1 | Exact |
| I2 sRGB | Texel (128, 64, 255, 128) | (0.215861, 0.051269, 1.0, 0.501961); alpha is not decoded | 1e-3, about 0.26 of an 8-bit step, within the conversion error the D3D functional specification allows for sRGB-to-float |
| I2 UNORM control | Same texel | (0.501961, 0.250980, 1.0, 0.501961) | 0 |
| I3 | The shader writes 10y + x + 0.5 over level 1 (4×4) | 0.5, 1.5, …, 33.5; tracker state `0x40` (shader read) | 0 |
| V3 | Round r writes texel (v, 255 − v, 7, 255), with v = r mod 250 | (v/255, (255 − v)/255, 7/255, 1.0) every round | 0 |

I1 and V2 also check that nothing is refused: `REFUSED` is unchanged across all seven categories. That shows the normalized typeless views pass as valid, without being counted as refusals.

## 4. Production-path coverage assessment

This is **complete production-path evidence** on WARP. Each step below runs in the production function, and the only test code is the HLSL, the root signature, the dispatch and the readback copy:
- title resource creation;
- the upload through the per-subresource tracker;
- the transition to shader read;
- view word validation (`views::srv/uav`);
- format normalization or refusal (`fits`);
- the descriptor actually written (`make_at` to `Create*View`, or the typed null);
- console sampler decode and normalization (`sampler::console`/`normalize`) and `CreateSampler`;
- descriptor-gate registration;
- submission and completion (`Host::execute`).

The following are **not** production-path evidence and are not claimed here:
- The fixtures do not go through the shader translator (`victory-shader`) or the title's draw path (`draw.rs`, root-table binding from title state). They bind descriptor tables with a hand-written root signature.
- Graphics-pipeline sampling is not covered: pixel shaders, derivatives and implicit LOD. All sampling is compute `SampleLevel` or `Load`, so anisotropic filtering and mip selection by derivative are untested here. M3E-C C3 covers explicit LOD, bias and the LOD bounds.
- Render target and depth views (`Host::rtv/dsv`) and resource-state validation are not covered. WARP does not validate resource states, and the Debug Layer / InfoQueue is not available on this host.
- The earlier milestones' isolated decision-function and native reference tests (`fits` tables, `null_kind`, `sampler::normalize` tables, and the M3E-B fixture-device recreations) stay in place as unit evidence. They are not counted here.

## 5. TD-M3EB-2 disposition

**Closed.** The register says the normalized-format readbacks were verified only through `fits()` plus a separately recreated native descriptor. V2 now reads `R32_TYPELESS → R32_FLOAT` and `R8G8B8A8_TYPELESS → R8G8B8A8_UNORM` back through the descriptor that `HostHeap::make_at` itself wrote:
- the test hands `make_at` the title's view words in the typeless format;
- it never computes the selected format;
- it never creates a descriptor of its own.

I1 adds a third instance, a typeless 2D-array view with a mip and slice selection, which is sampled rather than loaded.

Two mutants show that the fixture would catch a regression:
- **MV1:** with R1 disabled, the view is refused and the fixture reads zeros instead of 1.5.
- **MV2:** with R1 keeping the typeless format, the native typeless descriptor removes the WARP device, and the fixture fails at its device-health check.

A cross-family control proves that refusal is still counted (MV6). The register entry moves to Closed with this branch's fixture commit.

## 6. Stability and memory observations

V3 is bounded. It does **not** show indefinite stability.

- **Shape:** 200 complete create/use/release rounds in a separate child process. The parent is an independent watchdog that kills the child and fails after 300 s. Each round creates a 16×16×2-level texture, uploads level 1, makes the SRV and the sampler with `make_at` into the same slots, dispatches, reads back and checks the value exactly, then releases the texture. The heaps live across rounds and their slot is released on drop.
- **Health:** the device stayed healthy, checked after every descriptor write and every submission and at the end. No view was refused (`REFUSED` deltas zero in all 7 categories) and no sampler was normalized (`sampler::NORMALIZED` deltas zero in all 5). Every submission completed: `Host::execute` waits for its fence, and the next round would hang into the watchdog otherwise.
- **Memory:** in the targeted run the 200 rounds took 0.44 s. Private bytes were 364.5 MiB after round 50 and 364.6 MiB after round 200, with a peak of 365.1 MiB. The assertion bound is 64 MiB of growth between rounds 50 and 200. The bound is loose on purpose: it starts after warm-up and after delayed retirement, which buries released objects 64 submissions late, has reached its steady state. It would catch a per-round leak of one texture (≥ 2 KiB of host memory each, plus its host-copy bookkeeping) only if the leak were around 400 KiB per round or more. Smaller leaks are below its sensitivity, but they would show in the private-bytes trend the fixture prints.
- **Benchmark memory:** the benchmark (section 8) saw a **transient** private-bytes reading of 1,023 MiB in one of nine samples: process 1, repetition 3, after 500 fixture rounds. The process had been at 381–383 MiB before. Processes 2 and 3 stayed at 381–384 MiB at the same point. The test then finished healthy, so this is not explained. It may be WARP or driver-side pooling, or retirement bursts. It is recorded as an open observation, and the physical protocol (section 11) monitors memory for this reason.

## 7. Behavioural mutation evidence

The tool is `tools/m3ev/mutate.ps1`. Each mutant is a single anchored replacement in production code. The tool builds the test binary first and never counts a compile failure. It then runs only the guarding fixture on WARP under a 300 s watchdog, records the panic text, and restores the file exactly. The run ends with `git diff --quiet` (result: `source restored exactly`).

All six mutants compiled and all six were detected:

| Mutant | Production change | Guard | Detection (panic text) |
| --- | --- | --- | --- |
| MV1 | `fits`: same-family typeless views refused (R1 off) | V2 | `R32_TYPELESS view of R32_FLOAT, value 0: got 0, want 1.5` |
| MV2 | `fits`: typeless view format passed to the native descriptor | V2 | `device removed making the descriptors` |
| MV3 | `fits`: relaxed casts refused (sRGB view of UNORM) | I2 | `sRGB view, value 0: got 0, want 0.21586053` |
| MV4 | `sampler::address_mode`: every console address mode is clamp | I1 | `point sampling, wrap, …, value 4: got 0.72156864, want 0.627451` (184/255 is clamp's last texel) |
| MV5 | `sampler` filter encoding: magnification always point | I1 | `linear between texels 0 and 1, value 0: got 0.65882355, want 0.6431373` (168/255 is texel 1) |
| MV6 | Shader-view format refusals counted as `Refusal::Typeless` | V2 control | `assertion left == right failed: and counted` |

This set does not repeat earlier mutations. It only shows that the integrated fixtures detect defects in each component they combine: format normalization, casts, the sampler decode and the refusal telemetry. Mip/slice selection and the per-subresource tracker had no mutant in this set:
- slice and mip selection: a wrong subresource would change I1's texel values, because every subresource has distinct content;
- the tracker: WARP ignores resource states, so a tracker mutation would not be observable here. It is covered by the M3D mutations instead.

## 8. Performance measurements and limitations

The tools are `tools/m3ev/integrated-bench.rs` (new), and the unchanged `tools/m3ea/view-bench.rs` and `tools/m3ec/sampler-bench.rs` for comparison. Each was copied into the crate for the run and removed afterwards, and the source was confirmed restored.

Method:
- release build, WARP;
- three processes, alternating the three tools, with three repetitions per process;
- each run in a `perf_audit::run_with_watchdog` child.

Cells are the median over the nine runs of each run's p50 / p95 / p99, in µs. The `Instant` resolution is about 0.1 µs, so the sub-microsecond rows sit at the quantization floor.

| Case | n per run | p50 / p95 / p99 (µs) |
| --- | ---: | ---: |
| V.1 `make_at` of a normalized typeless 2D-array SRV | 20,000 | 0.30 / 0.40 / 0.40 |
| V.2 `make_at` of a console sampler | 20,000 | 0.20 / 0.20 / 0.20 |
| V.3 record a one-dispatch list with a tracker transition (CPU only) | 1,000 | 14.1 / 35.2 / 55.0 |
| V.4 `Host::execute` of that list (CPU submission **plus** WARP completion) | 1,000 | 56.6 / 77.0 / 94.7 |
| V.5 complete fixture round (create, upload, view, sampler, dispatch, complete, release; no readback copy) | 500 | 356 / 464 / 550 |

Comparison with existing measurements. The baseline's production code is identical, so only these comparisons mean anything:

| Measurement | Earlier report | This run | Comparable? |
| --- | --- | --- | --- |
| M3E-A view creation, `make_at` (`m3ea` V.1–V.4, V.7) | about 0.2 / 0.3 (M3E-A) | 0.20–0.30 / 0.30 | Yes: the same tool. No change |
| M3E-A RTV/DSV (`m3ea` V.5–V.6) | 0.1 / 0.2 | 0.10 / 0.20 | Yes. No change |
| M3E-C sampler creation (`m3ec` S.1–S.6) | 0.1 / 0.2 / 0.2 | 0.10 / 0.20 / 0.20 | Yes. No change |
| V.1 normalized typeless view | none | 0.30 / 0.40 | New. About +0.1 µs over the 2D-array view (`m3ea` V.2, 0.20 / 0.30) for the family/normalization lookup, at the resolution floor |
| M3D "submit with prelude" | about 69.8 µs | V.4 56.6 µs | **No.** M3D timed a title submission with its relay prelude. V.4 times a host list with one dispatch and includes the fence wait. The methodologies are incompatible, so no regression or improvement is claimed |
| M3D whole transitions (31.8 µs per 32 textures), cross-queue 1 MiB | as reported | not measured | Not repeated: transitions are unchanged by this milestone |

Limitations:
- WARP is a CPU rasterizer. V.4 and V.5 are dominated by WARP's execution and say nothing about RTX 3070 submission latency, GPU time or frame rate. **No FPS is extrapolated.**
- There is no GPU timestamp measurement.
- The sample counts for V.3–V.5 are small: 1,000 and 500 per run.

The raw JSONL stayed local (`target/m3ev-bench/run.jsonl`, 198 lines, not committed). Its SHA-256 is `aa76b204650701da537d966608100f2fc3d0b13a6d75f5117dc34743f381454c`.

## 9. Standardized validation results

Source `0334a37`, Rust 1.98.1, WARP, serial wrappers (`tools/test-synthetic.ps1`: `--test-threads=1`, inherited `VICTORY_*`/`RUST_TEST_*` cleared), each suite under an independent 90-minute `timeout` watchdog. Counts are from each run's `report.json`. A test that printed `VICTORY_UNAVAILABLE` counts as unavailable, not passed. *Unique* is the number of distinct `binary::test` names.

| Suite | Unique | Entered | Executed | Passed | Failed | Ignored | Unavailable | Cargo exit / complete |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| Default (`-TargetDir target/m3ev-suite`) | 1,226 | 1,167 | 1,135 | 1,135 | 0 | 59 | 32 | 0 / true |
| All features (`-Diagnostics -TargetDir target/m3ev-suite-diag`) | 1,286 | 1,226 | 1,194 | 1,194 | 0 | 60 | 32 | 0 / true |

Against the baseline (1,130 / 1,189 passed; 59 / 60 ignored; 32 unavailable), both suites gained exactly this milestone's 5 tests in `descriptor::host::m3ev_tests`. Ignored and unavailable are unchanged: the benchmark is not compiled into the crate.

**First attempt, recorded for completeness.** The first run of both suites, at `3acdd67`, ended with cargo exit 0, but the wrapper refused the log: `Unattributed test status in victory_gpu-….exe`. The V3 parent inherited its stability child's stdout, so the child's own libtest `ok` line was taken as the parent's result. `0334a37` makes the parent capture the child's output and forward only the `M3EV_STABILITY` / `VICTORY_UNAVAILABLE` lines. Only the parent/child plumbing changed: the stability rounds and their checks are the same. The counts above come from the rerun. The mutation guards (I1, V2, I2) do not use the child, so section 7 stands.

| Check | Result |
| --- | --- |
| Targeted: `m3ev_tests` | 5 / 5 passed |
| Asset policy (`xtask policy`, after this report) | `asset policy: 418 files ok` (418 tracked after the report commit) |
| `git diff --check f44dee9..HEAD` | clean |
| Rustfmt (new fixture file) | applied (`rustfmt --edition 2024`, repository `rustfmt.toml`) |
| Clippy (`-p victory-gpu --lib --tests`, short format, line numbers stripped) | 121 findings on both `f44dee9` and `0334a37`: the same set, none new. The one difference is that the existing `clashing_extern_declarations` warning for `K32GetProcessMemoryInfo` is now reported at `perf_audit.rs` instead of `perf_alloc_review.rs`, because V3 declares the same import with the same layout. The workspace CI form (`-D warnings`) still fails on these pre-existing findings; CI restoration stays deferred |
| Pre-commit policy hook on each commit | ok |

The local reports are `target/m1b-reports/51e8ed14-d81c-4be3-8112-3fa9e974e4ce` (default) and `target/m1b-reports/4a45cab5-c4d1-48f9-8d01-75b8c8cb3851` (all features). They were not committed.

## 10. Remaining blockers and technical debt

**V6 classification** of every open entry in `docs/technical-debt.md`, for *controlled synthetic* physical GPU validation (the protocol in section 11). Title workloads are out of scope.

**Actual blockers: none found.** No open item makes a bounded synthetic physical run unsafe, or its results uninterpretable, provided the protocol's stop conditions are in place. The protocol's gates are prerequisites but not debt: separate approval for the worker digest, the physical adapter and the run itself, as M2H established.

**Hardware-dependent questions.** These are what a physical run should answer:
- **TD-M3EB-3:** typed null UAV formats such as R11G11B10_FLOAT and the extended typed UAV formats. Check `CheckFeatureSupport` and confirm that null-UAV creation does not remove the device.
- **Relaxed casts** (`CastingFullyTypedFormatSupported`) and the sRGB decode precision measured in I2: same expected values, with a tolerance to confirm.
- **OPTIONS19** `AnisoFilterWithPointMipSupported`, which `sampler::aniso_point_mip` reads. Its fallback path has been exercised only on WARP.
- **TD-M3EA-4:** multisampled UAVs. They are refused today; confirm the capability before supporting them.
- **TD-M3D-7:** relay-copy concurrency. Its cost was measured on WARP only.
- **Section 6's transient memory reading.** Watch whether a similar spike appears on the physical driver.

**Non-blocking correctness or coverage limitations:**
- **TD-M3D-1..3:** the gate's regression tests re-implement production code.
- **TD-M3D-4..6:** `ClaimGuard` hardening windows.
- **TD-M3EA-1:** null CBV.
- **TD-M3EA-2:** null RTV dimension.
- **TD-M3EA-3:** DSV `Flags`.
- **TD-M3EA-5:** unknown-kind slots.
- **TD-M3EB-1:** `Refusal::Format` also counts permission and typed-depth refusals. A physical run should read the counter together with the per-cause log lines.
- **TD-M3EB-4:** the BC sRGB entries are inert.
- **TD-M3EC-1:** comparison function and border colour are not normalized.
- **TD-M3EC-2:** custom border colours of static samplers.
- **TD-M3EC-3:** the replay tool's samplers.
- **TD-M3EC-4:** an invalid filter with an out-of-range reduction is masked.
- **New coverage limits from section 4:** no translator, draw-path or graphics-pipeline sampling in these fixtures; no resource-state validation, since there is no Debug Layer on this host.

**Deferred performance and infrastructure debt:**
- CI restoration. Clippy `-D warnings` fails on the pre-existing findings, and this stays deferred as instructed.
- GPU-timestamp benchmarking.
- Longer soak runs. V3 is 200 rounds.

## 11. Proposed controlled physical synthetic validation protocol

This is proposed only and was **not executed**. Each run needs separate, explicit approval of:
- the exact candidate SHA and the worker executable's digest;
- the physical adapter (RTX 3070, by LUID and driver version);
- the run itself.

**Workload:** only the fixtures in this report (I1, V2, I2, I3, V3), plus the M3E-C sampling fixtures and the M2H worker groups. They run without `VICTORY_D3D12_WARP` on the named adapter, in an isolated worker process launched by a supervisor. Nothing title-derived is run: no title, assets or shaders other than the originals in this repository.

**Bounds per run:**
- at most 1,000 V3 rounds, in batches of 200 in fresh processes;
- textures of at most 1920×1080, at most 16 MiB each, at most 64 MiB live;
- at most 1 dispatch of at most 1 × 1 × 1 groups per list;
- total wall clock of at most 30 minutes.

**Device health:**
- `GetDeviceRemovedReason` after every descriptor write and every submission, as the fixtures do already;
- the D3D12 Debug Layer with GPU-based validation and DRED (auto-breadcrumbs and page-fault data) enabled on a first pass, and disabled on a second, timing pass;
- the InfoQueue drained after each fixture, with any error message failing the run.

**Resource budgets:**
- `IDXGIAdapter3::QueryVideoMemoryInfo` local usage sampled every round, within 512 MiB of the pre-run figure;
- process private bytes within 64 MiB of the round-50 figure, as V3 asserts, and never above 2 GiB.

**Stop conditions.** Any of the following stops the run immediately and sends no further submissions:
- device removed or hung;
- any validation-layer error;
- a numerical mismatch outside the tolerances of section 3;
- `REFUSED` or `sampler::NORMALIZED` changing where the fixture expects no change;
- a budget exceeded;
- a fence not completing within 2 s;
- a watchdog firing;
- a Windows TDR event (Event Log `Display` source, event 4101) during the run.

**Independent watchdogs:**
- the fixture's own child-process watchdog (300 s);
- a supervisor process that kills the worker after 30 minutes or after 10 s without its heartbeat line;
- the operator present for the run, with Windows TDR left at its default (not changed).

**Records, kept locally and summarized by hash in a report:**
- adapter, driver, OS build;
- per-fixture pass/fail with the panic text;
- the memory series;
- the DRED output if any.

Results add hardware evidence only for these synthetic workloads. They will not imply readiness for title workloads.

## 12. Readiness recommendation

**Recommendation: ready to request approval for the controlled synthetic physical validation of section 11, and nothing beyond it.**

The evidence on WARP:
- five integrated production-path fixtures with independently derived expected values;
- TD-M3EB-2 closed;
- a bounded stability run without refusals, normalizations or device loss;
- six of six compiled behavioural mutants detected;
- descriptor and sampler creation costs unchanged from M3E-A and M3E-C;
- both serial suites passing (section 9).

The evidence does **not** establish:
- correctness or stability on the RTX 3070 or any physical driver;
- anything about GPU time or frame rate;
- behaviour under the translator or the draw path;
- stability beyond 200 rounds.

The hardware-dependent questions in section 10 and the transient memory observation in section 6 are what the physical run should answer. This branch is not merged.
