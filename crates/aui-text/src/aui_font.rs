//! **ADR-804**：AUI 桌面比例字体资源（生成物，勿手改）。
//!
//! 生成器：`tools/gen_aui_ui_font.py --write`（Noto Sans SC OFL-1.1）。
//! 二进制布局：16 字节头 + 非 ASCII 码点表 `CP_COUNT × u32`
//! + Regular / SemiBold 各 `GLYPH_COUNT × 131` 字节记录。

pub(crate) const FONT_BYTES: &[u8] = include_bytes!("../assets/aui_ui_font.bin");

pub(crate) const ASCII_COUNT: usize = 95;
pub(crate) const CP_COUNT: usize = 3805;
pub(crate) const GLYPH_COUNT: usize = 3900;
pub(crate) const RECORD_SIZE: usize = 131;
pub(crate) const CP_OFFSET: usize = 16;
pub(crate) const WEIGHT_OFFSETS: [usize; 2] = [15236, 526136];
