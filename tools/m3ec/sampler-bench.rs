//! M3E-C: sampler descriptor creation cost (review tool, not compiled by default).
//!
//! Copy to `crates/victory-gpu/src/descriptor/m3ec_bench.rs`, append
//! `#[cfg(all(test, windows))] #[path = "m3ec_bench.rs"] mod m3ec_bench;` to
//! `crates/victory-gpu/src/descriptor/host.rs`, then in PowerShell:
//!
//! ```powershell
//! $env:VICTORY_D3D12_WARP = '1'
//! $env:VICTORY_BENCH_JSONL = "$PWD\target\m3ec-bench\run.jsonl"
//! cargo +1.98.1 test --release --locked -p victory-gpu --lib m3ec_bench -- --ignored --nocapture --test-threads=1
//! ```
//!
//! Only valid descriptions are timed: on the integrated baseline (`c32f311`)
//! out-of-range D3D12-layout descriptions remove the WARP device. Both trees
//! build this file unchanged (`HostHeap::make_at` with `View::Sampler` and
//! `View::ConsoleSampler`).

use std::time::Instant;

use windows::Win32::Graphics::Direct3D12::*;

use super::super::View;

fn emit(line: String) {
    println!("[M3E-C-BENCH] {line}");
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

fn time(n: usize, mut f: impl FnMut()) -> Vec<u64> {
    for _ in 0..n / 10 {
        f();
    }
    (0..n)
        .map(|_| {
            let t0 = Instant::now();
            f();
            t0.elapsed().as_nanos() as u64
        })
        .collect()
}

#[test]
#[ignore]
fn m3ec_bench_sampler_creation() {
    if !crate::perf_audit::run_with_watchdog(900) {
        return;
    }
    let Some(host) = crate::host::host() else {
        eprintln!("VICTORY_UNAVAILABLE: WARP host device required");
        return;
    };
    let n: usize = std::env::var("VICTORY_M3EC_N").ok().and_then(|v| v.parse().ok()).unwrap_or(20_000);
    let heap_obj = crate::descriptor::test_shader_visible_heap(true, 8);
    let heap = crate::descriptor::heap(heap_obj).host().expect("host sampler heap");
    let d3d12 = |filter: D3D12_FILTER, aniso: u32| {
        let d = D3D12_SAMPLER_DESC {
            Filter: filter,
            AddressU: D3D12_TEXTURE_ADDRESS_MODE_WRAP,
            AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressW: D3D12_TEXTURE_ADDRESS_MODE_BORDER,
            MipLODBias: 0.5,
            MaxAnisotropy: aniso,
            ComparisonFunc: D3D12_COMPARISON_FUNC_LESS_EQUAL,
            BorderColor: [0.0, 0.0, 0.0, 1.0],
            MinLOD: 0.0,
            MaxLOD: 12.0,
        };
        // SAFETY: the description is 13 words in this layout.
        View::Sampler(unsafe { std::mem::transmute::<D3D12_SAMPLER_DESC, [u32; 13]>(d) })
    };
    let console = |mag_min: u32, mip: u32, aniso: u32, compare: u32| {
        let mut w = [0u32; 27];
        (w[1], w[2], w[3]) = (mag_min, mag_min, mip);
        w[6..9].copy_from_slice(&[1, 3, 4]);
        (w[10], w[13], w[16]) = (12.0f32.to_bits(), aniso, compare);
        View::ConsoleSampler(w)
    };
    let cases = [
        ("S.1_d3d12_linear", d3d12(D3D12_FILTER_MIN_MAG_MIP_LINEAR, 1)),
        ("S.2_d3d12_anisotropic", d3d12(D3D12_FILTER_ANISOTROPIC, 8)),
        ("S.3_d3d12_comparison", d3d12(D3D12_FILTER_COMPARISON_MIN_MAG_MIP_LINEAR, 1)),
        ("S.4_console_linear", console(1, 2, 1, 0)),
        ("S.5_console_anisotropic_point_mip", console(3, 1, 8, 0)),
        ("S.6_console_comparison", console(1, 2, 1, 4)),
    ];
    for rep in 1..=3 {
        for (label, view) in &cases {
            stats(label, rep, time(n, || heap.make_at(0, view)));
        }
    }
    // SAFETY: a plain query.
    assert!(unsafe { host.device.GetDeviceRemovedReason() }.is_ok());
}
