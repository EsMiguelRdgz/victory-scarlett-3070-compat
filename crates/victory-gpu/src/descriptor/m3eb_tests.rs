//! (M3E-B) Standard D3D12 format correctness, BC linear/sRGB numerical decoding,
//! and TD-M3EA-6..9 descriptor-hardening regression tests on WARP.
//!
//! All resources and shaders are original synthetic fixtures executed on the
//! D3D12 WARP software adapter. Decision-layer assertions (`fits`, `views::*`,
//! `null_kind`) are explicitly separated from executed WARP GPU readbacks.

use std::sync::atomic::Ordering::Relaxed;

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use super::host::{fits, null_kind, NullKind};
use super::views::{self, Refusal, Shape};
use super::View;
use crate::fixture::{srv_2d, tex_desc, uav_structured, Bound, Warp, IDENTITY};
use crate::resource::{cast_allowed, family, is_typeless, srgb_linear, SRGB};

const SR: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Encodes a solid 4x4 BC7 Mode 6 block where every texel decodes to
/// `(r7 << 1 | p, g7 << 1 | p, b7 << 1 | p, a7 << 1 | p)`.
fn bc7_mode6_solid(r7: u8, g7: u8, b7: u8, a7: u8, p: u8) -> [u8; 16] {
    let mut bits: u128 = 1u128 << 6; // Mode 6: 6 leading zeros, bit 6 = 1
    let mut pos = 7u32;
    let mut push = |val: u8, width: u32| {
        bits |= u128::from(val) << pos;
        pos += width;
    };
    push(r7, 7);
    push(r7, 7);
    push(g7, 7);
    push(g7, 7);
    push(b7, 7);
    push(b7, 7);
    push(a7, 7);
    push(a7, 7);
    push(p & 1, 1); // p0
    push(p & 1, 1); // p1
                    // All 4-bit indices remain 0 -> selects endpoint 0 exactly.
    let _ = pos;
    bits.to_le_bytes()
}

/// (M3E-B B1 / Discovery E3) Standard D3D12 format compatibility:
/// - Legal typed views of typeless resources (`R32_TYPELESS` -> `R32_FLOAT` / `R32_UINT`)
///   produce exact IEEE-754 float values and bit-exact uint32 values on WARP.
/// - Legal relaxed casts on typed resources (`R8G8B8A8_UNORM` -> `SRGB` / `UINT`)
///   preserve the requested view format and decode accurately on WARP.
/// - Disallowed casts on typed resources (`R32_FLOAT` -> `R32_UINT`,
///   `R8G8B8A8_UNORM` -> `R8G8B8A8_SNORM`, `R16G16B16A16_FLOAT` -> `R16G16B16A16_UINT`),
///   cross-family views, and typeless view formats are refused (`fits` returns false)
///   rather than silently falling back to the resource's format.
#[test]
fn m3eb_e3_format_compatibility_matrix_and_warp_readbacks() {
    let Some(mut warp) = Warp::new() else {
        return;
    };
    if !warp.require_typed_casting() {
        return;
    }

    // --- 1. Legal typed views of a typeless resource (real WARP GPU readback) ---
    let (w, h) = (4u32, 4u32);
    let typeless_r32 = warp.texture(
        &tex_desc(
            DXGI_FORMAT_R32_TYPELESS,
            w.into(),
            h,
            D3D12_RESOURCE_FLAG_NONE,
        ),
        D3D12_RESOURCE_STATE_COMMON,
        None,
    );
    warp.barrier(&typeless_r32, D3D12_RESOURCE_STATE_COMMON, SR);

    let vals: [f32; 16] = [
        1.0, -2.5, 0.25, 42.0, 1.0, -2.5, 0.25, 42.0, 1.0, -2.5, 0.25, 42.0, 1.0, -2.5, 0.25, 42.0,
    ];
    let bytes: Vec<u8> = vals.iter().flat_map(|v| v.to_le_bytes()).collect();
    warp.upload(&typeless_r32, 0, &bytes, SR);

    // Decision check + WARP GPU readback as R32_FLOAT
    let mut f_fmt = DXGI_FORMAT_R32_FLOAT;
    assert!(fits(&typeless_r32, Some(&mut f_fmt), false));
    assert_eq!(f_fmt, DXGI_FORMAT_R32_FLOAT);
    let floats = warp.load_texels(&typeless_r32, srv_2d(f_fmt, IDENTITY), w, h);
    for (i, &want) in vals.iter().enumerate() {
        assert!(
            (floats[i][0] - want).abs() < 1e-6,
            "R32_TYPELESS as R32_FLOAT texel {i}: got {}, want {want}",
            floats[i][0]
        );
    }

    // Decision check + WARP GPU readback as R32_UINT (exact IEEE-754 bit pattern)
    let mut u_fmt = DXGI_FORMAT_R32_UINT;
    assert!(fits(&typeless_r32, Some(&mut u_fmt), false));
    assert_eq!(u_fmt, DXGI_FORMAT_R32_UINT);
    let out = warp.buffer(64, D3D12_HEAP_TYPE_CUSTOM);
    const READ_UINT: &str = r#"
        Texture2D<uint> src : register(t0);
        RWStructuredBuffer<uint> dst : register(u0);
        [RootSignature("DescriptorTable(SRV(t0), UAV(u0))")]
        [numthreads(4, 4, 1)]
        void main(uint3 id : SV_DispatchThreadID) {
            dst[id.y * 4 + id.x] = src.Load(int3(id.xy, 0));
        }
    "#;
    warp.compute(
        READ_UINT,
        &[
            Bound::Shader(&typeless_r32, srv_2d(u_fmt, IDENTITY)),
            Bound::Unordered(&out, uav_structured(16, 4)),
        ],
        [1, 1, 1],
    );
    let mut raw_out = [0u8; 64];
    // SAFETY: CPU-visible CUSTOM write-back buffer after `warp.compute` synced.
    unsafe {
        let mut ptr = std::ptr::null_mut();
        out.Map(0, None, Some(&mut ptr)).expect("map readback");
        std::ptr::copy_nonoverlapping(ptr.cast::<u8>(), raw_out.as_mut_ptr(), raw_out.len());
        out.Unmap(0, None);
    }
    for (i, &want_f) in vals.iter().enumerate() {
        let got_bits = u32::from_le_bytes(raw_out[i * 4..i * 4 + 4].try_into().unwrap());
        assert_eq!(
            got_bits,
            want_f.to_bits(),
            "R32_TYPELESS as R32_UINT texel {i}: got {got_bits:#010x}, want {:#010x}",
            want_f.to_bits()
        );
    }

    // --- 2. Legal relaxed cast on typed RGBA8_UNORM (sRGB decode + UINT bits on WARP) ---
    let rgba8 = warp.texture(
        &tex_desc(
            DXGI_FORMAT_R8G8B8A8_UNORM,
            w.into(),
            h,
            D3D12_RESOURCE_FLAG_NONE,
        ),
        D3D12_RESOURCE_STATE_COMMON,
        None,
    );
    warp.barrier(&rgba8, D3D12_RESOURCE_STATE_COMMON, SR);
    let rgba_bytes: Vec<u8> = [128u8, 64, 192, 255].repeat((w * h) as usize);
    warp.upload(&rgba8, 0, &rgba_bytes, SR);

    let mut srgb_fmt = DXGI_FORMAT_R8G8B8A8_UNORM_SRGB;
    assert!(fits(&rgba8, Some(&mut srgb_fmt), false));
    assert_eq!(srgb_fmt, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB);
    let decoded = warp.load_texels(&rgba8, srv_2d(srgb_fmt, IDENTITY), w, h);
    let want_r = srgb_to_linear(128.0 / 255.0);
    assert!(
        (decoded[0][0] - want_r).abs() < 1e-3,
        "RGBA8_UNORM as SRGB R: got {}, want {want_r}",
        decoded[0][0]
    );

    let mut uint_fmt = DXGI_FORMAT_R8G8B8A8_UINT;
    assert!(fits(&rgba8, Some(&mut uint_fmt), false));
    assert_eq!(uint_fmt, DXGI_FORMAT_R8G8B8A8_UINT);
    const READ_UINT4: &str = r#"
        Texture2D<uint4> src : register(t0);
        RWStructuredBuffer<uint4> dst : register(u0);
        [RootSignature("DescriptorTable(SRV(t0), UAV(u0))")]
        [numthreads(1, 1, 1)]
        void main() {
            dst[0] = src.Load(int3(0, 0, 0));
        }
    "#;
    let out4 = warp.buffer(16, D3D12_HEAP_TYPE_CUSTOM);
    warp.compute(
        READ_UINT4,
        &[
            Bound::Shader(&rgba8, srv_2d(uint_fmt, IDENTITY)),
            Bound::Unordered(&out4, uav_structured(1, 16)),
        ],
        [1, 1, 1],
    );
    let mut raw4 = [0u8; 16];
    // SAFETY: CPU-visible CUSTOM write-back buffer after `warp.compute` synced.
    unsafe {
        let mut ptr = std::ptr::null_mut();
        out4.Map(0, None, Some(&mut ptr)).expect("map readback");
        std::ptr::copy_nonoverlapping(ptr.cast::<u8>(), raw4.as_mut_ptr(), raw4.len());
        out4.Unmap(0, None);
    }
    let got_u4: [u32; 4] = [
        u32::from_le_bytes(raw4[0..4].try_into().unwrap()),
        u32::from_le_bytes(raw4[4..8].try_into().unwrap()),
        u32::from_le_bytes(raw4[8..12].try_into().unwrap()),
        u32::from_le_bytes(raw4[12..16].try_into().unwrap()),
    ];
    assert_eq!(got_u4, [128, 64, 192, 255]);

    // --- 3. Disallowed casts on typed resources, cross-family, and typeless views refused ---
    let refused_cases: [(DXGI_FORMAT, DXGI_FORMAT, &str); 9] = [
        (
            DXGI_FORMAT_R32_FLOAT,
            DXGI_FORMAT_R32_UINT,
            "float->uint on typed",
        ),
        (
            DXGI_FORMAT_R32_UINT,
            DXGI_FORMAT_R32_FLOAT,
            "uint->float on typed",
        ),
        (
            DXGI_FORMAT_R8G8B8A8_UNORM,
            DXGI_FORMAT_R8G8B8A8_SNORM,
            "unorm->snorm on typed",
        ),
        (
            DXGI_FORMAT_R16G16B16A16_FLOAT,
            DXGI_FORMAT_R16G16B16A16_UINT,
            "f16->u16 on typed",
        ),
        (
            DXGI_FORMAT_R8G8B8A8_UNORM,
            DXGI_FORMAT_R32_FLOAT,
            "cross-family typed",
        ),
        (
            DXGI_FORMAT_R32_TYPELESS,
            DXGI_FORMAT_R8G8B8A8_UNORM,
            "cross-family typeless",
        ),
        (
            DXGI_FORMAT_R8G8B8A8_TYPELESS,
            DXGI_FORMAT_R8G8B8A8_TYPELESS,
            "typeless view of typeless",
        ),
        (
            DXGI_FORMAT_R8G8B8A8_UNORM,
            DXGI_FORMAT_R32_TYPELESS,
            "cross-family typeless view of typed",
        ),
        (
            DXGI_FORMAT_R32_TYPELESS,
            DXGI_FORMAT_UNKNOWN,
            "unknown format on typeless",
        ),
    ];
    for (own, view, label) in refused_cases {
        let tex = warp.texture(
            &tex_desc(own, 4, 4, D3D12_RESOURCE_FLAG_NONE),
            D3D12_RESOURCE_STATE_COMMON,
            None,
        );
        let mut fmt = view;
        assert!(
            !fits(&tex, Some(&mut fmt), false),
            "expected fits() refusal for {label} (own={}, view={})",
            own.0,
            view.0
        );
    }

    // SAFETY: live WARP device.
    unsafe {
        assert!(
            warp.device.GetDeviceRemovedReason().is_ok(),
            "WARP device removed after M3E-B E3 format checks"
        );
    }
}

/// (M3E-B B2 / Discovery E5) Linear and sRGB DXGI format pairs including
/// BC1, BC2, BC3, and BC7:
/// - Table check verifies all 7 documented sRGB/linear pairs, family membership,
///   typeless detection, and relaxed cast rules.
/// - Executed WARP GPU readbacks sample synthetic 4x4 BC1, BC2, BC3, and BC7
///   blocks through both linear (`*_UNORM`) and sRGB (`*_UNORM_SRGB`) SRVs and
///   verify numerical sRGB decoding against IEC 61966-2-1.
#[test]
fn m3eb_e5_bc_srgb_and_linear_warp_numerical_decoding() {
    // --- 1. Table-driven DXGI SRGB / family / typeless invariants ---
    let expected_pairs: [(u32, u32); 7] = [
        (29, 28), // RGBA8
        (72, 71), // BC1
        (75, 74), // BC2
        (78, 77), // BC3
        (91, 87), // BGRA8
        (93, 88), // BGRX8
        (99, 98), // BC7
    ];
    assert_eq!(SRGB, expected_pairs);
    for (srgb, linear) in expected_pairs {
        assert_eq!(srgb_linear(srgb), Some(linear), "srgb_linear({srgb})");
        assert_eq!(srgb_linear(linear), None, "srgb_linear({linear})");
        assert_eq!(
            family(srgb),
            family(linear),
            "family({srgb}) vs family({linear})"
        );
        assert!(
            is_typeless(family(srgb)),
            "family head of {srgb} must be typeless"
        );
        assert!(!is_typeless(srgb) && !is_typeless(linear));
        assert!(cast_allowed(srgb, linear) && cast_allowed(linear, srgb));
    }

    let Some(mut warp) = Warp::new() else {
        return;
    };

    // --- 2. Executed WARP GPU numerical BC1/BC2/BC3/BC7 linear vs sRGB sampling ---
    // BC1 colour block: c0 = RGB565(16, 32, 16) = 0x8410 (> c1 = 0x0000), all indices 0.
    // Decodes to R = 16/31 (~0.5161), G = 32/63 (~0.5079), B = 16/31 (~0.5161).
    let bc1_block: [u8; 8] = [0x10, 0x84, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00];
    let mut bc2_block = [0xFFu8; 16];
    bc2_block[8..16].copy_from_slice(&bc1_block);
    let mut bc3_block = [0u8; 16];
    bc3_block[0] = 0xFF;
    bc3_block[1] = 0xFF;
    bc3_block[8..16].copy_from_slice(&bc1_block);
    // BC7 Mode 6 solid mid-gray: (64 << 1) | 0 = 128 => 128/255 (~0.5020).
    let bc7_block = bc7_mode6_solid(64, 64, 64, 127, 0);

    let bc_cases: [(&str, DXGI_FORMAT, DXGI_FORMAT, DXGI_FORMAT, &[u8], f32); 4] = [
        (
            "BC1",
            DXGI_FORMAT_BC1_TYPELESS,
            DXGI_FORMAT_BC1_UNORM,
            DXGI_FORMAT_BC1_UNORM_SRGB,
            &bc1_block,
            16.0 / 31.0,
        ),
        (
            "BC2",
            DXGI_FORMAT_BC2_TYPELESS,
            DXGI_FORMAT_BC2_UNORM,
            DXGI_FORMAT_BC2_UNORM_SRGB,
            &bc2_block,
            16.0 / 31.0,
        ),
        (
            "BC3",
            DXGI_FORMAT_BC3_TYPELESS,
            DXGI_FORMAT_BC3_UNORM,
            DXGI_FORMAT_BC3_UNORM_SRGB,
            &bc3_block,
            16.0 / 31.0,
        ),
        (
            "BC7",
            DXGI_FORMAT_BC7_TYPELESS,
            DXGI_FORMAT_BC7_UNORM,
            DXGI_FORMAT_BC7_UNORM_SRGB,
            &bc7_block,
            128.0 / 255.0,
        ),
    ];

    for (name, typeless_fmt, linear_fmt, srgb_fmt, block, want_linear) in bc_cases {
        let tex = warp.texture(
            &tex_desc(typeless_fmt, 4, 4, D3D12_RESOURCE_FLAG_NONE),
            D3D12_RESOURCE_STATE_COMMON,
            None,
        );
        warp.barrier(&tex, D3D12_RESOURCE_STATE_COMMON, SR);
        warp.upload(&tex, 0, block, SR);

        let mut lin = linear_fmt;
        assert!(
            fits(&tex, Some(&mut lin), false),
            "{name} typeless -> linear must fit"
        );
        let mut srg = srgb_fmt;
        assert!(
            fits(&tex, Some(&mut srg), false),
            "{name} typeless -> sRGB must fit"
        );

        let lin_px = warp.load_texels(&tex, srv_2d(lin, IDENTITY), 4, 4);
        let srg_px = warp.load_texels(&tex, srv_2d(srg, IDENTITY), 4, 4);
        let got_lin = lin_px[0][0];
        let got_srg = srg_px[0][0];
        let want_srg = srgb_to_linear(want_linear);

        assert!(
            (got_lin - want_linear).abs() < 1e-2,
            "{name} linear R: got {got_lin:.4}, want {want_linear:.4}"
        );
        assert!(
            (got_srg - want_srg).abs() < 1e-2,
            "{name} sRGB R: got {got_srg:.4}, want {want_srg:.4}"
        );
        assert!(
            got_lin - got_srg > 0.20,
            "{name} sRGB decode did not diverge from linear (lin={got_lin:.4}, srgb={got_srg:.4})"
        );

        // Relaxed sRGB<->linear cast on typed BC textures must also be accepted by `fits`.
        if warp.require_typed_casting() {
            let typed_lin = warp.texture(
                &tex_desc(linear_fmt, 4, 4, D3D12_RESOURCE_FLAG_NONE),
                D3D12_RESOURCE_STATE_COMMON,
                None,
            );
            let mut cast_to_srgb = srgb_fmt;
            assert!(fits(&typed_lin, Some(&mut cast_to_srgb), false));
            assert_eq!(cast_to_srgb, srgb_fmt);
        }
    }

    // SAFETY: live WARP device.
    unsafe {
        assert!(warp.device.GetDeviceRemovedReason().is_ok());
    }
}

/// (M3E-B B3 / TD-M3EA-6) `views::rebase_srv` preserves invalid `MipLevels == 0`
/// on `base > 0` held copies so `views::srv` refuses it as `Refusal::Mips`
/// rather than promoting it to `1`.
#[test]
fn m3eb_td_m3ea_6_rebase_srv_preserves_zero_mips_and_refuses() {
    let shape = Shape {
        dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        levels: 4,
        array: 2,
        samples: 1,
        planes: 1,
        typeless: false,
    };

    // 2D SRV with invalid MipLevels == 0
    let mut d2d = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
        Shader4ComponentMapping: IDENTITY,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_SRV {
                MostDetailedMip: 0,
                MipLevels: 0,
                PlaneSlice: 0,
                ResourceMinLODClamp: 0.0,
            },
        },
    };
    views::rebase_srv(&mut d2d, 2);
    // SAFETY: union arm matches ViewDimension.
    assert_eq!(unsafe { d2d.Anonymous.Texture2D.MipLevels }, 0);
    assert_eq!(views::srv(&mut d2d, &shape), Err(Refusal::Mips));

    // 2DArray SRV with invalid MipLevels == 0
    let mut d2da = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2DARRAY,
        Shader4ComponentMapping: IDENTITY,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2DArray: D3D12_TEX2D_ARRAY_SRV {
                MostDetailedMip: 1,
                MipLevels: 0,
                FirstArraySlice: 0,
                ArraySize: 1,
                PlaneSlice: 0,
                ResourceMinLODClamp: 0.0,
            },
        },
    };
    views::rebase_srv(&mut d2da, 2);
    // SAFETY: union arm matches ViewDimension.
    assert_eq!(unsafe { d2da.Anonymous.Texture2DArray.MipLevels }, 0);
    assert_eq!(views::srv(&mut d2da, &shape), Err(Refusal::Mips));

    // Valid MipLevels == 4 with base == 2 still rebases to 2 and succeeds.
    let mut valid = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
        Shader4ComponentMapping: IDENTITY,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_SRV {
                MostDetailedMip: 0,
                MipLevels: 4,
                PlaneSlice: 0,
                ResourceMinLODClamp: 3.0,
            },
        },
    };
    views::rebase_srv(&mut valid, 2);
    // SAFETY: union arm matches ViewDimension.
    let t = unsafe { valid.Anonymous.Texture2D };
    assert_eq!((t.MostDetailedMip, t.MipLevels), (0, 2));
    assert_eq!(views::srv(&mut valid, &shape), Ok(()));
}

/// (M3E-B B3 / TD-M3EA-7 & TD-M3EA-8)
/// - `views::rtv`, `views::dsv`, `Host::rtv`, and `Host::dsv` reject
///   `Some(desc)` with `Format == DXGI_FORMAT_UNKNOWN` on typeless resources
///   and reject explicit typeless view formats (`Refusal::Typeless`).
/// - `Host::null_rtv` sanitizes unknown, typeless, depth/stencil, and BC
///   formats to `RGBA8_UNORM` while preserving valid typed colour formats,
///   keeping the WARP device healthy.
#[test]
fn m3eb_td_m3ea_7_and_8_typeless_rtv_dsv_refused_and_null_rtv_safe() {
    // --- 1. Decision-layer checks in views::rtv and views::dsv ---
    let typeless_shape = Shape {
        dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        levels: 1,
        array: 1,
        samples: 1,
        planes: 1,
        typeless: true,
    };
    let typed_shape = Shape {
        typeless: false,
        ..typeless_shape
    };

    let mut rtv_unknown = D3D12_RENDER_TARGET_VIEW_DESC {
        Format: DXGI_FORMAT_UNKNOWN,
        ViewDimension: D3D12_RTV_DIMENSION_TEXTURE2D,
        ..Default::default()
    };
    assert_eq!(
        views::rtv(&mut rtv_unknown, &typeless_shape),
        Err(Refusal::Typeless)
    );
    assert_eq!(views::rtv(&mut rtv_unknown, &typed_shape), Ok(()));

    let mut rtv_typeless = D3D12_RENDER_TARGET_VIEW_DESC {
        Format: DXGI_FORMAT_R8G8B8A8_TYPELESS,
        ViewDimension: D3D12_RTV_DIMENSION_TEXTURE2D,
        ..Default::default()
    };
    assert_eq!(
        views::rtv(&mut rtv_typeless, &typeless_shape),
        Err(Refusal::Typeless)
    );
    assert_eq!(
        views::rtv(&mut rtv_typeless, &typed_shape),
        Err(Refusal::Typeless)
    );

    let mut dsv_unknown = D3D12_DEPTH_STENCIL_VIEW_DESC {
        Format: DXGI_FORMAT_UNKNOWN,
        ViewDimension: D3D12_DSV_DIMENSION_TEXTURE2D,
        ..Default::default()
    };
    assert_eq!(
        views::dsv(&mut dsv_unknown, &typeless_shape),
        Err(Refusal::Typeless)
    );
    assert_eq!(views::dsv(&mut dsv_unknown, &typed_shape), Ok(()));

    let mut dsv_typeless = D3D12_DEPTH_STENCIL_VIEW_DESC {
        Format: DXGI_FORMAT_R32_TYPELESS,
        ViewDimension: D3D12_DSV_DIMENSION_TEXTURE2D,
        ..Default::default()
    };
    assert_eq!(
        views::dsv(&mut dsv_typeless, &typeless_shape),
        Err(Refusal::Typeless)
    );
    assert_eq!(
        views::dsv(&mut dsv_typeless, &typed_shape),
        Err(Refusal::Typeless)
    );

    // --- 2. Production Host::rtv, Host::dsv, and Host::null_rtv on live WARP ---
    let Some(host) = crate::host::host() else {
        eprintln!("VICTORY_UNAVAILABLE: WARP Host device required");
        return;
    };
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..Default::default()
    };
    let make_tex = |fmt, flags, state| -> ID3D12Resource {
        let mut res: Option<ID3D12Resource> = None;
        // SAFETY: valid D3D12 committed texture desc on live WARP host device.
        unsafe {
            host.device
                .CreateCommittedResource(
                    &heap,
                    D3D12_HEAP_FLAG_NONE,
                    &tex_desc(fmt, 4, 4, flags),
                    state,
                    None,
                    &mut res,
                )
                .expect("create WARP typeless texture");
        }
        res.unwrap()
    };

    let rt_tex = make_tex(
        DXGI_FORMAT_R8G8B8A8_TYPELESS,
        D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
        D3D12_RESOURCE_STATE_RENDER_TARGET,
    );
    let ds_tex = make_tex(
        DXGI_FORMAT_R32_TYPELESS,
        D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL,
        D3D12_RESOURCE_STATE_DEPTH_WRITE,
    );

    let before = views::REFUSED[Refusal::Typeless as usize].load(Relaxed);
    assert!(host.rtv(Some(&rt_tex), Some(&rtv_unknown)).is_none());
    assert!(host.rtv(Some(&rt_tex), Some(&rtv_typeless)).is_none());
    assert!(host.dsv(&ds_tex, Some(&dsv_unknown)).is_none());
    assert!(host.dsv(&ds_tex, Some(&dsv_typeless)).is_none());
    let after = views::REFUSED[Refusal::Typeless as usize].load(Relaxed);
    assert_eq!(
        after - before,
        4,
        "all 4 typeless RTV/DSV cases must increment REFUSED[Typeless]"
    );

    // Valid typed RTV and DSV of those typeless textures must succeed.
    let valid_rtv = D3D12_RENDER_TARGET_VIEW_DESC {
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        ViewDimension: D3D12_RTV_DIMENSION_TEXTURE2D,
        ..Default::default()
    };
    let valid_dsv = D3D12_DEPTH_STENCIL_VIEW_DESC {
        Format: DXGI_FORMAT_D32_FLOAT,
        ViewDimension: D3D12_DSV_DIMENSION_TEXTURE2D,
        ..Default::default()
    };
    assert!(host.rtv(Some(&rt_tex), Some(&valid_rtv)).is_some());
    assert!(host.dsv(&ds_tex, Some(&valid_dsv)).is_some());

    // TD-M3EA-8: Host::null_rtv must never pass typeless/depth/BC/unknown formats to D3D12.
    for fmt in [
        DXGI_FORMAT_UNKNOWN,
        DXGI_FORMAT_R8G8B8A8_TYPELESS,
        DXGI_FORMAT_R32_TYPELESS,
        DXGI_FORMAT_D32_FLOAT,
        DXGI_FORMAT_BC1_UNORM,
        DXGI_FORMAT_R16G16B16A16_FLOAT,
        DXGI_FORMAT_R11G11B10_FLOAT,
    ] {
        let handle = host.null_rtv(fmt);
        assert_ne!(handle.ptr, 0);
    }

    // SAFETY: live WARP host device.
    unsafe {
        assert!(
            host.device.GetDeviceRemovedReason().is_ok(),
            "WARP host device removed after TD-M3EA-7/8 checks"
        );
    }
}

/// (M3E-B B3 / TD-M3EA-9)
/// - `null_kind` preserves typed float/sint/unorm/R11G11B10F formats on null
///   UAVs (mapping sRGB to its linear twin) and falls back to `R32_UINT` only
///   for unknown/typeless/BC/BGRX formats.
/// - `View::Unordered(res, 0, None)` resolves dimension and typed format from
///   `resource::whole_view_words` instead of silently falling back to 2D `R32_UINT`.
/// - Every generated null UAV descriptor is accepted by WARP `CreateUnorderedAccessView`.
#[test]
fn m3eb_td_m3ea_9_null_uav_preserves_format_and_whole_texture_dimension() {
    // --- 1. Explicit description format preservation ---
    let cases: [(u32, u32, DXGI_FORMAT, D3D12_UAV_DIMENSION); 8] = [
        (41, 4, DXGI_FORMAT_R32_FLOAT, D3D12_UAV_DIMENSION_TEXTURE2D),
        (
            10,
            8,
            DXGI_FORMAT_R16G16B16A16_FLOAT,
            D3D12_UAV_DIMENSION_TEXTURE3D,
        ),
        (
            43,
            5,
            DXGI_FORMAT_R32_SINT,
            D3D12_UAV_DIMENSION_TEXTURE2DARRAY,
        ),
        (
            28,
            2,
            DXGI_FORMAT_R8G8B8A8_UNORM,
            D3D12_UAV_DIMENSION_TEXTURE1D,
        ),
        (
            29,
            4,
            DXGI_FORMAT_R8G8B8A8_UNORM,
            D3D12_UAV_DIMENSION_TEXTURE2D,
        ), // sRGB -> linear
        (
            26,
            4,
            DXGI_FORMAT_R11G11B10_FLOAT,
            D3D12_UAV_DIMENSION_TEXTURE2D,
        ),
        (27, 4, DXGI_FORMAT_R32_UINT, D3D12_UAV_DIMENSION_TEXTURE2D), // typeless -> R32_UINT
        (71, 4, DXGI_FORMAT_R32_UINT, D3D12_UAV_DIMENSION_TEXTURE2D), // BC1 -> R32_UINT
    ];

    let mut generated = Vec::new();
    for (fmt, dim, want_fmt, want_dim) in cases {
        let mut words = [0u32; 10];
        words[0] = fmt;
        words[1] = dim;
        match null_kind(&View::Unordered(0, 0, Some(words))) {
            NullKind::Unordered(desc) => {
                assert_eq!(desc.Format, want_fmt, "fmt={fmt} dim={dim}");
                assert_eq!(desc.ViewDimension, want_dim, "fmt={fmt} dim={dim}");
                generated.push(desc);
            }
            _ => panic!("expected NullKind::Unordered for fmt={fmt} dim={dim}"),
        }
    }

    // --- 2. View::Unordered(res, 0, None) resolves whole_view_words ---
    let tex3d = crate::resource::test_committed_texture(4, 4, 10); // TEXTURE_3D, depth 4, R16G16B16A16_FLOAT
    let tex2da = crate::resource::test_committed_texture(3, 3, 41); // TEXTURE_2D, array 3, R32_FLOAT

    match null_kind(&View::Unordered(tex3d as usize, 0, None)) {
        NullKind::Unordered(desc) => {
            assert_eq!(desc.ViewDimension, D3D12_UAV_DIMENSION_TEXTURE3D);
            assert_eq!(desc.Format, DXGI_FORMAT_R16G16B16A16_FLOAT);
            generated.push(desc);
        }
        _ => panic!("expected 3D float NullKind::Unordered"),
    }
    match null_kind(&View::Unordered(tex2da as usize, 0, None)) {
        NullKind::Unordered(desc) => {
            assert_eq!(desc.ViewDimension, D3D12_UAV_DIMENSION_TEXTURE2DARRAY);
            assert_eq!(desc.Format, DXGI_FORMAT_R32_FLOAT);
            generated.push(desc);
        }
        _ => panic!("expected 2DArray float NullKind::Unordered"),
    }

    // Release guest COM objects cleanly.
    crate::object::release(tex3d);
    crate::object::release(tex2da);

    // --- 3. Verify WARP accepts every generated null UAV descriptor ---
    let Some(warp) = Warp::new() else {
        return;
    };
    // SAFETY: plain CPU-only descriptor heap on live WARP device.
    unsafe {
        let heap: ID3D12DescriptorHeap = warp
            .device
            .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                NumDescriptors: generated.len() as u32,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
                NodeMask: 0,
            })
            .expect("create null UAV test heap");
        let inc = warp
            .device
            .GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
            as usize;
        let base = heap.GetCPUDescriptorHandleForHeapStart();
        for (i, desc) in generated.iter().enumerate() {
            let at = D3D12_CPU_DESCRIPTOR_HANDLE {
                ptr: base.ptr + i * inc,
            };
            warp.device.CreateUnorderedAccessView(
                None::<&ID3D12Resource>,
                None::<&ID3D12Resource>,
                Some(desc),
                at,
            );
        }
        assert!(
            warp.device.GetDeviceRemovedReason().is_ok(),
            "WARP device removed after creating typed null UAVs"
        );
    }
}

/// (M3E-B-R R1 & R2)
/// - R1: Same-family typeless view requests over a typed resource normalize to
///   the resource's concrete typed format (`*format = d.Format`), produce exact
///   numerical readbacks on WARP, and never create a native typeless descriptor.
///   Cross-family typeless views, typeless views of typeless resources, and
///   disallowed typed casts remain refused.
/// - R2: Format refusals in `make_twinned` (`HostHeap::make_at`) for both SRVs
///   and UAVs increment `views::REFUSED[Refusal::Format]`; normalized valid
///   views succeed without incrementing the refusal counter.
#[test]
fn m3eb_r1_typed_resource_typeless_view_normalization_and_r2_format_refusal_accounting() {
    let Some(mut warp) = Warp::new() else {
        return;
    };
    let (w, h) = (4u32, 4u32);

    // --- R1: Same-family typeless view over typed RGBA8_UNORM ---
    let rgba = warp.texture(
        &tex_desc(
            DXGI_FORMAT_R8G8B8A8_UNORM,
            w.into(),
            h,
            D3D12_RESOURCE_FLAG_NONE,
        ),
        D3D12_RESOURCE_STATE_COMMON,
        None,
    );
    warp.barrier(&rgba, D3D12_RESOURCE_STATE_COMMON, SR);
    let rgba_bytes: Vec<u8> = [64u8, 128, 192, 255].repeat((w * h) as usize);
    warp.upload(&rgba, 0, &rgba_bytes, SR);

    let mut norm_rgba = DXGI_FORMAT_R8G8B8A8_TYPELESS;
    assert!(fits(&rgba, Some(&mut norm_rgba), false));
    assert_eq!(norm_rgba, DXGI_FORMAT_R8G8B8A8_UNORM);
    let px = warp.load_texels(&rgba, srv_2d(norm_rgba, IDENTITY), w, h);
    for (ch, want) in [64.0 / 255.0, 128.0 / 255.0, 192.0 / 255.0, 1.0]
        .into_iter()
        .enumerate()
    {
        assert!(
            (px[0][ch] - want).abs() < 1e-3,
            "RGBA8_UNORM normalized from R8G8B8A8_TYPELESS ch {ch}: got {}, want {want}",
            px[0][ch]
        );
    }

    // --- R1: Same-family typeless view over typed R32_FLOAT ---
    let r32f = warp.texture(
        &tex_desc(DXGI_FORMAT_R32_FLOAT, w.into(), h, D3D12_RESOURCE_FLAG_NONE),
        D3D12_RESOURCE_STATE_COMMON,
        None,
    );
    warp.barrier(&r32f, D3D12_RESOURCE_STATE_COMMON, SR);
    let fvals: [f32; 16] = [
        1.5, -3.25, 0.5, 7.0, 1.5, -3.25, 0.5, 7.0, 1.5, -3.25, 0.5, 7.0, 1.5, -3.25, 0.5, 7.0,
    ];
    let fbytes: Vec<u8> = fvals.iter().flat_map(|v| v.to_le_bytes()).collect();
    warp.upload(&r32f, 0, &fbytes, SR);

    let mut norm_r32 = DXGI_FORMAT_R32_TYPELESS;
    assert!(fits(&r32f, Some(&mut norm_r32), false));
    assert_eq!(norm_r32, DXGI_FORMAT_R32_FLOAT);
    let fpx = warp.load_texels(&r32f, srv_2d(norm_r32, IDENTITY), w, h);
    for (i, &want) in fvals.iter().enumerate() {
        assert!(
            (fpx[i][0] - want).abs() < 1e-6,
            "R32_FLOAT normalized from R32_TYPELESS texel {i}: got {}, want {want}",
            fpx[i][0]
        );
    }

    // --- R1: Unsupported combinations remain refused ---
    let mut cross_typeless = DXGI_FORMAT_R32_TYPELESS;
    assert!(!fits(&rgba, Some(&mut cross_typeless), false));
    let mut disallowed_cast = DXGI_FORMAT_R32_UINT;
    assert!(!fits(&r32f, Some(&mut disallowed_cast), false));
    let typeless_tex = warp.texture(
        &tex_desc(
            DXGI_FORMAT_R8G8B8A8_TYPELESS,
            w.into(),
            h,
            D3D12_RESOURCE_FLAG_NONE,
        ),
        D3D12_RESOURCE_STATE_COMMON,
        None,
    );
    let mut both_typeless = DXGI_FORMAT_R8G8B8A8_TYPELESS;
    assert!(!fits(&typeless_tex, Some(&mut both_typeless), false));

    // --- R2: Production-path format refusal accounting via HostHeap::make_at ---
    let Some(host) = crate::host::host() else {
        eprintln!("VICTORY_UNAVAILABLE: WARP Host device required");
        return;
    };
    let heap_obj = crate::descriptor::test_shader_visible_heap(false, 64);
    let host_heap = crate::descriptor::heap(heap_obj)
        .host()
        .expect("WARP host view heap");
    let slot = host_heap.dynamic(1).expect("dynamic descriptor slot");

    // Committed guest 2D texture in typed R32_FLOAT (41) with ALLOW_UNORDERED_ACCESS.
    let guest_tex = crate::resource::test_committed_texture(3, 1, 41);

    let mut disallowed_srv = [0u32; 10];
    disallowed_srv[0] = 42; // R32_UINT (disallowed cast from R32_FLOAT)
    disallowed_srv[1] = 4; // TEXTURE2D
    disallowed_srv[2] = IDENTITY;
    disallowed_srv[5] = 1; // MipLevels

    let mut disallowed_uav = [0u32; 10];
    disallowed_uav[0] = 42; // R32_UINT (disallowed cast from R32_FLOAT)
    disallowed_uav[1] = 4; // TEXTURE2D

    let mut normalized_srv = [0u32; 10];
    normalized_srv[0] = 39; // R32_TYPELESS (same-family typeless on typed R32_FLOAT -> normalized)
    normalized_srv[1] = 4; // TEXTURE2D
    normalized_srv[2] = IDENTITY;
    normalized_srv[5] = 1; // MipLevels

    let before = views::REFUSED[Refusal::Format as usize].load(Relaxed);

    host_heap.make_at(
        slot,
        &View::Shader(guest_tex as usize, Some(disallowed_srv)),
    );
    assert_eq!(
        views::REFUSED[Refusal::Format as usize].load(Relaxed) - before,
        1,
        "SRV format refusal must increment REFUSED[Refusal::Format]"
    );

    host_heap.make_at(
        slot,
        &View::Unordered(guest_tex as usize, 0, Some(disallowed_uav)),
    );
    assert_eq!(
        views::REFUSED[Refusal::Format as usize].load(Relaxed) - before,
        2,
        "UAV format refusal must increment REFUSED[Refusal::Format]"
    );

    host_heap.make_at(
        slot,
        &View::Shader(guest_tex as usize, Some(normalized_srv)),
    );
    assert_eq!(
        views::REFUSED[Refusal::Format as usize].load(Relaxed) - before,
        2,
        "successful R1 normalization must not increment REFUSED[Refusal::Format]"
    );

    host_heap.release(slot, 1);
    crate::object::release(guest_tex);
    crate::object::release(heap_obj);

    // SAFETY: live WARP devices.
    unsafe {
        assert!(warp.device.GetDeviceRemovedReason().is_ok());
        assert!(host.device.GetDeviceRemovedReason().is_ok());
    }
}

/// (M3E-B) Synthetic format-validation and descriptor-creation microbenchmark.
/// Run with `--release -- --ignored --nocapture m3eb_perf_`.
#[test]
#[ignore]
fn m3eb_perf_format_validation_and_descriptor_creation_benchmark() {
    let Some(warp) = Warp::new() else {
        return;
    };
    let tex_typed = warp.texture(
        &tex_desc(DXGI_FORMAT_R8G8B8A8_UNORM, 64, 64, D3D12_RESOURCE_FLAG_NONE),
        D3D12_RESOURCE_STATE_COMMON,
        None,
    );
    let tex_typeless = warp.texture(
        &tex_desc(DXGI_FORMAT_R32_TYPELESS, 64, 64, D3D12_RESOURCE_FLAG_NONE),
        D3D12_RESOURCE_STATE_COMMON,
        None,
    );
    let tex_bc1 = warp.texture(
        &tex_desc(DXGI_FORMAT_BC1_TYPELESS, 64, 64, D3D12_RESOURCE_FLAG_NONE),
        D3D12_RESOURCE_STATE_COMMON,
        None,
    );

    // SAFETY: plain CPU-only descriptor heap for SRV creation benchmark.
    let heap: ID3D12DescriptorHeap = unsafe {
        warp.device
            .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                NumDescriptors: 64,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
                NodeMask: 0,
            })
            .expect("create bench heap")
    };
    let base = unsafe { heap.GetCPUDescriptorHandleForHeapStart() };

    const WARMUP: usize = 500;
    const SAMPLES: usize = 5_000;
    const BATCH: usize = 64;

    let run_fits_batch = || {
        let mut accepted = 0usize;
        for _ in 0..BATCH {
            let mut f1 = DXGI_FORMAT_R8G8B8A8_UNORM_SRGB;
            accepted += usize::from(fits(&tex_typed, Some(&mut f1), false));
            let mut f2 = DXGI_FORMAT_R32_FLOAT;
            accepted += usize::from(fits(&tex_typeless, Some(&mut f2), false));
            let mut f3 = DXGI_FORMAT_BC1_UNORM_SRGB;
            accepted += usize::from(fits(&tex_bc1, Some(&mut f3), false));
            let mut f4 = DXGI_FORMAT_R8G8B8A8_SNORM;
            accepted += usize::from(fits(&tex_typed, Some(&mut f4), false));
        }
        std::hint::black_box(accepted);
    };

    for _ in 0..WARMUP {
        run_fits_batch();
    }
    let mut fits_ns = Vec::with_capacity(SAMPLES);
    for _ in 0..SAMPLES {
        let t0 = std::time::Instant::now();
        run_fits_batch();
        fits_ns.push(t0.elapsed().as_nanos() as u64);
    }
    fits_ns.sort_unstable();
    let fits_med = fits_ns[SAMPLES / 2] as f64 / (BATCH * 4) as f64;
    let fits_p95 = fits_ns[(SAMPLES * 95) / 100] as f64 / (BATCH * 4) as f64;

    let srv_desc = srv_2d(DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, IDENTITY);
    let run_create_batch = || {
        for _ in 0..BATCH {
            let mut d = srv_desc;
            if fits(&tex_typed, Some(&mut d.Format), false) {
                // SAFETY: valid heap slot and live texture.
                unsafe {
                    warp.device
                        .CreateShaderResourceView(&tex_typed, Some(&d), base);
                }
            }
        }
    };
    for _ in 0..WARMUP {
        run_create_batch();
    }
    let mut create_ns = Vec::with_capacity(SAMPLES);
    for _ in 0..SAMPLES {
        let t0 = std::time::Instant::now();
        run_create_batch();
        create_ns.push(t0.elapsed().as_nanos() as u64);
    }
    create_ns.sort_unstable();
    let create_med = create_ns[SAMPLES / 2] as f64 / BATCH as f64;
    let create_p95 = create_ns[(SAMPLES * 95) / 100] as f64 / BATCH as f64;

    eprintln!(
        "M3E-B BENCH: fits() median={fits_med:.1} ns/call p95={fits_p95:.1} ns/call | fits+CreateSRV median={create_med:.1} ns/call p95={create_p95:.1} ns/call"
    );
}
