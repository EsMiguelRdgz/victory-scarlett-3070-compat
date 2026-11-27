# M2V policy disposition and release validation

Reviewed 2026-11-27. This branch carries a report only. The removal proposal and RTX 3070 session require separate repository-owner approval.

## Merge identity and existing executable

Fetched integration/m2-validated-candidate at 3933348c30596c960a4574178e4aa2d06f14ee37. PR #3 has parents e6481d8624497b86e1ec38a9a45012753cdf9ab6 and 7008bfba5f36d3f8f14ef817f3e91110d5fbf07c. Both the merged tip and 7008bfb have tree d0f99e71e6f2035a548ab0ab9c09f30c7b8a9caf. The only difference from validated build source 8ce7f6c214d208f5150f7a765a5e2a06dac6e5f2 is the addition of docs/m2-integration-validation.md. Git object verification exited successfully.

Rehashed the existing 11,443,200-byte victory.exe in the prior M2 integration worktree under target/m2-integration-release/release. SHA-256 is f9f356ef3f35d66b5628dba10b84f4dee73c4a34794b517e53b8f632da7c181d, matching the recorded release digest. The executable was left unlaunched. The previous serial WARP results apply to the identical source. This review did not rerun the graphics suites, rebuild the release, or run physical graphics workloads.

## Asset-policy inventory and proposed disposition

The unchanged whole-tree checker returned 26 extension-allowlist failures. These exact paths and their content match cb769ec. I checked tracked path and basename references, the Cargo workspace and build/test roots, Cargo configuration, and CI. None of the 26 is a compilation, test, or CI input. The references include tool-to-tool links and historical documentation. The remaining references discussed below are archival provenance or instructions for specialized external workflows. The audit does not establish the absence of off-repository consumers.

Each row proposes removing that exact tracked path from the current tree after approval. A historical reference may retain its filename and identify the pinned source revision. Scope is the paths in this table, with no directory glob.

| Exact path | Dependency and disposition rationale |
| --- | --- |
| tools/ghidra-scripts/Decomp.java | Specialized entry point used by gd.sh and described in historical performance notes. |
| tools/ghidra-scripts/ExportTopics.java | Specialized topic export used by export-topics.sh and referenced in two historical notes. |
| tools/ghidra-scripts/Q.java | Specialized query entry point used by q.sh and cited in historical notes. |
| tools/ghidra-scripts/callers.py | Specialized analysis helper used by export-topics.sh and cited in historical notes. |
| tools/ghidra-scripts/d.py | Specialized helper cited by the critical-path analysis and historical notes. |
| tools/ghidra-scripts/devcalls.py | Specialized helper documented in the historical performance notes. |
| tools/ghidra-scripts/peutil.py | Shared library for the seven Python analysis scripts in this table. Treat their disposition as one unit. |
| tools/ghidra-scripts/refs.py | Specialized helper listed in historical performance notes. |
| tools/ghidra-scripts/refs2.py | Second specialized helper listed in historical performance notes. |
| tools/ghidra-scripts/sweep.py | Specialized helper used by export-topics.sh and cited in historical notes. |
| tools/ghidra-scripts/xs.py | Specialized helper used by export-topics.sh and cited in historical notes. |
| tools/patches/D1-silent-defects.patch | Historical patch. The policy inventory is its only tracked basename reference outside the patch directory. |
| tools/patches/F1-readback-set.patch | Historical patch. Inventory reference only. |
| tools/patches/V1-visual-fixes-host.patch | Historical patch cited in the analysis ledger. Retain the citation as provenance. |
| tools/patches/V1-visual-fixes-shader.patch | Historical patch. Inventory reference only. |
| tools/patches/V1-visual-fixes.patch | Historical patch. Inventory reference only. |
| tools/patches/faces-raw-views.patch | Historical patch. Inventory reference only. |
| tools/patches/foxA-needs-gpu.patch | Historical patch cited in the port-A notes. Keep the pinned archival pointer. |
| tools/patches/foxB-needs-gpu.patch | Historical patch cited in the port-B notes. Keep the pinned archival pointer. |
| tools/patches/loop-cap.patch | Historical patch. Inventory reference only. |
| tools/patches/merged-all.patch | Historical aggregate patch. Inventory reference only. |
| tools/patches/par-W-myokex.patch | Historical patch. Inventory reference only. |
| tools/patches/par-X-speed.patch | Historical patch. Inventory reference only. |
| tools/patches/par-Y-textures.patch | Historical patch. Inventory reference only. |
| tools/patches/par-Z-memory.patch | Historical patch. Inventory reference only. |
| tools/patches/probe.patch | Historical patch. Inventory reference only. |

Approve one removal-only commit with the 26 explicit paths above and no policy, license, or runtime edits. Keep 3933348 and its ancestors reachable. Retain LICENSE, historical documents, and attribution. Do not rename these files into allowed extensions. Leave the three compliant shell wrappers outside that removal diff. After approval, handle their dangling dependencies in an explicitly scoped companion documentation or wrapper change. The owner should confirm any external consumers before the retirement.

For sign-off on the proposed removal, require a staged name/status check with exactly 26 deletions, a staged and whole-tree asset-policy pass, and both locked serial WARP suites. If policy is the only test outcome that changes, the prior sole failed policy test should become a pass. Preserve the previous unavailable and ignored rosters. No removal, policy change, or wrapper change was made in this assignment.

## Separate formatting and lint follow-ups

- **Formatting only.** Pinned Rust 1.98.1 workspace rustfmt returned exit 1 with 3,894 diff hunks, matching the prior merged candidate's count. Start at the first reported changes in apps/victory/src/main.rs. The mechanical minimum for the workspace-wide gate is to apply the pinned formatter's changes to the failing workspace modules. Put its output in a separate commit and verify rustfmt, the staged policy, and whitespace checks. Keep formatting configuration, policy and handwritten semantic changes out of that commit.
- **Strict Clippy.** The all-feature, all-target keep-going run reported 76 distinct source diagnostics before four compilation summaries. The observed groups are 69 GPU, four loader, and three shader diagnostics. This is the visible backlog at this revision because a failed dependency can hide downstream lint diagnostics. There is no validated four-edit workspace fix.
- **First lint patch.** In crates/victory-loader/src/write_sites.rs lines 349 and 425, add explicit source and destination parameters to both transmute calls on each line using transmute::<usize, F>. Preserve the existing local function-pointer aliases and ABI. In the shader test targets, remove the unnecessary filter closure parentheses in emit/probe_tests.rs and replace the two err().expect(...) chains in emit/m2a_tests.rs with direct error assertions of equal scope. Use expect_err only if its success-type Debug bound is satisfied.
- **Remaining lint patch scope.** Apply machine-suggested mechanical edits individually where they preserve the declared MSRV and behavior. The largest groups were 22 manual is_multiple_of diagnostics and nine sort-by-key suggestions in victory-gpu. Preserve tie ordering for stable sorts. Review dead diagnostics code, feature gating, large enum variants and function signatures separately because these require semantic choices. Preserve existing lint levels. Repeat strict default and all-feature checks until both are green.

Commands used in this worktree. Raw policy and Clippy output is under target/m2v-policy.log and target/m2v-clippy.log.

~~~powershell
cargo +1.98.1 run --locked -p xtask --target-dir target/m2v-policy -- policy
cargo +1.98.1 fmt --all -- --check
cargo +1.98.1 clippy --workspace --all-targets --all-features --locked --keep-going --target-dir target/m2v-policy -- -D warnings
~~~

## Deferred RTX 3070 validation plan

### Authorization and isolation

1. Obtain approval for one specified session and immutable build, driver and case list. Prepare an offscreen synthetic worker with generated constants, ramps, textures, buffers and original shaders. Validate its CPU result oracles and failure handling on WARP first. Keep a separate output and cache directory per run. Reuse the machine-wide workload lease from tests/support/hardware_gpu.rs. The later approved harness must fail closed without the explicit authorization, a free lease and an unambiguous match to the intended NVIDIA RTX 3070 adapter. Log vendor, device and LUID, and verify the created device's LUID before submitting work. Disable fallback and prohibit concurrent physical validation jobs. Keep the lease until the worker exits.
2. Confirm other GPU workloads are idle through read-only observation. Keep launcher presets, clocks, power profiles, graphics settings, drivers and OS recovery settings as found. Record OS and driver versions, device identity, feature queries, release and fixture hashes, and room conditions if available. A mismatch or an unavailable capability ends or skips the affected case explicitly.

### Compatibility matrix

| Synthetic case | Oracle and acceptance |
| --- | --- |
| Integer and half arithmetic | Generated inputs exercise unsigned overflow, signed and unsigned min/max ties, signed half-to-integer saturation and NaN class, and opt-in packed half rounding. Check integer results and representable floating outputs bitwise. Report any format-permitted rounding alternatives separately. |
| Sampler path and LOD | Use original small textures with uniquely identifiable texels. Verify point versus linear sampler selection, signed XYZ offsets on an interior volume sample, and explicit integer mip and array slice in a 2D-array gather. Require exact expected values for the representable fixture values. Treat unsupported-cube and MUBUF-to-LDS rejection as compile-only checks. |
| Resource views and transfers | Generate a typed UNORM ramp and check legal sRGB decoding against the CPU curve with a predeclared 0.001 tolerance. Test force-one alpha and explicit alpha-to-red mapping. Verify same-format copies and permitted reinterpret copies byte-for-byte. Keep unsupported casts and stand-in cross-format conversion outside the pass criteria. |
| Declared capabilities | Record wave range, typed format casting, typed UAV stores and optional mesh support. Exercise only the approved, supported combinations. Report skipped capabilities and exact reasons. The excluded wave-lane and blend changes remain excluded. |

### Performance, memory and stop criteria

- Use one device and one queue with one submission in flight. Start with 64x64 surfaces, then try 512x512 and 1920x1080 if the prior stage meets correctness, timing and memory criteria. Keep each allocation plan under 512 MiB and projected process local usage under 70% of the reported local budget, whichever bound is tighter. Include resources, staging and known heap alignment. Query local and nonlocal usage and budget before allocation, after each allocation group, between sizes and once per second while measuring. Stop if local usage reaches 80% of the current budget, the budget shrinks below admitted headroom, telemetry fails, or any allocation fails. These are proposed validation limits. [DXGI budget and usage fields](https://learn.microsoft.com/en-us/windows/win32/api/dxgi1_4/ns-dxgi1_4-dxgi_query_video_memory_info)
- Measure cold and warm translation and PSO creation separately. Start each GPU measurement with up to 10 warm-up submissions. Take five rounds of up to 50 completed submissions per approved case, with one offscreen frame or batch per submission. Cap each case at 60 seconds and the session at 10 minutes. Log finished sample counts and report median and p95, GPU time from timestamps using the queue's frequency, and CPU submit/wait time separately. Check exact readback before timing and after each round. For comparisons pair runs under the same limits and order, record the spread, and flag a persistent p95 regression above 10% for review. A timed-out or incomplete round cannot qualify as a performance pass. [D3D12 timing](https://learn.microsoft.com/en-us/windows/win32/direct3d12/timing)
- Use an event-backed fence wait with a five-second per-submission deadline, followed by device and completion checks. Stop immediately on timeout, a removed, reset or hung device, a failed queue call, a completed-fence value of UINT64_MAX, a correctness mismatch or a worker crash. On removal capture the first HRESULT, GetDeviceRemovedReason, last completed submission, memory samples and readily available DRED data from the synthetic process. No retries, new submissions, allocator reuse or driver reset. A supervisor stops the owned child if it fails to exit after a short grace period. A later run requires an explicit operator decision. [D3D12 removal and fence behavior](https://learn.microsoft.com/en-us/windows/win32/api/d3d12/nf-d3d12-id3d12device-getdeviceremovedreason)
- Save adapter identity, run mode, hashes, case dimensions, data seeds, capability decisions, budget peaks, result and timing samples, and stop reason in local logs. The release hash is verified for handoff. Code cleanup and physical execution remain separate approval decisions.
