# Compatibility engineering, milestone 1 (2026-11-26)

Branch `m1-compat`, on `scarlett-fox` at `707d7d9`. Every finding below was
checked against synthetic tests or numerical references. None was checked
by running a title, so none of them claims an effect on a title's picture
or sound.

## Baseline

| | |
|---|---|
| Source | ZIP download, matched to upstream `Yaekai/victory-scarlett-3070` **`707d7d92af791f62ab2d189ae941dacc5cc9dff1`** by comparing the whole tree: all 381 source files identical once line endings are normalized (`.gitattributes` gives `*.cmd`/`*.ps1` CRLF) |
| Tag | `baseline-zip-20261126` (= `707d7d9`) |
| Snapshot | `G:\victory-baseline\20261126-zip\tree` (read-only), `SHA256SUMS-full.txt` (1,197 files), `SHA256SUMS-key.txt` |
| Original `target\release\victory.exe` | SHA-256 `291b9467d6471bef636cbd5fd91d7925cfdee858d49d52caf1cc214589ca5f6a`, 11,432,448 bytes, left untouched. It was **not** checked that this exe was built from `707d7d9` |
| History | All 637 upstream commits, with their authors, plus GPL-3.0-or-later `LICENSE` |
| Build output | `G:\victory-build\target` (separate, so the original `target\` stays as it was) |
| New release `victory.exe` | built from `795c676` (same source as the report commit `8fbb0ba`): SHA-256 `cfb459768e004e0f168a29970ae984f2728d57fb5226e8f7d5dde92e17ef2b8e`, at `G:\victory-build\target\release\victory.exe`. Not run against any title |

## Tests

| | baseline `707d7d9` | `m1-compat` |
|---|---|---|
| `cargo test --workspace` | ~850 passed, 5 failed, and `victory-hle` aborted with `STATUS_ACCESS_VIOLATION`, so 38 of its tests never ran | **1,028 passed**, 1 failed (policy, below), 46 ignored |
| GPU device used by unit tests | the **physical GPU**, on many test threads at once | WARP. Hardware only with `VICTORY_TEST_HARDWARE_GPU=1`, one test thread |

## Confirmed findings, fixed

1. **R9G9B9E5 render targets lost precision: banding** (`resource.rs`).
   Commit `707d7d9` changed the stand-in from R16G16B16A16_FLOAT (10) to
   R11G11B10_FLOAT (26) and left the comment that promises "at least
   R9G9B9E5's precision". Measured with the reference encoders in
   `victory_formats::packed_float`, over 2^-10..2^10:

   | format | worst error (of the brightest channel) | levels per octave |
   |---|---|---|
   | R9G9B9E5 (the console's) | 1.93e-3 | 257 |
   | R16G16B16A16_FLOAT | 4.63e-4 | 1,025 |
   | R11G11B10_FLOAT | 1.51e-2 | 33 (blue) |

   Both stand-ins differ from the title's texel layout, so `stands_in()`
   skips the same copies for either. The change bought only half the memory
   (4 bytes a texel instead of 8). The default is RGBA16F again;
   `VICTORY_RGB9E5_STAND_IN=r11g11b10` brings the fork's choice back. A
   regression test fails on 26.
2. **Unit tests ran GPU workloads on the physical GPU in parallel**
   (`host.rs`). `cargo test` made its host device on the default hardware
   adapter, with one test thread per core. Unit tests now use WARP. Three
   tests whose results depend on the hardware driver skip themselves and say
   so.
3. **A raw NUL byte in `shader_cache.rs`** made the file binary to git and
   to `cargo xtask policy`, whose pre-commit hook then refused any change to
   it. It is now written as `\0`, so the cache key's bytes are unchanged.

## Confirmed findings in tests, fixed (the runtime was right)

4. `xmem::a_title_thread_goes_on_using_the_rest_of_a_view` never installed
   the runtime's fault handler, which carries a thread over `unmap`'s remap.
   It crashed 3 of 3 runs without the handler and passed 3 of 3 with it.
   `victory_gpu::install_fault_handler()` is now exported for tests.
5. Two `indirect` tests still asserted the old rule that a record which
   does not fit spends the rest of the budget, after `f4b48ad` changed the
   default (`VICTORY_INDIRECT_REST=0`: such a record takes nothing, so later
   valid draws still run). That default is the one that drops nothing
   needlessly, so it stays, and the tests now check either rule.
6. `hlehooks`: the test depended on run order (a `OnceLock` callback
   slot).
7. `callhook`: two tests raced on one shared record list.

## Checked, nothing found

- Placed render-target and depth textures in recycled heap memory, which
  D3D12 requires to be initialized by a Clear, Discard or Copy: the texture
  pool's heaps are `ALLOW_ONLY_NON_RT_DS_TEXTURES`, so no such texture is
  placed there.
- `D3D12_HEAP_FLAG_CREATE_NOT_ZEROED`: used only in a benchmark.
- XMA output ring (`audio.rs` `pump`/`advance_read`): wrap-around, the
  full condition and reduction modulo the ring size are consistent.
- XMA decode cost: 3.1 µs a mono frame and 4.8 µs stereo (2,000–3,400×
  real time). A full 31-block ring refilled under the voice's lock takes
  ~20–25 µs. This is a lower bound, because noise frames may stop decoding
  early.
- Timer resolution: `timeBeginPeriod(1)` is set (`runtime.rs`), so the XMA
  thread's 2 ms wait is real.

## Hypotheses (not confirmed)

- **Depth bounds with depth testing off.** With `DepthEnable = FALSE` and
  `DepthBoundsTestEnable = TRUE`, the RTX 3070 applies the bounds test and
  WARP does not. If the D3D12 spec leaves this undefined, translated
  pipelines that use the combination render differently across vendors.
  The answer needs checking in the D3D12 specification.
- **Audio underruns under CPU load.** The XMA decoder thread runs at normal
  priority, while on the console decoding is dedicated hardware. Under full
  CPU load it can be preempted by higher-priority threads. A candidate fix is
  a higher priority for that thread; it needs a measurement of underruns.
- **The fault handler's 2 ms limit.** `watch::change_over` waits at most
  2 ms for a remap to finish. A remap delayed past that (preemption, memory
  pressure) turns a recoverable fault into a crash.
- **Ambient stand-in (`ambient.rs`).** The launchers turn it on
  (`VICTORY_AMBIENT=0.8`). With ray tracing off, the indirect light on screen
  is an estimate from screen-space radiance, not the title's illumination.
  `707d7d9` also throws away the title pass's own output (`pack(found)`
  instead of `max(was, found)`), including the sky light it does produce,
  because some of its blocks hold stale memory. A fix at the source would
  initialize that history memory the way the console does, instead of
  discarding the title's output.

## Remaining defects and open items

- `cargo xtask policy` still fails on upstream content: 11 files in
  `tools/ghidra-scripts/` and 15 in `tools/patches/` have types the
  repository's own allowlist forbids. Removing them or listing them as
  exceptions is the project owner's decision; they are untouched here.
- The XMA decoder has no in-repo check against a reference decoder (no free
  XMA2 encoder exists to make fixtures). `matches_a_reference_decoder` needs
  external files.
- Phases 2 and 3 (a new diagnostics harness, before-and-after performance
  runs on identical workloads) are not started. The `diagnostics` feature
  already records frame times, copy statistics and fault timing.
