# Scarlett M3E-A — Independent Graphics Correctness Review

## 1. Reviewed Provenance & Integrity

| Item | Verified Value |
| :--- | :--- |
| **Repository** | `EsMiguelRdgz/victory-scarlett-3070-compat` (private) |
| **Integrated Baseline** | `6303eff94ef88a2bc9b31b7f644fac7ca737394a` (`integration/m2-validated-candidate`) |
| **Candidate Branch** | `claude/m3e-a-view-correctness` |
| **Approved Source SHA** | `93f6f300c091b6366b99fe1c2f85697dacfa1973` (`91ae3e4` + `93f6f30`) |
| **Approved Report Head** | `a2c56c21fe21ccac9b328fc326a5b8fe520848af` |
| **Ancestry Verification** | `6303eff9` → `93f6f300` → `a2c56c21` verified clean |
| **Scope / Diff Integrity** | 12 files (`+1914 / -66`); strictly scoped to E1, E2, E4, regression tests, and review tools; M3D queue-sync and subresource state tracking untouched |
| **Whitespace (`git diff --check`)** | Clean (`exit 0`) |
| **Asset Policy (`xtask policy`)** | Independently verified: `405 files ok` (prior to adding this review doc) |
| **Clippy (`-p victory-gpu --lib --tests`)** | Independently verified: `0` warnings in new files (`descriptor/views.rs`, `descriptor/m3ea_tests.rs`); `121` pre-existing crate warnings |

---

## 2. Confirmed Resource, View & Null-Descriptor Invariants

- **Resource & view invariants (Review 1):** Confirmed in `resource.rs` (`base_level`, `fills`, `mip_drop_base_with`) that only single-slice, single-sample, 1-plane, non-target, non-depth, non-UAV 2D textures can ever be held from `copy.base > 0`. Therefore `views::rebase_srv` (`TEXTURE2D` + `TEXTURE2DARRAY`) and `resource::first_mip` are consistent with all resource creation paths.
- **Descriptor bounds validation (Review 2):** Confirmed `descriptor/views.rs` enforces documented D3D12 rules for SRV, UAV, RTV, and DSV: resource dimension and sample-count compatibility, `u64`-overflow-safe mip/slice/cube/3D-depth bounds, `-1` (`u32::MAX`) normalization for `ArraySize`/`NumCubes` (counted in `NORMALIZED`), planar depth-stencil plane-to-format matching (`21|46 → 0`, `22|47 → 1`), and `Shape::typeless` detection (`family(own) == own && family(own + 1) == own`, verified against `resource.rs::FAMILIES`).
- **Null descriptors & refusal behavior (Review 3):** Confirmed `descriptor/host.rs` splits `null_for` into `null_kind` + creation, uses `resource::whole_view_words` (1D/1DArray/2D/2DArray/2DMS/2DMSArray/3D; never cube) for description-less refused SRVs, and preserves typed colour formats in `null_srv_desc`. Refused RTVs/DSVs skip clears (`list.rs::clear_rtv` / `clear_dsv`, avoiding WARP's `0xC0000005` null-RTV clear crash), bind `Host::null_rtv` for bound RTV slots, and bind `None` for refused DSVs (`draw.rs`).

---

## 3. Independently Reproduced Validation & Mutation Evidence

| Check | Implementation Agent (Claude) Reported | Independently Reproduced (Antigravity) |
| :--- | :--- | :--- |
| **10 new M3E-A tests** (`descriptor::views::tests` + `descriptor::host::m3ea_tests`) | 10 passed | **10 passed, 0 failed** (`0.28s` on WARP) |
| **Default serial WARP suite** (`tools/test-synthetic.ps1`) | 1,116 passed, 0 failed, 58 ignored, 32 unavailable | **1,116 passed, 0 failed, 58 ignored, 32 unavailable** (`exit 0`, report `b7a7ad70-cf8c-4e42-9242-6371f4494e36`) |
| **All-features serial WARP suite** (`tools/test-synthetic.ps1 -Diagnostics`) | 1,175 passed, 0 failed, 59 ignored, 32 unavailable | **1,175 passed, 0 failed, 59 ignored, 32 unavailable** (`exit 0`, report `ff155007-8095-48b7-8097-03e96a3ee33b`) |
| **Mutation testing** (`tools/m3ea/mutate.ps1`) | **11/11 detected** (`M1`–`M11`) | **5/5 representative mutations independently detected** via `tools/m3ea/mutate.ps1`: `M1` (E1 rebase), `M3` (E2 mip bounds), `M7` (E2 RTV bounds), `M10` (E4 whole-texture null), `M11` (E4 typed-format null); exact source restored (`git diff --quiet` clean). All 11 anchors audited against production code paths. |
| **Clippy** (`-p victory-gpu --lib --tests`) | 0 warnings in new files | **0 warnings in new files** |

---

## 4. Performance Methodology Assessment

- The methodology in `tools/m3ea/view-bench.rs` is sound. Excluding baseline repetitions 2–3 after `V.7` removes WARP's device (`DXGI_ERROR_INVALID_CALL`, `0x887A0001`) is scientifically necessary — measuring subsequent calls against a removed device would produce invalid baseline latencies.
- Valid-view CPU cost (`V.1`–`V.6`) shows no measurable regression beyond one `0.1 µs` timer tick, while `V.7` prevents WARP device removal (`2.30 µs` + removed → `0.20 µs` alive).

---

## 5. Remaining Non-Blocking Edge Cases (Tracked in Technical Debt)

Four non-blocking edge cases were identified and recorded in `docs/technical-debt.md` without duplicating `TD-M3EA-1` through `TD-M3EA-5`:

1. **`TD-M3EA-6` (`rebase_srv` with `MipLevels == 0`):** On a `base > 0` held copy, `from_base` runs before `views::srv` and clamps `count.saturating_sub(lost).max(1)`, promoting an invalid `MipLevels == 0` to `1` instead of refusing it as `Refusal::Mips`.
2. **`TD-M3EA-7` (`Format == 0` on typeless RTV/DSV):** `Host::rtv` and `Host::dsv` refuse `None` descriptions on typeless resources via `views::whole`, but `Some(desc)` with `Format == DXGI_FORMAT_UNKNOWN (0)` is not checked against `shape.typeless` (format validation is scoped to M3E-B).
3. **`TD-M3EA-8` (`Host::null_rtv` typeless format):** `Host::null_rtv` replaces only `DXGI_FORMAT_UNKNOWN (0)` with `RGBA8`, so a refused RTV carrying a typeless format would pass that typeless format into `CreateRenderTargetView(None, Some(&desc), ...)`.
4. **`TD-M3EA-9` (Null UAV format & whole-texture UAV null):** `null_uav_desc` always uses `DXGI_FORMAT_R32_UINT` instead of preserving typed float/sint/unorm formats, and `View::Unordered(r, _, None)` falls back to `TEXTURE2D` instead of `whole_view_words(*r)`.

---

## 6. Final Verdict

**`ACCEPT WITH NON-BLOCKING NOTES`**

No concrete integration blockers were found. `TD-M3EA-1` through `TD-M3EA-9` are non-blocking follow-ups for M3E-B.
