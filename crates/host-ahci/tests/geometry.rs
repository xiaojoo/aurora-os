//! ADR-882：`ahci_geom` 端口几何与接收 FIS 槽位容量纯函数用例（负样本导向）。

use host_ahci::ahci_geom::{
    port_span_of, slot_rel_offset, validate, PortGeomError, PortGeometry, MAX_AHCI_PORTS,
    SPEC_PORTS_BASE, SPEC_PORT_STRIDE, SPEC_RX_BYTES,
};

const VS_1_3: u32 = 0x0001_0300;
const RX_BASE: u64 = 0x2000;
const RX_SLOTS_16K: u32 = 64;
const BAR_QEMU: u64 = 0x2000;
const BAR_VMWARE: u64 = 0x2000;

fn ok_geom(r: Result<PortGeometry, PortGeomError>) -> PortGeometry {
    match r {
        Ok(g) => g,
        Err(e) => panic!("expected valid port geometry, got error {e:?}"),
    }
}

fn err_geom(r: Result<PortGeometry, PortGeomError>) -> PortGeomError {
    match r {
        Ok(g) => panic!("expected port geometry error, got {g:?}"),
        Err(e) => e,
    }
}

#[test]
fn spec_constants_match_ahci_spec_values() {
    assert_eq!(MAX_AHCI_PORTS, 32);
    assert_eq!(SPEC_PORTS_BASE, 0x100);
    assert_eq!(SPEC_PORT_STRIDE, 0x80);
    assert_eq!(SPEC_RX_BYTES, 0x100);
}

#[test]
fn qemu_ich9_six_contiguous_ports_accepted() {
    let g = ok_geom(validate(0x3F, 6, VS_1_3, BAR_QEMU, RX_BASE, RX_SLOTS_16K, 32));
    assert_eq!(g.pi_ones, 6);
    assert_eq!(g.port_span, 6);
    assert_eq!(g.abar_need, 0x100 + 0x80 * 6);
    assert_eq!(g.rx_end_off, RX_BASE + 6 * 0x100);
}

#[test]
fn vmware_thirty_ports_now_accepted_under_architectural_limit() {
    // VMware AHCI（15ad:07e0）在真机实测声明 PI=30 个置位位、CAP.NP+1=30。
    // 旧判据 pi_ones > 16 会误拒；架构上限 32 下应通过。
    let pi = (1u32 << 30) - 1;
    let g = ok_geom(validate(pi, 30, VS_1_3, BAR_VMWARE, RX_BASE, RX_SLOTS_16K, MAX_AHCI_PORTS as u32));
    assert_eq!(g.pi_ones, 30);
    assert_eq!(g.port_span, 30);
    assert!(g.rx_end_off <= RX_BASE + u64::from(RX_SLOTS_16K) * SPEC_RX_BYTES);
}

#[test]
fn all_thirty_two_ports_fit_and_last_slot_stays_below_data_region() {
    let data_off: u64 = 0x6000;
    let g = ok_geom(validate(u32::MAX, 32, VS_1_3, BAR_VMWARE, RX_BASE, RX_SLOTS_16K, 32));
    assert_eq!(g.pi_ones, 32);
    assert_eq!(g.port_span, 32);
    assert_eq!(g.rx_end_off, RX_BASE + 32 * 0x100);
    assert!(g.rx_end_off <= data_off, "32 个架构端口最多用到槽 31，末字节必须严格小于数据区起点");
}

#[test]
fn sparse_bitmap_span_differs_from_popcount_for_mmio_need() {
    // 只有端口 0 与端口 29 实现：popcount=2，最高端口号=29（span=30）。
    // 旧公式用 pi_ones 算 need 会得 0x100+0x80*2 = 0x200，远小于端口 29 寄存器块末端。
    let pi = (1u32 << 0) | (1u32 << 29);
    let g = ok_geom(validate(pi, 2, VS_1_3, 0x1100, RX_BASE, RX_SLOTS_16K, 32));
    let old_wrong_need = SPEC_PORTS_BASE + SPEC_PORT_STRIDE * 2;
    assert_eq!(g.pi_ones, 2);
    assert_eq!(g.port_span, 30);
    assert_eq!(g.abar_need, SPEC_PORTS_BASE + SPEC_PORT_STRIDE * 30);
    assert_ne!(g.abar_need, old_wrong_need);
    assert!(g.abar_need > old_wrong_need);
    // 槽 29 末端不能越出 FIS 区
    assert_eq!(slot_rel_offset(29, SPEC_RX_BYTES), 29 * 0x100);
    assert_eq!(g.rx_end_off, RX_BASE + 30 * 0x100);
}

#[test]
fn single_highest_bit_port_thirty_one_uses_slot_thirty_one() {
    let g = ok_geom(validate(1u32 << 31, 1, VS_1_3, 0x1100, RX_BASE, RX_SLOTS_16K, 32));
    assert_eq!(g.pi_ones, 1);
    assert_eq!(g.port_span, 32);
    assert_eq!(g.abar_need, 0x100 + 0x80 * 32);
    assert_eq!(g.rx_end_off, RX_BASE + 32 * 0x100);
}

#[test]
fn sparse_low_bar_that_old_formula_accepted_is_rejected_now() {
    // 反例：pi_ones=2（旧 need=0x200 判 <=0x300 通过），但端口 29 的 MMIO 末端是 0x1000。
    let pi = (1u32 << 0) | (1u32 << 29);
    assert!(old_need_for_test(2) <= 0x300, "前提：旧错误公式确实会在小 BAR 上误判通过");
    let r = validate(pi, 2, VS_1_3, 0x300, RX_BASE, RX_SLOTS_16K, 32);
    assert_eq!(err_geom(r), PortGeomError::BarTooSmall { need: 0x100 + 0x80 * 30, have: 0x300 });
}

fn old_need_for_test(pi_ones: u32) -> u64 {
    SPEC_PORTS_BASE + SPEC_PORT_STRIDE * u64::from(pi_ones)
}

#[test]
fn empty_pi_and_disagreeing_cap_np_are_ports_disagree() {
    assert_eq!(
        err_geom(validate(0, 0, VS_1_3, BAR_QEMU, RX_BASE, RX_SLOTS_16K, 32)),
        PortGeomError::PortsDisagree { pi: 0, cap_ports: 0 }
    );
    assert_eq!(
        err_geom(validate(0x3F, 5, VS_1_3, BAR_QEMU, RX_BASE, RX_SLOTS_16K, 32)),
        PortGeomError::PortsDisagree { pi: 0x3F, cap_ports: 5 }
    );
}

#[test]
fn version_below_1_is_rejected_after_pi_check() {
    let r = validate(0x3F, 6, 0x0000_9900, BAR_QEMU, RX_BASE, RX_SLOTS_16K, 32);
    assert_eq!(err_geom(r), PortGeomError::VersionTooOld(0x0000_9900));
}

#[test]
fn too_many_ports_branch_is_exercised_with_injected_lower_limit_not_vacuous() {
    // 32 位 PI 实机上 pi_ones 不可能 >32；显式传入合成上限 16 证明这道闸确实会咬。
    let pi = (1u32 << 30) - 1;
    let r = validate(pi, 30, VS_1_3, BAR_VMWARE, RX_BASE, RX_SLOTS_16K, 16);
    assert_eq!(err_geom(r), PortGeomError::TooManyPorts { count: 30, limit: 16 });
}

#[test]
fn fis_slot_span_limit_rejects_high_port_index_even_when_popcount_fits_slots() {
    // 关键非压缩语义：槽按端口号索引。假设布局只给 8 个 FIS 槽（rx_slots=8），
    // 即使 pi 只有端口 15 一个位（pi_ones=1 < rx_slots=8），槽号也得用 15（越界），必须拒。
    let r = validate(1u32 << 15, 1, VS_1_3, BAR_VMWARE, RX_BASE, 8, 32);
    assert_eq!(err_geom(r), PortGeomError::FisSlotsExceeded { span: 16, slots: 8 });
    // 同槽数上限 16（port_span == rx_slots）应通过
    let ok = ok_geom(validate(1u32 << 15, 1, VS_1_3, BAR_VMWARE, RX_BASE, 16, 32));
    assert_eq!(ok.port_span, 16);
}

#[test]
fn bar_size_exact_boundary_is_inclusive_pass_and_minus_one_fails() {
    let pi = 0x3Fu32;
    let exact_need = SPEC_PORTS_BASE + SPEC_PORT_STRIDE * 6;
    assert!(validate(pi, 6, VS_1_3, exact_need, RX_BASE, RX_SLOTS_16K, 32).is_ok());
    assert_eq!(
        err_geom(validate(pi, 6, VS_1_3, exact_need - 1, RX_BASE, RX_SLOTS_16K, 32)),
        PortGeomError::BarTooSmall { need: exact_need, have: exact_need - 1 }
    );
}

#[test]
fn port_span_and_slot_offset_helpers_cover_zero_and_max_u32() {
    assert_eq!(port_span_of(0), 0);
    assert_eq!(port_span_of(1), 1);
    assert_eq!(port_span_of(0x8000_0001), 32);
    assert_eq!(slot_rel_offset(u32::MAX, SPEC_RX_BYTES), u64::from(u32::MAX) * SPEC_RX_BYTES);
}
