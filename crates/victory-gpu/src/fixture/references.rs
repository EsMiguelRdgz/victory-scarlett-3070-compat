//! Numerical references of format behaviour on WARP (M2b).
//!
//! Each test establishes, on generated data, what one operation does to
//! values of one format: what a shader reads for channels a format does not
//! store, what a render-target or UAV write keeps of a value (range, sign,
//! NaN, INF, rounding), what blending reads as destination alpha, what a
//! cast view and a copy keep. WARP stands for the D3D12 rules here; the
//! spec text each claim rests on is cited in `docs/m2b-resource-correctness.md`.
//! Tests print their tables (`--nocapture`) for that report.

use super::*;
use victory_formats::packed_float as pf;

const RT: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_RENDER_TARGET;
const SR: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
const UA: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;

fn u32s(bytes: &[u8]) -> Vec<u32> {
    bytes
        .chunks_exact(4)
        .map(|c| u32::from_le_bytes(c.try_into().unwrap()))
        .collect()
}

fn u16s(bytes: &[u8]) -> Vec<u16> {
    bytes
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes(c.try_into().unwrap()))
        .collect()
}

/// Channels a format does not store read as 0, alpha as 1 (DXGI's
/// defaults), through an SRV: R32, R16G16, R11G11B10, R9G9B9E5, R8, B5G6R5.
#[test]
fn warp_missing_channels_read_as_zero_and_alpha_as_one() {
    let Some(mut warp) = Warp::new() else {
        return;
    };
    // (format, texel bytes of a value whose stored channels are non-zero, stored channels)
    let cases: [(DXGI_FORMAT, Vec<u8>, usize); 6] = [
        (DXGI_FORMAT_R32_FLOAT, 0.75f32.to_le_bytes().to_vec(), 1),
        (
            DXGI_FORMAT_R16G16_FLOAT,
            [
                f32_to_f16(0.5).to_le_bytes(),
                f32_to_f16(0.25).to_le_bytes(),
            ]
            .concat(),
            2,
        ),
        (
            DXGI_FORMAT_R11G11B10_FLOAT,
            pf::encode_r11g11b10([0.5, 0.25, 0.125])
                .to_le_bytes()
                .to_vec(),
            3,
        ),
        (
            DXGI_FORMAT_R9G9B9E5_SHAREDEXP,
            pf::encode_rgb9e5([0.5, 0.25, 0.125]).to_le_bytes().to_vec(),
            3,
        ),
        (DXGI_FORMAT_R8_UNORM, vec![255], 1),
        (
            DXGI_FORMAT_B5G6R5_UNORM,
            0xffffu16.to_le_bytes().to_vec(),
            3,
        ),
    ];
    for (format, texel, stored) in cases {
        if !warp.supports(format, D3D12_FORMAT_SUPPORT1_SHADER_LOAD) {
            eprintln!(
                "missing channels: format {} not loadable on WARP; skipped",
                format.0
            );
            continue;
        }
        let (w, h) = (4u32, 2u32);
        let tex = warp.texture(
            &tex_desc(format, w.into(), h, D3D12_RESOURCE_FLAG_NONE),
            D3D12_RESOURCE_STATE_COMMON,
            None,
        );
        warp.barrier(&tex, D3D12_RESOURCE_STATE_COMMON, SR);
        let all: Vec<u8> = texel
            .iter()
            .copied()
            .cycle()
            .take(texel.len() * (w * h) as usize)
            .collect();
        warp.upload(&tex, 0, &all, SR);
        let seen = warp.load_texels(&tex, srv_2d(format, IDENTITY), w, h)[0];
        eprintln!("missing channels: format {:3} reads {seen:?}", format.0);
        for c in stored..3 {
            assert_eq!(
                seen[c], 0.0,
                "format {} channel {c} not stored: reads 0",
                format.0
            );
        }
        assert_eq!(seen[3], 1.0, "format {} has no alpha: reads 1", format.0);
        for c in 0..stored {
            assert!(seen[c] > 0.0, "format {} channel {c} is stored", format.0);
        }
    }
}

/// R9G9B9E5 texels a shader reads are exactly the reference decoder's
/// values, over a generated ramp of every exponent and mantissa pattern.
#[test]
fn warp_rgb9e5_reads_match_the_reference_decoder() {
    let Some(mut warp) = Warp::new() else {
        return;
    };
    let (w, h) = (64u32, 32u32);
    let words: Vec<u32> = (0..w * h)
        .map(|i| {
            let e = i % 32;
            let m = i.wrapping_mul(2_654_435_761) >> 5; // spread mantissas
            e << 27 | (m & 0x7ff_ffff)
        })
        .collect();
    let tex = warp.texture(
        &tex_desc(
            DXGI_FORMAT_R9G9B9E5_SHAREDEXP,
            w.into(),
            h,
            D3D12_RESOURCE_FLAG_NONE,
        ),
        D3D12_RESOURCE_STATE_COMMON,
        None,
    );
    warp.barrier(&tex, D3D12_RESOURCE_STATE_COMMON, SR);
    warp.upload(
        &tex,
        0,
        &words
            .iter()
            .flat_map(|w| w.to_le_bytes())
            .collect::<Vec<_>>(),
        SR,
    );
    let seen = warp.load_texels(&tex, srv_2d(DXGI_FORMAT_R9G9B9E5_SHAREDEXP, IDENTITY), w, h);
    let mut worst = 0f32;
    for (i, (&word, t)) in words.iter().zip(&seen).enumerate() {
        let want = pf::decode_rgb9e5(word);
        for c in 0..3 {
            let rel = if want[c] == 0.0 {
                t[c].abs()
            } else {
                ((t[c] - want[c]) / want[c]).abs()
            };
            worst = worst.max(rel);
            assert!(
                rel <= 1e-7,
                "texel {i} {word:#010x} channel {c}: {} against {}",
                t[c],
                want[c]
            );
        }
    }
    eprintln!(
        "rgb9e5 decode: {} texels, worst relative difference {worst:e}",
        words.len()
    );
}

/// What a render-target write and a typed UAV store keep of special and
/// boundary values, per float format. Asserted: the rules the stand-ins
/// differ by (R11G11B10 and RGB9E5 have no sign; RGBA16F keeps negatives
/// and NaN). Printed: every stored value (for the report).
#[test]
fn warp_float_writes_keep_range_sign_and_nan_per_format() {
    let Some(mut warp) = Warp::new() else {
        return;
    };
    // Each pixel x writes VALUES[x] to every channel.
    let values: [f32; 12] = [
        -1.0,
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        70000.0,
        65504.0,
        65408.0,
        1.0 + 3.0 * 2f32.powi(-12), // between halves 1 and 1 + 2^-10, nearer the upper one
        1.0 + 2f32.powi(-11),       // the halfway point of halves (ties)
        1e-8,
        0.5,
        -0.0,
    ];
    let list = values
        .iter()
        .map(|&v| hlsl(v))
        .collect::<Vec<_>>()
        .join(", ");
    let n = values.len() as u32;
    let ps = format!(
        "static const float V[{n}] = {{ {list} }};
float4 main(float4 p : SV_Position) : SV_Target {{ float v = V[(uint)p.x]; return float4(v, v, v, v); }}"
    );
    let uav_cs = |format: &str| {
        format!(
            r#"
#define RS "DescriptorTable(UAV(u0))"
static const float V[{n}] = {{ {list} }};
RWTexture2D<{format}> o : register(u0);
[RootSignature(RS)]
[numthreads({n}, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {{ float v = V[id.x]; o[id.xy] = v; }}
"#
        )
    };
    type Decode = fn(&[u8]) -> Vec<f32>;
    let half: Decode = |b| u16s(b).chunks(4).map(|c| f16_to_f32(c[0])).collect();
    let small: Decode = |b| {
        u32s(b)
            .iter()
            .map(|&w| pf::decode_r11g11b10(w)[0])
            .collect()
    };
    let shared: Decode = |b| u32s(b).iter().map(|&w| pf::decode_rgb9e5(w)[0]).collect();
    let formats: [(DXGI_FORMAT, &str, Decode); 3] = [
        (DXGI_FORMAT_R16G16B16A16_FLOAT, "float4", half),
        (DXGI_FORMAT_R11G11B10_FLOAT, "float3", small),
        (DXGI_FORMAT_R9G9B9E5_SHAREDEXP, "float3", shared),
    ];
    for (format, uav_type, decode) in formats {
        if !warp.supports(format, D3D12_FORMAT_SUPPORT1_RENDER_TARGET) {
            eprintln!(
                "float writes: format {} is no render target on WARP; skipped",
                format.0
            );
            continue;
        }
        let flags =
            D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET | D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
        let tex = warp.texture(&tex_desc(format, n.into(), 1, flags), RT, None);
        warp.draw(&ps, &tex, format, opaque());
        let rt = decode(&warp.read(&tex, 0, RT));
        warp.barrier(&tex, RT, UA);
        let uav = if warp.supports(format, D3D12_FORMAT_SUPPORT1_TYPED_UNORDERED_ACCESS_VIEW) {
            warp.compute(
                &uav_cs(uav_type),
                &[Bound::Unordered(&tex, uav_2d(format))],
                [1, 1, 1],
            );
            Some(decode(&warp.read(&tex, 0, UA)))
        } else {
            None
        };
        for (x, &v) in values.iter().enumerate() {
            eprintln!(
                "float writes: format {:2} wrote {v:>14e} render target {:>14e} uav {:>14}",
                format.0,
                rt[x],
                uav.as_ref().map_or("-".into(), |u| format!("{:e}", u[x]))
            );
        }
        let shared_exponent = format == DXGI_FORMAT_R9G9B9E5_SHAREDEXP;
        let unsigned = format == DXGI_FORMAT_R11G11B10_FLOAT || shared_exponent;
        // Sign: the unsigned formats clamp negatives to 0; the half keeps them.
        assert_eq!(
            rt[0],
            if unsigned { 0.0 } else { -1.0 },
            "format {} writes -1",
            format.0
        );
        // NaN and +INF: kept where the format encodes them; R9G9B9E5 has
        // neither (NaN becomes 0, INF the largest value).
        if shared_exponent {
            assert_eq!(rt[1], 0.0, "R9G9B9E5 writes NaN as 0");
            assert_eq!(
                rt[2],
                pf::RGB9E5_MAX,
                "R9G9B9E5 writes +INF as its largest value"
            );
            assert_eq!(rt[4], pf::RGB9E5_MAX, "R9G9B9E5 clamps 70000");
        } else {
            assert!(rt[1].is_nan(), "format {} keeps NaN", format.0);
            assert_eq!(rt[2], f32::INFINITY, "format {} keeps +INF", format.0);
        }
        if let Some(u) = &uav {
            for x in 0..values.len() {
                assert!(
                    u[x] == rt[x] || (u[x].is_nan() && rt[x].is_nan()),
                    "format {}: a UAV store keeps {} as a target write does ({} against {})",
                    format.0,
                    values[x],
                    u[x],
                    rt[x]
                );
            }
        }
        // The rounding the reference encoder assumes (nearest even) against
        // what the adapter stores, for the value between two steps.
        let between = values[7];
        let want = if shared_exponent {
            pf::decode_rgb9e5(pf::encode_rgb9e5([between; 3]))[0]
        } else if unsigned {
            pf::decode_small_float(pf::encode_small_float(between, 6), 6)
        } else {
            f16_to_f32(f32_to_f16(between))
        };
        eprintln!(
            "float writes: format {:2} rounds {between} to {} (nearest-even reference {want})",
            format.0, rt[7]
        );
    }
}

/// Destination alpha of a target that stores none is 1: DEST_ALPHA blends
/// as ONE, INV_DEST_ALPHA as ZERO, SRC_ALPHA_SAT's f = min(As, 1 - Ad) as 0.
/// Measured on R11G11B10 (no alpha) against RGBA16F (alpha 0 stored).
#[test]
fn warp_blend_reads_destination_alpha_one_for_targets_without_alpha() {
    let Some(mut warp) = Warp::new() else {
        return;
    };
    let dest = [0.25f32, 0.5, 0.75, 0.0];
    let ps = constant_ps(["1.0", "0.5", "0.25", "0.5"]);
    let cases = [
        (
            "color * DEST_ALPHA",
            blend(
                D3D12_BLEND_DEST_ALPHA,
                D3D12_BLEND_ZERO,
                D3D12_BLEND_ONE,
                D3D12_BLEND_ZERO,
            ),
            [1.0, 0.5, 0.25],
        ),
        (
            "dest * INV_DEST_ALPHA",
            blend(
                D3D12_BLEND_ZERO,
                D3D12_BLEND_INV_DEST_ALPHA,
                D3D12_BLEND_ONE,
                D3D12_BLEND_ZERO,
            ),
            [0.0; 3],
        ),
        (
            "color * SRC_ALPHA_SAT + dest",
            blend(
                D3D12_BLEND_SRC_ALPHA_SAT,
                D3D12_BLEND_ONE,
                D3D12_BLEND_ONE,
                D3D12_BLEND_ZERO,
            ),
            [0.25, 0.5, 0.75],
        ),
    ];
    for (name, desc, want) in cases {
        let mut got = Vec::new();
        for format in [DXGI_FORMAT_R11G11B10_FLOAT, DXGI_FORMAT_R16G16B16A16_FLOAT] {
            let tex = warp.texture(
                &tex_desc(format, 4, 4, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET),
                RT,
                None,
            );
            warp.clear(&tex, format, dest);
            warp.draw(&ps, &tex, format, desc);
            let bytes = warp.read(&tex, 0, RT);
            let rgb = if format == DXGI_FORMAT_R11G11B10_FLOAT {
                pf::decode_r11g11b10(u32s(&bytes)[0])
            } else {
                let h = u16s(&bytes);
                [f16_to_f32(h[0]), f16_to_f32(h[1]), f16_to_f32(h[2])]
            };
            eprintln!("blend {name}: format {:2} gives {rgb:?}", format.0);
            got.push(rgb);
        }
        assert_eq!(
            got[0], want,
            "{name} on a target without alpha (destination alpha 1)"
        );
        assert_ne!(
            got[1], want,
            "{name} on RGBA16F with alpha 0 stored differs: the stand-in needs the rewrite"
        );
    }
}

/// D3D12 relaxed casting (RS2+): a fully typed R8G8B8A8_UNORM texture takes
/// an R8G8B8A8_UNORM_SRGB view, which decodes sRGB on read, and an
/// R8G8B8A8_UINT view, which reads the bytes as integers.
#[test]
fn warp_a_typed_texture_takes_views_of_other_formats_of_its_family() {
    let Some(mut warp) = Warp::new() else {
        return;
    };
    let mut o3 = D3D12_FEATURE_DATA_D3D12_OPTIONS3::default();
    // SAFETY: a plain query into our own structure.
    unsafe {
        warp.device
            .CheckFeatureSupport(
                D3D12_FEATURE_D3D12_OPTIONS3,
                (&raw mut o3).cast(),
                size_of_val(&o3) as u32,
            )
            .unwrap();
    }
    eprintln!(
        "casting: CastingFullyTypedFormatSupported = {}",
        o3.CastingFullyTypedFormatSupported.as_bool()
    );
    assert!(o3.CastingFullyTypedFormatSupported.as_bool());
    let (w, h) = (64u32, 4u32);
    let tex = warp.texture(
        &tex_desc(
            DXGI_FORMAT_R8G8B8A8_UNORM,
            w.into(),
            h,
            D3D12_RESOURCE_FLAG_NONE,
        ),
        D3D12_RESOURCE_STATE_COMMON,
        None,
    );
    warp.barrier(&tex, D3D12_RESOURCE_STATE_COMMON, SR);
    let texels: Vec<u8> = (0..w * h * 4).map(|i| ((i / 4) * 4 % 256) as u8).collect();
    warp.upload(&tex, 0, &texels, SR);
    let srgb = warp.load_texels(
        &tex,
        srv_2d(DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, IDENTITY),
        w,
        h,
    );
    let mut worst = 0f32;
    for (i, t) in srgb.iter().enumerate() {
        let c = f32::from(texels[i * 4]) / 255.0;
        let want = if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        };
        worst = worst.max((t[0] - want).abs());
        // Alpha is never sRGB.
        assert!((t[3] - f32::from(texels[i * 4 + 3]) / 255.0).abs() < 1e-6);
    }
    eprintln!(
        "casting: UNORM texture through an sRGB view: worst difference from the ideal curve {worst:e}"
    );
    assert!(
        worst < 1e-3,
        "an sRGB view of a typed UNORM texture decodes sRGB"
    );
    // A typed integer view: `Texture2D<uint4>`.
    let count = w * h;
    let out = warp.buffer(u64::from(count) * 16, D3D12_HEAP_TYPE_CUSTOM);
    let source = format!(
        r#"
#define RS "DescriptorTable(SRV(t0), UAV(u0))"
Texture2D<uint4> t : register(t0);
RWStructuredBuffer<uint4> o : register(u0);
[RootSignature(RS)]
[numthreads(8, 4, 1)]
void main(uint3 id : SV_DispatchThreadID) {{ o[id.y * {w} + id.x] = t.Load(int3(id.xy, 0)); }}
"#
    );
    warp.compute(
        &source,
        &[
            Bound::Shader(&tex, srv_2d(DXGI_FORMAT_R8G8B8A8_UINT, IDENTITY)),
            Bound::Unordered(&out, uav_structured(count, 16)),
        ],
        [w / 8, h / 4, 1],
    );
    let ints = u32s(&warp.bytes(&out, count as usize * 16));
    for (i, &v) in ints.iter().enumerate() {
        assert_eq!(v, u32::from(texels[i]), "integer view of byte {i}");
    }
}

/// Copies: a typed copy within a family keeps bits (UNORM to UNORM_SRGB),
/// and R9G9B9E5 to R32_UINT is a bit-exact reinterpretation (the documented
/// 32-bit reinterpret pair).
#[test]
fn warp_copies_within_a_family_and_reinterpret_pairs_keep_bits() {
    let Some(mut warp) = Warp::new() else {
        return;
    };
    let (w, h) = (32u32, 8u32);
    let words: Vec<u8> = (0..w * h)
        .flat_map(|i| (i.wrapping_mul(0x9e37_79b9) | 1).to_le_bytes())
        .collect();
    for (from, to) in [
        (DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB),
        (DXGI_FORMAT_R9G9B9E5_SHAREDEXP, DXGI_FORMAT_R32_UINT),
        (DXGI_FORMAT_R32_UINT, DXGI_FORMAT_R9G9B9E5_SHAREDEXP),
    ] {
        let a = warp.texture(
            &tex_desc(from, w.into(), h, D3D12_RESOURCE_FLAG_NONE),
            D3D12_RESOURCE_STATE_COMMON,
            None,
        );
        let b = warp.texture(
            &tex_desc(to, w.into(), h, D3D12_RESOURCE_FLAG_NONE),
            D3D12_RESOURCE_STATE_COMMON,
            None,
        );
        warp.upload(&a, 0, &words, D3D12_RESOURCE_STATE_COMMON);
        warp.copy_texture(&b, &a, D3D12_RESOURCE_STATE_COMMON);
        let back = warp.read(&b, 0, D3D12_RESOURCE_STATE_COMMON);
        eprintln!(
            "copies: format {} to {}: bit-exact {}",
            from.0,
            to.0,
            back == words
        );
        assert_eq!(back, words, "copy {} to {}", from.0, to.0);
    }
}

/// The stand-ins of the 16-bit colour targets against the formats
/// themselves where WARP renders them: a ramp written to B5G5R5A1 or
/// B4G4R4A4 and to R8G8B8A8 (the stand-in) differs by the quantization
/// only for colour; B5G5R5A1's one-bit alpha keeps 0 or 1, the stand-in
/// the written fraction.
#[test]
fn warp_sixteen_bit_colour_against_its_rgba8_stand_in() {
    let Some(mut warp) = Warp::new() else {
        return;
    };
    let n = 64u32;
    let ps = format!(
        "float4 main(float4 p : SV_Position) : SV_Target {{ float v = (floor(p.x) + 0.5) / {n}.0; return float4(v, 1 - v, v * 0.5, v); }}"
    );
    let read8 = |b: &[u8]| -> Vec<[f32; 4]> {
        b.chunks(4)
            .map(|c| std::array::from_fn(|i| f32::from(c[i]) / 255.0))
            .collect()
    };
    let stand_in = {
        let t = warp.texture(
            &tex_desc(
                DXGI_FORMAT_R8G8B8A8_UNORM,
                n.into(),
                1,
                D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
            ),
            RT,
            None,
        );
        warp.draw(&ps, &t, DXGI_FORMAT_R8G8B8A8_UNORM, opaque());
        read8(&warp.read(&t, 0, RT))
    };
    type Unpack = fn(u16) -> [f32; 4];
    let b5g5r5a1: Unpack = |v| {
        let c = |s: u32, bits: u32| {
            f32::from((v >> s) & ((1 << bits) - 1) as u16) / ((1u32 << bits) - 1) as f32
        };
        [c(10, 5), c(5, 5), c(0, 5), c(15, 1)]
    };
    let b4g4r4a4: Unpack = |v| {
        let c = |s: u32| f32::from((v >> s) & 0xf) / 15.0;
        [c(8), c(4), c(0), c(12)]
    };
    for (format, unpack) in [
        (DXGI_FORMAT_B5G5R5A1_UNORM, b5g5r5a1),
        (DXGI_FORMAT_B4G4R4A4_UNORM, b4g4r4a4),
    ] {
        if !warp.supports(format, D3D12_FORMAT_SUPPORT1_RENDER_TARGET) {
            eprintln!(
                "16-bit colour: format {} is no render target on WARP; skipped",
                format.0
            );
            continue;
        }
        let t = warp.texture(
            &tex_desc(format, n.into(), 1, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET),
            RT,
            None,
        );
        warp.draw(&ps, &t, format, opaque());
        let native: Vec<[f32; 4]> = u16s(&warp.read(&t, 0, RT))
            .into_iter()
            .map(unpack)
            .collect();
        let mut worst = [0f32; 4];
        for (a, b) in native.iter().zip(&stand_in) {
            for c in 0..4 {
                worst[c] = worst[c].max((a[c] - b[c]).abs());
            }
        }
        eprintln!(
            "16-bit colour: format {:3} against the RGBA8 stand-in: worst difference per channel {worst:?}",
            format.0
        );
        if format == DXGI_FORMAT_B5G5R5A1_UNORM {
            assert!(
                native.iter().all(|t| t[3] == 0.0 || t[3] == 1.0),
                "one-bit alpha"
            );
            assert!(
                worst[3] > 0.4,
                "the stand-in keeps the written alpha fraction"
            );
        }
        for c in 0..3 {
            let bits = if format == DXGI_FORMAT_B5G5R5A1_UNORM {
                5
            } else {
                4
            };
            assert!(
                worst[c] <= 0.5 / ((1 << bits) - 1) as f32 + 1.0 / 255.0,
                "colour within half a step"
            );
        }
    }
}

/// Our copyable footprints (`resource::copyable_footprints`, what the title
/// asks the device for) against the adapter's own, for generated
/// descriptions of plain DXGI formats: offsets, pitches, rows, row sizes
/// and totals.
#[test]
fn warp_copyable_footprints_match_the_adapter() {
    let Some(warp) = Warp::new() else {
        return;
    };
    let formats = [
        2u32, 6, 10, 24, 26, 28, 34, 41, 49, 54, 61, 67, 71, 74, 77, 80, 83, 85, 87, 95, 98, 115,
    ];
    let sizes = [
        (1u64, 1u32, 1u16, 1u16),
        (7, 5, 1, 3),
        (256, 64, 1, 0),
        (1000, 3, 2, 4),
        (33, 17, 4, 0),
        (64, 64, 6, 1),
    ];
    let mut checked = 0;
    let mut differ = Vec::new();
    for &f in &formats {
        for &(w, h, slices, mips) in &sizes {
            for dimension in [
                D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                D3D12_RESOURCE_DIMENSION_TEXTURE3D,
            ] {
                let mut d = tex_desc(DXGI_FORMAT(f as i32), w, h, D3D12_RESOURCE_FLAG_NONE);
                d.Dimension = dimension;
                d.DepthOrArraySize = slices;
                d.MipLevels = mips;
                let block = matches!(f, 70..=84 | 94..=99);
                if block && (w % 4 != 0 || h % 4 != 0)
                    || dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D && block && slices > 1
                {
                    continue;
                }
                // Mips 0: the full chain, as both count it.
                let full = 64
                    - w.max(u64::from(h))
                        .max(if dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D {
                            u64::from(slices)
                        } else {
                            1
                        })
                        .leading_zeros();
                let mips = if mips == 0 { full } else { u32::from(mips) };
                let subs = mips
                    * if dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D {
                        1
                    } else {
                        u32::from(slices)
                    };
                let n = subs as usize;
                let (mut l, mut r, mut s, mut t) = (
                    vec![D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(); n],
                    vec![0u32; n],
                    vec![0u64; n],
                    0u64,
                );
                // SAFETY: a plain query into our own arrays of `n`.
                unsafe {
                    warp.device.GetCopyableFootprints(
                        &d,
                        0,
                        subs,
                        0,
                        Some(l.as_mut_ptr()),
                        Some(r.as_mut_ptr()),
                        Some(s.as_mut_ptr()),
                        Some(&mut t),
                    );
                }
                if t == u64::MAX {
                    continue; // the adapter refuses this description
                }
                let (mut ml, mut mr, mut ms, mut mt) = (
                    vec![crate::resource::NO_FOOTPRINT_FOR_TESTS; n],
                    vec![0u32; n],
                    vec![0u64; n],
                    0u64,
                );
                crate::resource::copyable_footprints(
                    std::ptr::null_mut(),
                    (&raw const d).cast(),
                    0,
                    subs,
                    0,
                    ml.as_mut_ptr(),
                    mr.as_mut_ptr(),
                    ms.as_mut_ptr(),
                    &mut mt,
                );
                checked += 1;
                // SAFETY: both footprints are 32 bytes in one layout.
                let ours: Vec<D3D12_PLACED_SUBRESOURCE_FOOTPRINT> = ml
                    .iter()
                    .map(|p| unsafe { std::mem::transmute_copy(p) })
                    .collect();
                for i in 0..n {
                    let (a, b) = (&ours[i], &l[i]);
                    let same = a.Offset == b.Offset
                        && a.Footprint.Format == b.Footprint.Format
                        && (
                            a.Footprint.Width,
                            a.Footprint.Height,
                            a.Footprint.Depth,
                            a.Footprint.RowPitch,
                        ) == (
                            b.Footprint.Width,
                            b.Footprint.Height,
                            b.Footprint.Depth,
                            b.Footprint.RowPitch,
                        )
                        && mr[i] == r[i]
                        && ms[i] == s[i];
                    if !same {
                        differ.push(format!("f{f} {w}x{h}x{slices} mips {mips} dim {} sub {i}: ours {:?} rows {} size {} / adapter {:?} rows {} size {}", dimension.0, a, mr[i], ms[i], b, r[i], s[i]));
                    }
                }
                if mt != t {
                    differ.push(format!(
                        "f{f} {w}x{h}x{slices} mips {mips} dim {}: total ours {mt} adapter {t}",
                        dimension.0
                    ));
                }
            }
        }
    }
    eprintln!(
        "footprints: {checked} descriptions checked, {} differences",
        differ.len()
    );
    for d in differ.iter().take(40) {
        eprintln!("footprints: {d}");
    }
    assert!(differ.is_empty(), "{} footprint differences", differ.len());
}

/// Measurements for the M2b report (`--ignored --nocapture`): what each
/// stand-in and each title format takes on WARP (`GetResourceAllocationInfo`
/// of a render target) and in the title's own layout
/// (`resource::allocation_info`), and what converting between them costs on
/// the CPU (reference encoders) and as one compute pass on WARP. WARP runs
/// on the CPU: its timings compare passes with each other, not with a card.
#[test]
#[ignore = "measurement: run with --ignored --nocapture"]
fn measure_stand_in_allocations_and_conversion_costs() {
    let Some(mut warp) = Warp::new() else {
        return;
    };
    let sizes: [(u64, u32); 4] = [(1280, 720), (1920, 1080), (2560, 1440), (3840, 2160)];
    let pairs: [(u32, u32, &str); 4] = [
        (67, 10, "R9G9B9E5 -> RGBA16F (default)"),
        (67, 26, "R9G9B9E5 -> R11G11B10 (opt-in)"),
        (86, 28, "B5G5R5A1 -> RGBA8"),
        (115, 28, "B4G4R4A4 -> RGBA8"),
    ];
    eprintln!(
        "| pair | size | title layout bytes | WARP title-format bytes | WARP stand-in bytes | stand-in / title |"
    );
    for (title, stand_in, name) in pairs {
        for (w, h) in sizes {
            let host_bytes = |f: u32| {
                let d = tex_desc(
                    DXGI_FORMAT(f as i32),
                    w,
                    h,
                    D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                );
                // SAFETY: a plain query of one description.
                let info = unsafe { warp.device.GetResourceAllocationInfo(0, &[d]) };
                if info.SizeInBytes == u64::MAX {
                    None
                } else {
                    Some(info.SizeInBytes)
                }
            };
            // The title's own size: the console layout of a render target.
            let mut d = tex_desc(
                DXGI_FORMAT(title as i32),
                w,
                h,
                D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
            );
            d.Layout = D3D12_TEXTURE_LAYOUT_UNKNOWN;
            let mut out = std::mem::MaybeUninit::<crate::resource::AllocationInfo>::uninit();
            crate::resource::allocation_info(
                out.as_mut_ptr(),
                std::ptr::null_mut(),
                0,
                1,
                (&raw const d).cast(),
            );
            // SAFETY: written by the call.
            let console = unsafe { out.as_ptr().cast::<[u64; 2]>().read() }[0];
            let (t, s) = (host_bytes(title), host_bytes(stand_in));
            eprintln!(
                "| {name} | {w}x{h} | {console} | {} | {} | {:.2} |",
                t.map_or("not renderable".into(), |b| b.to_string()),
                s.map_or("-".into(), |b| b.to_string()),
                s.unwrap_or(0) as f64 / console as f64
            );
        }
    }
    // CPU conversion, reference encoders, 1920x1080 of a generated gradient.
    let n = 1920 * 1080usize;
    let texels: Vec<[f32; 3]> = (0..n)
        .map(|i| {
            let x = (i % 1920) as f32 / 1920.0;
            let y = (i / 1920) as f32 / 1080.0;
            [x * 64.0, y * 8.0, (x * y) * 1024.0]
        })
        .collect();
    let time = |f: &mut dyn FnMut() -> u64| {
        let mut best = f64::MAX;
        let mut sink = 0;
        for _ in 0..5 {
            let t = std::time::Instant::now();
            sink ^= f();
            best = best.min(t.elapsed().as_secs_f64());
        }
        std::hint::black_box(sink);
        best
    };
    let enc9 = time(&mut || {
        texels
            .iter()
            .map(|&c| u64::from(pf::encode_rgb9e5(c)))
            .sum()
    });
    let words: Vec<u32> = texels.iter().map(|&c| pf::encode_rgb9e5(c)).collect();
    let dec9 = time(&mut || {
        words
            .iter()
            .map(|&w| pf::decode_rgb9e5(w)[0].to_bits() as u64)
            .sum()
    });
    let enc16 = time(&mut || {
        texels
            .iter()
            .map(|c| {
                u64::from(f32_to_f16(c[0]))
                    + u64::from(f32_to_f16(c[1]))
                    + u64::from(f32_to_f16(c[2]))
            })
            .sum()
    });
    eprintln!(
        "cpu 1920x1080 (one thread, reference code): encode RGB9E5 {:.1} ms ({:.1} ns/texel), decode RGB9E5 {:.1} ms, encode 3 halves {:.1} ms",
        enc9 * 1e3,
        enc9 * 1e9 / n as f64,
        dec9 * 1e3,
        enc16 * 1e3
    );
    // One compute pass on WARP: RGBA16F stand-in to R9G9B9E5 (typed UAV
    // store; what a converting copy between the two would cost), against a
    // plain same-format copy pass.
    let (w, h) = (1920u32, 1080u32);
    let src = warp.texture(
        &tex_desc(
            DXGI_FORMAT_R16G16B16A16_FLOAT,
            w.into(),
            h,
            D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
        ),
        RT,
        None,
    );
    warp.clear(&src, DXGI_FORMAT_R16G16B16A16_FLOAT, [0.5, 2.0, 100.0, 1.0]);
    warp.barrier(&src, RT, SR);
    for (dst_format, ty) in [
        (DXGI_FORMAT_R9G9B9E5_SHAREDEXP, "float3"),
        (DXGI_FORMAT_R16G16B16A16_FLOAT, "float4"),
    ] {
        if !warp.supports(
            dst_format,
            D3D12_FORMAT_SUPPORT1_TYPED_UNORDERED_ACCESS_VIEW,
        ) {
            continue;
        }
        let dst = warp.texture(
            &tex_desc(
                dst_format,
                w.into(),
                h,
                D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ),
            UA,
            None,
        );
        let cs = format!(
            r#"
#define RS "DescriptorTable(SRV(t0), UAV(u0))"
Texture2D<float4> s : register(t0);
RWTexture2D<{ty}> d : register(u0);
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {{ d[id.xy] = s.Load(int3(id.xy, 0)).{swz}; }}
"#,
            swz = if ty == "float3" { "rgb" } else { "rgba" }
        );
        let mut best = f64::MAX;
        for _ in 0..3 {
            let t = std::time::Instant::now();
            warp.compute(
                &cs,
                &[
                    Bound::Shader(&src, srv_2d(DXGI_FORMAT_R16G16B16A16_FLOAT, IDENTITY)),
                    Bound::Unordered(&dst, uav_2d(dst_format)),
                ],
                [w / 8, h.div_ceil(8), 1],
            );
            best = best.min(t.elapsed().as_secs_f64());
        }
        let got = warp.read(&dst, 0, UA);
        let first = if dst_format == DXGI_FORMAT_R9G9B9E5_SHAREDEXP {
            format!("{:?}", pf::decode_rgb9e5(u32s(&got)[0]))
        } else {
            "-".into()
        };
        eprintln!(
            "warp pass 1920x1080 RGBA16F -> format {}: {:.1} ms (incl. compile and submit), first texel {first}",
            dst_format.0,
            best * 1e3
        );
    }
}
