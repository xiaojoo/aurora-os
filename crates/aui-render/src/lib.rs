//! AuroraUI 渲染（AUI 线 B 第二片）：预乘 RGBA8888、内存目标与绘制命令执行。
//!
//! ## 这个 crate 刻意**不**做什么
//!
//! 不做字体、不做抗锯齿、不做 PNG、不做窗口后端（winit 之类）。`aui-core` 只**声明**
//! [`aui_core::PixelTarget`]，这里给出它的**一个**实现 [`MemoryTarget`]，并把
//! [`aui_core::DrawCmd`] 跑一遍（[`execute`]）。
//!
//! ## 颜色一律预乘
//!
//! `aui-core` 的 `DrawCmd::FillRect { rgba }` 注释写着"预乘后的颜色"，所以本 crate 内外
//! 只有一种约定：
//!
//! - 交给 [`execute`] 的 `rgba` **必须**是预乘的（用 [`Rgba8888::premultiplied_u32`] 得到）；
//! - [`blend_over`] 的两个参数也**必须**是预乘的。
//!
//! 预乘之后 src-over 退化成一次乘法加一次加法：
//!
//! ```text
//! out = src + dst * (255 - src.a) / 255      （逐通道，含 alpha 通道）
//! ```
//!
//! 未预乘的写法要做 `(src*sa + dst*(255-sa)*da/255) / out_a`，那才会引入浮点（或定点
//! 除法的中间溢出）。**本文件没有任何浮点**。
//!
//! ## 越界一律静默裁剪，不 panic
//!
//! [`MemoryTarget::fill_span`] 的每个像素都经 `get_mut` 落地，**绝不直接索引**：
//! 越界的 `y`、越界的 `x1`、以及"缓冲区根本放不下声明的几何"，都只是**少画几个像素**。
//! 这与 UI 的常规做法一致（一个算错的矩形不应该把整帧打崩），代价是**画错不会报错**——
//! 所以边界行为由文件末尾的单元测试钉住，而不是靠调用方自觉。
//!
//! **`get_mut` 是承重的，不是摆设**：构造期只把 `stride` 抬到 `>= width`，
//! **不**把高度裁到缓冲区大小 —— 裁高度会让 `size()` 撒谎（调用方按 `size()` 排的版
//! 与实际能画的对不上），也会让 `get_mut` 变成一行永远走不到的防御代码。
//! 现在"缓冲区比 `width * height` 小"只由 `fill_span` 的 `get_mut` 兜，
//! 把它换成直接索引就会 panic（变异证红见 `short_buffer_is_dropped_per_pixel`）。
//!
//! ## 本片不实现的
//!
//! `DrawCmd::Blit`：位图要先有"源图从哪来"（句柄/像素所有权）这件事，**留给下一片**。
//! 现在它只被计数（[`ExecStats::blits_skipped`]）并跳过，一个像素都不动。

#![cfg_attr(not(test), no_std)]

use aui_core::{DrawCmd, Image, Px, PixelTarget, Rect, WidgetNode};

/// 一次 `blend_over` 里 `dst * k / 255` 的定点实现。
///
/// `+127` 是四舍五入（`k == 255` 时 `(255*255+127)/255 == 255`，不会溢出 u8）：
/// 少了这个 127，`128/255` 这类值会系统性偏小，多张半透明叠起来就发暗。
#[inline]
const fn mul_255(v: u8, k: u8) -> u8 {
    (((v as u32) * (k as u32) + 127) / 255) as u8
}

/// 颜色，**预乘** RGBA8888。
///
/// 内存序是 `0xRRGGBBAA`（红在最高字节）。这是本 crate 自己的约定，
/// 与帧缓冲的物理像素格式（BGRA/RGBX 由固件决定）无关 —— 上屏那一步才需要转换，
/// 本片不做上屏。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Rgba8888 {
    /// 红。
    pub r: u8,
    /// 绿。
    pub g: u8,
    /// 蓝。
    pub b: u8,
    /// alpha（255 = 不透明）。
    pub a: u8,
}

impl Rgba8888 {
    /// 全透明。
    pub const TRANSPARENT: Rgba8888 = Rgba8888 { r: 0, g: 0, b: 0, a: 0 };

    /// 从四个通道构造（**未预乘**的原始值；要预乘请接着调 [`Self::premultiply`]）。
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Rgba8888 {
        Rgba8888 { r, g, b, a }
    }

    /// 从 `0xRRGGBBAA` 拆包。
    pub const fn from_u32(v: u32) -> Rgba8888 {
        Rgba8888 {
            r: ((v >> 24) & 0xff) as u8,
            g: ((v >> 16) & 0xff) as u8,
            b: ((v >> 8) & 0xff) as u8,
            a: (v & 0xff) as u8,
        }
    }

    /// 打包成 `0xRRGGBBAA`。
    pub const fn to_u32(self) -> u32 {
        ((self.r as u32) << 24) | ((self.g as u32) << 16) | ((self.b as u32) << 8) | (self.a as u32)
    }

    /// 预乘：`c *= a / 255`（逐通道，alpha 不变）。`a == 255` 原样返回，`a == 0` 全零。
    pub const fn premultiply(self) -> Rgba8888 {
        if self.a == 255 {
            return self;
        }
        if self.a == 0 {
            return Rgba8888::TRANSPARENT;
        }
        Rgba8888 {
            r: mul_255(self.r, self.a),
            g: mul_255(self.g, self.a),
            b: mul_255(self.b, self.a),
            a: self.a,
        }
    }

    /// 预乘并打包成 `aui-core` 的 `DrawCmd::FillRect { rgba }` 需要的 `u32`。
    pub const fn premultiplied_u32(self) -> u32 {
        self.premultiply().to_u32()
    }
}

/// src-over 混合。**两个参数都必须是预乘的**（见模块头注释）。
///
/// 逐通道：`out = src + dst * (255 - src.a) / 255`，alpha 通道同样按这个式子算
/// （预乘表示下 alpha 也是"覆盖率"，不能单独处理）。
///
/// `src.a == 255` 时 `255 - src.a == 0`，结果**精确等于** `src`（不透明覆盖）；
/// `src.a == 0` 时结果精确等于 `dst`。
pub const fn blend_over(dst: Rgba8888, src: Rgba8888) -> Rgba8888 {
    let inv = 255 - src.a;
    // 上界：src.c <= src.a，mul_255(dst.c, inv) <= inv ⇒ 和 <= src.a + inv = 255，
    // 所以这里不会溢出；saturating 只是把"预乘不变量被破坏"时的行为钉成可预期的。
    Rgba8888 {
        r: src.r.saturating_add(mul_255(dst.r, inv)),
        g: src.g.saturating_add(mul_255(dst.g, inv)),
        b: src.b.saturating_add(mul_255(dst.b, inv)),
        a: src.a.saturating_add(mul_255(dst.a, inv)),
    }
}

/// 窗口缓冲与输出目标的像素契约。通道位置按 `u32` 数值定义。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelFormat {
    /// 绘制命令、合成中间值，预乘的 `0xRRGGBBAA`。
    PremultipliedRgba8888,
    /// 桌面像素与 `blend_span` 的源色，非预乘的 `0xAARRGGBB`。
    StraightArgb8888,
}

impl PixelFormat {
    /// 只在输入边界将源像素转为合成用预乘 RGBA。
    pub const fn decode(self, pixel: u32) -> Rgba8888 {
        match self {
            Self::PremultipliedRgba8888 => Rgba8888::from_u32(pixel),
            Self::StraightArgb8888 => Rgba8888::from_u32(pixel.rotate_left(8)).premultiply(),
        }
    }

    /// 只在整层合成结束时编码一次。alpha 为零时透明 ARGB 的隐藏色清零。
    pub fn encode(self, pixel: Rgba8888) -> u32 {
        match self {
            Self::PremultipliedRgba8888 => pixel.to_u32(),
            Self::StraightArgb8888 => {
                let a = u32::from(pixel.a);
                if a == 0 {
                    return 0;
                }
                let straight = |c: u8| ((u32::from(c) * 255 + a / 2) / a).min(255);
                (a << 24) | (straight(pixel.r) << 16) | (straight(pixel.g) << 8) | straight(pixel.b)
            }
        }
    }
}

/// 一块内存里的绘制目标：`&mut [u32]` + 宽高 + 步长（步长单位是**像素**，不是字节）。
///
/// 构造时**不**改写你给的几何（只有 `stride` 会被抬到 `>= width`），
/// 越界由每个像素的 `get_mut` 兜住，所以任何输入都不会 panic（见 [`Self::new`]）。
pub struct MemoryTarget<'a> {
    buf: &'a mut [u32],
    width: u16,
    height: u16,
    /// 每行起始像素的下标差；恒 `>= width`。
    stride: usize,
}

impl<'a> MemoryTarget<'a> {
    /// 在 `buf` 上建目标。`stride` 是每行**像素**数（不是字节数）。
    ///
    /// **只有一处静默修正**：`stride < width` 时按 `width` 抬上去。否则相邻行会互相覆盖，
    /// 而那种"画出来是对的、改一行就串色"的 bug 极难查。
    ///
    /// **不校验 `buf` 是否放得下 `width * height`**，理由有三条：
    ///
    /// 1. [`aui_core::PixelTarget::size`] 的契约是"目标尺寸"，把它报成缓冲区放得下的尺寸
    ///    等于让调用方按一个它没申请的几何排版 —— 那比越界更难查；
    /// 2. 越界写入已经由 `fill_span` 的 `get_mut` 逐像素挡住（静默少画），不需要第二层；
    /// 3. 缓冲短了是**调用方的错**，不是要在这里猜一个"应该多大"。
    ///
    /// 所以 `size()` 报的永远是**你给的** `(width, height)`，画到哪里停由 `get_mut` 决定。
    pub fn new(buf: &'a mut [u32], width: u16, height: u16, stride: usize) -> MemoryTarget<'a> {
        let stride = if stride < width as usize { width as usize } else { stride };
        MemoryTarget { buf, width, height, stride }
    }

    /// 读一个像素；越界返回 `None`（不 panic）。
    pub fn pixel(&self, x: u16, y: u16) -> Option<u32> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let row = (y as usize).checked_mul(self.stride)?;
        let idx = row.checked_add(x as usize)?;
        self.buf.get(idx).copied()
    }
}

impl PixelTarget for MemoryTarget<'_> {
    fn size(&self) -> (Px, Px) {
        (Px(self.width), Px(self.height))
    }

    fn read_pixel(&self, x: u16, y: u16) -> Option<u32> {
        self.pixel(x, y).map(|p| 0xFF00_0000 | (p & 0x00FF_FFFF))
    }

    fn writable_span(&self, y: u16, x0: u16, x1: u16) -> Option<(u16, u16)> {
        if y >= self.height {
            return None;
        }
        let row = usize::from(y).checked_mul(self.stride)?;
        let available = self.buf.len().saturating_sub(row);
        let end = usize::from(x1.min(self.width)).min(available) as u16;
        (x0 < end).then_some((x0, end))
    }

    /// 填一条扫描线 `[x0, x1)`。
    ///
    /// **裁剪语义**（本 crate 的全部"越界"都走这一条路）：
    /// - `y >= height` ⇒ 整条丢掉；
    /// - `x0`/`x1` 夹到 `[0, width]`，夹完 `x0 >= x1` ⇒ 整条丢掉。
    ///
    /// 写入一律 `get_mut`：即使 `stride` 把行尾顶出缓冲区，也只是提前结束这一行，
    /// **不会**写到下一行去，也不会 panic。**声明的 `height` 同样约束写入**——
    /// 缓冲区里有余量不代表那一行归你（它可能是另一块 surface 的地盘）。
    fn fill_span(&mut self, y: u16, x0: u16, x1: u16, rgba: u32) {
        if y >= self.height {
            return;
        }
        let w = self.width;
        let x0 = if x0 > w { w } else { x0 };
        let x1 = if x1 > w { w } else { x1 };
        if x0 >= x1 {
            return;
        }
        let row = match (y as usize).checked_mul(self.stride) {
            Some(r) => r,
            None => return,
        };
        let mut x = x0 as usize;
        while x < x1 as usize {
            let idx = match row.checked_add(x) {
                Some(i) => i,
                None => return,
            };
            match self.buf.get_mut(idx) {
                Some(p) => *p = rgba,
                None => return,
            }
            x += 1;
        }
    }

    /// 把 `argb`（高 8 位 alpha，低 24 位 RGB）混合到已有像素上，语义与 `fill_span` 的裁剪一致。
    fn blend_span(&mut self, y: u16, x0: u16, x1: u16, argb: u32) {
        let a = argb >> 24;
        if a == 0 {
            return;
        }
        if a == 255 {
            return self.fill_span(y, x0, x1, argb);
        }
        if y >= self.height {
            return;
        }
        let w = self.width;
        let x0 = if x0 > w { w } else { x0 };
        let x1 = if x1 > w { w } else { x1 };
        if x0 >= x1 {
            return;
        }
        let row = match (y as usize).checked_mul(self.stride) {
            Some(r) => r,
            None => return,
        };
        let sr = (argb >> 16) & 0xFF;
        let sg = (argb >> 8) & 0xFF;
        let sb = argb & 0xFF;
        let mut x = x0 as usize;
        while x < x1 as usize {
            let idx = match row.checked_add(x) {
                Some(i) => i,
                None => return,
            };
            let Some(p) = self.buf.get_mut(idx) else {
                return;
            };
            let d = *p;
            let dr = (d >> 16) & 0xFF;
            let dg = (d >> 8) & 0xFF;
            let db = d & 0xFF;
            let r = (dr * (255 - a) + sr * a + 127) / 255;
            let g = (dg * (255 - a) + sg * a + 127) / 255;
            let b = (db * (255 - a) + sb * a + 127) / 255;
            *p = 0xFF00_0000 | (r << 16) | (g << 8) | b;
            x += 1;
        }
    }

    /// **ADR-465**：把源图一行写到目标的 `y` 行。
    ///
    /// ## 裁剪语义
    ///
    /// 与 `fill_span` **同一条纪律**：
    /// - `y >= height` ⇒ 整条丢掉；
    /// - `x0`/`x1` 夹到 `[0, width]`；
    /// - 源图那一行越界 ⇒ 跳过那一像素（不 panic）。
    ///
    /// 源行 `src_y` 的第 0 列对齐目标 `x0`。
    fn blit_span(&mut self, y: u16, x0: u16, x1: u16, src: &Image<'_>, src_y: u16) {
        let Some(row) = src.row(src_y) else { return };
        let Some((start, end)) = self.writable_span(y, x0, x1) else { return };
        // writable_span 已验证行乘法和缓冲余量。
        let dst = usize::from(y) * self.stride + usize::from(start);
        let n = usize::from(end - start).min(row.len());
        self.buf[dst..dst + n].copy_from_slice(&row[..n]);
    }
}

/// [`execute`] 的计数结果。**不是**错误码：越界被裁剪、`Blit` 被跳过，都只在这里体现。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct ExecStats {
    /// 真正走了一遍的 `FillRect` 条数（裁剪掉的也算"走了一遍"）。
    pub rects: u32,
    /// 被跳过的 `Blit` 条数（本片不实现，见模块头注释）。
    pub blits_skipped: u32,
    /// **ADR-583：真正写入的像素数**（交集面积之和）。
    pub pixels: u64,
}

// ---------------------------------------------------------------------------
// **ADR-607：第三棵树 —— 渲染对象（Render Object）**（AUI §7.3）
//
// 文档 554 行：
//
// > 渲染对象(Render Object) | `aui-render` | **仅在布局/样式脏时重算**
//
// ## 它与第二棵树的分工
//
// | 树 | 存什么 | 供谁用 |
// |---|---|---|
// | 第二棵（`WidgetNode`）| 节点 + `dirty` | 布局 |
// | **第三棵（`RenderObject`）** | **真正要发给绘制器的命令** | **绘制** |
//
// **第二棵说「这个节点在哪、变了没」，第三棵说「该画什么」。**
//
// ## **关键词是「仅」**
//
// **它不是「每帧重建渲染对象」，而是「只在脏的时候重算那一个」。**
//
// | 做法 | 每帧开销 |
// |---|---|
// | 每帧重建全部 | O(n) |
// | **只重算脏的** | **O(脏节点数)** |
//
// ## 本片只做最小一步
//
// **一个持久的渲染对象数组 + 一个「按脏标记重算」的函数。**
// **不做布局、不做样式解析** —— 那些已在别处。

// ---------------------------------------------------------------------------
// **ADR-608：一次帧 —— 把三棵树串起来**（AUI §7.3）
//
// ## ADR-607 留下的话
//
// > 三棵树都建了，但没有一个「帧驱动」把它们连起来。
//
// ## 本片做什么
//
// **一个函数，按顺序走三步：**
//
// | 步 | 调什么 | 产出 |
// |---|---|---|
// | 1 | `diff(old, new, diffs)` | 逐位差异 |
// | 2 | `update_widget_tree(widgets, new, diffs, rects)` | 只更新变化节点 |
// | 3 | `rebuild_objects(objects, widgets, rects, rgba)` | 只重算脏的 |
//
// **为什么要它：三个函数各自对——调用方很容易漏一步。**
//
// ## 一个必须裁决的边界
//
// **`diffs` 缓冲必须由调用方传入** —— `no_std` 下不能在这里开一个堆数组。
//
// **而且它必须被清空** —— 否则上一帧的旧值会混进来。

/// **ADR-608**：一次帧的三步读数**。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameStats {
    /// 第一步：被比较的节点数。
    pub compared: usize,
    /// 第二步：组件树被更新的节点数。
    pub widgets_updated: usize,
    /// 第三步：被重算的渲染对象数。
    pub objects_rebuilt: usize,
    /// **本帧是否有任何变化**（全 `Same` 时为 `false`）。
    ///
    /// **为什么要它**：一个完全没变的帧不应该让合成器做任何事。
    pub dirty: bool,
}

/// **ADR-608**：走一次帧 —— `diff` → `update_widget_tree` → `rebuild_objects`。
///
/// ## 三个参数必须一起传
///
/// | 参数 | 为什么 |
/// |---|---|
/// | `diffs` | **第一步的产出，第二步的输入** |
/// | `rects` | 布局结果（**本函数不算布局**）|
/// | `rgba` | 颜色（**本函数不知道主题**）|
///
/// ## 返回值里有一个「真假」
///
/// **`dirty == false` 时，调用方应该直接跳过提交。**
/// 那是 G11 第三条（空闲时每秒写入 ≈ 0）的前提。
pub fn frame(
    old_view: aui_core::ViewTree,
    new_view: aui_core::ViewTree,
    widgets: &mut [aui_core::WidgetNode],
    objects: &mut [RenderObject],
    diffs: &mut [aui_core::Diff],
    rects: &[Rect],
    rgba: &[u32],
) -> FrameStats {
    let mut st = FrameStats::default();

    // **第一步：差异比对**
    let n = aui_core::diff(old_view, new_view, diffs);
    st.compared = n;

    // **第二步：只更新变化节点**
    let wu = aui_core::update_widget_tree(widgets, new_view, &diffs[..n], rects);
    st.widgets_updated = wu.updated;

    // **第三步：只重算脏的**
    let rs = rebuild_objects(objects, widgets, rects, rgba);
    st.objects_rebuilt = rs.rebuilt;

    // **有任何一步动了 ⇒ 这一帧有变化**
    st.dirty = wu.updated > 0 || rs.rebuilt > 0;
    st
}

// ---------------------------------------------------------------------------
// **ADR-612：让 `frame()` 也能提交**（分两步的第一步）
//
// ## ADR-611 留下的两条路
//
// | 路径 | 三棵树 | 提交 |
// |---|---|---|
// | `render_frame`（calc）| ❌ 自己算 | ✅ |
// | `frame`（本包）| ✅ | ❌ |
//
// ## **本片只做第一步**
//
// **新增一个 `frame_with_target`，而不改 `frame` 的签名。**
//
// **为什么不直接给 `frame` 加参数**：
//
// | 做法 | 风险 |
// |---|---|
// | 改 `frame` 的签名 | **它的 6 个测试都要改** |
// | **新增 `frame_with_target`** | ✅ **零破坏** |
//
// **这是 ADR-611 方法论的直接延续。**
//
// ## 一个必须裁决的边界
//
// **只重绘「真的被重算的那几个对象」的矩形。**
//
// **而不是全部命令 —— 否则三棵树白建。**
///
/// ## 为什么要单独一个函数而不是给 `frame` 加 `Option`
///
/// **`frame` 的调用方不一定有 `PixelTarget`（比如只想知道有没有变化）。**
/// **而一个 `Option<&mut T>` 会让签名变得难读，且强迫所有调用方多写一个 `None`。**
pub fn frame_with_target<T: PixelTarget>(
    old_view: aui_core::ViewTree,
    new_view: aui_core::ViewTree,
    widgets: &mut [aui_core::WidgetNode],
    objects: &mut [RenderObject],
    diffs: &mut [aui_core::Diff],
    rects: &[Rect],
    rgba: &[u32],
    cmds: &[DrawCmd],
    target: &mut T,
) -> FrameStats {
    // **先走三棵树**
    let st = frame(old_view, new_view, widgets, objects, diffs, rects, rgba);
    // **无变化 ⇒ 不提交**
    if !st.dirty {
        return st;
    }
    // **只重绘「真的被重算」的那几个对象的矩形**
    let mut clips = [Rect::default(); 32];
    let mut k = 0usize;
    let mut i = 0usize;
    while i < objects.len() && k < 32 {
        if objects[i].rebuilt {
            clips[k] = objects[i].rect;
            k += 1;
        }
        i += 1;
    }
    // **一个都没重算 ⇒ 不提交**
    if k == 0 {
        return st;
    }
    let _ = execute_regions(target, cmds, &clips[..k]);
    st
}

/// **ADR-607**：一个渲染对象**（第三棵树）**。
///
/// **它是「发给绘制器的最终形式」** —— 比 `WidgetNode` 少了 `dirty`、
/// 多了「真的要画的颜色与矩形」。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct RenderObject {
    /// 要画的矩形。
    pub rect: Rect,
    /// 颜色（预乘 Rgba8888 的原始 `u32`）。
    pub rgba: u32,
    /// **这个对象本次是否真的被重算了**。
    ///
    /// **为什么要留它**：调用方需要知道「哪几个重算了」才能只重绘那几个。
    pub rebuilt: bool,
}

/// **ADR-607**：一次渲染对象重算的读数。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RebuildStats {
    /// 考虑过的节点数。
    pub considered: usize,
    /// **真正重算了的对象数**。
    pub rebuilt: usize,
    /// 因不脏而跳过的对象数。
    pub skipped: usize,
}

impl RebuildStats {
    /// **重算比例**（百分比）。
    ///
    /// **`considered == 0` 时返 0** —— 没考虑过就不能说「重算了多少」。
    pub const fn rebuilt_pct(&self) -> u32 {
        if self.considered == 0 {
            return 0;
        }
        ((self.rebuilt as u64 * 100) / self.considered as u64) as u32
    }
}

/// **ADR-607**：按组件树的 `dirty` 标记**只重算脏的渲染对象**（AUI §7.3 第三棵）。
///
/// ## 它做什么
///
/// **逐个看组件节点的 `dirty`：**
///
/// | `dirty` | 对渲染对象的动作 |
/// |---|---|
/// | `false` | **不动**（`rebuilt = false`）|
/// | `true` | **重算**（矩形与颜色从参数取）|
///
/// ## **为什么要传 `rgba`**
///
/// **第二棵树只存 `payload`（内容标识），不存颜色。**
///
/// **颜色来自主题（`Theme`），而主题可能在两次布局之间变。**
/// 所以它必须由调用方传入 —— **本函数不知道主题**。
///
/// ## 一个边界
///
/// **两个数组长度不一致时，只处理共同的那一段** ——
/// **不猜测多出来的那一半是什么。**
pub fn rebuild_objects(
    objects: &mut [RenderObject],
    widgets: &[WidgetNode],
    rects: &[Rect],
    rgba: &[u32],
) -> RebuildStats {
    let mut s = RebuildStats::default();
    let n = if objects.len() < widgets.len() { objects.len() } else { widgets.len() };
    let mut i = 0usize;
    while i < n {
        s.considered += 1;
        if !widgets[i].dirty {
            // **不脏 ⇒ 不动**
            objects[i].rebuilt = false;
            s.skipped += 1;
            i += 1;
            continue;
        }
        // **脏 ⇒ 重算**
        let r = rects.get(i).copied().unwrap_or(widgets[i].rect);
        let c = rgba.get(i).copied().unwrap_or(0);
        objects[i] = RenderObject { rect: r, rgba: c, rebuilt: true };
        s.rebuilt += 1;
        i += 1;
    }
    s
}

/// 把一串绘制命令按**顺序**跑一遍（后画的盖住先画的）。
///
/// `FillRect` 逐行调 [`aui_core::PixelTarget::fill_span`]；`Blit` 只计数并跳过。
/// 顺序语义就是 `cmds` 的切片顺序 —— 没有 z 序、没有重排。
pub fn execute<T: PixelTarget>(target: &mut T, cmds: &[DrawCmd]) -> ExecStats {
    let mut stats = ExecStats::default();
    for cmd in cmds {
        match *cmd {
            DrawCmd::FillRect { rect, rgba } => {
                let x0 = rect.origin.x;
                // Px::add 是饱和的：右/下边越界在 u16 上就已经夹住，不会回绕成 0 宽。
                let x1 = x0.add(rect.w);
                let y_end = rect.origin.y.add(rect.h);
                let mut y = rect.origin.y.0;
                let mut rows = 0u64;
                while y < y_end.0 {
                    target.fill_span(y, x0.0, x1.0, rgba);
                    rows += 1;
                    y += 1;
                }
                // **ADR-648：累加 `pixels` —— 它之前恒为 0。**
                // 实测（ADR-639）：`execute` 只累加 `rects` 与 `blits_skipped`，
                // 而 `pixels` 永远是 `default()` 的 0。
                // **它与 `execute_clipped` / `execute_regions` 的同名字段口径必须一致**。
                stats.pixels = stats.pixels.saturating_add(rows.saturating_mul((x1.0 - x0.0) as u64));
                stats.rects = stats.rects.saturating_add(1);
            }
            DrawCmd::RoundRect { rect, radius, rgba } => {
                let written = aui_core::fill_round_rect(target, rect, radius, rgba);
                stats.pixels = stats.pixels.saturating_add(written);
                stats.rects = stats.rects.saturating_add(1);
            }
            DrawCmd::Blit { .. } => {
                // 本片不实现：Blit 需要"源图从哪来"（句柄/像素所有权），留给下一片。
                stats.blits_skipped = stats.blits_skipped.saturating_add(1);
            }
        }
    }
    stats
}
// ---------------------------------------------------------------------------
// **ADR-582：裁剪执行 —— 只刷重绘区**（AUI §7.5）
//
// ## ADR-581 留下的问题
//
// **`repaints_from_diffs` 算出了哪些矩形要重绘，但 `execute` 不接受它。**
//
// ## 三个边界，每个都是一个 bug 源
//
// | 情形 | 处理 |
// |---|---|
// | 矩形完全在裁剪外 | **一个像素都不写** |
// | 矩形部分在裁剪内 | **只写交集那一块** |
// | 矩形完全在裁剪内 | 照常写 |
//
// **第二条是本函数存在的理由**：若只做「全在内 / 全在外」两分，
// 那一个距离边界只差 1px 的矩形会被整个丢掉 —— **那是一条没刷的边**。

/// **ADR-582**：在一个裁剪矩形内执行绘制命令**（只写交集）**。
///
/// ## 它与 `execute` 的关系
///
/// **`execute` = `execute_clipped` 传入一个无穷大的裁剪框。**
/// 两个函数共享同一份逻辑，**不会漂开**。
///
/// ## 为什么裁剪框是 `Rect` 而不是四个数
///
/// **四个数会让调用方自己算 `x+w`**，而那正是 `Px::add` 饱和语义
/// 要保护的地方。用 `Rect` 就能复用同一套边界处理。
pub fn execute_clipped<T: PixelTarget>(
    target: &mut T,
    cmds: &[DrawCmd],
    clip: aui_core::Rect,
) -> ExecStats {
    let mut stats = ExecStats::default();
    // 裁剪框的边界（**已饱和**，不会回绕）
    let cx0 = clip.origin.x.0;
    let cx1 = clip.origin.x.add(clip.w).0;
    let cy0 = clip.origin.y.0;
    let cy1 = clip.origin.y.add(clip.h).0;
    // **ADR-583：裁剪框先与目标尺寸取交。**
    //
    // 实测：不取交时，一个 (6,6) 4x4 的区域在 8x8 目标上
    // 会报「写了 16 像素」，而实际只能写 4 个。
    let (tw, th) = target.size();
    let cx1 = if cx1 < tw.0 { cx1 } else { tw.0 };
    let cy1 = if cy1 < th.0 { cy1 } else { th.0 };
    // **空裁剪 ⇒ 一个像素都不写**
    if cx0 >= cx1 || cy0 >= cy1 {
        return stats;
    }
    for cmd in cmds {
        match *cmd {
            DrawCmd::FillRect { rect, rgba } => {
                let rx0 = rect.origin.x.0;
                let rx1 = rect.origin.x.add(rect.w).0;
                let ry0 = rect.origin.y.0;
                let ry1 = rect.origin.y.add(rect.h).0;
                // **交集**
                let x0 = if rx0 > cx0 { rx0 } else { cx0 };
                let x1 = if rx1 < cx1 { rx1 } else { cx1 };
                let y0 = if ry0 > cy0 { ry0 } else { cy0 };
                let y1 = if ry1 < cy1 { ry1 } else { cy1 };
                // **交集为空 ⇒ 不写**（但仍算「走了一遍」）
                if x0 < x1 && y0 < y1 {
                    let mut y = y0;
                    while y < y1 {
                        target.fill_span(y, x0, x1, rgba);
                        y += 1;
                    }
                    // **ADR-583：累加真正写入的像素**
                    stats.pixels = stats
                        .pixels
                        .saturating_add((x1 - x0) as u64 * (y1 - y0) as u64);
                }
                stats.rects = stats.rects.saturating_add(1);
            }
            DrawCmd::RoundRect { rect, radius, rgba } => {
                // 和 FillRect 分支一样先求交集，但交集只管上下边界——左右边的收缩量
                // 要按"相对未裁剪矩形顶边的行号"算，裁剪不能改变圆角的几何形状，
                // 只能改变哪些像素最终可见。
                let rx0 = rect.origin.x.0;
                let rx1 = rect.origin.x.add(rect.w).0;
                let ry0 = rect.origin.y.0;
                let ry1 = rect.origin.y.add(rect.h).0;
                let y0 = if ry0 > cy0 { ry0 } else { cy0 };
                let y1 = if ry1 < cy1 { ry1 } else { cy1 };
                if y0 < y1 {
                    let mut y = y0;
                    while y < y1 {
                        let row = y - ry0;
                        let inset = aui_core::corner_inset(rect, radius, Px(row)).0;
                        let half_w = rect.w.0 / 2;
                        let inset = inset.min(half_w);
                        let ix0 = rx0.saturating_add(inset);
                        let ix1 = rx1.saturating_sub(inset);
                        let x0 = if ix0 > cx0 { ix0 } else { cx0 };
                        let x1 = if ix1 < cx1 { ix1 } else { cx1 };
                        if x0 < x1 {
                            target.fill_span(y, x0, x1, rgba);
                            stats.pixels = stats.pixels.saturating_add((x1 - x0) as u64);
                        }
                        y += 1;
                    }
                }
                stats.rects = stats.rects.saturating_add(1);
            }
            DrawCmd::Blit { .. } => {
                stats.blits_skipped = stats.blits_skipped.saturating_add(1);
            }
        }
    }
    stats
}

// ---------------------------------------------------------------------------
// **ADR-583：逐区域重绘 —— 把四段串成一步**（AUI §7.5）
//
// ## ADR-579–582 留下的问题
//
// **四段都能单测，但没有一个函数把它们连起来。**
//
// ```text
// View 树 → diff_keyed → repaints_from_diffs → execute_clipped
// ```
//
// ## **为什么只能串后两段**【实测】
//
// **实测的依赖方向：**
//
// ```toml
// # crates/aui-widgets/Cargo.toml
// [dependencies]
// aui-core = { path = "../aui-core" }
//
// # **ADR-464**：仅测试用
// [dev-dependencies]
// aui-render = { path = "../aui-render" }
// ```
//
// **`aui-render` 对 `aui-widgets` 只是 dev-dependency —— 产品方向是 `aui-widgets → aui-core`。**
//
// **所以 `render_frame`（要调 `diff_keyed` + `repaints_from_diffs`）不能放在 render 里，
// 而放在 widgets 里会需要把 dev-dependency 升为正式依赖 —— 那是改依赖方向，需要授权。**
//
// **本片只串后两段：从「要重绘的矩形」到「真实写像素」。**

/// **ADR-583**：一次逐区域重绘的结果**（供调用方看「省了多少」）**。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RegionStats {
    /// 走了几个区域。
    pub regions: usize,
    /// **真正写入的像素数**（交集面积）。
    pub written: u64,
    /// **裁掉的像素数**（原矩形面积 - 交集面积）。
    pub clipped: u64,
}

/// **ADR-583**：对每个重绘区域跑一遍裁剪执行，并统计**真实写入量**。
///
/// ## 它与 `execute_clipped` 的区别
///
/// | 函数 | 输入 | 输出 |
/// |---|---|---|
/// | `execute_clipped` | 一个裁剪框 | `ExecStats`（命令条数）|
/// | **`execute_regions`** | **一组裁剪框** | **`RegionStats`（真实像素数）|
///
/// ## 为什么要统计真实像素数
///
/// **`ExecStats.rects` 数的是命令条数，不是像素。**
/// 而「重绘面积变小了吗」问的是**像素**。
///
/// ## 为什么裁剪框要先与目标尺寸取交
///
/// **目标（屏幕）可能比裁剪框小。** 若不取交，
/// 统计会把屏幕外的像素也算进去 —— **那会高估写入量**。
pub fn execute_regions<T: PixelTarget>(
    target: &mut T,
    cmds: &[DrawCmd],
    clips: &[aui_core::Rect],
) -> RegionStats {
    let mut st = RegionStats::default();
    for c in clips {
        st.regions += 1;
        // **原矩形面积**
        let full = (c.w.0 as u64) * (c.h.0 as u64);
        // **交集面积**：用目标的宽高再夹一次

        // **真实执行，它自己报写入了多少像素**
        let ex = execute_clipped(target, cmds, *c);
        st.written = st.written.saturating_add(ex.pixels);
        st.clipped = st.clipped.saturating_add(full.saturating_sub(ex.pixels));
    }
    st
}

/// **ADR-469**：文本样式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextStyle {
    /// 墨色（**预乘** RGBA8888）。
    pub fg: u32,
    /// 背景色。`None` = 不填背景（透明字）。
    pub bg: Option<u32>,
    /// 度量。
    pub metrics: aui_text::Metrics,
}

impl TextStyle {
    /// 只有墨色，无背景。
    pub const fn fg(fg: u32) -> TextStyle {
        TextStyle { fg, bg: None, metrics: aui_text::Metrics::DEFAULT }
    }

    /// 带背景。
    pub const fn with_bg(fg: u32, bg: u32) -> TextStyle {
        TextStyle { fg, bg: Some(bg), metrics: aui_text::Metrics::DEFAULT }
    }
}

/// `draw_text` 的计数结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct DrawTextStats {
    /// 画了多少个字符的字形。
    pub glyphs: u32,
    /// 没有字形而被跳过的字符数（CJK/不可显示）。
    pub missing: u32,
    /// 真正写进去的扫描线条数。
    pub spans: u32,
}

/// **ADR-469**：把一串文本画到 `target` 上。
///
/// ## 为什么直接写 `fill_span` 而不走 `Image`
///
/// 字形是 `[u16; 32]` 位掩码，`Image` 要的是 `&[u32]` 像素。
/// 而且**字形颜色不在字形里** —— 同一份字形要能画成任何颜色。
///
/// 字形本质上是「一个遮罩」，不是「一张图」。走 `Image` 会强迫
/// 一张颜色固定的临时图，那反而是多一层（而且要一块堆缓冲）。
///
/// ## 逐行而不是逐像素
///
/// 同一行里连续的同色像素合成一段 `fill_span`，
/// 而不是每个像素调一次。
pub fn draw_text<T: PixelTarget>(
    target: &mut T,
    text: &str,
    at: aui_core::Point,
    style: TextStyle,
) -> DrawTextStats {
    let m = style.metrics;
    let mut stats = DrawTextStats::default();
    let mut pen_x = at.x;
    let mut pen_y = at.y;

    for ch in text.chars() {
        if ch == '\n' {
            pen_x = at.x;
            pen_y = pen_y.add(m.line_h);
            continue;
        }
        let cells = aui_text::cells_of(ch) as u16;
        let rows = match aui_text::glyph_rows(ch) {
            Some(r) => r,
            None => {
                // 无字形（表外字符）：只推进笔位
                stats.missing += 1;
                pen_x = pen_x.add(Px(m.advance.0 * cells));
                continue;
            }
        };
        stats.glyphs += 1;

        // **ADR-470**：16 行 4-bit 灰度字形，垂直居中（`top_off`）
        let gw = rows.width() as u16;
        let h = rows.height().min(m.glyph_h) as u16;
        let gy0 = pen_y.0.saturating_add(m.top_off as u16);
        let gy_end = gy0.saturating_add(h);
        let mut gy = gy0;
        let mut row_idx = 0usize;
        while gy < gy_end {
            draw_alpha_row(target, gy, pen_x.0, &rows, row_idx, gw, style, &mut stats);
            gy += 1;
            row_idx += 1;
        }

        // 宽字符的字形本身就是 16px，不再乘 cells
        pen_x = pen_x.add(Px(m.advance.0 * cells));
    }
    stats
}

/// 画一行 4-bit 灰度字形。
///
/// ## 与 `blend_over` 同一个混合式
///
/// `a` 是 0..=15 的覆盖率；展开到 0..=255 后按预乘 src-over 混合：
///
/// ```text
/// out = src + dst * (255 - a) / 255
/// ```
///
/// **字形颜色已预乘**（`TextStyle::fg` 的契约），所以只需再乘一次覆盖率。
fn draw_alpha_row<T: PixelTarget>(
    target: &mut T,
    y: u16,
    x0: u16,
    rows: &aui_text::GlyphRows,
    row: usize,
    gw: u16,
    style: TextStyle,
    stats: &mut DrawTextStats,
) {
    // 先把这一行的颜色算出来，再把连续同色的合成一段
    let mut i = 0u16;
    let mut run_start: Option<u16> = None;
    let mut run_color = 0u32;
    while i <= gw {
        let color = if i < gw {
            let a4 = rows.alpha(row, i as u8) as u32;
            if a4 == 0 {
                style.bg
            } else if a4 >= 15 {
                Some(style.fg)
            } else {
                // **中间值**：按覆盖率混合到当前背景上
                let a = (a4 * 255 / 15) as u32;
                let bg = style.bg.unwrap_or(0);
                Some(mix_premul(style.fg, bg, a))
            }
        } else {
            None
        };
        match (run_start, color) {
            (Some(_), Some(c)) if c == run_color => {}
            (Some(s), other) => {
                target.fill_span(y, x0 + s, x0 + i, run_color);
                stats.spans += 1;
                run_start = other.map(|c| {
                    run_color = c;
                    i
                });
            }
            (None, Some(c)) => {
                run_start = Some(i);
                run_color = c;
            }
            (None, None) => {}
        }
        i += 1;
    }
    if let Some(s) = run_start {
        target.fill_span(y, x0 + s, x0 + gw, run_color);
        stats.spans += 1;
    }
}

/// 按覆盖率 `a`（0..=255）把**预乘** `src` 混到**预乘** `dst` 上。
///
/// 与 [`blend_over`] 同一个公式，但覆盖率是额外乘的一层。
pub fn mix_premul(src: u32, dst: u32, a: u32) -> u32 {
    if a == 0 {
        return dst;
    }
    if a >= 255 {
        return src;
    }
    let inv = 255 - a;
    let ch = |shift: u32| -> u32 {
        let s = ((src >> shift) & 0xff) * a / 255;
        let d = ((dst >> shift) & 0xff) * inv / 255;
        (s + d).min(255)
    };
    (ch(24) << 24) | (ch(16) << 16) | (ch(8) << 8) | ch(0)
}

/// **ADR-465**：图像表 —— 把 `DrawCmd::Blit` 的 `image: u32` 索引映到真实位图。
///
/// ## 为什么需要一张表而不是命令里带像素
///
/// `DrawCmd` 是 `Copy` 的。带像素就变成持有堆内存，不能 `Copy`；
/// 而且同一张图可能被多个控件用，每次都拷贝像素是浪费。
///
/// ## 索引越界静默跳过
///
/// 与 `MemoryTarget` 的边界行为同一条纪律：**画错不应该把整帧打崩**。
#[derive(Clone, Copy)]
pub struct ImageTable<'a> {
    images: &'a [Image<'a>],
}

impl<'a> ImageTable<'a> {
    /// 从一个切片建表。
    pub const fn new(images: &'a [Image<'a>]) -> ImageTable<'a> {
        ImageTable { images }
    }

    /// 按索引取图；越界返回 `None`。
    pub fn get(&self, idx: u32) -> Option<&'a Image<'a>> {
        self.images.get(idx as usize)
    }

    /// 图像个数。
    pub fn len(&self) -> usize {
        self.images.len()
    }
}

/// **ADR-465**：跑一串命令，**带图像表**（所以 `Blit` 会真正执行）。
///
/// ## 与 [`execute`] 的关系
///
/// `execute()` **保持原样**：`Blit` 仍只计数并跳过。它是「只有矩形」的路，
/// 引入图像表会让所有现有调用方都要改。
///
/// 本函数是另一条路，两者**行为对 `FillRect` 完全一致**。
pub fn execute_with_images<T: PixelTarget>(
    target: &mut T,
    cmds: &[DrawCmd],
    images: &ImageTable<'_>,
) -> ExecStats {
    let mut stats = ExecStats::default();
    for cmd in cmds {
        match *cmd {
            DrawCmd::FillRect { rect, rgba } => {
                stats.rects += 1;
                let x0 = rect.origin.x;
                let x1 = x0.add(rect.w);
                let y_end = rect.origin.y.add(rect.h);
                let mut y = rect.origin.y.0;
                while y < y_end.0 {
                    target.fill_span(y, x0.0, x1.0, rgba);
                    y += 1;
                }
            }
            DrawCmd::RoundRect { rect, radius, rgba } => {
                stats.rects += 1;
                let _written = aui_core::fill_round_rect(target, rect, radius, rgba);
            }
            DrawCmd::Blit { dst, image } => {
                let src = match images.get(image) {
                    Some(s) => s,
                    None => {
                        stats.blits_skipped += 1;
                        continue;
                    }
                };
                stats.rects += 1;
                let x0 = dst.origin.x;
                let x1 = x0.add(dst.w);
                let y_end = dst.origin.y.add(dst.h);
                let mut y = dst.origin.y.0;
                while y < y_end.0 {
                    // 源行：与 dst 对齐（只做 1:1，不缩放）
                    let sy = y.saturating_sub(dst.origin.y.0);
                    target.blit_span(y, x0.0, x1.0, src, sy);
                    y += 1;
                }
            }
        }
    }
    stats
}


#[cfg(test)]
mod tests {
    use super::*;
    use aui_core::{Point, Rect};

    const SENTINEL: u32 = 0xdead_beef;

    fn rect(x: u16, y: u16, w: u16, h: u16) -> Rect {
        Rect { origin: Point { x: Px(x), y: Px(y) }, w: Px(w), h: Px(h) }
    }

    /// 判据 1：不透明覆盖 ⇒ 结果**精确等于** src（与 dst 是什么无关）。
    ///
    /// 负样本：把 `blend_over` 里的 `inv = 255 - src.a` 改成 `inv = src.a`
    /// （或干脆 `inv = 255`）⇒ dst 混进来，本测试变红。
    #[test]
    fn opaque_src_replaces_dst_exactly() {
        let src = Rgba8888::new(0x12, 0x34, 0x56, 0xff).premultiply();
        for dst in [
            Rgba8888::TRANSPARENT,
            Rgba8888::new(0xaa, 0xbb, 0xcc, 0xff),
            Rgba8888::new(0x01, 0x02, 0x03, 0x7f).premultiply(),
        ] {
            assert_eq!(blend_over(dst, src), src, "不透明 src 必须原样盖上去");
        }
    }

    /// 判据 2：50% 红盖不透明蓝，结果可手算。
    ///
    /// 算式（全部整数，`mul_255(v,k) = (v*k+127)/255`）：
    ///
    /// ```text
    /// src = premultiply(255,0,0,128):
    ///   r = (255*128+127)/255 = 32767/255 = 128
    ///   g = (0*128+127)/255   = 127/255   = 0
    ///   b = 0, a = 128
    /// dst = (0,0,255,255)
    /// inv = 255-128 = 127
    ///   r = 128 + (0*127+127)/255   = 128 + 0   = 128
    ///   g = 0   + 0                 = 0
    ///   b = 0   + (255*127+127)/255 = 32512/255 = 127
    ///   a = 128 + (255*127+127)/255 = 128 + 127 = 255
    /// ```
    ///
    /// 负样本：把 `mul_255` 的 `/255` 改成 `/256` ⇒ b 变 126、a 变 254，本测试变红。
    #[test]
    fn half_red_over_blue_is_hand_computable() {
        let src = Rgba8888::new(255, 0, 0, 128).premultiply();
        assert_eq!(src, Rgba8888::new(128, 0, 0, 128), "预乘本身要对");
        let dst = Rgba8888::new(0, 0, 255, 255);
        assert_eq!(blend_over(dst, src), Rgba8888::new(128, 0, 127, 255));
    }

    /// 判据 3：`fill_span` 越界不 panic、不写坏相邻行。
    ///
    /// 四个分支，各配一个负样本（四条都已实测变红，见交付报告）：
    /// - 去掉 `x1` 夹取 ⇒ (a) 越界写到下一行；
    /// - 去掉 `y >= height` 提前返回 ⇒ (d) 写到"缓冲里有、几何外"的那一行；
    /// - 去掉 `new` 里 `stride` 抬到 `>= width` ⇒ (c) 第 1 行盖掉第 0 行；
    /// - 把 `get_mut` 换成直接索引 ⇒ `short_buffer_is_dropped_per_pixel` 当场 panic。
    #[test]
    fn fill_span_clips_instead_of_panicking() {
        // (a) 4x2、stride == width：x1 超过宽度，只许画到行尾。
        let mut buf = [0u32; 8];
        {
            let mut t = MemoryTarget::new(&mut buf, 4, 2, 4);
            t.fill_span(0, 2, 9, 0x1111_1111);
            t.fill_span(5, 0, 4, 0x2222_2222); // y >= height：整条丢
        }
        assert_eq!(buf, [0, 0, 0x1111_1111, 0x1111_1111, 0, 0, 0, 0]);

        // (b) width 2、stride 4：行尾有 2 个像素的空隙，越界写入不许踩到下一行。
        let mut buf2 = [0u32; 8];
        {
            let mut t = MemoryTarget::new(&mut buf2, 2, 2, 4);
            t.fill_span(1, 0, 9, 0x3333_3333);
        }
        assert_eq!(buf2, [0, 0, 0, 0, 0x3333_3333, 0x3333_3333, 0, 0],
                   "只写本行前两个像素，空隙与第 0 行都不许动");

        // (d) 声明 4x1、缓冲却有 2 行的余量：第 1 行**在切片里**，但**在声明几何外**。
        //     它可能是别人（另一块 surface、帧缓冲的另一段）的地盘，绝不许写。
        //     这条也是 `y >= height` 早退的负样本：去掉早退，`get_mut` 会照写不误。
        let mut buf4 = [0u32; 8];
        {
            let mut t = MemoryTarget::new(&mut buf4, 4, 1, 4);
            t.fill_span(1, 0, 4, 0x6666_6666);
        }
        assert_eq!(buf4, [0u32; 8], "声明 4x1 就只能画 1 行，缓冲余量不是许可");

        // (c) stride(2) < width(4)：必须被抬到 4，否则第 1 行从下标 2 起写，
        //     把第 0 行的后两个像素盖掉 —— 那种串色在真机上表现为"改一行、上面一行跟着变"。
        let mut buf3 = [0u32; 8];
        {
            let mut t = MemoryTarget::new(&mut buf3, 4, 2, 2);
            t.fill_span(1, 0, 4, 0x4444_4444);
        }
        assert_eq!(buf3, [0, 0, 0, 0, 0x4444_4444, 0x4444_4444, 0x4444_4444, 0x4444_4444],
                   "第 1 行必须从下标 4 起，不许盖第 0 行");
    }

    /// 判据 3b：缓冲区短于 `width * height` 时，`get_mut` 是最后一道边界 ——
    /// 只画放得下的那部分，不 panic、不越界写、也**不**改 `size()`。
    ///
    /// 负样本：把 `fill_span` 里的 `self.buf.get_mut(idx)` 换成 `self.buf[idx]`
    /// ⇒ 第 2 行写到 idx 8（缓冲只有 8 个）当场 panic，本测试变红（已实测）。
    #[test]
    fn short_buffer_is_dropped_per_pixel() {
        // 声称 4x100，实际只有 2 行：size() 必须照实报 4x100（不替调用方改几何）。
        let mut buf = [0u32; 8];
        {
            let mut t = MemoryTarget::new(&mut buf, 4, 100, 4);
            assert_eq!(t.size(), (Px(4), Px(100)), "size() 报调用方给的几何");
            assert_eq!(t.pixel(0, 1), Some(0));
            assert_eq!(t.pixel(0, 2), None, "越界的 y 返回 None，不是猜一个值");
            // 画满声称的 100 行：只有前两行落地，其余被 get_mut 挡掉。
            let stats = execute(&mut t, &[DrawCmd::FillRect { rect: rect(0, 0, 4, 100), rgba: 0x5555_5555 }]);
            assert_eq!(stats.rects, 1);
        }
        assert_eq!(buf, [0x5555_5555; 8], "恰好填满真实的两行，一个像素都没越界");
    }

    /// 判据 4：一条 `FillRect` ⇒ 区域里全是该色，区域外一个像素都没动。
    ///
    /// 负样本：把 `x1` 从 `x0.add(w)` 改成 `x0.add(w).add(Px(1))`（右边界多算一列）
    /// ⇒ 右侧一列被染色，本测试变红。
    #[test]
    fn one_fill_rect_paints_exactly_its_rect() {
        const RED: u32 = 0xff00_00ff; // 预乘的不透明红 (255,0,0,255)
        let mut buf = [SENTINEL; 8 * 4];
        {
            let mut t = MemoryTarget::new(&mut buf, 8, 4, 8);
            let stats = execute(&mut t, &[DrawCmd::FillRect { rect: rect(2, 1, 3, 2), rgba: RED }]);
            assert_eq!(stats.rects, 1);
            assert_eq!(stats.blits_skipped, 0);
        }
        for y in 0..4u16 {
            for x in 0..8u16 {
                let got = buf[(y as usize) * 8 + x as usize];
                let inside = (2..5).contains(&x) && (1..3).contains(&y);
                let want = if inside { RED } else { SENTINEL };
                assert_eq!(got, want, "像素 ({x},{y}) 不对");
            }
        }
    }

    /// 判据 5：两条重叠 `FillRect` ⇒ 后一条盖住前一条（顺序语义，不重排）。
    ///
    /// 负样本：把 `execute` 改成倒序遍历（`cmds.iter().rev()`）⇒ (3,3) 变回 A，本测试变红。
    #[test]
    fn later_fill_rect_covers_earlier_one() {
        const A: u32 = 0x1122_33ff;
        const B: u32 = 0x4455_66ff;
        let mut buf = [SENTINEL; 8 * 8];
        {
            let mut t = MemoryTarget::new(&mut buf, 8, 8, 8);
            execute(&mut t, &[
                DrawCmd::FillRect { rect: rect(0, 0, 4, 4), rgba: A },
                DrawCmd::FillRect { rect: rect(2, 2, 4, 4), rgba: B },
            ]);
        }
        let at = |x: usize, y: usize| buf[y * 8 + x];
        assert_eq!(at(0, 0), A, "只被 A 盖住的地方还是 A");
        assert_eq!(at(3, 3), B, "重叠处必须是后画的 B");
        assert_eq!(at(5, 5), B, "只被 B 盖住的地方是 B");
        assert_eq!(at(0, 7), SENTINEL, "两个矩形都没到的地方不动");
    }

    /// 判据 6：`Blit` 不改任何像素，并返回"跳过数 1"。
    ///
    /// 负样本：把 `DrawCmd::Blit` 臂改成 `stats.rects += 1`（假装处理了）
    /// ⇒ `blits_skipped` 是 0，本测试变红。
    #[test]
    fn blit_is_skipped_and_counted() {
        let mut buf = [SENTINEL; 4 * 4];
        {
            let mut t = MemoryTarget::new(&mut buf, 4, 4, 4);
            let stats = execute(&mut t, &[DrawCmd::Blit { dst: rect(0, 0, 4, 4), image: 7 }]);
            assert_eq!(stats.blits_skipped, 1, "跳过数必须是 1");
            assert_eq!(stats.rects, 0, "Blit 不是 FillRect，不许记成画过");
        }
        assert_eq!(buf, [SENTINEL; 16], "Blit 一个像素都不许动");
    }

    /// 判据 7：矩形整体在目标外（起点越界）⇒ 不 panic、不写任何像素。
    ///
    /// 负样本：去掉 `fill_span` 里的 `if y >= self.height` 之后仍靠 `get_mut` 兜住，
    /// 所以这条测的是 `execute` 的越界路径不 panic、不乱写。
    #[test]
    fn fill_rect_fully_outside_writes_nothing() {
        let mut buf = [SENTINEL; 4 * 4];
        {
            let mut t = MemoryTarget::new(&mut buf, 4, 4, 4);
            let stats = execute(&mut t, &[
                DrawCmd::FillRect { rect: rect(10, 10, 4, 4), rgba: 0xffff_ffff },
                DrawCmd::FillRect { rect: rect(0, 99, 4, 4), rgba: 0xffff_ffff },
            ]);
            assert_eq!(stats.rects, 2, "越界的矩形也算走过一遍");
        }
        assert_eq!(buf, [SENTINEL; 16]);
    }

    // ================= ADR-465：位图路径 =================

    /// **B1（承重）**：`Blit` 把源图像素真正写到目标。
    #[test]
    fn b1_blit_copies_source_pixels() {
        // 源：2x2，四个不同颜色
        let src_px = [0x11_00_00_FFu32, 0x22_00_00_FF,
                      0x33_00_00_FF, 0x44_00_00_FF];
        let src = Image { width: 2, height: 2, stride: 2, pixels: &src_px };
        let imgs = [src];
        let table = ImageTable::new(&imgs);

        let mut buf = [0u32; 4];
        let mut t = MemoryTarget::new(&mut buf, 2, 2, 2);
        let cmds = [DrawCmd::Blit { dst: rect(0, 0, 2, 2), image: 0 }];
        let stats = execute_with_images(&mut t, &cmds, &table);

        assert_eq!(stats.rects, 1, "B1：一条 Blit");
        assert_eq!(stats.blits_skipped, 0, "B1：不能被跳过");
        assert_eq!(t.pixel(0, 0).unwrap(), 0x11_00_00_FF);
        assert_eq!(t.pixel(1, 0).unwrap(), 0x22_00_00_FF);
        assert_eq!(t.pixel(0, 1).unwrap(), 0x33_00_00_FF);
        assert_eq!(t.pixel(1, 1).unwrap(), 0x44_00_00_FF);
    }

    /// **B2**：`dst` 比源图小时裁剪，不越界。
    #[test]
    fn b2_blit_clips_to_dst_size() {
        // 源 3x1，但 dst 只有 2 列
        let src_px = [0xA1u32, 0xA2, 0xA3];
        let src = Image { width: 3, height: 1, stride: 3, pixels: &src_px };
        let imgs = [src];
        let table = ImageTable::new(&imgs);

        let mut buf = [0u32; 4];
        let mut t = MemoryTarget::new(&mut buf, 2, 2, 2);
        let cmds = [DrawCmd::Blit { dst: rect(0, 0, 2, 1), image: 0 }];
        execute_with_images(&mut t, &cmds, &table);

        assert_eq!(t.pixel(0, 0).unwrap(), 0xA1);
        assert_eq!(t.pixel(1, 0).unwrap(), 0xA2);
        // 第二行不该被写
        assert_eq!(t.pixel(0, 1).unwrap(), 0, "B2：不越界");
    }

    /// **B2b**：源图比 dst 小时，缺的部分保持原样。
    #[test]
    fn b2b_blit_leaves_uncovered_pixels_alone() {
        let src_px = [0xB1u32];
        let src = Image { width: 1, height: 1, stride: 1, pixels: &src_px };
        let imgs = [src];
        let table = ImageTable::new(&imgs);

        let mut buf = [0x77u32; 4];
        let mut t = MemoryTarget::new(&mut buf, 2, 2, 2);
        let cmds = [DrawCmd::Blit { dst: rect(0, 0, 2, 2), image: 0 }];
        execute_with_images(&mut t, &cmds, &table);

        assert_eq!(t.pixel(0, 0).unwrap(), 0xB1, "源内部要写");
        assert_eq!(t.pixel(1, 0).unwrap(), 0x77, "源外保持原样");
        assert_eq!(t.pixel(0, 1).unwrap(), 0x77);
    }

    /// **B3**：索引越界静默跳过，不 panic。
    #[test]
    fn b3_unknown_image_index_is_skipped() {
        let imgs: [Image; 0] = [];
        let table = ImageTable::new(&imgs);
        let mut buf = [0u32; 4];
        let mut t = MemoryTarget::new(&mut buf, 2, 2, 2);
        let cmds = [DrawCmd::Blit { dst: rect(0, 0, 2, 2), image: 99 }];
        let stats = execute_with_images(&mut t, &cmds, &table);

        assert_eq!(stats.blits_skipped, 1, "B3：计进 skip");
        assert_eq!(stats.rects, 0, "B3：不算真正执行");
        assert_eq!(buf, [0u32; 4], "B3：一个像素都不能动");
    }

    /// **B3b**：表里有多张图时，**索引必须真的选中对应那张**。
    ///
    /// 为什么需要这一条：`b3_unknown_image_index_is_skipped` 用空表，
    /// 把「取 `image` 索引」改成「取 0号」**它照样绿** —— 因为 `get(0)` 也是 `None`。
    /// 本条填上那个空格。
    #[test]
    fn b3b_image_index_selects_the_right_image() {
        let a_px = [0xA0u32];
        let b_px = [0xB0u32];
        let a = Image { width: 1, height: 1, stride: 1, pixels: &a_px };
        let b = Image { width: 1, height: 1, stride: 1, pixels: &b_px };
        let imgs = [a, b];
        let table = ImageTable::new(&imgs);

        let mut buf = [0u32; 2];
        let mut t = MemoryTarget::new(&mut buf, 2, 1, 2);
        let cmds = [
            DrawCmd::Blit { dst: rect(0, 0, 1, 1), image: 0 },
            DrawCmd::Blit { dst: rect(1, 0, 1, 1), image: 1 },
        ];
        execute_with_images(&mut t, &cmds, &table);

        assert_eq!(t.pixel(0, 0).unwrap(), 0xA0, "B3b：索引 0 取第一张");
        assert_eq!(t.pixel(1, 0).unwrap(), 0xB0, "B3b：**索引 1 必须取第二张**");
    }
    /// **B4**：`execute()` 行为逐字不变 —— `Blit` 仍计数并跳过。
    #[test]
    fn b4_execute_still_skips_blit() {
        let mut buf = [0u32; 4];
        let mut t = MemoryTarget::new(&mut buf, 2, 2, 2);
        let cmds = [DrawCmd::Blit { dst: rect(0, 0, 2, 2), image: 0 }];
        let stats = execute(&mut t, &cmds);

        assert_eq!(stats.blits_skipped, 1, "B4：execute() 仍跳过 Blit");
        assert_eq!(stats.rects, 0);
        assert_eq!(buf, [0u32; 4]);
    }

    /// **B4b**：两条路对 `FillRect` 行为完全一致。
    #[test]
    fn b4b_fillrect_same_on_both_paths() {
        let cmds = [DrawCmd::FillRect { rect: rect(0, 0, 2, 1), rgba: 0xAB_CD_EF_FF }];

        let mut b1 = [0u32; 2];
        let mut t1 = MemoryTarget::new(&mut b1, 2, 1, 2);
        execute(&mut t1, &cmds);

        let mut b2 = [0u32; 2];
        let mut t2 = MemoryTarget::new(&mut b2, 2, 1, 2);
        let imgs: [Image; 0] = [];
        let table = ImageTable::new(&imgs);
        execute_with_images(&mut t2, &cmds, &table);

        assert_eq!(b1, b2, "B4b：FillRect 在两条路上必须一致");
    }

    /// 图像表本身：越界返 `None`。
    #[test]
    fn image_table_get_out_of_range() {
        let px = [1u32];
        let img = Image { width: 1, height: 1, stride: 1, pixels: &px };
        let imgs = [img];
        let table = ImageTable::new(&imgs);
        assert!(table.get(0).is_some());
        assert!(table.get(1).is_none());
        assert_eq!(table.len(), 1);
    }


    // ================= ADR-469：字形 → 像素 =================

    /// **G1（承重）**：'!' 的墨位真的写进目标。
    #[test]
    fn g1_exclamation_writes_ink() {
        let mut buf = [0u32; 8 * 32];
        let mut t = MemoryTarget::new(&mut buf, 8, 32, 8);
        let st = TextStyle::fg(0xFF_00_00_FF);
        let stats = draw_text(&mut t, "!", aui_core::Point { x: Px(0), y: Px(0) }, st);

        assert_eq!(stats.glyphs, 1, "G1：一个字形");
        assert_eq!(stats.missing, 0);
        assert!(stats.spans > 0, "G1：必须真的写了扫描线");
        let ink = buf.iter().filter(|&&p| p == 0xFF_00_00_FF).count();
        assert!(ink > 0, "G1：**目标上必须出现墨色像素**");
    }

    /// **G2：空格不写任何墨位**（无 `bg` 时）。
    #[test]
    fn g2_space_writes_nothing_without_bg() {
        let mut buf = [0u32; 8 * 32];
        let mut t = MemoryTarget::new(&mut buf, 8, 32, 8);
        let stats = draw_text(&mut t, " ", aui_core::Point { x: Px(0), y: Px(0) }, TextStyle::fg(0xFF_FF_FF_FF));

        assert_eq!(stats.glyphs, 1);
        assert_eq!(stats.spans, 0, "G2：空格不能写任何东西");
        assert!(buf.iter().all(|&p| p == 0), "G2：缓冲区必须全零");
    }

    /// **G3：`bg` 存在时空格也被填**。
    #[test]
    fn g3_space_fills_bg_when_present() {
        let mut buf = [0u32; 8 * 32];
        let mut t = MemoryTarget::new(&mut buf, 8, 32, 8);
        let st = TextStyle::with_bg(0xFF_00_00_FF, 0x11_22_33_FF);
        let stats = draw_text(&mut t, " ", aui_core::Point { x: Px(0), y: Px(0) }, st);

        assert!(stats.spans > 0, "G3：有 bg 时必须填");
        let bg = buf.iter().filter(|&&p| p == 0x11_22_33_FF).count();
        assert!(bg > 0, "G3：背景色必须出现");
    }

    /// **G4（承重）**：第二个字符的墨位往右平移一个字宽。
    #[test]
    fn g4_second_char_is_offset_by_advance() {
        // 画两个 '!'，看它们的墨位是否相隔 8px
        let mut buf1 = [0u32; 8 * 32];
        let mut t1 = MemoryTarget::new(&mut buf1, 8, 32, 8);
        draw_text(&mut t1, "!", aui_core::Point { x: Px(0), y: Px(0) }, TextStyle::fg(0xFF_FF_FF_FF));

        let mut buf2 = [0u32; 16 * 32];
        let mut t2 = MemoryTarget::new(&mut buf2, 16, 32, 16);
        let st = TextStyle::fg(0xFF_FF_FF_FF);
        draw_text(&mut t2, "!!", aui_core::Point { x: Px(0), y: Px(0) }, st);

        // 第一个字符的墨位应与单字时相同（x < 8）
        let mut first_ink = false;
        let mut second_ink = false;
        for y in 0..32usize {
            for x in 0..16usize {
                if buf2[y * 16 + x] == 0xFF_FF_FF_FF {
                    if x < 8 {
                        first_ink = true;
                    } else {
                        second_ink = true;
                    }
                }
            }
        }
        assert!(first_ink, "G4：第一个字在 x<8");
        assert!(second_ink, "**G4：第二个字必须平移到 x>=8**");
    }

    #[test]
    fn g4b_newline_resets_pen_x() {
        let mut buf = [0u32; 8 * 64];
        let mut t = MemoryTarget::new(&mut buf, 8, 64, 8);
        let st = TextStyle::fg(0xFF_FF_FF_FF);
        let stats = draw_text(&mut t, "!\n!", aui_core::Point { x: Px(0), y: Px(0) }, st);
        assert_eq!(stats.glyphs, 2, "两个字形");
        // 第二行的墨位应在 y >= 19
        let mut second_row_ink = false;
        for y in 19..64usize {
            for x in 0..8usize {
                if buf[y * 8 + x] == 0xFF_FF_FF_FF {
                    second_row_ink = true;
                }
            }
        }
        assert!(second_row_ink, "G4b：\n 后第二行必须有墨");
    }

    /// **G5**：越界不 panic、不写坏邻像素。
    #[test]
    fn g5_out_of_bounds_does_not_panic() {
        let mut buf = [0u32; 4];
        let mut t = MemoryTarget::new(&mut buf, 2, 2, 2);
        // 在 (超出右下角) 画字
        let stats = draw_text(&mut t, "!", aui_core::Point { x: Px(100), y: Px(100) }, TextStyle::fg(0xFF_FF_FF_FF));
        assert_eq!(stats.glyphs, 1);
        assert_eq!(buf, [0u32; 4], "G5：界外不能写到缓冲区");
    }

    #[test]
    fn g5b_partial_overlap_writes_only_visible() {
        let mut buf = [0u32; 8 * 4];
        let mut t = MemoryTarget::new(&mut buf, 8, 4, 8);
        // y = 30 已超出 height=4
        let stats = draw_text(&mut t, "!", aui_core::Point { x: Px(0), y: Px(30) }, TextStyle::fg(0xFF_FF_FF_FF));
        assert_eq!(stats.glyphs, 1);
        assert!(buf.iter().all(|&p| p == 0), "G5b：完全在界外时不写");
    }

    /// **ADR-470**：中文现在**有字形**，且真的被画出来。
    #[test]
    fn cjk_glyph_is_drawn() {
        let mut buf = [0u32; 32 * 32];
        let mut t = MemoryTarget::new(&mut buf, 32, 32, 32);
        let stats = draw_text(&mut t, "中", aui_core::Point { x: Px(0), y: Px(0) }, TextStyle::fg(0xFF_FF_FF_FF));
        assert_eq!(stats.glyphs, 1, "**中文必须有字形**");
        assert_eq!(stats.missing, 0, "不能再算 missing");
        assert!(stats.spans > 0, "必须真的写了扫描线");
        let ink = buf.iter().filter(|&&p| p != 0).count();
        assert!(ink > 0, "目标上必须出现像素");
    }

    #[test]
    fn unknown_glyph_advances_pen() {
        // 表外字符（私用区）仍只推进笔位
        let mut buf = [0u32; 32 * 32];
        let mut t = MemoryTarget::new(&mut buf, 32, 32, 32);
        let stats = draw_text(&mut t, "", aui_core::Point { x: Px(0), y: Px(0) }, TextStyle::fg(0xFF_FF_FF_FF));
        assert_eq!(stats.glyphs, 0, "私用区无字形");
        assert_eq!(stats.missing, 1);
        assert_eq!(stats.spans, 0);
    }


    /// **H2b（承重）**：中文字形**真的占 16 像素宽**（不只是「有像素」）。
    ///
    /// 为什么需要这一条：`cjk_glyph_is_drawn` 只验「有没有像素」。
    /// 把宽字符当 8px 画（只画前一半）**它照样绿** —— 本条填上那个空格。
    #[test]
    fn h2b_wide_glyph_uses_16_px() {
        // 把中文字画在一个足够宽的目标上
        let mut buf = [0u32; 32 * 32];
        let mut t = MemoryTarget::new(&mut buf, 32, 32, 32);
        draw_text(&mut t, "中", aui_core::Point { x: Px(0), y: Px(0) }, TextStyle::fg(0xFF_FF_FF_FF));

        // 找最右侧的墨像素 x 坐标
        let mut max_x = 0i32;
        for y in 0..32usize {
            for x in 0..32usize {
                if buf[y * 32 + x] != 0 && (x as i32) > max_x {
                    max_x = x as i32;
                }
            }
        }
        assert!(max_x >= 8, "**H2b：中文墨迹必须超过 8px（否则被当窄字符裁剪）**，实际 max_x={}", max_x);
    }
    /// **H3（承重）**：4-bit 中间值真的混合。
    #[test]
    fn h3_antialiasing_mixes_midtones() {
        // 黑字画在白底上：抗锯齿会产生**中间灰**
        let mut buf = [0xFF_FF_FF_FFu32; 16 * 32];
        let mut t = MemoryTarget::new(&mut buf, 16, 32, 16);
        let st = TextStyle::with_bg(0x00_00_00_FF, 0xFF_FF_FF_FF);
        draw_text(&mut t, "中", aui_core::Point { x: Px(0), y: Px(0) }, st);

        let mut mid = 0;
        for &p in buf.iter() {
            let r = (p >> 24) & 0xff;
            if r > 10 && r < 245 {
                mid += 1;
            }
        }
        assert!(mid > 0, "**H3：抗锯齿必须产生中间灰**，实际={}", mid);
    }

    #[test]
    fn empty_text_draws_nothing() {
        let mut buf = [0u32; 8 * 32];
        let mut t = MemoryTarget::new(&mut buf, 8, 32, 8);
        let stats = draw_text(&mut t, "", aui_core::Point { x: Px(0), y: Px(0) }, TextStyle::fg(0xFF_FF_FF_FF));
        assert_eq!(stats, DrawTextStats::default());
    }


    // ---- **ADR-582：裁剪执行** ----

    /// 造一块 8x8 的靶，全部初始为 0，返回 (buf, 写入区)。
    fn blank() -> [u32; 64] {
        [0u32; 64]
    }

    /// **完全在裁剪外的矩形：一个像素都不写**。
    #[test]
    fn rect_outside_clip_writes_nothing() {
        let mut buf = blank();
        {
            let mut t = MemoryTarget::new(&mut buf, 8, 8, 8);
            let cmds = [DrawCmd::FillRect {
                rect: Rect { origin: aui_core::Point { x: Px(0), y: Px(0) }, w: Px(4), h: Px(4) },
                rgba: 0xFF00_00FF,
            }];
            // 裁剪框在右下角
            let clip = Rect { origin: aui_core::Point { x: Px(6), y: Px(6) }, w: Px(2), h: Px(2) };
            let s = execute_clipped(&mut t, &cmds, clip);
            assert_eq!(s.rects, 1, "仍算走了一遍");
        }
        assert!(buf.iter().all(|&p| p == 0), "裁剪外不能写任何像素");
    }

    /// **完全在裁剪内的矩形：照常写**。
    #[test]
    fn rect_inside_clip_writes_all() {
        let mut buf = blank();
        {
            let mut t = MemoryTarget::new(&mut buf, 8, 8, 8);
            let cmds = [DrawCmd::FillRect {
                rect: Rect { origin: aui_core::Point { x: Px(1), y: Px(1) }, w: Px(2), h: Px(2) },
                rgba: 0xFF00_00FF,
            }];
            let clip = Rect { origin: aui_core::Point { x: Px(0), y: Px(0) }, w: Px(8), h: Px(8) };
            execute_clipped(&mut t, &cmds, clip);
        }
        // (1,1) (2,1) (1,2) (2,2) 四个像素
        assert_eq!(buf[1 * 8 + 1], 0xFF00_00FF);
        assert_eq!(buf[1 * 8 + 2], 0xFF00_00FF);
        assert_eq!(buf[2 * 8 + 1], 0xFF00_00FF);
        assert_eq!(buf[2 * 8 + 2], 0xFF00_00FF);
        assert_eq!(buf[0], 0, "别处不能写");
    }

    /// **部分相交：只写交集**（本片存在的理由）。
    #[test]
    fn partial_overlap_writes_intersection_only() {
        let mut buf = blank();
        {
            let mut t = MemoryTarget::new(&mut buf, 8, 8, 8);
            // 矩形 (0,0) 4x4，裁剪 (2,2) 2x2 → 交集 (2,2) 2x2
            let cmds = [DrawCmd::FillRect {
                rect: Rect { origin: aui_core::Point { x: Px(0), y: Px(0) }, w: Px(4), h: Px(4) },
                rgba: 0xFFFF_FFFF,
            }];
            let clip = Rect { origin: aui_core::Point { x: Px(2), y: Px(2) }, w: Px(2), h: Px(2) };
            execute_clipped(&mut t, &cmds, clip);
        }
        // 交集内的 4 个像素
        assert_eq!(buf[2 * 8 + 2], 0xFFFF_FFFF);
        assert_eq!(buf[2 * 8 + 3], 0xFFFF_FFFF);
        assert_eq!(buf[3 * 8 + 2], 0xFFFF_FFFF);
        assert_eq!(buf[3 * 8 + 3], 0xFFFF_FFFF);
        // 交集外（但在原矩形内）不能写
        assert_eq!(buf[0], 0, "(0,0) 在裁剪外");
        assert_eq!(buf[1 * 8 + 1], 0, "(1,1) 在裁剪外");
    }

    /// **空裁剪 ⇒ 一个像素都不写**。
    #[test]
    fn empty_clip_writes_nothing() {
        let mut buf = blank();
        {
            let mut t = MemoryTarget::new(&mut buf, 8, 8, 8);
            let cmds = [DrawCmd::FillRect {
                rect: Rect { origin: aui_core::Point { x: Px(0), y: Px(0) }, w: Px(8), h: Px(8) },
                rgba: 0xFFFF_FFFF,
            }];
            let clip = Rect { origin: aui_core::Point { x: Px(0), y: Px(0) }, w: Px(0), h: Px(0) };
            execute_clipped(&mut t, &cmds, clip);
        }
        assert!(buf.iter().all(|&p| p == 0), "空裁剪不能写");
    }

    /// **写出的像素数 = 交集面积**（量化验证）。
    #[test]
    fn written_pixels_equal_intersection_area() {
        let mut buf = blank();
        {
            let mut t = MemoryTarget::new(&mut buf, 8, 8, 8);
            // 矩形 (0,0) 6x6，裁剪 (3,3) 5x5 → 交集 (3,3) 到 (5,5) = 3x3 = 9
            let cmds = [DrawCmd::FillRect {
                rect: Rect { origin: aui_core::Point { x: Px(0), y: Px(0) }, w: Px(6), h: Px(6) },
                rgba: 0x0000_00FF,
            }];
            let clip = Rect { origin: aui_core::Point { x: Px(3), y: Px(3) }, w: Px(5), h: Px(5) };
            execute_clipped(&mut t, &cmds, clip);
        }
        let written = buf.iter().filter(|&&p| p != 0).count();
        assert_eq!(written, 9, "交集 3x3 = 9 个像素");
    }

    /// **不带裁剪的 `execute` 与带全屏裁剪的 `execute_clipped` 等价**。
    #[test]
    fn full_clip_matches_plain_execute() {
        let cmds = [
            DrawCmd::FillRect {
                rect: Rect { origin: aui_core::Point { x: Px(1), y: Px(1) }, w: Px(3), h: Px(3) },
                rgba: 0x1234_5678,
            },
            DrawCmd::FillRect {
                rect: Rect { origin: aui_core::Point { x: Px(2), y: Px(2) }, w: Px(2), h: Px(2) },
                rgba: 0x8765_4321,
            },
        ];
        let mut a = blank();
        let mut b = blank();
        {
            let mut t = MemoryTarget::new(&mut a, 8, 8, 8);
            execute(&mut t, &cmds);
        }
        {
            let mut t = MemoryTarget::new(&mut b, 8, 8, 8);
            let clip = Rect { origin: aui_core::Point { x: Px(0), y: Px(0) }, w: Px(8), h: Px(8) };
            execute_clipped(&mut t, &cmds, clip);
        }
        assert_eq!(a, b, "全屏裁剪必须与不裁剪完全一致");
    }


    // ---- **ADR-583：逐区域重绘** ----

    fn r8(x: u16, y: u16, w: u16, h: u16) -> Rect {
        Rect { origin: aui_core::Point { x: Px(x), y: Px(y) }, w: Px(w), h: Px(h) }
    }

    /// **两个区域都写，统计等于两块面积之和**。
    #[test]
    fn two_regions_both_written() {
        let mut buf = blank();
        let st;
        {
            let mut t = MemoryTarget::new(&mut buf, 8, 8, 8);
            let cmds = [DrawCmd::FillRect {
                rect: r8(0, 0, 8, 8),
                rgba: 0x00FF_00FF,
            }];
            let clips = [r8(0, 0, 2, 2), r8(4, 4, 2, 2)];
            st = execute_regions(&mut t, &cmds, &clips);
        }
        assert_eq!(st.regions, 2);
        assert_eq!(st.written, 8, "2x2 + 2x2 = 8");
        assert_eq!(st.clipped, 0, "没有被裁掉的");
    }

    /// **区域被目标尺寸夹住 ⇒ clipped 记到**。
    #[test]
    fn region_beyond_target_is_clipped() {
        let mut buf = blank();
        let st;
        {
            let mut t = MemoryTarget::new(&mut buf, 8, 8, 8);
            let cmds = [DrawCmd::FillRect {
                rect: r8(0, 0, 16, 16),
                rgba: 0x00FF_00FF,
            }];
            // 区域 (6,6) 4x4，但目标只有 8x8 → 只有 2x2 能写
            let clips = [r8(6, 6, 4, 4)];
            st = execute_regions(&mut t, &cmds, &clips);
        }
        assert_eq!(st.written, 4, "只有 2x2 能写");
        assert_eq!(st.clipped, 12, "16 - 4 = 12 被裁掉");
    }

    /// **空区域列表 ⇒ 全零**。
    #[test]
    fn no_regions_writes_nothing() {
        let mut buf = blank();
        let st;
        {
            let mut t = MemoryTarget::new(&mut buf, 8, 8, 8);
            let cmds = [DrawCmd::FillRect { rect: r8(0, 0, 8, 8), rgba: 0xFFFF_FFFF }];
            st = execute_regions(&mut t, &cmds, &[]);
        }
        assert_eq!(st.regions, 0);
        assert_eq!(st.written, 0);
        assert!(buf.iter().all(|&p| p == 0));
    }

    /// **`ExecStats.pixels` 在 `execute_clipped` 里也准**。
    #[test]
    fn exec_stats_pixels_are_exact() {
        let mut buf = blank();
        let s;
        {
            let mut t = MemoryTarget::new(&mut buf, 8, 8, 8);
            let cmds = [DrawCmd::FillRect { rect: r8(0, 0, 6, 6), rgba: 0x0000_00FF }];
            s = execute_clipped(&mut t, &cmds, r8(3, 3, 5, 5));
        }
        assert_eq!(s.pixels, 9, "交集 3x3 = 9");
        let written = buf.iter().filter(|&&p| p != 0).count();
        assert_eq!(written, 9, "报的数必须与实际写的一致");
    }

    /// **逐区域重绘 vs 全屏重绘：写入量必须小**（本片的核心主张）。
    #[test]
    fn region_repaint_writes_less_than_full() {
        let cmds = [DrawCmd::FillRect { rect: r8(0, 0, 8, 8), rgba: 0x0000_00FF }];
        // 全屏：64 像素
        let mut full_buf = blank();
        let full;
        {
            let mut t = MemoryTarget::new(&mut full_buf, 8, 8, 8);
            full = execute_regions(&mut t, &cmds, &[r8(0, 0, 8, 8)]);
        }
        // 两个 2x2 区域：8 像素
        let mut part_buf = blank();
        let part;
        {
            let mut t = MemoryTarget::new(&mut part_buf, 8, 8, 8);
            part = execute_regions(&mut t, &cmds, &[r8(0, 0, 2, 2), r8(4, 4, 2, 2)]);
        }
        assert_eq!(full.written, 64);
        assert_eq!(part.written, 8);
        assert!(part.written < full.written / 4, "逐区域必须显著更少");
    }


    // ---- **ADR-607：渲染对象树（第三棵）** ----

    fn wnode(dirty: bool) -> aui_core::WidgetNode {
        aui_core::WidgetNode {
            kind: aui_core::NodeKind::Rect,
            payload: 1,
            rect: aui_core::Rect::default(),
            dirty,
            key: 0,
        }
    }

    /// **不脏的对象不重算**。
    #[test]
    fn object_not_dirty_is_skipped() {
        let mut objs = [RenderObject::default()];
        let ws = [wnode(false)];
        let s = rebuild_objects(&mut objs, &ws, &[], &[]);
        assert_eq!(s.rebuilt, 0, "不脏不应重算");
        assert_eq!(s.skipped, 1);
        assert!(!objs[0].rebuilt);
    }

    /// **脏的对象重算**。
    #[test]
    fn object_dirty_is_rebuilt() {
        let mut objs = [RenderObject::default()];
        let ws = [wnode(true)];
        let r = [aui_core::Rect { origin: aui_core::Point { x: Px(1), y: Px(2) }, w: Px(3), h: Px(4) }];
        let c = [0x00FF0000u32];
        let s = rebuild_objects(&mut objs, &ws, &r, &c);
        assert_eq!(s.rebuilt, 1);
        assert!(objs[0].rebuilt);
        assert_eq!(objs[0].rect.w.0, 3);
        assert_eq!(objs[0].rgba, 0x00FF0000);
    }

    /// **只有脏的那个被重算，其余不动**。
    #[test]
    fn only_dirty_one_is_rebuilt() {
        let mut objs = [RenderObject::default(), RenderObject::default(), RenderObject::default()];
        let ws = [wnode(false), wnode(true), wnode(false)];
        let s = rebuild_objects(&mut objs, &ws, &[], &[]);
        assert_eq!(s.considered, 3);
        assert_eq!(s.rebuilt, 1, "只有一个脏");
        assert_eq!(s.skipped, 2);
        assert!(!objs[0].rebuilt);
        assert!(objs[1].rebuilt);
        assert!(!objs[2].rebuilt);
    }

    /// **两数组长度不一致时只处理共同段**。
    #[test]
    fn mismatched_lengths_process_common_prefix() {
        let mut objs = [RenderObject::default(); 2];
        let ws = [wnode(true); 4];
        let s = rebuild_objects(&mut objs, &ws, &[], &[]);
        assert_eq!(s.considered, 2, "只能处理共同的 2 个");
    }

    /// **上一次重算过的对象，这次不脏就不再重算**。
    #[test]
    fn rebuilt_flag_clears_on_next_pass() {
        let mut objs = [RenderObject::default()];
        let ws1 = [wnode(true)];
        rebuild_objects(&mut objs, &ws1, &[], &[]);
        assert!(objs[0].rebuilt);
        let ws2 = [wnode(false)];
        rebuild_objects(&mut objs, &ws2, &[], &[]);
        assert!(!objs[0].rebuilt, "不脏时应清掉上一次的重算标记");
    }

    /// **`rebuilt_pct` 正确，且 considered=0 时为 0**。
    #[test]
    fn rebuilt_pct() {
        let s = RebuildStats { considered: 4, rebuilt: 1, skipped: 3 };
        assert_eq!(s.rebuilt_pct(), 25);
        let z = RebuildStats::default();
        assert_eq!(z.rebuilt_pct(), 0, "没考虑过就是 0");
    }

    /// **一个真实场景：多数节点不变时开销很小**。
    #[test]
    fn real_scene_rebuilds_few() {
        let mut objs = [RenderObject::default(); 10];
        let mut ws = [wnode(false); 10];
        ws[3].dirty = true;
        let s = rebuild_objects(&mut objs, &ws, &[], &[]);
        assert_eq!(s.considered, 10);
        assert_eq!(s.rebuilt, 1);
        assert_eq!(s.rebuilt_pct(), 10);
        assert!(objs[3].rebuilt);
    }


    // ---- **ADR-608：一次帧（三棵树串联）** ----

    fn vnode(kind: aui_core::NodeKind, payload: u64) -> aui_core::ViewNode {
        aui_core::ViewNode { kind, payload, first_child: 0, child_count: 0, key: 0 }
    }

    fn rct(x: u16, w: u16) -> Rect {
        Rect { origin: aui_core::Point { x: Px(x), y: Px(0) }, w: Px(w), h: Px(10) }
    }

    /// **完全没变 ⇒ `dirty == false`**。
    #[test]
    fn frame_no_change_is_not_dirty() {
        let a = [vnode(aui_core::NodeKind::Text, 1)];
        let b = [vnode(aui_core::NodeKind::Text, 1)];
        let mut widgets = [aui_core::WidgetNode::default()];
        let mut objects = [RenderObject::default()];
        let mut diffs = [aui_core::Diff::Same];
        let st = frame(
            aui_core::ViewTree::new(&a), aui_core::ViewTree::new(&b),
            &mut widgets, &mut objects, &mut diffs, &[], &[],
        );
        assert_eq!(st.compared, 1);
        assert_eq!(st.widgets_updated, 0, "没变不应更新");
        assert_eq!(st.objects_rebuilt, 0, "没变不应重算");
        assert!(!st.dirty, "没变不应脏");
    }

    /// **一个节点变 ⇒ 三步都有读数，且 `dirty == true`**。
    #[test]
    fn frame_one_change_is_dirty() {
        let a = [vnode(aui_core::NodeKind::Text, 1)];
        let b = [vnode(aui_core::NodeKind::Text, 2)];
        let mut widgets = [aui_core::WidgetNode::default()];
        let mut objects = [RenderObject::default()];
        let mut diffs = [aui_core::Diff::Same];
        let r = [rct(5, 20)];
        let c = [0x00_00FF00u32];
        let st = frame(
            aui_core::ViewTree::new(&a), aui_core::ViewTree::new(&b),
            &mut widgets, &mut objects, &mut diffs, &r, &c,
        );
        assert_eq!(st.compared, 1);
        assert_eq!(st.widgets_updated, 1, "变了应更新");
        assert_eq!(st.objects_rebuilt, 1, "变了应重算");
        assert!(st.dirty);
        // **三步都真的生效了**
        assert_eq!(widgets[0].payload, 2);
        assert_eq!(objects[0].rect.w.0, 20);
        assert_eq!(objects[0].rgba, 0x00_00FF00);
    }

    /// **只有一个变时，只有一个对象被重算**。
    #[test]
    fn frame_only_changed_object_rebuilt() {
        let a = [
            vnode(aui_core::NodeKind::Text, 1),
            vnode(aui_core::NodeKind::Rect, 2),
            vnode(aui_core::NodeKind::Icon, 3),
        ];
        let mut b = a;
        b[1].payload = 99;
        let mut widgets = [aui_core::WidgetNode::default(); 3];
        let mut objects = [RenderObject::default(); 3];
        let mut diffs = [aui_core::Diff::Same; 3];
        let st = frame(
            aui_core::ViewTree::new(&a), aui_core::ViewTree::new(&b),
            &mut widgets, &mut objects, &mut diffs, &[], &[],
        );
        assert_eq!(st.compared, 3);
        assert_eq!(st.widgets_updated, 1, "只有一个变");
        assert_eq!(st.objects_rebuilt, 1, "只有一个重算");
    }

    /// **类型变了 ⇒ 整个重建**。
    #[test]
    fn frame_type_change_rebuilds() {
        let a = [vnode(aui_core::NodeKind::Text, 1)];
        let b = [vnode(aui_core::NodeKind::Image, 1)];
        let mut widgets = [aui_core::WidgetNode::default()];
        let mut objects = [RenderObject::default()];
        let mut diffs = [aui_core::Diff::Same];
        let st = frame(
            aui_core::ViewTree::new(&a), aui_core::ViewTree::new(&b),
            &mut widgets, &mut objects, &mut diffs, &[], &[],
        );
        assert_eq!(st.widgets_updated, 1);
        assert!(st.dirty);
        assert_eq!(widgets[0].kind, aui_core::NodeKind::Image);
    }

    /// **空树 ⇒ 不脏且不崩**。
    #[test]
    fn frame_empty_trees() {
        let a: [aui_core::ViewNode; 0] = [];
        let b: [aui_core::ViewNode; 0] = [];
        let mut widgets: [aui_core::WidgetNode; 0] = [];
        let mut objects: [RenderObject; 0] = [];
        let mut diffs: [aui_core::Diff; 0] = [];
        let st = frame(
            aui_core::ViewTree::new(&a), aui_core::ViewTree::new(&b),
            &mut widgets, &mut objects, &mut diffs, &[], &[],
        );
        assert_eq!(st.compared, 0);
        assert!(!st.dirty);
    }

    /// **连续两帧：第二帧没变 ⇒ 第二帧不脏**。
    #[test]
    fn frame_second_pass_clean() {
        let a = [vnode(aui_core::NodeKind::Text, 1)];
        let b = [vnode(aui_core::NodeKind::Text, 2)];
        let mut widgets = [aui_core::WidgetNode::default()];
        let mut objects = [RenderObject::default()];
        let mut diffs = [aui_core::Diff::Same];
        let s1 = frame(
            aui_core::ViewTree::new(&a), aui_core::ViewTree::new(&b),
            &mut widgets, &mut objects, &mut diffs, &[], &[],
        );
        assert!(s1.dirty);
        // **第二帧：两边都是 b**
        let s2 = frame(
            aui_core::ViewTree::new(&b), aui_core::ViewTree::new(&b),
            &mut widgets, &mut objects, &mut diffs, &[], &[],
        );
        assert!(!s2.dirty, "第二帧没变，不应脏");
        assert_eq!(s2.objects_rebuilt, 0);
    }


    // ---- **ADR-612：`frame_with_target`** ----

    fn tgt_rect(x: u16, y: u16, w: u16, h: u16) -> aui_core::Rect {
        aui_core::Rect { origin: aui_core::Point { x: Px(x), y: Px(y) }, w: Px(w), h: Px(h) }
    }

    /// **无变化 ⇒ 一个像素都不写**。
    #[test]
    fn frame_with_target_no_change_writes_nothing() {
        let mut buf = [0u32; 16 * 16];
        let a = [vnode(aui_core::NodeKind::Text, 1)];
        let b = [vnode(aui_core::NodeKind::Text, 1)];
        let mut widgets = [aui_core::WidgetNode::default()];
        let mut objects = [RenderObject::default()];
        let mut diffs = [aui_core::Diff::Same];
        let cmds = [aui_core::DrawCmd::FillRect { rect: tgt_rect(0, 0, 16, 16), rgba: 0xFF00FF00 }];
        let mut t = MemoryTarget::new(&mut buf, 16, 16, 16);
        let st = frame_with_target(
            aui_core::ViewTree::new(&a), aui_core::ViewTree::new(&b),
            &mut widgets, &mut objects, &mut diffs, &[], &[], &cmds, &mut t,
        );
        assert!(!st.dirty);
        assert!(buf.iter().all(|&p| p == 0), "无变化不应写入任何像素");
    }

    /// **有变化 ⇒ 真的写了像素**。
    #[test]
    fn frame_with_target_change_writes_pixels() {
        let mut buf = [0u32; 16 * 16];
        let a = [vnode(aui_core::NodeKind::Text, 1)];
        let b = [vnode(aui_core::NodeKind::Text, 2)];
        let mut widgets = [aui_core::WidgetNode::default()];
        let mut objects = [RenderObject::default()];
        let mut diffs = [aui_core::Diff::Same];
        let r = [tgt_rect(0, 0, 16, 16)];
        let c = [0xFF00FF00u32];
        let cmds = [aui_core::DrawCmd::FillRect { rect: tgt_rect(0, 0, 16, 16), rgba: 0xFF00FF00 }];
        let mut t = MemoryTarget::new(&mut buf, 16, 16, 16);
        let st = frame_with_target(
            aui_core::ViewTree::new(&a), aui_core::ViewTree::new(&b),
            &mut widgets, &mut objects, &mut diffs, &r, &c, &cmds, &mut t,
        );
        assert!(st.dirty);
        assert!(buf.iter().any(|&p| p != 0), "有变化应写入像素");
    }

    /// **只重绘被重算的那一块**（三棵树的意义）。
    #[test]
    fn frame_with_target_clips_to_rebuilt() {
        let mut buf = [0u32; 32 * 32];
        // **两个节点，只有第二个变**
        let a = [vnode(aui_core::NodeKind::Rect, 1), vnode(aui_core::NodeKind::Rect, 2)];
        let b = [vnode(aui_core::NodeKind::Rect, 1), vnode(aui_core::NodeKind::Rect, 9)];
        let mut widgets = [aui_core::WidgetNode::default(); 2];
        let mut objects = [RenderObject::default(); 2];
        let mut diffs = [aui_core::Diff::Same; 2];
        // **两个矩形：左半与右半**
        let r = [tgt_rect(0, 0, 16, 32), tgt_rect(16, 0, 16, 32)];
        let c = [0xFF0000FFu32, 0xFF0000FFu32];
        // **两条命令：各填一半**
        let cmds = [
            aui_core::DrawCmd::FillRect { rect: tgt_rect(0, 0, 16, 32), rgba: 0xFF0000FF },
            aui_core::DrawCmd::FillRect { rect: tgt_rect(16, 0, 16, 32), rgba: 0xFF0000FF },
        ];
        let mut t = MemoryTarget::new(&mut buf, 32, 32, 32);
        // **ADR-637：叠一层计数器 —— 把「只写右半」变成字节数。**
        let mut ct = aui_core::CountingTarget::new(&mut t);
        frame_with_target(
            aui_core::ViewTree::new(&a), aui_core::ViewTree::new(&b),
            &mut widgets, &mut objects, &mut diffs, &r, &c, &cmds, &mut ct,
        );
        // **字节数：只写了右半 16×32 = 512 px = 2048 B**（不是整帧 32×32×4 = 4096）
        let px = ct.pixels();
        let by = ct.bytes();
        assert_eq!(px, 512);
        assert_eq!(by, 2048);
        // **只写了一半 ⇒ 严格小于整帧**
        assert!(by < 4096);
        // **只有第二个对象被重算 ⇒ 只有右半被写**
        drop(ct);
        assert!(buf[0] == 0, "左半不应被写");
        assert!(buf[16] != 0, "右半应被写");
    }



    /// **ADR-639：`RegionStats.written` 必须等于**实测**写入的像素数。**
    ///
    /// 它是一个自报值 —— 而它正是 G11 #2 分子的直接来源。
    #[test]
    fn region_stats_written_matches_real_writes() {
        let mut buf = [0u32; 32 * 32];
        let mut mt = MemoryTarget::new(&mut buf, 32, 32, 32);
        let mut ct = aui_core::CountingTarget::new(&mut mt);

        let cmds = [
            DrawCmd::FillRect { rect: tgt_rect(0, 0, 16, 32), rgba: 0xFFFF_0000 },
            DrawCmd::FillRect { rect: tgt_rect(16, 0, 16, 32), rgba: 0xFF00_00FF },
        ];
        // 一个只覆盖左半的裁剪框
        let clips = [tgt_rect(0, 0, 16, 32)];
        let st = execute_regions(&mut ct, &cmds, &clips);
        // **报的像素数 == 实测的**
        assert_eq!(st.written, ct.pixels());
        // **只写了左半 16×32 = 512**
        assert_eq!(st.written, 512);
    }

    /// **ADR-639：`ExecStats.pixels` 也必须等于实测写入。**
    ///
    /// 它是 `execute` 的自报值；而 `execute` 是最底层的一条路。
    #[test]
    fn exec_stats_pixels_matches_real_writes() {
        let mut buf = [0u32; 16 * 16];
        let mut mt = MemoryTarget::new(&mut buf, 16, 16, 16);
        let mut ct = aui_core::CountingTarget::new(&mut mt);
        let cmds = [DrawCmd::FillRect { rect: tgt_rect(0, 0, 8, 8), rgba: 0xFFFF_FFFF }];
        let st = execute(&mut ct, &cmds);
        // **ADR-639 实测：`execute` 的 `pixels` 恒为 0 —— 它从不累加。**
        // 而 `execute_clipped` / `execute_regions` 的那个是真的（它们自己数）。
        // **ADR-648：它现在不再恒为 0**
        assert_eq!(st.pixels, 64);
        // **而实际写了 64 个像素** —— 两者不一致，那就是本测试的意义
        assert_eq!(ct.pixels(), 64);
    }

    /// **ADR-640：`RebuildStats` 的不变式 —— `considered == skipped + rebuilt`。**
    ///
    /// **为什么要它**：`objects_rebuilt` 直接进 G11 判据，
    /// 而它是 `RebuildStats.rebuilt` 拄过去的。若那三个数不自洽，
    /// 判据的分子就不可信。
    #[test]
    fn rebuild_stats_satisfies_considered_eq_skipped_plus_rebuilt() {
        let mut objects = [RenderObject::default(); 4];
        let mut widgets = [aui_core::WidgetNode::default(); 4];
        // 两个脏、两个不脏
        widgets[1].dirty = true;
        widgets[3].dirty = true;
        let rects = [tgt_rect(0, 0, 4, 4); 4];
        let rgba = [0xFFFF_FFFFu32; 4];
        let s = rebuild_objects(&mut objects, &widgets, &rects, &rgba);
        assert_eq!(s.considered, 4);
        assert_eq!(s.skipped, 2);
        assert_eq!(s.rebuilt, 2);
        assert_eq!(s.considered, s.skipped + s.rebuilt);
        // **且 `objects[i].rebuilt` 必须与统计一致**
        assert!(!objects[0].rebuilt);
        assert!(objects[1].rebuilt);
        assert!(!objects[2].rebuilt);
        assert!(objects[3].rebuilt);
    }

    /// **ADR-641：`FrameStats.compared` 必须等于 `min(max(old_len, new_len), buf_len)`。**
    ///
    /// **这一条与 ADR-640 那个不同**：它有一个**可独立算出的正确值**。
    /// 所以它不只能验自洽，还能验对错。
    #[test]
    fn frame_stats_compared_equals_independently_computed_value() {
        // 一对长度 3，一对长度 5 ⇒ compared 应是 max = 5
        let a = [vnode(aui_core::NodeKind::Rect, 1); 3];
        let b = [vnode(aui_core::NodeKind::Rect, 1); 5];
        let mut widgets = [aui_core::WidgetNode::default(); 8];
        let mut objects = [RenderObject::default(); 8];
        let mut diffs = [aui_core::Diff::Same; 8];
        let rects = [tgt_rect(0, 0, 4, 4); 8];
        let rgba = [0xFFFF_FFFFu32; 8];
        let st = frame(
            aui_core::ViewTree::new(&a), aui_core::ViewTree::new(&b),
            &mut widgets, &mut objects, &mut diffs, &rects, &rgba,
        );
        // **独立算出的正确值**
        let expect = 3usize.max(5).min(8);
        assert_eq!(st.compared, expect);
    }

    /// **ADR-641：缓冲比双方都小时，`compared` 应被缓冲长度限住。**
    #[test]
    fn frame_stats_compared_is_capped_by_buffer_length() {
        let a = [vnode(aui_core::NodeKind::Rect, 1); 10];
        let b = [vnode(aui_core::NodeKind::Rect, 1); 10];
        let mut widgets = [aui_core::WidgetNode::default(); 4];
        let mut objects = [RenderObject::default(); 4];
        // **缓冲只有 4**
        let mut diffs = [aui_core::Diff::Same; 4];
        let rects = [tgt_rect(0, 0, 4, 4); 10];
        let rgba = [0xFFFF_FFFFu32; 10];
        let st = frame(
            aui_core::ViewTree::new(&a), aui_core::ViewTree::new(&b),
            &mut widgets, &mut objects, &mut diffs, &rects, &rgba,
        );
        assert_eq!(st.compared, 4);
    }

    /// `MemoryTarget::blend_span` 的 8 位 alpha 混合、裁剪与步长隔离。
    #[test]
    fn memory_target_blend_span_mixes_alpha_and_respects_stride() {
        let mut buf = [0u32; 4 * 2 + 4];
        buf.fill(0xFF10_2030);
        let mut mt = MemoryTarget::new(&mut buf, 4, 2, 6);
        // 半透明红：R=(0x10*127+255*128+127)/255=136，G=16，B=24。
        mt.blend_span(0, 1, 3, 0x80FF_0000);
        assert_eq!(mt.pixel(0, 0), Some(0xFF10_2030));
        assert_eq!(mt.pixel(1, 0), Some(0xFF88_1018));
        assert_eq!(mt.pixel(2, 0), Some(0xFF88_1018));
        assert_eq!(mt.pixel(3, 0), Some(0xFF10_2030));
        assert_eq!(mt.pixel(1, 1), Some(0xFF10_2030));
        // alpha=0 不写；alpha=255 直接覆盖；越界/倒置区间不 panic。
        mt.blend_span(0, 0, 4, 0x0012_3456);
        assert_eq!(mt.pixel(0, 0), Some(0xFF10_2030));
        mt.blend_span(0, 0, 1, 0xFFFF_0000);
        assert_eq!(mt.pixel(0, 0), Some(0xFFFF_0000));
        mt.blend_span(1, 2, 99, 0xFF00_FF00);
        assert_eq!(mt.pixel(3, 1), Some(0xFF00_FF00));
        mt.blend_span(2, 0, 4, 0xFFFF_FFFF);
        mt.blend_span(0, 3, 1, 0xFFFF_FFFF);
        // 步长 6 的第 5 列不属于 4 宽目标，不能被写到。
        assert_eq!(buf[5], 0xFF10_2030);
    }
}
