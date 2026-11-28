//! (M3E-V) Integrated synthetic graphics fixtures on WARP.
//!
//! Each fixture chains the production pieces end to end:
//! - title resource creation (`resource::test_texture*`, the title's
//!   `CreateCommittedResource` path);
//! - per-subresource uploads through the production state tracker
//!   (`list::ensure_subresource_state`, M3D);
//! - shader and unordered views made by `HostHeap::make_at` (M3E-A
//!   validation, M3E-B format normalization and refusal);
//! - console samplers made by `HostHeap::make_at` (M3E-C);
//! - an original compute shader, and readback.
//!
//! Expected values are derived by hand from the synthetic texels and the
//! documented D3D12 rules (UNORM n/255, sRGB per IEC 61966-2-1, point texel
//! selection, linear weights). Exact unless a tolerance is stated.

use std::sync::atomic::Ordering::Relaxed;

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::s;

use super::super::View;
use super::super::views::{REFUSED, Refusal};
use super::HostHeap;
use crate::object::This;

const UNORM: u32 = 28; // R8G8B8A8_UNORM
const RGBA8_TYPELESS: u32 = 27;
const SRGB: u32 = 29; // R8G8B8A8_UNORM_SRGB
const R32F: u32 = 41;
const R32_TYPELESS: u32 = 39;
const SHADER_READ: u32 = 0x40;
const UNORDERED: u32 = 0x8;
const COPY_DEST: u32 = 0x400;

/// A host view heap (one dynamic slot) and a host sampler heap.
pub(crate) struct Heaps {
    views_obj: This,
    samplers_obj: This,
    pub(crate) views: &'static HostHeap,
    pub(crate) samplers: &'static HostHeap,
    pub(crate) view: u32,
}

impl Heaps {
    pub(crate) fn new() -> Heaps {
        let views_obj = crate::descriptor::test_shader_visible_heap(false, 64);
        let samplers_obj = crate::descriptor::test_shader_visible_heap(true, 8);
        let views = crate::descriptor::heap(views_obj)
            .host()
            .expect("host view heap");
        let samplers = crate::descriptor::heap(samplers_obj)
            .host()
            .expect("host sampler heap");
        let view = views.dynamic(1).expect("a dynamic slot");
        Heaps {
            views_obj,
            samplers_obj,
            views,
            samplers,
            view,
        }
    }
}

impl Drop for Heaps {
    fn drop(&mut self) {
        self.views.release(self.view, 1);
        crate::m3dr_tests::release_com(self.samplers_obj);
        crate::m3dr_tests::release_com(self.views_obj);
    }
}

/// Uploads subresource `sub` of `tex`, texel (x, y) as `texel(x, y)` (its
/// bytes), through the production tracker.
pub(crate) fn upload(
    host: &crate::host::Host,
    tex: This,
    sub: u32,
    texel: &dyn Fn(u32, u32) -> Vec<u8>,
) {
    let copy = crate::resource::host_copy(tex).expect("host copy");
    // SAFETY: plain queries; the upload buffer spans the footprint; an open list.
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
        for y in 0..rows {
            let mut row = at.add(y as usize * fp.Footprint.RowPitch as usize);
            for x in 0..fp.Footprint.Width {
                let b = texel(x, y);
                std::ptr::copy_nonoverlapping(b.as_ptr(), row, b.len());
                row = row.add(b.len());
            }
        }
        let list = host.new_list().unwrap();
        crate::list::ensure_subresource_state(&list, tex, sub, COPY_DEST);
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

/// Runs `body` (HLSL statements writing `o`, a `RWByteAddressBuffer`) with
/// `t0` declared `decl` from `view` (made by `make_at`), `s0` declared
/// `kind` from `sampler` (made by `make_at`, if any), and returns the first
/// `words` words of `o`. `textures` are moved to `state` first through the
/// production tracker.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run(
    host: &crate::host::Host,
    heaps: &Heaps,
    decl: &str,
    view: &View,
    kind: &str,
    sampler: Option<&View>,
    body: &str,
    words: usize,
    textures: &[(This, u32)],
) -> Vec<u32> {
    heaps.views.make_at(heaps.view, view);
    if let Some(s) = sampler {
        heaps.samplers.make_at(0, s);
    }
    // SAFETY: a plain query.
    assert!(
        unsafe { host.device.GetDeviceRemovedReason() }.is_ok(),
        "device removed making the descriptors"
    );
    let hlsl = format!(
        "{decl} t : register(t0);\n{kind} s : register(s0);\nRWByteAddressBuffer o : register(u0);\n\
         [RootSignature(\"DescriptorTable(SRV(t0)), DescriptorTable(Sampler(s0)), UAV(u0)\")]\n\
         [numthreads(1, 1, 1)]\nvoid main() {{\n{body}\n}}\n"
    );
    let code = crate::fixture::compile(&hlsl, s!("main"), s!("cs_5_1"));
    let bytes = (words * 4).max(256) as u64;
    let out = host.uav_buffer(bytes).expect("output");
    let back = host.read_back_buffer(bytes).expect("readback");
    // SAFETY: plain object creation; an open list and live objects.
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
        list.note_descriptor_gate(heaps.views.gate());
        list.note_descriptor_gate(heaps.samplers.gate());
        for &(t, state) in textures {
            crate::list::ensure_state(&list, t, state);
        }
        list.list.SetDescriptorHeaps(&[
            Some(heaps.views.heap.clone()),
            Some(heaps.samplers.heap.clone()),
        ]);
        list.list.SetComputeRootSignature(&root);
        list.list.SetPipelineState(&pso);
        list.list
            .SetComputeRootDescriptorTable(0, heaps.views.gpu_handle(heaps.view));
        list.list
            .SetComputeRootDescriptorTable(1, heaps.samplers.gpu_handle(0));
        list.list
            .SetComputeRootUnorderedAccessView(2, out.GetGPUVirtualAddress());
        list.list.Dispatch(1, 1, 1);
        list.list.ResourceBarrier(&[crate::host::transition(
            &out,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
        )]);
        list.list
            .CopyBufferRegion(&back, 0, &out, 0, (words * 4) as u64);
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
        let v = (0..words)
            .map(|i| mapped.cast::<u32>().add(i).read())
            .collect();
        back.Unmap(0, None);
        v
    }
}

/// Title SRV words: format, dimension, default mapping, then the fields.
pub(crate) fn srv(format: u32, dimension: u32, fields: &[u32]) -> [u32; 10] {
    let mut w = [0u32; 10];
    (w[0], w[1], w[2]) = (format, dimension, D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING);
    w[4..4 + fields.len()].copy_from_slice(fields);
    w
}

/// A console sampler (27 words): mag and min, mip filter, address mode.
pub(crate) fn console(filter: u32, mip: u32, address: u32) -> View {
    let mut w = [0u32; 27];
    (w[1], w[2], w[3]) = (filter, filter, mip);
    w[6..9].copy_from_slice(&[address; 3]);
    w[10] = 1000.0f32.to_bits();
    View::ConsoleSampler(w)
}

fn floats(words: &[u32]) -> Vec<f32> {
    words.iter().map(|&w| f32::from_bits(w)).collect()
}

fn close(got: &[f32], want: &[f32], tolerance: f32, what: &str) {
    assert_eq!(got.len(), want.len(), "{what}");
    for (i, (g, w)) in got.iter().zip(want).enumerate() {
        assert!(
            (g - w).abs() <= tolerance,
            "{what}, value {i}: got {g}, want {w} (±{tolerance})"
        );
    }
}

/// sRGB to linear, IEC 61966-2-1.
fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// The RGBA8 texel the fixtures write at (x, y) of subresource `sub`.
fn rgba(sub: u32, x: u32, y: u32) -> [u8; 4] {
    [
        (sub * 40 + x * 8) as u8,
        (y * 16 + 4) as u8,
        (200 - sub * 30) as u8,
        255,
    ]
}

/// I1 (complete production path): a 2-slice, 3-level RGBA8_UNORM texture,
/// every subresource uploaded through the per-subresource tracker; a 2D
/// array view **in the typeless format of its family** (normalized to
/// UNORM by M3E-B-R) of level 1 of slice 1, made by `make_at`; console
/// samplers (point/wrap, linear/clamp) made by `make_at`. Expected: point
/// reads the texel's bytes / 255; wrap at u = 1.125 lands on texel 0 of a
/// 4-wide level; linear between texels 0 and 1 is their mean.
#[test]
pub(super) fn v1_array_level_typeless_view_and_samplers_end_to_end() {
    let Some(host) = crate::host::host() else {
        eprintln!("VICTORY_UNAVAILABLE: WARP host device required");
        return;
    };
    let tex = crate::resource::test_texture_2d(8, 8, 2, 3, UNORM, 0);
    for slice in 0..2u32 {
        for mip in 0..3u32 {
            let sub = mip + slice * 3;
            upload(host, tex, sub, &|x, y| rgba(sub, x, y).to_vec());
        }
    }
    let heaps = Heaps::new();
    let before = std::array::from_fn::<u64, 7, _>(|i| REFUSED[i].load(Relaxed));
    // Level 1 (4x4) of slice 1 = subresource 4.
    let view = View::Shader(tex as usize, Some(srv(RGBA8_TYPELESS, 5, &[1, 1, 1, 1])));
    let body = "float4 a = t.SampleLevel(s, float3(0.125, 0.125, 0), 0);\n\
                float4 b = t.SampleLevel(s, float3(1.125, 0.125, 0), 0);\n\
                o.Store4(0, asuint(a)); o.Store4(16, asuint(b));";
    let got = floats(&run(
        host,
        &heaps,
        "Texture2DArray<float4>",
        &view,
        "SamplerState",
        Some(&console(0, 1, 1)),
        body,
        8,
        &[(tex, SHADER_READ)],
    ));
    let t = |x, y| rgba(4, x, y).map(|b| f32::from(b) / 255.0);
    let want: Vec<f32> = [t(0, 0), t(0, 0)].concat();
    close(&got, &want, 0.0, "point sampling, wrap, level 1 of slice 1");
    // Linear, clamp, half way between texels 0 and 1 of row 0 (u = 0.25).
    let body = "o.Store4(0, asuint(t.SampleLevel(s, float3(0.25, 0.125, 0), 0)));";
    let got = floats(&run(
        host,
        &heaps,
        "Texture2DArray<float4>",
        &view,
        "SamplerState",
        Some(&console(1, 1, 3)),
        body,
        4,
        &[(tex, SHADER_READ)],
    ));
    let (a, b) = (t(0, 0), t(1, 0));
    let want: Vec<f32> = (0..4).map(|i| (a[i] + b[i]) / 2.0).collect();
    close(
        &got,
        &want,
        1.0 / 256.0 + 1e-5,
        "linear between texels 0 and 1",
    );
    assert_eq!(
        std::array::from_fn::<u64, 7, _>(|i| REFUSED[i].load(Relaxed)),
        before,
        "nothing refused"
    );
    crate::m3dr_tests::release_com(tex);
}

/// V2 / TD-M3EB-2 (complete production path): a normalized-format view
/// made by `HostHeap::make_at` is the descriptor that is read. R32_FLOAT
/// texels read through an `R32_TYPELESS` view and RGBA8_UNORM texels
/// through an `R8G8B8A8_TYPELESS` view return their values; the same
/// texture viewed in a typeless format of another family is refused
/// (counted) and reads the typed null (zeros).
#[test]
pub(super) fn v2_normalized_format_views_read_through_the_production_descriptor() {
    let Some(host) = crate::host::host() else {
        eprintln!("VICTORY_UNAVAILABLE: WARP host device required");
        return;
    };
    let heaps = Heaps::new();
    let values = [1.5f32, -3.25, 0.5, 1024.0];
    let r32 = crate::resource::test_texture_2d(4, 1, 1, 1, R32F, 0);
    upload(host, r32, 0, &|x, _| {
        values[x as usize].to_le_bytes().to_vec()
    });
    let loads = "for (uint i = 0; i < 4; i++) o.Store(i * 4, asuint(t.Load(int3(i, 0, 0)).x));";
    let before = REFUSED[Refusal::Format as usize].load(Relaxed);
    let got = floats(&run(
        host,
        &heaps,
        "Texture2D<float4>",
        &View::Shader(r32 as usize, Some(srv(R32_TYPELESS, 4, &[0, 1]))),
        "SamplerState",
        None,
        loads,
        4,
        &[(r32, SHADER_READ)],
    ));
    close(&got, &values, 0.0, "R32_TYPELESS view of R32_FLOAT");
    assert_eq!(
        REFUSED[Refusal::Format as usize].load(Relaxed),
        before,
        "a normalized view is not refused"
    );

    let rgba8 = crate::resource::test_texture_2d(4, 1, 1, 1, UNORM, 0);
    upload(host, rgba8, 0, &|x, _| {
        vec![(x * 60) as u8, 128, 255, (x * 80) as u8]
    });
    let got = floats(&run(
        host,
        &heaps,
        "Texture2D<float4>",
        &View::Shader(rgba8 as usize, Some(srv(RGBA8_TYPELESS, 4, &[0, 1]))),
        "SamplerState",
        None,
        loads,
        4,
        &[(rgba8, SHADER_READ)],
    ));
    close(
        &got,
        &[0.0, 60.0 / 255.0, 120.0 / 255.0, 180.0 / 255.0],
        0.0,
        "R8G8B8A8_TYPELESS view of R8G8B8A8_UNORM (red)",
    );
    assert_eq!(REFUSED[Refusal::Format as usize].load(Relaxed), before);

    // Control: a typeless format of another family is refused and reads zeros.
    let got = run(
        host,
        &heaps,
        "Texture2D<float4>",
        &View::Shader(rgba8 as usize, Some(srv(R32_TYPELESS, 4, &[0, 1]))),
        "SamplerState",
        None,
        loads,
        4,
        &[(rgba8, SHADER_READ)],
    );
    assert_eq!(
        got,
        vec![0; 4],
        "cross-family typeless view: the typed null"
    );
    assert_eq!(
        REFUSED[Refusal::Format as usize].load(Relaxed) - before,
        1,
        "and counted"
    );
    crate::m3dr_tests::release_com(rgba8);
    crate::m3dr_tests::release_com(r32);
}

/// I2 (complete production path): an sRGB view of an RGBA8_UNORM texture
/// (a relaxed cast M3E-B keeps), made by `make_at`, sampled through a
/// point console sampler: each colour channel is decoded per IEC
/// 61966-2-1, alpha is not.
#[test]
pub(super) fn v1_srgb_view_of_a_unorm_texture_decodes() {
    let Some(host) = crate::host::host() else {
        eprintln!("VICTORY_UNAVAILABLE: WARP host device required");
        return;
    };
    let heaps = Heaps::new();
    let tex = crate::resource::test_texture_2d(2, 1, 1, 1, UNORM, 0);
    upload(host, tex, 0, &|_, _| vec![128, 64, 255, 128]);
    let body = "o.Store4(0, asuint(t.SampleLevel(s, float2(0.25, 0.5), 0)));";
    let got = floats(&run(
        host,
        &heaps,
        "Texture2D<float4>",
        &View::Shader(tex as usize, Some(srv(SRGB, 4, &[0, 1]))),
        "SamplerState",
        Some(&console(0, 1, 3)),
        body,
        4,
        &[(tex, SHADER_READ)],
    ));
    let want = [
        srgb_to_linear(128.0 / 255.0),
        srgb_to_linear(64.0 / 255.0),
        1.0,
        128.0 / 255.0,
    ];
    // D3D12 allows sRGB conversions a small error (0.6 ULP of 8 bits after conversion); 1e-3 covers it.
    close(&got, &want, 1e-3, "sRGB view");
    let unorm = floats(&run(
        host,
        &heaps,
        "Texture2D<float4>",
        &View::Shader(tex as usize, Some(srv(UNORM, 4, &[0, 1]))),
        "SamplerState",
        Some(&console(0, 1, 3)),
        body,
        4,
        &[(tex, SHADER_READ)],
    ));
    close(
        &unorm,
        &[128.0 / 255.0, 64.0 / 255.0, 1.0, 128.0 / 255.0],
        0.0,
        "the same texels as UNORM",
    );
    crate::m3dr_tests::release_com(tex);
}

/// I3 (complete production path): a compute shader writes level 1 of an
/// R32_FLOAT texture through a UAV made by `make_at`; the production
/// tracker moves the texture from unordered access to shader reading; an
/// SRV of level 1 made by `make_at`, read through a point console sampler,
/// returns what was written.
#[test]
pub(super) fn v1_uav_write_then_srv_read_of_one_level() {
    let Some(host) = crate::host::host() else {
        eprintln!("VICTORY_UNAVAILABLE: WARP host device required");
        return;
    };
    const ALLOW_UNORDERED: u32 = 4;
    let heaps = Heaps::new();
    let tex = crate::resource::test_texture_2d(8, 8, 1, 2, R32F, ALLOW_UNORDERED);
    // Level 1 (4x4) written by a shader: texel (x, y) = 10 y + x + 0.5.
    let mut uw = [0u32; 10];
    (uw[0], uw[1], uw[2]) = (R32F, 4, 1); // TEXTURE2D, MipSlice 1
    heaps
        .views
        .make_at(heaps.view, &View::Unordered(tex as usize, 0, Some(uw)));
    let write = "RWTexture2D<float> u : register(u0);\n\
        [RootSignature(\"DescriptorTable(UAV(u0))\")]\n\
        [numthreads(4, 4, 1)]\nvoid main(uint3 id : SV_DispatchThreadID) { u[id.xy] = 10.0 * id.y + id.x + 0.5; }\n";
    let code = crate::fixture::compile(write, s!("main"), s!("cs_5_1"));
    // SAFETY: plain object creation; an open list and live objects.
    unsafe {
        let root: ID3D12RootSignature = host.device.CreateRootSignature(0, &code).unwrap();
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
            .unwrap();
        let list = host.new_list().unwrap();
        list.note_descriptor_gate(heaps.views.gate());
        crate::list::ensure_state(&list, tex, UNORDERED);
        list.list
            .SetDescriptorHeaps(&[Some(heaps.views.heap.clone())]);
        list.list.SetComputeRootSignature(&root);
        list.list.SetPipelineState(&pso);
        list.list
            .SetComputeRootDescriptorTable(0, heaps.views.gpu_handle(heaps.view));
        list.list.Dispatch(1, 1, 1);
        list.keep(&root);
        list.keep(&pso);
        list.close();
        host.execute(&[&list]);
    }
    let body = "for (uint y = 0; y < 4; y++) for (uint x = 0; x < 4; x++)\n\
        o.Store((y * 4 + x) * 4, asuint(t.SampleLevel(s, float2((x + 0.5) / 4, (y + 0.5) / 4), 0).x));";
    let got = floats(&run(
        host,
        &heaps,
        "Texture2D<float4>",
        &View::Shader(tex as usize, Some(srv(R32F, 4, &[1, 1]))),
        "SamplerState",
        Some(&console(0, 1, 3)),
        body,
        16,
        &[(tex, SHADER_READ)],
    ));
    let want: Vec<f32> = (0..16)
        .map(|i| 10.0 * (i / 4) as f32 + (i % 4) as f32 + 0.5)
        .collect();
    close(
        &got,
        &want,
        0.0,
        "level 1 written by the shader, read through the SRV",
    );
    let copy = crate::resource::host_copy(tex).unwrap();
    assert_eq!(
        copy.subresource_states.lock().unwrap().uniform(),
        Some(SHADER_READ),
        "the tracker ends in shader reading"
    );
    crate::m3dr_tests::release_com(tex);
}

/// Process private bytes (`GetProcessMemoryInfo`).
fn private_bytes() -> u64 {
    #[repr(C)]
    #[derive(Default)]
    struct Counters {
        cb: u32,
        faults: u32,
        sizes: [usize; 8],
        private: usize,
    }
    #[link(name = "psapi")]
    unsafe extern "system" {
        fn K32GetProcessMemoryInfo(process: isize, counters: *mut Counters, cb: u32) -> i32;
    }
    let mut c = Counters {
        cb: size_of::<Counters>() as u32,
        ..Default::default()
    };
    // SAFETY: a plain query of this process.
    if unsafe { K32GetProcessMemoryInfo(-1, &mut c, c.cb) } != 0 {
        c.private as u64
    } else {
        0
    }
}

/// V3 (complete production path, bounded): 200 rounds of create texture →
/// upload → view and sampler by `make_at` → sample → read back → release,
/// in a child process under an independent 300 s watchdog. Every round's
/// value is checked; the device stays healthy; no view is refused and no
/// sampler normalized; private bytes after round 200 stay within 64 MiB of
/// round 50 (after warm-up and once delayed retirement has caught up). A
/// bounded run: no claim of indefinite stability.
#[test]
fn v3_bounded_create_use_release_cycles() {
    const CHILD: &str = "M3EV_STABILITY_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let name = std::thread::current().name().unwrap().to_owned();
        // The child's output is captured, not inherited: its own libtest
        // status lines would otherwise interleave with this harness's.
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([&name, "--exact", "--nocapture", "--test-threads=1"])
            .env(CHILD, "1")
            .env("VICTORY_D3D12_WARP", "1")
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("spawn the stability child");
        let drain = |mut pipe: Box<dyn std::io::Read + Send>| {
            std::thread::spawn(move || {
                let mut text = String::new();
                let _ = pipe.read_to_string(&mut text);
                text
            })
        };
        let out = drain(Box::new(child.stdout.take().unwrap()));
        let err = drain(Box::new(child.stderr.take().unwrap()));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(300);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if std::time::Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("WATCHDOG: the stability child ran past 300 s");
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        let (out, err) = (out.join().unwrap(), err.join().unwrap());
        for line in out
            .lines()
            .filter(|l| l.contains("M3EV_STABILITY") || l.contains("VICTORY_UNAVAILABLE"))
        {
            println!(
                "{}",
                &line[line
                    .find("M3EV_STABILITY")
                    .or(line.find("VICTORY_UNAVAILABLE"))
                    .unwrap()..]
            );
        }
        assert!(
            status.success(),
            "stability child: {status}
{out}
{err}"
        );
        return;
    }
    let Some(host) = crate::host::host() else {
        println!("VICTORY_UNAVAILABLE: WARP host device required");
        return;
    };
    let heaps = Heaps::new();
    let refused = || std::array::from_fn::<u64, 7, _>(|i| REFUSED[i].load(Relaxed));
    let normalized =
        || std::array::from_fn::<u64, 5, _>(|i| crate::sampler::NORMALIZED[i].load(Relaxed));
    let (r0, n0) = (refused(), normalized());
    let (mut at_50, mut peak) = (0u64, 0u64);
    let started = std::time::Instant::now();
    for round in 0..200u32 {
        let tex = crate::resource::test_texture_2d(16, 16, 1, 2, UNORM, 0);
        let v = (round % 250) as u8;
        upload(host, tex, 1, &|_, _| vec![v, 255 - v, 7, 255]);
        let view = View::Shader(tex as usize, Some(srv(UNORM, 4, &[1, 1])));
        let body = "o.Store4(0, asuint(t.SampleLevel(s, float2(0.5, 0.5), 0)));";
        let got = floats(&run(
            host,
            &heaps,
            "Texture2D<float4>",
            &view,
            "SamplerState",
            Some(&console(0, 1, 3)),
            body,
            4,
            &[(tex, SHADER_READ)],
        ));
        let want = [
            f32::from(v) / 255.0,
            f32::from(255 - v) / 255.0,
            7.0 / 255.0,
            1.0,
        ];
        close(&got, &want, 0.0, &format!("round {round}"));
        crate::m3dr_tests::release_com(tex);
        let p = private_bytes();
        peak = peak.max(p);
        if round == 49 {
            at_50 = p;
        }
    }
    let at_200 = private_bytes();
    println!(
        "M3EV_STABILITY rounds=200 seconds={:.2} private_mib_round50={:.1} private_mib_round200={:.1} peak_mib={:.1}",
        started.elapsed().as_secs_f64(),
        at_50 as f64 / 1048576.0,
        at_200 as f64 / 1048576.0,
        peak as f64 / 1048576.0
    );
    assert_eq!(refused(), r0, "no view refused");
    assert_eq!(normalized(), n0, "no sampler normalized");
    // SAFETY: a plain query.
    assert!(unsafe { host.device.GetDeviceRemovedReason() }.is_ok());
    assert!(
        at_200 <= at_50 + (64 << 20),
        "private bytes grew {} MiB from round 50 to 200",
        (at_200 - at_50) >> 20
    );
}
