//! ADR-868：Qalculate! GTK 风格计算器（独立 crate `aui-qalc`）在 AUI 桌面里的接入验收。
//!
//! 覆盖：启动器第 8 项入口（下标 7）、700×640 窗口几何与 45 键布局、表达式预览、
//! 键盘/鼠标输入、模式胶囊切换、历史点击与方向键回溯、错误态、悬停手形、
//! 局部脏区重绘与全屏逐像素一致，并支持 `AURORA_QALC_DUMP_DIR` 导出 PPM 目检。

use aui_core::Rect;
use aui_render::MemoryTarget;

use aui_qalc::{AngleMode, Base, CalcError, Hit, ResultStyle, KEY_COUNT};

use crate::{rect, App, CursorShape, Desktop, Update, T_BG2, T_BG3, T_BTN_HOVER};

fn render_full(d: &Desktop) -> Vec<u32> {
    let (w, h) = d.screen();
    let mut buf = vec![0u32; w as usize * h as usize];
    {
        let mut mt = MemoryTarget::new(&mut buf, w, h, w as usize);
        d.render(&mut mt, rect(0, 0, w, h));
    }
    buf
}

fn render_into(d: &Desktop, buf: &mut [u32], clip: Rect) {
    let (w, h) = d.screen();
    let mut mt = MemoryTarget::new(buf, w, h, w as usize);
    d.render(&mut mt, clip);
}

fn px(buf: &[u32], x: u16, y: u16) -> u32 {
    buf[y as usize * 1280 + x as usize]
}

fn center(r: Rect) -> (u16, u16) {
    (r.origin.x.0 + r.w.0 / 2, r.origin.y.0 + r.h.0 / 2)
}

fn click_center(d: &mut Desktop, r: Rect) -> Update {
    let (x, y) = center(r);
    d.on_click(x, y)
}

fn maybe_dump(d: &Desktop, label: &str) {
    let Ok(dir) = std::env::var("AURORA_QALC_DUMP_DIR") else {
        return;
    };
    let _ = std::fs::create_dir_all(&dir);
    let (w, h) = d.screen();
    let buf = render_full(d);
    dump_ppm(&format!("{dir}/{label}.ppm"), &buf, w, h);
}

fn dump_ppm(path: &str, buf: &[u32], w: u16, h: u16) {
    let mut out = format!("P6\n{w} {h}\n255\n").into_bytes();
    for &p in buf {
        out.push(((p >> 16) & 0xFF) as u8);
        out.push(((p >> 8) & 0xFF) as u8);
        out.push((p & 0xFF) as u8);
    }
    let _ = std::fs::write(path, out);
}

fn open_qalc(d: &mut Desktop) {
    click_center(d, d.dock_item_rect(0));
    assert!(d.launcher_open);
    let tile = d.launcher_tile_rect(7);
    let u = click_center(d, tile);
    assert!(!u.is_empty(), "点启动器「计算器」应打开窗口并关闭启动器");
    assert!(!d.launcher_open);
    assert_eq!(d.focused_app(), Some(App::Calculator));
    assert!(d.wins[App::Calculator.index()].open);
}

fn content(d: &Desktop) -> Rect {
    d.content_rect(App::Calculator)
}

fn hit_rect(d: &Desktop, hit: Hit) -> Rect {
    d.calc
        .control_rect(content(d), hit)
        .unwrap_or_else(|| panic!("缺少控件矩形 {hit:?}"))
}

fn click_hit(d: &mut Desktop, hit: Hit) -> Update {
    let r = hit_rect(d, hit);
    let (x, y) = center(r);
    d.on_click(x, y)
}

fn type_str(d: &mut Desktop, s: &str) {
    for b in s.bytes() {
        let _ = d.on_key(b);
    }
}

fn apply_dirty_compare(d: &mut Desktop, buf: &mut Vec<u32>, u: &Update, label: &str) {
    for k in 0..u.len() {
        if let Some(r) = u.get(k) {
            render_into(d, buf, r);
        }
    }
    let fresh = render_full(d);
    for y in 0..d.screen().1 {
        for x in 0..d.screen().0 {
            let i = y as usize * 1280 + x as usize;
            assert_eq!(
                buf[i], fresh[i],
                "局部脏区重绘与全屏不一致：{label} 首个差异像素 ({x},{y})"
            );
        }
    }
}

fn rect_inside(inner: Rect, outer: Rect) -> bool {
    inner.origin.x.0 >= outer.origin.x.0
        && inner.origin.y.0 >= outer.origin.y.0
        && inner.origin.x.0.saturating_add(inner.w.0) <= outer.origin.x.0.saturating_add(outer.w.0)
        && inner.origin.y.0.saturating_add(inner.h.0) <= outer.origin.y.0.saturating_add(outer.h.0)
}

#[test]
fn qalc_launches_from_launcher_with_qalculate_window_geometry_and_layout() {
    let mut d = Desktop::new(1280, 800);
    assert!(!d.wins[App::Calculator.index()].open, "计算器默认关闭");
    assert_eq!(App::Calculator.title(), "计算器");
    open_qalc(&mut d);
    assert_eq!(d.win_rect(App::Calculator), rect(290, 40, 700, 640));
    assert_eq!(d.win_min_size(App::Calculator), (560, 560));
    let c = content(&d);
    assert_eq!(c, rect(291, 78, 698, 601));
    // 45 个按键、4 个模式胶囊全部落在正文内，左右两组键盘互不重叠
    for i in 0..KEY_COUNT {
        let r = hit_rect(&d, Hit::Key(i));
        assert!(rect_inside(r, c), "按键 {i} 越出正文: {r:?}");
        assert!(r.w.0 >= 30 && r.h.0 >= 36, "按键 {i} 过小: {r:?}");
    }
    let k0 = hit_rect(&d, Hit::Key(0));
    let k24 = hit_rect(&d, Hit::Key(24));
    let k25 = hit_rect(&d, Hit::Key(25));
    let k44 = hit_rect(&d, Hit::Key(44));
    assert_eq!(k0.origin.y.0, k25.origin.y.0, "左右键盘首行对齐");
    assert!(
        k24.origin.x.0 + k24.w.0 < k25.origin.x.0,
        "科学键区与数字键区之间应有固定间隙"
    );
    assert_eq!(k44.origin.y.0 + k44.h.0, k24.origin.y.0 + k24.h.0, "左右键盘末行底缘对齐");
    for hit in [Hit::Angle, Hit::Base, Hit::Fraction, Hit::HistoryToggle] {
        let r = hit_rect(&d, hit);
        assert!(rect_inside(r, c), "模式胶囊 {hit:?} 越界");
    }
    let buf = render_full(&d);
    // 正文底为 bg2；数字键底为 bg3。
    assert_eq!(px(&buf, c.origin.x.0 + 4, c.origin.y.0 + c.h.0 / 2), crate::rgb(T_BG2));
    let k7 = hit_rect(&d, Hit::Key(25));
    assert_eq!(
        px(&buf, k7.origin.x.0 + 8, k7.origin.y.0 + k7.h.0 - 10),
        crate::rgb(T_BG3),
        "数字键应为 bg3 圆角底"
    );
    maybe_dump(&d, "qalc-initial");
}

#[test]
fn qalc_minimum_window_keeps_keypad_legible() {
    let d = Desktop::new(1280, 800);
    // 最小窗口 560×560 → 正文 558×521；按键高度仍需容得下 scale 2 字形。
    let min_content = rect(0, 0, 558, 521);
    let k = d
        .calc
        .control_rect(min_content, Hit::Key(25))
        .expect("min key");
    assert!(k.w.0 >= 40 && k.h.0 >= 32, "最小窗口按键过小: {k:?}");
    let k44 = d.calc.control_rect(min_content, Hit::Key(44)).unwrap();
    assert!(k44.origin.y.0 + k44.h.0 <= 521 - 14);
}

#[test]
fn qalc_keyboard_typing_live_preview_history_and_arrow_recall() {
    let mut d = Desktop::new(1280, 800);
    open_qalc(&mut d);
    let mut buf = render_full(&d);

    // 实时预览：未按 Enter 前不进历史。
    let u = d.on_key(b's');
    apply_dirty_compare(&mut d, &mut buf, &u, "type s");
    type_str(&mut d, "qrt(32)");
    assert_eq!(d.calc.expr(), "sqrt(32)");
    assert!(d.calc.error().is_none());
    assert_eq!(d.calc.result(), "5.656854249");
    assert_eq!(d.calc.history_len(), 0);
    let u = d.on_key(0x0D);
    assert!(!u.is_empty());
    apply_dirty_compare(&mut d, &mut buf, &u, "commit sqrt32");
    assert_eq!(d.calc.history_len(), 1);
    assert_eq!(d.calc.history_entry(0).unwrap().expr(), "sqrt(32)");
    assert_eq!(d.calc.history_entry(0).unwrap().result(), "5.656854249");
    maybe_dump(&d, "qalc-history");

    // Esc 清空表达式；再算 5+2*3。
    let u = d.on_key(0x1B);
    assert!(!u.is_empty());
    apply_dirty_compare(&mut d, &mut buf, &u, "clear esc");
    assert_eq!(d.calc.expr(), "");
    type_str(&mut d, "5+2*3=");
    assert_eq!(d.calc.result(), "11");
    assert_eq!(d.calc.history_len(), 2);

    // 除零错误态：状态下显示错误，不写历史；编辑或 AC 可恢复。
    let u = d.on_key(0x1B);
    apply_dirty_compare(&mut d, &mut buf, &u, "clear after 11");
    type_str(&mut d, "1/0");
    assert_eq!(d.calc.error(), Some(CalcError::DivZero));
    assert_eq!(d.calc.result(), "");
    // 先把输入 1/0 的脏区重绘进 buf，再验证错误态按 = 不改状态也不留脏。
    buf = render_full(&d);
    let u = d.on_key(b'=');
    apply_dirty_compare(&mut d, &mut buf, &u, "equals on error");
    assert_eq!(d.calc.history_len(), 2);
    maybe_dump(&d, "qalc-error");
    let u = d.on_key(0x7F);
    apply_dirty_compare(&mut d, &mut buf, &u, "backspace error");
    assert_eq!(d.calc.expr(), "1/");
    click_hit(&mut d, Hit::Key(42)); // AC
    assert_eq!(d.calc.expr(), "");

    // 方向键回溯历史：Up 取更旧，Down 取更新。
    let u = d.on_ui_key(aui_editor::UI_UP);
    assert!(!u.is_empty());
    apply_dirty_compare(&mut d, &mut buf, &u, "ui up newest");
    assert_eq!(d.calc.expr(), "5+2*3");
    let u = d.on_ui_key(aui_editor::UI_UP);
    apply_dirty_compare(&mut d, &mut buf, &u, "ui up older");
    assert_eq!(d.calc.expr(), "sqrt(32)");
    let u = d.on_ui_key(aui_editor::UI_DOWN);
    apply_dirty_compare(&mut d, &mut buf, &u, "ui down");
    assert_eq!(d.calc.expr(), "5+2*3");
    let u = d.on_ui_key(aui_editor::UI_DOWN);
    apply_dirty_compare(&mut d, &mut buf, &u, "ui down blank");
    assert_eq!(d.calc.expr(), "");
}

#[test]
fn qalc_mouse_keys_pills_history_hover_and_dirty_render() {
    let mut d = Desktop::new(1280, 800);
    open_qalc(&mut d);
    let mut buf = render_full(&d);

    // 7 + 8 = → 15（全部走鼠标点击键盘）
    for hit in [Hit::Key(25), Hit::Key(40), Hit::Key(26), Hit::Key(44)] {
        let u = click_hit(&mut d, hit);
        assert!(!u.is_empty(), "点击 {hit:?} 应有脏区");
        apply_dirty_compare(&mut d, &mut buf, &u, "click key");
    }
    assert_eq!(d.calc.expr(), "7+8");
    assert_eq!(d.calc.result(), "15");
    assert_eq!(d.calc.history_len(), 1);
    let u = click_hit(&mut d, Hit::Key(42)); // AC
    apply_dirty_compare(&mut d, &mut buf, &u, "click AC");
    assert_eq!(d.calc.expr(), "");

    // 255 → DEG → HEX → a/b
    type_str(&mut d, "255");
    let u = click_hit(&mut d, Hit::Angle);
    apply_dirty_compare(&mut d, &mut buf, &u, "toggle angle");
    assert_eq!(d.calc.angle(), AngleMode::Deg);
    let u = click_hit(&mut d, Hit::Base);
    apply_dirty_compare(&mut d, &mut buf, &u, "toggle base");
    assert_eq!(d.calc.base(), Base::Hex);
    assert_eq!(d.calc.result(), "0xff");
    let u = click_hit(&mut d, Hit::Fraction);
    apply_dirty_compare(&mut d, &mut buf, &u, "toggle fraction");
    assert_eq!(d.calc.result_style(), ResultStyle::Fraction);
    // 连点 3 次回到十进制，0.75 → 3/4。
    for label in ["base oct", "base bin", "base dec"] {
        let u = click_hit(&mut d, Hit::Base);
        apply_dirty_compare(&mut d, &mut buf, &u, label);
    }
    assert_eq!(d.calc.base(), Base::Dec);
    let u = click_hit(&mut d, Hit::Key(42));
    apply_dirty_compare(&mut d, &mut buf, &u, "clear for fraction");
    for hit in [Hit::Key(37), Hit::Key(38), Hit::Key(25), Hit::Key(30)] {
        let u = click_hit(&mut d, hit);
        apply_dirty_compare(&mut d, &mut buf, &u, "type 0.75 keys");
    }
    assert_eq!(d.calc.expr(), "0.75");
    assert_eq!(d.calc.result(), "3/4");
    maybe_dump(&d, "qalc-fraction");

    // 历史面板开关：关闭后键盘区变高。
    let key_before = hit_rect(&d, Hit::Key(0)).h.0;
    let u = click_hit(&mut d, Hit::HistoryToggle);
    apply_dirty_compare(&mut d, &mut buf, &u, "close history");
    assert!(!d.calc.history_open());
    let key_after = hit_rect(&d, Hit::Key(0)).h.0;
    assert!(key_after > key_before, "关闭历史后键盘应变高: {key_before} -> {key_after}");
    let u = click_hit(&mut d, Hit::HistoryToggle);
    apply_dirty_compare(&mut d, &mut buf, &u, "open history");
    assert!(d.calc.history_open());

    // 点击历史最新一行恢复 7+8。
    let u = click_hit(&mut d, Hit::History(0));
    apply_dirty_compare(&mut d, &mut buf, &u, "click history row");
    assert_eq!(d.calc.expr(), "7+8");
    assert_eq!(d.calc.result(), "15");
    maybe_dump(&d, "qalc-history-selected");

    // 悬停：按键高亮 + 手形；移出正文空白 → 箭头。
    let k = hit_rect(&d, Hit::Key(26));
    let (hx, hy) = center(k);
    let u = d.on_pointer_move(hx, hy, false);
    assert_eq!(d.hover_rect_at(hx, hy), Some(k));
    apply_dirty_compare(&mut d, &mut buf, &u, "hover key");
    assert_eq!(d.cursor_shape(), CursorShape::Hand);
    let hover_buf = render_full(&d);
    assert_eq!(
        px(&hover_buf, k.origin.x.0 + 8, k.origin.y.0 + k.h.0 - 10),
        crate::rgb(T_BTN_HOVER),
        "悬停数字键应改为 btn_hover 底"
    );
    maybe_dump(&d, "qalc-hover");
    // 正文左侧内边距空白区（离窗口边缘 > 6px，避开缩放热区）不命中任何控件。
    let ex = content(&d).origin.x.0 + 8;
    let ey = content(&d).origin.y.0 + 260;
    let u = d.on_pointer_move(ex, ey, false);
    assert_eq!(d.hover_rect_at(ex, ey), None);
    apply_dirty_compare(&mut d, &mut buf, &u, "leave key");
    assert_eq!(d.cursor_shape(), CursorShape::Arrow);

    // 顶部第 1 个模式胶囊悬停也应是手形。
    let a = hit_rect(&d, Hit::Angle);
    let (ax, ay) = center(a);
    let u = d.on_pointer_move(ax, ay, false);
    assert_eq!(d.hover_rect_at(ax, ay), Some(a));
    apply_dirty_compare(&mut d, &mut buf, &u, "hover angle");
    assert_eq!(d.cursor_shape(), CursorShape::Hand);
}

#[test]
fn qalc_click_keypad_math_and_sign_negation_and_sto() {
    let mut d = Desktop::new(1280, 800);
    open_qalc(&mut d);
    // 用键盘 + 鼠标混用：6 × 7 = 42，STO 写入 x，再算 x 变量。
    for hit in [Hit::Key(31), Hit::Key(32), Hit::Key(25)] {
        click_hit(&mut d, hit);
    }
    assert_eq!(d.calc.expr(), "6*7");
    assert_eq!(d.calc.result(), "42");
    let u = click_hit(&mut d, Hit::Key(43)); // STO
    assert!(!u.is_empty());
    assert_eq!(d.calc.x_value(), 42.0);
    click_hit(&mut d, Hit::Key(42)); // AC
    type_str(&mut d, "x+8");
    assert_eq!(d.calc.result(), "50");
    click_hit(&mut d, Hit::Key(42));
    for hit in [Hit::Key(33), Hit::Key(39)] {
        // 1 +/- → -1
        click_hit(&mut d, hit);
    }
    assert_eq!(d.calc.expr(), "-1");
    assert_eq!(d.calc.result(), "-1");
}

#[test]
fn qalc_feature_off_returns_none_for_launcher_tile() {
    #[cfg(not(feature = "qalc"))]
    assert_eq!(crate::launcher_app(7), None);
}