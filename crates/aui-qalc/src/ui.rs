//! Qalculate! GTK 风格布局、命中与绘制（像素后端由 [`CalcDraw`] 解耦）。

use aui_core::{Point, Px, Rect};

use crate::{
    AngleMode, Base, KeyStyle, Qalc, ResultStyle, KEYS, KEY_COUNT, LEFT_KEY_COUNT,
};

/// 文本对齐。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

/// 桌面主题到计算器调色板的映射（字段与 aui-calendar 同形，便于复用主题 token）。
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub bg1: u32,
    pub bg2: u32,
    pub bg3: u32,
    pub line: u32,
    pub tx: u32,
    pub tx2: u32,
    pub tx3: u32,
    pub accent: u32,
    pub accent_soft: u32,
    pub accent_ink: u32,
    pub on_accent: u32,
    pub pop: u32,
    pub pop_edge: u32,
    pub btn_hover: u32,
    pub warn: u32,
}

/// 绘制后端协议。
pub trait CalcDraw {
    fn fill(&mut self, r: Rect, color: u32);
    fn fill_round(&mut self, r: Rect, radius: u16, color: u32);
    fn stroke_round(&mut self, r: Rect, radius: u16, thickness: u16, color: u32);
    fn text(&mut self, r: Rect, s: &str, color: u32, scale: u16, bold: bool, align: TextAlign);
    fn text_width(&self, s: &str, scale: u16, bold: bool) -> u16;
    fn set_clip(&mut self, clip: Rect);
    fn clear_clip(&mut self);
    fn clickable(&mut self, r: Rect);
}

/// 命中目标。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Angle,
    Base,
    Fraction,
    HistoryToggle,
    Key(usize),
    /// 历史面板第 i 行（0 = 最新）。
    History(usize),
}

const PAD: u16 = 14;
const TOOLBAR_H: u16 = 28;
const EXPR_H: u16 = 44;
const STATUS_H: u16 = 20;
const RESULT_H: u16 = 64;
const HISTORY_H: u16 = 94;
const HISTORY_ROWS: usize = 4;
const KEY_GAP: u16 = 5;
const BLOCK_GAP: u16 = 10;

fn rect(x: u16, y: u16, w: u16, h: u16) -> Rect {
    Rect {
        origin: Point { x: Px(x), y: Px(y) },
        w: Px(w),
        h: Px(h),
    }
}

fn right(r: Rect) -> u16 {
    r.origin.x.0.saturating_add(r.w.0)
}

fn bottom(r: Rect) -> u16 {
    r.origin.y.0.saturating_add(r.h.0)
}

fn contains(r: Rect, x: u16, y: u16) -> bool {
    x >= r.origin.x.0 && y >= r.origin.y.0 && x < right(r) && y < bottom(r)
}

#[derive(Clone, Copy)]
struct Layout {
    angle: Rect,
    base: Rect,
    frac: Rect,
    hist_btn: Rect,
    expr: Rect,
    status: Rect,
    result: Rect,
    history: Rect,
    left: Rect,
    right: Rect,
    key_h: u16,
    key_gap: u16,
    left_w: u16,
    right_w: u16,
}

impl Layout {
    fn new(q: &Qalc, content: Rect) -> Layout {
        let inner = rect(
            content.origin.x.0.saturating_add(PAD),
            content.origin.y.0.saturating_add(PAD),
            content.w.0.saturating_sub(PAD * 2),
            content.h.0.saturating_sub(PAD * 2),
        );
        let tb = rect(inner.origin.x.0, inner.origin.y.0, inner.w.0, TOOLBAR_H);
        let pill_h = TOOLBAR_H;
        let pill_w = 58u16;
        let pill_gap = 6u16;
        let angle = rect(tb.origin.x.0, tb.origin.y.0, pill_w, pill_h);
        let base = rect(right(angle) + pill_gap, tb.origin.y.0, pill_w, pill_h);
        let frac = rect(right(base) + pill_gap, tb.origin.y.0, 52, pill_h);
        let hist_w = 78u16;
        let hist_btn = rect(
            right(tb).saturating_sub(hist_w),
            tb.origin.y.0,
            hist_w.min(tb.w.0),
            pill_h,
        );

        let expr = rect(
            inner.origin.x.0,
            bottom(tb) + 8,
            inner.w.0,
            EXPR_H,
        );
        let status = rect(inner.origin.x.0, bottom(expr) + 6, inner.w.0, STATUS_H);
        let result = rect(inner.origin.x.0, bottom(status) + 4, inner.w.0, RESULT_H);
        let (history, key_top) = if q.history_open() {
            let h = rect(inner.origin.x.0, bottom(result) + 8, inner.w.0, HISTORY_H);
            (h, bottom(h) + 8)
        } else {
            (rect(inner.origin.x.0, bottom(result), 0, 0), bottom(result) + 10)
        };
        let key_bottom = bottom(inner);
        let key_h_avail = key_bottom.saturating_sub(key_top);
        let key_h = key_h_avail.saturating_sub(KEY_GAP * 4) / 5;
        let left_w = inner.w.0.saturating_sub(BLOCK_GAP) * 5 / 9;
        let right_w = inner.w.0.saturating_sub(BLOCK_GAP).saturating_sub(left_w);
        let left = rect(inner.origin.x.0, key_top, left_w, key_h_avail);
        let rightx = right(left) + BLOCK_GAP;
        let right_rect = rect(rightx, key_top, right_w, key_h_avail);
        let left_w = left_w.saturating_sub(KEY_GAP * 4) / 5;
        let right_w = right_w.saturating_sub(KEY_GAP * 3) / 4;
        Layout {
            angle,
            base,
            frac,
            hist_btn,
            expr,
            status,
            result,
            history,
            left,
            right: right_rect,
            key_h,
            key_gap: KEY_GAP,
            left_w,
            right_w,
        }
    }

    fn key(&self, idx: usize) -> Rect {
        if idx < LEFT_KEY_COUNT {
            let row = (idx / 5) as u16;
            let col = (idx % 5) as u16;
            rect(
                self.left.origin.x.0 + col * (self.left_w + self.key_gap),
                self.left.origin.y.0 + row * (self.key_h + self.key_gap),
                self.left_w,
                self.key_h,
            )
        } else {
            let j = idx - LEFT_KEY_COUNT;
            let row = (j / 4) as u16;
            let col = (j % 4) as u16;
            rect(
                self.right.origin.x.0 + col * (self.right_w + self.key_gap),
                self.right.origin.y.0 + row * (self.key_h + self.key_gap),
                self.right_w,
                self.key_h,
            )
        }
    }

    fn history_row(&self, slot: usize) -> Rect {
        let inner = rect(
            self.history.origin.x.0 + 8,
            self.history.origin.y.0 + 7,
            self.history.w.0.saturating_sub(16),
            self.history.h.0.saturating_sub(14),
        );
        let gap = 2u16;
        let rh = inner
            .h
            .0
            .saturating_sub(gap * (HISTORY_ROWS as u16 - 1))
            / HISTORY_ROWS as u16;
        rect(
            inner.origin.x.0,
            inner.origin.y.0 + (slot as u16) * (rh + gap),
            inner.w.0,
            rh,
        )
    }
}

/// 命中测试。
pub fn hit_at(q: &Qalc, content: Rect, x: u16, y: u16) -> Option<Hit> {
    let l = Layout::new(q, content);
    if contains(l.angle, x, y) {
        return Some(Hit::Angle);
    }
    if contains(l.base, x, y) {
        return Some(Hit::Base);
    }
    if contains(l.frac, x, y) {
        return Some(Hit::Fraction);
    }
    if contains(l.hist_btn, x, y) {
        return Some(Hit::HistoryToggle);
    }
    if q.history_open() {
        let rows = q.history_len().min(HISTORY_ROWS);
        let mut i = 0;
        while i < rows {
            if contains(l.history_row(i), x, y) {
                return Some(Hit::History(i));
            }
            i += 1;
        }
    }
    let mut i = 0;
    while i < KEY_COUNT {
        if contains(l.key(i), x, y) {
            return Some(Hit::Key(i));
        }
        i += 1;
    }
    None
}

/// 悬停区（按键 / 模式胶囊 / 历史行）。
pub fn hover_rect(q: &Qalc, content: Rect, x: u16, y: u16) -> Option<Rect> {
    let l = Layout::new(q, content);
    match hit_at(q, content, x, y)? {
        Hit::Angle => Some(l.angle),
        Hit::Base => Some(l.base),
        Hit::Fraction => Some(l.frac),
        Hit::HistoryToggle => Some(l.hist_btn),
        Hit::Key(i) => Some(l.key(i)),
        Hit::History(slot) => Some(l.history_row(slot)),
    }
}

/// 控件矩形查询（供桌面测试与外部定位使用）。
pub fn control_rect(q: &Qalc, content: Rect, hit: Hit) -> Option<Rect> {
    let l = Layout::new(q, content);
    match hit {
        Hit::Angle => Some(l.angle),
        Hit::Base => Some(l.base),
        Hit::Fraction => Some(l.frac),
        Hit::HistoryToggle => Some(l.hist_btn),
        Hit::Key(i) => {
            if i < KEY_COUNT {
                Some(l.key(i))
            } else {
                None
            }
        }
        Hit::History(slot) => {
            if q.history_open() && slot < q.history_len().min(HISTORY_ROWS) {
                Some(l.history_row(slot))
            } else {
                None
            }
        }
    }
}

fn tail_slice<'a, D: CalcDraw + ?Sized>(
    s: &'a str,
    max_w: u16,
    scale: u16,
    bold: bool,
    d: &D,
) -> &'a str {
    if d.text_width(s, scale, bold) <= max_w {
        return s;
    }
    let b = s.as_bytes();
    let mut start = b.len();
    while start > 0 {
        let cand = &s[start - 1..];
        if d.text_width(cand, scale, bold) > max_w {
            break;
        }
        start -= 1;
    }
    &s[start..]
}

fn draw_pill<D: CalcDraw + ?Sized>(
    d: &mut D,
    r: Rect,
    label: &str,
    active: bool,
    hover: bool,
    pal: &Palette,
) {
    let bg = if active {
        pal.accent_soft
    } else if hover {
        pal.btn_hover
    } else {
        pal.bg3
    };
    let fg = if active { pal.accent_ink } else { pal.tx2 };
    d.fill_round(r, 7, bg);
    d.text(r, label, fg, 1, active, TextAlign::Center);
    d.clickable(r);
}

fn push_buf(out: &mut [u8], l: &mut usize, s: &str) {
    for &b in s.as_bytes() {
        if *l < out.len() {
            out[*l] = b;
            *l += 1;
        }
    }
}

/// 绘制计算器。
pub fn paint<D: CalcDraw + ?Sized>(
    d: &mut D,
    q: &Qalc,
    content: Rect,
    pointer: (u16, u16),
    pal: &Palette,
) {
    let l = Layout::new(q, content);
    d.fill(content, pal.bg2);

    // 顶部模式条
    let ang_lbl = q.angle().label();
    draw_pill(
        d,
        l.angle,
        ang_lbl,
        q.angle() == AngleMode::Deg,
        contains(l.angle, pointer.0, pointer.1),
        pal,
    );
    draw_pill(
        d,
        l.base,
        q.base().label(),
        q.base() != Base::Dec,
        contains(l.base, pointer.0, pointer.1),
        pal,
    );
    draw_pill(
        d,
        l.frac,
        "a/b",
        q.result_style() == ResultStyle::Fraction,
        contains(l.frac, pointer.0, pointer.1),
        pal,
    );
    let mut hb = [0u8; 32];
    let mut hl = 0usize;
    push_buf(&mut hb, &mut hl, "历史 ");
    let mut nb = [0u8; 4];
    let mut nl = 0usize;
    let n = q.history_len().min(99);
    if n >= 10 {
        nb[nl] = b'0' + (n / 10) as u8;
        nl += 1;
    }
    nb[nl] = b'0' + (n % 10) as u8;
    nl += 1;
    if let Ok(s) = core::str::from_utf8(&nb[..nl]) {
        push_buf(&mut hb, &mut hl, s);
    }
    let hist_lbl = core::str::from_utf8(&hb[..hl]).unwrap_or("历史");
    draw_pill(
        d,
        l.hist_btn,
        hist_lbl,
        q.history_open(),
        contains(l.hist_btn, pointer.0, pointer.1),
        pal,
    );

    // 表达式输入框
    d.fill_round(l.expr, 10, pal.bg1);
    d.stroke_round(l.expr, 10, 1, pal.line);
    let expr_pad = 12u16;
    let expr_inner = rect(
        l.expr.origin.x.0 + expr_pad,
        l.expr.origin.y.0,
        l.expr.w.0.saturating_sub(expr_pad * 2),
        l.expr.h.0,
    );
    let expr_s = q.expr();
    if expr_s.is_empty() {
        // 光标在左端，占位提示右移 8px 避免被光标压住首字。
        let ph = rect(
            expr_inner.origin.x.0 + 8,
            expr_inner.origin.y.0,
            expr_inner.w.0.saturating_sub(8),
            expr_inner.h.0,
        );
        d.text(
            ph,
            "输入表达式，例如 sqrt(32) 或 5+2*3",
            pal.tx3,
            1,
            false,
            TextAlign::Left,
        );
        // 光标
        d.fill(
            rect(
                expr_inner.origin.x.0,
                expr_inner.origin.y.0 + 12,
                2,
                20,
            ),
            pal.accent,
        );
    } else {
        let shown = tail_slice(expr_s, expr_inner.w.0.saturating_sub(6), 2, false, d);
        d.text(expr_inner, shown, pal.tx, 2, false, TextAlign::Left);
        let tw = d.text_width(shown, 2, false);
        if tw + 4 < expr_inner.w.0 {
            d.fill(
                rect(
                    expr_inner.origin.x.0 + tw + 2,
                    expr_inner.origin.y.0 + 12,
                    2,
                    20,
                ),
                pal.accent,
            );
        }
    }

    // 状态/解析行
    let st_left = if let Some(e) = q.error() {
        e.message()
    } else if !q.status().is_empty() {
        q.status()
    } else if expr_s.is_empty() {
        "Qalculate 风格表达式计算器"
    } else {
        "实时计算"
    };
    let st_color = if q.error().is_some() { pal.warn } else { pal.tx3 };
    d.text(l.status, st_left, st_color, 1, false, TextAlign::Left);
    let mut sb = [0u8; 32];
    let mut sl = 0usize;
    push_buf(&mut sb, &mut sl, q.angle().label());
    push_buf(&mut sb, &mut sl, " · ");
    push_buf(&mut sb, &mut sl, q.base().label());
    if q.result_style() == ResultStyle::Fraction {
        push_buf(&mut sb, &mut sl, " · a/b");
    }
    if let Ok(s) = core::str::from_utf8(&sb[..sl]) {
        d.text(l.status, s, pal.tx3, 1, false, TextAlign::Right);
    }

    // 大结果区
    d.fill_round(l.result, 12, pal.bg1);
    d.stroke_round(l.result, 12, 1, pal.line);
    let res_pad = 16u16;
    let res_inner = rect(
        l.result.origin.x.0 + res_pad,
        l.result.origin.y.0,
        l.result.w.0.saturating_sub(res_pad * 2),
        l.result.h.0,
    );
    if let Some(e) = q.error() {
        let max_w = res_inner.w.0;
        let mut sc = 3u16;
        if d.text_width(e.message(), sc, true) > max_w {
            sc = 2;
        }
        d.text(res_inner, e.message(), pal.warn, sc, true, TextAlign::Right);
    } else {
        let prefix = if q.is_approx() { "~ " } else { "= " };
        let val = q.result();
        let mut sc = 3u16;
        if d.text_width(prefix, sc, true) + d.text_width(val, sc, true) > res_inner.w.0 {
            sc = 2;
        }
        if sc == 2 && d.text_width(prefix, sc, true) + d.text_width(val, sc, true) > res_inner.w.0 {
            // 极端长结果：裁剪尾部
            let pw = d.text_width(prefix, sc, true);
            let shown = tail_slice(val, res_inner.w.0.saturating_sub(pw), sc, true, d);
            let total = pw + d.text_width(shown, sc, true);
            let x0 = right(res_inner).saturating_sub(total);
            d.text(
                rect(x0, res_inner.origin.y.0, pw, res_inner.h.0),
                prefix,
                pal.accent_ink,
                sc,
                true,
                TextAlign::Left,
            );
            d.text(
                rect(x0 + pw, res_inner.origin.y.0, total - pw, res_inner.h.0),
                shown,
                pal.tx,
                sc,
                true,
                TextAlign::Left,
            );
        } else {
            let pw = d.text_width(prefix, sc, true);
            let vw = d.text_width(val, sc, true);
            let total = pw + vw;
            let x0 = right(res_inner).saturating_sub(total);
            d.text(
                rect(x0, res_inner.origin.y.0, pw, res_inner.h.0),
                prefix,
                pal.accent_ink,
                sc,
                true,
                TextAlign::Left,
            );
            d.text(
                rect(x0 + pw, res_inner.origin.y.0, vw, res_inner.h.0),
                val,
                pal.tx,
                sc,
                true,
                TextAlign::Left,
            );
        }
    }

    // 历史面板
    if q.history_open() {
        d.fill_round(l.history, 10, pal.bg1);
        d.stroke_round(l.history, 10, 1, pal.line);
        let rows = q.history_len().min(HISTORY_ROWS);
        if rows == 0 {
            let inner = rect(
                l.history.origin.x.0 + 12,
                l.history.origin.y.0,
                l.history.w.0.saturating_sub(24),
                l.history.h.0,
            );
            d.text(inner, "暂无历史记录", pal.tx3, 1, false, TextAlign::Center);
        } else {
            let mut slot = 0usize;
            while slot < rows {
                let r = l.history_row(slot);
                let idx = q.history_len() - 1 - slot;
                if let Some(e) = q.history_entry(idx) {
                    let hov = contains(r, pointer.0, pointer.1);
                    if hov {
                        d.fill_round(r, 5, pal.bg3);
                    }
                    let res = e.result();
                    let rw = d.text_width(res, 1, true).min(r.w.0 / 2);
                    let avail = r.w.0.saturating_sub(rw + 16);
                    let ex = tail_slice(e.expr(), avail, 1, false, d);
                    let left_r = rect(r.origin.x.0 + 8, r.origin.y.0, avail, r.h.0);
                    let right_r = rect(
                        right(r).saturating_sub(rw + 8),
                        r.origin.y.0,
                        rw,
                        r.h.0,
                    );
                    d.set_clip(r);
                    d.text(left_r, ex, pal.tx2, 1, false, TextAlign::Left);
                    d.text(right_r, res, pal.accent_ink, 1, true, TextAlign::Right);
                    d.clear_clip();
                    d.clickable(r);
                }
                slot += 1;
            }
        }
    }

    // 键盘
    let mut i = 0usize;
    while i < KEY_COUNT {
        let r = l.key(i);
        let k = KEYS[i];
        let hov = contains(r, pointer.0, pointer.1);
        let flash = q.last_key() == i as i8;
        let (bg, fg) = match k.style {
            KeyStyle::Num => (
                if hov { pal.btn_hover } else { pal.bg3 },
                pal.tx,
            ),
            KeyStyle::Fn => (
                if hov { pal.btn_hover } else { pal.bg1 },
                pal.tx,
            ),
            KeyStyle::Op => (pal.accent_soft, pal.accent_ink),
            KeyStyle::Eq => (
                if hov { pal.accent } else { pal.accent },
                pal.on_accent,
            ),
            KeyStyle::Util => {
                if flash || hov {
                    (pal.bg3, pal.tx)
                } else if k.label == "AC" || k.label == "DEL" {
                    (pal.bg1, pal.warn)
                } else {
                    (pal.bg1, pal.tx2)
                }
            }
        };
        d.fill_round(r, 7, bg);
        if k.style == KeyStyle::Fn || k.style == KeyStyle::Util || k.style == KeyStyle::Num {
            d.stroke_round(r, 7, 1, pal.line);
        }
        let chars = k.label.chars().count();
        // 仅单字符键用大号字形；sin/ln/pi/DEL/AC/STO 等统一 scale 1，避免 2 字符键突兀。
        let scale = if chars == 1 { 2 } else { 1 };
        d.text(r, k.label, fg, scale, k.style == KeyStyle::Eq, TextAlign::Center);
        d.clickable(r);
        i += 1;
    }
}

#[cfg(test)]
mod tests;