#![cfg_attr(not(test), no_std)]

//! AuroraUI 自研桌面（`no_std`，零堆依赖）。
//!
//! 视觉与几何逐项对齐 `crates/host-ui/ui` 当前 Slint 原型：
//! - 6 套壁纸（默认 `极光` 使用 `assets/wallpaper-1280x800.rgb`，即 host-ui `assets/wallpaper.png`）；
//! - 4 套强调色（靛蓝 / 蓝 / 琥珀 / 紫）；
//! - 底部 36px 任务栏 + 悬浮 578×70 玻璃 Dock（9 个按钮 + 2 条分隔线）；
//! - 右上 262px 三张玻璃 Widgets（日期天气 / 系统 / 今日日程）；
//! - 78×92 桌面图标网格（6 个图标，42px 玻璃图标块，强调色线性图标）；
//! - 12px 圆角窗口、38px 标题栏、左上红黄绿三点、居中标题；
//! - 600×460 玻璃启动器、300×240 控制中心、188×301 / 150×134 玻璃右键菜单。
//!
//! 状态机、命中测试与脏矩形合并都在本模块；像素绘制在 `paint.rs`，应用状态模型在 `apps.rs`。

use aui_calc::{Calc, CalcMsg, Op};
use aui_core::{Anim, Easing, PixelTarget, Point, Px, Rect};

mod apps;
mod paint;
#[cfg(test)]
mod tests;

pub use apps::{
    cmp_icons, sort_order, write_hms, EditorState, FileDir, FileEntry, FilesState, IconMeta,
    IconSize, MonitorState, OpenTarget, SortKey, TermState, DEFAULT_ORDER, ED_BUF, FILE_DIRS,
    FK_AUDIO, FK_BIN, FK_CODE, FK_DIR, FK_DOC, FK_IMAGE, FK_TEXT, FS_MENU_NORMAL_H,
    FS_MENU_NORMAL_LABELS, FS_MENU_TRASH_H, FS_MENU_TRASH_LABELS, FS_MENU_W, FS_MORE_H,
    FS_MORE_LABELS, FS_MORE_W, FS_SORT_DATE, FS_SORT_NAME, FS_SORT_SIZE, ICONS, ICON_COUNT,
    MON_HIST, MON_SORT_CPU, MON_SORT_MEM, MON_SORT_NAME, MON_SORT_PID, PATH_CAP, PROC_MAX,
    AccessState, AccountState, AppsState, DisplayState, NetworkState, OverviewState,
    PowerState, SettingsGroup, SettingsPage, SoundState, StorageState, SystemState,
    TimeState, InputState, SETTINGS_NAV, permille_to_percent,
    PROC_RUNNING, PROC_SLEEPING, TERM_INPUT_MAX, TERM_LINES, TERM_LINE_BYTES, TODO_INIT,
};

// ---------------------------------------------------------------------------
// 颜色与主题 token（对齐 host-ui/ui/theme/theme.slint 深色默认值）
// ---------------------------------------------------------------------------

/// 把 24 位 `0xRRGGBB` 提升为不透明绘制色（本桌面的绘制色约定：`0xAARRGGBB`）。
pub const fn rgb(c: u32) -> u32 {
    0xFF00_0000 | (c & 0x00FF_FFFF)
}

/// 构造带 alpha 的绘制色：`argb(0x33, 0xFFFFFF)` = `0x33FFFFFF`。
pub const fn argb(a: u8, c: u32) -> u32 {
    ((a as u32) << 24) | (c & 0x00FF_FFFF)
}

/// 24 位 token 线性混合（`pct` 为 `b` 的占比 0..100）。
pub const fn mix(a: u32, b: u32, pct: u16) -> u32 {
    let p = if pct > 100 { 100 } else { pct } as u32;
    let ar = (a >> 16) & 0xFF;
    let ag = (a >> 8) & 0xFF;
    let ab = a & 0xFF;
    let br = (b >> 16) & 0xFF;
    let bg = (b >> 8) & 0xFF;
    let bb = b & 0xFF;
    let r = (ar * (100 - p) + br * p + 50) / 100;
    let g = (ag * (100 - p) + bg * p + 50) / 100;
    let bl = (ab * (100 - p) + bb * p + 50) / 100;
    (r << 16) | (g << 8) | bl
}

// Fluent 2 / Windows 11 深色主题 token（中性灰表面 + 轻量强调色）。
pub(crate) const T_BG0: u32 = 0x0C_0C_0C;
pub(crate) const T_BG1: u32 = 0x18_18_18;
pub(crate) const T_BG2: u32 = 0x20_20_20;
pub(crate) const T_BG3: u32 = 0x2C_2C_2C;
pub(crate) const T_LINE: u32 = 0x3A_3A_3A;
pub(crate) const T_LINE_FOCUS: u32 = 0x4C_C2_FF;
pub(crate) const T_CARD: u32 = 0x2B_2B_2B;
pub(crate) const T_DIVIDER: u32 = 0x33_33_33;
pub(crate) const T_BTN: u32 = 0x2D_2D_2D;
pub(crate) const T_BTN_HOVER: u32 = 0x38_38_38;
pub(crate) const T_TX: u32 = 0xFF_FF_FF;
pub(crate) const T_TX2: u32 = 0xC5_C5_C5;
pub(crate) const T_TX3: u32 = 0x8A_8A_8A;
pub(crate) const T_WARN: u32 = 0xFF_99_A4;
pub(crate) const T_GLASS_INK: u32 = 0xFF_FF_FF;
pub(crate) const T_TERM_BG: u32 = 0x0C_0C_0C;
pub(crate) const T_EDITOR_BG: u32 = 0x1E_1E_1E;
pub(crate) const T_EDITOR_INK: u32 = 0xD4_D4_D4;

/// 强调色 24 位值（Windows 11 深色默认蓝及同系 Fluent 强调色）。
pub const ACCENTS: [u32; 4] = [0x4C_C2_FF, 0x60_CD_FF, 0xFF_B9_00, 0xB4_8E_FF];
/// 强调色名称（设置 → 外观）。
pub const ACCENT_NAMES: [&str; 4] = ["默认蓝", "天蓝", "琥珀", "紫"];
/// 强调色按下/悬停深色。
pub const ACCENT_DARKS: [u32; 4] = [0x3A_A8_E0, 0x4F_B6_E8, 0xE0_9E_00, 0x95_70_E0];

/// 当前强调色 24 位值。
pub const fn accent_rgb(accent: u8) -> u32 {
    ACCENTS[(accent as usize) % 4]
}

/// 当前强调色不透明绘制色。
pub const fn accent_rgba(accent: u8) -> u32 {
    rgb(accent_rgb(accent))
}

/// 当前强调色 16% 透明底（`Theme.hi-soft = #RRGGBB29`）。
pub const fn accent_soft(accent: u8) -> u32 {
    ((0x29u32) << 24) | accent_rgb(accent)
}

/// 强调底上的文字色（深色主题的亮强调色用近黑文字，对齐 WinUI 深色强调按钮）。
pub const fn on_accent(_accent: u8) -> u32 {
    rgb(0x0A_0A_0A)
}

/// 6 套壁纸名称（与 host-ui `page-display.slint` 一致）。
pub const WALLPAPER_NAMES: [&str; 6] = ["极光", "黄昏", "深海", "森林", "夜空", "沙丘"];
/// 壁纸套数。
pub const WALLPAPER_COUNT: usize = 6;

// ---------------------------------------------------------------------------
// 布局常量（与 host-ui 当前源码逐项一致）
// ---------------------------------------------------------------------------

/// 底部任务栏高度（host-ui `Theme.bar-h`，Dock 模式 36px）。
pub const BAR_H: u16 = 36;
/// 兼容旧名：历史“顶栏”高度已改为底部任务栏高度。
pub const TOPBAR_H: u16 = BAR_H;
/// 悬浮 Dock 高。
pub const DOCK_H: u16 = 70;
/// Dock 与任务栏之间的间距（Dock y = height - BAR_H - DOCK_H - 10）。
pub const DOCK_MARGIN: u16 = 10;
/// Dock 单个按钮边长。
pub const DOCK_BTN_W: u16 = 52;
/// Dock 左右内边距。
pub const DOCK_PAD_X: u16 = 18;
/// Dock 子项间距。
pub const DOCK_SPACING: u16 = 6;
/// Dock 分隔线宽。
pub const DOCK_SEP_W: u16 = 7;
/// Dock 按钮槽位数：启动台 + 8 个应用槽（文件/终端/监视器/浏览器/编辑/图片/设置/回收站）。
pub const DOCK_SLOTS: usize = 9;
/// Dock 面板宽：18*2 + 9*52 + 2*7 + 10*6 = 578。
pub const DOCK_W: u16 = DOCK_PAD_X * 2
    + DOCK_BTN_W * DOCK_SLOTS as u16
    + DOCK_SEP_W * 2
    + DOCK_SPACING * (DOCK_SLOTS as u16 + 1);
/// 回收站 Dock 槽位下标。
pub const DOCK_TRASH_SLOT: usize = 8;
/// 窗口标题栏高度（Windows 11 标准标题栏 32px）。
pub const WINDOW_TITLEBAR_H: u16 = 32;
/// 窗口圆角（Windows 11 顶层窗口 8px）。
pub const WINDOW_RADIUS: u16 = 8;
/// Windows 11 caption 按钮宽（最小化 / 最大化 / 关闭）。
pub const CAPTION_W: u16 = 46;
/// Windows 11 caption 按钮高（与标题栏同高）。
pub const CAPTION_H: u16 = 32;
/// 文件资源管理器自定义顶部栏高度（保留面包屑/搜索框布局）。
pub(crate) const FILES_TOPBAR_H: u16 = 38;
/// 聚焦窗口软阴影外扩半径（对齐 host-ui blur 60 的可见扩散）。
pub(crate) const WIN_SHADOW_SPREAD_FOCUS: u16 = 48;
/// 非聚焦窗口软阴影外扩半径。
pub(crate) const WIN_SHADOW_SPREAD_REST: u16 = 32;
/// 窗口阴影向下偏移（host-ui y=22）。
pub(crate) const WIN_SHADOW_OFFSET_Y: u16 = 22;
/// 玻璃面板（Dock/启动器/控制中心/Widgets）软阴影外扩。
pub(crate) const PANEL_SHADOW_SPREAD: u16 = 32;
/// 玻璃面板阴影向下偏移。
pub(crate) const PANEL_SHADOW_OFFSET_Y: u16 = 18;
/// 右键菜单软阴影外扩（host-ui blur 24）。
pub(crate) const MENU_SHADOW_SPREAD: u16 = 20;
/// 右键菜单阴影向下偏移。
pub(crate) const MENU_SHADOW_OFFSET_Y: u16 = 10;
/// 右键菜单阴影峰值 alpha（Theme.shadow #0000008C）。
pub(crate) const MENU_SHADOW_ALPHA: u8 = 0x8C;
/// 桌面图标网格单元（host-ui `78×92`）。
pub const ICON_CELL_W: u16 = 78;
/// 桌面图标网格单元高。
pub const ICON_CELL_H: u16 = 92;
/// 右上 Widgets 宽。
pub const WIDGET_W: u16 = 262;
/// 右上 Widgets 距右边缘。
pub const WIDGET_RIGHT: u16 = 18;
/// 右上 Widgets 距顶边。
pub const WIDGET_TOP: u16 = 16;
/// 启动器宽。
pub const LAUNCHER_W: u16 = 600;
/// 启动器高。
pub const LAUNCHER_H: u16 = 460;
/// 启动器距任务栏的底部距离（Dock 模式 92）。
pub const LAUNCHER_DOCK_GAP: u16 = 92;
/// 启动器磁贴数（host-ui 18 个应用入口）。
pub const LAUNCHER_TILES: usize = 18;
/// 启动器网格列数。
pub const LAUNCHER_COLS: usize = 6;
/// 控制中心宽。
pub const CONTROL_W: u16 = 300;
/// 控制中心高。
pub const CONTROL_H: u16 = 240;
/// 桌面右键菜单宽。
pub const CTX_W: u16 = 188;
/// 桌面右键菜单高。
pub const CTX_H: u16 = 301;
/// 右键菜单行高。
pub const CTX_ROW_H: u16 = 28;
/// 右键菜单上下内边距。
pub const CTX_PAD: u16 = 6;
/// 右键菜单分隔条高度。
pub const CTX_SEP_H: u16 = 9;
/// 图标右键菜单宽。
pub const ICON_CTX_W: u16 = 150;
/// 图标右键菜单高。
pub const ICON_CTX_H: u16 = 134;
/// 文件管理器侧栏宽。
pub const FILES_SIDEBAR_W: u16 = 240;
/// 设置页侧栏宽。
pub const SETTINGS_SIDEBAR_W: u16 = 268;
/// 应用总数。
pub const APP_COUNT: usize = 9;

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
// 脏矩形集合（ADR-797：去重 / 覆盖取代 / 省面积才合并 / 满 4 条最小增量）
// ---------------------------------------------------------------------------

/// 一次交互产生的脏矩形集合（最多 4 条）。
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

    /// 加入一个矩形；为空矩形时忽略；按去重 / 取代 / 省面积合并策略，始终不超过 4 条。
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
        loop {
            let mut found: Option<(usize, usize, Rect)> = None;
            'pair: for a in 0..n {
                let mut b = a + 1;
                while b < n {
                    let merged = rect_union(self.rects[a], self.rects[b]);
                    let sum = rect_area(self.rects[a]) + rect_area(self.rects[b]);
                    // 合并后不增加面积即合并（相邻拼接：面积相等但少一条）。
                    if rect_area(merged) <= sum {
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

/// 把任意 [`PixelTarget`] 包一层矩形裁剪：`fill_span` / `blend_span` 只把落在裁剪框内的线段转发给内层。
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

    fn read_pixel(&self, x: u16, y: u16) -> Option<u32> {
        let cy0 = self.clip.origin.y.0;
        let cy1 = cy0.saturating_add(self.clip.h.0);
        let cx0 = self.clip.origin.x.0;
        let cx1 = cx0.saturating_add(self.clip.w.0);
        if x < cx0 || x >= cx1 || y < cy0 || y >= cy1 {
            return None;
        }
        self.inner.read_pixel(x, y)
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

    fn blend_span(&mut self, y: u16, x0: u16, x1: u16, argb: u32) {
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
            self.inner.blend_span(y, a, b, argb);
        }
    }
}

// ---------------------------------------------------------------------------
// 应用与窗口
// ---------------------------------------------------------------------------

/// 桌面内置应用。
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
    /// 文本编辑。
    Editor = 4,
    /// 关于本机。
    About = 5,
    /// 任务监视器。
    Monitor = 6,
    /// 浏览器。
    Browser = 7,
    /// 图片。
    Photos = 8,
}

impl App {
    /// 全部应用。
    pub const ALL: [App; APP_COUNT] = [
        App::Files,
        App::Terminal,
        App::Settings,
        App::Calculator,
        App::Editor,
        App::About,
        App::Monitor,
        App::Browser,
        App::Photos,
    ];

    /// 0..9 下标。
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
            6 => Some(App::Monitor),
            7 => Some(App::Browser),
            8 => Some(App::Photos),
            _ => None,
        }
    }

    /// 标题栏名称（与 host-ui 窗口标题一致）。
    pub const fn title(self) -> &'static str {
        match self {
            App::Files => "文件",
            App::Terminal => "终端",
            App::Settings => "设置",
            App::Calculator => "计算器",
            App::Editor => "文本编辑",
            App::About => "关于本机",
            App::Monitor => "任务监视器",
            App::Browser => "浏览器",
            App::Photos => "图片",
        }
    }
}

/// Dock 按钮对应的应用（`None` = 启动台或回收站特殊槽）。
pub const DOCK_APPS: [Option<App>; DOCK_SLOTS] = [
    None,
    Some(App::Files),
    Some(App::Terminal),
    Some(App::Monitor),
    Some(App::Browser),
    Some(App::Editor),
    Some(App::Photos),
    Some(App::Settings),
    None,
];

/// 单个应用窗口的状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Win {
    /// 是否已打开。
    pub open: bool,
    /// 是否最小化。
    pub minimized: bool,
    /// 是否最大化。
    pub maximized: bool,
    /// 普通状态左上角 x。
    pub x: u16,
    /// 普通状态左上角 y。
    pub y: u16,
    /// 普通状态宽。
    pub w: u16,
    /// 普通状态高。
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

/// 右键菜单目标。
pub const CTX_TARGET_DESKTOP: i8 = -1;
/// 右键对象是桌面图标。
pub const CTX_TARGET_ICON: i8 = -2;

/// 右键菜单状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CtxMenu {
    /// 是否打开。
    pub open: bool,
    /// 已翻转/夹紧后的左上角 x。
    pub x: u16,
    /// 已翻转/夹紧后的左上角 y。
    pub y: u16,
    /// `-1` 桌面菜单；`-2` 图标菜单；`>= 0` 对应应用标题栏菜单。
    pub target: i8,
    /// 图标菜单里的图标下标；无则 0。
    pub icon: u8,
}

/// 计算器 16 键（4×4）的键面文字。
pub const CALC_KEYS: [&str; 16] = [
    "7", "8", "9", "÷", "4", "5", "6", "×", "1", "2", "3", "−", "C", "0", "=", "+",
];

/// 启动器 18 个入口名称（与 host-ui `launcher.slint` 同序）。
pub const LAUNCHER_APPS: [&str; LAUNCHER_TILES] = [
    "文件",
    "终端",
    "任务监视器",
    "设置",
    "浏览器",
    "文本编辑",
    "图片",
    "计算器",
    "日历",
    "音乐",
    "相机",
    "邮件",
    "地图",
    "软件中心",
    "安全中心",
    "磁盘工具",
    "辅助功能",
    "关于本机",
];

/// 启动器入口 → 应用（尚未内置的入口返回 `None`）。
pub const fn launcher_app(i: usize) -> Option<App> {
    match i {
        0 => Some(App::Files),
        1 => Some(App::Terminal),
        2 => Some(App::Monitor),
        3 => Some(App::Settings),
        4 => Some(App::Browser),
        5 => Some(App::Editor),
        6 => Some(App::Photos),
        7 => Some(App::Calculator),
        16 => Some(App::Settings),
        17 => Some(App::About),
        _ => None,
    }
}

/// 弹层展开缓动时长（毫秒）。
pub const OVERLAY_ANIM_MS: u64 = 140;
/// 标题栏双击最大化最大间隔（毫秒）。
pub const DOUBLE_CLICK_MS: u64 = 400;
/// 标题栏双击允许位移（像素）。
pub const DOUBLE_CLICK_SLOP: u16 = 6;

// ---------------------------------------------------------------------------
// Desktop
// ---------------------------------------------------------------------------

/// AuroraUI 桌面状态机。
pub struct Desktop {
    screen_w: u16,
    screen_h: u16,
    /// 当前壁纸 0..5（极光 / 黄昏 / 深海 / 森林 / 夜空 / 沙丘）。
    pub(crate) wallpaper: u8,
    /// 当前强调色 0..3（靛蓝 / 蓝 / 琥珀 / 紫）。
    pub(crate) accent: u8,
    /// 桌面图标大小档位。
    pub(crate) icon_size: IconSize,
    /// 桌面图标排序方式。
    pub(crate) sort_key: SortKey,
    /// 桌面图标排列顺序。
    pub(crate) order: [u8; ICON_COUNT],
    /// 选中桌面图标（-1 = 无）。
    pub(crate) selected_icon: i8,
    /// 启动器是否展开。
    pub(crate) launcher_open: bool,
    /// 控制中心是否展开。
    pub(crate) control_open: bool,
    /// 控制中心四个开关：Wi-Fi / 蓝牙 / 飞行模式 / 勿扰。
    pub(crate) control_flags: [bool; 4],
    /// 亮度 0..100。
    pub(crate) brightness: u8,
    /// 音量 0..100。
    pub(crate) volume: u8,
    /// 右键菜单。
    pub(crate) ctx: CtxMenu,
    /// 当前聚焦应用下标（-1 = 无）。
    pub(crate) focus: i8,
    /// 窗口堆叠顺序（底 → 顶）。
    stack: [u8; APP_COUNT],
    stack_len: u8,
    /// 九个应用窗口。
    pub(crate) wins: [Win; APP_COUNT],
    /// 正在拖动的窗口（-1 = 未拖动）。
    pub(crate) drag: i8,
    /// 拖动时鼠标相对窗口左上角的偏移。
    pub(crate) drag_dx: i16,
    pub(crate) drag_dy: i16,
    /// 最近一次 `tick` 的毫秒时间。
    pub(crate) now_ms: Option<u64>,
    /// 标题栏上次单击（应用下标、x、y、毫秒）。
    last_title_click: Option<(u8, u16, u16, u64)>,
    /// 三类弹层展开缓动。
    pub(crate) launcher_anim: Option<Anim>,
    pub(crate) control_anim: Option<Anim>,
    pub(crate) ctx_anim: Option<Anim>,
    /// 当前指针位置。
    pub(crate) ptr: (u16, u16),
    /// 计算器状态。
    pub(crate) calc: Calc,
    /// 计算器错误态。
    pub(crate) calc_err: bool,
    /// 终端状态。
    pub(crate) term: TermState,
    /// 文件管理器状态。
    pub(crate) files: FilesState,
    /// 任务监视器 / 资源管理器状态。
    pub(crate) monitor: MonitorState,
    /// 是否正在拖动文件视图缩放滑块。
    pub(crate) files_zoom_drag: bool,
    /// 编辑器状态。
    pub(crate) editor: EditorState,
    /// 设置页当前分栏：0 外观 / 1 桌面 / 2 系统。
    ///
    /// **迁移后改为** `SETTINGS_NAV`（12 项）的下标，默认 0 = 总览，
    /// 与 host-ui `settings-nav.slint` 的 `page: "overview"` 默认值对齐。
    /// 原"桌面"分栏（图标大小/排序方式）已退场——那两个状态
    /// （`icon_size`/`sort_key`）本来就能通过桌面右键菜单改，设置里是冗余入口，
    /// 且 host-ui 里这两项本来就在桌面右键菜单,不在设置里。
    pub(crate) settings_tab: u8,
    /// "总览"页状态（迁移自 `page-overview.slint`）。
    pub(crate) settings_overview: OverviewState,
    /// 图片应用选中的图片。
    pub(crate) photo_sel: u8,
    /// 最近一次 tick 的运行秒数。
    pub(crate) uptime_secs: Option<u32>,
}

impl Desktop {
    /// 新建桌面（默认 1280×800 基线，窗口按工作区夹紧）。
    pub fn new(w: u16, h: u16) -> Self {
        let mut wins = [Win::closed(); APP_COUNT];
        let base = [
            rect(150, 70, 1000, 560), // Files（host-ui 默认打开）
            rect(400, 210, 520, 290), // Terminal（host-ui 默认打开）
            rect(140, 44, 1018, 790), // Settings（夹到工作区）
            rect(420, 70, 300, 430),  // Calculator
            rect(200, 70, 640, 420),  // Editor
            rect(430, 214, 420, 300), // About
            rect(260, 60, 600, 400),  // Monitor
            rect(170, 48, 720, 470),  // Browser
            rect(230, 56, 640, 440),  // Photos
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
        // host-ui 默认状态：文件与终端已打开，文件聚焦且位于最上层。
        wins[App::Files.index()].open = true;
        wins[App::Terminal.index()].open = true;
        let mut stack = [0u8; APP_COUNT];
        stack[0] = App::Terminal.index() as u8;
        stack[1] = App::Files.index() as u8;
        let mut files = FilesState::new();
        files.open(FileDir::Documents);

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
            control_flags: [true, true, false, false],
            brightness: 70,
            volume: 45,
            ctx: CtxMenu {
                open: false,
                x: 0,
                y: 0,
                target: CTX_TARGET_DESKTOP,
                icon: 0,
            },
            focus: App::Files.index() as i8,
            stack,
            stack_len: 2,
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
            files,
            monitor: MonitorState::new(),
            files_zoom_drag: false,
            editor: EditorState::new(),
            settings_tab: 0,
            settings_overview: OverviewState::new(),
            photo_sel: 0,
            uptime_secs: None,
        }
    }

    fn fit_window(r: Rect, w: u16, h: u16) -> Rect {
        let work_h = h.saturating_sub(BAR_H);
        let ww = r.w.0.min(w.saturating_sub(8)).max(120);
        let hh = r.h.0.min(work_h.saturating_sub(8)).max(100);
        let max_x = w.saturating_sub(ww);
        let max_y = work_h.saturating_sub(hh);
        let x = r.origin.x.0.min(max_x);
        let y = r.origin.y.0.min(max_y);
        rect(x, y, ww, hh)
    }

    /// 屏幕尺寸（宽, 高）。
    pub const fn screen(&self) -> (u16, u16) {
        (self.screen_w, self.screen_h)
    }

    // ---- 外壳几何 ----

    pub(crate) fn taskbar_rect(&self) -> Rect {
        rect(0, self.screen_h.saturating_sub(BAR_H), self.screen_w, BAR_H)
    }

    pub(crate) fn dock_rect(&self) -> Rect {
        let w = DOCK_W.min(self.screen_w.saturating_sub(4));
        let x = (self.screen_w.saturating_sub(w)) / 2;
        let y = self.screen_h.saturating_sub(BAR_H + DOCK_H + DOCK_MARGIN);
        rect(x, y, w, DOCK_H)
    }

    /// 第 `slot` 个 Dock 按钮在 Dock 内的 x 偏移（含两条 7px 分隔线）。
    fn dock_slot_offset(slot: usize) -> u16 {
        // 子项顺序：按钮0 分隔(7) 按钮1..6 分隔(7) 按钮7 按钮8。
        let mut x = DOCK_PAD_X;
        let mut i = 0usize;
        while i < slot {
            x += DOCK_BTN_W + DOCK_SPACING;
            if i == 0 || i == 6 {
                x += DOCK_SEP_W + DOCK_SPACING;
            }
            i += 1;
        }
        x
    }

    pub(crate) fn dock_item_rect(&self, slot: usize) -> Rect {
        if slot >= DOCK_SLOTS {
            return rect(0, 0, 0, 0);
        }
        let d = self.dock_rect();
        let scale = if d.w.0 == DOCK_W {
            1u16
        } else {
            // 极窄屏：线性缩到可用宽度，仍保持按钮可点。
            DOCK_W / d.w.0.max(1)
        };
        let btn_w = DOCK_BTN_W / scale.max(1);
        let off = Self::dock_slot_offset(slot) / scale.max(1);
        let y = d.origin.y.0 + (DOCK_H.saturating_sub(btn_w)) / 2;
        rect(
            d.origin.x.0 + off.min(d.w.0.saturating_sub(btn_w)),
            y,
            btn_w,
            btn_w,
        )
    }

    pub(crate) fn dock_sep_x(&self, which: usize) -> u16 {
        let d = self.dock_rect();
        let x = if which == 0 {
            DOCK_PAD_X + DOCK_BTN_W + DOCK_SPACING
        } else {
            Self::dock_slot_offset(7) - DOCK_SPACING - DOCK_SEP_W
        };
        d.origin.x.0 + x
    }

    pub(crate) fn icons_area(&self) -> Rect {
        rect(0, 0, self.screen_w, self.screen_h.saturating_sub(BAR_H))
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
        let x = a
            .origin
            .x
            .0
            .saturating_add((col as u16).saturating_mul(self.icon_size.cell_w()));
        let y = a
            .origin
            .y
            .0
            .saturating_add((row as u16).saturating_mul(self.icon_size.cell_h()));
        rect(x, y, self.icon_size.cell_w(), self.icon_size.cell_h())
    }

    /// 图标块：host-ui `DesktopIcon` 42px 方框、x 居中、y=7（随缩放因子放大）。
    pub(crate) fn icon_box_rect(&self, icon: usize) -> Rect {
        let cell = self.icon_cell_rect(icon);
        let b = self.icon_size.box_px();
        let x = cell.origin.x.0 + cell.w.0.saturating_sub(b) / 2;
        let y = cell.origin.y.0 + self.icon_size.box_offset_y();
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

    /// 最大化区域 = 工作区（任务栏上沿以上）。
    pub(crate) fn max_rect(&self) -> Rect {
        rect(0, 0, self.screen_w, self.screen_h.saturating_sub(BAR_H))
    }

    pub(crate) fn win_dirty_rect(&self, app: App) -> Rect {
        let wr = self.win_rect(app);
        // 窗口软阴影（window_shadow）：聚焦时 x±48、顶部 22-48、底部 22+48。
        // 脏区必须覆盖完整投影，否则关闭/最小化/焦点切换会留下投影鬼影。
        let x = wr.origin.x.0.saturating_sub(WIN_SHADOW_SPREAD_FOCUS);
        let y = wr
            .origin
            .y
            .0
            .saturating_sub(WIN_SHADOW_SPREAD_FOCUS.saturating_sub(WIN_SHADOW_OFFSET_Y));
        let right = wr
            .origin
            .x
            .0
            .saturating_add(wr.w.0)
            .saturating_add(WIN_SHADOW_SPREAD_FOCUS)
            .min(self.screen_w);
        let bottom = wr
            .origin
            .y
            .0
            .saturating_add(wr.h.0)
            .saturating_add(WIN_SHADOW_SPREAD_FOCUS.saturating_add(WIN_SHADOW_OFFSET_Y))
            .min(self.screen_h);
        rect(x, y, right.saturating_sub(x), bottom.saturating_sub(y))
    }

    /// 玻璃面板投影外扩后的脏矩形（面板软阴影：x±32、顶部约 14、底部约 50）。
    pub(crate) fn panel_dirty_rect(&self, r: Rect) -> Rect {
        let x = r.origin.x.0.saturating_sub(PANEL_SHADOW_SPREAD + 4);
        let y = r
            .origin
            .y
            .0
            .saturating_sub(PANEL_SHADOW_SPREAD.saturating_sub(PANEL_SHADOW_OFFSET_Y) + 6);
        let right = r
            .origin
            .x
            .0
            .saturating_add(r.w.0)
            .saturating_add(PANEL_SHADOW_SPREAD + 4)
            .min(self.screen_w);
        let bottom = r
            .origin
            .y
            .0
            .saturating_add(r.h.0)
            .saturating_add(PANEL_SHADOW_SPREAD.saturating_add(PANEL_SHADOW_OFFSET_Y) + 6)
            .min(self.screen_h);
        rect(x, y, right.saturating_sub(x), bottom.saturating_sub(y))
    }

    pub(crate) fn ctx_dirty_rect(&self) -> Rect {
        self.panel_dirty_rect(self.ctx_rect())
    }

    pub(crate) fn control_dirty_rect(&self) -> Rect {
        self.panel_dirty_rect(self.control_panel_rect())
    }

    pub(crate) fn launcher_dirty_rect(&self) -> Rect {
        self.panel_dirty_rect(self.launcher_panel_rect())
    }

    /// Dock 悬停预览/气泡（位于按钮上方 132+10 或 24+8）连同投影的脏矩形。
    pub(crate) fn dock_hover_dirty(&self, r: Rect) -> Rect {
        let dock = self.dock_rect();
        if rect_intersect(r, dock).is_none() {
            return r;
        }
        let x = r.origin.x.0.saturating_sub(130);
        let right = r
            .origin
            .x
            .0
            .saturating_add(r.w.0)
            .saturating_add(130)
            .min(self.screen_w);
        let top = r.origin.y.0.saturating_sub(190);
        let bottom = dock
            .origin
            .y
            .0
            .saturating_add(dock.h.0)
            .saturating_add(28)
            .min(self.screen_h);
        rect(x, top, right.saturating_sub(x), bottom.saturating_sub(top))
    }

    pub(crate) fn win_rect(&self, app: App) -> Rect {
        let w = &self.wins[app.index()];
        if w.maximized {
            self.max_rect()
        } else {
            rect(w.x, w.y, w.w, w.h)
        }
    }

    /// 窗口正文区（标题栏以下、边框以内）。文件应用是自定义标题栏，返回整窗内区。
    pub(crate) fn content_rect(&self, app: App) -> Rect {
        let w = self.win_rect(app);
        if app == App::Files {
            return rect(
                w.origin.x.0.saturating_add(1),
                w.origin.y.0.saturating_add(1),
                w.w.0.saturating_sub(2),
                w.h.0.saturating_sub(2),
            );
        }
        rect(
            w.origin.x.0.saturating_add(1),
            w.origin.y.0.saturating_add(WINDOW_TITLEBAR_H),
            w.w.0.saturating_sub(2),
            w.h.0.saturating_sub(WINDOW_TITLEBAR_H + 1),
        )
    }

    // ---- Windows 11 caption 按钮（右上：最小化 / 最大化 / 关闭） ----

    /// `slot`：0=最小化，1=最大化/还原，2=关闭（最右）。
    pub(crate) fn caption_btn_rect(&self, app: App, slot: u8) -> Rect {
        let w = self.win_rect(app);
        let right = w.origin.x.0.saturating_add(w.w.0);
        let idx = 2u16.saturating_sub(slot as u16);
        let x = right.saturating_sub(CAPTION_W * (idx + 1));
        rect(x, w.origin.y.0, CAPTION_W, CAPTION_H)
    }

    pub(crate) fn close_rect(&self, app: App) -> Rect {
        self.caption_btn_rect(app, 2)
    }

    pub(crate) fn min_btn_rect(&self, app: App) -> Rect {
        self.caption_btn_rect(app, 0)
    }

    pub(crate) fn max_btn_rect(&self, app: App) -> Rect {
        self.caption_btn_rect(app, 1)
    }

    /// 指针是否悬停在指定 caption 按钮上，且该窗口在该点最顶层。
    pub(crate) fn caption_hover(&self, app: App, slot: u8) -> bool {
        let (x, y) = self.ptr;
        rect_contains(self.caption_btn_rect(app, slot), x, y) && self.top_app_at(x, y) == Some(app)
    }

    // ---- 右上 Widgets ----

    pub(crate) fn widgets_rect(&self, i: usize) -> Rect {
        let x = self.screen_w.saturating_sub(WIDGET_W + WIDGET_RIGHT);
        let y = match i {
            0 => WIDGET_TOP,
            1 => WIDGET_TOP + 128 + 10,
            _ => WIDGET_TOP + 128 + 10 + 168 + 10,
        };
        let h = match i {
            0 => 128,
            1 => 168,
            _ => 98,
        };
        rect(x, y, WIDGET_W, h)
    }

    // ---- 启动器 / 控制中心 / 右键菜单 ----

    pub(crate) fn launcher_panel_rect(&self) -> Rect {
        let w = LAUNCHER_W.min(self.screen_w.saturating_sub(8));
        let h = LAUNCHER_H.min(self.screen_h.saturating_sub(BAR_H + 16));
        let x = (self.screen_w.saturating_sub(w)) / 2;
        let y = self
            .screen_h
            .saturating_sub(BAR_H + LAUNCHER_DOCK_GAP + h)
            .max(8);
        rect(x, y, w, h)
    }

    pub(crate) fn launcher_search_rect(&self) -> Rect {
        let p = self.launcher_panel_rect();
        rect(
            p.origin.x.0 + 16,
            p.origin.y.0 + 16,
            p.w.0.saturating_sub(32),
            34,
        )
    }

    pub(crate) fn launcher_tile_rect(&self, i: usize) -> Rect {
        if i >= LAUNCHER_TILES {
            return rect(0, 0, 0, 0);
        }
        let p = self.launcher_panel_rect();
        let content_w = p.w.0.saturating_sub(32);
        let tile_w = content_w / LAUNCHER_COLS as u16;
        let col = (i % LAUNCHER_COLS) as u16;
        let row = (i / LAUNCHER_COLS) as u16;
        let x = p.origin.x.0 + 16 + col * tile_w;
        let y = p.origin.y.0 + 16 + 34 + 10 + 17 + 10 + row * 68;
        let w = if col as usize + 1 == LAUNCHER_COLS {
            content_w.saturating_sub(col * tile_w)
        } else {
            tile_w
        };
        rect(x, y, w, 68)
    }

    pub(crate) fn launcher_power_rect(&self) -> Rect {
        let p = self.launcher_panel_rect();
        rect(
            p.origin.x.0 + p.w.0.saturating_sub(16 + 32),
            p.origin.y.0 + p.h.0.saturating_sub(16 + 32),
            32,
            32,
        )
    }

    pub(crate) fn control_panel_rect(&self) -> Rect {
        let w = CONTROL_W.min(self.screen_w);
        let h = CONTROL_H.min(self.screen_h.saturating_sub(BAR_H + 6).max(120));
        rect(
            self.screen_w.saturating_sub(w + 10),
            self.screen_h.saturating_sub(BAR_H + h + 6),
            w,
            h,
        )
    }

    pub(crate) fn control_tile_rect(&self, i: usize) -> Rect {
        let p = self.control_panel_rect();
        let gap = 8u16;
        let tw = p.w.0.saturating_sub(24 + gap) / 2;
        let col = (i % 2) as u16;
        let row = (i / 2) as u16;
        rect(
            p.origin.x.0 + 12 + col * (tw + gap),
            p.origin.y.0 + 12 + row * (58 + 10),
            tw,
            58,
        )
    }

    /// 控制中心滑块轨道：`i=0` 亮度、`i=1` 音量。
    pub(crate) fn control_slider_rect(&self, i: usize) -> Rect {
        let p = self.control_panel_rect();
        rect(
            p.origin.x.0 + 12 + 22 + 10,
            p.origin.y.0 + 12 + 58 + 10 + 58 + 10 + i as u16 * (22 + 10),
            p.w.0.saturating_sub(12 + 22 + 10 + 12),
            22,
        )
    }

    pub(crate) fn taskbar_time_rect(&self) -> Rect {
        rect(
            self.screen_w.saturating_sub(10 + 84),
            self.screen_h.saturating_sub(BAR_H),
            84,
            BAR_H,
        )
    }

    pub(crate) fn taskbar_bell_rect(&self) -> Rect {
        let time = self.taskbar_time_rect();
        rect(
            time.origin.x.0.saturating_sub(4 + 32),
            time.origin.y.0 + 2,
            32,
            32,
        )
    }

    /// 任务栏右侧“控制中心”（滑块图标）按钮。
    pub(crate) fn cc_rect(&self) -> Rect {
        let bell = self.taskbar_bell_rect();
        rect(
            bell.origin.x.0.saturating_sub(4 + 32),
            bell.origin.y.0,
            32,
            32,
        )
    }

    pub(crate) fn taskbar_sep_x(&self) -> u16 {
        self.cc_rect().origin.x.0.saturating_sub(4 + 1)
    }

    pub(crate) fn taskbar_pct_rect(&self) -> Rect {
        let by = self.screen_h.saturating_sub(BAR_H);
        rect(self.taskbar_sep_x().saturating_sub(4 + 30), by, 30, BAR_H)
    }

    pub(crate) fn taskbar_battery_rect(&self) -> Rect {
        let pct = self.taskbar_pct_rect();
        rect(
            pct.origin.x.0.saturating_sub(4 + 32),
            pct.origin.y.0 + 2,
            32,
            32,
        )
    }

    pub(crate) fn taskbar_volume_rect(&self) -> Rect {
        let bat = self.taskbar_battery_rect();
        rect(
            bat.origin.x.0.saturating_sub(4 + 32),
            bat.origin.y.0,
            32,
            32,
        )
    }

    pub(crate) fn taskbar_wifi_rect(&self) -> Rect {
        let vol = self.taskbar_volume_rect();
        rect(
            vol.origin.x.0.saturating_sub(4 + 32),
            vol.origin.y.0,
            32,
            32,
        )
    }

    pub(crate) fn taskbar_ime_rect(&self) -> Rect {
        let wifi = self.taskbar_wifi_rect();
        rect(
            wifi.origin.x.0.saturating_sub(4 + 28),
            wifi.origin.y.0 + 2,
            28,
            28,
        )
    }

    pub(crate) fn taskbar_user_rect(&self) -> Rect {
        rect(
            10 + 32 + 4,
            self.screen_h.saturating_sub(BAR_H) + 3,
            136,
            30,
        )
    }

    pub(crate) fn taskbar_desktop_rect(&self) -> Rect {
        rect(10, self.screen_h.saturating_sub(BAR_H) + 2, 32, 32)
    }

    pub(crate) fn ctx_menu_size(&self) -> (u16, u16) {
        match self.ctx.target {
            t if t >= 0 => (150, 84),
            CTX_TARGET_ICON => (ICON_CTX_W, ICON_CTX_H),
            _ => (CTX_W, CTX_H),
        }
    }

    pub(crate) fn ctx_rect(&self) -> Rect {
        if !self.ctx.open {
            return rect(0, 0, 0, 0);
        }
        let (w, h) = self.ctx_menu_size();
        rect(self.ctx.x, self.ctx.y, w, h)
    }

    /// 桌面右键菜单 9 个可点项（行与行之间由 9px 分隔条隔开）。
    pub(crate) fn ctx_items(&self) -> &'static [&'static str] {
        if self.ctx.target >= 0 {
            &["最小化", "最大化 / 还原", "关闭"]
        } else if self.ctx.target == CTX_TARGET_ICON {
            &["打开", "重命名", "复制", "删除"]
        } else {
            &[
                "查看",
                "排序方式",
                "新建文件夹",
                "新建文本文档",
                "在此处打开终端",
                "整理图标",
                "显示设置",
                "个性化",
                "刷新",
            ]
        }
    }

    fn ctx_item_offset(&self, i: usize) -> u16 {
        if self.ctx.target >= 0 {
            return 16 + i as u16 * 28;
        }
        if self.ctx.target == CTX_TARGET_ICON {
            // 打开 / 重命名 / 复制 /（分隔 9px）/ 删除
            return match i {
                0 => 6,
                1 => 32,
                2 => 58,
                3 => 90,
                _ => 6,
            };
        }
        // 桌面菜单行偏移（相对菜单顶，含 6px 内边距与 9px 分隔条）。
        const OFF: [u16; 9] = [6, 34, 71, 99, 136, 164, 201, 229, 266];
        OFF.get(i).copied().unwrap_or(6)
    }

    pub(crate) fn ctx_item_rect(&self, i: usize) -> Rect {
        let r = self.ctx_rect();
        let top = self.ctx_item_offset(i);
        let x = r.origin.x.0 + 4;
        let y = r.origin.y.0 + top;
        let w = r.w.0.saturating_sub(8);
        rect(x, y, w, CTX_ROW_H)
    }

    fn ctx_item_at(&self, x: u16, y: u16) -> Option<usize> {
        let mut i = 0usize;
        let n = self.ctx_items().len();
        while i < n {
            if rect_contains(self.ctx_item_rect(i), x, y) {
                return Some(i);
            }
            i += 1;
        }
        None
    }

    // ---- 文件应用几何 ----

    fn files_win(&self) -> Rect {
        self.win_rect(App::Files)
    }

    fn files_right_x(&self) -> u16 {
        let w = self.files_win();
        w.origin.x.0.saturating_add(FILES_SIDEBAR_W)
    }

    /// 文件侧栏 8 行（桌面/文档/下载/图片/音乐 + 系统盘/U 盘 + 网络）。
    pub(crate) fn files_sidebar_rect(&self, i: usize) -> Rect {
        let w = self.files_win();
        let (y, x) = match i {
            0..=4 => (w.origin.y.0 + 46 + i as u16 * 35, w.origin.x.0 + 16),
            5 | 6 => (w.origin.y.0 + 271 + (i - 5) as u16 * 35, w.origin.x.0 + 16),
            _ => (w.origin.y.0 + 391, w.origin.x.0 + 16),
        };
        rect(x, y, FILES_SIDEBAR_W - 32, 34)
    }

    /// 侧栏第 `i` 行映射到的目录（0 桌面 / 1 文档 / 2 下载 / 3 图片 / 4 音乐 / 5 系统盘 / 6 U 盘 / 7 网络）。
    pub const fn files_sidebar_dir(i: usize) -> Option<FileDir> {
        match i {
            0 => Some(FileDir::Desktop),
            1 => Some(FileDir::Documents),
            2 => Some(FileDir::Downloads),
            3 => Some(FileDir::Pictures),
            4 => Some(FileDir::Music),
            5 => Some(FileDir::Root),
            6 => Some(FileDir::Usb),
            _ => None,
        }
    }

    pub(crate) fn files_sidebar_selected(&self, i: usize) -> bool {
        Self::files_sidebar_dir(i).is_some_and(|d| d == self.files.dir)
    }

    pub(crate) fn files_search_rect(&self) -> Rect {
        let w = self.files_win();
        let topbar_x = self.files_right_x();
        let topbar_w = w
            .origin
            .x
            .0
            .saturating_add(w.w.0)
            .saturating_sub(12)
            .saturating_sub(topbar_x);
        rect(
            topbar_x + topbar_w.saturating_sub(220) / 2,
            w.origin.y.0 + 6,
            220.min(topbar_w),
            26,
        )
    }

    /// 文件窗口右上内容卡片（Win11 资源管理器 38px 顶部栏以下的内容区）。
    pub(crate) fn files_card_rect(&self) -> Rect {
        let w = self.files_win();
        let x = self.files_right_x();
        let right = w.origin.x.0.saturating_add(w.w.0).saturating_sub(12);
        rect(
            x,
            w.origin.y.0 + FILES_TOPBAR_H,
            right.saturating_sub(x),
            w.h.0.saturating_sub(FILES_TOPBAR_H + 12),
        )
    }

    pub(crate) fn files_tool_rect(&self, i: usize) -> Rect {
        let c = self.files_card_rect();
        let x = c.origin.x.0 + 12 + i as u16 * (36 + 8);
        rect(x, c.origin.y.0 + 12, 36, 32)
    }

    pub(crate) fn files_action_rect(&self, i: usize) -> Rect {
        let c = self.files_card_rect();
        let x = c.origin.x.0 + 12 + 3 * 44 + 1 + 8 + i as u16 * (84 + 8);
        rect(x, c.origin.y.0 + 11, 84, 34)
    }

    pub(crate) fn files_path_rect(&self) -> Rect {
        let c = self.files_card_rect();
        let x = c.origin.x.0 + 12 + 3 * 44 + 1 + 8 + 3 * 92 + 8;
        rect(
            x,
            c.origin.y.0 + 11,
            c.origin
                .x
                .0
                .saturating_add(c.w.0)
                .saturating_sub(8)
                .saturating_sub(x),
            34,
        )
    }

    pub(crate) fn files_rename_bar_rect(&self) -> Rect {
        let c = self.files_card_rect();
        rect(
            c.origin.x.0 + 8,
            c.origin.y.0 + 56,
            c.w.0.saturating_sub(16),
            34,
        )
    }

    pub(crate) fn files_rename_confirm_rect(&self) -> Rect {
        let rb = self.files_rename_bar_rect();
        rect(
            rb.origin.x.0 + rb.w.0.saturating_sub(66),
            rb.origin.y.0 + 7,
            28,
            20,
        )
    }

    pub(crate) fn files_rename_cancel_rect(&self) -> Rect {
        let rb = self.files_rename_bar_rect();
        rect(
            rb.origin.x.0 + rb.w.0.saturating_sub(34),
            rb.origin.y.0 + 7,
            28,
            20,
        )
    }

    pub(crate) fn files_footer_rect(&self) -> Rect {
        let c = self.files_card_rect();
        rect(
            c.origin.x.0 + 8,
            c.origin.y.0 + c.h.0.saturating_sub(26),
            c.w.0.saturating_sub(16),
            22,
        )
    }

    fn files_list_top(&self) -> u16 {
        let c = self.files_card_rect();
        c.origin.y.0 + 56 + if self.files.renaming { 34 } else { 0 }
    }

    pub(crate) fn files_colhdr_rect(&self) -> Rect {
        let c = self.files_card_rect();
        rect(
            c.origin.x.0 + 8,
            self.files_list_top() + 6,
            c.w.0.saturating_sub(16),
            40,
        )
    }

    pub(crate) fn files_row_height(&self) -> u16 {
        self.files.row_height()
    }

    /// 当前列表区最多能完整显示多少行。
    pub(crate) fn files_max_rows(&self) -> usize {
        let c = self.files_card_rect();
        let list_top = self.files_colhdr_rect().origin.y.0 + 44;
        let bottom = c.origin.y.0 + c.h.0.saturating_sub(28);
        let avail = bottom.saturating_sub(list_top);
        (avail / self.files_row_height().max(1)) as usize
    }

    /// 屏幕第 `i` 行的矩形（左上角对齐列头下方，行高随缩放变化）。
    pub(crate) fn files_row_rect(&self, i: usize) -> Rect {
        let c = self.files_card_rect();
        let hdr = self.files_colhdr_rect();
        rect(
            c.origin.x.0 + 8,
            hdr.origin.y.0 + hdr.h.0 + 4 + i as u16 * self.files_row_height(),
            c.w.0.saturating_sub(16),
            self.files_row_height(),
        )
    }

    pub(crate) fn files_search_clear_rect(&self) -> Rect {
        let sr = self.files_search_rect();
        rect(
            sr.origin.x.0 + sr.w.0.saturating_sub(22),
            sr.origin.y.0 + 3,
            18,
            20,
        )
    }

    /// 侧栏底部缩放滑块命中区。
    pub(crate) fn files_zoom_rect(&self) -> Rect {
        let w = self.files_win();
        let sb = rect(
            w.origin.x.0 + 12,
            w.origin.y.0 + w.h.0.saturating_sub(62),
            FILES_SIDEBAR_W - 24,
            50,
        );
        rect(
            sb.origin.x.0 + sb.w.0.saturating_sub(100),
            sb.origin.y.0 + 8,
            90,
            24,
        )
    }

    /// 缩放滑块轨道（76px 有效宽度，左右各 7px 圆点半径）。
    pub(crate) fn files_zoom_track(&self) -> (u16, u16) {
        let z = self.files_zoom_rect();
        (z.origin.x.0 + 7, 76)
    }

    pub(crate) fn files_more_rect(&self) -> Rect {
        let a = self.files_action_rect(2);
        let w = self.files_win();
        let mw = 210u16;
        let mh = 140u16;
        let mut x = a.origin.x.0;
        let max_x = w.origin.x.0 + w.w.0 - 6;
        if x + mw > max_x {
            x = max_x.saturating_sub(mw);
        }
        rect(x, a.origin.y.0 + a.h.0 + 6, mw, mh)
    }

    pub(crate) fn files_more_item_rect(&self, i: usize) -> Rect {
        let m = self.files_more_rect();
        rect(
            m.origin.x.0 + 6,
            m.origin.y.0 + 6 + i as u16 * 32,
            m.w.0 - 12,
            32,
        )
    }

    pub(crate) fn files_menu_rect(&self) -> Rect {
        let h = if self.files.is_trash() {
            133u16
        } else {
            319u16
        };
        rect(self.files.menu_x, self.files.menu_y, 188, h)
    }

    pub(crate) fn files_menu_item_count(&self) -> usize {
        if self.files.is_trash() {
            4
        } else {
            10
        }
    }

    pub(crate) fn files_menu_item_rect(&self, i: usize) -> Rect {
        let m = self.files_menu_rect();
        let offs: &[u16] = if self.files.is_trash() {
            &[6, 34, 71, 99]
        } else {
            &[6, 34, 62, 99, 127, 164, 192, 220, 248, 285]
        };
        let y = m.origin.y.0 + offs.get(i).copied().unwrap_or(6);
        rect(m.origin.x.0 + 6, y, m.w.0 - 12, 28)
    }

    pub(crate) fn files_col_header_rect(&self, which: usize) -> Rect {
        let h = self.files_colhdr_rect();
        let right = h.origin.x.0 + h.w.0 - 14;
        let date = rect(right.saturating_sub(92), h.origin.y.0, 92, h.h.0);
        let size = rect(
            date.origin.x.0.saturating_sub(14 + 80),
            h.origin.y.0,
            80,
            h.h.0,
        );
        let perm = rect(
            size.origin.x.0.saturating_sub(14 + 92),
            h.origin.y.0,
            92,
            h.h.0,
        );
        match which {
            0 => rect(
                h.origin.x.0 + 42,
                h.origin.y.0,
                perm.origin.x.0.saturating_sub(h.origin.x.0 + 46),
                h.h.0,
            ),
            1 => perm,
            2 => size,
            3 => date,
            _ => h,
        }
    }

    // ---- 任务监视器几何 ----

    pub(crate) fn monitor_tabs_rect(&self) -> Rect {
        let c = self.content_rect(App::Monitor);
        rect(c.origin.x.0 + 14, c.origin.y.0 + 10, 132, 28)
    }

    pub(crate) fn monitor_tab_rect(&self, i: usize) -> Rect {
        let r = self.monitor_tabs_rect();
        let w = r.w.0 / 2;
        let x = if i == 0 {
            r.origin.x.0
        } else {
            r.origin.x.0 + w
        };
        rect(x, r.origin.y.0, if i == 1 { r.w.0 - w } else { w }, r.h.0)
    }

    pub(crate) fn monitor_body_rect(&self) -> Rect {
        let c = self.content_rect(App::Monitor);
        let y = self.monitor_tabs_rect().origin.y.0 + 28 + 8;
        rect(
            c.origin.x.0 + 14,
            y,
            c.w.0.saturating_sub(28),
            c.origin
                .y
                .0
                .saturating_add(c.h.0)
                .saturating_sub(12)
                .saturating_sub(y),
        )
    }

    pub(crate) fn monitor_head_rect(&self, which: usize) -> Rect {
        let b = self.monitor_body_rect();
        let inner = rect(b.origin.x.0 + 12, b.origin.y.0 + 10, b.w.0 - 24, 20);
        let right = inner.origin.x.0 + inner.w.0 - 8;
        let pid = rect(right.saturating_sub(44), inner.origin.y.0, 44, inner.h.0);
        let status = rect(
            pid.origin.x.0.saturating_sub(4 + 52),
            inner.origin.y.0,
            52,
            inner.h.0,
        );
        let mem = rect(
            status.origin.x.0.saturating_sub(4 + 64),
            inner.origin.y.0,
            64,
            inner.h.0,
        );
        let cpu = rect(
            mem.origin.x.0.saturating_sub(4 + 58),
            inner.origin.y.0,
            58,
            inner.h.0,
        );
        match which {
            0 => rect(
                inner.origin.x.0 + 8,
                inner.origin.y.0,
                cpu.origin.x.0.saturating_sub(inner.origin.x.0 + 8),
                inner.h.0,
            ),
            1 => cpu,
            2 => mem,
            3 => status,
            4 => pid,
            _ => inner,
        }
    }

    pub(crate) fn monitor_list_rect(&self) -> Rect {
        let b = self.monitor_body_rect();
        rect(
            b.origin.x.0 + 12,
            b.origin.y.0 + 34,
            b.w.0 - 24,
            b.h.0.saturating_sub(34 + 38),
        )
    }

    pub(crate) fn monitor_row_rect(&self, i: usize) -> Rect {
        let l = self.monitor_list_rect();
        rect(l.origin.x.0, l.origin.y.0 + i as u16 * 26, l.w.0, 26)
    }

    pub(crate) fn monitor_end_btn_rect(&self) -> Rect {
        let b = self.monitor_body_rect();
        rect(
            b.origin.x.0 + b.w.0 - 12 - 84,
            b.origin.y.0 + b.h.0 - 10 - 24,
            84,
            24,
        )
    }

    pub(crate) fn monitor_perf_card_rect(&self, i: usize) -> Rect {
        let b = self.monitor_body_rect();
        let gap = 10u16;
        let w = b.w.0.saturating_sub(gap) / 2;
        let h = b.h.0.saturating_sub(gap) / 2;
        let col = (i % 2) as u16;
        let row = (i / 2) as u16;
        rect(
            b.origin.x.0 + col * (w + gap),
            b.origin.y.0 + row * (h + gap),
            if col == 1 { b.w.0 - w - gap } else { w },
            if row == 1 { b.h.0 - h - gap } else { h },
        )
    }

    // ---- 设置应用几何 ----

    fn settings_win(&self) -> Rect {
        self.win_rect(App::Settings)
    }

    pub(crate) fn settings_search_rect(&self) -> Rect {
        let w = self.settings_win();
        let top = w.origin.y.0 + WINDOW_TITLEBAR_H;
        rect(
            w.origin.x.0 + 12,
            top + 10,
            SETTINGS_SIDEBAR_W.saturating_sub(24),
            34,
        )
    }

    /// 侧栏导航第 `i` 项（0..=11，对应 `SETTINGS_NAV` 顺序）的矩形。
    ///
    /// **迁移后改为**循环布局：每组一个组标题（18px）+ 组内每行 34px（行距 2px），
    /// 组与组之间多留 12px。替换了原来写死的"0/1 一组，2 单独一组"的双标签几何。
    pub(crate) fn settings_tab_rect(&self, i: usize) -> Rect {
        let w = self.settings_win();
        let list_top = w.origin.y.0 + WINDOW_TITLEBAR_H + 10 + 34 + 12;
        let mut y = list_top;
        let mut last_group: Option<SettingsGroup> = None;
        let mut idx = 0usize;
        while idx < SETTINGS_NAV.len() {
            let (group, _, _) = SETTINGS_NAV[idx];
            if last_group != Some(group) {
                if last_group.is_some() {
                    y += 12;
                }
                y += 18;
                last_group = Some(group);
            }
            if idx == i {
                return rect(w.origin.x.0 + 16, y, SETTINGS_SIDEBAR_W - 32, 34);
            }
            y += 34 + 2;
            idx += 1;
        }
        rect(w.origin.x.0 + 16, y, SETTINGS_SIDEBAR_W - 32, 34)
    }

    /// 第 `i` 项侧栏导航对应的组标题矩形顶边 y（仅在它是该组第一项时有意义，
    /// 渲染层用它判断要不要画组标题文字）。
    pub(crate) fn settings_group_label_y(&self, i: usize) -> u16 {
        self.settings_tab_rect(i).origin.y.0.saturating_sub(18)
    }

    pub(crate) fn settings_main_rect(&self) -> Rect {
        let w = self.settings_win();
        let x = w.origin.x.0 + SETTINGS_SIDEBAR_W;
        let top = w.origin.y.0 + WINDOW_TITLEBAR_H;
        rect(
            x,
            top,
            w.origin
                .x
                .0
                .saturating_add(w.w.0)
                .saturating_sub(1)
                .saturating_sub(x),
            w.h.0.saturating_sub(WINDOW_TITLEBAR_H + 1),
        )
    }

    pub(crate) fn settings_content_x(&self) -> u16 {
        self.settings_main_rect().origin.x.0 + 20
    }

    pub(crate) fn settings_content_w(&self) -> u16 {
        self.settings_main_rect().w.0.saturating_sub(20 + 32)
    }

    /// 设置页内容卡片左右边界与起始 y（供绘制与命中共用）。
    pub(crate) fn settings_content_origin(&self) -> (u16, u16) {
        (
            self.settings_content_x(),
            self.settings_main_rect().origin.y.0 + 10,
        )
    }

    /// 外观页“桌面壁纸”卡片矩形。
    pub(crate) fn settings_wallpaper_section(&self) -> Rect {
        let (cx, cy) = self.settings_content_origin();
        rect(cx, cy + 50, self.settings_content_w(), 194)
    }

    /// 外观页“外观”卡片矩形。
    pub(crate) fn settings_appearance_section(&self) -> Rect {
        let s0 = self.settings_wallpaper_section();
        rect(s0.origin.x.0, s0.origin.y.0 + s0.h.0 + 12, s0.w.0, 260)
    }

    /// 显示与外观页：壁纸网格（4 列 × 2 行，前 6 格是壁纸，第 7 格“添加图片”）。
    pub(crate) fn settings_swatch_rect(&self, i: usize) -> Rect {
        let s0 = self.settings_wallpaper_section();
        let gap = 8u16;
        let col_w = s0.w.0.saturating_sub(32 + gap * 3) / 4;
        let top = s0.origin.y.0 + 46;
        let col = (i % 4) as u16;
        let row = (i / 4) as u16;
        rect(
            s0.origin.x.0 + 16 + col * (col_w + gap),
            top + row * (56 + gap),
            col_w,
            56,
        )
    }

    pub(crate) fn settings_accent_rect(&self, i: usize) -> Rect {
        let s1 = self.settings_appearance_section();
        let right = s1.origin.x.0 + s1.w.0 - 16;
        let start = right.saturating_sub(4 * 26 + 3 * 12);
        rect(start + i as u16 * 38, s1.origin.y.0 + 90, 26, 26)
    }

    /// 外观页“主题”分段控件（深色 / 浅色，仅视觉）。
    pub(crate) fn settings_theme_seg_rect(&self) -> Rect {
        let s1 = self.settings_appearance_section();
        rect(
            s1.origin.x.0 + s1.w.0 - 16 - 196,
            s1.origin.y.0 + 46,
            196,
            30,
        )
    }

    /// 桌面页“图标大小”分段控件。
    pub(crate) fn settings_seg_rect(&self) -> Rect {
        let cx = self.settings_content_x();
        let cw = self.settings_content_w();
        let cy = self.settings_content_origin().1;
        rect(cx + cw.saturating_sub(16 + 196), cy + 110, 196, 30)
    }

    pub(crate) fn settings_sort_rect(&self, i: usize) -> Rect {
        let cx = self.settings_content_x();
        let cw = self.settings_content_w();
        let cy = self.settings_content_origin().1;
        rect(cx + 16, cy + 198 + i as u16 * 44, cw.saturating_sub(32), 38)
    }

    // ---- 设置 · 总览页几何（迁移自 page-overview.slint）----

    /// "文件历史记录"开关的矩形（存储管理卡片第一行）。
    pub(crate) fn settings_overview_toggle_rect(&self) -> Rect {
        let cx = self.settings_content_x();
        let cw = self.settings_content_w();
        let cy = self.settings_content_origin().1;
        rect(cx + cw.saturating_sub(16 + 44), cy + 50 + 8, 44, 24)
    }

    /// "立即备份"按钮的矩形（存储管理卡片第二行）。
    pub(crate) fn settings_overview_backup_btn_rect(&self) -> Rect {
        let cx = self.settings_content_x();
        let cw = self.settings_content_w();
        let cy = self.settings_content_origin().1;
        rect(cx + cw.saturating_sub(16 + 84), cy + 50 + 54, 84, 28)
    }

    /// "重建"（搜索索引）按钮的矩形（同步与索引卡片第二行）。
    pub(crate) fn settings_overview_reindex_btn_rect(&self) -> Rect {
        let cx = self.settings_content_x();
        let cw = self.settings_content_w();
        let cy = self.settings_content_origin().1;
        rect(cx + cw.saturating_sub(16 + 72), cy + 300 + 46, 72, 28)
    }

    // ---- 计算器几何 ----

    pub(crate) fn calc_display_rect(&self) -> Rect {
        let c = self.content_rect(App::Calculator);
        rect(
            c.origin.x.0 + 14,
            c.origin.y.0 + 14,
            c.w.0.saturating_sub(28),
            86,
        )
    }

    pub(crate) fn calc_key_rect(&self, idx: usize) -> Rect {
        let c = self.content_rect(App::Calculator);
        let x0 = c.origin.x.0 + 14;
        let y0 = c.origin.y.0 + 14 + 86 + 10;
        let aw = c.w.0.saturating_sub(28);
        let ah = c.h.0.saturating_sub(14 + 86 + 10 + 14);
        let kw = aw.saturating_sub(24) / 4;
        let kh = ah.saturating_sub(24) / 4;
        let col = (idx % 4) as u16;
        let row = (idx / 4) as u16;
        rect(x0 + col * (kw + 8), y0 + row * (kh + 8), kw, kh)
    }

    // ---- 终端 / 编辑器 / 监视器 / 浏览器 / 图片几何 ----

    pub(crate) fn term_lines_area(&self) -> Rect {
        let c = self.content_rect(App::Terminal);
        rect(
            c.origin.x.0 + 12,
            c.origin.y.0 + 10,
            c.w.0.saturating_sub(24),
            c.h.0.saturating_sub(24),
        )
    }

    pub(crate) fn term_visible(&self) -> usize {
        let n = (self.term_lines_area().h.0 / 19).max(1) as usize;
        n.saturating_sub(1).clamp(1, TERM_LINES)
    }

    pub(crate) fn editor_toolbar_rect(&self) -> Rect {
        let c = self.content_rect(App::Editor);
        rect(c.origin.x.0, c.origin.y.0, c.w.0, 36)
    }

    pub(crate) fn editor_tabs_rect(&self) -> Rect {
        let c = self.content_rect(App::Editor);
        rect(c.origin.x.0, c.origin.y.0 + 36, c.w.0, 36)
    }

    pub(crate) fn editor_area_rect(&self) -> Rect {
        let c = self.content_rect(App::Editor);
        rect(
            c.origin.x.0,
            c.origin.y.0 + 72,
            c.w.0,
            c.h.0.saturating_sub(72),
        )
    }

    pub(crate) fn editor_visible(&self) -> u16 {
        let a = self.editor_area_rect();
        ((a.h.0.saturating_sub(24)) / 19).max(1)
    }

    pub(crate) fn photos_tile_rect(&self, i: usize) -> Rect {
        let c = self.content_rect(App::Photos);
        let pad = 16u16;
        let gap = 12u16;
        let col_w = c.w.0.saturating_sub(pad * 2 + gap * 2) / 3;
        let top = c.origin.y.0 + pad + 44;
        let col = (i % 3) as u16;
        let row = (i / 3) as u16;
        rect(
            c.origin.x.0 + pad + col * (col_w + gap),
            top + row * (col_w * 9 / 16 + gap),
            col_w,
            col_w * 9 / 16,
        )
    }

    /// Windows 风格指针覆盖的屏幕矩形：x..x+15、y..y+21（热点在左上尖端，
    /// 与 `paint::draw_cursor` 同口径）。
    pub(crate) fn cursor_rect(&self, x: u16, y: u16) -> Rect {
        let x0 = x.min(self.screen_w);
        let x1 = (x as u32 + 15).min(self.screen_w as u32) as u16;
        let y0 = y.min(self.screen_h);
        let y1 = (y as u32 + 21).min(self.screen_h as u32) as u16;
        rect(x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0))
    }

    // ---- 顶层窗口与堆叠 ----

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

    // ---- 悬停与命中 ----

    /// `r` 是否正是当前命中的悬停控件。
    pub(crate) fn hover_is(&self, r: Rect) -> bool {
        self.hover_rect_at(self.ptr.0, self.ptr.1) == Some(r)
    }

    /// 指针下方的可悬停控件矩形（与点击命中顺序一致）。
    pub(crate) fn hover_rect_at(&self, x: u16, y: u16) -> Option<Rect> {
        if self.ctx.open {
            let cr = self.ctx_rect();
            if !rect_contains(cr, x, y) {
                return None;
            }
            let i = self.ctx_item_at(x, y)?;
            return Some(self.ctx_item_rect(i));
        }
        if self.launcher_open {
            let mut i = 0usize;
            while i < LAUNCHER_TILES {
                let r = self.launcher_tile_rect(i);
                if rect_contains(r, x, y) {
                    return Some(r);
                }
                i += 1;
            }
            let pw = self.launcher_power_rect();
            if rect_contains(pw, x, y) {
                return Some(pw);
            }
            return None;
        }
        if self.control_open {
            let mut i = 0usize;
            while i < 4 {
                let r = self.control_tile_rect(i);
                if rect_contains(r, x, y) {
                    return Some(r);
                }
                i += 1;
            }
            let mut s = 0usize;
            while s < 2 {
                let r = self.control_slider_rect(s);
                if rect_contains(r, x, y) {
                    return Some(r);
                }
                s += 1;
            }
            if rect_contains(self.cc_rect(), x, y) {
                return Some(self.cc_rect());
            }
            return None;
        }
        let cc = self.cc_rect();
        if rect_contains(cc, x, y) {
            return Some(cc);
        }
        if rect_contains(self.taskbar_user_rect(), x, y) {
            return Some(self.taskbar_user_rect());
        }
        if rect_contains(self.taskbar_desktop_rect(), x, y) {
            return Some(self.taskbar_desktop_rect());
        }
        if rect_contains(self.taskbar_time_rect(), x, y) {
            return Some(self.taskbar_time_rect());
        }
        for r in [
            self.taskbar_bell_rect(),
            self.taskbar_battery_rect(),
            self.taskbar_volume_rect(),
            self.taskbar_wifi_rect(),
            self.taskbar_ime_rect(),
        ] {
            if rect_contains(r, x, y) {
                return Some(r);
            }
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
                    self.close_rect(app),
                    self.min_btn_rect(app),
                    self.max_btn_rect(app),
                ] {
                    if rect_contains(r, x, y) {
                        return Some(r);
                    }
                }
                if app == App::Files && rect_contains(self.files_search_rect(), x, y) {
                    if self.files.search_len > 0
                        && rect_contains(self.files_search_clear_rect(), x, y)
                    {
                        return Some(self.files_search_clear_rect());
                    }
                    return Some(self.files_search_rect());
                }
                return None;
            }
            if !rect_contains(self.content_rect(app), x, y) {
                return None;
            }
            match app {
                App::Files => {
                    if self.files.menu_open || self.files.more_open {
                        return self.files_overlay_hover(x, y);
                    }
                    let mut i = 0usize;
                    while i < 8 {
                        let r = self.files_sidebar_rect(i);
                        if rect_contains(r, x, y) {
                            return Some(r);
                        }
                        i += 1;
                    }
                    let zr = self.files_zoom_rect();
                    if rect_contains(zr, x, y) {
                        return Some(zr);
                    }
                    let mut t = 0usize;
                    while t < 3 {
                        let r = self.files_tool_rect(t);
                        if rect_contains(r, x, y) {
                            return Some(r);
                        }
                        t += 1;
                    }
                    let mut a = 0usize;
                    while a < 3 {
                        let r = self.files_action_rect(a);
                        if rect_contains(r, x, y) {
                            return Some(r);
                        }
                        a += 1;
                    }
                    if rect_contains(self.files_path_rect(), x, y) {
                        return Some(self.files_path_rect());
                    }
                    if self.files.search_len > 0
                        && rect_contains(self.files_search_clear_rect(), x, y)
                    {
                        return Some(self.files_search_clear_rect());
                    }
                    if self.files.renaming {
                        let rc = self.files_rename_confirm_rect();
                        if rect_contains(rc, x, y) {
                            return Some(rc);
                        }
                        let rx = self.files_rename_cancel_rect();
                        if rect_contains(rx, x, y) {
                            return Some(rx);
                        }
                    }
                    let hdr = self.files_colhdr_rect();
                    if rect_contains(hdr, x, y) {
                        let mut k = 0usize;
                        while k < 4 {
                            let r = self.files_col_header_rect(k);
                            if rect_contains(r, x, y) {
                                return Some(r);
                            }
                            k += 1;
                        }
                        return Some(hdr);
                    }
                    let max_rows = self.files_max_rows();
                    let scroll = self.files.scroll as usize;
                    let visible = self.files.visible_len();
                    let mut row = 0usize;
                    while row < max_rows && scroll + row < visible {
                        let r = self.files_row_rect(row);
                        if rect_contains(r, x, y) {
                            return Some(r);
                        }
                        row += 1;
                    }
                    return None;
                }
                App::Monitor => {
                    let mut i = 0usize;
                    while i < 2 {
                        let r = self.monitor_tab_rect(i);
                        if rect_contains(r, x, y) {
                            return Some(r);
                        }
                        i += 1;
                    }
                    if self.monitor.tab == 0 {
                        let mut k = 0usize;
                        while k < 5 {
                            let r = self.monitor_head_rect(k);
                            if rect_contains(r, x, y) {
                                return Some(r);
                            }
                            k += 1;
                        }
                        let listed = self.monitor_list_rect();
                        let max_rows = (listed.h.0 / 26) as usize;
                        let scroll = self.monitor.scroll as usize;
                        let n = self.monitor.proc_len as usize;
                        let mut row = 0usize;
                        while row < max_rows && scroll + row < n {
                            let r = self.monitor_row_rect(row);
                            if rect_contains(r, x, y) {
                                return Some(r);
                            }
                            row += 1;
                        }
                        let eb = self.monitor_end_btn_rect();
                        if rect_contains(eb, x, y) {
                            return Some(eb);
                        }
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
                        while k < 6 {
                            let sw = self.settings_swatch_rect(k);
                            if rect_contains(sw, x, y) {
                                return Some(sw);
                            }
                            k += 1;
                        }
                        let mut k = 0usize;
                        while k < 4 {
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
                App::Photos => {
                    let mut i = 0usize;
                    while i < 6 {
                        let r = self.photos_tile_rect(i);
                        if rect_contains(r, x, y) {
                            return Some(r);
                        }
                        i += 1;
                    }
                    return None;
                }
                _ => return None,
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
                u.push(self.dock_hover_dirty(r));
            }
            if let Some(r) = new_hover {
                u.push(self.dock_hover_dirty(r));
            }
        }
    }

    // ---- 输入事件 ----

    /// 左键按下（`x, y` 为屏幕坐标）。
    pub fn on_click(&mut self, x: u16, y: u16) -> Update {
        let old = self.ptr;
        let old_hover = self.hover_rect_at(old.0, old.1);
        self.ptr = (x, y);
        self.files_zoom_drag = false;
        let mut u = self.on_click_inner(x, y);
        let new_hover = self.hover_rect_at(x, y);
        self.merge_cursor_move(&mut u, old, (x, y), old_hover, new_hover);
        // 点 Dock 槽会改变 active/focused/最小化状态，即使指针没动，预览也要重画。
        if let Some(r) = new_hover {
            if rect_intersect(r, self.dock_rect()).is_some() {
                u.push(self.dock_hover_dirty(r));
            }
        }
        u
    }

    fn on_click_inner(&mut self, x: u16, y: u16) -> Update {
        // 0) 文件应用内部弹层（更多 / 右键菜单）优先消费点击。
        if self.files.menu_open || self.files.more_open {
            return self.files_overlay_click(x, y);
        }
        // 1) 右键菜单优先：点内执行，点外只关闭。
        if self.ctx.open {
            let cr = self.ctx_rect();
            let dirty = self.panel_dirty_rect(cr);
            if rect_contains(cr, x, y) {
                if let Some(idx) = self.ctx_item_at(x, y) {
                    let target = self.ctx.target;
                    let icon = self.ctx.icon;
                    self.ctx.open = false;
                    self.ctx_anim = None;
                    let mut u = Update::one(dirty);
                    let act = self.run_ctx_action(target, icon, idx);
                    u.merge(act);
                    return u;
                }
                return Update::one(dirty);
            }
            self.ctx.open = false;
            self.ctx_anim = None;
            return Update::one(dirty);
        }
        // 2) 启动器：点外关闭；点内按磁贴打开应用。
        if self.launcher_open {
            let mut i = 0usize;
            while i < LAUNCHER_TILES {
                if rect_contains(self.launcher_tile_rect(i), x, y) {
                    self.launcher_open = false;
                    self.launcher_anim = None;
                    let mut u = Update::full(self.screen_w, self.screen_h);
                    if let Some(app) = launcher_app(i) {
                        let old = self.ptr;
                        self.ptr = (x, y);
                        let act = self.open_app(app);
                        self.ptr = old;
                        u.merge(act);
                    }
                    return u;
                }
                i += 1;
            }
            if rect_contains(self.launcher_power_rect(), x, y) {
                self.launcher_open = false;
                self.launcher_anim = None;
                return Update::full(self.screen_w, self.screen_h);
            }
            self.launcher_open = false;
            self.launcher_anim = None;
            return Update::full(self.screen_w, self.screen_h);
        }
        // 3) 控制中心：面板内切换开关/滑块；点外关闭并继续本次点击。
        if self.control_open {
            if rect_contains(self.cc_rect(), x, y) {
                self.control_open = false;
                self.control_anim = None;
                return Update::one(rect_union(self.taskbar_rect(), self.control_dirty_rect()));
            }
            let pr = self.control_panel_rect();
            if rect_contains(pr, x, y) {
                let mut i = 0usize;
                while i < 4 {
                    if rect_contains(self.control_tile_rect(i), x, y) {
                        self.control_flags[i] = !self.control_flags[i];
                        return Update::one(pr);
                    }
                    i += 1;
                }
                let mut s = 0usize;
                while s < 2 {
                    let r = self.control_slider_rect(s);
                    if rect_contains(r, x, y) {
                        let pct = if r.w.0 > 1 {
                            (((x - r.origin.x.0) as u32 * 100) / (r.w.0 - 1) as u32) as u8
                        } else {
                            0
                        };
                        if s == 0 {
                            self.brightness = pct;
                        } else {
                            self.volume = pct;
                        }
                        return Update::one(pr);
                    }
                    s += 1;
                }
                return Update::one(pr);
            }
            self.control_open = false;
            self.control_anim = None;
            let mut u = Update::one(rect_union(self.taskbar_rect(), pr));
            let more = self.click_body(x, y);
            u.merge(more);
            return u;
        }
        self.click_body(x, y)
    }

    fn click_body(&mut self, x: u16, y: u16) -> Update {
        // 任务栏：控制中心按钮。
        if rect_contains(self.cc_rect(), x, y) {
            self.control_open = true;
            self.control_anim = self.start_anim();
            self.ctx.open = false;
            self.ctx_anim = None;
            return Update::one(rect_union(self.taskbar_rect(), self.control_dirty_rect()));
        }
        if rect_contains(self.taskbar_rect(), x, y) {
            if rect_contains(self.taskbar_user_rect(), x, y) {
                return self.open_app(App::About);
            }
            if rect_contains(self.taskbar_volume_rect(), x, y)
                || rect_contains(self.taskbar_battery_rect(), x, y)
            {
                self.control_open = true;
                self.control_anim = self.start_anim();
                return Update::one(rect_union(self.taskbar_rect(), self.control_dirty_rect()));
            }
            return Update::none();
        }
        // Dock。
        if rect_contains(self.dock_rect(), x, y) {
            let mut slot = 0usize;
            while slot < DOCK_SLOTS {
                if rect_contains(self.dock_item_rect(slot), x, y) {
                    if slot == 0 {
                        self.launcher_open = !self.launcher_open;
                        self.launcher_anim = self.start_anim();
                        self.control_open = false;
                        self.control_anim = None;
                        self.ctx.open = false;
                        self.ctx_anim = None;
                        return Update::full(self.screen_w, self.screen_h);
                    }
                    if slot == DOCK_TRASH_SLOT {
                        self.files.open(FileDir::Trash);
                        return self.open_app(App::Files);
                    }
                    if let Some(app) = DOCK_APPS[slot] {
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

    /// 指针移动（`left_down` = 左键按住）；拖动标题栏时移动窗口、按住时拖动控制中心滑块。
    pub fn on_pointer_move(&mut self, x: u16, y: u16, left_down: bool) -> Update {
        let old = self.ptr;
        let old_hover = self.hover_rect_at(old.0, old.1);
        self.ptr = (x, y);
        let mut u = Update::none();
        if !left_down {
            self.drag = -1;
            self.files_zoom_drag = false;
        }
        if self.drag >= 0 && left_down {
            let idx = self.drag as usize;
            if idx < APP_COUNT && !self.wins[idx].maximized {
                let area = self.max_rect();
                let ww = self.wins[idx].w;
                let hh = self.wins[idx].h;
                let max_x = area.w.0.saturating_sub(ww);
                let max_y = area.h.0.saturating_sub(hh);
                let nx = (x as i32 - self.drag_dx as i32).clamp(0, max_x as i32) as u16;
                let ny = (y as i32 - self.drag_dy as i32).clamp(0, max_y as i32) as u16;
                if nx != self.wins[idx].x || ny != self.wins[idx].y {
                    let old_dirty = self.win_dirty_rect(App::ALL[idx]);
                    self.wins[idx].x = nx;
                    self.wins[idx].y = ny;
                    let new_dirty = self.win_dirty_rect(App::ALL[idx]);
                    u.push(old_dirty);
                    u.push(new_dirty);
                }
            }
        } else if left_down && self.control_open {
            let mut s = 0usize;
            while s < 2 {
                let r = self.control_slider_rect(s);
                if rect_contains(r, x, y) {
                    let pct = if r.w.0 > 1 {
                        (((x - r.origin.x.0) as u32 * 100) / (r.w.0 - 1) as u32) as u8
                    } else {
                        0
                    };
                    if s == 0 {
                        self.brightness = pct;
                    } else {
                        self.volume = pct;
                    }
                    u.push(self.control_dirty_rect());
                    break;
                }
                s += 1;
            }
        } else if left_down && self.files_zoom_drag && self.focused_app() == Some(App::Files) {
            let (tx0, tw) = self.files_zoom_track();
            if self.files.set_zoom_from_x(x, tx0, tw) {
                u.push(self.content_rect(App::Files));
            }
        }
        let new_hover = self.hover_rect_at(x, y);
        self.merge_cursor_move(&mut u, old, (x, y), old_hover, new_hover);
        u
    }

    /// 右键：在桌面背景 / 桌面图标 / 窗口标题栏上打开上下文菜单。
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
        if self.files.menu_open || self.files.more_open {
            self.files.menu_open = false;
            self.files.more_open = false;
            u.push(self.content_rect(App::Files));
        }
        if self.ctx.open {
            u.push(self.ctx_dirty_rect());
        }
        self.ctx.open = false;
        self.ctx_anim = None;
        if self.control_open {
            self.control_open = false;
            self.control_anim = None;
            u.push(self.control_dirty_rect());
            u.push(self.taskbar_rect());
        }
        if rect_contains(self.taskbar_rect(), x, y) || rect_contains(self.dock_rect(), x, y) {
            return u;
        }
        let work_h = self.screen_h.saturating_sub(BAR_H);
        // 命中优先级与绘制层级一致：顶层窗口先于桌面图标（图标在窗口下面，
        // 被窗口遮住的图标不应响应右键）。
        if let Some(app) = self.top_app_at(x, y) {
            let wr = self.win_rect(app);
            if app == App::Files
                && y >= wr.origin.y.0.saturating_add(WINDOW_TITLEBAR_H)
                && rect_contains(self.content_rect(app), x, y)
            {
                if x >= self.files_right_x() && rect_contains(self.files_card_rect(), x, y) {
                    let mut menu_row = -1i16;
                    let max_rows = self.files_max_rows();
                    let scroll = self.files.scroll as usize;
                    let visible = self.files.visible_len();
                    let mut row = 0usize;
                    while row < max_rows && scroll + row < visible {
                        if rect_contains(self.files_row_rect(row), x, y) {
                            menu_row = (scroll + row) as i16;
                            break;
                        }
                        row += 1;
                    }
                    if menu_row >= 0 {
                        if !self.files.row_is_selected(menu_row as usize) {
                            self.files.select_row(menu_row as usize);
                        }
                    } else {
                        self.files.clear_selection();
                    }
                    let (mw, mh) = if self.files.is_trash() {
                        (FS_MENU_W, FS_MENU_TRASH_H)
                    } else {
                        (FS_MENU_W, FS_MENU_NORMAL_H)
                    };
                    let cr = self.content_rect(app);
                    let mx = if x + mw + 4 > cr.origin.x.0 + cr.w.0 {
                        x.saturating_sub(mw).max(cr.origin.x.0)
                    } else {
                        x
                    };
                    let my = if y + mh + 4 > cr.origin.y.0 + cr.h.0 {
                        y.saturating_sub(mh).max(cr.origin.y.0)
                    } else {
                        y
                    };
                    self.files.menu_open = true;
                    self.files.more_open = false;
                    self.files.menu_x = mx;
                    self.files.menu_y = my;
                    self.files.menu_row = menu_row;
                    self.files.renaming = false;
                    self.files.search_focus = false;
                    self.files.path_edit = false;
                }
                u.push(self.content_rect(app));
                return u;
            }
            if y < wr.origin.y.0.saturating_add(WINDOW_TITLEBAR_H)
                && !rect_contains(self.close_rect(app), x, y)
                && !rect_contains(self.min_btn_rect(app), x, y)
                && !rect_contains(self.max_btn_rect(app), x, y)
            {
                let mw = 150u16;
                let mh = 84u16;
                let mx = if x + mw + 6 > self.screen_w {
                    x.saturating_sub(mw)
                } else {
                    x
                };
                let my = if y + mh + 6 > work_h {
                    y.saturating_sub(mh).max(6)
                } else {
                    y
                };
                self.ctx = CtxMenu {
                    open: true,
                    x: mx,
                    y: my,
                    target: app.index() as i8,
                    icon: 0,
                };
            }
        } else if let Some(i) = self.icon_at(x, y) {
            let mw = ICON_CTX_W;
            let mh = ICON_CTX_H;
            let mx = if x + mw + 6 > self.screen_w {
                x.saturating_sub(mw)
            } else {
                x
            };
            let my = if y + mh + 6 > work_h {
                y.saturating_sub(mh).max(6)
            } else {
                y
            };
            self.selected_icon = i as i8;
            self.ctx = CtxMenu {
                open: true,
                x: mx,
                y: my,
                target: CTX_TARGET_ICON,
                icon: i as u8,
            };
        } else {
            let mw = CTX_W;
            let mh = CTX_H;
            let mx = if x + mw + 6 > self.screen_w {
                x.saturating_sub(mw)
            } else {
                x
            };
            let my = if y + mh + 6 > work_h {
                y.saturating_sub(mh).max(6)
            } else {
                y
            };
            self.ctx = CtxMenu {
                open: true,
                x: mx,
                y: my,
                target: CTX_TARGET_DESKTOP,
                icon: 0,
            };
        }
        if self.ctx.open {
            self.ctx_anim = self.start_anim();
            u.push(self.ctx_dirty_rect());
        }
        u
    }

    /// 滚轮：终端回看 / 编辑器滚动。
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
            App::Files => {
                let max_rows = self.files_max_rows();
                let visible = self.files.visible_len();
                let max_scroll = visible.saturating_sub(max_rows);
                let cur = self.files.scroll as i32;
                let next = (cur - delta.signum() * 3).clamp(0, max_scroll as i32) as u8;
                if next != self.files.scroll {
                    self.files.scroll = next;
                    return Update::one(self.content_rect(app));
                }
            }
            App::Monitor if self.monitor.tab == 0 => {
                let listed = self.monitor_list_rect();
                let max_rows = (listed.h.0 / 26) as usize;
                let n = self.monitor.proc_len as usize;
                let max_scroll = n.saturating_sub(max_rows);
                let cur = self.monitor.scroll as i32;
                let next = (cur - delta.signum() * 2).clamp(0, max_scroll as i32) as u8;
                if next != self.monitor.scroll {
                    self.monitor.scroll = next;
                    return Update::one(self.content_rect(app));
                }
            }
            _ => {}
        }
        Update::none()
    }

    /// 键盘输入：可打印 ASCII、退格、回车、Esc。
    pub fn on_key(&mut self, key: u8) -> Update {
        if key == 0x1B {
            if self.files.menu_open || self.files.more_open {
                self.files.menu_open = false;
                self.files.more_open = false;
                return Update::one(self.content_rect(App::Files));
            }
            if self.ctx.open {
                // 必须连同软阴影外扩一起重绘，否则 Esc 关闭菜单会留下阴影鬼影。
                let dirty = self.ctx_dirty_rect();
                self.ctx.open = false;
                self.ctx_anim = None;
                return Update::one(dirty);
            }
            if self.launcher_open {
                self.launcher_open = false;
                self.launcher_anim = None;
                return Update::full(self.screen_w, self.screen_h);
            }
            if self.control_open {
                self.control_open = false;
                self.control_anim = None;
                return Update::one(rect_union(self.taskbar_rect(), self.control_dirty_rect()));
            }
            if self.focused_app() == Some(App::Files) && self.files.any_input_focus() {
                let c = self.content_rect(App::Files);
                if self.files.key(0x1B) {
                    return Update::one(c);
                }
                return Update::none();
            }
            return Update::none();
        }
        if self.ctx.open || self.launcher_open || self.control_open {
            return Update::none();
        }
        if key == 0x0D && self.focused_app() == Some(App::Files) {
            let c = self.content_rect(App::Files);
            if self.files.path_edit {
                self.files.path_edit_commit();
                return Update::one(c);
            }
            if self.files.renaming {
                self.files.rename_commit();
                return Update::one(c);
            }
            if self.files.search_focus {
                self.files.key(key);
                return Update::one(c);
            }
            return Update::none();
        }
        let Some(app) = self.focused_app() else {
            return Update::none();
        };
        match app {
            App::Files => {
                if self.files.key(key) {
                    Update::one(self.content_rect(app))
                } else {
                    Update::none()
                }
            }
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

    /// 每拍调用：更新任务栏/Widgets 时钟并推进弹层缓动。
    pub fn tick(&mut self, uptime_micros: Option<u64>) -> Update {
        let mut u = Update::none();
        let next = uptime_micros.map(|us| (us / 1_000_000).min(u32::MAX as u64) as u32);
        if next != self.uptime_secs {
            self.uptime_secs = next;
            self.monitor.tick();
            u.push(self.taskbar_time_rect());
            u.push(self.widgets_rect(0));
            u.push(self.widgets_rect(1));
            let mi = App::Monitor.index();
            if self.wins[mi].open && !self.wins[mi].minimized {
                u.push(self.content_rect(App::Monitor));
            }
        }
        let now_ms = uptime_micros.map(|us| us / 1000);
        if now_ms.is_none() {
            if self.launcher_anim.is_some() {
                self.launcher_anim = None;
                u.push(self.launcher_dirty_rect());
            }
            if self.control_anim.is_some() {
                self.control_anim = None;
                u.push(self.control_dirty_rect());
            }
            if self.ctx_anim.is_some() {
                self.ctx_anim = None;
                if self.ctx.open {
                    u.push(self.ctx_dirty_rect());
                }
            }
        } else {
            let mut anim = self.launcher_anim;
            Self::advance_overlay(&mut anim, now_ms, self.launcher_dirty_rect(), &mut u);
            self.launcher_anim = anim;
            let mut anim = self.control_anim;
            Self::advance_overlay(&mut anim, now_ms, self.control_dirty_rect(), &mut u);
            self.control_anim = anim;
            let mut anim = self.ctx_anim;
            Self::advance_overlay(&mut anim, now_ms, self.ctx_dirty_rect(), &mut u);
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

    fn close_popups(&mut self) {
        self.launcher_open = false;
        self.launcher_anim = None;
        self.control_open = false;
        self.control_anim = None;
        self.ctx.open = false;
        self.ctx_anim = None;
    }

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
        if self.launcher_open || self.control_open || self.ctx.open {
            self.close_popups();
            u.push(rect(0, 0, self.screen_w, self.screen_h));
        } else {
            u.push(self.win_dirty_rect(app));
            u.push(self.taskbar_rect());
            u.push(self.dock_rect());
        }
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
        u.push(self.taskbar_rect());
        u.push(self.dock_rect());
        u
    }

    fn dock_click(&mut self, app: App) -> Update {
        let idx = app.index();
        if self.wins[idx].open && !self.wins[idx].minimized && self.focus == idx as i8 {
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
        u.push(self.taskbar_rect());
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
        u.push(self.taskbar_rect());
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
        u.push(self.taskbar_rect());
        u.push(self.dock_rect());
        u
    }

    fn window_click(&mut self, app: App, x: u16, y: u16) -> Update {
        let wr = self.win_rect(app);
        let in_titlebar = y < wr.origin.y.0.saturating_add(WINDOW_TITLEBAR_H);
        if app == App::Files && rect_contains(self.files_search_rect(), x, y) {
            self.last_title_click = None;
            let mut u = self.focus_app(app);
            if self.files.search_len > 0 && rect_contains(self.files_search_clear_rect(), x, y) {
                self.files.search_clear();
            } else {
                self.files.search_focus();
            }
            u.push(self.win_rect(app));
            return u;
        }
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
            // 标题栏双击最大化。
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
        if app != App::Files {
            self.files.blur_inputs();
        }
        let act = self.app_click(app, x, y);
        u.merge(act);
        u
    }

    fn files_overlay_hover(&self, x: u16, y: u16) -> Option<Rect> {
        if self.files.more_open {
            let mut i = 0usize;
            while i < 4 {
                let r = self.files_more_item_rect(i);
                if rect_contains(r, x, y) {
                    return Some(r);
                }
                i += 1;
            }
            return None;
        }
        if self.files.menu_open {
            let mut i = 0usize;
            let n = self.files_menu_item_count();
            while i < n {
                let r = self.files_menu_item_rect(i);
                if rect_contains(r, x, y) {
                    return Some(r);
                }
                i += 1;
            }
        }
        None
    }

    fn files_overlay_click(&mut self, x: u16, y: u16) -> Update {
        let c = self.content_rect(App::Files);
        if self.files.more_open {
            let mut i = 0usize;
            while i < 4 {
                let r = self.files_more_item_rect(i);
                if rect_contains(r, x, y) {
                    self.files.toggle_view(i);
                    return Update::one(c);
                }
                i += 1;
            }
            self.files.more_open = false;
            return Update::one(c);
        }
        if self.files.menu_open {
            let mut i = 0usize;
            let n = self.files_menu_item_count();
            while i < n {
                let r = self.files_menu_item_rect(i);
                if rect_contains(r, x, y) {
                    self.files.menu_open = false;
                    let mut u = Update::one(c);
                    let act = self.run_files_menu_action(i);
                    u.merge(act);
                    return u;
                }
                i += 1;
            }
            self.files.menu_open = false;
            return Update::one(c);
        }
        Update::none()
    }

    fn open_target(&mut self, t: OpenTarget) -> Update {
        let app = match t {
            OpenTarget::Editor => App::Editor,
            OpenTarget::Photos => App::Photos,
            OpenTarget::Browser => App::Browser,
            OpenTarget::Terminal => App::Terminal,
        };
        self.open_app(app)
    }

    fn run_files_menu_action(&mut self, idx: usize) -> Update {
        if self.files.is_trash() {
            match idx {
                1 => {
                    self.files.trash_restore_selected();
                }
                2 => {
                    self.files.trash_purge_selected();
                }
                3 => {
                    self.files.trash_empty();
                }
                _ => self.files.clear_notice(),
            }
            return Update::none();
        }
        match idx {
            0 => self.files.clear_notice(),
            1 | 2 => {
                if let Some(t) = self.files.activate_selected() {
                    return self.open_target(t);
                }
            }
            3 => {
                self.files.new_folder();
            }
            4 => {
                self.files.new_text();
            }
            5 => {
                self.files.rename_begin();
            }
            6 => {
                self.files.copy_selected();
            }
            7 => {
                self.files.cut_selected();
            }
            8 => {
                self.files.paste();
            }
            9 => {
                self.files.delete_selected();
            }
            _ => {}
        }
        Update::none()
    }

    fn files_app_click(&mut self, x: u16, y: u16) -> Update {
        let c = self.content_rect(App::Files);
        let right_x = self.files_right_x();
        if x < right_x {
            self.files.blur_inputs();
            let mut i = 0usize;
            while i < 8 {
                if rect_contains(self.files_sidebar_rect(i), x, y) {
                    if let Some(dir) = Self::files_sidebar_dir(i) {
                        self.files.open(dir);
                    } else {
                        self.files.set_notice("网络位置未挂载");
                    }
                    return Update::one(c);
                }
                i += 1;
            }
            if rect_contains(self.files_zoom_rect(), x, y) {
                let (tx0, tw) = self.files_zoom_track();
                self.files.set_zoom_from_x(x, tx0, tw);
                self.files_zoom_drag = true;
                return Update::one(c);
            }
            return Update::none();
        }
        if !rect_contains(self.files_card_rect(), x, y) {
            return Update::none();
        }
        if self.files.renaming {
            if rect_contains(self.files_rename_confirm_rect(), x, y) {
                self.files.rename_commit();
                return Update::one(c);
            }
            if rect_contains(self.files_rename_cancel_rect(), x, y) {
                self.files.rename_cancel();
                return Update::one(c);
            }
        }
        let mut t = 0usize;
        while t < 3 {
            if rect_contains(self.files_tool_rect(t), x, y) {
                match t {
                    0 => {
                        self.files.back();
                    }
                    1 => {
                        self.files.forward();
                    }
                    _ => {
                        self.files.up();
                    }
                }
                return Update::one(c);
            }
            t += 1;
        }
        let mut a = 0usize;
        while a < 3 {
            if rect_contains(self.files_action_rect(a), x, y) {
                let trash = self.files.is_trash();
                match a {
                    0 => {
                        if trash {
                            self.files.trash_restore_selected();
                        } else {
                            self.files.new_folder();
                        }
                    }
                    1 => {
                        if trash {
                            self.files.trash_empty();
                        } else {
                            self.files.delete_selected();
                        }
                    }
                    _ => {
                        self.files.more_open = !self.files.more_open;
                        self.files.menu_open = false;
                        self.files.search_focus = false;
                        self.files.path_edit = false;
                        self.files.renaming = false;
                    }
                }
                return Update::one(c);
            }
            a += 1;
        }
        if rect_contains(self.files_path_rect(), x, y) && !self.files.path_edit {
            self.files.path_edit_begin();
            return Update::one(c);
        }
        if self.files.renaming {
            if !rect_contains(self.files_rename_bar_rect(), x, y) {
                return Update::one(c);
            }
            return Update::one(c);
        }
        let hdr = self.files_colhdr_rect();
        if rect_contains(hdr, x, y) {
            if self.files.show_checkboxes && x < hdr.origin.x.0 + 40 {
                self.files.toggle_select_all();
                return Update::one(c);
            }
            if rect_contains(self.files_col_header_rect(0), x, y) {
                self.files.set_sort(FS_SORT_NAME);
            } else if rect_contains(self.files_col_header_rect(2), x, y) {
                self.files.set_sort(FS_SORT_SIZE);
            } else if rect_contains(self.files_col_header_rect(3), x, y) {
                self.files.set_sort(FS_SORT_DATE);
            }
            return Update::one(c);
        }
        let max_rows = self.files_max_rows();
        let scroll = self.files.scroll as usize;
        let visible = self.files.visible_len();
        let mut row = 0usize;
        while row < max_rows && scroll + row < visible {
            let rr = self.files_row_rect(row);
            if rect_contains(rr, x, y) {
                let model_row = scroll + row;
                if self.files.show_checkboxes && x < rr.origin.x.0 + 34 {
                    self.files.toggle_row(model_row);
                    return Update::one(c);
                }
                let target = self.files.activate_row(model_row);
                let mut u = Update::one(c);
                if let Some(t) = target {
                    u.merge(self.open_target(t));
                }
                return u;
            }
            row += 1;
        }
        self.files.clear_selection();
        Update::one(c)
    }

    fn monitor_app_click(&mut self, x: u16, y: u16) -> Update {
        let c = self.content_rect(App::Monitor);
        let mut t = 0usize;
        while t < 2 {
            if rect_contains(self.monitor_tab_rect(t), x, y) {
                self.monitor.set_tab(t as u8);
                return Update::one(c);
            }
            t += 1;
        }
        if self.monitor.tab != 0 {
            return Update::none();
        }
        let mut h = 0usize;
        while h < 5 {
            if rect_contains(self.monitor_head_rect(h), x, y) {
                match h {
                    0 => self.monitor.set_sort(MON_SORT_NAME),
                    1 => self.monitor.set_sort(MON_SORT_CPU),
                    2 => self.monitor.set_sort(MON_SORT_MEM),
                    4 => self.monitor.set_sort(MON_SORT_PID),
                    _ => {}
                }
                return Update::one(c);
            }
            h += 1;
        }
        let listed = self.monitor_list_rect();
        let max_rows = (listed.h.0 / 26) as usize;
        let scroll = self.monitor.scroll as usize;
        let n = self.monitor.proc_len as usize;
        let mut row = 0usize;
        while row < max_rows && scroll + row < n {
            if rect_contains(self.monitor_row_rect(row), x, y) {
                self.monitor.click_row(scroll + row);
                return Update::one(c);
            }
            row += 1;
        }
        if rect_contains(self.monitor_end_btn_rect(), x, y) {
            self.monitor.end_selected();
            return Update::one(c);
        }
        Update::none()
    }

    fn app_click(&mut self, app: App, x: u16, y: u16) -> Update {
        match app {
            App::Files => self.files_app_click(x, y),
            App::Monitor => self.monitor_app_click(x, y),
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
            App::Photos => {
                let mut i = 0usize;
                while i < 6 {
                    if rect_contains(self.photos_tile_rect(i), x, y) {
                        if self.photo_sel != i as u8 {
                            self.photo_sel = i as u8;
                            return Update::one(self.content_rect(app));
                        }
                        return Update::none();
                    }
                    i += 1;
                }
                Update::none()
            }
            _ => Update::none(),
        }
    }

    fn settings_click(&mut self, x: u16, y: u16) -> Update {
        let c = self.content_rect(App::Settings);
        let mut i = 0usize;
        while i < SETTINGS_NAV.len() {
            if rect_contains(self.settings_tab_rect(i), x, y) {
                self.settings_tab = i as u8;
                return Update::one(c);
            }
            i += 1;
        }
        let page = SETTINGS_NAV[self.settings_tab as usize].1;
        match page {
            SettingsPage::Overview => {
                if rect_contains(self.settings_overview_toggle_rect(), x, y) {
                    self.settings_overview.file_history = !self.settings_overview.file_history;
                    return Update::one(c);
                }
                if rect_contains(self.settings_overview_backup_btn_rect(), x, y) {
                    let secs = self.uptime_secs.unwrap_or(0);
                    let h = ((secs / 3600) % 24) as u8;
                    let m = ((secs / 60) % 60) as u8;
                    self.settings_overview.backup_now(h, m);
                    return Update::one(c);
                }
                if rect_contains(self.settings_overview_reindex_btn_rect(), x, y) {
                    self.settings_overview.rebuild_index();
                    return Update::one(c);
                }
                Update::none()
            }
            SettingsPage::Display => {
                let mut i = 0usize;
                while i < WALLPAPER_COUNT {
                    if rect_contains(self.settings_swatch_rect(i), x, y) {
                        if self.wallpaper != i as u8 {
                            self.wallpaper = i as u8;
                            return Update::full(self.screen_w, self.screen_h);
                        }
                        return Update::one(c);
                    }
                    i += 1;
                }
                let mut i = 0usize;
                while i < 4 {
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
                self.files.open(FileDir::Documents);
                self.open_app(App::Files)
            }
            2 => self.open_app(App::Terminal),
            3 => {
                self.files.open(FileDir::Trash);
                self.open_app(App::Files)
            }
            4 => {
                self.files.open(FileDir::Projects);
                self.open_app(App::Files)
            }
            5 => self.open_app(App::Editor),
            _ => Update::none(),
        }
    }

    fn run_ctx_action(&mut self, target: i8, icon: u8, idx: usize) -> Update {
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
        if target == CTX_TARGET_ICON {
            return match idx {
                0 => self.open_icon(icon as usize),
                1 => Update::none(),
                2 => Update::none(),
                3 => {
                    self.files.open(FileDir::Trash);
                    self.open_app(App::Files)
                }
                _ => Update::none(),
            };
        }
        // 桌面菜单 9 项：查看 / 排序方式 / 新建文件夹 / 新建文本文档 / 终端 / 整理图标 / 显示设置 / 个性化 / 刷新
        match idx {
            0 => {
                // “查看”：切到下一档图标大小（小→中→大→小）。
                let next = IconSize::from_index((self.icon_size.index() + 1) % 3);
                self.icon_size = next;
                Update::full(self.screen_w, self.screen_h)
            }
            1 => {
                // “排序方式”：按 host-ui 顺序切到下一种排序键。
                let key = SortKey::from_index((self.sort_key.index() + 1) % 4);
                self.sort_key = key;
                self.order = sort_order(key, self.order);
                Update::full(self.screen_w, self.screen_h)
            }
            2 => {
                self.files.open(FileDir::Documents);
                self.files.new_folder();
                self.open_app(App::Files)
            }
            3 => {
                self.files.open(FileDir::Documents);
                self.files.new_text();
                self.open_app(App::Files)
            }
            4 => self.open_app(App::Terminal),
            5 => {
                self.order = DEFAULT_ORDER;
                self.sort_key = SortKey::Name;
                Update::full(self.screen_w, self.screen_h)
            }
            6 => {
                // "显示设置"：跳到显示与外观页（SETTINGS_NAV 里 SettingsPage::Display 固定在下标 1）。
                self.settings_tab = 1;
                self.open_app(App::Settings)
            }
            7 => {
                // "个性化"：同样落在显示与外观页（壁纸/强调色/主题）。
                self.settings_tab = 1;
                self.open_app(App::Settings)
            }
            8 => Update::full(self.screen_w, self.screen_h),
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

/// 把运行秒数写成「运行 HH:MM:SS」；未标定时写「运行 --:--:--」。返回写入字节数。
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

/// 把运行秒数写成任务栏时钟「HH:MM」（小时按 24 取模，未标定写「--:--」）。
pub fn fmt_clock(secs: Option<u32>, out: &mut [u8; 8]) -> usize {
    let Some(s) = secs else {
        out[..5].copy_from_slice(b"--:--");
        return 5;
    };
    let h = (s / 3600) % 24;
    let m = (s / 60) % 60;
    out[0] = b'0' + (h / 10) as u8;
    out[1] = b'0' + (h % 10) as u8;
    out[2] = b':';
    out[3] = b'0' + (m / 10) as u8;
    out[4] = b'0' + (m % 10) as u8;
    5
}
