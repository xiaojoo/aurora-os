//! 计算器状态机:纯逻辑,无 UI 依赖,可单元测试。
//!
//! 行为约定(对齐设计稿):四则运算、± 、%、退格、连续运算、重复 `=`、除零报错。

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Add,
    Sub,
    Mul,
    Div,
}

impl Op {
    pub fn symbol(self) -> &'static str {
        match self {
            Op::Add => "+",
            Op::Sub => "\u{2212}",
            Op::Mul => "\u{00d7}",
            Op::Div => "\u{00f7}",
        }
    }

    /// 与 Slint 侧约定的编号:0 无,1 加,2 减,3 乘,4 除。
    pub fn from_code(code: i32) -> Option<Op> {
        match code {
            1 => Some(Op::Add),
            2 => Some(Op::Sub),
            3 => Some(Op::Mul),
            4 => Some(Op::Div),
            _ => None,
        }
    }

    pub fn code(self) -> i32 {
        match self {
            Op::Add => 1,
            Op::Sub => 2,
            Op::Mul => 3,
            Op::Div => 4,
        }
    }

    fn apply(self, a: f64, b: f64) -> Option<f64> {
        match self {
            Op::Add => Some(a + b),
            Op::Sub => Some(a - b),
            Op::Mul => Some(a * b),
            Op::Div => {
                if b == 0.0 {
                    None
                } else {
                    Some(a / b)
                }
            }
        }
    }
}

const MAX_DIGITS: usize = 14;
pub const DIV_ZERO: &str = "\u{4e0d}\u{80fd}\u{9664}\u{4ee5} 0";

#[derive(Clone, Debug)]
pub struct Calculator {
    /// 当前显示串(输入中或结果)。
    display: String,
    history: String,
    acc: f64,
    pending: Option<Op>,
    /// true:下一个数字重新开始输入。
    fresh: bool,
    error: bool,
    last: Option<(Op, f64)>,
}

impl Default for Calculator {
    fn default() -> Self {
        Self::new()
    }
}

/// 把浮点结果格式化为显示串:整数不带小数点,去掉浮点误差。
pub fn format_number(value: f64) -> String {
    if !value.is_finite() {
        return DIV_ZERO.to_string();
    }
    let rounded = (value * 1e9).round() / 1e9;
    if rounded == rounded.trunc() && rounded.abs() < 1e15 {
        // 避免 "-0"
        let int = rounded as i64;
        return int.to_string();
    }
    let mut text = format!("{rounded:.9}");
    while text.ends_with('0') {
        text.pop();
    }
    if text.ends_with('.') {
        text.pop();
    }
    text
}

impl Calculator {
    pub fn new() -> Self {
        Self {
            display: "0".to_string(),
            history: String::new(),
            acc: 0.0,
            pending: None,
            fresh: true,
            error: false,
            last: None,
        }
    }

    pub fn display(&self) -> &str {
        &self.display
    }

    pub fn history(&self) -> &str {
        &self.history
    }

    pub fn is_error(&self) -> bool {
        self.error
    }

    /// 待执行运算符的编号(0 = 无),仅在等待第二个操作数时用于高亮。
    pub fn active_op_code(&self) -> i32 {
        match (self.pending, self.fresh) {
            (Some(op), true) => op.code(),
            _ => 0,
        }
    }

    /// "AC"(全清)还是 "C"(清除当前输入)。
    pub fn shows_all_clear(&self) -> bool {
        self.display == "0" && self.pending.is_none()
    }

    fn current(&self) -> f64 {
        self.display.parse::<f64>().unwrap_or(0.0)
    }

    fn fail(&mut self) {
        self.error = true;
        self.display = DIV_ZERO.to_string();
        self.history.clear();
        self.pending = None;
        self.fresh = true;
    }

    pub fn clear_all(&mut self) {
        *self = Self::new();
    }

    /// 清除当前输入;没有输入可清时等价于全清。
    pub fn clear_entry(&mut self) {
        if self.error || self.shows_all_clear() || self.pending.is_none() {
            self.clear_all();
        } else {
            self.display = "0".to_string();
            self.fresh = true;
        }
    }

    pub fn digit(&mut self, text: &str) {
        if self.error {
            self.clear_all();
        }
        for ch in text.chars().filter(char::is_ascii_digit) {
            if self.fresh {
                self.display = ch.to_string();
                self.fresh = ch == '0';
            } else if self.display.chars().filter(char::is_ascii_digit).count() < MAX_DIGITS {
                self.display.push(ch);
            }
        }
    }

    pub fn dot(&mut self) {
        if self.error {
            self.clear_all();
        }
        if self.fresh {
            self.display = "0.".to_string();
            self.fresh = false;
        } else if !self.display.contains('.') {
            self.display.push('.');
        }
    }

    pub fn backspace(&mut self) {
        if self.error {
            self.clear_all();
            return;
        }
        if self.fresh {
            return;
        }
        self.display.pop();
        if self.display.is_empty() || self.display == "-" {
            self.display = "0".to_string();
            self.fresh = true;
        }
    }

    pub fn negate(&mut self) {
        if self.error || self.display == "0" {
            return;
        }
        if let Some(rest) = self.display.strip_prefix('-') {
            self.display = rest.to_string();
        } else {
            self.display.insert(0, '-');
        }
    }

    pub fn percent(&mut self) {
        if self.error {
            return;
        }
        let current = self.current();
        let value = match self.pending {
            Some(Op::Add | Op::Sub) => self.acc * current / 100.0,
            _ => current / 100.0,
        };
        self.display = format_number(value);
        self.fresh = true;
    }

    pub fn operator(&mut self, op: Op) {
        if self.error {
            return;
        }
        let current = self.current();
        match self.pending {
            Some(pending) if !self.fresh => match pending.apply(self.acc, current) {
                Some(result) => {
                    self.acc = result;
                    self.display = format_number(result);
                }
                None => {
                    self.fail();
                    return;
                }
            },
            Some(_) => {}
            None => self.acc = current,
        }
        self.pending = Some(op);
        self.fresh = true;
        self.history = format!("{} {}", self.display, op.symbol());
    }

    pub fn equals(&mut self) {
        if self.error {
            return;
        }
        let current = self.current();
        if let Some(op) = self.pending {
            let Some(result) = op.apply(self.acc, current) else {
                self.fail();
                return;
            };
            self.history = format!(
                "{} {} {} =",
                format_number(self.acc),
                op.symbol(),
                format_number(current)
            );
            self.last = Some((op, current));
            self.acc = result;
            self.display = format_number(result);
            self.pending = None;
        } else if let Some((op, operand)) = self.last {
            let Some(result) = op.apply(current, operand) else {
                self.fail();
                return;
            };
            self.history = format!(
                "{} {} {} =",
                format_number(current),
                op.symbol(),
                format_number(operand)
            );
            self.acc = result;
            self.display = format_number(result);
        }
        self.fresh = true;
    }
}

#[cfg(test)]
mod tests {
    use super::{format_number, Calculator, Op, DIV_ZERO};

    fn press(calc: &mut Calculator, keys: &str) {
        for key in keys.chars() {
            match key {
                '0'..='9' => calc.digit(&key.to_string()),
                '.' => calc.dot(),
                '+' => calc.operator(Op::Add),
                '-' => calc.operator(Op::Sub),
                '*' => calc.operator(Op::Mul),
                '/' => calc.operator(Op::Div),
                '=' => calc.equals(),
                '%' => calc.percent(),
                'n' => calc.negate(),
                'b' => calc.backspace(),
                _ => {}
            }
        }
    }

    #[test]
    fn basic_arithmetic() {
        let mut calc = Calculator::new();
        press(&mut calc, "12+30=");
        assert_eq!(calc.display(), "42");
        assert_eq!(calc.history(), "12 + 30 =");
    }

    #[test]
    fn chained_operations_evaluate_left_to_right() {
        let mut calc = Calculator::new();
        press(&mut calc, "2+3*4=");
        assert_eq!(calc.display(), "20");
    }

    #[test]
    fn repeated_equals_repeats_last_operation() {
        let mut calc = Calculator::new();
        press(&mut calc, "5+2===");
        assert_eq!(calc.display(), "11");
    }

    #[test]
    fn division_by_zero_reports_error_and_recovers() {
        let mut calc = Calculator::new();
        press(&mut calc, "8/0=");
        assert_eq!(calc.display(), DIV_ZERO);
        assert!(calc.is_error());
        press(&mut calc, "7");
        assert_eq!(calc.display(), "7");
        assert!(!calc.is_error());
    }

    #[test]
    fn floating_point_noise_is_trimmed() {
        let mut calc = Calculator::new();
        press(&mut calc, "0.1+0.2=");
        assert_eq!(calc.display(), "0.3");
        assert_eq!(format_number(1.5), "1.5");
        assert_eq!(format_number(-0.0), "0");
    }

    #[test]
    fn percent_of_accumulator_for_add_and_sub() {
        let mut calc = Calculator::new();
        press(&mut calc, "200+10%=");
        assert_eq!(calc.display(), "220");
        let mut calc = Calculator::new();
        press(&mut calc, "50%");
        assert_eq!(calc.display(), "0.5");
    }

    #[test]
    fn negate_and_backspace() {
        let mut calc = Calculator::new();
        press(&mut calc, "123n");
        assert_eq!(calc.display(), "-123");
        press(&mut calc, "b");
        assert_eq!(calc.display(), "-12");
        press(&mut calc, "bb");
        assert_eq!(calc.display(), "0");
    }

    #[test]
    fn leading_zero_and_single_dot() {
        let mut calc = Calculator::new();
        press(&mut calc, "007");
        assert_eq!(calc.display(), "7");
        press(&mut calc, "..5");
        assert_eq!(calc.display(), "7.5");
    }

    #[test]
    fn operator_replacement_does_not_compute() {
        let mut calc = Calculator::new();
        press(&mut calc, "9+");
        assert_eq!(calc.active_op_code(), 1);
        press(&mut calc, "-3=");
        assert_eq!(calc.display(), "6");
    }

    #[test]
    fn clear_entry_keeps_pending_operation() {
        let mut calc = Calculator::new();
        press(&mut calc, "5+9");
        calc.clear_entry();
        assert_eq!(calc.display(), "0");
        press(&mut calc, "1=");
        assert_eq!(calc.display(), "6");
    }
}
