//! Scarlett M3C-2P — Reproducible WARP performance audit harnesses for:
//! - Investigation A: Descriptor publication gate (`DescriptorAccess`, `descriptor_write`, `send_with_descriptors`)
//! - Investigation B: Dynamic descriptor allocator (`HostHeap::dynamic` / `HostHeap::release`)
//! - Investigation C: Recording lifetime (closed list ownership, repeated execution, delayed retirement)
//!
//! Run in release mode on WARP:
//! ```powershell
//! $env:VICTORY_D3D12_WARP = '1'
//! cargo +1.98.1 test --release --locked -p victory-gpu --lib perf_audit -- --ignored --nocapture --test-threads=1
//! ```

use std::sync::{
    Arc, Barrier,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::time::Instant;

use crate::object::{S_OK, This, slot};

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

fn print_stats(label: &str, s: Stats) {
    println!(
        "[M3C-2P] {label}: n={} median={:.2}us p95={:.2}us p99={:.2}us max={:.2}us mean={:.2}us",
        s.count, s.median_us, s.p95_us, s.p99_us, s.max_us, s.mean_us
    );
}

fn release_com(o: This) {
    let f = slot::<extern "system" fn(This) -> u32>(o, 0x10);
    assert_eq!(f(o), 0);
}

/// Process private bytes (commit) and working set in bytes, best-effort via Win32.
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
        fn K32GetProcessMemoryInfo(
            process: isize,
            counters: *mut CountersEx,
            cb: u32,
        ) -> i32;
    }
    let mut c = CountersEx {
        cb: std::mem::size_of::<CountersEx>() as u32,
        ..Default::default()
    };
    // Current process pseudo-handle is -1.
    let ok = unsafe { K32GetProcessMemoryInfo(-1, &mut c, c.cb) };
    if ok != 0 {
        (c.private_usage as u64, c.working_set_size as u64)
    } else {
        (0, 0)
    }
}

/// Investigation A: Descriptor publication gate & concurrent submission / producer contention.
#[test]
#[ignore]
fn perf_audit_a_publication_gate() {
    let Some(host) = crate::host::host() else {
        eprintln!("VICTORY_UNAVAILABLE: WARP host device required");
        return;
    };
    println!("=== M3C-2P Investigation A: Descriptor Publication Gate ===");

    // Create two completely unrelated shader-visible view heaps.
    let heap_a_obj = crate::descriptor::test_shader_visible_heap(false, 64);
    let heap_b_obj = crate::descriptor::test_shader_visible_heap(false, 64);
    let host_heap_b = crate::descriptor::heap(heap_b_obj)
        .host()
        .expect("host view heap B");
    let dyn_slot_b = host_heap_b.dynamic(4).expect("dynamic slots on heap B");

    // A.1: Uncontended fresh dynamic descriptor write latency (null_raw_at).
    for _ in 0..1_000 {
        host_heap_b.null_raw_at(dyn_slot_b);
    }
    let mut samples = Vec::with_capacity(5_000);
    for _ in 0..5_000 {
        let t0 = Instant::now();
        host_heap_b.null_raw_at(dyn_slot_b);
        samples.push(t0.elapsed().as_nanos() as u64);
    }
    print_stats("A.1 uncontended_null_raw_at", summarize(&mut samples));

    // Prepare a real WARP GPU workload (4 MiB CopyBufferRegion) on a closed HostList.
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

    // Baseline: uncontended synchronous GPU submission latency (no descriptor writers).
    for _ in 0..5 {
        host.execute(&[&list_gpu]);
    }
    let mut base_sub = Vec::with_capacity(30);
    for _ in 0..30 {
        let t0 = Instant::now();
        host.execute(&[&list_gpu]);
        base_sub.push(t0.elapsed().as_nanos() as u64);
    }
    print_stats("A.2a baseline_sync_submit_0_producers", summarize(&mut base_sub));

    // A.2b: Concurrent producers writing fresh dynamic slots on UNRELATED heap B
    // while submitter runs real WARP GPU submissions (1, 2, 4 producer threads).
    for &producer_threads in &[1usize, 2, 4] {
        let stop = Arc::new(AtomicBool::new(false));
        let start_barrier = Arc::new(Barrier::new(producer_threads + 1));
        let total_writes = Arc::new(AtomicU64::new(0));
        let heap_b_addr = heap_b_obj as usize;

        // Reserve one exclusive dynamic slot per producer thread on heap B.
        let mut slots = Vec::with_capacity(producer_threads);
        for _ in 0..producer_threads {
            slots.push(host_heap_b.dynamic(1).expect("producer slot"));
        }

        let mut handles = Vec::with_capacity(producer_threads);
        for &slot_idx in &slots {
            let stop = Arc::clone(&stop);
            let bar = Arc::clone(&start_barrier);
            let count = Arc::clone(&total_writes);
            handles.push(std::thread::spawn(move || {
                let h = crate::descriptor::heap(heap_b_addr as This)
                    .host()
                    .expect("heap B");
                let mut local = Vec::with_capacity(4_096);
                bar.wait();
                while !stop.load(Ordering::Relaxed) {
                    let t0 = Instant::now();
                    h.null_raw_at(slot_idx);
                    let dt = t0.elapsed().as_nanos() as u64;
                    if local.len() < 20_000 {
                        local.push(dt);
                    }
                    count.fetch_add(1, Ordering::Relaxed);
                }
                local
            }));
        }

        start_barrier.wait();
        // Warmup 5 submissions under contention, then measure 25 submissions.
        for _ in 0..5 {
            host.execute(&[&list_gpu]);
        }
        let mut sub_ns = Vec::with_capacity(25);
        let wall_start = Instant::now();
        for _ in 0..25 {
            let t0 = Instant::now();
            host.execute(&[&list_gpu]);
            sub_ns.push(t0.elapsed().as_nanos() as u64);
        }
        let wall_s = wall_start.elapsed().as_secs_f64();
        stop.store(true, Ordering::Relaxed);

        let mut prod_ns = Vec::new();
        for h in handles {
            prod_ns.extend(h.join().expect("producer thread"));
        }
        let writes = total_writes.load(Ordering::Relaxed);
        print_stats(
            &format!("A.2b submit_sync_{producer_threads}p_unrelated_heap"),
            summarize(&mut sub_ns),
        );
        print_stats(
            &format!("A.2b producer_write_{producer_threads}p_unrelated_heap"),
            summarize(&mut prod_ns),
        );
        println!(
            "[M3C-2P] A.2b_{producer_threads}p throughput: total_writes={} wall={:.3}s writes/s={:.0}",
            writes,
            wall_s,
            writes as f64 / wall_s.max(1e-9)
        );

        for slot_idx in slots {
            host_heap_b.release(slot_idx, 1);
        }
    }

    host_heap_b.release(dyn_slot_b, 4);
    release_com(heap_a_obj);
    release_com(heap_b_obj);
}

/// Investigation B: Dynamic descriptor allocator complexity, fragmentation, and concurrency.
#[test]
#[ignore]
fn perf_audit_b_dynamic_allocator() {
    let Some(_) = crate::host::host() else {
        eprintln!("VICTORY_UNAVAILABLE: WARP host device required");
        return;
    };
    println!("=== M3C-2P Investigation B: Dynamic Descriptor Allocator ===");

    let heap_obj = crate::descriptor::test_shader_visible_heap(false, 64);
    let host_heap = crate::descriptor::heap(heap_obj)
        .host()
        .expect("host view heap");
    let cap = host_heap.dynamic_count();
    println!("[M3C-2P] B.0 dynamic_capacity={cap} initial_free={}", host_heap.dynamic_free());

    // B.1: Contiguous occupancy sweep (25%, 50%, 75%, 90%, 95%, 99%)
    // Fill a contiguous prefix to the target occupancy, then run 200 warmup + 1,000 timed
    // release/reacquire pairs of size 8.
    for &occ_pct in &[25u32, 50, 75, 90, 95, 99] {
        let target_used = ((u64::from(cap) * u64::from(occ_pct)) / 100) as u32;
        let mut pinned: Vec<(u32, u32)> = Vec::new();
        let mut used = 0u32;
        while used + 64 <= target_used {
            let s = host_heap.dynamic(64).expect("fill prefix");
            pinned.push((s, 64));
            used += 64;
        }
        if target_used > used {
            let rem = target_used - used;
            if let Some(s) = host_heap.dynamic(rem) {
                pinned.push((s, rem));
            }
        }

        // Steady-state release/reacquire of size 8 (tail available).
        let mut held = host_heap.dynamic(8).expect("initial pair slot");
        for _ in 0..200 {
            host_heap.release(held, 8);
            held = host_heap.dynamic(8).expect("warmup pair");
        }
        let mut pair_ns = Vec::with_capacity(1_000);
        let mut refusals = 0usize;
        for _ in 0..1_000 {
            let t0 = Instant::now();
            host_heap.release(held, 8);
            if let Some(next) = host_heap.dynamic(8) {
                held = next;
            } else {
                refusals += 1;
            }
            pair_ns.push(t0.elapsed().as_nanos() as u64);
        }
        host_heap.release(held, 8);
        print_stats(
            &format!("B.1 contiguous_occ={occ_pct}%_pair_n8 (refusals={refusals})"),
            summarize(&mut pair_ns),
        );

        // Release prefix cleanly before next occupancy level.
        for (s, n) in pinned.drain(..) {
            host_heap.release(s, n);
        }
        assert_eq!(host_heap.dynamic_free(), cap);
    }

    // B.1b: Wrap-around scan at 25%, 50%, 75%, 90%, 95%, 99% occupancy:
    // Pin the first `occ_pct`% AND the final tail so the ONLY free region is a
    // single contiguous window of 64 slots; each release/reacquire forces the
    // next-fit cursor to wrap around all occupied slots.
    for &occ_pct in &[25u32, 50, 75, 90, 95, 99] {
        let heap_b1b = crate::descriptor::test_shader_visible_heap(false, 64);
        let hh = crate::descriptor::heap(heap_b1b).host().expect("heap b1b");
        let cap_b = hh.dynamic_count();
        let target_used = ((u64::from(cap_b) * u64::from(occ_pct)) / 100) as u32;
        // Allocate `target_used` slots in 64-slot chunks, then keep only the last
        // `target_used` slots pinned so free space is strictly at the front, forcing
        // cursor wrap-around across the entire occupied block on every allocation.
        let mut pinned = Vec::new();
        let hole = hh.dynamic(64).expect("front hole");
        let mut used = 0u32;
        while used + 64 <= target_used {
            let s = hh.dynamic(64).expect("occ fill");
            pinned.push((s, 64));
            used += 64;
        }
        // Release the front 64-slot hole; cursor sits at `64 + used`.
        // Also pin the remaining tail past `64 + used` so only `hole` (64 slots) is free
        // when measuring a full wrap scan across `occ_pct`% of the heap.
        // Wait: to keep true occupancy == occ_pct%, leave `(100 - occ_pct)%` free at the
        // front and pin `occ_pct%` at the tail, then advance cursor to the start of the
        // pinned tail by allocating & freeing from the front.
        hh.release(hole, 64);
        let mut front_free = Vec::new();
        let tail_free = cap_b.saturating_sub(64 + used);
        if tail_free >= 64 {
            // Leave tail free? No: we want `occ_pct%` occupied and `(100 - occ_pct)%` free,
            // with `n = 8` scanning across the occupied band when cursor hits it.
            // Allocate 8-slot pairs inside the front hole while cursor wraps across `used`.
            let mut rem = tail_free;
            while rem >= 64 {
                let s = hh.dynamic(64).expect("tail fill");
                front_free.push((s, 64));
                rem -= 64;
            }
            // Now free enough from `front_free`? No, keeping `used` slots pinned right after
            // `hole` and freeing `front_free` makes cursor sit at end of `pinned`!
            // Instead, test the exact Codex near-full worst case at `occ_pct%` by pinning
            // `used` slots right after `hole` and allocating `n=16` while releasing `n=8`
            // (so `n=16` must scan past the `used` occupied slots).
            for (s, n) in front_free.drain(..) {
                hh.release(s, n);
            }
        }
        // Measure 200 pairs where cursor starts at the beginning of the `occ_pct%` occupied band
        // (achieved by allocating `n=64` right before `pinned` and releasing it).
        let mut scan_ns = Vec::with_capacity(200);
        let mut held = hh.dynamic(64).expect("wrap slot");
        for _ in 0..20 {
            hh.release(held, 64);
            held = hh.dynamic(64).expect("warmup wrap");
        }
        for _ in 0..200 {
            let t0 = Instant::now();
            hh.release(held, 64);
            held = hh.dynamic(64).expect("timed wrap");
            scan_ns.push(t0.elapsed().as_nanos() as u64);
        }
        hh.release(held, 64);
        print_stats(
            &format!("B.1b wrap_occ={occ_pct}%_pair_n64"),
            summarize(&mut scan_ns),
        );
        for (s, n) in pinned {
            hh.release(s, n);
        }
        release_com(heap_b1b);
    }

    // B.2: Fragmented heap + variable-sized contiguous allocations at 25%, 50%, 75%, 90%, 95%, 99%.
    // Use a fresh heap per occupancy level so `cursor == 0` and checkerboard fill is exact.
    const BLOCK: u32 = 16;
    for &occ_pct in &[25u32, 50, 75, 90, 95, 99] {
        let heap_b2 = crate::descriptor::test_shader_visible_heap(false, 64);
        let host_heap = crate::descriptor::heap(heap_b2).host().expect("heap b2");
        let cap = host_heap.dynamic_count();
        let total_blocks = cap / BLOCK;
        let mut blocks = Vec::with_capacity(total_blocks as usize);
        for _ in 0..total_blocks {
            blocks.push(host_heap.dynamic(BLOCK).expect("checkerboard fill"));
        }
        // Keep `occ_pct`% of blocks pinned, evenly spread across the heap so holes are fragmented.
        let mut kept = Vec::new();
        for (i, slot_idx) in blocks.into_iter().enumerate() {
            if (i % 100) < (occ_pct as usize) {
                kept.push((slot_idx, BLOCK));
            } else {
                host_heap.release(slot_idx, BLOCK);
            }
        }

        // Variable-sized requests: [1, 4, 8, 16, 32, 64].
        // At >= 90% checkerboard occupancy with BLOCK=16, holes are at most 16 slots wide
        // (until adjacent holes exist), so n=32 and n=64 trigger full-ring scans and refusals!
        let sizes = [1u32, 4, 8, 16, 32, 64];
        let mut active: Vec<(u32, u32)> = Vec::new();
        // Warmup 30 ops.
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
        for i in 0..300usize {
            let n = sizes[i % sizes.len()];
            // Interleave a release every 3rd op to exercise `too_long = u32::MAX` reset!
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
        let refusal_pct = (refused as f64 / 300.0) * 100.0;
        print_stats(
            &format!(
                "B.2 fragmented_occ={occ_pct}%_var_n1..64 (ok={succeeded} refused={refused} rate={refusal_pct:.1}%)"
            ),
            summarize(&mut alloc_ns),
        );

        // Measure recovery: release 4 adjacent kept blocks and time a n=64 allocation.
        for (s, n) in active.drain(..) {
            host_heap.release(s, n);
        }
        let mut released_run = 0u32;
        while released_run < 256 {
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
        println!(
            "[M3C-2P] B.2 recovery_occ={occ_pct}%: n=64 recovered={} latency={:.2}us",
            recovered.is_some(),
            rec_us
        );

        for (s, n) in kept.drain(..) {
            host_heap.release(s, n);
        }
        assert_eq!(host_heap.dynamic_free(), cap);
        release_com(heap_b2);
    }

    // B.3: Concurrent producers (4 threads) at 75%, 90%, 95%, 99% occupancy.
    for &occ_pct in &[75u32, 90, 95, 99] {
        let heap_b3 = crate::descriptor::test_shader_visible_heap(false, 64);
        let host_heap = crate::descriptor::heap(heap_b3).host().expect("heap b3");
        let cap = host_heap.dynamic_count();
        let total_blocks = cap / BLOCK;
        let mut blocks = Vec::with_capacity(total_blocks as usize);
        for _ in 0..total_blocks {
            blocks.push(host_heap.dynamic(BLOCK).expect("conc fill"));
        }
        let mut kept = Vec::new();
        for (i, slot_idx) in blocks.into_iter().enumerate() {
            if (i % 100) < (occ_pct as usize) {
                kept.push((slot_idx, BLOCK));
            } else {
                host_heap.release(slot_idx, BLOCK);
            }
        }

        const THREADS: usize = 4;
        const OPS_PER_THREAD: usize = 150;
        let bar = Arc::new(Barrier::new(THREADS));
        let heap_addr = heap_b3 as usize;
        let mut handles = Vec::with_capacity(THREADS);
        for tid in 0..THREADS {
            let bar = Arc::clone(&bar);
            handles.push(std::thread::spawn(move || {
                let h = crate::descriptor::heap(heap_addr as This)
                    .host()
                    .expect("heap");
                let sizes = [1u32, 4, 8, 16, 32];
                let mut ns = Vec::with_capacity(OPS_PER_THREAD);
                let mut refused = 0usize;
                bar.wait();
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
        let mut all_ns = Vec::with_capacity(THREADS * OPS_PER_THREAD);
        let mut total_refused = 0usize;
        for jh in handles {
            let (ns, r) = jh.join().expect("conc allocator thread");
            all_ns.extend(ns);
            total_refused += r;
        }
        let rate = (total_refused as f64 / (THREADS * OPS_PER_THREAD) as f64) * 100.0;
        print_stats(
            &format!("B.3 concurrent_4t_occ={occ_pct}% (refused={total_refused} rate={rate:.1}%)"),
            summarize(&mut all_ns),
        );

        for (s, n) in kept.drain(..) {
            host_heap.release(s, n);
        }
        assert_eq!(host_heap.dynamic_free(), cap);
        release_com(heap_b3);
    }

    release_com(heap_obj);
}

/// Investigation C: Recording lifetime, closed command-list retention, repeated execution, and reset cycles.
#[test]
#[ignore]
fn perf_audit_c_recording_lifetime() {
    let Some(host) = crate::host::host() else {
        eprintln!("VICTORY_UNAVAILABLE: WARP host device required");
        return;
    };
    println!("=== M3C-2P Investigation C: Recording Lifetime & Retention ===");

    let allocator = crate::list::test_create_allocator();
    let heap_obj = crate::descriptor::test_shader_visible_heap(false, 64);
    let heap_id = crate::descriptor::heap(heap_obj).id();
    let host_heap = crate::descriptor::heap(heap_obj)
        .host()
        .expect("host view heap");
    let initial_free = host_heap.dynamic_free();
    let (mem0_priv, mem0_ws) = process_memory_bytes();

    // C.1: Pool of 64 closed command lists, each owning 64 dynamic slots + a 64 KiB upload buffer.
    // Submit each list twice without Reset(), measure retained slots and memory.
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

    let free_after_record = host_heap.dynamic_free();
    let (mem1_priv, mem1_ws) = process_memory_bytes();
    println!(
        "[M3C-2P] C.1 after_record_64_lists: retained_slots={} (expected={}) delta_priv_kib={} delta_ws_kib={}",
        initial_free - free_after_record,
        LIST_COUNT as u32 * SLOTS_PER_LIST,
        mem1_priv.saturating_sub(mem0_priv) / 1024,
        mem1_ws.saturating_sub(mem0_ws) / 1024
    );

    // Submit all 64 closed lists TWICE without Reset(), completing & recycling each batch.
    for round in 1..=2 {
        let (mut detached, order) = crate::list::detach(&lists);
        for d in &mut detached {
            d.release_tables();
        }
        crate::list::recycle(detached, &order);
        let retained = initial_free - host_heap.dynamic_free();
        println!(
            "[M3C-2P] C.1 after_submit_round_{round}_unreset: retained_slots={retained}"
        );
    }

    // Reset all 64 lists and measure reclamation latency.
    let mut reset_ns = Vec::with_capacity(LIST_COUNT);
    for &l in &lists {
        let t0 = Instant::now();
        assert_eq!(crate::list::test_reset(l, allocator), S_OK);
        reset_ns.push(t0.elapsed().as_nanos() as u64);
    }
    print_stats("C.1 reset_64_closed_lists", summarize(&mut reset_ns));
    println!(
        "[M3C-2P] C.1 after_reset_all: retained_slots={}",
        initial_free - host_heap.dynamic_free()
    );

    // C.2: Repeated recording/reset cycles (100 cycles) with delayed retirement
    // (submit -> immediately Reset() while previous Detached is still in flight -> re-record -> retire previous).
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

        // Detach (simulating in-flight GPU submission).
        let (mut in_flight, order) = crate::list::detach(&[single]);

        // Reset guest list while submission is STILL in flight (allocates a second HostList + State).
        let t_reset = Instant::now();
        assert_eq!(crate::list::test_reset(single, allocator), S_OK);
        delayed_reset_ns.push(t_reset.elapsed().as_nanos() as u64);

        // Record new slots into the reset list BEFORE previous submission retires.
        let second = host_heap.dynamic(SLOTS_PER_LIST).expect("overlap slots");
        crate::list::test_track_list_dynamic(single, heap_id, second, SLOTS_PER_LIST);
        let retained_now = initial_free - host_heap.dynamic_free();
        peak_retained_slots = peak_retained_slots.max(retained_now);

        // Retire previous in-flight submission.
        let t_reclaim = Instant::now();
        for d in &mut in_flight {
            d.release_tables();
        }
        crate::list::recycle(in_flight, &order);
        reclaim_ns.push(t_reclaim.elapsed().as_nanos() as u64);

        // Close and reset `single` to clear `second` for next cycle.
        crate::list::test_close(single);
        assert_eq!(crate::list::test_reset(single, allocator), S_OK);
    }
    let (mem2_priv, mem2_ws) = process_memory_bytes();
    print_stats("C.2 delayed_retirement_reset_100x", summarize(&mut delayed_reset_ns));
    print_stats("C.2 delayed_retirement_reclaim_100x", summarize(&mut reclaim_ns));
    println!(
        "[M3C-2P] C.2 summary: peak_retained_slots={peak_retained_slots} final_retained_slots={} delta_priv_kib={} delta_ws_kib={}",
        initial_free - host_heap.dynamic_free(),
        mem2_priv.saturating_sub(mem0_priv) / 1024,
        mem2_ws.saturating_sub(mem0_ws) / 1024
    );

    release_com(single);
    release_com(allocator);
    release_com(heap_obj);
    let _ = host;
}
