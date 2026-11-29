# M4 — Completion report

This continues `docs/m4-upstream-graphics.md` (checkpoint `b980a20`, kept unchanged). All evidence here is **synthetic**: original test programs and data on WARP, plus CPU-side translation and analysis.
- None of it shows that the game's water, faces or textures now render correctly.
- No game was run, no physical GPU workload was run, and nothing was merged.
- Scarlett's current water rendering remains the visual reference. Upstream's suppression of the water programs, and its lower water quality, are not counted as a fix.

## 1. Candidate and provenance

| | |
| --- | --- |
| Baseline | `integration/m2-validated-candidate` `2b75206e736f4d237b6a2d2e45a49484586afe8a` (tree `10e16591…`) |
| Candidate | `claude/m4-upstream-graphics`; head given in the delivery message (this report's commit) |
| Upstream | `trustno1-coder/VIctory-NVIDIA` (`568c5e5`) and `asdaasdsaddf/VIctory-NVIDIA` (`64ced92`), both **GPL-3.0**, the same licence as Scarlett. Fetched with git only; no release asset was downloaded or run |
| Attribution | Cherry-picks keep their upstream author and `cherry picked from` line. Adapted commits name the source commit and author in the message and the code |

**Commits since the baseline (14), in order:**

| Commit | Author | Content |
| --- | --- | --- |
| `5739f48` | Damokles2 | Multisampled BC layouts refused (5b6955c) |
| `f5c46f2` | Damokles2 | BC 1D layouts refused (2430804) |
| `1f85d48` | CristianCiubancan | Packed small textures don't stale each other (71add4c) |
| `0ab24fe` | ours | Aliasing barriers only on placed or reserved textures, adapted from cc3b465 (adwen-007) |
| `51396db` | ours | Independent test for 71add4c; mutation tool |
| `aa5b424`, `b980a20` | ours | Checkpoint; first report |
| `5533863` | ours | A partial upload, or gone memory, forgets the whole-upload fingerprint. Adapted from aec5c86 (mikey) |
| `8a26bf0` | Manley.B | A stale read-back is re-registered (c8f0856; spk-c's fxceless/victory-fork #1376) |
| `5982f6b` | ours | The alias copy holds its source. Adapted from 74d6f24 (CuteBooty; CwWwWwW's fxceless/victory-fork #1336) |
| `a5f634a` | ours | Reproduction of the upload/host-write ordering defect (ignored test) |
| `329bb31` | `local` (as upstream records it) | `OMSetSampleMaskX` sample mask (0938dd9), ported with three adaptations |
| `31e4633` | uiliannn | A wave64 mask restored from split scalar copies is recovered (9b1cb45; uiliannn/VItoriaBr a51c1ea) |
| `c83db99` | ours | Mutation tool extended |

Rollback: revert any single commit. Each correction is self-contained. `VICTORY_SAMPLE_MASK=0` turns the sample mask off at runtime.

## 2. Everything evaluated

### Priority 3 — texture lifetime

| Candidate | Documented behaviour | In Scarlett? | Result |
| --- | --- | --- | --- |
| aec5c86 fingerprints and residency | A fingerprint of a whole upload says nothing about a partial one | **Yes.** `TextureQueue::partly` and `later` kept `checked`, so a recheck that found the same bytes left a partial host copy for good | **Reproduced** (test fails before: the fingerprint survives `partly`). **Fixed** in `5533863` |
| c8f0856 read-back re-registration | A read-back must follow the memory the texture is in now | **Yes.** `texture_written` stopped at a stale entry, and `texback::record` drops a stale ticket | **Reproduced and fixed** (upstream's production-path test: write, reuse memory, write again, read back once) |
| 74d6f24 pin during an alias copy | An object must not be used after its last reference goes | **Yes.** `alias_of` returned a bare pointer after `TARGETS_AT`'s lock was released; `Resource::drop` takes that lock | **Hazard shown deterministically and fixed.** The bare pointer outlives the target (title release returns 0); `alias_held` keeps it (title release returns 1) until dropped. The cross-thread race itself is not reproducible on one thread |
| 3f6ba01 prelude freshness | D3D12 runs lists in submission order; a console texture has no copy, so a list submitted after a host write reads that write | Upstream's fix applies only to its opt-in deferred uploads, which Scarlett lacks. **The same hazard is in Scarlett's default path** | **Reproduced, not fixed.** A recorded upload puts title memory (`0x11111111`) over a later-recorded, earlier-submitted host write (`0x22222222`). Preserved as an ignored test (§6) |

### Priority 2 — sample mask and discard (0938dd9)

- **Defect:** list slot 142 (`OMSetSampleMaskX`) was `ignored_state`, so draws under a mask that leaves pixels out drew every pixel.
- **Mask semantics:** 16 sample bits for each pixel of a 2×2 quad, pixel `x | y << 1`. This matches AMD's publicly documented `PA_SC_AA_MASK_X0Y0_X1Y0` and `PA_SC_AA_MASK_X0Y1_X1Y1` registers, as Mesa's radeonsi programs them. A host target has one sample, so a pixel is kept by its sample-0 bit.
- **Correction:** a translated pixel-program twin that discards at entry by the pixel's quad bit (a host user-data dword) and drops forced early depth. Masked draws take it; every other draw is unchanged.
- **Three Scarlett adaptations, each found by this port:**
  1. Upstream's user-data code `0x108` is Scarlett's `USER_BVH_EMPTY`, so a straight port would have mixed the two. `USER_PIXEL_MASK` is `0x10A` here.
  2. Scarlett picks pipelines by bound target formats (`host_pipeline_for`), while the masked twin is built for the declared ones. The twin is therefore used only where the two agree; otherwise the draw keeps its format variant, unmasked as before.
  3. Name differences: `flags::EARLY_DEPTH` and `with_state`.
- **Evidence (WARP):** `a_pixel_mask_draws_only_its_pixels_of_each_quad` draws a 16×16 target under six masks, with and without `SV_Position`. Every pixel equals `mask >> (x&1 | (y&1)<<1) & 1`, and complementary masks cover each pixel exactly once. Our own tests check the 64-bit-to-quad mapping and that the user-data codes are distinct. That test tries the hardware device first; without `VICTORY_TEST_HARDWARE_GPU=1` its `hardware_gpu::acquire` refuses, so only WARP ran.

### Priority 1 — wave32 / wave64 semantics

- **Execution blocker (genuine, measured):** WARP's `D3D12_FEATURE_DATA_D3D12_OPTIONS1` reports `WaveOps=1`, `WaveLaneCountMin=4`, `WaveLaneCountMax=4`. Scarlett's translations of console waves declare `WaveSize(32)` or `WaveSize(64)`, which a 4-lane device can't create. So `wave64_tests.rs`'s numerical tests (sums, ORs, masks, permutes, LDS, paired form, divergence and partial dispatch) **run only on the physical GPU** (`Host::new(false)`). In every suite run they are among the "unavailable", and none of their numbers has been observed in this validation. Running them needs a physical-workload authorization.
- **Established vs hypothesis:**
  - *Established* (CPU, translator and analysis level): 9b1cb45's mask recovery. A wave64 exec mask parked in two VGPR lanes and restored one dword at a time is recognised again only when both words come, in order, from the same known mask (test detects the defect when the fix is removed). Adopted as `31e4633`; the translator fingerprint in the shader cache key keys the changed translations apart.
  - *Hypothesis:* upstream attributes the dark water tiles to the wave-wide form of two water lighting programs on 32-lane hosts. Not tested here, since it needs both the hardware and the title's programs. Its remedy (35c1560) disables those programs and is not adopted.
- **Not adopted:**
  - 9bba2a2 and 3302735 fall back to the approximate wave-wide form and the write-only LDS shortcut for otherwise-dropped programs. They are approximations, and the first is the form linked to the dark tiles.
  - 4f49709 redesigns how host waves of one console wave meet (LDS counters, bounded polling). Its numerics are hardware-only, and a partner that never arrives "costs wrong values".

### Priority 4 — lighting and water reference workloads

| Item | Finding |
| --- | --- |
| Render-target initialization | Committed host targets start zeroed. No `CREATE_NOT_ZEROED` heap outside a test, and pool and page pieces never back targets (`fills` excludes them). No defect reproduced |
| Temporal reuse (reflection and history buffers) | The idle sweep (`let_go_idle`) skips textures the title does not fill and host-written textures, so a target's host copy and contents are kept. No defect reproduced |
| Output masks | The sample-mask correction (Priority 2) |
| Texture tile boundaries and addressing | M3E-C fixtures (wrap, clamp, border, LOD) unchanged and passing; the P1 run passed them on the RTX 3070 |
| Resource transitions | M3D tracker unchanged; the aliasing-barrier correction removes an invalid barrier |
| Lighting stand-ins (upstream ambient and reflections) | Deliberate approximations; not adopted |

No new generic lighting or reflection defect was reproduced with original synthetic data. The water artifacts remain unexplained by synthetic evidence.

## 3. Tests and mutations

- **New tests in this continuation:** 7 active plus 1 ignored (the reproduction).
- **Mutations:** `tools/m4/mutate.ps1` now has **11 mutants** (MF1–2, MG1–5, MS1–3, MW1). Each reverts one correction. All compiled first, **all 11 were detected** by their guarding tests, and the source was restored exactly.
- **Not covered by a mutant:** the alias pin's call site. No single-threaded test can observe that race.

**Consolidated regression (WARP, serial, `tools/test-synthetic.ps1`):** default **1,160 passed**, 0 failed, 78 ignored, 32 unavailable; all features **1,219 passed**, 0 failed, 79 ignored, 32 unavailable. Cargo exit was 0 and both runs completed. Against the first M4 report (1,153 / 1,212 passed, 77 / 78 ignored), the change is exactly this continuation's 7 active tests passed and 1 ignored test, the reproduction. Unavailable is unchanged at 32; the wave64 hardware tests are among those. Reports: `target/m1b-reports/d6e5d6fb-14a4-46d8-b295-86b30cd5abbd` (default) and `9ac052bd-5877-4a81-ac8b-8e922014b07d` (all features), local only. Asset policy: `asset policy: 435 files ok`. `git diff --check 2b75206..HEAD` is clean. Two amends in this branch (the first two cherry-picks, and 9b1cb45's trailer) skipped the pre-commit hook; the policy check above covers the whole tree.

## 4. Workstream classification

| Workstream | Classification | Basis |
| --- | --- | --- |
| M4A Water and surfaces | **BLOCKED** | Wave32/wave64 numerics can't execute on WARP (4-lane waves), and physical execution isn't authorized. No generic render-target, reuse or transition defect was reproduced. The artifact remains unresolved; suppression is rejected |
| M4B Shader correctness | **PARTIAL** | Wave64 mask recovery adopted (CPU-verified). Cross-lane numerical semantics blocked as above |
| M4C Texture correctness | **PARTIAL** | Fixed: BC layout validation, packed small-texture staleness, illegal aliasing barriers, partial-upload fingerprint, read-back re-registration, alias-copy lifetime. Reproduced and open: the upload/host-write ordering defect. Not adopted: the 8 GB threshold retuning and the grey stand-in |
| M4D Lighting and reflections | **NOT REPRODUCED** | No generic defect reproduced; upstream's changes are approximations |
| M4E Pipeline and geometry | **FIXED** (sample mask) | `OMSetSampleMaskX` now discards the pixels it leaves out, validated on WARP draws |
| M4F Memory and scheduling | **PARTIAL** | Aliasing validity and residency fingerprint fixed; budget and eviction retuning needs a physical A/B |

## 5. Genuine remaining blockers

1. **Wave32/wave64 numerical validation.** WARP has 4-lane waves (measured), so `WaveSize(32/64)` programs need the RTX 3070. The existing `wave64_tests.rs` suite is ready to run under the P1 supervisor model once authorized.
2. **Water artifact attribution.** Needs the title's programs and the physical GPU; neither is authorized here.
3. **8 GB residency thresholds.** Needs a physical A/B.

## 6. Remaining unresolved defects

| Defect | Status |
| --- | --- |
| Upload/host-write ordering | **Reproduced:** `m3dr_tests::m4_an_upload_recorded_before_a_host_write_and_submitted_after_it`, run with `--ignored`. Proposed fix: predicate the recorded upload copy (`SetPredication`, which D3D12 applies to copies) on a word the submission sets when the texture was host-written after recording. It changes the M3D upload and synchronization path, so it needs its own change and review |
| Faces drawn with eyes and teeth only | Shared memory past a program's header size. The general sizing rule is unknown; upstream's fix is a hash list (out of scope) |
| Dark water tiles | Hypothesis only (wave-wide form) |
| Green/black textures on 8 GB cards | The residency fingerprint fix addresses one mechanism; whether it is the observed one is not shown |
| P1 C2 anisotropic quarter-LOD deviations | Hardware behaviour, as in P1-R |

## 7. Synthetic versus visual correctness

Every result here is a WARP or CPU result on original synthetic data. The sample mask, residency, read-back and lifetime corrections remove defects that were demonstrated in isolation. Whether any of them changes what is seen in the game, including the water, is **not known**. That needs an authorized in-game comparison against the Series S reference, which this assignment does not include.

## 8. Independent review requirements

- Re-run `tools/m4/mutate.ps1`, the targeted tests and the suites.
- Review the sample-mask port's three adaptations: the `0x10A` code, the format guard, and early depth dropped in the twin.
- Review `alias_held` against `Resource::drop`'s locking, and `may_alias`'s reserved-resource rule.
- Decide on the upload/host-write ordering fix design.
- Physical validation of `wave64_tests.rs` and of the sample mask needs separate authorization.
- Confirm the GPL-3.0 attribution records in §1.
