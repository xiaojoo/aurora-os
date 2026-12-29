//! S6a：帧缓冲窗口与最小像素写入。
//!
//! **为什么自己映射，而不用 Limine 直接给的那个 `address`**：那是 bootloader 在它自己
//! 页表里建的映射，而本内核在 `mm::take_over` 里换了 CR3 ⇒ 那个地址在我们的页表里不保证存在。
//! 所以这里取 memmap 里 `MemmapType::Framebuffer` 那段**物理区间**，走 `hw::MmioRegion`
//! （底下是 `hw::framebuffer_window`：PAT5 就绪时按 `PageFlags::MMIO_WC` 写合并映射，
//! 否则退回 `PageFlags::DEVICE` ⇒ PCD/UC-；两种都不可执行、不给用户态）。
//! Limine 给的地址只用来**实测对账**它和 `HHDM + pa` 到底是什么关系——
//! BACKLOG §229 二里"Limine 已给 framebuffer"这句话在本片之前没有代码兑现，本片要把它证真或证伪。
//!
//! **像素写入全部走 `MmioWindow` 的带检查访问器**（`write32`/`read32` 自己判偏移对齐与区间），
//! 本文件**一处 unsafe 都没有**——ADR-760 第十一片起用 `#![forbid(unsafe_code)]` 把这条钉死。
//! 为什么值得钉：驱动侧一旦自己拿裸指针，越界就得靠人记；交给已经在 AHCI/virtio 那条路上
//! 被证过的闸，越界就变成 `Result`。
//!
//! 存档（ADR-526～760）：`MmioRegion::map` 建 4 MB 映射约 18 ms，而 `init` 被调 8 处，
//! 所以窗口被缓存进 `static MAPPED`；`MmioRegion` 本身有 `Drop`（drop 即解映射），
//! 缓存的是它的 `view()`（`MmioWindow`，Copy、无 Drop），映射由 `mem::forget` 活到内核结束。
//!
//! 串口仍是权威判据通道：本模块只往显存写字，**不**替代 `serial`，也不改它的任何字节。

#![forbid(unsafe_code)]

use alloc::vec::Vec;

use core::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicUsize, Ordering};

use crate::hw::{self, MmioWindow};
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
///
/// 实测（ADR-524/525）：Frame::init() 里的 MmioRegion::map() 要建约 1000 个
/// 页表项（4 MB），单次约 18 ms；而 init() 在整个内核里被调 8 处。
/// 空提交实验证明那 18 ms 就是它。
///
/// 本片不改 mm（AGENTS.md 硬约束 1）—— 只在这里缓存已映射的窗口，
/// 命中就不再 map()。
///
/// **ADR-760 第十一片**：窗口的缓存**不在本文件**——`display` 不许依赖 `once`
/// （`module-interfaces.toml` 的 `forbidden_dependencies`），而"只映射一次"要用它。
/// 所以缓存放在 `bus/hw.rs` 的 `framebuffer_window()` 里（`pci` 本来就依赖 `once`），
/// 本文件每次 `init` 拿到的都是同一份 `MmioWindow`。
pub struct Frame {
    /// **ADR-526 / ADR-760 第十一片**：显存的已映射窗口（不再持有 `MmioRegion`）。
    /// 原来这里是 `base: u64` + `region_len: usize` 两个字段，对齐与越界各抄一遍；
    /// 现在窗口自带检查，本文件不再出现裸指针。
    win: Option<MmioWindow>,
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
/// S9o / ADR-908：**精确到行内 x 范围**的脏跟踪。
///
/// 每行记录 `[x0, x1)`（`x0 == u16::MAX` 表示该行不脏）；`DIRTY_LO/HI` 仍只做行包络，
/// 用来跳过整段干净行。软件输出按行内范围写 MMIO；GPU 输出按同一范围发
/// `TRANSFER_TO_HOST_2D + RESOURCE_FLUSH`，不再把整行 1280 像素都搬一遍。
static ROW_X0: [AtomicU16; 800] = [const { AtomicU16::new(u16::MAX) }; 800];
static ROW_X1: [AtomicU16; 800] = [const { AtomicU16::new(0) }; 800];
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
        // ADR-908：`-vga none -device virtio-gpu-pci` 下 Limine 没有帧缓冲；
        // 此时用 GPU 自报模式构造“逻辑帧缓冲”（无 MMIO 窗口，像素只进 BACK，
        // 由 `present()` 经 `display::output` 送 GPU）。默认档无此特性，行为不变。
        let limine_info = limine::framebuffer();
        let mut virtual_gpu = false;
        let info = match limine_info {
            Some(i) => i,
            None => {
                #[cfg(feature = "virtio-gpu")]
                {
                    let gi = crate::driver::virtio_gpu::init().map_err(|_| FrameError::NotProvided)?;
                    virtual_gpu = true;
                    limine::FbInfo {
                        count: 0,
                        limine_address: 0,
                        width: u64::from(gi.screen_w),
                        height: u64::from(gi.screen_h),
                        pitch: u64::from(gi.screen_w) * 4,
                        bpp: 32,
                        memory_model: MEMORY_MODEL_RGB,
                        masks: [(8, 16), (8, 8), (8, 0)],
                    }
                }
                #[cfg(not(feature = "virtio-gpu"))]
                {
                    return Err(FrameError::NotProvided);
                }
            }
        };
        if virtual_gpu {
            if info.width == 0 || info.height == 0 || (info.width * info.height) as usize > BACK_MAX {
                return Err(FrameError::BadGeometry { need: 0, have: 0, pitch: info.pitch, height: info.height });
            }
            return Ok(Self {
                win: None,
                info,
                pa: 0,
                len: 0,
                limine_is_hhdm: false,
                limine_is_ours: false,
                limine_mapped_in_ours: false,
                db: false,
                dirty: core::cell::Cell::new(false),
            });
        }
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
        // 窗口只映射一次（ADR-526 的 18 ms 实测），共用见 `hw::framebuffer_window`。
        let win = hw::framebuffer_window(pa, (pages * crate::mm::PAGE) as usize)
            .map_err(FrameError::Map)?;
        // 对账：Limine 的地址与 HHDM+pa、与我们自己映射的 VA 各差多少。
        // 只测量、不据此决定要不要映射——映射已经按物理区间做了。
        let hhdm = crate::limine::hhdm_offset();
        let ours = win.base();
        let limine_is_hhdm = hhdm != 0 && info.limine_address == hhdm + pa;
        let limine_is_ours = info.limine_address == ours;
        // **不 deref 那个地址去"试试看"**：§236 记过顺着叶子 deref 把内核打挂的现场
        // （run-943，cr2 落在 RAM 之外）。问页表要答案，不要问硬件。
        let limine_mapped_in_ours = crate::mm::is_mapped(info.limine_address);
        Ok(Self { win: Some(win), info, pa, len, limine_is_hhdm, limine_is_ours, limine_mapped_in_ours, db: false, dirty: core::cell::Cell::new(false) })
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
        let w = self.info.width.min(u16::MAX as u64) as u16;
        ROW_X0.iter().for_each(|d| d.store(0, Ordering::Relaxed));
        ROW_X1.iter().for_each(|d| d.store(w, Ordering::Relaxed));
        // **ADR-525**：全屏标脏 ⇒ 范围也要是全屏。
        DIRTY_LO.store(0, Ordering::Relaxed);
        DIRTY_HI.store(799, Ordering::Relaxed);
        true
    }

    /// 当前打包像素 → 24 位 RGB（`0x00RRGGBB`），供 GPU 的 `0xAARRGGBB` 输出转换。
    fn rgb24_from_packed(&self, packed: u32) -> u32 {
        let mut rgb = 0u32;
        let mut i = 0usize;
        while i < 3 {
            let (size, shift) = self.info.masks[i];
            if size > 0 && shift < 32 {
                let bits = u32::from(size).min(31);
                let mask = (1u32 << bits) - 1;
                let c = (packed >> shift) & mask;
                let c8 = if bits >= 8 { c >> (bits - 8) } else { c << (8 - bits) };
                rgb |= (c8 & 0xFF) << (16 - i * 8);
            }
            i += 1;
        }
        rgb
    }

    /// 软件输出：只把 `[x0, x1)` 这段写进 MMIO 显存（32bpp 走批量写，24/16bpp 逐像素）。
    fn write_row_range(&self, y: usize, x0: usize, x1: usize) {
        if x1 <= x0 {
            return;
        }
        let w = self.info.width as usize;
        let x1 = x1.min(w);
        if x0 >= x1 {
            return;
        }
        if self.info.bpp == 32 {
            let off = y * self.info.pitch as usize + x0 * 4;
            let base = y * w + x0;
            let len = x1 - x0;
            if let Some(win) = &self.win {
            let _ = win.write_each(off, len, |i| BACK[base + i].load(Ordering::Relaxed));
        }
        } else {
            let bytes_pp = u64::from(self.info.bpp / 8);
            let base = y as u64 * self.info.pitch;
            let mut x = x0;
            while x < x1 {
                let _ = self.write_pixel(
                    (base + x as u64 * bytes_pp) as usize,
                    BACK[y * w + x].load(Ordering::Relaxed),
                );
                x += 1;
            }
        }
    }

    /// 把 `[x0, x1)` 转成 `0xAARRGGBB` 交 GPU 上屏；失败返回 false（调用方回退软件行写）。
    fn gpu_row_range(&self, y: usize, x0: usize, x1: usize) -> bool {
        let w = self.info.width as usize;
        let x1 = x1.min(w);
        if x0 >= x1 {
            return true;
        }
        crate::display::output::gpu_present_rect(
            x0 as u32,
            y as u32,
            (x1 - x0) as u32,
            1,
            |x, yy| {
                let yi = yy as usize;
                let xi = x as usize;
                let idx = yi * w + xi;
                let p = BACK.get(idx).map(|a| a.load(Ordering::Relaxed)).unwrap_or(0);
                0xFF00_0000 | self.rgb24_from_packed(p)
            },
        )
        .is_ok()
    }

    fn clear_row(y: usize) {
        ROW_X0[y].store(u16::MAX, Ordering::Relaxed);
        ROW_X1[y].store(0, Ordering::Relaxed);
    }

    /// S9k/S9o：把 back buffer 上屏，**只搬脏行**。idle 不搬；指针/输入行只脏十几行，
    /// 避免 QEMU 软件 MMIO 下整帧 4MB copy 造成的点击卡顿。
    pub fn present(&self) {
        if !self.db || !self.dirty.get() {
            return;
        }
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
        let gpu = crate::display::output::use_gpu();
        let h = self.info.height as usize;
        let mut y = lo;
        while y <= hi && y < h {
            let x0 = ROW_X0[y].load(Ordering::Relaxed);
            let x1 = ROW_X1[y].load(Ordering::Relaxed);
            if x0 != u16::MAX && x1 > x0 {
                // BR_ADR908：GPU 命令失败不死锁——该行回退软件 MMIO 行写。
                if !(gpu && self.gpu_row_range(y, x0 as usize, x1 as usize)) {
                    self.write_row_range(y, x0 as usize, x1 as usize);
                }
                Self::clear_row(y);
            }
            y += 1;
        }
        // 写合并缓冲不是缓存一致内存：显式栅栏把 WC 缓冲冲到显存后，扫描端与随后
        // `read_vram` 才看到完整帧（x86_64 的 SeqCst fence 编译为 mfence，强于 sfence）。
        core::sync::atomic::fence(Ordering::SeqCst);
        DIRTY_LO.store(usize::MAX, Ordering::Relaxed);
        DIRTY_HI.store(0, Ordering::Relaxed);
        self.dirty.set(false);
    }
    /// **ADR-525 / ADR-908**：标一个像素为脏（只扩展该行的 x 范围与行包络）。
    #[inline]
    fn mark_pixel(y: usize, x: usize) {
        if y >= 800 || x >= u16::MAX as usize {
            return;
        }
        ROW_X0[y].fetch_min(x as u16, Ordering::Relaxed);
        ROW_X1[y].fetch_max((x + 1) as u16, Ordering::Relaxed);
        DIRTY_LO.fetch_min(y, Ordering::Relaxed);
        DIRTY_HI.fetch_max(y, Ordering::Relaxed);
    }
    /// **ADR-908**：旧的整行写入口已由 `write_row_range` 取代（保留注释说明来路）。
    #[allow(dead_code)]
    fn write_row(&self, off: usize, src: &[AtomicU32]) {
        // 32bpp 行快路径：整行交给 `MmioWindow::write_each` 做带检查的 volatile 写。
        // 旧版逐像素写慢，是因为显存是 **UC-**（每次写都直达设备）；现在帧缓冲映射为
        // **PAT5=WC**（见 `PageFlags::MMIO_WC`），顺序 32 位写会被写合并缓冲拼成整行
        // 突发写，不再需要先抄到 1 KiB 栈缓冲再 memcpy 的中间层（那层在 4 MB 整屏上
        // 多走两遍内存，VMware 的 SVGA VRAM 上仍会拖到扫描端看到灰底半更新帧）。
        // 异常 pitch（非 4 字节对齐）与越界仍由 `write_each` 的检查拒绝，行为与旧版一致。
        let Some(win) = &self.win else { return; };
        let _ = win.write_each(off, src.len(), |i| src[i].load(Ordering::Relaxed));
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
        (self.pa, self.len, self.info.limine_address, self.win.map_or(0, |w| w.base()))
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
        if self.db || self.win.is_none() {
            BACK[self.back_idx(x, y)].store(self.pack(rgb), Ordering::Relaxed);
            Self::mark_pixel(y as usize, x as usize);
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
        if self.db || self.win.is_none() {
            BACK[self.back_idx(x, y)].store(packed, Ordering::Relaxed);
            Self::mark_pixel(y as usize, x as usize);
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
            32 => self.win.as_ref().ok_or(FrameError::NotProvided)?.write32(off, packed).map_err(FrameError::Map),
            24 => {
                let win = self.win.as_ref().ok_or(FrameError::NotProvided)?;
                win.write8(off, packed as u8).map_err(FrameError::Map)?;
                win.write8(off + 1, (packed >> 8) as u8).map_err(FrameError::Map)?;
                win.write8(off + 2, (packed >> 16) as u8).map_err(FrameError::Map)
            }
            16 => self.win.as_ref().ok_or(FrameError::NotProvided)?.write16(off, packed as u16).map_err(FrameError::Map),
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
    /// 以 8 位 alpha 混合一个像素（AUI 玻璃面板/半透明阴影使用）。
    ///
    /// `rgb` 是 24 位 RGB，`a8` 是 0..=255 覆盖度；与 `put_mix` 使用同一组掩码，
    /// 但不会把 alpha 截成 4 位。窄字段面板按自身位宽缩放前景通道，不把 8 位值硬塞进去。
    pub fn put_alpha(&self, x: u64, y: u64, rgb: u32, a8: u8) -> Result<(), FrameError> {
        if a8 == 0 {
            return Ok(());
        }
        if a8 == 255 {
            return self.put(x, y, rgb);
        }
        let p = self.get(x, y)?;
        let ch = [(rgb >> 16) & 0xFF, (rgb >> 8) & 0xFF, rgb & 0xFF];
        let a = u32::from(a8);
        let mut out = 0u32;
        for (i, &(size, shift)) in self.info.masks.iter().enumerate() {
            if size == 0 || shift >= 32 {
                continue;
            }
            let bits = size.min(31);
            let mask = (1u32 << bits) - 1;
            let c = (p >> shift) & mask;
            let fg = if bits >= 8 {
                ch[i] << (bits - 8)
            } else {
                ch[i] >> (8 - bits)
            };
            let m = (c * (255 - a) + fg * a + 127) / 255;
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
        if self.win.is_none() {
            return Ok(BACK[self.back_idx(x, y)].load(Ordering::Relaxed));
        }
        // WC 映射下读回前先冲写合并缓冲，否则可能读到尚未落显存的旧像素。
        core::sync::atomic::fence(Ordering::SeqCst);
        self.win.as_ref().ok_or(FrameError::NotProvided)?.read32(off).map_err(FrameError::Map)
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
        let Some(win) = self.win.as_ref() else {
            return Ok(BACK[self.back_idx(x, y)].load(Ordering::Relaxed));
        };
        core::sync::atomic::fence(Ordering::SeqCst);
        match self.info.bpp {
            32 => win.read32(off).map_err(FrameError::Map),
            24 => {
                let b0 = win.read8(off).map_err(FrameError::Map)?;
                let b1 = win.read8(off + 1).map_err(FrameError::Map)?;
                let b2 = win.read8(off + 2).map_err(FrameError::Map)?;
                Ok(u32::from(b0) | (u32::from(b1) << 8) | (u32::from(b2) << 16))
            }
            16 => win.read16(off).map(u32::from).map_err(FrameError::Map),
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
        // 直写模式下（db=false）这里没走 present：把 WC 缓冲冲干净再让宿主/判据读屏。
        core::sync::atomic::fence(Ordering::SeqCst);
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