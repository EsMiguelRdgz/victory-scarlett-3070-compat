//! Scarlett M3C-2S — Repaired reproducible WARP benchmark & numerical shader harness.
//!
//! Methodology guarantees (Phase 1):
//! - Independent child-process watchdog (60s hard deadline; no test can hang indefinitely).
//! - Throughput counters and producer latency sampling are reset/enabled strictly AFTER
//!   warmup and disabled immediately when the measured submission window closes.
//! - Explicit separation between executed GPU workloads (`executed_gpu_copy`,
//!   `executed_gpu_shader`) and simulated CPU lifetime tests (`simulated_lifetime`).
//! - Multiple repetitions (`REPS = 3`) with raw machine-readable JSONL output when
//!   `VICTORY_BENCH_JSONL=<path>` is set.
//! - Original numerical WARP `cs_5_1` compute shader fixture that binds a real
//!   shader-visible `HostHeap`, reads a descriptor-table SRV (`ByteAddressBuffer`),
//!   and verifies exact numerical readback values across execution boundaries.
//!
//! Run in release mode on WARP:
//! ```powershell
//! $env:VICTORY_D3D12_WARP = '1'
//! $env:VICTORY_BENCH_JSONL = 'D:\Victory Scarlett\Build\m3c2s-raw-results\run.jsonl'
//! cargo +1.98.1 test --release --locked -p victory-gpu --lib perf_audit -- --ignored --nocapture --test-threads=1
//! ```

use std::io::Write;
use std::sync::{
    Arc, Barrier,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::s;

use crate::object::{S_OK, This, slot};

const REPS: usize = 3;
const WATCHDOG_SECS: u64 = 60;

#[derive(Debug, Clone, Copy)]
struct Stats {
    count: usize,
    median_us: f64,
    p95_us: f64,
    p99_us: f64,
    max_us: f64,
    mean_us: f64,
}

fn summarize(samples_ns: &mut [u64]) -> Stats {
    if samples_ns.is_empty() {
        return Stats {
            count: 0,
            median_us: 0.0,
            p95_us: 0.0,
            p99_us: 0.0,
            max_us: 0.0,
            mean_us: 0.0,
        };
    }
    samples_ns.sort_unstable();
    let n = samples_ns.len();
    let pct = |num: usize, den: usize| -> f64 {
        let idx = ((n - 1) * num) / den;
        samples_ns[idx] as f64 / 1_000.0
    };
    let sum: u128 = samples_ns.iter().map(|&x| u128::from(x)).sum();
    Stats {
        count: n,
        median_us: pct(50, 100),
        p95_us: pct(95, 100),
        p99_us: pct(99, 100),
        max_us: samples_ns[n - 1] as f64 / 1_000.0,
        mean_us: (sum as f64 / n as f64) / 1_000.0,
    }
}

fn emit_jsonl(record: &str) {
    let Ok(path) = std::env::var("VICTORY_BENCH_JSONL") else {
        return;
    };
    if let Some(parent) = std::path::Path::new(&path).parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = writeln!(f, "{record}");
    }
}

fn record_stats(kind: &str, label: &str, rep: usize, s: Stats, extra_json: &str) {
    println!(
        "[M3C-2S] kind={kind} rep={rep} {label}: n={} median={:.2}us p95={:.2}us p99={:.2}us max={:.2}us mean={:.2}us",
        s.count, s.median_us, s.p95_us, s.p99_us, s.max_us, s.mean_us
    );
    let tag = std::env::var("VICTORY_BENCH_TAG").unwrap_or_else(|_| "unknown".into());
    emit_jsonl(&format!(
        "{{\"tag\":\"{tag}\",\"kind\":\"{kind}\",\"label\":\"{label}\",\"rep\":{rep},\"n\":{},\"median_us\":{:.3},\"p95_us\":{:.3},\"p99_us\":{:.3},\"max_us\":{:.3},\"mean_us\":{:.3}{extra_json}}}",
        s.count, s.median_us, s.p95_us, s.p99_us, s.max_us, s.mean_us
    ));
}

/// Independent child-process watchdog: runs the current test in a child process
/// with a strict wall-clock deadline (`timeout_secs`), killing the child on timeout.
/// Returns `true` if already inside the child (caller should execute body).
pub(crate) fn run_with_watchdog(timeout_secs: u64) -> bool {
    if std::env::var_os("SCARLETT_BENCH_CHILD").is_some() {
        return true;
    }
    let name = std::thread::current()
        .name()
        .expect("test thread name")
        .to_owned();
    let exe = std::env::current_exe().expect("test executable");
    let mut cmd = std::process::Command::new(exe);
    cmd.args([&name, "--exact", "--ignored", "--nocapture", "--test-threads=1"])
        .env("SCARLETT_BENCH_CHILD", "1")
        .env("VICTORY_D3D12_WARP", "1");
    let mut child = cmd.spawn().expect("spawn watchdog child");
    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    loop {
        if let Some(status) = child.try_wait().expect("poll watchdog child") {
            if status.code() == Some(77) {
                eprintln!("VICTORY_UNAVAILABLE: WARP host device required");
                return false;
            }
            assert!(status.success(), "watchdog child for {name} exited with {status}");
            return false;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("WATCHDOG TIMEOUT ({timeout_secs}s) exceeded for {name}");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn release_com(o: This) {
    let f = slot::<extern "system" fn(This) -> u32>(o, 0x10);
    assert_eq!(f(o), 0);
}

fn process_memory_bytes() -> (u64, u64) {
    #[repr(C)]
    #[derive(Default)]
    struct CountersEx {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
        private_usage: usize,
    }
    #[link(name = "psapi")]
    unsafe extern "system" {
        fn K32GetProcessMemoryInfo(process: isize, counters: *mut CountersEx, cb: u32) -> i32;
    }
    let mut c = CountersEx {
        cb: std::mem::size_of::<CountersEx>() as u32,
        ..Default::default()
    };
    let ok = unsafe { K32GetProcessMemoryInfo(-1, &mut c, c.cb) };
    if ok != 0 {
        (c.private_usage as u64, c.working_set_size as u64)
    } else {
        (0, 0)
    }
}

/// Helper: compile an original `cs_5_1` compute shader that reads `u32` from
/// `ByteAddressBuffer src : register(t0)` in a shader-visible descriptor table
/// and stores `src.Load(0)` into root UAV `RWByteAddressBuffer dst : register(u0)`.
fn build_descriptor_read_pso(
    device: &ID3D12Device,
) -> (ID3D12RootSignature, ID3D12PipelineState) {
    const HLSL: &str = r#"
ByteAddressBuffer src : register(t0);
RWByteAddressBuffer dst : register(u0);
[RootSignature("DescriptorTable(SRV(t0)), UAV(u0)")]
[numthreads(1, 1, 1)]
void main() {
    dst.Store(0, src.Load(0));
}
"#;
    let code = crate::fixture::compile(HLSL, s!("main"), s!("cs_5_1"));
    unsafe {
        let root: ID3D12RootSignature = device.CreateRootSignature(0, &code).expect("root sig");
        let pso: ID3D12PipelineState = device
            .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                CS: D3D12_SHADER_BYTECODE {
                    pShaderBytecode: code.as_ptr().cast(),
                    BytecodeLength: code.len(),
                },
                ..Default::default()
            })
            .expect("compute pso");
        (root, pso)
    }
}

/// Phase 1 (Executed GPU Copy Workload): Repaired Investigation A benchmark.
/// - Resets throughput counters and producer latency sampling strictly AFTER warmup.
/// - Runs 3 repetitions under an independent 60s child-process watchdog.
#[test]
#[ignore]
fn perf_audit_a_publication_gate() {
    if !run_with_watchdog(WATCHDOG_SECS) {
        return;
    }
    let Some(host) = crate::host::host() else {
        std::process::exit(77);
    };
    println!("=== M3C-2S Phase 1 / Investigation A (Executed GPU Copy Workload) ===");

    let heap_a_obj = crate::descriptor::test_shader_visible_heap(false, 64);
    let heap_b_obj = crate::descriptor::test_shader_visible_heap(false, 64);
    let host_heap_b = crate::descriptor::heap(heap_b_obj)
        .host()
        .expect("host view heap B");
    let dyn_slot_b = host_heap_b.dynamic(4).expect("dynamic slots on heap B");

    // A.1: Uncontended fresh dynamic descriptor write latency (3 reps, 1,000 warmup + 5,000 measured).
    for rep in 1..=REPS {
        for _ in 0..1_000 {
            host_heap_b.null_raw_at(dyn_slot_b);
        }
        let mut samples = Vec::with_capacity(5_000);
        for _ in 0..5_000 {
            let t0 = Instant::now();
            host_heap_b.null_raw_at(dyn_slot_b);
            samples.push(t0.elapsed().as_nanos() as u64);
        }
        record_stats(
            "executed_gpu_copy",
            "A.1_uncontended_null_raw_at",
            rep,
            summarize(&mut samples),
            "",
        );
    }

    // Real WARP GPU workload: 4 MiB CopyBufferRegion on a closed HostList.
    const COPY_BYTES: u64 = 4 << 20;
    let list_gpu = host.new_list().expect("gpu host list");
    let (src_buf, _) = list_gpu.upload(host, COPY_BYTES).expect("upload buffer");
    let dst_buf = host.read_back_buffer(COPY_BYTES).expect("readback buffer");
    unsafe {
        list_gpu
            .list
            .CopyBufferRegion(&dst_buf, 0, &src_buf, 0, COPY_BYTES);
    }
    list_gpu.close();

    // A.2a: Baseline synchronous GPU submission latency with 0 producers (3 reps).
    for rep in 1..=REPS {
        for _ in 0..5 {
            host.execute(&[&list_gpu]);
        }
        let mut base_sub = Vec::with_capacity(25);
        for _ in 0..25 {
            let t0 = Instant::now();
            host.execute(&[&list_gpu]);
            base_sub.push(t0.elapsed().as_nanos() as u64);
        }
        record_stats(
            "executed_gpu_copy",
            "A.2a_submit_sync_0p",
            rep,
            summarize(&mut base_sub),
            "",
        );
    }

    // A.2b: Concurrent producers writing fresh dynamic slots on UNRELATED heap B
    // while submitter runs real WARP GPU submissions (1, 2, 4 producer threads × 3 reps).
    // Throughput and producer latency are recorded strictly during `measuring == true`.
    for &producer_threads in &[1usize, 2, 4] {
        for rep in 1..=REPS {
            let stop = Arc::new(AtomicBool::new(false));
            let measuring = Arc::new(AtomicBool::new(false));
            let start_barrier = Arc::new(Barrier::new(producer_threads + 1));
            let measured_writes = Arc::new(AtomicU64::new(0));
            let heap_b_addr = heap_b_obj as usize;

            let mut slots = Vec::with_capacity(producer_threads);
            for _ in 0..producer_threads {
                slots.push(host_heap_b.dynamic(1).expect("producer slot"));
            }

            let mut handles = Vec::with_capacity(producer_threads);
            for &slot_idx in &slots {
                let stop = Arc::clone(&stop);
                let measuring = Arc::clone(&measuring);
                let bar = Arc::clone(&start_barrier);
                let count = Arc::clone(&measured_writes);
                handles.push(std::thread::spawn(move || {
                    let h = crate::descriptor::heap(heap_b_addr as This)
                        .host()
                        .expect("heap B");
                    let mut local = Vec::with_capacity(8_192);
                    bar.wait();
                    while !stop.load(Ordering::Relaxed) {
                        if measuring.load(Ordering::Acquire) {
                            let t0 = Instant::now();
                            h.null_raw_at(slot_idx);
                            let dt = t0.elapsed().as_nanos() as u64;
                            if local.len() < 20_000 {
                                local.push(dt);
                            }
                            count.fetch_add(1, Ordering::Relaxed);
                        } else {
                            h.null_raw_at(slot_idx);
                        }
                    }
                    local
                }));
            }

            start_barrier.wait();
            // Warmup 5 submissions (not counted in throughput or latency!).
            for _ in 0..5 {
                host.execute(&[&list_gpu]);
            }

            // Reset counters and open exact measurement window.
            measured_writes.store(0, Ordering::Release);
            measuring.store(true, Ordering::Release);
            let wall_start = Instant::now();
            let mut sub_ns = Vec::with_capacity(25);
            for _ in 0..25 {
                let t0 = Instant::now();
                host.execute(&[&list_gpu]);
                sub_ns.push(t0.elapsed().as_nanos() as u64);
            }
            let wall_s = wall_start.elapsed().as_secs_f64();
            measuring.store(false, Ordering::Release);
            let writes = measured_writes.load(Ordering::Acquire);
            stop.store(true, Ordering::Release);

            let mut prod_ns = Vec::new();
            for h in handles {
                prod_ns.extend(h.join().expect("producer thread"));
            }
            let wps = writes as f64 / wall_s.max(1e-9);
            record_stats(
                "executed_gpu_copy",
                &format!("A.2b_submit_sync_{producer_threads}p_unrelated_heap"),
                rep,
                summarize(&mut sub_ns),
                &format!(",\"wall_s\":{wall_s:.6},\"producers\":{producer_threads}"),
            );
            record_stats(
                "executed_gpu_copy",
                &format!("A.2b_producer_write_{producer_threads}p_unrelated_heap"),
                rep,
                summarize(&mut prod_ns),
                &format!(
                    ",\"total_writes\":{writes},\"wall_s\":{wall_s:.6},\"writes_per_sec\":{wps:.1},\"producers\":{producer_threads}"
                ),
            );

            for slot_idx in slots {
                host_heap_b.release(slot_idx, 1);
            }
        }
    }

    host_heap_b.release(dyn_slot_b, 4);
    release_com(heap_a_obj);
    release_com(heap_b_obj);
}

/// Phase 1 (Executed GPU Shader Workload): Original numerical WARP compute shader
/// fixture that binds a real shader-visible `HostHeap`, reads a descriptor-table SRV
/// (`ByteAddressBuffer`), and verifies exact numerical readback values (`0xCAFE_0001`
/// and `0xBEEF_0002`) across execution boundaries while concurrent producers write to
/// an unrelated heap.
#[test]
#[ignore]
fn perf_audit_a_shader_descriptor_reads() {
    if !run_with_watchdog(WATCHDOG_SECS) {
        return;
    }
    let Some(host) = crate::host::host() else {
        std::process::exit(77);
    };
    println!("=== M3C-2S Phase 1 / Investigation A.3 (Executed GPU Shader Descriptor Reads) ===");

    let (root, pso) = build_descriptor_read_pso(&host.device);

    // Heap A is bound by the compute shader; Heap B is an unrelated shader-visible view heap.
    let heap_a_obj = crate::descriptor::test_shader_visible_heap(false, 64);
    let heap_b_obj = crate::descriptor::test_shader_visible_heap(false, 64);
    let host_heap_a = crate::descriptor::heap(heap_a_obj)
        .host()
        .expect("host view heap A");
    let host_heap_b = crate::descriptor::heap(heap_b_obj)
        .host()
        .expect("host view heap B");

    let srv_slot_a = host_heap_a.dynamic(1).expect("srv slot on heap A");

    // Two source upload buffers holding distinct sentinel u32 values.
    let (buf_a, ptr_a) = host.upload_buffer(256).expect("upload buf A");
    let (buf_b, ptr_b) = host.upload_buffer(256).expect("upload buf B");
    unsafe {
        ptr_a.cast::<u32>().write(0xCAFE_0001);
        ptr_b.cast::<u32>().write(0xBEEF_0002);
    }

    // Default-heap UAV output buffer + readback buffer.
    let uav_buf: ID3D12Resource = unsafe {
        let mut r: Option<ID3D12Resource> = None;
        host.device
            .CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES {
                    Type: D3D12_HEAP_TYPE_DEFAULT,
                    ..Default::default()
                },
                D3D12_HEAP_FLAG_NONE,
                &D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                    Width: 256,
                    Height: 1,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                    Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                    ..Default::default()
                },
                D3D12_RESOURCE_STATE_COMMON,
                None,
                &mut r,
            )
            .expect("uav output buffer");
        r.unwrap()
    };
    let readback = host.read_back_buffer(256).expect("readback buffer");
    let uav_gpu = unsafe { uav_buf.GetGPUVirtualAddress() };

    // Record a closed compute HostList that binds `host_heap_a.heap` and reads `srv_slot_a`.
    let list = host.new_list().expect("compute host list");
    list.note_descriptor_gate(host_heap_a.gate());
    unsafe {
        list.list.SetDescriptorHeaps(&[Some(host_heap_a.heap.clone())]);
        list.list.SetComputeRootSignature(&root);
        list.list.SetPipelineState(&pso);
        list.list
            .SetComputeRootDescriptorTable(0, host_heap_a.gpu_handle(srv_slot_a));
        list.list.SetComputeRootUnorderedAccessView(1, uav_gpu);
        list.list.Dispatch(1, 1, 1);
        let to_copy = D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                    pResource: std::mem::transmute_copy(&uav_buf),
                    Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                    StateBefore: D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                    StateAfter: D3D12_RESOURCE_STATE_COPY_SOURCE,
                }),
            },
        };
        list.list.ResourceBarrier(&[to_copy]);
        list.list.CopyBufferRegion(&readback, 0, &uav_buf, 0, 4);
        let to_uav = D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                    pResource: std::mem::transmute_copy(&uav_buf),
                    Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                    StateBefore: D3D12_RESOURCE_STATE_COPY_SOURCE,
                    StateAfter: D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                }),
            },
        };
        list.list.ResourceBarrier(&[to_uav]);
    }
    list.close();

    let read_u32 = || -> u32 {
        let mut ptr: *mut std::ffi::c_void = std::ptr::null_mut();
        unsafe {
            readback.Map(0, None, Some(&mut ptr)).expect("map readback");
            let v = ptr.cast::<u32>().read();
            readback.Unmap(0, None);
            v
        }
    };

    // Numerical boundary verification: slot A -> 0xCAFE_0001, then overwrite -> 0xBEEF_0002.
    host_heap_a.raw_at(srv_slot_a, &buf_a, 0, 16);
    host.execute(&[&list]);
    assert_eq!(read_u32(), 0xCAFE_0001, "shader must read initial descriptor value 0xCAFE_0001");

    host_heap_a.raw_at(srv_slot_a, &buf_b, 0, 16);
    host.execute(&[&list]);
    assert_eq!(read_u32(), 0xBEEF_0002, "shader must read updated descriptor value 0xBEEF_0002");

    // Benchmark shader dispatches with 0 and 4 concurrent producers on UNRELATED heap B.
    for &producer_threads in &[0usize, 4] {
        for rep in 1..=REPS {
            let stop = Arc::new(AtomicBool::new(false));
            let measuring = Arc::new(AtomicBool::new(false));
            let start_barrier = Arc::new(Barrier::new(producer_threads + 1));
            let measured_writes = Arc::new(AtomicU64::new(0));
            let heap_b_addr = heap_b_obj as usize;

            let mut slots = Vec::with_capacity(producer_threads);
            for _ in 0..producer_threads {
                slots.push(host_heap_b.dynamic(1).expect("producer slot"));
            }
            let mut handles = Vec::with_capacity(producer_threads);
            for &slot_idx in &slots {
                let stop = Arc::clone(&stop);
                let measuring = Arc::clone(&measuring);
                let bar = Arc::clone(&start_barrier);
                let count = Arc::clone(&measured_writes);
                handles.push(std::thread::spawn(move || {
                    let h = crate::descriptor::heap(heap_b_addr as This)
                        .host()
                        .expect("heap B");
                    let mut local = Vec::with_capacity(8_192);
                    bar.wait();
                    while !stop.load(Ordering::Relaxed) {
                        if measuring.load(Ordering::Acquire) {
                            let t0 = Instant::now();
                            h.null_raw_at(slot_idx);
                            let dt = t0.elapsed().as_nanos() as u64;
                            if local.len() < 20_000 {
                                local.push(dt);
                            }
                            count.fetch_add(1, Ordering::Relaxed);
                        } else {
                            h.null_raw_at(slot_idx);
                        }
                    }
                    local
                }));
            }

            start_barrier.wait();
            for i in 0..5usize {
                if i % 2 == 0 {
                    host_heap_a.raw_at(srv_slot_a, &buf_a, 0, 16);
                } else {
                    host_heap_a.raw_at(srv_slot_a, &buf_b, 0, 16);
                }
                host.execute(&[&list]);
            }

            measured_writes.store(0, Ordering::Release);
            measuring.store(true, Ordering::Release);
            let wall_start = Instant::now();
            let mut sub_ns = Vec::with_capacity(20);
            for i in 0..20usize {
                let (buf, expected) = if i % 2 == 0 {
                    (&buf_a, 0xCAFE_0001u32)
                } else {
                    (&buf_b, 0xBEEF_0002u32)
                };
                let t0 = Instant::now();
                host_heap_a.raw_at(srv_slot_a, buf, 0, 16);
                host.execute(&[&list]);
                sub_ns.push(t0.elapsed().as_nanos() as u64);
                assert_eq!(read_u32(), expected, "numerical mismatch on shader dispatch {i}");
            }
            let wall_s = wall_start.elapsed().as_secs_f64();
            measuring.store(false, Ordering::Release);
            let writes = measured_writes.load(Ordering::Acquire);
            stop.store(true, Ordering::Release);

            let mut prod_ns = Vec::new();
            for h in handles {
                prod_ns.extend(h.join().expect("producer thread"));
            }
            let wps = writes as f64 / wall_s.max(1e-9);
            record_stats(
                "executed_gpu_shader",
                &format!("A.3_shader_dispatch_{producer_threads}p_unrelated_heap"),
                rep,
                summarize(&mut sub_ns),
                &format!(",\"wall_s\":{wall_s:.6},\"producers\":{producer_threads}"),
            );
            if producer_threads > 0 {
                record_stats(
                    "executed_gpu_shader",
                    &format!("A.3_producer_write_{producer_threads}p_unrelated_heap"),
                    rep,
                    summarize(&mut prod_ns),
                    &format!(
                        ",\"total_writes\":{writes},\"wall_s\":{wall_s:.6},\"writes_per_sec\":{wps:.1},\"producers\":{producer_threads}"
                    ),
                );
            }

            for slot_idx in slots {
                host_heap_b.release(slot_idx, 1);
            }
        }
    }

    host_heap_a.release(srv_slot_a, 1);
    release_com(heap_a_obj);
    release_com(heap_b_obj);
}

/// Phase 1 (Simulated CPU Lifetime Test): Explicitly distinguished from executed GPU work.
#[test]
#[ignore]
fn perf_audit_c_recording_lifetime() {
    if !run_with_watchdog(WATCHDOG_SECS) {
        return;
    }
    let Some(_host) = crate::host::host() else {
        std::process::exit(77);
    };
    println!("=== M3C-2S Phase 1 / Investigation C (Simulated CPU Recording Lifetime) ===");

    let allocator = crate::list::test_create_allocator();
    let heap_obj = crate::descriptor::test_shader_visible_heap(false, 64);
    let heap_id = crate::descriptor::heap(heap_obj).id();
    let host_heap = crate::descriptor::heap(heap_obj)
        .host()
        .expect("host view heap");
    let initial_free = host_heap.dynamic_free();
    let (mem0_priv, mem0_ws) = process_memory_bytes();

    const LIST_COUNT: usize = 64;
    const SLOTS_PER_LIST: u32 = 64;
    let mut lists = Vec::with_capacity(LIST_COUNT);
    for _ in 0..LIST_COUNT {
        let l = crate::list::test_create_list(allocator);
        let first = host_heap.dynamic(SLOTS_PER_LIST).expect("list dynamic slots");
        crate::list::test_track_list_dynamic(l, heap_id, first, SLOTS_PER_LIST);
        let p = crate::list::test_allocate_upload(l, 64 << 10, 256);
        assert!(!p.is_null());
        crate::list::test_close(l);
        lists.push(l);
    }
    for round in 1..=2 {
        let (mut detached, order) = crate::list::detach(&lists);
        for d in &mut detached {
            d.release_tables();
        }
        crate::list::recycle(detached, &order);
        let retained = initial_free - host_heap.dynamic_free();
        println!("[M3C-2S] kind=simulated_lifetime C.1_after_submit_round_{round}: retained_slots={retained}");
    }
    let mut reset_ns = Vec::with_capacity(LIST_COUNT);
    for &l in &lists {
        let t0 = Instant::now();
        assert_eq!(crate::list::test_reset(l, allocator), S_OK);
        reset_ns.push(t0.elapsed().as_nanos() as u64);
    }
    record_stats(
        "simulated_lifetime",
        "C.1_reset_64_closed_lists",
        1,
        summarize(&mut reset_ns),
        "",
    );

    let single = lists.pop().unwrap();
    for l in lists {
        release_com(l);
    }
    let mut delayed_reset_ns = Vec::with_capacity(100);
    let mut reclaim_ns = Vec::with_capacity(100);
    let mut peak_retained_slots = 0u32;
    for _ in 0..100 {
        let first = host_heap.dynamic(SLOTS_PER_LIST).expect("cycle slots");
        crate::list::test_track_list_dynamic(single, heap_id, first, SLOTS_PER_LIST);
        crate::list::test_close(single);
        let (mut in_flight, order) = crate::list::detach(&[single]);
        let t_reset = Instant::now();
        assert_eq!(crate::list::test_reset(single, allocator), S_OK);
        delayed_reset_ns.push(t_reset.elapsed().as_nanos() as u64);
        let second = host_heap.dynamic(SLOTS_PER_LIST).expect("overlap slots");
        crate::list::test_track_list_dynamic(single, heap_id, second, SLOTS_PER_LIST);
        peak_retained_slots = peak_retained_slots.max(initial_free - host_heap.dynamic_free());
        let t_reclaim = Instant::now();
        for d in &mut in_flight {
            d.release_tables();
        }
        crate::list::recycle(in_flight, &order);
        reclaim_ns.push(t_reclaim.elapsed().as_nanos() as u64);
        crate::list::test_close(single);
        assert_eq!(crate::list::test_reset(single, allocator), S_OK);
    }
    let (mem2_priv, mem2_ws) = process_memory_bytes();
    record_stats(
        "simulated_lifetime",
        "C.2_delayed_retirement_reset_100x",
        1,
        summarize(&mut delayed_reset_ns),
        &format!(
            ",\"peak_retained_slots\":{peak_retained_slots},\"delta_priv_kib\":{},\"delta_ws_kib\":{}",
            mem2_priv.saturating_sub(mem0_priv) / 1024,
            mem2_ws.saturating_sub(mem0_ws) / 1024
        ),
    );
    record_stats(
        "simulated_lifetime",
        "C.2_delayed_retirement_reclaim_100x",
        1,
        summarize(&mut reclaim_ns),
        "",
    );

    release_com(single);
    release_com(allocator);
    release_com(heap_obj);
}

/// Phase 3 (Non-ignored numerical WARP regression): Verifies that a real
/// `cs_5_1` compute shader reading a shader-visible `HostHeap` SRV observes
/// exact old and new descriptor contents (`0xCAFE_0001` then `0xBEEF_0002`)
/// across deferred publication and replay while 2 concurrent producers write the
/// same view heap, under a 30s child watchdog.
#[test]
fn shader_descriptor_boundary_numerical_readback() {
    if std::env::var_os("SCARLETT_NUMERICAL_CHILD").is_none() {
        let name = std::thread::current().name().unwrap().to_owned();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([&name, "--exact", "--nocapture", "--test-threads=1"])
            .env("SCARLETT_NUMERICAL_CHILD", "1")
            .env("SCARLETT_REPLAY_FIXTURE", "1")
            .env("VICTORY_LATE_WAIT", "1")
            .env("VICTORY_RELAY", "0")
            .env("VICTORY_D3D12_WARP", "1")
            .spawn()
            .expect("spawn numerical shader child");
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                if status.code() == Some(77) {
                    eprintln!("VICTORY_UNAVAILABLE: WARP host device required");
                    return;
                }
                assert!(status.success(), "numerical shader child exited {status}");
                return;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("WATCHDOG TIMEOUT (30s) in shader_descriptor_boundary_numerical_readback");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    let Some(host) = crate::host::host() else {
        std::process::exit(77);
    };
    let (root, pso) = build_descriptor_read_pso(&host.device);
    let heap_a_obj = crate::descriptor::test_shader_visible_heap(false, 64);
    let sampler_obj = crate::descriptor::test_shader_visible_heap(true, 8);
    let host_heap_a = crate::descriptor::heap(heap_a_obj).host().expect("heap A");
    let sampler_heap = crate::descriptor::heap(sampler_obj).host().unwrap();
    let srv_slot_a = host_heap_a.dynamic(1).expect("srv slot A");
    let (buf_a, ptr_a) = host.upload_buffer(256).expect("buf A");
    let (buf_b, ptr_b) = host.upload_buffer(256).expect("buf B");
    unsafe {
        ptr_a.cast::<u32>().write(0xCAFE_0001);
        ptr_b.cast::<u32>().write(0xBEEF_0002);
    }
    let uav_buf: ID3D12Resource = unsafe {
        let mut r: Option<ID3D12Resource> = None;
        host.device
            .CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES {
                    Type: D3D12_HEAP_TYPE_DEFAULT,
                    ..Default::default()
                },
                D3D12_HEAP_FLAG_NONE,
                &D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                    Width: 256,
                    Height: 1,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                    Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                    ..Default::default()
                },
                D3D12_RESOURCE_STATE_COMMON,
                None,
                &mut r,
            )
            .expect("uav buf");
        r.unwrap()
    };
    let readback = host.read_back_buffer(256).expect("readback");
    let uav_gpu = unsafe { uav_buf.GetGPUVirtualAddress() };
    let allocator = crate::list::test_create_allocator();
    let guest = crate::list::test_create_list(allocator);
    let list = crate::list::host_list(guest).unwrap();
    crate::list::test_track_list_dynamic(guest, crate::descriptor::heap(heap_a_obj).id(), srv_slot_a, 1);
    list.note_descriptor_gate(host_heap_a.gate());
    list.note_descriptor_gate(sampler_heap.gate());
    unsafe {
        list.list.SetDescriptorHeaps(&[Some(host_heap_a.heap.clone()), Some(sampler_heap.heap.clone())]);
        list.list.SetComputeRootSignature(&root);
        list.list.SetPipelineState(&pso);
        list.list
            .SetComputeRootDescriptorTable(0, host_heap_a.gpu_handle(srv_slot_a));
        list.list.SetComputeRootUnorderedAccessView(1, uav_gpu);
        list.list.Dispatch(1, 1, 1);
        let to_copy = D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                    pResource: std::mem::transmute_copy(&uav_buf),
                    Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                    StateBefore: D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                    StateAfter: D3D12_RESOURCE_STATE_COPY_SOURCE,
                }),
            },
        };
        list.list.ResourceBarrier(&[to_copy]);
        list.list.CopyBufferRegion(&readback, 0, &uav_buf, 0, 4);
        let to_uav = D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                    pResource: std::mem::transmute_copy(&uav_buf),
                    Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                    StateBefore: D3D12_RESOURCE_STATE_COPY_SOURCE,
                    StateAfter: D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                }),
            },
        };
        list.list.ResourceBarrier(&[to_uav]);
    }
    crate::list::test_close(guest);
    let read_u32 = || -> u32 {
        let mut ptr: *mut std::ffi::c_void = std::ptr::null_mut();
        unsafe {
            readback.Map(0, None, Some(&mut ptr)).unwrap();
            let v = ptr.cast::<u32>().read();
            readback.Unmap(0, None);
            v
        }
    };

    // Queue a production listed SRV batch while the destination heap is still
    // unsubmitted. Refresh the synthetic guest buffer through the normal path.
    let guest_buffer = crate::resource::test_buffer(256);
    let (memory, len) = crate::resource::buffer_bytes(guest_buffer).unwrap();
    unsafe { memory.cast::<u32>().write(0x1234_abcd) };
    let refresh = host.new_list().unwrap();
    let shadow = crate::shadow::find(memory as u64, len).unwrap();
    shadow.refresh(&refresh, memory as u64, len);
    refresh.close();
    host.execute(&[&refresh]);
    let mut record = [0u64; 4];
    let handle = record.as_mut_ptr() as u64;
    crate::descriptor::create_srv(std::ptr::null(), guest_buffer,
        &[39, 1, 5768, 0, 0, 0, 4, 0, 1, 0], handle);
    let words = crate::descriptor::record_at(handle).unwrap();
    let mut batch = crate::descriptor::host::CopyBatch::default();
    host_heap_a.make_listed_batched(list.recording_id(), words, srv_slot_a, &mut batch).unwrap();
    let other = crate::resource::test_buffer(256);
    crate::descriptor::create_srv(std::ptr::null(), other,
        &[39, 1, 5768, 0, 0, 0, 4, 0, 1, 0], handle);
    let temporary = host_heap_a.dynamic(1).unwrap();
    host_heap_a.make_listed(list.recording_id() + 1, crate::descriptor::record_at(handle).unwrap(), temporary).unwrap();
    host_heap_a.raw_at(srv_slot_a, &buf_a, 0, 16);

    // The independently signalled queue wait is bounded even if an assertion
    // fails. The publisher must encounter the actual direct fence before the
    // shader reading the previous descriptor is allowed to run.
    let pause = host.pause_warp_queue_for_test();
    let (notify, waiting) = std::sync::mpsc::channel();
    let release = std::thread::spawn(move || {
        let observed = waiting.recv_timeout(Duration::from_secs(5));
        unsafe { pause.Signal(1).unwrap() };
        observed.expect("batch flush must wait on the pending shader")
    });
    std::thread::scope(|scope| {
        let publisher = scope.spawn(|| {
            let deadline = Instant::now() + Duration::from_secs(4);
            while host_heap_a.gate().published_fence() == 0 {
                assert!(Instant::now() < deadline, "no pending descriptor fence");
                std::thread::yield_now();
            }
            crate::host::OBSERVE_DESCRIPTOR_WAIT.set(Some(notify));
            crate::descriptor::host::flush_copies(host_heap_a, &mut batch);
        });
        host.execute(&[list]);
        publisher.join().unwrap();
    });
    assert!(release.join().unwrap() > 0);
    assert_eq!(read_u32(), 0xCAFE_0001);
    host.execute(&[list]);
    assert_eq!(read_u32(), 0x1234_abcd);
    let stop = Arc::new(AtomicBool::new(false));
    let heap_b_addr = heap_a_obj as usize;
    let slot_b1 = host_heap_a.dynamic(1).unwrap();
    let slot_b2 = host_heap_a.dynamic(1).unwrap();
    let ready = Arc::new(Barrier::new(3));
    let mut producers = Vec::new();
    for s in [slot_b1, slot_b2] {
        let stop = Arc::clone(&stop);
        let ready = ready.clone();
        producers.push(std::thread::spawn(move || {
            let h = crate::descriptor::heap(heap_b_addr as This).host().unwrap();
            h.null_raw_at(s);
            ready.wait();
            while !stop.load(Ordering::Relaxed) {
                h.null_raw_at(s);
            }
        }));
    }

    ready.wait();
    for i in 0..32usize {
        let (buf, want) = if i % 2 == 0 {
            (&buf_a, 0xCAFE_0001u32)
        } else {
            (&buf_b, 0xBEEF_0002u32)
        };
        host_heap_a.raw_at(srv_slot_a, buf, 0, 16);
        host.execute(&[list]);
        assert_eq!(read_u32(), want, "numerical mismatch on boundary {i}");
    }

    stop.store(true, Ordering::Relaxed);
    for p in producers {
        p.join().unwrap();
    }
    host_heap_a.raw_at(srv_slot_a, &buf_a, 0, 16);
    let before_reset = host_heap_a.dynamic_free();
    let pause = host.pause_warp_queue_for_test();
    let (resume, paused) = std::sync::mpsc::channel();
    let safety = std::thread::spawn(move || {
        let result = paused.recv_timeout(Duration::from_secs(5));
        unsafe { pause.Signal(1).unwrap() };
        result.expect("reset must finish before WARP resumes");
    });
    let (detached, order) = crate::list::detach(&[guest]);
    host.execute_late(detached, order);
    let point = host_heap_a.gate().published_fence();
    assert!(point > crate::host::completed_direct_fence());
    assert_eq!(sampler_heap.gate().published_fence(), point);
    assert_eq!(crate::list::test_reset(guest, allocator), S_OK);
    assert_eq!(host_heap_a.dynamic_free(), before_reset);
    resume.send(()).unwrap();
    safety.join().unwrap();
    crate::host::settle_for_fence();
    assert_eq!(read_u32(), 0xCAFE_0001);
    release_com(guest);
    release_com(allocator);
    host_heap_a.release(temporary, 1);
    host_heap_a.release(slot_b1, 1);
    host_heap_a.release(slot_b2, 1);

    release_com(heap_a_obj);
    release_com(sampler_obj);
    release_com(guest_buffer);
    release_com(other);
}

#[test]
fn dynamic_allocator_warp_shader_reads_new_value_after_valid_reuse() {
    if std::env::var_os("SCARLETT_REUSE_NUMERICAL_CHILD").is_none() {
        let name = std::thread::current().name().unwrap().to_owned();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([&name, "--exact", "--nocapture", "--test-threads=1"])
            .env("SCARLETT_REUSE_NUMERICAL_CHILD", "1")
            .env("SCARLETT_REPLAY_FIXTURE", "1")
            .env("VICTORY_LATE_WAIT", "1")
            .env("VICTORY_RELAY", "0")
            .env("VICTORY_D3D12_WARP", "1")
            .spawn()
            .expect("spawn reuse numerical shader child");
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                if status.code() == Some(77) {
                    eprintln!("VICTORY_UNAVAILABLE: WARP host device required");
                    return;
                }
                assert!(status.success(), "reuse numerical shader child exited {status}");
                return;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("WATCHDOG TIMEOUT (30s) in dynamic_allocator_warp_shader_reads_new_value_after_valid_reuse");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    let Some(host) = crate::host::host() else {
        std::process::exit(77);
    };
    let (root, pso) = build_descriptor_read_pso(&host.device);
    let heap_obj = crate::descriptor::test_shader_visible_heap(false, 64);
    let sampler_obj = crate::descriptor::test_shader_visible_heap(true, 8);
    let host_heap = crate::descriptor::heap(heap_obj).host().expect("view heap");
    let sampler_heap = crate::descriptor::heap(sampler_obj).host().expect("sampler heap");

    let (buf_a, ptr_a) = host.upload_buffer(256).expect("buf A");
    let (buf_b, ptr_b) = host.upload_buffer(256).expect("buf B");
    unsafe {
        ptr_a.cast::<u32>().write(0xCAFE_0001);
        ptr_b.cast::<u32>().write(0xBEEF_0002);
    }
    let uav_buf: ID3D12Resource = unsafe {
        let mut r: Option<ID3D12Resource> = None;
        host.device
            .CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES {
                    Type: D3D12_HEAP_TYPE_DEFAULT,
                    ..Default::default()
                },
                D3D12_HEAP_FLAG_NONE,
                &D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                    Width: 256,
                    Height: 1,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                    Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                    ..Default::default()
                },
                D3D12_RESOURCE_STATE_COMMON,
                None,
                &mut r,
            )
            .expect("uav buf");
        r.unwrap()
    };
    let readback = host.read_back_buffer(256).expect("readback");
    let uav_gpu = unsafe { uav_buf.GetGPUVirtualAddress() };

    let dispatch_and_read = |slot: u32, buf: &ID3D12Resource| -> u32 {
        host_heap.raw_at(slot, buf, 0, 256);
        let list = host.new_list().expect("new list");
        list.note_descriptor_gate(host_heap.gate());
        list.note_descriptor_gate(sampler_heap.gate());
        unsafe {
            list.list
                .SetDescriptorHeaps(&[Some(host_heap.heap.clone()), Some(sampler_heap.heap.clone())]);
            list.list.SetComputeRootSignature(&root);
            list.list.SetPipelineState(&pso);
            list.list
                .SetComputeRootDescriptorTable(0, host_heap.gpu_handle(slot));
            list.list.SetComputeRootUnorderedAccessView(1, uav_gpu);
            list.list.Dispatch(1, 1, 1);
            let to_copy = D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
                Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                Anonymous: D3D12_RESOURCE_BARRIER_0 {
                    Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                        pResource: std::mem::transmute_copy(&uav_buf),
                        Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                        StateBefore: D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                        StateAfter: D3D12_RESOURCE_STATE_COPY_SOURCE,
                    }),
                },
            };
            list.list.ResourceBarrier(&[to_copy]);
            list.list.CopyBufferRegion(&readback, 0, &uav_buf, 0, 4);
            let to_uav = D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
                Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                Anonymous: D3D12_RESOURCE_BARRIER_0 {
                    Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                        pResource: std::mem::transmute_copy(&uav_buf),
                        Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                        StateBefore: D3D12_RESOURCE_STATE_COPY_SOURCE,
                        StateAfter: D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                    }),
                },
            };
            list.list.ResourceBarrier(&[to_uav]);
        }
        list.close();
        host.execute(&[&list]);
        unsafe {
            let mut mapped: *mut std::ffi::c_void = std::ptr::null_mut();
            readback.Map(0, None, Some(&mut mapped)).expect("map readback");
            let val = mapped.cast::<u32>().read();
            readback.Unmap(0, None);
            val
        }
    };

    // Pin a sentinel block after `slot_a` so releasing `slot_a` creates a 1-slot
    // best-fit hole that MUST be reused by the next `dynamic(1)`.
    let slot_a = host_heap.dynamic(1).expect("slot A");
    let sentinel = host_heap.dynamic(4).expect("sentinel");
    let val1 = dispatch_and_read(slot_a, &buf_a);
    assert_eq!(val1, 0xCAFE_0001, "first dispatch must read buf_a");

    // Release `slot_a` after confirmed GPU completion and reallocate.
    host_heap.release(slot_a, 1);
    let slot_reused = host_heap.dynamic(1).expect("reused slot");
    assert_eq!(
        slot_reused, slot_a,
        "best-fit allocator must deterministically reuse the released 1-slot hole"
    );

    let val2 = dispatch_and_read(slot_reused, &buf_b);
    assert_eq!(
        val2, 0xBEEF_0002,
        "after retirement and valid reuse of the same dynamic slot, WARP shader must read buf_b"
    );

    host_heap.release(slot_reused, 1);
    host_heap.release(sentinel, 4);
    assert_eq!(host_heap.dynamic_free(), host_heap.dynamic_count());
    release_com(heap_obj);
    release_com(sampler_obj);
}

#[test]
fn dynamic_allocator_warp_reads_after_repeated_reuse_and_delayed_retirement() {
    if std::env::var_os("SCARLETT_REUSE_RETIRE_CHILD").is_none() {
        let name = std::thread::current().name().unwrap().to_owned();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([&name, "--exact", "--nocapture", "--test-threads=1"])
            .env("SCARLETT_REUSE_RETIRE_CHILD", "1")
            .env("SCARLETT_REPLAY_FIXTURE", "1")
            .env("VICTORY_LATE_WAIT", "1")
            .env("VICTORY_RELAY", "0")
            .env("VICTORY_D3D12_WARP", "1")
            .spawn()
            .expect("spawn reuse/retire numerical shader child");
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                if status.code() == Some(77) {
                    eprintln!("VICTORY_UNAVAILABLE: WARP host device required");
                    return;
                }
                assert!(status.success(), "reuse/retire numerical shader child exited {status}");
                return;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("WATCHDOG TIMEOUT (30s) in dynamic_allocator_warp_reads_after_repeated_reuse_and_delayed_retirement");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    let Some(host) = crate::host::host() else {
        std::process::exit(77);
    };
    let (root, pso) = build_descriptor_read_pso(&host.device);
    let heap_obj = crate::descriptor::test_shader_visible_heap(false, 64);
    let sampler_obj = crate::descriptor::test_shader_visible_heap(true, 8);
    let host_heap = crate::descriptor::heap(heap_obj).host().expect("view heap");
    let sampler_heap = crate::descriptor::heap(sampler_obj).host().expect("sampler heap");

    let uav_buf: ID3D12Resource = unsafe {
        let mut r: Option<ID3D12Resource> = None;
        host.device
            .CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES {
                    Type: D3D12_HEAP_TYPE_DEFAULT,
                    ..Default::default()
                },
                D3D12_HEAP_FLAG_NONE,
                &D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                    Width: 256,
                    Height: 1,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                    Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                    ..Default::default()
                },
                D3D12_RESOURCE_STATE_COMMON,
                None,
                &mut r,
            )
            .expect("uav buf");
        r.unwrap()
    };
    let readback = host.read_back_buffer(256).expect("readback");
    let uav_gpu = unsafe { uav_buf.GetGPUVirtualAddress() };

    let dispatch_and_read = |slot: u32, buf: Option<&ID3D12Resource>| -> u32 {
        if let Some(buf) = buf {
            host_heap.raw_at(slot, buf, 0, 256);
        }
        let list = host.new_list().expect("new list");
        list.note_descriptor_gate(host_heap.gate());
        list.note_descriptor_gate(sampler_heap.gate());
        unsafe {
            list.list
                .SetDescriptorHeaps(&[Some(host_heap.heap.clone()), Some(sampler_heap.heap.clone())]);
            list.list.SetComputeRootSignature(&root);
            list.list.SetPipelineState(&pso);
            list.list
                .SetComputeRootDescriptorTable(0, host_heap.gpu_handle(slot));
            list.list.SetComputeRootUnorderedAccessView(1, uav_gpu);
            list.list.Dispatch(1, 1, 1);
            let to_copy = D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
                Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                Anonymous: D3D12_RESOURCE_BARRIER_0 {
                    Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                        pResource: std::mem::transmute_copy(&uav_buf),
                        Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                        StateBefore: D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                        StateAfter: D3D12_RESOURCE_STATE_COPY_SOURCE,
                    }),
                },
            };
            list.list.ResourceBarrier(&[to_copy]);
            list.list.CopyBufferRegion(&readback, 0, &uav_buf, 0, 4);
            let to_uav = D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
                Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                Anonymous: D3D12_RESOURCE_BARRIER_0 {
                    Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                        pResource: std::mem::transmute_copy(&uav_buf),
                        Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                        StateBefore: D3D12_RESOURCE_STATE_COPY_SOURCE,
                        StateAfter: D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                    }),
                },
            };
            list.list.ResourceBarrier(&[to_uav]);
        }
        list.close();
        host.execute(&[&list]);
        unsafe {
            let mut mapped: *mut std::ffi::c_void = std::ptr::null_mut();
            readback.Map(0, None, Some(&mut mapped)).expect("map readback");
            let val = mapped.cast::<u32>().read();
            readback.Unmap(0, None);
            val
        }
    };

    // M3C-2AR: every buffer below is owned only by the slot that views it
    // (the local handle is dropped right after the view is written), so each
    // release hands its buffer to the delayed retirement queue. A neighbour
    // in the same 64-bit occupancy word must keep its resource and value
    // across all of it.
    let slot_a = host_heap.dynamic(1).expect("slot A");
    let neighbour = host_heap.dynamic(4).expect("neighbour");
    assert_eq!(neighbour, slot_a + 1, "neighbour shares slot A's occupancy word");
    let (buf_n, ptr_n) = host.upload_buffer(256).expect("neighbour buffer");
    unsafe { ptr_n.cast::<u32>().write(0xC0DE_0003) };
    host_heap.raw_at(neighbour, &buf_n, 0, 256);
    drop(buf_n);
    assert_eq!(host_heap.test_kept(neighbour), (true, true));
    assert_eq!(dispatch_and_read(neighbour, None), 0xC0DE_0003, "neighbour value");

    let mut slot = slot_a;
    let first = {
        let (buf, ptr) = host.upload_buffer(256).expect("buffer 0");
        unsafe { ptr.cast::<u32>().write(0xCAFE_0001) };
        dispatch_and_read(slot, Some(&buf))
    };
    assert_eq!(first, 0xCAFE_0001, "first dispatch must read the first buffer");
    for round in 0..8u32 {
        assert_eq!(host_heap.test_kept(slot), (true, true), "round {round}: slot holds its buffer");
        // The dispatch has completed (`execute` waits): a legitimate release.
        host_heap.release(slot, 1);
        assert_eq!(host_heap.test_kept(slot), (false, false), "round {round}: release detached the buffer");
        assert_eq!(host_heap.test_kept(neighbour), (true, true), "round {round}: neighbour detached");
        slot = host_heap.dynamic(1).expect("reuse");
        assert_eq!(slot, slot_a, "best fit reuses the 1-slot hole");
        let value = 0x5EED_0000 | round;
        let (buf, ptr) = host.upload_buffer(256).expect("round buffer");
        unsafe { ptr.cast::<u32>().write(value) };
        let read = dispatch_and_read(slot, Some(&buf));
        assert_eq!(read, value, "round {round}: reused slot must read the new buffer");
        // `buf` drops here: the slot is now its only owner.
    }
    // The neighbour's view was written once, before all of the above; its
    // buffer has no owner but the slot. It must still read its own value.
    assert_eq!(dispatch_and_read(neighbour, None), 0xC0DE_0003, "neighbour value after 8 reuse rounds");
    host_heap.release(slot, 1);
    host_heap.release(neighbour, 4);
    assert_eq!(host_heap.test_kept(neighbour), (false, false));
    assert_eq!(host_heap.dynamic_free(), host_heap.dynamic_count());
    release_com(heap_obj);
    release_com(sampler_obj);
}

/// Phase 4 (M3C-2A): Dynamic descriptor allocator benchmark across
/// 25%, 50%, 75%, 90%, 95%, 99%, and 99.9% occupancy, variable contiguous
/// sizes, fragmented heaps, recovery latency, and 1/2/4/8 concurrent producers.
/// Runs with warmup, 3 repetitions, independent 120s watchdog, and JSONL output.
#[test]
#[ignore]
fn perf_audit_b_dynamic_allocator() {
    if !run_with_watchdog(120) {
        return;
    }
    let Some(_) = crate::host::host() else {
        std::process::exit(77);
    };
    println!("=== M3C-2A Phase 4: Dynamic Descriptor Allocator Benchmark ===");

    const BLOCK: u32 = 16;
    let occ_permille: &[(u32, &str)] = &[
        (250, "25%"),
        (500, "50%"),
        (750, "75%"),
        (900, "90%"),
        (950, "95%"),
        (990, "99%"),
        (999, "99.9%"),
    ];

    for &(permille, occ_label) in occ_permille {
        for rep in 1..=REPS {
            let heap_obj = crate::descriptor::test_shader_visible_heap(false, 64);
            let host_heap = crate::descriptor::heap(heap_obj)
                .host()
                .expect("host view heap");
            let cap = host_heap.dynamic_count();
            let total_blocks = cap / BLOCK;

            let mut blocks = Vec::with_capacity(total_blocks as usize);
            for _ in 0..total_blocks {
                blocks.push(host_heap.dynamic(BLOCK).expect("fill blocks"));
            }
            let mut kept = Vec::new();
            for (i, slot_idx) in blocks.into_iter().enumerate() {
                if (i % 1000) < (permille as usize) {
                    kept.push((slot_idx, BLOCK));
                } else {
                    host_heap.release(slot_idx, BLOCK);
                }
            }

            let sizes = [1u32, 4, 8, 16, 32, 64];
            let mut active: Vec<(u32, u32)> = Vec::new();
            for i in 0..30usize {
                let n = sizes[i % sizes.len()];
                if let Some(s) = host_heap.dynamic(n) {
                    active.push((s, n));
                }
                if active.len() > 8 {
                    let (old, old_n) = active.remove(0);
                    host_heap.release(old, old_n);
                }
            }
            for (s, n) in active.drain(..) {
                host_heap.release(s, n);
            }

            let mut alloc_ns = Vec::with_capacity(300);
            let mut refused = 0usize;
            let mut succeeded = 0usize;
            let wall_start = Instant::now();
            for i in 0..300usize {
                let n = sizes[i % sizes.len()];
                if i % 3 == 0 && !active.is_empty() {
                    let (old, old_n) = active.remove(0);
                    host_heap.release(old, old_n);
                }
                let t0 = Instant::now();
                let got = host_heap.dynamic(n);
                alloc_ns.push(t0.elapsed().as_nanos() as u64);
                match got {
                    Some(s) => {
                        succeeded += 1;
                        active.push((s, n));
                    }
                    None => {
                        refused += 1;
                    }
                }
            }
            let wall_s = wall_start.elapsed().as_secs_f64();
            let ops_per_sec = 300.0 / wall_s.max(1e-9);
            let refusal_pct = (refused as f64 / 300.0) * 100.0;

            for (s, n) in active.drain(..) {
                host_heap.release(s, n);
            }
            let mut released_run = 0u32;
            while released_run < 64 {
                let Some((s, n)) = kept.pop() else { break };
                host_heap.release(s, n);
                released_run += n;
            }
            let t_rec = Instant::now();
            let recovered = host_heap.dynamic(64);
            let rec_us = t_rec.elapsed().as_nanos() as f64 / 1_000.0;
            if let Some(s) = recovered {
                host_heap.release(s, 64);
            }

            record_stats(
                "allocator_fragmented",
                &format!("B.1_frag_occ={occ_label}"),
                rep,
                summarize(&mut alloc_ns),
                &format!(
                    ",\"occ\":\"{occ_label}\",\"ok\":{succeeded},\"refused\":{refused},\"refusal_pct\":{refusal_pct:.2},\"ops_per_sec\":{ops_per_sec:.1},\"recovery_us\":{rec_us:.3},\"recovered\":{}",
                    recovered.is_some()
                ),
            );

            for (s, n) in kept.drain(..) {
                host_heap.release(s, n);
            }
            assert_eq!(host_heap.dynamic_free(), cap);
            release_com(heap_obj);
        }
    }

    for &(permille, occ_label) in &[(750u32, "75%"), (950, "95%"), (990, "99%"), (999, "99.9%")] {
        for &threads in &[1usize, 2, 4, 8] {
            for rep in 1..=REPS {
                let heap_obj = crate::descriptor::test_shader_visible_heap(false, 64);
                let host_heap = crate::descriptor::heap(heap_obj)
                    .host()
                    .expect("host view heap");
                let cap = host_heap.dynamic_count();
                let total_blocks = cap / BLOCK;
                let mut blocks = Vec::with_capacity(total_blocks as usize);
                for _ in 0..total_blocks {
                    blocks.push(host_heap.dynamic(BLOCK).expect("conc fill"));
                }
                let mut kept = Vec::new();
                for (i, slot_idx) in blocks.into_iter().enumerate() {
                    if (i % 1000) < (permille as usize) {
                        kept.push((slot_idx, BLOCK));
                    } else {
                        host_heap.release(slot_idx, BLOCK);
                    }
                }

                const OPS_PER_THREAD: usize = 100;
                let bar = Arc::new(Barrier::new(threads));
                let heap_addr = heap_obj as usize;
                let wall_start = Instant::now();
                let mut handles = Vec::with_capacity(threads);
                for tid in 0..threads {
                    let bar = Arc::clone(&bar);
                    handles.push(std::thread::spawn(move || {
                        let h = crate::descriptor::heap(heap_addr as This)
                            .host()
                            .expect("heap");
                        let sizes = [1u32, 4, 8, 16, 32];
                        bar.wait();
                        for i in 0..10usize {
                            let n = sizes[(i + tid) % sizes.len()];
                            if let Some(s) = h.dynamic(n) {
                                h.release(s, n);
                            }
                        }
                        bar.wait();
                        let mut ns = Vec::with_capacity(OPS_PER_THREAD);
                        let mut refused = 0usize;
                        for i in 0..OPS_PER_THREAD {
                            let n = sizes[(i + tid) % sizes.len()];
                            let t0 = Instant::now();
                            let got = h.dynamic(n);
                            ns.push(t0.elapsed().as_nanos() as u64);
                            if let Some(s) = got {
                                h.release(s, n);
                            } else {
                                refused += 1;
                            }
                        }
                        (ns, refused)
                    }));
                }
                let mut all_ns = Vec::with_capacity(threads * OPS_PER_THREAD);
                let mut total_refused = 0usize;
                for jh in handles {
                    let (ns, r) = jh.join().expect("conc thread");
                    all_ns.extend(ns);
                    total_refused += r;
                }
                let wall_s = wall_start.elapsed().as_secs_f64();
                let total_ops = threads * OPS_PER_THREAD;
                let ops_per_sec = total_ops as f64 / wall_s.max(1e-9);
                let rate = (total_refused as f64 / total_ops as f64) * 100.0;
                record_stats(
                    "allocator_concurrent",
                    &format!("B.2_conc_{threads}t_occ={occ_label}"),
                    rep,
                    summarize(&mut all_ns),
                    &format!(
                        ",\"threads\":{threads},\"occ\":\"{occ_label}\",\"refused\":{total_refused},\"refusal_pct\":{rate:.2},\"ops_per_sec\":{ops_per_sec:.1}"
                    ),
                );

                for (s, n) in kept.drain(..) {
                    host_heap.release(s, n);
                }
                assert_eq!(host_heap.dynamic_free(), cap);
                release_com(heap_obj);
            }
        }
    }
}

/// Phase 5 (M3D): Representative synthetic submission, transition, and
/// cross-queue transfer benchmark for baseline vs M3D A/B comparison.
#[test]
#[ignore]
fn perf_audit_m3d_queue_and_subresource() {
    use windows::core::Interface;
    if !run_with_watchdog(600) {
        return;
    }
    let scale: usize = std::env::var("VICTORY_M3D_BENCH_SCALE").ok().and_then(|v| v.parse().ok()).unwrap_or(10).max(1);
    let Some(host) = crate::host::host() else {
        eprintln!("VICTORY_UNAVAILABLE: WARP host device required");
        return;
    };
    const REPS: usize = 3;
    println!("=== M3D Phase 5: Queue Sync & Subresource Transition Benchmark ===");

    // Create 32 synthetic guest textures (64x64 RGBA8, 4 mip levels) backed by host copies.
    let mut textures = Vec::new();
    for _ in 0..32usize {
        let r = crate::resource::test_texture_2d(64, 64, 1, 4, 28, 1); // R8G8B8A8_UNORM, ALLOW_RENDER_TARGET
        let _ = crate::resource::host_copy(r).expect("WARP host texture");
        textures.push(r);
    }

    for rep in 1..=REPS {
        // 1. Resource transition recording overhead (32 textures x 8 state changes = 256 transitions).
        let mut trans_ns = Vec::with_capacity(64);
        let list = host.new_list().expect("new list");
        for iter in 0..(10 + 64 * scale) {
            let t0 = Instant::now();
            for &tex in &textures {
                let st = if iter % 2 == 0 { 0x4 } else { 0x80 }; // RENDER_TARGET <-> PIXEL_SHADER_RESOURCE
                crate::list::ensure_state(&list, tex, st);
            }
            let elapsed = t0.elapsed().as_nanos() as u64;
            if iter >= 10 {
                trans_ns.push(elapsed);
            }
        }
        list.close();
        host.execute(&[&list]);
        record_stats(
            "m3d_transition",
            "M3D.1_whole_transitions_32tex",
            rep,
            summarize(&mut trans_ns),
            ",\"textures\":32",
        );

        // 2. Direct-queue submission & prelude overhead (25 submissions touching 8 textures).
        let mut submit_ns = Vec::with_capacity(25);
        for iter in 0..(5 + 25 * scale) {
            let l = host.new_list().expect("sub list");
            let st = if iter % 2 == 0 { 0x400 } else { 0x80 };
            for &tex in &textures[..8] {
                crate::list::ensure_state(&l, tex, st);
            }
            l.close();
            let t0 = Instant::now();
            host.execute(&[&l]);
            let elapsed = t0.elapsed().as_nanos() as u64;
            if iter >= 5 {
                submit_ns.push(elapsed);
            }
        }
        record_stats(
            "m3d_submit",
            "M3D.2_direct_submit_8tex_prelude",
            rep,
            summarize(&mut submit_ns),
            ",\"textures\":8",
        );

        // 3. Cross-queue COPY -> DIRECT transfer with explicit GPU Signal/Wait (1 MiB x 16 transfers).
        const XFER_BYTES: u64 = 1 << 20;
        let copy_queue: ID3D12CommandQueue = unsafe {
            host.device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                    Type: D3D12_COMMAND_LIST_TYPE_COPY,
                    ..Default::default()
                })
                .expect("copy queue")
        };
        let copy_alloc: ID3D12CommandAllocator = unsafe {
            host.device
                .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_COPY)
                .expect("copy alloc")
        };
        let copy_list: ID3D12GraphicsCommandList = unsafe {
            host.device
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_COPY, &copy_alloc, None)
                .expect("copy list")
        };
        unsafe { copy_list.Close().unwrap() };
        let copy_fence: ID3D12Fence = unsafe {
            host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("copy fence")
        };
        let (src_up, _) = host.upload_buffer(XFER_BYTES).expect("up");
        let dst_rb = host.read_back_buffer(XFER_BYTES).expect("rb");
        let mid_buf: ID3D12Resource = unsafe {
            let mut r: Option<ID3D12Resource> = None;
            host.device
                .CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                    D3D12_HEAP_FLAG_NONE,
                    &D3D12_RESOURCE_DESC {
                        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                        Width: XFER_BYTES,
                        Height: 1,
                        DepthOrArraySize: 1,
                        MipLevels: 1,
                        SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                        ..Default::default()
                    },
                    D3D12_RESOURCE_STATE_COMMON,
                    None,
                    &mut r,
                )
                .expect("mid buf");
            r.unwrap()
        };
        let mut xfer_ns = Vec::with_capacity(16);
        let mut fence_val = 0u64;
        let xfers = 4 + 16 * scale;
        let mut wall_start = Instant::now();
        for iter in 0..xfers {
            if iter == 4 {
                wall_start = Instant::now();
            }
            let t0 = Instant::now();
            fence_val += 1;
            unsafe {
                copy_alloc.Reset().unwrap();
                copy_list.Reset(&copy_alloc, None).unwrap();
                copy_list.CopyBufferRegion(&mid_buf, 0, &src_up, 0, XFER_BYTES);
                copy_list.Close().unwrap();
                copy_queue.ExecuteCommandLists(&[Some(copy_list.cast().unwrap())]);
                copy_queue.Signal(&copy_fence, fence_val).unwrap();
                host.queue().Wait(&copy_fence, fence_val).unwrap();
            }
            let dlist = host.new_list().expect("dlist");
            unsafe {
                dlist.list.CopyBufferRegion(&dst_rb, 0, &mid_buf, 0, XFER_BYTES);
            }
            dlist.close();
            host.execute(&[&dlist]);
            let elapsed = t0.elapsed().as_nanos() as u64;
            if iter >= 4 {
                xfer_ns.push(elapsed);
            }
        }
        let wall_s = wall_start.elapsed().as_secs_f64();
        let mb_s = ((xfers - 4) as f64 * (XFER_BYTES as f64) / (1024.0 * 1024.0)) / wall_s.max(1e-9);
        record_stats(
            "m3d_cross_queue",
            "M3D.3_copy_to_direct_1mib_xfer",
            rep,
            summarize(&mut xfer_ns),
            &format!(",\"mib_per_sec\":{mb_s:.1}"),
        );
    }

    // M3D.4 (M3D-R): textures in mixed states. Each iteration moves one level
    // of each of 32 four-level textures on its own, then all back to
    // whole-resource use (one barrier per differing level), and submits.
    let mut mixed_textures = Vec::new();
    for _ in 0..32usize {
        let r = crate::resource::test_texture_2d(64, 64, 1, 4, 28, 1);
        let _ = crate::resource::host_copy(r).expect("WARP host texture");
        mixed_textures.push(r);
    }
    for rep in 1..=REPS {
        let mut record_ns = Vec::new();
        let mut submit_ns = Vec::new();
        for iter in 0..(5 + 25 * scale) {
            let l = host.new_list().expect("mixed list");
            let t0 = Instant::now();
            for &tex in &mixed_textures {
                let _ = crate::list::ensure_subresource_state(&l, tex, (iter % 4) as u32, 0x80);
                let _ = crate::list::ensure_state(&l, tex, 0x4);
            }
            let recorded = t0.elapsed().as_nanos() as u64;
            l.close();
            let t1 = Instant::now();
            host.execute(&[&l]);
            let submitted = t1.elapsed().as_nanos() as u64;
            if iter >= 5 {
                record_ns.push(recorded);
                submit_ns.push(submitted);
            }
        }
        record_stats("m3d_mixed", "M3D.4_mixed_record_32tex", rep, summarize(&mut record_ns), ",\"textures\":32");
        record_stats("m3d_mixed", "M3D.4_mixed_submit_32tex", rep, summarize(&mut submit_ns), ",\"textures\":32");
    }
    for r in mixed_textures {
        release_com(r);
    }

    for r in textures {
        release_com(r);
    }
}
