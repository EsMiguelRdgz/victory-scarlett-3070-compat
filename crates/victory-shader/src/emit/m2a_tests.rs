//! M2A general shader translator correctness regression tests.
//!
//! Each test constructs an original minimal synthetic GFX10 compute shader with
//! known numerical reference answers, validates generated DXIL via `dxil.dll`,
//! and executes on WARP (`Host::new(true)`).

use super::host::{Dispatch, Host, Root, View};
use super::intersect_tests::build_compute_shader;
use super::validator;
use crate::gfx10::Fields;
use crate::ir;
use crate::native::{
    ComputeIo, HwStage, NativeProgram, ResourceType, RootParam, RootType, StageIo, UsedResource,
};

const S_ENDPGM: u32 = 0xBF81_0000;

const fn s_mov_b32(sdst: u8, src0: u8) -> u32 {
    0xBE80_0000 | (sdst as u32) << 16 | 0x03 << 8 | src0 as u32
}

const fn s_mov_b32_lit(sdst: u8, lit: u32) -> [u32; 2] {
    [s_mov_b32(sdst, 0xFF), lit]
}

const fn s_cmp_eq_u32(src0: u8, src1: u8) -> u32 {
    0xBF00_0000 | (0x06u32 << 16) | ((src1 as u32) << 8) | src0 as u32
}

const fn s_cbranch_scc0(rel: i16) -> u32 {
    0xBF84_0000 | (rel as u16 as u32)
}

const fn s_branch(rel: i16) -> u32 {
    0xBF82_0000 | (rel as u16 as u32)
}

const fn v_mov_b32_lit(vdst: u8, lit: u32) -> [u32; 2] {
    [0x7E00_02FF | ((vdst as u32) << 17), lit]
}

const fn buffer_store_dword(vdata: u8, srsrc: u8, byte_off: u16) -> [u32; 2] {
    [
        0x38 << 26 | 0x1C << 18 | (byte_off as u32 & 0xFFF),
        0x80 << 24 | ((srsrc as u32 >> 2) & 0x1F) << 16 | (vdata as u32) << 8,
    ]
}

fn validate_dxil(dxil: &[u8]) {
    let mut v = validator::Validator::load(validator::Validator::default_path().as_deref())
        .expect("dxil.dll must be available for M2A IR validation");
    let mut copy = dxil.to_vec();
    v.validate(&mut copy).expect("DXIL validation failed");
}

/// F-03: `image()` with `Source::Phi` of static samplers (`sampler_choice`)
/// combined with `d16: true` must emit post-sample `legacyF32ToF16` and half
/// packing in `self.cur` (the merge block), not in the pre-split block `c`.
#[test]
fn sampler_phi_with_d16_emits_valid_dxil_and_samples_correctly() {
    let mut words = Vec::new();
    // s0 = root constant selector (0 = point clamp, 1 = linear clamp)
    // s[2:3] = descriptor table (slot 0: 2D SRV, slot 1: RawUav)
    words.push(s_mov_b32(3, 0x80)); // s3 = 0
    // s_load_dwordx8 s[16:23], s[2:3], 0 (2D SRV)
    words.extend([0xF40C_0401, 0xFA00_0000]);
    // s_load_dwordx4 s[12:15], s[2:3], 32 (RawUav)
    words.extend([0xF408_0301, 0xFA00_0020]);

    // Branch on s0 == 0 to select between two distinct static samplers.
    words.push(s_cmp_eq_u32(0, 0x80)); // s0 == 0
    let cbranch_idx = words.len();
    words.push(0); // placeholder for s_cbranch_scc0 -> else_block

    // then_block: static sampler 0 (point clamp, address = clamp(2) in bits 0..8 of w0)
    words.extend(s_mov_b32_lit(24, (2) | (2 << 3) | (2 << 6)));
    words.extend(s_mov_b32_lit(25, 0));
    words.extend(s_mov_b32_lit(26, 0)); // point mag/min/mip
    words.extend(s_mov_b32_lit(27, 0));
    let branch_idx = words.len();
    words.push(0); // placeholder for s_branch -> merge_block

    let else_idx = words.len();
    // else_block: static sampler 1 (linear clamp: xy_mag=1<<20, xy_min=1<<22)
    words.extend(s_mov_b32_lit(24, (2) | (2 << 3) | (2 << 6)));
    words.extend(s_mov_b32_lit(25, 0));
    words.extend(s_mov_b32_lit(26, (1 << 20) | (1 << 22)));
    words.extend(s_mov_b32_lit(27, 0));

    let merge_idx = words.len();
    // Patch branch offsets (relative to PC after the branch instruction).
    words[cbranch_idx] = s_cbranch_scc0((else_idx - cbranch_idx - 1) as i16);
    words[branch_idx] = s_branch((merge_idx - branch_idx - 1) as i16);

    // Sample 2x1 texture at u = 0.5, v = 0.5:
    //   point  -> texel 1 = (3.0, 4.0) -> f16 (0x4200, 0x4400) -> 0x4400_4200
    //   linear -> avg(1.0, 3.0) = 2.0, avg(2.0, 4.0) = 3.0 -> f16 (0x4000, 0x4200) -> 0x4200_4000
    words.extend(v_mov_b32_lit(0, 0.5f32.to_bits()));
    words.extend(v_mov_b32_lit(1, 0.5f32.to_bits()));
    // MIMG image_sample_lz (op=0x27), dim=1 (2D), dmask=0x3 (RG), d16=1 (bit 31 in word1),
    // vdata=v10, vaddr=v0, srsrc=s[16:23], ssamp=s[24:27].
    words.extend([0xF000_0308 | (0x27 << 18), 0x80C4_0A00]);
    words.extend(buffer_store_dword(10, 12, 0));
    words.push(S_ENDPGM);

    let native = NativeProgram {
        stage: HwStage::Cs,
        wave64: false,
        vgprs: 16,
        layout: vec![
            RootParam {
                root: RootType::Constants,
                table_offset_dwords: 0,
                sgprs: 1,
                base_register: 0,
                user_data: 0,
                slot: 0,
            },
            RootParam {
                root: RootType::Table,
                table_offset_dwords: 0,
                sgprs: 1,
                base_register: 0,
                user_data: 2,
                slot: 1,
            },
        ],
        used: vec![
            UsedResource {
                kind: ResourceType::Srv,
                root: RootType::Table,
                table_offset_dwords: 0,
                lower_bound: 0,
                stride: 0,
                dwords: 8,
                user_data: 2,
                slot: 1,
            },
            UsedResource {
                kind: ResourceType::Uav,
                root: RootType::Table,
                table_offset_dwords: 8,
                lower_bound: 0,
                stride: 0,
                dwords: 4,
                user_data: 2,
                slot: 1,
            },
        ],
        io: StageIo::Cs(ComputeIo {
            rsrc2: 3 << 1, // s0..s2
            threads: [1, 1, 1],
        }),
        code: words.into_iter().flat_map(u32::to_le_bytes).collect(),
    };

    let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
    assert!(
        p.blocks
            .iter()
            .flat_map(|b| &b.insts)
            .any(|i| i.name() == "image_sample_lz" && matches!(i.fields, Fields::Image { d16: true, .. })),
        "fixture must decode image_sample_lz with d16=true"
    );

    let (mut shader, _) = build_compute_shader(&native).expect("lower");
    assert_eq!(shader.samplers.len(), 2, "must lower both static samplers");
    shader.static_samplers = shader
        .samplers
        .iter()
        .copied()
        .map(super::sampler::StaticSampler::from_words)
        .collect();
    validate_dxil(&shader.dxil);

    let host = Host::new(true).expect("WARP SM 6.6 device");
    let (root, pso) = host.compute_pipeline(&shader).expect("compute pipeline");
    let texels = [[1.0f32, 2.0, 0.0, 1.0], [3.0, 4.0, 0.0, 1.0]];
    for (selector, expected) in [(0u32, 0x4400_4200u32), (1u32, 0x4200_4000u32)] {
        let mut ud = vec![0u32; shader.user_data_dwords().max(1) as usize];
        ud[0] = selector;
        let out = host
            .dispatch(
                &root,
                &pso,
                &Dispatch {
                    roots: vec![(0, Root::Constants(ud))],
                    views: &[View::Texture(2, 1, &texels), View::RawUav(1)],
                    samplers: &[],
                    groups: [1, 1, 1],
                },
            )
            .expect("dispatch");
        assert_eq!(
            out[0][0], expected,
            "selector={selector}: got {:#010x}, expected {:#010x}",
            out[0][0], expected
        );
    }
}

/// F-02: MUBUF `buffer_load_dword` with `lds: true` writes directly into LDS
/// (no VGPR destination). Because it has an observable memory side effect,
/// lowering must surface `ShaderError::Unsupported` rather than silently
/// dropping the instruction as a no-op.
#[test]
fn buffer_load_lds_is_rejected_not_silently_dropped() {
    let mut words = Vec::new();
    words.push(s_mov_b32(1, 0x80)); // s1 = 0
    // s_load_dwordx4 s[8:11], s[0:1], 0 (input SRV)
    words.extend([0xF408_0200, 0xFA00_0000]);
    // s_load_dwordx4 s[12:15], s[0:1], 32 (output UAV)
    words.extend([0xF408_0300, 0xFA00_0020]);
    // s_mov_b32 m0, 0
    words.push(s_mov_b32(124, 0x80));
    // buffer_load_dword off, s[8:11], 0 lds:1 (op=0x0C, lds bit 16 in word0)
    words.extend([0xE031_0000, 0x8002_0000]);
    // v1 = 0; ds_read_b32 v0, v1; buffer_store_dword v0, s[12:15], 0
    words.extend(v_mov_b32_lit(1, 0));
    words.extend([0xD8D8_0000, 0x0000_0001]);
    words.extend(buffer_store_dword(0, 12, 0));
    words.push(S_ENDPGM);

    let native = NativeProgram {
        stage: HwStage::Cs,
        wave64: false,
        vgprs: 4,
        layout: vec![RootParam {
            root: RootType::Table,
            table_offset_dwords: 0,
            sgprs: 1,
            base_register: 0,
            user_data: 0,
            slot: 0,
        }],
        used: vec![
            UsedResource {
                kind: ResourceType::Srv,
                root: RootType::Table,
                table_offset_dwords: 0,
                lower_bound: 0,
                stride: 0,
                dwords: 4,
                user_data: 0,
                slot: 0,
            },
            UsedResource {
                kind: ResourceType::Uav,
                root: RootType::Table,
                table_offset_dwords: 8,
                lower_bound: 0,
                stride: 0,
                dwords: 4,
                user_data: 0,
                slot: 0,
            },
        ],
        io: StageIo::Cs(ComputeIo {
            rsrc2: (1 << 1) | (1 << 15), // 1 user SGPR, 512B LDS
            threads: [1, 1, 1],
        }),
        code: words.into_iter().flat_map(u32::to_le_bytes).collect(),
    };

    let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
    assert!(
        p.blocks
            .iter()
            .flat_map(|b| &b.insts)
            .any(|i| i.name() == "buffer_load_dword" && matches!(i.fields, Fields::Buffer { lds: true, .. })),
        "fixture must decode buffer_load_dword with lds=true"
    );

    let err = build_compute_shader(&native)
        .err()
        .expect("buffer_load_dword with lds=true must not silently lower as Ok");
    assert!(
        matches!(err, crate::ShaderError::Unsupported { .. }),
        "expected ShaderError::Unsupported, got {err:?}"
    );
}
