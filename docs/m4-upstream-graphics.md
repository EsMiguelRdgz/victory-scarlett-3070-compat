# M4 — Upstream-informed graphics consolidation

This cycle takes general-purpose graphics corrections from public, GPL-3.0 upstream forks and adapts them to Scarlett's accepted architecture, validating each on WARP with tests that detect the original defect. It is synthetic evidence only and says nothing about whole-game rendering. No physical GPU workload was run, and nothing is merged.

## 1. References and provenance

| | Reference |
| --- | --- |
| Scarlett baseline | `integration/m2-validated-candidate` at `2b75206e736f4d237b6a2d2e45a49484586afe8a`, tree `10e16591cfc191adcabf5331c80830059dbd0586` (verified) |
| Candidate | branch `claude/m4-upstream-graphics` (head given in the delivery message); the integration branch is untouched |
| Upstream A | `trustno1-coder/VIctory-NVIDIA` `main` at `568c5e5`, **GPL-3.0** |
| Upstream B | `asdaasdsaddf/VIctory-NVIDIA` `main` at `64ced92` (a fork of A), **GPL-3.0** |
| Shared history | both upstreams and Scarlett share history up to `0a43566` (2026-11-25); upstream A has 1,265 commits since then, B 1,135 |
| Release notes read | `launcher-v1.1.1` and `launcher-v1.2.0` (text only). Their `victory.exe` is "trustno1-coder main of 2026-11-28 (about 150 pull requests)". **No release asset was downloaded or executed.** |
| Licensing | Scarlett is GPL-3.0 (`LICENSE`), so adapting GPL-3.0 code is licence-compatible. Cherry-picks keep their original author and carry `cherry picked from commit …`; the adapted commit names its source in the message and in the code |

Upstream source was obtained with `git fetch` of the two public repositories only, into remotes `up-tn1` and `up-asd`. Nothing title-derived was read or extracted.

## 2. Upstream research inventory

The release claims (water, faces, purple plants, wave64, green/black textures on 8 GB cards, memory, stutters) were traced to commits in upstream A after `0a43566`. Each row below gives what the commit does, its status in Scarlett and its classification. Every commit is GPL-3.0.

| Commit (author) | What it does | Scarlett today | Classification |
| --- | --- | --- | --- |
| 5b6955c (Damokles2) | Rejects multisampled block-compressed texture layouts (D3D: BC formats cannot be multisampled) | Missing: accepted them | **Relevant and adaptable: adopted** |
| 2430804 (Damokles2) | Rejects block-compressed 1D texture layouts (D3D: BC formats are not valid for 1D textures) | Missing | **Relevant and adaptable: adopted** |
| 71add4c (CristianCiubancan) | Placed views clash only where one starts inside the other's 4 KiB head; views at address 0 are ignored. Packed small textures (256-byte tables) no longer make their neighbours stale or null | Missing: any view within 4 KiB made its neighbours stale | **Relevant and adaptable: adopted**, plus an independent test |
| cc3b465 (adwen-007) | Aliasing barriers only on pool-placed textures (`Close` fails with `E_INVALIDARG` otherwise) | **Defect present**: every first upload with the pool on | **Relevant, adapted** (Scarlett's page pool needs the reserved case too) |
| cfbd2bc (Manley.B) | Anisotropic heap samplers keep point mips (`0x54`) where OPTIONS19 allows | **Already implemented** (M3E-C D2, `sampler::aniso_point_mip`; P1-R) | Already implemented |
| a30a228 (uiliannn) | `calculateLOD`: an array's slice coordinate is undefined (DXIL) | **Already implemented, opt-in** (`VICTORY_LOD_LAYER_UNDEF`, `tools/docs/fox-port-B.md`) | Already implemented. The default is kept: the port policy keeps translator defaults at the reference output until a physical A/B |
| b02c833 (Nazzgy) | Exact mip extent in `made_with_view` | Function absent (it came with unported upstream cfa18bf) | Irrelevant to Scarlett |
| 0dd34bd (uiliannn) | Byte sizes for console formats 189–191 | Missing | **Insufficient evidence**: publicly, DXGI 189/190 are sampler-feedback opaque formats and 191 is the 16-bit `A4B4G4R4_UNORM`, which contradicts the commit's 4/1/4 bytes |
| c9c5354 (Eduardo Oliveira), "green/black textures on 8 GB" | (a) refused or evicted slots get a 0.5-grey stand-in instead of a typed null; (b) render-target reserve and eviction thresholds retuned; (c) eviction eligibility of table-held slots | (a) conflicts with M3E-A/B's typed nulls; (b) and (c) are policy changes | (a) **Relevant but conflicting**: an arbitrary colour substitution that hides refusals. (b) and (c) **insufficient evidence**: field-tuned thresholds need a physical A/B |
| 35c1560 (trustno1-coder), "open water without dark blocks" | Leaves out two of the title's water lighting programs, named by hash, on 32-lane hosts | — | **Outside authorized scope**: a title-specific patch that conceals the defect. The cause it names (wave64 "wave-wide" form on 32-lane hosts) remains open (§7) |
| 9eb44fa (Victorywillbeours222), faces | Exempts 25 of the title's shader hashes from shared-memory bounds | — | **Outside authorized scope**: a title-specific shader list. The general question (true LDS size) remains open |
| 0721b91, 826ba15, e0e6f6e, 88e34a4, 9f6fb77, … | Ray-tracing, ambient and reflection "stand-ins" (purple plants, violet probes) | — | Deliberate visual approximations, mostly opt-in; not correctness fixes (M4D) |
| 9bba2a2, 3302735, 4f49709, 9b1cb45, d4d7193 | wave64-on-wave32 lowering forms | Scarlett has its own wave forms (fox-port-B) | Insufficient evidence within this cycle; needs a differential study (§7) |
| 0938dd9 (sample mask), 74d6f24, c8f0856, aec5c86, 3f6ba01 | Sample-mask discard; aliasing and lifetime; re-registration; fingerprints; prelude freshness | Not evaluated | Not evaluated in this cycle (§7) |
| Many | Opt-in switches, logging, launcher, DLSS, stats panel, performance | — | Irrelevant, or a performance change kept separate |

## 3. Corrections adopted

| Commit | Workstream | Change | Provenance |
| --- | --- | --- | --- |
| `5739f48` | M4C | Multisampled BC layouts refused (`victory-formats::texture::Layout::new`) | cherry-pick of 5b6955c, author Damokles2 |
| `f5c46f2` | M4C | BC 1D layouts refused | cherry-pick of 2430804, author Damokles2 |
| `1f85d48` | M4C | Packed small textures no longer stale each other; address-0 views ignored (`descriptor::host::Spans`) | cherry-pick of 71add4c, author CristianCiubancan |
| `0ab24fe` | M4C / M4F | `pool::may_alias`: aliasing barriers only on pool pieces or reserved resources. `texture::record_upload` guards its barrier with it | adapted from cc3b465 (adwen-007); the reserved-resource case is ours |
| `51396db` | — | An independent test for 71add4c; `tools/m4/mutate.ps1` | ours |

**The aliasing-barrier defect (`0ab24fe`).**
- *Failure reproduced:* on WARP, closing a list that holds an aliasing barrier on a committed texture fails with `E_INVALIDARG` (`0x80070057`); the same barrier on a reserved texture is accepted.
- *Production path:* the first upload into a 4,224 × 4,224 RGBA8 linear title texture, which is too large for a 64 MiB block and therefore committed, ends the run before the fix: "host GPU failure: a host command list did not close (… 0x80070057)". After the fix it closes and runs.
- *Exposure:* any committed host copy uploaded while the pool is on, which is the default. That includes multisampled, cleared, XOR-swizzled or oversized textures.

**Existing Scarlett work preserved:**
- M3D subresource tracking;
- M3E-A view validation and typed nulls (c9c5354's grey stand-in was not taken);
- M3E-B format normalization;
- M3E-C sampler normalization and anisotropic point-mip;
- the translator's default forms and switches (fox-port-B policy);
- the P1 harness.

No launcher, driver, OS, console-mode, frame-rate, resolution, save or cache was touched. The Series S reference configuration is unchanged.

## 4. Tests and numerical results (WARP)

| Test | Origin | Result |
| --- | --- | --- |
| `victory-formats` `bc_formats_accept_single_sample_layouts`, `bc_formats_reject_multisampled_layouts`, `uncompressed_formats_keep_multisample_layout_rules` | 5b6955c | pass |
| `bc_1d_formats_are_rejected`, `bc_1d_layouts_are_rejected`, `bc_1d_validation_preserves_{uncompressed_layouts, 2d_and_3d_bc_layouts, height_restrictions}` | 2430804 | pass |
| `descriptor::host::tests::small_neighbours_stay`, `views_of_no_memory_take_no_place` | 71add4c | pass |
| `descriptor::host::tests::m4_packed_small_textures_share_no_byte` (three 512-byte textures at 0x200/0x400/0x600 stay; a 128-byte view at 0x500 stales only the second) | ours | pass |
| `pool::tests::an_aliasing_barrier_on_a_committed_texture_is_refused` (`Close` → `E_INVALIDARG` committed, `Ok` reserved) | ours | pass |
| `pool::tests::only_placed_and_reserved_textures_may_be_aliased` (committed false, reserved true, pool piece true) | ours | pass |
| `texture::m4_tests::the_first_upload_into_a_committed_copy_closes` (production upload, child process) | ours | pass |

**Mutations** (`tools/m4/mutate.ps1`): each mutant reverts one correction. All five compiled first, all five were detected by their guarding test, and the source was restored exactly (`git diff --quiet`).

| Mutant | Reverts | Detected by |
| --- | --- | --- |
| MF1 | 5b6955c | `bc_formats_reject_multisampled_layouts` |
| MF2 | 2430804 | `bc_1d_layouts_are_rejected` |
| MG1 | 71add4c | `m4_packed_small_textures_share_no_byte` (ours) |
| MG2 | the aliasing guard | `the_first_upload_into_a_committed_copy_closes`: "host GPU failure … did not close (0x80070057)" |
| MG3 | `may_alias` true for committed textures | `only_placed_and_reserved_textures_may_be_aliased` |

**Consolidated regression suites (WARP, serial, `tools/test-synthetic.ps1`):** default **1,153 passed**, 0 failed, 77 ignored, 32 unavailable; all features (`-Diagnostics`) **1,212 passed**, 0 failed, 78 ignored, 32 unavailable. Cargo exit was 0 and both runs completed. Against the baseline test set (1,139 / 1,198 passed, the same set as the P1 harness run at `227071c`; nothing between it and `2b75206` adds or removes a test), each suite gained exactly the 14 tests listed above. Ignored and unavailable are unchanged. Reports: `target/m1b-reports/10a3ff1a-c804-41f1-9334-d5a82cf55f38` (default) and `c15ebfd9-f786-4ce1-ab46-2943ab0ede2c` (all features), local only. `git diff --check 2b75206..HEAD` is clean, and the pre-commit asset-policy hook passed on each commit except the two cherry-picks, whose amend skipped it; the policy check over the whole tree was run afterwards: `asset policy: 434 files ok`. The touched files were not rustfmt-clean at the baseline, so they were not reformatted wholesale and the new code is formatted by hand.

## 5. Workstream classification

| Workstream | Classification | Basis |
| --- | --- | --- |
| M4A Water and surfaces | **BLOCKED** | The only upstream remedy (35c1560) disables the title's water programs, which is concealment and title-specific. Its stated cause (wave64 wave-wide form on 32-lane hosts) needs a differential study with original wave64 shaders, not done in this cycle |
| M4B Shader correctness | **NOT REPRODUCED** | `calculateLOD` array slice is already implemented (opt-in). The face fix is title-specific. No independent shader failure was established in this cycle |
| M4C Texture correctness | **PARTIAL** | Fixed: BC multisample and 1D layout validation, packed small-texture staleness, illegal aliasing barriers. Not adopted: the 8 GB residency thresholds (insufficient evidence) and the grey stand-in (conflicting) |
| M4D Lighting and reflections | **NOT REPRODUCED** | Upstream's changes are deliberate approximations ("stand-ins"), not mathematical corrections |
| M4E Pipeline and geometry | **BLOCKED** | Sample-mask discard (0938dd9, 10 files) was not evaluated within this cycle's budget |
| M4F Memory and scheduling | **PARTIAL** | The aliasing-barrier validity fix applies to resource reuse. The budget and eviction retuning is deferred to a physical A/B |

## 6. Regression findings

- No regression in the adopted corrections' tests or in the consolidated suites (§4).
- The adopted layout validation now **refuses** multisampled-BC and 1D-BC layouts that were previously accepted. A title description of that kind now gets no layout, where before it got an invalid one; D3D12 cannot create such resources anyway.
- The aliasing change removes a barrier only where D3D12 forbids it, so it cannot affect valid aliasing. Pool pieces and reserved textures keep theirs.

## 7. Remaining unresolved graphics defects

| Defect | Status |
| --- | --- |
| Water dark tiles on 32-lane hosts | Root cause unresolved: the wave64 wave-wide form |
| Faces drawn with only eyes and teeth | Unresolved: the title's programs read shared memory past their header size; the general LDS-size rule is unresolved |
| Green/black textures on 8 GB cards | Unresolved: residency, reserve and eviction policy; physical A/B needed |
| P1 C2 anisotropic quarter-LOD deviations | Unchanged: hardware, documented in P1-R |
| Not evaluated in this cycle | 0938dd9 sample mask, 74d6f24 pinning during placed-view copies, c8f0856 re-registration after reuse, aec5c86 fingerprints on residency change, 3f6ba01 prelude freshness, the upstream wave64 forms |

## 8. Candidate and build provenance

- **Commits on `claude/m4-upstream-graphics`:** `5739f48`, `f5c46f2`, `1f85d48`, `0ab24fe`, `51396db`, `aa5b424` (checkpoint), then this report.
- **Build:** Rust 1.98.1 (`rust-toolchain.toml`), `cargo test --locked`, target dirs `target/m4*` (local).
- **No executable** was replaced or produced for release.
- **Rollback:** revert the individual commits. Each correction is one commit.

## 9. Independent review requirements

- Verify the licence compatibility and attribution of the four adopted upstream commits (GPL-3.0 → GPL-3.0).
- Re-run `tools/m4/mutate.ps1` and the targeted tests.
- Review `pool::may_alias`'s reserved-resource rule (`GetHeapProperties` failing for reserved resources) against the D3D12 documentation.
- Confirm that refusing multisampled-BC and 1D-BC layouts has no title-side consumer that relied on the old acceptance.
- Physical validation of the aliasing fix (an upload into a committed host copy on the RTX 3070) needs a separate authorization.
