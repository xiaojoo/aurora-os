//! virtio-blk（PCI modern 传输）第一版：**只做现场取证**。
//!
//! 这一版的存在理由与 ADR-029 第一条一模一样：手册/规范上的偏移表必须由设备自己作证。
//! 我脑子里那张 virtio 表已经错过别的寄存器五次，而 virtio 的布局比 AHCI 更依赖
//! "能力链说它在哪个 BAR 的哪个偏移"——写死偏移的驱动在这台机器上可能连设备都不是。
//!
//! 形状规矩（五条）：
//! 1. 只有不含糊的仪器才当判据：`device_feature_select` 那一对的判据是
//!    "**换了选页，读数必须跟着变**"，不是"我读到了预期的位"。
//! 2. 每个偏移都要有设备给的回证（写下去读得回来、位跟着位走、隔壁的字节不许被我改动）。
//! 3. 能力链是**唯一合法的找寄存器办法**：`cfg_type/bar/offset/length` 全部读回来，
//!    并且每个结构必须落在量出来的 BAR 尺寸之内。
//! 4. 认不出设备就报可见失败，不猜一个偏移继续往下盖。
//! 5. 驱动故障只降级，不 panic。资源全部经 `DriverCtx`（§8.5 / ADR-030）。
//!
//! **ADR-760 第十四片**：本文件没有 `unsafe` 了 —— 两个静态量（`DEVS`/`NET_DEV`）
//! 换成 `Once<T>`，寄存器访问一律走 `DriverCtx` 的窗口。所以这里钉一条编译器闸。
#![forbid(unsafe_code)]

use crate::driver::{DmaHandle, DriverCtx, DriverError, IrqHandle, MmioHandle};
use crate::mm::ModuleId;
use crate::once::Once;
use crate::pci::{self, Dev};
use crate::sync::{IrqSpinLock, RANK_NET_RX};
use core::sync::atomic::Ordering;

pub const MOD_VIRTIO: ModuleId = ModuleId(19);

/// virtio 的厂商号（PCI SIG 分配给 Red Hat / OASIS virtio）
pub const VENDOR: u16 = 0x1AF4;

// PCI 配置空间里的能力链
const PCI_CAP_LIST_PTR: u32 = 0x34;
const PCI_CAP_ID_VNDR: u8 = 0x09;
const CAP_VNDR: usize = 0; // 能力头：厂商定义
const CAP_NEXT: usize = 1;
const CAP_LEN: usize = 2;
const CAP_CFG_TYPE: usize = 3;
const CAP_BAR: usize = 4;
const CAP_ID: usize = 5;
const CAP_OFFSET: usize = 8; // dword
const CAP_LENGTH: usize = 12; // dword
const CAP_NOTIFY_MULT: usize = 16; // notify 能力独有的 dword

// virtio vendor capability 的 cfg_type
pub const CAP_COMMON_CFG: u8 = 1;
pub const CAP_NOTIFY_CFG: u8 = 2;
pub const CAP_ISR_CFG: u8 = 3;
pub const CAP_DEVICE_CFG: u8 = 4;
pub const CAP_PCI_CFG: u8 = 5;

// `common_cfg` 内部偏移（先当假设，逐格由证人表判）。
// 注意 0x10 那一个 dword 里装着两个 u16，0x14 那一个 dword 里装着
// `device_status`(u8) + `config_generation`(u8) + `queue_select`(u16 低半)——
// 所以字节字段必须用字节宽度的访问器，用 32 位写会连带改动隔壁。
pub const CC_DFSELECT: usize = 0x00;
pub const CC_DF: usize = 0x04;
pub const CC_GFSELECT: usize = 0x08;
pub const CC_GF: usize = 0x0C;
pub const CC_MSIX_CFG: usize = 0x10;
pub const CC_NUM_QUEUES: usize = 0x12;
pub const CC_STATUS: usize = 0x14;
pub const CC_CFG_GEN: usize = 0x15;
pub const CC_QUEUE_SELECT: usize = 0x16;
pub const CC_QUEUE_SIZE: usize = 0x18;
pub const CC_QUEUE_MSIX: usize = 0x1A;
pub const CC_QUEUE_ENABLE: usize = 0x1C;
pub const CC_QUEUE_NOTIFY_OFF: usize = 0x1E;
pub const CC_QUEUE_DESC_LO: usize = 0x20;

// `device_status` 的位
pub const ACKNOWLEDGE: u8 = 1;
pub const DRIVER: u8 = 2;
pub const DRIVER_OK: u8 = 4;
pub const FEATURES_OK: u8 = 8;
pub const NEEDS_CONFIG: u8 = 32;
pub const FAILED: u8 = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VirtioError {
    /// 枚举表里没有 vendor 0x1AF4 的设备
    NoDevice,
    /// 有设备但能力链里找不到 `common_cfg`（那可能是 legacy-only 的呈现）
    NoCommonCap,
    /// 能力说了某个 BAR，但那个 BAR 不是内存型或量不出尺寸
    BadBar(u8),
    /// 能力声明的 `[offset, offset+length)` 落在量出来的 BAR 尺寸之外
    StructBeyondBar { cap: u8, off: u32, len: u32, size: u64 },
    /// 认领/映射设备时句柄表拒绝
    Ctx(DriverError),
    /// 能力链走了一圈没走完（自引用或超长的环）
    CapLoop,
    /// 这台 virtio 设备的能力链里没有 MSI-X（那 MSI-X 那一格就没东西可判）
    NoMsixCap,
    /// 表太小，装不下"0 给配置、1 给队列"这个惯例
    MsixTooSmall(u16),
    /// `device_status` 复位后读不回 0（那意味着我对这一格的理解是错的）
    StatusStuck(u8),
    /// 握手某一步被设备拒绝：`driver_feature` 读回不是我们写进去的，
    /// 或置了 `FEATURES_OK` 之后读回来没有它 / `FAILED` 起来了
    DeviceRefused(u32),
    /// 敲过门之后 `used.idx` 在有界等待之内没前进：设备没接这条请求
    UsedTimeout,
    /// 调用方给的缓冲不是整扇区（半扇区的读要设备配合做读-改-写，那是块层的事）
    BadLen(usize),
    /// `queue_size` 是 0 或大到放不下我预留的环
    BadQueue(u16),
    /// 异步请求还在队列里时，旧同步入口拒绝穿插，避免抢 used 环。
    AsyncBusy,
    /// 收到/要解的那一包不是 IPv4/UDP/BOOTP。`guard` 点名是哪一格拒的（1 长度或以太类型号、
    /// 2 IPv4 头长或协议号、3 UDP 目的端口），否则红了只能说不知道是哪一格
    NotV4 { at: usize, guard: u8 },
}

/// 一条 virtio vendor capability 的读数
#[derive(Clone, Copy, Debug)]
pub struct Cap {
    pub cfg_type: u8,
    pub bar: u8,
    pub offset: u32,
    pub length: u32,
    /// 只有 NOTIFY 那条有意义；其余为 0
    pub notify_mult: u32,
}

/// 一次取证的全部读数（判据与打印都用它，不留"只有日志知道"的事实）
#[derive(Clone, Copy, Debug)]
pub struct Reading {
    pub bdf: u32,
    pub vendor: u16,
    pub device: u16,
    pub class: u8,
    pub subclass: u8,
    pub progif: u8,
    pub rev: u8,
    pub n_caps: u8,
    pub caps: [Cap; 8],
    pub bar_size: u64,
    pub df0: u32,
    /// 同一选页连读两次：这一对必须相同，否则 0x04 不是"只读位图"而是别的东西
    pub df0_again: u32,
    pub df1: u32,
    pub df_bad_select: u32,
    pub num_queues: u16,
    pub msix_config: u16,
    pub cfg_gen_before: u8,
    pub cfg_gen_after: u8,
    pub status_after_set: u8,
    pub status_after_reset: u8,
    pub dword_10_before: u32,
    pub dword_10_after: u32,
    pub q0_size: u16,
    pub q1_size: u16,
    /// 选了"合法但没配出来"的索引（= `num_queues`）时的尺寸，必须读回 0
    pub q_beyond_size: u16,
    /// 写进 `queue_select` 再读回来的值：0、1、越界的 0xFFFF、以及 `num_queues`
    pub sel0_back: u16,
    pub sel1_back: u16,
    pub sel_ffff_back: u16,
    pub sel_beyond_back: u16,
    pub noff_q0: u16,
    pub noff_q1: u16,
    pub notify_mult: u32,
    pub isr_after_reset: u8,
    /// `virtio_blk_config.capacity`（512 字节扇区数）。宿主机那块 qcow2 的大小是已知的，
    /// 所以这一格是"设备自报容量"与"宿主机文件"两台仪器对账的那条线
    pub capacity: u64,
}

/// 配置空间里读一个字节（ECAM 只能整 dword 读，能力指针不保证 4 字节对齐）
fn cfg_byte(dev: &Dev, at: u32) -> u8 {
    let d = dev.cfg32(at & !3);
    ((d >> (8 * (at & 3))) & 0xFF) as u8
}

fn cfg_dword(dev: &Dev, at: u32) -> u32 {
    dev.cfg32(at & !3) >> (8 * (at & 3))
}

/// 走能力链，收齐 virtio 的 vendor capability。
/// `cap_next` 必须在 0x3C 之内（配置空间头部之后）且不与已访问过的地址重复，
/// 否则判 `CapLoop`——链表坏掉时安静地少收几条是最糟的结果。
pub(crate) fn read_caps(dev: &Dev) -> Result<(u8, [Cap; 8]), VirtioError> {
    let mut caps = [Cap { cfg_type: 0, bar: 0, offset: 0, length: 0, notify_mult: 0 }; 8];
    let mut n = 0usize;
    let mut ptr = cfg_byte(dev, PCI_CAP_LIST_PTR);
    let mut visited = 0u64;
    let mut guard = 0u8;
    while ptr != 0 {
        guard += 1;
        if guard > 48 {
            return Err(VirtioError::CapLoop);
        }
        if ptr < 0x40 || ptr > 0xFC {
            break;
        }
        let bit = 1u64 << (ptr >> 2);
        if visited & bit != 0 {
            return Err(VirtioError::CapLoop);
        }
        visited |= bit;
        let id = cfg_byte(dev, u32::from(ptr) + CAP_VNDR as u32);
        let next = cfg_byte(dev, u32::from(ptr) + CAP_NEXT as u32);
        if id == PCI_CAP_ID_VNDR {
            let cfg_type = cfg_byte(dev, u32::from(ptr) + CAP_CFG_TYPE as u32);
            let bar = cfg_byte(dev, u32::from(ptr) + CAP_BAR as u32);
            let offset = cfg_dword(dev, u32::from(ptr) + CAP_OFFSET as u32);
            let length = cfg_dword(dev, u32::from(ptr) + CAP_LENGTH as u32);
            let notify_mult = if cfg_type == CAP_NOTIFY_CFG {
                cfg_dword(dev, u32::from(ptr) + CAP_NOTIFY_MULT as u32)
            } else {
                0
            };
            if n < caps.len() {
                caps[n] = Cap { cfg_type, bar, offset, length, notify_mult };
                n += 1;
            }
        }
        ptr = next;
    }
    Ok((n as u8, caps))
}

pub(crate) fn find_cap(caps: &[Cap; 8], n: u8, cfg_type: u8) -> Option<Cap> {
    caps[..usize::from(n)].iter().copied().find(|c| c.cfg_type == cfg_type)
}

/// 认领设备并做完全部取证。**不建环、不发 I/O**——那些在 M5-f②。
pub fn probe() -> Result<Reading, VirtioError> {
    let info = pci::info().ok_or(VirtioError::NoDevice)?;
    let Some(dev) = (0..info.n).filter_map(pci::dev).find(|d| d.vendor == VENDOR) else {
        return Err(VirtioError::NoDevice);
    };
    let (n, caps) = read_caps(&dev)?;
    let common = find_cap(&caps, n, CAP_COMMON_CFG).ok_or(VirtioError::NoCommonCap)?;
    let ctx = DriverCtx::for_device(MOD_VIRTIO, dev);
    let bs = dev.size_mem_bar(u32::from(common.bar));
    if !bs.restored || bs.size == 0 {
        return Err(VirtioError::BadBar(common.bar));
    }
    // 能力声明的区间必须落在量出来的 BAR 里：这条不是审美，是"我读到的 offset/length
    // 是不是真属于这块窗口"的位置证据
    for c in caps[..usize::from(n)].iter() {
        let end = u64::from(c.offset) + u64::from(c.length);
        if c.length != 0 && end > bs.size {
            return Err(VirtioError::StructBeyondBar {
                cap: c.cfg_type,
                off: c.offset,
                len: c.length,
                size: bs.size,
            });
        }
    }
    let h: MmioHandle = ctx.map_mmio(common.bar).map_err(VirtioError::Ctx)?;
    let off = |c: &Cap, inner: usize| -> usize { c.offset as usize + inner };
    let cc = |inner: usize| -> usize { off(&common, inner) };

    // 证人 1：`device_feature_select`(0x00) / `device_feature`(0x04) 是一对
    ctx.write32(h, cc(CC_DFSELECT), 0).map_err(VirtioError::Ctx)?;
    let df0 = ctx.read32(h, cc(CC_DF)).map_err(VirtioError::Ctx)?;
    let df0_again = ctx.read32(h, cc(CC_DF)).map_err(VirtioError::Ctx)?;
    ctx.write32(h, cc(CC_DFSELECT), 1).map_err(VirtioError::Ctx)?;
    let df1 = ctx.read32(h, cc(CC_DF)).map_err(VirtioError::Ctx)?;
    // 越界的选页必须读回 0（Linux 的 `vp_modern_get_features` 依赖这一点；读回非 0
    // 说明 0x04 这一格不是"跟着选页走的只读位图"）
    ctx.write32(h, cc(CC_DFSELECT), 0xFFFF_FFFF).map_err(VirtioError::Ctx)?;
    let df_bad_select = ctx.read32(h, cc(CC_DF)).map_err(VirtioError::Ctx)?;
    ctx.write32(h, cc(CC_DFSELECT), 0).map_err(VirtioError::Ctx)?;

    // 证人 2：这一段的字段各有各的宽度，**读宽了不报错，只是把隔壁那半读成 0**。
    // 实测（本机 QEMU 11.1.0）：`read32(0x10)` 拿回 `0x0000_FFFF` —— 低半是 `msix_config`，
    // 高半本该是 `num_queues` 却是 0；同一台设备 `read16(0x12)` 读回的是真的队列数。
    // 机制在设备侧看得见：它按 `addr` 分支返回值，不看访问宽度。
    // 所以 `msix/num_queues/status/config_generation/queue_select` 全部按自身宽度访问，
    // 而"超宽读丢隔壁"这件事本身写成一条判据（换成合规宽度它就红）。
    let dword_10_before = ctx.read32(h, cc(CC_MSIX_CFG)).map_err(VirtioError::Ctx)?;
    let msix_config = ctx.read16(h, cc(CC_MSIX_CFG)).map_err(VirtioError::Ctx)?;
    let num_queues = ctx.read16(h, cc(CC_NUM_QUEUES)).map_err(VirtioError::Ctx)?;
    let cfg_gen_before = ctx.read8(h, cc(CC_CFG_GEN)).map_err(VirtioError::Ctx)?;
    // 复位一次再开始：状态机从"全 0"起才有确定的含义
    ctx.write8(h, cc(CC_STATUS), 0).map_err(VirtioError::Ctx)?;
    let status_after_reset = ctx.read8(h, cc(CC_STATUS)).map_err(VirtioError::Ctx)?;
    ctx.write8(h, cc(CC_STATUS), ACKNOWLEDGE | DRIVER).map_err(VirtioError::Ctx)?;
    let status_after_set = ctx.read8(h, cc(CC_STATUS)).map_err(VirtioError::Ctx)?;
    // 字节的写不许动到隔壁：0x10 那个 dword 与 0x15 那一字节都要保持原样
    let dword_10_after = ctx.read32(h, cc(CC_MSIX_CFG)).map_err(VirtioError::Ctx)?;
    let cfg_gen_after = ctx.read8(h, cc(CC_CFG_GEN)).map_err(VirtioError::Ctx)?;
    let isr_after_reset = find_cap(&caps, n, CAP_ISR_CFG)
        .and_then(|isr| ctx.read8(h, off(&isr, 0)).ok())
        .unwrap_or(0xFF);

    // 证人 3：`queue_select`(0x16) 真的是选择器，而且它的写有边界
    // - 写 0/1 读回来就是 0/1
    // - 写 `0xFFFF` 之后读回来**必须还是 1**：设备只接受合法索引，越界的写被忽略
    //   （把它当"接受了 0xFFFF"判会假绿，因为下一条 `queue_size` 读的还是队列 1 的数）
    // - 换一个选择器，只读的 `queue_notify_off`(0x1e) 要跟着走 ⇒ 偏移与"谁跟着谁"同时钉住
    ctx.write16(h, cc(CC_QUEUE_SELECT), 0).map_err(VirtioError::Ctx)?;
    let sel0_back = ctx.read16(h, cc(CC_QUEUE_SELECT)).map_err(VirtioError::Ctx)?;
    let q0_size = ctx.read16(h, cc(CC_QUEUE_SIZE)).map_err(VirtioError::Ctx)?;
    let noff_q0 = ctx.read16(h, cc(CC_QUEUE_NOTIFY_OFF)).map_err(VirtioError::Ctx)?;
    ctx.write16(h, cc(CC_QUEUE_SELECT), 1).map_err(VirtioError::Ctx)?;
    let sel1_back = ctx.read16(h, cc(CC_QUEUE_SELECT)).map_err(VirtioError::Ctx)?;
    let q1_size = ctx.read16(h, cc(CC_QUEUE_SIZE)).map_err(VirtioError::Ctx)?;
    let noff_q1 = ctx.read16(h, cc(CC_QUEUE_NOTIFY_OFF)).map_err(VirtioError::Ctx)?;
    ctx.write16(h, cc(CC_QUEUE_SELECT), 0xFFFF).map_err(VirtioError::Ctx)?;
    let sel_ffff_back = ctx.read16(h, cc(CC_QUEUE_SELECT)).map_err(VirtioError::Ctx)?;
    // 合法但没配出来的索引：尺寸必须读回 0（这才是"选择器+尺寸"这一对的负对照）
    ctx.write16(h, cc(CC_QUEUE_SELECT), num_queues).map_err(VirtioError::Ctx)?;
    let sel_beyond_back = ctx.read16(h, cc(CC_QUEUE_SELECT)).map_err(VirtioError::Ctx)?;
    let q_beyond_size = ctx.read16(h, cc(CC_QUEUE_SIZE)).map_err(VirtioError::Ctx)?;
    ctx.write16(h, cc(CC_QUEUE_SELECT), 0).map_err(VirtioError::Ctx)?;
    // 状态回到 0：取证不许把设备留在"半个握手"里给后面的用例
    ctx.write8(h, cc(CC_STATUS), 0).map_err(VirtioError::Ctx)?;

    let notify_mult = find_cap(&caps, n, CAP_NOTIFY_CFG).map(|c| c.notify_mult).unwrap_or(0);
    // 设备自己的配置结构：`virtio_blk_config` 的头 8 字节就是容量（512 字节扇区数）。
    // 这一格的价值不在"读到了个数"，而在它能与宿主机那块 qcow2 的大小对上 ⇒ 两台仪器
    let capacity = match find_cap(&caps, n, CAP_DEVICE_CFG) {
        Some(dc) => {
            let lo = ctx.read32(h, off_in(&dc, 0)).map_err(VirtioError::Ctx)? as u64;
            let hi = ctx.read32(h, off_in(&dc, 4)).map_err(VirtioError::Ctx)? as u64;
            lo | (hi << 32)
        }
        None => 0,
    };
    Ok(Reading {
        bdf: dev.bdf,
        vendor: dev.vendor,
        device: dev.device,
        class: dev.class(),
        subclass: dev.subclass(),
        progif: dev.progif(),
        rev: dev.revision(),
        n_caps: n,
        caps,
        bar_size: bs.size,
        df0,
        df0_again,
        df1,
        df_bad_select,
        num_queues,
        msix_config,
        cfg_gen_before,
        cfg_gen_after,
        status_after_set,
        status_after_reset,
        dword_10_before,
        dword_10_after,
        q0_size,
        q1_size,
        q_beyond_size,
        sel0_back,
        sel1_back,
        sel_ffff_back,
        sel_beyond_back,
        noff_q0,
        noff_q1,
        notify_mult,
        isr_after_reset,
        capacity,
    })
}

/// virtio 设备类型号（规范里的那个"device id"，不是 PCI 配置空间里的那一个）
pub const VIRTIO_ID_BLOCK: u16 = 2;
pub const VIRTIO_ID_NET: u16 = 1;

/// PCI 基类：0x01 块设备、0x02 网络设备。`claim` 用它挑设备，所以两台 virtio 同时挂上时
/// "谁是哪一台"由配置空间自己说，不由命令行顺序说。
pub const PCI_CLASS_STORAGE: u8 = 0x01;
pub const PCI_CLASS_NETWORK: u8 = 0x02;

/// 把 PCI 配置空间里的 device id 解成上面的设备类型。规范的两段编码是
/// transitional = `0x1000 + 类型`、modern-only = `0x1040 + 类型`。
/// **本机实测偏离**：QEMU 11.1.0 给 virtio-net-pci 的是 `0x1000`（解出类型 0），
/// 而块设备给的是 `0x1002`（解出 2，与规则一致）—— transitional 网卡沿用了 virtio 0.9.5
/// 的老编号表（net 排第一）。所以这一格**只打印不当判据**；网卡身份由
/// `num_queues >= 2` 加"RX/TX 各有一扇门"来证（`KT_NET_TX` 判据 2）。
pub fn dev_type(device: u16) -> u16 {
    if (0x1040..=0x107F).contains(&device) {
        device - 0x1040
    } else if device >= 0x1000 && device <= 0x103F {
        device - 0x1000
    } else {
        0xFFFF
    }
}

pub fn is_modern_id(device: u16) -> bool {
    (0x1040..=0x107F).contains(&device)
}

/// 能力结构内部偏移 → BAR 内偏移（所有寄存器访问都从这两步算出来，
/// 不留"我以为它从 BAR 开头开始"这种假设）
pub fn off_in(c: &Cap, inner: usize) -> usize {
    c.offset as usize + inner
}

// ==================================================== M5-f②：split queue 与第一条 I/O

/// 队列地址那几格的偏移。`probe` 只证过 `queue_desc_lo`(0x20) 之前的部分，
/// 新加的这三对**每一个都现场量一次**（见 `bind` 里的回读 witness）——规范说它们在，
/// 不等于这台设备会回读。
pub const CC_QUEUE_DESC_HI: usize = 0x24;
pub const CC_QUEUE_DRIVER_LO: usize = 0x28;
pub const CC_QUEUE_DRIVER_HI: usize = 0x2C;
pub const CC_QUEUE_DEVICE_LO: usize = 0x30;
pub const CC_QUEUE_DEVICE_HI: usize = 0x34;

/// 描述符标志（virtio 1.x split queue）
const DESC_F_NEXT: u16 = 1;
const DESC_F_WRITE: u16 = 2;
/// `virtio_blk` 的请求类型与状态
const T_IN: u32 = 0;
const T_OUT: u32 = 1;
const T_FLUSH: u32 = 4;
const S_OK: u8 = 0;
const SECTOR_BYTES: usize = 512;

/// 一段连续 DMA 内存当整条队列的三段环 + 请求头 + 数据 + 状态。
/// 布局是手工定的（不靠"接着排"）：偏移要能写进判据里，也要能被宿主机那边按同一张表重算。
const DMA_PAGES: usize = 8;
const BLK_DMA_PAGES: usize = 16;
const O_DESC: usize = 0x0000; // 256 × 16 B
const O_AVAIL: usize = 0x1000; // flags + idx + 256 × u16
const O_USED: usize = 0x2000; // flags + idx + 256 × {u32,u32}
const O_DATA: usize = 0x3000; // 一个扇区
const O_REQ: usize = 0x3400; // 16 B 请求头
const O_STATUS: usize = 0x3410; // 1 B 状态

pub const ASYNC_SLOTS: usize = 8;
pub const ASYNC_MAX_SECTORS: u32 = 8;
const ASYNC_BASE: usize = 0x4000;
const ASYNC_STRIDE: usize = 0x1200;
const ASYNC_DATA: usize = 0;
const ASYNC_REQ: usize = 0x1000;
const ASYNC_STATUS: usize = 0x1010;
const _: () = assert!(ASYNC_BASE + ASYNC_SLOTS * ASYNC_STRIDE <= BLK_DMA_PAGES * 4096);

#[derive(Clone, Copy, PartialEq, Eq)]
enum AsyncSlotState {
    Free,
    Reserved,
    InFlight,
    Completed,
}

#[derive(Clone, Copy)]
struct AsyncSlot {
    state: AsyncSlotState,
    local_id: u64,
    sector: u64,
    sectors: u32,
    write: bool,
    submit_error: Option<VirtioError>,
}

impl AsyncSlot {
    const EMPTY: Self = Self {
        state: AsyncSlotState::Free,
        local_id: 0,
        sector: 0,
        sectors: 0,
        write: false,
        submit_error: None,
    };
}

struct AsyncIoState {
    slots: [AsyncSlot; ASYNC_SLOTS],
    next_id: u64,
    used_seen: u32,
    submitted: u32,
    completed: u32,
    cancelled: u32,
    bad_used: u32,
    wait_calls: u32,
    poisoned: bool,
}

impl AsyncIoState {
    const fn new() -> Self {
        Self {
            slots: [AsyncSlot::EMPTY; ASYNC_SLOTS],
            next_id: 1,
            used_seen: 0,
            submitted: 0,
            completed: 0,
            cancelled: 0,
            bad_used: 0,
            wait_calls: 0,
            poisoned: false,
        }
    }
}

fn quarantine_async(st: &mut AsyncIoState) {
    #[cfg(not(feature = "fault-virtio-no-quarantine"))]
    {
        st.poisoned = true;
    }
    #[cfg(feature = "fault-virtio-no-quarantine")]
    {
        let _ = st;
    }
}

pub fn async_quarantine_for_test(i: usize) -> Result<(), VirtioError> {
    if DriverCtx::in_isr() {
        return Err(VirtioError::Ctx(DriverError::WrongContext));
    }
    b_at(i, |d| {
        let mut io = d.io_lock.lock_checked().ok_or(VirtioError::AsyncBusy)?;
        quarantine_async(io.get());
        Ok(())
    })
}

pub fn async_recover_for_test(i: usize) -> Result<(), VirtioError> {
    if DriverCtx::in_isr() {
        return Err(VirtioError::Ctx(DriverError::WrongContext));
    }
    b_at(i, |d| {
        let mut io = d.io_lock.lock_checked().ok_or(VirtioError::AsyncBusy)?;
        io.get().poisoned = false;
        Ok(())
    })
}

pub fn rebind_for_test(i: usize) -> Result<(), VirtioError> {
    if DriverCtx::in_isr() {
        return Err(VirtioError::Ctx(DriverError::WrongContext));
    }
    b_at(i, |d| {
        let mut io = d.io_lock.lock_checked().ok_or(VirtioError::AsyncBusy)?;
        handshake(&d.ctx, d.mmio, d.cc)?;
        let (qsize, _, enable, _) = setup_vq(&d.ctx, d.mmio, d.cc, d.dma, d.bus, 0, O_DESC, O_AVAIL, O_USED)?;
        if qsize != d.qsize || enable != 1 {
            return Err(VirtioError::DeviceRefused(u32::from(qsize) | (u32::from(enable) << 16)));
        }
        d.ctx.write8(d.mmio, d.cc + CC_STATUS, ACKNOWLEDGE | DRIVER | FEATURES_OK | DRIVER_OK)
            .map_err(VirtioError::Ctx)?;
        *io.get() = AsyncIoState::new();
        Ok(())
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VirtioCancel {
    Cancelled,
    InFlight,
    NotFound,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VirtioIoCompletion {
    pub local_id: u64,
    pub sectors_done: u32,
    pub error: Option<VirtioError>,
}

/// 一条请求跑完之后能拿回来的读数。**判据只用读数，不用"我觉得成功了"**
#[derive(Clone, Copy, Debug)]
pub struct Xfer {
    pub sector: u64,
    pub avail_idx: u16,
    pub used_idx: u16,
    pub used_id: u32,
    pub used_len: u32,
    pub status: u8,
    pub hash: u64,
}

/// 已经绑定好的设备。句柄都在里面，所以"资源全部经 `DriverCtx`"这条（ADR-030）
/// 在这一格是可见的：没有裸指针，只有 `MmioHandle`/`DmaHandle`。
pub struct Bound {
    ctx: DriverCtx,
    mmio: MmioHandle,
    dma: DmaHandle,
    notify: usize,
    notify_mult: u32,
    qsize: u16,
    capacity: u64,
    bus: u64,
    /// 地址寄存器写下去能不能读回来。`None` = 设备不回读 ⇒ 只能拿"后续 I/O 成功"当行为证据
    addr_readback: Option<bool>,
    enable_readback: u16,
    /// common_cfg 在这段映射里的偏移。MSI-X 那一格要写 `queue_msix_vector`——那是 common_cfg
    /// 内部的偏移，留在这里由 `bind` 一次算好，不在第二处重算（重算就是抄表）。
    cc: usize,
    /// 这台设备的 BDF（表顺序的证据，ADR-112）
    bdf: u32,
    /// 同步/异步共用队列互斥；设备等待期间不关中断。
    io_lock: crate::sync::OpenSpinLock<AsyncIoState>,
}

/// virtio-blk 的设备表：一槽一台，顺序 = PCI 枚举顺序（即 BDF 升序）。
///
/// **ADR-760 第十四片**：原来是 `struct DevCell(UnsafeCell<Option<Bound>>)` +
/// `unsafe impl Sync`，注释写"槽在 bind 后不再换 Bound"——那就是 `Once<Bound>` 的契约。
pub const MAX_VBLK: usize = 4;
static DEVS: [Once<Bound>; MAX_VBLK] = [const { Once::new() }; MAX_VBLK];
/// 已绑定台数（0 = 还没绑过）。只在 `bind_all` 里逐台增长。
static DEV_COUNT: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

fn b_at<T>(i: usize, f: impl FnOnce(&Bound) -> Result<T, VirtioError>) -> Result<T, VirtioError> {
    // 槽号由 `DEV_COUNT` 约束，`get` 再挡一次越界
    DEVS.get(i)
        .ok_or(VirtioError::NoDevice)?
        .get()
        .map(f)
        .ok_or(VirtioError::NoDevice)?
}

fn b<T>(f: impl FnOnce(&Bound) -> Result<T, VirtioError>) -> Result<T, VirtioError> {
    b_at(0, f)
}

/// 已绑定台数：0 = 还没绑，其余 ≥ 1。
pub fn dev_count() -> usize {
    DEV_COUNT.load(Ordering::Relaxed)
}

/// 第 `i` 台的 BDF / 容量（越界或未绑返回 None）。
pub fn dev_bdf(i: usize) -> Option<u32> {
    b_at(i, |d| Ok(d.bdf)).ok()
}

pub fn dev_capacity(i: usize) -> Option<u64> {
    b_at(i, |d| Ok(d.capacity)).ok()
}

/// 复位 → `ACKNOWLEDGE|DRIVER` → 不接受任何特性 → `FEATURES_OK`，每一步都拿"写下去读回来的值"
/// 当 witness。块设备与网卡共用这一段：分开写就是把同一张寄存器表抄两遍，而抄第二遍的人是我。
fn handshake(ctx: &DriverCtx, mmio: MmioHandle, cc: usize) -> Result<(), VirtioError> {
    ctx.write8(mmio, cc + CC_STATUS, 0).map_err(VirtioError::Ctx)?;
    let after_reset = ctx.read8(mmio, cc + CC_STATUS).map_err(VirtioError::Ctx)?;
    if after_reset != 0 {
        return Err(VirtioError::StatusStuck(after_reset));
    }
    ctx.write8(mmio, cc + CC_STATUS, ACKNOWLEDGE | DRIVER).map_err(VirtioError::Ctx)?;
    // 不接受任何 feature：`driver_feature` 写 0 也要**读回来确认是 0**，
    // 否则"我以为我没接受"和"设备把它改回去了"这两种情况在日志里长得一样
    ctx.write32(mmio, cc + CC_GFSELECT, 0).map_err(VirtioError::Ctx)?;
    ctx.write32(mmio, cc + CC_GF, 0).map_err(VirtioError::Ctx)?;
    let gf_back = ctx.read32(mmio, cc + CC_GF).map_err(VirtioError::Ctx)?;
    if gf_back != 0 {
        return Err(VirtioError::DeviceRefused(gf_back));
    }
    ctx.write8(mmio, cc + CC_STATUS, ACKNOWLEDGE | DRIVER | FEATURES_OK).map_err(VirtioError::Ctx)?;
    let now = ctx.read8(mmio, cc + CC_STATUS).map_err(VirtioError::Ctx)?;
    if now & FEATURES_OK == 0 || now & FAILED != 0 {
        return Err(VirtioError::DeviceRefused(u32::from(now)));
    }
    Ok(())
}

/// 选中第 `index` 个队列，读尺寸与门位，把三段环的地址交给设备，再使能。
/// 返回 `(qsize, queue_notify_off, queue_enable 读回, 地址回读)`；地址回读为 `None` 时
/// 只能改用行为证据，**不许把"没测到"写成"测到了"**。
#[allow(clippy::too_many_arguments)]
fn setup_vq(
    ctx: &DriverCtx,
    mmio: MmioHandle,
    cc: usize,
    dma: DmaHandle,
    bus: u64,
    index: u16,
    o_desc: usize,
    o_avail: usize,
    o_used: usize,
) -> Result<(u16, u16, u16, Option<bool>), VirtioError> {
    ctx.write16(mmio, cc + CC_QUEUE_SELECT, index).map_err(VirtioError::Ctx)?;
    let qsize = ctx.read16(mmio, cc + CC_QUEUE_SIZE).map_err(VirtioError::Ctx)?;
    if qsize == 0 || usize::from(qsize) > 256 {
        return Err(VirtioError::BadQueue(qsize));
    }
    let noff = ctx.read16(mmio, cc + CC_QUEUE_NOTIFY_OFF).map_err(VirtioError::Ctx)?;

    let put_addr = |lo_at: usize, hi_at: usize, at: u64| -> Result<(), VirtioError> {
        ctx.write32(mmio, cc + lo_at, at as u32).map_err(VirtioError::Ctx)?;
        ctx.write32(mmio, cc + hi_at, (at >> 32) as u32).map_err(VirtioError::Ctx)
    };
    put_addr(CC_QUEUE_DESC_LO, CC_QUEUE_DESC_HI, bus + o_desc as u64)?;
    put_addr(CC_QUEUE_DRIVER_LO, CC_QUEUE_DRIVER_HI, bus + o_avail as u64)?;
    put_addr(CC_QUEUE_DEVICE_LO, CC_QUEUE_DEVICE_HI, bus + o_used as u64)?;
    let want = [
        (bus + o_desc as u64) as u32,
        (bus + o_avail as u64) as u32,
        (bus + o_used as u64) as u32,
    ];
    let back = [
        ctx.read32(mmio, cc + CC_QUEUE_DESC_LO).map_err(VirtioError::Ctx)?,
        ctx.read32(mmio, cc + CC_QUEUE_DRIVER_LO).map_err(VirtioError::Ctx)?,
        ctx.read32(mmio, cc + CC_QUEUE_DEVICE_LO).map_err(VirtioError::Ctx)?,
    ];
    let addr_readback = Some(back == want);

    // 环的三个头都清零：`avail.idx`/`used.idx` 从 0 起，判据才有绝对参照
    ctx.dma_write16(dma, o_avail, 0).map_err(VirtioError::Ctx)?;
    ctx.dma_write16(dma, o_avail + 2, 0).map_err(VirtioError::Ctx)?;
    ctx.dma_write16(dma, o_used, 0).map_err(VirtioError::Ctx)?;
    ctx.dma_write16(dma, o_used + 2, 0).map_err(VirtioError::Ctx)?;

    ctx.write16(mmio, cc + CC_QUEUE_ENABLE, 1).map_err(VirtioError::Ctx)?;
    let enable_readback = ctx.read16(mmio, cc + CC_QUEUE_ENABLE).map_err(VirtioError::Ctx)?;
    Ok((qsize, noff, enable_readback, addr_readback))
}

/// 按 PCI class 认领一台 virtio 设备。必须按 class 找而不是"配置空间里第一台 vendor 0x1AF4"：
/// 命令行上多挂一张网卡之后，后者会变成随机的一件事（M8-a① 就是那"多挂的一张"）。
/// 规范的算法：`notify 地址 = notify 区基址 + multiplier × queue_notify_off`。
/// multiplier 读到 0 是合法的（那表示 2 字节步长），不许拿"我猜的偏移"去替它。
fn notify_addr(noff: u16, cap_offset: u32, mult: u32) -> usize {
    cap_offset as usize + (u64::from(mult) * u64::from(noff)) as usize
}

/// 按厂商/类找一台 PCI 功能；调用方决定要不要读 virtio 能力链。
fn find(vendor: u16, class: u8) -> Result<Dev, VirtioError> {
    let info = pci::info().ok_or(VirtioError::NoDevice)?;
    let Some(dev) = (0..info.n)
        .filter_map(pci::dev)
        .find(|d| d.vendor == vendor && d.class() == class)
    else {
        return Err(VirtioError::NoDevice);
    };
    Ok(dev)
}

fn claim(class: u8) -> Result<(Dev, u8, [Cap; 8]), VirtioError> {
    let dev = find(VENDOR, class)?;
    let (n, caps) = read_caps(&dev)?;
    Ok((dev, n, caps))
}

/// 供 e1000 后端认领 Intel 网卡：不走 virtio 能力链。
pub(super) fn claim_intel_net() -> Result<Dev, VirtioError> {
    find(0x8086, PCI_CLASS_NETWORK)
}

/// 认领**一台**设备、握手、建环，放进第 `slot` 槽。
fn bind_one(dev: Dev, slot: usize) -> Result<(), VirtioError> {
    let (n, caps) = read_caps(&dev)?;
    let common = find_cap(&caps, n, CAP_COMMON_CFG).ok_or(VirtioError::NoCommonCap)?;
    let notify_cap = find_cap(&caps, n, CAP_NOTIFY_CFG).ok_or(VirtioError::NoCommonCap)?;
    let ctx = DriverCtx::for_device(MOD_VIRTIO, dev);
    let mmio = ctx.map_mmio(common.bar).map_err(VirtioError::Ctx)?;
    let cc = common.offset as usize;
    let dma = ctx.alloc_dma(BLK_DMA_PAGES * crate::mm::PAGE).map_err(VirtioError::Ctx)?;
    let bus = ctx.bus_addr(dma).map_err(VirtioError::Ctx)?;

    handshake(&ctx, mmio, cc)?;
    let (qsize, noff, enable_readback, addr_readback) =
        setup_vq(&ctx, mmio, cc, dma, bus, 0, O_DESC, O_AVAIL, O_USED)?;
    let notify = notify_addr(noff, notify_cap.offset, notify_cap.notify_mult);

    // 容量：设备自报，宿主机那边另有 `qemu-img info` 一台仪器
    let dc = find_cap(&caps, n, CAP_DEVICE_CFG).ok_or(VirtioError::NoCommonCap)?;
    let lo = ctx.read32(mmio, off_in(&dc, 0)).map_err(VirtioError::Ctx)? as u64;
    let hi = ctx.read32(mmio, off_in(&dc, 4)).map_err(VirtioError::Ctx)? as u64;
    ctx.write8(mmio, cc + CC_STATUS, ACKNOWLEDGE | DRIVER | FEATURES_OK | DRIVER_OK)
        .map_err(VirtioError::Ctx)?;

    let bound = Bound {
        ctx,
        mmio,
        dma,
        notify,
        notify_mult: notify_cap.notify_mult,
        qsize,
        capacity: lo | (hi << 32),
        bus,
        addr_readback,
        enable_readback,
        cc,
        bdf: dev.bdf,
        io_lock: crate::sync::OpenSpinLock::new(crate::sync::RANK_GROW, AsyncIoState::new()),
    };
    // `slot < MAX_VBLK` 由 `bind_all` 保证。若槽已被占（重复 bind），`init` 把 `bound`
    // 还回来、这里 drop 掉——与原来"赋值覆盖旧值"的结果一致（旧 `Bound` 是 drop 后重建的）。
    let _ = DEVS[slot].init(bound);
    Ok(())
}

/// 认领**全部** virtio-blk 设备（PCI 枚举序 = BDF 升序）并各建一环。**幂等**。
pub fn bind_all() -> Result<usize, VirtioError> {
    let have = dev_count();
    if have > 0 {
        return Ok(have);
    }
    let info = pci::info().ok_or(VirtioError::NoDevice)?;
    let mut count = 0usize;
    for d in (0..info.n).filter_map(pci::dev) {
        if d.vendor != VENDOR || d.class() != PCI_CLASS_STORAGE {
            continue;
        }
        if count == MAX_VBLK {
            break;
        }
        bind_one(d, count)?;
        count += 1;
        DEV_COUNT.store(count, Ordering::Relaxed);
    }
    if count == 0 {
        return Err(VirtioError::NoDevice);
    }
    Ok(count)
}

/// 旧调用方的名字：绑**全部**（顺序把第 0 台当“主设备”）。
pub fn bind() -> Result<(), VirtioError> {
    bind_all().map(|_| ())
}

/// 绑定后的读数（判据与打印都用它，别留"只有日志知道"的事实）
pub fn status() -> Option<(u16, u64, usize, u32, Option<bool>, u16)> {
    status_at(0)
}

pub fn status_at(i: usize) -> Option<(u16, u64, usize, u32, Option<bool>, u16)> {
    b_at(i, |d| {
        Ok((
            d.qsize,
            d.capacity,
            d.notify,
            d.notify_mult,
            d.addr_readback,
            d.enable_readback,
        ))
    })
    .ok()
}

/// 有界轮询一个 u16 读数直到它满足条件。TSC 计时，不依赖中断（这条路径可能在 IF=0 下跑）。
pub(crate) fn wait_u16<F: Fn(u16) -> bool>(read: impl Fn() -> Result<u16, DriverError>, want: F, ms: u64) -> Option<u16> {
    let t0 = crate::tsc::now();
    let budget = crate::clock::hz().map_or(ms * 4_000_000, |hz| hz * ms / 1000);
    loop {
        if let Ok(v) = read() {
            if want(v) {
                return Some(v);
            }
        }
        core::hint::spin_loop();
        if crate::tsc::now().wrapping_sub(t0) > budget {
            return None;
        }
    }
}

/// 描述符是 16 字节一条（`addr:10|len:4|flags:2|next:2`）。这张表在块设备与网卡两条路径上
/// 共用一个写法：同一个偏移抄两遍，第二遍抄错的就是"驱动把自己的环摆坏了"这种红。
fn put_desc(
    c: &DriverCtx,
    dma: DmaHandle,
    desc_base: usize,
    i: usize,
    addr: u64,
    len: u32,
    flags: u16,
    next: u16,
) -> Result<(), VirtioError> {
    let base = desc_base + i * 16;
    c.dma_write32(dma, base, addr as u32).map_err(VirtioError::Ctx)?;
    c.dma_write32(dma, base + 4, (addr >> 32) as u32).map_err(VirtioError::Ctx)?;
    c.dma_write32(dma, base + 8, len).map_err(VirtioError::Ctx)?;
    c.dma_write16(dma, base + 12, flags).map_err(VirtioError::Ctx)?;
    c.dma_write16(dma, base + 14, next).map_err(VirtioError::Ctx)?;
    Ok(())
}

/// 一条请求：描述符链 [头(可读) → 数据(读=可写/写=可读) → 状态(可写)]，通知，有界等回执。
/// `buf` 是调用方的那个扇区：读方向在成功后被填，写方向在发射前被填。
fn do_io_locked(
    d: &Bound,
    st: &mut AsyncIoState,
    sector: u64,
    write: bool,
    buf: &mut [u8],
) -> Result<Xfer, VirtioError> {
    if st.poisoned {
        return Err(VirtioError::AsyncBusy);
    }
    #[cfg(not(feature = "fault-virtio-sync-interleave"))]
    if st.slots.iter().any(|s| s.state != AsyncSlotState::Free) {
        return Err(VirtioError::AsyncBusy);
    }
    let c = &d.ctx;
    let (mmio, dma, qsize) = (d.mmio, d.dma, d.qsize as usize);
    c.dma_write32(dma, O_REQ, if write { T_OUT } else { T_IN }).map_err(VirtioError::Ctx)?;
    c.dma_write32(dma, O_REQ + 4, 0).map_err(VirtioError::Ctx)?;
    c.dma_write32(dma, O_REQ + 8, sector as u32).map_err(VirtioError::Ctx)?;
    c.dma_write32(dma, O_REQ + 12, (sector >> 32) as u32).map_err(VirtioError::Ctx)?;
    c.dma_fill(dma, O_STATUS, 0xEE, 1).map_err(VirtioError::Ctx)?;
    if write {
        c.dma_copy_in(dma, O_DATA, buf).map_err(VirtioError::Ctx)?;
    } else {
        c.dma_fill(dma, O_DATA, 0xEE, SECTOR_BYTES).map_err(VirtioError::Ctx)?;
    }
    let flags_mid = DESC_F_NEXT | if write { 0 } else { DESC_F_WRITE };
    put_desc(c, dma, O_DESC, 0, d.bus + O_REQ as u64, 16, DESC_F_NEXT, 1)?;
    put_desc(c, dma, O_DESC, 1, d.bus + O_DATA as u64, SECTOR_BYTES as u32, flags_mid, 2)?;
    put_desc(c, dma, O_DESC, 2, d.bus + O_STATUS as u64, 1, DESC_F_WRITE, 0)?;
    let avail = c.dma_read16(dma, O_AVAIL + 2).map_err(VirtioError::Ctx)?;
    let slot = usize::from(avail % qsize as u16) * 2;
    c.dma_write16(dma, O_AVAIL + 4 + slot, 0).map_err(VirtioError::Ctx)?;
    c.dma_write16(dma, O_AVAIL + 2, avail.wrapping_add(1)).map_err(VirtioError::Ctx)?;
    c.write16(mmio, d.notify, 0).map_err(VirtioError::Ctx)?;
    let seen = st.used_seen as u16;
    let got = match wait_u16(
        || c.dma_read16(dma, O_USED + 2),
        |v| v != seen,
        2000,
    ) {
        Some(v) => v,
        None => {
            quarantine_async(st);
            return Err(VirtioError::UsedTimeout);
        }
    };
    let eslot = usize::from(seen % qsize as u16) * 8;
    let used_id = c.dma_read32(dma, O_USED + 4 + eslot).map_err(VirtioError::Ctx)?;
    let used_len = c.dma_read32(dma, O_USED + 4 + eslot + 4).map_err(VirtioError::Ctx)?;
    let status = c.dma_read8(dma, O_STATUS).map_err(VirtioError::Ctx)?;
    st.used_seen = u32::from(got);
    c.dma_copy_out(dma, O_DATA, buf).map_err(VirtioError::Ctx)?;
    let hash = crate::ahci::fnv1a64(buf);
    Ok(Xfer { sector, avail_idx: avail, used_idx: got, used_id, used_len, status, hash })
}

/// 一条请求：描述符链 [头(可读) → 数据(读=可写/写=可读) → 状态(可写)]，通知，有界等回执。
/// `buf` 是调用方的那个扇区：读方向在成功后被填，写方向在发射前被填。
fn do_io_at(i: usize, sector: u64, write: bool, buf: &mut [u8]) -> Result<Xfer, VirtioError> {
    if DriverCtx::in_isr() {
        return Err(VirtioError::Ctx(DriverError::WrongContext));
    }
    if buf.len() != SECTOR_BYTES {
        return Err(VirtioError::BadLen(buf.len()));
    }
    b_at(i, |d| {
        #[cfg(not(feature = "fault-virtio-lock-rank-bypass"))]
        let mut io = d.io_lock.lock_checked().ok_or(VirtioError::AsyncBusy)?;
        #[cfg(feature = "fault-virtio-lock-rank-bypass")]
        let mut io = d.io_lock.lock();
        do_io_locked(d, io.get(), sector, write, buf)
    })
}

/// 读一个扇区（512 字节）。整扇区约束留在接口上（半个扇区要读-改-写，那是块层的事）。
pub fn read_block_at(i: usize, sector: u64, out: &mut [u8]) -> Result<Xfer, VirtioError> {
    do_io_at(i, sector, false, out)
}

pub fn read_block(sector: u64, out: &mut [u8]) -> Result<Xfer, VirtioError> {
    read_block_at(0, sector, out)
}

/// 写一个扇区。
pub fn write_block_at(i: usize, sector: u64, src: &[u8]) -> Result<Xfer, VirtioError> {
    // `do_io_at` 要的是 `&mut`（同一份代码两条方向），这里立刻还回去，不改调用方的借用形状
    let mut buf = [0u8; SECTOR_BYTES];
    if src.len() != SECTOR_BYTES {
        return Err(VirtioError::BadLen(src.len()));
    }
    buf.copy_from_slice(src);
    do_io_at(i, sector, true, &mut buf)
}

pub fn write_block(sector: u64, src: &[u8]) -> Result<Xfer, VirtioError> {
    write_block_at(0, sector, src)
}

/// 刷写指定 virtio-blk 设备（`VIRTIO_BLK_T_FLUSH`，请求头无数据段，状态字节判成败）。
///
/// 与 `read_block_at`/`write_block_at` 共用同一把 I/O 锁与 used 环游标；异步槽在飞时拒绝
/// 穿插，避免同步请求抢走 used 项。
pub fn flush_block_at(i: usize) -> Result<(), VirtioError> {
    if DriverCtx::in_isr() {
        return Err(VirtioError::Ctx(DriverError::WrongContext));
    }
    b_at(i, |d| {
        #[cfg(not(feature = "fault-virtio-lock-rank-bypass"))]
        let mut io = d.io_lock.lock_checked().ok_or(VirtioError::AsyncBusy)?;
        #[cfg(feature = "fault-virtio-lock-rank-bypass")]
        let mut io = d.io_lock.lock();
        let st = io.get();
        if st.poisoned {
            return Err(VirtioError::AsyncBusy);
        }
        #[cfg(not(feature = "fault-virtio-sync-interleave"))]
        if st.slots.iter().any(|s| s.state != AsyncSlotState::Free) {
            return Err(VirtioError::AsyncBusy);
        }
        let c = &d.ctx;
        let (mmio, dma, qsize) = (d.mmio, d.dma, d.qsize as usize);
        c.dma_write32(dma, O_REQ, T_FLUSH).map_err(VirtioError::Ctx)?;
        c.dma_write32(dma, O_REQ + 4, 0).map_err(VirtioError::Ctx)?;
        c.dma_write32(dma, O_REQ + 8, 0).map_err(VirtioError::Ctx)?;
        c.dma_write32(dma, O_REQ + 12, 0).map_err(VirtioError::Ctx)?;
        c.dma_fill(dma, O_STATUS, 0xEE, 1).map_err(VirtioError::Ctx)?;
        put_desc(c, dma, O_DESC, 0, d.bus + O_REQ as u64, 16, DESC_F_NEXT, 1)?;
        put_desc(c, dma, O_DESC, 1, d.bus + O_STATUS as u64, 1, DESC_F_WRITE, 0)?;
        let avail = c.dma_read16(dma, O_AVAIL + 2).map_err(VirtioError::Ctx)?;
        let slot = usize::from(avail % qsize as u16) * 2;
        c.dma_write16(dma, O_AVAIL + 4 + slot, 0).map_err(VirtioError::Ctx)?;
        c.dma_write16(dma, O_AVAIL + 2, avail.wrapping_add(1)).map_err(VirtioError::Ctx)?;
        c.write16(mmio, d.notify, 0).map_err(VirtioError::Ctx)?;
        let seen = st.used_seen as u16;
        let got = match wait_u16(|| c.dma_read16(dma, O_USED + 2), |v| v != seen, 2000) {
            Some(v) => v,
            None => {
                quarantine_async(st);
                return Err(VirtioError::UsedTimeout);
            }
        };
        st.used_seen = u32::from(got);
        let status = c.dma_read8(dma, O_STATUS).map_err(VirtioError::Ctx)?;
        if status != 0 {
            return Err(VirtioError::DeviceRefused(u32::from(status)));
        }
        Ok(())
    })
}

/// 默认第一台 virtio-blk 的刷盘入口。
pub fn flush_block() -> Result<(), VirtioError> {
    flush_block_at(0)
}

#[cfg(all(feature = "fs-rw", feature = "fault-virtio-rmw-lost-update"))]
static RMW_COMPETING: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

#[cfg(feature = "fs-rw")]
#[cfg(feature = "fault-virtio-rmw-lost-update")]
pub(crate) fn async_arm_rmw_competitor_for_test() {
    RMW_COMPETING.store(true, core::sync::atomic::Ordering::Release);
}

#[cfg(feature = "fs-rw")]
pub fn read_modify_write(i: usize, sector: u64, offset: usize, src: &[u8]) -> Result<Xfer, VirtioError> {
    if src.is_empty() || offset >= SECTOR_BYTES || src.len() > SECTOR_BYTES - offset {
        return Err(VirtioError::BadLen(src.len()));
    }
    b_at(i, |d| {
        #[cfg(not(feature = "fault-virtio-lock-rank-bypass"))]
        let mut io = d.io_lock.lock_checked().ok_or(VirtioError::AsyncBusy)?;
        #[cfg(feature = "fault-virtio-lock-rank-bypass")]
        let mut io = d.io_lock.lock();
        let st = io.get();
        let mut data = [0u8; SECTOR_BYTES];
        do_io_locked(d, st, sector, false, &mut data)?;
        data[offset..offset + src.len()].copy_from_slice(src);
        #[cfg(feature = "fault-virtio-rmw-lost-update")]
        if RMW_COMPETING.swap(false, core::sync::atomic::Ordering::AcqRel) {
            let mut competing = data;
            competing[0] ^= 0x5A;
            do_io_locked(d, st, sector, true, &mut competing)?;
        }
        do_io_locked(d, st, sector, true, &mut data)
    })
}

fn async_offsets(slot: usize) -> (usize, usize, usize) {
    let base = ASYNC_BASE + slot * ASYNC_STRIDE;
    (base + ASYNC_DATA, base + ASYNC_REQ, base + ASYNC_STATUS)
}

pub fn async_alloc_lease(i: usize, sectors: u32) -> Result<u32, VirtioError> {
    if sectors == 0 || sectors > ASYNC_MAX_SECTORS {
        return Err(VirtioError::BadLen(sectors as usize * SECTOR_BYTES));
    }
    if DriverCtx::in_isr() {
        return Err(VirtioError::Ctx(DriverError::WrongContext));
    }
    b_at(i, |d| {
        if (d.qsize as usize) < ASYNC_SLOTS * 3 {
            return Err(VirtioError::BadQueue(d.qsize));
        }
        let mut io = d.io_lock.lock_checked().ok_or(VirtioError::AsyncBusy)?;
        let st = io.get();
        if st.poisoned {
            return Err(VirtioError::AsyncBusy);
        }
        let slot = st.slots.iter().position(|s| s.state == AsyncSlotState::Free)
            .ok_or(VirtioError::Ctx(DriverError::ResourceExhausted))?;
        st.slots[slot].state = AsyncSlotState::Reserved;
        st.slots[slot].sectors = sectors;
        Ok(slot as u32)
    })
}

pub fn async_copy_in(i: usize, slot: u32, src: &[u8]) -> Result<(), VirtioError> {
    if DriverCtx::in_isr() {
        return Err(VirtioError::Ctx(DriverError::WrongContext));
    }
    let slot = slot as usize;
    if slot >= ASYNC_SLOTS {
        return Err(VirtioError::BadLen(src.len()));
    }
    b_at(i, |d| {
        let mut io = d.io_lock.lock_checked().ok_or(VirtioError::AsyncBusy)?;
        let st = io.get();
        if st.slots[slot].state != AsyncSlotState::Reserved
            || src.len() != st.slots[slot].sectors as usize * SECTOR_BYTES
        {
            return Err(VirtioError::BadLen(src.len()));
        }
        let (data, _, _) = async_offsets(slot);
        d.ctx.dma_copy_in(d.dma, data, src).map_err(VirtioError::Ctx)
    })
}

pub fn async_copy_out(i: usize, slot: u32, dst: &mut [u8]) -> Result<(), VirtioError> {
    if DriverCtx::in_isr() {
        return Err(VirtioError::Ctx(DriverError::WrongContext));
    }
    let slot = slot as usize;
    if slot >= ASYNC_SLOTS {
        return Err(VirtioError::BadLen(dst.len()));
    }
    b_at(i, |d| {
        let mut io = d.io_lock.lock_checked().ok_or(VirtioError::AsyncBusy)?;
        let st = io.get();
        if st.slots[slot].state != AsyncSlotState::Completed
            || dst.len() != st.slots[slot].sectors as usize * SECTOR_BYTES
        {
            return Err(VirtioError::BadLen(dst.len()));
        }
        let (data, _, _) = async_offsets(slot);
        d.ctx.dma_copy_out(d.dma, data, dst).map_err(VirtioError::Ctx)
    })
}

#[cfg(feature = "fault-virtio-submit-ctx")]
static SUBMIT_CTX: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

#[cfg(feature = "fault-virtio-submit-ctx")]
pub(crate) fn async_arm_submit_ctx_for_test() {
    SUBMIT_CTX.store(true, core::sync::atomic::Ordering::Release);
}

pub fn async_submit(i: usize, slot: u32, sector: u64, sectors: u32, write: bool) -> Result<u64, VirtioError> {
    if DriverCtx::in_isr() {
        return Err(VirtioError::Ctx(DriverError::WrongContext));
    }
    let slot = slot as usize;
    if slot >= ASYNC_SLOTS {
        return Err(VirtioError::BadQueue(slot as u16));
    }
    b_at(i, |d| {
        let mut io = d.io_lock.lock_checked().ok_or(VirtioError::AsyncBusy)?;
        let st = io.get();
        if st.poisoned {
            return Err(VirtioError::AsyncBusy);
        }
        if st.slots[slot].state != AsyncSlotState::Reserved
            || sectors == 0
            || sectors > ASYNC_MAX_SECTORS
            || sectors != st.slots[slot].sectors
        {
            return Err(VirtioError::AsyncBusy);
        }
        let c = &d.ctx;
        #[cfg(not(feature = "fault-virtio-async-short-desc"))]
        let bytes = sectors as usize * SECTOR_BYTES;
        #[cfg(feature = "fault-virtio-async-short-desc")]
        let bytes = SECTOR_BYTES;
        let (data, req, status) = async_offsets(slot);
        c.dma_write32(d.dma, req, if write { T_OUT } else { T_IN }).map_err(VirtioError::Ctx)?;
        c.dma_write32(d.dma, req + 4, 0).map_err(VirtioError::Ctx)?;
        c.dma_write32(d.dma, req + 8, sector as u32).map_err(VirtioError::Ctx)?;
        c.dma_write32(d.dma, req + 12, (sector >> 32) as u32).map_err(VirtioError::Ctx)?;
        c.dma_fill(d.dma, status, 0xEE, 1).map_err(VirtioError::Ctx)?;
        if !write {
            c.dma_fill(d.dma, data, 0xEE, bytes).map_err(VirtioError::Ctx)?;
        }
        let head = (slot * 3) as u16;
        let flags_mid = DESC_F_NEXT | if write { 0 } else { DESC_F_WRITE };
        put_desc(c, d.dma, O_DESC, slot * 3, d.bus + req as u64, 16, DESC_F_NEXT, head + 1)?;
        put_desc(c, d.dma, O_DESC, slot * 3 + 1, d.bus + data as u64, bytes as u32, flags_mid, head + 2)?;
        put_desc(c, d.dma, O_DESC, slot * 3 + 2, d.bus + status as u64, 1, DESC_F_WRITE, 0)?;
        let avail = c.dma_read16(d.dma, O_AVAIL + 2).map_err(VirtioError::Ctx)?;
        let ring = usize::from(avail % d.qsize) * 2;
        c.dma_write16(d.dma, O_AVAIL + 4 + ring, head).map_err(VirtioError::Ctx)?;
        if st.next_id == u64::MAX {
            return Err(VirtioError::AsyncBusy);
        }
        let local_id = st.next_id;
        st.next_id += 1;
        st.slots[slot].state = AsyncSlotState::InFlight;
        st.slots[slot].local_id = local_id;
        st.slots[slot].sector = sector;
        st.slots[slot].sectors = sectors;
        st.slots[slot].write = write;
        st.slots[slot].submit_error = None;
        let mut pending_error = c.dma_write16(d.dma, O_AVAIL + 2, avail.wrapping_add(1))
            .map_err(VirtioError::Ctx).err();
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        let _ = c.read16(d.mmio, 0);
        if let Err(error) = c.write16(d.mmio, d.notify, 0) {
            if pending_error.is_none() {
                pending_error = Some(VirtioError::Ctx(error));
            }
        }
        #[cfg(feature = "fault-virtio-submit-ctx")]
        if SUBMIT_CTX.swap(false, core::sync::atomic::Ordering::AcqRel) {
            pending_error = Some(VirtioError::Ctx(DriverError::Io));
        }
        st.slots[slot].submit_error = pending_error;
        if pending_error.is_some() {
            quarantine_async(st);
            st.bad_used += 1;
        }
        st.submitted += 1;
        #[cfg(feature = "fault-virtio-submit-lose-owner")]
        if let Some(error) = pending_error {
            return Err(error);
        }
        #[cfg(feature = "fault-virtio-async-wait")]
        {
            st.wait_calls += 1;
            let _ = wait_u16(|| c.dma_read16(d.dma, O_USED + 2), |v| v != st.used_seen as u16, 2000);
        }
        Ok(local_id)
    })
}

pub fn async_reap(i: usize, out: &mut [VirtioIoCompletion]) -> usize {
    if DriverCtx::in_isr() {
        return 0;
    }
    b_at(i, |d| {
        let mut io = d.io_lock.lock_checked().ok_or(VirtioError::AsyncBusy)?;
        let st = io.get();
        let c = &d.ctx;
        let used = c.dma_read16(d.dma, O_USED + 2).map_err(VirtioError::Ctx)?;
        let mut n = 0usize;
        while st.used_seen as u16 != used && n < out.len() {
            let eslot = usize::from(st.used_seen as u16 % d.qsize) * 8;
            let head = c.dma_read32(d.dma, O_USED + 4 + eslot).map_err(VirtioError::Ctx)?;
            let used_len = c.dma_read32(d.dma, O_USED + 4 + eslot + 4).map_err(VirtioError::Ctx)?;
            if head as usize % 3 != 0 || head as usize / 3 >= ASYNC_SLOTS {
                st.bad_used += 1;
                st.used_seen = st.used_seen.wrapping_add(1);
                out[n] = VirtioIoCompletion { local_id: 0, sectors_done: 0, error: Some(VirtioError::DeviceRefused(head)) };
                n += 1;
                continue;
            }
            let slot = head as usize / 3;
            if st.slots[slot].state != AsyncSlotState::InFlight {
                st.bad_used += 1;
                st.used_seen = st.used_seen.wrapping_add(1);
                out[n] = VirtioIoCompletion { local_id: 0, sectors_done: 0, error: Some(VirtioError::DeviceRefused(head)) };
                n += 1;
                continue;
            }
            let (_, _, status_off) = async_offsets(slot);
            let status = c.dma_read8(d.dma, status_off).map_err(VirtioError::Ctx)?;
            st.used_seen = st.used_seen.wrapping_add(1);
            let want_len = if st.slots[slot].write { 1 } else { st.slots[slot].sectors * SECTOR_BYTES as u32 + 1 };
            let device_ok = status == S_OK && used_len == want_len;
            let device_error = if device_ok {
                None
            } else {
                crate::log_info!("virtio-async: 完成异常 slot={} status={} used_len={} head={}", slot, status, used_len, head);
                Some(VirtioError::DeviceRefused(u32::from(status) | (used_len << 8)))
            };
            let error = st.slots[slot].submit_error.or(device_error);
            out[n] = VirtioIoCompletion {
                local_id: st.slots[slot].local_id,
                sectors_done: if device_ok { st.slots[slot].sectors } else { 0 },
                error,
            };
            st.slots[slot].state = AsyncSlotState::Completed;
            st.completed += 1;
            n += 1;
        }
        Ok(n)
    }).unwrap_or(0)
}

pub fn async_cancel(i: usize, local_id: u64) -> VirtioCancel {
    if DriverCtx::in_isr() {
        return VirtioCancel::InFlight;
    }
    b_at(i, |d| {
        let mut io = d.io_lock.lock_checked().ok_or(VirtioError::AsyncBusy)?;
        let st = io.get();
        if let Some(slot) = st.slots.iter().position(|s| s.local_id == local_id && s.state == AsyncSlotState::Reserved) {
            st.slots[slot] = AsyncSlot::EMPTY;
            st.cancelled += 1;
            Ok(VirtioCancel::Cancelled)
        } else if st.slots.iter().any(|s| s.local_id == local_id && s.state == AsyncSlotState::InFlight) {
            Ok(VirtioCancel::InFlight)
        } else {
            Ok(VirtioCancel::NotFound)
        }
    }).unwrap_or(VirtioCancel::InFlight)
}

pub fn async_release(i: usize, slot: u32) -> Result<(), VirtioError> {
    if DriverCtx::in_isr() {
        return Err(VirtioError::Ctx(DriverError::WrongContext));
    }
    let slot = slot as usize;
    if slot >= ASYNC_SLOTS {
        return Err(VirtioError::NoDevice);
    }
    b_at(i, |d| {
        let mut io = d.io_lock.lock_checked().ok_or(VirtioError::AsyncBusy)?;
        let st = io.get();
        match st.slots[slot].state {
            AsyncSlotState::Completed | AsyncSlotState::Reserved => {
                st.slots[slot] = AsyncSlot::EMPTY;
                Ok(())
            }
            AsyncSlotState::InFlight => Err(VirtioError::AsyncBusy),
            AsyncSlotState::Free => Err(VirtioError::NoDevice),
        }
    })
}

pub fn async_stats(i: usize) -> Option<(u32, u32, u32, u32, u32, usize)> {
    if DriverCtx::in_isr() {
        return None;
    }
    b_at(i, |d| {
        let mut io = d.io_lock.lock_checked().ok_or(VirtioError::AsyncBusy)?;
        let st = io.get();
        Ok((st.submitted, st.completed, st.cancelled, st.bad_used, st.wait_calls,
            st.slots.iter().filter(|s| s.state != AsyncSlotState::Free).count()))
    }).ok()
}

// ==================================================== M8-a①：virtio-net 与第一帧

/// `virtio_net_config` 的字段偏移。规范那张表在这里只是**假设**：`mac_width_ok` 用
/// "逐字节读 vs dword(0)+word(4) 拼"证偏移与字节序，`pairs_width_ok` 用 dword 分解
/// 证 `max_virtqueue_pairs`/`mtu` 确实相邻。**字段值本身只打印不判** —— MTU 该是几，
/// 宿主机没有第二台仪器能对（与块设备那一格不同，那格有 `qemu-img info`）。
pub const NC_MAC: usize = 0x00;
pub const NC_STATUS: usize = 0x06;
pub const NC_MAX_PAIRS: usize = 0x08;
pub const NC_MTU: usize = 0x0A;
/// `VIRTIO_NET_F_MAC`：设备有没有把"配置空间里那个 MAC 算数"当成一项能力。只打印
pub const F_NET_MAC: u32 = 5;

/// TX 是队列 1（RX=0）。这是 virtio-net 的固定分工，写反了就是"把帧交给自己的接收环"
pub const NET_QUEUE_TX: u16 = 1;

/// 帧之前那个头。本机一个特性都没接受，所以按"没有 `num_buffers`"的 10 字节发；
/// 描述符里写的长度就是设备读走的长度 —— 这个数错了不会报错，只会让 pcap 里那帧的
/// 开头多出或少掉几个字节，而那恰是宿主机那台仪器看得见的事（实测结论记 BACKLOG 58）。
pub const NET_HDR_BYTES: usize = 10;
/// 预留比头大：写零覆盖到 16 字节，设备读多少由描述符长度决定，多出来的只属于我们
pub const NET_HDR_ROOM: usize = 16;

/// 我们自己那一帧的形状。宿主机按同一张表重算，`check-net-pattern` 逐字对账

pub fn net_payload_byte(j: usize, seq: u32) -> u8 {
    ((j as u32).wrapping_mul(NET_MUL).wrapping_add(NET_ADD).wrapping_add(seq) as u8) ^ (NET_XOR as u8)
}

/// net 的 TX：环与缓冲在同一块连续 DMA 里；三段环与块设备共用同一张偏移表，帧的部分往后排
const O_NHDR: usize = 0x3000;
const O_NFRAME: usize = 0x3040;

/// net 的 RX 用**另一块**连续 DMA：两个队列的环地址不能混用，收的缓冲也不能盖到发的环上
const O_RHDR: usize = 0x3000;
const O_RDESC: usize = 0x0000;
const O_RAVAIL: usize = 0x1000;
const O_RUSED: usize = 0x2000;
const O_RDATA: usize = 0x3100;
pub const RX_MAX_BYTES: usize = 1514;
const _: () = assert!(RX_MAX_BYTES + O_RDATA <= DMA_PAGES * crate::mm::PAGE);

/// RX 是队列 0
pub const NET_QUEUE_RX: u16 = 0;

/// 绑定后的网卡读数。`mac_width_ok`/`addr_readback` 这类格是"设备到底配不配合"的事实，
/// 不是我以为的默认值。
#[derive(Clone, Copy, Debug)]
pub struct NetInfo {
    pub bdf: u32,
    pub device_id: u16,
    pub class: u8,
    pub qsize: u16,
    pub notify: usize,
    pub notify_mult: u32,
    pub noff_rx: u16,
    pub noff_tx: u16,
    pub rx_qsize: u16,
    pub rx_notify: usize,
    pub rx_enable_readback: u16,
    pub rx_addr_readback: Option<bool>,
    pub enable_readback: u16,
    pub addr_readback: Option<bool>,
    pub num_queues: u16,
    pub mac: [u8; 6],
    pub mac_width_ok: bool,
    pub pairs_width_ok: Option<bool>,
    pub mtu: u16,
    pub max_pairs: u16,
    pub link: u16,
    pub cfg_len: u32,
    pub cfg_raw: [u8; 16],
    pub df0: u32,
    /// ADR-791：DHCP 租约秒数；0 = 非 DHCP 或服务器未给 option 51。
    pub lease_secs: u32,
    /// ADR-791：从取得租约到当前读数的秒数。
    pub lease_age_secs: u32,
    /// ADR-791：DHCP 服务器标识；0.0.0.0 = 非 DHCP 或未提供。
    pub dhcp_server: [u8; 4],
}

/// 一帧发完之后能拿回来的读数
#[derive(Clone, Copy, Debug)]
pub struct Frame {
    pub seq: u32,
    pub len: usize,
    pub hash: u64,
    pub avail_idx: u16,
    pub used_idx: u16,
    pub used_id: u32,
    pub used_len: u32,
    /// 回执之后再从 DMA 读回来的那 60 字节的哈希：TX 方向设备只许读不许写，
    /// 这两个数不同就是"我把环的地址与帧的地址摆重了"
    pub hash_after: u64,
}

pub struct Net {
    ctx: DriverCtx,
    mmio: MmioHandle,
    dma: DmaHandle,
    bus: u64,
    rx_dma: DmaHandle,
    rx_bus: u64,
    rx_notify: usize,
    rx_qsize: u16,
    rx_enable_readback: u16,
    rx_addr_readback: Option<bool>,
    qindex: u16,
    notify: usize,
    notify_mult: u32,
    noff_rx: u16,
    noff_tx: u16,
    qsize: u16,
    enable_readback: u16,
    addr_readback: Option<bool>,
    num_queues: u16,
    mac: [u8; 6],
    mac_width_ok: bool,
    pairs_width_ok: Option<bool>,
    mtu: u16,
    max_pairs: u16,
    link: u16,
    cfg_len: u32,
    cfg_raw: [u8; 16],
    df0: u32,
    bdf: u32,
    device_id: u16,
    class: u8,
    rx_irq: Option<IrqHandle>,
}

/// **ADR-760 第十四片**：同 `DEVS`，`NetCell` 的 `UnsafeCell<Option<Net>>` + `unsafe impl Sync`
/// 换成 `Once<Net>`——注释本来就写着"只有 BSP 在驱动路径上取用"，那正是 `Once` 的前提。
static NET_DEV: Once<Net> = Once::new();
static NET_USED_SEEN: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

fn bn<T>(f: impl FnOnce(&Net) -> Result<T, VirtioError>) -> Result<T, VirtioError> {
    NET_DEV.get().map(f).ok_or(VirtioError::NoDevice)?
}

/// 认领网卡、握手、把 TX 队列建起来（RX 队列只读门位、不使能 —— 收方向是 M8-a②）。
/// 幂等，与 `bind()` 同理。
pub fn bind_net() -> Result<(), VirtioError> {
    if NET_DEV.get().is_some() || crate::driver::e1000::bound() {
        return Ok(());
    }
    let (dev, n, caps) = match claim(PCI_CLASS_NETWORK) {
        Ok(v) => v,
        Err(VirtioError::NoDevice) => return crate::driver::e1000::bind(),
        Err(e) => return Err(e),
    };
    let common = find_cap(&caps, n, CAP_COMMON_CFG).ok_or(VirtioError::NoCommonCap)?;
    let notify_cap = find_cap(&caps, n, CAP_NOTIFY_CFG).ok_or(VirtioError::NoCommonCap)?;
    let ctx = DriverCtx::for_device(MOD_VIRTIO, dev);
    let mmio = ctx.map_mmio(common.bar).map_err(VirtioError::Ctx)?;
    let cc = common.offset as usize;
    let dma = ctx.alloc_dma(DMA_PAGES * crate::mm::PAGE).map_err(VirtioError::Ctx)?;
    let bus = ctx.bus_addr(dma).map_err(VirtioError::Ctx)?;

    handshake(&ctx, mmio, cc)?;
    let num_queues = ctx.read16(mmio, cc + CC_NUM_QUEUES).map_err(VirtioError::Ctx)?;
    // 设备侧特性页 0：只拿来看它有没有把 MAC 当成一项能力，打印不当判据
    ctx.write32(mmio, cc + CC_DFSELECT, 0).map_err(VirtioError::Ctx)?;
    let df0 = ctx.read32(mmio, cc + CC_DF).map_err(VirtioError::Ctx)?;

    // ---- 配置空间：MAC 与它后面那几个字段
    let dc = find_cap(&caps, n, CAP_DEVICE_CFG).ok_or(VirtioError::NoCommonCap)?;
    let cfg_len = dc.length;
    // 原始 16 字节先读上来：下面每一个字段的读法都要能被这串字节重算出来。加这一格的直接
    // 原因是 `mtu`/`max_virtqueue_pairs` 现场读回 0xFFFF 而 `status` 读回的是对的 ——
    // "哪一格根本不存在"只有逐字节摆出来才说得清（实测记 BACKLOG 58）
    let mut cfg_raw = [0u8; 16];
    for (i, b) in cfg_raw.iter_mut().enumerate() {
        *b = ctx.read8(mmio, off_in(&dc, i)).map_err(VirtioError::Ctx)?;
    }
    let mut mac = [0u8; 6];
    mac.copy_from_slice(&cfg_raw[0..6]);
    // 宽度证人：`mac[6]` 跨了 dword 边界，所以"逐字节读"与"`dword(0)` + `word(4)`"必须同数。
    // 这一格钉的是偏移与字节序；值本身对不对由 pcap 那台仪器判
    let mac_d0 = ctx.read32(mmio, off_in(&dc, NC_MAC)).map_err(VirtioError::Ctx)?;
    let mac_w4 = ctx.read16(mmio, off_in(&dc, NC_MAC + 4)).map_err(VirtioError::Ctx)?;
    let by_width = [
        (mac_d0 & 0xFF) as u8,
        ((mac_d0 >> 8) & 0xFF) as u8,
        ((mac_d0 >> 16) & 0xFF) as u8,
        ((mac_d0 >> 24) & 0xFF) as u8,
        (mac_w4 & 0xFF) as u8,
        ((mac_w4 >> 8) & 0xFF) as u8,
    ];
    let mac_width_ok = by_width == mac;
    let max_pairs = ctx.read16(mmio, off_in(&dc, NC_MAX_PAIRS)).map_err(VirtioError::Ctx)?;
    let mtu = ctx.read16(mmio, off_in(&dc, NC_MTU)).map_err(VirtioError::Ctx)?;
    let pair_dword = ctx.read32(mmio, off_in(&dc, NC_MAX_PAIRS)).map_err(VirtioError::Ctx)?;
    // 一个特性都没接受 ⇒ 设备按 virtio 0.9.5 的形状只给 8 字节配置（`mac[6] + status`），
    // 第 8..12 字节读回来全是 0xFF。那不是"值等于 0xFFFF"，是**这一格不存在**，所以证人取
    // `None`；写成 `Some(true)` 就是拿 `0xFF == 0xFF` 冒充证明（这一格就是这么变假的）。
    let pairs_present = cfg_raw[8..12] != [0xFF; 4];
    let pairs_width_ok =
        pairs_present.then_some(pair_dword == u32::from(max_pairs) | (u32::from(mtu) << 16));
    let link = ctx.read16(mmio, off_in(&dc, NC_STATUS)).map_err(VirtioError::Ctx)?;

    // 两个队列各建一次：TX 用第一块连续区，RX 用第二块。门位各自从设备读回来
    let (qsize, noff_tx, enable_readback, addr_readback) =
        setup_vq(&ctx, mmio, cc, dma, bus, NET_QUEUE_TX, O_DESC, O_AVAIL, O_USED)?;
    let notify = notify_addr(noff_tx, notify_cap.offset, notify_cap.notify_mult);
    let rx_dma = ctx.alloc_dma(DMA_PAGES * crate::mm::PAGE).map_err(VirtioError::Ctx)?;
    let rx_bus = ctx.bus_addr(rx_dma).map_err(VirtioError::Ctx)?;
    let (rx_qsize, noff_rx, rx_enable_readback, rx_addr_readback) =
        setup_vq(&ctx, mmio, cc, rx_dma, rx_bus, NET_QUEUE_RX, O_RDESC, O_RAVAIL, O_RUSED)?;
    let rx_notify = notify_addr(noff_rx, notify_cap.offset, notify_cap.notify_mult);
    ctx.write8(mmio, cc + CC_STATUS, ACKNOWLEDGE | DRIVER | FEATURES_OK | DRIVER_OK)
        .map_err(VirtioError::Ctx)?;
    // ADR-765：先投首个 RX 缓冲，再编程 MSI-X 条目与队列向量（条目从遮到放会触发 QEMU 的
    // `msix_unmask_vector`）；若 MSI-X 不可用则停在这里，`poll_once`/`receive` 仍能轮询。
    rx_post(&ctx, rx_dma, rx_bus, rx_qsize, mmio, rx_notify)?;
    let rx_irq = arm_net_rx_irq(&ctx, mmio, cc);
    if rx_irq.is_some() {
        NET_RX_IRQ_ARMED.store(true, Ordering::Release);
    }

    let net = Net {
        ctx,
        mmio,
        dma,
        bus,
        rx_dma,
        rx_bus,
        rx_notify,
        rx_qsize,
        rx_enable_readback,
        rx_addr_readback,
        qindex: NET_QUEUE_TX,
        notify,
        notify_mult: notify_cap.notify_mult,
        noff_rx,
        noff_tx,
        qsize,
        enable_readback,
        addr_readback,
        num_queues,
        mac,
        mac_width_ok,
        pairs_width_ok,
        mtu,
        max_pairs,
        link,
        cfg_len,
        cfg_raw,
        df0,
        bdf: dev.bdf,
        device_id: dev.device,
        class: dev.class(),
        rx_irq,
    };
    let _ = NET_DEV.init(net);
    Ok(())
}

pub fn net_info() -> Option<NetInfo> {
    if NET_DEV.get().is_none() {
        return crate::driver::e1000::info().map(|d| NetInfo {
            bdf: d.bdf,
            device_id: d.device_id,
            class: d.class,
            qsize: 0,
            notify: 0,
            notify_mult: 0,
            noff_rx: 0,
            noff_tx: 0,
            rx_qsize: 8,
            rx_notify: 0,
            rx_enable_readback: 0,
            rx_addr_readback: None,
            enable_readback: 0,
            addr_readback: None,
            num_queues: 0,
            mac: d.mac,
            mac_width_ok: true,
            pairs_width_ok: None,
            mtu: d.mtu,
            max_pairs: 0,
            link: d.link,
            cfg_len: 0,
            cfg_raw: [0; 16],
            df0: 0,
            lease_secs: d.lease_secs,
            lease_age_secs: d.lease_age_secs,
            dhcp_server: d.dhcp_server,
        });
    }
    NET_DEV.get().map(|d| NetInfo {
        bdf: d.bdf,
        device_id: d.device_id,
        class: d.class,
        qsize: d.qsize,
        notify: d.notify,
        notify_mult: d.notify_mult,
        noff_rx: d.noff_rx,
        noff_tx: d.noff_tx,
        rx_qsize: d.rx_qsize,
        rx_notify: d.rx_notify,
        rx_enable_readback: d.rx_enable_readback,
        rx_addr_readback: d.rx_addr_readback,
        enable_readback: d.enable_readback,
        addr_readback: d.addr_readback,
        num_queues: d.num_queues,
        mac: d.mac,
        mac_width_ok: d.mac_width_ok,
        pairs_width_ok: d.pairs_width_ok,
        mtu: d.mtu,
        max_pairs: d.max_pairs,
        link: d.link,
        cfg_len: d.cfg_len,
        cfg_raw: d.cfg_raw,
        df0: d.df0,
        lease_secs: 0,
        lease_age_secs: 0,
        dhcp_server: [0; 4],
    })
}

/// 当前网卡的 IPv4 配置 `(本机地址, 网关, 掩码, DNS)`。
/// virtio-net 沿用既有 QEMU user-net 常量；e1000 返回初始化时 DHCP 拿到的值。
pub fn net_routes() -> ([u8; 4], [u8; 4], [u8; 4], [u8; 4]) {
    if NET_DEV.get().is_none() && crate::driver::e1000::bound() {
        // ADR-791：e1000 之后是 DHCP 配置的唯一来源；DHCP 失败时返回全 0，
        // 不再回退到 QEMU user-net 的 10.0.2.x 常量（那会在 VMware/无链路时撒谎）。
        return crate::driver::e1000::ip_config()
            .unwrap_or(([0; 4], [0; 4], [0; 4], [0; 4]));
    }
    (DHCP_GUEST_IP, NET_GATEWAY_IP, NET_SUBNET_MASK, NET_DNS_IP)
}

/// 凑一帧：目的(6) 源(6) 类型(2) 图案(46)。源地址用的是**从设备配置空间读回来的那个 MAC**，
/// 所以这一帧里没有一个是"我顺手写死的地址"。图案带 `seq` ⇒ 两帧逐字节不同。
pub fn build_frame(seq: u32, mac: &[u8; 6]) -> ([u8; NET_FRAME_BYTES], u64) {
    let mut f = [0u8; NET_FRAME_BYTES];
    f[0..6].copy_from_slice(&NET_DST);
    f[6..12].copy_from_slice(mac);
    f[12..NET_HEAD_BYTES].copy_from_slice(&NET_TYPE);
    for j in 0..NET_PAYLOAD_BYTES {
        f[NET_HEAD_BYTES + j] = net_payload_byte(j, seq);
    }
    let h = crate::ahci::fnv1a64(&f);
    (f, h)
}

/// 发一帧：头与帧体两段描述符（都在设备可读方向），敲门写的是队列号，有界等 `used.idx` 前进。
pub fn send_frame(seq: u32) -> Result<Frame, VirtioError> {
    let (frame, _) = bn(|d| Ok(build_frame(seq, &d.mac)))?;
    let mut f = send_raw(&frame)?;
    f.seq = seq; // `send_raw` 只管字节，序号是这一层加回去的（判据里"第几帧"要用它）
    Ok(f)
}

/// 把任意一段字节发出去（`seq` 只用于回执读数里的那一格，不参与内容）。
/// 有了这一格，用例才能发"对端看得懂的东西"（ARP 请求），而不是只发图案。
pub fn send_raw(frame: &[u8]) -> Result<Frame, VirtioError> {
    if frame.len() > NET_TX_MAX {
        return Err(VirtioError::BadLen(frame.len()));
    }
    let hash = crate::ahci::fnv1a64(frame);
    if NET_DEV.get().is_none() {
        crate::driver::e1000::send_raw(frame)?;
        return Ok(Frame {
            seq: 0,
            len: frame.len(),
            hash,
            avail_idx: 0,
            used_idx: 0,
            used_id: 0,
            used_len: frame.len() as u32,
            hash_after: hash,
        });
    }
    let f = bn(|d| {
        let c = &d.ctx;
        let (mmio, dma, qsize) = (d.mmio, d.dma, d.qsize as usize);
        // 头：全零。`flags/gso_type/hdr_len/gso_size/csum_start/csum_offset` 全取"没有卸载"
        c.dma_fill(dma, O_NHDR, 0, NET_HDR_ROOM).map_err(VirtioError::Ctx)?;
        c.dma_copy_in(dma, O_NFRAME, frame).map_err(VirtioError::Ctx)?;
        put_desc(c, dma, O_DESC, 0, d.bus + O_NHDR as u64, NET_HDR_BYTES as u32, DESC_F_NEXT, 1)?;
        put_desc(c, dma, O_DESC, 1, d.bus + O_NFRAME as u64, frame.len() as u32, 0, 0)?;
        let avail = c.dma_read16(dma, O_AVAIL + 2).map_err(VirtioError::Ctx)?;
        let slot = usize::from(avail % qsize as u16) * 2;
        c.dma_write16(dma, O_AVAIL + 4 + slot, 0).map_err(VirtioError::Ctx)?;
        c.dma_write16(dma, O_AVAIL + 2, avail.wrapping_add(1)).map_err(VirtioError::Ctx)?;
        c.write16(mmio, d.notify, d.qindex).map_err(VirtioError::Ctx)?;
        let seen = NET_USED_SEEN.load(core::sync::atomic::Ordering::Relaxed) as u16;
        let got = wait_u16(|| c.dma_read16(dma, O_USED + 2), |v| v != seen, 2000)
            .ok_or(VirtioError::UsedTimeout)?;
        let eslot = usize::from(seen % qsize as u16) * 8;
        let used_id = c.dma_read32(dma, O_USED + 4 + eslot).map_err(VirtioError::Ctx)?;
        let used_len = c.dma_read32(dma, O_USED + 4 + eslot + 4).map_err(VirtioError::Ctx)?;
        NET_USED_SEEN.store(u32::from(got), core::sync::atomic::Ordering::Relaxed);
        // 回执之后把发出去的那段字节再读回来：TX 方向设备只许读，改了就是地址摆重了
        let mut back = [0u8; NET_TX_MAX];
        c.dma_copy_out(dma, O_NFRAME, &mut back[..frame.len()]).map_err(VirtioError::Ctx)?;
        Ok(Frame {
            seq: 0,
            len: frame.len(),
            hash,
            avail_idx: avail,
            used_idx: got,
            used_id,
            used_len,
            hash_after: crate::ahci::fnv1a64(&back[..frame.len()]),
        })
    })?;
    // ADR-839：TX 帧只在这里计一次（e1000 路径已在 e1000::send_raw_net 内计）。
    note_net_tx(frame.len());
    Ok(f)
}

// ADR-166 决策 1：协议实现已搬到 `network/proto.rs`，帧布局常量也一起下沉。
//
// **依赖方向是 `driver → network` 单向**：驱动把收到的字节交给协议层解，
// 反向（`network` 反过来 use 驱动）会凑成双向边 ⇒ `network` 进环 A。
//
// 下面这些 `pub use` 是**对外承诺的路径**（`virtio::NET_FRAME_BYTES` 这类），
// 判定表与 ktest 的调用点因此一字不改——搬动时改调用点容易连带改日志文本，
// 而判定表第 32/33 行按 `net: 帧 seq=…` 这类中文锚点匹配，改文本会让判据静默读成零条。
#[allow(unused_imports)] // 默认档无调用点，net/handle 等特性档经 virtio:: 路径引用（兼容重导出）
pub use crate::network::proto::{
    ARP_FRAME_BYTES, ARP_HTYPE_ETH, ARP_LEN, ARP_PTYPE_IPV4,
    ARP_REPLY, ARP_REQUEST, ARP_TABLE_MAX, ArpReply,
    ArpStats, BOOTREPLY, BOOTREQUEST, DHCP_ACK,
    DHCP_CLIENT_PORT, DHCP_DISCOVER, DHCP_FRAME_BYTES, DHCP_GUEST_IP,
    DHCP_MAGIC, DHCP_OFFER, DHCP_SERVER_PORT, DHCP_XID,
    DNS_CLIENT_PORT, DNS_FRAME_BYTES, DNS_FRAME_MAX, DNS_NAME_MAX, DNS_QCLASS_IN,
    DNS_QTYPE_A, DNS_QUERY_PORT, DnsReply, ICMP_ECHO_ID,
    ICMP_ECHO_REPLY, ICMP_ECHO_REQUEST, ICMP_FRAME_BYTES, ICMP_PAYLOAD,
    IcmpReply, NET_ADD, NET_DNS_IP, NET_DST,
    NET_FRAME_BYTES, NET_GATEWAY_IP, NET_HEAD_BYTES, NET_MUL,
    NET_PAYLOAD_BYTES, NET_SUBNET_MASK, NET_TX_MAX, NET_TYPE,
    NET_TYPE_ARP, NET_TYPE_ICMP, NET_TYPE_IPV4, NET_XOR,
    OPT_END, OPT_MSG_TYPE, OPT_PAD, OPT_ROUTER,
    OPT_SUBNET_MASK, Reply, arp_learn, arp_learn_from_frame,
    arp_len, arp_lookup, arp_read_from, arp_stats,
    build_arp_request, build_arp_request_for, build_dhcp_discover, build_dhcp_request,
    build_dns_query, build_dns_query_name, build_dns_query_to,
    build_icmp_echo_request, is_local_subnet, next_hop, parse_arp_reply,
    parse_dns_reply, parse_icmp_reply, parse_reply,
};

static RX_USED_SEEN: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
static NET_RX_IRQ_ARMED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
static NET_RX_IRQ_CALLS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static NET_RX_IRQ_POST_DROPS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static NET_RX_FRAMES: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
// ADR-839：L2 帧级收发累计（KiB/s 吞吐由 AUI 对两拍差值换算）。
static NET_RX_BYTES: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static NET_TX_BYTES: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static NET_RX_PACKETS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static NET_TX_PACKETS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static NET_RX_TAP_DROPS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static NET_RX_PENDING: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
static RX_TAP_COUNT: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// 一帧接收读数（ADR-765）。字段与旧 `receive` 五元组一一对应。
#[derive(Clone, Copy)]
pub struct NetRxFrame {
    pub data: [u8; RX_MAX_BYTES],
    pub len: usize,
    pub used_idx: u16,
    pub used_len: u32,
    pub used_id: u32,
}

const EMPTY_RX_FRAME: NetRxFrame = NetRxFrame {
    data: [0u8; RX_MAX_BYTES], len: 0, used_idx: 0, used_len: 0, used_id: 0,
};

/// RX 中断与下半部统计（ADR-765）。
#[derive(Clone, Copy, Debug)]
pub struct NetRxStats {
    pub armed: bool,
    pub irq_calls: u64,
    pub frames: u64,
    pub tap_drops: u64,
    pub post_drops: u64,
}

/// 网卡收发累计（ADR-839，L2 帧字节/包数；无网卡时全 0）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NetTraffic {
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub rx_packets: u64,
    pub tx_packets: u64,
}

/// 读网卡收发累计（Relaxed 原子读，无锁、零分配）。
pub fn net_traffic() -> NetTraffic {
    NetTraffic {
        rx_bytes: NET_RX_BYTES.load(core::sync::atomic::Ordering::Relaxed),
        tx_bytes: NET_TX_BYTES.load(core::sync::atomic::Ordering::Relaxed),
        rx_packets: NET_RX_PACKETS.load(core::sync::atomic::Ordering::Relaxed),
        tx_packets: NET_TX_PACKETS.load(core::sync::atomic::Ordering::Relaxed),
    }
}

/// 记一次成功发送（供 virtio 与 e1000 路径内部调用；每帧只调一次）。
pub(crate) fn note_net_tx(bytes: usize) {
    NET_TX_BYTES.fetch_add(bytes as u64, core::sync::atomic::Ordering::Relaxed);
    NET_TX_PACKETS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
}

/// 记一次成功接收（供 virtio 与 e1000 路径内部调用；每帧只调一次）。
pub(crate) fn note_net_rx(bytes: usize) {
    NET_RX_BYTES.fetch_add(bytes as u64, core::sync::atomic::Ordering::Relaxed);
    NET_RX_PACKETS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
}

const RX_TAP_CAP: usize = 8;

struct RxTap {
    slots: [NetRxFrame; RX_TAP_CAP],
    head: usize,
    len: usize,
    drops: u64,
}

static RX_STATE: IrqSpinLock<RxTap> = IrqSpinLock::new(
    RANK_NET_RX,
    RxTap { slots: [EMPTY_RX_FRAME; RX_TAP_CAP], head: 0, len: 0, drops: 0 },
);

/// 顶半部（ADR-765）：只计数、置待收、把工作推给下半部队列；不取 `RANK_NET`/`RANK_NET_RX`、
/// 不调 `deliver_frame`、不分配、不打日志。
fn virtio_net_rx_isr() -> bool {
    NET_RX_IRQ_CALLS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    NET_RX_PENDING.store(true, core::sync::atomic::Ordering::Release);
    if !crate::time::timer::post(crate::time::timer::Kind::NetRx, 0) {
        NET_RX_IRQ_POST_DROPS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    }
    true
}

/// 给 RX 队列 0 武装 MSI-X 条目 1（仿 `msix_probe_at` 的既有顺序）。失败返回 None 并让
/// `bind_net` 回退纯轮询；成功返回的 `IrqHandle` 由 `Net.rx_irq` 持有（不在探测末尾释放）。
fn arm_net_rx_irq(ctx: &DriverCtx, mmio: MmioHandle, cc: usize) -> Option<IrqHandle> {
    let dev = ctx.device();
    let mx = match dev.irq_caps().msix {
        Some(mx) => mx,
        None => return None,
    };
    if mx.table_size < 2 {
        return None;
    }
    let th = ctx.map_mmio(mx.table_bir).ok()?;
    let ctrl_off = u32::from(mx.off);
    let table_off = mx.table_off as usize;

    // ① 全遮：先确认“遮上”这件事设备认。
    set_fn_mask(&dev, ctrl_off, true);
    let mut masked_ok = true;
    for i in 0..mx.table_size as usize {
        if ctx.write32(th, table_off + i * MSIX_ENTRY_BYTES + 12, MSIX_CTRL_MASK).is_err() {
            masked_ok = false;
            break;
        }
    }
    if !masked_ok || count_masked(ctx, th, table_off, mx.table_size).ok() != Some(mx.table_size) {
        let _ = ctx.release_mmio(th);
        return None;
    }

    // ② 认领向量，写条目 1，读回核对。
    let h = match ctx.request_irq(virtio_net_rx_isr) {
        Ok(h) => h,
        Err(_) => {
            let _ = ctx.release_mmio(th);
            return None;
        }
    };
    let (alo, ahi, data) = match ctx.irq_message(h) {
        Ok(v) => v,
        Err(_) => {
            let _ = ctx.release_irq(h);
            let _ = ctx.release_mmio(th);
            return None;
        }
    };
    let e = MSIX_QUEUE0;
    let base = table_off + e * MSIX_ENTRY_BYTES;
    let write_ok = ctx.write32(th, base, alo).is_ok()
        && ctx.write32(th, base + 4, ahi).is_ok()
        && ctx.write32(th, base + 8, data).is_ok()
        && ctx.write32(th, base + 12, 0).is_ok();
    let back_ok = write_ok
        && ctx.read32(th, base).ok() == Some(alo)
        && ctx.read32(th, base + 4).ok() == Some(ahi)
        && ctx.read32(th, base + 8).ok() == Some(data)
        && ctx.read32(th, base + 12).ok().map(|v| v & MSIX_CTRL_MASK == 0).unwrap_or(false);
    if !back_ok {
        let _ = ctx.release_irq(h);
        let _ = ctx.release_mmio(th);
        return None;
    }

    // ③ 解除全遮后对条目 1 做一次「遮→放」翻转（QEMU 只在翻转时 unmask 向量）。
    set_fn_mask(&dev, ctrl_off, false);
    let unmask_ok = ctx.write32(th, base + 12, MSIX_CTRL_MASK).is_ok()
        && ctx.write32(th, base + 12, 0).is_ok();
    if !unmask_ok {
        let _ = ctx.write32(th, base + 12, MSIX_CTRL_MASK);
        let _ = set_fn_mask(&dev, ctrl_off, true);
        let _ = ctx.release_irq(h);
        let _ = ctx.release_mmio(th);
        return None;
    }

    // ④ 选 RX 队列 0，把它的通知向量指向条目 1，读回确认。
    let q_ok = ctx.write16(mmio, cc + CC_QUEUE_SELECT, NET_QUEUE_RX).is_ok()
        && ctx.write16(mmio, cc + CC_QUEUE_MSIX, e as u16).is_ok()
        && ctx.read16(mmio, cc + CC_QUEUE_MSIX).ok() == Some(e as u16);
    if !q_ok {
        let _ = ctx.write16(mmio, cc + CC_QUEUE_MSIX, MSIX_NO_VECTOR);
        let _ = ctx.write32(th, base + 12, MSIX_CTRL_MASK);
        let _ = set_fn_mask(&dev, ctrl_off, true);
        let _ = ctx.release_irq(h);
        let _ = ctx.release_mmio(th);
        return None;
    }
    let _ = ctx.release_mmio(th);
    Some(h)
}

/// 填哨兵、重写描述符链并挂到 RX avail ring，再敲 RX 队列门。
/// 调用方持 `RX_STATE`（或 `bind_net` 初始化阶段）。
fn rx_post(
    c: &DriverCtx,
    dma: DmaHandle,
    rx_bus: u64,
    rx_qsize: u16,
    mmio: MmioHandle,
    rx_notify: usize,
) -> Result<(), VirtioError> {
    let qsize = rx_qsize as usize;
    if qsize == 0 {
        return Err(VirtioError::BadQueue(rx_qsize));
    }
    c.dma_fill(dma, O_RDATA, 0xEE, RX_MAX_BYTES).map_err(VirtioError::Ctx)?;
    put_desc(c, dma, O_RDESC, 0, rx_bus + O_RHDR as u64, NET_HDR_BYTES as u32,
             DESC_F_NEXT | DESC_F_WRITE, 1)?;
    put_desc(c, dma, O_RDESC, 1, rx_bus + O_RDATA as u64, RX_MAX_BYTES as u32,
             DESC_F_WRITE, 0)?;
    let avail = c.dma_read16(dma, O_RAVAIL + 2).map_err(VirtioError::Ctx)?;
    let slot = usize::from(avail % qsize as u16) * 2;
    c.dma_write16(dma, O_RAVAIL + 4 + slot, 0).map_err(VirtioError::Ctx)?;
    c.dma_write16(dma, O_RAVAIL + 2, avail.wrapping_add(1)).map_err(VirtioError::Ctx)?;
    c.write16(mmio, rx_notify, NET_QUEUE_RX).map_err(VirtioError::Ctx)?;
    Ok(())
}

/// 消费一个已完成的 RX 条目并把缓冲重新挂给设备。锁内只做 DMA/MMIO；失败路径不分配。
fn rx_poll_with(d: &Net) -> Result<Option<NetRxFrame>, VirtioError> {
    let c = &d.ctx;
    let _guard = RX_STATE.lock();
    let qsize = d.rx_qsize as usize;
    let seen = RX_USED_SEEN.load(core::sync::atomic::Ordering::Relaxed) as u16;
    let got = c.dma_read16(d.rx_dma, O_RUSED + 2).map_err(VirtioError::Ctx)?;
    if got == seen {
        return Ok(None);
    }
    let eslot = usize::from(seen % qsize as u16) * 8;
    let used_id = c.dma_read32(d.rx_dma, O_RUSED + 4 + eslot).map_err(VirtioError::Ctx)?;
    let used_len = c.dma_read32(d.rx_dma, O_RUSED + 4 + eslot + 4).map_err(VirtioError::Ctx)?;
    RX_USED_SEEN.store(u32::from(seen.wrapping_add(1)), core::sync::atomic::Ordering::Release);
    // 下界：设备写的长度连头都不够；上界：不许越过我们给的缓冲。坏长度也先把缓冲重挂回去。
    if used_len <= NET_HDR_BYTES as u32 {
        rx_post(c, d.rx_dma, d.rx_bus, d.rx_qsize, d.mmio, d.rx_notify)?;
        return Err(VirtioError::BadLen(used_len as usize));
    }
    let n = (used_len as usize - NET_HDR_BYTES).min(RX_MAX_BYTES);
    let mut frame = NetRxFrame {
        data: [0u8; RX_MAX_BYTES], len: n, used_idx: got, used_len, used_id,
    };
    c.dma_copy_out(d.rx_dma, O_RDATA, &mut frame.data[..n]).map_err(VirtioError::Ctx)?;
    rx_post(c, d.rx_dma, d.rx_bus, d.rx_qsize, d.mmio, d.rx_notify)?;
    NET_RX_FRAMES.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    // ADR-839：RX 帧只在这里计一次（e1000 路径在 e1000::poll_rx_locked 内计）。
    note_net_rx(n);
    NET_RX_PENDING.store(false, core::sync::atomic::Ordering::Release);
    Ok(Some(frame))
}

/// 取一个设备已写好的接收帧（无则 `Ok(None)`）；消费后立即重挂缓冲。
pub fn rx_poll_raw() -> Result<Option<NetRxFrame>, VirtioError> {
    if NET_DEV.get().is_none() {
        return crate::driver::e1000::poll_rx_raw().map(|o| {
            o.map(|(data, len)| NetRxFrame { data, len, used_idx: 0, used_len: len as u32, used_id: 0 })
        });
    }
    bn(|d| rx_poll_with(d))
}

/// 把已消费帧放进 8 格 tap FIFO（保留原始帧副本给 `receive`/ktests）；满丢最旧并计数。
pub fn rx_push_tap(frame: &NetRxFrame) {
    let mut g = RX_STATE.lock();
    let t = g.get();
    if t.len >= RX_TAP_CAP {
        t.head = (t.head + 1) % RX_TAP_CAP;
        t.len -= 1;
        t.drops += 1;
        NET_RX_TAP_DROPS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    }
    let idx = (t.head + t.len) % RX_TAP_CAP;
    t.slots[idx] = *frame;
    t.len += 1;
    RX_TAP_COUNT.store(t.len as u32, core::sync::atomic::Ordering::Release);
}

fn rx_take_tap() -> Option<NetRxFrame> {
    let mut g = RX_STATE.lock();
    let t = g.get();
    if t.len == 0 {
        return None;
    }
    let f = t.slots[t.head];
    t.head = (t.head + 1) % RX_TAP_CAP;
    t.len -= 1;
    RX_TAP_COUNT.store(t.len as u32, core::sync::atomic::Ordering::Release);
    Some(f)
}

/// `virtio-net` 非 `handles` 档的下半部：把设备已消费的帧搬进 tap FIFO。
pub fn rx_drain_tap() -> usize {
    let mut n = 0usize;
    for _ in 0..RX_TAP_CAP {
        match rx_poll_raw() {
            Ok(Some(f)) => {
                rx_push_tap(&f);
                n += 1;
            }
            Ok(None) | Err(_) => break,
        }
    }
    n
}

/// 有界等待一个 RX 事件（tap FIFO 非空或 `used.idx` 前进）；不依赖中断，可在 IF=0 下用。
pub fn rx_wait(wait_ms: u64) -> bool {
    if RX_TAP_COUNT.load(core::sync::atomic::Ordering::Acquire) > 0 {
        return true;
    }
    if NET_DEV.get().is_none() {
        if wait_ms == 0 {
            return RX_TAP_COUNT.load(core::sync::atomic::Ordering::Acquire) > 0
                || crate::driver::e1000::rx_ready();
        }
        let up = core::cell::Cell::new(false);
        let _ = wait_u16(
            || {
                if RX_TAP_COUNT.load(core::sync::atomic::Ordering::Acquire) > 0
                    || crate::driver::e1000::rx_ready()
                {
                    up.set(true);
                }
                Ok(if up.get() { 1 } else { 0 })
            },
            |v| v != 0,
            wait_ms,
        );
        return up.get();
    }
    bn(|d| {
        let seen = RX_USED_SEEN.load(core::sync::atomic::Ordering::Relaxed) as u16;
        let _ = wait_u16(
            || {
                if RX_TAP_COUNT.load(core::sync::atomic::Ordering::Acquire) > 0 {
                    Ok(seen.wrapping_add(1))
                } else {
                    d.ctx.dma_read16(d.rx_dma, O_RUSED + 2)
                }
            },
            |v| v != seen,
            wait_ms,
        );
        Ok(RX_TAP_COUNT.load(core::sync::atomic::Ordering::Acquire) > 0
            || d.ctx.dma_read16(d.rx_dma, O_RUSED + 2).map(|v| v != seen).unwrap_or(false))
    })
    .unwrap_or(false)
}

/// 取一帧接收数据（ADR-765：常驻 posted 单缓冲 + 8 格 tap FIFO + 有界等）。
/// 返回 `(缓冲, 帧长, used.idx, used.len, used.id)`；`wait_ms == 0` 只做非阻塞尝试。
pub fn receive(wait_ms: u64) -> Result<([u8; RX_MAX_BYTES], usize, u16, u32, u32), VirtioError> {
    if let Some(f) = rx_take_tap() {
        return Ok((f.data, f.len, f.used_idx, f.used_len, f.used_id));
    }
    if NET_DEV.get().is_none() {
        return crate::driver::e1000::receive(wait_ms);
    }
    bn(|d| {
        if let Some(f) = rx_poll_with(d)? {
            return Ok((f.data, f.len, f.used_idx, f.used_len, f.used_id));
        }
        if wait_ms > 0 {
            let seen = RX_USED_SEEN.load(core::sync::atomic::Ordering::Relaxed) as u16;
            let _ = wait_u16(
                || {
                    if RX_TAP_COUNT.load(core::sync::atomic::Ordering::Acquire) > 0 {
                        Ok(seen.wrapping_add(1))
                    } else {
                        d.ctx.dma_read16(d.rx_dma, O_RUSED + 2)
                    }
                },
                |v| v != seen,
                wait_ms,
            );
            if let Some(f) = rx_take_tap() {
                return Ok((f.data, f.len, f.used_idx, f.used_len, f.used_id));
            }
            if let Some(f) = rx_poll_with(d)? {
                return Ok((f.data, f.len, f.used_idx, f.used_len, f.used_id));
            }
        }
        Err(VirtioError::UsedTimeout)
    })
}

/// RX 中断统计（ADR-765 判据用）。
pub fn net_rx_stats() -> NetRxStats {
    if NET_DEV.get().is_none() {
        return NetRxStats {
            armed: false,
            irq_calls: 0,
            frames: crate::driver::e1000::rx_frames(),
            tap_drops: NET_RX_TAP_DROPS.load(core::sync::atomic::Ordering::Relaxed),
            post_drops: 0,
        };
    }
    NetRxStats {
        armed: NET_RX_IRQ_ARMED.load(core::sync::atomic::Ordering::Acquire),
        irq_calls: NET_RX_IRQ_CALLS.load(core::sync::atomic::Ordering::Relaxed),
        frames: NET_RX_FRAMES.load(core::sync::atomic::Ordering::Relaxed),
        tap_drops: NET_RX_TAP_DROPS.load(core::sync::atomic::Ordering::Relaxed),
        post_drops: NET_RX_IRQ_POST_DROPS.load(core::sync::atomic::Ordering::Relaxed),
    }
}

/// 已认领 RX 向量的 `(到过处理函数, 认领)` 计数；未武装/无设备回 None。
pub fn net_rx_irq_counts() -> Option<(usize, usize)> {
    let d = NET_DEV.get()?;
    let h = d.rx_irq?;
    d.ctx.irq_counts(h).ok()
}

// ---------------------------------------------------------------------------
// L3-B：virtio 的 MSI-X 表条目（变体 `virtio-msix-probe` 才跑；能力本身常驻）

/// MSI-X 每条目 16 字节：地址低半、地址高半、数据、向量控制（bit0 = mask）
pub const MSIX_ENTRY_BYTES: usize = 16;
pub const MSIX_CTRL_MASK: u32 = 1;
/// 表里给第一条队列用的条目号（virtio 的惯例：0 给配置变化，1 起给队列）
pub const MSIX_QUEUE0: usize = 1;
/// virtio 的"这条不分配向量"写法
pub const MSIX_NO_VECTOR: u16 = 0xFFFE;

/// MSI-X 编程一轮的全部读数。**每个字段都是设备自己给的**，不是我以为的偏移。
#[derive(Clone, Copy, Debug)]
pub struct MsixProbe {
    pub table_size: u16,
    pub bir: u8,
    pub table_off: u32,
    pub cap_off: u8,
    pub vector: u8,
    pub entry: usize,
    /// 全遮之后读到"已遮"的条目数（该等于 table_size）
    pub masked_all: u16,
    /// 写下去的三个 DWORD 与读回来的四个 DWORD（第四个是向量控制）
    pub want: [u32; 3],
    pub back: [u32; 4],
    /// 解除全遮后：function mask 是否真的关了、仍遮着的条目数（该等于 table_size - 1）
    pub fn_mask_off: bool,
    pub masked_rest: u16,
    /// `queue_msix_vector` 写下去读回来的是条目号本身
    pub qvector_back: u16,
    /// 撤销认领并重遮之后：该回到 table_size
    pub re_masked: u16,
    /// 一次真读盘期间：这一发到过处理函数手里几次、处理函数认领了几次、内容对不对
    pub calls: usize,
    pub claims: usize,
    pub content_ok: bool,
    pub flag_seen: bool,
    /// 读完之后为那一发旗子等了多久（自旋轮数）。0 = 立刻看到；等待上限是
    /// `MSIX_WAIT_CYCLES`（20e9 TSC 周期，2GHz 保守折算 ≈10 秒）。修复㉕：
    /// 旧固定 200,000 轮在共享 KVM 宿主暂停 vCPU 数秒时把正常中断判成"没到"
    /// （grind 试跑 #1 shard9 run-110 `t_virtio_two` msix=false 即此形；
    /// run #187 实测单次停顿 ≈2.8s）。见 ADR-079 补记六。
    pub waited: u32,
}

static MSIX_FLAG: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// MSI-X 旗子等待上限（TSC 周期）：20e9 按 2GHz 保守折算 ≈10 秒。修复㉕，
/// 理由与取值见 `MsixProbe::waited` 的文档与 ADR-079 补记六。
const MSIX_WAIT_CYCLES: u64 = 20_000_000_000;

/// 顶半：只立旗与记一笔，**不**在里头发命令，也不在里头发结论——
/// 认领与否由 `used.idx` 的读数决定（AHCI 那格的递归教训在这里同一形状适用）。
fn virtio_msix_isr() -> bool {
    MSIX_FLAG.store(true, Ordering::Release);
    true
}

/// 数 vector_control 的 bit0 为 1 的条目。
fn count_masked(ctx: &DriverCtx, th: MmioHandle, table_off: usize, n: u16) -> Result<u16, VirtioError> {
    let mut c = 0u16;
    for i in 0..n as usize {
        let v = ctx
            .read32(th, table_off + i * MSIX_ENTRY_BYTES + 12)
            .map_err(VirtioError::Ctx)?;
        if v & MSIX_CTRL_MASK != 0 {
            c += 1;
        }
    }
    Ok(c)
}

/// 功能掩码位的读写。Message Control 在能力头 +2 的那个 word；用 dword 访问时**只动高半**：
/// 低半是 cap id 与 next 指针，那是只读的，写进去就是把能力链拆了。返回读回来的 mask 位。
fn set_fn_mask(dev: &pci::Dev, ctrl_off: u32, on: bool) -> bool {
    let dword = dev.cfg32(ctrl_off);
    let ctrl = (dword >> 16) & 0xFFFF;
    // 实验：解除功能掩码时同时置 **bit15 = MSI-X Enable**（QEMU 的 `msix_enabled()`
    // 读的是这一位与 function-mask 两个条件；只清 bit14 而 bit15 从来没置过，
    // 设备侧就会退到 INTx 那条线，而那根线的 RTE 今天没编程 ⇒ 一发都不到 guest）。
    let new = if on {
        ctrl | (1 << 14)
    } else {
        (ctrl & !(1 << 14)) | (1 << 15)
    };
    dev.cfg_write(ctrl_off, (dword & 0xFFFF) | (new << 16));
    (((dev.cfg32(ctrl_off) >> 16) & 0xFFFF) >> 14) & 1 != 0
}

/// MSI-X 编程一轮：全遮 → 认领 → 写条目 → 读回 → 解除全遮 → 交给设备 → 真读一次盘 → 撤销并重遮。
///
/// 两处顺序不许换：**先遮再改表**（改表途中设备正在发这一发，就会读到半新半旧的条目）；
/// **撤销之后重遮**（留一条 unmasked 而没人认领的条目 = 把中断扔进没人数的账里）。
pub fn msix_probe() -> Result<MsixProbe, VirtioError> {
    msix_probe_at(0)
}

/// 对第 `i` 台设备（ADR-112 的槽号）做同一套 MSI-X 表编程与一次真读。
/// 两台并存时两条都必须能各自编、各自收——§372 记的"MSI-X 只对第 0 台"由它关掉。
pub fn msix_probe_at(i: usize) -> Result<MsixProbe, VirtioError> {
    b_at(i, |bd| {
        let ctx = &bd.ctx;
        let dev = ctx.device();
        let caps = dev.irq_caps();
        let mx = caps.msix.ok_or(VirtioError::NoMsixCap)?;
        if mx.table_size < 2 {
            return Err(VirtioError::MsixTooSmall(mx.table_size));
        }
        let th = ctx.map_mmio(mx.table_bir).map_err(VirtioError::Ctx)?;
        let ctrl_off = u32::from(mx.off);
        let table_off = mx.table_off as usize;

        // ① 全遮：先确认"遮上"这件事设备认
        set_fn_mask(&dev, ctrl_off, true);
        for i in 0..mx.table_size as usize {
            ctx.write32(th, table_off + i * MSIX_ENTRY_BYTES + 12, MSIX_CTRL_MASK)
                .map_err(VirtioError::Ctx)?;
        }
        let masked_all = count_masked(ctx, th, table_off, mx.table_size)?;

        // ② 认领一颗向量，把核内算好的消息取回来，写进条目
        let h = ctx.request_irq(virtio_msix_isr).map_err(VirtioError::Ctx)?;
        let (alo, ahi, data) = ctx.irq_message(h).map_err(VirtioError::Ctx)?;
        let e = MSIX_QUEUE0;
        let base = table_off + e * MSIX_ENTRY_BYTES;
        ctx.write32(th, base, alo).map_err(VirtioError::Ctx)?;
        ctx.write32(th, base + 4, ahi).map_err(VirtioError::Ctx)?;
        ctx.write32(th, base + 8, data).map_err(VirtioError::Ctx)?;
        ctx.write32(th, base + 12, 0).map_err(VirtioError::Ctx)?;
        let back = [
            ctx.read32(th, base).map_err(VirtioError::Ctx)?,
            ctx.read32(th, base + 4).map_err(VirtioError::Ctx)?,
            ctx.read32(th, base + 8).map_err(VirtioError::Ctx)?,
            ctx.read32(th, base + 12).map_err(VirtioError::Ctx)?,
        ];

        // ③ 解除全遮。顺序假设的验证：QEMU 只在 `msix_table_write` 里对"从遮到不遮"那一次
        //    翻转做 `msix_unmask_vector`，而功能掩码开着时 `msix_is_masked()` 恒真 ⇒ 那次翻转被吞。
        //    所以这里解除功能掩码之后，**再翻一次目标条目的 ctrl**，让它作为一次真正的解除被看见。
        set_fn_mask(&dev, ctrl_off, false);
        ctx.write32(th, base + 12, MSIX_CTRL_MASK).map_err(VirtioError::Ctx)?;
        ctx.write32(th, base + 12, 0).map_err(VirtioError::Ctx)?;
        let dword = dev.cfg32(ctrl_off);
        let fn_mask_off = ((dword >> 30) & 1) == 0;
        let masked_rest = count_masked(ctx, th, table_off, mx.table_size)?;

        // ④ 把这条向量交给设备：队列 0 的完成通知走条目 e（写下去读回来）
        ctx.write16(bd.mmio, bd.cc + CC_QUEUE_MSIX, e as u16)
            .map_err(VirtioError::Ctx)?;
        let qvector_back = ctx
            .read16(bd.mmio, bd.cc + CC_QUEUE_MSIX)
            .map_err(VirtioError::Ctx)?;

        // ⑤ 一次真读盘：投递到过处理函数几次、它认领了几次。
        //    `with_interrupts` 必须**覆盖读盘与等待整整两段**：旧写法只包住读盘，等待自旋在外面
        //    IF=0；轮询 used.idx 先看到完成、而 MSI-X 还挂在 LAPIC IRR 里时，旗子永远进不来
        //    （试跑#3 s4/s13 `t_virtio_two` `到过=0 认领=0 旗子=false`，满额 20e9 周期超时）。
        //    旗子也可能是在**别的 CPU 上被取走**（74b），所以窗口里还要有抢占点。
        MSIX_FLAG.store(false, Ordering::Release);
        let (c0, k0) = ctx.irq_counts(h).map_err(VirtioError::Ctx)?;
        let mut buf = [0u8; 512];
        // 修复㉕ 的上限保留：20e9 TSC 周期（2GHz 保守折算 ≈10 秒，与 smp::ap_deadline_cycles
        // 的未标定退路同值），宿主把 vCPU 线程换下时中断会迟到数秒；轮数计数保留作现场读数。
        // 周期读数走环外叶模块 instructions::rdtsc——driver -> time/arch 是 ADR-044 棘轮钉死的边。
        let (r, waited) = crate::arch::x86_64::apic::with_interrupts(|| {
            let r = read_block_at(i, 0, &mut buf);
            let mut waited = 0u32;
            let t0 = crate::instructions::rdtsc();
            while !MSIX_FLAG.load(Ordering::Acquire)
                && crate::instructions::rdtsc().wrapping_sub(t0) < MSIX_WAIT_CYCLES
            {
                core::hint::spin_loop();
                waited = waited.saturating_add(1);
            }
            (r, waited)
        });
        let (c1, k1) = ctx.irq_counts(h).map_err(VirtioError::Ctx)?;

        // ⑥ 撤销认领 → 队列改回"不分配向量" → 这条重新遮上（谁开的关谁负责关）
        let _ = ctx.write16(bd.mmio, bd.cc + CC_QUEUE_MSIX, MSIX_NO_VECTOR);
        let _ = ctx.write32(th, base + 12, MSIX_CTRL_MASK);
        let re_masked = count_masked(ctx, th, table_off, mx.table_size)?;
        if ctx.release_irq(h).is_err() {
            return Err(VirtioError::Ctx(DriverError::NoSuchHandle(h.slot)));
        }
        Ok(MsixProbe {
            table_size: mx.table_size,
            bir: mx.table_bir,
            table_off: mx.table_off,
            cap_off: mx.off,
            vector: h.vector,
            entry: e,
            masked_all,
            want: [alo, ahi, data],
            back,
            fn_mask_off,
            masked_rest,
            qvector_back,
            re_masked,
            calls: c1 - c0,
            claims: k1 - k0,
            content_ok: r.is_ok(),
            flag_seen: MSIX_FLAG.load(Ordering::Acquire),
            waited,
        })
    })
}
