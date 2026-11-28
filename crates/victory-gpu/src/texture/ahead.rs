//! First uploads of textures picked by index on a copy queue of their own
//! (`VICTORY_UPLOAD_AHEAD`): read, detiled and copied by threads of ours as
//! soon as the texture pass has made them, and the slots that wait for them
//! shown when the copy has run. Recorded into the pass's list, as every other
//! upload is, the copy ran with the frame that needs it, so a slot that shows
//! its texture only after its upload ([`crate::descriptor::host::show_after`])
//! was black or grey in that frame, and in the next.
//!
//! Only a texture that no list has used is taken: made in the last second,
//! in the common state, and never asked for an upload before
//! ([`crate::resource::HostTexture::ahead`]). It stays in the common state
//! (a copy queue's copies leave it there), from which the card's shaders read
//! it as any texture.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU8, AtomicU64, AtomicUsize, Ordering::{Acquire, Relaxed, Release}};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

use super::Staging;
use crate::object::This;
use crate::resource::HostTexture;

/// [`HostTexture::ahead`]: no upload was asked for yet; one is on its way
/// here; it has run; one was recorded into a list.
pub(crate) const NONE: u8 = 0;
const PENDING: u8 = 1;
const DONE: u8 = 2;
pub(crate) const LISTED: u8 = 3;

/// Bytes of title memory on their way at most: past it uploads go into the
/// lists, as before.
const MOST: u64 = 96 << 20;
/// Bytes and textures of one submission at most.
const BATCH: (u64, usize) = (16 << 20, 64);

/// Whether it is on (`VICTORY_UPLOAD_AHEAD`; off).
pub(crate) fn on() -> bool {
    #[cfg(feature = "diagnostics")]
    if let Some(on) = crate::ab::pick("VICTORY_UPLOAD_AHEAD") {
        return on;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_UPLOAD_AHEAD").is_some_and(|v| v != "0"))
}

/// An upload on its way.
pub(crate) struct Job {
    staging: Arc<Staging>,
    copy: Arc<HostTexture>,
    asked: std::time::Instant,
    /// What to do when it has run; `None`: it has.
    then: Mutex<Option<Vec<Box<dyn FnOnce() + Send>>>>,
}

impl Job {
    /// Calls `f` when the copy has run: now if it has.
    pub(crate) fn then(&self, f: impl FnOnce() + Send + 'static) {
        let mut then = self.then.lock().unwrap_or_else(|e| e.into_inner());
        match then.as_mut() {
            Some(then) => then.push(Box::new(f)),
            None => {
                drop(then);
                f();
            }
        }
    }
}

/// What a texture asked for here gets.
pub(crate) enum Taken {
    /// A job of its own, to be [`send`] once what follows it is added.
    New(Arc<Job>),
    /// One already on its way, or that has run.
    Known(Arc<Job>),
}

static QUEUE: (Mutex<VecDeque<Arc<Job>>>, Condvar) = (Mutex::new(VecDeque::new()), Condvar::new());
/// Those on their way, by host copy ([`HostTexture::serial`]).
static ON_THEIR_WAY: Mutex<Vec<(u64, Arc<Job>)>> = Mutex::new(Vec::new());
/// Copy-queue fence points for jobs already submitted to D3D12, by `copy.serial`.
static AHEAD_PENDING: Mutex<Vec<(u64, ID3D12Fence, u64)>> = Mutex::new(Vec::new());
static IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);
static LANDED: Condvar = Condvar::new();
static BYTES: AtomicU64 = AtomicU64::new(0);
/// Since the start: uploads, bytes, microseconds from the asking until the
/// copy had run, the longest; askings turned down; waits of lists.
static STATS: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

/// Takes the first upload of `resource`'s levels from `first` on, `there` of
/// whose bytes are mapped (`u64::MAX`: not known). `None`: the list's.
pub(crate) fn take(resource: This, first: u32, there: u64) -> Option<Taken> {
    if on() { claim(resource, first, there) } else { None }
}

fn claim(resource: This, first: u32, there: u64) -> Option<Taken> {
    workers()?;
    let turned_down = || {
        STATS[4].fetch_add(1, Relaxed);
        None
    };
    let copy = crate::resource::host_copy(resource)?;
    if copy.ahead.load(Acquire) == PENDING {
        // M3D-R P4: `PENDING` is published before the job is on its way (the
        // staging is made in between). Until it is registered, or the claim
        // is given up, the upload is in flight all the same.
        return registered(&copy).map(Taken::Known);
    }
    let most = if crate::residency::limited_host_ram() { 32 << 20 } else { MOST };
    if !crate::residency::allow_staging_growth(false)
        || BYTES.load(Relaxed) >= most
        || copy.flags() & 0x7 != 0
        // M3D-R P2: every subresource in COMMON (the legacy `state` mirrors
        // only subresource 0 once they differ).
        || copy.subresource_states.lock().unwrap_or_else(|e| e.into_inner()).uniform() != Some(0)
        || copy.grown.load(Relaxed)
        || copy.tiled.is_some()
        || copy.holds.lock().unwrap_or_else(|e| e.into_inner()).is_some()
        || !crate::pool::fresh(&copy.texture)
        || super::host_wrote(resource as usize)
        || crate::resource::alias_of(resource).is_some()
    {
        return turned_down();
    }
    match copy.ahead.compare_exchange(
        NONE,
        PENDING,
        std::sync::atomic::Ordering::AcqRel,
        Acquire,
    ) {
        Ok(_) => {}
        Err(PENDING) => {
            // M3D-V Finding 3: a competing producer just established PENDING
            // between our initial load and the CAS; join its registration
            // instead of falling back to a racing direct-list upload.
            return registered(&copy).map(Taken::Known).or_else(turned_down);
        }
        Err(_) => return turned_down(),
    }
    struct ClaimGuard<'a> {
        copy: &'a HostTexture,
        armed: bool,
    }
    impl Drop for ClaimGuard<'_> {
        fn drop(&mut self) {
            if self.armed {
                {
                    let _way = ON_THEIR_WAY.lock().unwrap_or_else(|e| e.into_inner());
                    self.copy.ahead.store(LISTED, Release);
                }
                LANDED.notify_all();
            }
        }
    }
    let mut guard = ClaimGuard { copy: &copy, armed: true };
    super::PICKING.set(Some(there));
    let staging = super::staging(resource, &copy, first);
    super::PICKING.set(None);
    let Some(staging) = staging.filter(|s| {
        !s.on_demand && s.first == s.level0 && !s.uploaded.load(Relaxed) && s.once.load(Relaxed)
    }) else {
        drop(guard);
        return turned_down();
    };
    if super::no_wait() && super::fill_unlocked() {
        staging.expected.store(if there == u64::MAX { super::mapped_bytes(staging.memory, staging.read) } else { there }, Relaxed);
    }
    guard.armed = false;
    drop(guard);
    let job = Arc::new(Job { staging, copy, asked: std::time::Instant::now(), then: Mutex::new(Some(Vec::new())) });
    BYTES.fetch_add(job.staging.read as u64, Relaxed);
    {
        let mut way = ON_THEIR_WAY.lock().unwrap_or_else(|e| e.into_inner());
        way.push((job.copy.serial, job.clone()));
        IN_FLIGHT.store(way.len(), std::sync::atomic::Ordering::Release);
    }
    LANDED.notify_all();
    Some(Taken::New(job))
}

/// Terminal deadline for waiting on a claiming thread to register its `PENDING`
/// job in `ON_THEIR_WAY` (matches `sync_on_queue`'s 2-second bound).
const REGISTER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

/// (M3D-R P4 / M3D-V Finding 3) The job of a `PENDING` copy, waiting up to
/// [`REGISTER_TIMEOUT`] while its claim is still making the staging; `None`
/// once the copy is no longer `PENDING` or if registration times out.
fn registered(copy: &HostTexture) -> Option<Arc<Job>> {
    registered_with_timeout(copy, REGISTER_TIMEOUT)
}

fn registered_with_timeout(copy: &HostTexture, timeout: std::time::Duration) -> Option<Arc<Job>> {
    let started = std::time::Instant::now();
    let mut way = ON_THEIR_WAY.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        if let Some((_, job)) = way.iter().find(|(serial, _)| *serial == copy.serial) {
            return Some(job.clone());
        }
        if copy.ahead.load(Acquire) != PENDING {
            return None;
        }
        let elapsed = started.elapsed();
        if elapsed >= timeout {
            tracing::error!(
                serial = copy.serial,
                timeout_ms = timeout.as_millis() as u64,
                "ahead upload registration timed out while PENDING; returning None"
            );
            return None;
        }
        if elapsed >= std::time::Duration::from_secs(1) {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| tracing::warn!(serial = copy.serial, "an upload ahead took over a second to be made"));
        }
        let remaining = timeout.saturating_sub(elapsed);
        let step = remaining.min(std::time::Duration::from_millis(5));
        way = LANDED.wait_timeout(way, step).unwrap_or_else(|e| e.into_inner()).0;
    }
}

/// (M3D-R P4) Whether an upload ahead into `copy` may still be writing it:
/// `PENDING` from the claim until the copy has run (`DONE`) or was reverted
/// (`NONE`), registered on its way or not yet.
fn in_flight(copy: &HostTexture, way: &[(u64, Arc<Job>)]) -> bool {
    copy.ahead.load(Acquire) == PENDING || way.iter().any(|(serial, _)| *serial == copy.serial)
}

/// Sends a job of [`take`] on its way.
pub(crate) fn send(job: &Arc<Job>) {
    QUEUE.0.lock().unwrap_or_else(|e| e.into_inner()).push_back(job.clone());
    QUEUE.1.notify_one();
}

/// Waits until every upload currently on its way here has finished copying
/// and run its completion callbacks (queuing slot flips into `FLIPS`).
/// Returns how many jobs were waited for.
pub(crate) fn drain() -> usize {
    if IN_FLIGHT.load(std::sync::atomic::Ordering::Acquire) == 0 {
        return 0;
    }
    let mut way = ON_THEIR_WAY.lock().unwrap_or_else(|e| e.into_inner());
    let waiting = way.len();
    let started = std::time::Instant::now();
    while !way.is_empty() && started.elapsed().as_millis() < 2000 {
        way = LANDED
            .wait_timeout(way, std::time::Duration::from_millis(50))
            .unwrap_or_else(|e| e.into_inner())
            .0;
    }
    waiting
}

/// Synchronizes a `PENDING` copy-queue upload of `copy` onto `queue` (typically
/// the direct queue) via GPU-side `queue.Wait(&copy_fence, val)` without
/// blocking the CPU when the copy job has already been submitted.
/// Returns `Ok(true)` if a cross-queue GPU wait was issued.
pub(crate) fn sync_on_queue(
    copy: &HostTexture,
    queue: &ID3D12CommandQueue,
) -> windows::core::Result<bool> {
    if copy.ahead.load(std::sync::atomic::Ordering::Acquire) != PENDING {
        return Ok(false);
    }
    let serial = copy.serial;
    let started = std::time::Instant::now();
    loop {
        let submitted = {
            let pending = AHEAD_PENDING.lock().unwrap_or_else(|e| e.into_inner());
            pending
                .iter()
                .find(|(s, _, _)| *s == serial)
                .map(|(_, f, v)| (f.clone(), *v))
        };
        if let Some((fence, val)) = submitted {
            // SAFETY: live fence and queue of ours.
            let completed = unsafe { fence.GetCompletedValue() };
            if completed == u64::MAX {
                return Err(windows::core::Error::from_hresult(windows::core::HRESULT(
                    0x887A_0005_u32 as i32,
                )));
            }
            if completed < val {
                // SAFETY: live fence and queue of ours.
                unsafe { queue.Wait(&fence, val)? };
                return Ok(true);
            }
            return Ok(false);
        }
        let way = ON_THEIR_WAY.lock().unwrap_or_else(|e| e.into_inner());
        // M3D-R P4: a claimed job not yet registered (or registered, queued
        // for a worker and not yet signalled) is in flight as well.
        if !in_flight(copy, &way) {
            return Ok(false);
        }
        if started.elapsed().as_millis() >= 2000 {
            return Err(windows::core::Error::from_hresult(windows::core::HRESULT(
                0x8000_4005_u32 as i32,
            )));
        }
        let _ = LANDED
            .wait_timeout(way, std::time::Duration::from_millis(5))
            .unwrap_or_else(|e| e.into_inner());
    }
}

/// A list is about to record an upload into `copy`: one on its way here runs
/// first, and no other is taken after it.
pub(crate) fn listed(copy: &HostTexture) {
    if copy.ahead.compare_exchange(NONE, LISTED, Relaxed, Relaxed) != Err(PENDING) {
        return;
    }
    STATS[5].fetch_add(1, Relaxed);
    let mut way = ON_THEIR_WAY.lock().unwrap_or_else(|e| e.into_inner());
    let started = std::time::Instant::now();
    while in_flight(copy, &way) && started.elapsed().as_millis() < 1000 {
        way = LANDED.wait_timeout(way, std::time::Duration::from_millis(50)).unwrap_or_else(|e| e.into_inner()).0;
    }
    let still_in_flight = in_flight(copy, &way);
    drop(way);
    if still_in_flight && let Some(host) = crate::host::host() {
        if let Err(e) = sync_on_queue(copy, host.queue()) {
            crate::host::fail(format_args!(
                "ahead copy-queue sync failed for texture serial {} ({e})",
                copy.serial
            ));
        }
    }
}

/// The copy queue and its threads, made on first use.
fn workers() -> Option<&'static ID3D12CommandQueue> {
    /// Free-threaded.
    struct Queue(ID3D12CommandQueue);
    // SAFETY: a command queue is free-threaded.
    unsafe impl Send for Queue {}
    // SAFETY: as above.
    unsafe impl Sync for Queue {}
    static WORKERS: OnceLock<Option<Queue>> = OnceLock::new();
    WORKERS
        .get_or_init(|| {
            let host = crate::host::host()?;
            // SAFETY: plain object creation.
            let queue: ID3D12CommandQueue = unsafe {
                host.device
                    .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                        Type: D3D12_COMMAND_LIST_TYPE_COPY,
                        ..Default::default()
                    })
                    .ok()?
            };
            for n in 0..2 {
                let worker = Worker::new(&host.device, queue.clone()).ok()?;
                std::thread::Builder::new().name(format!("uploads ahead {n}")).spawn(move || worker.work()).ok()?;
            }
            Some(Queue(queue))
        })
        .as_ref()
        .map(|q| &q.0)
}

struct Worker {
    queue: ID3D12CommandQueue,
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
    fence: ID3D12Fence,
}

// SAFETY: a worker's objects are its thread's own; the queue is free-threaded.
unsafe impl Send for Worker {}

impl Worker {
    fn new(device: &ID3D12Device, queue: ID3D12CommandQueue) -> windows::core::Result<Worker> {
        // SAFETY: plain object creation.
        unsafe {
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_COPY)?;
            let list: ID3D12GraphicsCommandList =
                device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_COPY, &allocator, None)?;
            list.Close()?;
            Ok(Worker { queue, allocator, list, fence: device.CreateFence(0, D3D12_FENCE_FLAG_NONE)? })
        }
    }

    fn work(self) {
        let mut value = 0;
        loop {
            let mut jobs = Vec::new();
            {
                let mut queue = QUEUE.0.lock().unwrap_or_else(|e| e.into_inner());
                while queue.is_empty() {
                    queue = QUEUE.1.wait(queue).unwrap_or_else(|e| e.into_inner());
                }
                let mut bytes = 0;
                while bytes < BATCH.0 && jobs.len() < BATCH.1
                    && let Some(job) = queue.pop_front()
                {
                    bytes += job.staging.read as u64;
                    jobs.push(job);
                }
            }
            value += 1;
            let mut submitted_to_gpu = false;
            match self.copy(&jobs, value, &mut submitted_to_gpu) {
                Ok(()) => finish(jobs),
                Err(e) => {
                    tracing::error!(error = %e, submitted_to_gpu, value, "uploads ahead copy-queue batch failed");
                    if submitted_to_gpu {
                        let _keep_alive = jobs;
                        crate::host::fail(format_args!(
                            "uploads ahead copy-queue fence {value} unconfirmed after submission ({e})"
                        ));
                    }
                    revert_unsubmitted(jobs);
                }
            }
        }
    }

    fn copy(&self, jobs: &[Arc<Job>], value: u64, submitted_to_gpu: &mut bool) -> windows::core::Result<()> {
        for job in jobs {
            job.staging.refresh();
        }
        // SAFETY: this worker's allocator and list, whose last submission has
        // run; the jobs hold what the list names until after the wait.
        unsafe {
            self.allocator.Reset()?;
            self.list.Reset(&self.allocator, None)?;
            for job in jobs {
                job.record(&self.list);
            }
            self.list.Close()?;
            // (Fox V, `VICTORY_PAGE_POOL`) Copies on pages have their tiles
            // mapped on the host's queue: this queue waits for that first.
            crate::pool::pages_ready(&self.queue);
            let list = self.list.cast()?;
            #[cfg(test)]
            if let Some(e) = take_injected_failure(InjectAt::BeforeExecute) {
                return Err(e);
            }
            self.queue.ExecuteCommandLists(&[Some(list)]);
            *submitted_to_gpu = true;
            #[cfg(test)]
            if let Some(e) = take_injected_failure(InjectAt::Signal) {
                return Err(e);
            }
            self.queue.Signal(&self.fence, value)?;
            // M3D-R P4: published for direct-queue waits only now. Before,
            // the point went up ahead of `ExecuteCommandLists`: a failure in
            // between (reverted as "not submitted") left a direct-queue wait
            // on a value nobody would ever signal.
            publish_pending(jobs, &self.fence, value);
            // (Without an event: this waits.)
            self.fence.SetEventOnCompletion(value, windows::Win32::Foundation::HANDLE::default())?;
            let completed = self.fence.GetCompletedValue();
            if completed == u64::MAX || completed < value {
                return Err(windows::core::Error::from_hresult(windows::core::HRESULT(
                    0x887A_0005_u32 as i32,
                )));
            }
        }
        Ok(())
    }
}

/// (M3D-R P4) The jobs' copy is on the copy queue with `value` signalled
/// behind it: direct-queue users of their textures may wait for it there.
fn publish_pending(jobs: &[Arc<Job>], fence: &ID3D12Fence, value: u64) {
    {
        let mut pending = AHEAD_PENDING.lock().unwrap_or_else(|e| e.into_inner());
        for job in jobs {
            pending.push((job.copy.serial, fence.clone(), value));
        }
    }
    // (Under the lock waiters look under.)
    drop(ON_THEIR_WAY.lock().unwrap_or_else(|e| e.into_inner()));
    LANDED.notify_all();
}

/// The jobs never reached the copy queue: nothing of theirs was published
/// (`publish_pending` follows the Signal), so lists upload the textures
/// themselves. The jobs (their staging, and the textures through `copy`)
/// are dropped here, after the worker has reset nothing it still needs.
fn revert_unsubmitted(jobs: Vec<Arc<Job>>) {
    {
        let pending = AHEAD_PENDING.lock().unwrap_or_else(|e| e.into_inner());
        debug_assert!(
            !pending.iter().any(|(serial, _, _)| jobs.iter().any(|job| job.copy.serial == *serial)),
            "a job that never reached the copy queue was published"
        );
    }
    let mut way = ON_THEIR_WAY.lock().unwrap_or_else(|e| e.into_inner());
    for job in &jobs {
        job.copy.ahead.store(NONE, std::sync::atomic::Ordering::Release);
        BYTES.fetch_sub(job.staging.read as u64, Relaxed);
    }
    way.retain(|(serial, _)| !jobs.iter().any(|job| job.copy.serial == *serial));
    IN_FLIGHT.store(way.len(), std::sync::atomic::Ordering::Release);
    drop(way);
    LANDED.notify_all();
}

/// (M3D-R P4, tests) A failure the next batch of a worker meets at `at`.
#[cfg(test)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum InjectAt {
    BeforeExecute,
    Signal,
}

#[cfg(test)]
static INJECT: Mutex<Option<InjectAt>> = Mutex::new(None);

#[cfg(test)]
pub(crate) fn inject_failure(at: InjectAt) {
    *INJECT.lock().unwrap_or_else(|e| e.into_inner()) = Some(at);
}

#[cfg(test)]
fn take_injected_failure(at: InjectAt) -> Option<windows::core::Error> {
    let mut inject = INJECT.lock().unwrap_or_else(|e| e.into_inner());
    (*inject == Some(at)).then(|| {
        *inject = None;
        windows::core::Error::from(windows::Win32::Foundation::E_FAIL)
    })
}

impl Job {
    /// # Safety
    /// `list` is an open copy list, and the job lives until it has run.
    unsafe fn record(&self, list: &ID3D12GraphicsCommandList) {
        let (s, texture) = (&self.staging, &self.copy.texture);
        for (i, footprint) in s.footprints.iter().enumerate() {
            let to = D3D12_TEXTURE_COPY_LOCATION {
                // SAFETY: a borrowed pointer the location never releases.
                pResource: unsafe { std::mem::transmute_copy(texture) },
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: s.first - s.level0 + i as u32 },
            };
            let from = D3D12_TEXTURE_COPY_LOCATION {
                // SAFETY: as above.
                pResource: unsafe { std::mem::transmute_copy(&s.buffer) },
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT { Offset: s.base + footprint.Offset, ..*footprint },
                },
            };
            // SAFETY: the caller's.
            unsafe { list.CopyTextureRegion(&to, 0, 0, 0, &from, None) };
        }
    }
}

/// The jobs' copies have run.
fn finish(jobs: Vec<Arc<Job>>) {
    for job in &jobs {
        job.staging.uploaded.store(true, Relaxed);
        job.staging.dirty.store(false, Relaxed);
        job.staging.note_held();
        job.copy.ahead.store(DONE, Relaxed);
        BYTES.fetch_sub(job.staging.read as u64, Relaxed);
    }
    for job in &jobs {
        let us = job.asked.elapsed().as_micros() as u64;
        let n = STATS[0].fetch_add(1, Relaxed) + 1;
        let bytes = STATS[1].fetch_add(job.staging.read as u64, Relaxed) + job.staging.read as u64;
        let all = STATS[2].fetch_add(us, Relaxed) + us;
        let most = STATS[3].fetch_max(us, Relaxed).max(us);
        if n == 1 || n.is_multiple_of(5000) {
            tracing::info!(
                "textures uploaded ahead of the lists (VICTORY_UPLOAD_AHEAD=1), since the start: {n}, {} MB, {:.1} ms from the asking until they were there, the longest {:.0}; {} turned down, {} waited for by lists",
                bytes >> 20,
                all as f64 / n as f64 / 1e3,
                most as f64 / 1e3,
                STATS[4].load(Relaxed),
                STATS[5].load(Relaxed)
            );
        }
        let then = job.then.lock().unwrap_or_else(|e| e.into_inner()).take();
        for f in then.into_iter().flatten() {
            f();
        }
    }
    // Remove from `ON_THEIR_WAY` only after `job.then` callbacks have queued
    // their `FLIPS` entries so `drain()` observes every flip ready to apply.
    {
        let mut pending = AHEAD_PENDING.lock().unwrap_or_else(|e| e.into_inner());
        pending.retain(|(serial, _, _)| !jobs.iter().any(|job| job.copy.serial == *serial));
    }
    {
        let mut way = ON_THEIR_WAY.lock().unwrap_or_else(|e| e.into_inner());
        way.retain(|(serial, _)| !jobs.iter().any(|job| job.copy.serial == *serial));
        IN_FLIGHT.store(way.len(), std::sync::atomic::Ordering::Release);
        LANDED.notify_all();
    }
    crate::descriptor::host::flip_now();
}

/// Whether `resource`'s host copy was filled here: no list still brings what
/// it shows.
pub(crate) fn there(resource: This) -> bool {
    crate::resource::made_copy(resource).is_some_and(|copy| copy.ahead.load(Relaxed) == DONE)
}

/// The state of [`HostTexture::ahead`] of a new host copy.
pub(crate) fn fresh() -> AtomicU8 {
    AtomicU8::new(NONE)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The texels of a placed texture arrive by the copy queue, all levels of
    /// them, and what waits for them is called then; a second asking finds the
    /// first on its way, and a later one is the list's.
    #[test]
    fn a_placed_texture_is_filled_ahead_of_the_lists() {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};
        let Some(host) = crate::host::host() else { return };
        // 256x256 BC7, nine levels.
        let desc = [3u32, 0, 0, 0, 256, 0, 256, 0x9_0001, 98, 1, 0, 0x105, 0, 0];
        let whole = crate::resource::placed_bytes(&desc).unwrap() as usize;
        // SAFETY: memory of our own that stays.
        let at = unsafe { VirtualAlloc(std::ptr::null(), whole, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) }.cast::<u8>();
        // SAFETY: as above.
        unsafe { (0..whole).for_each(|i| at.add(i).write((i * 13 + i / 509) as u8)) };
        let texture = crate::resource::texture_at(at as u64, &desc).unwrap();
        crate::resource::want_level(texture, 0);
        let copy = crate::resource::host_copy(texture).unwrap();
        if !crate::pool::fresh(&copy.texture) {
            return;
        }
        assert!(!there(texture));
        let Some(Taken::New(job)) = claim(texture, 0, u64::MAX) else { panic!("not taken") };
        let (told, heard) = std::sync::mpsc::channel();
        let also = told.clone();
        let Some(Taken::Known(same)) = claim(texture, 0, u64::MAX) else { panic!("not known") };
        assert!(Arc::ptr_eq(&job, &same));
        job.then(move || told.send(1).unwrap());
        same.then(move || also.send(2).unwrap());
        send(&job);
        let wait = std::time::Duration::from_secs(20);
        assert_eq!((heard.recv_timeout(wait), heard.recv_timeout(wait)), (Ok(1), Ok(2)));
        assert!(there(texture) && claim(texture, 0, u64::MAX).is_none());
        // Level 0 as the card has it, and as the layout says.
        let layout = crate::resource::texture_memory(texture)
            .and_then(|(_, d)| crate::resource::texture_layout(&d).map(|t| t.planes[0].layout.clone()))
            .unwrap();
        let (pitch, rows) = (1024usize, 64usize);
        let mut expected = vec![0u8; pitch * rows];
        // SAFETY: the memory above.
        let tiled = unsafe { std::slice::from_raw_parts(at, whole) };
        layout.detile(tiled, 0, 0, &mut expected, pitch, pitch * rows).unwrap();
        let back = host.read_back_buffer((pitch * rows) as u64).unwrap();
        let list = host.new_list().unwrap();
        list.close();
        list.reset();
        let footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
            Offset: 0,
            Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT(98),
                Width: 256,
                Height: 256,
                Depth: 1,
                RowPitch: pitch as u32,
            },
        };
        let to = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: a borrowed pointer the location never releases.
            pResource: unsafe { std::mem::transmute_copy(&back) },
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: footprint },
        };
        let from = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: as above.
            pResource: unsafe { std::mem::transmute_copy(&copy.texture) },
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        };
        // SAFETY: an open list, live resources; the mapping spans the buffer.
        unsafe {
            list.list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
            list.close();
            host.execute(&[&list]);
            let mut data = std::ptr::null_mut();
            back.Map(0, None, Some(&mut data)).unwrap();
            let seen = std::slice::from_raw_parts(data.cast::<u8>(), pitch * rows);
            assert!(seen == expected.as_slice(), "level 0's blocks");
            back.Unmap(0, None);
        }
    }

    #[test]
    fn drain_waits_until_then_callbacks_have_run() {
        use std::sync::atomic::AtomicBool;
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};
        let Some(_host) = crate::host::host() else { return };
        let desc = [3u32, 0, 0, 0, 128, 0, 128, 0x8_0001, 98, 1, 0, 0x105, 0, 0];
        let whole = crate::resource::placed_bytes(&desc).unwrap() as usize;
        // SAFETY: memory of our own that stays for the test.
        let at = unsafe { VirtualAlloc(std::ptr::null(), whole, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) }.cast::<u8>();
        // SAFETY: as above.
        unsafe { std::ptr::write_bytes(at, 0x5a, whole) };
        let texture = crate::resource::texture_at(at as u64, &desc).unwrap();
        crate::resource::want_level(texture, 0);
        let copy = crate::resource::host_copy(texture).unwrap();
        if !crate::pool::fresh(&copy.texture) {
            return;
        }
        let Some(Taken::New(job)) = claim(texture, 0, u64::MAX) else { panic!("not taken") };
        let ran = Arc::new(AtomicBool::new(false));
        let flag = ran.clone();
        job.then(move || flag.store(true, std::sync::atomic::Ordering::Release));
        send(&job);
        assert!(drain() >= 1);
        assert!(ran.load(std::sync::atomic::Ordering::Acquire), "job.then callback must run before drain() returns");
        assert_eq!(drain(), 0);
    }

    /// A BC7 texture of `size` (one level each down to 4x4) in memory of our
    /// own, filled with `byte`; its host copy is new (or `None`: not fresh).
    fn fresh_placed(size: u32, levels: u32, byte: u8) -> Option<(This, Arc<HostTexture>)> {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};
        let desc = [3u32, 0, 0, 0, size, 0, size, (levels << 16) | 1, 98, 1, 0, 0x105, 0, 0];
        let whole = crate::resource::placed_bytes(&desc).unwrap() as usize;
        // SAFETY: memory of our own that stays for the test.
        let at = unsafe { VirtualAlloc(std::ptr::null(), whole, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) }.cast::<u8>();
        // SAFETY: as above.
        unsafe { std::ptr::write_bytes(at, byte, whole) };
        let texture = crate::resource::texture_at(at as u64, &desc).unwrap();
        crate::resource::want_level(texture, 0);
        let copy = crate::resource::host_copy(texture).unwrap();
        crate::pool::fresh(&copy.texture).then_some((texture, copy))
    }

    fn pending_for(serial: u64) -> bool {
        AHEAD_PENDING.lock().unwrap().iter().any(|(s, _, _)| *s == serial)
    }

    fn on_way(serial: u64) -> bool {
        ON_THEIR_WAY.lock().unwrap().iter().any(|(s, _)| *s == serial)
    }

    /// M3D-R P4: between `claim`'s `NONE -> PENDING` and the job's
    /// registration on its way (the staging is made in between), the upload
    /// is in flight: a submission's `sync_on_queue` and a second `claim`
    /// wait instead of treating the texture as nobody's. Driven through the
    /// production functions with the window held open deterministically.
    #[test]
    fn a_claimed_upload_not_yet_registered_is_waited_for() {
        let Some(host) = crate::host::host() else {
            eprintln!("VICTORY_UNAVAILABLE: WARP host device required");
            return;
        };
        let texture = crate::resource::test_texture_2d(8, 8, 1, 1, 28, 0);
        let copy = crate::resource::host_copy(texture).unwrap();
        // The window: PENDING published, nothing on its way.
        copy.ahead.store(PENDING, Release);
        assert!(!on_way(copy.serial));

        let (told, heard) = std::sync::mpsc::channel();
        let (c1, t1) = (copy.clone(), told.clone());
        let queue = host.queue().clone();
        let syncing = std::thread::spawn(move || t1.send(("sync", sync_on_queue(&c1, &queue).map_err(|e| e.code()))).unwrap());
        let (c2, t2) = (copy.clone(), told);
        let looking = std::thread::spawn(move || t2.send(("registered", Ok(registered(&c2).is_some()))).unwrap());
        // Neither may conclude "not in flight" while the claim is open.
        assert!(
            heard.recv_timeout(std::time::Duration::from_millis(200)).is_err(),
            "a PENDING upload not yet on its way was taken as not in flight"
        );
        // The claim gives up (no staging): both see it at once.
        {
            let _way = ON_THEIR_WAY.lock().unwrap();
            copy.ahead.store(LISTED, Release);
        }
        LANDED.notify_all();
        let mut got = [heard.recv_timeout(std::time::Duration::from_secs(5)).unwrap(), heard.recv_timeout(std::time::Duration::from_secs(5)).unwrap()];
        got.sort_by_key(|g| g.0);
        assert_eq!(got, [("registered", Ok(false)), ("sync", Ok(false))]);
        syncing.join().unwrap();
        looking.join().unwrap();
        crate::m3dr_tests::release_com(texture);
    }

    /// M3D-R P4: a batch that fails before `ExecuteCommandLists` publishes no
    /// fence point (so no direct-queue wait can be left on a value nobody
    /// signals), reverts its jobs to `NONE`, runs none of their callbacks and
    /// lets the texture be taken again; the next attempt lands and fills it.
    #[test]
    fn a_batch_failing_before_submission_publishes_nothing_and_reverts() {
        let Some(_host) = crate::host::host() else {
            eprintln!("VICTORY_UNAVAILABLE: WARP host device required");
            return;
        };
        let Some((texture, copy)) = fresh_placed(64, 5, 0x3c) else {
            eprintln!("VICTORY_UNAVAILABLE: placed host copies are not fresh here");
            return;
        };
        let Some(Taken::New(job)) = claim(texture, 0, u64::MAX) else { panic!("not taken") };
        let ran = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = ran.clone();
        job.then(move || flag.store(true, Release));
        inject_failure(InjectAt::BeforeExecute);
        send(&job);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while copy.ahead.load(Acquire) == PENDING {
            assert!(!pending_for(copy.serial), "published before submission");
            assert!(std::time::Instant::now() < deadline, "the failed batch was never reverted");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert_eq!(copy.ahead.load(Acquire), NONE);
        assert!(!pending_for(copy.serial) && !on_way(copy.serial));
        assert!(!ran.load(Acquire), "a callback ran for an upload that never ran");
        assert!(!there(texture));
        assert_eq!(sync_on_queue(&copy, crate::host::host().unwrap().queue()).map_err(|e| e.code()), Ok(false));
        drop(job);
        // Taken again, without the failure: it lands.
        let Some(Taken::New(again)) = claim(texture, 0, u64::MAX) else { panic!("not taken again") };
        let landed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = landed.clone();
        again.then(move || flag.store(true, Release));
        send(&again);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !there(texture) {
            assert!(std::time::Instant::now() < deadline, "the second upload never landed");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        drain();
        assert!(landed.load(Acquire) && !pending_for(copy.serial) && !on_way(copy.serial));
    }

    /// M3D-R P4: a batch whose `Signal` fails after `ExecuteCommandLists` has
    /// reached the queue enters the runtime's terminal failure contract: its
    /// jobs are kept (the copy may run), nothing is reverted or marked done.
    /// Runs in a child process, which must end in that failure.
    #[test]
    fn a_batch_failing_after_submission_is_terminal() {
        const CHILD: &str = "M3DR_AHEAD_SIGNAL_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let name = std::thread::current().name().unwrap().to_owned();
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args([&name, "--exact", "--nocapture", "--test-threads=1"])
                .env(CHILD, "1")
                .env("VICTORY_D3D12_WARP", "1")
                .output()
                .expect("spawn child");
            let text = String::from_utf8_lossy(&out.stderr).into_owned() + &String::from_utf8_lossy(&out.stdout);
            if text.contains("VICTORY_UNAVAILABLE") {
                eprintln!("VICTORY_UNAVAILABLE: WARP host device or fresh placed copies required");
                return;
            }
            assert!(!out.status.success(), "the child must end in the terminal failure: {text}");
            assert!(
                text.contains("uploads ahead copy-queue fence") && text.contains("unconfirmed after submission"),
                "the terminal failure names the batch: {text}"
            );
            return;
        }
        let Some(_host) = crate::host::host() else {
            println!("VICTORY_UNAVAILABLE: WARP host device required");
            return;
        };
        let Some((texture, copy)) = fresh_placed(64, 5, 0x5a) else {
            println!("VICTORY_UNAVAILABLE: placed host copies are not fresh here");
            return;
        };
        let Some(Taken::New(job)) = claim(texture, 0, u64::MAX) else { panic!("not taken") };
        inject_failure(InjectAt::Signal);
        send(&job);
        // The worker ends the process; until then the job stays PENDING and
        // is never reverted.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while std::time::Instant::now() < deadline {
            assert_eq!(copy.ahead.load(Acquire), PENDING, "a submitted batch was reverted or marked done");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        panic!("the failed Signal did not end in the terminal failure");
    }

    /// M3D-V Finding 3a: `registered_with_timeout` returns `None` within its
    /// bounded deadline when a `PENDING` claim never registers a job, instead
    /// of spinning indefinitely.
    #[test]
    fn m3dv_3a_registered_times_out_boundedly_when_pending_never_registers() {
        let Some(_host) = crate::host::host() else {
            eprintln!("VICTORY_UNAVAILABLE: WARP host device required");
            return;
        };
        let tex = crate::resource::test_texture_2d(4, 4, 1, 1, 28, 0);
        let copy = crate::resource::host_copy(tex).expect("WARP host texture");
        copy.ahead.store(PENDING, Release);
        let started = std::time::Instant::now();
        let got = registered_with_timeout(&copy, std::time::Duration::from_millis(60));
        let elapsed = started.elapsed();
        copy.ahead.store(NONE, Release);
        assert!(got.is_none(), "unregistered PENDING claim must time out to None");
        assert!(
            elapsed >= std::time::Duration::from_millis(50)
                && elapsed < std::time::Duration::from_millis(1000),
            "bounded timeout expected ~60ms, got {elapsed:?}"
        );
    }

    /// M3D-V Finding 3b: a competing producer whose `compare_exchange(NONE, PENDING)`
    /// fails with `Err(PENDING)` joins the winner's registration via `registered`
    /// once the winner inserts its job into `ON_THEIR_WAY` and notifies `LANDED`.
    #[test]
    fn m3dv_3b_competing_claim_cas_loser_joins_pending_job() {
        let Some(_host) = crate::host::host() else {
            eprintln!("VICTORY_UNAVAILABLE: WARP host device required");
            return;
        };
        let Some((texture, copy)) = fresh_placed(64, 5, 0x7e) else {
            eprintln!("VICTORY_UNAVAILABLE: placed host copies are not fresh here");
            return;
        };
        // Winner establishes PENDING before building staging / registering.
        assert_eq!(
            copy.ahead.compare_exchange(NONE, PENDING, std::sync::atomic::Ordering::AcqRel, Acquire),
            Ok(NONE)
        );
        let staging = super::super::staging(texture, &copy, 0).expect("staging");
        let winner_job = Arc::new(Job {
            staging,
            copy: copy.clone(),
            asked: std::time::Instant::now(),
            then: Mutex::new(Some(Vec::new())),
        });

        // Competing producer hits CAS Err(PENDING) and waits in `registered_with_timeout`.
        let loser_copy = copy.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let loser = std::thread::spawn(move || {
            let cas = loser_copy.ahead.compare_exchange(
                NONE,
                PENDING,
                std::sync::atomic::Ordering::AcqRel,
                Acquire,
            );
            assert_eq!(cas, Err(PENDING));
            let joined = registered_with_timeout(&loser_copy, std::time::Duration::from_secs(2));
            tx.send(joined).unwrap();
        });

        // Before registration, the loser must still be waiting (not returned None early).
        assert!(
            rx.recv_timeout(std::time::Duration::from_millis(60)).is_err(),
            "competing claim returned before winner registered"
        );

        // Winner registers in `ON_THEIR_WAY` and notifies `LANDED`.
        {
            let mut way = ON_THEIR_WAY.lock().unwrap_or_else(|e| e.into_inner());
            way.push((winner_job.copy.serial, winner_job.clone()));
            IN_FLIGHT.store(way.len(), Release);
        }
        LANDED.notify_all();

        let joined = rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("loser did not wake on registration")
            .expect("loser must receive winner's Arc<Job>");
        assert!(Arc::ptr_eq(&joined, &winner_job));
        loser.join().unwrap();

        // Clean up the synthetic registration without submitting.
        {
            let mut way = ON_THEIR_WAY.lock().unwrap_or_else(|e| e.into_inner());
            way.retain(|(s, _)| *s != winner_job.copy.serial);
            IN_FLIGHT.store(way.len(), Release);
        }
        copy.ahead.store(NONE, Release);
    }
}
