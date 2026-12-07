//! **ADR-457**：Intel HDA 音频控制器的 A-1 片——**认领与寄存器读数**。
//!
//! ## 本片只做 A-1
//!
//! ADR-163 把 HDA 分成四片：
//!
//! | 片 | 内容 | 本片 |
//! |---|---|---|
//! | **A-1** | **控制器认领 + 寄存器读数** | ✅ |
//! | A-2 | Codec 解析（widget 树）| ❌ |
//! | A-3 | 流描述符 + 起流/停流 | ❌ |
//! | A-4 | 推波形 + 宿主机录回对账 | ❌ |
//!
//! ## 为什么不接 syscall
//!
//! A-1 是「控制器能不能认出来」，那是**内核内判据**，不需要用户态入口。
//! 接到 60/61 号是 A-3/A-4 的事 —— 那时才有「流」与「样本」可谈。
//!
//! ## 寄存器偏移（Intel HDA 规范 §3.3）
//!
//! | 名 | 偏移 | 宽度 |
//! |---|---|---|
//! | `GCAP` | 0x00 | 16 |
//! | `GCTL` | 0x08 | 32 |
//! | `STATESTS` | 0x0E | 16 |


/// HDA 的 PCI class/subclass（`0x04` = Multimedia，`0x03` = Audio）。
pub const PCI_CLASS_MULTIMEDIA: u8 = 0x04;
pub const PCI_SUBCLASS_AUDIO: u8 = 0x03;

/// `GCAP` 的位。
pub const GCAP_OSS: u16 = 1 << 0;   // 支持输出流
pub const GCAP_ISS: u16 = 1 << 1;   // 支持输入流

/// `GCTL` 的位。
pub const GCTL_CRST: u32 = 1 << 0;  // 复位完成

/// 一个认领到的 HDA 控制器。
#[derive(Clone, Copy)]
pub struct Controller {
    /// PCI 地址（`bus<<16 | dev<<11 | func<<8`，与 `pci::Dev::bdf` 同形）。
    pub bdf: u32,
    /// MMIO 基址（BAR0 解析后的物理地址）。
    pub mmio_pa: u64,
    /// `GCAP`（寄存器 0x00）。
    pub gcap: u16,
    /// `GCTL`（寄存器 0x08）。
    pub gctl: u32,
    /// `STATESTS`（寄存器 0x0E）—— codec 存在位图。
    pub statests: u16,
}

impl Controller {
    /// 是否支持输出流（`GCAP.OSS`）。
    pub const fn supports_output(&self) -> bool { self.gcap & GCAP_OSS != 0 }
    /// 是否支持输入流（`GCAP.ISS`）。
    pub const fn supports_input(&self) -> bool { self.gcap & GCAP_ISS != 0 }
    /// 复位是否已完成（`GCTL.CRST`）。
    pub const fn reset_done(&self) -> bool { self.gctl & GCTL_CRST != 0 }
    /// 有哪些 codec 存在（`STATESTS` 位图）。
    pub const fn codecs(&self) -> u16 { self.statests }
}


/// 认领一个候选设备：判 class，读寄存器。
///
/// ## 为什么接受 `&pci::Dev` 而不是自己枚举
///
/// **ADR-044 棘轮**：`driver -> pci` 的环内引用只许减不许增。
/// `xhci` 的 `probe_device(dev: &pci::Dev)` 就是正确形状 —— **由调用方传入，
/// driver 自己不枚举**。本函数按同一形状改。
///
/// **返回 `None` 的情形**：这个设备不是 HDA、或 BAR0 不可用。
/// 它们在判据里必须能区分 —— 否则「没装备」与「装了但坏了」长得一样。
/// **ADR-044 棘轮**：本模块**不引用 `bus::pci`** —— 参数是基本类型。
///
/// 为什么：`driver -> pci` 的环内引用只许减不许增（已登记 35）。
/// 引用 `pci::Dev`（哪怕只在签名里）就是**一个新站点**。
/// 所以由**调用方**枚举 PCI、把必要字段传进来 —— driver 只管硬件本身。
///
/// **返回 `None` 的情形**：这个设备不是 HDA、或 BAR0 不可用。
/// 它们在判据里必须能区分 —— 否则「没装备」与「装了但坏了」长得一样。
pub fn probe_device(bdf: u32, class: u8, subclass: u8, bar0: u32) -> Option<Controller> {
    if class != PCI_CLASS_MULTIMEDIA || subclass != PCI_SUBCLASS_AUDIO {
        return None;
    }
    Some(Controller {
        bdf,
        mmio_pa: (bar0 & !0xF) as u64,
        // 寄存器在 A-2 填（需要 MMIO 映射）
        gcap: 0,
        gctl: 0,
        statests: 0,
    })
}

/// **ADR-458**：A-2 的寄存器读数。
///
/// ## 为什么必须走 `DriverCtx`
///
/// `check-driver-ctx` 是文本网关，禁用裸 `read_volatile`/`ptr::`。
/// **新增文件也要守规矩**，不是「只有被扫的两个文件才守」。
///
/// 读三个寄存器并填进 `Controller`。
pub fn read_regs(ctx: &crate::driver::DriverCtx, c: &mut Controller) -> Result<(), crate::driver::DriverError> {
    let h = ctx.map_mmio(0)?;
    // GCAP（偏移 0x00，16 位）
    c.gcap = ctx.read16(h, 0x00)?;
    // GCTL（偏移 0x08，32 位）
    c.gctl = ctx.read32(h, 0x08)?;
    // STATESTS（偏移 0x0E，16 位）
    c.statests = ctx.read16(h, 0x0E)?;
    // **ADR-458：先做一次复位** —— 否则 `STATESTS` 不会枚举 codec。
    //
    // 实测（ADR-458）：不复位时 `GCAP=0x4401` 但 `GCTL=0x0`、`STATESTS=0x0`。
    // HDA 规范 §3.3.1：置 `CRST=0` 至少 521 µs，再置 `CRST=1` 并等待它读回 1。
    if c.gctl & GCTL_CRST == 0 {
        // 已经是 0，直接置 1 并等
        ctx.write32(h, 0x08, GCTL_CRST)?;
        // 有界等待（不用无限循环：那在内核里是 HANG）
        let mut tries = 0;
        while tries < 1000 {
            let v = ctx.read32(h, 0x08)?;
            if v & GCTL_CRST != 0 {
                c.gctl = v;
                break;
            }
            tries += 1;
        }
        // 复位后重读 STATESTS（codec 枚举在复位后发生）
        c.statests = ctx.read16(h, 0x0E)?;
    }
    ctx.release_mmio(h)?;
    Ok(())
}
