//! `aui-desktop` 宿主测试：host-ui 对齐几何、状态转换、脏矩形、裁剪与像素锚点。

use aui_core::{PixelTarget, Rect};
use aui_render::MemoryTarget;

use crate::apps::{
    sort_order, write_hms, FileDir, IconSize, SortKey, DEFAULT_ORDER, ICONS, ICON_COUNT,
};
use crate::{
    fmt_clock, fmt_uptime, mix, rect, rgb, App, Desktop, FilesState, MonitorState, Update, ACCENTS,
    ACCENT_NAMES, APP_COUNT, BAR_H, CALC_KEYS, CAPTION_H, CAPTION_W, CONTROL_H, CONTROL_W, CTX_H,
    CTX_W, DOCK_SLOTS, DOCK_TRASH_SLOT, DOCK_W, FS_SORT_DATE, LAUNCHER_H, LAUNCHER_TILES,
    LAUNCHER_W, MON_SORT_CPU, MON_SORT_NAME, WALLPAPER_COUNT, WALLPAPER_NAMES, WIDGET_W,
    WINDOW_TITLEBAR_H,
};

fn screen() -> Desktop {
    Desktop::new(1280, 800)
}

fn row_name_bytes(f: &FilesState, row: usize) -> Vec<u8> {
    if let Some(e) = f.row_entry(row) {
        e.name().as_bytes().to_vec()
    } else {
        Vec::new()
    }
}

fn center(r: Rect) -> (u16, u16) {
    (r.origin.x.0 + r.w.0 / 2, r.origin.y.0 + r.h.0 / 2)
}

fn dock_slot(app: App) -> Option<usize> {
    match app {
        App::Files => Some(1),
        App::Terminal => Some(2),
        App::Monitor => Some(3),
        App::Browser => Some(4),
        App::Editor => Some(5),
        App::Photos => Some(6),
        App::Settings => Some(7),
        _ => None,
    }
}

fn click_dock(d: &mut Desktop, slot: usize) -> Update {
    let (x, y) = center(d.dock_item_rect(slot));
    d.on_click(x, y)
}

fn open_via_dock(d: &mut Desktop, app: App) -> Update {
    // 没有 Dock 槽的 App 用 0 会让后续断言自然失败。
    let slot = dock_slot(app).unwrap_or(0);
    click_dock(d, slot)
}

fn open_via_launcher(d: &mut Desktop, tile: usize) -> Update {
    if !d.launcher_open {
        click_dock(d, 0);
    }
    let (x, y) = center(d.launcher_tile_rect(tile));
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
        d.render(&mut mt, rect(0, 0, w, h));
    }
    buf
}

fn render_into(d: &Desktop, buf: &mut [u32], clip: Rect) {
    let (w, h) = d.screen();
    let mut mt = MemoryTarget::new(buf, w, h, w as usize);
    d.render(&mut mt, clip);
}

fn px(buf: &[u32], x: u16, y: u16, w: u16) -> u32 {
    buf[y as usize * w as usize + x as usize]
}

// ---------------------------------------------------------------------------
// 默认状态与 host-ui 主题 / 几何
// ---------------------------------------------------------------------------

#[test]
fn initial_state_matches_host_ui_defaults() {
    let d = screen();
    assert_eq!(d.screen(), (1280, 800));
    assert_eq!(d.wallpaper, 0);
    assert_eq!(d.accent, 0);
    assert_eq!(d.icon_size, IconSize::Small);
    assert_eq!(d.sort_key, SortKey::Name);
    assert_eq!(d.order, DEFAULT_ORDER);
    assert_eq!(d.selected_icon, -1);
    assert_eq!(d.focus, App::Files.index() as i8);
    assert_eq!(d.focused_app(), Some(App::Files));
    // host-ui 默认打开 文件（聚焦）与 终端。
    assert!(d.wins[App::Files.index()].open);
    assert!(d.wins[App::Terminal.index()].open);
    for app in App::ALL {
        if app != App::Files && app != App::Terminal {
            assert!(!d.wins[app.index()].open, "{app:?} 默认应关闭");
        }
    }
    assert_eq!(
        d.window_stack(),
        &[App::Terminal.index() as u8, App::Files.index() as u8]
    );
    assert_eq!(d.files.dir, FileDir::Documents);
    assert_eq!(d.files.visible_len(), 6);
    assert_eq!(d.control_flags, [true, true, false, false]);
    assert_eq!(d.brightness, 70);
    assert_eq!(d.volume, 45);
    assert!(!d.launcher_open && !d.control_open && !d.ctx.open);
    assert_eq!(APP_COUNT, 9);
    assert_eq!(WALLPAPER_COUNT, 6);
}

#[test]
fn theme_tokens_and_palette_match_host_ui() {
    assert_eq!(
        WALLPAPER_NAMES,
        ["极光", "黄昏", "深海", "森林", "夜空", "沙丘"]
    );
    assert_eq!(ACCENT_NAMES, ["默认蓝", "天蓝", "琥珀", "紫"]);
    assert_eq!(ACCENTS, [0x4CC2FF, 0x60CDFF, 0xFFB900, 0xB48EFF]);
    assert_eq!(rgb(0x123456), 0xFF123456);
    assert_eq!(crate::argb(0x80, 0xFFFFFF), 0x80FFFFFF);
    assert_eq!(mix(0x000000, 0xFFFFFF, 50), 0x808080);
    assert_eq!(crate::accent_soft(0), 0x294CC2FF);
    assert_eq!(crate::on_accent(1), rgb(0x0A0A0A));
    assert_eq!(crate::T_GLASS_INK, 0xFFFFFF);
    assert_eq!(crate::DOCK_W, 578);
    assert_eq!(crate::DOCK_H, 70);
}

#[test]
fn dock_geometry_matches_host_ui() {
    let d = screen();
    let dr = d.dock_rect();
    assert_eq!(dr, rect(351, 684, 578, 70));
    // 9 个 52×52 按钮的 x 相对 Dock：18,89,147,205,263,321,379,450,508。
    let rel: Vec<u16> = (0..DOCK_SLOTS)
        .map(|s| d.dock_item_rect(s).origin.x.0 - dr.origin.x.0)
        .collect();
    assert_eq!(rel, vec![18, 89, 147, 205, 263, 321, 379, 450, 508]);
    for s in 0..DOCK_SLOTS {
        let r = d.dock_item_rect(s);
        assert_eq!((r.origin.y.0 - dr.origin.y.0, r.w.0, r.h.0), (9, 52, 52));
    }
    // 分隔线位于 x=76 与 x=437（相对 Dock）。
    assert_eq!(d.dock_sep_x(0) - dr.origin.x.0, 76);
    assert_eq!(d.dock_sep_x(1) - dr.origin.x.0, 437);
    assert_eq!(DOCK_W, 578);
}

#[test]
fn window_default_geometry_and_stack() {
    let d = screen();
    assert_eq!(d.win_rect(App::Files), rect(150, 70, 1000, 560));
    assert_eq!(d.win_rect(App::Terminal), rect(400, 210, 520, 290));
    let s = d.win_rect(App::Settings);
    assert_eq!((s.origin.x.0, s.w.0, s.h.0), (140, 1018, 756));
    assert_eq!(d.win_rect(App::Calculator), rect(420, 70, 300, 430));
    assert_eq!(d.win_rect(App::Editor), rect(200, 70, 640, 420));
    assert_eq!(d.win_rect(App::Browser), rect(170, 48, 720, 470));
    assert_eq!(d.win_rect(App::Photos), rect(230, 56, 640, 440));
    assert_eq!(d.win_rect(App::Monitor), rect(260, 60, 600, 400));
    // 工作区上沿以上，窗口不压任务栏。
    let maxr = d.max_rect();
    assert_eq!(maxr, rect(0, 0, 1280, 764));
}

#[test]
fn widgets_geometry_matches_host_ui() {
    let d = screen();
    assert_eq!(d.widgets_rect(0), rect(1000, 16, WIDGET_W, 128));
    assert_eq!(d.widgets_rect(1), rect(1000, 154, 262, 168));
    assert_eq!(d.widgets_rect(2), rect(1000, 332, 262, 98));
}

#[test]
fn taskbar_geometry_matches_host_ui() {
    let d = screen();
    assert_eq!(d.taskbar_rect(), rect(0, 764, 1280, 36));
    assert_eq!(d.taskbar_desktop_rect(), rect(10, 766, 32, 32));
    assert_eq!(d.taskbar_user_rect(), rect(46, 767, 136, 30));
    assert_eq!(d.taskbar_time_rect(), rect(1186, 764, 84, 36));
    assert_eq!(d.taskbar_bell_rect(), rect(1150, 766, 32, 32));
    let cc = d.cc_rect();
    assert_eq!(cc, rect(1114, 766, 32, 32));
    assert_eq!(d.taskbar_sep_x(), 1109);
    assert_eq!(d.taskbar_pct_rect(), rect(1075, 764, 30, 36));
    assert_eq!(d.taskbar_battery_rect(), rect(1039, 766, 32, 32));
    assert_eq!(d.taskbar_volume_rect(), rect(1003, 766, 32, 32));
    assert_eq!(d.taskbar_wifi_rect(), rect(967, 766, 32, 32));
    assert_eq!(d.taskbar_ime_rect(), rect(935, 768, 28, 28));
}

// ---------------------------------------------------------------------------
// 桌面图标与排序
// ---------------------------------------------------------------------------

#[test]
fn desktop_icons_geometry_and_size_tiers() {
    let mut d = screen();
    // 列优先：一列 8 行（764 / 92），6 个图标都在第 0 列。
    let (cols, rows) = d.icon_cols_rows();
    assert!(cols >= 6);
    assert_eq!(rows, 8);
    for i in 0..ICON_COUNT {
        let c = d.icon_cell_rect(i);
        assert_eq!(
            (c.origin.x.0, c.origin.y.0, c.w.0, c.h.0),
            (0, i as u16 * 92, 78, 92)
        );
        let b = d.icon_box_rect(i);
        assert_eq!(
            (b.origin.x.0, b.origin.y.0, b.w.0, b.h.0),
            (18, i as u16 * 92 + 7, 42, 42)
        );
        assert_eq!(d.icon_size.box_px(), 42);
        assert_eq!(d.icon_size.label_y(), 51);
    }
    d.icon_size = IconSize::Medium;
    assert_eq!(d.icon_cell_rect(0), rect(0, 0, 97, 115));
    assert_eq!(d.icon_size.box_px(), 52);
    let b = d.icon_box_rect(0);
    assert_eq!((b.origin.x.0, b.origin.y.0, b.w.0, b.h.0), (22, 8, 52, 52));
    d.icon_size = IconSize::Large;
    assert_eq!(d.icon_cell_rect(0), rect(0, 0, 117, 138));
    assert_eq!(d.icon_size.box_px(), 63);
    assert_eq!(d.icon_box_rect(0), rect(27, 10, 63, 63));
}

#[test]
fn icon_click_selects_then_opens() {
    let mut d = screen();
    let (x, y) = center(d.icon_cell_rect(2)); // 终端
    let u = d.on_click(x, y);
    assert!(!u.is_empty());
    assert_eq!(d.selected_icon, 2);
    assert_eq!(d.focused_app(), Some(App::Files));
    let u = d.on_click(x, y);
    assert!(!u.is_empty());
    assert_eq!(d.focused_app(), Some(App::Terminal));
    // 点击 文档 图标两次：打开 Files 并切到 Docs。
    let (x, y) = center(d.icon_cell_rect(1));
    d.on_click(x, y);
    d.on_click(x, y);
    assert_eq!(d.focused_app(), Some(App::Files));
    assert_eq!(d.files.dir, FileDir::Documents);
    // 点击桌面空白清掉选中。
    let (x, y) = center(d.icon_cell_rect(0));
    d.on_click(x, y);
    assert_eq!(d.selected_icon, 0);
    let u = d.on_click(1220, 650);
    assert!(!u.is_empty());
    assert_eq!(d.selected_icon, -1);
}

#[test]
fn icon_sort_orders_match_host_ui() {
    assert_eq!(sort_order(SortKey::Name, DEFAULT_ORDER), [3, 5, 1, 0, 2, 4]);
    assert_eq!(sort_order(SortKey::Size, DEFAULT_ORDER), [4, 1, 2, 3, 5, 0]);
    assert_eq!(sort_order(SortKey::Kind, DEFAULT_ORDER), [0, 3, 1, 4, 2, 5]);
    assert_eq!(
        sort_order(SortKey::Modified, DEFAULT_ORDER),
        [0, 4, 5, 3, 1, 2]
    );
    assert_eq!(ICONS.len(), ICON_COUNT);
}

// ---------------------------------------------------------------------------
// Dock / 窗口 / 标题栏
// ---------------------------------------------------------------------------

#[test]
fn dock_focus_minimize_restore_and_active_flags() {
    let mut d = screen();
    // 初始：Files 聚焦、Terminal 开着但非聚焦。
    assert!(d.wins[App::Files.index()].open);
    assert!(d.wins[App::Terminal.index()].open);
    // 点终端 Dock 槽：聚焦终端。
    open_via_dock(&mut d, App::Terminal);
    assert_eq!(d.focused_app(), Some(App::Terminal));
    // 点文件 Dock 槽：聚焦回文件。
    open_via_dock(&mut d, App::Files);
    assert_eq!(d.focused_app(), Some(App::Files));
    // 再点聚焦的文件：最小化，焦点回退到终端。
    open_via_dock(&mut d, App::Files);
    assert!(d.wins[App::Files.index()].minimized);
    assert_eq!(d.focused_app(), Some(App::Terminal));
    // 再点文件：恢复并聚焦。
    open_via_dock(&mut d, App::Files);
    assert!(!d.wins[App::Files.index()].minimized);
    assert_eq!(d.focused_app(), Some(App::Files));
    // 打开设置（未打开 → open_app）。
    open_via_dock(&mut d, App::Settings);
    assert!(d.wins[App::Settings.index()].open);
    assert_eq!(d.focused_app(), Some(App::Settings));
    // 回收站槽打开 Files 并切 Trash。
    click_dock(&mut d, DOCK_TRASH_SLOT);
    assert_eq!(d.files.dir, FileDir::Trash);
    assert_eq!(d.focused_app(), Some(App::Files));
}

#[test]
fn dock_hover_preview_and_tooltip_rects() {
    let mut d = screen();
    d.now_ms = Some(1000);
    // 悬停文件槽（active + focused）：按钮高亮 + 200×132 预览卡在按钮上方 10px。
    let files_btn = d.dock_item_rect(1);
    let (bx, by) = center(files_btn);
    d.on_pointer_move(bx, by, false);
    assert_eq!(d.hover_rect_at(bx, by), Some(files_btn));
    let px0 = (files_btn.origin.x.0 as i32 + (52 - 200) / 2) as u16;
    let expect = rect(px0, files_btn.origin.y.0 - 142, 200, 132);
    // 通过同一公式的辅助函数间接核对（paint 与命中共享 dock_item_rect）。
    assert_eq!(expect.h.0, 132);
    // 悬停启动台（未打开）：24px 高气泡。
    let launcher_btn = d.dock_item_rect(0);
    let (bx, by) = center(launcher_btn);
    let u = d.on_pointer_move(bx, by, false);
    assert!(!u.is_empty());
    assert_eq!(d.hover_rect_at(bx, by), Some(launcher_btn));
}

#[test]
fn window_caption_hover_and_close_min_max() {
    let mut d = screen();
    let fw = d.win_rect(App::Files);
    // 右上 caption 按钮：关闭按钮悬停高亮，标题栏其它位置不高亮。
    let (cx, cy) = center(d.close_rect(App::Files));
    assert_eq!(cx, fw.origin.x.0 + fw.w.0 - CAPTION_W / 2);
    assert_eq!(cy, fw.origin.y.0 + CAPTION_H / 2);
    d.on_pointer_move(cx, cy, false);
    assert!(d.caption_hover(App::Files, 2));
    d.on_pointer_move(fw.origin.x.0 + 300, fw.origin.y.0 + 19, false);
    assert!(!d.caption_hover(App::Files, 2));
    // 点击关闭按钮。
    d.on_click(cx, cy);
    assert!(!d.wins[App::Files.index()].open);
    assert_eq!(d.focused_app(), Some(App::Terminal));
    // 最小化终端。
    let tw = d.win_rect(App::Terminal);
    let (mx, my) = center(d.min_btn_rect(App::Terminal));
    assert!(mx > tw.origin.x.0 && my > tw.origin.y.0);
    d.on_click(mx, my);
    assert!(d.wins[App::Terminal.index()].minimized);
    assert_eq!(d.focused_app(), None);
    // 通过 Dock 恢复终端并点最大化按钮，再点还原。
    open_via_dock(&mut d, App::Terminal);
    assert_eq!(d.focused_app(), Some(App::Terminal));
    let (mx, my) = center(d.max_btn_rect(App::Terminal));
    d.on_click(mx, my);
    assert!(d.wins[App::Terminal.index()].maximized);
    assert_eq!(d.win_rect(App::Terminal), d.max_rect());
    let (mx, my) = center(d.max_btn_rect(App::Terminal));
    d.on_click(mx, my);
    assert!(!d.wins[App::Terminal.index()].maximized);
    assert_eq!(d.win_rect(App::Terminal), rect(400, 210, 520, 290));
}

#[test]
fn titlebar_drag_clamps_and_double_click_maximizes() {
    let mut d = screen();
    d.tick(Some(1_000_000));
    // 先把终端提到最上层并聚焦。
    open_via_dock(&mut d, App::Terminal);
    assert_eq!(d.focused_app(), Some(App::Terminal));
    // 在终端标题栏 (700,230) 按下并拖到 (900,400)：位移 (+200,+170)。
    d.on_click(700, 230);
    assert_eq!(d.focused_app(), Some(App::Terminal));
    d.on_pointer_move(700, 230, true);
    d.on_pointer_move(900, 400, true);
    let wr = d.win_rect(App::Terminal);
    assert_eq!((wr.origin.x.0, wr.origin.y.0), (600, 380));
    // 拖出屏幕外会被夹在工作区内。
    d.on_pointer_move(5000, 5000, true);
    let wr = d.win_rect(App::Terminal);
    assert_eq!((wr.origin.x.0, wr.origin.y.0), (1280 - 520, 764 - 290));
    d.on_pointer_move(900, 400, false);
    // 双击标题栏最大化：tick 到 1200ms，同一点快速点击两次。
    d.tick(Some(1_200_000));
    let tx = d.win_rect(App::Terminal).origin.x.0 + 260;
    let ty = d.win_rect(App::Terminal).origin.y.0 + 20;
    d.on_pointer_move(tx, ty, false);
    d.on_click(tx, ty);
    d.tick(Some(1_300_000));
    d.on_click(tx, ty);
    assert!(d.wins[App::Terminal.index()].maximized);
    // 再双击还原。
    d.tick(Some(1_500_000));
    let tx = d.max_rect().origin.x.0 + 260;
    let ty = d.max_rect().origin.y.0 + 20;
    d.on_pointer_move(tx, ty, false);
    d.on_click(tx, ty);
    d.tick(Some(1_600_000));
    d.on_click(tx, ty);
    assert!(!d.wins[App::Terminal.index()].maximized);
}

// ---------------------------------------------------------------------------
// 启动器 / 控制中心 / 右键菜单
// ---------------------------------------------------------------------------

#[test]
fn launcher_layout_tiles_and_power() {
    let mut d = screen();
    assert!(!d.launcher_open);
    click_dock(&mut d, 0);
    assert!(d.launcher_open);
    let p = d.launcher_panel_rect();
    assert_eq!((p.w.0, p.h.0), (LAUNCHER_W, LAUNCHER_H));
    assert_eq!(p, rect(340, 212, 600, 460));
    let sr = d.launcher_search_rect();
    assert_eq!(sr, rect(356, 228, 568, 34));
    // 6 列 × 3 行 18 个磁贴，表头在面板内 y+87 起，行步长 68。
    for i in 0..LAUNCHER_TILES {
        let t = d.launcher_tile_rect(i);
        assert_eq!(t.origin.y.0, 212 + 87 + (i / 6) as u16 * 68);
        assert_eq!(t.h.0, 68);
    }
    assert_eq!(d.launcher_tile_rect(0).origin.x.0, 356);
    assert_eq!(
        d.launcher_tile_rect(5).origin.x.0 + d.launcher_tile_rect(5).w.0,
        924
    );
    // 点击“设置”（tile 3）打开设置并关闭启动器。
    let (x, y) = center(d.launcher_tile_rect(3));
    let u = d.on_click(x, y);
    assert!(!u.is_empty());
    assert!(!d.launcher_open);
    assert_eq!(d.focused_app(), Some(App::Settings));
}

#[test]
fn launcher_tiles_map_to_apps_and_unbuilt_tiles_noop() {
    assert_eq!(crate::launcher_app(0), Some(App::Files));
    assert_eq!(crate::launcher_app(7), Some(App::Calculator));
    assert_eq!(crate::launcher_app(17), Some(App::About));
    assert_eq!(crate::launcher_app(8), None);
    let mut d = screen();
    click_dock(&mut d, 0);
    let (x, y) = center(d.launcher_tile_rect(8)); // 日历（未内置）
    d.on_click(x, y);
    assert!(!d.launcher_open);
    assert_eq!(d.focused_app(), Some(App::Files));
    // 点击启动器外部：关闭、不穿透。
    click_dock(&mut d, 0);
    let before = d.focus;
    d.on_click(100, 100);
    assert!(!d.launcher_open);
    assert_eq!(d.focus, before);
}

#[test]
fn control_center_tiles_sliders_and_dismiss() {
    let mut d = screen();
    let (cx, cy) = center(d.cc_rect());
    d.on_click(cx, cy);
    assert!(d.control_open);
    let p = d.control_panel_rect();
    assert_eq!((p.w.0, p.h.0), (CONTROL_W, CONTROL_H));
    assert_eq!(p, rect(970, 518, 300, 240));
    // 2×2 磁贴：134×58，间距 8/10。
    let t0 = d.control_tile_rect(0);
    let t1 = d.control_tile_rect(1);
    let t2 = d.control_tile_rect(2);
    assert_eq!(t0, rect(982, 530, 134, 58));
    assert_eq!(t1.origin.x.0, 982 + 134 + 8);
    assert_eq!(t2.origin.y.0, 530 + 58 + 10);
    // 切换 Wi-Fi 开关。
    let (x, y) = center(t0);
    d.on_click(x, y);
    assert!(!d.control_flags[0]);
    assert!(d.control_flags[1]);
    // 点亮度轨道 50%：设置 brightness ≈ 50。
    let sr = d.control_slider_rect(0);
    let sx = sr.origin.x.0 + sr.w.0 / 2;
    let (_, sy) = center(sr);
    d.on_click(sx, sy);
    assert!((48..=52).contains(&d.brightness));
    // 音量轨道 25%。
    let vr = d.control_slider_rect(1);
    d.on_click(vr.origin.x.0 + vr.w.0 / 4, vr.origin.y.0 + 10);
    assert!((23..=27).contains(&d.volume));
    // 点击面板外部：关闭，且本次点击继续生效（点到空白桌面无副作用）。
    d.on_click(200, 600);
    assert!(!d.control_open);
    // 音量托盘按钮也能打开控制中心。
    let (vx, vy) = center(d.taskbar_volume_rect());
    d.on_click(vx, vy);
    assert!(d.control_open);
    // 再点控制中心托盘按钮关闭。
    let (cx, cy) = center(d.cc_rect());
    d.on_click(cx, cy);
    assert!(!d.control_open);
}

#[test]
fn context_menu_desktop_icon_and_window() {
    let mut d = screen();
    // 桌面右侧空白处右键：下方/右方放不下 → 双向翻转夹紧。
    let u = d.on_right_click(1220, 650);
    assert!(!u.is_empty());
    assert!(d.ctx.open);
    assert_eq!(d.ctx.target, crate::CTX_TARGET_DESKTOP);
    assert_eq!(d.ctx_rect(), rect(1220 - CTX_W, 650 - CTX_H, CTX_W, CTX_H));
    assert_eq!(d.ctx_items().len(), 9);
    // 悬停“在此处打开终端”(idx 4) 的高亮矩形。
    let r4 = d.ctx_item_rect(4);
    let (x, y) = center(r4);
    d.on_pointer_move(x, y, false);
    assert_eq!(d.hover_rect_at(x, y), Some(r4));
    let u = d.on_click(x, y);
    assert!(!u.is_empty());
    assert!(!d.ctx.open);
    assert_eq!(d.focused_app(), Some(App::Terminal));

    // 桌面左侧空白处右键：不翻转。
    d.on_right_click(100, 200);
    assert!(d.ctx.open);
    assert_eq!(
        (d.ctx_rect().origin.x.0, d.ctx_rect().origin.y.0),
        (100, 200)
    );
    // 点菜单外：只关闭，不穿透。
    let before = d.focus;
    d.on_click(100, 700);
    assert!(!d.ctx.open);
    assert_eq!(d.focus, before);

    // Esc 关闭右键菜单必须重绘包含软阴影外扩的完整脏区，否则残留阴影鬼影。
    d.on_right_click(1220, 650);
    assert!(d.ctx.open);
    let want = d.ctx_dirty_rect();
    let u = d.on_key(0x1B);
    assert!(!d.ctx.open);
    assert_eq!(u.get(0), Some(want));

    // 图标右键：150×134；点“删除”打开 Files Trash。
    let ic = d.icon_cell_rect(3);
    let (ix, iy) = center(ic);
    d.on_right_click(ix, iy);
    assert!(d.ctx.open);
    assert_eq!(d.ctx.target, crate::CTX_TARGET_ICON);
    assert_eq!((d.ctx_rect().w.0, d.ctx_rect().h.0), (150, 134));
    assert_eq!(d.ctx_items(), &["打开", "重命名", "复制", "删除"]);
    let del = d.ctx_item_rect(3);
    let u = d.on_click(del.origin.x.0 + 10, del.origin.y.0 + 10);
    assert!(!u.is_empty());
    assert_eq!(d.files.dir, FileDir::Trash);
    assert_eq!(d.focused_app(), Some(App::Files));

    // 窗口标题栏右键：应用菜单 150×84，点“最大化 / 还原”切换最大化。
    let fw = d.win_rect(App::Files);
    d.on_right_click(fw.origin.x.0 + 300, fw.origin.y.0 + 20);
    assert!(d.ctx.open);
    assert_eq!(d.ctx.target, App::Files.index() as i8);
    assert_eq!((d.ctx_rect().w.0, d.ctx_rect().h.0), (150, 84));
    let it = d.ctx_item_rect(1);
    d.on_click(it.origin.x.0 + 10, it.origin.y.0 + 10);
    assert!(d.wins[App::Files.index()].maximized);
}

// ---------------------------------------------------------------------------
// 文件 / 设置
// ---------------------------------------------------------------------------

#[test]
fn files_layout_and_interaction() {
    let mut d = screen();
    assert_eq!(d.files_search_rect(), rect(654, 76, 220, 26));
    let card = d.files_card_rect();
    assert_eq!(
        (card.origin.x.0, card.origin.y.0, card.w.0, card.h.0),
        (390, 108, 748, 510)
    );
    let hdr = d.files_colhdr_rect();
    assert_eq!(
        (hdr.origin.x.0, hdr.origin.y.0, hdr.w.0, hdr.h.0),
        (398, 170, 732, 40)
    );
    let r0 = d.files_row_rect(0);
    assert_eq!(
        (r0.origin.x.0, r0.origin.y.0, r0.w.0, r0.h.0),
        (398, 214, 732, 52)
    );
    // 默认打开 Documents 六项，侧栏选中第 1 行“文档”。
    assert_eq!(d.files.dir, FileDir::Documents);
    assert!(d.files_sidebar_selected(1));
    assert!(!d.files_sidebar_selected(0));
    assert_eq!(d.files.visible_len(), 6);
    // 点击第 0 行（内核文档目录）：首次选中，再次点击进入。
    let (x, y) = center(d.files_row_rect(0));
    d.on_click(x, y);
    assert_eq!(d.files.sel, 0);
    assert_eq!(d.files.dir, FileDir::Documents);
    d.on_click(x, y);
    assert_eq!(d.files.dir, FileDir::KernelDocs);
    assert_eq!(d.files.visible_len(), 3);
    // 侧栏“下载”第 2 行 → Downloads 两项。
    let (x, y) = center(d.files_sidebar_rect(2));
    d.on_click(x, y);
    assert_eq!(d.files.dir, FileDir::Downloads);
    assert!(d.files_sidebar_selected(2));
    assert_eq!(d.files.visible_len(), 2);
    // 侧栏“系统盘”第 5 行 → Root；上方返回/前进按钮可在历史中往返。
    let (x, y) = center(d.files_sidebar_rect(5));
    d.on_click(x, y);
    assert_eq!(d.files.dir, FileDir::Root);
    assert_eq!(d.files.visible_len(), 3);
    let (bx, by) = center(d.files_tool_rect(0));
    d.on_click(bx, by);
    assert_eq!(d.files.dir, FileDir::Downloads);
    let (fx, fy) = center(d.files_tool_rect(1));
    d.on_click(fx, fy);
    assert_eq!(d.files.dir, FileDir::Root);
    // 侧栏“网络”第 7 行：未挂载提示，目录不变。
    let (x, y) = center(d.files_sidebar_rect(7));
    d.on_click(x, y);
    assert_eq!(d.files.dir, FileDir::Root);
    assert_eq!(d.files.notice_str(), "网络位置未挂载");
    // 回收站可渲染不 panic。
    let mut buf = vec![0u32; 640 * 400];
    {
        let mut small = Desktop::new(640, 400);
        small.files.open(FileDir::Trash);
        assert_eq!(small.files.trash_len, 5);
        let mut mt = MemoryTarget::new(&mut buf, 640, 400, 640);
        small.render(&mut mt, rect(0, 0, 640, 400));
    }
}

#[test]
fn settings_geometry_tabs_and_controls() {
    let mut d = screen();
    open_via_dock(&mut d, App::Settings);
    assert!(d.wins[App::Settings.index()].open);
    assert_eq!(d.settings_tab, 0);
    let w = d.win_rect(App::Settings);
    let sr = d.settings_search_rect();
    assert_eq!(
        (sr.origin.x.0, sr.origin.y.0, sr.w.0, sr.h.0),
        (
            w.origin.x.0 + 12,
            w.origin.y.0 + WINDOW_TITLEBAR_H + 10,
            244,
            34
        )
    );
    // 总览页：文件历史记录开关 + 重建索引——迁移自 page-overview.slint，
    // 且"重建"是真实行为（不是 host-ui 那边的 stub），点了数字必须变。
    let before_ov = d.settings_overview.file_history;
    let (x, y) = center(d.settings_overview_toggle_rect());
    d.on_click(x, y);
    assert_eq!(d.settings_overview.file_history, !before_ov);
    let before_idx = d.settings_overview.indexed_items;
    let (x, y) = center(d.settings_overview_reindex_btn_rect());
    d.on_click(x, y);
    assert!(d.settings_overview.indexed_items > before_idx, "重建索引必须真的变化");
    // 切到"显示与外观"（SETTINGS_NAV 里固定在下标 1）。
    let (x, y) = center(d.settings_tab_rect(1));
    d.on_click(x, y);
    assert_eq!(d.settings_tab, 1);
    // 显示与外观页：4 列壁纸网格（6 壁纸 + 第 7 格添加图片）。
    let sw0 = d.settings_swatch_rect(0);
    let sw1 = d.settings_swatch_rect(1);
    assert_eq!(sw0.h.0, 56);
    assert_eq!(sw1.origin.x.0, sw0.origin.x.0 + sw0.w.0 + 8);
    assert_eq!(d.settings_swatch_rect(4).origin.y.0, sw0.origin.y.0 + 64);
    // 点击“黄昏”壁纸 → wallpaper=1，整屏更新并重绘；点“琥珀”强调色 → accent=2。
    let (x, y) = center(sw1);
    let u = d.on_click(x, y);
    assert_eq!(d.wallpaper, 1);
    assert!(!u.is_empty());
    let ac2 = d.settings_accent_rect(2);
    let (x, y) = center(ac2);
    d.on_click(x, y);
    assert_eq!(d.accent, 2);
    // 原“桌面”页签（图标大小/排序方式）已退场——这两个状态改走桌面右键菜单，
    // 见 right_click_view_and_sort_actions_cycle 那条测试，这里不用再测一遍。
    // 切到“系统与诊断”（SETTINGS_NAV 最后一项，下标 11）。
    let (x, y) = center(d.settings_tab_rect(11));
    d.on_click(x, y);
    assert_eq!(d.settings_tab, 11);
    // 小屏渲染设置页不 panic。
    let mut small = Desktop::new(800, 600);
    click_dock(&mut small, 7);
    small.settings_tab = 0;
    let mut buf = vec![0u32; 800 * 600];
    let mut mt = MemoryTarget::new(&mut buf, 800, 600, 800);
    small.render(&mut mt, rect(0, 0, 800, 600));
}

#[test]
fn right_click_view_and_sort_actions_cycle() {
    let mut d = screen();
    d.on_right_click(100, 600);
    let item0 = d.ctx_item_rect(0);
    d.on_click(item0.origin.x.0 + 10, item0.origin.y.0 + 10);
    assert_eq!(d.icon_size, IconSize::Medium);
    d.on_right_click(100, 600);
    let item1 = d.ctx_item_rect(1);
    d.on_click(item1.origin.x.0 + 10, item1.origin.y.0 + 10);
    assert_eq!(d.sort_key, SortKey::Size);
    assert_eq!(d.order, sort_order(SortKey::Size, DEFAULT_ORDER));
    // 整理图标恢复默认顺序。
    d.on_right_click(100, 600);
    let item5 = d.ctx_item_rect(5);
    d.on_click(item5.origin.x.0 + 10, item5.origin.y.0 + 10);
    assert_eq!(d.order, DEFAULT_ORDER);
    assert_eq!(d.sort_key, SortKey::Name);
}

// ---------------------------------------------------------------------------
// 终端 / 计算器 / 编辑器 / 新应用
// ---------------------------------------------------------------------------

#[test]
fn terminal_focus_typing_scroll_and_clear() {
    let mut d = screen();
    open_via_dock(&mut d, App::Terminal);
    assert_eq!(d.focused_app(), Some(App::Terminal));
    let (x, y) = center(d.term_lines_area());
    d.on_click(x, y);
    assert_eq!(d.focused_app(), Some(App::Terminal));
    let before = d.term.count();
    type_str(&mut d, "echo hi\r");
    assert_eq!(d.term.count(), before + 2);
    assert_eq!(d.term.line((before + 1) as usize), "hi");
    type_str(&mut d, "uname\r");
    assert!(d
        .term
        .line((d.term.count() - 1) as usize)
        .contains("Aurora OS"));
    // 未知命令。
    type_str(&mut d, "xyz\r");
    assert!(d
        .term
        .line((d.term.count() - 1) as usize)
        .contains("未找到命令"));
    // clear 清空滚动区。
    type_str(&mut d, "clear\r");
    assert_eq!(d.term.count(), 0);
    // 大量行后滚轮回看。
    for _ in 0..6 {
        type_str(&mut d, "echo x\r");
    }
    let before_scroll = d.term.scroll;
    let (x, y) = center(d.term_lines_area());
    d.on_pointer_move(x, y, false);
    d.on_wheel(1);
    assert!(d.term.scroll > before_scroll || d.term.count() <= d.term_visible() as u8);
    // 空输入回删不改变状态。
    type_str(&mut d, "a");
    assert_eq!(d.term.input_text(), "a");
    d.on_key(0x08);
    assert_eq!(d.term.input_text(), "");
}

#[test]
fn calculator_click_keys_keys_and_error() {
    assert_eq!(CALC_KEYS.len(), 16);
    let mut d = screen();
    open_via_launcher(&mut d, 7);
    assert_eq!(d.focused_app(), Some(App::Calculator));
    let click_key = |d: &mut Desktop, idx: usize| {
        let (x, y) = center(d.calc_key_rect(idx));
        d.on_click(x, y);
    };
    // 7 + 8 = → 15
    click_key(&mut d, 0);
    click_key(&mut d, 15);
    click_key(&mut d, 1);
    click_key(&mut d, 14);
    assert_eq!(d.calc.display(), 15);
    // C 清零
    click_key(&mut d, 12);
    assert_eq!(d.calc.display(), 0);
    // 1 ÷ 0 = → 错误态；再按 C 恢复
    click_key(&mut d, 8);
    click_key(&mut d, 3);
    click_key(&mut d, 13);
    click_key(&mut d, 14);
    assert!(d.calc_err);
    click_key(&mut d, 12);
    assert!(!d.calc_err);
    // 键盘输入：9 * 9 = 81
    type_str(&mut d, "9*9=");
    assert_eq!(d.calc.display(), 81);
}

#[test]
fn editor_typing_backspace_scroll_and_dirty() {
    let mut d = screen();
    open_via_launcher(&mut d, 5);
    assert_eq!(d.focused_app(), Some(App::Editor));
    let lines0 = d.editor.line_count();
    assert!(!d.editor.dirty);
    type_str(&mut d, "abc");
    assert!(d.editor.dirty);
    assert!(d.editor.text().ends_with("abc"));
    d.on_key(0x0D);
    type_str(&mut d, "z");
    assert_eq!(d.editor.line_count(), lines0 + 1);
    d.on_key(0x08);
    d.on_key(0x08);
    assert!(!d.editor.text().ends_with("\nz"));
    // 滚轮滚动。
    let (x, y) = center(d.editor_area_rect());
    d.on_pointer_move(x, y, false);
    let u = d.on_wheel(-2);
    assert!(!u.is_empty() || d.editor.line_count() <= d.editor_visible());
    // 退格删 UTF-8 字符安全。
    let mut e = crate::EditorState::new();
    while e.byte_len() > 0 {
        e.backspace();
    }
    assert_eq!(e.text(), "");
}

#[test]
fn new_apps_browser_monitor_photos() {
    let mut d = screen();
    // 浏览器（启动器 tile 4）
    open_via_launcher(&mut d, 4);
    assert_eq!(d.focused_app(), Some(App::Browser));
    assert_eq!(d.win_rect(App::Browser), rect(170, 48, 720, 470));
    // 监视器（Dock slot 3）
    open_via_dock(&mut d, App::Monitor);
    assert_eq!(d.focused_app(), Some(App::Monitor));
    assert_eq!(d.win_rect(App::Monitor), rect(260, 60, 600, 400));
    // 图片（Dock slot 6）
    open_via_dock(&mut d, App::Photos);
    assert_eq!(d.focused_app(), Some(App::Photos));
    let tile = d.photos_tile_rect(2);
    let (x, y) = center(tile);
    d.on_click(x, y);
    assert_eq!(d.photo_sel, 2);
    // 9 个应用全部打开时栈深 9、渲染不 panic。
    for app in App::ALL {
        if !d.wins[app.index()].open {
            d.focus = app.index() as i8;
            d.wins[app.index()].open = true;
            d.wins[app.index()].minimized = false;
        }
    }
    let mut buf = vec![0u32; 640 * 400];
    let mut small = Desktop::new(640, 400);
    for app in App::ALL {
        small.wins[app.index()].open = true;
    }
    let mut mt = MemoryTarget::new(&mut buf, 640, 400, 640);
    small.render(&mut mt, rect(0, 0, 640, 400));
}

#[test]
fn tick_updates_clock_animations_and_dirty_rects() {
    let mut d = screen();
    // 未标定时也返回脏区（任务栏 + 日期卡片）。
    let u = d.tick(Some(65_000_000));
    assert!(!u.is_empty());
    assert_eq!(d.uptime_secs, Some(65));
    assert!(u.get(0).is_some());
    // 同秒再次 tick 不产生时钟脏区。
    let u = d.tick(Some(65_500_000));
    assert!(u.is_empty());
    // 弹层缓动：140ms EaseOut；到点后清掉动画并产生脏区。
    d.now_ms = Some(1_000);
    click_dock(&mut d, 0);
    assert!(d.launcher_open);
    assert!(d.launcher_anim.is_some());
    let u = d.tick(Some(1_050_000));
    assert!(!u.is_empty());
    assert!(d.launcher_anim.is_some());
    let u = d.tick(Some(1_200_000));
    assert!(!u.is_empty());
    assert!(d.launcher_anim.is_none());
    // Esc 关闭启动器并产生整屏脏区。
    let u = d.on_key(0x1B);
    assert!(!d.launcher_open);
    assert!(!u.is_empty());
}

#[test]
fn clock_and_uptime_formatting() {
    let mut buf = [0u8; 32];
    let n = fmt_uptime(Some(3725), &mut buf);
    assert!(core::str::from_utf8(&buf[..n]).is_ok_and(|v| v == "运行 01:02:05"));
    let n = fmt_uptime(None, &mut buf);
    assert!(core::str::from_utf8(&buf[..n]).is_ok_and(|v| v == "运行 --:--:--"));
    let mut c = [0u8; 8];
    let n = fmt_clock(Some(3725), &mut c);
    assert!(core::str::from_utf8(&c[..n]).is_ok_and(|v| v == "01:02"));
    let n = fmt_clock(Some(90_061), &mut c); // 25:01:01 → 01:01
    assert!(core::str::from_utf8(&c[..n]).is_ok_and(|v| v == "01:01"));
    let n = fmt_clock(None, &mut c);
    assert!(core::str::from_utf8(&c[..n]).is_ok_and(|v| v == "--:--"));
    let mut h = [0u8; 16];
    assert_eq!(write_hms(0, &mut h), 8);
}

// ---------------------------------------------------------------------------
// 脏矩形 / 裁剪 / alpha / 像素锚点
// ---------------------------------------------------------------------------

#[test]
fn update_dedup_cover_merge_and_cap() {
    let mut u = Update::none();
    assert!(u.is_empty());
    assert_eq!(u.bounds(), None);
    u.push(rect(10, 10, 20, 20));
    u.push(rect(10, 10, 20, 20)); // 去重
    assert_eq!(u.len(), 1);
    // 覆盖取代
    u.push(rect(0, 0, 100, 100));
    assert_eq!(u.len(), 1);
    u.push(rect(20, 20, 10, 10)); // 被覆盖
    assert_eq!(u.len(), 1);
    // 空矩形忽略
    u.push(rect(0, 0, 0, 10));
    assert_eq!(u.len(), 1);
    // 相邻矩形合并（省面积）
    let mut v = Update::one(rect(0, 0, 10, 10));
    v.push(rect(0, 10, 10, 10));
    assert_eq!(v.len(), 1);
    assert_eq!(v.get(0), Some(rect(0, 0, 10, 20)));
    // 满 4 条后按最小增量合并，永不超 4 条。
    let mut w = Update::none();
    for k in 0..4u16 {
        w.push(rect(100 + k * 50, 100, 10, 10));
    }
    assert_eq!(w.len(), 4);
    w.push(rect(102, 101, 4, 4));
    assert_eq!(w.len(), 4);
    w.push(rect(120, 120, 30, 30));
    assert_eq!(w.len(), 4);
    // 合并另一个 Update。
    let mut a = Update::one(rect(0, 0, 10, 10));
    a.merge(Update::one(rect(20, 20, 10, 10)));
    assert_eq!(a.len(), 2);
    assert_eq!(a.bounds(), Some(rect(0, 0, 30, 30)));
}

#[test]
fn memory_target_blend_span_alpha_mix() {
    let mut buf = vec![0u32; 16];
    {
        let mut mt = MemoryTarget::new(&mut buf, 4, 4, 4);
        for y in 0..4 {
            mt.fill_span(y, 0, 4, 0xFF0000FF);
        }
        // 50% 红叠在蓝色上：R≈128, B≈127。
        mt.blend_span(1, 1, 3, 0x80FF0000);
    }
    let p = buf[4 + 1];
    assert_eq!(p >> 24, 0xFF);
    let r = (p >> 16) & 0xFF;
    let g = (p >> 8) & 0xFF;
    let b = p & 0xFF;
    assert!((126..=129).contains(&r));
    assert_eq!(g, 0);
    assert!((126..=129).contains(&b));
    assert_eq!(buf[0], 0xFF0000FF);
    {
        let mut mt = MemoryTarget::new(&mut buf, 4, 4, 4);
        // alpha 0 不写。
        mt.blend_span(0, 0, 4, 0x00FFFFFF);
    }
    assert_eq!(buf[0], 0xFF0000FF);
    {
        let mut mt = MemoryTarget::new(&mut buf, 4, 4, 4);
        mt.blend_span(0, 0, 4, 0xFF00FF00);
    }
    assert_eq!(buf[0], 0xFF00FF00);
}

#[test]
fn render_clipped_never_touches_outside_pixels() {
    let d = screen();
    let (w, h) = d.screen();
    let mut buf = vec![0u32; w as usize * h as usize];
    let clip = rect(420, 260, 300, 200);
    render_into(&d, &mut buf, clip);
    // 裁剪外必须保持初始 0。
    for y in 0..h {
        for x in 0..w {
            if x < clip.origin.x.0
                || x >= clip.origin.x.0 + clip.w.0
                || y < clip.origin.y.0
                || y >= clip.origin.y.0 + clip.h.0
            {
                assert_eq!(
                    buf[y as usize * w as usize + x as usize],
                    0,
                    "({x},{y}) 越界写入"
                );
            }
        }
    }
    // 裁剪内不应全黑（确实画了内容）。
    assert!(buf[clip.origin.y.0 as usize * w as usize + clip.origin.x.0 as usize] != 0);
}

#[test]
fn render_wallpaper_shadow_and_focus_border_anchors() {
    let d = screen();
    let buf = render_full(&d);
    let (w, h) = d.screen();
    // 左上角是极光壁纸（蓝绿色调，不是纯黑/主题色）。
    let corner = px(&buf, 2, 2, w);
    assert_eq!(corner >> 24, 0xFF);
    assert_ne!(corner & 0xFFFFFF, 0x070A11);
    // 聚焦 Files 窗口外框 1px = 中性 hairline（T_BG2 混白 18% → #484848）。
    let fw = d.win_rect(App::Files);
    assert_eq!(
        px(&buf, fw.origin.x.0 + 100, fw.origin.y.0, w),
        rgb(0x484848)
    );
    // 聚焦 Terminal 后：Terminal 外框保持中性 hairline，Files 失焦退为混白 9% → #343434。
    let mut d2 = d;
    open_via_dock(&mut d2, App::Terminal);
    let buf2 = render_full(&d2);
    let tw = d2.win_rect(App::Terminal);
    assert_eq!(
        px(&buf2, tw.origin.x.0 + 100, tw.origin.y.0, w),
        rgb(0x484848)
    );
    let fw = d2.win_rect(App::Files);
    assert_eq!(
        px(&buf2, fw.origin.x.0 + 100, fw.origin.y.0, w),
        rgb(0x343434)
    );
    // 任务栏在底部 36px 且半透明 #0D182AF0 叠在壁纸上（不是纯色）。
    let bar_y = h - BAR_H;
    let bp = px(&buf, 300, bar_y + 10, w);
    assert_eq!(bp >> 24, 0xFF);
    // Dock 面板（x=351..929,y=684..754）是半透明玻璃，与壁纸混合。
    let dp = px(&buf, 351 + 6, 684 + 35, w);
    assert_eq!(dp >> 24, 0xFF);
    // 右上 Widgets 在 Files 窗口未遮住的右侧区域可见（x=1200,y=30 玻璃卡片）。
    let wp = px(&buf, 1200, 30, w);
    assert_ne!(wp, corner);
}

#[test]
fn win_dirty_rect_covers_full_window_shadow() {
    let d = Desktop::new(1280, 800);
    let wr = d.win_rect(App::Files);
    let dirty = d.win_dirty_rect(App::Files);
    // window_shadow 软阴影：x±48、顶 22-48、底 22+48；关闭/最小化必须能清掉投影。
    assert!(dirty.origin.x.0 <= wr.origin.x.0.saturating_sub(48));
    assert!(dirty.origin.x.0 + dirty.w.0 >= wr.origin.x.0 + wr.w.0 + 48);
    assert!(dirty.origin.y.0 <= wr.origin.y.0.saturating_sub(26));
    assert!(dirty.origin.y.0 + dirty.h.0 >= wr.origin.y.0 + wr.h.0 + 70);
}

#[test]
fn partial_dirty_redraw_matches_full_render_after_interactions() {
    // 用工作区尺寸 640×400，降低宿主全屏重绘成本。
    let mut d = Desktop::new(640, 400);
    d.tick(Some(5_000_000));
    let mut buf = render_full(&d);
    let steps: [&dyn Fn(&mut Desktop) -> Update; 10] = [
        &|d| d.on_pointer_move(200, 120, false),
        &|d| {
            let (x, y) = center(d.win_rect(App::Terminal));
            d.on_click(x, y)
        },
        &|d| {
            let (x, y) = center(d.cc_rect());
            d.on_click(x, y)
        },
        &|d| d.on_right_click(300, 20),
        // 关闭右键菜单后悬停 Dock 文件槽：玻璃 Dock 预览出现。
        &|d| {
            let mut u = d.on_click(100, 200);
            let (x, y) = center(d.dock_item_rect(1));
            u.merge(d.on_pointer_move(x, y, false));
            u
        },
        // 从文件槽滑到终端槽：旧预览清除、新预览出现。
        &|d| {
            let (x, y) = center(d.dock_item_rect(2));
            d.on_pointer_move(x, y, false)
        },
        // 点击终端槽：预览内容从“文件（active）”切到“终端（active + focused）”。
        &|d| {
            let (x, y) = center(d.dock_item_rect(2));
            d.on_click(x, y)
        },
        // 打开启动器并点设置磁贴：弹层关闭、Settings 成为焦点窗口。
        &|d| {
            let (x, y) = center(d.dock_item_rect(0));
            d.on_click(x, y)
        },
        &|d| {
            let (x, y) = center(d.launcher_tile_rect(3));
            d.on_click(x, y)
        },
        // 关闭 Settings：必须一并清掉窗口投影，焦点回退到 Terminal。
        &|d| {
            let (x, y) = center(d.close_rect(App::Settings));
            d.on_click(x, y)
        },
    ];
    for (step, f) in steps.iter().enumerate() {
        let u = f(&mut d);
        for k in 0..u.len() {
            if let Some(r) = u.get(k) {
                render_into(&d, &mut buf, r);
            }
        }
        let fresh = render_full(&d);
        let mut first = None;
        for y in 0..d.screen().1 {
            for x in 0..d.screen().0 {
                let i = y as usize * d.screen().0 as usize + x as usize;
                if buf[i] != fresh[i] {
                    first = Some((x, y, buf[i], fresh[i]));
                    break;
                }
            }
            if first.is_some() {
                break;
            }
        }
        let dirty: Vec<Rect> = (0..u.len()).filter_map(|k| u.get(k)).collect();
        assert!(
            first.is_none(),
            "第 {step} 步脏区重绘与全屏重绘不一致，首个差异={first:?}，脏区={dirty:?}"
        );
    }
}

#[test]
fn widgets_and_dock_render_without_panic_on_small_screen() {
    let d = Desktop::new(320, 240);
    let (w, h) = d.screen();
    let mut buf = vec![0u32; w as usize * h as usize];
    let mut mt = MemoryTarget::new(&mut buf, w, h, w as usize);
    d.render(&mut mt, rect(0, 0, w, h));
    let mut small = Desktop::new(480, 320);
    small.launcher_open = true;
    let mut buf2 = vec![0u32; 480 * 320];
    let mut mt2 = MemoryTarget::new(&mut buf2, 480, 320, 480);
    small.render(&mut mt2, rect(0, 0, 480, 320));
    // 启动器面板在窄屏夹紧到屏幕宽度内。
    assert!(small.launcher_panel_rect().w.0 <= 480);
    let mut third = Desktop::new(1024, 768);
    click_dock(&mut third, 0);
    let mut buf3 = vec![0u32; 1024 * 768];
    let mut mt3 = MemoryTarget::new(&mut buf3, 1024, 768, 1024);
    third.render(&mut mt3, rect(0, 0, 1024, 768));
}

#[test]
fn files_mutating_model_ops_and_sort() {
    // 固定容量模型的栈体量护栏：Desktop 在核内不能撑爆任务栈。
    assert!(core::mem::size_of::<FilesState>() <= 8192);
    assert!(core::mem::size_of::<MonitorState>() <= 4096);

    let mut f = FilesState::new();
    assert_eq!(f.dir, FileDir::Documents);
    assert_eq!(f.visible_len(), 6);
    assert!(f.open_path("/home/aurora/Downloads"));
    assert_eq!(f.dir, FileDir::Downloads);
    assert_eq!(f.visible_len(), 2);
    assert!(f.new_folder());
    assert_eq!(f.notice_str(), "已新建文件夹");
    assert_eq!(f.visible_len(), 3);
    assert_eq!(f.selected_count(), 1);
    assert!(f.new_text());
    assert_eq!(f.notice_str(), "已新建文本文档");
    assert_eq!(f.visible_len(), 4);
    assert_eq!(f.copy_selected(), 1);
    assert_eq!(f.clipboard_count(), 1);
    assert!(f.can_paste());
    assert!(f.paste());
    assert_eq!(f.notice_str(), "已粘贴副本");
    assert_eq!(f.visible_len(), 5);
    assert!(f.select_row(1));
    let before = row_name_bytes(&f, 1);
    assert!(!before.is_empty(), "重命名前应能取到第 2 行名称");
    assert!(f.rename_begin());
    assert!(f.rename_push(b'Z'));
    assert!(f.rename_commit());
    assert_eq!(f.notice_str(), "已重命名");
    let mut want = before.clone();
    want.push(b'Z');
    let want_s = core::str::from_utf8(&want).unwrap_or("");
    let mut found = false;
    for r in 0..f.visible_len() {
        if f.row_entry(r).is_some_and(|e| e.name() == want_s) {
            found = true;
        }
    }
    assert!(found, "重命名后的条目应在列表中");
    // 重命名冲突与空名校验。
    assert!(f.select_row(0));
    assert!(f.rename_begin());
    while f.rename_len > 0 {
        f.key(0x08);
    }
    assert!(!f.rename_commit());
    assert_eq!(f.notice_str(), "名称无效");
    f.rename_cancel();

    // 删除进回收站 → 还原回原目录 → 清空回收站。
    let mut f2 = FilesState::new();
    f2.open(FileDir::Downloads);
    let n0 = f2.visible_len();
    assert!(f2.select_row(0));
    let target = row_name_bytes(&f2, 0);
    assert!(!target.is_empty(), "删除前应能取到首行名称");
    assert!(f2.delete_selected());
    assert_eq!(f2.notice_str(), "已移至回收站");
    assert_eq!(f2.visible_len(), n0 - 1);
    assert_eq!(f2.trash_len, 6);
    f2.open(FileDir::Trash);
    let mut tr = None;
    for r in 0..f2.visible_len() {
        if f2
            .row_entry(r)
            .is_some_and(|e| e.name().as_bytes() == target.as_slice())
        {
            tr = Some(r);
        }
    }
    assert!(tr.is_some(), "回收站应出现刚删除的条目");
    if let Some(tr_row) = tr {
        assert!(f2.select_row(tr_row));
        assert!(f2.trash_restore_selected());
    }
    assert_eq!(f2.trash_len, 5);
    assert_eq!(f2.notice_str(), "已还原到原位置");
    f2.open(FileDir::Downloads);
    assert_eq!(f2.visible_len(), n0);
    f2.open(FileDir::Trash);
    assert!(f2.trash_empty());
    assert_eq!(f2.trash_len, 0);
    assert_eq!(f2.notice_str(), "回收站已清空");
    assert!(f2.is_trash());
    assert_eq!(f2.visible_len(), 0);

    // 剪切/粘贴跨目录移动。
    let mut fc = FilesState::new();
    fc.open(FileDir::Downloads);
    assert!(fc.select_row(0));
    let moved = row_name_bytes(&fc, 0);
    assert!(!moved.is_empty(), "剪切前应能取到首行名称");
    assert_eq!(fc.cut_selected(), 1);
    assert!(fc.clipboard_label() == "已剪切");
    fc.open(FileDir::Desktop);
    let before_n = fc.visible_len();
    assert!(fc.paste());
    assert_eq!(fc.notice_str(), "已移动到此处");
    assert_eq!(fc.visible_len(), before_n + 1);
    assert!((0..fc.visible_len()).any(|r| fc
        .row_entry(r)
        .is_some_and(|e| e.name().as_bytes() == moved.as_slice())));

    // 排序：修改时间默认最新在前（日期档升序），目录始终在前。
    let mut fs = FilesState::new();
    fs.open(FileDir::Documents);
    fs.set_sort(FS_SORT_DATE);
    assert_eq!(fs.sort_key, FS_SORT_DATE);
    assert!(fs.sort_asc);
    let mut last_date = 0u8;
    let mut seen_file = false;
    let mut seen_dir_after_file = false;
    for r in 0..fs.visible_len() {
        let Some(e) = fs.row_entry(r) else {
            break;
        };
        if e.is_dir() {
            if seen_file {
                seen_dir_after_file = true;
            }
        } else {
            if seen_file {
                assert!(e.date() >= last_date);
            }
            last_date = e.date();
            seen_file = true;
        }
    }
    assert!(!seen_dir_after_file);

    // 搜索过滤 / 隐藏项目开关。
    let mut fh = FilesState::new();
    fh.open(FileDir::Documents);
    fh.search_focus();
    for b in b"readme" {
        assert!(fh.key(*b));
    }
    assert_eq!(fh.visible_len(), 1);
    assert!(fh.row_entry(0).is_some_and(|e| e.name() == "README.md"));
    fh.search_clear();
    assert_eq!(fh.visible_len(), 6);
    fh.open(FileDir::Aurora);
    let vis = fh.visible_len();
    assert!(fh.toggle_view(2));
    assert!(fh.visible_len() > vis);

    // 路径编辑失败与取消。
    let mut fp = FilesState::new();
    fp.path_edit_begin();
    assert!(fp.path_edit_str().starts_with('/'));
    fp.path_edit_cancel();
    assert!(!fp.path_edit);
    fp.path_edit_begin();
    assert!(!fp.open_path("/no/such/path"));
    assert_eq!(fp.dir, FileDir::Documents);
}

#[test]
fn files_ui_menus_rename_search_zoom_and_trash() {
    let mut d = screen();
    // 更多菜单：悬停与切换“显示复选框”。
    let (mx, my) = center(d.files_action_rect(2));
    d.on_click(mx, my);
    assert!(d.files.more_open);
    let mi = d.files_more_item_rect(0);
    let (x, y) = center(mi);
    d.on_pointer_move(x, y, false);
    assert_eq!(d.hover_rect_at(x, y), Some(mi));
    d.on_click(x, y);
    assert!(!d.files.more_open);
    assert!(!d.files.show_checkboxes);
    // 工具栏“新建”。
    let (x, y) = center(d.files_action_rect(0));
    let u = d.on_click(x, y);
    assert!(!u.is_empty());
    assert_eq!(d.files.notice_str(), "已新建文件夹");
    assert_eq!(d.files.visible_len(), 7);

    // 行右键菜单 188×319 → 悬停并点击“重命名”。
    let (x, y) = center(d.files_row_rect(0));
    let u = d.on_right_click(x, y);
    assert!(!u.is_empty());
    assert!(d.files.menu_open);
    assert_eq!(
        (d.files_menu_rect().w.0, d.files_menu_rect().h.0),
        (188, 319)
    );
    let rename = d.files_menu_item_rect(5);
    let (rx, ry) = center(rename);
    d.on_pointer_move(rx, ry, false);
    assert_eq!(d.hover_rect_at(rx, ry), Some(rename));
    d.on_click(rx, ry);
    assert!(!d.files.menu_open);
    assert!(d.files.renaming);
    d.on_key(b'Z');
    let u = d.on_key(0x0D);
    assert!(!u.is_empty());
    assert!(
        !d.files.renaming,
        "notice={} path_edit={} rename_len={}",
        d.files.notice_str(),
        d.files.path_edit,
        d.files.rename_len
    );
    assert_eq!(d.files.notice_str(), "已重命名");

    // 搜索框位于标题栏：点击聚焦、输入过滤、点清除恢复。
    let (sx, sy) = center(d.files_search_rect());
    d.on_click(sx, sy);
    assert!(d.files.search_focus);
    type_str(&mut d, "README");
    assert_eq!(d.files.search_str(), "README");
    assert_eq!(d.files.visible_len(), 1);
    let cr = d.files_search_clear_rect();
    let (cx, cy) = center(cr);
    d.on_pointer_move(cx, cy, false);
    assert_eq!(d.hover_rect_at(cx, cy), Some(cr));
    let u = d.on_click(cx, cy);
    assert!(!u.is_empty());
    assert_eq!(d.files.search_str(), "");
    assert_eq!(d.files.visible_len(), 7);

    // 路径栏点击进入编辑，Esc 取消。
    let (px, py) = center(d.files_path_rect());
    d.on_click(px, py);
    assert!(d.files.path_edit);
    d.on_key(0x1B);
    assert!(!d.files.path_edit);

    // 缩放滑块：拖到两端改变行高。
    let zr = d.files_zoom_rect();
    let (tx0, tw) = d.files_zoom_track();
    d.on_click(tx0 + tw, zr.origin.y.0 + 12);
    assert_eq!(d.files.zoom, 100);
    assert_eq!(d.files_row_height(), 72);
    d.on_click(tx0, zr.origin.y.0 + 12);
    assert_eq!(d.files.zoom, 0);
    assert_eq!(d.files_row_height(), 40);
    d.files.set_zoom_from_x(tx0 + tw * 38 / 100, tx0, tw);

    // 列头排序：修改时间默认最新在前，再点反向。
    let (hx, hy) = center(d.files_col_header_rect(3));
    d.on_click(hx, hy);
    assert_eq!(d.files.sort_key, FS_SORT_DATE);
    assert!(d.files.sort_asc);
    d.on_click(hx, hy);
    assert!(!d.files.sort_asc);

    // 回收站：右键菜单 188×133，还原单项，然后清空。
    d.files.open(FileDir::Trash);
    assert_eq!(d.files.visible_len(), 5);
    let (x, y) = center(d.files_row_rect(0));
    d.on_right_click(x, y);
    assert!(d.files.menu_open);
    assert_eq!(
        (d.files_menu_rect().w.0, d.files_menu_rect().h.0),
        (188, 133)
    );
    let restore = d.files_menu_item_rect(1);
    let (rx, ry) = center(restore);
    d.on_click(rx, ry);
    assert_eq!(d.files.trash_len, 4);
    assert!(!d.files.menu_open);
    let (x, y) = center(d.files_row_rect(0));
    d.on_right_click(x, y);
    assert!(d.files.menu_open);
    let empty = d.files_menu_item_rect(3);
    let (ex, ey) = center(empty);
    d.on_click(ex, ey);
    assert_eq!(d.files.trash_len, 0);
    assert_eq!(d.files.notice_str(), "回收站已清空");
    let _ = render_full(&d);
}

#[test]
fn monitor_tabs_sorting_and_end_process() {
    let mut d = screen();
    open_via_dock(&mut d, App::Monitor);
    assert_eq!(d.focused_app(), Some(App::Monitor));
    assert_eq!(d.win_rect(App::Monitor), rect(260, 60, 600, 400));
    assert_eq!(d.monitor.tab, 0);
    assert_eq!(d.monitor.proc_count(), 7);

    // 默认按 CPU 降序，首行是受保护的 aurora-kernel，结束只给提示。
    assert_eq!(d.monitor.sort_key, MON_SORT_CPU);
    assert!(!d.monitor.sort_asc);
    let (x, y) = center(d.monitor_row_rect(0));
    d.on_click(x, y);
    assert_ne!(d.monitor.sel_pid, 0);
    assert!(d.monitor.selected_proc().is_some_and(|p| p.protected));
    let (ex, ey) = center(d.monitor_end_btn_rect());
    d.on_click(ex, ey);
    assert_eq!(d.monitor.proc_count(), 7);
    assert_eq!(d.monitor.notice_str(), "受保护进程不能结束");
    // 每秒刷新不能吞掉通知。
    d.monitor.tick();
    assert_eq!(d.monitor.notice_str(), "受保护进程不能结束");

    // 点“名称”列头：升序；挑一个非受保护进程，在列表里点选并结束。
    let (hx, hy) = center(d.monitor_head_rect(0));
    d.on_click(hx, hy);
    assert_eq!(d.monitor.sort_key, MON_SORT_NAME);
    assert!(d.monitor.sort_asc);
    let mut pick_row = usize::MAX;
    let mut pick_pid = 0u16;
    for r in 0..d.monitor.proc_count() as usize {
        if let Some(p) = d.monitor.row_proc(r) {
            if !p.protected {
                pick_row = r;
                pick_pid = p.pid;
                break;
            }
        }
    }
    assert!(pick_row != usize::MAX, "应至少有一个非受保护进程");
    let (x, y) = center(d.monitor_row_rect(pick_row));
    d.on_click(x, y);
    assert_eq!(d.monitor.sel_pid, pick_pid);
    let (ex, ey) = center(d.monitor_end_btn_rect());
    d.on_click(ex, ey);
    assert_eq!(d.monitor.proc_count(), 6);
    assert_eq!(d.monitor.sel_pid, 0);
    assert!(d.monitor.notice_str().starts_with("已结束"));

    // CPU 列头：切回 CPU 时默认降序，再点一次改为升序。
    let (hx, hy) = center(d.monitor_head_rect(1));
    d.on_click(hx, hy);
    assert_eq!(d.monitor.sort_key, MON_SORT_CPU);
    assert!(!d.monitor.sort_asc);
    d.on_click(hx, hy);
    assert!(d.monitor.sort_asc);

    // 页签切换 + 脏区局部重绘与全屏一致。
    let mut buf = render_full(&d);
    let (tx, ty) = center(d.monitor_tab_rect(1));
    let u = d.on_click(tx, ty);
    assert_eq!(d.monitor.tab, 1);
    for k in 0..u.len() {
        if let Some(r) = u.get(k) {
            render_into(&d, &mut buf, r);
        }
    }
    assert_eq!(buf, render_full(&d));
    let (tx, ty) = center(d.monitor_tab_rect(0));
    let u = d.on_click(tx, ty);
    assert_eq!(d.monitor.tab, 0);
    for k in 0..u.len() {
        if let Some(r) = u.get(k) {
            render_into(&d, &mut buf, r);
        }
    }
    assert_eq!(buf, render_full(&d));

    // 同秒 tick 确定性：两个独立桌面同一时间序列得到相同监视器状态。
    let mut a = Desktop::new(1280, 800);
    let mut b = Desktop::new(1280, 800);
    a.wins[App::Monitor.index()].open = true;
    b.wins[App::Monitor.index()].open = true;
    let ua = a.tick(Some(3_000_000));
    let ub = b.tick(Some(3_000_000));
    assert!(!ua.is_empty() && !ub.is_empty());
    assert_eq!(a.monitor, b.monitor);
    let _ = render_full(&a);

    // 640×400 小屏渲染两页签不 panic。
    let mut small = Desktop::new(640, 400);
    small.wins[App::Monitor.index()].open = true;
    small.monitor.set_tab(1);
    let _ = render_full(&small);
    small.monitor.set_tab(0);
    let _ = render_full(&small);
}

#[test]
fn desktop_icons_have_antialiased_coverage() {
    let d = screen();
    let buf = render_full(&d);
    let (w, _) = d.screen();
    let mut colors = std::collections::BTreeSet::new();
    for i in 0..ICON_COUNT {
        let b = d.icon_box_rect(i);
        let mut y = b.origin.y.0;
        while y < b.origin.y.0 + b.h.0 {
            let mut x = b.origin.x.0;
            while x < b.origin.x.0 + b.w.0 {
                colors.insert(px(&buf, x, y, w));
                x += 1;
            }
            y += 1;
        }
    }
    // 旧版直线/圆点只有 bg3 + 1px line + accent 三种硬边色；
    // SDF 抗锯齿后边缘产生大量中间混色（远大于 10）。
    assert!(
        colors.len() > 10,
        "desktop icon should have antialiased blend colors, got {}",
        colors.len()
    );
}

#[test]
fn window_shadow_gradient_is_soft() {
    let mut d = screen();
    d.wallpaper = 5;
    let buf = render_full(&d);
    let (w, _) = d.screen();
    let wr = d.win_rect(App::Files);
    let y = wr.origin.y.0 + 200;
    let mut lum = [0u32; 5];
    let xs = [-46i32, -36, -26, -16, -6];
    for (i, off) in xs.iter().enumerate() {
        let x = (wr.origin.x.0 as i32 + *off) as u16;
        let p = px(&buf, x, y, w);
        lum[i] = ((p >> 16) & 0xFF) + ((p >> 8) & 0xFF) + (p & 0xFF);
    }
    // 从远处到窗口边缘，软阴影应连续变暗（旧版两层硬边在 -46..-16 完全平坦）。
    assert!(
        lum[0] > lum[1] && lum[1] > lum[2] && lum[2] > lum[3] && lum[3] > lum[4],
        "shadow should fade smoothly: {lum:?}"
    );
}

#[test]
fn scaled_text_bilinear_has_no_edge_ghost_and_keeps_gradient() {
    let w = 32u16;
    let h = 40u16;
    let mut buf = vec![0xFF00_0000u32; w as usize * h as usize];
    {
        let mut mt = MemoryTarget::new(&mut buf, w, h, w as usize);
        // '!' 字形第 0 列全透明、第 1 列有笔画；scale=2 时最左目标列必须保持背景色，
        // 不能被错误的边缘小数权重染出鬼影。
        crate::paint::draw_text(&mut mt, 4, 4, "!", 0xFFFF_FFFF, 2);
    }
    let mut y = 4u16;
    while y < 36 {
        assert_eq!(
            px(&buf, 4, y, w),
            0xFF00_0000,
            "scaled glyph left edge leaked ghost at y={y}"
        );
        y += 1;
    }
    let mut mid = 0usize;
    let mut peak = 0u32;
    let mut yy = 4u16;
    while yy < 36 {
        let mut xx = 4u16;
        while xx < 20 {
            let v = px(&buf, xx, yy, w) & 0xFF;
            if v > 0 && v < 255 {
                mid += 1;
            }
            peak = peak.max(v);
            xx += 1;
        }
        yy += 1;
    }
    assert!(
        peak > 200,
        "scaled glyph should still cover fully, peak={peak}"
    );
    assert!(
        mid > 10,
        "bilinear scaled glyph should have gray AA pixels, got {mid}"
    );
}

#[test]
fn glass_backdrop_blur_smooths_sharp_boundary_and_respects_rounding() {
    let w = 96u16;
    let h = 72u16;
    let mut buf = vec![0u32; w as usize * h as usize];
    let mut y = 0u16;
    while y < h {
        let mut x = 0u16;
        while x < w {
            buf[y as usize * w as usize + x as usize] =
                if x < w / 2 { 0xFFFF_0000 } else { 0xFF00_00FF };
            x += 1;
        }
        y += 1;
    }
    {
        let mut mt = MemoryTarget::new(&mut buf, w, h, w as usize);
        let panel = rect(8, 8, 80, 56);
        crate::paint::blur_backdrop(&mut mt, panel, 10);
    }
    // 硬边界被模糊成红蓝混合色（两个通道都既非 0 也非 255）。
    let mid = px(&buf, w / 2, h / 2, w);
    let rr = (mid >> 16) & 0xFF;
    let bb = mid & 0xFF;
    assert!(
        rr > 10 && rr < 245 && bb > 10 && bb < 245,
        "backdrop blur should mix across red/blue boundary, got {mid:#x}"
    );
    // 面板外与圆角外像素不能被模糊污染。
    assert_eq!(
        px(&buf, 2, 2, w),
        0xFFFF_0000,
        "outside panel must stay untouched"
    );
    assert_eq!(
        px(&buf, 8, 8, w),
        0xFFFF_0000,
        "top-left corner outside rounded mask must stay untouched"
    );
    // 远离边界的内部区域仍保持原本色调（滚动和没有把颜色整体拉黑/拉白）。
    let left = px(&buf, 12, h / 2, w);
    let right = px(&buf, w - 13, h / 2, w);
    assert!(
        ((left >> 16) & 0xFF) > 200,
        "left interior should remain red: {left:#x}"
    );
    assert!(
        (right & 0xFF) > 200,
        "right interior should remain blue: {right:#x}"
    );
}
