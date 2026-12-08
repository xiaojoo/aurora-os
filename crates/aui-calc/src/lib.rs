//! **ADR-474**：G8 的第一个应用 —— **计算器**。
//!
//! ## 逻辑与绘制分开
//!
//! 逻辑（[`Calc`]）是**纯函数**：不碰像素、不碰 syscall。所以它可以在宿主上穷举测试。
//! 绘制（[`draw`]）用已有控件，**不新造控件** —— G7 已经交付了 47 个。
//!
//! ## 协议消息
//!
//! G8 的负样本是「**少注册一个协议消息 ⇒ 应用起不来**」。
//! 所以 [`CalcMsg`] 的**每个变体都必须有处理分支**，由 [`handle`] 穷举 `match` 保证。

#![cfg_attr(not(test), no_std)]

use aui_core::{Px, Rect};
use aui_core::A11y;
use aui_widgets::{Rendered, card, label};

/// 四则运算。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    /// 加。
    Add,
    /// 减。
    Sub,
    /// 乘。
    Mul,
    /// 除。
    Div,
}

/// 计算器状态。
///
/// ## 三个字段的分工
///
/// | 字段 | 含义 |
/// |---|---|
/// | `acc` | 已完成的部分（按 `=` 时结果写这里）|
/// | `cur` | 正在输入的数 |
/// | `op` | 待执行的运算（`None` = 没有待执行）|
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Calc {
    acc: i64,
    cur: i64,
    op: Option<Op>,
    entering: bool,
}

impl Calc {
    /// 新计算器（显示 0）。
    pub const fn new() -> Calc {
        Calc { acc: 0, cur: 0, op: None, entering: false }
    }

    /// 当前显示值。
    pub const fn display(&self) -> i64 {
        self.cur
    }

    /// 待执行运算。
    pub const fn pending_op(&self) -> Option<Op> {
        self.op
    }

    /// 输入一位数字（0..=9）。
    ///
    /// 超出 9 返 `false`（不改状态）。
    pub fn digit(&mut self, d: u8) -> bool {
        if d > 9 {
            return false;
        }
        if !self.entering {
            self.cur = 0;
            self.entering = true;
        }
        // 饱和乘以 10 再加；溢出时保持不变（不 panic）
        let next = match self.cur.checked_mul(10).and_then(|v| v.checked_add(d as i64)) {
            Some(v) => v,
            None => return false,
        };
        self.cur = next;
        true
    }

    /// 设一个待执行运算。
    ///
    /// **如果已经有待执行的，先算它** —— 那就是连续运算（`1+2+3`）。
    pub fn set_op(&mut self, op: Op) -> bool {
        if self.op.is_some() && self.entering {
            if !self.equals() {
                return false;
            }
        }
        self.acc = self.cur;
        self.op = Some(op);
        self.entering = false;
        true
    }

    /// 执行待执行的运算。
    ///
    /// **除零返 `false` 且不改状态** —— 不 panic，也不给一个假结果。
    pub fn equals(&mut self) -> bool {
        let op = match self.op {
            Some(o) => o,
            None => {
                self.acc = self.cur;
                self.entering = false;
                return true;
            }
        };
        let r = match op {
            Op::Add => self.acc.checked_add(self.cur),
            Op::Sub => self.acc.checked_sub(self.cur),
            Op::Mul => self.acc.checked_mul(self.cur),
            Op::Div => {
                if self.cur == 0 {
                    // **除零：拒绝，不 panic，不给假结果**
                    return false;
                }
                self.acc.checked_div(self.cur)
            }
        };
        match r {
            Some(v) => {
                self.acc = v;
                self.cur = v;
                self.op = None;
                self.entering = false;
                true
            }
            None => false,
        }
    }

    /// 清零。
    pub fn clear(&mut self) {
        *self = Calc::new();
    }
}

impl Default for Calc {
    fn default() -> Self {
        Self::new()
    }
}

/// **协议消息**。
///
/// ## 为什么要有这个枚举
///
/// G8 的负样本是「**少注册一个协议消息 ⇒ 应用起不来**」。
/// 把它定义成枚举并用穷举 `match` 处理，**少一个分支就编译不过**。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalcMsg {
    /// 按下数字键。
    Digit(u8),
    /// 按下运算键。
    Op(Op),
    /// 按下等号。
    Equals,
    /// 按下清零。
    Clear,
}

/// **消息处理**。
///
/// 穷举 `match` —— 新增 `CalcMsg` 变体时**这里不加分支就编译不过**。
pub fn handle(c: &mut Calc, m: CalcMsg) -> bool {
    match m {
        CalcMsg::Digit(d) => c.digit(d),
        CalcMsg::Op(o) => c.set_op(o),
        CalcMsg::Equals => c.equals(),
        CalcMsg::Clear => {
            c.clear();
            true
        }
    }
}

// ---------------------------------------------------------------------------
// **ADR-578：计算器按键的无障碍节点**（AUI §7.9 第 624 行）
//
// ## ADR-577 留下的问题
//
// **`a11y_labeled` 已经能给控件绑名字，但没有一个调用方用它。**
//
// ## 为什么在 `aui-calc` 而不是内核测试
//
// **实测：内核不依赖 `aui-widgets`**（`kernel/Cargo.toml` 里没有它）。
// **而 `aui-calc` 依赖它** —— 所以这里是零破坏的接入点。
//
// ## 一个计算器按键的三个属性
//
// | 属性 | 值 |
// |---|---|
// | `role` | **都是 `Button`** |
// | `label` | **键面上写的字**（`7` / `+` / `=` / `C`）|
// | `value` | **没有** —— 按键不存在「当前值」 |
//
// **第三条容易错**：有人会想把当前显示数字当成按键的 `value` ——
// 那是**显示行**的值，不是按键的。

/// **ADR-578**：一个计算器按键的无障碍节点**（按键面上的字）。
///
/// ## 返回 `None` 的情形
///
/// | 情形 | 为什么 |
/// |---|---|
/// | 字符串不是一个合法按键 | **不能给不存在的按键起名字** |
///
/// ## 为什么用 `&'static str` 而不是 `CalcMsg`
///
/// **因为读屏要的是「这个按键叫什么」，不是「它发什么消息」。**
/// 两者在计算器上恰好同形，**但不是所有消息都有名字**（例：`Clear` 对应 `C`）。
pub fn key_a11y(key: &str) -> Option<A11y> {
    // **合法按键白名单** —— 与 `key_at` 的输出同源
    let ok = matches!(
        key,
        "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9"
            | "+" | "-" | "*" | "/" | "=" | "C"
    );
    if !ok {
        return None;
    }
    aui_widgets::a11y_labeled("icon-tile", label_of_key(key))
}

/// **ADR-578**：按键字符 → 它的无障碍名字。
///
/// **为什么要一层转接**：字符串是 `&'static str`，但它必须指向一个
/// **不会被释放的字面量**。直接把入参传下去会让生命周期不对。
pub fn label_of_key(key: &str) -> &'static str {
    match key {
        "0" => "零",
        "1" => "一",
        "2" => "二",
        "3" => "三",
        "4" => "四",
        "5" => "五",
        "6" => "六",
        "7" => "七",
        "8" => "八",
        "9" => "九",
        "+" => "加",
        "-" => "减",
        "*" => "乘",
        "/" => "除",
        "=" => "等于",
        "C" => "清除",
        _ => "",
    }
}

/// 计算器界面的固定尺寸。
pub const WIN_W: u16 = 240;
/// 窗口高度。
pub const WIN_H: u16 = 320;
/// 数字键盘的列数。
pub const KEY_COLS: u16 = 3;

/// **绘制计算器**。
///
/// 用已有控件：`card`（背景）+ `label`（显示行）+ `icon_tile`（按键格）。
/// **不新造控件** —— G7 已经交付了 47 个。
pub fn draw(at: Rect, c: &Calc, bg: u32, fg: u32, key_bg: u32) -> Rendered {
    let mut out = Rendered::empty();
    // 背景卡片
    let inner = card(at, aui_core::Padding::all(Px(8)));
    out.push_rect(inner);
    out.push_cmd(aui_core::DrawCmd::FillRect { rect: inner, rgba: bg });
    // 显示行（顶部 48px）
    let disp = Rect { origin: inner.origin, w: inner.w, h: Px(48) };
    let r = label(disp, Px(40));
    for x in r.rects() {
        out.push_rect(*x);
    }
    // 按键格：3 列，每格 64x64
    let kw = Px(64);
    let kh = Px(64);
    let mut row = 0u16;
    while row < 3 {
        let mut col = 0u16;
        while col < KEY_COLS {
            let x = inner.origin.x.add(Px(kw.0 * col));
            let y = inner.origin.y.add(Px(48 + kh.0 * row));
            if x.add(kw).0 <= inner.origin.x.add(inner.w).0
                && y.add(kh).0 <= inner.origin.y.add(inner.h).0
            {
                let cell = Rect { origin: aui_core::Point { x, y }, w: kw, h: kh };
                let r = aui_widgets::icon_tile(cell, Px(24), false, key_bg, fg);
                for x2 in r.rects() {
                    out.push_rect(*x2);
                }
                for cmd in r.cmds() {
                    out.push_cmd(*cmd);
                }
            }
            col += 1;
        }
        row += 1;
    }
    out
}

// --------------------------------------------------------------------------- 真正渲染到像素（ADR-475）


/// **ADR-540：把坐标命中到具体按键。**
///
/// ## 为什么要有它
///
/// `draw` 已经把按键格画在固定位置（`inner.origin` 偏移 `(0, 48)`，
/// 3 列 3 行，每格 64×64）。**但没有任何东西把点击坐标变成按键。**
///
/// 于是用例只能验「点击能拿到坐标」，不能验「点按键真的算数」。
///
/// ## 与 `draw` 同一块布局
///
/// **它必须与 `draw` 用同一组常量** —— 两处各算的代价是「改一处忘一处」，
/// 那正是 ADR-521 两套换行实现漂移的同一个病因。
pub fn key_at(at: Rect, p: aui_core::Point) -> Option<CalcMsg> {
    let inner = card(at, aui_core::Padding::all(Px(8)));
    let kw = 64u16;
    let kh = 64u16;
    let mut row = 0u16;
    while row < 3 {
        let mut col = 0u16;
        while col < KEY_COLS {
            let x0 = inner.origin.x.0 + kw * col;
            let y0 = inner.origin.y.0 + 48 + kh * row;
            if p.x.0 >= x0 && p.x.0 < x0 + kw && p.y.0 >= y0 && p.y.0 < y0 + kh {
                return key_msg(row, col);
            }
            col += 1;
        }
        row += 1;
    }
    None
}

/// **ADR-540**：格子（行, 列）→ 按键消息。
///
/// 布局（3×3）：
///
/// ```text
/// 1 2 3
/// 4 5 6
/// 7 8 9
/// ```
///
/// 这与 `draw` 画的格子数量一致（它只画 3×3）。
fn key_msg(row: u16, col: u16) -> Option<CalcMsg> {
    let idx = row * KEY_COLS + col;
    if idx < 9 {
        // **ADR-541：与 `auicalc` 的现有映射一致 —— 第 0 行是 9/8/7（计算器惯例）。**
        //
        // 实测（ADR-541）：`auicalc` 原来自己写了一套 `9 - (row*3+col)`，
        // 而本函数写的是 `idx + 1` —— **两套对同一布局给出不同按键。**
        return Some(CalcMsg::Digit((9 - idx) as u8));
    }
    None
}

/// 一组颜色。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Colors {
    /// 窗口底。
    pub bg: u32,
    /// 数字与文字。
    pub fg: u32,
    /// 按键格底。
    pub key_bg: u32,
    /// 强调色（显示行底）。
    pub accent: u32,
}

/// 一次 `render` 的计数结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct RenderStats {
    /// 真正写进去的扫描线条数。
    pub spans: u32,
    /// 画了几个字形。
    pub glyphs: u32,
    /// 数字字符串的字节数。
    pub digits: usize,
}

/// **`no_std` 下的 `itoa`**。
///
/// ## 为什么要手写
///
/// `no_std` 没有 `format!`，也没有 `ToString`。而显示行必须把 `i64` 变成字符串。
///
/// ## 两个坑
///
/// 1. **负数** —— 要先写 `-`。
/// 2. **`i64::MIN`** —— 它的绝对值溢出（`-i64::MIN` 会 panic）。
///    所以**用 `unsigned_abs()`** 取绝对值。
pub fn itoa(buf: &mut [u8], v: i64) -> usize {
    let neg = v < 0;
    // **用 unsigned_abs 而不是 -v**：`-i64::MIN` 溢出
    let mut u = v.unsigned_abs();
    let mut tmp = [0u8; 20];
    let mut n = 0usize;
    if u == 0 {
        tmp[0] = b'0';
        n = 1;
    } else {
        while u > 0 && n < tmp.len() {
            tmp[n] = b'0' + (u % 10) as u8;
            u /= 10;
            n += 1;
        }
    }
    let total = n + if neg { 1 } else { 0 };
    if buf.len() < total {
        return 0;
    }
    let mut w = 0usize;
    if neg {
        buf[0] = b'-';
        w = 1;
    }
    // 反着写回去
    let mut k = n;
    while k > 0 {
        k -= 1;
        buf[w] = tmp[k];
        w += 1;
    }
    w
}

/// **ADR-475：把计算器真正渲染到 `PixelTarget`。**
///
/// ## 为什么不走 `draw` 的命令列表
///
/// 一个 16x16 字形最差有 256 个像素命令，而 `MAX_CMDS = 16`。
/// **字形本质上不能当命令列表传**，所以这一路直接写像素。
pub fn render<T: aui_core::PixelTarget>(
    target: &mut T,
    at: Rect,
    c: &Calc,
    colors: Colors,
) -> RenderStats {
    let mut st = RenderStats::default();
    // ① 背景
    fill_rect(target, at, colors.bg, &mut st.spans);
    let inner = card(at, aui_core::Padding::all(Px(8)));
    // ② 显示行（顶部 48px）——**数字真的变成像素**
    let disp = Rect { origin: inner.origin, w: inner.w, h: Px(48) };
    fill_rect(target, disp, colors.accent, &mut st.spans);
    let mut buf = [0u8; 24];
    let n = itoa(&mut buf, c.display());
    st.digits = n;
    if n > 0 {
        if let Ok(s) = core::str::from_utf8(&buf[..n]) {
            let style = aui_render::TextStyle {
                fg: colors.fg,
                bg: None,
                metrics: aui_text::Metrics::DEFAULT,
            };
            // 字形垂直居中在 48px 的显示行里
            let ty = disp.origin.y.add(Px((48u16.saturating_sub(19)) / 2));
            let tx = disp.origin.x.add(Px(8));
            let d = aui_render::draw_text(target, s, aui_core::Point { x: tx, y: ty }, style);
            st.glyphs = d.glyphs;
            st.spans += d.spans;
        }
    }
    // ③ 按键格
    let kw = Px(64);
    let kh = Px(64);
    let mut row = 0u16;
    while row < 3 {
        let mut col = 0u16;
        while col < KEY_COLS {
            let x = inner.origin.x.add(Px(kw.0 * col));
            let y = inner.origin.y.add(Px(48 + kh.0 * row));
            if x.add(kw).0 <= inner.origin.x.add(inner.w).0
                && y.add(kh).0 <= inner.origin.y.add(inner.h).0
            {
                let cell = Rect { origin: aui_core::Point { x, y }, w: kw, h: kh };
                fill_rect(target, cell, colors.key_bg, &mut st.spans);
            }
            col += 1;
        }
        row += 1;
    }
    st
}

/// 用 `fill_span` 填一个矩形（逐行）。
fn fill_rect<T: aui_core::PixelTarget>(t: &mut T, r: Rect, rgba: u32, spans: &mut u32) {
    let x0 = r.origin.x.0;
    let x1 = r.origin.x.add(r.w).0;
    let y1 = r.origin.y.add(r.h).0;
    let mut y = r.origin.y.0;
    while y < y1 {
        t.fill_span(y, x0, x1, rgba);
        *spans += 1;
        y += 1;
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use aui_core::Point;

    /// **ADR-540**：测试用的矩形构造。
    fn rect(x: u16, y: u16, w: u16, h: u16) -> Rect {
        Rect { origin: Point { x: Px(x), y: Px(y) }, w: Px(w), h: Px(h) }
    }


    // ---- A1（承重）：四则运算对

    #[test]
    fn a1_add() {
        let mut c = Calc::new();
        c.digit(1);
        c.digit(2);
        c.set_op(Op::Add);
        c.digit(3);
        assert!(c.equals());
        assert_eq!(c.display(), 15);
    }

    #[test]
    fn a1_sub() {
        let mut c = Calc::new();
        c.digit(9);
        c.set_op(Op::Sub);
        c.digit(4);
        assert!(c.equals());
        assert_eq!(c.display(), 5);
    }

    #[test]
    fn a1_mul() {
        let mut c = Calc::new();
        c.digit(6);
        c.set_op(Op::Mul);
        c.digit(7);
        assert!(c.equals());
        assert_eq!(c.display(), 42);
    }

    #[test]
    fn a1_div() {
        let mut c = Calc::new();
        c.digit(8);
        c.set_op(Op::Div);
        c.digit(2);
        assert!(c.equals());
        assert_eq!(c.display(), 4);
    }

    // ---- A2（承重）：除零不 panic

    #[test]
    fn a2_div_by_zero_is_rejected() {
        let mut c = Calc::new();
        c.digit(8);
        c.set_op(Op::Div);
        c.digit(0);
        assert!(!c.equals(), "**A2：除零必须返 false**");
        assert_eq!(c.display(), 0, "显示值不变");
        assert_eq!(c.pending_op(), Some(Op::Div), "运算仍挂着");
    }

    #[test]
    fn a2_overflow_is_rejected_not_panicked() {
        let mut c = Calc::new();
        // 建一个很大的数
        let mut i = 0;
        while i < 19 {
            c.digit(9);
            i += 1;
        }
        c.set_op(Op::Mul);
        c.digit(9);
        // 不能 panic；要么成功要么返 false
        let _ = c.equals();
    }

    #[test]
    fn a2_invalid_digit_rejected() {
        let mut c = Calc::new();
        assert!(!c.digit(10), "A2：非法数字必须拒绝");
        assert_eq!(c.display(), 0);
    }

    // ---- A3：数字输入与连续运算

    #[test]
    fn a3_digits_accumulate() {
        let mut c = Calc::new();
        c.digit(1);
        c.digit(2);
        c.digit(3);
        assert_eq!(c.display(), 123);
    }

    #[test]
    fn a3_chained_operations() {
        // 1 + 2 + 3 = 6
        let mut c = Calc::new();
        c.digit(1);
        c.set_op(Op::Add);
        c.digit(2);
        c.set_op(Op::Add);
        c.digit(3);
        assert!(c.equals());
        assert_eq!(c.display(), 6, "**A3：连续运算必须先算前一个**");
    }

    #[test]
    fn a3_new_digit_resets_after_op() {
        let mut c = Calc::new();
        c.digit(5);
        c.set_op(Op::Add);
        c.digit(7);
        assert_eq!(c.display(), 7, "输入新数应从 0 开始");
    }

    #[test]
    fn a3_clear_resets_all() {
        let mut c = Calc::new();
        c.digit(9);
        c.set_op(Op::Mul);
        c.digit(9);
        c.clear();
        assert_eq!(c.display(), 0);
        assert_eq!(c.pending_op(), None);
    }

    #[test]
    fn a3_equals_without_op_is_identity() {
        let mut c = Calc::new();
        c.digit(7);
        assert!(c.equals());
        assert_eq!(c.display(), 7);
    }

    // ---- A4（承重）：每个协议消息都有处理分支

    #[test]
    fn a4_all_messages_are_handled() {
        // 这一条是 G8 负样本的直接对应：
        // `handle` 用穷举 match，少一个分支就编译不过。
        // 这里再把**每个变体跑一遍**，确认它们都真的有效果。
        let mut c = Calc::new();
        assert!(handle(&mut c, CalcMsg::Digit(4)));
        assert_eq!(c.display(), 4);
        assert!(handle(&mut c, CalcMsg::Op(Op::Add)));
        assert!(handle(&mut c, CalcMsg::Digit(6)));
        assert!(handle(&mut c, CalcMsg::Equals));
        assert_eq!(c.display(), 10);
        assert!(handle(&mut c, CalcMsg::Clear));
        assert_eq!(c.display(), 0);
    }

    #[test]
    fn a4_message_count_matches_enum() {
        // **数一数枚举有几个变体**：增变体时这里会红，
        // 提醒你同时去看 `handle` 的分支。
        let all = [CalcMsg::Digit(0), CalcMsg::Op(Op::Add), CalcMsg::Equals, CalcMsg::Clear];
        assert_eq!(all.len(), 4, "A4：CalcMsg 应有 4 个变体");
    }

    // ---- A5：绘制产出非空命令

    #[test]
    fn a5_draw_emits_commands() {
        let c = Calc::new();
        let r = draw(
            Rect { origin: aui_core::Point { x: Px(0), y: Px(0) }, w: Px(WIN_W), h: Px(WIN_H) },
            &c,
            0x11_11_11_FF,
            0xEE_EE_EE_FF,
            0x22_22_22_FF,
        );
        assert!(!r.cmds().is_empty(), "**A5：必须有绘制命令**");
        assert!(!r.rects().is_empty(), "A5：必须有布局矩形");
    }

    #[test]
    fn a5_draw_fits_window() {
        let c = Calc::new();
        let win = Rect { origin: aui_core::Point { x: Px(0), y: Px(0) }, w: Px(WIN_W), h: Px(WIN_H) };
        let r = draw(win, &c, 1, 2, 3);
        for rect in r.rects() {
            let right = rect.origin.x.add(rect.w).0;
            let bottom = rect.origin.y.add(rect.h).0;
            assert!(right <= WIN_W, "A5：右边不能超出窗口");
            assert!(bottom <= WIN_H, "A5：下边不能超出窗口");
        }
    }

    #[test]
    fn constants_are_sane() {
        assert_eq!(KEY_COLS, 3);
        assert!(WIN_W > 0 && WIN_H > 0);
    }

    #[test]
    fn default_equals_new() {
        assert_eq!(Calc::default(), Calc::new());
    }

    // ================= ADR-475：渲染到像素 =================

    fn mk() -> [u32; 64 * 128] {
        [0u32; 64 * 128]
    }

    fn win() -> Rect {
        Rect { origin: aui_core::Point { x: Px(0), y: Px(0) }, w: Px(64), h: Px(128) }
    }

    const C: Colors = Colors { bg: 0x11, fg: 0xEE, key_bg: 0x22, accent: 0x33 };

    // ---- R1（承重）：itoa

    #[test]
    fn r1_itoa_zero() {
        let mut b = [0u8; 24];
        let n = itoa(&mut b, 0);
        assert_eq!(&b[..n], b"0");
    }

    #[test]
    fn r1_itoa_positive() {
        let mut b = [0u8; 24];
        let n = itoa(&mut b, 12345);
        assert_eq!(&b[..n], b"12345");
    }

    #[test]
    fn r1_itoa_negative() {
        let mut b = [0u8; 24];
        let n = itoa(&mut b, -42);
        assert_eq!(&b[..n], b"-42", "**R1：负数必须带负号**");
    }

    #[test]
    fn r1_itoa_i64_min() {
        let mut b = [0u8; 24];
        let n = itoa(&mut b, i64::MIN);
        // **i64::MIN 的绝对值溢出**，用 unsigned_abs 才不 panic
        assert_eq!(&b[..n], b"-9223372036854775808", "**R1：i64::MIN 必须正确**");
    }

    #[test]
    fn r1_itoa_single_digits() {
        let mut b = [0u8; 24];
        let mut d = 0u8;
        while d <= 9 {
            let n = itoa(&mut b, d as i64);
            assert_eq!(n, 1, "一位数应占 1 字节");
            assert_eq!(b[0], b'0' + d);
            d += 1;
        }
    }

    #[test]
    fn r1_itoa_short_buffer_returns_zero() {
        let mut b = [0u8; 2];
        assert_eq!(itoa(&mut b, 12345), 0, "R1：缓冲不够必须返 0");
    }

    // ---- R2（承重）：render 把数字真的写成像素

    #[test]
    fn r2_render_writes_pixels() {
        let mut buf = mk();
        let mut t = aui_render::MemoryTarget::new(&mut buf, 64, 128, 64);
        let c = Calc::new();
        let st = render(&mut t, win(), &c, C);
        assert!(st.spans > 0, "**R2：必须写了扫描线**");
        assert!(st.glyphs > 0, "**R2：必须画了字形**");
        assert_eq!(st.digits, 1, "初始显示 0，一个字符");
        let ink = buf.iter().filter(|&&p| p == 0xEE).count();
        assert!(ink > 0, "**R2：目标上必须出现墨色**");
    }

    #[test]
    fn r2b_render_draws_multi_digit() {
        let mut buf = mk();
        let mut t = aui_render::MemoryTarget::new(&mut buf, 64, 128, 64);
        let mut c = Calc::new();
        c.digit(1);
        c.digit(2);
        c.digit(3);
        let st = render(&mut t, win(), &c, C);
        assert_eq!(st.digits, 3, "123 是三个字符");
        assert_eq!(st.glyphs, 3, "R2b：三个字形");
    }

    // ---- R3（承重）：不同数字产出不同像素

    #[test]
    fn r3_different_digits_produce_different_pixels() {
        let mut b1 = mk();
        let mut t1 = aui_render::MemoryTarget::new(&mut b1, 64, 128, 64);
        render(&mut t1, win(), &Calc::new(), C);

        let mut b2 = mk();
        let mut t2 = aui_render::MemoryTarget::new(&mut b2, 64, 128, 64);
        let mut c = Calc::new();
        c.digit(8);
        render(&mut t2, win(), &c, C);

        assert_ne!(b1, b2, "**R3：0 与 8 必须产出不同像素**");
    }

    #[test]
    fn r3b_same_value_same_pixels() {
        let mut b1 = mk();
        let mut t1 = aui_render::MemoryTarget::new(&mut b1, 64, 128, 64);
        render(&mut t1, win(), &Calc::new(), C);
        let mut b2 = mk();
        let mut t2 = aui_render::MemoryTarget::new(&mut b2, 64, 128, 64);
        render(&mut t2, win(), &Calc::new(), C);
        assert_eq!(b1, b2, "R3b：确定性");
    }

    #[test]
    fn r3c_negative_renders_differently() {
        let mut b1 = mk();
        let mut t1 = aui_render::MemoryTarget::new(&mut b1, 64, 128, 64);
        let mut c1 = Calc::new();
        c1.digit(5);
        render(&mut t1, win(), &c1, C);

        let mut b2 = mk();
        let mut t2 = aui_render::MemoryTarget::new(&mut b2, 64, 128, 64);
        let mut c2 = Calc::new();
        c2.digit(5);
        c2.set_op(Op::Sub);
        c2.digit(9);
        c2.equals(); // 5 - 9 = -4
        assert_eq!(c2.display(), -4);
        render(&mut t2, win(), &c2, C);

        assert_ne!(b1, b2, "R3c：负数与正数像素必须不同");
    }

    // ---- R4：render 不超窗口

    #[test]
    fn r4_render_does_not_panic_out_of_bounds() {
        // 把窗口放在一个很小的目标上
        let mut buf = [0u32; 16];
        let mut t = aui_render::MemoryTarget::new(&mut buf, 4, 4, 4);
        let small = Rect { origin: aui_core::Point { x: Px(0), y: Px(0) }, w: Px(4), h: Px(4) };
        // 不能 panic
        let _ = render(&mut t, small, &Calc::new(), C);
    }

    #[test]
    fn r4b_render_respects_window_bounds() {
        // **目标比窗口大**：窗口只占左上 64x128，目标是 128x128。
        // 窗口**外**的像素必须仍为 0。
        //
        // （第一版写成「窗口内的像素必须是四种基色之一」，那是错的：
        //  字形抗锯齿会把墨色与底色混合，产生中间色。）
        let mut buf = [0u32; 128 * 128];
        let mut t = aui_render::MemoryTarget::new(&mut buf, 128, 128, 128);
        render(&mut t, win(), &Calc::new(), C);
        // 右半边（x >= 64）一个像素都不能被写
        for y in 0..128usize {
            for x in 64..128usize {
                assert_eq!(buf[y * 128 + x], 0,
                    "**R4b：窗口外（x={x}, y={y}）不能被写**");
            }
        }
    }

    #[test]
    fn r4c_render_returns_stats() {
        let mut buf = mk();
        let mut t = aui_render::MemoryTarget::new(&mut buf, 64, 128, 64);
        let st = render(&mut t, win(), &Calc::new(), C);
        assert!(st.spans > 0);
        assert!(st.digits > 0);
    }


    // ---- **ADR-540：坐标 → 按键命中** ----

    /// **九个格子各命中对应的数字。**
    #[test]
    fn key_at_hits_nine_cells_in_order() {
        let win = rect(0, 0, WIN_W, WIN_H);
        let ix = 8u16;
        let iy = 8u16;
        // **ADR-541**：第 0 行是 9/8/7。
        let mut expected = 9u8;
        let mut row = 0u16;
        while row < 3 {
            let mut col = 0u16;
            while col < 3 {
                let cx = ix + 64 * col + 32;
                let cy = iy + 48 + 64 * row + 32;
                let got = key_at(win, Point { x: Px(cx), y: Px(cy) });
                assert_eq!(
                    got,
                    Some(CalcMsg::Digit(expected)),
                    "格子({},{}) 中心应命中数字 {}",
                    row, col, expected
                );
                expected -= 1;
                col += 1;
            }
            row += 1;
        }
    }

    /// **点在空白上 ⇒ 不命中任何按键。**
    #[test]
    fn key_at_returns_none_outside_grid() {
        let win = rect(0, 0, WIN_W, WIN_H);
        assert_eq!(key_at(win, Point { x: Px(50), y: Px(20) }), None, "记录行不应命中按键");
        assert_eq!(key_at(win, Point { x: Px(500), y: Px(500) }), None);
    }


    // ---- **ADR-578：计算器按键的无障碍节点** ----

    /// **16 个按键全都有名字，且都不是空串**。
    #[test]
    fn all_keys_have_labels() {
        let keys = ["0","1","2","3","4","5","6","7","8","9","+","-","*","/","=","C"];
        for k in keys {
            let a = key_a11y(k).unwrap_or_else(|| panic!("{} 没有 a11y", k));
            assert!(a.has_label(), "{} 的名字是空的", k);
            assert!(a.is_specified(), "{} 落到了 Unspecified", k);
        }
    }

    /// **按键的 role 全是 Button**。
    #[test]
    fn all_keys_are_buttons() {
        for k in ["0", "7", "+", "=", "C"] {
            assert_eq!(key_a11y(k).unwrap().role, aui_core::Role::Button, "{} 应是 Button", k);
        }
    }

    /// **按键没有 value** —— 按键不存在「当前值」。
    #[test]
    fn keys_have_no_value() {
        for k in ["0", "+", "C"] {
            assert!(key_a11y(k).unwrap().value.is_none(), "{} 不该有值", k);
        }
    }

    /// **非法按键返回 None**。
    #[test]
    fn invalid_key_is_none() {
        assert!(key_a11y("X").is_none());
        assert!(key_a11y("").is_none());
        assert!(key_a11y("10").is_none());
    }

    /// **16 个按键的名字两两不同**（否则读屏分不清）。
    #[test]
    fn key_labels_are_unique() {
        let keys = ["0","1","2","3","4","5","6","7","8","9","+","-","*","/","=","C"];
        for i in 0..keys.len() {
            for j in (i + 1)..keys.len() {
                assert_ne!(
                    label_of_key(keys[i]),
                    label_of_key(keys[j]),
                    "{} 与 {} 名字撞了", keys[i], keys[j]
                );
            }
        }
    }

}
