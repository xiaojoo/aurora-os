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

use core::sync::atomic::{AtomicU32, Ordering};
use super::{damage::Damage, output};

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
    /// 设备忙或命令未确认完成。
    Unavailable,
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
    damage: core::cell::RefCell<Damage>,
}

/// S9k：离屏 back buffer（按 width*height 紧凑排，不含 pitch）。单核 UI 串行绘制，
/// 绘制只发生在 park 主循环体（不在 IRQ 上下文），故无并发写；present 与绘制同循环串行。
/// 唯一常驻 CPU 画布。ACQUIRE 后仅显示持有者可提交，设备从自己的 DMA 缓冲扫描。
static BACK: [AtomicU32; BACK_MAX] = [const { AtomicU32::new(0) }; BACK_MAX];
const BACK_MAX: usize = 1280 * 800;

#[cfg(feature = "virtio-gpu")]
pub(super) fn back_buffer() -> &'static [AtomicU32] {
    &BACK
}

/// Only the live desktop owns the pending-damage queue. Other Frame clients
/// retain the synchronous completion contract of present_checked().
#[cfg(feature = "desktop-ui")]
pub(crate) struct DesktopPresenter<'a> {
    frame: &'a Frame,
    #[cfg(feature = "gpu-async")]
    flips: Option<super::flip_history::FlipHistory>,
}

#[cfg(feature = "desktop-ui")]
impl<'a> DesktopPresenter<'a> {
    /// The initial synchronous present has completed before this call.
    pub(crate) fn new(frame: &'a Frame) -> Result<Self, FrameError> {
        #[cfg(feature = "gpu-async")]
        let flips = if frame.win.is_none() && frame.db && output::enable_flips()? {
            Some(super::flip_history::FlipHistory::Fresh)
        } else {
            None
        };
        Ok(Self {
            frame,
            #[cfg(feature = "gpu-async")]
            flips,
        })
    }

    pub(crate) fn pending(&self) -> bool {
        #[cfg(feature = "gpu-async")]
        return self.flips.as_ref().is_some_and(|history| history.pending());
        #[cfg(not(feature = "gpu-async"))]
        false
    }

    #[cfg(feature = "gpu-async")]
    pub(crate) fn poll(&mut self) -> Result<(), FrameError> {
        if let Some(history) = &mut self.flips {
            history.poll(output::poll_flip)?;
        }
        Ok(())
    }

    /// Retry previously coalesced damage even on a tick without new input.
    /// A busy queue consumes nothing. The returned bool denotes submission.
    pub(crate) fn present(&mut self, changed: bool) -> Result<bool, FrameError> {
        #[cfg(feature = "gpu-async")]
        if let Some(history) = &mut self.flips {
            let mut dirty = self.frame.damage.borrow_mut();
            return history.submit(&mut dirty, output::GPU_MODE, output::submit_flip);
        }
        if changed {
            self.frame.present_checked()?;
        }
        Ok(changed)
    }
}

impl Frame {
    /// Current product output. A GPU frame does not need a bootloader
    /// mapping and a new view never clears existing pixels or marks them dirty.
    pub fn output() -> Result<Self, FrameError> {
        #[cfg(feature = "virtio-gpu")]
        if output::is_gpu() {
            #[cfg(feature = "gpu-async")]
            if !output::accepts_sync() {
                return Err(FrameError::Unavailable);
            }
            let (w, h) = output::GPU_MODE;
            let info = FbInfo {
                count: 1, limine_address: 0, width: w.into(), height: h.into(),
                pitch: u64::from(w) * 4, bpp: 32, memory_model: MEMORY_MODEL_RGB,
                masks: [(8, 16), (8, 8), (8, 0)],
            };
            return Ok(Self {
                win: None, info, pa: 0, len: 0, limine_is_hhdm: false, limine_is_ours: false,
                limine_mapped_in_ours: false, db: true, damage: core::cell::RefCell::new(Damage::new()),
            });
        }
        Self::init()
    }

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
        let scan = output::firmware_scan();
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
        Ok(Self { win: Some(win), info, pa, len, limine_is_hhdm, limine_is_ours, limine_mapped_in_ours, db: false, damage: core::cell::RefCell::new(Damage::new()) })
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
        self.mark(0, 0, self.info.width as usize, self.info.height as usize);
        true
    }

    #[inline]
    fn mark(&self, x: u64, y: u64, w: usize, h: usize) {
        self.damage.borrow_mut().add(x as u32, y as u32, w as u32, h as u32,
            self.info.width as u32, self.info.height as u32);
    }

    pub fn present(&self) {
        if let Err(error) = self.present_checked() {
            crate::log_warn!("frame: present failed {:?}", error);
        }
    }

    /// Keep all pending damage if an upload fails. Direct writes also
    /// need a WC fence before a success receipt can reach the caller.
    pub fn present_checked(&self) -> Result<(), FrameError> {
        if !self.db {
            core::sync::atomic::fence(Ordering::SeqCst);
            return Ok(());
        }
        let mut damage = self.damage.borrow_mut();
        if damage.is_empty() {
            return Ok(());
        }
        if let Some(win) = self.win {
            let bytes = usize::from(self.info.bpp / 8);
            for r in damage.rects() {
                for y in r.y..r.y + r.height {
                    let first = self.back_idx(r.x.into(), y.into());
                    let row = &BACK[first..first + r.width as usize];
                    let base = y as usize * self.info.pitch as usize + r.x as usize * bytes;
                    if bytes == 4 {
                        win.write_each(base, row.len(), |i| row[i].load(Ordering::Relaxed))
                            .map_err(FrameError::Map)?;
                    } else {
                        for (i, px) in row.iter().enumerate() {
                            self.write_pixel(base + bytes * i, px.load(Ordering::Relaxed))?;
                        }
                    }
                }
            }
            core::sync::atomic::fence(Ordering::SeqCst);
        } else {
            #[cfg(feature = "virtio-gpu")]
            output::present(&BACK, &damage)?;
            #[cfg(not(feature = "virtio-gpu"))]
            return Err(FrameError::NotProvided);
        }
        *damage = Damage::new();
        Ok(())
    }

    /// A surface span or AUI fill never straddles two rows. Check its
    /// full extent before writing anything, and mark the span just once.
    fn store_span(&self, x: u64, y: u64, n: usize, pixel: impl Fn(usize) -> u32)
        -> Result<(), FrameError>
    {
        if y >= self.info.height || x > self.info.width || n as u64 > self.info.width - x {
            return Err(FrameError::OutOfBounds { x, y, width: self.info.width, height: self.info.height });
        }
        if n == 0 {
            return Ok(());
        }
        if self.db {
            let first = self.back_idx(x, y);
            for (i, dst) in BACK[first..first+n].iter().enumerate() {
                dst.store(pixel(i), Ordering::Relaxed);
            }
            self.mark(x, y, n, 1);
            return Ok(());
        }
        let bytes = usize::from(self.info.bpp / 8);
        let off = y as usize * self.info.pitch as usize + x as usize * bytes;
        if bytes == 4 {
            return self.window()?.write_each(off, n, pixel).map_err(FrameError::Map);
        }
        for i in 0..n {
            self.write_pixel(off + bytes * i, pixel(i))?;
        }
        Ok(())
    }

    pub fn put_rgb_row(&self, x: u64, y: u64, pixels: &[u32]) -> Result<(), FrameError> {
        self.store_span(x, y, pixels.len(), |i| self.pack(pixels[i]))
    }

    #[cfg(feature = "desktop-ui")]
    pub fn fill_span(&self, x: u16, y: u16, n: u16, rgba: u32) -> Result<(), FrameError> {
        let packed = self.pack(rgba);
        self.store_span(x.into(), y.into(), n.into(), |_| packed)
    }

    fn window(&self) -> Result<MmioWindow, FrameError> {
        self.win.ok_or(FrameError::NotProvided)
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
        if self.db {
            BACK[self.back_idx(x, y)].store(self.pack(rgb), Ordering::Relaxed);
            self.mark(x, y, 1, 1);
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
            self.mark(x, y, 1, 1);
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
            32 => self.window()?.write32(off, packed).map_err(FrameError::Map),
            24 => {
                self.window()?.write8(off, packed as u8).map_err(FrameError::Map)?;
                self.window()?.write8(off + 1, (packed >> 8) as u8).map_err(FrameError::Map)?;
                self.window()?.write8(off + 2, (packed >> 16) as u8).map_err(FrameError::Map)
            }
            16 => self.window()?.write16(off, packed as u16).map_err(FrameError::Map),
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
        if self.db {
            return Ok(BACK[self.back_idx(x, y)].load(Ordering::Relaxed));
        }
        self.read_vram(x, y)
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
        #[cfg(feature = "virtio-gpu")]
        if self.win.is_none() {
            return output::read_pixel(x as u32, y as u32);
        }
        let off = (y * self.info.pitch + x * u64::from(self.info.bpp / 8)) as usize;
        core::sync::atomic::fence(Ordering::SeqCst);
        match self.info.bpp {
            32 => self.window()?.read32(off).map_err(FrameError::Map),
            24 => {
                let b0 = self.window()?.read8(off).map_err(FrameError::Map)?;
                let b1 = self.window()?.read8(off + 1).map_err(FrameError::Map)?;
                let b2 = self.window()?.read8(off + 2).map_err(FrameError::Map)?;
                Ok(u32::from(b0) | (u32::from(b1) << 8) | (u32::from(b2) << 16))
            }
            16 => self.window()?.read16(off).map(u32::from).map_err(FrameError::Map),
            _ => Err(FrameError::UnsupportedMode { bpp: self.info.bpp, memory_model: self.info.memory_model }),
        }
    }

    pub fn fill(&self, rgb: u32) -> Result<(), FrameError> {
        let packed = self.pack(rgb);
        for y in 0..self.info.height {
            self.store_span(0, y, self.info.width as usize, |_| packed)?;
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