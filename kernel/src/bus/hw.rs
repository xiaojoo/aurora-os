//! §8.3 的硬件访问抽象：把设备物理区间映射进来，并只提供**带边界检查的 volatile 访问**。
//!
//! 为什么不暴露 `&mut [u8]`：设备寄存器不是内存，普通读写会被优化、重排或缓存，
//! 而越界写别人的 MMIO 是驱动最难归因的一类现场（§8.3 的对应设计）。

use crate::mm;
use crate::once::Once;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HwError {
    /// 偏移或长度没对齐到访问宽度
    NotAligned,
    /// 访问落在区间外
    OutOfRange,
    /// 映射本身没成功
    Map(mm::MmError),
}

/// 一段**已映射设备窗口**的类型化视图：只有基址与长度，不拥有映射。
///
/// 它是 `MmioRegion` 的"可缓存形态"。ADR-526 的帧缓冲要缓存基址（`MmioRegion::map`
/// 建 1000 个页表项要 18 ms，而 `Frame::init` 被调 8 处），但 `MmioRegion` 一 drop
/// 就解映射，于是「边界检查 + volatile」被提到这个类型里，映射的存活由持有者保证。
///
/// **SAFETY 契约**（唯一的安全构造路径是 `MmioRegion::view()`）：
/// `base .. base+len` 必须在整个存活期间保持映射。帧缓冲用 `mem::forget(region)`
/// 兑现它——映射活到内核结束，所以视图也活到内核结束。
#[derive(Clone, Copy)]
pub struct MmioWindow {
    base: u64,
    len: usize,
}

/// 三个标量宽度的读/写：**正文只有这一份**，展开出 6 个方法。
///
/// 为什么是宏而不是泛型：`read_volatile` / `write_volatile` 没有泛型版本，
/// 用 trait 分派得写 6 个 `unsafe fn`（审计面反而变大）；宏体只有十行，
/// 一眼能看完，它是这三对方法**唯一**的 unsafe 来源。
macro_rules! mmio_scalar {
    ($r:ident, $w:ident, $t:ty, $n:expr) => {
        /// 带对齐与区间检查的 volatile 读。
        pub fn $r(&self, off: usize) -> Result<$t, HwError> {
            self.check(off, $n)?;
            // SAFETY: `check` 保证 `off + n <= len`；窗口的映射契约见类型文档。
            Ok(unsafe { core::ptr::read_volatile((self.base + off as u64) as *const $t) })
        }

        /// 带对齐与区间检查的 volatile 写。
        pub fn $w(&self, off: usize, v: $t) -> Result<(), HwError> {
            self.check(off, $n)?;
            // SAFETY: 同上。
            unsafe { core::ptr::write_volatile((self.base + off as u64) as *mut $t, v) };
            Ok(())
        }
    };
}

impl MmioWindow {
    /// 把一段**已经在页表里**的区间包成窗口：`base..base+len` 可直接按字节访问。
    ///
    /// 只在 crate 内使用，两个调用点都由持有映射的类型保证契约：
    /// `MmioRegion::view()`（`MmioMapping` 在手）与 `driver::DmaEntry`（`Mapping` 在手）。
    /// **它不验证 `base` 是有效映射**——`u64` 在这里没有类型可依，验证是不可能的；
    /// 这个类型保证的是**读写不越出 `len`**，不是"地址是对的"。
    pub(crate) fn of_mapped(base: u64, len: usize) -> Self {
        Self { base, len }
    }

    pub fn base(&self) -> u64 {
        self.base
    }

    pub fn len(&self) -> usize {
        self.len
    }

    fn check(&self, off: usize, w: usize) -> Result<(), HwError> {
        if off % w != 0 {
            return Err(HwError::NotAligned);
        }
        // 长度是**调用方给的**，所以这条加法必须在 checked 之后才用（同 §10.3 的指针校验）
        if off.checked_add(w).ok_or(HwError::OutOfRange)? > self.len {
            return Err(HwError::OutOfRange);
        }
        Ok(())
    }

    mmio_scalar!(read8, write8, u8, 1);
    mmio_scalar!(read16, write16, u16, 2);
    mmio_scalar!(read32, write32, u32, 4);

    /// S9k（双缓冲）：把一段**已打包**的像素行一次性搬进窗口。帧缓冲是线性内存语义
    /// （不是逐寄存器设备），整行 memcpy 比逐像素 volatile 快一个量级，且一次 present
    /// 只调用它 height 次，把"整帧合成完再上屏"变成可能（单缓冲闪烁的根治）。
    /// SAFETY: `check` 保证 `off + src.len()*4 <= len`；目标是我们映射的帧缓冲窗口，
    /// 源是内核私有 back buffer，两者不重叠；调用方（Frame::present）单核串行。
    pub fn write_slice(&self, off: usize, src: &[u32]) -> Result<(), HwError> {
        let bytes = src.len().checked_mul(4).ok_or(HwError::OutOfRange)?;
        self.check(off, 4)?;
        if off.checked_add(bytes).ok_or(HwError::OutOfRange)? > self.len {
            return Err(HwError::OutOfRange);
        }
        unsafe {
            core::ptr::copy_nonoverlapping(src.as_ptr(), (self.base + off as u64) as *mut u32, src.len());
        }
        Ok(())
    }

    /// 从 `off` 起连续写 `n` 个 32 位字，值由 `f(i)` 现取。
    ///
    /// 用于"源是原子数组、不能当内存块 copy"的场景（帧缓冲的一行像素，
    /// 见 ADR-760 第十片）。与 `write_slice` 同口径：**要么整段写，要么一个都不写**。
    pub fn write_each(&self, off: usize, n: usize, f: impl Fn(usize) -> u32) -> Result<(), HwError> {
        self.check(off, 4)?;
        let bytes = n.checked_mul(4).ok_or(HwError::OutOfRange)?;
        if off.checked_add(bytes).ok_or(HwError::OutOfRange)? > self.len {
            return Err(HwError::OutOfRange);
        }
        // SAFETY: 上面保证 `off + 4n <= len`；映射契约见类型文档。
        unsafe {
            let dst = (self.base + off as u64) as *mut u32;
            for i in 0..n {
                core::ptr::write_volatile(dst.add(i), f(i));
            }
        }
        Ok(())
    }
}

/// ADR-760 第十一片：**帧缓冲窗口只映射一次**，所有 `Frame` 共用同一份视图。
///
/// 为什么这件事放在 `hw` 而不是 `display/frame`：
/// - `MmioRegion::map` 建 4 MB 映射约 18 ms，而 `Frame::init` 被调 8 处；
/// - `MmioRegion` 有 `Drop`（drop 即解映射），要缓存它就得 `mem::forget`，
///   而"缓存"这个动作需要关中断锁或 `Once`；
/// - `display` 不许依赖 `once`（`module-interfaces.toml` 的 `forbidden_dependencies`），
///   而 `hw` 所属的 `pci` 本来就依赖它——所以"只映射一次"放在这一层。
static FRAMEBUFFER: Once<MmioWindow> = Once::new();

/// 映射 `[pa, pa+len)` 并缓存成**内核级**的帧缓冲窗口；第二次调用直接返回第一份。
///
/// 映射永不解除（帧缓冲活到关机），所以 `MmioWindow` 的存活契约在这里天然满足。
pub fn framebuffer_window(pa: u64, len: usize) -> Result<MmioWindow, HwError> {
    if let Some(w) = FRAMEBUFFER.get() {
        return Ok(*w);
    }
    let r = MmioRegion::map_framebuffer(pa, len)?;
    let w = r.view();
    // 不能让 r drop —— drop 会解除映射。窗口的存活契约由这一句兑现。
    core::mem::forget(r);
    // 竞态下 `init` 把值吐回来（别人先写进去了）——那就用别人的，
    // 保证所有 `Frame` 看到同一个映射。启动期单核，实际不会撞。
    let _ = FRAMEBUFFER.init(w);
    Ok(match FRAMEBUFFER.get() {
        Some(v) => *v,
        // BUSY：别人正写到一半。用自己的 w 也指向同一段物理区间。
        None => w,
    })
}

/// 一个已映射的设备区间。drop 即解映射（MMIO 不是 PMM 发的帧，所以不动页框账）。
pub struct MmioRegion {
    map: mm::MmioMapping,
    len: usize,
}

impl MmioRegion {
    /// 映射 `[pa, pa+len)`。`pa` 必须页对齐（要映射 MMIO  hole 里的东西请自己算整页）。
    pub fn map(pa: u64, len: usize) -> Result<Self, HwError> {
        Self::map_kind(pa, len, false)
    }

    /// 帧缓冲专用入口：`write_combine=true` 让底层在 PAT5=WC 就绪时用写合并映射，
    /// 未就绪自动退回 UC-（见 `mm::map_mmio_mode`）。寄存器 MMIO 仍走 `map`。
    fn map_framebuffer(pa: u64, len: usize) -> Result<Self, HwError> {
        Self::map_kind(pa, len, true)
    }

    fn map_kind(pa: u64, len: usize, write_combine: bool) -> Result<Self, HwError> {
        if len == 0 || (pa % mm::PAGE as u64) != 0 {
            return Err(HwError::NotAligned);
        }
        let pages = (len as u64 + (mm::PAGE as u64 - 1)) / mm::PAGE as u64;
        let map = mm::map_mmio_mode(pa, pages as usize, write_combine).map_err(HwError::Map)?;
        Ok(Self { map, len })
    }

    pub fn base(&self) -> u64 {
        self.map.virt().0
    }

    /// 调用方可用的窗口长度（不是映射的整页数：越界判据要用它）
    pub fn len(&self) -> usize {
        self.len
    }

    /// 取得本区间的一个**可缓存视图**。映射的存活仍由 `self` 决定：
    /// 要让视图活得比 region 久，调用方必须 `mem::forget(self)`（帧缓冲就是这么做）。
    pub fn view(&self) -> MmioWindow {
        MmioWindow::of_mapped(self.base(), self.len)
    }

    pub fn read8(&self, off: usize) -> Result<u8, HwError> {
        self.view().read8(off)
    }

    pub fn read16(&self, off: usize) -> Result<u16, HwError> {
        self.view().read16(off)
    }

    pub fn read32(&self, off: usize) -> Result<u32, HwError> {
        self.view().read32(off)
    }

    /// virtio 的队列通知**只允许 16 位写**（写宽了设备会当两次通知）
    pub fn write16(&self, off: usize, v: u16) -> Result<(), HwError> {
        self.view().write16(off, v)
    }

    /// `device_status` 是一个字节，用 32 位写会连带改到隔壁的 `queue_select`
    pub fn write8(&self, off: usize, v: u8) -> Result<(), HwError> {
        self.view().write8(off, v)
    }

    pub fn write32(&self, off: usize, v: u32) -> Result<(), HwError> {
        self.view().write32(off, v)
    }

    pub fn write_slice(&self, off: usize, src: &[u32]) -> Result<(), HwError> {
        self.view().write_slice(off, src)
    }
}

// ------------------------------------------------------------------ 端口 I/O
//
// 实现已收进 `crate::port`（ADR-760 第二十九片）：端口 I/O 与 `cli`/`sti` 同类——
// 不动内存、不动栈、不改标志位，危险的是"端口号对不对"，那只能由调用点回答，
// 类型签名管不了。而它**不能**搬进 `arch`：`arch -> pci` 已是环内边，加站点就撞棘轮。
//
// 这里保留历史名字（`outb/inw` 那套）做成**薄壳**而不是 `pub use`：
// `check_module_interfaces` 的 public_api 扫描只认 `pub fn`，不认重导出，
// 而 `bus.public_api` 里登记的正是这些名字（`pci` 的 CAM 回退与 `driver/fw_cfg` 都在用）。
// 于是"接口一个字不动"与"实现只有一份"这两件事同时成立。

/// 8 位端口写。实现见 `crate::port::out8`。
#[inline]
pub fn outb(port: u16, v: u8) {
    crate::port::out8(port, v)
}

/// 8 位端口读。实现见 `crate::port::in8`。
#[inline]
pub fn inb(port: u16) -> u8 {
    crate::port::in8(port)
}

/// 16 位端口写。实现见 `crate::port::out16`。
#[inline]
pub fn outw(port: u16, v: u16) {
    crate::port::out16(port, v)
}

/// 16 位端口读。实现见 `crate::port::in16`。
#[inline]
pub fn inw(port: u16) -> u16 {
    crate::port::in16(port)
}

/// 32 位端口写（PCI 的 CAM 地址/数据寄存器）。实现见 `crate::port::out32`。
#[inline]
pub fn outl(port: u16, v: u32) {
    crate::port::out32(port, v)
}

/// 32 位端口读（PCI 的 CAM 地址/数据寄存器）。实现见 `crate::port::in32`。
#[inline]
pub fn inl(port: u16) -> u32 {
    crate::port::in32(port)
}
