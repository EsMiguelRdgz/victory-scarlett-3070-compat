//! (M3E-A) One translation and validation policy for texture views.
//!
//! Every shader-resource, unordered-access, render-target and depth-stencil
//! view of a host texture is checked here against the host resource it will
//! name, immediately before the native `Create*View` call, after every other
//! translation (format fit, stand-ins, colour twins, level rebasing) has been
//! applied. The rules are the documented D3D12 ones for each view dimension:
//!
//! - the view dimension must suit the resource dimension and sample count
//!   (`D3D12_SRV_DIMENSION`, `D3D12_UAV_DIMENSION`, `D3D12_RTV_DIMENSION`,
//!   `D3D12_DSV_DIMENSION`);
//! - mip ranges lie in the resource: `MostDetailedMip < MipLevels`, and
//!   `MostDetailedMip + MipLevels <= levels`, where `MipLevels == -1` means
//!   "every level from `MostDetailedMip` on" (documented for SRVs); a single
//!   `MipSlice` must be a level of the resource;
//! - slice ranges lie in the resource: `FirstArraySlice + ArraySize <= array
//!   size` (cubes: `First2DArrayFace + 6 * NumCubes`), with `ArraySize >= 1`;
//! - 3D UAV/RTV depth ranges lie in the level: `FirstWSlice + WSize <=
//!   max(1, depth >> MipSlice)`, where `WSize == -1` means "every slice from
//!   `FirstWSlice` on" (documented);
//! - `PlaneSlice` names a plane of the resource format, and for the planar
//!   depth-stencil formats the plane the view format reads
//!   (`R24_UNORM_X8_TYPELESS` / `R32_FLOAT_X8X24_TYPELESS`: plane 0;
//!   `X24_TYPELESS_G8_UINT` / `X32_TYPELESS_G8X24_UINT`: plane 1).
//!
//! **One normalisation, counted in [`NORMALIZED`]:** an `ArraySize` (or
//! `NumCubes`) of `-1` is not documented for D3D12 views; it is read as "every
//! slice from the first on" and written out as that count, so the native call
//! only ever receives documented values.
//!
//! **Refusal policy:** a view that fails a rule never reaches the native
//! call. Its reason is counted in [`REFUSED`] and logged once per view kind.
//! The caller then makes the view's documented null equivalent: a typed null
//! SRV/UAV of the title's dimension (`null_for`), a null RTV (writes
//! dropped), or no depth view at all (the draw binds none, and a clear of it
//! is left out).
//!
//! Not translated here, by design: view *formats* (`fits`, M3E-B), buffer
//! views (their own path), sampler descriptors, and the `Flags` of depth
//! views.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::*;

/// Why a view was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// The view dimension does not suit the resource (dimension or samples).
    Dimension = 0,
    /// A mip range or mip slice outside the resource.
    Mips = 1,
    /// An array (or cube) slice range outside the resource.
    Slices = 2,
    /// A 3D depth-slice range outside the viewed level.
    Depth = 3,
    /// A plane the resource format does not have, or not the plane the view
    /// format reads.
    Plane = 4,
    /// No description for a typeless resource (D3D12 requires one to give
    /// the view a format).
    Typeless = 5,
    /// Incompatible or disallowed view format (`descriptor::host::fits`).
    Format = 6,
}

/// Views refused since the start, by [`Refusal`].
pub(crate) static REFUSED: [AtomicU64; 7] = [const { AtomicU64::new(0) }; 7];

/// `ArraySize`/`NumCubes` of `-1` written out as the remaining count.
pub(crate) static NORMALIZED: AtomicU64 = AtomicU64::new(0);

/// Counts `why` for a view of `kind` and logs the first of each kind.
pub(crate) fn refused(kind: ViewKind, why: Refusal, view_dimension: i32) {
    REFUSED[why as usize].fetch_add(1, Relaxed);
    static LOGGED: [std::sync::Once; 4] = [const { std::sync::Once::new() }; 4];
    LOGGED[kind as usize].call_once(|| {
        tracing::warn!(
            ?kind,
            ?why,
            view_dimension,
            "a view outside its resource is not made (counted; its null equivalent is used)"
        )
    });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ViewKind {
    Shader = 0,
    Unordered = 1,
    Target = 2,
    Depth = 3,
}

/// What a view is checked against: the host resource it names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Shape {
    pub(crate) dimension: D3D12_RESOURCE_DIMENSION,
    pub(crate) levels: u32,
    /// Array size (1D/2D) or depth (3D).
    pub(crate) array: u32,
    pub(crate) samples: u32,
    pub(crate) planes: u32,
    /// The resource format is the typeless head of its family.
    pub(crate) typeless: bool,
}

impl Shape {
    pub(crate) fn of_desc(d: &D3D12_RESOURCE_DESC) -> Shape {
        Shape {
            dimension: d.Dimension,
            levels: u32::from(d.MipLevels).max(1),
            array: u32::from(d.DepthOrArraySize).max(1),
            samples: d.SampleDesc.Count.max(1),
            planes: crate::resource::plane_count(d.Format.0),
            typeless: {
                let own = d.Format.0 as u32;
                crate::resource::family(own) == own && crate::resource::family(own + 1) == own
            },
        }
    }

    pub(crate) fn of(resource: &ID3D12Resource) -> Shape {
        // SAFETY: a live resource; a plain query.
        Shape::of_desc(&unsafe { resource.GetDesc() })
    }

    fn texture_2d(&self, multisampled: bool) -> bool {
        self.dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D && (self.samples > 1) == multisampled
    }
}

fn need(ok: bool, why: Refusal) -> Result<(), Refusal> {
    if ok { Ok(()) } else { Err(why) }
}

/// A range of levels from `most` (`count == -1`: to the last).
fn levels(most: u32, count: u32, s: &Shape) -> Result<(), Refusal> {
    let fits = most < s.levels
        && (count == u32::MAX
            || (count >= 1 && u64::from(most) + u64::from(count) <= u64::from(s.levels)));
    need(fits, Refusal::Mips)
}

/// One level.
fn level(slice: u32, s: &Shape) -> Result<(), Refusal> {
    need(slice < s.levels, Refusal::Mips)
}

/// A range of `size` slices from `first` (`-1`: written out as the rest).
fn slices(first: u32, size: &mut u32, s: &Shape) -> Result<(), Refusal> {
    if *size == u32::MAX && first < s.array {
        *size = s.array - first;
        NORMALIZED.fetch_add(1, Relaxed);
    }
    need(
        *size >= 1 && u64::from(first) + u64::from(*size) <= u64::from(s.array),
        Refusal::Slices,
    )
}

/// `cubes` cubes from face `first` (`-1`: written out as every whole cube left).
fn cubes(first: u32, cubes: &mut u32, s: &Shape) -> Result<(), Refusal> {
    if *cubes == u32::MAX && first < s.array {
        *cubes = (s.array - first) / 6;
        NORMALIZED.fetch_add(1, Relaxed);
    }
    need(
        *cubes >= 1 && u64::from(first) + 6 * u64::from(*cubes) <= u64::from(s.array),
        Refusal::Slices,
    )
}

/// `size` depth slices from `first` of level `mip` of a 3D resource (`-1`: the rest).
fn depth(mip: u32, first: u32, size: u32, s: &Shape) -> Result<(), Refusal> {
    let at = (s.array >> mip.min(31)).max(1);
    let fits = first < at
        && (size == u32::MAX || (size >= 1 && u64::from(first) + u64::from(size) <= u64::from(at)));
    need(fits, Refusal::Depth)
}

/// `plane` of a view in `format` (0: the resource's) of `s`.
fn plane(format: u32, plane: u32, s: &Shape) -> Result<(), Refusal> {
    let reads = match format {
        21 | 46 => Some(0),
        22 | 47 => Some(1),
        _ => None,
    };
    let fits = plane < s.planes && (s.planes < 2 || reads.is_none_or(|p| p == plane));
    need(fits, Refusal::Plane)
}

/// A shader-resource view of a texture `s`, normalised in place.
pub(crate) fn srv(d: &mut D3D12_SHADER_RESOURCE_VIEW_DESC, s: &Shape) -> Result<(), Refusal> {
    let format = d.Format.0 as u32;
    // SAFETY (each arm): the union member the dimension names.
    unsafe {
        match d.ViewDimension {
            D3D12_SRV_DIMENSION_TEXTURE1D => {
                need(
                    s.dimension == D3D12_RESOURCE_DIMENSION_TEXTURE1D,
                    Refusal::Dimension,
                )?;
                let t = &d.Anonymous.Texture1D;
                levels(t.MostDetailedMip, t.MipLevels, s)
            }
            D3D12_SRV_DIMENSION_TEXTURE1DARRAY => {
                need(
                    s.dimension == D3D12_RESOURCE_DIMENSION_TEXTURE1D,
                    Refusal::Dimension,
                )?;
                let t = &mut d.Anonymous.Texture1DArray;
                levels(t.MostDetailedMip, t.MipLevels, s)?;
                slices(t.FirstArraySlice, &mut t.ArraySize, s)
            }
            D3D12_SRV_DIMENSION_TEXTURE2D => {
                need(s.texture_2d(false), Refusal::Dimension)?;
                let t = &d.Anonymous.Texture2D;
                levels(t.MostDetailedMip, t.MipLevels, s)?;
                plane(format, t.PlaneSlice, s)
            }
            D3D12_SRV_DIMENSION_TEXTURE2DARRAY => {
                need(s.texture_2d(false), Refusal::Dimension)?;
                let t = &mut d.Anonymous.Texture2DArray;
                levels(t.MostDetailedMip, t.MipLevels, s)?;
                slices(t.FirstArraySlice, &mut t.ArraySize, s)?;
                plane(format, t.PlaneSlice, s)
            }
            D3D12_SRV_DIMENSION_TEXTURE2DMS => need(s.texture_2d(true), Refusal::Dimension),
            D3D12_SRV_DIMENSION_TEXTURE2DMSARRAY => {
                need(s.texture_2d(true), Refusal::Dimension)?;
                let t = &mut d.Anonymous.Texture2DMSArray;
                slices(t.FirstArraySlice, &mut t.ArraySize, s)
            }
            D3D12_SRV_DIMENSION_TEXTURE3D => {
                need(
                    s.dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D,
                    Refusal::Dimension,
                )?;
                let t = &d.Anonymous.Texture3D;
                levels(t.MostDetailedMip, t.MipLevels, s)
            }
            D3D12_SRV_DIMENSION_TEXTURECUBE => {
                need(s.texture_2d(false) && s.array >= 6, Refusal::Dimension)?;
                let t = &d.Anonymous.TextureCube;
                levels(t.MostDetailedMip, t.MipLevels, s)
            }
            D3D12_SRV_DIMENSION_TEXTURECUBEARRAY => {
                need(s.texture_2d(false), Refusal::Dimension)?;
                let t = &mut d.Anonymous.TextureCubeArray;
                levels(t.MostDetailedMip, t.MipLevels, s)?;
                cubes(t.First2DArrayFace, &mut t.NumCubes, s)
            }
            // A buffer (or acceleration structure) view of a texture.
            _ => Err(Refusal::Dimension),
        }
    }
}

/// An unordered-access view of a texture `s`, normalised in place.
pub(crate) fn uav(d: &mut D3D12_UNORDERED_ACCESS_VIEW_DESC, s: &Shape) -> Result<(), Refusal> {
    let format = d.Format.0 as u32;
    // SAFETY (each arm): the union member the dimension names.
    unsafe {
        match d.ViewDimension {
            D3D12_UAV_DIMENSION_TEXTURE1D => {
                need(
                    s.dimension == D3D12_RESOURCE_DIMENSION_TEXTURE1D,
                    Refusal::Dimension,
                )?;
                level(d.Anonymous.Texture1D.MipSlice, s)
            }
            D3D12_UAV_DIMENSION_TEXTURE1DARRAY => {
                need(
                    s.dimension == D3D12_RESOURCE_DIMENSION_TEXTURE1D,
                    Refusal::Dimension,
                )?;
                let t = &mut d.Anonymous.Texture1DArray;
                level(t.MipSlice, s)?;
                slices(t.FirstArraySlice, &mut t.ArraySize, s)
            }
            D3D12_UAV_DIMENSION_TEXTURE2D => {
                need(s.texture_2d(false), Refusal::Dimension)?;
                let t = &d.Anonymous.Texture2D;
                level(t.MipSlice, s)?;
                plane(format, t.PlaneSlice, s)
            }
            D3D12_UAV_DIMENSION_TEXTURE2DARRAY => {
                need(s.texture_2d(false), Refusal::Dimension)?;
                let t = &mut d.Anonymous.Texture2DArray;
                level(t.MipSlice, s)?;
                slices(t.FirstArraySlice, &mut t.ArraySize, s)?;
                plane(format, t.PlaneSlice, s)
            }
            D3D12_UAV_DIMENSION_TEXTURE3D => {
                need(
                    s.dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D,
                    Refusal::Dimension,
                )?;
                let t = &d.Anonymous.Texture3D;
                level(t.MipSlice, s)?;
                depth(t.MipSlice, t.FirstWSlice, t.WSize, s)
            }
            // Multisampled UAVs need a capability the host is not asked for;
            // buffer views of textures are no texture view.
            _ => Err(Refusal::Dimension),
        }
    }
}

/// A render-target view of a texture `s`, normalised in place.
pub(crate) fn rtv(d: &mut D3D12_RENDER_TARGET_VIEW_DESC, s: &Shape) -> Result<(), Refusal> {
    let format = d.Format.0 as u32;
    // (M3E-B TD-M3EA-7) A typeless resource requires an explicit typed format
    // (DXGI_FORMAT_UNKNOWN is rejected); a typeless view format is always invalid.
    need(!(s.typeless && format == 0) && !crate::resource::is_typeless(format), Refusal::Typeless)?;
    // SAFETY (each arm): the union member the dimension names.
    unsafe {
        match d.ViewDimension {
            D3D12_RTV_DIMENSION_TEXTURE1D => {
                need(
                    s.dimension == D3D12_RESOURCE_DIMENSION_TEXTURE1D,
                    Refusal::Dimension,
                )?;
                level(d.Anonymous.Texture1D.MipSlice, s)
            }
            D3D12_RTV_DIMENSION_TEXTURE1DARRAY => {
                need(
                    s.dimension == D3D12_RESOURCE_DIMENSION_TEXTURE1D,
                    Refusal::Dimension,
                )?;
                let t = &mut d.Anonymous.Texture1DArray;
                level(t.MipSlice, s)?;
                slices(t.FirstArraySlice, &mut t.ArraySize, s)
            }
            D3D12_RTV_DIMENSION_TEXTURE2D => {
                need(s.texture_2d(false), Refusal::Dimension)?;
                let t = &d.Anonymous.Texture2D;
                level(t.MipSlice, s)?;
                plane(format, t.PlaneSlice, s)
            }
            D3D12_RTV_DIMENSION_TEXTURE2DARRAY => {
                need(s.texture_2d(false), Refusal::Dimension)?;
                let t = &mut d.Anonymous.Texture2DArray;
                level(t.MipSlice, s)?;
                slices(t.FirstArraySlice, &mut t.ArraySize, s)?;
                plane(format, t.PlaneSlice, s)
            }
            D3D12_RTV_DIMENSION_TEXTURE2DMS => need(s.texture_2d(true), Refusal::Dimension),
            D3D12_RTV_DIMENSION_TEXTURE2DMSARRAY => {
                need(s.texture_2d(true), Refusal::Dimension)?;
                let t = &mut d.Anonymous.Texture2DMSArray;
                slices(t.FirstArraySlice, &mut t.ArraySize, s)
            }
            D3D12_RTV_DIMENSION_TEXTURE3D => {
                need(
                    s.dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D,
                    Refusal::Dimension,
                )?;
                let t = &d.Anonymous.Texture3D;
                level(t.MipSlice, s)?;
                depth(t.MipSlice, t.FirstWSlice, t.WSize, s)
            }
            _ => Err(Refusal::Dimension),
        }
    }
}

/// A depth-stencil view of a texture `s`, normalised in place. (`Flags` are
/// not checked: the host copy keeps the title's depth format.)
pub(crate) fn dsv(d: &mut D3D12_DEPTH_STENCIL_VIEW_DESC, s: &Shape) -> Result<(), Refusal> {
    let format = d.Format.0 as u32;
    // (M3E-B TD-M3EA-7) A typeless resource requires an explicit typed format
    // (DXGI_FORMAT_UNKNOWN is rejected); a typeless view format is always invalid.
    need(!(s.typeless && format == 0) && !crate::resource::is_typeless(format), Refusal::Typeless)?;
    // SAFETY (each arm): the union member the dimension names.
    unsafe {
        match d.ViewDimension {
            D3D12_DSV_DIMENSION_TEXTURE1D => {
                need(
                    s.dimension == D3D12_RESOURCE_DIMENSION_TEXTURE1D,
                    Refusal::Dimension,
                )?;
                level(d.Anonymous.Texture1D.MipSlice, s)
            }
            D3D12_DSV_DIMENSION_TEXTURE1DARRAY => {
                need(
                    s.dimension == D3D12_RESOURCE_DIMENSION_TEXTURE1D,
                    Refusal::Dimension,
                )?;
                let t = &mut d.Anonymous.Texture1DArray;
                level(t.MipSlice, s)?;
                slices(t.FirstArraySlice, &mut t.ArraySize, s)
            }
            D3D12_DSV_DIMENSION_TEXTURE2D => {
                need(s.texture_2d(false), Refusal::Dimension)?;
                level(d.Anonymous.Texture2D.MipSlice, s)
            }
            D3D12_DSV_DIMENSION_TEXTURE2DARRAY => {
                need(s.texture_2d(false), Refusal::Dimension)?;
                let t = &mut d.Anonymous.Texture2DArray;
                level(t.MipSlice, s)?;
                slices(t.FirstArraySlice, &mut t.ArraySize, s)
            }
            D3D12_DSV_DIMENSION_TEXTURE2DMS => need(s.texture_2d(true), Refusal::Dimension),
            D3D12_DSV_DIMENSION_TEXTURE2DMSARRAY => {
                need(s.texture_2d(true), Refusal::Dimension)?;
                let t = &mut d.Anonymous.Texture2DMSArray;
                slices(t.FirstArraySlice, &mut t.ArraySize, s)
            }
            _ => Err(Refusal::Dimension),
        }
    }
}

/// A view without a description (the resource's own): D3D12 makes it only
/// of a typed resource.
pub(crate) fn whole(s: &Shape) -> Result<(), Refusal> {
    need(!s.typeless, Refusal::Typeless)
}

/// (E1) A shader view of a host copy held from title level `base` on
/// (`crate::resource::held_only`): every level field moves down by `base`.
/// Levels the copy does not have (before `base`) are left out: the view
/// starts at the copy's first level with that many fewer levels (at least
/// one), and its LOD clamp moves with it. Host copies are held from a later
/// level only for single-slice, single-sample 2D textures without target or
/// unordered access (`crate::resource::base_level`, `fills`), so the views
/// that can name one are `TEXTURE2D` and `TEXTURE2DARRAY` shader views; any
/// other dimension is left as it is, and [`srv`] then refuses it if it lies
/// outside the copy.
pub(crate) fn rebase_srv(d: &mut D3D12_SHADER_RESOURCE_VIEW_DESC, base: u32) {
    let shift = |most: &mut u32, count: &mut u32, clamp: &mut f32| {
        let lost = base.saturating_sub(*most);
        *most = most.saturating_sub(base);
        // (M3E-B TD-M3EA-6) Preserve MipLevels == 0 so `views::srv` refuses it
        // as `Refusal::Mips` instead of promoting it to 1.
        if *count != u32::MAX && *count != 0 {
            *count = count.saturating_sub(lost).max(1);
        }
        *clamp = (*clamp - base as f32).max(0.0);
    };
    // SAFETY (each arm): the union member the dimension names.
    unsafe {
        match d.ViewDimension {
            D3D12_SRV_DIMENSION_TEXTURE2D => {
                let t = &mut d.Anonymous.Texture2D;
                shift(
                    &mut t.MostDetailedMip,
                    &mut t.MipLevels,
                    &mut t.ResourceMinLODClamp,
                );
            }
            D3D12_SRV_DIMENSION_TEXTURE2DARRAY => {
                let t = &mut d.Anonymous.Texture2DArray;
                shift(
                    &mut t.MostDetailedMip,
                    &mut t.MipLevels,
                    &mut t.ResourceMinLODClamp,
                );
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

    fn shape(
        dimension: D3D12_RESOURCE_DIMENSION,
        levels: u32,
        array: u32,
        samples: u32,
        planes: u32,
    ) -> Shape {
        Shape {
            dimension,
            levels,
            array,
            samples,
            planes,
            typeless: false,
        }
    }

    fn srv_2d_array(
        most: u32,
        count: u32,
        first: u32,
        size: u32,
        plane: u32,
        format: u32,
    ) -> D3D12_SHADER_RESOURCE_VIEW_DESC {
        D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT(format as i32),
            ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2DARRAY,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture2DArray: D3D12_TEX2D_ARRAY_SRV {
                    MostDetailedMip: most,
                    MipLevels: count,
                    FirstArraySlice: first,
                    ArraySize: size,
                    PlaneSlice: plane,
                    ResourceMinLODClamp: 0.0,
                },
            },
        }
    }

    /// The boundary cases of each rule: the last valid value passes, the
    /// first invalid one is refused for its own reason.
    #[test]
    fn srv_boundaries() {
        let s = shape(D3D12_RESOURCE_DIMENSION_TEXTURE2D, 4, 3, 1, 1);
        assert_eq!(srv(&mut srv_2d_array(3, 1, 2, 1, 0, 28), &s), Ok(()));
        assert_eq!(srv(&mut srv_2d_array(0, 4, 0, 3, 0, 28), &s), Ok(()));
        assert_eq!(srv(&mut srv_2d_array(1, u32::MAX, 0, 3, 0, 28), &s), Ok(()));
        assert_eq!(
            srv(&mut srv_2d_array(4, 1, 0, 1, 0, 28), &s),
            Err(Refusal::Mips)
        );
        assert_eq!(
            srv(&mut srv_2d_array(1, 4, 0, 1, 0, 28), &s),
            Err(Refusal::Mips)
        );
        assert_eq!(
            srv(&mut srv_2d_array(0, 0, 0, 1, 0, 28), &s),
            Err(Refusal::Mips)
        );
        assert_eq!(
            srv(&mut srv_2d_array(0, 1, 2, 2, 0, 28), &s),
            Err(Refusal::Slices)
        );
        assert_eq!(
            srv(&mut srv_2d_array(0, 1, 3, 1, 0, 28), &s),
            Err(Refusal::Slices)
        );
        assert_eq!(
            srv(&mut srv_2d_array(0, 1, 0, 0, 0, 28), &s),
            Err(Refusal::Slices)
        );
        assert_eq!(
            srv(&mut srv_2d_array(0, 1, 0, 1, 1, 28), &s),
            Err(Refusal::Plane)
        );
        // Overflowing sums are refused, not wrapped.
        assert_eq!(
            srv(&mut srv_2d_array(3, u32::MAX - 1, 0, 1, 0, 28), &s),
            Err(Refusal::Mips)
        );
        // -1 slices: written out.
        let mut d = srv_2d_array(0, 1, 1, u32::MAX, 0, 28);
        assert_eq!(srv(&mut d, &s), Ok(()));
        // SAFETY: the member the dimension names.
        assert_eq!(unsafe { d.Anonymous.Texture2DArray.ArraySize }, 2);
        // Dimension and samples.
        let ms = shape(D3D12_RESOURCE_DIMENSION_TEXTURE2D, 1, 1, 4, 1);
        assert_eq!(
            srv(&mut srv_2d_array(0, 1, 0, 1, 0, 28), &ms),
            Err(Refusal::Dimension)
        );
        let vol = shape(D3D12_RESOURCE_DIMENSION_TEXTURE3D, 4, 8, 1, 1);
        assert_eq!(
            srv(&mut srv_2d_array(0, 1, 0, 1, 0, 28), &vol),
            Err(Refusal::Dimension)
        );
    }

    /// Planes of the planar depth-stencil formats: the view format names the plane.
    #[test]
    fn planes_follow_the_view_format() {
        let ds = shape(D3D12_RESOURCE_DIMENSION_TEXTURE2D, 1, 1, 1, 2);
        assert_eq!(srv(&mut srv_2d_array(0, 1, 0, 1, 0, 46), &ds), Ok(()));
        assert_eq!(srv(&mut srv_2d_array(0, 1, 0, 1, 1, 47), &ds), Ok(()));
        assert_eq!(
            srv(&mut srv_2d_array(0, 1, 0, 1, 1, 46), &ds),
            Err(Refusal::Plane)
        );
        assert_eq!(
            srv(&mut srv_2d_array(0, 1, 0, 1, 0, 22), &ds),
            Err(Refusal::Plane)
        );
        assert_eq!(
            srv(&mut srv_2d_array(0, 1, 0, 1, 2, 44), &ds),
            Err(Refusal::Plane)
        );
    }

    /// Cubes and 3D depth ranges.
    #[test]
    fn cubes_and_depth_ranges() {
        let six = shape(D3D12_RESOURCE_DIMENSION_TEXTURE2D, 1, 12, 1, 1);
        let mut d = D3D12_SHADER_RESOURCE_VIEW_DESC {
            ViewDimension: D3D12_SRV_DIMENSION_TEXTURECUBEARRAY,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                TextureCubeArray: D3D12_TEXCUBE_ARRAY_SRV {
                    MipLevels: 1,
                    First2DArrayFace: 6,
                    NumCubes: 1,
                    ..Default::default()
                },
            },
            ..Default::default()
        };
        assert_eq!(srv(&mut d, &six), Ok(()));
        d.Anonymous.TextureCubeArray.First2DArrayFace = 7;
        assert_eq!(srv(&mut d, &six), Err(Refusal::Slices));
        let five = shape(D3D12_RESOURCE_DIMENSION_TEXTURE2D, 1, 5, 1, 1);
        let mut cube = D3D12_SHADER_RESOURCE_VIEW_DESC {
            ViewDimension: D3D12_SRV_DIMENSION_TEXTURECUBE,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                TextureCube: D3D12_TEXCUBE_SRV {
                    MipLevels: 1,
                    ..Default::default()
                },
            },
            ..Default::default()
        };
        assert_eq!(srv(&mut cube, &five), Err(Refusal::Dimension));
        let vol = shape(D3D12_RESOURCE_DIMENSION_TEXTURE3D, 3, 8, 1, 1);
        let mut u = D3D12_UNORDERED_ACCESS_VIEW_DESC {
            ViewDimension: D3D12_UAV_DIMENSION_TEXTURE3D,
            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                Texture3D: D3D12_TEX3D_UAV {
                    MipSlice: 2,
                    FirstWSlice: 1,
                    WSize: 1,
                },
            },
            ..Default::default()
        };
        // Level 2 of 8 slices has 2.
        assert_eq!(uav(&mut u, &vol), Ok(()));
        u.Anonymous.Texture3D.WSize = 2;
        assert_eq!(uav(&mut u, &vol), Err(Refusal::Depth));
        u.Anonymous.Texture3D = D3D12_TEX3D_UAV {
            MipSlice: 3,
            FirstWSlice: 0,
            WSize: u32::MAX,
        };
        assert_eq!(uav(&mut u, &vol), Err(Refusal::Mips));
    }

    /// The rebase of a held host copy covers both view dimensions that can name one.
    #[test]
    fn rebase_covers_2d_and_2d_array_views() {
        let mut d = srv_2d_array(3, 2, 0, 1, 0, 30);
        d.Anonymous.Texture2DArray.ResourceMinLODClamp = 3.5;
        rebase_srv(&mut d, 2);
        // SAFETY: the member the dimension names.
        let t = unsafe { d.Anonymous.Texture2DArray };
        assert_eq!(
            (t.MostDetailedMip, t.MipLevels, t.ResourceMinLODClamp),
            (1, 2, 1.5)
        );
        let mut d = srv_2d_array(0, 3, 0, 1, 0, 30);
        rebase_srv(&mut d, 2);
        // SAFETY: as above.
        let t = unsafe { d.Anonymous.Texture2DArray };
        assert_eq!((t.MostDetailedMip, t.MipLevels), (0, 1));
    }
}
