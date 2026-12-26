//! **ADR-868**：参考 Qalculate! GTK 重新实现 AUI 计算器 —— 独立可插拔 crate `aui-qalc`。
//!
//! - `no_std`、零堆、零 `unsafe`，只依赖 `aui-core`；目录可整体删除。
//! - 模型：表达式输入、Qalculate 风格解析/实时求值、科学函数、常量、`ans`/`x` 变量、
//!   十进制/十六进制/二进制/八进制结果、普通/分数显示、RAD/DEG、历史记录与 `STO`。
//! - 界面（`ui` 模块）：顶部模式条、表达式框、解析状态行、大结果区、可折叠历史面板、
//!   左侧科学键盘（5×5）+ 右侧数字键盘（4×5）。

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![allow(missing_docs)]

use aui_core::Rect;

pub mod ui;
#[cfg(test)]
mod tests;

pub use ui::{paint, CalcDraw, Hit, Palette, TextAlign};

/// 表达式缓冲上限。
pub const EXPR_CAP: usize = 96;
/// 历史记录容量。
pub const HISTORY_CAP: usize = 24;
/// 结果缓冲上限。
pub const RESULT_CAP: usize = 40;
/// 状态行缓冲上限。
pub const STATUS_CAP: usize = 48;
/// 左侧科学键盘按键数（5×5）。
pub const LEFT_KEY_COUNT: usize = 25;
/// 右侧数字键盘按键数（4×5）。
pub const RIGHT_KEY_COUNT: usize = 20;
/// 总按键数。
pub const KEY_COUNT: usize = LEFT_KEY_COUNT + RIGHT_KEY_COUNT;

const LN2: f64 = core::f64::consts::LN_2;
const PI: f64 = core::f64::consts::PI;
const E: f64 = core::f64::consts::E;

/// 结果进制。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Base {
    Dec,
    Hex,
    Bin,
    Oct,
}

impl Base {
    pub const fn label(self) -> &'static str {
        match self {
            Base::Dec => "DEC",
            Base::Hex => "HEX",
            Base::Bin => "BIN",
            Base::Oct => "OCT",
        }
    }

    pub const fn next(self) -> Base {
        match self {
            Base::Dec => Base::Hex,
            Base::Hex => Base::Bin,
            Base::Bin => Base::Oct,
            Base::Oct => Base::Dec,
        }
    }

    const fn radix(self) -> u32 {
        match self {
            Base::Dec => 10,
            Base::Hex => 16,
            Base::Bin => 2,
            Base::Oct => 8,
        }
    }
}

/// 三角函数角度模式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AngleMode {
    Rad,
    Deg,
}

impl AngleMode {
    pub const fn label(self) -> &'static str {
        match self {
            AngleMode::Rad => "RAD",
            AngleMode::Deg => "DEG",
        }
    }

    pub const fn toggle(self) -> AngleMode {
        match self {
            AngleMode::Rad => AngleMode::Deg,
            AngleMode::Deg => AngleMode::Rad,
        }
    }
}

/// 结果格式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResultStyle {
    Normal,
    Fraction,
}

/// 计算错误（全部为静态文案，无堆）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalcError {
    Syntax,
    UnknownName,
    UnknownFunc,
    Arity,
    DivZero,
    Domain,
    Overflow,
}

impl CalcError {
    pub const fn message(self) -> &'static str {
        match self {
            CalcError::Syntax => "语法错误",
            CalcError::UnknownName => "未知名称",
            CalcError::UnknownFunc => "未知函数",
            CalcError::Arity => "参数个数错误",
            CalcError::DivZero => "除数不能为零",
            CalcError::Domain => "数学定义域错误",
            CalcError::Overflow => "数值溢出",
        }
    }
}

/// 键盘按键动作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyAct {
    Insert(&'static str),
    Clear,
    Backspace,
    Equals,
    Store,
    Negate,
}

/// 按键视觉分类。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyStyle {
    Num,
    Fn,
    Op,
    Eq,
    Util,
}

/// 一个按键定义。
#[derive(Clone, Copy, Debug)]
pub struct KeyDef {
    pub label: &'static str,
    pub act: KeyAct,
    pub style: KeyStyle,
}

const fn key(label: &'static str, act: KeyAct, style: KeyStyle) -> KeyDef {
    KeyDef { label, act, style }
}

use KeyAct::{Backspace as KDel, Clear as KClear, Equals as KEq, Insert as KIns, Negate as KNeg, Store as KSto};
use KeyStyle::{Eq as SEq, Fn as SFn, Num as SNum, Op as SOp, Util as SUt};

/// 左 5×5 科学键盘 + 右 4×5 数字键盘。
pub static KEYS: [KeyDef; KEY_COUNT] = [
    // 左：sin cos tan ln log
    key("sin", KIns("sin("), SFn),
    key("cos", KIns("cos("), SFn),
    key("tan", KIns("tan("), SFn),
    key("ln", KIns("ln("), SFn),
    key("log", KIns("log("), SFn),
    // asin acos atan exp sqrt
    key("asin", KIns("asin("), SFn),
    key("acos", KIns("acos("), SFn),
    key("atan", KIns("atan("), SFn),
    key("exp", KIns("exp("), SFn),
    key("sqrt", KIns("sqrt("), SFn),
    // x^2 x^3 x^y abs 1/x
    key("x^2", KIns("^2"), SFn),
    key("x^3", KIns("^3"), SFn),
    key("x^y", KIns("^"), SFn),
    key("abs", KIns("abs("), SFn),
    key("1/x", KIns("1/"), SFn),
    // pi e phi ans mod
    key("pi", KIns("pi"), SFn),
    key("e", KIns("e"), SFn),
    key("phi", KIns("phi"), SFn),
    key("ans", KIns("ans"), SFn),
    key("mod", KIns(" mod "), SFn),
    // ( ) x +/-? 这里放括号、变量、阶乘、百分号
    key("(", KIns("("), SUt),
    key(")", KIns(")"), SUt),
    key("x", KIns("x"), SUt),
    key("n!", KIns("!"), SUt),
    key("%", KIns("%"), SUt),
    // 右：7 8 9 ÷
    key("7", KIns("7"), SNum),
    key("8", KIns("8"), SNum),
    key("9", KIns("9"), SNum),
    key("÷", KIns("/"), SOp),
    // 4 5 6 ×
    key("4", KIns("4"), SNum),
    key("5", KIns("5"), SNum),
    key("6", KIns("6"), SNum),
    key("×", KIns("*"), SOp),
    // 1 2 3 −
    key("1", KIns("1"), SNum),
    key("2", KIns("2"), SNum),
    key("3", KIns("3"), SNum),
    key("−", KIns("-"), SOp),
    // 0 . +/-
    key("0", KIns("0"), SNum),
    key(".", KIns("."), SNum),
    key("+/-", KNeg, SUt),
    key("+", KIns("+"), SOp),
    // DEL AC STO =
    key("DEL", KDel, SUt),
    key("AC", KClear, SUt),
    key("STO", KSto, SUt),
    key("=", KEq, SEq),
];

/// 一条历史记录。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HistoryEntry {
    expr: [u8; EXPR_CAP],
    expr_len: u8,
    result: [u8; RESULT_CAP],
    result_len: u8,
}

impl HistoryEntry {
    const EMPTY: HistoryEntry = HistoryEntry {
        expr: [0; EXPR_CAP],
        expr_len: 0,
        result: [0; RESULT_CAP],
        result_len: 0,
    };

    pub fn expr(&self) -> &str {
        core::str::from_utf8(&self.expr[..usize::from(self.expr_len)]).unwrap_or("")
    }

    pub fn result(&self) -> &str {
        core::str::from_utf8(&self.result[..usize::from(self.result_len)]).unwrap_or("")
    }
}

/// Qalculate 风格计算器状态机（固定容量，零堆）。
#[derive(Clone, Copy, Debug)]
pub struct Qalc {
    expr: [u8; EXPR_CAP],
    expr_len: usize,
    result: [u8; RESULT_CAP],
    result_len: usize,
    result_value: f64,
    approx: bool,
    error: Option<CalcError>,
    status: [u8; STATUS_CAP],
    status_len: usize,
    ans: f64,
    x: f64,
    angle: AngleMode,
    base: Base,
    style: ResultStyle,
    history_open: bool,
    history: [HistoryEntry; HISTORY_CAP],
    hist_len: usize,
    hist_pos: usize,
    key_flash: i8,
}

impl Qalc {
    pub const fn new() -> Qalc {
        let mut result = [0u8; RESULT_CAP];
        result[0] = b'0';
        Qalc {
            expr: [0; EXPR_CAP],
            expr_len: 0,
            result,
            result_len: 1,
            result_value: 0.0,
            approx: false,
            error: None,
            status: [0; STATUS_CAP],
            status_len: 0,
            ans: 0.0,
            x: 2.0,
            angle: AngleMode::Rad,
            base: Base::Dec,
            style: ResultStyle::Normal,
            history_open: true,
            history: [HistoryEntry::EMPTY; HISTORY_CAP],
            hist_len: 0,
            hist_pos: 0,
            key_flash: -1,
        }
    }

    pub fn expr(&self) -> &str {
        core::str::from_utf8(&self.expr[..self.expr_len]).unwrap_or("")
    }

    pub fn result(&self) -> &str {
        core::str::from_utf8(&self.result[..self.result_len]).unwrap_or("")
    }

    pub fn status(&self) -> &str {
        core::str::from_utf8(&self.status[..self.status_len]).unwrap_or("")
    }

    pub const fn error(&self) -> Option<CalcError> {
        self.error
    }

    pub const fn is_approx(&self) -> bool {
        self.approx
    }

    pub const fn angle(&self) -> AngleMode {
        self.angle
    }

    pub const fn base(&self) -> Base {
        self.base
    }

    pub const fn result_style(&self) -> ResultStyle {
        self.style
    }

    pub const fn history_open(&self) -> bool {
        self.history_open
    }

    pub const fn history_len(&self) -> usize {
        self.hist_len
    }

    pub const fn ans(&self) -> f64 {
        self.ans
    }

    pub const fn x_value(&self) -> f64 {
        self.x
    }

    pub const fn last_key(&self) -> i8 {
        self.key_flash
    }

    /// 历史记录（0 = 最旧）。
    pub fn history_entry(&self, i: usize) -> Option<&HistoryEntry> {
        if i < self.hist_len {
            Some(&self.history[i])
        } else {
            None
        }
    }

    pub fn set_angle(&mut self, angle: AngleMode) -> bool {
        if self.angle == angle {
            return false;
        }
        self.angle = angle;
        self.refresh();
        true
    }

    pub fn toggle_angle(&mut self) -> bool {
        self.angle = self.angle.toggle();
        self.refresh();
        true
    }

    pub fn set_base(&mut self, base: Base) -> bool {
        if self.base == base {
            return false;
        }
        self.base = base;
        self.refresh();
        true
    }

    pub fn cycle_base(&mut self) -> bool {
        self.base = self.base.next();
        self.refresh();
        true
    }

    pub fn set_style(&mut self, style: ResultStyle) -> bool {
        if self.style == style {
            return false;
        }
        self.style = style;
        self.refresh();
        true
    }

    pub fn toggle_style(&mut self) -> bool {
        self.style = match self.style {
            ResultStyle::Normal => ResultStyle::Fraction,
            ResultStyle::Fraction => ResultStyle::Normal,
        };
        self.refresh();
        true
    }

    pub fn toggle_history(&mut self) -> bool {
        self.history_open = !self.history_open;
        true
    }

    pub fn clear(&mut self) -> bool {
        self.expr_len = 0;
        self.hist_pos = 0;
        self.key_flash = -1;
        self.clear_status();
        self.refresh();
        true
    }

    fn clear_status(&mut self) {
        self.status_len = 0;
    }

    fn set_status_str(&mut self, s: &str) {
        let b = s.as_bytes();
        let n = b.len().min(STATUS_CAP);
        self.status[..n].copy_from_slice(&b[..n]);
        self.status_len = n;
    }

    fn set_status_x(&mut self) {
        let mut tmp = [0u8; RESULT_CAP];
        let n = fmt_result(self.x, Base::Dec, ResultStyle::Normal, &mut tmp);
        let mut buf = [0u8; STATUS_CAP];
        let mut l = 0usize;
        push(&mut buf, &mut l, "x = ");
        if let Ok(s) = core::str::from_utf8(&tmp[..n]) {
            push(&mut buf, &mut l, s);
        }
        if let Ok(s) = core::str::from_utf8(&buf[..l]) {
            self.set_status_str(s);
        }
    }

    fn insert_bytes(&mut self, bytes: &[u8]) -> bool {
        if bytes.is_empty() {
            return false;
        }
        let mut b = bytes;
        if self.expr_len == 0 && b.first() == Some(&b' ') {
            b = &b[1..];
        }
        if self.expr_len + b.len() > EXPR_CAP {
            return false;
        }
        self.expr[self.expr_len..self.expr_len + b.len()].copy_from_slice(b);
        self.expr_len += b.len();
        self.hist_pos = 0;
        self.clear_status();
        self.refresh();
        true
    }

    fn backspace(&mut self) -> bool {
        if self.expr_len == 0 {
            return false;
        }
        self.expr_len -= 1;
        self.hist_pos = 0;
        self.clear_status();
        self.refresh();
        true
    }

    fn negate(&mut self) -> bool {
        if self.expr_len > 0 && self.expr[0] == b'-' {
            for i in 0..self.expr_len - 1 {
                self.expr[i] = self.expr[i + 1];
            }
            self.expr_len -= 1;
        } else {
            if self.expr_len + 1 > EXPR_CAP {
                return false;
            }
            for i in (0..self.expr_len).rev() {
                self.expr[i + 1] = self.expr[i];
            }
            self.expr[0] = b'-';
            self.expr_len += 1;
        }
        self.hist_pos = 0;
        self.clear_status();
        self.refresh();
        true
    }

    /// 把当前表达式写入历史并提交为 `ans`。
    pub fn commit(&mut self) -> bool {
        if self.error.is_some() || self.expr_len == 0 {
            return false;
        }
        let value = self.result_value;
        let mut entry = HistoryEntry::EMPTY;
        let en = self.expr_len.min(EXPR_CAP);
        entry.expr[..en].copy_from_slice(&self.expr[..en]);
        entry.expr_len = en as u8;
        let rn = self.result_len.min(RESULT_CAP);
        entry.result[..rn].copy_from_slice(&self.result[..rn]);
        entry.result_len = rn as u8;
        if self.hist_len == HISTORY_CAP {
            for i in 1..HISTORY_CAP {
                self.history[i - 1] = self.history[i];
            }
            self.history[HISTORY_CAP - 1] = entry;
        } else {
            self.history[self.hist_len] = entry;
            self.hist_len += 1;
        }
        self.hist_pos = 0;
        self.ans = value;
        self.set_status_str("已加入历史");
        true
    }

    fn store_x(&mut self) -> bool {
        if self.error.is_some() {
            return false;
        }
        self.x = self.result_value;
        self.set_status_x();
        true
    }

    fn load_history_expr(&mut self, idx: usize) -> bool {
        if idx >= self.hist_len {
            return false;
        }
        let e = self.history[idx];
        let n = usize::from(e.expr_len).min(EXPR_CAP);
        self.expr[..n].copy_from_slice(&e.expr[..n]);
        self.expr_len = n;
        self.clear_status();
        self.refresh();
        true
    }

    fn history_older(&mut self) -> bool {
        if self.hist_pos >= self.hist_len {
            return false;
        }
        let idx = self.hist_len - 1 - self.hist_pos;
        self.hist_pos += 1;
        self.load_history_expr(idx)
    }

    fn history_newer(&mut self) -> bool {
        if self.hist_pos == 0 {
            return false;
        }
        self.hist_pos -= 1;
        if self.hist_pos == 0 {
            self.expr_len = 0;
            self.clear_status();
            self.refresh();
            true
        } else {
            let idx = self.hist_len - self.hist_pos;
            self.load_history_expr(idx)
        }
    }

    /// 键盘字节入口（ASCII 可见字符 / Enter / Backspace / Esc / `=`）。
    pub fn key(&mut self, code: u8) -> bool {
        self.key_flash = -1;
        match code {
            0x0D | 0x0A | b'=' => self.commit(),
            0x08 | 0x7F => self.backspace(),
            0x1B => {
                if self.expr_len == 0 {
                    false
                } else {
                    self.clear()
                }
            }
            0x20..=0x7E => self.insert_bytes(&[code]),
            _ => false,
        }
    }

    /// 界面方向键入口：Up 取更旧历史，Down 取较新历史。
    pub fn handle_ui_key(&mut self, code: u8) -> bool {
        match code & !0x30 {
            0x80 => self.history_older(),
            0x81 => self.history_newer(),
            _ => false,
        }
    }

    pub fn hover_rect(&self, content: Rect, x: u16, y: u16) -> Option<Rect> {
        ui::hover_rect(self, content, x, y)
    }

    /// 任意命中目标的屏幕矩形（按键 / 模式胶囊 / 历史行）。
    pub fn control_rect(&self, content: Rect, hit: Hit) -> Option<Rect> {
        ui::control_rect(self, content, hit)
    }

    pub fn click(&mut self, content: Rect, x: u16, y: u16) -> bool {
        let Some(hit) = ui::hit_at(self, content, x, y) else {
            return false;
        };
        self.apply_hit(hit)
    }

    pub fn apply_hit(&mut self, hit: Hit) -> bool {
        match hit {
            Hit::Angle => self.toggle_angle(),
            Hit::Base => self.cycle_base(),
            Hit::Fraction => self.toggle_style(),
            Hit::HistoryToggle => self.toggle_history(),
            Hit::Key(i) => {
                if i >= KEY_COUNT {
                    return false;
                }
                self.key_flash = i as i8;
                let act = KEYS[i].act;
                let changed = match act {
                    KeyAct::Insert(s) => self.insert_bytes(s.as_bytes()),
                    KeyAct::Clear => self.clear(),
                    KeyAct::Backspace => self.backspace(),
                    KeyAct::Equals => {
                        let c = self.commit();
                        c
                    }
                    KeyAct::Store => self.store_x(),
                    KeyAct::Negate => self.negate(),
                };
                if !changed {
                    self.key_flash = -1;
                }
                changed
            }
            Hit::History(i) => {
                if self.hist_len == 0 {
                    return false;
                }
                let idx = self.hist_len - 1 - i.min(self.hist_len - 1);
                self.hist_pos = 0;
                self.load_history_expr(idx)
            }
        }
    }

    fn refresh(&mut self) {
        if self.expr_len == 0 {
            self.error = None;
            self.approx = false;
            self.result_value = 0.0;
            self.result[0] = b'0';
            self.result_len = 1;
            return;
        }
        let expr = &self.expr[..self.expr_len];
        match evaluate(expr, self.angle, self.ans, self.x) {
            Ok((v, approx)) => {
                self.error = None;
                self.result_value = v;
                self.approx = approx;
                self.result_len = fmt_result(v, self.base, self.style, &mut self.result);
            }
            Err(e) => {
                self.error = Some(e);
                self.approx = false;
                self.result_len = 0;
            }
        }
    }
}

impl Default for Qalc {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// 表达式解析与求值
// ---------------------------------------------------------------------------

fn push(out: &mut [u8], l: &mut usize, s: &str) {
    let b = s.as_bytes();
    for &c in b {
        if *l < out.len() {
            out[*l] = c;
            *l += 1;
        }
    }
}

fn fabs(x: f64) -> f64 {
    if x < 0.0 {
        -x
    } else {
        x
    }
}

fn finite(v: f64) -> Result<f64, CalcError> {
    if v.is_finite() {
        Ok(v)
    } else {
        Err(CalcError::Overflow)
    }
}

fn floor_f(x: f64) -> f64 {
    if !x.is_finite() || fabs(x) >= 9.0e15 {
        return x;
    }
    let t = (x as i64) as f64;
    if x < t {
        t - 1.0
    } else {
        t
    }
}

fn ceil_f(x: f64) -> f64 {
    if !x.is_finite() || fabs(x) >= 9.0e15 {
        return x;
    }
    let t = (x as i64) as f64;
    if x > t {
        t + 1.0
    } else {
        t
    }
}

fn round_half(x: f64) -> f64 {
    if x >= 0.0 {
        floor_f(x + 0.5)
    } else {
        -floor_f(-x + 0.5)
    }
}

fn sqrt_f(x: f64) -> Result<f64, CalcError> {
    if x < 0.0 {
        return Err(CalcError::Domain);
    }
    if x == 0.0 {
        return Ok(0.0);
    }
    let mut g = if x > 1.0 { x } else { 1.0 };
    let mut i = 0;
    while i < 48 {
        g = 0.5 * (g + x / g);
        i += 1;
    }
    finite(g)
}

fn exp_f(x: f64) -> Result<f64, CalcError> {
    if x > 709.0 {
        return Err(CalcError::Overflow);
    }
    if x < -745.0 {
        return Ok(0.0);
    }
    if x < 0.0 {
        let p = exp_f(-x)?;
        return finite(1.0 / p);
    }
    let k = floor_f(x / LN2);
    let r = x - k * LN2;
    let mut term = 1.0;
    let mut sum = 1.0;
    let mut i = 1;
    while i <= 22 {
        term *= r / (i as f64);
        sum += term;
        i += 1;
    }
    let mut ki = k as i32;
    while ki > 0 {
        sum *= 2.0;
        ki -= 1;
    }
    while ki < 0 {
        sum *= 0.5;
        ki += 1;
    }
    finite(sum)
}

fn ln_f(x: f64) -> Result<f64, CalcError> {
    if x <= 0.0 {
        return Err(CalcError::Domain);
    }
    if !x.is_finite() {
        return Ok(x);
    }
    let mut y = x;
    let mut k: i32 = 0;
    while y > 1.4 {
        y *= 0.5;
        k += 1;
    }
    while y < 0.7 {
        y *= 2.0;
        k -= 1;
    }
    let t = (y - 1.0) / (y + 1.0);
    let t2 = t * t;
    let mut term = t;
    let mut sum = t;
    let mut n = 3;
    while n <= 29 {
        term *= t2;
        sum += term / (n as f64);
        n += 2;
    }
    finite(2.0 * sum + (k as f64) * LN2)
}

fn pow_f(x: f64, y: f64) -> Result<f64, CalcError> {
    if !x.is_finite() || !y.is_finite() {
        return Err(CalcError::Overflow);
    }
    if y == 0.0 {
        return Ok(1.0);
    }
    if x == 0.0 {
        if y > 0.0 {
            return Ok(0.0);
        }
        return Err(CalcError::DivZero);
    }
    if y == floor_f(y) && fabs(y) <= 1024.0 {
        let mut n = fabs(y) as i64;
        let mut base = x;
        let mut acc = 1.0;
        while n > 0 {
            if (n & 1) == 1 {
                acc = finite(acc * base)?;
            }
            base = finite(base * base)?;
            n >>= 1;
        }
        if y < 0.0 {
            if acc == 0.0 {
                return Err(CalcError::DivZero);
            }
            acc = 1.0 / acc;
        }
        return finite(acc);
    }
    if x < 0.0 {
        return Err(CalcError::Domain);
    }
    let l = ln_f(x)?;
    exp_f(y * l)
}

fn reduce_2pi(x: f64) -> f64 {
    let two_pi = 2.0 * PI;
    let k = round_half(x / two_pi);
    if fabs(k) > 1.0e12 {
        x
    } else {
        x - k * two_pi
    }
}

fn sin_f(x: f64) -> f64 {
    let mut r = reduce_2pi(x);
    if r > PI {
        r -= 2.0 * PI;
    } else if r < -PI {
        r += 2.0 * PI;
    }
    if r > PI / 2.0 {
        r = PI - r;
    } else if r < -PI / 2.0 {
        r = -PI - r;
    }
    let r2 = r * r;
    let mut term = r;
    let mut sum = r;
    let mut n = 1;
    while n <= 14 {
        term *= -r2 / (((2 * n) * (2 * n + 1)) as f64);
        sum += term;
        n += 1;
    }
    sum
}

fn cos_f(x: f64) -> f64 {
    sin_f(x + PI / 2.0)
}

fn atan_f(x: f64) -> f64 {
    if x == 0.0 {
        return 0.0;
    }
    if x < 0.0 {
        return -atan_f(-x);
    }
    if x > 1.0 {
        return PI / 2.0 - atan_f(1.0 / x);
    }
    // 半角公式 x ← x / (1 + sqrt(1 + x²))，连续 5 次压到 0.1 以下。
    let mut y = x;
    let mut i = 0;
    while i < 5 {
        y = y / (1.0 + sqrt_f(1.0 + y * y).unwrap_or(1.0));
        i += 1;
    }
    let y2 = y * y;
    let mut term = y;
    let mut sum = y;
    let mut k = 1;
    while k <= 16 {
        term *= -y2;
        sum += term / ((2 * k + 1) as f64);
        k += 1;
    }
    sum * 32.0
}

fn factorial(n: f64) -> Result<f64, CalcError> {
    if n < 0.0 || n != floor_f(n) {
        return Err(CalcError::Domain);
    }
    if n > 170.0 {
        return Err(CalcError::Overflow);
    }
    let mut i = 2u32;
    let mut acc = 1.0;
    let top = n as u32;
    while i <= top {
        acc *= i as f64;
        i += 1;
    }
    finite(acc)
}

fn to_rad(v: f64, angle: AngleMode) -> f64 {
    match angle {
        AngleMode::Rad => v,
        AngleMode::Deg => v * PI / 180.0,
    }
}

fn from_rad(v: f64, angle: AngleMode) -> f64 {
    match angle {
        AngleMode::Rad => v,
        AngleMode::Deg => v * 180.0 / PI,
    }
}

fn eq_ci(a: &[u8], b: &str) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let bb = b.as_bytes();
    let mut i = 0;
    while i < a.len() {
        if a[i].to_ascii_lowercase() != bb[i] {
            return false;
        }
        i += 1;
    }
    true
}

fn call_func(name: &[u8], args: &[f64], angle: AngleMode, approx: &mut bool) -> Result<f64, CalcError> {
    let one = |f: fn(f64) -> Result<f64, CalcError>, approx: &mut bool| -> Result<f64, CalcError> {
        if args.len() != 1 {
            return Err(CalcError::Arity);
        }
        *approx = true;
        f(args[0])
    };
    if eq_ci(name, "sin") {
        if args.len() != 1 {
            return Err(CalcError::Arity);
        }
        *approx = true;
        return finite(sin_f(to_rad(args[0], angle)));
    }
    if eq_ci(name, "cos") {
        if args.len() != 1 {
            return Err(CalcError::Arity);
        }
        *approx = true;
        return finite(cos_f(to_rad(args[0], angle)));
    }
    if eq_ci(name, "tan") {
        if args.len() != 1 {
            return Err(CalcError::Arity);
        }
        let r = to_rad(args[0], angle);
        let c = cos_f(r);
        if fabs(c) < 1.0e-12 {
            return Err(CalcError::Domain);
        }
        *approx = true;
        return finite(sin_f(r) / c);
    }
    if eq_ci(name, "asin") {
        if args.len() != 1 {
            return Err(CalcError::Arity);
        }
        let x = args[0];
        if x < -1.0 || x > 1.0 {
            return Err(CalcError::Domain);
        }
        *approx = true;
        let v = if x >= 1.0 {
            PI / 2.0
        } else if x <= -1.0 {
            -PI / 2.0
        } else {
            atan_f(x / sqrt_f(1.0 - x * x)?)
        };
        return finite(from_rad(v, angle));
    }
    if eq_ci(name, "acos") {
        if args.len() != 1 {
            return Err(CalcError::Arity);
        }
        let x = args[0];
        if x < -1.0 || x > 1.0 {
            return Err(CalcError::Domain);
        }
        *approx = true;
        let asin = if x >= 1.0 {
            PI / 2.0
        } else if x <= -1.0 {
            -PI / 2.0
        } else {
            atan_f(x / sqrt_f(1.0 - x * x)?)
        };
        return finite(from_rad(PI / 2.0 - asin, angle));
    }
    if eq_ci(name, "atan") {
        if args.len() != 1 {
            return Err(CalcError::Arity);
        }
        *approx = true;
        return finite(from_rad(atan_f(args[0]), angle));
    }
    if eq_ci(name, "sinh") {
        return one(|x| finite((exp_f(x)? - exp_f(-x)?) * 0.5), approx);
    }
    if eq_ci(name, "cosh") {
        return one(|x| finite((exp_f(x)? + exp_f(-x)?) * 0.5), approx);
    }
    if eq_ci(name, "tanh") {
        return one(
            |x| {
                let a = exp_f(x)?;
                let b = exp_f(-x)?;
                finite((a - b) / (a + b))
            },
            approx,
        );
    }
    if eq_ci(name, "ln") {
        return one(ln_f, approx);
    }
    if eq_ci(name, "log2") {
        return one(|x| finite(ln_f(x)? / LN2), approx);
    }
    if eq_ci(name, "log") {
        if args.len() == 1 {
            *approx = true;
            return finite(ln_f(args[0])? / core::f64::consts::LN_10);
        }
        if args.len() == 2 {
            *approx = true;
            return finite(ln_f(args[0])? / ln_f(args[1])?);
        }
        return Err(CalcError::Arity);
    }
    if eq_ci(name, "sqrt") {
        return one(sqrt_f, approx);
    }
    if eq_ci(name, "cbrt") {
        return one(
            |x| {
                if x < 0.0 {
                    finite(-pow_f(-x, 1.0 / 3.0)?)
                } else {
                    pow_f(x, 1.0 / 3.0)
                }
            },
            approx,
        );
    }
    if eq_ci(name, "abs") {
        if args.len() != 1 {
            return Err(CalcError::Arity);
        }
        return Ok(fabs(args[0]));
    }
    if eq_ci(name, "exp") {
        return one(exp_f, approx);
    }
    if eq_ci(name, "floor") {
        if args.len() != 1 {
            return Err(CalcError::Arity);
        }
        return Ok(floor_f(args[0]));
    }
    if eq_ci(name, "ceil") {
        if args.len() != 1 {
            return Err(CalcError::Arity);
        }
        return Ok(ceil_f(args[0]));
    }
    if eq_ci(name, "round") {
        if args.len() != 1 {
            return Err(CalcError::Arity);
        }
        return Ok(round_half(args[0]));
    }
    if eq_ci(name, "sign") {
        if args.len() != 1 {
            return Err(CalcError::Arity);
        }
        return Ok(if args[0] > 0.0 {
            1.0
        } else if args[0] < 0.0 {
            -1.0
        } else {
            0.0
        });
    }
    if eq_ci(name, "fact") {
        if args.len() != 1 {
            return Err(CalcError::Arity);
        }
        return factorial(args[0]);
    }
    if eq_ci(name, "pow") {
        if args.len() != 2 {
            return Err(CalcError::Arity);
        }
        *approx = true;
        return pow_f(args[0], args[1]);
    }
    if eq_ci(name, "root") {
        if args.len() != 2 {
            return Err(CalcError::Arity);
        }
        if args[1] == 0.0 {
            return Err(CalcError::DivZero);
        }
        *approx = true;
        return pow_f(args[0], 1.0 / args[1]);
    }
    if eq_ci(name, "min") {
        if args.len() != 2 {
            return Err(CalcError::Arity);
        }
        return Ok(if args[0] < args[1] { args[0] } else { args[1] });
    }
    if eq_ci(name, "max") {
        if args.len() != 2 {
            return Err(CalcError::Arity);
        }
        return Ok(if args[0] > args[1] { args[0] } else { args[1] });
    }
    Err(CalcError::UnknownFunc)
}

#[derive(Clone, Copy)]
enum Tok<'a> {
    Num(f64),
    Ident(&'a [u8]),
    Plus,
    Minus,
    Star,
    Slash,
    Caret,
    LParen,
    RParen,
    Bang,
    Percent,
    Comma,
    End,
}

struct Parser<'a> {
    s: &'a [u8],
    pos: usize,
    cur: Tok<'a>,
    angle: AngleMode,
    ans: f64,
    x: f64,
    approx: bool,
}

impl<'a> Parser<'a> {
    fn new(s: &'a [u8], angle: AngleMode, ans: f64, x: f64) -> Result<Parser<'a>, CalcError> {
        let mut p = Parser {
            s,
            pos: 0,
            cur: Tok::End,
            angle,
            ans,
            x,
            approx: false,
        };
        p.bump()?;
        Ok(p)
    }

    fn bump(&mut self) -> Result<(), CalcError> {
        self.cur = self.lex()?;
        Ok(())
    }

    fn lex(&mut self) -> Result<Tok<'a>, CalcError> {
        while self.pos < self.s.len() && self.s[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
        if self.pos >= self.s.len() {
            return Ok(Tok::End);
        }
        let c = self.s[self.pos];
        if c.is_ascii_digit() || (c == b'.' && self.pos + 1 < self.s.len() && self.s[self.pos + 1].is_ascii_digit()) {
            return self.lex_num().map(Tok::Num);
        }
        if c.is_ascii_alphabetic() || c == b'_' {
            let start = self.pos;
            while self.pos < self.s.len()
                && (self.s[self.pos].is_ascii_alphanumeric() || self.s[self.pos] == b'_')
            {
                self.pos += 1;
            }
            return Ok(Tok::Ident(&self.s[start..self.pos]));
        }
        self.pos += 1;
        match c {
            b'+' => Ok(Tok::Plus),
            b'-' => Ok(Tok::Minus),
            b'*' => Ok(Tok::Star),
            b'/' => Ok(Tok::Slash),
            b'^' => Ok(Tok::Caret),
            b'(' => Ok(Tok::LParen),
            b')' => Ok(Tok::RParen),
            b'!' => Ok(Tok::Bang),
            b'%' => Ok(Tok::Percent),
            b',' => Ok(Tok::Comma),
            _ => Err(CalcError::Syntax),
        }
    }

    fn lex_num(&mut self) -> Result<f64, CalcError> {
        let s = self.s;
        // 0x / 0b / 0o
        if s[self.pos] == b'0' && self.pos + 2 < s.len() + 1 {
            if self.pos + 1 < s.len() {
                let k = s[self.pos + 1];
                if k == b'x' || k == b'X' || k == b'b' || k == b'B' || k == b'o' || k == b'O' {
                    self.pos += 2;
                    let start = self.pos;
                    let mut v = 0.0;
                    while self.pos < s.len() {
                        let d = match s[self.pos] {
                            b'0'..=b'9' => (s[self.pos] - b'0') as u32,
                            b'a'..=b'f' => (s[self.pos] - b'a' + 10) as u32,
                            b'A'..=b'F' => (s[self.pos] - b'A' + 10) as u32,
                            _ => 99,
                        };
                        let radix = if k == b'x' || k == b'X' {
                            16
                        } else if k == b'b' || k == b'B' {
                            2
                        } else {
                            8
                        };
                        if d >= radix {
                            break;
                        }
                        v = v * (radix as f64) + d as f64;
                        self.pos += 1;
                    }
                    if self.pos == start {
                        return Err(CalcError::Syntax);
                    }
                    return finite(v);
                }
            }
        }
        let mut v = 0.0;
        let mut any = false;
        while self.pos < s.len() && s[self.pos].is_ascii_digit() {
            v = v * 10.0 + (s[self.pos] - b'0') as f64;
            self.pos += 1;
            any = true;
        }
        if self.pos < s.len() && s[self.pos] == b'.' {
            self.pos += 1;
            let mut scale = 0.1;
            while self.pos < s.len() && s[self.pos].is_ascii_digit() {
                v += (s[self.pos] - b'0') as f64 * scale;
                scale *= 0.1;
                self.pos += 1;
                any = true;
            }
        }
        if !any {
            return Err(CalcError::Syntax);
        }
        if self.pos < s.len() && (s[self.pos] == b'e' || s[self.pos] == b'E') {
            let save = self.pos;
            self.pos += 1;
            let mut neg = false;
            if self.pos < s.len() && (s[self.pos] == b'+' || s[self.pos] == b'-') {
                neg = s[self.pos] == b'-';
                self.pos += 1;
            }
            if self.pos < s.len() && s[self.pos].is_ascii_digit() {
                let mut e = 0i32;
                while self.pos < s.len() && s[self.pos].is_ascii_digit() {
                    e = e.saturating_mul(10).saturating_add((s[self.pos] - b'0') as i32);
                    self.pos += 1;
                }
                if neg {
                    e = -e;
                }
                if e > 308 {
                    return Err(CalcError::Overflow);
                }
                if e < -323 {
                    v = 0.0;
                } else {
                    let p = pow_f(10.0, e as f64)?;
                    v *= p;
                }
            } else {
                self.pos = save;
            }
        }
        finite(v)
    }

    fn parse(&mut self) -> Result<f64, CalcError> {
        let v = self.expr()?;
        if !matches!(self.cur, Tok::End) {
            return Err(CalcError::Syntax);
        }
        finite(v)
    }

    fn expr(&mut self) -> Result<f64, CalcError> {
        let mut v = self.term()?;
        loop {
            match self.cur {
                Tok::Plus => {
                    self.bump()?;
                    v += self.term()?;
                    v = finite(v)?;
                }
                Tok::Minus => {
                    self.bump()?;
                    v -= self.term()?;
                    v = finite(v)?;
                }
                _ => break,
            }
        }
        Ok(v)
    }

    fn starts_primary(&self) -> bool {
        match self.cur {
            Tok::Num(_) | Tok::LParen => true,
            Tok::Ident(id) => !eq_ci(id, "mod"),
            _ => false,
        }
    }

    fn term(&mut self) -> Result<f64, CalcError> {
        let mut v = self.unary()?;
        loop {
            match self.cur {
                Tok::Star => {
                    self.bump()?;
                    v = finite(v * self.unary()?)?;
                }
                Tok::Slash => {
                    self.bump()?;
                    let d = self.unary()?;
                    if d == 0.0 {
                        return Err(CalcError::DivZero);
                    }
                    v = finite(v / d)?;
                }
                Tok::Ident(id) if eq_ci(id, "mod") => {
                    self.bump()?;
                    let d = self.unary()?;
                    if d == 0.0 {
                        return Err(CalcError::DivZero);
                    }
                    let q = floor_f(v / d);
                    v = finite(v - q * d)?;
                }
                _ if self.starts_primary() => {
                    // 隐式乘法：2(3+4)、2pi、3sin(pi/2)
                    v = finite(v * self.unary()?)?;
                }
                _ => break,
            }
        }
        Ok(v)
    }

    fn unary(&mut self) -> Result<f64, CalcError> {
        match self.cur {
            Tok::Minus => {
                self.bump()?;
                let v = self.unary()?;
                Ok(-v)
            }
            Tok::Plus => {
                self.bump()?;
                self.unary()
            }
            _ => self.power(),
        }
    }

    fn power(&mut self) -> Result<f64, CalcError> {
        let base = self.postfix()?;
        if matches!(self.cur, Tok::Caret) {
            self.bump()?;
            let exp = self.unary()?;
            // 整数指数保持精确（2^10 不做 ln/exp 往返）；非整数走 pow 标记近似。
            if exp != floor_f(exp) || base < 0.0 {
                self.approx = true;
            }
            return pow_f(base, exp);
        }
        Ok(base)
    }

    fn postfix(&mut self) -> Result<f64, CalcError> {
        let mut v = self.primary()?;
        loop {
            match self.cur {
                Tok::Bang => {
                    self.bump()?;
                    v = factorial(v)?;
                }
                Tok::Percent => {
                    self.bump()?;
                    v = finite(v / 100.0)?;
                }
                _ => break,
            }
        }
        Ok(v)
    }

    fn primary(&mut self) -> Result<f64, CalcError> {
        match self.cur {
            Tok::Num(v) => {
                self.bump()?;
                Ok(v)
            }
            Tok::LParen => {
                self.bump()?;
                let v = self.expr()?;
                if !matches!(self.cur, Tok::RParen) {
                    return Err(CalcError::Syntax);
                }
                self.bump()?;
                Ok(v)
            }
            Tok::Ident(id) => {
                let name = id;
                self.bump()?;
                if matches!(self.cur, Tok::LParen) {
                    self.bump()?;
                    let mut args = [0.0f64; 3];
                    let mut n = 0usize;
                    if !matches!(self.cur, Tok::RParen) {
                        loop {
                            if n >= args.len() {
                                return Err(CalcError::Arity);
                            }
                            args[n] = self.expr()?;
                            n += 1;
                            if matches!(self.cur, Tok::Comma) {
                                self.bump()?;
                                continue;
                            }
                            break;
                        }
                    }
                    if !matches!(self.cur, Tok::RParen) {
                        return Err(CalcError::Syntax);
                    }
                    self.bump()?;
                    return call_func(name, &args[..n], self.angle, &mut self.approx);
                }
                if eq_ci(name, "pi") {
                    self.approx = true;
                    return Ok(PI);
                }
                if eq_ci(name, "e") {
                    self.approx = true;
                    return Ok(E);
                }
                if eq_ci(name, "tau") {
                    self.approx = true;
                    return Ok(2.0 * PI);
                }
                if eq_ci(name, "phi") {
                    self.approx = true;
                    return Ok((1.0 + sqrt_f(5.0)?) / 2.0);
                }
                if eq_ci(name, "ans") {
                    return Ok(self.ans);
                }
                if eq_ci(name, "x") {
                    return Ok(self.x);
                }
                Err(CalcError::UnknownName)
            }
            _ => Err(CalcError::Syntax),
        }
    }
}

/// 求值入口（供测试与模型使用）。
pub fn evaluate(expr: &[u8], angle: AngleMode, ans: f64, x: f64) -> Result<(f64, bool), CalcError> {
    let mut p = Parser::new(expr, angle, ans, x)?;
    let v = p.parse()?;
    Ok((v, p.approx))
}

// ---------------------------------------------------------------------------
// 数字格式化（零堆）
// ---------------------------------------------------------------------------

fn fmt_uint(mut v: u64, radix: u32, out: &mut [u8]) -> usize {
    if v == 0 {
        if !out.is_empty() {
            out[0] = b'0';
        }
        return 1;
    }
    let mut tmp = [0u8; 72];
    let mut n = 0usize;
    while v > 0 && n < tmp.len() {
        let d = (v % radix as u64) as u8;
        tmp[n] = if d < 10 { b'0' + d } else { b'a' + (d - 10) };
        n += 1;
        v /= radix as u64;
    }
    let mut k = 0;
    while k < n && k < out.len() {
        out[k] = tmp[n - 1 - k];
        k += 1;
    }
    k
}

fn fmt_fixed_frac(abs: f64, out: &mut [u8]) -> usize {
    // abs < 1e9：先四舍五入到 9 位小数，再去尾零。
    let scaled = round_half(abs * 1_000_000_000.0);
    let s = if scaled < 0.0 { 0 } else { scaled as u64 };
    let int_part = s / 1_000_000_000;
    let frac = s % 1_000_000_000;
    let mut l = fmt_uint(int_part, 10, out);
    if frac == 0 {
        return l;
    }
    let mut digits = [0u8; 9];
    let mut f = frac;
    let mut i = 9;
    while i > 0 {
        i -= 1;
        digits[i] = b'0' + (f % 10) as u8;
        f /= 10;
    }
    let mut last = 9usize;
    while last > 0 && digits[last - 1] == b'0' {
        last -= 1;
    }
    if l < out.len() {
        out[l] = b'.';
        l += 1;
    }
    for &d in &digits[..last] {
        if l < out.len() {
            out[l] = d;
            l += 1;
        }
    }
    l
}

fn fmt_sci(abs: f64, out: &mut [u8]) -> usize {
    let mut m = abs;
    let mut exp: i32 = 0;
    while m >= 10.0 {
        m *= 0.1;
        exp += 1;
    }
    while m > 0.0 && m < 1.0 {
        m *= 10.0;
        exp -= 1;
    }
    let scaled = round_half(m * 1_000_000.0);
    let s = if scaled < 0.0 { 0 } else { scaled as u64 };
    let mut int_part = s / 1_000_000;
    let mut frac = s % 1_000_000;
    if int_part >= 10 {
        int_part /= 10;
        frac /= 10;
        exp += 1;
    }
    let mut l = fmt_uint(int_part, 10, out);
    if frac != 0 {
        let mut digits = [b'0'; 6];
        let mut f = frac;
        let mut i = 6;
        while i > 0 {
            i -= 1;
            digits[i] = b'0' + (f % 10) as u8;
            f /= 10;
        }
        let mut last = 6usize;
        while last > 0 && digits[last - 1] == b'0' {
            last -= 1;
        }
        if l < out.len() {
            out[l] = b'.';
            l += 1;
        }
        for &d in &digits[..last] {
            if l < out.len() {
                out[l] = d;
                l += 1;
            }
        }
    }
    if l < out.len() {
        out[l] = b'e';
        l += 1;
    }
    if exp < 0 {
        if l < out.len() {
            out[l] = b'-';
            l += 1;
        }
    } else if l < out.len() {
        out[l] = b'+';
        l += 1;
    }
    let e = if exp < 0 { -exp } else { exp };
    l += fmt_uint(e as u64, 10, &mut out[l..]);
    l
}

fn fmt_fraction(abs: f64, out: &mut [u8]) -> Option<usize> {
    if abs <= 0.0 || abs >= 1.0e6 {
        return None;
    }
    let x0 = abs;
    let mut x = abs;
    let mut h0 = 0i64;
    let mut h1 = 1i64;
    let mut k0 = 1i64;
    let mut k1 = 0i64;
    let mut step = 0;
    while step < 18 {
        let a = floor_f(x);
        if a > 9.0e15 {
            break;
        }
        let ai = a as i64;
        let h2 = match ai.checked_mul(h1).and_then(|v| v.checked_add(h0)) {
            Some(v) => v,
            None => break,
        };
        let k2 = match ai.checked_mul(k1).and_then(|v| v.checked_add(k0)) {
            Some(v) => v,
            None => break,
        };
        if k2 > 9999 {
            break;
        }
        if k2 > 0 {
            let approx = (h2 as f64) / (k2 as f64);
            if fabs(approx - x0) < 1.0e-9 && k2 > 1 {
                let mut l = fmt_uint(h2.unsigned_abs(), 10, out);
                if l < out.len() {
                    out[l] = b'/';
                    l += 1;
                }
                l += fmt_uint(k2 as u64, 10, &mut out[l..]);
                return Some(l);
            }
        }
        let frac = x - a;
        if frac < 1.0e-12 {
            break;
        }
        x = 1.0 / frac;
        h0 = h1;
        h1 = h2;
        k0 = k1;
        k1 = k2;
        step += 1;
    }
    None
}

/// 结果格式化入口。
pub fn fmt_result(v: f64, base: Base, style: ResultStyle, out: &mut [u8]) -> usize {
    if !v.is_finite() {
        let s = "错误";
        let b = s.as_bytes();
        let n = b.len().min(out.len());
        out[..n].copy_from_slice(&b[..n]);
        return n;
    }
    if v == 0.0 {
        if !out.is_empty() {
            out[0] = b'0';
        }
        return 1;
    }
    let neg = v < 0.0;
    let abs = fabs(v);
    let mut body = [0u8; 72];
    let n = if base != Base::Dec {
        if abs < 9.0e15 && abs == floor_f(abs) {
            let digits = fmt_uint(abs as u64, base.radix(), &mut body[2..]);
            match base {
                Base::Hex => {
                    body[0] = b'0';
                    body[1] = b'x';
                }
                Base::Bin => {
                    body[0] = b'0';
                    body[1] = b'b';
                }
                Base::Oct => {
                    body[0] = b'0';
                    body[1] = b'o';
                }
                Base::Dec => {}
            }
            2 + digits
        } else {
            fmt_fixed_or_sci(abs, &mut body)
        }
    } else if style == ResultStyle::Fraction {
        match fmt_fraction(abs, &mut body) {
            Some(n) => n,
            None => fmt_fixed_or_sci(abs, &mut body),
        }
    } else {
        fmt_fixed_or_sci(abs, &mut body)
    };
    let mut l = 0usize;
    if neg && l < out.len() {
        out[l] = b'-';
        l += 1;
    }
    for &b in &body[..n] {
        if l < out.len() {
            out[l] = b;
            l += 1;
        }
    }
    l
}

fn fmt_fixed_or_sci(abs: f64, out: &mut [u8]) -> usize {
    if abs >= 1.0e9 || abs < 1.0e-9 {
        fmt_sci(abs, out)
    } else {
        fmt_fixed_frac(abs, out)
    }
}

/// 便利函数：把值按指定格式写入并返回 `&str`（测试用）。
pub fn format_value(v: f64, base: Base, style: ResultStyle, buf: &mut [u8; RESULT_CAP]) -> &str {
    let n = fmt_result(v, base, style, buf);
    core::str::from_utf8(&buf[..n]).unwrap_or("")
}