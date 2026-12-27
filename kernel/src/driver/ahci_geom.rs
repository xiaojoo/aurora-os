//! AHCI 端口几何与接收 FIS 槽位容量的纯计算（ADR-882）。
//!
//! 本模块只用纯算术与位运算，不碰寄存器、不分配内存、不含 `unsafe`，可在任何上下文调用。
//! 宿主测试 crate `crates/host-ahci` 通过 `#[path]` 原样引入本文件，与内核共享同一份实现。

/// AHCI `PI`（Ports Implemented）寄存器为 32 位，端口数的架构上限是 32（对齐 Linux `AHCI_MAX_PORTS`）。
pub const MAX_AHCI_PORTS: usize = 32;

/// AHCI 1.3.1 规范规定的端口寄存器块起点与步长（1.0 及以上版本）。
pub const SPEC_PORTS_BASE: u64 = 0x100;
/// AHCI 1.3.1 规范规定的每个端口寄存器块字节步长。
pub const SPEC_PORT_STRIDE: u64 = 0x80;
/// AHCI 规范规定的每端口接收 FIS 区字节数（256 字节，256 字节对齐）。
pub const SPEC_RX_BYTES: u64 = 0x100;

/// 端口几何校验错误（纯值类型，与硬件错误码映射由调用方完成）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortGeomError {
    /// `PI` 置位数与 `CAP.NP + 1` 不一致，或两者为 0。
    PortsDisagree {
        /// 读回的 `PI` 位图。
        pi: u32,
        /// `CAP.NP + 1` 换算出的端口数。
        cap_ports: u32,
    },
    /// `VS` 主版本号小于 1（端口块基址不能按 `0x100` 解释）。
    VersionTooOld(u32),
    /// `PI` 置位数超过调用方给定的端口数上限。
    TooManyPorts {
        /// `PI` 置位个数。
        count: u32,
        /// 传入的端口数上限。
        limit: u32,
    },
    /// 最高置位端口号对应的槽索引超出接收 FIS 槽区容量（槽按端口号索引而非压缩序号）。
    FisSlotsExceeded {
        /// 位图跨度（最高置位端口号 + 1）。
        span: u32,
        /// 布局上可用的 FIS 槽数。
        slots: u32,
    },
    /// ABAR MMIO 窗口装不下最高置位端口的寄存器块。
    BarTooSmall {
        /// 需要的字节数（端口块独占末端偏移）。
        need: u64,
        /// 实际 ABAR 字节数。
        have: u64,
    },
}

/// 校验通过后的端口几何摘要。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PortGeometry {
    /// `PI` 置位个数（与 `CAP.NP + 1` 已核对相等）。
    pub pi_ones: u32,
    /// 位图跨度：最高置位端口号 + 1（`pi != 0` 时恒在 `1..=32`）。
    pub port_span: u32,
    /// ABAR 端口块区末端字节偏移：`SPEC_PORTS_BASE + SPEC_PORT_STRIDE * port_span`。
    pub abar_need: u64,
    /// 接收 FIS 区末个被使用槽的末端字节偏移（相对于 ABAR/环基址由调用方定义）。
    pub rx_end_off: u64,
}

/// 计算端口号对应的 FIS 槽相对偏移（字节）。槽按端口号索引，因此稀疏位图不压缩槽号。
pub fn slot_rel_offset(slot: u32, slot_bytes: u64) -> u64 {
    u64::from(slot) * slot_bytes
}

/// 计算 `PI` 位图跨度（最高置位端口号 + 1）；`pi == 0` 时返回 0。
pub fn port_span_of(pi: u32) -> u32 {
    if pi == 0 {
        0
    } else {
        PI_BITS - pi.leading_zeros()
    }
}

const PI_BITS: u32 = 32;

/// 校验 AHCI 端口几何并给出统一的边界数值。
///
/// 参数全部由调用方从同一来源读取后传入：
/// - `pi`：`REG_PI` 读数；
/// - `cap_ports`：`(REG_CAP & CAP_NP) + 1`；
/// - `vs`：`REG_VS` 读数；
/// - `abar_size`：MMIO 窗口实测字节数；
/// - `rx_base_off`：接收 FIS 区在 DMA 缓冲内的起始字节偏移；
/// - `rx_slots`：接收 FIS 区的槽容量 `(fis_region_bytes / RX_BYTES)`；
/// - `max_ports`：端口数上限（产品传 [`MAX_AHCI_PORTS`]；测试传更小的合成上限验证该闸非空转）。
pub fn validate(
    pi: u32,
    cap_ports: u32,
    vs: u32,
    abar_size: u64,
    rx_base_off: u64,
    rx_slots: u32,
    max_ports: u32,
) -> Result<PortGeometry, PortGeomError> {
    let pi_ones = pi.count_ones();
    if pi_ones == 0 || pi_ones != cap_ports {
        return Err(PortGeomError::PortsDisagree { pi, cap_ports });
    }
    if (vs >> 16) < 1 {
        return Err(PortGeomError::VersionTooOld(vs));
    }
    if pi_ones > max_ports {
        return Err(PortGeomError::TooManyPorts { count: pi_ones, limit: max_ports });
    }
    let port_span = port_span_of(pi);
    if port_span > rx_slots {
        return Err(PortGeomError::FisSlotsExceeded { span: port_span, slots: rx_slots });
    }
    let abar_need = SPEC_PORTS_BASE + SPEC_PORT_STRIDE * u64::from(port_span);
    if abar_need > abar_size {
        return Err(PortGeomError::BarTooSmall { need: abar_need, have: abar_size });
    }
    let rx_end_off = rx_base_off + slot_rel_offset(port_span, SPEC_RX_BYTES);
    Ok(PortGeometry { pi_ones, port_span, abar_need, rx_end_off })
}
