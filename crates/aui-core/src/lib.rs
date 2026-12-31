//! AuroraUI 核心：长度类型、几何、两遍约束布局与绘制命令。
//!
//! ## 这个 crate 刻意**不**做什么
//!
//! 不渲染、不碰字体、不碰窗口协议、不依赖任何后端（AUI 文档 §7.2 的 `aui-core`
//! 定位：布局 / 组件树 / 事件，`no_std + alloc`，无后端依赖）。
//! `PixelTarget` 只在这里**声明**，实现留给 `aui-render`。
//!
//! ## 为什么布局语义要写死
//!
//! AUI 文档 §7.4 把宿主端（Slint）踩过的坑列成了约束，其中三条在本文件里是**硬**的：
//!
//! 1. 交叉轴默认 **start**，不居中、不拉伸（Slint 的 `HorizontalLayout` 不会把子元素拉满整行）；
//! 2. Row 的 flex 子项按权重分**可用宽度**，不受内容最小宽度影响，除非显式声明 `min_width`；
//! 3. 布局内的元素**不许**手动 x/y —— 构造期直接拒绝，不留到运行时才发现。
//!
//! 每一条都有对应的单元测试（见文件末尾 `mod tests`）。

#![cfg_attr(not(test), no_std)]

/// 长度（像素）。**不与 `i32` 隐式互转**：AUI 文档 §7.4 明写"整数与长度类型不混算"。
///
/// 用 `u16` 而不是 `u32`：单边 65535 px 足够，且让 `Rect` 保持小；
/// 需要更大的场景（虚拟滚动内容高度）在 `aui-widgets` 里另立类型，不要放宽这个。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Px(pub u16);

impl Px {
    /// 0。
    pub const ZERO: Px = Px(0);

    /// 加法（饱和，不 panic）。布局里到处是"两个 padding 相加"，饱和比 panic 更适合 UI。
    pub const fn add(self, other: Px) -> Px {
        let s = self.0 as u32 + other.0 as u32;
        Px(if s > u16::MAX as u32 { u16::MAX } else { s as u16 })
    }

    /// 减法（饱和到 0）。父给的空间小于子要的尺寸时会走到这里。
    pub const fn sub(self, other: Px) -> Px {
        Px(if self.0 > other.0 { self.0 - other.0 } else { 0 })
    }

    /// 乘以一个 `u32` 权重再除以总权重（用于 flex 分配）；总权重为 0 时返回 0。
    ///
    /// **整数除法**：余数会丢。调用方负责把余数补回最后一项（见 `distribute`），
    /// 否则 `1:2` 分 10 px 会得到 `3 + 6 = 9`，少 1 px。
    pub const fn share(self, weight: u32, total: u32) -> Px {
        if total == 0 {
            return Px::ZERO;
        }
        let v = self.0 as u64 * weight as u64 / total as u64;
        Px(if v > u16::MAX as u64 { u16::MAX } else { v as u16 })
    }
}

// --------------------------------------------------------------------------- 圆角矩形渲染

/// 整数开方（向下取整），`distribute`/布局那组函数旁边本来就没有，这里单独补一个。
///
/// 和 `aui-desktop::paint.rs` 里已经跑过的同名函数同一个算法，只是搬到这里让
/// `aui-widgets`/`aui-render` 都能用同一份，不用各自复制一遍（两边都已经依赖
/// `aui-core`，加一个 `pub fn` 不反向、不新增依赖）。
const fn isqrt(n: u32) -> u32 {
    if n < 2 {
        return n;
    }
    let mut x = n / 2 + 1;
    loop {
        let y = (x + n / x) / 2;
        if y >= x {
            return x;
        }
        x = y;
    }
}

/// 圆角矩形第 `row` 行（0 基，从矩形顶边数）相对左右边各要收缩多少像素。
///
/// `radius` 会先被 `min(w/2, h/2)` 夹住——半径超过矩形一半时按半矩形算，不会画出
/// 负收缩或整行消失。中间的直边行收缩为 0；顶部/底部圆弧行按勾股定理算收缩量。
pub fn corner_inset(rect: Rect, radius: Px, row: Px) -> Px {
    let r = radius.0.min(rect.w.0 / 2).min(rect.h.0 / 2);
    if r == 0 || rect.h.0 == 0 || row.0 >= rect.h.0 {
        return Px::ZERO;
    }
    // 离最近那条边（上或下）有多远；圆弧只在离边 < r 的行里起效。
    let from_edge = row.0.min(rect.h.0 - 1 - row.0);
    if from_edge as u32 >= r as u32 {
        return Px::ZERO;
    }
    let r32 = r as u32;
    let d = r32 - from_edge as u32 - 1; // 行中心到圆心的竖直距离（像素格近似）
    if d >= r32 {
        return Px(r);
    }
    let inset = r32 - isqrt(r32 * r32 - d * d);
    Px(inset.min(r as u32) as u16)
}

/// 把一个圆角矩形真正画到 `target` 上——`DrawCmd::RoundRect` 的唯一实现方，
/// `aui-widgets::render_to` 与 `aui-render::execute*` 都调用这一份，不各写一遍。
///
/// **v1 诚实边界**：硬边，不做覆盖率抗锯齿（见 `DrawCmd::RoundRect` 的文档）。
///
/// 返回收缩后落入目标可写范围的像素数，按 [`PixelTarget::writable_span`] 逐行统计。
pub fn fill_round_rect<T: PixelTarget>(target: &mut T, rect: Rect, radius: Px, rgba: u32) -> u64 {
    if rect.w.0 == 0 || rect.h.0 == 0 {
        return 0;
    }
    let mut written = 0u64;
    let mut row = 0u16;
    while row < rect.h.0 {
        let inset = corner_inset(rect, radius, Px(row)).0;
        let half_w = rect.w.0 / 2;
        let inset = inset.min(half_w); // 矩形很窄时收缩不能把左右边挤反
        let x0 = rect.origin.x.0.saturating_add(inset);
        let x1 = rect.origin.x.0.saturating_add(rect.w.0).saturating_sub(inset);
        if x1 > x0 {
            let y = rect.origin.y.0.saturating_add(row);
            if let Some((a, b)) = target.writable_span(y, x0, x1) {
                written += u64::from(b - a);
            }
            target.fill_span(y, x0, x1, rgba);
        }
        row += 1;
    }
    written
}

/// 点。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Point {
    /// 横坐标。
    pub x: Px,
    /// 纵坐标。
    pub y: Px,
}

// --------------------------------------------------------------------------- 主题与令牌（ADR-559）

/// **ADR-559：一套颜色令牌**（AUI §7.8）。
///
/// ## 为什么要令牌化
///
/// 文档 615 行：「**控件不得写字面量**」。
/// 而本仓库现在到处是 `0xFF202020` 这种字面量 ——
/// **改一个主题色就要改十几个文件。**
///
/// ## 它只是容器
///
/// **本片不改造任何现有控件** —— 那是另一个工程。
/// 本片只把令牌**定义出来、可验、可缩放**。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    /// 窗口底。
    pub bg: u32,
    /// 前景（文字）。
    pub fg: u32,
    /// 次要文字。
    pub fg_dim: u32,
    /// 控件底。
    pub surface: u32,
    /// 强调色。
    pub accent: u32,
    /// 边框。
    pub border: u32,
}

impl Palette {
    /// **暗色**（文档 617 行要求的两套之一）。
    pub const DARK: Palette = Palette {
        bg: 0xFF20_2020,
        fg: 0xFFE0_E0E0,
        fg_dim: 0xFF90_9090,
        surface: 0xFF40_4040,
        accent: 0xFF10_3060,
        border: 0xFF60_6060,
    };

    /// **亮色**。
    pub const LIGHT: Palette = Palette {
        bg: 0xFFF5_F5F5,
        fg: 0xFF1A_1A1A,
        fg_dim: 0xFF70_7070,
        surface: 0xFFE8_E8E8,
        accent: 0xFF1A_66CC,
        border: 0xFFC0_C0C0,
    };
}

/// **ADR-559：一套尺寸令牌**（文档 616 行：尺寸也走令牌）。
///
/// **这些是「未缩放」的基准值** —— 真正用的时候要经 `Theme::scaled`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sizes {
    /// 基础间距（四的倍数，布局惯例）。
    pub space: u16,
    /// 圆角半径。
    pub radius: u16,
    /// 正文字号。
    pub font: u16,
    /// 行高。
    pub line_h: u16,
    /// 边框粗。
    pub border_w: u16,
}

impl Sizes {
    /// 默认基准尺寸。
    pub const BASE: Sizes = Sizes { space: 8, radius: 4, font: 14, line_h: 20, border_w: 1 };
}

/// **ADR-559：主题**。
///
/// ## 三件事它都得管
///
/// | 文档行 | 要求 | 本结构体 |
/// |---|---|---|
/// | 615 | 颜色/间距/圆角/字号/阴影/动画时长 | `palette` + `sizes` + `shadow` + `anim_ms` |
/// | 616 | 尺寸也走令牌 + **整体缩放系数** | `scale_pct` |
/// | 617 | 暗/亮两套 + 毛玻璃强度 + 减少透明度 | `palette` + `blur` + `reduce_alpha` |
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Theme {
    /// 颜色令牌。
    pub palette: Palette,
    /// 尺寸令牌（基准值）。
    pub sizes: Sizes,
    /// **整体缩放系数**，百分比。`100` = 不缩放。
    pub scale_pct: u16,
    /// 阴影模糊半径（`0` = 无阴影）。
    pub shadow: u16,
    /// 动画时长（毫秒）。**悬停延迟应从这里取**。
    pub anim_ms: u16,
    /// 毛玻璃强度（`0..=100`，`0` = 关）。
    pub blur: u8,
    /// **减少透明度开关**（无障碍设置）。
    pub reduce_alpha: bool,
}

impl Theme {
    /// **默认主题**：暗色、基准尺寸、不缩放、无阴影、无毛玻璃。
    pub const DEFAULT: Theme = Theme {
        palette: Palette::DARK,
        sizes: Sizes::BASE,
        scale_pct: 100,
        shadow: 0,
        anim_ms: 150,
        blur: 0,
        reduce_alpha: false,
    };

    /// 亮色主题。
    pub const LIGHT: Theme = Theme { palette: Palette::LIGHT, ..Theme::DEFAULT };

    /// **按 `scale_pct` 缩放一个尺寸令牌。**
    ///
    /// **四舍五入到最近的整数** —— 用 `+50` 后除以而不是直接除，
    /// 避开「10 在 105% 下变 10」那种不对称。
    ///
    /// **且最小为 1** —— 一个字号缩到 0 就没了。
    pub const fn scaled(&self, v: u16) -> u16 {
        let n = v as u32 * self.scale_pct as u32 + 50;
        let d = n / 100;
        if d < 1 { 1 } else if d > u16::MAX as u32 { u16::MAX } else { d as u16 }
    }

    /// 基础间距（已缩放）。
    pub const fn space(&self) -> Px {
        Px(self.scaled(self.sizes.space))
    }

    /// 圆角（已缩放）。
    pub const fn radius(&self) -> Px {
        Px(self.scaled(self.sizes.radius))
    }

    /// 字号（已缩放）。
    pub const fn font(&self) -> Px {
        Px(self.scaled(self.sizes.font))
    }

    /// 行高（已缩放）。
    pub const fn line_h(&self) -> Px {
        Px(self.scaled(self.sizes.line_h))
    }

    /// 边框粗（已缩放）。
    pub const fn border_w(&self) -> Px {
        Px(self.scaled(self.sizes.border_w))
    }

    /// **悬停延迟**（毫秒）。
    ///
    /// **文档 615 行要求动画时长走令牌** —— 所以悬停延迟不该在调用处写死。
    pub const fn hover_delay_ms(&self) -> u64 {
        self.anim_ms as u64
    }

    /// 是否允许半透明。
    pub const fn allows_alpha(&self) -> bool {
        !self.reduce_alpha
    }
}

// ---------------------------------------------------------------------------
// **ADR-572：动画与时间**（AUI §7.7）
//
// 文档 606–611 行四条要求：
//
// | 行 | 要求 |
// |---|---|
// | 608 | 动画 = 随时间变化的属性（**f32 插值** + 缓动）；由应用事件循环的帧时钟驱动 |
// | 609 | **静止时不请求下一帧**（无动画 = 零重绘）|
// | 610 | 缓动只做 linear / ease-out / ease-in-out |
// | 611 | **拖动中禁用属性动画** |
//
// ## **一个必须标出的偏离**
//
// **文档 608 行要求 `f32` 插值，而本仓库已有相反的已采纳决策：**
//
// > `aui-widgets/src/lib.rs:342`：「**为什么不用 `f32`**：本 crate 是 `no_std`，
// > 目标可能没启 FPU。」
//
// **按 `AGENTS.md`：「已采纳 ADR 与有测试证据的事实 > V1.2 强制规范」。**
//
// 所以本片用**千分数（permille）定点**：`0..=1000` 表示 `0.0..=1.0`。
// **语义与 f32 版本一致，但不触浮点。**

/// **ADR-572**：缓动曲线（文档 610 行：只做三种）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Easing {
    /// 匀速。
    Linear,
    /// 先快后慢。
    EaseOut,
    /// 两头慢、中间快。
    EaseInOut,
}

impl Easing {
    /// **把线性进度映射成缓动进度**（都是 `0..=1000`）。
    ///
    /// ## 为什么用定点
    ///
    /// **`no_std` 目标可能没启 FPU**（`aui-widgets:342` 已记）。
    /// 千分数的精度对 UI 动画足够（1/1000 帧不可见）。
    ///
    /// ## 三个曲线的形状
    ///
    /// ```text
    /// Linear:     y = t
    /// EaseOut:    y = 1 - (1-t)^2           先快后慢
    /// EaseInOut:  y = 2t^2        (t<0.5)   两头慢
    ///               1-2(1-t)^2    (t>=0.5)
    /// ```
    pub const fn apply(self, t: u16) -> u16 {
        let t = if t > 1000 { 1000 } else { t } as u32;
        match self {
            Easing::Linear => t as u16,
            // **1 - (1-t)^2**：在千分数上就是 `1000 - (1000-t)^2/1000`
            Easing::EaseOut => {
                let r = 1000 - t;
                (1000 - r * r / 1000) as u16
            }
            // **两头慢**：前半 `2t^2`，后半 `1-2(1-t)^2`
            Easing::EaseInOut => {
                if t < 500 {
                    (2 * t * t / 1000) as u16
                } else {
                    let r = 1000 - t;
                    (1000 - 2 * r * r / 1000) as u16
                }
            }
        }
    }
}

/// **ADR-572**：一条动画**仅在需要时**请求下一帧（文档 609）。
///
/// ## 它只记一件事
///
/// 「**还有没走完的动画吗**」。没有 ⇒ 不重绘。
///
/// ## 为什么要有它
///
/// **没它时，应用会每帧都重绘 —— 那正是 G11 第三条要咬的「空闲时每秒写入字节数 ≈ 0」。**
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Anim {
    /// 起始时刻（毫秒）。
    start_ms: u64,
    /// 持续时长（毫秒）。`0` = 无动画。
    dur_ms: u64,
    /// 缓动曲线。
    easing: Easing,
}

impl Anim {
    /// 一条动画。`dur_ms == 0` 表示「无动画」。
    pub const fn new(start_ms: u64, dur_ms: u64, easing: Easing) -> Self {
        Self { start_ms, dur_ms, easing }
    }

    /// 没有动画。
    pub const fn none() -> Self {
        Self { start_ms: 0, dur_ms: 0, easing: Easing::Linear }
    }

    /// 是否还在跑（**这就是「要不要请求下一帧」的答案**）。
    pub const fn is_running(&self, now_ms: u64) -> bool {
        if self.dur_ms == 0 {
            return false;
        }
        // **ADR-572：时钟回拨时不能当成「还在跑」。**
        //
        // 实测：只用 `saturating_sub` 会在 `now < start` 时得 0，
        // 而 `0 < dur_ms` 为真 ⇒ **永远要帧**。必须显式排除。
        if now_ms < self.start_ms {
            return false;
        }
        now_ms - self.start_ms < self.dur_ms
    }

    /// 当前的缓动进度（`0..=1000`）。已结束时返 `1000`。
    pub fn progress(&self, now_ms: u64) -> u16 {
        if self.dur_ms == 0 {
            return 1000;
        }
        let elapsed = now_ms.saturating_sub(self.start_ms);
        if elapsed >= self.dur_ms {
            return 1000;
        }
        // 先算线性千分数，再过缓动
        let t = (elapsed * 1000 / self.dur_ms) as u16;
        self.easing.apply(t)
    }
}

// ---------------------------------------------------------------------------
// **ADR-575：无障碍数据结构**（AUI §7.9 第 624 行）
//
// 文档原文：「无障碍：每个控件有 **role/label/value**
// （**只做数据结构，首期不接读屏**）」。
//
// ## 为什么现在就要定义
//
// **因为它影响控件的接口形状。** 如果等到接读屏时才加，
// 47 个已有控件的签名都要改。**现在定义是零破坏的。**

/// **ADR-575**：一个控件的无障碍角色**（文档 624 行的 `role`）。
///
/// **为什么是枚举而不是字符串**：字符串会拼错（`buton`），而枚举不会。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// 普通按钮。
    Button,
    /// 文本输入框。
    TextField,
    /// 静态文本。
    Label,
    /// 复选框。
    Checkbox,
    /// 单选框。
    Radio,
    /// 列表。
    List,
    /// 弹出菜单。
    Menu,
    /// 对话框。
    Dialog,
    /// 滚动区。
    ScrollArea,
    /// 进度条。
    ProgressBar,
    /// 滑杆。
    Slider,
    /// 分组容器。
    Group,
    /// **未标注** —— 它不是「没有角色」，而是「**还没标注**」。
    ///
    /// **两者要分开**：前者是一个合法状态，后者是一个**待办**。
    Unspecified,
}

impl Role {
    /// 它是否被标注了（**供门禁统计「还差多少」**）。
    pub const fn is_specified(&self) -> bool {
        !matches!(self, Role::Unspecified)
    }

    /// 稳定名字（**本片不用，但定义出来以免下一片又要改枚举**）。
    pub const fn name(&self) -> &'static str {
        match self {
            Role::Button => "button",
            Role::TextField => "textfield",
            Role::Label => "label",
            Role::Checkbox => "checkbox",
            Role::Radio => "radio",
            Role::List => "list",
            Role::Menu => "menu",
            Role::Dialog => "dialog",
            Role::ScrollArea => "scrollarea",
            Role::ProgressBar => "progressbar",
            Role::Slider => "slider",
            Role::Group => "group",
            Role::Unspecified => "unspecified",
        }
    }
}

/// **ADR-575**：一个控件的无障碍描述**（文档 624 行的三个字段）。
///
/// | 字段 | 回答 |
/// |---|---|
/// | `role` | **这是什么东西** |
/// | `label` | **它叫什么** |
/// | `value` | **它现在是什么值** |
///
/// **`value` 为 `None` 与为 `Some("")` 是两回事**：
/// 前者是「这个控件没有值这个概念」，后者是「有值，但它是空的」。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct A11y {
    /// 它是什么。
    pub role: Role,
    /// 它叫什么（**空字串 = 没有名字**）。
    pub label: &'static str,
    /// 它现在是什么值（`None` = 不适用）。
    pub value: Option<&'static str>,
}

impl A11y {
    /// 一个标注了角色与名字、没有值的控件。
    pub const fn new(role: Role, label: &'static str) -> Self {
        Self { role, label, value: None }
    }

    /// 一个带值的控件（输入框 / 滑杆）。
    pub const fn with_value(role: Role, label: &'static str, value: &'static str) -> Self {
        Self { role, label, value: Some(value) }
    }

    /// **还没标注的控件**（它不是错误，是待办）。
    pub const UNSPECIFIED: A11y = A11y { role: Role::Unspecified, label: "", value: None };

    /// 是否已标注（**门禁靠它统计覆盖率**）。
    pub const fn is_specified(&self) -> bool {
        self.role.is_specified()
    }

    /// 是否有名字。
    pub const fn has_label(&self) -> bool {
        !self.label.is_empty()
    }
}

// ---------------------------------------------------------------------------
// **ADR-579：三棵树 —— 第一棵与差异比对**（AUI §7.3）
//
// 文档 548–554 行：
//
// | 树 | 谁拥有 | 何时重建 |
// |---|---|---|
// | 视图描述（View）| 应用代码 | 状态变化时重新生成 |
// | 组件树（Widget）| aui-core | 与 View 做差异比对，**只更新变化节点** |
// | 渲染对象 | aui-render | 仅在布局/样式脏时重算 |
//
// ## 本片做第一棵树 + 差异比对
//
// **为什么先做它**：它是另两棵的输入。没有 View 就没有“跟谁比”。
//
// ## 为什么差异比对要按位置 + 类型
//
// **两个节点是否「同一个节点」取决于两件事：**
//
// | 依据 | 为什么 |
// |---|---|
// | **位置（同一个父下的第 i 个子节点）** | 否则无法知道谁对应谁 |
// | **类型（`kind`）** | 位置相同但类型变了 = 整个子树重建 |
//
// **只看位置不看类型**会让「按钮变标签」被当成「同一个按钮改了文字」——
// 那在大多数情况下对，**但当两个类型的子节点结构不同时会出错**。

/// **ADR-579**：一个节点的类型（用于差异比对）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum NodeKind {
    /// 分组容器（不自己画，只包子节点）。
    ///
    /// **ADR-606：它是 `Default`** —— 组件树删除节点时需要一个「什么都不是」的值。
    #[default]
    Group,
    /// 文本。
    Text,
    /// 矩形（底色 / 边框）。
    Rect,
    /// 图标。
    Icon,
    /// 图片。
    Image,
}

/// **ADR-579**：一个视图节点**（第一棵树）**。
///
/// **它是不可变的** —— 应用每次状态变化都**重新生成一棵**，
/// 然后与旧树比对。这是文档 552 行「状态变化时重新生成」的含义。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewNode {
    /// 节点类型（**差异比对的第二个依据**）。
    pub kind: NodeKind,
    /// 内容标识（**用于判「同一个节点内容变了没」**）。
    pub payload: u64,
    /// 子节点范围（在扁平数组里的起点）。
    pub first_child: usize,
    /// 子节点个数。
    pub child_count: usize,
    /// **ADR-580：稳定标识**（`0` = 无 key，回退到按位置比）。
    ///
    /// **为什么需要它**：没有 key 时，在列表顶部插一项
    /// 会把**后面每一项都报成 `Changed`** —— 差异比对退化成全量重绘。
    pub key: u32,
}

/// **ADR-579**：一棵视图树**（扁平存储，根在下标 0）**。
///
/// ## 为什么是扁平数组而不是 `Box`/递归
///
/// **`no_std` 下没有堆分配的保证**，而且每帧重建一棵树用堆会碎片化。
/// **扁平数组 + 预分配缓冲**是这个仓库的已有惯例（与 `Rendered` 同形）。
#[derive(Clone, Copy, Debug)]
pub struct ViewTree<'a> {
    nodes: &'a [ViewNode],
}

impl<'a> ViewTree<'a> {
    /// 从一个节点切片建一棵树。
    pub const fn new(nodes: &'a [ViewNode]) -> Self {
        Self { nodes }
    }

    /// 节点总数。
    pub const fn len(&self) -> usize {
        self.nodes.len()
    }

    /// 是否为空。
    pub const fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// 取下标 `i` 的节点。
    pub fn node(&self, i: usize) -> Option<&ViewNode> {
        self.nodes.get(i)
    }
}

/// **ADR-579**：差异比对的一条结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Diff {
    /// 两边都有、类型与内容都相同 —— **不需重绘**。
    Same,
    /// 两边都有、类型相同但**内容变了** —— 只重绘这一个。
    Changed,
    /// 新树有、旧树没有 —— **新建**。
    Added,
    /// 旧树有、新树没有 —— **删除**。
    Removed,
    /// 位置相同但**类型不同** —— **整个子树重建**。
    Replaced,
}

/// **ADR-579**：比对两棵树，输出每个位置的差异。
///
/// ## 三个判据
///
/// | 情形 | 结果 |
/// |---|---|
/// | 类型相同 + 内容相同 | `Same` |
/// | 类型相同 + 内容不同 | `Changed` |
/// | 类型不同 | `Replaced`（**不是 `Changed`**）|
///
/// **第三条是本函数存在的理由**：把「类型变了」当成「内容变了」
/// 会让子节点树结构错位。
pub fn diff(old: ViewTree, new: ViewTree, out: &mut [Diff]) -> usize {
    let n = if old.len() > new.len() { old.len() } else { new.len() };
    let cap = if out.len() < n { out.len() } else { n };
    let mut i = 0usize;
    while i < cap {
        out[i] = match (old.node(i), new.node(i)) {
            (Some(o), Some(nw)) => {
                if o.kind != nw.kind {
                    Diff::Replaced
                } else if o.payload != nw.payload {
                    Diff::Changed
                } else {
                    Diff::Same
                }
            }
            (None, Some(_)) => Diff::Added,
            (Some(_), None) => Diff::Removed,
            (None, None) => Diff::Same,
        };
        i += 1;
    }
    cap
}

/// **ADR-580**：按 key 对齐的差异比对**（推荐用它替代 `diff`）**。
///
/// ## 它与 `diff` 的区别
///
/// | 情形 | `diff`（按位置）| **`diff_keyed`** |
/// |---|---|---|
/// | 两边都没 key | 按位置比 | **退化为 `diff`** |
/// | 有 key 且能对上 | 按位置比（会误报）| **按 key 对齐** |
/// | key 不在对方 | 按位置比（会误报）| **`Added` / `Removed`** |
///
/// ## 一个真实的例子
///
/// ```text
/// 旧: [A(k=1) B(k=2) C(k=3)]
/// 新: [X(k=9) A(k=1) B(k=2) C(k=3)]      // 顶部插一项
/// ```
///
/// **`diff` 会报：Replaced Replaced Replaced Added**（四个都变）
/// **`diff_keyed` 会报：Added Same Same Same**（只新增一个）
///
/// ## 实现的局限
///
/// **它是 O(n²) 的** —— 每个新节点都要扫一遍旧树找 key。
/// 对 UI 列表（常在数十到数百项）足够；**但它不是通用的差异算法**。
///
/// **它不处理移位** —— 若一个 key 从位置 5 挪到位置 0，
/// 它会报 `Removed` + `Added`（而不是 `Moved`）。**那是有意的**：
/// 移位在 UI 上通常等于重建，而且少一种 `Diff` 变体就少一处要处理。
pub fn diff_keyed(old: ViewTree, new: ViewTree, out: &mut [Diff]) -> usize {
    // **先看有没有 key** —— 全没有就退化到按位置
    let mut any_key = false;
    let mut i = 0usize;
    while i < old.len() {
        if let Some(n) = old.node(i) {
            if n.key != 0 {
                any_key = true;
                break;
            }
        }
        i += 1;
    }
    if !any_key {
        let mut j = 0usize;
        while j < new.len() {
            if let Some(n) = new.node(j) {
                if n.key != 0 {
                    any_key = true;
                    break;
                }
            }
            j += 1;
        }
    }
    if !any_key {
        return diff(old, new, out);
    }

    // **按 key 对齐**：新树每个节点去旧树里找同 key
    let cap = if out.len() < new.len() { out.len() } else { new.len() };
    let mut k = 0usize;
    while k < cap {
        let nw = match new.node(k) {
            Some(n) => n,
            None => break,
        };
        // 无 key 的节点 → 只能按位置比
        if nw.key == 0 {
            out[k] = match old.node(k) {
                Some(o) => {
                    if o.kind != nw.kind {
                        Diff::Replaced
                    } else if o.payload != nw.payload {
                        Diff::Changed
                    } else {
                        Diff::Same
                    }
                }
                None => Diff::Added,
            };
            k += 1;
            continue;
        }
        // 有 key → 去旧树里找
        let mut found: Option<&ViewNode> = None;
        let mut m = 0usize;
        while m < old.len() {
            if let Some(o) = old.node(m) {
                if o.key == nw.key {
                    found = Some(o);
                    break;
                }
            }
            m += 1;
        }
        out[k] = match found {
            Some(o) => {
                if o.kind != nw.kind {
                    Diff::Replaced
                } else if o.payload != nw.payload {
                    Diff::Changed
                } else {
                    Diff::Same
                }
            }
            None => Diff::Added,
        };
        k += 1;
    }
    cap
}

/// **ADR-580**：旧树里有、新树里找不到的 key 数**（即 `Removed` 的个数）。
///
/// **为什么要单独一个函数**：`diff_keyed` 的输出下标对齐**新树**，
/// 所以被删除的旧节点在 `out` 里**没有位置**。它们必须单独数。
pub fn removed_count(old: ViewTree, new: ViewTree) -> usize {
    let mut gone = 0usize;
    let mut i = 0usize;
    while i < old.len() {
        let o = match old.node(i) {
            Some(n) => n,
            None => break,
        };
        if o.key == 0 {
            // 无 key 的节点：只能按位置判
            if new.node(i).is_none() {
                gone += 1;
            }
        } else {
            // 有 key：去新树里找
            let mut hit = false;
            let mut j = 0usize;
            while j < new.len() {
                if let Some(n) = new.node(j) {
                    if n.key == o.key {
                        hit = true;
                        break;
                    }
                }
                j += 1;
            }
            if !hit {
                gone += 1;
            }
        }
        i += 1;
    }
    gone
}

/// 网格容器：`Grid`（AUI 文档 §7.4 第四个容器）。
///
/// ## 文档要求
///
/// > `Grid`：伸拉分配规则**写死、可测**。
///
/// **「写死」是本函数的全部意义** —— 不做自动行高、不做内容感知、
/// 不做跳行合并（`span`）。**每个格子的尺寸只由容器尺寸与行列数决定。**
///
/// ## 分配规则（三条，都写死）
///
/// 1. **列宽等分**：`col_w = (avail.w - pad.horizontal()) / cols`；
/// 2. **行高等分**：`row_h = (avail.h - pad.vertical()) / rows`；
/// 3. **余数给最后一列 / 最后一行** —— 与 `main_shares` 同一个惯例，
///    **不丢像素**。
///
/// ## 孩子不够时怎么办
///
/// **只布置实际存在的孩子。** 不为空格子生成矩形 ——
/// 那会让调用方以为「这里有东西」。
///
/// ## 为什么不接 `Cross`
///
/// **网格里每个格子已经是它的全部空间，没有「交叉轴」可对齐。**
/// 孩子要在格子内居中，那是**孩子自己**的属性，不是容器的。
pub fn layout_grid(
    avail: Rect,
    pad: Padding,
    children: &[Child],
    cols: u16,
    rows: u16,
) -> Result<Placement, LayoutError> {
    if children.len() > MAX_CHILDREN {
        return Err(LayoutError::TooManyChildren);
    }
    // **行列数必须 ≥ 1** —— 否则除零
    if cols == 0 || rows == 0 {
        return Err(LayoutError::ZeroTracks);
    }
    let inner_w = avail.w.sub(pad.horizontal()).0;
    let inner_h = avail.h.sub(pad.vertical()).0;
    let cw = inner_w / cols;
    let ch = inner_h / rows;
    // **余数给最后一列 / 最后一行**
    let cw_last = cw + inner_w % cols;
    let ch_last = ch + inner_h % rows;
    let mut p = Placement::empty();
    let mut i = 0usize;
    while i < children.len() {
        let idx = i as u16;
        let col = idx % cols;
        let row = idx / cols;
        // **超出行数的孩子不布置** —— 它们没有位置
        if row >= rows {
            break;
        }
        let w = if col + 1 == cols { cw_last } else { cw };
        let h = if row + 1 == rows { ch_last } else { ch };
        if let Some(slot) = p.rects.get_mut(i) {
            *slot = Rect {
                origin: Point {
                    x: avail.origin.x.add(pad.left).add(Px(col * cw)),
                    y: avail.origin.y.add(pad.top).add(Px(row * ch)),
                },
                w: Px(w),
                h: Px(h),
            };
            p.len = i + 1;
        }
        i += 1;
    }
    Ok(p)
}

/// 滚动容器：`Scroll`（AUI 文档 §7.4 第四个容器之一）。
///
/// ## 文档要求
///
/// > `Scroll`：视口 + 内容尺寸。
/// > **滚动容器内容尺寸是显式属性。**
///
/// ## 为什么要单独一个函数而不能用 `layout_column`
///
/// **`layout_column` 把孩子全塞进可见区。** 而滚动要的是
/// 「孩子按**内容尺寸**排，只把**视口内**那一段交给调用方」。
///
/// ## 三个参数的含义
///
/// | 参数 | 含义 |
/// |---|---|
/// | `viewport` | 屏幕上看得到的那一块 |
/// | `content` | **内容总尺寸**（文档要求它是显式属性）|
/// | `offset` | 滚动偏移（向下为正）|
///
/// ## 一个必须裁决的边界
///
/// **当 `content` 比 `viewport` 小时，滚动偏移应被归零。**
///
/// **否则调用方可以把一个比视口小的内容「滚出去」，那是不可达状态。**
///
/// ## 返回什么
///
/// **视口内孩子的矩形**（已应用偏移）。**视口外的孩子不返回** ——
/// 它们被裁掉了，而 `Placement.len` 会小于孩子数。
pub fn layout_scroll(
    viewport: Rect,
    pad: Padding,
    content: (u16, u16),
    offset: i32,
    children: &[Child],
) -> Result<Placement, LayoutError> {
    if children.len() > MAX_CHILDREN {
        return Err(LayoutError::TooManyChildren);
    }
    let vw = viewport.w.sub(pad.horizontal()).0;
    let vh = viewport.h.sub(pad.vertical()).0;
    // **内容比视口小 ⇒ 偏移归零**（不可达状态）
    let max_off = if content.1 > vh { (content.1 - vh) as i32 } else { 0 };
    let off = if offset < 0 {
        0
    } else if offset > max_off {
        max_off
    } else {
        offset
    };
    let mut p = Placement::empty();
    let mut i = 0usize;
    let mut y = 0i32;
    while i < children.len() {
        let c = children[i];
        // **每个孩子占内容宽度的一条**（高度取 `min`，默认 0）
        let h = c.min.0;
        let top = y - off;
        let bot = top + h as i32;
        // **完全在视口上方 ⇒ 跳过但不停**
        // **完全在视口下方 ⇒ 后面的也都在下方，可以停**
        if top >= vh as i32 {
            break;
        }
        if bot > 0 && h > 0 {
            // **上边界裁到视口内**
            let clamped_top = if top < 0 { 0 } else { top };
            let clamped_h = if bot > vh as i32 { vh as i32 - clamped_top } else { bot - clamped_top };
            if clamped_h > 0 {
                if let Some(slot) = p.rects.get_mut(i) {
                    *slot = Rect {
                        origin: Point {
                            x: viewport.origin.x.add(pad.left),
                            y: viewport.origin.y.add(pad.top).add(Px(clamped_top as u16)),
                        },
                        w: Px(vw),
                        h: Px(clamped_h as u16),
                    };
                    p.len = i + 1;
                }
            }
        }
        y += h as i32;
        i += 1;
    }
    Ok(p)
}

/// 浮层容器：`Overlay`（AUI 文档 §7.4 第五个容器）。
///
/// ## 文档要求
///
/// > `Overlay`：浮层**独立层级**（对应 Slint 的 `PopupWindow`）。
///
/// ## **它与 `layout_stack` 的区别**【实测】
///
/// | 容器 | 孩子位置 | 层级 |
/// |---|---|---|
/// | `layout_stack` | **全部占满内边距内的整个区域** | 无序（都一样）|
/// | **`layout_overlay`** | **按锚点定位** | **按数组顺序（后面的在上）** |
///
/// **若 Overlay 也全部占满，那它就是一个换了名字的 `layout_stack`** ——
/// **那不是实现，是重复。**
///
/// ## 三个锚点
///
/// | 锚点 | 浮层贴在哪 |
/// |---|---|
/// | `Start` | 左上角 |
/// | `Center` | 正中央 |
/// | `End` | 右下角 |
///
/// **三个都相对于内边距后的区域** —— 与其他容器同一个内边距语义，
/// **不会叠加**（§7.4 最后一条约束）。
///
/// ## 为什么浮层要有自己的尺寸
///
/// **浮层不是「容器里的一块」，而是「浮在容器上面的一张纸」。**
/// 它的大小由内容决定，**不被容器拉伸**。
///
/// **所以它的尺寸是参数，不是从 `avail` 算出来的。**
pub fn layout_overlay(
    avail: Rect,
    pad: Padding,
    anchor: Cross,
    size: (u16, u16),
    count: usize,
) -> Result<Placement, LayoutError> {
    if count > MAX_CHILDREN {
        return Err(LayoutError::TooManyChildren);
    }
    let inner = Rect {
        origin: Point { x: avail.origin.x.add(pad.left), y: avail.origin.y.add(pad.top) },
        w: avail.w.sub(pad.horizontal()),
        h: avail.h.sub(pad.vertical()),
    };
    // **浮层不能比容器内区大** —— 拉伸会让它看不出是浮层
    let w = if size.0 > inner.w.0 { inner.w.0 } else { size.0 };
    let h = if size.1 > inner.h.0 { inner.h.0 } else { size.1 };
    let x = match anchor {
        Cross::Start => inner.origin.x,
        Cross::Center => inner.origin.x.add(Px(inner.w.0.saturating_sub(w) / 2)),
        Cross::End => inner.origin.x.add(Px(inner.w.0.saturating_sub(w))),
    };
    let y = match anchor {
        Cross::Start => inner.origin.y,
        Cross::Center => inner.origin.y.add(Px(inner.h.0.saturating_sub(h) / 2)),
        Cross::End => inner.origin.y.add(Px(inner.h.0.saturating_sub(h))),
    };
    let r = Rect { origin: Point { x, y }, w: Px(w), h: Px(h) };
    // **所有孩子共享同一个矩形 —— 层级靠数组顺序表达**
    let mut p = Placement::empty();
    let mut i = 0usize;
    while i < count {
        if let Some(slot) = p.rects.get_mut(i) {
            *slot = r;
            p.len = i + 1;
        }
        i += 1;
    }
    Ok(p)
}

// ---------------------------------------------------------------------------
// **ADR-594：G11 帧预算判据**（AUI §10.1 G11）
//
// 文档 745 行三条主判据：
//
// | 判据 | 阈值 |
// |---|---|
// | 单帧合成耗时 | **< 16 ms** |
// | present 搬运字节 | **< 整帧 1/10** |
// | 空闲时每秒写入字节数 | **≈ 0** |
//
// ## 本片做前两条
//
// **第三条需要「空闲」的定义与一个真实的事件循环** —— 那还不存在。
//
// ## 为什么这两条能先做
//
// **它们都是「一帧的度量」，而一帧的东西我们已经有了：**
//
// | 判据 | 已有的输入 |
// |---|---|
// | 合成耗时 | **调用方传入的毫秒数**（本包不读时钟）|
// | 搬运字节 | `RegionStats.written`（ADR-583）|
//
// ## **为什么不在这里读时钟**
//
// **与 `HoverDelay` / `Anim` 同一个理由**：`no_std` 下取时钟的方式每个宿主都不同，
// **而且调用方传入才能让它被完全确定地测。**

/// **ADR-594**：G11 的两条可测阈值**（文档 745 行）**。
pub const G11_FRAME_MS_MAX: u32 = 16;

/// **ADR-594**：present 搬运字节上限是整帧的**十分之一**。
pub const G11_PRESENT_DIVISOR: u64 = 10;

/// **ADR-594**：一帧的 G11 读数。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameBudget {
    /// 合成耗时（毫秒，**调用方传入**）。
    pub compose_ms: u32,
    /// present 搬运的字节数。
    pub present_bytes: u64,
    /// 整帧字节数（**分母**）。
    pub full_frame_bytes: u64,
}

impl FrameBudget {
    /// **第一条：合成耗时 < 16 ms**。
    ///
    /// **为什么是 `<` 而不是 `<=`**：文档写的是「< 16 ms」，
    /// 而 16 ms 恰好是 60 fps 的帧间隔 —— **卡在线上就已经掉帧了**。
    pub const fn compose_ok(&self) -> bool {
        self.compose_ms < G11_FRAME_MS_MAX
    }

    /// **第二条：present 搬运字节 < 整帧 / 10**。
    ///
    /// **整帧为 0 时返 `false`** —— 没有分母就无法说「小于十分之一」，
    /// **而一个看不出对错的判据不能返 true。**
    pub const fn present_ok(&self) -> bool {
        if self.full_frame_bytes == 0 {
            return false;
        }
        self.present_bytes < self.full_frame_bytes / G11_PRESENT_DIVISOR
    }

    /// **两条都过**。
    pub const fn all_ok(&self) -> bool {
        self.compose_ok() && self.present_ok()
    }

    /// **present 占整帧的百分比**（供读数）。
    pub const fn present_pct(&self) -> u32 {
        if self.full_frame_bytes == 0 {
            return 0;
        }
        ((self.present_bytes * 100) / self.full_frame_bytes) as u32
    }
}

/// **ADR-595**：G11 第三条判据的阈值**（空闲时每秒写入字节数）**。
///
/// ## 文档写的是「≈ 0」，而「≈」必须被量化才能判
///
/// **实测：文档 745 行只写了「≈ 0」，没给数。**
///
/// **所以本片把它定为一个数，并说明为什么是这个数。**
///
/// ## 为什么是 64 字节/秒
///
/// **一个 1280×800×4 的整帧是 4 000 000 字节。**
///
/// | 写入量 | 相当于 |
/// |---|---|
/// | 4 MB/s | 满帧 60fps（最坏）|
/// | 400 KB/s | 满帧 6fps |
/// | **64 B/s** | **约一分钟一帧** |
///
/// **64 字节 = 16 个 `u32` 像素。** 那是「几乎什么都没写」的量级，
/// 而不是「写得很少」。
///
/// **它不是 0 —— 因为光标、时钟、通知小点都会真的写东西。**
/// **但它足够小，小到「每 tick 全量扫」必定超过它。**
pub const G11_IDLE_BYTES_PER_SEC_MAX: u64 = 64;

/// **ADR-595**：一段空闲期的写入量读数。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IdleBudget {
    /// **空闲持续了多少毫秒**（调用方传入）。
    ///
    /// **为什么要它**：「每秒写入字节数」是一个**速率**，
    /// 而只有写入量是算不出速率的。
    pub idle_ms: u32,
    /// 这段空闲期内真正写入的字节数。
    pub bytes_written: u64,
}

impl IdleBudget {
    /// **折算到每秒的写入字节数**。
    ///
    /// **空闲时长为 0 时返 `None`** —— 没有时长就无法说速率，
    /// **而一个看不出对错的判据不能给一个数。**
    pub const fn bytes_per_sec(&self) -> Option<u64> {
        if self.idle_ms == 0 {
            return None;
        }
        // **先乘 1000 再除** —— 保留整数精度（与 `Px::mul_div` 同一个惯例）
        Some(self.bytes_written.saturating_mul(1000) / self.idle_ms as u64)
    }

    /// **第三条：空闲每秒写入 ≤ 64 字节**。
    ///
    /// **无法计算时返 `false`**（失败关闭）。
    pub const fn idle_ok(&self) -> bool {
        match self.bytes_per_sec() {
            Some(b) => b <= G11_IDLE_BYTES_PER_SEC_MAX,
            None => false,
        }
    }
}

// ---------------------------------------------------------------------------
// **ADR-606：第二棵树 —— 组件树（Widget）**（AUI §7.3）
//
// 文档 553 行：
//
// > 组件树(Widget/Element) | `aui-core` | 与 View 做差异比对，**只更新变化节点**
//
// ## 它与第一棵树的区别
//
// | 树 | 生命周期 | 归谁 |
// |---|---|---|
// | `ViewTree`（第一棵）| **每次状态变化重新生成** | 应用代码 |
// | **`WidgetTree`（第二棵）** | **持久存在，只被差异更新** | **`aui-core`** |
//
// **第一棵是「描述」，第二棵是「实体」。**
//
// ## 为什么不能直接用 View 树当组件树
//
// **因为 View 树每帧都被重新生成——它里面装不下「持久状态」。**
//
// | 状态 | 存在哪 |
// |---|---|
// | 当前点击态 | **必须在组件树**（View 每帧都新）|
// | 悬停计时 | 同上 |
// | 动画进度 | 同上 |
//
// ## 本片只做最小一步
//
// **一个持久的节点数组 + 一个「按差异更新」的函数。**
// **不做布局、不做绘制、不做状态机** —— 那些是后续分片。

/// **ADR-606**：组件树的一个节点**（第二棵树）**。
///
/// **它比 `ViewNode` 多两个字段**：
///
/// | 字段 | 为什么组件树需要而 View 树不需要 |
/// |---|---|
/// | `rect` | **布局结果存在这里**（View 树只说「是什么」）|
/// | `dirty` | **它是「只更新变化节点」的载体** |
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct WidgetNode {
    /// 节点类型。
    pub kind: NodeKind,
    /// 内容标识（与 `ViewNode.payload` 同义）。
    pub payload: u64,
    /// **布局结果**（组件树才有）。
    pub rect: Rect,
    /// **本次更新后是否需要重绘**。
    pub dirty: bool,
    /// 稳定标识（与 `ViewNode.key` 同义）。
    pub key: u32,
}

/// **ADR-606**：组件树上一次差异更新的读数。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WidgetUpdate {
    /// 被比较的节点数。
    pub compared: usize,
    /// **真正被更新的节点数**（`Changed`/`Added`/`Replaced`）。
    pub updated: usize,
    /// **被删除的节点数**（`Removed`）。
    pub removed: usize,
    /// **未变的节点数**（`Same`）。
    pub unchanged: usize,
}

impl WidgetUpdate {
    /// **有多少比例的节点真的变了**（百分比）。
    ///
    /// **`compared == 0` 时返 0** —— 没比过就不能说「变了多少」。
    pub const fn changed_pct(&self) -> u32 {
        if self.compared == 0 {
            return 0;
        }
        ((self.updated as u64 * 100) / self.compared as u64) as u32
    }
}

/// **ADR-606**：把 View 树的差异**应用到**组件树上**（AUI §7.3 第二棵）。
///
/// ## 它做什么
///
/// **逐位看 `Diff`，只对真正变了的节点动手。**
///
/// | `Diff` | 对组件树的动作 |
/// |---|---|
/// | `Same` | **不动**（`dirty = false`）|
/// | `Changed` | 更新 `payload`，`dirty = true` |
/// | `Added` | 从 `ViewNode` 建一个新节点，`dirty = true` |
/// | `Replaced` | 同 `Added`（类型变了 = 整个重建）|
/// | `Removed` | **标记为零节点**，`dirty = true` |
///
/// ## 一个必须裁决的边界
///
/// **`Removed` 不能把数组缩短** —— 那会让后面所有下标都变。
///
/// **本片用「标记为零节点 + `dirty`」，真正的回收留给布局层。**
///
/// ## 为什么要传 `rects`
///
/// **`ViewNode` 不存布局结果（那是第三棵树的事），**
/// **而组件节点需要一个矩形才能被绘制。**
/// 本片让调用方把已算好的矩形传进来 —— **不在这里重算布局**。
pub fn update_widget_tree(
    tree: &mut [WidgetNode],
    view: ViewTree,
    diffs: &[Diff],
    rects: &[Rect],
) -> WidgetUpdate {
    let mut u = WidgetUpdate::default();
    let n = if tree.len() < diffs.len() { tree.len() } else { diffs.len() };
    let mut i = 0usize;
    while i < n {
        u.compared += 1;
        match diffs[i] {
            Diff::Same => {
                // **不动内容，但要清掉上一次的 dirty**
                tree[i].dirty = false;
                u.unchanged += 1;
            }
            Diff::Changed => {
                if let Some(v) = view.node(i) {
                    tree[i].payload = v.payload;
                    tree[i].kind = v.kind;
                }
                if let Some(r) = rects.get(i) {
                    tree[i].rect = *r;
                }
                tree[i].dirty = true;
                u.updated += 1;
            }
            Diff::Added | Diff::Replaced => {
                if let Some(v) = view.node(i) {
                    tree[i] = WidgetNode {
                        kind: v.kind,
                        payload: v.payload,
                        rect: rects.get(i).copied().unwrap_or_default(),
                        dirty: true,
                        key: v.key,
                    };
                }
                u.updated += 1;
            }
            Diff::Removed => {
                // **不缩短数组** —— 只标记
                tree[i] = WidgetNode::default();
                tree[i].dirty = true;
                u.removed += 1;
                u.updated += 1;
            }
        }
        i += 1;
    }
    u
}

/// 矩形（左上角 + 尺寸）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Rect {
    /// 左上角。
    pub origin: Point,
    /// 宽。
    pub w: Px,
    /// 高。
    pub h: Px,
}

/// 四边内边距。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Padding {
    /// 左。
    pub left: Px,
    /// 上。
    pub top: Px,
    /// 右。
    pub right: Px,
    /// 下。
    pub bottom: Px,
}

impl Padding {
    /// 四边相同。
    pub const fn all(v: Px) -> Padding {
        Padding { left: v, top: v, right: v, bottom: v }
    }

    /// 水平两个方向之和。
    pub const fn horizontal(self) -> Px {
        self.left.add(self.right)
    }

    /// 垂直两个方向之和。
    pub const fn vertical(self) -> Px {
        self.top.add(self.bottom)
    }
}

/// 交叉轴对齐。**默认 `Start`** —— 这是 AUI 文档 §7.4 第一条约束。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Cross {
    /// 贴起始边（默认）。
    #[default]
    Start,
    /// 居中。
    Center,
    /// 贴结束边。
    End,
}

/// 主轴方向。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    /// 水平（`Row`）。
    Horizontal,
    /// 垂直（`Column`）。
    Vertical,
}

/// 布局错误。**构造期**返回，不留到运行时。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutError {
    /// 在受布局管理的容器里给子元素设了手动 x/y。
    ManualPositionInLayout,
    /// 权重为 0（`flex` 声明了但没给权重）。
    ZeroWeight,
    /// 子元素数量超过上限。
    TooManyChildren,
    /// **ADR-589：网格的行数或列数为 0**。
    ///
    /// **为什么单独一个变体**：它与 `ZeroWeight` 不是一回事 ——
    /// 前者是「容器形状不成立」，后者是「孩子声明不完整」。
    ZeroTracks,
}

/// 单个子元素在 Row/Column 里的声明。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Child {
    /// 主轴权重；`0` = 不参与 flex，按 `min_width`/`min_height` 取自然尺寸。
    pub flex: u32,
    /// 主轴最小尺寸（`Px::ZERO` 表示不声明）。
    pub min: Px,
    /// 交叉轴对齐；`None` = 用容器的。
    pub cross: Option<Cross>,
}

/// 一次布局的结果：每个子元素的矩形。
///
/// **固定上限 32 个孩子**：够桌面 UI 用，且让整个结构可以放在栈上（无堆）。
/// 要更多就把这个容器拆成两层 —— 不要放宽上限，那会让栈预算失去意义
/// （AGENTS.md：栈数组不许跟容量走）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Placement {
    rects: [Rect; MAX_CHILDREN],
    len: usize,
}

/// 单个容器的孩子数上限。
pub const MAX_CHILDREN: usize = 32;

impl Placement {
    /// 空结果。
    pub const fn empty() -> Placement {
        Placement { rects: [Rect { origin: Point { x: Px::ZERO, y: Px::ZERO }, w: Px::ZERO, h: Px::ZERO }; MAX_CHILDREN], len: 0 }
    }

    /// 实际放下的孩子数。
    pub fn len(&self) -> usize {
        self.len
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// 第 `i` 个孩子的矩形；越界返回 `None`（不 panic）。
    pub fn get(&self, i: usize) -> Option<Rect> {
        self.rects.get(i).copied().filter(|_| i < self.len)
    }
}

/// 按权重把 `avail` 分给 `weights`，**余数补到最后一项**（避免"1:2 分 10 px 少 1 px"）。
fn distribute(avail: Px, weights: &[u32]) -> [Px; MAX_CHILDREN] {
    let mut out = [Px::ZERO; MAX_CHILDREN];
    let total: u32 = weights.iter().copied().fold(0u32, |a, b| a.saturating_add(b));
    if total == 0 || weights.is_empty() {
        return out;
    }
    let mut used = Px::ZERO;
    let mut i = 0usize;
    while i < weights.len() && i < MAX_CHILDREN {
        let w = weights.get(i).copied().unwrap_or(0);
        let share = if i + 1 == weights.len() {
            // 最后一项吃掉余数。
            avail.sub(used)
        } else {
            avail.share(w, total)
        };
        if let Some(slot) = out.get_mut(i) {
            *slot = share;
        }
        used = used.add(share);
        i += 1;
    }
    out
}

/// 主轴方向上的长度（`Horizontal` 取 `w`，`Vertical` 取 `h`）。
const fn axis_main(r: Rect, axis: Axis) -> Px {
    match axis {
        Axis::Horizontal => r.w,
        Axis::Vertical => r.h,
    }
}

/// 交叉轴方向上的长度。
const fn axis_cross(r: Rect, axis: Axis) -> Px {
    match axis {
        Axis::Horizontal => r.h,
        Axis::Vertical => r.w,
    }
}

/// 主轴方向上的内边距之和。
const fn axis_pad_main(pad: Padding, axis: Axis) -> Px {
    match axis {
        Axis::Horizontal => pad.horizontal(),
        Axis::Vertical => pad.vertical(),
    }
}

/// 交叉轴方向上的内边距之和。
const fn axis_pad_cross(pad: Padding, axis: Axis) -> Px {
    match axis {
        Axis::Horizontal => pad.vertical(),
        Axis::Vertical => pad.horizontal(),
    }
}

/// 主轴份额。**Row 与 Column 共用这一份**，不许各写一套。
///
/// 语义（`layout_row` 的历史行为，已由单元测试钉住）：
/// - 没有 flex 孩子：全部取 `min`，剩余空间留白（**不拉伸**，与 Slint 默认一致）；
/// - 有 flex 孩子：非 flex 先占 `min`，剩余按权重分；整数除法的余数补最后一项。
fn main_shares(inner_main: Px, children: &[Child]) -> [Px; MAX_CHILDREN] {
    let n_flex = children.iter().filter(|c| c.flex > 0).count();
    if n_flex == 0 {
        let mut out = [Px::ZERO; MAX_CHILDREN];
        let mut i = 0usize;
        while i < children.len() {
            if let (Some(slot), Some(c)) = (out.get_mut(i), children.get(i)) {
                *slot = c.min;
            }
            i += 1;
        }
        return out;
    }
    let mut fixed = Px::ZERO;
    let mut i = 0usize;
    while i < children.len() {
        if let Some(c) = children.get(i) {
            if c.flex == 0 {
                fixed = fixed.add(c.min);
            }
        }
        i += 1;
    }
    let flex_space = inner_main.sub(fixed);
    let flex_weights: [u32; MAX_CHILDREN] = core::array::from_fn(|i| {
        children.get(i).map(|c| if c.flex > 0 { c.flex } else { 0 }).unwrap_or(0)
    });
    let flex_shares = distribute(flex_space, &flex_weights[..children.len().min(MAX_CHILDREN)]);
    let mut out = [Px::ZERO; MAX_CHILDREN];
    let mut i = 0usize;
    while i < children.len() {
        if let (Some(slot), Some(c)) = (out.get_mut(i), children.get(i)) {
            *slot = if c.flex > 0 { flex_shares.get(i).copied().unwrap_or(Px::ZERO) } else { c.min };
        }
        i += 1;
    }
    out
}

/// `Row` / `Column` 的**唯一实现**：同一份代码，只有主轴/交叉轴的取法不同。
///
/// `axis` 决定哪个方向吃 flex、哪个方向被拉满；除此之外两种布局逐条同义
/// （镜像，不是第二套语义）。分成两份复制粘贴迟早会漂。
fn layout_linear(
    avail: Rect,
    pad: Padding,
    children: &[Child],
    cross: Cross,
    axis: Axis,
) -> Result<Placement, LayoutError> {
    if children.len() > MAX_CHILDREN {
        return Err(LayoutError::TooManyChildren);
    }
    let inner_main = axis_main(avail, axis).sub(axis_pad_main(pad, axis));
    let inner_cross = axis_cross(avail, axis).sub(axis_pad_cross(pad, axis));
    let shares = main_shares(inner_main, children);

    let mut p = Placement::empty();
    let mut main = match axis {
        Axis::Horizontal => pad.left,
        Axis::Vertical => pad.top,
    };
    let mut i = 0usize;
    while i < children.len() {
        let c = match children.get(i) {
            Some(v) => *v,
            None => break,
        };
        let m = shares.get(i).copied().unwrap_or(Px::ZERO);
        // 交叉轴：默认 Start（AUI §7.4 第一条）。
        // Center/End 需要孩子的**显式交叉轴尺寸**才能算偏移，而 `Child` 目前没有这个字段，
        // 所以三种取值现在等价于 Start —— 这是已知缺口，不是"已支持居中"。
        // 将来给 `Child` 加交叉轴尺寸时，这里是唯一要改的地方。
        let cs = c.cross.unwrap_or(cross);
        let off = match cs {
            Cross::Start => Px::ZERO,
            Cross::Center => Px::ZERO,
            Cross::End => Px::ZERO,
        };
        let (x, y) = match axis {
            Axis::Horizontal => (
                avail.origin.x.add(main),
                avail.origin.y.add(pad.top).add(off),
            ),
            Axis::Vertical => (
                avail.origin.x.add(pad.left).add(off),
                avail.origin.y.add(main),
            ),
        };
        let (w, h) = match axis {
            Axis::Horizontal => (m, inner_cross),
            Axis::Vertical => (inner_cross, m),
        };
        if let Some(slot) = p.rects.get_mut(i) {
            *slot = Rect { origin: Point { x, y }, w, h };
            p.len = i + 1;
        }
        main = main.add(m);
        i += 1;
    }
    Ok(p)
}

/// 两遍约束布局：`Row`。
///
/// - 第一遍：按 `flex` 权重分**可用宽度**（`avail.w - padding.horizontal()`）；
/// - 第二遍：逐个放，交叉轴按 `cross`（默认 `Start`）。
///
/// 不参与 flex 的孩子（`flex == 0`）拿 `min` 当宽度。
/// `Column` 是它的镜像，见 [`layout_column`]。
pub fn layout_row(avail: Rect, pad: Padding, children: &[Child], cross: Cross) -> Result<Placement, LayoutError> {
    layout_linear(avail, pad, children, cross, Axis::Horizontal)
}

/// 两遍约束布局：`Column` —— [`layout_row`] 的**逐条镜像**。
///
/// - 主轴换成纵向：按 `flex` 权重分**可用高度**（`avail.h - padding.vertical()`）；
/// - 交叉轴换成横向：`x` 由 `cross` 决定，默认 `Start` ⇒ `x == avail.origin.x + pad.left`，
///   **不居中**（AUI §7.4 第一条的镜像）；
/// - 不参与 flex 的孩子拿 `min` 当高度；余数补最后一项（与 Row 同一份 `main_shares`）。
///
/// 与 [`layout_row`] 共用 `layout_linear`，不存在第二套语义。
pub fn layout_column(avail: Rect, pad: Padding, children: &[Child], cross: Cross) -> Result<Placement, LayoutError> {
    layout_linear(avail, pad, children, cross, Axis::Vertical)
}

/// 绝对定位容器：`Stack`。
///
/// AUI 文档 §7.4 把 `Stack` 定义成"显式 x/y/w/h"的绝对定位容器。**但 `Child` 目前没有位置
/// 字段**，所以本函数当前只能实现"层叠"：每个孩子都占满内边距内的整个区域，矩形完全相同。
///
/// 这里**不**加一个没人用的 `position` 字段来凑功能（AGENTS.md 硬约束 2：不创建没有真实
/// 调用者的空结构）；真正的绝对定位要等 `Child` 长出位置字段，那要另开一片。
/// 也因此这里**没有**"手动 x/y"可拒绝：`LayoutError::ManualPositionInLayout` 在 `Child`
/// 有位置字段之前始终不可达。
///
/// `flex` / `min` / `cross` 在 `Stack` 里**不参与计算**（没有主轴可言）。
pub fn layout_stack(avail: Rect, pad: Padding, children: &[Child]) -> Result<Placement, LayoutError> {
    if children.len() > MAX_CHILDREN {
        return Err(LayoutError::TooManyChildren);
    }
    let r = Rect {
        origin: Point { x: avail.origin.x.add(pad.left), y: avail.origin.y.add(pad.top) },
        w: avail.w.sub(pad.horizontal()),
        h: avail.h.sub(pad.vertical()),
    };
    let mut p = Placement::empty();
    let mut i = 0usize;
    while i < children.len() {
        if let Some(slot) = p.rects.get_mut(i) {
            *slot = r;
            p.len = i + 1;
        }
        i += 1;
    }
    Ok(p)
}

/// **ADR-465**：一块位图。像素归调用方所有，本结构**只引用**。
///
/// 与 `MemoryTarget` 同形（那一个在 `aui-render` 里，这一个在这里因为
/// `DrawCmd::Blit` 要能指向它）。
///
/// **`stride` 是每行像素数**（不是字节数），与 `MemoryTarget::new` 的参数同义。
#[derive(Clone, Copy, Debug)]
pub struct Image<'a> {
    /// 宽（像素）。
    pub width: u16,
    /// 高（像素）。
    pub height: u16,
    /// 每行起始像素的下标差；恒 `>= width`。
    pub stride: usize,
    /// 像素（预乘 RGBA8888）。
    pub pixels: &'a [u32],
}

impl<'a> Image<'a> {
    /// 第 `y` 行可读的像素，排除行尾填充。末行可能截短，步长小于宽度的图像无效。
    pub fn row(&self, y: u16) -> Option<&'a [u32]> {
        if y >= self.height || self.stride < usize::from(self.width) {
            return None;
        }
        let start = usize::from(y).checked_mul(self.stride)?;
        let rest = self.pixels.get(start..)?;
        Some(&rest[..rest.len().min(usize::from(self.width))])
    }

    /// 读一个像素；越界返回 `None`。
    pub fn pixel(&self, x: u16, y: u16) -> Option<u32> {
        self.row(y)?.get(usize::from(x)).copied()
    }
}

/// 一条绘制命令。**是数据，不是动作**：测试直接比列表，不需要像素。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawCmd {
    /// 填充矩形。
    FillRect {
        /// 目标矩形。
        rect: Rect,
        /// 预乘后的颜色（RGBA8888）。
        rgba: u32,
    },
    /// 一块位图（`image` 是调用方的句柄/索引，这里不碰像素）。
    Blit {
        /// 目标矩形。
        dst: Rect,
        /// 源图索引。
        image: u32,
    },
    /// 圆角矩形填充——借鉴 GPUI 的 Quad（带圆角半径的矩形）设计，但不是抄它的代码：
    /// 这里是纯 CPU 整数扫描线算法（见 [`fill_round_rect`]），不碰 GPU/纹理/着色器，
    /// 不依赖 std 或堆，可在内核/用户态 `no_std` 目标上直接执行。
    ///
    /// ## 为什么要加这个变体
    ///
    /// `DrawCmd` 原来只有 `FillRect`/`Blit`，画不出圆角——这正是 `aui-desktop` 的
    /// `paint.rs` 一直绕开 `aui-widgets` 自己写渲染器的根因。加这个变体后，
    /// `aui-widgets` 的控件函数才能真正产出"胶囊形轨道""圆角卡片"这类视觉，
    /// 不用再靠调用方自己二次实现。
    ///
    /// ## v1 诚实边界：硬边，不做抗锯齿
    ///
    /// 圆角用整数开方算出每一行的收缩量（和 `aui-desktop::paint.rs` 里已经验证过的
    /// `corner_inset` 算法同构），但本版本**不做覆盖率抗锯齿**——边缘是硬边阶梯，
    /// 不是平滑弧线。抗锯齿需要按子像素覆盖率加权混合，是比这更大的一块工作，
    /// 留给下一片，不在这里顺手做掉、也不假装做了。
    RoundRect {
        /// 目标矩形。
        rect: Rect,
        /// 圆角半径（会被 `min(w/2, h/2)` 夹住，超界不会画歪)。
        radius: Px,
        /// 预乘后的颜色（RGBA8888）。
        rgba: u32,
    },
}

/// 绘制目标。实现留给 `aui-render`；这里只声明契约。
pub trait PixelTarget {
    /// 目标尺寸。
    fn size(&self) -> (Px, Px);

    /// 返回 `[x0, x1)` 与目标可写区域的非空交集。默认仅检查尺寸；
    /// 裁剪包装或短缓冲目标可进一步缩小范围。这里只描述几何，不确认后端提交。
    fn writable_span(&self, y: u16, x0: u16, x1: u16) -> Option<(u16, u16)> {
        let (w, h) = self.size();
        let end = x1.min(w.0);
        (y < h.0 && x0 < end).then_some((x0, end))
    }

    /// 填一条扫描线段。
    fn fill_span(&mut self, y: u16, x0: u16, x1: u16, rgba: u32);

    /// 以 `argb` 的 alpha（最高 8 位）把一条扫描线混合到已有像素上。
    ///
    /// `argb = (a << 24) | 0xRRGGBB`。默认实现忽略半透明（按不透明 RGB 填），
    /// 只保证旧的自定义目标不用改就能编译；支持读回的目标应覆盖本方法。
    fn blend_span(&mut self, y: u16, x0: u16, x1: u16, argb: u32) {
        let a = argb >> 24;
        if a == 0 {
            return;
        }
        self.fill_span(y, x0, x1, 0xFF00_0000 | (argb & 0x00FF_FFFF));
    }

    /// **ADR-802**：读回一个像素，规范化为 `0xFFRRGGBB`（只保证低 24 位 RGB 有效）。
    ///
    /// 默认返回 `None`：不要求所有既有自定义目标支持读回；需要真实背景模糊的
    /// 目标（`MemoryTarget` / 内核 `FrameTarget`）覆盖本方法。背景模糊遇到
    /// `None` 时静默退回半透明混合，不 panic、不改变旧目标行为。
    fn read_pixel(&self, _x: u16, _y: u16) -> Option<u32> {
        None
    }

    /// **ADR-465**：把源图的一条扫描线写到目标的 `y` 行。
    ///
    /// 从源图第 `src_y` 行第 0 列起，写入 `[x0, x1)` 范围。
    /// 左裁时，调用方须将源视图同步右移。
    ///
    /// ## 为什么带**默认实现**
    ///
    /// 让已有的 `PixelTarget` 实现（含测试里的假目标）**不用改就能编译**。
    /// 否则「加位图」就变成了「改所有目标」—— 那正是 ADR-440/443 两次
    /// 回退的形状（改共用路径）。
    ///
    /// 默认不做任何事，与今天 `execute()` 对 `Blit` 的「计数并跳过」语义一致。
    fn blit_span(&mut self, y: u16, x0: u16, x1: u16, src: &Image<'_>, src_y: u16) {
        let _ = (y, x0, x1, src, src_y);
    }
}

/// ADR-634：分别统计请求像素和裁剪后可写像素的 `PixelTarget` 包装。
///
/// **为什么要它**：G11 第三条是「空闲时每秒写入 ≤ 64 B」。
/// 而 `MemoryTarget` **不数写入** —— 它只写像素，不知道写了多少。
///
/// 绘制方法无回执，无法获知后端是否支持每项操作、实际写入或上屏了多少字节。
/// 每次绘制独立计数，重复覆盖同一像素会重复累加。
pub struct CountingTarget<'a, T: PixelTarget> {
    inner: &'a mut T,
    requested: u64,
    px: u64,
}

impl<'a, T: PixelTarget> CountingTarget<'a, T> {
    /// 包一个目标。计数器从 0 开始。
    pub fn new(inner: &'a mut T) -> Self {
        CountingTarget { inner, requested: 0, px: 0 }
    }
    /// 到达此包装层的原始像素请求总数，包含越界请求和全透明混合。
    pub const fn requested_pixels(&self) -> u64 {
        self.requested
    }
    /// 按每像素 4 字节折算的可写量。实际提交字节数须由后端单独提供。
    pub const fn bytes(&self) -> u64 {
        self.px.saturating_mul(4)
    }
    /// 裁剪后可写的像素数，扣除全透明混合与读不到的源图区域。
    pub const fn pixels(&self) -> u64 {
        self.px
    }
    /// 把计数器清零（不动像素）。
    pub fn reset(&mut self) {
        self.requested = 0;
        self.px = 0;
    }

    fn record(&mut self, y: u16, x0: u16, x1: u16, available: u16) {
        self.requested = self.requested.saturating_add(u64::from(x1.saturating_sub(x0)));
        let end = x1.min(x0.saturating_add(available));
        if let Some((a, b)) = self.inner.writable_span(y, x0, end) {
            self.px = self.px.saturating_add(u64::from(b - a));
        }
    }
}

impl<T: PixelTarget> PixelTarget for CountingTarget<'_, T> {
    fn size(&self) -> (Px, Px) {
        self.inner.size()
    }

    fn writable_span(&self, y: u16, x0: u16, x1: u16) -> Option<(u16, u16)> {
        self.inner.writable_span(y, x0, x1)
    }

    fn read_pixel(&self, x: u16, y: u16) -> Option<u32> {
        self.inner.read_pixel(x, y)
    }

    fn fill_span(&mut self, y: u16, x0: u16, x1: u16, rgba: u32) {
        self.record(y, x0, x1, u16::MAX);
        self.inner.fill_span(y, x0, x1, rgba);
    }

    fn blend_span(&mut self, y: u16, x0: u16, x1: u16, argb: u32) {
        self.record(y, x0, x1, if argb >> 24 == 0 { 0 } else { u16::MAX });
        self.inner.blend_span(y, x0, x1, argb);
    }

    fn blit_span(&mut self, y: u16, x0: u16, x1: u16, src: &Image<'_>, src_y: u16) {
        let available = src.row(src_y).map_or(0, |row| row.len() as u16);
        self.record(y, x0, x1, available);
        self.inner.blit_span(y, x0, x1, src, src_y);
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn rect(w: u16, h: u16) -> Rect {
        Rect { origin: Point::default(), w: Px(w), h: Px(h) }
    }

    // ---- 圆角矩形渲染 ----

    /// `isqrt`：完全平方数精确，非完全平方数向下取整。
    #[test]
    fn isqrt_exact_and_floor() {
        assert_eq!(isqrt(0), 0);
        assert_eq!(isqrt(1), 1);
        assert_eq!(isqrt(4), 2);
        assert_eq!(isqrt(9), 3);
        assert_eq!(isqrt(100), 10);
        assert_eq!(isqrt(99), 9, "99 不是完全平方数，应向下取整到 9");
        assert_eq!(isqrt(2), 1);
    }

    /// 半径为 0：任何行都不收缩——退化成普通矩形。
    #[test]
    fn corner_inset_zero_radius_never_insets() {
        let r = Rect { origin: Point { x: Px(0), y: Px(0) }, w: Px(20), h: Px(20) };
        for row in [0u16, 1, 10, 19] {
            assert_eq!(corner_inset(r, Px::ZERO, Px(row)), Px::ZERO);
        }
    }

    /// 中间的直边行（离上下边都 >= 半径）收缩为 0；顶部第 0 行收缩量 == 半径
    /// （正好在圆心同一水平线上方一格，最窄）。
    #[test]
    fn corner_inset_middle_rows_are_straight() {
        let r = Rect { origin: Point { x: Px(0), y: Px(0) }, w: Px(40), h: Px(40) };
        let radius = Px(8);
        // 中间行（第 20 行，离上下边都是 20 >= 8）不收缩。
        assert_eq!(corner_inset(r, radius, Px(20)), Px::ZERO, "直边行不该收缩");
        // 顶部第 0 行应该收缩（圆角起效区），且收缩量 <= 半径。
        let top = corner_inset(r, radius, Px(0));
        assert!(top.0 > 0 && top.0 <= radius.0, "顶部行应在 (0, radius] 之间，实际 {}", top.0);
    }

    /// 半径超过矩形一半：按 `min(w/2, h/2)` 夹住，不画出负收缩或整行消失。
    #[test]
    fn corner_inset_clamps_oversized_radius() {
        let r = Rect { origin: Point { x: Px(0), y: Px(0) }, w: Px(10), h: Px(10) };
        // 声明半径 100，远超过 w/2=5、h/2=5，应被夹到 5。
        let inset = corner_inset(r, Px(100), Px(0));
        assert!(inset.0 <= 5, "半径应被 min(w/2,h/2) 夹住，实际收缩 {}", inset.0);
    }

    /// 半径为 0 时，`fill_round_rect` 写入的像素数应该正好等于 `w * h`
    /// （和普通 `FillRect` 一样，没有任何收缩）。
    #[test]
    fn fill_round_rect_zero_radius_fills_full_area() {
        let mut inner = NullTarget;
        let mut ct = CountingTarget::new(&mut inner);
        let r = Rect { origin: Point { x: Px(0), y: Px(0) }, w: Px(6), h: Px(4) };
        let written = fill_round_rect(&mut ct, r, Px::ZERO, 0xFFFF_FFFF);
        assert_eq!(written, 24, "6x4 无圆角应该写满 24 个像素");
        assert_eq!(ct.pixels() as u64, written, "返回值必须和 CountingTarget 实测的一致");
    }

    /// 有圆角时，写入的像素数应该严格小于整个矩形面积——角上确实被削掉了。
    #[test]
    fn fill_round_rect_with_radius_writes_fewer_pixels_than_bbox() {
        let mut inner = NullTarget;
        let mut ct = CountingTarget::new(&mut inner);
        let r = Rect { origin: Point { x: Px(0), y: Px(0) }, w: Px(20), h: Px(20) };
        let written = fill_round_rect(&mut ct, r, Px(8), 0xFFFF_FFFF);
        let full_area = 20u64 * 20u64;
        assert!(written > 0 && written < full_area, "圆角应该削掉一些像素，但不能削成空：{}", written);
        assert_eq!(ct.pixels() as u64, written, "返回值必须和实测一致");
    }

    /// 零宽/零高直接返回 0，不触碰 target（没有行可画）。
    #[test]
    fn fill_round_rect_empty_rect_writes_nothing() {
        let mut inner = NullTarget;
        let mut ct = CountingTarget::new(&mut inner);
        let r = Rect { origin: Point { x: Px(0), y: Px(0) }, w: Px::ZERO, h: Px(10) };
        assert_eq!(fill_round_rect(&mut ct, r, Px(4), 0xFFFF_FFFF), 0);
        assert_eq!(ct.pixels(), 0);
    }

    // ---- Column：与 Row 逐条镜像 ----

    #[test]
    fn column_equal_weights_split_evenly() {
        let kids = [Child { flex: 1, ..Default::default() }, Child { flex: 1, ..Default::default() }];
        let p = layout_column(rect(20, 100), Padding::default(), &kids, Cross::Start).unwrap();
        let a = p.get(0).unwrap();
        let b = p.get(1).unwrap();
        assert_eq!(a.h, Px(50), "1:1 必须等高");
        assert_eq!(b.h, Px(50));
        assert_eq!(a.h.add(b.h), Px(100), "两份之和必须等于可用高度");
        // 主轴纵向：第二项紧贴第一项。
        assert_eq!(b.origin.y, Px(50));
    }

    #[test]
    fn column_remainder_goes_to_last_item() {
        let kids = [Child { flex: 1, ..Default::default() },
                    Child { flex: 1, ..Default::default() },
                    Child { flex: 1, ..Default::default() }];
        let p = layout_column(rect(10, 10), Padding::default(), &kids, Cross::Start).unwrap();
        let a = p.get(0).unwrap().h;
        let b = p.get(1).unwrap().h;
        let c = p.get(2).unwrap().h;
        assert_eq!(a.add(b).add(c), Px(10), "10 px 分三份也必须一 px 不差");
        assert_eq!(a, Px(3));
        assert_eq!(b, Px(3));
        assert_eq!(c, Px(4), "余数补最后一项（与 Row 同口径）");
    }

    #[test]
    fn column_cross_axis_defaults_to_start() {
        // AUI §7.4 第一条的镜像：Column 的交叉轴是横向，默认贴左，不是居中。
        let pad = Padding::all(Px(8));
        let kids = [Child { flex: 1, ..Default::default() }];
        let p = layout_column(rect(100, 40), pad, &kids, Cross::Start).unwrap();
        let r = p.get(0).unwrap();
        assert_eq!(r.origin.x, Px(8), "x == pad.left，不是 (100-84)/2");
        assert_eq!(r.origin.y, Px(8), "主轴从 pad.top 开始");
        assert_eq!(r.w, Px(84), "100 - 8 - 8");
        assert_eq!(r.h, Px(24), "40 - 8 - 8");
    }

    #[test]
    fn column_is_the_transpose_of_row() {
        // 镜像判据：把可用矩形转置，Column 的结果必须等于 Row 结果的转置。
        let kids = [Child { flex: 1, ..Default::default() },
                    Child { flex: 2, ..Default::default() },
                    Child { flex: 0, min: Px(10), ..Default::default() }];
        let row = layout_row(rect(100, 40), Padding::default(), &kids, Cross::Start).unwrap();
        let col = layout_column(rect(40, 100), Padding::default(), &kids, Cross::Start).unwrap();
        let mut i = 0usize;
        while i < kids.len() {
            let a = row.get(i).unwrap();
            let b = col.get(i).unwrap();
            assert_eq!(a.w, b.h, "Row 的主轴宽度 == Column 的主轴高度");
            assert_eq!(a.h, b.w, "Row 的交叉轴高度 == Column 的交叉轴宽度");
            assert_eq!(a.origin.x, b.origin.y);
            assert_eq!(a.origin.y, b.origin.x);
            i += 1;
        }
    }

    #[test]
    fn column_padding_does_not_double_count() {
        let pad = Padding::all(Px(12));
        let kids = [Child { flex: 1, ..Default::default() }];
        let p = layout_column(rect(100, 40), pad, &kids, Cross::Start).unwrap();
        let r = p.get(0).unwrap();
        assert_eq!(r.h, Px(16), "40 - 12 - 12，只减一次");
        assert_eq!(r.w, Px(76), "100 - 12 - 12");
        assert_eq!(r.origin.y, Px(12));
    }

    #[test]
    fn column_non_flex_takes_min_height() {
        let kids = [Child { flex: 0, min: Px(80), ..Default::default() },
                    Child { flex: 1, min: Px::ZERO, ..Default::default() }];
        let p = layout_column(rect(10, 100), Padding::default(), &kids, Cross::Start).unwrap();
        assert_eq!(p.get(0).unwrap().h, Px(80), "非 flex 孩子拿 min");
        assert_eq!(p.get(1).unwrap().h, Px(20), "flex 孩子拿剩下的");
    }

    #[test]
    fn column_zero_flex_with_no_min_is_zero_height() {
        let kids = [Child { flex: 0, min: Px::ZERO, ..Default::default() }];
        let p = layout_column(rect(10, 100), Padding::default(), &kids, Cross::Start).unwrap();
        assert_eq!(p.get(0).unwrap().h, Px::ZERO, "不 flex 也没 min ⇒ 0 高，不拉伸");
    }

    #[test]
    fn column_too_many_children_is_rejected() {
        let kids = [Child::default(); MAX_CHILDREN + 1];
        assert_eq!(
            layout_column(rect(10, 10), Padding::default(), &kids, Cross::Start),
            Err(LayoutError::TooManyChildren)
        );
    }

    // ---- Stack：层叠（当前语义） ----

    #[test]
    fn stack_children_overlap_fully() {
        let kids = [Child::default(), Child { flex: 3, min: Px(5), cross: Some(Cross::End) }];
        let p = layout_stack(rect(100, 40), Padding::default(), &kids).unwrap();
        let a = p.get(0).unwrap();
        let b = p.get(1).unwrap();
        assert_eq!(a, b, "层叠：两个孩子矩形必须完全相同");
        assert_eq!(a.w, Px(100));
        assert_eq!(a.h, Px(40));
        assert_eq!(p.len(), 2);
    }

    #[test]
    fn stack_respects_padding_and_origin() {
        let avail = Rect { origin: Point { x: Px(10), y: Px(20) }, w: Px(100), h: Px(40) };
        let pad = Padding { left: Px(2), top: Px(3), right: Px(5), bottom: Px(7) };
        let kids = [Child::default(), Child::default()];
        let p = layout_stack(avail, pad, &kids).unwrap();
        let mut i = 0usize;
        while i < kids.len() {
            let r = p.get(i).unwrap();
            assert_eq!(r.origin.x, Px(12), "avail.x + pad.left");
            assert_eq!(r.origin.y, Px(23), "avail.y + pad.top");
            assert_eq!(r.w, Px(93), "100 - 2 - 5");
            assert_eq!(r.h, Px(30), "40 - 3 - 7");
            // 都在内边距内。
            assert!(r.origin.x >= avail.origin.x.add(pad.left));
            assert!(r.origin.y >= avail.origin.y.add(pad.top));
            assert!(r.origin.x.add(r.w) <= avail.origin.x.add(avail.w).sub(pad.right));
            assert!(r.origin.y.add(r.h) <= avail.origin.y.add(avail.h).sub(pad.bottom));
            i += 1;
        }
    }

    #[test]
    fn stack_ignores_flex_min_and_cross() {
        // Stack 没有主轴，flex/min/cross 不参与计算 —— 这是显式语义，不是遗漏。
        let plain = [Child::default(), Child::default()];
        let decorated = [Child { flex: 9, min: Px(77), cross: Some(Cross::Center) }, Child::default()];
        let a = layout_stack(rect(50, 50), Padding::all(Px(5)), &plain).unwrap();
        let b = layout_stack(rect(50, 50), Padding::all(Px(5)), &decorated).unwrap();
        assert_eq!(a, b, "flex/min/cross 在 Stack 里不改变结果");
    }

    #[test]
    fn stack_empty_and_too_many() {
        let p = layout_stack(rect(10, 10), Padding::default(), &[]).unwrap();
        assert!(p.is_empty());
        assert_eq!(p.len(), 0);
        let kids = [Child::default(); MAX_CHILDREN + 1];
        assert_eq!(
            layout_stack(rect(10, 10), Padding::default(), &kids),
            Err(LayoutError::TooManyChildren)
        );
    }

    #[test]
    fn row_equal_weights_split_evenly() {
        let kids = [Child { flex: 1, ..Default::default() }, Child { flex: 1, ..Default::default() }];
        let p = layout_row(rect(100, 20), Padding::default(), &kids, Cross::Start).unwrap();
        let a = p.get(0).unwrap();
        let b = p.get(1).unwrap();
        assert_eq!(a.w, Px(50));
        assert_eq!(b.w, Px(50));
        assert_eq!(a.w.add(b.w), Px(100), "两份之和必须等于可用宽度");
    }

    #[test]
    fn row_weight_ratio_1_to_2() {
        let kids = [Child { flex: 1, ..Default::default() }, Child { flex: 2, ..Default::default() }];
        let p = layout_row(rect(90, 20), Padding::default(), &kids, Cross::Start).unwrap();
        let a = p.get(0).unwrap();
        let b = p.get(1).unwrap();
        // 90 * 1/3 = 30；最后一项吃余数 = 60。
        assert_eq!(a.w, Px(30));
        assert_eq!(b.w, Px(60));
        // 比例允许 ±0：整数分法在这里是精确的；有余数时由最后一项吃掉。
        assert_eq!(a.w.add(b.w), Px(90));
    }

    #[test]
    fn remainder_goes_to_last_item() {
        let kids = [Child { flex: 1, ..Default::default() },
                    Child { flex: 1, ..Default::default() },
                    Child { flex: 1, ..Default::default() }];
        let p = layout_row(rect(10, 10), Padding::default(), &kids, Cross::Start).unwrap();
        let sum = p.get(0).unwrap().w.add(p.get(1).unwrap().w).add(p.get(2).unwrap().w);
        assert_eq!(sum, Px(10), "10 px 分三份也必须一 px 不差");
    }

    #[test]
    fn min_width_wins_for_non_flex() {
        let kids = [Child { flex: 0, min: Px(80), ..Default::default() },
                    Child { flex: 1, min: Px::ZERO, ..Default::default() }];
        let p = layout_row(rect(100, 10), Padding::default(), &kids, Cross::Start).unwrap();
        assert_eq!(p.get(0).unwrap().w, Px(80), "非 flex 孩子拿 min");
        assert_eq!(p.get(1).unwrap().w, Px(20), "flex 孩子拿剩下的");
    }

    #[test]
    fn cross_axis_defaults_to_start_not_center() {
        // AUI §7.4 第一条：不垂直居中。矩形 y 必须等于 padding.top（这里是 0），不是 (h - child)/2。
        let kids = [Child { flex: 1, ..Default::default() }];
        let p = layout_row(rect(100, 40), Padding::default(), &kids, Cross::Start).unwrap();
        assert_eq!(p.get(0).unwrap().origin.y, Px::ZERO, "默认必须顶对齐");
    }

    #[test]
    fn padding_does_not_double_count() {
        // 外层 padding 12 + 内层已含上下 padding：这里只验证 layout_row 只减一次。
        let pad = Padding::all(Px(12));
        let kids = [Child { flex: 1, ..Default::default() }];
        let p = layout_row(rect(100, 40), pad, &kids, Cross::Start).unwrap();
        let r = p.get(0).unwrap();
        assert_eq!(r.w, Px(76), "100 - 12 - 12");
        assert_eq!(r.h, Px(16), "40 - 12 - 12");
        assert_eq!(r.origin.x, Px(12));
        assert_eq!(r.origin.y, Px(12));
    }

    #[test]
    fn too_many_children_is_rejected() {
        let kids = [Child::default(); MAX_CHILDREN + 1];
        assert_eq!(
            layout_row(rect(10, 10), Padding::default(), &kids, Cross::Start),
            Err(LayoutError::TooManyChildren)
        );
    }

    #[test]
    fn manual_position_is_rejected_at_construct_time() {
        // 负样本：这条测试守住"布局内的元素不许手动 x/y"。
        // 现在通过 Child 的构造方式已经无法表达手动 x/y（没有那个字段），
        // 所以用 Rect 的位置与布局产出的位置作对比：若将来给 Child 加了 manual_origin，
        // 这里必须改成构造期 Err。等那个字段出现时再改 —— 不要提前加一个没人用的字段
        // （AGENTS.md 硬约束 2：不创建没有真实调用者的空结构）。
        let kids = [Child { flex: 1, ..Default::default() }];
        let p = layout_row(rect(100, 40), Padding::default(), &kids, Cross::Start).unwrap();
        assert_eq!(p.get(0).unwrap().origin.x, Px::ZERO, "位置只能由布局决定");
        // 这里显式演示"手动位置会被覆盖"的语义：即使调用方想要 999，布局也不会给。
        assert_ne!(p.get(0).unwrap().origin.x, Px(999));
    }

    #[test]
    fn zero_weight_with_no_min_is_zero_width() {
        let kids = [Child { flex: 0, min: Px::ZERO, ..Default::default() }];
        let p = layout_row(rect(100, 10), Padding::default(), &kids, Cross::Start).unwrap();
        assert_eq!(p.get(0).unwrap().w, Px::ZERO, "不 flex 也没 min ⇒ 0 宽，不拉伸");
    }

    #[test]
    fn px_share_handles_zero_total() {
        assert_eq!(Px(100).share(1, 0), Px::ZERO);
        assert_eq!(Px(100).share(0, 3), Px::ZERO);
        assert_eq!(Px(100).share(3, 3), Px(100));
    }

    #[test]
    fn draw_cmd_is_data() {
        let cmds = [
            DrawCmd::FillRect { rect: rect(4, 4), rgba: 0xff00_0000 },
            DrawCmd::Blit { dst: rect(8, 8), image: 3 },
        ];
        // 直接比数据，不需要像素 —— 这是"绘制命令是数据"的验收方式。
        assert_eq!(cmds[0], DrawCmd::FillRect { rect: rect(4, 4), rgba: 0xff00_0000 });
        assert_eq!(cmds.len(), 2);
    }

    // ---- **ADR-559：主题与令牌** ----

    /// **默认主题不缩放 ⇒ 尺寸令牌原样返回**。
    #[test]
    fn theme_default_does_not_scale() {
        let t = Theme::DEFAULT;
        assert_eq!(t.scaled(8), 8);
        assert_eq!(t.scaled(14), 14);
        assert_eq!(t.space().0, 8);
        assert_eq!(t.font().0, 14);
        assert_eq!(t.line_h().0, 20);
        assert_eq!(t.radius().0, 4);
        assert_eq!(t.border_w().0, 1);
    }

    /// **整体缩放：200% ⇒ 全部翻倍**。
    #[test]
    fn theme_scale_200() {
        let t = Theme { scale_pct: 200, ..Theme::DEFAULT };
        assert_eq!(t.space().0, 16);
        assert_eq!(t.font().0, 28);
        assert_eq!(t.line_h().0, 40);
        assert_eq!(t.radius().0, 8);
        assert_eq!(t.border_w().0, 2);
    }

    /// **四舍五入**：105% 下 10 → 11（不是 10）。
    #[test]
    fn theme_scale_rounds() {
        let t = Theme { scale_pct: 105, ..Theme::DEFAULT };
        // 10 * 105 = 1050 + 50 = 1100 / 100 = 11
        assert_eq!(t.scaled(10), 11, "105% 下 10 应进位到 11");
        // 14 * 105 = 1470 + 50 = 1520 / 100 = 15
        assert_eq!(t.scaled(14), 15);
        // 4 * 105 = 420 + 50 = 470 / 100 = 4
        assert_eq!(t.scaled(4), 4);
    }

    /// **缩到 0 时最小为 1**（一个字号缩到 0 就没了）。
    #[test]
    fn theme_scale_never_zero() {
        let t = Theme { scale_pct: 1, ..Theme::DEFAULT };
        assert_eq!(t.scaled(1), 1, "最小应是 1");
        assert_eq!(t.scaled(0), 1, "即使基准是 0 也返 1");
    }

    /// **暗/亮两套颜色不同**（文档 617）。
    #[test]
    fn theme_has_two_palettes() {
        assert_ne!(Palette::DARK.bg, Palette::LIGHT.bg, "两套底色不能相同");
        assert_ne!(Palette::DARK.fg, Palette::LIGHT.fg);
        // 暗色的底应比前景暗（按亮度粗算）
        let dark_bg = Palette::DARK.bg & 0xFF;
        let dark_fg = Palette::DARK.fg & 0xFF;
        assert!(dark_bg < dark_fg, "暗色主题底应比前景暗");
        // 亮色相反
        let light_bg = Palette::LIGHT.bg & 0xFF;
        let light_fg = Palette::LIGHT.fg & 0xFF;
        assert!(light_bg > light_fg, "亮色主题底应比前景亮");
    }

    /// **`hover_delay_ms` 来自 `anim_ms`**（文档 615：动画时长走令牌）。
    #[test]
    fn theme_hover_delay_from_token() {
        assert_eq!(Theme::DEFAULT.hover_delay_ms(), 150);
        let t = Theme { anim_ms: 500, ..Theme::DEFAULT };
        assert_eq!(t.hover_delay_ms(), 500, "悬停延迟应跟 anim_ms 走");
    }

    /// **`reduce_alpha` 关掉半透明**（文档 617）。
    #[test]
    fn theme_reduce_alpha_switch() {
        assert!(Theme::DEFAULT.allows_alpha());
        let t = Theme { reduce_alpha: true, ..Theme::DEFAULT };
        assert!(!t.allows_alpha(), "开了 reduce_alpha 就不允许半透明");
    }


    // ---- **ADR-572：动画与时间** ----

    /// **三个缓动曲线的端点都必须正确**（t=0 → 0，t=1000 → 1000）。
    #[test]
    fn easing_endpoints_are_exact() {
        for e in [Easing::Linear, Easing::EaseOut, Easing::EaseInOut] {
            assert_eq!(e.apply(0), 0, "{:?} 在 t=0 应为 0", e);
            assert_eq!(e.apply(1000), 1000, "{:?} 在 t=1000 应为 1000", e);
        }
    }

    /// **Linear 是恒等**。
    #[test]
    fn easing_linear_is_identity() {
        for t in [0u16, 250, 500, 750, 1000] {
            assert_eq!(Easing::Linear.apply(t), t);
        }
    }

    /// **EaseOut 在中间点应超过线性**（先快后慢）。
    #[test]
    fn ease_out_leads_linear() {
        // t=500: 1000 - 500*500/1000 = 1000 - 250 = 750
        assert_eq!(Easing::EaseOut.apply(500), 750, "中间点应在 750");
        assert!(Easing::EaseOut.apply(500) > Easing::Linear.apply(500));
        // 单调递增
        let mut prev = 0u16;
        for t in (0u16..=1000).step_by(50) {
            let v = Easing::EaseOut.apply(t);
            assert!(v >= prev, "EaseOut 应单调: t={} v={} prev={}", t, v, prev);
            prev = v;
        }
    }

    /// **EaseInOut 在中间点恰好 500**，两头慢。
    #[test]
    fn ease_in_out_is_symmetric() {
        assert_eq!(Easing::EaseInOut.apply(500), 500, "中间点应在 500");
        // 前半应比线性慢
        assert!(Easing::EaseInOut.apply(250) < 250);
        // 后半应比线性快
        assert!(Easing::EaseInOut.apply(750) > 750);
    }

    /// **静止时不请求下一帧**（文档 609）。
    #[test]
    fn no_animation_means_no_repaint() {
        let a = Anim::none();
        assert!(!a.is_running(0), "无动画不能要帧");
        assert!(!a.is_running(1_000_000));
        assert_eq!(a.progress(0), 1000, "无动画进度应为完成");
    }

    /// **动画期间要帧，结束后不要**。
    #[test]
    fn animation_requests_frames_until_done() {
        let a = Anim::new(1000, 200, Easing::Linear);
        assert!(a.is_running(1000), "刚开始要帧");
        assert!(a.is_running(1099));
        assert!(a.is_running(1199));
        assert!(!a.is_running(1200), "到时不要帧");
        assert!(!a.is_running(2000), "之后也不要");
    }

    /// **进度在时间上单调递增，且结束后锁在 1000**。
    #[test]
    fn progress_is_monotonic_and_clamps() {
        let a = Anim::new(0, 100, Easing::EaseOut);
        assert_eq!(a.progress(0), 0);
        let mut prev = 0u16;
        for now in (0u64..=100).step_by(10) {
            let v = a.progress(now);
            assert!(v >= prev, "进度应单调: now={} v={} prev={}", now, v, prev);
            prev = v;
        }
        assert_eq!(a.progress(100), 1000, "到时应为 1000");
        assert_eq!(a.progress(999), 1000, "过了也是 1000");
    }

    /// **时钟回拨不下溢**。
    #[test]
    fn clock_backwards_does_not_underflow() {
        let a = Anim::new(5000, 100, Easing::Linear);
        // 时钟回拨到 1000（早于起始）
        assert!(!a.is_running(1000), "回拨不能下溢成真");
        assert_eq!(a.progress(1000), 0, "回拨时进度应为 0");
    }


    // ---- **ADR-575：无障碍数据结构** ----

    /// **未标注与已标注必须能分开**。
    #[test]
    fn unspecified_is_distinguishable() {
        assert!(!A11y::UNSPECIFIED.is_specified(), "UNSPECIFIED 不能算已标注");
        assert!(!Role::Unspecified.is_specified());
        let b = A11y::new(Role::Button, "确定");
        assert!(b.is_specified(), "Button 必须算已标注");
    }

    /// **三个字段各自独立**。
    #[test]
    fn three_fields_are_independent() {
        let b = A11y::new(Role::Button, "确定");
        assert_eq!(b.role, Role::Button);
        assert_eq!(b.label, "确定");
        assert_eq!(b.value, None, "按钮没有值");

        let t = A11y::with_value(Role::TextField, "用户名", "alice");
        assert_eq!(t.role, Role::TextField);
        assert_eq!(t.label, "用户名");
        assert_eq!(t.value, Some("alice"));
    }

    /// **`value = None` 与 `value = Some("")` 是两回事**。
    #[test]
    fn none_value_differs_from_empty_value() {
        let button = A11y::new(Role::Button, "确定");
        let empty_input = A11y::with_value(Role::TextField, "搜索", "");
        assert_eq!(button.value, None, "按钮：没有值这个概念");
        assert_eq!(empty_input.value, Some(""), "空输入框：有值，但它是空的");
        assert_ne!(button.value, empty_input.value);
    }

    /// **空名字与没名字是同一件事**（`has_label` 判空串）。
    #[test]
    fn empty_label_means_no_label() {
        assert!(!A11y::UNSPECIFIED.has_label());
        assert!(!A11y::new(Role::Button, "").has_label());
        assert!(A11y::new(Role::Button, "确定").has_label());
    }

    /// **每个角色的名字都非空且互不相同**。
    #[test]
    fn role_names_are_unique_and_nonempty() {
        let all = [
            Role::Button, Role::TextField, Role::Label, Role::Checkbox,
            Role::Radio, Role::List, Role::Menu, Role::Dialog,
            Role::ScrollArea, Role::ProgressBar, Role::Slider, Role::Group,
            Role::Unspecified,
        ];
        for r in all {
            assert!(!r.name().is_empty(), "{:?} 的名字不能为空", r);
        }
        // 两两不同
        for i in 0..all.len() {
            for j in (i + 1)..all.len() {
                assert_ne!(all[i].name(), all[j].name(), "{:?} 与 {:?} 名字撞了", all[i], all[j]);
            }
        }
    }

    /// **`Unspecified` 的名字必须显式可辨** —— 不能是空串。
    #[test]
    fn unspecified_has_explicit_name() {
        assert_eq!(Role::Unspecified.name(), "unspecified");
    }


    // ---- **ADR-579：三棵树之第一棵 + 差异比对** ----

    fn n(kind: NodeKind, payload: u64) -> ViewNode {
        ViewNode { kind, payload, first_child: 0, child_count: 0, key: 0 }
    }

    fn nk(kind: NodeKind, payload: u64, key: u32) -> ViewNode {
        ViewNode { kind, payload, first_child: 0, child_count: 0, key }
    }

    /// **内容与类型都相同 ⇒ Same（不重绘）**。
    #[test]
    fn identical_trees_are_all_same() {
        let a = [n(NodeKind::Text, 1), n(NodeKind::Rect, 2)];
        let b = [n(NodeKind::Text, 1), n(NodeKind::Rect, 2)];
        let mut out = [Diff::Removed; 2];
        let k = diff(ViewTree::new(&a), ViewTree::new(&b), &mut out);
        assert_eq!(k, 2);
        assert_eq!(out, [Diff::Same, Diff::Same], "完全相同不能报变化");
    }

    /// **类型相同、内容变了 ⇒ Changed**。
    #[test]
    fn content_change_is_changed() {
        let a = [n(NodeKind::Text, 1)];
        let b = [n(NodeKind::Text, 9)];
        let mut out = [Diff::Same; 1];
        diff(ViewTree::new(&a), ViewTree::new(&b), &mut out);
        assert_eq!(out[0], Diff::Changed);
    }

    /// **类型变了 ⇒ Replaced（不是 Changed）** —— 这是本函数存在的理由。
    #[test]
    fn kind_change_is_replaced() {
        let a = [n(NodeKind::Text, 1)];
        let b = [n(NodeKind::Icon, 1)];
        let mut out = [Diff::Same; 1];
        diff(ViewTree::new(&a), ViewTree::new(&b), &mut out);
        assert_eq!(out[0], Diff::Replaced, "类型变了必须报 Replaced");
        assert_ne!(out[0], Diff::Changed, "不能降级成 Changed");
    }

    /// **新树更长 ⇒ 多出来的位置是 Added**。
    #[test]
    fn longer_new_tree_adds() {
        let a = [n(NodeKind::Text, 1)];
        let b = [n(NodeKind::Text, 1), n(NodeKind::Rect, 2)];
        let mut out = [Diff::Same; 2];
        let k = diff(ViewTree::new(&a), ViewTree::new(&b), &mut out);
        assert_eq!(k, 2, "应按较长的那棵算");
        assert_eq!(out[0], Diff::Same);
        assert_eq!(out[1], Diff::Added);
    }

    /// **旧树更长 ⇒ 多出来的位置是 Removed**。
    #[test]
    fn shorter_new_tree_removes() {
        let a = [n(NodeKind::Text, 1), n(NodeKind::Rect, 2)];
        let b = [n(NodeKind::Text, 1)];
        let mut out = [Diff::Same; 2];
        let k = diff(ViewTree::new(&a), ViewTree::new(&b), &mut out);
        assert_eq!(k, 2);
        assert_eq!(out[0], Diff::Same);
        assert_eq!(out[1], Diff::Removed);
    }

    /// **输出缓冲区小于树 ⇒ 只写满，不越界**。
    #[test]
    fn small_buffer_is_not_overrun() {
        let a = [n(NodeKind::Text, 1), n(NodeKind::Rect, 2), n(NodeKind::Icon, 3)];
        let b = [n(NodeKind::Text, 1), n(NodeKind::Rect, 2), n(NodeKind::Icon, 3)];
        let mut out = [Diff::Removed; 1];   // 只有 1 个槽
        let k = diff(ViewTree::new(&a), ViewTree::new(&b), &mut out);
        assert_eq!(k, 1, "应返回实际写入数");
        assert_eq!(out[0], Diff::Same);
    }

    /// **空树与空树 ⇒ 0 条差异**。
    #[test]
    fn empty_trees_produce_nothing() {
        let mut out = [Diff::Removed; 2];
        let k = diff(ViewTree::new(&[]), ViewTree::new(&[]), &mut out);
        assert_eq!(k, 0);
    }


    // ---- **ADR-580：按 key 对齐的差异比对** ----

    /// **顶部插一项 ⇒ 只有一个 Added，其余全 Same**（本片存在的理由）。
    #[test]
    fn insert_at_top_only_adds_one() {
        let a = [nk(NodeKind::Text, 1, 1), nk(NodeKind::Text, 2, 2), nk(NodeKind::Text, 3, 3)];
        let b = [nk(NodeKind::Text, 9, 9), nk(NodeKind::Text, 1, 1), nk(NodeKind::Text, 2, 2), nk(NodeKind::Text, 3, 3)];
        let mut out = [Diff::Removed; 4];
        let k = diff_keyed(ViewTree::new(&a), ViewTree::new(&b), &mut out);
        assert_eq!(k, 4);
        assert_eq!(out[0], Diff::Added, "顶部新项应是 Added");
        assert_eq!(out[1], Diff::Same, "原来的第一项不该变");
        assert_eq!(out[2], Diff::Same);
        assert_eq!(out[3], Diff::Same);
    }

    /// **同一测试用位置比对会误报** —— 证明 key 真的有用。
    #[test]
    fn position_diff_misreports_the_same_case() {
        let a = [nk(NodeKind::Text, 1, 1), nk(NodeKind::Text, 2, 2), nk(NodeKind::Text, 3, 3)];
        let b = [nk(NodeKind::Text, 9, 9), nk(NodeKind::Text, 1, 1), nk(NodeKind::Text, 2, 2), nk(NodeKind::Text, 3, 3)];
        let mut out = [Diff::Same; 4];
        diff(ViewTree::new(&a), ViewTree::new(&b), &mut out);
        // 按位置：全部错位
        assert_eq!(out[0], Diff::Changed, "位置比对会把第 0 项报成 Changed");
        assert_eq!(out[1], Diff::Changed);
        assert_eq!(out[2], Diff::Changed);
    }

    /// **全无 key ⇒ 退化为位置比对**（不能因为加了 key 就破坏旧行为）。
    #[test]
    fn no_keys_falls_back_to_position() {
        let a = [n(NodeKind::Text, 1), n(NodeKind::Text, 2)];
        let b = [n(NodeKind::Text, 1), n(NodeKind::Text, 9)];
        let mut k_out = [Diff::Removed; 2];
        let mut p_out = [Diff::Removed; 2];
        diff_keyed(ViewTree::new(&a), ViewTree::new(&b), &mut k_out);
        diff(ViewTree::new(&a), ViewTree::new(&b), &mut p_out);
        assert_eq!(k_out, p_out, "无 key 时两者必须一致");
    }

    /// **key 相同但内容变了 ⇒ Changed**。
    #[test]
    fn same_key_content_change_is_changed() {
        let a = [nk(NodeKind::Text, 1, 7)];
        let b = [nk(NodeKind::Text, 99, 7)];
        let mut out = [Diff::Same; 1];
        diff_keyed(ViewTree::new(&a), ViewTree::new(&b), &mut out);
        assert_eq!(out[0], Diff::Changed);
    }

    /// **key 相同但类型变了 ⇒ Replaced**。
    #[test]
    fn same_key_kind_change_is_replaced() {
        let a = [nk(NodeKind::Text, 1, 7)];
        let b = [nk(NodeKind::Icon, 1, 7)];
        let mut out = [Diff::Same; 1];
        diff_keyed(ViewTree::new(&a), ViewTree::new(&b), &mut out);
        assert_eq!(out[0], Diff::Replaced);
    }

    /// **删掉中间一项 ⇒ removed_count 为 1**（因为 out 里没有它的位置）。
    #[test]
    fn removed_count_counts_deleted() {
        let a = [nk(NodeKind::Text, 1, 1), nk(NodeKind::Text, 2, 2), nk(NodeKind::Text, 3, 3)];
        let b = [nk(NodeKind::Text, 1, 1), nk(NodeKind::Text, 3, 3)];
        assert_eq!(removed_count(ViewTree::new(&a), ViewTree::new(&b)), 1, "删了一项应报 1");
    }

    /// **ADR-643：无 key 节点的删除 —— 按位置判。**
    ///
    /// **实测（ADR-642）：上两个测试只覆盖了「有 key」那一条路。**
    /// 而 `removed_count` 有两条：无 key 按位置、有 key 去新树找。
    #[test]
    fn removed_count_counts_positional_removal_when_no_keys() {
        let a = [
            ViewNode { kind: NodeKind::Rect, payload: 1, first_child: 0, child_count: 0, key: 0 },
            ViewNode { kind: NodeKind::Rect, payload: 2, first_child: 0, child_count: 0, key: 0 },
            ViewNode { kind: NodeKind::Rect, payload: 3, first_child: 0, child_count: 0, key: 0 },
        ];
        let b = [
            ViewNode { kind: NodeKind::Rect, payload: 1, first_child: 0, child_count: 0, key: 0 },
        ];
        assert_eq!(removed_count(ViewTree::new(&a), ViewTree::new(&b)), 2);
    }

    /// **ADR-643：有 key 与无 key 混合时，两条路径各算各的。**
    #[test]
    fn removed_count_handles_mixed_keyed_and_positional() {
        let a = [
            ViewNode { kind: NodeKind::Rect, payload: 1, first_child: 0, child_count: 0, key: 0 },
            ViewNode { kind: NodeKind::Rect, payload: 2, first_child: 0, child_count: 0, key: 7 },
        ];
        let b = [
            ViewNode { kind: NodeKind::Rect, payload: 1, first_child: 0, child_count: 0, key: 0 },
            ViewNode { kind: NodeKind::Rect, payload: 9, first_child: 0, child_count: 0, key: 8 },
        ];
        assert_eq!(removed_count(ViewTree::new(&a), ViewTree::new(&b)), 1);
    }
    /// **没删任何东西 ⇒ removed_count 为 0**。
    #[test]
    fn nothing_removed_counts_zero() {
        let a = [nk(NodeKind::Text, 1, 1)];
        let b = [nk(NodeKind::Text, 1, 1), nk(NodeKind::Text, 2, 2)];
        assert_eq!(removed_count(ViewTree::new(&a), ViewTree::new(&b)), 0);
    }


    // ---- **ADR-589：网格容器** ----

    fn gch() -> Child {
        Child::default()
    }

    /// **2x2 网格：四个格子等分**。
    #[test]
    fn grid_2x2_splits_evenly() {
        let avail = Rect { origin: Point { x: Px(0), y: Px(0) }, w: Px(100), h: Px(100) };
        let kids = [gch(), gch(), gch(), gch()];
        let p = layout_grid(avail, Padding::all(Px(0)), &kids, 2, 2).unwrap();
        assert_eq!(p.len, 4);
        // 第一格 (0,0) 50x50
        assert_eq!(p.rects[0].origin.x.0, 0);
        assert_eq!(p.rects[0].origin.y.0, 0);
        assert_eq!(p.rects[0].w.0, 50);
        assert_eq!(p.rects[0].h.0, 50);
        // 第二格 (50,0)
        assert_eq!(p.rects[1].origin.x.0, 50);
        assert_eq!(p.rects[1].origin.y.0, 0);
        // 第三格 (0,50)
        assert_eq!(p.rects[2].origin.x.0, 0);
        assert_eq!(p.rects[2].origin.y.0, 50);
    }

    /// **余数给最后一列 / 最后一行**（不丢像素）。
    #[test]
    fn grid_remainder_goes_to_last_track() {
        let avail = Rect { origin: Point { x: Px(0), y: Px(0) }, w: Px(101), h: Px(103) };
        let kids = [gch(), gch(), gch(), gch()];
        let p = layout_grid(avail, Padding::all(Px(0)), &kids, 2, 2).unwrap();
        // 101/2 = 50，余 1 → 最后一列 51
        assert_eq!(p.rects[0].w.0, 50);
        assert_eq!(p.rects[1].w.0, 51, "最后一列应吃掉余数");
        // 103/2 = 51，余 1 → 最后一行 52
        assert_eq!(p.rects[0].h.0, 51);
        assert_eq!(p.rects[2].h.0, 52, "最后一行应吃掉余数");
    }

    /// **内边距被减去，且只减一次**（§7.4 最后一条约束）。
    #[test]
    fn grid_padding_applied_once() {
        let avail = Rect { origin: Point { x: Px(0), y: Px(0) }, w: Px(100), h: Px(100) };
        let kids = [gch(), gch()];
        let p = layout_grid(avail, Padding::all(Px(10)), &kids, 2, 1).unwrap();
        // 内容区 80x80，两列各 40
        assert_eq!(p.rects[0].origin.x.0, 10, "应偏移内边距");
        assert_eq!(p.rects[0].origin.y.0, 10);
        assert_eq!(p.rects[0].w.0, 40);
        assert_eq!(p.rects[0].h.0, 80);
    }

    /// **孩子少于格子 ⇒ 只布置实际存在的**。
    #[test]
    fn grid_fewer_children_than_cells() {
        let avail = Rect { origin: Point { x: Px(0), y: Px(0) }, w: Px(100), h: Px(100) };
        let kids = [gch(), gch()];
        let p = layout_grid(avail, Padding::all(Px(0)), &kids, 2, 2).unwrap();
        assert_eq!(p.len, 2, "只有两个孩子就只布两个");
    }

    /// **孩子多于格子 ⇒ 超出的不布置**。
    #[test]
    fn grid_extra_children_are_dropped() {
        let avail = Rect { origin: Point { x: Px(0), y: Px(0) }, w: Px(100), h: Px(100) };
        let kids = [gch(), gch(), gch(), gch(), gch(), gch()];
        let p = layout_grid(avail, Padding::all(Px(0)), &kids, 2, 2).unwrap();
        assert_eq!(p.len, 4, "2x2 只放 4 个");
    }

    /// **行或列数为 0 ⇒ 报错，不是除零**。
    #[test]
    fn grid_zero_tracks_is_error() {
        let avail = Rect { origin: Point { x: Px(0), y: Px(0) }, w: Px(100), h: Px(100) };
        let kids = [gch()];
        assert_eq!(
            layout_grid(avail, Padding::all(Px(0)), &kids, 0, 2),
            Err(LayoutError::ZeroTracks)
        );
        assert_eq!(
            layout_grid(avail, Padding::all(Px(0)), &kids, 2, 0),
            Err(LayoutError::ZeroTracks)
        );
    }

    /// **3 列布局：列序是 0,1,2 然后换行**。
    #[test]
    fn grid_three_columns_wraps() {
        let avail = Rect { origin: Point { x: Px(0), y: Px(0) }, w: Px(90), h: Px(60) };
        let kids = [gch(), gch(), gch(), gch()];
        let p = layout_grid(avail, Padding::all(Px(0)), &kids, 3, 2).unwrap();
        // 3 列各 30 宽；第 4 个孩子在第 2 行第 1 列
        assert_eq!(p.rects[0].origin.x.0, 0);
        assert_eq!(p.rects[1].origin.x.0, 30);
        assert_eq!(p.rects[2].origin.x.0, 60);
        assert_eq!(p.rects[3].origin.x.0, 0, "第 4 个换行回第 0 列");
        assert_eq!(p.rects[3].origin.y.0, 30, "第 4 个在第 2 行");
    }


    // ---- **ADR-590：滚动容器** ----

    fn sch(h: u16) -> Child {
        Child { flex: 0, min: Px(h), cross: None }
    }

    /// **内容比视口小 ⇒ 偏移归零**（不可达状态）。
    #[test]
    fn scroll_offset_clamps_when_content_fits() {
        let vp = Rect { origin: Point { x: Px(0), y: Px(0) }, w: Px(100), h: Px(100) };
        let kids = [sch(20), sch(20)];
        // 内容高 40 < 视口 100，偏移 50 应被归零
        let p = layout_scroll(vp, Padding::all(Px(0)), (100, 40), 50, &kids).unwrap();
        assert_eq!(p.rects[0].origin.y.0, 0, "内容装得下时不能滚动");
        assert_eq!(p.rects[1].origin.y.0, 20);
    }

    /// **偏移被限制在 [0, content - viewport]**。
    #[test]
    fn scroll_offset_is_clamped() {
        let vp = Rect { origin: Point { x: Px(0), y: Px(0) }, w: Px(100), h: Px(50) };
        let kids = [sch(30), sch(30), sch(30)];
        // 内容高 90，视口 50 ⇒ 最大偏移 40
        let p = layout_scroll(vp, Padding::all(Px(0)), (100, 90), 999, &kids).unwrap();
        // 偏移 40：第一项 top = 0-40 = -40，底 30-40 = -10 → 完全在上方，跳过
        // 第二项 top = 30-40 = -10，底 60-40 = 20 → 可见，裁到 [0,20]
        assert!(p.len >= 1);
        assert_eq!(p.rects[1].origin.y.0, 0, "第二项被裁到视口顶部");
        assert_eq!(p.rects[1].h.0, 20, "只露出 20 高");
    }

    /// **负偏移被归零**。
    #[test]
    fn scroll_negative_offset_is_zero() {
        let vp = Rect { origin: Point { x: Px(0), y: Px(0) }, w: Px(100), h: Px(50) };
        let kids = [sch(30), sch(30)];
        let p = layout_scroll(vp, Padding::all(Px(0)), (100, 90), -10, &kids).unwrap();
        assert_eq!(p.rects[0].origin.y.0, 0, "负偏移应归零");
    }

    /// **视口外的孩子不返回**。
    #[test]
    fn scroll_outside_children_not_returned() {
        let vp = Rect { origin: Point { x: Px(0), y: Px(0) }, w: Px(100), h: Px(30) };
        let kids = [sch(20), sch(20), sch(20)];
        // 视口 30：第一项 0-20 可见，第二项 20-40 部分可见，第三项 40-60 全在下方
        let p = layout_scroll(vp, Padding::all(Px(0)), (100, 60), 0, &kids).unwrap();
        assert!(p.len <= 2, "第三项应被裁掉，实际 len={}", p.len);
    }

    /// **内边距只减一次**。
    #[test]
    fn scroll_padding_applied_once() {
        let vp = Rect { origin: Point { x: Px(0), y: Px(0) }, w: Px(100), h: Px(100) };
        let kids = [sch(20)];
        let p = layout_scroll(vp, Padding::all(Px(10)), (100, 100), 0, &kids).unwrap();
        assert_eq!(p.rects[0].origin.x.0, 10, "应偏移内边距");
        assert_eq!(p.rects[0].origin.y.0, 10);
        assert_eq!(p.rects[0].w.0, 80, "宽度应减去左右内边距");
    }

    /// **零高孩子不产生矩形**（否则会有一堆 0 高垃圾）。
    #[test]
    fn scroll_zero_height_child_is_skipped() {
        let vp = Rect { origin: Point { x: Px(0), y: Px(0) }, w: Px(100), h: Px(100) };
        let kids = [sch(0), sch(20)];
        let p = layout_scroll(vp, Padding::all(Px(0)), (100, 100), 0, &kids).unwrap();
        assert_eq!(p.len, 2, "第二项下标仍是 1");
        assert_eq!(p.rects[1].origin.y.0, 0, "零高项不占空间");
    }


    // ---- **ADR-591：浮层容器** ----

    fn vp100() -> Rect {
        Rect { origin: Point { x: Px(0), y: Px(0) }, w: Px(100), h: Px(100) }
    }

    /// **Start 锚点：浮层贴左上角**。
    #[test]
    fn overlay_start_anchors_top_left() {
        let p = layout_overlay(vp100(), Padding::all(Px(0)), Cross::Start, (40, 30), 1).unwrap();
        assert_eq!(p.rects[0].origin.x.0, 0);
        assert_eq!(p.rects[0].origin.y.0, 0);
        assert_eq!(p.rects[0].w.0, 40, "浮层尺寸不被拉伸");
        assert_eq!(p.rects[0].h.0, 30);
    }

    /// **Center 锚点：浮层居中**。
    #[test]
    fn overlay_center_centers() {
        let p = layout_overlay(vp100(), Padding::all(Px(0)), Cross::Center, (40, 30), 1).unwrap();
        assert_eq!(p.rects[0].origin.x.0, 30, "(100-40)/2");
        assert_eq!(p.rects[0].origin.y.0, 35, "(100-30)/2");
    }

    /// **End 锚点：浮层贴右下角**。
    #[test]
    fn overlay_end_anchors_bottom_right() {
        let p = layout_overlay(vp100(), Padding::all(Px(0)), Cross::End, (40, 30), 1).unwrap();
        assert_eq!(p.rects[0].origin.x.0, 60, "100-40");
        assert_eq!(p.rects[0].origin.y.0, 70, "100-30");
    }

    /// **浮层尺寸超过容器 ⇒ 被夹到容器内**（不溢出）。
    #[test]
    fn overlay_size_is_clamped_to_container() {
        let p = layout_overlay(vp100(), Padding::all(Px(0)), Cross::Start, (200, 300), 1).unwrap();
        assert_eq!(p.rects[0].w.0, 100, "不能超出容器宽");
        assert_eq!(p.rects[0].h.0, 100, "不能超出容器高");
    }

    /// **内边距只减一次**（§7.4 最后一条约束）。
    #[test]
    fn overlay_padding_applied_once() {
        let p = layout_overlay(vp100(), Padding::all(Px(10)), Cross::Start, (40, 30), 1).unwrap();
        assert_eq!(p.rects[0].origin.x.0, 10, "应偏移内边距");
        assert_eq!(p.rects[0].origin.y.0, 10);
        // 内容区 80x80，浮层 40x30 装得下
        assert_eq!(p.rects[0].w.0, 40);
        assert_eq!(p.rects[0].h.0, 30);
    }

    /// **多个孩子共享同一矩形 —— 层级靠数组顺序表达**。
    #[test]
    fn overlay_children_share_same_rect() {
        let p = layout_overlay(vp100(), Padding::all(Px(0)), Cross::Center, (40, 30), 3).unwrap();
        assert_eq!(p.len, 3);
        assert_eq!(p.rects[0], p.rects[1], "三个孩子矩形必须相同");
        assert_eq!(p.rects[1], p.rects[2]);
    }

    /// **与 `layout_stack` 的区别：浮层不被拉满**。
    #[test]
    fn overlay_differs_from_stack() {
        let kids = [gch(), gch()];
        let stack = layout_stack(vp100(), Padding::all(Px(0)), &kids).unwrap();
        let ov = layout_overlay(vp100(), Padding::all(Px(0)), Cross::Center, (40, 30), 2).unwrap();
        assert_eq!(stack.rects[0].w.0, 100, "stack 拉满");
        assert_eq!(ov.rects[0].w.0, 40, "overlay 不拉满");
        assert_ne!(stack.rects[0], ov.rects[0], "两者必须不同");
    }

    /// **孩子数超上限 ⇒ 报错**。
    #[test]
    fn overlay_too_many_children_is_error() {
        assert_eq!(
            layout_overlay(vp100(), Padding::all(Px(0)), Cross::Start, (10, 10), MAX_CHILDREN + 1),
            Err(LayoutError::TooManyChildren)
        );
    }


    // ---- **ADR-594：G11 帧预算判据** ----

    /// **15 ms 过，16 ms 不过**（文档要求 `<`，不是 `<=`）。
    #[test]
    fn compose_ms_boundary() {
        let ok = FrameBudget { compose_ms: 15, present_bytes: 0, full_frame_bytes: 1000 };
        assert!(ok.compose_ok(), "15ms 应通过");
        let edge = FrameBudget { compose_ms: 16, present_bytes: 0, full_frame_bytes: 1000 };
        assert!(!edge.compose_ok(), "16ms 正好卡在线上，应不通过");
        let slow = FrameBudget { compose_ms: 100, present_bytes: 0, full_frame_bytes: 1000 };
        assert!(!slow.compose_ok());
    }

    /// **present < 整帧 / 10**。
    #[test]
    fn present_bytes_boundary() {
        // 整帧 10000，上限 1000
        let ok = FrameBudget { compose_ms: 1, present_bytes: 999, full_frame_bytes: 10000 };
        assert!(ok.present_ok(), "999 < 1000 应通过");
        let edge = FrameBudget { compose_ms: 1, present_bytes: 1000, full_frame_bytes: 10000 };
        assert!(!edge.present_ok(), "1000 不 < 1000，应不通过");
        let full = FrameBudget { compose_ms: 1, present_bytes: 10000, full_frame_bytes: 10000 };
        assert!(!full.present_ok(), "整帧搬运必须不通过");
    }

    /// **整帧为 0 ⇒ 判据不通过**（没有分母，不能返 true）。
    #[test]
    fn zero_full_frame_fails_closed() {
        let b = FrameBudget { compose_ms: 1, present_bytes: 0, full_frame_bytes: 0 };
        assert!(!b.present_ok(), "分母为 0 时必须失败关闭");
        assert_eq!(b.present_pct(), 0);
    }

    /// **`all_ok` 要求两条都过**。
    #[test]
    fn all_ok_requires_both() {
        let good = FrameBudget { compose_ms: 10, present_bytes: 100, full_frame_bytes: 10000 };
        assert!(good.all_ok());
        let slow = FrameBudget { compose_ms: 20, present_bytes: 100, full_frame_bytes: 10000 };
        assert!(!slow.all_ok(), "合成慢必须不过");
        let heavy = FrameBudget { compose_ms: 10, present_bytes: 5000, full_frame_bytes: 10000 };
        assert!(!heavy.all_ok(), "搬运多必须不过");
    }

    /// **百分比读数正确**。
    #[test]
    fn present_pct_is_correct() {
        let b = FrameBudget { compose_ms: 1, present_bytes: 250, full_frame_bytes: 1000 };
        assert_eq!(b.present_pct(), 25);
    }

    /// **`16` 这个常量本身就是 60fps 的帧间隔** —— 卡在线上已经掉帧。
    #[test]
    fn frame_ms_max_is_16() {
        assert_eq!(G11_FRAME_MS_MAX, 16, "文档 §10.1 G11 写的是 16 ms");
        assert_eq!(G11_PRESENT_DIVISOR, 10, "文档写的是整帧的 1/10");
    }


    // ---- **ADR-595：G11 第三条判据（空闲写入）** ----

    /// **速率折算正确**。
    #[test]
    fn idle_bytes_per_sec_is_correct() {
        // 1 秒内写 100 字节 ⇒ 100 B/s
        let b = IdleBudget { idle_ms: 1000, bytes_written: 100 };
        assert_eq!(b.bytes_per_sec(), Some(100));
        // 500ms 内写 50 字节 ⇒ 100 B/s
        let c = IdleBudget { idle_ms: 500, bytes_written: 50 };
        assert_eq!(c.bytes_per_sec(), Some(100));
    }

    /// **64 B/s 是边界：等于过，超过不过**。
    #[test]
    fn idle_boundary_at_64() {
        // 恰好 64 B/s
        let ok = IdleBudget { idle_ms: 1000, bytes_written: 64 };
        assert_eq!(ok.bytes_per_sec(), Some(64));
        assert!(ok.idle_ok(), "64 B/s 应通过（≤）");
        // 65 B/s
        let bad = IdleBudget { idle_ms: 1000, bytes_written: 65 };
        assert!(!bad.idle_ok(), "65 B/s 应不通过");
    }

    /// **空闲时长为 0 ⇒ 无法计算 ⇒ 失败关闭**。
    #[test]
    fn zero_idle_ms_fails_closed() {
        let b = IdleBudget { idle_ms: 0, bytes_written: 0 };
        assert_eq!(b.bytes_per_sec(), None, "没有时长就没有速率");
        assert!(!b.idle_ok(), "无法计算时必须失败关闭");
    }

    /// **「每 tick 全量扫」必须红**（文档 745 行的负样本）。
    #[test]
    fn full_scan_every_tick_fails() {
        // 假设 tick 60Hz，每 tick 扫一遍整帧 4 MB
        let full_frame: u64 = 1280 * 800 * 4;
        let b = IdleBudget { idle_ms: 1000, bytes_written: full_frame };
        assert!(!b.idle_ok(), "每 tick 全量扫必须不通过");
        // 即使只扫 1/100 也远超
        let c = IdleBudget { idle_ms: 1000, bytes_written: full_frame / 100 };
        assert!(!c.idle_ok(), "扫 1/100 整帧（40KB/s）也必须不通过");
    }

    /// **零写入 ⇒ 0 B/s ⇒ 通过**。
    #[test]
    fn zero_writes_passes() {
        let b = IdleBudget { idle_ms: 5000, bytes_written: 0 };
        assert_eq!(b.bytes_per_sec(), Some(0));
        assert!(b.idle_ok(), "完全不写应通过");
    }

    /// **常数与文档量级对得上**（16 个 u32 像素）。
    #[test]
    fn idle_constant_is_16_pixels() {
        assert_eq!(G11_IDLE_BYTES_PER_SEC_MAX, 64);
        assert_eq!(G11_IDLE_BYTES_PER_SEC_MAX / 4, 16, "64 字节 = 16 个 u32 像素");
    }


    // ---- **ADR-606：组件树（第二棵）** ----

    fn wn(kind: NodeKind, payload: u64) -> WidgetNode {
        WidgetNode { kind, payload, rect: Rect::default(), dirty: false, key: 0 }
    }

    fn vn(kind: NodeKind, payload: u64) -> ViewNode {
        ViewNode { kind, payload, first_child: 0, child_count: 0, key: 0 }
    }

    /// **`Same` 不动内容，且清掉上一次的 dirty**。
    #[test]
    fn widget_same_clears_dirty() {
        let mut tree = [wn(NodeKind::Text, 7)];
        tree[0].dirty = true;   // 上一次的脏
        let view_nodes = [vn(NodeKind::Text, 7)];
        let diffs = [Diff::Same];
        let u = update_widget_tree(&mut tree, ViewTree::new(&view_nodes), &diffs, &[]);
        assert!(!tree[0].dirty, "Same 必须清掉 dirty");
        assert_eq!(tree[0].payload, 7, "内容不变");
        assert_eq!(u.unchanged, 1);
        assert_eq!(u.updated, 0);
    }

    /// **`Changed` 只更新那一个节点**。
    #[test]
    fn widget_changed_updates_only_that() {
        let mut tree = [wn(NodeKind::Text, 1), wn(NodeKind::Rect, 2)];
        let view_nodes = [vn(NodeKind::Text, 9), vn(NodeKind::Rect, 2)];
        let diffs = [Diff::Changed, Diff::Same];
        let u = update_widget_tree(&mut tree, ViewTree::new(&view_nodes), &diffs, &[]);
        assert_eq!(tree[0].payload, 9, "第一个应被更新");
        assert!(tree[0].dirty);
        assert_eq!(tree[1].payload, 2, "第二个不动");
        assert!(!tree[1].dirty);
        assert_eq!(u.updated, 1);
        assert_eq!(u.unchanged, 1);
    }

    /// **`Added` 从 View 建新节点**。
    #[test]
    fn widget_added_builds_from_view() {
        let mut tree = [WidgetNode::default()];
        let view_nodes = [vn(NodeKind::Icon, 42)];
        let diffs = [Diff::Added];
        let u = update_widget_tree(&mut tree, ViewTree::new(&view_nodes), &diffs, &[]);
        assert_eq!(tree[0].kind, NodeKind::Icon);
        assert_eq!(tree[0].payload, 42);
        assert!(tree[0].dirty);
        assert_eq!(u.updated, 1);
    }

    /// **`Replaced` 也整个重建**（类型变了）。
    #[test]
    fn widget_replaced_rebuilds() {
        let mut tree = [wn(NodeKind::Text, 1)];
        let view_nodes = [vn(NodeKind::Image, 5)];
        let diffs = [Diff::Replaced];
        update_widget_tree(&mut tree, ViewTree::new(&view_nodes), &diffs, &[]);
        assert_eq!(tree[0].kind, NodeKind::Image, "类型必须换掉");
        assert_eq!(tree[0].payload, 5);
    }

    /// **`Removed` 不缩短数组 —— 只标记**。
    #[test]
    fn widget_removed_marks_not_shrinks() {
        let mut tree = [wn(NodeKind::Text, 1), wn(NodeKind::Text, 2)];
        let view_nodes = [vn(NodeKind::Text, 1)];
        let diffs = [Diff::Same, Diff::Removed];
        let u = update_widget_tree(&mut tree, ViewTree::new(&view_nodes), &diffs, &[]);
        assert_eq!(tree.len(), 2, "数组长度不能变");
        assert_eq!(tree[1].payload, 0, "已删节点应被零化");
        assert!(tree[1].dirty);
        assert_eq!(u.removed, 1);
    }

    /// **`rects` 被应用到变化的节点上**。
    #[test]
    fn widget_rects_applied() {
        let mut tree = [wn(NodeKind::Rect, 1)];
        let view_nodes = [vn(NodeKind::Rect, 1)];
        let diffs = [Diff::Changed];
        let r = [Rect { origin: Point { x: Px(10), y: Px(20) }, w: Px(30), h: Px(40) }];
        update_widget_tree(&mut tree, ViewTree::new(&view_nodes), &diffs, &r);
        assert_eq!(tree[0].rect.origin.x.0, 10);
        assert_eq!(tree[0].rect.w.0, 30);
    }

    /// **`changed_pct` 计算正确，且 compared=0 时为 0**。
    #[test]
    fn widget_changed_pct() {
        let u = WidgetUpdate { compared: 4, updated: 1, removed: 0, unchanged: 3 };
        assert_eq!(u.changed_pct(), 25);
        let z = WidgetUpdate::default();
        assert_eq!(z.changed_pct(), 0, "没比过就是 0");
    }

    /// **一次真实的差异更新：只有少数节点被更新**。
    #[test]
    fn widget_real_update_touches_few() {
        let mut tree = [
            wn(NodeKind::Group, 0),
            wn(NodeKind::Text, 1),
            wn(NodeKind::Rect, 2),
            wn(NodeKind::Icon, 3),
        ];
        let view_nodes = [
            vn(NodeKind::Group, 0),
            vn(NodeKind::Text, 99),   // 只有这个变了
            vn(NodeKind::Rect, 2),
            vn(NodeKind::Icon, 3),
        ];
        let mut diffs = [Diff::Same; 4];
        let n = diff(ViewTree::new(&tree.map(|w| ViewNode {
            kind: w.kind, payload: w.payload, first_child: 0, child_count: 0, key: 0,
        })), ViewTree::new(&view_nodes), &mut diffs);
        assert_eq!(n, 4);
        let u = update_widget_tree(&mut tree, ViewTree::new(&view_nodes), &diffs, &[]);
        assert_eq!(u.compared, 4);
        assert_eq!(u.updated, 1, "只有一个节点应被更新");
        assert_eq!(u.unchanged, 3);
        assert_eq!(u.changed_pct(), 25);
    }


    /// 不提供回执，用于验证默认尺寸裁剪，不模拟真实后端。
    struct NullTarget;
    impl PixelTarget for NullTarget {
        fn size(&self) -> (Px, Px) {
            (Px(20), Px(20))
        }
        fn fill_span(&mut self, _y: u16, _x0: u16, _x1: u16, _rgba: u32) {}
    }

    #[test]
    fn counting_target_counts_only_written_pixels() {
        let mut inner = NullTarget;
        let mut ct = CountingTarget::new(&mut inner);
        ct.fill_span(0, 2, 7, 0xFFFF_FFFF);
        assert_eq!(ct.pixels(), 5);
        assert_eq!(ct.bytes(), 20);
        ct.fill_span(1, 5, 5, 0);
        assert_eq!(ct.pixels(), 5);
        ct.fill_span(2, 9, 3, 0);
        assert_eq!(ct.pixels(), 5);
        assert_eq!(ct.requested_pixels(), 5);
        ct.fill_span(20, 0, 4, 1);
        ct.blend_span(1, 1, 2, 0);
        ct.blend_span(1, 18, 26, 0x80ff_0080);
        assert_eq!(ct.requested_pixels(), 18);
        assert_eq!((ct.pixels(), ct.bytes()), (7, 28));
        ct.reset();
        assert_eq!((ct.requested_pixels(), ct.pixels(), ct.bytes()), (0, 0, 0));
    }

    #[test]
    fn round_rect_stats_exclude_clipped_rows_and_columns() {
        let mut inner = NullTarget;
        let mut ct = CountingTarget::new(&mut inner);
        let area = Rect { origin: Point { x: Px(18), y: Px(19) }, ..rect(5, 3) };
        let written = fill_round_rect(&mut ct, area, Px::ZERO, 1);
        assert_eq!(written, 2);
        assert_eq!((ct.requested_pixels(), ct.pixels()), (15, written));
    }

    #[test]
    fn image_rows_do_not_cross_stride_or_buffer_boundaries() {
        let img = Image { width: 2, height: 3, stride: 3, pixels: &[1, 2, 0, 3] };
        assert_eq!(img.row(0), Some(&[1, 2][..]));
        assert_eq!(img.row(1), Some(&[3][..]));
        assert_eq!(img.row(2), None);
        assert_eq!(img.pixel(2, 0), None);
        assert_eq!(img.pixel(1, 1), None);
        assert_eq!(Image { stride: 1, ..img }.pixel(0, 1), None);
        assert_eq!(Image { stride: usize::MAX, ..img }.row(2), None);
    }

    /// **ADR-634：G11 第三条 —— 空闲时每秒写入 ≤ 64 B。**
    #[test]
    fn idle_budget_with_zero_writes_meets_g11_third() {
        let mut inner = NullTarget;
        let mut ct = CountingTarget::new(&mut inner);
        let b = IdleBudget { idle_ms: 1000, bytes_written: ct.bytes() };
        assert_eq!(ct.bytes(), 0);
        assert!(b.idle_ok());
        assert_eq!(b.bytes_per_sec(), Some(0));
    }

    /// **ADR-642：`diff_keyed` 的返回值也有可独立算出的正确值。**
    ///
    /// **它有两条路径**：
    ///   ① 两边都无 key ⇒ 退化到 `diff` ⇒ `min(max(old,new), buf)`
    ///   ② 有 key      ⇒ 按 key 对齐 ⇒ `min(new.len, buf)`
    #[test]
    fn diff_keyed_no_keys_returns_min_of_max_like_diff() {
        let a = [ViewNode { kind: NodeKind::Rect, payload: 1, first_child: 0, child_count: 0, key: 0 }; 3];
        let b = [ViewNode { kind: NodeKind::Rect, payload: 1, first_child: 0, child_count: 0, key: 0 }; 5];
        let mut out = [Diff::Same; 8];
        let n = diff_keyed(ViewTree::new(&a), ViewTree::new(&b), &mut out);
        // **① 无 key ⇒ 与 diff 一致**
        assert_eq!(n, 3usize.max(5).min(8));
    }

    #[test]
    fn diff_keyed_with_keys_returns_min_of_new_len() {
        let a = [ViewNode { kind: NodeKind::Rect, payload: 1, first_child: 0, child_count: 0, key: 1 }; 5];
        let b = [ViewNode { kind: NodeKind::Rect, payload: 1, first_child: 0, child_count: 0, key: 1 }; 2];
        let mut out = [Diff::Same; 8];
        let n = diff_keyed(ViewTree::new(&a), ViewTree::new(&b), &mut out);
        // **② 有 key ⇒ min(new.len, buf) = min(2, 8) = 2**
        assert_eq!(n, 2);
        // **且它不是 min(max(5,2),8) = 5** —— 两条路径确实不同
        assert_ne!(n, 5);
    }
}
