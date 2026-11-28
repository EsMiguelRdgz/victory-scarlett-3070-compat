//! M3E-A: descriptor creation and view translation cost (review tool).
//!
//! Not compiled by default. To run it, copy this file to
//! `crates/victory-gpu/src/descriptor/m3ea_bench.rs`, append
//! `#[cfg(all(test, windows))] #[path = "m3ea_bench.rs"] mod m3ea_bench;` to
//! `crates/victory-gpu/src/descriptor/host.rs`, then in PowerShell:
//!
//! ```powershell
//! $env:VICTORY_D3D12_WARP = '1'
//! $env:VICTORY_BENCH_JSONL = "$PWD\target\m3ea-bench\run.jsonl"
//! cargo +1.98.1 test --release --locked -p victory-gpu --lib m3ea_bench -- --ignored --nocapture --test-threads=1
//! ```
//!
//! It uses only what the integrated baseline (`6303eff`) has as well:
//! `HostHeap::make_at` for shader and unordered views and `Host::rtv` /
//! `Host::dsv` with their results ignored, so the same file measures both.
//! `refused_*` cases make views past their texture: on the baseline those
//! reach `Create*View` unchecked (WARP survives them), on M3E-A they are
//! refused and the slot gets its typed null.

use std::time::Instant;

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

use super::super::View;

fn emit(line: String) {
    println!("[M3E-A-BENCH] {line}");
    if let Ok(path) = std::env::var("VICTORY_BENCH_JSONL") {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(f, "{line}");
        }
    }
}

fn stats(label: &str, rep: usize, mut ns: Vec<u64>) {
    ns.sort_unstable();
    let p = |q: f64| ns[((ns.len() - 1) as f64 * q) as usize] as f64 / 1e3;
    let tag = std::env::var("VICTORY_BENCH_TAG").unwrap_or_default();
    emit(format!(
        "{{\"tag\":\"{tag}\",\"label\":\"{label}\",\"rep\":{rep},\"n\":{},\"p50_us\":{:.3},\"p95_us\":{:.3},\"p99_us\":{:.3}}}",
        ns.len(),
        p(0.5),
        p(0.95),
        p(0.99)
    ));
}

fn time(n: usize, mut f: impl FnMut(usize)) -> Vec<u64> {
    for i in 0..n / 10 {
        f(i);
    }
    (0..n)
        .map(|i| {
            let t0 = Instant::now();
            f(i);
            t0.elapsed().as_nanos() as u64
        })
        .collect()
}

fn words(format: u32, dimension: u32, fields: &[u32]) -> [u32; 10] {
    let mut w = [0u32; 10];
    w[0] = format;
    w[1] = dimension;
    w[2] = D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING;
    w[4..4 + fields.len()].copy_from_slice(fields);
    w
}

#[test]
#[ignore]
fn m3ea_bench_view_creation() {
    if !crate::perf_audit::run_with_watchdog(900) {
        return;
    }
    let Some(host) = crate::host::host() else {
        eprintln!("VICTORY_UNAVAILABLE: WARP host device required");
        return;
    };
    let n: usize = std::env::var("VICTORY_M3EA_N").ok().and_then(|v| v.parse().ok()).unwrap_or(20_000);
    let heap_obj = crate::descriptor::test_shader_visible_heap(false, 64);
    let heap = crate::descriptor::heap(heap_obj).host().expect("host view heap");
    let slot = heap.dynamic(1).expect("slot");
    // RGBA8 UNORM, 64x64, 2 slices, 7 levels, render target and unordered access.
    let tex = crate::resource::test_texture_2d(64, 64, 2, 7, 28, 1 | 4);
    let depth = crate::resource::test_texture_2d(64, 64, 1, 7, 40, 2);
    let copy = crate::resource::host_copy(tex).expect("host copy");
    let dcopy = crate::resource::host_copy(depth).expect("depth host copy");
    // SAFETY: a live texture.
    let dformat = unsafe { dcopy.texture.GetDesc() }.Format;
    let dformat = if dformat.0 == 39 { DXGI_FORMAT(40) } else { dformat };
    let srv_2d = View::Shader(tex as usize, Some(words(28, 4, &[1, 3])));
    let srv_array = View::Shader(tex as usize, Some(words(28, 5, &[1, 3, 1, 1])));
    let srv_whole = View::Shader(tex as usize, None);
    let mut uw = [0u32; 10];
    uw[0] = 28;
    uw[1] = 5; // TEXTURE2DARRAY
    uw[2..6].copy_from_slice(&[2, 0, 2, 0]);
    let uav = View::Unordered(tex as usize, 0, Some(uw));
    let refused_srv = View::Shader(tex as usize, Some(words(28, 5, &[7, 1, 0, 1])));
    let rtv = D3D12_RENDER_TARGET_VIEW_DESC {
        Format: DXGI_FORMAT(28),
        ViewDimension: D3D12_RTV_DIMENSION_TEXTURE2DARRAY,
        Anonymous: D3D12_RENDER_TARGET_VIEW_DESC_0 {
            Texture2DArray: D3D12_TEX2D_ARRAY_RTV { MipSlice: 2, FirstArraySlice: 1, ArraySize: 1, PlaneSlice: 0 },
        },
    };
    let dsv = D3D12_DEPTH_STENCIL_VIEW_DESC {
        Format: dformat,
        ViewDimension: D3D12_DSV_DIMENSION_TEXTURE2D,
        Flags: D3D12_DSV_FLAG_NONE,
        Anonymous: D3D12_DEPTH_STENCIL_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_DSV { MipSlice: 3 } },
    };
    for rep in 1..=3 {
        stats("V.1_srv_2d", rep, time(n, |_| heap.make_at(slot, &srv_2d)));
        stats("V.2_srv_2d_array", rep, time(n, |_| heap.make_at(slot, &srv_array)));
        stats("V.3_srv_whole", rep, time(n, |_| heap.make_at(slot, &srv_whole)));
        stats("V.4_uav_2d_array", rep, time(n, |_| heap.make_at(slot, &uav)));
        stats("V.5_rtv_2d_array", rep, time(n, |_| {
            let _ = host.rtv(Some(&copy.texture), Some(&rtv));
        }));
        stats("V.6_dsv_2d", rep, time(n, |_| {
            let _ = host.dsv(&dcopy.texture, Some(&dsv));
        }));
        stats("V.7_refused_srv_level_past_texture", rep, time(n, |_| heap.make_at(slot, &refused_srv)));
    }
    // SAFETY: a plain query.
    assert!(unsafe { host.device.GetDeviceRemovedReason() }.is_ok());
    heap.release(slot, 1);
}
