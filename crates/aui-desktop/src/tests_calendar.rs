//! ADR-863：日历（独立 crate `aui-calendar`）在 AUI 桌面里的接入验收。
//!
//! 覆盖：启动器第 9 项入口、1040×680 窗口几何、月/周/日/年视图切换、搜索聚焦与
//! Esc、新建/保存/删除弹窗、悬停手形与局部脏区重绘和全屏逐像素一致。

use aui_calendar::{Date, View};
use aui_core::Rect;
use aui_render::MemoryTarget;

use crate::{accent_rgba, rect, Desktop, App, CursorShape, Update, T_BG1, T_BG2};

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
    let Ok(dir) = std::env::var("AURORA_CAL_DUMP_DIR") else {
        return;
    };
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

fn open_calendar(d: &mut Desktop) {
    click_center(d, d.dock_item_rect(0));
    assert!(d.launcher_open);
    let tile = d.launcher_tile_rect(8);
    let u = click_center(d, tile);
    assert!(!u.is_empty(), "点启动器「日历」应打开窗口并关闭启动器");
    assert!(!d.launcher_open);
    assert_eq!(d.focused_app(), Some(App::Calendar));
    assert!(d.wins[App::Calendar.index()].open);
}

fn content(d: &Desktop) -> Rect {
    d.content_rect(App::Calendar)
}

fn rect_has_color(buf: &[u32], r: Rect, color: u32) -> bool {
    let y1 = r.origin.y.0 + r.h.0;
    let x1 = r.origin.x.0 + r.w.0;
    let mut y = r.origin.y.0;
    while y < y1 {
        let mut x = r.origin.x.0;
        while x < x1 {
            if px(buf, x, y) == color {
                return true;
            }
            x += 1;
        }
        y += 1;
    }
    false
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

#[test]
fn calendar_launches_from_launcher_with_dayflow_window_geometry() {
    let mut d = Desktop::new(1280, 800);
    assert!(!d.wins[App::Calendar.index()].open, "日历默认关闭");
    assert_eq!(App::Calendar.title(), "日历");
    open_calendar(&mut d);
    assert_eq!(d.win_rect(App::Calendar), rect(120, 70, 1040, 680));
    assert_eq!(d.win_min_size(App::Calendar), (860, 600));
    let c = content(&d);
    assert_eq!(c, rect(121, 108, 1038, 641));
    let buf = render_full(&d);
    // 侧栏 bg1、正文 bg2，并出现强调色（今天圆点/主按钮）与分类色事件条。
    assert_eq!(px(&buf, c.origin.x.0 + 4, c.origin.y.0 + 300), rgb_bg1());
    assert_eq!(
        px(&buf, c.origin.x.0 + c.w.0 - 4, c.origin.y.0 + 300),
        rgb_bg2()
    );
    assert!(
        rect_has_color(&buf, c, accent_rgba(d.accent)),
        "日历正文应出现强调色（今天/主操作）"
    );
    assert!(
        rect_has_color(&buf, c, aui_calendar::ui::cal_color(0)),
        "日历正文应出现 Product Team 分类色事件条"
    );
    maybe_dump(&d, "calendar-month");
}

fn rgb_bg1() -> u32 {
    crate::rgb(T_BG1)
}
fn rgb_bg2() -> u32 {
    crate::rgb(T_BG2)
}

#[test]
fn calendar_views_search_modal_keyboard_and_wheel() {
    let mut d = Desktop::new(1280, 800);
    d.tick(Some(0));
    open_calendar(&mut d);
    let c = content(&d);
    let mut buf = render_full(&d);

    // 顶部工具栏几何：新建 (331,117,28,28)、日周月年 4×52、搜索 (979,117,164,28)。
    let new_btn = rect(c.origin.x.0 + 196 + 14, c.origin.y.0 + 9, 28, 28);
    let tab0 = rect(c.origin.x.0 + 196 + (c.w.0 - 196 - 208) / 2, c.origin.y.0 + 9, 52, 28);
    let search = rect(c.origin.x.0 + c.w.0 - 16 - 164, c.origin.y.0 + 9, 164, 28);

    // 视图切换：周 / 月 / 年。
    let u = click_center(&mut d, rect(tab0.origin.x.0 + 52, tab0.origin.y.0, 52, 28));
    assert_eq!(d.calendar.view(), View::Week);
    apply_dirty_compare(&mut d, &mut buf, &u, "switch week");
    maybe_dump(&d, "calendar-week");
    let u = click_center(&mut d, rect(tab0.origin.x.0 + 156, tab0.origin.y.0, 52, 28));
    assert_eq!(d.calendar.view(), View::Year);
    apply_dirty_compare(&mut d, &mut buf, &u, "switch year");
    maybe_dump(&d, "calendar-year");
    let u = click_center(&mut d, tab0);
    assert_eq!(d.calendar.view(), View::Day);
    apply_dirty_compare(&mut d, &mut buf, &u, "switch day");
    maybe_dump(&d, "calendar-day");
    let u = click_center(&mut d, rect(tab0.origin.x.0 + 104, tab0.origin.y.0, 52, 28));
    assert_eq!(d.calendar.view(), View::Month);
    apply_dirty_compare(&mut d, &mut buf, &u, "switch month");

    // 搜索框点击聚焦、键入字母、Esc 失焦。
    let u = click_center(&mut d, search);
    assert!(d.calendar.search_focus());
    apply_dirty_compare(&mut d, &mut buf, &u, "focus search");
    let u = d.on_key(b'o');
    assert_eq!(d.calendar.query(), "o");
    apply_dirty_compare(&mut d, &mut buf, &u, "search type");
    let u = d.on_key(0x1B);
    assert!(!d.calendar.search_focus());
    apply_dirty_compare(&mut d, &mut buf, &u, "esc search");

    // 新建弹窗：点击 + / 键盘输入标题 / Enter 保存。
    let before = d.calendar.len();
    let u = click_center(&mut d, new_btn);
    assert!(d.calendar.edit().is_some());
    apply_dirty_compare(&mut d, &mut buf, &u, "open modal");
    maybe_dump(&d, "calendar-modal");
    for ch in b"Hi" {
        let u = d.on_key(*ch);
        assert!(!u.is_empty());
        apply_dirty_compare(&mut d, &mut buf, &u, "modal type");
    }
    let u = d.on_key(0x0D);
    assert!(d.calendar.edit().is_none());
    assert_eq!(d.calendar.len(), before + 1);
    apply_dirty_compare(&mut d, &mut buf, &u, "save modal");

    // Esc 取消新建弹窗。
    let u = d.on_key(b'N');
    assert!(d.calendar.edit().is_some());
    apply_dirty_compare(&mut d, &mut buf, &u, "open via N");
    let u = d.on_key(0x1B);
    assert!(d.calendar.edit().is_none());
    apply_dirty_compare(&mut d, &mut buf, &u, "cancel modal");

    // 悬停 + 按钮 → 手形；离开 → 箭头。
    let (nx, ny) = center(new_btn);
    let u = d.on_pointer_move(nx, ny, false);
    assert_eq!(d.hover_rect_at(nx, ny), Some(new_btn));
    apply_dirty_compare(&mut d, &mut buf, &u, "hover new");
    assert_eq!(d.cursor_shape(), CursorShape::Hand);
    let u = d.on_pointer_move(c.origin.x.0 + 779, c.origin.y.0 + 23, false);
    assert_eq!(d.hover_rect_at(c.origin.x.0 + 779, c.origin.y.0 + 23), None);
    apply_dirty_compare(&mut d, &mut buf, &u, "leave new");
    assert_eq!(d.cursor_shape(), CursorShape::Arrow);

    // 滚轮在正文中切到上一个月。
    let before_month = d.calendar.cursor().m;
    d.on_pointer_move(c.origin.x.0 + 220, c.origin.y.0 + 300, false);
    let u = d.on_wheel(1);
    assert_ne!(d.calendar.cursor().m, before_month);
    apply_dirty_compare(&mut d, &mut buf, &u, "wheel prev");

    // 键盘 N/N 输入聚焦 / 方向键导航。
    d.on_key(0x1B);
    let u = d.on_ui_key(aui_editor::UI_RIGHT);
    assert!(!u.is_empty());
    apply_dirty_compare(&mut d, &mut buf, &u, "ui key right");
    let _ = Date::new(2026, 12, 26);
}

#[test]
fn calendar_feature_off_returns_none_for_launcher_tile() {
    #[cfg(not(feature = "calendar"))]
    assert_eq!(crate::launcher_app(8), None);
}
