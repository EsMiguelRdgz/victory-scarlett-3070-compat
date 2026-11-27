//! Reference encoders and decoders for the packed float colour formats a
//! render target can stand in for another with: `R9G9B9E5_SHAREDEXP`,
//! `R11G11B10_FLOAT` and (its positive half) `R16_FLOAT`.
//!
//! Written from the formats' definitions (the D3D functional specification's
//! float rules; `EXT_texture_shared_exponent` for the shared exponent), not
//! from any driver: the numbers here are what the tests of a stand-in are
//! measured against. Pure arithmetic, no I/O.

/// Exponent bias of every format here (5-bit exponents).
const BIAS: i32 = 15;
/// RGB9E5: mantissa bits per channel.
const RGB9E5_MANTISSA: u32 = 9;

/// The largest value RGB9E5 holds: `(511 / 512) * 2^16`.
pub const RGB9E5_MAX: f32 = 65408.0;

/// The mantissa bits each channel of the DXGI format `format` keeps (the
/// implicit leading one not counted), or `None` for formats this module does
/// not describe. A stand-in keeps a format's precision when every channel of
/// it has at least as many.
pub fn mantissa_bits(format: u32) -> Option<[u32; 3]> {
    Some(match format {
        // R32G32B32A32_FLOAT, R32G32B32_FLOAT
        2 | 6 => [23; 3],
        // R16G16B16A16_FLOAT
        10 => [10; 3],
        // R11G11B10_FLOAT: 6, 6 and 5
        26 => [6, 6, 5],
        // R9G9B9E5_SHAREDEXP (the shared exponent's leading bit is not
        // implicit: of the nine, the largest channel uses all, so it keeps
        // eight after its leading one)
        67 => [8; 3],
        _ => return None,
    })
}

/// Encodes a non-negative float into an unsigned float with a 5-bit
/// exponent (bias 15) and `man` mantissa bits: 6 for R11G11B10's red and
/// green, 5 for its blue, 10 for the magnitude of a half. Rounds to nearest,
/// ties to even; negative values and -0 become 0; values past the largest
/// finite one clamp to it (render-target conversion); NaN stays NaN.
pub fn encode_small_float(v: f32, man: u32) -> u32 {
    let max_exp = 0x1f;
    let inf = max_exp << man;
    if v.is_nan() {
        return inf | 1;
    }
    if v <= 0.0 {
        return 0;
    }
    let largest = inf - 1;
    if v >= decode_small_float(largest, man) {
        return largest;
    }
    let bits = v.to_bits();
    let exp = ((bits >> 23) & 0xff) as i32 - 127;
    let frac = bits & 0x7f_ffff;
    // The value as a fixed-point number of the target's smallest step: a
    // normal one's step is 2^(exp - man), a subnormal one's 2^(1 - BIAS - man).
    let e = exp.max(1 - BIAS);
    let full = u64::from(frac | 0x80_0000); // 1.frac at 2^-23
    // Shift from 2^-23 steps of 2^exp to 2^-man steps of 2^e.
    let shift = 23 - man as i32 + (e - exp);
    let (q, rem, half) = if shift <= 0 {
        (full << -shift, 0, 1)
    } else if shift >= 64 {
        (0, full, u64::MAX)
    } else {
        (full >> shift, full & ((1 << shift) - 1), 1u64 << (shift - 1))
    };
    let q = if rem > half || (rem == half && q & 1 == 1) { q + 1 } else { q };
    // `q` counts steps of 2^(e - man): for a normal one it holds the
    // implicit one at bit `man`, and rounding may carry into the exponent.
    let q = q as u32;
    if exp < 1 - BIAS {
        // Subnormal (exponent field 0), or rounded up into the first normal.
        return q;
    }
    let field = (e + BIAS) as u32;
    // q in [2^man, 2^(man+1)]: carry when it reaches the top.
    (field << man) + (q - (1 << man))
}

/// Decodes an unsigned float with a 5-bit exponent and `man` mantissa bits.
pub fn decode_small_float(bits: u32, man: u32) -> f32 {
    let exp = (bits >> man) & 0x1f;
    let m = (bits & ((1 << man) - 1)) as f32 / (1u32 << man) as f32;
    match exp {
        0 => m * 2f32.powi(1 - BIAS),
        0x1f if m == 0.0 => f32::INFINITY,
        0x1f => f32::NAN,
        e => (1.0 + m) * 2f32.powi(e as i32 - BIAS),
    }
}

/// Packs RGB into R11G11B10_FLOAT.
pub fn encode_r11g11b10(rgb: [f32; 3]) -> u32 {
    encode_small_float(rgb[0], 6) | encode_small_float(rgb[1], 6) << 11 | encode_small_float(rgb[2], 5) << 22
}

/// Unpacks R11G11B10_FLOAT.
pub fn decode_r11g11b10(v: u32) -> [f32; 3] {
    [
        decode_small_float(v & 0x7ff, 6),
        decode_small_float(v >> 11 & 0x7ff, 6),
        decode_small_float(v >> 22 & 0x3ff, 5),
    ]
}

/// Packs RGB into R9G9B9E5_SHAREDEXP, as `EXT_texture_shared_exponent`
/// describes it: channels clamped to `[0, RGB9E5_MAX]` (NaN to 0), one
/// exponent from the largest, mantissas rounded to nearest.
pub fn encode_rgb9e5(rgb: [f32; 3]) -> u32 {
    let c = rgb.map(|v| if v.is_nan() { 0.0 } else { v.clamp(0.0, RGB9E5_MAX) });
    let most = c[0].max(c[1]).max(c[2]);
    // floor(log2(most)), exactly, from the float's own exponent.
    let log2 = if most > 0.0 { ((most.to_bits() >> 23) & 0xff) as i32 - 127 } else { -BIAS - 1 };
    let mut shared = (-BIAS - 1).max(log2) + 1 + BIAS;
    let scale = |shared: i32| 2f64.powi(shared - BIAS - RGB9E5_MANTISSA as i32);
    // (Rounding the largest may reach 512: one exponent up.)
    let top = (f64::from(most) / scale(shared) + 0.5).floor();
    if top >= f64::from(1u32 << RGB9E5_MANTISSA) {
        shared += 1;
    }
    let m = c.map(|v| (f64::from(v) / scale(shared) + 0.5).floor() as u32);
    (shared as u32) << 27 | m[2] << 18 | m[1] << 9 | m[0]
}

/// Unpacks R9G9B9E5_SHAREDEXP.
pub fn decode_rgb9e5(v: u32) -> [f32; 3] {
    let scale = 2f32.powi((v >> 27) as i32 - BIAS - RGB9E5_MANTISSA as i32);
    [v & 0x1ff, v >> 9 & 0x1ff, v >> 18 & 0x1ff].map(|m| m as f32 * scale)
}

/// Round trip of `rgb` through the DXGI format `format`, for the formats of
/// [`mantissa_bits`] (32-bit float is exact).
pub fn round_trip(format: u32, rgb: [f32; 3]) -> Option<[f32; 3]> {
    Some(match format {
        2 | 6 => rgb,
        10 => rgb.map(|v| decode_small_float(encode_small_float(v, 10), 10)),
        26 => decode_r11g11b10(encode_r11g11b10(rgb)),
        67 => decode_rgb9e5(encode_rgb9e5(rgb)),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_encodings() {
        // 1.0: exponent field 15, mantissa 0.
        assert_eq!(encode_small_float(1.0, 6), 0x3c0);
        assert_eq!(encode_small_float(1.0, 5), 0x1e0);
        assert_eq!(encode_small_float(1.0, 10), 0x3c00);
        // Largest finite values.
        assert_eq!(decode_small_float(0x7bf, 6), 65024.0);
        assert_eq!(decode_small_float(0x3df, 5), 64512.0);
        assert_eq!(decode_small_float(0x7bff, 10), 65504.0);
        // Smallest subnormals: 2^-14 / 2^man.
        assert_eq!(decode_small_float(1, 6), 2f32.powi(-20));
        assert_eq!(decode_small_float(1, 10), 2f32.powi(-24));
        // White in RGB9E5: shared exponent 16, mantissas 256.
        assert_eq!(encode_rgb9e5([1.0; 3]), 0x8402_0100);
        assert_eq!(decode_rgb9e5(0x8402_0100), [1.0; 3]);
        assert_eq!(decode_rgb9e5(encode_rgb9e5([RGB9E5_MAX; 3])), [RGB9E5_MAX; 3]);
        assert_eq!(encode_rgb9e5([0.0; 3]), 0);
        // Clamps, negatives and NaN.
        assert_eq!(encode_small_float(-3.0, 6), 0);
        assert_eq!(encode_small_float(1e9, 6), 0x7bf);
        assert!(decode_small_float(encode_small_float(f32::NAN, 6), 6).is_nan());
        assert_eq!(decode_rgb9e5(encode_rgb9e5([f32::NAN, -1.0, 1e9])), [0.0, 0.0, RGB9E5_MAX]);
    }

    /// Every finite value of the 11-, 10- and 16-bit floats encodes back to
    /// its own bits, and each midpoint between neighbours rounds to the
    /// even one.
    #[test]
    fn small_floats_round_trip_exhaustively_and_round_ties_to_even() {
        for man in [5u32, 6, 10] {
            let finite = 0x1f << man;
            for bits in 0..finite {
                let v = decode_small_float(bits, man);
                assert_eq!(encode_small_float(v, man), bits, "man {man} bits {bits:#x} ({v})");
                if bits + 1 < finite {
                    let next = decode_small_float(bits + 1, man);
                    let mid = (f64::from(v) + f64::from(next)) / 2.0;
                    let even = if bits & 1 == 0 { bits } else { bits + 1 };
                    // (The midpoint is exact in f32 for these widths.)
                    assert_eq!(encode_small_float(mid as f32, man), even, "man {man} tie above {bits:#x}");
                }
            }
        }
    }

    #[test]
    fn rgb9e5_round_trips_its_own_values() {
        for e in 0..32u32 {
            for m in [0u32, 1, 2, 255, 256, 257, 300, 510, 511] {
                // A normalised word: the largest channel at 256 or more,
                // unless the exponent is the lowest.
                let word = e << 27 | m << 18 | (m / 2) << 9 | (m / 3);
                if e > 0 && m < 256 {
                    continue;
                }
                let rgb = decode_rgb9e5(word);
                assert_eq!(decode_rgb9e5(encode_rgb9e5(rgb)), rgb, "{word:#x}");
            }
        }
    }

    /// The largest error of `format` relative to the brightest channel,
    /// over a grey ramp and saturated colours from 2^-10 to 2^10 (the range
    /// lighting lives in), and the distinct levels its grey takes in one
    /// octave (fewer levels: wider bands in a smooth gradient).
    fn measure(format: u32) -> (f64, usize) {
        let mut worst = 0f64;
        let steps = 20_000;
        for i in 0..=steps {
            let x = 2f64.powf(-10.0 + 20.0 * f64::from(i) / f64::from(steps)) as f32;
            for rgb in [[x, x, x], [x, x * 0.5, x * 0.25], [x * 0.3, x * 0.6, x], [x, x * 0.9, x * 0.8]] {
                let out = round_trip(format, rgb).unwrap();
                let most = f64::from(rgb[0].max(rgb[1]).max(rgb[2]));
                for k in 0..3 {
                    worst = worst.max((f64::from(out[k]) - f64::from(rgb[k])).abs() / most);
                }
            }
        }
        let mut levels: Vec<u32> = (0..=4096)
            .map(|i| round_trip(format, [0.25 + 0.25 * i as f32 / 4096.0; 3]).unwrap()[2].to_bits())
            .collect();
        levels.dedup();
        (worst, levels.len())
    }

    /// The numbers a render-target stand-in for R9G9B9E5 is judged by.
    /// Each bound is half a step of the format's mantissa (round to nearest),
    /// so a broken encoder fails here, and a stand-in that keeps less than
    /// R9G9B9E5 shows it in both columns.
    #[test]
    fn precision_and_banding_of_the_formats() {
        let (e67, l67) = measure(67);
        let (e10, l10) = measure(10);
        let (e26, l26) = measure(26);
        eprintln!("R9G9B9E5: worst error {e67:.2e} of the brightest channel, {l67} levels an octave");
        eprintln!("R16G16B16A16_FLOAT: {e10:.2e}, {l10} levels");
        eprintln!("R11G11B10_FLOAT: {e26:.2e}, {l26} levels (blue)");
        // RGB9E5: the brightest channel's step is 2^-8 of its octave.
        assert!(e67 <= 2f64.powi(-9) * 1.0001, "{e67}");
        assert_eq!(l67, 257);
        assert!(e10 <= 2f64.powi(-11) * 1.0001, "{e10}");
        assert_eq!(l10, 1025);
        // R11G11B10's blue: a step of 2^-5 of its octave.
        assert!(e26 <= 2f64.powi(-6) * 1.0001, "{e26}");
        assert_eq!(l26, 33);
        assert!(e10 < e67 && l10 > l67, "16-bit float keeps all of R9G9B9E5");
        assert!(e26 > e67 && l26 < l67, "R11G11B10 does not");
    }
}
