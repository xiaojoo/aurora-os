//! ADR-352：表面对象——可共享的大块像素内存。
//!
//! ## 这个模块为什么存在
//!
//! AUI 方案 §2.2 的三选一里选了"新增表面对象"（形状接近 dma-buf/GEM）。理由是**实测**：
//! 今天的四个原语一块 1280x800x4 都给不出来——
//!
//! | 原语 | 上限 | 1000 页需要 |
//! |---|---|---|
//! | `MAX_VMO_PAGES` | 16 页 | 63 个 VMO |
//! | `MAX_VMOS` | 16 个对象 ≈ 1 MiB | 全表只够 256 页，**一块都凑不出来** |
//! | `MAX_LAZY_PAGES` | 64 页 | 差 16 倍 |
//! | `MAX_AS_MAP_PAGES` | 16 页/次 | 63 次调用 |
//!
//! ## 三条硬约束（都是踩过的坑，不是风格）
//!
//! 1. **静态表不能按页数展开。** `[u64; 1000]` x 20 = 160 KiB，还要一次 1000 项清零——
//!    ADR-179 记过同形（`[0u8; MAX_HANDLES]` 打穿内核栈）。所以页集合按**段**记：
//!    `SegRef { base_page, n }`，`n <= SEG_PAGES`，20 表面 x 16 段 x 16 B ≈ 5 KiB。
//! 2. **段是"退化而不是失败"的手段。** 一次要 1000 页连续块在 1 GiB 机器刚启动时大概率能拿到，
//!    跑一会儿之后不保证；分段让"找不到大块"退化成"多几次分配"，而不是整块放弃。
//! 3. **格式白名单由内核校验，不信客户端自述。** 让合成器信任客户端的 format 等于把
//!    "通道错位"（画面出来了但颜色不对、几何全对、任何判据都不会红）搬进产品路径——
//!    `display/frame.rs` 的模块头记过同一个坑。
//!
//! ## 不做什么
//!
//! 不做 GPU 显存管理、不做 dma-buf、不做多扫描输出、不做格式转换。首期只有 32bpp。

use crate::memory::mm;
use crate::sync::{IrqSpinLock, RANK_VMM};

/// 表面数上限。ADR-352 §2.3：10 窗口 x 双缓冲 = 20。
///
/// **不是 10**：10 是窗口数上限；双缓冲是每窗口两块表面，所以表长必须是 20。
pub const MAX_SURFACES: usize = 20;
/// 单表面页数上限。1280x800x4 = 4 096 000 B / 4096 = 1000 页。
pub const MAX_SURFACE_PAGES: usize = 1000;
/// 单表面宽度上限（像素）。
pub const MAX_SURFACE_W: u32 = 1280;
/// 单表面高度上限（像素）。
pub const MAX_SURFACE_H: u32 = 800;
/// 每段的页数上限。`ceil(1000 / 64) = 16` 段。
pub const SEG_PAGES: usize = 64;
/// 单表面的段数上限。
pub const MAX_SURFACE_SEGS: usize = 16;

/// 格式白名单。**只有这两个**，其余一律 `E_INVALID`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// 每像素 4 字节，alpha 位被忽略。
    Xrgb8888,
    /// 每像素 4 字节，alpha 由合成器保证预乘（内核不管）。
    Argb8888,
}

impl Format {
    /// 从用户给的值解析；不在白名单回 `None`（调用方转成 `E_INVALID` 并记 `bad_format`）。
    pub const fn from_u16(v: u16) -> Option<Format> {
        match v {
            0x01 => Some(Format::Xrgb8888),
            0x02 => Some(Format::Argb8888),
            _ => None,
        }
    }

    /// 每像素字节数。首期两种都是 4。
    pub const fn bytes_per_px(self) -> u32 {
        4
    }
}

/// 一段连续物理页。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SegRef {
    /// 起始物理页号（物理基址 / PAGE）。
    pub base_page: u64,
    /// 本段页数，`1..=SEG_PAGES`。
    pub n: u16,
}

const SEG_EMPTY: SegRef = SegRef { base_page: 0, n: 0 };

/// 一个表面。
#[derive(Clone, Copy)]
pub struct SurfaceEntry {
    used: bool,
    gen: u32,
    format: u16,
    width: u32,
    height: u32,
    stride: u32,
    pages: u32,
    segs_len: u16,
    segs: [SegRef; MAX_SURFACE_SEGS],
}

const SURF_EMPTY: SurfaceEntry = SurfaceEntry {
    used: false,
    gen: 0,
    format: 0,
    width: 0,
    height: 0,
    stride: 0,
    pages: 0,
    segs_len: 0,
    segs: [SEG_EMPTY; MAX_SURFACE_SEGS],
};

/// 表面的只读快照（给 `SYS_DISPLAY_INFO` 与映射路径用）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SurfaceInfo {
    /// 世代号。
    pub gen: u32,
    /// 格式原值（`Format` 的白名单值）。
    pub format: u16,
    /// 宽（像素）。
    pub width: u32,
    /// 高（像素）。
    pub height: u32,
    /// 步长（字节/行）。
    pub stride: u32,
    /// 实际页数。
    pub pages: u32,
    /// 段数。
    pub segs_len: u16,
}

/// 创建失败原因。**每种拒绝各有一个名字**（ADR-352 §2.4：拒绝必须带名字，
/// 否则"起不来"会看起来像"卡住"）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfError {
    /// 格式不在白名单。
    BadFormat,
    /// 宽或高为 0。
    ZeroSize,
    /// 宽/高超过上限。
    TooBig,
    /// 页数超过 `MAX_SURFACE_PAGES`，或 `stride * height` 溢出。
    TooManyPages,
    /// 表满（`MAX_SURFACES` 个都在用）。
    TableFull,
    /// 物理页拿不到。**禁止**返回一块"部分清零"的表面。
    NoPages,
    /// 槽号/世代号对不上。
    NoSuch,
}

struct SurfaceTable {
    items: [SurfaceEntry; MAX_SURFACES],
    /// 拒绝计数（ADR-352 §2.4）。
    bad_format: u64,
    too_big: u64,
    no_pages: u64,
    table_full: u64,
}

const TABLE_EMPTY: SurfaceTable = SurfaceTable {
    items: [SURF_EMPTY; MAX_SURFACES],
    bad_format: 0,
    too_big: 0,
    no_pages: 0,
    table_full: 0,
};

static TABLE: IrqSpinLock<SurfaceTable> = IrqSpinLock::new(RANK_VMM, TABLE_EMPTY);

/// 拒绝计数快照 `(bad_format, too_big, no_pages, table_full)`。
pub fn reject_counters() -> (u64, u64, u64, u64) {
    let mut g = TABLE.lock();
    let t = g.get();
    (t.bad_format, t.too_big, t.no_pages, t.table_full)
}

/// 当前在用的表面数。
pub fn surface_count() -> usize {
    let mut g = TABLE.lock();
    let t = g.get();
    let mut n = 0usize;
    let mut i = 0usize;
    while i < MAX_SURFACES {
        if let Some(e) = t.items.get(i) {
            if e.used {
                n += 1;
            }
        }
        i += 1;
    }
    n
}

/// 世代号 +1；`0` 跳过（0 表示"从未分配"）。
const fn next_gen(g: u32) -> u32 {
    let n = g.wrapping_add(1);
    if n == 0 { 1 } else { n }
}

/// 创建一个表面。
///
/// 五道校验（ADR-352 §2.2）：格式白名单、w/h 非零、w/h 不超上限、
/// `stride * height` 不溢出且不超 `MAX_SURFACE_PAGES`。任一不过就拒，**不降级、不猜**。
pub fn create(width: u32, height: u32, format: u16) -> Result<(u16, u32), SurfError> {
    let fmt = match Format::from_u16(format) {
        Some(f) => f,
        None => {
            let mut g = TABLE.lock();
            g.get().bad_format += 1;
            return Err(SurfError::BadFormat);
        }
    };
    if width == 0 || height == 0 {
        return Err(SurfError::ZeroSize);
    }
    if width > MAX_SURFACE_W || height > MAX_SURFACE_H {
        let mut g = TABLE.lock();
        g.get().too_big += 1;
        return Err(SurfError::TooBig);
    }
    // stride 由内核算，不信客户端（ADR-352 §2.1）。首期只有 32bpp，天然 4 字节对齐。
    let Some(stride) = width.checked_mul(fmt.bytes_per_px()) else {
        return Err(SurfError::TooManyPages);
    };
    let Some(bytes) = stride.checked_mul(height) else {
        return Err(SurfError::TooManyPages);
    };
    let Some(pages) = bytes.checked_add(mm::PAGE as u32 - 1).map(|v| v / mm::PAGE as u32) else {
        return Err(SurfError::TooManyPages);
    };
    if pages == 0 || pages as usize > MAX_SURFACE_PAGES {
        let mut g = TABLE.lock();
        g.get().too_big += 1;
        return Err(SurfError::TooManyPages);
    }

    // 先分配**所有**段，全成功才落表：失败要能把已拿的还回去（禁止"部分清零"的表面）。
    let mut segs = [SEG_EMPTY; MAX_SURFACE_SEGS];
    let mut segs_len = 0usize;
    let mut left = pages as usize;
    while left > 0 {
        if segs_len >= MAX_SURFACE_SEGS {
            release_segs(&segs[..segs_len]);
            return Err(SurfError::NoPages);
        }
        let n = if left > SEG_PAGES { SEG_PAGES } else { left };
        let owned = match mm::phys_alloc_contig(n, crate::vmo::MOD_VMO, 0) {
            Ok(v) => v,
            Err(_) => {
                release_segs(&segs[..segs_len]);
                let mut g = TABLE.lock();
                g.get().no_pages += 1;
                return Err(SurfError::NoPages);
            }
        };
        let base_page = owned.base().0 / mm::PAGE as u64;
        // 所有权交给表面表：`forget` 掉 OwnedFrames，否则它的 Drop 会当场把页还回去。
        core::mem::forget(owned);
        if let Some(slot) = segs.get_mut(segs_len) {
            *slot = SegRef { base_page, n: n as u16 };
        }
        segs_len += 1;
        left -= n;
    }

    let mut g = TABLE.lock();
    let t = g.get();
    let mut free = None;
    let mut i = 0usize;
    while i < MAX_SURFACES {
        if let Some(e) = t.items.get(i) {
            if !e.used {
                free = Some(i);
                break;
            }
        }
        i += 1;
    }
    let Some(slot) = free else {
        t.table_full += 1;
        drop(g);
        release_segs(&segs[..segs_len]);
        return Err(SurfError::TableFull);
    };
    let gen = next_gen(t.items.get(slot).map(|e| e.gen).unwrap_or(0));
    if let Some(e) = t.items.get_mut(slot) {
        *e = SurfaceEntry {
            used: true,
            gen,
            format,
            width,
            height,
            stride,
            pages,
            segs_len: segs_len as u16,
            segs,
        };
    }
    Ok((slot as u16, gen))
}

/// 把一组段还给物理分配器。
fn release_segs(segs: &[SegRef]) {
    // mm::phys_free 是私有的（只给 OwnedFrames::drop 用）。公开路径只有 OwnedFrames::drop，
    // 而它按 order 归还 2^order 页——phys_alloc_contig 返回时 order 填 0（表示"非 2 的幂块"），
    // 所以那段页**没有**一个能一次还回去的公开原语。
    //
    // 因此给 mm 加一个公开的 phys_free_pages(base_page, n, owner)（见 mm.rs），
    // 它内部逐页调既有的私有 phys_free。这不是"绕过所有权"，是把"连续块归还"这条既有缺口补上。
    let mut i = 0usize;
    while i < segs.len() {
        if let Some(s) = segs.get(i) {
            if s.n > 0 {
                crate::memory::mm::phys_free_pages(s.base_page, s.n as usize, crate::vmo::MOD_VMO);
            }
        }
        i += 1;
    }
}

/// 查一个表面（槽号 + 世代号）。
pub fn info(slot: u16, gen: u32) -> Option<SurfaceInfo> {
    let mut g = TABLE.lock();
    let t = g.get();
    let e = t.items.get(slot as usize)?;
    if !e.used || e.gen != gen {
        return None;
    }
    Some(SurfaceInfo {
        gen: e.gen,
        format: e.format,
        width: e.width,
        height: e.height,
        stride: e.stride,
        pages: e.pages,
        segs_len: e.segs_len,
    })
}

/// 取第 `i` 段的物理页号与页数（映射路径用）。
pub fn seg_at(slot: u16, gen: u32, i: usize) -> Option<SegRef> {
    let mut g = TABLE.lock();
    let t = g.get();
    let e = t.items.get(slot as usize)?;
    if !e.used || e.gen != gen {
        return None;
    }
    if i >= e.segs_len as usize {
        return None;
    }
    e.segs.get(i).copied()
}

/// 每次持表锁最多搬 256 B。只把副本交给输出层，禁止持锁访问显示设备。
pub(super) const SPAN_PIXELS: usize = 64;

/// 把一行的非空片段读进内核暂存区。成功时返回 1..=dst.len()，段尾可短读。
/// create 保证只有最后一段允许不足 SEG_PAGES，因此可直接从字节偏移定位段。
pub(super) fn read_span(
    slot: u16,
    gen: u32,
    x: u32,
    y: u32,
    dst: &mut [u32],
) -> Option<usize> {
    let hhdm = crate::limine::hhdm_offset();
    if hhdm == 0 || dst.is_empty() || dst.len() > SPAN_PIXELS {
        return None;
    }
    let mut g = TABLE.lock();
    let e = g.get().items.get(slot as usize)?;
    if !e.used || e.gen != gen || y >= e.height || x.checked_add(dst.len() as u32)? > e.width {
        return None;
    }
    // create 已核对 stride * height，两个格式均为 4 字节像素。
    let offset = y as usize * e.stride as usize + x as usize * 4;
    let index = offset / (SEG_PAGES * mm::PAGE);
    let within = offset % (SEG_PAGES * mm::PAGE);
    if index >= e.segs_len as usize {
        return None;
    }
    let seg = e.segs.get(index)?;
    let available = (seg.n as usize * mm::PAGE).checked_sub(within)? / 4;
    let count = available.min(dst.len());
    if count == 0 {
        return None;
    }
    let pa = seg.base_page.checked_mul(mm::PAGE as u64)?.checked_add(within as u64)?;
    let start = hhdm.checked_add(pa)?;
    start.checked_add((count * 4 - 1) as u64)?;
    // TABLE 锁保证窗口只在物理段存活期间使用。用户态可同时改像素，
    // 使用窗口逐字易失读取，不构造共享引用，也不承诺一行的原子性。
    let window = crate::hw::MmioWindow::of_mapped(start, count * 4);
    for (i, px) in dst.iter_mut().take(count).enumerate() {
        *px = window.read32(i * 4).ok()?;
    }
    Some(count)
}

/// 销毁一个表面。**只有主人能调**（调用方在句柄层已校验 `RIGHT_WRITE`）。
///
/// 先还页、再清表项：顺序反了会让"表项已空但页没还"的窗口被并发看到。
pub fn destroy(slot: u16, gen: u32) -> bool {
    let mut g = TABLE.lock();
    let t = g.get();
    let Some(e) = t.items.get(slot as usize) else {
        return false;
    };
    if !e.used || e.gen != gen {
        return false;
    }
    let segs = e.segs;
    let n = e.segs_len as usize;
    if let Some(slot_e) = t.items.get_mut(slot as usize) {
        // 保留 gen（与 handle 的"释放时保留世代"同律），只把 used 清掉。
        *slot_e = SurfaceEntry { gen: slot_e.gen, ..SURF_EMPTY };
    }
    drop(g);
    release_segs(&segs[..n]);
    true
}
