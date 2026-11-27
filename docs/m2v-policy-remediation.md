# M2V-B policy remediation

The owner approved the 26 paths listed in [the M2V inventory](m2v-release-validation.md). The starting commit was `18a5cb4d6ea13392a80e37431bb756195f659412` on `codex/m2v-release-validation`, descended from integration commit `3933348c30596c960a4574178e4aa2d06f14ee37`.

## Scope and policy evidence

| Commit | Change | Verification |
| --- | --- | --- |
| `9017a2adb7ed1790ae6df1db5a91ba115e67a605` | Removed three Java files, eight Python files and 15 historical patch files. | The 26 unique inventory paths matched the earlier checker output. The staged name/status diff contained exactly one deletion per path. Staged policy checked zero added or modified files. Whole-tree policy passed on 367 tracked files. |
| `b78839b034501a5fc172f2053941a6681ec894ed` | Retired the dependent entry points in place. | The staged diff contained only `gd.sh`, `q.sh` and `export-topics.sh`. Staged policy passed on all three. Each wrapper printed its own retirement notice to stderr and exited 1 under Git Bash. |

The original files and attribution remain in the parent of the removal commit. The changes before this report are confined to the approved paths and wrappers. The policy, licenses, historical documentation, production runtime, build inputs and test harnesses retain their original contents. Repository-wide formatting and Clippy cleanup remain separate work.

## Serial WARP results

Both runs at `b78839b` exited 0 and completed all 17 harnesses. Comparison by harness binary, test name and status found exactly one transition in each configuration. The xtask test `policy::tests::repository_passes_policy` changed from failed to passed. Every ignored and unavailable test retained its prior status.

| Configuration | Passed | Failed | Ignored | Unavailable | Entered |
| --- | ---: | ---: | ---: | ---: | ---: |
| M2 integration default | 1,028 | 1 | 48 | 30 | 1,059 |
| M2V-B default | 1,029 | 0 | 48 | 30 | 1,059 |
| M2 integration all features | 1,087 | 1 | 49 | 30 | 1,118 |
| M2V-B all features | 1,088 | 0 | 49 | 30 | 1,118 |

Entered includes tests that reported an unavailable capability. The default run executed 1,029 tests to a pass or failure and the all-feature run executed 1,088. Both used the existing WARP harness with physical authorization unset. Hardware-only paths recorded capability refusals. No physical GPU workload was run.

| Suite | Baseline report ID (M2 integration worktree) | Remediation report ID (this worktree) |
| --- | --- | --- |
| Default | `f2e5bad0-b1e3-4a26-8ba1-255d823fa7ac` | `ce826b8b-4640-4c9b-9085-68ed2ae84afd` |
| All features | `2de14369-4229-488b-9e64-ff2cb97dfb68` | `6fe6935b-3700-4f41-accd-6d95ff03bebd` |

## Release and integration handoff

After both runs, the existing `target/m2-integration-release/release/victory.exe` in the M2 integration worktree measured 11,443,200 bytes. Its SHA-256 was `f9f356ef3f35d66b5628dba10b84f4dee73c4a34794b517e53b8f632da7c181d`, matching the validated release. Verification read the executable without launching or rebuilding it.

Recommend integration approval for this policy remediation. The prior policy failure is resolved, the synthetic results show no regressions, and the existing release hash matches. Physical GPU validation and repository-wide rustfmt and Clippy cleanup remain deferred.

## Reproduction

From the worktree root, run the two synthetic commands in sequence. The runner pins Rust 1.98.1, uses the locked workspace, clears inherited test overrides, sets `VICTORY_D3D12_WARP=1` and requests one harness thread. It writes raw output and per-test JSON under `target/m1b-reports/<run-id>/`. The staged check evaluates the index at the time of invocation.

```powershell
cargo +1.98.1 run --locked -p xtask --target-dir target/m2v-policy -- policy --staged
cargo +1.98.1 run --locked -p xtask --target-dir target/m2v-policy -- policy
pwsh -NoProfile -File tools/test-synthetic.ps1 -TargetDir target/m2v-policy
pwsh -NoProfile -File tools/test-synthetic.ps1 -TargetDir target/m2v-policy -Diagnostics
```
