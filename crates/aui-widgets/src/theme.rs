//! **ADR-461**：设计令牌。
//!
//! ## 为什么要有这个文件
//!
//! AUI §8.2 模板要求「令牌：用到的 Theme 令牌（**不允许字面量**）」。
//!
//! 字面量的害处不是「不好看」，是「**改主题时漏改一处，而没有任何东西会告诉你**」。
//!
//! ## 值与 `theme.slint` 逐个对齐
//!
//! 本文件的每个常量都对应 `crates/host-ui/ui/theme/theme.slint` 里同名的
//! `property <color>`。`theme_tests::colors_match_theme_slint` 会逐个核对**文本**，
//! 所以两边漂了会当场红。

/// 色值常量（RGBA8888，**已预乘**）。
///
/// `aui_core::DrawCmd::FillRect` 要的是预乘后的 u32，
/// 而 `theme.slint` 写的是 `#RRGGBB` 或 `#RRGGBBAA`。
/// 本文件用**同一个十六进制值**，预乘在 `aui-render` 做。
pub mod color {
    /// `bg0`：最底层背景。
    pub const BG0: u32 = 0x07_0A_11;
    /// `bg1`：标题栏 / 侧栏。
    pub const BG1: u32 = 0x0E_12_1A;
    /// `bg2`：内容区 / 窗口底。
    pub const BG2: u32 = 0x12_17_22;
    /// `bg3`：悬停 / 输入框。
    pub const BG3: u32 = 0x1B_22_30;
    /// `line`：分隔线。
    pub const LINE: u32 = 0x23_2A_38;
    /// `line-focus`：聚焦边。
    pub const LINE_FOCUS: u32 = 0x3D_5A_FE;
    /// `card`：卡片底。
    pub const CARD: u32 = 0x17_1D_29;
    /// `tile`：行内图标块。
    pub const TILE: u32 = 0x28_31_42;
    /// `divider`：行内分隔线（**比 card 底明显**，否则等于没画）。
    pub const DIVIDER: u32 = 0x2B_34_46;
    /// `btn`：次级按钮。
    pub const BTN: u32 = 0x23_2B_3A;
    /// `btn-hover`：次级按钮悬停。
    pub const BTN_HOVER: u32 = 0x2C_35_47;
    /// `tx`：主文本。
    pub const TX: u32 = 0xED_F1_F8;
    /// `tx2`：次文本。
    pub const TX2: u32 = 0x9A_A5_B8;
    /// `tx3`：辅助文本。
    pub const TX3: u32 = 0x6B_76_86;
    /// `hi`：强调色（靵蓝）。
    pub const HI: u32 = 0x3D_5A_FE;
    /// `hi-d`：强调色按下。
    pub const HI_D: u32 = 0x2F_49_E0;
    /// `warn`：警告色。
    pub const WARN: u32 = 0xF5_A5_24;
    /// `on-hi`：强调底上的文字。
    pub const ON_HI: u32 = 0xFF_FF_FF;
    /// `glass`：毛玻璃底（带 alpha）。
    pub const GLASS: u32 = 0x3C_50_78_2E;
    /// `glass-edge`：毛玻璃边（带 alpha）。
    pub const GLASS_EDGE: u32 = 0xFF_FF_FF_33;
    /// `shadow`：阴影（带 alpha）。
    pub const SHADOW: u32 = 0x00_00_00_8C;
}

/// 度量常量（像素）。
pub mod metric {
    /// `bar-h`：任务栏高。
    pub const BAR_H: u16 = 36;
    /// `appbar-h`：应用栏高。
    pub const APPBAR_H: u16 = 88;
    /// `titlebar-h`：标题栏高。
    pub const TITLEBAR_H: u16 = 38;
    /// `radius-window`：窗口圆角。
    pub const RADIUS_WINDOW: u16 = 12;
}

/// **ADR-464**：把 `#RRGGBB` / `#RRGGBBAA` 字面预乘成 `DrawCmd` 要的 u32。
///
/// ## 为什么预乘要在这里而不在 `aui-render`
///
/// 预乘是「令牌 → 命令」的一部分（令牌写的是未预乘的 `#RRGGBBAA`），
/// 不是「命令 → 像素」的一部分。放错地方会让两层各自
/// 假设对方已经做了——然后两次乘以 alpha。
///
/// ## 算法
///
/// 与 `aui_render::Rgba8888::premultiply` **逐位相同**：`c * a / 255`（舍入到最近，
/// 用 `+127` 再 `/255`）。不同的取整会让同一个颜色在两层之间差 1，
/// 而那种差在像素对账里看不出来。
pub const fn premul(v: u32) -> u32 {
    let a = (v & 0xff) as u32;
    if a == 255 {
        return v;
    }
    if a == 0 {
        return 0;
    }
    let r = ((v >> 24) & 0xff) * a;
    let g = ((v >> 16) & 0xff) * a;
    let b = ((v >> 8) & 0xff) * a;
    // +127 再 /255 = 四舍五入（与 `aui-render` 一致）
    let r = (r + 127) / 255;
    let g = (g + 127) / 255;
    let b = (b + 127) / 255;
    (r << 24) | (g << 16) | (b << 8) | a
}
