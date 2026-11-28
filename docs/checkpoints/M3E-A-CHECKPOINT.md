# M3E-A checkpoint (hand-over)

> **Closed.** The validation finished in the original session: default 1,116 passed and all features 1,175 passed, 0 failed, 58 / 59 ignored, 32 unavailable. The report (`docs/m3e-a-view-correctness.md`, §7) is complete and committed. Nothing is left to resume; the record below is kept as written.

This file was written to preserve progress before a usage limit. Resume from here. **Do not merge.**

## Where the work is

| Item | Value |
| --- | --- |
| Repository | `EsMiguelRdgz/victory-scarlett-3070-compat` (private) |
| Branch | `claude/m3e-a-view-correctness` (pushed to `origin` with this checkpoint) |
| Baseline | `6303eff94ef88a2bc9b31b7f644fac7ca737394a` (PR #10), tree `f4e81d7be42c499e6475734810d5aea921395843`, verified |
| Source HEAD (implementation + tools) | `93f6f300c091b6366b99fe1c2f85697dacfa1973` |
| Commits on the branch | `91ae3e4` feat (E1, E2, E4 and tests) → `93f6f30` tools and lint → this checkpoint commit (docs only) |
| Worktree | `D:\Victory Scarlett\Source\vs-m3e-a` |
| Baseline comparison worktree | `D:\Victory Scarlett\Source\vs-m3ea-baseline` (detached at `6303eff`, clean; only for the benchmark) |

## Implementation status: complete

- **E1:** `descriptor::views::rebase_srv` rebases 2D and 2D-array SRVs of held copies, and `resource::first_mip` reads 2D-array views.
- **E2:** `descriptor::views` validates SRV, UAV, RTV and DSV before `Create*View`. `Host::rtv` / `Host::dsv` return `Option`; `Host::null_rtv` covers bound slots.
- **E4:** `null_kind` / `null_srv_desc` make the whole-texture null of the texture's dimension and keep typed formats in nulls.
- **Tests:** `descriptor::views::tests` (4) and `descriptor::host::m3ea_tests` (6). All 10 pass on WARP; adjacent module suites pass too (181 in-process plus child tests).
- **Mutation:** `tools/m3ea/mutate.ps1`, 11/11 detected, source restored exactly.
- **Benchmark:** `tools/m3ea/view-bench.rs`, done; results are in the report §6. On the baseline, an out-of-range SRV removes WARP's device.
- **Clippy:** 124 → 124 once `too_many_arguments` is allowed on the test helper. Rustfmt has been applied to the new files.
- **Debt register:** TD-M3EA-1 to TD-M3EA-5 added to `docs/technical-debt.md`.
- **Report:** `docs/m3e-a-view-correctness.md` is complete except §7 (`@@VALIDATION@@` placeholder).

## Pending validation

The standardized serial suites were started on `93f6f30` in the background at checkpoint time. They may not have finished:

- Default: `tools/test-synthetic.ps1 -TargetDir target/m3ea` writes its output to `D:\Victory Scarlett\Source\m3ea-default.txt`, and its report directory to `D:\Victory Scarlett\Source\vs-m3e-a\target\m1b-reports\6ef78c44-ada8-4806-92a7-f7ec4f958d7a\` (`cargo.log`, then `report.json`).
- All features: `-Diagnostics`, output to `D:\Victory Scarlett\Source\m3ea-diag.txt`, report under a new GUID in `target\m1b-reports\`.
- Status lines (`default exit`, `diag exit`, asset policy, whitespace, `done`) go to `D:\Victory Scarlett\Source\m3ea-status.txt`.

Expected counts: default **1,116** passed, the baseline's 1,106 plus the 10 new tests, with 58 ignored and 32 unavailable. All-features **1,175**, the baseline's 1,165 plus 10, with 59 ignored and 32 unavailable. The benchmark is not compiled into the crate, so the ignored counts do not change.

## Uncommitted changes

None after this checkpoint commit. All source, tests, tools, the report draft, the debt register and this file are committed and pushed. Untracked and local only: benchmark JSONL under `vs-m3e-a\target\m3ea-bench\` (hashes in the report), and the suite logs listed above.

## Exact next action

1. In `D:\Victory Scarlett\Source\vs-m3e-a`, check that HEAD is this checkpoint commit and the tree is clean (`git status --short`).
2. If `m3ea-status.txt` does not end with `done`, or either suite did not finish, re-run both serially:
   ```powershell
   pwsh -NoProfile -File tools/test-synthetic.ps1 -TargetDir target/m3ea
   pwsh -NoProfile -File tools/test-synthetic.ps1 -Diagnostics -TargetDir target/m3ea
   cargo +1.98.1 run --locked -p xtask --target-dir target/m3ea-xtask -- policy
   git diff --check 6303eff HEAD
   ```
3. From each `report.json`, read `cargoExit`, `complete`, `entered`, `executed`, `counts` (passed, failed, ignored, unavailable) and the unique `binary::test` count. Replace `@@VALIDATION@@` in `docs/m3e-a-view-correctness.md` §7 with a table in the format of `docs/m3d-integration.md`, plus the policy and whitespace results.
4. Commit the report as `docs(m3e-a): view correctness report` and push `claude/m3e-a-view-correctness`. Record the source SHA (`93f6f30…`) and the report commit SHA.
5. Stop. Do not merge, and do not start M3E-B.
