# M4A — Wave translation path and the rectangular water artifacts (static analysis)

Static analysis only. It uses an **original** synthetic wave64 program and Scarlett's translator, run on the CPU, with DXIL disassembled by the Windows SDK `dxc -dumpbin` (10.0.26100). No title shader was translated or disassembled, no game was run, and no physical GPU was used.

The title's own water programs were **not** examined. Inspecting them means translating the title's shader binaries, identified by game-specific hashes, and the standing M4 rules exclude proprietary shaders and game-specific hashes. That needs the operator's explicit decision (§5).

## 1. How Scarlett lowers a console wave64 compute program on a 32-lane host

The host's waves are 32 lanes, the RTX 3070's only width; `WaveLaneCountMax = 32`. A console compute wave has 64 lanes. `emit::emit_forms` (`crates/victory-shader/src/emit/mod.rs`, from line 705) tries the following, in order, and stops at the first form that gives 32-lane waves:

1. **The program as it is.** If it still needs 64 lanes, or has cross-lane code where not every lane runs, it is stuck.
2. **Exact restructurings:** without early-outs, then without skips. The two host waves of one console wave exchange through groupshared memory at barriers.
3. **Exact per-host-wave form** (`lower::with_local_waves`), only where the wave operations are the allocation idiom (`idiom::wave_local`).
4. **Exact form with deep skips** ("without skips, scalars followed").
5. **Wave-wide branches** (`widen`, two group barriers per branch). Off unless `VICTORY_WAVE_WIDE=1`, except for two scene kernels named by digest and the driver's active-lane loops.
6. **Approximate per-host-wave forms** (`with_local_waves`, then `with_local_waves_any`). In the code's own words: *"each half-wave giving its own results (approximate: a tile-wide result becomes two half-tile ones)"*.
7. **Approximate loose LDS ordering** (`with_loose_lds`), last.

**The paired form** runs each console wave as one host wave with two console lanes per host lane. It is exact, with no barriers but the entry's. It is tried before an approximate result **only with `VICTORY_WAVE_PAIRS_FIRST=1`** (`exactly()` and `pairs_first()`). The default is 0 (cool_fox's order, `tools/docs/fox-port-B.md`), so by default an approximate per-half form is returned as it is.

The in-code record of what the switch changes on the title's set (comment at `exactly()`):

> *"39 of the title's programs ran approximate, each half-wave counting, ORing or electing over its own 32 lanes (shadow-mask tiles and traces, temporal resolves, irradiance-cache and fallback lighting, light clustering, scattering gathers, … the light atlas, lens-flare scans). 36 now take the paired form"*

That is with the switch on. With the switch off (the default), those programs keep the approximate form.

## 2. Structural and disassembly diff (original program)

**Program** (`wave64_tests::program`, Scarlett's own test program): 64 threads; thread *t* holds `1 << (t >> 1)`. Threads below *s0* OR theirs over the wave inside a per-lane branch, then store dword 0. The analysis test is `emit::wave64_tests::m4a_forms_of_a_wave64_or_on_a_32_lane_host` (ignored; run with `--ignored` and `M4A_DXIL_OUT=<dir>`).

| Form (32-lane host) | `WaveActiveBit` OR | Barriers | Groupshared refs | How the 64 lanes are combined | DXIL SHA-256 (prefix) |
| --- | ---: | ---: | ---: | --- | --- |
| **chosen** (default order: "without skips", exact) | 1 | 3 | 10 | Each half's OR goes to its own groupshared slot; barrier; both are loaded and `or`-ed; barrier; then stored | `cf8408dfe24a7a49` |
| **paired** (exact) | 2 | 0 | 0 | One host lane holds two console lanes: one OR per register half, then `or` | `b44339831440993c` |
| **local / local_any** (approximate) | 1 | 1 | 4 | The groupshared traffic is only an entry counter that tells each host wave which half it is (`atomicrmw add` + `WaveReadLaneFirst`). The OR is over the host wave's own 32 lanes and **stored directly; the other half is never read** | `3fdc0e84d23f1ec5` (both) |

**Cross-lane intrinsics these lowerings use:**
- `dx.op.waveActiveBit` (OR, op 120);
- `dx.op.waveReadLaneFirst` (118);
- `dx.op.waveGetLaneIndex` (111);
- `dx.op.waveAllTrue` (114) in the paired form's branch test;
- `dx.op.barrier` (80) with groupshared exchanges in the two-wave forms.

No `QuadReadLaneAt` or quad operation appears in compute lowering.

**Numerical consequence (CPU reference, exact by definition):**

| Threads below *s0* | Console OR | Per-half: low half | Per-half: high half | Per-half form |
| ---: | --- | --- | --- | --- |
| 64 | `0xffffffff` | `0x0000ffff` | `0xffff0000` | **wrong** (one half's OR) |
| 40 | `0x000fffff` | `0x0000ffff` | `0x000f0000` | **wrong** |
| 33 | `0x0001ffff` | `0x0000ffff` | `0x00010000` | **wrong** |
| 32, 10, 1 | = low half | — | `0` (no lane) | agrees |

**Established:** a per-half (`local`) lowering of a wave reduction loses the other half's lanes whenever both halves have active lanes. Scarlett's two exact forms combine both halves; the approximate one does not.

## 3. Relation to rectangular tiles (hypothesis, not established)

A tiled compute pass usually maps one 64-thread group to an 8×8 block of pixels. If lanes 0–31 are its first four rows and lanes 32–63 its last four, a per-half reduction gives each **8×4 half** its own result:
- a tile classification (whether any pixel needs this light);
- a count;
- an elected lane's value.

The two halves can then disagree: one shaded, one not, or each shaded with half the data. Repeated over the pass, that draws rectangular blocks aligned to the group grid.

This matches upstream's description of dark tiles in two water lighting programs on 32-lane hosts. It is consistent with the per-half mechanism, but **not demonstrated for the title's water**. That would need either the title's programs or an in-game comparison, and neither is authorized here.

## 4. Exec-mask reconstruction and quad / pixel-mask interaction

- **Exec masks.** 9b1cb45, adopted in `31e4633`, recovers a wave64 mask restored from split scalar copies only when both words come from the same known mask, in order; otherwise the program keeps its previous, unrecognized treatment. `local_any` (the last approximate form) takes every mask and lane read per host wave. A 64-lane ballot or exec test then becomes a 32-lane one, which is the mask analogue of §2's reduction loss. The paired form keeps both words.
- **Sample-mask twin (`329bb31`):**
  - It discards at entry by `(x & 1) | (y & 1) << 1` of the truncated `SV_Position`, a 2×2 pattern, so it cannot remove 8×8, 16×16 or 32×32 blocks. A mask of 0 removes the whole draw, as the console does.
  - It drops forced early depth, so excluded pixels write no depth.
  - When the bound formats differ from the declared ones, the unmasked format variant draws (over-draw, as before M4); while the twin is being built, the plain pipeline draws. Neither fallback can drop pixels.
  - Compute passes never see a sample mask.
  - The sample-mask path cannot produce the rectangular artifacts.

## 5. What would settle it (each needs a decision or an authorization)

1. **In-game A/B of `VICTORY_WAVE_PAIRS_FIRST=1`** against the Series S reference and Scarlett's current water. This needs no code change: the exact paired form is tried before the approximate one. It needs authorization to run the title. Per `tools/docs/fox-port-B.md`, the default was kept at cool_fox's order to preserve the reference output. Expected risk: the paired form changes the 36 programs the comment names. It must be checked for both the artifact and water quality.
2. ~~**Translation of the two named water programs**~~ **Declined by the operator (2026-11-29): the analysis stays synthetic-only.** Kept for the record: under each form (`VICTORY_WAVE_WHY=1` names the form chosen), with the same disassembly diff as §2. This needs the operator's explicit permission to process the title's shader containers, which the M4 rules currently exclude.
3. **Physical runs of `wave64_tests.rs`.** These are numerical tests of the exact forms, which WARP's 4-lane waves cannot run. They need a physical-workload authorization.

## 6. Files

- Test: `crates/victory-shader/src/emit/wave64_tests.rs`, `m4a_forms_of_a_wave64_or_on_a_32_lane_host` (ignored, CPU only).
- Local disassembly: `target/m4a-dxil/{chosen,paired,local,local_any}.{dxil,ll}` (not committed).

## 7. `VICTORY_WAVE_PAIRS_FIRST=1`: what it changes, and how to A/B it

**Synthetic result (CPU):** `emit::wave64_tests::m4a_pairs_first_turns_the_approximate_tile_classification_exact` uses Scarlett's original tile-classification program: a wave-wide OR used past a per-lane branch, with `0x77` when no thread took the branch.
- **Release default** (switch unset): `emit` returns the approximate per-half form. For 1 ≤ *s0* ≤ 32, threads 32–63 (rows 4–7 of an 8×8 tile when lanes run row by row) store `0x77` instead of the tile's OR. For *s0* > 32, each half stores its own half-OR.
- **With the switch:** `emit` returns the exact paired form, the value the console's 64 lanes compute.
- **Mutation check:** disabling the switch's effect in `exactly()` makes the test fail. Source restored.
- **Test hook:** the test uses a `cfg(test)` override, `TEST_PAIRS_FIRST`. Without it, tests always see the switch on, because `base_switch` is on under `cfg(test)`.

The numerical execution of the paired form is in `wave64_tests.rs` and runs only on the RTX 3070 (WARP waves are 4 lanes). It has not run in this validation.

**Cache safety:** the switch is in the translator's switch fingerprint (the build script collects every `"VICTORY_…"` literal), so its translations get cache entries of their own. Default-run entries are not replaced, and unsetting the switch serves them again.

**One-run A/B by the operator** (not run here: running the title is outside this assignment):
- The launcher clears inherited `VICTORY_*` variables, so the switch must go through its `-More` option.
- A separate cache folder makes the launcher translate the shaders ahead with the switch set, and leaves the existing cache untouched.
- The switch already exists in the integration baseline `2b75206`, so the current build can be used.
- Saves live in the launcher's data folder (`%LOCALAPPDATA%\victory-scarlett\data`), which this command shares with normal runs. Back up the working save first, as usual.

From the checkout's root, in PowerShell:

```powershell
& .\scripts\play-scarlett.ps1 -Cache "$env:LOCALAPPDATA\victory-scarlett\cache-pairs-first" -More @{ VICTORY_WAVE_PAIRS_FIRST = '1' }
```

What to compare against the Series S reference and Scarlett's current water, at the same place and time of day:
- the rectangular dark blocks;
- overall water quality (reflections, transmission, foam);
- other passes the 36 switched programs feed: shadow-mask tiles, temporal resolves, irradiance and fallback lighting, light clustering, scattering, decals, the light atlas;
- frame rate.

To go back, start normally, without `-More` and `-Cache`. Nothing is changed on disk except the new cache folder, which can be deleted afterwards.
