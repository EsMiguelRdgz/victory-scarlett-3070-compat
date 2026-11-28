//! (P1) Controlled physical synthetic validation: the in-process gate and
//! watchdog. Test-only (`#[cfg(all(test, windows))]`). It observes the host
//! device and changes nothing in it.
//!
//! [`run`] wraps one reviewed fixture body:
//! - **begin.** Check the environment. Create (or take) the host device.
//!   Verify the adapter identity against what the supervisor was approved
//!   for: vendor, device, LUID, and not the software adapter. Then verify
//!   the diagnostics the pass requires: Debug Layer, InfoQueue with a
//!   message callback, DRED. Record baselines and start the watchdog
//!   thread. Any failure prints `P1_STOP <reason>` and **exits the process**
//!   before the fixture can submit anything.
//! - **the fixture body**, on the test thread. In the validation pass
//!   `ASSERT_DEBUG_MESSAGES` is set, so the host's own `log_messages` also
//!   panics on a debug-layer error.
//! - **end.** No debug-layer error, the device is present, every
//!   submission has completed, and the counters are reported.
//!
//! The watchdog thread runs every 25 ms and exits the process with
//! `P1_STOP` on any of these:
//! - the submission lock held, or a signalled fence value not completed,
//!   for longer than the completion limit (2 s). `Host::execute` waits
//!   with `INFINITE` under that lock, so the time it is held bounds a
//!   completion wait;
//! - device removal, then a DRED summary is printed;
//! - any debug-layer message of severity ERROR or CORRUPTION, which the
//!   callback sees even when the host's `log_messages` has drained the
//!   queue;
//! - private bytes above the absolute limit (2 GiB);
//! - local video memory growth above the limit (512 MiB) since begin;
//! - the process deadline (300 s).
//!
//! Once a second it prints a `P1_HEARTBEAT` line with the memory
//! telemetry. The supervisor kills the process after 10 s without output.

use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::{Mutex, OnceLock, TryLockError};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::core::Interface;

/// Hard limits from M3E-V §11. The environment may only lower them.
const FENCE_MS: u64 = 2_000;
const PROCESS_SECONDS: u64 = 300;
const PRIVATE_LIMIT_MIB: u64 = 2_048;
const VRAM_GROWTH_MIB: u64 = 512;
pub(crate) const ROUND50_GROWTH_MIB: u64 = 64;
pub(crate) const BATCH_ROUNDS: u32 = 200;

/// Writes one line to stderr directly (not through the test harness's capture).
pub(crate) fn line(text: &str) {
    let mut e = std::io::stderr().lock();
    let _ = writeln!(e, "{text}");
    let _ = e.flush();
}

/// Stops the run: reason, DRED summary if the device was removed, exit.
pub(crate) fn stop(reason: &str) -> ! {
    line(&format!("P1_STOP {reason}"));
    dred_summary();
    std::process::exit(70)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Mode {
    Physical,
    SelfTestWarp,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Pass {
    /// Debug Layer + GPU-based validation + DRED + InfoQueue (M3E-V §11 first pass).
    Validation,
    /// No debug layer (§11 second, timing pass).
    Timing,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Expected {
    pub(crate) vendor: u32,
    pub(crate) device: u32,
    pub(crate) luid: u64,
}

#[derive(Debug)]
pub(crate) struct Config {
    pub(crate) mode: Mode,
    pub(crate) pass: Pass,
    pub(crate) expected: Option<Expected>,
    fence_ms: u64,
    process_seconds: u64,
    private_limit: u64,
    vram_growth: u64,
    mute: bool,
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

fn hex(get: &dyn Fn(&str) -> Option<String>, name: &str) -> Result<u64, String> {
    let v = get(name).ok_or_else(|| format!("{name} is required in physical mode"))?;
    u64::from_str_radix(&v, 16).map_err(|_| format!("{name} is not hexadecimal"))
}

/// The run's configuration, checked before any device exists. Pure on the
/// environment so that its refusals are unit-tested.
pub(crate) fn config(get: &dyn Fn(&str) -> Option<String>) -> Result<Config, String> {
    let on = |name: &str| get(name).is_some_and(|v| v == "1");
    let set = |name: &str| get(name).is_some();
    let mode = match get("P1_MODE").as_deref() {
        Some("physical") => Mode::Physical,
        Some("selftest-warp") => Mode::SelfTestWarp,
        Some(other) => return Err(format!("P1_MODE={other} is not physical or selftest-warp")),
        None => return Err("P1_MODE is required".into()),
    };
    let pass = match get("P1_PASS").as_deref() {
        Some("validation") => Pass::Validation,
        Some("timing") => Pass::Timing,
        _ => return Err("P1_PASS must be validation or timing".into()),
    };
    // No silent software adapter: a diagnostics build honours
    // VICTORY_D3D12_WARP, so it must be absent in every P1 process.
    if set("VICTORY_D3D12_WARP") {
        return Err("VICTORY_D3D12_WARP is set: the host would use the software adapter".into());
    }
    match mode {
        Mode::Physical => {
            if !on("VICTORY_TEST_HARDWARE_GPU") {
                return Err("physical mode requires VICTORY_TEST_HARDWARE_GPU=1".into());
            }
            if ["P1_SELFTEST_MUTE"].iter().any(|n| set(n)) {
                return Err("self-test switches are refused in physical mode".into());
            }
        }
        Mode::SelfTestWarp => {
            if set("VICTORY_TEST_HARDWARE_GPU") {
                return Err("the self-test never authorizes the physical GPU".into());
            }
        }
    }
    let diagnostics = [
        "VICTORY_D3D12_DEBUG",
        "VICTORY_D3D12_GBV",
        "VICTORY_D3D12_DRED",
    ];
    match pass {
        Pass::Validation => {
            if !cfg!(feature = "diagnostics") {
                return Err("the validation pass needs a diagnostics build (Debug Layer)".into());
            }
            if let Some(n) = diagnostics.iter().find(|n| !on(n)) {
                return Err(format!("the validation pass requires {n}=1"));
            }
        }
        Pass::Timing => {
            if let Some(n) = diagnostics.iter().find(|n| set(n)) {
                return Err(format!(
                    "the timing pass runs without diagnostics; {n} is set"
                ));
            }
        }
    }
    let expected = match mode {
        Mode::Physical => Some(Expected {
            vendor: hex(get, "P1_VENDOR_ID")? as u32,
            device: hex(get, "P1_DEVICE_ID")? as u32,
            luid: hex(get, "P1_ADAPTER_LUID")?,
        }),
        Mode::SelfTestWarp => None,
    };
    let lim = |name: &str, hard: u64| -> Result<u64, String> {
        match get(name) {
            None => Ok(hard),
            Some(v) => {
                let v: u64 = v.parse().map_err(|_| format!("{name} is not a number"))?;
                if v == 0 || v > hard {
                    return Err(format!("{name}={v} is outside 1..={hard}"));
                }
                Ok(v)
            }
        }
    };
    Ok(Config {
        mode,
        pass,
        expected,
        fence_ms: lim("P1_FENCE_MS", FENCE_MS)?,
        process_seconds: lim("P1_PROCESS_SECONDS", PROCESS_SECONDS)?,
        private_limit: lim("P1_PRIVATE_LIMIT_MIB", PRIVATE_LIMIT_MIB)? << 20,
        vram_growth: lim("P1_VRAM_GROWTH_MIB", VRAM_GROWTH_MIB)? << 20,
        mute: mode == Mode::SelfTestWarp && on("P1_SELFTEST_MUTE"),
    })
}

/// What the adapter must be. Pure, so that its refusals are unit-tested.
pub(crate) fn identity(
    mode: Mode,
    expected: Option<Expected>,
    vendor: u32,
    device: u32,
    software: bool,
    desc_luid: u64,
    device_luid: u64,
) -> Result<(), String> {
    if desc_luid != device_luid {
        return Err(format!(
            "the device's LUID {device_luid:016X} is not its adapter's {desc_luid:016X}"
        ));
    }
    match mode {
        Mode::Physical => {
            let e = expected.ok_or("no approved adapter identity")?;
            if software {
                return Err("the host device is on a software adapter".into());
            }
            if vendor != e.vendor || device != e.device {
                return Err(format!(
                    "adapter {vendor:04X}:{device:04X} is not the approved {:04X}:{:04X}",
                    e.vendor, e.device
                ));
            }
            if device_luid != e.luid {
                return Err(format!(
                    "adapter LUID {device_luid:016X} is not the approved {:016X}",
                    e.luid
                ));
            }
            Ok(())
        }
        Mode::SelfTestWarp => {
            if !software {
                return Err("the self-test must run on the software adapter".into());
            }
            Ok(())
        }
    }
}

/// The host adapter's vendor, device, software flag and LUID.
pub(crate) fn adapter_desc(host: &super::Host) -> Option<(u32, u32, bool, u64)> {
    // SAFETY: a plain query.
    let d = unsafe { host.adapter.as_ref()?.GetDesc1().ok()? };
    Some((
        d.VendorId,
        d.DeviceId,
        d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0,
        luid(d.AdapterLuid),
    ))
}

fn luid(l: windows::Win32::Foundation::LUID) -> u64 {
    (u64::from(l.HighPart as u32) << 32) | u64::from(l.LowPart)
}

/// Process memory: private commit, working set, peak commit (bytes).
pub(crate) fn process_memory() -> [u64; 3] {
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut c = PROCESS_MEMORY_COUNTERS {
        cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ..Default::default()
    };
    // SAFETY: our own process and a sized structure.
    unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
    [
        c.PagefileUsage as u64,
        c.WorkingSetSize as u64,
        c.PeakPagefileUsage as u64,
    ]
}

/// Local and non-local video memory this process uses (bytes).
pub(crate) fn video_memory() -> [u64; 2] {
    match super::host().and_then(|h| h.video_memory_groups()) {
        Some([own, shared]) => [own[1], shared[1]],
        None => [0, 0],
    }
}

pub(crate) fn mib(b: u64) -> f64 {
    b as f64 / 1_048_576.0
}

// The debug layer's messages, seen by the callback as they are produced.
static MESSAGES: AtomicU64 = AtomicU64::new(0);
static WARNINGS: AtomicU64 = AtomicU64::new(0);
static ERRORS: AtomicU64 = AtomicU64::new(0);
static FIRST_ERROR: Mutex<Option<String>> = Mutex::new(None);

unsafe extern "system" fn on_message(
    _category: D3D12_MESSAGE_CATEGORY,
    severity: D3D12_MESSAGE_SEVERITY,
    id: D3D12_MESSAGE_ID,
    description: windows::core::PCSTR,
    _context: *mut core::ffi::c_void,
) {
    MESSAGES.fetch_add(1, SeqCst);
    // SAFETY: the runtime passes a NUL-terminated description.
    let text = unsafe { description.to_string() }.unwrap_or_default();
    if severity.0 <= D3D12_MESSAGE_SEVERITY_ERROR.0 {
        if let Ok(mut first) = FIRST_ERROR.try_lock()
            && first.is_none()
        {
            *first = Some(format!("id {} {text}", id.0));
        }
        ERRORS.fetch_add(1, SeqCst);
        line(&format!(
            "P1_D3D12 severity={} id={} {text}",
            severity.0, id.0
        ));
    } else if severity.0 == D3D12_MESSAGE_SEVERITY_WARNING.0 {
        WARNINGS.fetch_add(1, SeqCst);
        line(&format!("P1_D3D12 severity=2 id={} {text}", id.0));
    }
}

fn debug_error() -> Option<String> {
    (ERRORS.load(SeqCst) > 0).then(|| {
        FIRST_ERROR
            .lock()
            .ok()
            .and_then(|f| f.clone())
            .unwrap_or_else(|| "(text not captured)".into())
    })
}

/// A DRED summary, if the device was removed.
fn dred_summary() {
    let Some(host) = super::host() else { return };
    // SAFETY: plain queries on a live (possibly removed) device.
    unsafe {
        let Err(reason) = host.device.GetDeviceRemovedReason() else {
            return;
        };
        line(&format!("P1_DRED removed_reason={reason}"));
        let Ok(dred) = host.device.cast::<ID3D12DeviceRemovedExtendedData>() else {
            line("P1_DRED unavailable (no ID3D12DeviceRemovedExtendedData)");
            return;
        };
        match dred.GetAutoBreadcrumbsOutput() {
            Ok(out) => {
                let (mut nodes, mut node) = (0, out.pHeadAutoBreadcrumbNode);
                while !node.is_null() && nodes < 4096 {
                    let n = &*node;
                    let done = if n.pLastBreadcrumbValue.is_null() {
                        u32::MAX
                    } else {
                        *n.pLastBreadcrumbValue
                    };
                    if done < n.BreadcrumbCount {
                        line(&format!(
                            "P1_DRED incomplete_list breadcrumbs={} completed={done}",
                            n.BreadcrumbCount
                        ));
                    }
                    nodes += 1;
                    node = n.pNext;
                }
                line(&format!("P1_DRED breadcrumb_nodes={nodes}"));
            }
            Err(e) => line(&format!("P1_DRED breadcrumbs unavailable: {e}")),
        }
        match dred.GetPageFaultAllocationOutput() {
            Ok(out) => line(&format!("P1_DRED page_fault_va={:#x}", out.PageFaultVA)),
            Err(e) => line(&format!("P1_DRED page fault unavailable: {e}")),
        }
    }
}

/// Reads and clears the InfoQueue's stored messages: (severity, id, text).
fn take_stored(queue: &ID3D12InfoQueue) -> Vec<(i32, i32, String)> {
    let mut out = Vec::new();
    // SAFETY: each message is read into a buffer of the size the queue
    // reports, then the queue is emptied (as `Host::log_messages` does).
    unsafe {
        for i in 0..queue.GetNumStoredMessages() {
            let mut size = 0;
            if queue.GetMessage(i, None, &mut size).is_err() || size == 0 {
                continue;
            }
            let mut buffer = vec![0u64; size.div_ceil(8)];
            let message = buffer.as_mut_ptr().cast::<D3D12_MESSAGE>();
            if queue.GetMessage(i, Some(message), &mut size).is_ok() {
                let m = &*message;
                let text = std::slice::from_raw_parts(m.pDescription, m.DescriptionByteLength);
                let text = String::from_utf8_lossy(text)
                    .trim_end_matches('\0')
                    .to_owned();
                out.push((m.Severity.0, m.ID.0, text));
            }
        }
        queue.ClearStoredMessages();
    }
    out
}

/// The only debug-layer errors a P1 process accepts: the host's own view
/// heap limit probe (`descriptor::host::probe_view_limit`), which finds the
/// largest shader-visible view heap the device takes by trying to create
/// one (2 x `RAW_TWINS` = 4,194,304, then `UNCAPPED_VIEWS` = 2,097,152).
/// A capped device refuses the larger sizes with this one message. `begin`
/// runs the probe itself, before the callback is registered and before
/// any workload; any other error at that point stops the run.
pub(crate) fn expected_probe_error(id: i32, text: &str) -> bool {
    const PROBES: [u32; 2] = [4_194_304, 2_097_152];
    let prefix = "ID3D12Device::CreateDescriptorHeap: D3D12_DESCRIPTOR_HEAP_DESC.NumDescriptors ";
    let Some(rest) = text.strip_prefix(prefix) else {
        return false;
    };
    let Some((count, limit)) = rest.split_once(", but the limit for shader visible view heaps is ")
    else {
        return false;
    };
    id == 645
        && count.parse::<u32>().is_ok_and(|c| PROBES.contains(&c))
        && limit
            .parse::<u32>()
            .is_ok_and(|l| (1..4_194_304).contains(&l))
}

struct State {
    config: Config,
    started: Instant,
    vram_base: u64,
}

static STATE: OnceLock<State> = OnceLock::new();
static BEGUN: AtomicBool = AtomicBool::new(false);

pub(crate) fn config_of_run() -> &'static Config {
    &STATE.get().expect("begin first").config
}

fn counters() -> String {
    let refused: Vec<u64> = crate::descriptor::views::REFUSED
        .iter()
        .map(|c| c.load(SeqCst))
        .collect();
    let normalized: Vec<u64> = crate::sampler::NORMALIZED
        .iter()
        .map(|c| c.load(SeqCst))
        .collect();
    format!("refused={refused:?} normalized={normalized:?}")
}

fn begin(name: &str) {
    if BEGUN.swap(true, SeqCst) {
        stop("one fixture per process");
    }
    let config = config(&|n| env(n)).unwrap_or_else(|e| stop(&e));
    line(&format!(
        "P1_CONFIG fixture={name} mode={:?} pass={:?}",
        config.mode, config.pass
    ));
    let Some(host) = super::host() else {
        stop("no host device")
    };
    let Some(adapter) = host.adapter.as_ref() else {
        stop("the host has no DXGI adapter")
    };
    // SAFETY: plain queries.
    let (desc, device_luid) = unsafe {
        (
            adapter
                .GetDesc1()
                .unwrap_or_else(|e| stop(&format!("GetDesc1: {e}"))),
            luid(host.device.GetAdapterLuid()),
        )
    };
    let software = desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0;
    let name16 = String::from_utf16_lossy(&desc.Description);
    line(&format!(
        "P1_ADAPTER vendor={:04X} device={:04X} subsys={:08X} rev={} luid={:016X} software={software} dedicated_mib={} name={}",
        desc.VendorId,
        desc.DeviceId,
        desc.SubSysId,
        desc.Revision,
        device_luid,
        desc.DedicatedVideoMemory >> 20,
        name16.trim_end_matches('\0')
    ));
    if let Err(e) = identity(
        config.mode,
        config.expected,
        desc.VendorId,
        desc.DeviceId,
        software,
        luid(desc.AdapterLuid),
        device_luid,
    ) {
        stop(&e);
    }
    match config.pass {
        Pass::Validation => {
            let Some(queue) = host.messages.as_ref() else {
                stop("validation pass: no InfoQueue (the Debug Layer was not enabled)")
            };
            // What the runtime reported while the device was made: no error.
            for (severity, id, text) in take_stored(queue) {
                line(&format!(
                    "P1_D3D12_AT_CREATION severity={severity} id={id} {text}"
                ));
                if severity <= D3D12_MESSAGE_SEVERITY_ERROR.0 {
                    stop(&format!(
                        "D3D12 debug layer error at device creation: id {id} {text}"
                    ));
                }
            }
            // The host's view heap limit probe, now rather than inside the
            // workload: only its own refusals are accepted.
            crate::descriptor::host::probe_view_limit();
            for (severity, id, text) in take_stored(queue) {
                if severity <= D3D12_MESSAGE_SEVERITY_ERROR.0 {
                    if !expected_probe_error(id, &text) {
                        stop(&format!(
                            "D3D12 debug layer error in the view heap probe: id {id} {text}"
                        ));
                    }
                    line(&format!("P1_DIAG expected_probe_refusal id={id} {text}"));
                } else {
                    line(&format!(
                        "P1_D3D12_PROBE severity={severity} id={id} {text}"
                    ));
                }
            }
            let Ok(queue1) = queue.cast::<ID3D12InfoQueue1>() else {
                stop("validation pass: no ID3D12InfoQueue1 (message callback)")
            };
            let mut cookie = 0u32;
            // SAFETY: a 'static callback; the cookie outlives the call.
            if let Err(e) = unsafe {
                queue1.RegisterMessageCallback(
                    Some(on_message),
                    D3D12_MESSAGE_CALLBACK_FLAG_NONE,
                    std::ptr::null_mut(),
                    &mut cookie,
                )
            } {
                stop(&format!("validation pass: RegisterMessageCallback: {e}"));
            }
            let debug_device = host.device.cast::<ID3D12DebugDevice1>().is_ok();
            let dred = host
                .device
                .cast::<ID3D12DeviceRemovedExtendedData>()
                .is_ok();
            let mut gbv = D3D12_DEBUG_DEVICE_GPU_BASED_VALIDATION_SETTINGS::default();
            let gbv_read = host.device.cast::<ID3D12DebugDevice1>().is_ok_and(|d| {
                // SAFETY: the structure the parameter names, with its size.
                unsafe {
                    d.GetDebugParameter(
                        D3D12_DEBUG_DEVICE_PARAMETER_GPU_BASED_VALIDATION_SETTINGS,
                        (&raw mut gbv).cast(),
                        size_of_val(&gbv) as u32,
                    )
                }
                .is_ok()
            });
            if !debug_device {
                stop("validation pass: no ID3D12DebugDevice1");
            }
            if !dred {
                stop("validation pass: no ID3D12DeviceRemovedExtendedData (DRED)");
            }
            line(&format!(
                "P1_DIAG debug_layer=on infoqueue_callback=registered cookie={cookie} debug_device1=yes dred=yes gbv_settings_read={gbv_read} gbv_patch_mode={} gbv_pso_flags={}",
                gbv.DefaultShaderPatchMode.0, gbv.PipelineStateCreateFlags.0
            ));
        }
        Pass::Timing => {
            if host.messages.is_some() {
                stop("timing pass: the Debug Layer is on");
            }
            line("P1_DIAG debug_layer=off (timing pass)");
        }
    }
    let [private, working, peak] = process_memory();
    let [local, nonlocal] = video_memory();
    line(&format!(
        "P1_BASELINE private_mib={:.1} working_mib={:.1} peak_commit_mib={:.1} local_mib={:.1} nonlocal_mib={:.1} {}",
        mib(private),
        mib(working),
        mib(peak),
        mib(local),
        mib(nonlocal),
        counters()
    ));
    let state = STATE.get_or_init(|| State {
        config,
        started: Instant::now(),
        vram_base: local,
    });
    if private > state.config.private_limit {
        stop("private bytes above the limit before the fixture");
    }
    std::thread::Builder::new()
        .name("p1-watchdog".into())
        .spawn(watchdog)
        .unwrap_or_else(|e| stop(&format!("watchdog thread: {e}")));
    line(&format!("P1_BEGIN_OK fixture={name}"));
}

/// Checks memory against the limits; the reason if one is exceeded.
pub(crate) fn memory_check() -> Result<[u64; 5], String> {
    let s = STATE.get().ok_or("begin first")?;
    let [private, working, peak] = process_memory();
    let [local, nonlocal] = video_memory();
    if private > s.config.private_limit {
        return Err(format!(
            "private bytes {:.1} MiB above {} MiB",
            mib(private),
            s.config.private_limit >> 20
        ));
    }
    if local > s.vram_base + s.config.vram_growth {
        return Err(format!(
            "local video memory {:.1} MiB grew more than {} MiB from {:.1} MiB",
            mib(local),
            s.config.vram_growth >> 20,
            mib(s.vram_base)
        ));
    }
    Ok([private, working, peak, local, nonlocal])
}

fn watchdog() {
    let s = STATE.get().expect("begin first");
    let host = super::host().expect("host");
    let limit = Duration::from_millis(s.config.fence_ms);
    let (mut held_since, mut pending_since): (Option<Instant>, Option<Instant>) = (None, None);
    let mut last_beat = Instant::now() - Duration::from_secs(2);
    loop {
        let now = Instant::now();
        if now - s.started > Duration::from_secs(s.config.process_seconds) {
            stop(&format!("process watchdog: {} s", s.config.process_seconds));
        }
        // SAFETY: plain queries on the live device and fence.
        let (removed, completed) = unsafe {
            (
                host.device.GetDeviceRemovedReason().err(),
                host.fence.GetCompletedValue(),
            )
        };
        if let Some(e) = removed {
            stop(&format!("device removed: {e}"));
        }
        if completed == u64::MAX {
            stop("device removed (fence reads u64::MAX)");
        }
        match host.submitted.try_lock() {
            Err(TryLockError::WouldBlock) => {
                let since = *held_since.get_or_insert(now);
                if now - since > limit {
                    stop(&format!(
                        "completion timeout: submission lock held {} ms (> {} ms); fence completed={completed}",
                        (now - since).as_millis(),
                        limit.as_millis()
                    ));
                }
            }
            other => {
                held_since = None;
                let submitted = match other {
                    Ok(g) => *g,
                    Err(TryLockError::Poisoned(p)) => *p.into_inner(),
                    Err(TryLockError::WouldBlock) => unreachable!(),
                };
                if completed < submitted {
                    let since = *pending_since.get_or_insert(now);
                    if now - since > limit {
                        stop(&format!(
                            "completion timeout: fence {submitted} not complete after {} ms (completed={completed})",
                            (now - since).as_millis()
                        ));
                    }
                } else {
                    pending_since = None;
                }
            }
        }
        if let Some(e) = debug_error() {
            stop(&format!("D3D12 debug layer error: {e}"));
        }
        if now - last_beat >= Duration::from_secs(1) {
            match memory_check() {
                Err(e) => stop(&e),
                Ok([private, working, peak, local, nonlocal]) => {
                    if !s.config.mute {
                        line(&format!(
                            "P1_HEARTBEAT t_ms={} private_mib={:.1} working_mib={:.1} peak_commit_mib={:.1} local_mib={:.1} nonlocal_mib={:.1} fence={completed} messages={} warnings={}",
                            (now - s.started).as_millis(),
                            mib(private),
                            mib(working),
                            mib(peak),
                            mib(local),
                            mib(nonlocal),
                            MESSAGES.load(SeqCst),
                            WARNINGS.load(SeqCst)
                        ));
                    }
                }
            }
            last_beat = now;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn end(name: &str) {
    let host = super::host().expect("host");
    let s = STATE.get().expect("begin first");
    if s.config.pass == Pass::Validation {
        // Moves anything still stored through the host's own path too.
        let _ = host.log_messages();
    }
    if let Some(e) = debug_error() {
        stop(&format!("D3D12 debug layer error: {e}"));
    }
    // SAFETY: a plain query.
    if let Err(e) = unsafe { host.device.GetDeviceRemovedReason() } {
        stop(&format!("device removed: {e}"));
    }
    let submitted = *host.submitted.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: a plain query.
    let completed = unsafe { host.fence.GetCompletedValue() };
    if completed < submitted {
        stop(&format!(
            "work outstanding at the end: fence {submitted}, completed {completed}"
        ));
    }
    let [private, working, peak, local, nonlocal] = memory_check().unwrap_or_else(|e| stop(&e));
    line(&format!(
        "P1_END_OK fixture={name} seconds={:.2} fence={completed} messages={} warnings={} errors=0 private_mib={:.1} working_mib={:.1} peak_commit_mib={:.1} local_mib={:.1} nonlocal_mib={:.1} {}",
        s.started.elapsed().as_secs_f64(),
        MESSAGES.load(SeqCst),
        WARNINGS.load(SeqCst),
        mib(private),
        mib(working),
        mib(peak),
        mib(local),
        mib(nonlocal),
        counters()
    ));
}

/// Runs one fixture body between the gates (see the module documentation).
pub(crate) fn run(name: &str, body: impl FnOnce()) {
    begin(name);
    let validation = config_of_run().pass == Pass::Validation;
    if validation {
        super::ASSERT_DEBUG_MESSAGES.with(|flag| flag.set(true));
    }
    body();
    if validation {
        super::ASSERT_DEBUG_MESSAGES.with(|flag| flag.set(false));
    }
    end(name);
}

/// The host queue's timestamp frequency (ticks per second).
pub(crate) fn timestamp_frequency() -> u64 {
    let host = super::host().expect("host");
    // SAFETY: a plain query.
    unsafe { host.queue.GetTimestampFrequency() }
        .unwrap_or_else(|e| stop(&format!("GetTimestampFrequency: {e}")))
}

/// Self-test only: refuses unless this is the WARP self-test.
pub(crate) fn require_selftest() {
    if config_of_run().mode != Mode::SelfTestWarp {
        stop("a self-test fixture outside the WARP self-test");
    }
}

/// Self-test: holds the submission lock as a stalled completion wait would.
pub(crate) fn selftest_hold_submission_lock(d: Duration) {
    require_selftest();
    let host = super::host().expect("host");
    let _g = host.submitted.lock().unwrap_or_else(|e| e.into_inner());
    std::thread::sleep(d);
}

/// Self-test: an ERROR message through the debug layer's own queue.
pub(crate) fn selftest_debug_error() {
    require_selftest();
    let host = super::host().expect("host");
    let queue = host.messages.as_ref().expect("InfoQueue");
    // SAFETY: a static NUL-terminated string.
    unsafe {
        queue
            .AddApplicationMessage(
                D3D12_MESSAGE_SEVERITY_ERROR,
                windows::core::s!("P1 self-test error"),
            )
            .expect("AddApplicationMessage");
    }
    std::thread::sleep(Duration::from_secs(2));
}

/// Self-test: removes the (software) device.
pub(crate) fn selftest_remove_device() {
    require_selftest();
    let host = super::host().expect("host");
    // SAFETY: the WARP device of this self-test process.
    unsafe {
        host.device
            .cast::<ID3D12Device5>()
            .expect("ID3D12Device5")
            .RemoveDevice()
    };
    std::thread::sleep(Duration::from_secs(2));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: std::collections::HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        move |n| map.get(n).cloned()
    }

    fn physical() -> Vec<(&'static str, &'static str)> {
        vec![
            ("P1_MODE", "physical"),
            ("P1_PASS", "timing"),
            ("VICTORY_TEST_HARDWARE_GPU", "1"),
            ("P1_VENDOR_ID", "10DE"),
            ("P1_DEVICE_ID", "2488"),
            ("P1_ADAPTER_LUID", "000000000000AF11"),
        ]
    }

    #[test]
    fn p1_config_refuses_what_would_weaken_the_run() {
        assert!(config(&with(&physical())).is_ok());
        let refused = |extra: (&'static str, &'static str), want: &str| {
            let mut p = physical();
            p.retain(|(k, _)| *k != extra.0);
            if !extra.1.is_empty() {
                p.push(extra);
            }
            let e = config(&with(&p))
                .err()
                .unwrap_or_else(|| panic!("{extra:?} accepted"));
            assert!(e.contains(want), "{extra:?}: {e}");
        };
        refused(("VICTORY_D3D12_WARP", "1"), "software adapter");
        refused(
            ("VICTORY_TEST_HARDWARE_GPU", ""),
            "VICTORY_TEST_HARDWARE_GPU=1",
        );
        refused(("P1_SELFTEST_MUTE", "1"), "self-test switches");
        refused(("P1_ADAPTER_LUID", ""), "P1_ADAPTER_LUID is required");
        refused(("P1_FENCE_MS", "2001"), "outside 1..=2000");
        refused(("P1_PROCESS_SECONDS", "301"), "outside 1..=300");
        refused(("P1_PRIVATE_LIMIT_MIB", "2049"), "outside 1..=2048");
        refused(("P1_VRAM_GROWTH_MIB", "513"), "outside 1..=512");
        refused(
            ("VICTORY_D3D12_DEBUG", "1"),
            "timing pass runs without diagnostics",
        );
        refused(("P1_MODE", "warp"), "not physical or selftest-warp");
        // Lower limits are accepted.
        let mut p = physical();
        p.push(("P1_FENCE_MS", "500"));
        assert_eq!(config(&with(&p)).unwrap().fence_ms, 500);
        // The self-test never authorizes the GPU.
        let s = [
            ("P1_MODE", "selftest-warp"),
            ("P1_PASS", "timing"),
            ("VICTORY_TEST_HARDWARE_GPU", "1"),
        ];
        assert!(config(&with(&s)).unwrap_err().contains("never authorizes"));
    }

    #[test]
    fn p1_only_the_view_heap_probe_refusals_are_expected() {
        let m = |n: u32, l: u32| {
            format!(
                "ID3D12Device::CreateDescriptorHeap: D3D12_DESCRIPTOR_HEAP_DESC.NumDescriptors {n}, but the limit for shader visible view heaps is {l}"
            )
        };
        assert!(expected_probe_error(645, &m(4_194_304, 2_097_152)));
        assert!(expected_probe_error(645, &m(2_097_152, 1_000_000)));
        assert!(
            !expected_probe_error(645, &m(1_000_000, 999_999)),
            "a size the probe never asks for"
        );
        assert!(
            !expected_probe_error(646, &m(4_194_304, 2_097_152)),
            "another message"
        );
        assert!(!expected_probe_error(
            645,
            "ID3D12Device::CreateDescriptorHeap: something else"
        ));
        assert!(!expected_probe_error(
            645,
            &(m(4_194_304, 2_097_152) + " trailing")
        ));
    }

    #[test]
    fn p1_identity_refuses_software_and_other_adapters() {
        let e = Some(Expected {
            vendor: 0x10DE,
            device: 0x2488,
            luid: 0xAF11,
        });
        assert!(identity(Mode::Physical, e, 0x10DE, 0x2488, false, 0xAF11, 0xAF11).is_ok());
        let no = |r: Result<(), String>, want: &str| assert!(r.unwrap_err().contains(want));
        // WARP's own identity (vendor 1414, device 008C).
        no(
            identity(Mode::Physical, e, 0x1414, 0x008C, true, 0xC1ED, 0xC1ED),
            "software adapter",
        );
        no(
            identity(Mode::Physical, e, 0x10DE, 0x2484, false, 0xAF11, 0xAF11),
            "not the approved",
        );
        no(
            identity(Mode::Physical, e, 0x10DE, 0x2488, false, 0xAF12, 0xAF12),
            "LUID 000000000000AF12",
        );
        no(
            identity(Mode::Physical, e, 0x10DE, 0x2488, false, 0xAF11, 0xAF12),
            "is not its adapter's",
        );
        no(
            identity(Mode::Physical, None, 0x10DE, 0x2488, false, 0xAF11, 0xAF11),
            "no approved",
        );
        no(
            identity(
                Mode::SelfTestWarp,
                None,
                0x10DE,
                0x2488,
                false,
                0xAF11,
                0xAF11,
            ),
            "software adapter",
        );
        assert!(identity(Mode::SelfTestWarp, None, 0x1414, 0x008C, true, 1, 1).is_ok());
    }
}
