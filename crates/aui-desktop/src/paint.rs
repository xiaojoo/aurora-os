//! AUI 桌面绘制：Fluent 2 / Windows 11 深色视觉（中性表面 + 轻量 Mica/Acrylic）。
//!
//! 约定：所有 `rgb(token)` 是不透明绘制色（`0xFFRRGGBB`）；需要半透明叠色时用
//! `argb(alpha, token)` 走 [`PixelTarget::blend_span`]。窗口正文通过 [`RoundClip`]
//! 裁到圆角内区，面板/菜单/卡片用扫描线圆角（整数 isqrt，无浮点、无堆分配）。

use aui_core::{PixelTarget, Rect};
use aui_text::{ui_glyph, FontWeight};

use crate::*;

// 与 host-ui theme.slint 同值的 32 位绘制色。
const C_BG0: u32 = rgb(T_BG0);
const C_BG1: u32 = rgb(T_BG1);
const C_BG2: u32 = rgb(T_BG2);
const C_BG3: u32 = rgb(T_BG3);
const C_LINE: u32 = rgb(T_LINE);
const C_LINE_FOCUS: u32 = rgb(T_LINE_FOCUS);
const C_CARD: u32 = rgb(T_CARD);
const C_BTN: u32 = rgb(T_BTN);
const C_BTN_HOVER: u32 = rgb(T_BTN_HOVER);
const C_DIVIDER: u32 = rgb(T_DIVIDER);
const C_TX: u32 = rgb(T_TX);
const C_TX2: u32 = rgb(T_TX2);
const C_TX3: u32 = rgb(T_TX3);
const C_WARN: u32 = rgb(T_WARN);
const C_GLASS_INK: u32 = rgb(T_GLASS_INK);
const C_TERM_BG: u32 = rgb(T_TERM_BG);
const C_TERM_TX: u32 = rgb(0xE6_E6_E6);
const C_TERM_DIM: u32 = rgb(0x9A_9A_9A);
const C_EDITOR_BG: u32 = rgb(T_EDITOR_BG);
const C_EDITOR_TX: u32 = rgb(T_EDITOR_INK);
const C_WHITE: u32 = 0xFFFF_FFFF;
const C_CAPTION_CLOSE: u32 = rgb(0xC4_2B_1C);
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

/// 圆角矩形解析 SDF 参数（坐标为 1/4 像素单位，距离为 1/8 像素单位）。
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
            x0q: 4 * r.origin.x.0 as i32,
            y0q: 4 * r.origin.y.0 as i32,
            x1q: 4 * (r.origin.x.0 as i32 + r.w.0 as i32),
            y1q: 4 * (r.origin.y.0 as i32 + r.h.0 as i32),
            radq: 4 * rad as i32,
        }
    }

    fn cov(&self, x: u16, y: u16) -> u8 {
        let px8 = 8 * x as i32 + 4;
        let py8 = 8 * y as i32 + 4;
        cov8(rrect_sd8(
            px8, py8, self.x0q, self.y0q, self.x1q, self.y1q, self.radq,
        ))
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

fn resolve_glyph(c: char, weight: FontWeight) -> Option<aui_text::GlyphRows> {
    if let Some(g) = ui_glyph(c, weight) {
        return Some(g);
    }
    let alt = glyph_char(c);
    if alt != c {
        return ui_glyph(alt, weight);
    }
    None
}

fn char_advance(c: char, weight: FontWeight) -> u16 {
    resolve_glyph(c, weight)
        .map(|g| g.advance() as u16)
        .unwrap_or_else(|| if c as u32 >= 0x1100 { 14 } else { 8 })
}

fn text_w_weight(s: &str, scale: u16, weight: FontWeight) -> u16 {
    let mut w = 0u32;
    for c in s.chars() {
        w += char_advance(c, weight) as u32 * scale as u32;
    }
    w.min(u16::MAX as u32) as u16
}

fn text_w(s: &str, scale: u16) -> u16 {
    text_w_weight(s, scale, FontWeight::Regular)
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
            let Some(rows) = resolve_glyph(ch, weight) else {
                cx = cx.saturating_add(char_advance(ch, weight) as u32);
                continue;
            };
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
    // ADR-801 后续：scale > 1（时钟/大标题等整数放大文字）改用双线性覆盖率采样，
    // 替换原先的最近邻整块复制，消除放大后字形边缘的阶梯感；scale == 1 路径保持不变、零回归。
    draw_text_scaled_aa(t, cx, y, s, rgb_c, base_a, scale, limit, weight);
}

fn scaled_sample(rows: aui_text::GlyphRows, sy: i32, sx: i32) -> i32 {
    if !(0..16).contains(&sy) || !(0..rows.width() as i32).contains(&sx) {
        return 0;
    }
    rows.alpha(sy as usize, sx as u8) as i32 * 17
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
        let Some(rows) = resolve_glyph(ch, weight) else {
            cx = cx.saturating_add(char_advance(ch, weight) as u32 * scale as u32);
            continue;
        };
        let left = rows.left() as i32;
        let adv = rows.advance() as i32;
        let out_w = adv * scale_i;
        let out_h = 16 * scale_i;
        let mut dy = 0i32;
        while dy < out_h {
            let nm_y = 2 * dy + 1 - scale_i;
            let sy0_raw = nm_y.div_euclid(dn);
            let sy1_raw = sy0_raw + 1;
            let wy = nm_y.rem_euclid(dn);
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
                    let sx0_raw = local_x.div_euclid(dn);
                    let sx1_raw = sx0_raw + 1;
                    let wx = local_x.rem_euclid(dn);
                    let g00 = scaled_sample(rows, sy0_raw, sx0_raw);
                    let g01 = scaled_sample(rows, sy0_raw, sx1_raw);
                    let g10 = scaled_sample(rows, sy1_raw, sx0_raw);
                    let g11 = scaled_sample(rows, sy1_raw, sx1_raw);
                    let top = g00 * (dn - wx) + g01 * wx;
                    let bot = g10 * (dn - wx) + g11 * wx;
                    let sum = top * (dn - wy) + bot * wy;
                    let denom = dn * dn;
                    (sum + denom / 2) / denom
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

fn fmt_i64(mut v: i64, out: &mut [u8; 24]) -> &str {
    let neg = v < 0;
    let mut mag = if neg {
        (-(v as i128)) as u128
    } else {
        v as u128
    };
    let mut i = 24usize;
    loop {
        i -= 1;
        out[i] = b'0' + (mag % 10) as u8;
        mag /= 10;
        if mag == 0 || i == 0 {
            break;
        }
    }
    if neg && i > 0 {
        i -= 1;
        out[i] = b'-';
    }
    v = 0;
    let _ = v;
    core::str::from_utf8(&out[i..]).unwrap_or("")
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
    let work_h = h.saturating_sub(BAR_H);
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
    ChevronRight,
    ChevronDown,
    ChevronUp,
    Save,
    Undo,
    Redo,
    Desktop,
    Usb,
    Network,
    Drive,
    Calculator,
    Dot,
    CloseGlyph,
    MinGlyph,
    MaxGlyph,
    RestoreGlyph,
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
            p.ln(t, 3, 8, 21, 8, 1);
            p.ln(t, 3, 16, 21, 16, 1);
            p.dot(t, 8, 8, 3);
            p.dot(t, 16, 16, 3);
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

fn icon_for_launcher(i: usize) -> Icon {
    match i {
        0 => Icon::Folder,
        1 => Icon::Terminal,
        2 => Icon::Monitor,
        3 => Icon::Gear,
        4 => Icon::Globe,
        5 => Icon::Edit,
        6 => Icon::Image,
        7 => Icon::Calculator,
        8 => Icon::Calendar,
        9 => Icon::Music,
        10 => Icon::Camera,
        11 => Icon::Mail,
        12 => Icon::Map,
        13 => Icon::Store,
        14 => Icon::Shield,
        15 => Icon::Disk,
        16 => Icon::Accessibility,
        _ => Icon::Info,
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
    panels[n] = d.dock_rect();
    n += 1;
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

pub(crate) fn render<T: PixelTarget>(d: &Desktop, target: &mut T, clip: Rect) {
    let screen = rect(0, 0, d.screen().0, d.screen().1);
    let Some(clip) = rect_intersect(clip, screen) else {
        return;
    };
    let clip = rect_intersect(expand_glass_clip(d, clip), screen).unwrap_or(clip);
    let mut t = ClipTarget::new(target, clip);
    paint_wallpaper(d, &mut t);
    paint_watermark(d, &mut t);
    paint_desktop_icons(d, &mut t);
    paint_widgets(d, &mut t);
    paint_windows(d, &mut t);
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
    draw_cursor(&mut t, d.ptr.0, d.ptr.1);
}

// ---------------------------------------------------------------------------
// 桌面图标 / Widgets
// ---------------------------------------------------------------------------

fn paint_desktop_icons<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let mut i = 0usize;
    while i < ICON_COUNT {
        let cell = d.icon_cell_rect(i);
        let hovered = d.hover_is(cell);
        let selected = d.selected_icon == i as i8;
        // Win11 桌面图标：无底块，悬停/选中用 4px 圆角半透明高亮包住图标与文字。
        let box_h = d.icon_size.label_y() + 24;
        let frame = rect(
            cell.origin.x.0 + 3,
            cell.origin.y.0 + 2,
            cell.w.0.saturating_sub(6),
            box_h.saturating_sub(4),
        );
        if selected {
            blend_round(t, frame, 4, argb(0x30, accent_rgb(d.accent)));
            stroke_round(t, frame, 4, 1, argb(0x55, accent_rgb(d.accent)), false);
        } else if hovered {
            blend_round(t, frame, 4, argb(0x18, 0xFFFFFF));
            stroke_round(t, frame, 4, 1, argb(0x20, 0xFFFFFF), false);
        }
        let b = d.icon_box_rect(i);
        let gs = b.w.0.saturating_sub(6);
        let gr = rect(
            cell.origin.x.0 + cell.w.0.saturating_sub(gs) / 2,
            b.origin.y.0 + b.h.0.saturating_sub(gs) / 2,
            gs,
            gs,
        );
        let icol = desktop_icon_color(i, d);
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
            argb(0x66, 0x000000),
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
            argb(0xB8, 0x000000),
            1,
        );
        draw_text(t, lx, ly.saturating_add(1), name, argb(0x66, 0x000000), 1);
        draw_text(t, lx, ly, name, C_WHITE, 1);
        i += 1;
    }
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
    let mut mb = [0u8; 24];
    let mem_s = fmt_mem_gb(d.monitor.mem_used_tenths_gb(), &mut mb);
    widget_value_row(t, x, y, w, "CPU", cpu_s, cpu_pct, accent_rgb(d.accent));
    widget_value_row(t, x, y + 40, w, "内存", mem_s, d.monitor.mem_now(), C_GREEN);
    let mut db = [0u8; 28];
    let disk_s = fmt_disk_gb(d.monitor.disk_used_gb(), d.monitor.disk_total_gb(), &mut db);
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
        App::Terminal => "终端 — aurora@desktop",
        App::Editor => "文本编辑 — 待办.txt",
        _ => app.title(),
    }
}

fn icon_for_app(app: App) -> Icon {
    match app {
        App::Files => Icon::Folder,
        App::Terminal => Icon::Terminal,
        App::Settings => Icon::Gear,
        App::Calculator => Icon::Calculator,
        App::Editor => Icon::Edit,
        App::About => Icon::Info,
        App::Monitor => Icon::Monitor,
        App::Browser => Icon::Globe,
        App::Photos => Icon::Image,
    }
}

/// 采样窗口标题栏位置的壁纸色，用于 Win11 Mica 标题栏（壁纸色低比例混入中性底）。
fn mica_title_color(d: &Desktop, wr: Rect, focused: bool) -> u32 {
    let (sw, sh) = d.screen();
    let sx = wr.origin.x.0 as u32 + wr.w.0 as u32 / 2;
    let sy = wr.origin.y.0 as u32 + 6;
    let wp = d.wallpaper as usize;
    let wp_col = if wp == 0 {
        let rx = (sx * 1280 / sw.max(1) as u32).min(1279) as u16;
        let ry = (sy * 800 / sh.max(1) as u32).min(799) as u16;
        raw_pixel(rx, ry)
    } else {
        let t = (sy * 1000 / sh.max(1) as u32).min(1000) as u16;
        grad_color(wallpaper_stops(wp), t)
    };
    let pct = if focused { 18 } else { 10 };
    rgb(mix(T_BG2, wp_col, pct))
}

/// Windows 11 Mica 标题栏：低对比壁纸染色 + 顶部/底部分隔细线。
fn paint_titlebar_mica<T: PixelTarget>(
    d: &Desktop,
    t: &mut T,
    wr: Rect,
    height: u16,
    focused: bool,
) {
    if wr.w.0 <= 2 || height <= 2 {
        return;
    }
    let strip = rect(
        wr.origin.x.0 + 1,
        wr.origin.y.0 + 1,
        wr.w.0.saturating_sub(2),
        height.saturating_sub(1),
    );
    fill_rect(t, strip, mica_title_color(d, wr, focused));
    blend_rect(
        t,
        rect(strip.origin.x.0, strip.origin.y.0, strip.w.0, 1),
        argb(0x14, 0xFFFFFF),
    );
    blend_rect(
        t,
        rect(
            strip.origin.x.0,
            strip.origin.y.0 + height.saturating_sub(2),
            strip.w.0,
            1,
        ),
        argb(0x10, 0xFFFFFF),
    );
}

fn paint_window_chrome<T: PixelTarget>(t: &mut T, app: App, wr: Rect, focused: bool) {
    if app == App::Files {
        // Files 使用 Win11 资源管理器式 38px 自定义顶部栏（面包屑 + 搜索），标题在 paint_files 内绘制。
        return;
    }
    let fg = if focused { C_TX } else { C_TX2 };
    // Windows 11：左对齐 16×16 应用图标 + 半粗体窗口标题；caption 按钮在右上由后置层绘制。
    let ir = rect(wr.origin.x.0 + 16, wr.origin.y.0 + 8, 16, 16);
    draw_icon(t, ir, icon_for_app(app), fg, false);
    draw_text_semi(
        t,
        wr.origin.x.0 + 40,
        wr.origin.y.0 + 8,
        window_title(app),
        fg,
        1,
    );
}

/// Windows 11 右上 caption 按钮：最小化 / 最大化或还原 / 关闭（46×32，关闭悬停红 #C42B1C）。
fn paint_caption_buttons<T: PixelTarget>(d: &Desktop, t: &mut T, app: App, focused: bool) {
    let maxed = d.wins[app.index()].maximized;
    let mut slot = 0u8;
    while slot < 3 {
        let r = d.caption_btn_rect(app, slot);
        let hover = d.caption_hover(app, slot);
        if hover {
            if slot == 2 {
                blend_rect(t, r, C_CAPTION_CLOSE);
            } else {
                blend_rect(t, r, C_FLUENT_HOVER2);
            }
        }
        let fg = if hover && slot == 2 {
            C_WHITE
        } else if focused {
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
            r.origin.x.0 + r.w.0 / 2 - 8,
            r.origin.y.0 + r.h.0 / 2 - 8,
            16,
            16,
        );
        draw_icon(t, gr, glyph, fg, false);
        slot += 1;
    }
}

fn window_border_color(focused: bool) -> u32 {
    if focused {
        rgb(mix(T_BG2, 0xFFFFFF, 18))
    } else {
        rgb(mix(T_BG2, 0xFFFFFF, 9))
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
    if app != App::Files {
        paint_titlebar_mica(d, &mut wct, wr, WINDOW_TITLEBAR_H, focused);
    }
    paint_window_chrome(&mut wct, app, wr, focused);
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
    }
    // 后置绘制 caption 按钮：对所有应用（含自绘顶部栏的 Files）始终可见且可点击。
    paint_caption_buttons(d, &mut wct, app, focused);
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

fn fmt_mem_gb(v10: u16, out: &mut [u8; 24]) -> &str {
    let mut l = 0usize;
    let mut t = [0u8; 16];
    let s = fmt_tenths(v10, &mut t);
    push_bytes(out, &mut l, s);
    push_bytes(out, &mut l, " / 16 GB");
    buf_as_str(out, l)
}

fn fmt_disk_gb(used: u16, total: u16, out: &mut [u8; 28]) -> &str {
    let mut l = 0usize;
    let mut t = [0u8; 12];
    let s = fmt_u32(used as u32, &mut t);
    push_bytes(out, &mut l, s);
    push_bytes(out, &mut l, " / ");
    let mut t2 = [0u8; 12];
    let s2 = fmt_u32(total as u32, &mut t2);
    push_bytes(out, &mut l, s2);
    push_bytes(out, &mut l, " GB");
    buf_as_str(out, l)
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

fn fmt_rate(v10: u16, out: &mut [u8; 20]) -> &str {
    let mut l = 0usize;
    let mut t = [0u8; 16];
    let s = fmt_tenths(v10, &mut t);
    push_bytes(out, &mut l, s);
    push_bytes(out, &mut l, " MB/s");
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
    paint_titlebar_mica(
        d,
        t,
        wr,
        FILES_TOPBAR_H,
        d.focus == App::Files.index() as i8,
    );

    // 侧栏分组卡片：Win11 分层表面（#262626），8px 圆角。
    let layer = rgb(0x26_26_26);
    let group_cards = [
        (wr.origin.y.0 + 38, 190u16),
        (wr.origin.y.0 + 263, 85u16),
        (wr.origin.y.0 + 383, 50u16),
    ];
    for (cy, ch) in group_cards {
        let cr = rect(wr.origin.x.0 + 12, cy, FILES_SIDEBAR_W - 24, ch);
        fill_round(t, cr, 8, layer);
    }
    draw_text_semi(t, wr.origin.x.0 + 18, wr.origin.y.0 + 236, "设备", C_TX3, 1);
    draw_text_semi(t, wr.origin.x.0 + 18, wr.origin.y.0 + 356, "网络", C_TX3, 1);

    let labels = [
        "桌面",
        "文档",
        "下载",
        "图片",
        "音乐",
        "系统盘",
        "U 盘",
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
        // Win11 导航选中态：中性底 + 左侧 3px 强调竖条（不再整行高亮蓝胶囊）。
        if selected {
            blend_round(t, rr, 4, C_FLUENT_HOVER);
            fill_round(
                t,
                rect(rr.origin.x.0 + 4, rr.origin.y.0 + 8, 3, 18),
                1,
                accent_rgba(d.accent),
            );
        } else if hovered {
            blend_round(t, rr, 4, C_FLUENT_HOVER);
        }
        let fg = C_TX;
        let ic = if selected {
            accent_rgb(d.accent)
        } else {
            C_TX2
        };
        draw_icon(
            t,
            rect(rr.origin.x.0 + 15, rr.origin.y.0 + 8, 18, 18),
            icons[i],
            ic,
            false,
        );
        draw_text(t, rr.origin.x.0 + 43, rr.origin.y.0 + 9, labels[i], fg, 1);
        if i != 4 && i != 7 {
            let line_y = rr.origin.y.0 + rr.h.0;
            fill_rect(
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

    // 底部状态卡片：项目数 + 缩放滑块。
    let sb = rect(
        wr.origin.x.0 + 12,
        wr.origin.y.0 + hh.saturating_sub(62),
        FILES_SIDEBAR_W - 24,
        50,
    );
    fill_round(t, sb, 8, layer);
    let sbx = sb.origin.x.0 + 10;
    let sby = sb.origin.y.0 + 8;
    draw_icon(
        t,
        rect(sbx, sby + 9, 16, 16),
        Icon::Folder,
        accent_rgb(d.accent),
        false,
    );
    let mut nb = [0u8; 32];
    let mut nl = 0usize;
    let mut ntmp = [0u8; 12];
    push_bytes(
        &mut nb,
        &mut nl,
        fmt_u32(d.files.visible_len() as u32, &mut ntmp),
    );
    push_bytes(&mut nb, &mut nl, " 个项目");
    draw_text(t, sbx + 24, sby + 9, buf_as_str(&nb, nl), C_TX2, 1);
    let zr = d.files_zoom_rect();
    let track_x = zr.origin.x.0 + 7;
    let track_y = zr.origin.y.0 + 10;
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
    fill_circle(t, knob_x, track_y + 2, 7, C_WHITE);
    fill_circle(t, knob_x, track_y + 2, 4, accent_rgb(d.accent));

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
    if s_focus {
        fill_round(
            t,
            rect(
                sr.origin.x.0 + 8,
                sr.origin.y.0 + sr.h.0.saturating_sub(2),
                sr.w.0.saturating_sub(16),
                2,
            ),
            1,
            accent_rgba(d.accent),
        );
    }
    draw_icon(
        t,
        rect(sr.origin.x.0 + 10, sr.origin.y.0 + 6, 14, 14),
        Icon::Search,
        if s_focus { accent_rgb(d.accent) } else { C_TX3 },
        false,
    );
    let query = d.files.search_str();
    if query.is_empty() {
        draw_text(
            t,
            sr.origin.x.0 + 32,
            sr.origin.y.0 + 5,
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

    // 内容卡片：Win11 分层中性表面，8px 圆角。
    let card = d.files_card_rect();
    fill_round(t, card, 8, C_CARD);

    if d.files.renaming {
        let rb = d.files_rename_bar_rect();
        fill_round(t, rb, 4, C_BG2);
        stroke_round(t, rb, 4, 1, C_LINE_FOCUS, false);
        draw_text(t, rb.origin.x.0 + 12, rb.origin.y.0 + 9, "重命名", C_TX3, 1);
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
            rect(tr.origin.x.0 + 10, tr.origin.y.0 + 8, 16, 16),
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
    fill_rect(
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
            rect(ar.origin.x.0 + 10, ar.origin.y.0 + 9, 16, 16),
            actions[ai].1,
            accent_rgb(d.accent),
            false,
        );
        draw_text(
            t,
            ar.origin.x.0 + 32,
            ar.origin.y.0 + 9,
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
        rect(pr.origin.x.0 + 14, pr.origin.y.0 + 9, 16, 16),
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
            pr.origin.y.0 + 9,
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
        draw_text(t, hcols[ci].1, hdr.origin.y.0 + 12, hcols[ci].0, C_TX2, 1);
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
    let list_top = hdr.origin.y.0 + hdr.h.0 + 4;
    let list_bottom = d.files_footer_rect().origin.y.0.saturating_sub(2);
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
        let iy = rr.origin.y.0 + row_h.saturating_sub(icon_sz) / 2;
        draw_icon(t, rect(ix, iy, icon_sz, icon_sz), icon, ic_col, false);
        let name_x = ix + icon_sz + 10;
        let name = if d.files.show_extensions {
            e.name()
        } else {
            e.name_without_ext()
        };
        let ty = rr.origin.y.0 + row_h.saturating_sub(16) / 2;
        draw_text_clipped(
            t,
            name_x,
            ty,
            name,
            if cut { C_TX3 } else { C_TX },
            1,
            Some(pc.origin.x.0.saturating_sub(6)),
        );
        let perm = if e.is_dir() { "rwxr-xr-x" } else { "rw-r--r--" };
        draw_text_clipped(
            t,
            pc.origin.x.0,
            ty,
            perm,
            C_TX3,
            1,
            Some(sc.origin.x.0.saturating_sub(4)),
        );
        let mut szb = [0u8; 24];
        let sz_s = if e.is_dir() {
            "—"
        } else {
            fmt_size_kb(e.size_kb(), &mut szb)
        };
        draw_text_clipped(
            t,
            sc.origin.x.0,
            ty,
            sz_s,
            C_TX3,
            1,
            Some(dc.origin.x.0.saturating_sub(4)),
        );
        draw_text_clipped(
            t,
            dc.origin.x.0,
            ty,
            e.date_label(),
            C_TX3,
            1,
            Some(hdr.origin.x.0 + hdr.w.0.saturating_sub(8)),
        );
        if d.files.show_borders && row + 1 < visible {
            fill_rect(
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
    // 竖向滚动条（行数溢出时显示）。
    if visible > max_rows && max_rows > 0 {
        let track_h = list_bottom.saturating_sub(list_top);
        let thumb_h = ((track_h as u32 * max_rows as u32) / visible as u32).max(18) as u16;
        let max_scroll = visible.saturating_sub(max_rows) as u32;
        let thumb_y = list_top
            + (((track_h.saturating_sub(thumb_h)) as u32 * scroll as u32) / max_scroll.max(1))
                as u16;
        fill_round(
            t,
            rect(
                card.origin.x.0 + card.w.0.saturating_sub(7),
                list_top,
                3,
                track_h,
            ),
            2,
            C_BTN,
        );
        fill_round(
            t,
            rect(
                card.origin.x.0 + card.w.0.saturating_sub(7),
                thumb_y,
                3,
                thumb_h,
            ),
            2,
            accent_rgba(d.accent),
        );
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
                accent_rgb(d.accent)
            },
            1,
            Some(text_max),
        );
    } else {
        let mut fb = [0u8; 96];
        let mut fl = 0usize;
        let mut ftmp = [0u8; 12];
        let mut stmp = [0u8; 24];
        if sel_count > 0 {
            push_bytes(&mut fb, &mut fl, "已选择 ");
            push_bytes(&mut fb, &mut fl, fmt_u32(sel_count as u32, &mut ftmp));
            push_bytes(&mut fb, &mut fl, " 项 · ");
            push_bytes(
                &mut fb,
                &mut fl,
                fmt_size_kb(d.files.selected_kb(), &mut stmp),
            );
        } else {
            push_bytes(&mut fb, &mut fl, fmt_u32(visible as u32, &mut ftmp));
            push_bytes(&mut fb, &mut fl, " 个项目 · ");
            push_bytes(
                &mut fb,
                &mut fl,
                fmt_size_kb(d.files.visible_kb(), &mut stmp),
            );
        }
        draw_text_clipped(
            t,
            fr.origin.x.0 + 6,
            fr.origin.y.0 + 3,
            buf_as_str(&fb, fl),
            C_TX3,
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
                r.origin.y.0 + 7,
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
            draw_text(
                t,
                r.origin.x.0 + 12,
                r.origin.y.0 + 7,
                labels.get(i).copied().unwrap_or(""),
                if enabled { C_TX } else { C_TX3 },
                1,
            );
            i += 1;
        }
        // 分组分隔线（与 files_menu_item_rect 的偏移表一致）。
        if trash {
            let r1 = d.files_menu_item_rect(1);
            fill_rect(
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
                    fill_rect(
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

fn paint_terminal<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let c = d.content_rect(App::Terminal);
    fill_rect(t, c, C_TERM_BG);
    let area = d.term_lines_area();
    let vis = d.term_visible();
    let count = d.term.count() as usize;
    let scroll = d.term.scroll as usize;
    let end = count.saturating_sub(scroll);
    let start = end.saturating_sub(vis);
    let mut row = 0usize;
    let mut idx = start;
    while idx < end {
        let line = d.term.line(idx);
        let color = if line.starts_with("aurora>") || line.starts_with("aurora@") {
            accent_rgba(d.accent)
        } else if line.contains("未找到") {
            C_WARN
        } else if line.contains("演示") {
            C_TERM_DIM
        } else {
            C_TERM_TX
        };
        draw_text(
            t,
            area.origin.x.0,
            area.origin.y.0 + row as u16 * 19,
            line,
            color,
            1,
        );
        row += 1;
        idx += 1;
    }
    // 输入行固定在底部（host-ui 的历史 + 底行输入）。
    let iy = area.origin.y.0 + area.h.0.saturating_sub(16);
    let prompt = "aurora@desktop:~$";
    draw_text(t, area.origin.x.0, iy, prompt, accent_rgba(d.accent), 1);
    let px = area.origin.x.0 + text_w(prompt, 1) + 8;
    let input = d.term.input_text();
    draw_text(t, px, iy, input, C_TERM_TX, 1);
    if d.focus == App::Terminal.index() as i8 && d.term.scroll == 0 {
        let cx = px + text_w(input, 1) + 1;
        blend_rect(t, rect(cx, iy, 2, 16), accent_rgba(d.accent));
    }
    let _ = area;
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
            sr.origin.y.0 + (sr.h.0.saturating_sub(16)) / 2,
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

fn paint_settings<T: PixelTarget>(d: &Desktop, t: &mut T) {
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
                    fill_rect(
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
                    fill_rect(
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

    // 存储管理
    let s0 = rect(cx, cy + 50, cw, 46 + 4 * 46 + 8);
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
    let s1 = rect(cx, s0.origin.y.0 + s0.h.0 + 12, cw, 46 + 2 * 46 + 8);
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
    draw_text_center(t, r.origin.x.0 + r.w.0 / 2, r.origin.y.0 + 8, label, accent_rgb(accent), 1);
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
// 计算器
// ---------------------------------------------------------------------------

fn paint_calculator<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let c = d.content_rect(App::Calculator);
    fill_rect(t, c, C_BG2);
    let disp = d.calc_display_rect();
    let mut vb = [0u8; 24];
    let val_s = if d.calc_err {
        "错误"
    } else {
        fmt_i64(d.calc.display(), &mut vb)
    };
    let right = disp.origin.x.0 + disp.w.0 - 2;
    draw_text_right(
        t,
        right,
        disp.origin.y.0 + 60,
        val_s,
        if d.calc_err { C_WARN } else { C_TX },
        2,
    );
    draw_text_right(t, right, disp.origin.y.0 + 22, "", C_TX3, 1);
    let mut i = 0usize;
    while i < 16 {
        let r = d.calc_key_rect(i);
        let label = CALC_KEYS[i];
        let is_op = matches!(i, 3 | 7 | 11 | 15);
        let is_eq = i == 14;
        let is_clear = i == 12;
        let hov = d.hover_is(r);
        let pending = match label {
            "÷" => d.calc.pending_op() == Some(aui_calc::Op::Div),
            "×" => d.calc.pending_op() == Some(aui_calc::Op::Mul),
            "−" => d.calc.pending_op() == Some(aui_calc::Op::Sub),
            "+" => d.calc.pending_op() == Some(aui_calc::Op::Add),
            _ => false,
        };
        let (bg, fg) = if is_eq {
            (
                if hov {
                    rgb(ACCENT_DARKS[d.accent as usize % 4])
                } else {
                    accent_rgba(d.accent)
                },
                on_accent(d.accent),
            )
        } else if is_op {
            if pending {
                (accent_rgba(d.accent), on_accent(d.accent))
            } else {
                // 在 bg2 上先把 soft 混成不透明底，保持按键不透明。
                let base = mix(T_BG2, accent_rgb(d.accent), 16);
                (rgb(base), accent_rgba(d.accent))
            }
        } else if is_clear {
            (if hov { C_BTN_HOVER } else { C_BTN }, C_WARN)
        } else {
            (if hov { C_BG2 } else { C_BG3 }, C_TX)
        };
        fill_round(t, r, 12, bg);
        let scale = 1u16;
        let tw = text_w(label, scale);
        draw_text(
            t,
            r.origin.x.0 + r.w.0.saturating_sub(tw) / 2,
            r.origin.y.0 + r.h.0.saturating_sub(16) / 2,
            label,
            fg,
            scale,
        );
        i += 1;
    }
}

// ---------------------------------------------------------------------------
// 编辑器
// ---------------------------------------------------------------------------

fn paint_editor<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let c = d.content_rect(App::Editor);
    fill_rect(t, c, C_BG1);
    let toolbar = d.editor_toolbar_rect();
    fill_rect(t, toolbar, C_BG1);
    fill_rect(
        t,
        rect(
            toolbar.origin.x.0,
            toolbar.origin.y.0 + toolbar.h.0 - 1,
            toolbar.w.0,
            1,
        ),
        C_LINE,
    );
    let tools = [Icon::Save, Icon::Undo, Icon::Redo, Icon::FileText];
    let mut i = 0usize;
    while i < tools.len() {
        let tr = rect(
            toolbar.origin.x.0 + 8 + i as u16 * 36,
            toolbar.origin.y.0 + 2,
            32,
            32,
        );
        let hov = d.hover_is(tr);
        if hov {
            fill_round(t, tr, 8, C_BG3);
        }
        draw_icon(
            t,
            rect(tr.origin.x.0 + 8, tr.origin.y.0 + 8, 16, 16),
            tools[i],
            if hov { C_TX } else { C_TX2 },
            false,
        );
        i += 1;
    }
    let tabs = d.editor_tabs_rect();
    fill_rect(t, tabs, C_BG1);
    fill_rect(
        t,
        rect(tabs.origin.x.0, tabs.origin.y.0 + tabs.h.0 - 1, tabs.w.0, 1),
        C_LINE,
    );
    let tab = rect(tabs.origin.x.0 + 6, tabs.origin.y.0 + 2, 132, 34);
    fill_round(t, tab, 8, C_BG2);
    draw_text(
        t,
        tab.origin.x.0 + 12,
        tab.origin.y.0 + 9,
        "待办.txt",
        C_TX,
        1,
    );
    if d.editor.dirty {
        fill_circle(
            t,
            tab.origin.x.0 + 100,
            tab.origin.y.0 + 17,
            3,
            accent_rgba(d.accent),
        );
    }
    let area = d.editor_area_rect();
    fill_rect(t, area, C_EDITOR_BG);
    let vis = d.editor_visible();
    let total = d.editor.line_count();
    let start = d.editor.scroll.min(total);
    let mut row = 0u16;
    while row < vis {
        let idx = start + row;
        if idx >= total {
            break;
        }
        let line = d.editor.line(idx);
        let y = area.origin.y.0 + 12 + row * 19;
        draw_text(t, area.origin.x.0 + 18, y, line, C_EDITOR_TX, 1);
        if idx + 1 == total {
            let cx = area.origin.x.0 + 18 + text_w(line, 1) + 1;
            blend_rect(t, rect(cx, y, 2, 16), accent_rgba(d.accent));
        }
        row += 1;
    }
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
    fill_round(t, card, 12, C_CARD);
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
    hist: &[u8; MON_HIST],
    color: u32,
    cores: Option<&[u8; 4]>,
) {
    fill_round(t, r, 10, C_BG2);
    stroke_round(t, r, 10, 1, C_LINE, false);
    let pad = 12u16;
    let x = r.origin.x.0 + pad;
    let right = r.origin.x.0 + r.w.0.saturating_sub(pad);
    let w = r.w.0.saturating_sub(pad * 2);
    draw_text(t, x, r.origin.y.0 + 10, title, C_TX2, 1);
    draw_text_right(t, right, r.origin.y.0 + 8, value, C_TX, 2);
    if let Some(cs) = cores {
        draw_text(t, x, r.origin.y.0 + 44, "4 核", C_TX3, 1);
        let bx = x + 34;
        let bw_total = right.saturating_sub(bx);
        let gap = 6u16;
        let bw = bw_total.saturating_sub(gap * 3) / 4;
        let mut i = 0usize;
        while i < 4 && bw > 0 {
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
    let n = MON_HIST as u16;
    let slot = (area.w.0 / n).max(2);
    let bw = slot.saturating_sub(1).max(2);
    let mut i = 0usize;
    while i < MON_HIST {
        let v = hist[i].min(100) as u32;
        let bh = ((area.h.0.saturating_sub(2) as u32 * v) / 100).max(2) as u16;
        let bx = area.origin.x.0 + i as u16 * slot + 1;
        if bx + bw <= area.origin.x.0 + area.w.0 {
            let by = area.origin.y.0 + area.h.0.saturating_sub(bh);
            let alpha = (0x66 + (i as u32 * 0x6E) / (MON_HIST as u32 - 1)) as u8;
            blend_rect(t, rect(bx, by, bw, bh), argb(alpha, color & 0x00FF_FFFF));
        }
        i += 1;
    }
    // 当前值高亮柱。
    let last = hist[MON_HIST - 1].min(100) as u32;
    let lh = ((area.h.0.saturating_sub(2) as u32 * last) / 100).max(2) as u16;
    let lx = area.origin.x.0 + (MON_HIST as u16 - 1) * slot + 1;
    if lx + bw <= area.origin.x.0 + area.w.0 {
        fill_round(
            t,
            rect(lx, area.origin.y.0 + area.h.0.saturating_sub(lh), bw, lh),
            1,
            color,
        );
    }
}

fn paint_monitor_procs<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let body = d.monitor_body_rect();
    let heads = ["名称", "CPU", "内存", "状态", "PID"];
    let keys = [
        MON_SORT_NAME,
        MON_SORT_CPU,
        MON_SORT_MEM,
        0xFF,
        MON_SORT_PID,
    ];
    let mut h = 0usize;
    while h < 5 {
        let hr = d.monitor_head_rect(h);
        let hx = if h == 0 {
            hr.origin.x.0 + 8
        } else {
            hr.origin.x.0
        };
        let hy = hr.origin.y.0 + 2;
        draw_text(t, hx, hy, heads[h], C_TX3, 1);
        if keys[h] != 0xFF && d.monitor.sort_key == keys[h] {
            let arrow = if d.monitor.sort_asc {
                Icon::ChevronUp
            } else {
                Icon::ChevronDown
            };
            draw_icon(
                t,
                rect(hx + text_w(heads[h], 1) + 4, hy + 4, 10, 10),
                arrow,
                accent_rgb(d.accent),
                false,
            );
        }
        h += 1;
    }
    fill_rect(
        t,
        rect(
            body.origin.x.0 + 12,
            body.origin.y.0 + 32,
            body.w.0.saturating_sub(24),
            1,
        ),
        C_DIVIDER,
    );

    let list = d.monitor_list_rect();
    let max_rows = (list.h.0 / 26) as usize;
    let n = d.monitor.proc_len as usize;
    let scroll = d.monitor.scroll as usize;
    let mut shown = 0usize;
    while shown < max_rows && scroll + shown < n {
        let Some(p) = d.monitor.row_proc(scroll + shown) else {
            break;
        };
        let rr = d.monitor_row_rect(shown);
        let selected = d.monitor.sel_pid != 0 && d.monitor.sel_pid == p.pid;
        let hov = d.hover_is(rr);
        let hl = rect(
            rr.origin.x.0,
            rr.origin.y.0 + 1,
            rr.w.0,
            rr.h.0.saturating_sub(2),
        );
        if selected {
            blend_round(t, hl, 6, accent_soft(d.accent));
        } else if hov {
            fill_round(t, hl, 6, C_BG3);
        }
        let cpu_r = d.monitor_head_rect(1);
        let mem_r = d.monitor_head_rect(2);
        let st_r = d.monitor_head_rect(3);
        let pid_r = d.monitor_head_rect(4);
        let ty = rr.origin.y.0 + 5;
        // 运行状态小圆点。
        let dot = if p.status == PROC_RUNNING {
            C_GREEN
        } else {
            C_TX3
        };
        fill_circle(t, rr.origin.x.0 + 10, rr.origin.y.0 + 13, 3, dot);
        let name_limit = if p.protected {
            cpu_r.origin.x.0.saturating_sub(18)
        } else {
            cpu_r.origin.x.0.saturating_sub(4)
        };
        draw_text_clipped(t, rr.origin.x.0 + 22, ty, p.name, C_TX, 1, Some(name_limit));
        if p.protected {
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
        let mut cb = [0u8; 20];
        let mut cl = 0usize;
        let mut t10 = [0u8; 16];
        let cs = fmt_tenths(p.cpu_x10, &mut t10);
        push_bytes(&mut cb, &mut cl, cs);
        push_bytes(&mut cb, &mut cl, "%");
        draw_text(
            t,
            cpu_r.origin.x.0,
            ty,
            buf_as_str(&cb, cl),
            if p.cpu_pct() >= 50 { C_WARN } else { C_TX2 },
            1,
        );
        let mut mb = [0u8; 20];
        let mut ml = 0usize;
        let mut mt = [0u8; 12];
        push_bytes(&mut mb, &mut ml, fmt_u32(p.mem_mb as u32, &mut mt));
        push_bytes(&mut mb, &mut ml, " MB");
        draw_text(t, mem_r.origin.x.0, ty, buf_as_str(&mb, ml), C_TX2, 1);
        draw_text(
            t,
            st_r.origin.x.0,
            ty,
            p.status_label(),
            if p.status == PROC_RUNNING {
                C_GREEN
            } else {
                C_TX3
            },
            1,
        );
        let mut pb = [0u8; 12];
        draw_text(
            t,
            pid_r.origin.x.0,
            ty,
            fmt_u32(p.pid as u32, &mut pb),
            C_TX3,
            1,
        );
        shown += 1;
    }
    if n == 0 {
        draw_text_center(
            t,
            list.origin.x.0 + list.w.0 / 2,
            list.origin.y.0 + 30,
            "没有可显示的进程",
            C_TX3,
            1,
        );
    }
    if n > max_rows && max_rows > 0 {
        let track_h = list.h.0;
        let thumb_h = ((track_h as u32 * max_rows as u32) / n as u32).max(18) as u16;
        let max_scroll = (n - max_rows).max(1) as u32;
        let thumb_y = list.origin.y.0
            + (((track_h.saturating_sub(thumb_h)) as u32 * scroll as u32) / max_scroll) as u16;
        fill_round(
            t,
            rect(
                list.origin.x.0 + list.w.0.saturating_sub(4),
                list.origin.y.0,
                3,
                track_h,
            ),
            2,
            C_BTN,
        );
        fill_round(
            t,
            rect(
                list.origin.x.0 + list.w.0.saturating_sub(4),
                thumb_y,
                3,
                thumb_h,
            ),
            2,
            accent_rgba(d.accent),
        );
    }

    // 底栏：摘要 / 通知 + 结束按钮。
    let footer_y = body.origin.y.0 + body.h.0.saturating_sub(34);
    fill_rect(
        t,
        rect(
            body.origin.x.0 + 12,
            footer_y.saturating_sub(2),
            body.w.0.saturating_sub(24),
            1,
        ),
        C_DIVIDER,
    );
    let eb = d.monitor_end_btn_rect();
    let sel = d.monitor.selected_proc();
    let enabled = sel.is_some();
    let bh = d.hover_is(eb);
    let btn_bg = if enabled && bh {
        C_RED_LINE
    } else if enabled {
        C_BTN
    } else {
        C_BG3
    };
    fill_round(t, eb, 8, btn_bg);
    if enabled {
        stroke_round(t, eb, 8, 1, C_LINE, false);
    }
    draw_icon(
        t,
        rect(eb.origin.x.0 + 10, eb.origin.y.0 + 6, 12, 12),
        Icon::Power,
        if enabled {
            if bh {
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
        eb.origin.x.0 + 28,
        eb.origin.y.0 + 4,
        "结束进程",
        if enabled { C_TX } else { C_TX3 },
        1,
    );
    let text_x = body.origin.x.0 + 12;
    let text_max = eb.origin.x.0.saturating_sub(10);
    if d.monitor.notice_len > 0 {
        let notice = d.monitor.notice_str();
        let warn = notice.contains("不能") || notice.contains("请先");
        draw_text_clipped(
            t,
            text_x,
            footer_y + 5,
            notice,
            if warn { C_WARN } else { C_GREEN },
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
            fmt_u32(d.monitor.proc_count() as u32, &mut t1),
        );
        push_bytes(&mut sb, &mut sl, " 个进程 · 运行 ");
        push_bytes(
            &mut sb,
            &mut sl,
            fmt_u32(d.monitor.running_count() as u32, &mut t1),
        );
        push_bytes(&mut sb, &mut sl, " · 内存 ");
        push_bytes(
            &mut sb,
            &mut sl,
            fmt_u32(d.monitor.total_mem_mb() as u32, &mut t1),
        );
        push_bytes(&mut sb, &mut sl, " MB");
        draw_text_clipped(
            t,
            text_x,
            footer_y + 5,
            buf_as_str(&sb, sl),
            C_TX3,
            1,
            Some(text_max),
        );
    }
}

fn paint_monitor_perf<T: PixelTarget>(d: &Desktop, t: &mut T) {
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
        &m.cpu_hist,
        accent_rgba(d.accent),
        Some(&m.cores),
    );

    let mut b1 = [0u8; 24];
    let mem_s = fmt_mem_gb(m.mem_used_tenths_gb(), &mut b1);
    paint_perf_card(t, c1, "内存", mem_s, "", &m.mem_hist, C_GREEN, None);

    let mut b2 = [0u8; 16];
    let disk_s = fmt_u8_pct(m.disk_used_pct(), &mut b2);
    let mut sub2 = [0u8; 40];
    let mut s2l = 0usize;
    let mut dt = [0u8; 28];
    push_bytes(&mut sub2, &mut s2l, "已用 ");
    push_bytes(
        &mut sub2,
        &mut s2l,
        fmt_disk_gb(m.disk_used_gb(), m.disk_total_gb(), &mut dt),
    );
    paint_perf_card(
        t,
        c2,
        "磁盘",
        disk_s,
        buf_as_str(&sub2, s2l),
        &m.disk_hist,
        C_WARN,
        None,
    );

    let mut b3 = [0u8; 20];
    let net_s = fmt_rate(m.net_tenths_mbps(), &mut b3);
    let mut sub3 = [0u8; 32];
    let mut s3l = 0usize;
    let mut nt = [0u8; 20];
    push_bytes(&mut sub3, &mut s3l, "↑ ");
    push_bytes(
        &mut sub3,
        &mut s3l,
        fmt_rate(m.net_up_tenths_mbps(), &mut nt),
    );
    paint_perf_card(
        t,
        c3,
        "网络",
        net_s,
        buf_as_str(&sub3, s3l),
        &m.net_hist,
        rgb(0x60_A5_FA),
        None,
    );
}

fn paint_monitor<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let c = d.content_rect(App::Monitor);
    fill_rect(t, c, C_BG2);
    let tabs = d.monitor_tabs_rect();
    segmented(t, tabs, &["进程", "性能"], d.monitor.tab as usize, d.accent);
    // 顶部摘要（与 host-ui monitor-app 顶部状态行呼应）。
    let mut hb = [0u8; 96];
    let mut hl = 0usize;
    let mut b0 = [0u8; 16];
    let mut b1 = [0u8; 16];
    let mut b2 = [0u8; 16];
    let mut b3 = [0u8; 20];
    push_bytes(&mut hb, &mut hl, "CPU ");
    push_bytes(&mut hb, &mut hl, fmt_u8_pct(d.monitor.cpu_now(), &mut b0));
    push_bytes(&mut hb, &mut hl, " · 内存 ");
    push_bytes(&mut hb, &mut hl, fmt_u8_pct(d.monitor.mem_now(), &mut b1));
    push_bytes(&mut hb, &mut hl, " · 磁盘 ");
    push_bytes(&mut hb, &mut hl, fmt_u8_pct(d.monitor.disk_now(), &mut b2));
    push_bytes(&mut hb, &mut hl, " · 网络 ");
    push_bytes(
        &mut hb,
        &mut hl,
        fmt_rate(d.monitor.net_tenths_mbps(), &mut b3),
    );
    draw_text_right(
        t,
        c.origin.x.0 + c.w.0.saturating_sub(14),
        tabs.origin.y.0 + 6,
        buf_as_str(&hb, hl),
        C_TX3,
        1,
    );

    let body = d.monitor_body_rect();
    fill_round(t, body, 12, C_CARD);
    if d.monitor.tab == 0 {
        paint_monitor_procs(d, t);
    } else {
        paint_monitor_perf(d, t);
    }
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
    draw_text_center(t, cx, c.origin.y.0 + 84, "Aurora", accent_rgba(d.accent), 2);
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
        ("终端", "打开 auish 终端", Icon::Terminal),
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

fn paint_photos<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let c = d.content_rect(App::Photos);
    fill_rect(t, c, C_BG2);
    let pad = 16u16;
    draw_text(t, c.origin.x.0 + pad, c.origin.y.0 + pad, "图片", C_TX, 1);
    draw_text(
        t,
        c.origin.x.0 + pad + 48,
        c.origin.y.0 + pad,
        "6 张照片 · 演示素材",
        C_TX3,
        1,
    );
    let mut i = 0usize;
    while i < 6 {
        let r = d.photos_tile_rect(i);
        let sel = d.photo_sel == i as u8;
        let hov = d.hover_is(r);
        paint_wallpaper_rect(t, r, i, 10);
        if sel {
            stroke_round(t, r, 10, 2, accent_rgba(d.accent), false);
        } else if hov {
            stroke_round(t, r, 10, 1, argb(0x55, 0xFFFFFF), true);
        }
        // 底部名称条。
        blend_rect(
            t,
            rect(
                r.origin.x.0 + 1,
                r.origin.y.0 + r.h.0 - 24,
                r.w.0.saturating_sub(2),
                23,
            ),
            argb(0x99, 0x000000),
        );
        draw_text(
            t,
            r.origin.x.0 + 10,
            r.origin.y.0 + r.h.0 - 21,
            WALLPAPER_NAMES[i],
            C_WHITE,
            1,
        );
        i += 1;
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
    // Win11 任务栏 Acrylic：先模糊壁纸，再盖中性深灰 + 细微颗粒与顶部分隔线。
    blur_backdrop(t, bar, 0);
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

    // 右侧：控制中心按钮、铃铛、时间、电量等。
    let cc = d.cc_rect();
    tray_button(d, t, cc, Icon::Sliders, d.control_open);
    let time = d.taskbar_time_rect();
    tray_button(d, t, d.taskbar_bell_rect(), Icon::Bell, false);
    let sep_x = d.taskbar_sep_x();
    fill_rect(t, rect(sep_x, by + 9, 1, 18), C_DIVIDER);
    let pct_r = d.taskbar_pct_rect();
    draw_text_center(t, pct_r.origin.x.0 + 15, by + 10, "82%", C_TX2, 1);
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
    draw_text_right(t, time.origin.x.0 + time.w.0 - 2, by + 2, clock_s, C_TX, 1);
    draw_text_right(
        t,
        time.origin.x.0 + time.w.0 - 2,
        by + 18,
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
    if dock_active(d, slot) {
        let px = (btn.origin.x.0 as i32 + (btn.w.0 as i32 - 200) / 2).max(0) as u16;
        Some(rect(px, btn.origin.y.0.saturating_sub(10 + 132), 200, 132))
    } else {
        let label = dock_label(slot);
        let tw = text_w(label, 1);
        let w = (tw + 20).max(48);
        Some(rect(
            btn.origin.x.0 + btn.w.0 / 2 - w / 2,
            btn.origin.y.0.saturating_sub(8 + 24),
            w,
            24,
        ))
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
    let panel = d.dock_rect();
    // Win11 任务栏式停靠栏：中性 Acrylic + 8px 圆角。
    glass_panel_ex(
        t,
        panel,
        argb(0xC7, 0x1C_1C_1C),
        8,
        PANEL_SHADOW_SPREAD,
        PANEL_SHADOW_OFFSET_Y,
        0x66,
    );
    // 2 条竖分隔线。
    let mut which = 0usize;
    while which < 2 {
        let x = d.dock_sep_x(which) + 3;
        let y = panel.origin.y.0 + 20;
        blend_rect(t, rect(x, y, 1, 8), argb(0x18, 0xFFFFFF));
        blend_rect(t, rect(x, y + 8, 1, 14), argb(0x3A, 0xFFFFFF));
        blend_rect(t, rect(x, y + 22, 1, 8), argb(0x18, 0xFFFFFF));
        which += 1;
    }
    let mut slot = 0usize;
    while slot < DOCK_SLOTS {
        let btn = d.dock_item_rect(slot);
        let tile = rect(btn.origin.x.0 + 3, btn.origin.y.0 + 3, 46, 46);
        let active = dock_active(d, slot);
        let focused = dock_focused(d, slot);
        let hovered = d.hover_is(btn);
        if hovered || (active && focused) {
            blend_round(t, tile, 4, C_FLUENT_HOVER2);
        }
        draw_icon(
            t,
            rect(tile.origin.x.0 + 11, tile.origin.y.0 + 10, 26, 26),
            icon_for_dock(slot),
            argb(0x55, 0x000000),
            false,
        );
        draw_icon(
            t,
            rect(tile.origin.x.0 + 10, tile.origin.y.0 + 9, 26, 26),
            icon_for_dock(slot),
            dock_icon_color(slot, d),
            false,
        );
        if active {
            // Win11 活动指示条：强调色短横线；未聚焦为 4px 圆点，聚焦 16px。
            let w = if focused { 16 } else { 4 };
            let ix = tile.origin.x.0 + (46 - w) / 2;
            let iy = tile.origin.y.0 + 46 - 5;
            if focused {
                fill_round(t, rect(ix, iy, w, 3), 1, accent_rgb(d.accent));
            } else {
                blend_round(t, rect(ix, iy, w, 3), 1, argb(0xCC, accent_rgb(d.accent)));
            }
        }
        slot += 1;
    }
    // 悬停预览/气泡（在所有 Dock 按钮之后画，盖在上方）。
    if let Some(hr) = d.hover_rect_at(d.ptr.0, d.ptr.1) {
        let mut s = 0usize;
        while s < DOCK_SLOTS {
            if d.dock_item_rect(s) == hr {
                paint_dock_hover(d, t, s, hr);
                break;
            }
            s += 1;
        }
    }
}

// ---------------------------------------------------------------------------
// 启动器 / 控制中心 / 右键菜单
// ---------------------------------------------------------------------------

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
            rect(sr.origin.x.0 + 11, sr.origin.y.0 + 9, 16, 16),
            Icon::Search,
            C_TX2,
            false,
        );
        draw_text(
            t,
            sr.origin.x.0 + 34,
            sr.origin.y.0 + 9,
            "搜索应用、文件和设置…",
            C_TX2,
            1,
        );
        draw_text_semi(
            t,
            p.origin.x.0 + 18,
            p.origin.y.0 + 60,
            "所有应用",
            argb(0xDD, T_GLASS_INK),
            1,
        );
        let mut i = 0usize;
        while i < LAUNCHER_TILES {
            let tr = d.launcher_tile_rect(i);
            let hov = d.hover_is(tr);
            if hov {
                blend_round(
                    t,
                    rect(
                        tr.origin.x.0 + 8,
                        tr.origin.y.0 + 4,
                        tr.w.0.saturating_sub(16),
                        61,
                    ),
                    4,
                    C_FLUENT_HOVER,
                );
            }
            let tw = tr.w.0;
            // Win11 开始菜单磁贴：彩色图标直接放置在 Acrylic 面板上，无方形底块/描边。
            let gs = 36u16;
            let gr = rect(
                tr.origin.x.0 + tw.saturating_sub(gs) / 2,
                tr.origin.y.0 + 8,
                gs,
                gs,
            );
            draw_icon(
                t,
                rect(
                    gr.origin.x.0.saturating_add(1),
                    gr.origin.y.0.saturating_add(1),
                    gs,
                    gs,
                ),
                icon_for_launcher(i),
                argb(0x55, 0x000000),
                false,
            );
            draw_icon(
                t,
                gr,
                icon_for_launcher(i),
                launcher_icon_color(i, d),
                false,
            );
            draw_text_center(
                t,
                tr.origin.x.0 + tw / 2,
                tr.origin.y.0 + 51,
                LAUNCHER_APPS[i],
                C_GLASS_INK,
                1,
            );
            i += 1;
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
    let dy = 1000u16.saturating_sub(d.overlay_progress(d.ctx_anim)) * 6 / 1000;
    let r = d.ctx_rect();
    if r.w.0 == 0 {
        return;
    }
    {
        let mut tt = TranslateTarget::new(t, dy);
        let t = &mut tt;
        // Win11 右键 Acrylic 菜单：8px 圆角、hairline、悬停白 7%（不再用整行蓝色胶囊）。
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
        let is_icon = d.ctx.target == CTX_TARGET_ICON;
        let mut i = 0usize;
        while i < items.len() {
            let ir = d.ctx_item_rect(i);
            let hov = d.hover_is(ir);
            if hov {
                blend_round(t, ir, 4, C_FLUENT_HOVER);
            }
            let danger = is_icon && i == 3;
            let col = if danger { C_WARN } else { C_GLASS_INK };
            draw_text(t, ir.origin.x.0 + 10, ir.origin.y.0 + 6, items[i], col, 1);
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
        let seps: &[u16] = if is_icon {
            &[84]
        } else if d.ctx.target >= 0 {
            &[]
        } else {
            &[56, 121, 186, 251]
        };
        for &sy in seps {
            let y = r.origin.y.0 + sy + 4;
            blend_rect(
                t,
                rect(r.origin.x.0 + 10, y, r.w.0.saturating_sub(20), 1),
                argb(0x24, 0xFFFFFF),
            );
        }
    }
}

// ---------------------------------------------------------------------------
// 指针
// ---------------------------------------------------------------------------

/// Windows 风格指针（ADR-808 修订）：白色剪影由「箭头」和「左右对称的竖直尾柄」
/// 两个多边形组成，黑色 1px 描边画在白色剪影外侧。坐标单位为 1/16 像素，
/// 原点在热点（左上外描边尖角）。
const CURSOR_HEAD_WHITE: [(i32, i32); 5] = [
    (16, 16),   // 白芯尖角 (1px,1px)
    (16, 256),  // 左翼白芯底端 (1px,16px)
    (104, 200), // 左翼与右翼之间的斜底边
    (112, 192), // 右翼水平底边左端 (7px,12px)
    (176, 192), // 右翼水平底边右端 (11px,12px)
];
// 竖直尾柄白芯 x=7..9px、y=12.5..18px，关于 x=8px 严格左右对称；
// 外侧描边扩展为 x=6..10px、底端 y=19px，左右各 1px、底端 1px 黑边。
const CURSOR_TAIL_WHITE: [(i32, i32); 4] = [(112, 200), (144, 200), (144, 288), (112, 288)];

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

/// 返回 0=透明，1=外侧 1px 黑描边，2=白色剪影内芯。
fn cursor_inside(rx: i32, ry: i32) -> u8 {
    if rx < 0 || ry < 0 {
        return 0;
    }
    if cursor_point_in_poly(&CURSOR_HEAD_WHITE, rx, ry)
        || cursor_point_in_poly(&CURSOR_TAIL_WHITE, rx, ry)
    {
        return 2;
    }
    if cursor_near_edge(&CURSOR_HEAD_WHITE, rx, ry) || cursor_near_edge(&CURSOR_TAIL_WHITE, rx, ry)
    {
        return 1;
    }
    0
}

fn draw_cursor<T: PixelTarget>(t: &mut T, x: u16, y: u16) {
    let size = t.size();
    let sw = size.0 .0;
    let sh = size.1 .0;
    // Windows 风格指针从热点向右下延伸（12×19px，扫描留 3px 抗锯齿余量）。
    let xmin = x.min(sw);
    let xmax = (x as u32 + 15).min(sw as u32) as u16;
    let ymin = y.min(sh);
    let ymax = (y as u32 + 21).min(sh as u32) as u16;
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
                    let cov = cursor_inside(rx, ry);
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
mod tests {
    use super::*;
    use aui_render::MemoryTarget;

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
    fn cursor_is_windows_arrow_with_symmetric_tail_outward_stroke_and_negative_sample() {
        let w = 48u16;
        let h = 48u16;
        let bg = 0xFF20_2020u32;
        let mut buf = vec![bg; w as usize * h as usize];
        let cx = 8u16;
        let cy = 8u16;
        {
            let mut mt = MemoryTarget::new(&mut buf, w, h, w as usize);
            draw_cursor(&mut mt, cx, cy);
        }
        let at = |x: u16, y: u16| buf[(y * w + x) as usize];
        // 标准 Windows 指针轮廓（ADR-808 修订）：白色剪影 + 外侧 1px 黑描边。
        // 箭头本体仍不关于 y=x 对称；尾柄改为竖直矩形，关于 x=8px 左右对称。
        assert_ne!(
            at(cx, cy + 8),
            at(cx + 8, cy),
            "Windows cursor must not mirror across y=x"
        );
        // 左缘竖直黑描边 + 白芯；右斜边外侧与右翼底端之外是背景。
        assert_eq!(at(cx + 2, cy + 6), C_WHITE);
        assert_ne!(at(cx, cy + 6), C_WHITE);
        assert_ne!(at(cx, cy + 6), bg);
        assert_eq!(at(cx + 8, cy + 3), bg);
        assert_eq!(at(cx + 13, cy + 9), bg);
        // 白芯在左翼底部延伸到第 12 行，右侧是黑色水平底边 + 竖直对称尾柄。
        assert_eq!(at(cx + 2, cy + 12), C_WHITE);
        assert_ne!(at(cx + 10, cy + 12), C_WHITE);
        assert_eq!(at(cx + 7, cy + 16), C_WHITE);
        assert_eq!(at(cx + 8, cy + 16), C_WHITE);
        // 尾柄左右黑边各 1px 且逐像素相等；第 15..19 行、第 5..10 列关于
        // x=8px 镜像：尾柄白芯/左右描边/底端黑边完全对称。
        assert_eq!(at(cx + 6, cy + 16), at(cx + 9, cy + 16));
        assert_ne!(at(cx + 6, cy + 16), C_WHITE);
        assert_ne!(at(cx + 6, cy + 16), bg);
        assert_eq!(at(cx + 7, cy + 18), at(cx + 8, cy + 18));
        assert_eq!(at(cx + 8, cy + 19), bg);
        let tail_symmetric = |b: &[u32]| -> bool {
            let mut dy = 15u16;
            while dy < 20 {
                let mut dx = 5u16;
                while dx < 11 {
                    let mirror = 15 - dx;
                    if b[(cy + dy) as usize * w as usize + (cx + dx) as usize]
                        != b[(cy + dy) as usize * w as usize + (cx + mirror) as usize]
                    {
                        return false;
                    }
                    dx += 1;
                }
                dy += 1;
            }
            true
        };
        assert!(tail_symmetric(&buf), "cursor tail must mirror about x=8px");
        // 负样本 1：单侧多一列黑边的歪尾柄会被对称判据拒绝。
        let mut asym = vec![bg; w as usize * h as usize];
        let mut ay = 15u16;
        while ay < 19 {
            asym[(cy + ay) as usize * w as usize + (cx + 6) as usize] = C_BG0;
            asym[(cy + ay) as usize * w as usize + (cx + 7) as usize] = C_WHITE;
            asym[(cy + ay) as usize * w as usize + (cx + 8) as usize] = C_WHITE;
            asym[(cy + ay) as usize * w as usize + (cx + 9) as usize] = C_BG0;
            asym[(cy + ay) as usize * w as usize + (cx + 10) as usize] = C_BG0;
            ay += 1;
        }
        assert!(
            !tail_symmetric(&asym),
            "asymmetric tail must fail mirror check"
        );
        // 负样本 2：把指针外接矩形整块填白的“实心方块”会同时破坏右上缺口与
        // 左缘深色描边判据，因此上面的断言能真实拒绝错误造型。
        let mut block = vec![bg; w as usize * h as usize];
        let mut by = 0u16;
        while by < 21 {
            let mut bx = 0u16;
            while bx < 15 {
                block[(cy + by) as usize * w as usize + (cx + bx) as usize] = C_WHITE;
                bx += 1;
            }
            by += 1;
        }
        assert_ne!(
            block[(cy + 3) as usize * w as usize + (cx + 8) as usize],
            bg
        );
        assert_ne!(
            block[(cy + 6) as usize * w as usize + cx as usize],
            at(cx, cy + 6)
        );
        let mut white = 0usize;
        let mut partial = 0usize;
        let mut dy = 0u16;
        while dy < 21 {
            let mut dx = 0u16;
            while dx < 15 {
                let p = at(cx + dx, cy + dy);
                if p == C_WHITE {
                    white += 1;
                } else if p != bg && p != C_BG0 {
                    partial += 1;
                }
                dx += 1;
            }
            dy += 1;
        }
        assert!(
            white >= 25,
            "cursor should have solid white core, got {white}"
        );
        assert!(
            partial >= 24,
            "cursor edges should be antialiased, got {partial}"
        );
        // 扫描足迹外保持背景。
        assert_eq!(at(cx + 15, cy + 6), bg);
        assert_eq!(at(cx + 6, cy + 21), bg);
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
}
