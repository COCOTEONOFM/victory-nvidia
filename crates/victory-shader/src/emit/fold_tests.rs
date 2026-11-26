//! Folded waves (`lower::with_folded_waves`): a console wave64 compute program on a host of
//! 32-lane waves, one host wave per console wave, each host lane running console lanes i and
//! i + 32. Lowered folded, validated by `dxil.dll` when present, and run on the host GPU when
//! it takes the program; each result is compared with what the console computes.

use super::host::{Dispatch, Host, Root, View};
use super::{HostShader, lower, validator};
use crate::native::{
    ComputeIo, HwStage, NativeProgram, ResourceType, RootParam, RootType, StageIo, UsedResource,
};
use crate::{io, ir, resource, structure};

const S_ENDPGM: u32 = 0xBF81_0000;
/// `s_and_saveexec_b64 s[12:13], vcc`
const SAVEEXEC: u32 = 0xBE8C_246A;
/// `s_mov_b64 exec, s[12:13]`
const RESTORE: u32 = 0xBEFE_040C;
/// `s_cbranch_execz` (plus the dwords to skip)
const EXECZ: u32 = 0xBF88_0000;

/// A wave64 compute program of 64 threads (one console wave; the thread index in v0) with
/// 4 root constants in s0..s3, a raw UAV's descriptor in s[8:11] and 512 bytes of LDS, then
/// `body`.
fn native(body: &[u32]) -> NativeProgram {
    native_in(body, [64, 1, 1], 5 << 1 | 1 << 15)
}

/// [`native`] with thread groups of `threads` and COMPUTE_PGM_RSRC2 `rsrc2`.
fn native_in(body: &[u32], threads: [u32; 3], rsrc2: u32) -> NativeProgram {
    let mut words = vec![
        0xBE85_0380, // s_mov_b32 s5, 0
        0x3D << 26 | 0x02 << 18 | 8 << 6 | 2,
        125 << 25, // s_load_dwordx4 s[8:11], s[4:5], 0
    ];
    words.extend_from_slice(body);
    words.push(S_ENDPGM);
    NativeProgram {
        stage: HwStage::Cs,
        wave64: true,
        vgprs: 16,
        layout: vec![
            RootParam {
                root: RootType::Constants,
                table_offset_dwords: 0,
                sgprs: 4,
                base_register: 0,
                user_data: 0,
                slot: 0,
            },
            RootParam {
                root: RootType::Table,
                table_offset_dwords: 0,
                sgprs: 1,
                base_register: 0,
                user_data: 4,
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
            user_data: 4,
            slot: 1,
        }],
        io: StageIo::Cs(ComputeIo {
            // (`native`: 5 user SGPRs, s0..s4; 512 bytes of LDS)
            rsrc2,
            threads,
        }),
        code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
    }
}

fn shader_of(l: lower::Lowered, res: resource::Resources) -> HostShader {
    HostShader {
        stage: HwStage::Cs,
        dxil: l.dxil,
        user_data: l.user_data,
        samplers: l.samplers,
        static_samplers: Vec::new(),
        root_cbvs: l.root_cbvs,
        root_srvs: l.root_srvs,
        root_uavs: l.root_uavs,
        root_indexed_views: res.root_indexed_views,
    }
}

/// The wave size `native` requires of a host of 32-lane waves without folding.
fn unfolded_wave(native: &NativeProgram) -> Option<u32> {
    let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
    let st = structure::structure(&p).expect("structure");
    let res = resource::track(&p, &native.layout, native.stage, Some(&st)).expect("resource::track");
    let io = io::raise(&p, native).expect("io::raise");
    let was = lower::TEST_HOST_WAVE.replace(Some(32));
    let l = lower::lower(&lower::Parts {
        native,
        p: &p,
        st: &st,
        io: &io,
        res: &res,
        inputs: Vec::new(),
        outputs: Vec::new(),
        prims: Vec::new(),
        mesh_stride: 0,
    });
    lower::TEST_HOST_WAVE.set(was);
    l.expect("lower").wave_size
}

/// `native` lowered folded for a host of 32-lane waves (as `emit::fold` does it), validated.
fn folded(native: &NativeProgram) -> HostShader {
    let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
    let st = lower::fold_form(native, &p).expect("a form to fold");
    assert!(st.exits.iter().enumerate().all(|(b, e)| match *e {
        structure::LaneExit::Branch { when, .. } => {
            st.wide.contains(&b) || st.bools.support(when).iter().all(|a| matches!(a, structure::Atom::Uniform(_)))
        }
        _ => true,
    }), "every lane branch wave-wide");
    let res = resource::track(&p, &native.layout, native.stage, Some(&st)).expect("resource::track");
    let io = io::raise(&p, native).expect("io::raise");
    let was = lower::TEST_HOST_WAVE.replace(Some(32));
    let l = lower::with_folded_waves(|| {
        lower::lower_counted(
            &lower::Parts {
                native,
                p: &p,
                st: &st,
                io: &io,
                res: &res,
                inputs: Vec::new(),
                outputs: Vec::new(),
                prims: Vec::new(),
                mesh_stride: 0,
            },
            false,
        )
    });
    lower::TEST_HOST_WAVE.set(was);
    let l = l.expect("lower folded");
    assert_eq!(l.wave_size, Some(32), "a folded program runs in waves of 32");
    let shader = shader_of(l, res);
    if let Ok(mut v) = validator::Validator::load(validator::Validator::default_path().as_deref()) {
        let mut copy = shader.dxil.clone();
        v.validate(&mut copy).expect("DXIL validation failed");
    }
    shader
}

/// The UAV's first `dwords` dwords after `shader` ran (one group) with root constants
/// `constants`; none without a hardware device that takes it.
fn run(host: &Host, shader: &HostShader, constants: &[u32], dwords: u32) -> Option<Vec<u32>> {
    let out = run_with(host, shader, constants, &[View::RawUav(dwords)], &[])?;
    Some(out[0][..dwords as usize].to_vec())
}

/// [`run`] with `views` in the heap (tables start at index 0) and `samplers`: every view's
/// dwords.
fn run_with(
    host: &Host,
    shader: &HostShader,
    constants: &[u32],
    views: &[View],
    samplers: &[windows::Win32::Graphics::Direct3D12::D3D12_SAMPLER_DESC],
) -> Option<Vec<Vec<u32>>> {
    let (root, pso) = match host.compute_pipeline(shader) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("the hardware device does not take this program: {e}; not run");
            return None;
        }
    };
    let mut ud = vec![0u32; shader.user_data_dwords().max(1) as usize];
    for u in &shader.user_data {
        if u.root == RootType::Constants {
            ud[u.index as usize] = constants.get(u.dword as usize).copied().unwrap_or(0);
        }
    }
    let out = host
        .dispatch(
            &root,
            &pso,
            &Dispatch {
                roots: vec![(0, Root::Constants(ud))],
                views,
                samplers,
                groups: [1, 1, 1],
            },
        )
        .unwrap_or_else(|e| panic!("dispatch failed: {e}"));
    Some(out)
}

/// The hardware device, if there is one (tests run one at a time on it).
fn device() -> Option<Host> {
    match Host::new(false) {
        Ok(h) => Some(h),
        Err(_) => {
            eprintln!("no SM 6.6 hardware device; not run");
            None
        }
    }
}

/// Every lane writes 7 to LDS dword t; inside `if (t < s0)` each lane writes t + 100 there,
/// then reads dword t ^ 33 (the other half, a neighbouring lane) and stores it to dword t of
/// the UAV, with no barrier: the console's lanes run in step, so a lane sees what any lane
/// inside the branch wrote. Two host waves of 32 cannot order those accesses inside the
/// branch (today's form keeps 64-lane waves, which NVIDIA refuses); folded, one host wave
/// does.
#[test]
fn an_lds_write_read_by_another_lane_in_a_lane_branch_holds_folded() {
    let words = [
        0x3402_0082, // v_lshlrev_b32 v1, 2, v0
        0x7E0A_0287, // v_mov_b32 v5, 7
        0xD834_0000,
        0x0000_0501, // ds_write_b32 v1, v5
        0x7D88_0000, // v_cmp_gt_u32 vcc, s0, v0
        SAVEEXEC,
        EXECZ | 10, // to the restore of EXEC
        0x4A04_00FF,
        100, // v_add_nc_u32 v2, 100, v0
        0xD834_0000,
        0x0000_0201, // ds_write_b32 v1, v2
        0x3A06_00A1, // v_xor_b32 v3, 33, v0
        0x3406_0682, // v_lshlrev_b32 v3, 2, v3
        0xD8D8_0000,
        0x0400_0003, // ds_read_b32 v4, v3
        0xE070_1000,
        0x8002_0401, // buffer_store_dword v4, v1, s[8:11], 0 offen
        RESTORE,
    ];
    let native = native(&words);
    assert_eq!(unfolded_wave(&native), Some(64), "kept in 64-lane waves without folding");
    let shader = folded(&native);
    let _one = super::valu_tests::ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let Some(host) = device() else { return };
    for below in [64u32, 40, 33, 32, 20, 1, 0] {
        let Some(out) = run(&host, &shader, &[below], 64) else { return };
        let console: Vec<u32> = (0..64u32)
            .map(|t| match t ^ 33 {
                _ if t >= below => 0,
                p if p < below => p + 100,
                _ => 7,
            })
            .collect();
        assert_eq!(out, console, "{below} lanes in the branch");
    }
    eprintln!("ran on the hardware device: the console's LDS order in every case");
}

/// `v_readlane_b32` at a lane in either half (s0), and `v_readfirstlane_b32` inside
/// `if (t >= s1)`, whose first lane may be in either half. Lane t holds 3 t + 1.
#[test]
fn lane_reads_cross_the_halves_folded() {
    let words = [
        0x3402_0081, // v_lshlrev_b32 v1, 1, v0
        0x4A02_0300, // v_add_nc_u32 v1, v0, v1
        0x4A02_0281, // v_add_nc_u32 v1, 1, v1
        0x3408_0082, // v_lshlrev_b32 v4, 2, v0
        0x4A0A_08FF,
        256, // v_add_nc_u32 v5, 256, v4
        0xD760_0006,
        0x0000_0101, // v_readlane_b32 s6, v1, s0
        0x7E04_0206, // v_mov_b32 v2, s6
        0xE070_1000,
        0x8002_0204, // buffer_store_dword v2, v4, s[8:11], 0 offen
        0x7D86_0001, // v_cmp_le_u32 vcc, s1, v0
        SAVEEXEC,
        EXECZ | 4,
        0x7E0E_0501, // v_readfirstlane_b32 s7, v1
        0x7E06_0207, // v_mov_b32 v3, s7
        0xE070_1000,
        0x8002_0305, // buffer_store_dword v3, v5, s[8:11], 0 offen
        RESTORE,
    ];
    let native = native(&words);
    let shader = folded(&native);
    let _one = super::valu_tests::ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let Some(host) = device() else { return };
    for (lane, from) in [(0u32, 0u32), (5, 10), (31, 31), (32, 32), (45, 40), (63, 63), (33, 64), (70, 1)] {
        let Some(out) = run(&host, &shader, &[lane, from], 128) else { return };
        let mut console = vec![3 * (lane & 63) + 1; 64];
        console.extend((0..64u32).map(|t| if t >= from { 3 * from + 1 } else { 0 }));
        assert_eq!(out, console, "lane {lane}, first lane from {from}");
    }
    eprintln!("ran on the hardware device: lane reads of either half");
}

/// `v_mbcnt` of all lanes (the console lane, 0..63) and of a mask (the even lanes below).
#[test]
fn mbcnt_counts_the_console_lanes_folded() {
    let words = [
        0xD765_0001,
        0x0001_00C1, // v_mbcnt_lo_u32_b32 v1, -1, 0
        0xD766_0001,
        0x0002_02C1, // v_mbcnt_hi_u32_b32 v1, -1, v1
        0x3606_0081, // v_and_b32 v3, 1, v0
        0x7D84_0680, // v_cmp_eq_u32 vcc, 0, v3
        0xD765_0004,
        0x0001_006A, // v_mbcnt_lo_u32_b32 v4, vcc_lo, 0
        0xD766_0004,
        0x0002_086B, // v_mbcnt_hi_u32_b32 v4, vcc_hi, v4
        0x340A_0082, // v_lshlrev_b32 v5, 2, v0
        0x3402_0288, // v_lshlrev_b32 v1, 8, v1
        0x3802_0901, // v_or_b32 v1, v1, v4
        0xE070_1000,
        0x8002_0105, // buffer_store_dword v1, v5, s[8:11], 0 offen
    ];
    let native = native(&words);
    let shader = folded(&native);
    let _one = super::valu_tests::ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let Some(host) = device() else { return };
    let Some(out) = run(&host, &shader, &[], 64) else { return };
    let console: Vec<u32> = (0..64u32).map(|t| t << 8 | t.div_ceil(2)).collect();
    assert_eq!(out, console);
    eprintln!("ran on the hardware device: v_mbcnt of the console's lanes");
}

/// A compare's lane mask read as data: its two dwords (`v_mov_b32` of vcc_lo and vcc_hi)
/// and its bit count (`s_bcnt1_i32_b64`), the lanes below s0 set.
#[test]
fn a_ballot_read_as_data_has_both_halves_folded() {
    let words = [
        0x7D88_0000, // v_cmp_gt_u32 vcc, s0, v0
        0x340A_0082, // v_lshlrev_b32 v5, 2, v0
        0x7E04_026A, // v_mov_b32 v2, vcc_lo
        0x7E06_026B, // v_mov_b32 v3, vcc_hi
        0xBE86_106A, // s_bcnt1_i32_b64 s6, vcc
        0x7E08_0206, // v_mov_b32 v4, s6
        0xE070_1000,
        0x8002_0205, // buffer_store_dword v2, v5, s[8:11], 0 offen
        0xE070_1100,
        0x8002_0305, // buffer_store_dword v3, v5, s[8:11], 0 offen offset:256
        0xE070_1200,
        0x8002_0405, // buffer_store_dword v4, v5, s[8:11], 0 offen offset:512
    ];
    let native = native(&words);
    let shader = folded(&native);
    let _one = super::valu_tests::ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let Some(host) = device() else { return };
    for below in [0u32, 1, 31, 32, 33, 63, 64] {
        let Some(out) = run(&host, &shader, &[below], 192) else { return };
        let mask: u64 = if below >= 64 { u64::MAX } else { (1u64 << below) - 1 };
        let mut console = vec![mask as u32; 64];
        console.extend(vec![(mask >> 32) as u32; 64]);
        console.extend(vec![below.min(64); 64]);
        assert_eq!(out, console, "the lanes below {below}");
    }
    eprintln!("ran on the hardware device: a ballot of both halves");
}

/// Lane t holds 3 t + 1. DPP `row_shr:1` and `ds_swizzle` (lane xor 1) stay within their
/// half; `ds_bpermute` inside `if (t < s0)` reads lane 63 - t, in the other half (0 from a
/// lane outside EXEC).
#[test]
fn dpp_swizzle_and_bpermute_read_the_consoles_lanes_folded() {
    let words = [
        0x3402_0081, // v_lshlrev_b32 v1, 1, v0
        0x4A02_0300, // v_add_nc_u32 v1, v0, v1
        0x4A02_0281, // v_add_nc_u32 v1, 1, v1
        0x3408_0082, // v_lshlrev_b32 v4, 2, v0
        0x7E04_02FF,
        999, // v_mov_b32 v2, 999
        0x7E04_02FA,
        0xFF01_1101, // v_mov_b32_dpp v2, v1 row_shr:1
        0xD8D4_041F,
        0x0300_0001, // ds_swizzle_b32 v3, v1 offset:swizzle(BITMASK_PERM xor 1)
        0xE070_1000,
        0x8002_0204, // buffer_store_dword v2, v4, s[8:11], 0 offen
        0xE070_1100,
        0x8002_0304, // buffer_store_dword v3, v4, s[8:11], 0 offen offset:256
        0x4C0C_00BF, // v_sub_nc_u32 v6, 63, v0
        0x340C_0C82, // v_lshlrev_b32 v6, 2, v6
        0x7E0A_0280, // v_mov_b32 v5, 0
        0x7D88_0000, // v_cmp_gt_u32 vcc, s0, v0
        SAVEEXEC,
        EXECZ | 2,
        0xDACC_0000,
        0x0500_0106, // ds_bpermute_b32 v5, v6, v1
        RESTORE,
        0xE070_1200,
        0x8002_0504, // buffer_store_dword v5, v4, s[8:11], 0 offen offset:512
    ];
    let native = native(&words);
    let shader = folded(&native);
    let _one = super::valu_tests::ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let Some(host) = device() else { return };
    let lane = |t: u32| 3 * t + 1;
    for below in [64u32, 40, 32, 10, 0] {
        let Some(out) = run(&host, &shader, &[below], 192) else { return };
        let mut console: Vec<u32> = (0..64u32).map(|t| if t & 15 >= 1 { lane(t - 1) } else { 999 }).collect();
        console.extend((0..64u32).map(|t| lane(t ^ 1)));
        console.extend((0..64u32).map(|t| match 63 - t {
            _ if t >= below => 0,
            s if s < below => lane(s),
            _ => 0,
        }));
        assert_eq!(out, console, "the lanes below {below} permute");
    }
    eprintln!("ran on the hardware device: DPP, swizzle and permute of the console's lanes");
}

/// What folding does not cover stays as it was: a forward permute.
#[test]
fn a_forward_permute_is_not_folded() {
    let words = [
        0x3402_0082, // v_lshlrev_b32 v1, 2, v0
        0xDAC8_0000,
        0x0200_0001, // ds_permute_b32 v2, v1, v0
        0xE070_1000,
        0x8002_0201, // buffer_store_dword v2, v1, s[8:11], 0 offen
    ];
    let native = native(&words);
    let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
    assert!(p.blocks.iter().flat_map(|b| &b.insts).any(|i| i.name() == "ds_permute_b32"));
    assert!(lower::fold_form(&native, &p).is_err());
}

/// Thread t holds the bit `1 << (t >> 1)`; the threads below s0 OR theirs over the wave
/// (`WaveActiveBitOr`, a whole-wave section) inside `if (t < s0)` and store it.
#[test]
fn a_wave_or_inside_a_lane_branch_is_both_halves_folded() {
    let mut words = vec![
        0x7E0A_0281, // v_mov_b32 v5, 1
        0x2C0C_0081, // v_lshrrev_b32 v6, 1, v0
        0x340E_0B06, // v_lshlrev_b32 v7, v6, v5
        0x7D88_0000, // v_cmp_gt_u32 vcc, s0, v0
        SAVEEXEC,
        EXECZ | 23,
    ];
    words.extend_from_slice(&super::wave::WAVE_OR_V7_TO_S7);
    words.extend_from_slice(&[
        0x7E00_0207, // v_mov_b32 v0, s7
        0x38 << 26 | 0x1C << 18,
        0x80 << 24 | 2 << 16, // buffer_store_dword v0, off, s[8:11], 0
        RESTORE,
    ]);
    let native = native(&words);
    let shader = folded(&native);
    let _one = super::valu_tests::ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let Some(host) = device() else { return };
    for (below, expected) in [(64u32, u32::MAX), (40, 0x000F_FFFF), (33, 0x0001_FFFF), (32, 0xFFFF), (10, 0x1F), (1, 1)] {
        let Some(out) = run(&host, &shader, &[below], 1) else { return };
        assert_eq!(out[0], expected, "{below} threads in the branch");
    }
    eprintln!("ran on the hardware device: the OR over both halves");
}

/// `WaveActiveSum` of 16-bit floats: thread t holds 0x3C00 + 37 t; every addition rounds, so
/// only the console's tree (pairs of lanes, then pairs of those, ... then the two halves)
/// gives its sum bit for bit.
#[test]
fn a_sum_of_halves_is_the_consoles_tree_folded() {
    let mut words = vec![
        0x340C_0085, // v_lshlrev_b32 v6, 5, v0
        0x340E_0082, // v_lshlrev_b32 v7, 2, v0
        0x4A0E_0F06, // v_add_nc_u32 v7, v6, v7
        0x4A0E_0F00, // v_add_nc_u32 v7, v0, v7
        0x4A0E_0EFF,
        0x0000_3C00, // v_add_nc_u32 v7, 0x3c00, v7
    ];
    // (the wave OR's words with v_add_f16 for v_or_b32: opcode 50 for 28)
    words.extend(super::wave::WAVE_OR_V7_TO_S7.iter().map(|&w| if w >> 25 == 28 { w & 0x01FF_FFFF | 50 << 25 } else { w }));
    words.extend_from_slice(&[
        0x7E00_0207, // v_mov_b32 v0, s7
        0x38 << 26 | 0x1C << 18,
        0x80 << 24 | 2 << 16, // buffer_store_dword v0, off, s[8:11], 0
    ]);
    let native = native(&words);
    let shader = folded(&native);
    let wide = |h: u16| f32::from_bits((u32::from(h >> 10) + 112) << 23 | u32::from(h & 0x3FF) << 13);
    let narrow = |f: f32| {
        let b = f.to_bits();
        let h = ((b >> 23) - 112) << 10 | (b >> 13 & 0x3FF);
        let rest = b & 0x1FFF;
        (h + u32::from(rest > 0x1000 || rest == 0x1000 && h & 1 == 1)) as u16
    };
    let add = |a: u16, b: u16| narrow(wide(a) + wide(b));
    let mut tree: Vec<u16> = (0..64u16).map(|t| 0x3C00 + 37 * t).collect();
    while tree.len() > 1 {
        tree = tree.chunks(2).map(|c| add(c[0], c[1])).collect();
    }
    let _one = super::valu_tests::ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let Some(host) = device() else { return };
    let Some(out) = run(&host, &shader, &[], 1) else { return };
    // (the high half is lane 0's term's: zero)
    assert_eq!(out[0], u32::from(tree[0]), "the console's tree {:#x}", tree[0]);
    eprintln!("ran on the hardware device: the console's tree of 16-bit sums");
}

/// `WavePrefixSum(t)` (exclusive) as the console compiler expands it in wave64 (a whole-wave
/// section of DPP row shifts and `v_readlane` steps under constant EXEC masks, the same
/// sequence as `wave::tests`), inside `if (t < s3)`: each lane stores the sum of the lanes
/// below it that are in the branch.
#[test]
fn a_prefix_sum_crosses_the_halves_folded() {
    const EXEC: u8 = 126;
    let sop1 = |sdst: u8, op: u8, ssrc0: u8| 0xBE80_0000 | u32::from(sdst) << 16 | u32::from(op) << 8 | u32::from(ssrc0);
    let vop1 = |vdst: u8, op: u8, src0: u16| (0x3F << 25) | u32::from(vdst) << 17 | u32::from(op) << 9 | (u32::from(src0) & 0x1FF);
    let vop2 = |vdst: u8, op: u8, src0: u16, vsrc1: u8| {
        u32::from(op) << 25 | u32::from(vdst) << 17 | u32::from(vsrc1) << 9 | (u32::from(src0) & 0x1FF)
    };
    let dpp16 = |vsrc0: u8, ctrl: u16| 0xFF00_0000 | u32::from(ctrl) << 8 | u32::from(vsrc0);
    let vop3 = |vdst: u8, op: u16, src0: u16, src1: u16| {
        [0xD400_0000 | u32::from(op) << 16 | u32::from(vdst), (u32::from(src0) & 0x1FF) | (u32::from(src1) & 0x1FF) << 9]
    };
    let mut s = Vec::new();
    s.push(sop1(0, 0x25, 193)); // s_or_saveexec_b64 s[0:1], -1
    s.extend(vop3(1, 0x101, 128, 256)); // v_cndmask_b32 v1, 0, v0, s[0:1]
    for shift in [1u16, 2, 4, 8] {
        s.push(vop2(1, 0x25, 0xFA, 1)); // v_add_nc_u32_dpp v1, v1, v1 row_shr:shift
        s.push(dpp16(1, 0x110 + shift));
    }
    for (lane, lo, hi) in [(15u16, 0xFFFF_0000u32, 0u32), (31, 0, 0xFFFF), (47, 0, 0xFFFF_0000)] {
        s.extend(vop3(2, 0x360, 257, 128 + lane)); // v_readlane_b32 s2, v1, lane
        s.extend([sop1(EXEC, 0x03, 255), lo, sop1(EXEC + 1, 0x03, 255), hi]); // exec = hi:lo
        s.push(vop2(1, 0x25, 2, 1)); // v_add_nc_u32 v1, s2, v1
    }
    s.push(sop1(EXEC, 0x04, 193)); // s_mov_b64 exec, -1
    s.push(vop1(3, 0x01, 257)); // v_mov_b32 v3, v1
    s.push(vop1(3, 0x01, 0xFA)); // v_mov_b32_dpp v3, v1 row_shr:1
    s.push(dpp16(1, 0x111));
    for (lane, lo, hi) in [(15u16, 0x0001_0000u32, 0u32), (31, 0, 1), (47, 0, 0x0001_0000)] {
        s.extend(vop3(2, 0x360, 257, 128 + lane)); // v_readlane_b32 s2, v1, lane
        s.extend([sop1(EXEC, 0x03, 255), lo, sop1(EXEC + 1, 0x03, 255), hi]);
        s.push(vop1(3, 0x01, 2)); // v_mov_b32 v3, s2
    }
    s.push(sop1(EXEC, 0x04, 193)); // s_mov_b64 exec, -1
    s.push(vop1(2, 0x01, 128)); // v_mov_b32 v2, 0
    s.push(sop1(EXEC, 0x04, 194)); // s_mov_b64 exec, -2
    s.push(vop1(2, 0x01, 259)); // v_mov_b32 v2, v3
    s.push(sop1(EXEC, 0x04, 0)); // s_mov_b64 exec, s[0:1]
    let mut words = vec![
        0x3410_0082, // v_lshlrev_b32 v8, 2, v0
        0x7D88_0003, // v_cmp_gt_u32 vcc, s3, v0
        SAVEEXEC,
        EXECZ | (s.len() as u32 + 2),
    ];
    words.extend(&s);
    words.extend([
        0xE070_1000,
        0x8002_0208, // buffer_store_dword v2, v8, s[8:11], 0 offen
        RESTORE,
    ]);
    let native = native(&words);
    let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
    assert!(
        (0..p.blocks.len()).any(|b| super::wave::sections(&p, b).values().any(|sec| sec
            .shapes
            .values()
            .any(|sh| matches!(sh, super::wave::Shape::Prefix(..))))),
        "the section is a prefix sum"
    );
    let shader = folded(&native);
    let _one = super::valu_tests::ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let Some(host) = device() else { return };
    for below in [64u32, 40, 33, 32, 20, 1] {
        let Some(out) = run(&host, &shader, &[0, 0, 0, below], 64) else { return };
        let console: Vec<u32> = (0..64u32).map(|t| if t < below { t * t.saturating_sub(1) / 2 } else { 0 }).collect();
        assert_eq!(out, console, "the lanes below {below}");
    }
    eprintln!("ran on the hardware device: the prefix sum over both halves");
}

/// The console compiler's waterfall over a per-lane descriptor (`resource::tests`'
/// `WATERFALL_INDEXED_WAVE32` in wave64): each lane holds its table entry's byte offset
/// (((lane ^ lane >> 5) & 1) * 32: lanes i and i + 32 differ), the loop reads the first lane's, narrows EXEC to the lanes with the same
/// (`v_cmpx_eq_u32`), loads that entry with `s_load_dwordx8` and samples. Folded, the
/// first-lane offset is each lane's own, per half, and so are the scalar load and the image.
#[test]
fn a_waterfall_samples_each_lanes_own_texture_folded() {
    use windows::Win32::Graphics::Direct3D12::*;
    let words = [
        0xBE84_0300, // s_mov_b32 s4, s0
        0xBE85_0380, // s_mov_b32 s5, 0
        0xBE86_0301, // s_mov_b32 s6, s1
        0xBE87_0380, // s_mov_b32 s7, 0
        0xF408_0203,
        0xFA00_0000, // s_load_dwordx4 s[8:11], s[6:7], 0x0
        0xF408_0A02,
        0xFA00_0040, // s_load_dwordx4 s[40:43], s[4:5], 0x40
        0x7E04_0D00, // v_cvt_f32_u32 v2, v0
        0x7E06_0302, // v_mov_b32 v3, v2
        0x3420_0082, // v_lshlrev_b32 v16, 2, v0
        0x2C12_0085, // v_lshrrev_b32 v9, 5, v0
        0x3A12_0109, // v_xor_b32 v9, v9, v0
        0x360E_1281, // v_and_b32 v7, 1, v9: entry (lane ^ lane >> 5) & 1, unlike in each half
        0x340E_0E85, // v_lshlrev_b32 v7, 5, v7
        0xBF8C_C07F, // s_waitcnt lgkmcnt(0)
        0xBE98_047E, // s_mov_b64 s[24:25], exec
        0xBE96_047E, // s_mov_b64 s[22:23], exec
        0x7E28_0507, // loop: v_readfirstlane_b32 s20, v7
        0x7DA4_0E14, // v_cmpx_eq_u32 exec, s20, v7
        0xF40C_0302,
        0x2800_0000, // s_load_dwordx8 s[12:19], s[4:5], s20
        0xBF8C_C07F, // s_waitcnt lgkmcnt(0)
        0xF09C_0F08,
        0x0043_0C02, // image_sample_lz v[12:15], v[2:3], s[12:19], s[8:11] dmask:0xf dim:SQ_RSRC_IMG_2D
        0xBF8C_3F70, // s_waitcnt vmcnt(0)
        0xBE96_3A16, // s_andn2_wrexec_b64 s[22:23], s[22:23]
        0xBF89_FFF6, // s_cbranch_execnz loop
        0xBEFE_0418, // s_mov_b64 exec, s[24:25]
        0xE070_1000,
        0x800A_0C10, // buffer_store_dword v12, v16, s[40:43], 0 offen
        S_ENDPGM,
    ];
    let table = |user_data: u8| RootParam {
        root: RootType::Table,
        table_offset_dwords: 0,
        sgprs: 1,
        base_register: 0,
        user_data,
        slot: user_data,
    };
    let range = |kind, table_offset_dwords, dwords, user_data| UsedResource {
        kind,
        root: RootType::Table,
        table_offset_dwords,
        lower_bound: 0,
        stride: 0,
        dwords,
        user_data,
        slot: user_data,
    };
    let native = NativeProgram {
        stage: HwStage::Cs,
        wave64: true,
        vgprs: 32,
        layout: vec![table(0), table(1)],
        used: vec![
            range(ResourceType::Srv, 0, 8, 0),
            range(ResourceType::Uav, 16, 4, 0),
            range(ResourceType::Sampler, 0, 4, 1),
        ],
        io: StageIo::Cs(ComputeIo {
            rsrc2: 2 << 1,
            threads: [64, 1, 1],
        }),
        code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
    };
    let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
    let st = structure::structure(&p).expect("structure");
    let res = resource::track(&p, &native.layout, native.stage, Some(&st)).expect("track");
    assert_eq!(res.waterfall.reads.len(), 1, "a waterfall");
    let shader = folded(&native);
    let samplers = [D3D12_SAMPLER_DESC {
        Filter: D3D12_FILTER_MIN_MAG_MIP_POINT,
        AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        MaxAnisotropy: 1,
        MaxLOD: f32::MAX,
        ..Default::default()
    }];
    let first = [[1.0f32, 0.0, 0.0, 1.0]];
    let second = [[2.0f32, 0.0, 0.0, 1.0]];
    let views = [View::Texture(1, 1, &first), View::Texture(1, 1, &second), View::RawUav(64)];
    let _one = super::valu_tests::ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let Some(host) = device() else { return };
    let Some(out) = run_with(&host, &shader, &[], &views, &samplers) else { return };
    let red: Vec<f32> = out[0][..64].iter().map(|&w| f32::from_bits(w)).collect();
    let console: Vec<f32> = (0..64).map(|l| [1.0, 2.0][(l ^ l >> 5) & 1]).collect();
    assert_eq!(red, console);
    eprintln!("ran on the hardware device: each lane's own texture in a folded waterfall");
}

/// Groups of several console waves (128 threads as 16 x 8, 1024 as 32 x 32): every thread
/// writes LDS dword t (its flat index), the group meets (`s_barrier`), each reads dword
/// group - 1 - t (a thread of another console wave) and stores it with its console lane
/// (`v_mbcnt`) in the high half. Folded, a host wave runs one whole console wave (64
/// consecutive flat indices), and the barrier still orders the console waves. With all of
/// the host's 32 KiB of LDS taken, waves are relabelled by their first thread index.
#[test]
fn groups_of_several_console_waves_fold() {
    // (the last with all 32 KiB of LDS, no room for the relabelling's counter)
    for (dims, shift, lds) in [([16u32, 8, 1], 4u32, 512u32), ([32, 32, 1], 5, 4096), ([32, 32, 1], 5, 32768)] {
        let group = dims.iter().product::<u32>();
        let words = [
            0x3404_0280 | (128 + shift), // v_lshlrev_b32 v2, shift, v1
            0x4A04_0500, // v_add_nc_u32 v2, v0, v2
            0x3406_0482, // v_lshlrev_b32 v3, 2, v2
            0x4A08_04FF,
            1000, // v_add_nc_u32 v4, 1000, v2
            0xD834_0000,
            0x0000_0403, // ds_write_b32 v3, v4
            0xBF8A_0000, // s_barrier
            0x4C0A_04FF,
            group - 1, // v_sub_nc_u32 v5, group - 1, v2
            0x340A_0A82, // v_lshlrev_b32 v5, 2, v5
            0xD8D8_0000,
            0x0600_0005, // ds_read_b32 v6, v5
            0xD765_0007,
            0x0001_00C1, // v_mbcnt_lo_u32_b32 v7, -1, 0
            0xD766_0007,
            0x0002_0EC1, // v_mbcnt_hi_u32_b32 v7, -1, v7
            0x340E_0E90, // v_lshlrev_b32 v7, 16, v7
            0x380C_0F06, // v_or_b32 v6, v6, v7
            0xE070_1000,
            0x8002_0603, // buffer_store_dword v6, v3, s[8:11], 0 offen
        ];
        // 5 user SGPRs, thread ids x and y (v0, v1), `lds` bytes of LDS
        let rsrc2 = 5 << 1 | 1 << 11 | (lds / 512) << 15;
        let native = native_in(&words, dims, rsrc2);
        let shader = folded(&native);
        let _one = super::valu_tests::ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let Some(host) = device() else { return };
        let Some(out) = run(&host, &shader, &[], group) else { return };
        let console: Vec<u32> = (0..group).map(|t| (group - 1 - t + 1000) | (t & 63) << 16).collect();
        assert_eq!(out, console, "a group of {dims:?}, {lds} bytes of LDS");
    }
    eprintln!("ran on the hardware device: groups of 2 and 16 console waves");
}

/// A survey, not run by default: every compute container (`*.compute.cdxil`, `compute-*.dxbc`) in the folder
/// `VICTORY_FOLD_SURVEY` names is translated for a host of 32-lane waves with folding on and
/// `VICTORY_WAVE_WHY` lines on (`WAVE64-FOLDED` / `WAVE64-FOLDED-NOT`, named by file);
/// `cargo test -p victory-shader --release fold_survey -- --ignored --nocapture`.
#[test]
#[ignore]
fn fold_survey() {
    let Some(dir) = std::env::var_os("VICTORY_FOLD_SURVEY") else {
        eprintln!("VICTORY_FOLD_SURVEY names no folder");
        return;
    };
    // SAFETY: the survey runs alone (ignored by default), before any thread reads it.
    unsafe { std::env::set_var("VICTORY_WAVE_WHY", "1") };
    let host = lower::TEST_HOST_WAVE.replace(Some(32));
    let fold = lower::TEST_FOLDED_WAVES.replace(Some(true));
    let mut names: Vec<_> = std::fs::read_dir(dir)
        .expect("the survey folder")
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            let n = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
            n.ends_with(".compute.cdxil") || n.starts_with("compute-") && n.ends_with(".dxbc")
        })
        .collect();
    names.sort();
    let mut validator = validator::Validator::load(validator::Validator::default_path().as_deref()).ok();
    let device = Host::new(false).ok();
    let (mut ok, mut failed, mut folded, mut bad) = (0, 0, 0, 0);
    for path in &names {
        let bytes = std::fs::read(path).expect("a container");
        let name = path.file_name().unwrap_or_default().to_string_lossy().replace(".compute.cdxil", "").replace("compute-", "").replace(".dxbc", "");
        match lower::with_shader_label(&name, || super::translate(&bytes)) {
            Ok(shader) => {
                ok += 1;
                // folded where it differs from the translation without folding: validated,
                // and made into a pipeline by the hardware device
                lower::TEST_FOLDED_WAVES.set(Some(false));
                let plain = super::translate(&bytes).ok();
                lower::TEST_FOLDED_WAVES.set(Some(true));
                if plain.is_some_and(|s| s.dxil != shader.dxil) {
                    folded += 1;
                    let valid = validator.as_mut().is_none_or(|v| match v.validate(&mut shader.dxil.clone()) {
                        Ok(_) => true,
                        Err(e) => {
                            eprintln!("SURVEY-INVALID {name}: {e}");
                            false
                        }
                    });
                    let made = device.as_ref().is_none_or(|h| h.compute_pipeline(&shader).is_ok());
                    if !valid || !made {
                        bad += 1;
                    }
                    eprintln!("SURVEY-FOLDED {name}: valid {valid}, pipeline {made}");
                }
            }
            Err(e) => {
                failed += 1;
                eprintln!("SURVEY-FAILED {name}: {e}");
            }
        }
    }
    lower::TEST_HOST_WAVE.set(host);
    lower::TEST_FOLDED_WAVES.set(fold);
    eprintln!("SURVEY {} compute containers: {ok} translated, {failed} not; {folded} folded, {bad} of them invalid or refused", names.len());
}
/// `native` lowered for a host of `host` lanes with the branches closing `wide` taken by the
/// whole wave (none: the per-lane form), not folded; validated.
fn unfolded(native: &NativeProgram, wide: &std::collections::HashSet<usize>, host: u32) -> Result<HostShader, crate::ShaderError> {
    let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
    let st = structure::structure_wide(&p, wide).expect("structure");
    let res = resource::track(&p, &native.layout, native.stage, Some(&st)).expect("resource::track");
    let io = io::raise(&p, native).expect("io::raise");
    let was = lower::TEST_HOST_WAVE.replace(Some(host));
    let l = lower::lower(&lower::Parts {
        native,
        p: &p,
        st: &st,
        io: &io,
        res: &res,
        inputs: Vec::new(),
        outputs: Vec::new(),
        prims: Vec::new(),
        mesh_stride: 0,
    });
    lower::TEST_HOST_WAVE.set(was);
    let shader = shader_of(l?, res);
    if let Ok(mut v) = validator::Validator::load(validator::Validator::default_path().as_deref()) {
        let mut copy = shader.dxil.clone();
        v.validate(&mut copy).expect("DXIL validation failed");
    }
    Ok(shader)
}

/// `v_readfirstlane_b32` of 3 t + 1 where EXEC holds the lanes t >= s1, in the forms a
/// translation takes; the console's value is the lowest lane's in EXEC, and with none in
/// EXEC lane 0's (the ISA). `branch`: inside `if (t >= s1)` (an `s_cbranch_execz` around
/// it), the lanes in EXEC storing what they read; else under the narrowed EXEC with no
/// branch, and every lane stores the SGPR after EXEC is restored.
fn first_lane_program(branch: bool, wave64: bool) -> NativeProgram {
    let mut words = vec![
        0x3402_0081, // v_lshlrev_b32 v1, 1, v0
        0x4A02_0300, // v_add_nc_u32 v1, v0, v1
        0x4A02_0281, // v_add_nc_u32 v1, 1, v1
        0x340A_0082, // v_lshlrev_b32 v5, 2, v0
        // (a lane count, unused, as the builder programs have: two host waves of 32 then
        // exchange, and the first-lane read is the console wave's, not each half's)
        0xD765_0009,
        0x0001_00C1, // v_mbcnt_lo_u32_b32 v9, -1, 0
        0x7D86_0001, // v_cmp_le_u32 vcc, s1, v0
        if wave64 { SAVEEXEC } else { 0xBE8C_3C6A }, // s_and_saveexec_b64 s[12:13] / _b32 s12, vcc
    ];
    if branch {
        words.extend([
            EXECZ | 4,
            0x7E0E_0501, // v_readfirstlane_b32 s7, v1
            0x7E06_0207, // v_mov_b32 v3, s7
            0xE070_1000,
            0x8002_0305, // buffer_store_dword v3, v5, s[8:11], 0 offen
            if wave64 { RESTORE } else { 0xBEFE_030C },
        ]);
    } else {
        words.extend([
            0x7E0E_0501, // v_readfirstlane_b32 s7, v1
            if wave64 { RESTORE } else { 0xBEFE_030C }, // s_mov_b64 exec, s[12:13] / _b32 exec_lo, s12
            0x7E06_0207, // v_mov_b32 v3, s7
            0xE070_1000,
            0x8002_0305, // buffer_store_dword v3, v5, s[8:11], 0 offen
        ]);
    }
    let mut native = native(&words);
    native.wave64 = wave64;
    if !wave64 {
        native.io = StageIo::Cs(ComputeIo { rsrc2: 5 << 1 | 1 << 15, threads: [32, 1, 1] });
    }
    native
}

/// What the console stores for [`first_lane_program`] with `lanes` lanes and EXEC from `from`.
fn first_lane_console(branch: bool, lanes: u32, from: u32) -> Vec<u32> {
    let first = if from < lanes { 3 * from + 1 } else { 1 };
    (0..lanes).map(|t| if !branch || t >= from { first } else { 0 }).collect()
}

/// The first-lane read under partial EXEC, per lane where the host's wave is the console's
/// (wave32 on the card; wave64 on WARP), with the branch taken wave-wide by two host waves of
/// 32, and folded; and per lane on two host waves of 32 inside the branch, which stays
/// refused there (they cannot meet inside it) and is what `emit::fold_wanted` folds.
#[test]
fn a_first_lane_read_under_partial_exec_is_the_lowest_lane_in_exec() {
    use std::collections::HashSet;
    let _one = super::valu_tests::ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let card = device();
    let warp = Host::new(true).ok();
    let mut ran = Vec::new();
    for branch in [true, false] {
        let froms = [0u32, 1, 10, 31, 32, 40, 63, 64];
        // the console's own waves: wave32 on the card, wave64 on WARP
        let w32 = unfolded(&first_lane_program(branch, false), &HashSet::new(), 32).expect("wave32 per lane");
        let n64 = first_lane_program(branch, true);
        let w64 = unfolded(&n64, &HashSet::new(), 64).expect("wave64 per lane");
        // two host waves of 32: per lane inside the branch it needs every lane
        let p = ir::build(&n64.code, true, n64.vgprs).expect("ir::build");
        let skip = (0..p.blocks.len()).find(|&b| p.blocks[b].insts.last().is_some_and(|i| i.name() == "s_cbranch_execz"));
        let halves = unfolded(&n64, &HashSet::new(), 32);
        if branch {
            let refused = matches!(&halves, Err(crate::ShaderError::Unsupported { what, .. }) if *what == "a first-lane read where not every lane runs");
            assert!(refused, "{:?}", halves.as_ref().err());
            let r: Result<(HostShader, Option<u32>), _> =
                Err(crate::ShaderError::Unsupported { offset: 0, what: "a first-lane read where not every lane runs" });
            assert!(super::fold_wanted(&r), "folded instead");
        }
        let wide = match skip {
            Some(b) => unfolded(&n64, &HashSet::from([b]), 32).expect("wave-wide"),
            None => halves.expect("two host waves"),
        };
        let folded = folded(&n64);
        for (name, shader, host, lanes) in [
            ("wave32 per lane", &w32, card.as_ref(), 32u32),
            ("wave64 per lane (WARP)", &w64, warp.as_ref(), 64),
            ("two host waves, wave-wide", &wide, card.as_ref(), 64),
            ("folded", &folded, card.as_ref(), 64),
        ] {
            let Some(host) = host else { continue };
            for from in froms.iter().copied().filter(|&f| f <= lanes) {
                let Some(out) = run(host, shader, &[0, from], lanes) else { break };
                assert_eq!(out, first_lane_console(branch, lanes, from), "{name}, branch {branch}, EXEC from lane {from}");
                if from == 0 {
                    ran.push(name);
                }
            }
        }
    }
    eprintln!("ran: {ran:?}");
}