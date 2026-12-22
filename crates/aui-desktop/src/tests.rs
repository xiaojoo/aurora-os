//! `aui-desktop` 宿主测试：状态转换、命中、六个应用、脏矩形、裁剪与像素锚点。

use aui_core::Rect;
use aui_render::MemoryTarget;
use aui_widgets::theme::color as tc;

use crate::apps::{
    sort_order, write_hms, FileDir, IconSize, SortKey, DEFAULT_ORDER, ICONS, ICON_COUNT,
};
use crate::{
    fmt_uptime, rgb, wallpaper_color, App, Desktop, Update, ACCENTS, ACCENT_NAMES, CALC_KEYS,
    WALLPAPER_NAMES,
};

fn screen() -> Desktop {
    Desktop::new(1280, 800)
}

fn center(r: Rect) -> (u16, u16) {
    (r.origin.x.0 + r.w.0 / 2, r.origin.y.0 + r.h.0 / 2)
}

fn open_via_dock(d: &mut Desktop, app: App) -> Update {
    let slot = app.index() + 1;
    let (x, y) = center(d.dock_item_rect(slot));
    d.on_click(x, y)
}

fn type_str(d: &mut Desktop, s: &str) {
    for b in s.bytes() {
        d.on_key(b);
    }
}

fn render_full(d: &Desktop) -> Vec<u32> {
    let (w, h) = d.screen();
    let mut buf = vec![0u32; w as usize * h as usize];
    {
        let mut mt = MemoryTarget::new(&mut buf, w, h, w as usize);
        d.render(&mut mt, crate::rect(0, 0, w, h));
    }
    buf
}

fn px(buf: &[u32], x: u16, y: u16, w: u16) -> u32 {
    buf[y as usize * w as usize + x as usize]
}

#[test]
fn new_desktop_initial_state_and_grid() {
    let d = screen();
    assert_eq!(d.screen(), (1280, 800));
    assert_eq!(d.wallpaper, 0);
    assert_eq!(d.accent, 0);
    assert_eq!(d.icon_size, IconSize::Small);
    assert_eq!(d.sort_key, SortKey::Name);
    assert_eq!(d.order, DEFAULT_ORDER);
    assert_eq!(d.focus, -1);
    assert_eq!(d.selected_icon, -1);
    assert!(!d.launcher_open && !d.control_open && !d.ctx.open);
    assert!(d.wins.iter().all(|w| !w.open));
    // host-ui 语义：列优先排布，1280×800 下 78×92 的格子一列 7 行
    let (cols, rows) = d.icon_cols_rows();
    assert!(cols >= 10);
    assert_eq!(rows, 7);
    let c0 = d.icon_cell_rect(0);
    let c1 = d.icon_cell_rect(1);
    let c7 = d.icon_cell_rect(7 % ICON_COUNT);
    assert_eq!((c0.origin.x.0, c0.origin.y.0), (8, 44));
    assert_eq!(c1.origin.x.0, 8);
    assert_eq!(c1.origin.y.0, 44 + 92);
    // 第 7 个位置（不存在，只有 6 个图标）：第 6 个图标仍在本列
    assert_eq!(c7.origin.x.0, 8);
}

#[test]
fn icon_select_then_open() {
    let mut d = screen();
    let (x, y) = center(d.icon_cell_rect(2)); // 终端
    let u = d.on_click(x, y);
    assert!(!u.is_empty());
    assert_eq!(d.selected_icon, 2);
    assert!(!d.wins[App::Terminal.index()].open);
    let u = d.on_click(x, y);
    assert!(!u.is_empty());
    assert!(d.wins[App::Terminal.index()].open);
    assert_eq!(d.focused_app(), Some(App::Terminal));
}

#[test]
fn icon_selection_switch_and_background_clear() {
    let mut d = screen();
    let (x0, y0) = center(d.icon_cell_rect(0));
    let (x1, y1) = center(d.icon_cell_rect(1));
    d.on_click(x0, y0);
    assert_eq!(d.selected_icon, 0);
    d.on_click(x1, y1);
    assert_eq!(d.selected_icon, 1);
    let u = d.on_click(900, 300); // 空白桌面
    assert!(!u.is_empty());
    assert_eq!(d.selected_icon, -1);
}

#[test]
fn dock_open_focus_minimize_restore() {
    let mut d = screen();
    open_via_dock(&mut d, App::Calculator);
    assert!(d.wins[App::Calculator.index()].open);
    assert_eq!(d.focused_app(), Some(App::Calculator));
    open_via_dock(&mut d, App::Files);
    assert_eq!(d.focused_app(), Some(App::Files));
    // 点计算器的 Dock 槽：聚焦切回
    open_via_dock(&mut d, App::Calculator);
    assert_eq!(d.focused_app(), Some(App::Calculator));
    // 再次点聚焦中的应用：最小化，焦点回退到窗口栈顶（MRU）仍可见的 Files
    open_via_dock(&mut d, App::Calculator);
    assert!(d.wins[App::Calculator.index()].minimized);
    assert_eq!(d.focused_app(), Some(App::Files));
    // 再点：恢复并聚焦
    open_via_dock(&mut d, App::Calculator);
    assert!(!d.wins[App::Calculator.index()].minimized);
    assert_eq!(d.focused_app(), Some(App::Calculator));
}

#[test]
fn launcher_tiles_outside_click_and_escape() {
    let mut d = screen();
    let (sx, sy) = center(d.dock_item_rect(0));
    d.on_click(sx, sy);
    assert!(d.launcher_open);
    // 打开编辑器：启动器关闭，窗口打开并聚焦
    let (tx, ty) = center(d.launcher_tile_rect(App::Editor.index()));
    let u = d.on_click(tx, ty);
    assert!(!u.is_empty());
    assert!(!d.launcher_open);
    assert_eq!(d.focused_app(), Some(App::Editor));
    // 再开启动器，点空白关闭
    d.on_click(sx, sy);
    assert!(d.launcher_open);
    d.on_click(20, 300);
    assert!(!d.launcher_open);
    // 再开启动器，Esc 关闭
    d.on_click(sx, sy);
    d.on_key(0x1B);
    assert!(!d.launcher_open);
}

#[test]
fn launcher_scrim_pixel() {
    let mut d = screen();
    let (sx, sy) = center(d.dock_item_rect(0));
    d.on_click(sx, sy);
    let buf = render_full(&d);
    // 启动器面板上方（y=100）应是遮罩色
    assert_eq!(px(&buf, 640, 100, 1280), 0xFF08_0B14);
}

#[test]
fn window_close_maximize_minimize_buttons() {
    let mut d = screen();
    open_via_dock(&mut d, App::Settings);
    let idx = App::Settings.index();
    let normal = d.win_rect(App::Settings);
    let (cx, cy) = center(d.close_rect(App::Settings));
    d.on_click(cx, cy);
    assert!(!d.wins[idx].open);
    assert_eq!(d.focused_app(), None);
    // 重新打开并最大化
    open_via_dock(&mut d, App::Settings);
    let (mx, my) = center(d.max_btn_rect(App::Settings));
    d.on_click(mx, my);
    assert!(d.wins[idx].maximized);
    assert_eq!(d.win_rect(App::Settings), d.max_rect());
    // 最大化后按钮移到最大化的标题栏，重新取坐标还原
    let (mx, my) = center(d.max_btn_rect(App::Settings));
    d.on_click(mx, my);
    assert!(!d.wins[idx].maximized);
    assert_eq!(d.win_rect(App::Settings), normal);
    // 最小化
    let (nx, ny) = center(d.min_btn_rect(App::Settings));
    d.on_click(nx, ny);
    assert!(d.wins[idx].minimized);
    assert_eq!(d.focused_app(), None);
}

#[test]
fn window_click_focus_switches() {
    let mut d = screen();
    open_via_dock(&mut d, App::Files);
    open_via_dock(&mut d, App::Terminal);
    assert_eq!(d.focused_app(), Some(App::Terminal));
    // 点文件窗口内容区空白（选在终端窗口上沿之上、不在任何控件上）
    let files_c = d.content_rect(App::Files);
    let fx = files_c.origin.x.0 + 300;
    let fy = files_c.origin.y.0 + 20;
    assert!(fy < d.win_rect(App::Terminal).origin.y.0);
    d.on_click(fx, fy);
    assert_eq!(d.focused_app(), Some(App::Files));
    // 点终端落在文件窗口右侧的那块内容区空白（文件窗口右边界 x=832）
    let term_c = d.content_rect(App::Terminal);
    let tx = term_c.origin.x.0 + 480;
    let ty = term_c.origin.y.0 + 50;
    assert!(tx > d.win_rect(App::Files).origin.x.0 + d.win_rect(App::Files).w.0);
    d.on_click(tx, ty);
    assert_eq!(d.focused_app(), Some(App::Terminal));
}

#[test]
fn window_drag_titlebar_moves_and_clamps() {
    let mut d = screen();
    open_via_dock(&mut d, App::About);
    let idx = App::About.index();
    let w0 = d.wins[idx];
    let start_x = w0.x + 100;
    let start_y = w0.y + 15;
    d.on_click(start_x, start_y);
    assert_eq!(d.drag, idx as i8);
    let u = d.on_pointer_move(start_x + 60, start_y + 40, true);
    assert!(!u.is_empty());
    assert_eq!(d.wins[idx].x, w0.x + 60);
    assert_eq!(d.wins[idx].y, w0.y + 40);
    // 松开后再移动：窗口不再动
    d.on_pointer_move(start_x + 60, start_y + 40, false);
    assert_eq!(d.drag, -1);
    d.on_pointer_move(start_x + 200, start_y + 120, true);
    assert_eq!(d.wins[idx].x, w0.x + 60);
    assert_eq!(d.wins[idx].y, w0.y + 40);
    // 往屏幕外拖：夹在可见范围（y 不低于顶栏）
    d.on_click(d.wins[idx].x + 100, d.wins[idx].y + 15);
    d.on_pointer_move(5, 5, true);
    assert_eq!(d.wins[idx].x, 0);
    assert_eq!(d.wins[idx].y, crate::TOPBAR_H);
}

#[test]
fn calculator_mouse_then_keyboard() {
    let mut d = screen();
    open_via_dock(&mut d, App::Calculator);
    // 鼠标：7 + 8 =
    for k in [0usize, 15, 1, 14] {
        let (x, y) = center(d.calc_key_rect(k));
        d.on_click(x, y);
    }
    assert!(!d.calc_err);
    assert_eq!(d.calc.current(), 15);
    // 键盘：* 9 = → 135
    d.on_key(b'*');
    d.on_key(b'9');
    d.on_key(b'=');
    assert_eq!(d.calc.current(), 135);
    // 键盘 c 清零
    d.on_key(b'c');
    assert_eq!(d.calc.current(), 0);
}

#[test]
fn calculator_div_zero_error_and_recovery() {
    let mut d = screen();
    open_via_dock(&mut d, App::Calculator);
    // 8 ÷ 0 =
    for k in [1usize, 3, 13, 14] {
        let (x, y) = center(d.calc_key_rect(k));
        d.on_click(x, y);
    }
    assert!(d.calc_err);
    // 错误态下按数字键：重置并重新输入
    let (x, y) = center(d.calc_key_rect(0));
    d.on_click(x, y);
    assert!(!d.calc_err);
    assert_eq!(d.calc.current(), 7);
    // 错误态下按运算符无效
    for k in [1usize, 3, 13, 14] {
        let (x, y) = center(d.calc_key_rect(k));
        d.on_click(x, y);
    }
    assert!(d.calc_err);
    d.on_key(b'+');
    assert!(d.calc_err);
}

#[test]
fn terminal_commands_and_keyboard() {
    let mut d = screen();
    open_via_dock(&mut d, App::Terminal);
    type_str(&mut d, "help");
    d.on_key(13);
    assert!(d
        .term
        .line(d.term.count() as usize - 2)
        .contains("可用命令"));
    type_str(&mut d, "echo hello");
    d.on_key(13);
    assert_eq!(d.term.line(d.term.count() as usize - 1), "hello");
    type_str(&mut d, "uname");
    d.on_key(13);
    assert!(d
        .term
        .line(d.term.count() as usize - 1)
        .contains("Aurora OS"));
    type_str(&mut d, "nope");
    d.on_key(13);
    assert!(d
        .term
        .line(d.term.count() as usize - 1)
        .contains("未找到命令"));
    let (x, y) = center(d.content_rect(App::Terminal));
    d.on_pointer_move(x, y, false);
    for _ in 0..30 {
        d.term.push_line("line");
    }
    d.on_wheel(1);
    assert!(d.term.scroll > 0);
    type_str(&mut d, "clear");
    d.on_key(13);
    assert_eq!(d.term.count(), 0);
    assert_eq!(d.term.scroll, 0);
}

#[test]
fn terminal_backspace_and_utf8_safe_edit() {
    let mut d = screen();
    open_via_dock(&mut d, App::Terminal);
    type_str(&mut d, "ab");
    d.on_key(0x7F);
    type_str(&mut d, "c");
    d.on_key(13);
    let last = d.term.line(d.term.count() as usize - 2);
    assert_eq!(last, "aurora> ac");
    // 敲满一行后不越界、不 panic
    type_str(
        &mut d,
        "0123456789012345678901234567890123456789012345678901234567890123456789",
    );
    assert!(d.term.input_text().len() <= crate::TERM_INPUT_MAX);
}

#[test]
fn terminal_wheel_scroll_clamps() {
    let mut d = screen();
    open_via_dock(&mut d, App::Terminal);
    for i in 0..40u32 {
        d.term.push_line("line");
        let _ = i;
    }
    assert_eq!(d.term.count() as usize, crate::TERM_LINES);
    let vis = d.term_visible();
    let max = d.term.max_scroll(vis);
    assert!(max > 0);
    let (x, y) = center(d.content_rect(App::Terminal));
    d.on_pointer_move(x, y, false);
    let u = d.on_wheel(1);
    assert!(!u.is_empty());
    assert_eq!(d.term.scroll, 3);
    d.on_wheel(100);
    assert_eq!(d.term.scroll, max);
    d.on_wheel(-100);
    assert_eq!(d.term.scroll, 0);
}

#[test]
fn files_navigation_and_selection() {
    let mut d = screen();
    open_via_dock(&mut d, App::Files);
    assert_eq!(d.files.dir, FileDir::Root);
    // 侧栏：文档
    let (x, y) = center(d.files_sidebar_rect(1));
    d.on_click(x, y);
    assert_eq!(d.files.dir, FileDir::Docs);
    // 选中 NESTED.TXT；再点（非目录）不进入
    let (rx, ry) = center(d.files_row_rect(0));
    d.on_click(rx, ry);
    assert_eq!(d.files.sel, 0);
    d.on_click(rx, ry);
    assert_eq!(d.files.dir, FileDir::Docs);
    // 回到此电脑：第一次取消/切换选中，点 DOCS 两次进入 Docs
    let (sx, sy) = center(d.files_sidebar_rect(0));
    d.on_click(sx, sy);
    assert_eq!(d.files.dir, FileDir::Root);
    assert_eq!(d.files.sel, -1);
    let (rx, ry) = center(d.files_row_rect(0));
    d.on_click(rx, ry);
    assert_eq!(d.files.sel, 0);
    d.on_click(rx, ry);
    assert_eq!(d.files.dir, FileDir::Docs);
    assert_eq!(d.files.sel, -1);
    // 回收站为空
    let (tx, ty) = center(d.files_sidebar_rect(3));
    d.on_click(tx, ty);
    assert_eq!(d.files.dir, FileDir::Trash);
    assert!(d.files.dir.entries().is_empty());
}

#[test]
fn editor_typing_enter_and_utf8_backspace() {
    let mut d = screen();
    open_via_dock(&mut d, App::Editor);
    assert!(!d.editor.dirty);
    let c0 = d.editor.chars();
    let l0 = d.editor.line_count();
    d.on_key(b'x');
    assert!(d.editor.dirty);
    assert_eq!(d.editor.chars(), c0 + 1);
    d.on_key(13);
    assert_eq!(d.editor.line_count(), l0 + 1);
    assert!(d.editor.backspace());
    assert_eq!(d.editor.line_count(), l0);
    // UTF-8 安全退格：删到只剩第一行「待办.txt」
    let n = d.editor.chars();
    let first_chars = "待办.txt".chars().count() as u32;
    assert!(n > first_chars);
    for _ in 0..(n - first_chars) {
        assert!(d.editor.backspace());
    }
    assert_eq!(d.editor.text(), "待办.txt");
    // 初始内容第一行对齐 host-ui 桌面上的 待办.txt
    assert!(crate::TODO_INIT.starts_with("待办.txt\n"));
}

#[test]
fn settings_appearance_and_desktop_controls() {
    let mut d = screen();
    open_via_dock(&mut d, App::Settings);
    assert_eq!(d.settings_tab, 0);
    // 外观：壁纸 2、强调色 1
    let (x, y) = center(d.settings_swatch_rect(2));
    d.on_click(x, y);
    assert_eq!(d.wallpaper, 2);
    let (x, y) = center(d.settings_accent_rect(1));
    d.on_click(x, y);
    assert_eq!(d.accent, 1);
    // 桌面页
    let (tx, ty) = center(d.settings_tab_rect(1));
    d.on_click(tx, ty);
    assert_eq!(d.settings_tab, 1);
    // 图标大小：大（第三段）
    let seg = d.settings_seg_rect();
    let third = seg.w.0 / 3;
    d.on_click(seg.origin.x.0 + third * 2 + third / 2, seg.origin.y.0 + 10);
    assert_eq!(d.icon_size, IconSize::Large);
    assert_eq!(d.icon_cell_rect(0).w.0, 117);
    // 排序：大小
    let (sx, sy) = center(d.settings_sort_rect(1));
    d.on_click(sx, sy);
    assert_eq!(d.sort_key, SortKey::Size);
    assert_eq!(d.order, sort_order(SortKey::Size, DEFAULT_ORDER));
    // 系统页
    let (tx, ty) = center(d.settings_tab_rect(2));
    d.on_click(tx, ty);
    assert_eq!(d.settings_tab, 2);
    // 系统页只读：点击不崩、不改状态
    d.on_click(1000, 300);
    assert_eq!(d.settings_tab, 2);
}

#[test]
fn sort_orders_match_host_ui_semantics() {
    assert_eq!(sort_order(SortKey::Size, DEFAULT_ORDER), [4, 1, 2, 3, 5, 0]);
    assert_eq!(
        sort_order(SortKey::Modified, DEFAULT_ORDER),
        [0, 4, 5, 3, 1, 2]
    );
    // 类型稳定排序：0 此电脑、3 回收站（kind 0）→ 1 文档、4 项目资料（kind 1）→ 2 终端 → 5 待办
    assert_eq!(sort_order(SortKey::Kind, DEFAULT_ORDER), [0, 3, 1, 4, 2, 5]);
    // 名称按 UTF-8 字节序：回(3) 待(5) 文(1) 此(0) 终(2) 项(4)
    assert_eq!(sort_order(SortKey::Name, DEFAULT_ORDER), [3, 5, 1, 0, 2, 4]);
    assert_eq!(ICONS.len(), ICON_COUNT);
    assert_eq!(ICONS[4].name, "项目资料");
}

#[test]
fn context_menu_desktop_and_window_actions() {
    let mut d = screen();
    d.on_right_click(900, 650);
    assert!(d.ctx.open);
    assert_eq!(d.ctx.target, -1);
    // 菜单项 1 = 更换壁纸
    let (x, y) = center(d.ctx_item_rect(1));
    d.on_click(x, y);
    assert!(!d.ctx.open);
    assert_eq!(d.wallpaper, 1);
    // 右键 → 打开终端
    d.on_right_click(900, 650);
    let (x, y) = center(d.ctx_item_rect(0));
    d.on_click(x, y);
    assert_eq!(d.focused_app(), Some(App::Terminal));
    // 右键窗口标题栏 → 关闭
    open_via_dock(&mut d, App::About);
    let wr = d.win_rect(App::About);
    d.on_right_click(wr.origin.x.0 + 150, wr.origin.y.0 + 14);
    assert!(d.ctx.open);
    assert_eq!(d.ctx.target, App::About.index() as i8);
    let (x, y) = center(d.ctx_item_rect(2));
    d.on_click(x, y);
    assert!(!d.wins[App::About.index()].open);
    // Esc 关菜单
    d.on_right_click(900, 650);
    assert!(d.ctx.open);
    d.on_key(0x1B);
    assert!(!d.ctx.open);
    // 点菜单外只关闭并消费点击
    d.on_right_click(900, 650);
    let (dx, dy) = center(d.icon_cell_rect(0));
    d.on_click(dx, dy);
    assert!(!d.ctx.open);
}

#[test]
fn control_center_controls_wallpaper_accent_and_settings() {
    let mut d = screen();
    let (x, y) = center(d.cc_rect());
    d.on_click(x, y);
    assert!(d.control_open);
    let (x, y) = center(d.cc_swatch_rect(2));
    d.on_click(x, y);
    assert_eq!(d.wallpaper, 2);
    let (x, y) = center(d.cc_accent_rect(1));
    d.on_click(x, y);
    assert_eq!(d.accent, 1);
    let (x, y) = center(d.cc_settings_rect());
    d.on_click(x, y);
    assert!(!d.control_open);
    assert_eq!(d.focused_app(), Some(App::Settings));
    // 再次打开后点外面关闭
    let (x, y) = center(d.cc_rect());
    d.on_click(x, y);
    assert!(d.control_open);
    let (x, y) = center(d.icon_cell_rect(0));
    d.on_click(x, y);
    assert!(!d.control_open);
}

#[test]
fn keyboard_routes_to_focused_app_only() {
    let mut d = screen();
    open_via_dock(&mut d, App::Calculator);
    open_via_dock(&mut d, App::Terminal);
    assert_eq!(d.focused_app(), Some(App::Terminal));
    // 聚焦终端时按 '7'：只进终端输入行，不动计算器
    d.on_key(b'7');
    assert_eq!(d.calc.current(), 0);
    assert_eq!(d.term.input_text(), "7");
    // 切回计算器
    open_via_dock(&mut d, App::Calculator);
    d.on_key(b'7');
    assert_eq!(d.calc.current(), 7);
    assert_eq!(d.term.input_text(), "7");
}

#[test]
fn tick_uptime_and_format() {
    let mut d = screen();
    assert!(d.tick(None).is_empty());
    let u = d.tick(Some(3_723_000_000)); // 3723 s = 01:02:03
    assert!(!u.is_empty());
    assert_eq!(d.uptime_secs, Some(3723));
    assert_eq!(u.get(0), Some(d.topbar_rect()));
    assert!(d.tick(Some(3_723_999_999)).is_empty());
    let mut buf = [0u8; 32];
    let n = fmt_uptime(Some(3723), &mut buf);
    assert_eq!(
        core::str::from_utf8(&buf[..n]).unwrap_or(""),
        "运行 01:02:03"
    );
    let n = fmt_uptime(None, &mut buf);
    assert_eq!(
        core::str::from_utf8(&buf[..n]).unwrap_or(""),
        "运行 --:--:--"
    );
    let mut h = [0u8; 20];
    let n = write_hms(360_000, &mut h);
    assert_eq!(core::str::from_utf8(&h[..n]).unwrap_or(""), "100:00:00");
}

#[test]
fn update_overflow_merges_without_losing_coverage() {
    let mut u = Update::none();
    for i in 0..6u16 {
        u.push(crate::rect(i * 100, i * 50, 20, 20));
    }
    assert_eq!(u.len(), 4);
    let b = u.bounds();
    assert!(b.is_some());
    if let Some(b) = b {
        for i in 0..6u16 {
            let r = crate::rect(i * 100, i * 50, 20, 20);
            assert!(crate::rect_contains(b, r.origin.x.0, r.origin.y.0));
            assert!(crate::rect_contains(
                b,
                r.origin.x.0 + r.w.0 - 1,
                r.origin.y.0 + r.h.0 - 1
            ));
        }
    }
    assert!(Update::none().is_empty());
    assert!(Update::none().bounds().is_none());
}

#[test]
fn render_wallpaper_topbar_and_clip_boundaries() {
    let mut d = screen();
    d.tick(Some(0));
    let buf = render_full(&d);
    // 壁纸：屏幕中部空白处 = 极光壁纸第 50 行颜色
    assert_eq!(px(&buf, 600, 50, 1280), wallpaper_color(0, 50, 800));
    // 顶栏空白处 = BG1
    assert_eq!(px(&buf, 600, 2, 1280), rgb(tc::BG1));
    // 裁剪：只重画 50×40，裁剪外保持哨兵
    let mut small = vec![0u32; 1280 * 800];
    {
        let mut mt = MemoryTarget::new(&mut small, 1280, 800, 1280);
        d.render(&mut mt, crate::rect(100, 100, 50, 40));
    }
    assert_eq!(px(&small, 120, 120, 1280), wallpaper_color(0, 120, 800));
    assert_eq!(px(&small, 99, 120, 1280), 0);
    assert_eq!(px(&small, 150, 120, 1280), 0);
    assert_eq!(px(&small, 120, 99, 1280), 0);
    assert_eq!(px(&small, 120, 140, 1280), 0);
}

#[test]
fn render_window_content_anchor_and_clip() {
    let mut d = screen();
    open_via_dock(&mut d, App::Calculator);
    let buf = render_full(&d);
    let disp = d.calc_display_rect();
    // 计算器显示区内部 = BG0
    assert_eq!(
        px(&buf, disp.origin.x.0 + 10, disp.origin.y.0 + 10, 1280),
        rgb(tc::BG0)
    );
    let c = d.content_rect(App::Calculator);
    // 内容区左上（显示区外）= BG2
    assert_eq!(
        px(&buf, c.origin.x.0 + 2, c.origin.y.0 + 2, 1280),
        rgb(tc::BG2)
    );
    // 用一个与窗口内容重叠的小裁剪框重画：框外像素保持哨兵
    let mut small = vec![0u32; 1280 * 800];
    {
        let mut mt = MemoryTarget::new(&mut small, 1280, 800, 1280);
        d.render(&mut mt, disp);
    }
    assert_eq!(
        px(&small, disp.origin.x.0 + 10, disp.origin.y.0 + 10, 1280),
        rgb(tc::BG0)
    );
    assert_eq!(
        px(
            &small,
            disp.origin.x.0.saturating_sub(1),
            disp.origin.y.0 + 10,
            1280
        ),
        0
    );
    assert_eq!(
        px(
            &small,
            disp.origin.x.0 + 10,
            disp.origin.y.0.saturating_add(disp.h.0),
            1280
        ),
        0
    );
}

#[test]
fn render_wallpaper_changes_with_accent_and_theme() {
    let mut d = screen();
    // 切壁纸到黎明：第 400 行应是 wallpaper_color(1, 400, 800)（不再等于极光）
    d.wallpaper = 1;
    d.accent = 1;
    d.tick(Some(5));
    let buf = render_full(&d);
    assert_eq!(px(&buf, 600, 400, 1280), wallpaper_color(1, 400, 800));
    assert_ne!(wallpaper_color(0, 400, 800), wallpaper_color(1, 400, 800));
    // 顶栏控制中心按钮（control_open=false 时为 BG3 底）
    let cc = d.cc_rect();
    assert_eq!(
        px(&buf, cc.origin.x.0 + 2, cc.origin.y.0 + 2, 1280),
        rgb(tc::BTN)
    );
    // 打开控制中心后按钮变强调色
    d.control_open = true;
    let buf = render_full(&d);
    assert_eq!(
        px(&buf, cc.origin.x.0 + 2, cc.origin.y.0 + 2, 1280),
        crate::accent_rgba(1)
    );
}

#[test]
fn glyph_coverage_for_all_static_labels() {
    let labels: &[&str] = &[
        "此电脑",
        "文档",
        "终端",
        "回收站",
        "项目资料",
        "待办.txt",
        "文件",
        "设置",
        "计算器",
        "编辑器",
        "关于",
        "应用",
        "控制中心",
        "壁纸",
        "强调色",
        "靛蓝",
        "珊瑚",
        "薄荷",
        "极光",
        "黎明",
        "青川",
        "图标大小",
        "排序方式",
        "名称",
        "大小",
        "类型",
        "修改时间",
        "小",
        "中",
        "大",
        "打开设置",
        "打开终端",
        "更换壁纸",
        "打开设置",
        "关于本机",
        "最小化",
        "最大化 / 还原",
        "关闭",
        "外观",
        "系统",
        "运行",
        "回收站为空",
        "演示目录模型 — 未接 VFS",
        "AuroraUI 终端 — 输入 help 查看命令",
        "可用命令: help ls uname about date echo clear",
        "auish: 未找到命令: ",
        "分辨率 ",
        "自研内核 — 自研图形界面",
        "点击磁贴打开应用 — Esc 或点击空白关闭",
        "演示目录模型里没有可恢复的文件",
        "字符 ",
        " — 行 ",
        " — 已修改",
        " — 已保存",
    ];
    for s in labels {
        for ch in s.chars() {
            assert!(
                aui_text::glyph_rows(ch).is_some(),
                "缺少字形: {:?} (U+{:04X}) in {:?}",
                ch,
                ch as u32,
                s
            );
        }
    }
    for k in CALC_KEYS {
        for ch in k.chars() {
            assert!(
                aui_text::glyph_rows(ch).is_some(),
                "缺少计算器键字形: {:?}",
                k
            );
        }
    }
    for n in ACCENT_NAMES.iter().chain(WALLPAPER_NAMES.iter()) {
        for ch in n.chars() {
            assert!(aui_text::glyph_rows(ch).is_some(), "缺少名称字形: {:?}", n);
        }
    }
}

#[test]
fn icons_metadata_matches_host_ui() {
    assert_eq!(ICONS[0].name, "此电脑");
    assert_eq!(ICONS[1].name, "文档");
    assert_eq!(ICONS[2].name, "终端");
    assert_eq!(ICONS[3].name, "回收站");
    assert_eq!(ICONS[4].name, "项目资料");
    assert_eq!(ICONS[5].name, "待办.txt");
    assert_eq!(ICONS[4].size_kb, 20480);
    assert_eq!(ICONS[0].modified, 100);
    assert_eq!(IconSize::from_index(2), IconSize::Large);
    assert_eq!(IconSize::Large.cell_w(), 117);
    assert_eq!(IconSize::Large.cell_h(), 138);
    assert_eq!(SortKey::from_index(3), SortKey::Modified);
    assert_eq!(ACCENTS[0], 0x3D_5A_FE);
}

fn sync_dirty(d: &Desktop, buf: &mut Vec<u32>, u: Update) {
    let (w, h) = d.screen();
    for i in 0..u.len() {
        if let Some(r) = u.get(i) {
            let mut mt = MemoryTarget::new(buf.as_mut_slice(), w, h, w as usize);
            d.render(&mut mt, r);
        }
    }
}

fn assert_matches_full(d: &Desktop, buf: &[u32], label: &str) {
    let fresh = render_full(d);
    if buf != fresh.as_slice() {
        let mut n = 0usize;
        let mut first = None;
        for y in 0..800u16 {
            for x in 0..1280u16 {
                let a = px(buf, x, y, 1280);
                let b = px(&fresh, x, y, 1280);
                if a != b {
                    n += 1;
                    if first.is_none() {
                        first = Some((x, y, a, b));
                    }
                }
            }
        }
        assert!(
            n == 0,
            "增量脏矩形渲染偏离全屏渲染: {label} diff={n} first={first:?}"
        );
    }
}

#[test]
fn dirty_rect_updates_match_full_render() {
    let mut d = screen();
    let mut buf = render_full(&d);
    assert_matches_full(&d, &buf, "初始");

    // 指针移动：覆盖热区上方那一行描边与屏幕边缘
    for (i, &(x, y)) in [
        (107u16, 334u16),
        (167, 394),
        (640, 400),
        (1279, 0),
        (0, 0),
        (200, 200),
    ]
    .iter()
    .enumerate()
    {
        let u = d.on_pointer_move(x, y, false);
        sync_dirty(&d, &mut buf, u);
        assert_matches_full(&d, &buf, &format!("指针移动 #{i}"));
    }

    // 图标单击选中 + 双击开终端 + 敲命令
    let (ix, iy) = center(d.icon_cell_rect(2));
    let u = d.on_click(ix, iy);
    sync_dirty(&d, &mut buf, u);
    assert_matches_full(&d, &buf, "选中终端图标");
    let u = d.on_click(ix, iy);
    sync_dirty(&d, &mut buf, u);
    assert_matches_full(&d, &buf, "打开终端窗口");
    for ch in b"help" {
        let u = d.on_key(*ch);
        sync_dirty(&d, &mut buf, u);
        assert_matches_full(&d, &buf, "终端键入");
    }
    let u = d.on_key(13);
    sync_dirty(&d, &mut buf, u);
    assert_matches_full(&d, &buf, "终端回车");

    // Dock 开计算器并点 7 + 8 =
    let u = open_via_dock(&mut d, App::Calculator);
    sync_dirty(&d, &mut buf, u);
    assert_matches_full(&d, &buf, "Dock 开计算器");
    for k in [0usize, 15, 1, 14] {
        let (x, y) = center(d.calc_key_rect(k));
        let u = d.on_click(x, y);
        sync_dirty(&d, &mut buf, u);
        assert_matches_full(&d, &buf, "计算器点击");
    }

    // 启动器 → 设置 → 换壁纸 → 桌面页大图标
    let (sx, sy) = center(d.dock_item_rect(0));
    let u = d.on_click(sx, sy);
    sync_dirty(&d, &mut buf, u);
    assert_matches_full(&d, &buf, "打开启动器");
    let (tx, ty) = center(d.launcher_tile_rect(App::Settings.index()));
    let u = d.on_click(tx, ty);
    sync_dirty(&d, &mut buf, u);
    assert_matches_full(&d, &buf, "启动器开设置");
    let (x, y) = center(d.settings_swatch_rect(1));
    let u = d.on_click(x, y);
    sync_dirty(&d, &mut buf, u);
    assert_matches_full(&d, &buf, "切换壁纸");
    let (x, y) = center(d.settings_tab_rect(1));
    let u = d.on_click(x, y);
    sync_dirty(&d, &mut buf, u);
    assert_matches_full(&d, &buf, "切桌面页");
    let seg = d.settings_seg_rect();
    let third = seg.w.0 / 3;
    let u = d.on_click(seg.origin.x.0 + third * 2 + third / 2, seg.origin.y.0 + 10);
    sync_dirty(&d, &mut buf, u);
    assert_matches_full(&d, &buf, "切大图标");

    // 拖动设置窗口标题栏
    let wr = d.win_rect(App::Settings);
    let u = d.on_click(wr.origin.x.0 + 120, wr.origin.y.0 + 14);
    sync_dirty(&d, &mut buf, u);
    assert_matches_full(&d, &buf, "抓标题栏");
    for step in 1..=3u16 {
        let u = d.on_pointer_move(
            wr.origin.x.0 + 120 + step * 24,
            wr.origin.y.0 + 14 + step * 18,
            true,
        );
        sync_dirty(&d, &mut buf, u);
        assert_matches_full(&d, &buf, "拖动窗口");
    }
    let u = d.on_pointer_move(wr.origin.x.0 + 192, wr.origin.y.0 + 68, false);
    sync_dirty(&d, &mut buf, u);
    assert_matches_full(&d, &buf, "松开窗口");

    // 右键菜单与「更换壁纸」
    let u = d.on_right_click(1100, 600);
    sync_dirty(&d, &mut buf, u);
    assert_matches_full(&d, &buf, "打开右键菜单");
    let (x, y) = center(d.ctx_item_rect(1));
    let u = d.on_click(x, y);
    sync_dirty(&d, &mut buf, u);
    assert_matches_full(&d, &buf, "右键换壁纸");

    // 控制中心改强调色
    let (x, y) = center(d.cc_rect());
    let u = d.on_click(x, y);
    sync_dirty(&d, &mut buf, u);
    assert_matches_full(&d, &buf, "打开控制中心");
    let (x, y) = center(d.cc_accent_rect(1));
    let u = d.on_click(x, y);
    sync_dirty(&d, &mut buf, u);
    assert_matches_full(&d, &buf, "改强调色");

    // 最大化 / 还原 / 关闭：全屏级脏矩形
    let (x, y) = center(d.cc_settings_rect());
    let u = d.on_click(x, y);
    sync_dirty(&d, &mut buf, u);
    assert_matches_full(&d, &buf, "控制中心进设置");
    let (mx, my) = center(d.max_btn_rect(App::Settings));
    let u = d.on_click(mx, my);
    sync_dirty(&d, &mut buf, u);
    assert_matches_full(&d, &buf, "最大化");
    let (mx, my) = center(d.max_btn_rect(App::Settings));
    let u = d.on_click(mx, my);
    sync_dirty(&d, &mut buf, u);
    assert_matches_full(&d, &buf, "还原");
    let (cx, cy) = center(d.close_rect(App::Settings));
    let u = d.on_click(cx, cy);
    sync_dirty(&d, &mut buf, u);
    assert_matches_full(&d, &buf, "关闭设置");

    // 文件：侧栏切目录、选中行、双击进入子目录
    let u = open_via_dock(&mut d, App::Files);
    sync_dirty(&d, &mut buf, u);
    assert_matches_full(&d, &buf, "Dock 开文件");
    let (x, y) = center(d.files_sidebar_rect(1));
    let u = d.on_click(x, y);
    sync_dirty(&d, &mut buf, u);
    assert_matches_full(&d, &buf, "文件切文档");
    let (x, y) = center(d.files_row_rect(0));
    let u = d.on_click(x, y);
    sync_dirty(&d, &mut buf, u);
    assert_matches_full(&d, &buf, "文件选中行");
    let (x, y) = center(d.files_sidebar_rect(0));
    let u = d.on_click(x, y);
    sync_dirty(&d, &mut buf, u);
    assert_matches_full(&d, &buf, "文件回此电脑");
    let (x, y) = center(d.files_row_rect(0));
    let u = d.on_click(x, y);
    sync_dirty(&d, &mut buf, u);
    assert_matches_full(&d, &buf, "文件选中目录");
    let u = d.on_click(x, y);
    sync_dirty(&d, &mut buf, u);
    assert_matches_full(&d, &buf, "文件进入目录");

    // 编辑器：键入、回车、UTF-8 退格
    let u = open_via_dock(&mut d, App::Editor);
    sync_dirty(&d, &mut buf, u);
    assert_matches_full(&d, &buf, "Dock 开编辑器");
    for key in [b'x', 13, 0x7F] {
        let u = d.on_key(key);
        sync_dirty(&d, &mut buf, u);
        assert_matches_full(&d, &buf, "编辑器编辑");
    }

    // 关于：最小化 / Dock 恢复 / 关闭
    let u = open_via_dock(&mut d, App::About);
    sync_dirty(&d, &mut buf, u);
    assert_matches_full(&d, &buf, "Dock 开关于");
    let (x, y) = center(d.min_btn_rect(App::About));
    let u = d.on_click(x, y);
    sync_dirty(&d, &mut buf, u);
    assert_matches_full(&d, &buf, "最小化关于");
    let u = open_via_dock(&mut d, App::About);
    sync_dirty(&d, &mut buf, u);
    assert_matches_full(&d, &buf, "恢复关于");
    let (x, y) = center(d.close_rect(App::About));
    let u = d.on_click(x, y);
    sync_dirty(&d, &mut buf, u);
    assert_matches_full(&d, &buf, "关闭关于");

    // 终端滚轮回看：内容区整块脏矩形
    let u = open_via_dock(&mut d, App::Terminal);
    sync_dirty(&d, &mut buf, u);
    assert_matches_full(&d, &buf, "回到终端");
    for _ in 0..30 {
        d.term.push_line("scroll line");
    }
    buf = render_full(&d);
    let (x, y) = center(d.content_rect(App::Terminal));
    let u = d.on_pointer_move(x, y, false);
    sync_dirty(&d, &mut buf, u);
    assert_matches_full(&d, &buf, "终端指针");
    let u = d.on_wheel(1);
    sync_dirty(&d, &mut buf, u);
    assert_matches_full(&d, &buf, "终端滚轮");
}

#[test]
fn update_dedup_replaces_and_merges_only_when_smaller() {
    // 被已有矩形包含：直接丢弃
    let mut u = Update::one(crate::rect(10, 10, 100, 100));
    u.push(crate::rect(20, 20, 10, 10));
    assert_eq!(u.len(), 1);

    // 新矩形包含旧矩形：替换旧矩形，仍只有一条
    u.push(crate::rect(0, 0, 160, 160));
    assert_eq!(u.len(), 1);
    assert_eq!(u.get(0), Some(crate::rect(0, 0, 160, 160)));

    // 两块恰好相邻（包围盒面积 == 两块面积和）：不合并
    let mut u = Update::none();
    u.push(crate::rect(0, 0, 100, 100));
    u.push(crate::rect(100, 0, 100, 100));
    assert_eq!(u.len(), 2);

    // 有重叠使包围盒更省：合并为包围盒
    let mut u = Update::none();
    u.push(crate::rect(0, 0, 100, 100));
    u.push(crate::rect(90, 0, 100, 100));
    assert_eq!(u.len(), 1);
    assert_eq!(u.get(0), Some(crate::rect(0, 0, 190, 100)));

    // 远离的两块：保持分开，避免多刷空白像素
    let mut u = Update::none();
    u.push(crate::rect(0, 0, 20, 20));
    u.push(crate::rect(500, 500, 20, 20));
    assert_eq!(u.len(), 2);
    assert_eq!(u.bounds(), Some(crate::rect(0, 0, 520, 520)));
}

#[test]
fn window_stack_mru_and_focus_fallback() {
    let mut d = screen();
    open_via_dock(&mut d, App::Files);
    open_via_dock(&mut d, App::Terminal);
    open_via_dock(&mut d, App::Calculator);
    assert_eq!(
        d.window_stack(),
        &[
            App::Files.index() as u8,
            App::Terminal.index() as u8,
            App::Calculator.index() as u8
        ]
    );
    assert_eq!(d.focused_app(), Some(App::Calculator));

    // 重新点击 Files 的 Dock 槽：Files 移到栈顶并聚焦
    open_via_dock(&mut d, App::Files);
    assert_eq!(d.focused_app(), Some(App::Files));
    assert_eq!(
        d.window_stack(),
        &[
            App::Terminal.index() as u8,
            App::Calculator.index() as u8,
            App::Files.index() as u8
        ]
    );

    // 最小化栈顶 Files：焦点回退到栈中下一个可见窗口 Calculator
    let (mx, my) = center(d.min_btn_rect(App::Files));
    d.on_click(mx, my);
    assert!(d.wins[App::Files.index()].minimized);
    assert_eq!(d.focused_app(), Some(App::Calculator));
    assert_eq!(
        d.window_stack(),
        &[App::Terminal.index() as u8, App::Calculator.index() as u8]
    );

    // 关闭 Calculator：回退到 Terminal
    let (cx, cy) = center(d.close_rect(App::Calculator));
    d.on_click(cx, cy);
    assert!(!d.wins[App::Calculator.index()].open);
    assert_eq!(d.focused_app(), Some(App::Terminal));

    // 关闭最后一个可见窗口：焦点清空
    let (cx, cy) = center(d.close_rect(App::Terminal));
    d.on_click(cx, cy);
    assert_eq!(d.focused_app(), None);
    assert!(d.window_stack().is_empty());
}

#[test]
fn titlebar_double_click_thresholds_and_toggle() {
    let mut d = screen();
    d.tick(Some(1_000_000)); // now_ms = 1000
    open_via_dock(&mut d, App::About);
    let wr = d.win_rect(App::About);
    let x = wr.origin.x.0 + 120;
    let y = wr.origin.y.0 + 14;

    // 第一次点击：仅记录，不最大化
    d.on_click(x, y);
    assert!(!d.wins[App::About.index()].maximized);

    // 位移超过 6px：不算双击，但成为新的首击
    d.tick(Some(1_300_000)); // +300ms
    d.on_click(x + 10, y);
    assert!(!d.wins[App::About.index()].maximized);

    // 400ms 内、6px 内再次点击：最大化
    d.tick(Some(1_400_000)); // +100ms
    d.on_click(x + 10, y);
    assert!(d.wins[App::About.index()].maximized);
    assert_eq!(d.win_rect(App::About), d.max_rect());

    // 超过 400ms：不算双击，保持最大化
    d.tick(Some(1_850_000)); // +450ms
    let mx = d.max_rect().origin.x.0 + 200;
    let my = d.max_rect().origin.y.0 + 14;
    d.on_click(mx, my);
    assert!(d.wins[App::About.index()].maximized);

    // 再来一次限时双击：还原
    d.tick(Some(1_950_000)); // +100ms
    d.on_click(mx, my);
    assert!(!d.wins[App::About.index()].maximized);
    assert_eq!(d.win_rect(App::About), wr);
}

#[test]
fn overlay_animation_tick_converges_and_falls_back_on_clock_loss() {
    let mut d = screen();
    d.tick(Some(1_000_000)); // now_ms = 1000
    let (sx, sy) = center(d.dock_item_rect(0));
    d.on_click(sx, sy);
    assert!(d.launcher_open);
    assert!(d.launcher_anim.is_some());
    let buf0 = render_full(&d); // 起始帧也必须能正常裁剪绘制

    // 70ms：仍在进行，返回脏区，画面顶部揭示高度应小于终态
    let u = d.tick(Some(1_070_000));
    assert!(!u.is_empty());
    assert!(d.launcher_anim.is_some());
    let buf1 = render_full(&d);
    assert_ne!(buf0, buf1, "缓动开始后画面应逐步揭示");

    // 200ms：超过 140ms，落终态并清动画
    let u = d.tick(Some(1_200_000));
    assert!(!u.is_empty());
    assert!(d.launcher_anim.is_none());
    let buf2 = render_full(&d);
    assert_ne!(buf1, buf2, "缓动终态应与会话中间帧不同");
    assert!(d.tick(Some(1_300_000)).is_empty());

    // 关闭启动器后打开控制中心：时钟丢失（None）直接落终态
    d.on_key(0x1B);
    assert!(!d.launcher_open);
    let (cx, cy) = center(d.cc_rect());
    d.on_click(cx, cy);
    assert!(d.control_open);
    assert!(d.control_anim.is_some());
    let u = d.tick(None);
    assert!(d.control_anim.is_none());
    assert!(d.control_open);
    assert!(!u.is_empty());
}

#[test]
fn hover_regions_suppress_under_overlays_and_keep_dirty_render_in_sync() {
    let mut d = screen();
    let mut buf = render_full(&d);

    // 悬停到「终端」桌面图标：悬停矩形 = 图标格子
    let (ix, iy) = center(d.icon_cell_rect(2));
    let u = d.on_pointer_move(ix, iy, false);
    assert!(!u.is_empty());
    assert_eq!(d.hover_rect_at(ix, iy), Some(d.icon_cell_rect(2)));
    sync_dirty(&d, &mut buf, u);
    assert_matches_full(&d, &buf, "悬停终端图标");

    // 悬停 Dock 槽
    let (dx, dy) = center(d.dock_item_rect(App::Calculator.index() + 1));
    let u = d.on_pointer_move(dx, dy, false);
    assert_eq!(
        d.hover_rect_at(dx, dy),
        Some(d.dock_item_rect(App::Calculator.index() + 1))
    );
    sync_dirty(&d, &mut buf, u);
    assert_matches_full(&d, &buf, "悬停 Dock");

    // 打开 Calculator：悬停在键位上
    let u = open_via_dock(&mut d, App::Calculator);
    sync_dirty(&d, &mut buf, u);
    assert_matches_full(&d, &buf, "打开计算器");
    let (kx, ky) = center(d.calc_key_rect(0));
    let u = d.on_pointer_move(kx, ky, false);
    assert_eq!(d.hover_rect_at(kx, ky), Some(d.calc_key_rect(0)));
    sync_dirty(&d, &mut buf, u);
    assert_matches_full(&d, &buf, "悬停计算器键");

    // 打开启动器：底层高亮被模态弹层抑制；悬停磁贴
    let (sx, sy) = center(d.dock_item_rect(0));
    let u = d.on_click(sx, sy);
    sync_dirty(&d, &mut buf, u);
    assert_matches_full(&d, &buf, "打开启动器");
    assert_eq!(d.hover_rect_at(sx, sy), None);
    let (tx, ty) = center(d.launcher_tile_rect(App::Terminal.index()));
    let u = d.on_pointer_move(tx, ty, false);
    assert_eq!(
        d.hover_rect_at(tx, ty),
        Some(d.launcher_tile_rect(App::Terminal.index()))
    );
    sync_dirty(&d, &mut buf, u);
    assert_matches_full(&d, &buf, "悬停启动器磁贴");

    // 关闭启动器后：弹层磁贴不再是悬停命中，底层命中恢复按窗口优先级计算
    let tile_rect = d.launcher_tile_rect(App::Terminal.index());
    d.on_key(0x1B);
    assert!(!d.launcher_open);
    assert_ne!(d.hover_rect_at(tx, ty), Some(tile_rect));
    let buf2 = render_full(&d);
    assert_eq!(buf2.len(), buf.len());
}
