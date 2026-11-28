//! (P1) Controlled physical synthetic validation workloads. Test-only.
//!
//! Every test here is `#[ignore]`. It runs only when
//! `tools/p1/supervisor.ps1` launches it, one exact test per fresh process.
//! Each test runs one workload through `crate::host::p1_probe::run`, which
//! verifies the adapter and the diagnostics **before** the workload submits
//! anything, watches completion, memory and the debug layer while it runs,
//! and checks the device afterwards.
//!
//! - **Numerical (P1):** the reviewed M3E-V fixtures I1, V2, I2 and I3, and
//!   the six M3E-C sampler fixtures, called unchanged. M3E-V V3 is **not**
//!   used: its parent forces `VICTORY_D3D12_WARP=1` on its child, which a
//!   diagnostics build honours (P1 report §10).
//! - **Lifecycle (P2):** `p1_lifecycle` runs V3's round body (the same
//!   texture, upload, views, sampler, dispatch and exact readback) for
//!   `P1_ROUNDS` ≤ 200 rounds in this process. Every round it samples
//!   memory, including video memory. Afterwards it retires the buried
//!   objects and samples post-release memory.
//! - **Timing (P3):** `p1_timing`, measured on the CPU clock plus GPU
//!   timestamps around the dispatch.
//! - **Self-test (WARP only):** fixtures that each trigger one stop
//!   condition. The probe refuses them outside `P1_MODE=selftest-warp` on
//!   the software adapter.
//!
//! Workload bounds (M3E-V §11):
//! - at most 1 × 1 × 1 thread groups per dispatch, one dispatch per list;
//! - textures at most 16 × 16 (the M3E-C fixtures' and lifecycle's); the
//!   WARP video-memory self-test alone allocates three 4 MiB buffers;
//! - live synthetic resources well under 64 MiB.

use std::sync::atomic::Ordering::SeqCst;
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::s;

use super::super::View;
use super::m3ev_tests::{Heaps, console, run, srv, upload};
use crate::host::p1_probe::{self as probe, line, mib, stop};

const UNORM: u32 = 28;
const SHADER_READ: u32 = 0x40;

fn count(name: &str, default: u64, max: u64) -> u64 {
    match std::env::var(name).ok().filter(|v| !v.is_empty()) {
        None => default,
        Some(v) => match v.parse::<u64>() {
            Ok(n) if (1..=max).contains(&n) => n,
            _ => stop(&format!("{name}={v} is outside 1..={max}")),
        },
    }
}

fn counters() -> ([u64; 7], [u64; 5]) {
    (
        std::array::from_fn(|i| super::super::views::REFUSED[i].load(SeqCst)),
        std::array::from_fn(|i| crate::sampler::NORMALIZED[i].load(SeqCst)),
    )
}

// ---- P1: numerical fixtures (reviewed bodies, unchanged) ----

macro_rules! wrapped {
    ($test:ident, $label:literal, $body:path) => {
        #[test]
        #[ignore = "P1 harness: run only by tools/p1/supervisor.ps1"]
        fn $test() {
            probe::run($label, $body);
        }
    };
}

wrapped!(
    p1_m3ev_i1,
    "M3E-V I1",
    super::m3ev_tests::v1_array_level_typeless_view_and_samplers_end_to_end
);
wrapped!(
    p1_m3ev_v2,
    "M3E-V V2",
    super::m3ev_tests::v2_normalized_format_views_read_through_the_production_descriptor
);
wrapped!(
    p1_m3ev_i2,
    "M3E-V I2",
    super::m3ev_tests::v1_srgb_view_of_a_unorm_texture_decodes
);
wrapped!(
    p1_m3ev_i3,
    "M3E-V I3",
    super::m3ev_tests::v1_uav_write_then_srv_read_of_one_level
);
wrapped!(
    p1_m3ec_c3_filtering,
    "M3E-C C3 filtering",
    super::m3ec_tests::c3_filtering_and_addressing
);
wrapped!(
    p1_m3ec_c3_border,
    "M3E-C C3 border",
    super::m3ec_tests::c3_border_colour_components
);
wrapped!(
    p1_m3ec_c3_mips,
    "M3E-C C3 mips",
    super::m3ec_tests::c3_mip_selection_lod_bounds_and_bias
);
wrapped!(
    p1_m3ec_c3_comparison,
    "M3E-C C3 comparison",
    super::m3ec_tests::c3_comparison_and_reduction
);
wrapped!(
    p1_m3ec_c2_aniso,
    "M3E-C C2 anisotropic point-mip",
    super::m3ec_tests::c2_anisotropic_point_mip_selects_the_nearest_level
);
wrapped!(
    p1_m3ec_c2_normalized,
    "M3E-C C2 normalized",
    super::m3ec_tests::c2_out_of_range_d3d12_samplers_are_normalized
);

// ---- P2: bounded lifecycle ----

/// V3's round, in this process: 16×16 two-level RGBA8 texture, level 1
/// uploaded, SRV and point/clamp console sampler by `make_at`, one 1×1×1
/// dispatch, exact readback, release. Stops on the first deviation.
#[test]
#[ignore = "P1 harness: run only by tools/p1/supervisor.ps1"]
fn p1_lifecycle() {
    probe::run("P2 lifecycle", || {
        let rounds = count("P1_ROUNDS", 0, u64::from(probe::BATCH_ROUNDS)) as u32;
        if rounds == 0 {
            stop("P1_ROUNDS is required");
        }
        let host = crate::host::host().expect("host");
        let heaps = Heaps::new();
        let (r0, n0) = counters();
        let mut at_50 = None;
        let started = Instant::now();
        for round in 0..rounds {
            let tex = crate::resource::test_texture_2d(16, 16, 1, 2, UNORM, 0);
            let v = (round % 250) as u8;
            upload(host, tex, 1, &|_, _| vec![v, 255 - v, 7, 255]);
            let view = View::Shader(tex as usize, Some(srv(UNORM, 4, &[1, 1])));
            let body = "o.Store4(0, asuint(t.SampleLevel(s, float2(0.5, 0.5), 0)));";
            let got = run(
                host,
                &heaps,
                "Texture2D<float4>",
                &view,
                "SamplerState",
                Some(&console(0, 1, 3)),
                body,
                4,
                &[(tex, SHADER_READ)],
            );
            let want = [
                f32::from(v) / 255.0,
                f32::from(255 - v) / 255.0,
                7.0 / 255.0,
                1.0,
            ]
            .map(f32::to_bits);
            if got != want {
                let got: Vec<f32> = got.iter().map(|&w| f32::from_bits(w)).collect();
                stop(&format!(
                    "numerical mismatch in round {round}: got {got:?}, want {:?} (exact)",
                    want.map(f32::from_bits)
                ));
            }
            crate::m3dr_tests::release_com(tex);
            if counters() != (r0, n0) {
                stop(&format!(
                    "round {round}: a view was refused or a sampler normalized: {:?}",
                    counters()
                ));
            }
            let [private, working, peak, local, nonlocal] =
                probe::memory_check().unwrap_or_else(|e| stop(&e));
            if round == 49 {
                at_50 = Some(private);
            }
            if let Some(base) = at_50
                && private > base + (probe::ROUND50_GROWTH_MIB << 20)
            {
                stop(&format!(
                    "round {round}: private bytes {:.1} MiB grew more than {} MiB since round 50 ({:.1} MiB)",
                    mib(private),
                    probe::ROUND50_GROWTH_MIB,
                    mib(base)
                ));
            }
            line(&format!(
                "P1_ROUND {round} private_mib={:.1} working_mib={:.1} peak_commit_mib={:.1} local_mib={:.1} nonlocal_mib={:.1}",
                mib(private),
                mib(working),
                mib(peak),
                mib(local),
                mib(nonlocal)
            ));
        }
        let loop_seconds = started.elapsed().as_secs_f64();
        drop(heaps);
        // Released objects are buried behind later submissions (64): empty
        // submissions retire them, so post-release memory means released.
        for _ in 0..70 {
            let list = host.new_list().expect("list");
            list.close();
            host.execute(&[&list]);
        }
        let [private, working, peak, local, nonlocal] =
            probe::memory_check().unwrap_or_else(|e| stop(&e));
        line(&format!(
            "P1_POST_RELEASE rounds={rounds} loop_seconds={loop_seconds:.2} private_mib={:.1} working_mib={:.1} peak_commit_mib={:.1} local_mib={:.1} nonlocal_mib={:.1} round50_private_mib={:.1}",
            mib(private),
            mib(working),
            mib(peak),
            mib(local),
            mib(nonlocal),
            at_50.map_or(f64::NAN, mib)
        ));
    });
}

// ---- P3: timing ----

fn stats(label: &str, unit: &str, mut v: Vec<f64>) {
    v.sort_by(f64::total_cmp);
    let p = |q: f64| v[((v.len() - 1) as f64 * q) as usize];
    line(&format!(
        "P1_TIMING {{\"label\":\"{label}\",\"unit\":\"{unit}\",\"n\":{},\"p50\":{:.3},\"p95\":{:.3},\"p99\":{:.3},\"max\":{:.3}}}",
        v.len(),
        p(0.5),
        p(0.95),
        p(0.99),
        v[v.len() - 1]
    ));
}

fn time_us(n: usize, mut f: impl FnMut()) -> Vec<f64> {
    for _ in 0..n / 10 {
        f();
    }
    (0..n)
        .map(|_| {
            let t0 = Instant::now();
            f();
            t0.elapsed().as_nanos() as f64 / 1e3
        })
        .collect()
}

/// P3: CPU costs on the CPU clock (`Instant`, 0.1 µs resolution), and GPU
/// execution of the dispatch from queue timestamps written before and
/// after it in the same list.
#[test]
#[ignore = "P1 harness: run only by tools/p1/supervisor.ps1"]
fn p1_timing() {
    probe::run("P3 timing", || {
        let n = count("P1_N", 20_000, 20_000) as usize;
        let m = (n / 20).max(10);
        let host = crate::host::host().expect("host");
        let heaps = Heaps::new();
        let tex = crate::resource::test_texture_2d(8, 8, 2, 3, UNORM, 0);
        let view = View::Shader(tex as usize, Some(srv(27, 5, &[1, 1, 1, 1])));
        let sampler = console(0, 1, 1);
        stats(
            "T1 make_at normalized typeless 2D-array SRV",
            "us",
            time_us(n, || heaps.views.make_at(heaps.view, &view)),
        );
        stats(
            "T2 make_at console sampler",
            "us",
            time_us(n, || heaps.samplers.make_at(0, &sampler)),
        );
        let hlsl = "Texture2DArray<float4> t : register(t0);\nSamplerState s : register(s0);\n\
            RWByteAddressBuffer o : register(u0);\n\
            [RootSignature(\"DescriptorTable(SRV(t0)), DescriptorTable(Sampler(s0)), UAV(u0)\")]\n\
            [numthreads(1, 1, 1)]\nvoid main() { o.Store4(0, asuint(t.SampleLevel(s, float3(0.125, 0.125, 0), 0))); }\n";
        let code = crate::fixture::compile(hlsl, s!("main"), s!("cs_5_1"));
        let out = host.uav_buffer(256).expect("output");
        let stamps = host.read_back_buffer(256).expect("timestamps");
        // SAFETY: plain object creation.
        let (root, pso, queries) = unsafe {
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
            let mut queries: Option<ID3D12QueryHeap> = None;
            host.device
                .CreateQueryHeap(
                    &D3D12_QUERY_HEAP_DESC {
                        Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
                        Count: 2,
                        NodeMask: 0,
                    },
                    &mut queries,
                )
                .unwrap();
            (root, pso, queries.unwrap())
        };
        heaps.views.make_at(heaps.view, &view);
        heaps.samplers.make_at(0, &sampler);
        let record = |t: crate::object::This| {
            let list = host.new_list().unwrap();
            list.note_descriptor_gate(heaps.views.gate());
            list.note_descriptor_gate(heaps.samplers.gate());
            crate::list::ensure_state(&list, t, SHADER_READ);
            // SAFETY: an open list and live objects.
            unsafe {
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
                list.list.EndQuery(&queries, D3D12_QUERY_TYPE_TIMESTAMP, 0);
                list.list.Dispatch(1, 1, 1);
                list.list.EndQuery(&queries, D3D12_QUERY_TYPE_TIMESTAMP, 1);
                list.list
                    .ResolveQueryData(&queries, D3D12_QUERY_TYPE_TIMESTAMP, 0, 2, &stamps, 0);
            }
            list.close();
            list
        };
        let mut lists = Vec::with_capacity(m);
        let recorded = (0..m)
            .map(|_| {
                let t0 = Instant::now();
                lists.push(record(tex));
                t0.elapsed().as_nanos() as f64 / 1e3
            })
            .collect();
        stats("T3 record one-dispatch list (CPU)", "us", recorded);
        let frequency = probe::timestamp_frequency() as f64;
        let (mut complete, mut gpu) = (Vec::with_capacity(m), Vec::with_capacity(m));
        for l in &lists {
            let t0 = Instant::now();
            host.execute(&[l]);
            complete.push(t0.elapsed().as_nanos() as f64 / 1e3);
            // SAFETY: the readback buffer holds the two resolved timestamps.
            unsafe {
                let mut p = std::ptr::null_mut();
                stamps.Map(0, None, Some(&mut p)).unwrap();
                let t = std::slice::from_raw_parts(p.cast::<u64>(), 2);
                gpu.push(t[1].saturating_sub(t[0]) as f64 / frequency * 1e6);
                stamps.Unmap(0, None);
            }
        }
        drop(lists);
        stats(
            "T4 execute: CPU submission + completion wait",
            "us",
            complete,
        );
        stats(
            "T5 GPU execution of the dispatch (queue timestamps)",
            "us",
            gpu,
        );
        let mut made = Vec::with_capacity(m);
        let alloc = (0..m)
            .map(|_| {
                let t0 = Instant::now();
                made.push(crate::resource::test_texture_2d(16, 16, 1, 2, UNORM, 0));
                t0.elapsed().as_nanos() as f64 / 1e3
            })
            .collect();
        stats("T6 texture allocation 16x16x2 RGBA8 (CPU)", "us", alloc);
        let retire = made
            .into_iter()
            .map(|t| {
                let t0 = Instant::now();
                crate::m3dr_tests::release_com(t);
                t0.elapsed().as_nanos() as f64 / 1e3
            })
            .collect();
        stats(
            "T7 texture release (CPU; destruction is deferred to retirement)",
            "us",
            retire,
        );
        let round = time_us(m, || {
            let t = crate::resource::test_texture_2d(16, 16, 1, 2, UNORM, 0);
            upload(host, t, 1, &|_, _| vec![10, 20, 30, 255]);
            heaps.views.make_at(
                heaps.view,
                &View::Shader(t as usize, Some(srv(UNORM, 4, &[1, 1]))),
            );
            heaps.samplers.make_at(0, &sampler);
            let list = record(t);
            host.execute(&[&list]);
            drop(list);
            crate::m3dr_tests::release_com(t);
        });
        stats("T8 complete fixture round (no readback copy)", "us", round);
        crate::m3dr_tests::release_com(tex);
    });
}

// ---- Self-test (WARP only): each triggers one stop condition ----

#[test]
#[ignore = "P1 harness self-test: run only by tools/p1/supervisor.ps1 -SelfTest"]
fn p1_selftest_stall() {
    probe::run("self-test stall", || {
        probe::selftest_hold_submission_lock(Duration::from_secs(4))
    });
}

#[test]
#[ignore = "P1 harness self-test: run only by tools/p1/supervisor.ps1 -SelfTest"]
fn p1_selftest_debug_error() {
    probe::run("self-test debug error", probe::selftest_debug_error);
}

#[test]
#[ignore = "P1 harness self-test: run only by tools/p1/supervisor.ps1 -SelfTest"]
fn p1_selftest_remove_device() {
    probe::run("self-test device removal", probe::selftest_remove_device);
}

#[test]
#[ignore = "P1 harness self-test: run only by tools/p1/supervisor.ps1 -SelfTest"]
fn p1_selftest_sleep() {
    probe::run("self-test sleep", || {
        probe::require_selftest();
        std::thread::sleep(Duration::from_secs(count("P1_SELFTEST_SLEEP_S", 1, 20)));
    });
}

#[test]
#[ignore = "P1 harness self-test: run only by tools/p1/supervisor.ps1 -SelfTest"]
fn p1_selftest_mismatch() {
    probe::run("self-test mismatch", || {
        probe::require_selftest();
        let host = crate::host::host().expect("host");
        let heaps = Heaps::new();
        let tex = crate::resource::test_texture_2d(4, 4, 1, 1, UNORM, 0);
        upload(host, tex, 0, &|_, _| vec![51, 0, 0, 255]);
        let view = View::Shader(tex as usize, Some(srv(UNORM, 4, &[0, 1])));
        let got = run(
            host,
            &heaps,
            "Texture2D<float4>",
            &view,
            "SamplerState",
            Some(&console(0, 1, 3)),
            "o.Store4(0, asuint(t.SampleLevel(s, float2(0.5, 0.5), 0)));",
            4,
            &[(tex, SHADER_READ)],
        );
        crate::m3dr_tests::release_com(tex);
        // 51/255 = 0.2 is read; the expectation is deliberately wrong.
        assert_eq!(
            f32::from_bits(got[0]),
            0.25,
            "self-test numerical mismatch (deliberate)"
        );
    });
}

#[test]
#[ignore = "P1 harness self-test: run only by tools/p1/supervisor.ps1 -SelfTest"]
fn p1_selftest_video_memory() {
    probe::run("self-test video memory", || {
        probe::require_selftest();
        // Three 4 MiB host buffers in the default heap (each within the
        // 16 MiB bound, 12 MiB live). (A title texture is not enough: its
        // host copy is made when it is first used.)
        let host = crate::host::host().expect("host");
        let made: Vec<_> = (0..3)
            .map(|_| host.uav_buffer(4 << 20).expect("buffer"))
            .collect();
        std::thread::sleep(Duration::from_secs(3));
        drop(made);
    });
}

/// Not ignored: on the suite's WARP host, the real software adapter's
/// identity is refused for a physical run.
#[test]
fn p1_the_real_software_adapter_is_refused_for_a_physical_run() {
    let Some(host) = crate::host::host() else {
        eprintln!("VICTORY_UNAVAILABLE: WARP host device required");
        return;
    };
    let Some(desc) = crate::host::p1_probe::adapter_desc(host) else {
        eprintln!("VICTORY_UNAVAILABLE: the host has no DXGI adapter");
        return;
    };
    let (vendor, device, software, luid) = desc;
    assert!(software, "the suite's host is on WARP");
    let expected = Some(probe::Expected {
        vendor: 0x10DE,
        device: 0x2488,
        luid,
    });
    let refused = probe::identity(
        probe::Mode::Physical,
        expected,
        vendor,
        device,
        software,
        luid,
        luid,
    );
    assert!(refused.unwrap_err().contains("software adapter"));
}
