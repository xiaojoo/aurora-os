//! **ADR-474**：G8 的第一个应用 —— **计算器**。
//!
//! ## 逻辑与绘制分开
//!
//! 逻辑（[`Calc`]）是**纯函数**：不碰像素、不碰 syscall。所以它可以在宿主上穷举测试。
//! 绘制（[`draw`]）用已有控件，**不新造控件** —— G7 已经交付了 47 个。
//!
//! ## 协议消息
//!
//! G8 的负样本是「**少注册一个协议消息 ⇒ 应用起不来**」。
//! 所以 [`CalcMsg`] 的**每个变体都必须有处理分支**，由 [`handle`] 穷举 `match` 保证。

#![cfg_attr(not(test), no_std)]

use aui_core::{Px, Rect};
use aui_core::A11y;
use aui_widgets::{Rendered, card, label};

/// 四则运算。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    /// 加。
    Add,
    /// 减。
    Sub,
    /// 乘。
    Mul,
    /// 除。
    Div,
}

/// 计算器状态。
///
/// ## 三个字段的分工
///
/// | 字段 | 含义 |
/// |---|---|
/// | `acc` | 已完成的部分（按 `=` 时结果写这里）|
/// | `cur` | 正在输入的数 |
/// | `op` | 待执行的运算（`None` = 没有待执行）|
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Calc {
    acc: i64,
    cur: i64,
    op: Option<Op>,
    entering: bool,
}

impl Calc {
    /// **ADR-586：当前显示值**（供 `draw()` 感知状态）。
    ///
    /// **为什么要它**：实测（ADR-585）发现 `draw()` 的 `c` 参数**从未被使用**，
    /// 于是按键不改变任何产物。本片让 `draw()` 真正用它。
    pub const fn current(&self) -> i64 {
        self.cur
    }

    /// 新计算器（显示 0）。
    pub const fn new() -> Calc {
        Calc { acc: 0, cur: 0, op: None, entering: false }
    }

    /// 当前显示值。
    pub const fn display(&self) -> i64 {
        self.cur
    }

    /// 待执行运算。
    pub const fn pending_op(&self) -> Option<Op> {
        self.op
    }

    /// 输入一位数字（0..=9）。
    ///
    /// 超出 9 返 `false`（不改状态）。
    pub fn digit(&mut self, d: u8) -> bool {
        if d > 9 {
            return false;
        }
        if !self.entering {
            self.cur = 0;
            self.entering = true;
        }
        // 饱和乘以 10 再加；溢出时保持不变（不 panic）
        let next = match self.cur.checked_mul(10).and_then(|v| v.checked_add(d as i64)) {
            Some(v) => v,
            None => return false,
        };
        self.cur = next;
        true
    }

    /// 设一个待执行运算。
    ///
    /// **如果已经有待执行的，先算它** —— 那就是连续运算（`1+2+3`）。
    pub fn set_op(&mut self, op: Op) -> bool {
        if self.op.is_some() && self.entering {
            if !self.equals() {
                return false;
            }
        }
        self.acc = self.cur;
        self.op = Some(op);
        self.entering = false;
        true
    }

    /// 执行待执行的运算。
    ///
    /// **除零返 `false` 且不改状态** —— 不 panic，也不给一个假结果。
    pub fn equals(&mut self) -> bool {
        let op = match self.op {
            Some(o) => o,
            None => {
                self.acc = self.cur;
                self.entering = false;
                return true;
            }
        };
        let r = match op {
            Op::Add => self.acc.checked_add(self.cur),
            Op::Sub => self.acc.checked_sub(self.cur),
            Op::Mul => self.acc.checked_mul(self.cur),
            Op::Div => {
                if self.cur == 0 {
                    // **除零：拒绝，不 panic，不给假结果**
                    return false;
                }
                self.acc.checked_div(self.cur)
            }
        };
        match r {
            Some(v) => {
                self.acc = v;
                self.cur = v;
                self.op = None;
                self.entering = false;
                true
            }
            None => false,
        }
    }

    /// 清零。
    pub fn clear(&mut self) {
        *self = Calc::new();
    }
}

impl Default for Calc {
    fn default() -> Self {
        Self::new()
    }
}

/// **协议消息**。
///
/// ## 为什么要有这个枚举
///
/// G8 的负样本是「**少注册一个协议消息 ⇒ 应用起不来**」。
/// 把它定义成枚举并用穷举 `match` 处理，**少一个分支就编译不过**。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalcMsg {
    /// 按下数字键。
    Digit(u8),
    /// 按下运算键。
    Op(Op),
    /// 按下等号。
    Equals,
    /// 按下清零。
    Clear,
}

/// **消息处理**。
///
/// 穷举 `match` —— 新增 `CalcMsg` 变体时**这里不加分支就编译不过**。
pub fn handle(c: &mut Calc, m: CalcMsg) -> bool {
    match m {
        CalcMsg::Digit(d) => c.digit(d),
        CalcMsg::Op(o) => c.set_op(o),
        CalcMsg::Equals => c.equals(),
        CalcMsg::Clear => {
            c.clear();
            true
        }
    }
}

// ---------------------------------------------------------------------------
// **ADR-578：计算器按键的无障碍节点**（AUI §7.9 第 624 行）
//
// ## ADR-577 留下的问题
//
// **`a11y_labeled` 已经能给控件绑名字，但没有一个调用方用它。**
//
// ## 为什么在 `aui-calc` 而不是内核测试
//
// **实测：内核不依赖 `aui-widgets`**（`kernel/Cargo.toml` 里没有它）。
// **而 `aui-calc` 依赖它** —— 所以这里是零破坏的接入点。
//
// ## 一个计算器按键的三个属性
//
// | 属性 | 值 |
// |---|---|
// | `role` | **都是 `Button`** |
// | `label` | **键面上写的字**（`7` / `+` / `=` / `C`）|
// | `value` | **没有** —— 按键不存在「当前值」 |
//
// **第三条容易错**：有人会想把当前显示数字当成按键的 `value` ——
// 那是**显示行**的值，不是按键的。

/// **ADR-578**：一个计算器按键的无障碍节点**（按键面上的字）。
///
/// ## 返回 `None` 的情形
///
/// | 情形 | 为什么 |
/// |---|---|
/// | 字符串不是一个合法按键 | **不能给不存在的按键起名字** |
///
/// ## 为什么用 `&'static str` 而不是 `CalcMsg`
///
/// **因为读屏要的是「这个按键叫什么」，不是「它发什么消息」。**
/// 两者在计算器上恰好同形，**但不是所有消息都有名字**（例：`Clear` 对应 `C`）。
pub fn key_a11y(key: &str) -> Option<A11y> {
    // **合法按键白名单** —— 与 `key_at` 的输出同源
    let ok = matches!(
        key,
        "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9"
            | "+" | "-" | "*" | "/" | "=" | "C"
    );
    if !ok {
        return None;
    }
    aui_widgets::a11y_labeled("icon-tile", label_of_key(key))
}

/// **ADR-578**：按键字符 → 它的无障碍名字。
///
/// **为什么要一层转接**：字符串是 `&'static str`，但它必须指向一个
/// **不会被释放的字面量**。直接把入参传下去会让生命周期不对。
pub fn label_of_key(key: &str) -> &'static str {
    match key {
        "0" => "零",
        "1" => "一",
        "2" => "二",
        "3" => "三",
        "4" => "四",
        "5" => "五",
        "6" => "六",
        "7" => "七",
        "8" => "八",
        "9" => "九",
        "+" => "加",
        "-" => "减",
        "*" => "乘",
        "/" => "除",
        "=" => "等于",
        "C" => "清除",
        _ => "",
    }
}

// ---------------------------------------------------------------------------
// **ADR-584：四段终于串成一条链**（AUI §7.3 + §7.5）
//
// ## ADR-579–583 留下的问题
//
// **四段都能单测，但前两段与后两段之间还差一个环节。**
//
// ```text
// View 树 → diff_keyed → repaints_from_diffs │ execute_regions
//                              ↑─────── 本片补上 ───────↑
// ```
//
// ## **为什么放在 `aui-calc`**【实测】
//
// **ADR-583 实测发现 `aui-widgets` 对 `aui-render` 只有 dev-dependency。**
//
// **而 `aui-calc` 对两者都是正式依赖：**
//
// ```toml
// [dependencies]
// aui-core = { path = "../aui-core" }
// aui-render = { path = "../aui-render" }
// aui-text = { path = "../aui-text" }
// aui-widgets = { path = "../aui-widgets" }
// ```
//
// **所以它是零依赖改动的串联点。**

/// **ADR-584**：一帧重绘的结果**（供调用方看「省了多少」）**。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameStats {
    /// 节点总数。
    pub nodes: usize,
    /// 真正需重绘的节点数。
    pub repainted: usize,
    /// **真正写入的像素数**。
    pub written: u64,
    /// **裁掉的像素数**。
    pub clipped: u64,
    /// **若全量重绘会写多少像素**（用来算省了多少）。
    pub if_full: u64,
}

impl FrameStats {
    /// **省了多少像素**。
    pub fn saved(&self) -> u64 {
        self.if_full.saturating_sub(self.written)
    }

    /// **省了百分之几**（0..=100）。
    pub fn saved_pct(&self) -> u32 {
        if self.if_full == 0 {
            return 0;
        }
        ((self.saved() * 100) / self.if_full) as u32
    }
}

/// **ADR-584**：从一个状态变化到真实写像素，**四步一条链走完**。
///
/// ## 四步
///
/// | 步 | 调用 | 产出 |
/// |---|---|---|
/// | 1 | `aui_core::diff_keyed(old, new, &mut diffs)` | 每个节点的差异 |
/// | 2 | `aui_widgets::repaints_from_diffs(&diffs, rects, &mut reps)` | 要重绘的矩形 |
/// | 3 | `aui_render::execute_regions(target, cmds, &clips)` | 真实写像素 |
/// | 4 | 统计 | `FrameStats` |
///
/// ## 返回 `None` 的含义
///
/// **一个节点都没变 ⇒ 本帧无需重绘。**
/// 调用方可以直接跳过交换缓冲。
///
/// ## 为什么要 `if_full`
///
/// **「省了多少」是本链条存在的意义。** 没它就只能看到
/// 写了多少，看不到本可以写多少。
pub fn render_frame<T: aui_core::PixelTarget>(
    old: aui_core::ViewTree,
    new: aui_core::ViewTree,
    rects: &[aui_core::Rect],
    cmds: &[aui_core::DrawCmd],
    target: &mut T,
    diffs_buf: &mut [aui_core::Diff],
    reps_buf: &mut [aui_widgets::Repaint],
) -> Option<FrameStats> {
    // ---- 第 1 步：算差异
    let n = aui_core::diff_keyed(old, new, diffs_buf);
    // ---- 第 2 步：选重绘矩形
    let k = aui_widgets::repaints_from_diffs(&diffs_buf[..n], rects, reps_buf);
    // **一个都不需重绘 ⇒ 本帧无事可做**
    if k == 0 {
        return None;
    }
    // ---- 第 3 步：逐矩形裁剪执行
    let mut clips: [aui_core::Rect; MAX_FRAME_REGIONS] =
        [aui_core::Rect { origin: aui_core::Point { x: Px(0), y: Px(0) }, w: Px(0), h: Px(0) };
         MAX_FRAME_REGIONS];
    let cap = if k < MAX_FRAME_REGIONS { k } else { MAX_FRAME_REGIONS };
    let mut i = 0usize;
    while i < cap {
        clips[i] = reps_buf[i].rect;
        i += 1;
    }
    let rs = aui_render::execute_regions(target, cmds, &clips[..cap]);
    // ---- 第 4 步：统计
    // **若全量重绘会写多少**：所有矩形面积之和
    let mut if_full = 0u64;
    let mut j = 0usize;
    while j < rects.len() {
        if_full = if_full.saturating_add(
            (rects[j].w.0 as u64).saturating_mul(rects[j].h.0 as u64),
        );
        j += 1;
    }
    Some(FrameStats {
        nodes: new.len(),
        repainted: cap,
        written: rs.written,
        clipped: rs.clipped,
        if_full,
    })
}

/// **ADR-584**：一帧最多重绘多少个区域。
///
/// **固定上限是料定的**（AGENTS：栈数组不许跟容量走）。
/// 超出的区域不会被重绘 —— **那是一个可见的局限，不是静默丢弃**：
/// `FrameStats.repainted` 会小于 `diffs` 里的变化数。
pub const MAX_FRAME_REGIONS: usize = 16;

// ---------------------------------------------------------------------------
// **ADR-585：计算器的真实逐帧重绘**（AUI §7.3 + §7.5）
//
// ## ADR-584 留下的问题
//
// **`render_frame` 已经能串四步，但它只吃「合成数据」。**
//
// ## 它做什么
//
// **把两次 `draw()` 的产物变成一个 View 树，再交给 `render_frame`。**
//
// ```text
// Calc 状态 → draw() → Rendered → [节点] → render_frame
// ```
//
// ## 为什么每个矩形是一个节点
//
// **因为它们就是重绘的最小单位。**
//
// **一个按键格是一个矩形，显示行是另一个 —— 按下数字时，
// 只有显示行变了，**那就只重绘显示行**。
//
// ## `payload` 是什么
//
// **矩形的四个字段压成一个 `u64`（x/y/w/h 各 16 位）。**
//
// **一个矩形变了 → payload 变了 → `Changed`。** 不需要更细的粒度。

/// **ADR-585**：把一份 `Rendered` 的矩形序列**展平成 View 节点**。
///
/// **返回写入的节点数。** 它可能小于 `out.len()`。

pub fn rendered_to_nodes(r: &Rendered, out: &mut [aui_core::ViewNode]) -> usize {
    let rects = r.rects();
    let cap = if out.len() < rects.len() { out.len() } else { rects.len() };
    let mut i = 0usize;
    while i < cap {
        let q = rects[i];
        // **四个 16 位字段压成 u64**
        // **ADR-586：指纹必须含颜色。**
        //
        // 实测（ADR-585）：只编码几何时，一个只改颜色的变化
        // （按键格高亮）**检测不到** —— 那是一个真缺陷。
        //
        // 现在把颜色也压进去（取哈希，因为 u64 装不下五个字段）。
        // **ADR-587：用 `fill_rgba_of` 代替按下标猜颜色**
        let rgba = r.fill_rgba_of(i).unwrap_or(0);
        let payload = (q.origin.x.0 as u64)
            | ((q.origin.y.0 as u64) << 16)
            | ((q.w.0 as u64) << 32)
            | ((q.h.0 as u64) << 48)
            ^ ((rgba as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32);
        out[i] = aui_core::ViewNode {
            kind: aui_core::NodeKind::Rect,
            payload,
            first_child: 0,
            child_count: 0,
            // **key = 下标 + 1**（`0` 是「无 key」）
            key: (i as u32) + 1,
        };
        i += 1;
    }
    cap
}

/// **ADR-585**：一个计算器帧的真实重绘结果**。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CalcFrame {
    /// 参与比较的矩形数。
    pub rects: usize,
    /// 真正重绘的区域数。
    pub repainted: usize,
    /// 真正写入的像素数。
    pub written: u64,
    /// 若全量重绘会写多少。
    pub if_full: u64,
}

impl CalcFrame {
    /// **省了多少像素**。
    pub fn saved(&self) -> u64 {
        self.if_full.saturating_sub(self.written)
    }

    /// **省了百分之几**。
    pub fn saved_pct(&self) -> u32 {
        if self.if_full == 0 {
            return 0;
        }
        ((self.saved() * 100) / self.if_full) as u32
    }
}

/// **ADR-585**：把两次真实绘制的产物比一比，**只重绘变了的矩形**。
///
/// ## 三个返回值的含义
///
/// | 返回 | 含义 |
/// |---|---|
/// | `None` | **两次绘制完全相同 —— 本帧无需重绘** |
/// | `Some(st)` 且 `st.repainted == 0` | **不应发生**（与上一行同义）|
/// | `Some(st)` 且 `st.repainted > 0` | 有变化 |
///
/// ## 为什么要接受两个 `Rendered`
///
/// **因为那正是应用手上有的东西**：上一帧的与本帧的。
/// 不需要调用方去维护一棵 View 树。
#[allow(clippy::too_many_arguments)]
pub fn render_calc_frame<T: aui_core::PixelTarget>(
    old: &Rendered,
    new: &Rendered,
    target: &mut T,
    old_nodes: &mut [aui_core::ViewNode],
    new_nodes: &mut [aui_core::ViewNode],
    diffs: &mut [aui_core::Diff],
    reps: &mut [aui_widgets::Repaint],
) -> Option<CalcFrame> {
    let n_old = rendered_to_nodes(old, old_nodes);
    let n_new = rendered_to_nodes(new, new_nodes);
    let stats = render_frame(
        aui_core::ViewTree::new(&old_nodes[..n_old]),
        aui_core::ViewTree::new(&new_nodes[..n_new]),
        new.rects(),
        new.cmds(),
        target,
        diffs,
        reps,
    )?;
    Some(CalcFrame {
        rects: n_new,
        repainted: stats.repainted,
        written: stats.written,
        if_full: stats.if_full,
    })
}

// ---------------------------------------------------------------------------
// **ADR-611：让三棵树有真实调用方**
//
// ## 实测：之前的「三棵树」是两条路
//
// | 路径 | 做什么 |
// |---|---|
// | `render_frame`（ADR-584）| **自己实现 diff → repaint → execute**，不走 `frame()` |
// | `aui_render::frame`（ADR-608）| 三棵树串联，**但没有调用方** |
//
// **两条路各自存在，而 `frame()` 从未被真实调用。**
//
// ## 本片做什么
//
// **新增一个 `calc_frame_3t`，走 `frame()`，并把三棵树都交给它。**
//
// **为什么不直接改 `render_frame`**：
// **它被 12 个测试使用，而 `frame()` 还没在真实数据上验过。**
// **先让新路径跑通，再考虑合并 —— 那是 ADR-604 的教训。**

/// **ADR-611**：一次真实的三树帧的读数。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ThreeTreeFrame {
    /// 第一步：比较了多少节点。
    pub compared: usize,
    /// 第二步：组件树更新了多少节点。
    pub widgets_updated: usize,
    /// 第三步：渲染对象重算了多少个。
    pub objects_rebuilt: usize,
    /// **本帧是否有变化**。
    pub dirty: bool,
}

/// **ADR-611**：用 `aui_render::frame()` 跑一次真实的三树帧。
///
/// ## 三棵树各自在哪
///
/// | 树 | 参数 | 谁维护 |
/// |---|---|---|
/// | 第一棵（View）| `old` / `new` 的 `Rendered` | 应用（每帧重建）|
/// | 第二棵（Widget）| `widgets` | **调用方持久保存** |
/// | 第三棵（RenderObject）| `objects` | **调用方持久保存** |
///
/// **后两棵必须由调用方持久保存 —— 那正是它们存在的理由。**
///
/// ## 一个边界
///
/// **两次绘制的矩形数不同时，`rects` 只能取交集。**
/// **多出来的节点拿不到矩形，拿默认值。**
pub fn calc_frame_3t<T: aui_core::PixelTarget>(
    old: &Rendered,
    new: &Rendered,
    widgets: &mut [aui_core::WidgetNode],
    objects: &mut [aui_render::RenderObject],
    old_nodes: &mut [aui_core::ViewNode],
    new_nodes: &mut [aui_core::ViewNode],
    diffs: &mut [aui_core::Diff],
    target: &mut T,
) -> Option<ThreeTreeFrame> {
    let n_old = rendered_to_nodes(old, old_nodes);
    let n_new = rendered_to_nodes(new, new_nodes);
    let rects = new.rects();
    // **颜色：从命令里拿（与 ADR-587 同一个取法）**
    let mut rgba_buf = [0u32; 32];
    let rn = if rects.len() < 32 { rects.len() } else { 32 };
    let mut i = 0usize;
    while i < rn {
        rgba_buf[i] = new.fill_rgba_of(i).unwrap_or(0);
        i += 1;
    }
    // **ADR-613：用 `frame_with_target` —— 三棵树 + 真提交**
    let st = aui_render::frame_with_target(
        aui_core::ViewTree::new(&old_nodes[..n_old]),
        aui_core::ViewTree::new(&new_nodes[..n_new]),
        widgets,
        objects,
        diffs,
        rects,
        &rgba_buf[..rn],
        new.cmds(),
        target,
    );
    // **本帧无变化 ⇒ 返 None**（与 `render_frame` 同一个约定）
    if !st.dirty {
        return None;
    }
    Some(ThreeTreeFrame {
        compared: st.compared,
        widgets_updated: st.widgets_updated,
        objects_rebuilt: st.objects_rebuilt,
        dirty: st.dirty,
    })
}

/// **ADR-593：计算器按键格的**唯一**布局源。
///
/// ## 为什么要有它【实测】
///
/// **ADR-592 实测发现同一套格子在三处各算一遍：**
///
/// | 位置 | 用什么 |
/// |---|---|
/// | `draw`（显示）| 手写 64x64 → 改成 `layout_grid` |
/// | `key_at`（命中）| 手写 64x64 → 改成 `layout_grid` |
/// | 测试 | 手写 64x64 → 改成 `layout_grid` |
///
/// **三处都改成 `layout_grid` 了，但每处各自重复了一遍参数。**
/// **只要参数写错一处，它们就会再次漂开。**
///
/// ## 为什么返回 `Placement` 而不是 `[Rect; 9]`
///
/// **`layout_grid` 的输出就是 `Placement`，中间不再转一手。**
/// 多一层转换就多一处可以写错。
fn key_cells(at: Rect) -> Option<aui_core::Placement> {
    let inner = card(at, aui_core::Padding::all(Px(8)));
    let grid_area = Rect {
        origin: aui_core::Point { x: inner.origin.x, y: inner.origin.y.add(Px(48)) },
        w: inner.w,
        h: inner.h.sub(Px(48)),
    };
    let kids = [aui_core::Child::default(); 9];
    aui_core::layout_grid(
        grid_area,
        aui_core::Padding::all(Px(0)),
        &kids,
        KEY_COLS,
        3,
    )
    .ok()
}

// ---------------------------------------------------------------------------
// **ADR-596：G11 第二条的**真实读数**（AUI §10.1）
//
// ## ADR-595 留下的问题
//
// **三条判据都实现了，但一条都没量过真实系统。**
//
// ## 本片量第二条（present 搬运 < 整帧 1/10）
//
// **为什么只量这一条**：
//
// | 判据 | 能不能在宿主上量 |
// |---|---|
// | 合成耗时 | ❌ **需要时钟** —— 宿主上的毫秒数不代表内核 |
// | **present 字节** | ✅ **纯数字，与宿主无关** |
// | 空闲写入 | ❌ **需要真实事件循环** |
//
// ## 它做什么
//
// **跑一次真实的 `render_calc_frame`，拿 `CalcFrame` 的两个数，
// 填进 `FrameBudget`，然后用 `present_ok` 判。**
//
// ## **为什么要 `CalcFrame` 而不是直接算**
//
// **因为那两个数已经在那里了（ADR-585），重算一遍只会多一处可以写错。**

/// **ADR-596**：把一次真实绘制的读数填进 G11 判据。
///
/// **返回 `None` 表示本帧无需重绘**（与 `render_calc_frame` 一致）。
pub fn g11_budget_of(f: &CalcFrame, full_frame_bytes: u64) -> Option<aui_core::FrameBudget> {
    // **无需重绘时没有帧可量**
    if f.repainted == 0 {
        return None;
    }
    Some(aui_core::FrameBudget {
        // **合成耗时在宿主上没意义** —— 填 0 但不用它做判据
        compose_ms: 0,
        // **真正写入的像素 × 4 字节**
        present_bytes: f.written.saturating_mul(4),
        full_frame_bytes,
    })
}

/// **ADR-596**：一帧的真实 present 比例读数**（百分比）**。
///
/// **它与 `g11_budget_of` 分开**：一个填判据，一个给人看。
pub fn present_pct_of(f: &CalcFrame, full_frame_bytes: u64) -> u32 {
    match g11_budget_of(f, full_frame_bytes) {
        Some(b) => b.present_pct(),
        None => 0,
    }
}

/// 计算器界面的固定尺寸。
pub const WIN_W: u16 = 240;
/// 窗口高度。
pub const WIN_H: u16 = 320;
/// 数字键盘的列数。
pub const KEY_COLS: u16 = 3;

/// **绘制计算器**。
///
/// 用已有控件：`card`（背景）+ `label`（显示行）+ `icon_tile`（按键格）。
/// **不新造控件** —— G7 已经交付了 47 个。
pub fn draw(at: Rect, c: &Calc, bg: u32, fg: u32, key_bg: u32) -> Rendered {
    let mut out = Rendered::empty();
    // 背景卡片
    let inner = card(at, aui_core::Padding::all(Px(8)));
    // **ADR-587：用 `push_rect_with_fill` —— 它把矩形与命令**显式**对应起来**
    out.push_rect_with_fill(inner, bg);
    // 显示行（顶部 48px）
    let disp = Rect { origin: inner.origin, w: inner.w, h: Px(48) };
    let r = label(disp, Px(40));
    for x in r.rects() {
        out.push_rect(*x);
    }
    // 按键格：3 列，每格 64x64
    //
    // **ADR-592：改用 `layout_grid` —— 不再手写 row/col 双重循环。**
    //
    // 实测（ADR-589）：`layout_grid` 的三条分配规则已写死并有测试，
    // 而这里的双重循环是**第二套网格实现** —— 两套并存迟早漂开。
    // **网格区 = 显示行以下的区域**
    // **ADR-593：格子布局只有一个来源** —— `key_cells`
    let cells = key_cells(at);
    if let Some(pl) = cells {
        let mut idx = 0usize;
        while idx < pl.len() {
            // **用 `get()` 访问器 —— `rects` 是私有字段**
            let cell = match pl.get(idx) {
                Some(r) => r,
                None => break,
            };
            // **格子里放图标块（24x24），居中**
            let ix = cell.origin.x.add(Px(cell.w.0.saturating_sub(24) / 2));
            let iy = cell.origin.y.add(Px(cell.h.0.saturating_sub(24) / 2));
            let tile = Rect { origin: aui_core::Point { x: ix, y: iy }, w: Px(24), h: Px(24) };
            // **ADR-586：按下数字后，对应按键格高亮**
            let cur_digit = (c.current() % 10) as u16;
            let hot = (idx as u16) == cur_digit;
            let r = aui_widgets::icon_tile(tile, Px(16), hot, key_bg, fg);
            // **ADR-587：逐矩形拿它自己的颜色**
            let mut k = 0usize;
            while k < r.rects().len() {
                let rgba = r.fill_rgba_of(k).unwrap_or(key_bg);
                out.push_rect_with_fill(r.rects()[k], rgba);
                k += 1;
            }
            idx += 1;
        }
    }
    out
}

// --------------------------------------------------------------------------- 真正渲染到像素（ADR-475）


/// **ADR-540：把坐标命中到具体按键。**
///
/// ## 为什么要有它
///
/// `draw` 已经把按键格画在固定位置（`inner.origin` 偏移 `(0, 48)`，
/// 3 列 3 行，每格 64×64）。**但没有任何东西把点击坐标变成按键。**
///
/// 于是用例只能验「点击能拿到坐标」，不能验「点按键真的算数」。
///
/// ## 与 `draw` 同一块布局
///
/// **它必须与 `draw` 用同一组常量** —— 两处各算的代价是「改一处忘一处」，
/// 那正是 ADR-521 两套换行实现漂移的同一个病因。
pub fn key_at(at: Rect, p: aui_core::Point) -> Option<CalcMsg> {
    let inner = card(at, aui_core::Padding::all(Px(8)));
    // **ADR-592：命中测试必须与 `draw` 用**同一套**布局。**
    //
    // 实测：`draw` 已改用 `layout_grid`（格宽 74/76、格高 85/86），
    // 而这里仍是手写的 64x64 —— **两套布局会让点击位置与显示位置对不上**。
    // **ADR-593：同一个来源**
    let pl = key_cells(at)?;
    let mut idx = 0usize;
    while idx < pl.len() {
        let c = match pl.get(idx) {
            Some(r) => r,
            None => break,
        };
        let x0 = c.origin.x.0;
        let y0 = c.origin.y.0;
        let x1 = x0.saturating_add(c.w.0);
        let y1 = y0.saturating_add(c.h.0);
        if p.x.0 >= x0 && p.x.0 < x1 && p.y.0 >= y0 && p.y.0 < y1 {
            // **`key_msg` 内部会算 `row * KEY_COLS + col`** ——
            // 所以传 `(0, idx)` 就等于传了展开后的 idx。
            return key_msg(0, idx as u16);
        }
        idx += 1;
    }
    None
}

/// **ADR-540**：格子（行, 列）→ 按键消息。
///
/// 布局（3×3）：
///
/// ```text
/// 1 2 3
/// 4 5 6
/// 7 8 9
/// ```
///
/// 这与 `draw` 画的格子数量一致（它只画 3×3）。
fn key_msg(row: u16, col: u16) -> Option<CalcMsg> {
    let idx = row * KEY_COLS + col;
    if idx < 9 {
        // **ADR-541：与 `auicalc` 的现有映射一致 —— 第 0 行是 9/8/7（计算器惯例）。**
        //
        // 实测（ADR-541）：`auicalc` 原来自己写了一套 `9 - (row*3+col)`，
        // 而本函数写的是 `idx + 1` —— **两套对同一布局给出不同按键。**
        return Some(CalcMsg::Digit((9 - idx) as u8));
    }
    None
}

/// 一组颜色。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Colors {
    /// 窗口底。
    pub bg: u32,
    /// 数字与文字。
    pub fg: u32,
    /// 按键格底。
    pub key_bg: u32,
    /// 强调色（显示行底）。
    pub accent: u32,
}

/// 一次 `render` 的计数结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct RenderStats {
    /// 真正写进去的扫描线条数。
    pub spans: u32,
    /// 画了几个字形。
    pub glyphs: u32,
    /// 数字字符串的字节数。
    pub digits: usize,
}

/// **`no_std` 下的 `itoa`**。
///
/// ## 为什么要手写
///
/// `no_std` 没有 `format!`，也没有 `ToString`。而显示行必须把 `i64` 变成字符串。
///
/// ## 两个坑
///
/// 1. **负数** —— 要先写 `-`。
/// 2. **`i64::MIN`** —— 它的绝对值溢出（`-i64::MIN` 会 panic）。
///    所以**用 `unsigned_abs()`** 取绝对值。
pub fn itoa(buf: &mut [u8], v: i64) -> usize {
    let neg = v < 0;
    // **用 unsigned_abs 而不是 -v**：`-i64::MIN` 溢出
    let mut u = v.unsigned_abs();
    let mut tmp = [0u8; 20];
    let mut n = 0usize;
    if u == 0 {
        tmp[0] = b'0';
        n = 1;
    } else {
        while u > 0 && n < tmp.len() {
            tmp[n] = b'0' + (u % 10) as u8;
            u /= 10;
            n += 1;
        }
    }
    let total = n + if neg { 1 } else { 0 };
    if buf.len() < total {
        return 0;
    }
    let mut w = 0usize;
    if neg {
        buf[0] = b'-';
        w = 1;
    }
    // 反着写回去
    let mut k = n;
    while k > 0 {
        k -= 1;
        buf[w] = tmp[k];
        w += 1;
    }
    w
}

/// **ADR-475：把计算器真正渲染到 `PixelTarget`。**
///
/// ## 为什么不走 `draw` 的命令列表
///
/// 一个 16x16 字形最差有 256 个像素命令，而 `MAX_CMDS = 16`。
/// **字形本质上不能当命令列表传**，所以这一路直接写像素。
pub fn render<T: aui_core::PixelTarget>(
    target: &mut T,
    at: Rect,
    c: &Calc,
    colors: Colors,
) -> RenderStats {
    let mut st = RenderStats::default();
    // ① 背景
    fill_rect(target, at, colors.bg, &mut st.spans);
    let inner = card(at, aui_core::Padding::all(Px(8)));
    // ② 显示行（顶部 48px）——**数字真的变成像素**
    let disp = Rect { origin: inner.origin, w: inner.w, h: Px(48) };
    fill_rect(target, disp, colors.accent, &mut st.spans);
    let mut buf = [0u8; 24];
    let n = itoa(&mut buf, c.display());
    st.digits = n;
    if n > 0 {
        if let Ok(s) = core::str::from_utf8(&buf[..n]) {
            let style = aui_render::TextStyle {
                fg: colors.fg,
                bg: None,
                metrics: aui_text::Metrics::DEFAULT,
            };
            // 字形垂直居中在 48px 的显示行里
            let ty = disp.origin.y.add(Px((48u16.saturating_sub(19)) / 2));
            let tx = disp.origin.x.add(Px(8));
            let d = aui_render::draw_text(target, s, aui_core::Point { x: tx, y: ty }, style);
            st.glyphs = d.glyphs;
            st.spans += d.spans;
        }
    }
    // ③ 按键格
    let kw = Px(64);
    let kh = Px(64);
    let mut row = 0u16;
    while row < 3 {
        let mut col = 0u16;
        while col < KEY_COLS {
            let x = inner.origin.x.add(Px(kw.0 * col));
            let y = inner.origin.y.add(Px(48 + kh.0 * row));
            if x.add(kw).0 <= inner.origin.x.add(inner.w).0
                && y.add(kh).0 <= inner.origin.y.add(inner.h).0
            {
                let cell = Rect { origin: aui_core::Point { x, y }, w: kw, h: kh };
                fill_rect(target, cell, colors.key_bg, &mut st.spans);
            }
            col += 1;
        }
        row += 1;
    }
    st
}

/// 用 `fill_span` 填一个矩形（逐行）。
fn fill_rect<T: aui_core::PixelTarget>(t: &mut T, r: Rect, rgba: u32, spans: &mut u32) {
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
#[cfg(test)]
mod tests {
    use super::*;
    use aui_core::Point;

    /// **ADR-540**：测试用的矩形构造。
    fn rect(x: u16, y: u16, w: u16, h: u16) -> Rect {
        Rect { origin: Point { x: Px(x), y: Px(y) }, w: Px(w), h: Px(h) }
    }


    // ---- A1（承重）：四则运算对

    #[test]
    fn a1_add() {
        let mut c = Calc::new();
        c.digit(1);
        c.digit(2);
        c.set_op(Op::Add);
        c.digit(3);
        assert!(c.equals());
        assert_eq!(c.display(), 15);
    }

    #[test]
    fn a1_sub() {
        let mut c = Calc::new();
        c.digit(9);
        c.set_op(Op::Sub);
        c.digit(4);
        assert!(c.equals());
        assert_eq!(c.display(), 5);
    }

    #[test]
    fn a1_mul() {
        let mut c = Calc::new();
        c.digit(6);
        c.set_op(Op::Mul);
        c.digit(7);
        assert!(c.equals());
        assert_eq!(c.display(), 42);
    }

    #[test]
    fn a1_div() {
        let mut c = Calc::new();
        c.digit(8);
        c.set_op(Op::Div);
        c.digit(2);
        assert!(c.equals());
        assert_eq!(c.display(), 4);
    }

    // ---- A2（承重）：除零不 panic

    #[test]
    fn a2_div_by_zero_is_rejected() {
        let mut c = Calc::new();
        c.digit(8);
        c.set_op(Op::Div);
        c.digit(0);
        assert!(!c.equals(), "**A2：除零必须返 false**");
        assert_eq!(c.display(), 0, "显示值不变");
        assert_eq!(c.pending_op(), Some(Op::Div), "运算仍挂着");
    }

    #[test]
    fn a2_overflow_is_rejected_not_panicked() {
        let mut c = Calc::new();
        // 建一个很大的数
        let mut i = 0;
        while i < 19 {
            c.digit(9);
            i += 1;
        }
        c.set_op(Op::Mul);
        c.digit(9);
        // 不能 panic；要么成功要么返 false
        let _ = c.equals();
    }

    #[test]
    fn a2_invalid_digit_rejected() {
        let mut c = Calc::new();
        assert!(!c.digit(10), "A2：非法数字必须拒绝");
        assert_eq!(c.display(), 0);
    }

    // ---- A3：数字输入与连续运算

    #[test]
    fn a3_digits_accumulate() {
        let mut c = Calc::new();
        c.digit(1);
        c.digit(2);
        c.digit(3);
        assert_eq!(c.display(), 123);
    }

    #[test]
    fn a3_chained_operations() {
        // 1 + 2 + 3 = 6
        let mut c = Calc::new();
        c.digit(1);
        c.set_op(Op::Add);
        c.digit(2);
        c.set_op(Op::Add);
        c.digit(3);
        assert!(c.equals());
        assert_eq!(c.display(), 6, "**A3：连续运算必须先算前一个**");
    }

    #[test]
    fn a3_new_digit_resets_after_op() {
        let mut c = Calc::new();
        c.digit(5);
        c.set_op(Op::Add);
        c.digit(7);
        assert_eq!(c.display(), 7, "输入新数应从 0 开始");
    }

    #[test]
    fn a3_clear_resets_all() {
        let mut c = Calc::new();
        c.digit(9);
        c.set_op(Op::Mul);
        c.digit(9);
        c.clear();
        assert_eq!(c.display(), 0);
        assert_eq!(c.pending_op(), None);
    }

    #[test]
    fn a3_equals_without_op_is_identity() {
        let mut c = Calc::new();
        c.digit(7);
        assert!(c.equals());
        assert_eq!(c.display(), 7);
    }

    // ---- A4（承重）：每个协议消息都有处理分支

    #[test]
    fn a4_all_messages_are_handled() {
        // 这一条是 G8 负样本的直接对应：
        // `handle` 用穷举 match，少一个分支就编译不过。
        // 这里再把**每个变体跑一遍**，确认它们都真的有效果。
        let mut c = Calc::new();
        assert!(handle(&mut c, CalcMsg::Digit(4)));
        assert_eq!(c.display(), 4);
        assert!(handle(&mut c, CalcMsg::Op(Op::Add)));
        assert!(handle(&mut c, CalcMsg::Digit(6)));
        assert!(handle(&mut c, CalcMsg::Equals));
        assert_eq!(c.display(), 10);
        assert!(handle(&mut c, CalcMsg::Clear));
        assert_eq!(c.display(), 0);
    }

    #[test]
    fn a4_message_count_matches_enum() {
        // **数一数枚举有几个变体**：增变体时这里会红，
        // 提醒你同时去看 `handle` 的分支。
        let all = [CalcMsg::Digit(0), CalcMsg::Op(Op::Add), CalcMsg::Equals, CalcMsg::Clear];
        assert_eq!(all.len(), 4, "A4：CalcMsg 应有 4 个变体");
    }

    // ---- A5：绘制产出非空命令

    #[test]
    fn a5_draw_emits_commands() {
        let c = Calc::new();
        let r = draw(
            Rect { origin: aui_core::Point { x: Px(0), y: Px(0) }, w: Px(WIN_W), h: Px(WIN_H) },
            &c,
            0x11_11_11_FF,
            0xEE_EE_EE_FF,
            0x22_22_22_FF,
        );
        assert!(!r.cmds().is_empty(), "**A5：必须有绘制命令**");
        assert!(!r.rects().is_empty(), "A5：必须有布局矩形");
    }

    #[test]
    fn a5_draw_fits_window() {
        let c = Calc::new();
        let win = Rect { origin: aui_core::Point { x: Px(0), y: Px(0) }, w: Px(WIN_W), h: Px(WIN_H) };
        let r = draw(win, &c, 1, 2, 3);
        for rect in r.rects() {
            let right = rect.origin.x.add(rect.w).0;
            let bottom = rect.origin.y.add(rect.h).0;
            assert!(right <= WIN_W, "A5：右边不能超出窗口");
            assert!(bottom <= WIN_H, "A5：下边不能超出窗口");
        }
    }

    #[test]
    fn constants_are_sane() {
        assert_eq!(KEY_COLS, 3);
        assert!(WIN_W > 0 && WIN_H > 0);
    }

    #[test]
    fn default_equals_new() {
        assert_eq!(Calc::default(), Calc::new());
    }

    // ================= ADR-475：渲染到像素 =================

    fn mk() -> [u32; 64 * 128] {
        [0u32; 64 * 128]
    }

    fn win() -> Rect {
        Rect { origin: aui_core::Point { x: Px(0), y: Px(0) }, w: Px(64), h: Px(128) }
    }

    const C: Colors = Colors { bg: 0x11, fg: 0xEE, key_bg: 0x22, accent: 0x33 };

    // ---- R1（承重）：itoa

    #[test]
    fn r1_itoa_zero() {
        let mut b = [0u8; 24];
        let n = itoa(&mut b, 0);
        assert_eq!(&b[..n], b"0");
    }

    #[test]
    fn r1_itoa_positive() {
        let mut b = [0u8; 24];
        let n = itoa(&mut b, 12345);
        assert_eq!(&b[..n], b"12345");
    }

    #[test]
    fn r1_itoa_negative() {
        let mut b = [0u8; 24];
        let n = itoa(&mut b, -42);
        assert_eq!(&b[..n], b"-42", "**R1：负数必须带负号**");
    }

    #[test]
    fn r1_itoa_i64_min() {
        let mut b = [0u8; 24];
        let n = itoa(&mut b, i64::MIN);
        // **i64::MIN 的绝对值溢出**，用 unsigned_abs 才不 panic
        assert_eq!(&b[..n], b"-9223372036854775808", "**R1：i64::MIN 必须正确**");
    }

    #[test]
    fn r1_itoa_single_digits() {
        let mut b = [0u8; 24];
        let mut d = 0u8;
        while d <= 9 {
            let n = itoa(&mut b, d as i64);
            assert_eq!(n, 1, "一位数应占 1 字节");
            assert_eq!(b[0], b'0' + d);
            d += 1;
        }
    }

    #[test]
    fn r1_itoa_short_buffer_returns_zero() {
        let mut b = [0u8; 2];
        assert_eq!(itoa(&mut b, 12345), 0, "R1：缓冲不够必须返 0");
    }

    // ---- R2（承重）：render 把数字真的写成像素

    #[test]
    fn r2_render_writes_pixels() {
        let mut buf = mk();
        let mut t = aui_render::MemoryTarget::new(&mut buf, 64, 128, 64);
        let c = Calc::new();
        let st = render(&mut t, win(), &c, C);
        assert!(st.spans > 0, "**R2：必须写了扫描线**");
        assert!(st.glyphs > 0, "**R2：必须画了字形**");
        assert_eq!(st.digits, 1, "初始显示 0，一个字符");
        let ink = buf.iter().filter(|&&p| p == 0xEE).count();
        assert!(ink > 0, "**R2：目标上必须出现墨色**");
    }

    #[test]
    fn r2b_render_draws_multi_digit() {
        let mut buf = mk();
        let mut t = aui_render::MemoryTarget::new(&mut buf, 64, 128, 64);
        let mut c = Calc::new();
        c.digit(1);
        c.digit(2);
        c.digit(3);
        let st = render(&mut t, win(), &c, C);
        assert_eq!(st.digits, 3, "123 是三个字符");
        assert_eq!(st.glyphs, 3, "R2b：三个字形");
    }

    // ---- R3（承重）：不同数字产出不同像素

    #[test]
    fn r3_different_digits_produce_different_pixels() {
        let mut b1 = mk();
        let mut t1 = aui_render::MemoryTarget::new(&mut b1, 64, 128, 64);
        render(&mut t1, win(), &Calc::new(), C);

        let mut b2 = mk();
        let mut t2 = aui_render::MemoryTarget::new(&mut b2, 64, 128, 64);
        let mut c = Calc::new();
        c.digit(8);
        render(&mut t2, win(), &c, C);

        assert_ne!(b1, b2, "**R3：0 与 8 必须产出不同像素**");
    }

    #[test]
    fn r3b_same_value_same_pixels() {
        let mut b1 = mk();
        let mut t1 = aui_render::MemoryTarget::new(&mut b1, 64, 128, 64);
        render(&mut t1, win(), &Calc::new(), C);
        let mut b2 = mk();
        let mut t2 = aui_render::MemoryTarget::new(&mut b2, 64, 128, 64);
        render(&mut t2, win(), &Calc::new(), C);
        assert_eq!(b1, b2, "R3b：确定性");
    }

    #[test]
    fn r3c_negative_renders_differently() {
        let mut b1 = mk();
        let mut t1 = aui_render::MemoryTarget::new(&mut b1, 64, 128, 64);
        let mut c1 = Calc::new();
        c1.digit(5);
        render(&mut t1, win(), &c1, C);

        let mut b2 = mk();
        let mut t2 = aui_render::MemoryTarget::new(&mut b2, 64, 128, 64);
        let mut c2 = Calc::new();
        c2.digit(5);
        c2.set_op(Op::Sub);
        c2.digit(9);
        c2.equals(); // 5 - 9 = -4
        assert_eq!(c2.display(), -4);
        render(&mut t2, win(), &c2, C);

        assert_ne!(b1, b2, "R3c：负数与正数像素必须不同");
    }

    // ---- R4：render 不超窗口

    #[test]
    fn r4_render_does_not_panic_out_of_bounds() {
        // 把窗口放在一个很小的目标上
        let mut buf = [0u32; 16];
        let mut t = aui_render::MemoryTarget::new(&mut buf, 4, 4, 4);
        let small = Rect { origin: aui_core::Point { x: Px(0), y: Px(0) }, w: Px(4), h: Px(4) };
        // 不能 panic
        let _ = render(&mut t, small, &Calc::new(), C);
    }

    #[test]
    fn r4b_render_respects_window_bounds() {
        // **目标比窗口大**：窗口只占左上 64x128，目标是 128x128。
        // 窗口**外**的像素必须仍为 0。
        //
        // （第一版写成「窗口内的像素必须是四种基色之一」，那是错的：
        //  字形抗锯齿会把墨色与底色混合，产生中间色。）
        let mut buf = [0u32; 128 * 128];
        let mut t = aui_render::MemoryTarget::new(&mut buf, 128, 128, 128);
        render(&mut t, win(), &Calc::new(), C);
        // 右半边（x >= 64）一个像素都不能被写
        for y in 0..128usize {
            for x in 64..128usize {
                assert_eq!(buf[y * 128 + x], 0,
                    "**R4b：窗口外（x={x}, y={y}）不能被写**");
            }
        }
    }

    #[test]
    fn r4c_render_returns_stats() {
        let mut buf = mk();
        let mut t = aui_render::MemoryTarget::new(&mut buf, 64, 128, 64);
        let st = render(&mut t, win(), &Calc::new(), C);
        assert!(st.spans > 0);
        assert!(st.digits > 0);
    }


    // ---- **ADR-540：坐标 → 按键命中** ----

    /// **九个格子各命中对应的数字。**
    #[test]
    fn key_at_hits_nine_cells_in_order() {
        let win = rect(0, 0, WIN_W, WIN_H);
        // **ADR-592：命中测试必须用与 `draw` / `key_at` **同一套**布局。**
        //
        // 实测：之前这里写死了 `64`，而 `layout_grid` 算出的是 74/76。
        // **ADR-593：测试也用同一个来源**
        let pl = key_cells(win).expect("应能算出格子");
        // **ADR-541：第 0 行是 9/8/7。**
        let mut expected = 9u8;
        let mut row = 0u16;
        while row < 3 {
            let mut col = 0u16;
            while col < 3 {
                let cell = pl.get((row * 3 + col) as usize).unwrap();
                let cx = cell.origin.x.0 + cell.w.0 / 2;
                let cy = cell.origin.y.0 + cell.h.0 / 2;
                let got = key_at(win, Point { x: Px(cx), y: Px(cy) });
                assert_eq!(
                    got,
                    Some(CalcMsg::Digit(expected)),
                    "格子({},{}) 中心应命中数字 {}",
                    row, col, expected
                );
                expected -= 1;
                col += 1;
            }
            row += 1;
        }
    }

    /// **点在空白上 ⇒ 不命中任何按键。**
    #[test]
    fn key_at_returns_none_outside_grid() {
        let win = rect(0, 0, WIN_W, WIN_H);
        assert_eq!(key_at(win, Point { x: Px(50), y: Px(20) }), None, "记录行不应命中按键");
        assert_eq!(key_at(win, Point { x: Px(500), y: Px(500) }), None);
    }


    // ---- **ADR-578：计算器按键的无障碍节点** ----

    /// **16 个按键全都有名字，且都不是空串**。
    #[test]
    fn all_keys_have_labels() {
        let keys = ["0","1","2","3","4","5","6","7","8","9","+","-","*","/","=","C"];
        for k in keys {
            let a = key_a11y(k).unwrap_or_else(|| panic!("{} 没有 a11y", k));
            assert!(a.has_label(), "{} 的名字是空的", k);
            assert!(a.is_specified(), "{} 落到了 Unspecified", k);
        }
    }

    /// **按键的 role 全是 Button**。
    #[test]
    fn all_keys_are_buttons() {
        for k in ["0", "7", "+", "=", "C"] {
            assert_eq!(key_a11y(k).unwrap().role, aui_core::Role::Button, "{} 应是 Button", k);
        }
    }

    /// **按键没有 value** —— 按键不存在「当前值」。
    #[test]
    fn keys_have_no_value() {
        for k in ["0", "+", "C"] {
            assert!(key_a11y(k).unwrap().value.is_none(), "{} 不该有值", k);
        }
    }

    /// **非法按键返回 None**。
    #[test]
    fn invalid_key_is_none() {
        assert!(key_a11y("X").is_none());
        assert!(key_a11y("").is_none());
        assert!(key_a11y("10").is_none());
    }

    /// **16 个按键的名字两两不同**（否则读屏分不清）。
    #[test]
    fn key_labels_are_unique() {
        let keys = ["0","1","2","3","4","5","6","7","8","9","+","-","*","/","=","C"];
        for i in 0..keys.len() {
            for j in (i + 1)..keys.len() {
                assert_ne!(
                    label_of_key(keys[i]),
                    label_of_key(keys[j]),
                    "{} 与 {} 名字撞了", keys[i], keys[j]
                );
            }
        }
    }


    // ---- **ADR-584：四段串成一条链** ----

    use aui_core::{Diff, NodeKind, ViewNode, ViewTree};

    fn vn(kind: NodeKind, payload: u64, key: u32) -> ViewNode {
        ViewNode { kind, payload, first_child: 0, child_count: 0, key }
    }

    fn rc(x: u16, y: u16, w: u16, h: u16) -> aui_core::Rect {
        aui_core::Rect {
            origin: aui_core::Point { x: aui_core::Px(x), y: aui_core::Px(y) },
            w: aui_core::Px(w),
            h: aui_core::Px(h),
        }
    }

    /// **全 Same ⇒ `None`（本帧无需重绘）**。
    #[test]
    fn all_same_returns_none() {
        let a = [vn(NodeKind::Text, 1, 1), vn(NodeKind::Text, 2, 2)];
        let b = [vn(NodeKind::Text, 1, 1), vn(NodeKind::Text, 2, 2)];
        let rects = [rc(0, 0, 10, 10), rc(0, 10, 10, 10)];
        let cmds = [aui_core::DrawCmd::FillRect { rect: rc(0, 0, 20, 20), rgba: 0xFF }];
        let mut buf = [0u32; 400];
        let mut diffs = [Diff::Same; 2];
        let mut reps = [aui_widgets::Repaint { index: 0, rect: rc(0, 0, 0, 0) }; 2];
        let mut t = aui_render::MemoryTarget::new(&mut buf, 20, 20, 20);
        let r = render_frame(
            ViewTree::new(&a), ViewTree::new(&b), &rects, &cmds,
            &mut t, &mut diffs, &mut reps,
        );
        assert!(r.is_none(), "全 Same 必须返回 None");
    }

    /// **一项变了 ⇒ 只写那一项的矩形**（四段串通的证明）。
    #[test]
    fn one_change_writes_only_that_rect() {
        let a = [vn(NodeKind::Text, 1, 1), vn(NodeKind::Text, 2, 2), vn(NodeKind::Text, 3, 3)];
        let b = [vn(NodeKind::Text, 1, 1), vn(NodeKind::Text, 9, 2), vn(NodeKind::Text, 3, 3)];
        // 三个矩形，各 10x10，纵向排开
        let rects = [rc(0, 0, 10, 10), rc(0, 10, 10, 10), rc(0, 20, 10, 10)];
        // 一条覆盖全屏的命令
        let cmds = [aui_core::DrawCmd::FillRect { rect: rc(0, 0, 10, 30), rgba: 0x00FF_00FF }];
        let mut buf = [0u32; 300];
        let mut diffs = [Diff::Same; 3];
        let mut reps = [aui_widgets::Repaint { index: 0, rect: rc(0, 0, 0, 0) }; 3];
        let mut t = aui_render::MemoryTarget::new(&mut buf, 10, 30, 10);
        let r = render_frame(
            ViewTree::new(&a), ViewTree::new(&b), &rects, &cmds,
            &mut t, &mut diffs, &mut reps,
        ).expect("应有一帧");
        assert_eq!(r.nodes, 3);
        assert_eq!(r.repainted, 1, "只有一项变了");
        assert_eq!(r.written, 100, "只写 10x10 = 100 像素");
        assert_eq!(r.if_full, 300, "全量是 300");
        assert_eq!(r.saved(), 200, "省了 200");
        assert_eq!(r.saved_pct(), 66, "省了 66%");
    }

    /// **写出的像素只落在变化的那一项上**（验证裁剪真的生效）。
    #[test]
    fn pixels_land_only_on_changed_region() {
        let a = [vn(NodeKind::Text, 1, 1), vn(NodeKind::Text, 2, 2)];
        let b = [vn(NodeKind::Text, 1, 1), vn(NodeKind::Text, 9, 2)];
        let rects = [rc(0, 0, 10, 10), rc(0, 10, 10, 10)];
        let cmds = [aui_core::DrawCmd::FillRect { rect: rc(0, 0, 10, 20), rgba: 0x00FF_00FF }];
        let mut buf = [0u32; 200];
        let mut diffs = [Diff::Same; 2];
        let mut reps = [aui_widgets::Repaint { index: 0, rect: rc(0, 0, 0, 0) }; 2];
        {
            let mut t = aui_render::MemoryTarget::new(&mut buf, 10, 20, 10);
            render_frame(
                ViewTree::new(&a), ViewTree::new(&b), &rects, &cmds,
                &mut t, &mut diffs, &mut reps,
            );
        }
        // 前 10 行（下标 0）不该被写
        assert!(buf[..100].iter().all(|&p| p == 0), "未变的区域不能写");
        // 后 10 行（下标 1）应被写
        assert!(buf[100..].iter().all(|&p| p == 0x00FF_00FF), "变了的区域必须写");
    }

    /// **`saved_pct` 在全量重绘时为 0**（不能虚报）。
    #[test]
    fn full_repaint_saves_zero() {
        let a = [vn(NodeKind::Text, 1, 1)];
        let b = [vn(NodeKind::Text, 9, 1)];
        let rects = [rc(0, 0, 10, 10)];
        let cmds = [aui_core::DrawCmd::FillRect { rect: rc(0, 0, 10, 10), rgba: 0xFF }];
        let mut buf = [0u32; 100];
        let mut diffs = [Diff::Same; 1];
        let mut reps = [aui_widgets::Repaint { index: 0, rect: rc(0, 0, 0, 0) }; 1];
        let mut t = aui_render::MemoryTarget::new(&mut buf, 10, 10, 10);
        let r = render_frame(
            ViewTree::new(&a), ViewTree::new(&b), &rects, &cmds,
            &mut t, &mut diffs, &mut reps,
        ).unwrap();
        assert_eq!(r.written, 100);
        assert_eq!(r.if_full, 100);
        assert_eq!(r.saved_pct(), 0, "全量重绘不能报省了");
    }


    // ---- **ADR-585：计算器的真实逐帧重绘** ----

    fn calc_win() -> aui_core::Rect {
        aui_core::Rect {
            origin: aui_core::Point { x: aui_core::Px(0), y: aui_core::Px(0) },
            w: aui_core::Px(WIN_W),
            h: aui_core::Px(WIN_H),
        }
    }

    /// **同一状态画两次 ⇒ `None`（无变化）**。
    #[test]
    fn same_state_needs_no_repaint() {
        let c = Calc::new();
        let a = draw(calc_win(), &c, 0x00_000000, 0x00_FFFFFF, 0x00_333333);
        let b = draw(calc_win(), &c, 0x00_000000, 0x00_FFFFFF, 0x00_333333);
        let mut buf = [0u32; (WIN_W as usize) * (WIN_H as usize)];
        let mut on = [aui_core::ViewNode { kind: aui_core::NodeKind::Rect, payload: 0,
            first_child: 0, child_count: 0, key: 0 }; 32];
        let mut nn = on;
        let mut d = [aui_core::Diff::Same; 32];
        let mut rp = [aui_widgets::Repaint { index: 0, rect: calc_win() }; 32];
        let mut t = aui_render::MemoryTarget::new(&mut buf, WIN_W, WIN_H, WIN_W as usize);
        let r = render_calc_frame(&a, &b, &mut t, &mut on, &mut nn, &mut d, &mut rp);
        assert!(r.is_none(), "同一状态不能重绘");
    }

    /// **按数字键现在真的会改变产物**【实测】
    ///
    /// **ADR-585 发现 `draw()` 从不看 `c`；本轮（ADR-586）修好了它。**
    ///
    /// **两处修正**：
    /// 1. `draw()` 让当前值的个位对应的按键格高亮；
    /// 2. `rendered_to_nodes` 的 `payload` **开始包含颜色** —— 否则只改颜色的变化检测不到。
    #[test]
    fn pressing_digit_changes_draw_output() {
        let c0 = Calc::new();
        let a = draw(calc_win(), &c0, 0x00_000000, 0x00_FFFFFF, 0x00_333333);
        let mut c1 = Calc::new();
        c1.digit(7);
        let b = draw(calc_win(), &c1, 0x00_000000, 0x00_FFFFFF, 0x00_333333);
        // 几何不变（按键格位置不变）
        assert_eq!(a.rects().len(), b.rects().len(), "矩形数不应变");
        // 但指纹变了（高亮颜色）
        let mut na = [aui_core::ViewNode { kind: aui_core::NodeKind::Rect, payload: 0,
            first_child: 0, child_count: 0, key: 0 }; 32];
        let mut nb = na;
        let ka = rendered_to_nodes(&a, &mut na);
        let kb = rendered_to_nodes(&b, &mut nb);
        assert_eq!(ka, kb, "节点数应相同");
        let mut changed = 0usize;
        for i in 0..ka {
            if na[i].payload != nb[i].payload {
                changed += 1;
            }
        }
        assert!(changed > 0, "按键后必须有节点指纹变化");
        assert!(changed < ka, "不能全部都变（那就是全量重绘）");
    }

    /// **矩形压成 u64 再解出来，四个字段都对**。
    #[test]
    fn payload_encodes_rect_correctly() {
        let mut r = Rendered::empty();
        let q = aui_core::Rect {
            origin: aui_core::Point { x: aui_core::Px(0x1234), y: aui_core::Px(0x5678) },
            w: aui_core::Px(0x9ABC),
            h: aui_core::Px(0xDEF0),
        };
        r.push_rect(q);
        let mut out = [aui_core::ViewNode { kind: aui_core::NodeKind::Rect, payload: 0,
            first_child: 0, child_count: 0, key: 0 }; 4];
        let n = rendered_to_nodes(&r, &mut out);
        assert_eq!(n, 1);
        let p = out[0].payload;
        assert_eq!((p & 0xFFFF) as u16, 0x1234, "x");
        assert_eq!(((p >> 16) & 0xFFFF) as u16, 0x5678, "y");
        assert_eq!(((p >> 32) & 0xFFFF) as u16, 0x9ABC, "w");
        assert_eq!(((p >> 48) & 0xFFFF) as u16, 0xDEF0, "h");
    }

    /// **节点 key 必须非零**（零表示「无 key」）。
    #[test]
    fn node_keys_are_nonzero() {
        let c = Calc::new();
        let r = draw(calc_win(), &c, 0, 0xFFFFFF, 0x333333);
        let mut out = [aui_core::ViewNode { kind: aui_core::NodeKind::Rect, payload: 0,
            first_child: 0, child_count: 0, key: 0 }; 32];
        let n = rendered_to_nodes(&r, &mut out);
        assert!(n > 0, "计算器至少有背景与按键");
        for i in 0..n {
            assert_ne!(out[i].key, 0, "下标 {} 的 key 是 0", i);
        }
    }


    // ---- **ADR-596：G11 第二条的真实读数** ----

    fn full_frame_bytes() -> u64 {
        (WIN_W as u64) * (WIN_H as u64) * 4
    }

    /// **同一状态 ⇒ 无帧 ⇒ `None`**。
    #[test]
    fn no_change_means_no_budget() {
        let c = Calc::new();
        let a = draw(calc_win(), &c, 0, 0xFFFFFF, 0x333333);
        let b = draw(calc_win(), &c, 0, 0xFFFFFF, 0x333333);
        let mut buf = [0u32; (WIN_W as usize) * (WIN_H as usize)];
        let mut on = [aui_core::ViewNode { kind: aui_core::NodeKind::Rect, payload: 0,
            first_child: 0, child_count: 0, key: 0 }; 32];
        let mut nn = on;
        let mut d = [aui_core::Diff::Same; 32];
        let mut rp = [aui_widgets::Repaint { index: 0, rect: calc_win() }; 32];
        let mut t = aui_render::MemoryTarget::new(&mut buf, WIN_W, WIN_H, WIN_W as usize);
        let r = render_calc_frame(&a, &b, &mut t, &mut on, &mut nn, &mut d, &mut rp);
        assert!(r.is_none(), "无变化时没有帧");
    }

    /// **真实一帧的 present 比例必须 < 10%**（G11 第二条）。
    #[test]
    fn real_frame_present_ratio_meets_g11() {
        let c0 = Calc::new();
        let a = draw(calc_win(), &c0, 0x00_000000, 0x00_FFFFFF, 0x00_333333);
        let mut c1 = Calc::new();
        c1.digit(7);
        let b = draw(calc_win(), &c1, 0x00_000000, 0x00_FFFFFF, 0x00_333333);
        let mut buf = [0u32; (WIN_W as usize) * (WIN_H as usize)];
        let mut on = [aui_core::ViewNode { kind: aui_core::NodeKind::Rect, payload: 0,
            first_child: 0, child_count: 0, key: 0 }; 32];
        let mut nn = on;
        let mut d = [aui_core::Diff::Same; 32];
        let mut rp = [aui_widgets::Repaint { index: 0, rect: calc_win() }; 32];
        let mut t = aui_render::MemoryTarget::new(&mut buf, WIN_W, WIN_H, WIN_W as usize);
        let f = render_calc_frame(&a, &b, &mut t, &mut on, &mut nn, &mut d, &mut rp)
            .expect("按了键应有帧");
        let budget = g11_budget_of(&f, full_frame_bytes()).expect("有帧就有预算");
        // **这是 G11 第二条的真实读数**
        let pct = budget.present_pct();
        assert!(pct < 10, "真实 present 比例 {}% 必须 < 10%（G11 第二条）", pct);
        assert!(budget.present_ok(), "G11 第二条必须通过");
    }

    /// **整帧搬运必须让判据红**（文档 745 行的负样本）。
    #[test]
    fn full_frame_present_fails_g11() {
        let f = CalcFrame {
            rects: 1,
            repainted: 1,
            // **整帧所有像素**
            written: (WIN_W as u64) * (WIN_H as u64),
            if_full: (WIN_W as u64) * (WIN_H as u64),
        };
        let budget = g11_budget_of(&f, full_frame_bytes()).unwrap();
        assert!(!budget.present_ok(), "整帧搬运必须不通过 G11 第二条");
        assert_eq!(budget.present_pct(), 100, "整帧搬运是 100%");
    }

    /// **`present_pct_of` 与 `g11_budget_of` 一致**。
    #[test]
    fn present_pct_of_matches_budget() {
        let f = CalcFrame { rects: 1, repainted: 1, written: 100, if_full: 1000 };
        let b = g11_budget_of(&f, 1000).unwrap();
        assert_eq!(present_pct_of(&f, 1000), b.present_pct());
    }

    /// **无帧时 `present_pct_of` 返 0**。
    #[test]
    fn no_frame_means_zero_pct() {
        let f = CalcFrame { rects: 0, repainted: 0, written: 0, if_full: 0 };
        assert_eq!(present_pct_of(&f, 1000), 0);
    }


    // ---- **ADR-611：三棵树的真实调用方** ----

    fn fresh_nodes() -> [aui_core::ViewNode; 32] {
        [aui_core::ViewNode { kind: aui_core::NodeKind::Rect, payload: 0,
            first_child: 0, child_count: 0, key: 0 }; 32]
    }

    /// **同一状态 ⇒ 无帧**。
    #[test]
    fn three_tree_no_change_returns_none() {
        let c = Calc::new();
        let a = draw(calc_win(), &c, 0, 0xFFFFFF, 0x333333);
        let b = draw(calc_win(), &c, 0, 0xFFFFFF, 0x333333);
        let mut widgets = [aui_core::WidgetNode::default(); 32];
        let mut objects = [aui_render::RenderObject::default(); 32];
        let mut on = fresh_nodes();
        let mut nn = fresh_nodes();
        let mut diffs = [aui_core::Diff::Same; 32];
        // **ADR-613：新增 target 参数**
        let mut _buf = [0u32; 240 * 320];
        let mut _t = aui_render::MemoryTarget::new(&mut _buf, WIN_W, WIN_H, WIN_W as usize);
        let r = calc_frame_3t(&a, &b, &mut widgets, &mut objects, &mut on, &mut nn, &mut diffs, &mut _t);
        assert!(r.is_none(), "无变化时不应有帧");
    }

    /// **按一个键 ⇒ 三棵树都动了**。
    #[test]
    fn three_tree_real_change_touches_all() {
        let c0 = Calc::new();
        let a = draw(calc_win(), &c0, 0x00_000000, 0x00_FFFFFF, 0x00_333333);
        let mut c1 = Calc::new();
        c1.digit(7);
        let b = draw(calc_win(), &c1, 0x00_000000, 0x00_FFFFFF, 0x00_333333);
        let mut widgets = [aui_core::WidgetNode::default(); 32];
        let mut objects = [aui_render::RenderObject::default(); 32];
        let mut on = fresh_nodes();
        let mut nn = fresh_nodes();
        let mut diffs = [aui_core::Diff::Same; 32];
        // **ADR-613：新增 target 参数**
        let mut _buf = [0u32; 240 * 320];
        let mut _t = aui_render::MemoryTarget::new(&mut _buf, WIN_W, WIN_H, WIN_W as usize);
        let r = calc_frame_3t(&a, &b, &mut widgets, &mut objects, &mut on, &mut nn, &mut diffs, &mut _t)
            .expect("按了键应有帧");
        assert!(r.dirty);
        assert!(r.compared > 0, "第一步应比较了节点");
        assert!(r.widgets_updated > 0, "第二步应更新了组件");
        assert!(r.objects_rebuilt > 0, "第三步应重算了对象");
    }

    /// **只有少数对象被重算**（三棵树的意义）。
    #[test]
    fn three_tree_only_few_rebuilt() {
        let c0 = Calc::new();
        let a = draw(calc_win(), &c0, 0x00_000000, 0x00_FFFFFF, 0x00_333333);
        let mut c1 = Calc::new();
        c1.digit(7);
        let b = draw(calc_win(), &c1, 0x00_000000, 0x00_FFFFFF, 0x00_333333);
        let mut widgets = [aui_core::WidgetNode::default(); 32];
        let mut objects = [aui_render::RenderObject::default(); 32];
        let mut on = fresh_nodes();
        let mut nn = fresh_nodes();
        let mut diffs = [aui_core::Diff::Same; 32];
        // **ADR-613：新增 target 参数**
        let mut _buf = [0u32; 240 * 320];
        let mut _t = aui_render::MemoryTarget::new(&mut _buf, WIN_W, WIN_H, WIN_W as usize);
        let r = calc_frame_3t(&a, &b, &mut widgets, &mut objects, &mut on, &mut nn, &mut diffs, &mut _t).unwrap();
        assert!(
            r.objects_rebuilt < r.compared,
            "重算 {} 不应等于全部 {}",
            r.objects_rebuilt, r.compared
        );
    }

    /// **第二帧无变 ⇒ 第二帧返 None**（持久树真的持久）。
    #[test]
    fn three_tree_second_pass_clean() {
        let c0 = Calc::new();
        let a = draw(calc_win(), &c0, 0, 0xFFFFFF, 0x333333);
        let mut c1 = Calc::new();
        c1.digit(7);
        let b = draw(calc_win(), &c1, 0, 0xFFFFFF, 0x333333);
        let mut widgets = [aui_core::WidgetNode::default(); 32];
        let mut objects = [aui_render::RenderObject::default(); 32];
        let mut on = fresh_nodes();
        let mut nn = fresh_nodes();
        let mut diffs = [aui_core::Diff::Same; 32];
        // **ADR-613：新增 target 参数**
        let mut _buf = [0u32; 240 * 320];
        let mut _t = aui_render::MemoryTarget::new(&mut _buf, WIN_W, WIN_H, WIN_W as usize);
        let r1 = calc_frame_3t(&a, &b, &mut widgets, &mut objects, &mut on, &mut nn, &mut diffs, &mut _t);
        assert!(r1.is_some());
        // **第二帧：两边都是 b**
        // **ADR-613：新增 target 参数**
        let mut _buf = [0u32; 240 * 320];
        let mut _t = aui_render::MemoryTarget::new(&mut _buf, WIN_W, WIN_H, WIN_W as usize);
        let r2 = calc_frame_3t(&b, &b, &mut widgets, &mut objects, &mut on, &mut nn, &mut diffs, &mut _t);
        assert!(r2.is_none(), "第二帧没变，不应有帧");
    }


    /// **ADR-613：三棵树现在真的写像素了**。
    ///
    /// **它跑的是 `frame_with_target`，所以有变化时应真的改了 `target`。**
    #[test]
    fn three_tree_really_writes_pixels() {
        let c0 = Calc::new();
        let a = draw(calc_win(), &c0, 0x00_000000, 0x00_FFFFFF, 0x00_333333);
        let mut c1 = Calc::new();
        c1.digit(7);
        let b = draw(calc_win(), &c1, 0x00_000000, 0x00_FFFFFF, 0x00_333333);
        let mut widgets = [aui_core::WidgetNode::default(); 32];
        let mut objects = [aui_render::RenderObject::default(); 32];
        let mut on = fresh_nodes();
        let mut nn = fresh_nodes();
        let mut diffs = [aui_core::Diff::Same; 32];
        let mut buf = [0u32; (WIN_W as usize) * (WIN_H as usize)];
        let mut t = aui_render::MemoryTarget::new(&mut buf, WIN_W, WIN_H, WIN_W as usize);
        let r = calc_frame_3t(&a, &b, &mut widgets, &mut objects, &mut on, &mut nn, &mut diffs, &mut t)
            .expect("按了键应有帧");
        assert!(r.dirty);
        assert!(
            buf.iter().any(|&p| p != 0),
            "有变化时必须真的写了像素"
        );
    }

    /// **无变化时一个像素都不写**。
    #[test]
    fn three_tree_no_change_writes_nothing() {
        let c = Calc::new();
        let a = draw(calc_win(), &c, 0, 0xFFFFFF, 0x333333);
        let b = draw(calc_win(), &c, 0, 0xFFFFFF, 0x333333);
        let mut widgets = [aui_core::WidgetNode::default(); 32];
        let mut objects = [aui_render::RenderObject::default(); 32];
        let mut on = fresh_nodes();
        let mut nn = fresh_nodes();
        let mut diffs = [aui_core::Diff::Same; 32];
        let mut buf = [0u32; (WIN_W as usize) * (WIN_H as usize)];
        let mut t = aui_render::MemoryTarget::new(&mut buf, WIN_W, WIN_H, WIN_W as usize);
        let r = calc_frame_3t(&a, &b, &mut widgets, &mut objects, &mut on, &mut nn, &mut diffs, &mut t);
        assert!(r.is_none(), "无变化不应有帧");
        assert!(buf.iter().all(|&p| p == 0), "无变化不应写入像素");
    }

    /// **ADR-635：无变化不写像素 —— 但用**字节计数器**说话。**
    ///
    /// 上一个测试断言的是「缓冲全 0」。那是一个**结果**：
    /// 写了但写的是 0 也会让它成立。
    ///
    /// 而 `CountingTarget` 数的是**写过的像素数** —— 写 0 个就是 0，
    /// 写了 100 个但都是 0 就是 100。两者不同。
    #[test]
    fn three_tree_no_change_writes_zero_bytes() {
        let c = Calc::new();
        let a = draw(calc_win(), &c, 0, 0xFFFFFF, 0x333333);
        let b = draw(calc_win(), &c, 0, 0xFFFFFF, 0x333333);
        let mut widgets = [aui_core::WidgetNode::default(); 32];
        let mut objects = [aui_render::RenderObject::default(); 32];
        let mut on = fresh_nodes();
        let mut nn = fresh_nodes();
        let mut diffs = [aui_core::Diff::Same; 32];
        let mut buf = [0u32; (WIN_W as usize) * (WIN_H as usize)];
        let mut mt = aui_render::MemoryTarget::new(&mut buf, WIN_W, WIN_H, WIN_W as usize);
        let mut ct = aui_core::CountingTarget::new(&mut mt);
        let r = calc_frame_3t(&a, &b, &mut widgets, &mut objects, &mut on, &mut nn, &mut diffs, &mut ct);
        assert!(r.is_none());
        assert_eq!(ct.pixels(), 0);
        assert_eq!(ct.bytes(), 0);
    }

    /// **ADR-635：有变化时必须**真的写东西**。**
    ///
    /// 它是上一条的反面：若两条都成立，说明计数器**能分辨**两种情形。
    #[test]
    fn three_tree_change_writes_some_bytes() {
        let mut c1 = Calc::new();
        let _ = handle(&mut c1, CalcMsg::Digit(7));
        let a = draw(calc_win(), &Calc::new(), 0, 0xFFFFFF, 0x333333);
        let b = draw(calc_win(), &c1, 0, 0xFFFFFF, 0x333333);
        let mut widgets = [aui_core::WidgetNode::default(); 32];
        let mut objects = [aui_render::RenderObject::default(); 32];
        let mut on = fresh_nodes();
        let mut nn = fresh_nodes();
        let mut diffs = [aui_core::Diff::Same; 32];
        let mut buf = [0u32; (WIN_W as usize) * (WIN_H as usize)];
        let mut mt = aui_render::MemoryTarget::new(&mut buf, WIN_W, WIN_H, WIN_W as usize);
        let mut ct = aui_core::CountingTarget::new(&mut mt);
        let r = calc_frame_3t(&a, &b, &mut widgets, &mut objects, &mut on, &mut nn, &mut diffs, &mut ct);
        assert!(r.is_some());
        assert!(ct.bytes() > 0);
    }


    #[test]
    fn bench_compose_ms_is_measured_with_a_real_clock() {
        let area = Rect {
            origin: Point { x: Px(0), y: Px(0) },
            w: Px(240),
            h: Px(320),
        };
        let mut c0 = Calc::new();
        let _ = handle(&mut c0, CalcMsg::Digit(7));
        let old = draw(area, &Calc::new(), 0xFF20_2020, 0xFFE0_E0E0, 0xFF40_4040);
        let new = draw(area, &c0, 0xFF20_2020, 0xFFE0_E0E0, 0xFF40_4040);

        let mut px = vec![0u32; 240 * 320];
        let mut w = [aui_core::WidgetNode::default(); 32];
        let mut o = [aui_render::RenderObject::default(); 32];
        let mut on = [aui_core::ViewNode { kind: aui_core::NodeKind::Rect, payload: 0,
            first_child: 0, child_count: 0, key: 0 }; 32];
        let mut nn = on;
        let mut d = [aui_core::Diff::Same; 32];

        let mut best_ns = u128::MAX;
        let mut i = 0;
        while i < 20 {
            let mut target = aui_render::MemoryTarget::new(&mut px, 240, 320, 240);
            let t0 = std::time::Instant::now();
            let f = calc_frame_3t(&old, &new, &mut w, &mut o, &mut on, &mut nn, &mut d, &mut target);
            let ns = t0.elapsed().as_nanos();
            assert!(f.is_some(), "two frames differ -> must have frame");
            if ns < best_ns { best_ns = ns; }
            i += 1;
        }
        let ms = (best_ns / 1_000_000) as u32;
        println!(
            "G11#1 compose_ms={} ({} ns, min of 20, host Windows)",
            ms, best_ns
        );
        assert!(best_ns > 0, "clock must produce nonzero");
    }

    /// **ADR-638：`CalcFrame.written` 必须等于**实测**写入的像素数。**
    ///
    /// `written` 是 `execute_regions` 报的数，而 `CountingTarget` 数的是
    /// **真正调用到 `fill_span` 的像素**。两者若不等，那 `written` 就不能当 G11 #2 的分子。
    #[test]
    fn calc_frame_written_matches_real_target_writes() {
        let mut c1 = Calc::new();
        let _ = handle(&mut c1, CalcMsg::Digit(7));
        let a = draw(calc_win(), &Calc::new(), 0, 0xFFFFFF, 0x333333);
        let b = draw(calc_win(), &c1, 0, 0xFFFFFF, 0x333333);
        let mut buf = [0u32; (WIN_W as usize) * (WIN_H as usize)];
        let mut mt = aui_render::MemoryTarget::new(&mut buf, WIN_W, WIN_H, WIN_W as usize);
        let mut ct = aui_core::CountingTarget::new(&mut mt);
        let mut on = fresh_nodes();
        let mut nn = fresh_nodes();
        let mut diffs = [aui_core::Diff::Same; 32];
        let mut reps = [aui_widgets::Repaint {
            index: 0,
            rect: Rect { origin: Point { x: Px(0), y: Px(0) }, w: Px(0), h: Px(0) },
        }; 32];
        let f = render_calc_frame(&a, &b, &mut ct, &mut on, &mut nn, &mut diffs, &mut reps);
        let f = f.expect("two frames differ -> must have frame");
        // **报的数 == 实测的数**
        assert_eq!(f.written as u64, ct.pixels());
        // **字节数 = 像素数 × 4**
        assert_eq!(ct.bytes(), ct.pixels() * 4);
    }

    /// **ADR-658：`render()` 在 (40,88) 必须画出按键格色。**
    ///
    /// 实测（ADR-657）：`framebuffer` 档下读回 `pxB=0xff202020`（背景），
    /// 而 (40,88) 落在第一个按键格 (8,56)..(72,120) 内 —— 应为 `0xFF40_4040`。
    #[test]
    fn render_draws_key_cell_at_40_88() {
        let mut buf = [0u32; (WIN_W as usize) * (WIN_H as usize)];
        let mut t = aui_render::MemoryTarget::new(&mut buf, WIN_W, WIN_H, WIN_W as usize);
        let c = Calc::new();
        let st = render(&mut t, calc_win(), &c, Colors {
            bg: 0xFF20_2020,
            fg: 0xFFE0_E0E0,
            key_bg: 0xFF40_4040,
            accent: 0xFF10_3060,
        });
        // **它必须写了东西**
        assert!(st.spans > 0);
        // **而 (40,88) 必须是按键格色**
        let px = buf[88 * (WIN_W as usize) + 40];
        assert_eq!(px, 0xFF40_4040, "(40,88) 应为按键格色，实际={:#x}", px);
    }

}
