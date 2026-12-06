//! ADR-364：`ramfb` 扫描输出 —— 让内核自己拥有帧缓冲，而不是吃固件递过来的那块。
//!
//! ## 它解决什么
//!
//! ADR-358 实测：OVMF 的 GOP 缓冲在 `0x80000000`，QEMU 的 `vga.vram` 在 `0xfd000000`，
//! **不是同一块内存** ⇒ `screendump` 永远拍全黑 ⇒ 显示域第二台仪器失效。
//!
//! ADR-363 的裁决：主流系统（Linux DRM、Windows WDDM）**自己拥有扫描输出**，
//! 固件缓冲只是临时移交。QEMU 上对应的机制就是 `ramfb`。
//!
//! ## 三步
//!
//! 1. 从物理分配器要一块**连续**缓冲（1280x800x4 = 4 000 000 B = 977 页）；
//! 2. 把它清零（不清零就是把上一个进程的残留当画面）；
//! 3. 把 `{addr, fourcc, flags, width, height, stride}` 写回 `fw_cfg` 的 `etc/ramfb`。
//!
//! 做完之后 QEMU 从**我们给的地址**扫描 ⇒ `screendump` 拍到的就是内核写的那块。
//!
//! ## 失败时怎么办
//!
//! **不降级、不猜**：拿不到连续页或 `fw_cfg` 找不到 `etc/ramfb` 就返回 `Err`，
//! 调用方继续用 Limine 给的那块（今天的行为）。这样"没有 ramfb 的机器"照常工作，
//! 而"有 ramfb 的机器"第二台仪器恢复 —— 两种情形都不会静默走错路。

use crate::driver::fw_cfg::{self, FwCfgError, RamfbConfig, FOURCC_XR24};
use crate::memory::mm;

/// 一块已注册给 QEMU 的扫描缓冲。
#[derive(Clone, Copy, Debug)]
pub struct ScanBuffer {
    /// 起始物理地址。
    pub pa: u64,
    /// 宽（像素）。
    pub width: u32,
    /// 高（像素）。
    pub height: u32,
    /// 步长（字节/行）。
    pub stride: u32,
    /// 页数（归还时用）。
    pub pages: usize,
}

/// 注册失败原因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RamfbError {
    /// 拿不到连续物理页。
    NoPages,
    /// `fw_cfg` 里没有 `etc/ramfb`（不是 QEMU，或 QEMU 没启用该设备）。
    NoDevice(FwCfgError),
    /// 几何非法（0 或超上限）。
    BadGeometry,
}

/// 单个扫描缓冲的页数上限。1280x800x4 / 4096 = 977 页，取 1024 给余量。
pub const MAX_SCAN_PAGES: usize = 1024;

/// 分配并注册一块扫描缓冲。
///
/// **成功后 QEMU 会立刻从这块内存扫描**，所以调用方必须马上把画面画进去，
/// 否则屏幕上是清零后的黑屏（那比"拍到旧画面"好，但也不是"什么都没发生"）。
pub fn register(width: u32, height: u32) -> Result<ScanBuffer, RamfbError> {
    if width == 0 || height == 0 {
        return Err(RamfbError::BadGeometry);
    }
    let stride = match width.checked_mul(4) {
        Some(v) => v,
        None => return Err(RamfbError::BadGeometry),
    };
    let bytes = match stride.checked_mul(height) {
        Some(v) => v,
        None => return Err(RamfbError::BadGeometry),
    };
    let pages = ((bytes as usize) + mm::PAGE - 1) / mm::PAGE;
    if pages == 0 || pages > MAX_SCAN_PAGES {
        return Err(RamfbError::BadGeometry);
    }
    let owned = match mm::phys_alloc_contig(pages, crate::vmo::MOD_VMO, 0) {
        Ok(v) => v,
        Err(_) => return Err(RamfbError::NoPages),
    };
    let pa = owned.base().0;
    // 所有权交给 QEMU 的扫描器：**不 drop**（drop 会立刻把页还回去，画面就没了）。
    core::mem::forget(owned);
    // 清零：不清零就是把上一个使用者留下的内容当画面。
    let hhdm = crate::limine::hhdm_offset();
    let mut i = 0usize;
    while i < pages * mm::PAGE {
        // SAFETY: 刚分配的连续物理页，HHDM 映射在启动期建立且覆盖全部物理内存；
        // 写的是本函数独占的区间（`phys_alloc_contig` 刚返回，没有别人持有）。
        unsafe { core::ptr::write_volatile((hhdm + pa + i as u64) as *mut u8, 0) };
        i += 1;
    }
    let cfg = RamfbConfig {
        addr: pa,
        fourcc: FOURCC_XR24,
        flags: 0,
        width,
        height,
        stride,
    };
    match fw_cfg::set_ramfb(&cfg) {
        Ok(()) => Ok(ScanBuffer { pa, width, height, stride, pages }),
        Err(e) => {
            // 注册失败 ⇒ 把页还回去（**不留泄漏**）。
            mm::phys_free_pages(pa / mm::PAGE as u64, pages, crate::vmo::MOD_VMO);
            Err(RamfbError::NoDevice(e))
        }
    }
}

/// 计数快照 `(registered, bytes)` —— 判据用。
pub fn counters() -> (u32, u64) {
    let n = REGISTERED.load(core::sync::atomic::Ordering::Relaxed);
    let b = BYTES.load(core::sync::atomic::Ordering::Relaxed);
    (n, b)
}

static REGISTERED: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
static BYTES: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// 记一次成功注册（由 `register` 内部调；单独抽出来是为了判据能读）。
pub fn note_registered(bytes: u64) {
    REGISTERED.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    BYTES.fetch_add(bytes, core::sync::atomic::Ordering::Relaxed);
}
