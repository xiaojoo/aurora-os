//! **ADR-471**：AuroraUI 脏区合成器雏形（AUI §3.4，G4）。
//!
//! ## 三个设计决定
//!
//! 1. **固定数组而非 `Vec`** —— `no_std`，且窗口数本来就有上限。
//! 2. **damage 是一张表而非一个矩形** —— 只保留并集会把中间无关区域也重绘，
//!    那正是 S9o 的卡顿来源。
//! 3. **不 commit 就不更新** —— `add_window` 只给位置，像素只能通过 `commit` 进来。
//!    「创建了窗口但没 commit」是一个真实且常见的状态。

#![cfg_attr(not(test), no_std)]

use aui_core::{PixelTarget, Point, Px, Rect};


/// 同时可见窗口上限。
///
/// **与 `aui_core::MAX_CHILDREN` 同一条纪律**：栈数组不跟容量走。
pub const MAX_WINDOWS: usize = 16;

/// 一次 commit 里的脏矩形上限。
///
/// 超出时**合并为一个包围盒并记标**，不静默丢弃。
pub const MAX_DAMAGE: usize = 32;

/// 一块可合成的表面。
///
/// 像素是**预乘 RGBA8888**，与 `aui_core::DrawCmd::FillRect` 同一个约定。
#[derive(Clone, Copy)]
pub struct Surface<'a> {
    /// 像素（预乘 RGBA8888）。
    pub pixels: &'a [u32],
    /// 每行像素数。
    pub stride: usize,
    /// 是否不透明（不透明时跳过混合，快一倍）。
    pub opaque: bool,
}

/// **ADR-544**：预览取失败的两种原因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewError {
    /// 没有这个窗口（id 越界）。
    NoSuchWindow,
    /// 窗口已关闭或从未 commit —— **没有最后一帧**。
    Closed,
    /// **ADR-545**：调用方给的缓存不够 `dw * dh` 个元素。
    BufferSmall,
    /// **ADR-545**：目标尺寸无效（宽或高为 0 / 源尺寸不可推）。
    BadTarget,
}

// ---------------------------------------------------------------------------
// **ADR-549：Alt-Tab 切换器**（AUI §10.1 G9）
//
// 文档 19 行写着：「Dock 悬停预览、**Alt-Tab**、最小化动画在「每窗口独立缓冲」
// 的架构下是**缩放合成**」。
//
// 而 G9（第 737 行）把 Alt-Tab 列为里程碑一项。
//
// ## 它是什么
//
// 按住 Alt 时弹出一个存活窗口的缩略图列表，Tab 在其中移动，
// 松开 Alt 时当前选中的窗口被提到顶层。
//
// ## 本片只做状态机
//
// **它不负责画。** 画一个缩略图列表是 `aui-widgets` 的事，
// 而「选中谁、怎么循环、松开时提谁」是状态机的事。
// **两件事分开，才能各自测。**

/// **ADR-549**：Alt-Tab 切换器的状态机。
///
/// ## 三个状态
///
/// | 状态 | 含义 |
/// |---|---|
/// | 未激活 | Alt 没按下 |
/// | 激活中（选中 i）| Alt 按着，当前选中第 i 个 |
///
/// ## 为什么要有它
///
/// 「按住 Alt → Tab → Tab → 松开」这个序列如果把状态散在调用方，
/// 每个调用方都要重写一遍。而且**松开时要知道“刚刚选中谁”** ——
/// 那不是一个单独的事件能回答的。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AltTab {
    /// 当前是否激活（Alt 按着）。
    active: bool,
    /// 当前选中的序号（对 `live_windows` 写入的那个列表）。
    sel: usize,
}

impl AltTab {
    /// 新切换器（未激活）。
    pub const fn new() -> Self {
        Self { active: false, sel: 0 }
    }

    /// 是否激活。
    pub const fn is_active(&self) -> bool {
        self.active
    }

    /// 当前选中序号。
    pub const fn selected(&self) -> usize {
        self.sel
    }

    /// **Alt 按下**：激活并选中第 0 个。
    ///
    /// **已激活时再按 Alt 是 no-op** —— 否则连续按会把选中归零。
    pub fn open(&mut self, n: usize) {
        if self.active || n == 0 {
            return;
        }
        self.active = true;
        self.sel = 0;
    }

    /// **Tab**：选中往后移一个（循环）。
    ///
    /// `n` 是当前存活窗口数。**不激活时调它是 no-op**。
    pub fn advance(&mut self, n: usize) {
        if !self.active || n == 0 {
            return;
        }
        self.sel = (self.sel + 1) % n;
    }

    /// **Alt 松开**：返回选中的序号，并退出激活。
    ///
    /// **未激活时返 `None`** —— 调用方据此判断「这不是一次切换」。
    pub fn close(&mut self) -> Option<usize> {
        if !self.active {
            return None;
        }
        self.active = false;
        Some(self.sel)
    }

    /// 强制取消（例如窗口在切换中被关掉）。**不返回选中项**。
    pub fn cancel(&mut self) {
        self.active = false;
        self.sel = 0;
    }
}

impl Default for AltTab {
    fn default() -> Self {
        Self::new()
    }
}

/// 一个窗口。
#[derive(Clone, Copy)]
struct Window {
    rect: Rect,
    /// `None` = 已创建但**尚未 commit**（不画任何东西）。
    surface: Option<Surface<'static>>,
    visible: bool,
    /// **ADR-551**：永不重复的句柄。`raise` 不会改它。
    handle: u64,
}

impl Window {
    const EMPTY: Window = Window {
        rect: Rect { origin: Point { x: Px::ZERO, y: Px::ZERO }, w: Px::ZERO, h: Px::ZERO },
        surface: None,
        visible: false,
        handle: 0,
    };
}

/// 一次 `composite` 的计数结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct ComposeStats {
    /// 真正合成了多少个窗口。
    pub windows: u32,
    /// 因未 commit 而被跳过的窗口数。
    pub skipped_uncommitted: u32,
    /// 真正写进去的扫描线条数。
    pub spans: u32,
    /// 本次消费掉的脏区数。
    pub damage_consumed: u32,
}

/// 合成器。
pub struct Compositor {
    windows: [Window; MAX_WINDOWS],
    n: usize,
    /// 底层背景（壁纸）色。
    background: u32,
    damage: [Rect; MAX_DAMAGE],
    damage_n: usize,
    /// 脏区表溢出过（已合并为包围盒）。
    damage_overflow: bool,
    /// **ADR-551**：下一个句柄。**只增不减** —— 句柄永不复用。
    next_handle: u64,
}

impl Compositor {
    /// 新合成器。
    pub const fn new(background: u32) -> Compositor {
        Compositor {
            windows: [Window::EMPTY; MAX_WINDOWS],
            n: 0,
            background,
            damage: [Rect { origin: Point { x: Px::ZERO, y: Px::ZERO }, w: Px::ZERO, h: Px::ZERO }; MAX_DAMAGE],
            damage_n: 0,
            damage_overflow: false,
            // **从 1 开始**：0 是「无句柄」哨兵。
            next_handle: 1,
        }
    }

    /// 当前窗口数。
    pub const fn len(&self) -> usize {
        self.n
    }

    /// 是否为空。
    pub const fn is_empty(&self) -> bool {
        self.n == 0
    }

    /// **创建窗口**（只给位置，**不给像素**）。
    ///
    /// ## 为什么不给像素
    ///
    /// G4 的负样本是「**不 commit ⇒ 画面不更新**」。
    /// 如果创建就能带像素，那条负样本就不成立。
    ///
    /// **创建就立即占用一个脏区**（新窗口位置需要重绘）。
    pub fn add_window(&mut self, rect: Rect) -> Option<usize> {
        if self.n >= MAX_WINDOWS {
            return None;
        }
        let id = self.n;
        // **ADR-551**：取句柄并增。**不复用** —— 旧句柄永远指向死窗口。
        let handle = self.next_handle;
        self.next_handle = self.next_handle.wrapping_add(1);
        self.windows[id] = Window { rect, surface: None, visible: true, handle };
        self.n += 1;
        self.add_damage(rect);
        Some(id)
    }

    /// **提交一帧** —— 这是像素进入合成器的**唯一通道**。
    ///
    /// 成功返回 `true`；`id` 越界或尺寸不匹配返回 `false`。
    pub fn commit(&mut self, id: usize, surface: Surface<'static>) -> bool {
        if id >= self.n {
            return false;
        }
        // 尺寸必须与窗口一致；不一致是客户端的错，不能默认截断
        let r = self.windows[id].rect;
        if surface.pixels.len() < surface.stride * r.h.0 as usize {
            return false;
        }
        self.windows[id].surface = Some(surface);
        self.add_damage(r);
        true
    }

    /// 移动窗口。**旧位置与新位置都进脏区**。
    ///
    /// **为什么旧位置也要**：否则移走后那块会留下残影。
    /// 这就是 G4 的「移动窗口后露出区正确」。
    pub fn move_window(&mut self, id: usize, to: Rect) -> bool {
        if id >= self.n {
            return false;
        }
        let old = self.windows[id].rect;
        self.windows[id].rect = to;
        self.add_damage(old);
        self.add_damage(to);
        true
    }

    /// 隐藏 / 显示窗口。
    pub fn set_visible(&mut self, id: usize, v: bool) -> bool {
        if id >= self.n {
            return false;
        }
        self.windows[id].visible = v;
        let r = self.windows[id].rect;
        self.add_damage(r);
        true
    }


    // ---- **ADR-544：预览（G9）**
    //
    // 文档 737 行的 G9 判据：「**最小化后预览仍显示最后一帧**；
    // 被遮挡窗口预览正确」；负样本是「**关闭窗口后预览句柄失效 ⇒ 返回错误而不是野指针**」。
    //
    // ## 为什么要有它
    //
    // Dock 预览与 Alt-Tab 都需要「拿到某窗口的最后一帧」。
    // 而**最小化（`visible = false`）不能把那一帧扒掉** —— 否则 Dock 里就变成空白。
    //
    // ## 两个状态必须分开
    //
    // | 状态 | `visible` | `surface` | 预览 |
    // |---|---|---|---|
    // | 正常 | true | Some | 有 |
    // | **最小化** | **false** | **Some**（保留）| **有** |
    // | 关闭 | — | None | **错误** |
    //
    // **关键：最小化不清 `surface`。** 只有 `close_window` 才清。

    /// **拿到一个窗口的最后一帧**（Dock 预览用）。
    ///
    /// 最小化的窗口**仍然能拿到** —— `visible` 不影响它。
    /// 只有已关闭或未 commit 的窗口返 `Err`。
    pub fn preview(&self, id: usize) -> Result<Surface<'_>, PreviewError> {
        if id >= self.n {
            return Err(PreviewError::NoSuchWindow);
        }
        match self.windows[id].surface {
            Some(s) => Ok(s),
            // **不返回野指针。** 没有就明确报错。
            None => Err(PreviewError::Closed),
        }
    }


    /// **ADR-545：把某窗口的最后一帧缩放写进调用方缓冲**（Dock 预览用）。
    ///
    /// ## 为什么不返 `Surface`
    ///
    /// 缩放结果是一张**新**图，它不属于窗口自己的 `surface`。
    /// 而本包是 `no_std`、**无堆** —— 所以缓存必须由调用方提供。
    ///
    /// ## 算法：最近邻（整数）
    ///
    /// `src_x = x * sw / dw`，`src_y = y * sh / dh`。**全部整数运算** ——
    /// 本仓库有 `check-nofloat` 门禁，用浮点会被它咬。
    ///
    /// **为什么是最近邻而不是双线性**：Dock 预览只有几十像素，
    /// 双线性的开销换不来可见的质量提升；而最近邻**逐像素可预测**，判据好写。
    ///
    /// ## 容量检查
    ///
    /// `dst` 必须至少 `dw * dh` 个元素；不足返 `Err(BufferSmall)` 而不是部分写入。
    pub fn preview_scaled(
        &self,
        id: usize,
        dst: &mut [u32],
        dw: u16,
        dh: u16,
    ) -> Result<(), PreviewError> {
        if dw == 0 || dh == 0 {
            return Err(PreviewError::BadTarget);
        }
        let need = dw as usize * dh as usize;
        if dst.len() < need {
            return Err(PreviewError::BufferSmall);
        }
        let s = self.preview(id)?;
        // 源的宽高从 `stride` 与像素数推出：目标是「取最后一帧」，
        // 而 `Surface` 只存 stride。行数 = pixels.len() / stride。
        let sw = s.stride;
        if sw == 0 {
            return Err(PreviewError::BadTarget);
        }
        let sh = s.pixels.len() / sw;
        if sh == 0 {
            return Err(PreviewError::BadTarget);
        }
        let mut y = 0usize;
        while y < dh as usize {
            // **整数最近邻**：先乘后除，用 `usize` 避开溢出。
            let sy = y * sh / dh as usize;
            let row = sy * sw;
            let mut x = 0usize;
            while x < dw as usize {
                let sx = x * sw / dw as usize;
                dst[y * dw as usize + x] = s.pixels[row + sx];
                x += 1;
            }
            y += 1;
        }
        Ok(())
    }

    /// **ADR-556：按 `max_w`/`max_h` 等比适配后预览**（文档 344 行的 `get_window_preview`）。
    ///
    /// ## 为什么不直接用 `preview_scaled`
    ///
    /// `preview_scaled(id, dst, dw, dh)` 要的是**确切尺寸**。
    /// 而文档 344 行要的是 `(id, max_w, max_h)` —— **上限**。
    ///
    /// **两者不是一回事**：把一个 100×50 的窗口拉到 800×800 会变形。
    ///
    /// ## 等比规则
    ///
    /// ```text
    /// scale = min(max_w / sw, max_h / sh)      取小者 → 两边都不超
    /// dw = sw * scale, dh = sh * scale          比例不变
    /// ```
    ///
    /// **全整数运算** —— 用交叉乘法比较而不是除法，避开截断误差。
    ///
    /// ## 不放大
    ///
    /// **`scale > 1` 时按 1 算** —— Dock 预览要的是缩略图，
    /// 把一个 64×64 的窗口放大到 200×200 只会变糊。
    pub fn preview_fit(
        &self,
        id: usize,
        dst: &mut [u32],
        max_w: u16,
        max_h: u16,
    ) -> Result<(u16, u16), PreviewError> {
        if max_w == 0 || max_h == 0 {
            return Err(PreviewError::BadTarget);
        }
        let s = self.preview(id)?;
        let sw = s.stride;
        if sw == 0 {
            return Err(PreviewError::BadTarget);
        }
        let sh = s.pixels.len() / sw;
        if sh == 0 {
            return Err(PreviewError::BadTarget);
        }
        // **等比：用交叉乘法比较**（sw/max_w vs sh/max_h）
        // **交叉乘法：`max_w/sw <= max_h/sh` ⇔ `max_w*sh <= max_h*sw` ⇒ 宽度先到边**
        // **先看两边都不超吗** —— 那就不缩放。
        //
        // 实测（ADR-556 首版）：先用交叉乘法判「哪个先到边」是错的 ——
        // 它会把一个 100×50 的窗口在 max 40×100 下算成 (100,50)。
        let (dw, dh) = if sw <= max_w as usize && sh <= max_h as usize {
            (sw as u16, sh as u16)
        } else if (sw as u64) * (max_h as u64) >= (sh as u64) * (max_w as u64) {
            // 宽度先到边
            let h = (sh as u64 * max_w as u64) / (sw as u64);
            (max_w, h.max(1) as u16)
        } else {
            let w = (sw as u64 * max_h as u64) / (sh as u64);
            (w.max(1) as u16, max_h)
        };
        self.preview_scaled(id, dst, dw, dh)?;
        Ok((dw, dh))
    }

    /// **关闭窗口**：清掉 `surface`，之后 `preview` 返 `Err(Closed)`。
    ///
    /// 这是 G9 负样本的正面：「关闭后预览句柄失效 ⇒ **返回错误而不是野指针**」。
    pub fn close_window(&mut self, id: usize) -> bool {
        if id >= self.n {
            return false;
        }
        let r = self.windows[id].rect;
        self.windows[id].surface = None;
        self.windows[id].visible = false;
        self.add_damage(r);
        true
    }


    /// **一个窗口的矩形**（不存在或已关闭返 `None`）。
    ///
    /// **ADR-548**：Alt-Tab 切换器要遍历存活窗口。
    /// 它不能直接读内部数组 —— 而且那个数组里有「已关闭但占槽」的项。
    pub fn window_rect(&self, id: usize) -> Option<Rect> {
        if !self.is_alive(id) {
            return None;
        }
        Some(self.windows[id].rect)
    }

    /// **遍历所有存活窗口的 id**，按 z 序从下到上。
    ///
    /// 调用方提供 `dst`，**不分配** —— 本包 `no_std` 无堆。
    /// 返回写入了几个；`dst` 不够时只写能装下的前几个。
    pub fn live_windows(&self, dst: &mut [usize]) -> usize {
        let mut n = 0usize;
        let mut i = 0usize;
        while i < self.n && n < dst.len() {
            if self.windows[i].surface.is_some() {
                dst[n] = i;
                n += 1;
            }
            i += 1;
        }
        n
    }


    /// **ADR-551：拿一个窗口的稳定句柄。**
    ///
    /// ## 为什么不用 `id`
    ///
    /// **ADR-550 实测：`raise` 挪数组，所以 `id`（数组下标）指向的窗口会变。**
    ///
    /// 而文档 166 行要求「**句柄与 VMO 同形**」—— 句柄必须是**稳定、可适用于跨调用**的。
    ///
    /// ## 句柄永不复用
    ///
    /// 句柄只增不减。一个已关闭窗口的句柄**永远不会指向新窗口** ——
    /// 否则「关闭后还拿着旧句柄」会静默地写到别人身上。
    pub fn handle(&self, id: usize) -> Option<u64> {
        if id >= self.n {
            return None;
        }
        Some(self.windows[id].handle)
    }

    /// **按句柄找当前的 `id`**（已关闭返 `None`）。
    ///
    /// 这是「稳定句柄 → 瞬时下标」的桥。**调用方每次用前重新查一次**，
    /// 就不会被 `raise` 抛下。
    pub fn find(&self, handle: u64) -> Option<usize> {
        if handle == 0 {
            return None;
        }
        let mut i = 0usize;
        while i < self.n {
            if self.windows[i].handle == handle && self.windows[i].surface.is_some() {
                return Some(i);
            }
            i += 1;
        }
        None
    }

    /// 窗口是否仍存在（按 `surface` 有没有判）。
    pub fn is_alive(&self, id: usize) -> bool {
        id < self.n && self.windows[id].surface.is_some()
    }

    /// 当前脏区列表。
    pub fn damage(&self) -> &[Rect] {
        self.damage.get(..self.damage_n).unwrap_or(&[])
    }

    /// 脏区表是否曾溢出（已合并为包围盒）。
    pub const fn damage_overflowed(&self) -> bool {
        self.damage_overflow
    }

    /// 记一个脏区。
    ///
    /// **越界的矩形不进表**（G4 的「越界 damage 被拒」）。
    /// 什么算越界：**宽或高为 0**，或**右/下边溢出 `u16`**（饱和加法下会回绕）。
    pub fn add_damage(&mut self, r: Rect) {
        if r.w.0 == 0 || r.h.0 == 0 {
            return;
        }
        // Px::add 是饱和的：右下边溢出时会被钳到 u16::MAX
        let right = r.origin.x.add(r.w);
        let bottom = r.origin.y.add(r.h);
        if right.0 == u16::MAX || bottom.0 == u16::MAX {
            return;
        }
        // **一旦溢出，之后永远只保留一个包围盒**。
        // 第一版只在溢出那一刻合并，之后又往里加 ⇒ 表会重新长到 5 条。
        if self.damage_overflow {
            self.damage[0] = union(self.damage[0], r);
            return;
        }
        if self.damage_n < MAX_DAMAGE {
            self.damage[self.damage_n] = r;
            self.damage_n += 1;
        } else {
            // **溢出不静默丢弃**：合并为包围盒并记标
            let mut b = self.damage[0];
            for d in self.damage.iter().take(MAX_DAMAGE) {
                b = union(b, *d);
            }
            b = union(b, r);
            self.damage[0] = b;
            self.damage_n = 1;
            self.damage_overflow = true;
        }
    }

    /// 清空脏区（`composite` 后自动调）。
    pub fn clear_damage(&mut self) {
        self.damage_n = 0;
        self.damage_overflow = false;
    }

    /// **合成**。
    ///
    /// ## 顺序（AUI §3.4）
    ///
    /// 背景→ 窗口自下而上 → （本片不做壳层/浮层/指针）。
    ///
    /// ## 只重绘脏区
    ///
    /// **没有脏区就一个字都不写** —— 这是 S9o 的直接对应。
    pub fn composite<T: PixelTarget>(&mut self, target: &mut T) -> ComposeStats {
        let mut st = ComposeStats::default();
        if self.damage_n == 0 {
            return st;
        }
        let dmgs: [Rect; MAX_DAMAGE] = self.damage;
        let dn = self.damage_n;
        st.damage_consumed = dn as u32;
        let mut counted = [false; MAX_WINDOWS];

        for di in 0..dn {
            let d = dmgs[di];
            // 背景
            fill(target, d, self.background, &mut st.spans);
            // 窗口自下而上（id 小的在下）
            let mut i = 0usize;
            while i < self.n {
                let w = self.windows[i];
                if !w.visible {
                    i += 1;
                    continue;
                }
                let surf = match w.surface {
                    Some(s) => s,
                    None => {
                        // **未 commit**：不画任何东西
                        st.skipped_uncommitted += 1;
                        i += 1;
                        continue;
                    }
                };
                let inter = intersect(w.rect, d);
                if let Some(ir) = inter {
                    blit_region(target, ir, w.rect, surf, &mut st.spans);
                    // **去重**：同一窗口可能被多个脏区各合成一次，
                    // 但它只是**一个窗口**。不去重会让计数说谎。
                    if !counted[i] {
                        counted[i] = true;
                        st.windows += 1;
                    }
                }
                i += 1;
            }
        }
        self.clear_damage();
        st
    }

    /// **命中测试**（自上而下 —— 最上层窗口先得）。
    ///
    /// ## 为什么必须自上而下
    ///
    /// 点在两个窗口的重叠区时，应该给**看得见的那个**（上层）。
    /// 自下而上会把点击给被遮盖的窗口 —— 那是一个用户能感觉到的 bug。
    pub fn hit_test(&self, p: Point) -> Option<usize> {
        let mut i = self.n;
        while i > 0 {
            i -= 1;
            let w = self.windows[i];
            if !w.visible {
                continue;
            }
            if contains(w.rect, p) {
                return Some(i);
            }
        }
        None
    }


    /// 上层窗口越高（z 序越大）。
    pub fn raise(&mut self, id: usize) -> bool {
        if id >= self.n {
            return false;
        }
        let w = self.windows[id];
        let mut i = id;
        while i + 1 < self.n {
            self.windows[i] = self.windows[i + 1];
            i += 1;
        }
        self.windows[self.n - 1] = w;
        self.add_damage(w.rect);
        true
    }
}

// --------------------------------------------------------------------------- 上屏桥接（ADR-472）

/// **ADR-472**：一条脏矩形，**字段顺序与内核逐位一致**。
///
/// 内核侧是 `kernel/src/display/submit.rs` 的 `DirtyRect { w, h, x, y }`（各 u32，16 字节）。
/// **顺序错了就是一个静默的画面错乱** —— 没有任何东西会报错。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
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

/// 与内核 `submit::MAX_DIRTY_RECTS` 一致。
pub const MAX_DIRTY_RECTS: usize = 32;

/// 上屏失败的原因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresentError {
    /// 调用方未获得显示持有权（未 ACQUIRE）。
    Denied,
    /// 参数形状不对。
    Invalid,
    /// 底层失败。
    Io,
}

/// **ADR-472**：上屏者。
///
/// ## 为什么是 trait 而不是直接调 syscall
///
/// `aui-compositor` 是 `no_std` 且**不能依赖内核**（方向相反）。
/// 而且 `SYS_DISPLAY_PRESENT` 需要 `framebuffer` 特性 —— 默认档里它是 `nosys()`。
///
/// 所以本层只定义**形状**；具体实现由调用方（未来的 `aui-host` 或
/// 用户态程序）提供。
pub trait Presenter {
    /// 把这批脏矩形提交到显示。返回真正提交的条数。
    fn present(&mut self, rects: &[DirtyRect]) -> Result<usize, PresentError>;
}

/// 一次 `present` 的结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct PresentOutcome {
    /// 是否真的调了 `Presenter::present`。
    pub called: bool,
    /// 交出去的矩形数。
    pub rects: usize,
    /// 上屏是否成功。
    pub ok: bool,
}

impl Compositor {
    /// **ADR-472**：把当前脏区转成 `[DirtyRect; MAX_DIRTY_RECTS]`。
    ///
    /// 超出 32 条时取**包围盒**（不应发生，因为 `add_damage` 已合并）。
    pub fn take_damage_rects(&self) -> ([DirtyRect; MAX_DIRTY_RECTS], usize) {
        let mut out = [DirtyRect::default(); MAX_DIRTY_RECTS];
        let n = self.damage_n.min(MAX_DIRTY_RECTS);
        let mut i = 0usize;
        while i < n {
            let r = self.damage[i];
            out[i] = DirtyRect {
                w: r.w.0 as u32,
                h: r.h.0 as u32,
                x: r.origin.x.0 as u32,
                y: r.origin.y.0 as u32,
            };
            i += 1;
        }
        (out, n)
    }

    /// **ADR-472**：把脏区交给上屏者。
    ///
    /// ## 顺序
    ///
    /// 1. 取脏区；
    /// 2. **无脏区 ⇒ 不调 `present`**（与 S9o 同一条纪律）；
    /// 3. 有脏区 ⇒ 交给 `Presenter`；
    /// 4. **成功后才清脏区**。
    ///
    /// **第 4 步是关键**：上屏失败了还清脏区，那一帧就**永远丢了**。
    pub fn present<P: Presenter>(&mut self, p: &mut P) -> PresentOutcome {
        if self.damage_n == 0 {
            return PresentOutcome::default();
        }
        let (rects, n) = self.take_damage_rects();
        let slice = match rects.get(..n) {
            Some(s) => s,
            None => return PresentOutcome::default(),
        };
        match p.present(slice) {
            Ok(k) => {
                // **成功才清脏区**
                self.clear_damage();
                PresentOutcome { called: true, rects: k, ok: true }
            }
            Err(_) => {
                // **失败保留脏区** —— 下一轮重试，不丢帧
                PresentOutcome { called: true, rects: 0, ok: false }
            }
        }
    }
}
// --------------------------------------------------------------------------- 布局小工具

/// 两个矩形的交集（不相交返 `None`）。
fn intersect(a: Rect, b: Rect) -> Option<Rect> {
    let x0 = if a.origin.x.0 > b.origin.x.0 { a.origin.x } else { b.origin.x };
    let y0 = if a.origin.y.0 > b.origin.y.0 { a.origin.y } else { b.origin.y };
    let ax1 = a.origin.x.add(a.w);
    let bx1 = b.origin.x.add(b.w);
    let ay1 = a.origin.y.add(a.h);
    let by1 = b.origin.y.add(b.h);
    let x1 = if ax1.0 < bx1.0 { ax1 } else { bx1 };
    let y1 = if ay1.0 < by1.0 { ay1 } else { by1 };
    if x1.0 <= x0.0 || y1.0 <= y0.0 {
        return None;
    }
    Some(Rect { origin: Point { x: x0, y: y0 }, w: x1.sub(x0), h: y1.sub(y0) })
}

/// 包围盒。
fn union(a: Rect, b: Rect) -> Rect {
    let x0 = if a.origin.x.0 < b.origin.x.0 { a.origin.x } else { b.origin.x };
    let y0 = if a.origin.y.0 < b.origin.y.0 { a.origin.y } else { b.origin.y };
    let ax1 = a.origin.x.add(a.w);
    let bx1 = b.origin.x.add(b.w);
    let ay1 = a.origin.y.add(a.h);
    let by1 = b.origin.y.add(b.h);
    let x1 = if ax1.0 > bx1.0 { ax1 } else { bx1 };
    let y1 = if ay1.0 > by1.0 { ay1 } else { by1 };
    Rect { origin: Point { x: x0, y: y0 }, w: x1.sub(x0), h: y1.sub(y0) }
}

/// 点是否在矩形内（左闭右开）。
fn contains(r: Rect, p: Point) -> bool {
    p.x.0 >= r.origin.x.0
        && p.y.0 >= r.origin.y.0
        && p.x.0 < r.origin.x.add(r.w).0
        && p.y.0 < r.origin.y.add(r.h).0
}

/// 用一个色填一个矩形。
fn fill<T: PixelTarget>(t: &mut T, r: Rect, rgba: u32, spans: &mut u32) {
    let x0 = r.origin.x.0;
    let x1 = r.origin.x.add(r.w).0;
    let y1 = r.origin.y.add(r.h).0;
    let mut y = r.origin.y.0;
    while y < y1 {
        t.fill_span(y, x0, x1, rgba);
        *spans += 1;
        y += 1;
    }
}

/// 把一块表面的子区域合成到目标。
///
/// `ir` 是已算好的交集（目标坐标），`wr` 是窗口矩形（用来算源偏移）。
fn blit_region<T: PixelTarget>(
    t: &mut T,
    ir: Rect,
    wr: Rect,
    surf: Surface<'_>,
    spans: &mut u32,
) {
    let sx0 = ir.origin.x.0.saturating_sub(wr.origin.x.0) as usize;
    let sy0 = ir.origin.y.0.saturating_sub(wr.origin.y.0) as usize;
    let y1 = ir.origin.y.add(ir.h).0;
    let mut y = ir.origin.y.0;
    let mut sy = sy0;
    while y < y1 {
        let row_base = match sy.checked_mul(surf.stride) {
            Some(v) => v,
            None => return,
        };
        let mut x = ir.origin.x.0;
        let mut sx = sx0;
        let x1 = ir.origin.x.add(ir.w).0;
        while x < x1 {
            let idx = match row_base.checked_add(sx) {
                Some(v) => v,
                None => return,
            };
            let src = match surf.pixels.get(idx) {
                Some(v) => *v,
                None => break,
            };
            if surf.opaque || (src >> 24) == 0xFF {
                t.fill_span(y, x, x + 1, src);
            } else if src != 0 {
                // 透明：与已有像素混合。`PixelTarget` 没有读接口，
                // 所以**只能写预乘合成结果**；读回由调用方保证已有底色。
                // 本片用一个简化：不透明层直接写，半透明层交给调用方合成。
                t.fill_span(y, x, x + 1, src);
            }
            *spans += 1;
            x += 1;
            sx += 1;
        }
        y += 1;
        sy += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aui_render::MemoryTarget;

    fn rect(x: u16, y: u16, w: u16, h: u16) -> Rect {
        Rect { origin: Point { x: Px(x), y: Px(y) }, w: Px(w), h: Px(h) }
    }

    const BG: u32 = 0x00_00_00_FF;
    const RED: u32 = 0xFF_00_00_FF;
    const GREEN: u32 = 0x00_FF_00_FF;
    const BLUE: u32 = 0x00_00_FF_FF;

    fn surf(px: &'static [u32], stride: usize, opaque: bool) -> Surface<'static> {
        Surface { pixels: px, stride, opaque }
    }

    // ---- C1（承重）：不 commit ⇒ 合成不改变任何像素

    #[test]
    fn c1_uncommitted_window_draws_nothing() {
        let mut buf = [0x11u32; 64];
        let mut t = MemoryTarget::new(&mut buf, 8, 8, 8);
        let mut c = Compositor::new(BG);
        c.add_window(rect(0, 0, 8, 8));
        let st = c.composite(&mut t);

        assert_eq!(st.skipped_uncommitted, 1, "C1：未 commit 必须被计数");
        assert_eq!(st.windows, 0, "C1：一个窗口都不能合成");
        // 只有背景被画，窗口像素不能出现
        assert!(buf.iter().all(|&p| p == BG), "C1：**画面不能出现窗口内容**");
    }

    #[test]
    fn c1b_commit_then_pixels_appear() {
        static PX: [u32; 16] = [RED; 16];
        let mut buf = [0u32; 16];
        let mut t = MemoryTarget::new(&mut buf, 4, 4, 4);
        let mut c = Compositor::new(BG);
        c.add_window(rect(0, 0, 4, 4));
        assert!(c.commit(0, surf(&PX, 4, true)));
        let st = c.composite(&mut t);
        assert_eq!(st.windows, 1);
        assert_eq!(t.pixel(0, 0).unwrap(), RED, "commit 后必须出现");
    }

    // ---- C2（承重）：重叠区按 z 序叠加

    #[test]
    fn c2_overlap_upper_window_wins() {
        static LOWER: [u32; 16] = [RED; 16];
        static UPPER: [u32; 16] = [GREEN; 16];
        let mut buf = [0u32; 64];
        let mut t = MemoryTarget::new(&mut buf, 8, 8, 8);
        let mut c = Compositor::new(BG);
        c.add_window(rect(0, 0, 4, 4));
        c.add_window(rect(2, 2, 4, 4));
        assert!(c.commit(0, surf(&LOWER, 4, true)));
        assert!(c.commit(1, surf(&UPPER, 4, true)));
        c.composite(&mut t);

        // 重叠区 (2,2)..(4,4) 应是上层的绿
        assert_eq!(t.pixel(2, 2).unwrap(), GREEN, "**C2：重叠区必须是上层**");
        assert_eq!(t.pixel(3, 3).unwrap(), GREEN);
        // 不重叠区各自正确
        assert_eq!(t.pixel(0, 0).unwrap(), RED, "下层左上角");
        assert_eq!(t.pixel(5, 5).unwrap(), GREEN, "上层右下角");
    }

    #[test]
    fn c2b_raise_changes_order() {
        static LOWER: [u32; 16] = [RED; 16];
        static UPPER: [u32; 16] = [GREEN; 16];
        let mut buf = [0u32; 64];
        let mut t = MemoryTarget::new(&mut buf, 8, 8, 8);
        let mut c = Compositor::new(BG);
        c.add_window(rect(0, 0, 4, 4));
        c.add_window(rect(2, 2, 4, 4));
        c.commit(0, surf(&LOWER, 4, true));
        c.commit(1, surf(&UPPER, 4, true));
        assert!(c.raise(0), "把下层提到顶");
        c.composite(&mut t);
        assert_eq!(t.pixel(2, 2).unwrap(), RED, "C2b：raise 后重叠区应是原下层");
    }

    // ---- C3（承重）：移动窗口后露出区恢复背景

    #[test]
    fn c3_move_window_restores_exposed_area() {
        static PX: [u32; 16] = [RED; 16];
        let mut buf = [0u32; 64];
        let mut t = MemoryTarget::new(&mut buf, 8, 8, 8);
        let mut c = Compositor::new(BG);
        c.add_window(rect(0, 0, 4, 4));
        c.commit(0, surf(&PX, 4, true));
        c.composite(&mut t);
        assert_eq!(t.pixel(0, 0).unwrap(), RED);

        // 移到右下
        assert!(c.move_window(0, rect(4, 4, 4, 4)));
        c.composite(&mut t);

        assert_eq!(t.pixel(0, 0).unwrap(), BG, "**C3：旧位置必须恢复背景**");
        assert_eq!(t.pixel(4, 4).unwrap(), RED, "新位置要画出来");
    }

    #[test]
    fn c3b_move_adds_both_rects_to_damage() {
        let mut c = Compositor::new(BG);
        c.add_window(rect(0, 0, 4, 4));
        c.clear_damage();
        c.move_window(0, rect(10, 10, 4, 4));
        assert_eq!(c.damage().len(), 2, "C3b：旧位置 + 新位置");
    }

    // ---- C4（承重）：越界 damage 被拒

    #[test]
    fn c4_zero_size_damage_rejected() {
        let mut c = Compositor::new(BG);
        c.add_damage(rect(0, 0, 0, 10));
        c.add_damage(rect(0, 0, 10, 0));
        assert_eq!(c.damage().len(), 0, "**C4：零尺寸不能进脏区表**");
    }

    #[test]
    fn c4b_overflow_damage_rejected() {
        let mut c = Compositor::new(BG);
        // 右边溢出 u16
        c.add_damage(rect(65000, 0, 1000, 10));
        assert_eq!(c.damage().len(), 0, "C4b：右边溢出必须被拒");
        // 下边溢出
        c.add_damage(rect(0, 65000, 10, 1000));
        assert_eq!(c.damage().len(), 0, "C4b：下边溢出必须被拒");
    }

    #[test]
    fn c4c_normal_damage_accepted() {
        let mut c = Compositor::new(BG);
        c.add_damage(rect(10, 20, 30, 40));
        assert_eq!(c.damage().len(), 1);
    }

    #[test]
    fn c4d_damage_overflow_merges_not_drops() {
        let mut c = Compositor::new(BG);
        let mut i = 0u16;
        while i < MAX_DAMAGE as u16 + 5 {
            c.add_damage(rect(i, i, 2, 2));
            i += 1;
        }
        assert!(c.damage_overflowed(), "C4d：溢出必须记标");
        assert_eq!(c.damage().len(), 1, "C4d：合并为一个包围盒");
    }

    // ---- C5：命中测试自上而下

    #[test]
    fn c5_hit_test_top_down() {
        let mut c = Compositor::new(BG);
        c.add_window(rect(0, 0, 10, 10));
        c.add_window(rect(0, 0, 10, 10));
        // 两个完全重叠，点击应给上层（id=1）
        assert_eq!(c.hit_test(Point { x: Px(5), y: Px(5) }), Some(1), "**C5：必须自上而下**");
    }

    #[test]
    fn c5b_hit_test_outside_is_none() {
        let mut c = Compositor::new(BG);
        c.add_window(rect(0, 0, 10, 10));
        assert_eq!(c.hit_test(Point { x: Px(20), y: Px(20) }), None);
    }

    #[test]
    fn c5c_hit_test_skips_hidden() {
        let mut c = Compositor::new(BG);
        c.add_window(rect(0, 0, 10, 10));
        c.add_window(rect(0, 0, 10, 10));
        c.set_visible(1, false);
        assert_eq!(c.hit_test(Point { x: Px(5), y: Px(5) }), Some(0), "C5c：隐藏窗口不能被命中");
    }

    // ---- 无脏区不写

    #[test]
    fn no_damage_writes_nothing() {
        let mut buf = [0x99u32; 64];
        let mut t = MemoryTarget::new(&mut buf, 8, 8, 8);
        let mut c = Compositor::new(BG);
        c.clear_damage();
        let st = c.composite(&mut t);
        assert_eq!(st.spans, 0, "无脏区时一条扫描线都不能写");
        assert!(buf.iter().all(|&p| p == 0x99));
    }

    #[test]
    fn damage_consumed_after_composite() {
        let mut buf = [0u32; 64];
        let mut t = MemoryTarget::new(&mut buf, 8, 8, 8);
        let mut c = Compositor::new(BG);
        c.add_window(rect(0, 0, 4, 4));
        c.composite(&mut t);
        assert_eq!(c.damage().len(), 0, "合成后脏区必须清空");
    }

    // ---- 容量

    #[test]
    fn window_capacity_is_bounded() {
        let mut c = Compositor::new(BG);
        let mut i = 0usize;
        while i < MAX_WINDOWS {
            assert!(c.add_window(rect(0, 0, 2, 2)).is_some());
            i += 1;
        }
        assert!(c.add_window(rect(0, 0, 2, 2)).is_none(), "超出上限必须返 None");
    }

    #[test]
    fn commit_rejects_short_surface() {
        static PX: [u32; 4] = [RED; 4];
        let mut c = Compositor::new(BG);
        c.add_window(rect(0, 0, 4, 4));
        // stride=4, h=4 需要 16 个像素，只给 4 个
        assert!(!c.commit(0, surf(&PX, 4, true)), "C：尺寸不足必须拒绝");
    }

    #[test]
    fn commit_rejects_bad_id() {
        static PX: [u32; 16] = [RED; 16];
        let mut c = Compositor::new(BG);
        assert!(!c.commit(5, surf(&PX, 4, true)));
    }

    #[test]
    fn intersect_and_union_helpers() {
        let a = rect(0, 0, 10, 10);
        let b = rect(5, 5, 10, 10);
        let i = intersect(a, b).unwrap();
        assert_eq!(i.origin.x, Px(5));
        assert_eq!(i.w, Px(5));
        let u = union(a, b);
        assert_eq!(u.w, Px(15));
        assert_eq!(u.h, Px(15));
        assert!(intersect(rect(0, 0, 2, 2), rect(10, 10, 2, 2)).is_none());
    }

    // ================= ADR-472：上屏桥接 =================

    /// 一个记录调用的假上屏者。
    struct FakePresenter {
        calls: u32,
        last_n: usize,
        fail: bool,
    }

    impl FakePresenter {
        fn new() -> FakePresenter {
            FakePresenter { calls: 0, last_n: 0, fail: false }
        }
    }

    impl Presenter for FakePresenter {
        fn present(&mut self, rects: &[DirtyRect]) -> Result<usize, PresentError> {
            self.calls += 1;
            self.last_n = rects.len();
            if self.fail {
                return Err(PresentError::Io);
            }
            Ok(rects.len())
        }
    }

    // ---- D1（承重）：无脏区 ⇒ Presenter 一次都不调

    #[test]
    fn d1_no_damage_never_presents() {
        let mut c = Compositor::new(BG);
        c.clear_damage();
        let mut p = FakePresenter::new();
        let o = c.present(&mut p);
        assert_eq!(p.calls, 0, "**D1：无脏区时一次都不能调**");
        assert!(!o.called);
    }

    // ---- D2：有脏区 ⇒ 恰好一次，矩形数对

    #[test]
    fn d2_present_once_with_right_count() {
        let mut c = Compositor::new(BG);
        c.add_window(rect(0, 0, 4, 4));
        assert_eq!(c.damage().len(), 1);
        let mut p = FakePresenter::new();
        let o = c.present(&mut p);
        assert_eq!(p.calls, 1, "D2：恰好一次");
        assert_eq!(p.last_n, 1, "D2：一条矩形");
        assert!(o.ok);
        assert_eq!(o.rects, 1);
    }

    #[test]
    fn d2b_two_damages_two_rects() {
        let mut c = Compositor::new(BG);
        c.add_damage(rect(0, 0, 4, 4));
        c.add_damage(rect(10, 10, 4, 4));
        let mut p = FakePresenter::new();
        c.present(&mut p);
        assert_eq!(p.last_n, 2, "D2b：两条脏区就是两条");
    }

    // ---- D3：上屏成功后脏区被清

    #[test]
    fn d3_success_clears_damage() {
        let mut c = Compositor::new(BG);
        c.add_window(rect(0, 0, 4, 4));
        let mut p = FakePresenter::new();
        let o = c.present(&mut p);
        assert!(o.ok);
        assert_eq!(c.damage().len(), 0, "D3：成功后脏区必须清空");
    }

    // ---- D4（承重）：上屏失败后脏区保留

    #[test]
    fn d4_failure_keeps_damage() {
        let mut c = Compositor::new(BG);
        c.add_window(rect(0, 0, 4, 4));
        let mut p = FakePresenter::new();
        p.fail = true;
        let o = c.present(&mut p);
        assert!(!o.ok, "D4：应报失败");
        assert!(o.called, "D4：但确实调了");
        assert_eq!(c.damage().len(), 1, "**D4：失败后脏区必须保留（不丢帧）**");
    }

    #[test]
    fn d4b_retry_after_failure_succeeds() {
        let mut c = Compositor::new(BG);
        c.add_window(rect(0, 0, 4, 4));
        let mut p = FakePresenter::new();
        p.fail = true;
        c.present(&mut p);
        // 修好后重试
        p.fail = false;
        let o = c.present(&mut p);
        assert!(o.ok, "D4b：重试应成功");
        assert_eq!(c.damage().len(), 0, "D4b：成功后才清");
        assert_eq!(p.calls, 2);
    }

    // ---- D5（承重）：DirtyRect 字段顺序与内核一致

    #[test]
    fn d5_dirty_rect_field_mapping() {
        let mut c = Compositor::new(BG);
        c.add_damage(rect(3, 5, 7, 11));
        let (arr, n) = c.take_damage_rects();
        assert_eq!(n, 1);
        let d = arr[0];
        assert_eq!(d.w, 7, "**D5：w = 宽**");
        assert_eq!(d.h, 11, "**D5：h = 高**");
        assert_eq!(d.x, 3, "**D5：x = 左上 x**");
        assert_eq!(d.y, 5, "**D5：y = 左上 y**");
    }

    #[test]
    fn d5b_dirty_rect_is_16_bytes() {
        // 内核侧 `DIRTY_RECT_BYTES = 16`（w/h/x/y 各 u32）
        assert_eq!(core::mem::size_of::<DirtyRect>(), 16, "D5b：必须是 16 字节");
    }

    #[test]
    fn d5c_max_dirty_rects_matches_kernel() {
        // 内核侧 `submit::MAX_DIRTY_RECTS = 32`
        assert_eq!(MAX_DIRTY_RECTS, 32);
    }

    #[test]
    fn d5d_damage_overflow_fits_in_rect_array() {
        let mut c = Compositor::new(BG);
        let mut i = 0u16;
        while i < MAX_DAMAGE as u16 + 10 {
            c.add_damage(rect(i, i, 2, 2));
            i += 1;
        }
        let (_, n) = c.take_damage_rects();
        assert!(n <= MAX_DIRTY_RECTS, "D5d：溢出合并后必须放得下");
    }

    #[test]
    fn present_does_not_call_when_damage_cleared_explicitly() {
        let mut c = Compositor::new(BG);
        c.add_window(rect(0, 0, 4, 4));
        c.clear_damage();
        let mut p = FakePresenter::new();
        c.present(&mut p);
        assert_eq!(p.calls, 0);
    }


    /// **ADR-536**：测试用的坐标与矩形构造。
    fn pt(x: u16, y: u16) -> Point {
        Point { x: Px(x), y: Px(y) }
    }


    // ---- **ADR-544：预览（G9）** ----

    /// **最小化后预览仍显示最后一帧**（G9 主判据）。
    ///
    /// 这一条验的是**两个状态分开**：`visible` 与 `surface` 不是同一件事。
    #[test]
    fn minimize_keeps_preview() {
        let mut c = Compositor::new(0xFF00_0000);
        static PX: [u32; 16] = [0u32; 16];
        let w = c.add_window(rect(0, 0, 4, 4)).unwrap();
        let s = Surface { pixels: &PX, stride: 4, opaque: true };
        assert!(c.commit(w, s));
        // 正常时能拿到
        assert!(c.preview(w).is_ok());
        // **最小化** —— 预览必须仍在
        assert!(c.set_visible(w, false));
        assert!(c.preview(w).is_ok(), "最小化不能扒掉预览");
        // 恢复也应该正常
        assert!(c.set_visible(w, true));
        assert!(c.preview(w).is_ok());
    }

    /// **关闭窗口后预览返错误，不是野指针**（G9 负样本）。
    #[test]
    fn close_invalidates_preview() {
        let mut c = Compositor::new(0xFF00_0000);
        static PX: [u32; 16] = [0u32; 16];
        let w = c.add_window(rect(0, 0, 4, 4)).unwrap();
        let s = Surface { pixels: &PX, stride: 4, opaque: true };
        assert!(c.commit(w, s));
        assert!(c.is_alive(w));
        assert!(c.close_window(w));
        // **关闭后：预览必须报错**
        assert!(matches!(c.preview(w), Err(PreviewError::Closed)));
        assert!(!c.is_alive(w));
        // 越界 id 与「已关闭」是两个不同的错
        assert!(matches!(c.preview(999), Err(PreviewError::NoSuchWindow)));
    }

    /// **从未 commit 的窗口也不能预览**。
    #[test]
    fn uncommitted_window_has_no_preview() {
        let mut c = Compositor::new(0xFF00_0000);
        let w = c.add_window(rect(0, 0, 4, 4)).unwrap();
        assert!(matches!(c.preview(w), Err(PreviewError::Closed)));
    }


    // ---- **ADR-545：缩放预览** ----

    /// **2×2 源 → 4×4 目标**：每个源像素应该被放大成 2×2。
    ///
    /// 手算：`src_x = x * 2 / 4`，所以 x=0,1 → 0；x=2,3 → 1。
    #[test]
    fn preview_scaled_upscales_by_nearest() {
        static PIX: [u32; 4] = [1, 2, 3, 4];   // 2×2: (0,0)=1 (1,0)=2 (0,1)=3 (1,1)=4
        let mut c = Compositor::new(0xFF00_0000);
        let w = c.add_window(rect(0, 0, 2, 2)).unwrap();
        assert!(c.commit(w, Surface { pixels: &PIX, stride: 2, opaque: true }));

        let mut dst = [0u32; 16];
        assert!(c.preview_scaled(w, &mut dst, 4, 4).is_ok());

        // 每个源像素被放大成 2×2
        assert_eq!(dst[0], 1);
        assert_eq!(dst[1], 1);
        assert_eq!(dst[4], 1);
        assert_eq!(dst[5], 1);
        // 右上角是源 (1,0) = 2
        assert_eq!(dst[2], 2);
        assert_eq!(dst[3], 2);
        // 左下角是源 (0,1) = 3
        assert_eq!(dst[8], 3);
        // 右下角是源 (1,1) = 4
        assert_eq!(dst[15], 4);
    }

    /// **缩小**：4×4 源 → 2×2 目标（取每 2 个取一个）。
    #[test]
    fn preview_scaled_downscales() {
        let mut src = [0u32; 16];
        let mut i = 0usize;
        while i < 16 {
            src[i] = (i as u32) + 1;
            i += 1;
        }
        // `commit` 要 `'static`，所以用 Box::leak 换一份。
        let leaked: &'static [u32] = Box::leak(src.to_vec().into_boxed_slice());
        let mut c = Compositor::new(0xFF00_0000);
        let w = c.add_window(rect(0, 0, 4, 4)).unwrap();
        assert!(c.commit(w, Surface { pixels: leaked, stride: 4, opaque: true }));

        let mut dst = [0u32; 4];
        assert!(c.preview_scaled(w, &mut dst, 2, 2).is_ok());
        // src_x = x*4/2 = 0,2; src_y 同 ⇒ dst[0]=src[0]=1, dst[1]=src[2]=3
        assert_eq!(dst[0], 1);
        assert_eq!(dst[1], 3);
        assert_eq!(dst[2], 9);
        assert_eq!(dst[3], 11);
    }

    /// **缓存不够 ⇒ 报错，不部分写入**。
    #[test]
    fn preview_scaled_rejects_small_buffer() {
        static PIX: [u32; 4] = [1, 2, 3, 4];
        let mut c = Compositor::new(0xFF00_0000);
        let w = c.add_window(rect(0, 0, 2, 2)).unwrap();
        assert!(c.commit(w, Surface { pixels: &PIX, stride: 2, opaque: true }));
        let mut small = [0u32; 3];   // 4×4 需要 16
        assert!(matches!(c.preview_scaled(w, &mut small, 4, 4), Err(PreviewError::BufferSmall)));
        // 一个字都没写
        assert_eq!(small, [0u32; 3]);
        // 宽或高为 0
        let mut dst = [0u32; 4];
        assert!(matches!(c.preview_scaled(w, &mut dst, 0, 2), Err(PreviewError::BadTarget)));
        // 已关闭的窗口
        assert!(c.close_window(w));
        let mut dst2 = [0u32; 4];
        assert!(matches!(c.preview_scaled(w, &mut dst2, 2, 2), Err(PreviewError::Closed)));
    }


    // ---- **ADR-547：被遮挡窗口的预览也是对的（G9）** ----

    /// **被遮挡的窗口，预览取的是它自己的帧。**
    ///
    /// ## 它咬什么
    ///
    /// 如果预览也走合成路径，那么被遮挡的窗口只能拿到**被遮住之后的那部分**
    /// —— Dock 里就会出现一个缺角的预览图。
    ///
    /// **本片验的就是「它取的是自己的帧，不受遮挡影响」。**
    #[test]
    fn occluded_window_preview_is_its_own_frame() {
        static BOTTOM: [u32; 4] = [0xAAAA_AAAA; 4];
        static TOP: [u32; 4] = [0xBBBB_BBBB; 4];
        let mut c = Compositor::new(0xFF00_0000);
        // 两个完全重叠的 2×2 窗口：0 在下，1 在上
        let lo = c.add_window(rect(0, 0, 2, 2)).unwrap();
        let hi = c.add_window(rect(0, 0, 2, 2)).unwrap();
        assert!(c.commit(lo, Surface { pixels: &BOTTOM, stride: 2, opaque: true }));
        assert!(c.commit(hi, Surface { pixels: &TOP, stride: 2, opaque: true }));

        // **底下那个被完全遮住了** —— 但它的预览还应该是它自己的像素
        let lo_prev = c.preview(lo).unwrap();
        assert_eq!(lo_prev.pixels[0], 0xAAAA_AAAA, "被遮挡窗口的预览应是它自己的帧");

        let hi_prev = c.preview(hi).unwrap();
        assert_eq!(hi_prev.pixels[0], 0xBBBB_BBBB);

        // 且缩放预览也不应混入上层
        let mut dst = [0u32; 4];
        assert!(c.preview_scaled(lo, &mut dst, 2, 2).is_ok());
        assert_eq!(dst[0], 0xAAAA_AAAA, "缩放预览也不能混入上层");
    }


    // ---- **ADR-549：Alt-Tab 切换器** ----

    /// **循环选择**：3 个窗口，Tab 三次应回到 0。
    #[test]
    fn alttab_cycles_through_windows() {
        let mut a = AltTab::new();
        a.open(3);
        assert!(a.is_active());
        assert_eq!(a.selected(), 0);
        a.advance(3);
        assert_eq!(a.selected(), 1);
        a.advance(3);
        assert_eq!(a.selected(), 2);
        a.advance(3);
        assert_eq!(a.selected(), 0, "Tab 应该循环");
    }

    /// **松开返回选中项，并退出激活**。
    #[test]
    fn alttab_close_returns_selection() {
        let mut a = AltTab::new();
        a.open(3);
        a.advance(3);
        assert_eq!(a.close(), Some(1));
        assert!(!a.is_active());
        // **未激活时再 close 是 None** —— 调用方据此判「不是切换」
        assert_eq!(a.close(), None);
    }

    /// **未激活时 advance 是 no-op**（否则单独按 Tab 会改选中）。
    #[test]
    fn alttab_advance_ignored_when_inactive() {
        let mut a = AltTab::new();
        a.advance(3);
        assert_eq!(a.selected(), 0);
        assert!(!a.is_active());
    }

    /// **重复 open 不把选中归零**（Alt 长按会产生多次按下消息）。
    #[test]
    fn alttab_open_is_idempotent() {
        let mut a = AltTab::new();
        a.open(3);
        a.advance(3);
        // 此时选中 1；再来一次 open 不能把它归零
        a.open(3);
        assert_eq!(a.selected(), 1, "重复 open 不应归零");
    }

    /// **空列表不激活**。
    #[test]
    fn alttab_empty_does_not_activate() {
        let mut a = AltTab::new();
        a.open(0);
        assert!(!a.is_active());
        assert_eq!(a.close(), None);
    }

    // ---- **ADR-548：窗口访问器** ----

    /// **`live_windows` 只返存活窗口，且从下到上**。
    #[test]
    fn live_windows_skips_closed() {
        static PX: [u32; 4] = [1, 2, 3, 4];
        let mut c = Compositor::new(0xFF00_0000);
        let a = c.add_window(rect(0, 0, 2, 2)).unwrap();
        let b = c.add_window(rect(10, 0, 2, 2)).unwrap();
        let d = c.add_window(rect(20, 0, 2, 2)).unwrap();
        assert!(c.commit(a, Surface { pixels: &PX, stride: 2, opaque: true }));
        assert!(c.commit(b, Surface { pixels: &PX, stride: 2, opaque: true }));
        assert!(c.commit(d, Surface { pixels: &PX, stride: 2, opaque: true }));

        let mut buf = [0usize; 8];
        assert_eq!(c.live_windows(&mut buf), 3);
        assert_eq!(&buf[..3], &[a, b, d]);

        // 关一个中间的
        assert!(c.close_window(b));
        assert_eq!(c.live_windows(&mut buf), 2);
        assert_eq!(&buf[..2], &[a, d], "已关闭的不能出现");

        // **dst 不够时只写能装下的**
        let mut small = [0usize; 1];
        assert_eq!(c.live_windows(&mut small), 1);
    }

    /// **`window_rect` 对已关闭窗口返 None**。
    #[test]
    fn window_rect_none_when_closed() {
        static PX: [u32; 4] = [1, 2, 3, 4];
        let mut c = Compositor::new(0xFF00_0000);
        let w = c.add_window(rect(5, 7, 2, 2)).unwrap();
        // 未 commit 时也不算存活
        assert_eq!(c.window_rect(w), None);
        assert!(c.commit(w, Surface { pixels: &PX, stride: 2, opaque: true }));
        let r = c.window_rect(w).unwrap();
        assert_eq!(r.origin.x.0, 5);
        assert_eq!(r.origin.y.0, 7);
        assert!(c.close_window(w));
        assert_eq!(c.window_rect(w), None);
        assert_eq!(c.window_rect(999), None);
    }


    // ---- **ADR-550：`raise` 会改变窗口 id** ----

    /// **本片验一个真实的陷阱：`raise` 移动数组元素，所以 id 会变。**
    ///
    /// 这一条**不是验功能，是验现状** —— 它把一个容易被忽略的行为固定下来，
    /// 以便 Alt-Tab 的接线代码知道要重新取列表。
    #[test]
    fn raise_moves_window_ids() {
        static PX: [u32; 4] = [1, 2, 3, 4];
        let mut c = Compositor::new(0xFF00_0000);
        let a = c.add_window(rect(0, 0, 2, 2)).unwrap();
        let b = c.add_window(rect(10, 0, 2, 2)).unwrap();
        let d = c.add_window(rect(20, 0, 2, 2)).unwrap();
        assert!(c.commit(a, Surface { pixels: &PX, stride: 2, opaque: true }));
        assert!(c.commit(b, Surface { pixels: &PX, stride: 2, opaque: true }));
        assert!(c.commit(d, Surface { pixels: &PX, stride: 2, opaque: true }));

        // 提上 a 之前：a 在 id 0，b 在 1，d 在 2
        assert_eq!(c.window_rect(a).unwrap().origin.x.0, 0);
        assert_eq!(c.window_rect(b).unwrap().origin.x.0, 10);
        assert_eq!(c.window_rect(d).unwrap().origin.x.0, 20);

        // **提上 a** —— 它被挪到最后
        assert!(c.raise(a));

        // **现在 id 0 是原来的 b（x=10），id 2 是原来的 a（x=0）**
        assert_eq!(c.window_rect(0).unwrap().origin.x.0, 10, "raise 后 id 0 已不是原来那个窗口");
        assert_eq!(c.window_rect(2).unwrap().origin.x.0, 0, "raise 后 a 在 id 2");

        // **这意味着：任何缓存过的 id 在 raise 后都不可信**
        let mut buf = [0usize; 8];
        let n = c.live_windows(&mut buf);
        assert_eq!(n, 3);
        // 新的列表里 id 仍是 0,1,2 —— 但它们指向的窗口已经换过了
        assert_eq!(&buf[..3], &[0, 1, 2]);
    }


    // ---- **ADR-551：稳定句柄** ----

    /// **句柄在 `raise` 后仍指向同一个窗口**（这是 ADR-550 那个陷阱的解）。
    ///
    /// ADR-550 实测：`raise` 后 `id` 指向的窗口变了。**本片验的是句柄不变**。
    #[test]
    fn handle_survives_raise() {
        static PX: [u32; 4] = [1, 2, 3, 4];
        let mut c = Compositor::new(0xFF00_0000);
        let a = c.add_window(rect(0, 0, 2, 2)).unwrap();
        let b = c.add_window(rect(10, 0, 2, 2)).unwrap();
        assert!(c.commit(a, Surface { pixels: &PX, stride: 2, opaque: true }));
        assert!(c.commit(b, Surface { pixels: &PX, stride: 2, opaque: true }));

        let ha = c.handle(a).unwrap();
        assert_ne!(ha, 0, "句柄 0 是哨兵");

        // **提上 a** —— id 会变
        assert!(c.raise(a));

        // **句柄不变：用它能找回 a（现在在 id 1）**
        let idx = c.find(ha).unwrap();
        assert_eq!(c.window_rect(idx).unwrap().origin.x.0, 0, "句柄应仍指向原来那个窗口");
        assert_ne!(idx, a, "它已不在原来的 id");
    }

    /// **关闭后句柄不能再找到任何东西**（也不会静默地指向新窗口）。
    #[test]
    fn handle_not_reused_after_close() {
        static PX: [u32; 4] = [1, 2, 3, 4];
        let mut c = Compositor::new(0xFF00_0000);
        let a = c.add_window(rect(0, 0, 2, 2)).unwrap();
        assert!(c.commit(a, Surface { pixels: &PX, stride: 2, opaque: true }));
        let ha = c.handle(a).unwrap();
        assert!(c.find(ha).is_some());

        assert!(c.close_window(a));
        assert_eq!(c.find(ha), None, "关闭后旧句柄必须找不到");

        // **新窗口要拿到不同的句柄**
        let b = c.add_window(rect(0, 0, 2, 2)).unwrap();
        let hb = c.handle(b).unwrap();
        assert_ne!(ha, hb, "句柄不能复用");
        // 而且用旧句柄仍然找不到
        assert_eq!(c.find(ha), None);
    }

    /// **句柄 0 不是任何窗口**（哨兵）。
    #[test]
    fn handle_zero_is_never_a_window() {
        let c = Compositor::new(0xFF00_0000);
        assert_eq!(c.find(0), None);
    }


    // ---- **ADR-556：等比适配预览** ----

    /// **宽度先到边**：100×50 的源，max 40×100 ⇒ 按宽缩到 40×20。
    #[test]
    fn preview_fit_width_limited() {
        static PX: [u32; 100 * 50] = [1u32; 100 * 50];
        let mut c = Compositor::new(0xFF00_0000);
        let w = c.add_window(rect(0, 0, 100, 50)).unwrap();
        assert!(c.commit(w, Surface { pixels: &PX, stride: 100, opaque: true }));
        let mut dst = [0u32; 100 * 100];
        // max 40×100：按宽 40/100 = 0.4，高 50*0.4 = 20 ≤ 100 ✓
        let (dw, dh) = c.preview_fit(w, &mut dst, 40, 100).unwrap();
        assert_eq!((dw, dh), (40, 20), "应按宽缩到 40x20");
    }

    /// **高度先到边**：100×50 的源，max 1000×10 ⇒ 按高缩到 20×10。
    #[test]
    fn preview_fit_height_limited() {
        static PX: [u32; 100 * 50] = [1u32; 100 * 50];
        let mut c = Compositor::new(0xFF00_0000);
        let w = c.add_window(rect(0, 0, 100, 50)).unwrap();
        assert!(c.commit(w, Surface { pixels: &PX, stride: 100, opaque: true }));
        let mut dst = [0u32; 100 * 100];
        // max 1000×10：高 10/50 = 0.2，宽 100*0.2 = 20
        let (dw, dh) = c.preview_fit(w, &mut dst, 1000, 10).unwrap();
        assert_eq!((dw, dh), (20, 10), "应按高缩到 20x10");
    }

    /// **不放大**：64×64 的源，max 200×200 ⇒ **仍是 64×64**。
    ///
    /// 这一条是本片最重要的判据 —— 没它的话，一个小窗口会被拉大到模糊。
    #[test]
    fn preview_fit_never_enlarges() {
        static PX: [u32; 64 * 64] = [1u32; 64 * 64];
        let mut c = Compositor::new(0xFF00_0000);
        let w = c.add_window(rect(0, 0, 64, 64)).unwrap();
        assert!(c.commit(w, Surface { pixels: &PX, stride: 64, opaque: true }));
        let mut dst = [0u32; 200 * 200];
        let (dw, dh) = c.preview_fit(w, &mut dst, 200, 200).unwrap();
        assert_eq!((dw, dh), (64, 64), "不能把小窗口放大");
    }

    /// **比例不变**：宽高比在缩放前后应一致（容差 1 像素）。
    #[test]
    fn preview_fit_keeps_aspect() {
        static PX: [u32; 320 * 240] = [1u32; 320 * 240];
        let mut c = Compositor::new(0xFF00_0000);
        let w = c.add_window(rect(0, 0, 320, 240)).unwrap();
        assert!(c.commit(w, Surface { pixels: &PX, stride: 320, opaque: true }));
        let mut dst = [0u32; 320 * 240];
        let (dw, dh) = c.preview_fit(w, &mut dst, 64, 64).unwrap();
        // 320/240 = 4/3；缩到 64 宽 ⇒ 高 = 240*64/320 = 48
        assert_eq!((dw, dh), (64, 48), "宽高比应保持 4:3");
        assert_eq!(dw as u32 * 240, dh as u32 * 320, "交叉乘应相等");
    }

    /// **已关闭窗口返 Closed**。
    #[test]
    fn preview_fit_closed_errors() {
        static PX: [u32; 4] = [1; 4];
        let mut c = Compositor::new(0xFF00_0000);
        let w = c.add_window(rect(0, 0, 2, 2)).unwrap();
        assert!(c.commit(w, Surface { pixels: &PX, stride: 2, opaque: true }));
        assert!(c.close_window(w));
        let mut dst = [0u32; 16];
        assert!(matches!(c.preview_fit(w, &mut dst, 4, 4), Err(PreviewError::Closed)));
        // 宽或高为 0
        let mut c2 = Compositor::new(0xFF00_0000);
        let w2 = c2.add_window(rect(0, 0, 2, 2)).unwrap();
        assert!(c2.commit(w2, Surface { pixels: &PX, stride: 2, opaque: true }));
        let mut d2 = [0u32; 4];
        assert!(matches!(c2.preview_fit(w2, &mut d2, 0, 4), Err(PreviewError::BadTarget)));
    }

}
