# Scarlett M3E-B / M3E-B-R — Independent Review Record

Preserves Claude's independent review of M3E-B and focused independent acceptance of M3E-B-R prior to integration into `integration/m2-validated-candidate`.

## 1. Reviewed References

- **Repository:** `EsMiguelRdgz/victory-scarlett-3070-compat` (private)
- **Integration baseline:** `integration/m2-validated-candidate` at `63d718cdcd8ba151299005bcd57f2b97112a0573`
- **Original M3E-B candidate:** source `f7fc01718520571f4ac7eac19a9e92e25fdcaaae`, report `4292d3b386a916919883622c1d74ba56847d6c71`
- **Approved M3E-B-R remediation:** source `290b9580527e2ebe72894a258798b9e3583818a0`, report `aaa5a9d59eae8b76945cfe6164520c8f22670c1d`

## 2. Original M3E-B Independent Review Findings

Independent review of `f7fc01718520571f4ac7eac19a9e92e25fdcaaae` / `4292d3b386a916919883622c1d74ba56847d6c71` verified the core B1, B2, and B3 (`TD-M3EA-6`..`TD-M3EA-9`) correctness improvements and identified targeted remediation items (`R1`–`R4`):

- **Mutation verification:** Five original mutations (`M1`, `M2`, `M4`, `M5`, `M6`) were detected through meaningful behavioral assertions; original `M3` failed compilation and did not count as behavioral detection. Three additional independent reviewer mutations were detected.
- **R1 (Typeless view over typed resource):** Blanket rejection of all typeless view formats in `fits()` dropped the previously supported same-family typeless-view normalization over typed resources (`*format = d.Format`).
- **R2 (Format refusal accounting):** Format refusals in `make_twinned` were not yet integrated into `descriptor::views::REFUSED`.
- **R3 (Report accuracy):** Required clarifying that the four new BC entries in `resource::SRGB` currently have no production consumer (native WARP BC fixtures verify hardware decoding rather than production table consumption), correcting the Rust toolchain reference to `1.98.1`, recording asset policy counts (`407` at `f7fc0171`, `408` at `4292d3b3`), and noting that two pre-existing formatting discrepancies remain.
- **R4 (Remaining limitations):** Document hardware-dependent typed null UAV format support for later controlled synthetic validation without adding speculative hardware compatibility logic.

## 3. M3E-B-R Focused Independent Acceptance Results

Focused independent review of `290b9580527e2ebe72894a258798b9e3583818a0` / `aaa5a9d59eae8b76945cfe6164520c8f22670c1d` confirmed all four remediation items (`R1`–`R4`):

- **Targeted regression suite:** **19 targeted tests passed** (`0` failed).
- **Independent remediation mutation testing:** **All 6 independently tested remediation mutations compiled cleanly and failed meaningful behavioral assertions.**
- **Full workspace validation (supplied by implementation agent):**
  - Default WARP suite: **1,122 passed**, `0` failed, `59` ignored, `32` unavailable (`1,154` entered, `1,122` executed).
  - All-features (`-Diagnostics`) WARP suite: **1,181 passed**, `0` failed, `60` ignored, `32` unavailable (`1,213` entered, `1,181` executed).
  - *Note:* No full workspace rerun was performed during the focused independent gate; full workspace counts are those supplied by the implementation agent on the identical approved remediation source `290b9580527e2ebe72894a258798b9e3583818a0`.
- **Formatting note:** Two pre-existing formatting discrepancies remain in the repository; no unrelated production formatting edits were introduced.

## 4. Non-Blocking Notes (Tracked in Technical Debt Register)

Four remaining limitations are tracked in `docs/technical-debt.md` (`TD-M3EB-1` through `TD-M3EB-4`):

1. `TD-M3EB-1`: `Refusal::Format` currently encompasses certain resource-permission (`ALLOW_UNORDERED_ACCESS` / `DENY_SHADER_RESOURCE`) and typed depth-format rejections inside `fits()`.
2. `TD-M3EB-2`: Normalized-format numerical readbacks (`R8G8B8A8_TYPELESS` -> `R8G8B8A8_UNORM`, `R32_TYPELESS` -> `R32_FLOAT`) do not yet exercise the complete production descriptor creation path end-to-end.
3. `TD-M3EB-3`: Hardware-dependent typed null UAV format support (e.g., `R11G11B10_FLOAT` and extended typed UAV formats across physical GPU tiers/drivers) is deferred for later controlled synthetic validation.
4. `TD-M3EB-4`: The four newly added BC sRGB/linear entries (`BC1`, `BC2`, `BC3`, `BC7`) in `resource::SRGB` currently have no production consumer.

## 5. Final Verdict

**ACCEPT WITH NON-BLOCKING NOTES**
