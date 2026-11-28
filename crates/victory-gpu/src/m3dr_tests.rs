//! Scarlett M3D-R — independent regression tests for the remediated queue
//! synchronization and per-subresource texture state paths.
//!
//! Each test names what it exercises:
//! - *production path*: the production function or caller itself runs on WARP
//!   and its effect is read back numerically or from its recorded state;
//! - *structural*: the state tracker or the barriers it emits are checked;
//! - *native*: only D3D12 itself is exercised (none here).
//!
//! WARP does not validate resource states, so a wrong `StateBefore` is invisible
//! to readback; such defects are covered by structural assertions on the
//! transitions the production code emitted.

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

use crate::object::This;

const COPY_DEST: u32 = 0x400;
const COPY_SOURCE: u32 = 0x800;
const PIXEL_SHADER_RESOURCE: u32 = 0x80;
const ALL: u32 = D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES;

pub(crate) fn release_com(ptr: This) {
    if ptr.is_null() {
        return;
    }
    // SAFETY: a guest COM object the test owns.
    unsafe {
        let vtbl = *(ptr as *const *const usize);
        let release: extern "system" fn(This) -> u32 = std::mem::transmute(*vtbl.add(2));
        release(ptr);
    }
}

fn footprint(
    host: &crate::host::Host,
    texture: &ID3D12Resource,
    sub: u32,
) -> (D3D12_PLACED_SUBRESOURCE_FOOTPRINT, u32, u64) {
    // SAFETY: a live texture; plain queries.
    unsafe {
        let desc = texture.GetDesc();
        let mut fp = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
        let (mut rows, mut total) = (0u32, 0u64);
        host.device.GetCopyableFootprints(
            &desc,
            sub,
            1,
            0,
            Some(&mut fp),
            Some(&mut rows),
            None,
            Some(&mut total),
        );
        (fp, rows, total)
    }
}

/// Records a fill of `sub` of `guest` with `pixel` through the production
/// state tracker (`ensure_subresource_state` to COPY_DEST).
fn fill(host: &crate::host::Host, list: &crate::host::HostList, guest: This, sub: u32, pixel: u32) {
    let copy = crate::resource::host_copy(guest).unwrap();
    let (fp, rows, total) = footprint(host, &copy.texture, sub);
    let (up, at) = host.upload_buffer(total.max(256)).unwrap();
    // SAFETY: the upload buffer's mapping spans the footprint.
    unsafe {
        for r in 0..rows as usize {
            let row = at.add(r * fp.Footprint.RowPitch as usize).cast::<u32>();
            for c in 0..fp.Footprint.Width as usize {
                row.add(c).write(pixel);
            }
        }
    }
    crate::list::ensure_subresource_state(list, guest, sub, COPY_DEST);
    let dst = D3D12_TEXTURE_COPY_LOCATION {
        // SAFETY: a borrowed pointer the location never releases.
        pResource: unsafe { std::mem::transmute_copy(&copy.texture) },
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: sub,
        },
    };
    let src = D3D12_TEXTURE_COPY_LOCATION {
        // SAFETY: as above.
        pResource: unsafe { std::mem::transmute_copy(&up) },
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: fp,
        },
    };
    // SAFETY: an open list and live resources.
    unsafe { list.list.CopyTextureRegion(&dst, 0, 0, 0, &src, None) };
    list.keep(&up);
}

/// The first texel of `sub` of `guest`, read back on WARP through a list of
/// its own (which moves only that subresource, from its tracked state).
fn read(host: &crate::host::Host, guest: This, sub: u32) -> u32 {
    let copy = crate::resource::host_copy(guest).unwrap();
    let (fp, _, total) = footprint(host, &copy.texture, sub);
    let back = host.read_back_buffer(total.max(256)).unwrap();
    let list = host.new_list().unwrap();
    crate::list::ensure_subresource_state(&list, guest, sub, COPY_SOURCE);
    let dst = D3D12_TEXTURE_COPY_LOCATION {
        // SAFETY: a borrowed pointer the location never releases.
        pResource: unsafe { std::mem::transmute_copy(&back) },
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: fp,
        },
    };
    let src = D3D12_TEXTURE_COPY_LOCATION {
        // SAFETY: as above.
        pResource: unsafe { std::mem::transmute_copy(&copy.texture) },
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: sub,
        },
    };
    // SAFETY: an open list and live resources.
    unsafe { list.list.CopyTextureRegion(&dst, 0, 0, 0, &src, None) };
    list.close();
    host.execute(&[&list]);
    // SAFETY: the copy has run (`execute` waits); the buffer holds a texel.
    unsafe {
        let mut mapped = std::ptr::null_mut();
        back.Map(0, None, Some(&mut mapped)).unwrap();
        let v = mapped.cast::<u32>().read();
        back.Unmap(0, None);
        v
    }
}

/// P1 (production path, numerical): `texture::alias`, the production caller
/// of the removed `HostList::transition` wrapper (`texture.rs:309`), reads a
/// source texture left in mixed states. Before, both per-subresource moves to
/// COPY_SOURCE were dropped and the read counted as "unchanged since the last
/// copy", so the copy was skipped and the placed view kept the old texels of
/// level 1.
#[test]
fn p1_alias_copies_a_source_left_in_mixed_states() {
    let Some(host) = crate::host::host() else {
        eprintln!("VICTORY_UNAVAILABLE: WARP host device required");
        return;
    };
    let source = crate::resource::test_texture_2d(8, 8, 1, 2, 28, 0);
    let placed = crate::resource::test_texture_2d(8, 8, 1, 2, 28, 0);
    let list = host.new_list().unwrap();
    fill(host, &list, source, 0, 0xA0A0_0000);
    fill(host, &list, source, 1, 0xA1A1_0001);
    assert!(
        crate::texture::alias(&list, placed, source),
        "first alias copy"
    );
    // The list writes level 1 again and samples level 0: mixed states.
    fill(host, &list, source, 1, 0xB1B1_0001);
    let moved = crate::list::ensure_subresource_state(&list, source, 0, PIXEL_SHADER_RESOURCE);
    assert_eq!(moved, vec![(0, COPY_SOURCE)]);
    assert!(
        crate::texture::alias(&list, placed, source),
        "second alias copy"
    );
    list.close();
    host.execute(&[&list]);
    assert_eq!(
        read(host, placed, 0),
        0xA0A0_0000,
        "level 0 through the alias"
    );
    assert_eq!(
        read(host, placed, 1),
        0xB1B1_0001,
        "level 1 through the alias (stale before M3D-R)"
    );
    release_com(placed);
    release_com(source);
}

/// P1 (production path, structural + numerical): a whole-texture move of a
/// texture in mixed states (`ensure_state`, used by the render-target clear,
/// the alias copy, depth and every whole-resource caller) records one
/// transition per subresource that differs and none for those already there;
/// after execution the tracker is uniform again and every level holds its
/// texels.
#[test]
fn p1_whole_move_of_a_mixed_texture_records_every_subresource() {
    let Some(host) = crate::host::host() else {
        eprintln!("VICTORY_UNAVAILABLE: WARP host device required");
        return;
    };
    let tex = crate::resource::test_texture_2d(8, 8, 1, 3, 28, 0);
    let copy = crate::resource::host_copy(tex).unwrap();
    let list = host.new_list().unwrap();
    for (sub, v) in [(0u32, 0x0101_0101u32), (1, 0x0202_0202), (2, 0x0303_0303)] {
        fill(host, &list, tex, sub, v);
    }
    assert_eq!(
        crate::list::ensure_subresource_state(&list, tex, 1, PIXEL_SHADER_RESOURCE),
        vec![(1, COPY_DEST)]
    );
    assert_eq!(
        crate::list::ensure_subresource_state(&list, tex, 2, COPY_SOURCE),
        vec![(2, COPY_DEST)]
    );
    // Back to whole-resource use: both differing levels move, level 0 does not.
    assert_eq!(
        crate::list::ensure_state(&list, tex, COPY_DEST),
        vec![(1, PIXEL_SHADER_RESOURCE), (2, COPY_SOURCE)]
    );
    // Uniform again: one whole-resource transition.
    assert_eq!(
        crate::list::ensure_state(&list, tex, COPY_SOURCE),
        vec![(ALL, COPY_DEST)]
    );
    list.close();
    host.execute(&[&list]);
    assert_eq!(
        copy.subresource_states.lock().unwrap().uniform(),
        Some(COPY_SOURCE)
    );
    for (sub, v) in [(0u32, 0x0101_0101u32), (1, 0x0202_0202), (2, 0x0303_0303)] {
        assert_eq!(read(host, tex, sub), v, "level {sub}");
    }
    release_com(tex);
}

/// P1 (structural): a transition naming a subresource the texture does not
/// have is left out and counted, not taken as ALL_SUBRESOURCES; the tracker
/// keeps no entry for it. (The guest barrier path, `list::host_barriers`,
/// goes through the same `transition_subresource`.)
#[test]
fn p1_an_invalid_subresource_index_is_rejected() {
    let Some(host) = crate::host::host() else {
        eprintln!("VICTORY_UNAVAILABLE: WARP host device required");
        return;
    };
    let tex = crate::resource::test_texture_2d(8, 8, 2, 2, 28, 0); // 4 subresources
    let list = host.new_list().unwrap();
    let before = crate::host::INVALID_SUBRESOURCE.load(std::sync::atomic::Ordering::Relaxed);
    assert!(list.transition_subresource(tex, 4, COPY_SOURCE).is_none());
    assert!(
        list.transition_subresource(tex, 0x7fff_ffff, COPY_SOURCE)
            .is_none()
    );
    assert_eq!(
        crate::host::INVALID_SUBRESOURCE.load(std::sync::atomic::Ordering::Relaxed) - before,
        2
    );
    // Nothing was tracked: the first real use is still the list's first.
    assert_eq!(crate::list::ensure_state(&list, tex, COPY_DEST), vec![]);
    assert_eq!(
        crate::list::ensure_subresource_state(&list, tex, 3, COPY_SOURCE),
        vec![(3, COPY_DEST)]
    );
    list.close();
    host.execute(&[&list]);
    release_com(tex);
}

/// P2 (structural): the moves a twin copy makes name the whole texture while
/// it is uniform and each subresource with its own state once they differ.
#[test]
fn p2_twin_copy_moves_follow_the_subresource_states() {
    use crate::resource::SubresourceStates;
    assert_eq!(
        crate::host::twin_copy_moves(&SubresourceStates::Uniform(0x10), 2),
        vec![(ALL, 0x10)]
    );
    assert_eq!(
        crate::host::twin_copy_moves(&SubresourceStates::PerSubresource(vec![0x10, 0x20]), 2),
        vec![(0, 0x10), (1, 0x20)]
    );
    assert_eq!(
        SubresourceStates::PerSubresource(vec![0x20, 0x20]).uniform(),
        Some(0x20)
    );
    assert_eq!(
        SubresourceStates::PerSubresource(vec![0x20, 0x10]).uniform(),
        None
    );
}

struct CopyFixture {
    copy_queue: ID3D12CommandQueue,
    gate: ID3D12Fence,
    relay: ID3D12Fence,
    direct: ID3D12Fence,
    target: ID3D12Resource,
    back: ID3D12Resource,
}

impl CopyFixture {
    fn new(host: &crate::host::Host) -> CopyFixture {
        // SAFETY: plain object creation.
        unsafe {
            let copy_queue: ID3D12CommandQueue = host
                .device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                    Type: D3D12_COMMAND_LIST_TYPE_COPY,
                    ..Default::default()
                })
                .unwrap();
            let fence =
                || -> ID3D12Fence { host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap() };
            CopyFixture {
                copy_queue,
                gate: fence(),
                relay: fence(),
                direct: fence(),
                target: host.uav_buffer(256).unwrap(),
                back: host.read_back_buffer(256).unwrap(),
            }
        }
    }

    /// `target`'s first word becomes `value`, by a direct-queue copy that has
    /// run when this returns.
    fn set(&self, host: &crate::host::Host, value: u32) {
        let list = self.write_list(host, value);
        list.close();
        host.execute(&[&list]);
    }

    fn write_list(&self, host: &crate::host::Host, value: u32) -> crate::host::HostList {
        let (up, at) = host.upload_buffer(256).unwrap();
        // SAFETY: the upload buffer's mapping.
        unsafe { at.cast::<u32>().write(value) };
        let list = host.new_list().unwrap();
        // SAFETY: an open list, live buffers (in the common state between uses).
        unsafe { list.list.CopyBufferRegion(&self.target, 0, &up, 0, 4) };
        list.keep(&up);
        list
    }

    /// A copy-queue list reading `target` into `back`.
    fn fetch_list(
        &self,
        host: &crate::host::Host,
    ) -> (ID3D12CommandAllocator, ID3D12GraphicsCommandList) {
        // SAFETY: plain object creation and recording.
        unsafe {
            let allocator: ID3D12CommandAllocator = host
                .device
                .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_COPY)
                .unwrap();
            let list: ID3D12GraphicsCommandList = host
                .device
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_COPY, &allocator, None)
                .unwrap();
            list.CopyBufferRegion(&self.back, 0, &self.target, 0, 4);
            list.Close().unwrap();
            (allocator, list)
        }
    }

    fn fetched(&self) -> u32 {
        // SAFETY: the copy has run; a readback buffer of ours.
        unsafe {
            let mut mapped = std::ptr::null_mut();
            self.back.Map(0, None, Some(&mut mapped)).unwrap();
            let v = mapped.cast::<u32>().read();
            self.back.Unmap(0, None);
            v
        }
    }
}

fn wait(fence: &ID3D12Fence, value: u64, what: &str) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    // SAFETY: a live fence of ours.
    while unsafe { fence.GetCompletedValue() } < value {
        assert!(
            std::time::Instant::now() < deadline,
            "{what} never completed"
        );
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// P3 (production path, numerical): a relay fetch published with
/// `relay_fetch_on_copy_queue` holds back a direct-queue writer that checks
/// with `order_behind_relay_fetch` under the queue order, so the fetch reads
/// the bytes from before the write. The fetch is held on the copy queue by a
/// gate, so the order is deterministic. A control without the check shows the
/// hazard: the direct write lands first and the fetch reads it.
#[test]
fn p3_a_published_relay_fetch_orders_later_direct_writes() {
    let Some(host) = crate::host::host() else {
        eprintln!("VICTORY_UNAVAILABLE: WARP host device required");
        return;
    };
    let f = CopyFixture::new(host);
    for (round, ordered) in [(1u64, true), (2, false)] {
        let old = 0x0001_0000 | round as u32;
        let new = 0x0002_0000 | round as u32;
        f.set(host, old);
        let (_allocator, fetch) = f.fetch_list(host);
        // SAFETY: live queue and fence.
        unsafe { f.copy_queue.Wait(&f.gate, round).unwrap() };
        {
            let order = crate::host::queue_order();
            crate::host::relay_fetch_on_copy_queue(
                &order,
                &f.copy_queue,
                &[Some(fetch.cast().unwrap())],
                &f.relay,
                round,
                &f.direct,
                0,
            )
            .unwrap();
        }
        assert_eq!(crate::host::relay_fetch_pending(), Some(round));
        let writer = f.write_list(host, new);
        writer.close();
        {
            let order = crate::host::queue_order();
            if ordered {
                assert!(
                    crate::host::order_behind_relay_fetch(host.queue(), &order),
                    "the pending fetch was not waited for"
                );
            }
            // SAFETY: a closed list of ours; live queue and fence.
            unsafe {
                host.queue()
                    .ExecuteCommandLists(&[Some(writer.list.cast().unwrap())]);
                host.queue().Signal(&f.direct, round).unwrap();
            }
        }
        if ordered {
            std::thread::sleep(std::time::Duration::from_millis(100));
            // SAFETY: a live fence.
            assert_eq!(
                unsafe { f.direct.GetCompletedValue() },
                round - 1,
                "the direct write ran ahead of the fetch it waits for"
            );
        } else {
            wait(&f.direct, round, "the unordered direct write");
        }
        // SAFETY: a live fence.
        unsafe { f.gate.Signal(round).unwrap() };
        wait(&f.relay, round, "the fetch");
        wait(&f.direct, round, "the direct write");
        crate::host::relay_fetch_done(round);
        assert_eq!(crate::host::relay_fetch_pending(), None);
        assert_eq!(
            f.fetched(),
            if ordered { old } else { new },
            "round {round}: the fetch read {} bytes",
            if ordered {
                "the earlier"
            } else {
                "the later (control)"
            }
        );
    }
}

/// P3 (production path, deterministic interleaving): a direct-queue writer
/// that checks for a relay fetch while the relay thread is publishing one
/// cannot slip between them: the check waits for the queue order, then sees
/// the fetch and puts a wait on the queue. Before, the check took no lock
/// shared with the publication, and found nothing.
#[test]
fn p3_a_check_racing_a_publication_observes_it() {
    let Some(host) = crate::host::host() else {
        eprintln!("VICTORY_UNAVAILABLE: WARP host device required");
        return;
    };
    let f = CopyFixture::new(host);
    let (_allocator, fetch) = f.fetch_list(host);
    // SAFETY: live queue and fence.
    unsafe { f.copy_queue.Wait(&f.gate, 1).unwrap() };
    let order = crate::host::queue_order();
    let (told, heard) = std::sync::mpsc::channel();
    let checking = std::thread::spawn(move || {
        let host = crate::host::host().unwrap();
        let order = crate::host::queue_order();
        told.send(crate::host::order_behind_relay_fetch(host.queue(), &order))
            .unwrap();
    });
    assert!(
        heard
            .recv_timeout(std::time::Duration::from_millis(150))
            .is_err(),
        "the check ran during the publication"
    );
    crate::host::relay_fetch_on_copy_queue(
        &order,
        &f.copy_queue,
        &[Some(fetch.cast().unwrap())],
        &f.relay,
        1,
        &f.direct,
        0,
    )
    .unwrap();
    drop(order);
    assert_eq!(
        heard.recv_timeout(std::time::Duration::from_secs(5)),
        Ok(true),
        "the check missed the fetch"
    );
    checking.join().unwrap();
    // The direct queue now waits behind the fetch, which waits for the gate.
    // SAFETY: live queue and fences.
    unsafe {
        host.queue().Signal(&f.direct, 1).unwrap();
        f.gate.Signal(1).unwrap();
    }
    wait(&f.relay, 1, "the fetch");
    wait(&f.direct, 1, "the direct queue");
    crate::host::relay_fetch_done(1);
}
