//! Synthetic resource fixtures on the software adapter (WARP), for tests.
//!
//! One shared, small interface for tests that need real D3D12 behaviour of
//! formats and resource operations: make textures and buffers, upload
//! generated texels, run a compute or full-screen pixel shader of the
//! test's own, copy, and read back. Everything runs on WARP; a card is
//! never opened (the same rule as `crate::host` under `cfg(test)`).
//! Tests take the adapter in turn ([`Warp::new`] holds
//! `crate::indirect::tests::warp_turn` for its lifetime): `d3d10warp.dll`
//! crashes now and then when two tests compile and run shaders at once.
//!
//! Every input is generated here or by the test (ramps, gradients,
//! constants); nothing is read from a title or its files.
//!
//! The interface, for other test suites (M2 coordination):
//! - [`Warp::new`] → `Option<Warp>` (reports unavailable if WARP cannot create a device).
//! - [`Warp::texture`] / [`tex_desc`] / [`Warp::buffer`]: resources.
//! - [`Warp::upload`] / [`Warp::read`]: tight rows in, tight rows out.
//! - [`Warp::compute`]: HLSL with its own root signature string, SRVs and
//!   UAVs in one table (t0.., u0..), one dispatch.
//! - [`Warp::draw`]: a full-screen triangle with the test's pixel shader
//!   into one render target, with a blend description.
//! - [`Warp::copy_texture`]: CopyTextureRegion of whole subresources.
//! - [`f16_to_f32`], [`f32_to_f16`]: half-float references (IEEE, RNE).

#![allow(dead_code)]

use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::{Interface, PCSTR, s};

/// The software adapter, one command list on it, and its turn.
pub(crate) struct Warp {
    pub(crate) device: ID3D12Device,
    queue: ID3D12CommandQueue,
    allocator: ID3D12CommandAllocator,
    pub(crate) list: ID3D12GraphicsCommandList,
    fence: ID3D12Fence,
    submitted: u64,
    event: HANDLE,
    /// Kept alive until the list has run.
    keep: Vec<windows::core::IUnknown>,
    /// Last, so given up last.
    _turn: std::sync::MutexGuard<'static, ()>,
}

/// A texture description with everything a test does not name at its
/// default: one mip, one sample, row-major left to the adapter.
pub(crate) fn tex_desc(
    format: DXGI_FORMAT,
    width: u64,
    height: u32,
    flags: D3D12_RESOURCE_FLAGS,
) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Alignment: 0,
        Width: width,
        Height: height,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
        Flags: flags,
    }
}

fn buffer_desc(size: u64, flags: D3D12_RESOURCE_FLAGS) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size.max(256),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: flags,
        ..Default::default()
    }
}

/// An SRV of mip 0 of a 2D texture in `format` with `mapping`.
pub(crate) fn srv_2d(format: DXGI_FORMAT, mapping: u32) -> D3D12_SHADER_RESOURCE_VIEW_DESC {
    D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: format,
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
        Shader4ComponentMapping: mapping,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_SRV {
                MostDetailedMip: 0,
                MipLevels: 1,
                PlaneSlice: 0,
                ResourceMinLODClamp: 0.0,
            },
        },
    }
}

/// A UAV of mip 0 of a 2D texture in `format`.
pub(crate) fn uav_2d(format: DXGI_FORMAT) -> D3D12_UNORDERED_ACCESS_VIEW_DESC {
    D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: format,
        ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_UAV {
                MipSlice: 0,
                PlaneSlice: 0,
            },
        },
    }
}

/// A structured UAV of `count` elements of `stride` bytes.
pub(crate) fn uav_structured(count: u32, stride: u32) -> D3D12_UNORDERED_ACCESS_VIEW_DESC {
    D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: DXGI_FORMAT_UNKNOWN,
        ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_UAV {
                FirstElement: 0,
                NumElements: count,
                StructureByteStride: stride,
                CounterOffsetInBytes: 0,
                Flags: D3D12_BUFFER_UAV_FLAG_NONE,
            },
        },
    }
}

/// A view of the table [`Warp::compute`] binds.
pub(crate) enum Bound<'a> {
    Shader(&'a ID3D12Resource, D3D12_SHADER_RESOURCE_VIEW_DESC),
    Unordered(&'a ID3D12Resource, D3D12_UNORDERED_ACCESS_VIEW_DESC),
}

pub(crate) fn compile(source: &str, entry: PCSTR, target: PCSTR) -> Vec<u8> {
    match crate::host::compile(source, entry, target) {
        Ok(code) => code,
        Err(e) => panic!("fixture shader does not compile ({e}):\n{source}"),
    }
}

/// The default component mapping (r, g, b, a from r, g, b, a).
pub(crate) const IDENTITY: u32 = D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING;

impl Warp {
    pub(crate) fn new() -> Option<Self> {
        let turn = crate::indirect::tests::warp_turn();
        // SAFETY: plain DXGI queries and D3D12 object creation on the
        // software adapter; a card is never opened.
        unsafe {
            let result = (|| -> windows::core::Result<ID3D12Device> {
                let adapter = crate::host::warp_adapter()?;
                let mut device = None;
                D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device)?;
                device.ok_or_else(windows::core::Error::empty)
            })();
            let device = match result {
                Ok(device) => device,
                Err(reason) => {
                    eprintln!(
                        "VICTORY_UNAVAILABLE: resource fixture needs D3D12 FL 12.0 WARP: {reason}"
                    );
                    return None;
                }
            };
            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                    Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                    ..Default::default()
                })
                .expect("initialize WARP resource fixture");
            let allocator: ID3D12CommandAllocator = device
                .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
                .expect("initialize WARP resource fixture");
            let list: ID3D12GraphicsCommandList = device
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)
                .expect("initialize WARP resource fixture");
            let fence: ID3D12Fence = device
                .CreateFence(0, D3D12_FENCE_FLAG_NONE)
                .expect("initialize WARP resource fixture");
            let event =
                CreateEventW(None, false, false, None).expect("initialize WARP resource fixture");
            Some(Self {
                device,
                queue,
                allocator,
                list,
                fence,
                submitted: 0,
                event,
                keep: Vec::new(),
                _turn: turn,
            })
        }
    }

    /// Whether the adapter takes `format` for all of `support1`.
    pub(crate) fn supports(&self, format: DXGI_FORMAT, support1: D3D12_FORMAT_SUPPORT1) -> bool {
        self.supports_format(format, support1, D3D12_FORMAT_SUPPORT2_NONE)
    }

    pub(crate) fn supports_typed_store(&self, format: DXGI_FORMAT) -> bool {
        self.supports_format(
            format,
            D3D12_FORMAT_SUPPORT1_TYPED_UNORDERED_ACCESS_VIEW,
            D3D12_FORMAT_SUPPORT2_UAV_TYPED_STORE,
        )
    }

    fn supports_format(
        &self,
        format: DXGI_FORMAT,
        support1: D3D12_FORMAT_SUPPORT1,
        support2: D3D12_FORMAT_SUPPORT2,
    ) -> bool {
        let mut s = D3D12_FEATURE_DATA_FORMAT_SUPPORT {
            Format: format,
            ..Default::default()
        };
        // SAFETY: a plain query into our own structure.
        let ok = unsafe {
            self.device
                .CheckFeatureSupport(
                    D3D12_FEATURE_FORMAT_SUPPORT,
                    (&raw mut s).cast(),
                    size_of_val(&s) as u32,
                )
                .is_ok()
        };
        ok && s.Support1.0 & support1.0 == support1.0 && s.Support2.0 & support2.0 == support2.0
    }

    pub(crate) fn require_typed_casting(&self) -> bool {
        let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS3::default();
        // SAFETY: the runtime writes a single Options3 structure.
        let supported = unsafe {
            self.device
                .CheckFeatureSupport(
                    D3D12_FEATURE_D3D12_OPTIONS3,
                    (&raw mut options).cast(),
                    size_of_val(&options) as u32,
                )
                .is_ok()
        } && options.CastingFullyTypedFormatSupported.as_bool();
        if !supported {
            eprintln!("VICTORY_UNAVAILABLE: WARP fully typed format casting");
        }
        supported
    }

    /// A committed texture in the default heap.
    pub(crate) fn texture(
        &self,
        desc: &D3D12_RESOURCE_DESC,
        state: D3D12_RESOURCE_STATES,
        clear: Option<&D3D12_CLEAR_VALUE>,
    ) -> ID3D12Resource {
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        };
        let mut texture: Option<ID3D12Resource> = None;
        // SAFETY: a valid description; the out pointer is ours.
        unsafe {
            self.device
                .CreateCommittedResource(
                    &heap,
                    D3D12_HEAP_FLAG_NONE,
                    desc,
                    state,
                    clear.map(std::ptr::from_ref),
                    &mut texture,
                )
                .unwrap_or_else(|e| panic!("fixture texture {desc:?}: {e}"));
        }
        texture.unwrap()
    }

    /// A buffer of `size` bytes: `kind` upload, readback, or a CPU-visible
    /// write-back buffer shaders can write (`D3D12_HEAP_TYPE_CUSTOM`).
    pub(crate) fn buffer(&self, size: u64, kind: D3D12_HEAP_TYPE) -> ID3D12Resource {
        let (heap, flags, state) = match kind {
            D3D12_HEAP_TYPE_UPLOAD => (
                D3D12_HEAP_PROPERTIES {
                    Type: kind,
                    ..Default::default()
                },
                D3D12_RESOURCE_FLAG_NONE,
                D3D12_RESOURCE_STATE_GENERIC_READ,
            ),
            D3D12_HEAP_TYPE_READBACK => (
                D3D12_HEAP_PROPERTIES {
                    Type: kind,
                    ..Default::default()
                },
                D3D12_RESOURCE_FLAG_NONE,
                D3D12_RESOURCE_STATE_COPY_DEST,
            ),
            _ => (
                D3D12_HEAP_PROPERTIES {
                    Type: D3D12_HEAP_TYPE_CUSTOM,
                    CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
                    MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
                    ..Default::default()
                },
                D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                D3D12_RESOURCE_STATE_COMMON,
            ),
        };
        let mut buffer: Option<ID3D12Resource> = None;
        // SAFETY: a valid description; the out pointer is ours.
        unsafe {
            self.device
                .CreateCommittedResource(
                    &heap,
                    D3D12_HEAP_FLAG_NONE,
                    &buffer_desc(size, flags),
                    state,
                    None,
                    &mut buffer,
                )
                .unwrap();
        }
        buffer.unwrap()
    }

    /// The bytes of a CPU-visible buffer.
    pub(crate) fn bytes(&self, buffer: &ID3D12Resource, len: usize) -> Vec<u8> {
        let mut data = std::ptr::null_mut();
        // SAFETY: a CPU-visible buffer of at least `len` bytes, mapped
        // and unmapped here; the list that wrote it has finished.
        unsafe {
            buffer.Map(0, None, Some(&mut data)).unwrap();
            let out = std::slice::from_raw_parts(data.cast::<u8>(), len).to_vec();
            buffer.Unmap(0, None);
            out
        }
    }

    pub(crate) fn barrier(
        &self,
        resource: &ID3D12Resource,
        before: D3D12_RESOURCE_STATES,
        after: D3D12_RESOURCE_STATES,
    ) {
        if before == after {
            return;
        }
        // SAFETY: an open list and a live resource.
        unsafe {
            self.list
                .ResourceBarrier(&[crate::host::transition(resource, before, after)])
        };
    }

    /// Closes, runs and waits for the list, then opens it again.
    pub(crate) fn run(&mut self) {
        self.submitted += 1;
        // SAFETY: our own list, queue and fence; waits until it has run.
        unsafe {
            self.list.Close().unwrap();
            let cmd: ID3D12CommandList = self.list.cast().unwrap();
            self.queue.ExecuteCommandLists(&[Some(cmd)]);
            self.queue.Signal(&self.fence, self.submitted).unwrap();
            self.fence
                .SetEventOnCompletion(self.submitted, self.event)
                .unwrap();
            const FENCE_TIMEOUT_MS: u32 = 30_000;
            let waited = WaitForSingleObject(self.event, FENCE_TIMEOUT_MS);
            assert_eq!(
                waited, WAIT_OBJECT_0,
                "WARP resource fixture fence {} did not signal within {FENCE_TIMEOUT_MS} ms",
                self.submitted
            );
            if let Err(e) = self.device.GetDeviceRemovedReason() {
                panic!("WARP device removed: {e}");
            }
            self.allocator.Reset().unwrap();
            self.list.Reset(&self.allocator, None).unwrap();
        }
        self.keep.clear();
    }

    fn footprint(
        &self,
        texture: &ID3D12Resource,
        sub: u32,
    ) -> (D3D12_PLACED_SUBRESOURCE_FOOTPRINT, u32, u64, u64) {
        let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
        let (mut rows, mut row_size, mut total) = (0u32, 0u64, 0u64);
        // SAFETY: a live resource; outputs are ours.
        unsafe {
            let desc = texture.GetDesc();
            self.device.GetCopyableFootprints(
                &desc,
                sub,
                1,
                0,
                Some(&mut footprint),
                Some(&mut rows),
                Some(&mut row_size),
                Some(&mut total),
            );
        }
        (footprint, rows, row_size, total)
    }

    /// Uploads tight rows (`row_size` bytes each, as many rows as the
    /// subresource has) into `sub` of `texture`, which is in `state` before
    /// and after.
    pub(crate) fn upload(
        &mut self,
        texture: &ID3D12Resource,
        sub: u32,
        tight: &[u8],
        state: D3D12_RESOURCE_STATES,
    ) {
        let (footprint, rows, row_size, total) = self.footprint(texture, sub);
        let depth = footprint.Footprint.Depth as usize;
        assert_eq!(
            tight.len(),
            row_size as usize * rows as usize * depth,
            "tight rows of the subresource"
        );
        let staging = self.buffer(total, D3D12_HEAP_TYPE_UPLOAD);
        let mut data = std::ptr::null_mut();
        // SAFETY: an upload buffer of `total` bytes, rows written at the
        // footprint's pitch inside it.
        unsafe {
            staging.Map(0, None, Some(&mut data)).unwrap();
            let base = data.cast::<u8>();
            for line in 0..rows as usize * depth {
                std::ptr::copy_nonoverlapping(
                    tight.as_ptr().add(line * row_size as usize),
                    base.add(line * footprint.Footprint.RowPitch as usize),
                    row_size as usize,
                );
            }
            staging.Unmap(0, None);
        }
        self.barrier(texture, state, D3D12_RESOURCE_STATE_COPY_DEST);
        // SAFETY: an open list; both locations live through the run.
        unsafe {
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(texture),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    SubresourceIndex: sub,
                },
            };
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&staging),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: footprint,
                },
            };
            self.list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
        }
        self.barrier(texture, D3D12_RESOURCE_STATE_COPY_DEST, state);
        self.keep.push(staging.cast().unwrap());
        self.run();
    }

    /// Reads `sub` of `texture` (in `state`) back as tight rows.
    pub(crate) fn read(
        &mut self,
        texture: &ID3D12Resource,
        sub: u32,
        state: D3D12_RESOURCE_STATES,
    ) -> Vec<u8> {
        let (footprint, rows, row_size, total) = self.footprint(texture, sub);
        let back = self.buffer(total, D3D12_HEAP_TYPE_READBACK);
        self.barrier(texture, state, D3D12_RESOURCE_STATE_COPY_SOURCE);
        // SAFETY: an open list; both locations live through the run.
        unsafe {
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&back),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: footprint,
                },
            };
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(texture),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    SubresourceIndex: sub,
                },
            };
            self.list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
        }
        self.barrier(texture, D3D12_RESOURCE_STATE_COPY_SOURCE, state);
        self.run();
        let raw = self.bytes(&back, total as usize);
        let depth = footprint.Footprint.Depth as usize;
        let mut tight = Vec::with_capacity(row_size as usize * rows as usize * depth);
        for line in 0..rows as usize * depth {
            let at = line * footprint.Footprint.RowPitch as usize;
            tight.extend_from_slice(&raw[at..at + row_size as usize]);
        }
        tight
    }

    /// Copies subresource 0 of `from` to subresource 0 of `to`
    /// (CopyTextureRegion, whole). Both are in `state` before and after.
    pub(crate) fn copy_texture(
        &mut self,
        to: &ID3D12Resource,
        from: &ID3D12Resource,
        state: D3D12_RESOURCE_STATES,
    ) {
        self.barrier(to, state, D3D12_RESOURCE_STATE_COPY_DEST);
        self.barrier(from, state, D3D12_RESOURCE_STATE_COPY_SOURCE);
        // SAFETY: an open list and live textures.
        unsafe {
            let dst = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(to),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    SubresourceIndex: 0,
                },
            };
            let src = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(from),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    SubresourceIndex: 0,
                },
            };
            self.list.CopyTextureRegion(&dst, 0, 0, 0, &src, None);
        }
        self.barrier(to, D3D12_RESOURCE_STATE_COPY_DEST, state);
        self.barrier(from, D3D12_RESOURCE_STATE_COPY_SOURCE, state);
        self.run();
    }

    /// One dispatch of `source` (HLSL with a `[RootSignature]` whose one
    /// table holds `views` in order: `SRV(t0..)` first, then `UAV(u0..)`;
    /// entry `main`, cs_5_1). Resources must be in the matching states.
    pub(crate) fn compute(&mut self, source: &str, views: &[Bound], groups: [u32; 3]) {
        let code = compile(source, s!("main"), s!("cs_5_1"));
        // SAFETY: plain object creation and recording on our open list;
        // the heap, root signature and pipeline live through the run.
        unsafe {
            let root: ID3D12RootSignature = self.device.CreateRootSignature(0, &code).unwrap();
            let pso: ID3D12PipelineState = self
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
            let heap = self.view_heap(views);
            self.list.SetComputeRootSignature(&root);
            self.list.SetPipelineState(&pso);
            self.list.SetDescriptorHeaps(&[Some(heap.clone())]);
            self.list
                .SetComputeRootDescriptorTable(0, heap.GetGPUDescriptorHandleForHeapStart());
            self.list.Dispatch(groups[0], groups[1], groups[2]);
            self.keep.extend([
                root.cast().unwrap(),
                pso.cast().unwrap(),
                heap.cast().unwrap(),
            ]);
        }
        self.run();
    }

    fn view_heap(&self, views: &[Bound]) -> ID3D12DescriptorHeap {
        // SAFETY: plain object creation; each view goes in its own slot.
        unsafe {
            let heap: ID3D12DescriptorHeap = self
                .device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                    NumDescriptors: views.len().max(1) as u32,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })
                .unwrap();
            let step = self
                .device
                .GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
                as usize;
            let start = heap.GetCPUDescriptorHandleForHeapStart();
            for (i, view) in views.iter().enumerate() {
                let at = D3D12_CPU_DESCRIPTOR_HANDLE {
                    ptr: start.ptr + i * step,
                };
                match view {
                    Bound::Shader(r, d) => self.device.CreateShaderResourceView(*r, Some(d), at),
                    Bound::Unordered(r, d) => self.device.CreateUnorderedAccessView(
                        *r,
                        None::<&ID3D12Resource>,
                        Some(d),
                        at,
                    ),
                }
            }
            heap
        }
    }

    /// Reads every texel of a 2D SRV as float4 (`Texture2D<float4>.Load`),
    /// row by row: what a shader sees through `view`.
    pub(crate) fn load_texels(
        &mut self,
        texture: &ID3D12Resource,
        view: D3D12_SHADER_RESOURCE_VIEW_DESC,
        width: u32,
        height: u32,
    ) -> Vec<[f32; 4]> {
        let count = width * height;
        let out = self.buffer(u64::from(count) * 16, D3D12_HEAP_TYPE_CUSTOM);
        let source = format!(
            r#"
#define RS "DescriptorTable(SRV(t0), UAV(u0))"
Texture2D<float4> t : register(t0);
RWStructuredBuffer<float4> o : register(u0);
[RootSignature(RS)]
[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {{
    if (id.x >= {width} || id.y >= {height}) return;
    o[id.y * {width} + id.x] = t.Load(int3(id.xy, 0));
}}
"#
        );
        self.compute(
            &source,
            &[
                Bound::Shader(texture, view),
                Bound::Unordered(&out, uav_structured(count, 16)),
            ],
            [width.div_ceil(8), height.div_ceil(8), 1],
        );
        floats4(&self.bytes(&out, count as usize * 16))
    }

    /// Draws a full-screen triangle with pixel shader `ps` (entry `main`,
    /// ps_5_0, returning `float4 : SV_Target`) into `target` (state
    /// RENDER_TARGET), viewed as `format`, blended with `blend`.
    pub(crate) fn draw(
        &mut self,
        ps: &str,
        target: &ID3D12Resource,
        format: DXGI_FORMAT,
        blend: D3D12_RENDER_TARGET_BLEND_DESC,
    ) {
        const VS: &str = r#"
#define RS "RootFlags(0)"
[RootSignature(RS)]
float4 main(uint id : SV_VertexID) : SV_Position {
    float2 uv = float2((id << 1) & 2, id & 2);
    return float4(uv * float2(2, -2) + float2(-1, 1), 0, 1);
}
"#;
        let vs = compile(VS, s!("main"), s!("vs_5_0"));
        let ps = compile(ps, s!("main"), s!("ps_5_0"));
        // SAFETY: plain object creation and recording on our open list.
        unsafe {
            let d = target.GetDesc();
            let root: ID3D12RootSignature = self.device.CreateRootSignature(0, &vs).unwrap();
            let mut desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                VS: D3D12_SHADER_BYTECODE {
                    pShaderBytecode: vs.as_ptr().cast(),
                    BytecodeLength: vs.len(),
                },
                PS: D3D12_SHADER_BYTECODE {
                    pShaderBytecode: ps.as_ptr().cast(),
                    BytecodeLength: ps.len(),
                },
                SampleMask: u32::MAX,
                RasterizerState: D3D12_RASTERIZER_DESC {
                    FillMode: D3D12_FILL_MODE_SOLID,
                    CullMode: D3D12_CULL_MODE_NONE,
                    DepthClipEnable: true.into(),
                    ..Default::default()
                },
                PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                NumRenderTargets: 1,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                ..Default::default()
            };
            desc.RTVFormats[0] = format;
            desc.BlendState.RenderTarget[0] = blend;
            let pso: ID3D12PipelineState = self
                .device
                .CreateGraphicsPipelineState(&desc)
                .unwrap_or_else(|e| panic!("fixture pipeline for format {}: {e}", format.0));
            let rtvs: ID3D12DescriptorHeap = self
                .device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
                    NumDescriptors: 1,
                    ..Default::default()
                })
                .unwrap();
            let rtv = rtvs.GetCPUDescriptorHandleForHeapStart();
            let view = D3D12_RENDER_TARGET_VIEW_DESC {
                Format: format,
                ViewDimension: D3D12_RTV_DIMENSION_TEXTURE2D,
                Anonymous: D3D12_RENDER_TARGET_VIEW_DESC_0 {
                    Texture2D: D3D12_TEX2D_RTV {
                        MipSlice: 0,
                        PlaneSlice: 0,
                    },
                },
            };
            self.device.CreateRenderTargetView(target, Some(&view), rtv);
            self.list.SetGraphicsRootSignature(&root);
            self.list.SetPipelineState(&pso);
            self.list.OMSetRenderTargets(1, Some(&rtv), false, None);
            self.list.RSSetViewports(&[D3D12_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: d.Width as f32,
                Height: d.Height as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            }]);
            self.list
                .RSSetScissorRects(&[windows::Win32::Foundation::RECT {
                    left: 0,
                    top: 0,
                    right: d.Width as i32,
                    bottom: d.Height as i32,
                }]);
            self.list.IASetPrimitiveTopology(
                windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
            );
            self.list.DrawInstanced(3, 1, 0, 0);
            self.keep.extend([
                root.cast().unwrap(),
                pso.cast().unwrap(),
                rtvs.cast().unwrap(),
            ]);
        }
        self.run();
    }

    /// Clears `target` (state RENDER_TARGET) viewed as `format` to `color`.
    pub(crate) fn clear(&mut self, target: &ID3D12Resource, format: DXGI_FORMAT, color: [f32; 4]) {
        // SAFETY: plain object creation and recording on our open list.
        unsafe {
            let rtvs: ID3D12DescriptorHeap = self
                .device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
                    NumDescriptors: 1,
                    ..Default::default()
                })
                .unwrap();
            let rtv = rtvs.GetCPUDescriptorHandleForHeapStart();
            let view = D3D12_RENDER_TARGET_VIEW_DESC {
                Format: format,
                ViewDimension: D3D12_RTV_DIMENSION_TEXTURE2D,
                Anonymous: D3D12_RENDER_TARGET_VIEW_DESC_0 {
                    Texture2D: D3D12_TEX2D_RTV {
                        MipSlice: 0,
                        PlaneSlice: 0,
                    },
                },
            };
            self.device.CreateRenderTargetView(target, Some(&view), rtv);
            self.list.ClearRenderTargetView(rtv, &color, None);
            self.keep.push(rtvs.cast().unwrap());
        }
        self.run();
    }
}

impl Drop for Warp {
    fn drop(&mut self) {
        // SAFETY: our own event handle.
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.event);
        }
    }
}

/// A blend description: blending on with these factors and ADD, all
/// channels written.
pub(crate) fn blend(
    src: D3D12_BLEND,
    dst: D3D12_BLEND,
    src_a: D3D12_BLEND,
    dst_a: D3D12_BLEND,
) -> D3D12_RENDER_TARGET_BLEND_DESC {
    D3D12_RENDER_TARGET_BLEND_DESC {
        BlendEnable: true.into(),
        LogicOpEnable: false.into(),
        SrcBlend: src,
        DestBlend: dst,
        BlendOp: D3D12_BLEND_OP_ADD,
        SrcBlendAlpha: src_a,
        DestBlendAlpha: dst_a,
        BlendOpAlpha: D3D12_BLEND_OP_ADD,
        LogicOp: D3D12_LOGIC_OP_NOOP,
        RenderTargetWriteMask: D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8,
    }
}

/// No blending, all channels written.
pub(crate) fn opaque() -> D3D12_RENDER_TARGET_BLEND_DESC {
    D3D12_RENDER_TARGET_BLEND_DESC {
        BlendEnable: false.into(),
        ..blend(
            D3D12_BLEND_ONE,
            D3D12_BLEND_ZERO,
            D3D12_BLEND_ONE,
            D3D12_BLEND_ZERO,
        )
    }
}

/// A pixel shader that returns `color` (HLSL literals, so NaN and INF can
/// be spelled with `asfloat`).
pub(crate) fn constant_ps(color: [&str; 4]) -> String {
    format!(
        "float4 main() : SV_Target {{ return float4({}, {}, {}, {}); }}",
        color[0], color[1], color[2], color[3]
    )
}

/// An HLSL literal of `v`, exact, through its bits.
pub(crate) fn hlsl(v: f32) -> String {
    format!("asfloat(0x{:08x}u)", v.to_bits())
}

pub(crate) fn floats4(bytes: &[u8]) -> Vec<[f32; 4]> {
    bytes
        .chunks_exact(16)
        .map(|c| {
            std::array::from_fn(|i| f32::from_le_bytes(c[i * 4..i * 4 + 4].try_into().unwrap()))
        })
        .collect()
}

/// IEEE half to float (exact).
pub(crate) fn f16_to_f32(h: u16) -> f32 {
    let sign = if h & 0x8000 != 0 { -1.0f32 } else { 1.0 };
    let e = i32::from((h >> 10) & 0x1f);
    let m = f32::from(h & 0x3ff);
    match e {
        0 => sign * m * 2f32.powi(-24),
        31 if m == 0.0 => sign * f32::INFINITY,
        31 => f32::NAN,
        _ => sign * (1.0 + m / 1024.0) * 2f32.powi(e - 15),
    }
}

/// Float to IEEE half, round to nearest even, overflow to INF (the
/// reference for comparisons; the adapter's own rule is what tests measure).
pub(crate) fn f32_to_f16(v: f32) -> u16 {
    let bits = v.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    if v.is_nan() {
        return sign | 0x7e00;
    }
    let a = v.abs();
    if a >= 65520.0 {
        return sign | 0x7c00;
    }
    if a < 2f32.powi(-25) {
        return sign;
    }
    let e = a.log2().floor() as i32;
    let e = e.max(-14);
    let scale = 2f32.powi(e - 10);
    let q = (a / scale).round_ties_even() as u32; // 10 fraction bits + leading
    let (e, q) = if q >= 2048 { (e + 1, q / 2) } else { (e, q) };
    if q < 1024 {
        return sign | q as u16; // subnormal
    }
    sign | (((e + 15) as u16) << 10) | (q as u16 & 0x3ff)
}

#[cfg(test)]
mod references;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_reference_round_trips_every_finite_half() {
        for h in 0..=0xffffu16 {
            let v = f16_to_f32(h);
            if v.is_nan() {
                continue;
            }
            let back = f32_to_f16(v);
            // -0 and +0 both round-trip with their sign.
            assert_eq!(back, h, "half {h:#06x} = {v}");
        }
    }

    /// The fixture itself: an upload and read of generated texels is exact,
    /// and what a shader loads through the view is their decoded value.
    #[test]
    fn warp_fixture_round_trips_an_rgba8_ramp() {
        let Some(mut warp) = Warp::new() else {
            return;
        };
        let (w, h) = (16u32, 4u32);
        let tex = warp.texture(
            &tex_desc(
                DXGI_FORMAT_R8G8B8A8_UNORM,
                w.into(),
                h,
                D3D12_RESOURCE_FLAG_NONE,
            ),
            D3D12_RESOURCE_STATE_COMMON,
            None,
        );
        let texels: Vec<u8> = (0..w * h * 4).map(|i| (i * 7 % 256) as u8).collect();
        let state = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
        warp.barrier(&tex, D3D12_RESOURCE_STATE_COMMON, state);
        warp.upload(&tex, 0, &texels, state);
        assert_eq!(warp.read(&tex, 0, state), texels);
        let seen = warp.load_texels(&tex, srv_2d(DXGI_FORMAT_R8G8B8A8_UNORM, IDENTITY), w, h);
        for (i, t) in seen.iter().enumerate() {
            for c in 0..4 {
                let want = f32::from(texels[i * 4 + c]) / 255.0;
                assert!(
                    (t[c] - want).abs() < 1e-6,
                    "texel {i} channel {c}: {} against {want}",
                    t[c]
                );
            }
        }
    }
}
