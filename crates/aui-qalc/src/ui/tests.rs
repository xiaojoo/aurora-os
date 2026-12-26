use std::vec::Vec;

use aui_core::{Point, Px, Rect};

use super::*;
use crate::*;

fn rect(x: u16, y: u16, w: u16, h: u16) -> Rect {
    Rect {
        origin: Point { x: Px(x), y: Px(y) },
        w: Px(w),
        h: Px(h),
    }
}

fn pal() -> Palette {
    Palette {
        bg1: 0x101014,
        bg2: 0x0b0b0e,
        bg3: 0x1c1c22,
        line: 0x2a2a33,
        tx: 0xf2f2f5,
        tx2: 0xc4c4cc,
        tx3: 0x8a8a96,
        accent: 0x3568f0,
        accent_soft: 0x1f2f5e,
        accent_ink: 0x9bb8ff,
        on_accent: 0xffffff,
        pop: 0x16161b,
        pop_edge: 0x30303a,
        btn_hover: 0x26262e,
        warn: 0xff7a7a,
    }
}

#[derive(Clone, Debug)]
struct TextRec {
    r: Rect,
    s: String,
    color: u32,
    scale: u16,
    bold: bool,
    align: TextAlign,
}

#[derive(Default)]
struct Rec {
    fills: Vec<(Rect, u32)>,
    fills_round: Vec<(Rect, u16, u32)>,
    strokes: Vec<(Rect, u16, u16, u32)>,
    texts: Vec<TextRec>,
    clickables: Vec<Rect>,
    clip: Option<Rect>,
    clips: Vec<Rect>,
}

impl CalcDraw for Rec {
    fn fill(&mut self, r: Rect, color: u32) {
        self.fills.push((r, color));
    }
    fn fill_round(&mut self, r: Rect, radius: u16, color: u32) {
        self.fills_round.push((r, radius, color));
    }
    fn stroke_round(&mut self, r: Rect, radius: u16, thickness: u16, color: u32) {
        self.strokes.push((r, radius, thickness, color));
    }
    fn text(&mut self, r: Rect, s: &str, color: u32, scale: u16, bold: bool, align: TextAlign) {
        self.texts.push(TextRec {
            r,
            s: std::string::String::from(s),
            color,
            scale,
            bold,
            align,
        });
    }
    fn text_width(&self, s: &str, scale: u16, bold: bool) -> u16 {
        let per = if bold { 9 } else { 8 };
        (s.chars().count() as u16).saturating_mul(per).saturating_mul(scale)
    }
    fn set_clip(&mut self, clip: Rect) {
        self.clip = Some(clip);
        self.clips.push(clip);
    }
    fn clear_clip(&mut self) {
        self.clip = None;
    }
    fn clickable(&mut self, r: Rect) {
        self.clickables.push(r);
    }
}

impl Rec {
    fn text_positions(&self, t: &TextRec) -> (u16, u16) {
        let tw = self.text_width(&t.s, t.scale, t.bold);
        match t.align {
            TextAlign::Left => {
                let x0 = t.r.origin.x.0;
                (x0, x0.saturating_add(tw))
            }
            TextAlign::Center => {
                let inner = t.r.w.0.saturating_sub(tw) / 2;
                let x0 = t.r.origin.x.0 + inner;
                (x0, x0.saturating_add(tw))
            }
            TextAlign::Right => {
                let x1 = right(t.r);
                (x1.saturating_sub(tw), x1)
            }
        }
    }

    fn has_text(&self, s: &str) -> bool {
        self.texts.iter().any(|t| t.s == s)
    }
}

fn commit(q: &mut Qalc, s: &str) {
    q.clear();
    for b in s.bytes() {
        q.key(b);
    }
    assert!(q.commit(), "commit {s} failed: {:?}", q.error());
}

fn center(r: Rect) -> (u16, u16) {
    (
        r.origin.x.0 + r.w.0 / 2,
        r.origin.y.0 + r.h.0 / 2,
    )
}

#[test]
fn qalc_layout_puts_all_keys_and_panels_inside_content() {
    let q = Qalc::new();
    let content = rect(0, 0, 672, 560);
    let l = Layout::new(&q, content);
    let inner_bottom = 560 - PAD;
    assert!(l.angle.origin.y.0 >= PAD);
    assert!(bottom(l.angle) <= bottom(l.expr) || bottom(l.angle) < l.expr.origin.y.0);
    assert!(bottom(l.expr) < l.status.origin.y.0);
    assert!(bottom(l.status) < l.result.origin.y.0);
    assert!(bottom(l.result) < l.history.origin.y.0);
    assert!(bottom(l.history) < l.key(0).origin.y.0);
    assert!(l.key_h >= 30, "key_h={}", l.key_h);
    // 左侧 5×5 与右侧 4×5 都没有越界
    for i in 0..KEY_COUNT {
        let r = l.key(i);
        assert!(r.origin.x.0 >= PAD, "key {i} x");
        assert!(right(r) <= 672 - PAD, "key {i} right={} limit={}", right(r), 672 - PAD);
        assert!(r.origin.y.0 >= PAD);
        assert!(bottom(r) <= inner_bottom, "key {i} bottom={} limit={}", bottom(r), inner_bottom);
        assert!(r.w.0 > 0 && r.h.0 > 0);
    }
    // 左块 5 列、右块 4 列，列对齐且间距固定
    assert_eq!(l.key(0).origin.x.0, l.left.origin.x.0);
    assert_eq!(l.key(4).origin.x.0 - l.key(3).origin.x.0, l.left_w + KEY_GAP);
    assert_eq!(l.key(25).origin.x.0, l.right.origin.x.0);
    assert_eq!(l.right.origin.x.0 - right(l.left), 10, "左右键盘块固定间隙 10px");
    assert_eq!(l.key(28).origin.x.0 - l.key(27).origin.x.0, l.right_w + KEY_GAP);
    assert_eq!(l.key(25).origin.y.0, l.key(0).origin.y.0);
    assert_eq!(l.key(29).origin.y.0 - l.key(25).origin.y.0, l.key_h + KEY_GAP);
    assert!(right(l.key(24)) < l.key(25).origin.x.0, "左右键盘块之间应有固定间隙");
    // 命中每个键中心
    for i in 0..KEY_COUNT {
        let (x, y) = center(l.key(i));
        assert_eq!(hit_at(&q, content, x, y), Some(Hit::Key(i)), "key {i}");
    }
    // 顶部胶囊
    assert_eq!(hit_at(&q, content, center(l.angle).0, center(l.angle).1), Some(Hit::Angle));
    assert_eq!(hit_at(&q, content, center(l.base).0, center(l.base).1), Some(Hit::Base));
    assert_eq!(hit_at(&q, content, center(l.frac).0, center(l.frac).1), Some(Hit::Fraction));
    assert_eq!(hit_at(&q, content, center(l.hist_btn).0, center(l.hist_btn).1), Some(Hit::HistoryToggle));
    // 空白区不命中
    assert_eq!(hit_at(&q, content, 4, 4), None);
    assert_eq!(hit_at(&q, content, 672 - 4, 560 - 4), None);
}

#[test]
fn qalc_layout_stays_inside_minimum_window_and_wide_window() {
    for (w, h) in [(560u16, 500u16), (700, 620), (900, 700)] {
        let q = Qalc::new();
        let content = rect(0, 0, w, h);
        let l = Layout::new(&q, content);
        assert!(l.key_h >= 24, "size {w}x{h}: key_h={}", l.key_h);
        for i in 0..KEY_COUNT {
            let r = l.key(i);
            assert!(r.origin.x.0 >= PAD && right(r) <= w - PAD, "size {w}x{h} key {i}");
            assert!(bottom(r) <= h - PAD, "size {w}x{h} key {i} bottom");
        }
    }
}

#[test]
fn qalc_paint_draws_qalculate_chrome_and_45_keys() {
    let mut q = Qalc::new();
    let content = rect(0, 0, 672, 560);
    commit(&mut q, "1+2");
    q.clear();
    let mut rec = Rec::default();
    let p = pal();
    paint(&mut rec, &q, content, (0, 0), &p);
    assert!(rec.fills.iter().any(|(r, c)| *r == content && *c == p.bg2));
    assert!(rec.has_text("RAD"));
    assert!(rec.has_text("DEC"));
    assert!(rec.has_text("a/b"));
    assert!(rec.has_text("历史 1"));
    assert!(rec.has_text("Qalculate 风格表达式计算器"));
    assert!(rec.texts.iter().any(|t| t.s == "= "));
    assert!(rec.texts.iter().any(|t| t.s == "0" && t.scale == 3));
    // 历史行显示表达式
    assert!(rec.texts.iter().any(|t| t.s == "1+2"));
    // 45 个键 + 4 个胶囊 + 1 条历史行 = 50 个可点区域
    assert_eq!(rec.clickables.len(), 4 + KEY_COUNT + 1);
    assert!(rec.texts.iter().any(|t| t.s == "sin"));
    assert!(rec.texts.iter().any(|t| t.s == "7"));
    assert!(rec.texts.iter().any(|t| t.s == "="));
    // 键盘键均有背景
    assert!(rec.fills_round.len() >= 4 + KEY_COUNT + 3);
}

#[test]
fn qalc_paint_text_stays_inside_its_rect() {
    let mut q = Qalc::new();
    let content = rect(0, 0, 560, 500);
    // 长表达式 + 长结果 + 历史 4 行
    for s in ["1+2", "2*3", "sqrt(32)", "6.283185307*123456789"] {
        commit(&mut q, s);
    }
    q.clear();
    for b in "1234567890+1234567890+sqrt(987654321)".bytes() {
        q.key(b);
    }
    let mut rec = Rec::default();
    let p = pal();
    paint(&mut rec, &q, content, (0, 0), &p);
    let text_methods = Rec {
        fills: Vec::new(),
        fills_round: Vec::new(),
        strokes: Vec::new(),
        texts: Vec::new(),
        clickables: Vec::new(),
        clip: None,
        clips: Vec::new(),
    };
    for t in &rec.texts {
        let (x0, x1) = text_methods.text_positions(t);
        assert!(
            x0 >= t.r.origin.x.0 && x1 <= right(t.r),
            "text {:?} rect {:?} spans {x0}..{x1}",
            t.s,
            t.r
        );
        assert!(x1 <= right(content) && x0 >= content.origin.x.0);
    }
    // 历史面板 4 行，clickables 含 4 行
    assert_eq!(rec.clickables.len(), 4 + KEY_COUNT + 4);
}

#[test]
fn qalc_clicking_keypad_computes_and_commits_history() {
    let mut q = Qalc::new();
    let content = rect(0, 0, 672, 560);
    let l = Layout::new(&q, content);
    // 7 + 8 = 15
    let click_key = |q: &mut Qalc, idx: usize| {
        let (x, y) = center(l.key(idx));
        assert!(q.click(content, x, y), "click key {idx}");
    };
    click_key(&mut q, 25); // 7
    click_key(&mut q, 40); // +
    click_key(&mut q, 26); // 8
    assert_eq!(q.expr(), "7+8");
    assert_eq!(q.result(), "15");
    assert_eq!(q.last_key(), 26);
    click_key(&mut q, 44); // =
    assert_eq!(q.history_len(), 1);
    assert_eq!(q.history_entry(0).unwrap().expr(), "7+8");
    assert_eq!(q.history_entry(0).unwrap().result(), "15");
    // AC
    click_key(&mut q, 42);
    assert_eq!(q.expr(), "");
    assert_eq!(q.result(), "0");
    // 键盘输入 sqrt(32) 再 DEL 退一格
    for b in "sqrt(32)".bytes() {
        assert!(q.key(b));
    }
    assert_eq!(q.result(), "5.656854249");
    click_key(&mut q, 41); // DEL
    assert_eq!(q.expr(), "sqrt(32");
    assert_eq!(q.error(), Some(CalcError::Syntax));
    assert_eq!(q.result(), "");
    assert!(q.key(b')'));
    assert_eq!(q.result(), "5.656854249");
    click_key(&mut q, 42); // AC
    // 2×3 = 6 用键盘 ×（key index 32）
    click_key(&mut q, 34); // 2
    click_key(&mut q, 32); // ×
    click_key(&mut q, 35); // 3
    assert_eq!(q.expr(), "2*3");
    assert_eq!(q.result(), "6");
}

#[test]
fn qalc_mode_pills_switch_angle_base_fraction_and_history() {
    let mut q = Qalc::new();
    let content = rect(0, 0, 672, 560);
    let l = Layout::new(&q, content);
    for b in "255".bytes() {
        q.key(b);
    }
    let (ax, ay) = center(l.angle);
    assert!(q.click(content, ax, ay));
    assert_eq!(q.angle(), AngleMode::Deg);
    let (bx, by) = center(l.base);
    assert!(q.click(content, bx, by));
    assert_eq!(q.base(), Base::Hex);
    assert_eq!(q.result(), "0xff");
    let (fx, fy) = center(l.frac);
    assert!(q.click(content, fx, fy));
    assert_eq!(q.result_style(), ResultStyle::Fraction);
    assert_eq!(q.result(), "0xff");
    // 切回十进制后再看分数/整数显示
    q.cycle_base();
    q.cycle_base();
    q.cycle_base();
    assert_eq!(q.base(), Base::Dec);
    q.clear();
    for b in "0.75".bytes() {
        q.key(b);
    }
    assert_eq!(q.result(), "3/4");
    let (hx, hy) = center(l.hist_btn);
    assert!(q.click(content, hx, hy));
    assert!(!q.history_open());
    // 关闭历史后布局把空间让给键盘
    let l_closed = Layout::new(&q, content);
    assert_eq!(l_closed.history.h.0, 0);
    assert!(l_closed.key_h > l.key_h);
    assert_eq!(hit_at(&q, content, hx, hy), Some(Hit::HistoryToggle));
}

#[test]
fn qalc_clicking_history_row_restores_expression() {
    let mut q = Qalc::new();
    let content = rect(0, 0, 672, 560);
    commit(&mut q, "1+2");
    commit(&mut q, "9*9");
    commit(&mut q, "sqrt(16)");
    q.clear();
    let l = Layout::new(&q, content);
    // slot 0 = 最新
    let (x0, y0) = center(l.history_row(0));
    assert_eq!(hit_at(&q, content, x0, y0), Some(Hit::History(0)));
    let (x1, y1) = center(l.history_row(1));
    assert_eq!(hit_at(&q, content, x1, y1), Some(Hit::History(1)));
    let (x2, y2) = center(l.history_row(2));
    assert_eq!(hit_at(&q, content, x2, y2), Some(Hit::History(2)));
    // 第 4 行没有内容，不命中
    let (x3, y3) = center(l.history_row(3));
    assert_eq!(hit_at(&q, content, x3, y3), None);
    assert!(q.click(content, x1, y1));
    assert_eq!(q.expr(), "9*9");
    assert_eq!(q.result(), "81");
    assert!(q.click(content, x0, y0));
    assert_eq!(q.expr(), "sqrt(16)");
    assert_eq!(q.result(), "4");
    // 重新提交后历史变 4 条
    q.commit();
    assert_eq!(q.history_len(), 4);
    let l2 = Layout::new(&q, content);
    let (x3, y3) = center(l2.history_row(3));
    assert_eq!(hit_at(&q, content, x3, y3), Some(Hit::History(3)));
}

#[test]
fn qalc_hover_rect_covers_keys_pills_and_history_rows() {
    let mut q = Qalc::new();
    let content = rect(0, 0, 672, 560);
    commit(&mut q, "2+2");
    let l = Layout::new(&q, content);
    let (kx, ky) = center(l.key(26));
    assert_eq!(q.hover_rect(content, kx, ky), Some(l.key(26)));
    let (ax, ay) = center(l.angle);
    assert_eq!(q.hover_rect(content, ax, ay), Some(l.angle));
    let (bx, by) = center(l.base);
    assert_eq!(q.hover_rect(content, bx, by), Some(l.base));
    let (fx, fy) = center(l.frac);
    assert_eq!(q.hover_rect(content, fx, fy), Some(l.frac));
    let (hx, hy) = center(l.hist_btn);
    assert_eq!(q.hover_rect(content, hx, hy), Some(l.hist_btn));
    let (rx, ry) = center(l.history_row(0));
    assert_eq!(q.hover_rect(content, rx, ry), Some(l.history_row(0)));
    assert_eq!(q.hover_rect(content, 4, 4), None);
    assert_eq!(q.hover_rect(content, 668, 556), None);
}

#[test]
fn qalc_paint_error_state_uses_warning_color_and_no_value_prefix() {
    let mut q = Qalc::new();
    for b in "1/0".bytes() {
        q.key(b);
    }
    let content = rect(0, 0, 672, 560);
    let mut rec = Rec::default();
    let p = pal();
    paint(&mut rec, &q, content, (0, 0), &p);
    assert!(rec.has_text("除数不能为零"));
    assert!(!rec.texts.iter().any(|t| t.s.starts_with("= ")));
    assert!(rec.texts.iter().any(|t| t.s == "除数不能为零" && t.color == p.warn));
    // 状态行左侧也显示错误
    let warn_texts = rec.texts.iter().filter(|t| t.color == p.warn).count();
    assert!(warn_texts >= 2);
    // 历史为空
    assert!(rec.has_text("暂无历史记录"));
    assert_eq!(rec.clickables.len(), 4 + KEY_COUNT);
}

#[test]
fn qalc_paint_hovered_key_changes_fill() {
    let q = Qalc::new();
    let content = rect(0, 0, 672, 560);
    let l = Layout::new(&q, content);
    let p = pal();
    let mut base_rec = Rec::default();
    let mut hover_rec = Rec::default();
    paint(&mut base_rec, &q, content, (0, 0), &p);
    let (kx, ky) = center(l.key(25));
    paint(&mut hover_rec, &q, content, (kx, ky), &p);
    let base_fill = base_rec
        .fills_round
        .iter()
        .rev()
        .skip(KEY_COUNT - 1 - 25)
        .next()
        .unwrap();
    let hover_fill = hover_rec
        .fills_round
        .iter()
        .rev()
        .skip(KEY_COUNT - 1 - 25)
        .next()
        .unwrap();
    assert_eq!(*base_fill, (l.key(25), 7, p.bg3));
    assert_eq!(*hover_fill, (l.key(25), 7, p.btn_hover));
}

#[test]
fn qalc_paint_history_rows_show_newest_first_and_hover_bg() {
    let mut q = Qalc::new();
    let content = rect(0, 0, 672, 560);
    for i in 1..=5 {
        commit(&mut q, &std::format!("{i}+{i}"));
    }
    q.clear();
    let l = Layout::new(&q, content);
    let p = pal();
    let (rx, ry) = center(l.history_row(0));
    let mut rec = Rec::default();
    paint(&mut rec, &q, content, (rx, ry), &p);
    // 只显示最近 4 条：5+5、4+4、3+3、2+2，不显示最旧 1+1
    assert!(rec.has_text("5+5"));
    assert!(rec.has_text("4+4"));
    assert!(rec.has_text("3+3"));
    assert!(rec.has_text("2+2"));
    assert!(!rec.has_text("1+1"));
    // 悬停行有背景圆角
    assert!(rec.fills_round.iter().any(|(r, rad, c)| *r == l.history_row(0) && *rad == 5 && *c == p.bg3));
    // 结果 "10" 出现
    assert!(rec.has_text("10"));
}

#[test]
fn qalc_paint_shows_approx_tilde_prefix_and_expression_tail() {
    let mut q = Qalc::new();
    for b in "2pi".bytes() {
        q.key(b);
    }
    let content = rect(0, 0, 672, 560);
    let mut rec = Rec::default();
    paint(&mut rec, &q, content, (0, 0), &pal());
    assert!(rec.texts.iter().any(|t| t.s == "~ "));
    assert!(rec.has_text("6.283185307"));
    // 很长的表达式只显示尾部
    q.clear();
    let long = "1234567890+1234567890+1234567890+1234567890+1234567890+1234567890";
    for b in long.bytes() {
        q.key(b);
    }
    let mut rec2 = Rec::default();
    paint(&mut rec2, &q, content, (0, 0), &pal());
    assert!(rec2.texts.iter().any(|t| t.s.starts_with("+1234567890") || t.s.ends_with("1234567890")));
    assert!(!rec2.has_text(long));
}

#[test]
fn qalc_paint_deg_and_fraction_badges_reflect_state() {
    let mut q = Qalc::new();
    q.toggle_angle();
    q.toggle_style();
    q.set_base(Base::Bin);
    let content = rect(0, 0, 672, 560);
    let mut rec = Rec::default();
    paint(&mut rec, &q, content, (0, 0), &pal());
    assert!(rec.has_text("DEG"));
    assert!(rec.has_text("BIN"));
    assert!(rec.has_text("DEG · BIN · a/b"));
    assert!(rec.has_text("历史 0"));
}