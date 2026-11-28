//! (M3E-A) Production-path regressions for texture view translation (E1),
//! validation (E2) and typed null views (E4).
//!
//! Every view goes through the production entry points: `HostHeap::make_at`
//! (the view, or the typed null of a refused one) for shader and unordered
//! views, including the placed-texture path (`View::Placed` → `placed_texture`
//! → `want_level`), and `Host::rtv` / `Host::dsv` for targets. Numerical
//! results come from original compute shaders reading the made descriptors
//! on WARP. Where WARP cannot tell two null views apart (both read zeros), the
//! production decision `null_kind` is asserted as well.

use std::sync::atomic::Ordering::Relaxed;

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::{Interface, s};

use super::super::View;
use super::super::views::{NORMALIZED, REFUSED, Refusal};
use super::{HostHeap, NullKind, null_kind, null_srv_desc};
use crate::object::This;

const UINT: u32 = 30; // R8G8B8A8_UINT
const SHADER_READ: u32 = 0x40; // NON_PIXEL_SHADER_RESOURCE
const COPY_DEST: u32 = 0x400;
const COPY_SOURCE: u32 = 0x800;
const RENDER_TARGET: u32 = 0x4;

fn refused() -> [u64; 6] {
    std::array::from_fn(|i| REFUSED[i].load(Relaxed))
}

fn delta(before: [u64; 6], why: Refusal) -> u64 {
    REFUSED[why as usize].load(Relaxed) - before[why as usize]
}

/// A shader-visible host view heap and one dynamic slot in it.
struct Slot {
    heap_obj: This,
    host: &'static HostHeap,
    index: u32,
}

impl Slot {
    fn new() -> Slot {
        let heap_obj = crate::descriptor::test_shader_visible_heap(false, 64);
        let host = crate::descriptor::heap(heap_obj)
            .host()
            .expect("host view heap");
        let index = host.dynamic(1).expect("a dynamic slot");
        Slot {
            heap_obj,
            host,
            index,
        }
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.host.release(self.index, 1);
        crate::m3dr_tests::release_com(self.heap_obj);
    }
}

/// `expr` (a `uint4` or `float4` of `t`, declared `decl`) as four words, read
/// by a compute shader through `slot`'s descriptor; `textures` are moved to a
/// shader-readable state through the production tracker first.
fn read(
    host: &crate::host::Host,
    slot: &Slot,
    decl: &str,
    expr: &str,
    textures: &[This],
) -> [u32; 4] {
    let hlsl = format!(
        "{decl} t : register(t0);\nSamplerState s : register(s0);\nRWByteAddressBuffer o : register(u0);\n\
         [RootSignature(\"DescriptorTable(SRV(t0)), UAV(u0), StaticSampler(s0, filter=FILTER_MIN_MAG_MIP_POINT)\")]\n\
         [numthreads(1, 1, 1)]\nvoid main() {{ o.Store4(0, asuint({expr})); }}\n"
    );
    let code = crate::fixture::compile(&hlsl, s!("main"), s!("cs_5_1"));
    let out = host.uav_buffer(256).expect("output buffer");
    let back = host.read_back_buffer(256).expect("readback buffer");
    // SAFETY: plain object creation; an open list and live objects below.
    unsafe {
        let root: ID3D12RootSignature = host
            .device
            .CreateRootSignature(0, &code)
            .expect("root signature");
        let pso: ID3D12PipelineState = host
            .device
            .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                CS: D3D12_SHADER_BYTECODE {
                    pShaderBytecode: code.as_ptr().cast(),
                    BytecodeLength: code.len(),
                },
                ..Default::default()
            })
            .expect("compute pipeline");
        let list = host.new_list().expect("list");
        list.note_descriptor_gate(slot.host.gate());
        for &t in textures {
            crate::list::ensure_state(&list, t, SHADER_READ);
        }
        list.list
            .SetDescriptorHeaps(&[Some(slot.host.heap.clone())]);
        list.list.SetComputeRootSignature(&root);
        list.list.SetPipelineState(&pso);
        list.list
            .SetComputeRootDescriptorTable(0, slot.host.gpu_handle(slot.index));
        list.list
            .SetComputeRootUnorderedAccessView(1, out.GetGPUVirtualAddress());
        list.list.Dispatch(1, 1, 1);
        list.list.ResourceBarrier(&[crate::host::transition(
            &out,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
        )]);
        list.list.CopyBufferRegion(&back, 0, &out, 0, 16);
        list.keep(&root);
        list.keep(&pso);
        list.keep(&out);
        list.close();
        host.execute(&[&list]);
        assert!(
            host.device.GetDeviceRemovedReason().is_ok(),
            "the device was removed"
        );
        let mut mapped = std::ptr::null_mut();
        back.Map(0, None, Some(&mut mapped)).unwrap();
        let v = std::ptr::read_unaligned(mapped.cast::<[u32; 4]>());
        back.Unmap(0, None);
        v
    }
}

/// Fills subresource `sub` of committed texture `guest` with `pixel` (every
/// texel), through the production tracker.
fn fill(host: &crate::host::Host, guest: This, sub: u32, pixel: u32) {
    let copy = crate::resource::host_copy(guest).expect("host copy");
    // SAFETY: a live texture; plain queries; an open list below.
    unsafe {
        let desc = copy.texture.GetDesc();
        let mut fp = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
        let (mut rows, mut total) = (0u32, 0u64);
        host.device.GetCopyableFootprints(
            &desc,
            sub,
            1,
            0,
            Some(&mut fp),
            Some(&mut rows),
            None,
            Some(&mut total),
        );
        let (up, at) = host.upload_buffer(total.max(256)).unwrap();
        for z in 0..fp.Footprint.Depth as usize {
            for r in 0..rows as usize {
                let row = at
                    .add((z * rows as usize + r) * fp.Footprint.RowPitch as usize)
                    .cast::<u32>();
                for c in 0..fp.Footprint.Width as usize {
                    row.add(c).write(pixel);
                }
            }
        }
        let list = host.new_list().unwrap();
        crate::list::ensure_subresource_state(&list, guest, sub, COPY_DEST);
        let dst = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&copy.texture),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: sub,
            },
        };
        let src = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&up),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: fp,
            },
        };
        list.list.CopyTextureRegion(&dst, 0, 0, 0, &src, None);
        list.keep(&up);
        list.close();
        host.execute(&[&list]);
    }
}

/// The first word of subresource `sub` of `guest`'s host copy.
fn first_word(host: &crate::host::Host, guest: This, sub: u32) -> u32 {
    let copy = crate::resource::host_copy(guest).expect("host copy");
    // SAFETY: as in `fill`.
    unsafe {
        let desc = copy.texture.GetDesc();
        let mut fp = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
        let mut total = 0u64;
        host.device.GetCopyableFootprints(
            &desc,
            sub,
            1,
            0,
            Some(&mut fp),
            None,
            None,
            Some(&mut total),
        );
        let back = host.read_back_buffer(total.max(256)).unwrap();
        let list = host.new_list().unwrap();
        crate::list::ensure_subresource_state(&list, guest, sub, COPY_SOURCE);
        let dst = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&back),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: fp,
            },
        };
        let src = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&copy.texture),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: sub,
            },
        };
        list.list.CopyTextureRegion(&dst, 0, 0, 0, &src, None);
        list.close();
        host.execute(&[&list]);
        let mut mapped = std::ptr::null_mut();
        back.Map(0, None, Some(&mut mapped)).unwrap();
        let v = mapped.cast::<u32>().read();
        back.Unmap(0, None);
        v
    }
}

/// A title shader-view description (format, dimension, default mapping, then
/// the dimension's words).
fn srv_words(format: u32, dimension: u32, fields: &[u32]) -> [u32; 10] {
    let mut w = [0u32; 10];
    w[0] = format;
    w[1] = dimension;
    w[2] = D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING;
    w[4..4 + fields.len()].copy_from_slice(fields);
    w
}

/// A placed, linear, single-slice R8G8B8A8_UINT texture of 64x64 and seven
/// levels in memory of our own, every texel of level `m` holding `0x10 + m`
/// in red: its resource description and address, or `None` where the
/// layout puts levels 0-3 in a tail.
fn placed_levels() -> Option<([u32; 14], u64)> {
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc,
    };
    let desc = [3u32, 0, 0, 0, 64, 0, 64, (7 << 16) | 1, UINT, 1, 0, 1, 0, 0];
    let bytes = crate::resource::placed_bytes(&desc)? as usize;
    // SAFETY: memory of our own that stays for the test process.
    let at = unsafe {
        VirtualAlloc(
            std::ptr::null(),
            bytes,
            MEM_RESERVE | MEM_COMMIT,
            PAGE_READWRITE,
        )
    }
    .cast::<u8>();
    let texture = crate::resource::texture_at(at as u64, &desc)?;
    let layout = crate::resource::texture_memory(texture)
        .and_then(|(_, d)| crate::resource::texture_layout(&d))
        .map(|t| t.planes[0].layout.clone())?;
    for (m, mip) in layout.mips.iter().enumerate().take(4) {
        if mip.tail.is_some() {
            return None;
        }
        for row in 0..mip.height as usize {
            for x in 0..mip.width as usize {
                let offset = mip.offset as usize + (row * mip.pitch as usize + x) * 4;
                // SAFETY: inside the texture's memory (its layout).
                unsafe {
                    at.add(offset)
                        .cast::<u32>()
                        .write_unaligned(0x10 + m as u32)
                };
            }
        }
    }
    Some((desc, at as u64))
}

/// The placed view of the texture at `address` described by `words`.
fn placed(desc: [u32; 14], address: u64, words: [u32; 10]) -> View {
    let mut d = [0u32; 16];
    d[..10].copy_from_slice(&words);
    (d[10], d[11]) = (address as u32, (address >> 32) as u32);
    View::Placed(false, desc, d)
}

/// E1 (production path, numerical): a placed texture whose host copy is held
/// from title level 2 on. A 2D view and a 2D array view, both made through
/// `make_at`, each read the title level they name. Before M3E-A the 2D array
/// view kept the title's level numbers and read title level 5 for level 3.
#[test]
fn e1_a_2d_array_view_of_a_held_copy_reads_the_level_it_names() {
    let Some(host) = crate::host::host() else {
        eprintln!("VICTORY_UNAVAILABLE: WARP host device required");
        return;
    };
    if !crate::resource::held_only() {
        eprintln!("VICTORY_UNAVAILABLE: held levels are turned off (VICTORY_HELD_LEVELS=0)");
        return;
    }
    let Some((desc, address)) = placed_levels() else {
        eprintln!("VICTORY_UNAVAILABLE: the linear layout puts the first levels in a tail");
        return;
    };
    let slot = Slot::new();
    // The first view (2D from level 2) makes the copy, held from level 2.
    slot.host.make_at(
        slot.index,
        &placed(desc, address, srv_words(UINT, 4, &[2, 1])),
    );
    let texture = crate::resource::texture_at(address, &desc).unwrap();
    let copy = crate::resource::host_copy(texture).expect("host copy");
    assert_eq!(
        copy.base, 2,
        "the host copy is held from the first level viewed"
    );
    let list = host.new_list().unwrap();
    crate::texture::upload(&list, texture, &copy.texture);
    list.close();
    host.execute(&[&list]);
    assert_eq!(
        first_word(host, texture, 0) & 0xff,
        0x12,
        "host level 0 holds title level 2"
    );

    slot.host.make_at(
        slot.index,
        &placed(desc, address, srv_words(UINT, 4, &[3, 1])),
    );
    let v = read(
        host,
        &slot,
        "Texture2D<uint4>",
        "t.Load(int3(0, 0, 0))",
        &[texture],
    );
    assert_eq!(v[0], 0x13, "2D view of title level 3");

    // 2D array view (MostDetailedMip, MipLevels, FirstArraySlice, ArraySize).
    slot.host.make_at(
        slot.index,
        &placed(desc, address, srv_words(UINT, 5, &[3, 1, 0, 1])),
    );
    let v = read(
        host,
        &slot,
        "Texture2DArray<uint4>",
        "t.Load(int4(0, 0, 0, 0))",
        &[texture],
    );
    assert_eq!(
        v[0], 0x13,
        "2D array view of title level 3 (0x15 before M3E-A)"
    );
    assert_eq!(
        crate::resource::host_copy(texture).unwrap().serial,
        copy.serial,
        "no regrow for levels the copy has"
    );
}

/// E1 (production path): a 2D array view that starts before the held copy's
/// first level asks for that level, as a 2D view does (`first_mip`), so the
/// copy is made again from it. Before M3E-A it asked for level 0.
#[test]
fn e1_a_2d_array_view_asks_for_the_levels_it_starts_at() {
    let Some(_host) = crate::host::host() else {
        eprintln!("VICTORY_UNAVAILABLE: WARP host device required");
        return;
    };
    if !crate::resource::held_only() {
        eprintln!("VICTORY_UNAVAILABLE: held levels are turned off (VICTORY_HELD_LEVELS=0)");
        return;
    }
    let Some((desc, address)) = placed_levels() else {
        eprintln!("VICTORY_UNAVAILABLE: the linear layout puts the first levels in a tail");
        return;
    };
    let slot = Slot::new();
    slot.host.make_at(
        slot.index,
        &placed(desc, address, srv_words(UINT, 4, &[2, 1])),
    );
    let texture = crate::resource::texture_at(address, &desc).unwrap();
    let held = crate::resource::host_copy(texture).expect("host copy");
    assert_eq!(held.base, 2);
    slot.host.make_at(
        slot.index,
        &placed(desc, address, srv_words(UINT, 5, &[1, 1, 0, 1])),
    );
    let now = crate::resource::host_copy(texture).expect("host copy");
    assert_ne!(now.serial, held.serial, "the copy is made again");
    assert_eq!(
        now.base, 1,
        "from the level the 2D array view starts at, not level 0"
    );
}

/// E2 (production path, numerical): shader views of a committed 2D texture
/// (three levels, two slices) at and past each documented bound. Views at
/// the bound read the subresource they name; views past it never reach
/// `CreateShaderResourceView`: each is counted for its own reason and the
/// slot reads the typed null of the title's dimension (zeros).
#[test]
fn e2_shader_views_at_and_past_their_bounds() {
    let Some(host) = crate::host::host() else {
        eprintln!("VICTORY_UNAVAILABLE: WARP host device required");
        return;
    };
    let tex = crate::resource::test_texture_2d(8, 8, 2, 3, UINT, 0);
    for slice in 0..2u32 {
        for mip in 0..3u32 {
            fill(host, tex, mip + slice * 3, 0x20 + slice * 0x10 + mip);
        }
    }
    let slot = Slot::new();
    let view = |words| View::Shader(tex as usize, Some(words));
    let arr = "Texture2DArray<uint4>";
    let load = "t.Load(int4(0, 0, 0, 0))";

    // At the bounds: the last level and the last slice.
    let before = refused();
    slot.host
        .make_at(slot.index, &view(srv_words(UINT, 5, &[2, 1, 1, 1])));
    assert_eq!(
        read(host, &slot, arr, load, &[tex])[0],
        0x32,
        "level 2 of slice 1"
    );
    slot.host
        .make_at(slot.index, &view(srv_words(UINT, 5, &[0, u32::MAX, 1, 1])));
    assert_eq!(
        read(host, &slot, arr, load, &[tex])[0],
        0x30,
        "every level of slice 1, from level 0"
    );
    let normalized = NORMALIZED.load(Relaxed);
    slot.host
        .make_at(slot.index, &view(srv_words(UINT, 5, &[1, 1, 1, u32::MAX])));
    assert_eq!(
        read(host, &slot, arr, load, &[tex])[0],
        0x31,
        "ArraySize -1: the slices from 1 on"
    );
    assert_eq!(NORMALIZED.load(Relaxed) - normalized, 1);
    assert_eq!(refused(), before, "no valid view was refused");

    // Past them: each refused for its own reason, read as zeros.
    let cases: [(&str, [u32; 10], Refusal, &str); 6] = [
        (
            "level 3 of 3",
            srv_words(UINT, 5, &[3, 1, 0, 1]),
            Refusal::Mips,
            arr,
        ),
        (
            "levels 1..4 of 3",
            srv_words(UINT, 5, &[1, 3, 0, 1]),
            Refusal::Mips,
            arr,
        ),
        (
            "slices 1..3 of 2",
            srv_words(UINT, 5, &[0, 1, 1, 2]),
            Refusal::Slices,
            arr,
        ),
        (
            "plane 1 of a one-plane format",
            srv_words(UINT, 5, &[0, 1, 0, 1, 1]),
            Refusal::Plane,
            arr,
        ),
        (
            "a 3D view of a 2D texture",
            srv_words(UINT, 8, &[0, 1]),
            Refusal::Dimension,
            "Texture3D<uint4>",
        ),
        (
            "a cube view of two slices",
            srv_words(UINT, 9, &[0, 1]),
            Refusal::Dimension,
            "TextureCube<float4>",
        ),
    ];
    for (what, words, why, decl) in cases {
        let before = refused();
        slot.host.make_at(slot.index, &view(words));
        assert_eq!(delta(before, why), 1, "{what}: refused for {why:?}");
        let expr = if decl.starts_with("TextureCube") {
            "t.SampleLevel(s, float3(1, 0, 0), 0)"
        } else if decl.starts_with("Texture3D") {
            "t.Load(int4(0, 0, 0, 0))"
        } else {
            load
        };
        assert_eq!(
            read(host, &slot, decl, expr, &[tex]),
            [0; 4],
            "{what}: the slot reads the typed null"
        );
    }
    crate::m3dr_tests::release_com(tex);
}

/// E2 (production path): unordered access views past their bounds are
/// refused (their null is made instead); views at them are made.
#[test]
fn e2_unordered_views_at_and_past_their_bounds() {
    let Some(host) = crate::host::host() else {
        eprintln!("VICTORY_UNAVAILABLE: WARP host device required");
        return;
    };
    const ALLOW_UNORDERED: u32 = 4;
    let tex = crate::resource::test_texture_2d(8, 8, 2, 3, 42, ALLOW_UNORDERED); // R32_UINT
    let vol =
        crate::resource::test_texture(4, 8, 8, 8, 3, 42, ALLOW_UNORDERED, 1).expect("3D texture");
    let slot = Slot::new();
    let uav = |r: This, dimension: u32, fields: &[u32]| {
        let mut w = [0u32; 10];
        w[0] = 42;
        w[1] = dimension;
        w[2..2 + fields.len()].copy_from_slice(fields);
        View::Unordered(r as usize, 0, Some(w))
    };
    // (UAV words: format, dimension, then the dimension's fields.)
    let ok: [(&str, View); 3] = [
        ("level 2, slice 1", uav(tex, 5, &[2, 1, 1, 0])),
        ("level 2 of 3D: slices 0..2", uav(vol, 8, &[2, 0, 2])),
        (
            "level 1 of 3D: WSize -1 from 3",
            uav(vol, 8, &[1, 3, u32::MAX]),
        ),
    ];
    for (what, v) in ok {
        let before = refused();
        slot.host.make_at(slot.index, &v);
        assert_eq!(refused(), before, "{what}: made");
    }
    let bad: [(&str, View, Refusal); 4] = [
        ("level 3 of 3", uav(tex, 4, &[3, 0]), Refusal::Mips),
        (
            "slices 1..3 of 2",
            uav(tex, 5, &[0, 1, 2, 0]),
            Refusal::Slices,
        ),
        (
            "level 2 of 3D: slices 1..3 of 2",
            uav(vol, 8, &[2, 1, 2]),
            Refusal::Depth,
        ),
        (
            "a 3D view of a 2D texture",
            uav(tex, 8, &[0, 0, 1]),
            Refusal::Dimension,
        ),
    ];
    for (what, v, why) in bad {
        let before = refused();
        slot.host.make_at(slot.index, &v);
        assert_eq!(delta(before, why), 1, "{what}: refused for {why:?}");
        assert!(
            matches!(null_kind(&v), NullKind::Unordered(_)),
            "{what}: a null UAV"
        );
    }
    // SAFETY: a plain query.
    assert!(unsafe { host.device.GetDeviceRemovedReason() }.is_ok());
    crate::m3dr_tests::release_com(vol);
    crate::m3dr_tests::release_com(tex);
}

/// E2 (production path, numerical): `Host::rtv` makes a view at its bound
/// and a null view past it (a clear through it changes nothing); `Host::dsv`
/// refuses a view past its bound (no depth view: D3D12 has no null one).
#[test]
fn e2_target_and_depth_views_at_and_past_their_bounds() {
    let Some(host) = crate::host::host() else {
        eprintln!("VICTORY_UNAVAILABLE: WARP host device required");
        return;
    };
    const ALLOW_TARGET: u32 = 1;
    let tex = crate::resource::test_texture_2d(8, 8, 1, 2, 28, ALLOW_TARGET);
    fill(host, tex, 1, 0x0102_0304);
    let copy = crate::resource::host_copy(tex).unwrap();
    let rtv = |mip| D3D12_RENDER_TARGET_VIEW_DESC {
        Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT(28),
        ViewDimension: D3D12_RTV_DIMENSION_TEXTURE2D,
        Anonymous: D3D12_RENDER_TARGET_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_RTV {
                MipSlice: mip,
                PlaneSlice: 0,
            },
        },
    };
    let clear = |desc: D3D12_RENDER_TARGET_VIEW_DESC, colour: [f32; 4]| -> bool {
        let Some(at) = host.rtv(Some(&copy.texture), Some(&desc)) else {
            return false;
        };
        let list = host.new_list().unwrap();
        crate::list::ensure_state(&list, tex, RENDER_TARGET);
        // SAFETY: an open list and a fresh view.
        unsafe { list.list.ClearRenderTargetView(at, &colour, None) };
        list.close();
        host.execute(&[&list]);
        true
    };
    let before = refused();
    assert!(clear(rtv(1), [1.0, 0.0, 0.0, 1.0]), "level 1 of 2");
    assert_eq!(refused(), before);
    assert_eq!(
        first_word(host, tex, 1),
        0xff00_00ff,
        "level 1 cleared through the view at the bound"
    );
    assert!(
        !clear(rtv(2), [0.0, 1.0, 0.0, 1.0]),
        "level 2 of 2: no view, so no clear"
    );
    assert_eq!(delta(before, Refusal::Mips), 1, "level 2 of 2 refused");
    assert_eq!(first_word(host, tex, 1), 0xff00_00ff, "level 1 untouched");

    let depth = crate::resource::test_texture_2d(8, 8, 1, 2, 40, 2); // D32_FLOAT, ALLOW_DEPTH_STENCIL
    let dcopy = crate::resource::host_copy(depth).unwrap();
    // SAFETY: a live texture.
    let format = unsafe { dcopy.texture.GetDesc() }.Format;
    let dsv = |dimension, mip| D3D12_DEPTH_STENCIL_VIEW_DESC {
        Format: if format.0 == 39 {
            windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT(40)
        } else {
            format
        },
        ViewDimension: dimension,
        Flags: D3D12_DSV_FLAG_NONE,
        Anonymous: D3D12_DEPTH_STENCIL_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_DSV { MipSlice: mip },
        },
    };
    let before = refused();
    assert!(
        host.dsv(&dcopy.texture, Some(&dsv(D3D12_DSV_DIMENSION_TEXTURE2D, 1)))
            .is_some(),
        "level 1 of 2"
    );
    assert!(
        host.dsv(&dcopy.texture, Some(&dsv(D3D12_DSV_DIMENSION_TEXTURE2D, 2)))
            .is_none(),
        "level 2 of 2"
    );
    assert_eq!(delta(before, Refusal::Mips), 1);
    assert!(
        host.dsv(
            &dcopy.texture,
            Some(&dsv(D3D12_DSV_DIMENSION_TEXTURE2DMS, 0))
        )
        .is_none(),
        "multisampled view of one sample"
    );
    assert_eq!(delta(before, Refusal::Dimension), 1);
    // The whole-texture view: made of a typed copy; of a typeless one (a
    // depth texture shaders read) refused, as D3D12 needs a format for it.
    let typed = format.0 != 39;
    assert_eq!(
        host.dsv(&dcopy.texture, None).is_some(),
        typed,
        "the whole-texture view of format {}",
        format.0
    );
    assert_eq!(delta(before, Refusal::Typeless), u64::from(!typed));
    // SAFETY: a plain query.
    assert!(unsafe { host.device.GetDeviceRemovedReason() }.is_ok());
    crate::m3dr_tests::release_com(depth);
    crate::m3dr_tests::release_com(tex);
}

/// E4 (production path): the null a refused shader view gets has the title
/// view's dimension and, for typed colour formats, its format; a view of the
/// whole texture (no description) gets the dimension D3D12 gives that view.
/// Each is made through `make_at` and read as zeros by a shader that
/// declares that dimension.
#[test]
fn e4_typed_null_views_follow_the_declared_dimension() {
    let Some(host) = crate::host::host() else {
        eprintln!("VICTORY_UNAVAILABLE: WARP host device required");
        return;
    };
    let dimension = |v: &View| match null_kind(v) {
        NullKind::Texture(d) => (d.ViewDimension, d.Format.0 as u32),
        _ => panic!("not a texture null"),
    };
    let slot = Slot::new();
    // Refused described views (a level past the texture), per dimension.
    let line = crate::resource::test_texture(2, 16, 1, 1, 1, UINT, 0, 1).expect("1D");
    let lines = crate::resource::test_texture(2, 16, 1, 3, 1, UINT, 0, 1).expect("1D array");
    let vol = crate::resource::test_texture(4, 8, 8, 4, 1, UINT, 0, 1).expect("3D");
    let cube = crate::resource::test_texture_2d(8, 8, 6, 1, 28, 0); // RGBA8_UNORM: cubes are sampled
    let cases: [(This, [u32; 10], D3D12_SRV_DIMENSION, &str, &str); 4] = [
        (
            line,
            srv_words(UINT, 2, &[1, 1]),
            D3D12_SRV_DIMENSION_TEXTURE1D,
            "Texture1D<uint4>",
            "t.Load(int2(0, 0))",
        ),
        (
            lines,
            srv_words(UINT, 3, &[1, 1, 0, 1]),
            D3D12_SRV_DIMENSION_TEXTURE1DARRAY,
            "Texture1DArray<uint4>",
            "t.Load(int3(0, 0, 0))",
        ),
        (
            vol,
            srv_words(UINT, 8, &[1, 1]),
            D3D12_SRV_DIMENSION_TEXTURE3D,
            "Texture3D<uint4>",
            "t.Load(int4(0, 0, 0, 0))",
        ),
        (
            cube,
            srv_words(28, 9, &[1, 1]),
            D3D12_SRV_DIMENSION_TEXTURECUBE,
            "TextureCube<float4>",
            "t.SampleLevel(s, float3(1, 0, 0), 0)",
        ),
    ];
    for (r, words, dim, decl, expr) in cases {
        let v = View::Shader(r as usize, Some(words));
        let before = refused();
        slot.host.make_at(slot.index, &v);
        assert_eq!(delta(before, Refusal::Mips), 1, "{decl}: refused");
        assert_eq!(
            dimension(&v),
            (dim, words[0]),
            "{decl}: the null keeps the dimension and the title's typed format"
        );
        assert_eq!(read(host, &slot, decl, expr, &[r]), [0; 4], "{decl}: zeros");
    }
    // A whole-texture view the host cannot make (a typeless 3D texture):
    // the null is 3D, in RGBA8 (the typeless format is no view format).
    let typeless = crate::resource::test_texture(4, 8, 8, 4, 1, 39, 0, 1).expect("typeless 3D");
    let whole = View::Shader(typeless as usize, None);
    assert_eq!(
        dimension(&whole),
        (D3D12_SRV_DIMENSION_TEXTURE3D, 28),
        "whole-texture null of a 3D texture"
    );
    slot.host.make_at(slot.index, &whole);
    assert_eq!(
        read(
            host,
            &slot,
            "Texture3D<float4>",
            "t.Load(int4(0, 0, 0, 0))",
            &[]
        ),
        [0; 4]
    );
    // The default view of a texture of several slices is a 2D array, never a cube.
    assert_eq!(
        dimension(&View::Shader(cube as usize, None)).0,
        D3D12_SRV_DIMENSION_TEXTURE2DARRAY
    );
    // A description of no texture dimension (a buffer, or unknown): the RGBA8 2D null of an unknown slot.
    assert!(null_srv_desc(&srv_words(UINT, 0, &[])).is_none());
    for r in [typeless, cube, vol, lines, line] {
        crate::m3dr_tests::release_com(r);
    }
}
