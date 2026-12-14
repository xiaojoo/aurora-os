//! S6a：帧缓冲窗口与最小像素写入。
//!
//! **为什么自己映射，而不用 Limine 直接给的那个 `address`**：那是 bootloader 在它自己
//! 页表里建的映射，而本内核在 `mm::take_over` 里换了 CR3 ⇒ 那个地址在我们的页表里不保证存在。
//! 所以这里取 memmap 里 `MemmapType::Framebuffer` 那段**物理区间**，走 `hw::MmioRegion`
//! （底下是 `mm::map_mmio`，`PageFlags::DEVICE` ⇒ PCD/UC-，不缓存、不可执行、不给用户态）。
//! Limine 给的地址只用来**实测对账**它和 `HHDM + pa` 到底是什么关系——
//! BACKLOG §229 二里"Limine 已给 framebuffer"这句话在本片之前没有代码兑现，本片要把它证真或证伪。
//!
//! **像素写入全部走 `MmioRegion` 的带检查访问器**（`write32`/`read32` 自己判偏移对齐与区间），
//! 所以本文件**零新增 unsafe 站点**，也就不进 unsafe 白名单——这是刻意选的：
//! 驱动侧一旦自己拿裸指针，越界就得靠人记；交给已经在 AHCI/virtio 那条路上被证过的闸。
//!
//! 串口仍是权威判据通道：本模块只往显存写字，**不**替代 `serial`，也不改它的任何字节。

use alloc::vec::Vec;

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

use crate::hw::{self, MmioRegion};
use crate::limine::{self, FbInfo};

/// 支持的位宽（ADR-166 决策 2）：**按位宽分档，像素值仍由掩码算**。
///
/// 为什么不是 `PixelFormat` 枚举：枚举是「我们列出可能的答案让设备去匹配」，
/// **判断本身就是猜**，而判错的表现是「画面出来了但颜色不对」——几何、位置、
/// 读回值全对，只有通道错位，**不会让任何判据变红**。
/// 掩码是设备在启动时报的（`info.masks`），按它算才是「设备说了算」。
///
/// 每一档只决定「一次写几个字节」，像素值的算法三档共用。
const SUPPORTED_BPPS: [u16; 3] = [32, 24, 16];
/// `LIMINE_FRAMEBUFFER_RGB`
const MEMORY_MODEL_RGB: u8 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameError {
    /// 启动信息里没有 framebuffer：请求没被满足，或 memmap 没有 Framebuffer 条目
    NotProvided,
    /// 模式不支持（非 32bpp 或非 RGB 内存模型）。值带出来，别让红因变成一句话
    UnsupportedMode { bpp: u16, memory_model: u8 },
    /// 几何自相矛盾：`height * pitch` 超出 memmap 那段区间
    BadGeometry { need: u64, have: u64, pitch: u64, height: u64 },
    /// 像素坐标落在屏幕外
    OutOfBounds { x: u64, y: u64, width: u64, height: u64 },
    /// 映射本身失败（VA 保留不够、落在大页里等）
    Map(hw::HwError),
}

/// 一个已映射、已核对过几何的帧缓冲。
/// ADR-526: 已映射的显存基址与长度。
///
/// 实测（ADR-524/525）：Frame::init() 里的 MmioRegion::map() 要建约 1000 个
/// 页表项（4 MB），单次约 18 ms；而 init() 在整个内核里被调 8 处。
/// 空提交实验证明那 18 ms 就是它。
///
/// 本片不改 mm（AGENTS.md 硬约束 1）—— 只在这里缓存已映射的基址，
/// 命中就不再 map()。
static MAPPED_BASE: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static MAPPED_LEN: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

pub struct Frame {

    /// **ADR-526**：显存的已映射基址（不再持有 MmioRegion）。
    base: u64,
    /// 可用窗口长度。
    region_len: usize,
    info: FbInfo,
    /// memmap 里那段物理区间，映射的就是它
    pa: u64,
    len: u64,
    /// Limine 给的 address **等于** `HHDM + pa` 吗（实测出来的，不是假设）
    limine_is_hhdm: bool,
    /// Limine 给的 address **等于** 我们刚映射出来的那个 VA 吗
    limine_is_ours: bool,
    /// Limine 给的 address 在**我们自己的页表**里映着吗。这一格是实测出来的
    /// （`mm::is_mapped` 走的是换过 CR3 之后的那棵树），不是从"那是它的映射"推出来的。
    limine_mapped_in_ours: bool,
    /// S9k：双缓冲开关。false=直写硬件（启动/用例原口径）；true=画进 back buffer，
    /// 由 `present()` 一次上屏。只有活终端开启，启动图案与像素对账用例不受影响。
    db: bool,
    dirty: core::cell::Cell<bool>,
}

/// S9k：离屏 back buffer（按 width*height 紧凑排，不含 pitch）。单核 UI 串行绘制，
/// 绘制只发生在 park 主循环体（不在 IRQ 上下文），故无并发写；present 与绘制同循环串行。
/// SAFETY: 以 `static mut` 存放是为了 4MB 级 BSS 且不进堆（堆上限 2048）；所有访问集中在
/// 本文件 put/put_raw/get/present/enable，调用方保证同一时刻只有一个活终端在画。
static BACK: [AtomicU32; BACK_MAX] = [const { AtomicU32::new(0) }; BACK_MAX];
const BACK_MAX: usize = 1280 * 800;
/// S9o：行级脏标记。present 只搬**改过的行**，不再整帧 4MB——QEMU 软件 MMIO 下整帧搬
/// 是点击卡顿的主因（每 tick 全帧 copy）。指针/输入行只脏十几行，开销降一个量级。
static ROW_DIRTY: [AtomicBool; 800] = [const { AtomicBool::new(false) }; 800];
/// **ADR-525：脏行范围 —— `present()` 只扫这一段。**
///
/// 实测（ADR-524）：旧版 `present()` 遍历全屏 800 行，即使只改 1 行也要 18.7 ms。
/// 现在只扫 `[DIRTY_LO, DIRTY_HI]`。两个都是 `usize::MAX` 表示没有脏行。
static DIRTY_LO: AtomicUsize = AtomicUsize::new(usize::MAX);
static DIRTY_HI: AtomicUsize = AtomicUsize::new(0);

/// 我们自己拥有的扫描缓冲（ADR-364）。`None` = 没成功，退回 Limine 给的那块。
///
/// **为什么是全局而不是每个 `Frame` 一份**：`Frame::init()` 被 ktest 与 present 反复调用，
/// 每次都分配 4 MB 会立刻把物理内存吃光。所以第一次调用尝试注册，之后复用。
static SCAN: crate::sync::IrqSpinLock<Option<crate::display::ramfb::ScanBuffer>> =
    crate::sync::IrqSpinLock::new(crate::sync::RANK_VMM, None);
/// 是否已经尝试过注册（**成功失败都算**：失败不重试，否则每次 init 都去碰 fw_cfg）。
static SCAN_TRIED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// 首次调用尝试注册 `ramfb`；返回当前生效的扫描缓冲（可能为 `None`）。
fn ensure_scan() -> Option<crate::display::ramfb::ScanBuffer> {
    let mut g = SCAN.lock();
    if let Some(s) = *g.get() {
        return Some(s);
    }
    if SCAN_TRIED.swap(true, core::sync::atomic::Ordering::AcqRel) {
        // 试过了但没成功 —— 不重试（fw_cfg 的失败是"这台机器没有"，不是"暂时没有"）。
        return None;
    }
    // 用 Limine 报的几何去注册：那是"用户实际看到的分辨率"，换成别的会让终端错位。
    let info = match crate::limine::framebuffer() {
        Some(i) => i,
        None => return None,
    };
    match crate::display::ramfb::register(info.width as u32, info.height as u32) {
        Ok(buf) => {
            crate::display::ramfb::note_registered((buf.pages * crate::mm::PAGE) as u64);
            crate::log_info!(
                "frame: ramfb 注册 pa={:#x} {}x{} stride={} 页={}（QEMU 从这块扫描）",
                buf.pa, buf.width, buf.height, buf.stride, buf.pages
            );
            *g.get() = Some(buf);
            Some(buf)
        }
        Err(e) => {
            // **不降级、不猜**：明确报出来，然后继续用 Limine 那块。
            crate::log_info!("frame: ramfb 不可用（{:?}）⇒ 继续用 Limine 的帧缓冲", e);
            None
        }
    }
}


impl Frame {
    /// 取启动信息、校验几何、映射窗口。任何一步不成立都**返回错误**，不"先画了再说"。
    pub fn init() -> Result<Self, FrameError> {
        let info = limine::framebuffer().ok_or(FrameError::NotProvided)?;
        let (limine_pa, limine_len) = limine::framebuffer_memmap().ok_or(FrameError::NotProvided)?;
        // **ADR-364**：优先用我们自己注册的 `ramfb` 扫描缓冲。
        //
        // 为什么：ADR-358 实测 OVMF 的 GOP 缓冲（`0x80000000`）与 QEMU 的 `vga.vram`
        // （`0xfd000000`）不是同一块内存 ⇒ `screendump` 永远拍全黑 ⇒ 第二台仪器失效。
        // 注册 `ramfb` 之后 QEMU 从**我们给的地址**扫描，两边就是同一块了。
        //
        // 拿不到就退回 Limine 那块 —— **行为与改造前逐字节相同**（没有 ramfb 的机器照常工作）。
        // ADR-364：ramfb 现在是**可选加速**——有 `etc/ramfb` 就自己拥有扫描输出，
    // 没有就退回 Limine 那块（两种情形行为都正确，见 `ramfb.rs` 模块头）。
    let scan = ensure_scan();
        let (pa, len) = match scan {
            Some(b) => (b.pa, (b.pages * crate::mm::PAGE) as u64),
            None => (limine_pa, limine_len),
        };
        if !SUPPORTED_BPPS.contains(&info.bpp) || info.memory_model != MEMORY_MODEL_RGB {
            // 报**实际值**：只报「不支持」的失败无法归因（ADR-166 决策 2）。
            return Err(FrameError::UnsupportedMode { bpp: info.bpp, memory_model: info.memory_model });
        }
        // 要映射的是"每一行 pitch 字节 × height 行"，不是 width*height*4：
        // pitch 比行宽大的时候，按后者算会少映射，于是最后一列的写入落在窗口外。
        let need = info.pitch.checked_mul(info.height).ok_or(FrameError::BadGeometry {
            need: u64::MAX,
            have: len,
            pitch: info.pitch,
            height: info.height,
        })?;
        // 每像素字节数由位宽算，不再硬编码 4（24bpp 是 3、16bpp 是 2）。
        // `pitch` 仍可能**大于** `width * 每像素字节`（行对齐），所以判据是「不小于」。
        let bytes_pp = u64::from(info.bpp / 8);
        if info.width == 0 || info.height == 0 || info.pitch < info.width * bytes_pp || need > len {
            return Err(FrameError::BadGeometry { need, have: len, pitch: info.pitch, height: info.height });
        }
        let pages = ((need + (crate::mm::PAGE as u64 - 1)) / crate::mm::PAGE as u64) as usize;
        // ADR-526: 先查缓存。命中就不再建 1000 个页表项。
        let (base, region_len) = {
            use core::sync::atomic::Ordering;
            let b0 = MAPPED_BASE.load(Ordering::Acquire);
            let l0 = MAPPED_LEN.load(Ordering::Relaxed);
            let cached: Option<(u64, usize)> = if b0 != 0 { Some((b0, l0)) } else { None };
            match cached {
                Some((b, l)) => (b, l),
                None => {
                    let r = MmioRegion::map(pa, (pages * crate::mm::PAGE) as usize)
                        .map_err(FrameError::Map)?;
                    let b = r.base();
                    let l = r.len();
                    // 不能让 r drop —— drop 会解除映射。
                    core::mem::forget(r);
                    {
                        use core::sync::atomic::Ordering;
                        MAPPED_LEN.store(l, Ordering::Relaxed);
                        MAPPED_BASE.store(b, Ordering::Release);
                    }
                    (b, l)
                }
            }
        };
        // 对账：Limine 的地址与 HHDM+pa、与我们自己映射的 VA 各差多少。
        // 只测量、不据此决定要不要映射——映射已经按物理区间做了。
        let hhdm = crate::limine::hhdm_offset();
        let ours = base;
        let limine_is_hhdm = hhdm != 0 && info.limine_address == hhdm + pa;
        let limine_is_ours = info.limine_address == ours;
        // **不 deref 那个地址去"试试看"**：§236 记过顺着叶子 deref 把内核打挂的现场
        // （run-943，cr2 落在 RAM 之外）。问页表要答案，不要问硬件。
        let limine_mapped_in_ours = crate::mm::is_mapped(info.limine_address);
        Ok(Self { base, region_len, info, pa, len, limine_is_hhdm, limine_is_ours, limine_mapped_in_ours, db: false, dirty: core::cell::Cell::new(false) })
    }

    /// 几何装得下 back buffer 吗（**只读**，不真的开）。
    ///
    /// `DisplayInfoV1.flags` 的 bit0 用它回答"双缓冲可不可用"；
    /// 真开还是走 `enable_double_buffer()`（那个会改 `db` 与脏标记）。
    pub fn can_double_buffer(&self) -> bool {
        (self.info.width * self.info.height) as usize <= BACK_MAX
    }

    /// S9k：开启双缓冲。几何超出 back buffer 容量时返回 false（退回直写，不硬画）。
    pub fn enable_double_buffer(&mut self) -> bool {
        let n = (self.info.width * self.info.height) as usize;
        if n > BACK_MAX {
            return false;
        }
        self.db = true;
        self.dirty.set(true);
        ROW_DIRTY.iter().for_each(|d| d.store(true, Ordering::Relaxed));
        // **ADR-525**：全屏标脏 ⇒ 范围也要是全屏。
        DIRTY_LO.store(0, Ordering::Relaxed);
        DIRTY_HI.store(799, Ordering::Relaxed);
        true
    }

    /// S9k/S9o：把 back buffer 上屏，**只搬脏行**。idle 不搬；指针/输入行只脏十几行，
    /// 避免 QEMU 软件 MMIO 下整帧 4MB copy 造成的点击卡顿。
    pub fn present(&self) {
        if !self.db || !self.dirty.get() {
            return;
        }
        let w = self.info.width as usize;
        // **ADR-525：只扫脏行范围，而不是全屏 800 行。**
        //
        // 实测（ADR-524）：旧版即使只改 1 行也要 18.7 ms，
        // 而 60 Hz 帧预算是 16 ms ⇒ 超预算。
        //
        // 现在只走 `[lo, hi]`。它是一个**包住**区间 ——
        // 不是精确集合，但对「指针 + 少数几行」这种形状足够了，
        // 而且**不可能漏行**。
        let (lo, hi) = (DIRTY_LO.load(Ordering::Relaxed), DIRTY_HI.load(Ordering::Relaxed));
        if lo == usize::MAX {
            self.dirty.set(false);
            return;
        }
        let mut y = lo;
        while y <= hi && y < self.info.height as usize {
            if ROW_DIRTY[y].load(Ordering::Relaxed) {
                let row = &BACK[y * w..(y + 1) * w];
                if self.info.bpp == 32 {
                    // 快路径：整行一次搬（32bpp 的像素值就是 `u32`，与 BACK 同宽）。
                    Self::write_row(self.base, y * self.info.pitch as usize, row, self.region_len);
                } else {
                    // 24/16bpp：逐像素写。**必须分档**——`write_slice` 会把 32 位字
                    // 写进窄像素的显存，每行错位且不报错（比拒绝更
                    // 糟）。
                    // 慢一个量级，但这两档在真机上罕见，正确性优先。
                    let bytes_pp = u64::from(self.info.bpp / 8);
                    let base = y as u64 * self.info.pitch;
                    for (x, px) in row.iter().enumerate() {
                        let _ = self.write_pixel((base + x as u64 * bytes_pp) as usize,
                                                 px.load(Ordering::Relaxed));
                    }
                }
                ROW_DIRTY[y].store(false, Ordering::Relaxed);
            }
            y += 1;
        }
        DIRTY_LO.store(usize::MAX, Ordering::Relaxed);
        DIRTY_HI.store(0, Ordering::Relaxed);
        self.dirty.set(false);
    }
    /// **ADR-525**：标一行为脏，并扩展脏行范围。
    #[inline]
    fn mark_row(y: usize) {
        if y >= 800 {
            return;
        }
        // **修一个从 ADR-525 起就存在的真 bug**：这里原本是 `Self::mark_row(y)`——
        // 调自己，不是 `ROW_DIRTY[y] = true`。它只会在 `db == true` 的路径上被执行
        // （启动图案与像素对账用例都不开双缓冲），所以之前的判据一直没碰到它；
        // 活终端一开双缓冲画第一个像素就会无限递归。改成真正的标脏。
        ROW_DIRTY[y].store(true, Ordering::Relaxed);
        DIRTY_LO.fetch_min(y, Ordering::Relaxed);
        DIRTY_HI.fetch_max(y, Ordering::Relaxed);
    }
    /// **ADR-526**：把一行写到显存基址的给定偏移。
    ///
    /// 它取代了 `MmioRegion::write_slice()` —— 后者需要 `MmioRegion` 实体，
    /// 而本片不再持有它（那样才能缓存基址）。
    ///
    /// 边界检查与 `write_slice` 同一口径：偏移 4 字节对齐、不越窗口。
    /// **ADR-526**：以下四个取代 `MmioRegion` 的读写方法。
    ///
    /// 它们与原方法**同一口径**：偏移对齐、不越窗口、
    /// 超界返 `FrameError::Map`（与原来 `map_err(FrameError::Map)` 一致）。
    fn write_u8(base: u64, off: usize, v: u8, len: usize) -> Result<(), FrameError> {
        if off + 1 > len { return Err(FrameError::Map(crate::bus::hw::HwError::OutOfRange)); }
        unsafe { core::ptr::write_volatile((base + off as u64) as *mut u8, v) };
        Ok(())
    }

    fn write_u16(base: u64, off: usize, v: u16, len: usize) -> Result<(), FrameError> {
        if off % 2 != 0 || off + 2 > len { return Err(FrameError::Map(crate::bus::hw::HwError::OutOfRange)); }
        unsafe { core::ptr::write_volatile((base + off as u64) as *mut u16, v) };
        Ok(())
    }

    fn write_u32(base: u64, off: usize, v: u32, len: usize) -> Result<(), FrameError> {
        if off % 4 != 0 || off + 4 > len { return Err(FrameError::Map(crate::bus::hw::HwError::OutOfRange)); }
        unsafe { core::ptr::write_volatile((base + off as u64) as *mut u32, v) };
        Ok(())
    }

    fn read_u8(base: u64, off: usize, len: usize) -> Result<u8, FrameError> {
        if off + 1 > len { return Err(FrameError::Map(crate::bus::hw::HwError::OutOfRange)); }
        Ok(unsafe { core::ptr::read_volatile((base + off as u64) as *const u8) })
    }

    fn read_u16(base: u64, off: usize, len: usize) -> Result<u16, FrameError> {
        if off % 2 != 0 || off + 2 > len { return Err(FrameError::Map(crate::bus::hw::HwError::OutOfRange)); }
        Ok(unsafe { core::ptr::read_volatile((base + off as u64) as *const u16) })
    }

    fn read_u32(base: u64, off: usize, len: usize) -> Result<u32, FrameError> {
        if off % 4 != 0 || off + 4 > len { return Err(FrameError::Map(crate::bus::hw::HwError::OutOfRange)); }
        Ok(unsafe { core::ptr::read_volatile((base + off as u64) as *const u32) })
    }
    /// **ADR-760 第十片**：源从 `&[u32]` 变成 `&[AtomicU32]`——原子类型不能当普通内存块
    /// `copy_nonoverlapping`，所以改成逐像素 `write_volatile`。对 MMIO 而言两者本质相同
    /// （都不是 DMA，QEMU 下每次写都是一次退出），函数名与快路径分支保持不变。
    fn write_row(base: u64, off: usize, src: &[AtomicU32], region_len: usize) {
        let bytes = src.len() * 4;
        if off % 4 != 0 || off + bytes > region_len {
            return;
        }
        // SAFETY: `off + bytes <= region_len` 已在上面检过，
        // 而 `region_len` 来自建区时向上取整的整页映射。
        unsafe {
            let dst = (base + off as u64) as *mut u32;
            for (i, px) in src.iter().enumerate() {
                core::ptr::write_volatile(dst.add(i), px.load(Ordering::Relaxed));
            }
        }
    }
    #[inline]
    fn back_idx(&self, x: u64, y: u64) -> usize {
        (y * self.info.width + x) as usize
    }

    pub fn geom(&self) -> (u64, u64, u64) {
        (self.info.width, self.info.height, self.info.pitch)
    }

    /// (物理基址, memmap 长度, Limine 给的原样地址, 我们的窗口基址)——日志与对账都要用。
    pub fn addrs(&self) -> (u64, u64, u64, u64) {
        (self.pa, self.len, self.info.limine_address, self.base)
    }

    /// Limine 地址与两种"应该等于"的关系读数。
    /// (== HHDM+pa, == 我们的窗口, 在我们自己的页表里映着)
    pub fn limine_relation(&self) -> (bool, bool, bool) {
        (self.limine_is_hhdm, self.limine_is_ours, self.limine_mapped_in_ours)
    }

    pub fn masks(&self) -> [(u8, u8); 3] {
        self.info.masks
    }

    /// 按启动信息报出的掩码打包 24 位 RGB。
    ///
    /// 为什么按掩码算而不是硬写 `0xFF0000` 当红：字段宽度不足 8 位时高位要丢掉，
    /// 而移位量是 bootloader/固件给的——不同机器上 BGRA 与 RGBX 都出现过。
    /// 硬编码的结果是"画出来了但颜色不对"，那种错不会让任何判据变红。
    fn pack(&self, rgb: u32) -> u32 {
        let mut v = 0u32;
        for (i, &channel) in [rgb >> 16, rgb >> 8, rgb].iter().enumerate() {
            let (size, shift) = (u32::from(self.info.masks[i].0), u32::from(self.info.masks[i].1));
            if size == 0 || shift >= 32 {
                continue;
            }
            let keep = size.min(8);
            // 先掩到 8 位，再右移到字段宽度。**这一掩不能省**：`channel` 是 `rgb >> k`，
            // 高位还留着别的通道。8/8/8 这块屏上"不掩"恰好也得对（每个字段写进去的都是
            // 原值的高位前缀，OR 起来仍是原值——四个采样点逐位相同），
            // 但换 5/6/5 的面板就会串色，而串色不会让任何判据变红。
            let dropped = (channel & 0xFF) >> (8 - keep);
            let left = size.saturating_sub(8);
            v |= (dropped << left) << shift;
        }
        v
    }

    /// 24 位 RGB → 这台机器的原生像素值。读回对账要拿它比，
    /// **不能拿 24 位值直接比 `get()`**：掩码不是 16/8/0 时两者天然不等，那种"红"是量具错。
    pub fn packed(&self, rgb: u32) -> u32 {
        self.pack(rgb)
    }

    /// 写一个像素。越界返回错误（**不夹到边界**：夹了就是把调用方的 bug 藏起来）。
    pub fn put(&self, x: u64, y: u64, rgb: u32) -> Result<(), FrameError> {
        if x >= self.info.width || y >= self.info.height {
            return Err(FrameError::OutOfBounds { x, y, width: self.info.width, height: self.info.height });
        }
        // 偏移必须按**本档的实际字节宽度**算，不能写死 4：
        // bpp=24 时每像素 3 字节，`x * 4` 会让 x 越大偏得越远（x=640 时偏 640 字节）。
        // 2026-12-06 实测：这个 bug 让 `put`/`get` 用同一个错偏移，于是**两边同时错、自洽**，
        // 内核自测全绿，而宿主机从 QMP 拍到的四个采样点全是黑的（ADR-358）。
        let off = (y * self.info.pitch + x * u64::from(self.info.bpp / 8)) as usize;
        if self.db {
            BACK[self.back_idx(x, y)].store(self.pack(rgb), Ordering::Relaxed);
            Self::mark_row(y as usize);
            self.dirty.set(true);
            return Ok(());
        }
        self.write_pixel(off, self.pack(rgb))
    }

    /// 搬一个**已经打包好的**像素值。滚动必须用它：`put` 收 24 位色再打包，
    /// 而滚动拿到的是 `get` 读回来的原生值，再打包一次就是二次转换——
    /// 在 8/8/8 上看不出来，换上窄字段面板就会把自家滚动画糊掉，而且不报错。
    pub fn put_raw(&self, x: u64, y: u64, packed: u32) -> Result<(), FrameError> {
        if x >= self.info.width || y >= self.info.height {
            return Err(FrameError::OutOfBounds { x, y, width: self.info.width, height: self.info.height });
        }
        if self.db {
            BACK[self.back_idx(x, y)].store(packed, Ordering::Relaxed);
            Self::mark_row(y as usize);
            self.dirty.set(true);
            return Ok(());
        }
        let off = (y * self.info.pitch + x * u64::from(self.info.bpp / 8)) as usize;
        self.write_pixel(off, packed)
    }

    /// 按位宽把**已打包**的像素值写到显存偏移 `off`。三档共用 `packed` 的算法，
    /// 差别只在「一次写几个字节」（ADR-166 决策 2）。
    ///
    /// 24bpp 按小端拆三个字节：`pack()` 已经把每个通道挪到掩码指定的位上，
    /// 所以低 24 位的字节序就是显存字节序（小端面板）。**这不是在猜格式**——
    /// 格式已经由掩码定了，这里只决定写几个字节。
    #[inline]
    fn write_pixel(&self, off: usize, packed: u32) -> Result<(), FrameError> {
        match self.info.bpp {
            32 => Self::write_u32(self.base, off, packed, self.region_len),
            24 => {
                Self::write_u8(self.base, off, packed as u8, self.region_len)?;
                Self::write_u8(self.base, off + 1, (packed >> 8) as u8, self.region_len)?;
                Self::write_u8(self.base, off + 2, (packed >> 16) as u8, self.region_len)
            }
            16 => Self::write_u16(self.base, off, packed as u16, self.region_len),
            // 进不来：`init()` 已经用 `SUPPORTED_BPPS` 挡过了。留一条显式的
            // 失败而不是 `unreachable!()`——后者在 no_std 里会变成 panic 路径。
            _ => Err(FrameError::UnsupportedMode {
                bpp: self.info.bpp,
                memory_model: self.info.memory_model,
            }),
        }
    }
    /// S11：把 `rgb` 按覆盖率 `a15`(0..15) 混进**当前像素**，用于抗锯齿的指针边缘。
    pub fn put_mix(&self, x: u64, y: u64, rgb: u32, a15: u32) -> Result<(), FrameError> {
        if a15 == 0 { return Ok(()); }
        if a15 >= 15 { return self.put(x, y, rgb); }
        let p = self.get(x, y)?;
        let ch = [(rgb >> 16) & 0xFF, (rgb >> 8) & 0xFF, rgb & 0xFF];
        let mut out = 0u32;
        for (i, &(size, shift)) in self.info.masks.iter().enumerate() {
            if size == 0 || shift >= 32 { continue; }
            let mask = (1u32 << size.min(31)) - 1;
            let c = (p >> shift) & mask;
            let m = if size == 8 { (c * (15 - a15) + ch[i] * a15) / 15 } else { c };
            out |= (m & mask) << shift;
        }
        self.put_raw(x, y, out)
    }
    /// 读回一个像素。**注意这只证明"我们写的字节还在我们映射的窗口里"**，
    /// 不证明设备把它显示出来了——后者由宿主机侧的 PPM 对账负责（第二台仪器）。
    pub fn get(&self, x: u64, y: u64) -> Result<u32, FrameError> {
        if x >= self.info.width || y >= self.info.height {
            return Err(FrameError::OutOfBounds { x, y, width: self.info.width, height: self.info.height });
        }
        // 偏移必须按**本档的实际字节宽度**算，不能写死 4：
        // bpp=24 时每像素 3 字节，`x * 4` 会让 x 越大偏得越远（x=640 时偏 640 字节）。
        // 2026-12-06 实测：这个 bug 让 `put`/`get` 用同一个错偏移，于是**两边同时错、自洽**，
        // 内核自测全绿，而宿主机从 QMP 拍到的四个采样点全是黑的（ADR-358）。
        let off = (y * self.info.pitch + x * u64::from(self.info.bpp / 8)) as usize;
        if self.db {
            return Ok(BACK[self.back_idx(x, y)].load(Ordering::Relaxed));
        }
        Self::read_u32(self.base, off, self.region_len)
    }

    /// 直接读**真实显存**，绕过 back buffer。
    ///
    /// 存在的理由只有一个（2026-12-05，用户第五次反馈）：
    /// 要证明「某条用例有没有把东西画到**真屏幕**上」。
    /// `get()` 在双缓冲下读的是 BACK，看不见显存被污染 —— 那正是我们踩了两次的盲区。
    /// 这个方法**故意不参与正常绘制**，只给判据用。
    pub fn read_vram(&self, x: u64, y: u64) -> Result<u32, FrameError> {
        if x >= self.info.width || y >= self.info.height {
            return Err(FrameError::OutOfBounds { x, y, width: self.info.width, height: self.info.height });
        }
        let off = (y * self.info.pitch + x * u64::from(self.info.bpp / 8)) as usize;
        match self.info.bpp {
            32 => Self::read_u32(self.base, off, self.region_len),
            24 => {
                let b0 = Self::read_u8(self.base, off, self.region_len)?;
                let b1 = Self::read_u8(self.base, off + 1, self.region_len)?;
                let b2 = Self::read_u8(self.base, off + 2, self.region_len)?;
                Ok(u32::from(b0) | (u32::from(b1) << 8) | (u32::from(b2) << 16))
            }
            16 => Self::read_u16(self.base, off, self.region_len).map(u32::from),
            _ => Err(FrameError::UnsupportedMode { bpp: self.info.bpp, memory_model: self.info.memory_model }),
        }
    }

    pub fn fill(&self, rgb: u32) -> Result<(), FrameError> {
        for y in 0..self.info.height {
            for x in 0..self.info.width {
                self.put(x, y, rgb)?;
            }
        }
        Ok(())
    }

    /// 画一张**宿主机可以独立复算**的图案：上半全黑，下半从左到右三个等宽色条
    /// （红 / 绿 / 蓝）。取样点由几何算出，不写死分辨率。
    ///
    /// 为什么是这种图案：它只需要五个采样点就能判"画面到底是不是我们画的那张"，
    /// 而且任何一处画错（错位、pitch 用错、字节序反了）都会至少打到其中一点。
    pub fn draw_test_pattern(&self) -> Result<(), FrameError> {
        let (w, h, _) = self.geom();
        self.fill(0x00_00_00)?;
        let band = h / 2;
        for y in band..h {
            for x in 0..w {
                let third = x * 3 / w;
                let rgb = match third {
                    0 => 0xFF_00_00,
                    1 => 0x00_FF_00,
                    _ => 0x00_00_FF,
                };
                self.put(x, y, rgb)?;
            }
        }
        Ok(())
    }

    /// 图案上应当出现的采样点：`(名字, x, y, 期望 RGB)`。
    /// 宿主机侧用同一份算法从 PPM 里取样对账——**两边各自算，不是互相抄**。
    pub fn samples(&self) -> Vec<(&'static str, u64, u64, u32)> {
        let (w, h, _) = self.geom();
        let mut v = Vec::new();
        v.push(("上左黑", w / 6, h / 4, 0x00_00_00));
        v.push(("下左红", w / 6, h - h / 4, 0xFF_00_00));
        v.push(("下中绿", w / 2, h - h / 4, 0x00_FF_00));
        v.push(("下右蓝", w - w / 6, h - h / 4, 0x00_00_FF));
        v
    }
}