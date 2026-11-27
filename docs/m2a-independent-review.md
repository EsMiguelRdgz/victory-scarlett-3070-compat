# Independent M2A shader correctness review

Reviewed 2026-11-27. The nine commits form a linear chain from cb769ec7da59ff6d886af14fbd6459879638ca80 to 9b6782f8fbc192b7810c4c4fe8f82e445f1fc644. Baseline and candidate used separate detached worktrees and target directories on the same AtlasOS host. The review ran no physical GPU workload and used repository-owned synthetic inputs.

## Acceptance by commit

| Commit | Decision | Evidence and limits |
| --- | --- | --- |
| 7b081a905c28361cc8b247a4d390ef35fca80cd5 | Accepted | The sampler branch changes the current emit block. Packing must follow the merge phis to preserve SSA dominance. The validator accepted the module and WARP produced 0x44004200 for point and 0x42004000 for linear. Those are the binary16 pairs (3, 4) and (2, 3) from the generated two-texel ramp. |
| 2e804a617e3d053c63346fb8cc7a5467cd8655ec | Accepted with limitations | MUBUF LDS loads have a memory effect without a VGPR result. The dword fixture verifies the decoded flag and the explicit Unsupported result. This is a rejection path and provides no numerical LDS execution. The claim that Fields::Flat lacks an LDS flag is rejected. The decoder reads bit 13 for global and scratch too. The tracked global-load path can treat that case as a VGPR load and the effect classifier still excludes global_load. Cover these separately or document the unsupported coverage gap. |
| acba602dbea77907995591320ae5cb896b3712c8 | Accepted | AMD SOP2 specifies full-width unsigned overflow for shift-add and the strict comparison selecting S0 for signed and unsigned min/max. Seven shift-add and nine min/max cases checked result and SCC on WARP. The fixtures distinguish shift overflow, add overflow, a nonzero result without overflow, sign and ties. Cases use literals, so runtime-valued inputs would add code-generation coverage. |
| 080f11d8b59201c605c193e3bd4f54bda58117bd | Requires further evidence | AMD specifies the low five or six lane-index bits and ignores EXEC. Wave32 constant 33 becoming 1 and no guard select were verified in optimized IR, and DXIL validation passed. Four-lane WARP did not dispatch the fixture. Wave64 pairing, a runtime lane index, and an inactive lane read after reconvergence remain unverified. |
| 55a7aea6a61675b6507e1f74d5bb8b225da16c29 | Accepted with limitations | RDNA2 defines truncation and saturation for half-to-integer conversion. The signed fixture verified absence of fcmp uno in the generated IR and exact numerical results for both quiet NaN signs, infinities, saturation, negative zero and signed fractions. The unsigned path shares the change but has no separate numerical case here. WARP supplies no evidence of the reported NVIDIA fast-math failure mechanism. |
| cd8ba4401f7f5ddefd5a9e7e3d626ec2fc0028c8 | Accepted with limitations | The opt-in path uses the existing nearest-even helper. The exact halfway sum 3 + 3/1024 rounds to half 0x4202. Packed add returned 0x42024202 and mixlo returned 0x4202. The disabled path was validated structurally. Mixhi, other packed opcodes, denormals, exceptional inputs and MODE-controlled rounding remain outside this fixture. |
| a0395313ac3b9a6bc9ecd751a399b5f11e1cb803 | Accepted with limitations | AMD defines signed six-bit fields at 5:0, 13:8 and 21:16. The reference x + 4y + 16z gives 37, 5 and 50 at the three offset texels. WARP read those values. This verifies the tested point-sampled mip-zero 3D path. Additional address modes, dynamic offsets and other sampling families remain open. |
| e15fe55768f4546b9a9963e0d3ce4219b87a7054 | Accepted with limitations | AMD lists explicit-level gather for 2D and 2D-array forms. DXIL gather has no explicit mip operand. Four DXIL loads from mip 1, slice 1 produced [32, 33, 31, 30] in gather order. Cube returned Unsupported. The load emulation clamps texel coordinates, so a wrap sampler at the left edge can differ even though the interior case passes. Fractional levels, slice ties, _L_O, border addressing and other dimensions lack numerical coverage. |
| 9b6782f8fbc192b7810c4c4fe8f82e445f1fc644 | Requires further evidence | The candidate counts reproduced. The report overstates execution coverage and misstates the global/scratch LDS decoder. Update those claims and identify the staged policy scope. No performance or physical-driver claims were independently measured. |

Architecture references are AMD 70648 sections 8.1.5, 8.2.5, 9.1, 12.1, 12.8 and 12.12, and Microsoft's DXIL specification sections on texture operations and module validation. [AMD RDNA 2 ISA](https://www.amd.com/content/dam/amd/en/documents/radeon-tech-docs/instruction-set-architectures/rdna2-shader-instruction-set-architecture.pdf) [Microsoft DXIL specification](https://github.com/microsoft/DirectXShaderCompiler/blob/main/docs/DXIL.rst)

## Executed evidence

| Worktree | Passed by libtest | Failed | Ignored | Registered |
| --- | ---: | ---: | ---: | ---: |
| Pristine cb769ec | 304 | 5 | 5 | 314 |
| Candidate 9b6782f | 314 | 5 | 5 | 324 |

All ten new tests completed and passed. Seven dispatched numerical WARP fixtures. One tested optimized IR plus DXIL validation only, and two checked the lowering error without creating DXIL. Eight tests called the DXIL validator. These are raw harness counts and include existing capability exits, such as four absent console-compiler comparisons.

The before/after failed test names were identical.

- emit::valu_tests::ds_min_max_f32_order_floats_and_return_the_old_value
- emit::valu_tests::lds_subtractions_get_a_pipeline_and_stay_atomic
- emit::valu_tests::v_permlane16_and_x16_read_the_lanes_their_selectors_pick
- emit::valu_tests::whole_wave_f64_sum_and_cvt_f32_f64
- emit::wave64_tests::a_lane_mask_joined_with_a_number_is_read_as_the_number_it_is

Four failed during PSO creation for fixed-wave cases. The fifth observed a ballot of 15 and expected 4,294,967,295. The adapter reported a four-lane wave range. These failures predate the candidate and represent insufficient WARP coverage. They should surface as unavailable in the shared runner.

Three additional bounded eight-thread WARP trials finished with the same 314/5/5 counts and the normal failing-harness exit 101. The reported access violation did not reproduce. Older repository comments document WARP compiler crashes in concurrent tests and the new M2A fixture dispatches do not share the existing shader mutex. The responsible module and call site remain unknown without an exception stack. Use one test thread by default and verify the WARP software flag before device creation. Prefer the M1B capability and adapter gates for integration.

## Cache and asset-policy checks

The existing victory-gpu build script produced cbc2e1e2dcad39d9760081bb8e3ac27d7896afafe260291ef228da7206ffbe70 for the clean baseline and 6c0a09497b0a8504bbf70617478edc0672cd8645180bcb3f0ed2e968110b66f7 for M2A. The DXIL disk-cache key consumes that fingerprint and the translator switch fingerprint. A rebuilt executable therefore selects different keys automatically. Warm the cache again if needed. Retain old caches while testing rollback. Treat pre-generated DXIL and captured replay outputs as revision-specific where they bypass translation.

The candidate whole-tree policy check failed on the same 26 Java, Python and patch paths as the baseline. A staged check using a temporary index with the six changed paths passed. That difference explains how changed assets can pass while repository_passes_policy fails. Both checks retain their existing rules.

## Integration blockers and reproduction

Require a software-only automation configuration that reports fixed-wave unavailability, correct the M2A evidence and LDS scope claims, and decide the supported fallback for affected LDS and explicit-level gather inputs. Accepting an explicit rejection prevents wrong output but can replace a previously accepted shader with a translation error. The current tests contain no production incidence evidence. A follow-up should cover dynamic sampler addressing and paired writelane execution before claiming general behavior. The pre-existing whole-tree policy remains a CI blocker.

PowerShell 7, in separate detached worktrees, with a fresh target path per revision. Clear inherited Victory test variables first.

~~~powershell
Get-ChildItem Env:VICTORY_*, Env:RUST_TEST_* | ForEach-Object { Remove-Item "Env:$($_.Name)" }
$env:VICTORY_WARP = '1'
cargo +1.98.1 test -p victory-shader --lib --locked --target-dir target/review -- --test-threads=1 --show-output
cargo +1.98.1 xtask policy
~~~

Local raw logs are target/m2a-review.log and target/m2a-parallel-1.stdout.log through target/m2a-parallel-3.stdout.log in the candidate checkout and target/m2a-baseline.log in the baseline checkout. No merge was performed.
