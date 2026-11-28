//! Phase 4 (M3D): Original synthetic WARP numerical regression fixtures for
//! cross-queue synchronization and per-subresource texture state tracking.
//!
//! Each GPU-executing fixture runs inside an independent child process guarded
//! by a 30-second watchdog and asserts exact numerical readback values from
//! native WARP execution alongside structural state-tracking invariants.

use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::System::Threading::CreateEventW;
use windows::core::Interface;

use crate::object::This;

const COPY_DEST: u32 = 0x400;
const COPY_SOURCE: u32 = 0x800;
const PIXEL_SHADER_RESOURCE: u32 = 0x80;
const DEPTH_WRITE: u32 = 0x10;
const DEPTH_READ: u32 = 0x20;

fn release_com(ptr: This) {
    if ptr.is_null() {
        return;
    }
    // SAFETY: guest COM object owned by the test.
    unsafe {
        let vtbl = *(ptr as *const *const usize);
        let release: extern "system" fn(This) -> u32 = std::mem::transmute(*vtbl.add(2));
        release(ptr);
    }
}

/// Runs the current test inside a child process with a 30s watchdog and
/// `VICTORY_D3D12_WARP=1`. Returns `true` in the parent (work complete),
/// `false` in the child (execute test body).
fn run_in_warp_child(env_key: &str) -> bool {
    if std::env::var_os(env_key).is_some() {
        return false;
    }
    let name = std::thread::current().name().unwrap().to_owned();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([&name, "--exact", "--nocapture", "--test-threads=1"])
        .env(env_key, "1")
        .env("VICTORY_D3D12_WARP", "1")
        .spawn()
        .expect("spawn M3D WARP child");
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            if status.code() == Some(77) {
                eprintln!("VICTORY_UNAVAILABLE: WARP host device required");
                return true;
            }
            assert!(status.success(), "{name} child exited {status}");
            return true;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("WATCHDOG TIMEOUT (30s) in {name}");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Uploads a solid `u32` pixel value to `subresource` of `guest_tex` using
/// per-subresource `COPY_DEST` tracking on `list`.
fn record_upload_subresource_u32(
    host: &crate::host::Host,
    list: &crate::host::HostList,
    guest_tex: This,
    subresource: u32,
    pixel: u32,
) {
    let copy = crate::resource::host_copy(guest_tex).expect("host copy");
    let desc = unsafe { copy.texture.GetDesc() };
    let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    let mut num_rows = 0u32;
    let mut row_bytes = 0u64;
    let mut total_bytes = 0u64;
    unsafe {
        host.device.GetCopyableFootprints(
            &desc,
            subresource,
            1,
            0,
            Some(&mut footprint),
            Some(&mut num_rows),
            Some(&mut row_bytes),
            Some(&mut total_bytes),
        );
    }
    let (up_buf, up_ptr) = host.upload_buffer(total_bytes.max(256)).expect("upload buffer");
    let pitch = footprint.Footprint.RowPitch as usize;
    let width = footprint.Footprint.Width as usize;
    unsafe {
        for r in 0..num_rows as usize {
            let row = up_ptr.add(r * pitch).cast::<u32>();
            for c in 0..width {
                row.add(c).write(pixel);
            }
        }
    }
    crate::list::ensure_subresource_state(list, guest_tex, subresource, COPY_DEST);
    let dst = D3D12_TEXTURE_COPY_LOCATION {
        pResource: unsafe { std::mem::transmute_copy(&copy.texture) },
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: subresource },
    };
    let src = D3D12_TEXTURE_COPY_LOCATION {
        pResource: unsafe { std::mem::transmute_copy(&up_buf) },
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: footprint },
    };
    unsafe {
        list.list.CopyTextureRegion(&dst, 0, 0, 0, &src, None);
    }
    list.keep(&up_buf);
}

/// Reads back the first `u32` texel of `subresource` of `guest_tex` on WARP.
fn readback_subresource_u32(
    host: &crate::host::Host,
    guest_tex: This,
    subresource: u32,
) -> u32 {
    let copy = crate::resource::host_copy(guest_tex).expect("host copy");
    let desc = unsafe { copy.texture.GetDesc() };
    let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    let mut total_bytes = 0u64;
    unsafe {
        host.device.GetCopyableFootprints(
            &desc,
            subresource,
            1,
            0,
            Some(&mut footprint),
            None,
            None,
            Some(&mut total_bytes),
        );
    }
    let rb = host.read_back_buffer(total_bytes.max(256)).expect("readback buffer");
    let list = host.new_list().expect("readback list");
    crate::list::ensure_subresource_state(&list, guest_tex, subresource, COPY_SOURCE);
    let dst = D3D12_TEXTURE_COPY_LOCATION {
        pResource: unsafe { std::mem::transmute_copy(&rb) },
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: footprint },
    };
    let src = D3D12_TEXTURE_COPY_LOCATION {
        pResource: unsafe { std::mem::transmute_copy(&copy.texture) },
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: subresource },
    };
    unsafe {
        list.list.CopyTextureRegion(&dst, 0, 0, 0, &src, None);
    }
    list.close();
    host.execute(&[&list]);
    unsafe {
        let mut mapped: *mut std::ffi::c_void = std::ptr::null_mut();
        rb.Map(0, None, Some(&mut mapped)).expect("map readback");
        let val = mapped.cast::<u32>().read();
        rb.Unmap(0, None);
        val
    }
}

/// Fixture 1 (Native WARP + Structural): Independent mip levels containing
/// distinguishable values with per-mip state transitions.
#[test]
fn m3d_1_independent_mip_levels_numerical_warp() {
    if run_in_warp_child("M3D_CHILD_1") {
        return;
    }
    let Some(host) = crate::host::host() else {
        std::process::exit(77);
    };
    let tex = crate::resource::test_texture_2d(8, 8, 1, 4, 28, 0); // RGBA8, 4 mips
    let copy = crate::resource::host_copy(tex).expect("host copy");
    assert_eq!(copy.mip_levels, 4);
    assert_eq!(copy.subresources, 4);

    let patterns = [0x1122_3344u32, 0x5566_7788, 0x99AA_BBCC, 0xDDEE_FF01];
    let list = host.new_list().expect("list");
    for (mip, &pat) in patterns.iter().enumerate() {
        record_upload_subresource_u32(host, &list, tex, mip as u32, pat);
    }
    // Transition only mip 1 and mip 3 to PIXEL_SHADER_RESOURCE while keeping mip 0 and mip 2 in COPY_DEST.
    crate::list::ensure_subresource_state(&list, tex, 1, PIXEL_SHADER_RESOURCE);
    crate::list::ensure_subresource_state(&list, tex, 3, PIXEL_SHADER_RESOURCE);
    list.close();
    host.execute(&[&list]);

    // Structural assertion: per-subresource states diverged accurately.
    {
        let st = copy.subresource_states.lock().unwrap();
        assert_eq!(st.get(0), COPY_DEST);
        assert_eq!(st.get(1), PIXEL_SHADER_RESOURCE);
        assert_eq!(st.get(2), COPY_DEST);
        assert_eq!(st.get(3), PIXEL_SHADER_RESOURCE);
    }

    // Native WARP numerical readback of all 4 independent mips.
    for (mip, &want) in patterns.iter().enumerate() {
        let got = readback_subresource_u32(host, tex, mip as u32);
        assert_eq!(got, want, "mip {mip} readback mismatch");
    }
    release_com(tex);
}

/// Fixture 2 (Native WARP + Structural): Independent texture array slices.
#[test]
fn m3d_2_independent_array_slices_numerical_warp() {
    if run_in_warp_child("M3D_CHILD_2") {
        return;
    }
    let Some(host) = crate::host::host() else {
        std::process::exit(77);
    };
    let tex = crate::resource::test_texture_2d(4, 4, 4, 2, 28, 0); // RGBA8, 4 slices x 2 mips = 8 subresources
    let copy = crate::resource::host_copy(tex).expect("host copy");
    assert_eq!(copy.array_size, 4);
    assert_eq!(copy.mip_levels, 2);
    assert_eq!(copy.subresources, 8);

    let list = host.new_list().expect("list");
    for slice in 0..4u32 {
        for mip in 0..2u32 {
            let sub = mip + slice * 2;
            let pat = 0xA000_0000 | (slice << 8) | mip;
            record_upload_subresource_u32(host, &list, tex, sub, pat);
        }
    }
    // Transition only slice 2 (subresources 4 and 5) to PIXEL_SHADER_RESOURCE.
    crate::list::ensure_subresource_state(&list, tex, 4, PIXEL_SHADER_RESOURCE);
    crate::list::ensure_subresource_state(&list, tex, 5, PIXEL_SHADER_RESOURCE);
    list.close();
    host.execute(&[&list]);

    {
        let st = copy.subresource_states.lock().unwrap();
        assert_eq!(st.get(0), COPY_DEST);
        assert_eq!(st.get(4), PIXEL_SHADER_RESOURCE);
        assert_eq!(st.get(5), PIXEL_SHADER_RESOURCE);
        assert_eq!(st.get(7), COPY_DEST);
    }

    for slice in 0..4u32 {
        for mip in 0..2u32 {
            let sub = mip + slice * 2;
            let want = 0xA000_0000 | (slice << 8) | mip;
            let got = readback_subresource_u32(host, tex, sub);
            assert_eq!(got, want, "slice {slice} mip {mip} (sub {sub}) mismatch");
        }
    }
    release_com(tex);
}

/// Fixture 3 (Native WARP): Copy-to-direct queue dependency with GPU Signal/Wait.
#[test]
fn m3d_3_copy_to_direct_queue_dependency_numerical_warp() {
    if run_in_warp_child("M3D_CHILD_3") {
        return;
    }
    let Some(host) = crate::host::host() else {
        std::process::exit(77);
    };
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
    let copy_fence: ID3D12Fence = unsafe {
        host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("copy fence")
    };

    let (up, up_ptr) = host.upload_buffer(256).expect("upload");
    unsafe { up_ptr.cast::<u32>().write(0xCAFE_BEEF) };
    let mid: ID3D12Resource = unsafe {
        let mut r = None;
        host.device
            .CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                D3D12_HEAP_FLAG_NONE,
                &D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                    Width: 256,
                    Height: 1,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                    ..Default::default()
                },
                D3D12_RESOURCE_STATE_COMMON,
                None,
                &mut r,
            )
            .expect("mid");
        r.unwrap()
    };
    let rb = host.read_back_buffer(256).expect("rb");

    // COPY queue writes `mid` and signals `copy_fence = 1`.
    unsafe {
        copy_list.CopyBufferRegion(&mid, 0, &up, 0, 4);
        copy_list.Close().unwrap();
        copy_queue.ExecuteCommandLists(&[Some(copy_list.cast().unwrap())]);
        copy_queue.Signal(&copy_fence, 1).unwrap();
        // DIRECT queue waits on GPU for `copy_fence = 1` (no CPU wait!).
        host.queue().Wait(&copy_fence, 1).unwrap();
    }

    let dlist = host.new_list().expect("dlist");
    unsafe {
        dlist.list.CopyBufferRegion(&rb, 0, &mid, 0, 4);
    }
    dlist.close();
    host.execute(&[&dlist]);

    let got = unsafe {
        let mut p: *mut std::ffi::c_void = std::ptr::null_mut();
        rb.Map(0, None, Some(&mut p)).unwrap();
        let v = p.cast::<u32>().read();
        rb.Unmap(0, None);
        v
    };
    assert_eq!(got, 0xCAFE_BEEF, "COPY->DIRECT GPU Wait readback mismatch");
}

/// Fixture 4 (Native WARP): Direct-to-copy queue dependency with GPU Signal/Wait.
#[test]
fn m3d_4_direct_to_copy_queue_dependency_numerical_warp() {
    if run_in_warp_child("M3D_CHILD_4") {
        return;
    }
    let Some(host) = crate::host::host() else {
        std::process::exit(77);
    };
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
    let direct_fence: ID3D12Fence = unsafe {
        host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("direct fence")
    };
    let copy_fence: ID3D12Fence = unsafe {
        host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("copy fence")
    };

    let (up, up_ptr) = host.upload_buffer(256).expect("upload");
    unsafe { up_ptr.cast::<u32>().write(0xDEAD_C0DE) };
    let mid: ID3D12Resource = unsafe {
        let mut r = None;
        host.device
            .CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                D3D12_HEAP_FLAG_NONE,
                &D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                    Width: 256,
                    Height: 1,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                    ..Default::default()
                },
                D3D12_RESOURCE_STATE_COMMON,
                None,
                &mut r,
            )
            .expect("mid");
        r.unwrap()
    };
    let rb = host.read_back_buffer(256).expect("rb");

    // DIRECT queue writes `mid` and signals `direct_fence = 1`.
    let dlist = host.new_list().expect("dlist");
    unsafe {
        dlist.list.CopyBufferRegion(&mid, 0, &up, 0, 4);
    }
    dlist.close();
    host.execute(&[&dlist]);
    unsafe {
        host.queue().Signal(&direct_fence, 1).unwrap();
        // COPY queue waits on GPU for `direct_fence = 1`, copies `mid -> rb`, signals `copy_fence = 1`.
        copy_queue.Wait(&direct_fence, 1).unwrap();
        copy_list.CopyBufferRegion(&rb, 0, &mid, 0, 4);
        copy_list.Close().unwrap();
        copy_queue.ExecuteCommandLists(&[Some(copy_list.cast().unwrap())]);
        copy_queue.Signal(&copy_fence, 1).unwrap();
        copy_fence
            .SetEventOnCompletion(1, windows::Win32::Foundation::HANDLE::default())
            .unwrap();
        assert_eq!(copy_fence.GetCompletedValue(), 1);
    }

    let got = unsafe {
        let mut p: *mut std::ffi::c_void = std::ptr::null_mut();
        rb.Map(0, None, Some(&mut p)).unwrap();
        let v = p.cast::<u32>().read();
        rb.Unmap(0, None);
        v
    };
    assert_eq!(got, 0xDEAD_C0DE, "DIRECT->COPY GPU Wait readback mismatch");
}

/// Fixture 5 (Native WARP + Structural, P6-C2): Copying between distinct
/// subresources of one texture (slice 0 -> slice 1) with independent states.
#[test]
fn m3d_5_same_texture_distinct_subresource_copy_numerical_warp() {
    if run_in_warp_child("M3D_CHILD_5") {
        return;
    }
    let Some(host) = crate::host::host() else {
        std::process::exit(77);
    };
    let tex = crate::resource::test_texture_2d(4, 4, 2, 1, 28, 0); // RGBA8, 2 slices
    let copy = crate::resource::host_copy(tex).expect("host copy");

    // Seed slice 0 = 0xA1B2_C3D4, slice 1 = 0x0102_0304.
    let init = host.new_list().expect("init");
    record_upload_subresource_u32(host, &init, tex, 0, 0xA1B2_C3D4);
    record_upload_subresource_u32(host, &init, tex, 1, 0x0102_0304);
    init.close();
    host.execute(&[&init]);

    // Copy subresource 0 -> subresource 1 of the SAME texture using per-subresource states.
    let copy_list = host.new_list().expect("copy");
    crate::list::ensure_subresource_state(&copy_list, tex, 0, COPY_SOURCE);
    crate::list::ensure_subresource_state(&copy_list, tex, 1, COPY_DEST);
    let dst = D3D12_TEXTURE_COPY_LOCATION {
        pResource: unsafe { std::mem::transmute_copy(&copy.texture) },
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 1 },
    };
    let src = D3D12_TEXTURE_COPY_LOCATION {
        pResource: unsafe { std::mem::transmute_copy(&copy.texture) },
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
    };
    unsafe {
        copy_list.list.CopyTextureRegion(&dst, 0, 0, 0, &src, None);
    }
    copy_list.close();
    host.execute(&[&copy_list]);

    // Structural assertion: slice 0 stayed COPY_SOURCE while slice 1 became COPY_DEST (no clobber!).
    {
        let st = copy.subresource_states.lock().unwrap();
        assert_eq!(st.get(0), COPY_SOURCE);
        assert_eq!(st.get(1), COPY_DEST);
    }

    // Native WARP numerical readback of both slices.
    assert_eq!(readback_subresource_u32(host, tex, 0), 0xA1B2_C3D4);
    assert_eq!(readback_subresource_u32(host, tex, 1), 0xA1B2_C3D4);
    release_com(tex);
}

/// Fixture 6 (Native WARP + Structural): Partial subresource update preserves
/// untouched subresources' data AND tracked states.
#[test]
fn m3d_6_partial_update_preserves_untouched_subresources_numerical_warp() {
    if run_in_warp_child("M3D_CHILD_6") {
        return;
    }
    let Some(host) = crate::host::host() else {
        std::process::exit(77);
    };
    let tex = crate::resource::test_texture_2d(8, 8, 1, 4, 28, 0);
    let copy = crate::resource::host_copy(tex).expect("host copy");

    // Initialize all 4 mips and move whole texture to PIXEL_SHADER_RESOURCE.
    let init = host.new_list().expect("init");
    let orig = [0x1010_1010u32, 0x2020_2020, 0x3030_3030, 0x4040_4040];
    for (m, &p) in orig.iter().enumerate() {
        record_upload_subresource_u32(host, &init, tex, m as u32, p);
    }
    crate::list::ensure_state(&init, tex, PIXEL_SHADER_RESOURCE);
    init.close();
    host.execute(&[&init]);
    assert_eq!(
        *copy.subresource_states.lock().unwrap(),
        crate::resource::SubresourceStates::Uniform(PIXEL_SHADER_RESOURCE)
    );

    // Partial update: touch ONLY mip 2!
    let partial = host.new_list().expect("partial");
    record_upload_subresource_u32(host, &partial, tex, 2, 0xF0F0_F0F0);
    partial.close();
    host.execute(&[&partial]);

    // Structural assertion: mips 0, 1, 3 remained PIXEL_SHADER_RESOURCE; only mip 2 is COPY_DEST.
    {
        let st = copy.subresource_states.lock().unwrap();
        assert_eq!(st.get(0), PIXEL_SHADER_RESOURCE);
        assert_eq!(st.get(1), PIXEL_SHADER_RESOURCE);
        assert_eq!(st.get(2), COPY_DEST);
        assert_eq!(st.get(3), PIXEL_SHADER_RESOURCE);
    }

    // Native WARP numerical readback: mips 0, 1, 3 preserved; mip 2 updated.
    assert_eq!(readback_subresource_u32(host, tex, 0), 0x1010_1010);
    assert_eq!(readback_subresource_u32(host, tex, 1), 0x2020_2020);
    assert_eq!(readback_subresource_u32(host, tex, 2), 0xF0F0_F0F0);
    assert_eq!(readback_subresource_u32(host, tex, 3), 0x4040_4040);
    release_com(tex);
}

/// Fixture 7 (Structural + Native WARP, P6-C3): Depth and stencil plane handling
/// including 1-plane typeless depth (`R32_TYPELESS`, `R16_TYPELESS`) and 2-plane
/// `D24_UNORM_S8_UINT` independent plane transitions + WARP depth/stencil clear readback.
#[test]
fn m3d_7_depth_and_stencil_plane_handling_numerical_warp() {
    if run_in_warp_child("M3D_CHILD_7") {
        return;
    }
    let Some(host) = crate::host::host() else {
        std::process::exit(77);
    };

    // Structural verification of `depth_plane_states` for 1-plane typeless & 2-plane formats.
    for fmt in [39u32, 53, 40, 55] {
        // R32_TYPELESS, R16_TYPELESS, D32_FLOAT, D16_UNORM
        let tex = crate::resource::test_texture_2d(4, 4, 1, 1, fmt, 2); // ALLOW_DEPTH_STENCIL
        let copy = crate::resource::host_copy(tex).expect("1-plane depth");
        assert_eq!(copy.planes, 1, "format {fmt} must have 1 plane");
        let ro_dsv = D3D12_DEPTH_STENCIL_VIEW_DESC {
            Format: DXGI_FORMAT(0), // UNKNOWN -> inherit typeless/typed resource format
            ViewDimension: D3D12_DSV_DIMENSION_TEXTURE2D,
            Flags: D3D12_DSV_FLAG_READ_ONLY_DEPTH,
            ..Default::default()
        };
        assert_eq!(
            crate::draw::depth_plane_states(&copy.texture, Some(&ro_dsv)),
            (DEPTH_READ, None),
            "1-plane format {fmt} with READ_ONLY_DEPTH must resolve to DEPTH_READ"
        );
        release_com(tex);
    }

    // 2-plane D24_UNORM_S8_UINT (R24G8_TYPELESS = 44): split READ_ONLY_DEPTH + writable stencil.
    let ds_tex = crate::resource::test_texture_2d(4, 4, 1, 1, 44, 2); // R24G8_TYPELESS, ALLOW_DEPTH_STENCIL
    let ds_copy = crate::resource::host_copy(ds_tex).expect("2-plane depth-stencil");
    assert_eq!(ds_copy.planes, 2);
    assert_eq!(ds_copy.subresources, 2);

    let split_dsv = D3D12_DEPTH_STENCIL_VIEW_DESC {
        Format: DXGI_FORMAT_D24_UNORM_S8_UINT,
        ViewDimension: D3D12_DSV_DIMENSION_TEXTURE2D,
        Flags: D3D12_DSV_FLAG_READ_ONLY_DEPTH,
        ..Default::default()
    };
    assert_eq!(
        crate::draw::depth_plane_states(&ds_copy.texture, Some(&split_dsv)),
        (DEPTH_READ, Some(DEPTH_WRITE)),
        "2-plane D24S8 with READ_ONLY_DEPTH must separate depth=DEPTH_READ, stencil=DEPTH_WRITE"
    );

    // Native WARP execution: clear depth=0.25 and stencil=0x5A, split plane 0 & plane 1 states,
    // then read back plane 0 (depth) and plane 1 (stencil) numerically!
    let dsv_heap: ID3D12DescriptorHeap = unsafe {
        host.device
            .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_DSV,
                NumDescriptors: 1,
                ..Default::default()
            })
            .expect("dsv heap")
    };
    let dsv_cpu = unsafe { dsv_heap.GetCPUDescriptorHandleForHeapStart() };
    let clear_dsv = D3D12_DEPTH_STENCIL_VIEW_DESC {
        Format: DXGI_FORMAT_D24_UNORM_S8_UINT,
        ViewDimension: D3D12_DSV_DIMENSION_TEXTURE2D,
        Flags: D3D12_DSV_FLAG_NONE,
        ..Default::default()
    };
    unsafe {
        host.device.CreateDepthStencilView(&ds_copy.texture, Some(&clear_dsv), dsv_cpu);
    }

    let list = host.new_list().expect("ds clear");
    crate::list::ensure_state(&list, ds_tex, DEPTH_WRITE);
    unsafe {
        list.list.ClearDepthStencilView(
            dsv_cpu,
            D3D12_CLEAR_FLAG_DEPTH | D3D12_CLEAR_FLAG_STENCIL,
            0.25,
            0x5A,
            None,
        );
    }
    // Split plane 0 -> DEPTH_READ | PIXEL_SHADER_RESOURCE, keep plane 1 -> DEPTH_WRITE.
    crate::list::ensure_subresource_state(&list, ds_tex, 0, DEPTH_READ | PIXEL_SHADER_RESOURCE);
    crate::list::ensure_subresource_state(&list, ds_tex, 1, DEPTH_WRITE);
    list.close();
    host.execute(&[&list]);

    {
        let st = ds_copy.subresource_states.lock().unwrap();
        assert_eq!(st.get(0), DEPTH_READ | PIXEL_SHADER_RESOURCE);
        assert_eq!(st.get(1), DEPTH_WRITE);
    }

    // Read back plane 0 (depth: 24-bit unorm of 0.25 ~= 0x400000) and plane 1 (stencil = 0x5A).
    let depth_word = readback_subresource_u32(host, ds_tex, 0) & 0x00FF_FFFF;
    let expected_depth = (0.25f64 * ((1u32 << 24) - 1) as f64).round() as u32;
    assert!(
        depth_word.abs_diff(expected_depth) <= 2,
        "plane 0 depth readback mismatch: got={depth_word:#x}, expected~={expected_depth:#x}"
    );
    let stencil_byte = (readback_subresource_u32(host, ds_tex, 1) & 0xFF) as u8;
    assert_eq!(stencil_byte, 0x5A, "plane 1 stencil readback mismatch");
    release_com(ds_tex);
}

/// Fixture 8 (Native WARP): Repeated command-list execution with per-subresource
/// state transitions re-applied cleanly by prelude across executions.
#[test]
fn m3d_8_repeated_command_list_execution_numerical_warp() {
    if run_in_warp_child("M3D_CHILD_8") {
        return;
    }
    let Some(host) = crate::host::host() else {
        std::process::exit(77);
    };
    let tex = crate::resource::test_texture_2d(4, 4, 1, 2, 28, 0);
    let copy = crate::resource::host_copy(tex).expect("host copy");
    let desc = unsafe { copy.texture.GetDesc() };
    let mut fp = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    let mut total_bytes = 0u64;
    unsafe {
        host.device.GetCopyableFootprints(&desc, 0, 1, 0, Some(&mut fp), None, None, Some(&mut total_bytes));
    }
    let (up, up_ptr) = host.upload_buffer(total_bytes.max(256)).expect("up");
    let rb = host.read_back_buffer(total_bytes.max(256)).expect("rb");

    // Record ONE closed list that transitions subresource 0: COPY_DEST -> COPY_SOURCE.
    let list = host.new_list().expect("reusable list");
    crate::list::ensure_subresource_state(&list, tex, 0, COPY_DEST);
    let tex_loc = D3D12_TEXTURE_COPY_LOCATION {
        pResource: unsafe { std::mem::transmute_copy(&copy.texture) },
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
    };
    let up_loc = D3D12_TEXTURE_COPY_LOCATION {
        pResource: unsafe { std::mem::transmute_copy(&up) },
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: fp },
    };
    let rb_loc = D3D12_TEXTURE_COPY_LOCATION {
        pResource: unsafe { std::mem::transmute_copy(&rb) },
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: fp },
    };
    unsafe {
        list.list.CopyTextureRegion(&tex_loc, 0, 0, 0, &up_loc, None);
    }
    crate::list::ensure_subresource_state(&list, tex, 0, COPY_SOURCE);
    unsafe {
        list.list.CopyTextureRegion(&rb_loc, 0, 0, 0, &tex_loc, None);
    }
    list.close();

    // Execute the SAME closed list twice with distinct payloads!
    for payload in [0x1111_2222u32, 0x3333_4444u32] {
        unsafe { up_ptr.cast::<u32>().write(payload) };
        host.execute(&[&list]);
        let got = unsafe {
            let mut p: *mut std::ffi::c_void = std::ptr::null_mut();
            rb.Map(0, None, Some(&mut p)).unwrap();
            let v = p.cast::<u32>().read();
            rb.Unmap(0, None);
            v
        };
        assert_eq!(got, payload, "repeated closed-list execution readback mismatch");
    }
    release_com(tex);
}

/// Fixture 9 (Native WARP + Structural): Delayed resource retirement keeps
/// host texture alive across guest Release() until command list completes & resets.
#[test]
fn m3d_9_delayed_resource_retirement_numerical_warp() {
    if run_in_warp_child("M3D_CHILD_9") {
        return;
    }
    let Some(host) = crate::host::host() else {
        std::process::exit(77);
    };
    let tex = crate::resource::test_texture_2d(4, 4, 1, 2, 28, 0);
    let copy = crate::resource::host_copy(tex).expect("host copy");
    let weak_copy = std::sync::Arc::downgrade(&copy);
    let desc = unsafe { copy.texture.GetDesc() };
    let mut fp = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    let mut total_bytes = 0u64;
    unsafe {
        host.device.GetCopyableFootprints(&desc, 1, 1, 0, Some(&mut fp), None, None, Some(&mut total_bytes));
    }
    let rb = host.read_back_buffer(total_bytes.max(256)).expect("rb");

    let list = host.new_list().expect("list");
    record_upload_subresource_u32(host, &list, tex, 1, 0x5A5A_A5A5);
    crate::list::ensure_subresource_state(&list, tex, 1, COPY_SOURCE);
    let dst = D3D12_TEXTURE_COPY_LOCATION {
        pResource: unsafe { std::mem::transmute_copy(&rb) },
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: fp },
    };
    let src = D3D12_TEXTURE_COPY_LOCATION {
        pResource: unsafe { std::mem::transmute_copy(&copy.texture) },
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 1 },
    };
    unsafe {
        list.list.CopyTextureRegion(&dst, 0, 0, 0, &src, None);
    }
    list.close();

    // Release our local Arc and the guest COM texture BEFORE submitting `list`!
    drop(copy);
    release_com(tex);
    assert!(
        weak_copy.strong_count() >= 1,
        "HostList state tracking must retain HostTexture after guest Release()"
    );

    // Execute on WARP and verify numerical readback succeeds.
    host.execute(&[&list]);
    let got = unsafe {
        let mut p: *mut std::ffi::c_void = std::ptr::null_mut();
        rb.Map(0, None, Some(&mut p)).unwrap();
        let v = p.cast::<u32>().read();
        rb.Unmap(0, None);
        v
    };
    assert_eq!(got, 0x5A5A_A5A5);

    // Resetting the list drops its state retention.
    list.reset();
    assert_eq!(
        weak_copy.strong_count(),
        0,
        "HostTexture must be released once HostList resets after completion"
    );
}

/// Fixture 10 (Native WARP Fence Contract): Unconfirmed fence completion must
/// be rejected by `Host::confirmed_wait` and never treated as completed.
#[test]
fn m3d_10_unconfirmed_fence_completion_rejected_warp() {
    if run_in_warp_child("M3D_CHILD_10") {
        return;
    }
    let Some(host) = crate::host::host() else {
        std::process::exit(77);
    };
    // Create a real WARP fence initialized to 0 and a pre-signaled manual-reset event.
    // Waiting for target value 1 with an already-signaled event simulates an event wake
    // without actual GPU fence confirmation; `confirmed_wait` MUST reject it!
    unsafe {
        let fence: ID3D12Fence = host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("fence");
        let event = CreateEventW(None, true, true, None).expect("event");
        let ok = crate::host::Host::confirmed_wait(&fence, 1, event, "m3d synthetic unconfirmed fence");
        assert!(
            !ok,
            "confirmed_wait must return false when GetCompletedValue() (0) < target (1)"
        );
        // Once the fence actually reaches 1, confirmed_wait must succeed.
        fence.Signal(1).unwrap();
        let ok_after = crate::host::Host::confirmed_wait(&fence, 1, event, "m3d synthetic confirmed fence");
        assert!(ok_after, "confirmed_wait must return true once fence reaches target 1");
        let _ = windows::Win32::Foundation::CloseHandle(event);
    }
}
