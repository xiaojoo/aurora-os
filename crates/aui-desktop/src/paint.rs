//! AUI 桌面绘制：Fluent 2 / Windows 11 深色视觉（中性表面 + 轻量 Mica/Acrylic）。
//!
//! 约定：所有 `rgb(token)` 是不透明绘制色（`0xFFRRGGBB`）；需要半透明叠色时用
//! `argb(alpha, token)` 走 [`PixelTarget::blend_span`]。窗口正文通过 [`RoundClip`]
//! 裁到圆角内区，面板/菜单/卡片用扫描线圆角（整数 isqrt，无浮点、无堆分配）。

use aui_core::{PixelTarget, Rect};
use aui_text::{ui_glyph, FontWeight};

use crate::*;
use crate::editor_menu::*;
use crate::apps::settings::settings_sub_parent;
use crate::settings_input::*;

mod settings_pages;
pub(crate) mod taskbar;
#[cfg(test)]
mod alignment_tests;

// 与 host-ui theme.slint 同值的 32 位绘制色。
const C_BG0: u32 = rgb(T_BG0);
const C_BG1: u32 = rgb(T_BG1);
const C_BG2: u32 = rgb(T_BG2);
const C_BG3: u32 = rgb(T_BG3);
const C_LINE: u32 = rgb(T_LINE);
const C_LINE_FOCUS: u32 = rgb(T_LINE_FOCUS);
const C_CARD: u32 = rgb(T_CARD);
/// host-ui `Theme.tile`（#283142）：侧栏行悬停底色与行内图标底。
const C_TILE: u32 = rgb(0x28_31_42);
const C_BTN: u32 = rgb(T_BTN);
const C_BTN_HOVER: u32 = rgb(T_BTN_HOVER);
const C_DIVIDER: u32 = argb(0x66, T_DIVIDER);
const C_TX: u32 = rgb(T_TX);
const C_TX2: u32 = rgb(T_TX2);
const C_TX3: u32 = rgb(T_TX3);
const C_WARN: u32 = rgb(T_WARN);
const C_GLASS_INK: u32 = rgb(T_GLASS_INK);
// 终端默认浅色主题（白色正文 + 浅灰 tab 栏，ADR-814 §37）。
const C_TERM_BG: u32 = rgb(T_TERM_BG);
const C_TERM_TX: u32 = rgb(0x1F_23_28);
const C_TERM_TABBAR: u32 = rgb(0xF2_F3_F5);
const C_TERM_TAB_HOVER: u32 = rgb(0xE4_E7_EC);
const C_TERM_TAB_TX: u32 = rgb(0x1F_23_28);
const C_TERM_TAB_TX2: u32 = rgb(0x5F_67_73);
// 终端文本选区（浅色主题：浅蓝底 + 深字）。
const C_TERM_SEL_BG: u32 = rgb(0xB3_D7_FF);
const C_TERM_SEL_TX: u32 = rgb(0x1F_23_28);

/// 独立终端窗口调色板：浅色白色默认 + 深色 VS Code 终端（#1E1E1E 底、#CCCCCC 字）。
#[derive(Copy, Clone)]
struct TermPalette {
    bg: u32,
    tx: u32,
    tabbar: u32,
    tab_hover: u32,
    tab_tx: u32,
    tab_tx2: u32,
    close_hover: u32,
    plus_disabled: u32,
    sel_bg: u32,
    sel_tx: u32,
    // 「终端设置」弹窗（随终端背景主题明暗切换）。
    dialog_bg: u32,
    dialog_border: u32,
    dialog_fg: u32,
    dialog_muted: u32,
    card_bg: u32,
    card_hover: u32,
    card_sel_bg: u32,
    card_border: u32,
    accent: u32,
    close_hover_bg: u32,
}

const TERM_LIGHT: TermPalette = TermPalette {
    bg: C_TERM_BG,
    tx: C_TERM_TX,
    tabbar: C_TERM_TABBAR,
    tab_hover: C_TERM_TAB_HOVER,
    tab_tx: C_TERM_TAB_TX,
    tab_tx2: C_TERM_TAB_TX2,
    close_hover: rgb(0xD9_DD_E4),
    plus_disabled: rgb(0xB0_B6_C0),
    sel_bg: C_TERM_SEL_BG,
    sel_tx: C_TERM_SEL_TX,
    dialog_bg: rgb(0xFF_FF_FF),
    dialog_border: rgb(0xD0_D7_DE),
    dialog_fg: rgb(0x1F_23_28),
    dialog_muted: rgb(0x5F_67_73),
    card_bg: rgb(0xF6_F8_FA),
    card_hover: rgb(0xEE_F1_F4),
    card_sel_bg: rgb(0xEA_F4_FD),
    card_border: rgb(0xD0_D7_DE),
    accent: rgb(0x00_78_D4),
    close_hover_bg: rgb(0xEC_EF_F3),
};

/// VS Code Dark+ 终端：背景 #1E1E1E、前景 #CCCCCC、绿 #23D18B、选区 #264F78。
const TERM_DARK: TermPalette = TermPalette {
    bg: rgb(0x1E_1E_1E),
    tx: rgb(0xCC_CC_CC),
    tabbar: rgb(0x25_25_26),
    tab_hover: rgb(0x2D_2D_2D),
    tab_tx: rgb(0xFF_FF_FF),
    tab_tx2: rgb(0x9D_9D_9D),
    close_hover: rgb(0x37_37_3D),
    plus_disabled: rgb(0x5A_5A_5A),
    sel_bg: rgb(0x26_4F_78),
    sel_tx: rgb(0xFF_FF_FF),
    dialog_bg: rgb(0x25_25_26),
    dialog_border: rgb(0x45_45_45),
    dialog_fg: rgb(0xF0_F0_F0),
    dialog_muted: rgb(0x9D_9D_9D),
    card_bg: rgb(0x2D_2D_2D),
    card_hover: rgb(0x33_33_33),
    card_sel_bg: rgb(0x1F_3A_52),
    card_border: rgb(0x45_45_45),
    accent: rgb(0x00_7A_CC),
    close_hover_bg: rgb(0x3A_3A_3A),
};

fn termpal(d: &Desktop) -> TermPalette {
    if d.term_theme == 1 { TERM_DARK } else { TERM_LIGHT }
}
const C_WHITE: u32 = 0xFFFF_FFFF;
const C_RED_LINE: u32 = rgb(0xF1_70_7B);
const C_GREEN: u32 = rgb(0x6C_CC_5A);
/// Win11 Fluent 二级悬停填充（白 7%）。
const C_FLUENT_HOVER: u32 = 0x12FF_FFFF;
/// Win11 Fluent 一级悬停填充（白 10%）。
const C_FLUENT_HOVER2: u32 = 0x1AFF_FFFF;
/// Win11 Fluent 细描边（白 8%）。
const C_FLUENT_STROKE: u32 = 0x14FF_FFFF;

const WALLPAPER_RAW: &[u8; 3_072_000] = include_bytes!("../assets/wallpaper-1280x800.rgb");

// ---------------------------------------------------------------------------
// 基础数学 / 矩形填充
// ---------------------------------------------------------------------------

fn isqrt(n: u32) -> u32 {
    if n < 2 {
        return n;
    }
    let mut x = 1u32 << (32 - n.leading_zeros()).div_ceil(2);
    loop {
        let y = (x + n / x) >> 1;
        if y >= x {
            return x;
        }
        x = y;
    }
}

fn corner_inset(rad: u16, row: u16, h: u16) -> u16 {
    if rad == 0 || h == 0 || row >= h {
        return 0;
    }
    let k = row.min(h - 1 - row);
    if k >= rad {
        return 0;
    }
    let r = rad as u32;
    let d2 = 2 * r - 2 * k as u32 - 1;
    let q = 4 * r * r - d2 * d2;
    let s = isqrt(q);
    (((2 * r - s).div_ceil(2)) as u16).min(rad)
}

fn row_span(r: Rect, rad: u16, y: u16) -> Option<(u16, u16)> {
    if y < r.origin.y.0 || y >= r.origin.y.0.saturating_add(r.h.0) || r.w.0 == 0 {
        return None;
    }
    let ins = corner_inset(rad, y - r.origin.y.0, r.h.0).min(r.w.0 / 2);
    Some((
        r.origin.x.0.saturating_add(ins),
        r.origin.x.0.saturating_add(r.w.0).saturating_sub(ins),
    ))
}

fn fill_rect<T: PixelTarget>(t: &mut T, r: Rect, color: u32) {
    if r.w.0 == 0 || r.h.0 == 0 {
        return;
    }
    let x0 = r.origin.x.0;
    let x1 = x0.saturating_add(r.w.0);
    let y0 = r.origin.y.0;
    let y1 = y0.saturating_add(r.h.0);
    let mut y = y0;
    while y < y1 {
        t.fill_span(y, x0, x1, color);
        y += 1;
    }
}

fn blend_rect<T: PixelTarget>(t: &mut T, r: Rect, argb: u32) {
    if r.w.0 == 0 || r.h.0 == 0 {
        return;
    }
    let x0 = r.origin.x.0;
    let x1 = x0.saturating_add(r.w.0);
    let y0 = r.origin.y.0;
    let y1 = y0.saturating_add(r.h.0);
    let mut y = y0;
    while y < y1 {
        t.blend_span(y, x0, x1, argb);
        y += 1;
    }
}

fn norm_rad(r: Rect, rad: u16) -> u16 {
    rad.min(r.w.0 / 2).min(r.h.0 / 2)
}

/// 圆角矩形解析 SDF 参数：`rrect_sd8` 内用 `x0+x1` 表示两倍圆心，
/// 这里存 8 倍坐标，使距离结果为 1/16 像素单位。
struct RoundSdf {
    x0q: i32,
    y0q: i32,
    x1q: i32,
    y1q: i32,
    radq: i32,
}

impl RoundSdf {
    fn new(r: Rect, rad: u16) -> Self {
        RoundSdf {
            x0q: 8 * r.origin.x.0 as i32,
            y0q: 8 * r.origin.y.0 as i32,
            x1q: 8 * (r.origin.x.0 as i32 + r.w.0 as i32),
            y1q: 8 * (r.origin.y.0 as i32 + r.h.0 as i32),
            radq: 8 * rad as i32,
        }
    }

    /// 圆角覆盖率：先用像素中心的 SDF 快速判定整格内/外，
    /// 只有跨越圆弧边界的像素才做 8×8 子采样积分（子采样点位于 1/8 像素小格中心，
    /// 0..255 共 65 级），避免单点 1/8 像素距离量化导致的小半径圆角阶梯感。
    /// 独立成函数避免子采样循环把绘制热路径的栈帧撑大。
    #[inline(never)]
    fn cov(&self, x: u16, y: u16) -> u8 {
        let cx16 = 16 * x as i32 + 8;
        let cy16 = 16 * y as i32 + 8;
        let sd16 = rrect_sd8(
            cx16, cy16, self.x0q, self.y0q, self.x1q, self.y1q, self.radq,
        );
        if sd16 >= 12 {
            return 0;
        }
        if sd16 <= -12 {
            return 255;
        }
        let mut hit = 0u32;
        let mut sy = 0i32;
        while sy < 8 {
            let py16 = 16 * y as i32 + 2 * sy + 1;
            let mut sx = 0i32;
            while sx < 8 {
                let px16 = 16 * x as i32 + 2 * sx + 1;
                if rrect_sd8(
                    px16, py16, self.x0q, self.y0q, self.x1q, self.y1q, self.radq,
                ) < 0
                {
                    hit += 1;
                }
                sx += 1;
            }
            sy += 1;
        }
        ((hit * 255 + 32) / 64) as u8
    }
}

fn paint_cov_px<T: PixelTarget>(t: &mut T, x: u16, y: u16, cov: u8, color: u32, blend: bool) {
    if cov == 0 {
        return;
    }
    if cov == 255 {
        if blend {
            t.blend_span(y, x, x + 1, color);
        } else {
            t.fill_span(y, x, x + 1, color);
        }
    } else {
        let c = if blend {
            color
        } else {
            0xFF00_0000 | (color & 0x00FF_FFFF)
        };
        blend_cov(t, x, y, cov, c);
    }
}

/// 画圆角矩形的一行：中间直段整段写出，圆角行用解析覆盖率处理左右边界像素。
fn paint_round_row<T: PixelTarget>(t: &mut T, r: Rect, rad: u16, y: u16, color: u32, blend: bool) {
    let y0 = r.origin.y.0;
    let y1 = y0.saturating_add(r.h.0);
    if r.w.0 == 0 || y < y0 || y >= y1 {
        return;
    }
    let (sw, sh) = t.size();
    if y >= sh.0 {
        return;
    }
    let x0 = r.origin.x.0;
    let x1 = x0.saturating_add(r.w.0).min(sw.0);
    if x1 <= x0 {
        return;
    }
    let rad = norm_rad(r, rad);
    let k = (y - y0).min(y1 - 1 - y);
    if rad == 0 || k >= rad {
        if blend {
            t.blend_span(y, x0, x1, color);
        } else {
            t.fill_span(y, x0, x1, color);
        }
        return;
    }
    let geom = RoundSdf::new(r, rad);
    let cand_lo = x0.saturating_sub(1);
    let cand_hi = x1.saturating_add(1).min(sw.0);
    let mut l = cand_lo;
    while l < cand_hi && geom.cov(l, y) < 255 {
        l += 1;
    }
    let fs = l;
    let mut rp = cand_hi;
    while rp > fs && geom.cov(rp - 1, y) < 255 {
        rp -= 1;
    }
    let fe = rp;
    let mut x = cand_lo;
    while x < fs {
        let cov = geom.cov(x, y);
        if cov > 0 {
            paint_cov_px(t, x, y, cov, color, blend);
        }
        x += 1;
    }
    if fe > fs {
        if blend {
            t.blend_span(y, fs, fe, color);
        } else {
            t.fill_span(y, fs, fe, color);
        }
    }
    let mut x = fe;
    while x < cand_hi {
        let cov = geom.cov(x, y);
        if cov > 0 {
            paint_cov_px(t, x, y, cov, color, blend);
        }
        x += 1;
    }
}

fn fill_round<T: PixelTarget>(t: &mut T, r: Rect, rad: u16, color: u32) {
    let y0 = r.origin.y.0;
    let y1 = y0.saturating_add(r.h.0);
    let (_, sh) = t.size();
    let y_end = y1.min(sh.0);
    let mut y = y0;
    while y < y_end {
        paint_round_row(t, r, rad, y, color, false);
        y += 1;
    }
}

/// 圆角卡片内部被后续 `fill_rect`（正文/行高亮等）盖掉的底角，按圆角轮廓把溢出部分蒙回窗口底色。
/// 只处理底部左右两个 `rad × rad` 角区，不重画卡面本身的圆角。
fn mask_bottom_round_corners<T: PixelTarget>(t: &mut T, r: Rect, rad: u16, bg: u32) {
    if r.w.0 == 0 || r.h.0 == 0 {
        return;
    }
    let rad = norm_rad(r, rad);
    if rad == 0 {
        return;
    }
    let (sw, sh) = t.size();
    let x0 = r.origin.x.0;
    let x1 = x0.saturating_add(r.w.0).min(sw.0);
    let y0 = r.origin.y.0;
    let y1 = y0.saturating_add(r.h.0).min(sh.0);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let geom = RoundSdf::new(r, rad);
    let y_start = y1.saturating_sub(rad).max(y0);
    let mut y = y_start;
    while y < y1 {
        let mut x = x0;
        let left_end = x0.saturating_add(rad).min(x1);
        while x < left_end {
            let cov = geom.cov(x, y);
            if cov < 255 {
                t.blend_span(y, x, x + 1, argb(255 - cov, bg));
            }
            x += 1;
        }
        let mut x = x1.saturating_sub(rad).max(x0);
        while x < x1 {
            let cov = geom.cov(x, y);
            if cov < 255 {
                t.blend_span(y, x, x + 1, argb(255 - cov, bg));
            }
            x += 1;
        }
        y += 1;
    }
}

fn blend_round<T: PixelTarget>(t: &mut T, r: Rect, rad: u16, argb_c: u32) {
    let y0 = r.origin.y.0;
    let y1 = y0.saturating_add(r.h.0);
    let (_, sh) = t.size();
    let y_end = y1.min(sh.0);
    let mut y = y0;
    while y < y_end {
        paint_round_row(t, r, rad, y, argb_c, true);
        y += 1;
    }
}

fn round_rect<T: PixelTarget>(t: &mut T, r: Rect, rad: u16, color: u32, blend: bool) {
    if blend {
        blend_round(t, r, rad, color);
    } else {
        fill_round(t, r, rad, 0xFF00_0000 | (color & 0x00FF_FFFF));
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_ring_range<T: PixelTarget>(
    t: &mut T,
    y: u16,
    lo: u16,
    hi: u16,
    outer: &RoundSdf,
    inner: Option<&RoundSdf>,
    color: u32,
    blend: bool,
) {
    let mut x = lo;
    while x < hi {
        let oc = outer.cov(x, y);
        if oc > 0 {
            let ic = inner.map_or(0, |g| g.cov(x, y));
            let cov = ((oc as u32 * (255 - ic as u32) + 127) / 255) as u8;
            if cov > 0 {
                paint_cov_px(t, x, y, cov, color, blend);
            }
        }
        x += 1;
    }
}

/// 圆角描边环（1px 或任意粗）：只画环带，不覆盖内部；内外缘都按 SDF 覆盖率抗锯齿。
fn stroke_round<T: PixelTarget>(t: &mut T, r: Rect, rad: u16, thick: u16, color: u32, blend: bool) {
    if r.w.0 == 0 || r.h.0 == 0 || thick == 0 {
        return;
    }
    let rad = norm_rad(r, rad);
    let inner = Rect {
        origin: aui_core::Point {
            x: aui_core::Px(r.origin.x.0.saturating_add(thick)),
            y: aui_core::Px(r.origin.y.0.saturating_add(thick)),
        },
        w: aui_core::Px(r.w.0.saturating_sub(thick * 2)),
        h: aui_core::Px(r.h.0.saturating_sub(thick * 2)),
    };
    let irad = rad.saturating_sub(thick);
    let color = if blend {
        color
    } else {
        0xFF00_0000 | (color & 0x00FF_FFFF)
    };
    let outer = RoundSdf::new(r, rad);
    let inner_valid = inner.w.0 > 0 && inner.h.0 > 0;
    let inner_sdf = if inner_valid {
        Some(RoundSdf::new(inner, irad))
    } else {
        None
    };
    let (sw, sh) = t.size();
    let y0 = r.origin.y.0;
    let y1 = y0.saturating_add(r.h.0).min(sh.0);
    let mut y = y0;
    while y < y1 {
        let Some((oa, ob)) = row_span(r, rad, y) else {
            y += 1;
            continue;
        };
        let isp = if inner_valid {
            row_span(inner, irad, y)
        } else {
            None
        };
        match isp {
            Some((ia, ib)) if ib > ia => {
                let left_end = ia.saturating_add(1).min(sw.0);
                let right_start = ib.saturating_sub(1);
                if left_end > right_start {
                    paint_ring_range(
                        t,
                        y,
                        oa.saturating_sub(1),
                        ob.saturating_add(1).min(sw.0),
                        &outer,
                        inner_sdf.as_ref(),
                        color,
                        blend,
                    );
                } else {
                    paint_ring_range(
                        t,
                        y,
                        oa.saturating_sub(1),
                        left_end,
                        &outer,
                        inner_sdf.as_ref(),
                        color,
                        blend,
                    );
                    paint_ring_range(
                        t,
                        y,
                        right_start,
                        ob.saturating_add(1).min(sw.0),
                        &outer,
                        inner_sdf.as_ref(),
                        color,
                        blend,
                    );
                }
            }
            _ => paint_ring_range(
                t,
                y,
                oa.saturating_sub(1),
                ob.saturating_add(1).min(sw.0),
                &outer,
                inner_sdf.as_ref(),
                color,
                blend,
            ),
        }
        y += 1;
    }
}

fn fill_circle<T: PixelTarget>(t: &mut T, cx: u16, cy: u16, r: u16, color: u32) {
    let col = 0xFF00_0000 | (color & 0x00FF_FFFF);
    if r == 0 {
        t.fill_span(cy, cx, cx.saturating_add(1), col);
        return;
    }
    let (sw, sh) = t.size();
    let cx8 = 8 * cx as i32 + 4;
    let cy8 = 8 * cy as i32 + 4;
    let r8 = 8 * r as i32;
    let x_min = cx as i32 - r as i32 - 1;
    let x_max = cx as i32 + r as i32 + 1;
    let y_min = cy as i32 - r as i32 - 1;
    let y_max = cy as i32 + r as i32 + 1;
    let mut py = y_min;
    while py <= y_max {
        if py >= 0 && py < sh.0 as i32 {
            let dy8 = 8 * py + 4 - cy8;
            let mut px = x_min;
            while px <= x_max {
                if px >= 0 && px < sw.0 as i32 {
                    let dx8 = 8 * px + 4 - cx8;
                    let dist8 = isqrt((dx8 * dx8 + dy8 * dy8) as u32) as i32;
                    let cov = cov8(dist8 - r8);
                    if cov > 0 {
                        paint_cov_px(t, px as u16, py as u16, cov, col, false);
                    }
                }
                px += 1;
            }
        }
        py += 1;
    }
}

fn stroke_circle<T: PixelTarget>(t: &mut T, cx: u16, cy: u16, r: u16, thick: u16, color: u32) {
    let rr = rect(
        cx.saturating_sub(r),
        cy.saturating_sub(r),
        r * 2 + 1,
        r * 2 + 1,
    );
    stroke_round(t, rr, r, thick, color, false);
}

// ---------------------------------------------------------------------------
// 圆角裁剪目标（把窗口正文裁到圆角内区）
// ---------------------------------------------------------------------------

struct RoundClip<'a, T: PixelTarget> {
    inner: &'a mut T,
    r: Rect,
    rad: u16,
}

impl<'a, T: PixelTarget> RoundClip<'a, T> {
    fn new(inner: &'a mut T, r: Rect, rad: u16) -> Self {
        RoundClip { inner, r, rad }
    }

    fn paint_pixel(&mut self, y: u16, x: u16, cov: u8, color: u32, blend: bool) {
        if cov == 0 {
            return;
        }
        if cov == 255 {
            if blend {
                self.inner.blend_span(y, x, x + 1, color);
            } else {
                self.inner.fill_span(y, x, x + 1, color);
            }
            return;
        }
        let base_a = color >> 24;
        let a = if blend {
            if base_a == 0 {
                return;
            }
            (base_a * cov as u32 + 127) / 255
        } else if base_a == 0 {
            0
        } else {
            (base_a * cov as u32 + 127) / 255
        };
        if a == 0 {
            return;
        }
        let px = (a << 24) | (color & 0x00FF_FFFF);
        if a >= 255 {
            self.inner.fill_span(y, x, x + 1, px);
        } else {
            self.inner.blend_span(y, x, x + 1, px);
        }
    }

    fn paint_span(&mut self, y: u16, x0: u16, x1: u16, color: u32, blend: bool) {
        if x1 <= x0 || self.r.w.0 == 0 || self.r.h.0 == 0 {
            return;
        }
        let y0 = self.r.origin.y.0;
        let y1 = y0.saturating_add(self.r.h.0);
        if y < y0 || y >= y1 {
            return;
        }
        let rad = norm_rad(self.r, self.rad);
        let Some((a, b)) = row_span(self.r, rad, y) else {
            return;
        };
        let (sw, _) = self.inner.size();
        let k = (y - y0).min(y1 - 1 - y);
        if rad == 0 || k >= rad {
            let lo = x0.max(a);
            let hi = x1.min(b).min(sw.0);
            if hi > lo {
                if blend {
                    self.inner.blend_span(y, lo, hi, color);
                } else {
                    self.inner.fill_span(y, lo, hi, color);
                }
            }
            return;
        }
        let geom = RoundSdf::new(self.r, rad);
        let cand_lo = a.saturating_sub(1);
        let cand_hi = b.saturating_add(1).min(sw.0);
        let mut l = cand_lo;
        while l < cand_hi && geom.cov(l, y) < 255 {
            l += 1;
        }
        let fs = l;
        let mut rp = cand_hi;
        while rp > fs && geom.cov(rp - 1, y) < 255 {
            rp -= 1;
        }
        let fe = rp;
        let mut x = x0.max(cand_lo);
        let hi = x1.min(fs);
        while x < hi {
            let cov = geom.cov(x, y);
            self.paint_pixel(y, x, cov, color, blend);
            x += 1;
        }
        let lo = x0.max(fs);
        let hi = x1.min(fe);
        if hi > lo {
            if blend {
                self.inner.blend_span(y, lo, hi, color);
            } else {
                self.inner.fill_span(y, lo, hi, color);
            }
        }
        let mut x = x0.max(fe);
        let hi = x1.min(cand_hi);
        while x < hi {
            let cov = geom.cov(x, y);
            self.paint_pixel(y, x, cov, color, blend);
            x += 1;
        }
    }
}

impl<T: PixelTarget> PixelTarget for RoundClip<'_, T> {
    fn size(&self) -> (aui_core::Px, aui_core::Px) {
        self.inner.size()
    }

    fn read_pixel(&self, x: u16, y: u16) -> Option<u32> {
        let (a, b) = row_span(self.r, self.rad, y)?;
        if x >= a && x < b {
            self.inner.read_pixel(x, y)
        } else {
            None
        }
    }

    fn fill_span(&mut self, y: u16, x0: u16, x1: u16, rgba: u32) {
        self.paint_span(y, x0, x1, rgba, false);
    }

    fn blend_span(&mut self, y: u16, x0: u16, x1: u16, argb_c: u32) {
        self.paint_span(y, x0, x1, argb_c, true);
    }
}

// ---------------------------------------------------------------------------
// 文本（4bit alpha 字形 × 整数 scale，带 alpha 混合）
// ---------------------------------------------------------------------------

fn glyph_char(c: char) -> char {
    match c {
        '×' => 'x',
        '÷' => '/',
        '−' => '-',
        '·' => '.',
        '—' => '-',
        '…' => '.',
        '°' => 'o',
        '“' | '”' => '"',
        '‘' | '’' => '\'',
        '→' => '>',
        _ => c,
    }
}

fn resolve_glyph(c: char, weight: FontWeight) -> aui_text::GlyphRows {
    if let Some(g) = ui_glyph(c, weight) {
        return g;
    }
    let alt = glyph_char(c);
    if alt != c {
        if let Some(g) = ui_glyph(alt, weight) {
            return g;
        }
    }
    aui_text::ui_fallback(c)
}

fn char_advance(c: char, weight: FontWeight) -> u16 {
    resolve_glyph(c, weight).advance() as u16
}

fn text_w_weight(s: &str, scale: u16, weight: FontWeight) -> u16 {
    let mut w = 0u32;
    for c in s.chars() {
        w += char_advance(c, weight) as u32 * scale as u32;
    }
    w.min(u16::MAX as u32) as u16
}

pub(crate) fn text_w(s: &str, scale: u16) -> u16 {
    text_w_weight(s, scale, FontWeight::Regular)
}

/// ADR-851：历史页紧凑控件统一圆角，与「此刻 / 区间」分段控件外框的 4px 圆角一致。
pub(crate) const MON_CTRL_RADIUS: u16 = 4;

/// 字符串实际墨迹在 16 行 AUI 字形位图中的纵向范围（含抗锯齿边缘）。
fn text_ink_bounds(s: &str) -> Option<(u16, u16)> {
    text_ink_bounds_weight(s, FontWeight::Regular)
}

/// 指定字重的 16 行字形位图墨迹纵向范围（供缩放文字按真实墨迹居中）。
fn text_ink_bounds_weight(s: &str, weight: FontWeight) -> Option<(u16, u16)> {
    let mut top = 16u16;
    let mut bottom = 0u16;
    let mut any = false;
    for ch in s.chars() {
        let g = resolve_glyph(ch, weight);
        let w = g.width();
        let mut row = 0usize;
        while row < 16 {
            let mut ink = false;
            let mut col = 0u8;
            while col < w {
                if g.alpha(row, col) > 0 {
                    ink = true;
                    break;
                }
                col += 1;
            }
            if ink {
                let r = row as u16;
                if r < top {
                    top = r;
                }
                if r > bottom {
                    bottom = r;
                }
                any = true;
            }
            row += 1;
        }
    }
    if any {
        Some((top, bottom))
    } else {
        None
    }
}

/// 把字符串的墨迹包围盒在 `[top, top+h)` 行盒内垂直居中，返回 draw_text 的起点 y。
pub(crate) fn text_vcenter_y(top: u16, h: u16, s: &str) -> u16 {
    if let Some((it, ib)) = text_ink_bounds(s) {
        let ink_h = ib.saturating_sub(it).saturating_add(1);
        top.saturating_add(h.saturating_sub(ink_h) / 2)
            .saturating_sub(it)
    } else {
        top.saturating_add(h.saturating_sub(16) / 2)
    }
}

pub(crate) fn draw_text<T: PixelTarget>(
    t: &mut T,
    x: u16,
    y: u16,
    s: &str,
    color: u32,
    scale: u16,
) {
    draw_text_weight(t, x, y, s, color, scale, FontWeight::Regular)
}

fn draw_text_weight<T: PixelTarget>(
    t: &mut T,
    x: u16,
    y: u16,
    s: &str,
    color: u32,
    scale: u16,
    weight: FontWeight,
) {
    draw_text_clipped_weight(t, x, y, s, color, scale, None, weight)
}

fn draw_text_clipped<T: PixelTarget>(
    t: &mut T,
    x: u16,
    y: u16,
    s: &str,
    color: u32,
    scale: u16,
    max_x: Option<u16>,
) {
    draw_text_clipped_weight(t, x, y, s, color, scale, max_x, FontWeight::Regular)
}

/// 单行标题按可用宽度裁剪：放得下就原样画，放不下就用 `...` 省略，保证右侧关闭 `×` 不被遮挡。
fn draw_text_ellipsis<T: PixelTarget>(
    t: &mut T,
    x: u16,
    y: u16,
    s: &str,
    color: u32,
    scale: u16,
    max_x: u16,
) {
    if x >= max_x || scale == 0 {
        return;
    }
    let avail = (max_x - x) as u32;
    if text_w_weight(s, scale, FontWeight::Regular) as u32 <= avail {
        draw_text_clipped(t, x, y, s, color, scale, Some(max_x));
        return;
    }
    let ell = "...";
    let ell_w = text_w_weight(ell, scale, FontWeight::Regular) as u32;
    if avail <= ell_w {
        draw_text_clipped(t, x, y, ell, color, scale, Some(max_x));
        return;
    }
    let budget = avail - ell_w;
    let mut used = 0u32;
    let mut cut = 0usize;
    for (idx, ch) in s.char_indices() {
        let cw = char_advance(ch, FontWeight::Regular) as u32 * scale as u32;
        if used + cw > budget {
            break;
        }
        used += cw;
        cut = idx + ch.len_utf8();
    }
    draw_text_clipped(t, x, y, &s[..cut], color, scale, Some(max_x));
    draw_text_clipped(t, x.saturating_add(used as u16), y, ell, color, scale, Some(max_x));
}

#[allow(clippy::too_many_arguments)]
fn draw_text_clipped_weight<T: PixelTarget>(
    t: &mut T,
    x: u16,
    y: u16,
    s: &str,
    color: u32,
    scale: u16,
    max_x: Option<u16>,
    weight: FontWeight,
) {
    let base_a = {
        let a = (color >> 24) & 0xFF;
        if a == 0 {
            255
        } else {
            a
        }
    };
    let rgb_c = color & 0x00FF_FFFF;
    let mut cx = x as u32;
    let limit = max_x.map(|m| m as u32).unwrap_or(u16::MAX as u32);
    if scale == 0 {
        return;
    }
    if scale == 1 {
        for ch in s.chars() {
            let rows = resolve_glyph(ch, weight);
            let gw = rows.width() as i32;
            let left = rows.left() as i32;
            let adv = rows.advance() as u32;
            let mut row = 0u16;
            while row < 16 {
                let py = ((y as u32) + row as u32).min(u16::MAX as u32) as u16;
                let mut col = 0i32;
                while col < gw {
                    let a4 = rows.alpha(row as usize, col as u8);
                    let mut col2 = col + 1;
                    while col2 < gw && rows.alpha(row as usize, col2 as u8) == a4 {
                        col2 += 1;
                    }
                    if a4 > 0 {
                        // SVG/cursor 坐标允许左偏（SemiBold 的 -1px overhang）为负。
                        let gx0 = cx as i64 + left as i64 + col as i64;
                        let gx1 = cx as i64 + left as i64 + col2 as i64;
                        let sx0 = gx0.max(0);
                        let sx1 = gx1.min(limit as i64).max(0);
                        if sx0 < sx1 && sx1 <= u16::MAX as i64 {
                            let ga = (a4 as u32 * 17 + 8).min(255);
                            let a = (ga * base_a + 127) / 255;
                            let argb_c = (a << 24) | rgb_c;
                            t.blend_span(py, sx0 as u16, sx1 as u16, argb_c);
                        }
                    }
                    col = col2;
                }
                row += 1;
            }
            cx = cx.saturating_add(adv);
            if cx >= limit {
                break;
            }
        }
        return;
    }
    // ADR-801：scale > 1（时钟/大标题/仪表卡大字）用定点重采样，
    // scale == 1 路径保持不变、零回归。ADR-836：双线性会把 16 行位图的笔画边缘摊宽，
    // 改为 Catmull-Rom 双三次 + 对称对比增益，消除放大后的发虚感。
    draw_text_scaled_aa(t, cx, y, s, rgb_c, base_a, scale, limit, weight);
}

fn scaled_sample(rows: aui_text::GlyphRows, sy: i32, sx: i32) -> i32 {
    if !(0..16).contains(&sy) || !(0..rows.width() as i32).contains(&sx) {
        return 0;
    }
    rows.alpha(sy as usize, sx as u8) as i32 * 17
}

/// Catmull-Rom 双三次核权重（Q8，和≈256）；`t / d` 为 `[0, 1)` 的小数偏移。
fn cubic_weights_q8(t: i32, d: i32) -> [i32; 4] {
    let d2 = d * d;
    let d3 = d2 * d;
    let t2 = t * t;
    let t3 = t2 * t;
    [
        (-128 * t3 + 256 * t2 * d - 128 * t * d2) / d3,
        (384 * t3 - 640 * t2 * d + 256 * d3) / d3,
        (-384 * t3 + 512 * t2 * d + 128 * t * d2) / d3,
        (128 * t3 - 128 * t2 * d) / d3,
    ]
}

/// 放大文字覆盖率的对称对比增益（ADR-836）：中间调不动，压掉低覆盖灰边、拉陡过渡。
fn sharpen_scaled_coverage(v: i32) -> i32 {
    let c = 128 + ((v - 128) * 3) / 2;
    c.clamp(0, 255)
}

#[allow(clippy::too_many_arguments)]
fn draw_text_scaled_aa<T: PixelTarget>(
    t: &mut T,
    mut cx: u32,
    y: u16,
    s: &str,
    rgb_c: u32,
    base_a: u32,
    scale: u16,
    limit: u32,
    weight: FontWeight,
) {
    let scale_i = scale as i32;
    let dn = 2 * scale_i;
    for ch in s.chars() {
        let rows = resolve_glyph(ch, weight);
        let left = rows.left() as i32;
        let adv = rows.advance() as i32;
        let out_w = adv * scale_i;
        let out_h = 16 * scale_i;
        let mut dy = 0i32;
        while dy < out_h {
            let nm_y = 2 * dy + 1 - scale_i;
            let sy0 = nm_y.div_euclid(dn);
            let wy = nm_y.rem_euclid(dn);
            let wyw = cubic_weights_q8(wy, dn);
            let yy = y as u32 + dy as u32;
            if yy > u16::MAX as u32 {
                dy += 1;
                continue;
            }
            let mut dx = 0i32;
            let mut run_start = 0u32;
            let mut run_val: i32 = -1;
            while dx <= out_w {
                let val = if dx < out_w {
                    let nm_x = 2 * dx + 1 - scale_i;
                    let local_x = nm_x - left * dn;
                    let sx0 = local_x.div_euclid(dn);
                    let wx = local_x.rem_euclid(dn);
                    let wxw = cubic_weights_q8(wx, dn);
                    let mut acc = 0i32;
                    let mut j = 0i32;
                    while j < 4 {
                        let sy = sy0 - 1 + j;
                        let mut rowv = 0i32;
                        let mut i = 0i32;
                        while i < 4 {
                            rowv += scaled_sample(rows, sy, sx0 - 1 + i) * wxw[i as usize];
                            i += 1;
                        }
                        acc += rowv * wyw[j as usize];
                        j += 1;
                    }
                    sharpen_scaled_coverage((acc + 32768) >> 16)
                } else {
                    -1
                };
                if val != run_val {
                    if run_val > 0 {
                        let dx_u = dx as u32;
                        let sx0 = cx + run_start;
                        let mut sx1 = cx + dx_u;
                        if sx0 < limit {
                            if sx1 > limit {
                                sx1 = limit;
                            }
                            if sx1 > sx0 {
                                let ga = (run_val as u32).min(255);
                                let a = (ga * base_a + 127) / 255;
                                let argb_c = (a << 24) | rgb_c;
                                t.blend_span(yy as u16, sx0 as u16, sx1 as u16, argb_c);
                            }
                        }
                    }
                    run_start = dx as u32;
                    run_val = val;
                }
                dx += 1;
            }
            dy += 1;
        }
        cx = cx.saturating_add((out_w as u32).min(u16::MAX as u32));
        if cx >= limit {
            return;
        }
    }
}

fn draw_text_right<T: PixelTarget>(t: &mut T, right: u16, y: u16, s: &str, color: u32, scale: u16) {
    let w = text_w(s, scale);
    draw_text(t, right.saturating_sub(w), y, s, color, scale);
}

fn draw_text_center<T: PixelTarget>(t: &mut T, cx: u16, y: u16, s: &str, color: u32, scale: u16) {
    let w = text_w(s, scale);
    draw_text(t, cx.saturating_sub(w / 2), y, s, color, scale);
}

/// Fluent Semibold：ADR-804 起直接使用真实 600 字重字形表，不再用 x+1 二次描画伪造。
fn draw_text_semi<T: PixelTarget>(t: &mut T, x: u16, y: u16, s: &str, color: u32, scale: u16) {
    draw_text_weight(t, x, y, s, color, scale, FontWeight::SemiBold);
}

fn fmt_u32(mut v: u32, out: &mut [u8; 12]) -> &str {
    let mut i = 12usize;
    loop {
        i -= 1;
        out[i] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 || i == 0 {
            break;
        }
    }
    core::str::from_utf8(&out[i..]).unwrap_or("")
}

/// 把字节数写成 `12.0 MiB` 形式（大文件状态栏用；<1 MiB 仍按 MiB 一位小数）。
fn push_mib<const N: usize>(buf: &mut [u8; N], n: &mut usize, bytes: u32) {
    let tenths = ((bytes as u64 * 10 + 524_288) / 1_048_576) as u32;
    let mut nb = [0u8; 12];
    push_bytes(buf, n, fmt_u32(tenths / 10, &mut nb));
    push_bytes(buf, n, ".");
    push_bytes(buf, n, fmt_u32(tenths % 10, &mut nb));
    push_bytes(buf, n, " MiB");
}

// ---------------------------------------------------------------------------
// 玻璃面板 / 阴影
// ---------------------------------------------------------------------------

/// 弹层缓动用的纵向平移绘制目标（把 y 偏移 `dy` 像素再写回底层）。
struct TranslateTarget<'a, T: PixelTarget> {
    inner: &'a mut T,
    dy: u16,
}

impl<'a, T: PixelTarget> TranslateTarget<'a, T> {
    fn new(inner: &'a mut T, dy: u16) -> Self {
        TranslateTarget { inner, dy }
    }
}

impl<T: PixelTarget> PixelTarget for TranslateTarget<'_, T> {
    fn size(&self) -> (aui_core::Px, aui_core::Px) {
        self.inner.size()
    }

    fn read_pixel(&self, x: u16, y: u16) -> Option<u32> {
        self.inner.read_pixel(x, y.checked_add(self.dy)?)
    }

    fn fill_span(&mut self, y: u16, x0: u16, x1: u16, rgba: u32) {
        self.inner
            .fill_span(y.saturating_add(self.dy), x0, x1, rgba);
    }

    fn blend_span(&mut self, y: u16, x0: u16, x1: u16, argb: u32) {
        self.inner
            .blend_span(y.saturating_add(self.dy), x0, x1, argb);
    }
}

/// 解析圆角矩形软阴影：按到圆角矩形的有符号距离计算高斯尾部近似，
/// 逐像素量化 alpha 后按扫描线游程混合，无堆、无浮点。
///
/// `spread` 是阴影可见外扩半径（像素），`off_y` 是向下偏移，`peak_alpha`
/// 是窗口/面板正下方被遮挡区域的目标浓度。边界处约为峰值的一半，向外按
/// 二次曲线衰减到 0；内部用 smoothstep 从半值升到峰值，保证半透明玻璃下
/// 也有连续阴影层次。
fn soft_shadow<T: PixelTarget>(
    t: &mut T,
    r: Rect,
    corner: u16,
    spread: u16,
    off_y: u16,
    peak_alpha: u8,
) {
    if r.w.0 == 0 || r.h.0 == 0 || spread == 0 || peak_alpha == 0 {
        return;
    }
    let (sw, sh) = t.size();
    let swi = sw.0 as i32;
    let shi = sh.0 as i32;
    let bx0 = r.origin.x.0 as i32;
    let by0 = r.origin.y.0 as i32 + off_y as i32;
    let bw = r.w.0 as i32;
    let bh = r.h.0 as i32;
    let sp = spread as i32;
    let xmin = (bx0 - sp).max(0);
    let xmax = (bx0 + bw + sp).min(swi);
    let ymin = (by0 - sp).max(0);
    let ymax = (by0 + bh + sp).min(shi);
    if xmin >= xmax || ymin >= ymax {
        return;
    }
    // 几何与 SDF 统一用 1/16 像素定点（16 单位/像素），避免半单位误差。
    let x0g = bx0 * 8;
    let y0g = by0 * 8;
    let wg = bw * 8;
    let hg = bh * 8;
    let cg = (corner as i32).min(r.w.0.min(r.h.0) as i32 / 2) * 8;
    let cg2 = cg * 2;
    let cxg2 = 2 * x0g + wg;
    let cyg2 = 2 * y0g + hg;
    let hxg2 = wg;
    let hyg2 = hg;
    let sp16 = sp * 16;
    let peak = peak_alpha as i32;
    let mut py = ymin;
    while py < ymax {
        let pyg2 = py * 16 + 8;
        let dy = (pyg2 - cyg2).abs();
        let qy = dy - (hyg2 - cg2);
        let mut run_a = 0i32;
        let mut run_x = xmin;
        let mut px = xmin;
        while px < xmax {
            let pxg2 = px * 16 + 8;
            let dx = (pxg2 - cxg2).abs();
            let qx = dx - (hxg2 - cg2);
            let outside = if qx > 0 && qy > 0 {
                isqrt((qx * qx + qy * qy) as u32) as i32
            } else {
                qx.max(0).max(qy.max(0))
            };
            let sd16 = outside + qx.max(qy).min(0) - cg2;
            let a = if sd16 <= 0 {
                let w = ((-sd16).min(sp16) * 256 / sp16) as u32;
                let sm = (w * w * (768 - 2 * w)) / (256 * 256);
                (peak * (128 + sm as i32 / 2)) / 256
            } else if sd16 >= sp16 {
                0
            } else {
                let u = 256 - sd16 * 256 / sp16;
                (peak * u * u) / (512 * 256)
            };
            if a != run_a {
                if run_a > 0 && px > run_x {
                    t.blend_span(py as u16, run_x as u16, px as u16, (run_a as u32) << 24);
                }
                run_a = a;
                run_x = px;
            }
            px += 1;
        }
        if run_a > 0 && xmax > run_x {
            t.blend_span(py as u16, run_x as u16, xmax as u16, (run_a as u32) << 24);
        }
        py += 1;
    }
}

// ADR-802：玻璃面板真实背景模糊。用两趟分隔式盒式模糊（横+纵为一趟）近似高斯，
// 全程整数、零堆、零浮点、零 unsafe；就地流式处理只需要一个 32 槽环形数组。
const GLASS_BLUR_RADIUS: i32 = 12;
const GLASS_BLUR_PASSES: usize = 2;
const BLUR_RING: usize = 32;

fn read_rgb<T: PixelTarget>(t: &T, x: u16, y: u16) -> u32 {
    t.read_pixel(x, y).unwrap_or(0) & 0x00FF_FFFF
}

fn pack_rgb_add(sr: &mut i32, sg: &mut i32, sb: &mut i32, p: u32, coeff: i32) {
    *sr += ((p >> 16) & 0xFF) as i32 * coeff;
    *sg += ((p >> 8) & 0xFF) as i32 * coeff;
    *sb += (p & 0xFF) as i32 * coeff;
}

fn pack_rgb_sub(sr: &mut i32, sg: &mut i32, sb: &mut i32, p: u32) {
    *sr -= ((p >> 16) & 0xFF) as i32;
    *sg -= ((p >> 8) & 0xFF) as i32;
    *sb -= (p & 0xFF) as i32;
}

fn pack_rgb(sr: i32, sg: i32, sb: i32, denom: i32) -> u32 {
    let r = ((sr + denom / 2) / denom).clamp(0, 255) as u32;
    let g = ((sg + denom / 2) / denom).clamp(0, 255) as u32;
    let b = ((sb + denom / 2) / denom).clamp(0, 255) as u32;
    0xFF00_0000 | (r << 16) | (g << 8) | b
}

fn in_round_pixel(r: Rect, rad: u16, x: u16, y: u16) -> bool {
    match row_span(r, rad, y) {
        Some((a, b)) => x >= a && x < b,
        None => false,
    }
}

fn box_blur_h<T: PixelTarget>(t: &mut T, r: Rect, rad: i32, mask: Rect, corner: u16) {
    if r.w.0 == 0 || r.h.0 == 0 || rad <= 0 || rad >= BLUR_RING as i32 {
        return;
    }
    let w = r.w.0 as i32;
    let x0 = r.origin.x.0;
    let y0 = r.origin.y.0;
    let h = r.h.0 as i32;
    let denom = 2 * rad + 1;
    let mut pending = [0u32; BLUR_RING];
    let mut row = 0i32;
    while row < h {
        let y = y0 + row as u16;
        let (ma, mb) = match row_span(mask, corner, y) {
            Some((a, b)) => {
                let lo = a.max(x0);
                let hi = b.min(x0.saturating_add(r.w.0));
                if hi > lo {
                    (lo, hi)
                } else {
                    (0, 0)
                }
            }
            None => (0, 0),
        };
        if mb > ma {
            let p0 = read_rgb(t, x0, y);
            let mut sr = 0i32;
            let mut sg = 0i32;
            let mut sb = 0i32;
            pack_rgb_add(&mut sr, &mut sg, &mut sb, p0, rad + 1);
            let mut k = 1i32;
            while k <= rad {
                let kk = k.clamp(0, w - 1);
                let p = read_rgb(t, x0 + kk as u16, y);
                pack_rgb_add(&mut sr, &mut sg, &mut sb, p, 1);
                k += 1;
            }
            let mut x = 0i32;
            while x < w {
                pending[(x as usize) & (BLUR_RING - 1)] = pack_rgb(sr, sg, sb, denom);
                if x + 1 < w {
                    // 先读再写：延迟写出的 x-rad 正好是本轮滑窗要移除的源像素。
                    let rem_i = (x - rad).clamp(0, w - 1);
                    let add_i = (x + 1 + rad).clamp(0, w - 1);
                    let pr = read_rgb(t, x0 + rem_i as u16, y);
                    let pa = read_rgb(t, x0 + add_i as u16, y);
                    pack_rgb_sub(&mut sr, &mut sg, &mut sb, pr);
                    pack_rgb_add(&mut sr, &mut sg, &mut sb, pa, 1);
                }
                if x >= rad {
                    let wx_rel = x - rad;
                    let wx = x0 + wx_rel as u16;
                    if wx >= ma && wx < mb {
                        let val = pending[(wx_rel as usize) & (BLUR_RING - 1)];
                        t.fill_span(y, wx, wx + 1, val);
                    }
                }
                x += 1;
            }
            let mut fx = (w - rad).max(0);
            while fx < w {
                let wx = x0 + fx as u16;
                if wx >= ma && wx < mb {
                    let val = pending[(fx as usize) & (BLUR_RING - 1)];
                    t.fill_span(y, wx, wx + 1, val);
                }
                fx += 1;
            }
        }
        row += 1;
    }
}

fn box_blur_v<T: PixelTarget>(t: &mut T, r: Rect, rad: i32, mask: Rect, corner: u16) {
    if r.w.0 == 0 || r.h.0 == 0 || rad <= 0 || rad >= BLUR_RING as i32 {
        return;
    }
    let w = r.w.0 as i32;
    let x0 = r.origin.x.0;
    let y0 = r.origin.y.0;
    let h = r.h.0 as i32;
    let denom = 2 * rad + 1;
    let mut pending = [0u32; BLUR_RING];
    let mut col = 0i32;
    while col < w {
        let x = x0 + col as u16;
        let p0 = read_rgb(t, x, y0);
        let mut sr = 0i32;
        let mut sg = 0i32;
        let mut sb = 0i32;
        pack_rgb_add(&mut sr, &mut sg, &mut sb, p0, rad + 1);
        let mut k = 1i32;
        while k <= rad {
            let kk = k.clamp(0, h - 1);
            let p = read_rgb(t, x, y0 + kk as u16);
            pack_rgb_add(&mut sr, &mut sg, &mut sb, p, 1);
            k += 1;
        }
        let mut y = 0i32;
        while y < h {
            pending[(y as usize) & (BLUR_RING - 1)] = pack_rgb(sr, sg, sb, denom);
            if y + 1 < h {
                let rem_i = (y - rad).clamp(0, h - 1);
                let add_i = (y + 1 + rad).clamp(0, h - 1);
                let pr = read_rgb(t, x, y0 + rem_i as u16);
                let pa = read_rgb(t, x, y0 + add_i as u16);
                pack_rgb_sub(&mut sr, &mut sg, &mut sb, pr);
                pack_rgb_add(&mut sr, &mut sg, &mut sb, pa, 1);
            }
            if y >= rad {
                let wy_rel = y - rad;
                let wy = y0 + wy_rel as u16;
                if in_round_pixel(mask, corner, x, wy) {
                    let val = pending[(wy_rel as usize) & (BLUR_RING - 1)];
                    t.fill_span(wy, x, x + 1, val);
                }
            }
            y += 1;
        }
        let mut fy = (h - rad).max(0);
        while fy < h {
            let wy = y0 + fy as u16;
            if in_round_pixel(mask, corner, x, wy) {
                let val = pending[(fy as usize) & (BLUR_RING - 1)];
                t.fill_span(wy, x, x + 1, val);
            }
            fy += 1;
        }
        col += 1;
    }
}

/// 把玻璃面板背后的已渲染场景做近高斯模糊（圆角蒙版内），供毛玻璃底板使用。
///
/// 契约：调用方必须保证面板矩形内的底图已经在本轮绘制中刷新（见 [`expand_glass_clip`]），
/// 否则部分脏矩形重绘会读到上一帧的面板像素形成反馈。目标不支持 `read_pixel` 时
/// 静默退回旧的半透明纯色玻璃效果。
pub(crate) fn blur_backdrop<T: PixelTarget>(t: &mut T, r: Rect, corner: u16) {
    if r.w.0 < 3 || r.h.0 < 3 {
        return;
    }
    let (sw, sh) = t.size();
    let screen = rect(0, 0, sw.0, sh.0);
    let Some(rr) = rect_intersect(r, screen) else {
        return;
    };
    if t.read_pixel(rr.origin.x.0, rr.origin.y.0).is_none() {
        return;
    }
    let mut pass = 0usize;
    while pass < GLASS_BLUR_PASSES {
        box_blur_h(t, rr, GLASS_BLUR_RADIUS, r, corner);
        box_blur_v(t, rr, GLASS_BLUR_RADIUS, r, corner);
        pass += 1;
    }
}

/// Win11 Acrylic 颗粒：确定性整数哈希，单像素白/黑微噪点（±3% 以内）。
/// 只用于玻璃面板圆角蒙版内，部分重绘经 `expand_glass_clip` 扩到整块面板，结果与整帧一致。
fn acrylic_noise<T: PixelTarget>(t: &mut T, r: Rect, corner: u16) {
    if r.w.0 < 8 || r.h.0 < 8 {
        return;
    }
    let y0 = r.origin.y.0;
    let y1 = y0.saturating_add(r.h.0);
    let mut y = y0;
    while y < y1 {
        if let Some((a, b)) = row_span(r, corner, y) {
            let mut x = a;
            while x < b {
                let mut h =
                    (x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77);
                h ^= h >> 13;
                h = h.wrapping_mul(0xC2B2_AE35);
                h ^= h >> 16;
                let n = h & 0xFF;
                if n < 160 {
                    let alpha = 2 + (n & 3);
                    t.blend_span(y, x, x + 1, (alpha << 24) | 0x00FF_FFFF);
                } else if n > 242 {
                    let alpha = 2 + (n & 1);
                    t.blend_span(y, x, x + 1, alpha << 24);
                }
                x += 1;
            }
        }
        y += 1;
    }
}

fn glass_panel_ex<T: PixelTarget>(
    t: &mut T,
    r: Rect,
    glass_argb: u32,
    corner: u16,
    spread: u16,
    off_y: u16,
    shadow_alpha: u8,
) {
    if r.w.0 < 4 || r.h.0 < 4 {
        return;
    }
    blur_backdrop(t, r, corner);
    soft_shadow(t, r, corner, spread, off_y, shadow_alpha);
    // Acrylic 底：中性灰半透明叠在模糊后的壁纸上。
    blend_round(t, r, corner, glass_argb);
    // 顶部极轻的提亮渐变（#FFFFFF14 → #FFFFFF06），避免旧版的强玻璃高光。
    let y0 = r.origin.y.0;
    let y1 = y0.saturating_add(r.h.0);
    let hh = r.h.0.max(1) as u32;
    let mut y = y0;
    while y < y1 {
        let dy = (y - y0) as u32;
        let alpha = 0x14 - (0x14 - 0x06) * dy / hh;
        paint_round_row(t, r, corner, y, (alpha << 24) | 0x00FF_FFFF, true);
        y += 1;
    }
    acrylic_noise(t, r, corner);
    // 1px 低对比描边（Win11 浮层为 rgba(255,255,255,0.08) 级别）。
    stroke_round(t, r, corner, 1, argb(0x26, 0xFFFFFF), true);
    // 顶部内描边只保留中段微亮，不再有强白线。
    if r.h.0 > 3 && r.w.0 > corner * 2 + 4 {
        let x0 = r.origin.x.0 + corner;
        let w = r.w.0 - corner * 2;
        let y = r.origin.y.0 + 1;
        let seg = w / 4;
        blend_rect(t, rect(x0, y, seg, 1), argb(0x08, 0xFFFFFF));
        blend_rect(t, rect(x0 + seg, y, w - seg * 2, 1), argb(0x36, 0xFFFFFF));
        blend_rect(t, rect(x0 + w - seg, y, seg, 1), argb(0x08, 0xFFFFFF));
    }
}

fn window_shadow<T: PixelTarget>(t: &mut T, wr: Rect, focused: bool) {
    // Win11 窗口阴影：大半径低对比，聚焦略深、失焦收敛（不再强调彩色外框）。
    let (spread, peak) = if focused {
        (WIN_SHADOW_SPREAD_FOCUS, 0x8C)
    } else {
        (WIN_SHADOW_SPREAD_REST, 0x56)
    };
    soft_shadow(t, wr, WINDOW_RADIUS, spread, WIN_SHADOW_OFFSET_Y, peak);
}

// ---------------------------------------------------------------------------
// 壁纸 / 水印
// ---------------------------------------------------------------------------

fn raw_pixel(x: u16, y: u16) -> u32 {
    let xx = x.min(1279) as usize;
    let yy = y.min(799) as usize;
    let i = (yy * 1280 + xx) * 3;
    ((WALLPAPER_RAW[i] as u32) << 16)
        | ((WALLPAPER_RAW[i + 1] as u32) << 8)
        | WALLPAPER_RAW[i + 2] as u32
}

fn grad_color(stops: &[(u16, u32)], t: u16) -> u32 {
    let tt = t.min(1000);
    let mut i = 0usize;
    while i + 1 < stops.len() {
        let (p0, c0) = stops[i];
        let (p1, c1) = stops[i + 1];
        if tt <= p1 {
            let span = (p1 - p0).max(1) as u32;
            let pct = ((tt.saturating_sub(p0) as u32 * 100) / span).min(100) as u16;
            return mix(c0, c1, pct);
        }
        i += 1;
    }
    stops.last().map_or(0, |s| s.1)
}

fn wallpaper_stops(wp: usize) -> &'static [(u16, u32)] {
    match wp {
        1 => &[(0, 0xF2_B3_6B), (500, 0xD9_77_7A), (1000, 0x41_50_7E)],
        2 => &[(0, 0xBF_E3_F5), (550, 0x4F_9B_D1), (1000, 0x1B_4F_86)],
        3 => &[(0, 0x2F_6B_4A), (1000, 0x17_3A_2C)],
        4 => &[(0, 0x0B_10_30), (700, 0x3B_2A_77), (1000, 0xC7_6A_9A)],
        5 => &[(0, 0xF3_D9_A8), (1000, 0xD4_9A_5C)],
        _ => &[(0, 0x0E_12_1A), (1000, 0x07_0A_11)],
    }
}

fn paint_wallpaper<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let (w, h) = d.screen();
    let wp = d.wallpaper as usize;
    if wp == 0 {
        let mut y = 0u16;
        while y < h {
            let sy = ((y as u32 * 800) / h.max(1) as u32).min(799) as u16;
            let mut x = 0u16;
            while x < w {
                let sx = ((x as u32 * 1280) / w.max(1) as u32).min(1279) as u16;
                let c = rgb(raw_pixel(sx, sy));
                let x1 = (x + 4).min(w);
                let y1 = (y + 2).min(h);
                let mut yy = y;
                while yy < y1 {
                    t.fill_span(yy, x, x1, c);
                    yy += 1;
                }
                x += 4;
            }
            y += 2;
        }
        return;
    }
    let stops = wallpaper_stops(wp);
    if wp == 3 || wp == 5 {
        let slant: i32 = if wp == 3 { 360 } else { 176 };
        let mut y = 0u16;
        while y < h {
            let mut x = 0u16;
            while x < w {
                let mut tt =
                    y as i32 * 1000 + (w as i32 / 2 - x as i32) * slant * 1000 / h.max(1) as i32;
                tt = tt.clamp(0, 1000);
                let c = rgb(grad_color(stops, tt as u16));
                let x1 = (x + 8).min(w);
                let y1 = (y + 2).min(h);
                let mut yy = y;
                while yy < y1 {
                    t.fill_span(yy, x, x1, c);
                    yy += 1;
                }
                x += 8;
            }
            y += 2;
        }
    } else {
        let mut y = 0u16;
        while y < h {
            let tt = ((y as u32 * 1000) / h.max(1) as u32) as u16;
            t.fill_span(y, 0, w, rgb(grad_color(stops, tt)));
            y += 1;
        }
    }
}

fn paint_watermark<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let (w, h) = d.screen();
    let work_h = h.saturating_sub(d.bar_h());
    let s = "aurora";
    let scale = 6u16;
    let tw = text_w(s, scale);
    let x = w.saturating_sub(40).saturating_sub(tw);
    let y = work_h.saturating_sub(210);
    draw_text(t, x, y, s, argb(0x14, 0x2D_D4_BF), scale);
}

// ---------------------------------------------------------------------------
// 自绘线性图标（24×24 视框）
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
#[allow(dead_code)]
enum Icon {
    Computer,
    Folder,
    Terminal,
    Trash,
    FileText,
    Monitor,
    Globe,
    Edit,
    Image,
    Gear,
    Grid,
    Wifi,
    Volume,
    Battery,
    Sliders,
    Bell,
    Sun,
    Moon,
    Bluetooth,
    Airplane,
    Info,
    Calendar,
    Music,
    Camera,
    Mail,
    Map,
    Store,
    Refresh,
    Activity,
    Shield,
    Disk,
    Accessibility,
    Power,
    Search,
    Download,
    Back,
    Forward,
    Up,
    More,
    Check,
    ChevronLeft,
    ChevronRight,
    ChevronDown,
    ChevronUp,
    Save,
    NewFile,
    Open,
    Cut,
    Copy,
    Paste,
    Replace,
    Undo,
    Redo,
    Desktop,
    Usb,
    Network,
    Drive,
    Calculator,
    Dot,
    Pin,
    CloseGlyph,
    MinGlyph,
    MaxGlyph,
    RestoreGlyph,
    Plus,
    SplitRight,
    SplitDown,
    Structure,
    TodoList,
    Cup,
    CollapseAll,
}

struct Pen {
    x: u16,
    y: u16,
    s: u16,
    color: u32,
}

/// 由 1/8 像素有符号距离算像素覆盖率：边界处约 128，向内 0.5px 满覆盖，向外 0.5px 归零。
fn cov8(sd8: i32) -> u8 {
    let v = (4 - sd8).clamp(0, 8) as u32;
    ((v * 255 + 4) / 8) as u8
}

fn blend_cov<T: PixelTarget>(t: &mut T, x: u16, y: u16, cov: u8, color: u32) {
    if cov == 0 {
        return;
    }
    let base_a = color >> 24;
    let a = if base_a == 0 {
        cov as u32
    } else {
        (cov as u32 * base_a + 127) / 255
    };
    if a == 0 {
        return;
    }
    let x1 = x.saturating_add(1);
    if x1 <= x {
        return;
    }
    let rgb = color & 0x00FF_FFFF;
    if a >= 255 {
        t.fill_span(y, x, x1, 0xFF00_0000 | rgb);
    } else {
        t.blend_span(y, x, x1, (a << 24) | rgb);
    }
}

fn px_bounds(lo_q: i32, hi_q: i32, limit: u16) -> (u16, u16) {
    let p0 = lo_q.div_euclid(4).max(0).min(limit as i32);
    let p1 = (hi_q.div_euclid(4) + 1).max(0).min(limit as i32);
    (p0 as u16, p1.max(p0) as u16)
}

/// 圆角矩形 SDF：矩形参数为 1/4 像素单位，px8/py8 为 1/8 像素单位，
/// 返回 1/8 像素单位的有符号距离（正数在外部）。
fn rrect_sd8(px8: i32, py8: i32, x0: i32, y0: i32, x1: i32, y1: i32, rad4: i32) -> i32 {
    let cx2 = x0 + x1;
    let cy2 = y0 + y1;
    let hx2 = x1 - x0;
    let hy2 = y1 - y0;
    let r2 = rad4 * 2;
    let qx = (px8 - cx2).abs() - (hx2 - r2);
    let qy = (py8 - cy2).abs() - (hy2 - r2);
    let outside = if qx > 0 && qy > 0 {
        isqrt((qx * qx + qy * qy) as u32) as i32
    } else {
        qx.max(0).max(qy.max(0))
    };
    outside + qx.max(qy).min(0) - r2
}

impl Pen {
    fn new(r: Rect, color: u32) -> Self {
        let s = r.w.0.min(r.h.0);
        Pen {
            x: r.origin.x.0 + (r.w.0.saturating_sub(s)) / 2,
            y: r.origin.y.0 + (r.h.0.saturating_sub(s)) / 2,
            s,
            color,
        }
    }

    /// viewBox 24 单位 → 1/4 像素坐标（四舍五入到 0.25px）。
    fn p4x(&self, v: u16) -> i32 {
        4 * self.x as i32 + (v as i32 * self.s as i32 + 3) / 6
    }

    fn p4y(&self, v: u16) -> i32 {
        4 * self.y as i32 + (v as i32 * self.s as i32 + 3) / 6
    }

    /// 描边半径（1/4 像素），对应 viewBox 线宽 `vt`；小尺寸保证至少 1.5px，
    /// vt≥2 保证至少 2px，避免 16/18/24px 线性图标退化成发虚的 1px 细线。
    fn stroke_r4(&self, vt: u16) -> i32 {
        let base = (vt as i32 * self.s as i32 + 6) / 12;
        if vt >= 2 {
            base.max(4)
        } else {
            base.max(3)
        }
    }

    /// 圆点半径（1/4 像素）。
    fn radius_r4(&self, vr: u16) -> i32 {
        ((vr as i32 * self.s as i32 + 3) / 6).max(2)
    }

    #[allow(clippy::too_many_arguments)]
    fn rrect_g<T: PixelTarget>(
        &self,
        t: &mut T,
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
        rad4: i32,
        stroke_half4: Option<i32>,
    ) {
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let (sw, sh) = t.size();
        let half = stroke_half4.unwrap_or(0);
        let ext = half + 4;
        let (xmin, xmax) = px_bounds(x0 - ext, x1 + ext, sw.0);
        let (ymin, ymax) = px_bounds(y0 - ext, y1 + ext, sh.0);
        if xmin >= xmax || ymin >= ymax {
            return;
        }
        let mut py = ymin;
        while py < ymax {
            let py8 = 8 * py as i32 + 4;
            let mut px = xmin;
            while px < xmax {
                let px8 = 8 * px as i32 + 4;
                let sd8 = rrect_sd8(px8, py8, x0, y0, x1, y1, rad4);
                let cov = match stroke_half4 {
                    None => cov8(sd8),
                    Some(h4) => cov8(sd8.abs() - h4 * 2),
                };
                if cov > 0 {
                    blend_cov(t, px, py, cov, self.color);
                }
                px += 1;
            }
            py += 1;
        }
    }

    fn line_g<T: PixelTarget>(&self, t: &mut T, x0: i32, y0: i32, x1: i32, y1: i32, r4: i32) {
        let (sw, sh) = t.size();
        let (xmin, xmax) = px_bounds(x0.min(x1) - r4 - 4, x0.max(x1) + r4 + 4, sw.0);
        let (ymin, ymax) = px_bounds(y0.min(y1) - r4 - 4, y0.max(y1) + r4 + 4, sh.0);
        if xmin >= xmax || ymin >= ymax {
            return;
        }
        let ax0 = x0 * 2;
        let ay0 = y0 * 2;
        let ax1 = x1 * 2;
        let ay1 = y1 * 2;
        let vx = ax1 - ax0;
        let vy = ay1 - ay0;
        let len2 = vx * vx + vy * vy;
        let r8 = r4 * 2;
        let mut py = ymin;
        while py < ymax {
            let py8 = 8 * py as i32 + 4;
            let mut px = xmin;
            while px < xmax {
                let px8 = 8 * px as i32 + 4;
                let wx = px8 - ax0;
                let wy = py8 - ay0;
                let dot = wx * vx + wy * vy;
                let (cx, cy) = if len2 == 0 || dot <= 0 {
                    (ax0, ay0)
                } else if dot >= len2 {
                    (ax1, ay1)
                } else {
                    (
                        ax0 + (dot * vx + len2 / 2) / len2,
                        ay0 + (dot * vy + len2 / 2) / len2,
                    )
                };
                let dx = px8 - cx;
                let dy = py8 - cy;
                let dist8 = isqrt((dx * dx + dy * dy) as u32) as i32;
                let cov = cov8(dist8 - r8);
                if cov > 0 {
                    blend_cov(t, px, py, cov, self.color);
                }
                px += 1;
            }
            py += 1;
        }
    }

    fn fr<T: PixelTarget>(&self, t: &mut T, vx: u16, vy: u16, vw: u16, vh: u16) {
        let x0 = self.p4x(vx);
        let y0 = self.p4y(vy);
        let x1 = self.p4x(vx + vw).max(x0 + 1);
        let y1 = self.p4y(vy + vh).max(y0 + 1);
        self.rrect_g(t, x0, y0, x1, y1, 0, None);
    }

    #[allow(clippy::too_many_arguments)]
    fn rr<T: PixelTarget>(
        &self,
        t: &mut T,
        vx: u16,
        vy: u16,
        vw: u16,
        vh: u16,
        vr: u16,
        stroke: bool,
    ) {
        let x0 = self.p4x(vx);
        let y0 = self.p4y(vy);
        let x1 = self.p4x(vx + vw).max(x0 + 1);
        let y1 = self.p4y(vy + vh).max(y0 + 1);
        let rad4 = self.radius_r4(vr).min((x1 - x0).min(y1 - y0) / 2);
        if stroke {
            let half = self.stroke_r4(1);
            self.rrect_g(t, x0, y0, x1, y1, rad4, Some(half));
        } else {
            self.rrect_g(t, x0, y0, x1, y1, rad4, None);
        }
    }

    fn ln<T: PixelTarget>(&self, t: &mut T, vx0: u16, vy0: u16, vx1: u16, vy1: u16, vt: u16) {
        let r4 = self.stroke_r4(vt);
        self.line_g(
            t,
            self.p4x(vx0),
            self.p4y(vy0),
            self.p4x(vx1),
            self.p4y(vy1),
            r4,
        );
    }

    /// 用 4×4 子采样填充凸多边形（viewBox 坐标，顶点按顺/逆时针排列），整数运算输出 AA。
    fn convex<T: PixelTarget>(&self, t: &mut T, pts: &[(u16, u16)]) {
        let n = pts.len();
        if !(3..=8).contains(&n) {
            return;
        }
        let mut verts = [(0i32, 0i32); 8];
        let mut min_x = i32::MAX;
        let mut max_x = i32::MIN;
        let mut min_y = i32::MAX;
        let mut max_y = i32::MIN;
        let mut i = 0;
        while i < n {
            let vx = self.p4x(pts[i].0) * 4;
            let vy = self.p4y(pts[i].1) * 4;
            verts[i] = (vx, vy);
            min_x = min_x.min(vx);
            max_x = max_x.max(vx);
            min_y = min_y.min(vy);
            max_y = max_y.max(vy);
            i += 1;
        }
        let size = t.size();
        let sw = size.0 .0;
        let sh = size.1 .0;
        let xmin = min_x.div_euclid(16).max(0).min(sw as i32) as u16;
        let xmax = (max_x.div_euclid(16) + 2).max(0).min(sw as i32) as u16;
        let ymin = min_y.div_euclid(16).max(0).min(sh as i32) as u16;
        let ymax = (max_y.div_euclid(16) + 2).max(0).min(sh as i32) as u16;
        let mut py = ymin;
        while py < ymax {
            let mut px = xmin;
            while px < xmax {
                let mut inside = 0u32;
                let mut sy = 0u32;
                while sy < 4 {
                    let qy = py as i32 * 16 + sy as i32 * 4 + 2;
                    let mut sx = 0u32;
                    while sx < 4 {
                        let qx = px as i32 * 16 + sx as i32 * 4 + 2;
                        let mut pos = false;
                        let mut neg = false;
                        let mut k = 0usize;
                        while k < n {
                            let (ax, ay) = verts[k];
                            let (bx, by) = verts[(k + 1) % n];
                            let cr = (bx - ax) * (qy - ay) - (by - ay) * (qx - ax);
                            if cr > 0 {
                                pos = true;
                            } else if cr < 0 {
                                neg = true;
                            }
                            k += 1;
                        }
                        if !(pos && neg) {
                            inside += 1;
                        }
                        sx += 1;
                    }
                    sy += 1;
                }
                if inside > 0 {
                    let cov = (inside * 255 + 8) / 16;
                    blend_cov(t, px, py, cov as u8, self.color);
                }
                px += 1;
            }
            py += 1;
        }
    }

    fn dot<T: PixelTarget>(&self, t: &mut T, vx: u16, vy: u16, vr: u16) {
        let cx4 = self.p4x(vx);
        let cy4 = self.p4y(vy);
        let rad4 = self.radius_r4(vr);
        let (sw, sh) = t.size();
        let (xmin, xmax) = px_bounds(cx4 - rad4 - 4, cx4 + rad4 + 4, sw.0);
        let (ymin, ymax) = px_bounds(cy4 - rad4 - 4, cy4 + rad4 + 4, sh.0);
        let cx8 = cx4 * 2;
        let cy8 = cy4 * 2;
        let r8 = rad4 * 2;
        let mut py = ymin;
        while py < ymax {
            let py8 = 8 * py as i32 + 4;
            let mut px = xmin;
            while px < xmax {
                let px8 = 8 * px as i32 + 4;
                let dx = px8 - cx8;
                let dy = py8 - cy8;
                let dist8 = isqrt((dx * dx + dy * dy) as u32) as i32;
                let cov = cov8(dist8 - r8);
                if cov > 0 {
                    blend_cov(t, px, py, cov, self.color);
                }
                px += 1;
            }
            py += 1;
        }
    }

    fn ring<T: PixelTarget>(&self, t: &mut T, vx: u16, vy: u16, vr: u16, vt: u16) {
        self.ring_ex(t, vx, vy, vr, vt, None);
    }

    fn ring_ex<T: PixelTarget>(
        &self,
        t: &mut T,
        vx: u16,
        vy: u16,
        vr: u16,
        vt: u16,
        gap: Option<(u16, u16)>,
    ) {
        let cx4 = self.p4x(vx);
        let cy4 = self.p4y(vy);
        let outer4 = self.radius_r4(vr);
        let half4 = self.stroke_r4(vt);
        if outer4 <= half4 {
            return;
        }
        let center4 = outer4 - half4;
        let (sw, sh) = t.size();
        let (xmin, xmax) = px_bounds(cx4 - outer4 - 4, cx4 + outer4 + 4, sw.0);
        let (ymin, ymax) = px_bounds(cy4 - outer4 - 4, cy4 + outer4 + 4, sh.0);
        let cx8 = cx4 * 2;
        let cy8 = cy4 * 2;
        let c8 = center4 * 2;
        let h8 = half4 * 2;
        let (gx0, gy0, gx1, gy1) = if let Some((gap_w, gap_depth)) = gap {
            let y0 = vy.saturating_sub(vr).saturating_sub(1);
            (
                self.p4x(vx.saturating_sub(gap_w)),
                self.p4y(y0),
                self.p4x(vx.saturating_add(gap_w)),
                self.p4y(y0.saturating_add(gap_depth)),
            )
        } else {
            (0, 0, 0, 0)
        };
        let mut py = ymin;
        while py < ymax {
            let py8 = 8 * py as i32 + 4;
            let mut px = xmin;
            while px < xmax {
                let px8 = 8 * px as i32 + 4;
                let dx = px8 - cx8;
                let dy = py8 - cy8;
                let dist8 = isqrt((dx * dx + dy * dy) as u32) as i32;
                let mut cov = cov8((dist8 - c8).abs() - h8);
                if cov > 0 && gap.is_some() {
                    let slot = cov8(rrect_sd8(px8, py8, gx0, gy0, gx1, gy1, 0)) as u32;
                    cov = ((cov as u32 * (255 - slot) + 127) / 255) as u8;
                }
                if cov > 0 {
                    blend_cov(t, px, py, cov, self.color);
                }
                px += 1;
            }
            py += 1;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn ring_gap<T: PixelTarget>(
        &self,
        t: &mut T,
        vx: u16,
        vy: u16,
        vr: u16,
        vt: u16,
        gap_w: u16,
        gap_depth: u16,
    ) {
        self.ring_ex(t, vx, vy, vr, vt, Some((gap_w, gap_depth)));
    }

    #[allow(clippy::too_many_arguments)]
    fn arc_sector<T: PixelTarget>(
        &self,
        t: &mut T,
        cx: u16,
        cy: u16,
        r: u16,
        span: u16,
        vt: u16,
        dir: u8,
    ) {
        let cx8 = self.p4x(cx) * 2;
        let cy8 = self.p4y(cy) * 2;
        // viewBox 24 单位 → 1/8 像素：8 × s / 24 = s / 3。
        let r8 = (r as i32 * self.s as i32 * 8 + 12) / 24;
        let half8 = self.stroke_r4(vt) * 2;
        let sp = span.min(100) as i32;
        let s256 = sp * 256 / 100;
        let c256 = isqrt((256 * 256 - s256 * s256).max(0) as u32) as i32;
        let ext = r8 + half8 + 8;
        let size = t.size();
        let sw = size.0 .0;
        let sh = size.1 .0;
        let xmin = (cx8 - ext).div_euclid(8).max(0).min(sw as i32) as u16;
        let xmax = ((cx8 + ext).div_euclid(8) + 2).max(0).min(sw as i32) as u16;
        let ymin = (cy8 - ext).div_euclid(8).max(0).min(sh as i32) as u16;
        let ymax = ((cy8 + ext).div_euclid(8) + 2).max(0).min(sh as i32) as u16;
        let mut py = ymin;
        while py < ymax {
            let py8 = 8 * py as i32 + 4;
            let mut px = xmin;
            while px < xmax {
                let px8 = 8 * px as i32 + 4;
                let dx = px8 - cx8;
                let dy = py8 - cy8;
                let dist8 = isqrt((dx * dx + dy * dy) as u32) as i32;
                let rad_cov = cov8((dist8 - r8).abs() - half8) as u32;
                if rad_cov == 0 {
                    px += 1;
                    continue;
                }
                let ang8 = match dir {
                    0 => {
                        if dy > 0 {
                            px += 1;
                            continue;
                        }
                        (dx.abs() * c256 - (-dy) * s256).div_euclid(256)
                    }
                    1 => {
                        if dx < 0 {
                            px += 1;
                            continue;
                        }
                        (dy.abs() * c256 - dx * s256).div_euclid(256)
                    }
                    _ => {
                        if dy < 0 {
                            px += 1;
                            continue;
                        }
                        (dx.abs() * c256 - dy * s256).div_euclid(256)
                    }
                };
                let ang_cov = cov8(ang8) as u32;
                if ang_cov > 0 {
                    let cov = ((rad_cov * ang_cov + 127) / 255) as u8;
                    blend_cov(t, px, py, cov, self.color);
                }
                px += 1;
            }
            py += 1;
        }
    }

    fn arc_upper<T: PixelTarget>(&self, t: &mut T, cx: u16, cy: u16, r: u16, span: u16, vt: u16) {
        self.arc_sector(t, cx, cy, r, span, vt, 0);
    }

    fn arc_lower<T: PixelTarget>(&self, t: &mut T, cx: u16, cy: u16, r: u16, span: u16, vt: u16) {
        self.arc_sector(t, cx, cy, r, span, vt, 2);
    }

    fn arc_right<T: PixelTarget>(&self, t: &mut T, cx: u16, cy: u16, r: u16, span: u16, vt: u16) {
        self.arc_sector(t, cx, cy, r, span, vt, 1);
    }

    fn moon<T: PixelTarget>(&self, t: &mut T, vx: u16, vy: u16, vr: u16) {
        let cx4 = self.p4x(vx);
        let cy4 = self.p4y(vy);
        let rad4 = self.radius_r4(vr);
        let ox4 = cx4 + rad4 / 2;
        let oy4 = cy4 - rad4 / 4;
        let hole4 = (rad4 * 5 / 6).max(2);
        let (sw, sh) = t.size();
        let (xmin, xmax) = px_bounds(cx4 - rad4 - 4, cx4 + rad4 + 4, sw.0);
        let (ymin, ymax) = px_bounds(cy4 - rad4 - 4, cy4 + rad4 + 4, sh.0);
        let outer_r8 = rad4 * 2;
        let hole_r8 = hole4 * 2;
        let mut py = ymin;
        while py < ymax {
            let py8 = 8 * py as i32 + 4;
            let mut px = xmin;
            while px < xmax {
                let px8 = 8 * px as i32 + 4;
                let dx = px8 - cx4 * 2;
                let dy = py8 - cy4 * 2;
                let d_outer = isqrt((dx * dx + dy * dy) as u32) as i32;
                let outer = cov8(d_outer - outer_r8) as u32;
                if outer > 0 {
                    let hx = px8 - ox4 * 2;
                    let hy = py8 - oy4 * 2;
                    let d_hole = isqrt((hx * hx + hy * hy) as u32) as i32;
                    let hole = cov8(d_hole - hole_r8) as u32;
                    let cov = ((outer * (255 - hole) + 127) / 255) as u8;
                    if cov > 0 {
                        blend_cov(t, px, py, cov, self.color);
                    }
                }
                px += 1;
            }
            py += 1;
        }
    }
}

/// 账户头像：解析抗锯齿圆底 + 矢量「X」首字母（不再用点阵文字画在圆内）。
fn draw_avatar<T: PixelTarget>(t: &mut T, cx: u16, cy: u16, r: u16, accent: u8) {
    fill_circle(t, cx, cy, r, accent_rgb(accent));
    let h = (r / 2).max(3);
    let size = h * 2 + 1;
    let p = Pen::new(
        rect(cx.saturating_sub(h), cy.saturating_sub(h), size, size),
        on_accent(accent),
    );
    let vt = if r >= 12 { 2 } else { 1 };
    p.ln(t, 5, 5, 19, 19, vt);
    p.ln(t, 19, 5, 5, 19, vt);
}

/// 矢量输入法指示“中”：圆角口字框 + 居中竖画，替代小字号 4-bit 点阵文字。
fn draw_ime_glyph<T: PixelTarget>(t: &mut T, r: Rect, color: u32) {
    let s = r.w.0.min(r.h.0).min(17);
    let p = Pen::new(
        rect(
            r.origin.x.0 + (r.w.0.saturating_sub(s)) / 2,
            r.origin.y.0 + (r.h.0.saturating_sub(s)) / 2,
            s,
            s,
        ),
        color,
    );
    p.rr(t, 5, 7, 14, 10, 2, true);
    p.ln(t, 12, 3, 12, 21, 1);
}

fn draw_icon<T: PixelTarget>(t: &mut T, r: Rect, icon: Icon, color: u32, _blend: bool) {
    if matches!(icon, Icon::Network) {
        draw_icon(t, r, Icon::Globe, color, _blend);
        return;
    }
    let p = Pen::new(r, color);
    match icon {
        Icon::Folder => {
            p.ln(t, 3, 7, 10, 7, 1);
            p.ln(t, 10, 7, 12, 9, 1);
            p.ln(t, 12, 9, 21, 9, 1);
            p.ln(t, 21, 9, 21, 19, 1);
            p.ln(t, 21, 19, 3, 19, 1);
            p.ln(t, 3, 19, 3, 7, 1);
        }
        Icon::Computer => {
            p.rr(t, 2, 4, 20, 13, 2, true);
            p.ln(t, 12, 17, 12, 20, 1);
            p.ln(t, 8, 20, 16, 20, 1);
            p.fr(t, 5, 7, 14, 7);
        }
        Icon::Terminal => {
            p.rr(t, 2, 3, 20, 18, 3, true);
            p.ln(t, 6, 8, 10, 12, 1);
            p.ln(t, 10, 12, 6, 16, 1);
            p.ln(t, 12, 16, 18, 16, 1);
        }
        Icon::Trash => {
            p.ln(t, 4, 7, 20, 7, 1);
            p.ln(t, 9, 4, 15, 4, 1);
            p.ln(t, 6, 7, 7, 20, 1);
            p.ln(t, 18, 7, 17, 20, 1);
            p.ln(t, 7, 20, 17, 20, 1);
            p.ln(t, 10, 11, 10, 16, 1);
            p.ln(t, 14, 11, 14, 16, 1);
        }
        Icon::FileText => {
            p.ln(t, 5, 3, 15, 3, 1);
            p.ln(t, 15, 3, 19, 7, 1);
            p.ln(t, 19, 7, 19, 21, 1);
            p.ln(t, 19, 21, 5, 21, 1);
            p.ln(t, 5, 21, 5, 3, 1);
            p.ln(t, 15, 3, 15, 7, 1);
            p.ln(t, 15, 7, 19, 7, 1);
            p.ln(t, 8, 12, 16, 12, 1);
            p.ln(t, 8, 16, 16, 16, 1);
        }
        Icon::Monitor => {
            p.rr(t, 2, 4, 20, 14, 2, true);
            p.ln(t, 6, 13, 9, 10, 1);
            p.ln(t, 9, 10, 12, 13, 1);
            p.ln(t, 12, 13, 15, 8, 1);
            p.ln(t, 15, 8, 18, 11, 1);
            p.ln(t, 12, 18, 12, 21, 1);
            p.ln(t, 8, 21, 16, 21, 1);
        }
        Icon::Globe => {
            p.ring(t, 12, 12, 9, 1);
            p.ln(t, 3, 12, 21, 12, 1);
            p.ln(t, 12, 3, 12, 21, 1);
            p.arc_upper(t, 12, 12, 5, 100, 1);
            p.arc_lower(t, 12, 12, 5, 100, 1);
        }
        Icon::Edit => {
            p.rr(t, 4, 3, 16, 18, 2, true);
            p.ln(t, 8, 16, 17, 7, 2);
            p.ln(t, 15, 6, 18, 9, 1);
            p.ln(t, 8, 19, 12, 19, 1);
        }
        Icon::Image => {
            p.rr(t, 3, 4, 18, 16, 2, true);
            p.dot(t, 8, 9, 2);
            p.ln(t, 4, 17, 10, 11, 1);
            p.ln(t, 10, 11, 14, 15, 1);
            p.ln(t, 14, 15, 17, 12, 1);
            p.ln(t, 17, 12, 20, 15, 1);
        }
        Icon::Gear => {
            p.ring(t, 12, 12, 6, 2);
            p.ring(t, 12, 12, 2, 1);
            p.ln(t, 12, 2, 12, 5, 2);
            p.ln(t, 12, 19, 12, 22, 2);
            p.ln(t, 2, 12, 5, 12, 2);
            p.ln(t, 19, 12, 22, 12, 2);
            p.ln(t, 5, 5, 7, 7, 2);
            p.ln(t, 17, 17, 19, 19, 2);
            p.ln(t, 19, 5, 17, 7, 2);
            p.ln(t, 5, 19, 7, 17, 2);
        }
        Icon::Grid => {
            for (x, y) in [(4, 4), (14, 4), (4, 14), (14, 14)] {
                p.rr(t, x, y, 6, 6, 1, false);
            }
        }
        Icon::Wifi => {
            p.dot(t, 12, 19, 2);
            p.arc_upper(t, 12, 19, 5, 80, 1);
            p.arc_upper(t, 12, 19, 9, 80, 1);
            p.arc_upper(t, 12, 19, 13, 80, 1);
        }
        Icon::Volume => {
            // 实心扬声器 + 两圈解析声波：小尺寸下比空心折线更饱满、易读。
            p.convex(t, &[(2, 9), (6, 9), (12, 4), (12, 20), (6, 15), (2, 15)]);
            p.arc_right(t, 12, 12, 5, 68, 1);
            p.arc_right(t, 12, 12, 9, 68, 1);
        }
        Icon::Battery => {
            p.rr(t, 2, 7, 17, 10, 2, true);
            p.rr(t, 19, 10, 2, 4, 1, false);
            p.rr(t, 4, 9, 12, 6, 1, false);
        }
        Icon::Sliders => {
            // 两条滑轨与圆点都按 24 网格铺满：线宽 2、圆点半径 2，30px 页头里不会
            // 出现细线配大圆点的发虚比例，小尺寸也与其它页头图标占位一致。
            p.ln(t, 3, 7, 21, 7, 2);
            p.ln(t, 3, 17, 21, 17, 2);
            p.dot(t, 8, 7, 2);
            p.dot(t, 16, 17, 2);
        }
        Icon::Bell => {
            p.arc_upper(t, 12, 13, 7, 100, 1);
            p.ln(t, 5, 13, 5, 17, 1);
            p.ln(t, 19, 13, 19, 17, 1);
            p.ln(t, 4, 17, 20, 17, 1);
            p.dot(t, 12, 20, 1);
        }
        Icon::Sun => {
            p.ring(t, 12, 12, 4, 2);
            for (x, y) in [
                (12, 2),
                (12, 22),
                (2, 12),
                (22, 12),
                (5, 5),
                (19, 5),
                (5, 19),
                (19, 19),
            ] {
                p.dot(t, x, y, 1);
            }
        }
        Icon::Moon => p.moon(t, 11, 12, 8),
        Icon::Bluetooth => {
            p.ln(t, 12, 3, 12, 21, 1);
            p.ln(t, 12, 3, 17, 8, 1);
            p.ln(t, 17, 8, 7, 15, 1);
            p.ln(t, 7, 9, 17, 16, 1);
            p.ln(t, 17, 16, 12, 21, 1);
        }
        Icon::Airplane => {
            p.ln(t, 12, 3, 12, 21, 2);
            p.ln(t, 3, 11, 21, 11, 2);
            p.ln(t, 7, 18, 17, 18, 1);
            p.ln(t, 12, 3, 9, 7, 1);
            p.ln(t, 12, 3, 15, 7, 1);
        }
        Icon::Info => {
            p.ring(t, 12, 12, 9, 1);
            p.dot(t, 12, 8, 1);
            p.ln(t, 12, 11, 12, 17, 1);
        }
        Icon::Calendar => {
            p.rr(t, 3, 5, 18, 16, 2, true);
            p.ln(t, 3, 10, 21, 10, 1);
            p.ln(t, 8, 3, 8, 7, 1);
            p.ln(t, 16, 3, 16, 7, 1);
            p.dot(t, 8, 14, 1);
            p.dot(t, 12, 14, 1);
            p.dot(t, 16, 14, 1);
        }
        Icon::Music => {
            p.ln(t, 9, 17, 9, 6, 1);
            p.ln(t, 9, 6, 18, 4, 1);
            p.ln(t, 18, 4, 18, 15, 1);
            p.dot(t, 7, 18, 2);
            p.dot(t, 16, 16, 2);
            p.ln(t, 9, 9, 18, 7, 1);
        }
        Icon::Camera => {
            p.rr(t, 3, 6, 18, 14, 2, true);
            p.ring(t, 12, 13, 4, 1);
            p.ln(t, 8, 6, 9, 4, 1);
            p.ln(t, 9, 4, 15, 4, 1);
            p.ln(t, 15, 4, 16, 6, 1);
            p.dot(t, 18, 9, 1);
        }
        Icon::Mail => {
            p.rr(t, 3, 5, 18, 14, 2, true);
            p.ln(t, 4, 7, 12, 13, 1);
            p.ln(t, 12, 13, 20, 7, 1);
        }
        Icon::Map => {
            p.ln(t, 3, 6, 9, 4, 1);
            p.ln(t, 9, 4, 15, 6, 1);
            p.ln(t, 15, 6, 21, 4, 1);
            p.ln(t, 21, 4, 21, 18, 1);
            p.ln(t, 21, 18, 15, 20, 1);
            p.ln(t, 15, 20, 9, 18, 1);
            p.ln(t, 9, 18, 3, 20, 1);
            p.ln(t, 3, 20, 3, 6, 1);
            p.ln(t, 9, 4, 9, 18, 1);
            p.ln(t, 15, 6, 15, 20, 1);
        }
        Icon::Store => {
            p.rr(t, 4, 8, 16, 13, 1, true);
            p.ln(t, 4, 8, 6, 4, 1);
            p.ln(t, 6, 4, 18, 4, 1);
            p.ln(t, 18, 4, 20, 8, 1);
            p.ln(t, 8, 8, 8, 12, 1);
            p.ln(t, 8, 12, 16, 12, 1);
            p.ln(t, 16, 12, 16, 8, 1);
        }
        Icon::Refresh => {
            p.arc_upper(t, 12, 12, 8, 140, 1);
            p.arc_lower(t, 12, 12, 8, 140, 1);
            p.ln(t, 16, 3, 20, 7, 1);
            p.ln(t, 20, 7, 15, 8, 1);
        }
        Icon::Activity => {
            p.ln(t, 2, 12, 6, 12, 1);
            p.ln(t, 6, 12, 9, 6, 1);
            p.ln(t, 9, 6, 13, 18, 1);
            p.ln(t, 13, 18, 16, 10, 1);
            p.ln(t, 16, 10, 18, 12, 1);
            p.ln(t, 18, 12, 22, 12, 1);
        }
        Icon::Shield => {
            p.ln(t, 12, 3, 20, 6, 1);
            p.ln(t, 20, 6, 18, 15, 1);
            p.ln(t, 18, 15, 12, 21, 1);
            p.ln(t, 12, 21, 6, 15, 1);
            p.ln(t, 6, 15, 4, 6, 1);
            p.ln(t, 4, 6, 12, 3, 1);
            p.ln(t, 8, 12, 11, 15, 1);
            p.ln(t, 11, 15, 16, 9, 1);
        }
        Icon::Disk => {
            p.rr(t, 3, 5, 18, 14, 2, true);
            p.ring(t, 12, 13, 3, 1);
            p.dot(t, 18, 17, 1);
        }
        Icon::Accessibility => {
            p.ring(t, 12, 5, 2, 1);
            p.ln(t, 5, 10, 19, 10, 1);
            p.ln(t, 12, 10, 12, 16, 1);
            p.ln(t, 12, 16, 8, 21, 1);
            p.ln(t, 12, 16, 16, 21, 1);
        }
        Icon::Power => {
            p.ring_gap(t, 12, 13, 8, 1, 2, 4);
            p.ln(t, 12, 3, 12, 11, 2);
        }
        Icon::Search => {
            p.ring(t, 10, 10, 6, 1);
            p.ln(t, 15, 15, 21, 21, 2);
        }
        Icon::Download => {
            p.ln(t, 12, 3, 12, 15, 1);
            p.ln(t, 8, 11, 12, 15, 1);
            p.ln(t, 16, 11, 12, 15, 1);
            p.ln(t, 4, 19, 20, 19, 1);
            p.ln(t, 4, 15, 4, 19, 1);
            p.ln(t, 20, 15, 20, 19, 1);
        }
        Icon::Back => {
            p.ln(t, 15, 5, 8, 12, 1);
            p.ln(t, 8, 12, 15, 19, 1);
        }
        Icon::Forward => {
            p.ln(t, 9, 5, 16, 12, 1);
            p.ln(t, 16, 12, 9, 19, 1);
        }
        Icon::Up => {
            p.ln(t, 5, 14, 12, 7, 1);
            p.ln(t, 12, 7, 19, 14, 1);
        }
        Icon::More => {
            p.dot(t, 5, 12, 2);
            p.dot(t, 12, 12, 2);
            p.dot(t, 19, 12, 2);
        }
        Icon::Check => {
            p.ln(t, 5, 12, 10, 17, 2);
            p.ln(t, 10, 17, 19, 7, 2);
        }
        Icon::ChevronLeft => {
            p.ln(t, 15, 5, 9, 12, 1);
            p.ln(t, 9, 12, 15, 19, 1);
        }
        Icon::ChevronRight => {
            p.ln(t, 9, 5, 15, 12, 1);
            p.ln(t, 15, 12, 9, 19, 1);
        }
        Icon::ChevronDown => {
            p.ln(t, 5, 9, 12, 15, 1);
            p.ln(t, 12, 15, 19, 9, 1);
        }
        Icon::ChevronUp => {
            p.ln(t, 5, 15, 12, 9, 1);
            p.ln(t, 12, 9, 19, 15, 1);
        }
        Icon::Save => {
            p.rr(t, 3, 3, 18, 18, 2, true);
            p.fr(t, 7, 4, 10, 6);
            p.rr(t, 6, 13, 12, 7, 1, true);
        }
        Icon::NewFile => {
            p.ln(t, 6, 4, 14, 4, 1);
            p.ln(t, 14, 4, 19, 9, 1);
            p.ln(t, 19, 9, 19, 20, 1);
            p.ln(t, 19, 20, 6, 20, 1);
            p.ln(t, 6, 20, 6, 4, 1);
            p.ln(t, 14, 4, 14, 9, 1);
            p.ln(t, 14, 9, 19, 9, 1);
            p.ln(t, 12, 11, 12, 17, 1);
            p.ln(t, 9, 14, 15, 14, 1);
        }
        Icon::Open => {
            p.ln(t, 3, 7, 10, 7, 1);
            p.ln(t, 10, 7, 12, 9, 1);
            p.ln(t, 12, 9, 21, 9, 1);
            p.ln(t, 21, 9, 21, 19, 1);
            p.ln(t, 21, 19, 3, 19, 1);
            p.ln(t, 3, 19, 3, 7, 1);
            p.ln(t, 8, 14, 17, 14, 1);
            p.ln(t, 14, 11, 17, 14, 1);
            p.ln(t, 14, 17, 17, 14, 1);
        }
        Icon::Cut => {
            p.ring(t, 7, 18, 3, 1);
            p.ring(t, 17, 18, 3, 1);
            p.ln(t, 9, 15, 17, 4, 1);
            p.ln(t, 15, 15, 7, 4, 1);
        }
        Icon::Copy => {
            p.rr(t, 4, 4, 11, 13, 1, true);
            p.rr(t, 9, 8, 11, 13, 1, true);
        }
        Icon::Paste => {
            p.rr(t, 5, 5, 14, 16, 2, true);
            p.rr(t, 9, 3, 6, 4, 1, true);
            p.ln(t, 8, 12, 16, 12, 1);
            p.ln(t, 8, 16, 14, 16, 1);
        }
        Icon::Replace => {
            p.ring(t, 10, 10, 5, 1);
            p.ln(t, 14, 14, 20, 20, 2);
            p.ln(t, 8, 10, 12, 10, 1);
            p.ln(t, 10, 8, 10, 12, 1);
        }
        Icon::Undo => {
            p.ln(t, 8, 8, 4, 12, 1);
            p.ln(t, 4, 12, 8, 16, 1);
            p.ln(t, 4, 12, 15, 12, 1);
            p.arc_upper(t, 15, 16, 4, 100, 1);
        }
        Icon::Redo => {
            p.ln(t, 16, 8, 20, 12, 1);
            p.ln(t, 20, 12, 16, 16, 1);
            p.ln(t, 20, 12, 9, 12, 1);
            p.arc_upper(t, 9, 16, 4, 100, 1);
        }
        Icon::Desktop => {
            p.rr(t, 2, 4, 20, 13, 1, true);
            p.ln(t, 8, 21, 16, 21, 1);
            p.ln(t, 12, 17, 12, 21, 1);
        }
        Icon::Usb => {
            p.rr(t, 7, 3, 10, 18, 2, true);
            p.fr(t, 10, 6, 4, 6);
            p.ln(t, 12, 16, 12, 17, 1);
        }
        Icon::Network => {}
        Icon::Drive => {
            p.rr(t, 3, 6, 18, 12, 2, true);
            p.ln(t, 6, 14, 12, 14, 1);
            p.dot(t, 17, 14, 1);
        }
        Icon::Calculator => {
            p.rr(t, 4, 2, 16, 20, 2, true);
            p.fr(t, 7, 5, 10, 4);
            p.dot(t, 8, 13, 1);
            p.dot(t, 12, 13, 1);
            p.dot(t, 16, 13, 1);
            p.dot(t, 8, 18, 1);
            p.dot(t, 12, 18, 1);
            p.dot(t, 16, 18, 1);
        }
        Icon::Dot => p.dot(t, 12, 12, 2),
        // 标签固定图钉：横帽 + 钉身 + 针尖。
        Icon::Pin => {
            p.ln(t, 8, 5, 16, 5, 1);
            p.ln(t, 9, 8, 15, 8, 1);
            p.ln(t, 9, 8, 11, 14, 1);
            p.ln(t, 15, 8, 13, 14, 1);
            p.ln(t, 12, 14, 12, 20, 1);
        }
        // Windows 11 caption 字形：10px 视觉尺寸、1px 细笔画。
        Icon::CloseGlyph => {
            p.ln(t, 5, 5, 19, 19, 1);
            p.ln(t, 19, 5, 5, 19, 1);
        }
        Icon::MinGlyph => p.ln(t, 5, 12, 19, 12, 1),
        Icon::MaxGlyph => p.rr(t, 5, 5, 14, 14, 1, true),
        Icon::RestoreGlyph => {
            p.rr(t, 8, 5, 10, 10, 1, true);
            p.rr(t, 5, 8, 10, 10, 1, true);
        }
        Icon::Plus => {
            p.ln(t, 12, 5, 12, 19, 1);
            p.ln(t, 5, 12, 19, 12, 1);
        }
        // 拆分图标：外框中间一条竖线/横线。
        Icon::SplitRight => {
            p.rr(t, 4, 4, 16, 16, 2, true);
            p.ln(t, 12, 4, 12, 20, 1);
        }
        Icon::SplitDown => {
            p.rr(t, 4, 4, 16, 16, 2, true);
            p.ln(t, 4, 12, 20, 12, 1);
        }
        // IntelliJ 风格 Structure：缩进层级列表。
        Icon::Structure => {
            p.dot(t, 5, 6, 2);
            p.ln(t, 9, 6, 20, 6, 1);
            p.dot(t, 8, 12, 2);
            p.ln(t, 12, 12, 20, 12, 1);
            p.dot(t, 8, 18, 2);
            p.ln(t, 12, 18, 20, 18, 1);
        }
        // TODO / 问题列表：两行复选框加文本线。
        Icon::TodoList => {
            p.rr(t, 4, 5, 6, 6, 1, true);
            p.ln(t, 12, 8, 20, 8, 1);
            p.rr(t, 4, 13, 6, 6, 1, true);
            p.ln(t, 12, 16, 20, 16, 1);
        }
        // TODO 文件分组图标：参考 IntelliJ Java 文件橙色咖啡杯轮廓。
        Icon::Cup => {
            p.ln(t, 6, 8, 17, 8, 1);
            p.ln(t, 6, 8, 8, 18, 1);
            p.ln(t, 17, 8, 15, 18, 1);
            p.ln(t, 8, 18, 15, 18, 1);
            p.ln(t, 17, 10, 21, 10, 1);
            p.ln(t, 21, 10, 21, 14, 1);
            p.ln(t, 21, 14, 17, 15, 1);
            p.ln(t, 9, 4, 9, 6, 1);
            p.ln(t, 12, 3, 12, 6, 1);
            p.ln(t, 15, 4, 15, 6, 1);
        }
        // 折叠全部分组：双向上折线。
        Icon::CollapseAll => {
            p.ln(t, 5, 11, 12, 4, 1);
            p.ln(t, 12, 4, 19, 11, 1);
            p.ln(t, 5, 20, 12, 13, 1);
            p.ln(t, 12, 13, 19, 20, 1);
        }
    }
}

fn icon_for_desktop(i: usize) -> Icon {
    match i {
        0 => Icon::Computer,
        1 | 4 => Icon::Folder,
        2 => Icon::Terminal,
        3 => Icon::Trash,
        _ => Icon::FileText,
    }
}

/// Win11 风格彩色矢量图标：桌面图标直接浮在壁纸上，不再套统一的深色方块底。
fn desktop_icon_color(i: usize, d: &Desktop) -> u32 {
    match i {
        0 => rgb(0x6C_CB_FF),
        1 | 4 => rgb(0xFF_C8_57),
        2 => rgb(0x8F_E0_FF),
        3 => rgb(0xD6_D6_D6),
        5 => rgb(0xE8_E8_E8),
        _ => accent_rgb(d.accent),
    }
}

/// 启动器磁贴的 Fluent 彩色图标。
fn launcher_icon_color(i: usize, d: &Desktop) -> u32 {
    match i {
        0 => rgb(0xFF_C8_57),
        1 => rgb(0x8F_E0_FF),
        2 => rgb(0x7F_E3_B8),
        3 => rgb(0xD6_D6_D6),
        4 => rgb(0x7F_B6_FF),
        5 => rgb(0x8F_D3_FF),
        6 => rgb(0xB4_8E_FF),
        7 => rgb(0x9C_D8_FF),
        8 => rgb(0xFF_B9_00),
        9 => rgb(0xFF_8F_A3),
        10 => rgb(0xC5_C5_C5),
        11 => rgb(0x6C_C7_FF),
        12 => rgb(0x7F_D6_A0),
        13 => rgb(0x60_CD_FF),
        14 => rgb(0xFF_B9_00),
        15 => rgb(0xB0_B0_B0),
        16 => rgb(0x60_CD_FF),
        17 => rgb(0xC5_C5_C5),
        _ => accent_rgb(d.accent),
    }
}

fn icon_for_dock(slot: usize) -> Icon {
    match slot {
        0 => Icon::Grid,
        1 => Icon::Folder,
        2 => Icon::Terminal,
        3 => Icon::Monitor,
        4 => Icon::Globe,
        5 => Icon::Edit,
        6 => Icon::Image,
        7 => Icon::Gear,
        _ => Icon::Trash,
    }
}

fn dock_label(slot: usize) -> &'static str {
    match slot {
        0 => "启动台",
        1 => "文件",
        2 => "终端",
        3 => "任务监视器",
        4 => "浏览器",
        5 => "文本编辑",
        6 => "图片",
        7 => "设置",
        _ => "回收站",
    }
}

/// Dock 彩色图标（与启动器同一套 Fluent 调色板；开始按钮跟随强调色）。
fn dock_icon_color(slot: usize, d: &Desktop) -> u32 {
    match slot {
        0 => accent_rgb(d.accent),
        1 => rgb(0xFF_C8_57),
        2 => rgb(0x8F_E0_FF),
        3 => rgb(0x7F_E3_B8),
        4 => rgb(0x7F_B6_FF),
        5 => rgb(0x8F_D3_FF),
        6 => rgb(0xB4_8E_FF),
        _ => rgb(0xD6_D6_D6),
    }
}

/// 36px 启动器图标及其首个非透明像素行（不含阴影）。
/// 图标的 24 单位画布留白不同，记录栅格化结果，避免每帧额外试画一次。
fn icon_for_launcher(i: usize) -> (Icon, u16) {
    match i {
        0 => (Icon::Folder, 9),
        1 => (Icon::Terminal, 3),
        2 => (Icon::Monitor, 5),
        3 => (Icon::Gear, 1),
        4 => (Icon::Globe, 3),
        5 => (Icon::Edit, 3),
        6 => (Icon::Image, 5),
        7 => (Icon::Calculator, 2),
        8 => (Icon::Calendar, 3),
        9 => (Icon::Music, 5),
        10 => (Icon::Camera, 5),
        11 => (Icon::Mail, 6),
        12 => (Icon::Map, 5),
        13 => (Icon::Store, 5),
        14 => (Icon::Shield, 3),
        15 => (Icon::Disk, 6),
        16 => (Icon::Accessibility, 4),
        _ => (Icon::Info, 4),
    }
}

// ---------------------------------------------------------------------------
// 壁纸色块（设置页缩略图 / 图片应用）
// ---------------------------------------------------------------------------

fn paint_wallpaper_rect<T: PixelTarget>(t: &mut T, r: Rect, wp: usize, rad: u16) {
    if r.w.0 == 0 || r.h.0 == 0 {
        return;
    }
    let mut rc = RoundClip::new(t, r, rad);
    if wp == 0 {
        let mut y = r.origin.y.0;
        let y1 = r.origin.y.0 + r.h.0;
        while y < y1 {
            let sy = (((y - r.origin.y.0) as u32 * 800) / r.h.0.max(1) as u32).min(799);
            let mut x = r.origin.x.0;
            let x1 = r.origin.x.0 + r.w.0;
            while x < x1 {
                let sx = (((x - r.origin.x.0) as u32 * 1280) / r.w.0.max(1) as u32).min(1279);
                let c = rgb(raw_pixel(sx as u16, sy as u16));
                let nx = (x + 2).min(x1);
                rc.fill_span(y, x, nx, c);
                x += 2;
            }
            y += 1;
        }
        return;
    }
    let stops = wallpaper_stops(wp);
    let angled = wp == 3 || wp == 5;
    let mut y = r.origin.y.0;
    let y1 = r.origin.y.0 + r.h.0;
    while y < y1 {
        let yy = y - r.origin.y.0;
        if !angled {
            let tt = ((yy as u32 * 1000) / r.h.0.max(1) as u32) as u16;
            rc.fill_span(
                y,
                r.origin.x.0,
                r.origin.x.0 + r.w.0,
                rgb(grad_color(stops, tt)),
            );
        } else {
            let mut x = r.origin.x.0;
            let x1 = r.origin.x.0 + r.w.0;
            while x < x1 {
                let xx = x - r.origin.x.0;
                let mut tt = yy as i32 * 1000
                    + (r.w.0 as i32 / 2 - xx as i32) * 360 * 1000 / (r.h.0.max(1) as i32 * 2);
                tt = tt.clamp(0, 1000);
                let c = rgb(grad_color(stops, tt as u16));
                let nx = (x + 3).min(x1);
                rc.fill_span(y, x, nx, c);
                x += 3;
            }
        }
        y += 1;
    }
}

// ---------------------------------------------------------------------------
// 入口
// ---------------------------------------------------------------------------

/// ADR-802：脏矩形落入玻璃面板时，把裁剪扩到所有与裁剪盒相交的完整面板。
///
/// 玻璃背景模糊会回读面板矩形内的目标像素；如果只重绘脏矩形的一小条，条内是
/// 新底图、条外仍是上一帧的玻璃像素，模糊窗口会把旧玻璃当成背景模糊（反馈鬼影/接缝）。
/// 扩到整块面板后，`render` 的固定图层顺序会先把整块面板底图重画一遍，再做模糊；
/// 面板外的像素重画结果与整帧渲染一致，不会产生可见副作用。
///
/// 必须迭代到不动点：一块面板的完整矩形可能跨进另一块面板（例如小屏下
/// widget 第三块与 Dock 重叠），后者若只被裁剪盖住一部分，其模糊会被跳过或读到旧像素。
fn expand_glass_clip(d: &Desktop, clip: Rect) -> Rect {
    let mut panels = [rect(0, 0, 0, 0); 20];
    let mut n = 0usize;
    let mut i = 0usize;
    while i < 3 {
        panels[n] = d.widgets_rect(i);
        n += 1;
        i += 1;
    }
    if d.dock_enabled() && d.dock_shown() {
        panels[n] = d.dock_rect();
        n += 1;
    }
    panels[n] = d.taskbar_rect();
    n += 1;
    if d.control_open {
        let dy = 1000u16.saturating_sub(d.overlay_progress(d.control_anim)) * 8 / 1000;
        let p = d.control_panel_rect();
        panels[n] = rect(p.origin.x.0, p.origin.y.0.saturating_add(dy), p.w.0, p.h.0);
        n += 1;
    }
    if d.ctx.open {
        let dy = 1000u16.saturating_sub(d.overlay_progress(d.ctx_anim)) * 6 / 1000;
        let p = d.ctx_rect();
        panels[n] = rect(p.origin.x.0, p.origin.y.0.saturating_add(dy), p.w.0, p.h.0);
        n += 1;
    }
    if d.launcher_open {
        let dy = 1000u16.saturating_sub(d.overlay_progress(d.launcher_anim)) * 8 / 1000;
        let p = d.launcher_panel_rect();
        panels[n] = rect(p.origin.x.0, p.origin.y.0.saturating_add(dy), p.w.0, p.h.0);
        n += 1;
    }
    let mut out = clip;
    let mut changed = true;
    while changed {
        changed = false;
        let mut k = 0usize;
        while k < n {
            let p = panels[k];
            if p.w.0 > 0 && p.h.0 > 0 && rect_intersect(out, p).is_some() {
                let merged = rect_union(out, p);
                if merged.origin.x.0 != out.origin.x.0
                    || merged.origin.y.0 != out.origin.y.0
                    || merged.w.0 != out.w.0
                    || merged.h.0 != out.h.0
                {
                    out = merged;
                    changed = true;
                }
            }
            k += 1;
        }
    }
    out
}

fn render_clip(d: &Desktop, clip: Rect) -> Option<Rect> {
    let screen = rect(0, 0, d.screen().0, d.screen().1);
    let clip = rect_intersect(clip, screen)?;
    rect_intersect(expand_glass_clip(d, clip), screen)
}

pub(crate) fn render<T: PixelTarget>(d: &Desktop, target: &mut T, clip: Rect) {
    let Some(clip) = render_clip(d, clip) else { return };
    paint_below_taskbar(d, target, clip);
    blur_backdrop(&mut ClipTarget::new(target, clip), d.taskbar_rect(), 0);
    paint_from_taskbar(d, target, clip);
}

fn paint_below_taskbar<T: PixelTarget>(d: &Desktop, target: &mut T, clip: Rect) {
    let mut t = ClipTarget::new(target, clip);
    paint_wallpaper(d, &mut t);
    paint_watermark(d, &mut t);
    paint_desktop_icons(d, &mut t);
    paint_widgets(d, &mut t);
    paint_windows(d, &mut t);
    paint_music_overlays(d, &mut t);
}

fn paint_from_taskbar<T: PixelTarget>(d: &Desktop, target: &mut T, clip: Rect) {
    let mut t = ClipTarget::new(target, clip);
    paint_taskbar(d, &mut t);
    if d.control_open {
        paint_control_center(d, &mut t);
    }
    if d.ctx.open {
        paint_context_menu(d, &mut t);
    }
    if d.launcher_open {
        paint_launcher(d, &mut t);
    }
    paint_dock(d, &mut t);
    paint_icon_drag_ghost(d, &mut t);
    paint_icon_drag_insert_marker(d, &mut t);
    paint_icon_drag_tooltip(d, &mut t);
    if !d.hardware_cursor {
        draw_cursor_shape(&mut t, d.ptr.0, d.ptr.1, d.cursor_shape());
    }
}

// ---------------------------------------------------------------------------
// 桌面图标 / Widgets
// ---------------------------------------------------------------------------

fn paint_desktop_icon_art<T: PixelTarget>(
    d: &Desktop,
    t: &mut T,
    i: usize,
    cell: Rect,
    alpha: u8,
) {
    let b_px = d.icon_size.box_px();
    let b = rect(
        cell.origin.x.0 + cell.w.0.saturating_sub(b_px) / 2,
        cell.origin.y.0 + d.icon_size.box_offset_y(),
        b_px,
        b_px,
    );
    let gs = b.w.0.saturating_sub(6);
    let gr = rect(
        cell.origin.x.0 + cell.w.0.saturating_sub(gs) / 2,
        b.origin.y.0 + b.h.0.saturating_sub(gs) / 2,
        gs,
        gs,
    );
    let scale = |a: u8| -> u8 {
        if alpha == u8::MAX {
            a
        } else {
            ((a as u16 * alpha as u16 + 127) / 255) as u8
        }
    };
    let base = desktop_icon_color(i, d) & 0x00FF_FFFF;
    let icol = argb(alpha, base);
    // 1px 下方软投影，让彩色图标在亮/暗壁纸上都有 Win11 的悬浮感。
    draw_icon(
        t,
        rect(
            gr.origin.x.0.saturating_add(1),
            gr.origin.y.0.saturating_add(2),
            gs,
            gs,
        ),
        icon_for_desktop(i),
        argb(scale(0x66), 0x000000),
        false,
    );
    draw_icon(t, gr, icon_for_desktop(i), icol, false);
    // Win11 桌面标签：白字 + 下方 1px 半透明黑描影，保证壁纸上可读。
    let ly = cell.origin.y.0 + d.icon_size.label_y();
    let name = ICONS[i].name;
    let tw = text_w(name, 1);
    let lx = (cell.origin.x.0 + cell.w.0 / 2).saturating_sub(tw / 2);
    draw_text(
        t,
        lx.saturating_add(1),
        ly.saturating_add(1),
        name,
        argb(scale(0xB8), 0x000000),
        1,
    );
    draw_text(
        t,
        lx,
        ly.saturating_add(1),
        name,
        argb(scale(0x66), 0x000000),
        1,
    );
    draw_text(t, lx, ly, name, argb(alpha, 0xFFFFFF), 1);
}

fn paint_desktop_icon<T: PixelTarget>(d: &Desktop, t: &mut T, i: usize, drop_target: bool) {
    let cell = d.icon_cell_rect(i);
    let selected = d.selected_icon == i as i8;
    // 桌面图标：悬停不画任何底块或描边，保持壁纸上的干净图标；仅选中/拖动目标有高亮。
    let box_h = d.icon_size.label_y() + 24;
    let frame = rect(
        cell.origin.x.0 + 3,
        cell.origin.y.0 + 2,
        cell.w.0.saturating_sub(6),
        box_h.saturating_sub(4),
    );
    if drop_target {
        // 拖动压住的底部目标：强调描边 + 半透明强调底，提示松手将用该程序打开。
        blend_round(t, frame, 4, argb(0x38, accent_rgb(d.accent)));
        stroke_round(t, frame, 4, 2, accent_rgb(d.accent), false);
    } else if selected {
        blend_round(t, frame, 4, argb(0x30, accent_rgb(d.accent)));
        stroke_round(t, frame, 4, 1, argb(0x55, accent_rgb(d.accent)), true);
    }
    paint_desktop_icon_art(d, t, i, cell, 0xFF);
}

fn paint_desktop_icons<T: PixelTarget>(d: &Desktop, t: &mut T) {
    if !d.show_desktop_icons {
        return;
    }
    let target = if d.icon_drag >= 0 && d.icon_drag_moved && d.icon_drag_target >= 0 {
        (d.icon_drag_target as usize).min(ICON_COUNT - 1)
    } else {
        usize::MAX
    };
    // 被拖图标原位置保持正常绘制；跟随指针的只是顶层半透明幽灵，和 Windows 一样。
    let mut i = 0usize;
    while i < ICON_COUNT {
        paint_desktop_icon(d, t, i, i == target);
        i += 1;
    }
}

/// 拖动中跟随指针的半透明图标幽灵（含图标与标签，不吸附网格）。
fn paint_icon_drag_ghost<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let Some(cell) = d.icon_drag_ghost_rect() else {
        return;
    };
    let idx = d.icon_drag as usize;
    if idx >= ICON_COUNT {
        return;
    }
    paint_desktop_icon_art(d, t, idx, cell, 0xB0);
}

/// 拖动落在两个上下相邻图标的间隙时，顶部浮层画 Windows 风格细白插入线：
/// 2px 白线 + 两端 6px 高的内向小三角箭头（不是圆点）。
fn paint_icon_drag_insert_marker<T: PixelTarget>(d: &Desktop, t: &mut T) {
    if d.icon_drag_insert_line().is_none() {
        return;
    }
    let lower = d.icon_drag_insert;
    if lower < 0 || lower as usize >= ICON_COUNT {
        return;
    }
    let c = d.icon_cell_rect(lower as usize);
    let y = d.icon_drag_insert_y;
    let x0 = c.origin.x.0.saturating_add(10);
    let x1 = c
        .origin
        .x
        .0
        .saturating_add(c.w.0)
        .saturating_sub(10)
        .max(x0);
    let ly = y.saturating_sub(1);
    let lw = x1.saturating_sub(x0).saturating_add(1);
    blend_rect(t, rect(x0, ly, lw, 2), C_WHITE);
    if x1 < x0.saturating_add(2) {
        return;
    }
    // 两端箭头：外列高 6px，内列高 4px，朝线中心收尖（与 Windows 桌面插入线一致）。
    let cap_y = ly.saturating_sub(2);
    blend_rect(t, rect(x0, cap_y, 1, 6), C_WHITE);
    blend_rect(t, rect(x0.saturating_add(1), ly.saturating_sub(1), 1, 4), C_WHITE);
    blend_rect(t, rect(x1, cap_y, 1, 6), C_WHITE);
    blend_rect(t, rect(x1.saturating_sub(1), ly.saturating_sub(1), 1, 4), C_WHITE);
}

/// 拖动桌面图标压住另一图标时，顶部浮层显示「用 X 打开」（Windows 拖放提示）。
fn paint_icon_drag_tooltip<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let Some((tip, label)) = d.icon_drag_tooltip() else {
        return;
    };
    fill_round(t, tip, 6, rgb(0x20_28_38));
    stroke_round(t, tip, 6, 1, C_LINE, false);
    let cx = tip.origin.x.0.saturating_add(10);
    let cy = tip.origin.y.0.saturating_add(tip.h.0 / 2);
    let plus = accent_rgba(d.accent);
    blend_rect(t, rect(cx, cy.saturating_sub(1), 9, 2), plus);
    blend_rect(t, rect(cx.saturating_add(3), cy.saturating_sub(4), 2, 9), plus);
    let tx = cx.saturating_add(9).saturating_add(6);
    let ty = text_vcenter_y(tip.origin.y.0, tip.h.0, label);
    draw_text(t, tx, ty, label, C_TX, 1);
}

#[allow(clippy::too_many_arguments)]
fn widget_value_row<T: PixelTarget>(
    t: &mut T,
    x: u16,
    y: u16,
    w: u16,
    label: &'static str,
    value: &str,
    frac: u8,
    fill: u32,
) -> aui_core::A11y {
    draw_text(t, x, y, label, argb(0xC7, T_GLASS_INK), 1);
    draw_text_right(t, x + w, y, value, C_GLASS_INK, 1);
    let track_y = y + 22;
    let track = rect(x, track_y, w, 4);
    blend_round(t, track, 2, argb(0x28, 0xFFFFFF));
    // 填充宽度改走 aui-widgets::progress_bar 的千分比算法——它有 0/500/1000 三点单元测试覆盖
    // （progress_zero_has_no_fill / progress_half_is_half_width / progress_clamps_over_1000），
    // 比这里原来手写的 `(w*frac)/100` 多一层回归保护。像素仍用本文件自己的圆角渲染器画，
    // 不改视觉输出——aui_widgets::progress_bar 本身产出直角矩形，直接整体替换会丢圆角。
    let permille = ((frac as u32).min(100) * 10) as u16;
    let geom = aui_widgets::progress_bar(
        rect(x, track_y, w, 4),
        permille,
        argb(0x28, 0xFFFFFF),
        fill,
    );
    let fw = geom
        .cmds()
        .get(1)
        .and_then(|c| match c {
            aui_core::DrawCmd::FillRect { rect, .. } => Some(rect.w.0),
            _ => None,
        })
        .unwrap_or(0)
        .max(4);
    round_rect(t, rect(x, track_y, fw.min(w), 4), 2, fill, false);
    // 第一个真实调用方之外的第二个——这一行现在也带出了无障碍角色（ADR-576 的 role 映射）。
    aui_widgets::a11y_labeled("progress-bar", label)
        .unwrap_or_else(|| aui_core::A11y::new(aui_core::Role::ProgressBar, label))
}

fn paint_widgets<T: PixelTarget>(d: &Desktop, t: &mut T) {
    // Win11 小组件：中性 Acrylic（不再带深蓝染色），8px 圆角。
    let glass = argb(0xBD, 0x1C_1C_1C);
    // 1) 日期与天气 262×128
    let r0 = d.widgets_rect(0);
    glass_panel_ex(
        t,
        r0,
        glass,
        8,
        PANEL_SHADOW_SPREAD,
        PANEL_SHADOW_OFFSET_Y,
        0x60,
    );
    let x = r0.origin.x.0 + 14;
    let w = r0.w.0.saturating_sub(28);
    draw_text_semi(
        t,
        x,
        r0.origin.y.0 + 12,
        "日期与天气",
        argb(0xCC, T_GLASS_INK),
        1,
    );
    let mut clock = [0u8; 8];
    let n = fmt_clock(d.uptime_secs, &mut clock);
    let clock_s = core::str::from_utf8(&clock[..n]).unwrap_or("");
    draw_text(t, x, r0.origin.y.0 + 28, clock_s, C_GLASS_INK, 2);
    let mut ub = [0u8; 32];
    let un = fmt_uptime(d.uptime_secs, &mut ub);
    let up_s = core::str::from_utf8(&ub[..un]).unwrap_or("");
    draw_text(t, x, r0.origin.y.0 + 68, up_s, argb(0xC7, T_GLASS_INK), 1);
    draw_text(
        t,
        x,
        r0.origin.y.0 + 88,
        "上海 · 多云 · 14°C",
        argb(0xC7, T_GLASS_INK),
        1,
    );
    let _ = w;

    // 2) 系统 262×168
    let r1 = d.widgets_rect(1);
    glass_panel_ex(
        t,
        r1,
        glass,
        8,
        PANEL_SHADOW_SPREAD,
        PANEL_SHADOW_OFFSET_Y,
        0x60,
    );
    let x = r1.origin.x.0 + 14;
    let w = r1.w.0.saturating_sub(28);
    draw_text_semi(t, x, r1.origin.y.0 + 12, "系统", argb(0xCC, T_GLASS_INK), 1);
    let y = r1.origin.y.0 + 32;
    let cpu_pct = d.monitor.cpu_now();
    let mut cp = [0u8; 16];
    let cpu_s = fmt_u8_pct(cpu_pct, &mut cp);
    let mut mb = [0u8; 32];
    let mem_s = fmt_mem_mib(d.monitor.mem_used_mib(), d.monitor.mem_total_mib(), &mut mb);
    widget_value_row(t, x, y, w, "CPU", cpu_s, cpu_pct, accent_rgb(d.accent));
    widget_value_row(t, x, y + 40, w, "内存", mem_s, d.monitor.mem_now(), C_GREEN);
    let mut db = [0u8; 32];
    let disk_s = fmt_capacity_mib(d.monitor.disk_used_mib(), d.monitor.disk_total_mib(), &mut db);
    widget_value_row(
        t,
        x,
        y + 80,
        w,
        "磁盘",
        disk_s,
        d.monitor.disk_used_pct(),
        rgb(0xFF_B9_00),
    );

    // 3) 今日日程 262×98
    let r2 = d.widgets_rect(2);
    glass_panel_ex(
        t,
        r2,
        glass,
        8,
        PANEL_SHADOW_SPREAD,
        PANEL_SHADOW_OFFSET_Y,
        0x60,
    );
    let x = r2.origin.x.0 + 14;
    let w = r2.w.0.saturating_sub(28);
    draw_text_semi(
        t,
        x,
        r2.origin.y.0 + 12,
        "今日日程",
        argb(0xCC, T_GLASS_INK),
        1,
    );
    draw_text(t, x, r2.origin.y.0 + 32, "10:00 设计评审", C_GLASS_INK, 1);
    draw_text_right(t, x + w, r2.origin.y.0 + 32, "会议室 3", rgb(0x6C_D8_C4), 1);
    draw_text(t, x, r2.origin.y.0 + 54, "15:30 内核周会", C_GLASS_INK, 1);
    draw_text_right(t, x + w, r2.origin.y.0 + 54, "线上", rgb(0x8F_B4_E8), 1);
}

// ---------------------------------------------------------------------------
// 窗口外壳 + 各应用
// ---------------------------------------------------------------------------

fn window_title(app: App) -> &'static str {
    match app {
        App::Terminal => "终端 — aurora@os",
        App::Editor => "文本编辑",
        _ => app.title(),
    }
}

/// 编辑器顶行右侧控件：项目胶囊 + 文件名，右侧运行/搜索/设置；整组与菜单栏同一行。
/// 窗口三点由后置 `paint_caption_buttons` 画在菜单栏最左端（`文件 编辑` 左侧）。
fn paint_editor_topbar_controls<T: PixelTarget>(d: &Desktop, t: &mut T, focused: bool) {
    let pp = d.editor_project_pill_rect();
    if pp.w.0 == 0 {
        return;
    }
    let hov_p = d.hover_is(pp);
    d.note_window_clickable(App::Editor, pp);
    fill_round(t, pp, 6, if hov_p { edpal(d).menu_hover_bg } else { edpal(d).island });
    stroke_round(t, pp, 6, 1, edpal(d).border, false);
    draw_icon(
        t,
        rect(pp.origin.x.0 + 8, pp.origin.y.0 + 5, 14, 14),
        Icon::Folder,
        edpal(d).accent,
        false,
    );
    draw_text_clipped(
        t,
        pp.origin.x.0 + 26,
        pp.origin.y.0 + 4,
        "aurora-os",
        edpal(d).top_fg,
        1,
        Some(pp.origin.x.0 + pp.w.0.saturating_sub(18)),
    );
    draw_icon(
        t,
        rect(
            pp.origin.x.0 + pp.w.0.saturating_sub(16),
            pp.origin.y.0 + 7,
            10,
            10,
        ),
        Icon::ChevronDown,
        edpal(d).top_muted,
        false,
    );
    // 右侧工具控件先算出来，中间文件名只画到它们左边，避免重叠。
    let rp = d.editor_run_pill_rect();
    let sr = d.editor_top_search_rect();
    let gr = d.editor_top_settings_rect();
    let label_x = pp.origin.x.0 + pp.w.0 + 10;
    let label_right = if rp.w.0 > 0 {
        rp.origin.x.0
    } else {
        sr.origin.x.0
    }
    .saturating_sub(12);
    if label_x + 16 < label_right {
        draw_icon(
            t,
            rect(label_x, pp.origin.y.0 + 5, 14, 14),
            Icon::FileText,
            if focused { edpal(d).top_fg } else { edpal(d).top_muted },
            false,
        );
        let tx = label_x + 20;
        let ty = pp.origin.y.0 + 4;
        let name = d.ed_file.name();
        draw_text_clipped(t, tx, ty, name, edpal(d).top_fg, 1, Some(label_right));
        let nw = text_w(name, 1);
        if d.ed_file.read_only && tx + nw + 28 < label_right {
            draw_text(t, tx + nw + 8, ty, "只读", edpal(d).top_muted, 1);
        }
    }
    let hov_r = d.hover_is(rp);
    if rp.w.0 > 0 {
        d.note_window_clickable(App::Editor, rp);
        fill_round(t, rp, 6, if hov_r { edpal(d).menu_hover_bg } else { edpal(d).island });
        stroke_round(t, rp, 6, 1, edpal(d).border, false);
        draw_play_triangle(t, rp.origin.x.0 + 12, rp.origin.y.0 + 7, edpal(d).run_green);
        if let Some(label) = d.editor_run_pill_label() {
            draw_text_clipped(
                t,
                rp.origin.x.0 + 27,
                rp.origin.y.0 + 4,
                label,
                edpal(d).top_fg,
                1,
                Some(rp.origin.x.0 + rp.w.0.saturating_sub(16)),
            );
        }
        draw_icon(
            t,
            rect(
                rp.origin.x.0 + rp.w.0.saturating_sub(16),
                rp.origin.y.0 + 7,
                10,
                10,
            ),
            Icon::ChevronDown,
            edpal(d).top_muted,
            false,
        );
    }
    let hov_s = d.hover_is(sr);
    d.note_window_clickable(App::Editor, sr);
    if d.ed_search_open {
        fill_round(t, sr, 6, edpal(d).tool_active);
    } else if hov_s {
        fill_round(t, sr, 6, edpal(d).menu_hover_bg);
    }
    draw_icon(
        t,
        rect(sr.origin.x.0 + 6, sr.origin.y.0 + 5, 14, 14),
        Icon::Search,
        if hov_s || d.ed_search_open { edpal(d).top_fg } else { edpal(d).top_muted },
        false,
    );
    let hov_g = d.hover_is(gr);
    d.note_window_clickable(App::Editor, gr);
    if hov_g {
        fill_round(t, gr, 6, edpal(d).menu_hover_bg);
    }
    draw_icon(
        t,
        rect(gr.origin.x.0 + 6, gr.origin.y.0 + 5, 14, 14),
        Icon::Gear,
        if hov_g { edpal(d).top_fg } else { edpal(d).top_muted },
        false,
    );
}

fn paint_window_chrome<T: PixelTarget>(
    _d: &Desktop,
    t: &mut T,
    app: App,
    wr: Rect,
    focused: bool,
) {
    if app == App::Files || app == App::Terminal || app == App::Editor {
        // Files 使用 host-ui 的自定义顶部栏（侧栏通顶 + 搜索框），不画标题；
        // Terminal 不再有独立标题行：窗口控制圆点并入 tab 栏左端（ADR-827）；
        // Editor 同样无独立标题行：三点并入菜单栏左端、顶部控件与菜单同一行。
        return;
    }
    // host-ui WindowFrame：标题在标题栏水平居中，常规字重；控制圆点/三键由后置层绘制。
    let title = window_title(app);
    let tw = text_w(title, 1);
    let x = wr.origin.x.0 + wr.w.0.saturating_sub(tw) / 2;
    let y = wr.origin.y.0 + WINDOW_TITLEBAR_H.saturating_sub(16) / 2;
    draw_text(t, x, y, title, if focused { C_TX } else { C_TX2 }, 1);
}

/// 窗口控制按钮：
/// - host-ui 默认（`window-button-style = 0`）：左上红黄绿三点，整组悬停时显示关闭/最小化/最大化符号；
/// - `window-button-style = 1`：右上 34×26 三键（最小化 / 最大化或还原 / 关闭）。
fn paint_caption_buttons<T: PixelTarget>(d: &Desktop, t: &mut T, app: App, focused: bool) {
    let maxed = d.wins[app.index()].maximized;
    if d.settings_ui.display.window_button_style == 1 {
        let mut slot = 0u8;
        while slot < 3 {
            let r = d.caption_btn_rect(app, slot);
            d.note_window_clickable(app, r);
            let hover = d.caption_hover(app, slot);
            if hover {
                let bg = if slot == 2 { rgb(0xD9_3A_3A) } else { C_BG3 };
                fill_round(t, r, 6, bg);
            }
            let fg = if hover && slot == 2 {
                C_WHITE
            } else if hover || focused {
                C_TX
            } else {
                C_TX2
            };
            let glyph = match slot {
                0 => Icon::MinGlyph,
                1 if maxed => Icon::RestoreGlyph,
                1 => Icon::MaxGlyph,
                _ => Icon::CloseGlyph,
            };
            let gr = rect(
                r.origin.x.0 + r.w.0 / 2 - 7,
                r.origin.y.0 + r.h.0 / 2 - 7,
                14,
                14,
            );
            draw_icon(t, gr, glyph, fg, false);
            slot += 1;
        }
        return;
    }
    let group_hover = d.caption_group_hover(app);
    let mut slot = 0u8;
    while slot < 3 {
        let r = d.caption_btn_rect(app, slot);
        d.note_window_clickable(app, r);
        let dot_hover = d.caption_hover(app, slot);
        let colored = focused || group_hover || dot_hover;
        let color = if colored {
            match slot {
                0 => rgb(0xFE_BC_2E), // 最小化：黄
                1 => rgb(0x28_C8_40), // 最大化/还原：绿
                _ => rgb(0xFF_5F_57), // 关闭：红
            }
        } else {
            rgb(0x5B_64_75)
        };
        let cx = r.origin.x.0.saturating_add(r.w.0 / 2);
        let cy = r.origin.y.0.saturating_add(r.h.0 / 2);
        // 所有窗口统一 12px 圆点（终端 tab 栏 / 编辑器菜单栏与设置等标题栏窗口一致）。
        let dot_r = WINDOW_DOT / 2;
        fill_circle(t, cx, cy, dot_r, color);
        if group_hover || dot_hover {
            let glyph = match slot {
                0 => Icon::MinGlyph,
                1 if maxed => Icon::RestoreGlyph,
                1 => Icon::MaxGlyph,
                _ => Icon::CloseGlyph,
            };
            let ink = match slot {
                0 => rgb(0x99_57_00),
                1 => rgb(0x00_65_00),
                _ => rgb(0x4D_00_00),
            };
            let gr = rect(
                cx.saturating_sub(4),
                cy.saturating_sub(4),
                8,
                8,
            );
            draw_icon(t, gr, glyph, ink, false);
        }
        slot += 1;
    }
}

fn window_border_color(focused: bool) -> u32 {
    if focused {
        C_LINE_FOCUS
    } else {
        C_LINE
    }
}

fn paint_window<T: PixelTarget>(d: &Desktop, t: &mut T, app: App) {
    let wr = d.win_rect(app);
    let focused = d.focus == app.index() as i8;
    let maxed = d.wins[app.index()].maximized;
    let rad = if maxed { 0 } else { WINDOW_RADIUS };
    if !maxed {
        window_shadow(t, wr, focused);
    }
    let bw = 1u16;
    // Win11 窗口外框是中性 hairline，不再用整圈高饱和蓝框；聚焦只略微提亮。
    let border = window_border_color(focused);
    fill_round(t, wr, rad, border);
    let inner = rect(
        wr.origin.x.0 + bw,
        wr.origin.y.0 + bw,
        wr.w.0.saturating_sub(bw * 2),
        wr.h.0.saturating_sub(bw * 2),
    );
    let irad = rad.saturating_sub(bw);
    fill_round(t, inner, irad, C_BG2);
    let mut wct = RoundClip::new(t, inner, irad);
    paint_window_chrome(d, &mut wct, app, wr, focused);
    match app {
        App::Files => paint_files(d, &mut wct),
        App::Terminal => paint_terminal(d, &mut wct),
        App::Settings => paint_settings(d, &mut wct),
        App::Calculator => paint_calculator(d, &mut wct),
        App::Editor => paint_editor(d, &mut wct),
        App::About => paint_about(d, &mut wct),
        App::Monitor => paint_monitor(d, &mut wct),
        App::Browser => paint_browser(d, &mut wct),
        App::Photos => paint_photos(d, &mut wct),
        App::Store => paint_store(d, &mut wct),
        App::Calendar => paint_calendar(d, &mut wct),
        App::Music => paint_music(d, &mut wct),
        App::Security => paint_security(d, &mut wct),
    }
    // 后置绘制 caption 按钮：对所有应用（含自绘顶部栏的 Files）始终可见且可点击。
    paint_caption_buttons(d, &mut wct, app, focused);
}

// ---------------------------------------------------------------------------
// 软件中心（ADR-862）：独立 crate `aui-store` 的绘制适配器
// ---------------------------------------------------------------------------

#[cfg(feature = "store")]
fn store_palette(d: &Desktop) -> aui_store::Palette {
    let ac = d.accent;
    aui_store::Palette {
        bg1: rgb(T_BG1),
        bg2: rgb(T_BG2),
        bg3: rgb(T_BG3),
        line: rgb(T_LINE),
        tx: rgb(T_TX),
        tx2: rgb(T_TX2),
        tx3: rgb(T_TX3),
        accent: accent_rgba(ac),
        accent_dark: rgb(ACCENT_DARKS[(ac as usize) % 4]),
        accent_soft: accent_soft(ac),
        accent_ink: rgb(accent_ink(ac)),
        on_accent: on_accent(ac),
        warn: rgb(T_WARN),
        pop: rgb(0x0B_12_20),
        pop_edge: rgb(T_LINE_FOCUS),
        glass_ink: rgb(T_GLASS_INK),
        btn_hover: rgb(T_BTN_HOVER),
    }
}

#[cfg(feature = "store")]
fn store_icon_mapped(ic: aui_store::StoreIcon) -> Icon {
    match ic {
        aui_store::StoreIcon::Store => Icon::Store,
        aui_store::StoreIcon::Grid => Icon::Grid,
        aui_store::StoreIcon::Refresh => Icon::Refresh,
        aui_store::StoreIcon::Terminal => Icon::Terminal,
        aui_store::StoreIcon::Globe => Icon::Globe,
        aui_store::StoreIcon::Edit => Icon::Edit,
        aui_store::StoreIcon::Music => Icon::Music,
        aui_store::StoreIcon::Camera => Icon::Camera,
        aui_store::StoreIcon::Shield => Icon::Shield,
        aui_store::StoreIcon::Image => Icon::Image,
        aui_store::StoreIcon::Drive => Icon::Drive,
        aui_store::StoreIcon::Activity => Icon::Activity,
    }
}

#[cfg(feature = "store")]
fn store_fill<T: PixelTarget>(t: &mut T, r: Rect, color: u32) {
    let a = color >> 24;
    if a == 0 || r.w.0 == 0 || r.h.0 == 0 {
        return;
    }
    if a == 255 {
        fill_rect(t, r, color);
    } else {
        blend_rect(t, r, color);
    }
}

#[cfg(feature = "store")]
fn store_fill_round<T: PixelTarget>(t: &mut T, r: Rect, rad: u16, color: u32) {
    let a = color >> 24;
    if a == 0 || r.w.0 == 0 || r.h.0 == 0 {
        return;
    }
    if a == 255 {
        fill_round(t, r, rad, color);
    } else {
        blend_round(t, r, rad, color);
    }
}

#[cfg(feature = "store")]
#[allow(clippy::too_many_arguments)]
fn store_text<T: PixelTarget>(
    t: &mut T,
    r: Rect,
    s: &str,
    color: u32,
    scale: u16,
    bold: bool,
    align: aui_store::TextAlign,
) {
    if s.is_empty() || r.w.0 == 0 || r.h.0 == 0 {
        return;
    }
    let weight = if bold {
        FontWeight::SemiBold
    } else {
        FontWeight::Regular
    };
    let tw = text_w_weight(s, scale, weight);
    let x = match align {
        aui_store::TextAlign::Left => r.origin.x.0,
        aui_store::TextAlign::Center => r
            .origin
            .x
            .0
            .saturating_add(r.w.0.saturating_sub(tw) / 2),
    };
    let y = text_vcenter_y(r.origin.y.0, r.h.0, s);
    let max_x = r.origin.x.0.saturating_add(r.w.0);
    draw_text_clipped_weight(t, x, y, s, color, scale, Some(max_x), weight);
}

#[cfg(feature = "store")]
fn store_fill_round_gradient<T: PixelTarget>(
    t: &mut T,
    r: Rect,
    rad: u16,
    c0: u32,
    c1: u32,
    c2: u32,
) {
    if r.w.0 == 0 || r.h.0 == 0 {
        return;
    }
    let rad = norm_rad(r, rad);
    let geom = RoundSdf::new(r, rad);
    let (sw, sh) = t.size();
    let x0 = r.origin.x.0;
    let x1 = x0.saturating_add(r.w.0).min(sw.0);
    let y0 = r.origin.y.0;
    let y1 = y0.saturating_add(r.h.0).min(sh.0);
    let c0 = c0 & 0x00FF_FFFF;
    let c1 = c1 & 0x00FF_FFFF;
    let c2 = c2 & 0x00FF_FFFF;
    // 110deg 近似：水平为主 + 纵向 0.342 的投影，前 55% c0→c1，后 45% c1→c2。
    let denom = (r.w.0 as u32).max(1) + (r.h.0 as u32) * 342 / 1000;
    let mut y = y0;
    while y < y1 {
        let mut x = x0;
        while x < x1 {
            let cov = geom.cov(x, y);
            if cov != 0 {
                let dx = (x - x0) as u32;
                let dy = (y - y0) as u32;
                let proj = dx + dy * 342 / 1000;
                let u = (proj * 1000 / denom.max(1)).min(1000);
                let col = if u <= 550 {
                    mix(c0, c1, (u * 100 / 550) as u16)
                } else {
                    mix(c1, c2, ((u - 550) * 100 / 450) as u16)
                };
                if cov == 255 {
                    t.fill_span(y, x, x + 1, rgb(col));
                } else {
                    t.blend_span(y, x, x + 1, argb(cov, col));
                }
            }
            x += 1;
        }
        y += 1;
    }
}

#[cfg(feature = "store")]
fn store_intersect(a: Rect, b: Rect) -> Option<Rect> {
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

#[cfg(feature = "store")]
struct StoreCanvas<'a, 't, T: PixelTarget> {
    d: &'a Desktop,
    t: &'t mut T,
    clip: Option<Rect>,
}

#[cfg(feature = "store")]
impl<T: PixelTarget> aui_store::StoreDraw for StoreCanvas<'_, '_, T> {
    fn fill(&mut self, r: Rect, color: u32) {
        let c = self.clip;
        if let Some(clip) = c {
            let mut t = RoundClip::new(&mut *self.t, clip, 0);
            store_fill(&mut t, r, color);
        } else {
            store_fill(&mut *self.t, r, color);
        }
    }

    fn fill_round(&mut self, r: Rect, radius: u16, color: u32) {
        let c = self.clip;
        if let Some(clip) = c {
            let mut t = RoundClip::new(&mut *self.t, clip, 0);
            store_fill_round(&mut t, r, radius, color);
        } else {
            store_fill_round(&mut *self.t, r, radius, color);
        }
    }

    fn stroke_round(&mut self, r: Rect, radius: u16, thickness: u16, color: u32) {
        let blend = (color >> 24) != 0xFF;
        let c = self.clip;
        if let Some(clip) = c {
            let mut t = RoundClip::new(&mut *self.t, clip, 0);
            stroke_round(&mut t, r, radius, thickness, color, blend);
        } else {
            stroke_round(&mut *self.t, r, radius, thickness, color, blend);
        }
    }

    fn fill_round_gradient(&mut self, r: Rect, radius: u16, c0: u32, c1: u32, c2: u32) {
        let c = self.clip;
        if let Some(clip) = c {
            let mut t = RoundClip::new(&mut *self.t, clip, 0);
            store_fill_round_gradient(&mut t, r, radius, c0, c1, c2);
        } else {
            store_fill_round_gradient(&mut *self.t, r, radius, c0, c1, c2);
        }
    }

    fn text(
        &mut self,
        r: Rect,
        s: &str,
        color: u32,
        scale: u16,
        bold: bool,
        align: aui_store::TextAlign,
    ) {
        let c = self.clip;
        if let Some(clip) = c {
            let mut t = RoundClip::new(&mut *self.t, clip, 0);
            store_text(&mut t, r, s, color, scale, bold, align);
        } else {
            store_text(&mut *self.t, r, s, color, scale, bold, align);
        }
    }

    fn text_width(&self, s: &str, scale: u16, bold: bool) -> u16 {
        let weight = if bold {
            FontWeight::SemiBold
        } else {
            FontWeight::Regular
        };
        text_w_weight(s, scale, weight)
    }

    fn icon(&mut self, r: Rect, icon: aui_store::StoreIcon, color: u32) {
        let ic = store_icon_mapped(icon);
        let c = self.clip;
        if let Some(clip) = c {
            let mut t = RoundClip::new(&mut *self.t, clip, 0);
            draw_icon(&mut t, r, ic, color, false);
        } else {
            draw_icon(&mut *self.t, r, ic, color, false);
        }
    }

    fn set_clip(&mut self, clip: Rect) {
        self.clip = Some(clip);
    }

    fn clear_clip(&mut self) {
        self.clip = None;
    }

    fn clickable(&mut self, r: Rect) {
        let vis = match self.clip {
            Some(c) => store_intersect(r, c),
            None => Some(r),
        };
        if let Some(r) = vis {
            self.d.note_window_clickable(App::Store, r);
        }
    }
}

#[cfg(feature = "store")]
fn paint_store<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let c = d.content_rect(App::Store);
    let pal = store_palette(d);
    let mut canvas = StoreCanvas {
        d,
        t,
        clip: None,
    };
    aui_store::paint(&mut canvas, &d.store, c, d.ptr, &pal);
}

#[cfg(not(feature = "store"))]
fn paint_store<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let c = d.content_rect(App::Store);
    fill_rect(t, c, C_BG2);
}


// ---------------------------------------------------------------------------
// 日历（ADR-863）：独立 crate `aui-calendar` 的绘制适配器
// ---------------------------------------------------------------------------

#[cfg(feature = "calendar")]
fn calendar_palette(d: &Desktop) -> aui_calendar::Palette {
    let ac = d.accent;
    aui_calendar::Palette {
        bg1: rgb(T_BG1),
        bg2: rgb(T_BG2),
        bg3: rgb(T_BG3),
        line: rgb(T_LINE),
        tx: rgb(T_TX),
        tx2: rgb(T_TX2),
        tx3: rgb(T_TX3),
        accent: accent_rgba(ac),
        accent_soft: accent_soft(ac),
        accent_ink: rgb(accent_ink(ac)),
        on_accent: on_accent(ac),
        pop: rgb(0x0B_12_20),
        pop_edge: rgb(T_LINE_FOCUS),
        btn_hover: rgb(T_BTN_HOVER),
        warn: rgb(T_WARN),
    }
}

#[cfg(feature = "calendar")]
fn calendar_icon_mapped(ic: aui_calendar::CalendarIcon) -> Icon {
    match ic {
        aui_calendar::CalendarIcon::Plus => Icon::Plus,
        aui_calendar::CalendarIcon::Search => Icon::Search,
        aui_calendar::CalendarIcon::Check => Icon::Check,
        aui_calendar::CalendarIcon::ChevronLeft => Icon::ChevronLeft,
        aui_calendar::CalendarIcon::ChevronRight => Icon::ChevronRight,
        aui_calendar::CalendarIcon::Close => Icon::CloseGlyph,
        aui_calendar::CalendarIcon::Trash => Icon::Trash,
    }
}

#[cfg(feature = "calendar")]
fn cal_fill<T: PixelTarget>(t: &mut T, r: Rect, color: u32) {
    let a = color >> 24;
    if a == 0 || r.w.0 == 0 || r.h.0 == 0 {
        return;
    }
    if a == 255 {
        fill_rect(t, r, color);
    } else {
        blend_rect(t, r, color);
    }
}

#[cfg(feature = "calendar")]
fn cal_fill_round<T: PixelTarget>(t: &mut T, r: Rect, rad: u16, color: u32) {
    let a = color >> 24;
    if a == 0 || r.w.0 == 0 || r.h.0 == 0 {
        return;
    }
    if a == 255 {
        fill_round(t, r, rad, color);
    } else {
        blend_round(t, r, rad, color);
    }
}

#[cfg(feature = "calendar")]
#[allow(clippy::too_many_arguments)]
fn calendar_text<T: PixelTarget>(
    t: &mut T,
    r: Rect,
    s: &str,
    color: u32,
    scale: u16,
    bold: bool,
    align: aui_calendar::TextAlign,
) {
    if s.is_empty() || r.w.0 == 0 || r.h.0 == 0 {
        return;
    }
    let weight = if bold {
        FontWeight::SemiBold
    } else {
        FontWeight::Regular
    };
    let tw = text_w_weight(s, scale, weight);
    let x = match align {
        aui_calendar::TextAlign::Left => r.origin.x.0,
        aui_calendar::TextAlign::Center => r
            .origin
            .x
            .0
            .saturating_add(r.w.0.saturating_sub(tw) / 2),
        aui_calendar::TextAlign::Right => r.origin.x.0.saturating_add(r.w.0.saturating_sub(tw)),
    };
    let y = text_vcenter_y(r.origin.y.0, r.h.0, s);
    let max_x = r.origin.x.0.saturating_add(r.w.0);
    draw_text_clipped_weight(t, x, y, s, color, scale, Some(max_x), weight);
}

#[cfg(feature = "calendar")]
fn cal_intersect(a: Rect, b: Rect) -> Option<Rect> {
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

#[cfg(feature = "calendar")]
struct CalendarCanvas<'a, 't, T: PixelTarget> {
    d: &'a Desktop,
    t: &'t mut T,
    clip: Option<Rect>,
}

#[cfg(feature = "calendar")]
impl<T: PixelTarget> aui_calendar::CalendarDraw for CalendarCanvas<'_, '_, T> {
    fn fill(&mut self, r: Rect, color: u32) {
        let c = self.clip;
        if let Some(clip) = c {
            let mut t = RoundClip::new(&mut *self.t, clip, 0);
            cal_fill(&mut t, r, color);
        } else {
            cal_fill(&mut *self.t, r, color);
        }
    }

    fn fill_round(&mut self, r: Rect, radius: u16, color: u32) {
        let c = self.clip;
        if let Some(clip) = c {
            let mut t = RoundClip::new(&mut *self.t, clip, 0);
            cal_fill_round(&mut t, r, radius, color);
        } else {
            cal_fill_round(&mut *self.t, r, radius, color);
        }
    }

    fn stroke_round(&mut self, r: Rect, radius: u16, thickness: u16, color: u32) {
        let blend = (color >> 24) != 0xFF;
        let c = self.clip;
        if let Some(clip) = c {
            let mut t = RoundClip::new(&mut *self.t, clip, 0);
            stroke_round(&mut t, r, radius, thickness, color, blend);
        } else {
            stroke_round(&mut *self.t, r, radius, thickness, color, blend);
        }
    }

    fn text(
        &mut self,
        r: Rect,
        s: &str,
        color: u32,
        scale: u16,
        bold: bool,
        align: aui_calendar::TextAlign,
    ) {
        let c = self.clip;
        if let Some(clip) = c {
            let mut t = RoundClip::new(&mut *self.t, clip, 0);
            calendar_text(&mut t, r, s, color, scale, bold, align);
        } else {
            calendar_text(&mut *self.t, r, s, color, scale, bold, align);
        }
    }

    fn text_width(&self, s: &str, scale: u16, bold: bool) -> u16 {
        let weight = if bold {
            FontWeight::SemiBold
        } else {
            FontWeight::Regular
        };
        text_w_weight(s, scale, weight)
    }

    fn icon(&mut self, r: Rect, icon: aui_calendar::CalendarIcon, color: u32) {
        let ic = calendar_icon_mapped(icon);
        let c = self.clip;
        if let Some(clip) = c {
            let mut t = RoundClip::new(&mut *self.t, clip, 0);
            draw_icon(&mut t, r, ic, color, false);
        } else {
            draw_icon(&mut *self.t, r, ic, color, false);
        }
    }

    fn set_clip(&mut self, clip: Rect) {
        self.clip = Some(clip);
    }

    fn clear_clip(&mut self) {
        self.clip = None;
    }

    fn clickable(&mut self, r: Rect) {
        let vis = match self.clip {
            Some(c) => cal_intersect(r, c),
            None => Some(r),
        };
        if let Some(r) = vis {
            self.d.note_window_clickable(App::Calendar, r);
        }
    }
}

#[cfg(feature = "calendar")]
fn paint_calendar<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let c = d.content_rect(App::Calendar);
    let pal = calendar_palette(d);
    let mut canvas = CalendarCanvas {
        d,
        t,
        clip: None,
    };
    aui_calendar::paint(&mut canvas, &d.calendar, c, d.ptr, &pal);
}

#[cfg(not(feature = "calendar"))]
fn paint_calendar<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let c = d.content_rect(App::Calendar);
    fill_rect(t, c, C_BG2);
}

fn paint_windows<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let mut k = 0usize;
    while k < d.window_stack().len() {
        let idx = d.window_stack()[k] as usize;
        if let Some(app) = App::from_index(idx) {
            let w = &d.wins[idx];
            if w.open && !w.minimized {
                paint_window(d, t, app);
            }
        }
        k += 1;
    }
}

// ---------------------------------------------------------------------------
// 文件应用
// ---------------------------------------------------------------------------

fn push_bytes<const N: usize>(buf: &mut [u8; N], len: &mut usize, s: &str) {
    for &b in s.as_bytes() {
        if *len < N {
            buf[*len] = b;
            *len += 1;
        }
    }
}

fn buf_as_str(buf: &[u8], len: usize) -> &str {
    core::str::from_utf8(&buf[..len]).unwrap_or("")
}

fn fmt_u8_pct(v: u8, out: &mut [u8; 16]) -> &str {
    let mut l = 0usize;
    let mut tmp = [0u8; 12];
    let s = fmt_u32(v as u32, &mut tmp);
    push_bytes(out, &mut l, s);
    push_bytes(out, &mut l, "%");
    buf_as_str(out, l)
}

fn fmt_tenths(v: u16, out: &mut [u8; 16]) -> &str {
    let mut l = 0usize;
    let mut tmp = [0u8; 12];
    let s = fmt_u32((v / 10) as u32, &mut tmp);
    push_bytes(out, &mut l, s);
    push_bytes(out, &mut l, ".");
    let frac = (v % 10) as u8;
    let digit = [b'0' + frac];
    push_bytes(out, &mut l, core::str::from_utf8(&digit).unwrap_or("0"));
    buf_as_str(out, l)
}

/// 内存已用/总量：≥1024 MiB 用 GiB（一位小数），否则 MiB；总量 0 显示 —。
fn fmt_mem_mib(used: u32, total: u32, out: &mut [u8; 32]) -> &str {
    let mut l = 0usize;
    if total == 0 {
        push_bytes(out, &mut l, "—");
        return buf_as_str(out, l);
    }
    if total >= 1024 {
        let u10 = ((used as u64 * 10) / 1024).min(u16::MAX as u64) as u16;
        let t10 = ((total as u64 * 10) / 1024).min(u16::MAX as u64) as u16;
        let mut a = [0u8; 16];
        let mut b = [0u8; 16];
        push_bytes(out, &mut l, fmt_tenths(u10, &mut a));
        push_bytes(out, &mut l, " / ");
        push_bytes(out, &mut l, fmt_tenths(t10, &mut b));
        push_bytes(out, &mut l, " GB");
    } else {
        let mut a = [0u8; 12];
        let mut b = [0u8; 12];
        push_bytes(out, &mut l, fmt_u32(used, &mut a));
        push_bytes(out, &mut l, " / ");
        push_bytes(out, &mut l, fmt_u32(total, &mut b));
        push_bytes(out, &mut l, " MiB");
    }
    buf_as_str(out, l)
}

/// 磁盘已用/总量：≥10 GiB 用整 GB，否则 MiB；总量 0（未知）显示 —。
fn fmt_capacity_mib(used: u32, total: u32, out: &mut [u8; 32]) -> &str {
    let mut l = 0usize;
    if total == 0 {
        push_bytes(out, &mut l, "—");
        return buf_as_str(out, l);
    }
    let mut a = [0u8; 12];
    let mut b = [0u8; 12];
    if total >= 10 * 1024 {
        push_bytes(out, &mut l, fmt_u32(used / 1024, &mut a));
        push_bytes(out, &mut l, " / ");
        push_bytes(out, &mut l, fmt_u32(total / 1024, &mut b));
        push_bytes(out, &mut l, " GB");
    } else {
        push_bytes(out, &mut l, fmt_u32(used, &mut a));
        push_bytes(out, &mut l, " / ");
        push_bytes(out, &mut l, fmt_u32(total, &mut b));
        push_bytes(out, &mut l, " MiB");
    }
    buf_as_str(out, l)
}

fn fmt_size_bytes(bytes: u32, out: &mut [u8; 24]) -> &str {
    if bytes < 1024 {
        let mut l = 0usize;
        let mut tmp = [0u8; 12];
        let s = fmt_u32(bytes, &mut tmp);
        push_bytes(out, &mut l, s);
        push_bytes(out, &mut l, " B");
        return buf_as_str(out, l);
    }
    fmt_size_kb((bytes + 1023) / 1024, out)
}

fn fmt_size_kb(kb: u32, out: &mut [u8; 24]) -> &str {
    let mut l = 0usize;
    let mut tmp = [0u8; 12];
    if kb < 1024 {
        let s = fmt_u32(kb, &mut tmp);
        push_bytes(out, &mut l, s);
        push_bytes(out, &mut l, " KB");
    } else {
        let mb = (kb + 512) / 1024;
        let s = fmt_u32(mb, &mut tmp);
        push_bytes(out, &mut l, s);
        push_bytes(out, &mut l, " MB");
    }
    buf_as_str(out, l)
}

fn file_kind_visual(kind: u8, accent: u8) -> (Icon, u32) {
    match kind {
        FK_DIR => (Icon::Folder, accent_rgb(accent)),
        FK_DOC => (Icon::FileText, rgb(0x7F_A6_E6)),
        FK_IMAGE => (Icon::Image, C_GREEN),
        FK_CODE => (Icon::Terminal, C_WARN),
        FK_TEXT => (Icon::FileText, rgb(0x93_B4_F0)),
        FK_BIN => (Icon::Drive, rgb(0xE3_A8_57)),
        FK_AUDIO => (Icon::Music, rgb(0xA7_8B_FA)),
        _ => (Icon::FileText, C_TX3),
    }
}

/// 按 24 单位画布内的图形中点补偿，缩放后取整到像素。仅移动图标，不改命中框。
fn centered_icon_rect(row: Rect, x: u16, size: u16, icon: Icon) -> Rect {
    let y = row.origin.y.0 + row.h.0.saturating_sub(size) / 2;
    let unit = (size + 12) / 24;
    let y = match icon {
        Icon::Folder | Icon::Search => y.saturating_sub(unit),
        Icon::Download | Icon::Up => y + unit,
        _ => y,
    };
    rect(x, y, size, size)
}

fn paint_files<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let wr = d.win_rect(App::Files);
    let ww = wr.w.0;
    let hh = wr.h.0;
    fill_rect(
        t,
        rect(
            wr.origin.x.0 + 1,
            wr.origin.y.0 + 1,
            ww.saturating_sub(2),
            hh.saturating_sub(2),
        ),
        C_BG2,
    );
    // 侧栏分组卡片与右侧内容卡片同色（C_CARD），统一为同一层中性表面。
    let layer = C_CARD;
    let group_cards = [
        (wr.origin.y.0 + 38, 190u16),
        (wr.origin.y.0 + 263, 85u16),
        (wr.origin.y.0 + 383, 50u16),
    ];
    for (cy, ch) in group_cards {
        let cr = rect(wr.origin.x.0 + 12, cy, FILES_SIDEBAR_W - 24, ch);
        fill_round(t, cr, 6, layer);
    }
    draw_text_semi(t, wr.origin.x.0 + 18, wr.origin.y.0 + 236, "设备", C_TX3, 1);
    draw_text_semi(t, wr.origin.x.0 + 18, wr.origin.y.0 + 356, "网络", C_TX3, 1);

    let labels = [
        "桌面",
        "文档",
        "下载",
        "图片",
        "音乐",
        "系统盘 /",
        "数据盘 /w",
        "网络",
    ];
    let icons = [
        Icon::Desktop,
        Icon::Folder,
        Icon::Download,
        Icon::Image,
        Icon::Music,
        Icon::Drive,
        Icon::Usb,
        Icon::Network,
    ];
    let mut i = 0usize;
    while i < 8 {
        let rr = d.files_sidebar_rect(i);
        let selected = d.files_sidebar_selected(i);
        let hovered = d.hover_is(rr);
        // 高亮块上下各缩 3px：高度 28px，与设置侧栏选项一致；左侧 3px 强调竖条保留。
        let hl = rect(
            rr.origin.x.0,
            rr.origin.y.0 + 3,
            rr.w.0,
            rr.h.0.saturating_sub(6),
        );
        if selected {
            blend_round(t, hl, 5, C_FLUENT_HOVER);
            fill_round(
                t,
                rect(rr.origin.x.0 + 4, rr.origin.y.0 + 8, 3, 18),
                1,
                accent_rgba(d.accent),
            );
        } else if hovered {
            blend_round(t, hl, 5, C_FLUENT_HOVER);
        }
        let fg = C_TX;
        let ic = if selected {
            accent_rgb(d.accent)
        } else {
            C_TX2
        };
        draw_icon(
            t,
            centered_icon_rect(hl, rr.origin.x.0 + 15, 18, icons[i]),
            icons[i],
            ic,
            false,
        );
        let ty = text_vcenter_y(hl.origin.y.0, hl.h.0, labels[i]);
        draw_text(t, rr.origin.x.0 + 43, ty, labels[i], fg, 1);
        if i != 4 && i != 6 && i != 7 {
            let line_y = rr.origin.y.0 + rr.h.0;
            blend_rect(
                t,
                rect(rr.origin.x.0 + 42, line_y, rr.w.0.saturating_sub(48), 1),
                C_DIVIDER,
            );
        }
        if i == 0 || i >= 5 {
            draw_icon(
                t,
                rect(rr.origin.x.0 + rr.w.0 - 20, rr.origin.y.0 + 11, 12, 12),
                Icon::ChevronRight,
                if selected { fg } else { C_TX3 },
                false,
            );
        }
        i += 1;
    }

    // 底部状态卡片：项目数 + 当前目录大小 + 缩放滑块；三者在卡片中线垂直居中。
    let sb = rect(
        wr.origin.x.0 + 12,
        wr.origin.y.0 + hh.saturating_sub(62),
        FILES_SIDEBAR_W - 24,
        50,
    );
    fill_round(t, sb, 8, layer);
    let row_cy = sb.origin.y.0 + sb.h.0 / 2;
    let sbx = sb.origin.x.0 + 10;
    draw_icon(
        t,
        centered_icon_rect(sb, sbx, 16, Icon::Folder),
        Icon::Folder,
        accent_rgb(d.accent),
        false,
    );
    let mut nb = [0u8; 48];
    let mut nl = 0usize;
    let mut ntmp = [0u8; 12];
    let mut stmp = [0u8; 24];
    push_bytes(
        &mut nb,
        &mut nl,
        fmt_u32(d.files.visible_len() as u32, &mut ntmp),
    );
    push_bytes(&mut nb, &mut nl, " 项 · ");
    push_bytes(
        &mut nb,
        &mut nl,
        fmt_size_bytes(d.files.visible_bytes(), &mut stmp),
    );
    let status = buf_as_str(&nb, nl);
    draw_text(t, sbx + 24, text_vcenter_y(sb.origin.y.0, sb.h.0, status), status, C_TX2, 1);
    let zr = d.files_zoom_rect();
    let track_x = zr.origin.x.0 + 7;
    let track_y = row_cy.saturating_sub(2);
    let zoom = d.files.zoom as u32;
    blend_round(
        t,
        rect(track_x, track_y, 76, 4),
        2,
        argb(0x40, T_BTN & 0xFFFFFF),
    );
    fill_round(
        t,
        rect(track_x, track_y, ((76 * zoom) / 100).max(4) as u16, 4),
        2,
        accent_rgba(d.accent),
    );
    let knob_x = track_x + (76 * zoom / 100) as u16;
    fill_circle(t, knob_x, row_cy, 7, C_WHITE);
    fill_circle(t, knob_x, row_cy, 4, accent_rgb(d.accent));

    // 右侧顶部条：面包屑 + 搜索框。
    let top_x = wr.origin.x.0 + FILES_SIDEBAR_W;
    draw_icon(
        t,
        rect(top_x + 6, wr.origin.y.0 + 9, 20, 20),
        Icon::Folder,
        accent_rgb(d.accent),
        false,
    );
    let mut place_buf = [0u8; 48];
    let place_n = d.files.place_name(&mut place_buf);
    let place_s = core::str::from_utf8(&place_buf[..place_n]).unwrap_or("");
    let mut tb = [0u8; 96];
    let mut tn = 0usize;
    push_bytes(&mut tb, &mut tn, "文件  /  ");
    push_bytes(&mut tb, &mut tn, place_s);
    draw_text_semi(
        t,
        top_x + 36,
        wr.origin.y.0 + 11,
        buf_as_str(&tb, tn),
        C_TX,
        1,
    );

    let sr = d.files_search_rect();
    let s_hover = d.hover_is(sr);
    let s_focus = d.files.search_focus;
    fill_round(t, sr, 4, C_BTN);
    stroke_round(
        t,
        sr,
        4,
        1,
        if s_focus {
            C_LINE_FOCUS
        } else if s_hover {
            argb(0x55, 0xFFFFFF)
        } else {
            C_LINE
        },
        false,
    );
    draw_icon(
        t,
        centered_icon_rect(sr, sr.origin.x.0 + 10, 14, Icon::Search),
        Icon::Search,
        if s_focus { accent_rgb(d.accent) } else { C_TX3 },
        false,
    );
    let query = d.files.search_str();
    if query.is_empty() {
        draw_text(
            t,
            sr.origin.x.0 + 32,
            text_vcenter_y(sr.origin.y.0, sr.h.0, "搜索文件…"),
            "搜索文件…",
            C_TX3,
            1,
        );
    } else {
        draw_text_clipped(
            t,
            sr.origin.x.0 + 32,
            sr.origin.y.0 + 5,
            query,
            C_TX,
            1,
            Some(sr.origin.x.0 + sr.w.0.saturating_sub(24)),
        );
    }
    if s_focus {
        let cx = (sr.origin.x.0 + 32 + text_w(query, 1) + 1)
            .min(sr.origin.x.0 + sr.w.0.saturating_sub(24));
        blend_rect(t, rect(cx, sr.origin.y.0 + 6, 2, 14), accent_rgba(d.accent));
    }
    if d.files.search_len > 0 {
        let cr = d.files_search_clear_rect();
        if d.hover_is(cr) {
            fill_round(t, cr, 4, C_BTN_HOVER);
        }
        draw_icon(
            t,
            rect(cr.origin.x.0 + 4, cr.origin.y.0 + 5, 10, 10),
            Icon::CloseGlyph,
            C_TX2,
            false,
        );
    }

    // 内容卡片：Win11 分层中性表面，6px 圆角。
    let card = d.files_card_rect();
    fill_round(t, card, 6, C_CARD);

    if d.files.renaming {
        let rb = d.files_rename_bar_rect();
        fill_round(t, rb, 4, C_BG2);
        stroke_round(t, rb, 4, 1, C_LINE_FOCUS, false);
        let ty = text_vcenter_y(rb.origin.y.0, rb.h.0, "重命名");
        draw_text(t, rb.origin.x.0 + 12, ty, "重命名", C_TX3, 1);
        let tx = rb.origin.x.0 + 64;
        let cr = d.files_rename_confirm_rect();
        let xr = d.files_rename_cancel_rect();
        let rs = d.files.rename_str();
        draw_text_clipped(
            t,
            tx,
            rb.origin.y.0 + 9,
            rs,
            C_TX,
            1,
            Some(cr.origin.x.0.saturating_sub(6)),
        );
        let cx = (tx + text_w(rs, 1) + 1).min(cr.origin.x.0.saturating_sub(4));
        blend_rect(t, rect(cx, rb.origin.y.0 + 8, 2, 16), accent_rgba(d.accent));
        let ch = d.hover_is(cr);
        fill_round(t, cr, 4, if ch { accent_rgba(d.accent) } else { C_BTN });
        draw_icon(
            t,
            rect(cr.origin.x.0 + 6, cr.origin.y.0 + 3, 14, 14),
            Icon::Check,
            if ch {
                on_accent(d.accent)
            } else {
                accent_rgb(d.accent)
            },
            false,
        );
        let xh = d.hover_is(xr);
        fill_round(t, xr, 4, if xh { C_BTN_HOVER } else { C_BTN });
        draw_icon(
            t,
            rect(xr.origin.x.0 + 7, xr.origin.y.0 + 4, 12, 12),
            Icon::CloseGlyph,
            C_TX2,
            false,
        );
    }

    // 工具栏 56：导航 + 操作 + 路径。
    let mut ti = 0usize;
    let tool_icons = [Icon::Back, Icon::Forward, Icon::Up];
    while ti < 3 {
        let tr = d.files_tool_rect(ti);
        let hov = d.hover_is(tr);
        let enabled = match ti {
            0 => d.files.can_back(),
            1 => d.files.can_forward(),
            _ => d.files.can_up(),
        };
        // Win11 命令栏：静止透明，悬停白 7%，4px 圆角（去掉旧版气泡按钮）。
        if enabled && hov {
            blend_round(t, tr, 4, C_FLUENT_HOVER);
        }
        draw_icon(
            t,
            centered_icon_rect(tr, tr.origin.x.0 + 10, 16, tool_icons[ti]),
            tool_icons[ti],
            if !enabled {
                argb(0x55, C_TX3)
            } else if hov {
                C_TX
            } else {
                C_TX2
            },
            false,
        );
        ti += 1;
    }
    let ts = d.files_tool_rect(2);
    blend_rect(
        t,
        rect(ts.origin.x.0 + ts.w.0 + 4, card.origin.y.0 + 16, 1, 24),
        C_DIVIDER,
    );
    let trash = d.files.is_trash();
    let actions: [(&str, Icon); 3] = if trash {
        [
            ("还原", Icon::Undo),
            ("清空", Icon::Trash),
            ("更多", Icon::More),
        ]
    } else {
        [
            ("新建", Icon::Folder),
            ("删除", Icon::Trash),
            ("更多", Icon::More),
        ]
    };
    let mut ai = 0usize;
    while ai < 3 {
        let ar = d.files_action_rect(ai);
        let hov = d.hover_is(ar);
        let active = ai == 2 && (d.files.more_open || d.files.menu_open);
        if active {
            blend_round(t, ar, 4, C_FLUENT_HOVER2);
        } else if hov {
            blend_round(t, ar, 4, C_FLUENT_HOVER);
        }
        draw_icon(
            t,
            centered_icon_rect(ar, ar.origin.x.0 + 10, 16, actions[ai].1),
            actions[ai].1,
            accent_rgb(d.accent),
            false,
        );
        draw_text(
            t,
            ar.origin.x.0 + 32,
            text_vcenter_y(ar.origin.y.0, ar.h.0, actions[ai].0),
            actions[ai].0,
            C_TX,
            1,
        );
        ai += 1;
    }
    let pr = d.files_path_rect();
    let p_hover = d.hover_is(pr);
    let p_active = d.files.path_edit;
    fill_round(t, pr, 4, C_BTN);
    stroke_round(
        t,
        pr,
        4,
        1,
        if d.files.path_error {
            C_RED_LINE
        } else if p_active {
            C_LINE_FOCUS
        } else if p_hover {
            argb(0x55, 0xFFFFFF)
        } else {
            C_LINE
        },
        false,
    );
    draw_icon(
        t,
        centered_icon_rect(pr, pr.origin.x.0 + 14, 16, Icon::Folder),
        Icon::Folder,
        if p_active {
            accent_rgb(d.accent)
        } else {
            C_TX2
        },
        false,
    );
    if p_active {
        let ps = d.files.path_edit_str();
        draw_text_clipped(
            t,
            pr.origin.x.0 + 38,
            pr.origin.y.0 + 9,
            ps,
            C_TX,
            1,
            Some(pr.origin.x.0 + pr.w.0.saturating_sub(10)),
        );
        let cx =
            (pr.origin.x.0 + 38 + text_w(ps, 1) + 1).min(pr.origin.x.0 + pr.w.0.saturating_sub(10));
        blend_rect(t, rect(cx, pr.origin.y.0 + 8, 2, 16), accent_rgba(d.accent));
    } else {
        let mut pb = [0u8; PATH_CAP];
        let pn = d.files.current_path(&mut pb);
        let ps = core::str::from_utf8(&pb[..pn]).unwrap_or("/");
        draw_text_clipped(
            t,
            pr.origin.x.0 + 38,
            text_vcenter_y(pr.origin.y.0, pr.h.0, ps),
            ps,
            C_TX2,
            1,
            Some(pr.origin.x.0 + pr.w.0.saturating_sub(10)),
        );
    }

    // 列表表头：4px 圆角、细内分隔。
    let hdr = d.files_colhdr_rect();
    fill_round(t, hdr, 4, C_BG2);
    let visible = d.files.visible_len();
    let sel_count = d.files.selected_count() as usize;
    if d.files.show_checkboxes {
        let cb = rect(hdr.origin.x.0 + 14, hdr.origin.y.0 + 11, 18, 18);
        if visible > 0 && sel_count == visible {
            fill_round(t, cb, 3, accent_rgba(d.accent));
            draw_icon(
                t,
                rect(cb.origin.x.0 + 2, cb.origin.y.0 + 2, 14, 14),
                Icon::Check,
                on_accent(d.accent),
                false,
            );
        } else {
            stroke_round(t, cb, 3, 1, C_TX2, false);
        }
    }
    let pc = d.files_col_header_rect(1);
    let sc = d.files_col_header_rect(2);
    let dc = d.files_col_header_rect(3);
    let name_hx = hdr.origin.x.0 + if d.files.show_checkboxes { 44 } else { 14 } + 28 + 10 - 2;
    let hcols: [(&str, u16); 4] = [
        ("名称", name_hx),
        ("权限", pc.origin.x.0),
        ("大小", sc.origin.x.0),
        ("修改时间", dc.origin.x.0),
    ];
    let mut ci = 0usize;
    while ci < 4 {
        let ty = text_vcenter_y(hdr.origin.y.0, hdr.h.0, hcols[ci].0);
        draw_text(t, hcols[ci].1, ty, hcols[ci].0, C_TX2, 1);
        let active = (ci == 0 && d.files.sort_key == FS_SORT_NAME)
            || (ci == 2 && d.files.sort_key == FS_SORT_SIZE)
            || (ci == 3 && d.files.sort_key == FS_SORT_DATE);
        if active {
            let arrow = if d.files.sort_asc {
                Icon::ChevronUp
            } else {
                Icon::ChevronDown
            };
            draw_icon(
                t,
                rect(
                    hcols[ci].1 + text_w(hcols[ci].0, 1) + 4,
                    hdr.origin.y.0 + 16,
                    10,
                    10,
                ),
                arrow,
                accent_rgb(d.accent),
                false,
            );
        }
        ci += 1;
    }

    // 行。
    let max_rows = d.files_max_rows();
    let scroll = d.files.scroll as usize;
    let icon_sz = d.files.icon_px();
    let check_w = if d.files.show_checkboxes { 34u16 } else { 0u16 };
    let row_h = d.files_row_height();
    let rail = d.files_scroll_rail();
    let list_top = rail.origin.y.0;
    let mut shown = 0usize;
    while shown < max_rows && scroll + shown < visible {
        let row = scroll + shown;
        let Some(e) = d.files.row_entry(row) else {
            break;
        };
        let rr = d.files_row_rect(shown);
        let selected = d.files.row_is_selected(row);
        let cut = d.files.row_is_cut(row);
        let hov = d.hover_is(rr);
        let hl = rect(
            rr.origin.x.0,
            rr.origin.y.0 + 3,
            rr.w.0,
            row_h.saturating_sub(6),
        );
        if selected {
            blend_round(t, hl, 4, argb(0x22, accent_rgb(d.accent)));
            stroke_round(t, hl, 4, 1, argb(0x33, accent_rgb(d.accent)), true);
        } else if hov {
            blend_round(t, hl, 4, C_FLUENT_HOVER);
        }
        if d.files.show_checkboxes {
            let cb = rect(
                rr.origin.x.0 + 14,
                rr.origin.y.0 + row_h.saturating_sub(18) / 2,
                18,
                18,
            );
            if selected {
                fill_round(t, cb, 3, accent_rgba(d.accent));
                draw_icon(
                    t,
                    rect(cb.origin.x.0 + 2, cb.origin.y.0 + 2, 14, 14),
                    Icon::Check,
                    on_accent(d.accent),
                    false,
                );
            } else {
                stroke_round(t, cb, 3, 1, C_TX2, false);
            }
        }
        let (icon, ic_col) = file_kind_visual(e.kind(), d.accent);
        let ix = rr.origin.x.0 + check_w + 10;
        draw_icon(t, centered_icon_rect(hl, ix, icon_sz, icon), icon, ic_col, false);
        let name_x = ix + icon_sz + 10;
        let name = if d.files.show_extensions {
            e.name()
        } else {
            e.name_without_ext()
        };
        let ty = |s| text_vcenter_y(hl.origin.y.0, hl.h.0, s);
        draw_text_clipped(
            t,
            name_x,
            ty(name),
            name,
            if cut { C_TX3 } else { C_TX },
            1,
            Some(pc.origin.x.0.saturating_sub(6)),
        );
        let perm = if e.is_dir() { "rwxr-xr-x" } else { "rw-r--r--" };
        draw_text_clipped(
            t,
            pc.origin.x.0,
            ty(perm),
            perm,
            C_TX3,
            1,
            Some(sc.origin.x.0.saturating_sub(4)),
        );
        let mut szb = [0u8; 24];
        let sz_s = if e.is_dir() {
            "—"
        } else {
            fmt_size_bytes(e.size_bytes(), &mut szb)
        };
        draw_text_clipped(
            t,
            sc.origin.x.0,
            ty(sz_s),
            sz_s,
            C_TX3,
            1,
            Some(dc.origin.x.0.saturating_sub(4)),
        );
        draw_text_clipped(
            t,
            dc.origin.x.0,
            ty(e.date_label()),
            e.date_label(),
            C_TX3,
            1,
            Some(hdr.origin.x.0 + hdr.w.0.saturating_sub(8)),
        );
        if d.files.show_borders && row + 1 < visible {
            blend_rect(
                t,
                rect(
                    rr.origin.x.0 + 6,
                    rr.origin.y.0 + row_h.saturating_sub(1),
                    rr.w.0.saturating_sub(12),
                    1,
                ),
                C_DIVIDER,
            );
        }
        shown += 1;
    }
    if visible == 0 {
        let msg = if d.files.is_trash() {
            "回收站为空"
        } else if d.files.search_len > 0 {
            "没有匹配的文件"
        } else {
            "这个文件夹是空的"
        };
        draw_text_center(
            t,
            card.origin.x.0 + card.w.0 / 2,
            list_top + 36,
            msg,
            C_TX3,
            1,
        );
    }
    // 文件列表溢出时保留 2px 指示条。只在悬停中恢复原宽，不随滚轮计时器闪烁。
    if visible > max_rows && max_rows > 0 {
        let track_h = rail.h.0;
        let thumb_h = ((track_h as u32 * max_rows as u32) / visible as u32).max(18) as u16;
        let max_scroll = visible - max_rows;
        let thumb_y = list_top
            + ((track_h - thumb_h) as usize * scroll.min(max_scroll) / max_scroll) as u16;
        let classic = d.settings_ui.display.scrollbar_style.min(1) == 1;
        let hot = d.hover_is(rail);
        let cx = rail.origin.x.0 + if classic { 5 } else { 7 };
        if classic {
            let r = if hot { 4 } else { 1 };
            fill_round(t, rect(cx - r, list_top, 2 * r, track_h), r, C_BTN);
        }
        let r = if hot { 2 } else { 1 };
        fill_round(t, rect(cx - r, thumb_y, 2 * r, thumb_h), r, accent_rgba(d.accent));
    }

    // 底部状态栏：选择/项目摘要 + 通知 + 剪贴板。
    let fr = d.files_footer_rect();
    let clip_label = if d.files.can_paste() {
        let mut cb = [0u8; 48];
        let mut cl = 0usize;
        push_bytes(&mut cb, &mut cl, "剪贴板：");
        push_bytes(&mut cb, &mut cl, d.files.clipboard_label());
        push_bytes(&mut cb, &mut cl, " ");
        let mut ctmp = [0u8; 12];
        push_bytes(
            &mut cb,
            &mut cl,
            fmt_u32(d.files.clipboard_count() as u32, &mut ctmp),
        );
        push_bytes(&mut cb, &mut cl, " 项");
        Some((cb, cl))
    } else {
        None
    };
    let clip_w = match &clip_label {
        Some((cb, cl)) => text_w(buf_as_str(cb, *cl), 1),
        None => 0,
    };
    let footer_right = fr.origin.x.0 + fr.w.0;
    if let Some((cb, cl)) = &clip_label {
        draw_text_right(
            t,
            footer_right,
            fr.origin.y.0 + 3,
            buf_as_str(cb, *cl),
            C_TX3,
            1,
        );
    }
    let text_max = footer_right.saturating_sub(if clip_w > 0 { clip_w + 12 } else { 0 });
    if d.files.notice_len > 0 {
        draw_text_clipped(
            t,
            fr.origin.x.0 + 6,
            fr.origin.y.0 + 3,
            d.files.notice_str(),
            if d.files.path_error {
                C_WARN
            } else {
                accent_ink(d.accent)
            },
            1,
            Some(text_max),
        );
    }

    // 弹层：更多选项 / 右键菜单（最后绘制，覆盖在列表之上）。
    paint_files_overlays(d, t);
}

fn paint_files_overlays<T: PixelTarget>(d: &Desktop, t: &mut T) {
    if d.files.more_open {
        let m = d.files_more_rect();
        soft_shadow(
            t,
            m,
            10,
            MENU_SHADOW_SPREAD,
            MENU_SHADOW_OFFSET_Y,
            MENU_SHADOW_ALPHA,
        );
        fill_round(t, m, 8, C_BG3);
        stroke_round(t, m, 8, 1, C_FLUENT_STROKE, true);
        let states = [
            d.files.show_checkboxes,
            d.files.show_extensions,
            d.files.show_hidden,
            d.files.show_borders,
        ];
        let mut i = 0usize;
        while i < 4 {
            let r = d.files_more_item_rect(i);
            let hov = d.hover_is(r);
            if hov {
                blend_round(t, r, 4, C_FLUENT_HOVER);
            }
            draw_text(
                t,
                r.origin.x.0 + 10,
                text_vcenter_y(r.origin.y.0, r.h.0, FS_MORE_LABELS[i]),
                FS_MORE_LABELS[i],
                C_TX,
                1,
            );
            let cb = rect(
                r.origin.x.0 + r.w.0.saturating_sub(26),
                r.origin.y.0 + 8,
                16,
                16,
            );
            if states[i] {
                fill_round(t, cb, 3, accent_rgba(d.accent));
                draw_icon(
                    t,
                    rect(cb.origin.x.0 + 2, cb.origin.y.0 + 2, 12, 12),
                    Icon::Check,
                    on_accent(d.accent),
                    false,
                );
            } else {
                stroke_round(t, cb, 3, 1, C_TX2, false);
            }
            i += 1;
        }
    }
    if d.files.menu_open {
        let m = d.files_menu_rect();
        soft_shadow(
            t,
            m,
            10,
            MENU_SHADOW_SPREAD,
            MENU_SHADOW_OFFSET_Y,
            MENU_SHADOW_ALPHA,
        );
        fill_round(t, m, 8, C_BG3);
        stroke_round(t, m, 8, 1, C_FLUENT_STROKE, true);
        let trash = d.files.is_trash();
        let labels: &[&str] = if trash {
            &FS_MENU_TRASH_LABELS
        } else {
            &FS_MENU_NORMAL_LABELS
        };
        let n = d.files_menu_item_count();
        let sel_n = d.files.selected_count();
        let mut i = 0usize;
        while i < n {
            let r = d.files_menu_item_rect(i);
            let hov = d.hover_is(r);
            let enabled = if trash {
                match i {
                    1 | 2 => sel_n > 0,
                    3 => d.files.trash_len > 0,
                    _ => true,
                }
            } else {
                match i {
                    1 | 2 | 5 | 6 | 7 | 9 => sel_n > 0,
                    8 => d.files.can_paste(),
                    _ => true,
                }
            };
            if hov && enabled {
                blend_round(t, r, 4, C_FLUENT_HOVER);
            }
            let label = labels.get(i).copied().unwrap_or("");
            draw_text(
                t,
                r.origin.x.0 + 12,
                text_vcenter_y(r.origin.y.0, r.h.0, label),
                label,
                if enabled { C_TX } else { C_TX3 },
                1,
            );
            i += 1;
        }
        // 分组分隔线（与 files_menu_item_rect 的偏移表一致）。
        if trash {
            let r1 = d.files_menu_item_rect(1);
            blend_rect(
                t,
                rect(
                    m.origin.x.0 + 10,
                    r1.origin.y.0 + 32,
                    m.w.0.saturating_sub(20),
                    1,
                ),
                C_DIVIDER,
            );
        } else {
            for &idx in &[2usize, 4, 8] {
                let r = d.files_menu_item_rect(idx);
                let sep_y = r.origin.y.0 + 32;
                if sep_y + 1 < m.origin.y.0 + m.h.0 {
                    blend_rect(
                        t,
                        rect(m.origin.x.0 + 10, sep_y, m.w.0.saturating_sub(20), 1),
                        C_DIVIDER,
                    );
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 终端
// ---------------------------------------------------------------------------

/// 8×16 等宽控制台字形（无 UI CLI 的终端外观）：窄字 8px、宽字 16px，
/// 4 位 alpha 走和 `draw_text` 同一条 `blend_span` 路径。返回推进的像素数。
fn draw_mono<T: PixelTarget>(t: &mut T, x: u16, y: u16, ch: char, color: u32, max_x: u16) -> u16 {
    let rows = aui_text::glyph_rows(ch).or_else(|| aui_text::glyph_rows('?'));
    let Some(rows) = rows else {
        return 8;
    };
    let rgb_c = color & 0x00FF_FFFF;
    let gw = rows.width() as i32;
    let adv = rows.advance() as u32;
    let limit = max_x as i32;
    let mut row = 0u16;
    while row < 16 {
        let py = ((y as u32) + row as u32).min(u16::MAX as u32) as u16;
        let mut col = 0i32;
        while col < gw {
            let a4 = rows.alpha(row as usize, col as u8);
            let mut col2 = col + 1;
            while col2 < gw && rows.alpha(row as usize, col2 as u8) == a4 {
                col2 += 1;
            }
            if a4 > 0 {
                let gx0 = x as i32 + col;
                let gx1 = (x as i32 + col2).min(limit);
                if gx0 < gx1 {
                    let a = (a4 as u32 * 17 + 8).min(255);
                    t.blend_span(py, gx0 as u16, gx1 as u16, (a << 24) | rgb_c);
                }
            }
            col = col2;
        }
        row += 1;
    }
    adv as u16
}

/// 等宽控制台格数（ASCII 1 格、非 ASCII 宽字 2 格）。
fn mono_cells(s: &str) -> usize {
    let mut n = 0usize;
    for c in s.chars() {
        n += if c.is_ascii() { 1 } else { 2 };
    }
    n
}

/// 终端 tab 栏（Windows Terminal 风格，ADR-821）：深色条上每个 tab 带终端图标 +
/// `aurora@os` 标题 + 关闭 `×`；活动 tab 用正文底色（与下方控制台连成一体），
/// 右侧 `+` 新建 tab（满 `TERM_TABS` 个后灰显）。
/// 活动 tab 底部「外突圆角」（Windows Terminal / Chrome 式）：在以 `(cx, cy)` 为圆心、
/// `rad` 为半径的圆外、`rad×rad` 外接方块内铺 `color`，圆弧边界用 1/8 像素覆盖率抗锯齿。
/// `left=true` 画左下角（方块在 `x_edge` 左侧），否则画右下角（方块在 `x_edge` 右侧）；
/// `y_edge` 是 tab 底边（也就是正文顶边）。
#[inline(never)]
fn fill_flare_corner<T: PixelTarget>(
    t: &mut T,
    x_edge: u16,
    y_edge: u16,
    rad: u16,
    left: bool,
    color: u32,
) {
    if rad == 0 || y_edge < rad {
        return;
    }
    let (sw, sh) = t.size();
    let (x0, x1) = if left {
        (x_edge.saturating_sub(rad), x_edge)
    } else {
        (x_edge, x_edge.saturating_add(rad))
    };
    let y0 = y_edge - rad;
    let y1 = y_edge.min(sh.0);
    let x1 = x1.min(sw.0);
    if x1 <= x0 || y1 <= y0 || y0 >= sh.0 {
        return;
    }
    // 圆心在方块靠 tab 的上角：左下角→(x0, y0)，右下角→(x_edge + rad, y0)。坐标用 1/16 像素。
    let cx16 = if left {
        16 * x0 as i32
    } else {
        16 * x_edge.saturating_add(rad) as i32
    };
    let cy16 = 16 * y0 as i32;
    let r16 = 16 * rad as i32;
    let r2 = r16 * r16;
    let mut y = y0;
    while y < y1 {
        let py16 = 16 * y as i32 + 8;
        let dy = py16 - cy16;
        let mut x = x0;
        while x < x1 {
            let px16 = 16 * x as i32 + 8;
            let dx = px16 - cx16;
            let sd16 = isqrt((dx * dx + dy * dy) as u32) as i32 - r16;
            // 像素中心快速判定：整格在圆内（不铺）或整格在圆外（满铺），
            // 跨圆弧的边界像素用 8×8 子采样积分覆盖率，圆角/外突弧过渡更平滑。
            let cov = if sd16 <= -12 {
                0
            } else if sd16 >= 12 {
                255
            } else {
                let mut out = 0u32;
                let mut sy = 0i32;
                while sy < 8 {
                    let sy16 = 16 * y as i32 + 2 * sy + 1 - cy16;
                    let mut sx = 0i32;
                    while sx < 8 {
                        let sx16 = 16 * x as i32 + 2 * sx + 1 - cx16;
                        if sx16 * sx16 + sy16 * sy16 > r2 {
                            out += 1;
                        }
                        sx += 1;
                    }
                    sy += 1;
                }
                ((out * 255 + 32) / 64) as u8
            };
            if cov > 0 {
                paint_cov_px(t, x, y, cov, color, false);
            }
            x += 1;
        }
        y += 1;
    }
}

fn paint_term_tabs<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let pal = termpal(d);
    let strip = d.term_tab_strip_rect();
    fill_rect(t, strip, pal.tabbar);
    let n = d.term.tab_count();
    let active = d.term.active_tab();
    // tab 栏与正文之间不画分隔边框，栏底直接由栏底色过渡到正文底色（ADR-834）。
    // 非活动 tab 只画悬停底；活动 tab 留到最后画，底部外突圆角才能自然压过相邻 tab 的下角。
    let mut i = 0usize;
    while i < n {
        if i != active {
            let r = d.term_tab_rect(i);
            if d.hover_is(r) {
                fill_round(t, r, 8, pal.tab_hover);
            }
        }
        i += 1;
    }
    let ar = d.term_tab_rect(active);
    if n > 0 {
        fill_round(t, ar, 8, pal.bg);
        // 抹平底部圆角（整宽覆盖到底，含两侧列），让活动 tab 和正文连成一块。
        let cut = (ar.h.0 / 2).min(10);
        fill_rect(
            t,
            rect(
                ar.origin.x.0,
                ar.origin.y.0 + ar.h.0.saturating_sub(cut),
                ar.w.0,
                cut,
            ),
            pal.bg,
        );
        // 底边两端的外突圆角：以底边为切线向外鼓出 8px 圆弧，和正文同色连成一片。
        let bottom = ar.origin.y.0.saturating_add(ar.h.0);
        fill_flare_corner(t, ar.origin.x.0, bottom, 8, true, pal.bg);
        fill_flare_corner(t, ar.origin.x.0 + ar.w.0, bottom, 8, false, pal.bg);
    }
    let mut i = 0usize;
    while i < n {
        let r = d.term_tab_rect(i);
        let is_active = i == active;
        let ink = if is_active { pal.tab_tx } else { pal.tab_tx2 };
        let ic = d.term_tab_icon_rect(i);
        draw_icon(t, ic, Icon::Terminal, ink, false);
        let cr = d.term_tab_close_rect(i);
        let close_hover = d.hover_is(cr);
        let tx = d.term_tab_title_x(i);
        // 左图标/标题按统一内边距排版；标题与关闭按钮之间留安全间隙，窄 tab 用省略号收尾，X 始终完整。
        let max_x = cr.origin.x.0.saturating_sub(crate::TERM_TAB_TITLE_CLOSE_GAP);
        if tx < max_x {
            draw_text_ellipsis(
                t,
                tx,
                r.origin.y.0 + r.h.0.saturating_sub(16) / 2,
                "aurora@os",
                ink,
                1,
                max_x,
            );
        }
        if close_hover {
            let rad = crate::TERM_TAB_CLOSE_RADIUS.min(cr.w.0 / 2);
            fill_round(t, cr, rad, pal.close_hover);
        }
        let xink = if close_hover { pal.tab_tx } else { ink };
        let g = rect(
            cr.origin.x.0 + cr.w.0.saturating_sub(9) / 2,
            cr.origin.y.0 + cr.h.0.saturating_sub(9) / 2,
            9,
            9,
        );
        draw_icon(t, g, Icon::CloseGlyph, xink, false);
        i += 1;
    }
    // 右侧 `+` 新建按钮。
    let pr = d.term_new_tab_rect();
    let full = n >= crate::TERM_TABS;
    let plus_hover = !full && d.hover_is(pr);
    if plus_hover {
        fill_round(t, pr, 6, pal.tab_hover);
    }
    let pink = if full {
        pal.plus_disabled
    } else if plus_hover {
        pal.tab_tx
    } else {
        pal.tab_tx2
    };
    let cx = pr.origin.x.0 + pr.w.0 / 2;
    let cy = pr.origin.y.0 + pr.h.0 / 2;
    fill_rect(t, rect(cx.saturating_sub(5), cy, 11, 1), pink);
    fill_rect(t, rect(cx, cy.saturating_sub(5), 1, 11), pink);
}

/// 终端（tab 栏 + 输入行跟随内容，ADR-821）：浅色白底默认或 VS Code 近黑底，
/// 8×16 等宽字逐视觉行自动折行；提示符和输入行紧跟在最后一行输出下方
/// （内容不足一屏时从顶部起排），内容满屏后才贴到最后一行；
/// 聚焦且贴底时画下划线光标。设置弹窗打开时盖在正文之上（内容区模态）。
fn paint_terminal<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let pal = termpal(d);
    paint_terminal_body(d, t, pal);
    if d.term_settings_open {
        paint_term_settings(d, t, pal);
    }
}

fn paint_terminal_body<T: PixelTarget>(d: &Desktop, t: &mut T, pal: TermPalette) {
    let c = d.content_rect(App::Terminal);
    fill_rect(t, c, pal.bg);
    paint_term_tabs(d, t);
    let area = d.term_lines_area();
    let cols = d.term_cols();
    let rows = (area.h.0 / 16).max(1) as usize;
    // 与 `TermTabs::view_layout` 同一套排版（选区命中换算也用这一份）：贴底时把输入行
    // 也算进排版——内容少时从顶部起排、提示符紧跟最后一行；内容满屏时输入行落在
    // 最后一行，回滚区跟着滚动；回看时只显示回滚区、不画输入行（prompt_row = MAX）。
    let (start_v, end_v, prompt_row) = d.term.view_layout(cols, rows);
    let max_x = (area.origin.x.0 as u32 + (cols as u32) * 8)
        .min(area.origin.x.0 as u32 + area.w.0 as u32)
        .min(u16::MAX as u32) as u16;
    // 逐个逻辑行按 cols 折成视觉行，只画落在窗口里的那些。
    let mut v = 0usize;
    let count = d.term.count() as usize;
    for i in 0..count {
        if v >= end_v {
            break;
        }
        let line = d.term.line(i);
        let mut s = line;
        loop {
            if v >= end_v {
                break;
            }
            let draw = v >= start_v;
            let mut x = area.origin.x.0;
            let mut y = 0u16;
            if draw {
                y = area.origin.y.0 + ((v - start_v) as u16) * 16;
            }
            let mut used = 0usize;
            let mut rest = s;
            while let Some(ch) = rest.chars().next() {
                let w = if ch.is_ascii() { 1 } else { 2 };
                if used + w > cols {
                    break;
                }
                if draw {
                    let off = line.len() - rest.len();
                    let selected = d.term.byte_selected(
                        i as u16,
                        off as u16,
                        (off + ch.len_utf8()) as u16,
                    );
                    if selected {
                        let cw = ((w as u16) * 8).min(max_x.saturating_sub(x));
                        if cw > 0 {
                            fill_rect(t, rect(x, y, cw, 16), pal.sel_bg);
                        }
                    }
                    let ink = if selected { pal.sel_tx } else { pal.tx };
                    let adv = draw_mono(t, x, y, ch, ink, max_x);
                    x = x.saturating_add(adv);
                }
                used += w;
                rest = &rest[ch.len_utf8()..];
            }
            // 列宽极窄时宽字一格都放不下：跳过它，防死循环。
            if used == 0 && !rest.is_empty() {
                let ch = rest.chars().next().unwrap_or(' ');
                rest = &rest[ch.len_utf8()..];
            }
            v += 1;
            if rest.is_empty() {
                break;
            }
            s = rest;
        }
    }
    if prompt_row == usize::MAX {
        return;
    }
    // 输入行：提示符 + 输入；太长时左滑让光标始终可见。
    let iy = area.origin.y.0 + (prompt_row as u16) * 16;
    let mut pbuf = [0u8; crate::TERM_PROMPT_MAX];
    let prompt = d.term.prompt(&mut pbuf);
    let input = d.term.input_text();
    let pcells = mono_cells(prompt);
    let icells = mono_cells(input);
    let total_cells = pcells + icells;
    let off = if total_cells + 1 > cols {
        total_cells + 1 - cols
    } else {
        0
    };
    let mut cell = 0usize;
    for ch in prompt.chars().chain(input.chars()) {
        let w = if ch.is_ascii() { 1 } else { 2 };
        if cell >= off && cell - off + w <= cols {
            let px = area.origin.x.0 + ((cell - off) as u16) * 8;
            let _ = draw_mono(t, px, iy, ch, pal.tx, max_x);
        }
        cell += w;
    }
    if d.focus == App::Terminal.index() as i8 && prompt_row != usize::MAX {
        let cur = total_cells.saturating_sub(off);
        if cur < cols {
            let cx = area.origin.x.0 + (cur as u16) * 8;
            let w = (max_x.saturating_sub(cx)).min(8);
            if w > 0 {
                blend_rect(t, rect(cx, iy + 14, w, 2), pal.tx);
            }
        }
    }
}

/// 终端「设置」弹窗：盖在终端内容区的半透明遮罩上，标题 + 两张背景主题卡片
/// （浅色白色 / 深色 VS Code），点击卡片立即切换终端配色并保持弹窗打开。
fn paint_term_settings<T: PixelTarget>(d: &Desktop, t: &mut T, pal: TermPalette) {
    let c = d.content_rect(App::Terminal);
    blend_rect(t, c, argb(0x66, 0x00_00_00));
    let r = d.term_settings_rect();
    if r.w.0 < 80 || r.h.0 < 80 {
        return;
    }
    soft_shadow(t, r, 14, 22, 8, 0x55);
    fill_round(t, r, 14, pal.dialog_bg);
    stroke_round(t, r, 14, 1, pal.dialog_border, false);

    draw_text_weight(
        t,
        r.origin.x.0 + 20,
        r.origin.y.0 + 18,
        "终端设置",
        pal.dialog_fg,
        1,
        FontWeight::SemiBold,
    );
    let cr = d.term_settings_close_rect();
    let close_hov = cr.w.0 > 0 && d.hover_is(cr);
    if close_hov {
        fill_round(t, cr, 6, pal.close_hover_bg);
    }
    if cr.w.0 > 0 {
        draw_icon(
            t,
            rect(cr.origin.x.0 + 7, cr.origin.y.0 + 7, 12, 12),
            Icon::CloseGlyph,
            if close_hov { pal.dialog_fg } else { pal.dialog_muted },
            false,
        );
        d.note_window_clickable(App::Terminal, cr);
    }
    draw_text(
        t,
        r.origin.x.0 + 20,
        r.origin.y.0 + 58,
        "背景主题",
        pal.dialog_muted,
        1,
    );

    let mut i = 0usize;
    while i < TERM_THEME_LABELS.len() {
        let card = d.term_settings_opt_rect(i);
        if card.w.0 < 60 || card.h.0 < 60 {
            i += 1;
            continue;
        }
        let selected = d.term_theme as usize == i;
        let hov = d.hover_is(card);
        let fill = if selected {
            pal.card_sel_bg
        } else if hov {
            pal.card_hover
        } else {
            pal.card_bg
        };
        fill_round(t, card, 10, fill);
        if selected {
            stroke_round(t, card, 10, 2, pal.accent, false);
        } else {
            stroke_round(t, card, 10, 1, pal.card_border, false);
        }
        d.note_window_clickable(App::Terminal, card);

        // 迷你终端预览：tab 条 + 两行等宽示例文本，直观展示浅色白底 / VS Code 近黑底。
        let pv = rect(
            card.origin.x.0 + 12,
            card.origin.y.0 + 12,
            card.w.0.saturating_sub(24),
            54,
        );
        let (pbg, pstrip, pborder, ptx, pprompt) = if i == 0 {
            (
                rgb(0xFF_FF_FF),
                rgb(0xF2_F3_F5),
                rgb(0xD0_D7_DE),
                rgb(0x1F_23_28),
                rgb(0x0A_7F_3F),
            )
        } else {
            (
                rgb(0x1E_1E_1E),
                rgb(0x25_25_26),
                rgb(0x3C_3C_3C),
                rgb(0xCC_CC_CC),
                rgb(0x23_D1_8B),
            )
        };
        fill_round(t, pv, 6, pbg);
        let hdr = rect(pv.origin.x.0 + 1, pv.origin.y.0 + 1, pv.w.0.saturating_sub(2), 14);
        fill_round(t, hdr, 5, pstrip);
        fill_rect(
            t,
            rect(pv.origin.x.0 + 1, pv.origin.y.0 + 9, pv.w.0.saturating_sub(2), 6),
            pstrip,
        );
        fill_round(
            t,
            rect(pv.origin.x.0 + 6, pv.origin.y.0 + 4, 36, 8),
            3,
            pbg,
        );
        stroke_round(t, pv, 6, 1, pborder, false);
        let max_x = pv.origin.x.0 + pv.w.0.saturating_sub(8);
        let mut x = pv.origin.x.0 + 8;
        let ty = pv.origin.y.0 + 19;
        for ch in "aurora@os:~$".chars() {
            x = x.saturating_add(draw_mono(t, x, ty, ch, pprompt, max_x));
        }
        for ch in " ls".chars() {
            x = x.saturating_add(draw_mono(t, x, ty, ch, ptx, max_x));
        }
        let mut x2 = pv.origin.x.0 + 8;
        for ch in "README.md".chars() {
            x2 = x2.saturating_add(draw_mono(t, x2, ty + 16, ch, ptx, max_x));
        }

        draw_text_weight(
            t,
            card.origin.x.0 + 12,
            card.origin.y.0 + 72,
            TERM_THEME_LABELS[i],
            pal.dialog_fg,
            1,
            if selected {
                FontWeight::SemiBold
            } else {
                FontWeight::Regular
            },
        );
        draw_text(
            t,
            card.origin.x.0 + 12,
            card.origin.y.0 + 92,
            TERM_THEME_DESCS[i],
            pal.dialog_muted,
            1,
        );
        // 右侧单选圆点：选中为强调蓝环 + 实心圆点，未选中为细灰环。
        let rx = card.origin.x.0 + card.w.0.saturating_sub(19);
        let ry = card.origin.y.0 + 80;
        if selected {
            fill_circle(t, rx, ry, 8, pal.accent);
            fill_circle(t, rx, ry, 5, pal.card_sel_bg);
            fill_circle(t, rx, ry, 3, pal.accent);
        } else {
            fill_circle(t, rx, ry, 8, pal.card_border);
            fill_circle(t, rx, ry, 6, if hov { pal.card_hover } else { pal.card_bg });
        }
        i += 1;
    }
    draw_text(
        t,
        r.origin.x.0 + 20,
        r.origin.y.0 + 210,
        "选择后立即生效 · 默认使用浅色白色终端",
        pal.dialog_muted,
        1,
    );
}

// ---------------------------------------------------------------------------
// 设置
// ---------------------------------------------------------------------------

fn toggle_pill<T: PixelTarget>(t: &mut T, r: Rect, on: bool, accent: u32) {
    // 轨道/滑块颜色与滑块圆心位置改走 aui_widgets::toggle_pill_geom——和本文件原来的算术
    // 逐行对账过（见 aui-widgets 里 toggle_pill_geom_matches_aui_desktop_formula 那条测试），
    // 保证像素位置不变。圆角矩形/描边/圆形的实际绘制仍用本文件自己的渲染器：
    // DrawCmd 只有 FillRect/Blit，画不出胶囊形轨道和圆形滑块。
    let geom = aui_widgets::toggle_pill_geom(r, on, accent, rgb(0x3A_3A3A), C_WHITE, C_TX2, 3);
    if on {
        // 强调色可能是半透明 ARGB，用 round_rect(blend=false) 归一到不透明强调色。
        round_rect(t, r, r.h.0 / 2, geom.track_rgba, false);
    } else {
        fill_round(t, r, r.h.0 / 2, geom.track_rgba);
        stroke_round(t, r, r.h.0 / 2, 1, argb(0x33, 0xFFFFFF), true);
    }
    fill_circle(t, geom.knob_cx, geom.knob_cy, geom.knob_r, geom.knob_rgba);
}

fn slider_row<T: PixelTarget>(
    t: &mut T,
    x: u16,
    y: u16,
    w: u16,
    label: &str,
    pct: u8,
    accent: u32,
) {
    draw_text(t, x, y + 4, label, C_TX2, 1);
    let track_w = 120u16;
    let right = x + w;
    let tx = right.saturating_sub(34 + 8 + track_w);
    let ty = y + 11;
    fill_round(t, rect(tx, ty, track_w, 4), 2, rgb(0x40_4040));
    let fw = ((track_w as u32 * pct as u32) / 100).max(2) as u16;
    round_rect(t, rect(tx, ty, fw, 4), 2, accent, false);
    let knob_x = tx + ((track_w.saturating_sub(14)) * pct as u16 / 100);
    fill_circle(t, knob_x + 7, ty + 2, 6, accent);
    fill_circle(t, knob_x + 7, ty + 2, 4, C_WHITE);
    let mut b = [0u8; 12];
    let mut s = [0u8; 4];
    let ds = fmt_u32(pct as u32, &mut b);
    let mut n = 0usize;
    for &c in ds.as_bytes() {
        s[n] = c;
        n += 1;
    }
    s[n] = b'%';
    n += 1;
    let txt = core::str::from_utf8(&s[..n]).unwrap_or("");
    draw_text_right(t, right, y + 5, txt, C_TX2, 1);
}

// Win11 主题分段控件：4px 外框 + 选中项实心强调色（暗底用近黑文字）。
fn segmented<T: PixelTarget>(t: &mut T, r: Rect, labels: &[&str], selected: usize, accent: u8) {
    fill_round(t, r, 4, rgb(0x30_3030));
    stroke_round(t, r, 4, 1, C_FLUENT_STROKE, true);
    let n = labels.len().max(1) as u16;
    let sw = r.w.0 / n;
    let mut i = 0usize;
    while i < labels.len() {
        let sr = if i + 1 == labels.len() {
            rect(
                r.origin.x.0 + sw * i as u16,
                r.origin.y.0 + 3,
                r.w.0.saturating_sub(sw * i as u16 + 3),
                r.h.0.saturating_sub(6),
            )
        } else {
            rect(
                r.origin.x.0 + sw * i as u16 + if i == 0 { 3 } else { 0 },
                r.origin.y.0 + 3,
                sw.saturating_sub(if i == 0 { 3 } else { 0 }),
                r.h.0.saturating_sub(6),
            )
        };
        let sel = i == selected;
        if sel {
            round_rect(t, sr, 3, accent_rgba(accent), false);
        }
        let col = if sel { on_accent(accent) } else { C_TX2 };
        draw_text_center(
            t,
            sr.origin.x.0 + sr.w.0 / 2,
            text_vcenter_y(sr.origin.y.0, sr.h.0, labels[i]),
            labels[i],
            col,
            1,
        );
        i += 1;
    }
}

fn settings_header<T: PixelTarget>(t: &mut T, d: &Desktop, icon: Icon, title: &str, sub: &str) {
    let m = d.settings_main_rect();
    let cy = m.origin.y.0 + 10;
    let cx = d.settings_content_x();
    // Win11 设置页头：无底块小图标 + Semibold 标题 + 次级说明。
    draw_icon(
        t,
        rect(cx, cy + 7, 20, 20),
        icon,
        accent_rgb(d.accent),
        false,
    );
    draw_text_semi(t, cx + 30, cy + 4, title, C_TX, 1);
    draw_text(t, cx + 30, cy + 24, sub, C_TX3, 1);
}

/// 设置窗口：host-ui 深蓝黑主题侧栏 + 全部主页面/二级页面内容。
fn paint_settings<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let w = d.settings_win();
    // 侧栏与内容区同底色（host-ui Theme.bg2），不画右边缘分割线——分区只靠卡片本身。
    let sr = d.settings_search_rect();
    let s_focus = d.settings_ui.inputs.is_focus(INPUT_SIDEBAR);
    fill_round(t, sr, 9, C_BG3);
    if s_focus {
        stroke_round(t, sr, 9, 1, C_LINE_FOCUS, false);
    }
    draw_icon(
        t,
        centered_icon_rect(sr, sr.origin.x.0 + 11, 14, Icon::Search),
        Icon::Search,
        if s_focus { accent_rgb(d.accent) } else { C_TX3 },
        false,
    );
    let query = d.settings_ui.inputs.sidebar.as_str();
    if query.is_empty() {
        let ty = text_vcenter_y(sr.origin.y.0, sr.h.0, "搜索设置…");
        draw_text(t, sr.origin.x.0 + 32, ty, "搜索设置…", C_TX3, 1);
    } else {
        draw_text_clipped(
            t,
            sr.origin.x.0 + 32,
            sr.origin.y.0 + 10,
            query,
            C_TX,
            1,
            Some(sr.origin.x.0 + sr.w.0.saturating_sub(26)),
        );
    }
    if s_focus {
        let cx = (sr.origin.x.0 + 32 + text_w(query, 1) + 1)
            .min(sr.origin.x.0 + sr.w.0.saturating_sub(26));
        blend_rect(t, rect(cx, sr.origin.y.0 + 10, 2, 14), accent_rgba(d.accent));
    }
    if !query.is_empty() {
        let cr = crate::settings_layout::search_clear_rect(sr);
        d.note_window_clickable(App::Settings, cr);
        if d.hover_is(cr) {
            fill_round(t, cr, 4, C_BTN_HOVER);
        }
        draw_icon(
            t,
            rect(cr.origin.x.0 + 6, cr.origin.y.0 + 6, 10, 10),
            Icon::CloseGlyph,
            C_TX2,
            false,
        );
    }

    const NAV_ICONS: [Icon; 12] = [
        Icon::Grid, Icon::Monitor, Icon::Volume, Icon::Sliders, Icon::Network, Icon::Power,
        Icon::Disk, Icon::Store, Icon::Shield, Icon::Calendar, Icon::Accessibility, Icon::Gear,
    ];
    let sub = SettingsSub::from_u8(d.settings_ui.sub);
    let selected_idx: u8 = if sub != SettingsSub::None {
        settings_sub_parent(sub).0
    } else {
        d.settings_tab
    };
    let mut i = 0usize;
    while i < SETTINGS_NAV.len() {
        let r = d.settings_tab_rect(i);
        d.note_window_clickable(App::Settings, r);
        let is_first = i == 0 || SETTINGS_NAV[i].0 != SETTINGS_NAV[i - 1].0;
        let is_last_in_group = i + 1 >= SETTINGS_NAV.len() || SETTINGS_NAV[i + 1].0 != SETTINGS_NAV[i].0;
        if is_first {
            let card = d.settings_group_card_rect(i);
            fill_round(t, card, 8, C_CARD);
            draw_text_semi(t, w.origin.x.0 + 18, d.settings_group_label_y(i) + 9, SETTINGS_NAV[i].0.label(), C_TX3, 1);
        }
        let selected = selected_idx == i as u8;
        let hov = d.hover_is(r);
        // 分隔线在底部留白内，组内各行的高亮与图文共用同一条中线。
        let hl = rect(
            r.origin.x.0 + 3,
            r.origin.y.0 + 3,
            r.w.0.saturating_sub(6),
            r.h.0.saturating_sub(6),
        );
        if selected {
            fill_round(t, hl, 5, accent_rgb(d.accent));
        } else if hov {
            fill_round(t, hl, 5, C_TILE);
        }
        let sel_ink = on_accent(d.accent);
        let ic = if selected { sel_ink } else { C_TX2 };
        let ir_y = hl.origin.y.0 + hl.h.0.saturating_sub(18) / 2;
        draw_icon(t, rect(hl.origin.x.0 + 9, ir_y, 18, 18), NAV_ICONS[i], ic, false);
        let tx_y = text_vcenter_y(hl.origin.y.0, hl.h.0, SETTINGS_NAV[i].2);
        draw_text(t, hl.origin.x.0 + 39, tx_y, SETTINGS_NAV[i].2, if selected { sel_ink } else { C_TX }, 1);
        if !is_last_in_group {
            blend_rect(
                t,
                rect(r.origin.x.0 + 42, r.origin.y.0 + r.h.0.saturating_sub(1), r.w.0.saturating_sub(54), 1),
                C_DIVIDER,
            );
        }
        i += 1;
    }

    // 右侧内容区
    let m = d.settings_main_rect();
    fill_rect(t, rect(m.origin.x.0, m.origin.y.0, m.w.0, m.h.0), C_BG2);
    settings_pages::paint_content(d, t);
    paint_settings_search_overlay(t, d);
}

/// 设置全局搜索浮层：压在内容之上，列出匹配的一/二/三级功能与所属路径。
fn paint_settings_search_overlay<T: PixelTarget>(t: &mut T, d: &Desktop) {
    if !crate::settings_search::overlay_visible(d) {
        return;
    }
    let mut out = [0usize; crate::settings_search::SEARCH_MAX_RESULTS];
    let (total, shown) = crate::settings_search::search(d.settings_ui.inputs.sidebar.as_str(), &mut out);
    let panel = crate::settings_search::panel_rect(d, shown);
    fill_round(t, panel, 10, C_BG3);
    stroke_round(t, panel, 10, 1, C_LINE, false);
    draw_text(t, panel.origin.x.0 + 12, panel.origin.y.0 + 8, "搜索结果", C_TX3, 1);
    let count = alloc_search_count(total);
    draw_text_right(t, panel.origin.x.0 + panel.w.0 - 12, panel.origin.y.0 + 8, count, C_TX3, 1);
    if shown == 0 {
        draw_text(t, panel.origin.x.0 + 12, panel.origin.y.0 + 34, "没有匹配的设置", C_TX2, 1);
        return;
    }
    let mut i = 0usize;
    while i < shown {
        let e = crate::settings_search::SETTINGS_SEARCH_INDEX[out[i]];
        let r = crate::settings_search::result_rect(d, shown, i);
        if d.hover_is(r) {
            fill_round(t, r, 7, C_BTN);
        }
        draw_text_clipped(
            t,
            r.origin.x.0 + 12,
            r.origin.y.0 + 5,
            e.label,
            C_TX,
            1,
            Some(r.origin.x.0 + r.w.0.saturating_sub(52)),
        );
        draw_text_right(
            t,
            r.origin.x.0 + r.w.0 - 10,
            r.origin.y.0 + 5,
            crate::settings_search::level_label(e.level),
            accent_ink(d.accent),
            1,
        );
        let mut px = r.origin.x.0 + 12;
        let parent = crate::settings_search::entry_parent(&e);
        draw_text(t, px, r.origin.y.0 + 23, parent, C_TX3, 1);
        px = px.saturating_add(text_w(parent, 1) + 6);
        if let Some(sub) = crate::settings_search::entry_sub_title(&e) {
            draw_text(t, px, r.origin.y.0 + 23, "/", C_TX3, 1);
            px = px.saturating_add(text_w("/", 1) + 6);
            draw_text(t, px, r.origin.y.0 + 23, sub, C_TX3, 1);
        }
        i += 1;
    }
}

fn alloc_search_count(total: usize) -> &'static str {
    match total {
        0 => "0 项",
        1 => "1 项",
        2 => "2 项",
        3 => "3 项",
        4 => "4 项",
        5 => "5 项",
        6 => "6 项",
        7 => "7 项",
        8 => "8 项",
        _ => "8+ 项",
    }
}

/// 设置页当前最大滚动偏移（供滚轮夹取，和滚动条共用同一份内容高度计算）。
pub(crate) fn settings_max_scroll(d: &Desktop) -> u16 {
    settings_pages::max_scroll(d)
}

#[allow(dead_code)]
fn paint_settings_old<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let w = d.settings_win();
    // 侧栏底
    fill_rect(
        t,
        rect(
            w.origin.x.0 + 1,
            w.origin.y.0 + WINDOW_TITLEBAR_H,
            SETTINGS_SIDEBAR_W - 1,
            w.h.0.saturating_sub(WINDOW_TITLEBAR_H + 1),
        ),
        C_BG2,
    );
    let layer = rgb(0x26_2626);
    let sr = d.settings_search_rect();
    fill_round(t, sr, 4, C_BTN);
    stroke_round(t, sr, 4, 1, C_LINE, false);
    draw_icon(
        t,
        rect(sr.origin.x.0 + 11, sr.origin.y.0 + 9, 16, 16),
        Icon::Search,
        C_TX3,
        false,
    );
    draw_text(
        t,
        sr.origin.x.0 + 34,
        sr.origin.y.0 + 9,
        "搜索设置…",
        C_TX3,
        1,
    );
    // 12 项侧栏导航（4 组），与 host-ui `settings-nav.slint` 的分组/顺序逐项对账过。
    let _ = layer; // 旧的两张分层卡片底已随旧双标签一起退场，组标题改为纯文字，和 host-ui 一致。
    const NAV_ICONS: [Icon; 12] = [
        Icon::Grid,     // 系统状态（总览）
        Icon::Monitor,  // 显示与外观
        Icon::Volume,   // 声音
        Icon::Sliders,  // 输入与设备
        Icon::Network,  // 网络与防火墙
        Icon::Power,    // 电源
        Icon::Disk,     // 存储与备份
        Icon::Store,    // 应用与默认项
        Icon::Shield,   // 账户与安全
        Icon::Calendar, // 时间与区域
        Icon::Accessibility, // 辅助功能
        Icon::Info,     // 系统与诊断
    ];
    let mut i = 0usize;
    while i < SETTINGS_NAV.len() {
        let r = d.settings_tab_rect(i);
        let is_first_in_group = i == 0 || SETTINGS_NAV[i].0 != SETTINGS_NAV[i - 1].0;
        if is_first_in_group {
            draw_text_semi(
                t,
                w.origin.x.0 + 18,
                d.settings_group_label_y(i),
                SETTINGS_NAV[i].0.label(),
                C_TX3,
                1,
            );
        }
        let selected = d.settings_tab == i as u8;
        let hov = d.hover_is(r);
        if selected {
            blend_round(t, r, 4, C_FLUENT_HOVER);
            fill_round(
                t,
                rect(r.origin.x.0 + 3, r.origin.y.0 + 8, 3, 18),
                1,
                accent_rgba(d.accent),
            );
        } else if hov {
            blend_round(t, r, 4, C_FLUENT_HOVER);
        }
        let ic = if selected { accent_rgb(d.accent) } else { C_TX2 };
        draw_icon(
            t,
            rect(r.origin.x.0 + 14, r.origin.y.0 + 8, 18, 18),
            NAV_ICONS[i],
            ic,
            false,
        );
        draw_text(t, r.origin.x.0 + 42, r.origin.y.0 + 9, SETTINGS_NAV[i].2, C_TX, 1);
        i += 1;
    }

    // 右侧内容区
    let m = d.settings_main_rect();
    fill_rect(t, rect(m.origin.x.0, m.origin.y.0, m.w.0, m.h.0), C_BG2);
    let page = SETTINGS_NAV[d.settings_tab as usize].1;
    match page {
        SettingsPage::Overview => paint_settings_overview(d, t),
        SettingsPage::Display => {
            settings_header(t, d, Icon::Monitor, "显示与外观", "桌面壁纸、主题与强调色");
            let cx = d.settings_content_x();
            let cw = d.settings_content_w();
            // 桌面壁纸 Section
            let s0 = d.settings_wallpaper_section();
            fill_round(t, s0, 8, C_CARD);
            draw_text_semi(
                t,
                s0.origin.x.0 + 16,
                s0.origin.y.0 + 14,
                "桌面壁纸",
                C_TX,
                1,
            );
            let mut k = 0usize;
            while k < 6 {
                let sw = d.settings_swatch_rect(k);
                let selected = d.wallpaper == k as u8;
                let hov = d.hover_is(sw);
                let inner = if selected {
                    rect(
                        sw.origin.x.0 + 2,
                        sw.origin.y.0 + 2,
                        sw.w.0.saturating_sub(4),
                        sw.h.0.saturating_sub(4),
                    )
                } else {
                    sw
                };
                if selected {
                    fill_round(t, sw, 4, accent_rgb(d.accent));
                }
                paint_wallpaper_rect(t, inner, k, if selected { 2 } else { 4 });
                if selected {
                    // 壁纸名高亮
                } else if hov {
                    stroke_round(t, sw, 4, 1, argb(0x55, 0xFFFFFF), true);
                }
                draw_text_center(
                    t,
                    sw.origin.x.0 + sw.w.0 / 2,
                    sw.origin.y.0 + sw.h.0 - 21,
                    WALLPAPER_NAMES[k],
                    C_WHITE,
                    1,
                );
                k += 1;
            }
            // 第 7 格“添加图片”
            let add = d.settings_swatch_rect(6);
            fill_round(t, add, 4, C_BG3);
            stroke_round(t, add, 4, 1, C_LINE, false);
            draw_icon(
                t,
                rect(
                    add.origin.x.0 + add.w.0 / 2 - 8,
                    add.origin.y.0 + 10,
                    16,
                    16,
                ),
                Icon::Image,
                C_TX2,
                false,
            );
            draw_text_center(
                t,
                add.origin.x.0 + add.w.0 / 2,
                add.origin.y.0 + 30,
                "添加图片",
                C_TX3,
                1,
            );
            draw_text(
                t,
                s0.origin.x.0 + 16,
                s0.origin.y.0 + 174,
                "从图片库选择一张图片作为桌面背景",
                C_TX3,
                1,
            );

            // 外观 Section
            let s1 = d.settings_appearance_section();
            fill_round(t, s1, 8, C_CARD);
            draw_text_semi(t, s1.origin.x.0 + 16, s1.origin.y.0 + 14, "外观", C_TX, 1);
            draw_text(t, s1.origin.x.0 + 16, s1.origin.y.0 + 53, "主题", C_TX2, 1);
            segmented(
                t,
                d.settings_theme_seg_rect(),
                &["深色", "浅色"],
                0,
                d.accent,
            );
            draw_text(
                t,
                s1.origin.x.0 + 16,
                s1.origin.y.0 + 97,
                "强调色",
                C_TX2,
                1,
            );
            let mut a = 0usize;
            while a < 4 {
                let ar = d.settings_accent_rect(a);
                let selected = d.accent == a as u8;
                let hov = d.hover_is(ar);
                let cx_c = ar.origin.x.0 + 13;
                let cy_c = ar.origin.y.0 + 13;
                if selected {
                    stroke_circle(t, cx_c, cy_c, 15, 2, rgb(0xF4_F8_FF));
                } else if hov {
                    stroke_round(
                        t,
                        rect(cx_c.saturating_sub(14), cy_c.saturating_sub(14), 29, 29),
                        14,
                        1,
                        argb(0x66, 0xFFFFFF),
                        true,
                    );
                }
                fill_circle(t, cx_c, cy_c, 13, rgb(ACCENTS[a]));
                a += 1;
            }
            slider_row(
                t,
                cx + 16,
                s1.origin.y.0 + 130,
                cw.saturating_sub(32),
                "状态栏透明度",
                92,
                accent_rgba(d.accent),
            );
            slider_row(
                t,
                cx + 16,
                s1.origin.y.0 + 170,
                cw.saturating_sub(32),
                "玻璃强度",
                70,
                accent_rgba(d.accent),
            );
            draw_text(t, cx + 16, s1.origin.y.0 + 214, "减少透明度", C_TX2, 1);
            let tr = rect(cx + cw.saturating_sub(16 + 40), s1.origin.y.0 + 210, 40, 22);
            toggle_pill(t, tr, false, accent_rgba(d.accent));
        }
        // 原"桌面"分栏（图标大小/排序方式）已退场——这两个状态（icon_size/sort_key）
        // 本来就能通过桌面右键菜单改（run_ctx_action idx 0/1），设置里是冗余入口，
        // 且 host-ui 本来就把这两项放在桌面右键菜单，不在设置里。
        SettingsPage::System => {
            settings_header(t, d, Icon::Info, "系统与诊断", "设备信息与运行状态");
            let cx = d.settings_content_x();
            let cw = d.settings_content_w();
            let cy = d.settings_content_origin().1;
            let rows1 = [
                ("设备名称", "Aurora Desktop"),
                ("操作系统", "Aurora OS 0.1"),
                ("处理器架构", "x86_64"),
                ("内存", "2 GB (QEMU)"),
            ];
            let s0 = rect(cx, cy + 50, cw, 46 + 4 * 38 + 10);
            fill_round(t, s0, 8, C_CARD);
            draw_text_semi(
                t,
                s0.origin.x.0 + 16,
                s0.origin.y.0 + 14,
                "设备信息",
                C_TX,
                1,
            );
            let mut i = 0usize;
            while i < rows1.len() {
                let y = s0.origin.y.0 + 46 + i as u16 * 38;
                draw_text(t, s0.origin.x.0 + 16, y + 8, rows1[i].0, C_TX2, 1);
                draw_text_right(t, s0.origin.x.0 + s0.w.0 - 16, y + 8, rows1[i].1, C_TX, 1);
                if i + 1 < rows1.len() {
                    blend_rect(
                        t,
                        rect(s0.origin.x.0 + 16, y + 37, s0.w.0.saturating_sub(32), 1),
                        C_DIVIDER,
                    );
                }
                i += 1;
            }
            let s1 = rect(cx, s0.origin.y.0 + s0.h.0 + 12, cw, 46 + 3 * 38 + 10);
            fill_round(t, s1, 8, C_CARD);
            draw_text_semi(
                t,
                s1.origin.x.0 + 16,
                s1.origin.y.0 + 14,
                "运行状态",
                C_TX,
                1,
            );
            let mut ub = [0u8; 32];
            let un = fmt_uptime(d.uptime_secs, &mut ub);
            let up_s = core::str::from_utf8(&ub[..un]).unwrap_or("运行 --:--:--");
            let rows2 = [
                ("运行时间", up_s),
                ("桌面后端", "AuroraUI (no_std)"),
                ("图形通道", "帧缓冲 / 串口 ktests"),
            ];
            let mut j = 0usize;
            while j < rows2.len() {
                let y = s1.origin.y.0 + 46 + j as u16 * 38;
                draw_text(t, s1.origin.x.0 + 16, y + 8, rows2[j].0, C_TX2, 1);
                draw_text_right(t, s1.origin.x.0 + s1.w.0 - 16, y + 8, rows2[j].1, C_TX, 1);
                if j + 1 < rows2.len() {
                    blend_rect(
                        t,
                        rect(s1.origin.x.0 + 16, y + 37, s1.w.0.saturating_sub(32), 1),
                        C_DIVIDER,
                    );
                }
                j += 1;
            }
        }
        // 声音 / 输入与设备 / 网络与防火墙 / 电源 / 存储与备份 / 应用与默认项 /
        // 账户与安全 / 时间与区域 / 辅助功能——状态模型已在 apps/settings.rs 里迁完
        // （SoundState/InputState/NetworkState/PowerState/StorageState/AppsState/
        // AccountState/TimeState/AccessState），但这几页的渲染还没接，先给一个
        // 诚实的占位，不是假装做完了。
        _ => {
            let (_, _, title) = SETTINGS_NAV[d.settings_tab as usize];
            settings_header(t, d, Icon::Info, title, "状态已迁移，页面渲染还在搭建中");
            let cx = d.settings_content_x();
            let cw = d.settings_content_w();
            let cy = d.settings_content_origin().1;
            let s0 = rect(cx, cy + 50, cw, 60);
            fill_round(t, s0, 8, C_CARD);
            draw_text(
                t,
                s0.origin.x.0 + 16,
                s0.origin.y.0 + 22,
                "这一页的设置数据已就绪，界面还在搭建",
                C_TX2,
                1,
            );
        }
    }
}

/// "总览"页渲染——迁移自 `page-overview.slint`：存储管理（文件历史记录开关 / 备份位置 /
/// 系统恢复 / 恢复）+ 同步与索引（工作文件夹 / 搜索索引）。按钮矩形与 `lib.rs` 里
/// `settings_overview_*_rect` 逐个对应，画哪里就点哪里。
fn paint_settings_overview<T: PixelTarget>(d: &Desktop, t: &mut T) {
    settings_header(t, d, Icon::Grid, "总览", "系统概览与状态");
    let cx = d.settings_content_x();
    let cw = d.settings_content_w();
    let cy = d.settings_content_origin().1;
    let ov = &d.settings_overview;

    // 两张卡片的垂直堆叠改走 aui_core::layout_column——AuroraUI 自己早就写好、
    // 有完整单元测试的 flex 布局引擎（借鉴 GPUI“用真布局引擎分配空间，不手算像素”
    // 的思路，但不是抄 GPUI 代码，是把仓库自己写好却一直没人用的 layout_column
    // 接上）。引擎没有内建 gap 参数，用一个 12px 高的占位子项当间距——这是传统
    // flexbox 在没有 `gap` 属性时的标准写法。两张卡的高度公式不变，只是不再手算
    // "上一张卡片的 y + 高度 + 12px"。
    let card0_h: u16 = 46 + 4 * 46 + 8;
    let card1_h: u16 = 46 + 2 * 46 + 8;
    let area = aui_core::Rect {
        origin: aui_core::Point { x: aui_core::Px(cx), y: aui_core::Px(cy + 50) },
        w: aui_core::Px(cw),
        h: aui_core::Px(card0_h + 12 + card1_h),
    };
    let children = [
        aui_core::Child { flex: 0, min: aui_core::Px(card0_h), cross: None },
        aui_core::Child { flex: 0, min: aui_core::Px(12), cross: None },
        aui_core::Child { flex: 0, min: aui_core::Px(card1_h), cross: None },
    ];
    let placement = aui_core::layout_column(area, aui_core::Padding::default(), &children, aui_core::Cross::Start)
        .unwrap_or(aui_core::Placement::empty());
    let s0 = placement
        .get(0)
        .map(|r| rect(r.origin.x.0, r.origin.y.0, r.w.0, r.h.0))
        .unwrap_or(rect(cx, cy + 50, cw, card0_h));
    let s1 = placement
        .get(2)
        .map(|r| rect(r.origin.x.0, r.origin.y.0, r.w.0, r.h.0))
        .unwrap_or(rect(cx, cy + 50 + card0_h + 12, cw, card1_h));

    // 存储管理
    fill_round(t, s0, 8, C_CARD);
    draw_text_semi(t, s0.origin.x.0 + 16, s0.origin.y.0 + 14, "存储管理", C_TX, 1);

    let row_y = s0.origin.y.0 + 46;
    draw_text(t, s0.origin.x.0 + 16, row_y + 16, "文件历史记录", C_TX, 1);
    draw_text(t, s0.origin.x.0 + 16, row_y + 32, "每小时备份文档", C_TX3, 1);
    toggle_pill(t, d.settings_overview_toggle_rect(), ov.file_history, accent_rgba(d.accent));

    let row2_y = row_y + 46;
    draw_text(t, s0.origin.x.0 + 16, row2_y + 8, "备份位置", C_TX, 1);
    let (bh, bm) = ov.last_backup_hm();
    let mut tb = [0u8; 16];
    let backup_s = fmt_hm(bh, bm, &mut tb);
    draw_text(t, s0.origin.x.0 + 16, row2_y + 24, backup_s, C_TX3, 1);
    settings_pill_button(t, d.settings_overview_backup_btn_rect(), "立即备份", d.accent);

    let row3_y = row2_y + 46;
    draw_text(t, s0.origin.x.0 + 16, row3_y + 16, "系统恢复", C_TX, 1);
    settings_pill_button(
        t,
        rect(s0.origin.x.0 + s0.w.0.saturating_sub(16 + 84), row3_y, 84, 28),
        "管理恢复",
        d.accent,
    );

    let row4_y = row3_y + 46;
    draw_text(t, s0.origin.x.0 + 16, row4_y + 16, "恢复", C_TX, 1);
    settings_pill_button(
        t,
        rect(s0.origin.x.0 + s0.w.0.saturating_sub(16 + 92), row4_y, 92, 28),
        "重置系统…",
        d.accent,
    );

    // 同步与索引
    fill_round(t, s1, 8, C_CARD);
    draw_text_semi(t, s1.origin.x.0 + 16, s1.origin.y.0 + 14, "同步与索引", C_TX, 1);
    let wy = s1.origin.y.0 + 46;
    draw_text(t, s1.origin.x.0 + 16, wy + 8, "工作文件夹", C_TX, 1);
    draw_text(t, s1.origin.x.0 + 16, wy + 24, "公共文件夹同步", C_TX3, 1);
    settings_pill_button(
        t,
        rect(s1.origin.x.0 + s1.w.0.saturating_sub(16 + 76), wy, 76, 28),
        "设置",
        d.accent,
    );
    let iy = wy + 46;
    draw_text(t, s1.origin.x.0 + 16, iy + 8, "搜索索引", C_TX, 1);
    let mut ib = [0u8; 32];
    let idx_s = fmt_indexed(ov.indexed_items, &mut ib);
    draw_text(t, s1.origin.x.0 + 16, iy + 24, idx_s, C_TX3, 1);
    settings_pill_button(t, d.settings_overview_reindex_btn_rect(), "重建", d.accent);
}

/// 设置页里一个小号文字按钮（迁移自 host-ui `LinkButton` 的近似等价物）。
fn settings_pill_button<T: PixelTarget>(t: &mut T, r: Rect, label: &str, accent: u8) {
    fill_round(t, r, 6, C_BTN);
    stroke_round(t, r, 6, 1, C_LINE, false);
    draw_text_center(t, r.origin.x.0 + r.w.0 / 2, r.origin.y.0 + 8, label, accent_ink(accent), 1);
}

fn fmt_hm(h: u8, m: u8, out: &mut [u8; 16]) -> &str {
    let mut l = 0usize;
    push_bytes(out, &mut l, "外接硬盘 · 上次 ");
    let mut t1 = [0u8; 12];
    let hs = fmt_u32(h as u32, &mut t1);
    if h < 10 {
        push_bytes(out, &mut l, "0");
    }
    push_bytes(out, &mut l, hs);
    push_bytes(out, &mut l, ":");
    let mut t2 = [0u8; 12];
    let ms = fmt_u32(m as u32, &mut t2);
    if m < 10 {
        push_bytes(out, &mut l, "0");
    }
    push_bytes(out, &mut l, ms);
    buf_as_str(out, l)
}

fn fmt_indexed(n: u32, out: &mut [u8; 32]) -> &str {
    let mut l = 0usize;
    push_bytes(out, &mut l, "已索引 ");
    let mut t1 = [0u8; 12];
    let s = fmt_u32(n, &mut t1);
    push_bytes(out, &mut l, s);
    push_bytes(out, &mut l, " 个项目");
    buf_as_str(out, l)
}

// ---------------------------------------------------------------------------
// 计算器（ADR-868）：独立 crate `aui-qalc`（Qalculate! GTK 风格）的绘制适配器
// ---------------------------------------------------------------------------

#[cfg(feature = "qalc")]
fn qalc_palette(d: &Desktop) -> aui_qalc::Palette {
    let ac = d.accent;
    aui_qalc::Palette {
        bg1: rgb(T_BG1),
        bg2: rgb(T_BG2),
        bg3: rgb(T_BG3),
        line: rgb(T_LINE),
        tx: rgb(T_TX),
        tx2: rgb(T_TX2),
        tx3: rgb(T_TX3),
        accent: accent_rgba(ac),
        accent_soft: accent_soft(ac),
        accent_ink: rgb(accent_ink(ac)),
        on_accent: on_accent(ac),
        pop: rgb(0x0B_12_20),
        pop_edge: rgb(T_LINE_FOCUS),
        btn_hover: rgb(T_BTN_HOVER),
        warn: rgb(T_WARN),
    }
}

#[cfg(feature = "qalc")]
fn qalc_fill<T: PixelTarget>(t: &mut T, r: Rect, color: u32) {
    let a = color >> 24;
    if a == 0 || r.w.0 == 0 || r.h.0 == 0 {
        return;
    }
    if a == 255 {
        fill_rect(t, r, color);
    } else {
        blend_rect(t, r, color);
    }
}

#[cfg(feature = "qalc")]
fn qalc_fill_round<T: PixelTarget>(t: &mut T, r: Rect, rad: u16, color: u32) {
    let a = color >> 24;
    if a == 0 || r.w.0 == 0 || r.h.0 == 0 {
        return;
    }
    if a == 255 {
        fill_round(t, r, rad, color);
    } else {
        blend_round(t, r, rad, color);
    }
}

#[cfg(feature = "qalc")]
#[allow(clippy::too_many_arguments)]
fn qalc_text<T: PixelTarget>(
    t: &mut T,
    r: Rect,
    s: &str,
    color: u32,
    scale: u16,
    bold: bool,
    align: aui_qalc::TextAlign,
) {
    if s.is_empty() || r.w.0 == 0 || r.h.0 == 0 {
        return;
    }
    let weight = if bold {
        FontWeight::SemiBold
    } else {
        FontWeight::Regular
    };
    let tw = text_w_weight(s, scale, weight);
    let x = match align {
        aui_qalc::TextAlign::Left => r.origin.x.0,
        aui_qalc::TextAlign::Center => r
            .origin
            .x
            .0
            .saturating_add(r.w.0.saturating_sub(tw) / 2),
        aui_qalc::TextAlign::Right => r.origin.x.0.saturating_add(r.w.0.saturating_sub(tw)),
    };
    let y = text_vcenter_y(r.origin.y.0, r.h.0, s);
    let max_x = r.origin.x.0.saturating_add(r.w.0);
    draw_text_clipped_weight(t, x, y, s, color, scale, Some(max_x), weight);
}

#[cfg(feature = "qalc")]
fn qalc_intersect(a: Rect, b: Rect) -> Option<Rect> {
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

#[cfg(feature = "qalc")]
struct QalcCanvas<'a, 't, T: PixelTarget> {
    d: &'a Desktop,
    t: &'t mut T,
    clip: Option<Rect>,
}

#[cfg(feature = "qalc")]
impl<T: PixelTarget> aui_qalc::CalcDraw for QalcCanvas<'_, '_, T> {
    fn fill(&mut self, r: Rect, color: u32) {
        let c = self.clip;
        if let Some(clip) = c {
            let mut t = RoundClip::new(&mut *self.t, clip, 0);
            qalc_fill(&mut t, r, color);
        } else {
            qalc_fill(&mut *self.t, r, color);
        }
    }

    fn fill_round(&mut self, r: Rect, radius: u16, color: u32) {
        let c = self.clip;
        if let Some(clip) = c {
            let mut t = RoundClip::new(&mut *self.t, clip, 0);
            qalc_fill_round(&mut t, r, radius, color);
        } else {
            qalc_fill_round(&mut *self.t, r, radius, color);
        }
    }

    fn stroke_round(&mut self, r: Rect, radius: u16, thickness: u16, color: u32) {
        let blend = (color >> 24) != 0xFF;
        let c = self.clip;
        if let Some(clip) = c {
            let mut t = RoundClip::new(&mut *self.t, clip, 0);
            stroke_round(&mut t, r, radius, thickness, color, blend);
        } else {
            stroke_round(&mut *self.t, r, radius, thickness, color, blend);
        }
    }

    fn text(
        &mut self,
        r: Rect,
        s: &str,
        color: u32,
        scale: u16,
        bold: bool,
        align: aui_qalc::TextAlign,
    ) {
        let c = self.clip;
        if let Some(clip) = c {
            let mut t = RoundClip::new(&mut *self.t, clip, 0);
            qalc_text(&mut t, r, s, color, scale, bold, align);
        } else {
            qalc_text(&mut *self.t, r, s, color, scale, bold, align);
        }
    }

    fn text_width(&self, s: &str, scale: u16, bold: bool) -> u16 {
        let weight = if bold {
            FontWeight::SemiBold
        } else {
            FontWeight::Regular
        };
        text_w_weight(s, scale, weight)
    }

    fn set_clip(&mut self, clip: Rect) {
        self.clip = Some(clip);
    }

    fn clear_clip(&mut self) {
        self.clip = None;
    }

    fn clickable(&mut self, r: Rect) {
        let vis = match self.clip {
            Some(c) => qalc_intersect(r, c),
            None => Some(r),
        };
        if let Some(r) = vis {
            self.d.note_window_clickable(App::Calculator, r);
        }
    }
}

#[cfg(feature = "qalc")]
fn paint_calculator<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let c = d.content_rect(App::Calculator);
    let pal = qalc_palette(d);
    let mut canvas = QalcCanvas {
        d,
        t,
        clip: None,
    };
    aui_qalc::paint(&mut canvas, &d.calc, c, d.ptr, &pal);
}

#[cfg(not(feature = "qalc"))]
fn paint_calculator<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let c = d.content_rect(App::Calculator);
    fill_rect(t, c, C_BG2);
}

// ---------------------------------------------------------------------------
// 音乐播放器（ADR-870）：独立 crate `aui-music`（RustMusic 风格）的绘制适配器
// ---------------------------------------------------------------------------

#[cfg(feature = "music")]
use aui_music::{MusicDraw as _, MusicIcon as MusicIc, TextAlign as MusicAlign};

#[cfg(feature = "music")]
fn music_fill<T: PixelTarget>(t: &mut T, r: Rect, color: u32) {
    let a = color >> 24;
    if a == 0 || r.w.0 == 0 || r.h.0 == 0 {
        return;
    }
    if a == 255 {
        fill_rect(t, r, color);
    } else {
        blend_rect(t, r, color);
    }
}

#[cfg(feature = "music")]
fn music_fill_round<T: PixelTarget>(t: &mut T, r: Rect, rad: u16, color: u32) {
    let a = color >> 24;
    if a == 0 || r.w.0 == 0 || r.h.0 == 0 {
        return;
    }
    if a == 255 {
        fill_round(t, r, rad, color);
    } else {
        blend_round(t, r, rad, color);
    }
}

#[cfg(feature = "music")]
fn music_text<T: PixelTarget>(
    t: &mut T,
    r: Rect,
    s: &str,
    color: u32,
    scale: u16,
    bold: bool,
    align: aui_music::TextAlign,
) {
    if s.is_empty() || r.w.0 == 0 || r.h.0 == 0 {
        return;
    }
    let weight = if bold {
        FontWeight::SemiBold
    } else {
        FontWeight::Regular
    };
    let tw = text_w_weight(s, scale, weight);
    let x = match align {
        aui_music::TextAlign::Left => r.origin.x.0,
        aui_music::TextAlign::Center => r
            .origin
            .x
            .0
            .saturating_add(r.w.0.saturating_sub(tw) / 2),
        aui_music::TextAlign::Right => r.origin.x.0.saturating_add(r.w.0.saturating_sub(tw)),
    };
    // scale>1 时墨迹高度按 scale 放大；必须用放大后的墨迹包围盒居中，
    // 否则放大标题会相对行盒下沉并压到下一行文字（专辑/搜索/设置页副标题）。
    let y = if let Some((it, ib)) = text_ink_bounds_weight(s, weight) {
        let ink_h = ib.saturating_sub(it).saturating_add(1).saturating_mul(scale);
        let pad = r.h.0.saturating_sub(ink_h) / 2;
        r.origin
            .y
            .0
            .saturating_add(pad)
            .saturating_sub(it.saturating_mul(scale))
    } else {
        let gh = 16u16.saturating_mul(scale);
        r.origin.y.0.saturating_add(r.h.0.saturating_sub(gh) / 2)
    };
    let max_x = r.origin.x.0.saturating_add(r.w.0);
    draw_text_clipped_weight(t, x, y, s, color, scale, Some(max_x), weight);
}

#[cfg(feature = "music")]
fn music_intersect(a: Rect, b: Rect) -> Option<Rect> {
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

/// 圆/环/三角形/线段在裁剪区内的扫描线填充。
#[cfg(feature = "music")]
fn music_span<T: PixelTarget>(
    t: &mut T,
    clip: Option<(Rect, u16)>,
    y: i32,
    x0: i32,
    x1: i32,
    color: u32,
) {
    if y < 0 || x1 <= x0 {
        return;
    }
    let (sw, sh) = t.size();
    let sw = sw.0 as i32;
    if y >= sh.0 as i32 {
        return;
    }
    let mut a = x0.max(0);
    let mut b = x1.min(sw);
    if let Some((c, rad)) = clip {
        let cy0 = c.origin.y.0 as i32;
        if y < cy0 || y >= cy0 + c.h.0 as i32 {
            return;
        }
        match row_span(c, norm_rad(c, rad), y as u16) {
            Some((ca, cb)) => {
                a = a.max(ca as i32);
                b = b.min(cb as i32);
            }
            None => return,
        }
    }
    if a >= b {
        return;
    }
    let alpha = color >> 24;
    if alpha == 0 {
        return;
    }
    if alpha == 255 {
        t.fill_span(y as u16, a as u16, b as u16, color);
    } else {
        t.blend_span(y as u16, a as u16, b as u16, color);
    }
}

#[cfg(feature = "music")]
fn music_circle_alpha<T: PixelTarget>(
    t: &mut T,
    clip: Option<(Rect, u16)>,
    cx: i32,
    cy: i32,
    r: i32,
    color: u32,
) {
    if r < 0 {
        return;
    }
    let mut dy = -r;
    while dy <= r {
        let rr = r * r - dy * dy;
        let dx = isqrt(rr.max(0) as u32) as i32;
        music_span(t, clip, cy + dy, cx - dx, cx + dx + 1, color);
        dy += 1;
    }
}

#[cfg(feature = "music")]
fn music_triangle<T: PixelTarget>(
    t: &mut T,
    clip: Option<(Rect, u16)>,
    ax: i32,
    ay: i32,
    bx: i32,
    by: i32,
    cx: i32,
    cy: i32,
    color: u32,
) {
    let ymin = ay.min(by).min(cy);
    let ymax = ay.max(by).max(cy);
    let edges = [(ax, ay, bx, by), (bx, by, cx, cy), (cx, cy, ax, ay)];
    let mut y = ymin;
    while y <= ymax {
        let yy = 2 * y + 1;
        let mut lo = i32::MAX;
        let mut hi = i32::MIN;
        for &(x0, y0, x1, y1) in &edges {
            let y0d = 2 * y0;
            let y1d = 2 * y1;
            if (y0d <= yy && yy < y1d) || (y1d <= yy && yy < y0d) {
                let num = (x1 - x0) as i64 * (yy - y0d) as i64;
                let den = (y1d - y0d) as i64;
                let x = x0 as i64 + num / den;
                let xi = x as i32;
                lo = lo.min(xi);
                hi = hi.max(xi + 1);
            }
        }
        if lo < hi {
            music_span(t, clip, y, lo, hi, color);
        }
        y += 1;
    }
}

#[cfg(feature = "music")]
fn music_line<T: PixelTarget>(
    t: &mut T,
    clip: Option<(Rect, u16)>,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    thick: i32,
    color: u32,
) {
    let th = thick.max(1);
    let pad = th / 2 + 1;
    let bx0 = x0.min(x1) - pad;
    let bx1 = x0.max(x1) + pad;
    let by0 = y0.min(y1) - pad;
    let by1 = y0.max(y1) + pad;
    let vx = (x1 - x0) as i64;
    let vy = (y1 - y0) as i64;
    let len2 = (vx * vx + vy * vy).max(1);
    let mut y = by0;
    while y <= by1 {
        let mut lo = i32::MAX;
        let mut hi = i32::MIN;
        let mut x = bx0;
        while x <= bx1 {
            let px = 2 * x + 1 - 2 * x0;
            let py = 2 * y + 1 - 2 * y0;
            let dot = px as i64 * vx + py as i64 * vy;
            // `px/py` 是把像素中心平移到以线段起点为原点的 2 倍像素坐标，
            // 所以参数区间是 [0, 2*len2]：上限若仍按 len2 截断，所有
            // `MusicDraw::line` 都会只画到线段中点（折叠箭头等图标因此变形）。
            let tq = (dot * 4).clamp(0, len2 * 8);
            let lx = tq * vx / (len2 * 4);
            let ly = tq * vy / (len2 * 4);
            let dx = px as i64 - lx;
            let dy = py as i64 - ly;
            if dx * dx + dy * dy <= (th as i64) * (th as i64) {
                lo = lo.min(x);
                hi = hi.max(x + 1);
            }
            x += 1;
        }
        if lo < hi {
            music_span(t, clip, y, lo, hi, color);
        }
        y += 1;
    }
}

/// 音乐绘制适配器的外层滚动裁剪目标：只放行落在裁剪矩形内的扫描线区段，
/// 与 `RoundClip` / 圆形/文字等内部裁剪叠加而不互相覆盖。
#[cfg(feature = "music")]
struct ScissorTarget<'a, T: PixelTarget> {
    inner: &'a mut T,
    sc: Option<Rect>,
}

#[cfg(feature = "music")]
fn music_clip_span(sc: Option<Rect>, y: u16, x0: u16, x1: u16) -> (u16, u16) {
    if let Some(r) = sc {
        let y0 = r.origin.y.0;
        let y1 = y0.saturating_add(r.h.0);
        if y < y0 || y >= y1 {
            return (0, 0);
        }
        let rx0 = r.origin.x.0;
        let rx1 = rx0.saturating_add(r.w.0);
        let lo = x0.max(rx0);
        let hi = x1.min(rx1);
        if hi <= lo {
            return (0, 0);
        }
        return (lo, hi);
    }
    (x0, x1)
}

#[cfg(feature = "music")]
impl<T: PixelTarget> PixelTarget for ScissorTarget<'_, T> {
    fn size(&self) -> (aui_core::Px, aui_core::Px) {
        self.inner.size()
    }

    fn read_pixel(&self, x: u16, y: u16) -> Option<u32> {
        if let Some(r) = self.sc {
            let rx0 = r.origin.x.0;
            let ry0 = r.origin.y.0;
            if x < rx0
                || y < ry0
                || x >= rx0.saturating_add(r.w.0)
                || y >= ry0.saturating_add(r.h.0)
            {
                return None;
            }
        }
        self.inner.read_pixel(x, y)
    }

    fn fill_span(&mut self, y: u16, x0: u16, x1: u16, rgba: u32) {
        let (a, b) = music_clip_span(self.sc, y, x0, x1);
        if b > a {
            self.inner.fill_span(y, a, b, rgba);
        }
    }

    fn blend_span(&mut self, y: u16, x0: u16, x1: u16, argb: u32) {
        let (a, b) = music_clip_span(self.sc, y, x0, x1);
        if b > a {
            self.inner.blend_span(y, a, b, argb);
        }
    }
}

#[cfg(feature = "music")]
/// 播放栏/传输控制图标的抗锯齿版本（24×24 视框，复用桌面 `Pen` 的 1/8 像素覆盖率描边）。
/// 返回 `true` 表示该图标已画完；其余 `MusicIc` 仍回落到旧的 `icon_custom`。
fn draw_music_icon_aa<T: PixelTarget>(t: &mut T, r: Rect, icon: MusicIc, color: u32) -> bool {
    let p = Pen::new(r, color);
    let line_w = 1u16;
    match icon {
        MusicIc::Play => {
            // 视觉重心略向右移，避免三角形在圆形按钮里显偏左。
            p.convex(t, &[(7, 4), (20, 12), (7, 20)]);
        }
        MusicIc::Pause => {
            p.rr(t, 6, 4, 4, 16, 1, false);
            p.rr(t, 14, 4, 4, 16, 1, false);
        }
        MusicIc::Prev => {
            p.rr(t, 5, 4, 3, 16, 1, false);
            p.convex(t, &[(20, 4), (20, 20), (9, 12)]);
        }
        MusicIc::Next | MusicIc::Forward => {
            p.convex(t, &[(4, 4), (4, 20), (15, 12)]);
            p.rr(t, 16, 4, 3, 16, 1, false);
        }
        MusicIc::Shuffle => {
            p.ln(t, 3, 7, 8, 7, line_w);
            p.ln(t, 8, 7, 16, 17, line_w);
            p.ln(t, 16, 17, 17, 17, line_w);
            p.convex(t, &[(16, 14), (21, 17), (16, 20)]);
            p.ln(t, 3, 17, 8, 17, line_w);
            p.ln(t, 8, 17, 16, 7, line_w);
            p.ln(t, 16, 7, 17, 7, line_w);
            p.convex(t, &[(16, 4), (21, 7), (16, 10)]);
        }
        MusicIc::Repeat | MusicIc::RepeatOne => {
            // 上方右向箭头 + 下方左向箭头构成循环；四角用小斜线收成圆角观感。
            p.ln(t, 5, 12, 5, 8, line_w);
            p.ln(t, 5, 8, 8, 5, line_w);
            p.ln(t, 8, 5, 15, 5, line_w);
            p.convex(t, &[(15, 2), (22, 5), (15, 8)]);
            p.ln(t, 19, 12, 19, 16, line_w);
            p.ln(t, 19, 16, 16, 19, line_w);
            p.ln(t, 16, 19, 9, 19, line_w);
            p.convex(t, &[(9, 16), (2, 19), (9, 22)]);
            if matches!(icon, MusicIc::RepeatOne) {
                p.ln(t, 12, 9, 12, 15, 2);
                p.ln(t, 10, 11, 12, 9, line_w);
                p.ln(t, 10, 15, 14, 15, line_w);
            }
        }
        MusicIc::HeartFilled => {
            // 双圆 + 中段填充 + 下方三角合成心形：先补中段，避免两圆相切处在
            // 16px 栅格上漏出一个小方孔。
            p.rr(t, 6, 8, 12, 4, 0, false);
            p.dot(t, 7, 8, 5);
            p.dot(t, 17, 8, 5);
            p.convex(t, &[(3, 11), (21, 11), (12, 21)]);
        }
        MusicIc::Heart => {
            const OUTLINE: [(u16, u16); 18] = [
                (12, 7),
                (14, 4),
                (18, 3),
                (20, 5),
                (21, 8),
                (20, 11),
                (18, 14),
                (15, 17),
                (12, 21),
                (9, 17),
                (6, 14),
                (4, 11),
                (3, 8),
                (4, 5),
                (6, 3),
                (9, 3),
                (11, 5),
                (12, 7),
            ];
            let mut i = 0usize;
            while i + 1 < OUTLINE.len() {
                p.ln(t, OUTLINE[i].0, OUTLINE[i].1, OUTLINE[i + 1].0, OUTLINE[i + 1].1, 2);
                i += 1;
            }
        }
        MusicIc::Lyrics => {
            p.rr(t, 3, 4, 18, 12, 4, true);
            p.ln(t, 7, 8, 17, 8, line_w);
            p.ln(t, 7, 12, 14, 12, line_w);
            p.convex(t, &[(7, 15), (12, 15), (7, 20)]);
        }
        MusicIc::Queue => {
            p.ln(t, 3, 6, 15, 6, line_w);
            p.ln(t, 3, 12, 15, 12, line_w);
            p.ln(t, 3, 18, 11, 18, line_w);
            p.convex(t, &[(15, 7), (22, 12), (15, 17)]);
        }
        MusicIc::DesktopLyrics => {
            p.rr(t, 3, 4, 18, 12, 3, true);
            p.ln(t, 7, 8, 17, 8, line_w);
            p.ln(t, 9, 11, 15, 11, line_w);
            p.ln(t, 12, 16, 12, 20, 2);
            p.ln(t, 8, 20, 16, 20, 2);
        }
        MusicIc::Volume => {
            p.convex(t, &[(3, 9), (7, 9), (12, 5), (12, 19), (7, 15), (3, 15)]);
            p.arc_right(t, 12, 12, 4, 72, line_w);
            p.arc_right(t, 12, 12, 8, 72, line_w);
        }
        _ => return false,
    }
    true
}

#[cfg(feature = "music")]
struct MusicCanvas<'a, 't, T: PixelTarget> {
    d: &'a Desktop,
    t: &'t mut T,
    clip: Option<(Rect, u16)>,
    scissor: Option<Rect>,
    /// 桌面覆盖层（迷你播放器 / 桌面歌词）登记手形时走 overlay 优先级。
    overlay: bool,
}

#[cfg(feature = "music")]
impl<T: PixelTarget> MusicCanvas<'_, '_, T> {
    fn icon_custom(&mut self, r: Rect, icon: MusicIc, color: u32) {
        let x0 = r.origin.x.0 as i32;
        let y0 = r.origin.y.0 as i32;
        let w = r.w.0 as i32;
        let h = r.h.0 as i32;
        if w <= 0 || h <= 0 {
            return;
        }
        let s = w.min(h);
        let cx = x0 + w / 2;
        let cy = y0 + h / 2;
        let px = |v: i32| x0 + (v * s + 12) / 24;
        let py = |v: i32| y0 + (v * s + 12) / 24;
        let th = (s / 12).max(1);
        let rad = |v: i32| (v * s + 12) / 24;
        match icon {
            MusicIc::Home => {
                self.triangle(px(12), py(2), px(2), py(11), px(22), py(11), color);
                self.fill(
                    rect(px(4) as u16, py(10) as u16, (px(20) - px(4)) as u16, (py(21) - py(10)) as u16),
                    color,
                );
            }
            MusicIc::Tracks => {
                self.circle(px(7), py(18), rad(3), color);
                self.circle(px(17), py(16), rad(3), color);
                self.line(px(10), py(18), px(10), py(5), th, color);
                self.line(px(20), py(16), px(20), py(3), th, color);
                self.line(px(10), py(5), px(20), py(3), th, color);
            }
            MusicIc::Albums => {
                self.ring(cx, cy, rad(9), th.max(2), color);
                self.circle(cx, cy, rad(3), color);
            }
            MusicIc::Artists => {
                self.circle(px(12), py(7), rad(4), color);
                self.fill_round(
                    rect(px(4) as u16, py(14) as u16, (px(20) - px(4)) as u16, (py(22) - py(14)) as u16),
                    rad(6) as u16,
                    color,
                );
            }
            MusicIc::Genres => {
                self.stroke_round(
                    rect(px(3) as u16, py(6) as u16, (px(21) - px(3)) as u16, (py(18) - py(6)) as u16),
                    rad(4) as u16,
                    th as u16,
                    color,
                );
                self.circle(px(8), py(12), rad(2), color);
                self.line(px(12), py(12), px(18), py(12), th, color);
            }
            MusicIc::Library => {
                self.fill_round(
                    rect(px(5) as u16, py(6) as u16, (px(8) - px(5)).max(2) as u16, (py(20) - py(6)) as u16),
                    rad(1) as u16,
                    color,
                );
                self.fill_round(
                    rect(px(10) as u16, py(4) as u16, (px(13) - px(10)).max(2) as u16, (py(20) - py(4)) as u16),
                    rad(1) as u16,
                    color,
                );
                self.line(px(16), py(6), px(20), py(19), th.max(2), color);
            }
            MusicIc::Heart | MusicIc::HeartFilled => {
                let rr = rad(5);
                self.circle(cx - rad(4), cy - rad(2), rr, color);
                self.circle(cx + rad(4), cy - rad(2), rr, color);
                self.triangle(cx - rad(9), cy, cx + rad(9), cy, cx, cy + rad(10), color);
            }
            MusicIc::Play => {
                self.triangle(
                    cx - rad(5),
                    cy - rad(8),
                    cx - rad(5),
                    cy + rad(8),
                    cx + rad(8),
                    cy,
                    color,
                );
            }
            MusicIc::Pause => {
                let bw = rad(3).max(2) as u16;
                self.fill_round(
                    rect((cx - rad(6)) as u16, (cy - rad(8)) as u16, bw, (rad(8) * 2) as u16),
                    rad(1) as u16,
                    color,
                );
                self.fill_round(
                    rect((cx + rad(3)) as u16, (cy - rad(8)) as u16, bw, (rad(8) * 2) as u16),
                    rad(1) as u16,
                    color,
                );
            }
            MusicIc::Prev => {
                self.fill(
                    rect(
                        (cx - rad(10)) as u16,
                        (cy - rad(8)) as u16,
                        rad(2).max(1) as u16,
                        (rad(8) * 2) as u16,
                    ),
                    color,
                );
                self.triangle(
                    cx + rad(8),
                    cy - rad(8),
                    cx + rad(8),
                    cy + rad(8),
                    cx - rad(6),
                    cy,
                    color,
                );
            }
            MusicIc::Next => {
                self.triangle(
                    cx - rad(8),
                    cy - rad(8),
                    cx - rad(8),
                    cy + rad(8),
                    cx + rad(6),
                    cy,
                    color,
                );
                self.fill(
                    rect(
                        (cx + rad(8)) as u16,
                        (cy - rad(8)) as u16,
                        rad(2).max(1) as u16,
                        (rad(8) * 2) as u16,
                    ),
                    color,
                );
            }
            MusicIc::Shuffle => {
                self.line(px(3), py(7), px(21), py(17), th, color);
                self.line(px(3), py(17), px(21), py(7), th, color);
                self.triangle(px(21), py(17), px(15), py(17), px(19), py(12), color);
                self.triangle(px(21), py(7), px(15), py(7), px(19), py(12), color);
            }
            MusicIc::Repeat | MusicIc::RepeatOne => {
                self.ring(cx, cy, rad(8), th, color);
                self.triangle(px(17), py(2), px(22), py(5), px(17), py(9), color);
                if matches!(icon, MusicIc::RepeatOne) {
                    self.text(
                        rect(
                            (cx - rad(5)) as u16,
                            (cy - rad(7)) as u16,
                            (rad(10) * 2) as u16,
                            rad(14) as u16,
                        ),
                        "1",
                        color,
                        1,
                        true,
                        MusicAlign::Center,
                    );
                }
            }
            MusicIc::Lyrics => {
                self.stroke_round(
                    rect(px(3) as u16, py(4) as u16, (px(21) - px(3)) as u16, (py(17) - py(4)) as u16),
                    rad(4) as u16,
                    th as u16,
                    color,
                );
                self.fill(
                    rect(px(7) as u16, py(8) as u16, (px(17) - px(7)) as u16, th.max(1) as u16),
                    color,
                );
                self.fill(
                    rect(px(7) as u16, py(12) as u16, (px(14) - px(7)) as u16, th.max(1) as u16),
                    color,
                );
                self.triangle(px(8), py(16), px(14), py(16), px(8), py(21), color);
            }
            MusicIc::Queue => {
                self.fill(
                    rect(px(3) as u16, py(6) as u16, (px(15) - px(3)) as u16, th.max(1) as u16),
                    color,
                );
                self.fill(
                    rect(px(3) as u16, py(11) as u16, (px(15) - px(3)) as u16, th.max(1) as u16),
                    color,
                );
                self.fill(
                    rect(px(3) as u16, py(16) as u16, (px(15) - px(3)) as u16, th.max(1) as u16),
                    color,
                );
                self.triangle(px(17), py(6), px(17), py(15), px(22), py(10), color);
            }
            MusicIc::Sparkle => {
                let rr = rad(9);
                self.triangle(cx, cy - rr, cx - rad(3), cy, cx + rad(3), cy, color);
                self.triangle(cx, cy + rr, cx - rad(3), cy, cx + rad(3), cy, color);
                self.triangle(cx - rr, cy, cx, cy - rad(3), cx, cy + rad(3), color);
                self.triangle(cx + rr, cy, cx, cy - rad(3), cx, cy + rad(3), color);
            }
            MusicIc::Clock => {
                self.ring(cx, cy, rad(9), th.max(2), color);
                self.line(cx, cy, cx, cy - rad(5), th, color);
                self.line(cx, cy, cx + rad(4), cy, th, color);
            }
            MusicIc::Device => {
                self.stroke_round(
                    rect(px(3) as u16, py(6) as u16, (px(21) - px(3)) as u16, (py(18) - py(6)) as u16),
                    rad(4) as u16,
                    th as u16,
                    color,
                );
                self.circle(px(9), py(12), rad(2), color);
                self.circle(px(15), py(12), rad(2), color);
            }
            MusicIc::Grid => {
                let s = rad(7).max(3) as u16;
                self.fill_round(
                    rect(px(4) as u16, py(4) as u16, s, s),
                    rad(1) as u16,
                    color,
                );
                self.fill_round(
                    rect(px(14) as u16, py(4) as u16, s, s),
                    rad(1) as u16,
                    color,
                );
                self.fill_round(
                    rect(px(4) as u16, py(14) as u16, s, s),
                    rad(1) as u16,
                    color,
                );
                self.fill_round(
                    rect(px(14) as u16, py(14) as u16, s, s),
                    rad(1) as u16,
                    color,
                );
            }
            MusicIc::List => {
                let mut k = 0i32;
                while k < 3 {
                    let yy = py(6 + k * 6);
                    self.circle(px(4), yy + th / 2, th.max(1), color);
                    self.line(px(8), yy, px(21), yy, th, color);
                    k += 1;
                }
            }
            MusicIc::Funnel => {
                let ft = th.max(2) as u16;
                self.line(px(4), py(5), px(20), py(5), th.max(2), color);
                self.line(px(8), py(10), px(16), py(10), th.max(2), color);
                self.line(px(11), py(15), px(13), py(15), th.max(2), color);
                self.fill(
                    rect(px(12) as u16, py(15) as u16, ft, (py(21) - py(15)) as u16),
                    color,
                );
            }
            MusicIc::Forward => {
                self.triangle(
                    cx - rad(8),
                    cy - rad(8),
                    cx - rad(8),
                    cy + rad(8),
                    cx + rad(6),
                    cy,
                    color,
                );
                self.fill(
                    rect(
                        (cx + rad(8)) as u16,
                        (cy - rad(8)) as u16,
                        rad(2).max(1) as u16,
                        (rad(8) * 2) as u16,
                    ),
                    color,
                );
            }
            MusicIc::DesktopLyrics => {
                // 桌面歌词开关：小屏幕轮廓 + 两行歌词线 + 底座。
                self.stroke_round(
                    rect(px(2) as u16, py(3) as u16, (px(22) - px(2)) as u16, (py(17) - py(3)) as u16),
                    rad(4) as u16,
                    th as u16,
                    color,
                );
                self.fill(
                    rect(px(7) as u16, py(8) as u16, (px(17) - px(7)) as u16, th.max(1) as u16),
                    color,
                );
                self.fill(
                    rect(px(9) as u16, py(12) as u16, (px(15) - px(9)) as u16, th.max(1) as u16),
                    color,
                );
                self.line(px(12), py(17), px(12), py(21), th, color);
                self.line(px(8), py(21), px(16), py(21), th, color);
            }
            MusicIc::MiniPlayer => {
                // 恢复/画中画：外框 + 右下角实心小窗。
                self.stroke_round(
                    rect(px(3) as u16, py(5) as u16, (px(21) - px(3)) as u16, (py(19) - py(5)) as u16),
                    rad(4) as u16,
                    th as u16,
                    color,
                );
                self.fill(
                    rect(px(12) as u16, py(11) as u16, (px(19) - px(12)) as u16, (py(17) - py(11)) as u16),
                    color,
                );
            }
            _ => {}
        }
    }
}

#[cfg(feature = "music")]
impl<T: PixelTarget> aui_music::MusicDraw for MusicCanvas<'_, '_, T> {
    fn fill(&mut self, r: Rect, color: u32) {
        let clip = self.clip;
        let sc = self.scissor;
        let mut s = ScissorTarget { inner: &mut *self.t, sc };
        match clip {
            Some((c, rad)) => {
                let mut t = RoundClip::new(&mut s, c, norm_rad(c, rad));
                music_fill(&mut t, r, color);
            }
            None => music_fill(&mut s, r, color),
        }
    }

    fn fill_round(&mut self, r: Rect, radius: u16, color: u32) {
        let clip = self.clip;
        let sc = self.scissor;
        let mut s = ScissorTarget { inner: &mut *self.t, sc };
        match clip {
            Some((c, rad)) => {
                let mut t = RoundClip::new(&mut s, c, norm_rad(c, rad));
                music_fill_round(&mut t, r, radius, color);
            }
            None => music_fill_round(&mut s, r, radius, color),
        }
    }

    fn stroke_round(&mut self, r: Rect, radius: u16, thickness: u16, color: u32) {
        let blend = (color >> 24) != 0xFF;
        let clip = self.clip;
        let sc = self.scissor;
        let mut s = ScissorTarget { inner: &mut *self.t, sc };
        match clip {
            Some((c, rad)) => {
                let mut t = RoundClip::new(&mut s, c, norm_rad(c, rad));
                stroke_round(&mut t, r, radius, thickness, color, blend);
            }
            None => stroke_round(&mut s, r, radius, thickness, color, blend),
        }
    }

    fn circle(&mut self, cx: i32, cy: i32, r: i32, color: u32) {
        let clip = self.clip;
        let sc = self.scissor;
        let mut s = ScissorTarget { inner: &mut *self.t, sc };
        if cx < 0 || cy < 0 || r < 0 || (color >> 24) != 0xFF {
            music_circle_alpha(&mut s, clip, cx, cy, r, color);
            return;
        }
        match clip {
            Some((c, rad)) => {
                let mut t = RoundClip::new(&mut s, c, norm_rad(c, rad));
                fill_circle(&mut t, cx as u16, cy as u16, r as u16, color);
            }
            None => fill_circle(&mut s, cx as u16, cy as u16, r as u16, color),
        }
    }

    fn ring(&mut self, cx: i32, cy: i32, r: i32, thickness: i32, color: u32) {
        let clip = self.clip;
        let sc = self.scissor;
        let mut s = ScissorTarget { inner: &mut *self.t, sc };
        if cx < 0 || cy < 0 || r <= 0 || thickness <= 0 || (color >> 24) != 0xFF {
            music_circle_alpha(&mut s, clip, cx, cy, r, color);
            return;
        }
        match clip {
            Some((c, rad)) => {
                let mut t = RoundClip::new(&mut s, c, norm_rad(c, rad));
                stroke_circle(
                    &mut t,
                    cx as u16,
                    cy as u16,
                    r as u16,
                    thickness as u16,
                    color,
                );
            }
            None => stroke_circle(
                &mut s,
                cx as u16,
                cy as u16,
                r as u16,
                thickness as u16,
                color,
            ),
        }
    }

    fn triangle(&mut self, ax: i32, ay: i32, bx: i32, by: i32, cx: i32, cy: i32, color: u32) {
        let clip = self.clip;
        let sc = self.scissor;
        let mut s = ScissorTarget { inner: &mut *self.t, sc };
        music_triangle(&mut s, clip, ax, ay, bx, by, cx, cy, color);
    }

    fn line(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, thickness: i32, color: u32) {
        let clip = self.clip;
        let sc = self.scissor;
        let mut s = ScissorTarget { inner: &mut *self.t, sc };
        music_line(&mut s, clip, x0, y0, x1, y1, thickness, color);
    }

    fn text(
        &mut self,
        r: Rect,
        s: &str,
        color: u32,
        scale: u16,
        bold: bool,
        align: aui_music::TextAlign,
    ) {
        let clip = self.clip;
        let sc = self.scissor;
        let mut sk = ScissorTarget { inner: &mut *self.t, sc };
        match clip {
            Some((c, rad)) => {
                let mut t = RoundClip::new(&mut sk, c, norm_rad(c, rad));
                music_text(&mut t, r, s, color, scale, bold, align);
            }
            None => music_text(&mut sk, r, s, color, scale, bold, align),
        }
    }

    fn text_width(&self, s: &str, scale: u16, bold: bool) -> u16 {
        let weight = if bold {
            FontWeight::SemiBold
        } else {
            FontWeight::Regular
        };
        text_w_weight(s, scale, weight)
    }

    fn icon(&mut self, r: Rect, icon: aui_music::MusicIcon, color: u32) {
        let mapped = match icon {
            MusicIc::Search => Some(Icon::Search),
            MusicIc::Back => Some(Icon::Back),
            MusicIc::Gear => Some(Icon::Gear),
            MusicIc::Music => Some(Icon::Music),
            MusicIc::Folder => Some(Icon::Folder),
            MusicIc::Plus => Some(Icon::Plus),
            MusicIc::Check => Some(Icon::Check),
            MusicIc::Close => Some(Icon::CloseGlyph),
            _ => None,
        };
        if let Some(ic) = mapped {
            let clip = self.clip;
            let sc = self.scissor;
            let mut sk = ScissorTarget { inner: &mut *self.t, sc };
            match clip {
                Some((c, rad)) => {
                    let mut t = RoundClip::new(&mut sk, c, norm_rad(c, rad));
                    draw_icon(&mut t, r, ic, color, false);
                }
                None => draw_icon(&mut sk, r, ic, color, false),
            }
            return;
        }
        {
            let clip = self.clip;
            let sc = self.scissor;
            let mut sk = ScissorTarget { inner: &mut *self.t, sc };
            match clip {
                Some((c, rad)) => {
                    let mut t = RoundClip::new(&mut sk, c, norm_rad(c, rad));
                    if draw_music_icon_aa(&mut t, r, icon, color) {
                        return;
                    }
                }
                None => {
                    if draw_music_icon_aa(&mut sk, r, icon, color) {
                        return;
                    }
                }
            }
        }
        self.icon_custom(r, icon, color);
    }

    fn set_clip(&mut self, clip: Rect) {
        self.clip = Some((clip, 0));
    }

    fn set_clip_round(&mut self, clip: Rect, radius: u16) {
        self.clip = Some((clip, radius));
    }

    fn clear_clip(&mut self) {
        self.clip = None;
    }

    fn clickable(&mut self, r: Rect) {
        let mut vis = r;
        if let Some((c, _)) = self.clip {
            match music_intersect(vis, c) {
                Some(v) => vis = v,
                None => return,
            }
        }
        if let Some(sc) = self.scissor {
            match music_intersect(vis, sc) {
                Some(v) => vis = v,
                None => return,
            }
        }
        if self.overlay {
            self.d.note_overlay_clickable(vis);
        } else {
            self.d.note_window_clickable(App::Music, vis);
        }
    }

    fn set_scissor(&mut self, scissor: Rect) {
        self.scissor = Some(scissor);
    }

    fn clear_scissor(&mut self) {
        self.scissor = None;
    }
}

#[cfg(feature = "music")]
fn paint_music<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let c = d.content_rect(App::Music);
    let mut canvas = MusicCanvas {
        d,
        t,
        clip: None,
        scissor: None,
        overlay: false,
    };
    // 指针落在音乐桌面覆盖层上时，底层音乐窗口不再响应悬停（覆盖层持有命中）。
    let ptr = if d.music_overlay_at(d.ptr.0, d.ptr.1) {
        None
    } else {
        Some(d.ptr)
    };
    aui_music::paint(&mut canvas, &d.music, c, ptr);
}

/// 桌面覆盖层：最小化迷你播放器卡片 + 桌面歌词悬浮条（绘制在所有窗口之上、任务栏/Dock 之下）。
#[cfg(feature = "music")]
fn paint_music_overlays<T: PixelTarget>(d: &Desktop, t: &mut T) {
    if d.music_mini_visible() {
        let area = d.music_mini_rect();
        let mut canvas = MusicCanvas {
            d,
            t: &mut *t,
            clip: None,
            scissor: None,
            overlay: true,
        };
        aui_music::paint_mini_player(&mut canvas, &d.music, area, Some(d.ptr));
    }
    if d.music_desktop_lyrics_visible() {
        let area = d.music_desktop_lyrics_rect();
        let mut canvas = MusicCanvas {
            d,
            t: &mut *t,
            clip: None,
            scissor: None,
            overlay: true,
        };
        aui_music::paint_desktop_lyrics(&mut canvas, &d.music, area, Some(d.ptr));
    }
}

#[cfg(not(feature = "music"))]
fn paint_music_overlays<T: PixelTarget>(_d: &Desktop, _t: &mut T) {}

#[cfg(not(feature = "music"))]
fn paint_music<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let c = d.content_rect(App::Music);
    fill_rect(t, c, C_BG2);
}

// ---------------------------------------------------------------------------
// 安全中心（ADR-872）：独立 crate `aui-security` 的绘制适配器
// ---------------------------------------------------------------------------

#[cfg(feature = "security")]
fn security_icon_mapped(ic: aui_security::SecurityIcon) -> Icon {
    match ic {
        aui_security::SecurityIcon::Shield => Icon::Shield,
        aui_security::SecurityIcon::Search => Icon::Search,
        aui_security::SecurityIcon::Activity => Icon::Activity,
        aui_security::SecurityIcon::Refresh => Icon::Refresh,
        aui_security::SecurityIcon::FileText => Icon::FileText,
        aui_security::SecurityIcon::Gear => Icon::Gear,
        aui_security::SecurityIcon::Folder => Icon::Folder,
        aui_security::SecurityIcon::Trash => Icon::Trash,
        aui_security::SecurityIcon::Check => Icon::Check,
        aui_security::SecurityIcon::Info => Icon::Info,
    }
}

#[cfg(feature = "security")]
fn security_intersect(a: Rect, b: Rect) -> Option<Rect> {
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

#[cfg(feature = "security")]
fn security_fill<T: PixelTarget>(t: &mut T, r: Rect, color: u32) {
    let a = color >> 24;
    if a == 0 || r.w.0 == 0 || r.h.0 == 0 {
        return;
    }
    if a == 255 {
        fill_rect(t, r, color);
    } else {
        blend_rect(t, r, color);
    }
}

#[cfg(feature = "security")]
fn security_fill_round<T: PixelTarget>(t: &mut T, r: Rect, rad: u16, color: u32) {
    let a = color >> 24;
    if a == 0 || r.w.0 == 0 || r.h.0 == 0 {
        return;
    }
    if a == 255 {
        fill_round(t, r, rad, color);
    } else {
        blend_round(t, r, rad, color);
    }
}

#[cfg(feature = "security")]
#[allow(clippy::too_many_arguments)]
fn security_text<T: PixelTarget>(
    t: &mut T,
    r: Rect,
    s: &str,
    color: u32,
    scale: u16,
    bold: bool,
    align: aui_security::TextAlign,
) {
    if s.is_empty() || r.w.0 == 0 || r.h.0 == 0 {
        return;
    }
    let weight = if bold {
        FontWeight::SemiBold
    } else {
        FontWeight::Regular
    };
    let tw = text_w_weight(s, scale, weight);
    let x = match align {
        aui_security::TextAlign::Left => r.origin.x.0,
        aui_security::TextAlign::Center => r
            .origin
            .x
            .0
            .saturating_add(r.w.0.saturating_sub(tw) / 2),
        aui_security::TextAlign::Right => r
            .origin
            .x
            .0
            .saturating_add(r.w.0.saturating_sub(tw)),
    };
    // 按 scale 放大后的墨迹包围盒垂直居中；`text_vcenter_y` 只按 1× 字形量墨迹，
    // scale=2 的大标题会被放到偏下约 9px，压住下方 16px 副标题（r36 实拍）。
    let y = if scale > 1 {
        if let Some((it, ib)) = text_ink_bounds(s) {
            let sc = scale as u32;
            let ink_top = it as u32 * sc;
            let ink_h = ((ib as u32) - (it as u32) + 1) * sc;
            let centered = r.origin.y.0 as u32 + (r.h.0 as u32).saturating_sub(ink_h) / 2;
            centered.saturating_sub(ink_top).min(u16::MAX as u32) as u16
        } else {
            r.origin
                .y
                .0
                .saturating_add(r.h.0.saturating_sub(16u16.saturating_mul(scale)) / 2)
        }
    } else {
        text_vcenter_y(r.origin.y.0, r.h.0, s)
    };
    let max_x = r.origin.x.0.saturating_add(r.w.0);
    draw_text_clipped_weight(t, x, y, s, color, scale, Some(max_x), weight);
}

#[cfg(feature = "security")]
struct SecurityCanvas<'a, 't, T: PixelTarget> {
    d: &'a Desktop,
    t: &'t mut T,
    clip: Option<Rect>,
}

#[cfg(feature = "security")]
impl<T: PixelTarget> aui_security::SecurityDraw for SecurityCanvas<'_, '_, T> {
    fn fill(&mut self, r: Rect, color: u32) {
        let c = self.clip;
        if let Some(clip) = c {
            let mut t = RoundClip::new(&mut *self.t, clip, 0);
            security_fill(&mut t, r, color);
        } else {
            security_fill(&mut *self.t, r, color);
        }
    }

    fn fill_round(&mut self, r: Rect, radius: u16, color: u32) {
        let c = self.clip;
        if let Some(clip) = c {
            let mut t = RoundClip::new(&mut *self.t, clip, 0);
            security_fill_round(&mut t, r, radius, color);
        } else {
            security_fill_round(&mut *self.t, r, radius, color);
        }
    }

    fn stroke_round(&mut self, r: Rect, radius: u16, thickness: u16, color: u32) {
        let blend = (color >> 24) != 0xFF;
        let c = self.clip;
        if let Some(clip) = c {
            let mut t = RoundClip::new(&mut *self.t, clip, 0);
            stroke_round(&mut t, r, radius, thickness, color, blend);
        } else {
            stroke_round(&mut *self.t, r, radius, thickness, color, blend);
        }
    }

    fn text(
        &mut self,
        r: Rect,
        s: &str,
        color: u32,
        scale: u16,
        bold: bool,
        align: aui_security::TextAlign,
    ) {
        let c = self.clip;
        if let Some(clip) = c {
            let mut t = RoundClip::new(&mut *self.t, clip, 0);
            security_text(&mut t, r, s, color, scale, bold, align);
        } else {
            security_text(&mut *self.t, r, s, color, scale, bold, align);
        }
    }

    fn text_width(&self, s: &str, scale: u16, bold: bool) -> u16 {
        let weight = if bold {
            FontWeight::SemiBold
        } else {
            FontWeight::Regular
        };
        text_w_weight(s, scale, weight)
    }

    fn icon(&mut self, r: Rect, icon: aui_security::SecurityIcon, color: u32) {
        let ic = security_icon_mapped(icon);
        let c = self.clip;
        if let Some(clip) = c {
            let mut t = RoundClip::new(&mut *self.t, clip, 0);
            draw_icon(&mut t, r, ic, color, false);
        } else {
            draw_icon(&mut *self.t, r, ic, color, false);
        }
    }

    fn set_clip(&mut self, clip: Rect) {
        self.clip = Some(clip);
    }

    fn clear_clip(&mut self) {
        self.clip = None;
    }

    fn clickable(&mut self, r: Rect) {
        let vis = match self.clip {
            Some(c) => security_intersect(r, c),
            None => Some(r),
        };
        if let Some(r) = vis {
            self.d.note_window_clickable(App::Security, r);
        }
    }
}

#[cfg(feature = "security")]
fn paint_security<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let c = d.content_rect(App::Security);
    let mut canvas = SecurityCanvas {
        d,
        t,
        clip: None,
    };
    aui_security::paint(&d.security, &mut canvas, c, Some(d.ptr));
}

#[cfg(not(feature = "security"))]
fn paint_security<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let c = d.content_rect(App::Security);
    fill_rect(t, c, C_BG2);
}

// ---------------------------------------------------------------------------
// 编辑器
// ---------------------------------------------------------------------------

// ---- 编辑器（IntelliJ IDEA 新 UI 浅色主题，2026-12-24） ----

/// IntelliJ Light（去边框版）：中浅灰窗口底 / 纯白圆角卡片，用背景而非描边区分模块。
const ED_FRAME: u32 = rgb(0xE9_EB_EF);
const ED_ISLAND: u32 = rgb(0xFF_FF_FF);
const ED_ELEV: u32 = rgb(0xF1_F4_F8);
const ED_POPUP: u32 = rgb(0xFF_FF_FF);
const ED_BORDER: u32 = rgb(0xE4_E7_EC);
const ED_BORDER_STRONG: u32 = rgb(0xD0_D5_DE);
const ED_FG_STRONG: u32 = rgb(0x1F_23_28);
const ED_FG: u32 = rgb(0x2B_2F_36);
const ED_FG2: u32 = rgb(0x4B_55_63);
// ADR-846（Apple HIG）：浅色编辑器弱文本在白 / F7F8FA / E9EBEF 上均 ≥ 4.5:1，保留三级层级。
const ED_FG_MUTED: u32 = rgb(0x52_5B_68);
const ED_FG_SUBTLE: u32 = rgb(0x60_68_75);
const ED_GUTTER: u32 = rgb(0x60_69_75);
const ED_TEXT: u32 = rgb(0x1F_23_28);
const ED_CARET: u32 = rgb(0x1E_1F_22);
const ED_ACTIVE_LINE: u32 = rgb(0xF6_F8_FB);
const ED_GUIDE_LINE: u32 = rgb(0xEC_EF_F4);
const ED_SEL: u32 = 0x66_99_C2_F7;
const ED_MATCH: u32 = 0x88_FF_E0_82;
const ED_MATCH_CUR: u32 = 0xCC_FF_C4_4D;
const ED_TAB_SEL: u32 = rgb(0xE8_F0_FE);
const ED_TAB_BORDER: u32 = rgb(0xC3_D4_F2);
const ED_TOOL_ACTIVE: u32 = rgb(0xD6_E4_FF);
// ADR-846：浅色白底上 #3574F0 只有 4.28:1；压深到 #295FCE（白 5.80 / 选中底 5.06 / 工具高亮 4.53）。
const ED_ACCENT: u32 = rgb(0x29_5F_CE);
const ED_DANGER: u32 = rgb(0xD9_36_46);
/// 顶部菜单栏底色与窗口灰底/左侧活动栏一致（ED_FRAME），不再单独用更浅的 #F2F3F7。
const ED_MENUBAR_BG: u32 = ED_FRAME;
/// 菜单项/顶级按钮悬停底色。
const ED_MENU_HOVER_BG: u32 = rgb(0xE2_E8_F2);
/// 工具窗图标与次要文字色。
const ED_TOOL_ICON: u32 = rgb(0x5F_67_73);
/// TODO 非活动页签悬停层（浅中性面）。
const ED_TODO_SEG_HOVER: u32 = rgb(0xE8_E8_ED);
/// TODO 页签活动胶囊、预览当前 TODO 行高亮与橙色文件图标（对照设计图）。
const ED_TODO_TAB_BG: u32 = rgb(0xEA_F2_FF);
const ED_TODO_HL_LINE: u32 = rgb(0xE8_F1_FF);
const ED_TODO_FILE_ICON: u32 = rgb(0xB8_5C_12);
/// 运行绿色（IntelliJ 新 UI 播放按钮；ADR-846 压深到白底 4.71:1）。
const ED_RUN_GREEN: u32 = rgb(0x37_82_4C);
/// 选中/活动树行浅蓝底。
const ED_TREE_SEL: u32 = rgb(0xE8_F0_FE);
/// 编辑器菜单栏顶行控件配色（三点样式下与浅色菜单栏同一行，使用浅色 IntelliJ 工具条观感）。
const ED_TOP_FG: u32 = rgb(0x1F_23_28);
const ED_TOP_MUTED: u32 = rgb(0x5F_67_73);
/// 深色内嵌 CLI 卡片复用的胶囊色。
const ED_TITLE_PILL: u32 = rgb(0xEE_F0_F4);
const ED_TITLE_PILL_HOVER: u32 = rgb(0xE2_E8_F2);
const ED_TITLE_MUTED: u32 = rgb(0x5F_67_73);
/// 编辑器内嵌 CLI：浅色终端卡片，与独立终端窗口保持同一浅色语义。
const ED_CLI_BG: u32 = rgb(0xFF_FF_FF);
const ED_CLI_HEADER: u32 = rgb(0xF2_F3_F5);
const ED_CLI_FG: u32 = rgb(0x1F_23_28);
const ED_CLI_MUTED: u32 = rgb(0x5F_67_73);
const ED_CLI_ACTIVE: u32 = rgb(0xD6_E4_FF);
const ED_CLI_PROMPT: u32 = rgb(0x2E_7D_4F);
/// 内嵌终端标签页：较小圆角（从旧 Local 胶囊的 10 收到 5）与活动页文字色。
const ED_CLI_TAB_RADIUS: u16 = 5;
const ED_CLI_TAB_FG: u32 = rgb(0x29_5F_CE);

/// 编辑器主题调色板：浅色沿用既有 IntelliJ Light 常量，深色取 IntelliJ New UI Dark 色阶。
#[derive(Clone, Copy)]
struct EdPalette {
    dark: bool,
    frame: u32,
    island: u32,
    elev: u32,
    popup: u32,
    border: u32,
    border_strong: u32,
    fg_strong: u32,
    fg: u32,
    fg2: u32,
    fg_muted: u32,
    fg_subtle: u32,
    gutter: u32,
    text: u32,
    caret: u32,
    active_line: u32,
    guide_line: u32,
    sel: u32,
    match_bg: u32,
    match_cur: u32,
    tab_sel: u32,
    tab_border: u32,
    tool_active: u32,
    accent: u32,
    danger: u32,
    menubar_bg: u32,
    menu_hover_bg: u32,
    tool_icon: u32,
    todo_seg_hover: u32,
    todo_tab_bg: u32,
    todo_hl_line: u32,
    todo_file_icon: u32,
    run_green: u32,
    tree_sel: u32,
    top_fg: u32,
    top_muted: u32,
    title_pill: u32,
    title_pill_hover: u32,
    title_muted: u32,
    cli_bg: u32,
    cli_header: u32,
    cli_fg: u32,
    cli_muted: u32,
    cli_active: u32,
    cli_prompt: u32,
    cli_tab_fg: u32,
    cli_sel_bg: u32,
    cli_sel_tx: u32,
    search_hit: u32,
}

const ED_LIGHT: EdPalette = EdPalette {
    dark: false,
    frame: ED_FRAME,
    island: ED_ISLAND,
    elev: ED_ELEV,
    popup: ED_POPUP,
    border: ED_BORDER,
    border_strong: ED_BORDER_STRONG,
    fg_strong: ED_FG_STRONG,
    fg: ED_FG,
    fg2: ED_FG2,
    fg_muted: ED_FG_MUTED,
    fg_subtle: ED_FG_SUBTLE,
    gutter: ED_GUTTER,
    text: ED_TEXT,
    caret: ED_CARET,
    active_line: ED_ACTIVE_LINE,
    guide_line: ED_GUIDE_LINE,
    sel: ED_SEL,
    match_bg: ED_MATCH,
    match_cur: ED_MATCH_CUR,
    tab_sel: ED_TAB_SEL,
    tab_border: ED_TAB_BORDER,
    tool_active: ED_TOOL_ACTIVE,
    accent: ED_ACCENT,
    danger: ED_DANGER,
    menubar_bg: ED_MENUBAR_BG,
    menu_hover_bg: ED_MENU_HOVER_BG,
    tool_icon: ED_TOOL_ICON,
    todo_seg_hover: ED_TODO_SEG_HOVER,
    todo_tab_bg: ED_TODO_TAB_BG,
    todo_hl_line: ED_TODO_HL_LINE,
    todo_file_icon: ED_TODO_FILE_ICON,
    run_green: ED_RUN_GREEN,
    tree_sel: ED_TREE_SEL,
    top_fg: ED_TOP_FG,
    top_muted: ED_TOP_MUTED,
    title_pill: ED_TITLE_PILL,
    title_pill_hover: ED_TITLE_PILL_HOVER,
    title_muted: ED_TITLE_MUTED,
    cli_bg: ED_CLI_BG,
    cli_header: ED_CLI_HEADER,
    cli_fg: ED_CLI_FG,
    cli_muted: ED_CLI_MUTED,
    cli_active: ED_CLI_ACTIVE,
    cli_prompt: ED_CLI_PROMPT,
    cli_tab_fg: ED_CLI_TAB_FG,
    cli_sel_bg: C_TERM_SEL_BG,
    cli_sel_tx: C_TERM_SEL_TX,
    search_hit: rgb(0xFF_E4_9A),
};

/// VS Code Dark+ 观感：近黑编辑面 #1E1E1E、深色外框 #141414、弹层 #252526，
/// 选中蓝 #094771、焦点蓝 #007FD4（对应 Dark+ 的 editor/sideBar/titleBar/selection/focusBorder）。
const ED_DARK: EdPalette = EdPalette {
    dark: true,
    frame: rgb(0x14_14_14),
    island: rgb(0x1E_1E_1E),
    elev: rgb(0x2A_2D_2E),
    popup: rgb(0x25_25_26),
    border: rgb(0x33_33_33),
    border_strong: rgb(0x4B_4B_4B),
    fg_strong: rgb(0xF3_F3_F3),
    fg: rgb(0xD4_D4_D4),
    fg2: rgb(0xC5_C5_C5),
    fg_muted: rgb(0x9D_9D_9D),
    fg_subtle: rgb(0x85_85_85),
    gutter: rgb(0x85_85_85),
    text: rgb(0xD4_D4_D4),
    caret: rgb(0xAE_AF_AD),
    active_line: rgb(0x28_28_28),
    guide_line: rgb(0x40_40_40),
    sel: 0x99_26_4F_78,
    match_bg: 0x99_51_5C_6A,
    match_cur: 0xCC_A9_5B_18,
    tab_sel: rgb(0x2D_2D_2D),
    tab_border: rgb(0x00_7A_CC),
    tool_active: rgb(0x09_47_71),
    accent: rgb(0x00_7F_D4),
    danger: rgb(0xF4_47_47),
    menubar_bg: rgb(0x18_18_18),
    menu_hover_bg: rgb(0x09_47_71),
    tool_icon: rgb(0xC5_C5_C5),
    todo_seg_hover: rgb(0x2A_2D_2E),
    todo_tab_bg: rgb(0x2D_2D_2D),
    todo_hl_line: rgb(0x2A_2D_2E),
    todo_file_icon: rgb(0xD9_8A_45),
    run_green: rgb(0x89_D1_85),
    tree_sel: rgb(0x09_47_71),
    top_fg: rgb(0xCC_CC_CC),
    top_muted: rgb(0x9D_9D_9D),
    title_pill: rgb(0x25_25_26),
    title_pill_hover: rgb(0x2A_2D_2E),
    title_muted: rgb(0x9D_9D_9D),
    cli_bg: rgb(0x1E_1E_1E),
    cli_header: rgb(0x25_25_26),
    cli_fg: rgb(0xCC_CC_CC),
    cli_muted: rgb(0x8A_8A_8A),
    cli_active: rgb(0x09_47_71),
    cli_prompt: rgb(0x23_D1_8B),
    cli_tab_fg: rgb(0x4F_C1_FF),
    cli_sel_bg: rgb(0x26_4F_78),
    cli_sel_tx: rgb(0xFF_FF_FF),
    search_hit: rgb(0x6E4E16),
};

fn edpal(d: &Desktop) -> EdPalette {
    if d.ed_dark { ED_DARK } else { ED_LIGHT }
}

fn ed_syn_color(kind: u8, pal: EdPalette) -> u32 {
    use aui_editor::highlight::{
        TOK_ANNOTATION, TOK_COMMENT, TOK_DOC, TOK_FUNCTION, TOK_KEYWORD, TOK_NUMBER,
        TOK_PROPERTY, TOK_STRING,
    };
    if pal.dark {
        // VS Code Dark+ 语法色：关键字蓝 #569CD6、字符串橙 #CE9178、注释绿 #6A9955、
        // 数字浅绿 #B5CEA8、函数黄 #DCDCAA、变量/属性浅蓝 #9CDCFE、类型绿 #4EC9B0。
        return match kind {
            TOK_KEYWORD => rgb(0x56_9C_D6),
            TOK_STRING => rgb(0xCE_91_78),
            TOK_COMMENT => rgb(0x6A_99_55),
            TOK_DOC => rgb(0x6A_99_55),
            TOK_NUMBER => rgb(0xB5_CE_A8),
            TOK_FUNCTION => rgb(0xDC_DC_AA),
            TOK_ANNOTATION => rgb(0x4E_C9_B0),
            TOK_PROPERTY => rgb(0x9C_DC_FE),
            _ => pal.text,
        };
    }
    match kind {
        TOK_KEYWORD => rgb(0x00_33_B3),
        TOK_STRING => rgb(0x06_7D_17),
        // ADR-846：原 #8C8C8C / #628A65 / #9E880D 在白底 3.4–3.9:1；保持色相压深到 ≥ 4.5:1。
        TOK_COMMENT => rgb(0x66_70_79),
        TOK_DOC => rgb(0x4D_76_4F),
        TOK_NUMBER => rgb(0x17_50_EB),
        TOK_FUNCTION => rgb(0x00_62_7A),
        TOK_ANNOTATION => rgb(0x7A_68_00),
        TOK_PROPERTY => rgb(0x87_10_94),
        _ => pal.text,
    }
}

fn ed_lang_color(lang: aui_editor::Lang, dark: bool) -> u32 {
    use aui_editor::Lang;
    if dark {
        return match lang {
            Lang::Rust => rgb(0x56_9C_D6),
            Lang::Python => rgb(0x4E_C9_B0),
            Lang::JavaScript => rgb(0xDC_DC_AA),
            Lang::C => rgb(0x56_9C_D6),
            Lang::Json => rgb(0xB5_CE_A8),
            Lang::Shell => rgb(0x4E_C9_B0),
            Lang::Toml => rgb(0x9C_DC_FE),
            Lang::Markdown => rgb(0x6A_99_55),
            Lang::Plain => rgb(0x9D_9D_9D),
        };
    }
    match lang {
        Lang::Rust => rgb(0x00_33_B3),
        Lang::Python => rgb(0x06_7D_17),
        Lang::JavaScript => rgb(0x7A_68_00),
        Lang::C => rgb(0x17_50_EB),
        Lang::Json => rgb(0x06_7D_17),
        Lang::Shell => rgb(0x00_62_7A),
        Lang::Toml => rgb(0x87_10_94),
        Lang::Markdown => rgb(0x44_6F_50),
        Lang::Plain => rgb(0x6A_73_80),
    }
}

/// 绘制、命中和光标共用每个字素簇的起点及实际像素宽度。Tab 展开到下一个
/// 4 列制表位，组合簇只占一列，内部字形仍按字体实际进宽绘制。
fn ed_clusters(s: &str) -> impl Iterator<Item = (usize, &str, u16)> {
    let mut col = 0usize;
    let mut offset = 0;
    aui_editor::graphemes(s).map(move |cluster| {
        let start = offset;
        offset += cluster.len();
        let w = if cluster == "\t" {
            let spaces = 4 - col % 4;
            col += spaces;
            spaces as u16 * text_w(" ", 1).max(1)
        } else {
            col += 1;
            text_w(cluster, 1)
        };
        (start, cluster, w)
    })
}

pub(super) fn ed_hit_offset(line: &str, x: u16) -> usize {
    let mut left = 0u32;
    for (start, _, w) in ed_clusters(line) {
        if u32::from(x) < left + u32::from(w / 2) {
            return start;
        }
        left += u32::from(w);
    }
    line.len()
}

fn ed_visual_w(s: &str) -> u16 {
    ed_visual_x(s, s.len())
}

fn ed_visual_x(s: &str, byte_off: usize) -> u16 {
    ed_clusters(s)
        .take_while(|(start, _, _)| *start < byte_off)
        .fold(0, |x, (_, _, w)| x.saturating_add(w))
}

fn draw_code_span<T: PixelTarget>(
    t: &mut T,
    s: &str,
    mut x: u16,
    y: u16,
    clip_right: u16,
    mut color_at: impl FnMut(usize) -> u32,
) {
    for (start, cluster, w) in ed_clusters(s) {
        if x >= clip_right {
            break;
        }
        if cluster != "\t" {
            draw_text_clipped(t, x, y, cluster, color_at(start), 1, Some(clip_right));
        }
        x = x.saturating_add(w);
    }
}

/// 按语法 token 着色画一整行代码。
#[allow(clippy::too_many_arguments)]
fn draw_code_line<T: PixelTarget>(
    t: &mut T,
    line: &str,
    x: u16,
    y: u16,
    clip_right: u16,
    lang: aui_editor::Lang,
    state: &mut aui_editor::HighlightState,
    toks: &mut [aui_editor::Token; 64],
    pal: EdPalette,
) {
    let mut n = 0usize;
    if lang != aui_editor::Lang::Plain {
        n = aui_editor::highlight::tokenize_line(line, lang, state, toks);
    }
    let mut k = 0usize;
    // 高亮词法边界可能落在组合簇内部，整簇沿用首字节的颜色。
    draw_code_span(t, line, x, y, clip_right, |start| {
        while k < n && usize::from(toks[k].end) <= start {
            k += 1;
        }
        if k < n && usize::from(toks[k].start) <= start {
            ed_syn_color(toks[k].kind, pal)
        } else {
            pal.text
        }
    });
}

fn paint_ed_field<T: PixelTarget>(
    t: &mut T,
    pal: EdPalette,
    r: Rect,
    text: &str,
    placeholder: &str,
    focused: bool,
    show_caret: bool,
) {
    fill_round(t, r, 4, pal.island);
    stroke_round(
        t,
        r,
        4,
        1,
        if focused { pal.accent } else { pal.border_strong },
        false,
    );
    let tx = r.origin.x.0 + 8;
    let ty = r.origin.y.0 + (r.h.0.saturating_sub(16) / 2);
    let clip = r.origin.x.0 + r.w.0.saturating_sub(8);
    if text.is_empty() {
        draw_text_clipped(t, tx, ty, placeholder, pal.fg_subtle, 1, Some(clip));
    } else {
        draw_text_clipped(t, tx, ty, text, pal.fg, 1, Some(clip));
        if focused && show_caret {
            let cx = tx.saturating_add(text_w(text, 1)).saturating_add(1);
            if cx < clip {
                fill_rect(t, rect(cx, r.origin.y.0 + 5, 2, 18), pal.caret);
            }
        }
    }
}

fn paint_ed_toggle<T: PixelTarget>(t: &mut T, d: &Desktop, r: Rect, label: &str, on: bool) {
    let hov = d.hover_is(r);
    if on {
        fill_round(t, r, 4, edpal(d).tool_active);
    } else if hov {
        blend_round(t, r, 4, 0x14_00_00_00);
    }
    let tw = text_w(label, 1);
    draw_text(
        t,
        r.origin.x.0 + r.w.0.saturating_sub(tw) / 2,
        r.origin.y.0 + (r.h.0.saturating_sub(16) / 2),
        label,
        if on { edpal(d).accent } else { edpal(d).fg_muted },
        1,
    );
}

fn paint_ed_icon_btn<T: PixelTarget>(t: &mut T, d: &Desktop, r: Rect, icon: Icon) {
    let hov = d.hover_is(r);
    if hov {
        blend_round(t, r, 4, 0x14_00_00_00);
    }
    draw_icon(
        t,
        rect(r.origin.x.0 + 6, r.origin.y.0 + 6, 12, 12),
        icon,
        if hov { edpal(d).fg_strong } else { edpal(d).fg2 },
        false,
    );
}

fn paint_ed_text_btn<T: PixelTarget>(t: &mut T, d: &Desktop, r: Rect, label: &str) {
    let hov = d.hover_is(r);
    fill_round(t, r, 4, if hov { edpal(d).popup } else { edpal(d).island });
    stroke_round(t, r, 4, 1, edpal(d).border_strong, false);
    let tw = text_w(label, 1);
    draw_text(
        t,
        r.origin.x.0 + r.w.0.saturating_sub(tw) / 2,
        r.origin.y.0 + (r.h.0.saturating_sub(16) / 2),
        label,
        if hov { edpal(d).fg_strong } else { edpal(d).fg },
        1,
    );
}

/// IntelliJ 新 UI 播放按钮：9px 高的实心绿色三角形。
fn draw_play_triangle<T: PixelTarget>(t: &mut T, x: u16, y: u16, color: u32) {
    let mut row = 0u16;
    while row < 9 {
        let w = if row <= 4 { row + 1 } else { 9 - row };
        fill_rect(t, rect(x, y + row, w.max(1), 1), color);
        row += 1;
    }
}

/// 浅色圆角工具窗卡片（纯白底，无描边；窗口灰底负责区分模块）。
fn paint_ide_card<T: PixelTarget>(t: &mut T, pal: EdPalette, r: Rect) {
    fill_round(t, r, 10, pal.island);
}

/// IDE 模块（Project / Maven / Terminal）竖向滚动条：沿用系统滚动条风格设置。
/// 苹果式为无轨道浮动细条（悬停或滚动后短暂显示），系统默认画常显轨道 + 滑块。
fn paint_ed_module_scrollbar<T: PixelTarget>(
    d: &Desktop,
    t: &mut T,
    rail: Rect,
    first: usize,
    total: usize,
    visible: usize,
    dark: bool,
) {
    if rail.w.0 == 0 || rail.h.0 == 0 {
        return;
    }
    let Some(thumb) = crate::editor_scroll_thumb_rect(rail, first, total, visible) else {
        return;
    };
    let classic = d.settings_ui.display.scrollbar_style.min(1) == 1;
    let hit = rect(
        rail.origin.x.0.saturating_sub(4),
        rail.origin.y.0,
        rail.w.0.saturating_add(8),
        rail.h.0,
    );
    let hot = rect_contains(hit, d.ptr.0, d.ptr.1);
    if !(classic || hot || d.scroll_flash_active()) {
        return;
    }
    if classic {
        let track_col = if dark {
            argb(0x1E, 0xFF_FF_FF)
        } else {
            argb(0x14, 0x00_00_00)
        };
        blend_round(
            t,
            rect(
                rail.origin.x.0 + 2,
                rail.origin.y.0,
                8,
                rail.h.0,
            ),
            4,
            track_col,
        );
    }
    let alpha = if classic {
        if dark { 0x66 } else { 0x55 }
    } else if dark {
        0x55
    } else {
        0x30
    };
    let thumb_col = if dark {
        argb(alpha, 0xFF_FF_FF)
    } else {
        argb(alpha, 0x00_00_00)
    };
    blend_round(t, thumb, 2, thumb_col);
}

fn ed_u16_str<'a>(n: u16, buf: &'a mut [u8; 5]) -> &'a str {
    let mut v = n;
    let mut i = buf.len();
    loop {
        i -= 1;
        buf[i] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    core::str::from_utf8(&buf[i..]).unwrap_or("?")
}

fn ed_draw_u16_center<T: PixelTarget>(t: &mut T, cx: u16, y: u16, n: u16, color: u32) {
    let mut buf = [0u8; 5];
    let s = ed_u16_str(n, &mut buf);
    draw_text(t, cx.saturating_sub(text_w(s, 1) / 2), y, s, color, 1);
}

fn ed_draw_u16_right<T: PixelTarget>(t: &mut T, right: u16, y: u16, n: u16, color: u32) {
    let mut buf = [0u8; 5];
    let s = ed_u16_str(n, &mut buf);
    draw_text_right(t, right, y, s, color, 1);
}

/// 左侧活动图标栏（顶部 Project / Structure，底部 Terminal / TODO）。
fn paint_editor_ide_rail<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let rail = d.editor_rail_rect();
    if rail.w.0 == 0 || rail.h.0 < 10 {
        return;
    }
    let icons = [Icon::Folder, Icon::Structure, Icon::Terminal, Icon::TodoList];
    let todo_n = d.editor_todo_count();
    let mut i = 0usize;
    while i < icons.len() {
        let r = d.editor_rail_button_rect(i);
        if r.origin.y.0 < rail.origin.y.0
            || r.origin.y.0 + r.h.0 > rail.origin.y.0 + rail.h.0
        {
            i += 1;
            continue;
        }
        let active = match i {
            0 => d.editor_ide_side_visible() && !d.ed_project_hidden && !d.ed_structure_open,
            1 => d.editor_structure_rect().w.0 > 0,
            2 => d.editor_ide_terminal_visible(),
            3 => d.editor_ide_todo_visible(),
            _ => false,
        };
        let hov = d.hover_is(r);
        if active {
            fill_round(
                t,
                rect(rail.origin.x.0, r.origin.y.0 + 4, 3, 20),
                2,
                edpal(d).accent,
            );
            fill_round(t, r, 6, edpal(d).tree_sel);
        } else if hov {
            blend_round(t, r, 6, 0x14_00_00_00);
        }
        draw_icon(
            t,
            rect(r.origin.x.0 + 6, r.origin.y.0 + 6, 16, 16),
            icons[i],
            if active { edpal(d).accent } else { edpal(d).tool_icon },
            false,
        );
        if i == 3 && todo_n > 0 {
            let n = todo_n.min(99) as u16;
            let bw = if n >= 10 { 18u16 } else { 14u16 };
            let badge = rect(
                r.origin.x.0 + r.w.0.saturating_sub(bw) + 2,
                r.origin.y.0.saturating_sub(1),
                bw,
                14,
            );
            fill_round(t, badge, 7, edpal(d).accent);
            ed_draw_u16_center(t, badge.origin.x.0 + bw / 2, badge.origin.y.0 + 1, n, 0xFFFF_FFFF);
        }
        i += 1;
    }
}

/// 左侧 Project 工具窗：标题 / 可折叠工程根 / 支持展开与折叠的真实目录树。
fn paint_editor_ide_project<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let p = d.editor_project_rect();
    if p.w.0 == 0 || p.h.0 < 40 {
        return;
    }
    paint_ide_card(t, edpal(d), p);
    draw_text(
        t,
        p.origin.x.0 + 12,
        p.origin.y.0 + 9,
        "项目",
        edpal(d).fg_strong,
        1,
    );
    let close = d.editor_project_close_rect();
    let hov_close = d.hover_is(close);
    d.note_window_clickable(App::Editor, close);
    if hov_close {
        fill_round(t, close, 5, edpal(d).elev);
    }
    draw_icon(
        t,
        rect(
            close.origin.x.0 + 5,
            close.origin.y.0 + 5,
            12,
            12,
        ),
        Icon::CloseGlyph,
        if hov_close { edpal(d).fg_strong } else { edpal(d).fg_muted },
        false,
    );
    // 工程根行：展开/折叠箭头 + 文件夹 + `aurora-os`，点击整行切换整棵树。
    let root_row = d.editor_project_root_rect();
    let root_open = !d.ed_tree_root_closed;
    let root_y = p.origin.y.0 + 42;
    if root_row.w.0 > 0 && d.hover_is(root_row) {
        fill_round(t, root_row, 5, edpal(d).elev);
    }
    draw_icon(
        t,
        rect(p.origin.x.0 + 10, root_y + 3, 12, 12),
        if root_open {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        },
        edpal(d).fg_muted,
        false,
    );
    draw_icon(
        t,
        rect(p.origin.x.0 + 24, root_y + 2, 14, 14),
        Icon::Folder,
        edpal(d).accent,
        false,
    );
    draw_text_clipped(
        t,
        p.origin.x.0 + 44,
        root_y + 1,
        "aurora-os",
        edpal(d).fg_strong,
        1,
        Some(p.origin.x.0 + p.w.0.saturating_sub(8)),
    );
    if !root_open {
        return;
    }
    // 目录树：根目录子项按快照槽号递归展平，子目录带可点折叠箭头。
    let list = d.editor_project_list_rect();
    if list.h.0 < 24 {
        return;
    }
    let visible = d.editor_project_visible_rows();
    let (rows, count) = d.editor_project_tree_rows();
    let scroll = (d.ed_tree_scroll as usize).min(d.editor_project_max_scroll());
    let mut shown = 0usize;
    while shown < visible && scroll + shown < count {
        let idx = scroll + shown;
        let info = rows[idx];
        let rr = d.editor_project_row_rect(idx);
        let Some(e) = d.files.tree_entries(info.slot).get(info.entry_idx as usize) else {
            shown += 1;
            continue;
        };
        let is_open = !e.is_dir()
            && e.name() == d.ed_file.name()
            && (info.slot == FileDir::Documents.index()) == d.ed_file.docs;
        if is_open {
            fill_round(t, rr, 5, edpal(d).tree_sel);
        } else if d.hover_is(rr) {
            fill_round(t, rr, 5, edpal(d).elev);
        }
        let indent = (info.depth.saturating_sub(1) as u16) * 14;
        let chev_x = rr.origin.x.0 + 4 + indent;
        let icon_x = rr.origin.x.0 + 20 + indent;
        let text_x = rr.origin.x.0 + 38 + indent;
        if e.is_dir() {
            if info.has_children {
                draw_icon(
                    t,
                    rect(chev_x, rr.origin.y.0 + 6, 12, 12),
                    if info.collapsed {
                        Icon::ChevronRight
                    } else {
                        Icon::ChevronDown
                    },
                    edpal(d).fg_muted,
                    false,
                );
            }
            draw_icon(
                t,
                rect(icon_x, rr.origin.y.0 + 5, 14, 14),
                Icon::Folder,
                edpal(d).accent,
                false,
            );
        } else {
            draw_icon(
                t,
                rect(icon_x, rr.origin.y.0 + 5, 14, 14),
                Icon::FileText,
                ed_lang_color(aui_editor::Lang::from_filename(e.name()), edpal(d).dark),
                false,
            );
        }
        draw_text_clipped(
            t,
            text_x,
            rr.origin.y.0 + 4,
            e.name(),
            if is_open { edpal(d).fg_strong } else { edpal(d).fg2 },
            1,
            Some(rr.origin.x.0 + rr.w.0.saturating_sub(14)),
        );
        shown += 1;
    }
    paint_ed_module_scrollbar(
        d,
        t,
        d.editor_project_scroll_track_rect(),
        scroll,
        count,
        visible,
        false,
    );
}

/// Project 下方堆叠的 Structure 工具窗：扫描当前编辑缓冲的符号并支持点击跳转。
fn paint_editor_ide_structure<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let p = d.editor_structure_rect();
    if p.w.0 == 0 || p.h.0 < 40 {
        return;
    }
    paint_ide_card(t, edpal(d), p);
    draw_text(t, p.origin.x.0 + 12, p.origin.y.0 + 9, "结构", edpal(d).fg_strong, 1);
    let list_top = p.origin.y.0 + 38;
    let mut lines = [0u16; ED_OUTLINE_MAX];
    let count = d.editor_outline_scan(&mut lines);
    let vis = d.editor_structure_visible_rows();
    if count == 0 {
        let msg = "无结构可显示";
        let mw = text_w(msg, 1);
        let mid_y = list_top
            .saturating_add((p.origin.y.0 + p.h.0).saturating_sub(list_top) / 2)
            .saturating_sub(6);
        draw_text(
            t,
            (p.origin.x.0 + p.w.0 / 2).saturating_sub(mw / 2),
            mid_y,
            msg,
            edpal(d).fg_subtle,
            1,
        );
        return;
    }
    let scroll = (d.ed_structure_scroll as usize).min(d.editor_structure_max_scroll());
    let cur_line = d.editor.cursor_line() as u16;
    let mut active: Option<usize> = None;
    let mut i = 0usize;
    while i < count && lines[i] <= cur_line {
        active = Some(i);
        i += 1;
    }
    let mut shown = 0usize;
    while shown < vis && scroll + shown < count {
        let idx = scroll + shown;
        let rr = d.editor_structure_row_rect(idx);
        if rr.w.0 == 0 || rr.h.0 == 0 {
            break;
        }
        let line = d.editor.line(lines[idx] as usize);
        let Some((sym, kind)) = outline_symbol(line) else {
            shown += 1;
            continue;
        };
        let sel = active == Some(idx);
        if sel {
            fill_round(t, rr, 5, edpal(d).tree_sel);
        } else if d.hover_is(rr) {
            fill_round(t, rr, 5, edpal(d).elev);
        }
        let kind_col = if sel { edpal(d).accent } else { edpal(d).fg_muted };
        draw_text(t, rr.origin.x.0 + 8, rr.origin.y.0 + 5, kind, kind_col, 1);
        let sym_x = rr
            .origin
            .x
            .0
            .saturating_add(8 + text_w(kind, 1) + 8);
        draw_text_clipped(
            t,
            sym_x,
            rr.origin.y.0 + 5,
            sym,
            if sel { edpal(d).accent } else { edpal(d).fg_strong },
            1,
            Some(rr.origin.x.0 + rr.w.0.saturating_sub(8)),
        );
        shown += 1;
    }
    let track = rect(
        p.origin.x.0 + p.w.0.saturating_sub(12),
        list_top,
        12,
        p.origin.y.0 + p.h.0 - list_top,
    );
    paint_ed_module_scrollbar(d, t, track, scroll, count, vis, false);
}

/// 右侧 Maven 工具窗（标题 / 小工具按钮行 / Lifecycle 树）。
fn paint_editor_ide_right<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let p = d.editor_right_panel_rect();
    if p.w.0 == 0 || p.h.0 < 80 {
        // 折叠态：编辑岛右上角留一个无边框悬浮恢复按钮，点它重新展开 Maven。
        let restore = d.editor_right_restore_rect();
        if restore.w.0 > 0 {
            d.note_window_clickable(App::Editor, restore);
            let hov = d.hover_is(restore);
            fill_round(
                t,
                restore,
                6,
                if hov { edpal(d).menu_hover_bg } else { edpal(d).island },
            );
            draw_icon(
                t,
                rect(restore.origin.x.0 + 5, restore.origin.y.0 + 5, 12, 12),
                Icon::ChevronLeft,
                edpal(d).accent,
                false,
            );
        }
        return;
    }
    let kind = d.editor_project_kind();
    if kind == crate::ED_PROJECT_NONE {
        return;
    }
    paint_ide_card(t, edpal(d), p);
    let title = d.editor_project_panel_title();
    draw_text(t, p.origin.x.0 + 12, p.origin.y.0 + 9, title, edpal(d).fg_strong, 1);
    let close = d.editor_right_close_rect();
    let hov_close = d.hover_is(close);
    d.note_window_clickable(App::Editor, close);
    if hov_close {
        fill_round(t, close, 5, edpal(d).elev);
    }
    draw_icon(
        t,
        rect(close.origin.x.0 + 5, close.origin.y.0 + 5, 12, 12),
        Icon::CloseGlyph,
        if hov_close { edpal(d).fg_strong } else { edpal(d).fg_muted },
        false,
    );
    // 小工具按钮行：刷新 / 新增 / 折叠 / 展开 / 更多。
    let tools = [Icon::Save, Icon::NewFile, Icon::MinGlyph, Icon::Up, Icon::More];
    let mut ti = 0usize;
    while ti < tools.len() {
        let tx = p.origin.x.0 + 12 + ti as u16 * 26;
        if tx + 16 >= p.origin.x.0 + p.w.0 {
            break;
        }
        draw_icon(
            t,
            rect(tx, p.origin.y.0 + 42, 14, 14),
            tools[ti],
            edpal(d).tool_icon,
            false,
        );
        ti += 1;
    }
    let rows = crate::editor_project_rows(kind);
    let top = p.origin.y.0 + 72;
    let (visible, max_scroll) = d.editor_maven_scroll_range();
    let scroll = (d.ed_maven_scroll as usize).min(max_scroll);
    let mut shown = 0usize;
    while shown < visible && scroll + shown < rows.len() {
        let i = scroll + shown;
        let y = top.saturating_add((shown as u16) * 24);
        let (label, group, opened) = rows[i];
        if group {
            draw_icon(
                t,
                rect(p.origin.x.0 + 10, y + 4, 12, 12),
                if opened {
                    Icon::ChevronDown
                } else {
                    Icon::ChevronRight
                },
                edpal(d).fg_muted,
                false,
            );
            draw_text(t, p.origin.x.0 + 26, y + 3, label, edpal(d).fg, 1);
        } else {
            // 子项左侧一条浅灰树形引导线。
            fill_rect(t, rect(p.origin.x.0 + 15, y, 1, 20), edpal(d).guide_line);
            draw_text(t, p.origin.x.0 + 30, y + 3, label, edpal(d).fg2, 1);
        }
        shown += 1;
    }
    paint_ed_module_scrollbar(
        d,
        t,
        d.editor_maven_scroll_track_rect(),
        scroll,
        rows.len(),
        visible,
        false,
    );
}

/// 底部 Terminal 面板：编辑器自己的深色 CLI 卡片，读写独立 `EditorCli` 状态
/// （不再读系统终端 `TermState`，点击也不会弹系统 Terminal 窗口）。
fn paint_editor_ide_terminal<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let p = d.editor_terminal_rect();
    if p.w.0 == 0 || p.h.0 < 40 {
        return;
    }
    let focused = d.editor_cli_focused();
    fill_round(t, p, 10, edpal(d).cli_bg);
    let head_h = 30u16.min(p.h.0);
    let head = rect(p.origin.x.0, p.origin.y.0, p.w.0, head_h);
    fill_round(t, head, 10, edpal(d).cli_header);
    if head_h > 12 {
        fill_rect(
            t,
            rect(p.origin.x.0, p.origin.y.0 + 10, p.w.0, head_h.saturating_sub(10)),
            edpal(d).cli_header,
        );
    }

    draw_icon(
        t,
        rect(p.origin.x.0 + 12, p.origin.y.0 + 8, 14, 14),
        Icon::Terminal,
        if focused { edpal(d).cli_fg } else { edpal(d).cli_muted },
        false,
    );
    draw_text(
        t,
        p.origin.x.0 + 32,
        p.origin.y.0 + 7,
        "Terminal",
        if focused { edpal(d).cli_fg } else { edpal(d).cli_muted },
        1,
    );
    // 多标签终端：每个 tab 是 20px 高的小圆角（5px）胶囊，含标题与关闭 ×；
    // 末尾「+」追加新 tab。宽度不够时由几何层裁掉放不下的尾部标签。
    let tab_n = d.ed_cli.tab_count();
    let active_tab = d.ed_cli.active_tab();
    let mut ti = 0usize;
    while ti < tab_n {
        let tab = d.editor_terminal_tab_rect(ti);
        if tab.w.0 == 0 {
            break;
        }
        d.note_window_clickable(App::Editor, tab);
        let xr = d.editor_terminal_tab_close_rect(ti);
        let hov_x = xr.w.0 > 0 && d.hover_is(xr);
        let hov_tab = d.hover_is(tab) || hov_x;
        let is_active = ti == active_tab;
        let bg = if is_active {
            edpal(d).cli_active
        } else if hov_tab {
            edpal(d).title_pill_hover
        } else {
            edpal(d).title_pill
        };
        fill_round(t, tab, ED_CLI_TAB_RADIUS, bg);
        let mut tb = [0u8; 12];
        let title = crate::editor_cli_tab_title(ti, &mut tb);
        let clip_r = if xr.w.0 > 0 {
            Some(xr.origin.x.0.saturating_sub(2))
        } else {
            Some(tab.origin.x.0 + tab.w.0.saturating_sub(crate::ED_CLI_TAB_PAD_R))
        };
        draw_text_clipped(
            t,
            tab.origin.x.0 + crate::ED_CLI_TAB_PAD_L,
            tab.origin.y.0 + 2,
            title,
            if is_active {
                edpal(d).cli_tab_fg
            } else if hov_tab {
                edpal(d).cli_fg
            } else {
                edpal(d).title_muted
            },
            1,
            clip_r,
        );
        if xr.w.0 > 0 {
            d.note_window_clickable(App::Editor, xr);
            draw_icon(
                t,
                rect(xr.origin.x.0 + 3, xr.origin.y.0 + 3, 10, 10),
                Icon::CloseGlyph,
                if hov_x {
                    edpal(d).cli_fg
                } else if is_active {
                    edpal(d).cli_tab_fg
                } else {
                    edpal(d).title_muted
                },
                false,
            );
        }
        ti += 1;
    }
    let plus = d.editor_terminal_plus_rect();
    if plus.w.0 > 0 {
        d.note_window_clickable(App::Editor, plus);
        let hov_plus = d.hover_is(plus);
        if hov_plus {
            fill_round(t, plus, ED_CLI_TAB_RADIUS, edpal(d).title_pill_hover);
        }
        let at_max = tab_n >= crate::ED_CLI_TABS;
        draw_icon(
            t,
            rect(plus.origin.x.0 + 4, plus.origin.y.0 + 4, 12, 12),
            Icon::Plus,
            if at_max {
                edpal(d).cli_muted
            } else if hov_plus {
                edpal(d).cli_fg
            } else {
                edpal(d).title_muted
            },
            false,
        );
    }
    let clear = d.editor_terminal_clear_rect();
    let hov_clear = d.hover_is(clear);
    d.note_window_clickable(App::Editor, clear);
    if hov_clear {
        fill_round(t, clear, 5, edpal(d).title_pill_hover);
    }
    let cw = text_w("清屏", 1);
    draw_text(
        t,
        clear.origin.x.0 + clear.w.0.saturating_sub(cw) / 2,
        clear.origin.y.0 + 2,
        "清屏",
        if hov_clear { edpal(d).cli_fg } else { edpal(d).title_muted },
        1,
    );
    let close = d.editor_terminal_close_rect();
    let hov_close = d.hover_is(close);
    d.note_window_clickable(App::Editor, close);
    if hov_close {
        fill_round(t, close, 5, edpal(d).title_pill_hover);
    }
    draw_icon(
        t,
        rect(close.origin.x.0 + 4, close.origin.y.0 + 4, 12, 12),
        Icon::CloseGlyph,
        if hov_close { edpal(d).cli_fg } else { edpal(d).title_muted },
        false,
    );

    let top = p.origin.y.0 + 38;
    let bottom = p.origin.y.0 + p.h.0.saturating_sub(8);
    if bottom <= top {
        return;
    }
    let row_h = 16u16;
    let clip_right = p.origin.x.0 + p.w.0.saturating_sub(16);
    let count = d.ed_cli.count() as usize;
    let hist_rows = d.editor_cli_history_rows();
    let start = d.editor_cli_display_start();
    let mut y = top;
    if count == 0 && hist_rows > 0 {
        draw_text_clipped(
            t,
            p.origin.x.0 + 14,
            y,
            "输入 help 查看命令，Enter 执行",
            edpal(d).cli_muted,
            1,
            Some(clip_right),
        );
        y = y.saturating_add(row_h);
    }
    let mut shown = 0usize;
    let mut i = start;
    while i < count && shown < hist_rows {
        let line = d.ed_cli.line(i);
        let txt_x = p.origin.x.0 + 14;
        if d.ed_cli_sel_all {
            let avail = clip_right.saturating_sub(txt_x);
            let w = text_w(line, 1).min(avail);
            if w > 0 {
                fill_rect(t, rect(txt_x, y, w, 15), edpal(d).cli_sel_bg);
            }
        }
        draw_text_clipped(
            t,
            txt_x,
            y,
            line,
            if d.ed_cli_sel_all {
                edpal(d).cli_sel_tx
            } else {
                edpal(d).cli_fg
            },
            1,
            Some(clip_right),
        );
        y = y.saturating_add(row_h);
        shown += 1;
        i += 1;
    }
    if y + 16 <= bottom + 2 {
        let mut pb = [0u8; crate::apps::TERM_PROMPT_MAX];
        let pl = d.ed_cli.prompt(&mut pb);
        let prompt = core::str::from_utf8(&pb[..pl]).unwrap_or("");
        let txt_x = p.origin.x.0 + 14;
        let input = d.ed_cli.input_text();
        if d.ed_cli_sel_all {
            let avail = clip_right.saturating_sub(txt_x);
            let w = (text_w(prompt, 1) + text_w(input, 1)).min(avail);
            if w > 0 {
                fill_rect(t, rect(txt_x, y, w, 15), edpal(d).cli_sel_bg);
            }
        }
        draw_text_clipped(
            t,
            txt_x,
            y,
            prompt,
            if d.ed_cli_sel_all {
                edpal(d).cli_sel_tx
            } else {
                edpal(d).cli_prompt
            },
            1,
            Some(clip_right),
        );
        let px = p.origin.x.0 + 14 + text_w(prompt, 1);
        if px < clip_right {
            draw_text_clipped(
                t,
                px,
                y,
                input,
                if d.ed_cli_sel_all {
                    edpal(d).cli_sel_tx
                } else {
                    edpal(d).cli_fg
                },
                1,
                Some(clip_right),
            );
            let cx = px + text_w(input, 1);
            if focused && !d.ed_cli_sel_all && cx < clip_right {
                fill_rect(t, rect(cx, y, 1, 15), edpal(d).cli_fg);
            }
        }
    }
    paint_ed_module_scrollbar(
        d,
        t,
        d.editor_cli_scroll_track_rect(),
        start,
        count,
        hist_rows,
        edpal(d).dark,
    );
}

/// 工具窗分隔条热区指示：悬停或拖动时在缝隙中央画 3px 强调蓝细条。
fn paint_editor_ide_splitters<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let ptr = d.ptr;
    let hover_editor = d.top_app_at(ptr.0, ptr.1) == Some(App::Editor);
    let mut bar = |r: Rect, vertical: bool, active: bool, hot_rect: bool| {
        if r.w.0 == 0 || r.h.0 == 0 || !(active || hot_rect) {
            return;
        }
        if vertical {
            let x = r.origin.x.0 + (r.w.0 / 2).saturating_sub(1);
            fill_round(
                t,
                rect(x, r.origin.y.0 + 2, 3, r.h.0.saturating_sub(4)),
                1,
                edpal(d).accent,
            );
        } else {
            let y = r.origin.y.0 + (r.h.0 / 2).saturating_sub(1);
            fill_round(
                t,
                rect(r.origin.x.0 + 2, y, r.w.0.saturating_sub(4), 3),
                1,
                edpal(d).accent,
            );
        }
    };
    let ps = d.editor_project_splitter_rect();
    bar(
        ps,
        true,
        d.ed_split == ED_SPLIT_PROJECT,
        hover_editor && d.ed_split == ED_SPLIT_NONE && rect_contains(ps, ptr.0, ptr.1),
    );
    let rs = d.editor_right_splitter_rect();
    bar(
        rs,
        true,
        d.ed_split == ED_SPLIT_RIGHT,
        hover_editor && d.ed_split == ED_SPLIT_NONE && rect_contains(rs, ptr.0, ptr.1),
    );
    let ts = d.editor_terminal_splitter_rect();
    bar(
        ts,
        false,
        d.ed_split == ED_SPLIT_TERM,
        hover_editor && d.ed_split == ED_SPLIT_NONE && rect_contains(ts, ptr.0, ptr.1),
    );
    let ds = d.editor_todo_splitter_rect();
    bar(
        ds,
        true,
        d.ed_split == ED_SPLIT_TODO,
        hover_editor && d.ed_split == ED_SPLIT_NONE && rect_contains(ds, ptr.0, ptr.1),
    );
}

fn paint_editor<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let c = d.content_rect(App::Editor);
    fill_rect(t, c, edpal(d).frame);
    // IntelliJ 新 UI 多窗格：左侧活动栏 + Project 白卡片 / 右侧 Maven 白卡片 / 底部 Terminal 面板。
    paint_editor_ide_rail(d, t);
    paint_editor_ide_project(d, t);
    paint_editor_ide_structure(d, t);
    paint_editor_ide_right(d, t);
    paint_editor_ide_terminal(d, t);
    paint_editor_ide_todo(d, t);
    paint_editor_ide_splitters(d, t);

    // ---- 顶部菜单栏（30px：文件 / 编辑 / 选择 / 查看 / 转到 / 运行 / 终端 / 帮助）----
    let mb = d.editor_menubar_rect();
    fill_rect(t, mb, edpal(d).menubar_bg);
    let mut mi = 0usize;
    while mi < ED_MENU_COUNT {
        let br = d.editor_menu_button_rect(mi);
        let open = d.ed_menu_open == mi as i8;
        let hovered = rect_contains(br, d.ptr.0, d.ptr.1);
        if open || (d.ed_menu_open < 0 && hovered) {
            fill_round(t, br, 5, edpal(d).menu_hover_bg);
        }
        draw_text(
            t,
            br.origin.x.0.saturating_add(ED_MENU_BTN_TEXT_PAD),
            text_vcenter_y(br.origin.y.0, br.h.0, ED_MENU_LABELS[mi]),
            ED_MENU_LABELS[mi],
            if open || hovered {
                edpal(d).fg_strong
            } else {
                edpal(d).fg
            },
            1,
        );
        mi += 1;
    }
    // 顶行右侧工具控件（项目胶囊 / 文件名 / 运行 / 搜索 / 设置）与菜单项同一行；
    // 窗口三点由后置 caption 层画在同一行最左端。
    paint_editor_topbar_controls(d, t, d.focused_app() == Some(App::Editor));

    // ---- 主编辑岛（白色 10px 圆角卡片，细描边）与活动标签 pill ----
    let isl = d.editor_island_rect();
    paint_ide_card(t, edpal(d), isl);
    let tabs = d.editor_tabs_rect();
    if tabs.w.0 > 12 && tabs.h.0 > 4 {
        let tab = d.editor_tab_rect();
        fill_round(t, tab, 6, edpal(d).tab_sel);
        stroke_round(t, tab, 6, 1, edpal(d).tab_border, false);
        if tab.w.0 > 30 {
            let mut tx = tab.origin.x.0 + 26;
            if d.ed_tab_pinned {
                draw_icon(
                    t,
                    rect(tab.origin.x.0 + 8, tab.origin.y.0 + 8, 12, 12),
                    Icon::Pin,
                    edpal(d).accent,
                    false,
                );
                tx = tab.origin.x.0 + 26;
            } else {
                draw_icon(
                    t,
                    rect(tab.origin.x.0 + 8, tab.origin.y.0 + 7, 14, 14),
                    Icon::FileText,
                    ed_lang_color(d.ed_lang, edpal(d).dark),
                    false,
                );
            }
            let close = d.editor_tab_close_rect();
            let reserve = if d.ed_tab_pinned {
                22
            } else {
                26
            };
            draw_text_clipped(
                t,
                tx,
                tab.origin.y.0 + (ED_TAB_H.saturating_sub(16) / 2),
                d.ed_file.name(),
                edpal(d).fg_strong,
                1,
                Some(tab.origin.x.0 + tab.w.0.saturating_sub(reserve)),
            );
            if d.editor.is_dirty() {
                fill_circle(
                    t,
                    tab.origin.x.0 + tab.w.0.saturating_sub(14),
                    tab.origin.y.0 + ED_TAB_H / 2,
                    3,
                    edpal(d).accent,
                );
            } else if !d.ed_tab_pinned {
                let hov_close = close.w.0 > 0 && d.hover_is(close);
                if hov_close {
                    fill_round(t, close, 4, edpal(d).elev);
                }
                draw_icon(
                    t,
                    rect(close.origin.x.0 + 4, close.origin.y.0 + 4, 12, 12),
                    Icon::CloseGlyph,
                    if hov_close { edpal(d).fg_strong } else { edpal(d).fg_subtle },
                    false,
                );
            }
        }
    }

    // ---- 内联查找 / 替换栏（标签栏下方，占据正文空间）----
    if d.editor.find.open {
        let fr = d.editor_find_rect();
        fill_rect(t, fr, edpal(d).elev);
        fill_rect(
            t,
            rect(
                fr.origin.x.0,
                fr.origin.y.0 + fr.h.0.saturating_sub(1),
                fr.w.0,
                1,
            ),
            edpal(d).border,
        );
        let focus_win = d.focused_app() == Some(App::Editor);
        let qr = d.editor_find_query_rect();
        paint_ed_field(
            t,
            edpal(d),
            qr,
            d.editor.find.query(),
            "查找",
            d.editor.find.focus == 0 && focus_win,
            true,
        );
        paint_ed_toggle(
            t,
            d,
            d.editor_find_case_rect(),
            "Aa",
            d.editor.find.case_sensitive,
        );
        paint_ed_toggle(t, d, d.editor_find_word_rect(), "W", d.editor.find.whole_word);
        paint_ed_icon_btn(t, d, d.editor_find_prev_rect(), Icon::ChevronUp);
        paint_ed_icon_btn(t, d, d.editor_find_next_rect(), Icon::ChevronDown);
        if d.editor.find.qlen > 0 {
            let mut cb = [0u8; 24];
            let mut cn = 0usize;
            let mut nb = [0u8; 12];
            push_bytes(
                &mut cb,
                &mut cn,
                fmt_u32(d.editor.find.index as u32, &mut nb),
            );
            push_bytes(&mut cb, &mut cn, "/");
            push_bytes(
                &mut cb,
                &mut cn,
                fmt_u32(d.editor.find.total as u32, &mut nb),
            );
            let cs = buf_as_str(&cb, cn);
            let cr = d.editor_find_close_rect();
            let nx = d.editor_find_next_rect();
            let count_x = nx.origin.x.0 + 28;
            let count_right = cr.origin.x.0.saturating_sub(4);
            let cw = text_w(cs, 1);
            if count_x + cw <= count_right {
                draw_text(
                    t,
                    count_x,
                    qr.origin.y.0 + 8,
                    cs,
                    if d.editor.find.total == 0 {
                        edpal(d).danger
                    } else {
                        edpal(d).fg_muted
                    },
                    1,
                );
            }
        }
        paint_ed_icon_btn(t, d, d.editor_find_close_rect(), Icon::CloseGlyph);
        if d.editor.find.replace_mode {
            let rr = d.editor_find_replace_rect();
            paint_ed_field(
                t,
                edpal(d),
                rr,
                d.editor.find.replacement(),
                "替换",
                d.editor.find.focus == 1 && focus_win,
                true,
            );
            paint_ed_text_btn(t, d, d.editor_find_replace_btn_rect(), "替换");
            paint_ed_text_btn(t, d, d.editor_find_all_btn_rect(), "全部替换");
        }
    }

    // ---- 大文件只读提示 banner（openidea Banner：标签栏下方 28px）----
    if d.editor.is_paged() {
        let br = d.editor_banner_rect();
        fill_rect(t, br, edpal(d).elev);
        fill_rect(
            t,
            rect(
                br.origin.x.0,
                br.origin.y.0 + br.h.0.saturating_sub(1),
                br.w.0,
                1,
            ),
            edpal(d).border,
        );
        fill_circle(
            t,
            br.origin.x.0 + 16,
            br.origin.y.0 + br.h.0 / 2,
            4,
            edpal(d).accent,
        );
        draw_text_clipped(
            t,
            br.origin.x.0 + 28,
            br.origin.y.0 + (br.h.0.saturating_sub(16) / 2),
            "文件超过 8 KiB：已切换为只读分页，编辑与查找已禁用",
            edpal(d).fg2,
            1,
            Some(br.origin.x.0 + br.w.0.saturating_sub(10)),
        );
    }

    // ---- 正文区（行号、当前行 tint、选区、查找命中、语法高亮、光标、滚动条）----
    let area = d.editor_area_rect();
    if area.w.0 > 8 && area.h.0 > 4 {
        fill_rect(t, area, edpal(d).island);
        let show_lines = d.ed_show_lines;
        let hair_x = area.origin.x.0 + if show_lines { ED_GUTTER_W } else { 0 };
        if show_lines {
            fill_rect(
                t,
                rect(hair_x, area.origin.y.0, 1, area.h.0),
                edpal(d).border,
            );
        }
        let text_x = d.editor_text_x();
        let text_right = area.origin.x.0 + area.w.0.saturating_sub(16);
        let clip_right = area.origin.x.0 + area.w.0.saturating_sub(10);
        let vis = d.editor_visible();
        let paged = d.editor.is_paged();
        let total = d.editor.line_count();
        let start = (d.editor.scroll as usize).min(total);
        let sel = d.editor.selection();
        let (sel_a, sel_b) = sel.ordered();
        let s0 = sel_a as usize;
        let s1 = sel_b as usize;
        let sel_len = if paged { 0 } else { s1.saturating_sub(s0) };
        let cur_line = if paged { usize::MAX } else { d.editor.cursor_line() };
        let cur_byte = d.editor.cursor() as usize;
        let find_open = d.editor.find.open && !paged;
        let find_q = d.editor.find.query();
        let find_opts = d.editor.find.options();
        let focused = d.focused_app() == Some(App::Editor);
        let space_w = text_w(" ", 1).max(1);

        // 跨行词法状态：从文档首行推进到第一行可见行。
        let mut hl_state = aui_editor::HighlightState::new();
        let mut toks = [aui_editor::Token::EMPTY; 64];
        if d.ed_lang != aui_editor::Lang::Plain && !paged {
            let mut k = 0usize;
            while k < start && k < total {
                let _ = aui_editor::highlight::tokenize_line(
                    d.editor.line(k),
                    d.ed_lang,
                    &mut hl_state,
                    &mut toks,
                );
                k += 1;
            }
        }

        let mut row = 0u16;
        while row < vis {
            let idx = start + row as usize;
            if idx >= total {
                break;
            }
            let y = area.origin.y.0 + ED_PAD_Y + row * ED_ROW_H;
            let (ls, le) = d.editor.line_bounds(idx);
            let line = d.editor.line(idx);

            if idx == cur_line {
                fill_rect(
                    t,
                    rect(
                        area.origin.x.0,
                        y.saturating_sub(2),
                        area.w.0,
                        ED_ROW_H.saturating_sub(1),
                    ),
                    edpal(d).active_line,
                );
                if show_lines {
                    fill_rect(
                        t,
                        rect(hair_x, y.saturating_sub(2), 1, ED_ROW_H.saturating_sub(1)),
                        edpal(d).border,
                    );
                }
            }

            // 缩进参考线（每 4 列一条 hairline；查看菜单可关闭）。
            if d.ed_show_indent {
                let lead = line.bytes().take_while(|&b| b == b' ').count();
                let mut g = 4usize;
                while g <= lead {
                    let gx = text_x.saturating_add((g as u16).saturating_mul(space_w));
                    if gx < text_right {
                        fill_rect(t, rect(gx, y.saturating_sub(2), 1, 18), edpal(d).guide_line);
                    }
                    g += 4;
                }
            }

            // 行号（右对齐在 gutter 内，低对比；当前行提亮；分页模式显示绝对行号，未知显示 ·）。
            if show_lines {
                let mut nb = [0u8; 12];
                let ns = if paged {
                    match d.editor.paged_line_base() {
                        Some(base) => {
                            fmt_u32(base.saturating_add(idx as u32).saturating_add(1), &mut nb)
                        }
                        None => "·",
                    }
                } else {
                    fmt_u32((idx + 1) as u32, &mut nb)
                };
                let nw = text_w(ns, 1);
                let gx = hair_x.saturating_sub(8 + nw);
                draw_text(
                    t,
                    gx,
                    y,
                    ns,
                    if idx == cur_line { edpal(d).fg } else { edpal(d).gutter },
                    1,
                );
            }

            // 查找命中（普通用 warning 色，当前匹配用更亮的 warning 色）。
            if find_open && !find_q.is_empty() {
                let mut m = [(0u16, 0u16); 16];
                let nm = aui_editor::find::line_matches_opts(line, find_q, find_opts, &mut m);
                let mut k = 0usize;
                while k < nm {
                    let (mb0, mb1) = m[k];
                    let ga = ls + mb0 as usize;
                    let gb = ls + mb1 as usize;
                    let x0 = text_x.saturating_add(ed_visual_x(line, mb0 as usize));
                    let x1 = text_x.saturating_add(ed_visual_x(line, mb1 as usize));
                    if x0 < text_right {
                        let w = x1.saturating_sub(x0).max(4).min(text_right - x0);
                        let is_cur = sel_len > 0 && ga >= s0 && gb <= s1;
                        blend_rect(
                            t,
                            rect(x0, y.saturating_sub(2), w, 19),
                            if is_cur { edpal(d).match_cur } else { edpal(d).match_bg },
                        );
                    }
                    k += 1;
                }
            }

            // 选区（#214283）。
            if !paged && sel_len > 0 && s1 > ls && s0 < le {
                let a = s0.max(ls);
                let b = s1.min(le);
                if b > a {
                    let x0 = text_x.saturating_add(ed_visual_x(line, a - ls));
                    let x1 = text_x.saturating_add(ed_visual_x(line, b - ls));
                    if x0 < text_right {
                        let w = x1.saturating_sub(x0).max(4).min(text_right - x0);
                        blend_rect(t, rect(x0, y.saturating_sub(2), w, 19), edpal(d).sel);
                    }
                }
                if s1 > le {
                    let xe = text_x.saturating_add(ed_visual_w(line));
                    if xe < clip_right {
                        blend_rect(t, rect(xe, y.saturating_sub(2), 6, 19), edpal(d).sel);
                    }
                }
            }

            draw_code_line(
                t,
                line,
                text_x,
                y,
                text_right,
                d.ed_lang,
                &mut hl_state,
                &mut toks,
                edpal(d),
            );

            // 光标（openidea 浅灰 2px，不抢占强调色）。
            if !paged && idx == cur_line && focused {
                let off = cur_byte.saturating_sub(ls).min(le.saturating_sub(ls));
                let cx = text_x.saturating_add(ed_visual_x(line, off));
                if cx < text_right {
                    fill_rect(t, rect(cx, y.saturating_sub(1), 2, 18), edpal(d).caret);
                }
            }
            row += 1;
        }

        // 右侧滚动条：苹果式为无轨道浮动细条，系统默认为常显轨道 + 滑块。
        // 分页模式按文件字节偏移画滑块。
        if area.h.0 > 16 {
            let track_y = area.origin.y.0 + 4;
            let track_h = area.h.0.saturating_sub(8);
            let sx = area.origin.x.0 + area.w.0.saturating_sub(10);
            let classic = d.settings_ui.display.scrollbar_style.min(1) == 1;
            if classic {
                blend_round(
                    t,
                    rect(sx.saturating_sub(2), track_y, 8, track_h),
                    4,
                    0x14_00_00_00,
                );
            }
            let thumb_x = if classic { sx } else { sx + 2 };
            let thumb_alpha = if classic { 0x55 } else { 0x30 };
            let hot = rect_contains(
                rect(sx.saturating_sub(4), track_y, 14, track_h),
                d.ptr.0,
                d.ptr.1,
            );
            let show_thumb = classic || hot || d.scroll_flash_active();
            if paged && show_thumb {
                let size = d.editor.paged_size().max(1);
                let span = (aui_editor::BUF_CAP as u32).min(size).max(1);
                let th = (track_h as u32 * span).div_ceil(size).clamp(24, track_h as u32) as u16;
                let off = ((track_h.saturating_sub(th) as u32 * d.editor.paged_base().min(size))
                    / size) as u16;
                blend_round(
                    t,
                    rect(thumb_x, track_y + off, 4, th),
                    2,
                    argb(thumb_alpha, 0x000000),
                );
            } else if !paged && total > vis as usize && show_thumb {
                let th = ((track_h as usize * vis as usize) / total)
                    .clamp(24, track_h as usize) as u16;
                let max_scroll = total - vis as usize;
                let off = ((track_h.saturating_sub(th) as usize) * start.min(max_scroll))
                    / max_scroll.max(1);
                blend_round(
                    t,
                    rect(thumb_x, track_y + off as u16, 4, th),
                    2,
                    argb(thumb_alpha, 0x000000),
                );
            }
        }
    }

    // ---- 底部状态栏（26px 浅色细状态栏，无顶部分隔线）----
    // 正文 fill_rect 覆盖到编辑岛底角，按卡片 10px 圆角把溢出重新蒙回窗口灰底。
    mask_bottom_round_corners(t, isl, 10, edpal(d).frame);
    let status = d.editor_status_rect();
    fill_rect(t, status, edpal(d).frame);
    let ty = status.origin.y.0 + (status.h.0.saturating_sub(16) / 2);
    let (state, state_color) = if d.editor.is_paged() {
        ("只读大文件", edpal(d).accent)
    } else if d.ed_file.read_only {
        ("只读", edpal(d).fg_muted)
    } else if d.editor.is_dirty() {
        ("已修改", edpal(d).accent)
    } else {
        ("未修改", edpal(d).fg_muted)
    };

    // 给状态和操作提示留出宽度，窄窗时优先省略辅助信息。
    let mut lx = status.origin.x.0 + 12;
    draw_text(t, lx, ty, state, state_color, 1);
    lx = lx.saturating_add(text_w(state, 1)).saturating_add(10);
    let notice = d.editor.notice.filter(|s| *s != state);
    let notice_w = notice.map_or(0, |s| text_w("· ", 1).saturating_add(text_w(s, 1)));
    let reserved = lx.saturating_add(notice_w).saturating_add(8);

    // 右侧信息项（从右往左排：语言 → 缩进 → 编码 → 换行 → 行列）。
    let mut rx = status.origin.x.0 + status.w.0.saturating_sub(10);
    let lang_label = d.ed_lang.label();
    let mut items_buf = [0u8; 64];
    let mut items_n = 0usize;
    let mut num_buf = [0u8; 12];
    let pos_label = if d.editor.is_paged() {
        let size = d.editor.paged_size().max(1);
        let base = d.editor.paged_base().min(size);
        let pct = if d.editor.paged_at_eof() {
            100
        } else {
            (((base as u64) * 100) / size as u64).min(99) as u32
        };
        push_bytes(&mut items_buf, &mut items_n, "字节 ");
        push_bytes(&mut items_buf, &mut items_n, fmt_u32(pct, &mut num_buf));
        push_bytes(&mut items_buf, &mut items_n, "% · ");
        push_mib(&mut items_buf, &mut items_n, base);
        push_bytes(&mut items_buf, &mut items_n, " / ");
        push_mib(&mut items_buf, &mut items_n, size);
        buf_as_str(&items_buf, items_n)
    } else {
        let (ln, col) = d.editor.cursor_line_col_1();
        push_bytes(&mut items_buf, &mut items_n, "Ln ");
        push_bytes(&mut items_buf, &mut items_n, fmt_u32(ln as u32, &mut num_buf));
        push_bytes(&mut items_buf, &mut items_n, ", Col ");
        push_bytes(&mut items_buf, &mut items_n, fmt_u32(col as u32, &mut num_buf));
        buf_as_str(&items_buf, items_n)
    };
    let right_items: [&str; 5] = [lang_label, "空格: 4", "UTF-8", "LF", pos_label];
    let mut k = 0usize;
    while k < right_items.len() {
        let s = right_items[k];
        let w = text_w(s, 1);
        if rx >= reserved.saturating_add(w).saturating_add(10) {
            rx = rx.saturating_sub(w);
            draw_text(
                t,
                rx,
                ty,
                s,
                if k == 0 { edpal(d).fg2 } else { edpal(d).fg_muted },
                1,
            );
            rx = rx.saturating_sub(10);
        }
        k += 1;
    }
    let left_limit = rx.saturating_sub(8);

    // 选区字数仅在不遮挡操作提示时显示。
    let sel_len = aui_editor::graphemes(d.editor.selected_text()).count();
    if sel_len > 0 && lx < left_limit {
        let mut sb = [0u8; 40];
        let mut sn = 0usize;
        push_bytes(&mut sb, &mut sn, fmt_u32(sel_len as u32, &mut num_buf));
        push_bytes(&mut sb, &mut sn, " 字符已选");
        let s = buf_as_str(&sb, sn);
        let end = lx.saturating_add(text_w(s, 1)).saturating_add(10);
        if end.saturating_add(notice_w) <= left_limit {
            draw_text(t, lx, ty, s, edpal(d).fg_muted, 1);
            lx = end;
        }
    }
    if let Some(notice) = notice {
        draw_text_clipped(t, lx, ty, "·", edpal(d).gutter, 1, Some(left_limit));
        let nx = lx.saturating_add(text_w("· ", 1));
        draw_text_clipped(t, nx, ty, notice, edpal(d).fg_muted, 1, Some(left_limit));
    }

    paint_editor_ime(d, t);
    // 浮层：快捷键参考（帮助菜单）与顶部下拉菜单（菜单最上层）。
    if d.ed_help_open {
        paint_editor_help(d, t);
    }
    paint_editor_menus(d, t);
    if d.ed_search_open {
        paint_editor_search(d, t);
    }
}

pub(super) const PREEDIT_H: u16 = 24;

/// 绘制和点击共用一个原点。没有匹配词时仍须显示可回车提交的拼音串。
pub(super) fn editor_ime_panel(d: &Desktop) -> Option<Rect> {
    if d.ed_ime.state != aui_ime::State::Composing || d.focused_app() != Some(App::Editor) {
        return None;
    }
    let layout = aui_ime::BoxLayout::compute(d.ed_ime.candidates());
    let preedit_w = text_w(d.ed_ime.composing(), 1) + 2 * aui_ime::BoxLayout::PAD;
    let w = preedit_w.max(layout.map_or(0, |l| l.w));
    let h = PREEDIT_H + layout.map_or(0, |l| l.h);
    let (x, top, below) = if d.editor.find.open {
        let (r, value) = if d.editor.find.focus == 1 {
            (d.editor_find_replace_rect(), d.editor.find.replacement())
        } else {
            (d.editor_find_query_rect(), d.editor.find.query())
        };
        let offset = text_w(value, 1).saturating_add(8).min(r.w.0.saturating_sub(8));
        (r.origin.x.0 + offset, r.origin.y.0, r.origin.y.0 + r.h.0)
    } else {
        let i = d.editor.cursor_line();
        // 滚轮可让光标暂时离开视口。保留组合串，但不在别的行绘制或命中候选。
        let row = i.checked_sub(usize::from(d.editor.scroll))?;
        if row >= usize::from(d.editor_visible()) {
            return None;
        }
        let off = (d.editor.cursor() as usize).saturating_sub(d.editor.line_bounds(i).0);
        let x = d.editor_text_x().saturating_add(ed_visual_x(d.editor.line(i), off));
        let y = d.editor_area_rect().origin.y.0 + ED_PAD_Y + row as u16 * ED_ROW_H;
        (x, y, y.saturating_add(ED_ROW_H))
    };
    // 优先留在编辑栏内，避免长行或末行把候选框推到侧栏、终端上。
    let island = d.editor_island_rect();
    let bounds = if w <= island.w.0 && h <= island.h.0 {
        island
    } else {
        d.content_rect(App::Editor)
    };
    let right = bounds.origin.x.0 + bounds.w.0;
    let bottom = bounds.origin.y.0 + bounds.h.0;
    let x = x.min(right.saturating_sub(w)).max(bounds.origin.x.0);
    let y = if below <= bottom.saturating_sub(h) { below } else { top.saturating_sub(h) };
    Some(rect(x, y.max(bounds.origin.y.0), w, h))
}

fn paint_editor_ime<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let Some(panel) = editor_ime_panel(d) else { return };
    let (x, y) = (panel.origin.x.0, panel.origin.y.0);
    let pal = edpal(d);
    fill_rect(t, rect(x, y, panel.w.0, PREEDIT_H), pal.elev);
    draw_text(t, x + aui_ime::BoxLayout::PAD, y + 4, d.ed_ime.composing(), pal.fg, 1);
    let cands = d.ed_ime.candidates();
    let Some(layout) = aui_ime::BoxLayout::compute(cands) else { return };
    let colors = aui_ime::BoxColors { bg: pal.popup, sel: pal.tool_active, line: pal.border };
    let y = y + PREEDIT_H;
    aui_ime::draw_box(t, (x, y), cands, d.ed_ime.sel, colors);
    for (i, word) in cands.iter().enumerate() {
        let spot = layout.text_spot(i as u16, 16);
        draw_text(t, x + spot.x, y + spot.y, word.as_str(), pal.fg, 1);
    }
}

/// 顶栏搜索弹窗（Search Everywhere 风格）：白底圆角、细描边、无阴影；
/// 顶部标签（全部/类/文件/符号/文本）、搜索输入行、结果列表与底部提示。
fn paint_editor_search<T: PixelTarget>(d: &Desktop, t: &mut T) {
    if !d.ed_search_open {
        return;
    }
    let p = d.editor_search_popup_rect();
    if p.w.0 == 0 || p.h.0 == 0 {
        return;
    }
    fill_round(t, p, 10, edpal(d).popup);
    stroke_round(t, p, 10, 1, edpal(d).border_strong, false);

    // 标签行：选中浅蓝胶囊 + 蓝字；悬停浅灰底。
    let mut k = 0usize;
    while k < crate::ED_SEARCH_TABS.len() {
        let r = d.editor_search_tab_rect(k);
        if r.w.0 > 0 {
            let active = d.ed_search_tab as usize == k;
            let hov = d.hover_is(r);
            if active {
                fill_round(t, r, 5, edpal(d).tab_sel);
            } else if hov {
                fill_round(t, r, 5, edpal(d).elev);
            }
            let label = crate::ED_SEARCH_TABS[k];
            let tw = text_w(label, 1);
            draw_text_weight(
                t,
                r.origin.x.0 + r.w.0.saturating_sub(tw) / 2,
                r.origin.y.0 + 6,
                label,
                if active { edpal(d).accent } else { edpal(d).fg_muted },
                1,
                if active {
                    FontWeight::SemiBold
                } else {
                    FontWeight::Regular
                },
            );
        }
        k += 1;
    }
    fill_rect(
        t,
        rect(
            p.origin.x.0,
            p.origin.y.0 + crate::ED_SEARCH_HEADER_H,
            p.w.0,
            1,
        ),
        edpal(d).border,
    );

    // 搜索输入行：放大镜 + 查询串/占位 + 蓝色光标 + 清空 ×。
    let iy = p.origin.y.0 + crate::ED_SEARCH_HEADER_H;
    draw_icon(
        t,
        rect(p.origin.x.0 + 12, iy + 13, 14, 14),
        Icon::Search,
        edpal(d).fg_muted,
        false,
    );
    let q = d.editor_search_query();
    let tx = p.origin.x.0 + 34;
    let ty = iy + 14;
    let text_right = p
        .origin
        .x
        .0
        .saturating_add(p.w.0)
        .saturating_sub(if d.ed_search_qlen > 0 { 38 } else { 12 });
    if q.is_empty() {
        draw_text_clipped(
            t,
            tx,
            ty,
            "搜索文件、符号与内容",
            edpal(d).fg_subtle,
            1,
            Some(text_right),
        );
    } else {
        draw_text_clipped(t, tx, ty, q, edpal(d).text, 1, Some(text_right));
        let cx = tx
            .saturating_add(text_w(q, 1))
            .saturating_add(2)
            .min(text_right);
        fill_rect(t, rect(cx, iy + 12, 1, 16), edpal(d).accent);
    }
    if d.ed_search_qlen > 0 {
        let cr = d.editor_search_clear_rect();
        let hov = d.hover_is(cr);
        if hov {
            fill_round(t, cr, 5, edpal(d).elev);
        }
        draw_icon(
            t,
            rect(cr.origin.x.0 + 4, cr.origin.y.0 + 4, 12, 12),
            Icon::CloseGlyph,
            if hov { edpal(d).fg_strong } else { edpal(d).fg_muted },
            false,
        );
    }
    fill_rect(
        t,
        rect(
            p.origin.x.0,
            iy + crate::ED_SEARCH_INPUT_H,
            p.w.0,
            1,
        ),
        edpal(d).border,
    );

    // 结果列表。
    let res = d.editor_search_results_rect();
    let mut hits = [crate::EdSearchHit::EMPTY; crate::ED_SEARCH_ROWS];
    let n = d.editor_search_hits(&mut hits);
    let vis = d.editor_search_visible_rows();
    if n == 0 {
        let msg = if q.is_empty() {
            "输入关键字搜索当前文件内容"
        } else {
            "未找到匹配结果"
        };
        let w = text_w(msg, 1);
        let mx = res.origin.x.0 + res.w.0.saturating_sub(w) / 2;
        let my = res.origin.y.0 + res.h.0 / 2;
        if q.is_empty() {
            draw_text(t, mx, my.saturating_sub(8), msg, edpal(d).fg_subtle, 1);
            let sub = "支持文件名、符号与文本内容匹配";
            let sw = text_w(sub, 1);
            draw_text(
                t,
                res.origin.x.0 + res.w.0.saturating_sub(sw) / 2,
                my.saturating_add(8),
                sub,
                edpal(d).fg_subtle,
                1,
            );
        } else {
            draw_text(t, mx, my, msg, edpal(d).fg_subtle, 1);
        }
    } else {
        let mut rel = 0usize;
        while rel < vis {
            let idx = d.ed_search_scroll as usize + rel;
            if idx >= n {
                break;
            }
            let r = d.editor_search_row_rect(idx);
            if r.w.0 == 0 {
                break;
            }
            let sel = d.ed_search_sel as usize == idx;
            let hov = d.hover_is(r);
            if sel {
                fill_round(t, r, 5, edpal(d).tree_sel);
            } else if hov {
                fill_round(t, r, 5, edpal(d).elev);
            }
            let hit = hits[idx];
            let right = r.origin.x.0 + r.w.0.saturating_sub(8);
            let ty2 = r.origin.y.0 + 7;
            match hit.kind {
                crate::ED_SEARCH_KIND_FILE => {
                    let name = d
                        .files
                        .tree_entries(hit.slot)
                        .get(hit.entry_idx as usize)
                        .map(|e| e.name())
                        .unwrap_or("文件");
                    draw_icon(
                        t,
                        rect(r.origin.x.0 + 8, r.origin.y.0 + 7, 12, 12),
                        Icon::FileText,
                        edpal(d).accent,
                        false,
                    );
                    draw_text_clipped_weight(
                        t,
                        r.origin.x.0 + 28,
                        ty2,
                        name,
                        edpal(d).fg_strong,
                        1,
                        Some(right),
                        FontWeight::SemiBold,
                    );
                    let nw = text_w_weight(name, 1, FontWeight::SemiBold);
                    let lx = r.origin.x.0 + 28 + nw + 8;
                    if lx + 24 < right {
                        draw_text_clipped(t, lx, ty2, "文件", edpal(d).fg_subtle, 1, Some(right));
                    }
                }
                crate::ED_SEARCH_KIND_SYMBOL => {
                    let line = d.editor.line(hit.line as usize);
                    let col = (hit.col as usize).min(line.len());
                    let len = (hit.len as usize).min(line.len().saturating_sub(col));
                    let name = &line[col..col + len];
                    let kind = crate::outline_symbol(line)
                        .map(|(_, kd)| kd)
                        .unwrap_or("符号");
                    draw_icon(
                        t,
                        rect(r.origin.x.0 + 8, r.origin.y.0 + 7, 12, 12),
                        Icon::Structure,
                        edpal(d).accent,
                        false,
                    );
                    let mut nb = [0u8; 12];
                    let ns = fmt_u32(hit.line as u32 + 1, &mut nb);
                    let ln_w = text_w(":", 1) + text_w(ns, 1);
                    let ln_x = right.saturating_sub(ln_w);
                    draw_text(t, ln_x, ty2, ":", edpal(d).fg_subtle, 1);
                    draw_text(t, ln_x + text_w(":", 1), ty2, ns, edpal(d).fg_subtle, 1);
                    let kind_max = ln_x.saturating_sub(8);
                    draw_text_clipped_weight(
                        t,
                        r.origin.x.0 + 28,
                        ty2,
                        name,
                        edpal(d).fg_strong,
                        1,
                        Some(kind_max),
                        FontWeight::SemiBold,
                    );
                    let nw = text_w_weight(name, 1, FontWeight::SemiBold);
                    let kx = r.origin.x.0 + 28 + nw + 8;
                    if kx + 16 < kind_max {
                        draw_text_clipped(t, kx, ty2, kind, edpal(d).fg_subtle, 1, Some(kind_max));
                    }
                }
                _ => {
                    let file = d.ed_file.name();
                    let fw = text_w_weight(file, 1, FontWeight::SemiBold);
                    draw_icon(
                        t,
                        rect(r.origin.x.0 + 8, r.origin.y.0 + 7, 12, 12),
                        Icon::Search,
                        edpal(d).accent,
                        false,
                    );
                    let name_max = r.origin.x.0 + 28 + r.w.0 / 2;
                    draw_text_clipped_weight(
                        t,
                        r.origin.x.0 + 28,
                        ty2,
                        file,
                        edpal(d).fg_strong,
                        1,
                        Some(name_max),
                        FontWeight::SemiBold,
                    );
                    let fw_draw = fw.min(name_max.saturating_sub(r.origin.x.0 + 28));
                    let mut nb = [0u8; 12];
                    let ns = fmt_u32(hit.line as u32 + 1, &mut nb);
                    let lx = r.origin.x.0 + 28 + fw_draw + 4;
                    let ns_x = lx.saturating_add(text_w(":", 1));
                    draw_text(t, lx, ty2, ":", edpal(d).fg_muted, 1);
                    draw_text(t, ns_x, ty2, ns, edpal(d).fg_muted, 1);
                    let sx = ns_x.saturating_add(text_w(ns, 1)).saturating_add(10);
                    if sx + 16 < right {
                        let line = d.editor.line(hit.line as usize);
                        let col = (hit.col as usize).min(line.len());
                        let len = (hit.len as usize).min(line.len().saturating_sub(col));
                        let avail = right.saturating_sub(sx);
                        let mw = text_w(&line[col..col + len], 1);
                        let bw = text_w(&line[..col], 1);
                        let budget = avail.saturating_sub(mw).saturating_sub(14);
                        let mut start = 0usize;
                        if bw > budget {
                            let mut s = 0usize;
                            while s < col {
                                if text_w(&line[s..col], 1) <= budget {
                                    break;
                                }
                                let step = line[s..]
                                    .chars()
                                    .next()
                                    .map(|c| c.len_utf8())
                                    .unwrap_or(1);
                                s += step;
                            }
                            start = s;
                        }
                        let mut x = sx;
                        if start > 0 {
                            draw_text(t, x, ty2, "…", edpal(d).fg_muted, 1);
                            x = x.saturating_add(text_w("…", 1));
                        }
                        let hl_x = x.saturating_add(text_w(&line[start..col], 1));
                        let hl_w = text_w(&line[col..col + len], 1)
                            .min(right.saturating_sub(hl_x))
                            .max(1);
                        fill_rect(
                            t,
                            rect(hl_x, r.origin.y.0 + 5, hl_w, 15),
                            edpal(d).search_hit,
                        );
                        draw_text_clipped(t, x, ty2, &line[start..], edpal(d).text, 1, Some(right));
                    }
                }
            }
            rel += 1;
        }
        if n > vis && vis > 0 {
            let track = rect(
                res.origin.x.0 + res.w.0.saturating_sub(4),
                res.origin.y.0,
                3,
                res.h.0,
            );
            fill_round(t, track, 1, edpal(d).border);
            let th = ((res.h.0 as usize * vis) / n)
                .max(18)
                .min(res.h.0 as usize) as u16;
            let maxs = (n - vis).max(1) as usize;
            let ty2 = res.origin.y.0
                + ((res.h.0.saturating_sub(th) as usize * d.ed_search_scroll as usize) / maxs)
                    as u16;
            fill_round(t, rect(track.origin.x.0, ty2, 3, th), 1, edpal(d).fg_subtle);
        }
    }

    // 底部提示栏：结果计数 + 操作提示。
    let fy = p
        .origin
        .y
        .0
        .saturating_add(p.h.0)
        .saturating_sub(crate::ED_SEARCH_FOOTER_H);
    fill_rect(t, rect(p.origin.x.0, fy, p.w.0, 1), edpal(d).border);
    let fty = fy + 8;
    if q.is_empty() {
        draw_text_clipped(
            t,
            p.origin.x.0 + 12,
            fty,
            "输入关键字搜索当前文件内容",
            edpal(d).fg_muted,
            1,
            Some(p.origin.x.0 + p.w.0.saturating_sub(12)),
        );
    } else if n == 0 {
        draw_text(t, p.origin.x.0 + 12, fty, "0 个结果", edpal(d).fg_subtle, 1);
    } else {
        let mut nb = [0u8; 12];
        let ns = fmt_u32(n as u32, &mut nb);
        draw_text(t, p.origin.x.0 + 12, fty, ns, edpal(d).fg_muted, 1);
        draw_text(
            t,
            p.origin.x.0 + 12 + text_w(ns, 1) + 4,
            fty,
            "个结果",
            edpal(d).fg_muted,
            1,
        );
    }
    let hint = "上下键选择  Enter 跳转  Esc 关闭";
    let hw = text_w(hint, 1);
    let hx = p
        .origin
        .x
        .0
        .saturating_add(p.w.0)
        .saturating_sub(hw + 12);
    draw_text(t, hx, fty, hint, edpal(d).fg_subtle, 1);
}

/// 底部 TODO 代码预览：按选中 TODO 行显示上下文源码、行号与语法高亮，
/// 当前 TODO 行用浅蓝通栏背景 + 强调蓝文字（对照设计图）。
fn paint_todo_code_preview<T: PixelTarget>(d: &Desktop, t: &mut T, p: Rect, sel_line: usize) {
    let total = d.editor.line_count();
    if total == 0 || p.w.0 < 60 || p.h.0 < 24 {
        return;
    }
    let rows = d.editor_todo_preview_rows();
    if rows == 0 {
        return;
    }
    let sel_line = sel_line.min(total.saturating_sub(1));
    let (start, end) = d.editor_todo_preview_window(sel_line);
    let prev_sel = d.editor_todo_preview_sel_range();
    let num_right = p.origin.x.0 + 32;
    let text_x = p.origin.x.0 + 40;
    let clip_right = p.origin.x.0 + p.w.0.saturating_sub(10);
    let mut hl_state = aui_editor::HighlightState::new();
    let mut toks = [aui_editor::Token::EMPTY; 64];
    if d.ed_lang != aui_editor::Lang::Plain {
        let mut k = 0usize;
        while k < start && k < total {
            let _ = aui_editor::highlight::tokenize_line(
                d.editor.line(k),
                d.ed_lang,
                &mut hl_state,
                &mut toks,
            );
            k += 1;
        }
    }
    let mut idx = start;
    while idx < end {
        let row = (idx - start) as u16;
        let y = p.origin.y.0 + crate::ED_TODO_PREV_TOP + row * crate::ED_TODO_PREV_ROW_H;
        if idx == sel_line {
            fill_rect(
                t,
                rect(
                    p.origin.x.0,
                    y.saturating_sub(2),
                    p.w.0,
                    crate::ED_TODO_PREV_ROW_H,
                ),
                edpal(d).todo_hl_line,
            );
        }
        let mut nb = [0u8; 12];
        let ns = fmt_u32((idx + 1) as u32, &mut nb);
        draw_text_right(
            t,
            num_right,
            y,
            ns,
            if idx == sel_line {
                edpal(d).fg_muted
            } else {
                edpal(d).gutter
            },
            1,
        );
        let line = d.editor.line(idx);
        // 只读选区：浅蓝半透明覆盖选中的字符区间，跨行选区在行尾画 6px 续接块。
        if let Some((sa, sb)) = prev_sel {
            let (ls, le) = d.editor.line_bounds(idx);
            if sb > ls && sa < le {
                let a = sa.max(ls);
                let b = sb.min(le);
                if b > a {
                    let x0 = text_x.saturating_add(ed_visual_x(line, a - ls));
                    let x1 = text_x.saturating_add(ed_visual_x(line, b - ls));
                    let sel_clip = clip_right.max(text_x);
                    if x0 < sel_clip {
                        let w = x1.saturating_sub(x0).max(4).min(sel_clip - x0);
                        blend_rect(t, rect(x0, y.saturating_sub(2), w, 19), edpal(d).sel);
                    }
                }
                if sb > le {
                    let xe = text_x.saturating_add(ed_visual_w(line));
                    if xe < clip_right {
                        blend_rect(
                            t,
                            rect(xe, y.saturating_sub(2), 6.min(clip_right - xe), 19),
                            edpal(d).sel,
                        );
                    }
                }
            }
        }
        if idx == sel_line {
            if d.ed_lang != aui_editor::Lang::Plain {
                let _ = aui_editor::highlight::tokenize_line(
                    line,
                    d.ed_lang,
                    &mut hl_state,
                    &mut toks,
                );
            }
            draw_code_span(t, line, text_x, y, clip_right, |_| edpal(d).accent);
        } else {
            draw_code_line(
                t,
                line,
                text_x,
                y,
                clip_right,
                d.ed_lang,
                &mut hl_state,
                &mut toks,
                edpal(d),
            );
        }
        idx += 1;
    }
}

/// 底部 TODO 工具窗（与 Terminal 共用同一底部停靠区，互斥显示；对照设计图：
/// 标题 + 胶囊页签、窄竖向工具栏、带路径与计数的文件分组、源码级代码预览）。
fn paint_editor_ide_todo<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let p = d.editor_todo_panel_rect();
    if p.w.0 == 0 || p.h.0 == 0 {
        return;
    }
    fill_round(t, p, 10, edpal(d).island);
    // 页签栏下边框：横向 1px 发丝线贯通整张面板，与左侧工具栏的发丝竖线在 body 顶边相接。
    let header_rule_y = p.origin.y.0 + crate::ED_TODO_HEADER_H.saturating_sub(1);
    fill_rect(t, rect(p.origin.x.0, header_rule_y, p.w.0, 1), edpal(d).border);
    let close = d.editor_todo_close_rect();
    let hov_close = d.hover_is(close);
    if hov_close {
        fill_round(t, close, 5, edpal(d).elev);
    }
    draw_icon(
        t,
        rect(close.origin.x.0 + 6, close.origin.y.0 + 6, 12, 12),
        Icon::CloseGlyph,
        if hov_close { edpal(d).fg_strong } else { edpal(d).fg_muted },
        false,
    );

    // 标题行：TODO ⌄。页签不再使用整条灰色分段轨道；活动页签是独立的浅蓝胶囊。
    let title = "TODO";
    draw_text_weight(
        t,
        p.origin.x.0 + 12,
        p.origin.y.0 + 12,
        title,
        edpal(d).fg2,
        1,
        FontWeight::SemiBold,
    );
    let title_w = text_w_weight(title, 1, FontWeight::SemiBold);
    draw_icon(
        t,
        rect(p.origin.x.0 + 12 + title_w + 6, p.origin.y.0 + 14, 12, 12),
        Icon::ChevronDown,
        edpal(d).fg_muted,
        false,
    );

    let count = d.editor_todo_count();
    let mut k = 0usize;
    while k < crate::ED_TODO_TABS.len() {
        let r = d.editor_todo_tab_rect(k);
        if r.w.0 == 0 {
            k += 1;
            continue;
        }
        let active = d.ed_todo_tab as usize == k;
        let hov = d.hover_is(r);
        if active {
            fill_round(t, r, 7, edpal(d).todo_tab_bg);
            stroke_round(t, r, 7, 1, edpal(d).tab_border, false);
        } else if hov {
            fill_round(t, r, 7, edpal(d).todo_seg_hover);
        }
        let label = crate::ED_TODO_TABS[k];
        let bold = if active {
            FontWeight::SemiBold
        } else {
            FontWeight::Regular
        };
        let lw = text_w_weight(label, 1, bold);
        let ty = r.origin.y.0 + 5;
        draw_text_weight(
            t,
            r.origin.x.0 + 10,
            ty,
            label,
            if active { edpal(d).fg_strong } else { edpal(d).fg2 },
            1,
            bold,
        );
        if k == 0 {
            let mut cb = [0u8; 5];
            let cs = ed_u16_str(count.min(999) as u16, &mut cb);
            let cx = r.origin.x.0 + 10 + lw + 8;
            draw_text(
                t,
                cx,
                ty,
                cs,
                if active { edpal(d).fg_strong } else { edpal(d).fg_muted },
                1,
            );
            if active {
                draw_icon(
                    t,
                    d.editor_todo_tab_close_rect(0),
                    Icon::CloseGlyph,
                    edpal(d).fg_muted,
                    false,
                );
            }
        } else if active {
            draw_icon(
                t,
                d.editor_todo_tab_close_rect(k),
                Icon::CloseGlyph,
                edpal(d).fg_muted,
                false,
            );
        }
        k += 1;
    }

    // 左侧窄工具条 + 竖向发丝线：上一条 / 下一条 / 折叠 / 跳转编辑器 / 刷新。
    let body_top = p.origin.y.0 + crate::ED_TODO_HEADER_H;
    if p.h.0 > crate::ED_TODO_HEADER_H {
        fill_rect(
            t,
            rect(
                p.origin.x.0 + crate::ED_TODO_RAIL_W.saturating_sub(1),
                body_top,
                1,
                p.h.0.saturating_sub(crate::ED_TODO_HEADER_H),
            ),
            edpal(d).border,
        );
    }
    let tool_icons = [
        Icon::ChevronUp,
        Icon::ChevronDown,
        if d.ed_todo_collapsed {
            Icon::ChevronRight
        } else {
            Icon::CollapseAll
        },
        Icon::Forward,
        Icon::Redo,
    ];
    let mut b = 0usize;
    while b < crate::ED_TODO_TOOLS {
        let r = d.editor_todo_tool_rect(b);
        if r.h.0 == 0 || r.origin.y.0 + r.h.0 > p.origin.y.0 + p.h.0 {
            break;
        }
        let hov = d.hover_is(r);
        if hov {
            fill_round(t, r, 5, edpal(d).elev);
        }
        draw_icon(
            t,
            rect(r.origin.x.0 + 6, r.origin.y.0 + 6, 12, 12),
            tool_icons[b],
            if hov { edpal(d).fg_strong } else { edpal(d).tool_icon },
            false,
        );
        b += 1;
    }
    fill_rect(
        t,
        rect(
            p.origin.x.0 + 9,
            p.origin.y.0 + crate::ED_TODO_HEADER_H + 55,
            14,
            1,
        ),
        edpal(d).border,
    );
    fill_rect(
        t,
        rect(
            p.origin.x.0 + 9,
            p.origin.y.0 + crate::ED_TODO_HEADER_H + 108,
            14,
            1,
        ),
        edpal(d).border,
    );

    // 列表与预览共用白色内容面，中间只留 1px 发丝线；悬停/拖动由分隔条层叠 3px 强调条。
    let list = d.editor_todo_list_rect();
    let preview = d.editor_todo_preview_rect();
    let sep_x = preview.origin.x.0.saturating_sub(1);
    if list.h.0 > 0 {
        fill_rect(
            t,
            rect(sep_x, list.origin.y.0, 1, list.h.0),
            edpal(d).border,
        );
    }
    fill_rect(t, preview, edpal(d).island);
    let mut todo_lines = [0u16; crate::ED_TODO_MAX];
    let n = d.editor_todo_scan(&mut todo_lines);
    let panel_n = if d.ed_todo_tab == 3 { 0 } else { n };
    let sel = d.ed_todo_sel;
    if sel != u16::MAX && (sel as usize) < panel_n && preview.w.0 > 20 {
        paint_todo_code_preview(d, t, preview, todo_lines[sel as usize] as usize);
    } else if preview.w.0 > 20 {
        // 空态：图标 + 主提示 + 次级操作提示，保持居中留白。
        let msg = "Select an item to preview";
        let hint = "Click a TODO item on the left";
        let cx = preview.origin.x.0 + preview.w.0 / 2;
        let cy = preview.origin.y.0 + preview.h.0 / 2;
        draw_icon(
            t,
            rect(cx.saturating_sub(9), cy.saturating_sub(36), 18, 18),
            Icon::TodoList,
            edpal(d).fg_subtle,
            false,
        );
        let mw = text_w(msg, 1);
        draw_text(
            t,
            cx.saturating_sub(mw / 2),
            cy.saturating_sub(10),
            msg,
            edpal(d).fg_muted,
            1,
        );
        let hw = text_w(hint, 1);
        draw_text(
            t,
            cx.saturating_sub(hw / 2),
            cy + 10,
            hint,
            edpal(d).fg_muted,
            1,
        );
    }

    // 列表区：文件分组行（文件名 + 相对路径 + N items）与真实 TODO 条目。
    let group = d.editor_todo_group_rect();
    if list.w.0 > 0 && group.w.0 > 0 {
        let hov_g = d.hover_is(group);
        if hov_g || d.ed_todo_focus {
            fill_round(t, group, 6, edpal(d).elev);
        }
        draw_icon(
            t,
            rect(group.origin.x.0 + 6, group.origin.y.0 + 8, 12, 12),
            if d.ed_todo_collapsed {
                Icon::ChevronRight
            } else {
                Icon::ChevronDown
            },
            edpal(d).fg_muted,
            false,
        );
        draw_icon(
            t,
            rect(group.origin.x.0 + 20, group.origin.y.0 + 7, 14, 14),
            Icon::Cup,
            edpal(d).todo_file_icon,
            false,
        );
        let right = group.origin.x.0 + group.w.0.saturating_sub(8);
        let mut nb = [0u8; 5];
        let ns = ed_u16_str(panel_n.min(999) as u16, &mut nb);
        let suffix = if panel_n == 1 { " item" } else { " items" };
        let count_w = text_w(ns, 1) + text_w(suffix, 1);
        let cx = right.saturating_sub(count_w);
        draw_text(t, cx, group.origin.y.0 + 6, ns, edpal(d).fg_muted, 1);
        draw_text(
            t,
            cx + text_w(ns, 1),
            group.origin.y.0 + 6,
            suffix,
            edpal(d).fg_muted,
            1,
        );
        let name = d.ed_file.name();
        let name_x = group.origin.x.0 + 38;
        let name_w = text_w_weight(name, 1, FontWeight::SemiBold);
        let path_max = cx.saturating_sub(8);
        draw_text_clipped_weight(
            t,
            name_x,
            group.origin.y.0 + 6,
            name,
            edpal(d).fg_strong,
            1,
            Some(path_max),
            FontWeight::SemiBold,
        );
        let path_x = name_x.saturating_add(name_w).saturating_add(8);
        let path = if d.ed_file.docs {
            "aurora-os/DOCS"
        } else {
            "aurora-os"
        };
        if path_x.saturating_add(16) < path_max {
            draw_text_clipped(
                t,
                path_x,
                group.origin.y.0 + 6,
                path,
                edpal(d).fg_muted,
                1,
                Some(path_max),
            );
        }

        if panel_n == 0 {
            let msg = if d.ed_todo_tab == 3 {
                "No TODO items in changes"
            } else {
                "No TODO items found"
            };
            let mw = text_w(msg, 1);
            let y = list.origin.y.0 + 62;
            draw_text(
                t,
                (list.origin.x.0 + list.w.0 / 2).saturating_sub(mw / 2),
                y,
                msg,
                edpal(d).fg_muted,
                1,
            );
        } else if !d.ed_todo_collapsed {
            let scroll = (d.ed_todo_scroll as usize).min(
                panel_n.saturating_sub(d.editor_todo_visible_rows()),
            );
            let vis = d.editor_todo_visible_rows();
            let mut shown = 0usize;
            while shown < vis && scroll + shown < panel_n {
                let idx = scroll + shown;
                let rr = d.editor_todo_item_rect(idx);
                if rr.w.0 == 0 || rr.h.0 == 0 {
                    break;
                }
                let line_idx = todo_lines[idx] as usize;
                let text = d.editor.line(line_idx);
                let selected = d.ed_todo_sel == idx as u16;
                if selected {
                    fill_round(t, rr, 5, edpal(d).tree_sel);
                } else if d.hover_is(rr) {
                    fill_round(t, rr, 5, edpal(d).elev);
                }
                ed_draw_u16_right(
                    t,
                    rr.origin.x.0 + 46,
                    rr.origin.y.0 + 4,
                    (line_idx + 1).min(u16::MAX as usize) as u16,
                    if selected { edpal(d).accent } else { edpal(d).fg_muted },
                );
                let mut tx = rr.origin.x.0 + 56;
                if let Some((mp, tl, _)) = crate::todo_marker_span(text) {
                    let tag = &text[mp..mp.saturating_add(tl).min(text.len())];
                    draw_text(t, tx, rr.origin.y.0 + 4, tag, edpal(d).accent, 1);
                    tx = tx.saturating_add(text_w(tag, 1) + 6);
                    let rest = text[mp.saturating_add(tl)..].trim_start();
                    draw_text_clipped(
                        t,
                        tx,
                        rr.origin.y.0 + 4,
                        rest,
                        if selected { edpal(d).fg_strong } else { edpal(d).fg },
                        1,
                        Some(rr.origin.x.0 + rr.w.0.saturating_sub(8)),
                    );
                } else {
                    draw_text_clipped(
                        t,
                        tx,
                        rr.origin.y.0 + 4,
                        text,
                        if selected { edpal(d).fg_strong } else { edpal(d).fg },
                        1,
                        Some(rr.origin.x.0 + rr.w.0.saturating_sub(8)),
                    );
                }
                shown += 1;
            }
            let track = rect(
                list.origin.x.0 + list.w.0.saturating_sub(10),
                list.origin.y.0 + crate::ED_TODO_ITEM_TOP,
                10,
                list.h.0.saturating_sub(crate::ED_TODO_ITEM_TOP + 4),
            );
            paint_ed_module_scrollbar(d, t, track, scroll, panel_n, vis, false);
        }
    }
    mask_bottom_round_corners(t, p, 10, edpal(d).frame);
}

/// 编辑器顶部菜单下拉面板与语言模式子菜单（Islands Dark 弹出菜单）。
fn paint_editor_menus<T: PixelTarget>(d: &Desktop, t: &mut T) {
    if d.ed_menu_open < 0 {
        return;
    }
    let m = (d.ed_menu_open as usize).min(ED_MENU_COUNT - 1);
    let entries = ED_MENUS[m];
    let p = d.editor_menu_popup_rect(m);
    // 面板 + 1px 描边（与右键菜单同族的圆角浮层，不依赖 backdrop 读回；用户要求不要黑色阴影）。
    fill_round(t, p, 8, edpal(d).popup);
    stroke_round(t, p, 8, 1, edpal(d).border_strong, false);
    let has_check = entries.iter().any(|e| matches!(e, EdMenuEntry::Check(..)));
    let label_dx = ED_MENU_PAD_X
        .saturating_add(6)
        .saturating_add(if has_check { ED_MENU_CHECK_W } else { 0 });
    let mut idx = 0usize;
    while idx < entries.len() {
        let er = d.editor_menu_entry_rect(m, idx);
        match entries[idx] {
            EdMenuEntry::Sep => {
                fill_rect(
                    t,
                    rect(
                        er.origin.x.0.saturating_add(6),
                        er.origin.y.0.saturating_add(er.h.0 / 2),
                        er.w.0.saturating_sub(12),
                        1,
                    ),
                    edpal(d).border,
                );
            }
            EdMenuEntry::Item(action, label, sc) | EdMenuEntry::Check(action, label, sc) => {
                let enabled = d.editor_menu_item_enabled(action);
                let hovered = enabled && rect_contains(er, d.ptr.0, d.ptr.1);
                if hovered {
                    fill_round(t, er, 5, edpal(d).menu_hover_bg);
                }
                if matches!(entries[idx], EdMenuEntry::Check(..))
                    && d.editor_menu_item_checked(action)
                {
                    draw_icon(
                        t,
                        rect(
                            er.origin.x.0.saturating_add(6),
                            er.origin.y.0
                                .saturating_add((ED_MENU_ROW_H.saturating_sub(12)) / 2),
                            12,
                            12,
                        ),
                        Icon::Check,
                        if hovered { edpal(d).fg_strong } else { edpal(d).fg2 },
                        false,
                    );
                }
                let fg = if !enabled {
                    edpal(d).fg_subtle
                } else if hovered {
                    edpal(d).fg_strong
                } else {
                    edpal(d).fg
                };
                draw_text(
                    t,
                    er.origin.x.0.saturating_add(label_dx),
                    text_vcenter_y(er.origin.y.0, er.h.0, label),
                    label,
                    fg,
                    1,
                );
                if !sc.is_empty() {
                    let sw = text_w(sc, 1);
                    draw_text(
                        t,
                        er.origin.x.0
                            .saturating_add(er.w.0.saturating_sub(8 + sw)),
                        text_vcenter_y(er.origin.y.0, er.h.0, sc),
                        sc,
                        if enabled { edpal(d).fg_muted } else { edpal(d).fg_subtle },
                        1,
                    );
                }
            }
            EdMenuEntry::Sub(kind, label) => {
                let hovered = (d.ed_sub_open && d.editor_submenu_kind() == kind)
                    || rect_contains(er, d.ptr.0, d.ptr.1);
                if hovered {
                    fill_round(t, er, 5, edpal(d).menu_hover_bg);
                }
                draw_text(
                    t,
                    er.origin.x.0.saturating_add(label_dx),
                    text_vcenter_y(er.origin.y.0, er.h.0, label),
                    label,
                    if hovered { edpal(d).fg_strong } else { edpal(d).fg },
                    1,
                );
                draw_icon(
                    t,
                    rect(
                        er.origin.x.0.saturating_add(er.w.0.saturating_sub(18)),
                        er.origin.y.0
                            .saturating_add((ED_MENU_ROW_H.saturating_sub(12)) / 2),
                        12,
                        12,
                    ),
                    Icon::ChevronRight,
                    if hovered { edpal(d).fg_strong } else { edpal(d).fg_muted },
                    false,
                );
            }
        }
        idx += 1;
    }
    if d.ed_sub_open {
        paint_editor_submenu(d, t);
    }
}

/// 查看 › 二级子菜单：语言模式（9 项，当前语言打 ✓）或主题（浅色 / 深色）。
fn paint_editor_submenu<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let sm = d.editor_submenu_rect();
    if sm.w.0 == 0 || sm.h.0 == 0 {
        return;
    }
    // 子菜单与主下拉一致：调色板面板 + 1px 描边，不加黑色投影。
    fill_round(t, sm, 8, edpal(d).popup);
    stroke_round(t, sm, 8, 1, edpal(d).border_strong, false);
    let theme_sub = d.ed_sub_theme;
    let len = d.editor_submenu_len();
    let mut i = 0usize;
    while i < len {
        let r = d.editor_submenu_item_rect(i);
        let (label, checked) = if theme_sub {
            (ED_THEME_LABELS[i], d.ed_dark == (i == 1))
        } else {
            let lang = ED_LANGS[i];
            (lang.label(), d.ed_lang == lang)
        };
        let hovered = rect_contains(r, d.ptr.0, d.ptr.1);
        if hovered {
            fill_round(t, r, 5, edpal(d).menu_hover_bg);
        }
        if checked {
            draw_icon(
                t,
                rect(
                    r.origin.x.0.saturating_add(6),
                    r.origin.y.0
                        .saturating_add((ED_MENU_ROW_H.saturating_sub(12)) / 2),
                    12,
                    12,
                ),
                Icon::Check,
                edpal(d).fg2,
                false,
            );
        }
        draw_text(
            t,
            r.origin.x.0.saturating_add(26),
            text_vcenter_y(r.origin.y.0, r.h.0, label),
            label,
            if hovered || checked { edpal(d).fg_strong } else { edpal(d).fg },
            1,
        );
        i += 1;
    }
}

/// 帮助 › 快捷键参考浮层（模态；Esc 或任意点击关闭）。
fn paint_editor_help<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let c = d.content_rect(App::Editor);
    let dim_y = c.origin.y.0.saturating_add(ED_MENUBAR_H);
    blend_rect(
        t,
        rect(
            c.origin.x.0,
            dim_y,
            c.w.0,
            c.h.0.saturating_sub(ED_MENUBAR_H),
        ),
        argb(0x26, 0x00_00_00),
    );
    let r = d.editor_help_rect();
    fill_round(
        t,
        rect(
            r.origin.x.0.saturating_add(2),
            r.origin.y.0.saturating_add(4),
            r.w.0,
            r.h.0,
        ),
        10,
        argb(0x28, 0x00_00_00),
    );
    fill_round(t, r, 10, edpal(d).elev);
    stroke_round(t, r, 10, 1, edpal(d).border_strong, false);
    draw_text(
        t,
        r.origin.x.0.saturating_add(18),
        r.origin.y.0.saturating_add(10),
        "快捷键参考",
        edpal(d).fg_strong,
        2,
    );
    fill_rect(
        t,
        rect(
            r.origin.x.0.saturating_add(18),
            r.origin.y.0.saturating_add(46),
            r.w.0.saturating_sub(36),
            1,
        ),
        edpal(d).border,
    );
    let rows: [(&str, &str); 12] = [
        ("Ctrl+N", "新建文本文件"),
        ("Ctrl+O", "打开文件"),
        ("Ctrl+S", "保存"),
        ("Ctrl+W", "关闭编辑器"),
        ("Ctrl+Z / Ctrl+Y", "撤销 / 重做"),
        ("Ctrl+X / Ctrl+C / Ctrl+V", "剪切 / 复制 / 粘贴"),
        ("Ctrl+F / Ctrl+H", "查找 / 替换"),
        ("Ctrl+D", "复制当前行"),
        ("Ctrl+Up / Ctrl+Down", "上移 / 下移当前行"),
        ("Shift+方向键", "扩展选择"),
        ("Ctrl+Home / Ctrl+End", "文件开头 / 末尾"),
        ("Esc", "关闭菜单或面板"),
    ];
    let mut i = 0usize;
    while i < rows.len() {
        let y = r
            .origin
            .y
            .0
            .saturating_add(58)
            .saturating_add((i as u16).saturating_mul(21));
        draw_text(
            t,
            r.origin.x.0.saturating_add(20),
            y,
            rows[i].0,
            edpal(d).fg2,
            1,
        );
        draw_text(
            t,
            r.origin.x.0.saturating_add(190),
            y,
            rows[i].1,
            edpal(d).fg_muted,
            1,
        );
        i += 1;
    }
    draw_text(
        t,
        r.origin.x.0.saturating_add(18),
        r.origin.y.0.saturating_add(r.h.0.saturating_sub(26)),
        "按 Esc 或点击任意位置关闭",
        edpal(d).fg_subtle,
        1,
    );
}

// ---------------------------------------------------------------------------
// 关于 / 监视器 / 浏览器 / 图片
// ---------------------------------------------------------------------------

fn paint_about<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let c = d.content_rect(App::About);
    fill_rect(t, c, C_BG2);
    let cx = c.origin.x.0 + c.w.0 / 2;
    let logo = rect(cx.saturating_sub(24), c.origin.y.0 + 22, 48, 48);
    fill_round(t, logo, 14, accent_rgba(d.accent));
    draw_text(
        t,
        logo.origin.x.0 + 16,
        logo.origin.y.0 + 16,
        "A",
        on_accent(d.accent),
        2,
    );
    draw_text_center(t, cx, c.origin.y.0 + 82, "Aurora OS", C_TX, 2);
    draw_text_center(
        t,
        cx,
        c.origin.y.0 + 120,
        "AuroraUI 自研桌面 · 纯 Rust no_std",
        C_TX2,
        1,
    );
    let card = rect(
        c.origin.x.0 + 24,
        c.origin.y.0 + 152,
        c.w.0.saturating_sub(48),
        112,
    );
    fill_round(t, card, 8, C_CARD);
    let rows = [
        ("版本", "0.1.0 · beta"),
        ("图形", "AuroraUI 自研 GUI"),
        ("内核", "aurora-kernel x86_64"),
        ("桌面", "host-ui 风格对齐"),
    ];
    let mut i = 0usize;
    while i < rows.len() {
        let y = card.origin.y.0 + 12 + i as u16 * 24;
        draw_text(t, card.origin.x.0 + 14, y, rows[i].0, C_TX3, 1);
        draw_text_right(t, card.origin.x.0 + card.w.0 - 14, y, rows[i].1, C_TX2, 1);
        i += 1;
    }
    draw_text_center(
        t,
        cx,
        card.origin.y.0 + card.h.0 + 12,
        "自研图形栈 · 未接入网络",
        C_TX3,
        1,
    );
}

#[allow(clippy::too_many_arguments)]
fn paint_perf_card<T: PixelTarget>(
    t: &mut T,
    r: Rect,
    title: &str,
    value: &str,
    sub: &str,
    hist: Option<&[u8]>,
    color: u32,
    cores: Option<&[u8]>,
) {
    fill_round(t, r, 10, C_BG2);
    stroke_round(t, r, 10, 1, C_LINE, false);
    let pad = 12u16;
    let x = r.origin.x.0 + pad;
    let right = r.origin.x.0 + r.w.0.saturating_sub(pad);
    let w = r.w.0.saturating_sub(pad * 2);
    draw_text(t, x, r.origin.y.0 + 10, title, C_TX2, 1);
    // ADR-832：三列布局的卡片更窄；标题 + 大号读数放不下时读数退回 1 号字，避免压住标题。
    let vfont = if text_w(title, 1) + 8 + text_w(value, 2) > w { 1 } else { 2 };
    draw_text_right(
        t,
        right,
        r.origin.y.0 + if vfont == 2 { 8 } else { 10 },
        value,
        C_TX,
        vfont,
    );
    if let Some(cs) = cores {
        let mut lb = [0u8; 16];
        let mut ll = 0usize;
        let mut nb = [0u8; 12];
        push_bytes(
            &mut lb,
            &mut ll,
            fmt_u32(cs.len() as u32, &mut nb),
        );
        push_bytes(&mut lb, &mut ll, " 核");
        draw_text(t, x, r.origin.y.0 + 44, buf_as_str(&lb, ll), C_TX3, 1);
        let bx = x + 34;
        let bw_total = right.saturating_sub(bx);
        let n = cs.len() as u16;
        if n > 0 && bw_total > 0 {
            let gap = if n > 4 { 3u16 } else { 6u16 };
            let bw = bw_total.saturating_sub(gap * (n - 1)) / n;
            let mut i = 0usize;
            while i < cs.len() && bw > 0 {
                let br = rect(bx + i as u16 * (bw + gap), r.origin.y.0 + 52, bw, 6);
                fill_round(t, br, 3, C_BTN);
                let pct = cs[i].min(100) as u32;
                let fw = ((bw as u32 * pct) / 100).max(2) as u16;
                fill_round(
                    t,
                    rect(br.origin.x.0, br.origin.y.0, fw.min(bw), 6),
                    3,
                    color,
                );
                i += 1;
            }
        }
    } else {
        draw_text_clipped(t, x, r.origin.y.0 + 44, sub, C_TX3, 1, Some(right));
    }
    let chart_top = r.origin.y.0 + 68;
    let chart_bottom = r.origin.y.0 + r.h.0.saturating_sub(12);
    if chart_bottom <= chart_top + 4 || w == 0 {
        return;
    }
    let area = rect(x, chart_top, w, chart_bottom - chart_top);
    fill_round(t, area, 5, C_BG3);
    let Some(hist) = hist else {
        // 没有内核接口的指标（网络）：不画假曲线，显式写「未接入」（ADR-829）。
        draw_text_center(
            t,
            area.origin.x.0 + area.w.0 / 2,
            area.origin.y.0 + area.h.0.saturating_sub(16) / 2,
            "未接入",
            C_TX3,
            1,
        );
        return;
    };
    // 三条水平参考线（25% / 50% / 75%）。
    let mut g = 1u16;
    while g < 4 {
        let gy = area.origin.y.0 + area.h.0 * g / 4;
        blend_rect(
            t,
            rect(area.origin.x.0 + 2, gy, area.w.0.saturating_sub(4), 1),
            argb(0x14, 0xFFFFFF),
        );
        g += 1;
    }
    // 只画有效采样（live 首拍前 hist_len 小），靠右对齐；每格宽度固定为 1/MON_HIST。
    let n = hist.len().min(MON_HIST);
    let slot = (area.w.0 / MON_HIST as u16).max(2);
    let bw = slot.saturating_sub(1).max(2);
    let offset = (MON_HIST - n) as u16;
    let mut i = 0usize;
    while i < n {
        let v = hist[hist.len() - n + i].min(100) as u32;
        let bh = ((area.h.0.saturating_sub(2) as u32 * v) / 100).max(2) as u16;
        let bx = area.origin.x.0 + (offset + i as u16) * slot + 1;
        if bx + bw <= area.origin.x.0 + area.w.0 {
            let by = area.origin.y.0 + area.h.0.saturating_sub(bh);
            let alpha = (0x66 + (i as u32 * 0x6E) / (MON_HIST as u32 - 1)) as u8;
            blend_rect(t, rect(bx, by, bw, bh), argb(alpha, color & 0x00FF_FFFF));
        }
        i += 1;
    }
    // 当前值高亮柱。
    if n > 0 {
        let last = hist[hist.len() - 1].min(100) as u32;
        let lh = ((area.h.0.saturating_sub(2) as u32 * last) / 100).max(2) as u16;
        let lx = area.origin.x.0 + (offset + n as u16 - 1) * slot + 1;
        if lx + bw <= area.origin.x.0 + area.w.0 {
            fill_round(
                t,
                rect(lx, area.origin.y.0 + area.h.0.saturating_sub(lh), bw, lh),
                1,
                color,
            );
        }
    }
}

fn paint_monitor_scrollbar<T: PixelTarget>(
    d: &Desktop,
    t: &mut T,
    list: Rect,
    n: usize,
    max_rows: usize,
    scroll: usize,
) {
    if n <= max_rows || max_rows == 0 {
        return;
    }
    let track_h = list.h.0;
    let thumb_h = ((track_h as u32 * max_rows as u32) / n as u32).max(18) as u16;
    let max_scroll = (n - max_rows).max(1) as u32;
    let thumb_y = list.origin.y.0
        + (((track_h.saturating_sub(thumb_h)) as u32 * scroll as u32) / max_scroll) as u16;
    let classic = d.settings_ui.display.scrollbar_style.min(1) == 1;
    let right = list.origin.x.0 + list.w.0;
    let hot = rect_contains(
        rect(right.saturating_sub(14), list.origin.y.0, 14, track_h),
        d.ptr.0,
        d.ptr.1,
    );
    if classic || hot || d.scroll_flash_active() {
        if classic {
            fill_round(
                t,
                rect(right.saturating_sub(13), list.origin.y.0, 8, track_h),
                4,
                C_BTN,
            );
            fill_round(
                t,
                rect(right.saturating_sub(11), thumb_y, 4, thumb_h),
                2,
                accent_rgba(d.accent),
            );
        } else {
            fill_round(
                t,
                rect(right.saturating_sub(9), thumb_y, 4, thumb_h),
                2,
                accent_rgba(d.accent),
            );
        }
    }
}

/// 监视器列表 0 行时的居中空状态（ADR-846，Apple HIG：空屏幕要说明状态并给出下一步）。
fn paint_monitor_empty_state<T: PixelTarget>(
    t: &mut T,
    area: Rect,
    icon: Icon,
    accent: u8,
    title: &str,
    hint: &str,
) {
    let cx = area.origin.x.0 + area.w.0 / 2;
    let cy = area.origin.y.0 + area.h.0 / 2;
    let top = cy.saturating_sub(52);
    fill_circle(t, cx, top + 24, 24, C_BG3);
    draw_icon(
        t,
        rect(cx.saturating_sub(12), top + 12, 24, 24),
        icon,
        accent_ink(accent),
        false,
    );
    draw_text_center(t, cx, top + 60, title, C_TX, 1);
    draw_text_center(t, cx, top + 82, hint, C_TX3, 1);
}

/// 监视器底栏小按钮（ADR-832：树状 / 优先级 / 亲和性，高 24）。
fn paint_mon_btn<T: PixelTarget>(
    d: &Desktop,
    t: &mut T,
    r: Rect,
    label: &str,
    active: bool,
    enabled: bool,
) {
    paint_mon_btn_rad(d, t, r, label, active, enabled, 8);
}

#[allow(clippy::too_many_arguments)]
fn paint_mon_btn_rad<T: PixelTarget>(
    d: &Desktop,
    t: &mut T,
    r: Rect,
    label: &str,
    active: bool,
    enabled: bool,
    radius: u16,
) {
    let hov = d.hover_is(r);
    if active {
        // accent_soft 是半透明强调色：必须混合而不是覆盖（覆盖会变成实心蓝块、吞掉标签）。
        blend_round(t, r, radius, accent_soft(d.accent));
        stroke_round(t, r, radius, 1, accent_rgba(d.accent), false);
    } else {
        let bg = if enabled && hov {
            C_BTN_HOVER
        } else if enabled {
            C_BTN
        } else {
            C_BG3
        };
        fill_round(t, r, radius, bg);
        if enabled {
            stroke_round(t, r, radius, 1, C_LINE, false);
        }
    }
    let col = if active {
        accent_ink(d.accent)
    } else if enabled {
        C_TX
    } else {
        C_TX3
    };
    draw_text_center(
        t,
        r.origin.x.0 + r.w.0 / 2,
        text_vcenter_y(r.origin.y.0, r.h.0, label),
        label,
        col,
        1,
    );
}

/// 监视器底栏主按钮（结束任务 / 停止服务 / 禁用 / 断开连接，96×24）。
fn paint_mon_action_btn<T: PixelTarget>(
    d: &Desktop,
    t: &mut T,
    r: Rect,
    icon: Icon,
    label: &str,
    enabled: bool,
    danger: bool,
) {
    let hov = d.hover_is(r);
    let bg = if enabled && hov {
        if danger {
            C_RED_LINE
        } else {
            C_BTN_HOVER
        }
    } else if enabled {
        C_BTN
    } else {
        C_BG3
    };
    fill_round(t, r, 8, bg);
    if enabled {
        stroke_round(t, r, 8, 1, C_LINE, false);
    }
    draw_icon(
        t,
        rect(r.origin.x.0 + 10, r.origin.y.0 + 6, 12, 12),
        icon,
        if enabled {
            if hov {
                C_WHITE
            } else {
                C_TX2
            }
        } else {
            C_TX3
        },
        false,
    );
    draw_text(
        t,
        r.origin.x.0 + 28,
        r.origin.y.0 + 4,
        label,
        if enabled { C_TX } else { C_TX3 },
        1,
    );
}

/// 曲线采样前的 3 抽头二项平滑（[1,2,1]/4，端点钳制）：压低 40 拍历史里的
/// 高频毛刺，避免迷你曲线在 1x 下看起来像锯齿噪声。
fn hist_ctrl_q8(vals: &[u8], i: usize) -> i64 {
    let n = vals.len();
    if n < 4 {
        return (vals[i.min(n - 1)] as i64) << 8;
    }
    let a = vals[i.saturating_sub(1)] as i64;
    let b = vals[i] as i64;
    let c = vals[(i + 1).min(n - 1)] as i64;
    // (a + 2b + c) / 4，再乘 256 得到 Q8。
    (a + 2 * b + c) << 6
}

/// 平滑曲线采样：先把 `vals` 的均匀采样点做一次 [1,2,1]/4 平滑，再做三次
/// B 样条（凸组合，无过冲）插值，在像素列中心返回 `value * 256` 的 Q8 定点值。
/// 像素中心按 x+0.5 映射，曲线两端对称、整宽铺满。
fn hist_curve_value_q8(vals: &[u8], x: u16, w: u16, max: u32) -> u32 {
    let n = vals.len();
    if n == 0 {
        return 0;
    }
    let cap = max.saturating_mul(256);
    if w <= 1 || n == 1 {
        return ((vals[n - 1] as u32) << 8).min(cap);
    }
    let u_q8 = ((x as u32 * 2 + 1) * (n as u32 - 1) * 128) / w as u32;
    let idx = (u_q8 >> 8) as usize;
    if idx >= n - 1 {
        return (hist_ctrl_q8(vals, n - 1) as u32).min(cap);
    }
    let t = (u_q8 & 0xFF) as i64;
    let t2 = (t * t) >> 8;
    let t3 = (t2 * t) >> 8;
    // 三次 B 样条四个基函数 × 6，Q8 定点（和恒为 6*256=1536）。
    let b0 = 256 - 3 * t + 3 * t2 - t3;
    let b1 = 3 * t3 - 6 * t2 + 4 * 256;
    let b2 = -3 * t3 + 3 * t2 + 3 * t + 256;
    let b3 = t3;
    let p0 = hist_ctrl_q8(vals, idx.saturating_sub(1));
    let p1 = hist_ctrl_q8(vals, idx);
    let p2 = hist_ctrl_q8(vals, idx + 1);
    let p3 = hist_ctrl_q8(vals, (idx + 2).min(n - 1));
    let sum = p0 * b0 + p1 * b1 + p2 * b2 + p3 * b3;
    let v = ((sum + 6 * 256 / 2) / (6 * 256)).clamp(0, cap as i64);
    v as u32
}

/// 折线描边半宽（Q8 像素）：1.75px，比旧 1×2 硬块略宽但带覆盖率抗锯齿。
const CURVE_HALF_Q8: i64 = 224;

/// 历史曲线（迷你趋势图 / 大折线图共用）：三次 B 样条平滑 + 竖向覆盖率抗锯齿描边。
/// `area` 为真时在曲线下方叠 0x20 面积填充；`dashed` 为真时按 5px 亮/5px 灭画虚线。
/// 全程 Q8 定点 + `isqrt` 做斜率补偿，无浮点、无堆分配。
fn paint_curve<T: PixelTarget>(
    t: &mut T,
    r: Rect,
    vals: &[u8],
    max: u16,
    color: u32,
    area: bool,
    dashed: bool,
) {
    if r.w.0 == 0 || r.h.0 < 2 || vals.is_empty() {
        return;
    }
    let m = max.max(1) as i64;
    let top = r.origin.y.0 as i64 * 256 + CURVE_HALF_Q8;
    let bottom = (r.origin.y.0 + r.h.0) as i64 * 256 - CURVE_HALF_Q8;
    if bottom <= top {
        return;
    }
    let span = bottom - top;
    let y_of = |x: u16| -> i64 {
        let v = hist_curve_value_q8(vals, x, r.w.0, m as u32);
        bottom - (span * v as i64) / (m * 256)
    };
    let mut x = 0u16;
    while x < r.w.0 {
        let y = y_of(x);
        if area && !dashed {
            let v = hist_curve_value_q8(vals, x, r.w.0, m as u32);
            // 面积填充铺到图底；归一化后的高度 = h * v / max（Q8）。
            let norm_q8 = v as i64 / m;
            let ah_q8 = r.h.0 as i64 * norm_q8;
            if ah_q8 > 0 {
                let top_row = (((r.origin.y.0 + r.h.0) as i64 * 256 - ah_q8 + 128) >> 8)
                    .clamp(r.origin.y.0 as i64, (r.origin.y.0 + r.h.0) as i64)
                    as u16;
                let y_end = r.origin.y.0 + r.h.0;
                if top_row < y_end {
                    blend_rect(
                        t,
                        rect(r.origin.x.0 + x, top_row, 1, y_end - top_row),
                        argb(0x20, color & 0x00FF_FFFF),
                    );
                }
            }
        }
        if !dashed || (x / 5) % 2 == 0 {
            // 用相邻两列的纵向差做斜率补偿：斜率 s 的直线在单列像素里的纵向半宽为
            // half * sqrt(1+s^2)，保证斜线够粗且边缘平滑。
            let yl = if x > 0 { y_of(x - 1) } else { y };
            let yr = if x + 1 < r.w.0 { y_of(x + 1) } else { y };
            let denom = if x > 0 && x + 1 < r.w.0 { 2 } else { 1 };
            let s = (yr - yl) / denom;
            let sq = 65_536i64.saturating_add(s.saturating_mul(s));
            let root = isqrt(sq.min(u32::MAX as i64) as u32) as i64;
            let hv = (CURVE_HALF_Q8 * root) >> 8;
            let lo = y - hv;
            let hi = y + hv;
            let mut py = (lo >> 8).max(r.origin.y.0 as i64);
            let py_end = ((hi + 255) >> 8).min((r.origin.y.0 + r.h.0) as i64);
            while py < py_end {
                let p_lo = py * 256;
                let p_hi = p_lo + 256;
                let ov = hi.min(p_hi) - lo.max(p_lo);
                if ov > 0 {
                    let cov = ((ov * 255 + 128) / 256).clamp(1, 255) as u8;
                    paint_cov_px(t, r.origin.x.0 + x, py as u16, cov, color, false);
                }
                py += 1;
            }
        }
        x += 1;
    }
}

/// 迷你折线（无填充、无网格）：托盘/设备栏/最新进程表用。
fn paint_sparkline<T: PixelTarget>(t: &mut T, r: Rect, vals: &[u8], max: u16, color: u32) {
    paint_curve(t, r, vals, max, color, false, false);
}

/// 大折线（可选面积填充 / 虚线），`vals` 的 0..=100 映射到 `max`。
fn paint_series<T: PixelTarget>(
    t: &mut T,
    r: Rect,
    vals: &[u8],
    max: u16,
    color: u32,
    area: bool,
    dashed: bool,
) {
    paint_curve(t, r, vals, max, color, area, dashed);
}

fn fmt_rate_kbps(kbps: u32, out: &mut [u8; 20]) -> &str {
    let mut len = 0usize;
    let mut b = [0u8; 12];
    if kbps < 1024 {
        push_bytes(out, &mut len, fmt_u32(kbps, &mut b));
        push_bytes(out, &mut len, " KB/s");
    } else {
        let mb = kbps / 1024;
        let dec = ((kbps % 1024) * 10) / 1024;
        push_bytes(out, &mut len, fmt_u32(mb, &mut b));
        let mut db = [0u8; 4];
        db[0] = b'.';
        db[1] = b'0' + dec as u8;
        push_bytes(out, &mut len, core::str::from_utf8(&db[..2]).unwrap_or(""));
        push_bytes(out, &mut len, " MB/s");
    }
    buf_as_str(out, len)
}

/// 叠加热度底的单元格文字：`pct` 越高底色越明显（ADR-835 进程表 / 最新进程表）。
fn paint_heat_text<T: PixelTarget>(
    t: &mut T,
    cell: Rect,
    text: &str,
    pct: u8,
    base: u32,
    color: u32,
    right: bool,
) {
    if pct > 0 {
        let alpha = if pct >= 60 {
            0x38
        } else if pct >= 30 {
            0x20
        } else {
            0x10
        };
        blend_rect(
            t,
            rect(cell.origin.x.0, cell.origin.y.0 + 3, cell.w.0, 20),
            argb(alpha, base & 0x00FF_FFFF),
        );
    }
    if right {
        draw_text_right(
            t,
            cell.origin.x.0 + cell.w.0.saturating_sub(4),
            cell.origin.y.0 + 5,
            text,
            color,
            1,
        );
    } else {
        draw_text(t, cell.origin.x.0 + 4, cell.origin.y.0 + 5, text, color, 1);
    }
}

fn paint_gauge_card<T: PixelTarget>(
    t: &mut T,
    r: Rect,
    title: &str,
    value: &str,
    sub: &str,
    color: u32,
    hist: &[u8],
    max: u16,
    hovered: bool,
) {
    fill_round(t, r, 10, C_BG2);
    // ADR-847：顶部五卡可点击跳转性能选项，悬停用卡片语义色描边给出可点反馈。
    stroke_round(
        t,
        r,
        10,
        1,
        if hovered {
            argb(0xB0, color & 0x00FF_FFFF)
        } else {
            C_LINE
        },
        false,
    );
    let x = r.origin.x.0 + 10;
    fill_circle(t, x + 3, r.origin.y.0 + 11, 3, color);
    draw_text(t, x + 12, r.origin.y.0 + 4, title, C_TX2, 1);
    // 迷你趋势图放在标题行右侧，避免与大字读数 / 副标题叠字。
    if r.w.0 > 170 {
        let sr = rect(r.origin.x.0 + r.w.0 - 72, r.origin.y.0 + 3, 62, 14);
        paint_sparkline(t, sr, hist, max, color);
    }
    let vfont = if text_w(value, 2) + 16 > r.w.0.saturating_sub(20) {
        1
    } else {
        2
    };
    draw_text_clipped(
        t,
        x,
        r.origin.y.0 + if vfont == 2 { 17 } else { 24 },
        value,
        C_TX,
        vfont,
        Some(r.origin.x.0 + r.w.0.saturating_sub(8)),
    );
    draw_text_clipped(
        t,
        x,
        r.origin.y.0 + 47,
        sub,
        C_TX3,
        1,
        Some(r.origin.x.0 + r.w.0.saturating_sub(8)),
    );
}

/// 绘制进程行内的小状态 pill（ADR-845：效率模式 / 观察 / 规则）；返回 pill 宽度。
fn mon_pill<T: PixelTarget>(t: &mut T, x: u16, y: u16, label: &str, fg: u32, bg: u32) -> u16 {
    let w = text_w(label, 1) + 8;
    blend_round(t, rect(x, y, w, 16), 4, bg);
    draw_text(t, x + 4, y + 1, label, fg, 1);
    w
}

fn paint_monitor_procs<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let body = d.monitor_body_rect();
    let wide = d.monitor_wide();
    let m = &d.monitor;
    let accent = accent_rgb(d.accent);

    if wide {
        // ---- 顶部 5 张仪表卡（ADR-835，对齐 Argus 截图 1）----
        let mut b0 = [0u8; 16];
        let cpu_s = if m.is_live() {
            fmt_u8_pct(m.cpu_now(), &mut b0)
        } else {
            "55%"
        };
        let cpu_sub = if m.is_live() { "实时读数" } else { "3.81 GHz · 60°C · 76 W" };
        paint_gauge_card(
            t,
            d.monitor_proc_gauge_rect(0),
            "CPU",
            cpu_s,
            cpu_sub,
            accent,
            &m.hist_cpu()[..],
            100,
            d.hover_is(d.monitor_proc_gauge_rect(0)),
        );
        let mut b1 = [0u8; 32];
        let mem_s = if m.is_live() {
            fmt_mem_mib(m.mem_used_mib(), m.mem_total_mib(), &mut b1)
        } else {
            "13.3 / 32.0 GB"
        };
        let mut b1b = [0u8; 16];
        let mem_sub = fmt_u8_pct(m.mem_now(), &mut b1b);
        paint_gauge_card(
            t,
            d.monitor_proc_gauge_rect(1),
            "内存",
            mem_s,
            mem_sub,
            rgb(0xB4_8C_FF),
            &m.hist_mem()[..],
            100,
            d.hover_is(d.monitor_proc_gauge_rect(1)),
        );
        paint_gauge_card(
            t,
            d.monitor_proc_gauge_rect(2),
            "磁盘",
            "3.3 MB/s",
            "活动 4% · 演示",
            C_WARN,
            &MOCK_DISK_MBS_HIST[..],
            100,
            d.hover_is(d.monitor_proc_gauge_rect(2)),
        );
        paint_gauge_card(
            t,
            d.monitor_proc_gauge_rect(3),
            "网络",
            "22.1 MB/s",
            "收 13.2 · 发 8.9 MB/s",
            C_GREEN,
            &MOCK_NET_HIST[..],
            100,
            d.hover_is(d.monitor_proc_gauge_rect(3)),
        );
        paint_gauge_card(
            t,
            d.monitor_proc_gauge_rect(4),
            "GPU",
            "37%",
            "52°C · 25 W · 演示",
            rgb(0xF4_72_B6),
            &MOCK_DEV_HIST[6][..],
            100,
            d.hover_is(d.monitor_proc_gauge_rect(4)),
        );
    }

    // ADR-842 / ADR-843：主进程表是透明卡片（仅保留 10px 圆角描边，不在卡片背后铺底色），
    // 与右侧本机配置栏同顶同底；空表区域与正文底同色。
    let card = d.monitor_proc_card_rect();
    stroke_round(t, card, 10, 1, C_LINE, false);

    let heads6 = ["名称", "CPU", "内存", "线程", "状态", "PID"];
    let heads11 = [
        "名称", "CPU", "内存", "磁盘读", "磁盘写", "I/O", "GPU", "网络", "线程", "状态", "PID",
    ];
    let pid_col = d.monitor_proc_pid_col();
    let nh = if wide { 11 } else { 6 };
    let mut h = 0usize;
    while h < nh {
        let hr = d.monitor_head_rect(h);
        let label = if wide { heads11[h] } else { heads6[h] };
        let hx = if h == 0 {
            hr.origin.x.0 + 8
        } else {
            hr.origin.x.0
        };
        let hy = hr.origin.y.0 + 2;
        draw_text(t, hx, hy, label, C_TX3, 1);
        let sortable = match h {
            0 => Some(MON_SORT_NAME),
            1 => Some(MON_SORT_CPU),
            2 => Some(MON_SORT_MEM),
            k if k == pid_col => Some(MON_SORT_PID),
            _ => None,
        };
        if let Some(k) = sortable {
            if d.monitor.sort_key == k {
                let arrow = if d.monitor.sort_asc {
                    Icon::ChevronUp
                } else {
                    Icon::ChevronDown
                };
                draw_icon(
                    t,
                    rect(hx + text_w(label, 1) + 4, hy + 4, 10, 10),
                    arrow,
                    accent,
                    false,
                );
            }
        }
        h += 1;
    }
    let h0 = d.monitor_head_rect(0);
    blend_rect(
        t,
        rect(
            card.origin.x.0 + 10,
            h0.origin.y.0 + 22,
            card.w.0.saturating_sub(20),
            1,
        ),
        C_DIVIDER,
    );

    let list = d.monitor_list_rect();
    let max_rows = (list.h.0 / 26) as usize;
    let n = d.monitor.row_count() as usize;
    let scroll = d.monitor.scroll as usize;
    let cpu_r = d.monitor_head_rect(1);
    let mem_r = d.monitor_head_rect(2);
    let mut shown = 0usize;
    while shown < max_rows && scroll + shown < n {
        let Some(task) = d.monitor.row_task(scroll + shown) else {
            break;
        };
        let rr = d.monitor_row_rect(shown);
        let selected = d.monitor.sel_gidx == task.gidx
            && d.monitor.sel_tid == task.tid
            && d.monitor.selected_task().is_some();
        let hov = d.hover_is(rr);
        let hl_r = rect(rr.origin.x.0, rr.origin.y.0 + 1, rr.w.0, rr.h.0.saturating_sub(2));
        if selected {
            blend_round(t, hl_r, 6, accent_soft(d.accent));
        } else if hov {
            fill_round(t, hl_r, 6, C_BG3);
        }
        let ty = rr.origin.y.0 + 5;
        let vrow = scroll + shown;
        let depth = if d.monitor.tree_active() {
            d.monitor.row_depth(vrow).min(6)
        } else {
            0
        };
        let base_x = rr.origin.x.0 + 8 + depth as u16 * 12;
        if d.monitor.row_has_children(vrow) {
            let exp = d.monitor.row_expanded(vrow);
            draw_icon(
                t,
                rect(base_x, rr.origin.y.0 + 7, 11, 11),
                if exp {
                    Icon::ChevronDown
                } else {
                    Icon::ChevronRight
                },
                C_TX2,
                false,
            );
        }
        let dot = if task.is_idle() {
            C_TX3
        } else {
            match task.state {
                TS_RUNNING => C_GREEN,
                TS_RUNNABLE => accent,
                TS_BLOCKED => C_WARN,
                _ => C_TX3,
            }
        };
        fill_circle(t, base_x + 18, rr.origin.y.0 + 13, 3, dot);
        let suspended = d.monitor.suspended_of(&task);
        let eff = d.monitor.efficiency_of(&task);
        let watch = d.monitor.watching_of(&task);
        let rule = d.monitor.rule_cpu_of(&task) || d.monitor.rule_mem_of(&task);
        // ADR-845：名称列右侧预留 pill 宽度（已暂停 / ECO / 观察 / 规则），避免盖住 CPU 列。
        let mut pills_w = 0u16;
        if eff {
            pills_w += text_w("ECO", 1) + 8 + 3;
        }
        if watch {
            pills_w += text_w("观察", 1) + 8 + 3;
        }
        if rule {
            pills_w += text_w("规则", 1) + 8 + 3;
        }
        let name_limit = if task.is_protected() {
            cpu_r.origin.x.0.saturating_sub(18)
        } else if pills_w > 0 {
            cpu_r.origin.x.0.saturating_sub(4 + pills_w + 2)
        } else {
            cpu_r.origin.x.0.saturating_sub(4)
        };
        draw_text_clipped(
            t,
            base_x + 26,
            ty,
            task.name(),
            C_TX,
            1,
            Some(name_limit),
        );
        if pills_w > 0 && !task.is_protected() {
            let mut px = cpu_r.origin.x.0.saturating_sub(4 + pills_w);
            let py = rr.origin.y.0 + 5;
            if eff {
                px += mon_pill(t, px, py, "ECO", accent, argb(0x30, accent)) + 3;
            }
            if watch {
                px += mon_pill(t, px, py, "观察", C_GREEN, argb(0x26, C_GREEN)) + 3;
            }
            if rule {
                let _ = mon_pill(t, px, py, "规则", C_WARN, argb(0x26, C_WARN));
            }
        }
        if task.is_protected() {
            draw_icon(
                t,
                rect(
                    cpu_r.origin.x.0.saturating_sub(15),
                    rr.origin.y.0 + 7,
                    12,
                    12,
                ),
                Icon::Shield,
                C_WARN,
                false,
            );
        }
        // CPU（热度底）
        let cpu_pct = (task.cpu_permille / 10).min(100) as u8;
        let mut cb = [0u8; 20];
        let mut cl = 0usize;
        let mut t10 = [0u8; 16];
        push_bytes(&mut cb, &mut cl, fmt_tenths(task.cpu_permille, &mut t10));
        push_bytes(&mut cb, &mut cl, "%");
        paint_heat_text(
            t,
            rect(cpu_r.origin.x.0, rr.origin.y.0, cpu_r.w.0, 26),
            buf_as_str(&cb, cl),
            cpu_pct,
            accent,
            if task.cpu_permille >= 500 { C_WARN } else { C_TX },
            false,
        );
        // 内存（热度底）
        let mem_pct = ((task.mem_kb as u64 * 100) / (512 * 1024)).min(100) as u8;
        let mut mb = [0u8; 24];
        paint_heat_text(
            t,
            rect(mem_r.origin.x.0, rr.origin.y.0, mem_r.w.0, 26),
            fmt_size_kb(task.mem_kb, &mut mb),
            mem_pct,
            rgb(0xB4_8C_FF),
            C_TX2,
            false,
        );
        if wide {
            let dr_r = d.monitor_head_rect(3);
            let dw_r = d.monitor_head_rect(4);
            let io_r = d.monitor_head_rect(5);
            let gpu_r = d.monitor_head_rect(6);
            let net_r = d.monitor_head_rect(7);
            let thr_r = d.monitor_head_rect(8);
            let st_r = d.monitor_head_rect(9);
            let pid_r = d.monitor_head_rect(10);
            let mut rb = [0u8; 20];
            let mut wb = [0u8; 20];
            if task.is_user() && !d.monitor.is_live() {
                let rd = MonitorState::mock_proc_disk_read(task.pid);
                let wr = MonitorState::mock_proc_disk_write(task.pid);
                draw_text(t, dr_r.origin.x.0, ty, fmt_rate_kbps(rd, &mut rb), C_TX2, 1);
                draw_text(t, dw_r.origin.x.0, ty, fmt_rate_kbps(wr, &mut wb), C_TX2, 1);
                let mut ib = [0u8; 20];
                draw_text(
                    t,
                    io_r.origin.x.0,
                    ty,
                    fmt_rate_kbps(rd + wr, &mut ib),
                    C_TX3,
                    1,
                );
                let gpu = MonitorState::mock_proc_gpu(task.pid);
                let mut gb = [0u8; 12];
                if gpu > 0 {
                    let mut gl = 0usize;
                    let mut nb = [0u8; 12];
                    push_bytes(&mut gb, &mut gl, fmt_u32(gpu as u32, &mut nb));
                    push_bytes(&mut gb, &mut gl, "%");
                    paint_heat_text(
                        t,
                        rect(gpu_r.origin.x.0, rr.origin.y.0, gpu_r.w.0, 26),
                        buf_as_str(&gb, gl),
                        gpu,
                        rgb(0xF4_72_B6),
                        C_TX2,
                        false,
                    );
                } else {
                    draw_text(t, gpu_r.origin.x.0, ty, "—", C_TX3, 1);
                }
                let net = MonitorState::mock_proc_net_kbps(task.pid);
                let mut ntb = [0u8; 20];
                if net > 0 {
                    draw_text(t, net_r.origin.x.0, ty, fmt_rate_kbps(net, &mut ntb), C_TX2, 1);
                } else {
                    draw_text(t, net_r.origin.x.0, ty, "—", C_TX3, 1);
                }
            } else {
                draw_text(t, dr_r.origin.x.0, ty, "—", C_TX3, 1);
                draw_text(t, dw_r.origin.x.0, ty, "—", C_TX3, 1);
                draw_text(t, io_r.origin.x.0, ty, "—", C_TX3, 1);
                draw_text(t, gpu_r.origin.x.0, ty, "—", C_TX3, 1);
                draw_text(t, net_r.origin.x.0, ty, "—", C_TX3, 1);
            }
            let mut tb = [0u8; 12];
            draw_text(
                t,
                thr_r.origin.x.0,
                ty,
                fmt_u32(task.threads as u32, &mut tb),
                C_TX2,
                1,
            );
            let st_col = if suspended {
                C_WARN
            } else if task.is_idle() {
                C_TX3
            } else {
                match task.state {
                    TS_RUNNING => C_GREEN,
                    TS_RUNNABLE => accent,
                    TS_BLOCKED => C_WARN,
                    _ => C_TX3,
                }
            };
            draw_text(
                t,
                st_r.origin.x.0,
                ty,
                if suspended { "已暂停" } else { task.state_label() },
                st_col,
                1,
            );
            if task.is_user() {
                let mut pb = [0u8; 12];
                draw_text(
                    t,
                    pid_r.origin.x.0,
                    ty,
                    fmt_u32(task.pid as u32, &mut pb),
                    C_TX2,
                    1,
                );
            } else {
                draw_text(t, pid_r.origin.x.0, ty, "—", C_TX3, 1);
            }
        } else {
            let thr_r = d.monitor_head_rect(3);
            let st_r = d.monitor_head_rect(4);
            let pid_r = d.monitor_head_rect(5);
            let mut tb = [0u8; 12];
            draw_text(
                t,
                thr_r.origin.x.0,
                ty,
                fmt_u32(task.threads as u32, &mut tb),
                C_TX2,
                1,
            );
            let st_col = if suspended {
                C_WARN
            } else if task.is_idle() {
                C_TX3
            } else {
                match task.state {
                    TS_RUNNING => C_GREEN,
                    TS_RUNNABLE => accent,
                    TS_BLOCKED => C_WARN,
                    _ => C_TX3,
                }
            };
            draw_text(
                t,
                st_r.origin.x.0,
                ty,
                if suspended { "已暂停" } else { task.state_label() },
                st_col,
                1,
            );
            if task.is_user() {
                let mut pb = [0u8; 12];
                draw_text(
                    t,
                    pid_r.origin.x.0,
                    ty,
                    fmt_u32(task.pid as u32, &mut pb),
                    C_TX2,
                    1,
                );
            } else {
                draw_text(t, pid_r.origin.x.0, ty, "—", C_TX3, 1);
            }
        }
        shown += 1;
    }
    if n == 0 {
        draw_text_center(
            t,
            list.origin.x.0 + list.w.0 / 2,
            list.origin.y.0 + 30,
            "没有可显示的任务",
            C_TX3,
            1,
        );
    }
    paint_monitor_scrollbar(d, t, list, n, max_rows, scroll);

    // 底栏：通知 / 选中详情 / 摘要 + 树状 / 优先级 / 亲和性 / 结束任务（ADR-832）。
    // ADR-836：底栏内容带垂直居中（分隔线不变，按钮/文字下移到对称位置）。
    let band = d.monitor_footer_band_rect();
    let footer_y = band.origin.y.0;
    blend_rect(
        t,
        rect(
            band.origin.x.0,
            footer_y.saturating_sub(12),
            band.w.0,
            1,
        ),
        C_DIVIDER,
    );
    let sel = d.monitor.selected_task();
    let tree_r = d.monitor_proc_btn_rect(0);
    let prio_r = d.monitor_proc_btn_rect(1);
    let aff_r = d.monitor_proc_btn_rect(2);
    paint_mon_btn(
        d,
        t,
        tree_r,
        if d.monitor.tree_on() { "树状" } else { "平铺" },
        d.monitor.tree_active(),
        true,
    );
    paint_mon_btn(d, t, prio_r, "优先级", false, sel.is_some() && !d.monitor.is_live());
    paint_mon_btn(d, t, aff_r, "亲和性", false, sel.is_some() && !d.monitor.is_live());
    let eb = d.monitor_end_btn_rect();
    paint_mon_action_btn(d, t, eb, Icon::Power, "结束任务", sel.is_some(), true);

    let text_x = body.origin.x.0 + 12;
    // ADR-847：删除本机配置侧栏后底栏文字可延伸到左侧按钮区之前。
    let text_max = tree_r.origin.x.0.saturating_sub(8);
    if d.monitor.notice_len > 0 {
        let notice = d.monitor.notice_str();
        let warn = notice.contains("不能") || notice.contains("请先") || notice.contains("拒绝");
        draw_text_clipped(
            t,
            text_x,
            footer_y + 4,
            notice,
            if warn { C_WARN } else { C_GREEN },
            1,
            Some(text_max),
        );
    } else if let Some(task) = sel {
        let mut sb = [0u8; 96];
        let mut sl = 0usize;
        let mut t1 = [0u8; 12];
        push_bytes(&mut sb, &mut sl, "PID ");
        if task.is_user() {
            push_bytes(&mut sb, &mut sl, fmt_u32(task.pid as u32, &mut t1));
        } else {
            push_bytes(&mut sb, &mut sl, "—");
        }
        push_bytes(&mut sb, &mut sl, " · 优先级 ");
        if let Some(p) = d.monitor.prio_of(&task) {
            push_bytes(&mut sb, &mut sl, MON_PRIO_LABELS[p as usize]);
        } else {
            push_bytes(&mut sb, &mut sl, "—");
        }
        push_bytes(&mut sb, &mut sl, " · 亲和性 ");
        if let Some(a) = d.monitor.aff_of(&task) {
            let mut ab = [0u8; 12];
            let al = fmt_affinity(a, &mut ab);
            push_bytes(
                &mut sb,
                &mut sl,
                core::str::from_utf8(&ab[..al]).unwrap_or("—"),
            );
        } else {
            push_bytes(&mut sb, &mut sl, "—");
        }
        draw_text_clipped(
            t,
            text_x,
            footer_y + 4,
            buf_as_str(&sb, sl),
            C_TX2,
            1,
            Some(text_max),
        );
    } else {
        let mut sb = [0u8; 96];
        let mut sl = 0usize;
        let mut t1 = [0u8; 12];
        push_bytes(&mut sb, &mut sl, "共 ");
        push_bytes(
            &mut sb,
            &mut sl,
            fmt_u32(d.monitor.tasks_total() as u32, &mut t1),
        );
        if d.monitor.truncated() {
            push_bytes(&mut sb, &mut sl, "+");
        }
        push_bytes(&mut sb, &mut sl, " 个任务 · 运行 ");
        push_bytes(
            &mut sb,
            &mut sl,
            fmt_u32(d.monitor.running_count() as u32, &mut t1),
        );
        push_bytes(&mut sb, &mut sl, " · 内核 ");
        push_bytes(
            &mut sb,
            &mut sl,
            fmt_u32(d.monitor.kernel_count() as u32, &mut t1),
        );
        push_bytes(&mut sb, &mut sl, " / 用户 ");
        push_bytes(
            &mut sb,
            &mut sl,
            fmt_u32(d.monitor.user_count() as u32, &mut t1),
        );
        draw_text_clipped(
            t,
            text_x,
            footer_y + 4,
            buf_as_str(&sb, sl),
            C_TX3,
            1,
            Some(text_max),
        );
    }
}

/// ADR-839：把 u16 网络速率历史（Rx+Tx KiB/s）归一成 0..=100 的 sparkline/折线输入。
fn scale_net_hist(m: &crate::apps::monitor::MonitorState, out: &mut [u8; MON_HIST]) {
    let rx = m.net_rx_hist();
    let tx = m.net_tx_hist();
    let mut max = 1u32;
    let mut i = 0usize;
    while i < MON_HIST {
        let v = rx[i] as u32 + tx[i] as u32;
        if v > max {
            max = v;
        }
        i += 1;
    }
    i = 0;
    while i < MON_HIST {
        let v = rx[i] as u32 + tx[i] as u32;
        out[i] = (v * 100 / max).min(100) as u8;
        i += 1;
    }
}

fn hex_digit(n: u8) -> u8 {
    if n < 10 {
        b'0' + n
    } else {
        b'A' + (n - 10)
    }
}

fn fmt_ip4<'a>(ip: &[u8; 4], out: &'a mut [u8; 24]) -> &'a str {
    let mut l = 0usize;
    let mut i = 0usize;
    while i < 4 {
        if i > 0 {
            out[l] = b'.';
            l += 1;
        }
        let mut b = [0u8; 12];
        let s = fmt_u32(ip[i] as u32, &mut b);
        push_bytes(out, &mut l, s);
        i += 1;
    }
    buf_as_str(out, l)
}

fn fmt_mac6<'a>(mac: &[u8; 6], out: &'a mut [u8; 32]) -> &'a str {
    let mut l = 0usize;
    let mut i = 0usize;
    while i < 6 {
        if i > 0 {
            out[l] = b':';
            l += 1;
        }
        out[l] = hex_digit(mac[i] >> 4);
        l += 1;
        out[l] = hex_digit(mac[i] & 0x0F);
        l += 1;
        i += 1;
    }
    buf_as_str(out, l)
}

/// 性能页 live 模式 4 张仪表卡（CPU / 内存 / 根卷 / 网络；全部来自内核快照）。
fn paint_monitor_perf_cards_live<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let m = &d.monitor;
    let c0 = d.monitor_perf_card_rect(0);
    let c1 = d.monitor_perf_card_rect(1);
    let c2 = d.monitor_perf_card_rect(2);
    let c3 = d.monitor_perf_card_rect(3);
    let mut b0 = [0u8; 16];
    let cpu_s = fmt_u8_pct(m.cpu_now(), &mut b0);
    paint_perf_card(
        t,
        c0,
        "CPU",
        cpu_s,
        "",
        Some(&m.hist_cpu()[..]),
        accent_rgba(d.accent),
        Some(m.cores()),
    );
    let mut b1 = [0u8; 32];
    let mem_s = fmt_mem_mib(m.mem_used_mib(), m.mem_total_mib(), &mut b1);
    paint_perf_card(
        t,
        c1,
        "内存",
        mem_s,
        "",
        Some(&m.hist_mem()[..]),
        C_GREEN,
        None,
    );
    if m.root_mounted() && m.root_total_kib() > 0 {
        let pct = ((m.root_used_kib() as u64 * 100) / m.root_total_kib() as u64).min(100) as u8;
        let mut b2 = [0u8; 16];
        let disk_s = fmt_u8_pct(pct, &mut b2);
        let mut sb = [0u8; 48];
        let mut sl = 0usize;
        push_bytes(&mut sb, &mut sl, "已用 ");
        let mut kb = [0u8; 24];
        push_bytes(&mut sb, &mut sl, fmt_size_kb(m.root_used_kib(), &mut kb));
        push_bytes(&mut sb, &mut sl, " / ");
        push_bytes(
            &mut sb,
            &mut sl,
            fmt_size_kb(m.root_total_kib(), &mut kb),
        );
        paint_perf_card(
            t,
            c2,
            "磁盘",
            disk_s,
            buf_as_str(&sb, sl),
            Some(&m.hist_disk()[..]),
            C_WARN,
            None,
        );
    } else {
        paint_perf_card(
            t,
            c2,
            "磁盘",
            "—",
            "根卷未挂载",
            Some(&m.hist_disk()[..]),
            C_WARN,
            None,
        );
    }
    let mut nh = [0u8; MON_HIST];
    scale_net_hist(m, &mut nh);
    if m.net_present() {
        let total = (m.net_rx_kib() as u32).saturating_add(m.net_tx_kib() as u32);
        let mut rb = [0u8; 20];
        let rate_s = fmt_rate_kbps(total, &mut rb);
        let mut sb = [0u8; 48];
        let mut sl = 0usize;
        let mut xb = [0u8; 20];
        push_bytes(&mut sb, &mut sl, "收 ");
        push_bytes(
            &mut sb,
            &mut sl,
            fmt_rate_kbps(m.net_rx_kib() as u32, &mut xb),
        );
        push_bytes(&mut sb, &mut sl, " 发 ");
        push_bytes(
            &mut sb,
            &mut sl,
            fmt_rate_kbps(m.net_tx_kib() as u32, &mut xb),
        );
        paint_perf_card(
            t,
            c3,
            "网络",
            rate_s,
            buf_as_str(&sb, sl),
            Some(&nh[..]),
            rgb(0x60_A5_FA),
            None,
        );
    } else {
        paint_perf_card(
            t,
            c3,
            "网络",
            "—",
            "未检测到网络设备",
            None,
            rgb(0x60_A5_FA),
            None,
        );
    }
    let _ = c3;
}

fn paint_monitor_perf_cards<T: PixelTarget>(d: &Desktop, t: &mut T) {
    if d.monitor.perf_live() {
        paint_monitor_perf_cards_live(d, t);
        return;
    }
    let m = &d.monitor;
    let c0 = d.monitor_perf_card_rect(0);
    let c1 = d.monitor_perf_card_rect(1);
    let c2 = d.monitor_perf_card_rect(2);
    let c3 = d.monitor_perf_card_rect(3);
    let c4 = d.monitor_perf_card_rect(4);
    let hl = (m.hist_len() as usize).min(MON_HIST);

    let mut b0 = [0u8; 16];
    let cpu_s = fmt_u8_pct(m.cpu_now(), &mut b0);
    paint_perf_card(
        t,
        c0,
        "CPU",
        cpu_s,
        "",
        Some(&m.hist_cpu()[MON_HIST - hl..]),
        accent_rgba(d.accent),
        Some(m.cores()),
    );

    let mut b1 = [0u8; 32];
    let mem_s = fmt_mem_mib(m.mem_used_mib(), m.mem_total_mib(), &mut b1);
    paint_perf_card(
        t,
        c1,
        "内存",
        mem_s,
        "",
        Some(&m.hist_mem()[MON_HIST - hl..]),
        C_GREEN,
        None,
    );

    if m.disk_known() {
        let mut b2 = [0u8; 16];
        let disk_s = fmt_u8_pct(m.disk_used_pct(), &mut b2);
        let mut sub2 = [0u8; 32];
        let mut s2l = 0usize;
        let mut dt = [0u8; 32];
        push_bytes(&mut sub2, &mut s2l, "已用 ");
        push_bytes(
            &mut sub2,
            &mut s2l,
            fmt_capacity_mib(m.disk_used_mib(), m.disk_total_mib(), &mut dt),
        );
        paint_perf_card(
            t,
            c2,
            "磁盘",
            disk_s,
            buf_as_str(&sub2, s2l),
            Some(&m.hist_disk()[MON_HIST - hl..]),
            C_WARN,
            None,
        );
    } else {
        paint_perf_card(
            t,
            c2,
            "磁盘",
            "—",
            "根卷用量未知",
            Some(&m.hist_disk()[MON_HIST - hl..]),
            C_WARN,
            None,
        );
    }

    let mut b3 = [0u8; 24];
    let mut l3 = 0usize;
    let mut tn = [0u8; 16];
    push_bytes(&mut b3, &mut l3, fmt_tenths(mock_net_tenths_mbps(), &mut tn));
    push_bytes(&mut b3, &mut l3, " MB/s");
    paint_perf_card(
        t,
        c3,
        "网络",
        buf_as_str(&b3, l3),
        "演示数据",
        Some(&MOCK_NET_HIST[..]),
        rgb(0x60_A5_FA),
        None,
    );

    let mut b4 = [0u8; 16];
    let mut l4 = 0usize;
    let mut tg = [0u8; 12];
    push_bytes(
        &mut b4,
        &mut l4,
        fmt_u32(MOCK_GPU_HIST[MON_HIST - 1] as u32, &mut tg),
    );
    push_bytes(&mut b4, &mut l4, "°C");
    paint_perf_card(
        t,
        c4,
        "GPU 温度",
        buf_as_str(&b4, l4),
        "演示数据",
        Some(&MOCK_GPU_HIST[..]),
        C_WARN,
        None,
    );
}

/// 性能页设备语义色（10 项设备与旧 4 项 live 配色一致扩展）。
fn perf_dev_color(accent: u32, i: usize) -> u32 {
    match i {
        0 => accent,
        1 => rgb(0xB4_8C_FF),
        2 | 3 => C_WARN,
        4 => C_GREEN,
        5 => rgb(0x60_A5_FA),
        6 | 7 => rgb(0xF4_72_B6),
        8 => rgb(0x4F_D1_C5),
        _ => C_GREEN,
    }
}

fn paint_perf_stat_box<T: PixelTarget>(t: &mut T, cell: Rect, label: &str, value: &str) {
    fill_round(t, cell, 8, C_BG2);
    stroke_round(t, cell, 8, 1, C_LINE, false);
    let ty = cell.origin.y.0 + cell.h.0.saturating_sub(28) / 2;
    draw_text_clipped(
        t,
        cell.origin.x.0 + 10,
        ty,
        label,
        C_TX3,
        1,
        Some(cell.origin.x.0 + cell.w.0.saturating_sub(6)),
    );
    draw_text_clipped(
        t,
        cell.origin.x.0 + 10,
        ty + 14,
        value,
        C_TX,
        1,
        Some(cell.origin.x.0 + cell.w.0.saturating_sub(6)),
    );
}

/// 性能页概览底部规格网格：固定 6px 列/行间距，首列贴左缘、末列贴右缘，
/// 首行贴顶缘、末行贴底缘，保证外框与上方图表卡片同宽对齐（ADR-854）。
const PERF_STAT_GAP: u16 = 6;

fn perf_stat_grid_rect(stats: Rect, idx: usize, rows_n: u16) -> Rect {
    const COLS: u16 = 4;
    let rows_n = rows_n.max(1);
    let gap_x = PERF_STAT_GAP * (COLS - 1);
    let gap_y = PERF_STAT_GAP * (rows_n - 1);
    let cell_w = stats.w.0.saturating_sub(gap_x) / COLS;
    let cell_h = stats.h.0.saturating_sub(gap_y) / rows_n;
    // 像素余数归最后一列 / 最后一行，确保网格右缘、底缘严格落在 stats 外框上。
    let rem_w = stats.w.0.saturating_sub(gap_x + cell_w * COLS);
    let rem_h = stats.h.0.saturating_sub(gap_y + cell_h * rows_n);
    let col = (idx as u16) % COLS;
    let row = (idx as u16) / COLS;
    rect(
        stats.origin.x.0 + col * (cell_w + PERF_STAT_GAP),
        stats.origin.y.0 + row * (cell_h + PERF_STAT_GAP),
        cell_w + if col + 1 == COLS { rem_w } else { 0 },
        cell_h + if row + 1 == rows_n { rem_h } else { 0 },
    )
}

/// 性能页概览底部 4×2 规格格（live 实时项用）。
fn paint_perf_stat_cell<T: PixelTarget>(
    t: &mut T,
    stats: Rect,
    idx: usize,
    label: &str,
    value: &str,
) {
    let cell = perf_stat_grid_rect(stats, idx, 2);
    paint_perf_stat_box(t, cell, label, value);
}

/// 演示设备静态规格格：≤8 项 2 行，>8 项 3 行。
fn paint_static_stats_grid<T: PixelTarget>(
    t: &mut T,
    stats: Rect,
    items: &[(&'static str, &'static str)],
) {
    let n = items.len().min(12);
    let rows_n = if n > 8 { 3u16 } else { 2u16 };
    let mut s = 0usize;
    while s < n {
        let cell = perf_stat_grid_rect(stats, s, rows_n);
        paint_perf_stat_box(t, cell, items[s].0, items[s].1);
        s += 1;
    }
}

struct PerfHoverSeries<'a> {
    label: &'a str,
    vals: &'a [u8],
    color: u32,
    unit: &'a str,
}

/// ADR-847：图表悬停——垂直十字线、各曲线高亮圆点、时间偏移与数值浮层。
fn paint_chart_hover<T: PixelTarget>(
    d: &Desktop,
    t: &mut T,
    chart: Rect,
    plot: Rect,
    series: &[PerfHoverSeries],
    max: u16,
) {
    if d.monitor_perf_chart_hover_rect(d.ptr.0, d.ptr.1) != Some(chart)
        || series.is_empty()
        || plot.w.0 < 2
    {
        return;
    }
    let n = series.len().min(4);
    let px = d
        .ptr
        .0
        .clamp(plot.origin.x.0, plot.origin.x.0 + plot.w.0 - 1);
    let col = px - plot.origin.x.0;
    let x = plot.origin.x.0 + col;
    // 十字线：半透明白，落在绘图区内。
    blend_rect(
        t,
        rect(x, plot.origin.y.0, 1, plot.h.0),
        argb(0x78, 0xE6_ED_F7),
    );
    let m = max.max(1) as i64;
    let top = plot.origin.y.0 as i64 * 256 + CURVE_HALF_Q8;
    let bottom = (plot.origin.y.0 + plot.h.0) as i64 * 256 - CURVE_HALF_Q8;
    let span = bottom - top;
    let mut vqs = [0u32; 4];
    let mut vbuf = [[0u8; 20]; 4];
    let mut vlen = [0usize; 4];
    let mut k = 0usize;
    while k < n {
        let vq = hist_curve_value_q8(series[k].vals, col, plot.w.0, max as u32);
        vqs[k] = vq;
        let yq = bottom - (span * vq as i64) / (m * 256);
        let y = (yq >> 8).clamp(plot.origin.y.0 as i64, (plot.origin.y.0 + plot.h.0) as i64) as u16;
        // 高亮圆点：白环 + 曲线色心（参考 Argus 交点圆点）。
        fill_circle(t, x, y, 5, C_WHITE);
        fill_circle(t, x, y, 3, series[k].color);
        let mut nb = [0u8; 12];
        let s = fmt_u32(vq >> 8, &mut nb);
        push_bytes(&mut vbuf[k], &mut vlen[k], s);
        if series[k].unit != "%" {
            push_bytes(&mut vbuf[k], &mut vlen[k], " ");
        }
        push_bytes(&mut vbuf[k], &mut vlen[k], series[k].unit);
        k += 1;
    }
    // 时间偏移：把像素列映射回 39 秒历史（缓冲区 40 拍，最新一拍=现在）。
    let span_cols = plot.w.0.saturating_sub(1).max(1) as u32;
    let secs = (span_cols.saturating_sub(col as u32) * (MON_HIST as u32 - 1)) / span_cols;
    let mut hb = [0u8; 24];
    let mut hl = 0usize;
    if secs == 0 {
        push_bytes(&mut hb, &mut hl, "现在");
    } else {
        let mut nb = [0u8; 12];
        push_bytes(&mut hb, &mut hl, fmt_u32(secs, &mut nb));
        push_bytes(&mut hb, &mut hl, " 秒前");
    }
    let hdr = buf_as_str(&hb, hl);
    let mut maxw = text_w(hdr, 1);
    k = 0;
    while k < n {
        let row_w = 10 + 16 + text_w(series[k].label, 1) + 14
            + text_w(buf_as_str(&vbuf[k], vlen[k]), 1);
        if row_w > maxw {
            maxw = row_w;
        }
        k += 1;
    }
    let tw = (maxw + 20).min(280);
    let th = 32 + (n as u16) * 16;
    let mut tx = x + 12;
    if tx + tw > chart.origin.x.0 + chart.w.0.saturating_sub(6) {
        tx = x.saturating_sub(tw + 12);
    }
    tx = tx.clamp(
        chart.origin.x.0 + 6,
        (chart.origin.x.0 + chart.w.0).saturating_sub(6 + tw),
    );
    let ty = (chart.origin.y.0 + 6).min(
        (chart.origin.y.0 + chart.h.0).saturating_sub(6 + th),
    );
    let tip = rect(tx, ty, tw, th);
    fill_round(t, tip, 8, rgb(0x20_28_38));
    stroke_round(t, tip, 8, 1, C_LINE, false);
    draw_text(t, tx + 10, ty + 8, hdr, C_TX2, 1);
    k = 0;
    while k < n {
        let ry = ty + 24 + k as u16 * 16;
        fill_round(t, rect(tx + 10, ry + 5, 10, 2), 1, series[k].color);
        draw_text(t, tx + 26, ry, series[k].label, C_TX2, 1);
        draw_text_right(
            t,
            tx + tw.saturating_sub(10),
            ry,
            buf_as_str(&vbuf[k], vlen[k]),
            C_TX,
            1,
        );
        k += 1;
    }
}

/// 性能页共用标题栏：设备名 + 概览/详情分段 + 右侧型号标签（ADR-847）。
fn paint_perf_header<T: PixelTarget>(d: &Desktop, t: &mut T, dev_i: usize) {
    let p = d.monitor_perf_panel_rect();
    let m = &d.monitor;
    let dev = &MOCK_DEVICES[dev_i.min(MOCK_DEV_COUNT - 1)];
    draw_text(t, p.origin.x.0 + 4, p.origin.y.0, dev.name, C_TX, 2);
    let seg = d.monitor_perf_view_rect();
    segmented(t, seg, &["概览", "详情"], m.perf_view() as usize, d.accent);
    // 型号标签：详情页档案字段以演示模式呈现，明确加「演示」后缀。
    let mut cb = [0u8; 96];
    let mut cl = 0usize;
    push_bytes(&mut cb, &mut cl, dev.detail.chip);
    push_bytes(&mut cb, &mut cl, " · 演示");
    let chip_s = buf_as_str(&cb, cl);
    let cw = (text_w(chip_s, 1) + 18).min(p.origin.x.0 + p.w.0 - p.origin.x.0 - 20);
    let cr = rect(
        p.origin.x.0 + p.w.0 - cw,
        p.origin.y.0,
        cw,
        26,
    );
    fill_round(t, cr, 13, C_BG3);
    stroke_round(t, cr, 13, 1, C_LINE, false);
    draw_text_clipped(
        t,
        cr.origin.x.0 + 9,
        cr.origin.y.0 + 7,
        chip_s,
        C_TX2,
        1,
        Some(cr.origin.x.0 + cr.w.0.saturating_sub(8)),
    );
}

/// 性能页左侧统一 10 项设备栏（ADR-847：live 时 CPU/内存/根卷/网络取实时值，其余演示）。
fn paint_perf_rail<T: PixelTarget>(d: &Desktop, t: &mut T, net_hist: &[u8; MON_HIST]) {
    let m = &d.monitor;
    let accent = accent_rgb(d.accent);
    let dev_i = m.perf_dev() as usize;
    let mut i = 0usize;
    while i < MOCK_DEV_COUNT {
        let it = &MOCK_DEVICES[i];
        let r = d.monitor_perf_dev_rect(i);
        let card = rect(
            r.origin.x.0,
            r.origin.y.0,
            r.w.0,
            r.h.0.saturating_sub(4),
        );
        let col = perf_dev_color(accent, i);
        if i == dev_i {
            blend_round(t, card, 8, accent_soft(d.accent));
            stroke_round(t, card, 8, 1, accent_rgba(d.accent), false);
        } else if d.hover_is(r) {
            fill_round(t, card, 8, C_BG3);
        }
        let mut vb = [0u8; 40];
        let mut vlen = 0usize;
        let mut sb = [0u8; 48];
        let mut slen = 0usize;
        if !m.perf_live() {
            push_bytes(&mut vb, &mut vlen, it.value);
            push_bytes(&mut sb, &mut slen, it.sub);
        } else {
            match i {
                0 => {
                    let mut pb = [0u8; 16];
                    push_bytes(&mut vb, &mut vlen, fmt_u8_pct(m.cpu_now(), &mut pb));
                    push_bytes(&mut sb, &mut slen, "实时 · ");
                    let mut nb = [0u8; 12];
                    push_bytes(&mut sb, &mut slen, fmt_u32(m.cores_online() as u32, &mut nb));
                    push_bytes(&mut sb, &mut slen, " 核");
                }
                1 => {
                    let mut mb = [0u8; 32];
                    push_bytes(
                        &mut vb,
                        &mut vlen,
                        fmt_mem_mib(m.mem_used_mib(), m.mem_total_mib(), &mut mb),
                    );
                    let mut pb = [0u8; 16];
                    push_bytes(&mut sb, &mut slen, fmt_u8_pct(m.mem_now(), &mut pb));
                }
                2 => {
                    if m.root_mounted() && m.root_total_kib() > 0 {
                        let pct = ((m.root_used_kib() as u64 * 100)
                            / m.root_total_kib() as u64)
                            .min(100) as u8;
                        let mut pb = [0u8; 16];
                        push_bytes(&mut vb, &mut vlen, fmt_u8_pct(pct, &mut pb));
                        push_bytes(
                            &mut sb,
                            &mut slen,
                            if m.root_read_only() { "根卷 · 只读" } else { "根卷 · 可读写" },
                        );
                    } else {
                        push_bytes(&mut vb, &mut vlen, "—");
                        push_bytes(&mut sb, &mut slen, "根卷未挂载");
                    }
                }
                4 => {
                    if m.net_present() {
                        let total = (m.net_rx_kib() as u32).saturating_add(m.net_tx_kib() as u32);
                        let mut rb = [0u8; 20];
                        push_bytes(&mut vb, &mut vlen, fmt_rate_kbps(total, &mut rb));
                        push_bytes(&mut sb, &mut slen, "实时 · 收 / 发");
                    } else {
                        push_bytes(&mut vb, &mut vlen, "—");
                        push_bytes(&mut sb, &mut slen, "未检测到网卡");
                    }
                }
                _ => {
                    push_bytes(&mut vb, &mut vlen, it.value);
                    push_bytes(&mut sb, &mut slen, it.sub);
                }
            }
        }
        draw_text_clipped(
            t,
            card.origin.x.0 + 10,
            card.origin.y.0 + 4,
            it.name,
            if i == dev_i { C_TX } else { C_TX2 },
            1,
            Some(card.origin.x.0 + card.w.0.saturating_sub(60)),
        );
        draw_text_clipped(
            t,
            card.origin.x.0 + 10,
            card.origin.y.0 + 17,
            buf_as_str(&vb, vlen),
            col,
            1,
            Some(card.origin.x.0 + card.w.0.saturating_sub(60)),
        );
        draw_text_clipped(
            t,
            card.origin.x.0 + 10,
            card.origin.y.0 + 32,
            buf_as_str(&sb, slen),
            C_TX3,
            1,
            Some(card.origin.x.0 + card.w.0.saturating_sub(8)),
        );
        let sv: &[u8] = match i {
            0 => &m.hist_cpu()[..],
            1 => &m.hist_mem()[..],
            2 => {
                if m.perf_live() {
                    &m.hist_disk()[..]
                } else {
                    &MOCK_DEV_HIST[2][..]
                }
            }
            4 => {
                if m.perf_live() {
                    &net_hist[..]
                } else {
                    &MOCK_DEV_HIST[4][..]
                }
            }
            _ => &MOCK_DEV_HIST[i][..],
        };
        let sr = rect(
            card.origin.x.0 + card.w.0.saturating_sub(52),
            card.origin.y.0 + 10,
            44,
            20,
        );
        paint_sparkline(t, sr, sv, 100, col);
        i += 1;
    }
}

/// 性能页概览：统一主曲线 + 实时/演示规格网格（ADR-847）。
fn paint_perf_overview<T: PixelTarget>(
    d: &Desktop,
    t: &mut T,
    dev_i: usize,
    net_hist: &[u8; MON_HIST],
) {
    let m = &d.monitor;
    let accent = accent_rgb(d.accent);
    let dev = &MOCK_DEVICES[dev_i];
    let col = perf_dev_color(accent, dev_i);
    let ch = d.monitor_perf_chart_rect();
    let plot = d.monitor_perf_overview_plot_rect();
    fill_round(t, ch, 10, C_BG2);
    stroke_round(t, ch, 10, 1, C_LINE, false);

    let vals: &[u8] = match dev_i {
        0 => &m.hist_cpu()[..],
        1 => &m.hist_mem()[..],
        2 => {
            if m.perf_live() {
                &m.hist_disk()[..]
            } else {
                mock_device_hist(2)
            }
        }
        4 => {
            if m.perf_live() {
                &net_hist[..]
            } else {
                mock_device_hist(4)
            }
        }
        i => mock_device_hist(i as u8),
    };
    let series_label = match dev_i {
        0 => "总利用率",
        1 => "内存使用率",
        2 => {
            if m.perf_live() {
                "已用占比"
            } else {
                "活动时间"
            }
        }
        4 => {
            if m.perf_live() {
                "网络吞吐（相对峰值）"
            } else {
                dev.detail.chart_a.0
            }
        }
        _ => dev.detail.chart_a.0,
    };
    // 图例（左上）与 CPU 内核虚线（演示派生）。
    let lx = ch.origin.x.0 + 12;
    let ly = ch.origin.y.0 + 7;
    fill_circle(t, lx + 4, ly + 6, 3, col);
    let mut pv = [0u8; 16];
    let last = *vals.last().unwrap_or(&0);
    let mut lb = [0u8; 64];
    let mut ll = 0usize;
    push_bytes(&mut lb, &mut ll, series_label);
    push_bytes(&mut lb, &mut ll, " ");
    push_bytes(&mut lb, &mut ll, fmt_u8_pct(last, &mut pv));
    draw_text(t, lx + 12, ly, buf_as_str(&lb, ll), C_TX2, 1);

    let mut kern = [0u8; MON_HIST];
    if dev_i == 0 {
        let mut k = 0usize;
        while k < MON_HIST {
            kern[k] = (vals[k] as u16 * 55 / 100) as u8;
            k += 1;
        }
        let x2 = lx + 12 + text_w(buf_as_str(&lb, ll), 1) + 16;
        fill_round(t, rect(x2, ly + 5, 5, 2), 1, C_WARN);
        fill_round(t, rect(x2 + 7, ly + 5, 5, 2), 1, C_WARN);
        let mut kb = [0u8; 40];
        let mut kl = 0usize;
        push_bytes(&mut kb, &mut kl, "内核（演示） ");
        let mut kv = [0u8; 16];
        push_bytes(&mut kb, &mut kl, fmt_u8_pct(kern[MON_HIST - 1], &mut kv));
        draw_text(t, x2 + 16, ly, buf_as_str(&kb, kl), C_TX2, 1);
    }

    // 网格与 Y 轴刻度（100%..0%），X 轴 40/20/0 秒。
    let mut g = 0u16;
    while g <= 4 {
        let gy = plot.origin.y.0 + plot.h.0 * g / 4;
        blend_rect(t, rect(plot.origin.x.0, gy, plot.w.0, 1), C_DIVIDER);
        let pct = 100u32.saturating_sub(g as u32 * 25);
        let mut nb = [0u8; 12];
        let mut o = [0u8; 12];
        let mut ol = 0usize;
        for &c in fmt_u32(pct, &mut nb).as_bytes() {
            o[ol] = c;
            ol += 1;
        }
        o[ol] = b'%';
        ol += 1;
        draw_text_right(
            t,
            ch.origin.x.0 + 38,
            gy.saturating_sub(5),
            core::str::from_utf8(&o[..ol]).unwrap_or("0%"),
            C_TX3,
            1,
        );
        g += 1;
    }
    // 垂直网格（4 等分）。
    g = 1;
    while g < 4 {
        let gx = plot.origin.x.0 + plot.w.0 * g / 4;
        blend_rect(t, rect(gx, plot.origin.y.0, 1, plot.h.0), C_DIVIDER);
        g += 1;
    }
    paint_series(t, plot, vals, 100, col, true, false);
    if dev_i == 0 {
        paint_series(t, plot, &kern, 100, C_WARN, false, true);
        let hover = [
            PerfHoverSeries {
                label: series_label,
                vals,
                color: col,
                unit: "%",
            },
            PerfHoverSeries {
                label: "内核（演示）",
                vals: &kern,
                color: C_WARN,
                unit: "%",
            },
        ];
        paint_chart_hover(d, t, ch, plot, &hover, 100);
    } else {
        let hover = [PerfHoverSeries {
            label: series_label,
            vals,
            color: col,
            unit: "%",
        }];
        paint_chart_hover(d, t, ch, plot, &hover, 100);
    }
    draw_text(
        t,
        plot.origin.x.0,
        plot.origin.y.0 + plot.h.0 + 4,
        "40 秒",
        C_TX3,
        1,
    );
    draw_text_center(
        t,
        plot.origin.x.0 + plot.w.0 / 2,
        plot.origin.y.0 + plot.h.0 + 4,
        "20 秒",
        C_TX3,
        1,
    );
    draw_text_right(
        t,
        plot.origin.x.0 + plot.w.0,
        plot.origin.y.0 + plot.h.0 + 4,
        "0",
        C_TX3,
        1,
    );

    let stats = d.monitor_perf_stats_rect();
    if m.perf_live() && (dev_i == 0 || dev_i == 1 || dev_i == 2 || dev_i == 4) {
        let mut b = [0u8; 24];
        let mut t1 = [0u8; 12];
        match dev_i {
            0 => {
                let cores = fmt_u32(m.cores_online() as u32, &mut t1);
                paint_perf_stat_cell(t, stats, 0, "在线核心", cores);
                let mut pb = [0u8; 16];
                let cpu = fmt_u8_pct(m.cpu_now(), &mut pb);
                paint_perf_stat_cell(t, stats, 1, "当前总占用", cpu);
                let mut mb = [0u8; 32];
                let mem = fmt_mem_mib(m.mem_used_mib(), m.mem_total_mib(), &mut mb);
                paint_perf_stat_cell(t, stats, 2, "内存用量", mem);
                let mut mp = [0u8; 16];
                let mpct = fmt_u8_pct(m.mem_used_pct(), &mut mp);
                paint_perf_stat_cell(t, stats, 3, "内存使用率", mpct);
                paint_perf_stat_cell(
                    t,
                    stats,
                    4,
                    "根卷状态",
                    if m.root_mounted() { "已挂载" } else { "未挂载" },
                );
                paint_perf_stat_cell(
                    t,
                    stats,
                    5,
                    "访问模式",
                    if m.root_mounted() {
                        if m.root_read_only() {
                            "只读"
                        } else {
                            "可读写"
                        }
                    } else {
                        "—"
                    },
                );
                let mut db = [0u8; 24];
                let used = fmt_size_kb(m.root_used_kib(), &mut db);
                let mut ab = [0u8; 48];
                let mut al = 0usize;
                push_bytes(&mut ab, &mut al, used);
                push_bytes(&mut ab, &mut al, " / ");
                push_bytes(
                    &mut ab,
                    &mut al,
                    fmt_size_kb(m.root_total_kib(), &mut db),
                );
                paint_perf_stat_cell(t, stats, 6, "根卷用量", buf_as_str(&ab, al));
                let mut nb = [0u8; 20];
                let net = if m.net_present() {
                    let total = (m.net_rx_kib() as u32).saturating_add(m.net_tx_kib() as u32);
                    fmt_rate_kbps(total, &mut nb)
                } else {
                    "—"
                };
                paint_perf_stat_cell(t, stats, 7, "网络吞吐", net);
            }
            1 => {
                let total_kib = (m.mem_total_mib() as u32).saturating_mul(1024);
                let used_kib = (m.mem_used_mib() as u32).saturating_mul(1024);
                let free_kib = total_kib.saturating_sub(used_kib);
                paint_perf_stat_cell(t, stats, 0, "总内存", fmt_size_kb(total_kib, &mut b));
                paint_perf_stat_cell(t, stats, 1, "已用", fmt_size_kb(used_kib, &mut b));
                paint_perf_stat_cell(t, stats, 2, "空闲", fmt_size_kb(free_kib, &mut b));
                let mut pb = [0u8; 16];
                paint_perf_stat_cell(
                    t,
                    stats,
                    3,
                    "使用率",
                    fmt_u8_pct(m.mem_used_pct(), &mut pb),
                );
                paint_perf_stat_cell(t, stats, 4, "页大小", "4 KiB");
                paint_perf_stat_cell(
                    t,
                    stats,
                    5,
                    "根卷状态",
                    if m.root_mounted() { "已挂载" } else { "未挂载" },
                );
                paint_perf_stat_cell(t, stats, 6, "根卷用量", fmt_size_kb(m.root_used_kib(), &mut b));
                let mut nb = [0u8; 20];
                let net = if m.net_present() {
                    let total = (m.net_rx_kib() as u32).saturating_add(m.net_tx_kib() as u32);
                    fmt_rate_kbps(total, &mut nb)
                } else {
                    "—"
                };
                paint_perf_stat_cell(t, stats, 7, "网络吞吐", net);
            }
            2 => {
                paint_perf_stat_cell(
                    t,
                    stats,
                    0,
                    "根卷状态",
                    if m.root_mounted() { "已挂载" } else { "未挂载" },
                );
                paint_perf_stat_cell(t, stats, 1, "挂载点", "/");
                paint_perf_stat_cell(
                    t,
                    stats,
                    2,
                    "访问模式",
                    if m.root_mounted() {
                        if m.root_read_only() {
                            "只读"
                        } else {
                            "可读写"
                        }
                    } else {
                        "—"
                    },
                );
                let mut pb = [0u8; 16];
                let pct = if m.root_total_kib() > 0 {
                    ((m.root_used_kib() as u64 * 100) / m.root_total_kib() as u64).min(100) as u8
                } else {
                    0
                };
                paint_perf_stat_cell(t, stats, 3, "使用率", fmt_u8_pct(pct, &mut pb));
                paint_perf_stat_cell(t, stats, 4, "总容量", fmt_size_kb(m.root_total_kib(), &mut b));
                paint_perf_stat_cell(t, stats, 5, "已用", fmt_size_kb(m.root_used_kib(), &mut b));
                paint_perf_stat_cell(
                    t,
                    stats,
                    6,
                    "可用",
                    fmt_size_kb(
                        m.root_total_kib().saturating_sub(m.root_used_kib()),
                        &mut b,
                    ),
                );
                let mut fb = [0u8; 32];
                let mut fl = 0usize;
                push_bytes(&mut fb, &mut fl, fmt_u32(m.root_files() as u32, &mut t1));
                push_bytes(&mut fb, &mut fl, " 文件 / ");
                let dirc = m.root_dirs() as u32;
                let mut d2 = [0u8; 12];
                push_bytes(&mut fb, &mut fl, fmt_u32(dirc, &mut d2));
                push_bytes(&mut fb, &mut fl, " 目录");
                paint_perf_stat_cell(t, stats, 7, "文件与目录", buf_as_str(&fb, fl));
            }
            _ => {
                let mut ib = [0u8; 24];
                let ip = fmt_ip4(&m.net_ip(), &mut ib);
                let mut mb = [0u8; 32];
                let mac = fmt_mac6(&m.net_mac(), &mut mb);
                let mut rb = [0u8; 20];
                let rx_s = if m.net_present() {
                    fmt_rate_kbps(m.net_rx_kib() as u32, &mut rb)
                } else {
                    "—"
                };
                let mut tb = [0u8; 20];
                let tx_s = if m.net_present() {
                    fmt_rate_kbps(m.net_tx_kib() as u32, &mut tb)
                } else {
                    "—"
                };
                paint_perf_stat_cell(
                    t,
                    stats,
                    0,
                    "网络设备",
                    if m.net_present() { "已就绪" } else { "未检测到" },
                );
                paint_perf_stat_cell(t, stats, 1, "IPv4", if m.net_present() { ip } else { "—" });
                paint_perf_stat_cell(t, stats, 2, "MAC", if m.net_present() { mac } else { "—" });
                paint_perf_stat_cell(t, stats, 3, "链路速率", "—");
                paint_perf_stat_cell(t, stats, 4, "接收速率", rx_s);
                paint_perf_stat_cell(t, stats, 5, "发送速率", tx_s);
                let mut cb = [0u8; 24];
                let rx_total = m.net_rx_bytes().min(u32::MAX as u64) as u32;
                paint_perf_stat_cell(
                    t,
                    stats,
                    6,
                    "累计接收",
                    if m.net_present() {
                        fmt_size_bytes(rx_total, &mut cb)
                    } else {
                        "—"
                    },
                );
                let tx_total = m.net_tx_bytes().min(u32::MAX as u64) as u32;
                paint_perf_stat_cell(
                    t,
                    stats,
                    7,
                    "累计发送",
                    if m.net_present() {
                        fmt_size_bytes(tx_total, &mut cb)
                    } else {
                        "—"
                    },
                );
            }
        }
    } else {
        paint_static_stats_grid(t, stats, dev.stats);
    }
}

/// 详情页双曲线中的单张图（ADR-847）。
fn paint_perf_detail_chart<T: PixelTarget>(
    d: &Desktop,
    t: &mut T,
    chart_idx: usize,
    title: &str,
    unit: &str,
    vals: &[u8],
    color: u32,
) {
    let r = d.monitor_perf_detail_chart_rect(chart_idx);
    let plot = d.monitor_perf_detail_plot_rect(chart_idx);
    fill_round(t, r, 10, C_BG2);
    stroke_round(t, r, 10, 1, C_LINE, false);
    fill_circle(t, r.origin.x.0 + 16, r.origin.y.0 + 13, 3, color);
    draw_text(t, r.origin.x.0 + 24, r.origin.y.0 + 6, title, C_TX2, 1);
    let mut ub = [0u8; 24];
    let mut ul = 0usize;
    push_bytes(&mut ub, &mut ul, "最大 100 ");
    push_bytes(&mut ub, &mut ul, unit);
    draw_text_right(
        t,
        r.origin.x.0 + r.w.0.saturating_sub(12),
        r.origin.y.0 + 6,
        buf_as_str(&ub, ul),
        C_TX3,
        1,
    );
    // 3 条水平参考线（100 / 50 / 0）。
    let mut g = 0u16;
    while g <= 2 {
        let gy = plot.origin.y.0 + plot.h.0 * g / 2;
        blend_rect(t, rect(plot.origin.x.0, gy, plot.w.0, 1), C_DIVIDER);
        g += 1;
    }
    paint_series(t, plot, vals, 100, color, true, false);
    draw_text(
        t,
        plot.origin.x.0,
        plot.origin.y.0 + plot.h.0 + 4,
        "40 秒",
        C_TX3,
        1,
    );
    draw_text_right(
        t,
        plot.origin.x.0 + plot.w.0,
        plot.origin.y.0 + plot.h.0 + 4,
        "0",
        C_TX3,
        1,
    );
    let hs = [PerfHoverSeries {
        label: title,
        vals,
        color,
        unit,
    }];
    paint_chart_hover(d, t, r, plot, &hs, 100);
}

/// 详情页：设备档案卡 + 双曲线卡 + 底部传感器/详细指标卡（ADR-847，参考 Argus CPU 详情）。
fn paint_perf_detail<T: PixelTarget>(d: &Desktop, t: &mut T, dev_i: usize) {
    let m = &d.monitor;
    let accent = accent_rgb(d.accent);
    let p = d.monitor_perf_panel_rect();
    let dev = &MOCK_DEVICES[dev_i];
    let det = dev.detail;
    let info = d.monitor_perf_info_rect();
    fill_round(t, info, 10, C_BG2);
    stroke_round(t, info, 10, 1, C_LINE, false);
    draw_text(t, info.origin.x.0 + 12, info.origin.y.0 + 8, det.info_title, C_TX, 1);
    draw_text_right(
        t,
        info.origin.x.0 + info.w.0.saturating_sub(12),
        info.origin.y.0 + 8,
        "平台档案 · 演示",
        C_TX3,
        1,
    );
    let mut row = 0usize;
    let n_info = det.info.len().min(5);
    while row < n_info {
        let (k, v) = det.info[row];
        let yy = info.origin.y.0 + 24 + row as u16 * 15;
        draw_text_clipped(
            t,
            info.origin.x.0 + 12,
            yy,
            k,
            C_TX3,
            1,
            Some(info.origin.x.0 + 124),
        );
        // CPU 内核传感器连接态随 PerfSnapshot 实时更新；其余档案字段为演示值。
        let vv = if dev_i == 0 && k == "内核传感器" {
            if m.perf_live() {
                "已连接"
            } else {
                "未连接"
            }
        } else {
            v
        };
        draw_text_clipped(
            t,
            info.origin.x.0 + 132,
            yy,
            vv,
            C_TX,
            1,
            Some(info.origin.x.0 + info.w.0.saturating_sub(10)),
        );
        row += 1;
    }
    if !det.tags.is_empty() {
        let ty = info.origin.y.0 + 24 + 5 * 15;
        draw_text(t, info.origin.x.0 + 12, ty, if dev_i == 0 { "指令集" } else { "特性" }, C_TX3, 1);
        let mut tx = info.origin.x.0 + 132;
        let limit = info.origin.x.0 + info.w.0.saturating_sub(10);
        let mut k = 0usize;
        while k < det.tags.len() {
            let label = det.tags[k];
            let w = text_w(label, 1) + 10;
            if tx + w > limit {
                break;
            }
            let tr = rect(tx, ty.saturating_sub(2), w, 15);
            fill_round(t, tr, 4, C_BG3);
            stroke_round(t, tr, 4, 1, C_LINE, false);
            draw_text(t, tx + 5, ty + 1, label, C_TX2, 1);
            tx += w + 4;
            k += 1;
        }
    }

    let c0 = d.monitor_perf_detail_chart_rect(0);
    draw_text(
        t,
        c0.origin.x.0,
        c0.origin.y.0.saturating_sub(18),
        det.chart_title,
        C_TX2,
        1,
    );
    draw_text_right(
        t,
        p.origin.x.0 + p.w.0.saturating_sub(4),
        c0.origin.y.0.saturating_sub(18),
        det.chart_sub,
        C_TX3,
        1,
    );
    let mut b = [0u8; MON_HIST];
    let a: [u8; MON_HIST];
    if dev_i == 0 {
        a = MOCK_TEMP_HIST;
        b = MOCK_CPU_POWER_W;
    } else {
        let base = *mock_device_hist(dev_i as u8);
        a = base;
        let mut k = 0usize;
        while k < MON_HIST {
            let x = base[k] as u16;
            let y = base[(k + 7) % MON_HIST] as u16;
            b[k] = ((x * 2 + y) / 3).min(100) as u8;
            k += 1;
        }
    }
    let col_a = perf_dev_color(accent, dev_i);
    let col_b = if dev_i == 0 {
        rgb(0x60_A5_FA)
    } else {
        C_WARN
    };
    paint_perf_detail_chart(d, t, 0, det.chart_a.0, det.chart_a.1, &a, col_a);
    paint_perf_detail_chart(d, t, 1, det.chart_b.0, det.chart_b.1, &b, col_b);

    let sc = d.monitor_perf_sensors_rect();
    fill_round(t, sc, 10, C_BG2);
    stroke_round(t, sc, 10, 1, C_LINE, false);
    draw_text(t, sc.origin.x.0 + 12, sc.origin.y.0 + 9, det.sensor_title, C_TX2, 1);
    // 标题旁演示徽标，避免与实时读数混淆。
    let badge = rect(
        sc.origin.x.0 + 12 + text_w(det.sensor_title, 1) + 8,
        sc.origin.y.0 + 7,
        text_w("演示", 1) + 10,
        14,
    );
    fill_round(t, badge, 4, C_BG3);
    draw_text(t, badge.origin.x.0 + 5, badge.origin.y.0 + 1, "演示", C_TX3, 1);
    draw_text_right(
        t,
        sc.origin.x.0 + sc.w.0.saturating_sub(12),
        sc.origin.y.0 + 9,
        det.sensor_summary,
        C_TX3,
        1,
    );
    let ng = det.sensor_groups.len().min(4);
    let inner_w = sc.w.0.saturating_sub(24);
    let col_w = inner_w / 4;
    let mut c = 0usize;
    while c < ng {
        let gx = sc.origin.x.0 + 12 + c as u16 * col_w;
        if c > 0 {
            blend_rect(
                t,
                rect(gx.saturating_sub(8), sc.origin.y.0 + 32, 1, sc.h.0.saturating_sub(46)),
                C_DIVIDER,
            );
        }
        let g = &det.sensor_groups[c];
        draw_text_clipped(
            t,
            gx,
            sc.origin.y.0 + 36,
            g.title,
            C_TX2,
            1,
            Some(gx + col_w.saturating_sub(12)),
        );
        let mut r = 0usize;
        while r < g.rows.len().min(4) {
            let ry = sc.origin.y.0 + 58 + r as u16 * 32;
            let (label, value) = g.rows[r];
            draw_text_clipped(t, gx, ry, label, C_TX3, 1, Some(gx + col_w.saturating_sub(12)));
            draw_text_clipped(
                t,
                gx,
                ry + 13,
                value,
                C_TX,
                1,
                Some(gx + col_w.saturating_sub(12)),
            );
            r += 1;
        }
        c += 1;
    }
}

/// 性能页宽布局（ADR-847）：统一 10 项设备栏 + 标题分段 + 概览/详情。
fn paint_monitor_perf_wide<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let m = &d.monitor;
    let dev_i = (m.perf_dev() as usize).min(MOCK_DEV_COUNT - 1);
    let mut net_hist = [0u8; MON_HIST];
    scale_net_hist(m, &mut net_hist);
    paint_perf_rail(d, t, &net_hist);
    paint_perf_header(d, t, dev_i);
    if m.perf_view() == 0 {
        paint_perf_overview(d, t, dev_i, &net_hist);
    } else {
        paint_perf_detail(d, t, dev_i);
    }
}

fn paint_monitor_perf<T: PixelTarget>(d: &Desktop, t: &mut T) {
    if !d.monitor_wide() {
        paint_monitor_perf_cards(d, t);
        return;
    }
    paint_monitor_perf_wide(d, t);
}

fn hist_col_x(list: Rect, col: usize) -> u16 {
    match col {
        0 => list.origin.x.0 + 10,
        1 => list.origin.x.0 + (list.w.0 as u32 * 28 / 100) as u16,
        2 => list.origin.x.0 + (list.w.0 as u32 * 46 / 100) as u16,
        3 => list.origin.x.0 + (list.w.0 as u32 * 64 / 100) as u16,
        _ => list.origin.x.0 + list.w.0.saturating_sub(70),
    }
}

/// 监视器底栏通知（green=普通 / warn=含「不能/请先/拒绝」时警告色）；有通知返回 true。
fn paint_mon_notice<T: PixelTarget>(
    d: &Desktop,
    t: &mut T,
    x: u16,
    y: u16,
    max: u16,
) -> bool {
    if d.monitor.notice_len == 0 {
        return false;
    }
    let notice = d.monitor.notice_str();
    let warn = notice.contains("不能") || notice.contains("请先") || notice.contains("拒绝");
    draw_text_clipped(t, x, y, notice, if warn { C_WARN } else { C_GREEN }, 1, Some(max));
    true
}

/// ADR-848：历史页 X 轴时间标签（按当前窗口秒数生成 起点 → 现在 的 5 格刻度）。
fn paint_hist_time_axis<T: PixelTarget>(t: &mut T, plot: Rect, win_secs: u16) {
    let mut k = 0usize;
    while k < 5 {
        let tx = plot.origin.x.0 + plot.w.0 * k as u16 / 4;
        let ty = plot.origin.y.0 + plot.h.0 + 4;
        if k == 4 {
            draw_text_right(t, tx, ty, "现在", C_TX3, 1);
        } else {
            let secs = (win_secs as u32 * (4 - k) as u32 / 4) as u32;
            let mut nb = [0u8; 12];
            let mut lb = [0u8; 16];
            let mut ll = 0usize;
            push_bytes(&mut lb, &mut ll, fmt_u32(secs, &mut nb));
            push_bytes(&mut lb, &mut ll, " 秒");
            let label = buf_as_str(&lb, ll);
            if k == 0 {
                draw_text(t, tx, ty, label, C_TX3, 1);
            } else {
                draw_text_center(t, tx, ty, label, C_TX3, 1);
            }
        }
        k += 1;
    }
}

/// ADR-848：历史页「40 秒 ∨」时间窗口按钮与范围轨道（轨道按窗口占 40 拍的比例填充）。
fn paint_hist_window_control<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let m = &d.monitor;
    let rr = d.monitor_hist_range_row_rect();
    let dd = d.monitor_hist_window_btn_rect();
    let open = m.hist_window_open();
    fill_round(t, dd, MON_CTRL_RADIUS, C_BG3);
    if open || d.hover_is(dd) {
        blend_round(t, dd, MON_CTRL_RADIUS, C_FLUENT_HOVER);
    }
    stroke_round(
        t,
        dd,
        MON_CTRL_RADIUS,
        1,
        if open { accent_rgb(d.accent) } else { C_LINE },
        false,
    );
    let win = m.hist_window_secs();
    let mut nb = [0u8; 12];
    let mut lb = [0u8; 16];
    let mut ll = 0usize;
    push_bytes(&mut lb, &mut ll, fmt_u32(win as u32, &mut nb));
    push_bytes(&mut lb, &mut ll, " 秒");
    let win_label = buf_as_str(&lb, ll);
    draw_text(
        t,
        dd.origin.x.0 + 10,
        text_vcenter_y(dd.origin.y.0, dd.h.0, win_label),
        win_label,
        C_TX,
        1,
    );
    draw_icon(
        t,
        rect(dd.origin.x.0 + dd.w.0 - 18, dd.origin.y.0 + 6, 10, 10),
        Icon::ChevronDown,
        C_TX2,
        false,
    );
    let track_x0 = rr.origin.x.0 + 96;
    let track_x1 = rr.origin.x.0 + rr.w.0.saturating_sub(44);
    if track_x1 > track_x0 {
        let cy = rr.origin.y.0 + rr.h.0 / 2;
        fill_round(
            t,
            rect(track_x0, cy.saturating_sub(1), track_x1 - track_x0, 2),
            1,
            C_BG3,
        );
        let len = track_x1 - track_x0;
        let fill_w = ((len as u32 * win as u32 / MON_HIST as u32) as u16).max(2).min(len);
        fill_round(
            t,
            rect(track_x0, cy.saturating_sub(1), fill_w, 2),
            1,
            accent_rgb(d.accent),
        );
        fill_circle(t, track_x0 + fill_w, cy, 5, C_WHITE);
    }
    draw_text_right(
        t,
        rr.origin.x.0 + rr.w.0,
        rr.origin.y.0 + rr.h.0.saturating_sub(16) / 2,
        "现在",
        C_TX3,
        1,
    );
}

/// ADR-848：历史页时间窗口下拉（4 档：40 / 30 / 20 / 10 秒）。
fn paint_hist_window_menu<T: PixelTarget>(d: &Desktop, t: &mut T) {
    if !d.monitor.hist_window_open() || d.monitor.hist30_on() {
        return;
    }
    let r = d.monitor_hist_window_menu_rect();
    blend_round(
        t,
        rect(r.origin.x.0 + 2, r.origin.y.0 + 3, r.w.0, r.h.0),
        10,
        argb(0x50, 0x000000),
    );
    fill_round(t, r, 8, C_BG3);
    stroke_round(t, r, 8, 1, C_LINE, false);
    let cur = d.monitor.hist_window_index();
    let mut i = 0usize;
    while i < crate::apps::monitor::HIST_WINDOWS.len() {
        let ir = d.monitor_hist_window_item_rect(i);
        if i == cur {
            blend_round(t, ir, 4, accent_soft(d.accent));
        }
        if d.hover_is(ir) {
            blend_round(t, ir, 4, C_FLUENT_HOVER);
        }
        if i == cur {
            draw_icon(
                t,
                rect(ir.origin.x.0 + 8, ir.origin.y.0 + 7, 12, 12),
                Icon::Check,
                accent_rgb(d.accent),
                false,
            );
        }
        let mut nb = [0u8; 12];
        let mut lb = [0u8; 16];
        let mut ll = 0usize;
        push_bytes(
            &mut lb,
            &mut ll,
            fmt_u32(crate::apps::monitor::HIST_WINDOWS[i] as u32, &mut nb),
        );
        push_bytes(&mut lb, &mut ll, " 秒");
        draw_text(
            t,
            ir.origin.x.0 + 26,
            ir.origin.y.0 + 6,
            buf_as_str(&lb, ll),
            if i == cur { C_TX } else { C_TX2 },
            1,
        );
        i += 1;
    }
}

/// 历史页最近视图（ADR-839 live）：内核 40 拍 CPU/内存/磁盘/网络读数 + 实时进程快照。
fn paint_monitor_hist_recent_live<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let m = &d.monitor;
    let accent = accent_rgb(d.accent);
    let chips_r = d.monitor_hist_chips_rect();
    let chips_y = d.monitor_hist_chips_content_rect().origin.y.0;

    let live_r = rect(
        chips_r.origin.x.0 + chips_r.w.0.saturating_sub(74),
        chips_y,
        74,
        22,
    );
    fill_round(t, live_r, MON_CTRL_RADIUS, C_BG3);
    stroke_round(t, live_r, MON_CTRL_RADIUS, 1, C_LINE, false);
    fill_circle(t, live_r.origin.x.0 + 12, live_r.origin.y.0 + 11, 3, C_GREEN);
    draw_text(
        t,
        live_r.origin.x.0 + 21,
        text_vcenter_y(live_r.origin.y.0, live_r.h.0, "实时"),
        "实时",
        C_TX2,
        1,
    );

    let limit = live_r.origin.x.0.saturating_sub(8);
    let mut cx = chips_r.origin.x.0;
    let mut b0 = [0u8; 40];
    // CPU 芯片
    {
        let mut l = 0usize;
        push_bytes(&mut b0, &mut l, "CPU ");
        let mut pb = [0u8; 16];
        push_bytes(&mut b0, &mut l, fmt_u8_pct(m.cpu_now(), &mut pb));
        cx = draw_live_chip(t, cx, chips_y, limit, buf_as_str(&b0, l), accent, 0);
    }
    // 内存芯片
    {
        let mut l = 0usize;
        push_bytes(&mut b0, &mut l, "内存 ");
        let mut pb = [0u8; 16];
        push_bytes(&mut b0, &mut l, fmt_u8_pct(m.mem_used_pct(), &mut pb));
        cx = draw_live_chip(
            t,
            cx,
            chips_y,
            limit,
            buf_as_str(&b0, l),
            rgb(0xB4_8C_FF),
            0,
        );
    }
    // 磁盘芯片
    {
        let pct = if m.root_total_kib() > 0 {
            ((m.root_used_kib() as u64 * 100) / m.root_total_kib() as u64).min(100) as u8
        } else {
            0
        };
        let mut l = 0usize;
        push_bytes(&mut b0, &mut l, "磁盘 ");
        let mut pb = [0u8; 16];
        if m.root_mounted() {
            push_bytes(&mut b0, &mut l, fmt_u8_pct(pct, &mut pb));
        } else {
            push_bytes(&mut b0, &mut l, "—");
        }
        cx = draw_live_chip(t, cx, chips_y, limit, buf_as_str(&b0, l), C_WARN, 0);
    }
    // 网络芯片
    {
        let mut l = 0usize;
        push_bytes(&mut b0, &mut l, "网络 ");
        let mut rb = [0u8; 20];
        if m.net_present() {
            let total = (m.net_rx_kib() as u32).saturating_add(m.net_tx_kib() as u32);
            push_bytes(&mut b0, &mut l, fmt_rate_kbps(total, &mut rb));
        } else {
            push_bytes(&mut b0, &mut l, "—");
        }
        cx = draw_live_chip(t, cx, chips_y, limit, buf_as_str(&b0, l), C_GREEN, 0);
    }
    // 根卷芯片
    {
        let mut l = 0usize;
        push_bytes(&mut b0, &mut l, "根卷 ");
        let mut kb = [0u8; 24];
        if m.root_mounted() {
            push_bytes(&mut b0, &mut l, fmt_size_kb(m.root_used_kib(), &mut kb));
            push_bytes(&mut b0, &mut l, " / ");
            push_bytes(&mut b0, &mut l, fmt_size_kb(m.root_total_kib(), &mut kb));
        } else {
            push_bytes(&mut b0, &mut l, "未挂载");
        }
        let _ = draw_live_chip(t, cx, chips_y, limit, buf_as_str(&b0, l), C_TX2, 0);
    }

    // ---- 双轴大折线图（CPU + 内存，均为 0..100%）----
    let chart = d.monitor_hist_chart_rect();
    fill_round(t, chart, 10, C_BG2);
    stroke_round(t, chart, 10, 1, C_LINE, false);
    let plot = d.monitor_hist_chart_plot_rect();
    let lx = chart.origin.x.0 + 12;
    let ly = chart.origin.y.0 + 7;
    let mut lb = [0u8; 44];
    let mut ll = 0usize;
    push_bytes(&mut lb, &mut ll, "CPU 使用率 ");
    let mut pb = [0u8; 16];
    push_bytes(&mut lb, &mut ll, fmt_u8_pct(m.cpu_now(), &mut pb));
    let lw1 = text_w(buf_as_str(&lb, ll), 1) + 22;
    let lg1 = rect(lx, ly, lw1.max(110), 18);
    fill_round(t, lg1, MON_CTRL_RADIUS, C_BG3);
    fill_circle(t, lx + 10, ly + 9, 3, accent);
    draw_text(
        t,
        lx + 18,
        text_vcenter_y(ly, 18, buf_as_str(&lb, ll)),
        buf_as_str(&lb, ll),
        C_TX2,
        1,
    );
    let mut lb2 = [0u8; 44];
    let mut l2 = 0usize;
    push_bytes(&mut lb2, &mut l2, "内存使用率 ");
    let mut pb2 = [0u8; 16];
    push_bytes(&mut lb2, &mut l2, fmt_u8_pct(m.mem_used_pct(), &mut pb2));
    let lx2 = lx + lg1.w.0 + 8;
    let lw2 = text_w(buf_as_str(&lb2, l2), 1) + 22;
    let lg2 = rect(lx2, ly, lw2.max(120), 18);
    fill_round(t, lg2, MON_CTRL_RADIUS, C_BG3);
    fill_circle(t, lg2.origin.x.0 + 10, ly + 9, 3, rgb(0xB4_8C_FF));
    draw_text(
        t,
        lg2.origin.x.0 + 18,
        text_vcenter_y(ly, 18, buf_as_str(&lb2, l2)),
        buf_as_str(&lb2, l2),
        C_TX2,
        1,
    );

    let mut g = 0u16;
    while g <= 4 {
        let gy = plot.origin.y.0 + plot.h.0 * g / 4;
        blend_rect(
            t,
            rect(plot.origin.x.0, gy, plot.w.0, 1),
            if g == 4 { C_DIVIDER } else { argb(0x14, 0xFFFFFF) },
        );
        let mut nb = [0u8; 12];
        let mut o = [0u8; 12];
        let mut ol = 0usize;
        for &c in fmt_u32((100 - g * 25) as u32, &mut nb).as_bytes() {
            o[ol] = c;
            ol += 1;
        }
        o[ol] = b'%';
        ol += 1;
        draw_text_right(
            t,
            plot.origin.x.0.saturating_sub(8),
            gy.saturating_sub(6),
            core::str::from_utf8(&o[..ol]).unwrap_or(""),
            C_TX3,
            1,
        );
        draw_text(
            t,
            plot.origin.x.0 + plot.w.0 + 8,
            gy.saturating_sub(6),
            core::str::from_utf8(&o[..ol]).unwrap_or(""),
            C_TX3,
            1,
        );
        g += 1;
    }
    let win = (m.hist_window_secs() as usize).clamp(1, MON_HIST);
    let first = MON_HIST - win;
    paint_series(
        t,
        plot,
        &m.hist_mem()[first..],
        100,
        rgb(0xB4_8C_FF),
        false,
        true,
    );
    paint_series(t, plot, &m.hist_cpu()[first..], 100, accent, true, false);
    paint_hist_time_axis(t, plot, m.hist_window_secs());

    // ---- 时间范围条 ----
    paint_hist_window_control(d, t);

    // ---- 最新的进程（live 取任务视图前几行）----
    // ADR-842：最新进程与页脚切换按钮一起包进卡片面板。
    let lc = d.monitor_hist_latest_card_rect();
    fill_round(t, lc, 10, C_BG2);
    stroke_round(t, lc, 10, 1, C_LINE, false);
    let lr = d.monitor_hist_latest_rect();
    if lr.h.0 < 80 {
        return;
    }
    draw_text(t, lr.origin.x.0, lr.origin.y.0 + 2, "最新的进程", C_TX, 1);
    let seg = rect(lr.origin.x.0 + 86, lr.origin.y.0, 88, 22);
    segmented(t, seg, &["此刻", "区间"], 0, d.accent);
    let search = rect(lr.origin.x.0 + 184, lr.origin.y.0 + 1, 140, 20);
    fill_round(t, search, MON_CTRL_RADIUS, C_BG3);
    stroke_round(t, search, MON_CTRL_RADIUS, 1, C_LINE, false);
    draw_text(
        t,
        search.origin.x.0 + 10,
        text_vcenter_y(search.origin.y.0, search.h.0, "实时快照"),
        "实时快照",
        C_TX3,
        1,
    );
    let cols = [(0u16, "名称"), (32, "PID"), (46, "CPU"), (60, "内存"), (72, "状态"), (86, "核心")];
    let col_x = |pct: u16| lr.origin.x.0 + (lr.w.0 as u32 * pct as u32 / 100) as u16;
    let head_y = lr.origin.y.0 + 28;
    let mut c = 0usize;
    while c < cols.len() {
        draw_text_clipped(
            t,
            col_x(cols[c].0),
            head_y,
            cols[c].1,
            C_TX3,
            1,
            Some(lr.origin.x.0 + lr.w.0),
        );
        c += 1;
    }
    let rows_y = head_y + 20;
    let row_h = 24u16;
    let total_rows = m.row_count() as usize;
    let mut row = 0usize;
    let mut src = 0usize;
    while row < 6 && src < total_rows {
        let Some(task) = m.row_task(src) else {
            break;
        };
        src += 1;
        if task.name().is_empty() {
            continue;
        }
        let y = rows_y + row as u16 * row_h;
        if y + row_h > lr.origin.y.0 + lr.h.0.saturating_sub(20) {
            break;
        }
        if row % 2 == 1 {
            blend_rect(
                t,
                rect(lr.origin.x.0, y, lr.w.0, row_h - 2),
                argb(0x10, 0xFFFFFF),
            );
        }
        fill_circle(t, lr.origin.x.0 + 4, y + 10, 3, accent);
        draw_text_clipped(
            t,
            lr.origin.x.0 + 12,
            y + 3,
            task.name(),
            C_TX,
            1,
            Some(col_x(32).saturating_sub(4)),
        );
        let mut pb = [0u8; 12];
        draw_text(t, col_x(32), y + 3, fmt_u32(task.pid as u32, &mut pb), C_TX2, 1);
        let mut cb = [0u8; 16];
        let mut cl = 0usize;
        let mut tb = [0u8; 16];
        push_bytes(&mut cb, &mut cl, fmt_tenths(task.cpu_permille, &mut tb));
        push_bytes(&mut cb, &mut cl, "%");
        paint_heat_text(
            t,
            rect(col_x(46), y, col_x(60).saturating_sub(col_x(46)), row_h - 2),
            buf_as_str(&cb, cl),
            (task.cpu_permille.min(1000) / 10) as u8,
            accent,
            C_TX2,
            false,
        );
        let mut mb = [0u8; 24];
        draw_text(t, col_x(60), y + 3, fmt_size_kb(task.mem_kb, &mut mb), C_TX2, 1);
        draw_text(t, col_x(72), y + 3, task.state_label(), C_TX3, 1);
        let mut kb = [0u8; 12];
        let mut kbuf = [0u8; 16];
        let mut kl = 0usize;
        push_bytes(&mut kbuf, &mut kl, "CPU ");
        push_bytes(&mut kbuf, &mut kl, fmt_u32(task.cpu as u32, &mut kb));
        draw_text(t, col_x(86), y + 3, buf_as_str(&kbuf, kl), C_TX2, 1);
        row += 1;
    }
    let foot_y = lr.origin.y.0 + lr.h.0.saturating_sub(16);
    let mut fb = [0u8; 64];
    let mut fl = 0usize;
    let mut nb = [0u8; 12];
    push_bytes(&mut fb, &mut fl, "样本间隔 1 秒 · 窗口 ");
    push_bytes(&mut fb, &mut fl, fmt_u32(m.hist_window_secs() as u32, &mut nb));
    push_bytes(&mut fb, &mut fl, " 秒");
    draw_text(t, lr.origin.x.0, foot_y, buf_as_str(&fb, fl), C_TX3, 1);
    draw_text_right(
        t,
        lr.origin.x.0 + lr.w.0,
        foot_y,
        "内核实时数据 · PerfSnapshot",
        C_TX3,
        1,
    );
}

fn draw_live_chip<T: PixelTarget>(
    t: &mut T,
    x: u16,
    y: u16,
    limit: u16,
    label: &str,
    col: u32,
    _unused: u8,
) -> u16 {
    let w = text_w(label, 1) + 22;
    if x + w > limit {
        return x;
    }
    let pill = rect(x, y, w, 22);
    fill_round(t, pill, MON_CTRL_RADIUS, C_BG2);
    stroke_round(t, pill, MON_CTRL_RADIUS, 1, C_LINE, false);
    fill_circle(t, pill.origin.x.0 + 9, pill.origin.y.0 + 11, 3, col);
    draw_text(
        t,
        pill.origin.x.0 + 16,
        text_vcenter_y(pill.origin.y.0, pill.h.0, label),
        label,
        C_TX2,
        1,
    );
    x + w + 6
}

/// 历史页最近视图（ADR-835，对齐 Argus 截图 6）：读数条 + 双轴大图 + 范围条 + 最新的进程。
fn paint_monitor_hist_recent<T: PixelTarget>(d: &Desktop, t: &mut T) {
    if d.monitor.perf_live() {
        paint_monitor_hist_recent_live(d, t);
        return;
    }
    let m = &d.monitor;
    let accent = accent_rgb(d.accent);
    let chips_r = d.monitor_hist_chips_rect();
    let chips_y = d.monitor_hist_chips_content_rect().origin.y.0;

    // 右侧「实时」药丸
    let live_r = rect(
        chips_r.origin.x.0 + chips_r.w.0.saturating_sub(74),
        chips_y,
        74,
        22,
    );
    fill_round(t, live_r, MON_CTRL_RADIUS, C_BG3);
    stroke_round(t, live_r, MON_CTRL_RADIUS, 1, C_LINE, false);
    fill_circle(t, live_r.origin.x.0 + 12, live_r.origin.y.0 + 11, 3, C_GREEN);
    draw_text(
        t,
        live_r.origin.x.0 + 21,
        text_vcenter_y(live_r.origin.y.0, live_r.h.0, "实时"),
        "实时",
        C_TX2,
        1,
    );

    let chips: [(&str, u32); 7] = [
        ("CPU 22%", accent),
        ("内存 12.8 GB", rgb(0xB4_8C_FF)),
        ("磁盘 3.7 MB/s", C_WARN),
        ("网络 20.5 MB/s", C_GREEN),
        ("GPU 0 44%", rgb(0xF4_72_B6)),
        ("GPU 1 13%", rgb(0x4F_D1_C5)),
        ("电池 83%", C_TX2),
    ];
    let mut cx = chips_r.origin.x.0;
    let limit = live_r.origin.x.0.saturating_sub(8);
    let mut i = 0usize;
    while i < chips.len() {
        let (label, col) = chips[i];
        let w = text_w(label, 1) + 22;
        if cx + w > limit {
            break;
        }
        let pill = rect(cx, chips_y, w, 22);
        fill_round(t, pill, MON_CTRL_RADIUS, C_BG2);
        stroke_round(t, pill, MON_CTRL_RADIUS, 1, C_LINE, false);
        fill_circle(t, pill.origin.x.0 + 9, pill.origin.y.0 + 11, 3, col);
        draw_text(
            t,
            pill.origin.x.0 + 16,
            text_vcenter_y(pill.origin.y.0, pill.h.0, label),
            label,
            C_TX2,
            1,
        );
        cx += w + 6;
        i += 1;
    }

    // ---- 双轴大折线图 ----
    let chart = d.monitor_hist_chart_rect();
    fill_round(t, chart, 10, C_BG2);
    stroke_round(t, chart, 10, 1, C_LINE, false);
    let plot = d.monitor_hist_chart_plot_rect();
    // 图例 chips
    let lx = chart.origin.x.0 + 12;
    let ly = chart.origin.y.0 + 7;
    let lg1 = rect(lx, ly, 132, 18);
    fill_round(t, lg1, MON_CTRL_RADIUS, C_BG3);
    fill_circle(t, lx + 10, ly + 9, 3, accent);
    draw_text(
        t,
        lx + 18,
        text_vcenter_y(ly, 18, "CPU 使用率 22%"),
        "CPU 使用率 22%",
        C_TX2,
        1,
    );
    let lg2 = rect(lx + 140, ly, 176, 18);
    fill_round(t, lg2, MON_CTRL_RADIUS, C_BG3);
    fill_circle(t, lg2.origin.x.0 + 10, ly + 9, 3, rgb(0xF5_9E_0B));
    draw_text(
        t,
        lg2.origin.x.0 + 18,
        text_vcenter_y(ly, 18, "CPU 温度 54°C · 右轴"),
        "CPU 温度 54°C · 右轴",
        C_TX2,
        1,
    );

    let mut g = 0u16;
    while g <= 4 {
        let gy = plot.origin.y.0 + plot.h.0 * g / 4;
        blend_rect(
            t,
            rect(plot.origin.x.0, gy, plot.w.0, 1),
            if g == 4 { C_DIVIDER } else { argb(0x14, 0xFFFFFF) },
        );
        let mut nb = [0u8; 12];
        let mut o = [0u8; 12];
        let mut ol = 0usize;
        for &c in fmt_u32((100 - g * 25) as u32, &mut nb).as_bytes() {
            o[ol] = c;
            ol += 1;
        }
        o[ol] = b'%';
        ol += 1;
        draw_text_right(
            t,
            plot.origin.x.0.saturating_sub(8),
            gy.saturating_sub(6),
            core::str::from_utf8(&o[..ol]).unwrap_or(""),
            C_TX3,
            1,
        );
        // 右轴 30–70°C
        let mut tb = [0u8; 12];
        let mut to = [0u8; 12];
        let mut tl = 0usize;
        for &c in fmt_u32((70 - g * 10) as u32, &mut tb).as_bytes() {
            to[tl] = c;
            tl += 1;
        }
        to[tl] = 0xC2;
        to[tl + 1] = 0xB0;
        to[tl + 2] = b'C';
        tl += 3;
        draw_text(
            t,
            plot.origin.x.0 + plot.w.0 + 8,
            gy.saturating_sub(6),
            core::str::from_utf8(&to[..tl]).unwrap_or(""),
            C_TX3,
            1,
        );
        g += 1;
    }
    // CPU 温度（30–70°C 映射到 0..100 后画橙色虚线）
    let mut temp_norm = [0u8; MON_HIST];
    let mut ti = 0usize;
    while ti < MON_HIST {
        let v = MOCK_TEMP_HIST[ti].clamp(30, 70) as u16 - 30;
        temp_norm[ti] = (v * 100 / 40) as u8;
        ti += 1;
    }
    let win = (m.hist_window_secs() as usize).clamp(1, MON_HIST);
    let first = MON_HIST - win;
    paint_series(t, plot, &temp_norm[first..], 100, rgb(0xF5_9E_0B), false, true);
    paint_series(t, plot, &m.hist_cpu()[first..], 100, accent, true, false);
    paint_hist_time_axis(t, plot, m.hist_window_secs());

    // ---- 时间范围条 ----
    paint_hist_window_control(d, t);

    // ---- 最新的进程 ----
    let lc = d.monitor_hist_latest_card_rect();
    fill_round(t, lc, 10, C_BG2);
    stroke_round(t, lc, 10, 1, C_LINE, false);
    let lr = d.monitor_hist_latest_rect();
    if lr.h.0 < 80 {
        return;
    }
    draw_text(t, lr.origin.x.0, lr.origin.y.0 + 2, "最新的进程", C_TX, 1);
    let seg = rect(lr.origin.x.0 + 86, lr.origin.y.0, 88, 22);
    segmented(t, seg, &["此刻", "区间"], 0, d.accent);
    let search = rect(lr.origin.x.0 + 184, lr.origin.y.0 + 1, 140, 20);
    fill_round(t, search, MON_CTRL_RADIUS, C_BG3);
    stroke_round(t, search, MON_CTRL_RADIUS, 1, C_LINE, false);
    draw_text(
        t,
        search.origin.x.0 + 10,
        text_vcenter_y(search.origin.y.0, search.h.0, "搜索进程"),
        "搜索进程",
        C_TX3,
        1,
    );
    // 列头
    let cols = [
        (0u16, "名称"),
        (26, "趋势"),
        (39, "CPU"),
        (49, "内存"),
        (61, "磁盘"),
        (73, "网络"),
        (83, "GPU"),
        (91, "电源使用情况"),
    ];
    let col_x = |pct: u16| lr.origin.x.0 + (lr.w.0 as u32 * pct as u32 / 100) as u16;
    let head_y = lr.origin.y.0 + 28;
    let mut c = 0usize;
    while c < cols.len() {
        draw_text_clipped(
            t,
            col_x(cols[c].0),
            head_y,
            cols[c].1,
            C_TX3,
            1,
            Some(lr.origin.x.0 + lr.w.0),
        );
        c += 1;
    }
    let rows_y = head_y + 20;
    let row_h = 24u16;
    let mut row = 0usize;
    while row < MOCK_LATEST_COUNT {
        let it = MOCK_LATEST_PROCS[row];
        let y = rows_y + row as u16 * row_h;
        if y + row_h > lr.origin.y.0 + lr.h.0.saturating_sub(20) {
            break;
        }
        if row % 2 == 1 {
            blend_rect(
                t,
                rect(lr.origin.x.0, y, lr.w.0, row_h - 2),
                argb(0x10, 0xFFFFFF),
            );
        }
        fill_circle(t, lr.origin.x.0 + 4, y + 10, 3, accent);
        draw_text_clipped(
            t,
            lr.origin.x.0 + 12,
            y + 3,
            it.name,
            C_TX,
            1,
            Some(col_x(26).saturating_sub(4)),
        );
        // 趋势 sparkline
        let sv: [u8; 12] = match it.spark {
            0 => [70, 62, 66, 58, 60, 74, 68, 56, 52, 58, 64, 72],
            1 => [20, 24, 18, 30, 26, 22, 35, 28, 24, 30, 26, 22],
            2 => [10, 18, 14, 12, 22, 16, 10, 14, 20, 12, 16, 12],
            3 => [6, 8, 4, 10, 6, 4, 8, 6, 10, 4, 6, 8],
            _ => [8, 6, 10, 8, 6, 12, 8, 6, 10, 8, 6, 8],
        };
        let tr = rect(col_x(26), y + 5, 72, 14);
        paint_sparkline(t, tr, &sv, 100, if it.power == "高" { C_WARN } else { accent });
        let cpu_pct = (it.cpu.as_bytes().first().copied().unwrap_or(b'0') - b'0') * 10;
        paint_heat_text(
            t,
            rect(col_x(39), y, col_x(49) - col_x(39), row_h),
            it.cpu,
            cpu_pct,
            accent,
            C_TX2,
            false,
        );
        draw_text(t, col_x(49), y + 3, it.mem, C_TX2, 1);
        draw_text(t, col_x(61), y + 3, it.disk, C_TX2, 1);
        draw_text(t, col_x(73), y + 3, it.net, C_TX2, 1);
        draw_text(t, col_x(83), y + 3, it.gpu, C_TX2, 1);
        let pcol = match it.power {
            "高" => C_WARN,
            "中" => accent,
            _ => C_TX3,
        };
        draw_text(t, col_x(91), y + 3, it.power, pcol, 1);
        row += 1;
    }
    // 底部脚注
    let foot_y = lr.origin.y.0 + lr.h.0.saturating_sub(16);
    draw_text(t, lr.origin.x.0, foot_y, "最早的记录 10月5日 00:06", C_TX3, 1);
    let mut fb = [0u8; 72];
    let mut fl = 0usize;
    let mut nb = [0u8; 12];
    push_bytes(&mut fb, &mut fl, "样本间隔 1 秒 · 窗口 ");
    push_bytes(&mut fb, &mut fl, fmt_u32(m.hist_window_secs() as u32, &mut nb));
    push_bytes(&mut fb, &mut fl, " 秒 · 演示数据");
    draw_text_right(
        t,
        lr.origin.x.0 + lr.w.0,
        foot_y,
        buf_as_str(&fb, fl),
        C_TX3,
        1,
    );
}

/// 30 天历史 live（ADR-840）：`/w/HISTORY.DAT` 落盘的每日会话记录（更早在前，今天在末尾）。
fn paint_monitor_hist30_live<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let m = &d.monitor;
    let body = d.monitor_body_rect();
    let chart = d.monitor_hist30_chart_rect();
    let rows = m.hist_rows();
    let len = (m.hist_day_len() as usize).min(MON_DAYS);
    draw_text(
        t,
        chart.origin.x.0,
        chart.origin.y.0 + 2,
        "30 天趋势（内核落盘）",
        C_TX3,
        1,
    );
    let lgx = chart.origin.x.0 + chart.w.0.saturating_sub(92);
    fill_circle(t, lgx, chart.origin.y.0 + 10, 3, accent_rgb(d.accent));
    draw_text(t, lgx + 8, chart.origin.y.0 + 2, "CPU", C_TX3, 1);
    fill_circle(t, lgx + 46, chart.origin.y.0 + 10, 3, C_GREEN);
    draw_text(t, lgx + 54, chart.origin.y.0 + 2, "内存", C_TX3, 1);

    let gx = chart.origin.x.0;
    let gy = chart.origin.y.0 + 20;
    let gh = 44u16;
    let gw = chart.w.0;
    blend_rect(t, rect(gx, gy + gh / 2, gw, 1), argb(0x16, 0xFFFFFF));
    blend_rect(t, rect(gx, gy + gh, gw, 1), C_DIVIDER);
    let slot = (gw / MON_DAYS as u16).max(6);
    let bw = (slot / 2).saturating_sub(2).max(2);
    let mut i = 0usize;
    while i < MON_DAYS {
        let d_ago = MON_DAYS - 1 - i;
        if d_ago < len {
            let row = rows[len - 1 - d_ago];
            let sx = gx + i as u16 * slot + 2;
            let c = row.cpu_pct.min(100) as u32;
            let me = row.mem_pct.min(100) as u32;
            let ch = ((gh as u32 * c) / 100).max(2) as u16;
            let mh = ((gh as u32 * me) / 100).max(2) as u16;
            blend_rect(t, rect(sx, gy + gh - ch, bw, ch), accent_rgba(d.accent));
            blend_rect(
                t,
                rect(sx + bw + 2, gy + gh - mh, bw, mh),
                argb(0xCC, 0x6C_CC_5A),
            );
        }
        i += 1;
    }
    draw_text(t, gx, gy + gh + 4, "30 天前", C_TX3, 1);
    draw_text_right(t, gx + gw, gy + gh + 4, "今天", C_TX3, 1);

    let list = d.monitor_list_rect();
    let heads = ["日期", "CPU", "内存", "磁盘", "任务"];
    let mut h = 0usize;
    while h < 5 {
        draw_text(t, hist_col_x(list, h), body.origin.y.0 + 88, heads[h], C_TX3, 1);
        h += 1;
    }
    blend_rect(
        t,
        rect(
            body.origin.x.0,
            body.origin.y.0 + 108,
            body.w.0,
            1,
        ),
        C_DIVIDER,
    );
    let max_rows = (list.h.0 / 26) as usize;
    let scroll = d.monitor.scroll as usize;
    let mut shown = 0usize;
    while shown < max_rows && scroll + shown < MON_DAYS {
        let d_ago = scroll + shown;
        let rr = d.monitor_row_rect(shown);
        let hl = rect(
            rr.origin.x.0,
            rr.origin.y.0 + 1,
            rr.w.0,
            rr.h.0.saturating_sub(2),
        );
        if d.hover_is(rr) {
            fill_round(t, hl, 6, C_BG3);
        }
        let ty = rr.origin.y.0 + 5;
        let mut db = [0u8; 16];
        let dl = day_label(d_ago, &mut db);
        draw_text(t, hist_col_x(list, 0), ty, buf_as_str(&db, dl), C_TX2, 1);
        if d_ago < len {
            let row = rows[len - 1 - d_ago];
            let mut b1 = [0u8; 16];
            draw_text(
                t,
                hist_col_x(list, 1),
                ty,
                fmt_u8_pct(row.cpu_pct, &mut b1),
                C_TX2,
                1,
            );
            let mut b2 = [0u8; 16];
            draw_text(
                t,
                hist_col_x(list, 2),
                ty,
                fmt_u8_pct(row.mem_pct, &mut b2),
                C_TX2,
                1,
            );
            let mut b3 = [0u8; 16];
            draw_text(
                t,
                hist_col_x(list, 3),
                ty,
                fmt_u8_pct(row.disk_pct, &mut b3),
                C_TX2,
                1,
            );
            let mut b4 = [0u8; 12];
            draw_text(
                t,
                hist_col_x(list, 4),
                ty,
                fmt_u32(row.tasks as u32, &mut b4),
                C_TX3,
                1,
            );
        } else {
            let mut dash = [0u8; 4];
            let mut nl = 0usize;
            push_bytes(&mut dash, &mut nl, "—");
            let s = buf_as_str(&dash, nl);
            draw_text(t, hist_col_x(list, 1), ty, s, C_TX3, 1);
            draw_text(t, hist_col_x(list, 2), ty, s, C_TX3, 1);
            draw_text(t, hist_col_x(list, 3), ty, s, C_TX3, 1);
            draw_text(t, hist_col_x(list, 4), ty, s, C_TX3, 1);
        }
        shown += 1;
    }
    paint_monitor_scrollbar(d, t, list, MON_DAYS, max_rows, scroll);
}

/// 30 天历史（ADR-832 演示数据）：顶部双柱趋势图 + 下方 30 行每日表格。
fn paint_monitor_hist30<T: PixelTarget>(d: &Desktop, t: &mut T) {
    if d.monitor.hist_live() {
        paint_monitor_hist30_live(d, t);
        return;
    }
    let body = d.monitor_body_rect();
    let chart = d.monitor_hist30_chart_rect();
    draw_text(
        t,
        chart.origin.x.0,
        chart.origin.y.0 + 2,
        "30 天趋势（演示数据）",
        C_TX3,
        1,
    );
    let lgx = chart.origin.x.0 + chart.w.0.saturating_sub(92);
    fill_circle(t, lgx, chart.origin.y.0 + 10, 3, accent_rgb(d.accent));
    draw_text(t, lgx + 8, chart.origin.y.0 + 2, "CPU", C_TX3, 1);
    fill_circle(t, lgx + 46, chart.origin.y.0 + 10, 3, C_GREEN);
    draw_text(t, lgx + 54, chart.origin.y.0 + 2, "内存", C_TX3, 1);

    let gx = chart.origin.x.0;
    let gy = chart.origin.y.0 + 20;
    let gh = 44u16;
    let gw = chart.w.0;
    blend_rect(t, rect(gx, gy + gh / 2, gw, 1), argb(0x16, 0xFFFFFF));
    blend_rect(t, rect(gx, gy + gh, gw, 1), C_DIVIDER);
    let slot = (gw / MON_DAYS as u16).max(6);
    let bw = (slot / 2).saturating_sub(2).max(2);
    let mut i = 0usize;
    while i < MON_DAYS {
        let slot_i = (MON_DAYS - 1 - i) as u16;
        let sx = gx + slot_i * slot + 2;
        let c = MOCK_DAY_CPU[i].min(100) as u32;
        let me = MOCK_DAY_MEM[i].min(100) as u32;
        let ch = ((gh as u32 * c) / 100).max(2) as u16;
        let mh = ((gh as u32 * me) / 100).max(2) as u16;
        blend_rect(t, rect(sx, gy + gh - ch, bw, ch), accent_rgba(d.accent));
        blend_rect(
            t,
            rect(sx + bw + 2, gy + gh - mh, bw, mh),
            argb(0xCC, 0x6C_CC_5A),
        );
        i += 1;
    }
    draw_text(t, gx, gy + gh + 4, "30 天前", C_TX3, 1);
    draw_text_right(t, gx + gw, gy + gh + 4, "今天", C_TX3, 1);

    let list = d.monitor_list_rect();
    let heads = ["日期", "CPU", "内存", "磁盘", "任务"];
    let mut h = 0usize;
    while h < 5 {
        draw_text(t, hist_col_x(list, h), body.origin.y.0 + 88, heads[h], C_TX3, 1);
        h += 1;
    }
    blend_rect(
        t,
        rect(
            body.origin.x.0,
            body.origin.y.0 + 108,
            body.w.0,
            1,
        ),
        C_DIVIDER,
    );
    let max_rows = (list.h.0 / 26) as usize;
    let scroll = d.monitor.scroll as usize;
    let mut shown = 0usize;
    while shown < max_rows && scroll + shown < MON_DAYS {
        let d_ago = scroll + shown;
        let rr = d.monitor_row_rect(shown);
        let hl = rect(
            rr.origin.x.0,
            rr.origin.y.0 + 1,
            rr.w.0,
            rr.h.0.saturating_sub(2),
        );
        if d.hover_is(rr) {
            fill_round(t, hl, 6, C_BG3);
        }
        let ty = rr.origin.y.0 + 5;
        let mut db = [0u8; 16];
        let dl = day_label(d_ago, &mut db);
        draw_text(t, hist_col_x(list, 0), ty, buf_as_str(&db, dl), C_TX2, 1);
        let mut b1 = [0u8; 16];
        draw_text(
            t,
            hist_col_x(list, 1),
            ty,
            fmt_u8_pct(MOCK_DAY_CPU[d_ago], &mut b1),
            C_TX2,
            1,
        );
        let mut b2 = [0u8; 16];
        draw_text(
            t,
            hist_col_x(list, 2),
            ty,
            fmt_u8_pct(MOCK_DAY_MEM[d_ago], &mut b2),
            C_TX2,
            1,
        );
        let mut b3 = [0u8; 16];
        draw_text(
            t,
            hist_col_x(list, 3),
            ty,
            fmt_u8_pct(MOCK_DAY_DISK[d_ago], &mut b3),
            C_TX2,
            1,
        );
        let mut b4 = [0u8; 12];
        draw_text(
            t,
            hist_col_x(list, 4),
            ty,
            fmt_u32(MOCK_DAY_TASKS[d_ago] as u32, &mut b4),
            C_TX3,
            1,
        );
        shown += 1;
    }
    paint_monitor_scrollbar(d, t, list, MON_DAYS, max_rows, scroll);
}

fn paint_monitor_hist<T: PixelTarget>(d: &Desktop, t: &mut T) {
    if d.monitor.hist30_on() {
        paint_monitor_hist30(d, t);
    } else {
        paint_monitor_hist_recent(d, t);
    }
    let body = d.monitor_body_rect();
    let r0 = d.monitor_hist_range_rect(0);
    let r1 = d.monitor_hist_range_rect(1);
    paint_mon_btn_rad(d, t, r0, "最近", !d.monitor.hist30_on(), true, MON_CTRL_RADIUS);
    paint_mon_btn_rad(d, t, r1, "30 天", d.monitor.hist30_on(), true, MON_CTRL_RADIUS);
    let text_right = body.origin.x.0 + body.w.0.saturating_sub(12);
    let ty = r0.origin.y.0 + 3;
    if d.monitor.notice_len > 0 {
        let notice = d.monitor.notice_str();
        let warn = notice.contains("不能") || notice.contains("请先") || notice.contains("拒绝");
        draw_text_right(
            t,
            text_right,
            ty,
            notice,
            if warn { C_WARN } else { C_GREEN },
            1,
        );
    } else if d.monitor.hist30_on() {
        let msg: &str = if !d.monitor.hist_live() {
            "30 天 · 演示数据"
        } else if d.monitor.hist_persisted() {
            "30 天 · 已落盘 /w/HISTORY.DAT"
        } else if d.monitor.hist_writable() {
            "30 天 · 仅内存（待落盘）"
        } else {
            "30 天 · 只读卷未落盘"
        };
        draw_text_right(t, text_right, ty, msg, C_TX3, 1);
    } else if d.monitor.perf_live() {
        draw_text_right(t, text_right, ty, "最近读数 · 内核实时", C_TX3, 1);
    } else if d.monitor.is_live() {
        draw_text_right(t, text_right, ty, "最近读数", C_TX3, 1);
    } else {
        draw_text_right(t, text_right, ty, "演示数据", C_TX3, 1);
    }
    paint_hist_window_menu(d, t);
}

fn paint_monitor_services<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let body = d.monitor_body_rect();
    let wide = d.monitor_wide();
    let heads: &[&str] = if wide {
        &["服务", "名称", "PID", "状态", "启动类型", "描述"]
    } else {
        &["服务", "状态", "启动类型", "PID"]
    };
    let nh = heads.len();
    let mut h = 0usize;
    while h < nh {
        let hr = d.monitor_svc_head_rect(h);
        draw_text(
            t,
            hr.origin.x.0 + if h == 0 { 8 } else { 0 },
            hr.origin.y.0 + 2,
            heads[h],
            C_TX3,
            1,
        );
        h += 1;
    }
    blend_rect(
        t,
        rect(
            body.origin.x.0,
            body.origin.y.0 + 20,
            body.w.0,
            1,
        ),
        C_DIVIDER,
    );
    let list = d.monitor_list_rect();
    let max_rows = (list.h.0 / 26) as usize;
    let n = d.monitor.service_count();
    let live = d.monitor.services_live();
    let scroll = d.monitor.scroll as usize;
    let name_r = d.monitor_svc_head_rect(0);
    let (code_r, pid_r, st_r, kind_r, desc_r) = if wide {
        (
            d.monitor_svc_head_rect(1),
            d.monitor_svc_head_rect(2),
            d.monitor_svc_head_rect(3),
            d.monitor_svc_head_rect(4),
            d.monitor_svc_head_rect(5),
        )
    } else {
        (
            name_r,
            d.monitor_svc_head_rect(3),
            d.monitor_svc_head_rect(1),
            d.monitor_svc_head_rect(2),
            name_r,
        )
    };
    let mut shown = 0usize;
    while shown < max_rows && scroll + shown < n {
        let idx = scroll + shown;
        let name = d.monitor.service_name(idx);
        let code = d.monitor.service_code(idx);
        let auto = d.monitor.service_auto(idx);
        let desc = d.monitor.service_desc(idx);
        let pid: u16 = if live { 0 } else { MOCK_SERVICES[idx].pid };
        let running = d.monitor.service_running(idx);
        let rr = d.monitor_row_rect(shown);
        let hl = rect(
            rr.origin.x.0,
            rr.origin.y.0 + 1,
            rr.w.0,
            rr.h.0.saturating_sub(2),
        );
        if d.monitor.service_selected() == Some(idx) {
            blend_round(t, hl, 6, accent_soft(d.accent));
        } else if d.hover_is(rr) {
            fill_round(t, hl, 6, C_BG3);
        }
        let ty = rr.origin.y.0 + 5;
        fill_circle(
            t,
            rr.origin.x.0 + 12,
            rr.origin.y.0 + 13,
            3,
            if running { C_GREEN } else { C_TX3 },
        );
        draw_text_clipped(
            t,
            rr.origin.x.0 + 24,
            ty,
            name,
            C_TX,
            1,
            Some(if wide { code_r.origin.x.0.saturating_sub(6) } else { st_r.origin.x.0.saturating_sub(8) }),
        );
        if wide {
            draw_text_clipped(
                t,
                code_r.origin.x.0,
                ty,
                code,
                C_TX2,
                1,
                Some(pid_r.origin.x.0.saturating_sub(4)),
            );
        }
        if running && pid != 0 {
            let mut pb = [0u8; 12];
            draw_text(
                t,
                pid_r.origin.x.0,
                ty,
                fmt_u32(pid as u32, &mut pb),
                C_TX2,
                1,
            );
        } else {
            draw_text(t, pid_r.origin.x.0, ty, "—", C_TX3, 1);
        }
        fill_circle(
            t,
            st_r.origin.x.0 + 4,
            rr.origin.y.0 + 13,
            3,
            if running { C_GREEN } else { C_TX3 },
        );
        draw_text(
            t,
            st_r.origin.x.0 + 12,
            ty,
            if running { "正在运行" } else { "已停止" },
            if running { C_GREEN } else { C_TX3 },
            1,
        );
        draw_text_clipped(
            t,
            kind_r.origin.x.0,
            ty,
            service_start_label(auto),
            C_TX2,
            1,
            Some(if wide { desc_r.origin.x.0.saturating_sub(4) } else { rr.origin.x.0 + rr.w.0 }),
        );
        if wide {
            draw_text_clipped(
                t,
                desc_r.origin.x.0,
                ty,
                desc,
                C_TX3,
                1,
                Some(desc_r.origin.x.0 + desc_r.w.0),
            );
        }
        shown += 1;
    }
    if n == 0 {
        paint_monitor_empty_state(
            t,
            list,
            Icon::Gear,
            d.accent,
            "暂无服务",
            "系统启动服务后会显示在这里",
        );
    }
    paint_monitor_scrollbar(d, t, list, n, max_rows, scroll);

    // ADR-836：底栏内容带垂直居中（分隔线不变，按钮/文字下移到对称位置）。
    let band = d.monitor_footer_band_rect();
    let footer_y = band.origin.y.0;
    blend_rect(
        t,
        rect(
            band.origin.x.0,
            footer_y.saturating_sub(12),
            band.w.0,
            1,
        ),
        C_DIVIDER,
    );
    let sel = d.monitor.service_selected();
    let sel_running = sel.map(|i| d.monitor.service_running(i)).unwrap_or(false);
    let eb = d.monitor_foot_btn_rect();
    paint_mon_action_btn(
        d,
        t,
        eb,
        Icon::Power,
        if live {
            "内核只读"
        } else if sel.is_some() && sel_running {
            "停止服务"
        } else {
            "启动服务"
        },
        sel.is_some() && !live,
        sel_running,
    );
    let text_x = body.origin.x.0 + 12;
    let text_max = eb.origin.x.0.saturating_sub(8);
    if !paint_mon_notice(d, t, text_x, footer_y + 4, text_max) {
        if let Some(desc) = d.monitor.service_selected_desc() {
            draw_text_clipped(t, text_x, footer_y + 4, desc, C_TX2, 1, Some(text_max));
        } else {
            let mut sb = [0u8; 96];
            let mut sl = 0usize;
            let mut t1 = [0u8; 12];
            push_bytes(&mut sb, &mut sl, "正在运行 ");
            push_bytes(
                &mut sb,
                &mut sl,
                fmt_u32(d.monitor.service_running_count() as u32, &mut t1),
            );
            push_bytes(&mut sb, &mut sl, " / 共 ");
            push_bytes(&mut sb, &mut sl, fmt_u32(n as u32, &mut t1));
            push_bytes(&mut sb, &mut sl, " 个服务");
            draw_text_clipped(
                t,
                text_x,
                footer_y + 4,
                buf_as_str(&sb, sl),
                C_TX3,
                1,
                Some(text_max),
            );
        }
    }
}

fn paint_monitor_startup<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let body = d.monitor_body_rect();
    let wide = d.monitor_wide();
    let live = d.monitor.startups_live();
    let heads: &[&str] = if live && wide {
        &["名称", "来源", "状态", "阶段", "说明", ""]
    } else if wide {
        &["名称", "发布者", "状态", "位置", "触发器", "命令"]
    } else {
        &["名称", "发布者", "状态"]
    };
    let nh = heads.len();
    let mut h = 0usize;
    while h < nh {
        let hr = d.monitor_startup_head_rect(h);
        draw_text(
            t,
            hr.origin.x.0 + if h == 0 { 8 } else { 0 },
            hr.origin.y.0 + 2,
            heads[h],
            C_TX3,
            1,
        );
        h += 1;
    }
    blend_rect(
        t,
        rect(
            body.origin.x.0,
            body.origin.y.0 + 20,
            body.w.0,
            1,
        ),
        C_DIVIDER,
    );
    let list = d.monitor_list_rect();
    let max_rows = (list.h.0 / 26) as usize;
    let n = d.monitor.startup_count();
    let scroll = d.monitor.scroll as usize;
    let pubr_r = d.monitor_startup_head_rect(1);
    let st_r = d.monitor_startup_head_rect(2);
    let loc_r = d.monitor_startup_head_rect(3);
    let trig_r = d.monitor_startup_head_rect(4);
    let cmd_r = d.monitor_startup_head_rect(5);
    let mut shown = 0usize;
    while shown < max_rows && scroll + shown < n {
        let idx = scroll + shown;
        let name = d.monitor.startup_name(idx);
        let publisher = d.monitor.startup_publisher(idx);
        let desc = d.monitor.startup_desc(idx);
        let on = d.monitor.startup_enabled(idx);
        let rr = d.monitor_row_rect(shown);
        let hl = rect(
            rr.origin.x.0,
            rr.origin.y.0 + 1,
            rr.w.0,
            rr.h.0.saturating_sub(2),
        );
        if d.monitor.startup_selected() == Some(idx) {
            blend_round(t, hl, 6, accent_soft(d.accent));
        } else if d.hover_is(rr) {
            fill_round(t, hl, 6, C_BG3);
        }
        let ty = rr.origin.y.0 + 5;
        draw_text_clipped(
            t,
            rr.origin.x.0 + 10,
            ty,
            name,
            C_TX,
            1,
            Some(pubr_r.origin.x.0.saturating_sub(8)),
        );
        if wide && live {
            draw_text(t, pubr_r.origin.x.0, ty, publisher, C_TX2, 1);
            paint_toggle(
                t,
                rect(st_r.origin.x.0 + 4, rr.origin.y.0 + 4, 34, 18),
                on,
                accent_rgb(d.accent),
            );
            let mut stb = [0u8; 24];
            let mut stl = 0usize;
            let mut nb = [0u8; 12];
            push_bytes(&mut stb, &mut stl, "阶段 ");
            push_bytes(&mut stb, &mut stl, fmt_u32((idx + 1) as u32, &mut nb));
            draw_text_clipped(
                t,
                loc_r.origin.x.0,
                ty,
                buf_as_str(&stb, stl),
                C_TX2,
                1,
                Some(trig_r.origin.x.0.saturating_sub(4)),
            );
            draw_text_clipped(
                t,
                trig_r.origin.x.0,
                ty,
                desc,
                C_TX3,
                1,
                Some(cmd_r.origin.x.0 + cmd_r.w.0),
            );
        } else if wide {
            let it = MOCK_STARTUP[idx];
            if publisher == "第三方" {
                draw_text(t, pubr_r.origin.x.0, ty, "第三方", C_WARN, 1);
            } else {
                draw_text(t, pubr_r.origin.x.0, ty, publisher, C_TX2, 1);
            }
            paint_toggle(
                t,
                rect(st_r.origin.x.0 + 4, rr.origin.y.0 + 4, 34, 18),
                on,
                accent_rgb(d.accent),
            );
            draw_text_clipped(
                t,
                loc_r.origin.x.0,
                ty,
                it.location,
                C_TX2,
                1,
                Some(trig_r.origin.x.0.saturating_sub(4)),
            );
            draw_text_clipped(
                t,
                trig_r.origin.x.0,
                ty,
                it.trigger,
                C_TX2,
                1,
                Some(cmd_r.origin.x.0.saturating_sub(4)),
            );
            draw_text_clipped(
                t,
                cmd_r.origin.x.0,
                ty,
                it.command,
                if it.missing { C_WARN } else { C_TX3 },
                1,
                Some(cmd_r.origin.x.0 + cmd_r.w.0),
            );
            if it.missing {
                // 文件不存在：把提示叠在发布者后面（截图里的黄色提示）。
                let px = pubr_r.origin.x.0 + 46;
                if px + 66 < st_r.origin.x.0 {
                    draw_text(t, px, ty, "文件不存在", C_WARN, 1);
                }
            }
        } else {
            draw_text(t, pubr_r.origin.x.0, ty, publisher, C_TX2, 1);
            paint_toggle(
                t,
                rect(st_r.origin.x.0 + 2, rr.origin.y.0 + 4, 34, 18),
                on,
                accent_rgb(d.accent),
            );
        }
        shown += 1;
    }
    if n == 0 {
        paint_monitor_empty_state(
            t,
            list,
            Icon::Power,
            d.accent,
            "暂无启动项",
            "检测到启动项后会显示在这里",
        );
    }
    paint_monitor_scrollbar(d, t, list, n, max_rows, scroll);

    // ADR-836：底栏内容带垂直居中（分隔线不变，按钮/文字下移到对称位置）。
    let band = d.monitor_footer_band_rect();
    let footer_y = band.origin.y.0;
    blend_rect(
        t,
        rect(
            band.origin.x.0,
            footer_y.saturating_sub(12),
            band.w.0,
            1,
        ),
        C_DIVIDER,
    );
    let sel = d.monitor.startup_selected();
    let sel_on = sel.map(|i| d.monitor.startup_enabled(i)).unwrap_or(false);
    let eb = d.monitor_foot_btn_rect();
    paint_mon_action_btn(
        d,
        t,
        eb,
        Icon::Power,
        if live {
            "内核只读"
        } else if sel.is_some() && sel_on {
            "禁用"
        } else {
            "启用"
        },
        sel.is_some() && !live,
        sel_on,
    );
    let text_x = body.origin.x.0 + 12;
    let text_max = eb.origin.x.0.saturating_sub(8);
    if !paint_mon_notice(d, t, text_x, footer_y + 4, text_max) {
        let mut sb = [0u8; 96];
        let mut sl = 0usize;
        let mut t1 = [0u8; 12];
        push_bytes(&mut sb, &mut sl, if live { "已激活 " } else { "已启用 " });
        push_bytes(
            &mut sb,
            &mut sl,
            fmt_u32(d.monitor.startup_enabled_count() as u32, &mut t1),
        );
        push_bytes(&mut sb, &mut sl, " / 共 ");
        push_bytes(&mut sb, &mut sl, fmt_u32(n as u32, &mut t1));
        push_bytes(&mut sb, &mut sl, " 项");
        draw_text_clipped(
            t,
            text_x,
            footer_y + 4,
            buf_as_str(&sb, sl),
            C_TX3,
            1,
            Some(text_max),
        );
    }
}

fn paint_toggle<T: PixelTarget>(t: &mut T, r: Rect, on: bool, accent: u32) {
    let track = rect(r.origin.x.0, r.origin.y.0 + r.h.0.saturating_sub(18) / 2, 34, 18);
    fill_round(t, track, 9, if on { accent } else { C_BTN });
    if !on {
        stroke_round(t, track, 9, 1, C_LINE, false);
    }
    let cy = track.origin.y.0 + 9;
    let cx = if on {
        track.origin.x.0 + 34 - 9
    } else {
        track.origin.x.0 + 9
    };
    fill_circle(t, cx, cy, 6, C_WHITE);
    let _ = r;
}

fn paint_monitor_conns<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let body = d.monitor_body_rect();
    let heads = ["进程", "PID", "协议", "本地地址", "本地端口", "远程地址", "远程端口", "状态"];
    let mut h = 0usize;
    while h < 8 {
        let hr = d.monitor_conn_head_rect(h);
        draw_text(
            t,
            hr.origin.x.0 + if h == 0 { 12 } else { 0 },
            hr.origin.y.0 + 2,
            heads[h],
            C_TX3,
            1,
        );
        h += 1;
    }
    blend_rect(
        t,
        rect(
            body.origin.x.0,
            body.origin.y.0 + 20,
            body.w.0,
            1,
        ),
        C_DIVIDER,
    );
    let list = d.monitor_list_rect();
    let max_rows = (list.h.0 / 26) as usize;
    let n = d.monitor.conn_visible_count();
    let scroll = d.monitor.scroll as usize;
    let c_proc = d.monitor_conn_head_rect(0);
    let c_pid = d.monitor_conn_head_rect(1);
    let c_proto = d.monitor_conn_head_rect(2);
    let c_local = d.monitor_conn_head_rect(3);
    let c_lport = d.monitor_conn_head_rect(4);
    let c_remote = d.monitor_conn_head_rect(5);
    let c_rport = d.monitor_conn_head_rect(6);
    let c_state = d.monitor_conn_head_rect(7);
    let accent = accent_rgb(d.accent);
    let mut shown = 0usize;
    while shown < max_rows && scroll + shown < n {
        let Some(idx) = d.monitor.conn_visible_index(scroll + shown) else {
            break;
        };
        let cn = d.monitor.conn_display(idx);
        let rr = d.monitor_row_rect(shown);
        let hl = rect(
            rr.origin.x.0,
            rr.origin.y.0 + 1,
            rr.w.0,
            rr.h.0.saturating_sub(2),
        );
        if d.monitor.conn_selected() == Some(idx) {
            blend_round(t, hl, 6, accent_soft(d.accent));
        } else if d.hover_is(rr) {
            fill_round(t, hl, 6, C_BG3);
        }
        let ty = rr.origin.y.0 + 5;
        let (dot, state_col) = match cn.state {
            "已连接" => (C_GREEN, C_GREEN),
            "关闭中" => (C_WARN, C_WARN),
            _ => (accent, accent_ink(d.accent)),
        };
        draw_text_clipped(
            t,
            c_proc.origin.x.0 + 12,
            ty,
            cn.proc_name,
            C_TX,
            1,
            Some(c_proc.origin.x.0 + c_proc.w.0.saturating_sub(4)),
        );
        let mut pb = [0u8; 12];
        let pid_text = if cn.pid == 0xFFFF {
            "—"
        } else {
            fmt_u32(cn.pid as u32, &mut pb)
        };
        draw_text(
            t,
            c_pid.origin.x.0,
            ty,
            pid_text,
            C_TX2,
            1,
        );
        draw_text(t, c_proto.origin.x.0, ty, cn.proto, C_TX2, 1);
        if cn.v6 {
            let br = rect(c_proto.origin.x.0 + 30, rr.origin.y.0 + 6, 22, 14);
            blend_round(t, br, 4, accent_soft(d.accent));
            draw_text(t, br.origin.x.0 + 4, br.origin.y.0, "v6", accent_ink(d.accent), 1);
        }
        draw_text_clipped(
            t,
            c_local.origin.x.0,
            ty,
            cn.local(),
            C_TX,
            1,
            Some(c_lport.origin.x.0.saturating_sub(4)),
        );
        draw_text(t, c_lport.origin.x.0, ty, cn.lport(), C_TX2, 1);
        draw_text_clipped(
            t,
            c_remote.origin.x.0,
            ty,
            cn.remote(),
            C_TX2,
            1,
            Some(c_rport.origin.x.0.saturating_sub(4)),
        );
        draw_text(t, c_rport.origin.x.0, ty, cn.rport(), C_TX2, 1);
        fill_circle(t, c_state.origin.x.0 + 2, rr.origin.y.0 + 13, 3, dot);
        draw_text(t, c_state.origin.x.0 + 12, ty, cn.state, state_col, 1);
        shown += 1;
    }
    if n == 0 {
        paint_monitor_empty_state(
            t,
            list,
            Icon::Globe,
            d.accent,
            "暂无连接",
            "当前没有活动连接，建立网络连接后会显示在这里",
        );
    }
    paint_monitor_scrollbar(d, t, list, n, max_rows, scroll);

    // ADR-836：底栏内容带垂直居中（分隔线不变，按钮/文字下移到对称位置）。
    let band = d.monitor_footer_band_rect();
    let footer_y = band.origin.y.0;
    blend_rect(
        t,
        rect(
            band.origin.x.0,
            footer_y.saturating_sub(12),
            band.w.0,
            1,
        ),
        C_DIVIDER,
    );
    let eb = d.monitor_foot_btn_rect();
    paint_mon_action_btn(
        d,
        t,
        eb,
        Icon::Power,
        "断开连接",
        d.monitor.conn_selected().is_some(),
        true,
    );
    let text_x = body.origin.x.0 + 12;
    let text_max = eb.origin.x.0.saturating_sub(8);
    if !paint_mon_notice(d, t, text_x, footer_y + 4, text_max) {
        let udp = d.monitor.conn_udp_count() as u32;
        let mut sb = [0u8; 96];
        let mut sl = 0usize;
        let mut t1 = [0u8; 12];
        push_bytes(&mut sb, &mut sl, "监听 ");
        push_bytes(
            &mut sb,
            &mut sl,
            fmt_u32(d.monitor.conn_state_count("监听") as u32, &mut t1),
        );
        push_bytes(&mut sb, &mut sl, " · 已连接 ");
        push_bytes(
            &mut sb,
            &mut sl,
            fmt_u32(d.monitor.conn_state_count("已连接") as u32, &mut t1),
        );
        push_bytes(&mut sb, &mut sl, " · UDP ");
        push_bytes(&mut sb, &mut sl, fmt_u32(udp, &mut t1));
        if d.monitor.conns_live() {
            push_bytes(&mut sb, &mut sl, " · 实时 socket 表");
        } else {
            push_bytes(&mut sb, &mut sl, " · 双击连接可转到对应进程");
        }
        draw_text_clipped(
            t,
            text_x,
            footer_y + 4,
            buf_as_str(&sb, sl),
            C_TX3,
            1,
            Some(text_max),
        );
    }
}

// ---- ADR-835：组件 / 设置通用卡片页 ----

fn paint_cfg_control<T: PixelTarget>(
    d: &Desktop,
    t: &mut T,
    rr: Rect,
    row: CfgRow,
    val: u8,
    on: bool,
    is_set: bool,
    cat: usize,
    ridx: usize,
) {
    let accent = accent_rgb(d.accent);
    let right = rr.origin.x.0 + rr.w.0.saturating_sub(14);
    match row.kind {
        CFG_TOGGLE => {
            let tr = rect(right.saturating_sub(34), rr.origin.y.0 + 14, 34, 18);
            fill_round(t, tr, 9, if on { accent } else { C_BTN });
            if !on {
                stroke_round(t, tr, 9, 1, C_LINE, false);
            }
            let cx = if on { tr.origin.x.0 + 25 } else { tr.origin.x.0 + 9 };
            fill_circle(t, cx, tr.origin.y.0 + 9, 6, C_WHITE);
        }
        CFG_CYCLE => {
            let opt = row.opts.get(val as usize).copied().unwrap_or("");
            let w = (text_w(opt, 1) + 38).clamp(76, 220);
            let pr = d.monitor_cfg_select_rect(is_set, cat, ridx).unwrap_or_else(|| {
                rect(right.saturating_sub(w), rr.origin.y.0 + 12, w, 22)
            });
            let open = d.monitor.cfg_dropdown_open() && d.monitor.cfg_dropdown_row() == ridx;
            fill_round(t, pr, MON_CTRL_RADIUS, C_BG3);
            if open || d.hover_is(rr) {
                blend_round(t, pr, MON_CTRL_RADIUS, C_FLUENT_HOVER);
            }
            stroke_round(
                t,
                pr,
                MON_CTRL_RADIUS,
                1,
                if open {
                    accent
                } else if d.hover_is(rr) {
                    accent_rgba(d.accent)
                } else {
                    C_LINE
                },
                false,
            );
            draw_text(
                t,
                pr.origin.x.0 + 10,
                text_vcenter_y(pr.origin.y.0, pr.h.0, opt),
                opt,
                C_TX,
                1,
            );
            draw_icon(
                t,
                rect(pr.origin.x.0 + pr.w.0 - 18, pr.origin.y.0 + 6, 10, 10),
                Icon::ChevronDown,
                C_TX2,
                false,
            );
        }
        CFG_BUTTON => {
            let label = row.opts.first().copied().unwrap_or(row.title);
            let w = text_w(label, 1) + 28;
            let pr = rect(right.saturating_sub(w), rr.origin.y.0 + 12, w, 22);
            fill_round(t, pr, MON_CTRL_RADIUS, if d.hover_is(rr) { C_BTN_HOVER } else { C_BTN });
            stroke_round(
                t,
                pr,
                MON_CTRL_RADIUS,
                1,
                if d.hover_is(rr) { accent_rgba(d.accent) } else { C_LINE },
                false,
            );
            draw_text_center(
                t,
                pr.origin.x.0 + pr.w.0 / 2,
                text_vcenter_y(pr.origin.y.0, pr.h.0, label),
                label,
                C_TX,
                1,
            );
        }
        CFG_VALUE => {
            let label = row.opts.first().copied().unwrap_or("—");
            draw_text_right(
                t,
                right,
                text_vcenter_y(rr.origin.y.0 + 12, 22, label),
                label,
                C_TX3,
                1,
            );
        }
        _ => {}
    }
}

/// ADR-859：配置选项行左侧「标题 + 两行说明」墨迹块在行盒内整体垂直居中。
/// 返回 `(title_y, desc_y)` 两行 draw_text 起点；两行墨迹之间保持 3px 间距，余数 1px 落下方。
fn cfg_row_label_y(rr: Rect, title: &str, desc: &str) -> (u16, u16) {
    const GAP: u16 = 3;
    let (tt, tb) = text_ink_bounds(title).unwrap_or((0, 13));
    let (dt, db) = text_ink_bounds(desc).unwrap_or((0, 13));
    let th = tb.saturating_sub(tt).saturating_add(1);
    let dh = db.saturating_sub(dt).saturating_add(1);
    let total = th.saturating_add(GAP).saturating_add(dh);
    let ink_top = rr.origin.y.0 + rr.h.0.saturating_sub(total) / 2;
    (
        ink_top.saturating_sub(tt),
        ink_top.saturating_add(th).saturating_add(GAP).saturating_sub(dt),
    )
}

fn paint_cfg_page<T: PixelTarget>(d: &Desktop, t: &mut T, is_set: bool) {
    let cat = if is_set {
        d.monitor.set_cat() as usize
    } else {
        d.monitor.comp_cat() as usize
    };
    let names: &[&str] = if is_set {
        &SET_CAT_NAMES
    } else {
        &COMP_CAT_NAMES
    };
    let rows: &[CfgRow] = if is_set {
        SET_CATS[cat.min(SET_CAT_COUNT - 1)].rows
    } else {
        COMP_CATS[cat.min(COMP_CAT_COUNT - 1)].rows
    };
    let accent = accent_rgb(d.accent);
    let nav = d.monitor_cfg_nav_rect();
    // 左侧分类导航
    let mut i = 0usize;
    while i < names.len() {
        let nr = d.monitor_cfg_nav_item_rect(i);
        // ADR-848：分类卡片贴正文左缘铺满导航栏（与进程页卡片外缘一致）。
        let card = nr;
        if i == cat {
            blend_round(t, card, MON_CTRL_RADIUS, accent_soft(d.accent));
            stroke_round(t, card, MON_CTRL_RADIUS, 1, accent_rgba(d.accent), false);
        } else if d.hover_is(nr) {
            fill_round(t, card, MON_CTRL_RADIUS, C_BG3);
        }
        draw_text(
            t,
            card.origin.x.0 + 12,
            text_vcenter_y(card.origin.y.0, card.h.0, names[i]),
            names[i],
            if i == cat { C_TX } else { C_TX2 },
            1,
        );
        // 左侧强调条
        if i == cat {
            fill_round(
                t,
                rect(nav.origin.x.0 + 2, card.origin.y.0 + 7, 3, 16),
                1,
                accent,
            );
        }
        i += 1;
    }
    // 右侧卡片列表
    let mut row = 0usize;
    while row < rows.len() {
        let it = rows[row];
        let rr = d.monitor_cfg_row_rect(is_set, cat, row);
        let (val, on) = if is_set {
            d.monitor.set_row_state(row)
        } else {
            d.monitor.comp_row_state(row)
        };
        fill_round(t, rr, 10, C_BG2);
        let hov = d.hover_is(rr);
        stroke_round(
            t,
            rr,
            10,
            1,
            if hov { accent_rgba(d.accent) } else { C_LINE },
            false,
        );
        // ADR-859：普通 46px 选项行把左侧「标题 + 说明」两行墨迹块整体垂直居中；
        // 84px 的 CFG_CHECKS 行标题仍在顶部，给下方复选框组留空间。
        let (title_y, desc_y) = if it.kind == CFG_CHECKS {
            (rr.origin.y.0 + 5, rr.origin.y.0 + 22)
        } else {
            cfg_row_label_y(rr, it.title, it.desc)
        };
        draw_text_clipped(
            t,
            rr.origin.x.0 + 14,
            title_y,
            it.title,
            C_TX,
            1,
            Some(rr.origin.x.0 + rr.w.0.saturating_sub(120)),
        );
        draw_text_clipped(
            t,
            rr.origin.x.0 + 14,
            desc_y,
            it.desc,
            C_TX3,
            1,
            Some(rr.origin.x.0 + rr.w.0.saturating_sub(240)),
        );
        if it.kind == CFG_CHECKS && !is_set && cat == 1 && row == 1 {
            let mut k = 0usize;
            while k < 6 {
                let cr = d.monitor_comp_check_rect(k);
                let bx = rect(cr.origin.x.0, cr.origin.y.0 + 2, 14, 14);
                let checked = d.monitor.comp_check(k);
                if checked {
                    fill_round(t, bx, 4, accent);
                    fill_circle(t, bx.origin.x.0 + 7, bx.origin.y.0 + 7, 3, C_WHITE);
                } else {
                    fill_round(t, bx, 4, C_BG3);
                    stroke_round(t, bx, 4, 1, C_LINE, false);
                }
                draw_text(
                    t,
                    cr.origin.x.0 + 20,
                    cr.origin.y.0 + 1,
                    COMP_CHECK_LABELS[k],
                    if checked { C_TX } else { C_TX2 },
                    1,
                );
                k += 1;
            }
        } else {
            paint_cfg_control(d, t, rr, it, val, on, is_set, cat, row);
        }
        row += 1;
    }
    // ADR-855：下拉选项浮层画在所有卡片行之后，避免被后续行遮挡。
    if d.monitor.cfg_dropdown_open() && d.monitor.cfg_dropdown_row() < rows.len() {
        paint_cfg_dropdown_menu(d, t, is_set, cat, d.monitor.cfg_dropdown_row());
    }
}

/// ADR-855：组件 / 设置页 `CFG_CYCLE` 下拉选项菜单（4px 圆角、当前项强调底 + Check）。
fn paint_cfg_dropdown_menu<T: PixelTarget>(
    d: &Desktop,
    t: &mut T,
    is_set: bool,
    cat: usize,
    row: usize,
) {
    let Some(r) = (if is_set {
        SET_CATS.get(cat).and_then(|c| c.rows.get(row))
    } else {
        COMP_CATS.get(cat).and_then(|c| c.rows.get(row))
    }) else {
        return;
    };
    let Some(menu) = d.monitor_cfg_dd_menu_rect(is_set, cat, row) else {
        return;
    };
    let cur = if is_set {
        d.monitor.set_row_state(row).0
    } else {
        d.monitor.comp_row_state(row).0
    };
    blend_round(
        t,
        rect(menu.origin.x.0 + 2, menu.origin.y.0 + 3, menu.w.0, menu.h.0),
        8,
        argb(0x50, 0x000000),
    );
    fill_round(t, menu, MON_CTRL_RADIUS, C_BG3);
    stroke_round(t, menu, MON_CTRL_RADIUS, 1, C_LINE, false);
    let mut i = 0usize;
    while i < r.opts.len() {
        let Some(ir) = d.monitor_cfg_dd_item_rect(is_set, cat, row, i) else {
            break;
        };
        if i == cur as usize {
            blend_round(t, ir, MON_CTRL_RADIUS, accent_soft(d.accent));
        }
        if d.hover_is(ir) {
            blend_round(t, ir, MON_CTRL_RADIUS, C_FLUENT_HOVER);
        }
        if i == cur as usize {
            draw_icon(
                t,
                rect(ir.origin.x.0 + 8, ir.origin.y.0 + 7, 12, 12),
                Icon::Check,
                accent_rgb(d.accent),
                false,
            );
        }
        let label = r.opts[i];
        draw_text(
            t,
            ir.origin.x.0 + 26,
            text_vcenter_y(ir.origin.y.0, ir.h.0, label),
            label,
            if i == cur as usize { C_TX } else { C_TX2 },
            1,
        );
        i += 1;
    }
}

fn paint_monitor_about<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let body = d.monitor_body_rect();
    let accent = accent_rgb(d.accent);
    let cx = body.origin.x.0 + body.w.0 / 2;
    // 圆形应用图标
    let icon = rect(cx.saturating_sub(34), body.origin.y.0, 68, 68);
    fill_round(t, icon, 34, accent);
    stroke_round(t, icon, 34, 1, accent_rgba(d.accent), false);
    draw_text_center(t, cx, body.origin.y.0 + 20, "A", on_accent(d.accent), 2);
    draw_text_center(t, cx, body.origin.y.0 + 82, "Aurora 任务监视器", C_TX, 2);
    draw_text_center(t, cx, body.origin.y.0 + 112, "版本 v0.9.2 · 演示界面", C_TX3, 1);

    let card_w = body.w.0.saturating_sub(40).min(560);
    let card = rect(
        cx.saturating_sub(card_w / 2),
        body.origin.y.0 + 140,
        card_w,
        192,
    );
    fill_round(t, card, 12, C_BG2);
    stroke_round(t, card, 12, 1, C_LINE, false);
    let info: [(&str, &str); 4] = [
        ("数据来源", "内核 taskmon 快照（真实）+ 静态演示表（标注演示）"),
        ("界面参考", "Ray-lea/Argus v0.9.2 截图（九页布局）"),
        ("运行环境", "Aurora OS · AUI · 无堆 · 无 GPU"),
        ("许可", "MIT"),
    ];
    let mut i = 0usize;
    while i < 4 {
        let y = card.origin.y.0 + 16 + i as u16 * 42;
        draw_text(t, card.origin.x.0 + 18, y, info[i].0, C_TX3, 1);
        draw_text_clipped(
            t,
            card.origin.x.0 + 96,
            y,
            info[i].1,
            C_TX,
            1,
            Some(card.origin.x.0 + card.w.0.saturating_sub(14)),
        );
        if i < 3 {
            blend_rect(
                t,
                rect(card.origin.x.0 + 16, y + 26, card.w.0.saturating_sub(32), 1),
                C_DIVIDER,
            );
        }
        i += 1;
    }
    let notes = [
        "本界面不读取真实服务 / 启动项 / 套接字 / GPU 传感器",
        "演示数字只存在于本次运行，不落盘、不进入内核接口",
        "真实读数以 live 快照为准；布局参考 Ray-lea/Argus v0.9.2",
    ];
    let mut k = 0usize;
    while k < notes.len() {
        draw_text_center(
            t,
            cx,
            card.origin.y.0 + card.h.0 + 14 + k as u16 * 20,
            notes[k],
            C_TX3,
            1,
        );
        k += 1;
    }
}

fn paint_monitor<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let c = d.content_rect(App::Monitor);
    fill_rect(t, c, C_BG2);
    let tabs = d.monitor_tabs_rect();
    segmented(t, tabs, &MON_TAB_LABELS, d.monitor.tab as usize, d.accent);
    // 顶部摘要（ADR-835：九页签后宽度变窄；只留 CPU/内存/任务，演示模式追加「 · 演示」，
    // 放不下时退化为 CPU + 内存）。
    let right = c.origin.x.0 + c.w.0.saturating_sub(14);
    let left_limit = tabs.origin.x.0 + tabs.w.0 + 8;
    let max_w = right.saturating_sub(left_limit);
    let mut hb = [0u8; 64];
    let mut hl = 0usize;
    let mut b0 = [0u8; 16];
    let mut b1 = [0u8; 16];
    let mut b3 = [0u8; 12];
    push_bytes(&mut hb, &mut hl, "CPU ");
    push_bytes(&mut hb, &mut hl, fmt_u8_pct(d.monitor.cpu_now(), &mut b0));
    push_bytes(&mut hb, &mut hl, " · 内存 ");
    push_bytes(&mut hb, &mut hl, fmt_u8_pct(d.monitor.mem_now(), &mut b1));
    push_bytes(&mut hb, &mut hl, " · 任务 ");
    push_bytes(
        &mut hb,
        &mut hl,
        fmt_u32(d.monitor.tasks_total() as u32, &mut b3),
    );
    if d.monitor.truncated() {
        push_bytes(&mut hb, &mut hl, "+");
    }
    if !d.monitor.is_live() {
        push_bytes(&mut hb, &mut hl, " · 演示");
    }
    let sum = buf_as_str(&hb, hl);
    let sum_y = tabs.origin.y.0 + 6;
    if text_w(sum, 1) > max_w {
        let mut sb = [0u8; 32];
        let mut sl = 0usize;
        let mut s0 = [0u8; 16];
        let mut s1 = [0u8; 16];
        push_bytes(&mut sb, &mut sl, "CPU ");
        push_bytes(&mut sb, &mut sl, fmt_u8_pct(d.monitor.cpu_now(), &mut s0));
        push_bytes(&mut sb, &mut sl, " · 内存 ");
        push_bytes(&mut sb, &mut sl, fmt_u8_pct(d.monitor.mem_now(), &mut s1));
        draw_text_right(t, right, sum_y, buf_as_str(&sb, sl), C_TX3, 1);
    } else {
        draw_text_right(t, right, sum_y, sum, C_TX3, 1);
    }

    // ADR-844：监视器不再铺正文 C_CARD 底板；整个 content_rect 已是 C_BG2，
    // 卡片左右的页边距、上下间隙都由同一 C_BG2 背景铺满。
    match d.monitor.tab {
        MON_TAB_PROCS => paint_monitor_procs(d, t),
        MON_TAB_PERF => paint_monitor_perf(d, t),
        MON_TAB_SERVICES => paint_monitor_services(d, t),
        MON_TAB_STARTUP => paint_monitor_startup(d, t),
        MON_TAB_CONNS => paint_monitor_conns(d, t),
        MON_TAB_HIST => paint_monitor_hist(d, t),
        MON_TAB_COMPONENTS => paint_cfg_page(d, t, false),
        MON_TAB_SETTINGS => paint_cfg_page(d, t, true),
        _ => paint_monitor_about(d, t),
    }
    if d.monitor.detail_open() {
        paint_monitor_detail(d, t);
    }
}

/// ADR-845：进程「详细信息」模态浮层（点击任意处或 Esc 关闭）。
fn paint_monitor_detail<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let c = d.content_rect(App::Monitor);
    blend_rect(t, c, argb(0x99, 0x000000));
    let Some(task) = d.monitor.selected_task() else {
        return;
    };
    let w = 430u16.min(c.w.0);
    let h = 386u16.min(c.h.0);
    let x = c.origin.x.0 + c.w.0.saturating_sub(w) / 2;
    let y = c.origin.y.0 + c.h.0.saturating_sub(h) / 2;
    let panel = rect(x, y, w, h);
    glass_panel_ex(
        t,
        panel,
        argb(0xF2, 0x17_1D_29),
        12,
        PANEL_SHADOW_SPREAD,
        PANEL_SHADOW_OFFSET_Y,
        0x88,
    );
    stroke_round(t, panel, 12, 1, C_LINE, false);
    draw_text(t, x + 20, y + 16, "进程详细信息", C_TX, 2);
    blend_rect(t, rect(x + 16, y + 46, w.saturating_sub(32), 1), C_DIVIDER);

    let mut rows: [(&str, &str); 16] = [("", ""); 16];
    let mut nrows = 0usize;
    macro_rules! mrow {
        ($k:expr, $v:expr) => {{
            if nrows < rows.len() {
                rows[nrows] = ($k, $v);
                nrows += 1;
            }
        }};
    }
    mrow!("名称", task.name());
    let mut pb = [0u8; 12];
    let pid_s = fmt_u32(task.pid as u32, &mut pb);
    mrow!("PID", pid_s);
    let mut tb = [0u8; 12];
    let tid_s = fmt_u32(task.tid as u32, &mut tb);
    mrow!("TID", tid_s);
    mrow!(
        "状态",
        if d.monitor.suspended_of(&task) {
            "已暂停"
        } else {
            task.state_label()
        }
    );
    let mut cbuf = [0u8; 20];
    let mut cl = 0usize;
    let mut ct10 = [0u8; 16];
    push_bytes(&mut cbuf, &mut cl, fmt_tenths(task.cpu_permille, &mut ct10));
    push_bytes(&mut cbuf, &mut cl, "%");
    let cpu_s = buf_as_str(&cbuf, cl);
    mrow!("CPU", cpu_s);
    let mut mbuf = [0u8; 24];
    let mem_s = fmt_size_kb(task.mem_kb, &mut mbuf);
    mrow!("内存", mem_s);
    let mut thb = [0u8; 12];
    let ths = fmt_u32(task.threads as u32, &mut thb);
    mrow!("线程", ths);
    let prio = d.monitor.prio_of(&task).unwrap_or(1).min(3) as usize;
    mrow!("CPU 优先级", MON_PRIO_LABELS[prio]);
    let iop = d.monitor.io_prio_of(&task).unwrap_or(1).min(3) as usize;
    mrow!("I/O 优先级", MON_IO_LABELS[iop]);
    let mp = d.monitor.mem_prio_of(&task).unwrap_or(1).min(3) as usize;
    mrow!("内存优先级", MON_MEM_LABELS[mp]);
    mrow!(
        "效率模式",
        if d.monitor.efficiency_of(&task) { "开" } else { "关" }
    );
    mrow!(
        "观察进程",
        if d.monitor.watching_of(&task) { "是" } else { "否" }
    );
    let rc = d.monitor.rule_cpu_of(&task);
    let rm = d.monitor.rule_mem_of(&task);
    mrow!(
        "规则",
        if rc && rm {
            "CPU + 内存"
        } else if rc {
            "CPU"
        } else if rm {
            "内存"
        } else {
            "无"
        }
    );
    let mut path_buf = [0u8; 64];
    let path_s: &str = if d.monitor.is_live() {
        "—"
    } else {
        let pre = b"/DEMO/";
        path_buf[..pre.len()].copy_from_slice(pre);
        let nb = task.name().as_bytes();
        let n = (pre.len() + nb.len()).min(path_buf.len());
        path_buf[pre.len()..n].copy_from_slice(&nb[..n - pre.len()]);
        core::str::from_utf8(&path_buf[..n]).unwrap_or("—")
    };
    mrow!("路径", path_s);
    let mut i = 0usize;
    while i < nrows {
        let ry = y + 58 + i as u16 * 21;
        draw_text(t, x + 22, ry, rows[i].0, C_TX3, 1);
        draw_text_clipped(
            t,
            x + 142,
            ry,
            rows[i].1,
            C_TX,
            1,
            Some(x + w.saturating_sub(18)),
        );
        i += 1;
    }
    draw_text_right(t, x + w.saturating_sub(18), y + h.saturating_sub(26), "Esc 或点击任意处关闭", C_TX3, 1);
}

fn paint_browser<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let c = d.content_rect(App::Browser);
    fill_rect(t, c, C_BG2);
    let tb = rect(c.origin.x.0, c.origin.y.0, c.w.0, 44);
    fill_rect(t, tb, C_BG1);
    fill_rect(
        t,
        rect(tb.origin.x.0, tb.origin.y.0 + 43, tb.w.0, 1),
        C_LINE,
    );
    let nav = [Icon::Back, Icon::Forward, Icon::Up];
    let mut i = 0usize;
    while i < 3 {
        let nr = rect(
            tb.origin.x.0 + 10 + i as u16 * 34,
            tb.origin.y.0 + 6,
            32,
            32,
        );
        let hov = d.hover_is(nr);
        if hov {
            fill_round(t, nr, 8, C_BG3);
        }
        draw_icon(
            t,
            rect(nr.origin.x.0 + 8, nr.origin.y.0 + 8, 16, 16),
            nav[i],
            C_TX2,
            false,
        );
        i += 1;
    }
    let addr = rect(
        tb.origin.x.0 + 116,
        tb.origin.y.0 + 7,
        tb.w.0.saturating_sub(116 + 12),
        30,
    );
    fill_round(t, addr, 10, C_BG3);
    stroke_round(t, addr, 10, 1, C_LINE, false);
    draw_icon(
        t,
        rect(addr.origin.x.0 + 10, addr.origin.y.0 + 7, 16, 16),
        Icon::Shield,
        accent_rgb(d.accent),
        false,
    );
    draw_text(
        t,
        addr.origin.x.0 + 32,
        addr.origin.y.0 + 7,
        "aurora://start",
        C_TX2,
        1,
    );
    // 起始页
    let cx = c.origin.x.0 + c.w.0 / 2;
    draw_text_center(t, cx, c.origin.y.0 + 84, "Aurora", accent_ink(d.accent), 2);
    draw_text_center(
        t,
        cx,
        c.origin.y.0 + 124,
        "自研浏览器 · 演示起始页",
        C_TX2,
        1,
    );
    let cards = [
        ("文件", "浏览本地文件", Icon::Folder),
        ("终端", "打开系统终端", Icon::Terminal),
        ("文档", "查看待办文档", Icon::FileText),
        ("设置", "外观与桌面设置", Icon::Gear),
    ];
    let gap = 12u16;
    let card_w = c.w.0.saturating_sub(80 + gap) / 2;
    let start_y = c.origin.y.0 + 160;
    let mut k = 0usize;
    while k < 4 {
        let col = (k % 2) as u16;
        let row = (k / 2) as u16;
        let cr = rect(
            c.origin.x.0 + 40 + col * (card_w + gap),
            start_y + row * 88,
            card_w,
            76,
        );
        fill_round(t, cr, 12, C_CARD);
        draw_icon(
            t,
            rect(cr.origin.x.0 + 14, cr.origin.y.0 + 16, 28, 28),
            cards[k].2,
            accent_rgb(d.accent),
            false,
        );
        draw_text(
            t,
            cr.origin.x.0 + 54,
            cr.origin.y.0 + 18,
            cards[k].0,
            C_TX,
            1,
        );
        draw_text(
            t,
            cr.origin.x.0 + 54,
            cr.origin.y.0 + 40,
            cards[k].1,
            C_TX3,
            1,
        );
        k += 1;
    }
    draw_text_center(
        t,
        cx,
        c.origin.y.0 + c.h.0.saturating_sub(32),
        "未接入网络栈 · 仅演示起始页",
        C_TX3,
        1,
    );
}

// ---------------------------------------------------------------------------
// 图片查看器（host-ui `ui/apps/photos-app.slint` + `src/photos.rs` 逐项对齐）
// ---------------------------------------------------------------------------

/// 8 张演示底图 ridge 用的 64 段正弦表（Q12，`sin(2πk/64)*4096`）。
const PHOTO_SIN64: [i16; 65] = [
    0, 401, 799, 1189, 1567, 1931, 2276, 2598, 2896, 3166, 3406, 3612, 3784, 3920, 4017, 4076,
    4096, 4076, 4017, 3920, 3784, 3612, 3406, 3166, 2896, 2598, 2276, 1931, 1567, 1189, 799, 401,
    0, -401, -799, -1189, -1567, -1931, -2276, -2598, -2896, -3166, -3406, -3612, -3784, -3920,
    -4017, -4076, -4096, -4076, -4017, -3920, -3784, -3612, -3406, -3166, -2896, -2598, -2276,
    -1931, -1567, -1189, -799, -401, 0,
];

/// 矩形裁剪目标（对应 host-ui 的 `clip: true`）：把子目标写入限制在 `r` 内。
struct RectClip<'a, T: PixelTarget> {
    inner: &'a mut T,
    r: Rect,
}

impl<'a, T: PixelTarget> RectClip<'a, T> {
    fn new(inner: &'a mut T, r: Rect) -> Self {
        RectClip { inner, r }
    }
}

impl<T: PixelTarget> PixelTarget for RectClip<'_, T> {
    fn size(&self) -> (aui_core::Px, aui_core::Px) {
        self.inner.size()
    }

    fn read_pixel(&self, x: u16, y: u16) -> Option<u32> {
        if rect_contains(self.r, x, y) {
            self.inner.read_pixel(x, y)
        } else {
            None
        }
    }

    fn fill_span(&mut self, y: u16, x0: u16, x1: u16, rgba: u32) {
        if y < self.r.origin.y.0 || y >= self.r.origin.y.0.saturating_add(self.r.h.0) {
            return;
        }
        let lo = x0.max(self.r.origin.x.0);
        let hi = x1.min(self.r.origin.x.0.saturating_add(self.r.w.0));
        if lo < hi {
            self.inner.fill_span(y, lo, hi, rgba);
        }
    }

    fn blend_span(&mut self, y: u16, x0: u16, x1: u16, argb: u32) {
        if y < self.r.origin.y.0 || y >= self.r.origin.y.0.saturating_add(self.r.h.0) {
            return;
        }
        let lo = x0.max(self.r.origin.x.0);
        let hi = x1.min(self.r.origin.x.0.saturating_add(self.r.w.0));
        if lo < hi {
            self.inner.blend_span(y, lo, hi, argb);
        }
    }
}

/// 平移裁剪目标：把虚拟坐标 `(x,y)` 映射到屏幕 `(x+ox, y+oy)`，并夹在视图矩形 `clip`
/// 与屏幕范围内。用于滚动中的缩略图 —— 顶边可能高于视口顶部，而 `Rect` 的 y 是 u16，
/// 表达不了负坐标；有了这层包装，圆角描边/渐变/文字都能按真实几何裁剪。
struct OffsetClip<'a, T: PixelTarget> {
    inner: &'a mut T,
    ox: i32,
    oy: i32,
    clip: Rect,
    vw: u16,
    vh: u16,
}

impl<'a, T: PixelTarget> OffsetClip<'a, T> {
    fn new(inner: &'a mut T, ox: i32, oy: i32, vw: u16, vh: u16, clip: Rect) -> Self {
        OffsetClip {
            inner,
            ox,
            oy,
            clip,
            vw,
            vh,
        }
    }

    /// 把虚拟线段映射为屏幕线段；落在视图/屏幕外返回 `None`。
    fn map_span(&self, y: u16, x0: u16, x1: u16) -> Option<(u16, u16, u16)> {
        let sy = self.oy + y as i32;
        if sy < 0 {
            return None;
        }
        let sy = sy as u16;
        let cy0 = self.clip.origin.y.0;
        let cy1 = cy0.saturating_add(self.clip.h.0);
        if sy < cy0 || sy >= cy1 {
            return None;
        }
        let (sw, _) = self.inner.size();
        let cl0 = self.clip.origin.x.0 as i32;
        let cl1 = (self.clip.origin.x.0 + self.clip.w.0).min(sw.0) as i32;
        let sx0 = (self.ox + x0 as i32).max(cl0).max(0);
        let sx1 = (self.ox + x1 as i32).min(cl1);
        if sx1 <= sx0 {
            None
        } else {
            Some((sy, sx0 as u16, sx1 as u16))
        }
    }
}

impl<T: PixelTarget> PixelTarget for OffsetClip<'_, T> {
    fn size(&self) -> (aui_core::Px, aui_core::Px) {
        (aui_core::Px(self.vw), aui_core::Px(self.vh))
    }

    fn read_pixel(&self, x: u16, y: u16) -> Option<u32> {
        let sx = self.ox + x as i32;
        let sy = self.oy + y as i32;
        if sx < 0 || sy < 0 {
            return None;
        }
        let (sx, sy) = (sx as u16, sy as u16);
        if rect_contains(self.clip, sx, sy) {
            self.inner.read_pixel(sx, sy)
        } else {
            None
        }
    }

    fn fill_span(&mut self, y: u16, x0: u16, x1: u16, rgba: u32) {
        if let Some((sy, lo, hi)) = self.map_span(y, x0, x1) {
            self.inner.fill_span(sy, lo, hi, rgba);
        }
    }

    fn blend_span(&mut self, y: u16, x0: u16, x1: u16, argb: u32) {
        if let Some((sy, lo, hi)) = self.map_span(y, x0, x1) {
            self.inner.blend_span(sy, lo, hi, argb);
        }
    }
}

/// 单通道线性插值：`a + (b-a)*t / 2^shift`（四舍五入）。
#[inline]
fn photo_lerp(a: u32, b: u32, t: u32, shift: u32) -> u32 {
    let d = (b as i32 - a as i32) * t as i32;
    let half = 1i32 << (shift - 1);
    let delta = if d >= 0 {
        (d + half) >> shift
    } else {
        -((-d + half) >> shift)
    };
    (a as i32 + delta).clamp(0, 255) as u32
}

/// 24 位 RGB 线性插值（`t` 为 `2^shift` 满量程）。
#[inline]
fn photo_mix_rgb(a: u32, b: u32, t: u32, shift: u32) -> u32 {
    (photo_lerp((a >> 16) & 0xFF, (b >> 16) & 0xFF, t, shift) << 16)
        | (photo_lerp((a >> 8) & 0xFF, (b >> 8) & 0xFF, t, shift) << 8)
        | photo_lerp(a & 0xFF, b & 0xFF, t, shift)
}

/// host-ui `photos.rs::base_image` 的整数定点版：`xn/yn` 为 [0,1] 的 Q16 坐标。
///
/// `color = mix(c1, c2, (x+y)/2)`；`glow = max(0, 1 - 4*((x-0.72)²+(y-0.28)²))`
/// 把颜色朝 `c3` 混 0.55；`|y - (0.62 + 0.12*sin(7x+index))| < 0.025` 处朝白色混 0.22。
fn photo_pixel(index: usize, meta: &PhotoMeta, xn: u32, yn: u32) -> u32 {
    let diag = ((xn + yn) >> 1).min(65536);
    let mut col = photo_mix_rgb(meta.c1, meta.c2, diag, 16);
    // glow：Q12 坐标，0.72*4096≈2949，0.28*4096≈1147；sq 是 Q24，`4*sq` 折到 Q12
    // 就是 `sq >> 10`（半径 0.5 内为正，中心 4096）。
    let dx = (xn >> 4) as i32 - 2949;
    let dy = (yn >> 4) as i32 - 1147;
    let sq = dx * dx + dy * dy;
    let glow = (4096 - (sq >> 10)).max(0) as u32;
    let gt = glow * 2253 / 4096; // 0.55 × 4096 ≈ 2253
    col = photo_mix_rgb(col, meta.c3, gt, 12);
    // ridge：角度 (7x + index) 弧度 → 圈数 Q16（1/(2π) ≈ 10430/65536）。
    let ang_q16 = ((xn as u64 * 7 + index as u64 * 65536) * 10430) >> 16;
    let frac = (ang_q16 & 0xFFFF) as u32;
    let k = (frac >> 10) as usize & 63;
    let rem = (frac & 1023) as i32;
    let s0 = PHOTO_SIN64[k] as i32;
    let s1 = PHOTO_SIN64[k + 1] as i32;
    let sin_q12 = s0 + (s1 - s0) * rem / 1024;
    // 0.62*65536≈40632，0.12*65536≈7864，0.025*65536≈1638，0.22*65536≈14418。
    let center = 40632 + sin_q12 * 7864 / 4096;
    if (yn as i32 - center).abs() < 1638 {
        col = photo_mix_rgb(col, 0xFF_FFFF, 14418, 16);
    }
    col
}

/// 140° 线性渐变圆角缩略图（Slint/CSS 角度：0° 自下向上，90° 自左向右，140° 右下向）。
fn paint_photo_thumb<T: PixelTarget>(t: &mut T, r: Rect, rad: u16, c1: u32, c2: u32) {
    if r.w.0 == 0 || r.h.0 == 0 {
        return;
    }
    let mut rc = RoundClip::new(t, r, rad);
    let w = r.w.0 as i32;
    let h = r.h.0 as i32;
    // sin(140°)≈0.6428 → 658/1024；-cos(140°)≈0.7660 → 784/1024。
    let l10 = (w * 658 + h * 784).max(1);
    let y0 = r.origin.y.0;
    let y1 = y0.saturating_add(r.h.0).min(t_size_h(&rc));
    let mut y = y0;
    while y < y1 {
        let ry = (y - y0) as i32;
        let mut x = r.origin.x.0;
        let x_end = r.origin.x.0.saturating_add(r.w.0);
        while x < x_end {
            let rx = (x - r.origin.x.0) as i32;
            let num = (2 * rx + 1 - w) * 658 + (2 * ry + 1 - h) * 784;
            let tq = (512 + num * 512 / l10).clamp(0, 1024) as u32;
            let col = 0xFF00_0000 | photo_mix_rgb(c1, c2, tq, 10);
            let span = if x + 2 <= x_end { 2 } else { 1 };
            rc.fill_span(y, x, x + span, col);
            x += span;
        }
        y += 1;
    }
}

/// 取裁剪目标可见高度（`PixelTarget::size().1`）。
fn t_size_h<T: PixelTarget>(t: &T) -> u16 {
    (t.size().1).0
}

/// 预览区图片：投影 + `#00000055` 底色 + 圆角 10 裁剪 + 旋转/缩放后逐像素采样底图。
///
/// `cx/cy` 是图片矩形左上角（可为负，屏幕坐标）；`pw/ph` 是缩放后的显示尺寸。
#[allow(clippy::too_many_arguments)]
fn paint_photo_picture<T: PixelTarget>(
    t: &mut T,
    preview: Rect,
    cx: i32,
    cy: i32,
    pw: u16,
    ph: u16,
    index: usize,
    rotation: u16,
) {
    let x0 = cx.max(preview.origin.x.0 as i32).max(0);
    let y0 = cy.max(preview.origin.y.0 as i32).max(0);
    let x1 = (cx + pw as i32).min((preview.origin.x.0 + preview.w.0) as i32);
    let y1 = (cy + ph as i32).min((preview.origin.y.0 + preview.h.0) as i32);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let full = x0 == cx && y0 == cy && x1 == cx + pw as i32 && y1 == cy + ph as i32;
    let (sw, sh) = t.size();
    let mut clip = RectClip::new(t, preview);
    // 投影：drop-shadow blur 28 / offset-y 14 / #00000066（矩形先夹到屏内，避免 u16 溢出）。
    let sx0 = cx.max(0);
    let sy0 = cy.max(0);
    let sx1 = (cx + pw as i32).min(sw.0 as i32);
    let sy1 = (cy + ph as i32).min(sh.0 as i32);
    if sx0 < sx1 && sy0 < sy1 {
        let sr = rect(
            sx0 as u16,
            sy0 as u16,
            (sx1 - sx0) as u16,
            (sy1 - sy0) as u16,
        );
        soft_shadow(&mut clip, sr, 10, 28, 14, 0x66);
    }
    if full {
        blend_round(
            &mut clip,
            rect(cx as u16, cy as u16, pw, ph),
            10,
            0x5500_0000,
        );
    } else {
        blend_rect(
            &mut clip,
            rect(x0 as u16, y0 as u16, (x1 - x0) as u16, (y1 - y0) as u16),
            0x5500_0000,
        );
    }
    let meta = &PHOTOS[index % PHOTO_COUNT];
    let sideways = rotation == 90 || rotation == 270;
    let (rw, rh): (u64, u64) = if sideways { (400, 640) } else { (640, 400) };
    let pic_w = (pw as u64).max(1);
    let pic_h = (ph as u64).max(1);
    let sdf = if full {
        Some(RoundSdf::new(rect(cx as u16, cy as u16, pw, ph), 10))
    } else {
        None
    };
    let mut y = y0;
    while y < y1 {
        let dy = (y - cy) as u64;
        let ty_q10 = ((dy * 2 + 1) * rh * 1024 / (2 * pic_h)) as i32;
        let mut x = x0;
        while x < x1 {
            let dx = (x - cx) as u64;
            let tx_q10 = ((dx * 2 + 1) * rw * 1024 / (2 * pic_w)) as i32;
            // host-ui `rotate()` 的逆映射（源图 640×400 的下标空间）。
            let (ox, oy) = match rotation {
                90 => (ty_q10, 399 * 1024 - tx_q10),
                180 => (639 * 1024 - tx_q10, 399 * 1024 - ty_q10),
                270 => (639 * 1024 - ty_q10, tx_q10),
                _ => (tx_q10, ty_q10),
            };
            let ox = ox.clamp(0, 640 * 1024 - 1) as u32;
            let oy = oy.clamp(0, 400 * 1024 - 1) as u32;
            // x_q16 = ox/10；y_q16 = oy*4/25（640×400 归一化到 0..65536）。
            let xn = (ox / 10).min(65535);
            let yn = (oy * 4 / 25).min(65535);
            let col = 0xFF00_0000 | photo_pixel(index, meta, xn, yn);
            let xu = x as u16;
            let yu = y as u16;
            if let Some(g) = &sdf {
                let cov = g.cov(xu, yu);
                if cov == 255 {
                    clip.fill_span(yu, xu, xu + 1, col);
                } else if cov > 0 {
                    paint_cov_px(&mut clip, xu, yu, cov, col, false);
                }
            } else {
                clip.fill_span(yu, xu, xu + 1, col);
            }
            x += 1;
        }
        y += 1;
    }
}

/// 按词换行绘制（host-ui `wrap: word-wrap`）；返回最后一行顶部的 y。
fn draw_text_wrapped<T: PixelTarget>(
    t: &mut T,
    x: u16,
    mut y: u16,
    max_w: u16,
    s: &str,
    color: u32,
    line_h: u16,
) -> u16 {
    let bytes = s.as_bytes();
    let space_w = text_w(" ", 1);
    let mut line_x = x;
    let mut line_w = 0u32;
    let mut i = 0usize;
    let mut start = 0usize;
    while i <= bytes.len() {
        let at_end = i == bytes.len();
        if at_end || bytes[i] == b' ' {
            if i > start {
                let word = &s[start..i];
                let ww = text_w(word, 1) as u32;
                if line_w > 0 && line_w + space_w as u32 + ww > max_w as u32 {
                    y = y.saturating_add(line_h);
                    line_x = x;
                    line_w = ww;
                } else {
                    if line_w > 0 {
                        line_x = line_x.saturating_add(space_w);
                        line_w += space_w as u32;
                    }
                    line_w += ww;
                }
                draw_text(t, line_x, y, word, color, 1);
                line_x = line_x.saturating_add(ww as u16);
            }
            while i < bytes.len() && bytes[i] == b' ' {
                i += 1;
            }
            start = i;
        }
        i += 1;
    }
    y
}

/// 图片查看器矢量图标：统一 24 网格、2 单位线宽，替代原先大小/字重不一的字体字形。
#[derive(Clone, Copy)]
enum PhotoIcon {
    PanelLeft,
    ChevronLeft,
    ChevronRight,
    Minus,
    Plus,
    Info,
}

fn draw_photo_icon<T: PixelTarget>(t: &mut T, r: Rect, icon: PhotoIcon, color: u32) {
    let p = Pen::new(r, color);
    match icon {
        PhotoIcon::PanelLeft => {
            p.rr(t, 3, 4, 18, 16, 3, true);
            p.ln(t, 9, 4, 9, 20, 2);
        }
        PhotoIcon::ChevronLeft => {
            p.ln(t, 14, 5, 8, 12, 2);
            p.ln(t, 8, 12, 14, 19, 2);
        }
        PhotoIcon::ChevronRight => {
            p.ln(t, 10, 5, 16, 12, 2);
            p.ln(t, 16, 12, 10, 19, 2);
        }
        PhotoIcon::Minus => {
            p.ln(t, 5, 12, 19, 12, 2);
        }
        PhotoIcon::Plus => {
            p.ln(t, 5, 12, 19, 12, 2);
            p.ln(t, 12, 5, 12, 19, 2);
        }
        PhotoIcon::Info => {
            p.ring(t, 12, 12, 8, 2);
            p.dot(t, 12, 8, 2);
            p.ln(t, 12, 12, 12, 17, 2);
        }
    }
}

fn paint_photos<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let c = d.content_rect(App::Photos);
    fill_rect(t, c, C_BG2);

    // ---- 工具栏：34px、bg1、底部 1px 分隔线 ----
    let tb = d.photos_toolbar_rect();
    fill_rect(t, tb, C_BG1);
    fill_rect(
        t,
        rect(tb.origin.x.0, tb.origin.y.0 + tb.h.0.saturating_sub(1), tb.w.0, 1),
        C_LINE,
    );
    let tool_icons = [
        PhotoIcon::PanelLeft,
        PhotoIcon::ChevronLeft,
        PhotoIcon::ChevronRight,
        PhotoIcon::Minus,
        PhotoIcon::Plus,
        PhotoIcon::Info,
    ];
    let mut i = 0usize;
    while i < 8 {
        let r = d.photos_toolbar_btn_rect(i);
        if r.w.0 == 0 || r.h.0 == 0 {
            i += 1;
            continue;
        }
        d.note_window_clickable(App::Photos, r);
        let on = (i == 0 && d.photos.show_strip) || (i == 7 && d.photos.show_info);
        if on {
            blend_round(t, r, 6, accent_soft(d.accent));
        } else if d.hover_is(r) {
            fill_round(t, r, 6, C_BG3);
        }
        let col = if on { accent_rgba(d.accent) } else { C_TX2 };
        if i == 6 {
            // 1:1 与 ↻ 沿用 host-ui 的文字字形（字体回退已选比例体 DejaVuSans）；
            // 其余 6 个按钮统一为 18px 矢量图标，避免小尺寸字形发虚。
            let ty = r.origin.y.0 + r.h.0.saturating_sub(16) / 2;
            draw_text_center(t, r.origin.x.0 + r.w.0 / 2, ty, "1:1", col, 1);
        } else if i == 5 {
            // 旋转按钮在 host-ui 里就是 14px 的 `↻`；矢量小箭头此前糊成一团，
            // 这里直接用真字形，和修复后的比例体回退字形一致。
            let ty = r.origin.y.0 + r.h.0.saturating_sub(16) / 2;
            draw_text_center(t, r.origin.x.0 + r.w.0 / 2, ty, "↻", col, 1);
        } else {
            let icon = if i < 5 { tool_icons[i] } else { tool_icons[5] };
            let ir = rect(r.origin.x.0 + (r.w.0.saturating_sub(18)) / 2, r.origin.y.0 + (r.h.0.saturating_sub(18)) / 2, 18, 18);
            draw_photo_icon(t, ir, icon, col);
        }
        i += 1;
    }
    // 缩放百分比 Label（44px 宽、居中）。
    let zr = d.photos_zoom_label_rect();
    let mut zb = [0u8; 8];
    let zn = d.photos_zoom_bytes(&mut zb);
    let zs = core::str::from_utf8(&zb[..zn]).unwrap_or("");
    let zy = zr.origin.y.0 + zr.h.0.saturating_sub(16) / 2;
    draw_text_center(t, zr.origin.x.0 + zr.w.0 / 2, zy, zs, C_TX2, 1);
    // 张数 Label。
    let ir = d.photos_index_label_rect();
    let mut ib = [0u8; 16];
    let in_ = d.photos_counter_bytes(&mut ib);
    let is = core::str::from_utf8(&ib[..in_]).unwrap_or("");
    let iy = ir.origin.y.0 + ir.h.0.saturating_sub(16) / 2;
    draw_text(t, ir.origin.x.0, iy, is, C_TX3, 1);

    // ---- 主体：bg0 ----
    let body = d.photos_body_rect();
    fill_rect(t, body, C_BG0);

    // ---- 左侧缩略图条：122px、bg1、右侧 1px 分隔线 ----
    if d.photos.show_strip {
        let s = d.photos_strip_rect();
        if s.w.0 > 0 && s.h.0 > 0 {
            fill_rect(t, s, C_BG1);
            fill_rect(
                t,
                rect(s.origin.x.0 + s.w.0.saturating_sub(1), s.origin.y.0, 1, s.h.0),
                C_LINE,
            );
            let view = d.photos_strip_view_rect();
            let mut clip = RectClip::new(t, view);
            let thumb_w = s.w.0.saturating_sub(PHOTOS_STRIP_PAD * 2);
            let thumb_x = s.origin.x.0.saturating_add(PHOTOS_STRIP_PAD);
            let vy0 = view.origin.y.0 as i32;
            let vy1 = vy0 + view.h.0 as i32;
            let mut i = 0usize;
            while i < PHOTO_COUNT {
                let y_signed = d.photos_thumb_top(i);
                let y_bottom = y_signed.saturating_add(PHOTOS_THUMB_H as i32);
                if thumb_w > 0 && y_bottom > vy0 && y_signed < vy1 {
                    let vis_y0 = y_signed.max(vy0).max(0) as u16;
                    let vis_y1 = y_bottom.min(vy1).max(0) as u16;
                    if vis_y1 > vis_y0 {
                        d.note_window_clickable(
                            App::Photos,
                            rect(thumb_x, vis_y0, thumb_w, vis_y1.saturating_sub(vis_y0)),
                        );
                    }
                    // 虚拟坐标系里画 0..w × 0..64，OffsetClip 负责平移到真实位置并裁剪。
                    let mut oc = OffsetClip::new(
                        &mut clip,
                        thumb_x as i32,
                        y_signed,
                        thumb_w,
                        PHOTOS_THUMB_H,
                        view,
                    );
                    let r = rect(0, 0, thumb_w, PHOTOS_THUMB_H);
                    let active = i == d.photos.index as usize;
                    let meta = &PHOTOS[i];
                    let inner = if active {
                        // 外框圆角 8、2px 强调色描边；内层缩进 2px、圆角 6。
                        stroke_round(&mut oc, r, 8, 2, accent_rgba(d.accent), false);
                        rect(
                            2,
                            2,
                            thumb_w.saturating_sub(4),
                            PHOTOS_THUMB_H.saturating_sub(4),
                        )
                    } else {
                        r
                    };
                    if inner.w.0 > 0 && inner.h.0 > 0 {
                        paint_photo_thumb(&mut oc, inner, 6, meta.c1, meta.c2);
                        draw_text(
                            &mut oc,
                            inner.origin.x.0 + 6,
                            inner.origin.y.0 + inner.h.0.saturating_sub(18),
                            meta.name,
                            C_WHITE,
                            1,
                        );
                    }
                }
                i += 1;
            }
        }
    }

    // ---- 预览区：bg0、clip ----
    let p = d.photos_preview_rect();
    if p.w.0 > 0 && p.h.0 > 0 {
        fill_rect(t, p, C_BG0);
        let (pw, ph) = d.photos_pic_size();
        let cx = p.origin.x.0 as i32 + (p.w.0 as i32 - pw as i32) / 2;
        let cy = p.origin.y.0 as i32 + (p.h.0 as i32 - ph as i32) / 2;
        paint_photo_picture(
            t,
            p,
            cx,
            cy,
            pw,
            ph,
            d.photos.index as usize,
            d.photos.rotation,
        );

        let mut pclip = RectClip::new(t, p);
        let arrow_y = p.origin.y.0 + p.h.0.saturating_sub(24) / 2;
        let prev = d.photos_prev_hit_rect();
        d.note_window_clickable(App::Photos, prev);
        let pcol = if d.hover_is(prev) { C_TX } else { C_TX3 };
        draw_photo_icon(
            &mut pclip,
            rect(prev.origin.x.0 + prev.w.0.saturating_sub(24) / 2, arrow_y, 24, 24),
            PhotoIcon::ChevronLeft,
            pcol,
        );
        let next = d.photos_next_hit_rect();
        d.note_window_clickable(App::Photos, next);
        let ncol = if d.hover_is(next) { C_TX } else { C_TX3 };
        draw_photo_icon(
            &mut pclip,
            rect(next.origin.x.0 + next.w.0.saturating_sub(24) / 2, arrow_y, 24, 24),
            PhotoIcon::ChevronRight,
            ncol,
        );

        // 底部名称 · 元信息（x=12、y=height-24、tx2）。
        let meta = &PHOTOS[d.photos.index as usize % PHOTO_COUNT];
        let ly = p.origin.y.0 + p.h.0.saturating_sub(24);
        let mut lx = p.origin.x.0.saturating_add(12);
        draw_text(&mut pclip, lx, ly, meta.name, C_TX2, 1);
        lx = lx.saturating_add(text_w(meta.name, 1));
        draw_text(&mut pclip, lx, ly, " · ", C_TX2, 1);
        lx = lx.saturating_add(text_w(" · ", 1));
        draw_text(&mut pclip, lx, ly, meta.meta, C_TX2, 1);
    }

    // ---- 右侧信息栏：168px、bg1、padding 14、spacing 10 ----
    if d.photos.show_info {
        let inf = d.photos_info_rect();
        if inf.w.0 > 0 && inf.h.0 > 0 {
            fill_rect(t, inf, C_BG1);
            let meta = &PHOTOS[d.photos.index as usize % PHOTO_COUNT];
            let x = inf.origin.x.0.saturating_add(14);
            let mut y = inf.origin.y.0.saturating_add(14);
            draw_text_semi(t, x, y, "信息", C_TX, 1);
            y = y.saturating_add(16 + 10);
            draw_text(t, x, y, meta.name, C_TX, 1);
            y = y.saturating_add(16 + 10);
            y = draw_text_wrapped(
                t,
                x,
                y,
                inf.w.0.saturating_sub(28),
                meta.meta,
                C_TX3,
                16,
            );
            y = y.saturating_add(16 + 10);
            // "旋转 N°"
            let mut rb = [0u8; 24];
            let mut rn = 0usize;
            for &b in "旋转 ".as_bytes() {
                rb[rn] = b;
                rn += 1;
            }
            photos_push_u32(&mut rb, &mut rn, d.photos.rotation as u32);
            rb[rn] = 0xC2;
            rb[rn + 1] = 0xB0; // °
            rn += 2;
            let rs = core::str::from_utf8(&rb[..rn]).unwrap_or("");
            draw_text(t, x, y, rs, C_TX3, 1);
            y = y.saturating_add(16 + 10);
            // "缩放 N%"
            let mut sb = [0u8; 24];
            let mut sn = 0usize;
            for &b in "缩放 ".as_bytes() {
                sb[sn] = b;
                sn += 1;
            }
            photos_push_u32(&mut sb, &mut sn, d.photos.zoom_percent());
            sb[sn] = b'%';
            sn += 1;
            let ss = core::str::from_utf8(&sb[..sn]).unwrap_or("");
            draw_text(t, x, y, ss, C_TX3, 1);
        }
    }
}

// ---------------------------------------------------------------------------
// 任务栏
// ---------------------------------------------------------------------------

fn tray_button<T: PixelTarget>(d: &Desktop, t: &mut T, r: Rect, icon: Icon, active: bool) {
    let hov = d.hover_is(r);
    if hov || active {
        blend_round(
            t,
            r,
            4,
            if active {
                C_FLUENT_HOVER2
            } else {
                C_FLUENT_HOVER
            },
        );
    }
    let col = if active { C_TX } else { C_TX2 };
    draw_icon(
        t,
        rect(r.origin.x.0 + 7, r.origin.y.0 + 7, 18, 18),
        icon,
        col,
        false,
    );
}

fn paint_taskbar<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let (sw, _sh) = d.screen();
    let bar = d.taskbar_rect();
    let bh = bar.h.0;
    // 底图已经模糊过。中性深灰、颗粒、分隔线和前景每次照常绘制。
    blend_rect(t, bar, argb(0xE8, 0x1C_1C_1C));
    acrylic_noise(t, bar, 0);
    fill_rect(t, rect(0, bar.origin.y.0, sw, 1), argb(0x18, 0xFFFFFF));
    let by = bar.origin.y.0;

    // 左侧：显示桌面 + 账户（Win11 去胶囊化，仅头像、姓名与角色）。
    let dr = d.taskbar_desktop_rect();
    tray_button(d, t, dr, Icon::Grid, false);
    let ur = d.taskbar_user_rect();
    if d.hover_is(ur) {
        blend_round(t, ur, 4, C_FLUENT_HOVER);
    }
    let av_cx = ur.origin.x.0 + 9 + 9;
    let av_cy = ur.origin.y.0 + 15;
    draw_avatar(t, av_cx, av_cy, 9, d.accent);
    draw_text_semi(t, ur.origin.x.0 + 34, ur.origin.y.0 + 7, "xiao", C_TX, 1);
    draw_text(t, ur.origin.x.0 + 74, ur.origin.y.0 + 7, "管理员", C_TX3, 1);

    // Windows 单条任务栏：中央 8 个应用按钮（启动台 + 7 个应用，host-ui WinTaskButton）。
    if d.taskbar_style() == 1 {
        let mut i = 0usize;
        while i < WIN_TASK_SLOTS {
            let r = d.win_task_rect(i);
            d.note_clickable(r);
            let hovered = d.hover_is(r);
            let active = if i == 0 { d.launcher_open } else { dock_active(d, i) };
            let focused = i > 0 && dock_focused(d, i);
            if hovered || (active && (i == 0 || focused)) {
                blend_round(t, r, 6, C_FLUENT_HOVER2);
            }
            let sz = 22u16.min(r.w.0.saturating_sub(8));
            let ix = r.origin.x.0 + r.w.0.saturating_sub(sz) / 2;
            let iy = r.origin.y.0 + r.h.0.saturating_sub(sz) / 2;
            draw_icon(
                t,
                rect(ix + 1, iy + 1, sz, sz),
                icon_for_dock(i),
                argb(0x55, 0x000000),
                false,
            );
            draw_icon(
                t,
                rect(ix, iy, sz, sz),
                icon_for_dock(i),
                if i == 0 { C_TX } else { dock_icon_color(i, d) },
                false,
            );
            if i > 0 && dock_active(d, i) {
                let w = if focused { 14 } else { 6 };
                let x = r.origin.x.0 + r.w.0.saturating_sub(w) / 2;
                let y = r.origin.y.0 + r.h.0.saturating_sub(5);
                if focused {
                    fill_round(t, rect(x, y, w, 3), 1, accent_rgb(d.accent));
                } else {
                    blend_round(t, rect(x, y, w, 3), 1, argb(0xCC, accent_rgb(d.accent)));
                }
            }
            i += 1;
        }
    }

    // 右侧：控制中心按钮、铃铛、时间、电量等。
    let cc = d.cc_rect();
    tray_button(d, t, cc, Icon::Sliders, d.control_open);
    let time = d.taskbar_time_rect();
    tray_button(d, t, d.taskbar_bell_rect(), Icon::Bell, false);
    let sep_x = d.taskbar_sep_x();
    let sep_y = by + bh.saturating_sub(18) / 2;
    blend_rect(t, rect(sep_x, sep_y, 1, 18), C_DIVIDER);
    let pct_r = d.taskbar_pct_rect();
    draw_text_center(
        t,
        pct_r.origin.x.0 + 15,
        by + bh.saturating_sub(16) / 2,
        "82%",
        C_TX2,
        1,
    );
    tray_button(
        d,
        t,
        d.taskbar_battery_rect(),
        Icon::Battery,
        d.control_open,
    );
    tray_button(d, t, d.taskbar_volume_rect(), Icon::Volume, d.control_open);
    tray_button(d, t, d.taskbar_wifi_rect(), Icon::Wifi, false);
    let ime = d.taskbar_ime_rect();
    draw_ime_glyph(t, ime, C_TX2);

    // 时间双行：HH:MM + 状态副行。
    let mut cbuf = [0u8; 8];
    let cn = fmt_clock(d.uptime_secs, &mut cbuf);
    let clock_s = core::str::from_utf8(&cbuf[..cn]).unwrap_or("--:--");
    let ty = by + bh.saturating_sub(36) / 2;
    draw_text_right(t, time.origin.x.0 + time.w.0 - 2, ty + 2, clock_s, C_TX, 1);
    draw_text_right(
        t,
        time.origin.x.0 + time.w.0 - 2,
        ty + 18,
        if d.uptime_secs.is_some() {
            "运行中"
        } else {
            "未标定"
        },
        C_TX3,
        1,
    );
}

// ---------------------------------------------------------------------------
// Dock（含悬停预览/气泡）
// ---------------------------------------------------------------------------

fn dock_active(d: &Desktop, slot: usize) -> bool {
    match DOCK_APPS.get(slot).and_then(|o| *o) {
        Some(app) => d.wins[app.index()].open,
        None => false,
    }
}

fn dock_focused(d: &Desktop, slot: usize) -> bool {
    match DOCK_APPS.get(slot).and_then(|o| *o) {
        Some(app) => d.focus == app.index() as i8 && d.wins[app.index()].open,
        None => false,
    }
}

fn dock_preview_rect(d: &Desktop, slot: usize) -> Option<Rect> {
    let btn = d.dock_item_rect(slot);
    if btn.w.0 == 0 {
        return None;
    }
    let (sw, sh) = d.screen();
    let vertical = d.dock_vertical();
    let pos = d.dock_position();
    if dock_active(d, slot) {
        let (w, h) = (200u16, 132u16);
        if vertical {
            let x = if pos == 1 {
                btn.origin.x.0.saturating_add(btn.w.0).saturating_add(10)
            } else {
                btn.origin.x.0.saturating_sub(10 + w)
            }
            .min(sw.saturating_sub(w));
            let max_y = sh.saturating_sub(d.bar_h()).saturating_sub(h);
            let y = (btn.origin.y.0 + btn.h.0 / 2).saturating_sub(h / 2).min(max_y);
            Some(rect(x, y, w, h))
        } else {
            let px = (btn.origin.x.0 as i32 + (btn.w.0 as i32 - w as i32) / 2)
                .clamp(0, sw.saturating_sub(w) as i32) as u16;
            Some(rect(
                px,
                btn.origin.y.0.saturating_sub(10 + h),
                w,
                h,
            ))
        }
    } else {
        let label = dock_label(slot);
        let tw = text_w(label, 1);
        let w = (tw + 20).max(48);
        if vertical {
            let x = if pos == 1 {
                btn.origin.x.0.saturating_add(btn.w.0).saturating_add(8)
            } else {
                btn.origin.x.0.saturating_sub(8 + w)
            }
            .min(sw.saturating_sub(w));
            let max_y = sh.saturating_sub(d.bar_h()).saturating_sub(24);
            let y = (btn.origin.y.0 + btn.h.0 / 2).saturating_sub(12).min(max_y);
            Some(rect(x, y, w, 24))
        } else {
            Some(rect(
                btn.origin.x.0 + btn.w.0 / 2 - w / 2,
                btn.origin.y.0.saturating_sub(8 + 24),
                w,
                24,
            ))
        }
    }
}

fn paint_dock_hover<T: PixelTarget>(d: &Desktop, t: &mut T, slot: usize, btn: Rect) {
    if !d.hover_is(btn) {
        return;
    }
    let label = dock_label(slot);
    if dock_active(d, slot) {
        let pr = dock_preview_rect(d, slot).unwrap_or(btn);
        // Win11 预览卡：中性 Acrylic 卡片、低对比 hairline、8px 圆角。
        soft_shadow(t, pr, 8, 16, 6, 0x66);
        blend_round(t, pr, 8, argb(0xF7, 0x2B_2B2B));
        stroke_round(t, pr, 8, 1, C_FLUENT_STROKE, true);
        draw_icon(
            t,
            rect(pr.origin.x.0 + 10, pr.origin.y.0 + 9, 14, 14),
            icon_for_dock(slot),
            dock_icon_color(slot, d),
            false,
        );
        draw_text_semi(
            t,
            pr.origin.x.0 + 30,
            pr.origin.y.0 + 7,
            label,
            C_GLASS_INK,
            1,
        );
        let pv = rect(
            pr.origin.x.0 + 8,
            pr.origin.y.0 + 30,
            pr.w.0.saturating_sub(16),
            pr.h.0.saturating_sub(38),
        );
        blend_round(t, pv, 4, argb(0x99, 0x18_18_18));
        let big = rect(
            pv.origin.x.0 + pv.w.0 / 2 - 28,
            pv.origin.y.0 + pv.h.0 / 2 - 28,
            56,
            56,
        );
        draw_icon(
            t,
            rect(big.origin.x.0 + 1, big.origin.y.0 + 2, 56, 56),
            icon_for_dock(slot),
            argb(0x55, 0x000000),
            false,
        );
        draw_icon(t, big, icon_for_dock(slot), dock_icon_color(slot, d), true);
    } else {
        let tr = dock_preview_rect(d, slot).unwrap_or(btn);
        soft_shadow(t, tr, 4, 12, 5, 0x66);
        blend_round(t, tr, 4, argb(0xF7, 0x2B_2B2B));
        stroke_round(t, tr, 4, 1, C_FLUENT_STROKE, true);
        draw_text_center(
            t,
            tr.origin.x.0 + tr.w.0 / 2,
            tr.origin.y.0 + 4,
            label,
            C_GLASS_INK,
            1,
        );
    }
}

fn paint_dock<T: PixelTarget>(d: &Desktop, t: &mut T) {
    if !d.dock_enabled() || !d.dock_shown() {
        return;
    }
    let panel = d.dock_rect();
    let vertical = d.dock_vertical();
    let pos = d.dock_position();
    // Win11 任务栏式停靠栏：中性 Acrylic + 8px 圆角。
    glass_panel_ex(
        t,
        panel,
        argb(0xC7, 0x1C1C1C),
        8,
        PANEL_SHADOW_SPREAD,
        PANEL_SHADOW_OFFSET_Y,
        0x66,
    );
    // 2 条分隔线（横排为竖线，竖排为横线）。
    let mut which = 0usize;
    while which < 2 {
        let sr = d.dock_sep_rect(which);
        if vertical {
            let x = sr.origin.x.0;
            let y = sr.origin.y.0 + 3;
            blend_rect(t, rect(x, y, 8, 1), argb(0x18, 0xFFFFFF));
            blend_rect(t, rect(x + 8, y, 14, 1), argb(0x3A, 0xFFFFFF));
            blend_rect(t, rect(x + 22, y, 8, 1), argb(0x18, 0xFFFFFF));
        } else {
            let x = sr.origin.x.0 + 3;
            let y = sr.origin.y.0;
            blend_rect(t, rect(x, y, 1, 8), argb(0x18, 0xFFFFFF));
            blend_rect(t, rect(x, y + 8, 1, 14), argb(0x3A, 0xFFFFFF));
            blend_rect(t, rect(x, y + 22, 1, 8), argb(0x18, 0xFFFFFF));
        }
        which += 1;
    }
    let mut hover_slot: Option<usize> = None;
    let mut hs = 0usize;
    while hs < DOCK_SLOTS {
        if d.hover_is(d.dock_item_rect(hs)) {
            hover_slot = Some(hs);
            break;
        }
        hs += 1;
    }
    let magnify = d.settings_ui.display.dock_magnify;
    let mut slot = 0usize;
    while slot < DOCK_SLOTS {
        let btn = d.dock_item_rect(slot);
        d.note_clickable(btn);
        let inset = if btn.w.0 >= 46 { 3 } else { 1 };
        let tile = rect(
            btn.origin.x.0 + inset,
            btn.origin.y.0 + inset,
            btn.w.0.saturating_sub(inset * 2),
            btn.h.0.saturating_sub(inset * 2),
        );
        let active = dock_active(d, slot);
        let focused = dock_focused(d, slot);
        let hovered = hover_slot == Some(slot);
        if hovered || (active && focused) {
            blend_round(t, tile, 4, C_FLUENT_HOVER2);
        }
        let base_sz = 26u16.min(tile.w.0.saturating_sub(8));
        let mut sz = base_sz;
        if magnify {
            if hovered {
                sz = (base_sz + 10).min(tile.w.0.saturating_sub(2));
            } else if hover_slot
                .map(|h| h.abs_diff(slot) == 1)
                .unwrap_or(false)
            {
                sz = (base_sz + 4).min(tile.w.0.saturating_sub(2));
            }
        }
        let ix = tile.origin.x.0 + tile.w.0.saturating_sub(sz) / 2;
        let iy = tile.origin.y.0 + tile.h.0.saturating_sub(sz) / 2;
        draw_icon(
            t,
            rect(ix + 1, iy + 1, sz, sz),
            icon_for_dock(slot),
            argb(0x55, 0x000000),
            false,
        );
        draw_icon(
            t,
            rect(ix, iy, sz, sz),
            icon_for_dock(slot),
            dock_icon_color(slot, d),
            false,
        );
        if active {
            // Win11 活动指示条：强调色短线；未聚焦为 4px 圆点，聚焦 16px。
            if vertical {
                let h = if focused { 16 } else { 4 };
                let iy = tile.origin.y.0 + tile.h.0.saturating_sub(h) / 2;
                let ix = if pos == 1 {
                    tile.origin.x.0
                } else {
                    tile.origin.x.0 + tile.w.0.saturating_sub(3)
                };
                if focused {
                    fill_round(t, rect(ix, iy, 3, h), 1, accent_rgb(d.accent));
                } else {
                    blend_round(t, rect(ix, iy, 3, h), 1, argb(0xCC, accent_rgb(d.accent)));
                }
            } else {
                let w = if focused { 16 } else { 4 };
                let ix = tile.origin.x.0 + tile.w.0.saturating_sub(w) / 2;
                let iy = tile.origin.y.0 + tile.h.0.saturating_sub(5);
                if focused {
                    fill_round(t, rect(ix, iy, w, 3), 1, accent_rgb(d.accent));
                } else {
                    blend_round(t, rect(ix, iy, w, 3), 1, argb(0xCC, accent_rgb(d.accent)));
                }
            }
        }
        slot += 1;
    }
    // 悬停预览/气泡（在所有 Dock 按钮之后画，盖在上方/内侧）。
    if let Some(s) = hover_slot {
        let hr = d.dock_item_rect(s);
        paint_dock_hover(d, t, s, hr);
    }
}

// ---------------------------------------------------------------------------
// 启动器 / 控制中心 / 右键菜单
// ---------------------------------------------------------------------------

fn paint_launcher_tile<T: PixelTarget>(d: &Desktop, t: &mut T, i: usize) {
    let tile = d.launcher_tile_rect(i);
    let x = tile.origin.x.0;
    let y = tile.origin.y.0;
    let w = tile.w.0;
    let h = tile.h.0;
    if d.hover_is(tile) {
        let bg = rect(x + 4, y + 3, w.saturating_sub(8), h.saturating_sub(6));
        blend_round(t, bg, 4, C_FLUENT_HOVER);
    }
    // 图标首行与文字末行距磁贴上下边各 8px，同排标题下沿保持一致。
    let (icon, icon_top) = icon_for_launcher(i);
    let label = LAUNCHER_APPS[i];
    let label_end = text_ink_bounds(label).map_or(16, |(_, bottom)| bottom + 1);
    let pad = 8;
    let size = 36;
    let ix = x + w.saturating_sub(size) / 2;
    let iy = (y + pad).saturating_sub(icon_top);
    draw_icon(t, rect(ix + 1, iy + 1, size, size), icon, argb(0x55, 0x000000), false);
    draw_icon(t, rect(ix, iy, size, size), icon, launcher_icon_color(i, d), false);
    draw_text_center(t, x + w / 2, y + h.saturating_sub(pad + label_end), label, C_GLASS_INK, 1);
}

fn paint_launcher<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let dy = 1000u16.saturating_sub(d.overlay_progress(d.launcher_anim)) * 8 / 1000;
    let p = d.launcher_panel_rect();
    {
        let mut tt = TranslateTarget::new(t, dy);
        let t = &mut tt;
        // Win11 开始菜单：中性 Acrylic、8px 圆角、搜索框底部强调线。
        glass_panel_ex(
            t,
            p,
            argb(0xDC, 0x1E_1E_1E),
            8,
            PANEL_SHADOW_SPREAD,
            PANEL_SHADOW_OFFSET_Y,
            0x66,
        );
        let sr = d.launcher_search_rect();
        blend_round(t, sr, 4, argb(0x0F, 0xFFFFFF));
        stroke_round(t, sr, 4, 1, C_FLUENT_STROKE, true);
        fill_round(
            t,
            rect(
                sr.origin.x.0 + 8,
                sr.origin.y.0 + sr.h.0.saturating_sub(2),
                sr.w.0.saturating_sub(16),
                2,
            ),
            1,
            accent_rgb(d.accent),
        );
        draw_icon(
            t,
            centered_icon_rect(sr, sr.origin.x.0 + 11, 16, Icon::Search),
            Icon::Search,
            C_TX2,
            false,
        );
        let prompt = "搜索应用、文件和设置…";
        let ty = text_vcenter_y(sr.origin.y.0, sr.h.0, prompt);
        draw_text(t, sr.origin.x.0 + 34, ty, prompt, C_TX2, 1);
        draw_text_semi(
            t,
            p.origin.x.0 + 18,
            p.origin.y.0 + 60,
            "所有应用",
            argb(0xDD, T_GLASS_INK),
            1,
        );
        for i in 0..LAUNCHER_TILES {
            paint_launcher_tile(d, t, i);
        }
        // 底部分隔线 + 账户 + 电源
        let pr = d.launcher_power_rect();
        let sep_y = pr.origin.y.0.saturating_sub(9);
        blend_rect(
            t,
            rect(p.origin.x.0 + 16, sep_y, p.w.0.saturating_sub(32), 1),
            argb(0x22, 0xFFFFFF),
        );
        // 账户
        let av_cx = p.origin.x.0 + 16 + 14;
        let av_cy = pr.origin.y.0 + 16;
        draw_avatar(t, av_cx, av_cy, 14, d.accent);
        draw_text_semi(t, av_cx + 22, av_cy - 8, "xiao", C_GLASS_INK, 1);
        // 电源按钮 32×32：静止透明、悬停白 7%（Win11 方式）。
        let hov = d.hover_is(pr);
        if hov {
            blend_round(t, pr, 4, C_FLUENT_HOVER);
        }
        draw_icon(
            t,
            rect(pr.origin.x.0 + 7, pr.origin.y.0 + 7, 18, 18),
            Icon::Power,
            C_GLASS_INK,
            false,
        );
    }
}

fn paint_control_center<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let dy = 1000u16.saturating_sub(d.overlay_progress(d.control_anim)) * 8 / 1000;
    let p = d.control_panel_rect();
    {
        let mut tt = TranslateTarget::new(t, dy);
        let t = &mut tt;
        // Win11 快捷设置：中性 Acrylic 面板 + 4px 圆角磁贴；开启态为实心强调色 + 近黑文字。
        glass_panel_ex(
            t,
            p,
            argb(0xDC, 0x1E_1E_1E),
            8,
            PANEL_SHADOW_SPREAD,
            PANEL_SHADOW_OFFSET_Y,
            0x66,
        );
        let accent_fill = accent_rgb(d.accent);
        let accent_dark = rgb(ACCENT_DARKS[(d.accent as usize) % 4]);
        let icons = [Icon::Wifi, Icon::Bluetooth, Icon::Airplane, Icon::Moon];
        let names = ["Wi-Fi", "蓝牙", "飞行模式", "勿扰"];
        let details_on = ["Aurora-5G", "已开启", "已开启", "已开启"];
        let details_off = ["已关闭", "已关闭", "关闭", "已关闭"];
        let mut i = 0usize;
        while i < 4 {
            let r = d.control_tile_rect(i);
            let on = d.control_flags[i];
            let hov = d.hover_is(r);
            if on {
                fill_round(t, r, 4, if hov { accent_dark } else { accent_fill });
            } else if hov {
                blend_round(t, r, 4, C_FLUENT_HOVER2);
                stroke_round(t, r, 4, 1, C_FLUENT_STROKE, true);
            } else {
                blend_round(t, r, 4, C_FLUENT_HOVER);
                stroke_round(t, r, 4, 1, C_FLUENT_STROKE, true);
            }
            let fg = if on { on_accent(d.accent) } else { C_GLASS_INK };
            let sub = if on {
                argb(0x99, 0x0A0A0A)
            } else {
                argb(0xC7, T_GLASS_INK)
            };
            draw_icon(
                t,
                rect(r.origin.x.0 + 12, r.origin.y.0 + 13, 18, 18),
                icons[i],
                fg,
                false,
            );
            draw_text(t, r.origin.x.0 + 40, r.origin.y.0 + 9, names[i], fg, 1);
            draw_text(
                t,
                r.origin.x.0 + 40,
                r.origin.y.0 + 29,
                if on { details_on[i] } else { details_off[i] },
                sub,
                1,
            );
            i += 1;
        }
        // 两个滑块：亮度 / 音量
        let mut s = 0usize;
        while s < 2 {
            let sr = d.control_slider_rect(s);
            let y = sr.origin.y.0;
            let icon = if s == 0 { Icon::Sun } else { Icon::Volume };
            draw_icon(
                t,
                rect(sr.origin.x.0.saturating_sub(32), y + 2, 18, 18),
                icon,
                C_GLASS_INK,
                false,
            );
            let pct = if s == 0 { d.brightness } else { d.volume };
            let ty = y + 9;
            blend_round(
                t,
                rect(sr.origin.x.0, ty, sr.w.0, 4),
                2,
                argb(0x38, T_BTN & 0xFFFFFF),
            );
            let fw = ((sr.w.0 as u32 * pct as u32) / 100).max(3) as u16;
            round_rect(t, rect(sr.origin.x.0, ty, fw, 4), 2, accent_fill, false);
            let knob_x = sr.origin.x.0 + ((sr.w.0.saturating_sub(14)) * pct as u16 / 100);
            fill_circle(t, knob_x + 7, y + 11, 7, accent_fill);
            fill_circle(t, knob_x + 7, y + 11, 4, rgb(0xF4_FA_FF));
            s += 1;
        }
        // 电池行
        let br_y = p.origin.y.0 + 12 + 58 + 10 + 58 + 10 + 22 + 10 + 22 + 10;
        draw_icon(
            t,
            rect(p.origin.x.0 + 12, br_y, 18, 18),
            Icon::Battery,
            C_GLASS_INK,
            false,
        );
        draw_text(
            t,
            p.origin.x.0 + 38,
            br_y + 1,
            "已接通电源 · 3 小时充满",
            argb(0xC7, T_GLASS_INK),
            1,
        );
    }
}

fn paint_context_menu<T: PixelTarget>(d: &Desktop, t: &mut T) {
    if crate::is_monitor_ctx_target(d.ctx.target) {
        paint_monitor_context_menu(d, t);
        return;
    }
    let dy = 1000u16.saturating_sub(d.overlay_progress(d.ctx_anim)) * 6 / 1000;
    let r = d.ctx_rect();
    if r.w.0 == 0 {
        return;
    }
    {
        let mut tt = TranslateTarget::new(t, dy);
        let t = &mut tt;
        let is_editor_tab = d.ctx.target == crate::CTX_TARGET_EDITOR_TAB;
        let is_editor_term = d.ctx.target == crate::CTX_TARGET_EDITOR_TERM;
        let is_editor_todo = d.ctx.target == crate::CTX_TARGET_EDITOR_TODO;
        let is_editor_body = d.ctx.target == crate::CTX_TARGET_EDITOR;
        let is_editor = is_editor_body || is_editor_tab || is_editor_term || is_editor_todo;
        let is_term = d.ctx.target == crate::CTX_TARGET_TERMINAL;
        // 其它 Win11 右键 Acrylic 菜单；编辑器菜单走 IntelliJ Light 纯白实底 + hairline。
        glass_panel_ex(
            t,
            r,
            if is_editor {
                edpal(d).popup
            } else {
                argb(0xE8, 0x20_2020)
            },
            8,
            MENU_SHADOW_SPREAD,
            MENU_SHADOW_OFFSET_Y,
            0x66,
        );
        if is_editor {
            stroke_round(t, r, 8, 1, edpal(d).border_strong, false);
        }
        let items = d.ctx_items();
        let is_icon = d.ctx.target == CTX_TARGET_ICON;
        let mut i = 0usize;
        while i < items.len() {
            let ir = d.ctx_item_rect(i);
            let enabled = if is_editor_tab {
                d.editor_tab_ctx_item_enabled(i)
            } else if is_editor_term {
                d.editor_term_ctx_item_enabled(i)
            } else if is_editor_todo {
                d.editor_todo_ctx_item_enabled(i)
            } else if is_editor_body {
                d.editor_ctx_item_enabled(i)
            } else if is_term {
                d.term_ctx_item_enabled(i)
            } else {
                true
            };
            let active_parent = d.ctx.target == CTX_TARGET_DESKTOP
                && d.ctx.sub != 0
                && crate::desktop_sub_parent(i) == Some(d.ctx.sub);
            let hov = enabled && (d.hover_is(ir) || active_parent);
            if hov {
                if is_editor {
                    fill_round(t, ir, 4, edpal(d).menu_hover_bg);
                } else {
                    blend_round(t, ir, 4, C_FLUENT_HOVER);
                }
            }
            let danger = is_icon && i == 3;
            let col = if is_editor {
                if enabled {
                    edpal(d).fg_strong
                } else {
                    edpal(d).fg_subtle
                }
            } else if is_term {
                if enabled {
                    C_GLASS_INK
                } else {
                    argb(0x66, T_GLASS_INK)
                }
            } else if danger {
                C_WARN
            } else {
                C_GLASS_INK
            };
            if is_editor_tab {
                let icon = match i {
                    0 | 2 => Some(Icon::CloseGlyph),
                    6 => Some(Icon::Copy),
                    7 => Some(Icon::Folder),
                    10 => Some(Icon::Pin),
                    _ => None,
                };
                if let Some(icon) = icon {
                    draw_icon(
                        t,
                        rect(ir.origin.x.0 + 12, ir.origin.y.0 + 8, 12, 12),
                        icon,
                        col,
                        false,
                    );
                }
            }
            if is_editor_term {
                // openidea 终端菜单图标列：查找 / 新建标签 / 关闭会话 / 复制 / 向右、向下拆分。
                let icon = match i {
                    0 => Some(Icon::Search),
                    1 => Some(Icon::Plus),
                    2 => Some(Icon::CloseGlyph),
                    3 => Some(Icon::Copy),
                    7 => Some(Icon::SplitRight),
                    8 => Some(Icon::SplitDown),
                    _ => None,
                };
                if let Some(icon) = icon {
                    draw_icon(
                        t,
                        rect(ir.origin.x.0 + 12, ir.origin.y.0 + 8, 12, 12),
                        icon,
                        col,
                        false,
                    );
                }
            }
            if is_editor_todo {
                // TODO 预览菜单图标列：复制 / 跳转到源代码。
                let icon = match i {
                    0 => Some(Icon::Copy),
                    2 => Some(Icon::ChevronRight),
                    _ => None,
                };
                if let Some(icon) = icon {
                    draw_icon(
                        t,
                        rect(ir.origin.x.0 + 12, ir.origin.y.0 + 8, 12, 12),
                        icon,
                        col,
                        false,
                    );
                }
            }
            let text_x = if is_editor_tab || is_editor_term || is_editor_todo {
                ir.origin.x.0 + 34
            } else {
                ir.origin.x.0 + 10
            };
            // 菜单项文字按 16 行字形的真实墨迹范围在整行（含悬停胶囊）内垂直居中，
            // 避免中文墨迹偏上造成「上紧下松」。
            draw_text(
                t,
                text_x,
                text_vcenter_y(ir.origin.y.0, ir.h.0, items[i]),
                items[i],
                col,
                1,
            );
            if is_editor || is_term {
                let sc = if is_editor_tab {
                    crate::ED_TAB_CTX_SHORTCUTS[i]
                } else if is_editor_term {
                    crate::ED_TERM_CTX_SHORTCUTS[i]
                } else if is_editor_todo {
                    crate::ED_TODO_CTX_SHORTCUTS[i]
                } else if is_editor_body {
                    crate::ED_CTX_SHORTCUTS[i]
                } else {
                    crate::TERM_CTX_SHORTCUTS[i]
                };
                if !sc.is_empty() {
                    let sc_col = if is_editor {
                        if enabled { edpal(d).fg_muted } else { edpal(d).fg_subtle }
                    } else if enabled {
                        argb(0x99, T_GLASS_INK)
                    } else {
                        argb(0x55, T_GLASS_INK)
                    };
                    draw_text_right(
                        t,
                        ir.origin.x.0 + ir.w.0.saturating_sub(10),
                        text_vcenter_y(ir.origin.y.0, ir.h.0, sc),
                        sc,
                        sc_col,
                        1,
                    );
                }
            }
            if d.ctx.target == CTX_TARGET_DESKTOP && (i == 0 || i == 1) {
                draw_icon(
                    t,
                    rect(ir.origin.x.0 + ir.w.0 - 18, ir.origin.y.0 + 8, 12, 12),
                    Icon::ChevronRight,
                    C_TX2,
                    false,
                );
            }
            i += 1;
        }
        // 分隔条
        let editor_seps: [u16; 4] = [
            6 + 2 * crate::CTX_ROW_H,
            6 + 5 * crate::CTX_ROW_H + crate::CTX_SEP_H,
            6 + 6 * crate::CTX_ROW_H + 2 * crate::CTX_SEP_H,
            6 + 8 * crate::CTX_ROW_H + 3 * crate::CTX_SEP_H,
        ];
        let term_seps: [u16; 2] = [
            6 + 3 * crate::CTX_ROW_H,
            6 + 4 * crate::CTX_ROW_H + crate::CTX_SEP_H,
        ];
        let seps: &[u16] = if is_editor_tab || is_editor_term || is_editor_todo {
            &[]
        } else if is_editor_body {
            &editor_seps
        } else if is_term {
            &term_seps
        } else if is_icon {
            &[84]
        } else if d.ctx.target >= 0 {
            &[]
        } else if d.ctx.target == CTX_TARGET_DESKTOP {
            &[]
        } else {
            &[56, 121, 186, 251]
        };
        for &sy in seps {
            let y = r.origin.y.0 + sy + 4;
            if is_editor {
                blend_rect(
                    t,
                    rect(r.origin.x.0 + 10, y, r.w.0.saturating_sub(20), 1),
                    argb(0xFF, 0xE4_E7_EC),
                );
            } else {
                blend_rect(
                    t,
                    rect(r.origin.x.0 + 10, y, r.w.0.saturating_sub(20), 1),
                    argb(0x24, 0xFFFFFF),
                );
            }
        }
        if is_editor_tab {
            let mut k = 0usize;
            while k < crate::ED_TAB_CTX_SEPS.len() {
                let sy = 6 + crate::ED_TAB_CTX_SEPS[k] as u16 * crate::CTX_ROW_H
                    + k as u16 * crate::CTX_SEP_H;
                let y = r.origin.y.0 + sy + 4;
                blend_rect(
                    t,
                    rect(r.origin.x.0 + 10, y, r.w.0.saturating_sub(20), 1),
                    argb(0xFF, 0xE4_E7_EC),
                );
                k += 1;
            }
        }
        if is_editor_todo {
            let mut k = 0usize;
            while k < crate::ED_TODO_CTX_SEPS.len() {
                let sy = 6
                    + (crate::ED_TODO_CTX_SEPS[k] as u16 + 1) * crate::CTX_ROW_H
                    + k as u16 * crate::CTX_SEP_H;
                let y = r.origin.y.0 + sy + 4;
                blend_rect(
                    t,
                    rect(r.origin.x.0 + 10, y, r.w.0.saturating_sub(20), 1),
                    argb(0xFF, 0xE4_E7_EC),
                );
                k += 1;
            }
        }
        if is_editor_term {
            // 与标签菜单不同：条目行之后还有分隔条自身高度，公式含 `(s+1)`。
            let mut k = 0usize;
            while k < crate::ED_TERM_CTX_SEPS.len() {
                let sy = 6
                    + (crate::ED_TERM_CTX_SEPS[k] as u16 + 1) * crate::CTX_ROW_H
                    + k as u16 * crate::CTX_SEP_H;
                let y = r.origin.y.0 + sy + 4;
                blend_rect(
                    t,
                    rect(r.origin.x.0 + 10, y, r.w.0.saturating_sub(20), 1),
                    argb(0xFF, 0xE4_E7_EC),
                );
                k += 1;
            }
        }
        if d.ctx.target == CTX_TARGET_DESKTOP {
            // 桌面菜单 3 条分隔：刷新后 / 新建文本文档后 / 终端后。
            let mut k = 0usize;
            while k < crate::DESKTOP_CTX_SEPS.len() {
                let sy = 6
                    + (crate::DESKTOP_CTX_SEPS[k] as u16 + 1) * crate::CTX_ROW_H
                    + k as u16 * crate::CTX_SEP_H;
                let y = r.origin.y.0 + sy + 4;
                blend_rect(
                    t,
                    rect(r.origin.x.0 + 10, y, r.w.0.saturating_sub(20), 1),
                    argb(0x24, 0xFFFFFF),
                );
                k += 1;
            }
        }
        // 桌面右键二级 flyout：查看（图标大小）/ 排序方式（排序键），当前项打勾。
        let sub = d.ctx.sub;
        if d.ctx.target == CTX_TARGET_DESKTOP && sub != 0 {
            let fr = d.ctx_flyout_rect();
            if fr.w.0 != 0 && fr.h.0 != 0 {
                glass_panel_ex(
                    t,
                    fr,
                    argb(0xE8, 0x20_2020),
                    8,
                    MENU_SHADOW_SPREAD,
                    MENU_SHADOW_OFFSET_Y,
                    0x66,
                );
                let labels = crate::desktop_sub_labels(sub);
                let mut j = 0usize;
                while j < labels.len() {
                    let ir = d.ctx_sub_item_rect(j);
                    if d.hover_is(ir) {
                        blend_round(t, ir, 4, C_FLUENT_HOVER);
                    }
                    let checked = match sub {
                        crate::DESK_SUB_VIEW => match j {
                            0..=2 => d.icon_size.index() as usize == j,
                            3 => d.auto_arrange_icons,
                            4 => d.align_icons_to_grid,
                            5 => d.show_desktop_icons,
                            _ => false,
                        },
                        crate::DESK_SUB_SORT => d.sort_key.index() as usize == j,
                        _ => false,
                    };
                    if checked {
                        draw_icon(
                            t,
                            rect(ir.origin.x.0 + 10, ir.origin.y.0 + 8, 12, 12),
                            Icon::Check,
                            accent_rgb(d.accent),
                            false,
                        );
                    }
                    draw_text(
                        t,
                        ir.origin.x.0 + 28,
                        text_vcenter_y(ir.origin.y.0, ir.h.0, labels[j]),
                        labels[j],
                        C_GLASS_INK,
                        1,
                    );
                    j += 1;
                }
                let seps = crate::desktop_sub_seps(sub);
                let mut k = 0usize;
                while k < seps.len() {
                    let sy = 6
                        + (seps[k] as u16 + 1) * crate::CTX_ROW_H
                        + k as u16 * crate::CTX_SEP_H;
                    blend_rect(
                        t,
                        rect(fr.origin.x.0 + 10, fr.origin.y.0 + sy + 4, fr.w.0.saturating_sub(20), 1),
                        argb(0x24, 0xFF_FFFF),
                    );
                    k += 1;
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// ADR-845：任务监视器列表右键菜单（进程含二级 flyout；服务 / 启动 / 连接各一套）
// ---------------------------------------------------------------------------

fn mon_main_label_checked(d: &Desktop, i: usize) -> bool {
    if d.ctx.target != CTX_TARGET_MON_PROC {
        return false;
    }
    let Some(t) = d.monitor.selected_task() else {
        return false;
    };
    match i {
        4 => d.monitor.efficiency_of(&t),
        _ => false,
    }
}

fn mon_sub_checked(d: &Desktop, sub: u8, j: usize) -> bool {
    let Some(t) = d.monitor.selected_task() else {
        return false;
    };
    match sub {
        MON_SUB_PRIO => MON_SUB_PRIO_VALS
            .get(j)
            .map(|&v| d.monitor.prio_of(&t) == Some(v))
            .unwrap_or(false),
        MON_SUB_IO => MON_SUB_IO_VALS
            .get(j)
            .map(|&v| d.monitor.io_prio_of(&t) == Some(v))
            .unwrap_or(false),
        MON_SUB_MEM => MON_SUB_MEM_VALS
            .get(j)
            .map(|&v| d.monitor.mem_prio_of(&t) == Some(v))
            .unwrap_or(false),
        MON_SUB_RULE => match j {
            0 => d.monitor.rule_cpu_of(&t),
            1 => d.monitor.rule_mem_of(&t),
            _ => false,
        },
        MON_SUB_WATCH => {
            let w = d.monitor.watching_of(&t);
            match j {
                0 => !w,
                1 => w,
                _ => false,
            }
        }
        _ => false,
    }
}

fn paint_monitor_context_menu<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let dy = 1000u16.saturating_sub(d.overlay_progress(d.ctx_anim)) * 6 / 1000;
    let target = d.ctx.target;
    let is_proc = target == CTX_TARGET_MON_PROC;
    let r = d.ctx_rect();
    if r.w.0 == 0 {
        return;
    }
    let mut tt = TranslateTarget::new(t, dy);
    let t = &mut tt;
    glass_panel_ex(
        t,
        r,
        argb(0xE8, 0x20_2020),
        8,
        MENU_SHADOW_SPREAD,
        MENU_SHADOW_OFFSET_Y,
        0x66,
    );
    let items = d.ctx_items();
    let sel = d.monitor.selected_task();
    let suspended = sel
        .as_ref()
        .map(|x| d.monitor.suspended_of(x))
        .unwrap_or(false);
    let expand = d.monitor.proc_menu_expand_state();
    let mut lbuf = [0u8; 64];
    let mut i = 0usize;
    while i < items.len() {
        let ir = d.ctx_item_rect(i);
        let enabled = if is_proc {
            match i {
                0 => sel.is_some(),
                8 => expand.is_some(),
                12 => sel.is_some(),
                _ => true,
            }
        } else {
            true
        };
        let active_parent = is_proc
            && d.ctx.sub != 0
            && crate::mon_proc_parent_sub(i) == Some(d.ctx.sub);
        let hov = enabled && (d.hover_is(ir) || active_parent);
        if hov {
            blend_round(t, ir, 4, C_FLUENT_HOVER);
        }
        let col = if enabled {
            C_GLASS_INK
        } else {
            argb(0x66, T_GLASS_INK)
        };
        let mut label = if i < items.len() { items[i] } else { "" };
        if is_proc {
            match i {
                0 => {
                    if !d.monitor.is_live() {
                        let cnt = sel
                            .as_ref()
                            .map(|x| d.monitor.end_group_count(x))
                            .unwrap_or(0);
                        let pre = "结束全部 ".as_bytes();
                        let mut n = pre.len().min(lbuf.len());
                        lbuf[..n].copy_from_slice(&pre[..n]);
                        let mut nb = [0u8; 12];
                        let ps = fmt_u32(cnt as u32, &mut nb);
                        let pb = ps.as_bytes();
                        let take = pb.len().min(lbuf.len() - n);
                        lbuf[n..n + take].copy_from_slice(&pb[..take]);
                        n += take;
                        let tail = " 个进程".as_bytes();
                        let take2 = tail.len().min(lbuf.len() - n);
                        lbuf[n..n + take2].copy_from_slice(&tail[..take2]);
                        n += take2;
                        label = core::str::from_utf8(&lbuf[..n]).unwrap_or("结束进程");
                    } else {
                        label = "结束进程";
                    }
                }
                5 => {
                    label = if suspended { "恢复进程" } else { "暂停进程" };
                }
                8 => {
                    label = match expand {
                        Some(true) => "折叠",
                        _ => "展开",
                    };
                }
                11 => label = "复制“名称”",
                _ => {}
            }
        }
        let checked = mon_main_label_checked(d, i);
        let text_x = if is_proc {
            if checked {
                draw_icon(
                    t,
                    rect(ir.origin.x.0 + 10, ir.origin.y.0 + 8, 12, 12),
                    Icon::Check,
                    accent_rgb(d.accent),
                    false,
                );
            }
            ir.origin.x.0 + 28
        } else {
            ir.origin.x.0 + 10
        };
        draw_text(t, text_x, ir.origin.y.0 + 6, label, col, 1);
        if is_proc {
            if let Some(sub) = crate::mon_proc_parent_sub(i) {
                draw_icon(
                    t,
                    rect(
                        ir.origin.x.0 + ir.w.0.saturating_sub(19),
                        ir.origin.y.0 + 8,
                        12,
                        12,
                    ),
                    Icon::ChevronRight,
                    if enabled { C_TX2 } else { argb(0x55, T_GLASS_INK) },
                    false,
                );
                let _ = sub;
            }
            let sc = MON_PROC_CTX_SHORTCUTS[i];
            if !sc.is_empty() {
                draw_text_right(
                    t,
                    ir.origin.x.0 + ir.w.0.saturating_sub(10),
                    ir.origin.y.0 + 6,
                    sc,
                    if enabled {
                        argb(0x99, T_GLASS_INK)
                    } else {
                        argb(0x55, T_GLASS_INK)
                    },
                    1,
                );
            }
        }
        i += 1;
    }
    // 主菜单分隔条。
    if is_proc {
        let mut k = 0usize;
        while k < MON_PROC_CTX_SEPS.len() {
            let sy = 6
                + (MON_PROC_CTX_SEPS[k] as u16 + 1) * CTX_ROW_H
                + k as u16 * CTX_SEP_H;
            let y = r.origin.y.0 + sy + 4;
            blend_rect(
                t,
                rect(r.origin.x.0 + 10, y, r.w.0.saturating_sub(20), 1),
                argb(0x24, 0xFFFFFF),
            );
            k += 1;
        }
    }
    // 二级 flyout。
    let sub = d.ctx.sub;
    if !is_proc || sub == 0 {
        return;
    }
    let fr = d.mon_ctx_flyout_rect();
    if fr.w.0 == 0 || fr.h.0 == 0 {
        return;
    }
    glass_panel_ex(
        t,
        fr,
        argb(0xE8, 0x20_2020),
        8,
        MENU_SHADOW_SPREAD,
        MENU_SHADOW_OFFSET_Y,
        0x66,
    );
    let labels = crate::mon_sub_labels(sub);
    let mut j = 0usize;
    while j < labels.len() {
        let ir = d.mon_sub_item_rect(j);
        if d.hover_is(ir) {
            blend_round(t, ir, 4, C_FLUENT_HOVER);
        }
        let checked = mon_sub_checked(d, sub, j);
        if checked {
            draw_icon(
                t,
                rect(ir.origin.x.0 + 10, ir.origin.y.0 + 8, 12, 12),
                Icon::Check,
                accent_rgb(d.accent),
                false,
            );
        }
        draw_text(
            t,
            ir.origin.x.0 + 28,
            ir.origin.y.0 + 6,
            labels[j],
            C_GLASS_INK,
            1,
        );
        j += 1;
    }
    let mut k = 0usize;
    let seps = crate::mon_sub_seps(sub);
    while k < seps.len() {
        let sy = 6 + (seps[k] as u16 + 1) * CTX_ROW_H + k as u16 * CTX_SEP_H;
        let y = fr.origin.y.0 + sy + 4;
        blend_rect(
            t,
            rect(fr.origin.x.0 + 10, y, fr.w.0.saturating_sub(20), 1),
            argb(0x24, 0xFFFFFF),
        );
        k += 1;
    }
}

// ---------------------------------------------------------------------------
// 指针
// ---------------------------------------------------------------------------

/// 箭头指针（ADR-832）：按用户给出的 12×19 像素箭头参考图取填充剪影。
/// 热点对齐掩码第 0 列 / 第 0 行（左上角外描边），覆盖 x..x+12、y..y+19；
/// 每格高 4 位是外轮廓覆盖率、低 4 位是白芯覆盖率（0=F0 描边、FF 白芯、00 透明），
/// 保留参考图的阶梯斜边、宽箭头与短粗斜尾。坐标单位与 `cursor_rect` 一致。
const ARROW_MASK: [[u8; 12]; 19] = [
    [0xF0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    [0xF0, 0xF0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    [0xF0, 0xFF, 0xF0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    [0xF0, 0xFF, 0xFF, 0xF0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    [0xF0, 0xFF, 0xFF, 0xFF, 0xF0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    [0xF0, 0xFF, 0xFF, 0xFF, 0xFF, 0xF0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    [0xF0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xF0, 0x00, 0x00, 0x00, 0x00, 0x00],
    [0xF0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xF0, 0x00, 0x00, 0x00, 0x00],
    [0xF0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xF0, 0x00, 0x00, 0x00],
    [0xF0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xF0, 0x00, 0x00],
    [0xF0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xF0, 0x00],
    [0xF0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xF0],
    [0xF0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xF0, 0xF0, 0xF0, 0xF0, 0xF0],
    [0xF0, 0xFF, 0xFF, 0xFF, 0xF0, 0xFF, 0xFF, 0xF0, 0x00, 0x00, 0x00, 0x00],
    [0xF0, 0xFF, 0xFF, 0xF0, 0x00, 0xF0, 0xFF, 0xFF, 0xF0, 0x00, 0x00, 0x00],
    [0xF0, 0xFF, 0xF0, 0x00, 0x00, 0xF0, 0xFF, 0xFF, 0xF0, 0x00, 0x00, 0x00],
    [0xF0, 0xF0, 0x00, 0x00, 0x00, 0x00, 0xF0, 0xFF, 0xFF, 0xF0, 0x00, 0x00],
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xF0, 0xFF, 0xFF, 0xF0, 0x00, 0x00],
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xF0, 0xF0, 0x00, 0x00, 0x00],
];

fn cursor_point_in_poly(pts: &[(i32, i32)], rx: i32, ry: i32) -> bool {
    let mut wn = 0i32;
    let mut i = 0usize;
    while i < pts.len() {
        let (x1, y1) = pts[i];
        let (x2, y2) = pts[(i + 1) % pts.len()];
        let cross = (x2 - x1) * (ry - y1) - (rx - x1) * (y2 - y1);
        if y1 <= ry {
            if y2 > ry && cross > 0 {
                wn += 1;
            }
        } else if y2 <= ry && cross < 0 {
            wn -= 1;
        }
        i += 1;
    }
    wn != 0
}

/// 点到多边形任一边的距离是否小于 1px（16 个定点单位）。用 i64 精确比较
/// 距离平方，无浮点/开方：`dist² = num/len2 < 256`。
fn cursor_near_edge(pts: &[(i32, i32)], rx: i32, ry: i32) -> bool {
    const STROKE2: i64 = 16 * 16;
    let mut i = 0usize;
    while i < pts.len() {
        let (x1, y1) = pts[i];
        let (x2, y2) = pts[(i + 1) % pts.len()];
        let dx = (x2 - x1) as i64;
        let dy = (y2 - y1) as i64;
        let vx = (rx - x1) as i64;
        let vy = (ry - y1) as i64;
        let len2 = dx * dx + dy * dy;
        let dot = vx * dx + vy * dy;
        let t = dot.clamp(0, len2);
        let num = (vx * vx + vy * vy) * len2 - 2 * t * dot + t * t;
        if num < STROKE2 * len2 {
            return true;
        }
        i += 1;
    }
    false
}

fn cursor_poly_inside(pts: &[(i32, i32)], rx: i32, ry: i32) -> u8 {
    if cursor_point_in_poly(pts, rx, ry) {
        return 2;
    }
    if cursor_near_edge(pts, rx, ry) {
        return 1;
    }
    0
}


/// 四向拉伸箭头：以热点为中心，18×8px 的双头水平箭头，旋转/镜像得到
/// 垂直与两条对角线方向（ADR-822）。坐标同为 1/16 像素。
const RESIZE_H_POLY: [(i32, i32); 10] = [
    (-144, 0), (-64, -64), (-64, -16), (64, -16), (64, -64),
    (144, 0), (64, 64), (64, 16), (-64, 16), (-64, 64),
];
const RESIZE_V_POLY: [(i32, i32); 10] = [
    (0, -144), (64, -64), (16, -64), (16, 64), (64, 64),
    (0, 144), (-64, 64), (-16, 64), (-16, -64), (-64, -64),
];
const RESIZE_NWSE_POLY: [(i32, i32); 10] = [
    (-102, -102), (0, -91), (-34, -57), (57, 34), (91, 0),
    (102, 102), (0, 91), (34, 57), (-57, -34), (-91, 0),
];
const RESIZE_NESW_POLY: [(i32, i32); 10] = [
    (102, -102), (0, -91), (34, -57), (-57, 34), (-91, 0),
    (-102, 102), (0, 91), (-34, 57), (57, -34), (91, 0),
];

/// 手形指针（ADR-831：按用户给的标准 Windows 手形参考图逐像素反解 alpha 掩码）。
/// 区域 20×26 像素，热点位于食指指尖白芯顶部：掩码第 0 列对应热点 x-8、
/// 第 0 行对应热点 y-3，覆盖 x-8..x+12、y-3..y+23。每格高 4 位是外轮廓
/// （深色描边+白芯）覆盖率，低 4 位是白芯绝对覆盖率；两者之差就是黑色描边
/// 占比。这样保留参考图的圆指尖、三级指节、圆底手掌与圆钝拇指，且在任何
/// 底色上都能用同一套 alpha 合成，不依赖截图里的蓝色底。
const HAND_MASK: [[u8; 20]; 26] = [
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x60, 0xA0, 0xA0, 0x50, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xB0, 0xBB, 0xAA, 0xA0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xE0, 0xFF, 0xFF, 0xD0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xE0, 0xFF, 0xFF, 0xE0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xE0, 0xFF, 0xFF, 0xF0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xE0, 0xFF, 0xFF, 0xF0, 0xB0, 0x90, 0x50, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xE0, 0xFF, 0xFF, 0xE0, 0xDA, 0xC9, 0xC0, 0x90, 0x90, 0x80, 0x50, 0x00, 0x00, 0x00],
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xE0, 0xFF, 0xFF, 0xE0, 0xFF, 0xFF, 0xE0, 0xFF, 0xDD, 0xE0, 0xA0, 0x80, 0x60, 0x00],
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xE0, 0xFF, 0xFF, 0xE0, 0xFF, 0xFF, 0xE0, 0xFF, 0xFF, 0xE0, 0xFF, 0xDD, 0xB0, 0x00],
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xE0, 0xFF, 0xFF, 0xE0, 0xFF, 0xFF, 0xE0, 0xFF, 0xFF, 0xE0, 0xFF, 0xFF, 0xD0, 0x00],
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xE0, 0xFF, 0xFF, 0xE0, 0xFF, 0xFF, 0xF3, 0xFF, 0xFF, 0xD0, 0xFF, 0xFF, 0xD0, 0x00],
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xF0, 0xFF, 0xFF, 0xEE, 0xFF, 0xFF, 0xEE, 0xFF, 0xFF, 0xFC, 0xFF, 0xFF, 0xD0, 0x00],
    [0x00, 0x60, 0xB0, 0xD0, 0xA0, 0x70, 0xF0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xD0, 0x00],
    [0x00, 0x90, 0xAA, 0xEE, 0xC6, 0xF0, 0xF0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xD0, 0x00],
    [0x00, 0xA0, 0xBB, 0xFF, 0xFF, 0xEC, 0xF2, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xD0, 0x00],
    [0x00, 0x60, 0xC0, 0xDD, 0xFF, 0xFF, 0xEE, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xD0, 0x00],
    [0x00, 0x00, 0x90, 0xC2, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xD0, 0x00],
    [0x00, 0x00, 0x00, 0xA0, 0xC5, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xDD, 0xB0, 0x00],
    [0x00, 0x00, 0x00, 0x00, 0xB0, 0xC9, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xC9, 0x90, 0x00],
    [0x00, 0x00, 0x00, 0x00, 0x50, 0xD0, 0xDD, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x90, 0x00, 0x00],
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x80, 0xB0, 0xEE, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xB8, 0xA0, 0x00, 0x00],
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x90, 0xC0, 0xCC, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xB7, 0xC0, 0x00, 0x00, 0x00],
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x70, 0xC0, 0xA5, 0xBB, 0xCC, 0xCB, 0xB7, 0x90, 0x90, 0x00, 0x00, 0x00, 0x00],
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x80, 0xB0, 0xC0, 0xB0, 0x90, 0x50, 0x00, 0x00, 0x00, 0x00, 0x00],
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
];

fn cursor_shape_inside(shape: crate::CursorShape, rx: i32, ry: i32) -> u8 {
    match shape {
        // 箭头与手形直接走各自的位图掩码路径，不参与 8×8 亚像素采样。
        crate::CursorShape::Arrow | crate::CursorShape::Hand => 0,
        crate::CursorShape::ResizeH => cursor_poly_inside(&RESIZE_H_POLY, rx, ry),
        crate::CursorShape::ResizeV => cursor_poly_inside(&RESIZE_V_POLY, rx, ry),
        crate::CursorShape::ResizeNwse => cursor_poly_inside(&RESIZE_NWSE_POLY, rx, ry),
        crate::CursorShape::ResizeNesw => cursor_poly_inside(&RESIZE_NESW_POLY, rx, ry),
    }
}

fn draw_hand_cursor<T: PixelTarget>(t: &mut T, x: u16, y: u16) {
    let size = t.size();
    let sw = size.0 .0;
    let sh = size.1 .0;
    let mut row = 0usize;
    while row < HAND_MASK.len() {
        let py = y as i32 + row as i32 - 3;
        if py >= 0 && (py as u32) < sh as u32 {
            let mut col = 0usize;
            while col < HAND_MASK[row].len() {
                let px = x as i32 + col as i32 - 8;
                if px >= 0 && (px as u32) < sw as u32 {
                    let v = HAND_MASK[row][col];
                    let outer = (v >> 4) as u32 * 17;
                    if outer > 0 {
                        let white = (v & 0x0F) as u32 * 17;
                        blend_cov(t, px as u16, py as u16, outer as u8, C_BG0);
                        if white > 0 {
                            let wf = ((white * 255 + outer / 2) / outer).min(255) as u8;
                            blend_cov(t, px as u16, py as u16, wf, C_WHITE);
                        }
                    }
                }
                col += 1;
            }
        }
        row += 1;
    }
}

fn draw_arrow_cursor<T: PixelTarget>(t: &mut T, x: u16, y: u16) {
    let size = t.size();
    let sw = size.0 .0;
    let sh = size.1 .0;
    let mut row = 0usize;
    while row < ARROW_MASK.len() {
        let py = y as i32 + row as i32;
        if py >= 0 && (py as u32) < sh as u32 {
            let mut col = 0usize;
            while col < ARROW_MASK[row].len() {
                let px = x as i32 + col as i32;
                if px >= 0 && (px as u32) < sw as u32 {
                    let v = ARROW_MASK[row][col];
                    let outer = (v >> 4) as u32 * 17;
                    if outer > 0 {
                        let white = (v & 0x0F) as u32 * 17;
                        blend_cov(t, px as u16, py as u16, outer as u8, C_BG0);
                        if white > 0 {
                            let wf = ((white * 255 + outer / 2) / outer).min(255) as u8;
                            blend_cov(t, px as u16, py as u16, wf, C_WHITE);
                        }
                    }
                }
                col += 1;
            }
        }
        row += 1;
    }
}

/// 桌面目标混色后背景恒为不透明。独立光标平面要保留轮廓和白芯的合成 alpha。
struct CursorTarget<'a>(&'a mut [u32; 4096]);

impl PixelTarget for CursorTarget<'_> {
    fn size(&self) -> (Px, Px) {
        (Px(64), Px(64))
    }

    fn fill_span(&mut self, y: u16, x0: u16, x1: u16, argb: u32) {
        if let Some((left, right)) = self.writable_span(y, x0, x1) {
            let row = usize::from(y) * 64;
            self.0[row + usize::from(left)..row + usize::from(right)].fill(argb);
        }
    }

    fn blend_span(&mut self, y: u16, x0: u16, x1: u16, argb: u32) {
        let Some((left, right)) = self.writable_span(y, x0, x1) else { return };
        let format = aui_render::PixelFormat::StraightArgb8888;
        let row = usize::from(y) * 64;
        for dst in &mut self.0[row + usize::from(left)..row + usize::from(right)] {
            *dst = if *dst == 0 {
                argb
            } else {
                format.encode(aui_render::blend_over(format.decode(*dst), format.decode(argb)))
            };
        }
    }
}

pub(super) fn render_cursor(shape: CursorKind, pixels: &mut [u32; 4096]) {
    pixels.fill(0);
    draw_cursor_shape(&mut CursorTarget(pixels), 16, 16, shape);
}

fn draw_cursor_shape<T: PixelTarget>(t: &mut T, x: u16, y: u16, shape: crate::CursorShape) {
    if shape == crate::CursorShape::Hand {
        draw_hand_cursor(t, x, y);
        return;
    }
    if shape == crate::CursorShape::Arrow {
        draw_arrow_cursor(t, x, y);
        return;
    }
    let size = t.size();
    let sw = size.0 .0;
    let sh = size.1 .0;
    // 箭头向右下延伸；手形向左伸出拇指、向下延伸 22px，拉伸箭头以热点居中，
    // 统一留出 x-12..x+16、y-12..y+25 的扫描范围（与 Desktop::cursor_rect 同口径）。
    let xmin = x.saturating_sub(12).min(sw);
    let xmax = (x as u32 + 16).min(sw as u32) as u16;
    let ymin = y.saturating_sub(12).min(sh);
    let ymax = (y as u32 + 25).min(sh as u32) as u16;
    let mut py = ymin;
    while py < ymax {
        let mut px = xmin;
        while px < xmax {
            let mut outer_n = 0u32;
            let mut white_n = 0u32;
            let mut sy = 0u32;
            while sy < 8 {
                let ry = (py as i32 - y as i32) * 16 + sy as i32 * 2 + 1;
                let mut sx = 0u32;
                while sx < 8 {
                    let rx = (px as i32 - x as i32) * 16 + sx as i32 * 2 + 1;
                    let cov = cursor_shape_inside(shape, rx, ry);
                    if cov != 0 {
                        outer_n += 1;
                        if cov == 2 {
                            white_n += 1;
                        }
                    }
                    sx += 1;
                }
                sy += 1;
            }
            if outer_n > 0 {
                let cov_outer = ((outer_n * 255 + 32) / 64) as u8;
                blend_cov(t, px, py, cov_outer, C_BG0);
                if white_n > 0 {
                    let cov_white = ((white_n * 255 + outer_n / 2) / outer_n) as u8;
                    blend_cov(t, px, py, cov_white, C_WHITE);
                }
            }
            px += 1;
        }
        py += 1;
    }
}

#[cfg(test)]
fn draw_cursor<T: PixelTarget>(t: &mut T, x: u16, y: u16) {
    draw_cursor_shape(t, x, y, crate::CursorShape::Arrow);
}

#[cfg(test)]
mod tests {
    use super::*;
    use aui_render::MemoryTarget;

    #[test]
    fn ui_font_has_visible_app_titles_in_both_weights() {
        for app in App::ALL {
            let title = app.title();
            for (index, ch) in title.char_indices().filter(|(_, c)| !c.is_whitespace()) {
                for weight in [FontWeight::Regular, FontWeight::SemiBold] {
                    // 直接查表，不允许替代框遮住内置文案缺字。
                    let visible = ui_glyph(ch, weight).is_some_and(|g| {
                        g.advance() > 0
                            && (0..16).any(|y| (0..g.width()).any(|x| g.alpha(y, x) > 0))
                    });
                    assert!(
                        visible,
                        "{app:?} {title:?} byte={index} {ch} U+{:04X} {weight:?}",
                        ch as u32
                    );
                }
            }
        }
    }

    #[test]
    fn ui_font_unknown_boxes_match_editor_offsets_and_hit_testing() {
        let mut desktop = Desktop::new(1280, 800);
        let _ = desktop.open_app(App::Editor);
        let x = desktop.editor_text_x();
        let y = desktop.editor_area_rect().origin.y.0 + ED_PAD_Y;
        for (s, advance) in [("\u{0378}", 8), ("\u{10ffff}", 14)] {
            desktop.editor.load_text(s);
            assert_eq!(ed_visual_w(s), advance);
            assert_eq!(ed_visual_x(s, s.len()), advance);
            assert_eq!(desktop.editor_pos_at(x + advance / 2 - 1, y), Some(0));
            assert_eq!(desktop.editor_pos_at(x + advance / 2, y), Some(s.len()));
            for weight in [FontWeight::Regular, FontWeight::SemiBold] {
                for scale in [1, 2] {
                    let mut pixels = [0; 32 * 32];
                    let mut t = MemoryTarget::new(&mut pixels, 32, 32, 32);
                    draw_text_weight(&mut t, 0, 0, s, C_WHITE, scale, weight);
                    let end = advance * scale;
                    assert_eq!(text_w_weight(s, scale, weight), end);
                    assert!(pixels.iter().any(|&p| p != 0), "{s:?} {weight:?} {scale}x");
                    for row in pixels.chunks_exact(32) {
                        assert!(row[end as usize..].iter().all(|&p| p == 0));
                    }
                }
            }
        }
        assert_eq!(text_ink_bounds(" \t\n\u{3000}"), None);
    }

    #[test]
    fn fill_round_has_analytic_corner_aa_with_hard_negative() {
        let w = 32u16;
        let h = 32u16;
        let r = rect(4, 4, 24, 24);
        let border = rgb(0x48_4848);
        let mut buf = vec![0xFF00_0000u32; w as usize * h as usize];
        {
            let mut mt = MemoryTarget::new(&mut buf, w, h, w as usize);
            fill_round(&mut mt, r, 8, border);
        }
        let at = |x: u16, y: u16| buf[(y * w + x) as usize];
        // 圆角外接矩形角点完全在圆弧外：保持背景色。
        assert_eq!(at(4, 4), 0xFF00_0000);
        assert_eq!(at(16, 16), border);
        // 圆弧边界像素获得 0<cov<255 的解析覆盖率：既不是纯背景也不是纯边框色。
        let mut partial = 0usize;
        let mut y = 4u16;
        while y < 12 {
            let mut x = 4u16;
            while x < 12 {
                let p = at(x, y);
                if p != 0xFF00_0000 && p != border {
                    partial += 1;
                }
                x += 1;
            }
            y += 1;
        }
        assert!(
            partial >= 6,
            "corner arc should have AA blend pixels, got {partial}"
        );
        // 负样本：旧版硬 row_span 填充只有两种颜色（变异证红）。
        let mut hard = vec![0xFF00_0000u32; w as usize * h as usize];
        {
            let mut mt = MemoryTarget::new(&mut hard, w, h, w as usize);
            let mut y = r.origin.y.0;
            while y < r.origin.y.0 + r.h.0 {
                if let Some((a, b)) = row_span(r, 8, y) {
                    mt.fill_span(y, a, b, border);
                }
                y += 1;
            }
        }
        let mut hard_partial = 0usize;
        let mut y = 4u16;
        while y < 12 {
            let mut x = 4u16;
            while x < 12 {
                let p = hard[(y * w + x) as usize];
                if p != 0xFF00_0000 && p != border {
                    hard_partial += 1;
                }
                x += 1;
            }
            y += 1;
        }
        assert_eq!(
            hard_partial, 0,
            "hard corner must have no intermediate pixels"
        );
    }

    #[test]
    fn fill_circle_and_avatar_have_antialiased_edge() {
        let w = 48u16;
        let h = 48u16;
        let bg = 0xFF10_1010u32;
        let accent = accent_rgb(1);
        let mut buf = vec![bg; w as usize * h as usize];
        {
            let mut mt = MemoryTarget::new(&mut buf, w, h, w as usize);
            draw_avatar(&mut mt, 24, 24, 12, 1);
        }
        let at = |x: u16, y: u16| buf[(y * w + x) as usize];
        // 圆心是实心强调色；正右边界像素是半覆盖混合色，不是硬边满色。
        let edge = at(36, 24);
        assert_ne!(edge, bg);
        assert_ne!(edge, accent, "avatar rim should be blended, got {edge:#x}");
        assert_eq!(at(0, 0), bg);
        let mut partial = 0usize;
        let mut x = 0u16;
        while x < w {
            let p = at(x, 24);
            if p != bg && p != accent {
                partial += 1;
            }
            x += 1;
        }
        assert!(
            partial >= 2,
            "circle should have AA edge pixels, got {partial}"
        );
        // 负样本：旧版 fill_span 硬圆在正右边界写满像素。
        let mut hard = vec![bg; w as usize * h as usize];
        {
            let mut mt = MemoryTarget::new(&mut hard, w, h, w as usize);
            let rr = 12i32;
            let mut dy = -rr;
            while dy <= rr {
                let half = isqrt((rr * rr - dy * dy) as u32) as i32;
                let yy = (24i32 + dy) as u16;
                mt.fill_span(yy, (24i32 - half) as u16, (24i32 + half + 1) as u16, accent);
                dy += 1;
            }
        }
        assert_eq!(hard[24 * w as usize + 36], accent);
    }

    #[test]
    fn stroke_round_ring_is_antialiased_and_keeps_interior() {
        let w = 32u16;
        let h = 32u16;
        let bg = 0xFF00_0000u32;
        let ink = rgb(0xFF_FFFF);
        let r = rect(4, 4, 24, 24);
        let mut buf = vec![bg; w as usize * h as usize];
        {
            let mut mt = MemoryTarget::new(&mut buf, w, h, w as usize);
            stroke_round(&mut mt, r, 8, 1, ink, false);
        }
        let at = |x: u16, y: u16| buf[(y * w + x) as usize];
        assert_eq!(at(16, 4), ink);
        assert_eq!(at(16, 16), bg, "ring stroke must not cover interior");
        assert_eq!(at(4, 4), bg);
        let mut partial = 0usize;
        let mut y = 4u16;
        while y < 12 {
            let mut x = 4u16;
            while x < 12 {
                let p = at(x, y);
                if p != bg && p != ink {
                    partial += 1;
                }
                x += 1;
            }
            y += 1;
        }
        assert!(
            partial >= 3,
            "ring corners should have AA pixels, got {partial}"
        );
    }

    #[test]
    fn cursor_hand_and_resize_arrows_keep_expected_directions() {
        use crate::CursorShape::*;
        let inside = |s, rx, ry| cursor_shape_inside(s, rx, ry);

        // 四个方向的双头箭头：两端白芯、垂直方向透明。
        assert_eq!(inside(ResizeH, -120, 0), 2);
        assert_eq!(inside(ResizeH, 120, 0), 2);
        assert_eq!(inside(ResizeH, 0, 80), 0);
        assert_eq!(inside(ResizeV, 0, -120), 2);
        assert_eq!(inside(ResizeV, 0, 120), 2);
        assert_eq!(inside(ResizeV, 80, 0), 0);
        assert_eq!(inside(ResizeNwse, -70, -70), 2);
        assert_eq!(inside(ResizeNwse, 70, 70), 2);
        assert_eq!(inside(ResizeNwse, -70, 70), 0);
        assert_eq!(inside(ResizeNesw, 70, -70), 2);
        assert_eq!(inside(ResizeNesw, -70, 70), 2);
        assert_eq!(inside(ResizeNesw, -70, -70), 0);

        // 实际光栅化：手形包络覆盖热点左侧的拇指和右侧的手掌，不越出 cursor_rect。
        let w = 80u16;
        let h = 80u16;
        let bg = 0xFF20_2020u32;
        let mut buf = vec![bg; w as usize * h as usize];
        {
            let mut mt = MemoryTarget::new(&mut buf, w, h, w as usize);
            draw_cursor_shape(&mut mt, 40, 40, Hand);
        }
        let at = |x: u16, y: u16| buf[(y * w + x) as usize];
        // 标准 Windows 手形（ADR-831）：食指白芯与圆指尖、三级短指错落、1px 指缝、
        // 圆钝拇指与圆底手掌逐一按参考图对账。
        assert_eq!(at(39, 40), C_WHITE, "食指白芯应高出其余手指");
        assert_eq!(at(40, 40), C_WHITE, "热点处应有食指白芯");
        assert_eq!(at(42, 42), bg, "中指上方应留空");
        assert_ne!(at(42, 44), bg, "中指圆指尖应从中指上方 1px 处开始");
        assert_eq!(at(42, 45), C_WHITE, "中指白芯");
        assert_eq!(at(45, 45), C_WHITE, "无名指白芯比中指低一级");
        assert_ne!(at(48, 45), C_WHITE, "小指再低一级，顶部先出现描边");
        assert_eq!(at(48, 46), C_WHITE, "小指白芯");
        assert_ne!(at(41, 45), C_WHITE, "食指/中指指缝应为深色描边");
        assert_ne!(at(44, 45), C_WHITE, "中指/无名指指缝应为深色描边");
        assert_ne!(at(47, 46), C_WHITE, "无名指/小指指缝应为深色描边");
        assert_eq!(at(35, 52), C_WHITE, "拇指白芯应圆润地伸在热点左侧");
        assert_eq!(at(45, 52), C_WHITE, "手掌白芯应覆盖热点右侧");
        assert_ne!(at(35, 53), bg, "拇指下缘应有描边过渡");
        assert_ne!(at(40, 60), bg, "圆底手掌描边应延伸到热点下方");
        assert_ne!(at(43, 61), bg, "手掌底部描边应到 y+21");
        assert_eq!(at(43, 62), bg, "底部描边之外不应溢出");
        assert_eq!(at(26, 50), bg, "cursor_rect 左侧边界之外不应有像素");
    }

    #[test]
    fn cursor_arrow_matches_reference_pixel_grid_and_rejects_block_negative_sample() {
        const EXPECTED: [&str; 19] = [
            "#...........",
            "##..........",
            "#W#.........",
            "#WW#........",
            "#WWW#.......",
            "#WWWW#......",
            "#WWWWW#.....",
            "#WWWWWW#....",
            "#WWWWWWW#...",
            "#WWWWWWWW#..",
            "#WWWWWWWWW#.",
            "#WWWWWWWWWW#",
            "#WWWWWW#####",
            "#WWW#WW#....",
            "#WW#.#WW#...",
            "#W#..#WW#...",
            "##....#WW#..",
            "......#WW#..",
            ".......##...",
        ];
        let w = 40u16;
        let h = 40u16;
        let bg = 0xFF20_2020u32;
        let mut buf = vec![bg; w as usize * h as usize];
        let cx = 8u16;
        let cy = 8u16;
        {
            let mut mt = MemoryTarget::new(&mut buf, w, h, w as usize);
            draw_cursor(&mut mt, cx, cy);
        }
        let at = |x: u16, y: u16| buf[(y * w + x) as usize];
        let mut r = 0usize;
        while r < EXPECTED.len() {
            assert_eq!(EXPECTED[r].len(), 12);
            let mut c = 0usize;
            while c < 12 {
                let p = at(cx + c as u16, cy + r as u16);
                match EXPECTED[r].as_bytes()[c] {
                    b'#' => assert_eq!(p, C_BG0, "描边格 ({c},{r}) 应为深色"),
                    b'W' => assert_eq!(p, C_WHITE, "白芯格 ({c},{r}) 应为纯白"),
                    b'.' => assert_eq!(p, bg, "透明格 ({c},{r}) 应保持背景"),
                    other => panic!("unexpected mask char {other}"),
                }
                c += 1;
            }
            r += 1;
        }
        assert_eq!(at(cx + 12, cy), bg, "掩码右侧不应溢出");
        assert_eq!(at(cx, cy + 19), bg, "掩码底部不应溢出");

        // 负样本：12×19 外接矩形整块填白会在第一行阶梯斜边外立刻偏离参考掩码。
        assert_eq!(at(cx + 2, cy + 1), bg, "阶梯斜边外应留空");
        assert_eq!(at(cx + 3, cy + 1), bg, "阶梯斜边外应留空");
        assert_ne!(at(cx + 2, cy + 1), C_WHITE);
    }

    #[test]
    fn wifi_icon_arc_sectors_are_symmetric_with_aa() {
        let w = 24u16;
        let h = 24u16;
        let bg = 0xFF00_0000u32;
        let ink = rgb(0xFF_FFFF);
        let mut buf = vec![bg; w as usize * h as usize];
        {
            let mut mt = MemoryTarget::new(&mut buf, w, h, w as usize);
            draw_icon(&mut mt, rect(0, 0, 24, 24), Icon::Wifi, ink, false);
        }
        let at = |x: u16, y: u16| buf[(y * w + x) as usize];
        let mut partial = 0usize;
        let mut y = 0u16;
        while y < h {
            let mut x = 0u16;
            while x < w {
                let p = at(x, y);
                assert_eq!(
                    p,
                    at(w - 1 - x, y),
                    "wifi icon should be symmetric at ({x},{y})"
                );
                if p != bg && p != ink {
                    partial += 1;
                }
                x += 1;
            }
            y += 1;
        }
        assert!(
            partial >= 20,
            "analytic wifi arcs should have AA edge pixels, got {partial}"
        );
        // 三段声波之间必须留有空隙（旧两段过粗挤成一块）。
        assert_eq!(at(12, 15), bg, "gap between wifi dot and arcs");
        assert_eq!(at(12, 16), bg, "gap between wifi dot and arcs");
    }

    /// ADR-846：浅色编辑器弱文本与语法色在白 / 活动行 / 浮起底上均 ≥ 4.5:1。
    #[test]
    fn editor_light_tokens_meet_wcag_aa() {
        fn lum(c: u32) -> f64 {
            let r = ((c >> 16) & 0xFF) as f64 / 255.0;
            let g = ((c >> 8) & 0xFF) as f64 / 255.0;
            let b = (c & 0xFF) as f64 / 255.0;
            fn lin(v: f64) -> f64 {
                if v <= 0.03928 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            }
            0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
        }
        fn contrast(a: u32, b: u32) -> f64 {
            let l1 = lum(a);
            let l2 = lum(b);
            let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
            (hi + 0.05) / (lo + 0.05)
        }
        let surfaces = [
            ("ED_ISLAND", ED_ISLAND),
            ("ED_ACTIVE_LINE", ED_ACTIVE_LINE),
            ("ED_ELEV", ED_ELEV),
            ("ED_FRAME", ED_FRAME),
        ];
        let text_tokens = [
            ("ED_FG2", ED_FG2),
            ("ED_FG_MUTED", ED_FG_MUTED),
            ("ED_FG_SUBTLE", ED_FG_SUBTLE),
            ("ED_GUTTER", ED_GUTTER),
        ];
        for (name, fg) in text_tokens {
            for (sname, bg) in surfaces {
                let ratio = contrast(fg, bg);
                assert!(
                    ratio >= 4.5,
                    "{name} on {sname} 仅 {ratio:.2}:1"
                );
            }
        }
        // 强调色文字/图标在编辑器浅色内容面上 ≥ 4.5；工具高亮底 D6E4FF 也需过线。
        for (sname, bg) in [
            ("ED_ISLAND", ED_ISLAND),
            ("ED_ACTIVE_LINE", ED_ACTIVE_LINE),
            ("ED_ELEV", ED_ELEV),
            ("ED_FRAME", ED_FRAME),
            ("ED_TREE_SEL", ED_TREE_SEL),
            ("ED_TOOL_ACTIVE", ED_TOOL_ACTIVE),
        ] {
            let ratio = contrast(ED_ACCENT, bg);
            assert!(ratio >= 4.5, "ED_ACCENT on {sname} 仅 {ratio:.2}:1");
        }
        // 运行播放三角在白底 ≥ 4.5。
        assert!(contrast(ED_RUN_GREEN, ED_ISLAND) >= 4.5);
        // 语法色在白底与活动行底 ≥ 4.5（关键字/字符串/数字原本就过线）。
        use aui_editor::highlight::{
            TOK_ANNOTATION, TOK_COMMENT, TOK_DOC, TOK_STRING, TOK_KEYWORD, TOK_NUMBER,
        };
        for tok in [TOK_COMMENT, TOK_DOC, TOK_ANNOTATION] {
            for (sname, bg) in [("ED_ISLAND", ED_ISLAND), ("ED_ACTIVE_LINE", ED_ACTIVE_LINE), ("ED_ELEV", ED_ELEV)] {
                let ratio = contrast(ed_syn_color(tok, ED_LIGHT), bg);
                assert!(ratio >= 4.5, "语法色 tok={tok} on {sname} 仅 {ratio:.2}:1");
            }
        }
        for tok in [TOK_KEYWORD, TOK_STRING, TOK_NUMBER] {
            let ratio = contrast(ed_syn_color(tok, ED_LIGHT), ED_ISLAND);
            assert!(ratio >= 4.5, "语法色 tok={tok} 仅 {ratio:.2}:1");
        }
        // 语言徽标色（JS / Plain 原值偏低）在白底 ≥ 4.5。
        for lang in [aui_editor::Lang::JavaScript, aui_editor::Lang::Plain] {
            let ratio = contrast(ed_lang_color(lang, false), ED_ISLAND);
            assert!(ratio >= 4.5, "语言徽标 {lang:?} 仅 {ratio:.2}:1");
        }
    }
}
