//! Scarlett M3C-2AR — extended dynamic descriptor allocator benchmark.
//!
//! Uses only `HostHeap::{dynamic, release, dynamic_free, dynamic_count}` so the
//! identical file compiles against the approved integration baseline and the
//! candidate allocator. Differences from the M3C-2A `perf_audit_b_dynamic_allocator`:
//!
//! - Time-bounded windows (`VICTORY_ALLOC_BENCH_MS`, default 1000 ms per point)
//!   instead of 100 timed operations per thread, and `VICTORY_ALLOC_BENCH_REPS`
//!   (default 5) independent repetitions, each on a freshly created heap.
//! - The throughput window starts after every producer has finished its warmup
//!   and passed a start barrier, and ends at the last producer's final
//!   operation: thread creation, warmup and teardown are excluded.
//! - Allocation and release latencies are recorded separately (log-linear
//!   histogram, under 0.8 % bucket error, exact maximum).
//! - Each producer keeps a short FIFO of live allocations, so the pool sees
//!   interleaved allocation and release rather than alloc-then-free pairs.
//! - The occupancy actually present is sampled about every millisecond during
//!   the window (min / mean / max) rather than assumed from the fill pattern.
//!
//! Run in release mode on WARP:
//! ```powershell
//! $env:VICTORY_D3D12_WARP = '1'
//! $env:VICTORY_BENCH_JSONL = "$PWD\target\m3c2ar-alloc.jsonl"
//! cargo +1.98.1 test --release --locked -p victory-gpu --lib perf_alloc_review -- --ignored --nocapture --test-threads=1
//! ```

use std::collections::VecDeque;
use std::io::Write;
use std::sync::{
    Arc, Barrier,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

use crate::object::{This, slot};

fn env_u64(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(default)
}

/// Log-linear latency histogram: exact below 1,024 ns, then 128 sub-buckets
/// per power of two (relative bucket width < 0.8 %).
struct Hist {
    buckets: Vec<u64>,
    count: u64,
    sum: u128,
    max: u64,
}

impl Hist {
    const SUB: u32 = 7;

    fn new() -> Self {
        Self {
            buckets: vec![0; 1024 + 54 * 128],
            count: 0,
            sum: 0,
            max: 0,
        }
    }

    fn index(v: u64) -> usize {
        if v < 1024 {
            return v as usize;
        }
        let e = 63 - v.leading_zeros();
        let mantissa = (v >> (e - Self::SUB)) & ((1 << Self::SUB) - 1);
        1024 + ((e - 10) as usize) * 128 + mantissa as usize
    }

    fn lower(i: usize) -> u64 {
        if i < 1024 {
            return i as u64;
        }
        let e = (i - 1024) / 128 + 10;
        let mantissa = ((i - 1024) % 128) as u64;
        (1u64 << e) | (mantissa << (e as u32 - Self::SUB))
    }

    fn add(&mut self, v: u64) {
        self.buckets[Self::index(v)] += 1;
        self.count += 1;
        self.sum += u128::from(v);
        self.max = self.max.max(v);
    }

    fn merge(&mut self, other: &Hist) {
        for (a, b) in self.buckets.iter_mut().zip(&other.buckets) {
            *a += b;
        }
        self.count += other.count;
        self.sum += other.sum;
        self.max = self.max.max(other.max);
    }

    /// The `q`-quantile (0..=1) in microseconds.
    fn quantile_us(&self, q: f64) -> f64 {
        if self.count == 0 {
            return 0.0;
        }
        let rank = ((self.count - 1) as f64 * q).floor() as u64;
        let mut seen = 0u64;
        for (i, &c) in self.buckets.iter().enumerate() {
            seen += c;
            if seen > rank {
                return Self::lower(i).min(self.max) as f64 / 1_000.0;
            }
        }
        self.max as f64 / 1_000.0
    }

    fn json(&self, prefix: &str) -> String {
        let mean = if self.count == 0 {
            0.0
        } else {
            self.sum as f64 / self.count as f64 / 1_000.0
        };
        format!(
            ",\"{prefix}_n\":{},\"{prefix}_p50_us\":{:.3},\"{prefix}_p95_us\":{:.3},\"{prefix}_p99_us\":{:.3},\"{prefix}_max_us\":{:.3},\"{prefix}_mean_us\":{mean:.3}",
            self.count,
            self.quantile_us(0.50),
            self.quantile_us(0.95),
            self.quantile_us(0.99),
            self.max as f64 / 1_000.0,
        )
    }
}

fn emit(record: &str) {
    println!("[M3C-2AR] {record}");
    let Ok(path) = std::env::var("VICTORY_BENCH_JSONL") else {
        return;
    };
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = writeln!(f, "{record}");
    }
}

fn release_com(o: This) {
    let f = slot::<extern "system" fn(This) -> u32>(o, 0x10);
    assert_eq!(f(o), 0);
}

#[derive(Default)]
struct Producer {
    alloc: Option<Hist>,
    release: Option<Hist>,
    allocs: u64,
    releases: u64,
    refused: u64,
    end: Option<Instant>,
}

#[test]
#[ignore]
fn perf_alloc_review_extended() {
    let Some(_) = crate::host::host() else {
        eprintln!("VICTORY_UNAVAILABLE: WARP host device required");
        return;
    };
    const BLOCK: u32 = 16;
    const LIVE: usize = 4;
    const WARMUP_OPS: usize = 2_000;
    let window = Duration::from_millis(env_u64("VICTORY_ALLOC_BENCH_MS", 1_000));
    let reps = env_u64("VICTORY_ALLOC_BENCH_REPS", 5) as usize;
    let tag = std::env::var("VICTORY_BENCH_TAG").unwrap_or_else(|_| "unknown".into());
    let occupancies: &[(u32, &str)] = &[
        (250, "25%"),
        (500, "50%"),
        (750, "75%"),
        (900, "90%"),
        (950, "95%"),
        (990, "99%"),
        (999, "99.9%"),
    ];
    let thread_counts = [1usize, 2, 4, 8];

    for &(permille, occ_label) in occupancies {
        for &threads in &thread_counts {
            for rep in 1..=reps {
                let heap_obj = crate::descriptor::test_shader_visible_heap(false, 64);
                let host_heap = crate::descriptor::heap(heap_obj)
                    .host()
                    .expect("host view heap");
                let cap = host_heap.dynamic_count();

                // Same fragmentation pattern as perf_audit_b: blocks of 16, of
                // every 1,000 blocks the first `permille` stay taken.
                let total_blocks = cap / BLOCK;
                let mut kept = Vec::with_capacity(total_blocks as usize);
                let mut blocks = Vec::with_capacity(total_blocks as usize);
                for _ in 0..total_blocks {
                    blocks.push(host_heap.dynamic(BLOCK).expect("fill"));
                }
                for (i, first) in blocks.into_iter().enumerate() {
                    if (i % 1000) < permille as usize {
                        kept.push(first);
                    } else {
                        host_heap.release(first, BLOCK);
                    }
                }
                let occ_start = 1.0 - f64::from(host_heap.dynamic_free()) / f64::from(cap);

                let stop = Arc::new(AtomicBool::new(false));
                let start_bar = Arc::new(Barrier::new(threads + 1));
                let heap_addr = heap_obj as usize;
                let handles: Vec<_> = (0..threads)
                    .map(|tid| {
                        let stop = Arc::clone(&stop);
                        let start_bar = Arc::clone(&start_bar);
                        std::thread::spawn(move || {
                            let h = crate::descriptor::heap(heap_addr as This)
                                .host()
                                .expect("heap");
                            let sizes = [1u32, 4, 8, 16, 32];
                            let mut live: VecDeque<(u32, u32)> = VecDeque::with_capacity(LIVE + 1);
                            // Warmup: identical operation mix, untimed.
                            for i in 0..WARMUP_OPS {
                                if let Some(s) = h.dynamic(sizes[(i + tid) % sizes.len()]) {
                                    live.push_back((s, sizes[(i + tid) % sizes.len()]));
                                }
                                if live.len() > LIVE {
                                    let (s, n) = live.pop_front().unwrap();
                                    h.release(s, n);
                                }
                            }
                            let mut p = Producer::default();
                            let (mut ah, mut rh) = (Hist::new(), Hist::new());
                            start_bar.wait();
                            let mut i = 0usize;
                            while !stop.load(Ordering::Relaxed) {
                                let n = sizes[(i + tid) % sizes.len()];
                                let t0 = Instant::now();
                                let got = h.dynamic(n);
                                ah.add(t0.elapsed().as_nanos() as u64);
                                p.allocs += 1;
                                match got {
                                    Some(s) => live.push_back((s, n)),
                                    None => p.refused += 1,
                                }
                                if live.len() > LIVE {
                                    let (s, n) = live.pop_front().unwrap();
                                    let t1 = Instant::now();
                                    h.release(s, n);
                                    rh.add(t1.elapsed().as_nanos() as u64);
                                    p.releases += 1;
                                }
                                i += 1;
                            }
                            p.end = Some(Instant::now());
                            (p.alloc, p.release) = (Some(ah), Some(rh));
                            for (s, n) in live {
                                h.release(s, n);
                            }
                            p
                        })
                    })
                    .collect();

                start_bar.wait();
                let start = Instant::now();
                let deadline = start + window;
                let (mut occ_min, mut occ_max, mut occ_sum, mut occ_n) =
                    (f64::MAX, 0.0f64, 0.0f64, 0u64);
                while Instant::now() < deadline {
                    let occ = 1.0 - f64::from(host_heap.dynamic_free()) / f64::from(cap);
                    occ_min = occ_min.min(occ);
                    occ_max = occ_max.max(occ);
                    occ_sum += occ;
                    occ_n += 1;
                    std::thread::sleep(Duration::from_millis(1));
                }
                stop.store(true, Ordering::Relaxed);
                let mut alloc = Hist::new();
                let mut release = Hist::new();
                let (mut allocs, mut releases, mut refused) = (0u64, 0u64, 0u64);
                let mut end = start;
                for h in handles {
                    let p = h.join().expect("producer");
                    alloc.merge(p.alloc.as_ref().unwrap());
                    release.merge(p.release.as_ref().unwrap());
                    allocs += p.allocs;
                    releases += p.releases;
                    refused += p.refused;
                    end = end.max(p.end.unwrap());
                }
                let secs = (end - start).as_secs_f64();
                emit(&format!(
                    "{{\"tag\":\"{tag}\",\"kind\":\"alloc_review\",\"label\":\"R_{threads}t_occ={occ_label}\",\"threads\":{threads},\"occ\":\"{occ_label}\",\"rep\":{rep},\"cap\":{cap},\"window_s\":{secs:.4},\"allocs\":{allocs},\"releases\":{releases},\"refused\":{refused},\"refusal_pct\":{:.3},\"alloc_per_s\":{:.0},\"ops_per_s\":{:.0},\"occ_start_pct\":{:.3},\"occ_min_pct\":{:.3},\"occ_mean_pct\":{:.3},\"occ_max_pct\":{:.3},\"occ_samples\":{occ_n}{}{}}}",
                    100.0 * refused as f64 / allocs.max(1) as f64,
                    allocs as f64 / secs,
                    (allocs + releases) as f64 / secs,
                    occ_start * 100.0,
                    occ_min * 100.0,
                    occ_sum / occ_n.max(1) as f64 * 100.0,
                    occ_max * 100.0,
                    alloc.json("alloc"),
                    release.json("release"),
                ));

                for first in kept {
                    host_heap.release(first, BLOCK);
                }
                assert_eq!(host_heap.dynamic_free(), cap, "every slot must come back");
                release_com(heap_obj);
            }
        }
    }
}

// M3C2AR-CANDIDATE-ONLY-BEGIN
/// Worst-case free-range tree memory: every other slot free (the maximum
/// number of maximal free ranges, `capacity / 2`). Measured as the process
/// private-bytes delta, with the analytic B-tree node bound beside it.
#[test]
#[ignore]
fn perf_alloc_review_worst_case_memory() {
    use crate::descriptor::host::DynamicRangeAllocator;
    fn private_bytes() -> u64 {
        #[repr(C)]
        #[derive(Default)]
        struct CountersEx {
            cb: u32,
            page_fault_count: u32,
            sizes: [usize; 8],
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
        // SAFETY: a plain query of this process.
        let ok = unsafe { K32GetProcessMemoryInfo(-1, &mut c, c.cb) };
        if ok != 0 { c.private_usage as u64 } else { 0 }
    }
    let tag = std::env::var("VICTORY_BENCH_TAG").unwrap_or_else(|_| "unknown".into());
    for &cap in &[1u32 << 18, 1u32 << 20] {
        for rep in 1..=3 {
            let before = private_bytes();
            let mut a = DynamicRangeAllocator::new(cap);
            for _ in 0..cap {
                a.alloc(1).expect("fill");
            }
            for s in (0..cap).step_by(2) {
                a.release_and_detach(s, s + 1, |_, _| {});
            }
            let ranges = a.free_ranges();
            assert_eq!(ranges, cap / 2);
            assert_eq!(a.largest_free(), 1);
            let after = private_bytes();
            // Allocation and refusal latency in this worst state.
            let mut hit = Hist::new();
            let mut miss = Hist::new();
            for i in 0..20_000u32 {
                let t0 = Instant::now();
                let s = a.alloc(1).expect("1-slot hole");
                hit.add(t0.elapsed().as_nanos() as u64);
                a.release_and_detach(s, s + 1, |_, _| {});
                let t1 = Instant::now();
                assert!(a.alloc(2 + (i & 7)).is_none());
                miss.add(t1.elapsed().as_nanos() as u64);
            }
            let delta = after.saturating_sub(before);
            emit(&format!(
                "{{\"tag\":\"{tag}\",\"kind\":\"alloc_review_memory\",\"cap\":{cap},\"rep\":{rep},\"free_ranges\":{ranges},\"private_delta_bytes\":{delta},\"bytes_per_range\":{:.1},\"bitset_bytes\":{},\"baseline_vec_bool_bytes\":{cap}{}{}}}",
                delta as f64 / f64::from(ranges),
                cap.div_ceil(64) * 8,
                hit.json("alloc1"),
                miss.json("refuse"),
            ));
            drop(a);
        }
    }
}
// M3C2AR-CANDIDATE-ONLY-END
