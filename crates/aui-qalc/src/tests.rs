use crate::*;

fn type_str(q: &mut Qalc, s: &str) {
    for b in s.bytes() {
        q.key(b);
    }
}

fn commit_str(q: &mut Qalc, s: &str) {
    type_str(q, s);
    assert!(q.commit(), "commit failed for {s}: {:?}", q.error());
}

fn result_of(s: &str) -> ([u8; RESULT_CAP], usize) {
    let mut q = Qalc::new();
    type_str(&mut q, s);
    assert!(q.error().is_none(), "unexpected error for {s}: {:?}", q.error());
    let mut buf = [0u8; RESULT_CAP];
    let n = q.result().len();
    buf[..n].copy_from_slice(q.result().as_bytes());
    (buf, n)
}

fn assert_result(s: &str, want: &str) {
    let (buf, n) = result_of(s);
    assert_eq!(core::str::from_utf8(&buf[..n]).unwrap(), want, "expr={s}");
}

#[test]
fn qalc_starts_clean_with_qalculate_defaults() {
    let q = Qalc::new();
    assert_eq!(q.expr(), "");
    assert_eq!(q.result(), "0");
    assert!(q.error().is_none());
    assert_eq!(q.angle(), AngleMode::Rad);
    assert_eq!(q.base(), Base::Dec);
    assert_eq!(q.result_style(), ResultStyle::Normal);
    assert!(q.history_open());
    assert_eq!(q.history_len(), 0);
    assert_eq!(q.last_key(), -1);
    assert_eq!(q.x_value(), 2.0);
}

#[test]
fn qalc_precedence_parentheses_unary_and_implicit_mul() {
    assert_result("1+2*3", "7");
    assert_result("(1+2)*3", "9");
    assert_result("(1+2)(3+4)", "21");
    assert_result("2(3+4)", "14");
    assert_result("2^3^2", "512");
    assert_result("-2^2", "-4");
    assert_result("(-2)^2", "4");
    assert_result("2^-3", "0.125");
    assert_result("10-2-3", "5");
    assert_result("8/4/2", "1");
}

#[test]
fn qalc_scientific_functions_and_constants() {
    assert_result("sqrt(32)", "5.656854249");
    assert_result("sqrt(9)", "3");
    assert_result("sin(pi/2)", "1");
    assert_result("cos(0)", "1");
    assert_result("tan(pi/4)", "1");
    assert_result("asin(1)", "1.570796327");
    assert_result("acos(0)", "1.570796327");
    assert_result("atan(1)", "0.785398163");
    assert_result("log(1000)", "3");
    assert_result("log(8,2)", "3");
    assert_result("ln(e)", "1");
    assert_result("exp(1)", "2.718281828");
    assert_result("2^10", "1024");
    assert_result("pow(2,8)", "256");
    assert_result("abs(-7.5)", "7.5");
    assert_result("5!", "120");
    assert_result("fact(6)", "720");
    assert_result("floor(2.9)", "2");
    assert_result("ceil(2.1)", "3");
    assert_result("round(2.5)", "3");
    assert_result("round(-2.5)", "-3");
    assert_result("min(3,5)", "3");
    assert_result("max(3,5)", "5");
    assert_result("log2(32)", "5");
    assert_result("cbrt(27)", "3");
    assert_result("sinh(0)", "0");
    assert_result("cosh(0)", "1");
    assert_result("tanh(0)", "0");
}

#[test]
fn qalc_constants_implicit_and_approx_flag() {
    let mut q = Qalc::new();
    type_str(&mut q, "2pi");
    assert!(q.error().is_none());
    assert_eq!(q.result(), "6.283185307");
    assert!(q.is_approx());
    type_str(&mut q, "");
    q.clear();
    type_str(&mut q, "phi");
    assert_eq!(q.result(), "1.618033989");
    q.clear();
    type_str(&mut q, "tau");
    assert_eq!(q.result(), "6.283185307");
    q.clear();
    type_str(&mut q, "1+2");
    assert!(!q.is_approx());
    assert_eq!(q.result(), "3");
}

#[test]
fn qalc_degree_radian_mode_switches_trig() {
    let mut q = Qalc::new();
    assert!(q.toggle_angle());
    assert_eq!(q.angle(), AngleMode::Deg);
    type_str(&mut q, "sin(30)");
    assert_eq!(q.result(), "0.5");
    q.clear();
    type_str(&mut q, "asin(1)");
    assert_eq!(q.result(), "90");
    q.clear();
    type_str(&mut q, "tan(45)");
    assert_eq!(q.result(), "1");
    assert!(q.toggle_angle());
    assert_eq!(q.angle(), AngleMode::Rad);
    assert_eq!(q.result(), "1.619775191");
    q.clear();
    type_str(&mut q, "asin(1)");
    assert_eq!(q.result(), "1.570796327");
}

#[test]
fn qalc_bases_hex_bin_oct_and_literals() {
    let mut q = Qalc::new();
    type_str(&mut q, "255");
    q.cycle_base();
    assert_eq!(q.base(), Base::Hex);
    assert_eq!(q.result(), "0xff");
    q.cycle_base();
    assert_eq!(q.base(), Base::Bin);
    assert_eq!(q.result(), "0b11111111");
    q.cycle_base();
    assert_eq!(q.base(), Base::Oct);
    assert_eq!(q.result(), "0o377");
    q.cycle_base();
    assert_eq!(q.base(), Base::Dec);
    q.clear();
    type_str(&mut q, "0x1F+1");
    assert_eq!(q.result(), "32");
    q.clear();
    type_str(&mut q, "0b1010+0o17");
    assert_eq!(q.result(), "25");
}

#[test]
fn qalc_fraction_style_and_fallback() {
    let mut q = Qalc::new();
    assert!(q.toggle_style());
    assert_eq!(q.result_style(), ResultStyle::Fraction);
    type_str(&mut q, "4/6");
    assert_eq!(q.result(), "2/3");
    q.clear();
    type_str(&mut q, "1/3");
    assert_eq!(q.result(), "1/3");
    q.clear();
    type_str(&mut q, "0.5");
    assert_eq!(q.result(), "1/2");
    q.clear();
    type_str(&mut q, "sin(pi/2)");
    assert_eq!(q.result(), "1");
    q.clear();
    type_str(&mut q, "sqrt(2)");
    assert!(q.result().contains('.'));
}

#[test]
fn qalc_percent_mod_and_factorial_postfix() {
    assert_result("50%", "0.5");
    assert_result("5!", "120");
    assert_result("10 mod 3", "1");
    let mut q = Qalc::new();
    type_str(&mut q, "9 mod 4");
    assert_eq!(q.result(), "1");
    // 键盘上的 mod 键插入带空格的 " mod "
    q.clear();
    q.apply_hit(Hit::Key(30)); // 5
    q.apply_hit(Hit::Key(19)); // mod
    q.apply_hit(Hit::Key(35)); // 3
    assert_eq!(q.expr(), "5 mod 3");
    assert_eq!(q.result(), "2");
}

#[test]
fn qalc_error_states_and_recovery() {
    let mut q = Qalc::new();
    type_str(&mut q, "1/0");
    assert_eq!(q.error(), Some(CalcError::DivZero));
    assert_eq!(q.result(), "");
    assert!(!q.commit());
    assert_eq!(q.history_len(), 0);
    q.clear();
    assert!(q.error().is_none());
    assert_eq!(q.result(), "0");

    type_str(&mut q, "2+");
    assert_eq!(q.error(), Some(CalcError::Syntax));
    q.key(0x7F);
    assert!(q.error().is_none());
    assert_eq!(q.result(), "2");

    q.clear();
    type_str(&mut q, "foo(1)");
    assert_eq!(q.error(), Some(CalcError::UnknownFunc));
    q.clear();
    type_str(&mut q, "bar");
    assert_eq!(q.error(), Some(CalcError::UnknownName));
    q.clear();
    type_str(&mut q, "sqrt(-1)");
    assert_eq!(q.error(), Some(CalcError::Domain));
    q.clear();
    type_str(&mut q, "(-1)!");
    assert_eq!(q.error(), Some(CalcError::Domain));
    q.clear();
    type_str(&mut q, "2(3");
    assert_eq!(q.error(), Some(CalcError::Syntax));
}

#[test]
fn qalc_history_commit_recall_up_down_and_entry_click() {
    let mut q = Qalc::new();
    commit_str(&mut q, "1+2");
    assert_eq!(q.history_len(), 1);
    assert_eq!(q.ans(), 3.0);
    assert_eq!(q.history_entry(0).unwrap().expr(), "1+2");
    assert_eq!(q.history_entry(0).unwrap().result(), "3");
    q.clear();
    commit_str(&mut q, "6*7");
    assert_eq!(q.history_len(), 2);
    assert_eq!(q.ans(), 42.0);
    q.clear();
    commit_str(&mut q, "sqrt(16)");
    assert_eq!(q.history_len(), 3);

    q.clear();
    assert!(q.handle_ui_key(0x80)); // UI_UP
    assert_eq!(q.expr(), "sqrt(16)");
    assert!(q.handle_ui_key(0x80));
    assert_eq!(q.expr(), "6*7");
    assert!(q.handle_ui_key(0x80));
    assert_eq!(q.expr(), "1+2");
    assert_eq!(q.result(), "3");
    assert!(!q.handle_ui_key(0x80));
    assert!(q.handle_ui_key(0x81)); // UI_DOWN
    assert_eq!(q.expr(), "6*7");
    assert!(q.handle_ui_key(0x81));
    assert_eq!(q.expr(), "sqrt(16)");
    assert!(q.handle_ui_key(0x81));
    assert_eq!(q.expr(), "");
}

#[test]
fn qalc_history_capacity_keeps_newest_entries() {
    let mut q = Qalc::new();
    let mut i = 0;
    while i < HISTORY_CAP + 3 {
        q.clear();
        // 使用简单表达式 "i" → 结果等于 i
        let mut buf = [0u8; 8];
        let s = fmt_u64_test(i, &mut buf);
        type_str(&mut q, s);
        assert!(q.commit());
        i += 1;
    }
    assert_eq!(q.history_len(), HISTORY_CAP);
    let expected_first = "3";
    assert_eq!(q.history_entry(0).unwrap().expr(), expected_first);
    let last = HISTORY_CAP + 2;
    let mut buf = [0u8; 8];
    assert_eq!(q.history_entry(HISTORY_CAP - 1).unwrap().expr(), fmt_u64_test(last, &mut buf));
}

fn fmt_u64_test(mut v: usize, buf: &mut [u8; 8]) -> &str {
    let mut tmp = [0u8; 8];
    let mut n = 0;
    if v == 0 {
        tmp[0] = b'0';
        n = 1;
    }
    while v > 0 {
        tmp[n] = b'0' + (v % 10) as u8;
        n += 1;
        v /= 10;
    }
    for i in 0..n {
        buf[i] = tmp[n - 1 - i];
    }
    core::str::from_utf8(&buf[..n]).unwrap()
}

#[test]
fn qalc_store_x_and_ans_variables() {
    let mut q = Qalc::new();
    type_str(&mut q, "3+4");
    assert!(q.apply_hit(Hit::Key(43))); // STO
    assert_eq!(q.x_value(), 7.0);
    assert_eq!(q.status(), "x = 7");
    q.clear();
    type_str(&mut q, "x*2");
    assert_eq!(q.result(), "14");
    q.clear();
    type_str(&mut q, "10+5");
    assert!(q.commit());
    assert_eq!(q.ans(), 15.0);
    q.clear();
    type_str(&mut q, "ans+1");
    assert_eq!(q.result(), "16");
    q.clear();
    // 错误的表达式不能 STO
    type_str(&mut q, "1/0");
    assert!(!q.apply_hit(Hit::Key(43)));
    assert_eq!(q.x_value(), 7.0);
}

#[test]
fn qalc_keyboard_backspace_negate_escape_and_full_buffer() {
    let mut q = Qalc::new();
    type_str(&mut q, "12");
    assert_eq!(q.expr(), "12");
    assert!(q.key(0x7F));
    assert_eq!(q.expr(), "1");
    assert!(q.apply_hit(Hit::Key(39))); // +/- (right row3 col2)
    assert_eq!(q.expr(), "-1");
    assert!(q.apply_hit(Hit::Key(39)));
    assert_eq!(q.expr(), "1");
    assert!(q.key(b'='));
    assert_eq!(q.history_len(), 1);
    assert!(q.key(0x1B));
    assert_eq!(q.expr(), "");
    assert!(!q.key(0x1B));

    q.clear();
    let long = "1".repeat(EXPR_CAP + 5);
    for b in long.bytes() {
        q.key(b);
    }
    assert_eq!(q.expr().len(), EXPR_CAP);
    assert!(!q.key(b'1'));
}

#[test]
fn qalc_formatting_scientific_and_zero_negative_zero() {
    let mut buf = [0u8; RESULT_CAP];
    assert_eq!(format_value(1.5e-10, Base::Dec, ResultStyle::Normal, &mut buf), "1.5e-10");
    assert_eq!(format_value(1.0e12, Base::Dec, ResultStyle::Normal, &mut buf), "1e+12");
    assert_eq!(format_value(-0.0, Base::Dec, ResultStyle::Normal, &mut buf), "0");
    assert_eq!(format_value(-255.0, Base::Hex, ResultStyle::Normal, &mut buf), "-0xff");
    assert_eq!(format_value(1.234567890123, Base::Dec, ResultStyle::Normal, &mut buf), "1.23456789");
    assert_eq!(format_value(42.0, Base::Dec, ResultStyle::Fraction, &mut buf), "42");
    assert_eq!(format_value(-0.75, Base::Dec, ResultStyle::Fraction, &mut buf), "-3/4");
}

#[test]
fn qalc_evaluate_api_and_error_messages() {
    let (v, approx) = evaluate(b"2+3*4", AngleMode::Rad, 0.0, 2.0).unwrap();
    assert_eq!(v, 14.0);
    assert!(!approx);
    let (v, _) = evaluate(b"x+ans", AngleMode::Rad, 10.0, 5.0).unwrap();
    assert_eq!(v, 15.0);
    assert_eq!(evaluate(b"", AngleMode::Rad, 0.0, 2.0).unwrap_err(), CalcError::Syntax);
    assert_eq!(evaluate(b"1/0", AngleMode::Rad, 0.0, 2.0).unwrap_err(), CalcError::DivZero);
    assert_eq!(CalcError::DivZero.message(), "除数不能为零");
    assert_eq!(CalcError::Syntax.message(), "语法错误");
}

#[test]
fn qalc_toggle_base_style_angle_setters() {
    let mut q = Qalc::new();
    assert!(q.set_angle(AngleMode::Deg));
    assert!(!q.set_angle(AngleMode::Deg));
    assert!(q.set_base(Base::Hex));
    assert!(!q.set_base(Base::Hex));
    assert!(q.set_style(ResultStyle::Fraction));
    assert!(!q.set_style(ResultStyle::Fraction));
    assert!(q.toggle_history());
    assert!(!q.history_open());
    assert!(q.toggle_history());
    assert!(q.history_open());
}

#[test]
fn qalc_zero_power_and_domain_cases() {
    assert_eq!(evaluate(b"0^0", AngleMode::Rad, 0.0, 2.0).unwrap().0, 1.0);
    assert_eq!(evaluate(b"0^2", AngleMode::Rad, 0.0, 2.0).unwrap().0, 0.0);
    assert_eq!(evaluate(b"0^-1", AngleMode::Rad, 0.0, 2.0).unwrap_err(), CalcError::DivZero);
    assert_eq!(evaluate(b"(-2)^3", AngleMode::Rad, 0.0, 2.0).unwrap().0, -8.0);
    assert_eq!(evaluate(b"(-8)^(1/3)", AngleMode::Rad, 0.0, 2.0).unwrap_err(), CalcError::Domain);
    assert_eq!(evaluate(b"log(0)", AngleMode::Rad, 0.0, 2.0).unwrap_err(), CalcError::Domain);
    assert_eq!(evaluate(b"10 mod 0", AngleMode::Rad, 0.0, 2.0).unwrap_err(), CalcError::DivZero);
    assert_eq!(evaluate(b"1e309", AngleMode::Rad, 0.0, 2.0).unwrap_err(), CalcError::Overflow);
}