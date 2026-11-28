# Technical debt register

Tracked, non-blocking follow-ups. Each item has an ID, its origin, what is missing, and when it counts as done. To close an item, link the commit that closes it and move the row to **Closed**.

## Open

| ID | Origin | Item | Risk today | Done when |
| --- | --- | --- | --- | --- |
| TD-M3D-1 | M3D-V gate (mutant V2) | Production-path regression for multi-group submission ordering. `m3dv_2` re-implements `submit_locked`'s group loop in the test, so reverting the per-group `QUEUE_ORDER` check (Finding 2) goes unnoticed | Low: more than one group occurs only with `VICTORY_GPU_TIMING` (diagnostics); the code was reviewed correct | A test drives `Host::submit_locked` with more than one group and a pending relay fetch, and fails with Finding 2 reverted |
| TD-M3D-2 | M3D-V gate (mutant V3b) | Production-path regression for competing CAS claims. `m3dv_3b` performs the `NONE → PENDING` CAS itself instead of calling `claim()`, so turning the loser away again goes unnoticed | Low: reviewed correct; a turned-down loser falls back to the list's upload, which `listed()` still orders | Two producers call `ahead::claim` on one texture; the loser receives the winner's `Arc<Job>`; the test fails with the join reverted |
| TD-M3D-3 | M3D-V gate (mutant V3c) | `ClaimGuard` cleanup and panic coverage. Nothing fails when the guard is disarmed | Low: reviewed correct | Tests show that a failed staging and a panic inside `staging()` each leave the copy `LISTED`, wake waiters, and fail with the guard disarmed |
| TD-M3D-4 | M3D-V gate | `ClaimGuard::drop` could use `compare_exchange(PENDING, LISTED)` instead of an unconditional store | None known: the claimant alone owns `PENDING` while the guard is armed | The CAS is in place, or the exclusivity argument is written next to the guard |
| TD-M3D-5 | M3D-V gate | `texture::PICKING` stays `Some(there)` on the claiming thread if `staging()` panics | Low: only a later staging on that thread reads it | `PICKING` is reset by a guard on unwind, with a test |
| TD-M3D-6 | M3D-V gate | A panic between `guard.armed = false` and the push into `ON_THEIR_WAY` would leave `PENDING` with no job (that window holds only an `Arc::new` and a counter update) | Very low: bounded by `REGISTER_TIMEOUT`, after which waiters fall back | The window is closed (registration under the guard) or shown unreachable, with a test |
| TD-M3D-7 | M3D-V gate (relay benchmark) | Optional relay-copy concurrency. With `VICTORY_RELAY_COPY=1` the fetch waits for every direct submission already in flight (about 11× its completion latency behind a 64 MiB copy on WARP). Getting back overlap with flights that cannot write the fetched ranges needs proof that they don't | None for the default configuration: the mode is opt-in and stays disabled by default | A design that orders the fetch only behind writers of its ranges, with regressions and a benchmark showing the latency regained |
| TD-M3EA-1 | M3E-A | A constant buffer slot whose scratch memory runs out (`draw.rs`, `make_null`) gets the 2D RGBA8 null SRV, not a null CBV | Low: only when the per-list scratch is exhausted; the draw then reads a mismatched null | `make_null` takes the slot's kind, a CBV slot gets `NullKind::Constant`, with a production-path test |
| TD-M3EA-2 | M3E-A | Refused render targets bound for a draw get a 2D null RTV of the title's format (`Host::null_rtv`), whatever the view's dimension | Low: D3D12 allows a null RTV in a bound slot and drops its writes; the dimension is not observable through a null target | The null RTV keeps the title view's dimension, or the reason it need not is documented next to `null_rtv` |
| TD-M3EA-3 | M3E-A | Depth view `Flags` (read-only depth/stencil) are not validated against the format (read-only stencil on a format without stencil) | Low: the host copy keeps the title's depth format, and the existing depth-state code reads the flags | `views::dsv` checks the flags against `plane_count` of the view format, with a test |
| TD-M3EA-4 | M3E-A | Multisampled UAVs (`D3D12_UAV_DIMENSION_TEXTURE2DMS[ARRAY]`) are refused, not supported | None known: no translated title path makes one; they need a capability the host is not asked for | The capability is queried and such views are made where present, with a test |
| TD-M3EA-5 | M3E-A | Slots whose view kind is unknown (heap initialisation, a table entry without a view) keep the 2D RGBA8 null | Low: documented; nothing is known to declare them | The kind is recorded where known, or each such site is shown to have no declared shader view |

## Closed

| ID | Origin | Item | Closed by |
| --- | --- | --- | --- |
| TD-M3EA-6 | M3E-A review | `views::rebase_srv` clamped `MipLevels == 0` to `1` on `base > 0` held copies instead of refusing as `Refusal::Mips` | `f7fc01718520571f4ac7eac19a9e92e25fdcaaae` (M3E-B) |
| TD-M3EA-7 | M3E-A review | `Host::rtv` and `Host::dsv` did not reject `Some(desc)` with `Format == DXGI_FORMAT_UNKNOWN (0)` on typeless resources | `f7fc01718520571f4ac7eac19a9e92e25fdcaaae` (M3E-B) |
| TD-M3EA-8 | M3E-A review | `Host::null_rtv` replaced only `DXGI_FORMAT_UNKNOWN (0)` with `RGBA8`, allowing typeless/invalid formats into `CreateRenderTargetView(None, ...)` | `f7fc01718520571f4ac7eac19a9e92e25fdcaaae` (M3E-B) |
| TD-M3EA-9 | M3E-A review | `null_uav_desc` hardcoded `DXGI_FORMAT_R32_UINT` and `View::Unordered(r, _, None)` fell back to `TEXTURE2D` instead of `whole_view_words(*r)` | `f7fc01718520571f4ac7eac19a9e92e25fdcaaae` (M3E-B) |
