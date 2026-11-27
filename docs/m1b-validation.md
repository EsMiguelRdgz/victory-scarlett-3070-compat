# M1B independent validation

Reviewed on 2026-11-27 in the isolated codex/m1b-validation worktree. The implementation is `da4ffd2458d1bc2dbe02966fdf1546f9bf30fb55`. The starting revision matched the local origin/m1-compat tracking ref. Git fsck --full --strict finished with no diagnostics. The primary checkout remained on m1-compat with a clean status.

## Starting history

| Commit | Verified change |
| --- | --- |
| cb769ec7da59ff6d886af14fbd6459879638ca80 | Recorded a release executable hash in the milestone report |
| 8fbb0bad9ae4c4b8f39a1231a0a5cd95a0bdaae2 | Milestone report and baseline findings |
| 795c676b5b1a4978405a5d34aa983d1f941f5727 | XMA measurements |
| 00b445f2ba532734bb263985678808193693a398 | Restored the RGBA16F R9G9B9E5 stand-in |
| ae83032648e34fc032c3422ba7cf50a95a157dbb | Escaped the shader-cache key's NUL in the source |
| 7aa4c4c0fd100ffd446ff232c25be827a90fad9d | Five baseline test corrections |
| 64fe7064353e0c909b5daaa950bf3488fdf29276 | WARP by default in the GPU unit host |

These form a contiguous unsigned chain above 707d7d92af791f62ab2d189ae941dacc5cc9dff1. Verification checked commit objects and ancestry. Existing executable hashes in the milestone report were retained as historical records.

## Environment and results

AtlasOS installation markers were present in the registry and Windows directory. The host reported Windows Professional 26H2 build 26300.9974. Rust 1.98.1 (48a229ceaefd4985c50990b14116b6d856af0985), MSVC x86-64, with rustfmt and Clippy installed, compiled the locked baseline into a fresh build directory in 1m 38s. Default and all-feature test targets compiled after the changes. The test-only suite excludes doctests.

| Configuration | Discovered | Entered | Executed | Passed | Failed | Ignored | Unavailable |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Default features | 1,082 | 1,035 | 1,005 | 1,004 | 1 | 47 | 30 |
| All features | 1,142 | 1,094 | 1,064 | 1,063 | 1 | 48 | 30 |

Entered includes tests that reported an unavailable capability. Executed counts passed and failed cases. Each report reconciled all 17 top-level harness summaries. The default replay binaries had zero registered tests under their feature gates. The diagnostics replay dispatched on WARP, compared the recorded and replayed outputs, and observed the mesh draw. The separately compiled large replay was ignored. Lock regression tests used a separate process and a temporary global object name without constructing a GPU device.

Default report directory under target/m1b-reports is 903d0f6f-7c8d-410f-b6e0-56c4682115f3. The full diagnostics report is fa33e130-e6ee-4b7b-84a8-1baf07ca5cf1. Each contains cargo.log and report.json. Both returned exit 1 for repository_passes_policy. The two indirect budget tests, HLE unmap test, unmap notification test, and callhook tests corrected in 7aa4c4c passed.

## Adapter and capability audit

- Shader unit hosts previously tried the default adapter whenever a case supplied false. Standard draw and compiler fixtures now use verified WARP by default. Hardware variants require a test opt-in. Four-lane WARP cannot establish 32-lane row behavior or every fixed-wave behavior.
- The GPU unit host had a WARP default. The indirect benchmark harness, wide-indirect test, separate on-card rig, tiled-resource card switch, and child run of new_blocks_under_readers had additional device paths. Each physical path now acquires a global workload lease before creating a device. In-place fixtures were already software-checked. The staged test changes did not alter shader lowering.
- The replay integration previously created a default device and its player could fall back to a default adapter. Its synthetic capture and replay now explicitly request software. The ignored large replay takes a physical lease for its recording and playback. Normal CLI replay retains its recorded-adapter selection. The loader probe builds a repository-owned fixture. Census uses temporary paths and its child CLI does not construct a graphics device.
- The workload lease is a Windows global named kernel object shared by cooperating test binaries. It requires VICTORY_TEST_HARDWARE_GPU=1, --exact and --test-threads=1. A competing handle causes a refusal. The handle lives through the device workload. The synthetic runner clears Victory and Rust test environment overrides and exercises WARP only.
- A broad search for host/harness presence checks found 88 source sites, including production code and repeated helpers. It cannot establish an 88-test count. The completed suites observed 30 marked unavailable tests each, including four GPU tests and 26 shader tests. Missing compilers, fixed-wave or vendor requirements, and unauthorized hardware account for those results. This is a measured lower bound on capability gaps. Legacy branches that return without markers remain a limit of the text-based reporter.

## Observed unavailable tests

Both configurations recorded these same 30 tests as unavailable. Detailed reasons are in report.json. The ignored indirect benchmark can log child exit codes without asserting child success, so its parent result is not an assertion of successful execution.

- `indirect::tests::card_runs_wide_indirect_dispatches`
- `pipeline::host::tests::depth_bounds_pipeline_loads_and_filters_draws`
- `pool::pages::migrate::tests::a_moved_copy_keeps_its_texels`
- `pool::pages::tests::a_copy_on_pages_is_mapped_and_gives_its_pages_back`
- `emit::diff_tests::float_semantics_are_the_consoles`
- `emit::diff_tests::translated_compute_matches_pc`
- `emit::diff_tests::translated_mesh_shaders_draw_as_pc_ones`
- `emit::diff_tests::translated_shaders_draw_as_pc_ones`
- `emit::permlane_tests::permlane_rows_and_inactive_sources`
- `emit::valu_tests::ds_min_max_f32_order_floats_and_return_the_old_value`
- `emit::valu_tests::lds_subtractions_get_a_pipeline_and_stay_atomic`
- `emit::valu_tests::rdna_forms_give_what_the_spelled_out_ones_give`
- `emit::valu_tests::v_permlane16_and_x16_read_the_lanes_their_selectors_pick`
- `emit::wave64_tests::a_16_bit_sum_rounds_to_nearest_when_asked_to`
- `emit::wave64_tests::a_lane_mask_joined_with_a_number_is_read_as_the_number_it_is`
- `emit::wave64_tests::a_sum_of_halves_over_the_wave_is_the_consoles_tree_bit_for_bit`
- `emit::wave64_tests::a_sum_of_halves_where_lanes_have_left_is_the_consoles_tree_bit_for_bit`
- `emit::wave64_tests::a_sum_of_halves_where_not_every_lane_runs_on_a_wave_of_64`
- `emit::wave64_tests::a_wave_or_inside_a_lane_branch_needs_the_branch_wave_wide`
- `emit::wave64_tests::a_wave_sum_of_doubles_is_the_consoles`
- `emit::wave64_tests::a_wave_value_used_past_a_lane_branch_takes_the_paired_form_not_an_approximate_one`
- `emit::wave64_tests::paired_lanes_loop_apart_and_meet_the_other_wave_at_the_barrier`
- `emit::wave64_tests::paired_lanes_or_a_wave_inside_a_lane_branch`
- `emit::wave64_tests::paired_lanes_permute_shift_and_write_lanes_of_both_halves`
- `emit::wave64_tests::paired_lanes_share_lds_and_lanes_across_halves_without_barriers`
- `emit::wave64_tests::paired_lanes_sum_halves_as_the_consoles_tree`
- `emit::wave64_tests::partial_dispatch_with_a_cross_half_wave_op_runs_in_32_lane_waves`
- `emit::wave64_tests::scc_of_a_mask_operation_joined_with_a_scalar_test_needs_the_skip_wave_wide`
- `emit::wave64_tests::some_lane_of_a_mask_is_a_number_the_whole_wave_agrees_on`
- `emit::wave64_tests::two_reductions_that_share_their_end_translate_as_two_sections`

## Numerical evidence and checks

The VALU shared runner now rejects empty input fixtures and counts completed inputs. The permlane runner counts successful dispatches. Cube LOD and waterfall report zero dispatches. Shader differential checks reject unknown fixture selections and check output lengths before comparing zipped results. Their optional console compiler was unavailable. The median fixture covers three adjacent binary32 values and compares exact finite bits, including positive zero. Texture prefix detiling now requires both reads to succeed before comparing their bytes. The generated numerics and synthetic replay were tested without title assets.

Full workspace rustfmt is red, including existing unrelated files such as apps/victory/src/main.rs. The standalone lock helper passes rustfmt and the staged diff passes git diff --cached --check. Default and all-feature strict Clippy stop at four existing missing-transmute-annotation diagnostics in victory-loader/src/write_sites.rs. The detile test's previously reported operator-precedence lint was corrected. These checks did not justify a repository-wide formatting or lint cleanup.

The baseline and both post-change workspace runs reproduce 26 policy violations. There are 11 existing Java/Python files under tools/ghidra-scripts and 15 existing patch files under tools/patches. The staged policy passed the implementation's 25 changed files. The whole-tree policy and staged pre-commit hook were kept active.

## Reproduction

Commands use PowerShell 7 in the isolated worktree.

~~~powershell
git fsck --full --strict
cargo +1.98.1 test --workspace --locked --no-run --target-dir target/m1b-fresh
pwsh -NoProfile -File tools/test-synthetic.ps1
pwsh -NoProfile -File tools/test-synthetic.ps1 -Diagnostics
cargo +1.98.1 fmt --all -- --check
cargo +1.98.1 clippy --workspace --all-targets --locked -- -D warnings
cargo +1.98.1 clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo +1.98.1 xtask policy
cargo +1.98.1 xtask policy --staged
~~~

Extend capability markers through the remaining legacy early returns before treating every libtest pass as proof of execution. Keep automated WARP runs serial within each process. Resolve the existing source-policy and lint failures in separate changes with repository-owner review. No physical graphics test or proprietary title was run.
