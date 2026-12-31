//! ADR-355：显示提交（94/95/96/97 号的落地）。
//!
//! ## 这个模块解决什么
//!
//! AUI §3.5 要求"合成器能提交一帧、并且与 CLI 终端共存"。今天两边都没有：
//! 帧缓冲只有 `fbcon` 一个主人，它把文本栅格化后直写显存，没有"谁在画"的概念。
//!
//! ## 三条裁决（ADR-355 §2）
//!
//! 1. **只有持显示权限的进程能 PRESENT**（两道判据：已 ACQUIRE + 是持有者）。
//! 2. **fbcon 与图形栈互斥**：ACQUIRE 后 `DISPLAY_OWNER != 0`，fbcon 所有写入口直接返回
//!    "没画"（与今天 `frozen()` 的返回形状**逐字相同**）；RELEASE 后恢复。
//! 3. **FROZEN 单向闩必须在 ACQUIRE 之前显式排除**（红线）：`FROZEN` 全文件只有一处
//!    `store(true)`、没有复位点 ⇒ 一旦冻结过，RELEASE 之后 fbcon 再也画不出字，
//!    表现为"CLI 回退得到一块永远黑着的屏，而串口日志一切正常"。
//!
//! ## 为什么不改 fbcon 的冻结语义
//!
//! 冻结是 S6b 的既有契约（`main.rs` 在测试图案阶段调 `freeze_band`），判定表有行依赖它。
//! 本模块**只增加一个独立的所有者标志**，不碰 `FROZEN` 一个字节；
//! 不 ACQUIRE 时 `DISPLAY_OWNER` 恒为 0，fbcon 行为与今天**逐字节相同**。

use core::sync::atomic::{AtomicU64, AtomicU8, Ordering};

/// 一次 PRESENT 最多几个脏矩形。超过回 `E_TOO_LONG`，**不截断**
/// （截断会让"少画一块"看起来像"画完了"）。
pub const MAX_DIRTY_RECTS: usize = 32;
/// `DisplayInfoV1` 的字节数。
pub const DISPLAY_INFO_BYTES: usize = 32;
/// 脏矩形的字节数。
pub const DIRTY_RECT_BYTES: usize = 16;
/// `DisplayInfoV1.magic` = `'DSPL'`。
pub const DISPLAY_MAGIC: u32 = 0x4453_504C;

/// 0 = fbcon；否则为 (全局任务下标 + 1, 任务 id)。一次 CAS 发布或撤销整个身份，
/// 避免先置持有标志、再分两次更新身份时，另一颗 CPU 读到上个持有者的值。
static DISPLAY_OWNER: AtomicU64 = AtomicU64::new(0);
/// 累计 PRESENT 次数与搬运字节数（判据 D6 用）。
static PRESENTS: AtomicU8 = AtomicU8::new(0);
static PRESENT_BYTES: AtomicU64 = AtomicU64::new(0);

/// 图形栈是否持有显示。**fbcon 的每个写入口都要先问它。**
#[inline]
pub fn gfx_owns_display() -> bool {
    DISPLAY_OWNER.load(Ordering::Acquire) != 0
}

fn owner_word(gidx: usize, id: u32) -> Option<u64> {
    let high = u32::try_from(gidx).ok()?.checked_add(1)?;
    Some((u64::from(high) << 32) | u64::from(id))
}

/// ADR-362：ACQUIRE 和 PRESENT 都使用 current_identity 的两格，槽号重用不继承显示权。
pub fn owns_display(owner: (usize, u32)) -> bool {
    owner_word(owner.0, owner.1) == Some(DISPLAY_OWNER.load(Ordering::Acquire))
}

/// 取得显示所有权。返回 `Err(())` 表示"已被别人持有"或"FROZEN 已置位"。
///
/// **FROZEN 前置检查是红线**（ADR-355 §2.4）：冻结不可逆，一旦带着冻结状态 ACQUIRE，
/// RELEASE 之后 fbcon 永远画不出字。
pub fn acquire(gidx: usize, id: u32) -> Result<(), AcquireError> {
    // 红线：先查冻结。顺序不能反——先 CAS 成功再查冻结，失败时就得回滚所有权。
    #[cfg(feature = "framebuffer")]
    if crate::display::fbcon::Term::frozen() {
        return Err(AcquireError::Frozen);
    }
    let word = owner_word(gidx, id).ok_or(AcquireError::Busy)?;
    match DISPLAY_OWNER.compare_exchange(0, word, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => Ok(()),
        // 已经有人持有。**同一持有者重复 ACQUIRE 也拒**：那会让 RELEASE 计数错乱。
        Err(_) => Err(AcquireError::Busy),
    }
}

/// 归还显示所有权。只有持有者能调。
pub fn release(gidx: usize, id: u32) -> Result<(), AcquireError> {
    let word = owner_word(gidx, id).ok_or(AcquireError::NotOwner)?;
    DISPLAY_OWNER.compare_exchange(word, 0, Ordering::AcqRel, Ordering::Acquire)
        .map(|_| ())
        .map_err(|_| AcquireError::NotOwner)
}

/// 进程退出时无条件清所有权（ADR-355 §2.3 的最后一条）。
///
/// **必须调**：不调的话一次客户端崩溃就把屏幕永久锁死，后续谁 ACQUIRE 都回 `Busy`，
/// 表现是"起不来像卡住"。
pub fn force_release_for(gidx: usize, id: u32) {
    // 未持有或已归还即无事可做。不能先查后写，期间可能已经换了持有者。
    let _ = release(gidx, id);
}

/// ACQUIRE 失败原因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AcquireError {
    /// 已被别人持有（含同一持有者重复 ACQUIRE）。
    Busy,
    /// `FROZEN` 已置位 —— 不可逆，拒（红线）。
    Frozen,
    /// 不是持有者。
    NotOwner,
}

/// 一个脏矩形（左闭右开）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DirtyRect {
    /// 宽（像素）。
    pub w: u32,
    /// 高（像素）。
    pub h: u32,
    /// 左上 x。
    pub x: u32,
    /// 左上 y。
    pub y: u32,
}

impl DirtyRect {
    /// 从 16 字节小端解出。
    pub fn from_bytes(b: &[u8; DIRTY_RECT_BYTES]) -> Self {
        let mut w = [0u8; 4];
        let mut h = [0u8; 4];
        let mut x = [0u8; 4];
        let mut y = [0u8; 4];
        w.copy_from_slice(&b[0..4]);
        h.copy_from_slice(&b[4..8]);
        x.copy_from_slice(&b[8..12]);
        y.copy_from_slice(&b[12..16]);
        Self {
            w: u32::from_le_bytes(w),
            h: u32::from_le_bytes(h),
            x: u32::from_le_bytes(x),
            y: u32::from_le_bytes(y),
        }
    }

    /// 是否完全落在 `w x h` 之内。**整批拒**用：任何一个越界就不应用任何矩形。
    pub fn inside(&self, w: u32, h: u32) -> bool {
        // 用 checked 加法：`x + w` 溢出说明它本来就不可能合法。
        match self.x.checked_add(self.w) {
            Some(right) if right <= w => {}
            _ => return false,
        }
        match self.y.checked_add(self.h) {
            Some(bottom) if bottom <= h => {}
            _ => return false,
        }
        true
    }
}

/// PRESENT 失败原因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresentError {
    /// 没 ACQUIRE 或不是持有者。
    Denied,
    /// 矩形条数超过 `MAX_DIRTY_RECTS`。
    TooMany,
    /// 有矩形越界 —— **整批拒，不部分应用**。
    OutOfBounds,
    /// 没有帧缓冲。
    NoFramebuffer,
}

/// 把表面的脏矩形拷到帧缓冲并 `present()`。返回实际搬运的字节数。
///
/// **为什么按矩形搬而不是整帧**：S9o 的实测教训——QEMU 软件 MMIO 下整帧 4 MB copy
/// 是点击卡顿的主因；`present()` 本身只搬脏行。这里再按矩形收窄一次。
#[cfg(feature = "framebuffer")]
pub fn present_rects(
    owner: (usize, u32),
    surface_slot: u16,
    surface_gen: u32,
    rects: &[DirtyRect],
) -> Result<u64, PresentError> {
    use crate::display::frame::Frame;
    // **持有者判据在这里，不只在 syscall 层**（ADR-365）。
    //
    // 原来只有 `sys_display_present` 查 `gfx_owns_display()`，于是任何**绕过 syscall 的
    // 内部调用**（ktest、将来的内核内合成器）都能未授权写屏。
    // 闸放在实现里才是真的闸；放在入口只是"这一条路设了卡"。
    // 实测：`t_display_submit_live` 的 D1 一开始就红（`present_rects` 返回 Ok 而不是 Denied）。
    if !owns_display(owner) {
        return Err(PresentError::Denied);
    }
    if rects.len() > MAX_DIRTY_RECTS {
        return Err(PresentError::TooMany);
    }
    let info = match crate::display::surface::info(surface_slot, surface_gen) {
        Some(i) => i,
        None => return Err(PresentError::Denied),
    };
    // **整批先查越界**：不这样做会"画了一半才发现越界"，而"少画一块"会被读成"画完了"。
    if rects.iter().any(|r| !r.inside(info.width, info.height)) {
        return Err(PresentError::OutOfBounds);
    }
    let f = match Frame::output() {
        Ok(f) => f,
        Err(_) => return Err(PresentError::NoFramebuffer),
    };
    let (fw, fh, _) = f.geom();
    let mut moved = 0u64;
    let mut row = [0u32; crate::display::surface::SPAN_PIXELS];
    for r in rects {
        // 表面整批预检通过后，只搬当前输出可见的部分，和旧路径一样不缩放。
        let right = u64::from(r.x + r.w).min(fw) as u32;
        let bottom = u64::from(r.y + r.h).min(fh) as u32;
        for y in r.y..bottom {
            let mut x = r.x;
            while x < right {
                let len = row.len().min((right - x) as usize);
                let n = crate::display::surface::read_span(
                    surface_slot, surface_gen, x, y, &mut row[..len],
                ).ok_or(PresentError::Denied)?;
                // 表面锁已释放。遇到物理段边界时 n < len，下一次从新段继续。
                f.put_rgb_row(u64::from(x), u64::from(y), &row[..n])
                    .map_err(|_| PresentError::NoFramebuffer)?;
                moved += n as u64 * 4;
                x += n as u32;
            }
        }
    }
    // **ADR-480 诊断**：moved=0 时把三个尺寸打出来，定位「为什么一个像素都没搬」。
    if moved == 0 {
        crate::log_info!(
            "present_rects: moved=0 rects={} surf={}x{} fw={} fh={} r0=({},{},{}x{})",
            rects.len(), info.width, info.height, fw, fh,
            rects.first().map(|r| r.x).unwrap_or(0),
            rects.first().map(|r| r.y).unwrap_or(0),
            rects.first().map(|r| r.w).unwrap_or(0),
            rects.first().map(|r| r.h).unwrap_or(0),
        );
    }
    f.present_checked().map_err(|_| PresentError::NoFramebuffer)?;
    PRESENTS.fetch_add(1, Ordering::Relaxed);
    PRESENT_BYTES.fetch_add(moved, Ordering::Relaxed);
    Ok(moved)
}


/// **测试用**：把表面的整块填成 `rgb`，再 `present` 全屏一个矩形。
///
/// 为什么需要它：D2（PRESENT 的像素 == 预期色）与 D3/D4（ACQUIRE 后 fbcon 不写屏 /
/// RELEASE 后恢复）都要**屏幕上真的出现某种颜色**。没有这个辅助，用例只能证
/// "present_rects 返回了字节数"，证不了"像素上屏"。
///
/// 它走的是**产品路径**（`read_span` → `Frame::put_rgb_row` → `present_checked()`），
/// 不是测试专用的后门——所以它证的东西对产品有效。
#[cfg(feature = "framebuffer")]
pub fn fill_surface_and_present(
    owner: (usize, u32),
    slot: u16,
    gen: u32,
    rgb: u32,
) -> Result<u64, PresentError> {
    use crate::display::surface;
    use crate::memory::mm;
    let info = match surface::info(slot, gen) {
        Some(i) => i,
        None => return Err(PresentError::Denied),
    };
    // 把表面的每一页按 32 位写成 rgb（表面存 0xAARRGGBB，alpha 置 FF）。
    let px = 0xFF00_0000u32 | (rgb & 0x00FF_FFFF);
    let hhdm = crate::limine::hhdm_offset();
    if hhdm == 0 {
        return Err(PresentError::Denied);
    }
    let mut seg_i = 0usize;
    while seg_i < info.segs_len as usize {
        let seg = match surface::seg_at(slot, gen, seg_i) {
            Some(s) => s,
            None => return Err(PresentError::Denied),
        };
        let mut p = 0usize;
        while p < seg.n as usize {
            let pa = (seg.base_page + p as u64) * mm::PAGE as u64;
            let base = hhdm.checked_add(pa).ok_or(PresentError::Denied)?;
            crate::hw::MmioWindow::of_mapped(base, mm::PAGE)
                .write_each(0, mm::PAGE / 4, |_| px)
                .map_err(|_| PresentError::Denied)?;
            p += 1;
        }
        seg_i += 1;
    }
    // 再走产品路径 present 全屏。
    let full = [DirtyRect { w: info.width, h: info.height, x: 0, y: 0 }];
    present_rects(owner, slot, gen, &full)
}

/// 写 `DisplayInfoV1`（32 字节）。返回写入的字节数。
#[cfg(feature = "framebuffer")]
pub fn info_bytes(out: &mut [u8; DISPLAY_INFO_BYTES]) -> Option<usize> {
    use crate::display::frame::Frame;
    let f = Frame::output().ok()?;
    let (w, h, pitch) = f.geom();
    let mut o = 0usize;
    let put_u32 = |v: u32, buf: &mut [u8; DISPLAY_INFO_BYTES], off: &mut usize| {
        let b = v.to_le_bytes();
        let mut k = 0usize;
        while k < 4 {
            if let (Some(dst), Some(src)) = (buf.get_mut(*off + k), b.get(k)) {
                *dst = *src;
            }
            k += 1;
        }
        *off += 4;
    };
    let put_u16 = |v: u16, buf: &mut [u8; DISPLAY_INFO_BYTES], off: &mut usize| {
        let b = v.to_le_bytes();
        let mut k = 0usize;
        while k < 2 {
            if let (Some(dst), Some(src)) = (buf.get_mut(*off + k), b.get(k)) {
                *dst = *src;
            }
            k += 1;
        }
        *off += 2;
    };
    // **布局必须正好 32 字节**（ADR-355 的字段表本身加起来是 34，是文档错，不是代码错）。
    // 本实现取下面这个自洽的 32 字节布局，并在 ADR-362 里记下与 ADR-355 的差异：
    //   magic u32 | version u16 | format u16 | w u16 | h u16 | stride u16 | flags u16 |
    //   reserved [u32; 3] | pad u32
    //   = 4 + 2 + 2 + 2 + 2 + 2 + 2 + 12 + 4 = 32
    put_u32(DISPLAY_MAGIC, out, &mut o);
    put_u16(1, out, &mut o);
    // format：与 ADR-352 同一套白名单，帧缓冲今天只有 32bpp XRGB 一档。
    put_u16(0x01, out, &mut o);
    put_u16(w as u16, out, &mut o);
    put_u16(h as u16, out, &mut o);
    put_u16(pitch as u16, out, &mut o);
    // flags：bit0 = 双缓冲可用，bit1 = 已被 ACQUIRE。**u16 装得下**（只有两位在用）。
    let mut flags = 0u16;
    if f.can_double_buffer() {
        flags |= 1;
    }
    if gfx_owns_display() {
        flags |= 2;
    }
    put_u16(flags, out, &mut o);
    // reserved [u32; 3] 全 0 + pad u32
    let mut r = 0usize;
    while r < 4 {
        put_u32(0, out, &mut o);
        r += 1;
    }
    debug_assert!(o == DISPLAY_INFO_BYTES);
    Some(o)
}

/// 计数快照 `(presents, bytes)`。
pub fn counters() -> (u8, u64) {
    (PRESENTS.load(Ordering::Relaxed), PRESENT_BYTES.load(Ordering::Relaxed))
}
