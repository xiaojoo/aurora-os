//! 图形设备层（ADR-239）。
//!
//! ## 与 `display/frame.rs` 的分工
//!
//! | 文件 | 知道什么 |
//! |---|---|
//! | `frame.rs` | 像素怎么落到**一块已映射的显存**（几何、掩码、越界、双缓冲）|
//! | `fbcon.rs` | 字符怎么变成像素（字形、双宽格、浮窗）|
//! | **本文件** | **哪块显存、什么格式、能力有哪些** |
//!
//! 三者是**一层不许越过另一层**的关系：`Frame` 现在直接从 Limine 启动信息取帧缓冲，
//! 而本层要做的是「从**设备**取」，这样同一套 `Frame`/`fbcon` 能用在 Limine 之外。
//!
//! ## 今天做到哪
//!
//! **只做能力探测与格式推导**，不写任何寄存器、不做模式设置。
//! 与 USB 切片（ADR-208 先做 TRB 字节层）同一个思路：先让字节层可证，再接硬件。

/// 一个图形设备的**能力描述**（ADR-239）。
///
/// 它是 `Frame` 与真实设备之间的契约：`Frame` 只问「给我宽高/pitch/格式」，
/// 不关心是 Limine 的帧缓冲、VGA、还是 virtio-gpu。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModeInfo {
    pub width: u32,
    pub height: u32,
    /// 每行字节数（**可能大于 `width * bytes_per_pixel`**，行对齐）。
    pub pitch: u32,
    pub bpp: u16,
    /// 内存模型：1 = RGB（`Frame` 只支持这个）。
    pub memory_model: u8,
}

/// `ModeInfo` 的自洽性错误（ADR-239）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModeError {
    /// 宽或高为 0。
    ZeroSize,
    /// `bpp` 为 0（会让 `bytes_per_pixel` 变成 0，后面除零）。
    ZeroBpp,
    /// `bpp` 不是 8 的整数倍（`bpp / 8` 会截断）。
    BppNotByteMultiple(u16),
    /// `pitch` 小于 `width * bytes_per_pixel` —— 行放不下。
    PitchTooSmall { pitch: u32, need: u32 },
    /// 内存模型不是 RGB。
    NotRgb(u8),
}

impl ModeInfo {
    /// 每像素字节数。**`bpp` 不是 8 的倍数时回 `None`**（不截断）。
    pub fn bytes_per_pixel(&self) -> Option<u32> {
        if self.bpp == 0 || self.bpp % 8 != 0 {
            return None;
        }
        Some(u32::from(self.bpp / 8))
    }

    /// 一行**真正**需要的字节数（`width * bytes_per_pixel`，不含行对齐）。
    pub fn row_bytes(&self) -> Option<u32> {
        self.width.checked_mul(self.bytes_per_pixel()?)
    }

    /// 整块显存需要多少字节（`pitch * height`）。
    pub fn fb_bytes(&self) -> Option<u64> {
        u64::from(self.pitch).checked_mul(u64::from(self.height))
    }

    /// **自洽性检查**（ADR-239）。
    ///
    /// 顺序有意义：先排除「除零」，再排除「行放不下」，最后排除「格式不支持」。
    /// 一个 `bpp=0` 的坏描述不该被报成「内存模型不对」。
    pub fn validate(&self) -> Result<(), ModeError> {
        if self.width == 0 || self.height == 0 {
            return Err(ModeError::ZeroSize);
        }
        if self.bpp == 0 {
            return Err(ModeError::ZeroBpp);
        }
        if self.bpp % 8 != 0 {
            return Err(ModeError::BppNotByteMultiple(self.bpp));
        }
        // **不用 `ok_or(ZeroBpp)` 兜底**（ADR-239 实测）：
        //
        // 第一版是 `self.row_bytes().ok_or(ModeError::ZeroBpp)?` —— 那是错的：
        // 它让「`bpp == 0`」与「`bpp` 非 8 倍数」在**删除前面的显式检查之后**
        // 仍然回同一个错误码，于是负样本咬不动（实测：去掉 `bpp == 0` 检查后判据全绿）。
        //
        // 现在走到这里时 `bpp` 已保证非 0 且是 8 的倍数，`row_bytes()` 只可能是 `Some`。
        // 用 `expect` 把它写成**不变量**而不是错误分支 —— 若它真回 `None`，那是本函数的 bug，
        // 该在开发期炸掉而不是伪装成 `ZeroBpp`。
        let row = self
            .row_bytes()
            .expect("bpp 已校验为非 0 且 8 的倍数，row_bytes 必然可算");
        if self.pitch < row {
            return Err(ModeError::PitchTooSmall { pitch: self.pitch, need: row });
        }
        if self.memory_model != 1 {
            return Err(ModeError::NotRgb(self.memory_model));
        }
        Ok(())
    }
}

/// 一个图形设备的**身份**（ADR-239）。
///
/// 用 PCI `(vendor, device)` 而不是型号字符串：前者是设备自己报的，后者要维护一张表。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GpuKind {
    /// QEMU 的 `std` VGA（`1234:1111`，Bochs 兼容）。
    Bochs,
    /// Cirrus CLGD 54xx（`1013:00b8`）。
    Cirrus,
    /// QXL（`1b36:0100`）。
    Qxl,
    /// virtio-gpu（`1af4:1050`）。
    VirtioGpu,
    /// 认得出是显示类（class 0x03）但型号不认识。
    UnknownDisplay,
}

impl GpuKind {
    /// **按 PCI ID 识别**（ADR-239）。
    ///
    /// 不认识的显示类设备回 `UnknownDisplay`，**不回 `None`** ——
    /// 「这是块显卡但我不认识」与「这不是显卡」是两件事，
    /// 前者要能被计数（判据要看见它），后者直接跳过。
    pub const fn from_ids(vendor: u16, device: u16, class: u8) -> Option<Self> {
        match (vendor, device) {
            (0x1234, 0x1111) => Some(Self::Bochs),
            (0x1013, 0x00B8) => Some(Self::Cirrus),
            (0x1B36, 0x0100) => Some(Self::Qxl),
            (0x1AF4, 0x1050) => Some(Self::VirtioGpu),
            _ => {
                if class == 0x03 {
                    Some(Self::UnknownDisplay)
                } else {
                    None
                }
            }
        }
    }

    /// 这个名字进日志与判据。
    pub const fn name(self) -> &'static str {
        match self {
            Self::Bochs => "bochs",
            Self::Cirrus => "cirrus",
            Self::Qxl => "qxl",
            Self::VirtioGpu => "virtio-gpu",
            Self::UnknownDisplay => "unknown-display",
        }
    }
}

/// Bochs/QEMU-std VGA 的寄存器偏移（ADR-239）。
///
/// 只列**读**的那几个：今天不做模式设置，所以不碰写。
pub const BOCHS_REG_ID: usize = 0x500;
pub const BOCHS_REG_XRES: usize = 0x504;
pub const BOCHS_REG_YRES: usize = 0x508;
pub const BOCHS_REG_BPP: usize = 0x50C;

/// Bochs 的 `ID` 寄存器读回值（`0xB0C0` 是「Bochs VBE 扩展存在」）。
pub const BOCHS_ID_MAGIC: u32 = 0xB0C0;

/// **从 Bochs 的三个寄存器值构造 `ModeInfo`**（ADR-239 的核心纯函数）。
///
/// ## 为什么 `pitch` 要自己算
///
/// Bochs 的 `XRES` 只是像素宽，**没有 pitch 寄存器**。而 Bochs 的 pitch 固定是
/// `xres * bpp/8` 再按 4 字节对齐 —— 这是它的实现细节，不是协议字段。
///
/// 所以这里按「`xres * bytes_per_pixel` 再对齐到 4」算，并把结果交给 `validate` 复核。
pub fn bochs_mode(xres: u32, yres: u32, bpp: u16) -> ModeInfo {
    let bytes_pp = if bpp >= 8 { u32::from(bpp / 8) } else { 0 };
    let raw = xres.saturating_mul(bytes_pp);
    // 4 字节对齐（Bochs 的实现），向上取整
    let pitch = raw.saturating_add(3) & !3;
    ModeInfo { width: xres, height: yres, pitch, bpp, memory_model: 1 }
}


/// 一块可映射的内存 BAR 的读数（ADR-904）。
///
/// `virtio-gpu-pci`（`1af4:1050` class `0380`）**没有 BAR0**：它的两个内存 BAR 在
/// BAR1 与 BAR4（QEMU 11.1.0 实测）。旧代码硬读 BAR0 会把整块卡判成 `NoMmio`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemBar {
    /// BAR 槽号 0..=5（64 位 BAR 占两个槽位，这里记低半槽号）。
    pub index: u8,
    /// 物理基址。
    pub base: u64,
    /// 长度（字节，2 的幂）。
    pub len: u64,
    /// 是不是 64 位 BAR。
    pub is_64: bool,
}

/// 一次真设备探测的读数（ADR-240；ADR-904 增 `first_mem_bar`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GpuReading {
    pub kind: GpuKind,
    pub vendor: u16,
    pub device: u16,
    pub class: u8,
    pub subclass: u8,
    pub progif: u8,
    /// BAR0 的物理基址（内存型）；**没有 BAR0 的设备（virtio-gpu-pci）为 0**。
    pub bar0: u64,
    /// BAR0 长度（字节）；没有 BAR0 的设备为 0。
    pub bar0_len: u64,
    /// BAR0 是不是 64 位；没有 BAR0 的设备为 false。
    pub bar0_64: bool,
    /// 扫描到的首个有效内存 BAR（ADR-904）。非 virtio 卡通常就是 BAR0；
    /// virtio-gpu-pci 是 BAR1（或 BAR4，取决于设备在 QEMU 的 BAR 布局）。
    pub first_mem_bar: Option<MemBar>,
}

/// 探测失败原因（ADR-240）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GpuProbeError {
    /// 不是显示类设备（class != 0x03）。
    NotDisplay,
    /// 型号认不出（`GpuKind::from_ids` 回 None）。
    UnknownVendor,
    /// BAR0 不是内存型（I/O 型或不存在）。
    NoMmio,
    /// BAR 尺寸不成形状（0 或非 2 的幂）。
    BadBar,
}

/// **对一个 PCI 设备做真探测**（ADR-240）：读 ID、识别型号、读内存 BAR。
///
/// ## 与 `GpuKind::from_ids` 的分工
///
/// `from_ids` 是纯函数（喂 ID 回型号），本函数**从设备取 ID** 再喂给它。
/// 这样「识别逻辑」与「取 ID」分开，前者能被纯函数判据完整证伪。
///
/// ## BAR0 不是每块卡都有（ADR-904）
///
/// `virtio-gpu-pci`（`1af4:1050` class `0380`）把两个内存 BAR 放在 BAR1 / BAR4，
/// BAR0 根本不存在。旧版硬要求 BAR0 会把这张卡判成 `NoMmio`。现在：
/// - `VirtioGpu`：从 BAR0 到 BAR5 扫，取首个**存在且尺寸成形状**的内存 BAR
///   放进 `first_mem_bar`；一个都没有才回 `NoMmio`，有 BAR 但尺寸坏回 `BadBar`；
///   `bar0*` 字段保留，BAR0 缺失时是 0/false。
/// - 其余显示型号：仍要求 BAR0 内存型且尺寸成形状，`first_mem_bar` 也填成 BAR0。
///
/// ## 今天不做什么
///
/// **不映射 MMIO、不读寄存器、不设模式。** 只回答「这块卡是什么、BAR 在哪、多大」。
pub fn probe_device(dev: &crate::bus::pci::Dev) -> Result<GpuReading, GpuProbeError> {
    // cfg32(0) = vendor(16) | device(16)
    let id = dev.cfg32(0);
    let vendor = (id & 0xFFFF) as u16;
    let device = (id >> 16) as u16;
    let (class, subclass) = dev.class_subclass();
    let progif = dev.progif();
    let kind = GpuKind::from_ids(vendor, device, class).ok_or(GpuProbeError::NotDisplay)?;
    if kind == GpuKind::UnknownDisplay {
        // **不算失败**：这是「认得出是显卡但不认识型号」，要能被计数。
        // 但 BAR 还是要读 —— 后面的层可能靠它。
    }
    let (bar0, bar0_len, bar0_64, first_mem_bar) = if kind == GpuKind::VirtioGpu {
        let mut bar0 = 0u64;
        let mut bar0_len = 0u64;
        let mut bar0_64 = false;
        let mut first: Option<MemBar> = None;
        let mut slot = 0u32;
        while slot <= 5 {
            let raw = dev.bar_raw(slot);
            // 未实现/不存在（全 0 或全 1）与 IO BAR（bit0=1）不碰，避免 size_mem_bar 对空槽写全 1。
            if raw == 0 || raw == 0xFFFF_FFFF || raw & 1 != 0 {
                slot += 1;
                continue;
            }
            let Some((base, is64)) = dev.mem_bar(slot) else {
                slot += 1;
                continue;
            };
            let sz = dev.size_mem_bar(slot);
            if sz.size == 0 || !sz.size.is_power_of_two() {
                return Err(GpuProbeError::BadBar);
            }
            if slot == 0 {
                bar0 = base;
                bar0_len = sz.size;
                bar0_64 = is64;
            }
            if first.is_none() {
                first = Some(MemBar { index: slot as u8, base, len: sz.size, is_64: is64 });
            }
            // 64 位 BAR 的高半占下一个槽位（pci::mem_bar 按 bits[2:1]==0b10 判定），跳过去。
            slot += if is64 { 2 } else { 1 };
        }
        let first = first.ok_or(GpuProbeError::NoMmio)?;
        (bar0, bar0_len, bar0_64, first)
    } else {
        // 其余显示设备：BAR0 是主显存窗口（保持 ADR-240 语义）
        let (bar0, bar0_64) = dev.mem_bar(0).ok_or(GpuProbeError::NoMmio)?;
        let sz = dev.size_mem_bar(0);
        if sz.size == 0 || !sz.size.is_power_of_two() {
            return Err(GpuProbeError::BadBar);
        }
        let first = MemBar { index: 0, base: bar0, len: sz.size, is_64: bar0_64 };
        (bar0, sz.size, bar0_64, first)
    };
    Ok(GpuReading {
        kind,
        vendor,
        device,
        class,
        subclass,
        progif,
        bar0,
        bar0_len,
        bar0_64,
        first_mem_bar: Some(first_mem_bar),
    })
}

/// **在所有显示类设备里找第一个**（ADR-240）。
///
/// 返回 `(读数, 设备)` —— 设备要留给后续的 `DriverCtx`。
pub fn probe_first() -> Option<(GpuReading, crate::bus::pci::Dev)> {
    let n = crate::pci::info()?.n;
    for i in 0..n {
        let Some(dev) = crate::pci::dev(i) else { continue };
        if dev.class() != 0x03 {
            continue;
        }
        if let Ok(r) = probe_device(&dev) {
            return Some((r, dev));
        }
    }
    None
}
