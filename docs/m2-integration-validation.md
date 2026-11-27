# M2 integration validation

Validated on 2026-11-27 in the isolated codex/m2-integration-validation worktree. The fetched candidate was e6481d8624497b86e1ec38a9a45012753cdf9ab6. The validated source and release build commit is 8ce7f6c214d208f5150f7a765a5e2a06dac6e5f2. This report was committed afterward. The protected m1-compat tip remained cb769ec7da59ff6d886af14fbd6459879638ca80.

## Merge and selection audit

Git object verification finished without errors. The two GitHub merge trees matched Git's reconstructed automatic merge results.

| Pull request | Verified merge | Parent tips | Inherited result |
| --- | --- | --- | --- |
| #1 | c1bd5c9e68afbd9996fd69cf64e9302a97065f12 | e0b64cb and b098255 | M1B gates and reporting plus M2B fixtures, compatible casts and missing-alpha SRV mapping |
| #2 | e6481d8624497b86e1ec38a9a45012753cdf9ab6 | c1bd5c9 and acba602 | M2A SSA dominance, explicit MUBUF LDS rejection and scalar SCC |

The follow-up applies the lowering changes from 55a7aea, cd8ba44, a039531 and e15fe55 and their generated regression fixtures. It includes only the test-side IR queries needed for unordered comparison detection and select counts. The production delta against e15fe55 in lower.rs is the restoration of the original wave-lane write. Commit 080f11d and its lane-specific fixture were excluded. Commit 5c8964e and its destination-alpha blend rewrite were excluded. The earlier WARP probe found red 0.25 on native RGB9E5 and 0.5 with that rewrite at source alpha -0.5.

## Compilation and serial WARP results

Rust 1.98.1 (48a229ceaefd4985c50990b14116b6d856af0985), x86_64-pc-windows-msvc, compiled the locked workspace in the new target/m2-integration-validation directory. The first default build took 1m 44s and the first all-feature build took 1m 12s, before their test runs. The final code was exercised in both configurations after the format-capability checks were tightened. The 17 top-level lib, bin and integration harnesses reconciled against their summaries. Doctests are outside the synthetic runner's scope.

| Configuration | Registered | Entered | Executed | Passed | Failed | Ignored | Unavailable |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| M1B default baseline | 1,082 | 1,035 | 1,005 | 1,004 | 1 | 47 | 30 |
| Combined default | 1,107 | 1,059 | 1,029 | 1,028 | 1 | 48 | 30 |
| M1B all-feature baseline | 1,142 | 1,094 | 1,064 | 1,063 | 1 | 48 | 30 |
| Combined all features | 1,167 | 1,118 | 1,088 | 1,087 | 1 | 49 | 30 |

Both configurations add 24 passes and one ignored allocation measurement. The failure and unavailable-test rosters match M1B exactly. The sole failure is policy::tests::repository_passes_policy. The reports are under target/m1b-reports/f2e5bad0-b1e3-4a26-8ba1-255d823fa7ac and target/m1b-reports/2de14369-4229-488b-9e64-ff2cb97dfb68. Each contains cargo.log and report.json. Entered includes unavailable tests. Executed counts tests that passed or failed.

The runner clears inherited Victory and Rust test environment overrides, requests WARP and serializes each harness. The inherited named Windows workload lease and explicit hardware opt-in remain active. The Claude fixture uses the shared software-verified adapter selector and indirect WARP turn. Missing WARP, typed casting, and required format capabilities report unavailability before an unsupported graphics operation. Queue and fence setup errors fail after device creation. Each fixture fence wait has a 30-second bound and checks the wait result before reset. Shader fixtures use the shared shader WARP mutex. Diagnostics replay exercised a WARP capture and replay, including an indirect mesh draw. The large replay and physical probes remained outside execution. No physical GPU workload was run.

## Evidence by feature

| Feature | Evidence and boundaries |
| --- | --- |
| SSA and scalar SCC | WARP checked point and linear half packing and exact min/max and shift-add values with their SCC bits. |
| MUBUF LDS and unsupported gather | Two fixtures check explicit translation errors without dispatch or DXIL validation. Global and scratch LDS remain open. |
| Signed FP16-to-integer | WARP checked signed quiet NaNs, saturation, infinities, signed fractions and zero. The fixture checks the optimized module for unordered FP comparison. The unsigned path shares the fix and has no separate numerical case. |
| Half rounding override | The enabled packed-add and mixlo cases produced 0x42024202 and 0x4202. The disabled path was checked structurally and by DXIL validation. The select count is a structural check. Mixhi and broader packed-op coverage remain open. |
| 3D sample offset and explicit array LOD | WARP read 37, 5 and 50 from the generated volume. The array gather read [32, 33, 31, 30] from mip 1, slice 1. Cube returns Unsupported. Sampler address modes at the edge, fractional LOD and other dimensions remain outside that numerical evidence. |
| DXIL | Nine M2A tests passed in each configuration. Seven dispatched numerical fixtures and validated their DXIL. The two rejection fixtures check the error path. |
| Typed format casting and missing alpha | The sRGB ramp was within 1.2e-7 absolute error. Default or absent mapping read [0.5, 0.25, 2, 1]. An explicit alpha-to-red mapping read [1, 0.25, 2, 1]. The approved helper coverage includes 201 footprint descriptions with zero mismatches. Production stand-in cross-format copy remains unresolved. |

Touched fixture modules passed their targeted rustfmt check. Workspace rustfmt remains red, including the inherited differences in apps/victory/src/main.rs. Strict all-feature Clippy stopped at the same four missing transmute-annotation diagnostics in victory-loader/src/write_sites.rs as M1B. The staged whitespace check passed.

## Cache and separate release artifact

The unchanged build script computed d4534369d40f2220f83cf8d47cb0507a8b7fadd37f106684eccbea83217eec2f for the starting integration tree and dd55c5f6d4177b4cbeb8c34e393989eda1be04721f9e0ede77a7fd3236ce1347 for the follow-up. The rebuilt runtime incorporates it into the shader cache key. Existing files can coexist under their previous keys.

Release build command was cargo +1.98.1 build --release --locked -p victory --target-dir target/m2-integration-release. The executable is target/m2-integration-release/release/victory.exe, 11,443,200 bytes. SHA-256 is f9f356ef3f35d66b5628dba10b84f4dee73c4a34794b517e53b8f632da7c181d. The release build finished in 1m 11s. The executable was hashed and left unlaunched. Previous executables and build directories were preserved.

## Existing policy violations

All 26 paths below were unchanged from cb769ec. Whole-tree policy reported an extension allowlist violation for every path. The staged hook passed the modified files. Keep the policy active. Each path needs removal from the tracked tree or an owner-approved disposition consistent with policy. No paths, exceptions, policy code, or prior history were removed or altered.

- `tools/ghidra-scripts/Decomp.java`
- `tools/ghidra-scripts/ExportTopics.java`
- `tools/ghidra-scripts/Q.java`
- `tools/ghidra-scripts/callers.py`
- `tools/ghidra-scripts/d.py`
- `tools/ghidra-scripts/devcalls.py`
- `tools/ghidra-scripts/peutil.py`
- `tools/ghidra-scripts/refs.py`
- `tools/ghidra-scripts/refs2.py`
- `tools/ghidra-scripts/sweep.py`
- `tools/ghidra-scripts/xs.py`
- `tools/patches/D1-silent-defects.patch`
- `tools/patches/F1-readback-set.patch`
- `tools/patches/V1-visual-fixes-host.patch`
- `tools/patches/V1-visual-fixes-shader.patch`
- `tools/patches/V1-visual-fixes.patch`
- `tools/patches/faces-raw-views.patch`
- `tools/patches/foxA-needs-gpu.patch`
- `tools/patches/foxB-needs-gpu.patch`
- `tools/patches/loop-cap.patch`
- `tools/patches/merged-all.patch`
- `tools/patches/par-W-myokex.patch`
- `tools/patches/par-X-speed.patch`
- `tools/patches/par-Y-textures.patch`
- `tools/patches/par-Z-memory.patch`
- `tools/patches/probe.patch`

## Reproduction and recommendation

Use PowerShell 7 from the isolated worktree.

~~~powershell
pwsh -NoProfile -File tools/test-synthetic.ps1 -TargetDir target/m2-integration-validation
pwsh -NoProfile -File tools/test-synthetic.ps1 -Diagnostics -TargetDir target/m2-integration-validation
cargo +1.98.1 run --locked -p xtask --target-dir target/m2-integration-validation -- policy
cargo +1.98.1 build --release --locked -p victory --target-dir target/m2-integration-release
Get-FileHash target/m2-integration-release/release/victory.exe -Algorithm SHA256
~~~

The release candidate is suitable for continued integration review under the tested WARP scope. Resolve the whole-tree policy failures before promotion to the protected branch. Keep the excluded wave-lane and blend changes out pending their separate correctness criteria. Integration authority remains with ChatGPT. No merge was performed.
