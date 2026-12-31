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

use core::cell::Cell;

use aui_core::{Anim, Easing, PixelTarget, Point, Px, Rect};
use crate::paint::text_w;

mod apps;
mod editor_menu;
mod editor_save;
pub use editor_save::{EditorSave, EditorSaveError};
mod files_navigation;
pub use files_navigation::{FileNode, FileNodeAction, FileNodeId};
#[cfg(test)]
mod tests_files_access;
#[cfg(test)]
mod tests_files_navigation;
mod paint;
pub use paint::taskbar::{GlassStats, TaskbarCache};
pub mod settings_access;
mod settings_actions;
mod settings_dropdown;
mod settings_input;
mod settings_layout;
mod settings_search;
#[cfg(test)]
mod tests_settings_access;
#[cfg(test)]
mod tests_editor_ime;
#[cfg(test)]
mod tests_editor_save;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_monitor_cards;
#[cfg(test)]
mod tests_monitor_curves;
#[cfg(test)]
mod tests_monitor_live;
#[cfg(test)]
mod tests_monitor_perf;
#[cfg(test)]
mod tests_apple_ui;
#[cfg(all(test, feature = "store"))]
mod tests_store;
#[cfg(all(test, feature = "calendar"))]
mod tests_calendar;
#[cfg(all(test, feature = "qalc"))]
mod tests_qalc;
#[cfg(all(test, feature = "security", feature = "store"))]
mod tests_security;
#[cfg(all(test, feature = "music"))]
mod tests_music;

pub use apps::{
    cmp_icons, sort_order, write_hms, EditorCli, EditorCliTabs, editor_cli_tab_title, EditorFileInfo, EditorPageRequest, EditorState, FileDir, FileEntry,
    ED_CLI_TABS,
    FilesState,
    FilesAction, FS_ACTION_NAME_CAP,
    FsSnapshot, FsSnapshotDir, IconMeta, OpenFileRequest,
    IconSize, MonitorState, OpenTarget, PhotoMeta, PhotosState, SortKey, TermRequest, TermState, TermTabs, DEFAULT_ORDER,
    ED_BUF, FILE_DIRS, PHOTO_COUNT, PHOTOS, PHOTO_ZOOM_MAX, PHOTO_ZOOM_MIN, PHOTO_ZOOM_ONE,
    FK_AUDIO, FK_BIN, FK_CODE, FK_DIR, FK_DOC, FK_IMAGE, FK_TEXT, FS_MENU_NORMAL_H,
    FS_MENU_NORMAL_LABELS, FS_MENU_TRASH_H, FS_MENU_TRASH_LABELS, FS_MENU_W, FS_MORE_H,
    FS_MORE_LABELS, FS_MORE_W, FS_SORT_DATE, FS_SORT_NAME, FS_SORT_SIZE, ICONS, ICON_COUNT,
    MON_CORES, MON_DAYS, MON_HIST, MON_NAME_CAP, MON_PRIO_LABELS, MON_IO_LABELS, MON_MEM_LABELS, MON_SORT_CPU, MON_SORT_MEM, MON_SORT_NAME,
    MON_SORT_PID, MON_TAB_CONNS, MON_TAB_COUNT, MON_TAB_HIST, MON_TAB_LABELS, MON_TAB_PERF, MON_TAB_PROCS,
    MON_TAB_SERVICES, MON_TAB_STARTUP, MON_TAB_COMPONENTS, MON_TAB_SETTINGS, MON_TAB_ABOUT, MON_TASKS,
    MonitorAction, MonTask, PATH_CAP, ConnRow, ConnSnapshot, MON_CONN_CAP,
    PerfSnapshot, ServiceSnapshot, StartupSnapshot, HistorySnapshot, HistoryRow, HISTORY_ROW_EMPTY,
    LIVE_PERF_COUNT, LIVE_SERVICES, LIVE_SVC_COUNT, LIVE_STARTUPS, LIVE_STARTUP_COUNT,
    COMP_CATS, COMP_CAT_COUNT, COMP_CAT_NAMES, COMP_CHECK_LABELS, SET_CATS, SET_CAT_COUNT, SET_CAT_NAMES,
    MOCK_DEVICES, MOCK_DEV_COUNT, MOCK_DEV_HIST, MOCK_TEMP_HIST, MOCK_CPU_POWER_W, MOCK_DISK_MBS_HIST,
    MOCK_LATEST_PROCS, MOCK_LATEST_COUNT, CFG_TOGGLE, CFG_CYCLE, CFG_BUTTON,
    CFG_VALUE, CFG_CHECKS, CfgRow, service_start_label,
    MOCK_CONNS, MOCK_CONN_COUNT, MOCK_DAY_CPU, MOCK_DAY_DISK, MOCK_DAY_MEM, MOCK_DAY_TASKS, MOCK_GPU_HIST,
    MOCK_NET_HIST, MOCK_SERVICES, MOCK_STARTUP, MOCK_STARTUP_COUNT, MOCK_STARTUP_IMPACT, MOCK_SVC_COUNT,
    MockConn, MockService, MockStartup, day_label, fmt_affinity, fmt_u32, mock_device_hist, mock_net_tenths_mbps,
    TF_CURRENT, TF_IDLE, TF_PROTECTED, TF_RESIDENT, TK_KERNEL, TK_USER, TS_BLOCKED, TS_DONE,
    TS_FREE, TS_RUNNABLE, TS_RUNNING, TaskSnapshot,
    AccessState, AccountState, AppsState, ApplistState, DisplayState, EnvState, FirewallState,
    NetworkState, OverviewState, PoolState, PowerState, SettingsGroup, SettingsPage, SettingsSub,
    SettingsUi, SoundState, StorageInfo, StorageState, SystemInfo, SystemState, TimeState, TroubleState,
    UpdatesState, InputState, UsersState, VpnState, WifiState, SETTINGS_NAV, permille_to_percent,
    TERM_BUF, TERM_INPUT_MAX, TERM_LINE_BYTES, TERM_PROMPT_MAX, TERM_TABS,
    TODO_INIT,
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
pub(crate) const T_BG0: u32 = 0x07_0A_11;
pub(crate) const T_BG1: u32 = 0x0E_12_1A;
pub(crate) const T_BG2: u32 = 0x12_17_22;
pub(crate) const T_BG3: u32 = 0x1B_22_30;
pub(crate) const T_LINE: u32 = 0x23_2A_38;
pub(crate) const T_LINE_FOCUS: u32 = 0x3D_5A_FE;
pub(crate) const T_CARD: u32 = 0x17_1D_29;
pub(crate) const T_DIVIDER: u32 = 0x2B_34_46;
pub(crate) const T_BTN: u32 = 0x23_2B_3A;
pub(crate) const T_BTN_HOVER: u32 = 0x2C_35_47;
pub(crate) const T_TX: u32 = 0xED_F1_F8;
// ADR-846（Apple HIG）：二级/三级文字在 BG2/CARD/TILE/BTN/BTN_HOVER 全表面 ≥ 4.5:1。
// TX2 提亮到 #AEB9CC、TX3 提到 #96A1B3，在 BTN_HOVER 上分别 6.22 / 4.71:1，且保留两级差。
pub(crate) const T_TX2: u32 = 0xAE_B9_CC;
pub(crate) const T_TX3: u32 = 0x96_A1_B3;
pub(crate) const T_WARN: u32 = 0xF5_A5_24;
pub(crate) const T_GLASS_INK: u32 = 0xFF_FF_FF;
pub(crate) const T_TERM_BG: u32 = 0xFF_FF_FF;

/// 强调色 24 位值（Windows 11 深色默认蓝及同系 Fluent 强调色）。
pub const ACCENTS: [u32; 4] = [0x3D_5A_FE, 0x60_A5_FA, 0xF5_A5_24, 0xA7_8B_FA];
/// 强调色名称（设置 → 外观）。
pub const ACCENT_NAMES: [&str; 4] = ["默认蓝", "天蓝", "琥珀", "紫"];
/// 强调色按下/悬停深色（默认蓝用更深的 #2F49D8，保证白字 ≥ 4.5:1）。
pub const ACCENT_DARKS: [u32; 4] = [0x2F_49_D8, 0x4F_B6_E8, 0xE0_9E_00, 0x95_70_E0];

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

/// 强调底上的文字/图标色（ADR-846）：默认蓝配白字，其余亮强调色配近黑字。
/// 四组在强调底（含 `ACCENT_DARKS`）上均 ≥ 4.5:1。
pub const fn on_accent(accent: u8) -> u32 {
    if (accent as usize) % 4 == 0 {
        rgb(0xFF_FF_FF)
    } else {
        rgb(0x0A_0A_0A)
    }
}

/// 深色表面上的强调色文字/图标色（ADR-846：`accent_ink`，24 位）。
/// 默认蓝 #3D5AFE 作为小字在 CARD/BTN_HOVER 上只有 2.8–3.5:1，提亮为 #91AAFF；
/// 其余三档原色在全部深色表面 ≥ 4.5:1，保持不变。
pub const fn accent_ink(accent: u8) -> u32 {
    const ACCENT_INKS: [u32; 4] = [0x91_AA_FF, 0x60_A5_FA, 0xF5_A5_24, 0xA7_8B_FA];
    ACCENT_INKS[(accent as usize) % 4]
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
/// Windows 单条任务栏模式高度（host-ui `taskbar-style == 1 ? 48px : 36px`）。
pub const WINDOWS_BAR_H: u16 = 48;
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
/// Windows 单条任务栏中央按钮数：启动台 + 文件/终端/监视器/浏览器/编辑/图片/设置。
pub(crate) const WIN_TASK_SLOTS: usize = 8;
/// 窗口标题栏高度（host-ui `Theme.titlebar-h` = 38px）。
pub const WINDOW_TITLEBAR_H: u16 = 38;
/// 窗口圆角（host-ui `Theme.radius-window` = 12px）。
pub const WINDOW_RADIUS: u16 = 12;
/// 窗口边缘可拖拽调整大小的命中宽度（窗口内侧 6px，四角同时命中两条边）。
pub const WINDOW_RESIZE_HIT: u16 = 6;
/// 拖拽边掩码：左/右/上/下。
pub(crate) const RESIZE_LEFT: u8 = 1;
pub(crate) const RESIZE_RIGHT: u8 = 2;
pub(crate) const RESIZE_TOP: u8 = 4;
pub(crate) const RESIZE_BOTTOM: u8 = 8;
/// host-ui `window-button-style = 1`（右上三键）的单个按钮宽。
pub const CAPTION_W: u16 = 34;
/// host-ui `window-button-style = 1`（右上三键）的单个按钮高。
pub const CAPTION_H: u16 = 26;
/// host-ui `WindowDot` 圆点直径（默认左上红黄绿三点）。
pub const WINDOW_DOT: u16 = 12;
/// 左上三点之间的步长（12px 点 + 8px 间隙）。
pub const WINDOW_DOT_PITCH: u16 = 20;
/// 左上圆点命中区宽（ADR-846，Apple HIG 桌面控件最小 20×20；视觉圆点仍 12px）。
pub(crate) const WINDOW_DOT_HIT_W: u16 = 20;
/// 左上圆点命中区高（不改变 38px 标题栏内的视觉位置）。
pub(crate) const WINDOW_DOT_HIT_H: u16 = 24;
/// 左上第一个圆点离窗口左边缘的距离。
pub const WINDOW_DOT_LEFT: u16 = 12;
/// 左上三点区总宽：首点左距 12 + 三点（12×3）+ 点间隙（8×2）+ 末点右侧间距 8 = 72。
/// 标准窗口以此作为三点悬停区宽度；终端 tab 栏与编辑器菜单栏也用这个宽度，保证左右间隙一致。
pub const WINDOW_DOT_AREA: u16 = WINDOW_DOT_LEFT + 2 * WINDOW_DOT_PITCH + WINDOW_DOT + 8;
/// 终端 tab 栏高度（px）：位于窗口内区顶部，与窗口控制圆点同一行（ADR-821 / ADR-827）。
pub const TERM_TAB_H: u16 = 34;
/// 终端/编辑器第一个圆点离内容区左缘的距离（圆点左端）。
/// 内容区相对窗口外框内缩 1px，因此视觉上首点左缘离窗口外缘 1+11=12px，与设置等标题栏窗口的 `WINDOW_DOT_LEFT` 一致。
/// 圆点直径与步长直接复用标题栏 `WINDOW_DOT` / `WINDOW_DOT_PITCH`，与设置等窗口一致。
pub const TERM_TAB_DOT_LEFT: u16 = WINDOW_DOT_LEFT - 1;
/// 终端 tab 槽起点离 tab 栏左缘的距离：内容区左缘内缩 1px，三点区总宽与设置窗口同为 `WINDOW_DOT_AREA`（72px）。
pub const TERM_TAB_LEFT: u16 = WINDOW_DOT_AREA - 1;
/// 终端单个 tab 槽宽上限（px）；tab 少时不把整条栏铺满。
const TERM_TAB_MAX_SLOT: u16 = 160;
/// 终端 `+` 新建按钮的宽度（px）。
const TERM_TAB_PLUS_W: u16 = 28;
/// 终端 `+` 新建按钮命中/悬停框宽度（px）；保留原 26px 横向命中宽度与中心位置。
pub(crate) const TERM_NEW_TAB_BTN_W: u16 = 26;
/// 终端 `+` 新建按钮命中/悬停框高度（px）；24px 居中后顶缘与 tab 顶缘（strip.y+5）齐平，不再超出 tab 顶部。
pub(crate) const TERM_NEW_TAB_BTN_H: u16 = 24;
/// 终端 tab 左侧 Terminal 图标框距 tab 左缘的缩进（px）；12px 框内 24 网格外框再内缩 1px，视觉留白约 8px。
pub(crate) const TERM_TAB_ICON_INSET: u16 = 8;
/// 终端 tab 图标框右缘到标题起点的间隙（px）。
pub(crate) const TERM_TAB_ICON_GAP: u16 = 4;
/// 终端 tab 关闭 `×` 命中/悬停框边长（px）；18×18 给悬停背景留出足够面积，9px 字形居中绘制不变。
pub(crate) const TERM_TAB_CLOSE_HOVER: u16 = 18;
/// 终端 tab 关闭 `×` 悬停背景圆角（px）。
pub(crate) const TERM_TAB_CLOSE_RADIUS: u16 = 6;
/// 终端 tab 关闭 `×` 命中/悬停框右缘距 tab 右缘的间隙（px）；18×18 框内 9px 字形居中，视觉留白仍约 8px。
pub(crate) const TERM_TAB_CLOSE_RIGHT: u16 = 2;
/// 终端 tab 标题裁剪右界到关闭 `×` 命中框左缘的间隙（px），避免省略号贴到 `×`。
pub(crate) const TERM_TAB_TITLE_CLOSE_GAP: u16 = 2;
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
/// 桌面右键菜单高（9 行 + 3 条分隔 + 上下 6px 内边距）。
pub const CTX_H: u16 = 292;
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
/// 桌面图标拖动重叠时，Windows 风格「用 <目标程序> 打开」提示文案。
pub(crate) fn icon_open_with_label(target: usize) -> &'static str {
    match target {
        0 => "用 此电脑 打开",
        1 => "用 文档 打开",
        2 => "用 终端 打开",
        3 => "用 回收站 打开",
        4 => "用 项目资料 打开",
        5 => "用 待办.txt 打开",
        _ => "",
    }
}

/// 桌面图标拖动阈值（像素；按住移动超过该值才进入自由拖动，避免点击抖动误移动）。
pub const ICON_DRAG_SLOP: u16 = 4;
/// 拖动图标落在两个上下相邻图标之间时，纵向吸附到间隙插入位的半高（像素）。
pub(crate) const ICON_INSERT_GAP_HALF: u16 = 10;
/// 文件管理器侧栏宽。
pub const FILES_SIDEBAR_W: u16 = 240;
/// 设置页侧栏宽。
pub const SETTINGS_SIDEBAR_W: u16 = 268;
/// 应用总数。
pub const APP_COUNT: usize = 13;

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

/// 限制 [`PixelTarget`] 的绘制和读回范围，保留内层坐标系。
pub struct ClipTarget<'a, T: PixelTarget> {
    inner: &'a mut T,
    clip: Rect,
}

impl<'a, T: PixelTarget> ClipTarget<'a, T> {
    /// 用 `clip` 裁剪 `inner`。
    pub fn new(inner: &'a mut T, clip: Rect) -> Self {
        ClipTarget { inner, clip }
    }

    fn clipped(&self, y: u16, x0: u16, x1: u16) -> Option<(u16, u16)> {
        let p = self.clip.origin;
        if y < p.y.0 || y >= p.y.add(self.clip.h).0 {
            return None;
        }
        let a = x0.max(p.x.0);
        let b = x1.min(p.x.add(self.clip.w).0);
        (a < b).then_some((a, b))
    }
}

impl<T: PixelTarget> PixelTarget for ClipTarget<'_, T> {
    fn size(&self) -> (Px, Px) {
        self.inner.size()
    }

    fn writable_span(&self, y: u16, x0: u16, x1: u16) -> Option<(u16, u16)> {
        let (a, b) = self.clipped(y, x0, x1)?;
        self.inner.writable_span(y, a, b)
    }

    fn read_pixel(&self, x: u16, y: u16) -> Option<u32> {
        self.clipped(y, x, x.saturating_add(1))?;
        self.inner.read_pixel(x, y)
    }

    fn fill_span(&mut self, y: u16, x0: u16, x1: u16, rgba: u32) {
        if let Some((a, b)) = self.clipped(y, x0, x1) {
            self.inner.fill_span(y, a, b, rgba);
        }
    }

    fn blend_span(&mut self, y: u16, x0: u16, x1: u16, argb: u32) {
        if let Some((a, b)) = self.clipped(y, x0, x1) {
            self.inner.blend_span(y, a, b, argb);
        }
    }

    fn blit_span(&mut self, y: u16, x0: u16, x1: u16, src: &aui_core::Image<'_>, src_y: u16) {
        let Some((a, b)) = self.clipped(y, x0, x1) else {
            return;
        };
        // 只借用指定源行。左裁多少列，源起点就前进多少列，不能跨到下一行。
        let Some(pixels) = src.row(src_y).and_then(|row| row.get(usize::from(a - x0)..)) else {
            return;
        };
        let width = (b - a).min(pixels.len() as u16);
        if width != 0 {
            let row = aui_core::Image { width, height: 1, stride: usize::from(width), pixels };
            self.inner.blit_span(y, a, a + width, &row, 0);
        }
    }
}

// ---------------------------------------------------------------------------
// 应用与窗口
// ---------------------------------------------------------------------------

#[cfg(all(feature = "security", feature = "store"))]
const SECURITY_APP_NAME: &str = "安全中心";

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
    /// 软件中心（独立可选应用包 `aui-store`，ADR-862）。
    Store = 9,
    /// 日历（独立可选应用包 `aui-calendar`，ADR-863）。
    Calendar = 10,
    /// 音乐（独立可选应用包 `aui-music`，ADR-870）。
    Music = 11,
    /// 安全中心（独立可选应用包 `aui-security`，ADR-881；可由软件中心运行期卸载/重装）。
    Security = 12,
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
        App::Store,
        App::Calendar,
        App::Music,
        App::Security,
    ];

    /// 0..10 下标。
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
            9 => Some(App::Store),
            10 => Some(App::Calendar),
            11 => Some(App::Music),
            12 => Some(App::Security),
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
            App::Store => "软件中心",
            App::Calendar => "日历",
            App::Music => "音乐",
            App::Security => "安全中心",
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
/// 右键对象是文本编辑器正文（openidea 风格编辑上下文菜单）。
pub const CTX_TARGET_EDITOR: i8 = -3;

/// 桌面菜单「查看」二级子菜单编号（7/8 与监视器 `MON_SUB_*` 1..=6 不冲突）。
pub(crate) const DESK_SUB_VIEW: u8 = 7;
/// 桌面菜单「排序方式」二级子菜单编号。
pub(crate) const DESK_SUB_SORT: u8 = 8;
/// 桌面菜单「查看」子项：图标大小（小 / 中 / 大）+ 自动排列 / 网格对齐 / 显示桌面图标。
pub(crate) const DESK_SUB_VIEW_LABELS: [&str; 6] = [
    "小图标",
    "中等图标",
    "大图标",
    "自动排列图标",
    "将图标与网格对齐",
    "显示桌面图标",
];
/// 桌面菜单「查看」子菜单分隔条：图标大小三档与三个开关之间。
pub(crate) const DESK_SUB_VIEW_SEPS: [usize; 1] = [2];
/// 桌面菜单「排序方式」子项：排序键（与 `SortKey::ALL` 同序）。
pub(crate) const DESK_SUB_SORT_LABELS: [&str; 4] = ["名称", "大小", "类型", "修改时间"];
/// 桌面菜单分隔条挂靠的主项下标：刷新之后、新建文本文档之后、终端之后。
pub(crate) const DESKTOP_CTX_SEPS: [usize; 3] = [2, 4, 5];

/// 编辑器右键菜单宽度。
pub(crate) const ED_CTX_W: u16 = 236;
/// 编辑器右键菜单高度（12 行 + 4 条分隔 + 上下 6px 内边距）。
pub(crate) const ED_CTX_H: u16 = 384;
/// 编辑器右键菜单标签（无 Git/LSP/重构等未实现项）。
pub(crate) const ED_CTX_LABELS: [&str; 12] = [
    "撤销",
    "重做",
    "剪切",
    "复制",
    "粘贴",
    "全选",
    "查找",
    "替换",
    "复制行",
    "删除行",
    "上移行",
    "下移行",
];
/// 编辑器右键菜单右侧快捷键提示。
pub(crate) const ED_CTX_SHORTCUTS: [&str; 12] = [
    "Ctrl+Z",
    "Ctrl+Y",
    "Ctrl+X",
    "Ctrl+C",
    "Ctrl+V",
    "Ctrl+A",
    "Ctrl+F",
    "Ctrl+H",
    "Ctrl+D",
    "",
    "Ctrl+Up",
    "Ctrl+Down",
];
/// 编辑器菜单在这些行后画分隔线。
const ED_CTX_SEPS: [usize; 4] = [1, 4, 5, 7];

/// 右键对象是编辑器标签页（独立的标签页菜单，不复用正文菜单）。
pub const CTX_TARGET_EDITOR_TAB: i8 = -5;
/// 编辑器标签页右键菜单宽度（左侧图标列 + 标签 + 右侧快捷键）。
pub(crate) const ED_TAB_CTX_W: u16 = 264;
/// 标签页右键菜单高度（13 行 + 4 条分隔 + 上下 6px 内边距）。
pub(crate) const ED_TAB_CTX_H: u16 = 412;
/// 标签页右键菜单标签（对齐 openidea 标签菜单；单一标签下部分项按 IDE 惯例灰显）。
pub(crate) const ED_TAB_CTX_LABELS: [&str; 13] = [
    "关闭",
    "关闭其他标签页",
    "关闭所有标签页",
    "关闭未修改的标签页",
    "关闭左侧标签页",
    "关闭右侧标签页",
    "复制路径",
    "在文件管理器中显示",
    "向右拆分",
    "向下拆分",
    "固定标签页",
    "重新打开关闭的标签页",
    "重命名文件...",
];
/// 标签页右键菜单右侧快捷键提示。
pub(crate) const ED_TAB_CTX_SHORTCUTS: [&str; 13] = [
    "Ctrl+F4",
    "",
    "",
    "",
    "",
    "",
    "",
    "",
    "",
    "",
    "",
    "",
    "Shift+F6",
];
/// 标签页菜单在这些行后画分隔线：关闭组 | 路径/定位 | 拆分 | 固定/恢复 | 重命名。
pub(crate) const ED_TAB_CTX_SEPS: [usize; 4] = [5, 7, 9, 11];

/// 右键对象是终端正文（复制/粘贴/全选/清屏/标签页）。
pub const CTX_TARGET_TERMINAL: i8 = -4;
/// 终端右键菜单宽度（左侧标签、右侧快捷键提示）。
pub(crate) const TERM_CTX_W: u16 = 236;
/// 终端右键菜单高度（7 行 + 3 条分隔 + 上下 6px 内边距）。
pub(crate) const TERM_CTX_H: u16 = 235;
/// 终端右键菜单标签。
pub(crate) const TERM_CTX_LABELS: [&str; 7] = [
    "复制",
    "粘贴",
    "全选",
    "清屏",
    "新建标签页",
    "关闭标签页",
    "设置",
];
/// 终端右键菜单右侧快捷键提示（「新建/关闭标签页/设置」暂无键盘快捷键）。
pub(crate) const TERM_CTX_SHORTCUTS: [&str; 7] = ["Ctrl+C", "Ctrl+V", "Ctrl+A", "Ctrl+L", "", "", ""];
/// 终端菜单在这些行后画分隔线：全选 | 清屏 | 标签页 | 设置。
const TERM_CTX_SEPS: [usize; 3] = [2, 3, 5];

/// 终端「设置」弹窗尺寸（在终端窗口内容区居中）与内部布局常量。
pub(crate) const TERM_SET_W: u16 = 420;
pub(crate) const TERM_SET_H: u16 = 236;
const TERM_SET_PAD: u16 = 20;
const TERM_SET_GAP: u16 = 12;
const TERM_SET_CARD_TOP: u16 = 86;
const TERM_SET_CARD_H: u16 = 112;
/// 终端背景主题标签（顺序与 `Desktop.term_theme` 值一致：0 浅色默认，1 深色）。
pub(crate) const TERM_THEME_LABELS: [&str; 2] = ["浅色", "深色（VS Code）"];
/// 终端背景主题说明。
pub(crate) const TERM_THEME_DESCS: [&str; 2] = ["白色背景", "近黑 #1E1E1E"];

/// 右键对象是编辑器底部内嵌终端（对齐 openidea 终端右键菜单，浅色白底+图标+快捷键）。
pub const CTX_TARGET_EDITOR_TERM: i8 = -6;
/// 内嵌终端右键菜单宽度（左侧图标列 + 标签 + 右侧快捷键）。
pub(crate) const ED_TERM_CTX_W: u16 = 260;
/// 内嵌终端右键菜单高度（9 行 + 4 条分隔 + 上下 6px 内边距）。
pub(crate) const ED_TERM_CTX_H: u16 = 300;
/// 内嵌终端右键菜单标签（对齐 openidea：查找/标签页/会话/复制粘贴/全选/清屏/拆分）。
pub(crate) const ED_TERM_CTX_LABELS: [&str; 9] = [
    "在终端中查找",
    "新建终端标签页",
    "关闭会话",
    "复制",
    "粘贴",
    "全选",
    "清空缓冲区",
    "向右拆分",
    "向下拆分",
];
/// 内嵌终端右键菜单右侧快捷键提示。
pub(crate) const ED_TERM_CTX_SHORTCUTS: [&str; 9] = [
    "",
    "Ctrl+Shift+T",
    "",
    "Ctrl+Shift+C",
    "Ctrl+Shift+V",
    "",
    "",
    "",
    "",
];
/// 内嵌终端菜单在这些行后画分隔线：查找 | 标签页/会话 | 复制/粘贴/全选 | 清屏 | 拆分。
const ED_TERM_CTX_SEPS: [usize; 4] = [0, 2, 5, 6];

/// 右键对象是 TODO 代码预览（只读选区：复制 / 全选 / 跳转到源代码）。
pub const CTX_TARGET_EDITOR_TODO: i8 = -11;
/// TODO 预览右键菜单宽度（左侧图标列 + 标签 + 右侧快捷键）。
pub(crate) const ED_TODO_CTX_W: u16 = 232;
/// TODO 预览右键菜单高度（3 行 + 1 条分隔 + 上下 6px 内边距）。
pub(crate) const ED_TODO_CTX_H: u16 = 105;
/// TODO 预览右键菜单标签。
pub(crate) const ED_TODO_CTX_LABELS: [&str; 3] = ["复制", "全选", "跳转到源代码"];
/// TODO 预览右键菜单右侧快捷键提示。
pub(crate) const ED_TODO_CTX_SHORTCUTS: [&str; 3] = ["Ctrl+C", "Ctrl+A", "Enter"];
/// TODO 预览菜单在「全选」后画分隔线：复制/全选 | 跳转到源代码。
const ED_TODO_CTX_SEPS: [usize; 1] = [1];

/// ADR-845：右键对象是任务监视器进程行（Argus 风格进程菜单，带二级子菜单）。
pub const CTX_TARGET_MON_PROC: i8 = -7;
/// ADR-845：右键对象是任务监视器服务行。
pub const CTX_TARGET_MON_SVC: i8 = -8;
/// ADR-845：右键对象是任务监视器启动项行。
pub const CTX_TARGET_MON_START: i8 = -9;
/// ADR-845：右键对象是任务监视器连接行。
pub const CTX_TARGET_MON_CONN: i8 = -10;
/// ADR-855：组件 / 设置页右侧卡片列固定宽度上限（窄布局按可用宽度收缩）。
pub(crate) const MON_CFG_CARD_MAX_W: u16 = 720;
/// ADR-856/857：左侧分类导航宽度（导航项与导航栏同宽）。
pub(crate) const MON_CFG_NAV_W: u16 = 132;
/// ADR-856/857：左侧分类导航右缘到右侧卡片列左缘的固定间隙（不随窗口宽度变化）。
pub(crate) const MON_CFG_NAV_GAP: u16 = 8;
/// 进程右键菜单宽度。
pub(crate) const MON_PROC_CTX_W: u16 = 264;
/// 进程右键菜单高度（13 行 + 5 条分隔 + 上下 6px 内边距）。
pub(crate) const MON_PROC_CTX_H: u16 = 421;
/// 进程右键菜单 13 个主项（动态项在 paint 里替换：结束全部计数 / 暂停-恢复 / 展开-折叠 / 复制“名称”）。
pub(crate) const MON_PROC_CTX_LABELS: [&str; 13] = [
    "结束全部进程",
    "设置优先级",
    "I/O 优先级",
    "内存优先级",
    "效率模式",
    "暂停进程",
    "添加规则",
    "观察进程",
    "展开",
    "打开文件位置",
    "复制",
    "复制名称",
    "详细信息",
];
/// 进程右键菜单右侧快捷键（仅「删除」「回车」有提示）。
pub(crate) const MON_PROC_CTX_SHORTCUTS: [&str; 13] = [
    "Del", "", "", "", "", "", "", "", "", "", "", "", "Enter",
];
/// 进程菜单在这些行后画分隔线：结束 | 优先级组 | 规则/观察 | 展开/打开位置 | 复制组。
pub(crate) const MON_PROC_CTX_SEPS: [usize; 5] = [0, 5, 7, 9, 11];
/// 进程菜单二级子菜单编号（`CtxMenu::sub`）：0 = 无。
pub(crate) const MON_SUB_PRIO: u8 = 1;
/// I/O 优先级子菜单。
pub(crate) const MON_SUB_IO: u8 = 2;
/// 内存优先级子菜单。
pub(crate) const MON_SUB_MEM: u8 = 3;
/// 添加规则子菜单。
pub(crate) const MON_SUB_RULE: u8 = 4;
/// 观察进程子菜单。
pub(crate) const MON_SUB_WATCH: u8 = 5;
/// 复制子菜单。
pub(crate) const MON_SUB_COPY: u8 = 6;
/// 设置优先级子菜单标签（高→低；值见 `MON_SUB_PRIO_VALS`）。
pub(crate) const MON_SUB_PRIO_LABELS: [&str; 4] = ["实时", "高", "中", "低"];
/// 设置优先级子菜单对应的 `MON_PRIO_*` 值。
pub(crate) const MON_SUB_PRIO_VALS: [u8; 4] = [3, 2, 1, 0];
/// I/O 优先级子菜单标签（高→低）。
pub(crate) const MON_SUB_IO_LABELS: [&str; 4] = ["极高", "高", "正常", "低"];
/// I/O 优先级子菜单值（0..=3）。
pub(crate) const MON_SUB_IO_VALS: [u8; 4] = [3, 2, 1, 0];
/// 内存优先级子菜单标签（高→低）。
pub(crate) const MON_SUB_MEM_LABELS: [&str; 4] = ["非常高", "高", "中", "低"];
/// 内存优先级子菜单值（0..=3）。
pub(crate) const MON_SUB_MEM_VALS: [u8; 4] = [3, 2, 1, 0];
/// 添加规则子菜单标签（前两项是开关，第 3 项清除）。
pub(crate) const MON_SUB_RULE_LABELS: [&str; 3] = [
    "CPU 高于 80% 时提醒",
    "内存高于 256 MB 时提醒",
    "清除全部规则",
];
/// 观察进程子菜单标签。
pub(crate) const MON_SUB_WATCH_LABELS: [&str; 2] = ["开始观察", "取消观察"];
/// 复制子菜单标签。
pub(crate) const MON_SUB_COPY_LABELS: [&str; 3] = ["复制 PID", "复制名称", "复制路径"];
/// 服务行右键菜单宽度。
pub(crate) const MON_SVC_CTX_W: u16 = 196;
/// 服务行右键菜单高度（3 行 + 上下 6px）。
pub(crate) const MON_SVC_CTX_H: u16 = 96;
/// 服务行右键菜单标签。
pub(crate) const MON_SVC_CTX_LABELS: [&str; 3] = ["启动 / 停止服务", "重新启动服务", "复制服务名称"];
/// 启动项右键菜单宽度。
pub(crate) const MON_START_CTX_W: u16 = 196;
/// 启动项右键菜单高度（2 行 + 上下 6px）。
pub(crate) const MON_START_CTX_H: u16 = 68;
/// 启动项右键菜单标签。
pub(crate) const MON_START_CTX_LABELS: [&str; 2] = ["启用 / 禁用启动项", "复制命令"];
/// 连接行右键菜单宽度。
pub(crate) const MON_CONN_CTX_W: u16 = 188;
/// 连接行右键菜单高度（4 行 + 上下 6px）。
pub(crate) const MON_CONN_CTX_H: u16 = 124;
/// 连接行右键菜单标签。
pub(crate) const MON_CONN_CTX_LABELS: [&str; 4] = ["结束所属进程", "断开此连接", "复制本地地址", "复制远程地址"];

/// 内嵌终端标签页几何：20px 高 tab、4px 间隔、8px 左内边距、16px 关闭热区与 4px 右内边距；
/// 右侧「+」按钮 20×20。宽度随标题文本变化（`Local 2` 比 `Local` 宽）。
pub(crate) const ED_CLI_TAB_H: u16 = 20;
pub(crate) const ED_CLI_TAB_GAP: u16 = 4;
pub(crate) const ED_CLI_TAB_CLOSE: u16 = 16;
pub(crate) const ED_CLI_TAB_PAD_L: u16 = 8;
pub(crate) const ED_CLI_TAB_PAD_R: u16 = 4;
pub(crate) const ED_CLI_PLUS: u16 = 20;

/// 左侧活动栏图标数量与顺序（顶部 Project / Structure，底部 Terminal / TODO）。
pub(crate) const ED_RAIL_COUNT: usize = 4;
/// TODO 工具窗页签标签（与设计图一致：Project / Current File / Scope Based / Changes）。
pub(crate) const ED_TODO_TABS: [&str; 4] = ["Project", "Current File", "Scope Based", "Changes"];
/// TODO 工具窗页签宽度（活动胶囊需为标签、计数与关闭字形留出足够内边距）。
pub(crate) const ED_TODO_TAB_W: [u16; 4] = [120, 132, 124, 96];
/// TODO 页签行起点偏移、页签间距与 header 高度。
pub(crate) const ED_TODO_TABS_X: u16 = 76;
pub(crate) const ED_TODO_TAB_GAP: u16 = 6;
pub(crate) const ED_TODO_HEADER_H: u16 = 42;
/// TODO 左侧竖向工具条宽与工具按钮数量（上一条/下一条/折叠/跳转/刷新）。
pub(crate) const ED_TODO_RAIL_W: u16 = 32;
pub(crate) const ED_TODO_TOOLS: usize = 5;
/// TODO 列表分组行高、条目行高、条目起始偏移与预览代码行高（固定零堆布局）。
pub(crate) const ED_TODO_GROUP_H: u16 = 28;
pub(crate) const ED_TODO_ITEM_H: u16 = 24;
pub(crate) const ED_TODO_ITEM_TOP: u16 = 38;
pub(crate) const ED_TODO_PREV_ROW_H: u16 = 20;
pub(crate) const ED_TODO_PREV_TOP: u16 = 6;
/// Structure / TODO 扫描缓冲容量（固定栈数组，零堆）。
pub(crate) const ED_OUTLINE_MAX: usize = 48;
pub(crate) const ED_TODO_MAX: usize = 64;
/// TODO 左右分栏的最小宽度（Apple HIG Split Views：拖动分隔线时两侧都保留可用空间）。
pub(crate) const ED_TODO_LIST_MIN: u16 = 120;
pub(crate) const ED_TODO_PREVIEW_MIN: u16 = 160;
/// TODO 中间分隔线的命中宽度：1px 发丝线居中，左右各 3px 拖动热区，共 8px。
pub(crate) const ED_TODO_SPLIT_HIT: u16 = 8;

/// 从一行源码/文本里识别可显示在 Structure 里的符号；返回符号名与种类。
pub(crate) fn outline_symbol(line: &str) -> Option<(&str, &'static str)> {
    let t = line.trim();
    if t.is_empty() {
        return None;
    }
    // Markdown 标题：`#` 后必须有空白，避免把 `#include` 当成标题。
    if t.starts_with('#') {
        let hashes = t.bytes().take_while(|&b| b == b'#').count();
        if (1..=6).contains(&hashes) {
            let after = &t[hashes..];
            let ws = after.as_bytes().first().copied();
            if ws == Some(b' ') || ws == Some(b'\t') {
                let name = after.trim_start();
                if !name.is_empty() {
                    return Some((name, "标题"));
                }
            }
        }
        return None;
    }
    // 跳过声明前的可见性/修饰符（不吞掉 const/static 这类本身是符号关键字的修饰）。
    let mut s = t;
    loop {
        let Some(sp) = s.find(|c: char| c.is_whitespace()) else {
            break;
        };
        let tok = &s[..sp];
        if tok == "pub"
            || tok.starts_with("pub(")
            || tok == "async"
            // 拆开拼写：check-unsafe 按源码文本扫描，关键字字面量会被误算成一处 unsafe。
            || tok == concat!("unsa", "fe")
            || tok == "export"
            || tok == "public"
            || tok == "private"
            || tok == "protected"
            || tok == "default"
        {
            s = s[sp..].trim_start();
        } else {
            break;
        }
    }
    const KWS: [(&str, &str); 13] = [
        ("fn ", "fn"),
        ("struct ", "struct"),
        ("enum ", "enum"),
        ("trait ", "trait"),
        ("impl ", "impl"),
        ("mod ", "mod"),
        ("type ", "type"),
        ("const ", "const"),
        ("static ", "static"),
        ("class ", "class"),
        ("interface ", "interface"),
        ("function ", "函数"),
        ("def ", "函数"),
    ];
    for (prefix, kind) in KWS {
        if let Some(rest) = s.strip_prefix(prefix) {
            let rest = rest.trim_start();
            let end = rest
                .char_indices()
                .find(|(_, c)| !(c.is_alphanumeric() || *c == '_' || *c == '$'))
                .map(|(i, _)| i)
                .unwrap_or(rest.len());
            if end > 0 {
                return Some((&rest[..end], kind));
            }
        }
    }
    None
}

/// 识别 TODO / FIXME / 待办 标记；返回 `(行内字节位置, 标记及冒号字节长度, 标记种类)`。
pub(crate) fn todo_marker_span(line: &str) -> Option<(usize, usize, &'static str)> {
    fn ascii_marker(line: &str, m: &'static str) -> Option<(usize, usize, &'static str)> {
        let mut from = 0usize;
        while let Some(rel) = line[from..].find(m) {
            let pos = from + rel;
            let before_bad = line[..pos]
                .chars()
                .next_back()
                .map(|c| c.is_ascii_alphanumeric() || c == '_')
                .unwrap_or(false);
            let after = pos + m.len();
            let after_bad = line[after..]
                .chars()
                .next()
                .map(|c| c.is_ascii_alphanumeric() || c == '_')
                .unwrap_or(false);
            if !before_bad && !after_bad {
                let mut tag_len = m.len();
                if let Some(c) = line[after..].chars().next() {
                    if c == ':' || c == '：' {
                        tag_len += c.len_utf8();
                    }
                }
                return Some((pos, tag_len, m));
            }
            from = after;
        }
        None
    }
    if let Some(hit) = ascii_marker(line, "TODO") {
        return Some(hit);
    }
    if let Some(hit) = ascii_marker(line, "FIXME") {
        return Some(hit);
    }
    for m in ["待办:", "待办："] {
        if let Some(pos) = line.find(m) {
            return Some((pos, m.len(), "待办"));
        }
    }
    None
}

/// 预览区双击选词的字符分类：空白 / 词（字母数字与下划线）/ 标点。
fn editor_todo_char_cat(c: char) -> u8 {
    if c.is_whitespace() {
        0
    } else if c.is_alphanumeric() || c == '_' {
        1
    } else {
        2
    }
}

impl Desktop {
    /// 文档字节偏移所在行号（0 基），供预览选区/三击选行使用。
    fn editor_todo_line_at(&self, pos: usize) -> usize {
        let p = pos.min(self.editor.byte_len());
        let mut line = 0usize;
        for &b in &self.editor.text().as_bytes()[..p] {
            if b == b'\n' {
                line += 1;
            }
        }
        line
    }
}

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
    /// 二级子菜单编号（0=无；任务监视器 1..=6 见 `MON_SUB_*`；桌面 7/8 见 `DESK_SUB_*`）。
    pub sub: u8,
}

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
        #[cfg(feature = "qalc")]
        7 => Some(App::Calculator),
        #[cfg(feature = "store")]
        13 => Some(App::Store),
        #[cfg(feature = "security")]
        14 => Some(App::Security),
        #[cfg(feature = "calendar")]
        8 => Some(App::Calendar),
        #[cfg(feature = "music")]
        9 => Some(App::Music),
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

/// 鼠标指针形状（ADR-822）：普通箭头、手形、四向拉伸箭头。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CursorKind {
    Arrow,
    Hand,
    ResizeH,
    ResizeV,
    ResizeNwse,
    ResizeNesw,
}

use CursorKind as CursorShape;

fn cursor_shape_for_edges(edges: u8) -> CursorShape {
    let l = edges & RESIZE_LEFT != 0;
    let r = edges & RESIZE_RIGHT != 0;
    let t = edges & RESIZE_TOP != 0;
    let b = edges & RESIZE_BOTTOM != 0;
    match (l, r, t, b) {
        (true, _, true, _) | (_, true, _, true) => CursorShape::ResizeNwse,
        (_, true, true, _) | (true, _, _, true) => CursorShape::ResizeNesw,
        (true, _, _, _) | (_, true, _, _) => CursorShape::ResizeH,
        (_, _, true, _) | (_, _, _, true) => CursorShape::ResizeV,
        _ => CursorShape::Arrow,
    }
}

// ---------------------------------------------------------------------------
// Desktop
// ---------------------------------------------------------------------------

/// Project 树展平后的单行（零堆固定容量）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct EdTreeRow {
    pub slot: u8,
    pub entry_idx: u8,
    pub depth: u8,
    pub has_children: bool,
    pub collapsed: bool,
}

impl EdTreeRow {
    const EMPTY: Self = Self {
        slot: 0,
        entry_idx: 0,
        depth: 0,
        has_children: false,
        collapsed: false,
    };
}

/// Project 树最多展平的行数（面板内可见约 22 行）。
pub(crate) const ED_TREE_MAX_ROWS: usize = 32;

/// Maven 工具窗内容行数（Lifecycle 及其子项 + Plugins + Dependencies）。
pub(crate) const ED_MAVEN_ROWS: usize = 10;

/// 项目类型（按项目树里的真实文件名自动识别；未知项目不显示右侧构建工具窗与运行胶囊）。
pub(crate) const ED_PROJECT_NONE: u8 = 0;
pub(crate) const ED_PROJECT_MAVEN: u8 = 1;
pub(crate) const ED_PROJECT_PYTHON: u8 = 2;
pub(crate) const ED_PROJECT_VUE: u8 = 3;
pub(crate) const ED_PROJECT_REACT: u8 = 4;

/// 识别到项目类型后顶栏运行胶囊宽度（容纳「运行 Maven / Python / Vue / React」）。
pub(crate) const ED_RUN_PILL_W: u16 = 122;

/// 底部工具窗当前 tab：Terminal / TODO 共用同一停靠位置，只能同时显示一个。
pub(crate) const ED_BOTTOM_TERMINAL: u8 = 0;
pub(crate) const ED_BOTTOM_TODO: u8 = 1;

/// 从底部活动栏展开 TODO 时的最小高度（默认 Terminal 高度太矮，TODO 列表只剩一行）。
pub(crate) const ED_IDE_TODO_MIN_H: u16 = 220;

/// 顶栏搜索弹窗（Search Everywhere 风格）：固定数组容量，零堆。
/// 标签顺序对齐参考图：全部 / 类 / 文件 / 符号 / 文本。
pub(crate) const ED_SEARCH_TABS: [&str; 5] = ["全部", "类", "文件", "符号", "文本"];
pub(crate) const ED_SEARCH_TAB_W: [u16; 5] = [56, 44, 56, 56, 56];
pub(crate) const ED_SEARCH_W: u16 = 620;
pub(crate) const ED_SEARCH_H: u16 = 300;
pub(crate) const ED_SEARCH_HEADER_H: u16 = 36;
pub(crate) const ED_SEARCH_INPUT_H: u16 = 40;
pub(crate) const ED_SEARCH_FOOTER_H: u16 = 26;
pub(crate) const ED_SEARCH_ROW_H: u16 = 26;
pub(crate) const ED_SEARCH_ROWS: usize = 32;
pub(crate) const ED_SEARCH_QUERY_CAP: usize = 64;
pub(crate) const ED_SEARCH_NONE: u16 = u16::MAX;
pub(crate) const ED_SEARCH_TAB_ALL: u8 = 0;
pub(crate) const ED_SEARCH_TAB_CLASS: u8 = 1;
pub(crate) const ED_SEARCH_TAB_FILE: u8 = 2;
pub(crate) const ED_SEARCH_TAB_SYMBOL: u8 = 3;
pub(crate) const ED_SEARCH_TAB_TEXT: u8 = 4;
pub(crate) const ED_SEARCH_KIND_FILE: u8 = 0;
pub(crate) const ED_SEARCH_KIND_SYMBOL: u8 = 1;
pub(crate) const ED_SEARCH_KIND_CONTENT: u8 = 2;

/// 搜索弹窗一条命中（固定字段，不持有字符串）。
#[derive(Clone, Copy)]
pub(crate) struct EdSearchHit {
    pub kind: u8,
    pub slot: u8,
    pub entry_idx: u16,
    pub line: u16,
    pub col: u16,
    pub len: u16,
}

impl EdSearchHit {
    pub(crate) const EMPTY: Self = Self {
        kind: 0,
        slot: 0,
        entry_idx: 0,
        line: 0,
        col: 0,
        len: 0,
    };
}

/// 忽略 ASCII 大小写的子串查找；CJK 等非 ASCII 字节原样比较。
fn ed_find_ci(hay: &str, needle: &str, from: usize) -> Option<usize> {
    let h = hay.as_bytes();
    let q = needle.as_bytes();
    if q.is_empty() || q.len() > h.len() {
        return None;
    }
    let start = from.min(h.len());
    let mut i = start;
    while i + q.len() <= h.len() {
        let mut j = 0usize;
        while j < q.len() && h[i + j].to_ascii_lowercase() == q[j].to_ascii_lowercase() {
            j += 1;
        }
        if j == q.len() {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn ed_contains_ci(hay: &str, needle: &str) -> bool {
    ed_find_ci(hay, needle, 0).is_some()
}

/// “类”标签只看类型声明符号，不把 fn / 标题混进来。
fn ed_symbol_is_class(kind: &str) -> bool {
    matches!(kind, "class" | "interface" | "struct" | "enum" | "trait" | "impl")
}

/// 右侧项目工具窗的行定义（标签，是否分组行，分组是否展开）。
const ED_MAVEN_PANEL_ROWS: [(&str, bool, bool); ED_MAVEN_ROWS] = [
    ("Lifecycle", true, true),
    ("clean", false, false),
    ("validate", false, false),
    ("compile", false, false),
    ("test", false, false),
    ("package", false, false),
    ("verify", false, false),
    ("install", false, false),
    ("Plugins", true, false),
    ("Dependencies", true, false),
];

const ED_PYTHON_PANEL_ROWS: [(&str, bool, bool); 6] = [
    ("Run", true, true),
    ("main.py", false, false),
    ("pytest", false, false),
    ("Packages", true, false),
    ("requirements", false, false),
    ("pip", false, false),
];

const ED_VUE_PANEL_ROWS: [(&str, bool, bool); 6] = [
    ("Scripts", true, true),
    ("dev", false, false),
    ("build", false, false),
    ("preview", false, false),
    ("lint", false, false),
    ("Dependencies", true, false),
];

const ED_REACT_PANEL_ROWS: [(&str, bool, bool); 6] = [
    ("Scripts", true, true),
    ("start", false, false),
    ("build", false, false),
    ("test", false, false),
    ("lint", false, false),
    ("Dependencies", true, false),
];

/// 右侧项目工具窗的行表（按识别到的项目类型返回对应工具窗内容）。
pub(crate) fn editor_project_rows(kind: u8) -> &'static [(&'static str, bool, bool)] {
    match kind {
        ED_PROJECT_MAVEN => &ED_MAVEN_PANEL_ROWS,
        ED_PROJECT_PYTHON => &ED_PYTHON_PANEL_ROWS,
        ED_PROJECT_VUE => &ED_VUE_PANEL_ROWS,
        ED_PROJECT_REACT => &ED_REACT_PANEL_ROWS,
        _ => &[],
    }
}

/// 模块滚动条滑块矩形：`first` 为当前顶部行号、`total` 为总行数、`visible` 为可见行数。
/// 返回 `(滑块 y, 滑块高)` 对应的 4px 宽滑块矩形；无需滚动时返回 None。
pub(crate) fn editor_scroll_thumb_rect(
    rail: Rect,
    first: usize,
    total: usize,
    visible: usize,
) -> Option<Rect> {
    let track_h = rail.h.0 as usize;
    if track_h == 0 || visible == 0 || total <= visible {
        return None;
    }
    let th = ((track_h * visible) / total).max(24).min(track_h) as u16;
    let max_first = total - visible;
    let off = ((track_h.saturating_sub(th as usize)) * first.min(max_first)) / max_first.max(1);
    Some(rect(rail.origin.x.0 + 4, rail.origin.y.0 + off as u16, 4, th))
}

/// 音乐桌面覆盖层拖动状态（最小化迷你播放器 / 桌面歌词；偏移量为按下点相对左上角）。
#[cfg(feature = "music")]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum MusicOverlayDrag {
    None,
    Mini(u16, u16),
    Lyrics(u16, u16),
}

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
    /// 桌面「查看 › 自动排列图标」：开启后图标按顺序紧凑铺满网格，拖动改为调整顺序。
    pub(crate) auto_arrange_icons: bool,
    /// 桌面「查看 › 将图标与网格对齐」：拖动吸附到最近格子；与其它图标重叠时松手用底部程序打开。
    pub(crate) align_icons_to_grid: bool,
    /// 桌面「查看 › 显示桌面图标」：关闭后隐藏图标，不绘制也不可命中。
    pub(crate) show_desktop_icons: bool,
    /// 桌面图标自由拖动后的格子左上角坐标（None = 跟随网格顺序自动排布）。
    pub(crate) icon_pos: [Option<(u16, u16)>; ICON_COUNT],
    /// 正在按住/拖动的桌面图标（-1 = 无）。
    pub(crate) icon_drag: i8,
    /// 本次按住是否已越过拖动阈值。
    pub(crate) icon_drag_moved: bool,
    /// 按下时图标原本已被选中：若未拖动，松开后打开（双击语义）。
    pub(crate) icon_drag_open: bool,
    /// 拖动中跟随指针的半透明图标幽灵左上角（原始指针偏移，不吸附网格；None = 未拖动）。
    pub(crate) icon_drag_ghost: Option<(u16, u16)>,
    /// 当前被拖动图标压住的底部桌面图标（-1 = 无）；松手时用该图标对应的程序打开。
    pub(crate) icon_drag_target: i8,
    /// 当前拖动落在上下两个图标间隙时的插入位置（下方图标下标，-1 = 不在间隙）。
    pub(crate) icon_drag_insert: i8,
    /// 插入指示线所在的纵向边界（像素）。
    pub(crate) icon_drag_insert_y: u16,
    /// 拖动时指针相对图标格子左上角的偏移与按下坐标。
    icon_drag_dx: i16,
    icon_drag_dy: i16,
    icon_drag_press_x: u16,
    icon_drag_press_y: u16,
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
    /// 自上次 tick 以来，标题栏拖动实际改变了窗口坐标。
    window_moved: bool,
    /// 拖动时鼠标相对窗口左上角的偏移。
    pub(crate) drag_dx: i16,
    pub(crate) drag_dy: i16,
    /// 正在拖边调整大小的窗口（-1 = 未调整）；`resize_edges` 是 RESIZE_* 位掩码。
    pub(crate) resize: i8,
    pub(crate) resize_edges: u8,
    pub(crate) resize_x: u16,
    pub(crate) resize_y: u16,
    pub(crate) resize_orig: Rect,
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
    /// 由独立光标平面显示指针时，桌面不再绘制或标脏指针自身。
    hardware_cursor: bool,
    /// 本帧绘制时指针是否落在可点击控件（按钮/开关/下拉/分段/侧栏项等）上。
    /// 增量渲染每帧先清空，由控件绘制函数命中指针时置真。
    hover_clickable: Cell<bool>,
    /// 计算器状态（Qalculate 风格独立 crate `aui-qalc`，ADR-868；feature = "qalc" 时可关闭/移除）。
    #[cfg(feature = "qalc")]
    pub(crate) calc: aui_qalc::Qalc,
    /// 终端会话状态（多 tab，ADR-821）。
    pub(crate) term: TermTabs,
    /// 终端背景主题（0=浅色白色默认，1=深色 VS Code 近黑）。
    pub(crate) term_theme: u8,
    /// 终端「设置」弹窗是否展开。
    pub(crate) term_settings_open: bool,
    /// 文件管理器状态。
    pub(crate) files: FilesState,
    /// 任务监视器 / 资源管理器状态。
    pub(crate) monitor: MonitorState,
    /// 软件中心状态（ADR-862；feature = "store" 时可关闭/移除）。
    #[cfg(feature = "store")]
    pub(crate) store: aui_store::Store,
    /// 软件中心上一次 80ms 进度推进的时间戳。
    #[cfg(feature = "store")]
    store_tick_ms: u64,
    /// 日历状态（ADR-863；feature = "calendar" 时可关闭/移除）。
    #[cfg(feature = "calendar")]
    pub(crate) calendar: aui_calendar::Calendar,
    /// 音乐播放器状态（ADR-871；feature = "music" 时可关闭/移除）。
    #[cfg(feature = "music")]
    pub(crate) music: aui_music::Music,
    /// 音乐播放器上一拍进度推进的毫秒时间戳。
    #[cfg(feature = "music")]
    music_tick_ms: u64,
    /// 最小化迷你播放器卡片左上角位置（None = 默认右下角、Dock 上方）。
    #[cfg(feature = "music")]
    music_mini_pos: Option<(u16, u16)>,
    /// 桌面歌词悬浮条左上角位置（None = 默认顶部居中）。
    #[cfg(feature = "music")]
    music_lyrics_pos: Option<(u16, u16)>,
    /// 正在拖动的音乐桌面覆盖层。
    #[cfg(feature = "music")]
    music_overlay_drag: MusicOverlayDrag,
    /// 安全中心状态（独立可选应用包 `aui-security`，ADR-872）。
    #[cfg(feature = "security")]
    pub(crate) security: aui_security::Security,
    /// 安全中心上一次进度推进的毫秒时间戳。
    #[cfg(feature = "security")]
    security_tick_ms: u64,
    /// 上一次同步到的「安全中心已安装」状态，用于检测软件中心卸载/重装切换。
    #[cfg(feature = "security")]
    security_present: bool,
    /// 监视器向内核发出的待处理动作（ADR-829；由主循环 `take_monitor_action` 消费）。
    monitor_action: Option<MonitorAction>,
    /// 是否正在拖动文件视图缩放滑块。
    pub(crate) files_zoom_drag: bool,
    /// 编辑器状态（aui-editor 内核，ADR-814）。
    pub(crate) editor: EditorState,
    /// 只有正文、内联查找或替换框持有的临时预编辑串。
    ed_ime: aui_ime::Ime,
    /// 当前文档元数据（标签名 / 只读 / 来源目录）。
    pub(crate) ed_file: EditorFileInfo,
    /// 当前文档语言（语法高亮）。
    pub(crate) ed_lang: aui_editor::Lang,
    /// 查看 › 显示行号。
    pub(crate) ed_show_lines: bool,
    /// 查看 › 显示缩进参考线。
    pub(crate) ed_show_indent: bool,
    /// 顶部菜单当前展开的下拉菜单下标（-1 = 未展开）。
    pub(crate) ed_menu_open: i8,
    /// 查看 › 子菜单是否展开，以及展开的是哪个子菜单（false=语言模式，true=主题）。
    pub(crate) ed_sub_open: bool,
    pub(crate) ed_sub_theme: bool,
    /// 编辑器主题（false=浅色，true=深色）。
    pub(crate) ed_dark: bool,
    /// 帮助 › 快捷键参考浮层是否展开。
    pub(crate) ed_help_open: bool,
    /// IDE 工具窗当前尺寸（Project 宽 / Maven 宽 / Terminal 高，可拖分隔条调整）。
    pub(crate) ed_project_w: u16,
    pub(crate) ed_right_w: u16,
    pub(crate) ed_term_h: u16,
    /// 正在拖动的 IDE 分隔条（ED_SPLIT_*）；按下点与起始尺寸。
    pub(crate) ed_split: u8,
    pub(crate) ed_split_x: u16,
    pub(crate) ed_split_y: u16,
    pub(crate) ed_split_orig: u16,
    /// 编辑器内嵌 CLI 多标签会话（每 tab 独立缓冲/输入/历史/目录，独立于系统终端 `term`）。
    pub(crate) ed_cli: EditorCliTabs,
    /// 内嵌 CLI 是否持有编辑器键盘焦点（点击面板或“运行/终端”进入）。
    pub(crate) ed_cli_focus: bool,
    /// 内嵌终端是否已全选（用于右键复制与选区高亮）。
    pub(crate) ed_cli_sel_all: bool,
    /// 底部工具窗是否已收起（Terminal 关闭、TODO 关闭都收起同一停靠区）。
    pub(crate) ed_cli_hidden: bool,
    /// 底部工具窗当前显示哪个工具：0=Terminal，1=TODO（互斥，共用同一位置与高度）。
    pub(crate) ed_bottom_tab: u8,
    /// 键盘焦点是否在底部 TODO 工具窗（Enter 跳转，不与正文编辑冲突）。
    pub(crate) ed_todo_focus: bool,
    /// Project / Maven 工具窗是否由右上角 ×（或查看菜单、活动栏）折叠。
    pub(crate) ed_project_hidden: bool,
    pub(crate) ed_right_hidden: bool,
    /// 左侧 Project 下方堆叠的 Structure 工具窗：是否展开、滚动偏移与行选择。
    pub(crate) ed_structure_open: bool,
    pub(crate) ed_structure_scroll: u8,
    /// TODO 工具窗状态：页签（项目/当前文件/范围/更改）、选中项、分组折叠与列表滚动。
    pub(crate) ed_todo_tab: u8,
    pub(crate) ed_todo_sel: u16,
    pub(crate) ed_todo_collapsed: bool,
    pub(crate) ed_todo_scroll: u16,
    /// TODO 预览区宽度（0=按 42% 自适应；拖动中间分隔线后记录用户宽度）。
    pub(crate) ed_todo_split_w: u16,
    /// TODO 预览只读源码选区（文档字节偏移锚点/头）、拖选状态与上次单击连击记录。
    pub(crate) ed_todo_prev_sel: aui_editor::Selection,
    pub(crate) ed_todo_prev_drag: bool,
    last_todo_prev_click: Option<(u16, u16, u8, u64)>,
    /// 顶栏搜索弹窗（Search Everywhere）：是否展开、当前标签、查询串、选中结果行与滚动偏移。
    pub(crate) ed_search_open: bool,
    pub(crate) ed_search_tab: u8,
    pub(crate) ed_search_qbuf: [u8; ED_SEARCH_QUERY_CAP],
    pub(crate) ed_search_qlen: u8,
    pub(crate) ed_search_sel: u16,
    pub(crate) ed_search_scroll: u16,
    /// Project 树：根节点是否折叠；按目录槽位记录已折叠的子目录（bit=槽号）。
    pub(crate) ed_tree_root_closed: bool,
    pub(crate) ed_tree_collapsed: u32,
    /// 编辑器标签页是否已固定（固定后标签显示图钉，点 × 不关闭）。
    pub(crate) ed_tab_pinned: bool,
    /// 各模块独立滚动偏移：Project 树（行）/ Maven（行）/ 内嵌 CLI 回滚区（距底部行数）。
    pub(crate) ed_tree_scroll: u8,
    pub(crate) ed_maven_scroll: u8,
    pub(crate) ed_cli_scroll: u16,
    /// 待内核读取的真实文件请求（文件管理器双击文件后挂起）。
    editor_open_req: Option<OpenFileRequest>,
    /// 从真实快照得知 /w 可写。文件管理器切换目录不改变编辑器的卷。
    editor_can_save: bool,
    ed_on_w: bool,
    editor_save_req: Option<aui_editor::SaveTicket>,
    /// 当前编辑器打开的文件请求（分页重读时复用）。
    ed_req: OpenFileRequest,
    /// 待内核读取的大文件下一页请求。
    editor_page_req: Option<EditorPageRequest>,
    /// 是否正在编辑器正文中按住拖动扩选。
    pub(crate) editor_drag: bool,
    /// 是否正在终端正文中按住拖动选择文本。
    pub(crate) term_drag: bool,
    /// 编辑器正文上次单击 `(x, y, 连击数, 毫秒)`，用于双击选词/三击选行。
    last_editor_click: Option<(u16, u16, u8, u64)>,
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
    /// 设置应用全部主页面 / 二级页面状态。
    pub(crate) settings_ui: SettingsUi,
    /// 输入框或浮层临时接管按键时保留该窗口的焦点锚点。
    access_focus: Option<settings_access::AccessId>,
    /// 设置修订号：任何点击/滑块拖动造成设置状态变化后自增。
    /// 内核桌面循环据此判断是否需要把快照同步进 `kernel::sysctl`。
    pub(crate) settings_rev: u32,
    /// 内核提供的系统诊断快照（CPU 核数 / 内存总量与可用量）。
    pub(crate) system_info: SystemInfo,
    /// 内核提供的根文件系统用量快照（ADR-811）。
    pub(crate) storage_info: StorageInfo,
    /// 设置内容区纵向滚动偏移（像素）。
    pub(crate) settings_scroll: u16,
    /// 正在拖动的设置滑块 id（0 = 未拖动），以及它的轨道/行矩形。
    pub(crate) settings_slider_drag: u8,
    pub(crate) settings_slider_track: Rect,
    pub(crate) settings_slider_row: Rect,
    /// 图片查看器状态（对齐 host-ui `photos.rs`）。
    pub(crate) photos: PhotosState,
    /// 图片查看器缩放/旋转/布局变化的 180ms 尺寸缓动（host-ui `animate width, height`）。
    pub(crate) photo_anim: Option<PhotoAnim>,
    /// 缩略图条滚轮滚动的 180ms 缓动（host-ui Slint `Flickable` wheel scroll）。
    pub(crate) photo_scroll_anim: Option<PhotoScrollAnim>,
    /// 最近一次 tick 的运行秒数。
    pub(crate) uptime_secs: Option<u32>,
    /// 苹果式滚动条“滚动时显示”的截止毫秒与所属应用。
    pub(crate) scroll_flash_until_ms: u64,
    pub(crate) scroll_flash_app: i8,
}

/// 大文件只读分页上限（与 openidea `MAX_OPEN_SIZE` 对齐：512 MiB）。
pub const ED_MAX_OPEN_BYTES: u32 = aui_editor::MAX_OPEN_BYTES;
/// 编辑器标签栏高度（openidea `--h-tabbar` 38px）。
pub(crate) const ED_TABS_H: u16 = 38;
/// 活动标签高度（openidea `--h-tab` 28px）。
pub(crate) const ED_TAB_H: u16 = 28;
/// 内容岛距框架左右边距（openidea 6px island gap）。
pub(crate) const ED_FRAME_PAD: u16 = 6;
const PINYIN_FULL: &str = "拼音输入已达上限";
/// 编辑器正文顶部内边距（像素）。
pub(crate) const ED_PAD_Y: u16 = 8;
/// 编辑器正文字符行高（像素；openidea code 行高 22 附近）。
pub(crate) const ED_ROW_H: u16 = 21;
/// 编辑器行号栏宽度（像素）。
pub(crate) const ED_GUTTER_W: u16 = 48;
/// 编辑器底部状态栏高度（IntelliJ 新 UI 浅色细状态栏 26px）。
pub(crate) const ED_STATUS_H: u16 = 26;
/// IntelliJ 新 UI 左侧活动图标栏宽度。
pub(crate) const ED_IDE_RAIL_W: u16 = 40;
/// IntelliJ 新 UI Project 工具窗默认宽度（可拖动分隔条改宽）。
pub(crate) const ED_IDE_PROJECT_W: u16 = 196;
/// Project 工具窗最小宽度。
pub(crate) const ED_IDE_PROJECT_MIN: u16 = 120;
/// IntelliJ 新 UI 右侧 Maven 工具窗默认宽度（可拖动分隔条改宽）。
pub(crate) const ED_IDE_RIGHT_W: u16 = 200;
/// Maven 工具窗最小宽度。
pub(crate) const ED_IDE_RIGHT_MIN: u16 = 140;
/// IntelliJ 新 UI 底部 Terminal 面板默认高度（可拖动分隔条改高）。
pub(crate) const ED_IDE_TERM_H: u16 = 132;
/// Terminal 面板最小高度。
pub(crate) const ED_IDE_TERM_MIN: u16 = 80;
/// 拖动分隔条时主编辑岛保留的最小宽度。
pub(crate) const ED_IDE_EDITOR_MIN: u16 = 300;
/// 拖动 Terminal 分隔条时编辑区 + Maven 行保留的最小高度。
pub(crate) const ED_IDE_TOP_MIN: u16 = 180;
/// 工具窗之间的间距（圆角白卡片不相贴；同时作为分隔条可拖动命中带）。
pub(crate) const ED_IDE_GAP: u16 = 8;
/// 左右工具窗之间的可拖动间距（6px 竖分隔条）。
pub(crate) const ED_IDE_COL_GAP: u16 = 6;
/// 编辑器内部分隔条拖拽状态：0 无 / 1 Project 右缘 / 2 Maven 左缘 / 3 Terminal 上缘 / 4 TODO 左右分栏。
pub(crate) const ED_SPLIT_NONE: u8 = 0;
pub(crate) const ED_SPLIT_PROJECT: u8 = 1;
pub(crate) const ED_SPLIT_RIGHT: u8 = 2;
pub(crate) const ED_SPLIT_TERM: u8 = 3;
pub(crate) const ED_SPLIT_TODO: u8 = 4;
/// 内联查找栏高度（像素）。
const ED_FIND_H: u16 = 40;
/// 内联替换栏高度（像素）。
const ED_FIND_REPLACE_H: u16 = 72;
/// 大文件只读提示 banner 高度（openidea Banner 28px）。
const ED_BANNER_H: u16 = 28;
/// 帮助 › 快捷键参考浮层宽高。
pub(crate) const ED_HELP_W: u16 = 470;
pub(crate) const ED_HELP_H: u16 = 356;

// ---------------------------------------------------------------------------
// 图片查看器几何常量（对齐 host-ui `ui/apps/photos-app.slint`）
// ---------------------------------------------------------------------------

/// 工具栏高度（`height: 34px`）。
pub(crate) const PHOTOS_TOOLBAR_H: u16 = 34;
/// 工具栏左右内边距 8px、子项间距 2px。
const PHOTOS_TOOL_PAD: u16 = 8;
const PHOTOS_TOOL_GAP: u16 = 2;
/// 工具按钮 30×26，圆角 6。
pub(crate) const PHOTOS_TOOL_W: u16 = 30;
pub(crate) const PHOTOS_TOOL_H: u16 = 26;
/// 前 7 个按钮（▤ ‹ › | − [%] + ↻ 1:1）相对工具栏左缘的 x 偏移：
/// 8(pad) + 0(宽 0 占位) +2 → 10；其后每个间距 2；zoom-out 118；Label 44 → zoom-in 196；rotate 228；1:1 260。
pub(crate) const PHOTOS_TOOL_X: [u16; 7] = [10, 42, 74, 118, 196, 228, 260];
/// 缩放百分比 Label：x=150、宽 44px。
const PHOTOS_ZOOM_X: u16 = 150;
const PHOTOS_ZOOM_W: u16 = 44;
/// 左侧缩略图条宽 122px，内边距 10px，缩略图 102×64，间距 8px。
pub(crate) const PHOTOS_STRIP_W: u16 = 122;
const PHOTOS_STRIP_PAD: u16 = 10;
pub(crate) const PHOTOS_THUMB_H: u16 = 64;
const PHOTOS_THUMB_GAP: u16 = 8;
/// 右侧信息栏宽 168px。
pub(crate) const PHOTOS_INFO_W: u16 = 168;
/// 图片左右切图命中区宽 48px。
pub(crate) const PHOTOS_HIT_W: u16 = 48;
/// 图片尺寸过渡时长 180ms（host-ui `animate width, height { duration: 180ms; easing: ease-out; }`）。
pub(crate) const PHOTOS_ANIM_MS: u64 = 180;

/// 图片查看器的尺寸缓动：从 `from_w/from_h` 缓到当前状态算出的目标尺寸。
#[derive(Clone, Copy)]
pub(crate) struct PhotoAnim {
    pub anim: Anim,
    pub from_w: u16,
    pub from_h: u16,
}

/// 缩略图条滚轮滚动的缓动参数（像素偏移）。
#[derive(Clone, Copy, Debug)]
pub(crate) struct PhotoScrollAnim {
    pub start_ms: u64,
    pub from: u16,
    pub to: u16,
}

/// Slint `Flickable` 滚轮距离动画的缓动曲线定点表（1/32 步长，千分比）。
///
/// host-ui 桌面端（非 iOS）走 `AndroidFlick::new_with_distance`：
/// `progress = 1 - (1 - t)^r`，`r = log10(0.78) / log10(0.9) ≈ 2.3582`，
/// 时长 180ms。表值 `round(1000 * (1 - (1 - i/32)^r))`，中间线性插值。
const PHOTO_SCROLL_CURVE: [u16; 33] = [
    0, 72, 141, 207, 270, 330, 387, 441, 493, 541, 587, 630, 670, 708, 743, 775, 805, 833, 858,
    880, 901, 919, 936, 950, 962, 972, 981, 987, 993, 996, 999, 1000, 1000,
];

/// 把 `0..=1000` 的线性进度映射为 Slint `Flickable` 滚轮曲线的缓动进度（`0..=1000`）。
pub(crate) fn photo_scroll_ease(t: u16) -> u16 {
    let t = t.min(1000) as u32;
    let pos = t * 32;
    let i = (pos / 1000) as usize;
    if i >= 32 {
        return 1000;
    }
    let frac = pos % 1000;
    let a = PHOTO_SCROLL_CURVE[i] as u32;
    let b = PHOTO_SCROLL_CURVE[i + 1] as u32;
    (a + (b - a) * frac / 1000) as u16
}

/// 图片查看器的一次用户动作（点击/键盘共用）。
#[derive(Clone, Copy)]
pub(crate) enum PhotoAction {
    ToggleStrip,
    Prev,
    Next,
    ZoomIn,
    ZoomOut,
    Rotate,
    Reset,
    ToggleInfo,
    Select(usize),
}

/// 把无符号整数按十进制写入 `out`（`*pos` 为写游标）；无堆。
pub(crate) fn photos_push_u32(out: &mut [u8], pos: &mut usize, mut n: u32) {
    let mut tmp = [0u8; 10];
    let mut k = 0usize;
    if n == 0 {
        tmp[0] = b'0';
        k = 1;
    } else {
        while n > 0 && k < tmp.len() {
            tmp[k] = b'0' + (n % 10) as u8;
            n /= 10;
            k += 1;
        }
    }
    while k > 0 {
        k -= 1;
        if *pos < out.len() {
            out[*pos] = tmp[k];
            *pos += 1;
        }
    }
}

/// ADR-845：是否任务监视器列表的右键菜单目标。
pub(crate) fn is_monitor_ctx_target(target: i8) -> bool {
    target == CTX_TARGET_MON_PROC
        || target == CTX_TARGET_MON_SVC
        || target == CTX_TARGET_MON_START
        || target == CTX_TARGET_MON_CONN
}

/// 监视器列表菜单的分隔条位置。
fn monitor_ctx_seps(target: i8) -> &'static [usize] {
    match target {
        CTX_TARGET_MON_PROC => &MON_PROC_CTX_SEPS,
        _ => &[],
    }
}

/// 进程菜二级子菜单挂靠的主菜单项下标。
pub(crate) fn mon_sub_parent_index(sub: u8) -> usize {
    match sub {
        MON_SUB_PRIO => 1,
        MON_SUB_IO => 2,
        MON_SUB_MEM => 3,
        MON_SUB_RULE => 6,
        MON_SUB_WATCH => 7,
        MON_SUB_COPY => 10,
        _ => 0,
    }
}

/// 进程菜单主项下标 → 子菜单编号（非父项返回 None）。
pub(crate) fn mon_proc_parent_sub(idx: usize) -> Option<u8> {
    match idx {
        1 => Some(MON_SUB_PRIO),
        2 => Some(MON_SUB_IO),
        3 => Some(MON_SUB_MEM),
        6 => Some(MON_SUB_RULE),
        7 => Some(MON_SUB_WATCH),
        10 => Some(MON_SUB_COPY),
        _ => None,
    }
}

/// 二级子菜单标签。
pub(crate) fn mon_sub_labels(sub: u8) -> &'static [&'static str] {
    match sub {
        MON_SUB_PRIO => &MON_SUB_PRIO_LABELS,
        MON_SUB_IO => &MON_SUB_IO_LABELS,
        MON_SUB_MEM => &MON_SUB_MEM_LABELS,
        MON_SUB_RULE => &MON_SUB_RULE_LABELS,
        MON_SUB_WATCH => &MON_SUB_WATCH_LABELS,
        MON_SUB_COPY => &MON_SUB_COPY_LABELS,
        _ => &[],
    }
}

/// 二级子菜单（宽, 高）。
pub(crate) fn mon_sub_size(sub: u8) -> (u16, u16) {
    let row = CTX_ROW_H;
    let sep = CTX_SEP_H;
    match sub {
        MON_SUB_PRIO => (136, 12 + 4 * row),
        MON_SUB_IO => (132, 12 + 4 * row),
        MON_SUB_MEM => (148, 12 + 4 * row),
        MON_SUB_RULE => (244, 12 + 3 * row + sep),
        MON_SUB_WATCH => (140, 12 + 2 * row),
        MON_SUB_COPY => (156, 12 + 3 * row),
        _ => (0, 0),
    }
}

/// 二级子菜单分隔条位置（规则子菜单在提醒项与清除项之间）。
pub(crate) fn mon_sub_seps(sub: u8) -> &'static [usize] {
    match sub {
        MON_SUB_RULE => &[1],
        _ => &[],
    }
}

/// 桌面菜单主项下标 → 二级子菜单编号（查看 / 排序方式为父项）。
pub(crate) fn desktop_sub_parent(idx: usize) -> Option<u8> {
    match idx {
        0 => Some(DESK_SUB_VIEW),
        1 => Some(DESK_SUB_SORT),
        _ => None,
    }
}

/// 桌面二级子菜单挂靠的主菜单项下标。
pub(crate) fn desktop_sub_parent_index(sub: u8) -> usize {
    match sub {
        DESK_SUB_SORT => 1,
        _ => 0,
    }
}

/// 桌面二级子菜单标签。
pub(crate) fn desktop_sub_labels(sub: u8) -> &'static [&'static str] {
    match sub {
        DESK_SUB_VIEW => &DESK_SUB_VIEW_LABELS,
        DESK_SUB_SORT => &DESK_SUB_SORT_LABELS,
        _ => &[],
    }
}

/// 桌面二级子菜单分隔条位置（桌面「查看」在图标大小三档之后）。
pub(crate) fn desktop_sub_seps(sub: u8) -> &'static [usize] {
    match sub {
        DESK_SUB_VIEW => &DESK_SUB_VIEW_SEPS,
        _ => &[],
    }
}

/// 桌面二级子菜单（宽, 高）：6px 内边距 + 子项行 + 分隔条。
pub(crate) fn desktop_sub_size(sub: u8) -> (u16, u16) {
    match sub {
        DESK_SUB_VIEW => (
            208,
            12 + 6 * CTX_ROW_H + DESK_SUB_VIEW_SEPS.len() as u16 * CTX_SEP_H,
        ),
        DESK_SUB_SORT => (152, 12 + 4 * CTX_ROW_H),
        _ => (0, 0),
    }
}

impl Desktop {
    /// 新建桌面（默认 1280×800 基线，窗口按工作区夹紧）。
    pub fn new(w: u16, h: u16) -> Self {
        let mut wins = [Win::closed(); APP_COUNT];
        let base = [
            rect(150, 70, 1000, 560), // Files（host-ui 默认打开）
            rect(400, 210, 520, 290), // Terminal（host-ui 默认打开）
            rect(140, 8, 1018, Self::settings_window_h()), // Settings（高度包住左侧菜单）
            rect(290, 40, 700, 640),  // Calculator（Qalculate 风格，ADR-868）
            rect(70, 8, 1140, 668),   // Editor（IntelliJ 新 UI 多窗格）
            rect(430, 214, 420, 300), // About
            rect(110, 60, 1060, 640), // Monitor（ADR-835：Argus 全页布局）
            rect(170, 48, 720, 470),  // Browser
            rect(230, 56, 640, 440),  // Photos
            rect(250, 110, 780, 480), // Store（host-ui 780×480）
            rect(120, 70, 1040, 680), // Calendar（DayFlow 布局，ADR-863）
            rect(40, 40, 1200, 660),  // Music（RustMusic 风格，ADR-870）
            rect(90, 54, 1100, 660),  // Security（ClamAV 风格安全中心，ADR-881）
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
        let mut desktop = Desktop {
            screen_w: w,
            screen_h: h,
            wallpaper: 0,
            accent: 0,
            icon_size: IconSize::Small,
            sort_key: SortKey::Name,
            order: DEFAULT_ORDER,
            auto_arrange_icons: false,
            align_icons_to_grid: true,
            show_desktop_icons: true,
            icon_pos: [None; ICON_COUNT],
            icon_drag: -1,
            icon_drag_moved: false,
            icon_drag_open: false,
            icon_drag_ghost: None,
            icon_drag_target: -1,
            icon_drag_insert: -1,
            icon_drag_insert_y: 0,
            icon_drag_dx: 0,
            icon_drag_dy: 0,
            icon_drag_press_x: 0,
            icon_drag_press_y: 0,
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
                sub: 0,
            },
            focus: App::Files.index() as i8,
            stack,
            stack_len: 2,
            wins,
            drag: -1,
            window_moved: false,
            drag_dx: 0,
            drag_dy: 0,
            resize: -1,
            resize_edges: 0,
            resize_x: 0,
            resize_y: 0,
            resize_orig: rect(0, 0, 0, 0),
            now_ms: None,
            last_title_click: None,
            launcher_anim: None,
            control_anim: None,
            ctx_anim: None,
            ptr: (w / 2, h / 2),
            hardware_cursor: false,
            hover_clickable: Cell::new(false),
            #[cfg(feature = "qalc")]
            calc: aui_qalc::Qalc::new(),
            term: TermTabs::empty(),
            term_theme: 0,
            term_settings_open: false,
            files: FilesState::EMPTY,
            monitor: MonitorState::new(),
            #[cfg(feature = "store")]
            store: aui_store::Store::new(),
            #[cfg(feature = "store")]
            store_tick_ms: 0,
            #[cfg(feature = "calendar")]
            calendar: aui_calendar::Calendar::new(),
            #[cfg(feature = "music")]
            music: aui_music::Music::new(),
            #[cfg(feature = "music")]
            music_tick_ms: 0,
            #[cfg(feature = "music")]
            music_mini_pos: None,
            #[cfg(feature = "music")]
            music_lyrics_pos: None,
            #[cfg(feature = "music")]
            music_overlay_drag: MusicOverlayDrag::None,
            #[cfg(feature = "security")]
            security: aui_security::Security::new(),
            #[cfg(feature = "security")]
            security_tick_ms: 0,
            #[cfg(feature = "security")]
            security_present: false,
            monitor_action: None,
            files_zoom_drag: false,
            editor: EditorState::EMPTY,
            ed_ime: aui_ime::Ime::new(),
            ed_file: EditorFileInfo::DEMO,
            ed_lang: aui_editor::Lang::Plain,
            ed_show_lines: true,
            ed_show_indent: true,
            ed_menu_open: -1,
            ed_sub_open: false,
            ed_sub_theme: false,
            ed_dark: false,
            ed_help_open: false,
            ed_project_w: ED_IDE_PROJECT_W,
            ed_right_w: ED_IDE_RIGHT_W,
            ed_term_h: ED_IDE_TERM_H,
            ed_split: ED_SPLIT_NONE,
            ed_split_x: 0,
            ed_split_y: 0,
            ed_split_orig: 0,
            ed_cli: EditorCliTabs::EMPTY,
            ed_cli_focus: false,
            ed_cli_sel_all: false,
            ed_cli_hidden: false,
            ed_bottom_tab: ED_BOTTOM_TERMINAL,
            ed_todo_focus: false,
            ed_project_hidden: false,
            ed_right_hidden: false,
            ed_structure_open: false,
            ed_structure_scroll: 0,
            ed_todo_tab: 0,
            ed_todo_sel: u16::MAX,
            ed_todo_collapsed: false,
            ed_todo_scroll: 0,
            ed_todo_split_w: 0,
            ed_todo_prev_sel: aui_editor::Selection::caret(0),
            ed_todo_prev_drag: false,
            last_todo_prev_click: None,
            ed_search_open: false,
            ed_search_tab: ED_SEARCH_TAB_ALL,
            ed_search_qbuf: [0u8; ED_SEARCH_QUERY_CAP],
            ed_search_qlen: 0,
            ed_search_sel: ED_SEARCH_NONE,
            ed_search_scroll: 0,
            ed_tree_root_closed: false,
            ed_tree_collapsed: 0,
            ed_tab_pinned: false,
            ed_tree_scroll: 0,
            ed_maven_scroll: 0,
            ed_cli_scroll: 0,
            editor_open_req: None,
            editor_can_save: false,
            ed_on_w: false,
            editor_save_req: None,
            ed_req: OpenFileRequest::EMPTY,
            editor_page_req: None,
            editor_drag: false,
            term_drag: false,
            last_editor_click: None,
            settings_tab: 0,
            settings_overview: OverviewState::new(),
            settings_ui: SettingsUi::new(),
            access_focus: None,
            settings_rev: 0,
            system_info: SystemInfo::design_default(),
            storage_info: StorageInfo::design_default(),
            settings_scroll: 0,
            settings_slider_drag: 0,
            settings_slider_track: rect(0, 0, 0, 0),
            settings_slider_row: rect(0, 0, 0, 0),
            photos: PhotosState::new(),
            photo_anim: None,
            photo_scroll_anim: None,
            uptime_secs: None,
            scroll_flash_until_ms: 0,
            scroll_flash_app: -1,
        };
        desktop.files.reset_defaults();
        desktop.files.open(FileDir::Documents);
        desktop.editor.load_text(TODO_INIT);
        desktop.editor.page_rows = desktop.editor_visible();
        #[cfg(feature = "security")]
        {
            desktop.security_present = desktop.security_installed();
        }
        desktop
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

    /// 当前任务栏模式：0 = 悬浮 Dock + 36px 底栏，1 = Windows 单条 48px 任务栏。
    pub(crate) fn taskbar_style(&self) -> u8 {
        self.settings_ui.display.taskbar_style.min(1)
    }

    /// Dock 位置：0 = 底部，1 = 左侧，2 = 右侧（仅悬浮 Dock 模式有效）。
    pub(crate) fn dock_position(&self) -> u8 {
        self.settings_ui.display.dock_position.min(2)
    }

    /// 当前任务栏高度（Windows 模式 48px，Dock 模式 36px）。
    pub(crate) fn bar_h(&self) -> u16 {
        if self.taskbar_style() == 1 {
            WINDOWS_BAR_H
        } else {
            BAR_H
        }
    }

    /// 当前是否使用悬浮 Dock（Windows 任务栏模式不显示 Dock）。
    pub(crate) fn dock_enabled(&self) -> bool {
        self.taskbar_style() == 0
    }

    /// Dock 是否竖排（左侧/右侧停靠；Windows 任务栏模式不适用）。
    pub(crate) fn dock_vertical(&self) -> bool {
        self.dock_enabled() && self.dock_position() != 0
    }

    pub(crate) fn taskbar_rect(&self) -> Rect {
        let h = self.bar_h();
        rect(0, self.screen_h.saturating_sub(h), self.screen_w, h)
    }

    pub(crate) fn dock_rect(&self) -> Rect {
        let work_h = self.screen_h.saturating_sub(self.bar_h());
        if self.dock_vertical() {
            let h = DOCK_W.min(work_h.saturating_sub(4));
            let y = work_h.saturating_sub(h) / 2;
            let x = if self.dock_position() == 1 {
                DOCK_MARGIN.min(self.screen_w.saturating_sub(DOCK_H))
            } else {
                self.screen_w.saturating_sub(DOCK_H + DOCK_MARGIN)
            };
            rect(x, y, DOCK_H, h)
        } else {
            let w = DOCK_W.min(self.screen_w.saturating_sub(4));
            let x = (self.screen_w.saturating_sub(w)) / 2;
            let y = work_h.saturating_sub(DOCK_H + DOCK_MARGIN);
            rect(x, y, w, DOCK_H)
        }
    }

    /// 鼠标自动唤出 Dock 的感应区：底部模式覆盖 Dock 及其下方到屏幕底边；
    /// 左右模式覆盖 Dock 及靠近屏幕边缘的一条带。
    fn dock_reveal_rect(&self) -> Rect {
        let d = self.dock_rect();
        match self.dock_position() {
            1 => rect(
                0,
                d.origin.y.0.saturating_sub(12),
                d.origin.x.0.saturating_add(d.w.0).saturating_add(8),
                d.h.0.saturating_add(24),
            ),
            2 => {
                let x = d.origin.x.0.saturating_sub(8);
                rect(
                    x,
                    d.origin.y.0.saturating_sub(12),
                    self.screen_w.saturating_sub(x),
                    d.h.0.saturating_add(24),
                )
            }
            _ => {
                let x = d.origin.x.0.saturating_sub(12);
                let y = d.origin.y.0.saturating_sub(8);
                rect(
                    x,
                    y,
                    d.w.0.saturating_add(24),
                    self.screen_h.saturating_sub(y),
                )
            }
        }
    }

    /// 指针在 `(x, y)` 时 Dock 是否可见（自动隐藏开启时只有进入感应区才唤出）。
    pub(crate) fn dock_visible_at(&self, x: u16, y: u16) -> bool {
        if !self.dock_enabled() {
            return false;
        }
        if !self.settings_ui.display.dock_autohide {
            return true;
        }
        rect_contains(self.dock_reveal_rect(), x, y)
    }

    /// 当前指针位置下 Dock 是否显示。
    pub(crate) fn dock_shown(&self) -> bool {
        self.dock_visible_at(self.ptr.0, self.ptr.1)
    }

    /// 指针从 `old` 移到 `new` 造成 Dock 自动隐藏显隐切换时，需要重绘的整块区域。
    pub(crate) fn dock_visibility_dirty(&self, old: (u16, u16), new: (u16, u16)) -> Option<Rect> {
        if !self.dock_enabled() || !self.settings_ui.display.dock_autohide {
            return None;
        }
        let old_shown = self.dock_visible_at(old.0, old.1);
        let new_shown = self.dock_visible_at(new.0, new.1);
        if old_shown == new_shown {
            return None;
        }
        Some(self.panel_dirty_rect(self.dock_rect()))
    }

    /// Windows 任务栏模式中央 8 个应用按钮（启动台 + 7 个应用）的矩形。
    pub(crate) fn win_task_rect(&self, i: usize) -> Rect {
        if i >= WIN_TASK_SLOTS {
            return rect(0, 0, 0, 0);
        }
        let bar = self.taskbar_rect();
        let bw = 40u16.min(bar.w.0.saturating_sub(16) / WIN_TASK_SLOTS as u16).max(1);
        let gap = 4u16;
        let total = bw * WIN_TASK_SLOTS as u16 + gap * (WIN_TASK_SLOTS as u16 - 1);
        let start = bar.origin.x.0 + bar.w.0.saturating_sub(total) / 2;
        let x = start + i as u16 * (bw + gap);
        let y = bar.origin.y.0 + bar.h.0.saturating_sub(bw) / 2;
        rect(x, y, bw, bw)
    }

    /// 第 `slot` 个 Dock 按钮在 Dock 内的主轴偏移（含两条 7px 分隔线）。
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
        let vertical = self.dock_vertical();
        let len = if vertical { d.h.0 } else { d.w.0 };
        let scale = if len == DOCK_W {
            1u16
        } else {
            // 极窄/矮屏：沿主轴线性缩到可用长度，仍保持按钮可点。
            (DOCK_W / len.max(1)).max(1)
        };
        let btn_w = (DOCK_BTN_W / scale.max(1)).max(1);
        let off = Self::dock_slot_offset(slot) / scale.max(1);
        if vertical {
            let x = d.origin.x.0 + d.w.0.saturating_sub(btn_w) / 2;
            let y = d.origin.y.0 + off.min(d.h.0.saturating_sub(btn_w));
            rect(x, y, btn_w, btn_w)
        } else {
            let y = d.origin.y.0 + (DOCK_H.saturating_sub(btn_w)) / 2;
            rect(
                d.origin.x.0 + off.min(d.w.0.saturating_sub(btn_w)),
                y,
                btn_w,
                btn_w,
            )
        }
    }

    /// Dock 分隔线外接矩形（横排 7×30 / 竖排 30×7）。
    pub(crate) fn dock_sep_rect(&self, which: usize) -> Rect {
        let d = self.dock_rect();
        let off = if which == 0 {
            DOCK_PAD_X + DOCK_BTN_W + DOCK_SPACING
        } else {
            Self::dock_slot_offset(7) - DOCK_SPACING - DOCK_SEP_W
        };
        let vertical = self.dock_vertical();
        let len = if vertical { d.h.0 } else { d.w.0 };
        let scale = if len == DOCK_W {
            1u16
        } else {
            (DOCK_W / len.max(1)).max(1)
        };
        let pos = off / scale.max(1);
        if vertical {
            let x = d.origin.x.0 + d.w.0.saturating_sub(30) / 2;
            rect(x, d.origin.y.0 + pos.min(d.h.0.saturating_sub(DOCK_SEP_W)), 30, DOCK_SEP_W)
        } else {
            rect(d.origin.x.0 + pos.min(d.w.0.saturating_sub(DOCK_SEP_W)), d.origin.y.0 + 20, DOCK_SEP_W, 30)
        }
    }

    pub(crate) fn icons_area(&self) -> Rect {
        rect(0, 0, self.screen_w, self.screen_h.saturating_sub(self.bar_h()))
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
        if icon < ICON_COUNT {
            if let Some((x, y)) = self.icon_pos[icon] {
                return rect(x, y, self.icon_size.cell_w(), self.icon_size.cell_h());
            }
        }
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
        if !self.show_desktop_icons || !rect_contains(self.icons_area(), x, y) {
            return None;
        }
        // 反向命中：与 `paint_desktop_icons` 的绘制顺序一致，重叠时命中上层图标。
        let mut i = ICON_COUNT;
        while i > 0 {
            i -= 1;
            if rect_contains(self.icon_cell_rect(i), x, y) {
                return Some(i);
            }
        }
        None
    }

    fn cancel_icon_drag(&mut self) {
        self.icon_drag = -1;
        self.icon_drag_moved = false;
        self.icon_drag_open = false;
        self.icon_drag_ghost = None;
        self.icon_drag_target = -1;
        self.icon_drag_insert = -1;
        self.icon_drag_insert_y = 0;
    }

    /// 拖动中跟随指针的半透明图标矩形（原始指针偏移，不吸附网格）。
    pub(crate) fn icon_drag_ghost_rect(&self) -> Option<Rect> {
        if self.icon_drag < 0 || !self.icon_drag_moved {
            return None;
        }
        let (x, y) = self.icon_drag_ghost?;
        Some(rect(
            x,
            y,
            self.icon_size.cell_w(),
            self.icon_size.cell_h(),
        ))
    }

    fn clear_icon_positions(&mut self) {
        self.icon_pos = [None; ICON_COUNT];
        self.cancel_icon_drag();
    }

    fn grid_cell_rect_at(&self, col: usize, row: usize) -> Rect {
        let a = self.icons_area();
        let cw = self.icon_size.cell_w();
        let ch = self.icon_size.cell_h();
        rect(
            a.origin.x.0.saturating_add((col as u16).saturating_mul(cw)),
            a.origin.y.0.saturating_add((row as u16).saturating_mul(ch)),
            cw,
            ch,
        )
    }

    /// 落点按网格吸附到最近格子（允许压住其它图标）。
    fn snapped_grid_rect_at(&self, nx: u16, ny: u16) -> Rect {
        let a = self.icons_area();
        let cw = self.icon_size.cell_w();
        let ch = self.icon_size.cell_h();
        let (cols, rows) = self.icon_cols_rows();
        let want_col = (((nx.saturating_sub(a.origin.x.0)) as usize + cw as usize / 2) / cw as usize)
            .min(cols.saturating_sub(1));
        let want_row = (((ny.saturating_sub(a.origin.y.0)) as usize + ch as usize / 2) / ch as usize)
            .min(rows.saturating_sub(1));
        self.grid_cell_rect_at(want_col, want_row)
    }

    /// 拖动落点：网格对齐时吸附到最近格子（允许压住其它图标）；不对齐时保留自由落点。
    fn resolve_icon_drag_rect(&self, nx: u16, ny: u16) -> Rect {
        if self.align_icons_to_grid {
            return self.snapped_grid_rect_at(nx, ny);
        }
        rect(
            nx,
            ny,
            self.icon_size.cell_w(),
            self.icon_size.cell_h(),
        )
    }

    /// 被拖图标 `icon` 当前压住的底部桌面图标（排除自己）；没有足够重叠时返回 -1。
    /// 指针所在目标优先，其次按交叠面积最大的图标，和 Windows 拖到快捷方式上一致。
    fn icon_drag_overlap_target(&self, icon: usize, dragged: Rect) -> i8 {
        if !self.show_desktop_icons {
            return -1;
        }
        let cw = self.icon_size.cell_w();
        let ch = self.icon_size.cell_h();
        let min_area = (cw as u32 * ch as u32) / 4;
        let mut j = ICON_COUNT;
        while j > 0 {
            j -= 1;
            if j == icon {
                continue;
            }
            let r = self.icon_cell_rect(j);
            if !rect_contains(r, self.ptr.0, self.ptr.1) {
                continue;
            }
            if let Some(inter) = rect_intersect(r, dragged) {
                if inter.w.0 as u32 * inter.h.0 as u32 >= min_area {
                    return j as i8;
                }
            }
        }
        let mut best = -1i8;
        let mut best_area = 0u32;
        let mut j = 0usize;
        while j < ICON_COUNT {
            if j != icon {
                if let Some(inter) = rect_intersect(self.icon_cell_rect(j), dragged) {
                    let area = inter.w.0 as u32 * inter.h.0 as u32;
                    if area > best_area {
                        best_area = area;
                        best = j as i8;
                    }
                }
            }
            j += 1;
        }
        if best_area >= min_area {
            best
        } else {
            -1
        }
    }

    /// 拖动指针落在上下两个相邻图标的间隙时，返回 `(下方图标下标, 间隙边界 y)`。
    /// 只在两个图标同列且上下紧邻时成立；被拖图标自身不参与配对。
    fn icon_drag_insertion_at(&self, icon: usize, x: u16, y: u16) -> Option<(usize, u16)> {
        if !self.show_desktop_icons || self.icon_drag < 0 || !self.icon_drag_moved {
            return None;
        }
        let mut best: Option<(usize, u16, u16)> = None;
        let mut lower = 0usize;
        while lower < ICON_COUNT {
            if lower != icon {
                let lc = self.icon_cell_rect(lower);
                let mut has_upper = false;
                let mut upper = 0usize;
                while upper < ICON_COUNT {
                    if upper != icon && upper != lower {
                        let uc = self.icon_cell_rect(upper);
                        if uc.origin.x.0 == lc.origin.x.0
                            && uc.w.0 == lc.w.0
                            && uc.origin.y.0.saturating_add(uc.h.0) == lc.origin.y.0
                        {
                            has_upper = true;
                            break;
                        }
                    }
                    upper += 1;
                }
                if has_upper {
                    let boundary = lc.origin.y.0;
                    let x0 = lc.origin.x.0.saturating_sub(8);
                    let x1 = lc
                        .origin
                        .x
                        .0
                        .saturating_add(lc.w.0)
                        .saturating_add(8);
                    let dist = y.abs_diff(boundary);
                    if x >= x0 && x <= x1 && dist <= ICON_INSERT_GAP_HALF {
                        if best.map(|(_, _, bd)| dist < bd).unwrap_or(true) {
                            best = Some((lower, boundary, dist));
                        }
                    }
                }
            }
            lower += 1;
        }
        best.map(|(lower, boundary, _)| (lower, boundary))
    }

    /// 拖动落在图标间隙时插入指示线的绘制/脏区外接矩形。
    pub(crate) fn icon_drag_insert_line(&self) -> Option<Rect> {
        if self.icon_drag < 0 || !self.icon_drag_moved {
            return None;
        }
        let lower = self.icon_drag_insert;
        if lower < 0 || lower as usize >= ICON_COUNT {
            return None;
        }
        let c = self.icon_cell_rect(lower as usize);
        let x0 = c.origin.x.0.saturating_add(10);
        let x1 = c
            .origin
            .x
            .0
            .saturating_add(c.w.0)
            .saturating_sub(10)
            .max(x0);
        let y = self.icon_drag_insert_y;
        Some(rect(
            x0,
            y.saturating_sub(3),
            x1.saturating_sub(x0).saturating_add(1),
            6,
        ))
    }

    /// 拖动中显示的「用 X 打开」提示矩形与文案；未压住其它图标时为 None。
    pub(crate) fn icon_drag_tooltip(&self) -> Option<(Rect, &'static str)> {
        if self.icon_drag < 0 || !self.icon_drag_moved {
            return None;
        }
        let target = self.icon_drag_target;
        if target < 0 || target as usize >= ICON_COUNT {
            return None;
        }
        let label = icon_open_with_label(target as usize);
        let tw = 10 + 9 + 6 + crate::paint::text_w(label, 1) + 10;
        let th = 30u16;
        let cell = self.icon_cell_rect(target as usize);
        let a = self.icons_area();
        let mut x = cell.origin.x.0.saturating_add(cell.w.0).saturating_add(8);
        if x.saturating_add(tw) > self.screen_w {
            x = cell.origin.x.0.saturating_sub(tw.saturating_add(8));
        }
        if x.saturating_add(tw) > self.screen_w {
            x = self.screen_w.saturating_sub(tw);
        }
        let min_y = a.origin.y.0.saturating_add(4);
        let max_y = a
            .origin
            .y
            .0
            .saturating_add(a.h.0)
            .saturating_sub(th)
            .saturating_sub(4)
            .max(min_y);
        let y = cell
            .origin
            .y
            .0
            .saturating_add(cell.h.0 / 2)
            .saturating_sub(th / 2)
            .clamp(min_y, max_y);
        Some((rect(x, y, tw, th), label))
    }

    /// 把 `icon` 在排列顺序中移动到最终下标 `target`（先移除再插入）。
    fn move_icon_in_order(&mut self, icon: usize, target: usize) {
        if icon >= ICON_COUNT {
            return;
        }
        let target = target.min(ICON_COUNT - 1);
        let cur = self.order_pos(icon);
        if target == cur {
            return;
        }
        let mut arr = self.order;
        if cur < target {
            let mut k = cur;
            while k < target {
                arr[k] = arr[k + 1];
                k += 1;
            }
        } else {
            let mut k = cur;
            while k > target {
                arr[k] = arr[k - 1];
                k -= 1;
            }
        }
        arr[target] = icon as u8;
        self.order = arr;
    }

    /// 拖到两个图标间隙松手：把被拖图标插到 `before_icon` 之前，随后紧凑网格排列。
    fn insert_icon_before(&mut self, icon: usize, before_icon: usize) {
        if icon >= ICON_COUNT || before_icon >= ICON_COUNT || icon == before_icon {
            return;
        }
        let cur = self.order_pos(icon);
        let before = self.order_pos(before_icon);
        let target = if cur < before { before - 1 } else { before };
        self.move_icon_in_order(icon, target);
        self.clear_icon_positions();
    }

    /// 「自动排列图标」开启时，拖动落点换算成顺序位置并重排，图标始终紧凑铺在网格上。
    fn auto_arrange_icon_drop(&mut self, icon: usize, dropped: Rect) {
        if icon >= ICON_COUNT {
            return;
        }
        let (cols, rows) = self.icon_cols_rows();
        let a = self.icons_area();
        let cw = self.icon_size.cell_w().max(1) as usize;
        let ch = self.icon_size.cell_h().max(1) as usize;
        let col = ((dropped.origin.x.0.saturating_sub(a.origin.x.0) as usize) / cw)
            .min(cols.saturating_sub(1));
        let row = ((dropped.origin.y.0.saturating_sub(a.origin.y.0) as usize) / ch)
            .min(rows.saturating_sub(1));
        let target = (col.saturating_mul(rows).saturating_add(row)).min(ICON_COUNT - 1);
        self.move_icon_in_order(icon, target);
        self.clear_icon_positions();
    }

    /// 最大化区域 = 工作区（任务栏上沿以上）。
    pub(crate) fn max_rect(&self) -> Rect {
        rect(0, 0, self.screen_w, self.screen_h.saturating_sub(self.bar_h()))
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
        let r = self.panel_dirty_rect(self.ctx_rect());
        if self.ctx.sub != 0 {
            rect_union(r, self.panel_dirty_rect(self.ctx_flyout_rect()))
        } else {
            r
        }
    }

    pub(crate) fn control_dirty_rect(&self) -> Rect {
        self.panel_dirty_rect(self.control_panel_rect())
    }

    pub(crate) fn launcher_dirty_rect(&self) -> Rect {
        self.panel_dirty_rect(self.launcher_panel_rect())
    }

    /// Dock 悬停预览/气泡（横排时在按钮上方 132+10 / 24+8，竖排时在 Dock 内侧）
    /// 连同投影的脏矩形。
    pub(crate) fn dock_hover_dirty(&self, r: Rect) -> Rect {
        let dock = self.dock_rect();
        if rect_intersect(r, dock).is_none() {
            return r;
        }
        if self.dock_vertical() {
            // 竖排 Dock 的预览卡/气泡在 Dock 内侧（左停靠向右、右停靠向左）。
            let (x, right) = if self.dock_position() == 1 {
                (0, dock.origin.x.0.saturating_add(dock.w.0).saturating_add(250).min(self.screen_w))
            } else {
                (dock.origin.x.0.saturating_sub(250), self.screen_w)
            };
            let top = dock.origin.y.0.saturating_sub(100);
            let bottom = dock
                .origin
                .y
                .0
                .saturating_add(dock.h.0)
                .saturating_add(100)
                .min(self.screen_h);
            return rect(x, top, right.saturating_sub(x), bottom.saturating_sub(top));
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

    /// 各应用窗口可拖拽缩放到的最小尺寸；Settings 高度不低于左侧 12 项菜单高度，
    /// 避免缩太小把侧栏最后几项裁掉且侧栏本身不可滚动。
    pub(crate) fn win_min_size(&self, app: App) -> (u16, u16) {
        let area = self.max_rect();
        let (w, h) = match app {
            App::Files => (480, 300),
            App::Terminal => (300, 180),
            App::Settings => (860, Self::settings_window_h()),
            App::Calculator => (560, 560),
            App::Editor => (520, 300),
            App::About => (320, 220),
            App::Monitor => (520, 320),
            App::Browser => (520, 320),
            App::Photos => (480, 320),
            App::Store => (640, 360),
            App::Calendar => (860, 600),
            App::Music => (760, 560),
            App::Security => (860, 600),
        };
        (w.min(area.w.0), h.min(area.h.0))
    }

    /// 指针位于窗口内侧 6px 边缘/四角时返回要拖拽的边掩码；已最大化窗口返回 0。
    pub(crate) fn win_resize_edges(&self, app: App, x: u16, y: u16) -> u8 {
        let w = &self.wins[app.index()];
        if !w.open || w.minimized || w.maximized {
            return 0;
        }
        let r = self.win_rect(app);
        if !rect_contains(r, x, y) {
            return 0;
        }
        let right = r.origin.x.0.saturating_add(r.w.0);
        let bottom = r.origin.y.0.saturating_add(r.h.0);
        let mut e = 0u8;
        if x < r.origin.x.0.saturating_add(WINDOW_RESIZE_HIT) {
            e |= RESIZE_LEFT;
        }
        if x >= right.saturating_sub(WINDOW_RESIZE_HIT) {
            e |= RESIZE_RIGHT;
        }
        if y < r.origin.y.0.saturating_add(WINDOW_RESIZE_HIT) {
            e |= RESIZE_TOP;
        }
        if y >= bottom.saturating_sub(WINDOW_RESIZE_HIT) {
            e |= RESIZE_BOTTOM;
        }
        e
    }

    /// 窗口正文区（标题栏以下、边框以内）。文件、终端与编辑器使用自定义顶部栏（无独立标题行），
    /// 返回整窗内区：文件是侧栏通顶，终端是 tab 栏与窗口圆点同一行（ADR-827），
    /// 编辑器是菜单栏直接占据窗口顶行、三点并入菜单栏左端（ADR-814 续作）。
    pub(crate) fn content_rect(&self, app: App) -> Rect {
        let w = self.win_rect(app);
        if app == App::Files || app == App::Terminal || app == App::Editor {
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
    /// 窗口控制按钮/圆点的屏幕矩形。slot：0 最小化、1 最大化/还原、2 关闭。
    /// host-ui 默认 `window-button-style = 0`：左上 12px 红黄绿圆点（关闭在 x+12、最小化 x+32、最大化 x+52）；
    /// 设为 1 时改成右上 34×26 三键，总宽 106px、右边距 6px（与 window-frame.slint 对齐）。
    pub(crate) fn caption_btn_rect(&self, app: App, slot: u8) -> Rect {
        let w = self.win_rect(app);
        if self.settings_ui.display.window_button_style == 1 {
            let group_x = w
                .origin
                .x
                .0
                .saturating_add(w.w.0)
                .saturating_sub(6 + CAPTION_W * 3 + 4);
            let x = group_x.saturating_add((slot as u16).min(2).saturating_mul(CAPTION_W + 2));
            let y = if app == App::Terminal {
                // 终端无独立标题行：右上三键垂直对齐 tab 栏。
                let s = self.term_tab_strip_rect();
                s.origin.y.0 + TERM_TAB_H.saturating_sub(CAPTION_H) / 2
            } else if app == App::Editor {
                // 编辑器无独立标题行：右上三键垂直对齐菜单栏（与顶部控件同一行）。
                let mb = self.editor_menubar_rect();
                mb.origin.y.0 + crate::editor_menu::ED_MENUBAR_H.saturating_sub(CAPTION_H) / 2
            } else {
                w.origin
                    .y
                    .0
                    .saturating_add(WINDOW_TITLEBAR_H.saturating_sub(CAPTION_H) / 2)
            };
            return rect(x, y, CAPTION_W, CAPTION_H);
        }
        let idx = match slot {
            2 => 0u16, // 关闭在最左
            0 => 1u16, // 最小化居中
            _ => 2u16, // 最大化/还原在最右
        };
        if app == App::Terminal {
            // 终端无独立标题行：红黄绿三点并入 tab 栏左端，垂直对齐 tab 标签中心（ADR-827）。
            let s = self.term_tab_strip_rect();
            let cx = s.origin.x.0
                + TERM_TAB_DOT_LEFT
                + WINDOW_DOT / 2
                + idx.saturating_mul(WINDOW_DOT_PITCH);
            let cy = s.origin.y.0 + 5 + TERM_TAB_H.saturating_sub(5) / 2;
            let hit = 12u16;
            return rect(
                cx.saturating_sub(hit / 2),
                cy.saturating_sub(hit / 2),
                hit,
                hit,
            );
        }
        if app == App::Editor {
            // 编辑器无独立标题行：三点并入菜单栏左端、位于「文件 编辑」左侧，
            // 与终端共用同一圆点尺寸/步长与左边距。
            let mb = self.editor_menubar_rect();
            let cx = mb.origin.x.0
                + TERM_TAB_DOT_LEFT
                + WINDOW_DOT / 2
                + idx.saturating_mul(WINDOW_DOT_PITCH);
            let cy = mb.origin.y.0 + crate::editor_menu::ED_MENUBAR_H / 2;
            let hit = 12u16;
            return rect(
                cx.saturating_sub(hit / 2),
                cy.saturating_sub(hit / 2),
                hit,
                hit,
            );
        }
        let x = w
            .origin
            .x
            .0
            .saturating_add(WINDOW_DOT_LEFT + idx.saturating_mul(WINDOW_DOT_PITCH));
        // ADR-846：视觉圆点 12×12 不变，命中区扩大到 20×24（与相邻点 20px 步长首尾相接、不重叠）。
        let dot_x = x;
        let dot_y = w
            .origin
            .y
            .0
            .saturating_add(WINDOW_TITLEBAR_H.saturating_sub(WINDOW_DOT) / 2);
        let cx = dot_x.saturating_add(WINDOW_DOT / 2);
        let cy = dot_y.saturating_add(WINDOW_DOT / 2);
        rect(
            cx.saturating_sub(WINDOW_DOT_HIT_W / 2),
            cy.saturating_sub(WINDOW_DOT_HIT_H / 2),
            WINDOW_DOT_HIT_W,
            WINDOW_DOT_HIT_H,
        )
    }

    /// 左上三点整组是否处于悬停（host-ui 标题栏左侧 72px 区域，三个点同时显示符号）。
    pub(crate) fn caption_group_hover(&self, app: App) -> bool {
        if self.settings_ui.display.window_button_style != 0 {
            return false;
        }
        let w = self.win_rect(app);
        let (x, y) = self.ptr;
        if app == App::Terminal {
            // 终端三点区只到 tab 槽起点之前，别让悬停第一个 tab 时点亮圆点符号。
            let s = self.term_tab_strip_rect();
            return x >= w.origin.x.0
                && x < s.origin.x.0.saturating_add(TERM_TAB_LEFT)
                && y >= s.origin.y.0
                && y < s.origin.y.0.saturating_add(TERM_TAB_H)
                && self.top_app_at(x, y) == Some(app);
        }
        if app == App::Editor {
            // 编辑器三点区只到菜单栏「文件」之前，避免悬停菜单时点亮圆点符号。
            let mb = self.editor_menubar_rect();
            return x >= w.origin.x.0
                && x < mb.origin.x.0.saturating_add(crate::editor_menu::ED_MENU_DOT_AREA)
                && y >= mb.origin.y.0
                && y < mb.origin.y.0.saturating_add(crate::editor_menu::ED_MENUBAR_H)
                && self.top_app_at(x, y) == Some(app);
        }
        x >= w.origin.x.0
            && x < w.origin.x.0.saturating_add(WINDOW_DOT_AREA)
            && y >= w.origin.y.0
            && y < w.origin.y.0.saturating_add(WINDOW_TITLEBAR_H)
            && self.top_app_at(x, y) == Some(app)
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
        let bh = self.bar_h();
        let gap = if self.taskbar_style() == 1 {
            12
        } else {
            LAUNCHER_DOCK_GAP
        };
        let w = LAUNCHER_W.min(self.screen_w.saturating_sub(8));
        let h = LAUNCHER_H.min(self.screen_h.saturating_sub(bh + 16));
        let x = (self.screen_w.saturating_sub(w)) / 2;
        let y = self
            .screen_h
            .saturating_sub(bh + gap + h)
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
        let bh = self.bar_h();
        let w = CONTROL_W.min(self.screen_w);
        let h = CONTROL_H.min(self.screen_h.saturating_sub(bh + 6).max(120));
        rect(
            self.screen_w.saturating_sub(w + 10),
            self.screen_h.saturating_sub(bh + h + 6),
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
        let bh = self.bar_h();
        rect(
            self.screen_w.saturating_sub(10 + 84),
            self.screen_h.saturating_sub(bh),
            84,
            bh,
        )
    }

    pub(crate) fn taskbar_bell_rect(&self) -> Rect {
        let time = self.taskbar_time_rect();
        rect(
            time.origin.x.0.saturating_sub(4 + 32),
            time.origin.y.0 + time.h.0.saturating_sub(32) / 2,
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
        let bh = self.bar_h();
        let by = self.screen_h.saturating_sub(bh);
        rect(self.taskbar_sep_x().saturating_sub(4 + 30), by, 30, bh)
    }

    pub(crate) fn taskbar_battery_rect(&self) -> Rect {
        let pct = self.taskbar_pct_rect();
        rect(
            pct.origin.x.0.saturating_sub(4 + 32),
            pct.origin.y.0 + pct.h.0.saturating_sub(32) / 2,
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
        let bh = self.bar_h();
        rect(
            10 + 32 + 4,
            self.screen_h.saturating_sub(bh) + bh.saturating_sub(30) / 2,
            136,
            30,
        )
    }

    pub(crate) fn taskbar_desktop_rect(&self) -> Rect {
        let bh = self.bar_h();
        rect(
            10,
            self.screen_h.saturating_sub(bh) + bh.saturating_sub(32) / 2,
            32,
            32,
        )
    }

    pub(crate) fn ctx_menu_size(&self) -> (u16, u16) {
        match self.ctx.target {
            t if t >= 0 => (150, 84),
            CTX_TARGET_ICON => (ICON_CTX_W, ICON_CTX_H),
            CTX_TARGET_EDITOR => (ED_CTX_W, ED_CTX_H),
            CTX_TARGET_EDITOR_TAB => (ED_TAB_CTX_W, ED_TAB_CTX_H),
            CTX_TARGET_EDITOR_TERM => (ED_TERM_CTX_W, ED_TERM_CTX_H),
            CTX_TARGET_EDITOR_TODO => (ED_TODO_CTX_W, ED_TODO_CTX_H),
            CTX_TARGET_TERMINAL => (TERM_CTX_W, TERM_CTX_H),
            CTX_TARGET_MON_PROC => (MON_PROC_CTX_W, MON_PROC_CTX_H),
            CTX_TARGET_MON_SVC => (MON_SVC_CTX_W, MON_SVC_CTX_H),
            CTX_TARGET_MON_START => (MON_START_CTX_W, MON_START_CTX_H),
            CTX_TARGET_MON_CONN => (MON_CONN_CTX_W, MON_CONN_CTX_H),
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
        } else if self.ctx.target == CTX_TARGET_EDITOR {
            &ED_CTX_LABELS
        } else if self.ctx.target == CTX_TARGET_EDITOR_TAB {
            &ED_TAB_CTX_LABELS
        } else if self.ctx.target == CTX_TARGET_EDITOR_TERM {
            &ED_TERM_CTX_LABELS
        } else if self.ctx.target == CTX_TARGET_EDITOR_TODO {
            &ED_TODO_CTX_LABELS
        } else if self.ctx.target == CTX_TARGET_TERMINAL {
            &TERM_CTX_LABELS
        } else if self.ctx.target == CTX_TARGET_MON_PROC {
            &MON_PROC_CTX_LABELS
        } else if self.ctx.target == CTX_TARGET_MON_SVC {
            &MON_SVC_CTX_LABELS
        } else if self.ctx.target == CTX_TARGET_MON_START {
            &MON_START_CTX_LABELS
        } else if self.ctx.target == CTX_TARGET_MON_CONN {
            &MON_CONN_CTX_LABELS
        } else {
            &[
                "查看",
                "排序方式",
                "刷新",
                "新建文件夹",
                "新建文本文档",
                "在此处打开终端",
                "整理图标",
                "显示设置",
                "个性化",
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
        if self.ctx.target == CTX_TARGET_EDITOR
            || self.ctx.target == CTX_TARGET_EDITOR_TAB
            || self.ctx.target == CTX_TARGET_EDITOR_TERM
            || self.ctx.target == CTX_TARGET_EDITOR_TODO
        {
            let seps: &[usize] = if self.ctx.target == CTX_TARGET_EDITOR_TAB {
                &ED_TAB_CTX_SEPS
            } else if self.ctx.target == CTX_TARGET_EDITOR_TERM {
                &ED_TERM_CTX_SEPS
            } else if self.ctx.target == CTX_TARGET_EDITOR_TODO {
                &ED_TODO_CTX_SEPS
            } else {
                &ED_CTX_SEPS
            };
            let mut ns = 0u16;
            for &s in seps {
                if s < i {
                    ns += 1;
                }
            }
            return 6 + i as u16 * CTX_ROW_H + ns * CTX_SEP_H;
        }
        if self.ctx.target == CTX_TARGET_TERMINAL {
            let mut seps = 0u16;
            for &s in &TERM_CTX_SEPS {
                if s < i {
                    seps += 1;
                }
            }
            return 6 + i as u16 * CTX_ROW_H + seps * CTX_SEP_H;
        }
        if is_monitor_ctx_target(self.ctx.target) {
            let mut seps = 0u16;
            for &s in monitor_ctx_seps(self.ctx.target) {
                if s < i {
                    seps += 1;
                }
            }
            return 6 + i as u16 * CTX_ROW_H + seps * CTX_SEP_H;
        }
        // 桌面菜单行偏移（相对菜单顶，含 6px 内边距与 9px 分隔条）。
        let mut sep_count = 0u16;
        for &s in &DESKTOP_CTX_SEPS {
            if s < i {
                sep_count += 1;
            }
        }
        6 + i as u16 * CTX_ROW_H + sep_count * CTX_SEP_H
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

    /// ADR-845：进程菜单二级 flyout 面板矩形（优先贴主菜单右缘，越界翻到左侧，夹在监视器内容区内）。
    pub(crate) fn mon_ctx_flyout_rect(&self) -> Rect {
        if !self.ctx.open || self.ctx.target != CTX_TARGET_MON_PROC || self.ctx.sub == 0 {
            return rect(0, 0, 0, 0);
        }
        let (w, h) = mon_sub_size(self.ctx.sub);
        if w == 0 || h == 0 {
            return rect(0, 0, 0, 0);
        }
        let main = self.ctx_rect();
        let parent = self.ctx_item_rect(mon_sub_parent_index(self.ctx.sub));
        let c = self.content_rect(App::Monitor);
        let c_right = c.origin.x.0 + c.w.0;
        let c_bottom = c.origin.y.0 + c.h.0;
        let mut x = main.origin.x.0 + main.w.0;
        if x + w > c_right {
            x = main.origin.x.0.saturating_sub(w).max(c.origin.x.0);
        }
        if x + w > c_right {
            x = c_right.saturating_sub(w).max(c.origin.x.0);
        }
        let max_y = c_bottom.saturating_sub(h).max(c.origin.y.0);
        // ADR-848：flyout 面板上下各有 6px 内边距，顶边按父项行顶减去内边距，
        // 让第一条子项与父项行在同一水平线上（避免二级菜单看起来向下漂移 6px）。
        let y = parent
            .origin
            .y
            .0
            .saturating_sub(6)
            .min(max_y)
            .max(c.origin.y.0);
        rect(x, y, w, h)
    }

    /// 二级子菜单某行的顶部偏移。
    pub(crate) fn mon_sub_item_offset(&self, i: usize) -> u16 {
        let mut seps = 0u16;
        for &s in mon_sub_seps(self.ctx.sub) {
            if s < i {
                seps += 1;
            }
        }
        6 + i as u16 * CTX_ROW_H + seps * CTX_SEP_H
    }

    /// 二级子菜单某行矩形。
    pub(crate) fn mon_sub_item_rect(&self, i: usize) -> Rect {
        let r = self.mon_ctx_flyout_rect();
        rect(
            r.origin.x.0 + 4,
            r.origin.y.0 + self.mon_sub_item_offset(i),
            r.w.0.saturating_sub(8),
            CTX_ROW_H,
        )
    }

    /// 二级子菜单命中行。
    pub(crate) fn mon_sub_item_at(&self, x: u16, y: u16) -> Option<usize> {
        if self.ctx.sub == 0 {
            return None;
        }
        let n = mon_sub_labels(self.ctx.sub).len();
        let mut i = 0usize;
        while i < n {
            if rect_contains(self.mon_sub_item_rect(i), x, y) {
                return Some(i);
            }
            i += 1;
        }
        None
    }

    /// 当前右键菜单（监视器进程 / 桌面）二级子菜单标签。
    pub(crate) fn ctx_sub_labels(&self) -> &'static [&'static str] {
        match self.ctx.target {
            CTX_TARGET_MON_PROC => mon_sub_labels(self.ctx.sub),
            CTX_TARGET_DESKTOP => desktop_sub_labels(self.ctx.sub),
            _ => &[],
        }
    }

    /// 当前右键菜单二级 flyout 面板矩形（监视器夹在窗口内容区，桌面夹在工作区）。
    pub(crate) fn ctx_flyout_rect(&self) -> Rect {
        if !self.ctx.open || self.ctx.sub == 0 {
            return rect(0, 0, 0, 0);
        }
        if self.ctx.target == CTX_TARGET_MON_PROC {
            return self.mon_ctx_flyout_rect();
        }
        if self.ctx.target != CTX_TARGET_DESKTOP {
            return rect(0, 0, 0, 0);
        }
        let (w, h) = desktop_sub_size(self.ctx.sub);
        if w == 0 || h == 0 {
            return rect(0, 0, 0, 0);
        }
        let main = self.ctx_rect();
        let parent = self.ctx_item_rect(desktop_sub_parent_index(self.ctx.sub));
        let max_x = self.screen_w.saturating_sub(w);
        let mut x = main.origin.x.0 + main.w.0;
        if x > max_x {
            x = main.origin.x.0.saturating_sub(w);
        }
        if x > max_x {
            x = max_x;
        }
        let work_h = self.screen_h.saturating_sub(self.bar_h());
        let max_y = work_h.saturating_sub(h);
        let y = parent
            .origin
            .y
            .0
            .saturating_sub(6)
            .min(max_y);
        rect(x, y, w, h)
    }

    /// 当前二级子菜单某行的顶部偏移。
    pub(crate) fn ctx_sub_item_offset(&self, i: usize) -> u16 {
        if self.ctx.target == CTX_TARGET_MON_PROC {
            return self.mon_sub_item_offset(i);
        }
        let mut seps = 0u16;
        for &s in desktop_sub_seps(self.ctx.sub) {
            if s < i {
                seps += 1;
            }
        }
        6 + i as u16 * CTX_ROW_H + seps * CTX_SEP_H
    }

    /// 当前二级子菜单某行矩形。
    pub(crate) fn ctx_sub_item_rect(&self, i: usize) -> Rect {
        let r = self.ctx_flyout_rect();
        rect(
            r.origin.x.0 + 4,
            r.origin.y.0 + self.ctx_sub_item_offset(i),
            r.w.0.saturating_sub(8),
            CTX_ROW_H,
        )
    }

    /// 当前二级子菜单命中行。
    pub(crate) fn ctx_sub_item_at(&self, x: u16, y: u16) -> Option<usize> {
        if self.ctx.sub == 0 {
            return None;
        }
        let n = self.ctx_sub_labels().len();
        let mut i = 0usize;
        while i < n {
            if rect_contains(self.ctx_sub_item_rect(i), x, y) {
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

    /// 文件侧栏 8 行（桌面/文档/下载/图片/音乐 + 系统盘/可写卷 /w + 网络）。
    pub(crate) fn files_sidebar_rect(&self, i: usize) -> Rect {
        let w = self.files_win();
        let (y, x) = match i {
            0..=4 => (w.origin.y.0 + 46 + i as u16 * 35, w.origin.x.0 + 16),
            5 | 6 => (w.origin.y.0 + 271 + (i - 5) as u16 * 35, w.origin.x.0 + 16),
            _ => (w.origin.y.0 + 391, w.origin.x.0 + 16),
        };
        rect(x, y, FILES_SIDEBAR_W - 32, 34)
    }

    /// 侧栏第 `i` 行映射到的目录（0 桌面 / 1 文档 / 2 下载 / 3 图片 / 4 音乐 / 5 系统盘 / 6 可写卷 /w / 7 网络）。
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

    /// 绘制和命中共用右侧 14px 热区。滑块收窄时热区不变。
    fn files_scroll_rail(&self) -> Rect {
        let c = self.files_card_rect();
        let top = self.files_row_rect(0).origin.y.0;
        let bottom = self.files_footer_rect().origin.y.0.saturating_sub(2);
        rect(c.origin.x.0 + c.w.0.saturating_sub(14), top, 14, bottom.saturating_sub(top))
    }

    /// 当前列表区最多能完整显示多少行。
    pub(crate) fn files_max_rows(&self) -> usize {
        (self.files_scroll_rail().h.0 / self.files_row_height().max(1)) as usize
    }

    fn files_scroll_at(&self, x: u16, y: u16) -> Option<Rect> {
        let rail = self.files_scroll_rail();
        if !rect_contains(rail, x, y) {
            return None;
        }
        let rows = self.files_max_rows();
        (rows > 0 && self.files.visible_len() > rows).then_some(rail)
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

    pub(crate) fn monitor_wide(&self) -> bool {
        self.monitor_body_rect().w.0 >= 900
    }

    pub(crate) fn monitor_tabs_rect(&self) -> Rect {
        let c = self.content_rect(App::Monitor);
        // ADR-835：九页（进程 | 性能 | 服务 | 启动 | 连接 | 历史 | 组件 | 设置 | 关于），每页 58 → 522。
        rect(
            c.origin.x.0 + 14,
            c.origin.y.0 + 10,
            58 * MON_TAB_COUNT as u16,
            28,
        )
    }

    pub(crate) fn monitor_tab_rect(&self, i: usize) -> Rect {
        let r = self.monitor_tabs_rect();
        let n = MON_TAB_COUNT as u16;
        let w = r.w.0 / n;
        let x = r.origin.x.0 + w * i as u16;
        rect(
            x,
            r.origin.y.0,
            if i + 1 == MON_TAB_COUNT {
                r.w.0.saturating_sub(w * (i as u16))
            } else {
                w
            },
            r.h.0,
        )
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

    // ---- ADR-835：进程页 5 张仪表卡（ADR-847 删除右侧本机配置栏） ----

    pub(crate) fn monitor_proc_gauge_rect(&self, i: usize) -> Rect {
        let b = self.monitor_body_rect();
        let gap = 8u16;
        let w = b.w.0.saturating_sub(gap * 4) / 5;
        let x = b.origin.x.0 + i as u16 * (w + gap);
        rect(
            x,
            b.origin.y.0,
            if i == 4 {
                b.w.0.saturating_sub((w + gap) * 4)
            } else {
                w
            },
            64,
        )
    }

    /// ADR-842/847：进程页主表外框卡片。宽布局删除本机配置侧栏后铺满正文宽度。
    pub(crate) fn monitor_proc_card_rect(&self) -> Rect {
        let b = self.monitor_body_rect();
        if self.monitor_wide() {
            rect(
                b.origin.x.0,
                b.origin.y.0 + 72,
                b.w.0,
                b.h.0.saturating_sub(72 + 42),
            )
        } else {
            rect(
                b.origin.x.0 + 8,
                b.origin.y.0,
                b.w.0.saturating_sub(16),
                b.h.0.saturating_sub(42),
            )
        }
    }

    pub(crate) fn monitor_head_rect(&self, which: usize) -> Rect {
        let card = self.monitor_proc_card_rect();
        let inner = rect(
            card.origin.x.0 + 10,
            card.origin.y.0 + 8,
            card.w.0.saturating_sub(20),
            20,
        );
        let right = inner.origin.x.0 + inner.w.0 - 8;
        if self.monitor_wide() {
            // ADR-835 宽布局 11 列：名称 | CPU | 内存 | 磁盘读 | 磁盘写 | I/O | GPU | 网络 | 线程 | 状态 | PID
            let pid = rect(right.saturating_sub(40), inner.origin.y.0, 40, inner.h.0);
            let status = rect(
                pid.origin.x.0.saturating_sub(4 + 52),
                inner.origin.y.0,
                52,
                inner.h.0,
            );
            let threads = rect(
                status.origin.x.0.saturating_sub(4 + 40),
                inner.origin.y.0,
                40,
                inner.h.0,
            );
            let net = rect(
                threads.origin.x.0.saturating_sub(4 + 62),
                inner.origin.y.0,
                62,
                inner.h.0,
            );
            let gpu = rect(
                net.origin.x.0.saturating_sub(4 + 40),
                inner.origin.y.0,
                40,
                inner.h.0,
            );
            let io = rect(
                gpu.origin.x.0.saturating_sub(4 + 62),
                inner.origin.y.0,
                62,
                inner.h.0,
            );
            let dw = rect(
                io.origin.x.0.saturating_sub(4 + 62),
                inner.origin.y.0,
                62,
                inner.h.0,
            );
            let dr = rect(
                dw.origin.x.0.saturating_sub(4 + 62),
                inner.origin.y.0,
                62,
                inner.h.0,
            );
            let mem = rect(
                dr.origin.x.0.saturating_sub(4 + 64),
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
            return match which {
                0 => rect(
                    inner.origin.x.0 + 8,
                    inner.origin.y.0,
                    cpu.origin.x.0.saturating_sub(inner.origin.x.0 + 8),
                    inner.h.0,
                ),
                1 => cpu,
                2 => mem,
                3 => dr,
                4 => dw,
                5 => io,
                6 => gpu,
                7 => net,
                8 => threads,
                9 => status,
                10 => pid,
                _ => inner,
            };
        }
        // 窄布局六列（名称 | CPU | 内存 | 线程 | 状态 | PID），从右往左排。
        let pid = rect(right.saturating_sub(44), inner.origin.y.0, 44, inner.h.0);
        let status = rect(
            pid.origin.x.0.saturating_sub(4 + 48),
            inner.origin.y.0,
            48,
            inner.h.0,
        );
        let threads = rect(
            status.origin.x.0.saturating_sub(4 + 44),
            inner.origin.y.0,
            44,
            inner.h.0,
        );
        let mem = rect(
            threads.origin.x.0.saturating_sub(4 + 64),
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
            3 => threads,
            4 => status,
            5 => pid,
            _ => inner,
        }
    }

    /// 进程表 PID 列下标（宽布局 10，窄布局 5；ADR-835）。
    pub(crate) fn monitor_proc_pid_col(&self) -> usize {
        if self.monitor_wide() {
            10
        } else {
            5
        }
    }

    pub(crate) fn monitor_list_rect(&self) -> Rect {
        let b = self.monitor_body_rect();
        match self.monitor.tab {
            MON_TAB_HIST if self.monitor.hist30_on() => rect(
                b.origin.x.0,
                b.origin.y.0 + 118,
                b.w.0,
                b.h.0.saturating_sub(118 + 38),
            ),
            MON_TAB_PROCS => {
                let card = self.monitor_proc_card_rect();
                rect(
                    card.origin.x.0 + 10,
                    card.origin.y.0 + 32,
                    card.w.0.saturating_sub(20),
                    card.h.0.saturating_sub(32 + 8),
                )
            }
            _ => rect(
                b.origin.x.0,
                b.origin.y.0 + 22,
                b.w.0,
                b.h.0.saturating_sub(22 + 38),
            ),
        }
    }

    pub(crate) fn monitor_row_rect(&self, i: usize) -> Rect {
        let l = self.monitor_list_rect();
        rect(l.origin.x.0, l.origin.y.0 + i as u16 * 26, l.w.0, 26)
    }

    /// ADR-836：监视器底栏 24px 内容带（按钮与底栏文字共用），在分隔线与窗口内容底之间垂直居中。
    /// 分隔线 = body 底 - 36；band 上下各留 12px（band 底到窗口内容底正好 12px）。
    pub(crate) fn monitor_footer_band_rect(&self) -> Rect {
        let b = self.monitor_body_rect();
        rect(
            b.origin.x.0 + 12,
            b.origin.y.0 + b.h.0.saturating_sub(24),
            b.w.0.saturating_sub(24),
            24,
        )
    }

    pub(crate) fn monitor_end_btn_rect(&self) -> Rect {
        let band = self.monitor_footer_band_rect();
        rect(band.origin.x.0 + band.w.0.saturating_sub(96), band.origin.y.0, 96, 24)
    }

    pub(crate) fn monitor_perf_card_rect(&self, i: usize) -> Rect {
        let b = self.monitor_body_rect();
        let gap = 10u16;
        // ADR-832 窄布局：5 张卡片（上行 3：CPU/内存/磁盘；下行 2：网络/GPU 温度）。
        let h = b.h.0.saturating_sub(gap) / 2;
        if i < 3 {
            let w = b.w.0.saturating_sub(gap * 2) / 3;
            let x = b.origin.x.0 + i as u16 * (w + gap);
            rect(
                x,
                b.origin.y.0,
                if i == 2 {
                    b.w.0.saturating_sub((w + gap) * 2)
                } else {
                    w
                },
                h,
            )
        } else {
            let w = b.w.0.saturating_sub(gap) / 2;
            let k = (i - 3) as u16;
            rect(
                b.origin.x.0 + k * (w + gap),
                b.origin.y.0 + h + gap,
                if k == 1 {
                    b.w.0.saturating_sub(w + gap)
                } else {
                    w
                },
                b.h.0.saturating_sub(h + gap),
            )
        }
    }

    // ---- ADR-835：性能页左侧设备栏 + 右侧面板几何 ----

    pub(crate) fn monitor_perf_rail_rect(&self) -> Rect {
        let b = self.monitor_body_rect();
        rect(b.origin.x.0, b.origin.y.0, 190, b.h.0)
    }

    pub(crate) fn monitor_perf_dev_rect(&self, i: usize) -> Rect {
        let r = self.monitor_perf_rail_rect();
        let h = r.h.0 / self.monitor.perf_device_count().max(1) as u16;
        rect(r.origin.x.0, r.origin.y.0 + i as u16 * h, r.w.0, h)
    }

    pub(crate) fn monitor_perf_panel_rect(&self) -> Rect {
        let b = self.monitor_body_rect();
        rect(
            b.origin.x.0 + 198,
            b.origin.y.0,
            b.w.0.saturating_sub(198),
            b.h.0,
        )
    }

    /// 性能页「概览 / 详情」分段控件（ADR-847：紧邻设备名右侧）。
    pub(crate) fn monitor_perf_view_rect(&self) -> Rect {
        let p = self.monitor_perf_panel_rect();
        let dev = self.monitor.perf_dev() as usize;
        let name = MOCK_DEVICES[dev.min(MOCK_DEV_COUNT - 1)].name;
        let x = p
            .origin
            .x
            .0
            .saturating_add(4 + 14)
            .saturating_add(text_w(name, 2));
        rect(
            x.min(p.origin.x.0 + p.w.0.saturating_sub(320)),
            p.origin.y.0,
            104,
            26,
        )
    }

    /// ADR-847：概览页主曲线卡片。
    pub(crate) fn monitor_perf_chart_rect(&self) -> Rect {
        let p = self.monitor_perf_panel_rect();
        rect(
            p.origin.x.0,
            p.origin.y.0 + 38,
            p.w.0,
            p.h.0.saturating_sub(38 + 10 + 154 + 6),
        )
    }

    /// 概览主曲线绘图区（hover 命中与绘制共用，ADR-847）。
    pub(crate) fn monitor_perf_overview_plot_rect(&self) -> Rect {
        let ch = self.monitor_perf_chart_rect();
        rect(
            ch.origin.x.0 + 44,
            ch.origin.y.0 + 28,
            ch.w.0.saturating_sub(44 + 16),
            ch.h.0.saturating_sub(28 + 20),
        )
    }

    pub(crate) fn monitor_perf_stats_rect(&self) -> Rect {
        let p = self.monitor_perf_panel_rect();
        let ch = self.monitor_perf_chart_rect();
        let y = ch.origin.y.0 + ch.h.0 + 10;
        rect(
            p.origin.x.0,
            y,
            p.w.0,
            p.origin
                .y
                .0
                .saturating_add(p.h.0)
                .saturating_sub(4)
                .saturating_sub(y),
        )
    }

    /// 详情页设备档案卡（替代原概览主图，ADR-847）。
    pub(crate) fn monitor_perf_info_rect(&self) -> Rect {
        let p = self.monitor_perf_panel_rect();
        rect(
            p.origin.x.0,
            p.origin.y.0 + 38,
            p.w.0,
            120,
        )
    }

    /// 详情页双曲线卡片：`i = 0` 左（温度 / 主指标），`i = 1` 右（功耗 / 次指标）。
    pub(crate) fn monitor_perf_detail_chart_rect(&self, i: usize) -> Rect {
        let p = self.monitor_perf_panel_rect();
        let info = self.monitor_perf_info_rect();
        let gap = 10u16;
        let w = p.w.0.saturating_sub(gap) / 2;
        let x = p.origin.x.0 + (i.min(1) as u16) * (w + gap);
        rect(
            x,
            info.origin.y.0 + info.h.0 + 26,
            if i == 1 {
                (p.origin.x.0 + p.w.0).saturating_sub(x)
            } else {
                w
            },
            118,
        )
    }

    /// 详情页单张曲线绘图区（hover 命中与绘制共用，ADR-847）。
    pub(crate) fn monitor_perf_detail_plot_rect(&self, i: usize) -> Rect {
        let c = self.monitor_perf_detail_chart_rect(i);
        rect(
            c.origin.x.0 + 12,
            c.origin.y.0 + 24,
            c.w.0.saturating_sub(24),
            c.h.0.saturating_sub(24 + 18),
        )
    }

    /// 详情页底部「内部传感器 / 详细指标」卡。
    pub(crate) fn monitor_perf_sensors_rect(&self) -> Rect {
        let p = self.monitor_perf_panel_rect();
        let c0 = self.monitor_perf_detail_chart_rect(0);
        let y = c0.origin.y.0 + c0.h.0 + 8;
        rect(
            p.origin.x.0,
            y,
            p.w.0,
            p.origin
                .y
                .0
                .saturating_add(p.h.0)
                .saturating_sub(4)
                .saturating_sub(y),
        )
    }

    /// ADR-847：鼠标所在图表卡片（命中绘图区才返回），供悬停脏区与 tooltip 共用。
    pub(crate) fn monitor_perf_chart_hover_rect(&self, x: u16, y: u16) -> Option<Rect> {
        if self.top_app_at(x, y) != Some(App::Monitor)
            || self.monitor.tab != MON_TAB_PERF
            || !self.monitor_wide()
            || self.monitor.detail_open()
        {
            return None;
        }
        if self.monitor.perf_view() == 0 {
            let pl = self.monitor_perf_overview_plot_rect();
            if rect_contains(pl, x, y) {
                return Some(self.monitor_perf_chart_rect());
            }
            return None;
        }
        let mut i = 0usize;
        while i < 2 {
            let pl = self.monitor_perf_detail_plot_rect(i);
            if rect_contains(pl, x, y) {
                return Some(self.monitor_perf_detail_chart_rect(i));
            }
            i += 1;
        }
        None
    }

    /// 进程页底栏小按钮：0 = 树状/平铺，1 = 优先级，2 = 亲和性。
    pub(crate) fn monitor_proc_btn_rect(&self, which: usize) -> Rect {
        // ADR-836：按钮 y 复用底栏内容带（与底栏文字同一垂直中轴）。
        let band = self.monitor_footer_band_rect();
        let y = band.origin.y.0;
        let end_x = band.origin.x.0 + band.w.0.saturating_sub(96);
        let aff_x = end_x.saturating_sub(4 + 56);
        let prio_x = aff_x.saturating_sub(4 + 56);
        let tree_x = prio_x.saturating_sub(4 + 46);
        match which {
            0 => rect(tree_x, y, 46, 24),
            1 => rect(prio_x, y, 56, 24),
            _ => rect(aff_x, y, 56, 24),
        }
    }

    /// 服务 / 启动 / 连接页底栏主按钮（与「结束任务」同位置：右下 96×24）。
    pub(crate) fn monitor_foot_btn_rect(&self) -> Rect {
        self.monitor_end_btn_rect()
    }

    /// 服务页列头（ADR-835 宽布局 6 列）：0 服务、1 名称、2 PID、3 状态、4 启动类型、5 描述。
    pub(crate) fn monitor_svc_head_rect(&self, which: usize) -> Rect {
        let b = self.monitor_body_rect();
        let inner = rect(b.origin.x.0, b.origin.y.0.saturating_sub(2), b.w.0, 20);
        let right = inner.origin.x.0 + inner.w.0 - 8;
        if self.monitor_wide() {
            // 物理顺序从左到右：服务 | 名称 | PID | 状态 | 启动类型 | 描述（ADR-835 截图 3）。
            let x0 = inner.origin.x.0 + 12;
            let right = inner.origin.x.0 + inner.w.0 - 12;
            let name = rect(x0, inner.origin.y.0, 176, inner.h.0);
            let code = rect(name.origin.x.0 + 176 + 6, inner.origin.y.0, 100, inner.h.0);
            let pid = rect(code.origin.x.0 + 100 + 6, inner.origin.y.0, 44, inner.h.0);
            let st = rect(pid.origin.x.0 + 44 + 6, inner.origin.y.0, 80, inner.h.0);
            let kind = rect(st.origin.x.0 + 80 + 6, inner.origin.y.0, 112, inner.h.0);
            let desc_x = kind.origin.x.0 + 112 + 8;
            let desc = rect(
                desc_x,
                inner.origin.y.0,
                right.saturating_sub(desc_x),
                inner.h.0,
            );
            return match which {
                0 => name,
                1 => code,
                2 => pid,
                3 => st,
                4 => kind,
                _ => desc,
            };
        }
        let pid = rect(right.saturating_sub(44), inner.origin.y.0, 44, inner.h.0);
        let kind = rect(pid.origin.x.0.saturating_sub(4 + 68), inner.origin.y.0, 68, inner.h.0);
        let st = rect(kind.origin.x.0.saturating_sub(4 + 52), inner.origin.y.0, 52, inner.h.0);
        match which {
            0 => rect(
                inner.origin.x.0 + 8,
                inner.origin.y.0,
                st.origin.x.0.saturating_sub(inner.origin.x.0 + 8),
                inner.h.0,
            ),
            1 => st,
            2 => kind,
            _ => pid,
        }
    }

    /// 启动页列头（ADR-835 宽布局 6 列）：0 名称、1 发布者、2 状态、3 位置、4 触发器、5 命令。
    pub(crate) fn monitor_startup_head_rect(&self, which: usize) -> Rect {
        let b = self.monitor_body_rect();
        let inner = rect(b.origin.x.0, b.origin.y.0.saturating_sub(2), b.w.0, 20);
        let right = inner.origin.x.0 + inner.w.0 - 12;
        if self.monitor_wide() {
            let x0 = inner.origin.x.0 + 12;
            let name = rect(x0, inner.origin.y.0, 200, inner.h.0);
            let pubr = rect(name.origin.x.0 + 200 + 4, inner.origin.y.0, 168, inner.h.0);
            let st = rect(pubr.origin.x.0 + 168 + 4, inner.origin.y.0, 56, inner.h.0);
            let loc = rect(st.origin.x.0 + 56 + 4, inner.origin.y.0, 128, inner.h.0);
            let trig = rect(loc.origin.x.0 + 128 + 4, inner.origin.y.0, 96, inner.h.0);
            let cmd = rect(
                trig.origin.x.0 + 96 + 4,
                inner.origin.y.0,
                right.saturating_sub(trig.origin.x.0 + 96 + 4),
                inner.h.0,
            );
            return match which {
                0 => name,
                1 => pubr,
                2 => st,
                3 => loc,
                4 => trig,
                _ => cmd,
            };
        }
        let st = rect(right.saturating_sub(56), inner.origin.y.0, 56, inner.h.0);
        let pubr = rect(st.origin.x.0.saturating_sub(4 + 104), inner.origin.y.0, 104, inner.h.0);
        match which {
            0 => rect(
                inner.origin.x.0 + 8,
                inner.origin.y.0,
                pubr.origin.x.0.saturating_sub(inner.origin.x.0 + 8),
                inner.h.0,
            ),
            1 => pubr,
            2 => st,
            _ => inner,
        }
    }

    /// 连接页列头（ADR-835 宽布局 8 列）：0 进程、1 PID、2 协议、3 本地地址、4 本地端口、
    /// 5 远程地址、6 远程端口、7 状态。
    pub(crate) fn monitor_conn_head_rect(&self, which: usize) -> Rect {
        let b = self.monitor_body_rect();
        let inner = rect(b.origin.x.0, b.origin.y.0.saturating_sub(2), b.w.0, 20);
        let y = inner.origin.y.0;
        let h = inner.h.0;
        let x0 = inner.origin.x.0 + 12;
        let proc = rect(x0, y, 124, h);
        let pid = rect(x0 + 124 + 4, y, 40, h);
        let proto = rect(pid.origin.x.0 + 40 + 4, y, 66, h);
        let local = rect(proto.origin.x.0 + 66 + 4, y, 150, h);
        let lport = rect(local.origin.x.0 + 150 + 4, y, 64, h);
        let remote = rect(lport.origin.x.0 + 64 + 4, y, 168, h);
        let rport = rect(remote.origin.x.0 + 168 + 4, y, 64, h);
        let right = inner.origin.x.0 + inner.w.0 - 4;
        let state = rect(
            rport.origin.x.0 + 64 + 4,
            y,
            right.saturating_sub(rport.origin.x.0 + 64 + 4),
            h,
        );
        match which {
            0 => proc,
            1 => pid,
            2 => proto,
            3 => local,
            4 => lport,
            5 => remote,
            6 => rport,
            _ => state,
        }
    }

    // ---- ADR-835：历史页最近视图几何（读数条 / 双轴图 / 范围条 / 最新进程）----

    pub(crate) fn monitor_hist_chips_rect(&self) -> Rect {
        let b = self.monitor_body_rect();
        rect(b.origin.x.0, b.origin.y.0.saturating_sub(2), b.w.0, 26)
    }

    /// ADR-850：历史读数条内容区（22px 高），在 26px 行盒内上下各留 2px 垂直居中。
    pub(crate) fn monitor_hist_chips_content_rect(&self) -> Rect {
        let r = self.monitor_hist_chips_rect();
        rect(
            r.origin.x.0,
            r.origin.y.0 + r.h.0.saturating_sub(22) / 2,
            r.w.0,
            22,
        )
    }

    pub(crate) fn monitor_hist_chart_rect(&self) -> Rect {
        let b = self.monitor_body_rect();
        let h = (b.h.0 * 40 / 100).clamp(150, 220);
        rect(b.origin.x.0, b.origin.y.0 + 30, b.w.0, h)
    }

    /// ADR-849：历史最近视图双轴折线绘图区；左右各留 58px、上 38px、下 28px，
    /// 保证左右 Y 轴数字与底部时间刻度都完整落在图表卡片描边之内。
    pub(crate) fn monitor_hist_chart_plot_rect(&self) -> Rect {
        let c = self.monitor_hist_chart_rect();
        rect(
            c.origin.x.0 + 58,
            c.origin.y.0 + 38,
            c.w.0.saturating_sub(116),
            c.h.0.saturating_sub(38 + 28),
        )
    }

    pub(crate) fn monitor_hist_range_row_rect(&self) -> Rect {
        let b = self.monitor_body_rect();
        let ch = self.monitor_hist_chart_rect();
        rect(
            b.origin.x.0,
            ch.origin.y.0 + ch.h.0 + 6,
            b.w.0,
            26,
        )
    }

    /// ADR-848：历史页时间窗口下拉按钮（X 轴下方左侧「40 秒 ∨」）；
    /// ADR-850：在 26px 范围行内上下各留 2px 垂直居中。
    pub(crate) fn monitor_hist_window_btn_rect(&self) -> Rect {
        let rr = self.monitor_hist_range_row_rect();
        rect(
            rr.origin.x.0,
            rr.origin.y.0 + rr.h.0.saturating_sub(22) / 2,
            86,
            22,
        )
    }

    /// ADR-848：时间窗口下拉面板（4 项 26px 行高 + 上下 4px 内边距）。
    pub(crate) fn monitor_hist_window_menu_rect(&self) -> Rect {
        let btn = self.monitor_hist_window_btn_rect();
        let b = self.monitor_body_rect();
        let h = 4 * 26 + 8;
        let below = btn.origin.y.0 + btn.h.0 + 4;
        let y = if below + h <= b.origin.y.0 + b.h.0 {
            below
        } else {
            btn.origin.y.0.saturating_sub(4 + h).max(b.origin.y.0)
        };
        rect(btn.origin.x.0, y, 96, h)
    }

    /// ADR-848：时间窗口下拉第 `i` 行。
    pub(crate) fn monitor_hist_window_item_rect(&self, i: usize) -> Rect {
        let r = self.monitor_hist_window_menu_rect();
        rect(
            r.origin.x.0 + 4,
            r.origin.y.0 + 4 + i as u16 * 26,
            r.w.0.saturating_sub(8),
            26,
        )
    }

    /// ADR-848：时间窗口下拉行命中。
    pub(crate) fn monitor_hist_window_item_at(&self, x: u16, y: u16) -> Option<usize> {
        let mut i = 0usize;
        while i < crate::apps::monitor::HIST_WINDOWS.len() {
            if rect_contains(self.monitor_hist_window_item_rect(i), x, y) {
                return Some(i);
            }
            i += 1;
        }
        None
    }

    /// ADR-842：历史页「最新的进程」外框卡片，向下包住页脚说明与最近/30 天切换按钮。
    pub(crate) fn monitor_hist_latest_card_rect(&self) -> Rect {
        let b = self.monitor_body_rect();
        let rr = self.monitor_hist_range_row_rect();
        let top = rr.origin.y.0 + rr.h.0 + 6;
        let bottom = b.origin.y.0 + b.h.0.saturating_sub(4);
        rect(
            b.origin.x.0,
            top,
            b.w.0,
            bottom.saturating_sub(top),
        )
    }

    pub(crate) fn monitor_hist_latest_rect(&self) -> Rect {
        let card = self.monitor_hist_latest_card_rect();
        let b = self.monitor_body_rect();
        let top = card.origin.y.0 + 10;
        let bottom = b.origin.y.0 + b.h.0.saturating_sub(36);
        rect(
            card.origin.x.0 + 12,
            top,
            card.w.0.saturating_sub(24),
            bottom.saturating_sub(top),
        )
    }

    /// 历史页底栏切换按钮：0 = 最近，1 = 30 天（左下两枚 64×22，位于最新进程卡片内边距内）。
    pub(crate) fn monitor_hist_range_rect(&self, which: usize) -> Rect {
        let b = self.monitor_body_rect();
        let y = b.origin.y.0 + b.h.0 - 32;
        rect(b.origin.x.0 + 12 + which as u16 * 70, y, 64, 22)
    }

    /// 历史页 30 天模式顶部的趋势图区域（标题 + 双柱图 + 端点标签）。
    pub(crate) fn monitor_hist30_chart_rect(&self) -> Rect {
        let b = self.monitor_body_rect();
        rect(b.origin.x.0, b.origin.y.0.saturating_sub(2), b.w.0, 84)
    }

    // ---- ADR-835：组件 / 设置页几何（左分类栏 + 右卡片列表）----

    /// ADR-857：左侧导航（132px）+ 固定 8px 间隙 + 右侧卡片列（上限 720px）作为一个整体，
    /// 在正文区域内左右居中；宽屏组宽固定 860px、左右留白相等，窄屏卡片列收缩使组宽等于正文宽。
    pub(crate) fn monitor_cfg_group_rect(&self) -> Rect {
        let b = self.monitor_body_rect();
        let ledge = MON_CFG_NAV_W.saturating_add(MON_CFG_NAV_GAP);
        let card_w = b.w.0.saturating_sub(ledge).min(MON_CFG_CARD_MAX_W);
        let total_w = ledge.saturating_add(card_w);
        let x = b.origin.x.0 + b.w.0.saturating_sub(total_w) / 2;
        rect(x, b.origin.y.0, total_w, b.h.0)
    }

    pub(crate) fn monitor_cfg_nav_rect(&self) -> Rect {
        let g = self.monitor_cfg_group_rect();
        rect(g.origin.x.0, g.origin.y.0, MON_CFG_NAV_W, g.h.0)
    }

    pub(crate) fn monitor_cfg_nav_item_rect(&self, i: usize) -> Rect {
        let n = self.monitor_cfg_nav_rect();
        rect(
            n.origin.x.0,
            n.origin.y.0 + i as u16 * 32,
            n.w.0,
            30,
        )
    }

    /// ADR-857：导航栏右侧可用区域：从居中后的导航栏右缘 + 8px 间隙直到正文右缘；
    /// 卡片列在其中的左缘开始（宽度见 `monitor_cfg_panel_rect`），整体由 `monitor_cfg_group_rect` 居中。
    pub(crate) fn monitor_cfg_pane_rect(&self) -> Rect {
        let b = self.monitor_body_rect();
        let nav = self.monitor_cfg_nav_rect();
        let x = nav.origin.x.0 + nav.w.0 + MON_CFG_NAV_GAP;
        rect(
            x,
            b.origin.y.0,
            (b.origin.x.0 + b.w.0).saturating_sub(x),
            b.h.0,
        )
    }

    /// ADR-857：右侧卡片列左缘紧贴导航固定 8px 间隙（不随窗口宽度变化）；
    /// 宽度仍固定上限 720px，窄布局按可用宽度收缩；顶/底与导航对齐；与导航作为整体左右居中。
    pub(crate) fn monitor_cfg_panel_rect(&self) -> Rect {
        let pane = self.monitor_cfg_pane_rect();
        let w = pane.w.0.min(MON_CFG_CARD_MAX_W);
        rect(pane.origin.x.0, pane.origin.y.0, w, pane.h.0)
    }

    /// 配置行矩形：常量与 `paint.rs` 的 `CFG_ROW_H` / `CFG_GAP` / `CFG_CHECK_H` 一致。
    pub(crate) fn monitor_cfg_row_rect(&self, is_set: bool, cat: usize, row: usize) -> Rect {
        let p = self.monitor_cfg_panel_rect();
        let rows = if is_set {
            SET_CATS[cat.min(SET_CAT_COUNT - 1)].rows
        } else {
            COMP_CATS[cat.min(COMP_CAT_COUNT - 1)].rows
        };
        let mut y = p.origin.y.0;
        let mut i = 0usize;
        while i < row && i < rows.len() {
            y += if rows[i].kind == CFG_CHECKS { 84 } else { 46 } + 5;
            i += 1;
        }
        let h = if row < rows.len() && rows[row].kind == CFG_CHECKS {
            84
        } else {
            46
        };
        rect(p.origin.x.0, y, p.w.0, h)
    }

    fn monitor_cfg_cycle_row(&self, is_set: bool, cat: usize, row: usize) -> Option<CfgRow> {
        let rows: &[CfgRow] = if is_set {
            if cat >= SET_CAT_COUNT {
                return None;
            }
            SET_CATS[cat].rows
        } else {
            if cat >= COMP_CAT_COUNT {
                return None;
            }
            COMP_CATS[cat].rows
        };
        let r = *rows.get(row)?;
        if r.kind == CFG_CYCLE {
            Some(r)
        } else {
            None
        }
    }

    /// ADR-855：`CFG_CYCLE` 下拉胶囊矩形（与 paint 共用，保证命中区与绘制一致）。
    pub(crate) fn monitor_cfg_select_rect(
        &self,
        is_set: bool,
        cat: usize,
        row: usize,
    ) -> Option<Rect> {
        let r = self.monitor_cfg_cycle_row(is_set, cat, row)?;
        let rr = self.monitor_cfg_row_rect(is_set, cat, row);
        let cur = if is_set {
            self.monitor.set_row_state(row).0
        } else {
            self.monitor.comp_row_state(row).0
        };
        let opt = r.opts.get(cur as usize).copied().unwrap_or("");
        let w = (crate::paint::text_w(opt, 1) + 38).clamp(76, 220);
        Some(rect(
            rr.origin.x.0 + rr.w.0.saturating_sub(14).saturating_sub(w),
            rr.origin.y.0 + 12,
            w,
            22,
        ))
    }

    /// ADR-855：`CFG_CYCLE` 下拉选项面板矩形：优先贴胶囊下方 4px，底部空间不足时向上翻转。
    pub(crate) fn monitor_cfg_dd_menu_rect(
        &self,
        is_set: bool,
        cat: usize,
        row: usize,
    ) -> Option<Rect> {
        let r = self.monitor_cfg_cycle_row(is_set, cat, row)?;
        let sel = self.monitor_cfg_select_rect(is_set, cat, row)?;
        let rr = self.monitor_cfg_row_rect(is_set, cat, row);
        let max_text = r
            .opts
            .iter()
            .map(|o| crate::paint::text_w(o, 1))
            .max()
            .unwrap_or(0);
        let w = max_text.saturating_add(46).max(sel.w.0).min(rr.w.0);
        let h = r.opts.len() as u16 * 26 + 8;
        let body = self.monitor_body_rect();
        let below = sel.origin.y.0 + sel.h.0 + 4;
        let my = if below + h <= body.origin.y.0 + body.h.0 {
            below
        } else {
            sel.origin.y.0
                .saturating_sub(h + 4)
                .max(body.origin.y.0)
        };
        // 水平不越出固定宽卡片列（不压到左侧导航），垂直不越出正文。
        let row_right = rr.origin.x.0 + rr.w.0;
        let mx = sel.origin.x.0 + sel.w.0.saturating_sub(w);
        let mx = mx.min(row_right.saturating_sub(w)).max(rr.origin.x.0);
        let body_bottom = body.origin.y.0 + body.h.0;
        let my = my.min(body_bottom.saturating_sub(h)).max(body.origin.y.0);
        Some(rect(mx, my, w, h))
    }

    /// ADR-855：下拉第 `opt` 个选项行矩形。
    pub(crate) fn monitor_cfg_dd_item_rect(
        &self,
        is_set: bool,
        cat: usize,
        row: usize,
        opt: usize,
    ) -> Option<Rect> {
        let m = self.monitor_cfg_dd_menu_rect(is_set, cat, row)?;
        let r = self.monitor_cfg_cycle_row(is_set, cat, row)?;
        if opt >= r.opts.len() {
            return None;
        }
        Some(rect(
            m.origin.x.0 + 4,
            m.origin.y.0 + 4 + opt as u16 * 26,
            m.w.0.saturating_sub(8),
            26,
        ))
    }

    /// ADR-855：设置 / 组件页展开的下拉菜单中，指针所在的选项下标。
    pub(crate) fn monitor_cfg_dd_item_at(&self, x: u16, y: u16) -> Option<usize> {
        if !self.monitor.cfg_dropdown_open() {
            return None;
        }
        let is_set = match self.monitor.tab {
            MON_TAB_COMPONENTS => false,
            MON_TAB_SETTINGS => true,
            _ => return None,
        };
        let cat = if is_set {
            self.monitor.set_cat() as usize
        } else {
            self.monitor.comp_cat() as usize
        };
        let row = self.monitor.cfg_dropdown_row();
        let r = self.monitor_cfg_cycle_row(is_set, cat, row)?;
        let mut i = 0usize;
        while i < r.opts.len() {
            if let Some(ir) = self.monitor_cfg_dd_item_rect(is_set, cat, row, i) {
                if rect_contains(ir, x, y) {
                    return Some(i);
                }
            }
            i += 1;
        }
        None
    }

    /// ADR-855：展开的下拉菜单中指针所在选项行矩形（供 hover 高亮使用）。
    pub(crate) fn monitor_cfg_dd_hover_rect_at(&self, x: u16, y: u16) -> Option<Rect> {
        let opt = self.monitor_cfg_dd_item_at(x, y)?;
        let is_set = match self.monitor.tab {
            MON_TAB_COMPONENTS => false,
            MON_TAB_SETTINGS => true,
            _ => return None,
        };
        let cat = if is_set {
            self.monitor.set_cat() as usize
        } else {
            self.monitor.comp_cat() as usize
        };
        self.monitor_cfg_dd_item_rect(is_set, cat, self.monitor.cfg_dropdown_row(), opt)
    }

    /// 组件 › 桌面监控 ›「显示的读数」第 `k` 个复选框热区（0..6）。
    pub(crate) fn monitor_comp_check_rect(&self, k: usize) -> Rect {
        let rr = self.monitor_cfg_row_rect(false, 1, 1);
        let line = k / 4;
        let col = k % 4;
        rect(
            rr.origin.x.0 + 56 + col as u16 * 124,
            rr.origin.y.0 + 42 + line as u16 * 20,
            116,
            18,
        )
    }

    /// 进程页树箭头热区（可见行 + 缩进深度）。
    pub(crate) fn monitor_proc_arrow_rect(&self, row: usize, depth: u8) -> Rect {
        let rr = self.monitor_row_rect(row);
        rect(
            rr.origin.x.0 + 6 + depth as u16 * 12,
            rr.origin.y.0 + 6,
            14,
            14,
        )
    }

    /// 当前页列表总行数（进程 = 可见任务行；服务/启动/连接 = 演示表行；
    /// 历史 30 天 = 30 行，最近视图无滚动；组件/设置/关于/性能 = 0）。
    pub(crate) fn monitor_list_len(&self) -> usize {
        match self.monitor.tab {
            MON_TAB_PROCS => self.monitor.row_count() as usize,
            MON_TAB_SERVICES => self.monitor.service_count(),
            MON_TAB_STARTUP => self.monitor.startup_count(),
            MON_TAB_CONNS => self.monitor.conn_visible_count(),
            MON_TAB_HIST => {
                if self.monitor.hist30_on() {
                    MON_DAYS
                } else {
                    0
                }
            }
            _ => 0,
        }
    }

    /// 当前页列表一屏可见行数（行高 26）。
    pub(crate) fn monitor_visible_rows(&self) -> usize {
        (self.monitor_list_rect().h.0 / 26) as usize
    }

    /// 当前页列表最大滚动首行偏移。
    pub(crate) fn monitor_scroll_max(&self) -> usize {
        self.monitor_list_len()
            .saturating_sub(self.monitor_visible_rows())
    }

    // ---- 设置应用几何 ----

    /// 设置窗口默认高度：标题栏 + 搜索框上 10px + 搜索框 34px + 4px + 每组
    /// 35px 标题与 `35n+7` 卡片 + 底部 10px 与 1px 边框，窗口下缘与左侧菜单对称收口。
    pub(crate) fn settings_window_h() -> u16 {
        let mut h = WINDOW_TITLEBAR_H + 10 + 34 + 4;
        let mut idx = 0usize;
        while idx < SETTINGS_NAV.len() {
            let group = SETTINGS_NAV[idx].0;
            let mut n = 0usize;
            while idx + n < SETTINGS_NAV.len() && SETTINGS_NAV[idx + n].0 == group {
                n += 1;
            }
            h = h
                .saturating_add(35)
                .saturating_add(35u16.saturating_mul(n as u16))
                .saturating_add(7);
            idx += n;
        }
        h.saturating_add(10 + 1)
    }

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

    /// 侧栏导航第 `i` 项（0..=11，对应 `SETTINGS_NAV` 顺序）的矩形（整行，卡片内缩 4px）。
    ///
    /// 对齐 host-ui `settings-nav.slint`：搜索框下留 4px，然后每组是
    /// 「35px 组标题 + 圆角卡片（上下左右内边距 4px，行高 34px，行间距 1px）」，
    /// 卡片高 = 35×n + 7；行与行之间的 1px 空隙里画分隔线。
    pub(crate) fn settings_tab_rect(&self, i: usize) -> Rect {
        let w = self.settings_win();
        let mut y = w.origin.y.0 + WINDOW_TITLEBAR_H + 10 + 34 + 4;
        let mut idx = 0usize;
        while idx < SETTINGS_NAV.len() {
            let group = SETTINGS_NAV[idx].0;
            let mut n = 0usize;
            while idx + n < SETTINGS_NAV.len() && SETTINGS_NAV[idx + n].0 == group {
                n += 1;
            }
            y = y.saturating_add(35); // 组标题
            let card_y = y;
            if i >= idx && i < idx + n {
                let local = (i - idx) as u16;
                let row_y = card_y
                    .saturating_add(4)
                    .saturating_add(local.saturating_mul(34 + 1));
                return rect(
                    w.origin.x.0 + 12 + 4,
                    row_y,
                    SETTINGS_SIDEBAR_W.saturating_sub(24 + 8),
                    34,
                );
            }
            y = card_y
                .saturating_add(35u16.saturating_mul(n as u16))
                .saturating_add(7);
            idx += n;
        }
        rect(
            w.origin.x.0 + 16,
            y,
            SETTINGS_SIDEBAR_W.saturating_sub(32),
            34,
        )
    }

    /// 第 `i` 项所在分组卡片的矩形（首次出现该组的项上调用，用于画圆角底色）。
    pub(crate) fn settings_group_card_rect(&self, i: usize) -> Rect {
        let w = self.settings_win();
        let i = i.min(SETTINGS_NAV.len() - 1);
        let group = SETTINGS_NAV[i].0;
        let mut first = i;
        while first > 0 && SETTINGS_NAV[first - 1].0 == group {
            first -= 1;
        }
        let mut n = 0usize;
        while first + n < SETTINGS_NAV.len() && SETTINGS_NAV[first + n].0 == group {
            n += 1;
        }
        let r0 = self.settings_tab_rect(first);
        rect(
            w.origin.x.0 + 12,
            r0.origin.y.0.saturating_sub(4),
            SETTINGS_SIDEBAR_W.saturating_sub(24),
            35u16.saturating_mul(n as u16).saturating_add(7),
        )
    }

    /// 第 `i` 项侧栏导航对应的组标题矩形顶边 y（渲染层用它画组标题文字）。
    pub(crate) fn settings_group_label_y(&self, i: usize) -> u16 {
        let i = i.min(SETTINGS_NAV.len() - 1);
        let group = SETTINGS_NAV[i].0;
        let mut first = i;
        while first > 0 && SETTINGS_NAV[first - 1].0 == group {
            first -= 1;
        }
        // 行顶 = 卡片顶 + 4 = 组标题顶 + 35 + 4，所以组标题顶 = 行顶 - 39。
        self.settings_tab_rect(first).origin.y.0.saturating_sub(39)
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

    /// 设置主内容区右侧 14px 滚动条悬停热区（host-ui `scroll-area.slint`）。
    pub(crate) fn settings_scroll_hot_rect(&self) -> Rect {
        let m = self.settings_main_rect();
        rect(
            m.origin.x.0 + m.w.0.saturating_sub(14),
            m.origin.y.0,
            14,
            m.h.0,
        )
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

    /// 外观页“桌面壁纸”卡片矩形（滚动偏移为 0 的内容坐标；绘制经 ScrollTarget 平移，点击坐标已加回滚动）。
    pub(crate) fn settings_wallpaper_section(&self) -> Rect {
        let (cx, cy) = self.settings_content_origin();
        let y = cy.saturating_add(76 + 26);
        // 壁纸网格上下左右内边距统一为 16px：16 + 两行 56 + 8 间距 120 + 16 = 152。
        rect(cx, y, self.settings_content_w(), 152)
    }

    /// 外观页“外观”卡片矩形。
    pub(crate) fn settings_appearance_section(&self) -> Rect {
        let s0 = self.settings_wallpaper_section();
        rect(s0.origin.x.0, s0.origin.y.0 + s0.h.0 + 38, s0.w.0, 372)
    }

    /// 显示与外观页：壁纸网格（4 列 × 2 行，前 6 格是壁纸，第 7 格“添加图片”）。
    pub(crate) fn settings_swatch_rect(&self, i: usize) -> Rect {
        let s0 = self.settings_wallpaper_section();
        let gap = 8u16;
        let col_w = s0.w.0.saturating_sub(32 + gap * 3) / 4;
        let top = s0.origin.y.0 + 16;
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
        let row_y = s1.origin.y.0 + 6 + 60;
        let right = s1.origin.x.0 + s1.w.0 - 16;
        let start = right.saturating_sub((4 * 26 + 3 * 12) as u16);
        rect(start + i as u16 * 38, row_y + 17, 26, 26)
    }

    /// 外观页“主题”分段控件（深色 / 浅色）。
    pub(crate) fn settings_theme_seg_rect(&self) -> Rect {
        let s1 = self.settings_appearance_section();
        settings_layout::seg_rect(
            rect(s1.origin.x.0 + 1, s1.origin.y.0 + 6, s1.w.0 - 2, 60),
            156,
        )
    }

    // ---- 设置 · 总览页几何（迁移自 page-overview.slint）----

    /// "文件历史记录"开关的矩形（存储管理卡片第一行）。
    pub(crate) fn settings_overview_toggle_rect(&self) -> Rect {
        let mut l = settings_layout::SLayout::new(self);
        let _ = l.header();
        let s = l.section(&[60, 60, 60, 60]);
        settings_layout::toggle_rect(s.rows[0])
    }

    /// "立即备份"按钮的矩形（存储管理卡片第二行）。
    pub(crate) fn settings_overview_backup_btn_rect(&self) -> Rect {
        let mut l = settings_layout::SLayout::new(self);
        let _ = l.header();
        let s = l.section(&[60, 60, 60, 60]);
        settings_layout::button_rect(s.rows[1], "立即备份")
    }

    /// "重建"（搜索索引）按钮的矩形（同步与索引卡片第二行）。
    pub(crate) fn settings_overview_reindex_btn_rect(&self) -> Rect {
        let mut l = settings_layout::SLayout::new(self);
        let _ = l.header();
        let _ = l.section(&[60, 60, 60, 60]);
        let s = l.section(&[60, 60]);
        settings_layout::button_rect(s.rows[1], "重建")
    }

    // ---- 计算器几何（Qalculate 风格布局由 aui-qalc 内部自算，ADR-868） ----

    // ---- 终端 / 编辑器 / 监视器 / 浏览器 / 图片几何 ----

    /// 终端 tab 栏（内容区顶部 `TERM_TAB_H` 高的一条）。
    pub(crate) fn term_tab_strip_rect(&self) -> Rect {
        let c = self.content_rect(App::Terminal);
        rect(c.origin.x.0, c.origin.y.0, c.w.0, TERM_TAB_H.min(c.h.0))
    }

    /// 每个 tab 的槽宽：窗口宽减去左端三点区 `TERM_TAB_LEFT`、右侧 8px 内边距
    /// （给活动 tab 底部 8px 外突圆角留位）与 `+` 按钮后按 tab 数平分，上限 160px。
    fn term_tab_slot_w(&self) -> u16 {
        let s = self.term_tab_strip_rect();
        let n = self.term.tab_count().max(1) as u16;
        let avail = s
            .w
            .0
            .saturating_sub(TERM_TAB_LEFT + 8 + TERM_TAB_PLUS_W + 4);
        // 向上取整分摊余数：默认窗宽下 4 tab 槽宽 102（tab 宽 100），3 tab 槽宽 136，
        // 不因整数除法丢掉 1px 导致标题末字被裁。
        let slot = (avail + n - 1) / n;
        slot.min(TERM_TAB_MAX_SLOT).max(36)
    }

    /// 第 `i` 个 tab 的矩形（标签本体，含关闭按钮区域）。
    /// tab 之间留 2px 间隙；4 tab（默认窗口宽 520）时槽宽 102、tab 宽 100，窄时标题省略。
    pub(crate) fn term_tab_rect(&self, i: usize) -> Rect {
        let s = self.term_tab_strip_rect();
        let slot = self.term_tab_slot_w();
        let w = slot.saturating_sub(2).max(1);
        rect(
            s.origin.x.0 + TERM_TAB_LEFT + i as u16 * slot,
            s.origin.y.0 + 5,
            w,
            TERM_TAB_H.saturating_sub(5).min(s.h.0),
        )
    }

    /// 第 `i` 个 tab 的 Terminal 图标框（12×12，左侧留出 `TERM_TAB_ICON_INSET`）。
    pub(crate) fn term_tab_icon_rect(&self, i: usize) -> Rect {
        let r = self.term_tab_rect(i);
        rect(
            r.origin.x.0 + TERM_TAB_ICON_INSET,
            r.origin.y.0 + r.h.0.saturating_sub(12) / 2,
            12,
            12,
        )
    }

    /// 第 `i` 个 tab 标题的起点：图标框右缘再留 `TERM_TAB_ICON_GAP`。
    pub(crate) fn term_tab_title_x(&self, i: usize) -> u16 {
        let ic = self.term_tab_icon_rect(i);
        ic.origin.x.0 + ic.w.0 + TERM_TAB_ICON_GAP
    }

    /// 第 `i` 个 tab 的关闭 `×` 命中/悬停矩形（18×18，右缘距 tab 右缘 `TERM_TAB_CLOSE_RIGHT`；9px 字形在框内居中）。
    pub(crate) fn term_tab_close_rect(&self, i: usize) -> Rect {
        let r = self.term_tab_rect(i);
        let sz = TERM_TAB_CLOSE_HOVER.min(r.w.0).min(r.h.0);
        rect(
            r.origin.x.0 + r.w.0.saturating_sub(sz + TERM_TAB_CLOSE_RIGHT),
            r.origin.y.0 + r.h.0.saturating_sub(sz) / 2,
            sz,
            sz,
        )
    }

    /// `+` 新建 tab 按钮（最后一个 tab 右侧的 26×26 方形）。
    pub(crate) fn term_new_tab_rect(&self) -> Rect {
        let s = self.term_tab_strip_rect();
        let n = self.term.tab_count().max(1) as u16;
        let w = TERM_NEW_TAB_BTN_W;
        let h = TERM_NEW_TAB_BTN_H;
        let x = s.origin.x.0 + TERM_TAB_LEFT + n * self.term_tab_slot_w() + 4;
        rect(
            x.min(s.origin.x.0 + s.w.0.saturating_sub(w + 8)),
            s.origin.y.0 + TERM_TAB_H.saturating_sub(h) / 2,
            w,
            h,
        )
    }

    /// 终端「设置」弹窗矩形：在终端窗口内容区居中，窄窗口时向内收缩。
    pub(crate) fn term_settings_rect(&self) -> Rect {
        let c = self.content_rect(App::Terminal);
        let w = TERM_SET_W.min(c.w.0.saturating_sub(16));
        let h = TERM_SET_H.min(c.h.0.saturating_sub(16));
        rect(
            c.origin.x.0 + c.w.0.saturating_sub(w) / 2,
            c.origin.y.0 + c.h.0.saturating_sub(h) / 2,
            w,
            h,
        )
    }

    /// 终端设置弹窗右上角关闭按钮热区。
    pub(crate) fn term_settings_close_rect(&self) -> Rect {
        let r = self.term_settings_rect();
        if r.w.0 < 56 || r.h.0 < 56 {
            return rect(0, 0, 0, 0);
        }
        rect(
            r.origin.x.0 + r.w.0.saturating_sub(38),
            r.origin.y.0 + 10,
            26,
            26,
        )
    }

    /// 终端设置弹窗第 `i` 张背景主题卡片（0 浅色 / 1 深色）。
    pub(crate) fn term_settings_opt_rect(&self, i: usize) -> Rect {
        let r = self.term_settings_rect();
        let n = TERM_THEME_LABELS.len() as u16;
        let inner = r.w.0.saturating_sub(TERM_SET_PAD * 2);
        let w = inner.saturating_sub(TERM_SET_GAP * (n - 1)) / n;
        let x = r.origin.x.0 + TERM_SET_PAD + (i as u16) * (w + TERM_SET_GAP);
        rect(x, r.origin.y.0 + TERM_SET_CARD_TOP, w, TERM_SET_CARD_H)
    }

    /// tab 栏上的可交互区（关闭 × / tab 本体 / `+`）：命中时交给 `term_app_click`，
    /// 其余 tab 栏空白处仍可拖动窗口与双击最大化（ADR-827）。
    fn term_header_hit(&self, x: u16, y: u16) -> bool {
        let n = self.term.tab_count();
        let mut i = 0usize;
        while i < n {
            if rect_contains(self.term_tab_close_rect(i), x, y)
                || rect_contains(self.term_tab_rect(i), x, y)
            {
                return true;
            }
            i += 1;
        }
        rect_contains(self.term_new_tab_rect(), x, y)
    }

    /// 终端正文区（tab 栏之下，左右 12px、上 0px（紧贴 tab 栏，无空行）、下 10px 内边距；ADR-827）。
    pub(crate) fn term_lines_area(&self) -> Rect {
        let c = self.content_rect(App::Terminal);
        let top = c.origin.y.0 + TERM_TAB_H;
        rect(
            c.origin.x.0 + 12,
            top,
            c.w.0.saturating_sub(24),
            c.h.0.saturating_sub(TERM_TAB_H + 10),
        )
    }

    /// 终端回看一页的行数（16px 等宽行高；贴底时最后一行留给提示符输入行，
    /// 内容不足一屏时提示符紧跟最后一行输出，见 ADR-821）。
    pub(crate) fn term_visible(&self) -> usize {
        let rows = (self.term_lines_area().h.0 / 16).max(2) as usize;
        rows.saturating_sub(1).max(1)
    }

    /// 终端一屏的列数（8px 等宽格）。
    pub(crate) fn term_cols(&self) -> usize {
        (self.term_lines_area().w.0 / 8).max(8) as usize
    }

    /// 终端屏幕坐标 → 逻辑选区坐标 `(行下标, 行内字节偏移)`（ADR-824）。
    /// 只认 tab 栏下方的正文区：点在正文下方空行/输入行时夹到内容末尾，
    /// 拖出正文区时也能把选区拉到首/末行（照 Windows Terminal 的拖选语义）。
    fn term_pos_at(&self, x: u16, y: u16) -> Option<(u16, u16)> {
        let area = self.term_lines_area();
        if area.w.0 == 0 || area.h.0 == 0 {
            return None;
        }
        let rows = (area.h.0 / 16).max(1) as usize;
        let cols = self.term_cols();
        let (start_v, end_v, prompt_row) = self.term.view_layout(cols, rows);
        let span = end_v.saturating_sub(start_v);
        let content_rows = if prompt_row == usize::MAX {
            span
        } else {
            prompt_row.min(span)
        };
        if content_rows == 0 {
            return None;
        }
        let mut row = (y.saturating_sub(area.origin.y.0) / 16) as usize;
        let mut col = (x.saturating_sub(area.origin.x.0) / 8) as usize;
        if row >= content_rows {
            row = content_rows - 1;
            col = cols;
        }
        if col > cols {
            col = cols;
        }
        let v = (start_v + row).min(end_v.saturating_sub(1));
        Some(self.term.locate_cell(v, col, cols))
    }

    /// 终端右键菜单项是否可用：复制需有选区、粘贴需剪贴板非空、全选需有输出、
    /// 新建标签页未到上限；清屏、关闭标签页与设置恒可用。
    pub(crate) fn term_ctx_item_enabled(&self, i: usize) -> bool {
        match i {
            0 => self.term.has_selection(),
            1 => !self.editor.clip.is_empty(),
            2 => self.term.count() > 0,
            3 => true,
            4 => self.term.tab_count() < TERM_TABS,
            5 => true,
            6 => true,
            _ => false,
        }
    }

    /// 把终端选区文本写进桌面剪贴板（与编辑器共用 `editor.clip`）；返回是否有内容。
    fn term_copy(&mut self) -> bool {
        let mut buf = [0u8; TERM_BUF];
        let n = self.term.selected_text(&mut buf);
        if n == 0 {
            return false;
        }
        let Ok(s) = core::str::from_utf8(&buf[..n]) else {
            return false;
        };
        self.editor.clip.set(s);
        true
    }

    /// 把剪贴板文本粘贴进终端输入行（换行丢弃、只收可打印 ASCII）；返回是否变化。
    fn term_paste(&mut self) -> bool {
        let text = self.editor.clip.text();
        self.term.paste(text)
    }

    /// 编辑器 IDE 主体（菜单栏下方、底部状态栏上方；不再有独立工具栏行）。
    pub(crate) fn editor_ide_body_rect(&self) -> Rect {
        let c = self.content_rect(App::Editor);
        let top = c
            .origin
            .y
            .0
            .saturating_add(crate::editor_menu::ED_MENUBAR_H);
        let bottom = c.origin.y.0 + c.h.0.saturating_sub(ED_STATUS_H);
        rect(
            c.origin.x.0,
            top,
            c.w.0,
            bottom.saturating_sub(top),
        )
    }

    fn editor_ide_inner_rect(&self) -> Rect {
        let b = self.editor_ide_body_rect();
        rect(
            b.origin.x.0 + ED_FRAME_PAD,
            b.origin.y.0,
            b.w.0.saturating_sub(ED_FRAME_PAD * 2),
            b.h.0,
        )
    }

    /// 左侧活动图标栏是否显示（窄窗口自动收起；Project 折叠后仍保留图标栏）。
    pub(crate) fn editor_ide_rail_visible(&self) -> bool {
        self.editor_ide_inner_rect().w.0 >= 748 && self.editor_ide_inner_rect().h.0 >= 160
    }

    /// 左侧工具窗列是否显示（Project 或 Structure 任一展开，窄窗口自动收起）。
    pub(crate) fn editor_ide_side_visible(&self) -> bool {
        self.editor_ide_rail_visible() && (!self.ed_project_hidden || self.ed_structure_open)
    }

    /// 按项目树真实文件名识别项目类型（不依赖文件内容；Vue `*.vue`、React `*.jsx/*.tsx`）。
    /// 优先级：Maven（pom.xml 或 *.java）→ Python → Vue → React；未知项目返回 None。
    pub(crate) fn editor_project_kind(&self) -> u8 {
        let mut pom = false;
        let mut java = false;
        let mut py = false;
        let mut py_manifest = false;
        let mut vue = false;
        let mut react = false;
        let mut slot = 0u8;
        while slot < 4 {
            let entries = self.files.tree_entries(slot);
            for e in entries {
                if e.is_dir() {
                    continue;
                }
                let name = e.name();
                if name.eq_ignore_ascii_case("pom.xml") {
                    pom = true;
                } else if name.eq_ignore_ascii_case("build.gradle") || name.eq_ignore_ascii_case("build.gradle.kts") {
                    java = true;
                } else if name.ends_with(".java") || name.ends_with(".JAVA") {
                    java = true;
                } else if name.eq_ignore_ascii_case("requirements.txt")
                    || name.eq_ignore_ascii_case("pyproject.toml")
                    || name.eq_ignore_ascii_case("setup.py")
                    || name.eq_ignore_ascii_case("pipfile")
                {
                    py_manifest = true;
                } else if name.ends_with(".py") || name.ends_with(".PY") {
                    py = true;
                } else if name.eq_ignore_ascii_case("vue.config.js") || name.eq_ignore_ascii_case("vue.config.ts") {
                    vue = true;
                } else if name.ends_with(".vue") || name.ends_with(".VUE") {
                    vue = true;
                } else if name.ends_with(".jsx") || name.ends_with(".JSX")
                    || name.ends_with(".tsx") || name.ends_with(".TSX")
                {
                    react = true;
                }
            }
            slot += 1;
        }
        if pom || java {
            ED_PROJECT_MAVEN
        } else if py || py_manifest {
            ED_PROJECT_PYTHON
        } else if vue {
            ED_PROJECT_VUE
        } else if react {
            ED_PROJECT_REACT
        } else {
            ED_PROJECT_NONE
        }
    }

    /// 右侧项目工具窗标题（Maven / Python / Vue · npm / React · npm）。
    pub(crate) fn editor_project_panel_title(&self) -> &'static str {
        match self.editor_project_kind() {
            ED_PROJECT_MAVEN => "Maven",
            ED_PROJECT_PYTHON => "Python",
            ED_PROJECT_VUE => "Vue · npm",
            ED_PROJECT_REACT => "React · npm",
            _ => "",
        }
    }

    /// 顶栏运行胶囊文字（未知项目返回 None → 不显示运行胶囊）。
    pub(crate) fn editor_run_pill_label(&self) -> Option<&'static str> {
        match self.editor_project_kind() {
            ED_PROJECT_MAVEN => Some("运行 Maven"),
            ED_PROJECT_PYTHON => Some("运行 Python"),
            ED_PROJECT_VUE => Some("运行 Vue"),
            ED_PROJECT_REACT => Some("运行 React"),
            _ => None,
        }
    }

    /// 项目对应的启动命令（点击运行胶囊时填入底部终端输入行，由用户确认执行）。
    pub(crate) fn editor_run_command(&self) -> &'static str {
        match self.editor_project_kind() {
            ED_PROJECT_MAVEN => "mvn compile",
            ED_PROJECT_PYTHON => "python main.py",
            ED_PROJECT_VUE => "npm run dev",
            ED_PROJECT_REACT => "npm start",
            _ => "",
        }
    }

    /// 右侧项目工具窗与折叠后恢复按钮的可用宽度档位（再窄一档自动收起）。
    pub(crate) fn editor_ide_right_fits(&self) -> bool {
        self.editor_ide_inner_rect().w.0 >= 970 && self.editor_ide_inner_rect().h.0 >= 160
    }

    /// 右侧项目工具窗是否显示：只有识别到 Maven / Python / Vue / React 项目才显示，
    /// 并受宽度档位与用户折叠（× / 查看菜单）约束。
    pub(crate) fn editor_ide_right_visible(&self) -> bool {
        self.editor_ide_right_fits()
            && !self.ed_right_hidden
            && self.editor_project_kind() != ED_PROJECT_NONE
    }

    /// 底部停靠区（Terminal / TODO 共用位置）是否显示（关闭或窗口过矮时自动收起）。
    pub(crate) fn editor_ide_bottom_visible(&self) -> bool {
        !self.ed_cli_hidden && self.editor_ide_inner_rect().h.0 >= 340
    }

    /// 底部 Terminal 面板是否显示（底部停靠区当前选中的是 Terminal）。
    pub(crate) fn editor_ide_terminal_visible(&self) -> bool {
        self.editor_ide_bottom_visible() && self.ed_bottom_tab == ED_BOTTOM_TERMINAL
    }

    /// 底部 TODO 面板是否显示（与 Terminal 互斥，共用同一停靠位置与高度）。
    pub(crate) fn editor_ide_todo_visible(&self) -> bool {
        self.editor_ide_bottom_visible() && self.ed_bottom_tab == ED_BOTTOM_TODO
    }

    /// 当前有效的 Project 宽与 Maven 宽（按窗口宽度联合夹紧，主编辑岛至少保留 300px）。
    fn editor_ide_widths(&self) -> (u16, u16) {
        let inner = self.editor_ide_inner_rect();
        if inner.w.0 < 748 {
            return (0, 0);
        }
        if inner.w.0 >= 970 {
            let want_right = self.editor_project_kind() != ED_PROJECT_NONE && !self.ed_right_hidden;
            let avail = inner.w.0.saturating_sub(
                ED_IDE_RAIL_W + 4 + ED_IDE_COL_GAP + ED_IDE_COL_GAP + ED_IDE_EDITOR_MIN,
            );
            let r_max = avail
                .saturating_sub(ED_IDE_PROJECT_MIN)
                .min(inner.w.0 / 2)
                .max(ED_IDE_RIGHT_MIN);
            let r = if want_right {
                self.ed_right_w.clamp(ED_IDE_RIGHT_MIN, r_max)
            } else {
                0
            };
            let p_max = avail.saturating_sub(r).max(ED_IDE_PROJECT_MIN);
            let p = if self.ed_project_hidden && !self.ed_structure_open {
                0
            } else {
                self.ed_project_w.clamp(ED_IDE_PROJECT_MIN, p_max)
            };
            (p, r)
        } else {
            let p_max = inner
                .w
                .0
                .saturating_sub(ED_IDE_RAIL_W + 4 + ED_IDE_COL_GAP + ED_IDE_EDITOR_MIN)
                .max(ED_IDE_PROJECT_MIN);
            let p = if self.ed_project_hidden && !self.ed_structure_open {
                0
            } else {
                self.ed_project_w.clamp(ED_IDE_PROJECT_MIN, p_max)
            };
            (p, 0)
        }
    }

    /// 拖动 Project 分隔条时允许的最大宽度（保留 Maven 最小宽与编辑岛最小宽）。
    pub(crate) fn editor_project_max_w(&self) -> u16 {
        let inner = self.editor_ide_inner_rect();
        let r = self.editor_ide_widths().1;
        let reserve_r = if r == 0 { 0 } else { r + ED_IDE_COL_GAP };
        inner
            .w
            .0
            .saturating_sub(ED_IDE_RAIL_W + 4 + ED_IDE_COL_GAP + ED_IDE_EDITOR_MIN + reserve_r)
            .max(ED_IDE_PROJECT_MIN)
    }

    /// 拖动 Maven 分隔条时允许的最大宽度（保留 Project 最小宽与编辑岛最小宽）。
    pub(crate) fn editor_right_max_w(&self) -> u16 {
        let inner = self.editor_ide_inner_rect();
        let p = self.editor_ide_widths().0;
        inner
            .w
            .0
            .saturating_sub(
                ED_IDE_RAIL_W + 4 + ED_IDE_COL_GAP + p + ED_IDE_COL_GAP + ED_IDE_EDITOR_MIN,
            )
            .min(inner.w.0 / 2)
            .max(ED_IDE_RIGHT_MIN)
    }

    /// 拖动 Terminal 分隔条时允许的最大高度（保留上方编辑区最小高度）。
    pub(crate) fn editor_term_max_h(&self) -> u16 {
        let inner = self.editor_ide_inner_rect();
        inner
            .h
            .0
            .saturating_sub(ED_IDE_GAP + ED_IDE_TOP_MIN)
            .max(ED_IDE_TERM_MIN)
    }

    /// 当前有效的 Terminal 高度（按窗口高度夹紧）。
    fn editor_ide_term_height(&self) -> u16 {
        self.ed_term_h
            .clamp(ED_IDE_TERM_MIN, self.editor_term_max_h())
    }

    fn editor_ide_top_h(&self) -> u16 {
        let inner = self.editor_ide_inner_rect();
        if self.editor_ide_bottom_visible() {
            inner
                .h
                .0
                .saturating_sub(self.editor_ide_term_height() + ED_IDE_GAP)
        } else {
            inner.h.0
        }
    }

    /// 左侧 40px 活动图标栏（Project 折叠后仍显示，用于再次展开）。
    pub(crate) fn editor_rail_rect(&self) -> Rect {
        let inner = self.editor_ide_inner_rect();
        if !self.editor_ide_rail_visible() {
            return rect(inner.origin.x.0, inner.origin.y.0, 0, 0);
        }
        rect(inner.origin.x.0, inner.origin.y.0, ED_IDE_RAIL_W, inner.h.0)
    }

    /// 活动栏第 `i` 个图标按钮（顶部 Project / Structure，底部 Terminal / TODO）。
    pub(crate) fn editor_rail_button_rect(&self, i: usize) -> Rect {
        let rail = self.editor_rail_rect();
        if rail.w.0 == 0 || rail.h.0 == 0 {
            return rect(
                self.editor_ide_inner_rect().origin.x.0,
                self.editor_ide_inner_rect().origin.y.0,
                0,
                0,
            );
        }
        let top_count = 2usize;
        let y = if i < top_count {
            rail.origin.y.0.saturating_add(10 + i as u16 * 38)
        } else {
            let top_end = rail.origin.y.0.saturating_add(10 + top_count as u16 * 38);
            let bottom_start = rail
                .origin
                .y
                .0
                .saturating_add(rail.h.0.saturating_sub(10 + 38 + 28));
            let start = bottom_start.max(top_end);
            start.saturating_add((i - top_count) as u16 * 38)
        };
        rect(rail.origin.x.0 + 6, y, 28, 28)
    }

    /// 左侧列 Project / Structure 上下堆叠高度：Structure 关闭或高度不足时 Project 独占整列。
    fn editor_side_split_heights(&self) -> (u16, u16) {
        let inner = self.editor_ide_inner_rect();
        if self.ed_structure_open && inner.h.0 >= 240 {
            let gap = 8u16;
            let ph = inner.h.0.saturating_sub(gap) / 2;
            (ph, inner.h.0.saturating_sub(ph + gap))
        } else {
            (inner.h.0, 0)
        }
    }

    /// 左侧 Project 工具窗（圆角白卡片；Structure 展开时占左列上半，否则占满左列）。
    pub(crate) fn editor_project_rect(&self) -> Rect {
        let inner = self.editor_ide_inner_rect();
        if !self.editor_ide_side_visible() || self.ed_project_hidden {
            return rect(inner.origin.x.0, inner.origin.y.0, 0, 0);
        }
        let rail = self.editor_rail_rect();
        let (p, _) = self.editor_ide_widths();
        let (ph, _) = self.editor_side_split_heights();
        let h = if p == 0 { 0 } else { ph };
        rect(
            rail.origin.x.0 + rail.w.0 + 4,
            inner.origin.y.0,
            p,
            h,
        )
    }

    /// 左侧 Project 下方堆叠的 Structure 工具窗（圆角白卡片）。
    pub(crate) fn editor_structure_rect(&self) -> Rect {
        let inner = self.editor_ide_inner_rect();
        if !self.editor_ide_side_visible() || !self.ed_structure_open {
            return rect(inner.origin.x.0, inner.origin.y.0, 0, 0);
        }
        let (p, _) = self.editor_ide_widths();
        if p == 0 {
            return rect(inner.origin.x.0, inner.origin.y.0, 0, 0);
        }
        let rail = self.editor_rail_rect();
        let (ph, sh) = self.editor_side_split_heights();
        let (y, h) = if self.ed_project_hidden {
            (inner.origin.y.0, inner.h.0)
        } else {
            if sh == 0 {
                return rect(inner.origin.x.0, inner.origin.y.0, 0, 0);
            }
            (inner.origin.y.0.saturating_add(ph + 8), sh)
        };
        rect(rail.origin.x.0 + rail.w.0 + 4, y, p, h)
    }

    /// 扫描当前编辑器缓冲里的结构符号（行号数组），返回条数。
    pub(crate) fn editor_outline_scan(&self, out: &mut [u16; ED_OUTLINE_MAX]) -> usize {
        let mut n = 0usize;
        if self.editor.is_paged() {
            return 0;
        }
        let total = self.editor.line_count();
        let mut i = 0usize;
        while i < total && n < ED_OUTLINE_MAX {
            if outline_symbol(self.editor.line(i)).is_some() {
                out[n] = i.min(u16::MAX as usize) as u16;
                n += 1;
            }
            i += 1;
        }
        n
    }

    /// 当前文件结构条数。
    pub(crate) fn editor_outline_count(&self) -> usize {
        let mut buf = [0u16; ED_OUTLINE_MAX];
        self.editor_outline_scan(&mut buf)
    }

    /// Structure 列表可见行数（标题 38px 之下按 24px 行高计算）。
    pub(crate) fn editor_structure_visible_rows(&self) -> usize {
        let p = self.editor_structure_rect();
        if p.w.0 == 0 || p.h.0 <= 42 {
            return 0;
        }
        (p.h.0.saturating_sub(42) / 24) as usize
    }

    /// Structure 列表最大滚动行数。
    pub(crate) fn editor_structure_max_scroll(&self) -> usize {
        self.editor_outline_count()
            .saturating_sub(self.editor_structure_visible_rows())
    }

    /// Structure 第 `slot` 条（实际 outline 下标）的可见行热区；滚出可见区时宽高为 0。
    pub(crate) fn editor_structure_row_rect(&self, slot: usize) -> Rect {
        let p = self.editor_structure_rect();
        if p.w.0 == 0 || slot < self.ed_structure_scroll as usize {
            return rect(p.origin.x.0, p.origin.y.0, 0, 0);
        }
        let rel = slot - self.ed_structure_scroll as usize;
        if rel >= self.editor_structure_visible_rows() {
            return rect(p.origin.x.0, p.origin.y.0, 0, 0);
        }
        rect(
            p.origin.x.0 + 4,
            p.origin.y.0 + 38 + rel as u16 * 24,
            p.w.0.saturating_sub(8),
            24,
        )
    }

    /// 命中 Structure 的哪一条（返回实际 outline 下标）。
    pub(crate) fn editor_structure_row_at(&self, x: u16, y: u16) -> Option<usize> {
        let n = self.editor_outline_count();
        let mut i = self.ed_structure_scroll as usize;
        while i < n {
            let r = self.editor_structure_row_rect(i);
            if r.w.0 == 0 || r.h.0 == 0 {
                break;
            }
            if rect_contains(r, x, y) {
                return Some(i);
            }
            i += 1;
        }
        None
    }

    /// 扫描当前编辑器缓冲里的 TODO / FIXME / 待办 行号。
    pub(crate) fn editor_todo_scan(&self, out: &mut [u16; ED_TODO_MAX]) -> usize {
        let mut n = 0usize;
        if self.editor.is_paged() {
            return 0;
        }
        let total = self.editor.line_count();
        let mut i = 0usize;
        while i < total && n < ED_TODO_MAX {
            if todo_marker_span(self.editor.line(i)).is_some() {
                out[n] = i.min(u16::MAX as usize) as u16;
                n += 1;
            }
            i += 1;
        }
        n
    }

    /// 当前编辑器缓冲里匹配到的 TODO 条数（页签、活动栏角标共用）。
    pub(crate) fn editor_todo_count(&self) -> usize {
        let mut buf = [0u16; ED_TODO_MAX];
        self.editor_todo_scan(&mut buf)
    }

    // ---- 顶栏搜索弹窗（Search Everywhere：文件名 / 符号 / 当前文件内容） ----
    pub(crate) fn editor_search_query(&self) -> &str {
        let len = (self.ed_search_qlen as usize).min(ED_SEARCH_QUERY_CAP);
        core::str::from_utf8(&self.ed_search_qbuf[..len]).unwrap_or("")
    }

    /// 居中搜索弹窗矩形：宽度 620、高 300，水平居中于编辑区、垂直偏上（对齐参考图）。
    pub(crate) fn editor_search_popup_rect(&self) -> Rect {
        let c = self.content_rect(App::Editor);
        if !self.ed_search_open || c.w.0 == 0 || c.h.0 == 0 {
            return rect(c.origin.x.0, c.origin.y.0, 0, 0);
        }
        let pw = ED_SEARCH_W.min(c.w.0.saturating_sub(24));
        let ph = ED_SEARCH_H.min(c.h.0.saturating_sub(24));
        let x = c.origin.x.0 + c.w.0.saturating_sub(pw) / 2;
        let mut y = c.origin.y.0.saturating_add(84);
        let max_y = c
            .origin
            .y
            .0
            .saturating_add(c.h.0)
            .saturating_sub(ph)
            .saturating_sub(8);
        if y > max_y {
            y = max_y;
        }
        if y < c.origin.y.0 {
            y = c.origin.y.0;
        }
        rect(x, y, pw, ph)
    }

    /// 搜索弹窗第 `k` 个标签热区（全部/类/文件/符号/文本）。
    pub(crate) fn editor_search_tab_rect(&self, k: usize) -> Rect {
        let p = self.editor_search_popup_rect();
        if p.w.0 == 0 || k >= ED_SEARCH_TABS.len() {
            return rect(p.origin.x.0, p.origin.y.0, 0, 0);
        }

        let mut x = p.origin.x.0 + 10;
        let mut i = 0usize;
        while i < k {
            x = x.saturating_add(ED_SEARCH_TAB_W[i] + 2);
            i += 1;
        }
        rect(
            x,
            p.origin.y.0 + 6,
            ED_SEARCH_TAB_W[k],
            24,
        )
    }

    /// 输入行右侧清空 × 热区（查询串为空时不占内部热区）。
    pub(crate) fn editor_search_clear_rect(&self) -> Rect {
        let p = self.editor_search_popup_rect();
        if p.w.0 == 0 || self.ed_search_qlen == 0 {
            return rect(p.origin.x.0, p.origin.y.0, 0, 0);
        }
        rect(
            p.origin.x.0 + p.w.0.saturating_sub(34),
            p.origin.y.0
                .saturating_add(ED_SEARCH_HEADER_H)
                .saturating_add(10),
            20,
            20,
        )
    }

    /// 结果列表矩形（输入行之下、底部提示栏之上）。
    pub(crate) fn editor_search_results_rect(&self) -> Rect {
        let p = self.editor_search_popup_rect();
        if p.w.0 == 0 {
            return p;
        }
        let top = p
            .origin
            .y
            .0
            .saturating_add(ED_SEARCH_HEADER_H + ED_SEARCH_INPUT_H + 4);
        let bottom = p
            .origin
            .y
            .0
            .saturating_add(p.h.0)
            .saturating_sub(ED_SEARCH_FOOTER_H + 4);
        let h = bottom.saturating_sub(top);
        rect(
            p.origin.x.0 + 4,
            top,
            p.w.0.saturating_sub(8),
            h,
        )
    }

    /// 结果列表一次可见的行数。
    pub(crate) fn editor_search_visible_rows(&self) -> usize {
        (self.editor_search_results_rect().h.0 / ED_SEARCH_ROW_H) as usize
    }

    /// 第 `idx` 条结果（按实际命中下标）的可见行矩形；滚出可见区时宽高为 0。
    pub(crate) fn editor_search_row_rect(&self, idx: usize) -> Rect {
        let res = self.editor_search_results_rect();
        if res.w.0 == 0 || res.h.0 == 0 {
            return res;
        }
        let sc = self.ed_search_scroll as usize;
        if idx < sc {
            return rect(res.origin.x.0, res.origin.y.0, 0, 0);
        }
        let rel = idx - sc;
        if rel >= self.editor_search_visible_rows() {
            return rect(res.origin.x.0, res.origin.y.0, 0, 0);
        }
        rect(
            res.origin.x.0,
            res.origin.y.0 + rel as u16 * ED_SEARCH_ROW_H,
            res.w.0,
            ED_SEARCH_ROW_H,
        )
    }

    /// 鼠标命中的搜索结果下标（实际命中下标）。
    pub(crate) fn editor_search_hit_at(&self, x: u16, y: u16) -> Option<usize> {
        let res = self.editor_search_results_rect();
        if res.w.0 == 0 || !rect_contains(res, x, y) {
            return None;
        }
        let rel = ((y - res.origin.y.0) / ED_SEARCH_ROW_H) as usize;
        if rel >= self.editor_search_visible_rows() {
            return None;
        }
        let idx = self.ed_search_scroll as usize + rel;
        if idx < self.editor_search_hit_count() {
            Some(idx)
        } else {
            None
        }
    }

    /// 扫描当前打开文件缓冲与项目树，生成最多 `ED_SEARCH_ROWS` 条命中。
    /// 零堆：结果写入调用方提供的固定数组。
    pub(crate) fn editor_search_hits(
        &self,
        out: &mut [EdSearchHit; ED_SEARCH_ROWS],
    ) -> usize {
        if !self.ed_search_open || self.ed_search_qlen == 0 {
            return 0;
        }
        let q = self.editor_search_query();
        if q.is_empty() {
            return 0;
        }
        let tab = self.ed_search_tab;
        let mut n = 0usize;

        // 1) 文件：扫描全部目录槽（根/文档/可写卷），按文件名匹配（只列文件，不列目录；
        //    不依赖 Project 树当前展开状态，折叠目录里的文件也能搜到）。
        if tab == ED_SEARCH_TAB_ALL || tab == ED_SEARCH_TAB_FILE {
            let mut slot = 0u8;
            while slot < crate::apps::files::DIR_POOL as u8 && n < ED_SEARCH_ROWS {
                let entries = self.files.tree_entries(slot);
                let mut idx = 0usize;
                while idx < entries.len() && n < ED_SEARCH_ROWS {
                    let e = &entries[idx];
                    if !e.is_dir() && ed_contains_ci(e.name(), q) {
                        out[n] = EdSearchHit {
                            kind: ED_SEARCH_KIND_FILE,
                            slot,
                            entry_idx: idx.min(u16::MAX as usize) as u16,
                            line: 0,
                            col: 0,
                            len: 0,
                        };
                        n += 1;
                    }
                    idx += 1;
                }
                slot += 1;
            }
        }

        // 2) 符号：扫描当前文件结构（outline_symbol），按符号名匹配。
        if tab == ED_SEARCH_TAB_ALL
            || tab == ED_SEARCH_TAB_CLASS
            || tab == ED_SEARCH_TAB_SYMBOL
        {
            let mut lines = [0u16; ED_OUTLINE_MAX];
            let on = self.editor_outline_scan(&mut lines);
            let mut i = 0usize;
            while i < on && n < ED_SEARCH_ROWS {
                let li = lines[i] as usize;
                let line = self.editor.line(li);
                if let Some((name, kind)) = outline_symbol(line) {
                    let allow = if tab == ED_SEARCH_TAB_CLASS {
                        ed_symbol_is_class(kind)
                    } else {
                        true
                    };
                    if allow && ed_contains_ci(name, q) {
                        let col = line.find(name).unwrap_or(0);
                        out[n] = EdSearchHit {
                            kind: ED_SEARCH_KIND_SYMBOL,
                            slot: 0,
                            entry_idx: 0,
                            line: li.min(u16::MAX as usize) as u16,
                            col: col.min(u16::MAX as usize) as u16,
                            len: name.len().min(u16::MAX as usize) as u16,
                        };
                        n += 1;
                    }
                }
                i += 1;
            }
        }

        // 3) 文本：在当前打开的文件内容里逐行查找所有命中（忽略 ASCII 大小写）。
        if tab == ED_SEARCH_TAB_ALL || tab == ED_SEARCH_TAB_TEXT {
            let text = self.editor.text();
            let mut li = 0usize;
            'lines: for line in text.split('\n') {
                let mut from = 0usize;
                while from <= line.len() {
                    let Some(col) = ed_find_ci(line, q, from) else {
                        break;
                    };
                    out[n] = EdSearchHit {
                        kind: ED_SEARCH_KIND_CONTENT,
                        slot: 0,
                        entry_idx: 0,
                        line: li.min(u16::MAX as usize) as u16,
                        col: col.min(u16::MAX as usize) as u16,
                        len: q.len().min(u16::MAX as usize) as u16,
                    };
                    n += 1;
                    if n >= ED_SEARCH_ROWS {
                        break 'lines;
                    }
                    from = col + q.len().max(1);
                }
                li += 1;
            }
        }
        n
    }

    pub(crate) fn editor_search_hit_count(&self) -> usize {
        let mut hits = [EdSearchHit::EMPTY; ED_SEARCH_ROWS];
        self.editor_search_hits(&mut hits)
    }

    /// 查询串或标签变化后：结果非空默认选中第一条，并回到列表顶部。
    fn editor_search_reset_selection(&mut self) {
        let mut hits = [EdSearchHit::EMPTY; ED_SEARCH_ROWS];
        let n = self.editor_search_hits(&mut hits);
        self.ed_search_sel = if n > 0 { 0 } else { ED_SEARCH_NONE };
        self.ed_search_scroll = 0;
    }

    /// 把选中行滚进结果列表可见区。
    fn editor_search_sync_scroll(&mut self) {
        let vis = self.editor_search_visible_rows().max(1);
        let n = self.editor_search_hit_count();
        if n == 0 || self.ed_search_sel == ED_SEARCH_NONE {
            self.ed_search_scroll = 0;
            return;
        }
        let sel = (self.ed_search_sel as usize).min(n - 1);
        let mut sc = self.ed_search_scroll as usize;
        if sel < sc {
            sc = sel;
        }
        if sel >= sc + vis {
            sc = sel + 1 - vis;
        }
        let max = n.saturating_sub(vis);
        if sc > max {
            sc = max;
        }
        self.ed_search_scroll = sc as u16;
    }

    fn editor_search_step(&mut self, delta: i32) -> bool {
        if delta == 0 {
            return false;
        }
        let n = self.editor_search_hit_count();
        if n == 0 {
            return false;
        }
        let cur = if self.ed_search_sel == ED_SEARCH_NONE {
            if delta > 0 {
                -1
            } else {
                n as i32
            }
        } else {
            self.ed_search_sel as i32
        };
        let next = (cur + delta).clamp(0, (n - 1) as i32) as u16;
        let changed = next != self.ed_search_sel;
        self.ed_search_sel = next;
        self.editor_search_sync_scroll();
        changed
    }

    /// 顶栏放大镜：打开居中搜索弹窗；若编辑器有单行选区则预填为查询串。
    pub(crate) fn open_editor_search(&mut self) {
        self.cancel_editor_ime();
        self.ed_search_open = true;
        self.ed_search_tab = ED_SEARCH_TAB_ALL;
        self.ed_search_qbuf = [0u8; ED_SEARCH_QUERY_CAP];
        self.ed_search_qlen = 0;
        self.ed_search_sel = ED_SEARCH_NONE;
        self.ed_search_scroll = 0;
        self.ed_cli_focus = false;
        self.ed_todo_focus = false;
        if self.editor.find.open {
            self.editor.close_find();
        }
        let mut qlen = 0usize;
        {
            let sel = self.editor.selected_text();
            let b = sel.as_bytes();
            if !b.is_empty() && !b.contains(&b'\n') && b.len() <= ED_SEARCH_QUERY_CAP {
                self.ed_search_qbuf[..b.len()].copy_from_slice(b);
                qlen = b.len();
            }
        }
        self.ed_search_qlen = qlen as u8;
        self.editor_search_reset_selection();
    }

    pub(crate) fn close_editor_search(&mut self) {
        self.ed_search_open = false;
        self.ed_search_qlen = 0;
        self.ed_search_sel = ED_SEARCH_NONE;
        self.ed_search_scroll = 0;
    }

    fn editor_search_push_byte(&mut self, b: u8) -> bool {
        let len = self.ed_search_qlen as usize;
        if len >= ED_SEARCH_QUERY_CAP || !b.is_ascii() {
            return false;
        }
        // 查询串只允许可打印 ASCII 或由选区带入的合法 UTF-8；新按键不破坏 UTF-8。
        if !(0x20..=0x7E).contains(&b) {
            return false;
        }
        self.ed_search_qbuf[len] = b;
        self.ed_search_qlen = (len + 1) as u8;
        self.editor_search_reset_selection();
        true
    }

    fn editor_search_backspace(&mut self) -> bool {
        let mut len = self.ed_search_qlen as usize;
        if len == 0 {
            return false;
        }
        // 退到上一个 UTF-8 字符边界（预填的选区可能含 CJK 多字节字符）。
        while len > 0 {
            len -= 1;
            if self.ed_search_qbuf[len] & 0xC0 != 0x80 {
                break;
            }
        }
        self.ed_search_qlen = len as u8;
        self.editor_search_reset_selection();
        true
    }

    fn editor_search_set_tab(&mut self, tab: u8) -> bool {
        if tab as usize >= ED_SEARCH_TABS.len() || tab == self.ed_search_tab {
            return false;
        }
        self.ed_search_tab = tab;
        self.editor_search_reset_selection();
        true
    }

    fn editor_search_clear(&mut self) -> bool {
        if self.ed_search_qlen == 0 {
            return false;
        }
        self.ed_search_qlen = 0;
        self.editor_search_reset_selection();
        true
    }

    /// 激活一条结果：文件走 Project 树真实打开链路，符号/文本跳转到匹配行并选中匹配文本。
    fn editor_search_activate(&mut self, idx: usize) -> Update {
        if idx >= ED_SEARCH_ROWS {
            return Update::none();
        }
        let mut hits = [EdSearchHit::EMPTY; ED_SEARCH_ROWS];
        let n = self.editor_search_hits(&mut hits);
        if idx >= n {
            return Update::none();
        }
        let hit = hits[idx];
        self.close_editor_search();
        if hit.kind == ED_SEARCH_KIND_FILE {
            if let Some(target) = self
                .files
                .activate_tree_file(hit.slot, hit.entry_idx as usize)
            {
                let mut u = self.open_target(target, hit.slot);
                u.push(self.win_dirty_rect(App::Editor));
                return u;
            }
            return Update::one(self.win_dirty_rect(App::Editor));
        }
        let line = hit.line as usize;
        if line < self.editor.line_count() {
            let (ls, le) = self.editor.line_bounds(line);
            let start = ls.saturating_add(hit.col as usize).min(le);
            let end = start.saturating_add(hit.len as usize).min(le).max(start);
            self.editor.set_selection(start, end);
            let vis = self.editor_visible();
            self.editor.page_rows = vis;
            self.editor.ensure_cursor_visible(vis);
            self.sync_editor_page_request();
        }
        Update::one(self.win_dirty_rect(App::Editor))
    }

    fn editor_search_click(&mut self, x: u16, y: u16) -> Update {
        let p = self.editor_search_popup_rect();
        if p.w.0 == 0 {
            return Update::none();
        }
        let mut k = 0usize;
        while k < ED_SEARCH_TABS.len() {
            let r = self.editor_search_tab_rect(k);
            if r.w.0 > 0 && rect_contains(r, x, y) {
                return if self.editor_search_set_tab(k as u8) {
                    Update::one(self.win_dirty_rect(App::Editor))
                } else {
                    Update::none()
                };
            }
            k += 1;
        }
        if self.ed_search_qlen > 0 {
            let cr = self.editor_search_clear_rect();
            if cr.w.0 > 0 && rect_contains(cr, x, y) {
                return if self.editor_search_clear() {
                    Update::one(self.win_dirty_rect(App::Editor))
                } else {
                    Update::none()
                };
            }
        }
        if let Some(idx) = self.editor_search_hit_at(x, y) {
            self.ed_search_sel = idx as u16;
            return self.editor_search_activate(idx);
        }
        Update::none()
    }

    fn editor_search_key(&mut self, key: u8) -> Update {
        match key {
            0x1B => {
                self.close_editor_search();
                Update::one(self.win_dirty_rect(App::Editor))
            }
            0x08 | 0x7F => {
                if self.editor_search_backspace() {
                    Update::one(self.win_dirty_rect(App::Editor))
                } else {
                    Update::none()
                }
            }
            0x0D | 0x0A => {
                let mut hits = [EdSearchHit::EMPTY; ED_SEARCH_ROWS];
                let n = self.editor_search_hits(&mut hits);
                if n == 0 {
                    return Update::none();
                }
                let idx = if self.ed_search_sel == ED_SEARCH_NONE {
                    0
                } else {
                    (self.ed_search_sel as usize).min(n - 1)
                };
                self.editor_search_activate(idx)
            }
            0x20..=0x7E => {
                if self.editor_search_push_byte(key) {
                    Update::one(self.win_dirty_rect(App::Editor))
                } else {
                    Update::none()
                }
            }
            _ => Update::none(),
        }
    }

    // ---- 底部停靠区（Terminal / TODO 共用位置） ----
    /// TODO 底部面板右上角关闭 × 热区（与 Terminal 的收起热区同一位置规则）。
    pub(crate) fn editor_todo_close_rect(&self) -> Rect {
        let p = self.editor_todo_panel_rect();
        if p.w.0 == 0 || p.h.0 == 0 {
            return p;
        }
        rect(
            p.origin.x.0 + p.w.0.saturating_sub(32),
            p.origin.y.0 + (ED_TODO_HEADER_H - 24) / 2,
            24,
            24,
        )
    }

    /// TODO 底部工具窗第 `k` 个页签热区（k=0 Project / 1 Current File / 2 Scope Based / 3 Changes）。
    pub(crate) fn editor_todo_tab_rect(&self, k: usize) -> Rect {
        let p = self.editor_todo_panel_rect();
        if p.w.0 == 0 || k >= ED_TODO_TABS.len() {
            return p;
        }
        let mut x = p.origin.x.0 + ED_TODO_TABS_X;
        let mut i = 0usize;
        while i < k {
            x = x.saturating_add(ED_TODO_TAB_W[i] + ED_TODO_TAB_GAP);
            i += 1;
        }
        let limit = p.origin.x.0 + p.w.0.saturating_sub(34);
        if x.saturating_add(ED_TODO_TAB_W[k]) > limit {
            return rect(x, p.origin.y.0, 0, 0);
        }
        rect(x, p.origin.y.0 + 8, ED_TODO_TAB_W[k], 26)
    }

    /// TODO 活动页签关闭 × 的固定位置：9×9 图标，距胶囊右缘固定 10px，不随计数位数漂移。
    pub(crate) fn editor_todo_tab_close_rect(&self, k: usize) -> Rect {
        let r = self.editor_todo_tab_rect(k);
        if r.w.0 == 0 {
            return r;
        }
        rect(
            r.origin.x.0 + r.w.0.saturating_sub(19),
            r.origin.y.0 + 8,
            9,
            9,
        )
    }

    /// TODO 左侧竖向工具按钮（0 上一条 / 1 下一条 / 2 折叠分组 / 3 跳转编辑器 / 4 刷新）。
    pub(crate) fn editor_todo_tool_rect(&self, k: usize) -> Rect {
        let p = self.editor_todo_panel_rect();
        if p.w.0 == 0 || k >= ED_TODO_TOOLS {
            return p;
        }
        let gap_after_arrows = if k >= 2 { 6 } else { 0 };
        let gap_before_refresh = if k >= 4 { 5 } else { 0 };
        rect(
            p.origin.x.0 + 4,
            p.origin.y.0
                + ED_TODO_HEADER_H
                + 4
                + k as u16 * 24
                + gap_after_arrows
                + gap_before_refresh,
            24,
            24,
        )
    }

    /// 可用宽度 `avail` 下预览区宽度允许区间（列表保留 `ED_TODO_LIST_MIN`）。
    fn editor_todo_prev_bounds(&self, avail: u16) -> (u16, u16) {
        let min_list = ED_TODO_LIST_MIN.min(avail / 2);
        let max_prev = avail.saturating_sub(min_list).saturating_sub(1);
        let min_prev = ED_TODO_PREVIEW_MIN.min(max_prev);
        (min_prev, max_prev)
    }

    fn editor_todo_split(&self) -> (Rect, Rect) {
        let p = self.editor_todo_panel_rect();
        if p.w.0 == 0 {
            return (p, p);
        }
        let top = p.origin.y.0 + ED_TODO_HEADER_H;
        let body_h = p.h.0.saturating_sub(ED_TODO_HEADER_H);
        let avail = p.w.0.saturating_sub(ED_TODO_RAIL_W);
        let (min_prev, max_prev) = self.editor_todo_prev_bounds(avail);
        let raw_prev = if self.ed_todo_split_w == 0 {
            (avail as u32 * 42 / 100) as u16
        } else {
            self.ed_todo_split_w
        };
        let prev_w = raw_prev.clamp(min_prev, max_prev);
        let list_w = avail.saturating_sub(prev_w).saturating_sub(1);
        let list = rect(p.origin.x.0 + ED_TODO_RAIL_W, top, list_w, body_h);
        let px = list.origin.x.0 + list.w.0 + 1;
        let preview = rect(px, top, prev_w, body_h);
        (list, preview)
    }

    /// TODO 左右分栏中间分隔线的拖动热区（8px 宽，视觉 1px 发丝线居中）。
    pub(crate) fn editor_todo_splitter_rect(&self) -> Rect {
        let p = self.editor_todo_panel_rect();
        if p.w.0 == 0 || p.h.0 <= 36 {
            return rect(p.origin.x.0, p.origin.y.0, 0, 0);
        }
        let list = self.editor_todo_list_rect();
        let preview = self.editor_todo_preview_rect();
        let sep_x = preview.origin.x.0.saturating_sub(1);
        let x = sep_x.saturating_sub(ED_TODO_SPLIT_HIT / 2);
        rect(x, list.origin.y.0, ED_TODO_SPLIT_HIT, list.h.0)
    }

    /// TODO 工具窗左侧列表区。
    pub(crate) fn editor_todo_list_rect(&self) -> Rect {
        self.editor_todo_split().0
    }

    /// TODO 工具窗右侧预览区。
    pub(crate) fn editor_todo_preview_rect(&self) -> Rect {
        self.editor_todo_split().1
    }

    /// TODO 预览区当前可显示的源码行数（与 `paint_todo_code_preview` 同口径）。
    pub(crate) fn editor_todo_preview_rows(&self) -> usize {
        let p = self.editor_todo_preview_rect();
        if p.w.0 < 60 || p.h.0 < 24 {
            return 0;
        }
        (p.h.0.saturating_sub(ED_TODO_PREV_TOP * 2) / ED_TODO_PREV_ROW_H) as usize
    }

    /// 当前选中 TODO 条目对应的源码行（0 基）；未选中/更改页返回 `None`。
    pub(crate) fn editor_todo_preview_sel_line(&self) -> Option<usize> {
        if !self.editor_ide_todo_visible() || self.ed_todo_tab == 3 {
            return None;
        }
        let mut buf = [0u16; ED_TODO_MAX];
        let n = self.editor_todo_scan(&mut buf);
        let sel = self.ed_todo_sel as usize;
        if sel < n {
            Some(buf[sel] as usize)
        } else {
            None
        }
    }

    /// 源码预览的可见行窗口 `(start, end)`：与 `paint_todo_code_preview` 一样围绕选中行。
    pub(crate) fn editor_todo_preview_window(&self, sel_line: usize) -> (usize, usize) {
        let total = self.editor.line_count();
        let rows = self.editor_todo_preview_rows();
        if total == 0 || rows == 0 {
            return (0, 0);
        }
        let sel_line = sel_line.min(total.saturating_sub(1));
        let mut start = sel_line.saturating_sub(4);
        if start.saturating_add(rows) <= sel_line {
            start = sel_line.saturating_add(1).saturating_sub(rows);
        }
        let end = start.saturating_add(rows).min(total);
        (start, end)
    }

    /// 预览区是否有可全选的源码行。
    pub(crate) fn editor_todo_preview_has_content(&self) -> bool {
        let Some(sel_line) = self.editor_todo_preview_sel_line() else {
            return false;
        };
        let (start, end) = self.editor_todo_preview_window(sel_line);
        start < end
    }

    /// 预览区有序字节选区 `(anchor.min, anchor.max)`，越界或非字符边界时失败关闭。
    pub(crate) fn editor_todo_preview_sel_range(&self) -> Option<(usize, usize)> {
        if !self.editor_ide_todo_visible() || self.ed_todo_tab == 3 || self.ed_todo_sel == u16::MAX {
            return None;
        }
        let (a, b) = self.ed_todo_prev_sel.ordered();
        let (a, b) = (a as usize, b as usize);
        let total = self.editor.byte_len();
        if a >= b || b > total {
            return None;
        }
        let text = self.editor.text();
        if !text.is_char_boundary(a) || !text.is_char_boundary(b) {
            return None;
        }
        Some((a, b))
    }

    /// 屏幕坐标 → 预览区文档字节偏移。`clamp_outside=true` 时把拖到预览区外的指针
    /// 夹到首尾可见行，用于拖选跨行/越界。
    pub(crate) fn editor_todo_preview_pos_at(
        &self,
        x: u16,
        y: u16,
        clamp_outside: bool,
    ) -> Option<usize> {
        if !self.editor_ide_todo_visible() {
            return None;
        }
        let p = self.editor_todo_preview_rect();
        if p.w.0 < 60 || p.h.0 < 24 {
            return None;
        }
        if !clamp_outside && !rect_contains(p, x, y) {
            return None;
        }
        let sel_line = self.editor_todo_preview_sel_line()?;
        let (start, end) = self.editor_todo_preview_window(sel_line);
        let shown = end.saturating_sub(start);
        if shown == 0 {
            return None;
        }
        let top = p.origin.y.0.saturating_add(ED_TODO_PREV_TOP);
        let bottom = top
            .saturating_add((shown as u16).saturating_mul(ED_TODO_PREV_ROW_H))
            .saturating_sub(1);
        let left = p.origin.x.0;
        let right = p.origin.x.0.saturating_add(p.w.0).saturating_sub(1);
        let px = x.clamp(left, right);
        let py = y.clamp(top, bottom.max(top));
        let row = ((py.saturating_sub(top)) / ED_TODO_PREV_ROW_H) as usize;
        let line_idx = start.saturating_add(row).min(end.saturating_sub(1));
        let line = self.editor.line(line_idx);
        let (ls, le) = self.editor.line_bounds(line_idx);
        let text_x = p.origin.x.0.saturating_add(40);
        let clip_right = p.origin.x.0.saturating_add(p.w.0).saturating_sub(10);
        if px <= text_x {
            return Some(ls);
        }
        if px >= clip_right {
            return Some(le);
        }
        Some(ls + paint::ed_hit_offset(line, px - text_x))
    }

    /// 预览区双击选词：限定在当前行内，按「词 / 空白 / 标点」三类扩展。
    pub(crate) fn editor_todo_preview_word_at(&self, pos: usize) -> aui_editor::Selection {
        let text = self.editor.text();
        if text.is_empty() {
            return aui_editor::Selection::caret(0);
        }
        let p = pos.min(text.len());
        let line = self.editor_todo_line_at(p);
        let (ls, le) = self.editor.line_bounds(line);
        if ls >= le {
            return aui_editor::Selection::caret(ls as u16);
        }
        let mut start = ls;
        let mut end = ls;
        let mut prev = None;
        for cluster in aui_editor::graphemes(&text[ls..le]) {
            let cat = cluster.chars().next().map(editor_todo_char_cat);
            if prev != cat {
                if p < end {
                    break;
                }
                start = end;
                prev = cat;
            }
            end += cluster.len();
        }
        aui_editor::Selection::range(start as u16, end as u16)
    }

    /// 预览区全选当前可见的源码窗口（从首行行首到最后一行行尾）。
    pub(crate) fn editor_todo_preview_select_all(&mut self) -> bool {
        let Some(sel_line) = self.editor_todo_preview_sel_line() else {
            return false;
        };
        let (start, end) = self.editor_todo_preview_window(sel_line);
        if start >= end {
            return false;
        }
        let (ls, _) = self.editor.line_bounds(start);
        let (_, le) = self.editor.line_bounds(end.saturating_sub(1));
        let next = aui_editor::Selection::range(ls as u16, le as u16);
        let changed = next != self.ed_todo_prev_sel;
        self.ed_todo_prev_sel = next;
        changed
    }

    /// 返回是否处理了复制请求。容量不足也要重绘提示，且保留原剪贴板。
    pub(crate) fn editor_todo_preview_copy(&mut self) -> bool {
        let Some((a, b)) = self.editor_todo_preview_sel_range() else {
            return false;
        };
        let mut clip = aui_editor::Clip::new();
        if clip.try_set(&self.editor.text()[a..b]) {
            self.editor.clip = clip;
            self.editor.notice = Some("已复制预览文本");
        } else {
            self.editor.notice = Some("剪贴板容量不足");
        }
        true
    }

    /// 清空预览选区并退出拖选状态。
    pub(crate) fn editor_todo_preview_clear_selection(&mut self) {
        self.ed_todo_prev_sel = aui_editor::Selection::caret(0);
        self.ed_todo_prev_drag = false;
        self.last_todo_prev_click = None;
    }

    /// TODO 列表顶部文件分组行（文件图标 + 文件名 + 路径 + 计数）。
    pub(crate) fn editor_todo_group_rect(&self) -> Rect {
        let l = self.editor_todo_list_rect();
        if l.w.0 == 0 || l.h.0 < 32 {
            return rect(l.origin.x.0, l.origin.y.0, 0, 0);
        }
        rect(
            l.origin.x.0 + 2,
            l.origin.y.0 + 4,
            l.w.0.saturating_sub(4),
            ED_TODO_GROUP_H,
        )
    }

    /// TODO 列表可见条目行数（滚动夹紧用）。
    pub(crate) fn editor_todo_visible_rows(&self) -> usize {
        let l = self.editor_todo_list_rect();
        if l.h.0 <= ED_TODO_ITEM_TOP {
            return 0;
        }
        (l.h.0.saturating_sub(ED_TODO_ITEM_TOP) / ED_TODO_ITEM_H) as usize
    }

    /// TODO 当前页签下可显示的条目数（「更改」页签没有 VCS 数据，固定为空）。
    pub(crate) fn editor_todo_panel_count(&self) -> usize {
        if self.ed_todo_tab == 3 {
            0
        } else {
            self.editor_todo_count()
        }
    }

    /// TODO 第 `idx` 个条目（实际扫描下标）的可见行热区。
    pub(crate) fn editor_todo_item_rect(&self, idx: usize) -> Rect {
        let l = self.editor_todo_list_rect();
        if l.w.0 == 0 || self.ed_todo_collapsed || idx < self.ed_todo_scroll as usize {
            return rect(l.origin.x.0, l.origin.y.0, 0, 0);
        }
        let rel = idx - self.ed_todo_scroll as usize;
        if rel >= self.editor_todo_visible_rows() {
            return rect(l.origin.x.0, l.origin.y.0, 0, 0);
        }
        let y = l.origin.y.0 + ED_TODO_ITEM_TOP + rel as u16 * ED_TODO_ITEM_H;
        if y + ED_TODO_ITEM_H > l.origin.y.0 + l.h.0 {
            return rect(l.origin.x.0, l.origin.y.0, 0, 0);
        }
        rect(
            l.origin.x.0 + 4,
            y,
            l.w.0.saturating_sub(8),
            ED_TODO_ITEM_H,
        )
    }

    /// 命中 TODO 列表哪个条目（返回实际扫描下标）。
    pub(crate) fn editor_todo_item_at(&self, x: u16, y: u16) -> Option<usize> {
        if self.ed_todo_collapsed || !rect_contains(self.editor_todo_list_rect(), x, y) {
            return None;
        }
        let n = self.editor_todo_panel_count();
        let mut i = self.ed_todo_scroll as usize;
        while i < n {
            let r = self.editor_todo_item_rect(i);
            if r.w.0 == 0 || r.h.0 == 0 {
                break;
            }
            if rect_contains(r, x, y) {
                return Some(i);
            }
            i += 1;
        }
        None
    }

    /// 滚动/切页后把 TODO 列表滚动偏移与选中项夹回有效范围。
    pub(crate) fn clamp_editor_todo_scroll(&mut self) {
        let n = self.editor_todo_panel_count();
        let vis = self.editor_todo_visible_rows();
        let max = n.saturating_sub(vis);
        if self.ed_todo_scroll as usize > max {
            self.ed_todo_scroll = max as u16;
        }
        if self.ed_todo_sel != u16::MAX && self.ed_todo_sel as usize >= n {
            self.ed_todo_sel = u16::MAX;
        }
    }

    /// 光标跳到编辑器第 `line` 行（0 基），并确保该行滚入可见区。
    fn editor_goto_line(&mut self, line: usize) {
        let total = self.editor.line_count();
        if total == 0 {
            return;
        }
        let ln = line.min(total.saturating_sub(1));
        let pos = self.editor.line_start(ln);
        self.editor.set_caret(pos);
        let vis = self.editor_visible();
        self.editor.page_rows = vis;
        self.editor.ensure_cursor_visible(vis);
    }

    /// 打开底部 TODO 工具窗（与 Terminal 互斥，共用同一停靠位置）。
    fn open_editor_todo(&mut self) -> Update {
        self.ed_bottom_tab = ED_BOTTOM_TODO;
        self.ed_cli_hidden = false;
        self.ed_cli_focus = false;
        self.ed_todo_focus = true;
        self.editor_todo_preview_clear_selection();
        if self.ed_term_h < ED_IDE_TODO_MIN_H {
            self.ed_term_h = ED_IDE_TODO_MIN_H;
        }
        self.clamp_editor_todo_scroll();
        Update::one(self.win_dirty_rect(App::Editor))
    }

    /// 切换底部 TODO 工具窗：已展开则收起底部停靠区，否则展开 TODO（并隐藏 Terminal）。
    fn toggle_editor_todo(&mut self) -> Update {
        if self.editor_ide_todo_visible() {
            self.ed_cli_focus = false;
            self.ed_todo_focus = false;
            self.ed_cli_hidden = true;
            self.editor_todo_preview_clear_selection();
            Update::one(self.win_dirty_rect(App::Editor))
        } else {
            self.open_editor_todo()
        }
    }

    /// TODO 页签对应的真实数据范围：项目/当前文件/范围都扫描当前缓冲（无 VCS 时更改页为空）。
    fn editor_todo_jump_selected(&mut self) -> bool {
        let mut buf = [0u16; ED_TODO_MAX];
        let n = self.editor_todo_scan(&mut buf);
        if n == 0 {
            return false;
        }
        let idx = if self.ed_todo_sel == u16::MAX {
            self.ed_todo_sel = 0;
            0
        } else {
            self.ed_todo_sel as usize
        };
        if idx >= n {
            return false;
        }
        let line = buf[idx] as usize;
        self.ed_cli_focus = false;
        self.ed_todo_focus = false;
        self.ed_cli_hidden = true;
        self.editor_todo_preview_clear_selection();
        self.editor_goto_line(line);
        true
    }

    /// 底部 TODO 工具窗点击（页签 / 左侧工具按钮 / 分组行 / 列表条目 / 关闭 ×）。
    fn editor_todo_click(&mut self, x: u16, y: u16) -> Update {
        if rect_contains(self.editor_todo_close_rect(), x, y) {
            self.ed_cli_hidden = true;
            self.ed_cli_focus = false;
            self.ed_todo_focus = false;
            self.editor_todo_preview_clear_selection();
            return Update::one(self.win_dirty_rect(App::Editor));
        }
        if self.editor_ide_todo_visible() {
            self.ed_todo_focus = true;
            self.ed_cli_focus = false;
        }
        // 页签切换。
        let mut k = 0usize;
        while k < ED_TODO_TABS.len() {
            if rect_contains(self.editor_todo_tab_rect(k), x, y) {
                self.ed_todo_tab = k as u8;
                self.ed_todo_sel = u16::MAX;
                self.ed_todo_scroll = 0;
                self.editor_todo_preview_clear_selection();
                return Update::one(self.win_dirty_rect(App::Editor));
            }
            k += 1;
        }
        // 左侧竖向工具按钮：上一条 / 下一条 / 折叠分组 / 跳转编辑器 / 刷新。
        let mut b = 0usize;
        while b < ED_TODO_TOOLS {
            if rect_contains(self.editor_todo_tool_rect(b), x, y) {
                self.editor_todo_preview_clear_selection();
                let n = self.editor_todo_panel_count();
                match b {
                    0 => {
                        if n > 0 {
                            self.ed_todo_sel = if self.ed_todo_sel == u16::MAX {
                                0
                            } else {
                                self.ed_todo_sel.saturating_sub(1)
                            };
                        }
                    }
                    1 => {
                        if n > 0 {
                            self.ed_todo_sel = if self.ed_todo_sel == u16::MAX {
                                0
                            } else {
                                (self.ed_todo_sel as usize + 1).min(n - 1) as u16
                            };
                        }
                    }
                    2 => self.ed_todo_collapsed = !self.ed_todo_collapsed,
                    3 => {
                        self.editor_todo_jump_selected();
                        return Update::one(self.win_dirty_rect(App::Editor));
                    }
                    _ => {
                        // 刷新：清空选中并回到列表顶部（扫描本身每次实时读缓冲）。
                        self.ed_todo_sel = u16::MAX;
                        self.ed_todo_scroll = 0;
                    }
                }
                self.clamp_editor_todo_scroll();
                return Update::one(self.win_dirty_rect(App::Editor));
            }
            b += 1;
        }
        // 文件分组行：点击折叠/展开条目列表。
        if rect_contains(self.editor_todo_group_rect(), x, y) {
            self.ed_todo_collapsed = !self.ed_todo_collapsed;
            self.clamp_editor_todo_scroll();
            return Update::one(self.win_dirty_rect(App::Editor));
        }
        // 列表条目：首次点击选中并更新预览，再次点击同一项跳到对应行。
        if let Some(idx) = self.editor_todo_item_at(x, y) {
            let same = self.ed_todo_sel == idx as u16;
            self.ed_todo_sel = idx as u16;
            self.editor_todo_preview_clear_selection();
            if same {
                self.editor_todo_jump_selected();
            }
            return Update::one(self.win_dirty_rect(App::Editor));
        }
        // 右侧源码预览：单击放置光标并进入拖选，双击选词、三击选整行。
        if rect_contains(self.editor_todo_preview_rect(), x, y) {
            if let Some(pos) = self.editor_todo_preview_pos_at(x, y, false) {
                let mut count = 1u8;
                if let Some(now) = self.now_ms {
                    if let Some((lx, ly, lc, lt)) = self.last_todo_prev_click {
                        if now >= lt
                            && now - lt <= DOUBLE_CLICK_MS
                            && x.abs_diff(lx) <= DOUBLE_CLICK_SLOP
                            && y.abs_diff(ly) <= DOUBLE_CLICK_SLOP
                        {
                            count = lc.saturating_add(1).min(3);
                        }
                    }
                    self.last_todo_prev_click = Some((x, y, count, now));
                }
                match count {
                    1 => {
                        self.ed_todo_prev_sel = aui_editor::Selection::caret(pos as u16);
                        self.ed_todo_prev_drag = true;
                    }
                    2 => {
                        self.ed_todo_prev_sel = self.editor_todo_preview_word_at(pos);
                        self.ed_todo_prev_drag = false;
                    }
                    _ => {
                        let line = self.editor_todo_line_at(pos);
                        let (ls, le) = self.editor.line_bounds(line);
                        self.ed_todo_prev_sel = aui_editor::Selection::range(ls as u16, le as u16);
                        self.ed_todo_prev_drag = false;
                    }
                }
                return Update::one(self.win_dirty_rect(App::Editor));
            }
            if !self.ed_todo_prev_sel.is_empty() {
                self.editor_todo_preview_clear_selection();
                return Update::one(self.win_dirty_rect(App::Editor));
            }
        }
        Update::none()
    }

    /// Project 卡片右上角折叠 × 的点击热区（22×22，包住 12×12 图标）。
    pub(crate) fn editor_project_close_rect(&self) -> Rect {
        let p = self.editor_project_rect();
        if p.w.0 == 0 {
            return p;
        }
        rect(
            p.origin.x.0 + p.w.0.saturating_sub(30),
            p.origin.y.0 + 4,
            22,
            22,
        )
    }

    /// 右侧 Maven 工具窗（圆角白卡片，只占顶部编辑行，宽度可由分隔条拖动）。
    pub(crate) fn editor_right_panel_rect(&self) -> Rect {
        let inner = self.editor_ide_inner_rect();
        if !self.editor_ide_right_visible() {
            return rect(inner.origin.x.0, inner.origin.y.0, 0, 0);
        }
        let (_, r) = self.editor_ide_widths();
        rect(
            inner.origin.x.0 + inner.w.0.saturating_sub(r),
            inner.origin.y.0,
            r,
            self.editor_ide_top_h(),
        )
    }

    /// Maven 卡片右上角折叠 × 的点击热区（22×22，包住 12×12 图标）。
    pub(crate) fn editor_right_close_rect(&self) -> Rect {
        let p = self.editor_right_panel_rect();
        if p.w.0 == 0 {
            return p;
        }
        rect(
            p.origin.x.0 + p.w.0.saturating_sub(30),
            p.origin.y.0 + 4,
            22,
            22,
        )
    }

    /// Maven 折叠后在编辑岛右上角显示的展开按钮（灰底上的白色圆角小卡片）。
    pub(crate) fn editor_right_restore_rect(&self) -> Rect {
        let inner = self.editor_ide_inner_rect();
        if !self.editor_ide_right_fits()
            || !self.ed_right_hidden
            || self.editor_project_kind() == ED_PROJECT_NONE
        {
            return rect(inner.origin.x.0, inner.origin.y.0, 0, 0);
        }
        rect(
            inner.origin.x.0 + inner.w.0.saturating_sub(30),
            inner.origin.y.0 + 6,
            22,
            22,
        )
    }

    /// 底部停靠区（Terminal / TODO 共用位置，从主编辑区左缘延伸到右侧工具窗右缘）。
    pub(crate) fn editor_bottom_panel_rect(&self) -> Rect {
        let inner = self.editor_ide_inner_rect();
        if !self.editor_ide_bottom_visible() {
            return rect(inner.origin.x.0, inner.origin.y.0, 0, 0);
        }
        let isl = self.editor_island_rect();
        let top = inner.origin.y.0 + self.editor_ide_top_h() + ED_IDE_GAP;
        rect(
            isl.origin.x.0,
            top,
            inner.origin.x.0 + inner.w.0 - isl.origin.x.0,
            inner.origin.y.0 + inner.h.0 - top,
        )
    }

    /// 底部 Terminal 面板（当前停靠区选中 Terminal 时返回共用位置）。
    pub(crate) fn editor_terminal_rect(&self) -> Rect {
        if self.editor_ide_bottom_visible() && self.ed_bottom_tab == ED_BOTTOM_TERMINAL {
            self.editor_bottom_panel_rect()
        } else {
            let inner = self.editor_ide_inner_rect();
            rect(inner.origin.x.0, inner.origin.y.0, 0, 0)
        }
    }

    /// 底部 TODO 面板（与 Terminal 同一位置，互斥显示）。
    pub(crate) fn editor_todo_panel_rect(&self) -> Rect {
        if self.editor_ide_bottom_visible() && self.ed_bottom_tab == ED_BOTTOM_TODO {
            self.editor_bottom_panel_rect()
        } else {
            let inner = self.editor_ide_inner_rect();
            rect(inner.origin.x.0, inner.origin.y.0, 0, 0)
        }
    }

    /// Project 与主编辑岛之间的 6px 竖向分隔条（可向左右拖动改 Project 宽）。
    pub(crate) fn editor_project_splitter_rect(&self) -> Rect {
        let inner = self.editor_ide_inner_rect();
        if !self.editor_ide_side_visible() {
            return rect(inner.origin.x.0, inner.origin.y.0, 0, 0);
        }
        let rail = self.editor_rail_rect();
        let (p, _) = self.editor_ide_widths();
        rect(
            rail.origin.x.0 + rail.w.0 + 4 + p,
            inner.origin.y.0,
            ED_IDE_COL_GAP,
            inner.h.0,
        )
    }

    /// 主编辑岛与 Maven 之间的 6px 竖向分隔条（可左右拖动改 Maven 宽）。
    pub(crate) fn editor_right_splitter_rect(&self) -> Rect {
        let inner = self.editor_ide_inner_rect();
        if !self.editor_ide_right_visible() {
            return rect(inner.origin.x.0, inner.origin.y.0, 0, 0);
        }
        let r = self.editor_right_panel_rect();
        rect(
            r.origin.x.0.saturating_sub(ED_IDE_COL_GAP),
            inner.origin.y.0,
            ED_IDE_COL_GAP,
            self.editor_ide_top_h(),
        )
    }

    /// 编辑行与底部停靠区（Terminal / TODO）之间的 8px 横向分隔条（可上下拖动改高度）。
    pub(crate) fn editor_terminal_splitter_rect(&self) -> Rect {
        let inner = self.editor_ide_inner_rect();
        if !self.editor_ide_bottom_visible() {
            return rect(inner.origin.x.0, inner.origin.y.0, 0, 0);
        }
        let term = self.editor_bottom_panel_rect();
        rect(
            term.origin.x.0,
            term.origin.y.0.saturating_sub(ED_IDE_GAP),
            inner.origin.x.0 + inner.w.0 - term.origin.x.0,
            ED_IDE_GAP,
        )
    }

    /// 当前画面会显示蓝条的 IDE 分隔条热区：拖动中的活动条，或指针悬停的条。
    /// 供 `on_pointer_move` 登记脏矩形——否则内核只重画指针小格，蓝条会被
    /// 裁成碎片并在移开后留下残影。
    pub(crate) fn editor_splitter_indicator_rect(&self, x: u16, y: u16) -> Option<Rect> {
        let ps = self.editor_project_splitter_rect();
        let rs = self.editor_right_splitter_rect();
        let ts = self.editor_terminal_splitter_rect();
        let ds = self.editor_todo_splitter_rect();
        match self.ed_split {
            ED_SPLIT_PROJECT => return Some(ps),
            ED_SPLIT_RIGHT => return Some(rs),
            ED_SPLIT_TERM => return Some(ts),
            ED_SPLIT_TODO => return Some(ds),
            _ => {}
        }
        if self.ed_split != ED_SPLIT_NONE || self.top_app_at(x, y) != Some(App::Editor) {
            return None;
        }
        if rect_contains(ts, x, y) {
            return Some(ts);
        }
        if ds.w.0 > 0 && rect_contains(ds, x, y) {
            return Some(ds);
        }
        if rect_contains(rs, x, y) {
            return Some(rs);
        }
        if rect_contains(ps, x, y) {
            return Some(ps);
        }
        None
    }

    /// 命中 IDE 分隔条：0 无 / 1 Project / 2 Maven / 3 Terminal / 4 TODO 左右分栏。
    pub(crate) fn editor_splitter_at(&self, x: u16, y: u16) -> u8 {
        if rect_contains(self.editor_terminal_splitter_rect(), x, y) {
            return ED_SPLIT_TERM;
        }
        if rect_contains(self.editor_todo_splitter_rect(), x, y) {
            return ED_SPLIT_TODO;
        }
        if rect_contains(self.editor_right_splitter_rect(), x, y) {
            return ED_SPLIT_RIGHT;
        }
        if rect_contains(self.editor_project_splitter_rect(), x, y) {
            return ED_SPLIT_PROJECT;
        }
        ED_SPLIT_NONE
    }

    /// Project 树列表区（标题 34px + 工程根行 28px 之下）。
    pub(crate) fn editor_project_list_rect(&self) -> Rect {
        let p = self.editor_project_rect();
        rect(
            p.origin.x.0 + 8,
            p.origin.y.0 + 66,
            p.w.0.saturating_sub(16),
            p.h.0.saturating_sub(72),
        )
    }

    /// 工程根行 `aurora-os` 热区（点击折叠/展开整棵树）。
    pub(crate) fn editor_project_root_rect(&self) -> Rect {
        let p = self.editor_project_rect();
        if p.w.0 == 0 || p.h.0 < 40 {
            return rect(p.origin.x.0, p.origin.y.0, 0, 0);
        }
        rect(
            p.origin.x.0 + 4,
            p.origin.y.0 + 38,
            p.w.0.saturating_sub(8),
            24,
        )
    }

    /// 把快照目录槽展开成线性可见行：根目录 → 子目录递归（受折叠位与行数上限约束）。
    fn walk_project_tree(
        files: &FilesState,
        slot: u8,
        depth: u8,
        closed: u32,
        out: &mut [EdTreeRow; ED_TREE_MAX_ROWS],
        n: &mut usize,
    ) {
        if depth > 6 || *n >= ED_TREE_MAX_ROWS {
            return;
        }
        let entries = files.tree_entries(slot);
        let mut i = 0usize;
        while i < entries.len() && *n < ED_TREE_MAX_ROWS {
            let e = &entries[i];
            let child = e.child();
            let has_children = e.is_dir()
                && child != u8::MAX
                && child != slot
                && files.tree_parent(child) == Some(slot)
                && !files.tree_entries(child).is_empty();
            let collapsed =
                e.is_dir() && has_children && (closed & (1u32 << (child & 31))) != 0;
            out[*n] = EdTreeRow {
                slot,
                entry_idx: i as u8,
                depth,
                has_children,
                collapsed,
            };
            *n += 1;
            if has_children && !collapsed {
                Self::walk_project_tree(files, child, depth + 1, closed, out, n);
            }
            i += 1;
        }
    }

    /// 当前 Project 树可见行快照（固定容量数组，零堆）。
    pub(crate) fn editor_project_tree_rows(
        &self,
    ) -> ([EdTreeRow; ED_TREE_MAX_ROWS], usize) {
        let mut out = [EdTreeRow::EMPTY; ED_TREE_MAX_ROWS];
        let mut n = 0usize;
        if !self.ed_tree_root_closed {
            Self::walk_project_tree(
                &self.files,
                0,
                1,
                self.ed_tree_collapsed,
                &mut out,
                &mut n,
            );
        }
        (out, n)
    }

    /// Project 树可见行数（根节点折叠时为 0）。
    pub(crate) fn editor_project_row_count(&self) -> usize {
        self.editor_project_tree_rows().1
    }

    /// Project 树第 `row` 行信息。
    pub(crate) fn editor_project_row_info(&self, row: usize) -> Option<EdTreeRow> {
        let (rows, n) = self.editor_project_tree_rows();
        if row < n {
            Some(rows[row])
        } else {
            None
        }
    }

    /// Project 树第 `row` 行对应条目名称（测试/辅助定位用）。
    #[cfg(test)]
    pub(crate) fn editor_project_row_name(&self, row: usize) -> Option<&str> {
        let r = self.editor_project_row_info(row)?;
        self.files
            .tree_entries(r.slot)
            .get(r.entry_idx as usize)
            .map(|e| e.name())
    }

    /// Project 列表可见行数（按 24px 行高；高度不足时至少 0）。
    pub(crate) fn editor_project_visible_rows(&self) -> usize {
        let l = self.editor_project_list_rect();
        (l.h.0 / 24) as usize
    }

    /// Project 树最大滚动行数（展平行数减去可见行数）。
    pub(crate) fn editor_project_max_scroll(&self) -> usize {
        self.editor_project_row_count()
            .saturating_sub(self.editor_project_visible_rows())
    }

    /// Project 树滚动条轨道（卡片右缘 12px 宽，从列表顶部到卡片底部）。
    pub(crate) fn editor_project_scroll_track_rect(&self) -> Rect {
        let p = self.editor_project_rect();
        if p.w.0 < 16 || p.h.0 < 80 {
            return rect(p.origin.x.0, p.origin.y.0, 0, 0);
        }
        let l = self.editor_project_list_rect();
        rect(
            p.origin.x.0 + p.w.0.saturating_sub(12),
            l.origin.y.0,
            12,
            l.h.0,
        )
    }

    /// 折叠/收起后把 Project 树滚动偏移夹回有效范围。
    pub(crate) fn clamp_editor_tree_scroll(&mut self) {
        let max = self.editor_project_max_scroll();
        let cur = self.ed_tree_scroll as usize;
        if cur > max {
            self.ed_tree_scroll = max as u8;
        }
    }

    /// Maven 内容可见行数与最大滚动行数（面板随 Terminal 拖动变矮时出现滚动）。
    pub(crate) fn editor_maven_scroll_range(&self) -> (usize, usize) {
        let p = self.editor_right_panel_rect();
        if p.h.0 <= 76 {
            return (0, 0);
        }
        let track_h = p.h.0.saturating_sub(76);
        let visible = (track_h / 24).max(1) as usize;
        let total = editor_project_rows(self.editor_project_kind()).len();
        (visible, total.saturating_sub(visible))
    }

    /// Maven 列表滚动条轨道（卡片右缘 12px，从内容顶部到卡片底部留 4px）。
    pub(crate) fn editor_maven_scroll_track_rect(&self) -> Rect {
        let p = self.editor_right_panel_rect();
        if p.w.0 < 16 || p.h.0 <= 76 {
            return rect(p.origin.x.0, p.origin.y.0, 0, 0);
        }
        rect(
            p.origin.x.0 + p.w.0.saturating_sub(12),
            p.origin.y.0 + 72,
            12,
            p.h.0.saturating_sub(76),
        )
    }

    /// 内嵌 CLI 历史区可见行数（正文行高 16，底部保留 1 行给提示符/输入）。
    pub(crate) fn editor_cli_history_rows(&self) -> usize {
        let p = self.editor_terminal_rect();
        if p.h.0 < 48 {
            return 0;
        }
        let top = p.origin.y.0 + 38;
        let bottom = p.origin.y.0 + p.h.0.saturating_sub(8);
        if bottom <= top {
            return 0;
        }
        let max_rows = ((bottom - top) / 16).max(1) as usize;
        max_rows.saturating_sub(1)
    }

    /// 内嵌 CLI 回滚区最大滚动行数（历史行数减去可见历史行数）。
    pub(crate) fn editor_cli_scroll_max(&self) -> usize {
        (self.ed_cli.count() as usize).saturating_sub(self.editor_cli_history_rows())
    }

    /// 内嵌 CLI 历史区当前顶部行号（随 `ed_cli_scroll` 距底回看）。
    pub(crate) fn editor_cli_display_start(&self) -> usize {
        let count = self.ed_cli.count() as usize;
        let rows = self.editor_cli_history_rows();
        let scroll = (self.ed_cli_scroll as usize).min(self.editor_cli_scroll_max());
        count.saturating_sub(rows).saturating_sub(scroll)
    }

    /// 内嵌 CLI 历史区滚动条轨道（深色 Terminal 卡片右缘）。
    pub(crate) fn editor_cli_scroll_track_rect(&self) -> Rect {
        let p = self.editor_terminal_rect();
        let rows = self.editor_cli_history_rows();
        if p.w.0 < 24 || rows == 0 {
            return rect(p.origin.x.0, p.origin.y.0, 0, 0);
        }
        rect(
            p.origin.x.0 + p.w.0.saturating_sub(12),
            p.origin.y.0 + 38,
            12,
            (rows as u16).saturating_mul(16),
        )
    }

    /// 编辑器模块滚动条轨道（右侧 12px）及其外扩 4px 热区，返回指针所在轨道用于局部重绘。
    pub(crate) fn editor_module_scroll_hover_rect(&self, x: u16, y: u16) -> Option<Rect> {
        if self.top_app_at(x, y) != Some(App::Editor) {
            return None;
        }
        let rails = [
            self.editor_project_scroll_track_rect(),
            self.editor_maven_scroll_track_rect(),
            self.editor_cli_scroll_track_rect(),
        ];
        for r in rails {
            if r.w.0 == 0 || r.h.0 == 0 {
                continue;
            }
            let hit = rect(
                r.origin.x.0.saturating_sub(4),
                r.origin.y.0,
                r.w.0.saturating_add(8),
                r.h.0,
            );
            if rect_contains(hit, x, y) {
                return Some(r);
            }
        }
        None
    }

    /// Project 树第 `row` 行矩形（行高 24px；随滚动偏移定位，滚出可视区的行贴顶）。
    pub(crate) fn editor_project_row_rect(&self, row: usize) -> Rect {
        let l = self.editor_project_list_rect();
        let scroll = (self.ed_tree_scroll as usize).min(self.editor_project_max_scroll());
        let rel = row.saturating_sub(scroll) as u16;
        rect(
            l.origin.x.0,
            l.origin.y.0.saturating_add(rel.saturating_mul(24)),
            l.w.0,
            24,
        )
    }

    /// 命中 Project 树行（返回展平后的绝对行号，已加滚动偏移）。
    pub(crate) fn editor_project_row_at(&self, x: u16, y: u16) -> Option<usize> {
        let l = self.editor_project_list_rect();
        if !rect_contains(l, x, y) {
            return None;
        }
        let local = (y - l.origin.y.0) as usize / 24;
        let visible = (l.h.0 / 24) as usize;
        let scroll = (self.ed_tree_scroll as usize).min(self.editor_project_max_scroll());
        let row = scroll + local;
        if local < visible && row < self.editor_project_row_count() {
            Some(row)
        } else {
            None
        }
    }

    /// 菜单栏右侧控件的右边界（窗口按钮样式 1 时给右上三键让位）。
    fn editor_titlebar_right(&self) -> u16 {
        let w = self.win_rect(App::Editor);
        let reserve = if self.settings_ui.display.window_button_style == 1 {
            6 + CAPTION_W * 3 + 4 + 8
        } else {
            8
        };
        w.origin.x.0 + w.w.0 - reserve
    }

    /// 菜单栏行控件（项目胶囊 / 运行配置 / 搜索 / 设置）是否显示。
    /// 它们与窗口三点/菜单项同处 `ED_MENUBAR_H` 顶行，不再有独立标题栏。
    pub(crate) fn editor_top_controls_visible(&self) -> bool {
        let w = self.win_rect(App::Editor);
        (self.settings_ui.display.window_button_style != 1 && w.w.0 >= 560) || w.w.0 >= 620
    }

    /// 菜单栏项目下拉胶囊（`aurora-os ▾`），排在「帮助」菜单右侧。
    pub(crate) fn editor_project_pill_rect(&self) -> Rect {
        let mb = self.editor_menubar_rect();
        if !self.editor_top_controls_visible() {
            return rect(mb.origin.x.0, mb.origin.y.0, 0, 0);
        }
        let last = self
            .editor_menu_button_rect(crate::editor_menu::ED_MENU_COUNT - 1);
        let x = last.origin.x.0 + last.w.0 + 14;
        let sr = self.editor_top_search_rect();
        let rp = self.editor_run_pill_rect();
        let right_limit = if rp.w.0 > 0 { rp.origin.x.0 } else { sr.origin.x.0 };
        // 窄窗口放不下项目胶囊 + 文件名时整组隐藏，避免压住右侧运行配置/搜索。
        if x + 112 + 12 > right_limit {
            return rect(x, mb.origin.y.0, 0, 0);
        }
        rect(
            x,
            mb.origin.y.0 + crate::editor_menu::ED_MENUBAR_H.saturating_sub(24) / 2,
            112,
            24,
        )
    }

    /// 菜单栏运行配置胶囊（绿色播放 + 「运行 Maven / Python / Vue / React」）。
    /// 只有识别到对应项目类型时才显示；未知项目不占位。
    pub(crate) fn editor_run_pill_rect(&self) -> Rect {
        let mb = self.editor_menubar_rect();
        if !self.editor_top_controls_visible() || self.editor_run_pill_label().is_none() {
            return rect(mb.origin.x.0, mb.origin.y.0, 0, 0);
        }
        let sr = self.editor_top_search_rect();
        let y = mb.origin.y.0 + crate::editor_menu::ED_MENUBAR_H.saturating_sub(24) / 2;
        rect(
            sr.origin.x.0.saturating_sub(6 + ED_RUN_PILL_W),
            y,
            ED_RUN_PILL_W,
            24,
        )
    }

    /// 菜单栏搜索图标按钮（固定靠右，不受运行胶囊显隐影响）。
    pub(crate) fn editor_top_search_rect(&self) -> Rect {
        let mb = self.editor_menubar_rect();
        if !self.editor_top_controls_visible() {
            return rect(mb.origin.x.0, mb.origin.y.0, 0, 0);
        }
        let right = self.editor_titlebar_right();
        let y = mb.origin.y.0 + crate::editor_menu::ED_MENUBAR_H.saturating_sub(24) / 2;
        rect(right.saturating_sub(56), y, 26, 24)
    }

    /// 标题栏设置齿轮按钮。
    pub(crate) fn editor_top_settings_rect(&self) -> Rect {
        let r = self.editor_top_search_rect();
        if r.w.0 == 0 {
            return r;
        }
        rect(r.origin.x.0 + 30, r.origin.y.0, 26, 24)
    }

    /// 内嵌 Terminal 面板右上角收起按钮（点击后隐藏面板，“运行/终端”可再展开）。
    pub(crate) fn editor_terminal_close_rect(&self) -> Rect {
        let p = self.editor_terminal_rect();
        if p.w.0 == 0 {
            return p;
        }
        rect(p.origin.x.0 + p.w.0.saturating_sub(24), p.origin.y.0 + 5, 20, 20)
    }

    /// 内嵌 Terminal 面板右上角“清屏”按钮。
    pub(crate) fn editor_terminal_clear_rect(&self) -> Rect {
        let c = self.editor_terminal_close_rect();
        if c.w.0 == 0 {
            return c;
        }
        rect(c.origin.x.0.saturating_sub(42), c.origin.y.0, 38, 20)
    }

    /// 内嵌终端标签页宽度：左 8 + 标题宽（至少 24）+ 2 + 关闭热区 16 + 右 4。
    fn editor_terminal_tab_w(&self, i: usize) -> u16 {
        let mut tb = [0u8; 12];
        let title = editor_cli_tab_title(i, &mut tb);
        ED_CLI_TAB_PAD_L
            .saturating_add(text_w(title, 1).max(24))
            .saturating_add(2)
            .saturating_add(ED_CLI_TAB_CLOSE)
            .saturating_add(ED_CLI_TAB_PAD_R)
    }

    /// 标签起始坐标：标题 “Terminal” 右侧 10px，纵向与旧 Local 胶囊一致（头部 +5）。
    fn editor_terminal_tab_x0(&self) -> (u16, u16) {
        let p = self.editor_terminal_rect();
        let x = p
            .origin
            .x
            .0
            .saturating_add(32)
            .saturating_add(text_w("Terminal", 1))
            .saturating_add(10);
        (x, p.origin.y.0 + 5)
    }

    /// 标签区可用右界（清屏按钮左侧 6px；面板隐藏/过窄时返回 0）。
    fn editor_terminal_tab_limit(&self) -> u16 {
        let p = self.editor_terminal_rect();
        if p.w.0 == 0 || p.h.0 < 40 {
            return 0;
        }
        let clear = self.editor_terminal_clear_rect();
        let (x0, _) = self.editor_terminal_tab_x0();
        if clear.w.0 == 0 || clear.origin.x.0 <= x0 {
            return 0;
        }
        clear.origin.x.0.saturating_sub(6)
    }

    /// 当前宽度下能完整画出的标签数（从左到右；放不下的尾部不画也不响应命中）。
    pub(crate) fn editor_terminal_visible_tabs(&self) -> usize {
        let limit = self.editor_terminal_tab_limit();
        if limit == 0 {
            return 0;
        }
        let (x0, _) = self.editor_terminal_tab_x0();
        let mut x = x0;
        let mut n = 0usize;
        let total = self.ed_cli.tab_count();
        while n < total {
            let w = self.editor_terminal_tab_w(n);
            if x.saturating_add(w) > limit {
                break;
            }
            x = x.saturating_add(w).saturating_add(ED_CLI_TAB_GAP);
            n += 1;
        }
        n
    }

    /// 第 i 个内嵌终端标签背景矩形；不可见（面板隐藏/越界/放不下）返回零宽矩形。
    pub(crate) fn editor_terminal_tab_rect(&self, i: usize) -> Rect {
        let (x0, y) = self.editor_terminal_tab_x0();
        if i >= self.editor_terminal_visible_tabs() {
            return rect(x0, y, 0, 0);
        }
        let mut x = x0;
        let mut k = 0usize;
        while k < i {
            x = x
                .saturating_add(self.editor_terminal_tab_w(k))
                .saturating_add(ED_CLI_TAB_GAP);
            k += 1;
        }
        rect(x, y, self.editor_terminal_tab_w(i), ED_CLI_TAB_H)
    }

    /// 第 i 个标签右侧的关闭热区（16×16，垂直居中于 20px 高的 tab）。
    pub(crate) fn editor_terminal_tab_close_rect(&self, i: usize) -> Rect {
        let tab = self.editor_terminal_tab_rect(i);
        if tab.w.0 == 0 {
            return tab;
        }
        rect(
            tab.origin.x.0
                + tab.w.0
                    .saturating_sub(ED_CLI_TAB_PAD_R + ED_CLI_TAB_CLOSE),
            tab.origin.y.0 + (tab.h.0.saturating_sub(ED_CLI_TAB_CLOSE)) / 2,
            ED_CLI_TAB_CLOSE,
            ED_CLI_TAB_CLOSE,
        )
    }

    /// 标签区末尾的「+」新建标签按钮：至少露出第一个 tab 且其后放得下 20×20 才有效。
    pub(crate) fn editor_terminal_plus_rect(&self) -> Rect {
        let limit = self.editor_terminal_tab_limit();
        let vis = self.editor_terminal_visible_tabs();
        if limit == 0 || vis == 0 {
            return rect(0, 0, 0, 0);
        }
        let (x0, y) = self.editor_terminal_tab_x0();
        let mut x = x0;
        let mut k = 0usize;
        while k < vis {
            x = x
                .saturating_add(self.editor_terminal_tab_w(k))
                .saturating_add(ED_CLI_TAB_GAP);
            k += 1;
        }
        if x.saturating_add(ED_CLI_PLUS) > limit {
            return rect(x, y, 0, 0);
        }
        rect(x, y, ED_CLI_PLUS, ED_CLI_PLUS)
    }

    /// 新建内嵌终端标签页并聚焦；达到上限时在状态栏给出提示。
    fn new_editor_cli_tab(&mut self) -> bool {
        if self.ed_cli.new_tab() {
            self.ed_cli_hidden = false;
            self.ed_bottom_tab = ED_BOTTOM_TERMINAL;
            self.ed_todo_focus = false;
            self.ed_cli_focus = true;
            self.ed_cli_scroll = 0;
            self.ed_cli_sel_all = false;
            true
        } else {
            self.editor.notice = Some("终端标签页已达上限（4 个）");
            false
        }
    }

    /// 关闭第 i 个内嵌终端标签；关闭最后一个时收起面板（不清空会话，运行胶囊可再展开）。
    fn close_editor_cli_tab(&mut self, i: usize) -> bool {
        if i >= self.ed_cli.tab_count() {
            return false;
        }
        self.ed_cli_scroll = 0;
        self.ed_cli_sel_all = false;
        if self.ed_cli.tab_count() <= 1 {
            self.ed_cli_focus = false;
            self.ed_cli_hidden = true;
            return true;
        }
        if self.ed_cli.close_tab(i) {
            self.ed_cli_focus = true;
            return true;
        }
        false
    }

    /// 切换内嵌终端标签：重置滚动与全选并聚焦面板。
    fn switch_editor_cli_tab(&mut self, i: usize) {
        if self.ed_cli.switch_tab(i) {
            self.ed_cli_scroll = 0;
            self.ed_cli_sel_all = false;
            self.ed_cli_focus = true;
        }
    }

    /// 内嵌 CLI 是否正在接收键盘输入。
    pub(crate) fn editor_cli_focused(&self) -> bool {
        self.ed_cli_focus
            && self.editor_ide_terminal_visible()
            && self.focused_app() == Some(App::Editor)
    }

    /// 把键盘焦点交给编辑器内嵌 CLI（必要时重新展开底部面板；TODO 占据时切换回 Terminal）。
    fn focus_editor_cli(&mut self) -> Update {
        self.cancel_editor_ime();
        self.ed_cli_hidden = false;
        self.ed_bottom_tab = ED_BOTTOM_TERMINAL;
        self.ed_todo_focus = false;
        self.ed_cli_focus = true;
        if !self.wins[App::Editor.index()].open {
            return Update::none();
        }
        Update::one(self.win_dirty_rect(App::Editor))
    }

    /// 主编辑岛（白色圆角卡片；标签栏 + 查找栏 + 正文都在岛内）。
    pub(crate) fn editor_island_rect(&self) -> Rect {
        let inner = self.editor_ide_inner_rect();
        let left = if self.editor_ide_side_visible() {
            let (p, _) = self.editor_ide_widths();
            let rail = self.editor_rail_rect();
            rail.origin.x.0 + rail.w.0 + 4 + p + ED_IDE_COL_GAP
        } else if self.editor_ide_rail_visible() {
            let rail = self.editor_rail_rect();
            rail.origin.x.0 + rail.w.0 + 4
        } else {
            inner.origin.x.0
        };
        let right = if self.editor_ide_right_visible() {
            self.editor_right_panel_rect()
                .origin
                .x
                .0
                .saturating_sub(ED_IDE_COL_GAP)
        } else {
            inner.origin.x.0 + inner.w.0
        };
        rect(
            left,
            inner.origin.y.0,
            right.saturating_sub(left).max(80),
            self.editor_ide_top_h(),
        )
    }

    /// 标签栏（岛顶部 38px）。
    pub(crate) fn editor_tabs_rect(&self) -> Rect {
        let isl = self.editor_island_rect();
        rect(isl.origin.x.0, isl.origin.y.0, isl.w.0, ED_TABS_H)
    }

    /// 活动标签 pill（6px 圆角、28px 高，不画下划线）。
    pub(crate) fn editor_tab_rect(&self) -> Rect {
        let tabs = self.editor_tabs_rect();
        let tw = text_w(self.ed_file.name(), 1).max(56) + 48;
        let w = tw.min(tabs.w.0.saturating_sub(12)).max(96);
        rect(
            tabs.origin.x.0 + 6,
            tabs.origin.y.0 + (ED_TABS_H.saturating_sub(ED_TAB_H)) / 2,
            w,
            ED_TAB_H,
        )
    }

    /// 活动标签右侧关闭按钮热区（固定标签不显示/不可点）。
    pub(crate) fn editor_tab_close_rect(&self) -> Rect {
        let tab = self.editor_tab_rect();
        if tab.w.0 <= 30 || self.ed_tab_pinned || self.editor.is_dirty() {
            return rect(tab.origin.x.0, tab.origin.y.0, 0, 0);
        }
        rect(
            tab.origin.x.0 + tab.w.0.saturating_sub(24),
            tab.origin.y.0 + (ED_TAB_H.saturating_sub(20)) / 2,
            20,
            20,
        )
    }

    /// 编辑器正文区（不含底部状态栏；查找/大文件 banner 打开时自动下移）。
    pub(crate) fn editor_area_rect(&self) -> Rect {
        let isl = self.editor_island_rect();
        let top = isl.origin.y.0 + ED_TABS_H + self.editor_banner_height() + self.editor_find_height();
        rect(
            isl.origin.x.0,
            top,
            isl.w.0,
            isl.origin.y.0 + isl.h.0 - top,
        )
    }

    /// 大文件只读 banner 高度：仅分页浏览模式占位。
    pub(crate) fn editor_banner_height(&self) -> u16 {
        if self.editor.is_paged() {
            ED_BANNER_H
        } else {
            0
        }
    }

    /// 大文件只读 banner 矩形（标签栏下方）。
    pub(crate) fn editor_banner_rect(&self) -> Rect {
        let isl = self.editor_island_rect();
        rect(
            isl.origin.x.0,
            isl.origin.y.0 + ED_TABS_H,
            isl.w.0,
            self.editor_banner_height(),
        )
    }

    /// 编辑器右键菜单项是否可用（大文件只读模式全部禁用）。
    pub(crate) fn editor_ctx_item_enabled(&self, i: usize) -> bool {
        if self.editor.is_paged() {
            return false;
        }
        match i {
            0 => self.editor.can_undo(),
            1 => self.editor.can_redo(),
            2 => self.editor.selection_len() > 0 && !self.ed_file.read_only,
            3 => self.editor.selection_len() > 0,
            4 => !self.editor.clip.is_empty() && !self.ed_file.read_only,
            5 => self.editor.byte_len() > 0,
            6 | 7 => true,
            8..=11 => self.editor.byte_len() > 0,
            _ => false,
        }
    }

    /// 标签页右键菜单项是否可用（单标签下关闭其他/左/右与未实现的拆分等灰显）。
    pub(crate) fn editor_tab_ctx_item_enabled(&self, i: usize) -> bool {
        matches!(i, 0 | 2 | 6 | 7 | 10)
    }

    /// 内嵌终端右键菜单项是否可用：新建标签页在未达 4 个 tab 上限时可用；关闭会话
/// 关闭当前 tab（仅剩一个时收起面板）；查找与拆分尚无对应后端，继续灰显。
    pub(crate) fn editor_term_ctx_item_enabled(&self, i: usize) -> bool {
        match i {
            1 => self.ed_cli.tab_count() < ED_CLI_TABS,
            2 => true,
            3 => {
                self.ed_cli_sel_all
                    && (self.ed_cli.count() > 0 || !self.ed_cli.input_text().is_empty())
            }
            4 => !self.editor.clip.is_empty(),
            5 | 6 => true,
            _ => false,
        }
    }

    /// TODO 源码预览右键菜单项可用性：复制看选区、全选看预览窗口是否有内容、
    /// 跳转到源代码看当前是否确有选中的 TODO 条目在预览。
    pub(crate) fn editor_todo_ctx_item_enabled(&self, i: usize) -> bool {
        if self.editor_todo_preview_sel_line().is_none() {
            return false;
        }
        match i {
            0 => self.editor_todo_preview_sel_range().is_some(),
            1 => self.editor_todo_preview_has_content(),
            2 => true,
            _ => false,
        }
    }

    /// 编辑器底部状态栏（32px，位于框架上、无顶部分隔线）。
    pub(crate) fn editor_status_rect(&self) -> Rect {
        let c = self.content_rect(App::Editor);
        let h = ED_STATUS_H.min(c.h.0);
        rect(
            c.origin.x.0,
            c.origin.y.0 + c.h.0.saturating_sub(h),
            c.w.0,
            h,
        )
    }

    pub(crate) fn editor_visible(&self) -> u16 {
        let a = self.editor_area_rect();
        ((a.h.0.saturating_sub(ED_PAD_Y * 2)) / ED_ROW_H).max(1)
    }

    /// 正文文本起点 x 坐标（行号栏右侧；隐藏行号后收回到正文左缘 6px）。
    pub(crate) fn editor_text_x(&self) -> u16 {
        let gutter = if self.ed_show_lines { ED_GUTTER_W } else { 0 };
        self.editor_area_rect().origin.x.0 + gutter + 6
    }

    /// 内联查找栏高度：仅查找 40，替换模式 72。
    pub(crate) fn editor_find_height(&self) -> u16 {
        if !self.editor.find.open {
            0
        } else if self.editor.find.replace_mode {
            ED_FIND_REPLACE_H
        } else {
            ED_FIND_H
        }
    }

    /// 内联查找/替换栏（位于标签栏下方，把正文向下推，而不是浮在正文上）。
    pub(crate) fn editor_find_rect(&self) -> Rect {
        let isl = self.editor_island_rect();
        let h = self.editor_find_height();
        rect(isl.origin.x.0, isl.origin.y.0 + ED_TABS_H, isl.w.0, h)
    }

    /// 查询/替换输入框宽度（给右侧按钮留出固定空间）。
    fn editor_find_field_w(&self) -> u16 {
        let r = self.editor_find_rect();
        let avail = r.w.0.saturating_sub(16);
        let fixed = 190u16;
        let want = avail.saturating_sub(fixed).min(300);
        want.max(96.min(avail))
    }

    pub(crate) fn editor_find_query_rect(&self) -> Rect {
        let r = self.editor_find_rect();
        rect(r.origin.x.0 + 8, r.origin.y.0 + 6, self.editor_find_field_w(), 28)
    }

    pub(crate) fn editor_find_replace_rect(&self) -> Rect {
        let r = self.editor_find_rect();
        let q = self.editor_find_query_rect();
        rect(q.origin.x.0, r.origin.y.0 + 38, q.w.0, 28)
    }

    /// `Aa`（区分大小写）开关。
    pub(crate) fn editor_find_case_rect(&self) -> Rect {
        let q = self.editor_find_query_rect();
        rect(q.origin.x.0 + q.w.0 + 6, q.origin.y.0 + 2, 24, 24)
    }

    /// 整词匹配开关。
    pub(crate) fn editor_find_word_rect(&self) -> Rect {
        let c = self.editor_find_case_rect();
        rect(c.origin.x.0 + 26, c.origin.y.0, 24, 24)
    }

    /// 上一个匹配。
    pub(crate) fn editor_find_prev_rect(&self) -> Rect {
        let w = self.editor_find_word_rect();
        rect(w.origin.x.0 + 30, w.origin.y.0, 24, 24)
    }

    /// 下一个匹配。
    pub(crate) fn editor_find_next_rect(&self) -> Rect {
        let p = self.editor_find_prev_rect();
        rect(p.origin.x.0 + 26, p.origin.y.0, 24, 24)
    }

    /// 关闭查找栏。
    pub(crate) fn editor_find_close_rect(&self) -> Rect {
        let r = self.editor_find_rect();
        let q = self.editor_find_query_rect();
        rect(
            r.origin.x.0 + r.w.0.saturating_sub(32),
            q.origin.y.0 + 2,
            24,
            24,
        )
    }

    /// 替换当前匹配按钮。
    pub(crate) fn editor_find_replace_btn_rect(&self) -> Rect {
        let rr = self.editor_find_replace_rect();
        rect(rr.origin.x.0 + rr.w.0 + 6, rr.origin.y.0 + 2, 52, 24)
    }

    /// 全部替换按钮。
    pub(crate) fn editor_find_all_btn_rect(&self) -> Rect {
        let b = self.editor_find_replace_btn_rect();
        rect(b.origin.x.0 + 56, b.origin.y.0, 88, 24)
    }

    /// 屏幕坐标 → 文档字节偏移（正文区内）；不在正文区返回 `None`。
    pub(crate) fn editor_pos_at(&self, x: u16, y: u16) -> Option<usize> {
        let area = self.editor_area_rect();
        if x < area.origin.x.0
            || x >= area.origin.x.0 + area.w.0
            || y < area.origin.y.0
            || y >= area.origin.y.0 + area.h.0
        {
            return None;
        }
        if self.editor.find.open && rect_contains(self.editor_find_rect(), x, y) {
            return None;
        }
        let rel_y = y.saturating_sub(area.origin.y.0);
        let row = rel_y.saturating_sub(ED_PAD_Y) / ED_ROW_H;
        let total = self.editor.line_count();
        let line_idx = (self.editor.scroll as usize + row as usize).min(total.saturating_sub(1));
        let text_x = self.editor_text_x();
        let (ls, le) = self.editor.line_bounds(line_idx);
        let line = &self.editor.text()[ls..le];
        Some(ls + paint::ed_hit_offset(line, x.saturating_sub(text_x)))
    }

    // ---- 图片查看器几何（host-ui `ui/apps/photos-app.slint` 逐项对齐） ----

    /// 工具栏：内容区顶部 34px。
    pub(crate) fn photos_toolbar_rect(&self) -> Rect {
        let c = self.content_rect(App::Photos);
        rect(c.origin.x.0, c.origin.y.0, c.w.0, PHOTOS_TOOLBAR_H.min(c.h.0))
    }

    /// 工具栏以下的主体区域（缩略图条 / 预览区 / 信息栏）。
    pub(crate) fn photos_body_rect(&self) -> Rect {
        let c = self.content_rect(App::Photos);
        let top = c.origin.y.0.saturating_add(PHOTOS_TOOLBAR_H.min(c.h.0));
        rect(
            c.origin.x.0,
            top,
            c.w.0,
            (c.origin.y.0 + c.h.0).saturating_sub(top),
        )
    }

    /// 工具栏按钮 `i`：0 ▤ / 1 ‹ / 2 › / 3 − / 4 + / 5 ↻ / 6 1:1 / 7 ⓘ。
    pub(crate) fn photos_toolbar_btn_rect(&self, i: usize) -> Rect {
        let tb = self.photos_toolbar_rect();
        let y = tb.origin.y.0 + PHOTOS_TOOLBAR_H.saturating_sub(PHOTOS_TOOL_H) / 2;
        let x = if i < PHOTOS_TOOL_X.len() {
            tb.origin.x.0.saturating_add(PHOTOS_TOOL_X[i])
        } else {
            (tb.origin.x.0 + tb.w.0).saturating_sub(PHOTOS_TOOL_PAD + PHOTOS_TOOL_W)
        };
        rect(x, y, PHOTOS_TOOL_W.min(tb.w.0), PHOTOS_TOOL_H)
    }

    /// 缩放百分比标签（x=150、宽 44px）。
    pub(crate) fn photos_zoom_label_rect(&self) -> Rect {
        let tb = self.photos_toolbar_rect();
        rect(
            tb.origin.x.0.saturating_add(PHOTOS_ZOOM_X),
            tb.origin.y.0,
            PHOTOS_ZOOM_W,
            tb.h.0,
        )
    }

    /// 张数文本 `"{index+1} / 8"`，写入 `out` 返回字节数。
    pub(crate) fn photos_counter_bytes(&self, out: &mut [u8; 16]) -> usize {
        let mut n = 0usize;
        photos_push_u32(out, &mut n, self.photos.index as u32 + 1);
        for &b in b" / " {
            if n < out.len() {
                out[n] = b;
                n += 1;
            }
        }
        photos_push_u32(out, &mut n, PHOTO_COUNT as u32);
        n
    }

    /// 缩放文本 `"{pct}%"`，写入 `out` 返回字节数。
    pub(crate) fn photos_zoom_bytes(&self, out: &mut [u8; 8]) -> usize {
        let mut n = 0usize;
        photos_push_u32(out, &mut n, self.photos.zoom_percent());
        if n < out.len() {
            out[n] = b'%';
            n += 1;
        }
        n
    }

    /// 张数标签：右缘 = 信息按钮 - 2(gap) - 8(占位) - 2(gap)。
    pub(crate) fn photos_index_label_rect(&self) -> Rect {
        let tb = self.photos_toolbar_rect();
        let info = self.photos_toolbar_btn_rect(7);
        let mut buf = [0u8; 16];
        let n = self.photos_counter_bytes(&mut buf);
        let w = text_w(core::str::from_utf8(&buf[..n]).unwrap_or(""), 1);
        let right = info
            .origin.x.0
            .saturating_sub(PHOTOS_TOOL_GAP + 8 + PHOTOS_TOOL_GAP);
        rect(right.saturating_sub(w), tb.origin.y.0, w, tb.h.0)
    }

    /// 左侧缩略图条（显示时 122px 宽，隐藏时宽 0）。
    pub(crate) fn photos_strip_rect(&self) -> Rect {
        let b = self.photos_body_rect();
        if self.photos.show_strip {
            rect(b.origin.x.0, b.origin.y.0, PHOTOS_STRIP_W.min(b.w.0), b.h.0)
        } else {
            rect(b.origin.x.0, b.origin.y.0, 0, b.h.0)
        }
    }

    /// 缩略图条可绘制/命中区域（去掉右侧 1px 分隔线）。
    pub(crate) fn photos_strip_view_rect(&self) -> Rect {
        let s = self.photos_strip_rect();
        rect(s.origin.x.0, s.origin.y.0, s.w.0.saturating_sub(1), s.h.0)
    }

    /// 当前缩略图条滚动量（像素，夹紧到当前视口允许的最大值；滚轮缓动中取插值）。
    pub(crate) fn photos_scroll(&self) -> u16 {
        let s = self.photos_strip_rect();
        let max = self.photos.max_scroll(s.h.0);
        let target = self.photos.strip_scroll.min(max);
        if let (Some(a), Some(now)) = (self.photo_scroll_anim, self.now_ms) {
            if now >= a.start_ms && now - a.start_ms < PHOTOS_ANIM_MS {
                let t = ((now - a.start_ms) * 1000 / PHOTOS_ANIM_MS) as u16;
                let e = photo_scroll_ease(t) as i64;
                let v = a.from as i64 + (a.to as i64 - a.from as i64) * e / 1000;
                return v.clamp(0, max as i64) as u16;
            }
        }
        target
    }

    /// 缩略图 `i` 的未裁剪顶边（屏幕坐标，y 可因滚动为负数；绘制用 i32）。
    pub(crate) fn photos_thumb_top(&self, i: usize) -> i32 {
        let s = self.photos_strip_rect();
        s.origin.y.0 as i32
            + PHOTOS_STRIP_PAD as i32
            + (i as i32).saturating_mul((PHOTOS_THUMB_H + PHOTOS_THUMB_GAP) as i32)
            - self.photos_scroll() as i32
    }

    /// 缩略图 `i` 与缩略图视口的可见交集（屏幕坐标；完全滚出视口时为空矩形）。
    ///
    /// Flickable 的 `clip: true` 语义：滚到视口外的部分既不可见也不可点。
    pub(crate) fn photos_thumb_rect(&self, i: usize) -> Rect {
        let s = self.photos_strip_rect();
        let view = self.photos_strip_view_rect();
        let w = s.w.0.saturating_sub(PHOTOS_STRIP_PAD * 2);
        if w == 0 || view.w.0 == 0 || view.h.0 == 0 || i >= PHOTO_COUNT {
            return rect(s.origin.x.0, s.origin.y.0, 0, 0);
        }
        let x = s.origin.x.0.saturating_add(PHOTOS_STRIP_PAD);
        let y0 = self.photos_thumb_top(i);
        let y1 = y0.saturating_add(PHOTOS_THUMB_H as i32);
        let vy0 = view.origin.y.0 as i32;
        let vy1 = vy0 + view.h.0 as i32;
        let cy0 = y0.max(vy0);
        let cy1 = y1.min(vy1);
        if cy1 <= cy0 {
            return rect(x, 0, 0, 0);
        }
        rect(x, cy0 as u16, w, (cy1 - cy0) as u16)
    }

    /// 右侧信息栏（展开时 168px 宽，收起时宽 0）。
    pub(crate) fn photos_info_rect(&self) -> Rect {
        let b = self.photos_body_rect();
        if self.photos.show_info {
            let w = PHOTOS_INFO_W.min(b.w.0);
            rect(b.origin.x.0 + b.w.0 - w, b.origin.y.0, w, b.h.0)
        } else {
            rect(b.origin.x.0 + b.w.0, b.origin.y.0, 0, b.h.0)
        }
    }

    /// 预览区：主体去掉左侧缩略图条与右侧信息栏后的剩余宽度。
    pub(crate) fn photos_preview_rect(&self) -> Rect {
        let b = self.photos_body_rect();
        let left = if self.photos.show_strip {
            PHOTOS_STRIP_W.min(b.w.0)
        } else {
            0
        };
        let avail = b.w.0.saturating_sub(left);
        let right = if self.photos.show_info {
            PHOTOS_INFO_W.min(avail)
        } else {
            0
        };
        rect(b.origin.x.0 + left, b.origin.y.0, avail - right, b.h.0)
    }

    /// 预览区左侧切图命中区（48px 宽、整高）。
    pub(crate) fn photos_prev_hit_rect(&self) -> Rect {
        let p = self.photos_preview_rect();
        rect(p.origin.x.0, p.origin.y.0, PHOTOS_HIT_W.min(p.w.0), p.h.0)
    }

    /// 预览区右侧切图命中区（48px 宽、整高）。
    pub(crate) fn photos_next_hit_rect(&self) -> Rect {
        let p = self.photos_preview_rect();
        let w = PHOTOS_HIT_W.min(p.w.0);
        rect(p.origin.x.0 + p.w.0 - w, p.origin.y.0, w, p.h.0)
    }

    /// 当前状态下图片的目标显示尺寸（host-ui `width/height` 动画的终点）。
    ///
    /// 非侧向：`w = min(area.w*0.78, area.h*1.248) * zoom`，`h = w / 1.6`；
    /// 侧向（90°/270°）：`w = min(area.h*0.78, area.w*0.4875) * zoom`，`h = w / 0.625`。
    pub(crate) fn photos_target_size(&self) -> (u16, u16) {
        let p = self.photos_preview_rect();
        let sideways = self.photos.sideways();
        let base_q: u64 = if sideways {
            (p.h.0 as u64 * 780).min(p.w.0 as u64 * 4875 / 10)
        } else {
            (p.w.0 as u64 * 780).min(p.h.0 as u64 * 1248)
        };
        let w_q = base_q * self.photos.zoom_q as u64;
        let w_px = (w_q + 512_000) / 1_024_000;
        let h_px = if sideways {
            (w_q * 8 + 2_560_000) / 5_120_000
        } else {
            (w_q * 5 + 4_096_000) / 8_192_000
        };
        (
            w_px.clamp(1, u16::MAX as u64) as u16,
            h_px.clamp(1, u16::MAX as u64) as u16,
        )
    }

    /// 当前实际显示的图片尺寸（缓动进行中时取插值）。
    pub(crate) fn photos_pic_size(&self) -> (u16, u16) {
        let (tw, th) = self.photos_target_size();
        if let Some(pa) = self.photo_anim {
            if let Some(now) = self.now_ms {
                let t = pa.anim.progress(now).min(1000) as i64;
                if t < 1000 {
                    let w = pa.from_w as i64 + (tw as i64 - pa.from_w as i64) * t / 1000;
                    let h = pa.from_h as i64 + (th as i64 - pa.from_h as i64) * t / 1000;
                    return (w.max(1) as u16, h.max(1) as u16);
                }
            }
        }
        (tw, th)
    }

    /// 图片查看器动作：捕获缓动起点 → 应用状态 → 启动 180ms ease-out 尺寸缓动。
    pub(crate) fn photos_action(&mut self, act: PhotoAction) -> Update {
        let before = self.photos_pic_size();
        let prev = self.photos;
        match act {
            PhotoAction::ToggleStrip => self.photos.toggle_strip(),
            PhotoAction::Prev => self.photos.prev(),
            PhotoAction::Next => self.photos.next(),
            PhotoAction::ZoomIn => self.photos.zoom_in(),
            PhotoAction::ZoomOut => self.photos.zoom_out(),
            PhotoAction::Rotate => self.photos.rotate(),
            PhotoAction::Reset => self.photos.reset_view(),
            PhotoAction::ToggleInfo => self.photos.toggle_info(),
            PhotoAction::Select(i) => self.photos.select(i),
        }
        if self.photos == prev {
            return Update::none();
        }
        let target = self.photos_target_size();
        self.photo_anim = if before != target {
            self.now_ms
                .map(|t| PhotoAnim { anim: Anim::new(t, PHOTOS_ANIM_MS, Easing::EaseOut), from_w: before.0, from_h: before.1 })
        } else {
            None
        };
        // host-ui 用 `if root.show-strip` 重建 Flickable：隐藏时丢弃滚动动画，
        // 重新显示时滚动归零。其它动作（切图/缩放/旋转）保留滚动位置。
        if matches!(act, PhotoAction::ToggleStrip) {
            self.photo_scroll_anim = None;
        }
        Update::one(self.content_rect(App::Photos))
    }

    /// 图片查看器内部点击：工具栏按钮 → 缩略图 → 左右切图命中区。
    fn photos_app_click(&mut self, x: u16, y: u16) -> Update {
        let mut i = 0usize;
        while i < 8 {
            if rect_contains(self.photos_toolbar_btn_rect(i), x, y) {
                let act = match i {
                    0 => PhotoAction::ToggleStrip,
                    1 => PhotoAction::Prev,
                    2 => PhotoAction::Next,
                    3 => PhotoAction::ZoomOut,
                    4 => PhotoAction::ZoomIn,
                    5 => PhotoAction::Rotate,
                    6 => PhotoAction::Reset,
                    _ => PhotoAction::ToggleInfo,
                };
                return self.photos_action(act);
            }
            i += 1;
        }
        if self.photos.show_strip && rect_contains(self.photos_strip_view_rect(), x, y) {
            let mut t = 0usize;
            while t < PHOTO_COUNT {
                let r = self.photos_thumb_rect(t);
                if rect_contains(r, x, y) {
                    return self.photos_action(PhotoAction::Select(t));
                }
                t += 1;
            }
            return Update::none();
        }
        if rect_contains(self.photos_prev_hit_rect(), x, y) {
            return self.photos_action(PhotoAction::Prev);
        }
        if rect_contains(self.photos_next_hit_rect(), x, y) {
            return self.photos_action(PhotoAction::Next);
        }
        Update::none()
    }

    /// 切换光标平面，返回需要擦除或补画软件指针的区域。默认由桌面绘制。
    pub fn set_hardware_cursor(&mut self, enabled: bool) -> Update {
        if self.hardware_cursor == enabled {
            return Update::none();
        }
        self.hardware_cursor = enabled;
        Update::one(self.cursor_rect(self.ptr.0, self.ptr.1))
    }

    /// 屏幕热点位置和当前形状。控件绘制时会登记命中，故应在重绘脏区后读取。
    pub fn cursor_state(&self) -> (u16, u16, CursorKind) {
        (self.ptr.0, self.ptr.1, self.cursor_shape())
    }

    /// 生成透明底、热点 (16, 16) 的 64×64 非预乘 ARGB 图像。仅形状变化时需要。
    pub fn render_cursor(&self, pixels: &mut [u32; 4096]) {
        paint::render_cursor(self.cursor_shape(), pixels);
    }

    /// 指针覆盖的屏幕矩形：普通箭头热点在左上尖端（x..x+12、y..y+19）；
    /// 手形向下延伸到 y+22、向左伸出拇指，拉伸箭头围绕热点居中，
    /// 统一按最宽外形 x-12..x+16、y-12..y+25 预留。
    pub(crate) fn cursor_rect(&self, x: u16, y: u16) -> Rect {
        let x0 = x.saturating_sub(12).min(self.screen_w);
        let x1 = (x as u32 + 16).min(self.screen_w as u32) as u16;
        let y0 = y.saturating_sub(12).min(self.screen_h);
        let y1 = (y as u32 + 25).min(self.screen_h as u32) as u16;
        rect(x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0))
    }

    /// 控件绘制时登记“指针正落在可点击区域上”。仅当指针命中该矩形才置位。
    pub(crate) fn note_clickable(&self, r: Rect) {
        let (x, y) = self.ptr;
        if rect_contains(r, x, y) {
            self.hover_clickable.set(true);
        }
    }

    /// 窗口内控件登记：仅当该窗口是当前最顶层窗口、且没有弹层遮挡时生效，
    /// 避免被遮挡的按钮误判。
    pub(crate) fn note_window_clickable(&self, app: App, r: Rect) {
        if self.launcher_open || self.ctx.open || self.control_open {
            return;
        }
        let (x, y) = self.ptr;
        if self.top_app_at(x, y) == Some(app) {
            self.note_clickable(r);
        }
    }

    /// 音乐桌面覆盖层控件登记：覆盖层绘制在窗口之上、任务栏/Dock 之下，
    /// 指针命中任务栏或可见 Dock 时不登记手形。
    #[cfg(feature = "music")]
    pub(crate) fn note_overlay_clickable(&self, r: Rect) {
        if self.launcher_open || self.ctx.open || self.control_open {
            return;
        }
        let (x, y) = self.ptr;
        if rect_contains(self.taskbar_rect(), x, y) {
            return;
        }
        if self.dock_enabled() && self.dock_visible_at(x, y) && rect_contains(self.dock_rect(), x, y) {
            return;
        }
        self.note_clickable(r);
    }

    /// 设置页滚动内容区控件登记：控件矩形在 `ScrollTarget` 虚拟坐标里（y 未减滚动量），
    /// 这里换算回屏幕坐标并确认指针位于主内容区（不含左侧栏）。
    pub(crate) fn note_settings_clickable(&self, r: Rect) {
        if self.launcher_open || self.ctx.open || self.control_open {
            return;
        }
        let (x, y) = self.ptr;
        if self.top_app_at(x, y) != Some(App::Settings) {
            return;
        }
        if !rect_contains(self.settings_main_rect(), x, y) {
            return;
        }
        let sy = r.origin.y.0.saturating_sub(self.settings_scroll);
        self.note_clickable(rect(r.origin.x.0, sy, r.w.0, r.h.0));
    }

    /// 当前帧的鼠标指针形状：拖边调整大小优先于手形，手形来自本帧绘制登记的命中。
    pub(crate) fn cursor_shape(&self) -> CursorShape {
        let (x, y) = self.ptr;
        #[cfg(feature = "music")]
        if self.music_overlay_at(x, y) {
            let clickable = if self.music_desktop_lyrics_visible()
                && aui_music::desktop_lyrics_hit_close(self.music_desktop_lyrics_rect(), x, y)
            {
                true
            } else if self.music_mini_visible() {
                aui_music::mini_hit_at(self.music_mini_rect(), x, y).is_some()
            } else {
                false
            };
            return if clickable {
                CursorShape::Hand
            } else {
                CursorShape::Arrow
            };
        }
        if self.ed_split != ED_SPLIT_NONE {
            return if self.ed_split == ED_SPLIT_TERM {
                CursorShape::ResizeV
            } else {
                CursorShape::ResizeH
            };
        }
        if self.resize >= 0 && self.resize_edges != 0 {
            return cursor_shape_for_edges(self.resize_edges);
        }
        if let Some(app) = self.top_app_at(x, y) {
            let edges = self.win_resize_edges(app, x, y);
            if edges != 0 {
                return cursor_shape_for_edges(edges);
            }
            if app == App::Editor {
                let sp = self.editor_splitter_at(x, y);
                if sp != ED_SPLIT_NONE {
                    return if sp == ED_SPLIT_TERM {
                        CursorShape::ResizeV
                    } else {
                        CursorShape::ResizeH
                    };
                }
            }
        }
        if self.hover_clickable.get() {
            CursorShape::Hand
        } else {
            CursorShape::Arrow
        }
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
            // ADR-845：二级 flyout 优先命中，其次才是主菜单。
            if self.ctx.sub != 0 {
                if let Some(j) = self.ctx_sub_item_at(x, y) {
                    return Some(self.ctx_sub_item_rect(j));
                }
            }
            let cr = self.ctx_rect();
            if !rect_contains(cr, x, y) {
                return None;
            }
            let i = self.ctx_item_at(x, y)?;
            return Some(self.ctx_item_rect(i));
        }
        // ADR-848：历史页时间窗口下拉为浮层，优先于下方卡片命中。
        if self.monitor.tab == MON_TAB_HIST && !self.monitor.hist30_on() {
            if self.monitor.hist_window_open() {
                if let Some(i) = self.monitor_hist_window_item_at(x, y) {
                    return Some(self.monitor_hist_window_item_rect(i));
                }
                if rect_contains(self.monitor_hist_window_menu_rect(), x, y) {
                    return None;
                }
            }
            let wb = self.monitor_hist_window_btn_rect();
            if rect_contains(wb, x, y) {
                return Some(wb);
            }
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
        if self.ed_menu_open >= 0 {
            return self.editor_menu_hover_rect(x, y);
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
        if self.taskbar_style() == 1 {
            let mut i = 0usize;
            while i < WIN_TASK_SLOTS {
                let r = self.win_task_rect(i);
                if rect_contains(r, x, y) {
                    return Some(r);
                }
                i += 1;
            }
        }
        if self.dock_enabled() && self.dock_visible_at(x, y) && rect_contains(self.dock_rect(), x, y) {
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
        #[cfg(feature = "music")]
        if self.music_overlay_at(x, y) {
            return self.music_overlay_hover_rect(x, y);
        }
        if let Some(app) = self.top_app_at(x, y) {
            let wr = self.win_rect(app);
            if app == App::Editor {
                // 编辑器无独立标题行：三点/顶部控件都在菜单栏顶行内，三点与控件先命中，
                // 其余菜单项交给下方内容区分支。
                for r in [
                    self.close_rect(app),
                    self.min_btn_rect(app),
                    self.max_btn_rect(app),
                ] {
                    if rect_contains(r, x, y) {
                        return Some(r);
                    }
                }
                if self.editor_top_controls_visible() {
                    for r in [
                        self.editor_project_pill_rect(),
                        self.editor_run_pill_rect(),
                        self.editor_top_search_rect(),
                        self.editor_top_settings_rect(),
                    ] {
                        if r.w.0 > 0 && rect_contains(r, x, y) {
                            return Some(r);
                        }
                    }
                }
            } else if y < wr.origin.y.0.saturating_add(WINDOW_TITLEBAR_H) {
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
                // 终端没有独立标题行：tab 栏就在顶部，继续走下面的内容区命中（ADR-827）。
                if app != App::Terminal {
                    return None;
                }
            }
            if !rect_contains(self.content_rect(app), x, y) {
                return None;
            }
            match app {
                #[cfg(feature = "store")]
                App::Store => {
                    let c = self.content_rect(App::Store);
                    let r = self.store.hover_rect(c, x, y)?;
                    // 侧栏悬停会在按钮右侧弹出气泡（高 28、垂直居中）；气泡不在点击命中表里，
                    // 但悬停脏区必须一并覆盖，否则局部重绘会残留/漏画气泡。
                    if x < c.origin.x.0.saturating_add(64) {
                        let bubble = rect(
                            c.origin.x.0.saturating_add(72),
                            r.origin.y.0.saturating_add(8),
                            c.w.0.saturating_sub(72),
                            28,
                        );
                        return Some(rect_union(r, bubble));
                    }
                    return Some(r);
                }
                #[cfg(not(feature = "store"))]
                App::Store => {
                    let _ = (x, y);
                    return None;
                }
                #[cfg(feature = "calendar")]
                App::Calendar => {
                    let c = self.content_rect(App::Calendar);
                    let r = self.calendar.hover_rect(c, x, y)?;
                    return Some(r);
                }
                #[cfg(not(feature = "calendar"))]
                App::Calendar => {
                    let _ = (x, y);
                    return None;
                }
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
                    // 把整条热区交给 merge_cursor_move，硬件光标移入移出也会刷新远端滑块。
                    if let Some(rail) = self.files_scroll_at(x, y) {
                        return Some(rail);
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
                    // ADR-835：九页签都参与悬停（页签 + 各页控件/列表行）。
                    let mut i = 0usize;
                    while i < MON_TAB_COUNT {
                        let r = self.monitor_tab_rect(i);
                        if rect_contains(r, x, y) {
                            return Some(r);
                        }
                        i += 1;
                    }
                    match self.monitor.tab {
                        MON_TAB_PROCS => {
                            let nh = if self.monitor_wide() { 11 } else { 6 };
                            let mut k = 0usize;
                            while k < nh {
                                let r = self.monitor_head_rect(k);
                                if rect_contains(r, x, y) {
                                    return Some(r);
                                }
                                k += 1;
                            }
                            if self.monitor_wide() {
                                let mut k = 0usize;
                                while k < 5 {
                                    let r = self.monitor_proc_gauge_rect(k);
                                    if rect_contains(r, x, y) {
                                        return Some(r);
                                    }
                                    k += 1;
                                }
                            }
                            let mut k = 0usize;
                            while k < 3 {
                                let r = self.monitor_proc_btn_rect(k);
                                if rect_contains(r, x, y) {
                                    return Some(r);
                                }
                                k += 1;
                            }
                        }
                        MON_TAB_PERF => {
                            if self.monitor_wide() {
                                let vr = self.monitor_perf_view_rect();
                                if rect_contains(vr, x, y) {
                                    return Some(vr);
                                }
                                let n = self.monitor.perf_device_count();
                                let mut k = 0usize;
                                while k < n {
                                    let r = self.monitor_perf_dev_rect(k);
                                    if rect_contains(r, x, y) {
                                        return Some(r);
                                    }
                                    k += 1;
                                }
                            }
                        }
                        MON_TAB_SERVICES => {
                            let nh = if self.monitor_wide() { 6 } else { 4 };
                            let mut k = 0usize;
                            while k < nh {
                                let r = self.monitor_svc_head_rect(k);
                                if rect_contains(r, x, y) {
                                    return Some(r);
                                }
                                k += 1;
                            }
                        }
                        MON_TAB_STARTUP => {
                            let nh = if self.monitor_wide() { 6 } else { 3 };
                            let mut k = 0usize;
                            while k < nh {
                                let r = self.monitor_startup_head_rect(k);
                                if rect_contains(r, x, y) {
                                    return Some(r);
                                }
                                k += 1;
                            }
                        }
                        MON_TAB_CONNS => {
                            let mut k = 0usize;
                            while k < 8 {
                                let r = self.monitor_conn_head_rect(k);
                                if rect_contains(r, x, y) {
                                    return Some(r);
                                }
                                k += 1;
                            }
                        }
                        MON_TAB_HIST => {
                            if !self.monitor.hist30_on() {
                                let cr = self.monitor_hist_chips_rect();
                                if rect_contains(cr, x, y) {
                                    return Some(cr);
                                }
                                let lr = self.monitor_hist_latest_rect();
                                if rect_contains(lr, x, y) {
                                    return Some(lr);
                                }
                            }
                            let mut k = 0usize;
                            while k < 2 {
                                let r = self.monitor_hist_range_rect(k);
                                if rect_contains(r, x, y) {
                                    return Some(r);
                                }
                                k += 1;
                            }
                        }
                        MON_TAB_COMPONENTS => {
                            if let Some(ir) = self.monitor_cfg_dd_hover_rect_at(x, y) {
                                return Some(ir);
                            }
                            let mut k = 0usize;
                            while k < COMP_CAT_COUNT {
                                let r = self.monitor_cfg_nav_item_rect(k);
                                if rect_contains(r, x, y) {
                                    return Some(r);
                                }
                                k += 1;
                            }
                            let cat = self.monitor.comp_cat() as usize;
                            let rows = COMP_CATS[cat].rows;
                            if cat == 1 && rows.len() > 1 && rows[1].kind == CFG_CHECKS {
                                let mut k = 0usize;
                                while k < 6 {
                                    let r = self.monitor_comp_check_rect(k);
                                    if rect_contains(r, x, y) {
                                        return Some(r);
                                    }
                                    k += 1;
                                }
                            }
                            let mut row = 0usize;
                            while row < rows.len() {
                                let r = self.monitor_cfg_row_rect(false, cat, row);
                                if rect_contains(r, x, y) {
                                    return Some(r);
                                }
                                row += 1;
                            }
                        }
                        MON_TAB_SETTINGS => {
                            if let Some(ir) = self.monitor_cfg_dd_hover_rect_at(x, y) {
                                return Some(ir);
                            }
                            let mut k = 0usize;
                            while k < SET_CAT_COUNT {
                                let r = self.monitor_cfg_nav_item_rect(k);
                                if rect_contains(r, x, y) {
                                    return Some(r);
                                }
                                k += 1;
                            }
                            let cat = self.monitor.set_cat() as usize;
                            let rows = SET_CATS[cat].rows;
                            let mut row = 0usize;
                            while row < rows.len() {
                                let r = self.monitor_cfg_row_rect(true, cat, row);
                                if rect_contains(r, x, y) {
                                    return Some(r);
                                }
                                row += 1;
                            }
                        }
                        _ => {}
                    }
                    if matches!(
                        self.monitor.tab,
                        MON_TAB_PROCS
                            | MON_TAB_SERVICES
                            | MON_TAB_STARTUP
                            | MON_TAB_CONNS
                            | MON_TAB_HIST
                    ) {
                        let max_rows = self.monitor_visible_rows();
                        let scroll = self.monitor.scroll as usize;
                        let n = self.monitor_list_len();
                        let mut row = 0usize;
                        while row < max_rows && scroll + row < n {
                            let r = self.monitor_row_rect(row);
                            if rect_contains(r, x, y) {
                                return Some(r);
                            }
                            row += 1;
                        }
                    }
                    if self.monitor.tab == MON_TAB_PROCS {
                        let eb = self.monitor_end_btn_rect();
                        if rect_contains(eb, x, y) {
                            return Some(eb);
                        }
                    } else if self.monitor.tab == MON_TAB_SERVICES
                        || self.monitor.tab == MON_TAB_STARTUP
                        || self.monitor.tab == MON_TAB_CONNS
                    {
                        let eb = self.monitor_foot_btn_rect();
                        if rect_contains(eb, x, y) {
                            return Some(eb);
                        }
                    }
                    return None;
                }
                App::Settings => {
                    if crate::settings_search::overlay_visible(self) {
                        if let Some(pos) = crate::settings_search::result_index_at(self, x, y) {
                            let (_, shown) = crate::settings_search::current_result_counts(self);
                            return Some(crate::settings_search::result_rect(self, shown, pos));
                        }
                    }
                    let ia = self.settings_ui.inputs.active;
                    if matches!(
                        ia,
                        crate::settings_input::INPUT_SIDEBAR
                            | crate::settings_input::INPUT_APPLIST
                            | crate::settings_input::INPUT_ENV_QUERY
                            | crate::settings_input::INPUT_FW_QUERY
                    ) {
                        if let Some(r) =
                            crate::settings_layout::settings_input_screen_rect(self, ia)
                        {
                            let cr = crate::settings_layout::search_clear_rect(r);
                            if !self.settings_ui.inputs.str_of(ia).is_empty()
                                && rect_contains(cr, x, y)
                            {
                                return Some(cr);
                            }
                        }
                    }
                    if self.settings_ui.dd.open {
                        let dd = &self.settings_ui.dd;
                        let m = crate::settings_dropdown::menu_rect(self, dd.anchor, dd.options);
                        if let Some(i) = crate::settings_dropdown::item_at(m, x, y) {
                            return Some(crate::settings_dropdown::item_rect(m, i));
                        }
                        return None;
                    }
                    let mut i = 0usize;
                    while i < SETTINGS_NAV.len() {
                        let r = self.settings_tab_rect(i);
                        if rect_contains(r, x, y) {
                            return Some(r);
                        }
                        i += 1;
                    }
                    let hot = self.settings_scroll_hot_rect();
                    if rect_contains(hot, x, y) {
                        return Some(hot);
                    }
                    return None;
                }
                #[cfg(feature = "qalc")]
                App::Calculator => {
                    let c = self.content_rect(App::Calculator);
                    return self.calc.hover_rect(c, x, y);
                }
                #[cfg(not(feature = "qalc"))]
                App::Calculator => {
                    let _ = (x, y);
                    return None;
                }
                #[cfg(feature = "music")]
                App::Music => {
                    let c = self.content_rect(App::Music);
                    return self.music.hover_rect(c, x, y);
                }
                #[cfg(not(feature = "music"))]
                App::Music => {
                    let _ = (x, y);
                    return None;
                }
                #[cfg(feature = "security")]
                App::Security => {
                    let c = self.content_rect(App::Security);
                    return self.security.hover_rect(c, x, y);
                }
                #[cfg(not(feature = "security"))]
                App::Security => {
                    let _ = (x, y);
                    return None;
                }
                App::Photos => {
                    let mut i = 0usize;
                    while i < 8 {
                        let r = self.photos_toolbar_btn_rect(i);
                        if rect_contains(r, x, y) {
                            return Some(r);
                        }
                        i += 1;
                    }
                    if self.photos.show_strip && rect_contains(self.photos_strip_view_rect(), x, y) {
                        let mut t = 0usize;
                        while t < PHOTO_COUNT {
                            let r = self.photos_thumb_rect(t);
                            if rect_contains(r, x, y) {
                                return Some(r);
                            }
                            t += 1;
                        }
                    }
                    let prev = self.photos_prev_hit_rect();
                    if rect_contains(prev, x, y) {
                        return Some(prev);
                    }
                    let next = self.photos_next_hit_rect();
                    if rect_contains(next, x, y) {
                        return Some(next);
                    }
                    return None;
                }
                App::Terminal => {
                    // 终端设置弹窗打开时，悬停命中只落在弹窗控件上（弹窗为内容区模态）。
                    if self.term_settings_open {
                        let cr = self.term_settings_close_rect();
                        if cr.w.0 > 0 && rect_contains(cr, x, y) {
                            return Some(cr);
                        }
                        let mut i = 0usize;
                        while i < TERM_THEME_LABELS.len() {
                            let r = self.term_settings_opt_rect(i);
                            if r.w.0 > 0 && rect_contains(r, x, y) {
                                return Some(r);
                            }
                            i += 1;
                        }
                        return None;
                    }
                    let n = self.term.tab_count();
                    let mut i = 0usize;
                    while i < n {
                        let cr = self.term_tab_close_rect(i);
                        if rect_contains(cr, x, y) {
                            return Some(cr);
                        }
                        let r = self.term_tab_rect(i);
                        if rect_contains(r, x, y) {
                            return Some(r);
                        }
                        i += 1;
                    }
                    let pr = self.term_new_tab_rect();
                    if n < TERM_TABS && rect_contains(pr, x, y) {
                        return Some(pr);
                    }
                    return None;
                }
                App::Editor => {
                    if self.ed_search_open {
                        let p = self.editor_search_popup_rect();
                        if p.w.0 > 0 && rect_contains(p, x, y) {
                            let mut k = 0usize;
                            while k < ED_SEARCH_TABS.len() {
                                let r = self.editor_search_tab_rect(k);
                                if r.w.0 > 0 && rect_contains(r, x, y) {
                                    return Some(r);
                                }
                                k += 1;
                            }
                            let cr = self.editor_search_clear_rect();
                            if cr.w.0 > 0 && rect_contains(cr, x, y) {
                                return Some(cr);
                            }
                            if let Some(idx) = self.editor_search_hit_at(x, y) {
                                let r = self.editor_search_row_rect(idx);
                                if r.w.0 > 0 {
                                    return Some(r);
                                }
                            }
                            return None;
                        }
                    }
                    if self.editor_ide_todo_visible()
                        && rect_contains(self.editor_todo_panel_rect(), x, y)
                    {
                        if rect_contains(self.editor_todo_close_rect(), x, y) {
                            return Some(self.editor_todo_close_rect());
                        }
                        let mut k = 0usize;
                        while k < ED_TODO_TABS.len() {
                            let r = self.editor_todo_tab_rect(k);
                            if rect_contains(r, x, y) {
                                return Some(r);
                            }
                            k += 1;
                        }
                        let mut b = 0usize;
                        while b < ED_TODO_TOOLS {
                            let r = self.editor_todo_tool_rect(b);
                            if rect_contains(r, x, y) {
                                return Some(r);
                            }
                            b += 1;
                        }
                        let g = self.editor_todo_group_rect();
                        if g.w.0 > 0 && rect_contains(g, x, y) {
                            return Some(g);
                        }
                        if let Some(idx) = self.editor_todo_item_at(x, y) {
                            return Some(self.editor_todo_item_rect(idx));
                        }
                        return None;
                    }
                    let restore = self.editor_right_restore_rect();
                    if restore.w.0 > 0 && rect_contains(restore, x, y) {
                        return Some(restore);
                    }
                    if self.editor_ide_side_visible()
                        && rect_contains(self.editor_project_close_rect(), x, y)
                    {
                        return Some(self.editor_project_close_rect());
                    }
                    if self.editor_ide_right_visible()
                        && rect_contains(self.editor_right_close_rect(), x, y)
                    {
                        return Some(self.editor_right_close_rect());
                    }
                    let tab_close = self.editor_tab_close_rect();
                    if tab_close.w.0 > 0 && rect_contains(tab_close, x, y) {
                        return Some(tab_close);
                    }
                    if rect_contains(self.editor_menubar_rect(), x, y) {
                        return self
                            .editor_menu_button_at(x, y)
                            .map(|i| self.editor_menu_button_rect(i));
                    }
                    if self.editor.find.open && rect_contains(self.editor_find_rect(), x, y) {
                        if rect_contains(self.editor_find_close_rect(), x, y) {
                            return Some(self.editor_find_close_rect());
                        }
                        if rect_contains(self.editor_find_query_rect(), x, y) {
                            return Some(self.editor_find_query_rect());
                        }
                        if self.editor.find.replace_mode
                            && rect_contains(self.editor_find_replace_rect(), x, y)
                        {
                            return Some(self.editor_find_replace_rect());
                        }
                        return Some(self.editor_find_rect());
                    }
                    if self.editor_ide_rail_visible() {
                        let rail = self.editor_rail_rect();
                        let mut ri = 0usize;
                        while ri < ED_RAIL_COUNT {
                            let r = self.editor_rail_button_rect(ri);
                            if r.origin.y.0 >= rail.origin.y.0
                                && r.origin.y.0 + r.h.0 <= rail.origin.y.0 + rail.h.0
                                && rect_contains(r, x, y)
                            {
                                return Some(r);
                            }
                            ri += 1;
                        }
                    }
                    if self.editor_ide_side_visible() {
                        let root = self.editor_project_root_rect();
                        if root.w.0 > 0 && rect_contains(root, x, y) {
                            return Some(root);
                        }
                        if let Some(row) = self.editor_project_row_at(x, y) {
                            return Some(self.editor_project_row_rect(row));
                        }
                    }
                    if self.editor_structure_rect().w.0 > 0 {
                        let p = self.editor_structure_rect();
                        if rect_contains(p, x, y) {
                            if let Some(slot) = self.editor_structure_row_at(x, y) {
                                return Some(self.editor_structure_row_rect(slot));
                            }
                        }
                    }
                    if self.editor_ide_terminal_visible() {
                        let mut ti = 0usize;
                        while ti < self.ed_cli.tab_count() {
                            let tab = self.editor_terminal_tab_rect(ti);
                            if tab.w.0 == 0 {
                                break;
                            }
                            let xr = self.editor_terminal_tab_close_rect(ti);
                            if xr.w.0 > 0 && rect_contains(xr, x, y) {
                                return Some(xr);
                            }
                            if rect_contains(tab, x, y) {
                                return Some(tab);
                            }
                            ti += 1;
                        }
                        let plus = self.editor_terminal_plus_rect();
                        if plus.w.0 > 0 && rect_contains(plus, x, y) {
                            return Some(plus);
                        }
                        if rect_contains(self.editor_terminal_clear_rect(), x, y) {
                            return Some(self.editor_terminal_clear_rect());
                        }
                        if rect_contains(self.editor_terminal_close_rect(), x, y) {
                            return Some(self.editor_terminal_close_rect());
                        }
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
        if !self.hardware_cursor {
            // 同位置也可能因点击或拖拽状态变化切换形状。
            u.push(rect_union(self.cursor_rect(old.0, old.1), self.cursor_rect(new.0, new.1)));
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
        self.editor_drag = false;
        self.ed_todo_prev_drag = false;
        self.term_drag = false;
        self.settings_slider_drag = 0;
        self.resize = -1;
        #[cfg(feature = "music")]
        {
            self.music_overlay_drag = MusicOverlayDrag::None;
        }
        // 设置页的下拉浮层：点到设置内容区之外（标题栏/别的窗口/桌面）时先收起。
        let mut closed_dd = None;
        if self.settings_ui.dd.open {
            let c = self.content_rect(App::Settings);
            let on_settings = rect_contains(c, x, y) && self.top_app_at(x, y) == Some(App::Settings);
            if !on_settings {
                self.settings_ui.dd.open = false;
                closed_dd = Some(c);
            }
        }
        // ADR-848：历史页时间窗口下拉点到监视器内容区之外时收起。
        let mut closed_hist_win = false;
        if self.monitor.hist_window_open() {
            let c = self.content_rect(App::Monitor);
            let on_monitor = rect_contains(c, x, y) && self.top_app_at(x, y) == Some(App::Monitor);
            if !on_monitor {
                self.monitor.close_hist_window();
                closed_hist_win = true;
            }
        }
        // ADR-855：组件 / 设置页下拉点到监视器内容区之外时收起。
        let mut closed_cfg_dd = false;
        if self.monitor.cfg_dropdown_open() {
            let c = self.content_rect(App::Monitor);
            let on_monitor = rect_contains(c, x, y) && self.top_app_at(x, y) == Some(App::Monitor);
            if !on_monitor {
                self.monitor.close_cfg_dropdown();
                closed_cfg_dd = true;
            }
        }
        // 搜索框失焦：点击搜索框之外的任何位置（标题栏空白、别的窗口、桌面、Dock 等）都退出焦点。
        let mut blurred_search = None;
        if self.files.search_focus {
            let sr = self.files_search_rect();
            let on_files_search =
                self.top_app_at(x, y) == Some(App::Files) && rect_contains(sr, x, y);
            if !on_files_search {
                self.files.search_focus = false;
                blurred_search = Some(sr);
            }
        }
        // 设置页输入框失焦：点输入框自身、清除按钮或侧栏搜索结果面板之外都立即失焦。
        let mut blurred_settings = None;
        let s_active = self.settings_ui.inputs.active;
        if s_active != crate::settings_input::INPUT_NONE {
            let on_settings = self.top_app_at(x, y) == Some(App::Settings);
            let on_field = on_settings
                && crate::settings_layout::settings_input_screen_rect(self, s_active)
                    .map(|r| rect_contains(r, x, y))
                    .unwrap_or(false);
            let on_clear = on_settings
                && crate::settings_layout::settings_input_screen_rect(self, s_active)
                    .map(|r| rect_contains(crate::settings_layout::search_clear_rect(r), x, y))
                    .unwrap_or(false);
            let on_search_panel = on_settings
                && s_active == crate::settings_input::INPUT_SIDEBAR
                && crate::settings_search::panel_contains(self, x, y);
            if !(on_field || on_clear || on_search_panel) {
                self.settings_ui.inputs.blur();
                blurred_settings = Some(self.win_rect(App::Settings));
            }
        }
        let mut u = if let Some(panel) = paint::editor_ime_panel(self)
            .filter(|p| rect_contains(*p, x, y) && self.top_app_at(x, y) == Some(App::Editor))
        {
            if let Some(layout) = aui_ime::BoxLayout::compute(self.ed_ime.candidates()) {
                if y - panel.origin.y.0 >= paint::PREEDIT_H {
                    self.editor_ime_commit(((x - panel.origin.x.0) / layout.cell_w) as u8);
                }
            }
            self.editor_dirty()
        } else {
            let cancelled = self.cancel_editor_ime();
            let mut u = self.on_click_inner(x, y);
            if cancelled {
                u.merge(self.editor_dirty());
            }
            u
        };
        if let Some(r) = closed_dd {
            u.push(r);
        }
        if closed_hist_win {
            u.push(self.content_rect(App::Monitor));
        }
        if closed_cfg_dd {
            u.push(self.content_rect(App::Monitor));
        }
        if let Some(r) = blurred_search {
            u.push(r);
        }
        if let Some(r) = blurred_settings {
            u.push(r);
        }
        let new_hover = self.hover_rect_at(x, y);
        self.merge_cursor_move(&mut u, old, (x, y), old_hover, new_hover);
        if let Some(r) = self.dock_visibility_dirty(old, (x, y)) {
            u.push(r);
        }
        // 点 Dock 槽会改变 active/focused/最小化状态，即使指针没动，预览也要重画。
        if let Some(r) = new_hover {
            if rect_intersect(r, self.dock_rect()).is_some() {
                u.push(self.dock_hover_dirty(r));
            }
        }
        u
    }

    fn on_click_inner(&mut self, x: u16, y: u16) -> Update {
        // 编辑器顶部菜单展开时优先消费点击（点内执行 / 点外关闭）。
        if self.ed_menu_open >= 0 {
            return self.editor_menu_click(x, y);
        }
        // 帮助 › 快捷键参考浮层：任意点击关闭。
        if self.ed_help_open {
            self.ed_help_open = false;
            return Update::one(self.content_rect(App::Editor));
        }
        // 搜索弹窗模态：点到编辑器窗口之外（别的窗口/桌面/任务栏）只收起弹窗。
        if self.ed_search_open && self.top_app_at(x, y) != Some(App::Editor) {
            self.close_editor_search();
            return Update::one(self.win_dirty_rect(App::Editor));
        }
        // 0) 文件应用内部弹层（更多 / 右键菜单）优先消费点击。
        if self.files.menu_open || self.files.more_open {
            return self.files_overlay_click(x, y);
        }
        // 0.5) ADR-845：进程详情浮层是模态的，点监视器内任意位置关闭并消费。
        if self.monitor.detail_open() {
            let c = self.content_rect(App::Monitor);
            if rect_contains(c, x, y) {
                self.monitor.close_detail();
                return Update::one(self.win_dirty_rect(App::Monitor));
            }
        }
        // 1) 右键菜单优先：点内执行，点外只关闭。
        if self.ctx.open {
            let dirty = self.ctx_dirty_rect();
            // 二级 flyout 内的点击先于主菜单。
            if self.ctx.sub != 0 {
                if let Some(j) = self.ctx_sub_item_at(x, y) {
                    let sub = self.ctx.sub;
                    let target = self.ctx.target;
                    self.ctx.open = false;
                    self.ctx.sub = 0;
                    self.ctx_anim = None;
                    let mut u = Update::one(dirty);
                    if target == CTX_TARGET_DESKTOP {
                        u.merge(self.run_desktop_sub_action(sub, j));
                    } else {
                        u.merge(self.run_mon_sub_action(sub, j));
                    }
                    return u;
                }
            }
            let cr = self.ctx_rect();
            if rect_contains(cr, x, y) {
                if let Some(idx) = self.ctx_item_at(x, y) {
                    // 进程菜单的 6 个父项点击不关闭菜单，只展开/切换对应 flyout。
                    if self.ctx.target == CTX_TARGET_MON_PROC {
                        if let Some(sub) = mon_proc_parent_sub(idx) {
                            let old = dirty;
                            self.ctx.sub = sub;
                            let mut u = Update::one(old);
                            u.push(self.ctx_dirty_rect());
                            return u;
                        }
                    }
                    // 桌面「查看 / 排序方式」父项点击同样只展开对应的二级 flyout。
                    if self.ctx.target == CTX_TARGET_DESKTOP {
                        if let Some(sub) = desktop_sub_parent(idx) {
                            let old = dirty;
                            self.ctx.sub = sub;
                            let mut u = Update::one(old);
                            u.push(self.ctx_dirty_rect());
                            return u;
                        }
                    }
                    let target = self.ctx.target;
                    let icon = self.ctx.icon;
                    self.ctx.open = false;
                    self.ctx.sub = 0;
                    self.ctx_anim = None;
                    let mut u = Update::one(dirty);
                    let act = self.run_ctx_action(target, icon, idx);
                    u.merge(act);
                    return u;
                }
                return Update::one(dirty);
            }
            self.ctx.open = false;
            self.ctx.sub = 0;
            self.ctx_anim = None;
            return Update::one(dirty);
        }
        // 1.5) 终端「设置」弹窗模态：点弹窗外（含标题栏空白/别的窗口/桌面）只收起弹窗并消费本次点击，
        // 但不拦截窗口最小化/最大化/关闭按钮；弹窗内的点击继续交给 `term_app_click`。
        if self.term_settings_open {
            let on_term = self.top_app_at(x, y) == Some(App::Terminal);
            let on_ctrl = on_term
                && (rect_contains(self.close_rect(App::Terminal), x, y)
                    || rect_contains(self.min_btn_rect(App::Terminal), x, y)
                    || rect_contains(self.max_btn_rect(App::Terminal), x, y));
            if !on_term || (!rect_contains(self.term_settings_rect(), x, y) && !on_ctrl) {
                self.term_settings_open = false;
                return Update::one(self.win_dirty_rect(App::Terminal));
            }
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
            if self.taskbar_style() == 1 {
                let mut i = 0usize;
                while i < WIN_TASK_SLOTS {
                    if rect_contains(self.win_task_rect(i), x, y) {
                        if i == 0 {
                            self.launcher_open = !self.launcher_open;
                            self.launcher_anim = self.start_anim();
                            self.control_open = false;
                            self.control_anim = None;
                            self.ctx.open = false;
                            self.ctx_anim = None;
                            return Update::full(self.screen_w, self.screen_h);
                        }
                        if let Some(app) = DOCK_APPS[i] {
                            return self.dock_click(app);
                        }
                        return Update::none();
                    }
                    i += 1;
                }
            }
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
        // Dock（Windows 任务栏模式不显示，开启自动隐藏时未唤出也不可点）。
        if self.dock_enabled()
            && self.dock_visible_at(x, y)
            && rect_contains(self.dock_rect(), x, y)
        {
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
        // 音乐桌面覆盖层：桌面歌词在迷你播放器之上、普通窗口之前（任务栏/Dock 已优先处理）。
        #[cfg(feature = "music")]
        {
            if self.music_desktop_lyrics_visible() {
                let lr = self.music_desktop_lyrics_rect();
                if rect_contains(lr, x, y) {
                    if aui_music::desktop_lyrics_hit_close(lr, x, y) {
                        let mut u = Update::one(self.music_desktop_lyrics_dirty());
                        if self.music.set_desktop_lyrics(false) {
                            let idx = App::Music.index();
                            if self.wins[idx].open && !self.wins[idx].minimized {
                                u.push(self.content_rect(App::Music));
                            }
                            if self.music_mini_visible() {
                                u.push(self.music_mini_dirty());
                            }
                        }
                        return u;
                    }
                    self.music_overlay_drag =
                        MusicOverlayDrag::Lyrics(x - lr.origin.x.0, y - lr.origin.y.0);
                    return Update::one(self.music_desktop_lyrics_dirty());
                }
            }
            if self.music_mini_visible() {
                let mr = self.music_mini_rect();
                if rect_contains(mr, x, y) {
                    if let Some(hit) = aui_music::mini_hit_at(mr, x, y) {
                        match hit {
                            aui_music::MiniHit::Restore => {
                                return self.open_app(App::Music);
                            }
                            aui_music::MiniHit::Queue => {
                                let mut u = self.open_app(App::Music);
                                if self.music.goto(aui_music::Page::Queue) {
                                    u.push(self.content_rect(App::Music));
                                }
                                return u;
                            }
                            _ => {
                                let before = self.music.desktop_lyrics();
                                let changed = aui_music::mini_click(&mut self.music, mr, x, y);
                                let mut u = Update::one(self.music_mini_dirty());
                                if changed && self.music.desktop_lyrics() != before {
                                    u.push(self.music_desktop_lyrics_dirty());
                                }
                                return u;
                            }
                        }
                    }
                    self.music_overlay_drag =
                        MusicOverlayDrag::Mini(x - mr.origin.x.0, y - mr.origin.y.0);
                    return Update::one(self.music_mini_dirty());
                }
            }
        }
        // 窗口。
        if let Some(app) = self.top_app_at(x, y) {
            return self.window_click(app, x, y);
        }
        // 桌面图标：按下选中并进入拖动候选；已选图标松开（未拖动）才打开，双击不再抢在拖动前触发。
        if let Some(i) = self.icon_at(x, y) {
            let was_selected = self.selected_icon == i as i8;
            // 宿主单测/合成输入可能在同一按下沿连续调用 on_click（没有松开帧）：保留立即打开语义。
            if was_selected && self.icon_drag == i as i8 && !self.icon_drag_moved {
                self.cancel_icon_drag();
                let mut u = Update::one(self.icon_cell_rect(i));
                let act = self.open_icon(i);
                u.merge(act);
                return u;
            }
            let mut u = Update::none();
            if self.selected_icon >= 0 && self.selected_icon != i as i8 {
                let old = self.selected_icon as usize;
                if old < ICON_COUNT {
                    u.push(self.icon_cell_rect(old));
                }
            }
            self.selected_icon = i as i8;
            let cell = self.icon_cell_rect(i);
            self.icon_drag = i as i8;
            self.icon_drag_moved = false;
            self.icon_drag_open = was_selected;
            self.icon_drag_ghost = None;
            self.icon_drag_target = -1;
            self.icon_drag_insert = -1;
            self.icon_drag_insert_y = 0;
            self.icon_drag_dx = x as i16 - cell.origin.x.0 as i16;
            self.icon_drag_dy = y as i16 - cell.origin.y.0 as i16;
            self.icon_drag_press_x = x;
            self.icon_drag_press_y = y;
            u.push(cell);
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
        let old_split_bar = self.editor_splitter_indicator_rect(old.0, old.1);
        let old_chart = self.monitor_perf_chart_hover_rect(old.0, old.1);
        self.ptr = (x, y);
        let mut u = Update::none();
        #[cfg(feature = "music")]
        {
            match self.music_overlay_drag {
                MusicOverlayDrag::Mini(dx, dy) => {
                    if left_down {
                        let old = self.music_mini_dirty();
                        if self.music_set_mini_pointer(x, y, dx, dy) {
                            let new = self.music_mini_dirty();
                            if old != new {
                                u.push(old);
                                u.push(new);
                            }
                        }
                    }
                }
                MusicOverlayDrag::Lyrics(dx, dy) => {
                    if left_down {
                        let old = self.music_desktop_lyrics_dirty();
                        if self.music_set_lyrics_pointer(x, y, dx, dy) {
                            let new = self.music_desktop_lyrics_dirty();
                            if old != new {
                                u.push(old);
                                u.push(new);
                            }
                        }
                    }
                }
                MusicOverlayDrag::None => {}
            }
            if !left_down {
                self.music_overlay_drag = MusicOverlayDrag::None;
            }
        }
        // 进程 / 桌面菜单悬停父项展开对应 flyout，悬停普通项或离开时收起。
        if self.ctx.open
            && !left_down
            && (self.ctx.target == CTX_TARGET_MON_PROC || self.ctx.target == CTX_TARGET_DESKTOP)
        {
            let old_dirty = self.ctx_dirty_rect();
            let ns;
            if let Some(i) = self.ctx_item_at(x, y) {
                ns = if self.ctx.target == CTX_TARGET_MON_PROC {
                    match i {
                        1 => MON_SUB_PRIO,
                        2 => MON_SUB_IO,
                        3 => MON_SUB_MEM,
                        6 => MON_SUB_RULE,
                        7 => MON_SUB_WATCH,
                        10 => MON_SUB_COPY,
                        _ => 0,
                    }
                } else {
                    desktop_sub_parent(i).unwrap_or(0)
                };
            } else if self.ctx.sub != 0
                && rect_contains(self.ctx_flyout_rect(), x, y)
            {
                ns = self.ctx.sub;
            } else {
                ns = 0;
            }
            if ns != self.ctx.sub {
                self.ctx.sub = ns;
                u.push(old_dirty);
                u.push(self.ctx_dirty_rect());
            }
        }
        if !left_down {
            // 松开图标：压住其它图标则还原原位并用底部程序打开；否则保留落点。
            if self.icon_drag >= 0 {
                let idx = self.icon_drag as usize;
                let moved = self.icon_drag_moved;
                let open = idx < ICON_COUNT && self.icon_drag_open && !moved;
                let target = self.icon_drag_target;
                let insert_before = self.icon_drag_insert;
                let ghost = self.icon_drag_ghost_rect();
                let old_tooltip = self.icon_drag_tooltip().map(|(r, _)| r);
                let old_marker = self.icon_drag_insert_line();
                self.cancel_icon_drag();
                if open {
                    u.push(self.icon_cell_rect(idx));
                    let act = self.open_icon(idx);
                    u.merge(act);
                } else if moved
                    && idx < ICON_COUNT
                    && insert_before >= 0
                    && (insert_before as usize) < ICON_COUNT
                    && insert_before as usize != idx
                {
                    // 拖到两个图标间隙：插入到下方图标之前并紧凑重排。
                    if let Some(marker) = old_marker {
                        u.push(marker);
                    }
                    if let Some(g) = ghost {
                        u.push(g);
                    }
                    self.insert_icon_before(idx, insert_before as usize);
                    u.merge(Update::full(self.screen_w, self.screen_h));
                } else if moved
                    && idx < ICON_COUNT
                    && target >= 0
                    && (target as usize) < ICON_COUNT
                    && target as usize != idx
                {
                    // Windows 语义：拖到另一个图标上松手，被拖图标从未离开原位，用底部图标对应的程序打开。
                    if let Some(g) = ghost {
                        u.push(g);
                    }
                    if let Some(tip) = old_tooltip {
                        u.push(tip);
                    }
                    u.push(self.icon_cell_rect(target as usize));
                    let act = self.open_icon(target as usize);
                    u.merge(act);
                } else if moved && self.auto_arrange_icons {
                    if idx < ICON_COUNT {
                        if let Some(g) = ghost {
                            let drop_rect = self.resolve_icon_drag_rect(g.origin.x.0, g.origin.y.0);
                            self.auto_arrange_icon_drop(idx, drop_rect);
                            u.merge(Update::full(self.screen_w, self.screen_h));
                        }
                    }
                } else if moved && idx < ICON_COUNT {
                    if let Some(tip) = old_tooltip {
                        u.push(tip);
                    }
                    if let Some(g) = ghost {
                        let orig = self.icon_cell_rect(idx);
                        let drop_rect = self.resolve_icon_drag_rect(g.origin.x.0, g.origin.y.0);
                        if drop_rect.origin.x != orig.origin.x || drop_rect.origin.y != orig.origin.y {
                            self.icon_pos[idx] = Some((drop_rect.origin.x.0, drop_rect.origin.y.0));
                        }
                        u.push(g);
                        u.push(orig);
                        u.push(self.icon_cell_rect(idx));
                    }
                }
            }
            self.drag = -1;
            self.resize = -1;
            self.ed_split = ED_SPLIT_NONE;
            self.files_zoom_drag = false;
            self.editor_drag = false;
            self.ed_todo_prev_drag = false;
            self.term_drag = false;
            self.settings_slider_drag = 0;
        }
        // 编辑器顶部菜单展开时：悬停其他顶级菜单切换，悬停「语言模式」展开子菜单。
        if self.ed_menu_open >= 0 && !left_down && self.editor_menu_hover_sync(x, y) {
            u.push(self.content_rect(App::Editor));
        }
        if self.resize >= 0 && left_down {
            // 拖边/拖角调整窗口大小：以按下时的矩形为基准，按边掩码计算新四边，
            // 全程夹在工作区内并受 `win_min_size` 下界约束（不会把窗口拖成负宽）。
            let idx = self.resize as usize;
            if idx < APP_COUNT && !self.wins[idx].maximized {
                let app = App::ALL[idx];
                let (min_w, min_h) = self.win_min_size(app);
                let area = self.max_rect();
                let o = self.resize_orig;
                let dx = x as i32 - self.resize_x as i32;
                let dy = y as i32 - self.resize_y as i32;
                let al = area.origin.x.0 as i32;
                let at = area.origin.y.0 as i32;
                let ar = al + area.w.0 as i32;
                let ab = at + area.h.0 as i32;
                let mw = (min_w as i32).min(ar - al);
                let mh = (min_h as i32).min(ab - at);
                let mut l = o.origin.x.0 as i32;
                let mut r = l + o.w.0 as i32;
                let mut t = o.origin.y.0 as i32;
                let mut b = t + o.h.0 as i32;
                if self.resize_edges & RESIZE_LEFT != 0 {
                    let hi = (r - mw).max(al);
                    l = (l + dx).clamp(al, hi);
                }
                if self.resize_edges & RESIZE_RIGHT != 0 {
                    let lo = (l + mw).min(ar);
                    r = (r + dx).clamp(lo, ar);
                }
                if self.resize_edges & RESIZE_TOP != 0 {
                    let hi = (b - mh).max(at);
                    t = (t + dy).clamp(at, hi);
                }
                if self.resize_edges & RESIZE_BOTTOM != 0 {
                    let lo = (t + mh).min(ab);
                    b = (b + dy).clamp(lo, ab);
                }
                let (nx, ny, nw, nh) = (l as u16, t as u16, (r - l) as u16, (b - t) as u16);
                let cur = self.wins[idx];
                if nx != cur.x || ny != cur.y || nw != cur.w || nh != cur.h {
                    let old_dirty = self.win_dirty_rect(app);
                    self.wins[idx].x = nx;
                    self.wins[idx].y = ny;
                    self.wins[idx].w = nw;
                    self.wins[idx].h = nh;
                    if app == App::Settings {
                        let max_s = crate::paint::settings_max_scroll(self);
                        self.settings_scroll = self.settings_scroll.min(max_s);
                    } else if app == App::Editor {
                        self.editor.page_rows = self.editor_visible();
                    } else if app == App::Files {
                        self.files.clamp_scroll(self.files_max_rows());
                    }
                    let new_dirty = self.win_dirty_rect(app);
                    u.push(old_dirty);
                    u.push(new_dirty);
                }
            }
        } else if self.ed_split != ED_SPLIT_NONE && left_down {
            // 拖动 IDE 内部工具窗分隔条：Project/Maven 改宽、Terminal 改高，全程夹在
            // 最小尺寸与「主编辑岛至少 300px / 顶部编辑行至少 180px」之间。
            let old_dirty = self.win_dirty_rect(App::Editor);
            let dx = x as i32 - self.ed_split_x as i32;
            let dy = y as i32 - self.ed_split_y as i32;
            let orig = self.ed_split_orig as i32;
            match self.ed_split {
                ED_SPLIT_PROJECT => {
                    let hi = self.editor_project_max_w() as i32;
                    self.ed_project_w =
                        (orig + dx).clamp(ED_IDE_PROJECT_MIN as i32, hi.max(ED_IDE_PROJECT_MIN as i32)) as u16;
                }
                ED_SPLIT_RIGHT => {
                    let hi = self.editor_right_max_w() as i32;
                    self.ed_right_w =
                        (orig - dx).clamp(ED_IDE_RIGHT_MIN as i32, hi.max(ED_IDE_RIGHT_MIN as i32)) as u16;
                }
                ED_SPLIT_TERM => {
                    let hi = self.editor_term_max_h() as i32;
                    self.ed_term_h =
                        (orig - dy).clamp(ED_IDE_TERM_MIN as i32, hi.max(ED_IDE_TERM_MIN as i32)) as u16;
                }
                ED_SPLIT_TODO => {
                    let avail = self.editor_todo_panel_rect().w.0.saturating_sub(ED_TODO_RAIL_W);
                    let (lo, hi) = self.editor_todo_prev_bounds(avail);
                    self.ed_todo_split_w =
                        (orig - dx).clamp(lo as i32, hi as i32) as u16;
                }
                _ => {}
            }
            let new_dirty = self.win_dirty_rect(App::Editor);
            u.push(old_dirty);
            u.push(new_dirty);
            let vis = self.editor_visible();
            if vis != self.editor.page_rows {
                self.editor.page_rows = vis;
                self.editor.ensure_cursor_visible(vis);
            }
        } else if self.drag >= 0 && left_down {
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
                    self.window_moved = true;
                    let old_dirty = self.win_dirty_rect(App::ALL[idx]);
                    self.wins[idx].x = nx;
                    self.wins[idx].y = ny;
                    let new_dirty = self.win_dirty_rect(App::ALL[idx]);
                    u.push(old_dirty);
                    u.push(new_dirty);
                }
            }
        } else if left_down && self.icon_drag >= 0 {
            // 桌面图标拖动：网格对齐时吸附到最近格子；允许压住其它图标（Windows 拖放语义）。
            let idx = self.icon_drag as usize;
            if idx < ICON_COUNT {
                if !self.icon_drag_moved {
                    let dx = x.abs_diff(self.icon_drag_press_x);
                    let dy = y.abs_diff(self.icon_drag_press_y);
                    if dx.max(dy) >= ICON_DRAG_SLOP {
                        self.icon_drag_moved = true;
                    }
                }
                if self.icon_drag_moved {
                    let old_ghost = self.icon_drag_ghost_rect();
                    let old_target = self.icon_drag_target;
                    let old_tooltip = self.icon_drag_tooltip().map(|(r, _)| r);
                    let old_marker = self.icon_drag_insert_line();
                    let old_insert = self.icon_drag_insert;
                    let old_insert_y = self.icon_drag_insert_y;
                    let area = self.icons_area();
                    let cw = self.icon_size.cell_w();
                    let ch = self.icon_size.cell_h();
                    let max_x = area.w.0.saturating_sub(cw) as i32;
                    let max_y = area.h.0.saturating_sub(ch) as i32;
                    let raw_x = (x as i32 - self.icon_drag_dx as i32).clamp(0, max_x) as u16;
                    let raw_y = (y as i32 - self.icon_drag_dy as i32).clamp(0, max_y) as u16;
                    let ghost_rect = rect(raw_x, raw_y, cw, ch);
                    self.icon_drag_ghost = Some((raw_x, raw_y));
                    let insertion = self.icon_drag_insertion_at(idx, x, y);
                    let new_target = if insertion.is_some() {
                        -1
                    } else {
                        // 幽灵跟随真实指针路径，压住哪个图标就按幽灵与谁交叠来判定。
                        self.icon_drag_overlap_target(idx, ghost_rect)
                    };
                    let target_changed = new_target != self.icon_drag_target;
                    if target_changed {
                        self.icon_drag_target = new_target;
                    }
                    let (new_insert, new_insert_y) = match insertion {
                        Some((lower, boundary)) => (lower as i8, boundary),
                        None => (-1, 0),
                    };
                    let insert_changed =
                        new_insert != old_insert || new_insert_y != old_insert_y;
                    if insert_changed {
                        self.icon_drag_insert = new_insert;
                        self.icon_drag_insert_y = new_insert_y;
                    }
                    let ghost_changed = old_ghost != Some(ghost_rect);
                    if ghost_changed || target_changed || insert_changed {
                        if let Some(g) = old_ghost {
                            u.push(g);
                        }
                        u.push(ghost_rect);
                        if old_target >= 0 && (old_target as usize) < ICON_COUNT {
                            u.push(self.icon_cell_rect(old_target as usize));
                        }
                        if new_target >= 0 && (new_target as usize) < ICON_COUNT {
                            u.push(self.icon_cell_rect(new_target as usize));
                        }
                        if let Some(tip) = old_tooltip {
                            u.push(tip);
                        }
                        if let Some((tip, _)) = self.icon_drag_tooltip() {
                            u.push(tip);
                        }
                        if let Some(marker) = old_marker {
                            u.push(marker);
                        }
                        if let Some(marker) = self.icon_drag_insert_line() {
                            u.push(marker);
                        }
                    }
                }
            }
        } else if left_down && self.settings_slider_drag != 0 && self.focused_app() == Some(App::Settings) {
            if settings_actions::settings_slider_drag_move(self, x) {
                let r = self.settings_slider_row;
                u.push(rect(
                    r.origin.x.0,
                    r.origin.y.0.saturating_sub(self.settings_scroll),
                    r.w.0,
                    r.h.0,
                ));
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
        } else if left_down && self.ed_todo_prev_drag && self.focused_app() == Some(App::Editor) {
            if let Some(pos) = self.editor_todo_preview_pos_at(x, y, true) {
                if (pos as u16) != self.ed_todo_prev_sel.head {
                    self.ed_todo_prev_sel.head = pos as u16;
                    // 真实拖动后不再续接连击，避免拖选结束后的快速单击被当成双击。
                    self.last_todo_prev_click = None;
                    u.push(self.win_dirty_rect(App::Editor));
                }
            }
        } else if left_down && self.editor_drag && self.focused_app() == Some(App::Editor) {
            if let Some(pos) = self.editor_pos_at(x, y) {
                self.editor.extend_to(pos);
                u.push(self.content_rect(App::Editor));
            }
        } else if left_down && self.term_drag && self.focused_app() == Some(App::Terminal) {
            if let Some(p) = self.term_pos_at(x, y) {
                if self.term.select_to(p) {
                    u.push(self.content_rect(App::Terminal));
                }
            }
        } else if left_down && self.files_zoom_drag && self.focused_app() == Some(App::Files) {
            let (tx0, tw) = self.files_zoom_track();
            if self.files.set_zoom_from_x(x, tx0, tw) {
                u.push(self.content_rect(App::Files));
            }
        }
        let new_split_bar = self.editor_splitter_indicator_rect(x, y);
        if old_split_bar != new_split_bar {
            if let Some(r) = old_split_bar {
                u.push(r);
            }
            if let Some(r) = new_split_bar {
                u.push(r);
            }
        }
        let new_hover = self.hover_rect_at(x, y);
        self.merge_cursor_move(&mut u, old, (x, y), old_hover, new_hover);
        // ADR-847：性能页图表悬停十字线 / tooltip 只在图表卡片内变化，指针停在同一张图内
        // 时旧新 hover 相同，必须单独把整张图卡标脏才能跟随鼠标重画。
        let new_chart = self.monitor_perf_chart_hover_rect(x, y);
        if old_chart != new_chart {
            if let Some(r) = old_chart {
                u.push(r);
            }
            if let Some(r) = new_chart {
                u.push(r);
            }
        } else if let Some(r) = new_chart {
            u.push(r);
        }
        // 模块滚动条在苹果式样式下仅悬停/滚动闪现时才画：指针进出轨道热区必须
        // 把轨道局部标脏，否则只重画光标覆盖区，滑块不会即时出现或消失。
        let old_ed_rail = self.editor_module_scroll_hover_rect(old.0, old.1);
        let new_ed_rail = self.editor_module_scroll_hover_rect(x, y);
        if old_ed_rail != new_ed_rail {
            if let Some(r) = old_ed_rail {
                u.push(r);
            }
            if let Some(r) = new_ed_rail {
                u.push(r);
            }
        }
        if let Some(r) = self.dock_visibility_dirty(old, (x, y)) {
            u.push(r);
        }
        u
    }

    /// 右键：在桌面背景 / 桌面图标 / 窗口标题栏上打开上下文菜单。
    pub fn on_right_click(&mut self, x: u16, y: u16) -> Update {
        let old = self.ptr;
        let old_hover = self.hover_rect_at(old.0, old.1);
        self.ptr = (x, y);
        self.cancel_icon_drag();
        let cancelled = self.cancel_editor_ime();
        let mut u = self.on_right_click_inner(x, y);
        if cancelled {
            u.merge(self.editor_dirty());
        }
        let new_hover = self.hover_rect_at(x, y);
        self.merge_cursor_move(&mut u, old, (x, y), old_hover, new_hover);
        if let Some(r) = self.dock_visibility_dirty(old, (x, y)) {
            u.push(r);
        }
        u
    }

    fn on_right_click_inner(&mut self, x: u16, y: u16) -> Update {
        // 终端设置弹窗展开时，任意右键只收起弹窗，不叠加右键菜单。
        if self.term_settings_open {
            self.term_settings_open = false;
            return Update::one(self.win_dirty_rect(App::Terminal));
        }
        if self.ed_menu_open >= 0 || self.ed_help_open {
            self.close_editor_menu();
            self.ed_help_open = false;
            return Update::one(self.content_rect(App::Editor));
        }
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
        if self.monitor.close_hist_window() {
            u.push(self.content_rect(App::Monitor));
        }
        if self.monitor.close_cfg_dropdown() {
            u.push(self.content_rect(App::Monitor));
        }
        if self.ctx.open {
            u.push(self.ctx_dirty_rect());
        }
        self.ctx.open = false;
        self.ctx.sub = 0;
        self.ctx_anim = None;
        if self.control_open {
            self.control_open = false;
            self.control_anim = None;
            u.push(self.control_dirty_rect());
            u.push(self.taskbar_rect());
        }
        if rect_contains(self.taskbar_rect(), x, y)
            || (self.dock_enabled()
                && self.dock_visible_at(x, y)
                && rect_contains(self.dock_rect(), x, y))
        {
            return u;
        }
        let work_h = self.screen_h.saturating_sub(self.bar_h());
        // 命中优先级与绘制层级一致：顶层窗口先于桌面图标（图标在窗口下面，
        // 被窗口遮住的图标不应响应右键）。
        if let Some(app) = self.top_app_at(x, y) {
            let wr = self.win_rect(app);
            // ADR-845：监视器进程/服务/启动/连接列表行右键菜单。
            if app == App::Monitor && rect_contains(self.content_rect(app), x, y) {
                if self.monitor.detail_open() {
                    self.monitor.close_detail();
                    u.push(self.win_dirty_rect(App::Monitor));
                    return u;
                }
                let list = self.monitor_list_rect();
                if rect_contains(list, x, y) {
                    let row = ((y - list.origin.y.0) / 26) as usize;
                    let total = self.monitor_list_len();
                    let scroll = self.monitor.scroll as usize;
                    if row < self.monitor_visible_rows() && scroll + row < total {
                        let target = match self.monitor.tab {
                            MON_TAB_PROCS => {
                                self.monitor.click_row(scroll + row);
                                CTX_TARGET_MON_PROC
                            }
                            MON_TAB_SERVICES => {
                                self.monitor.click_service_row(scroll + row);
                                CTX_TARGET_MON_SVC
                            }
                            MON_TAB_STARTUP => {
                                self.monitor.click_startup_row(scroll + row);
                                CTX_TARGET_MON_START
                            }
                            MON_TAB_CONNS => {
                                self.monitor.click_conn_row(scroll + row);
                                CTX_TARGET_MON_CONN
                            }
                            _ => -128,
                        };
                        if target != -128 {
                            // 右键同时选中该行：行高亮变化落在菜单矩形之外，必须补监视器内容脏区。
                            u.push(self.content_rect(app));
                            let (mw, mh) = match target {
                                CTX_TARGET_MON_PROC => (MON_PROC_CTX_W, MON_PROC_CTX_H),
                                CTX_TARGET_MON_SVC => (MON_SVC_CTX_W, MON_SVC_CTX_H),
                                CTX_TARGET_MON_START => (MON_START_CTX_W, MON_START_CTX_H),
                                _ => (MON_CONN_CTX_W, MON_CONN_CTX_H),
                            };
                            let cr = self.content_rect(app);
                            let max_x = cr.origin.x.0 + cr.w.0.saturating_sub(mw);
                            let max_y = cr.origin.y.0 + cr.h.0.saturating_sub(mh);
                            let mx = if x.saturating_add(mw) + 4 > cr.origin.x.0 + cr.w.0 {
                                x.saturating_sub(mw).max(cr.origin.x.0)
                            } else {
                                x
                            }
                            .min(max_x);
                            let my = if y.saturating_add(mh) + 4 > cr.origin.y.0 + cr.h.0 {
                                y.saturating_sub(mh).max(cr.origin.y.0)
                            } else {
                                y
                            }
                            .min(max_y);
                            self.ctx = CtxMenu {
                                open: true,
                                x: mx,
                                y: my,
                                target,
                                icon: 0,
                                sub: 0,
                            };
                            self.ctx_anim = self.start_anim();
                            u.push(self.ctx_dirty_rect());
                            return u;
                        }
                    }
                }
                return u;
            }
            if app == App::Editor && rect_contains(self.content_rect(app), x, y) {
                // 底部内嵌 Terminal 有自己的终端右键菜单（浅色白底+图标+快捷键），
                // 不落到底下编辑正文的撤销/剪切菜单，也不移动正文光标。
                let term = self.editor_terminal_rect();
                if term.w.0 > 0
                    && rect_contains(term, x, y)
                    && !rect_contains(self.editor_terminal_close_rect(), x, y)
                    && !rect_contains(self.editor_terminal_clear_rect(), x, y)
                {
                    self.editor_drag = false;
                    let cr = self.content_rect(app);
                    let mw = ED_TERM_CTX_W;
                    let mh = ED_TERM_CTX_H;
                    let max_x = cr.origin.x.0 + cr.w.0.saturating_sub(mw);
                    let max_y = cr.origin.y.0 + cr.h.0.saturating_sub(mh);
                    let mx = if x.saturating_add(mw) + 4 > cr.origin.x.0 + cr.w.0 {
                        x.saturating_sub(mw).max(cr.origin.x.0)
                    } else {
                        x
                    }
                    .min(max_x);
                    let my = if y.saturating_add(mh) + 4 > cr.origin.y.0 + cr.h.0 {
                        y.saturating_sub(mh).max(cr.origin.y.0)
                    } else {
                        y
                    }
                    .min(max_y);
                    self.ctx = CtxMenu {
                        open: true,
                        x: mx,
                        y: my,
                        target: CTX_TARGET_EDITOR_TERM,
                        icon: 0,
                        sub: 0,
                    };
                    self.ctx_anim = self.start_anim();
                    u.push(self.ctx_dirty_rect());
                    return u;
                }
                // 底部 TODO 工具窗：预览区有独立只读菜单（复制/全选/跳转），
                // 不落到底下编辑正文的撤销/剪切菜单，也不移动正文光标。
                if self.editor_ide_todo_visible()
                    && rect_contains(self.editor_todo_panel_rect(), x, y)
                {
                    self.editor_drag = false;
                    self.ed_todo_prev_drag = false;
                    self.ed_todo_focus = true;
                    self.ed_cli_focus = false;
                    let prev = self.editor_todo_preview_rect();
                    if rect_contains(prev, x, y) && self.editor_todo_preview_sel_line().is_some() {
                        if let Some(pos) = self.editor_todo_preview_pos_at(x, y, false) {
                            let (a, b) = self.ed_todo_prev_sel.ordered();
                            if a == b || pos < a as usize || pos >= b as usize {
                                self.ed_todo_prev_sel = aui_editor::Selection::caret(pos as u16);
                            }
                        }
                        let cr = self.content_rect(app);
                        let mw = ED_TODO_CTX_W;
                        let mh = ED_TODO_CTX_H;
                        let max_x = cr.origin.x.0 + cr.w.0.saturating_sub(mw);
                        let max_y = cr.origin.y.0 + cr.h.0.saturating_sub(mh);
                        let mx = if x.saturating_add(mw) + 4 > cr.origin.x.0 + cr.w.0 {
                            x.saturating_sub(mw).max(cr.origin.x.0)
                        } else {
                            x
                        }
                        .min(max_x);
                        let my = if y.saturating_add(mh) + 4 > cr.origin.y.0 + cr.h.0 {
                            y.saturating_sub(mh).max(cr.origin.y.0)
                        } else {
                            y
                        }
                        .min(max_y);
                        self.ctx = CtxMenu {
                            open: true,
                            x: mx,
                            y: my,
                            target: CTX_TARGET_EDITOR_TODO,
                            icon: 0,
                            sub: 0,
                        };
                        self.ctx_anim = self.start_anim();
                        u.push(self.ctx_dirty_rect());
                        u.push(self.win_dirty_rect(App::Editor));
                        return u;
                    }
                    return u;
                }
                let on_tab = rect_contains(self.editor_tabs_rect(), x, y);
                if !on_tab && !self.editor.is_paged() {
                    if let Some(pos) = self.editor_pos_at(x, y) {
                        let sel = self.editor.selection();
                        let (a, b) = sel.ordered();
                        // 右键落在选区外才移动光标；落在选区内保留选区（cut/copy 可用）。
                        if a == b || (pos as u16) < a || (pos as u16) >= b {
                            self.editor.set_caret(pos);
                        }
                    }
                    self.editor_drag = false;
                }
                let cr = self.content_rect(app);
                let (mw, mh, target) = if on_tab {
                    (ED_TAB_CTX_W, ED_TAB_CTX_H, CTX_TARGET_EDITOR_TAB)
                } else {
                    (ED_CTX_W, ED_CTX_H, CTX_TARGET_EDITOR)
                };
                let max_x = cr.origin.x.0 + cr.w.0.saturating_sub(mw);
                let max_y = cr.origin.y.0 + cr.h.0.saturating_sub(mh);
                let mx = if x.saturating_add(mw) + 4 > cr.origin.x.0 + cr.w.0 {
                    x.saturating_sub(mw).max(cr.origin.x.0)
                } else {
                    x
                }
                .min(max_x);
                let my = if y.saturating_add(mh) + 4 > cr.origin.y.0 + cr.h.0 {
                    y.saturating_sub(mh).max(cr.origin.y.0)
                } else {
                    y
                }
                .min(max_y);
                self.ctx = CtxMenu {
                    open: true,
                    x: mx,
                    y: my,
                    target,
                    icon: 0,
                    sub: 0,
                };
                self.ctx_anim = self.start_anim();
                u.push(self.ctx_dirty_rect());
                return u;
            }
            if app == App::Terminal
                && rect_contains(self.content_rect(app), x, y)
                && !rect_contains(self.close_rect(app), x, y)
                && !rect_contains(self.min_btn_rect(app), x, y)
                && !rect_contains(self.max_btn_rect(app), x, y)
            {
                // 右键落在选区内保留选区（供「复制」）；落在选区外则取消选中。
                let keep = match self.term_pos_at(x, y) {
                    Some(p) => self.term.selection_contains(p),
                    None => false,
                };
                if !keep && self.term.clear_selection() {
                    u.push(self.content_rect(app));
                }
                self.term_drag = false;
                let cr = self.content_rect(app);
                let mw = TERM_CTX_W;
                let mh = TERM_CTX_H;
                let max_x = cr.origin.x.0 + cr.w.0.saturating_sub(mw);
                let max_y = cr.origin.y.0 + cr.h.0.saturating_sub(mh);
                let mx = if x.saturating_add(mw) + 4 > cr.origin.x.0 + cr.w.0 {
                    x.saturating_sub(mw).max(cr.origin.x.0)
                } else {
                    x
                }
                .min(max_x);
                let my = if y.saturating_add(mh) + 4 > cr.origin.y.0 + cr.h.0 {
                    y.saturating_sub(mh).max(cr.origin.y.0)
                } else {
                    y
                }
                .min(max_y);
                self.ctx = CtxMenu {
                    open: true,
                    x: mx,
                    y: my,
                    target: CTX_TARGET_TERMINAL,
                    icon: 0,
                    sub: 0,
                };
                self.ctx_anim = self.start_anim();
                u.push(self.ctx_dirty_rect());
                return u;
            }
            if app == App::Files
                && y >= wr.origin.y.0.saturating_add(WINDOW_TITLEBAR_H)
                && rect_contains(self.content_rect(app), x, y)
            {
                if x >= self.files_right_x() && rect_contains(self.files_card_rect(), x, y) {
                    if self.files_scroll_at(x, y).is_some() {
                        return u;
                    }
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
                    sub: 0,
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
                sub: 0,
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
                sub: 0,
            };
        }
        if self.ctx.open {
            self.ctx_anim = self.start_anim();
            u.push(self.ctx_dirty_rect());
        }
        u
    }

    /// 苹果式浮动滚动条当前是否处于“滚动时显示”窗口内。
    pub(crate) fn scroll_flash_active(&self) -> bool {
        self.scroll_flash_until_ms != 0
            && self.now_ms.unwrap_or(0) < self.scroll_flash_until_ms
    }

    fn mark_scroll_flash(&mut self, app: App) {
        let now = self.now_ms.unwrap_or(0);
        self.scroll_flash_until_ms = now.saturating_add(900);
        self.scroll_flash_app = app.index() as i8;
    }

    /// 滚轮：终端回看 / 编辑器滚动。
    pub fn on_wheel(&mut self, delta: i32) -> Update {
        if delta == 0 || self.ed_menu_open >= 0 || self.ed_help_open {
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
                let cols = self.term_cols();
                if self.term.scroll_by(steps, cols, vis) {
                    return Update::one(self.content_rect(app));
                }
            }
            App::Editor => {
                // 搜索弹窗模态：滚轮只滚结果列表，不穿透到正文。
                if self.ed_search_open {
                    if rect_contains(self.editor_search_results_rect(), x, y) {
                        let n = self.editor_search_hit_count();
                        let vis = self.editor_search_visible_rows().max(1);
                        let max = n.saturating_sub(vis) as i32;
                        let cur = self.ed_search_scroll as i32;
                        let next = (cur - delta.signum() * 2).clamp(0, max) as u16;
                        if next != self.ed_search_scroll {
                            self.ed_search_scroll = next;
                            return Update::one(self.win_dirty_rect(App::Editor));
                        }
                    }
                    return Update::none();
                }
                // TODO 工具窗与 Structure 面板各自独立滚动，不穿透正文。
                if self.editor_ide_todo_visible()
                    && rect_contains(self.editor_todo_list_rect(), x, y)
                {
                    let n = self.editor_todo_panel_count();
                    let max = n.saturating_sub(self.editor_todo_visible_rows()) as i32;
                    let cur = self.ed_todo_scroll as i32;
                    let next = (cur - delta.signum() * 3).clamp(0, max) as u16;
                    if next != self.ed_todo_scroll {
                        self.ed_todo_scroll = next;
                        self.mark_scroll_flash(app);
                        return Update::one(self.win_dirty_rect(App::Editor));
                    }
                    return Update::none();
                }
                if self.editor_structure_rect().w.0 > 0
                    && rect_contains(self.editor_structure_rect(), x, y)
                {
                    let max = self.editor_structure_max_scroll() as i32;
                    let cur = self.ed_structure_scroll as i32;
                    let next = (cur - delta.signum() * 3).clamp(0, max) as u8;
                    if next != self.ed_structure_scroll {
                        self.ed_structure_scroll = next;
                        self.mark_scroll_flash(app);
                        return Update::one(self.win_dirty_rect(App::Editor));
                    }
                    return Update::none();
                }
                // 各工具窗独立滚动：指针落在哪个模块就只滚哪个模块，不穿透到正文。
                if self.editor_ide_side_visible()
                    && rect_contains(self.editor_project_rect(), x, y)
                {
                    let max = self.editor_project_max_scroll() as i32;
                    let cur = self.ed_tree_scroll as i32;
                    let next = (cur - delta.signum() * 3).clamp(0, max) as u8;
                    if next != self.ed_tree_scroll {
                        self.ed_tree_scroll = next;
                        self.mark_scroll_flash(app);
                        return Update::one(self.win_dirty_rect(App::Editor));
                    }
                    return Update::none();
                }
                if self.editor_ide_right_visible()
                    && rect_contains(self.editor_right_panel_rect(), x, y)
                {
                    let (_, max) = self.editor_maven_scroll_range();
                    let cur = self.ed_maven_scroll as i32;
                    let next = (cur - delta.signum() * 2).clamp(0, max as i32) as u8;
                    if next != self.ed_maven_scroll {
                        self.ed_maven_scroll = next;
                        self.mark_scroll_flash(app);
                        return Update::one(self.win_dirty_rect(App::Editor));
                    }
                    return Update::none();
                }
                if self.editor_ide_terminal_visible()
                    && rect_contains(self.editor_terminal_rect(), x, y)
                {
                    let max = self.editor_cli_scroll_max() as i32;
                    let cur = self.ed_cli_scroll as i32;
                    let next = (cur + delta.signum() * 3).clamp(0, max) as u16;
                    if next != self.ed_cli_scroll {
                        self.ed_cli_scroll = next;
                        self.mark_scroll_flash(app);
                        return Update::one(self.win_dirty_rect(App::Editor));
                    }
                    return Update::none();
                }
                let vis = self.editor_visible();
                if self.editor.scroll_by(steps, vis) {
                    self.sync_editor_page_request();
                    self.mark_scroll_flash(app);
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
            App::Settings => {
                if settings_actions::settings_scroll_by(self, delta) {
                    self.mark_scroll_flash(app);
                    return Update::one(self.content_rect(app));
                }
            }
            App::Monitor if self.monitor.tab != MON_TAB_PERF => {
                let n = self.monitor_list_len();
                let max_rows = self.monitor_visible_rows();
                let max_scroll = n.saturating_sub(max_rows);
                let cur = self.monitor.scroll as i32;
                let next = (cur - delta.signum() * 2).clamp(0, max_scroll as i32) as u8;
                if next != self.monitor.scroll {
                    self.monitor.scroll = next;
                    self.mark_scroll_flash(app);
                    return Update::one(self.content_rect(app));
                }
            }
            App::Photos => {
                let body_h = self.photos_body_rect().h.0;
                if self.photos.show_strip && rect_contains(self.photos_strip_view_rect(), x, y) {
                    // host-ui 用 Slint `Flickable`：每格滚轮 60 逻辑像素，从当前
                    // （可能是上一段缓动进行中的）位置上量，180ms 缓出到夹紧后的目标。
                    let cur = self.photos_scroll();
                    let max = self.photos.max_scroll(body_h) as i32;
                    let next = (cur as i32
                        + delta.saturating_mul(crate::apps::photos::PHOTO_SCROLL_STEP))
                    .clamp(0, max) as u16;
                    if next != cur {
                        self.photos.strip_scroll = next;
                        self.photo_scroll_anim = self.now_ms.map(|t| PhotoScrollAnim {
                            start_ms: t,
                            from: cur,
                            to: next,
                        });
                        return Update::one(self.content_rect(app));
                    }
                } else if rect_contains(self.photos_preview_rect(), x, y) {
                    // 滚轮在预览区调节图片缩放：向上（负增量）放大、向下缩小，
                    // 每格 ×1.25 / ÷1.25，沿用工具栏与 +/- 键的 Q10 夹紧和 180ms 缓动。
                    let mut left = delta.unsigned_abs().min(32);
                    let mut upd = Update::none();
                    while left > 0 {
                        let act = if delta < 0 {
                            PhotoAction::ZoomIn
                        } else {
                            PhotoAction::ZoomOut
                        };
                        let u = self.photos_action(act);
                        if u.is_empty() {
                            break;
                        }
                        upd = u;
                        left -= 1;
                    }
                    if !upd.is_empty() {
                        return upd;
                    }
                }
            }
            #[cfg(feature = "store")]
            App::Store => {
                if self.store.wheel(self.content_rect(App::Store), -delta) {
                    return Update::one(self.content_rect(App::Store));
                }
            }
            #[cfg(feature = "calendar")]
            App::Calendar => {
                let dir: i8 = if delta > 0 { -1 } else { 1 };
                if self.calendar.wheel(dir) {
                    return Update::one(self.content_rect(App::Calendar));
                }
            }
            #[cfg(feature = "music")]
            App::Music => {
                let c = self.content_rect(App::Music);
                if self.music.wheel(c, -delta) {
                    return Update::one(c);
                }
            }
            #[cfg(feature = "security")]
            App::Security => {
                let c = self.content_rect(App::Security);
                if self.security.wheel(c, -delta) {
                    return Update::one(c);
                }
            }
            _ => {}
        }
        Update::none()
    }

    fn clear_pinyin_limit(&mut self) {
        if self.editor.notice == Some(PINYIN_FULL) {
            self.editor.notice = None;
        }
    }

    fn cancel_editor_ime(&mut self) -> bool {
        self.clear_pinyin_limit();
        self.ed_ime.cancel()
    }

    /// 写入方拒绝时保留原组合串和候选，允许更正、重试或取消。
    fn editor_ime_commit(&mut self, index: u8) {
        if index < self.ed_ime.cand_len {
            self.ed_ime.sel = index;
            let editor = &mut self.editor;
            if self.ed_ime.commit_with(|word| editor.commit_text(word)) {
                // 查找框提交后可能跳到视口外的匹配行，鼠标和键盘选词都要跟随。
                self.editor.ensure_cursor_visible(self.editor_visible());
            }
        }
    }

    fn editor_ime_key(&mut self, key: u8) -> bool {
        if self.settings_ui.input.keyboard_layout != 1
            || self.focused_app() != Some(App::Editor)
            || self.editor.is_paged()
            || self.ed_search_open || self.ed_menu_open >= 0 || self.ed_help_open
            || self.ctx.open || self.launcher_open || self.control_open
            || self.editor_cli_focused()
            || (self.ed_todo_focus && self.editor_ide_todo_visible())
        {
            return false;
        }
        if key.is_ascii_lowercase() || key == b'\'' {
            // 拼音缓冲已满时也消费字母，不能把溢出的字节直接送进正文。
            if !self.ed_ime.push_letter(key) {
                self.editor.notice = Some(PINYIN_FULL);
            }
        } else if self.ed_ime.state == aui_ime::State::Composing {
            match key {
                0x1B => { self.cancel_editor_ime(); }
                0x7F => {
                    self.ed_ime.backspace();
                    self.clear_pinyin_limit();
                }
                b' ' | b'1'..=b'5' => {
                    let index = if key == b' ' { self.ed_ime.sel } else { key - b'1' };
                    self.editor_ime_commit(index);
                    return true;
                }
                b'\r' | b'\n' => {
                    // 回车保留原拼音，未知词也有明确的直接输入路径。
                    if self.editor.commit_text(self.ed_ime.composing()) {
                        self.cancel_editor_ime();
                    }
                }
                // Tab、Ctrl 快捷键由原有路由处理；其他可打印键不穿透到正文。
                0x20..=0x7e => {}
                _ => return false,
            }
        } else {
            return false;
        }
        self.editor.ensure_cursor_visible(self.editor_visible());
        true
    }

    /// 键盘输入：可打印 ASCII、退格、回车、Esc。
    pub fn on_key(&mut self, key: u8) -> Update {
        if self.editor_ime_key(key) {
            return self.editor_dirty();
        }
        let cancelled = self.cancel_editor_ime();
        let mut u = self.dispatch_key(key);
        if cancelled {
            u.merge(self.editor_dirty());
        }
        u
    }

    fn dispatch_key(&mut self, key: u8) -> Update {
        if self.ed_menu_open >= 0 {
            if key == 0x1B {
                self.close_editor_menu();
                return Update::one(self.content_rect(App::Editor));
            }
            return Update::none();
        }
        if self.ed_help_open {
            if key == 0x1B {
                self.ed_help_open = false;
                return Update::one(self.content_rect(App::Editor));
            }
            return Update::none();
        }
        if key == 0x1B {
            if self.term_settings_open {
                self.term_settings_open = false;
                return Update::one(self.win_dirty_rect(App::Terminal));
            }
            #[cfg(feature = "store")]
            if self.focus == App::Store.index() as i8
                && self.store.search_focus()
                && self.store.blur_search()
            {
                return Update::one(self.content_rect(App::Store));
            }
            #[cfg(feature = "calendar")]
            if self.focus == App::Calendar.index() as i8 && self.calendar.key(0x1B) {
                return Update::one(self.content_rect(App::Calendar));
            }
            #[cfg(feature = "qalc")]
            if self.focus == App::Calculator.index() as i8 && self.calc.key(0x1B) {
                return Update::one(self.content_rect(App::Calculator));
            }
            #[cfg(feature = "music")]
            if self.focus == App::Music.index() as i8 && self.music.key(0x1B) {
                return Update::one(self.content_rect(App::Music));
            }
            #[cfg(feature = "security")]
            if self.focus == App::Security.index() as i8 && self.security.key(0x1B) {
                return Update::one(self.content_rect(App::Security));
            }
            if self.settings_ui.dd.open {
                self.settings_ui.dd.open = false;
                return Update::one(self.content_rect(App::Settings));
            }
            if self.files.menu_open || self.files.more_open {
                self.files.menu_open = false;
                self.files.more_open = false;
                return Update::one(self.content_rect(App::Files));
            }
            if self.monitor.cfg_dropdown_open() {
                self.monitor.close_cfg_dropdown();
                return Update::one(self.content_rect(App::Monitor));
            }
            if self.monitor.hist_window_open() {
                self.monitor.close_hist_window();
                return Update::one(self.content_rect(App::Monitor));
            }
            if self.monitor.detail_open() {
                self.monitor.close_detail();
                return Update::one(self.win_dirty_rect(App::Monitor));
            }
            if self.ctx.open {
                // 必须连同软阴影外扩一起重绘，否则 Esc 关闭菜单会留下阴影鬼影。
                let dirty = self.ctx_dirty_rect();
                if self.ctx.sub != 0 {
                    self.ctx.sub = 0;
                    let mut u = Update::one(dirty);
                    u.push(self.ctx_dirty_rect());
                    return u;
                }
                self.ctx.open = false;
                self.ctx.sub = 0;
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
            if self.focused_app() == Some(App::Settings)
                && self.settings_ui.inputs.active != crate::settings_input::INPUT_NONE
            {
                self.settings_ui.inputs.key(0x1B);
                return Update::one(self.win_rect(App::Settings));
            }
            if self.focused_app() == Some(App::Editor) && self.ed_search_open {
                self.close_editor_search();
                return Update::one(self.win_dirty_rect(App::Editor));
            }
            if self.focused_app() == Some(App::Editor)
                && self.editor_ide_todo_visible()
                && self.ed_todo_focus
            {
                if !self.ed_todo_prev_sel.is_empty() {
                    self.editor_todo_preview_clear_selection();
                    return Update::one(self.win_dirty_rect(App::Editor));
                }
                self.ed_cli_hidden = true;
                self.ed_todo_focus = false;
                return Update::one(self.win_dirty_rect(App::Editor));
            }
            if self.focused_app() == Some(App::Editor) && self.editor.find.open {
                self.editor.close_find();
                return Update::one(self.content_rect(App::Editor));
            }
            if self.focused_app() == Some(App::Editor) && self.ed_cli_focus {
                self.ed_cli_focus = false;
                return Update::one(self.content_rect(App::Editor));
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
            return self.files_nav_key(key);
        }
        let Some(app) = self.focused_app() else {
            return Update::none();
        };
        match app {
            App::Store => {
                #[cfg(feature = "store")]
                {
                    if self.store.key(key) {
                        return Update::one(self.content_rect(app));
                    }
                }
                let _ = key;
                Update::none()
            }
            App::Calendar => {
                #[cfg(feature = "calendar")]
                {
                    if self.calendar.key(key) {
                        return Update::one(self.content_rect(app));
                    }
                }
                let _ = key;
                Update::none()
            }
            App::Files => {
                if key == b'\t' {
                    return self.files_nav_key(key);
                }
                if self.files.key(key) {
                    Update::one(self.content_rect(app))
                } else {
                    Update::none()
                }
            }
            App::Terminal => {
                // 有选区时 Ctrl+C 是「复制」而不是给 shell 发 ^C；Ctrl+V 粘贴、Ctrl+A 全选。
                if key == 0x03 && self.term.has_selection() {
                    if self.term_copy() {
                        return Update::one(self.content_rect(app));
                    }
                    return Update::none();
                }
                if key == 0x16 {
                    return if self.term_paste() {
                        Update::one(self.content_rect(app))
                    } else {
                        Update::none()
                    };
                }
                if key == 0x01 {
                    return if self.term.select_all() {
                        Update::one(self.content_rect(app))
                    } else {
                        Update::none()
                    };
                }
                if self.term.key(key) {
                    Update::one(self.content_rect(app))
                } else {
                    Update::none()
                }
            }
            App::Editor => {
                self.editor.page_rows = self.editor_visible();
                // 搜索弹窗打开时键盘归弹窗：查询串输入 / 退格 / Enter 跳转。
                if self.ed_search_open {
                    return self.editor_search_key(key);
                }
                // 底部 TODO 面板持有焦点时：预览区 Ctrl+C 复制 / Ctrl+A 全选，
                // Enter 跳到选中条目，其他按键不误改正文。
                if self.ed_todo_focus && self.editor_ide_todo_visible() && !self.ed_cli_focus {
                    if key == 0x03 {
                        if self.editor_todo_preview_copy() {
                            return Update::one(self.win_dirty_rect(App::Editor));
                        }
                        return Update::none();
                    }
                    if key == 0x01 {
                        if self.editor_todo_preview_select_all() {
                            return Update::one(self.win_dirty_rect(App::Editor));
                        }
                        return Update::none();
                    }
                    if (key == 0x0D || key == 0x0A) && self.editor_todo_jump_selected() {
                        return Update::one(self.win_dirty_rect(App::Editor));
                    }
                    return Update::none();
                }
                // 内嵌 CLI 聚焦时键盘归它：命令输入/回显/历史都在编辑器自己的状态里，
                // 不经过系统 Terminal 窗口（`term` 保持不动）。
                if self.ed_cli_focus && self.editor_ide_terminal_visible() {
                    self.ed_cli_scroll = 0;
                    let changed = self.ed_cli.key(key);
                    if changed {
                        self.ed_cli_sel_all = false;
                        return Update::one(self.content_rect(app));
                    }
                    return Update::none();
                }
                if key == 0x0E {
                    return self.run_editor_menu_action(crate::editor_menu::EdMenuAction::NewTextFile);
                }
                if key == 0x0F {
                    return self.run_editor_menu_action(crate::editor_menu::EdMenuAction::OpenFile);
                }
                if key == 0x17 {
                    return self.run_editor_menu_action(crate::editor_menu::EdMenuAction::CloseEditor);
                }
                if key == 0x13 {
                    return self.run_editor_menu_action(crate::editor_menu::EdMenuAction::Save);
                }
                if self.editor.handle_byte(key) {
                    let vis = self.editor_visible();
                    self.editor.ensure_cursor_visible(vis);
                    self.sync_editor_page_request();
                    Update::one(self.content_rect(app))
                } else {
                    if self.editor.notice.is_some() {
                        Update::one(self.content_rect(app))
                    } else {
                        Update::none()
                    }
                }
            }
            App::Settings => {
                if self.settings_ui.inputs.key(key) {
                    Update::one(self.win_rect(App::Settings))
                } else {
                    self.access_key(key)
                }
            }
            App::Calculator => {
                #[cfg(feature = "qalc")]
                {
                    if self.calc.key(key) {
                        return Update::one(self.content_rect(app));
                    }
                }
                let _ = key;
                Update::none()
            }
            App::Music => {
                #[cfg(feature = "music")]
                {
                    if self.music.key(key) {
                        return Update::one(self.content_rect(app));
                    }
                }
                let _ = key;
                Update::none()
            }
            App::Photos => match key {
                b'+' | b'=' => self.photos_action(PhotoAction::ZoomIn),
                b'-' => self.photos_action(PhotoAction::ZoomOut),
                b'0' => self.photos_action(PhotoAction::Reset),
                b'r' | b'R' => self.photos_action(PhotoAction::Rotate),
                b'i' | b'I' => self.photos_action(PhotoAction::ToggleInfo),
                _ => Update::none(),
            },
            _ => Update::none(),
        }
    }

    /// 键盘扩展键（方向键 / Home / End / PageUp / PageDown / Delete，带 Shift/Ctrl 修饰位；
/// 编码见 `aui_editor::{UI_UP..UI_DELETE, UI_SHIFT, UI_CTRL}`）。编辑器聚焦时驱动光标，
/// 图片查看器聚焦时左右方向键切换上一张/下一张（host-ui photos-app.slint）。
    pub fn on_ui_key(&mut self, k: u8) -> Update {
        if self.ctx.open
            || self.launcher_open
            || self.control_open
            || self.ed_menu_open >= 0
            || self.ed_help_open
        {
            return Update::none();
        }
        let Some(app) = self.focused_app() else {
            return Update::none();
        };
        if app == App::Files {
            return self.files_nav_key(k);
        }
        if app == App::Settings {
            return self.access_key(k);
        }
        #[cfg(feature = "qalc")]
        if app == App::Calculator {
            if self.calc.handle_ui_key(k) {
                return Update::one(self.content_rect(App::Calculator));
            }
            return Update::none();
        }
        #[cfg(feature = "music")]
        if app == App::Music {
            let c = self.content_rect(App::Music);
            let code = k & !(aui_editor::UI_SHIFT | aui_editor::UI_CTRL);
            let changed = match code {
                aui_editor::UI_LEFT => self.music.seek_by(-5_000),
                aui_editor::UI_RIGHT => self.music.seek_by(5_000),
                aui_editor::UI_UP => self.music.volume_step(5),
                aui_editor::UI_DOWN => self.music.volume_step(-5),
                aui_editor::UI_PAGE_UP => self.music.scroll_by_pixels(c, -240),
                aui_editor::UI_PAGE_DOWN => self.music.scroll_by_pixels(c, 240),
                _ => false,
            };
            return if changed { Update::one(c) } else { Update::none() };
        }
        #[cfg(feature = "security")]
        if app == App::Security {
            let c = self.content_rect(App::Security);
            let code = k & !(aui_editor::UI_SHIFT | aui_editor::UI_CTRL);
            let delta: i32 = match code {
                aui_editor::UI_UP | aui_editor::UI_PAGE_UP => -1,
                aui_editor::UI_DOWN | aui_editor::UI_PAGE_DOWN => 1,
                _ => 0,
            };
            if delta != 0 && self.security.wheel(c, delta) {
                return Update::one(c);
            }
            return Update::none();
        }
        if app == App::Photos {
            let code = k & !(aui_editor::UI_SHIFT | aui_editor::UI_CTRL);
            return match code {
                aui_editor::UI_LEFT => self.photos_action(PhotoAction::Prev),
                aui_editor::UI_RIGHT => self.photos_action(PhotoAction::Next),
                _ => Update::none(),
            };
        }
        #[cfg(feature = "store")]
        if app == App::Store {
            let code = k & !(aui_editor::UI_SHIFT | aui_editor::UI_CTRL);
            let delta: i32 = match code {
                aui_editor::UI_UP => -60,
                aui_editor::UI_DOWN => 60,
                aui_editor::UI_PAGE_UP => -240,
                aui_editor::UI_PAGE_DOWN => 240,
                _ => 0,
            };
            if delta != 0 && self.store.scroll_by_pixels(self.content_rect(App::Store), delta) {
                return Update::one(self.content_rect(App::Store));
            }
            return Update::none();
        }
        #[cfg(feature = "calendar")]
        if app == App::Calendar {
            if self.calendar.handle_ui_key(k) {
                return Update::one(self.content_rect(App::Calendar));
            }
            return Update::none();
        }
        if app == App::Terminal {
            let code = k & !(aui_editor::UI_SHIFT | aui_editor::UI_CTRL);
            let vis = self.term_visible();
            let cols = self.term_cols();
            let changed = match code {
                aui_editor::UI_UP => self.term.history_up(),
                aui_editor::UI_DOWN => self.term.history_down(),
                aui_editor::UI_PAGE_UP => self.term.scroll_by(vis as i32, cols, vis),
                aui_editor::UI_PAGE_DOWN => self.term.scroll_by(-(vis as i32), cols, vis),
                _ => false,
            };
            return if changed {
                Update::one(self.content_rect(app))
            } else {
                Update::none()
            };
        }
        if app != App::Editor {
            return Update::none();
        }
        if self.ed_search_open {
            let code = k & !(aui_editor::UI_SHIFT | aui_editor::UI_CTRL);
            let step = self.editor_search_visible_rows().max(1) as i32;
            let changed = match code {
                aui_editor::UI_UP => self.editor_search_step(-1),
                aui_editor::UI_DOWN => self.editor_search_step(1),
                aui_editor::UI_PAGE_UP => self.editor_search_step(-step),
                aui_editor::UI_PAGE_DOWN => self.editor_search_step(step),
                _ => false,
            };
            return if changed {
                Update::one(self.win_dirty_rect(App::Editor))
            } else {
                Update::none()
            };
        }
        // 与字符键分派保持一致，预览区的 Delete 和 Ctrl+方向键不能改动正文。
        if self.ed_todo_focus && self.editor_ide_todo_visible() && !self.ed_cli_focus {
            return Update::none();
        }
        if self.ed_cli_focus && self.editor_ide_terminal_visible() {
            let code = k & !(aui_editor::UI_SHIFT | aui_editor::UI_CTRL);
            let changed = match code {
                aui_editor::UI_UP => self.ed_cli.history_up(),
                aui_editor::UI_DOWN => self.ed_cli.history_down(),
                _ => false,
            };
            return if changed {
                Update::one(self.content_rect(app))
            } else {
                Update::none()
            };
        }
        if self.ed_ime.state == aui_ime::State::Composing {
            match k {
                aui_editor::UI_LEFT | aui_editor::UI_UP => { self.ed_ime.prev_candidate(); }
                aui_editor::UI_RIGHT | aui_editor::UI_DOWN => { self.ed_ime.next_candidate(); }
                _ => {}
            }
            return self.editor_dirty();
        }
        self.editor.page_rows = self.editor_visible();
        if self.editor.handle_ui_key(k) {
            let vis = self.editor_visible();
            self.editor.ensure_cursor_visible(vis);
            self.sync_editor_page_request();
            Update::one(self.content_rect(app))
        } else {
            Update::none()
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
        let moved = core::mem::take(&mut self.window_moved);
        if next != self.uptime_secs {
            // 拖窗时只省掉未变的 HH:MM。玻璃会把时钟扩绘到整条任务栏，
            // 与窗口合并后可能触发整屏提交。小组件显示秒数，仍须每秒刷新。
            if !moved || next.map(|s| s / 60) != self.uptime_secs.map(|s| s / 60) {
                u.push(self.taskbar_time_rect());
            }
            self.uptime_secs = next;
            self.monitor.tick();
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
        // ADR-862：软件中心安装/更新进度每 80ms 推进一次（与 host-ui Store timer 一致）。
        #[cfg(feature = "store")]
        {
            let idx = App::Store.index();
            let visible = self.wins[idx].open && !self.wins[idx].minimized;
            if self.store.busy() || visible {
                match now_ms {
                    Some(now) => {
                        if now.saturating_sub(self.store_tick_ms) >= 80 {
                            self.store_tick_ms = now;
                            if self.store.tick() && visible {
                                u.push(self.content_rect(App::Store));
                            }
                        }
                    }
                    None => self.store_tick_ms = 0,
                }
            }
        }
        // ADR-871：音乐播放器在任一可见表面（窗口 / 最小化迷你卡片 / 桌面歌词）存在时按真实经过毫秒推进播放进度。
        #[cfg(feature = "music")]
        {
            let idx = App::Music.index();
            let win_visible = self.wins[idx].open && !self.wins[idx].minimized;
            let mini_visible = self.music_mini_visible();
            let lyrics_visible = self.music_desktop_lyrics_visible();
            if win_visible || mini_visible || lyrics_visible {
                match now_ms {
                    Some(now) => {
                        if self.music_tick_ms == 0 {
                            self.music_tick_ms = now;
                        } else {
                            let dt = now.saturating_sub(self.music_tick_ms).min(250) as u32;
                            self.music_tick_ms = now;
                            if dt > 0 && self.music.tick(dt) {
                                if win_visible {
                                    u.push(self.content_rect(App::Music));
                                }
                                if mini_visible {
                                    u.push(self.music_mini_dirty());
                                }
                                if lyrics_visible {
                                    u.push(self.music_desktop_lyrics_dirty());
                                }
                            }
                        }
                    }
                    None => self.music_tick_ms = 0,
                }
            } else {
                self.music_tick_ms = 0;
            }
        }
        // 软件中心可能在本拍完成安全中心的卸载/安装：同步关闭窗口或恢复可打开状态。
        #[cfg(feature = "security")]
        {
            let su = self.sync_security_install();
            if !su.is_empty() {
                u.merge(su);
            }
        }
        // ADR-881：安全中心在窗口可见时按真实经过毫秒推进扫描/更新进度。
        #[cfg(feature = "security")]
        {
            let idx = App::Security.index();
            let visible = self.wins[idx].open && !self.wins[idx].minimized;
            if visible {
                match now_ms {
                    Some(now) => {
                        if self.security_tick_ms == 0 {
                            self.security_tick_ms = now;
                        } else {
                            let dt = now.saturating_sub(self.security_tick_ms).min(250) as u32;
                            self.security_tick_ms = now;
                            if dt > 0 && self.security.tick(dt) {
                                u.push(self.content_rect(App::Security));
                            }
                        }
                    }
                    None => self.security_tick_ms = 0,
                }
            } else {
                self.security_tick_ms = 0;
            }
        }
        // 图片查看器尺寸缓动（180ms ease-out）：运行中每拍重绘内容区，结束再补一帧收尾。
        if self.photo_anim.is_some() {
            let pi = App::Photos.index();
            let visible = self.wins[pi].open && !self.wins[pi].minimized;
            let running = visible
                && match now_ms {
                    Some(now) => self.photo_anim.map_or(false, |pa| pa.anim.is_running(now)),
                    None => false,
                };
            if running {
                u.push(self.content_rect(App::Photos));
            } else {
                self.photo_anim = None;
                if visible {
                    u.push(self.content_rect(App::Photos));
                }
            }
        }
        // 图片查看器缩略图条滚轮缓动（host-ui Flickable 180ms）：与尺寸缓动同规则。
        if self.photo_scroll_anim.is_some() {
            let pi = App::Photos.index();
            let visible = self.wins[pi].open && !self.wins[pi].minimized;
            let running = visible
                && match now_ms {
                    Some(now) => self.photo_scroll_anim.map_or(false, |a| {
                        now >= a.start_ms && now - a.start_ms < PHOTOS_ANIM_MS
                    }),
                    None => false,
                };
            if running {
                u.push(self.content_rect(App::Photos));
            } else {
                self.photo_scroll_anim = None;
                if visible {
                    u.push(self.content_rect(App::Photos));
                }
            }
        }
        if let Some(now) = now_ms {
            if self.scroll_flash_until_ms != 0 && now >= self.scroll_flash_until_ms {
                self.scroll_flash_until_ms = 0;
                let idx = self.scroll_flash_app;
                self.scroll_flash_app = -1;
                if idx >= 0 && (idx as usize) < APP_COUNT {
                    u.push(self.content_rect(App::ALL[idx as usize]));
                }
            }
        }
        u
    }

    /// 对 `clip` 范围内的画面做一次完整重画（`target` 须是整屏尺寸）。
    pub fn render<T: PixelTarget>(&self, target: &mut T, clip: Rect) {
        self.hover_clickable.set(false);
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
        // 运行期卸载后的安全中心不再可打开：启动器入口或外部调用改开软件中心去安装。
        #[cfg(feature = "security")]
        if app == App::Security && !self.security_installed() {
            return self.open_app(App::Store);
        }
        #[cfg(feature = "music")]
        let old_music_mini = if app == App::Music && self.music_mini_visible() {
            Some(self.music_mini_dirty())
        } else {
            None
        };
        let mut u = Update::none();
        let old_focus = self.focus;
        if old_focus >= 0 && old_focus != app.index() as i8 {
            self.cancel_editor_ime();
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
        self.resize = -1;
        if self.launcher_open || self.control_open || self.ctx.open {
            self.close_popups();
            u.push(rect(0, 0, self.screen_w, self.screen_h));
        } else {
            u.push(self.win_dirty_rect(app));
            u.push(self.taskbar_rect());
            u.push(self.dock_rect());
        }
        #[cfg(feature = "music")]
        if let Some(r) = old_music_mini {
            u.push(r);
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
        self.cancel_editor_ime();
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
            #[cfg(feature = "music")]
            let old_mini = if app == App::Music {
                Some(self.music_mini_dirty())
            } else {
                None
            };
            self.wins[idx].minimized = false;
            let mut u = self.focus_app(app);
            #[cfg(feature = "music")]
            if let Some(r) = old_mini {
                u.push(r);
            }
            return u;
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
        if app == App::Editor {
            self.cancel_editor_ime();
        }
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
        if app == App::Editor {
            self.cancel_editor_ime();
        }
        let idx = app.index();
        if !self.wins[idx].open {
            return Update::none();
        }
        let old_rect = self.win_dirty_rect(app);
        #[cfg(feature = "music")]
        let old_music_lyrics = if app == App::Music && self.music.desktop_lyrics() {
            Some(self.music_desktop_lyrics_dirty())
        } else {
            None
        };
        #[cfg(feature = "music")]
        let old_music_mini = if app == App::Music && self.music_mini_visible() {
            Some(self.music_mini_dirty())
        } else {
            None
        };
        self.wins[idx].open = false;
        self.wins[idx].minimized = false;
        self.wins[idx].maximized = false;
        if app == App::Settings {
            self.access_focus = None;
        }
        if app == App::Terminal {
            self.term_settings_open = false;
        }
        #[cfg(feature = "music")]
        if app == App::Music {
            self.music.set_desktop_lyrics(false);
            self.music_overlay_drag = MusicOverlayDrag::None;
        }
        self.stack_remove(idx);
        let mut u = Update::none();
        u.push(old_rect);
        #[cfg(feature = "music")]
        if app == App::Music {
            if let Some(r) = old_music_lyrics {
                u.push(r);
            }
            if let Some(r) = old_music_mini {
                u.push(r);
            }
        }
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
        if self.resize == idx as i8 {
            self.resize = -1;
        }
        if self.last_title_click.map(|c| c.0 as usize) == Some(idx) {
            self.last_title_click = None;
        }
        #[cfg(feature = "music")]
        if app == App::Music && self.music_mini_visible() {
            // 最小化音乐窗口后立刻显示右下角迷你播放器卡片。
            u.push(self.music_mini_dirty());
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
        if app == App::Files {
            self.files.clamp_scroll(self.files_max_rows());
        }
        let new_rect = self.win_dirty_rect(app);
        let mut u = Update::none();
        u.push(old_rect);
        u.push(new_rect);
        u.push(self.taskbar_rect());
        u.push(self.dock_rect());
        u
    }

    fn window_click(&mut self, app: App, x: u16, y: u16) -> Update {
        self.ed_split = ED_SPLIT_NONE;
        let edges = self.win_resize_edges(app, x, y);
        if edges != 0 {
            let mut u = self.focus_app(app);
            self.drag = -1;
            self.last_title_click = None;
            self.resize = app.index() as i8;
            self.resize_edges = edges;
            self.resize_x = x;
            self.resize_y = y;
            self.resize_orig = self.win_rect(app);
            if app == App::Settings {
                let _ = crate::settings_dropdown::close(self);
                self.settings_ui.inputs.blur();
                u.push(self.content_rect(app));
            }
            u.push(self.win_dirty_rect(app));
            return u;
        }
        let wr = self.win_rect(app);
        // 窗口控制按钮优先：终端的三点已并入 tab 栏左端、落在内容矩形内，必须先判（ADR-827）。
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
        // 搜索弹窗模态：点编辑窗口内、弹窗外的顶栏控件/标题栏/正文，只收起弹窗并消费点击；
        // 窗口最小化/最大化/关闭按钮已在上面先行处理。
        if app == App::Editor && self.ed_search_open {
            let p = self.editor_search_popup_rect();
            let on_popup = p.w.0 > 0 && rect_contains(p, x, y);
            if !on_popup {
                self.last_title_click = None;
                let mut u = self.focus_app(app);
                self.close_editor_search();
                u.push(self.win_dirty_rect(app));
                return u;
            }
        }
        // 编辑器标题栏单行工具控件：与窗口三点同一行，先于标题栏拖拽命中。
        if app == App::Editor && self.editor_top_controls_visible() {
            if rect_contains(self.editor_project_pill_rect(), x, y) {
                self.last_title_click = None;
                let mut u = self.focus_app(app);
                u.merge(self.open_app(App::Files));
                return u;
            }
            if rect_contains(self.editor_run_pill_rect(), x, y) {
                self.last_title_click = None;
                let mut u = self.focus_app(app);
                self.ed_todo_focus = false;
                u.merge(self.focus_editor_cli());
                let cmd = self.editor_run_command();
                if !cmd.is_empty() && self.ed_cli.input_text().is_empty() {
                    self.ed_cli.paste(cmd);
                    self.editor.notice = Some("已为当前项目填入运行命令");
                }
                return u;
            }
            if rect_contains(self.editor_top_search_rect(), x, y) {
                self.last_title_click = None;
                let mut u = self.focus_app(app);
                if self.ed_search_open {
                    self.close_editor_search();
                } else {
                    self.open_editor_search();
                }
                u.push(self.win_dirty_rect(app));
                return u;
            }
            if rect_contains(self.editor_top_settings_rect(), x, y) {
                self.last_title_click = None;
                let mut u = self.focus_app(app);
                u.merge(self.open_app(App::Settings));
                return u;
            }
        }
        // 标题栏/顶栏可拖拽区域：终端无独立标题行，tab 栏空白处与标题栏等效，
        // 而 tab 本体 / × / + 可交互区留给 `term_app_click`（ADR-827）。
        // 编辑器同样无独立标题行：菜单栏空白处等效标题栏，菜单按钮交给 `editor_app_click`。
        let in_titlebar = if app == App::Terminal {
            let s = self.term_tab_strip_rect();
            y >= s.origin.y.0
                && y < s.origin.y.0.saturating_add(TERM_TAB_H)
                && !self.term_header_hit(x, y)
        } else if app == App::Editor {
            let mb = self.editor_menubar_rect();
            y >= mb.origin.y.0
                && y < mb.origin.y.0.saturating_add(crate::editor_menu::ED_MENUBAR_H)
                && self.editor_menu_button_at(x, y).is_none()
        } else {
            y < wr.origin.y.0.saturating_add(WINDOW_TITLEBAR_H)
        };
        if in_titlebar {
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
        } else if app == App::Terminal || app == App::Editor {
            self.last_title_click = None;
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

    fn open_target(&mut self, t: OpenTarget, slot: u8) -> Update {
        let app = match t {
            OpenTarget::Editor => App::Editor,
            OpenTarget::Photos => App::Photos,
            OpenTarget::Browser => App::Browser,
            OpenTarget::Terminal => App::Terminal,
        };
        if app == App::Editor {
            if let Some(req) = self.files.take_opened_request() {
                // 树、搜索和文件列表都要带上实际来源，不能用当前浏览目录猜测。
                self.ed_on_w = slot == FileDir::Usb.index();
                self.editor_save_req = None;
                self.ed_file.set(req.name(), req.docs, true);
                self.ed_lang = aui_editor::Lang::from_filename(req.name());
                self.ed_tab_pinned = false;
                self.ed_req = req;
                self.editor_open_req = Some(req);
            }
        }
        self.open_app(app)
    }

    /// 内核桌面循环取出待读取的真实文件请求（取走即清空）。
    pub fn take_editor_open_request(&mut self) -> Option<OpenFileRequest> {
        self.editor_open_req.take()
    }

    // ---- 终端 ↔ 内核 CLI（ADR-820）----

    /// 取走终端回车挂起的命令请求（内核桌面循环每拍轮询，取走即清空）。
    pub fn take_term_request(&mut self) -> Option<TermRequest> {
        self.term.take_request()
    }

    /// 内核把命令输出喂给终端滚动区（流式字节；换行/制表/UTF-8/折行在里面处理）。
    pub fn term_output(&mut self, bytes: &[u8]) {
        self.term.feed(bytes);
    }

    /// 内核命令输出结束：冲掉未换行的尾行，贴底显示，返回终端内容区脏矩形。
    pub fn term_finish(&mut self) -> Update {
        self.term.finish_output();
        self.term.reset_scroll();
        Update::one(self.content_rect(App::Terminal))
    }

    /// 无 UI CLI 的 `clear`：清空滚动区（提示符与输入行保留）。
    pub fn term_clear(&mut self) -> Update {
        self.term.clear();
        Update::one(self.content_rect(App::Terminal))
    }

    /// `cd` 成功后同步当前目录（提示符随目录变化）。
    pub fn term_set_cwd(&mut self, cwd: &str) -> Update {
        let _ = self.term.set_cwd(cwd);
        Update::one(self.content_rect(App::Terminal))
    }

    /// `exit`：还有多个 tab 时关闭当前 tab（切到相邻 tab），只剩一个 tab 时关闭终端窗口。
    pub fn term_close_window(&mut self) -> Update {
        if self.term.tab_count() > 1 {
            let a = self.term.active_tab();
            self.term.close_tab(a);
            Update::one(self.content_rect(App::Terminal))
        } else {
            self.close_app(App::Terminal)
        }
    }

    // ---- 编辑器内嵌 CLI ↔ 内核命令执行（独立于系统终端）----

    /// 取走内嵌 CLI 回车挂起的命令请求（内核桌面循环每拍轮询）。
    pub fn take_editor_cli_request(&mut self) -> Option<TermRequest> {
        self.ed_cli.take_request()
    }

    /// 内核把命令输出喂给内嵌 CLI 回滚区（流式字节）。
    pub fn editor_cli_output(&mut self, bytes: &[u8]) {
        self.ed_cli_scroll = 0;
        self.ed_cli.feed(bytes);
    }

    fn editor_cli_dirty(&self) -> Update {
        let e = &self.wins[App::Editor.index()];
        if e.open && !e.minimized && !self.ed_cli_hidden {
            Update::one(self.win_dirty_rect(App::Editor))
        } else {
            Update::none()
        }
    }

    /// 内嵌命令输出结束：补尾行换行并重绘编辑器 Terminal 面板。
    pub fn editor_cli_finish(&mut self) -> Update {
        self.ed_cli_scroll = 0;
        self.ed_cli.finish_output();
        self.editor_cli_dirty()
    }

    /// 内嵌 CLI 的 `clear`：清空自己的回滚区。
    pub fn editor_cli_clear(&mut self) -> Update {
        self.ed_cli_scroll = 0;
        self.ed_cli.clear();
        self.editor_cli_dirty()
    }

    /// 内嵌 CLI 的 `cd` 成功：同步自己的 cwd，提示符随目录变化。
    pub fn editor_cli_set_cwd(&mut self, cwd: &str) -> Update {
        self.ed_cli.set_cwd(cwd);
        self.editor_cli_dirty()
    }

    /// 内嵌 CLI 的 `exit`：退出输入焦点，保留面板与回滚输出。
    pub fn editor_cli_exit(&mut self) -> Update {
        self.ed_cli_focus = false;
        self.editor_cli_dirty()
    }

    /// 内核交付完整小文件。根卷保持只读，/w 文件也只允许另存副本。
    pub fn apply_editor_file(&mut self, req: OpenFileRequest, contents: &str) -> Update {
        self.cancel_editor_ime();
        self.ed_on_w &= self.ed_req == req && !req.docs;
        self.ed_file.set(req.name(), req.docs, !self.ed_on_w);
        self.ed_lang = aui_editor::Lang::from_filename(req.name());
        self.ed_req = req;
        self.editor.load_text(contents);
        self.editor.page_rows = self.editor_visible();
        self.editor.notice = Some(if self.ed_on_w {
            "保存将新建副本"
        } else {
            "只读卷：修改不会写回根卷"
        });
        self.editor_drag = false;
        self.editor_todo_preview_clear_selection();
        self.editor_open_req = None;
        self.editor_page_req = None;
        self.editor_dirty()
    }

    /// 内核把大文件首页窗口交给编辑器（只读分页模式）。
    #[allow(clippy::too_many_arguments)]
    pub fn apply_editor_paged_first(
        &mut self,
        req: OpenFileRequest,
        contents: &str,
        base: u32,
        line_base: u32,
        lines_known: bool,
        size: u32,
        at_eof: bool,
    ) -> Update {
        self.ed_file.set(req.name(), req.docs, true);
        self.ed_lang = aui_editor::Lang::from_filename(req.name());
        self.ed_req = req;
        self.cancel_editor_ime();
        self.editor
            .load_paged_window(contents, base, line_base, lines_known, size, at_eof);
        self.editor.page_rows = self.editor_visible();
        self.editor_drag = false;
        self.editor_open_req = None;
        self.editor_page_req = None;
        self.editor_dirty()
    }

    /// 内核把大文件下一页窗口交给编辑器。
    #[allow(clippy::too_many_arguments)]
    pub fn apply_editor_paged_page(
        &mut self,
        back: bool,
        scroll_to_end: bool,
        contents: &str,
        base: u32,
        line_base: u32,
        lines_known: bool,
        size: u32,
        at_eof: bool,
    ) -> Update {
        self.editor.apply_paged_window(
            contents,
            base,
            line_base,
            lines_known,
            size,
            at_eof,
            back,
            scroll_to_end,
        );
        self.editor.page_rows = self.editor_visible();
        self.editor_page_req = None;
        self.editor_dirty()
    }

    /// 大文件分页读取失败：保留当前窗口并显示提示。
    pub fn note_editor_page_failure(&mut self, notice: &'static str) -> Update {
        self.editor.notice = Some(notice);
        self.editor_page_req = None;
        self.editor_dirty()
    }

    /// 内核桌面循环取出大文件下一页请求（取走即清空）。
    pub fn take_editor_page_request(&mut self) -> Option<EditorPageRequest> {
        self.editor_page_req.take()
    }

    /// 把编辑器挂起的翻页请求转成桌面→内核请求（文件信息取当前 `ed_req`）。
    fn sync_editor_page_request(&mut self) {
        if let Some(p) = self.editor.take_paged_request() {
            self.editor_page_req = Some(EditorPageRequest {
                file: self.ed_req,
                offset: p.offset,
                line_base: p.line_base,
                lines_known: p.lines_known,
                back: p.back,
                align_start: p.align_start,
                scroll_to_end: p.scroll_to_end,
            });
        }
    }

    /// 内核打开文件失败（不存在 / 过大 / 非 UTF-8 / 读盘错误）。
    pub fn fail_editor_file(&mut self, req: OpenFileRequest, notice: &'static str) -> Update {
        self.cancel_editor_ime();
        self.ed_file.set(req.name(), req.docs, true);
        self.ed_lang = aui_editor::Lang::Plain;
        self.ed_req = req;
        self.editor.load_text("");
        self.editor.page_rows = self.editor_visible();
        self.editor.notice = Some(notice);
        self.editor_drag = false;
        self.editor_todo_preview_clear_selection();
        self.editor_open_req = None;
        self.editor_page_req = None;
        self.editor_dirty()
    }

    fn editor_dirty(&self) -> Update {
        let idx = App::Editor.index();
        if self.wins[idx].open && !self.wins[idx].minimized {
            Update::one(self.win_dirty_rect(App::Editor))
        } else {
            Update::none()
        }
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
                    return self.open_target(t, self.files.cur_slot());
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
                        } else if self.files.writable_text_only() {
                            // 可写卷（/w）只支持 8.3 文本文件：工具栏「新建」
                            // 直接新建文本文档，避免落到只读根卷语义的 mkdir。
                            self.files.new_text();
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
        if self.files_scroll_at(x, y).is_some() {
            return Update::none();
        }
        let max_rows = self.files_max_rows();
        let scroll = self.files.scroll as usize;
        let visible = self.files.visible_len();
        let mut row = 0usize;
        while row < max_rows && scroll + row < visible {
            let rr = self.files_row_rect(row);
            if rect_contains(rr, x, y) {
                if !self.files_list_active() {
                    return Update::none();
                }
                let model_row = scroll + row;
                if self.files.show_checkboxes && x < rr.origin.x.0 + files_navigation::CHECK_WIDTH {
                    self.files.toggle_row(model_row);
                    return Update::one(c);
                }
                return self.files_click_row(model_row);
            }
            row += 1;
        }
        self.files.clear_selection();
        Update::one(c)
    }

    fn clamp_monitor_scroll(&mut self) {
        let m = self.monitor_scroll_max().min(u8::MAX as usize) as u8;
        if self.monitor.scroll > m {
            self.monitor.scroll = m;
        }
    }

    fn monitor_app_click(&mut self, x: u16, y: u16) -> Update {
        let c = self.content_rect(App::Monitor);
        // ADR-855：组件 / 设置页下拉浮层优先于下方卡片行命中；点触发胶囊收起，点外部只收起。
        if matches!(
            self.monitor.tab,
            MON_TAB_COMPONENTS | MON_TAB_SETTINGS
        ) && self.monitor.cfg_dropdown_open()
        {
            let is_set = self.monitor.tab == MON_TAB_SETTINGS;
            let cat = if is_set {
                self.monitor.set_cat() as usize
            } else {
                self.monitor.comp_cat() as usize
            };
            let ridx = self.monitor.cfg_dropdown_row();
            if let Some(opt) = self.monitor_cfg_dd_item_at(x, y) {
                let ok = if is_set {
                    self.monitor.pick_set_option(ridx, opt)
                } else {
                    self.monitor.pick_comp_option(ridx, opt)
                };
                if ok {
                    return Update::one(c);
                }
            }
            if let Some(sel) = self.monitor_cfg_select_rect(is_set, cat, ridx) {
                if rect_contains(sel, x, y) {
                    let ok = if is_set {
                        self.monitor.click_set_row(ridx)
                    } else {
                        self.monitor.click_comp_row(ridx)
                    };
                    if ok {
                        return Update::one(c);
                    }
                }
            }
            let mut on_tab = false;
            let mut ti = 0usize;
            while ti < MON_TAB_COUNT {
                if rect_contains(self.monitor_tab_rect(ti), x, y) {
                    on_tab = true;
                    break;
                }
                ti += 1;
            }
            let nav_n = if is_set { SET_CAT_COUNT } else { COMP_CAT_COUNT };
            let mut nav_idx = None;
            let mut ni = 0usize;
            while !on_tab && ni < nav_n {
                if rect_contains(self.monitor_cfg_nav_item_rect(ni), x, y) {
                    nav_idx = Some(ni);
                    break;
                }
                ni += 1;
            }
            self.monitor.close_cfg_dropdown();
            // 点导航项：收起菜单并切到该分类（含原分类，不能因状态未变而漏重绘）。
            if let Some(ni) = nav_idx {
                if is_set {
                    self.monitor.set_set_cat(ni);
                } else {
                    self.monitor.set_comp_cat(ni);
                }
                return Update::one(c);
            }
            // 点页签交给下面的页签命中处理；点其它位置只收起并消费本次点击。
            if !on_tab {
                return Update::one(c);
            }
        }
        // ADR-848：历史页时间窗口下拉是浮层，优先于下方卡片/行命中。
        if self.monitor.tab == MON_TAB_HIST && !self.monitor.hist30_on() {
            let wb = self.monitor_hist_window_btn_rect();
            if self.monitor.hist_window_open() {
                if let Some(i) = self.monitor_hist_window_item_at(x, y) {
                    self.monitor.set_hist_window(i);
                    return Update::one(c);
                }
                if rect_contains(wb, x, y) {
                    self.monitor.toggle_hist_window();
                    return Update::one(c);
                }
                let mut pass = rect_contains(self.monitor_hist_range_rect(0), x, y)
                    || rect_contains(self.monitor_hist_range_rect(1), x, y);
                let mut ti = 0usize;
                while !pass && ti < MON_TAB_COUNT {
                    if rect_contains(self.monitor_tab_rect(ti), x, y) {
                        pass = true;
                        break;
                    }
                    ti += 1;
                }
                self.monitor.close_hist_window();
                if !pass {
                    return Update::one(c);
                }
            } else if rect_contains(wb, x, y) {
                self.monitor.toggle_hist_window();
                return Update::one(c);
            }
        }
        let mut t = 0usize;
        while t < MON_TAB_COUNT {
            if rect_contains(self.monitor_tab_rect(t), x, y) {
                self.monitor.close_hist_window();
                self.monitor.set_tab(t as u8);
                self.clamp_monitor_scroll();
                return Update::one(c);
            }
            t += 1;
        }
        let max_rows = self.monitor_visible_rows();
        let scroll = self.monitor.scroll as usize;
        match self.monitor.tab {
            MON_TAB_PROCS => {
                if self.monitor_wide() {
                    let mut g = 0usize;
                    while g < 5 {
                        if rect_contains(self.monitor_proc_gauge_rect(g), x, y) {
                            if self.monitor.open_perf_from_gauge(g) {
                                self.clamp_monitor_scroll();
                                return Update::one(c);
                            }
                            return Update::none();
                        }
                        g += 1;
                    }
                }
                let nh = if self.monitor_wide() { 11 } else { 6 };
                let pid_col = self.monitor_proc_pid_col();
                let mut h = 0usize;
                while h < nh {
                    if rect_contains(self.monitor_head_rect(h), x, y) {
                        let key = match h {
                            0 => Some(MON_SORT_NAME),
                            1 => Some(MON_SORT_CPU),
                            2 => Some(MON_SORT_MEM),
                            k if k == pid_col => Some(MON_SORT_PID),
                            // 磁盘读/写 / I/O / GPU / 网络 / 线程 / 状态列不提供排序。
                            _ => None,
                        };
                        if let Some(k) = key {
                            self.monitor.set_sort(k);
                            return Update::one(c);
                        }
                        return Update::none();
                    }
                    h += 1;
                }
                let n = self.monitor.row_count() as usize;
                let mut row = 0usize;
                while row < max_rows && scroll + row < n {
                    if rect_contains(self.monitor_row_rect(row), x, y) {
                        let depth = self.monitor.row_depth(scroll + row);
                        // ADR-832：有子节点的行先看折叠箭头热区，其余区域是选中。
                        if self.monitor.row_has_children(scroll + row)
                            && rect_contains(self.monitor_proc_arrow_rect(row, depth), x, y)
                        {
                            if self.monitor.click_row_arrow(scroll + row) {
                                self.clamp_monitor_scroll();
                            }
                            return Update::one(c);
                        }
                        self.monitor.click_row(scroll + row);
                        return Update::one(c);
                    }
                    row += 1;
                }
                if rect_contains(self.monitor_proc_btn_rect(0), x, y) {
                    self.monitor.toggle_tree();
                    self.clamp_monitor_scroll();
                    return Update::one(c);
                }
                if rect_contains(self.monitor_proc_btn_rect(1), x, y) {
                    self.monitor.cycle_priority_selected();
                    return Update::one(c);
                }
                if rect_contains(self.monitor_proc_btn_rect(2), x, y) {
                    self.monitor.cycle_affinity_selected();
                    return Update::one(c);
                }
                if rect_contains(self.monitor_end_btn_rect(), x, y) {
                    // ADR-829：live 模式把「结束任务」请求交给内核（主循环消费）；演示模式就地删行。
                    if let Some(action) = self.monitor.request_end_selected() {
                        self.monitor_action = Some(action);
                    }
                    return Update::one(c);
                }
            }
            MON_TAB_PERF => {
                if self.monitor_wide() {
                    let vr = self.monitor_perf_view_rect();
                    if rect_contains(vr, x, y) {
                        let view = if x >= vr.origin.x.0 + vr.w.0 / 2 { 1 } else { 0 };
                        if self.monitor.set_perf_view(view) {
                            return Update::one(c);
                        }
                        return Update::none();
                    }
                    let n = self.monitor.perf_device_count();
                    let mut k = 0usize;
                    while k < n {
                        if rect_contains(self.monitor_perf_dev_rect(k), x, y) {
                            if self.monitor.click_perf_device(k) {
                                return Update::one(c);
                            }
                            return Update::none();
                        }
                        k += 1;
                    }
                }
            }
            MON_TAB_SERVICES => {
                let n = self.monitor.service_count();
                let mut row = 0usize;
                while row < max_rows && scroll + row < n {
                    if rect_contains(self.monitor_row_rect(row), x, y) {
                        self.monitor.click_service_row(scroll + row);
                        return Update::one(c);
                    }
                    row += 1;
                }
                if rect_contains(self.monitor_foot_btn_rect(), x, y) {
                    self.monitor.toggle_service_selected();
                    return Update::one(c);
                }
            }
            MON_TAB_STARTUP => {
                let n = self.monitor.startup_count();
                let mut row = 0usize;
                while row < max_rows && scroll + row < n {
                    if rect_contains(self.monitor_row_rect(row), x, y) {
                        self.monitor.click_startup_row(scroll + row);
                        return Update::one(c);
                    }
                    row += 1;
                }
                if rect_contains(self.monitor_foot_btn_rect(), x, y) {
                    self.monitor.toggle_startup_selected();
                    return Update::one(c);
                }
            }
            MON_TAB_CONNS => {
                let n = self.monitor.conn_visible_count();
                let mut row = 0usize;
                while row < max_rows && scroll + row < n {
                    if rect_contains(self.monitor_row_rect(row), x, y) {
                        self.monitor.click_conn_row(scroll + row);
                        return Update::one(c);
                    }
                    row += 1;
                }
                if rect_contains(self.monitor_foot_btn_rect(), x, y) {
                    if self.monitor.disconnect_selected() {
                        self.clamp_monitor_scroll();
                    }
                    return Update::one(c);
                }
            }
            MON_TAB_HIST => {
                if rect_contains(self.monitor_hist_range_rect(0), x, y) {
                    self.monitor.set_hist30(false);
                    self.clamp_monitor_scroll();
                    return Update::one(c);
                }
                if rect_contains(self.monitor_hist_range_rect(1), x, y) {
                    self.monitor.set_hist30(true);
                    self.clamp_monitor_scroll();
                    return Update::one(c);
                }
            }
            MON_TAB_COMPONENTS => {
                let mut i = 0usize;
                while i < COMP_CAT_COUNT {
                    if rect_contains(self.monitor_cfg_nav_item_rect(i), x, y) {
                        if self.monitor.set_comp_cat(i) {
                            return Update::one(c);
                        }
                        return Update::none();
                    }
                    i += 1;
                }
                let cat = self.monitor.comp_cat() as usize;
                let rows = COMP_CATS[cat].rows;
                if cat == 1 && rows.len() > 1 && rows[1].kind == CFG_CHECKS {
                    let mut k = 0usize;
                    while k < 6 {
                        if rect_contains(self.monitor_comp_check_rect(k), x, y) {
                            self.monitor.click_comp_check(k);
                            return Update::one(c);
                        }
                        k += 1;
                    }
                }
                let mut row = 0usize;
                while row < rows.len() {
                    if rect_contains(self.monitor_cfg_row_rect(false, cat, row), x, y) {
                        // ADR-859：CFG_CYCLE 行只允许点右侧下拉胶囊展开，点左侧标题/整行不弹菜单。
                        if let Some(sel) = self.monitor_cfg_select_rect(false, cat, row) {
                            if !rect_contains(sel, x, y) {
                                return Update::none();
                            }
                        }
                        if self.monitor.click_comp_row(row) {
                            return Update::one(c);
                        }
                        return Update::none();
                    }
                    row += 1;
                }
            }
            MON_TAB_SETTINGS => {
                let mut i = 0usize;
                while i < SET_CAT_COUNT {
                    if rect_contains(self.monitor_cfg_nav_item_rect(i), x, y) {
                        if self.monitor.set_set_cat(i) {
                            return Update::one(c);
                        }
                        return Update::none();
                    }
                    i += 1;
                }
                let cat = self.monitor.set_cat() as usize;
                let rows = SET_CATS[cat].rows;
                let mut row = 0usize;
                while row < rows.len() {
                    if rect_contains(self.monitor_cfg_row_rect(true, cat, row), x, y) {
                        // ADR-859：同组件页，只有右侧下拉胶囊可展开选项菜单。
                        if let Some(sel) = self.monitor_cfg_select_rect(true, cat, row) {
                            if !rect_contains(sel, x, y) {
                                return Update::none();
                            }
                        }
                        if self.monitor.click_set_row(row) {
                            return Update::one(c);
                        }
                        return Update::none();
                    }
                    row += 1;
                }
            }
            _ => {}
        }
        Update::none()
    }

    fn app_click(&mut self, app: App, x: u16, y: u16) -> Update {
        match app {
            App::Store => self.store_app_click(x, y),
            App::Calendar => self.calendar_app_click(x, y),
            App::Files => self.files_app_click(x, y),
            App::Editor => self.editor_app_click(x, y),
            App::Monitor => self.monitor_app_click(x, y),
            App::Settings => self.settings_click(x, y),
            App::Calculator => self.calc_app_click(x, y),
            App::Music => self.music_app_click(x, y),
            App::Security => self.security_app_click(x, y),
            App::Photos => self.photos_app_click(x, y),
            App::Terminal => self.term_app_click(x, y),
            _ => Update::none(),
        }
    }

    /// 软件中心正文点击（ADR-862）：点击命中交给独立 crate 的 `Store::click`。
/// 安全中心当前是否已安装：接入 `aui-store` 时读软件中心运行期状态，
    /// 未接入软件中心时视为恒可用。
    #[cfg(feature = "security")]
    fn security_installed(&self) -> bool {
        #[cfg(feature = "store")]
        {
            self.store.is_installed(SECURITY_APP_NAME)
        }
        #[cfg(not(feature = "store"))]
        {
            true
        }
    }

/// 同步软件中心对安全中心的卸载/重装：由已安装变为未安装时关闭安全中心窗口
    /// 并清空其全部会话状态（下次重装后打开是全新初始状态）；安装完成只恢复可打开。
    #[cfg(feature = "security")]
    fn sync_security_install(&mut self) -> Update {
        let installed = self.security_installed();
        if installed == self.security_present {
            return Update::none();
        }
        self.security_present = installed;
        if installed {
            return Update::none();
        }
        let u = self.close_app(App::Security);
        self.security = aui_security::Security::new();
        self.security_tick_ms = self.now_ms.unwrap_or(0);
        u
    }

/// 安全中心正文点击（ADR-881）：命中交给独立 crate `aui-security` 的 `Security::click`。
    #[cfg(feature = "security")]
    fn security_app_click(&mut self, x: u16, y: u16) -> Update {
        let c = self.content_rect(App::Security);
        if self.security.click(c, x, y) {
            return Update::one(c);
        }
        Update::none()
    }

#[cfg(not(feature = "security"))]
    fn security_app_click(&mut self, x: u16, y: u16) -> Update {
        let _ = (x, y);
        Update::none()
    }

    #[cfg(feature = "store")]
    fn store_app_click(&mut self, x: u16, y: u16) -> Update {
        let c = self.content_rect(App::Store);
        let was_busy = self.store.busy();
        if self.store.click(c, x, y) {
            if self.store.busy() && !was_busy {
                self.store_tick_ms = self.now_ms.unwrap_or(0);
            }
            let mut u = Update::one(c);
            // 点击「卸载」可能让安全中心立即变为未安装：同一次点击内关闭窗口并清空状态。
            #[cfg(feature = "security")]
            u.merge(self.sync_security_install());
            return u;
        }
        Update::none()
    }

    #[cfg(not(feature = "store"))]
    fn store_app_click(&mut self, x: u16, y: u16) -> Update {
        let _ = (x, y);
        Update::none()
    }

    /// 日历正文点击（ADR-863）：命中交给独立 crate 的 `Calendar::click`。
    #[cfg(feature = "calendar")]
    fn calendar_app_click(&mut self, x: u16, y: u16) -> Update {
        let c = self.content_rect(App::Calendar);
        if self.calendar.click(c, x, y) {
            return Update::one(c);
        }
        Update::none()
    }

    #[cfg(not(feature = "calendar"))]
    fn calendar_app_click(&mut self, x: u16, y: u16) -> Update {
        let _ = (x, y);
        Update::none()
    }

    /// 终端内容区点击（ADR-821）：先命中各 tab 的关闭 `×`（最后一个 tab 关掉即关窗），
    /// 再命中 tab 标签切换，最后 `+` 新建 tab。
    /// 终端设置弹窗点击：关闭按钮收起弹窗；点主题卡片切换终端背景并立即重绘；
    /// 点弹窗内空白消费事件；点弹窗外（仍在本窗口内容区）关闭弹窗。
    fn term_settings_click(&mut self, x: u16, y: u16) -> Update {
        let dirty = self.win_dirty_rect(App::Terminal);
        if rect_contains(self.term_settings_close_rect(), x, y) {
            self.term_settings_open = false;
            return Update::one(dirty);
        }
        let mut i = 0usize;
        while i < TERM_THEME_LABELS.len() {
            if rect_contains(self.term_settings_opt_rect(i), x, y) {
                self.term_theme = i as u8;
                return Update::one(dirty);
            }
            i += 1;
        }
        if rect_contains(self.term_settings_rect(), x, y) {
            return Update::none();
        }
        self.term_settings_open = false;
        Update::one(dirty)
    }

    fn term_app_click(&mut self, x: u16, y: u16) -> Update {
        let dirty = self.content_rect(App::Terminal);
        if self.term_settings_open {
            return self.term_settings_click(x, y);
        }
        let n = self.term.tab_count();
        let mut i = 0usize;
        while i < n {
            if rect_contains(self.term_tab_close_rect(i), x, y) {
                if n == 1 {
                    return self.close_app(App::Terminal);
                }
                return if self.term.close_tab(i) {
                    Update::one(dirty)
                } else {
                    Update::none()
                };
            }
            i += 1;
        }
        let mut i = 0usize;
        while i < n {
            if rect_contains(self.term_tab_rect(i), x, y) {
                return if self.term.switch_tab(i) {
                    Update::one(dirty)
                } else {
                    Update::none()
                };
            }
            i += 1;
        }
        if rect_contains(self.term_new_tab_rect(), x, y) && self.term.new_tab() {
            return Update::one(dirty);
        }
        // 正文区：按下左键开始一次拖选（单击即取消旧选区；拖到哪选到哪）。
        if rect_contains(self.term_lines_area(), x, y) {
            if let Some(p) = self.term_pos_at(x, y) {
                self.term.select_start(p);
                self.term_drag = true;
                return Update::one(dirty);
            }
        }
        // 点 tab 栏空白等其他位置：取消选区。
        if self.term.clear_selection() {
            return Update::one(dirty);
        }
        Update::none()
    }

    /// 关闭编辑器顶部菜单与子菜单（重绘由调用方负责）。
    fn close_editor_menu(&mut self) {
        self.ed_menu_open = -1;
        self.ed_sub_open = false;
        self.ed_sub_theme = false;
    }

    /// 编辑器顶部菜单展开后的点击：菜单栏切换 / 子菜单选择 / 下拉项执行 / 点外关闭。
    fn editor_menu_click(&mut self, x: u16, y: u16) -> Update {
        let dirty = self.content_rect(App::Editor);
        if let Some(bi) = self.editor_menu_button_at(x, y) {
            if self.ed_menu_open == bi as i8 {
                self.close_editor_menu();
            } else {
                self.ed_menu_open = bi as i8;
                self.ed_sub_open = false;
            }
            return Update::one(dirty);
        }
        if self.ed_sub_open {
            let sm = self.editor_submenu_rect();
            if rect_contains(sm, x, y) {
                if let Some(li) = self.editor_submenu_item_at(x, y) {
                    if self.ed_sub_theme {
                        self.ed_dark = li == 1;
                    } else if let Some(lang) = crate::editor_menu::ED_LANGS.get(li) {
                        self.ed_lang = *lang;
                    }
                    self.close_editor_menu();
                }
                return Update::one(dirty);
            }
        }
        if self.ed_menu_open < 0 {
            return Update::one(dirty);
        }
        let m = (self.ed_menu_open as usize).min(crate::editor_menu::ED_MENU_COUNT - 1);
        let pop = self.editor_menu_popup_rect(m);
        if rect_contains(pop, x, y) {
            if let Some((mi, idx)) = self.editor_menu_entry_at(x, y) {
                match crate::editor_menu::ED_MENUS[mi][idx] {
                    crate::editor_menu::EdMenuEntry::Sep => {}
                    crate::editor_menu::EdMenuEntry::Sub(kind, _) => {
                        self.ed_sub_open = true;
                        self.ed_sub_theme = kind == crate::editor_menu::EdSubmenu::Theme;
                    }
                    crate::editor_menu::EdMenuEntry::Item(action, _, _)
                    | crate::editor_menu::EdMenuEntry::Check(action, _, _) => {
                        if !self.editor_menu_item_enabled(action) {
                            return Update::one(dirty);
                        }
                        self.close_editor_menu();
                        let mut u = Update::one(dirty);
                        let act = self.run_editor_menu_action(action);
                        u.merge(act);
                        return u;
                    }
                }
            }
            return Update::one(dirty);
        }
        // 菜单外任意位置：只关闭菜单并消费本次点击。
        self.close_editor_menu();
        Update::one(dirty)
    }

    /// 执行编辑器顶部菜单动作。
    fn run_editor_menu_action(&mut self, action: crate::editor_menu::EdMenuAction) -> Update {
        use crate::editor_menu::EdMenuAction as A;
        if !self.editor_menu_item_enabled(action) {
            return Update::none();
        }
        let c = self.content_rect(App::Editor);
        match action {
            A::NewTextFile => {
                self.cancel_editor_ime();
                self.ed_on_w = false;
                self.editor_open_req = None;
                self.editor_save_req = None;
                self.ed_file.set("未命名.txt", false, false);
                self.ed_lang = aui_editor::Lang::Plain;
                self.ed_tab_pinned = false;
                self.editor.load_text("");
                self.editor_page_req = None;
                self.editor_todo_preview_clear_selection();
                self.editor.notice = Some("已新建文本文件");
                self.editor.page_rows = self.editor_visible();
                Update::one(c)
            }
            A::OpenFile => self.open_app(App::Files),
            A::Save => {
                self.request_editor_save();
                Update::one(c)
            }
            A::CloseEditor => self.close_app(App::Editor),
            A::ToggleLineNumbers => {
                self.ed_show_lines = !self.ed_show_lines;
                let vis = self.editor_visible();
                self.editor.page_rows = vis;
                self.editor.clamp_scroll(vis);
                Update::one(c)
            }
            A::ToggleIndentGuides => {
                self.ed_show_indent = !self.ed_show_indent;
                Update::one(c)
            }
            A::ToggleProjectPanel => {
                self.ed_project_hidden = !self.ed_project_hidden;
                self.ed_split = ED_SPLIT_NONE;
                Update::one(c)
            }
            A::ToggleMavenPanel => {
                self.ed_right_hidden = !self.ed_right_hidden;
                self.ed_split = ED_SPLIT_NONE;
                Update::one(c)
            }
            A::ToggleMaximize => self.toggle_maximize(App::Editor),
            A::OpenTerminal => self.focus_editor_cli(),
            A::ClearTerminal => {
                self.ed_cli_scroll = 0;
                self.ed_cli.clear();
                self.focus_editor_cli()
            }
            A::CloseTerminal => {
                self.ed_cli_focus = false;
                self.ed_cli_hidden = true;
                Update::one(self.win_dirty_rect(App::Editor))
            }
            A::ShowShortcuts => {
                self.ed_help_open = true;
                Update::one(c)
            }
            A::AboutEditor => self.open_app(App::About),
            _ => {
                let paged = self.editor.is_paged();
                let changed = match action {
                    A::Undo => self.editor.undo(),
                    A::Redo => self.editor.redo(),
                    A::Cut => self.editor.cut(),
                    A::Copy => self.editor.copy(),
                    A::Paste => self.editor.paste(),
                    A::Find => {
                        self.editor.open_find(false);
                        true
                    }
                    A::Replace => {
                        self.editor.open_find(true);
                        true
                    }
                    A::DuplicateLine => self.editor.duplicate_line(),
                    A::DeleteLine => self.editor.delete_line(),
                    A::MoveLineUp => self.editor.move_line_up(),
                    A::MoveLineDown => self.editor.move_line_down(),
                    A::SelectAll => self.editor.select_all(),
                    A::SelectLeft => self.editor.move_char(false, true),
                    A::SelectRight => self.editor.move_char(true, true),
                    A::SelectUp => self.editor.move_vertical(-1, true),
                    A::SelectDown => self.editor.move_vertical(1, true),
                    A::SelectLine => {
                        let pos = self.editor.cursor() as usize;
                        self.editor.select_line_at(pos)
                    }
                    A::SelectWord => {
                        let pos = self.editor.cursor() as usize;
                        self.editor.select_word_at(pos)
                    }
                    A::GotoStart => {
                        if paged {
                            self.editor
                                .handle_ui_key(aui_editor::UI_HOME | aui_editor::UI_CTRL)
                        } else {
                            self.editor.move_doc(false, false)
                        }
                    }
                    A::GotoEnd => {
                        if paged {
                            self.editor
                                .handle_ui_key(aui_editor::UI_END | aui_editor::UI_CTRL)
                        } else {
                            self.editor.move_doc(true, false)
                        }
                    }
                    A::GotoLineStart => self.editor.move_home(false),
                    A::GotoLineEnd => self.editor.move_end(false),
                    A::WordLeft => self.editor.move_word(false, false),
                    A::WordRight => self.editor.move_word(true, false),
                    _ => false,
                };
                if changed || self.editor.notice.is_some() {
                    let vis = self.editor_visible();
                    self.editor.page_rows = vis;
                    self.editor.ensure_cursor_visible(vis);
                    self.sync_editor_page_request();
                    Update::one(c)
                } else {
                    Update::none()
                }
            }
        }
    }

    /// 编辑器内部点击：工具栏按钮 → 查找浮层 → 正文定位/双击选词/三击选行。
    fn editor_app_click(&mut self, x: u16, y: u16) -> Update {
        let c = self.content_rect(App::Editor);
        // 搜索弹窗打开时优先命中弹窗；点弹窗外的编辑区只收起弹窗。
        if self.ed_search_open {
            let p = self.editor_search_popup_rect();
            if p.w.0 > 0 && rect_contains(p, x, y) {
                return self.editor_search_click(x, y);
            }
            self.close_editor_search();
            return Update::one(self.win_dirty_rect(App::Editor));
        }
        // 编辑器内部分隔条：按下即进入拖拽状态，后续指针移动按起始尺寸调整工具窗。
        let sp = self.editor_splitter_at(x, y);
        if sp != ED_SPLIT_NONE {
            self.ed_split = sp;
            self.ed_split_x = x;
            self.ed_split_y = y;
            // 必须取可见左列宽度：Project 被 × 收起到只剩 Structure 时 `editor_project_rect()` 宽为 0，
            // 若用它会令 orig=0，按下拖动立刻被夹到最小宽（用户实测「一下回到最小」）。
            self.ed_split_orig = match sp {
                ED_SPLIT_PROJECT => self.editor_ide_widths().0,
                ED_SPLIT_RIGHT => self.editor_right_panel_rect().w.0,
                ED_SPLIT_TERM => self.editor_bottom_panel_rect().h.0,
                ED_SPLIT_TODO => self.editor_todo_preview_rect().w.0,
                _ => 0,
            };
            return Update::none();
        }
        // 折叠的 Maven 面板：点编辑岛右上角恢复按钮展开。
        let restore = self.editor_right_restore_rect();
        if restore.w.0 > 0 && rect_contains(restore, x, y) {
            self.ed_right_hidden = false;
            return Update::one(self.win_dirty_rect(App::Editor));
        }
        // Project / Maven 卡片右上角 ×：折叠该栏，把空间让给编辑岛（rail 与恢复按钮可再展开）。
        if self.editor_ide_side_visible()
            && rect_contains(self.editor_project_close_rect(), x, y)
        {
            self.ed_project_hidden = true;
            self.ed_split = ED_SPLIT_NONE;
            return Update::one(self.win_dirty_rect(App::Editor));
        }
        if self.editor_ide_right_visible()
            && rect_contains(self.editor_right_close_rect(), x, y)
        {
            self.ed_right_hidden = true;
            self.ed_split = ED_SPLIT_NONE;
            return Update::one(self.win_dirty_rect(App::Editor));
        }
        // 底部 TODO 工具窗（与 Terminal 同一位置、互斥）：页签/工具按钮/列表/关闭都在面板内处理。
        if self.editor_ide_todo_visible()
            && rect_contains(self.editor_todo_panel_rect(), x, y)
        {
            return self.editor_todo_click(x, y);
        }
        // 点到面板外：TODO 让出键盘焦点，后续按键回到正文/CLI。
        self.ed_todo_focus = false;
        self.editor_todo_preview_clear_selection();
        // 标签页右侧 ×：关闭当前标签（末标签即关闭编辑器）；固定标签不响应关闭。
        let tab_close = self.editor_tab_close_rect();
        if tab_close.w.0 > 0 && rect_contains(tab_close, x, y) {
            return self.close_app(App::Editor);
        }
        // 底部内嵌 CLI：头部标签页可切换/关闭/新建，点击面板其余位置取得键盘焦点；
        // 清屏/收起按钮都在编辑器内部处理，不打开系统 Terminal 窗口。
        if self.editor_ide_terminal_visible() && rect_contains(self.editor_terminal_rect(), x, y) {
            let plus = self.editor_terminal_plus_rect();
            if plus.w.0 > 0 && rect_contains(plus, x, y) {
                self.new_editor_cli_tab();
                return Update::one(c);
            }
            let mut ti = 0usize;
            while ti < self.ed_cli.tab_count() {
                let tab = self.editor_terminal_tab_rect(ti);
                if tab.w.0 == 0 {
                    break;
                }
                if rect_contains(tab, x, y) {
                    let xr = self.editor_terminal_tab_close_rect(ti);
                    if xr.w.0 > 0 && rect_contains(xr, x, y) {
                        self.close_editor_cli_tab(ti);
                        return if self.ed_cli_hidden {
                            Update::one(self.win_dirty_rect(App::Editor))
                        } else {
                            Update::one(c)
                        };
                    }
                    self.switch_editor_cli_tab(ti);
                    self.ed_cli_focus = true;
                    self.ed_cli_scroll = 0;
                    return Update::one(c);
                }
                ti += 1;
            }
            if rect_contains(self.editor_terminal_clear_rect(), x, y) {
                self.ed_cli_scroll = 0;
                self.ed_cli.clear();
                self.ed_cli_sel_all = false;
                self.ed_cli_focus = true;
                return Update::one(c);
            }
            if rect_contains(self.editor_terminal_close_rect(), x, y) {
                self.ed_cli_focus = false;
                self.ed_cli_hidden = true;
                self.ed_cli_sel_all = false;
                return Update::one(self.win_dirty_rect(App::Editor));
            }
            self.ed_cli_focus = true;
            self.ed_cli_scroll = 0;
            return Update::one(c);
        }
        self.ed_cli_focus = false;
        self.ed_cli_sel_all = false;
        // 顶部菜单栏：点开下拉菜单（再次点同一项由 editor_menu_click 收起）。
        if let Some(bi) = self.editor_menu_button_at(x, y) {
            self.ed_menu_open = bi as i8;
            self.ed_sub_open = false;
            self.ed_sub_theme = false;
            return Update::one(c);
        }
        // 左侧活动图标栏与 Project/Structure 工具窗（真实文件目录树 + 当前文件结构）。
        if self.editor_ide_rail_visible() {
            let rail = self.editor_rail_rect();
            let mut ri = 0usize;
            while ri < ED_RAIL_COUNT {
                let r = self.editor_rail_button_rect(ri);
                if r.origin.y.0 >= rail.origin.y.0
                    && r.origin.y.0 + r.h.0 <= rail.origin.y.0 + rail.h.0
                    && rect_contains(r, x, y)
                {
                    match ri {
                        0 => {
                            self.ed_project_hidden = !self.ed_project_hidden;
                            self.ed_split = ED_SPLIT_NONE;
                            return Update::one(self.win_dirty_rect(App::Editor));
                        }
                        1 => {
                            self.ed_structure_open = !self.ed_structure_open;
                            self.ed_structure_scroll = 0;
                            self.ed_split = ED_SPLIT_NONE;
                            self.clamp_editor_tree_scroll();
                            return Update::one(self.win_dirty_rect(App::Editor));
                        }
                        2 => {
                            return self.focus_editor_cli();
                        }
                        3 => {
                            return self.toggle_editor_todo();
                        }
                        _ => return Update::none(),
                    }
                }
                ri += 1;
            }
            if self.editor_ide_side_visible() {
                let root = self.editor_project_root_rect();
                if root.w.0 > 0 && rect_contains(root, x, y) {
                    self.ed_tree_root_closed = !self.ed_tree_root_closed;
                    self.clamp_editor_tree_scroll();
                    return Update::one(self.win_dirty_rect(App::Editor));
                }
                if let Some(row) = self.editor_project_row_at(x, y) {
                    let Some(info) = self.editor_project_row_info(row) else {
                        return Update::one(c);
                    };
                    let Some(e) = self
                        .files
                        .tree_entries(info.slot)
                        .get(info.entry_idx as usize)
                        .copied()
                    else {
                        return Update::one(c);
                    };
                    if e.is_dir() {
                        if info.has_children {
                            let bit = 1u32 << (e.child() & 31);
                            self.ed_tree_collapsed ^= bit;
                            self.clamp_editor_tree_scroll();
                        }
                        return Update::one(self.win_dirty_rect(App::Editor));
                    }
                    if let Some(target) = self.files.activate_tree_file(info.slot, info.entry_idx as usize)
                    {
                        return self.open_target(target, info.slot);
                    }
                    return Update::one(c);
                }
                let sp = self.editor_structure_rect();
                if sp.w.0 > 0 && rect_contains(sp, x, y) {
                    if let Some(slot) = self.editor_structure_row_at(x, y) {
                        let mut buf = [0u16; ED_OUTLINE_MAX];
                        let n = self.editor_outline_scan(&mut buf);
                        if slot < n {
                            let line = buf[slot] as usize;
                            self.editor_goto_line(line);
                            return Update::one(self.win_dirty_rect(App::Editor));
                        }
                    }
                    return Update::none();
                }
            }
        }
        if self.editor.find.open && rect_contains(self.editor_find_rect(), x, y) {
            if rect_contains(self.editor_find_close_rect(), x, y) {
                self.editor.close_find();
                let vis = self.editor_visible();
                self.editor.page_rows = vis;
                self.editor.ensure_cursor_visible(vis);
                return Update::one(c);
            }
            if rect_contains(self.editor_find_case_rect(), x, y) {
                self.editor.toggle_find_case();
                return Update::one(c);
            }
            if rect_contains(self.editor_find_word_rect(), x, y) {
                self.editor.toggle_find_word();
                return Update::one(c);
            }
            if rect_contains(self.editor_find_prev_rect(), x, y) {
                self.editor.find_prev();
                let vis = self.editor_visible();
                self.editor.ensure_cursor_visible(vis);
                return Update::one(c);
            }
            if rect_contains(self.editor_find_next_rect(), x, y) {
                self.editor.find_next();
                let vis = self.editor_visible();
                self.editor.ensure_cursor_visible(vis);
                return Update::one(c);
            }
            if self.editor.find.replace_mode {
                if rect_contains(self.editor_find_replace_btn_rect(), x, y) {
                    self.editor.replace_current();
                    let vis = self.editor_visible();
                    self.editor.ensure_cursor_visible(vis);
                    return Update::one(c);
                }
                if rect_contains(self.editor_find_all_btn_rect(), x, y) {
                    self.editor.replace_all();
                    let vis = self.editor_visible();
                    self.editor.ensure_cursor_visible(vis);
                    return Update::one(c);
                }
            }
            if rect_contains(self.editor_find_query_rect(), x, y) {
                self.editor.find.focus = 0;
                return Update::one(c);
            }
            if self.editor.find.replace_mode
                && rect_contains(self.editor_find_replace_rect(), x, y)
            {
                self.editor.find.focus = 1;
                return Update::one(c);
            }
            return Update::none();
        }
        if self.editor.is_paged() {
            return Update::none();
        }
        if let Some(pos) = self.editor_pos_at(x, y) {
            let mut count = 1u8;
            if let Some(now) = self.now_ms {
                if let Some((lx, ly, lc, lt)) = self.last_editor_click {
                    if now >= lt
                        && now - lt <= DOUBLE_CLICK_MS
                        && x.abs_diff(lx) <= DOUBLE_CLICK_SLOP
                        && y.abs_diff(ly) <= DOUBLE_CLICK_SLOP
                    {
                        count = lc.saturating_add(1).min(3);
                    }
                }
                self.last_editor_click = Some((x, y, count, now));
            }
            match count {
                1 => {
                    self.editor.set_caret(pos);
                    self.editor_drag = true;
                }
                2 => {
                    self.editor.select_word_at(pos);
                    self.editor_drag = false;
                }
                _ => {
                    self.editor.select_line_at(pos);
                    self.editor_drag = false;
                }
            }
            if self.editor.find.open {
                self.editor.find.origin = self.editor.cursor();
            }
            let vis = self.editor_visible();
            self.editor.page_rows = vis;
            self.editor.ensure_cursor_visible(vis);
            return Update::one(c);
        }
        if self.editor.find.open {
            self.editor.close_find();
            return Update::one(c);
        }
        Update::none()
    }

    fn settings_click(&mut self, x: u16, y: u16) -> Update {
        settings_actions::settings_click(self, x, y)
    }

    /// 设置状态变化后由点击/滑块路径调用，推进修订号供内核桥接层同步。
    pub(crate) fn mark_settings_changed(&mut self) {
        self.settings_rev = self.settings_rev.wrapping_add(1);
    }

    /// 设置修订号（单写者递增；内核循环与上次已同步值比较）。
    pub fn settings_revision(&self) -> u32 {
        self.settings_rev
    }

    /// 设置页全部标量状态快照（供内核 `sysctl::apply_ui_snapshot` 读取）。
    pub fn settings_ui(&self) -> &SettingsUi {
        &self.settings_ui
    }

    /// 总览页状态快照（备份时间 / 搜索索引计数）。
    pub fn settings_overview(&self) -> &OverviewState {
        &self.settings_overview
    }

    /// 当前系统诊断快照。
    pub fn system_info(&self) -> SystemInfo {
        self.system_info
    }

    /// 当前根文件系统用量快照。
    pub fn storage_info(&self) -> StorageInfo {
        self.storage_info
    }

    /// 内核回填真实文件系统目录快照（ADR-812）；替换文件管理器的演示目录树。
    pub fn apply_fs_snapshot(&mut self, snap: &FsSnapshot) -> Update {
        self.editor_can_save = snap.mounted && !snap.read_only && snap.dirs.iter()
            .take(snap.len as usize)
            .any(|dir| dir.slot == FileDir::Usb.index() && dir.writable);
        self.files.apply_snapshot(snap);
        self.ed_tree_root_closed = false;
        self.ed_tree_collapsed = 0;
        self.ed_tree_scroll = 0;
        self.ed_maven_scroll = 0;
        let mut u = Update::none();
        let fi = App::Files.index();
        if self.wins[fi].open && !self.wins[fi].minimized {
            u.push(self.win_dirty_rect(App::Files));
        }
        let ei = App::Editor.index();
        if self.wins[ei].open && !self.wins[ei].minimized {
            u.push(self.win_dirty_rect(App::Editor));
        }
        u
    }

    /// 内核回填根文件系统用量；有变化且设置窗口/监视器可见时返回重绘脏区。
    pub fn apply_storage_info(&mut self, info: StorageInfo) -> Update {
        if self.storage_info == info {
            return Update::none();
        }
        self.storage_info = info;
        let mut u = Update::none();
        let si = App::Settings.index();
        let settings_vis = self.wins[si].open && !self.wins[si].minimized;
        if settings_vis {
            u.push(self.win_dirty_rect(App::Settings));
        }
        // ADR-829：根卷真实用量同步给任务监视器的磁盘卡片。
        if self.monitor.set_disk_usage(info.data_bytes, info.total_bytes) {
            let mi = App::Monitor.index();
            let mon_vis = self.wins[mi].open && !self.wins[mi].minimized;
            if mon_vis {
                u.push(self.win_dirty_rect(App::Monitor));
            }
            // 桌面系统小组件也读 monitor 的磁盘读数；有窗口在显示时一并重画。
            if settings_vis || mon_vis {
                u.push(self.widgets_rect(0));
                u.push(self.widgets_rect(1));
            }
        }
        u
    }

    /// 内核回填系统诊断数据；有变化且设置窗口可见时返回重绘脏区。
    pub fn apply_system_info(&mut self, info: SystemInfo) -> Update {
        if self.system_info == info {
            return Update::none();
        }
        self.system_info = info;
        let si = App::Settings.index();
        if self.wins[si].open && !self.wins[si].minimized {
            Update::one(self.win_dirty_rect(App::Settings))
        } else {
            Update::none()
        }
    }

    /// 内核回填任务监视快照（ADR-829）；有可见变化且监视器窗口可见时返回重绘脏区。
    pub fn apply_task_snapshot(&mut self, snap: &TaskSnapshot) -> Update {
        let changed = self.monitor.apply_snapshot(snap);
        if changed {
            let m = self.monitor_scroll_max() as u8;
            if self.monitor.scroll > m {
                self.monitor.scroll = m;
            }
        }
        let mut u = Update::none();
        if changed {
            let mi = App::Monitor.index();
            if self.wins[mi].open && !self.wins[mi].minimized {
                u.push(self.win_dirty_rect(App::Monitor));
            }
            // 桌面系统小组件读 monitor 的 CPU/内存/任务读数（ADR-829），快照变了要一起重画。
            u.push(self.widgets_rect(0));
            u.push(self.widgets_rect(1));
        }
        u
    }

    /// 内核回填真实 socket 连接快照（ADR-837）：首次回填后连接页切换到 live。
    pub fn apply_conn_snapshot(&mut self, snap: &ConnSnapshot) -> Update {
        if !self.monitor.apply_conn_snapshot(snap) {
            return Update::none();
        }
        let mi = App::Monitor.index();
        if self.wins[mi].open && !self.wins[mi].minimized {
            Update::one(self.win_dirty_rect(App::Monitor))
        } else {
            Update::none()
        }
    }

    /// 内核回填性能快照（ADR-839）：每核占用、内存、根卷用量、网络吞吐。
    pub fn apply_perf_snapshot(&mut self, snap: &PerfSnapshot) -> Update {
        if !self.monitor.apply_perf_snapshot(snap) {
            return Update::none();
        }
        let mut u = Update::none();
        let mi = App::Monitor.index();
        if self.wins[mi].open && !self.wins[mi].minimized {
            u.push(self.win_dirty_rect(App::Monitor));
        }
        u.push(self.widgets_rect(0));
        u.push(self.widgets_rect(1));
        u
    }

    /// 内核回填服务注册表位图（ADR-840）。
    pub fn apply_service_snapshot(&mut self, snap: &ServiceSnapshot) -> Update {
        if !self.monitor.apply_service_snapshot(snap) {
            return Update::none();
        }
        let mi = App::Monitor.index();
        if self.wins[mi].open && !self.wins[mi].minimized {
            Update::one(self.win_dirty_rect(App::Monitor))
        } else {
            Update::none()
        }
    }

    /// 内核回填启动阶段位图（ADR-840）。
    pub fn apply_startup_snapshot(&mut self, snap: &StartupSnapshot) -> Update {
        if !self.monitor.apply_startup_snapshot(snap) {
            return Update::none();
        }
        let mi = App::Monitor.index();
        if self.wins[mi].open && !self.wins[mi].minimized {
            Update::one(self.win_dirty_rect(App::Monitor))
        } else {
            Update::none()
        }
    }

    /// 内核回填 30 天落盘历史（ADR-840）。
    pub fn apply_history_snapshot(&mut self, snap: &HistorySnapshot) -> Update {
        if !self.monitor.apply_history_snapshot(snap) {
            return Update::none();
        }
        let mi = App::Monitor.index();
        if self.wins[mi].open && !self.wins[mi].minimized {
            Update::one(self.win_dirty_rect(App::Monitor))
        } else {
            Update::none()
        }
    }

    /// 取走文件管理器发往内核的可写卷动作（ADR-838；主循环每拍调用一次）。
    pub fn take_files_action(&mut self) -> Option<FilesAction> {
        self.files.take_action()
    }

    /// 内核回执可写卷动作结果：写文件管理器底栏通知并返回重绘脏区。
    pub fn note_files_action(&mut self, ok: bool, msg: &str) -> Update {
        self.files.note_action(ok, msg);
        let fi = App::Files.index();
        if self.wins[fi].open && !self.wins[fi].minimized {
            Update::one(self.win_dirty_rect(App::Files))
        } else {
            Update::none()
        }
    }

    /// 取走监视器向内核发出的待处理动作（ADR-829；主循环每拍调用一次）。
    pub fn take_monitor_action(&mut self) -> Option<MonitorAction> {
        self.monitor_action.take()
    }

    /// 内核回执结束任务结果：写底栏通知并在监视器可见时返回重绘脏区。
    pub fn note_monitor_kill(&mut self, ok: bool) -> Update {
        self.monitor.note_kill_result(ok);
        let mi = App::Monitor.index();
        if self.wins[mi].open && !self.wins[mi].minimized {
            Update::one(self.win_dirty_rect(App::Monitor))
        } else {
            Update::none()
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
        if target == CTX_TARGET_EDITOR {
            return self.run_editor_ctx_action(idx);
        }
        if target == CTX_TARGET_EDITOR_TAB {
            return self.run_editor_tab_ctx_action(idx);
        }
        if target == CTX_TARGET_EDITOR_TERM {
            return self.run_editor_term_ctx_action(idx);
        }
        if target == CTX_TARGET_EDITOR_TODO {
            return self.run_editor_todo_ctx_action(idx);
        }
        if target == CTX_TARGET_TERMINAL {
            return self.run_term_ctx_action(idx);
        }
        if target == CTX_TARGET_MON_PROC {
            return self.run_mon_proc_ctx_action(idx);
        }
        if target == CTX_TARGET_MON_SVC {
            return self.run_mon_svc_ctx_action(idx);
        }
        if target == CTX_TARGET_MON_START {
            return self.run_mon_start_ctx_action(idx);
        }
        if target == CTX_TARGET_MON_CONN {
            return self.run_mon_conn_ctx_action(idx);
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
        // 桌面菜单 9 项：查看 / 排序方式 / 刷新 / 新建文件夹 / 新建文本文档 / 终端 / 整理图标 / 显示设置 / 个性化
        match idx {
            0 | 1 => Update::none(),
            2 => Update::full(self.screen_w, self.screen_h),
            3 => {
                self.files.open(FileDir::Documents);
                self.files.new_folder();
                self.open_app(App::Files)
            }
            4 => {
                self.files.open(FileDir::Documents);
                self.files.new_text();
                self.open_app(App::Files)
            }
            5 => self.open_app(App::Terminal),
            6 => {
                self.order = DEFAULT_ORDER;
                self.sort_key = SortKey::Name;
                self.clear_icon_positions();
                Update::full(self.screen_w, self.screen_h)
            }
            7 => {
                // "显示设置"：跳到显示与外观页（SETTINGS_NAV 里 SettingsPage::Display 固定在下标 1）。
                self.settings_tab = 1;
                self.open_app(App::Settings)
            }
            8 => {
                // "个性化"：同样落在显示与外观页（壁纸/强调色/主题）。
                self.settings_tab = 1;
                self.open_app(App::Settings)
            }
            _ => Update::none(),
        }
    }

    /// 桌面右键二级子菜单动作：查看（图标大小 / 自动排列 / 网格对齐 / 显示桌面图标）/ 排序方式（排序键）。
    fn run_desktop_sub_action(&mut self, sub: u8, j: usize) -> Update {
        match sub {
            DESK_SUB_VIEW => {
                if j <= 2 {
                    let Some(&sz) = IconSize::ALL.get(j) else {
                        return Update::none();
                    };
                    self.icon_size = sz;
                    self.clear_icon_positions();
                    return Update::full(self.screen_w, self.screen_h);
                }
                match j {
                    3 => {
                        self.auto_arrange_icons = !self.auto_arrange_icons;
                        if self.auto_arrange_icons {
                            self.clear_icon_positions();
                        }
                    }
                    4 => {
                        self.align_icons_to_grid = !self.align_icons_to_grid;
                        if self.align_icons_to_grid {
                            self.clear_icon_positions();
                        }
                    }
                    5 => {
                        self.show_desktop_icons = !self.show_desktop_icons;
                        if !self.show_desktop_icons {
                            self.selected_icon = -1;
                            self.cancel_icon_drag();
                        }
                    }
                    _ => return Update::none(),
                }
                Update::full(self.screen_w, self.screen_h)
            }
            DESK_SUB_SORT => {
                let Some(&key) = SortKey::ALL.get(j) else {
                    return Update::none();
                };
                self.sort_key = key;
                self.order = sort_order(key, self.order);
                self.clear_icon_positions();
                Update::full(self.screen_w, self.screen_h)
            }
            _ => Update::none(),
        }
    }

    /// 把文本写入共享剪贴板并写监视器通知；失败只提示剪贴板已满。
    fn monitor_copy_text(&mut self, label: &str, text: &str, c: Rect) -> Update {
        self.editor.clip.clear();
        if self.editor.clip.push_str(text) {
            self.monitor.set_notice_parts("已复制 ", label, "", "");
        } else {
            self.monitor.set_notice("剪贴板已满");
        }
        Update::one(c)
    }

    /// 复制选中进程的 PID / 名称 / 路径（路径在 live 下未接内核接口）。
    fn monitor_copy_task(&mut self, what: u8) -> Update {
        let c = self.content_rect(App::Monitor);
        let Some(t) = self.monitor.selected_task() else {
            self.monitor.set_notice("请先选择一个进程");
            return Update::one(c);
        };
        if what == 0 {
            let mut nb = [0u8; 12];
            let ps = fmt_u32(t.pid as u32, &mut nb);
            let mut buf = [0u8; 16];
            let n = ps.len().min(buf.len());
            buf[..n].copy_from_slice(&ps.as_bytes()[..n]);
            let text = core::str::from_utf8(&buf[..n]).unwrap_or("");
            return self.monitor_copy_text("PID", text, c);
        }
        let name = t.name();
        if what == 1 {
            return self.monitor_copy_text("名称", name, c);
        }
        if self.monitor.is_live() {
            self.monitor.set_notice("内核未提供进程路径接口");
            return Update::one(c);
        }
        let mut buf = [0u8; 64];
        let prefix = b"/DEMO/";
        buf[..prefix.len()].copy_from_slice(prefix);
        let nb = name.as_bytes();
        let n = (prefix.len() + nb.len()).min(buf.len());
        buf[prefix.len()..n].copy_from_slice(&nb[..n - prefix.len()]);
        let text = core::str::from_utf8(&buf[..n]).unwrap_or("");
        self.monitor_copy_text("路径", text, c)
    }

    /// ADR-845：进程右键菜单二级子菜单动作。
    fn run_mon_sub_action(&mut self, sub: u8, j: usize) -> Update {
        let c = self.content_rect(App::Monitor);
        match sub {
            MON_SUB_PRIO => {
                if let Some(&p) = MON_SUB_PRIO_VALS.get(j) {
                    self.monitor.set_prio_selected(p);
                }
            }
            MON_SUB_IO => {
                if let Some(&p) = MON_SUB_IO_VALS.get(j) {
                    self.monitor.set_io_prio_selected(p);
                }
            }
            MON_SUB_MEM => {
                if let Some(&p) = MON_SUB_MEM_VALS.get(j) {
                    self.monitor.set_mem_prio_selected(p);
                }
            }
            MON_SUB_RULE => match j {
                0 => {
                    self.monitor.toggle_rule_cpu_selected();
                }
                1 => {
                    self.monitor.toggle_rule_mem_selected();
                }
                2 => {
                    self.monitor.clear_rules_selected();
                }
                _ => {}
            },
            MON_SUB_WATCH => match j {
                0 => {
                    self.monitor.set_watch_selected(true);
                }
                1 => {
                    self.monitor.set_watch_selected(false);
                }
                _ => {}
            },
            MON_SUB_COPY => {
                return self.monitor_copy_task(j as u8);
            }
            _ => {}
        }
        Update::one(c)
    }

    /// ADR-845：进程主菜单动作（父项 1/2/3/6/7/10 由点击处理展开 flyout）。
    fn run_mon_proc_ctx_action(&mut self, idx: usize) -> Update {
        let c = self.content_rect(App::Monitor);
        match idx {
            0 => {
                if let Some(a) = self.monitor.request_end_group_selected() {
                    self.monitor_action = Some(a);
                }
                Update::one(c)
            }
            4 => {
                self.monitor.toggle_efficiency_selected();
                Update::one(c)
            }
            5 => {
                self.monitor.toggle_suspend_selected();
                Update::one(c)
            }
            8 => {
                if self.monitor.proc_menu_expand_state().is_some() {
                    self.monitor.toggle_expand_selected();
                }
                Update::one(c)
            }
            9 => {
                if self.monitor.is_live() {
                    self.monitor.set_notice("内核未提供进程路径接口");
                    Update::one(c)
                } else {
                    self.files.open(FileDir::Documents);
                    let mut u = Update::one(c);
                    u.merge(self.open_app(App::Files));
                    u
                }
            }
            11 => self.monitor_copy_task(1),
            12 => {
                self.monitor.open_detail_selected();
                Update::one(c)
            }
            _ => Update::none(),
        }
    }

    /// ADR-845：服务行右键菜单动作。
    fn run_mon_svc_ctx_action(&mut self, idx: usize) -> Update {
        let c = self.content_rect(App::Monitor);
        match idx {
            0 => {
                self.monitor.toggle_service_selected();
                Update::one(c)
            }
            1 => {
                self.monitor.restart_service_selected();
                Update::one(c)
            }
            2 => {
                let Some(i) = self.monitor.service_selected() else {
                    self.monitor.set_notice("请先选择一个服务");
                    return Update::one(c);
                };
                let name = self.monitor.service_name(i);
                self.monitor_copy_text("服务名称", name, c)
            }
            _ => Update::none(),
        }
    }

    /// ADR-845：启动项右键菜单动作。
    fn run_mon_start_ctx_action(&mut self, idx: usize) -> Update {
        let c = self.content_rect(App::Monitor);
        match idx {
            0 => {
                self.monitor.toggle_startup_selected();
                Update::one(c)
            }
            1 => {
                let Some(i) = self.monitor.startup_selected() else {
                    self.monitor.set_notice("请先选择一个启动项");
                    return Update::one(c);
                };
                let cmd = self.monitor.startup_desc(i);
                self.monitor_copy_text("启动命令", cmd, c)
            }
            _ => Update::none(),
        }
    }

    /// ADR-845：连接行右键菜单动作。
    fn run_mon_conn_ctx_action(&mut self, idx: usize) -> Update {
        let c = self.content_rect(App::Monitor);
        match idx {
            0 => {
                let Some(i) = self.monitor.conn_selected() else {
                    self.monitor.set_notice("请先选择一条连接");
                    return Update::one(c);
                };
                let d = self.monitor.conn_display(i);
                if let Some(a) = self.monitor.end_process_by_pid(d.pid) {
                    self.monitor_action = Some(a);
                }
                Update::one(c)
            }
            1 => {
                self.monitor.disconnect_selected();
                Update::one(c)
            }
            2 | 3 => {
                let Some(i) = self.monitor.conn_selected() else {
                    self.monitor.set_notice("请先选择一条连接");
                    return Update::one(c);
                };
                let d = self.monitor.conn_display(i);
                let (addr, port, label) = if idx == 2 {
                    (d.local(), d.lport(), "本地地址")
                } else {
                    (d.remote(), d.rport(), "远程地址")
                };
                let mut buf = [0u8; 64];
                let ab = addr.as_bytes();
                let pb = port.as_bytes();
                let mut n = ab.len().min(buf.len());
                buf[..n].copy_from_slice(&ab[..n]);
                if n < buf.len() {
                    buf[n] = b':';
                    n += 1;
                }
                let take = pb.len().min(buf.len() - n);
                buf[n..n + take].copy_from_slice(&pb[..take]);
                n += take;
                let text = core::str::from_utf8(&buf[..n]).unwrap_or("");
                self.monitor_copy_text(label, text, c)
            }
            _ => Update::none(),
        }
    }

    /// 编辑器右键菜单动作：撤销/重做 | 剪切/复制/粘贴 | 全选 | 查找/替换 | 复制行/删除行/上移行/下移行。
    fn run_editor_ctx_action(&mut self, idx: usize) -> Update {
        if !self.editor_ctx_item_enabled(idx) {
            return Update::none();
        }
        let changed = match idx {
            0 => self.editor.undo(),
            1 => self.editor.redo(),
            2 => self.editor.cut(),
            3 => self.editor.copy(),
            4 => self.editor.paste(),
            5 => self.editor.select_all(),
            6 => {
                self.editor.open_find(false);
                true
            }
            7 => {
                self.editor.open_find(true);
                true
            }
            8 => self.editor.duplicate_line(),
            9 => self.editor.delete_line(),
            10 => self.editor.move_line_up(),
            11 => self.editor.move_line_down(),
            _ => false,
        };
        if changed || self.editor.notice.is_some() {
            let vis = self.editor_visible();
            self.editor.page_rows = vis;
            self.editor.ensure_cursor_visible(vis);
            Update::one(self.content_rect(App::Editor))
        } else {
            Update::none()
        }
    }

    /// TODO 预览右键菜单动作：复制 | 全选 | 跳转到源代码。
    fn run_editor_todo_ctx_action(&mut self, idx: usize) -> Update {
        if !self.editor_todo_ctx_item_enabled(idx) {
            return Update::none();
        }
        let dirty = self.win_dirty_rect(App::Editor);
        match idx {
            0 => {
                if !self.editor_todo_preview_copy() {
                    return Update::none();
                }
            }
            1 => {
                if !self.editor_todo_preview_select_all() {
                    return Update::none();
                }
            }
            2 => {
                self.editor_todo_jump_selected();
            }
            _ => return Update::none(),
        }
        Update::one(dirty)
    }

    /// 内嵌终端右键菜单动作（openidea 终端菜单）：新建标签页 | 关闭会话 | 复制/粘贴/全选 | 清屏。
    /// 「关闭会话」关闭当前活动 tab，只剩一个 tab 时收起整个面板。
    fn run_editor_term_ctx_action(&mut self, idx: usize) -> Update {
        if !self.editor_term_ctx_item_enabled(idx) {
            return Update::none();
        }
        let c = self.content_rect(App::Editor);
        match idx {
            1 => {
                self.new_editor_cli_tab();
                Update::one(c)
            }
            2 => {
                self.close_editor_cli_tab(self.ed_cli.active_tab());
                if self.ed_cli_hidden {
                    Update::one(self.win_dirty_rect(App::Editor))
                } else {
                    Update::one(c)
                }
            }
            3 => {
                // 复制全部回滚行与当前输入行（与全选高亮范围一致）。
                self.editor.clip.clear();
                let mut ok = false;
                let mut first = true;
                let n = self.ed_cli.count();
                let mut i = 0usize;
                while i < n as usize {
                    let line = self.ed_cli.line(i);
                    if line.is_empty() {
                        // 空行也要保留换行分隔。
                        if !first && ok {
                            let _ = self.editor.clip.push_byte(b'\n');
                        }
                    } else {
                        if !first && ok {
                            let _ = self.editor.clip.push_byte(b'\n');
                        }
                        ok = self.editor.clip.push_str(line) || ok;
                    }
                    first = false;
                    i += 1;
                }
                let input = self.ed_cli.input_text();
                if !input.is_empty() {
                    if !first && ok {
                        let _ = self.editor.clip.push_byte(b'\n');
                    }
                    ok = self.editor.clip.push_str(input) || ok;
                }
                if ok {
                    self.editor.notice = Some("已复制终端内容");
                }
                Update::one(c)
            }
            4 => {
                let changed = self.ed_cli.paste(self.editor.clip.text());
                if changed {
                    self.ed_cli_sel_all = false;
                    self.ed_cli_focus = true;
                    self.ed_cli_scroll = 0;
                    self.editor.notice = Some("已粘贴到终端");
                }
                Update::one(c)
            }
            5 => {
                self.ed_cli_sel_all = true;
                self.ed_cli_focus = true;
                Update::one(c)
            }
            6 => {
                self.ed_cli.clear();
                self.ed_cli_scroll = 0;
                self.ed_cli_sel_all = false;
                self.ed_cli_focus = true;
                self.editor.notice = Some("已清空终端");
                Update::one(c)
            }
            _ => Update::none(),
        }
    }

    /// 标签页右键菜单动作（openidea 标签菜单的子集）：
    /// 关闭 / 关闭所有 | 复制路径 / 在文件管理器中显示 | 固定标签页。
    fn run_editor_tab_ctx_action(&mut self, idx: usize) -> Update {
        if !self.editor_tab_ctx_item_enabled(idx) {
            return Update::none();
        }
        match idx {
            0 | 2 => self.close_app(App::Editor),
            6 => {
                let mut buf = [0u8; 48];
                let mut n = 0usize;
                let prefix: &[u8] = if self.ed_on_w { b"/w/" } else if self.ed_file.docs { b"/DOCS/" } else { b"/" };
                let mut i = 0usize;
                while i < prefix.len() && n < buf.len() {
                    buf[n] = prefix[i];
                    n += 1;
                    i += 1;
                }
                let name = self.ed_file.name().as_bytes();
                let mut i = 0usize;
                while i < name.len() && n < buf.len() {
                    buf[n] = name[i];
                    n += 1;
                    i += 1;
                }
                if let Ok(path) = core::str::from_utf8(&buf[..n]) {
                    let _ = self.editor.clip.set(path);
                    self.editor.notice = Some("已复制路径");
                }
                Update::one(self.win_dirty_rect(App::Editor))
            }
            7 => {
                let slot = if self.ed_file.docs {
                    FileDir::Documents.index()
                } else {
                    FileDir::Root.index()
                };
                if self.ed_on_w {
                    self.files.open(FileDir::Usb);
                } else {
                    self.files.show_tree_dir(slot);
                }
                self.open_app(App::Files)
            }
            10 => {
                self.ed_tab_pinned = !self.ed_tab_pinned;
                self.editor.notice = Some(if self.ed_tab_pinned {
                    "已固定标签页"
                } else {
                    "已取消固定标签页"
                });
                Update::one(self.win_dirty_rect(App::Editor))
            }
            _ => Update::none(),
        }
    }

    /// 终端右键菜单动作（ADR-824）：复制/粘贴 | 全选 | 清屏 | 新建/关闭标签页。
    fn run_term_ctx_action(&mut self, idx: usize) -> Update {
        if !self.term_ctx_item_enabled(idx) {
            return Update::none();
        }
        let dirty = self.content_rect(App::Terminal);
        match idx {
            0 => {
                let _ = self.term_copy();
                Update::one(dirty)
            }
            1 => {
                if self.term_paste() {
                    Update::one(dirty)
                } else {
                    Update::none()
                }
            }
            2 => {
                if self.term.select_all() {
                    Update::one(dirty)
                } else {
                    Update::none()
                }
            }
            3 => {
                self.term.clear();
                Update::one(dirty)
            }
            4 => {
                if self.term.new_tab() {
                    Update::one(dirty)
                } else {
                    Update::none()
                }
            }
            5 => self.term_close_window(),
            // 设置：在终端窗口内弹出背景主题面板，不跳到桌面设置页。
            6 => {
                self.term_settings_open = true;
                Update::one(dirty)
            }
            _ => Update::none(),
        }
    }

    /// 计算器正文点击（ADR-868）：命中交给独立 crate `aui-qalc` 的 `Qalc::click`。
    #[cfg(feature = "qalc")]
    fn calc_app_click(&mut self, x: u16, y: u16) -> Update {
        let c = self.content_rect(App::Calculator);
        if self.calc.click(c, x, y) {
            return Update::one(c);
        }
        Update::none()
    }

    #[cfg(not(feature = "qalc"))]
    fn calc_app_click(&mut self, x: u16, y: u16) -> Update {
        let _ = (x, y);
        Update::none()
    }

    /// 音乐播放器正文点击（ADR-871）：命中交给独立 crate `aui-music` 的 `Music::click`。
    /// 覆盖层脏区：卡片/歌词条不透明，矩形即精确覆盖层范围。
    #[cfg(feature = "music")]
    fn music_overlay_dirty(r: Rect) -> Rect {
        r
    }

    /// 音乐窗口最小化时显示迷你播放器卡片（无需额外 mini_mode 开关）。
    #[cfg(feature = "music")]
    fn music_mini_visible(&self) -> bool {
        let w = &self.wins[App::Music.index()];
        w.open && w.minimized
    }

    /// 桌面歌词悬浮条是否可见（开启开关且音乐窗口未关闭）。
    #[cfg(feature = "music")]
    fn music_desktop_lyrics_visible(&self) -> bool {
        let w = &self.wins[App::Music.index()];
        w.open && self.music.desktop_lyrics()
    }

    /// 默认迷你播放器位置：右下角、Dock/任务栏上方。
    #[cfg(feature = "music")]
    fn music_default_mini_pos(&self) -> (u16, u16) {
        let w = aui_music::MINI_PLAYER_W;
        let h = aui_music::MINI_PLAYER_H;
        let mut x = self.screen_w.saturating_sub(w.saturating_add(16));
        let base_y = if self.dock_enabled() {
            let dr = self.dock_rect();
            if self.dock_vertical() {
                if dr.origin.x.0 > self.screen_w / 2 {
                    x = dr.origin.x.0.saturating_sub(w.saturating_add(12));
                }
                self.max_rect().h.0
            } else {
                dr.origin.y.0
            }
        } else {
            self.taskbar_rect().origin.y.0
        };
        let y = base_y.saturating_sub(h.saturating_add(12)).max(12);
        (x, y)
    }

    /// 桌面歌词悬浮条矩形：默认顶部居中，可用位置覆盖并夹在工作区内。
    #[cfg(feature = "music")]
    fn music_desktop_lyrics_rect(&self) -> Rect {
        let w = aui_music::DESKTOP_LYRICS_W;
        let h = aui_music::DESKTOP_LYRICS_H;
        let area = self.max_rect();
        let (x, y) = self
            .music_lyrics_pos
            .unwrap_or_else(|| (self.screen_w.saturating_sub(w) / 2, 72u16.min(area.h.0.saturating_sub(h))));
        let cx = x.min(area.w.0.saturating_sub(w));
        let cy = y.min(area.h.0.saturating_sub(h));
        rect(cx, cy, w, h)
    }

    /// 最小化迷你播放器卡片矩形：默认右下角，可用位置覆盖并夹在工作区内。
    #[cfg(feature = "music")]
    fn music_mini_rect(&self) -> Rect {
        let w = aui_music::MINI_PLAYER_W;
        let h = aui_music::MINI_PLAYER_H;
        let area = self.max_rect();
        let (x, y) = self.music_mini_pos.unwrap_or_else(|| self.music_default_mini_pos());
        let cx = x.min(area.w.0.saturating_sub(w));
        let cy = y.min(area.h.0.saturating_sub(h));
        rect(cx, cy, w, h)
    }

    #[cfg(feature = "music")]
    fn music_mini_dirty(&self) -> Rect {
        Self::music_overlay_dirty(self.music_mini_rect())
    }

    #[cfg(feature = "music")]
    fn music_desktop_lyrics_dirty(&self) -> Rect {
        Self::music_overlay_dirty(self.music_desktop_lyrics_rect())
    }

    /// 覆盖层悬停矩形：歌词条与迷你卡片优先于底层窗口，卡片空白区返回整卡（阻止穿透悬停）。
    #[cfg(feature = "music")]
    fn music_overlay_hover_rect(&self, x: u16, y: u16) -> Option<Rect> {
        if self.music_desktop_lyrics_visible() {
            let lr = self.music_desktop_lyrics_rect();
            if rect_contains(lr, x, y) {
                let close = aui_music::desktop_lyrics_close_rect(lr);
                return Some(if rect_contains(close, x, y) { close } else { lr });
            }
        }
        if self.music_mini_visible() {
            let mr = self.music_mini_rect();
            if rect_contains(mr, x, y) {
                if let Some(hit) = aui_music::mini_hit_at(mr, x, y) {
                    return Some(aui_music::mini_hit_rect(mr, hit));
                }
                return Some(mr);
            }
        }
        None
    }

    #[cfg(feature = "music")]
    fn music_overlay_at(&self, x: u16, y: u16) -> bool {
        (self.music_desktop_lyrics_visible() && rect_contains(self.music_desktop_lyrics_rect(), x, y))
            || (self.music_mini_visible() && rect_contains(self.music_mini_rect(), x, y))
    }

    #[cfg(feature = "music")]
    fn music_set_mini_pointer(&mut self, x: u16, y: u16, dx: u16, dy: u16) -> bool {
        let area = self.max_rect();
        let w = aui_music::MINI_PLAYER_W;
        let h = aui_music::MINI_PLAYER_H;
        let nx = x.saturating_sub(dx).min(area.w.0.saturating_sub(w));
        let ny = y.saturating_sub(dy).min(area.h.0.saturating_sub(h));
        if self.music_mini_pos == Some((nx, ny)) {
            return false;
        }
        self.music_mini_pos = Some((nx, ny));
        true
    }

    #[cfg(feature = "music")]
    fn music_set_lyrics_pointer(&mut self, x: u16, y: u16, dx: u16, dy: u16) -> bool {
        let area = self.max_rect();
        let w = aui_music::DESKTOP_LYRICS_W;
        let h = aui_music::DESKTOP_LYRICS_H;
        let nx = x.saturating_sub(dx).min(area.w.0.saturating_sub(w));
        let ny = y.saturating_sub(dy).min(area.h.0.saturating_sub(h));
        if self.music_lyrics_pos == Some((nx, ny)) {
            return false;
        }
        self.music_lyrics_pos = Some((nx, ny));
        true
    }

    #[cfg(feature = "music")]
    fn music_app_click(&mut self, x: u16, y: u16) -> Update {
        let c = self.content_rect(App::Music);
        let before_lyrics = self.music.desktop_lyrics();
        if self.music.click(c, x, y) {
            let mut u = Update::one(c);
            if self.music.desktop_lyrics() != before_lyrics {
                // 播放栏桌面歌词开关：悬浮条出现/消失，补覆盖层脏区。
                u.push(self.music_desktop_lyrics_dirty());
            }
            return u;
        }
        Update::none()
    }

    #[cfg(not(feature = "music"))]
    fn music_app_click(&mut self, x: u16, y: u16) -> Update {
        let _ = (x, y);
        Update::none()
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
