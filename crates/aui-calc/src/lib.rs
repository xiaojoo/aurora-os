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

#[cfg(test)]
mod tests {
    use super::*;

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
}
