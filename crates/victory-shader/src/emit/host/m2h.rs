//! Single-process, offscreen validation worker. Only the exact opt-in tests enter here.
use super::*;
use crate::emit::m2a_tests as fixtures;
use std::cell::{Cell, RefCell};
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{LUID, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows_sys::Win32::System::ProcessStatus::{GetPerformanceInfo, PERFORMANCE_INFORMATION};

const GIB: u64 = 1 << 30;
const CAP: u64 = 512 << 20;
// Allow for the small descriptor heaps, query heap, command allocator and list.
// Driver-private memory is observable only through DXGI telemetry.
const BOOKKEEPING: u64 = 4 << 20;
const CASE: Duration = Duration::from_secs(60);
const SESSION: Duration = Duration::from_secs(600);
const FENCE: Duration = Duration::from_secs(5);

fn headroom() -> Result<u64, String> {
    let mut p = PERFORMANCE_INFORMATION::default();
    let size = size_of_val(&p) as u32;
    // SAFETY: writable structure of the reported size.
    if unsafe { GetPerformanceInfo(&mut p, size) } == 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    p.CommitLimit
        .checked_sub(p.CommitTotal)
        .and_then(|n| n.checked_mul(p.PageSize))
        .map(|n| n as u64)
        .ok_or_else(|| "invalid system commit sample".into())
}
fn memory(
    a: &IDXGIAdapter3,
    segment: DXGI_MEMORY_SEGMENT_GROUP,
) -> Result<DXGI_QUERY_VIDEO_MEMORY_INFO, String> {
    let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
    unsafe { a.QueryVideoMemoryInfo(0, segment, &mut info) }.map_err(err)?;
    Ok(info)
}

fn admit_bytes(total: u64, bytes: u64, usage: u64, budget: u64) -> Result<u64, String> {
    let next = total
        .checked_add(bytes)
        .filter(|n| *n <= CAP)
        .ok_or("512 MiB allocation cap")?;
    if budget == 0 || (usage as u128 + next as u128) * 10 >= budget as u128 * 7 {
        return Err("projected usage reaches 70% of local budget".into());
    }
    Ok(next)
}
fn budget_ok(used: u64, budget: u64) -> bool {
    budget > 0 && u128::from(used) * 5 < u128::from(budget) * 4
}
fn commit_sample(free: u64, previous_low: &mut bool) -> Result<(), &'static str> {
    if free < 2 * GIB {
        return Err("emergency system commit stop");
    }
    let low = free < 5 * GIB;
    if low && *previous_low {
        return Err("sustained low system commit");
    }
    *previous_low = low;
    Ok(())
}
fn require_start(free: u64) -> Result<(), String> {
    (free >= 25 * GIB)
        .then_some(())
        .ok_or_else(|| "physical preflight requires 25 GiB commit headroom".into())
}
fn fail(reason: &str) -> ! {
    eprintln!("M2H_STOP {reason}");
    std::process::exit(2)
}
struct Watch {
    case: Mutex<Instant>,
    done: AtomicBool,
    stopping: AtomicBool,
    in_flight: Mutex<Option<Instant>>,
}
impl Watch {
    fn start() -> Arc<Self> {
        Self::start_at(Instant::now())
    }
    fn start_at(start: Instant) -> Arc<Self> {
        let watch = Arc::new(Self {
            case: Mutex::new(Instant::now()),
            done: AtomicBool::new(false),
            stopping: AtomicBool::new(false),
            in_flight: Mutex::new(None),
        });
        let w = watch.clone();
        std::thread::spawn(move || {
            while !w.done.load(Ordering::Acquire) {
                if w.in_flight
                    .lock()
                    .unwrap()
                    .is_some_and(|t| t.elapsed() >= FENCE)
                {
                    fail("five-second fence timeout")
                }
                if start.elapsed() >= SESSION {
                    fail("ten-minute session timeout");
                }
                if w.case.lock().unwrap().elapsed() >= CASE {
                    fail("60-second case timeout");
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        let w = watch.clone();
        std::thread::spawn(move || {
            let mut low = false;
            while !w.done.load(Ordering::Acquire) {
                let free = headroom().unwrap_or_else(|e| fail(&e));
                eprintln!("system_commit_free={free}");
                if let Err(reason) = commit_sample(free, &mut low) {
                    if free < 2 * GIB {
                        fail(reason);
                    }
                    w.stopping.store(true, Ordering::Release);
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        });
        watch
    }
}
pub(in crate::emit) struct Session {
    pub(super) queue: ID3D12CommandQueue,
    adapter: IDXGIAdapter3,
    watch: Arc<Watch>,
    monitor: Option<std::thread::JoinHandle<()>>,
    planned: Cell<u64>,
    samples: RefCell<Vec<(f64, f64)>>,
}
impl Drop for Session {
    fn drop(&mut self) {
        self.watch.done.store(true, Ordering::Release);
        if let Some(monitor) = self.monitor.take() {
            monitor.thread().unpark();
            monitor.join().expect("memory monitor");
        }
    }
}
impl Session {
    fn check(&self) -> Result<(), String> {
        if self.watch.stopping.load(Ordering::Acquire) {
            return Err("sustained low system commit".into());
        }
        if headroom()? < 2 * GIB {
            fail("emergency system commit stop")
        }
        let v = memory(&self.adapter, DXGI_MEMORY_SEGMENT_GROUP_LOCAL)?;
        if !budget_ok(v.CurrentUsage, v.Budget) {
            return Err("80% local memory stop or missing budget".into());
        }
        Ok(())
    }
    pub(super) fn admit(&self, bytes: u64) -> Result<(), String> {
        self.check()?;
        let v = memory(&self.adapter, DXGI_MEMORY_SEGMENT_GROUP_LOCAL)?;
        self.planned.set(admit_bytes(
            self.planned.get(),
            bytes,
            v.CurrentUsage,
            v.Budget,
        )?);
        Ok(())
    }
    pub(super) fn submit(
        &self,
        dev: &ID3D12Device,
        list: &ID3D12GraphicsCommandList,
        t: &Timing,
    ) -> Result<(), String> {
        self.check()?;
        unsafe {
            dev.GetDeviceRemovedReason().map_err(err)?;
            let fence: ID3D12Fence = dev.CreateFence(0, D3D12_FENCE_FLAG_NONE).map_err(err)?;
            let cmd = list.cast::<ID3D12CommandList>().map_err(err)?;
            let freq = self.queue.GetTimestampFrequency().map_err(err)?;
            if freq == 0 {
                return Err("zero timestamp frequency".into());
            }
            let event = CreateEventW(None, false, false, None).map_err(err)?;
            let _event_owner = OwnedHandle::from_raw_handle(event.0);
            fence.SetEventOnCompletion(1, event).map_err(err)?;
            let start = Instant::now();
            *self.watch.in_flight.lock().unwrap() = Some(start);
            self.queue.ExecuteCommandLists(&[Some(cmd)]);
            if let Err(e) = self.queue.Signal(&fence, 1) {
                fail(&format!("queue signal {e}"))
            }
            let cpu = start.elapsed().as_secs_f64() * 1e6;
            let remaining = FENCE.saturating_sub(start.elapsed()).as_millis() as u32;
            let waited = WaitForSingleObject(event, remaining);
            if let Err(e) = dev.GetDeviceRemovedReason() {
                fail(&format!("device removed {e}"))
            }
            if waited != WAIT_OBJECT_0 {
                fail(&format!("fence wait failed or timed out: {waited:?}"))
            }
            match fence_ready(fence.GetCompletedValue(), start.elapsed()) {
                Ok(true) => (),
                Ok(false) => fail("incomplete signaled fence"),
                Err(reason) => fail(reason),
            }
            *self.watch.in_flight.lock().unwrap() = None;
            let wait = start.elapsed().as_secs_f64() * 1e6 - cpu;
            let gpu = t.microseconds(freq)?;
            eprintln!(
                "submit_us={cpu:.3} dispatch_us={gpu:.3} fence_wait_us={wait:.3} planned_resource_bytes={}",
                self.planned.get()
            );
            self.samples.borrow_mut().push((cpu, gpu));
            self.planned.set(BOOKKEEPING);
        }
        self.check()
    }
}
fn fence_ready(value: u64, elapsed: Duration) -> Result<bool, &'static str> {
    if value == u64::MAX {
        return Err("fence reported device removal");
    }
    if elapsed >= FENCE {
        return Err("five-second fence timeout");
    }
    Ok(value >= 1)
}

pub(super) struct Timing {
    heap: ID3D12QueryHeap,
    rb: ID3D12Resource,
}
impl Timing {
    pub(super) fn begin(
        dev: &ID3D12Device,
        list: &ID3D12GraphicsCommandList,
        rb: ID3D12Resource,
    ) -> Result<Self, String> {
        unsafe {
            let mut heap: Option<ID3D12QueryHeap> = None;
            dev.CreateQueryHeap(
                &D3D12_QUERY_HEAP_DESC {
                    Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
                    Count: 2,
                    NodeMask: 0,
                },
                &mut heap,
            )
            .map_err(err)?;
            let heap = heap.ok_or("missing timestamp heap")?;
            list.EndQuery(&heap, D3D12_QUERY_TYPE_TIMESTAMP, 0);
            Ok(Self { heap, rb })
        }
    }
    pub(super) fn end(&self, list: &ID3D12GraphicsCommandList) {
        unsafe {
            list.EndQuery(&self.heap, D3D12_QUERY_TYPE_TIMESTAMP, 1);
            list.ResolveQueryData(&self.heap, D3D12_QUERY_TYPE_TIMESTAMP, 0, 2, &self.rb, 0);
        }
    }
    fn microseconds(&self, frequency: u64) -> Result<f64, String> {
        unsafe {
            let mut p = std::ptr::null_mut();
            self.rb.Map(0, None, Some(&mut p)).map_err(err)?;
            let ticks = std::slice::from_raw_parts(p.cast::<u64>(), 2);
            let delta = ticks[1].checked_sub(ticks[0]);
            self.rb.Unmap(0, None);
            Ok(delta.ok_or("timestamp order")? as f64 * 1e6 / frequency as f64)
        }
    }
}
fn luid_bits(v: LUID) -> u64 {
    (v.HighPart as u32 as u64) << 32 | u64::from(v.LowPart)
}
struct Identity {
    luid: u64,
    device: u32,
}
fn exact_worker(name: &str) -> bool {
    let mut expected = [
        name,
        "--ignored",
        "--exact",
        "--nocapture",
        "--test-threads=1",
    ];
    expected.sort();
    let mut args: Vec<_> = std::env::args().skip(1).collect();
    args.sort();
    args == expected
}
fn matches_card(
    id: &Identity,
    luid: u64,
    software: bool,
    vendor: u32,
    device: u32,
    name: &str,
) -> bool {
    !software
        && vendor == 0x10de
        && device == id.device
        && luid == id.luid
        && name == "NVIDIA GeForce RTX 3070"
}
fn physical_request() -> Result<Identity, String> {
    if !hardware_gpu::authorized() {
        return Err("physical GPU requires VICTORY_TEST_HARDWARE_GPU=1".into());
    }
    if !exact_worker("emit::host::m2h::physical_session") {
        return Err("physical worker requires the exact documented arguments".into());
    }
    let read = |k: &str| std::env::var(k).map_err(|_| format!("missing {k}"));
    Ok(Identity {
        luid: u64::from_str_radix(&read("M2H_ADAPTER_LUID")?, 16).map_err(|e| e.to_string())?,
        device: u32::from_str_radix(&read("M2H_DEVICE_ID")?, 16).map_err(|e| e.to_string())?,
    })
}
fn open(physical: bool, watch: Arc<Watch>) -> Result<Host, String> {
    let request = if physical {
        Some(physical_request()?)
    } else {
        None
    };
    let lease = if physical {
        let lock = hardware_gpu::acquire()?;
        require_start(headroom()?)?;
        Some(lock)
    } else {
        None
    };
    unsafe {
        let f: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).map_err(err)?;
        let a: IDXGIAdapter3 = if let Some(id) = &request {
            f.EnumAdapterByLuid(LUID {
                LowPart: id.luid as u32,
                HighPart: (id.luid >> 32) as i32,
            })
            .map_err(err)?
        } else {
            f.EnumWarpAdapter().map_err(err)?
        };
        let desc = a.GetDesc1().map_err(err)?;
        let name = String::from_utf16_lossy(
            &desc.Description[..desc
                .Description
                .iter()
                .position(|c| *c == 0)
                .unwrap_or(desc.Description.len())],
        );
        let software = desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0;
        if let Some(id) = request {
            if !matches_card(
                &id,
                luid_bits(desc.AdapterLuid),
                software,
                desc.VendorId,
                desc.DeviceId,
                &name,
            ) {
                return Err("requested physical identity mismatch".into());
            }
        } else if !software {
            return Err("WARP identity mismatch".into());
        }
        let local = memory(&a, DXGI_MEMORY_SEGMENT_GROUP_LOCAL)?;
        if !budget_ok(local.CurrentUsage, local.Budget) {
            return Err("preflight local budget".into());
        }
        if physical {
            require_start(headroom()?)?;
        }
        let mut device: Option<ID3D12Device> = None;
        D3D12CreateDevice(&a, D3D_FEATURE_LEVEL_12_0, &mut device).map_err(err)?;
        let dev = device.ok_or("missing device")?;
        if luid_bits(dev.GetAdapterLuid()) != luid_bits(desc.AdapterLuid) {
            return Err("created device LUID mismatch".into());
        }
        let mut sm = D3D12_FEATURE_DATA_SHADER_MODEL {
            HighestShaderModel: D3D_SHADER_MODEL_6_6,
        };
        dev.CheckFeatureSupport(
            D3D12_FEATURE_SHADER_MODEL,
            (&raw mut sm).cast(),
            size_of_val(&sm) as u32,
        )
        .map_err(err)?;
        let mut wave = D3D12_FEATURE_DATA_D3D12_OPTIONS1::default();
        dev.CheckFeatureSupport(
            D3D12_FEATURE_D3D12_OPTIONS1,
            (&raw mut wave).cast(),
            size_of_val(&wave) as u32,
        )
        .map_err(err)?;
        let mut formats = D3D12_FEATURE_DATA_D3D12_OPTIONS3::default();
        dev.CheckFeatureSupport(
            D3D12_FEATURE_D3D12_OPTIONS3,
            (&raw mut formats).cast(),
            size_of_val(&formats) as u32,
        )
        .map_err(err)?;
        eprintln!(
            "adapter={name} software={software} vendor={:04x} device={:04x} luid={:016x} sm={:x} wave_min={} wave_max={} typed_cast={} headroom={} local_usage={} local_budget={}",
            desc.VendorId,
            desc.DeviceId,
            luid_bits(desc.AdapterLuid),
            sm.HighestShaderModel.0,
            wave.WaveLaneCountMin,
            wave.WaveLaneCountMax,
            formats.CastingFullyTypedFormatSupported.as_bool(),
            headroom()?,
            local.CurrentUsage,
            local.Budget
        );
        if sm.HighestShaderModel.0 < D3D_SHADER_MODEL_6_6.0 {
            return Err("unavailable: shader model 6.6".into());
        }
        let mut mesh = D3D12_FEATURE_DATA_D3D12_OPTIONS7::default();
        let mesh_tier = dev
            .CheckFeatureSupport(
                D3D12_FEATURE_D3D12_OPTIONS7,
                (&raw mut mesh).cast(),
                size_of_val(&mesh) as u32,
            )
            .map(|()| mesh.MeshShaderTier.0);
        eprintln!("mesh_tier={mesh_tier:?}");
        for format in [
            DXGI_FORMAT_B8G8R8X8_UNORM_SRGB,
            DXGI_FORMAT_B8G8R8A8_UNORM_SRGB,
            DXGI_FORMAT_R32G32B32A32_FLOAT,
            DXGI_FORMAT_R32_UINT,
        ] {
            let mut support = D3D12_FEATURE_DATA_FORMAT_SUPPORT {
                Format: format,
                ..Default::default()
            };
            dev.CheckFeatureSupport(
                D3D12_FEATURE_FORMAT_SUPPORT,
                (&raw mut support).cast(),
                size_of_val(&support) as u32,
            )
            .map_err(err)?;
            eprintln!(
                "format={} support1={:#x} support2={:#x} typed_uav_store={}",
                format.0,
                support.Support1.0,
                support.Support2.0,
                (support.Support2.0 & D3D12_FORMAT_SUPPORT2_UAV_TYPED_STORE.0) != 0
            );
            if format != DXGI_FORMAT_R32_UINT
                && (support.Support1.0 & D3D12_FORMAT_SUPPORT1_SHADER_SAMPLE.0) == 0
            {
                return Err(format!("unavailable: sampling format {}", format.0));
            }
        }
        let queue = dev
            .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                ..Default::default()
            })
            .map_err(err)?;
        let monitor = a.clone();
        let w = watch.clone();
        let device_monitor = dev.clone();
        let monitor_thread = std::thread::spawn(move || {
            while !w.done.load(Ordering::Acquire) {
                if let Err(e) = device_monitor.GetDeviceRemovedReason() {
                    fail(&format!("device removed {e}"))
                }
                let v =
                    memory(&monitor, DXGI_MEMORY_SEGMENT_GROUP_LOCAL).unwrap_or_else(|e| fail(&e));
                let n = memory(&monitor, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL)
                    .unwrap_or_else(|e| fail(&e));
                let free = headroom().unwrap_or_else(|e| fail(&e));
                eprintln!(
                    "memory commit_free={free} local={}/{} nonlocal={}/{}",
                    v.CurrentUsage, v.Budget, n.CurrentUsage, n.Budget
                );
                if !budget_ok(v.CurrentUsage, v.Budget) {
                    fail("local budget stop")
                }
                std::thread::park_timeout(Duration::from_secs(1));
            }
        });
        Ok(Host {
            device: dev,
            _hardware_lease: lease,
            session: Some(Session {
                queue,
                adapter: a,
                watch,
                monitor: Some(monitor_thread),
                planned: Cell::new(BOOKKEEPING),
                samples: RefCell::new(Vec::new()),
            }),
        })
    }
}

// Copy within a DXGI format family, then retain the tiled texture and both
// staging buffers until the single submission has completed.
pub(super) struct CopyCheck {
    rb: ID3D12Resource,
    width: u32,
    height: u32,
    pitch: usize,
}
fn pixel(x: u32, y: u32) -> [u8; 4] {
    [(x ^ y) as u8, (32 + (x + y) % 192) as u8, 64, 17]
}
impl CopyCheck {
    pub(super) fn verify(self) -> Result<(), String> {
        unsafe {
            let mut p = std::ptr::null_mut();
            self.rb.Map(0, None, Some(&mut p)).map_err(err)?;
            let bytes =
                std::slice::from_raw_parts(p.cast::<u8>(), self.pitch * self.height as usize);
            let ok = bytes.chunks_exact(self.pitch).enumerate().all(|(y, row)| {
                row[..self.width as usize * 4]
                    .chunks_exact(4)
                    .enumerate()
                    .all(|(x, v)| v == pixel(x as u32, y as u32))
            });
            self.rb.Unmap(0, None);
            if !ok {
                return Err("compatible texture copy readback differs".into());
            }
        }
        Ok(())
    }
}
type Make<'a> = dyn Fn(
        D3D12_HEAP_TYPE,
        &D3D12_RESOURCE_DESC,
        D3D12_RESOURCE_STATES,
    ) -> Result<ID3D12Resource, String>
    + 'a;
pub(super) fn copy_ramp(
    dev: &ID3D12Device,
    list: &ID3D12GraphicsCommandList,
    width: u32,
    height: u32,
    mapping: u32,
    at: D3D12_CPU_DESCRIPTOR_HANDLE,
    make: &Make<'_>,
) -> Result<([ID3D12Resource; 3], CopyCheck), String> {
    let native_alpha = mapping != FORCE_ONE_RED;
    let (from, to) = if mapping == D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING {
        (
            DXGI_FORMAT_B8G8R8X8_UNORM_SRGB,
            DXGI_FORMAT_B8G8R8X8_UNORM_SRGB,
        )
    } else if native_alpha {
        (DXGI_FORMAT_B8G8R8X8_UNORM, DXGI_FORMAT_B8G8R8X8_UNORM_SRGB)
    } else {
        (DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM_SRGB)
    };
    let texture = |format| D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: width.into(),
        Height: height,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        ..Default::default()
    };
    let pitch = (width as usize * 4).next_multiple_of(256);
    let buffer = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: (pitch * height as usize) as u64,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let src = make(
        D3D12_HEAP_TYPE_DEFAULT,
        &texture(from),
        D3D12_RESOURCE_STATE_COPY_DEST,
    )?;
    let dst = make(
        D3D12_HEAP_TYPE_DEFAULT,
        &texture(to),
        D3D12_RESOURCE_STATE_COPY_DEST,
    )?;
    let upload = make(
        D3D12_HEAP_TYPE_UPLOAD,
        &buffer,
        D3D12_RESOURCE_STATE_GENERIC_READ,
    )?;
    let rb = make(
        D3D12_HEAP_TYPE_READBACK,
        &buffer,
        D3D12_RESOURCE_STATE_COPY_DEST,
    )?;
    unsafe {
        let mut p = std::ptr::null_mut();
        upload.Map(0, None, Some(&mut p)).map_err(err)?;
        let bytes = std::slice::from_raw_parts_mut(p.cast::<u8>(), pitch * height as usize);
        for (y, row) in bytes.chunks_exact_mut(pitch).enumerate() {
            for (x, v) in row[..width as usize * 4].chunks_exact_mut(4).enumerate() {
                v.copy_from_slice(&pixel(x as u32, y as u32));
            }
        }
        upload.Unmap(0, None);
        let sub = |r: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(r),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: 0,
            },
        };
        let staged = |r: &ID3D12Resource, format| D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(r),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: 0,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                        Format: format,
                        Width: width,
                        Height: height,
                        Depth: 1,
                        RowPitch: pitch as u32,
                    },
                },
            },
        };
        list.CopyTextureRegion(&sub(&src), 0, 0, 0, &staged(&upload, from), None);
        list.ResourceBarrier(&[transition(
            &src,
            D3D12_RESOURCE_STATE_COPY_DEST,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
        )]);
        list.CopyResource(&dst, &src);
        list.ResourceBarrier(&[transition(
            &dst,
            D3D12_RESOURCE_STATE_COPY_DEST,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
        )]);
        list.CopyTextureRegion(&staged(&rb, to), 0, 0, 0, &sub(&dst), None);
        list.ResourceBarrier(&[transition(
            &dst,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
            D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
        )]);
        dev.CreateShaderResourceView(
            &dst,
            Some(&D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: to,
                ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                Shader4ComponentMapping: mapping,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2D: D3D12_TEX2D_SRV {
                        MipLevels: 1,
                        ..Default::default()
                    },
                },
            }),
            at,
        );
    }
    Ok((
        [src, dst, upload],
        CopyCheck {
            rb,
            width,
            height,
            pitch,
        },
    ))
}
const ALPHA_TO_RED: u32 = 3 | 1 << 3 | 2 << 6 | 3 << 9 | 1 << 12;
const FORCE_ONE_RED: u32 = 5 | 1 << 3 | 2 << 6 | 5 << 9 | 1 << 12;
impl Host {
    pub(in crate::emit) fn translate_fixture(
        &self,
        native: &crate::native::NativeProgram,
    ) -> Result<(HostShader, crate::resource::Resources), crate::ShaderError> {
        crate::emit::intersect_tests::build_compute_shader_timed(native, |micros| {
            if self.session.is_some() {
                eprintln!("translation_us={micros}");
            }
        })
    }
    pub(in crate::emit) fn check_resource_views(
        &self,
        root: &ID3D12RootSignature,
        pso: &ID3D12PipelineState,
        n: usize,
    ) {
        let decode = |v: f64| ((v / 255.0 + 0.055) / 1.055).powf(2.4);
        let half = |h: u16| {
            // All expected samples are positive normal half floats.
            (1.0 + f64::from(h & 1023) / 1024.0) * 2.0f64.powi(i32::from(h >> 10) - 15)
        };
        for (width, height) in [(64, 64), (512, 512), (1920, 1080)] {
            for (mapping, red) in [
                (D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING, decode(64.)),
                (ALPHA_TO_RED, 1.),
                (FORCE_ONE_RED, 1.),
            ] {
                let out = self
                    .dispatch(
                        root,
                        pso,
                        &Dispatch {
                            roots: vec![(0, Root::Constants(vec![0; n]))],
                            views: &[
                                View::CopiedSrgb {
                                    mapping,
                                    width,
                                    height,
                                },
                                View::RawUav(1),
                            ],
                            samplers: &[],
                            groups: [1, 1, 1],
                        },
                    )
                    .expect("mapped sample and compatible copy");
                eprintln!("resource width={width} height={height} mapping={mapping:#x}");
                let word = out[0][0];
                assert!(
                    (half(word as u16) - red).abs() < 0.001
                        && (half((word >> 16) as u16)
                            - decode(f64::from(pixel(width / 2, height / 2)[1])))
                        .abs()
                            < 0.001,
                    "{width}x{height} mapping={mapping:#x} readback={word:#x}"
                );
                if red == 1. {
                    assert_eq!(word as u16, 0x3c00)
                }
            }
        }
    }
}
fn run(physical: bool) {
    let watch = Watch::start();
    let validator =
        crate::emit::validator::Validator::default_path().expect("unavailable: DXIL validator");
    eprintln!("validator={validator:?}");
    crate::emit::validator::Validator::load(Some(&validator))
        .expect("unavailable: DXIL validator load");
    let host = open(physical, watch.clone()).unwrap_or_else(|e| fail(&e));
    let session = host.session.as_ref().unwrap();
    let cases: [(&str, fn(&Host)); 7] = [
        (
            "scalar_shift_scc",
            fixtures::s_lshl_add_u32_sets_scc_to_unsigned_overflow_case,
        ),
        (
            "scalar_minmax_scc",
            fixtures::s_min_max_sets_scc_to_comparison_result_case,
        ),
        (
            "fp16_nan",
            fixtures::v_cvt_i16_f16_uses_integer_nan_check_and_matches_isa_case,
        ),
        (
            "fp16_rounding",
            fixtures::packed_and_mix_f16_honor_f16_nearest_case,
        ),
        (
            "samplers_and_resources",
            fixtures::sampler_phi_with_d16_emits_valid_dxil_and_samples_correctly_case,
        ),
        (
            "3d_offsets",
            fixtures::image_sample_lz_o_3d_applies_z_texel_offset_case,
        ),
        (
            "array_lod",
            fixtures::image_gather4_l_2d_array_reads_explicit_mip_and_slice_case,
        ),
    ];
    for (name, case) in cases {
        *watch.case.lock().unwrap() = Instant::now();
        let mut repeats: Vec<Vec<(f64, f64)>> = Vec::new();
        for round in 0..=5 {
            session.check().unwrap();
            session.samples.borrow_mut().clear();
            eprintln!(
                "case={name} phase={} round={round}",
                if round == 0 { "first" } else { "repeat" }
            );
            case(&host);
            let samples = session.samples.borrow();
            assert!(!samples.is_empty());
            if round == 0 {
                repeats.resize_with(samples.len(), Vec::new);
            } else {
                assert_eq!(repeats.len(), samples.len());
                for (bucket, sample) in repeats.iter_mut().zip(samples.iter()) {
                    bucket.push(*sample);
                }
            }
            session.check().unwrap();
        }
        for (index, bucket) in repeats.iter().enumerate() {
            for (metric, mut values) in [
                ("submit_us", bucket.iter().map(|p| p.0).collect::<Vec<_>>()),
                (
                    "dispatch_us",
                    bucket.iter().map(|p| p.1).collect::<Vec<_>>(),
                ),
            ] {
                values.sort_by(f64::total_cmp);
                eprintln!(
                    "case={name} submission_index={index} phase=repeat {metric} n={} median={:.3} p95={:.3}",
                    values.len(),
                    values[(values.len() - 1) / 2],
                    values[(values.len() * 95).div_ceil(100) - 1]
                );
            }
        }
        eprintln!("M2H_PASS {name}");
    }
}
#[test]
#[ignore = "isolated serial validation worker"]
fn warp_session() {
    assert!(
        exact_worker("emit::host::m2h::warp_session"),
        "use tools/test-m2h.ps1"
    );
    run(false)
}
#[test]
#[ignore = "requires separate repository-owner physical authorization"]
fn physical_session() {
    physical_request().expect("physical authorization");
    run(true)
}
#[test]
fn safety_boundaries() {
    let card = Identity {
        luid: 17,
        device: 0x2484,
    };
    let check = |luid, software, vendor, device, name| {
        matches_card(&card, luid, software, vendor, device, name)
    };
    assert!(check(17, false, 0x10de, 0x2484, "NVIDIA GeForce RTX 3070"));
    assert!(!check(18, false, 0x10de, 0x2484, "NVIDIA GeForce RTX 3070"));
    assert!(!check(17, true, 0x10de, 0x2484, "NVIDIA GeForce RTX 3070"));
    assert!(!check(17, false, 0x1414, 0x2484, "NVIDIA GeForce RTX 3070"));
    assert!(!check(17, false, 0x10de, 0x2488, "NVIDIA GeForce RTX 3070"));
    assert!(!check(
        17,
        false,
        0x10de,
        0x2484,
        "NVIDIA GeForce RTX 3070 Ti"
    ));

    assert!(require_start(25 * GIB).is_ok());
    assert!(require_start(25 * GIB - 1).is_err());
    assert!(!budget_ok(80, 100));
    assert!(budget_ok(79, 100));
    assert!(!budget_ok(0, 0));
    assert!(admit_bytes(CAP - 1, 1, 0, GIB).is_ok());
    assert!(admit_bytes(CAP, 1, 0, GIB).is_err());
    assert!(admit_bytes(0, 1, 69, 100).is_err());
    assert!(admit_bytes(1, u64::MAX, 0, GIB).is_err());
    let mut low = false;
    assert!(commit_sample(4 * GIB, &mut low).is_ok());
    assert!(commit_sample(5 * GIB, &mut low).is_ok());
    assert!(commit_sample(2 * GIB, &mut low).is_ok());
    assert!(commit_sample(4 * GIB, &mut low).is_err());
    assert!(commit_sample(2 * GIB - 1, &mut false).is_err());
    assert_eq!(fence_ready(0, Duration::ZERO), Ok(false));
    assert_eq!(fence_ready(1, Duration::ZERO), Ok(true));
    assert!(fence_ready(0, FENCE).is_err());
    assert!(fence_ready(u64::MAX, Duration::ZERO).is_err());
}

/// Exercise the live watchdog in child processes without creating an adapter.
/// An injected start time accelerates each deadline, leaving the wait loop intact.
#[test]
fn watchdog_stops_a_stalled_worker() {
    const FLAG: &str = "M2H_TEST_WATCHDOG";
    if let Ok(kind) = std::env::var(FLAG) {
        let start = Instant::now();
        let watch = Watch::start_at(if kind == "session" {
            start - SESSION
        } else {
            start
        });
        match kind.as_str() {
            "fence" => *watch.in_flight.lock().unwrap() = Some(Instant::now() - FENCE),
            "case" => *watch.case.lock().unwrap() = Instant::now() - CASE,
            "session" => (),
            _ => panic!("unknown watchdog injection"),
        }
        std::thread::sleep(Duration::from_secs(2));
        panic!("watchdog missed injected deadline");
    }
    for (kind, reason) in [
        ("fence", "five-second fence timeout"),
        ("case", "60-second case timeout"),
        ("session", "ten-minute session timeout"),
    ] {
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "emit::host::m2h::watchdog_stops_a_stalled_worker",
                "--exact",
                "--test-threads=1",
                "--nocapture",
            ])
            .env(FLAG, kind)
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&result.stderr).contains(reason));
    }
}
#[test]
fn physical_gates_deny_before_adapter_access() {
    const FLAG: &str = "M2H_TEST_DENIAL";
    if let Ok(reason) = std::env::var(FLAG) {
        assert_eq!(physical_request().err().as_deref(), Some(reason.as_str()));
        return;
    }
    for (authorized, reason) in [
        (false, "physical GPU requires VICTORY_TEST_HARDWARE_GPU=1"),
        (
            true,
            "physical worker requires the exact documented arguments",
        ),
    ] {
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "emit::host::m2h::physical_gates_deny_before_adapter_access",
                "--exact",
                "--test-threads=1",
            ])
            .env(FLAG, reason)
            .env_remove("VICTORY_TEST_HARDWARE_GPU");
        if authorized {
            command.env("VICTORY_TEST_HARDWARE_GPU", "1");
        }
        let result = command.output().unwrap();
        assert!(
            result.status.success()
                && String::from_utf8_lossy(&result.stdout).contains("1 passed;")
        );
    }
}
