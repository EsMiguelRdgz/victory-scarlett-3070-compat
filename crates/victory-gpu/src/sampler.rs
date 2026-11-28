//! Samplers as the host describes them, from the console's sampler
//! description (`CreateSamplerX`), which names the hardware's sampler
//! fields. (Immediate samplers in shader code come decoded with the
//! translation.)

use windows::Win32::Graphics::Direct3D12::*;

/// The fields both forms share.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Fields {
    /// Point 0, bilinear 1, anisotropic point 2, anisotropic bilinear 3.
    mag: u32,
    min: u32,
    /// None 0, point 1, linear 2.
    mip: u32,
    /// Plain 0, minimum 1, maximum 2.
    mode: u32,
    /// Host address modes.
    address: [u32; 3],
    anisotropy: u32,
    /// Host comparison function.
    compare: u32,
    min_lod: f32,
    max_lod: f32,
    bias: f32,
    border: [f32; 4],
}

impl Fields {
    fn host(&self) -> D3D12_SAMPLER_DESC {
        self.host_with(aniso_point_mip())
    }

    fn host_with(&self, aniso_point_mip: bool) -> D3D12_SAMPLER_DESC {
        let linear = |f: u32| u32::from(f == 1 || f == 3);
        let aniso = self.mag >= 2 || self.min >= 2;
        // The console compares when the instruction says so, with the
        // sampler's function; the host needs a comparison sampler for that.
        // A sampler given a real test (less ... greater-or-equal) is one;
        // never, always and none are plain samplers.
        const LESS: u32 = 2;
        const GREATER_EQUAL: u32 = 7;
        let compares = (LESS..=GREATER_EQUAL).contains(&self.compare);
        let reduction = match self.mode {
            1 => 2,
            2 => 3,
            _ => u32::from(compares),
        };
        // (M3E-C D2) Anisotropic filtering takes the description's mip
        // filter: point (or none) mips use the anisotropic point-mip filter
        // where the host has it (`D3D12_OPTIONS19`), as static samplers do;
        // without it, the anisotropic linear-mip filter stands in (before:
        // always linear mips).
        let filter = if aniso {
            if self.mip != 2 && aniso_point_mip { 0x54 } else { 0x55 }
        } else {
            linear(self.min) << 4 | linear(self.mag) << 2 | u32::from(self.mip == 2)
        };
        let min_lod = finite_lod(self.min_lod, 0.0);
        // Without a mip filter the console clamps sampling to `min_lod`.
        let max_lod = if self.mip == 0 {
            min_lod
        } else {
            finite_lod(self.max_lod, min_lod).max(min_lod)
        };
        D3D12_SAMPLER_DESC {
            Filter: D3D12_FILTER((reduction << 7 | filter) as i32),
            AddressU: address_mode(self.address[0]),
            AddressV: address_mode(self.address[1]),
            AddressW: address_mode(self.address[2]),
            MipLODBias: if self.bias.is_nan() {
                0.0
            } else {
                self.bias
                    .clamp(D3D12_MIP_LOD_BIAS_MIN, D3D12_MIP_LOD_BIAS_MAX)
            },
            MaxAnisotropy: if aniso {
                self.anisotropy.clamp(1, 16)
            } else {
                1
            },
            ComparisonFunc: if reduction == 1 {
                D3D12_COMPARISON_FUNC(self.compare as i32)
            } else {
                D3D12_COMPARISON_FUNC_NEVER
            },
            BorderColor: self.border,
            MinLOD: min_lod,
            MaxLOD: max_lod,
        }
    }
}

/// (M3E-C) Why a field of a D3D12 sampler description was normalized.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fix {
    /// Not a documented `D3D12_FILTER` encoding: made `MIN_MAG_MIP_POINT`
    /// (with the description's reduction where that is valid), or the
    /// optional anisotropic point-mip filter on a device without it, made
    /// anisotropic linear-mip.
    Filter = 0,
    /// `MaxAnisotropy` of an anisotropic filter outside 1..=16, clamped.
    Anisotropy = 1,
    /// An address mode outside `WRAP..=MIRROR_ONCE`, made `CLAMP`.
    Address = 2,
    /// `MipLODBias` NaN (0) or outside -16..=15.99 (clamped).
    Bias = 3,
    /// `MinLOD`/`MaxLOD` NaN or infinite, or `MaxLOD < MinLOD`.
    Lod = 4,
}

/// Fields of D3D12 sampler descriptions normalized since the start, by [`Fix`].
pub(crate) static NORMALIZED: [std::sync::atomic::AtomicU64; 5] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 5];

fn fixed(fix: Fix) {
    NORMALIZED[fix as usize].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    static LOGGED: [std::sync::Once; 5] = [const { std::sync::Once::new() }; 5];
    LOGGED[fix as usize].call_once(|| {
        tracing::warn!(?fix, "a sampler description outside the documented D3D12 ranges was normalized (counted)")
    });
}

/// (M3E-C D2) Whether the host has the anisotropic filter with point mip
/// filtering (`D3D12_FEATURE_DATA_D3D12_OPTIONS19::AnisoFilterWithPointMipSupported`),
/// asked once.
pub(crate) fn aniso_point_mip() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let Some(host) = crate::host::host() else { return false };
        let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS19::default();
        // SAFETY: the query writes the structure of the given size; an older
        // runtime that does not know OPTIONS19 means no support.
        unsafe {
            host.device.CheckFeatureSupport(
                D3D12_FEATURE_D3D12_OPTIONS19,
                (&raw mut options).cast(),
                size_of_val(&options) as u32,
            )
        }
        .is_ok()
            && options.AnisoFilterWithPointMipSupported.as_bool()
    })
}

/// (M3E-C D1) Brings a D3D12 sampler description into the documented D3D12
/// ranges before `CreateSampler`, counting each field it changes ([`Fix`]).
/// On WARP each of these, left as it was, removes the device
/// (`DXGI_ERROR_INVALID_CALL`): an undocumented filter encoding, an address
/// mode outside 1..=5, `MaxAnisotropy` 17, `MipLODBias` 40, a NaN `MinLOD`.
/// `MaxAnisotropy` of 0 and `MaxLOD < MinLOD` are outside the documented
/// ranges as well (WARP accepts them) and are normalized the same way.
/// `ComparisonFunc` and `BorderColor` are passed as they are.
pub(crate) fn normalize(d: &mut D3D12_SAMPLER_DESC, aniso_point_mip: bool) {
    let f = d.Filter.0 as u32;
    let reduction = f >> 7;
    let body = f & 0x7f;
    let basic = body & !0x15 == 0;
    let aniso = body == 0x55 || body == 0x54;
    if f >> 9 != 0 || !(basic || aniso) {
        fixed(Fix::Filter);
        d.Filter = D3D12_FILTER(((reduction & 3) << 7) as i32);
    } else if body == 0x54 && !aniso_point_mip {
        fixed(Fix::Filter);
        d.Filter = D3D12_FILTER((f | 1) as i32);
    }
    let aniso = matches!(d.Filter.0 as u32 & 0x7f, 0x54 | 0x55);
    if aniso && !(1..=16).contains(&d.MaxAnisotropy) {
        fixed(Fix::Anisotropy);
        d.MaxAnisotropy = d.MaxAnisotropy.clamp(1, 16);
    }
    for a in [&mut d.AddressU, &mut d.AddressV, &mut d.AddressW] {
        if !(1..=5).contains(&a.0) {
            fixed(Fix::Address);
            *a = D3D12_TEXTURE_ADDRESS_MODE_CLAMP;
        }
    }
    let bias = if d.MipLODBias.is_nan() {
        0.0
    } else {
        d.MipLODBias.clamp(D3D12_MIP_LOD_BIAS_MIN, D3D12_MIP_LOD_BIAS_MAX)
    };
    if bias.to_bits() != d.MipLODBias.to_bits() {
        fixed(Fix::Bias);
        d.MipLODBias = bias;
    }
    let min = finite_lod(d.MinLOD, 0.0);
    let max = finite_lod(d.MaxLOD, min).max(min);
    if min.to_bits() != d.MinLOD.to_bits() || max.to_bits() != d.MaxLOD.to_bits() {
        fixed(Fix::Lod);
        (d.MinLOD, d.MaxLOD) = (min, max);
    }
}

/// (M3E-C D1) The host sampler of the title's D3D12-layout description (13
/// words, the layout of `D3D12_SAMPLER_DESC`), normalized ([`normalize`]).
pub(crate) fn d3d12(words: &[u32; 13]) -> D3D12_SAMPLER_DESC {
    // SAFETY: 13 words in the host's layout.
    let mut desc = unsafe { std::ptr::from_ref(words).cast::<D3D12_SAMPLER_DESC>().read_unaligned() };
    normalize(&mut desc, aniso_point_mip());
    desc
}

/// Maps a console address mode (`1..=5`) to host D3D12, falling back to `CLAMP`.
fn address_mode(mode: u32) -> D3D12_TEXTURE_ADDRESS_MODE {
    match mode {
        1..=5 => D3D12_TEXTURE_ADDRESS_MODE(mode as i32),
        _ => D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
    }
}

/// Sanitizes an LOD bound for D3D12, substituting `fallback` for `NaN` and clamping infinities.
fn finite_lod(value: f32, fallback: f32) -> f32 {
    if value.is_nan() {
        fallback
    } else {
        value.clamp(-D3D12_FLOAT32_MAX, D3D12_FLOAT32_MAX)
    }
}

/// The console's sampler description (27 words): flags, magnification,
/// minification, mip and depth filters, filter mode, three address modes,
/// minimum and maximum LOD, LOD bias, secondary bias, anisotropy, its bias
/// and threshold, comparison, border color, then tuning words.
pub(crate) fn console(words: &[u32; 27]) -> D3D12_SAMPLER_DESC {
    let f = |i: usize| f32::from_bits(words[i]);
    Fields {
        mag: words[1],
        min: words[2],
        mip: words[3],
        mode: words[5],
        address: [words[6], words[7], words[8]],
        min_lod: f(9),
        max_lod: f(10),
        bias: f(11),
        anisotropy: words[13],
        compare: words[16],
        border: [f(17), f(18), f(19), f(20)],
    }
    .host()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn console_descriptions_decode() {
        let mut w = [0u32; 27];
        w[1] = 1; // bilinear magnification
        w[2] = 0; // point minification
        w[3] = 2; // linear mips
        w[6..9].copy_from_slice(&[3, 3, 3]);
        w[10] = 1000.0f32.to_bits();
        let d = console(&w);
        assert_eq!(d.Filter.0, 0x5, "min point, mag and mip linear");
        assert_eq!(d.AddressW, D3D12_TEXTURE_ADDRESS_MODE_CLAMP);
        assert_eq!(d.MaxLOD, 1000.0);
        // A less-or-equal test makes a comparison sampler; never does not.
        w[16] = 4;
        assert_eq!(console(&w).Filter.0, 0x85);
        assert_eq!(console(&w).ComparisonFunc, D3D12_COMPARISON_FUNC_LESS_EQUAL);
        w[16] = 1;
        assert_eq!(console(&w).Filter.0, 0x5);
    }

    #[test]
    fn mip_none_clamps_to_min_lod_and_inverted_lod_range_clamps() {
        let mut w = [0u32; 27];
        w[3] = 0; // mip none
        w[9] = 3.0f32.to_bits();
        w[10] = 8.0f32.to_bits();
        let d = console(&w);
        assert_eq!((d.MinLOD, d.MaxLOD), (3.0, 3.0));

        w[9] = f32::NAN.to_bits();
        w[10] = 8.0f32.to_bits();
        let d = console(&w);
        assert_eq!((d.MinLOD, d.MaxLOD), (0.0, 0.0));

        w[9] = f32::INFINITY.to_bits();
        w[10] = 8.0f32.to_bits();
        let d = console(&w);
        assert_eq!((d.MinLOD, d.MaxLOD), (D3D12_FLOAT32_MAX, D3D12_FLOAT32_MAX));

        w[3] = 2; // linear mips
        w[9] = 4.0f32.to_bits();
        w[10] = 1.0f32.to_bits();
        let d = console(&w);
        assert_eq!((d.MinLOD, d.MaxLOD), (4.0, 4.0));

        w[9] = f32::NAN.to_bits();
        w[10] = f32::INFINITY.to_bits();
        let d = console(&w);
        assert_eq!((d.MinLOD, d.MaxLOD), (0.0, D3D12_FLOAT32_MAX));

        w[9] = 2.5f32.to_bits();
        w[10] = f32::NAN.to_bits();
        let d = console(&w);
        assert_eq!((d.MinLOD, d.MaxLOD), (2.5, 2.5));

        w[9] = f32::NEG_INFINITY.to_bits();
        w[10] = f32::NEG_INFINITY.to_bits();
        let d = console(&w);
        assert_eq!(
            (d.MinLOD, d.MaxLOD),
            (-D3D12_FLOAT32_MAX, -D3D12_FLOAT32_MAX)
        );
    }

    #[test]
    fn bias_address_and_comparison_stay_in_host_bounds() {
        let mut w = [0u32; 27];
        w[6..9].copy_from_slice(&[0, 6, 3]);
        w[11] = 24.0f32.to_bits();
        w[16] = 99;
        let d = console(&w);
        assert_eq!(d.MipLODBias, D3D12_MIP_LOD_BIAS_MAX);
        assert_eq!(
            [d.AddressU, d.AddressV, d.AddressW],
            [D3D12_TEXTURE_ADDRESS_MODE_CLAMP; 3]
        );
        assert_eq!(d.ComparisonFunc, D3D12_COMPARISON_FUNC_NEVER);

        w[11] = (-24.0f32).to_bits();
        w[5] = 1; // minimum reduction
        w[16] = 4; // less-or-equal, ignored when reduction != 1
        let d = console(&w);
        assert_eq!(d.MipLODBias, D3D12_MIP_LOD_BIAS_MIN);
        assert_eq!(d.ComparisonFunc, D3D12_COMPARISON_FUNC_NEVER);

        w[11] = f32::NAN.to_bits();
        w[5] = 0; // plain mode, reduction == 1 from compare == 4
        w[6..9].copy_from_slice(&[1, 4, 5]);
        w[16] = 4;
        let d = console(&w);
        assert_eq!(d.MipLODBias, 0.0);
        assert_eq!(
            [d.AddressU, d.AddressV, d.AddressW],
            [
                D3D12_TEXTURE_ADDRESS_MODE_WRAP,
                D3D12_TEXTURE_ADDRESS_MODE_BORDER,
                D3D12_TEXTURE_ADDRESS_MODE_MIRROR_ONCE,
            ]
        );
        assert_eq!(d.ComparisonFunc, D3D12_COMPARISON_FUNC_LESS_EQUAL);
    }

    /// (M3E-C D2) The anisotropic point-mip filter where the host has it;
    /// without it, the anisotropic linear-mip filter (decision level: WARP
    /// has the filter, so the production path cannot reach the fallback).
    #[test]
    fn anisotropic_mip_filter_follows_the_description_and_the_capability() {
        let mut w = [0u32; 27];
        (w[1], w[2], w[13]) = (3, 3, 8); // anisotropic, 8
        let fields = |mip: u32| {
            let mut w = w;
            w[3] = mip;
            w
        };
        let host = |w: &[u32; 27], cap: bool| {
            let f = |i: usize| f32::from_bits(w[i]);
            Fields {
                mag: w[1],
                min: w[2],
                mip: w[3],
                mode: w[5],
                address: [w[6], w[7], w[8]],
                min_lod: f(9),
                max_lod: f(10),
                bias: f(11),
                anisotropy: w[13],
                compare: w[16],
                border: [f(17), f(18), f(19), f(20)],
            }
            .host_with(cap)
            .Filter
            .0
        };
        assert_eq!(host(&fields(1), true), 0x54, "point mips");
        assert_eq!(host(&fields(0), true), 0x54, "no mips");
        assert_eq!(host(&fields(2), true), 0x55, "linear mips");
        assert_eq!(host(&fields(1), false), 0x55, "point mips without the filter");
        w[16] = 4; // less-or-equal: a comparison sampler
        w[3] = 1;
        assert_eq!(host(&w, true), 0xd4);
    }

    /// (M3E-C D1) The normalization at and past each documented bound
    /// (decision level; `descriptor::host::m3ec_tests` covers the production path).
    #[test]
    fn d3d12_descriptions_are_brought_into_range() {
        let base = D3D12_SAMPLER_DESC {
            Filter: D3D12_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: D3D12_TEXTURE_ADDRESS_MODE_WRAP,
            AddressV: D3D12_TEXTURE_ADDRESS_MODE_MIRROR_ONCE,
            AddressW: D3D12_TEXTURE_ADDRESS_MODE_BORDER,
            MipLODBias: D3D12_MIP_LOD_BIAS_MIN,
            MaxAnisotropy: 0,
            ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
            BorderColor: [0.0; 4],
            MinLOD: 0.0,
            MaxLOD: D3D12_FLOAT32_MAX,
        };
        let norm = |d: D3D12_SAMPLER_DESC, cap: bool| {
            let mut d = d;
            normalize(&mut d, cap);
            d
        };
        // Valid as it is (MaxAnisotropy is not read without an anisotropic filter).
        let d = norm(base, true);
        assert_eq!((d.Filter, d.MaxAnisotropy, d.MipLODBias, d.MaxLOD), (base.Filter, 0, base.MipLODBias, base.MaxLOD));
        for f in [0x0, 0x15, 0x95, 0x115, 0x195, 0x55, 0x54, 0xd5] {
            assert_eq!(norm(D3D12_SAMPLER_DESC { Filter: D3D12_FILTER(f), MaxAnisotropy: 4, ..base }, true).Filter.0, f, "filter {f:#x}");
        }
        assert_eq!(norm(D3D12_SAMPLER_DESC { Filter: D3D12_FILTER(0x54), MaxAnisotropy: 4, ..base }, false).Filter.0, 0x55);
        assert_eq!(norm(D3D12_SAMPLER_DESC { Filter: D3D12_FILTER(0x3), ..base }, true).Filter.0, 0);
        assert_eq!(norm(D3D12_SAMPLER_DESC { Filter: D3D12_FILTER(0x83), ..base }, true).Filter.0, 0x80, "keeps its reduction");
        assert_eq!(norm(D3D12_SAMPLER_DESC { Filter: D3D12_FILTER(0x215), ..base }, true).Filter.0, 0);
        assert_eq!(norm(D3D12_SAMPLER_DESC { Filter: D3D12_FILTER_ANISOTROPIC, ..base }, true).MaxAnisotropy, 1);
        assert_eq!(norm(D3D12_SAMPLER_DESC { Filter: D3D12_FILTER_ANISOTROPIC, MaxAnisotropy: 17, ..base }, true).MaxAnisotropy, 16);
        assert_eq!(norm(D3D12_SAMPLER_DESC { AddressV: D3D12_TEXTURE_ADDRESS_MODE(6), ..base }, true).AddressV, D3D12_TEXTURE_ADDRESS_MODE_CLAMP);
        assert_eq!(norm(D3D12_SAMPLER_DESC { MipLODBias: 16.0, ..base }, true).MipLODBias, D3D12_MIP_LOD_BIAS_MAX);
        assert_eq!(norm(D3D12_SAMPLER_DESC { MipLODBias: f32::NAN, ..base }, true).MipLODBias, 0.0);
        let d = norm(D3D12_SAMPLER_DESC { MinLOD: 3.0, MaxLOD: 1.0, ..base }, true);
        assert_eq!((d.MinLOD, d.MaxLOD), (3.0, 3.0));
        let d = norm(D3D12_SAMPLER_DESC { MinLOD: f32::NAN, MaxLOD: f32::INFINITY, ..base }, true);
        assert_eq!((d.MinLOD, d.MaxLOD), (0.0, D3D12_FLOAT32_MAX));
    }
}
