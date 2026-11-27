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

const fn sop2(op: u8, sdst: u8, src0: u8, src1: u8) -> u32 {
    0x8000_0000
        | (op as u32 & 0x7F) << 23
        | (sdst as u32 & 0x7F) << 16
        | (src1 as u32) << 8
        | src0 as u32
}

const fn v_mov_b32(vdst: u8, src0: u16) -> u32 {
    0x7E00_0200 | ((vdst as u32) << 17) | (src0 as u32 & 0x1FF)
}

const fn vop3(op: u16, vdst: u8, src0: u16, src1: u16, src2: u16) -> [u32; 2] {
    [
        0x35 << 26 | (op as u32 & 0x3FF) << 16 | vdst as u32,
        (src0 as u32 & 0x1FF) | (src1 as u32 & 0x1FF) << 9 | (src2 as u32 & 0x1FF) << 18,
    ]
}

const fn buffer_store_dword_offen(vdata: u8, vaddr: u8, srsrc: u8) -> [u32; 2] {
    [
        0x38 << 26 | 0x1C << 18 | 1 << 12,
        0x80 << 24 | ((srsrc as u32 >> 2) & 0x1F) << 16 | (vdata as u32) << 8 | vaddr as u32,
    ]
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

/// F-04a: AMD RDNA 2 ISA defines `s_lshl{1,2,3,4}_add_u32` as:
///   temp = ((u64)S0 << k) + (u64)S1
///   D    = temp[31:0]
///   SCC  = (temp >= 2^32) ? 1 : 0
#[test]
fn s_lshl_add_u32_sets_scc_to_unsigned_overflow() {
    let cases: &[(u8, u32, u32, u32, u32)] = &[
        // (sop2_op, a, b, expected_lo, expected_scc)
        (0x2E, 0x0000_0001, 0x0000_0001, 0x0000_0003, 0), // non-zero result, no overflow
        (0x2E, 0x8000_0000, 0x0000_0000, 0x0000_0000, 1), // shift overflow, zero result
        (0x2E, 0x4000_0000, 0x8000_0000, 0x0000_0000, 1), // add overflow, zero result
        (0x2F, 0x4000_0000, 0x0000_0000, 0x0000_0000, 1), // lshl2 shift overflow
        (0x30, 0x1FFF_FFFF, 0x0000_0007, 0xFFFF_FFFF, 0), // lshl3 max without overflow
        (0x31, 0x1000_0000, 0x0000_0000, 0x0000_0000, 1), // lshl4 shift overflow
        (0x31, 0x0FFF_FFFF, 0x0000_0010, 0x0000_0000, 1), // lshl4 add overflow (0xFFFFFFF0 + 0x10)
    ];

    let mut words = Vec::new();
    words.push(s_mov_b32(1, 0x80)); // s1 = 0
    // s_load_dwordx4 s[12:15], s[0:1], 0 (output UAV)
    words.extend([0xF408_0300, 0xFA00_0000]);

    for (idx, &(op, a, b, _, _)) in cases.iter().enumerate() {
        words.extend(s_mov_b32_lit(4, a));
        words.extend(s_mov_b32_lit(5, b));
        words.push(sop2(op, 6, 4, 5)); // s6 = (s4 << k) + s5, SCC = overflow
        words.push(sop2(0x04, 7, 0x80, 0x80)); // s_addc_u32 s7, 0, 0 -> s7 = SCC
        words.push(v_mov_b32(0, 6));
        words.push(v_mov_b32(1, 7));
        words.extend(buffer_store_dword(0, 12, (idx * 8) as u16));
        words.extend(buffer_store_dword(1, 12, (idx * 8 + 4) as u16));
    }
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
        used: vec![UsedResource {
            kind: ResourceType::Uav,
            root: RootType::Table,
            table_offset_dwords: 0,
            lower_bound: 0,
            stride: 0,
            dwords: 4,
            user_data: 0,
            slot: 0,
        }],
        io: StageIo::Cs(ComputeIo {
            rsrc2: 1 << 1,
            threads: [1, 1, 1],
        }),
        code: words.into_iter().flat_map(u32::to_le_bytes).collect(),
    };

    let (shader, _) = build_compute_shader(&native).expect("lower");
    validate_dxil(&shader.dxil);

    let host = Host::new(true).expect("WARP SM 6.6 device");
    let (root, pso) = host.compute_pipeline(&shader).expect("compute pipeline");
    let out = host
        .dispatch(
            &root,
            &pso,
            &Dispatch {
                roots: vec![(0, Root::Constants(vec![0; shader.user_data_dwords().max(1) as usize]))],
                views: &[View::RawUav((cases.len() * 2) as u32)],
                samplers: &[],
                groups: [1, 1, 1],
            },
        )
        .expect("dispatch");

    for (idx, &(op, a, b, exp_lo, exp_scc)) in cases.iter().enumerate() {
        let got_lo = out[0][idx * 2];
        let got_scc = out[0][idx * 2 + 1];
        assert_eq!(
            (got_lo, got_scc),
            (exp_lo, exp_scc),
            "case {idx} (op={op:#x}, a={a:#x}, b={b:#x}): got ({got_lo:#x}, scc={got_scc}), expected ({exp_lo:#x}, scc={exp_scc})"
        );
    }
}

/// F-04b: AMD RDNA 2 ISA defines `s_min/max_{i,u}32` as setting `SCC` to the
/// relational comparison predicate (`S0 < S1` for min, `S0 > S1` for max),
/// not `result != 0`.
#[test]
fn s_min_max_sets_scc_to_comparison_result() {
    let cases: &[(u8, u32, u32, u32, u32)] = &[
        // (sop2_op, a, b, expected_res, expected_scc)
        (0x07, 0, 5, 0, 1),                                      // s_min_u32(0, 5): res=0, SCC=1
        (0x07, 5, 3, 3, 0),                                      // s_min_u32(5, 3): res=3, SCC=0
        (0x07, 4, 4, 4, 0),                                      // s_min_u32(4, 4): tie -> SCC=0
        (0x09, 5, 0, 5, 1),                                      // s_max_u32(5, 0): res=5, SCC=1
        (0x09, 0, 5, 5, 0),                                      // s_max_u32(0, 5): res=5, SCC=0
        (0x06, (-5i32) as u32, 0, (-5i32) as u32, 1),            // s_min_i32(-5, 0): SCC=1
        (0x06, 0, (-5i32) as u32, (-5i32) as u32, 0),            // s_min_i32(0, -5): SCC=0
        (0x08, 0, (-5i32) as u32, 0, 1),                         // s_max_i32(0, -5): res=0, SCC=1
        (0x08, (-5i32) as u32, (-2i32) as u32, (-2i32) as u32, 0), // s_max_i32(-5, -2): SCC=0
    ];

    let mut words = Vec::new();
    words.push(s_mov_b32(1, 0x80)); // s1 = 0
    words.extend([0xF408_0300, 0xFA00_0000]); // s_load_dwordx4 s[12:15], s[0:1], 0

    for (idx, &(op, a, b, _, _)) in cases.iter().enumerate() {
        words.extend(s_mov_b32_lit(4, a));
        words.extend(s_mov_b32_lit(5, b));
        words.push(sop2(op, 6, 4, 5)); // s6 = min/max(s4, s5), SCC = cmp(s4, s5)
        words.push(sop2(0x0A, 7, 0x81, 0x80)); // s_cselect_b32 s7, 1, 0
        words.push(v_mov_b32(0, 6));
        words.push(v_mov_b32(1, 7));
        words.extend(buffer_store_dword(0, 12, (idx * 8) as u16));
        words.extend(buffer_store_dword(1, 12, (idx * 8 + 4) as u16));
    }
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
        used: vec![UsedResource {
            kind: ResourceType::Uav,
            root: RootType::Table,
            table_offset_dwords: 0,
            lower_bound: 0,
            stride: 0,
            dwords: 4,
            user_data: 0,
            slot: 0,
        }],
        io: StageIo::Cs(ComputeIo {
            rsrc2: 1 << 1,
            threads: [1, 1, 1],
        }),
        code: words.into_iter().flat_map(u32::to_le_bytes).collect(),
    };

    let (shader, _) = build_compute_shader(&native).expect("lower");
    validate_dxil(&shader.dxil);

    let host = Host::new(true).expect("WARP SM 6.6 device");
    let (root, pso) = host.compute_pipeline(&shader).expect("compute pipeline");
    let out = host
        .dispatch(
            &root,
            &pso,
            &Dispatch {
                roots: vec![(0, Root::Constants(vec![0; shader.user_data_dwords().max(1) as usize]))],
                views: &[View::RawUav((cases.len() * 2) as u32)],
                samplers: &[],
                groups: [1, 1, 1],
            },
        )
        .expect("dispatch");

    for (idx, &(op, a, b, exp_res, exp_scc)) in cases.iter().enumerate() {
        let got_res = out[0][idx * 2];
        let got_scc = out[0][idx * 2 + 1];
        assert_eq!(
            (got_res, got_scc),
            (exp_res, exp_scc),
            "case {idx} (op={op:#x}, a={a:#x}, b={b:#x}): got ({got_res:#x}, scc={got_scc}), expected ({exp_res:#x}, scc={exp_scc})"
        );
    }
}

/// F-05: AMD RDNA 2 ISA defines `v_writelane_b32 vdst, src0, src1` as:
///   - ignoring `EXEC` (writes the target lane even when inactive), and
///   - masking `src1` to the wave size (`src1[4:0]` in Wave32, `src1[5:0]` in Wave64).
#[test]
fn v_writelane_b32_ignores_exec_and_masks_lane_index() {
    let mut words = Vec::new();
    words.push(s_mov_b32(1, 0x80)); // s1 = 0
    words.extend([0xF408_0300, 0xFA00_0000]); // s_load_dwordx4 s[12:15], s[0:1], 0 (RawUav)

    // v0 holds local thread id (0..3). Initialize v1 = 0x1111_1111 in all lanes.
    words.extend(v_mov_b32_lit(1, 0x1111_1111));

    // Case A: lane index 33 -> 33 & 31 == 1 in Wave32.
    words.extend(s_mov_b32_lit(4, 0xCAFE_BABE));
    words.extend(s_mov_b32_lit(5, 33));
    words.extend(vop3(0x361, 1, 4, 5, 0)); // v_writelane_b32 v1, s4, s5

    // Case B: deactivate lane 2 in EXEC (no branch, guarded block), then write lane 2.
    // v_cmp_ne_u32 vcc_lo, 2 (0x82), v0
    words.push(0x7C00_0000 | (0xC5u32 << 17) | (0u32 << 9) | 0x82);
    // s_and_saveexec_b32 s6, vcc_lo (106)
    words.push(0xBE80_0000 | (6u32 << 16) | (0x3Cu32 << 8) | 106);
    words.extend(s_mov_b32_lit(4, 0xDEAD_BEEF));
    words.extend(s_mov_b32_lit(5, 2));
    words.extend(vop3(0x361, 1, 4, 5, 0)); // v_writelane_b32 v1, s4, s5 (must write inactive lane 2!)
    // s_mov_b32 exec_lo (126), s6
    words.push(s_mov_b32(126, 6));

    // Store v1 per lane at byte offset tid * 4: v_lshlrev_b32 v2, 2 (0x82), v0 (VOP2 op 0x18)
    words.push((0x18u32 << 25) | (2u32 << 17) | (0u32 << 9) | 0x82);
    words.extend(buffer_store_dword_offen(1, 2, 12));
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
        used: vec![UsedResource {
            kind: ResourceType::Uav,
            root: RootType::Table,
            table_offset_dwords: 0,
            lower_bound: 0,
            stride: 0,
            dwords: 4,
            user_data: 0,
            slot: 0,
        }],
        io: StageIo::Cs(ComputeIo {
            rsrc2: 1 << 1,
            threads: [32, 1, 1],
        }),
        code: words.into_iter().flat_map(u32::to_le_bytes).collect(),
    };

    let (shader, _) = build_compute_shader(&native).expect("lower");
    let facts = super::bitcode::take_last_ir_facts();
    validate_dxil(&shader.dxil);

    // Case A: lane index 33 must be masked to 33 & 31 == 1 in Wave32.
    assert!(
        facts.cmp_eq_consts.contains(&1) && !facts.cmp_eq_consts.contains(&33),
        "v_writelane_b32 must mask lane index 33 to 1 in Wave32; cmp_eq_consts={:?}",
        facts.cmp_eq_consts
    );
    // Case B: v_writelane_b32 ignores EXEC, so it must emit zero Tag::Guard selects.
    assert_eq!(
        facts.guard_selects, 0,
        "v_writelane_b32 must ignore EXEC (got {} guard selects)",
        facts.guard_selects
    );
}

/// F-06a: `v_cvt_i16_f16` must map NaN to 0 using integer NaN detection
/// (`is_nan_f32`), not `fcmp uno` (which host drivers can fold to `false`
/// under fast-math, turning `FMax(NaN, -32768.0)` into `-32768`).
#[test]
fn v_cvt_i16_f16_uses_integer_nan_check_and_matches_isa() {
    let mut words = Vec::new();
    // s0 = input f16 bits (in low 16 bits); s[2:3] = descriptor table (slot 0: RawUav)
    words.push(s_mov_b32(3, 0x80)); // s3 = 0
    words.extend([0xF408_0301, 0xFA00_0000]); // s_load_dwordx4 s[12:15], s[2:3], 0
    words.push(v_mov_b32(1, 0)); // v1 = s0
    words.extend(v_mov_b32_lit(0, 0)); // v0 = 0 (high 16 bits preserved as 0)
    // VOP1 v_cvt_i16_f16 (op 0x53) v0, v1
    words.push(0x7E00_0000 | (0x53u32 << 9) | (256 + 1));
    words.extend(buffer_store_dword(0, 12, 0));
    words.push(S_ENDPGM);

    let native = NativeProgram {
        stage: HwStage::Cs,
        wave64: false,
        vgprs: 4,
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
        used: vec![UsedResource {
            kind: ResourceType::Uav,
            root: RootType::Table,
            table_offset_dwords: 0,
            lower_bound: 0,
            stride: 0,
            dwords: 4,
            user_data: 2,
            slot: 1,
        }],
        io: StageIo::Cs(ComputeIo {
            rsrc2: 3 << 1,
            threads: [1, 1, 1],
        }),
        code: words.into_iter().flat_map(u32::to_le_bytes).collect(),
    };

    let (shader, _) = build_compute_shader(&native).expect("lower");
    let facts = super::bitcode::take_last_ir_facts();
    validate_dxil(&shader.dxil);
    assert!(
        !facts.has_fcmp_uno,
        "v_cvt_i16_f16 must use integer is_nan_f32 instead of fcmp uno"
    );

    let host = Host::new(true).expect("WARP SM 6.6 device");
    let (root, pso) = host.compute_pipeline(&shader).expect("compute pipeline");
    let cases: &[(u32, u32)] = &[
        (0x7E00, 0x0000), // +qNaN -> 0
        (0xFE00, 0x0000), // -qNaN -> 0
        (0x7C00, 0x7FFF), // +Inf  -> 32767
        (0xFC00, 0x8000), // -Inf  -> -32768
        (0x8000, 0x0000), // -0.0  -> 0
        (0x3E00, 0x0001), // +1.5  -> 1 (toward zero)
        (0xBE00, 0xFFFF), // -1.5  -> -1 (toward zero)
        (0x7BFF, 0x7FFF), // +65504 -> 32767
        (0xFBFF, 0x8000), // -65504 -> -32768
    ];
    for &(input, expected) in cases {
        let mut ud = vec![0u32; shader.user_data_dwords().max(1) as usize];
        ud[0] = input;
        let out = host
            .dispatch(
                &root,
                &pso,
                &Dispatch {
                    roots: vec![(0, Root::Constants(ud))],
                    views: &[View::RawUav(1)],
                    samplers: &[],
                    groups: [1, 1, 1],
                },
            )
            .expect("dispatch");
        let got = out[0][0] & 0xFFFF;
        assert_eq!(
            got, expected,
            "v_cvt_i16_f16({input:#06x}): got {got:#06x}, expected {expected:#06x}"
        );
    }
}

/// F-06b: `v_pk_*_f16` (`packed16`) and `v_fma_mixlo/hi_f16` must honor
/// `VICTORY_F16_NEAREST` (`f16_nearest_on()`) just like `valu16_op` so
/// 16-bit float results round to nearest-even regardless of host `f32tof16`.
#[test]
fn packed_and_mix_f16_honor_f16_nearest() {
    // 0x3C03 (1 + 3*2^-10) + 0x4000 (2.0) = 3 + 1.5*2^-9 -> exact tie, rounds to even 0x4202.
    let mut words = Vec::new();
    words.push(s_mov_b32(3, 0x80)); // s3 = 0
    words.extend([0xF408_0301, 0xFA00_0000]); // s_load_dwordx4 s[12:15], s[2:3], 0 (RawUav)
    // Load inputs from root constants s0, s1 so optimizer cannot constant-fold the f16 ops.
    words.push(v_mov_b32(1, 0)); // v1 = s0 (0x3C03_3C03 for pk_add)
    words.push(v_mov_b32(2, 1)); // v2 = s1 (0x4000_4000 for pk_add)
    // VOP3P v_pk_add_f16 (op 0x0F) v0, v1, v2 with opsel_hi = 0b11
    words.extend([
        (0x33u32 << 26) | (0x0Fu32 << 16),
        (0b11u32 << 27) | (256 + 1) | ((256 + 2) << 9),
    ]);
    words.extend(buffer_store_dword(0, 12, 0));

    // v_fma_mixlo_f16 v4, v5 (1.0f32), v6 (1.0029296875f32), v7 (2.0f32)
    // Pass 1.0029296875f32 in s4 (root constant 2) so it is runtime-valued.
    words.extend(v_mov_b32_lit(4, 0));
    words.extend(v_mov_b32_lit(5, 1.0f32.to_bits()));
    words.push(v_mov_b32(6, 4)); // v6 = s4
    words.extend(v_mov_b32_lit(7, 2.0f32.to_bits()));
    // VOP3P v_fma_mixlo_f16 (op 0x21) v4, v5, v6, v7 (all f32 sources: opsel_hi = 0)
    words.extend([
        (0x33u32 << 26) | (0x21u32 << 16) | 4,
        (256 + 5) | ((256 + 6) << 9) | ((256 + 7) << 18),
    ]);
    words.extend(buffer_store_dword(4, 12, 4));
    words.push(S_ENDPGM);

    let native = NativeProgram {
        stage: HwStage::Cs,
        wave64: false,
        vgprs: 8,
        layout: vec![
            RootParam {
                root: RootType::Constants,
                table_offset_dwords: 0,
                sgprs: 2,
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
            RootParam {
                root: RootType::Constants,
                table_offset_dwords: 0,
                sgprs: 1,
                base_register: 1,
                user_data: 4,
                slot: 2,
            },
        ],
        used: vec![UsedResource {
            kind: ResourceType::Uav,
            root: RootType::Table,
            table_offset_dwords: 0,
            lower_bound: 0,
            stride: 0,
            dwords: 4,
            user_data: 2,
            slot: 1,
        }],
        io: StageIo::Cs(ComputeIo {
            rsrc2: 5 << 1,
            threads: [1, 1, 1],
        }),
        code: words.into_iter().flat_map(u32::to_le_bytes).collect(),
    };

    let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
    assert!(p.blocks.iter().flat_map(|b| &b.insts).any(|i| i.name() == "v_pk_add_f16"));
    assert!(p.blocks.iter().flat_map(|b| &b.insts).any(|i| i.name() == "v_fma_mixlo_f16"));

    let lower_with = |nearest: bool| {
        let was = super::lower::TEST_F16_NEAREST.replace(Some(nearest));
        let res = build_compute_shader(&native);
        super::lower::TEST_F16_NEAREST.set(was);
        let (shader, _) = res.expect("lower");
        let facts = super::bitcode::take_last_ir_facts();
        validate_dxil(&shader.dxil);
        (shader, facts)
    };

    let (_, facts_off) = lower_with(false);
    let (shader_on, facts_on) = lower_with(true);
    // With VICTORY_F16_NEAREST=1, all 3 f16 results (2 lanes of v_pk_add_f16 +
    // 1 half of v_fma_mixlo_f16) emit f16_nearest's rounding selects.
    assert!(
        facts_on.select_count >= facts_off.select_count + 6,
        "v_pk_add_f16 and v_fma_mixlo_f16 must emit f16_nearest when VICTORY_F16_NEAREST=1 \
         (select_count off={}, on={})",
        facts_off.select_count,
        facts_on.select_count
    );

    let host = Host::new(true).expect("WARP SM 6.6 device");
    let (root, pso) = host.compute_pipeline(&shader_on).expect("compute pipeline");
    let mut ud = vec![0u32; shader_on.user_data_dwords().max(1) as usize];
    for u in &shader_on.user_data {
        match (u.slot, u.dword) {
            (0, 0) => ud[u.index as usize] = 0x3C03_3C03,
            (0, 1) => ud[u.index as usize] = 0x4000_4000,
            (2, 0) => ud[u.index as usize] = (1.0f32 + 3.0 / 1024.0).to_bits(),
            _ => {}
        }
    }
    let out = host
        .dispatch(
            &root,
            &pso,
            &Dispatch {
                roots: vec![(0, Root::Constants(ud))],
                views: &[View::RawUav(2)],
                samplers: &[],
                groups: [1, 1, 1],
            },
        )
        .expect("dispatch");
    assert_eq!(out[0][0], 0x4202_4202, "v_pk_add_f16: got {:#010x}", out[0][0]);
    assert_eq!(out[0][1] & 0xFFFF, 0x4202, "v_fma_mixlo_f16: got {:#06x}", out[0][1] & 0xFFFF);
}

/// F-11a: AMD RDNA 2 ISA MIMG `_O` packs 6-bit signed texel offsets as:
///   X in bits [5:0], Y in bits [13:8], Z in bits [21:16].
/// 3D texture samples (`dim = 2`) must extract and pass the Z offset.
#[test]
fn image_sample_lz_o_3d_applies_z_texel_offset() {
    use windows::Win32::Graphics::Direct3D12::*;

    let cases: &[(u32, f32)] = &[
        // Base texel (1, 1, 1) -> 1 + 4 + 16 = 21.0
        (0x0001_0000, 37.0), // offset (0, 0, +1) -> (1, 1, 2) = 37.0
        (0x003F_0000, 5.0),  // offset (0, 0, -1) -> (1, 1, 0) = 5.0
        (0x0002_3F01, 50.0), // offset (+1, -1, +2) -> (2, 0, 3) = 50.0
    ];

    let mut words = vec![
        s_mov_b32(1, 0x80), // s1 = 0
        s_mov_b32(3, 0x80), // s3 = 0
        0xF40C_0400,
        0xFA00_0000, // 3D SRV to s[16:23] from s[0:1]
        0xF408_0300,
        0xFA00_0020, // output RawUav to s[12:15] from s[0:1]+32
        0xF408_0601,
        0xFA00_0000, // sampler to s[24:27] from s[2:3]
    ];

    let coord = (1.5f32 / 4.0f32).to_bits();
    for (idx, &(off_word, _)) in cases.iter().enumerate() {
        words.extend(v_mov_b32_lit(0, off_word));
        words.extend(v_mov_b32_lit(1, coord));
        words.extend(v_mov_b32_lit(2, coord));
        words.extend(v_mov_b32_lit(3, coord));
        // MIMG image_sample_lz_o (op=0x37), dim=2 (3D: 2<<3=0x10), dmask=1 (R: 0x100)
        // vdata=v10, vaddr=v0, srsrc=s[16:23], ssamp=s[24:27]
        words.extend([0xF000_0110 | (0x37u32 << 18), 0x00C4_0A00]);
        words.extend(buffer_store_dword(10, 12, (idx * 4) as u16));
    }
    words.push(S_ENDPGM);

    let native = NativeProgram {
        stage: HwStage::Cs,
        wave64: false,
        vgprs: 16,
        layout: vec![
            RootParam {
                root: RootType::Table,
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
            UsedResource {
                kind: ResourceType::Sampler,
                root: RootType::Table,
                table_offset_dwords: 0,
                lower_bound: 0,
                stride: 0,
                dwords: 4,
                user_data: 2,
                slot: 1,
            },
        ],
        io: StageIo::Cs(ComputeIo {
            rsrc2: 3 << 1,
            threads: [1, 1, 1],
        }),
        code: words.into_iter().flat_map(u32::to_le_bytes).collect(),
    };

    let (shader, _) = build_compute_shader(&native).expect("lower");
    validate_dxil(&shader.dxil);

    let mut texels = Vec::with_capacity(64);
    for z in 0..4u32 {
        for y in 0..4u32 {
            for x in 0..4u32 {
                texels.push([(x + 4 * y + 16 * z) as f32, 0.0, 0.0, 1.0]);
            }
        }
    }
    let sampler = D3D12_SAMPLER_DESC {
        Filter: D3D12_FILTER_MIN_MAG_MIP_POINT,
        AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        MaxLOD: f32::MAX,
        MaxAnisotropy: 1,
        ..Default::default()
    };

    let host = Host::new(true).expect("WARP SM 6.6 device");
    let (root, pso) = host.compute_pipeline(&shader).expect("compute pipeline");
    let out = host
        .dispatch(
            &root,
            &pso,
            &Dispatch {
                roots: vec![(0, Root::Constants(vec![0; shader.user_data_dwords().max(1) as usize]))],
                views: &[View::Texture3D(4, 4, 4, &texels), View::RawUav(cases.len() as u32)],
                samplers: &[sampler],
                groups: [1, 1, 1],
            },
        )
        .expect("dispatch");

    for (idx, &(off_word, expected)) in cases.iter().enumerate() {
        let got = f32::from_bits(out[0][idx]);
        assert_eq!(
            got, expected,
            "case {idx} (offset={off_word:#010x}): got {got}, expected {expected}"
        );
    }
}

/// F-11b (part 1): `image_gather4_l` on `Texture2DArray` (`dim = 5`) must read
/// the four texels from the explicit mip level and array slice, not silently
/// fall back to mip-0 `textureGather`.
#[test]
fn image_gather4_l_2d_array_reads_explicit_mip_and_slice() {
    use windows::Win32::Graphics::Direct3D12::*;

    let mut words = vec![
        s_mov_b32(1, 0x80), // s1 = 0
        s_mov_b32(3, 0x80), // s3 = 0
        0xF40C_0400,
        0xFA00_0000, // 2D array SRV to s[16:23] from s[0:1]
        0xF408_0300,
        0xFA00_0020, // output RawUav to s[12:15] from s[0:1]+32
        0xF408_0601,
        0xFA00_0000, // sampler to s[24:27] from s[2:3]
    ];
    // addr = (u=0.5, v=0.5, slice=1.0, lod=1.0)
    words.extend(v_mov_b32_lit(0, 0.5f32.to_bits()));
    words.extend(v_mov_b32_lit(1, 0.5f32.to_bits()));
    words.extend(v_mov_b32_lit(2, 1.0f32.to_bits()));
    words.extend(v_mov_b32_lit(3, 1.0f32.to_bits()));
    // MIMG image_gather4_l (op=0x44), dim=5 (2D_ARRAY: 5<<3=0x28), dmask=1 (R: 0x100)
    // vdata=v[8:11], vaddr=v[0:3], srsrc=s[16:23], ssamp=s[24:27]
    words.extend([0xF000_0128 | (0x44u32 << 18), 0x00C4_0800]);
    for ch in 0..4u8 {
        words.extend(buffer_store_dword(8 + ch, 12, u16::from(ch) * 4));
    }
    words.push(S_ENDPGM);

    let native = NativeProgram {
        stage: HwStage::Cs,
        wave64: false,
        vgprs: 16,
        layout: vec![
            RootParam {
                root: RootType::Table,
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
            UsedResource {
                kind: ResourceType::Sampler,
                root: RootType::Table,
                table_offset_dwords: 0,
                lower_bound: 0,
                stride: 0,
                dwords: 4,
                user_data: 2,
                slot: 1,
            },
        ],
        io: StageIo::Cs(ComputeIo {
            rsrc2: 3 << 1,
            threads: [1, 1, 1],
        }),
        code: words.into_iter().flat_map(u32::to_le_bytes).collect(),
    };

    let (shader, _) = build_compute_shader(&native).expect("lower");
    validate_dxil(&shader.dxil);

    // 2 slices, 2 mips (4x4 mip 0, 2x2 mip 1), D3D subresource order:
    // slice 0 mip 0 (16 texels = 10.0), slice 0 mip 1 (20,21,22,23),
    // slice 1 mip 0 (16 texels = 11.0), slice 1 mip 1 (30,31,32,33).
    let mut texels = Vec::new();
    texels.extend(std::iter::repeat_n([10.0f32, 0.0, 0.0, 1.0], 16));
    texels.extend([[20.0, 0.0, 0.0, 1.0], [21.0, 0.0, 0.0, 1.0], [22.0, 0.0, 0.0, 1.0], [23.0, 0.0, 0.0, 1.0]]);
    texels.extend(std::iter::repeat_n([11.0f32, 0.0, 0.0, 1.0], 16));
    texels.extend([[30.0, 0.0, 0.0, 1.0], [31.0, 0.0, 0.0, 1.0], [32.0, 0.0, 0.0, 1.0], [33.0, 0.0, 0.0, 1.0]]);

    let sampler = D3D12_SAMPLER_DESC {
        Filter: D3D12_FILTER_MIN_MAG_MIP_POINT,
        AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        MaxLOD: f32::MAX,
        MaxAnisotropy: 1,
        ..Default::default()
    };

    let host = Host::new(true).expect("WARP SM 6.6 device");
    let (root, pso) = host.compute_pipeline(&shader).expect("compute pipeline");
    let out = host
        .dispatch(
            &root,
            &pso,
            &Dispatch {
                roots: vec![(0, Root::Constants(vec![0; shader.user_data_dwords().max(1) as usize]))],
                views: &[View::Texture2DArray(4, 4, 2, 2, &texels), View::RawUav(4)],
                samplers: &[sampler],
                groups: [1, 1, 1],
            },
        )
        .expect("dispatch");

    let got: Vec<f32> = out[0].iter().copied().map(f32::from_bits).collect();
    // Gather order: (u0,v1), (u1,v1), (u1,v0), (u0,v0) on 2x2 mip 1 of slice 1.
    assert_eq!(got, vec![32.0, 33.0, 31.0, 30.0], "got {got:?}");
}

/// F-11b (part 2): `image_gather4_l` on `TextureCube` (`dim = 3`) cannot be
/// faithfully lowered in DXIL (`textureGather` has no LOD, `textureLoad` does
/// not support cubes) and must fail explicitly rather than silently reading mip 0.
#[test]
fn image_gather4_l_cube_is_rejected_not_silently_dropped_to_mip0() {
    let mut words = vec![
        s_mov_b32(1, 0x80),
        s_mov_b32(3, 0x80),
        0xF40C_0400,
        0xFA00_0000, // Cube SRV to s[16:23]
        0xF408_0300,
        0xFA00_0020, // RawUav to s[12:15]
        0xF408_0601,
        0xFA00_0000, // sampler to s[24:27]
    ];
    words.extend(v_mov_b32_lit(0, 1.5f32.to_bits()));
    words.extend(v_mov_b32_lit(1, 1.5f32.to_bits()));
    words.extend(v_mov_b32_lit(2, 0.0f32.to_bits()));
    words.extend(v_mov_b32_lit(3, 1.0f32.to_bits()));
    // MIMG image_gather4_l (op=0x44), dim=3 (CUBE: 3<<3=0x18), dmask=1 (R: 0x100)
    words.extend([0xF000_0118 | (0x44u32 << 18), 0x00C4_0800]);
    words.extend(buffer_store_dword(8, 12, 0));
    words.push(S_ENDPGM);

    let native = NativeProgram {
        stage: HwStage::Cs,
        wave64: false,
        vgprs: 16,
        layout: vec![
            RootParam {
                root: RootType::Table,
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
            UsedResource {
                kind: ResourceType::Sampler,
                root: RootType::Table,
                table_offset_dwords: 0,
                lower_bound: 0,
                stride: 0,
                dwords: 4,
                user_data: 2,
                slot: 1,
            },
        ],
        io: StageIo::Cs(ComputeIo {
            rsrc2: 3 << 1,
            threads: [1, 1, 1],
        }),
        code: words.into_iter().flat_map(u32::to_le_bytes).collect(),
    };

    let err = build_compute_shader(&native)
        .err()
        .expect("image_gather4_l on cube must fail explicitly rather than silently dropping LOD");
    assert!(
        matches!(err, crate::ShaderError::Unsupported { .. }),
        "expected ShaderError::Unsupported, got {err:?}"
    );
}
