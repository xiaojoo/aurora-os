//! **AuroraUI Desktop**：自研 AUI 图形框架之上的系统桌面（1280×800 设计基线）。
//!
//! ## 定位
//!
//! - **纯 `no_std`、零 `unsafe`、零堆分配**：固定数组状态机，可同时编进内核（`desktop-ui`
//!   特性）与宿主测试。
//! - **对齐 host-ui 的界面设计**：主题取自 `aui-widgets::theme`（与 `crates/host-ui/ui/theme/theme.slint`
//!   逐项对账）；桌面六个图标、图标大小三档与四种排序方式是 `crates/host-ui/src/desktop.rs`
//!   语义的整数 / 无堆移植；窗口标题栏、Dock、启动器、控制中心、设置页、文件行、侧栏行等
//!   全部由 `aui-shell` / `aui-widgets` 的既有构件拼装。
//! - **事件 → 脏矩形**：所有交互走 [`Desktop::on_click`] / [`Desktop::on_pointer_move`] /
//!   [`Desktop::on_right_click`] / [`Desktop::on_wheel`] / [`Desktop::on_key`] /
//!   [`Desktop::tick`]，每个入口返回一个 [`Update`]（最多 4 个脏矩形）；调用方只需用
//!   [`Desktop::render`] 对每个脏矩形裁剪重画并上屏。
//! - **颜色约定**：所有传给 `PixelTarget::fill_span` / `TextStyle` 的颜色都是不透明
//!   `0xFFRRGGBB`（见 [`rgb`]）。内核 `Frame` 上屏时只取低 24 位，因此要经 [`rgb`] 把
//!   主题的 24 位 token 提升成带 alpha 的 32 位值；直接传 `theme::color::BG0` 这类 24 位值
//!   给文本，低字节会被当成 alpha 参与混合而走色。
//!
//! ## 内置应用
//!
//! 文件（进程内静态目录模型，**未接 VFS**）、终端（进程内演示 `auish`，**未连接 shell 进程**）、
//! 设置（外观 / 桌面 / 系统，改动真实影响壁纸、强调色、图标大小与排序）、计算器（逻辑用
//! `aui-calc`：`Calc` / `CalcMsg` / `handle`）、编辑器（384 字节固定缓冲、UTF-8 安全退格）、
//! 关于（诚实信息页）。
//!
//! ## 未实现（诚实边界）
//!
//! 桌面图标拖动/自由摆放、文件系统真实读写、真实 shell 进程、中文输入法、窗口缩放、
//! 多桌面/工作区、通知中心与日历弹层。这些在 `host-ui` 里存在原型，但本片不伪装已接通。

#![cfg_attr(not(test), no_std)]
#![warn(missing_docs)]

mod apps;
mod paint;
#[cfg(test)]
mod tests;

pub use apps::{
    cmp_icons, sort_order, write_hms, EditorState, FileDir, FileEntry, FilesState, IconMeta,
    IconSize, SortKey, TermState, DEFAULT_ORDER, ED_BUF, FILE_DIRS, ICONS, ICON_COUNT,
    TERM_INPUT_MAX, TERM_LINES, TERM_LINE_BYTES, TODO_INIT,
};

use aui_calc::{Calc, CalcMsg, Op};
use aui_core::{Anim, Easing, PixelTarget, Point, Px, Rect};

// ---------------------------------------------------------------------------
// 主题 token（与 aui-widgets::theme 同一组值）
// ---------------------------------------------------------------------------

/// 把 24 位主题 token（`0xRRGGBB`）提升成不透明 `0xFFRRGGBB`。
///
/// AUI / 内核 `Frame` 约定见模块头：填充与文本都必须传 32 位值。
#[inline]
pub const fn rgb(token: u32) -> u32 {
    0xFF00_0000 | (token & 0x00FF_FFFF)
}

/// 两个 24 位颜色按比例混合：`pct` 是 `a` 的百分比（0..=100），返回不透明 32 位色。
pub fn mix(a: u32, b: u32, pct: u8) -> u32 {
    let p = (pct.min(100)) as u32;
    let q = 100 - p;
    let ch = |shift: u32| -> u32 {
        let av = (a >> shift) & 0xFF;
        let bv = (b >> shift) & 0xFF;
        ((av * p + bv * q) / 100).min(0xFF)
    };
    rgb((ch(16) << 16) | (ch(8) << 8) | ch(0))
}

/// 三种强调色（靛蓝 / 珊瑚 / 薄荷）。
pub const ACCENTS: [u32; 3] = [0x3D_5A_FE, 0xFF_7A_66, 0x2F_D6_A8];
/// 强调色名称。
pub const ACCENT_NAMES: [&str; 3] = ["靛蓝", "珊瑚", "薄荷"];
/// 三套壁纸名称（极光 / 黎明 / 青川）。
pub const WALLPAPER_NAMES: [&str; 3] = ["极光", "黎明", "青川"];
/// 三套壁纸的三段渐变（上 / 中 / 下）。
pub const WALLPAPER_STOPS: [[u32; 3]; 3] = [
    [0x07_0C_1C, 0x0E_2B_4A, 0x1C_7F_72],
    [0x1B_0E_2E, 0x5B_23_4F, 0xE5_8A_57],
    [0x07_16_1E, 0x10_40_4A, 0x2E_8C_78],
];

/// 壁纸第 `y` 行的颜色（`h` 行总高），三段线性插值。
pub fn wallpaper_color(wp: usize, y: u16, h: u16) -> u32 {
    let stops = WALLPAPER_STOPS[wp % 3];
    if h <= 1 {
        return rgb(stops[0]);
    }
    let denom = (h - 1) as u32;
    let t = (y as u32 * 1000) / denom; // 0..=1000
    if t <= 500 {
        let pct = (100 - t / 5) as u8;
        mix(stops[0], stops[1], pct)
    } else {
        let pct = ((1000 - t) / 5) as u8;
        mix(stops[1], stops[2], pct)
    }
}

/// 第 `idx` 个强调色的不透明 32 位值。
pub fn accent_rgba(idx: u8) -> u32 {
    rgb(ACCENTS[(idx as usize) % 3])
}

/// 强调色底上的文字颜色（薄荷偏亮用深色字，其余用白字）。
pub fn on_accent(idx: u8) -> u32 {
    if (idx as usize) % 3 == 2 {
        rgb(0x07_0A_11)
    } else {
        rgb(0xFF_FF_FF)
    }
}

// ---------------------------------------------------------------------------
// 布局常量
// ---------------------------------------------------------------------------

/// 顶栏高度（与 aui-shell `BAR_H` 一致）。
pub const TOPBAR_H: u16 = 36;
/// Dock 面板高度。
pub const DOCK_H: u16 = 56;
/// Dock 距屏幕底边的间距。
pub const DOCK_MARGIN: u16 = 8;
/// Dock 单个槽位宽。
pub const DOCK_SLOT_W: u16 = 72;
/// Dock 槽位数：1 个启动器 + 6 个应用。
pub const DOCK_SLOTS: usize = 7;
/// Dock 面板宽（7 槽 + 左右 8px 内边距）。
pub const DOCK_W: u16 = DOCK_SLOT_W * DOCK_SLOTS as u16 + 16;
/// 窗口标题栏高度。
pub const WINDOW_TITLEBAR_H: u16 = 34;
/// 右键菜单宽。
pub const CTX_W: u16 = 168;
/// 右键菜单行高。
pub const CTX_ROW_H: u16 = 32;
/// 右键菜单上下内边距。
pub const CTX_PAD: u16 = 4;
/// 文件管理器侧栏宽。
pub const FILES_SIDEBAR_W: u16 = 144;
/// 设置页侧栏宽。
pub const SETTINGS_SIDEBAR_W: u16 = 150;
/// 应用总数。
pub const APP_COUNT: usize = 6;

/// 构造一个矩形。
pub const fn rect(x: u16, y: u16, w: u16, h: u16) -> Rect {
    Rect {
        origin: Point { x: Px(x), y: Px(y) },
        w: Px(w),
        h: Px(h),
    }
}

/// 点是否在矩形内（右/下边界开区间）。
pub fn rect_contains(r: Rect, x: u16, y: u16) -> bool {
    x >= r.origin.x.0
        && y >= r.origin.y.0
        && x < r.origin.x.0.saturating_add(r.w.0)
        && y < r.origin.y.0.saturating_add(r.h.0)
}

/// 两个矩形的并（空矩形视为单位元）。
pub fn rect_union(a: Rect, b: Rect) -> Rect {
    if a.w.0 == 0 || a.h.0 == 0 {
        return b;
    }
    if b.w.0 == 0 || b.h.0 == 0 {
        return a;
    }
    let x0 = a.origin.x.0.min(b.origin.x.0);
    let y0 = a.origin.y.0.min(b.origin.y.0);
    let ax1 = a.origin.x.0.saturating_add(a.w.0);
    let bx1 = b.origin.x.0.saturating_add(b.w.0);
    let ay1 = a.origin.y.0.saturating_add(a.h.0);
    let by1 = b.origin.y.0.saturating_add(b.h.0);
    rect(
        x0,
        y0,
        ax1.max(bx1).saturating_sub(x0),
        ay1.max(by1).saturating_sub(y0),
    )
}

/// 两个矩形的交（无交返回 `None`）。
pub fn rect_intersect(a: Rect, b: Rect) -> Option<Rect> {
    let x0 = a.origin.x.0.max(b.origin.x.0);
    let y0 = a.origin.y.0.max(b.origin.y.0);
    let x1 = a
        .origin
        .x
        .0
        .saturating_add(a.w.0)
        .min(b.origin.x.0.saturating_add(b.w.0));
    let y1 = a
        .origin
        .y
        .0
        .saturating_add(a.h.0)
        .min(b.origin.y.0.saturating_add(b.h.0));
    if x1 > x0 && y1 > y0 {
        Some(rect(x0, y0, x1 - x0, y1 - y0))
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// 脏矩形集合
// ---------------------------------------------------------------------------

/// 一次交互产生的脏矩形集合（最多 4 条）。
///
/// 合并策略参考 LVGL `lv_refr_join_area` 与 Slint `DirtyRegion::add_box`：
/// 已被覆盖的矩形直接丢弃；新矩形包含旧矩形时替换旧矩形；两条矩形只有在包围盒面积
/// **小于**两者面积之和时才合并（否则会多刷空白像素）；满 4 条时优先并入增长最小的
/// 那一条。任何合并都取包围盒，保证覆盖范围不丢失、不缩水。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Update {
    rects: [Rect; 4],
    n: u8,
}

fn rect_area(r: Rect) -> u64 {
    u64::from(r.w.0) * u64::from(r.h.0)
}

fn rect_covers(outer: Rect, inner: Rect) -> bool {
    outer.origin.x.0 <= inner.origin.x.0
        && outer.origin.y.0 <= inner.origin.y.0
        && outer.origin.x.0.saturating_add(outer.w.0) >= inner.origin.x.0.saturating_add(inner.w.0)
        && outer.origin.y.0.saturating_add(outer.h.0) >= inner.origin.y.0.saturating_add(inner.h.0)
}

impl Update {
    /// 空更新。
    pub const fn none() -> Self {
        Update {
            rects: [rect(0, 0, 0, 0); 4],
            n: 0,
        }
    }

    /// 整屏更新。
    pub fn full(w: u16, h: u16) -> Self {
        let mut u = Update::none();
        u.push(rect(0, 0, w, h));
        u
    }

    /// 单个矩形更新。
    pub fn one(r: Rect) -> Self {
        let mut u = Update::none();
        u.push(r);
        u
    }

    /// 是否没有任何脏区。
    pub const fn is_empty(&self) -> bool {
        self.n == 0
    }

    /// 脏矩形个数。
    pub const fn len(&self) -> usize {
        self.n as usize
    }

    /// 第 `i` 个脏矩形。
    pub fn get(&self, i: usize) -> Option<Rect> {
        if i < self.n as usize {
            Some(self.rects[i])
        } else {
            None
        }
    }

    /// 加入一个矩形；为空矩形时忽略；按上面的策略去重、合并，始终不超过 4 条。
    pub fn push(&mut self, r: Rect) {
        if r.w.0 == 0 || r.h.0 == 0 {
            return;
        }
        let mut n = self.n as usize;
        let mut i = 0usize;
        while i < n {
            let e = self.rects[i];
            if rect_covers(e, r) {
                return;
            }
            if rect_covers(r, e) {
                let mut k = i;
                while k + 1 < n {
                    self.rects[k] = self.rects[k + 1];
                    k += 1;
                }
                n -= 1;
                continue;
            }
            i += 1;
        }
        if n < 4 {
            self.rects[n] = r;
            n += 1;
        } else {
            // 满 4 条：并入包围盒增量最小的那条（同面积取靠前者，保证确定性）。
            let mut best = 0usize;
            let mut best_gain = u64::MAX;
            let mut k = 0usize;
            while k < n {
                let gain = rect_area(rect_union(self.rects[k], r))
                    .saturating_sub(rect_area(self.rects[k]));
                if gain < best_gain {
                    best_gain = gain;
                    best = k;
                }
                k += 1;
            }
            self.rects[best] = rect_union(self.rects[best], r);
        }
        // 反复合并「包围盒比两块加起来更省」的矩形，直到稳定。
        loop {
            let mut found: Option<(usize, usize, Rect)> = None;
            'pair: for a in 0..n {
                let mut b = a + 1;
                while b < n {
                    let merged = rect_union(self.rects[a], self.rects[b]);
                    let sum = rect_area(self.rects[a]) + rect_area(self.rects[b]);
                    if rect_area(merged) < sum {
                        found = Some((a, b, merged));
                        break 'pair;
                    }
                    b += 1;
                }
            }
            let Some((a, b, merged)) = found else {
                break;
            };
            self.rects[a] = merged;
            let mut k = b;
            while k + 1 < n {
                self.rects[k] = self.rects[k + 1];
                k += 1;
            }
            n -= 1;
        }
        self.n = n as u8;
    }

    /// 合并另一个更新。
    pub fn merge(&mut self, other: Update) {
        let mut i = 0usize;
        while i < other.n as usize {
            self.push(other.rects[i]);
            i += 1;
        }
    }

    /// 全部脏矩形的包围盒（空更新返回 `None`）。
    pub fn bounds(&self) -> Option<Rect> {
        let mut i = 0usize;
        let mut acc = rect(0, 0, 0, 0);
        while i < self.n as usize {
            acc = rect_union(acc, self.rects[i]);
            i += 1;
        }
        if acc.w.0 == 0 || acc.h.0 == 0 {
            None
        } else {
            Some(acc)
        }
    }
}

// ---------------------------------------------------------------------------
// 裁剪绘制目标
// ---------------------------------------------------------------------------

/// 把任意 [`PixelTarget`] 包一层矩形裁剪：`fill_span` 只把落在裁剪框内的线段转发给内层。
///
/// 这是桌面渲染唯一的裁剪实现（`aui-render::execute_clipped` 只裁 `DrawCmd`，不裁
/// `fill_span`；文本与壁纸直接走 `fill_span`，所以必须在这一层统一裁）。
pub struct ClipTarget<'a, T: PixelTarget> {
    inner: &'a mut T,
    clip: Rect,
}

impl<'a, T: PixelTarget> ClipTarget<'a, T> {
    /// 用 `clip` 裁剪 `inner`。
    pub fn new(inner: &'a mut T, clip: Rect) -> Self {
        ClipTarget { inner, clip }
    }
}

impl<T: PixelTarget> PixelTarget for ClipTarget<'_, T> {
    fn size(&self) -> (Px, Px) {
        self.inner.size()
    }

    fn fill_span(&mut self, y: u16, x0: u16, x1: u16, rgba: u32) {
        let cy0 = self.clip.origin.y.0;
        let cy1 = cy0.saturating_add(self.clip.h.0);
        if y < cy0 || y >= cy1 {
            return;
        }
        let cx0 = self.clip.origin.x.0;
        let cx1 = cx0.saturating_add(self.clip.w.0);
        let a = x0.max(cx0);
        let b = x1.min(cx1);
        if a < b {
            self.inner.fill_span(y, a, b, rgba);
        }
    }
}

// ---------------------------------------------------------------------------
// 应用与窗口
// ---------------------------------------------------------------------------

/// 桌面内置应用（Dock 槽 1..6 的顺序）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum App {
    /// 文件。
    Files = 0,
    /// 终端。
    Terminal = 1,
    /// 设置。
    Settings = 2,
    /// 计算器。
    Calculator = 3,
    /// 编辑器。
    Editor = 4,
    /// 关于。
    About = 5,
}

impl App {
    /// 全部应用（也是 Dock 顺序与启动器磁贴顺序）。
    pub const ALL: [App; APP_COUNT] = [
        App::Files,
        App::Terminal,
        App::Settings,
        App::Calculator,
        App::Editor,
        App::About,
    ];

    /// 0..6 下标。
    pub const fn index(self) -> usize {
        self as usize
    }

    /// 由下标还原。
    pub const fn from_index(i: usize) -> Option<App> {
        match i {
            0 => Some(App::Files),
            1 => Some(App::Terminal),
            2 => Some(App::Settings),
            3 => Some(App::Calculator),
            4 => Some(App::Editor),
            5 => Some(App::About),
            _ => None,
        }
    }

    /// 标题栏 / 顶栏 / Dock 提示用名称。
    pub const fn title(self) -> &'static str {
        match self {
            App::Files => "文件",
            App::Terminal => "终端",
            App::Settings => "设置",
            App::Calculator => "计算器",
            App::Editor => "编辑器",
            App::About => "关于",
        }
    }
}

/// 单个应用窗口的状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Win {
    /// 是否已打开。
    pub open: bool,
    /// 是否最小化。
    pub minimized: bool,
    /// 是否最大化。
    pub maximized: bool,
    /// 普通状态下的左上角 x。
    pub x: u16,
    /// 普通状态下的左上角 y。
    pub y: u16,
    /// 普通状态下的宽。
    pub w: u16,
    /// 普通状态下的高。
    pub h: u16,
}

impl Win {
    const fn closed() -> Win {
        Win {
            open: false,
            minimized: false,
            maximized: false,
            x: 0,
            y: 0,
            w: 0,
            h: 0,
        }
    }
}

/// 右键菜单状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CtxMenu {
    /// 是否打开。
    pub open: bool,
    /// 鼠标右键时的原始 x（绘制/命中时再夹紧到屏内）。
    pub x: u16,
    /// 鼠标右键时的原始 y。
    pub y: u16,
    /// `-1` = 桌面菜单；`>= 0` = 对应应用窗口菜单。
    pub target: i8,
}

/// 计算器 16 键（4×4）的键面文字。
pub const CALC_KEYS: [&str; 16] = [
    "7", "8", "9", "÷", "4", "5", "6", "×", "1", "2", "3", "−", "C", "0", "=", "+",
];

/// 弹层（启动器 / 控制中心 / 右键菜单）展开缓动的时长（毫秒）。
pub const OVERLAY_ANIM_MS: u64 = 140;
/// 标题栏双击最大化的最大间隔（毫秒）。
pub const DOUBLE_CLICK_MS: u64 = 400;
/// 标题栏双击允许的指针位移（像素）。
pub const DOUBLE_CLICK_SLOP: u16 = 6;

// ---------------------------------------------------------------------------
// Desktop
// ---------------------------------------------------------------------------

/// AuroraUI 桌面状态机：所有界面状态、命中测试与事件分发。
pub struct Desktop {
    screen_w: u16,
    screen_h: u16,
    /// 当前壁纸编号 0..3（极光 / 黎明 / 青川）。
    pub(crate) wallpaper: u8,
    /// 当前强调色编号 0..3（靛蓝 / 珊瑚 / 薄荷）。
    pub(crate) accent: u8,
    /// 桌面图标大小档位。
    pub(crate) icon_size: IconSize,
    /// 桌面图标排序方式。
    pub(crate) sort_key: SortKey,
    /// 桌面图标排列顺序：`order[k]` 是排在第 k 位的图标下标。
    pub(crate) order: [u8; ICON_COUNT],
    /// 选中的桌面图标（-1 = 无）。
    pub(crate) selected_icon: i8,
    /// 启动器是否展开。
    pub(crate) launcher_open: bool,
    /// 控制中心是否展开。
    pub(crate) control_open: bool,
    /// 右键菜单。
    pub(crate) ctx: CtxMenu,
    /// 当前聚焦应用下标（-1 = 无）。
    pub(crate) focus: i8,
    /// 窗口堆叠顺序（底 → 顶）：只包含打开且未最小化的应用下标。
    stack: [u8; APP_COUNT],
    stack_len: u8,
    /// 六个应用窗口。
    pub(crate) wins: [Win; APP_COUNT],
    /// 正在拖动的窗口（-1 = 未拖动）。
    pub(crate) drag: i8,
    /// 拖动时鼠标相对窗口左上角的偏移。
    pub(crate) drag_dx: i16,
    pub(crate) drag_dy: i16,
    /// 最近一次 `tick` 的毫秒时间（`None` = 时钟未知，不启动动画/双击判定）。
    pub(crate) now_ms: Option<u64>,
    /// 标题栏上次单击（应用下标、x、y、毫秒）。
    last_title_click: Option<(u8, u16, u16, u64)>,
    /// 三类弹层的展开缓动；`None` = 立即完整显示。
    pub(crate) launcher_anim: Option<Anim>,
    pub(crate) control_anim: Option<Anim>,
    pub(crate) ctx_anim: Option<Anim>,
    /// 当前指针位置（也用于绘制指针与悬停态）。
    pub(crate) ptr: (u16, u16),
    /// 计算器状态。
    pub(crate) calc: Calc,
    /// 计算器错误态（除零等）。
    pub(crate) calc_err: bool,
    /// 终端状态。
    pub(crate) term: TermState,
    /// 文件管理器状态。
    pub(crate) files: FilesState,
    /// 编辑器状态。
    pub(crate) editor: EditorState,
    /// 设置页当前分栏：0 外观 / 1 桌面 / 2 系统。
    pub(crate) settings_tab: u8,
    /// 最近一次 tick 的运行秒数（`None` = 时钟未标定）。
    pub(crate) uptime_secs: Option<u32>,
}

impl Desktop {
    /// 新建桌面（`w × h` 为实际帧缓冲尺寸，设计基线 1280×800）。
    pub fn new(w: u16, h: u16) -> Self {
        let mut wins = [Win::closed(); APP_COUNT];
        // 初始窗口位置：以 1280×800 为基线，再按实际分辨率夹紧。
        let base = [
            rect(72, 92, 760, 480),   // 文件
            rect(438, 168, 560, 336), // 终端
            rect(392, 104, 620, 460), // 设置
            rect(500, 148, 268, 356), // 计算器
            rect(260, 112, 680, 480), // 编辑器
            rect(430, 214, 420, 300), // 关于
        ];
        let mut i = 0usize;
        while i < APP_COUNT {
            let r = Self::fit_window(base[i], w, h);
            wins[i] = Win {
                open: false,
                minimized: false,
                maximized: false,
                x: r.origin.x.0,
                y: r.origin.y.0,
                w: r.w.0,
                h: r.h.0,
            };
            i += 1;
        }
        Desktop {
            screen_w: w,
            screen_h: h,
            wallpaper: 0,
            accent: 0,
            icon_size: IconSize::Small,
            sort_key: SortKey::Name,
            order: DEFAULT_ORDER,
            selected_icon: -1,
            launcher_open: false,
            control_open: false,
            ctx: CtxMenu {
                open: false,
                x: 0,
                y: 0,
                target: -1,
            },
            focus: -1,
            stack: [0; APP_COUNT],
            stack_len: 0,
            wins,
            drag: -1,
            drag_dx: 0,
            drag_dy: 0,
            now_ms: None,
            last_title_click: None,
            launcher_anim: None,
            control_anim: None,
            ctx_anim: None,
            ptr: (w / 2, h / 2),
            calc: Calc::new(),
            calc_err: false,
            term: TermState::new(),
            files: FilesState::new(),
            editor: EditorState::new(),
            settings_tab: 0,
            uptime_secs: None,
        }
    }

    fn fit_window(r: Rect, w: u16, h: u16) -> Rect {
        let dock_y = h.saturating_sub(DOCK_MARGIN + DOCK_H);
        let max_h = dock_y.saturating_sub(TOPBAR_H + 4).max(120);
        let ww = r.w.0.min(w.saturating_sub(8));
        let hh = r.h.0.min(max_h);
        let max_x = w.saturating_sub(ww);
        let max_y = dock_y.saturating_sub(hh).max(TOPBAR_H);
        let x = r.origin.x.0.min(max_x);
        let y = r.origin.y.0.clamp(TOPBAR_H, max_y.max(TOPBAR_H));
        rect(x, y, ww, hh)
    }

    /// 屏幕尺寸（宽, 高）。
    pub const fn screen(&self) -> (u16, u16) {
        (self.screen_w, self.screen_h)
    }

    // ---- 几何 ----

    pub(crate) fn topbar_rect(&self) -> Rect {
        rect(0, 0, self.screen_w, TOPBAR_H)
    }

    pub(crate) fn cc_rect(&self) -> Rect {
        rect(self.screen_w.saturating_sub(140), 5, 132, 26)
    }

    pub(crate) fn dock_rect(&self) -> Rect {
        let w = DOCK_W.min(self.screen_w.saturating_sub(4));
        let x = (self.screen_w.saturating_sub(w)) / 2;
        let y = self.screen_h.saturating_sub(DOCK_MARGIN + DOCK_H);
        rect(x, y, w, DOCK_H)
    }

    pub(crate) fn dock_item_rect(&self, slot: usize) -> Rect {
        if slot >= DOCK_SLOTS {
            return rect(0, 0, 0, 0);
        }
        let d = self.dock_rect();
        if d.w.0 == DOCK_W {
            rect(
                d.origin.x.0 + 8 + slot as u16 * DOCK_SLOT_W,
                d.origin.y.0 + 4,
                64,
                48,
            )
        } else {
            let sw = d.w.0 / DOCK_SLOTS as u16;
            let x = d.origin.x.0 + slot as u16 * sw;
            rect(x + 2, d.origin.y.0 + 4, sw.saturating_sub(4), 48)
        }
    }

    pub(crate) fn icons_area(&self) -> Rect {
        let dock_y = self.dock_rect().origin.y.0;
        rect(
            8,
            TOPBAR_H + 8,
            self.screen_w.saturating_sub(16),
            dock_y.saturating_sub(TOPBAR_H + 16),
        )
    }

    pub(crate) fn icon_cols_rows(&self) -> (usize, usize) {
        let a = self.icons_area();
        let cw = self.icon_size.cell_w().max(1) as usize;
        let ch = self.icon_size.cell_h().max(1) as usize;
        let cols = ((a.w.0 as usize) / cw).max(1);
        let rows = ((a.h.0 as usize) / ch).max(1);
        (cols, rows)
    }

    fn order_pos(&self, icon: usize) -> usize {
        let mut k = 0usize;
        while k < ICON_COUNT {
            if self.order[k] as usize == icon {
                return k;
            }
            k += 1;
        }
        0
    }

    pub(crate) fn icon_cell_rect(&self, icon: usize) -> Rect {
        let (_, rows) = self.icon_cols_rows();
        let a = self.icons_area();
        let k = self.order_pos(icon);
        let col = k / rows;
        let row = k % rows;
        let x = a.origin.x.0 + (col as u16).saturating_mul(self.icon_size.cell_w());
        let y = a.origin.y.0 + (row as u16).saturating_mul(self.icon_size.cell_h());
        rect(x, y, self.icon_size.cell_w(), self.icon_size.cell_h())
    }

    pub(crate) fn icon_box_rect(&self, icon: usize) -> Rect {
        let cell = self.icon_cell_rect(icon);
        let b = self.icon_size.box_px();
        let x = cell.origin.x.0 + cell.w.0.saturating_sub(b) / 2;
        let y = cell.origin.y.0 + 6;
        rect(x, y, b, b)
    }

    pub(crate) fn icon_at(&self, x: u16, y: u16) -> Option<usize> {
        if !rect_contains(self.icons_area(), x, y) {
            return None;
        }
        let mut i = 0usize;
        while i < ICON_COUNT {
            if rect_contains(self.icon_cell_rect(i), x, y) {
                return Some(i);
            }
            i += 1;
        }
        None
    }

    pub(crate) fn max_rect(&self) -> Rect {
        let dock_y = self.dock_rect().origin.y.0;
        rect(0, TOPBAR_H, self.screen_w, dock_y.saturating_sub(TOPBAR_H))
    }

    /// 窗口投影的右下偏移（`draw_window` 在窗口矩形右下各多画 3px）。
    pub(crate) const WINDOW_SHADOW: u16 = 3;

    /// 窗口及其投影覆盖的脏矩形（窗口在 `(x, y, w, h)`，投影向右下各 3px）。
    pub(crate) fn win_dirty_rect(&self, app: App) -> Rect {
        let wr = self.win_rect(app);
        let x = wr.origin.x.0;
        let y = wr.origin.y.0;
        let w =
            wr.w.0
                .saturating_add(Self::WINDOW_SHADOW)
                .min(self.screen_w.saturating_sub(x));
        let h =
            wr.h.0
                .saturating_add(Self::WINDOW_SHADOW)
                .min(self.screen_h.saturating_sub(y));
        rect(x, y, w, h)
    }

    pub(crate) fn win_rect(&self, app: App) -> Rect {
        let w = &self.wins[app.index()];
        if w.maximized {
            self.max_rect()
        } else {
            rect(w.x, w.y, w.w, w.h)
        }
    }

    pub(crate) fn content_rect(&self, app: App) -> Rect {
        let w = self.win_rect(app);
        rect(
            w.origin.x.0.saturating_add(1),
            w.origin.y.0.saturating_add(WINDOW_TITLEBAR_H),
            w.w.0.saturating_sub(2),
            w.h.0.saturating_sub(WINDOW_TITLEBAR_H + 1),
        )
    }

    pub(crate) fn close_rect(&self, app: App) -> Rect {
        let w = self.win_rect(app);
        rect(
            w.origin.x.0 + w.w.0.saturating_sub(30),
            w.origin.y.0,
            30,
            WINDOW_TITLEBAR_H,
        )
    }

    pub(crate) fn max_btn_rect(&self, app: App) -> Rect {
        let w = self.win_rect(app);
        rect(
            w.origin.x.0 + w.w.0.saturating_sub(56),
            w.origin.y.0,
            26,
            WINDOW_TITLEBAR_H,
        )
    }

    pub(crate) fn min_btn_rect(&self, app: App) -> Rect {
        let w = self.win_rect(app);
        rect(
            w.origin.x.0 + w.w.0.saturating_sub(82),
            w.origin.y.0,
            26,
            WINDOW_TITLEBAR_H,
        )
    }

    /// 当前打开且可见的窗口里，位于 `(x, y)` 的最上层应用（按窗口栈从顶到底查找）。
    pub(crate) fn top_app_at(&self, x: u16, y: u16) -> Option<App> {
        let mut k = self.stack_len as usize;
        while k > 0 {
            k -= 1;
            let app = App::from_index(self.stack[k] as usize)?;
            let w = &self.wins[app.index()];
            if w.open && !w.minimized && rect_contains(self.win_rect(app), x, y) {
                return Some(app);
            }
        }
        None
    }

    /// 窗口堆叠顺序（底 → 顶），供绘制遍历。
    pub(crate) fn window_stack(&self) -> &[u8] {
        &self.stack[..self.stack_len as usize]
    }

    fn stack_remove(&mut self, idx: usize) {
        let mut k = 0usize;
        let mut n = self.stack_len as usize;
        while k < n {
            if self.stack[k] as usize == idx {
                let mut j = k;
                while j + 1 < n {
                    self.stack[j] = self.stack[j + 1];
                    j += 1;
                }
                n -= 1;
                break;
            }
            k += 1;
        }
        self.stack_len = n as u8;
    }

    fn stack_push(&mut self, idx: usize) {
        self.stack_remove(idx);
        let n = self.stack_len as usize;
        if n < APP_COUNT {
            self.stack[n] = idx as u8;
            self.stack_len = (n + 1) as u8;
        }
    }

    /// 窗口栈里最上面的可见窗口下标。
    fn top_visible_index(&self) -> Option<usize> {
        let mut k = self.stack_len as usize;
        while k > 0 {
            k -= 1;
            let idx = self.stack[k] as usize;
            if idx < APP_COUNT && self.wins[idx].open && !self.wins[idx].minimized {
                return Some(idx);
            }
        }
        None
    }

    /// 弹层缓动进度（千分数；时钟未知或无动画时为完整 1000）。
    pub(crate) fn overlay_progress(&self, anim: Option<Anim>) -> u16 {
        match (anim, self.now_ms) {
            (Some(a), Some(now)) => a.progress(now),
            _ => 1000,
        }
    }

    fn start_anim(&self) -> Option<Anim> {
        self.now_ms
            .map(|t| Anim::new(t, OVERLAY_ANIM_MS, Easing::EaseOut))
    }

    /// 当前真正接收键盘的聚焦应用。
    pub fn focused_app(&self) -> Option<App> {
        let app = App::from_index(self.focus as usize)?;
        let w = &self.wins[app.index()];
        if w.open && !w.minimized {
            Some(app)
        } else {
            None
        }
    }

    // ---- 面板几何 ----

    pub(crate) fn control_panel_rect(&self) -> Rect {
        let w = 320u16.min(self.screen_w);
        rect(self.screen_w.saturating_sub(w + 8), TOPBAR_H + 8, w, 256)
    }

    pub(crate) fn cc_swatch_rect(&self, i: usize) -> Rect {
        let p = self.control_panel_rect();
        rect(p.origin.x.0 + 16 + i as u16 * 96, p.origin.y.0 + 64, 88, 46)
    }

    pub(crate) fn cc_accent_rect(&self, i: usize) -> Rect {
        let p = self.control_panel_rect();
        rect(
            p.origin.x.0 + 16 + i as u16 * 96,
            p.origin.y.0 + 160,
            88,
            34,
        )
    }

    pub(crate) fn cc_settings_rect(&self) -> Rect {
        let p = self.control_panel_rect();
        rect(
            p.origin.x.0 + 16,
            p.origin.y.0 + 208,
            p.w.0.saturating_sub(32),
            34,
        )
    }

    pub(crate) fn launcher_panel_rect(&self) -> Rect {
        let w = 600u16.min(self.screen_w);
        let h = 360u16.min(self.screen_h.saturating_sub(TOPBAR_H + 16));
        rect(
            (self.screen_w.saturating_sub(w)) / 2,
            TOPBAR_H + (self.screen_h.saturating_sub(TOPBAR_H).saturating_sub(h)) / 2,
            w,
            h,
        )
    }

    pub(crate) fn launcher_tile_rect(&self, i: usize) -> Rect {
        let p = self.launcher_panel_rect();
        let col = (i % 3) as u16;
        let row = (i / 3) as u16;
        rect(
            p.origin.x.0 + 18 + col * 196,
            p.origin.y.0 + 56 + row * 140,
            184,
            128,
        )
    }

    pub(crate) fn ctx_items(&self) -> &'static [&'static str] {
        if self.ctx.target >= 0 {
            &["最小化", "最大化 / 还原", "关闭"]
        } else {
            &["打开终端", "更换壁纸", "打开设置", "关于本机"]
        }
    }

    pub(crate) fn ctx_rect(&self) -> Rect {
        let items = self.ctx_items();
        let h = items.len() as u16 * CTX_ROW_H + CTX_PAD * 2;
        let x = self.ctx.x.min(self.screen_w.saturating_sub(CTX_W));
        let y = self.ctx.y.min(self.screen_h.saturating_sub(h));
        rect(x, y, CTX_W, h)
    }

    pub(crate) fn ctx_item_rect(&self, i: usize) -> Rect {
        let r = self.ctx_rect();
        rect(
            r.origin.x.0 + 4,
            r.origin.y.0 + CTX_PAD + i as u16 * CTX_ROW_H,
            CTX_W.saturating_sub(8),
            CTX_ROW_H,
        )
    }

    // ---- 文件应用几何 ----

    fn files_main_rect(&self) -> Rect {
        let c = self.content_rect(App::Files);
        rect(
            c.origin.x.0 + FILES_SIDEBAR_W,
            c.origin.y.0,
            c.w.0.saturating_sub(FILES_SIDEBAR_W),
            c.h.0,
        )
    }

    pub(crate) fn files_sidebar_rect(&self, i: usize) -> Rect {
        let c = self.content_rect(App::Files);
        rect(
            c.origin.x.0,
            c.origin.y.0 + 10 + i as u16 * 38,
            FILES_SIDEBAR_W,
            38,
        )
    }

    pub(crate) fn files_breadcrumb_rect(&self) -> Rect {
        let m = self.files_main_rect();
        rect(
            m.origin.x.0 + 10,
            m.origin.y.0 + 8,
            m.w.0.saturating_sub(20),
            26,
        )
    }

    pub(crate) fn files_colhdr_rect(&self) -> Rect {
        let m = self.files_main_rect();
        rect(
            m.origin.x.0 + 6,
            m.origin.y.0 + 44,
            m.w.0.saturating_sub(12),
            24,
        )
    }

    pub(crate) fn files_row_rect(&self, i: usize) -> Rect {
        let m = self.files_main_rect();
        rect(
            m.origin.x.0 + 6,
            m.origin.y.0 + 78 + i as u16 * 34,
            m.w.0.saturating_sub(12),
            32,
        )
    }

    // ---- 设置应用几何 ----

    fn settings_main_rect(&self) -> Rect {
        let c = self.content_rect(App::Settings);
        rect(
            c.origin.x.0 + SETTINGS_SIDEBAR_W,
            c.origin.y.0,
            c.w.0.saturating_sub(SETTINGS_SIDEBAR_W),
            c.h.0,
        )
    }

    pub(crate) fn settings_tab_rect(&self, i: usize) -> Rect {
        let c = self.content_rect(App::Settings);
        rect(
            c.origin.x.0,
            c.origin.y.0 + 8 + i as u16 * 40,
            SETTINGS_SIDEBAR_W,
            40,
        )
    }

    pub(crate) fn settings_swatch_rect(&self, i: usize) -> Rect {
        let m = self.settings_main_rect();
        rect(
            m.origin.x.0 + 18 + i as u16 * 142,
            m.origin.y.0 + 42,
            128,
            64,
        )
    }

    pub(crate) fn settings_accent_rect(&self, i: usize) -> Rect {
        let m = self.settings_main_rect();
        rect(
            m.origin.x.0 + 18 + i as u16 * 114,
            m.origin.y.0 + 160,
            104,
            34,
        )
    }

    pub(crate) fn settings_seg_rect(&self) -> Rect {
        let m = self.settings_main_rect();
        rect(m.origin.x.0 + 18, m.origin.y.0 + 40, 228, 30)
    }

    pub(crate) fn settings_sort_rect(&self, i: usize) -> Rect {
        let m = self.settings_main_rect();
        let col = (i % 2) as u16;
        let row = (i / 2) as u16;
        rect(
            m.origin.x.0 + 18 + col * 120,
            m.origin.y.0 + 116 + row * 42,
            110,
            32,
        )
    }

    // ---- 计算器几何 ----

    pub(crate) fn calc_display_rect(&self) -> Rect {
        let c = self.content_rect(App::Calculator);
        rect(
            c.origin.x.0 + 8,
            c.origin.y.0 + 8,
            c.w.0.saturating_sub(16),
            54,
        )
    }

    pub(crate) fn calc_key_rect(&self, idx: usize) -> Rect {
        let c = self.content_rect(App::Calculator);
        let x0 = c.origin.x.0 + 8;
        let y0 = c.origin.y.0 + 8 + 54 + 10;
        let avail_w = c.w.0.saturating_sub(16);
        let kw = avail_w.saturating_sub(18) / 4;
        let avail_h = c.h.0.saturating_sub(8 + 54 + 10 + 8);
        let kh = avail_h.saturating_sub(18) / 4;
        let col = (idx % 4) as u16;
        let row = (idx / 4) as u16;
        rect(x0 + col * (kw + 6), y0 + row * (kh + 6), kw, kh)
    }

    // ---- 终端 / 编辑器几何 ----

    pub(crate) fn term_lines_area(&self) -> Rect {
        let c = self.content_rect(App::Terminal);
        rect(
            c.origin.x.0 + 8,
            c.origin.y.0 + 28,
            c.w.0.saturating_sub(16),
            c.h.0.saturating_sub(28 + 32),
        )
    }

    pub(crate) fn term_visible(&self) -> usize {
        let n = (self.term_lines_area().h.0 / 19).max(1) as usize;
        n.min(TERM_LINES)
    }

    pub(crate) fn editor_toolbar_rect(&self) -> Rect {
        let c = self.content_rect(App::Editor);
        rect(c.origin.x.0, c.origin.y.0, c.w.0, 34)
    }

    pub(crate) fn editor_area_rect(&self) -> Rect {
        let c = self.content_rect(App::Editor);
        rect(
            c.origin.x.0,
            c.origin.y.0 + 34,
            c.w.0,
            c.h.0.saturating_sub(34),
        )
    }

    pub(crate) fn editor_visible(&self) -> u16 {
        let a = self.editor_area_rect();
        ((a.h.0.saturating_sub(16)) / 19).max(1)
    }

    pub(crate) fn cursor_rect(&self, x: u16, y: u16) -> Rect {
        let w = 14u16.min(self.screen_w.saturating_sub(x.min(self.screen_w)));
        // 光标黑色描边在热区上方多画一行（y - 1），脏矩形必须把它算进去，
        // 否则移动后旧位置会残留 3×1 的深色像素。
        let top = y.saturating_sub(1);
        let h = 21u16.min(self.screen_h.saturating_sub(top));
        rect(x, top, w, h)
    }

    // ---- 输入事件 ----

    /// `r` 是否正是当前命中的悬停控件（已考虑窗口遮挡与模态弹层）。
    pub(crate) fn hover_is(&self, r: Rect) -> bool {
        self.hover_rect_at(self.ptr.0, self.ptr.1) == Some(r)
    }

    /// 指针下方的可悬停控件矩形（与点击命中顺序一致；模态弹层外返回 `None`）。
    pub(crate) fn hover_rect_at(&self, x: u16, y: u16) -> Option<Rect> {
        if self.ctx.open {
            let cr = self.ctx_rect();
            if rect_contains(cr, x, y) {
                let top = cr.origin.y.0 + CTX_PAD;
                if y >= top {
                    let idx = ((y - top) / CTX_ROW_H) as usize;
                    if idx < self.ctx_items().len() {
                        return Some(self.ctx_item_rect(idx));
                    }
                }
            }
            return None;
        }
        if self.launcher_open {
            let mut i = 0usize;
            while i < APP_COUNT {
                let r = self.launcher_tile_rect(i);
                if rect_contains(r, x, y) {
                    return Some(r);
                }
                i += 1;
            }
            return None;
        }
        if self.control_open {
            if rect_contains(self.cc_rect(), x, y) {
                return Some(self.cc_rect());
            }
            if rect_contains(self.control_panel_rect(), x, y) {
                let mut i = 0usize;
                while i < 3 {
                    let sw = self.cc_swatch_rect(i);
                    if rect_contains(sw, x, y) {
                        return Some(sw);
                    }
                    let ac = self.cc_accent_rect(i);
                    if rect_contains(ac, x, y) {
                        return Some(ac);
                    }
                    i += 1;
                }
                let sb = self.cc_settings_rect();
                if rect_contains(sb, x, y) {
                    return Some(sb);
                }
            }
            return None;
        }
        let cc = self.cc_rect();
        if rect_contains(cc, x, y) {
            return Some(cc);
        }
        if rect_contains(self.dock_rect(), x, y) {
            let mut slot = 0usize;
            while slot < DOCK_SLOTS {
                let r = self.dock_item_rect(slot);
                if rect_contains(r, x, y) {
                    return Some(r);
                }
                slot += 1;
            }
            return None;
        }
        if let Some(app) = self.top_app_at(x, y) {
            let wr = self.win_rect(app);
            if y < wr.origin.y.0.saturating_add(WINDOW_TITLEBAR_H) {
                for r in [
                    self.min_btn_rect(app),
                    self.max_btn_rect(app),
                    self.close_rect(app),
                ] {
                    if rect_contains(r, x, y) {
                        return Some(r);
                    }
                }
                return None;
            }
            if !rect_contains(self.content_rect(app), x, y) {
                return None;
            }
            match app {
                App::Files => {
                    let mut i = 0usize;
                    while i < FILE_DIRS.len() {
                        let r = self.files_sidebar_rect(i);
                        if rect_contains(r, x, y) {
                            return Some(r);
                        }
                        i += 1;
                    }
                    let mut row = 0usize;
                    while row < self.files.dir.entries().len() {
                        let r = self.files_row_rect(row);
                        if rect_contains(r, x, y) {
                            return Some(r);
                        }
                        row += 1;
                    }
                    return None;
                }
                App::Settings => {
                    let mut i = 0usize;
                    while i < 3 {
                        let r = self.settings_tab_rect(i);
                        if rect_contains(r, x, y) {
                            return Some(r);
                        }
                        i += 1;
                    }
                    if self.settings_tab == 0 {
                        let mut k = 0usize;
                        while k < 3 {
                            let sw = self.settings_swatch_rect(k);
                            if rect_contains(sw, x, y) {
                                return Some(sw);
                            }
                            let ac = self.settings_accent_rect(k);
                            if rect_contains(ac, x, y) {
                                return Some(ac);
                            }
                            k += 1;
                        }
                    } else if self.settings_tab == 1 {
                        let seg = self.settings_seg_rect();
                        if rect_contains(seg, x, y) {
                            let third = (seg.w.0 / 3).max(1);
                            let k = ((x - seg.origin.x.0) / third).min(2);
                            let sx = seg.origin.x.0 + third * k;
                            let sw = if k == 2 {
                                seg.w.0.saturating_sub(third * 2)
                            } else {
                                third
                            };
                            return Some(rect(sx, seg.origin.y.0, sw, seg.h.0));
                        }
                        let mut k = 0usize;
                        while k < 4 {
                            let r = self.settings_sort_rect(k);
                            if rect_contains(r, x, y) {
                                return Some(r);
                            }
                            k += 1;
                        }
                    }
                    return None;
                }
                App::Calculator => {
                    let mut i = 0usize;
                    while i < 16 {
                        let r = self.calc_key_rect(i);
                        if rect_contains(r, x, y) {
                            return Some(r);
                        }
                        i += 1;
                    }
                    return None;
                }
                App::Terminal | App::Editor | App::About => return None,
            }
        }
        if let Some(i) = self.icon_at(x, y) {
            return Some(self.icon_cell_rect(i));
        }
        None
    }

    fn merge_cursor_move(
        &self,
        u: &mut Update,
        old: (u16, u16),
        new: (u16, u16),
        old_hover: Option<Rect>,
        new_hover: Option<Rect>,
    ) {
        if old != new {
            let oc = self.cursor_rect(old.0, old.1);
            let nc = self.cursor_rect(new.0, new.1);
            u.merge(Update::one(rect_union(oc, nc)));
        }
        if old_hover != new_hover {
            if let Some(r) = old_hover {
                u.push(r);
            }
            if let Some(r) = new_hover {
                u.push(r);
            }
        }
    }

    /// 左键按下（`x, y` 为屏幕坐标）。
    pub fn on_click(&mut self, x: u16, y: u16) -> Update {
        let old = self.ptr;
        let old_hover = self.hover_rect_at(old.0, old.1);
        self.ptr = (x, y);
        let mut u = self.on_click_inner(x, y);
        let new_hover = self.hover_rect_at(x, y);
        self.merge_cursor_move(&mut u, old, (x, y), old_hover, new_hover);
        u
    }

    fn on_click_inner(&mut self, x: u16, y: u16) -> Update {
        // 1) 右键菜单优先：点内执行，点外只关闭并消费本次点击。
        if self.ctx.open {
            let cr = self.ctx_rect();
            if rect_contains(cr, x, y) {
                let top = cr.origin.y.0 + CTX_PAD;
                if y >= top {
                    let idx = ((y - top) / CTX_ROW_H) as usize;
                    if idx < self.ctx_items().len() {
                        let target = self.ctx.target;
                        self.ctx.open = false;
                        self.ctx_anim = None;
                        let mut u = Update::one(cr);
                        let act = self.run_ctx_action(target, idx);
                        u.merge(act);
                        return u;
                    }
                }
                return Update::one(cr);
            }
            self.ctx.open = false;
            self.ctx_anim = None;
            return Update::one(cr);
        }
        // 2) 启动器：模态遮罩。
        if self.launcher_open {
            let mut i = 0usize;
            while i < APP_COUNT {
                if rect_contains(self.launcher_tile_rect(i), x, y) {
                    self.launcher_open = false;
                    self.launcher_anim = None;
                    let mut u = Update::full(self.screen_w, self.screen_h);
                    if let Some(app) = App::from_index(i) {
                        let act = self.open_app(app);
                        u.merge(act);
                    }
                    return u;
                }
                i += 1;
            }
            self.launcher_open = false;
            self.launcher_anim = None;
            return Update::full(self.screen_w, self.screen_h);
        }
        // 3) 控制中心：面板内处理；面板外关闭后继续本次点击。
        if self.control_open {
            if rect_contains(self.cc_rect(), x, y) {
                self.control_open = false;
                self.control_anim = None;
                return Update::one(rect_union(self.topbar_rect(), self.control_panel_rect()));
            }
            let pr = self.control_panel_rect();
            if rect_contains(pr, x, y) {
                let mut i = 0usize;
                while i < 3 {
                    if rect_contains(self.cc_swatch_rect(i), x, y) {
                        if self.wallpaper != i as u8 {
                            self.wallpaper = i as u8;
                            return Update::full(self.screen_w, self.screen_h);
                        }
                        return Update::one(rect_union(self.topbar_rect(), pr));
                    }
                    if rect_contains(self.cc_accent_rect(i), x, y) {
                        if self.accent != i as u8 {
                            self.accent = i as u8;
                            return Update::full(self.screen_w, self.screen_h);
                        }
                        return Update::one(rect_union(self.topbar_rect(), pr));
                    }
                    i += 1;
                }
                if rect_contains(self.cc_settings_rect(), x, y) {
                    self.control_open = false;
                    self.control_anim = None;
                    let mut u = Update::one(rect_union(self.topbar_rect(), pr));
                    let act = self.open_app(App::Settings);
                    u.merge(act);
                    return u;
                }
                return Update::none();
            }
            self.control_open = false;
            self.control_anim = None;
            let mut u = Update::one(rect_union(self.topbar_rect(), self.control_panel_rect()));
            let more = self.click_body(x, y);
            u.merge(more);
            return u;
        }
        self.click_body(x, y)
    }

    fn click_body(&mut self, x: u16, y: u16) -> Update {
        // 顶栏：控制中心按钮。
        if rect_contains(self.cc_rect(), x, y) {
            self.control_open = true;
            self.control_anim = self.start_anim();
            return Update::one(rect_union(self.topbar_rect(), self.control_panel_rect()));
        }
        if y < TOPBAR_H {
            return Update::none();
        }
        // Dock。
        if rect_contains(self.dock_rect(), x, y) {
            let mut slot = 0usize;
            while slot < DOCK_SLOTS {
                if rect_contains(self.dock_item_rect(slot), x, y) {
                    if slot == 0 {
                        self.launcher_open = true;
                        self.launcher_anim = self.start_anim();
                        self.control_open = false;
                        self.control_anim = None;
                        self.ctx.open = false;
                        self.ctx_anim = None;
                        return Update::full(self.screen_w, self.screen_h);
                    }
                    if let Some(app) = App::from_index(slot - 1) {
                        return self.dock_click(app);
                    }
                    return Update::none();
                }
                slot += 1;
            }
            return Update::none();
        }
        // 窗口。
        if let Some(app) = self.top_app_at(x, y) {
            return self.window_click(app, x, y);
        }
        // 桌面图标。
        if let Some(i) = self.icon_at(x, y) {
            let old = self.selected_icon;
            if old == i as i8 {
                let mut u = Update::one(self.icon_cell_rect(i));
                let act = self.open_icon(i);
                u.merge(act);
                return u;
            }
            let mut u = Update::none();
            if old >= 0 && (old as usize) < ICON_COUNT {
                u.push(self.icon_cell_rect(old as usize));
            }
            self.selected_icon = i as i8;
            u.push(self.icon_cell_rect(i));
            return u;
        }
        // 桌面空白：清掉图标选择。
        if self.selected_icon >= 0 {
            let old = self.selected_icon as usize;
            self.selected_icon = -1;
            if old < ICON_COUNT {
                return Update::one(self.icon_cell_rect(old));
            }
        }
        Update::none()
    }

    /// 指针移动（`left_down` = 左键当前是否按住）；拖动标题栏时移动窗口。
    pub fn on_pointer_move(&mut self, x: u16, y: u16, left_down: bool) -> Update {
        let old = self.ptr;
        let old_hover = self.hover_rect_at(old.0, old.1);
        self.ptr = (x, y);
        let mut u = Update::none();
        if !left_down {
            self.drag = -1;
        }
        if self.drag >= 0 && left_down {
            let idx = self.drag as usize;
            if idx < APP_COUNT && !self.wins[idx].maximized {
                let dock_y = self.dock_rect().origin.y.0;
                let ww = self.wins[idx].w;
                let hh = self.wins[idx].h;
                let max_x = self.screen_w.saturating_sub(ww);
                let max_y = dock_y.saturating_sub(hh).max(TOPBAR_H);
                let nx = (x as i32 - self.drag_dx as i32).clamp(0, max_x as i32) as u16;
                let ny =
                    (y as i32 - self.drag_dy as i32).clamp(TOPBAR_H as i32, max_y as i32) as u16;
                if nx != self.wins[idx].x || ny != self.wins[idx].y {
                    let old_dirty = self.win_dirty_rect(App::ALL[idx]);
                    self.wins[idx].x = nx;
                    self.wins[idx].y = ny;
                    let new_dirty = self.win_dirty_rect(App::ALL[idx]);
                    u.push(old_dirty);
                    u.push(new_dirty);
                }
            }
        }
        let new_hover = self.hover_rect_at(x, y);
        self.merge_cursor_move(&mut u, old, (x, y), old_hover, new_hover);
        u
    }

    /// 右键：在桌面或窗口标题栏上打开上下文菜单。
    pub fn on_right_click(&mut self, x: u16, y: u16) -> Update {
        let old = self.ptr;
        let old_hover = self.hover_rect_at(old.0, old.1);
        self.ptr = (x, y);
        let mut u = self.on_right_click_inner(x, y);
        let new_hover = self.hover_rect_at(x, y);
        self.merge_cursor_move(&mut u, old, (x, y), old_hover, new_hover);
        u
    }

    fn on_right_click_inner(&mut self, x: u16, y: u16) -> Update {
        if self.launcher_open {
            self.launcher_open = false;
            self.launcher_anim = None;
            return Update::full(self.screen_w, self.screen_h);
        }
        let mut u = Update::none();
        if self.ctx.open {
            u.push(self.ctx_rect());
        }
        self.ctx.open = false;
        self.ctx_anim = None;
        if self.control_open {
            self.control_open = false;
            self.control_anim = None;
            u.push(self.control_panel_rect());
            u.push(self.topbar_rect());
        }
        if y < TOPBAR_H || rect_contains(self.dock_rect(), x, y) {
            return u;
        }
        if let Some(app) = self.top_app_at(x, y) {
            let wr = self.win_rect(app);
            if y < wr.origin.y.0.saturating_add(WINDOW_TITLEBAR_H) {
                self.ctx = CtxMenu {
                    open: true,
                    x,
                    y,
                    target: app.index() as i8,
                };
            }
        } else {
            self.ctx = CtxMenu {
                open: true,
                x,
                y,
                target: -1,
            };
        }
        if self.ctx.open {
            self.ctx_anim = self.start_anim();
            u.push(self.ctx_rect());
        }
        u
    }

    /// 滚轮：焦点指向的终端回看 / 编辑器滚动（每格 3 行，正 = 向上）。
    pub fn on_wheel(&mut self, delta: i32) -> Update {
        if delta == 0 {
            return Update::none();
        }
        let (x, y) = self.ptr;
        let Some(app) = self.top_app_at(x, y) else {
            return Update::none();
        };
        if !rect_contains(self.content_rect(app), x, y) {
            return Update::none();
        }
        let steps = delta.saturating_mul(3);
        match app {
            App::Terminal => {
                let vis = self.term_visible();
                if self.term.scroll_by(steps, vis) {
                    return Update::one(self.content_rect(app));
                }
            }
            App::Editor => {
                let vis = self.editor_visible();
                if self.editor.scroll_by(steps, vis) {
                    return Update::one(self.content_rect(app));
                }
            }
            _ => {}
        }
        Update::none()
    }

    /// 键盘输入：可打印 ASCII、退格（0x08 / 0x7F）、回车（0x0D / 0x0A）、Esc（0x1B）。
    pub fn on_key(&mut self, key: u8) -> Update {
        if key == 0x1B {
            if self.ctx.open {
                let r = self.ctx_rect();
                self.ctx.open = false;
                self.ctx_anim = None;
                return Update::one(r);
            }
            if self.launcher_open {
                self.launcher_open = false;
                self.launcher_anim = None;
                return Update::full(self.screen_w, self.screen_h);
            }
            if self.control_open {
                self.control_open = false;
                self.control_anim = None;
                return Update::one(rect_union(self.topbar_rect(), self.control_panel_rect()));
            }
            return Update::none();
        }
        if self.ctx.open || self.launcher_open || self.control_open {
            return Update::none();
        }
        let Some(app) = self.focused_app() else {
            return Update::none();
        };
        match app {
            App::Terminal => {
                let up = self.uptime_secs;
                if self.term.key(key, up) {
                    Update::one(self.content_rect(app))
                } else {
                    Update::none()
                }
            }
            App::Editor => {
                let changed = if key == 0x08 || key == 0x7F {
                    self.editor.backspace()
                } else {
                    self.editor.key(key)
                };
                if changed {
                    let vis = self.editor_visible();
                    self.editor.ensure_cursor_visible(vis);
                    Update::one(self.content_rect(app))
                } else {
                    Update::none()
                }
            }
            App::Calculator => {
                if let Some(msg) = calc_key_msg(key) {
                    if self.calc_apply(msg) {
                        return Update::one(self.content_rect(app));
                    }
                }
                Update::none()
            }
            _ => Update::none(),
        }
    }

    /// 推进一段弹层缓动并在仍需重绘时返回脏矩形；时钟未知或回拨时直接落到终态。
    fn advance_overlay(anim: &mut Option<Anim>, now_ms: Option<u64>, r: Rect, u: &mut Update) {
        let Some(a) = *anim else {
            return;
        };
        match now_ms {
            Some(t) if a.is_running(t) => u.push(r),
            _ => {
                *anim = None;
                u.push(r);
            }
        }
    }

    /// 每拍调用：更新顶栏秒数、存储毫秒时钟并推进弹层缓动；只在有变化或动画仍在跑时返回脏区。
    pub fn tick(&mut self, uptime_micros: Option<u64>) -> Update {
        let mut u = Update::none();
        let next = uptime_micros.map(|us| (us / 1_000_000).min(u32::MAX as u64) as u32);
        if next != self.uptime_secs {
            self.uptime_secs = next;
            u.push(self.topbar_rect());
        }
        let now_ms = uptime_micros.map(|us| us / 1000);
        if now_ms.is_none() {
            // 时钟未知/丢失：任何进行中的动画都直接落到终态，避免界面卡在半开状态。
            if self.launcher_anim.is_some() {
                self.launcher_anim = None;
                u.push(self.launcher_panel_rect());
            }
            if self.control_anim.is_some() {
                self.control_anim = None;
                u.push(self.control_panel_rect());
            }
            if self.ctx_anim.is_some() {
                self.ctx_anim = None;
                if self.ctx.open {
                    u.push(self.ctx_rect());
                }
            }
        } else {
            let mut anim = self.launcher_anim;
            Self::advance_overlay(&mut anim, now_ms, self.launcher_panel_rect(), &mut u);
            self.launcher_anim = anim;
            let mut anim = self.control_anim;
            Self::advance_overlay(&mut anim, now_ms, self.control_panel_rect(), &mut u);
            self.control_anim = anim;
            let mut anim = self.ctx_anim;
            Self::advance_overlay(&mut anim, now_ms, self.ctx_rect(), &mut u);
            self.ctx_anim = anim;
        }
        self.now_ms = now_ms;
        u
    }

    /// 对 `clip` 范围内的画面做一次完整重画（`target` 须是整屏尺寸）。
    pub fn render<T: PixelTarget>(&self, target: &mut T, clip: Rect) {
        paint::render(self, target, clip);
    }

    // ---- 内部动作 ----

    fn open_app(&mut self, app: App) -> Update {
        let mut u = Update::none();
        let old_focus = self.focus;
        if old_focus >= 0 && old_focus != app.index() as i8 {
            let w = &self.wins[old_focus as usize];
            if w.open && !w.minimized {
                u.push(self.win_dirty_rect(App::ALL[old_focus as usize]));
            }
        }
        let idx = app.index();
        if !self.wins[idx].open {
            self.wins[idx].open = true;
            self.wins[idx].minimized = false;
            self.wins[idx].maximized = false;
        }
        self.wins[idx].minimized = false;
        self.focus = idx as i8;
        self.stack_push(idx);
        self.drag = -1;
        u.push(self.win_dirty_rect(app));
        u.push(self.topbar_rect());
        u.push(self.dock_rect());
        u
    }

    fn focus_app(&mut self, app: App) -> Update {
        if self.focus == app.index() as i8 {
            self.stack_push(app.index());
            return Update::none();
        }
        let mut u = Update::none();
        if self.focus >= 0 {
            let old = self.focus as usize;
            if old < APP_COUNT && self.wins[old].open && !self.wins[old].minimized {
                u.push(self.win_dirty_rect(App::ALL[old]));
            }
        }
        self.focus = app.index() as i8;
        self.stack_push(app.index());
        u.push(self.win_dirty_rect(app));
        u.push(self.topbar_rect());
        u.push(self.dock_rect());
        u
    }

    fn dock_click(&mut self, app: App) -> Update {
        let idx = app.index();
        if self.wins[idx].open && !self.wins[idx].minimized && self.focus == idx as i8 {
            // 再次点击聚焦中的应用 ⇒ 最小化
            return self.minimize_app(app);
        }
        if self.wins[idx].open && self.wins[idx].minimized {
            self.wins[idx].minimized = false;
            return self.focus_app(app);
        }
        if !self.wins[idx].open {
            return self.open_app(app);
        }
        self.focus_app(app)
    }

    fn minimize_app(&mut self, app: App) -> Update {
        let idx = app.index();
        if !self.wins[idx].open || self.wins[idx].minimized {
            return Update::none();
        }
        let old_rect = self.win_dirty_rect(app);
        self.wins[idx].minimized = true;
        self.stack_remove(idx);
        let mut u = Update::none();
        u.push(old_rect);
        if self.focus == idx as i8 {
            self.focus = self.top_visible_index().map_or(-1, |i| i as i8);
            if self.focus >= 0 {
                if let Some(next) = App::from_index(self.focus as usize) {
                    u.push(self.win_dirty_rect(next));
                }
            }
        }
        if self.last_title_click.map(|c| c.0 as usize) == Some(idx) {
            self.last_title_click = None;
        }
        u.push(self.topbar_rect());
        u.push(self.dock_rect());
        u
    }

    fn close_app(&mut self, app: App) -> Update {
        let idx = app.index();
        if !self.wins[idx].open {
            return Update::none();
        }
        let old_rect = self.win_dirty_rect(app);
        self.wins[idx].open = false;
        self.wins[idx].minimized = false;
        self.wins[idx].maximized = false;
        self.stack_remove(idx);
        let mut u = Update::none();
        u.push(old_rect);
        if self.focus == idx as i8 {
            self.focus = self.top_visible_index().map_or(-1, |i| i as i8);
            if self.focus >= 0 {
                if let Some(next) = App::from_index(self.focus as usize) {
                    u.push(self.win_dirty_rect(next));
                }
            }
        }
        if self.drag == idx as i8 {
            self.drag = -1;
        }
        if self.last_title_click.map(|c| c.0 as usize) == Some(idx) {
            self.last_title_click = None;
        }
        u.push(self.topbar_rect());
        u.push(self.dock_rect());
        u
    }

    fn toggle_maximize(&mut self, app: App) -> Update {
        let idx = app.index();
        if !self.wins[idx].open {
            return Update::none();
        }
        let old_rect = self.win_dirty_rect(app);
        self.wins[idx].maximized = !self.wins[idx].maximized;
        let new_rect = self.win_dirty_rect(app);
        let mut u = Update::none();
        u.push(old_rect);
        u.push(new_rect);
        u.push(self.topbar_rect());
        u.push(self.dock_rect());
        u
    }

    fn window_click(&mut self, app: App, x: u16, y: u16) -> Update {
        let wr = self.win_rect(app);
        let in_titlebar = y < wr.origin.y.0.saturating_add(WINDOW_TITLEBAR_H);
        if in_titlebar {
            if rect_contains(self.close_rect(app), x, y) {
                self.last_title_click = None;
                return self.close_app(app);
            }
            if rect_contains(self.max_btn_rect(app), x, y) {
                self.last_title_click = None;
                let mut u = self.focus_app(app);
                let act = self.toggle_maximize(app);
                u.merge(act);
                return u;
            }
            if rect_contains(self.min_btn_rect(app), x, y) {
                self.last_title_click = None;
                return self.minimize_app(app);
            }
            // 标题栏双击最大化（egui / 主流窗口管理器的多击判定：同窗口、限时、限位移）。
            if let Some(now) = self.now_ms {
                if let Some((prev_app, px, py, pt)) = self.last_title_click {
                    if prev_app == app.index() as u8
                        && now >= pt
                        && now - pt <= DOUBLE_CLICK_MS
                        && x.abs_diff(px) <= DOUBLE_CLICK_SLOP
                        && y.abs_diff(py) <= DOUBLE_CLICK_SLOP
                    {
                        self.last_title_click = None;
                        self.drag = -1;
                        let mut u = self.focus_app(app);
                        let act = self.toggle_maximize(app);
                        u.merge(act);
                        return u;
                    }
                }
                self.last_title_click = Some((app.index() as u8, x, y, now));
            } else {
                self.last_title_click = None;
            }
        }
        let mut u = self.focus_app(app);
        if in_titlebar {
            if !self.wins[app.index()].maximized {
                self.drag = app.index() as i8;
                self.drag_dx = x as i16 - wr.origin.x.0 as i16;
                self.drag_dy = y as i16 - wr.origin.y.0 as i16;
            }
            return u;
        }
        // 应用内容区点击。
        let act = self.app_click(app, x, y);
        u.merge(act);
        u
    }

    fn app_click(&mut self, app: App, x: u16, y: u16) -> Update {
        match app {
            App::Files => {
                let c = self.content_rect(app);
                let mut i = 0usize;
                while i < FILE_DIRS.len() {
                    if rect_contains(self.files_sidebar_rect(i), x, y) {
                        self.files.open(FILE_DIRS[i]);
                        return Update::one(c);
                    }
                    i += 1;
                }
                let entries = self.files.dir.entries();
                let mut row = 0usize;
                while row < entries.len() {
                    if rect_contains(self.files_row_rect(row), x, y) {
                        if self.files.click_row(row) {
                            return Update::one(c);
                        }
                        return Update::none();
                    }
                    row += 1;
                }
                Update::none()
            }
            App::Settings => self.settings_click(x, y),
            App::Calculator => {
                let mut i = 0usize;
                while i < 16 {
                    if rect_contains(self.calc_key_rect(i), x, y) {
                        if let Some(msg) = calc_key_msg_index(i) {
                            if self.calc_apply(msg) {
                                return Update::one(self.content_rect(app));
                            }
                        }
                        return Update::none();
                    }
                    i += 1;
                }
                Update::none()
            }
            App::Terminal | App::Editor | App::About => Update::none(),
        }
    }

    fn settings_click(&mut self, x: u16, y: u16) -> Update {
        let c = self.content_rect(App::Settings);
        let mut i = 0usize;
        while i < 3 {
            if rect_contains(self.settings_tab_rect(i), x, y) {
                self.settings_tab = i as u8;
                return Update::one(c);
            }
            i += 1;
        }
        match self.settings_tab {
            0 => {
                let mut i = 0usize;
                while i < 3 {
                    if rect_contains(self.settings_swatch_rect(i), x, y) {
                        if self.wallpaper != i as u8 {
                            self.wallpaper = i as u8;
                            return Update::full(self.screen_w, self.screen_h);
                        }
                        return Update::one(c);
                    }
                    if rect_contains(self.settings_accent_rect(i), x, y) {
                        if self.accent != i as u8 {
                            self.accent = i as u8;
                            return Update::full(self.screen_w, self.screen_h);
                        }
                        return Update::one(c);
                    }
                    i += 1;
                }
                Update::none()
            }
            1 => {
                let seg = self.settings_seg_rect();
                if rect_contains(seg, x, y) {
                    let third = seg.w.0 / 3;
                    let k = ((x - seg.origin.x.0) / third.max(1)).min(2) as u8;
                    let next = IconSize::from_index(k);
                    if next != self.icon_size {
                        self.icon_size = next;
                        return Update::full(self.screen_w, self.screen_h);
                    }
                    return Update::one(c);
                }
                let mut i = 0usize;
                while i < 4 {
                    if rect_contains(self.settings_sort_rect(i), x, y) {
                        let key = SortKey::from_index(i as u8);
                        let next = sort_order(key, self.order);
                        let changed = key != self.sort_key || next != self.order;
                        self.sort_key = key;
                        self.order = next;
                        if changed {
                            return Update::full(self.screen_w, self.screen_h);
                        }
                        return Update::one(c);
                    }
                    i += 1;
                }
                Update::none()
            }
            _ => Update::none(),
        }
    }

    fn open_icon(&mut self, i: usize) -> Update {
        match i {
            0 => {
                self.files.open(FileDir::Root);
                self.open_app(App::Files)
            }
            1 => {
                self.files.open(FileDir::Docs);
                self.open_app(App::Files)
            }
            2 => self.open_app(App::Terminal),
            3 => {
                self.files.open(FileDir::Trash);
                self.open_app(App::Files)
            }
            4 => {
                self.files.open(FileDir::Project);
                self.open_app(App::Files)
            }
            5 => self.open_app(App::Editor),
            _ => Update::none(),
        }
    }

    fn run_ctx_action(&mut self, target: i8, idx: usize) -> Update {
        if target >= 0 {
            let Some(app) = App::from_index(target as usize) else {
                return Update::none();
            };
            return match idx {
                0 => self.minimize_app(app),
                1 => self.toggle_maximize(app),
                2 => self.close_app(app),
                _ => Update::none(),
            };
        }
        match idx {
            0 => self.open_app(App::Terminal),
            1 => {
                self.wallpaper = (self.wallpaper + 1) % 3;
                Update::full(self.screen_w, self.screen_h)
            }
            2 => self.open_app(App::Settings),
            3 => self.open_app(App::About),
            _ => Update::none(),
        }
    }

    fn calc_apply(&mut self, msg: CalcMsg) -> bool {
        if self.calc_err {
            match msg {
                CalcMsg::Digit(d) => {
                    self.calc = Calc::new();
                    let _ = aui_calc::handle(&mut self.calc, CalcMsg::Digit(d));
                    self.calc_err = false;
                    return true;
                }
                CalcMsg::Clear => {
                    self.calc = Calc::new();
                    self.calc_err = false;
                    return true;
                }
                _ => return false,
            }
        }
        let ok = aui_calc::handle(&mut self.calc, msg);
        if !ok {
            self.calc_err = true;
            return true;
        }
        true
    }
}

/// 计算器按键（键盘）→ 协议消息。
pub(crate) fn calc_key_msg(key: u8) -> Option<CalcMsg> {
    match key {
        b'0'..=b'9' => Some(CalcMsg::Digit(key - b'0')),
        b'+' => Some(CalcMsg::Op(Op::Add)),
        b'-' => Some(CalcMsg::Op(Op::Sub)),
        b'*' => Some(CalcMsg::Op(Op::Mul)),
        b'/' => Some(CalcMsg::Op(Op::Div)),
        b'c' | b'C' => Some(CalcMsg::Clear),
        b'=' | 0x0D | 0x0A => Some(CalcMsg::Equals),
        _ => None,
    }
}

/// 计算器按键（界面 4×4 键盘下标）→ 协议消息。
pub(crate) fn calc_key_msg_index(i: usize) -> Option<CalcMsg> {
    match i {
        0 => Some(CalcMsg::Digit(7)),
        1 => Some(CalcMsg::Digit(8)),
        2 => Some(CalcMsg::Digit(9)),
        3 => Some(CalcMsg::Op(Op::Div)),
        4 => Some(CalcMsg::Digit(4)),
        5 => Some(CalcMsg::Digit(5)),
        6 => Some(CalcMsg::Digit(6)),
        7 => Some(CalcMsg::Op(Op::Mul)),
        8 => Some(CalcMsg::Digit(1)),
        9 => Some(CalcMsg::Digit(2)),
        10 => Some(CalcMsg::Digit(3)),
        11 => Some(CalcMsg::Op(Op::Sub)),
        12 => Some(CalcMsg::Clear),
        13 => Some(CalcMsg::Digit(0)),
        14 => Some(CalcMsg::Equals),
        15 => Some(CalcMsg::Op(Op::Add)),
        _ => None,
    }
}

/// 把运行秒数写成顶栏文本「运行 HH:MM:SS」；未标定时写「运行 --:--:--」。
/// 返回写入 `out` 的 UTF-8 字节数。
pub fn fmt_uptime(secs: Option<u32>, out: &mut [u8; 32]) -> usize {
    let prefix = "运行 ".as_bytes();
    let mut n = 0usize;
    for &b in prefix {
        if n >= out.len() {
            return n;
        }
        out[n] = b;
        n += 1;
    }
    match secs {
        Some(s) => n + write_hms(s, &mut out[n..]),
        None => {
            for &b in b"--:--:--" {
                if n >= out.len() {
                    break;
                }
                out[n] = b;
                n += 1;
            }
            n
        }
    }
}
