//! M3E-V: integrated synthetic workload measurements (review tool, not compiled by default).
//!
//! Copy to `crates/victory-gpu/src/descriptor/m3ev_bench.rs`, append
//! `#[cfg(all(test, windows))] #[path = "m3ev_bench.rs"] mod m3ev_bench;` to
//! `crates/victory-gpu/src/descriptor/host.rs`, then in PowerShell:
//!
//! ```powershell
//! $env:VICTORY_D3D12_WARP = '1'
//! $env:VICTORY_BENCH_JSONL = "$PWD\target\m3ev-bench\run.jsonl"
//! cargo +1.98.1 test --release --locked -p victory-gpu --lib m3ev_bench -- --ignored --nocapture --test-threads=1
//! ```
//!
//! Remove both again afterwards. Runs in a watched child
//! (`perf_audit::run_with_watchdog`). Uses the M3E-V fixture helpers
//! (`descriptor::host::m3ev_tests`), so it needs the M3E-V tree.
//!
//! What it measures (WARP, CPU wall clock, `Instant`, about 0.1 µs resolution):
//! - `V.1` `HostHeap::make_at` of a 2D-array SRV in a typeless format that
//!   M3E-B-R normalizes (validation + `fits` + `CreateShaderResourceView`);
//! - `V.2` `make_at` of a point/wrap console sampler (M3E-C decode +
//!   normalize + `CreateSampler`);
//! - `V.3` recording a one-dispatch list with a production state transition
//!   (CPU only, no submission);
//! - `V.4` `Host::execute` of that list: CPU submission **and** WARP
//!   completion, since `execute` waits for the list's fence;
//! - `V.5` one complete fixture round (create texture, upload, views and
//!   samplers, dispatch with a precompiled pipeline, completion, release;
//!   no readback copy, unlike the V3 fixture);
//! - private bytes before and after each section.

use std::time::Instant;

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::s;

use super::super::View;
use super::m3ev_tests::{Heaps, console, srv, upload};

fn emit(line: String) {
    println!("[M3E-V-BENCH] {line}");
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

fn memory(label: &str, rep: usize) {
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
    let mut c = Counters { cb: size_of::<Counters>() as u32, ..Default::default() };
    // SAFETY: a plain query of this process.
    unsafe { K32GetProcessMemoryInfo(-1, &mut c, c.cb) };
    emit(format!("{{\"label\":\"{label}\",\"rep\":{rep},\"private_mib\":{:.2}}}", c.private as f64 / 1048576.0));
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
fn m3ev_bench_integrated() {
    if !crate::perf_audit::run_with_watchdog(1200) {
        return;
    }
    let Some(host) = crate::host::host() else {
        eprintln!("VICTORY_UNAVAILABLE: WARP host device required");
        return;
    };
    let n: usize = std::env::var("VICTORY_M3EV_N").ok().and_then(|v| v.parse().ok()).unwrap_or(20_000);
    let rounds: usize = std::env::var("VICTORY_M3EV_ROUNDS").ok().and_then(|v| v.parse().ok()).unwrap_or(500);
    let heaps = Heaps::new();
    let tex = crate::resource::test_texture_2d(8, 8, 2, 3, 28, 0);
    let view = View::Shader(tex as usize, Some(srv(27, 5, &[1, 1, 1, 1])));
    let sampler = console(0, 1, 1);
    let hlsl = "Texture2DArray<float4> t : register(t0);\nSamplerState s : register(s0);\n\
        RWByteAddressBuffer o : register(u0);\n\
        [RootSignature(\"DescriptorTable(SRV(t0)), DescriptorTable(Sampler(s0)), UAV(u0)\")]\n\
        [numthreads(1, 1, 1)]\nvoid main() { o.Store4(0, asuint(t.SampleLevel(s, float3(0.125, 0.125, 0), 0))); }\n";
    let code = crate::fixture::compile(hlsl, s!("main"), s!("cs_5_1"));
    let out = host.uav_buffer(256).unwrap();
    // SAFETY: plain object creation.
    let (root, pso) = unsafe {
        let root: ID3D12RootSignature = host.device.CreateRootSignature(0, &code).unwrap();
        let pso: ID3D12PipelineState = host
            .device
            .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
                ..Default::default()
            })
            .unwrap();
        (root, pso)
    };
    heaps.views.make_at(heaps.view, &view);
    heaps.samplers.make_at(0, &sampler);
    let record = |t: crate::object::This| {
        let list = host.new_list().unwrap();
        list.note_descriptor_gate(heaps.views.gate());
        list.note_descriptor_gate(heaps.samplers.gate());
        crate::list::ensure_state(&list, t, 0x40);
        // SAFETY: an open list and live objects.
        unsafe {
            list.list.SetDescriptorHeaps(&[Some(heaps.views.heap.clone()), Some(heaps.samplers.heap.clone())]);
            list.list.SetComputeRootSignature(&root);
            list.list.SetPipelineState(&pso);
            list.list.SetComputeRootDescriptorTable(0, heaps.views.gpu_handle(heaps.view));
            list.list.SetComputeRootDescriptorTable(1, heaps.samplers.gpu_handle(0));
            list.list.SetComputeRootUnorderedAccessView(2, out.GetGPUVirtualAddress());
            list.list.Dispatch(1, 1, 1);
        }
        list.close();
        list
    };
    for rep in 1..=3 {
        memory("mem.start", rep);
        stats("V.1_make_at_normalized_array_srv", rep, time(n, || heaps.views.make_at(heaps.view, &view)));
        stats("V.2_make_at_console_sampler", rep, time(n, || heaps.samplers.make_at(0, &sampler)));
        memory("mem.after_descriptors", rep);
        let m = n / 20;
        let mut lists = Vec::with_capacity(m);
        let recorded = (0..m)
            .map(|_| {
                let t0 = Instant::now();
                let l = record(tex);
                let e = t0.elapsed().as_nanos() as u64;
                lists.push(l);
                e
            })
            .collect();
        stats("V.3_record_one_dispatch_list", rep, recorded);
        let executed = lists
            .iter()
            .map(|l| {
                let t0 = Instant::now();
                host.execute(&[l]);
                t0.elapsed().as_nanos() as u64
            })
            .collect();
        drop(lists);
        stats("V.4_execute_and_complete_one_dispatch", rep, executed);
        memory("mem.after_submissions", rep);
        let round = time(rounds, || {
            let t = crate::resource::test_texture_2d(16, 16, 1, 2, 28, 0);
            upload(host, t, 1, &|_, _| vec![10, 20, 30, 255]);
            heaps.views.make_at(heaps.view, &View::Shader(t as usize, Some(srv(28, 4, &[1, 1]))));
            heaps.samplers.make_at(0, &sampler);
            let list = record(t);
            host.execute(&[&list]);
            drop(list);
            crate::m3dr_tests::release_com(t);
        });
        stats("V.5_complete_fixture_round", rep, round);
        memory("mem.after_rounds", rep);
    }
    crate::m3dr_tests::release_com(tex);
    // SAFETY: a plain query.
    assert!(unsafe { host.device.GetDeviceRemovedReason() }.is_ok());
}
