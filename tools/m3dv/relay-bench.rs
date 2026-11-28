//! M3D-V integration gate: relay-mode synchronization benchmark (review tool).
//!
//! Not compiled by default. To run it, copy this file to
//! `crates/victory-gpu/src/m3dv_gate_bench.rs`, add
//! `#[cfg(all(windows, test))] mod m3dv_gate_bench;` after `mod m3dr_tests;` in
//! `crates/victory-gpu/src/lib.rs`, then in PowerShell:
//!
//! ```powershell
//! $env:VICTORY_D3D12_WARP = '1'
//! $env:VICTORY_BENCH_JSONL = "$PWD\target\m3dv-bench\run.jsonl"
//! cargo +1.98.1 test --release --locked -p victory-gpu --lib m3dv_gate_bench::m3dv_gate_relay_bench -- --exact --ignored --nocapture --test-threads=1
//! ```
//!
//! Remove both again afterwards. Results and method: `docs/m3d-integration.md`.
//!
//! What it measures:
//!
//! `base` reproduces the approved baseline's copy-queue relay fetch
//! (`5439e1f` `relay_card_back`: `ExecuteCommandLists` + `Signal` on the copy
//! queue, CPU-confirmed wait, nothing published, no direct-queue check).
//! `m3dv` runs the production functions of `3dc095f`:
//! `relay_fetch_on_copy_queue` under `queue_order()` (direct-queue `Signal` of
//! `direct_sync`, copy-queue `Wait` on it, Execute, Signal, publish), the same
//! CPU-confirmed wait, `relay_fetch_done`; and on the direct side
//! `order_behind_relay_fetch` under `queue_order()` before each submission.
//! Runs in a watched child (`perf_audit::run_with_watchdog`).

use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::Interface;

fn pct(v: &mut [u64], q: f64) -> f64 {
    v.sort_unstable();
    v[((v.len() - 1) as f64 * q) as usize] as f64 / 1e3
}

fn emit(line: String) {
    println!("[M3D-V-BENCH] {line}");
    if let Ok(path) = std::env::var("VICTORY_BENCH_JSONL") {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(f, "{line}");
        }
    }
}

struct Rig {
    copy_queue: ID3D12CommandQueue,
    copy_alloc: ID3D12CommandAllocator,
    copy_list: ID3D12GraphicsCommandList,
    fetch_fence: ID3D12Fence,
    direct_sync: ID3D12Fence,
    direct_fence: ID3D12Fence,
    event: windows::Win32::Foundation::HANDLE,
    shadow: ID3D12Resource,
    back: ID3D12Resource,
    busy_src: ID3D12Resource,
    busy_dst: ID3D12Resource,
    sent: u64,
    direct_sent: u64,
}

const FETCH: u64 = 4 << 20;
const BUSY: u64 = 64 << 20;

fn default_buffer(host: &crate::host::Host, bytes: u64) -> ID3D12Resource {
    // SAFETY: plain creation.
    unsafe {
        let mut r: Option<ID3D12Resource> = None;
        host.device
            .CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                D3D12_HEAP_FLAG_NONE,
                &D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                    Width: bytes,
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
            .unwrap();
        r.unwrap()
    }
}

impl Rig {
    fn new(host: &crate::host::Host) -> Rig {
        // SAFETY: plain object creation.
        unsafe {
            let copy_queue: ID3D12CommandQueue = host
                .device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_COPY, ..Default::default() })
                .unwrap();
            let copy_alloc: ID3D12CommandAllocator = host.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_COPY).unwrap();
            let copy_list: ID3D12GraphicsCommandList =
                host.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_COPY, &copy_alloc, None).unwrap();
            copy_list.Close().unwrap();
            let fence = || -> ID3D12Fence { host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap() };
            Rig {
                copy_queue,
                copy_alloc,
                copy_list,
                fetch_fence: fence(),
                direct_sync: fence(),
                direct_fence: fence(),
                event: CreateEventW(None, false, false, None).unwrap(),
                shadow: default_buffer(host, FETCH),
                back: host.read_back_buffer(FETCH).unwrap(),
                busy_src: default_buffer(host, BUSY),
                busy_dst: default_buffer(host, BUSY),
                sent: 0,
                direct_sent: 0,
            }
        }
    }

    fn record_fetch(&self) -> [Option<ID3D12CommandList>; 1] {
        // SAFETY: the worker's own allocator and list; the last fetch has run.
        unsafe {
            self.copy_alloc.Reset().unwrap();
            self.copy_list.Reset(&self.copy_alloc, None).unwrap();
            self.copy_list.CopyBufferRegion(&self.back, 0, &self.shadow, 0, FETCH);
            self.copy_list.Close().unwrap();
        }
        [Some(self.copy_list.cast().unwrap())]
    }

    fn confirm(&self, fence: &ID3D12Fence, value: u64) {
        assert!(crate::host::Host::confirmed_wait(fence, value, self.event, "bench wait"));
    }

    /// One relay fetch; returns (ns to put it on the queue, ns until confirmed complete).
    fn fetch(&mut self, host: &crate::host::Host, m3dv: bool) -> (u64, u64) {
        let lists = self.record_fetch();
        self.sent += 1;
        let t0 = Instant::now();
        if m3dv {
            let order = crate::host::queue_order();
            crate::host::relay_fetch_on_copy_queue(
                &order,
                host.queue(),
                &self.copy_queue,
                &lists,
                &self.fetch_fence,
                &self.direct_sync,
                self.sent,
            )
            .unwrap();
        } else {
            // SAFETY: live queue, list and fence.
            unsafe {
                self.copy_queue.ExecuteCommandLists(&lists);
                self.copy_queue.Signal(&self.fetch_fence, self.sent).unwrap();
            }
        }
        let queued = t0.elapsed().as_nanos() as u64;
        self.confirm(&self.fetch_fence, self.sent);
        if m3dv {
            crate::host::relay_fetch_done(self.sent);
        }
        (queued, t0.elapsed().as_nanos() as u64)
    }

    /// A direct-queue submission of `list` as the submission thread makes it;
    /// returns the CPU ns from the check to the Signal.
    fn submit(&mut self, host: &crate::host::Host, list: &crate::host::HostList, m3dv: bool) -> u64 {
        self.direct_sent += 1;
        let t0 = Instant::now();
        let order = m3dv.then(crate::host::queue_order);
        if let Some(order) = order.as_ref() {
            crate::host::order_behind_relay_fetch(host.queue(), order);
        }
        // SAFETY: a closed list; live queue and fence.
        unsafe {
            host.queue().ExecuteCommandLists(&[Some(list.list.cast().unwrap())]);
            host.queue().Signal(&self.direct_fence, self.direct_sent).unwrap();
        }
        drop(order);
        t0.elapsed().as_nanos() as u64
    }

    fn busy_list(&self, host: &crate::host::Host) -> crate::host::HostList {
        let list = host.new_list().unwrap();
        // SAFETY: an open list; live buffers.
        unsafe { list.list.CopyBufferRegion(&self.busy_dst, 0, &self.busy_src, 0, BUSY) };
        list.close();
        list
    }

    fn small_list(&self, host: &crate::host::Host) -> crate::host::HostList {
        let list = host.new_list().unwrap();
        // SAFETY: an open list; live buffers (writes the shadow, as card sends do).
        unsafe { list.list.CopyBufferRegion(&self.shadow, 0, &self.busy_src, 0, 4096) };
        list.close();
        list
    }
}

#[test]
#[ignore]
fn m3dv_gate_relay_bench() {
    if !crate::perf_audit::run_with_watchdog(900) {
        return;
    }
    let Some(host) = crate::host::host() else {
        eprintln!("VICTORY_UNAVAILABLE: WARP host device required");
        return;
    };
    let tag = std::env::var("VICTORY_BENCH_TAG").unwrap_or_default();
    let n: usize = std::env::var("VICTORY_M3DV_N").ok().and_then(|v| v.parse().ok()).unwrap_or(200);
    for rep in 1..=3 {
        for &m3dv in &[false, true] {
            let side = if m3dv { "m3dv" } else { "base" };
            let mut rig = Rig::new(host);
            // Warmup.
            for _ in 0..10 {
                rig.fetch(host, m3dv);
            }
            // R.1: fetch with an idle direct queue.
            let (mut q, mut done) = (Vec::new(), Vec::new());
            let started = Instant::now();
            for _ in 0..n {
                let (a, b) = rig.fetch(host, m3dv);
                q.push(a);
                done.push(b);
            }
            let secs = started.elapsed().as_secs_f64();
            let mib_s = (n as f64 * FETCH as f64 / (1 << 20) as f64) / secs;
            emit(format!(
                "{{\"tag\":\"{tag}\",\"side\":\"{side}\",\"rep\":{rep},\"label\":\"R.1_fetch_idle_direct\",\"n\":{n},\"queue_p50_us\":{:.2},\"done_p50_us\":{:.1},\"done_p95_us\":{:.1},\"mib_per_s\":{mib_s:.1}}}",
                pct(&mut q, 0.5), pct(&mut done.clone(), 0.5), pct(&mut done, 0.95)
            ));
            // R.2: fetch right after a 64 MiB direct-queue copy was dispatched (in flight).
            let busy = rig.busy_list(host);
            let (mut q, mut done, mut busy_done) = (Vec::new(), Vec::new(), Vec::new());
            for _ in 0..(n / 4).max(20) {
                let b0 = Instant::now();
                rig.submit(host, &busy, false);
                let (a, b) = rig.fetch(host, m3dv);
                q.push(a);
                done.push(b);
                let v = rig.direct_sent;
                rig.confirm(&rig.direct_fence.clone(), v);
                busy_done.push(b0.elapsed().as_nanos() as u64);
            }
            emit(format!(
                "{{\"tag\":\"{tag}\",\"side\":\"{side}\",\"rep\":{rep},\"label\":\"R.2_fetch_behind_busy_direct\",\"n\":{},\"done_p50_us\":{:.1},\"done_p95_us\":{:.1},\"busy_and_fetch_p50_us\":{:.1}}}",
                done.len(), pct(&mut done.clone(), 0.5), pct(&mut done, 0.95), pct(&mut busy_done, 0.5)
            ));
            // R.3: CPU submission latency of a small direct list (a card send),
            // with no fetch pending, and while a published fetch is still pending.
            let small = rig.small_list(host);
            let mut idle = Vec::new();
            for _ in 0..n {
                idle.push(rig.submit(host, &small, m3dv));
                let v = rig.direct_sent;
                rig.confirm(&rig.direct_fence.clone(), v);
            }
            let mut behind = Vec::new();
            for _ in 0..(n / 4).max(20) {
                // A fetch in flight: queued, not yet confirmed.
                let lists = rig.record_fetch();
                rig.sent += 1;
                if m3dv {
                    let order = crate::host::queue_order();
                    crate::host::relay_fetch_on_copy_queue(&order, host.queue(), &rig.copy_queue, &lists, &rig.fetch_fence, &rig.direct_sync, rig.sent).unwrap();
                } else {
                    // SAFETY: as in `fetch`.
                    unsafe {
                        rig.copy_queue.ExecuteCommandLists(&lists);
                        rig.copy_queue.Signal(&rig.fetch_fence, rig.sent).unwrap();
                    }
                }
                behind.push(rig.submit(host, &small, m3dv));
                let (s, d) = (rig.sent, rig.direct_sent);
                rig.confirm(&rig.fetch_fence.clone(), s);
                if m3dv {
                    crate::host::relay_fetch_done(s);
                }
                rig.confirm(&rig.direct_fence.clone(), d);
            }
            emit(format!(
                "{{\"tag\":\"{tag}\",\"side\":\"{side}\",\"rep\":{rep},\"label\":\"R.3_submit_cpu\",\"idle_p50_us\":{:.2},\"idle_p95_us\":{:.2},\"pending_p50_us\":{:.2},\"pending_p95_us\":{:.2}}}",
                pct(&mut idle.clone(), 0.5), pct(&mut idle, 0.95), pct(&mut behind.clone(), 0.5), pct(&mut behind, 0.95)
            ));
            // SAFETY: the event of ours.
            unsafe {
                let _ = WaitForSingleObject(rig.event, 0);
                let _ = windows::Win32::Foundation::CloseHandle(rig.event);
            }
            let _ = Duration::ZERO;
        }
    }
}
