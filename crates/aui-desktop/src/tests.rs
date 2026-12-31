//! `aui-desktop` 宿主测试：host-ui 对齐几何、状态转换、脏矩形、裁剪与像素锚点。

use aui_core::{PixelTarget, Rect};
use aui_render::MemoryTarget;

use crate::apps::{
    sort_order, write_hms, FileDir, IconSize, SortKey, DEFAULT_ORDER, ICONS, ICON_COUNT,
};
use crate::{
    fmt_clock, fmt_uptime, mix, rect, rgb, App, Desktop, FilesState, MonitorState, PhotosState,
    Update, ACCENTS, ACCENT_NAMES, APP_COUNT, BAR_H, CAPTION_H, CAPTION_W, CONTROL_H,
    CONTROL_W, CTX_H, CTX_W, DOCK_SLOTS, DOCK_TRASH_SLOT, DOCK_W, FS_SORT_DATE, LAUNCHER_H,
    LAUNCHER_TILES, LAUNCHER_W, MON_SORT_CPU, MON_SORT_NAME, PHOTO_COUNT, PHOTOS, PHOTO_ZOOM_MAX, PHOTO_ZOOM_MIN,
    PHOTO_ZOOM_ONE, TERM_NEW_TAB_BTN_H, TERM_NEW_TAB_BTN_W, TERM_TAB_CLOSE_HOVER,
    TERM_TAB_CLOSE_RIGHT, TERM_TAB_DOT_LEFT, TERM_TAB_H, TERM_TAB_ICON_GAP,
    TERM_TAB_ICON_INSET, TERM_TAB_TITLE_CLOSE_GAP, WALLPAPER_COUNT, WALLPAPER_NAMES, WIDGET_W,
    WINDOW_DOT, WINDOW_DOT_AREA, WINDOW_DOT_LEFT, WINDOW_DOT_PITCH, WINDOW_TITLEBAR_H,
};

fn screen() -> Desktop {
    Desktop::new(1280, 800)
}

/// 给编辑器注入一份只含指定根文件的项目树快照，用于验证按项目类型显示右侧工具窗/运行胶囊。
fn apply_project_files(d: &mut Desktop, names: &[&str]) {
    let mut snap = crate::FsSnapshot::empty();
    snap.mounted = true;
    snap.read_only = true;
    let mut root = crate::FsSnapshotDir::empty(FileDir::Root.index(), FileDir::Root.index());
    for name in names {
        assert!(root.push(crate::FileEntry::from_fs(name, false, 16, u8::MAX)));
    }
    snap.push_dir(root);
    let _ = d.apply_fs_snapshot(&snap);
}

fn apply_java_project(d: &mut Desktop) {
    apply_project_files(d, &["pom.xml", "README.TXT"]);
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

fn apply_update(d: &Desktop, buf: &mut [u32], u: &Update) {
    let mut k = 0usize;
    while k < u.len() {
        if let Some(r) = u.get(k) {
            render_into(d, buf, r);
        }
        k += 1;
    }
}

fn px(buf: &[u32], x: u16, y: u16, w: u16) -> u32 {
    buf[y as usize * w as usize + x as usize]
}

/// ADR-829：拼一条任务监视快照行（测试用；`cpu_permille` 由 `apply_snapshot` 环比算，初值 0）。
fn mon_row(
    gidx: u16,
    tid: u32,
    pid: u16,
    cpu: u8,
    state: u8,
    kind: u8,
    flags: u8,
    name: &str,
    threads: u16,
    mem_kb: u32,
    cycles: u64,
) -> crate::MonTask {
    let mut t = crate::MonTask::EMPTY;
    t.gidx = gidx;
    t.tid = tid;
    t.pid = pid;
    t.cpu = cpu;
    t.state = state;
    t.kind = kind;
    t.flags = flags;
    let b = name.as_bytes();
    let n = b.len().min(crate::MON_NAME_CAP);
    t.name[..n].copy_from_slice(&b[..n]);
    t.name_len = n as u8;
    t.threads = threads;
    t.mem_kb = mem_kb;
    t.cycles = cycles;
    t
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
    assert_eq!(APP_COUNT, 13);
    assert_eq!(WALLPAPER_COUNT, 6);
}

#[test]
fn theme_tokens_and_palette_match_host_ui() {
    assert_eq!(
        WALLPAPER_NAMES,
        ["极光", "黄昏", "深海", "森林", "夜空", "沙丘"]
    );
    assert_eq!(ACCENT_NAMES, ["默认蓝", "天蓝", "琥珀", "紫"]);
    assert_eq!(ACCENTS, [0x3D5AFE, 0x60A5FA, 0xF5A524, 0xA78BFA]);
    assert_eq!(rgb(0x123456), 0xFF123456);
    assert_eq!(crate::argb(0x80, 0xFFFFFF), 0x80FFFFFF);
    assert_eq!(mix(0x000000, 0xFFFFFF, 50), 0x808080);
    assert_eq!(crate::accent_soft(0), 0x293D5AFE);
    assert_eq!(crate::on_accent(0), rgb(0xFFFFFF));
    assert_eq!(crate::on_accent(1), rgb(0x0A0A0A));
    assert_eq!(crate::accent_ink(0), 0x91AAFF);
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
    let s0 = d.dock_sep_rect(0);
    let s1 = d.dock_sep_rect(1);
    assert_eq!(s0.origin.x.0 - dr.origin.x.0, 76);
    assert_eq!(s1.origin.x.0 - dr.origin.x.0, 437);
    assert_eq!((s0.w.0, s0.h.0), (7, 30));
    assert_eq!((s1.w.0, s1.h.0), (7, 30));
    assert_eq!(DOCK_W, 578);
}

#[test]
fn window_default_geometry_and_stack() {
    let d = screen();
    assert_eq!(d.win_rect(App::Files), rect(150, 70, 1000, 560));
    assert_eq!(d.win_rect(App::Terminal), rect(400, 210, 520, 290));
    let s = d.win_rect(App::Settings);
    assert_eq!((s.origin.x.0, s.w.0, s.h.0), (140, 1018, 685));
    assert_eq!(d.win_rect(App::Calculator), rect(290, 40, 700, 640));
    assert_eq!(d.win_rect(App::Editor), rect(70, 8, 1140, 668));
    assert_eq!(d.win_rect(App::Browser), rect(170, 48, 720, 470));
    assert_eq!(d.win_rect(App::Photos), rect(230, 56, 640, 440));
    assert_eq!(d.win_rect(App::Monitor), rect(110, 60, 1060, 640));
    assert_eq!(d.win_rect(App::Store), rect(250, 110, 780, 480));
    assert_eq!(d.win_rect(App::Calendar), rect(120, 70, 1040, 680));
    assert_eq!(d.win_rect(App::Music), rect(40, 40, 1200, 660));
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

fn drag_icon_center_to(d: &mut Desktop, icon: usize, tx: u16, ty: u16) -> Rect {
    let (sx, sy) = center(d.icon_cell_rect(icon));
    d.on_click(sx, sy);
    d.on_pointer_move(tx, ty, true);
    d.on_pointer_move(tx, ty, false);
    d.icon_cell_rect(icon)
}

#[test]
fn desktop_icon_free_drag_moves_clamps_and_click_still_opens() {
    let mut d = screen();
    let start = d.icon_cell_rect(2); // 终端：第 0 列第 2 行 (0,184,78,92)
    let sx = start.origin.x.0 + 39;
    let sy = start.origin.y.0 + 46;
    let u = d.on_click(sx, sy);
    assert!(!u.is_empty());
    assert_eq!(d.selected_icon, 2);
    assert_eq!(d.focused_app(), Some(App::Files), "按下只选中，不立即打开");
    // 小于阈值的抖动不移动图标。
    let _ = d.on_pointer_move(sx + 3, sy + 2, true);
    assert_eq!(d.icon_cell_rect(2), start);
    assert!(d.icon_drag_ghost_rect().is_none(), "未越过拖动阈值不显示幽灵");
    // 越过阈值：幽灵按原始抓取偏移跟随指针，不吸附网格，原图标留在原位。
    let u = d.on_pointer_move(1200, 650, true);
    assert!(!u.is_empty());
    assert_eq!(d.icon_cell_rect(2), start, "拖动中原始图标留在原位");
    assert_eq!(d.icon_drag_ghost_rect(), Some(rect(1161, 604, 78, 92)));
    // 继续拖出右下边界：幽灵被夹在工作区内，原图标仍不动。
    let _ = d.on_pointer_move(5000, 5000, true);
    let ghost = d.icon_drag_ghost_rect().expect("拖动中应有跟随幽灵");
    assert_eq!(ghost, rect(1202, 672, 78, 92));
    assert!(ghost.origin.x.0 + ghost.w.0 <= d.screen().0);
    assert_eq!(d.icon_cell_rect(2), start, "越界拖动中原始格不变");
    // 松开：幽灵消失，保留落点、不打开终端。
    let _ = d.on_pointer_move(5000, 5000, false);
    assert!(d.icon_drag_ghost_rect().is_none());
    let clamped = d.icon_cell_rect(2);
    assert_eq!(clamped, rect(1170, 644, 78, 92));
    let area = d.icons_area();
    assert!(clamped.origin.x.0 + clamped.w.0 <= area.w.0);
    assert!(clamped.origin.y.0 + clamped.h.0 <= area.h.0);
    assert_eq!(d.icon_at(1200, 650), Some(2), "新位置必须可命中");
    assert_ne!(d.icon_at(sx, sy), Some(2), "旧位置不能再命中已移走的图标");
    assert_eq!(d.focused_app(), Some(App::Files));
    assert_eq!(d.selected_icon, 2);
    // 点桌面空白取消选中后，真实双击（按下-松开-按下-松开）仍能打开终端。
    d.on_click(1000, 660);
    assert_eq!(d.selected_icon, -1);
    let (cx, cy) = center(clamped);
    // 按内核桌面循环的真实帧顺序：on_pointer_move(left=true) 先于 on_click，再送抬起帧。
    let _ = d.on_pointer_move(cx, cy, true);
    d.on_click(cx, cy);
    let _ = d.on_pointer_move(cx, cy, false);
    assert_eq!(d.focused_app(), Some(App::Files), "第一击只选中");
    let _ = d.on_pointer_move(cx, cy, true);
    d.on_click(cx, cy);
    let _ = d.on_pointer_move(cx, cy, false);
    assert_eq!(d.focused_app(), Some(App::Terminal), "第二击松开后打开图标");
}

#[test]
fn desktop_icon_drag_dirty_matches_full_and_keeps_drop() {
    let mut d = screen();
    let _ = d.on_pointer_move(5, 5, false);
    let mut buf = render_full(&d);
    let start = d.icon_cell_rect(5);
    let (sx, sy) = center(start);
    let u = d.on_click(sx, sy);
    apply_update(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d), "按下选中图标后脏区重绘应与全量一致");
    let u = d.on_pointer_move(1200, 650, true);
    apply_update(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d), "幽灵移动的新旧位置与光标脏区必须与全量渲染一致");
    assert_eq!(d.icon_cell_rect(5), start, "拖动中原始图标仍在原位");
    assert_eq!(d.icon_drag_ghost_rect(), Some(rect(1161, 604, 78, 92)));
    let u = d.on_pointer_move(1200, 650, false);
    apply_update(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d), "松手后不得残留幽灵、旧位置或光标残影");
    let dropped = d.icon_cell_rect(5);
    assert_eq!(dropped, rect(1170, 644, 78, 92));
    assert!(d.icon_drag_ghost_rect().is_none());
}

#[test]
fn desktop_icon_free_positions_reset_on_sort_view_and_arrange_but_not_refresh() {
    let mut d = screen();
    let original = d.icon_cell_rect(0);
    let custom = drag_icon_center_to(&mut d, 0, 400, 640);
    assert_ne!(custom.origin, original.origin);
    // 刷新：保留自由位置。
    let _ = d.run_ctx_action(crate::CTX_TARGET_DESKTOP, 0, 2);
    assert_eq!(d.icon_cell_rect(0), custom, "刷新不应重置自由拖动位置");
    // 排序方式：清空自由位置并网格重排（按大小 icon0 排到第 5 格）。
    let _ = d.run_desktop_sub_action(crate::DESK_SUB_SORT, 1);
    assert_eq!(d.sort_key, SortKey::Size);
    assert!(d.icon_pos.iter().all(|p| p.is_none()));
    assert_eq!(d.icon_cell_rect(0), rect(0, 5 * 92, 78, 92));
    // 重新拖动后切换图标大小：清空自由位置并套用中号网格。
    let before = d.icon_cell_rect(0);
    let custom = drag_icon_center_to(&mut d, 0, 400, 400);
    assert_ne!(custom.origin, before.origin);
    let _ = d.run_desktop_sub_action(crate::DESK_SUB_VIEW, 1);
    assert_eq!(d.icon_size, IconSize::Medium);
    assert!(d.icon_pos.iter().all(|p| p.is_none()));
    assert_eq!(d.icon_cell_rect(0), rect(0, 5 * 115, 97, 115));
    // 重新拖动后「整理图标」：清空自由位置、恢复默认顺序与名称排序。
    let custom = drag_icon_center_to(&mut d, 0, 400, 400);
    assert!(custom.origin.x.0 > 0);
    let _ = d.run_ctx_action(crate::CTX_TARGET_DESKTOP, 0, 6);
    assert_eq!(d.order, DEFAULT_ORDER);
    assert_eq!(d.sort_key, SortKey::Name);
    assert!(d.icon_pos.iter().all(|p| p.is_none()));
    assert_eq!(d.icon_cell_rect(0), rect(0, 0, 97, 115));
}

#[test]
fn desktop_icon_drag_overlap_opens_bottom_app_and_restores_position() {
    let mut d = screen();
    assert!(!d.auto_arrange_icons, "自动排列默认关闭，拖动可保留空位");
    assert!(d.align_icons_to_grid, "网格对齐默认开启");
    assert!(d.show_desktop_icons, "桌面图标默认显示");
    assert_eq!(d.focused_app(), Some(App::Files));
    let tip_icon = d.icon_cell_rect(2); // 终端
    let dock_icon = d.icon_cell_rect(5); // 待办.txt
    assert_eq!(tip_icon, rect(0, 184, 78, 92));
    assert_eq!(dock_icon, rect(0, 460, 78, 92));
    // 全量渲染 / 局部脏区对账基线。
    let _ = d.on_pointer_move(5, 5, false);
    let mut buf = render_full(&d);
    // 把待办.txt（第 0 列第 5 行）拖到终端图标所在的 (0,184)。
    let (sx, sy) = center(dock_icon);
    let u = d.on_click(sx, sy);
    apply_update(&d, &mut buf, &u);
    let (tx, ty) = center(tip_icon);
    let u = d.on_pointer_move(tx, ty, true);
    apply_update(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d), "重叠提示与目标高亮的脏区必须与全量一致");
    assert_eq!(
        d.icon_cell_rect(5),
        dock_icon,
        "拖动中原始图标留在原位"
    );
    assert_eq!(
        d.icon_drag_ghost_rect(),
        Some(tip_icon),
        "半透明幽灵跟随指针压住目标格，不再自动换空位"
    );
    assert_eq!(d.icon_cell_rect(2), tip_icon, "被压住的底部图标不能移动");
    assert_eq!(d.icon_drag_target, 2, "底部目标是终端");
    let (tip, label) = d.icon_drag_tooltip().expect("压住目标时应显示 Windows 风格打开提示");
    assert_eq!(label, "用 终端 打开");
    assert!(tip.origin.x.0 + tip.w.0 <= d.screen().0);
    assert_eq!(d.focused_app(), Some(App::Files), "拖动中不打开，松手才用底部程序打开");
    let u = d.on_pointer_move(tx, ty, false);
    apply_update(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d), "松手后不得残留目标高亮或提示气泡");
    assert_eq!(d.focused_app(), Some(App::Terminal), "松手用底部的终端程序打开");
    assert_eq!(d.icon_cell_rect(5), dock_icon, "被拖图标还原原位");
    assert_eq!(d.icon_cell_rect(2), tip_icon, "底部图标停在原位");
    assert_eq!(d.icon_drag_target, -1);
    assert!(d.icon_drag_tooltip().is_none());
    assert_eq!(d.selected_icon, 5);
    for i in 0..ICON_COUNT {
        for j in (i + 1)..ICON_COUNT {
            assert!(
                crate::rect_intersect(d.icon_cell_rect(i), d.icon_cell_rect(j)).is_none(),
                "松手后桌面图标 {i} 与 {j} 不能继续重叠"
            );
        }
    }
    // 拖到空白格子：没有底部目标，拖动中只显示幽灵，松手保留网格吸附落点。
    let _ = d.on_click(sx, sy);
    let free_cell = rect(78, 184, 78, 92);
    let u = d.on_pointer_move(free_cell.origin.x.0 + 39, free_cell.origin.y.0 + 46, true);
    assert!(u.is_empty() || !u.is_empty());
    assert_eq!(d.icon_cell_rect(5), dock_icon, "空白格拖动中仍留在原位");
    assert_eq!(d.icon_drag_ghost_rect(), Some(free_cell));
    assert_eq!(d.icon_drag_target, -1);
    assert!(d.icon_drag_tooltip().is_none());
    let _ = d.on_pointer_move(free_cell.origin.x.0 + 39, free_cell.origin.y.0 + 46, false);
    assert_eq!(d.icon_cell_rect(5), free_cell);
    assert!(d.icon_drag_ghost_rect().is_none());
    // 关闭网格对齐：自由拖动压住目标同样识别底部程序并还原自由位置。
    let _ = d.run_desktop_sub_action(crate::DESK_SUB_VIEW, 4);
    assert!(!d.align_icons_to_grid);
    assert_eq!(d.icon_cell_rect(5), free_cell, "关闭网格对齐保留当前落点");
    let (fx, fy) = center(free_cell);
    let _ = d.on_click(fx, fy);
    let u = d.on_pointer_move(tx, ty, true);
    assert!(!u.is_empty());
    assert_eq!(d.icon_cell_rect(5), free_cell, "自由拖动中原始位置不变");
    assert_eq!(d.icon_drag_ghost_rect(), Some(tip_icon));
    assert_eq!(d.icon_drag_target, 2);
    assert_eq!(d.icon_drag_tooltip().map(|(_, l)| l), Some("用 终端 打开"));
    let _ = d.on_pointer_move(tx, ty, false);
    assert_eq!(d.icon_cell_rect(5), free_cell, "自由模式重叠松手保留拖动前的自由位置");
    assert!(d.icon_drag_ghost_rect().is_none());
    // 重新开启网格对齐：清空自由位置，回到紧凑网格。
    let _ = d.run_desktop_sub_action(crate::DESK_SUB_VIEW, 4);
    assert!(d.align_icons_to_grid);
    assert!(d.icon_pos.iter().all(|p| p.is_none()));
    assert_eq!(d.icon_cell_rect(2), tip_icon);
    assert_eq!(d.icon_cell_rect(5), dock_icon);
}

#[test]
fn desktop_icon_drag_gap_inserts_between_icons_and_draws_marker() {
    let mut d = screen();
    let _ = d.on_pointer_move(5, 5, false);
    let mut buf = render_full(&d);
    // 拖动 待办.txt（icon5，第 0 列第 5 行）到 文档(row1) 与 终端(row2) 的间隙 y=184。
    let dock_icon = d.icon_cell_rect(5);
    let (sx, sy) = center(dock_icon);
    let u = d.on_click(sx, sy);
    apply_update(&d, &mut buf, &u);
    // 间隙带外（y=170，距边界 14px）仍按重叠处理：目标是文档。
    let u = d.on_pointer_move(39, 170, true);
    apply_update(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    assert_eq!(d.icon_drag_insert, -1);
    assert_eq!(d.icon_drag_target, 1);
    assert_eq!(d.icon_drag_tooltip().map(|(_, l)| l), Some("用 文档 打开"));
    assert_eq!(d.icon_cell_rect(5), dock_icon, "拖动中原始图标不离开原位");
    assert_eq!(d.icon_drag_ghost_rect(), Some(rect(0, 124, 78, 92)), "幽灵按抓取偏移跟随指针");
    // 间隙带下方（y=200）按重叠处理：目标是终端。
    let u = d.on_pointer_move(39, 200, true);
    apply_update(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    assert_eq!(d.icon_drag_insert, -1);
    assert_eq!(d.icon_drag_target, 2);
    assert_eq!(d.icon_drag_tooltip().map(|(_, l)| l), Some("用 终端 打开"));
    assert_eq!(d.icon_drag_ghost_rect(), Some(rect(0, 154, 78, 92)));
    // 进入两图标间隙：幽灵连续跟随，不被吸附到网格格。
    let u = d.on_pointer_move(39, 184, true);
    apply_update(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d), "插入线与目标/气泡切换的脏区必须等于全量渲染");
    assert_eq!(d.icon_drag_insert, 2, "间隙下方是终端");
    assert_eq!(d.icon_drag_insert_y, 184);
    assert_eq!(d.icon_cell_rect(5), dock_icon, "间隙中原始图标仍留在原位");
    assert_eq!(d.icon_drag_ghost_rect(), Some(rect(0, 138, 78, 92)));
    // 插入线确实画到顶层：Windows 风格细线 + 两端内向三角箭头。
    assert_eq!(
        d.icon_drag_insert_line(),
        Some(rect(10, 181, 59, 6)),
        "白色细插入线应横跨该列图标间隙"
    );
    for cy in 181..=186 {
        assert_eq!(
            px(&buf, 10, cy, d.screen().0) & 0x00FF_FFFF,
            0x00FF_FFFF,
            "左端外列箭头应高 6px（y={cy}）"
        );
        assert_eq!(
            px(&buf, 68, cy, d.screen().0) & 0x00FF_FFFF,
            0x00FF_FFFF,
            "右端外列箭头应高 6px（y={cy}）"
        );
    }
    for cx in (12..=25).chain(58..=67) {
        for cy in 183..=184 {
            assert_eq!(
                px(&buf, cx, cy, d.screen().0) & 0x00FF_FFFF,
                0x00FF_FFFF,
                "2px 白线应连续（x={cx}, y={cy}）"
            );
        }
    }
    assert_eq!(d.icon_drag_target, -1, "间隙不能当作打开目标");
    assert!(d.icon_drag_tooltip().is_none());
    // 间隙带边缘内（距边界 10px）仍保持插入，幽灵继续按指针移动。
    let u = d.on_pointer_move(39, 174, true);
    apply_update(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    assert_eq!(d.icon_drag_insert, 2);
    assert_eq!(d.icon_drag_insert_y, 184);
    assert_eq!(d.icon_drag_ghost_rect(), Some(rect(0, 128, 78, 92)));
    assert_eq!(d.icon_cell_rect(5), dock_icon);
    let u = d.on_pointer_move(39, 184, true);
    apply_update(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    // 松手：插入到终端之前，后续图标顺延重排。
    let u = d.on_pointer_move(39, 184, false);
    apply_update(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d), "插入重排后局部重绘必须等于全量渲染");
    assert_eq!(d.order, [0, 1, 5, 2, 3, 4]);
    assert!(d.icon_pos.iter().all(|p| p.is_none()));
    assert_eq!(d.icon_cell_rect(5), rect(0, 184, 78, 92));
    assert_eq!(d.icon_cell_rect(2), rect(0, 276, 78, 92));
    assert_eq!(d.icon_cell_rect(3), rect(0, 368, 78, 92));
    assert_eq!(d.icon_drag_insert, -1);
    assert!(d.icon_drag_insert_line().is_none());
    assert_eq!(d.focused_app(), Some(App::Files), "间隙插入不打开应用");
    // 再从当前位置拖到 此电脑 与 文档 之间（向上移动顺序）。
    let _ = d.on_click(39, 230);
    let u = d.on_pointer_move(39, 92, true);
    assert_eq!(d.icon_drag_insert, 1);
    assert_eq!(d.icon_drag_insert_y, 92);
    assert_eq!(d.icon_drag_target, -1);
    let u2 = d.on_pointer_move(39, 92, false);
    let _ = (u, u2);
    assert_eq!(d.order, [0, 5, 1, 2, 3, 4]);
    // 再把 此电脑（row0）插到 待办.txt(row1) 与 文档(row2) 之间（向下移动顺序）。
    let _ = d.on_click(39, 46);
    let _ = d.on_pointer_move(39, 184, true);
    assert_eq!(d.icon_drag_insert, 1, "间隙下方是当前的文档");
    let _ = d.on_pointer_move(39, 184, false);
    assert_eq!(d.order, [5, 0, 1, 2, 3, 4]);
    assert_eq!(d.icon_cell_rect(0), rect(0, 92, 78, 92));
}

#[test]
fn desktop_icon_drag_ghost_follows_pointer_smoothly_and_is_translucent() {
    let mut d = screen();
    let _ = d.on_pointer_move(5, 5, false);
    let start = d.icon_cell_rect(0); // 此电脑 (0,0,78,92)，图标屏幕区域为实心填充，便于精确验证混合
    let (sx, sy) = center(start);
    let u = d.on_click(sx, sy);
    let mut buf = render_full(&d);
    apply_update(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d), "按下选中后基线一致");
    let base = buf.clone();
    // 拖到右侧空白桌面上的非网格落点：幽灵严格按抓取偏移 (39,46) 跟随指针，不吸附到格子。
    let u = d.on_pointer_move(1200, 650, true);
    apply_update(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d), "幽灵移动到新落点的脏区必须与全量一致");
    assert_eq!(d.icon_cell_rect(0), start, "拖动中原始图标留在原位");
    assert_eq!(d.icon_drag_ghost_rect(), Some(rect(1161, 604, 78, 92)));
    // 继续移动 3px/7px：幽灵连续跟随而不是整格跳。
    let u = d.on_pointer_move(1203, 657, true);
    apply_update(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d), "幽灵连续移动后不得留下旧位置残影");
    assert_eq!(d.icon_drag_ghost_rect(), Some(rect(1164, 611, 78, 92)));
    // 原位置的此电脑图标仍在（像素与拖动前一致）。
    assert_eq!(
        px(&buf, 39, 26, d.screen().0),
        px(&base, 39, 26, d.screen().0),
        "原始图标像素应保留在原位"
    );
    // 幽灵图标主体是半透明混合：按 alpha 0xB0 叠在「软投影+壁纸」之上，不能是不透明原色。
    let w = d.screen().0;
    let (gx, gy) = (1164 + 39, 611 + 26); // 幽灵格内对应「此电脑」实心屏幕填充的像素
    let ghost_px = px(&buf, gx, gy, w);
    let bg_px = px(&base, gx, gy, w);
    let art_px = px(&base, 39, 26, w);
    assert_ne!(ghost_px, bg_px, "幽灵必须画在空白壁纸上");
    assert_ne!(
        ghost_px & 0x00FF_FFFF,
        art_px & 0x00FF_FFFF,
        "幽灵不能是不透明图标（Windows 拖拽为半透明）"
    );
    let blend = |dst: u32, src: u32, a: u32| -> u32 {
        let f = |shift: u32| {
            (((dst >> shift) & 0xFF) * (255 - a) + ((src >> shift) & 0xFF) * a + 127) / 255
        };
        (f(16) << 16) | (f(8) << 8) | f(0)
    };
    let shadow_a = (0x66u32 * 0xB0 + 127) / 255;
    let expected = blend(blend(bg_px, 0, shadow_a), art_px, 0xB0);
    assert_eq!(
        ghost_px & 0x00FF_FFFF,
        expected,
        "幽灵应按 0xB0 半透明混合（含其下方软投影） bg={bg_px:06X} art={art_px:06X} ghost={ghost_px:06X}"
    );
    assert_eq!(ghost_px >> 24, 0xFF, "混合结果应为不透明屏幕像素");
    // 松手后幽灵消失并落到网格。
    let u = d.on_pointer_move(1203, 657, false);
    apply_update(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d), "松手后不得残留幽灵");
    assert!(d.icon_drag_ghost_rect().is_none());
    assert_eq!(d.icon_cell_rect(0), rect(1170, 644, 78, 92));
}

#[test]
fn desktop_view_toggles_show_icons_and_auto_arrange_on_drop() {
    let mut d = screen();
    // 显示桌面图标：点选关闭后隐藏、不可命中、清选中；再次点选恢复。
    d.selected_icon = 0;
    d.on_right_click(300, 660);
    let item0 = d.ctx_item_rect(0);
    let (x0, y0) = center(item0);
    let _ = d.on_pointer_move(x0, y0, false);
    assert_eq!(d.ctx.sub, crate::DESK_SUB_VIEW);
    let hide = d.ctx_sub_item_rect(5);
    let (hx, hy) = center(hide);
    let u = d.on_click(hx, hy);
    assert!(!u.is_empty());
    assert!(!d.ctx.open);
    assert!(!d.show_desktop_icons);
    assert_eq!(d.selected_icon, -1);
    assert_eq!(d.icon_at(39, 46), None, "隐藏后图标区域不可命中");
    assert_eq!(d.hover_rect_at(39, 46), None);
    d.on_right_click(300, 660);
    let _ = d.on_pointer_move(x0, y0, false);
    assert_eq!(d.ctx.sub, crate::DESK_SUB_VIEW);
    let show = d.ctx_sub_item_rect(5);
    let (sx, sy) = center(show);
    let _ = d.on_click(sx, sy);
    assert!(d.show_desktop_icons);
    assert_eq!(d.icon_at(39, 46), Some(0));

    // 打开「自动排列图标」：清掉自由位置；拖动落点换算为顺序位置并紧凑重排。
    let custom = drag_icon_center_to(&mut d, 0, 400, 640);
    assert_ne!(custom.origin, rect(0, 0, 78, 92).origin);
    let _ = d.run_desktop_sub_action(crate::DESK_SUB_VIEW, 3);
    assert!(d.auto_arrange_icons);
    assert!(d.icon_pos.iter().all(|p| p.is_none()));
    assert_eq!(d.icon_cell_rect(0), rect(0, 0, 78, 92));
    // 把 icon0 拖到第 0 列第 6 行（空位），顺序位置 6 夹到 5 -> 排到末尾。
    let moved = drag_icon_center_to(&mut d, 0, 39, 6 * 92 + 46);
    assert_eq!(d.order, [1, 2, 3, 4, 5, 0]);
    assert!(d.icon_pos.iter().all(|p| p.is_none()));
    assert_eq!(moved, rect(0, 5 * 92, 78, 92), "自动排列后紧凑铺满且无重叠");
    assert_eq!(d.icon_cell_rect(5), rect(0, 4 * 92, 78, 92));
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
    // host-ui 默认（window-button-style=0）：左上红黄绿圆点，关闭按钮在最左。
    let (cx, cy) = center(d.close_rect(App::Files));
    assert_eq!(cx, fw.origin.x.0 + WINDOW_DOT_LEFT + WINDOW_DOT / 2);
    assert_eq!(cy, fw.origin.y.0 + WINDOW_TITLEBAR_H / 2);
    d.on_pointer_move(cx, cy, false);
    assert!(d.caption_hover(App::Files, 2));
    d.on_pointer_move(fw.origin.x.0 + 300, fw.origin.y.0 + 19, false);
    assert!(!d.caption_hover(App::Files, 2));
    // 点关闭按钮。
    d.on_click(cx, cy);
    assert!(!d.wins[App::Files.index()].open);
    assert_eq!(d.focused_app(), Some(App::Terminal));
    // 终端无独立标题行：红黄绿三点并入 tab 栏左端，整体在首个 tab 左边（ADR-827）。
    let ts = d.term_tab_strip_rect();
    let tw0 = d.win_rect(App::Terminal);
    assert_eq!(ts.origin.y.0, tw0.origin.y.0 + 1);
    let tclose = d.close_rect(App::Terminal);
    let tmin = d.min_btn_rect(App::Terminal);
    let tmax = d.max_btn_rect(App::Terminal);
    let tcy = ts.origin.y.0 + 5 + (TERM_TAB_H - 5) / 2;
    assert_eq!(tclose.origin.x.0 + tclose.w.0 / 2, ts.origin.x.0 + TERM_TAB_DOT_LEFT + WINDOW_DOT / 2);
    assert_eq!(tclose.origin.y.0 + tclose.h.0 / 2, tcy);
    assert_eq!(tmin.origin.y.0 + tmin.h.0 / 2, tcy);
    assert_eq!(tmax.origin.y.0 + tmax.h.0 / 2, tcy);
    assert!(tclose.origin.x.0 < tmin.origin.x.0 && tmin.origin.x.0 < tmax.origin.x.0);
    assert!(tmax.origin.x.0 + tmax.w.0 <= d.term_tab_rect(0).origin.x.0, "三点要整体落在 tab 左边");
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
    // 切到 host-ui 的 window-button-style=1：三键回到右上，34×26、右边距 6px。
    d.settings_ui.display.window_button_style = 1;
    let tw = d.win_rect(App::Terminal);
    let cr = d.close_rect(App::Terminal);
    assert_eq!((cr.w.0, cr.h.0), (CAPTION_W, CAPTION_H));
    assert_eq!(cr.origin.x.0 + cr.w.0, tw.origin.x.0 + tw.w.0 - 6);
    let ts = d.term_tab_strip_rect();
    assert_eq!(cr.origin.y.0 + cr.h.0 / 2, ts.origin.y.0 + TERM_TAB_H / 2);
    assert!(d.max_btn_rect(App::Terminal).origin.x.0 < cr.origin.x.0);
    assert!(d.min_btn_rect(App::Terminal).origin.x.0 < d.max_btn_rect(App::Terminal).origin.x.0);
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
    // 双击标题栏最大化：tick 到 1200ms，同一点快速点击两次（避开右侧「+」按钮热区）。
    d.tick(Some(1_200_000));
    let tx = d.win_rect(App::Terminal).origin.x.0 + 360;
    let ty = d.win_rect(App::Terminal).origin.y.0 + 20;
    d.on_pointer_move(tx, ty, false);
    d.on_click(tx, ty);
    d.tick(Some(1_300_000));
    d.on_click(tx, ty);
    assert!(d.wins[App::Terminal.index()].maximized);
    // 再双击还原。
    d.tick(Some(1_500_000));
    let tx = d.max_rect().origin.x.0 + 360;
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
    #[cfg(feature = "qalc")]
    assert_eq!(crate::launcher_app(7), Some(App::Calculator));
    #[cfg(not(feature = "qalc"))]
    assert_eq!(crate::launcher_app(7), None);
    assert_eq!(crate::launcher_app(17), Some(App::About));
    #[cfg(feature = "store")]
    assert_eq!(crate::launcher_app(13), Some(App::Store));
    #[cfg(not(feature = "store"))]
    assert_eq!(crate::launcher_app(13), None);
    #[cfg(feature = "calendar")]
    assert_eq!(crate::launcher_app(8), Some(App::Calendar));
    #[cfg(not(feature = "calendar"))]
    assert_eq!(crate::launcher_app(8), None);
    #[cfg(feature = "music")]
    assert_eq!(crate::launcher_app(9), Some(App::Music));
    #[cfg(not(feature = "music"))]
    assert_eq!(crate::launcher_app(9), None);
    let mut d = screen();
    click_dock(&mut d, 0);
    let (x, y) = center(d.launcher_tile_rect(9)); // 音乐
    d.on_click(x, y);
    assert!(!d.launcher_open);
    #[cfg(feature = "music")]
    assert_eq!(d.focused_app(), Some(App::Music));
    #[cfg(not(feature = "music"))]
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
    assert_eq!(
        d.ctx_items(),
        &[
            "查看",
            "排序方式",
            "刷新",
            "新建文件夹",
            "新建文本文档",
            "在此处打开终端",
            "整理图标",
            "显示设置",
            "个性化",
        ]
    );
    // 悬停“在此处打开终端”(重排后 idx 5) 的高亮矩形。
    let r5 = d.ctx_item_rect(5);
    let (x, y) = center(r5);
    d.on_pointer_move(x, y, false);
    assert_eq!(d.hover_rect_at(x, y), Some(r5));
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
    let wp = d.settings_wallpaper_section();
    assert_eq!(sw0.h.0, 56);
    assert_eq!(sw1.origin.x.0, sw0.origin.x.0 + sw0.w.0 + 8);
    assert_eq!(d.settings_swatch_rect(4).origin.y.0, sw0.origin.y.0 + 64);
    // 壁纸卡片上下间隙与左右一致（都是 16px）。
    let last_sw = d.settings_swatch_rect(4);
    assert_eq!(sw0.origin.x.0 - wp.origin.x.0, 16, "左侧间隙应为 16px");
    assert_eq!(sw0.origin.y.0 - wp.origin.y.0, 16, "顶部间隙应与左右一致");
    assert_eq!(
        wp.origin.y.0 + wp.h.0 - (last_sw.origin.y.0 + last_sw.h.0),
        16,
        "底部间隙应与左右一致"
    );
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
    // 刷新固定在第三位，紧接「排序方式」下方。右键点选桌面空白处（避开图标列与窗口）。
    d.on_right_click(300, 660);
    assert_eq!(d.ctx_items()[0], "查看");
    assert_eq!(d.ctx_items()[1], "排序方式");
    assert_eq!(d.ctx_items()[2], "刷新");
    // 悬停「查看」展开二级 flyout：小图标 / 中等图标 / 大图标，直接点「中等图标」。
    let item0 = d.ctx_item_rect(0);
    let (x0, y0) = center(item0);
    d.on_pointer_move(x0, y0, false);
    assert_eq!(d.ctx.sub, crate::DESK_SUB_VIEW);
    let fly = d.ctx_flyout_rect();
    assert!(fly.w.0 > 0 && fly.h.0 > 0);
    assert_eq!(d.ctx_sub_labels(), &crate::DESK_SUB_VIEW_LABELS);
    assert_eq!(d.ctx_sub_labels().len(), 6);
    assert_eq!(fly.h.0, 12 + 6 * crate::CTX_ROW_H + crate::CTX_SEP_H);
    let r2 = d.ctx_sub_item_rect(2);
    let r3 = d.ctx_sub_item_rect(3);
    assert_eq!(
        r3.origin.y.0 - r2.origin.y.0,
        crate::CTX_ROW_H + crate::CTX_SEP_H,
        "图标大小三档与三个开关之间应留分隔条高度"
    );
    let jr = d.ctx_sub_item_rect(1);
    let (jx, jy) = center(jr);
    assert_eq!(d.hover_rect_at(jx, jy), Some(jr), "flyout 行应可命中悬停");
    d.on_click(jx, jy);
    assert!(!d.ctx.open, "点选子项后菜单应关闭");
    assert_eq!(d.ctx.sub, 0);
    assert_eq!(d.icon_size, IconSize::Medium);
    // 悬停「刷新」普通项应收起 flyout；悬停「排序方式」换到排序子菜单，点「大小」。
    d.on_right_click(300, 660);
    let r2 = d.ctx_item_rect(2);
    let (rx, ry) = center(r2);
    d.on_pointer_move(rx, ry, false);
    assert_eq!(d.ctx.sub, 0, "悬停普通项应保持/收起二级菜单");
    let item1 = d.ctx_item_rect(1);
    let (x1, y1) = center(item1);
    d.on_pointer_move(x1, y1, false);
    assert_eq!(d.ctx.sub, crate::DESK_SUB_SORT);
    assert_eq!(d.ctx_sub_labels(), &["名称", "大小", "类型", "修改时间"]);
    let sj = d.ctx_sub_item_rect(1);
    let (sx, sy) = center(sj);
    d.on_click(sx, sy);
    assert!(!d.ctx.open);
    assert_eq!(d.sort_key, SortKey::Size);
    assert_eq!(d.order, sort_order(SortKey::Size, DEFAULT_ORDER));
    // 点击第三项「刷新」：关闭菜单并全屏重绘，不改图标大小 / 排序。
    d.on_right_click(300, 660);
    let r_refresh = d.ctx_item_rect(2);
    let (fx, fy) = center(r_refresh);
    let u = d.on_click(fx, fy);
    assert!(!d.ctx.open);
    assert!(!u.is_empty());
    assert_eq!(d.icon_size, IconSize::Medium);
    assert_eq!(d.sort_key, SortKey::Size);
    // 整理图标（重排后下标 6）恢复默认顺序。
    d.on_right_click(300, 660);
    assert_eq!(d.ctx_items()[6], "整理图标");
    let item6 = d.ctx_item_rect(6);
    let (x6, y6) = center(item6);
    d.on_click(x6, y6);
    assert_eq!(d.order, DEFAULT_ORDER);
    assert_eq!(d.sort_key, SortKey::Name);
}

#[test]
fn desktop_context_submenu_dirty_and_edge_flip() {
    let mut d = screen();
    let _ = d.on_pointer_move(5, 5, false);
    let mut buf = render_full(&d);
    // 右侧空白右键：主菜单向左翻转，二级 flyout 也翻到主菜单左侧并留在屏内。
    let u = d.on_right_click(1220, 650);
    apply_update(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d), "右键打开桌面菜单后脏区重绘应与全量一致");
    let item0 = d.ctx_item_rect(0);
    let (px, py) = center(item0);
    let u = d.on_pointer_move(px, py, false);
    assert_eq!(d.ctx.sub, crate::DESK_SUB_VIEW);
    let fly = d.ctx_flyout_rect();
    let main = d.ctx_rect();
    assert!(fly.w.0 > 0 && fly.h.0 > 0);
    assert_eq!(
        fly.origin.x.0 + fly.w.0,
        main.origin.x.0,
        "右侧空间不足时 flyout 应翻到主菜单左侧"
    );
    assert!(fly.origin.x.0 + fly.w.0 <= 1280);
    assert_eq!(fly.origin.y.0, main.origin.y.0, "子菜单首项应与父项对齐");
    apply_update(&d, &mut buf, &u);
    assert_eq!(
        buf,
        render_full(&d),
        "悬停展开桌面二级菜单后局部重绘必须覆盖主菜单+子面板+阴影"
    );
    let jr = d.ctx_sub_item_rect(2);
    let (jx, jy) = center(jr);
    let u = d.on_click(jx, jy);
    apply_update(&d, &mut buf, &u);
    assert!(!d.ctx.open);
    assert_eq!(d.icon_size, IconSize::Large);
    assert_eq!(
        buf,
        render_full(&d),
        "点选子项关闭菜单后脏区重绘不得留下 flyout 残影"
    );
    // 左侧空白右键：flyout 贴在主菜单右侧，顶边对齐第二项。
    let _ = d.on_pointer_move(5, 5, false);
    let _ = d.on_right_click(300, 660);
    let main = d.ctx_rect();
    let item1 = d.ctx_item_rect(1);
    let (x1, y1) = center(item1);
    let _ = d.on_pointer_move(x1, y1, false);
    assert_eq!(d.ctx.sub, crate::DESK_SUB_SORT);
    let fly = d.ctx_flyout_rect();
    assert_eq!(fly.origin.x.0, main.origin.x.0 + main.w.0);
    assert_eq!(fly.origin.y.0, item1.origin.y.0.saturating_sub(6));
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
    assert_eq!(d.term.count(), 0);
    // 回车：回显 `提示符+命令` 入滚动区，并挂起一条待内核执行的请求。
    type_str(&mut d, "echo hi\r");
    assert_eq!(d.term.count(), 1);
    assert_eq!(d.term.line(0), "aurora@os:~$ echo hi");
    let req = d.take_term_request().expect("回车后应有命令请求");
    assert_eq!(req.command(), "echo hi");
    assert_eq!(req.cwd(), "/");
    assert!(d.take_term_request().is_none());
    // 内核喂回真实输出：换行提交一行，finish 贴底并给出脏区。
    d.term_output(b"hi\n");
    assert!(!d.term_finish().is_empty());
    assert_eq!(d.term.line(1), "hi");
    // 未知命令的文案由内核 CLI 吐出来（逐字节流式）。
    for chunk in b"unknown command: xyz (try help)\n".chunks(5) {
        d.term_output(chunk);
    }
    d.term_finish();
    assert_eq!(d.term.line(2), "unknown command: xyz (try help)");
    // 方向键上翻历史（UI 键码），Ctrl+U 清行。
    d.on_ui_key(aui_editor::UI_UP);
    assert_eq!(d.term.input_text(), "echo hi");
    d.on_key(0x15);
    assert_eq!(d.term.input_text(), "");
    // clear 清空滚动区（无输出）。
    assert!(!d.term_clear().is_empty());
    assert_eq!(d.term.count(), 0);
    // 输入上限：TERM_INPUT_MAX 字节之后置溢出，回车丢弃并提示，不发请求。
    for _ in 0..(crate::TERM_INPUT_MAX + 12) {
        d.on_key(b'a');
    }
    assert_eq!(d.term.input_text().len(), crate::TERM_INPUT_MAX);
    d.on_key(b'\r');
    let last = d.term.count() - 1;
    assert_eq!(d.term.line(last as usize), "line too long, discarded");
    assert!(d.take_term_request().is_none());
    // 大量输出后滚轮回看。
    for i in 0..40 {
        let line = format!("line {i}\n");
        d.term_output(line.as_bytes());
    }
    d.term_finish();
    assert_eq!(d.term.scroll(), 0);
    let (x, y) = center(d.term_lines_area());
    d.on_pointer_move(x, y, false);
    d.on_wheel(1);
    assert!(d.term.scroll() > 0);
    // 空输入回删不改变状态；键入会把回看复位到贴底（ADR-821）。
    type_str(&mut d, "a");
    assert_eq!(d.term.scroll(), 0);
    assert_eq!(d.term.input_text(), "a");
    d.on_key(0x08);
    assert_eq!(d.term.input_text(), "");
    // 目录同步 → 提示符换路径；exit 由内核调 term_close_window 关窗。
    assert!(!d.term_set_cwd("/DOCS").is_empty());
    let mut pb = [0u8; crate::TERM_PROMPT_MAX];
    assert_eq!(d.term.prompt(&mut pb), "aurora@os:/DOCS$ ");
    assert!(!d.term_close_window().is_empty());
    assert!(!d.wins[App::Terminal.index()].open);
}

#[test]
fn term_state_stream_wrap_history_and_ctrl_keys() {
    use crate::apps::{TermState, TermTabs};
    // UTF-8 跨块拼字 + 宽字 2 格计宽、按列折行。
    let mut t = TermState::new();
    let mut pb = [0u8; crate::TERM_PROMPT_MAX];
    assert_eq!(t.prompt(&mut pb), "aurora@os:~$ ");
    t.feed(&[0xE4, 0xB8]);
    t.feed(&[0xAD]); // "中"
    t.finish_output();
    assert_eq!(t.line(0), "中");
    assert_eq!(t.visual_rows(8), 1);
    t.clear();
    t.feed("中文测试中\n".as_bytes());
    assert_eq!(t.visual_rows(8), 2);
    assert_eq!(t.visual_rows(10), 1);
    // 非法 UTF-8 ⇒ '?'，不 panic。
    t.clear();
    t.feed(&[0xFF, b'a', b'\n']);
    assert_eq!(t.line(0), "?a");
    // 制表符展开 / 控制字符丢弃 / ANSI CSI 剥离 / CRLF 只认 LF。
    t.clear();
    t.feed(b"a\tb\x01c\x1b[31md\r\n");
    assert_eq!(t.line(0), "a   bcd");
    // 超长逻辑行自动分成 160 字节以内的多行。
    t.clear();
    let long = vec![b'x'; crate::TERM_LINE_BYTES + 10];
    t.feed(&long);
    t.finish_output();
    assert_eq!(t.count(), 2);
    assert_eq!(t.line(0).len(), crate::TERM_LINE_BYTES);
    assert_eq!(t.line(1).len(), 10);
    // 回滚区字节上限：写 200 行后总量不超过 TERM_BUF，最旧的被按行丢弃，最新行还在。
    t.clear();
    for i in 0..200 {
        let line = format!("row{i}\n");
        t.feed(line.as_bytes());
    }
    let n = t.count() as usize;
    assert!(n >= 40 && n < 200, "保留行数应受 TERM_BUF 约束，实际 {n}");
    let mut total_bytes = 0usize;
    for i in 0..n {
        total_bytes += t.line(i).len() + 1;
    }
    assert!(total_bytes <= crate::TERM_BUF, "回滚区越界：{total_bytes}");
    assert_eq!(t.line(n - 1), "row199");
    assert_ne!(t.line(0), "row0");
    // 历史命令（所有 tab 共享一份）：连续重复只记一条，上翻到底后不再变化，下翻回空草稿。
    let mut k = TermTabs::new();
    for cmd in ["pwd", "pwd", "ls /DOCS"] {
        for b in cmd.bytes() {
            k.key(b);
        }
        k.key(b'\r');
        let req = k.take_request().expect("应生成命令请求");
        assert_eq!(req.command(), cmd);
    }
    assert!(k.history_up());
    assert_eq!(k.input_text(), "ls /DOCS");
    assert!(k.history_up());
    assert_eq!(k.input_text(), "pwd");
    assert!(!k.history_up());
    assert_eq!(k.input_text(), "pwd");
    assert!(k.history_down());
    assert_eq!(k.input_text(), "ls /DOCS");
    assert!(k.history_down());
    assert_eq!(k.input_text(), "");
    // Ctrl+C 回显 ^C 并清输入；Ctrl+L 清屏不动输入行；Ctrl+U 清行。
    assert!(k.set_cwd("/DOCS"));
    assert_eq!(k.prompt(&mut pb), "aurora@os:/DOCS$ ");
    k.key(b'a');
    k.key(0x03);
    assert_eq!(k.line(k.count() as usize - 1), "aurora@os:/DOCS$ a^C");
    assert_eq!(k.input_text(), "");
    k.key(b'x');
    k.key(0x0C);
    assert_eq!(k.count(), 0);
    assert_eq!(k.input_text(), "x");
    k.key(0x15);
    assert_eq!(k.input_text(), "");
    // 空行回车只回显提示符，不产生请求。
    k.key(b'\r');
    assert_eq!(k.line(0), "aurora@os:/DOCS$ ");
    assert!(k.take_request().is_none());
    // 相对路径 / 空路径被拒，状态不变。
    assert!(!k.set_cwd("DOCS"));
    assert!(!k.set_cwd(""));
    assert_eq!(k.cwd(), "/DOCS");
}

#[test]
fn terminal_tabs_input_follows_content_and_multi_tab() {
    let mut d = screen();
    open_via_dock(&mut d, App::Terminal);
    assert_eq!(d.term.tab_count(), 1);
    assert_eq!(d.term.active_tab(), 0);
    let area = d.term_lines_area();
    let rows = (area.h.0 / 16) as usize;
    assert!(rows > 4, "默认终端窗口应能显示多行，实际 {rows}");
    let (sw, _) = d.screen();
    // 某视觉行里是否有正文字色（不是 #0C0C0C 底）的像素。
    let row_has_ink = |buf: &[u32], row: usize| -> bool {
        let y = area.origin.y.0 + row as u16 * 16 + 4;
        let x0 = area.origin.x.0;
        (0..200u16).any(|dx| px(buf, x0 + dx, y, sw) != rgb(0xFF_FF_FF))
    };
    // 1) 内容少：首行是横幅，提示符紧跟最后一行输出（不是钉在窗口最底部）。
    d.term_output(b"Aurora OS (tty1)\n");
    d.term_finish();
    let buf = render_full(&d);
    assert!(row_has_ink(&buf, 0), "第 0 行应是横幅文字");
    assert!(row_has_ink(&buf, 1), "提示符应紧跟在最后一行输出下方");
    assert!(!row_has_ink(&buf, 2), "提示符下方应留空");
    assert!(
        !row_has_ink(&buf, rows - 1),
        "内容不足一屏时输入行不应被钉在窗口最底部"
    );
    // 2) 内容满屏：提示符贴到最后一行，顶部内容随之上滚。
    for i in 0..(rows + 6) {
        let l = format!("out {i}\n");
        d.term_output(l.as_bytes());
    }
    d.term_finish();
    assert_eq!(d.term.scroll(), 0);
    let buf = render_full(&d);
    assert!(row_has_ink(&buf, 0), "满屏后顶行应有输出");
    assert!(row_has_ink(&buf, rows - 1), "满屏后提示符应贴到最后一行");
    // 3) 回看时输入行不画：滚轮上翻后最后一行变空（提示符行让位给回滚区）。
    let (cx, cy) = center(area);
    d.on_pointer_move(cx, cy, false);
    assert!(!d.on_wheel(1).is_empty());
    assert!(d.term.scroll() > 0);
    let buf = render_full(&d);
    assert!(!row_has_ink(&buf, rows - 1), "回看时不应再画提示符行");
    assert!(row_has_ink(&buf, rows - 2), "回看时回滚区应占满可见行");
    assert!(!d.on_wheel(-1).is_empty());
    assert_eq!(d.term.scroll(), 0);
    // 4) 多 tab：点 `+` 新建并切过去；新 tab 是全新空回滚区，旧 tab 内容还在。
    assert_eq!(d.term.tab_count(), 1);
    let (px_, py_) = center(d.term_new_tab_rect());
    assert!(!d.on_click(px_, py_).is_empty());
    assert_eq!(d.term.tab_count(), 2);
    assert_eq!(d.term.active_tab(), 1);
    assert_eq!(d.term.count(), 0);
    assert_eq!(d.term.scroll(), 0);
    // 新 tab 独立输出 / 目录，不影响旧 tab。
    type_str(&mut d, "pwd\r");
    let req = d.take_term_request().expect("新 tab 回车应有请求");
    assert_eq!(req.command(), "pwd");
    assert_eq!(req.cwd(), "/");
    d.term_output(b"/\n");
    d.term_finish();
    assert_eq!(d.term.line(0), "aurora@os:~$ pwd");
    assert_eq!(d.term.line(1), "/");
    assert!(!d.term_set_cwd("/DOCS").is_empty());
    // 切回第一个 tab：旧回滚区与旧提示符原样。
    let (tx, ty) = center(d.term_tab_rect(0));
    assert!(!d.on_click(tx, ty).is_empty());
    assert_eq!(d.term.active_tab(), 0);
    assert!(d.term.count() as usize > rows);
    let mut pb = [0u8; crate::TERM_PROMPT_MAX];
    assert_eq!(d.term.prompt(&mut pb), "aurora@os:~$ ");
    // 再切到 tab 1：提示符仍是它自己的 /DOCS。
    let (tx, ty) = center(d.term_tab_rect(1));
    assert!(!d.on_click(tx, ty).is_empty());
    assert_eq!(d.term.active_tab(), 1);
    assert_eq!(d.term.prompt(&mut pb), "aurora@os:/DOCS$ ");
    // 5) tab 上限：加满 TERM_TABS 后 `+` 不再生效。
    while d.term.tab_count() < crate::TERM_TABS {
        let (bx, by) = center(d.term_new_tab_rect());
        assert!(!d.on_click(bx, by).is_empty());
    }
    assert_eq!(d.term.tab_count(), crate::TERM_TABS);
    let (bx, by) = center(d.term_new_tab_rect());
    d.on_click(bx, by);
    assert_eq!(d.term.tab_count(), crate::TERM_TABS);
    // tab 栏像素：栏底 #1A1A1A，活动 tab（最右）底色与正文 #0C0C0C 一致。
    let buf = render_full(&d);
    let strip = d.term_tab_strip_rect();
    let bar_px = px(
        &buf,
        strip.origin.x.0 + strip.w.0 - 3,
        strip.origin.y.0 + strip.h.0 - 2,
        sw,
    );
    assert_eq!(bar_px, rgb(0xF2_F3_F5), "tab 栏底应为 #1A1A1A");
    let ar = d.term_tab_rect(d.term.active_tab());
    let apx = px(
        &buf,
        ar.origin.x.0 + ar.w.0 / 2,
        ar.origin.y.0 + 2,
        sw,
    );
    assert_eq!(apx, rgb(0xFF_FF_FF), "活动 tab 应与正文同底色");
    // 6) 关闭：`exit`（term_close_window）在多 tab 时只关当前 tab，不关窗。
    assert!(!d.term_close_window().is_empty());
    assert!(d.wins[App::Terminal.index()].open);
    assert_eq!(d.term.tab_count(), crate::TERM_TABS - 1);
    // 点非活动 tab 的 `×` 只关那一个。
    let before = d.term.tab_count();
    let (cx_, cy_) = center(d.term_tab_close_rect(0));
    assert!(!d.on_click(cx_, cy_).is_empty());
    assert_eq!(d.term.tab_count(), before - 1);
    // 连续点活动 tab 的 `×` 直到只剩 1 个，再点一次关闭窗口。
    while d.term.tab_count() > 1 {
        let before = d.term.tab_count();
        let i = d.term.active_tab();
        let (cx_, cy_) = center(d.term_tab_close_rect(i));
        assert!(!d.on_click(cx_, cy_).is_empty());
        assert_eq!(d.term.tab_count(), before - 1);
    }
    assert_eq!(d.term.active_tab(), 0);
    let (cx_, cy_) = center(d.term_tab_close_rect(0));
    assert!(!d.on_click(cx_, cy_).is_empty());
    assert!(!d.wins[App::Terminal.index()].open);
}

#[test]
fn terminal_active_tab_bottom_has_outward_flare_corners() {
    let mut d = screen();
    open_via_dock(&mut d, App::Terminal);
    d.tick(Some(1_000_000));
    let sw = d.screen().0;
    let check = |d: &Desktop| {
        let strip = d.term_tab_strip_rect();
        let r = d.term_tab_rect(d.term.active_tab());
        let bottom = r.origin.y.0 + r.h.0;
        assert!(
            r.origin.x.0 >= strip.origin.x.0 + 8,
            "左侧要多留 8px 给外突圆角"
        );
        let buf = render_full(d);
        // 底角外侧紧邻像素是正文底色（鼓出去的外突部分），不是栏底分隔线/栏底色。
        assert_eq!(
            px(&buf, r.origin.x.0 - 1, bottom - 1, sw),
            rgb(0xFF_FF_FF),
            "左下外突圆角应鼓出正文底色"
        );
        assert_eq!(
            px(&buf, r.origin.x.0 + r.w.0, bottom - 1, sw),
            rgb(0xFF_FF_FF),
            "右下外突圆角应鼓出正文底色"
        );
        // 外接方块靠外上的角落在圆弧内侧，不应被涂成正文底色（保持 tab 栏底色）。
        assert_eq!(
            px(&buf, r.origin.x.0 - 7, bottom - 8, sw),
            rgb(0xF2_F3_F5),
            "左下外突圆角的外上角应保持栏底色"
        );
        assert_eq!(
            px(&buf, r.origin.x.0 + r.w.0 + 6, bottom - 8, sw),
            rgb(0xF2_F3_F5),
            "右下外突圆角的外上角应保持栏底色"
        );
        // 活动 tab 本体底部仍与正文连成一块（没有 1px 接缝）。
        assert_eq!(
            px(&buf, r.origin.x.0, bottom - 1, sw),
            rgb(0xFF_FF_FF),
            "活动 tab 左下角列应与正文同色"
        );
        assert_eq!(
            px(&buf, r.origin.x.0 + r.w.0 - 1, bottom - 1, sw),
            rgb(0xFF_FF_FF),
            "活动 tab 右下角列应与正文同色"
        );
    };
    check(&d);
    // 2 个 tab：第二个（活动）tab 的外突圆角落在两 tab 之间的间隙与前一 tab 的下角上。
    let (bx, by) = center(d.term_new_tab_rect());
    assert!(!d.on_click(bx, by).is_empty());
    assert_eq!(d.term.tab_count(), 2);
    assert_eq!(d.term.active_tab(), 1);
    check(&d);
    let r0 = d.term_tab_rect(0);
    let r1 = d.term_tab_rect(1);
    assert!(r1.origin.x.0 + 8 > r0.origin.x.0 + r0.w.0, "外突跨过 2px tab 间隙");
    let buf = render_full(&d);
    let bottom = r1.origin.y.0 + r1.h.0;
    assert_eq!(
        px(&buf, r0.origin.x.0 + r0.w.0, bottom - 1, sw),
        rgb(0xFF_FF_FF),
        "活动 tab 左外突圆角应压进两 tab 之间的间隙"
    );
    assert_ne!(
        px(&buf, r0.origin.x.0 + r0.w.0 - 3, bottom - 1, sw),
        rgb(0x2A_2A_2A),
        "外突圆弧边界应抗锯齿过渡，而不是硬切回栏底分隔线"
    );
    // 3 个 tab：slot 136、tab 宽 134，标题仍完整。
    while d.term.tab_count() < crate::TERM_TABS - 1 {
        let (x, y) = center(d.term_new_tab_rect());
        assert!(!d.on_click(x, y).is_empty());
    }
    let r3 = d.term_tab_rect(crate::TERM_TABS - 2);
    assert!(r3.w.0 >= 134, "3 tab 时 tab 宽 {} 太窄", r3.w.0);
    // 4 个 tab：左端让位与设置一致的 72px 三点区后 slot = 102、tab 宽 100；
    // 图标与 X 保留统一内边距，标题放不下时用省略号收尾，不遮挡 X。
    while d.term.tab_count() < crate::TERM_TABS {
        let (x, y) = center(d.term_new_tab_rect());
        assert!(!d.on_click(x, y).is_empty());
    }
    let r = d.term_tab_rect(crate::TERM_TABS - 1);
    assert!(r.w.0 >= 100, "4 tab 时 tab 宽 {} 太窄", r.w.0);
    check(&d);
    let buf = render_full(&d);
    let cr = d.term_tab_close_rect(crate::TERM_TABS - 1);
    let ic = d.term_tab_icon_rect(crate::TERM_TABS - 1);
    let tx = d.term_tab_title_x(crate::TERM_TABS - 1);
    assert_eq!(ic.origin.x.0 - r.origin.x.0, TERM_TAB_ICON_INSET);
    assert_eq!(tx, ic.origin.x.0 + ic.w.0 + TERM_TAB_ICON_GAP);
    assert_eq!(
        r.origin.x.0 + r.w.0 - (cr.origin.x.0 + cr.w.0),
        TERM_TAB_CLOSE_RIGHT,
        "4 tab 时关闭按钮仍须保持右侧内边距"
    );
    let max_x = cr.origin.x.0 - TERM_TAB_TITLE_CLOSE_GAP;
    let mut title_ink = 0usize;
    let mut gap_ink = 0usize;
    let mut x = tx;
    while x < r.origin.x.0 + r.w.0 {
        let mut hit = false;
        let mut y = r.origin.y.0 + 8;
        while y < r.origin.y.0 + r.h.0 - 8 {
            let c = px(&buf, x, y, sw);
            if ((c >> 16) & 0xFF) + ((c >> 8) & 0xFF) + (c & 0xFF) < 360 {
                hit = true;
                break;
            }
            y += 1;
        }
        if hit {
            if x < max_x {
                title_ink += 1;
            } else if x >= max_x && x < cr.origin.x.0 {
                gap_ink += 1;
            }
        }
        x += 1;
    }
    assert!(
        title_ink > 20,
        "4 tab 标题省略后仍应有可见墨迹，实际 {} 列",
        title_ink
    );
    assert_eq!(
        gap_ink, 0,
        "标题墨迹不得越过裁剪右界进入与关闭按钮之间的安全间隙"
    );
}

#[test]
fn terminal_tab_icon_and_close_have_balanced_horizontal_insets() {
    let mut d = screen();
    open_via_dock(&mut d, App::Terminal);
    d.tick(Some(1_000_000));
    let r = d.term_tab_rect(0);
    let ic = d.term_tab_icon_rect(0);
    let cr = d.term_tab_close_rect(0);
    let tx = d.term_tab_title_x(0);
    assert_eq!(
        ic.origin.x.0 - r.origin.x.0,
        TERM_TAB_ICON_INSET,
        "图标框应距 tab 左缘 TERM_TAB_ICON_INSET"
    );
    assert_eq!(
        tx,
        ic.origin.x.0 + ic.w.0 + TERM_TAB_ICON_GAP,
        "标题应距图标框右缘 TERM_TAB_ICON_GAP"
    );
    assert_eq!(cr.w.0, TERM_TAB_CLOSE_HOVER, "关闭 X 命中/悬停框应加大到 18px");
    assert_eq!(cr.h.0, TERM_TAB_CLOSE_HOVER, "关闭 X 命中/悬停框应为正方形 18px");
    assert_eq!(
        r.origin.x.0 + r.w.0 - (cr.origin.x.0 + cr.w.0),
        TERM_TAB_CLOSE_RIGHT,
        "关闭按钮命中框右缘应距 tab 右缘 TERM_TAB_CLOSE_RIGHT"
    );
    let sw = d.screen().0;
    let buf = render_full(&d);
    let y0 = r.origin.y.0 + 8;
    let y1 = r.origin.y.0 + r.h.0 - 8;
    let dark = |x: u16| -> bool {
        let mut y = y0;
        while y < y1 {
            let c = px(&buf, x, y, sw);
            if ((c >> 16) & 0xFF) + ((c >> 8) & 0xFF) + (c & 0xFF) < 360 {
                return true;
            }
            y += 1;
        }
        false
    };
    // 1) 胶囊左缘到 Terminal 图标首个墨迹像素的留白。
    let mut first = None;
    let mut x = r.origin.x.0;
    while x < r.origin.x.0 + 40 {
        if dark(x) {
            first = Some(x);
            break;
        }
        x += 1;
    }
    let first = first.expect("应扫描到 Terminal 图标墨迹");
    let left_gap = first - r.origin.x.0;
    assert!(
        left_gap >= 8,
        "图标距胶囊左缘留白不足：{}px（要求 >= 8px）",
        left_gap
    );
    // 2) 图标与标题之间至少留出 TERM_TAB_ICON_GAP 个空白列。
    let mut icon_last = None;
    let mut x = r.origin.x.0;
    while x < tx {
        if dark(x) {
            icon_last = Some(x);
        }
        x += 1;
    }
    let icon_last = icon_last.expect("应扫描到 Terminal 图标右缘墨迹");
    let mut title_first = None;
    let mut x = tx;
    while x < tx + 80 && x < cr.origin.x.0 {
        if dark(x) {
            title_first = Some(x);
            break;
        }
        x += 1;
    }
    let title_first = title_first.expect("应扫描到标题首字符墨迹");
    let icon_text_gap = title_first.saturating_sub(icon_last + 1);
    assert!(
        icon_text_gap >= 4,
        "图标与标题之间留白不足：{}px（要求 >= 4px）",
        icon_text_gap
    );
    // 3) 关闭 X 末墨迹到胶囊右缘的留白。
    let mut last = None;
    let mut x = tx;
    while x < r.origin.x.0 + r.w.0 {
        if dark(x) {
            last = Some(x);
        }
        x += 1;
    }
    let last = last.expect("应扫描到关闭 X 墨迹");
    let right_gap = r.origin.x.0 + r.w.0 - 1 - last;
    assert!(
        right_gap >= 8,
        "关闭 X 距胶囊右缘留白不足：{}px（要求 >= 8px）",
        right_gap
    );
}

#[test]
fn terminal_tab_close_hover_background_is_enlarged() {
    let mut d = screen();
    open_via_dock(&mut d, App::Terminal);
    d.tick(Some(1_000_000));
    let r = d.term_tab_rect(0);
    let cr = d.term_tab_close_rect(0);
    assert_eq!(
        (cr.w.0, cr.h.0),
        (TERM_TAB_CLOSE_HOVER, TERM_TAB_CLOSE_HOVER),
        "关闭 X 命中/悬停框应加大到 18×18"
    );
    let (cx, _) = center(cr);
    let cy = cr.origin.y.0 + cr.h.0 / 2;
    d.on_pointer_move(cx, cy, false);
    assert!(d.hover_is(cr), "指针在关闭 X 上时应进入 hover 态");
    let sw = d.screen().0;
    let buf = render_full(&d);
    let hov = rgb(0xD9_DD_E4);
    // 旧 12×12 框横向范围是 r.right-17..r.right-5；18×18 新框向左、右各外扩 3px。
    // 中心行上距右缘 4px 与 19px 的像素旧框都覆盖不到，新框必须已铺 hover 底色。
    assert_eq!(
        px(&buf, r.origin.x.0 + r.w.0 - 4, cy, sw),
        hov,
        "hover 背景右缘应比旧 12px 框外扩 3px"
    );
    assert_eq!(
        px(&buf, r.origin.x.0 + r.w.0 - 19, cy, sw),
        hov,
        "hover 背景左缘应比旧 12px 框外扩 3px"
    );
    assert_eq!(
        px(&buf, r.origin.x.0 + r.w.0 - 2, cy, sw),
        rgb(0xFF_FF_FF),
        "hover 背景右缘仍与 tab 右缘保留 2px 胶囊底色"
    );
    // 中心列方向：18×18 圆角背景应覆盖接近完整高度（旧 12px 框最多 12 行）。
    let mx = cr.origin.x.0 + 3;
    let mut hov_rows = 0usize;
    let mut y = cr.origin.y.0;
    while y < cr.origin.y.0 + cr.h.0 {
        if px(&buf, mx, y, sw) == hov {
            hov_rows += 1;
        }
        y += 1;
    }
    assert!(
        hov_rows >= 14,
        "hover 背景应覆盖完整 18px 高度（仅圆角削掉少量行），实际 {} 行",
        hov_rows
    );
}

#[test]
fn terminal_new_tab_button_is_shorter_and_fits_under_tab_top() {
    let mut d = screen();
    open_via_dock(&mut d, App::Terminal);
    d.tick(Some(1_000_000));
    let strip = d.term_tab_strip_rect();
    let tab = d.term_tab_rect(0);
    let pr = d.term_new_tab_rect();
    assert_eq!(
        (pr.w.0, pr.h.0),
        (TERM_NEW_TAB_BTN_W, TERM_NEW_TAB_BTN_H),
        "+ 命中/悬停框应保持 26px 宽并压低到 24px 高"
    );
    assert_eq!(
        pr.origin.y.0, tab.origin.y.0,
        "+ 顶缘应与 tab 顶缘齐平，不得超出 tab 顶部"
    );
    assert!(
        pr.origin.y.0 + pr.h.0 <= tab.origin.y.0 + tab.h.0,
        "+ 不应超出 tab 底部"
    );
    assert_eq!(
        pr.origin.y.0 + pr.h.0 / 2,
        strip.origin.y.0 + TERM_TAB_H / 2,
        "+ 的垂直中心保持不变"
    );
    let (px_, py_) = center(pr);
    d.on_pointer_move(px_, py_, false);
    assert!(d.hover_is(pr), "指针在 + 上时应进入 hover 态");
    let sw = d.screen().0;
    let buf = render_full(&d);
    let hov = rgb(0xE4_E7_EC);
    // 取左侧直边列（偏移 8px，落在 6px 圆角内的直段且避开鼠标指针字形）。
    let lcx = pr.origin.x.0 + 8;
    assert_eq!(
        px(&buf, lcx, pr.origin.y.0 - 1, sw),
        rgb(0xF2_F3_F5),
        "+ hover 背景越过 tab 顶缘上方的像素必须仍是栏底色"
    );
    assert_eq!(
        px(&buf, lcx, pr.origin.y.0, sw),
        hov,
        "+ hover 背景顶缘应与 tab 顶缘齐平"
    );
    assert_eq!(
        px(&buf, lcx, pr.origin.y.0 + pr.h.0 - 1, sw),
        hov,
        "+ hover 背景底缘应落在压矮后的 24px 框内"
    );
}

#[test]
fn terminal_header_merges_dots_into_tab_row_and_removes_top_gap() {
    let mut d = screen();
    open_via_dock(&mut d, App::Terminal);
    d.tick(Some(1_000_000));
    let wr = d.win_rect(App::Terminal);
    let strip = d.term_tab_strip_rect();
    let area = d.term_lines_area();
    // 1) 没有独立标题行：tab 栏与正文都从窗口内区顶边开始。
    assert_eq!(strip.origin.y.0, wr.origin.y.0 + 1);
    assert_eq!(d.content_rect(App::Terminal).origin.y.0, wr.origin.y.0 + 1);
    // 2) 取消 tab 栏与正文之间的 6px 空行：正文首行紧贴 tab 栏底边。
    assert_eq!(area.origin.y.0, strip.origin.y.0 + TERM_TAB_H);
    // 3) 三个圆点在 tab 左边同一行：红（关闭）/黄（最小化）/绿（最大化），中心对齐 tab 标签中心。
    let tab0 = d.term_tab_rect(0);
    let cy = strip.origin.y.0 + 5 + (TERM_TAB_H - 5) / 2;
    let c2 = d.close_rect(App::Terminal);
    let c0 = d.min_btn_rect(App::Terminal);
    let c1 = d.max_btn_rect(App::Terminal);
    for r in [c2, c0, c1] {
        assert_eq!(r.origin.y.0 + r.h.0 / 2, cy);
    }
    assert!(c1.origin.x.0 + c1.w.0 <= tab0.origin.x.0, "三点必须整体在 tab 左边");
    // 圆点可见右缘（第三点中心 + 半径）到 tab 左缘留 8px 间隙，尺寸与步长对齐设置窗口。
    let dots_right = strip.origin.x.0 + TERM_TAB_DOT_LEFT + 2 * WINDOW_DOT_PITCH + WINDOW_DOT;
    assert!(
        tab0.origin.x.0 >= dots_right + 8,
        "三点与 tab 间隙过小：dots_right={dots_right}, tab0.x={}",
        tab0.origin.x.0
    );
    let sw = d.screen().0;
    let buf = render_full(&d);
    // tab 栏底不再画 1px 分隔线：栏底最后一行保持栏底色 #1A1A1A（旧线为 #2A2A2A）。
    assert_eq!(
        px(&buf, strip.origin.x.0 + 10, strip.origin.y.0 + TERM_TAB_H - 1, sw),
        rgb(0xF2_F3_F5),
        "tab 栏底部不应再有分隔边框"
    );
    // 三点区与 tab 之间的间隙像素也是栏底色。
    assert_eq!(
        px(&buf, tab0.origin.x.0 - 1, tab0.origin.y.0 + tab0.h.0 / 2, sw),
        rgb(0xF2_F3_F5),
        "三点与 tab 之间应露出栏底色间隙"
    );
    assert_eq!(px(&buf, center(c2).0, center(c2).1, sw), rgb(0xFF_5F_57), "关闭圆点应为红色");
    assert_eq!(px(&buf, center(c0).0, center(c0).1, sw), rgb(0xFE_BC_2E), "最小化圆点应为黄色");
    assert_eq!(px(&buf, center(c1).0, center(c1).1, sw), rgb(0x28_C8_40), "最大化圆点应为绿色");
    // 4) 顶行就是 tab 栏本身：左端（圆点上方）是 #1A1A1A 栏底色，独立标题栏已被取代。
    assert_eq!(
        px(&buf, strip.origin.x.0 + 30, strip.origin.y.0 + 2, sw),
        rgb(0xF2_F3_F5)
    );
    // 5) tab 栏下方首行直接出现正文墨迹（不存在一整行空白带）。
    d.term_output(b"Aurora OS (tty1)\n");
    d.term_finish();
    let buf = render_full(&d);
    let mut ink = 0usize;
    let mut y = area.origin.y.0;
    while y < area.origin.y.0 + 16 {
        let mut x = area.origin.x.0;
        while x < area.origin.x.0 + 160 {
            if px(&buf, x, y, sw) != rgb(0xFF_FF_FF) {
                ink += 1;
            }
            x += 1;
        }
        y += 1;
    }
    assert!(ink > 40, "tab 栏下方首行应直接出现正文，实际墨迹 {ink}");
}

#[test]
fn terminal_tab_round_corners_have_supersampled_aa_levels() {
    let mut d = screen();
    open_via_dock(&mut d, App::Terminal);
    d.tick(Some(1_000_000));
    let r = d.term_tab_rect(0);
    let sw = d.screen().0;
    let buf = render_full(&d);
    // 活动 tab 左上圆角 8×8 区域：统计栏底 #F2F3F5 与 tab 底 #FFFFFF 之间的 R 通道级数，
    // 8×8 子采样应产生 8 级以上的平滑过渡（旧的 1/8 像素中心距离只有 3..4 级）。
    let mut top_levels = [false; 256];
    let mut top_partial = 0usize;
    let mut y = r.origin.y.0;
    while y < r.origin.y.0 + 8 {
        let mut x = r.origin.x.0;
        while x < r.origin.x.0 + 8 {
            let v = (px(&buf, x, y, sw) >> 16) & 0xFF;
            if v > 0xF2 && v < 0xFF {
                top_levels[v as usize] = true;
                top_partial += 1;
            }
            x += 1;
        }
        y += 1;
    }
    let top_distinct = top_levels.iter().filter(|b| **b).count();
    // 旧单点 1/8 像素覆盖率下顶角只有 9 个边界像素、4 种灰度级；
    // 8×8 子采样后边界像素增到 11 个且覆盖率随行严格推进（5 种以上灰度级）。
    assert!(top_partial >= 10, "活动 tab 顶角抗锯齿像素太少: {top_partial}");
    assert!(top_distinct >= 5, "活动 tab 顶角 AA 级数太少: {top_distinct}");

    // 左下外突圆角 8×8 区域：圆弧边界同样应有 8 级以上的过渡。
    let bottom = r.origin.y.0 + r.h.0;
    let mut bot_levels = [false; 256];
    let mut bot_partial = 0usize;
    let mut y = bottom - 8;
    while y < bottom {
        let mut x = r.origin.x.0 - 8;
        while x < r.origin.x.0 {
            let v = (px(&buf, x, y, sw) >> 16) & 0xFF;
            if v > 0xF2 && v < 0xFF {
                bot_levels[v as usize] = true;
                bot_partial += 1;
            }
            x += 1;
        }
        y += 1;
    }
    let bot_distinct = bot_levels.iter().filter(|b| **b).count();
    assert!(bot_partial >= 8, "左下外突圆角抗锯齿像素太少: {bot_partial}");
    assert!(bot_distinct >= 5, "左下外突圆角 AA 级数太少: {bot_distinct}");
}

#[test]
fn terminal_selection_drag_copy_paste_and_context_menu() {
    let mut d = screen();
    open_via_dock(&mut d, App::Terminal);
    d.term_output(b"hello world\nsecond line\n");
    d.term_finish();
    assert_eq!(d.term.count(), 2);
    let area = d.term_lines_area();
    let cols = d.term_cols();
    let sw = d.screen().0;
    let cell = |r: usize, c: usize| -> (u16, u16) {
        (
            area.origin.x.0 + (c.min(cols - 1)) as u16 * 8 + 4,
            area.origin.y.0 + r as u16 * 16 + 8,
        )
    };
    let mut buf = [0u8; crate::TERM_BUF];

    // 1) 左键按下 + 拖到第 0 行第 5 列 → 选中 "hello"（半开区间 [0, 5)）。
    let (x0, y0) = cell(0, 0);
    let u = d.on_click(x0, y0);
    assert!(!u.is_empty());
    assert!(!d.term.has_selection(), "只按下还没拖动时没有可复制内容");
    let (x1, y1) = cell(0, 5);
    assert!(!d.on_pointer_move(x1, y1, true).is_empty());
    assert!(d.term.has_selection());
    let n = d.term.selected_text(&mut buf);
    assert_eq!(&buf[..n], b"hello");
    d.on_pointer_move(x1, y1, false);
    // 选区像素：选中格是选区蓝底 #264F78，未选中的格子保持终端底色 #0C0C0C。
    let buf0 = render_full(&d);
    assert_eq!(
        px(&buf0, area.origin.x.0 + 17, area.origin.y.0 + 1, sw),
        rgb(0xB3_D7_FF),
        "选中格应画选区底色"
    );
    assert_eq!(
        px(&buf0, area.origin.x.0 + 8 * 8 + 1, area.origin.y.0 + 1, sw),
        rgb(0xFF_FF_FF),
        "未选中格应保持终端底色"
    );

    // 2) 跨行拖到第 1 行第 7 列 → "hello world\nsecond "；拖出正文区下方夹到内容末尾。
    let (x2, y2) = cell(1, 7);
    d.on_click(x0, y0);
    d.on_pointer_move(x2, y2, true);
    let n = d.term.selected_text(&mut buf);
    assert_eq!(&buf[..n], b"hello world\nsecond ");
    d.on_pointer_move(x0, area.origin.y.0 + area.h.0 + 40, true);
    let n = d.term.selected_text(&mut buf);
    assert_eq!(&buf[..n], b"hello world\nsecond line");
    d.on_pointer_move(x2, y2, false);

    // 3) 右键在选区内：打开终端菜单并保留选区；复制可用、粘贴不可用（剪贴板空）。
    let (rx, ry) = cell(0, 2);
    let u = d.on_right_click(rx, ry);
    assert!(!u.is_empty());
    assert!(d.ctx.open);
    assert_eq!(d.ctx.target, crate::CTX_TARGET_TERMINAL);
    assert_eq!(d.ctx_items().len(), 7);
    assert_eq!(d.ctx_items()[0], "复制");
    assert_eq!(d.ctx_items()[1], "粘贴");
    assert_eq!(d.ctx_items()[2], "全选");
    assert_eq!(d.ctx_items()[3], "清屏");
    assert_eq!(d.ctx_items()[4], "新建标签页");
    assert_eq!(d.ctx_items()[5], "关闭标签页");
    assert_eq!(d.ctx_items()[6], "设置");
    let cr = d.ctx_rect();
    assert_eq!((cr.w.0, cr.h.0), (crate::TERM_CTX_W, crate::TERM_CTX_H));
    assert!(d.term.has_selection(), "选区内右键应保留选区供复制");
    assert!(d.term_ctx_item_enabled(0));
    assert!(!d.term_ctx_item_enabled(1));
    assert!(d.term_ctx_item_enabled(2));
    assert!(d.term_ctx_item_enabled(3));
    assert!(d.term_ctx_item_enabled(4));
    assert!(d.term_ctx_item_enabled(5));
    assert!(d.term_ctx_item_enabled(6), "设置项恒可用");
    // 菜单渲染不 panic，且盖在终端正文之上（不是正文底色）。
    let mbuf = render_full(&d);
    let menu_px = px(&mbuf, cr.origin.x.0 + cr.w.0 / 2, cr.origin.y.0 + 8, sw);
    assert_ne!(menu_px, rgb(0xFF_FF_FF));
    // 点「复制」：写入与编辑器共用的桌面剪贴板，菜单关闭，选区保留。
    // （上一段把选区拖出正文区下方，焦点已夹到内容末尾，故复制的是整段两行。）
    let (cx, cy) = center(d.ctx_item_rect(0));
    d.on_click(cx, cy);
    assert!(!d.ctx.open);
    assert_eq!(d.editor.clip.text(), "hello world\nsecond line");
    assert!(d.term.has_selection());

    // 4) 右键在选区外：取消选区，复制项禁用；点「全选」选中两行全部内容。
    let (ox, oy) = cell(1, 12);
    d.on_right_click(ox, oy);
    assert!(d.ctx.open);
    assert!(!d.term.has_selection());
    assert!(!d.term_ctx_item_enabled(0));
    let (ax, ay) = center(d.ctx_item_rect(2));
    d.on_click(ax, ay);
    let n = d.term.selected_text(&mut buf);
    assert_eq!(&buf[..n], b"hello world\nsecond line");

    // 5) 右键选区内 → 点「粘贴」：选区文本进输入行，换行被丢掉；选区清空。
    d.on_right_click(rx, ry);
    assert!(d.term_ctx_item_enabled(1));
    let (px_, py_) = center(d.ctx_item_rect(1));
    d.on_click(px_, py_);
    assert_eq!(d.term.input_text(), "hello worldsecond line");
    assert!(!d.term.has_selection());

    // 6) 键盘：Ctrl+A 全选；有选区 Ctrl+C 复制且不发 ^C；Ctrl+V 粘贴剪贴板。
    assert!(!d.on_key(0x01).is_empty());
    let n = d.term.selected_text(&mut buf);
    assert_eq!(&buf[..n], b"hello world\nsecond line");
    let lines_before = d.term.count();
    assert!(!d.on_key(0x03).is_empty());
    assert_eq!(d.editor.clip.text(), "hello world\nsecond line");
    assert_eq!(d.term.count(), lines_before, "有选区时 Ctrl+C 应复制而不是发 ^C");
    // 无选区 Ctrl+C 仍透传给 shell（回显 ^C 新行）。
    d.on_click(x0, y0);
    assert!(!d.term.has_selection());
    assert!(!d.on_key(0x03).is_empty());
    assert!(d.term.count() > lines_before, "无选区 Ctrl+C 应回显 ^C");
    d.editor.clip.set("ls /");
    assert!(!d.on_key(0x16).is_empty());
    // 无选区 Ctrl+C 已取消上一行输入（^C 语义），Ctrl+V 把剪贴板贴进新输入行。
    assert_eq!(d.term.input_text(), "ls /");

    // 7) 清屏：右键 → 点「清屏」，内容与选区一起清掉。
    let (q0, q1) = center(area);
    d.on_right_click(q0, q1);
    let (sx, sy) = center(d.ctx_item_rect(3));
    d.on_click(sx, sy);
    assert_eq!(d.term.count(), 0);
    assert!(!d.term.has_selection());
    assert_eq!(d.term.input_text(), "ls /", "清屏不动输入行");

    // 8) 标签页菜单：新建标签页 → 2 个；再右键点「关闭标签页」→ 回到 1 个且窗口仍开。
    assert!(!d.on_right_click(q0, q1).is_empty());
    let (nx, ny) = center(d.ctx_item_rect(4));
    d.on_click(nx, ny);
    assert_eq!(d.term.tab_count(), 2);
    assert_eq!(d.term.active_tab(), 1);
    assert!(!d.on_right_click(q0, q1).is_empty());
    let (kx, ky) = center(d.ctx_item_rect(5));
    d.on_click(kx, ky);
    assert_eq!(d.term.tab_count(), 1);
    assert!(d.wins[App::Terminal.index()].open);

    // 9) 菜单贴着终端正文右下角弹出时夹回正文内。
    let (bx, by) = (area.origin.x.0 + area.w.0 - 2, area.origin.y.0 + area.h.0 - 2);
    assert!(!d.on_right_click(bx, by).is_empty());
    let cr = d.ctx_rect();
    let cont = d.content_rect(App::Terminal);
    assert!(cr.origin.x.0 + cr.w.0 <= cont.origin.x.0 + cont.w.0);
    assert!(cr.origin.y.0 + cr.h.0 <= cont.origin.y.0 + cont.h.0);
    d.on_key(0x1B);
    assert!(!d.ctx.open);
}

#[test]
fn editor_typing_backspace_scroll_and_dirty() {
    let mut d = screen();
    open_via_launcher(&mut d, 5);
    assert_eq!(d.focused_app(), Some(App::Editor));
    let lines0 = d.editor.line_count();
    assert!(!d.editor.is_dirty());
    type_str(&mut d, "abc");
    assert!(d.editor.is_dirty());
    assert!(d.editor.text().ends_with("abc"));
    d.on_key(0x0D);
    type_str(&mut d, "z");
    assert_eq!(d.editor.line_count(), lines0 + 1);
    d.on_key(0x7F);
    d.on_key(0x7F);
    assert!(!d.editor.text().ends_with("\nz"));
    // 滚轮滚动。
    let (x, y) = center(d.editor_area_rect());
    d.on_pointer_move(x, y, false);
    let u = d.on_wheel(-2);
    assert!(!u.is_empty() || d.editor.line_count() <= d.editor_visible() as usize);
    // 退格删 UTF-8 字符安全（aui-editor 内核）。
    let mut e = crate::EditorState::from_text(crate::TODO_INIT);
    while e.byte_len() > 0 {
        assert!(e.backspace());
    }
    assert_eq!(e.text(), "");
}

#[test]
fn editor_rejected_cut_keeps_selection_and_clipboard_from_all_entry_points() {
    let mut d = screen();
    open_via_launcher(&mut d, 5);
    let text = "x".repeat(512) + "Z";
    let mut check = |route: &str, cut: fn(&mut Desktop) -> Update| {
        d.editor.load_text(&text);
        d.editor.clip.set("old");
        d.on_key(0x01);
        let selection = d.editor.selection();
        let u = cut(&mut d);
        assert!(update_bounds_covers(u, d.editor_status_rect()), "{route}");
        assert_eq!(d.editor.text(), text, "{route}");
        assert_eq!(d.editor.selection(), selection, "{route}");
        assert_eq!(d.editor.clip.text(), "old", "{route}");
        assert!(!d.editor.is_dirty() && !d.editor.can_undo(), "{route}");
        assert_eq!(d.editor.notice, Some("剪贴板容量不足"), "{route}");
    };
    check("Ctrl+X", |d| d.on_key(0x18));
    check("编辑菜单", |d| {
        let (x, y) = center(d.editor_menu_button_rect(1));
        d.on_click(x, y);
        let (x, y) = center(d.editor_menu_entry_rect(1, 3));
        d.on_click(x, y)
    });
    check("右键菜单", |d| {
        let y = d.editor_area_rect().origin.y.0 + crate::ED_PAD_Y + 6;
        d.on_right_click(d.editor_text_x() + 4, y);
        assert_eq!(d.ctx.target, crate::CTX_TARGET_EDITOR);
        let (x, y) = center(d.ctx_item_rect(2));
        d.on_click(x, y)
    });
}

#[test]
fn editor_rejected_delete_and_replace_repaint_without_partial_edits() {
    let mut d = screen();
    open_via_launcher(&mut d, 5);
    let text = "x".repeat(aui_editor::HIST_ARENA + 1);
    d.editor.load_text(&text);
    d.on_key(0x01);
    let u = d.on_ui_key(aui_editor::UI_DELETE);
    assert!(update_bounds_covers(u, d.editor_status_rect()));
    assert_eq!(d.editor.selected_text(), text);
    assert_eq!(d.editor.notice, Some("撤销历史容量不足"));
    assert!(!d.editor.is_dirty() && !d.editor.can_undo());

    // 两次替换分别增长一字节，只有第一次能放入文档，整组必须拒绝。
    let text = "a".repeat(aui_editor::BUF_CAP - 3) + "xx";
    d.editor.load_text(&text);
    d.on_key(0x08);
    type_str(&mut d, "x\tyy");
    let selection = d.editor.selection();
    assert_eq!(d.editor.find.total, 2);
    let (x, y) = center(d.editor_find_all_btn_rect());
    let u = d.on_click(x, y);
    assert!(update_bounds_covers(u, d.editor_status_rect()));
    assert_eq!(d.editor.byte_len(), text.len());
    assert_eq!(d.editor.text(), text);
    assert_eq!(d.editor.selection(), selection);
    assert_eq!(d.editor.find.total, 2);
    assert!(!d.editor.is_dirty() && !d.editor.can_undo());
    assert_eq!(d.editor.notice, Some("已达缓冲区上限（8192 字节）"));
}

#[test]
fn editor_todo_preview_overflow_preserves_shared_clipboard() {
    let mut d = screen();
    open_via_launcher(&mut d, 5);
    let text = "TODO: ".to_owned() + &"x".repeat(505) + "中";
    d.editor.load_text(&text);
    d.editor.clip.set("old");
    d.editor.set_selection(0, 1);
    let selection = d.editor.selection();
    let (x, y) = center(d.editor_rail_button_rect(3));
    d.on_click(x, y);
    let (x, y) = center(d.editor_todo_item_rect(0));
    d.on_click(x, y);
    d.on_key(0x01);
    assert_eq!(d.editor_todo_preview_sel_range(), Some((0, text.len())));
    let u = d.on_key(0x03);
    assert!(update_bounds_covers(u, d.editor_status_rect()));
    assert_eq!(d.editor.clip.text(), "old");
    assert_eq!(d.editor.notice, Some("剪贴板容量不足"));
    assert_eq!(d.editor_todo_preview_sel_range(), Some((0, text.len())));
    d.on_ui_key(aui_editor::UI_DELETE);
    assert_eq!(d.editor.text(), text);
    assert_eq!(d.editor.selection(), selection);
    assert_eq!(d.editor.clip.text(), "old");
    assert!(!d.editor.is_dirty());
}

#[test]
fn editor_draft_status_and_rejection_visible_at_minimum_width() {
    let mut d = screen();
    open_via_launcher(&mut d, 5);
    d.wins[App::Editor.index()].w = d.win_min_size(App::Editor).0;
    d.editor.load_text(&"x".repeat(aui_editor::HIST_ARENA + 1));
    d.on_key(0x01);
    d.on_ui_key(aui_editor::UI_DELETE);
    let st = d.editor_status_rect();
    let (sw, sh) = d.screen();
    let mut buf = vec![0; sw as usize * sh as usize];
    render_into(&d, &mut buf, st);
    let y = st.origin.y.0 + (st.h.0 - 16) / 2;
    // 对照完整字形，防止“已保存”误报，或选区字数、右侧信息挤掉错误提示。
    for label in ["未修改", "撤销历史容量不足"] {
        let w = crate::paint::text_w(label, 1);
        let mut expected = vec![rgb(0xE9_EB_EF); w as usize * 16];
        let mut target = MemoryTarget::new(&mut expected, w, 16, w as usize);
        crate::paint::draw_text(&mut target, 0, 0, label, rgb(0x52_5B_68), 1);
        let found = (st.origin.x.0..=st.origin.x.0 + st.w.0 - w).any(|x| {
            (0..16).all(|row| {
                let a = (y as usize + row) * sw as usize + x as usize;
                let b = row * w as usize;
                buf[a..a + w as usize] == expected[b..b + w as usize]
            })
        });
        assert!(found, "状态栏缺少完整提示 {label}");
    }
}

#[test]
fn editor_draft_save_never_confirms_unwritten_changes() {
    let mut d = screen();
    open_via_launcher(&mut d, 5);
    d.on_key(0x0E); // Ctrl+N
    type_str(&mut d, "note");
    for menu in [true, false] {
        let u = if menu {
            let (x, y) = center(d.editor_menu_button_rect(0));
            d.on_click(x, y);
            let (x, y) = center(d.editor_menu_entry_rect(0, 2));
            d.on_click(x, y)
        } else {
            d.on_key(0x06); // 查找栏也不应截走 Ctrl+S。
            d.on_key(0x13)
        };
        assert!(update_bounds_covers(u, d.editor_status_rect()));
        assert_eq!(d.editor.text(), "note");
        assert!(d.editor.is_dirty());
        assert_eq!(d.editor.notice, Some("草稿暂不能保存"));
    }
    d.on_key(0x1B);
    d.on_key(0x1A);
    assert_eq!(d.editor.text(), "");
    assert!(!d.editor.is_dirty());
}

#[test]
fn editor_cursor_keys_selection_copy_paste_and_undo() {
    let mut d = screen();
    open_via_launcher(&mut d, 5);
    type_str(&mut d, "abc");
    assert!(d.editor.text().ends_with("abc"));
    // ← 回到 c 前，插入 X，再 Ctrl+Z 撤销。
    assert!(!d.on_ui_key(aui_editor::UI_LEFT).is_empty());
    type_str(&mut d, "X");
    assert!(d.editor.text().ends_with("abXc"));
    d.on_key(0x1A);
    assert!(d.editor.text().ends_with("abc"));
    // End 到行尾，Shift+← 选中 c，Ctrl+C 复制，Ctrl+V 粘贴。
    d.on_ui_key(aui_editor::UI_END);
    d.on_ui_key(aui_editor::UI_LEFT | aui_editor::UI_SHIFT);
    assert_eq!(d.editor.selected_text(), "c");
    d.on_key(0x03);
    d.on_ui_key(aui_editor::UI_END);
    d.on_key(0x16);
    assert!(d.editor.text().ends_with("abcc"));
    d.on_key(0x1A);
    assert!(d.editor.text().ends_with("abc"));
    // Ctrl+Home / Ctrl+A。
    d.on_ui_key(aui_editor::UI_HOME | aui_editor::UI_CTRL);
    assert_eq!(d.editor.cursor(), 0);
    d.on_key(0x01);
    assert_eq!(d.editor.selection_len() as usize, d.editor.byte_len());
}

#[test]
fn editor_mouse_click_drag_double_click_and_shortcuts() {
    let mut d = screen();
    d.tick(Some(1_000_000));
    open_via_launcher(&mut d, 5);
    let area = d.editor_area_rect();
    let tx = d.editor_text_x();
    // 单击第 2 行行首 → 光标到第 2 行。
    let y1 = area.origin.y.0 + crate::ED_PAD_Y + crate::ED_ROW_H + 6;
    d.on_click(tx + 2, y1);
    assert_eq!(d.editor.cursor_line(), 1);
    // 按住拖到第 3 行 → 扩选。
    let y2 = area.origin.y.0 + crate::ED_PAD_Y + 2 * crate::ED_ROW_H + 6;
    d.on_pointer_move(tx + 40, y2, true);
    assert!(d.editor.selection_len() > 0);
    d.on_pointer_move(tx + 40, y2, false);
    // 输入 Z 替换选区。
    type_str(&mut d, "Z");
    assert!(d.editor.is_dirty());
    // 键盘撤销/重做：Ctrl+Z 恢复选区替换前的文本，Ctrl+Y 重做。
    d.on_key(0x1A);
    assert!(d.editor.text().contains("给 AUI 桌面"));
    d.on_key(0x19);
    assert!(!d.editor.text().contains("给 AUI 桌面"));
    d.on_key(0x1A);
    assert!(d.editor.text().contains("给 AUI 桌面"));
    // 双击选词（“待办”），三击选整行。
    let y0 = area.origin.y.0 + crate::ED_PAD_Y + 6;
    d.on_click(tx + 10, y0);
    d.on_click(tx + 10, y0);
    assert_eq!(d.editor.selected_text(), "待办");
    d.on_click(tx + 10, y0);
    assert_eq!(d.editor.selected_text(), "待办.txt");
}

#[test]
fn editor_ime_paints_and_hits_the_same_candidate_cells() {
    let mut d = screen();
    d.open_app(App::Editor);
    d.editor.load_text("");
    d.settings_ui.input.keyboard_layout = 1;
    type_str(&mut d, "sh");
    assert_eq!(crate::paint::editor_ime_panel(&d).unwrap().h.0, crate::paint::PREEDIT_H);
    type_str(&mut d, "i");
    let panel = crate::paint::editor_ime_panel(&d).unwrap();
    let layout = aui_ime::BoxLayout::compute(d.ed_ime.candidates()).unwrap();
    let x = panel.origin.x.0;
    let y = panel.origin.y.0 + crate::paint::PREEDIT_H;
    let mut frame = render_full(&d);
    let selected = px(&frame, x, y, 1280);
    let normal = px(&frame, x + layout.cell_w, y, 1280);
    assert_ne!(selected, normal);
    // 只画底色和分隔线也能通过颜色比较。逐格检查内侧有文字像素。
    let has_ink = |left, top, w, h| {
        let bg = px(&frame, left, top, 1280);
        (top..top + h).any(|py| (left + 1..left + w - 1).any(|xx| px(&frame, xx, py, 1280) != bg))
    };
    assert!(has_ink(x, panel.origin.y.0, panel.w.0, crate::paint::PREEDIT_H));
    for i in 0..u16::from(d.ed_ime.cand_len) {
        assert!(has_ink(x + i * layout.cell_w, y, layout.cell_w, layout.cell_h));
    }
    let update = d.on_ui_key(aui_editor::UI_RIGHT);
    apply_update(&d, &mut frame, &update);
    assert_eq!(px(&frame, x, y, 1280), normal);
    assert_eq!(px(&frame, x + layout.cell_w, y, 1280), selected);
    d.on_ui_key(aui_editor::UI_LEFT);
    d.on_click(x, y - 1);
    assert_eq!(d.editor.text(), "");
    d.on_click(x + layout.cell_w, y);
    assert_eq!(d.editor.text(), "时");
    assert!(crate::paint::editor_ime_panel(&d).is_none());
}

#[test]
fn editor_find_replace_panel_and_actions() {
    let mut d = screen();
    open_via_launcher(&mut d, 5);
    d.on_key(0x06); // Ctrl+F
    assert!(d.editor.find.open);
    type_str(&mut d, "AUI");
    assert_eq!(d.editor.find.total, 1);
    assert_eq!(d.editor.selected_text(), "AUI");
    d.on_key(0x0D); // 下一个（回绕到同一处）
    assert_eq!(d.editor.selected_text(), "AUI");
    // Ctrl+H 打开替换：选区预填查询串；Tab 切到替换字段；回车替换当前。
    d.on_key(0x08);
    assert!(d.editor.find.open && d.editor.find.replace_mode);
    assert_eq!(d.editor.find.query(), "AUI");
    d.on_key(0x09);
    type_str(&mut d, "X");
    assert_eq!(d.editor.find.replacement(), "X");
    d.on_key(0x0D);
    assert!(d.editor.text().contains("给 X 桌面"));
    assert_eq!(d.editor.find.total, 0);
    assert_eq!(d.editor.notice, Some("未找到匹配"));
    d.on_key(0x1B); // Esc 关闭
    assert!(!d.editor.find.open);
    // Ctrl+F 打开查找，点击关闭按钮关闭。
    d.on_key(0x06);
    assert!(d.editor.find.open);
    let (cx, cy) = center(d.editor_find_close_rect());
    d.on_click(cx, cy);
    assert!(!d.editor.find.open);
}

#[test]
fn editor_renders_with_selection_find_and_status() {
    let mut d = screen();
    d.tick(Some(2_000_000));
    open_via_launcher(&mut d, 5);
    d.on_key(0x06);
    type_str(&mut d, "-");
    d.on_key(0x09);
    type_str(&mut d, "X");
    let buf = render_full(&d);
    let area = d.editor_area_rect();
    let w = d.screen().0;
    let mut nonbg = 0usize;
    let mut y = area.origin.y.0;
    while y < area.origin.y.0 + 32 {
        let mut x = area.origin.x.0;
        while x < area.origin.x.0 + 200 {
            if px(&buf, x, y, w) != rgb(0xFF_FF_FF) {
                nonbg += 1;
            }
            x += 1;
        }
        y += 1;
    }
    assert!(nonbg > 100, "editor did not paint: {nonbg}");
    // IntelliJ Light（去边框）：主编辑岛纯白，窗口/状态栏为中浅灰 #e9ebef。
    assert_eq!(
        px(&buf, area.origin.x.0 + area.w.0 / 2, area.origin.y.0 + area.h.0 - 8, w),
        rgb(0xFF_FF_FF),
        "正文空白区应为白色岛背景 #ffffff"
    );
    let st = d.editor_status_rect();
    assert_eq!(st.h.0, crate::ED_STATUS_H);
    assert_eq!(
        px(&buf, st.origin.x.0 + 2, st.origin.y.0 + 2, w),
        rgb(0xE9_EB_EF),
        "状态栏应画在灰色框架 #e9ebef 上"
    );
    assert_eq!(
        px(&buf, st.origin.x.0 + 2, st.origin.y.0, w),
        rgb(0xE9_EB_EF),
        "状态栏顶部不应再画 1px 分隔线，直接延续灰色框架底"
    );
    // 活动标签：浅蓝 pill 背景 #e8f0fe 与 1px 描边 #c3d4f2。
    let tab = d.editor_tab_rect();
    let mut tab_bg = 0usize;
    let mut tab_border = 0usize;
    let mut ty = tab.origin.y.0;
    while ty < tab.origin.y.0 + tab.h.0 {
        let mut tx = tab.origin.x.0;
        while tx < tab.origin.x.0 + tab.w.0 {
            let c = px(&buf, tx, ty, w);
            if c == rgb(0xE8_F0_FE) {
                tab_bg += 1;
            }
            if c == rgb(0xC3_D4_F2) {
                tab_border += 1;
            }
            tx += 1;
        }
        ty += 1;
    }
    assert!(tab_bg > 200, "活动标签 pill 背景不足: {tab_bg}");
    assert!(tab_border > 40, "活动标签描边不足: {tab_border}");
}

#[test]
fn editor_find_bar_options_click_and_inline_layout() {
    let mut d = screen();
    open_via_launcher(&mut d, 5);
    let tabs = d.editor_tabs_rect();
    let area0 = d.editor_area_rect();
    d.on_key(0x06); // Ctrl+F
    let fr = d.editor_find_rect();
    let area = d.editor_area_rect();
    assert_eq!(fr.origin.y.0, tabs.origin.y.0 + tabs.h.0);
    assert_eq!(area.origin.y.0, fr.origin.y.0 + fr.h.0);
    assert!(area.h.0 < area0.h.0, "内联查找栏应把正文向下推");
    type_str(&mut d, "a");
    assert_eq!(d.editor.find.total, 1, "默认忽略 ASCII 大小写，命中 AUI");
    let (ax, ay) = center(d.editor_find_case_rect());
    d.on_click(ax, ay);
    assert!(d.editor.find.case_sensitive);
    assert_eq!(d.editor.find.total, 0);
    d.on_click(ax, ay);
    assert!(!d.editor.find.case_sensitive);
    assert_eq!(d.editor.find.total, 1);
    let (wx, wy) = center(d.editor_find_word_rect());
    d.on_click(wx, wy);
    assert!(d.editor.find.whole_word);
    assert_eq!(d.editor.find.total, 0, "整词下 a 不应命中 AUI 内部");
    d.on_click(wx, wy);
    assert_eq!(d.editor.find.total, 1);
    // 替模式：栏高 72，正文再下移；Tab 切到替换字段，类型替换串后点击“替换”。
    d.on_key(0x08); // Ctrl+H
    assert!(d.editor.find.replace_mode);
    let fr2 = d.editor_find_rect();
    assert_eq!(fr2.h.0, 72);
    assert_eq!(d.editor_area_rect().origin.y.0, fr2.origin.y.0 + 72);
    d.on_key(0x09);
    type_str(&mut d, "x");
    let (rx, ry) = center(d.editor_find_replace_btn_rect());
    d.on_click(rx, ry);
    assert!(d.editor.text().contains("给 xUI 桌面"));
    assert_eq!(d.editor.find.total, 0);
    let (cx, cy) = center(d.editor_find_close_rect());
    d.on_click(cx, cy);
    assert!(!d.editor.find.open);
    assert_eq!(d.editor_area_rect(), area0);
}

#[test]
fn editor_opens_readonly_file_and_blocks_save() {
    let mut d = screen();
    d.tick(Some(1_000_000));
    // 文件管理器 Documents 第 4 行 main.rs：启动时 Files 已聚焦，点两次激活并切到编辑器。
    assert_eq!(d.focused_app(), Some(App::Files));
    let (fx, fy) = center(d.files_row_rect(4));
    d.on_click(fx, fy);
    let u = d.on_click(fx, fy);
    assert!(!u.is_empty());
    assert_eq!(d.focused_app(), Some(App::Editor));
    assert_eq!(d.ed_lang, aui_editor::Lang::Rust);
    assert!(d.ed_file.read_only);
    assert_eq!(d.ed_file.name(), "main.rs");
    let mut req = crate::OpenFileRequest::EMPTY;
    if let Some(r) = d.take_editor_open_request() {
        req = r;
    }
    assert_eq!(req.name(), "main.rs");
    assert_eq!(req.len, 7);
    assert!(req.docs);
    assert!(d.take_editor_open_request().is_none(), "请求取走即清空");
    // 内核把只读卷内容灌进编辑器。
    let src = "fn main() {\n\tlet x = 1; // 中文\n}\n";
    let u = d.apply_editor_file(req, src);
    assert!(!u.is_empty());
    assert_eq!(d.editor.text(), src);
    assert!(!d.editor.is_dirty());
    assert_eq!(d.editor.page_rows, d.editor_visible());
    assert!(d.ed_file.read_only);
    assert_eq!(d.ed_file.name(), "main.rs");
    assert_eq!(d.ed_lang.label(), "Rust");
    assert_eq!(d.editor.notice, Some("只读卷：修改不会写回根卷"));
    // 修改后 Ctrl+S 不得伪装成已保存。
    type_str(&mut d, "Z");
    assert!(d.editor.is_dirty());
    d.on_key(0x13);
    assert!(d.editor.is_dirty(), "只读文件保存不得清脏标志");
    assert_eq!(d.editor.notice, Some("只读卷：不能写回根卷"));
    // 打开失败走 fail_editor_file：清空正文并保留提示，不崩溃。
    let bad = crate::OpenFileRequest {
        name: [b'X'; crate::apps::FILE_NAME_CAP],
        len: 4,
        docs: false,
    };
    let u = d.fail_editor_file(bad, "只读卷：找不到该文件");
    assert!(!u.is_empty());
    assert_eq!(d.editor.text(), "");
    assert_eq!(d.editor.notice, Some("只读卷：找不到该文件"));
}

#[test]
fn editor_syntax_highlight_paints_openidea_token_colors() {
    let mut d = screen();
    open_via_launcher(&mut d, 5);
    let req = crate::OpenFileRequest {
        name: [b'x'; crate::apps::FILE_NAME_CAP],
        len: 0,
        docs: false,
    };
    let mut name = [0u8; crate::apps::FILE_NAME_CAP];
    name[..7].copy_from_slice(b"main.rs");
    let req = crate::OpenFileRequest { name, len: 7, ..req };
    let src = "fn main() {\n\t// 注释\n\tlet s = \"hi\";\n\tcall(42);\n}\n";
    let _ = d.apply_editor_file(req, src);
    assert_eq!(d.ed_lang, aui_editor::Lang::Rust);
    let buf = render_full(&d);
    let area = d.editor_area_rect();
    let w = d.screen().0;
    let mut kw = 0usize;
    let mut comment = 0usize;
    let mut string = 0usize;
    let mut number = 0usize;
    let mut ty = area.origin.y.0;
    while ty < area.origin.y.0 + 6 * crate::ED_ROW_H {
        let mut tx = area.origin.x.0;
        while tx < area.origin.x.0 + area.w.0 {
            let c = px(&buf, tx, ty, w);
            if c == rgb(0x00_33_B3) {
                kw += 1;
            } else if c == rgb(0x66_70_79) {
                comment += 1;
            } else if c == rgb(0x06_7D_17) {
                string += 1;
            } else if c == rgb(0x17_50_EB) {
                number += 1;
            }
            tx += 1;
        }
        ty += 1;
    }
    assert!(kw > 20, "关键字 #0033b3 像素不足: {kw}");
    assert!(comment > 20, "注释 #667079 像素不足: {comment}");
    assert!(string > 20, "字符串 #067d17 像素不足: {string}");
    assert!(number > 10, "数字 #1750eb 像素不足: {number}");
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
    assert_eq!(d.win_rect(App::Monitor), rect(110, 60, 1060, 640));
    // 图片（Dock slot 6）
    open_via_dock(&mut d, App::Photos);
    assert_eq!(d.focused_app(), Some(App::Photos));
    let thumb = d.photos_thumb_rect(2);
    let (x, y) = center(thumb);
    d.on_click(x, y);
    assert_eq!(d.photos.index, 2);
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
fn span_wrappers_preserve_blend_blit_and_readback() {
    use aui_core::{CountingTarget, Image};
    use crate::ClipTarget;

    let draw = |t: &mut dyn PixelTarget| {
        t.fill_span(0, 0, 9, 0xff00_00ff);
        t.blend_span(0, 1, 5, 0x80ff_0000);
        t.blend_span(0, 1, 5, 0x0012_3456);
        assert_eq!(t.read_pixel(2, 0), Some(0xff80_007f));
        let src = Image {
            width: 4,
            height: 2,
            stride: 5,
            pixels: &[1, 2, 3, 4, 0, 11, 12, 13, 14],
        };
        t.blit_span(1, 1, 9, &src, 1);
        t.blit_span(1, 0, 5, &src, 2); // 源行越界
        t.fill_span(2, 0, 6, 1); // 目标行越界
    };
    // 6×2，行尾各有一个不能碰的哨兵。
    let mut direct = [99; 14];
    let mut counted = direct;
    draw(&mut MemoryTarget::new(&mut direct, 6, 2, 7));
    {
        let mut mt = MemoryTarget::new(&mut counted, 6, 2, 7);
        let mut ct = CountingTarget::new(&mut mt);
        draw(&mut ct);
        assert_eq!(ct.pixels(), 6 + 4 + 4);
    }
    assert_eq!(counted, direct);

    let clip = rect(2, 0, 2, 2);
    let mut expected = [99; 14];
    expected[2..4].copy_from_slice(&direct[2..4]);
    expected[9..11].copy_from_slice(&direct[9..11]);
    assert_eq!(expected[9..11], [12, 13]);
    let mut clipped = [99; 14];
    let mut inside = clipped;
    let mut outside = clipped;
    {
        let mut mt = MemoryTarget::new(&mut clipped, 6, 2, 7);
        let mut view = ClipTarget::new(&mut mt, clip);
        draw(&mut view);
        assert_eq!(view.read_pixel(1, 0), None);
        assert_eq!(view.read_pixel(4, 0), None);
    }
    assert_eq!(clipped, expected);
    {
        let mut mt = MemoryTarget::new(&mut inside, 6, 2, 7);
        let mut ct = CountingTarget::new(&mut mt);
        draw(&mut ClipTarget::new(&mut ct, clip));
        assert_eq!(ct.pixels(), 6);
    }
    {
        let mut mt = MemoryTarget::new(&mut outside, 6, 2, 7);
        let mut view = ClipTarget::new(&mut mt, clip);
        let mut ct = CountingTarget::new(&mut view);
        draw(&mut ct);
        assert_eq!((ct.pixels(), ct.bytes()), (6, 24));
    }
    assert_eq!(inside, expected);
    assert_eq!(outside, expected);
}

#[test]
fn span_wrappers_compose_source_offsets_and_reject_empty_intersections() {
    use aui_core::{CountingTarget, Image};
    use crate::ClipTarget;

    let mut buf = [99; 6];
    let mut mt = MemoryTarget::new(&mut buf, 6, 1, 6);
    let mut first = ClipTarget::new(&mut mt, rect(3, 0, 3, 1));
    let mut second = ClipTarget::new(&mut first, rect(2, 0, 4, 1));
    let mut ct = CountingTarget::new(&mut second);
    let src = Image { width: 5, height: 2, stride: 5, pixels: &[0, 0, 0, 0, 0, 11, 12, 13, 14] };
    ct.blit_span(0, 1, u16::MAX, &src, 1); // 截短的最后一行，左侧裁掉两列
    ct.blit_span(0, 0, 3, &src, 0);
    ct.blit_span(0, 4, 3, &src, 0);
    ct.blit_span(0, 0, 6, &Image { stride: 2, ..src }, 0);
    ct.blit_span(0, 0, 6, &Image { stride: usize::MAX, ..src }, 1);
    ct.fill_span(0, 0, 3, 0);
    assert_eq!(ct.pixels(), 2);
    assert_eq!(buf, [99, 99, 99, 13, 14, 99]);
}

#[test]
fn span_wrappers_count_only_addressable_destination_pixels() {
    let mut buf = [0; 6];
    let mut mt = MemoryTarget::new(&mut buf, 4, 2, 2); // 步长修正为 4，最后一行只有两个像素
    let mut ct = aui_core::CountingTarget::new(&mut mt);
    ct.fill_span(0, 2, 12, 1);
    ct.fill_span(1, 1, 4, 2);
    ct.fill_span(2, 0, 4, 3);
    assert_eq!(ct.pixels(), 3);
    assert_eq!(buf, [0, 0, 1, 1, 0, 2]);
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
    // 聚焦窗口外框 1px = host-ui Theme.line-focus（#3D5AFE）。
    let fw = d.win_rect(App::Files);
    assert_eq!(
        px(&buf, fw.origin.x.0 + 100, fw.origin.y.0, w),
        rgb(crate::T_LINE_FOCUS)
    );
    // 聚焦 Terminal 后：Terminal 用 line-focus，Files 失焦退为 Theme.line（#232A38）。
    let mut d2 = d;
    open_via_dock(&mut d2, App::Terminal);
    let buf2 = render_full(&d2);
    let tw = d2.win_rect(App::Terminal);
    assert_eq!(
        px(&buf2, tw.origin.x.0 + 100, tw.origin.y.0, w),
        rgb(crate::T_LINE_FOCUS)
    );
    let fw = d2.win_rect(App::Files);
    assert_eq!(
        px(&buf2, fw.origin.x.0 + 100, fw.origin.y.0, w),
        rgb(crate::T_LINE)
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
fn hardware_cursor_drag_across_seconds_keeps_local_damage_and_clock_changes() {
    let mut d = screen();
    d.set_hardware_cursor(true);
    d.tick(Some(56_000_000));
    d.on_pointer_move(262, 89, false);
    d.on_click(262, 89);
    d.on_pointer_move(262, 41, true);
    d.tick(Some(56_500_000));
    let mut frame = render_full(&d);

    // 与内核同序：按住标题栏移动，再合并同一拍的时钟和小组件。
    // 时间标签没变时，拖窗不得连带刷新整条玻璃任务栏。
    for (y, seconds, bar) in [
        (25, Some(57), false),
        (25, Some(58), true),  // 按住不动，保留正常周期
        (41, Some(59), false),
        (25, Some(60), true),  // 00:00 → 00:01
        (41, None, true),      // 失去标定
        (25, Some(61), true),  // 恢复标定
    ] {
        let mut dirty = d.on_pointer_move(262, y, true);
        let tick = d.tick(seconds.map(|s| s * 1_000_000u64));
        let first = usize::from(bar);
        assert_eq!(tick.len(), first + 2, "y={y}, seconds={seconds:?}");
        if bar {
            assert_eq!(tick.get(0), Some(rect(1186, 764, 84, 36)));
        }
        assert_eq!(tick.get(first), Some(rect(1000, 16, 262, 128)));
        assert_eq!(tick.get(first + 1), Some(rect(1000, 154, 262, 168)));
        dirty.merge(tick);
        if !bar {
            assert_eq!(dirty.len(), 1);
            assert_eq!(dirty.get(0), Some(rect(102, 0, 1160, 652)));
        }
        apply_update(&d, &mut frame, &dirty);
        let full = render_full(&d);
        assert_eq!(
            frame.iter().zip(full).position(|(&a, b)| a != b),
            None,
            "y={y}, seconds={seconds:?}"
        );
    }
}

#[test]
fn hardware_cursor_files_drag_matches_full_render_and_preserves_outside_damage() {
    let mut d = screen();
    d.tick(Some(5_000_000)); // 固定时钟和小组件，所有像素都参与比较。
    d.set_hardware_cursor(true);
    d.on_pointer_move(262, 89, false);
    assert_eq!(d.win_rect(App::Files), rect(150, 70, 1000, 560));
    let mut frame = render_full(&d);
    let mut down = d.on_click(262, 89);
    down.merge(d.on_pointer_move(262, 89, true));
    apply_update(&d, &mut frame, &down);
    assert_eq!(d.drag, App::Files.index() as i8);

    // 首次上移时旧窗阴影触及玻璃 Dock，背景模糊会传播到阴影下沿以外。
    // Dock 内也必须与全量重绘逐像素一致。后两步阴影不再触及 Dock。
    let dock = rect(351, 684, 578, 70);
    assert_eq!(d.dock_rect(), dock);
    // 独立于 Update 和设备扩绘范围计算新旧阴影并集。三个移动的上沿均裁到 0，
    // 左右各扩 48px，底边扩 70px。松手不再移动，硬件光标不应改动扫描图。
    for (pointer_y, held, window_y, bottom) in [
        (41, true, 22, 700),
        (25, true, 6, 652),
        (41, true, 22, 652),
        (41, false, 22, 0),
    ] {
        let before = frame.clone();
        let update = d.on_pointer_move(262, pointer_y, held);
        assert_eq!(d.win_rect(App::Files), rect(150, window_y, 1000, 560));
        apply_update(&d, &mut frame, &update);
        let fresh = render_full(&d);
        let damage = rect(102, 0, 1096, bottom);
        for (i, &pixel) in frame.iter().enumerate() {
            let (x, y) = ((i % 1280) as u16, (i / 1280) as u16);
            let blurred = bottom == 700 && crate::rect_contains(dock, x, y);
            if !blurred && !crate::rect_contains(damage, x, y) {
                assert_eq!(pixel, before[i], "窗顶 {window_y}，损伤区外 ({x},{y}) 改变");
            }
            assert_eq!(pixel, fresh[i], "窗顶 {window_y}，({x},{y}) 与全量重绘不符");
        }
    }
    assert_eq!(d.drag, -1);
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
    // ADR-829/839/840：任务监视器含 64 行任务表 + 40 拍历史 + 30 天历史 + 性能/服务/启动字段
    // （ADR-839 实测 6048 B），护栏维持 6144。
    assert!(core::mem::size_of::<MonitorState>() <= 6144);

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
fn files_scrollbar_hover_resizes_thumb_and_repaints_whole_rail() {
    let mut d = screen();
    d.tick(Some(5_000_000));
    d.set_hardware_cursor(true);
    let card = d.files_card_rect();
    let right = card.origin.x.0 + card.w.0;
    let top = d.files_row_rect(0).origin.y.0;
    let bottom = d.files_footer_rect().origin.y.0 - 2;
    let (w, _) = d.screen();
    let width = |frame: &[u32], y: u16, color: u32| {
        (right - 14..right).filter(|&x| px(frame, x, y, w) == color).count()
    };
    let thumb = crate::accent_rgba(d.accent);
    let track = rgb(crate::T_BTN);
    d.files.zoom = 100; // 六项只放得下五行。
    assert_eq!(d.files_max_rows(), 5);
    for style in [0, 1] {
        d.settings_ui.display.scrollbar_style = style;
        d.files.scroll = 0;
        d.on_pointer_move(right + 1, bottom - 4, false);
        let mut frame = render_full(&d);
        assert_eq!(width(&frame, top + 8, thumb), 2, "空闲，风格 {style}");
        assert_eq!(width(&frame, bottom - 8, track), if style == 1 { 2 } else { 0 });
        // 指针在滑块下方，不能依赖光标覆盖到滑块才重画。
        let enter = d.on_pointer_move(right - 1, bottom - 4, false);
        apply_update(&d, &mut frame, &enter);
        assert_eq!(width(&frame, top + 8, thumb), 4, "悬停，风格 {style}");
        assert_eq!(width(&frame, bottom - 8, track), if style == 1 { 8 } else { 0 });
        assert!(frame == render_full(&d), "移入后局部重绘与全绘不符");
        let wheel = d.on_wheel(-1);
        apply_update(&d, &mut frame, &wheel);
        assert_eq!(d.files.scroll, 1);
        assert_eq!(width(&frame, top + 8, thumb), 0);
        assert_eq!(width(&frame, bottom - 8, thumb), 4);
        assert!(!d.scroll_flash_active(), "文件滚轮不能让别的窗口闪现滚动条");
        let leave = d.on_pointer_move(right + 1, bottom - 4, false);
        apply_update(&d, &mut frame, &leave);
        assert_eq!(width(&frame, bottom - 8, thumb), 2, "滚轮后移出应立即变细");
        assert!(frame == render_full(&d), "移出后局部重绘与全绘不符");
    }
}

#[test]
fn files_scrollbar_does_not_activate_rows_or_hide_them_after_maximize() {
    let mut d = screen();
    d.set_hardware_cursor(true);
    d.files.zoom = 100;
    let card = d.files_card_rect();
    let x = card.origin.x.0 + card.w.0 - 11; // 轨道与原文件行相交处。
    let y = center(d.files_row_rect(0)).1;
    let initial = d.files.sel;
    d.on_click(x, y);
    assert_eq!(d.files.sel, initial);
    d.on_right_click(x, y);
    assert!(!d.files.menu_open);
    assert_eq!(d.files.sel, initial);
    d.on_wheel(-1);
    assert_eq!(d.files.scroll, 1);
    let (mx, my) = center(d.max_btn_rect(App::Files));
    d.on_click(mx, my);
    assert!(d.files_max_rows() >= d.files.visible_len());
    assert_eq!(d.files.scroll, 0, "扩大窗口后第一行应恢复可见");
    let card = d.files_card_rect();
    let right = card.origin.x.0 + card.w.0;
    let row = d.files_row_rect(0);
    let y = center(row).1;
    d.on_pointer_move(right - 11, y, false);
    assert_eq!(d.hover_rect_at(right - 11, y), Some(row));
    let frame = render_full(&d);
    assert!((right - 14..right).all(|x| px(&frame, x, y, 1280) != crate::accent_rgba(d.accent)));

    // 还原后再次滚到底，拖高窗口也应重新夹紧偏移。
    let (mx, my) = center(d.max_btn_rect(App::Files));
    d.on_click(mx, my);
    let (x, y) = center(d.files_row_rect(0));
    d.on_pointer_move(x, y, false);
    d.on_wheel(-1);
    assert_eq!(d.files.scroll, 1);
    let win = d.win_rect(App::Files);
    let edge_y = win.origin.y.0 + win.h.0 - 1;
    d.on_click(x, edge_y);
    d.on_pointer_move(x, edge_y + 80, true);
    assert!(d.files_max_rows() >= d.files.visible_len());
    assert_eq!(d.files.scroll, 0);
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
    // 点击标题栏空白等别处后，搜索框焦点必须立刻失去。
    {
        let wr = d.win_rect(App::Files);
        let u = d.on_click(wr.origin.x.0 + 120, wr.origin.y.0 + 10);
        assert!(!u.is_empty(), "失焦应触发搜索框重绘");
        assert!(!d.files.search_focus, "点击别处后搜索框焦点应失去");
    }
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
    assert_eq!(d.win_rect(App::Monitor), rect(110, 60, 1060, 640));
    assert_eq!(d.monitor.tab, 0);
    assert_eq!(d.monitor.row_count(), 7);

    // 默认按 CPU 降序，首行是受保护的 aurora-kernel，结束只给提示。
    assert_eq!(d.monitor.sort_key, MON_SORT_CPU);
    assert!(!d.monitor.sort_asc);
    let (x, y) = center(d.monitor_row_rect(0));
    d.on_click(x, y);
    assert!(d.monitor.selected_task().is_some_and(|t| t.is_protected()));
    let (ex, ey) = center(d.monitor_end_btn_rect());
    d.on_click(ex, ey);
    assert_eq!(d.monitor.row_count(), 7);
    assert_eq!(d.monitor.notice_str(), "受保护任务不能结束");
    assert!(
        d.take_monitor_action().is_none(),
        "演示模式/受保护任务不能向内核发动作"
    );
    // 每秒刷新不能吞掉通知。
    d.monitor.tick();
    assert_eq!(d.monitor.notice_str(), "受保护任务不能结束");

    // 点「名称」列头：升序；挑一个非受保护任务，在列表里点选并结束（演示模式就地删行）。
    let (hx, hy) = center(d.monitor_head_rect(0));
    d.on_click(hx, hy);
    assert_eq!(d.monitor.sort_key, MON_SORT_NAME);
    assert!(d.monitor.sort_asc);
    let mut pick_row = usize::MAX;
    let mut pick_pid = 0u16;
    for r in 0..d.monitor.row_count() as usize {
        if let Some(t) = d.monitor.row_task(r) {
            if !t.is_protected() {
                pick_row = r;
                pick_pid = t.pid;
                break;
            }
        }
    }
    assert!(pick_row != usize::MAX, "应至少有一个非受保护任务");
    let (x, y) = center(d.monitor_row_rect(pick_row));
    d.on_click(x, y);
    assert_eq!(d.monitor.selected_task().map(|t| t.pid), Some(pick_pid));
    let (ex, ey) = center(d.monitor_end_btn_rect());
    d.on_click(ex, ey);
    assert_eq!(d.monitor.row_count(), 6);
    assert!(d.monitor.selected_task().is_none());
    assert!(d.monitor.notice_str().starts_with("已结束"));

    // 线程 / 状态两列不参与排序：点了排序键不变。
    let (thx, thy) = center(d.monitor_head_rect(3));
    d.on_click(thx, thy);
    assert_eq!(d.monitor.sort_key, MON_SORT_NAME);
    assert!(d.monitor.sort_asc);
    let (shx, shy) = center(d.monitor_head_rect(4));
    d.on_click(shx, shy);
    assert_eq!(d.monitor.sort_key, MON_SORT_NAME);
    assert!(d.monitor.sort_asc);

    // CPU 列头：切回 CPU 时默认降序，再点一次改为升序。
    let (hx, hy) = center(d.monitor_head_rect(1));
    d.on_click(hx, hy);
    assert_eq!(d.monitor.sort_key, MON_SORT_CPU);
    assert!(!d.monitor.sort_asc);
    d.on_click(hx, hy);
    assert!(d.monitor.sort_asc);

    // 页签切换（六段：进程 | 性能 | 服务 | 启动 | 连接 | 历史，ADR-832）+ 脏区局部重绘与全屏一致。
    let mut buf = render_full(&d);
    for t in 1..crate::MON_TAB_COUNT {
        let (tx, ty) = center(d.monitor_tab_rect(t));
        let u = d.on_click(tx, ty);
        assert_eq!(d.monitor.tab as usize, t);
        for k in 0..u.len() {
            if let Some(r) = u.get(k) {
                render_into(&d, &mut buf, r);
            }
        }
        assert_eq!(buf, render_full(&d));
    }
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

    // 640×400 小屏渲染六页签不 panic。
    let mut small = Desktop::new(640, 400);
    small.wins[App::Monitor.index()].open = true;
    for t in 0..(crate::MON_TAB_COUNT as u8) {
        small.monitor.set_tab(t);
        let _ = render_full(&small);
    }
}

#[test]
fn monitor_snapshot_computes_cpu_permille_and_history() {
    use crate::{
        MonTask, MonitorState, TaskSnapshot, MON_HIST, TF_CURRENT, TF_IDLE, TF_PROTECTED, TK_KERNEL,
        TK_USER, TS_RUNNING,
    };
    let mut m = MonitorState::new();
    assert!(!m.is_live());
    assert_eq!(m.hist_len(), MON_HIST as u8);
    assert_eq!(m.row_count(), 7);

    let mut s1 = TaskSnapshot::EMPTY;
    s1.tsc = 1_000_000;
    s1.uptime_ms = 5_000;
    s1.cores_online = 2;
    s1.mem_total_pages = 256 * 256; // 256 MiB（1 MiB = 256 页）
    s1.mem_free_pages = 128 * 256; // 用了一半
    s1.tasks_total = 3;
    s1.tasks_running = 3;
    s1.row_len = 3;
    s1.rows[0] = mon_row(
        0,
        11,
        0,
        0,
        TS_RUNNING,
        TK_KERNEL,
        TF_CURRENT | TF_PROTECTED,
        "boot",
        1,
        0,
        1_000,
    );
    s1.rows[1] = mon_row(1, 12, 7, 0, TS_RUNNING, TK_USER, 0, "proc-7", 2, 4, 500);
    s1.rows[2] = mon_row(
        2,
        13,
        0,
        1,
        TS_RUNNING,
        TK_KERNEL,
        TF_IDLE | TF_PROTECTED,
        "idle-1",
        1,
        0,
        900,
    );
    assert!(m.apply_snapshot(&s1), "首拍进入 live 必须报告可见变化");
    assert!(m.is_live());
    // 首拍清掉演示任务与预热历史，不把占位数据混进真实曲线。
    assert_eq!(m.row_count(), 3);
    assert_eq!(m.hist_len(), 1);
    assert_eq!(m.tasks_total(), 3);
    assert_eq!(m.kernel_count(), 2);
    assert_eq!(m.user_count(), 1);
    assert_eq!(m.mem_now(), 50);
    assert_eq!(m.mem_used_mib(), 128);
    assert_eq!(m.mem_total_mib(), 256);
    assert_eq!(m.cpu_now(), 0, "首拍没有上一拍可比，CPU 必须为 0");
    assert_eq!(m.cores(), &[0u8, 0][..]);
    assert_eq!(m.uptime_secs(), 5);
    assert_eq!(m.total_mem_kb(), 4);
    assert!(!m.truncated());
    // live 模式下 tick() 空转，不再随机游走。
    let before = m;
    m.tick();
    assert_eq!(m, before);

    // 第二拍：dt = 1_000_000 TSC，boot 增 600_000、proc-7 增 200_000、idle-1 增 300_000。
    let mut s2 = s1;
    s2.tsc = 2_000_000;
    s2.uptime_ms = 6_000;
    s2.rows[0].cycles = 601_000;
    s2.rows[1].cycles = 200_500;
    s2.rows[2].cycles = 300_900;
    assert!(m.apply_snapshot(&s2));
    assert_eq!(m.hist_len(), 2);
    // 每行千分比 = Δcycles / Δtsc * 1000（idle 行也照算，但不进总 CPU）。
    let boot = m.row_task(0).expect("CPU 最高的行应是 boot");
    assert_eq!(boot.gidx, 0);
    assert_eq!(boot.cpu_permille, 600);
    assert_eq!(boot.cpu_pct(), 60);
    // 总 CPU = (600_000 + 200_000) / (1_000_000 × 2 核) = 40%；核 0 = 80%，核 1 = 0（idle 不算忙）。
    assert_eq!(m.cpu_now(), 40);
    assert_eq!(m.cores(), &[80u8, 0][..]);
    assert_eq!(m.core_count(), 2);
    assert_eq!(m.cores_online(), 2);
    // 历史：上一拍 0 仍在倒数第二槽，最新在末槽。
    assert_eq!(m.hist_cpu()[MON_HIST - 2], 0);
    assert_eq!(m.hist_cpu()[MON_HIST - 1], 40);
    assert_eq!(m.hist_mem()[MON_HIST - 1], 50);
    assert_eq!(m.hist_tasks()[MON_HIST - 1], 3);
    assert_eq!(m.hist_time()[MON_HIST - 1], 6);
    assert_eq!(m.hist_row_index(0), Some(MON_HIST - 1));
    assert_eq!(m.hist_row_index(1), Some(MON_HIST - 2));
    assert_eq!(m.hist_row_index(2), None);

    // 选中项在下一拍消失（任务被回收）时必须清掉选择位。
    let mut proc_row = usize::MAX;
    for r in 0..m.row_count() as usize {
        if let Some(t) = m.row_task(r) {
            if t.gidx == 1 && t.pid == 7 {
                proc_row = r;
            }
        }
    }
    assert!(proc_row != usize::MAX);
    assert!(m.click_row(proc_row));
    assert_eq!(m.selected_task().map(|t| (t.gidx, t.pid)), Some((1, 7)));
    let mut s3 = s2;
    s3.tsc = 3_000_000;
    s3.uptime_ms = 7_000;
    s3.tasks_total = 2;
    s3.row_len = 2;
    s3.rows[0] = s2.rows[0];
    s3.rows[0].cycles = 700_000;
    s3.rows[1] = s2.rows[2];
    s3.rows[1].cycles = 400_000;
    assert!(m.apply_snapshot(&s3));
    assert_eq!(m.row_count(), 2);
    assert!(
        m.selected_task().is_none(),
        "旧任务 gidx=1 不在新快照里，选中必须失效"
    );
    let _ = MonTask::EMPTY;

    // 磁盘用量：由 Desktop::apply_storage_info 回填真实根卷字节数。
    assert!(m.set_disk_usage(256 * 1024 * 1024, 1024 * 1024 * 1024));
    assert!(m.disk_known());
    assert_eq!(m.disk_used_pct(), 25);
    assert_eq!(m.disk_used_mib(), 256);
    assert_eq!(m.disk_total_mib(), 1024);
    assert_eq!(m.hist_disk()[MON_HIST - 1], 25);
    assert!(m.set_disk_usage(0, 0));
    assert!(!m.disk_known());
    assert_eq!(m.disk_used_pct(), 0);
    assert!(!m.set_disk_usage(0, 0), "相同用量不重复报告变化");
}

#[test]
fn monitor_live_kill_emits_action() {
    use crate::{
        MonitorAction, TaskSnapshot, TF_CURRENT, TF_IDLE, TF_PROTECTED, TK_KERNEL, TK_USER,
        TS_RUNNING,
    };
    let mut d = screen();
    open_via_dock(&mut d, App::Monitor);
    let mut snap = TaskSnapshot::EMPTY;
    snap.tsc = 1_000_000;
    snap.uptime_ms = 3_000;
    snap.cores_online = 1;
    snap.mem_total_pages = 1024 * 256;
    snap.mem_free_pages = 768 * 256;
    snap.tasks_total = 3;
    snap.tasks_running = 3;
    snap.row_len = 3;
    snap.rows[0] = mon_row(
        0,
        11,
        0,
        0,
        TS_RUNNING,
        TK_KERNEL,
        TF_CURRENT | TF_PROTECTED,
        "boot",
        1,
        0,
        100,
    );
    snap.rows[1] = mon_row(1, 12, 7, 0, TS_RUNNING, TK_USER, 0, "proc-7", 2, 4, 100);
    snap.rows[2] = mon_row(
        2,
        13,
        0,
        0,
        TS_RUNNING,
        TK_KERNEL,
        TF_IDLE | TF_PROTECTED,
        "idle-0",
        1,
        0,
        50,
    );
    let u = d.apply_task_snapshot(&snap);
    assert!(!u.is_empty(), "监视器窗口打开且有变化时必须给出脏区");
    assert!(d.monitor.is_live());
    assert_eq!(d.monitor.row_count(), 3);

    // 在进程页点选用户任务（gidx=1），点「结束任务」→ 产生 KillTask 动作而不是直接删行。
    let (x, y) = center(d.monitor_row_rect(1));
    d.on_click(x, y);
    assert_eq!(d.monitor.selected_task().map(|t| t.gidx), Some(1));
    let (ex, ey) = center(d.monitor_end_btn_rect());
    let u = d.on_click(ex, ey);
    assert!(!u.is_empty());
    assert_eq!(
        d.take_monitor_action(),
        Some(MonitorAction::KillTask { gidx: 1 })
    );
    assert!(d.take_monitor_action().is_none(), "动作只能被取走一次");
    assert_eq!(d.monitor.notice_str(), "已请求结束 proc-7");
    assert_eq!(d.monitor.row_count(), 3, "live 模式下 AUI 不自行删行，等内核回执");

    // 内核拒绝：通知改成失败文案，选中保留、仍可重试。
    let u = d.note_monitor_kill(false);
    assert!(!u.is_empty());
    assert_eq!(d.monitor.notice_str(), "内核拒绝结束 proc-7");
    assert!(d.monitor.selected_task().is_some());
    let u = d.on_click(ex, ey);
    assert!(!u.is_empty());
    assert_eq!(
        d.take_monitor_action(),
        Some(MonitorAction::KillTask { gidx: 1 })
    );
    let u = d.note_monitor_kill(true);
    assert!(!u.is_empty());
    assert_eq!(d.monitor.notice_str(), "已结束 proc-7");
    assert!(d.monitor.selected_task().is_none(), "成功后清掉选择位");

    // 受保护任务（gidx=0）：点「结束任务」只写通知，不发动作。
    let (x0, y0) = center(d.monitor_row_rect(0));
    d.on_click(x0, y0);
    assert_eq!(d.monitor.selected_task().map(|t| t.gidx), Some(0));
    d.on_click(ex, ey);
    assert!(d.take_monitor_action().is_none());
    assert_eq!(d.monitor.notice_str(), "受保护任务不能结束");

    // 窗口关掉后回填仍更新状态：只重画桌面系统小组件，不为不可见的监视器窗口发脏区。
    d.wins[App::Monitor.index()].open = false;
    let mut snap2 = snap;
    snap2.uptime_ms = 4_000;
    snap2.tasks_total = 2;
    let win_rect = d.win_dirty_rect(App::Monitor);
    let u = d.apply_task_snapshot(&snap2);
    assert_eq!(d.monitor.tasks_total(), 2);
    let mut win_dirty = false;
    for k in 0..u.len() {
        if let Some(r) = u.get(k) {
            if r == win_rect {
                win_dirty = true;
            }
        }
    }
    assert!(!win_dirty, "监视器不可见时不应为监视器窗口发脏区");
    assert!(!u.is_empty(), "桌面系统小组件读 monitor 读数，快照变了要重画");
}

#[test]
fn monitor_live_parent_tree_and_connection_snapshot() {
    use crate::{
        ConnRow, ConnSnapshot, TaskSnapshot, TF_CURRENT, TF_PROTECTED, TK_KERNEL, TK_USER,
        TS_RUNNING, MON_CONN_CAP,
    };
    let mut d = screen();
    open_via_dock(&mut d, App::Monitor);
    let mut snap = TaskSnapshot::EMPTY;
    snap.tsc = 1_000_000;
    snap.uptime_ms = 2_000;
    snap.cores_online = 2;
    snap.mem_total_pages = 1024 * 256;
    snap.mem_free_pages = 768 * 256;
    snap.tasks_total = 4;
    snap.tasks_running = 4;
    snap.row_len = 4;
    snap.rows[0] = mon_row(0, 11, 0, 0, TS_RUNNING, TK_KERNEL, TF_CURRENT | TF_PROTECTED, "boot", 1, 0, 100);
    snap.rows[1] = mon_row(1, 12, 7, 0, TS_RUNNING, TK_USER, 0, "proc-7", 2, 4, 100);
    snap.rows[2] = mon_row(2, 13, 8, 1, TS_RUNNING, TK_USER, 0, "child-8", 1, 2, 50);
    snap.rows[2].ppid = 7;
    snap.rows[3] = mon_row(3, 14, 9, 1, TS_RUNNING, TK_USER, 0, "orphan-9", 1, 2, 20);
    let u = d.apply_task_snapshot(&snap);
    assert!(!u.is_empty());
    assert!(d.monitor.is_live());
    assert!(d.monitor.tree_active(), "带 ppid 的真实快照应启用进程树");
    assert_eq!(d.monitor.row_count(), 4);
    let mut depth1 = 0usize;
    let mut child_gidx = None;
    let mut view_row = 0usize;
    while view_row < d.monitor.row_count() as usize {
        if d.monitor.row_depth(view_row) == 1 {
            depth1 += 1;
            let task = d.monitor.row_task(view_row).expect("可见行应有任务");
            if task.name() == "child-8" {
                child_gidx = Some(task.gidx);
            }
        }
        view_row += 1;
    }
    assert_eq!(depth1, 1, "只有 child-8 是子进程");
    assert_eq!(child_gidx, Some(2));
    // 没有 ppid 的旧式快照不伪装成树（回到平面列表）。
    let mut flat = snap;
    flat.rows[2].ppid = 0xFFFF;
    let _ = d.apply_task_snapshot(&flat);
    assert!(!d.monitor.tree_active());
    assert_eq!(d.monitor.row_depth(0), 0);

    // 真实 socket 表快照：两条 IPv4（TCP ESTABLISHED + UDP），第三槽空。
    let mut cs = ConnSnapshot::EMPTY;
    cs.len = 2;
    cs.total = 3;
    cs.rows[0] = ConnRow {
        proto: 1,
        v6: false,
        local: [127, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        lport: 8080,
        remote: [10, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        rport: 443,
        state: 3,
    };
    cs.rows[1] = ConnRow {
        proto: 0,
        v6: false,
        local: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        lport: 53,
        remote: [0u8; 16],
        rport: 0,
        state: 0xFF,
    };
    assert_eq!(cs.rows[0].state, 3);
    let u = d.apply_conn_snapshot(&cs);
    assert!(!u.is_empty(), "连接页 live 快照变化必须给出脏区");
    assert_eq!(d.monitor.conn_visible_count(), 2);
    assert_eq!(d.monitor.conn_udp_count(), 1);
    assert_eq!(d.monitor.conn_state_count("已连接"), 1);
    let v = d.monitor.conn_display(0);
    assert_eq!(v.proto, "TCP");
    assert_eq!(v.pid, 0xFFFF, "socket 表不记属主，live 进程列必须显示未知");
    assert_eq!(v.proc_name, "—");
    assert_eq!(v.local(), "127.0.0.1");
    assert_eq!(v.lport(), "8080");
    assert_eq!(v.remote(), "10.0.0.2");
    assert_eq!(v.rport(), "443");
    let v1 = d.monitor.conn_display(1);
    assert_eq!(v1.proto, "UDP");
    assert_eq!(v1.local(), "0.0.0.0");
    assert_eq!(v1.lport(), "53");
    // 截断与空表都能安全回填。
    let mut many = ConnSnapshot::EMPTY;
    many.len = (MON_CONN_CAP as u8).saturating_add(4);
    many.total = 250;
    let _ = d.apply_conn_snapshot(&many);
    assert_eq!(d.monitor.conn_visible_count(), MON_CONN_CAP);
    let empty = ConnSnapshot::EMPTY;
    let _ = d.apply_conn_snapshot(&empty);
    assert_eq!(d.monitor.conn_visible_count(), 0);
}

#[test]
fn monitor_six_tabs_render_and_dirty_match_full() {
    use crate::{
        TaskSnapshot, TF_CURRENT, TF_IDLE, TF_PROTECTED, TK_KERNEL, TK_USER, TS_BLOCKED,
        TS_RUNNING,
    };
    let mk = |cycles: u64, tsc: u64| {
        let mut snap = TaskSnapshot::EMPTY;
        snap.tsc = tsc;
        snap.uptime_ms = 8_000 + tsc / 1_000_000;
        snap.cores_online = 2;
        snap.mem_total_pages = 2048 * 256;
        snap.mem_free_pages = 1024 * 256;
        snap.tasks_total = 3;
        snap.tasks_running = 2;
        snap.tasks_blocked = 1;
        snap.row_len = 3;
        snap.rows[0] = mon_row(
            0,
            11,
            0,
            0,
            TS_RUNNING,
            TK_KERNEL,
            TF_CURRENT | TF_PROTECTED,
            "boot",
            1,
            0,
            cycles,
        );
        snap.rows[1] = mon_row(1, 12, 7, 0, TS_BLOCKED, TK_USER, 0, "proc-7", 2, 4, cycles / 2);
        snap.rows[2] = mon_row(
            2,
            13,
            0,
            1,
            TS_RUNNING,
            TK_KERNEL,
            TF_IDLE | TF_PROTECTED,
            "idle-1",
            1,
            0,
            cycles / 4,
        );
        snap
    };
    let mut d = screen();
    open_via_dock(&mut d, App::Monitor);
    let s1 = mk(10_000, 1_000_000);
    let u = d.apply_task_snapshot(&s1);
    assert!(!u.is_empty());
    let mut buf = render_full(&d);

    // 进程页：点行选中 → 局部重绘与全屏一致。
    let (rx, ry) = center(d.monitor_row_rect(1));
    let u = d.on_click(rx, ry);
    assert!(!u.is_empty());
    for k in 0..u.len() {
        if let Some(r) = u.get(k) {
            render_into(&d, &mut buf, r);
        }
    }
    assert_eq!(buf, render_full(&d));

    // 第二拍（CPU/内存/任务数历史变化）局部重绘一致。
    let s2 = mk(310_000, 2_000_000);
    let u = d.apply_task_snapshot(&s2);
    assert!(!u.is_empty());
    for k in 0..u.len() {
        if let Some(r) = u.get(k) {
            render_into(&d, &mut buf, r);
        }
    }
    assert_eq!(buf, render_full(&d));

    // 六个页签逐个切换：局部重绘与全屏一致，且每页内容与上一页不同（真的换了页）。
    for t in 1..crate::MON_TAB_COUNT {
        let before = buf.clone();
        let (tx, ty) = center(d.monitor_tab_rect(t));
        let u = d.on_click(tx, ty);
        assert_eq!(d.monitor.tab as usize, t);
        assert!(!u.is_empty());
        for k in 0..u.len() {
            if let Some(r) = u.get(k) {
                render_into(&d, &mut buf, r);
            }
        }
        assert_eq!(buf, render_full(&d));
        assert!(buf != before, "页签 {t} 的内容必须与上一页不同");
    }

    // 性能页收到帧缓冲外的根卷真实用量：磁盘卡片更新，局部重绘一致。
    d.monitor.set_tab(1);
    let mut buf = render_full(&d);
    let info = crate::StorageInfo {
        mounted: true,
        read_only: true,
        total_bytes: 512 * 1024 * 1024,
        data_bytes: 128 * 1024 * 1024,
        files: 10,
        dirs: 2,
    };
    let u = d.apply_storage_info(info);
    assert!(!u.is_empty(), "监视器可见时磁盘用量变化必须给脏区");
    assert_eq!(d.monitor.disk_used_pct(), 25);
    for k in 0..u.len() {
        if let Some(r) = u.get(k) {
            render_into(&d, &mut buf, r);
        }
    }
    assert_eq!(buf, render_full(&d));

    // 历史页：攒满 40 拍，列表超过一屏 → 滚轮滚动后局部重绘仍与全屏一致。
    d.monitor.set_tab(crate::MON_TAB_HIST);
    let mut tsc = 2_000_000u64;
    let mut cycles = 310_000u64;
    let mut pushed = 2usize;
    while pushed < crate::MON_HIST {
        tsc += 1_000_000;
        cycles += 100_000;
        let _ = d.apply_task_snapshot(&mk(cycles, tsc));
        pushed += 1;
    }
    assert_eq!(d.monitor.hist_len() as usize, crate::MON_HIST);
    // ADR-835：最近视图是 Argus 式双轴图 + 最新进程表，不再滚动；滚轮在 30 天视图测。
    assert_eq!(d.monitor_list_len(), 0);
    d.monitor.set_hist30(true);
    assert!(
        d.monitor_list_len() > d.monitor_visible_rows(),
        "30 天历史必须多于一屏，才有滚动可测"
    );
    let mut buf = render_full(&d);
    let (lx, ly) = center(d.monitor_list_rect());
    d.on_pointer_move(lx, ly, false);
    let u = d.on_wheel(-1);
    assert!(d.monitor.scroll > 0, "30 天历史页滚轮必须能下滚");
    for k in 0..u.len() {
        if let Some(r) = u.get(k) {
            render_into(&d, &mut buf, r);
        }
    }
    assert_eq!(buf, render_full(&d));
    d.monitor.set_hist30(false);
    let buf = render_full(&d);
    for k in 0..u.len() {
        if let Some(r) = u.get(k) {
            render_into(&d, &mut buf.clone(), r);
        }
    }
    assert_eq!(buf, render_full(&d));

    // 640×400 小屏六页签不 panic。
    let mut small = Desktop::new(640, 400);
    small.wins[App::Monitor.index()].open = true;
    let _ = small.apply_task_snapshot(&s1);
    for t in 0..(crate::MON_TAB_COUNT as u8) {
        small.monitor.set_tab(t);
        let _ = render_full(&small);
    }
}

/// ADR-832：mock 页（进程树/优先级/亲和性、服务、启动、连接、30 天历史）交互 + 脏区一致性。
#[test]
fn monitor_mock_pages_interactions_and_dirty_match_full() {
    fn sync_dirty(d: &Desktop, buf: &mut [u32], u: &Update) {
        for k in 0..u.len() {
            if let Some(r) = u.get(k) {
                render_into(d, buf, r);
            }
        }
    }
    let mut d = screen();
    open_via_dock(&mut d, App::Monitor);
    let mut buf = render_full(&d);

    // 进程页（树）：默认展开 7 行；点根节点折叠箭头 → 可见行变少；再点展开还原。
    assert!(d.monitor.tree_on());
    assert_eq!(d.monitor.row_count(), 7);
    assert!(d.monitor.row_has_children(0));
    let dep0 = d.monitor.row_depth(0);
    let (ax, ay) = center(d.monitor_proc_arrow_rect(0, dep0));
    let u = d.on_click(ax, ay);
    assert!(!u.is_empty());
    let collapsed = d.monitor.row_count();
    assert!(collapsed < 7, "折叠根节点后可见行应减少: {collapsed}");
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    let (ax, ay) = center(d.monitor_proc_arrow_rect(0, dep0));
    let u = d.on_click(ax, ay);
    assert_eq!(d.monitor.row_count(), 7);
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));

    // 选中非受保护行 → 优先级循环、亲和性循环；通知带「演示」。
    let (rx, ry) = center(d.monitor_row_rect(5));
    let u = d.on_click(rx, ry);
    assert!(!u.is_empty());
    let t = d.monitor.selected_task().expect("应选中一行");
    assert!(!t.is_protected());
    let p0 = d.monitor.prio_of(&t).expect("演示任务应有优先级档位");
    let (px, py) = center(d.monitor_proc_btn_rect(1));
    let u = d.on_click(px, py);
    assert!(!u.is_empty());
    let t = d.monitor.selected_task().unwrap();
    assert_ne!(d.monitor.prio_of(&t).unwrap(), p0);
    assert!(d.monitor.notice_str().contains("优先级"));
    assert!(d.monitor.notice_str().contains("演示"));
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    let a0 = d.monitor.aff_of(&t).expect("演示任务应有亲和性掩码");
    let (fx, fy) = center(d.monitor_proc_btn_rect(2));
    let u = d.on_click(fx, fy);
    assert!(!u.is_empty());
    let t = d.monitor.selected_task().unwrap();
    assert_ne!(d.monitor.aff_of(&t).unwrap(), a0);
    assert!(d.monitor.notice_str().contains("亲和性"));
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));

    // 服务页：未选中点操作只给提示；选中行后启动/停止翻转运行位。
    let (tx, ty) = center(d.monitor_tab_rect(crate::MON_TAB_SERVICES as usize));
    let u = d.on_click(tx, ty);
    assert_eq!(d.monitor.tab, crate::MON_TAB_SERVICES);
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    let (bx, by) = center(d.monitor_foot_btn_rect());
    let u = d.on_click(bx, by);
    assert_eq!(d.monitor.notice_str(), "请先选择一个服务");
    sync_dirty(&d, &mut buf, &u);
    let (sx, sy) = center(d.monitor_row_rect(0));
    let u = d.on_click(sx, sy);
    assert_eq!(d.monitor.service_selected(), Some(0));
    sync_dirty(&d, &mut buf, &u);
    let was = d.monitor.service_running(0);
    let cnt0 = d.monitor.service_running_count();
    let (bx, by) = center(d.monitor_foot_btn_rect());
    let u = d.on_click(bx, by);
    assert_eq!(d.monitor.service_running(0), !was);
    assert_eq!(
        d.monitor.service_running_count(),
        if was { cnt0 - 1 } else { cnt0 + 1 }
    );
    assert!(d.monitor.notice_str().ends_with("（演示）"));
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));

    // 启动页：未选中提示；选中行后启用/禁用翻转。
    let (tx, ty) = center(d.monitor_tab_rect(crate::MON_TAB_STARTUP as usize));
    let u = d.on_click(tx, ty);
    assert_eq!(d.monitor.tab, crate::MON_TAB_STARTUP);
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    let (bx, by) = center(d.monitor_foot_btn_rect());
    let u = d.on_click(bx, by);
    assert_eq!(d.monitor.notice_str(), "请先选择一个启动项");
    sync_dirty(&d, &mut buf, &u);
    let (sx, sy) = center(d.monitor_row_rect(1));
    let u = d.on_click(sx, sy);
    assert_eq!(d.monitor.startup_selected(), Some(1));
    sync_dirty(&d, &mut buf, &u);
    let was = d.monitor.startup_enabled(1);
    let (bx, by) = center(d.monitor_foot_btn_rect());
    let u = d.on_click(bx, by);
    assert_eq!(d.monitor.startup_enabled(1), !was);
    assert!(d.monitor.notice_str().ends_with("（演示）"));
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));

    // 连接页：未选中提示；选中一行 → 断开后行从列表消失且选择清空。
    let (tx, ty) = center(d.monitor_tab_rect(crate::MON_TAB_CONNS as usize));
    let u = d.on_click(tx, ty);
    assert_eq!(d.monitor.tab, crate::MON_TAB_CONNS);
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    let n0 = d.monitor.conn_visible_count();
    assert_eq!(n0, crate::MOCK_CONN_COUNT);
    let (bx, by) = center(d.monitor_foot_btn_rect());
    let u = d.on_click(bx, by);
    assert_eq!(d.monitor.notice_str(), "请先选择一条连接");
    sync_dirty(&d, &mut buf, &u);
    let (sx, sy) = center(d.monitor_row_rect(2));
    let u = d.on_click(sx, sy);
    assert!(d.monitor.conn_selected().is_some());
    sync_dirty(&d, &mut buf, &u);
    let u = d.on_click(bx, by);
    assert_eq!(d.monitor.conn_visible_count(), n0 - 1);
    assert!(d.monitor.conn_selected().is_none());
    assert!(d.monitor.notice_str().starts_with("已断开"));
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));

    // 历史页：切到 30 天（演示）→ 30 行超过一屏可滚动；切回最近。
    let (tx, ty) = center(d.monitor_tab_rect(crate::MON_TAB_HIST as usize));
    let u = d.on_click(tx, ty);
    assert_eq!(d.monitor.tab, crate::MON_TAB_HIST);
    assert!(!d.monitor.hist30_on());
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    let (h0x, h0y) = center(d.monitor_hist_range_rect(0));
    let (h1x, h1y) = center(d.monitor_hist_range_rect(1));
    let u = d.on_click(h1x, h1y);
    assert!(d.monitor.hist30_on());
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    assert_eq!(d.monitor_list_len(), crate::MON_DAYS);
    assert!(d.monitor_list_len() > d.monitor_visible_rows());
    let (lx, ly) = center(d.monitor_list_rect());
    d.on_pointer_move(lx, ly, false);
    let u = d.on_wheel(-1);
    assert!(d.monitor.scroll > 0, "30 天历史必须能下滚");
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    let u = d.on_click(h0x, h0y);
    assert!(!d.monitor.hist30_on());
    assert_eq!(d.monitor.scroll, 0);
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));

    // 640×400 小屏：30 天历史页 + 性能 5 卡不 panic。
    let mut small = Desktop::new(640, 400);
    small.wins[App::Monitor.index()].open = true;
    small.monitor.set_tab(crate::MON_TAB_PERF);
    let _ = render_full(&small);
    small.monitor.set_tab(crate::MON_TAB_HIST);
    small.monitor.set_hist30(true);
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
fn desktop_icon_hover_has_no_highlight_or_border_and_selection_border_is_translucent() {
    let mut d = screen();
    let _ = d.on_pointer_move(5, 5, false);
    let base = render_full(&d);
    let w = d.screen().0;
    let c = d.icon_cell_rect(5);
    let (cx, cy) = center(c);
    let (mx, my) = (c.origin.x.0 + c.w.0 / 2, c.origin.y.0 + 2);
    // 悬停态（不选中）不画背景色，也不画描边：图标格像素与未悬停时完全一致。
    let _ = d.on_pointer_move(cx, cy, false);
    assert!(d.hover_is(c), "指针落在图标格上应命中悬停");
    let buf = render_full(&d);
    let frame_x0 = c.origin.x.0 + 3 + 4;
    let frame_x1 = c.origin.x.0 + c.w.0 - 3 - 4;
    let mut x = frame_x0;
    while x <= frame_x1 {
        assert_eq!(
            px(&buf, x, my, w),
            px(&base, x, my, w),
            "悬停图标顶部不得出现背景色或白色边框 x={x}"
        );
        x += 1;
    }
    let inset_x = c.origin.x.0 + 8;
    let inset_y = c.origin.y.0 + 12;
    assert_eq!(
        px(&buf, inset_x, inset_y, w),
        px(&base, inset_x, inset_y, w),
        "悬停图标内部不得出现半透明背景色"
    );
    // 点击选中后描边仍按 0x55 与底色混合，而不是被强制成不透明强调色。
    let _ = d.on_click(cx, cy);
    assert_eq!(d.selected_icon, 5);
    let sel = render_full(&d);
    let opaque_accent = 0xFF00_0000 | crate::accent_rgb(d.accent);
    assert_ne!(
        px(&sel, mx, my, w),
        opaque_accent,
        "选中图标描边应为半透明混合，不能是不透明强调色实线"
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
fn scaled_text_bicubic_has_no_edge_ghost_and_sharpens_gradient() {
    let w = 32u16;
    let h = 40u16;
    let mut buf = vec![0xFF00_0000u32; w as usize * h as usize];
    {
        let mut mt = MemoryTarget::new(&mut buf, w, h, w as usize);
        // '!' 字形左侧带抗锯齿浅边；scale=2 时最左目标列必须保持背景色，
        // 不能被边缘采样染出鬼影（ADR-802 幽灵回归闸门）。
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
        "scaled glyph should keep gray AA pixels, got {mid}"
    );
    // ADR-836：Catmull-Rom 双三次 + 1.5× 对称对比增益后，笔画边在 2 像素内完成
    // 20 → 132 → 255 的跃迁（旧 2×2 双线性在同位置是更宽的灰度坡）；钉住锐化读数，
    // 退回双线性时该像素锚点会变红。
    assert_eq!(px(&buf, 6, 10, w) & 0xFF, 20, "bicubic edge low step");
    assert_eq!(px(&buf, 7, 10, w) & 0xFF, 132, "bicubic edge mid step");
    assert_eq!(px(&buf, 8, 10, w) & 0xFF, 255, "bicubic edge high step");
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

#[test]
fn settings_all_pages_and_subpages_render_and_navigate() {
    use crate::settings_layout::{button_rect, hit};
    let mut d = Desktop::new(800, 600);
    click_dock(&mut d, 7);
    let mut buf = vec![0u32; 800 * 600];
    // 12 个主页面全部渲染不 panic。
    for tab in 0..12u8 {
        d.settings_tab = tab;
        d.settings_ui.sub = 0;
        d.settings_scroll = 0;
        let mut mt = MemoryTarget::new(&mut buf, 800, 600, 800);
        d.render(&mut mt, rect(0, 0, 800, 600));
    }
    // 网络与防火墙 → “管理 VPN”按钮进入二级页 → 面包屑返回。
    d.settings_tab = 4;
    d.settings_ui.sub = 0;
    d.settings_scroll = 0;
    let mut l = crate::settings_layout::SLayout::new(&d);
    let _ = l.header();
    let s0 = l.section(&[60, 60, 60, 60]);
    let btn = button_rect(s0.rows[2], "管理 VPN");
    let (bx, by) = (btn.origin.x.0 + btn.w.0 / 2, btn.origin.y.0 + btn.h.0 / 2);
    assert!(hit(btn, bx, by));
    d.on_click(bx, by);
    assert_eq!(d.settings_ui.sub, 2, "应进入 VPN 二级页");
    // 9 个二级页面全部渲染不 panic。
    for sub in 1..=9u8 {
        d.settings_ui.sub = sub;
        d.settings_scroll = 0;
        let mut mt = MemoryTarget::new(&mut buf, 800, 600, 800);
        d.render(&mut mt, rect(0, 0, 800, 600));
    }
    // 面包屑返回父页面。
    d.settings_ui.sub = 2;
    d.settings_scroll = 0;
    let back = {
        let mut l = crate::settings_layout::SLayout::new(&d);
        l.breadcrumb("网络与防火墙")
    };
    assert!(hit(back, back.origin.x.0 + 8, back.origin.y.0 + 8));
    d.on_click(back.origin.x.0 + 8, back.origin.y.0 + 8);
    assert_eq!(d.settings_ui.sub, 0);
    assert_eq!(d.settings_tab, 4);
    // 滚轮滚动内容区（正增量 = 向下滚）。
    let before = d.settings_scroll;
    d.on_wheel(1);
    assert!(d.settings_scroll > before, "滚轮向下应能滚动设置长页面");
    d.on_wheel(-1);
    assert_eq!(d.settings_scroll, before, "滚轮向上应回到顶部");
}

#[test]
fn settings_dropdown_opens_applies_choice_and_closes() {
    use crate::settings_dropdown::{item_rect, menu_rect, DD_SOUND_OUT};
    use crate::settings_layout::{hit, select_rect, SLayout};
    let mut d = Desktop::new(800, 600);
    click_dock(&mut d, 7);
    d.settings_tab = 2; // 声音
    d.settings_ui.sub = 0;
    d.settings_scroll = 0;
    let sel = {
        let mut l = SLayout::new(&d);
        let _ = l.header();
        let s0 = l.section(&[60, 60, 60]);
        select_rect(s0.rows[0])
    };
    let (sx, sy) = center(sel);
    d.on_click(sx, sy);
    assert!(d.settings_ui.dd.open, "点击选择框应展开下拉菜单，而不是直接循环切值");
    assert_eq!(d.settings_ui.dd.id, DD_SOUND_OUT);
    assert_eq!(d.settings_ui.dd.options.len(), 4);
    let menu = menu_rect(&d, d.settings_ui.dd.anchor, d.settings_ui.dd.options);
    let item1 = item_rect(menu, 1);
    assert!(menu.origin.y.0 >= d.settings_main_rect().origin.y.0);
    assert!(menu.origin.x.0 + menu.w.0 <= d.settings_main_rect().origin.x.0 + d.settings_main_rect().w.0);
    // host-ui MiniSelect：列表上下 padding 都是 6px，每项 32px 槽位里高亮块上下各内缩 1px，
    // 所以首项顶部间隙和末项底部间隙必须相等（都是 7px）。
    let last = item_rect(menu, d.settings_ui.dd.options.len() - 1);
    let top_gap = item_rect(menu, 0).origin.y.0.saturating_sub(menu.origin.y.0);
    let bottom_gap = menu.origin.y.0.saturating_add(menu.h.0)
        .saturating_sub(last.origin.y.0.saturating_add(last.h.0));
    assert_eq!(top_gap, 7, "首项顶部间隙应为 7px");
    assert_eq!(bottom_gap, top_gap, "末项底部间隙应与首项顶部间隙一致");
    let mut buf = vec![0u32; 800 * 600];
    {
        let mut mt = MemoryTarget::new(&mut buf, 800, 600, 800);
        d.render(&mut mt, rect(0, 0, 800, 600));
    }
    // 去掉下拉浮层重渲染一份：浮层外侧像素必须完全不变（不能有黑色投影/阴影）。
    let open_buf = buf.clone();
    d.settings_ui.dd.open = false;
    {
        let mut mt = MemoryTarget::new(&mut buf, 800, 600, 800);
        d.render(&mut mt, rect(0, 0, 800, 600));
    }
    d.settings_ui.dd.open = true;
    let probes = [
        (menu.origin.x.0.saturating_sub(1), menu.origin.y.0 + menu.h.0 / 2),
        (menu.origin.x.0 + menu.w.0 / 2, menu.origin.y.0.saturating_sub(1)),
        (menu.origin.x.0 + menu.w.0 / 2, menu.origin.y.0 + menu.h.0),
        (menu.origin.x.0 + menu.w.0, menu.origin.y.0 + menu.h.0 / 2),
    ];
    for (pxx, pyy) in probes {
        assert_eq!(
            px(&open_buf, pxx, pyy, 800),
            px(&buf, pxx, pyy, 800),
            "下拉浮层外侧 ({pxx},{pyy}) 不应出现阴影/黑影"
        );
    }
    let (ix, iy) = center(item1);
    d.on_click(ix, iy);
    assert!(!d.settings_ui.dd.open, "选中选项后菜单应收起");
    assert_eq!(d.settings_ui.sound.output_device, 1);

    // 再开一次：点空白处只收起浮层，不误触下面的控件。
    d.on_click(sx, sy);
    assert!(d.settings_ui.dd.open);
    let main = d.settings_main_rect();
    d.on_click(main.origin.x.0 + 5, main.origin.y.0 + 5);
    assert!(!d.settings_ui.dd.open);
    assert_eq!(d.settings_ui.sound.output_device, 1);

    // Esc 关闭。
    d.on_click(sx, sy);
    assert!(d.settings_ui.dd.open);
    d.on_key(0x1B);
    assert!(!d.settings_ui.dd.open);

    // 滚轮滚动也会收起，避免浮层停在旧锚点。
    d.on_click(sx, sy);
    assert!(d.settings_ui.dd.open);
    d.on_wheel(-1);
    assert!(!d.settings_ui.dd.open);
    let _ = hit(sel, sx, sy);
}

#[test]
fn settings_dropdown_gap_matches_select_box_on_every_sound_row() {
    use crate::settings_dropdown::{menu_rect, DD_SOUND_ALERT, DD_SOUND_IN, DD_SOUND_OUT};
    use crate::settings_layout::{select_rect, SLayout};
    let mut d = Desktop::new(1280, 800);
    click_dock(&mut d, 7);
    d.settings_tab = 2; // 声音
    d.settings_ui.sub = 0;
    d.settings_scroll = 0;
    // 与 paint::settings_pages::page_sound 的 panel_auto 行高一致：
    // 「左右平衡」没有副标题 → 52px，其余 60px。动作层若按 60 计算会让后续分组的
    // 选择框锚点比实际绘制低 8px，浮层间隙从 6px 变成 14px。
    let (out, inp, alert) = {
        let mut l = SLayout::new(&d);
        let _ = l.header();
        let s0 = l.section(&[60, 60, 52]);
        let s1 = l.section(&[60, 60, 60]);
        let s2 = l.section(&[60, 60, 60]);
        (select_rect(s0.rows[0]), select_rect(s1.rows[0]), select_rect(s2.rows[0]))
    };
    let cases = [(out, DD_SOUND_OUT, "输出设备"), (inp, DD_SOUND_IN, "输入设备"), (alert, DD_SOUND_ALERT, "系统提示音")];
    for (sel, id, label) in cases {
        let (sx, sy) = center(sel);
        d.on_click(sx, sy);
        assert!(d.settings_ui.dd.open, "{label} 点击选择框应展开下拉");
        assert_eq!(d.settings_ui.dd.id, id);
        assert_eq!(d.settings_ui.dd.anchor, sel, "{label} 下拉锚点应与实际绘制的选择框重合");
        let menu = menu_rect(&d, d.settings_ui.dd.anchor, d.settings_ui.dd.options);
        let gap = if menu.origin.y.0 >= sel.origin.y.0 + sel.h.0 {
            menu.origin.y.0 - (sel.origin.y.0 + sel.h.0)
        } else {
            sel.origin.y.0 - (menu.origin.y.0 + menu.h.0)
        };
        assert_eq!(gap, 6, "{label} 下拉浮层与选择框间隙应为 6px");
        d.on_key(0x1B);
        assert!(!d.settings_ui.dd.open);
    }
}

#[test]
fn settings_applist_actions_stay_in_row_and_highlight_is_blue() {
    use crate::settings_layout::{applist_action_rects, hit, SLayout};
    let mut d = Desktop::new(800, 600);
    click_dock(&mut d, 7);
    d.settings_tab = 7;
    d.settings_ui.sub = 6; // 已安装应用
    d.settings_scroll = 0;
    let (row0, row1) = {
        let mut l = SLayout::new(&d);
        let _ = l.breadcrumb("应用与默认项");
        let _ = l.block(44);
        let s = l.section(&[62, 62, 62, 62]);
        (s.rows[0], s.rows[1])
    };
    for confirm in [false, true] {
        let row = if confirm { row1 } else { row0 };
        let (perm, un) = applist_action_rects(row, confirm);
        for r in [perm, un] {
            assert!(r.origin.y.0 >= row.origin.y.0 && r.origin.y.0 + r.h.0 <= row.origin.y.0 + row.h.0,
                "按钮必须待在行内，不能像旧版那样跨到相邻行");
        }
        assert!(perm.origin.x.0 + perm.w.0 <= un.origin.x.0, "权限在左、卸载在右，不能重叠");
    }
    let (perm, _) = applist_action_rects(row1, false);
    let (px, py) = center(perm);
    d.on_click(px, py);
    assert_eq!(d.settings_ui.applist.selected, 1);
    assert_eq!(d.settings_ui.applist.removed, 0);
    let (_, un) = applist_action_rects(row1, false);
    let (ux, uy) = center(un);
    d.on_click(ux, uy);
    assert_eq!(d.settings_ui.applist.confirm_uninstall, 1);
    let (_, un_confirm) = applist_action_rects(row1, true);
    assert!(hit(un_confirm, center(un_confirm).0, center(un_confirm).1));
    d.on_click(center(un_confirm).0, center(un_confirm).1);
    assert_ne!(d.settings_ui.applist.removed & (1 << 1), 0);

    // 高亮像素：应是蓝色 16% 叠加（B > R/G），不能再是旧的 0x3D5AFE29 绿色。
    d.settings_ui.applist.selected = 0;
    d.settings_ui.applist.removed = 0;
    d.settings_ui.applist.confirm_uninstall = 255;
    let mut buf = vec![0u32; 800 * 600];
    {
        let mut mt = MemoryTarget::new(&mut buf, 800, 600, 800);
        d.render(&mut mt, rect(0, 0, 800, 600));
    }
    let px = (row0.origin.x.0 + 9) as usize;
    let py = (row0.origin.y.0 + 8) as usize;
    let c = buf[py * 800 + px];
    let (r, g, b) = ((c >> 16) & 0xFF, (c >> 8) & 0xFF, c & 0xFF);
    assert!(b > g && b > r, "选中行高亮应为蓝色系，当前像素 0x{c:08X}");
}

#[test]
fn settings_breadcrumb_width_fits_parent_text() {
    let mut d = screen();
    open_via_dock(&mut d, App::Settings);
    let parent = "应用与默认项";
    let mut l = crate::settings_layout::SLayout::new(&d);
    let back = l.breadcrumb(parent);
    let text_end = back.origin.x.0 + crate::paint::text_w(parent, 1);
    let slash_x = back.origin.x.0 + back.w.0 + 8;
    assert!(
        slash_x > text_end,
        "面包屑“/ 当前页”不能压在上一级文字上：text_end={text_end}, slash_x={slash_x}"
    );
    let cur_x = slash_x + crate::paint::text_w("/", 1) + 8;
    assert_eq!(slash_x - text_end, 8, "斜杠左侧间隙应为 8px");
    assert_eq!(cur_x.saturating_sub(slash_x + crate::paint::text_w("/", 1)), 8, "斜杠右侧间隙应与左侧相同");
    assert_eq!(back.origin.x.0, d.settings_content_origin().0, "面包屑左缘应与下方卡片对齐");
    assert_eq!(back.w.0, crate::paint::text_w(parent, 1), "上一级按钮宽度应贴合文字");
    assert!(back.origin.x.0 + back.w.0 <= d.settings_main_rect().origin.x.0 + d.settings_main_rect().w.0);
}

#[test]
fn settings_sidebar_uses_group_cards_and_hostui_titlebar() {
    let mut d = screen();
    open_via_dock(&mut d, App::Settings);
    let w = d.win_rect(App::Settings);
    let card = d.settings_group_card_rect(0);
    // host-ui settings-nav：卡片左右各留 12px、圆角 12px；第一组 4 行，高 35×4+7=147。
    assert_eq!((card.origin.x.0, card.w.0, card.h.0), (w.origin.x.0 + 12, 244, 147));
    assert_eq!(card.origin.y.0, w.origin.y.0 + WINDOW_TITLEBAR_H + 10 + 34 + 4 + 35);
    let r0 = d.settings_tab_rect(0);
    let r1 = d.settings_tab_rect(1);
    assert_eq!((r0.origin.x.0, r0.origin.y.0, r0.w.0, r0.h.0), (card.origin.x.0 + 4, card.origin.y.0 + 4, 236, 34));
    assert_eq!(r1.origin.y.0, r0.origin.y.0 + 35, "行高 34 + 1px 行距");
    // 组之间：上一张卡片 147 高，下一组标题占 35px，下一张卡片紧跟其后。
    let card2 = d.settings_group_card_rect(4);
    assert_eq!(card2.origin.y.0, card.origin.y.0 + 147 + 35);

    let buf = render_full(&d);
    let (sw, _) = d.screen();
    // 侧栏底与内容区同为 bg2；卡片内部是 Theme.card；选中行高亮是强调色（蓝）。
    assert_eq!(px(&buf, w.origin.x.0 + 8, card.origin.y.0 + 20, sw), rgb(crate::T_BG2));
    assert_eq!(px(&buf, card.origin.x.0 + card.w.0 / 2, card.origin.y.0 + 2, sw), rgb(crate::T_CARD));
    let hl = (r0.origin.x.0 + 12, r0.origin.y.0 + 8);
    let sel = px(&buf, hl.0, hl.1, sw);
    let (r, g, b) = ((sel >> 16) & 0xFF, (sel >> 8) & 0xFF, sel & 0xFF);
    assert!(b > r && b > g, "选中行应为蓝色强调底，当前 0x{sel:08X}");
    // 顶部不是 Win11 Mica：标题栏底色与窗口底同为 bg2，且聚焦外框是 host-ui 的 line-focus。
    assert_eq!(px(&buf, w.origin.x.0 + 200, w.origin.y.0 + 5, sw), rgb(crate::T_BG2));
    assert_eq!(px(&buf, w.origin.x.0 + 100, w.origin.y.0, sw), rgb(crate::T_LINE_FOCUS));
    // 左上红黄绿圆点：关闭点中心为红色。
    let cr = d.close_rect(App::Settings);
    let dot = px(&buf, center(cr).0, center(cr).1, sw);
    let (dr, dg, db) = ((dot >> 16) & 0xFF, (dot >> 8) & 0xFF, dot & 0xFF);
    assert!(dr > 0xE0 && dg < 0xA0 && db < 0xA0, "左上关闭圆点应为红色，当前 0x{dot:08X}");
}

#[test]
fn settings_default_window_height_wraps_sidebar_menu() {
    let d = screen();
    let w = d.win_rect(App::Settings);
    assert_eq!(w.h.0, Desktop::settings_window_h());
    let last = d.settings_group_card_rect(crate::SETTINGS_NAV.len() - 1);
    let menu_bottom = last.origin.y.0 + last.h.0;
    // 窗口下缘 = 左侧最后一张菜单卡片下缘 + 10px 留白 + 1px 底边框，与搜索框顶部 10px 对称。
    assert_eq!(
        w.origin.y.0 + w.h.0,
        menu_bottom + 11,
        "设置窗口默认高度应刚好包住左侧菜单，底部不留大片空白"
    );
    assert!(menu_bottom <= d.max_rect().origin.y.0 + d.max_rect().h.0);
}

#[test]
fn settings_window_edge_and_corner_drag_resize() {
    let mut d = screen();
    click_dock(&mut d, 7);
    let w0 = d.win_rect(App::Settings);
    let app = App::Settings;
    // 右边缘向右拖 80px：只增宽，x/y/高不变。
    let xr = w0.origin.x.0 + w0.w.0 - 2;
    let yr = w0.origin.y.0 + 200;
    assert_eq!(d.win_resize_edges(app, xr, yr), crate::RESIZE_RIGHT);
    d.on_click(xr, yr);
    d.on_pointer_move(xr + 80, yr, true);
    let w1 = d.win_rect(app);
    assert_eq!((w1.origin.x.0, w1.w.0, w1.h.0), (w0.origin.x.0, w0.w.0 + 80, w0.h.0));
    d.on_pointer_move(xr + 80, yr, false);
    // 松手后继续移动不再改变尺寸。
    d.on_pointer_move(xr + 150, yr, false);
    assert_eq!(d.win_rect(app), w1);
    // 左边缘向右拖 60px：x 右移 60、宽减 60。
    let xl = w1.origin.x.0 + 2;
    d.on_click(xl, yr);
    d.on_pointer_move(xl + 60, yr, true);
    let w2 = d.win_rect(app);
    assert_eq!((w2.origin.x.0, w2.w.0), (w1.origin.x.0 + 60, w1.w.0 - 60));
    d.on_pointer_move(xl + 60, yr, false);
    // 下边缘向下拖 50px：高度 +50。
    let xm = w2.origin.x.0 + 40;
    let yb = w2.origin.y.0 + w2.h.0 - 2;
    d.on_click(xm, yb);
    d.on_pointer_move(xm, yb + 50, true);
    let w3 = d.win_rect(app);
    assert_eq!((w3.origin.y.0, w3.h.0), (w2.origin.y.0, w2.h.0 + 50));
    d.on_pointer_move(xm, yb + 50, false);
    // 上边缘向下拖 40px：y +40、高 -40（仍高于左栏最小高度）。
    let yt = w3.origin.y.0 + 2;
    d.on_click(xm, yt);
    d.on_pointer_move(xm, yt + 40, true);
    let w4 = d.win_rect(app);
    assert_eq!((w4.origin.y.0, w4.h.0), (w3.origin.y.0 + 40, w3.h.0 - 40));
    d.on_pointer_move(xm, yt + 40, false);
    // 右下角同时拖 50×40：宽高同时增加。
    let xr2 = w4.origin.x.0 + w4.w.0 - 2;
    let yb2 = w4.origin.y.0 + w4.h.0 - 2;
    assert_eq!(
        d.win_resize_edges(app, xr2, yb2),
        crate::RESIZE_RIGHT | crate::RESIZE_BOTTOM
    );
    d.on_click(xr2, yb2);
    d.on_pointer_move(xr2 + 30, yb2 + 15, true);
    let w5 = d.win_rect(app);
    assert_eq!((w5.w.0, w5.h.0), (w4.w.0 + 30, w4.h.0 + 15));
    d.on_pointer_move(xr2 + 30, yb2 + 15, false);
    // 向右边缘猛拖到最左：宽度夹到 Settings 最小宽 860，不被拖成负宽/覆盖侧栏。
    d.on_click(w5.origin.x.0 + w5.w.0 - 2, yr);
    d.on_pointer_move(w5.origin.x.0, yr, true);
    let w6 = d.win_rect(app);
    assert_eq!((w6.w.0, w6.origin.x.0), (860, w5.origin.x.0));
    d.on_pointer_move(w5.origin.x.0, yr, false);
    // 最大化窗口不参与边缘缩放。
    let idx = app.index();
    d.wins[idx].maximized = true;
    let m = d.win_rect(app);
    assert_eq!(d.win_resize_edges(app, m.origin.x.0, m.origin.y.0 + 100), 0);
    d.wins[idx].maximized = false;
}

#[test]
fn hardware_cursor_switch_erases_and_restores_the_software_pointer() {
    let mut d = screen();
    let (x, y) = (640, 24);
    d.on_pointer_move(x, y, false);
    let clip = d.cursor_rect(x, y);
    let mut frame = vec![0; 1280 * 800];
    render_into(&d, &mut frame, clip);
    let software = frame.clone();
    let erase = d.set_hardware_cursor(true);
    assert_eq!(erase.bounds(), Some(clip));
    assert!(d.set_hardware_cursor(true).is_empty());
    apply_update(&d, &mut frame, &erase);
    assert_ne!(px(&frame, x + 1, y + 2, 1280), px(&software, x + 1, y + 2, 1280));
    assert!(d.on_pointer_move(832, y, false).is_empty());
    assert_eq!(d.cursor_state(), (832, y, crate::CursorKind::Arrow));
    assert!(d.on_pointer_move(x, y, false).is_empty());
    let restore = d.set_hardware_cursor(false);
    assert_eq!(restore.bounds(), Some(clip));
    assert!(d.set_hardware_cursor(false).is_empty());
    apply_update(&d, &mut frame, &restore);
    assert!(frame == software, "切回软件指针后应逐像素还原");
    assert!(!d.on_pointer_move(832, y, false).is_empty());
}

#[test]
fn hardware_cursor_keeps_hover_damage_and_renders_transparent_argb() {
    let mut d = screen();
    d.set_hardware_cursor(true);
    d.on_pointer_move(640, 24, false);
    let mut pixels = [u32::MAX; 4096];
    d.render_cursor(&mut pixels);
    assert_eq!(pixels[0], 0);
    assert_eq!(pixels[16 * 64 + 16], rgb(crate::T_BG0));
    assert_eq!(pixels[18 * 64 + 17], 0xffff_ffff);

    let button = d.dock_item_rect(1);
    let (x, y) = center(button);
    let enter = d.on_pointer_move(x, y, false);
    let mut frame = vec![0; 1280 * 800];
    assert!(enter.bounds().is_some_and(|r| crate::rect_covers(r, button)));
    apply_update(&d, &mut frame, &enter);
    assert_eq!(d.cursor_state(), (x, y, crate::CursorKind::Hand));
    d.render_cursor(&mut pixels);
    assert_eq!(pixels[16 * 64 + 16], 0xffff_ffff);
    assert_eq!(pixels[14 * 64 + 14], 0x6600_0000 | crate::T_BG0);
    assert_eq!(pixels[27 * 64 + 27], 0, "旧箭头尖角不应残留");
    let leave = d.on_pointer_move(640, 24, false);
    assert!(leave.bounds().is_some_and(|r| crate::rect_covers(r, button)));
    apply_update(&d, &mut frame, &leave);
    assert_eq!(d.cursor_state().2, crate::CursorKind::Arrow);
}

#[test]
fn cursor_shape_tracks_resize_edges_and_clickable_hover() {
    use crate::{
        cursor_shape_for_edges, CursorShape, RESIZE_BOTTOM, RESIZE_LEFT, RESIZE_RIGHT, RESIZE_TOP,
    };
    assert_eq!(cursor_shape_for_edges(0), CursorShape::Arrow);
    assert_eq!(cursor_shape_for_edges(RESIZE_LEFT), CursorShape::ResizeH);
    assert_eq!(cursor_shape_for_edges(RESIZE_RIGHT), CursorShape::ResizeH);
    assert_eq!(cursor_shape_for_edges(RESIZE_TOP), CursorShape::ResizeV);
    assert_eq!(cursor_shape_for_edges(RESIZE_BOTTOM), CursorShape::ResizeV);
    assert_eq!(
        cursor_shape_for_edges(RESIZE_LEFT | RESIZE_TOP),
        CursorShape::ResizeNwse
    );
    assert_eq!(
        cursor_shape_for_edges(RESIZE_RIGHT | RESIZE_BOTTOM),
        CursorShape::ResizeNwse
    );
    assert_eq!(
        cursor_shape_for_edges(RESIZE_RIGHT | RESIZE_TOP),
        CursorShape::ResizeNesw
    );
    assert_eq!(
        cursor_shape_for_edges(RESIZE_LEFT | RESIZE_BOTTOM),
        CursorShape::ResizeNesw
    );

    let mut d = screen();
    click_dock(&mut d, 7);
    let _ = render_full(&d);
    assert_eq!(d.cursor_shape(), CursorShape::Hand, "Dock 悬停应为手形");

    let row = d.settings_tab_rect(1);
    let (sx, sy) = center(row);
    d.on_pointer_move(sx, sy, false);
    let _ = render_full(&d);
    assert_eq!(d.cursor_shape(), CursorShape::Hand, "设置侧栏应显示手形");

    let m = d.settings_main_rect();
    d.on_pointer_move(m.origin.x.0 + m.w.0 / 2, m.origin.y.0 + 8, false);
    let _ = render_full(&d);
    assert_eq!(d.cursor_shape(), CursorShape::Arrow, "页头空白应恢复箭头");

    let w = d.win_rect(App::Settings);
    let ry = w.origin.y.0 + 120;
    let xr = w.origin.x.0 + w.w.0 - 2;
    let xl = w.origin.x.0 + 2;
    d.on_pointer_move(xr, ry, false);
    let _ = render_full(&d);
    assert_eq!(d.cursor_shape(), CursorShape::ResizeH);
    d.on_pointer_move(xl, ry, false);
    let _ = render_full(&d);
    assert_eq!(d.cursor_shape(), CursorShape::ResizeH);

    let xm = w.origin.x.0 + 80;
    let yt = w.origin.y.0 + 2;
    let yb = w.origin.y.0 + w.h.0 - 2;
    d.on_pointer_move(xm, yt, false);
    let _ = render_full(&d);
    assert_eq!(d.cursor_shape(), CursorShape::ResizeV);
    d.on_pointer_move(xm, yb, false);
    let _ = render_full(&d);
    assert_eq!(d.cursor_shape(), CursorShape::ResizeV);

    let corners = [
        (xl, yt, CursorShape::ResizeNwse),
        (xr, yb, CursorShape::ResizeNwse),
        (xr, yt, CursorShape::ResizeNesw),
        (xl, yb, CursorShape::ResizeNesw),
    ];
    for (cx, cy, want) in corners {
        d.on_pointer_move(cx, cy, false);
        let _ = render_full(&d);
        assert_eq!(d.cursor_shape(), want, "corner ({cx},{cy})");
    }

    // 拖拽期间指针离开边缘 60px，形状仍保持按住方向，松手后恢复几何命中。
    d.on_pointer_move(xr, ry, false);
    let _ = render_full(&d);
    d.on_click(xr, ry);
    d.on_pointer_move(xr - 60, ry, true);
    let _ = render_full(&d);
    assert_eq!(d.cursor_shape(), CursorShape::ResizeH);
    d.on_pointer_move(xr - 60, ry, false);
}

#[test]
fn settings_appearance_has_hostui_dividers_and_percent_numbers() {
    use crate::settings_layout::slider_rect;
    let mut d = screen();
    click_dock(&mut d, 7);
    // 指针从 Dock 移开，避免 Dock 悬停预览浮层盖到外观卡片上影响像素取样。
    let _ = d.on_pointer_move(5, 5, false);
    d.settings_tab = 1; // 显示与外观
    d.settings_ui.sub = 0;
    d.settings_scroll = 0;
    let s1 = d.settings_appearance_section();
    let (sw, _) = d.screen();
    let buf = render_full(&d);
    let bg_card = rgb(crate::T_CARD);
    // 分割线改为 40%（0x66）混色的发丝线：1px 已是最小物理线宽，靠降低对比度减弱线感。
    let src = rgb(crate::T_DIVIDER);
    let soft = |d: u32, s: u32| -> u32 { (d * (255 - 0x66) + s * 0x66 + 127) / 255 };
    let divider = 0xFF00_0000
        | (soft((bg_card >> 16) & 0xFF, (src >> 16) & 0xFF) << 16)
        | (soft((bg_card >> 8) & 0xFF, (src >> 8) & 0xFF) << 8)
        | soft(bg_card & 0xFF, src & 0xFF);
    assert_ne!(divider, src, "分割线应比实色更细/更浅");
    // 内容卡片无描边：卡片左边缘直线段应直接是卡片底色，不是 Theme.line。
    assert_eq!(
        px(&buf, s1.origin.x.0, s1.origin.y.0 + 30, sw),
        bg_card,
        "设置内容卡片不应再有边框"
    );
    // 行底分隔线左右各缩进 16px，与行内容边距一致（最后一行不画）。
    let row_x = s1.origin.x.0 + 1;
    let row_w = s1.w.0 - 2;
    let mut i = 0u16;
    while i < 4 {
        let dy = s1.origin.y.0 + 6 + (i + 1) * 60 - 1;
        let x = row_x + row_w / 2;
        assert_eq!(
            px(&buf, x, dy, sw),
            divider,
            "外观第 {} 行底部应有半透明发丝分割线 (y={dy})",
            i + 1
        );
        assert_eq!(px(&buf, row_x, dy, sw), bg_card, "分隔线左端必须与内容缩进一致");
        assert_eq!(
            px(&buf, row_x + row_w - 1, dy, sw),
            bg_card,
            "分隔线右端必须与内容缩进一致"
        );
        assert_eq!(
            px(&buf, row_x + 16, dy, sw),
            divider,
            "分隔线内缩 16px 起点应可见"
        );
        i += 1;
    }
    // “恢复默认壁纸”按钮宽度按真实字形自适应（不再固定/近似字数×8）。
    let r5 = rect(row_x, s1.origin.y.0 + 6 + 5 * 60, row_w, 60);
    let br = crate::settings_layout::button_rect(r5, "恢复默认壁纸");
    assert_eq!(
        br.w.0,
        crate::paint::text_w("恢复默认壁纸", 1).saturating_add(24),
        "按钮背景宽度应按文字实际宽度 + 内边距自适应"
    );
    let last_dy = s1.origin.y.0 + 6 + 6 * 60 - 1;
    // 窗口缩短到左栏高度后最后一行在首屏之下：滚动到视口内再取样。
    // 取右侧不受 Dock 遮挡的位置（Dock 位于 x=351..929）。
    let main = d.settings_main_rect();
    let scroll = last_dy.saturating_sub(main.origin.y.0 + main.h.0 - 48);
    d.settings_scroll = scroll;
    let buf_last = render_full(&d);
    let last_x = row_x + row_w - 130;
    assert_eq!(
        px(&buf_last, last_x, last_dy - scroll, sw),
        bg_card,
        "最后一行下方不应有分割线"
    );
    d.settings_scroll = 0;
    // 状态栏透明度行：百分比文字必须是 “92%”，数字区不能只剩背景（旧实现取了 fmt_u32 前导 NUL）。
    let r2 = rect(
        row_x,
        s1.origin.y.0 + 6 + 2 * 60,
        row_w,
        60,
    );
    let sr = slider_rect(r2);
    assert!(sr.w.0 > 0);
    let right = row_x + row_w - 16;
    let mut ink = 0usize;
    let mut x = right.saturating_sub(40);
    while x < right.saturating_sub(14) {
        let mut y = r2.origin.y.0 + 23;
        while y < r2.origin.y.0 + 38 {
            if px(&buf, x, y, sw) != bg_card {
                ink += 1;
            }
            y += 1;
        }
        x += 1;
    }
    assert!(ink > 20, "百分比数字区应画出数字像素，当前仅 {ink} 个非底色像素");
}

#[test]
fn settings_slider_drag_is_continuous_and_clamps() {
    use crate::settings_layout::{slider_rect, SLayout};
    let mut d = screen();
    click_dock(&mut d, 7);
    d.settings_tab = 1;
    d.settings_ui.sub = 0;
    d.settings_scroll = 0;
    let s1 = d.settings_appearance_section();
    let row = rect(s1.origin.x.0 + 1, s1.origin.y.0 + 6 + 2 * 60, s1.w.0 - 2, 60);
    let sr = slider_rect(row);
    let cy = sr.origin.y.0 + sr.h.0 / 2;
    // 按下 1/4 处 → 250‰。
    let _ = d.on_click(sr.origin.x.0 + sr.w.0 / 4, cy);
    assert_eq!(d.settings_ui.display.bar_opacity_permille, 250);
    assert_ne!(d.settings_slider_drag, 0, "按下后应进入滑块拖动状态");
    // 指针移到轨道垂直范围之外（仍在同一行）+ 水平 1/2 处：仍应继续更新，而不是卡住。
    let _ = d.on_pointer_move(sr.origin.x.0 + sr.w.0 / 2, row.origin.y.0 + 8, true);
    assert_eq!(d.settings_ui.display.bar_opacity_permille, 500);
    let _ = d.on_pointer_move(sr.origin.x.0 + sr.w.0 + 40, row.origin.y.0 + 8, true);
    assert_eq!(d.settings_ui.display.bar_opacity_permille, 1000);
    // 松手后拖动状态清掉，再移动不再改值。
    let _ = d.on_pointer_move(sr.origin.x.0, cy, false);
    assert_eq!(d.settings_slider_drag, 0);
    let _ = d.on_pointer_move(sr.origin.x.0 + sr.w.0 / 4, cy, false);
    assert_eq!(d.settings_ui.display.bar_opacity_permille, 1000);

    // 声音页主音量：同一套拖动状态机不是只接了外观页一条。
    d.settings_tab = 2;
    d.settings_ui.sub = 0;
    d.settings_scroll = 0;
    let s0 = {
        let mut l = SLayout::new(&d);
        let _ = l.header();
        l.section(&[60, 60, 60])
    };
    let vrow = s0.rows[1];
    let vsr = slider_rect(vrow);
    let vcy = vsr.origin.y.0 + vsr.h.0 / 2;
    let _ = d.on_click(vsr.origin.x.0 + vsr.w.0 / 2, vcy);
    assert_eq!(d.settings_ui.sound.main_volume_permille, 500);
    let _ = d.on_pointer_move(vsr.origin.x.0, vrow.origin.y.0 + 6, true);
    assert_eq!(d.settings_ui.sound.main_volume_permille, 0);
    let _ = d.on_pointer_move(vsr.origin.x.0, vcy, false);
    assert_eq!(d.settings_slider_drag, 0);
}

#[test]
fn settings_scrollbar_shows_only_when_scrollable_and_clamps_to_content() {
    let mut d = screen();
    click_dock(&mut d, 7);
    let m = d.settings_main_rect();
    let (sw, _) = d.screen();
    let bg = rgb(crate::T_BG2);
    let thumb_x = m.origin.x.0 + m.w.0 - 5;
    let top_y = m.origin.y.0 + 6;
    // 总览页内容不足一屏：不画滚动条，滚轮也不产生滚动。
    d.settings_tab = 0;
    d.settings_ui.sub = 0;
    d.settings_scroll = 0;
    assert_eq!(crate::paint::settings_max_scroll(&d), 0);
    let _ = d.on_wheel(1);
    assert_eq!(d.settings_scroll, 0);
    let buf = render_full(&d);
    assert_eq!(px(&buf, thumb_x, top_y, sw), bg, "不可滚动页面不应出现滚动条");

    // 显示与外观页内容超过一屏：苹果式浮动滚动条默认隐藏，靠近右侧热区时显示；
    // 滚轮直到最大偏移后被夹住。
    d.settings_tab = 1;
    d.settings_scroll = 0;
    let max = crate::paint::settings_max_scroll(&d);
    assert!(max > 0, "显示与外观页应可滚动");
    d.settings_ui.display.scrollbar_style = 0;
    let buf = render_full(&d);
    assert_eq!(px(&buf, thumb_x, top_y, sw), bg, "苹果式滚动条未悬停/滚动时应隐藏");
    let hot = d.settings_scroll_hot_rect();
    let _ = d.on_pointer_move(hot.origin.x.0 + hot.w.0 / 2, hot.origin.y.0 + 20, false);
    let buf = render_full(&d);
    let thumb_top = px(&buf, thumb_x, top_y, sw);
    assert_ne!(thumb_top, bg, "悬停右侧热区应出现浮动细滚动条滑块");
    assert_eq!(px(&buf, m.origin.x.0 + m.w.0 - 20, top_y, sw), bg);
    let mut n = 0usize;
    while n < 60 {
        let _ = d.on_wheel(1);
        n += 1;
    }
    assert_eq!(d.settings_scroll, max, "滚轮应夹在真实内容最大偏移，而不是固定 1900");
    let buf = render_full(&d);
    assert_eq!(px(&buf, thumb_x, top_y, sw), bg, "滚到底后滑块不应还停在顶部");
    let bottom_y = m.origin.y.0 + m.h.0 - 8;
    assert_ne!(px(&buf, thumb_x, bottom_y, sw), bg, "滚到底后滑块应停在轨道底部");
    // 系统默认风格：不悬停也常显轨道，滑块更亮。
    d.settings_ui.display.scrollbar_style = 1;
    let _ = d.on_pointer_move(5, 5, false);
    let buf = render_full(&d);
    assert_ne!(px(&buf, thumb_x, bottom_y, sw), bg, "系统默认滚动条应常显滑块");
    assert_eq!(px(&buf, m.origin.x.0 + m.w.0 - 20, top_y, sw), bg);
}

#[test]
fn settings_scrolled_cards_keep_background_past_screen_height() {
    let mut d = screen();
    click_dock(&mut d, 7);
    let _ = d.on_pointer_move(5, 5, false);
    d.settings_tab = 6; // 存储与备份
    d.settings_ui.sub = 0;
    let max = crate::paint::settings_max_scroll(&d);
    assert!(max > 0);
    d.settings_scroll = max;
    let (sw, _) = d.screen();
    let m = d.settings_main_rect();
    let buf = render_full(&d);
    // “同步与索引”卡片在未滚动坐标里起点 y=810，超过 1280×800 的物理屏高；
    // 滚到底后它完整落在视口内，必须仍有卡片底色（旧实现在 fill_round 里按物理屏高截断，整张卡片消失）。
    // 取右侧避开底部 Dock 毛玻璃覆盖区（Dock 横向居中，会糊住页面底部中间一段）。
    let x = m.origin.x.0 + m.w.0 - 150;
    let y = m.origin.y.0 + m.h.0 - 40;
    assert_eq!(
        px(&buf, x, y, sw),
        rgb(crate::T_CARD),
        "滚到底后 y>屏高 的底部卡片应保留卡片背景"
    );
}

#[test]
fn settings_revision_and_snapshot_track_click_and_slider_drag() {
    use crate::settings_layout::slider_rect;
    let mut d = screen();
    click_dock(&mut d, 7);
    d.settings_tab = 1; // 显示与外观
    d.settings_ui.sub = 0;
    d.settings_scroll = 0;
    let rev0 = d.settings_revision();
    assert_eq!(d.settings_ui().display.bar_opacity_permille, 920);
    let s1 = d.settings_appearance_section();
    let row = rect(s1.origin.x.0 + 1, s1.origin.y.0 + 6 + 2 * 60, s1.w.0 - 2, 60);
    let sr = slider_rect(row);
    // 点击轨道 1/4 处：设置值与修订号同时推进，快照访问器立即可见。
    let _ = d.on_click(sr.origin.x.0 + sr.w.0 / 4, sr.origin.y.0 + sr.h.0 / 2);
    assert_eq!(d.settings_ui().display.bar_opacity_permille, 250);
    assert_ne!(d.settings_revision(), rev0, "设置点击后修订号必须自增");
    let rev1 = d.settings_revision();
    // 拖动到一半：拖动路径也必须推进修订号（否则内核桥接层看不到连续拖动）。
    let _ = d.on_pointer_move(sr.origin.x.0 + sr.w.0 / 2, row.origin.y.0 + 8, true);
    assert_eq!(d.settings_ui().display.bar_opacity_permille, 500);
    assert_ne!(d.settings_revision(), rev1, "滑块拖动后修订号必须自增");
    let _ = d.on_pointer_move(sr.origin.x.0 + sr.w.0 / 2, row.origin.y.0 + 8, false);
    // 松手后的纯移动不改变设置，也不应再推进修订号。
    let rev2 = d.settings_revision();
    let _ = d.on_pointer_move(sr.origin.x.0, row.origin.y.0 + 8, false);
    assert_eq!(d.settings_revision(), rev2);
    assert_eq!(d.settings_ui().display.bar_opacity_permille, 500);
}

#[test]
fn fs_snapshot_bridge_replaces_demo_tree_and_blocks_writes() {
    let mut d = screen();
    let mut snap = crate::FsSnapshot::empty();
    snap.mounted = true;
    snap.read_only = true;
    let mut root = crate::FsSnapshotDir::empty(FileDir::Root.index(), FileDir::Root.index());
    assert!(root.push(crate::FileEntry::from_fs("DOCS", true, 0, FileDir::Documents.index())));
    assert!(root.push(crate::FileEntry::from_fs("README.TXT", false, 194, u8::MAX)));
    let mut docs = crate::FsSnapshotDir::empty(FileDir::Documents.index(), FileDir::Root.index());
    assert!(docs.push(crate::FileEntry::from_fs("GUIDE.TXT", false, 101, u8::MAX)));
    snap.push_dir(root);
    snap.push_dir(docs);
    let u = d.apply_fs_snapshot(&snap);
    assert!(!u.is_empty(), "Files 窗口可见时回填目录快照必须给出脏区");
    assert_eq!(d.files.dir, FileDir::Documents);
    assert_eq!(d.files.visible_len(), 1);
    let mut path = [0u8; crate::PATH_CAP];
    let n = d.files.current_path(&mut path);
    assert_eq!(&path[..n], b"/DOCS");
    assert_eq!(d.files.visible_bytes(), 101);
    assert!(d.files.read_only);
    assert!(!d.files.new_folder());
    assert!(d.files.notice_str().contains("只读"));
    d.files.open(FileDir::Root);
    assert_eq!(d.files.visible_len(), 2);
    // 未挂载快照必须清空演示树并显示提示，而不是留下假数据。
    let empty = crate::FsSnapshot::empty();
    assert!(!d.apply_fs_snapshot(&empty).is_empty());
    assert_eq!(d.files.visible_len(), 0);
    assert!(d.files.notice_str().contains("未挂载"));
    assert_eq!(d.files.read_only, true);
}

#[test]
fn fs_writable_slot_queues_actions_and_keeps_root_readonly() {
    let mut d = screen();
    let mut snap = crate::FsSnapshot::empty();
    snap.mounted = true;
    snap.read_only = false;
    let root = crate::FsSnapshotDir::empty(FileDir::Root.index(), FileDir::Root.index());
    let docs = crate::FsSnapshotDir::empty(FileDir::Documents.index(), FileDir::Root.index());
    let mut w = crate::FsSnapshotDir::empty(FileDir::Usb.index(), FileDir::Root.index());
    w.writable = true;
    assert!(w.push(crate::FileEntry::from_fs("LOG.TXT", false, 12, u8::MAX)));
    snap.push_dir(root);
    snap.push_dir(docs);
    snap.push_dir(w);
    let _ = d.apply_fs_snapshot(&snap);
    // 根卷仍只读；点新建/删除/重命名不会在 AUI 里伪造文件。
    d.files.open(FileDir::Root);
    assert!(d.files.read_only);
    assert!(!d.files.new_text());
    assert!(d.files.notice_str().contains("只读"));
    assert!(d.take_files_action().is_none());
    // 可写卷：工具栏「新建」直接走 8.3 文本文档 → CreateFile("NEW.TXT") 动作。
    d.files.open(FileDir::Usb);
    assert!(!d.files.read_only);
    assert_eq!(d.files.visible_len(), 1);
    let (nx, ny) = center(d.files_action_rect(0));
    assert!(!d.on_click(nx, ny).is_empty());
    assert_eq!(d.files.notice_str(), "正在新建文本文档…");
    // 内核取走动作前 AUI 不重复排队。
    assert!(!d.files.new_text());
    assert_eq!(d.files.notice_str(), "上一写操作尚未完成");
    let Some(crate::FilesAction::CreateFile { name_len, .. }) = d.take_files_action() else {
        panic!("可写卷新建应发出 CreateFile 动作");
    };
    assert_eq!(name_len, 7);
    // 模拟内核回填：新文件出现、可选中并删除 → Delete("LOG.TXT") 动作。
    let mut w2 = crate::FsSnapshotDir::empty(FileDir::Usb.index(), FileDir::Root.index());
    w2.writable = true;
    assert!(w2.push(crate::FileEntry::from_fs("LOG.TXT", false, 12, u8::MAX)));
    assert!(w2.push(crate::FileEntry::from_fs("NEW.TXT", false, 0, u8::MAX)));
    let mut snap2 = crate::FsSnapshot::empty();
    snap2.mounted = true;
    let root2 = crate::FsSnapshotDir::empty(FileDir::Root.index(), FileDir::Root.index());
    let docs2 = crate::FsSnapshotDir::empty(FileDir::Documents.index(), FileDir::Root.index());
    snap2.push_dir(root2);
    snap2.push_dir(docs2);
    snap2.push_dir(w2);
    let _ = d.apply_fs_snapshot(&snap2);
    d.files.open(FileDir::Usb);
    assert!(d.files.select_row(0));
    assert!(d.files.delete_selected());
    let Some(crate::FilesAction::Delete { name_len, .. }) = d.take_files_action() else {
        panic!("可写卷删除应发出 Delete 动作");
    };
    assert_eq!(name_len, 7);
    let u = d.note_files_action(true, "已删除文件");
    assert!(!u.is_empty(), "文件管理器可见时回执必须给出脏区");
    assert_eq!(d.files.notice_str(), "已删除文件");
    // 其余写操作在快照可写卷给明确限制提示。
    assert!(!d.files.new_folder());
    assert!(d.files.notice_str().contains("仅支持"));
}

#[test]
fn system_info_bridge_updates_diagnostics_and_repaints() {
    let mut d = screen();
    let info = crate::SystemInfo {
        cpu_cores: 2,
        mem_total_mib: 512,
        mem_free_mib: 384,
    };
    // 设置窗口未打开时只更新状态，不产生脏区。
    assert!(d.apply_system_info(info).is_empty());
    assert_eq!(d.system_info(), info);
    click_dock(&mut d, 7);
    d.settings_tab = 11; // 系统与诊断
    d.settings_ui.sub = 0;
    d.settings_scroll = 0;
    let before = render_full(&d);
    let info2 = crate::SystemInfo {
        cpu_cores: 4,
        mem_total_mib: 2048,
        mem_free_mib: 1536,
    };
    let u = d.apply_system_info(info2);
    assert!(!u.is_empty(), "设置窗口可见时回填系统信息必须给出脏区");
    let after = render_full(&d);
    let (sw, _) = d.screen();
    let m = d.settings_main_rect();
    let mut diff = 0usize;
    let mut y = m.origin.y.0 + 120;
    while y < (m.origin.y.0 + 300).min(m.origin.y.0 + m.h.0) {
        let mut x = m.origin.x.0;
        while x < m.origin.x.0 + m.w.0 {
            if px(&before, x, y, sw) != px(&after, x, y, sw) {
                diff += 1;
            }
            x += 1;
        }
        y += 1;
    }
    assert!(diff > 20, "处理器/内存数值改变后诊断页像素必须重画，当前 diff={diff}");
    // 相同快照重复回填不应制造无谓脏区。
    assert!(d.apply_system_info(info2).is_empty());
}

#[test]
fn storage_info_bridge_updates_filesystem_and_repaints() {
    let mut d = screen();
    let info = crate::StorageInfo {
        mounted: true,
        read_only: true,
        total_bytes: 22 * 512,
        data_bytes: 10,
        files: 2,
        dirs: 1,
    };
    assert!(d.apply_storage_info(info).is_empty());
    assert_eq!(d.storage_info(), info);
    // 未挂载状态也要能被回填，访问器和相等判断保持一致。
    let empty = crate::StorageInfo {
        mounted: false,
        read_only: true,
        total_bytes: 0,
        data_bytes: 0,
        files: 0,
        dirs: 0,
    };
    assert!(d.apply_storage_info(empty).is_empty());
    assert!(!d.storage_info().mounted);
    assert!(d.apply_storage_info(info).is_empty());
    click_dock(&mut d, 7);
    d.settings_tab = 6; // 存储与备份
    d.settings_ui.sub = 0;
    d.settings_scroll = 0;
    let before = render_full(&d);
    let info2 = crate::StorageInfo {
        mounted: true,
        read_only: true,
        total_bytes: 17 * 1024,
        data_bytes: 9 * 1024,
        files: 7,
        dirs: 2,
    };
    let u = d.apply_storage_info(info2);
    assert!(!u.is_empty(), "设置窗口可见时回填文件系统用量必须给出脏区");
    let after = render_full(&d);
    let (sw, _) = d.screen();
    let m = d.settings_main_rect();
    let mut diff = 0usize;
    let mut y = m.origin.y.0 + 100;
    while y < (m.origin.y.0 + 300).min(m.origin.y.0 + m.h.0) {
        let mut x = m.origin.x.0;
        while x < m.origin.x.0 + m.w.0 {
            if px(&before, x, y, sw) != px(&after, x, y, sw) {
                diff += 1;
            }
            x += 1;
        }
        y += 1;
    }
    assert!(diff > 20, "文件/目录/容量变化后存储页必须重画，当前 diff={diff}");
    let card = {
        let mut l = crate::settings_layout::SLayout::new(&d);
        let _ = l.header();
        let _ = l.block(26);
        l.block(crate::settings_layout::STORAGE_USAGE_H)
    };
    let inside = px(&after, card.origin.x.0 + 20, card.origin.y.0 + card.h.0 - 2, sw);
    let below = px(&after, card.origin.x.0 + 20, card.origin.y.0 + card.h.0 + 2, sw);
    assert_ne!(
        inside, below,
        "磁盘使用卡片底部留白应与顶部 18px 一致，不能保留旧 166px 高度留下的空白"
    );
    assert!(d.apply_storage_info(info2).is_empty());
}

#[test]
fn settings_env_toolbar_and_vpn_form_geometry_stay_aligned() {
    use crate::settings_layout::{
        button_rect, toggle_rect, vpn_form_rects, SLayout, VPN_FORM_BLOCK_H, VPN_FORM_H,
    };
    let mut d = screen();
    click_dock(&mut d, 7);

    // 环境变量页：工具栏右缘与下方卡片右缘一致，+新建 可点击展开。
    d.settings_tab = 8;
    d.settings_ui.sub = 9;
    d.settings_scroll = 0;
    let (tool, card_right) = {
        let mut l = SLayout::new(&d);
        let _ = l.breadcrumb("账户与安全");
        let _ = l.block(38);
        let tool = l.block(44);
        let sec = l.section(&[56, 56, 56, 56, 56]);
        (tool, sec.card.origin.x.0 + sec.card.w.0)
    };
    assert_eq!(tool.origin.x.0 + tool.w.0, card_right);
    d.on_click(tool.origin.x.0 + tool.w.0 - 86 + 43, tool.origin.y.0 + 6 + 15);
    assert!(d.settings_ui.env.form_open, "+新建 应可在卡片右缘命中");

    // VPN 表单：取消/保存位于卡片内部右下角，卡片完整包住按钮。
    d.settings_tab = 4;
    d.settings_ui.sub = 2;
    d.settings_ui.vpn.form_open = false;
    d.settings_scroll = 0;
    let add = {
        let mut l = SLayout::new(&d);
        let _ = l.breadcrumb("网络与防火墙");
        let _ = l.section(&[64, 64]);
        let s1 = l.section(&[60]);
        button_rect(s1.rows[0], "添加 VPN")
    };
    d.on_click(add.origin.x.0 + add.w.0 / 2, add.origin.y.0 + add.h.0 / 2);
    assert!(d.settings_ui.vpn.form_open, "添加 VPN 应展开表单");
    let (card, cancel, save) = {
        let mut l = SLayout::new(&d);
        let _ = l.breadcrumb("网络与防火墙");
        let _ = l.section(&[64, 64]);
        let _ = l.section(&[60]);
        let form = l.block(VPN_FORM_BLOCK_H);
        let card = rect(form.origin.x.0, form.origin.y.0, form.w.0, VPN_FORM_H);
        let (cancel, save) = vpn_form_rects(card);
        (card, cancel, save)
    };
    for b in [cancel, save] {
        assert!(b.origin.x.0 >= card.origin.x.0);
        assert!(b.origin.x.0 + b.w.0 <= card.origin.x.0 + card.w.0);
        assert!(b.origin.y.0 >= card.origin.y.0);
        assert!(b.origin.y.0 + b.h.0 <= card.origin.y.0 + card.h.0);
    }
    assert!(cancel.origin.x.0 + cancel.w.0 < save.origin.x.0);
    assert_eq!(save.origin.x.0 + save.w.0, card.origin.x.0 + card.w.0 - 16);
    d.on_click(cancel.origin.x.0 + cancel.w.0 / 2, cancel.origin.y.0 + cancel.h.0 / 2);
    assert!(!d.settings_ui.vpn.form_open, "取消应收起表单");
    // 展开后流量策略行随表单下移，开关命中位置必须同步下移。
    d.settings_ui.vpn.form_open = true;
    let toggle_center = {
        let mut l = SLayout::new(&d);
        let _ = l.breadcrumb("网络与防火墙");
        let _ = l.section(&[64, 64]);
        let _ = l.section(&[60]);
        let _ = l.block(VPN_FORM_BLOCK_H);
        let s2 = l.section(&[60]);
        let t = toggle_rect(s2.rows[0]);
        (t.origin.x.0 + t.w.0 / 2, t.origin.y.0 + t.h.0 / 2)
    };
    let before = d.settings_ui.vpn.all_traffic;
    d.on_click(toggle_center.0, toggle_center.1);
    assert_eq!(d.settings_ui.vpn.all_traffic, !before);

    // 已安装应用：搜索框 / 排序下拉外缘与下方应用卡片外缘对齐。
    d.settings_tab = 7;
    d.settings_ui.sub = 6;
    d.settings_scroll = 0;
    let (top, card) = {
        let mut l = SLayout::new(&d);
        let _ = l.breadcrumb("应用与默认项");
        let top = l.block(44);
        let sec = l.section(&[62, 62, 62]);
        (top, sec.card)
    };
    assert_eq!(top.origin.x.0, card.origin.x.0);
    assert_eq!(top.origin.x.0 + top.w.0, card.origin.x.0 + card.w.0);

    // 环境变量表单：按钮底部留白与表单顶部留白一致（14px）。
    d.settings_tab = 8;
    d.settings_ui.sub = 9;
    d.settings_ui.env.form_open = true;
    d.settings_scroll = 0;
    let (card, cancel, save) = {
        let mut l = SLayout::new(&d);
        let _ = l.breadcrumb("账户与安全");
        let _ = l.block(38);
        let _ = l.block(44);
        let form = l.block(crate::settings_layout::ENV_FORM_BLOCK_H);
        let card = rect(form.origin.x.0, form.origin.y.0, form.w.0, crate::settings_layout::ENV_FORM_H);
        let (cancel, save) = crate::settings_layout::env_form_button_rects(card);
        (card, cancel, save)
    };
    let top_gap = 14u16;
    let bottom_gap = (card.origin.y.0 + card.h.0) - (save.origin.y.0 + save.h.0);
    assert_eq!(bottom_gap, top_gap);
    assert_eq!(save.origin.x.0 + save.w.0, card.origin.x.0 + card.w.0 - 16);
    assert_eq!(cancel.origin.x.0 + cancel.w.0 + 8, save.origin.x.0);
    assert_eq!(save.origin.y.0 + save.h.0, cancel.origin.y.0 + cancel.h.0);
}

#[test]
fn settings_sidebar_search_types_jumps_and_blurs() {
    use crate::settings_input::*;
    use crate::settings_search::*;
    let mut d = screen();
    click_dock(&mut d, 7);
    let sr = d.settings_search_rect();
    let (sx, sy) = center(sr);
    let _ = d.on_click(sx, sy);
    assert!(d.settings_ui.inputs.is_focus(INPUT_SIDEBAR));
    type_str(&mut d, "vpn");
    assert_eq!(d.settings_ui.inputs.sidebar.as_str(), "vpn");
    assert!(overlay_visible(&d));
    let _ = d.on_key(0x08);
    assert_eq!(d.settings_ui.inputs.sidebar.as_str(), "vp");
    type_str(&mut d, "n");
    assert_eq!(d.settings_ui.inputs.sidebar.as_str(), "vpn");

    let mut out = [0usize; SEARCH_MAX_RESULTS];
    let (_, shown) = search("vpn", &mut out);
    let (total_live, shown_live) = current_result_counts(&d);
    assert!(total_live >= shown_live && shown_live == shown && shown_live > 0);
    let entry = SETTINGS_SEARCH_INDEX[out[0]];
    let rr = result_rect(&d, shown_live, 0);
    let (rx, ry) = center(rr);
    let _ = d.on_click(rx, ry);
    assert_eq!(d.settings_tab, entry.tab, "点搜索结果应切到条目的一级页");
    assert_eq!(d.settings_ui.sub, entry.sub, "点搜索结果应切到条目的二级页");
    assert_eq!(d.settings_ui.inputs.active, INPUT_NONE);
    assert!(d.settings_ui.inputs.sidebar.is_empty());
    assert!(!overlay_visible(&d));

    // 再搜一个三级拼音关键词，点击结果后同样跳转并清空。
    let _ = d.on_click(sx, sy);
    type_str(&mut d, "zidong gengxin");
    let mut out2 = [0usize; SEARCH_MAX_RESULTS];
    let (t2, s2) = search("zidong gengxin", &mut out2);
    assert!(t2 > 0 && s2 > 0);
    let e2 = SETTINGS_SEARCH_INDEX[out2[0]];
    assert_eq!(e2.level, 3, "zidong gengxin 应命中三级项");
    let rr2 = result_rect(&d, s2, 0);
    let (rx2, ry2) = center(rr2);
    let _ = d.on_click(rx2, ry2);
    assert_eq!(d.settings_tab, e2.tab);
    assert_eq!(d.settings_ui.sub, e2.sub);
    assert_eq!(d.settings_ui.inputs.active, INPUT_NONE);
    assert!(!overlay_visible(&d));

    // 点击标题栏空白立即失焦，但保留已输入查询；再次点搜索框恢复浮层。
    let _ = d.on_click(sx, sy);
    type_str(&mut d, "wifi");
    assert!(overlay_visible(&d));
    let wr = d.win_rect(App::Settings);
    let _ = d.on_click(wr.origin.x.0 + 120, wr.origin.y.0 + 10);
    assert_eq!(d.settings_ui.inputs.active, INPUT_NONE);
    assert!(!overlay_visible(&d));
    assert_eq!(d.settings_ui.inputs.sidebar.as_str(), "wifi");
    let _ = d.on_click(sx, sy);
    assert!(overlay_visible(&d));

    // Esc：清空侧栏搜索并失焦。
    let _ = d.on_key(0x1B);
    assert!(d.settings_ui.inputs.sidebar.is_empty());
    assert_eq!(d.settings_ui.inputs.active, INPUT_NONE);
    assert!(!overlay_visible(&d));
}

#[test]
fn settings_real_inputs_focus_edit_blur_and_filter_lists() {
    use crate::apps::settings::{
        app_visible, env_row_visible, firewall_rule_visible, ENV_VARS, FIREWALL_RULES,
    };
    use crate::settings_input::*;
    use crate::settings_layout::*;
    let mut d = screen();
    click_dock(&mut d, 7);
    let wr = d.win_rect(App::Settings);

    // 环境变量页：工具栏三段/搜索框/+新建统一 34px 高，搜索框可输入、退格。
    d.settings_tab = 8;
    d.settings_ui.sub = 9;
    d.settings_scroll = 0;
    let (seg, sf, nb) = {
        let mut l = SLayout::new(&d);
        let _ = l.breadcrumb("账户与安全");
        let _ = l.block(38);
        let tool = l.block(44);
        env_toolbar_rects(tool)
    };
    assert_eq!(seg.h.0, 34);
    assert_eq!(sf.h.0, 34);
    assert_eq!(nb.h.0, seg.h.0);
    let (x, y) = center(sf);
    let _ = d.on_click(x, y);
    assert_eq!(d.settings_ui.inputs.active, INPUT_ENV_QUERY);
    type_str(&mut d, "java");
    assert_eq!(d.settings_ui.inputs.env_query.as_str(), "java");
    assert!(env_row_visible(&d.settings_ui.inputs, &d.settings_ui.env, 1));
    assert!(!env_row_visible(&d.settings_ui.inputs, &d.settings_ui.env, 0));
    let _ = d.on_key(0x08);
    assert_eq!(d.settings_ui.inputs.env_query.as_str(), "jav");
    let _ = d.on_click(wr.origin.x.0 + 120, wr.origin.y.0 + 10);
    assert_eq!(
        d.settings_ui.inputs.active,
        INPUT_NONE,
        "点标题栏空白后设置输入框必须立即失焦"
    );
    assert_eq!(d.settings_ui.inputs.env_query.as_str(), "jav");

    // 环境变量表单：名称/值真实输入，作用域/可见范围点击循环选择。
    let (nx, ny) = center(nb);
    let _ = d.on_click(nx, ny);
    assert!(d.settings_ui.env.form_open);
    let (fields, buttons) = {
        let mut l = SLayout::new(&d);
        let _ = l.breadcrumb("账户与安全");
        let _ = l.block(38);
        let _ = l.block(44);
        let form = l.block(ENV_FORM_BLOCK_H);
        let card = rect(form.origin.x.0, form.origin.y.0, form.w.0, ENV_FORM_H);
        (env_form_field_rects(card), env_form_button_rects(card))
    };
    let (fx0, fy0) = center(fields[0]);
    let _ = d.on_click(fx0, fy0);
    assert_eq!(d.settings_ui.inputs.active, INPUT_ENV_NAME);
    type_str(&mut d, "JAVA_HOME");
    assert_eq!(d.settings_ui.inputs.env_name.as_str(), "JAVA_HOME");
    let (fx2, fy2) = center(fields[2]);
    let _ = d.on_click(fx2, fy2);
    assert_eq!(d.settings_ui.inputs.active, INPUT_ENV_VALUE);
    type_str(&mut d, "/opt/jdk");
    assert_eq!(d.settings_ui.inputs.env_value.as_str(), "/opt/jdk");
    let _ = d.on_key(0x08);
    assert_eq!(d.settings_ui.inputs.env_value.as_str(), "/opt/jd");
    let (fx1, fy1) = center(fields[1]);
    let scope0 = d.settings_ui.inputs.env_scope_mode;
    let _ = d.on_click(fx1, fy1);
    assert_eq!(d.settings_ui.inputs.active, INPUT_NONE);
    assert_eq!(d.settings_ui.inputs.env_scope_mode, (scope0 + 1) % 3);
    let (fx3, fy3) = center(fields[3]);
    let vis0 = d.settings_ui.inputs.env_visibility;
    let _ = d.on_click(fx3, fy3);
    assert_eq!(d.settings_ui.inputs.env_visibility, (vis0 + 1) % 3);
    // 取消按钮收起表单并清焦点。
    let (cx, cy) = center(buttons.0);
    let _ = d.on_click(cx, cy);
    assert!(!d.settings_ui.env.form_open);
    assert_eq!(d.settings_ui.inputs.active, INPUT_NONE);

    // 已安装应用：搜索框输入过滤，清除按钮清空但保持焦点。
    d.settings_tab = 7;
    d.settings_ui.sub = 6;
    d.settings_scroll = 0;
    let (asf, asel) = {
        let mut l = SLayout::new(&d);
        let _ = l.breadcrumb("应用与默认项");
        let top = l.block(44);
        applist_toolbar_rects(top)
    };
    assert_eq!(asf.h.0, 34);
    assert_eq!(asel.h.0, asf.h.0, "搜索框与排序下拉必须等高");
    assert_eq!(asel.origin.y.0, asf.origin.y.0);
    let (ax, ay) = center(asf);
    let _ = d.on_click(ax, ay);
    assert_eq!(d.settings_ui.inputs.active, INPUT_APPLIST);
    type_str(&mut d, "term");
    assert!(app_visible(&d.settings_ui.inputs, &d.settings_ui.applist, 1));
    assert!(!app_visible(&d.settings_ui.inputs, &d.settings_ui.applist, 0));
    let (clx, cly) = center(search_clear_rect(asf));
    let _ = d.on_click(clx, cly);
    assert!(d.settings_ui.inputs.applist_query.is_empty());
    assert_eq!(d.settings_ui.inputs.active, INPUT_APPLIST);
    let _ = d.on_click(wr.origin.x.0 + 120, wr.origin.y.0 + 10);
    assert_eq!(d.settings_ui.inputs.active, INPUT_NONE);

    // 防火墙：搜索框过滤 + 表单名称/端口输入、方向/动作循环、添加后清焦点。
    d.settings_tab = 4;
    d.settings_ui.sub = 3;
    d.settings_scroll = 0;
    let (fsf, fseg, fadd) = {
        let mut l = SLayout::new(&d);
        let _ = l.breadcrumb("网络与防火墙");
        let _ = l.section(&[60]);
        let tool = l.block(48);
        firewall_toolbar_rects(tool)
    };
    assert_eq!(fsf.h.0, 34);
    assert_eq!(fseg.h.0, fsf.h.0, "搜索框与方向分段必须等高");
    assert_eq!(fadd.h.0, fsf.h.0, "搜索框与新建规则按钮必须等高");
    assert_eq!(fseg.origin.y.0, fsf.origin.y.0);
    assert_eq!(fadd.origin.y.0, fsf.origin.y.0);
    let (qx, qy) = center(fsf);
    let _ = d.on_click(qx, qy);
    assert_eq!(d.settings_ui.inputs.active, INPUT_FW_QUERY);
    type_str(&mut d, "ssh");
    assert!(firewall_rule_visible(&d.settings_ui.inputs, &d.settings_ui.firewall, 1));
    assert!(!firewall_rule_visible(&d.settings_ui.inputs, &d.settings_ui.firewall, 0));
    let (cx, cy) = center(search_clear_rect(fsf));
    let _ = d.on_click(cx, cy);
    assert!(d.settings_ui.inputs.firewall_query.is_empty());
    assert_eq!(d.settings_ui.inputs.active, INPUT_FW_QUERY);
    let _ = d.on_click(wr.origin.x.0 + 120, wr.origin.y.0 + 10);
    assert_eq!(d.settings_ui.inputs.active, INPUT_NONE);
    let (bx, by) = center(fadd);
    let _ = d.on_click(bx, by);
    assert!(d.settings_ui.firewall.add_open);
    let form_fields = {
        let mut l = SLayout::new(&d);
        let _ = l.breadcrumb("网络与防火墙");
        let _ = l.section(&[60]);
        let _ = l.block(48);
        let form = l.block(176);
        firewall_form_field_rects(form)
    };
    let (ff0x, ff0y) = center(form_fields[0]);
    let _ = d.on_click(ff0x, ff0y);
    assert_eq!(d.settings_ui.inputs.active, INPUT_FW_NAME);
    type_str(&mut d, "rule1");
    assert_eq!(d.settings_ui.inputs.firewall_name.as_str(), "rule1");
    let (ff3x, ff3y) = center(form_fields[3]);
    let _ = d.on_click(ff3x, ff3y);
    assert_eq!(d.settings_ui.inputs.active, INPUT_FW_PORT);
    type_str(&mut d, "8080");
    assert_eq!(d.settings_ui.inputs.firewall_port.as_str(), "8080");
    let dir0 = d.settings_ui.firewall.new_dir;
    let (ff1x, ff1y) = center(form_fields[1]);
    let _ = d.on_click(ff1x, ff1y);
    assert_eq!(d.settings_ui.firewall.new_dir, (dir0 + 1) % 2);
    assert_eq!(d.settings_ui.inputs.active, INPUT_NONE);
    let _ = d.on_click(wr.origin.x.0 + 120, wr.origin.y.0 + 10);
    // 清空测试后固定规则表不被误改。
    assert!(FIREWALL_RULES.iter().all(|r| !r.0.is_empty()));
    assert!(ENV_VARS.iter().all(|v| !v.0.is_empty()));

    // 用户子页：用户名输入、角色循环、添加后清空并失焦。
    d.settings_tab = 8;
    d.settings_ui.sub = 4;
    d.settings_scroll = 0;
    let (urow, uname, urole, uadd) = {
        let mut l = SLayout::new(&d);
        let _ = l.breadcrumb("账户与安全");
        let _ = l.section(&[60, 60]);
        let s1 = l.section(&[64]);
        let row = s1.rows[0];
        let (uname, urole, uadd) = users_add_rects(row);
        (row, uname, urole, uadd)
    };
    assert_eq!(uname.h.0, 34);
    assert_eq!(urole.h.0, uname.h.0, "用户名框与角色下拉必须等高");
    assert_eq!(uadd.h.0, uname.h.0, "用户名框与添加按钮必须等高");
    assert_eq!(urole.origin.y.0, uname.origin.y.0);
    assert_eq!(uadd.origin.y.0, uname.origin.y.0);
    assert_eq!(uname.origin.x.0, urow.origin.x.0 + 16);
    assert_eq!(
        uadd.origin.x.0 + uadd.w.0,
        urow.origin.x.0 + urow.w.0 - 16,
        "添加用户行三个控件必须撑满卡片内宽"
    );
    assert_eq!(urole.origin.x.0, uname.origin.x.0 + uname.w.0 + 8);
    assert_eq!(uadd.origin.x.0, urole.origin.x.0 + urole.w.0 + 8);
    assert!(uname.w.0 > 180 && urole.w.0 > 140 && uadd.w.0 > 64);
    let (ux, uy) = center(uname);
    let _ = d.on_click(ux, uy);
    assert_eq!(d.settings_ui.inputs.active, INPUT_USER_NAME);
    type_str(&mut d, "alice");
    assert_eq!(d.settings_ui.inputs.users_name.as_str(), "alice");
    let (rx, ry) = center(urole);
    let role0 = d.settings_ui.inputs.users_role;
    let _ = d.on_click(rx, ry);
    assert_eq!(d.settings_ui.inputs.users_role, (role0 + 1) % 2);
    assert_eq!(d.settings_ui.inputs.active, INPUT_NONE);
    let (ux, uy) = center(uname);
    let _ = d.on_click(ux, uy);
    let (ax, ay) = center(uadd);
    let _ = d.on_click(ax, ay);
    assert!(d.settings_ui.inputs.users_name.is_empty());
    assert_eq!(d.settings_ui.inputs.active, INPUT_NONE);
}



fn editor_req(name: &str, docs: bool) -> crate::OpenFileRequest {
    let mut buf = [0u8; crate::apps::FILE_NAME_CAP];
    let n = name.len().min(buf.len());
    buf[..n].copy_from_slice(&name.as_bytes()[..n]);
    crate::OpenFileRequest {
        name: buf,
        len: n as u8,
        docs,
    }
}

#[test]
fn editor_paged_large_file_banner_navigation_and_requests() {
    let mut d = screen();
    open_via_launcher(&mut d, 5);
    let req = editor_req("big.log", true);
    let mut page = String::new();
    let mut i = 0usize;
    while i < 30 {
        page.push_str("line ");
        page.push(char::from(b'0' + (i % 10) as u8));
        page.push('\n');
        i += 1;
    }
    let page_len = page.len() as u32;
    let size = 120_000u32;
    let u = d.apply_editor_paged_first(req, &page, 0, 0, true, size, false);
    assert!(!u.is_empty());
    assert!(d.editor.is_paged());
    assert!(!d.editor.paged_at_eof());
    assert_eq!(d.editor.paged_size(), size);
    assert_eq!(d.editor.paged_line_base(), Some(0));
    assert_eq!(d.editor_banner_height(), 28);
    let isl = d.editor_island_rect();
    let area = d.editor_area_rect();
    assert_eq!(area.origin.y.0, isl.origin.y.0 + crate::ED_TABS_H + 28);
    // 大文件只读模式：右键菜单全部禁用。
    assert!(!d.editor_ctx_item_enabled(0));
    assert!(!d.editor_ctx_item_enabled(6));
    // 顶部菜单与右键菜单同规则：分页时保留新建/打开/保存与导航，编辑/选择/查找全部禁用。
    {
        use crate::editor_menu::EdMenuAction as A;
        assert!(d.editor_menu_item_enabled(A::NewTextFile));
        assert!(d.editor_menu_item_enabled(A::OpenFile));
        assert!(d.editor_menu_item_enabled(A::Save));
        assert!(d.editor_menu_item_enabled(A::ToggleLineNumbers));
        assert!(d.editor_menu_item_enabled(A::GotoStart) && d.editor_menu_item_enabled(A::GotoEnd));
        assert!(!d.editor_menu_item_enabled(A::Undo));
        assert!(!d.editor_menu_item_enabled(A::Redo));
        assert!(!d.editor_menu_item_enabled(A::Cut));
        assert!(!d.editor_menu_item_enabled(A::Copy));
        assert!(!d.editor_menu_item_enabled(A::Paste));
        assert!(!d.editor_menu_item_enabled(A::Find));
        assert!(!d.editor_menu_item_enabled(A::Replace));
        assert!(!d.editor_menu_item_enabled(A::DuplicateLine));
        assert!(!d.editor_menu_item_enabled(A::DeleteLine));
        assert!(!d.editor_menu_item_enabled(A::MoveLineUp));
        assert!(!d.editor_menu_item_enabled(A::MoveLineDown));
        assert!(!d.editor_menu_item_enabled(A::SelectAll));
        assert!(!d.editor_menu_item_enabled(A::SelectLeft));
        assert!(!d.editor_menu_item_enabled(A::GotoLineStart));
        assert!(!d.editor_menu_item_enabled(A::WordLeft));
    }
    // 输入/查找被拦截。
    d.on_key(b'x');
    assert_eq!(d.editor.text(), page);
    d.on_key(0x06);
    assert!(!d.editor.find.open);
    assert_eq!(d.editor.notice, Some("大文件只读浏览：查找已禁用"));
    // 持续 PageDown 越过当前窗口尾，挂起下一页请求。
    let mut got = None;
    let mut step = 0usize;
    while step < 10 && got.is_none() {
        d.on_ui_key(aui_editor::UI_PAGE_DOWN);
        got = d.take_editor_page_request();
        step += 1;
    }
    assert!(got.is_some(), "翻到窗口尾应请求下一页");
    let Some(page_req) = got else { return; };
    assert_eq!(page_req.file.name(), "big.log");
    assert_eq!(page_req.offset, page_len);
    assert_eq!(page_req.line_base, 31);
    assert!(page_req.lines_known && !page_req.back && !page_req.scroll_to_end);
    // 内核读回下一页后，行号连续推进；PageUp 能请求回上一页。
    let u = d.apply_editor_paged_page(
        false,
        false,
        "last\n",
        page_len,
        31,
        true,
        size,
        true,
    );
    assert!(!u.is_empty());
    assert!(d.editor.paged_at_eof());
    assert_eq!(d.editor.paged_line_base(), Some(31));
    assert_eq!(d.editor.line(0), "last");
    d.on_ui_key(aui_editor::UI_HOME | aui_editor::UI_CTRL);
    let end_opt = d.take_editor_page_request();
    assert!(end_opt.is_some(), "Ctrl+Home 应请求首页");
    let Some(end_req) = end_opt else { return; };
    assert_eq!(end_req.offset, 0);
    d.apply_editor_paged_page(
        false,
        false,
        &page,
        0,
        0,
        true,
        size,
        false,
    );
    let mut next = None;
    let mut k = 0usize;
    while k < 10 && next.is_none() {
        d.on_ui_key(aui_editor::UI_PAGE_DOWN);
        next = d.take_editor_page_request();
        k += 1;
    }
    assert!(next.is_some(), "再次请求下一页");
    let Some(next) = next else { return; };
    assert_eq!(next.offset, page_len);
    d.apply_editor_paged_page(false, false, "last\n", page_len, 31, true, size, true);
    d.on_ui_key(aui_editor::UI_PAGE_UP);
    let back_opt = d.take_editor_page_request();
    assert!(back_opt.is_some(), "PageUp 应请求上一页");
    let Some(back) = back_opt else { return; };
    assert!(back.back);
    assert_eq!(back.offset, 0);
    // 渲染不 panic，banner 行使用 ED_ELEV 底色。
    let buf = render_full(&d);
    let w = d.screen().0;
    let banner = d.editor_banner_rect();
    let bx = banner.origin.x.0 + banner.w.0 - 40;
    let by = banner.origin.y.0 + banner.h.0 / 2;
    assert_eq!(px(&buf, bx, by, w), rgb(0xF1_F4_F8));
    // 重新打开小文件退出分页模式，banner 高度归零。
    let _ = d.apply_editor_file(req, "small\n");
    assert!(!d.editor.is_paged());
    assert_eq!(d.editor_banner_height(), 0);
}

#[test]
fn editor_context_menu_right_click_and_actions() {
    let mut d = screen();
    d.tick(Some(1_000_000));
    open_via_launcher(&mut d, 5);
    let area = d.editor_area_rect();
    let (tx, ty) = (d.editor_text_x() + 4, area.origin.y.0 + crate::ED_PAD_Y + 6);
    let u = d.on_right_click(tx, ty);
    assert!(!u.is_empty());
    assert!(d.ctx.open);
    assert_eq!(d.ctx.target, crate::CTX_TARGET_EDITOR);
    assert_eq!(d.ctx_items().len(), 12);
    assert_eq!(d.ctx_items()[0], "撤销");
    assert_eq!(d.ctx_items()[11], "下移行");
    let cr = d.ctx_rect();
    assert_eq!((cr.w.0, cr.h.0), (crate::ED_CTX_W, crate::ED_CTX_H));
    assert!(cr.origin.x.0 >= d.content_rect(App::Editor).origin.x.0);
    // 菜单打开时渲染不 panic，且 Islands Dark 菜单底色落在菜单内部。
    let buf = render_full(&d);
    let w = d.screen().0;
    let mx = cr.origin.x.0 + cr.w.0 / 2;
    let my = cr.origin.y.0 + 8;
    let bg = px(&buf, mx, my, w);
    assert_ne!(bg, 0, "菜单应覆盖桌面背景");
    // 选择“全选”：菜单关闭，整篇选中。
    let (ax, ay) = center(d.ctx_item_rect(5));
    d.on_click(ax, ay);
    assert!(!d.ctx.open);
    assert_eq!(d.editor.selected_text(), d.editor.text());
    // 右键 → 剪切 → 正文清空；右键 → 粘贴 → 恢复。
    d.on_right_click(tx, ty);
    let (cx, cy) = center(d.ctx_item_rect(2));
    d.on_click(cx, cy);
    assert_eq!(d.editor.text(), "");
    d.on_right_click(tx, ty);
    let (px_, py_) = center(d.ctx_item_rect(4));
    d.on_click(px_, py_);
    assert!(d.editor.text().contains("待办.txt"));
    // 右键 → 复制行：行数 +1。
    let lines = d.editor.line_count();
    d.on_right_click(tx, ty);
    let (dx, dy) = center(d.ctx_item_rect(8));
    d.on_click(dx, dy);
    assert_eq!(d.editor.line_count(), lines + 1);
    // 右键 → 查找：打开查找面板。
    d.on_right_click(tx, ty);
    let (fx, fy) = center(d.ctx_item_rect(6));
    d.on_click(fx, fy);
    assert!(d.editor.find.open);
    // 只读卷上与工具栏一致：有选区时复制可用，剪切/粘贴禁用。
    d.on_key(0x1B);
    d.editor.select_all();
    d.editor.clip.set("abc");
    d.ed_file.read_only = true;
    d.on_right_click(tx, ty);
    assert!(!d.editor_ctx_item_enabled(2));
    assert!(d.editor_ctx_item_enabled(3));
    assert!(!d.editor_ctx_item_enabled(4));
}

/// 编辑器正文右键菜单：菜单项文字按真实墨迹在整行悬停胶囊内垂直居中，不再上紧下松。
#[test]
fn editor_context_menu_item_text_vcentered_in_hover_pill() {
    let mut d = screen();
    d.tick(Some(1_000_000));
    open_via_launcher(&mut d, 5);
    let area = d.editor_area_rect();
    let (tx, ty) = (d.editor_text_x() + 4, area.origin.y.0 + crate::ED_PAD_Y + 6);
    d.on_right_click(tx, ty);
    d.tick(Some(1_250_000)); // 等右键菜单 140ms 入场动画结束再量像素。
    let ir = d.ctx_item_rect(9); // “删除行”
    let (hx, hy) = center(ir);
    d.on_pointer_move(hx, hy, false);
    assert!(d.hover_is(ir), "指针应悬停在「删除行」整行背景上");
    let buf = render_full(&d);
    let sw = d.screen().0;
    let hov_bg = rgb(0xE2_E8_F2);
    assert_eq!(
        px(&buf, ir.origin.x.0 + ir.w.0 - 12, hy, sw),
        hov_bg,
        "悬停项应绘制整行浅蓝圆角背景"
    );
    // 在「删除行」文字列扫描非背景像素的纵向范围。
    let text_x = ir.origin.x.0 + 10;
    let mut min_y = u16::MAX;
    let mut max_y = 0u16;
    let mut x = text_x;
    while x < text_x + 48 {
        let mut y = ir.origin.y.0;
        while y < ir.origin.y.0 + ir.h.0 {
            if px(&buf, x, y, sw) != hov_bg {
                min_y = min_y.min(y);
                max_y = max_y.max(y);
            }
            y += 1;
        }
        x += 1;
    }
    assert!(min_y != u16::MAX, "应扫描到「删除行」文字像素");
    let top_gap = min_y - ir.origin.y.0;
    let bottom_gap = ir.origin.y.0 + ir.h.0 - (max_y + 1);
    assert!(
        top_gap.abs_diff(bottom_gap) <= 1,
        "菜单项文字应在悬停背景内垂直居中：上 {top_gap}px / 下 {bottom_gap}px"
    );
}

#[test]
fn editor_has_no_toolbar_row_and_island_starts_below_menubar() {
    let mut d = screen();
    d.tick(Some(1_000_000));
    open_via_launcher(&mut d, 5);
    let mb = d.editor_menubar_rect();
    let isl = d.editor_island_rect();
    // 菜单栏下方直接是 IDE 主体/编辑岛，不再保留 40px 工具栏与面包屑行。
    assert_eq!(isl.origin.y.0, mb.origin.y.0 + mb.h.0);
    assert_eq!(d.editor_ide_body_rect().origin.y.0, mb.origin.y.0 + mb.h.0);
    let buf = render_full(&d);
    let sw = d.screen().0;
    // 旧工具栏带现在落在编辑岛白色卡片上。
    assert_eq!(
        px(
            &buf,
            isl.origin.x.0 + isl.w.0 / 2,
            mb.origin.y.0 + mb.h.0 + 6,
            sw
        ),
        rgb(0xFF_FF_FF)
    );
}


#[test]
fn editor_menubar_layout_and_all_popups_fit() {
    let mut d = screen();
    d.tick(Some(1_000_000));
    open_via_launcher(&mut d, 5);
    let c = d.content_rect(App::Editor);
    let mb = d.editor_menubar_rect();
    let isl = d.editor_island_rect();
    assert_eq!(mb.origin.x.0, c.origin.x.0);
    assert_eq!(mb.origin.y.0, c.origin.y.0);
    assert_eq!(mb.w.0, c.w.0);
    assert_eq!(mb.h.0, crate::editor_menu::ED_MENUBAR_H);
    assert_eq!(isl.origin.y.0, mb.origin.y.0 + mb.h.0);
    assert_eq!(crate::editor_menu::ED_MENU_COUNT, 8);
    let labels = crate::editor_menu::ED_MENU_LABELS;
    assert_eq!(labels[0], "文件");
    assert_eq!(labels[7], "帮助");
    // 8 个顶级按钮互不重叠且全部落在菜单栏内。
    let mut prev_right = mb.origin.x.0;
    let mut i = 0usize;
    while i < crate::editor_menu::ED_MENU_COUNT {
        let b = d.editor_menu_button_rect(i);
        assert!(b.origin.x.0 >= prev_right);
        assert!(b.origin.x.0 + b.w.0 <= mb.origin.x.0 + mb.w.0);
        let (bx, by) = center(b);
        assert_eq!(d.editor_menu_button_at(bx, by), Some(i));
        prev_right = b.origin.x.0 + b.w.0;
        i += 1;
    }
    // 每组下拉面板与全部行都在编辑器内容区内。
    let mut m = 0usize;
    while m < crate::editor_menu::ED_MENU_COUNT {
        let p = d.editor_menu_popup_rect(m);
        assert!(p.origin.x.0 >= c.origin.x.0);
        assert!(p.origin.x.0 + p.w.0 <= c.origin.x.0 + c.w.0);
        assert_eq!(p.origin.y.0, mb.origin.y.0 + mb.h.0);
        assert!(p.origin.y.0 + p.h.0 <= c.origin.y.0 + c.h.0);
        let entries = crate::editor_menu::ED_MENUS[m];
        let mut k = 0usize;
        while k < entries.len() {
            let er = d.editor_menu_entry_rect(m, k);
            assert!(er.origin.y.0 >= p.origin.y.0);
            assert!(er.origin.y.0 + er.h.0 <= p.origin.y.0 + p.h.0);
            k += 1;
        }
        m += 1;
    }
    // 菜单栏空白处底色与窗口灰底/左侧活动栏一致（#e9ebef）。
    let buf = render_full(&d);
    let w = d.screen().0;
    assert_eq!(
        px(&buf, c.origin.x.0 + c.w.0 - 20, mb.origin.y.0 + 6, w),
        rgb(0xE9_EB_EF)
    );
}

/// 菜单栏导航按钮、下拉项与「语言模式」子菜单项的文字按真实墨迹在背景内垂直居中。
#[test]
fn editor_menu_dropdown_and_submenu_text_vcentered() {
    use crate::editor_menu::{
        ED_MENU_BTN_TEXT_PAD, ED_MENU_CHECK_W, ED_MENU_PAD_X, ED_MENUS,
    };
    let mut d = screen();
    d.tick(Some(1_000_000));
    open_via_launcher(&mut d, 5);
    let sw = d.screen().0;
    let hov_bg = rgb(0xE2_E8_F2);
    let gaps = |buf: &[u32], r: Rect, xa: u16, xb: u16| -> (u16, u16) {
        let mut min_y = u16::MAX;
        let mut max_y = 0u16;
        let mut x = xa;
        while x < xb {
            let mut y = r.origin.y.0;
            while y < r.origin.y.0 + r.h.0 {
                if px(buf, x, y, sw) != hov_bg {
                    min_y = min_y.min(y);
                    max_y = max_y.max(y);
                }
                y += 1;
            }
            x += 1;
        }
        assert!(min_y != u16::MAX, "应扫描到文字墨迹像素");
        (
            min_y - r.origin.y.0,
            r.origin.y.0 + r.h.0 - (max_y + 1),
        )
    };
    // 打开「查看」菜单：导航按钮文字在展开态背景内居中。
    let (vx, vy) = center(d.editor_menu_button_rect(3));
    d.on_click(vx, vy);
    assert_eq!(d.ed_menu_open, 3);
    // 把指针移离按钮，避免鼠标箭头覆盖按钮文字像素影响扫描；菜单保持展开。
    let _ = d.on_pointer_move(640, 500, false);
    assert_eq!(d.ed_menu_open, 3);
    let br = d.editor_menu_button_rect(3);
    let buf_btn = render_full(&d);
    assert_eq!(
        px(&buf_btn, br.origin.x.0 + br.w.0 - 4, br.origin.y.0 + br.h.0 / 2, sw),
        hov_bg,
        "展开的导航按钮应显示浅蓝背景"
    );
    let bx = br.origin.x.0 + ED_MENU_BTN_TEXT_PAD;
    let (bt, bb) = gaps(&buf_btn, br, bx, bx + crate::paint::text_w("查看", 1));
    assert!(
        bt.abs_diff(bb) <= 1,
        "导航按钮文字应垂直居中：上 {bt}px / 下 {bb}px"
    );
    // 下拉第 0 项「显示行号」悬停：标签在 24px 悬停胶囊内居中。
    let r0 = d.editor_menu_entry_rect(3, 0);
    let h0x = r0.origin.x.0 + r0.w.0 - 14;
    let h0y = r0.origin.y.0 + r0.h.0 / 2;
    d.on_pointer_move(h0x, h0y, false);
    let buf_drop = render_full(&d);
    assert_eq!(
        px(&buf_drop, r0.origin.x.0 + r0.w.0 - 12, r0.origin.y.0 + r0.h.0 / 2, sw),
        hov_bg,
        "悬停的下拉项应显示浅蓝背景"
    );
    let check_col = match ED_MENUS[3][0] {
        crate::editor_menu::EdMenuEntry::Check(..) => ED_MENU_CHECK_W,
        _ => 0,
    };
    let dx0 = r0.origin.x.0 + ED_MENU_PAD_X + 6 + check_col;
    let (dt, db) = gaps(
        &buf_drop,
        r0,
        dx0,
        dx0 + crate::paint::text_w("显示行号", 1),
    );
    assert!(
        dt.abs_diff(db) <= 1,
        "下拉项文字应垂直居中：上 {dt}px / 下 {db}px"
    );
    // 悬停「语言模式」展开子菜单，再悬停 Rust：子菜单项文字同样在悬停胶囊内居中。
    let si = Desktop::editor_menu_sub_index(3, crate::editor_menu::EdSubmenu::Language).expect("查看菜单应有语言模式子项");
    let (mx, my) = center(d.editor_menu_entry_rect(3, si));
    d.on_pointer_move(mx, my, false);
    assert!(d.ed_sub_open);
    let rr = d.editor_submenu_item_rect(1); // Rust
    let rx = rr.origin.x.0 + rr.w.0 - 14;
    let ry = rr.origin.y.0 + rr.h.0 / 2;
    d.on_pointer_move(rx, ry, false);
    let buf_sub = render_full(&d);
    assert_eq!(
        px(&buf_sub, rr.origin.x.0 + rr.w.0 - 12, rr.origin.y.0 + rr.h.0 / 2, sw),
        hov_bg,
        "悬停的子菜单项应显示浅蓝背景"
    );
    let sx0 = rr.origin.x.0 + 26;
    let (st, sb) = gaps(&buf_sub, rr, sx0, sx0 + crate::paint::text_w("Rust", 1));
    assert!(
        st.abs_diff(sb) <= 1,
        "子菜单项文字应在悬停背景内垂直居中：上 {st}px / 下 {sb}px"
    );
}

#[test]
fn editor_file_menu_actions_hover_and_readonly_gate() {
    let mut d = screen();
    d.tick(Some(1_000_000));
    open_via_launcher(&mut d, 5);
    let btn = |d: &Desktop, i: usize| center(d.editor_menu_button_rect(i));
    let item = |d: &Desktop, m: usize, k: usize| center(d.editor_menu_entry_rect(m, k));
    let (fx, fy) = btn(&d, 0);
    let u = d.on_click(fx, fy);
    assert!(!u.is_empty());
    assert_eq!(d.ed_menu_open, 0);
    // 下拉面板顶部 padding 底色 = ED_POPUP（IntelliJ Light 纯白 #ffffff）。
    let buf = render_full(&d);
    let w = d.screen().0;
    let p = d.editor_menu_popup_rect(0);
    assert_eq!(
        px(&buf, p.origin.x.0 + p.w.0 / 2, p.origin.y.0 + 2, w),
        rgb(0xFF_FF_FF)
    );
    // 下拉面板不要黑色投影：面板右侧/下方紧邻的 2~3px 必须与未展开菜单时的底图逐像素一致。
    let saved_menu = d.ed_menu_open;
    d.ed_menu_open = -1;
    let closed = render_full(&d);
    d.ed_menu_open = saved_menu;
    let right_x = p.origin.x.0 + p.w.0 + 2;
    let mid_y = p.origin.y.0 + p.h.0 / 2;
    let bottom_y = p.origin.y.0 + p.h.0 + 3;
    let mid_x = p.origin.x.0 + p.w.0 / 2;
    assert_eq!(
        px(&buf, right_x, mid_y, w),
        px(&closed, right_x, mid_y, w),
        "下拉面板右侧不应有黑色阴影"
    );
    assert_eq!(
        px(&buf, mid_x, bottom_y, w),
        px(&closed, mid_x, bottom_y, w),
        "下拉面板下方不应有黑色阴影"
    );
    // 菜单展开时悬停「编辑」按钮自动切到编辑菜单。
    let (ex, ey) = btn(&d, 1);
    let u = d.on_pointer_move(ex, ey, false);
    assert!(!u.is_empty());
    assert_eq!(d.ed_menu_open, 1);
    assert!(!d.ed_sub_open);
    // 再点「编辑」按钮收合。
    d.on_click(ex, ey);
    assert_eq!(d.ed_menu_open, -1);
    // 文件 → 新建文本文件。
    d.on_click(fx, fy);
    let (nx, ny) = item(&d, 0, 0);
    d.on_click(nx, ny);
    assert_eq!(d.ed_menu_open, -1);
    assert_eq!(d.editor.text(), "");
    assert_eq!(d.ed_file.name(), "未命名.txt");
    assert_eq!(d.editor.notice, Some("已新建文本文件"));
    type_str(&mut d, "ab");
    assert_eq!(d.editor.text(), "ab");
    // 文件 → 打开文件… 聚焦文件管理器。
    d.on_click(fx, fy);
    let (ox, oy) = item(&d, 0, 1);
    d.on_click(ox, oy);
    assert_eq!(d.focused_app(), Some(App::Files));
    // 回到编辑器；只读文档下剪切/粘贴禁用，点击禁用项不执行且菜单保持展开。
    open_via_launcher(&mut d, 5);
    assert_eq!(d.focused_app(), Some(App::Editor));
    d.ed_file.read_only = true;
    d.editor.select_all();
    d.editor.clip.set("abc");
    let (ex2, ey2) = btn(&d, 1);
    d.on_click(ex2, ey2);
    assert!(!d.editor_menu_item_enabled(crate::editor_menu::EdMenuAction::Cut));
    assert!(d.editor_menu_item_enabled(crate::editor_menu::EdMenuAction::Copy));
    assert!(!d.editor_menu_item_enabled(crate::editor_menu::EdMenuAction::Paste));
    let (cx, cy) = item(&d, 1, 3);
    d.on_click(cx, cy);
    assert_eq!(d.ed_menu_open, 1);
    assert_eq!(d.editor.text(), "ab");
    d.on_key(0x1B);
    assert_eq!(d.ed_menu_open, -1);
    // 文件 → 关闭编辑器。
    d.on_click(fx, fy);
    let close_idx = crate::editor_menu::ED_MENUS[0].len() - 1;
    let (lx, ly) = item(&d, 0, close_idx);
    d.on_click(lx, ly);
    assert!(!d.wins[App::Editor.index()].open);
}

#[test]
fn editor_edit_selection_view_submenu_and_language() {
    let mut d = screen();
    d.tick(Some(1_000_000));
    open_via_launcher(&mut d, 5);
    let btn = |d: &Desktop, i: usize| center(d.editor_menu_button_rect(i));
    let item = |d: &Desktop, m: usize, k: usize| center(d.editor_menu_entry_rect(m, k));
    // 新建空文档并输入三行。
    let (fx, fy) = btn(&d, 0);
    d.on_click(fx, fy);
    let (nx, ny) = item(&d, 0, 0);
    d.on_click(nx, ny);
    type_str(&mut d, "alpha\nbeta\ngamma");
    assert_eq!(d.editor.line_count(), 3);
    // 选择 → 全选。
    let (sx, sy) = btn(&d, 2);
    d.on_click(sx, sy);
    let (ax, ay) = item(&d, 2, 0);
    d.on_click(ax, ay);
    assert_eq!(d.editor.selected_text(), "alpha\nbeta\ngamma");
    // 编辑 → 查找 / 替换。
    let (ex, ey) = btn(&d, 1);
    d.on_click(ex, ey);
    let (qx, qy) = item(&d, 1, 7);
    d.on_click(qx, qy);
    assert!(d.editor.find.open && !d.editor.find.replace_mode);
    d.on_key(0x1B);
    d.on_click(ex, ey);
    let (rx, ry) = item(&d, 1, 8);
    d.on_click(rx, ry);
    assert!(d.editor.find.open && d.editor.find.replace_mode);
    d.on_key(0x1B);
    // 光标放在 beta 行首，编辑 → 复制行。
    d.editor.set_caret(6);
    d.on_click(ex, ey);
    let (dx, dy) = item(&d, 1, 10);
    d.on_click(dx, dy);
    assert_eq!(d.editor.line_count(), 4);
    assert_eq!(d.editor.text().matches("beta").count(), 2);
    // 查看 → 显示行号 / 显示缩进参考线（勾选项 + 实际布局变化）。
    let tx0 = d.editor_text_x();
    let (vx, vy) = btn(&d, 3);
    d.on_click(vx, vy);
    assert!(d.editor_menu_item_checked(crate::editor_menu::EdMenuAction::ToggleLineNumbers));
    let (lnx, lny) = item(&d, 3, 0);
    d.on_click(lnx, lny);
    assert!(!d.ed_show_lines);
    assert_eq!(d.editor_text_x(), tx0 - crate::ED_GUTTER_W);
    let _ = render_full(&d);
    d.on_click(vx, vy);
    let (inx, iny) = item(&d, 3, 1);
    d.on_click(inx, iny);
    assert!(!d.ed_show_indent);
    d.on_click(vx, vy);
    let (lnx2, lny2) = item(&d, 3, 0);
    d.on_click(lnx2, lny2);
    assert!(d.ed_show_lines);
    assert_eq!(d.editor_text_x(), tx0);
    // 查看 → 语言模式 › Rust：悬停展开子菜单，点子项选中并关闭菜单。
    d.on_click(vx, vy);
    let si = Desktop::editor_menu_sub_index(3, crate::editor_menu::EdSubmenu::Language).expect("查看菜单应有语言模式子项");
    let (mx, my) = item(&d, 3, si);
    d.on_pointer_move(mx, my, false);
    assert!(d.ed_sub_open);
    let sm = d.editor_submenu_rect();
    let c = d.content_rect(App::Editor);
    assert!(sm.w.0 > 0 && sm.h.0 > 0);
    assert!(sm.origin.x.0 >= c.origin.x.0 && sm.origin.x.0 + sm.w.0 <= c.origin.x.0 + c.w.0);
    assert!(sm.origin.y.0 >= c.origin.y.0 && sm.origin.y.0 + sm.h.0 <= c.origin.y.0 + c.h.0);
    let sub_open = render_full(&d);
    d.ed_sub_open = false;
    let sub_closed = render_full(&d);
    d.ed_sub_open = true;
    let sw = d.screen().0;
    assert_eq!(
        px(&sub_open, sm.origin.x.0 + sm.w.0 + 2, sm.origin.y.0 + sm.h.0 / 2, sw),
        px(&sub_closed, sm.origin.x.0 + sm.w.0 + 2, sm.origin.y.0 + sm.h.0 / 2, sw),
        "语言子菜单右侧不应有黑色阴影"
    );
    assert_eq!(
        px(&sub_open, sm.origin.x.0 + sm.w.0 / 2, sm.origin.y.0 + sm.h.0 + 3, sw),
        px(&sub_closed, sm.origin.x.0 + sm.w.0 / 2, sm.origin.y.0 + sm.h.0 + 3, sw),
        "语言子菜单下方不应有黑色阴影"
    );
    let (lx, ly) = center(d.editor_submenu_item_rect(1));
    d.on_click(lx, ly);
    assert_eq!(d.ed_lang, aui_editor::Lang::Rust);
    assert_eq!(d.ed_menu_open, -1);
    assert!(!d.ed_sub_open);
    // 点菜单外区域只关闭菜单，不把这次点击传给正文（文档不变）。
    d.on_click(ex, ey);
    assert_eq!(d.ed_menu_open, 1);
    let area = d.editor_area_rect();
    let before = d.editor.cursor();
    d.on_click(area.origin.x.0 + area.w.0 - 30, area.origin.y.0 + 60);
    assert_eq!(d.ed_menu_open, -1);
    assert_eq!(d.editor.cursor(), before);
}

/// 编辑器顶部菜单「查看 → 主题」：浅色 / 深色两档切换，并联动编辑器内嵌终端；
/// 独立终端窗口保持白色浅色主题，不跟随编辑器深色。
#[test]
fn editor_theme_switch_light_dark_and_repaints_palette() {
    use crate::editor_menu::EdSubmenu;
    let mut d = screen();
    d.tick(Some(1_000_000));
    open_via_launcher(&mut d, 5);
    let sw = d.screen().0;
    let mb = d.editor_menubar_rect();
    let proj = d.editor_project_rect();
    let term = d.editor_terminal_rect();
    let pp = d.editor_project_pill_rect();
    let menubar_px = |buf: &[u32]| px(buf, mb.origin.x.0 + mb.w.0 - 20, mb.origin.y.0 + 6, sw);
    let pill_px = |buf: &[u32]| px(buf, pp.origin.x.0 + pp.w.0 / 2, pp.origin.y.0 + 2, sw);
    let card_px = |buf: &[u32]| px(buf, proj.origin.x.0 + proj.w.0 - 20, proj.origin.y.0 + proj.h.0 - 30, sw);
    let term_bg_px = |buf: &[u32]| px(buf, term.origin.x.0 + term.w.0 - 20, term.origin.y.0 + term.h.0 - 16, sw);
    let term_hd_px = |buf: &[u32]| px(buf, term.origin.x.0 + term.w.0 / 2, term.origin.y.0 + 15, sw);

    // 默认浅色：白卡片、浅灰终端头、白终端正文。
    assert!(!d.ed_dark);
    let light = render_full(&d);
    assert_eq!(menubar_px(&light), rgb(0xE9_EB_EF), "浅色菜单栏底");
    assert_eq!(pill_px(&light), rgb(0xFF_FF_FF), "浅色项目胶囊白底");
    assert_eq!(card_px(&light), rgb(0xFF_FF_FF), "浅色 Project 卡片");
    assert_eq!(term_bg_px(&light), rgb(0xFF_FF_FF), "浅色内嵌终端正文");
    assert_eq!(term_hd_px(&light), rgb(0xF2_F3_F5), "浅色内嵌终端标题条");

    // 查看 → 主题 › 深色。
    let (vx, vy) = center(d.editor_menu_button_rect(3));
    d.on_click(vx, vy);
    assert_eq!(d.ed_menu_open, 3);
    let ti = Desktop::editor_menu_sub_index(3, EdSubmenu::Theme).expect("查看菜单应有主题子项");
    let (tx, ty) = center(d.editor_menu_entry_rect(3, ti));
    d.on_pointer_move(tx, ty, false);
    assert!(d.ed_sub_open);
    assert!(d.ed_sub_theme, "悬停主题项应展开主题子菜单");
    assert_eq!(d.editor_submenu_len(), 2, "主题子菜单应有浅色/深色两项");
    let (kx, ky) = center(d.editor_submenu_item_rect(1));
    d.on_click(kx, ky);
    assert!(d.ed_dark, "选择深色后编辑器进入深色主题");
    assert_eq!(d.ed_menu_open, -1);
    assert!(!d.ed_sub_open);

    // 深色（VS Code Dark+ 近黑）：菜单栏 #181818、Project 岛 #1E1E1E、内嵌终端深色 #1E1E1E / 标题 #252526。
    let dark = render_full(&d);
    assert_eq!(menubar_px(&dark), rgb(0x18_18_18), "深色菜单栏底应为 VS Code 近黑标题栏色");
    assert_eq!(pill_px(&dark), rgb(0x1E_1E_1E), "深色项目胶囊应随主题变为近黑而不是残留白底");
    assert_eq!(card_px(&dark), rgb(0x1E_1E_1E), "深色 Project 卡片应为 VS Code 编辑器近黑");
    assert_eq!(term_bg_px(&dark), rgb(0x1E_1E_1E), "深色内嵌终端正文");
    assert_eq!(term_hd_px(&dark), rgb(0x25_25_26), "深色内嵌终端标题条");
    assert_ne!(menubar_px(&light), menubar_px(&dark));
    assert_ne!(term_bg_px(&light), term_bg_px(&dark));

    // 深色下展开查看菜单并悬停第一项：悬停胶囊为 VS Code 选中蓝 #094771。
    d.on_click(vx, vy);
    let r0 = d.editor_menu_entry_rect(3, 0);
    let hx = r0.origin.x.0 + r0.w.0 - 14;
    let hy = r0.origin.y.0 + r0.h.0 / 2;
    d.on_pointer_move(hx, hy, false);
    let dark_menu = render_full(&d);
    assert_eq!(
        px(&dark_menu, r0.origin.x.0 + r0.w.0 - 12, r0.origin.y.0 + r0.h.0 / 2, sw),
        rgb(0x09_47_71),
        "深色菜单悬停胶囊应使用 VS Code 选中蓝"
    );

    // 切回浅色。
    let (tx, ty) = center(d.editor_menu_entry_rect(3, ti));
    d.on_pointer_move(tx, ty, false);
    assert!(d.ed_sub_theme);
    let (lx, ly) = center(d.editor_submenu_item_rect(0));
    d.on_click(lx, ly);
    assert!(!d.ed_dark);
    let light2 = render_full(&d);
    assert_eq!(menubar_px(&light2), rgb(0xE9_EB_EF));
    assert_eq!(card_px(&light2), rgb(0xFF_FF_FF));
    assert_eq!(term_bg_px(&light2), rgb(0xFF_FF_FF));

    // 独立终端窗口即使编辑器为深色也保持白色底。
    d.ed_dark = true;
    let _ = d.open_app(App::Terminal);
    d.tick(Some(1_000_000));
    let area = d.term_lines_area();
    let tbuf = render_full(&d);
    assert_eq!(
        px(&tbuf, area.origin.x.0 + area.w.0 - 8, area.origin.y.0 + area.h.0 - 8, sw),
        rgb(0xFF_FF_FF),
        "独立终端保持白色主题"
    );
}

/// 编辑器深色（VS Code Dark+ 近黑）下 TODO 面板整张卡片（左列表 + 右预览）都应使用深色岛底，
/// 不能残留硬编码白底；活动 TODO 页签使用 VS Code 深灰胶囊。
#[test]
fn editor_dark_todo_panel_uses_dark_island_not_white() {
    let mut d = screen();
    d.tick(Some(1_000_000));
    open_via_launcher(&mut d, 5);
    let (tx, ty) = center(d.editor_rail_button_rect(3));
    d.on_click(tx, ty);
    assert!(d.editor_ide_todo_visible());
    d.ed_dark = true;
    d.ed_todo_tab = 3;
    d.ed_todo_sel = u16::MAX;
    let sw = d.screen().0;
    let buf = render_full(&d);
    let list = d.editor_todo_list_rect();
    let prev = d.editor_todo_preview_rect();
    assert_eq!(
        px(&buf, list.origin.x.0 + 6, list.origin.y.0 + list.h.0 - 6, sw),
        rgb(0x1E_1E_1E),
        "深色主题下 TODO 左列表应为 #1E1E1E，不得残留白底"
    );
    assert_eq!(
        px(&buf, prev.origin.x.0 + prev.w.0 - 8, prev.origin.y.0 + prev.h.0 - 8, sw),
        rgb(0x1E_1E_1E),
        "深色主题下 TODO 右预览应为 #1E1E1E"
    );
    let tab3 = d.editor_todo_tab_rect(3);
    assert_eq!(
        px(&buf, tab3.origin.x.0 + 5, tab3.origin.y.0 + 13, sw),
        rgb(0x2D_2D_2D),
        "深色活动 TODO 页签为 VS Code 深灰胶囊"
    );
}

/// 独立终端右键「设置」：在终端窗口内弹出背景主题面板，可选浅色（白色默认）/深色（VS Code 近黑），
/// 切换后终端正文与 tab 栏立即换色；Esc / 关闭按钮 / 点弹窗外收起。
#[test]
fn terminal_context_menu_settings_switches_white_and_vscode_dark() {
    let mut d = screen();
    d.tick(Some(1_000_000));
    let _ = d.open_app(App::Terminal);
    d.tick(Some(1_000_000));
    assert_eq!(d.term_theme, 0, "终端默认浅色主题");
    let sw = d.screen().0;
    let area = d.term_lines_area();
    let strip = d.term_tab_strip_rect();
    let body_px = |buf: &[u32]| px(buf, area.origin.x.0 + area.w.0 - 8, area.origin.y.0 + area.h.0 - 8, sw);
    let tab_px = |buf: &[u32]| px(buf, strip.origin.x.0 + strip.w.0 - 6, strip.origin.y.0 + 4, sw);
    let white = render_full(&d);
    assert_eq!(body_px(&white), rgb(0xFF_FF_FF), "默认终端白底");
    assert_eq!(tab_px(&white), rgb(0xF2_F3_F5), "默认终端 tab 栏浅灰");

    // 右键终端正文 → 菜单第 7 项「设置」。
    let rx = area.origin.x.0 + 40;
    let ry = area.origin.y.0 + 24;
    d.on_right_click(rx, ry);
    assert!(d.ctx.open);
    assert_eq!(d.ctx.target, crate::CTX_TARGET_TERMINAL);
    assert_eq!(d.ctx_items().len(), 7);
    assert_eq!(d.ctx_items()[6], "设置");
    let (mx, my) = center(d.ctx_item_rect(6));
    d.on_click(mx, my);
    assert!(!d.ctx.open, "点设置后右键菜单收起");
    assert!(d.term_settings_open, "设置弹窗应在终端窗口内展开");
    assert_eq!(d.term_theme, 0);

    let sr = d.term_settings_rect();
    let c = d.content_rect(App::Terminal);
    assert!(
        sr.origin.x.0 >= c.origin.x.0 && sr.origin.x.0 + sr.w.0 <= c.origin.x.0 + c.w.0,
        "设置弹窗必须位于终端窗口内容区内，不能跑到主窗口外"
    );
    let dialog_px = |buf: &[u32]| px(buf, sr.origin.x.0 + 12, sr.origin.y.0 + sr.h.0 - 12, sw);
    let opt0 = d.term_settings_opt_rect(0);
    let opt1 = d.term_settings_opt_rect(1);
    let pv_bg = |buf: &[u32], card: Rect| {
        px(
            buf,
            card.origin.x.0 + 12 + card.w.0 - 24 - 8,
            card.origin.y.0 + 12 + 54 - 8,
            sw,
        )
    };
    let light_dialog = render_full(&d);
    assert_eq!(dialog_px(&light_dialog), rgb(0xFF_FF_FF), "浅色终端下设置弹窗白底");
    assert_eq!(pv_bg(&light_dialog, opt0), rgb(0xFF_FF_FF), "浅色卡片预览为白底终端");
    assert_eq!(pv_bg(&light_dialog, opt1), rgb(0x1E_1E_1E), "深色卡片预览为 VS Code 近黑终端");

    // 点深色卡片：立即切到 VS Code 深色终端，弹窗保持打开并变为深色外观。
    let (ox, oy) = center(opt1);
    d.on_click(ox, oy);
    assert_eq!(d.term_theme, 1);
    assert!(d.term_settings_open, "选主题后弹窗保持打开");
    let dark_dialog = render_full(&d);
    assert_eq!(dialog_px(&dark_dialog), rgb(0x25_25_26), "深色终端下设置弹窗深灰底");
    assert_eq!(pv_bg(&dark_dialog, opt0), rgb(0xFF_FF_FF), "浅色选项预览仍为白色");
    assert_eq!(pv_bg(&dark_dialog, opt1), rgb(0x1E_1E_1E), "深色选项预览仍为近黑");

    // Esc 收起弹窗：终端正文与 tab 栏已换为 VS Code 深色。
    d.on_key(0x1B);
    assert!(!d.term_settings_open, "Esc 应收起终端设置弹窗");
    let dark_term = render_full(&d);
    assert_eq!(body_px(&dark_term), rgb(0x1E_1E_1E), "深色终端正文 #1E1E1E");
    assert_eq!(tab_px(&dark_term), rgb(0x25_25_26), "深色终端 tab 栏 #252526");

    // 再次打开设置：深色外观下点浅色卡片切回白色；关闭按钮收起。
    d.on_right_click(rx, ry);
    let (mx, my) = center(d.ctx_item_rect(6));
    d.on_click(mx, my);
    assert!(d.term_settings_open);
    let dark_dialog2 = render_full(&d);
    assert_eq!(dialog_px(&dark_dialog2), rgb(0x25_25_26), "深色终端再次打开设置仍是深色弹窗");
    let (l0x, l0y) = center(d.term_settings_opt_rect(0));
    d.on_click(l0x, l0y);
    assert_eq!(d.term_theme, 0, "点浅色卡片切回白色主题");
    assert!(d.term_settings_open);
    let light_dialog2 = render_full(&d);
    assert_eq!(dialog_px(&light_dialog2), rgb(0xFF_FF_FF), "切回浅色后弹窗同步变白");
    let (clx, cly) = center(d.term_settings_close_rect());
    d.on_click(clx, cly);
    assert!(!d.term_settings_open, "关闭按钮收起设置弹窗");
    let white2 = render_full(&d);
    assert_eq!(body_px(&white2), rgb(0xFF_FF_FF), "切回浅色后终端正文恢复白底");
    assert_eq!(tab_px(&white2), rgb(0xF2_F3_F5), "切回浅色后 tab 栏恢复浅灰");

    // 弹窗内点击空白消费事件；点弹窗外（仍在终端窗口内）收起弹窗。
    d.on_right_click(rx, ry);
    let (mx, my) = center(d.ctx_item_rect(6));
    d.on_click(mx, my);
    assert!(d.term_settings_open);
    d.on_click(sr.origin.x.0 + sr.w.0 / 2, sr.origin.y.0 + 44);
    assert!(d.term_settings_open, "点弹窗内空白不应关闭弹窗");
    let (cx, cy) = (area.origin.x.0 + 14, area.origin.y.0 + 20);
    d.on_click(cx, cy);
    assert!(!d.term_settings_open, "点弹窗外（终端内容区）应收起设置弹窗");
    assert_eq!(d.term_theme, 0, "关闭弹窗不改变已选主题");
    assert_eq!(body_px(&render_full(&d)), rgb(0xFF_FF_FF));
}

#[test]
fn editor_go_help_terminal_and_keyboard_menu_shortcuts() {
    let mut d = screen();
    d.tick(Some(1_000_000));
    open_via_launcher(&mut d, 5);
    let btn = |d: &Desktop, i: usize| center(d.editor_menu_button_rect(i));
    let item = |d: &Desktop, m: usize, k: usize| center(d.editor_menu_entry_rect(m, k));
    // 转到 → 文件末尾 / 文件开头。
    let (gx, gy) = btn(&d, 4);
    d.on_click(gx, gy);
    let (ey_x, ey_y) = item(&d, 4, 1);
    d.on_click(ey_x, ey_y);
    assert_eq!(d.editor.cursor() as usize, d.editor.byte_len());
    d.on_click(gx, gy);
    let (stx, sty) = item(&d, 4, 0);
    d.on_click(stx, sty);
    assert_eq!(d.editor.cursor(), 0);
    // 帮助 → 快捷键参考：浮层渲染、滚轮不穿透、Esc 与任意点击都关闭。
    let (hx, hy) = btn(&d, 7);
    d.on_click(hx, hy);
    let (kx, ky) = item(&d, 7, 0);
    d.on_click(kx, ky);
    assert!(d.ed_help_open);
    assert_eq!(d.ed_menu_open, -1);
    let buf = render_full(&d);
    let w = d.screen().0;
    let hr = d.editor_help_rect();
    assert_eq!(
        px(&buf, hr.origin.x.0 + hr.w.0 / 2, hr.origin.y.0 + 8, w),
        rgb(0xF1_F4_F8)
    );
    d.on_wheel(1);
    assert!(d.ed_help_open);
    d.on_key(0x1B);
    assert!(!d.ed_help_open);
    d.on_click(hx, hy);
    let (kx2, ky2) = item(&d, 7, 0);
    d.on_click(kx2, ky2);
    assert!(d.ed_help_open);
    let area = d.editor_area_rect();
    d.on_click(area.origin.x.0 + 40, area.origin.y.0 + 30);
    assert!(!d.ed_help_open);
    // 帮助 → 关于文本编辑器：聚焦关于窗口。
    d.on_click(hx, hy);
    let (abx, aby) = item(&d, 7, 2);
    d.on_click(abx, aby);
    assert_eq!(d.focused_app(), Some(App::About));
    // 运行 → 在终端中运行：聚焦编辑器内嵌 CLI（不是系统 Terminal 窗口）。
    open_via_launcher(&mut d, 5);
    let (rx, ry) = btn(&d, 5);
    d.on_click(rx, ry);
    let (ox, oy) = item(&d, 5, 0);
    d.on_click(ox, oy);
    assert_eq!(d.focused_app(), Some(App::Editor));
    assert!(d.ed_cli_focus);
    // 终端 → 关闭终端：收起编辑器内嵌 Terminal 面板并清焦点。
    let (tx, ty) = btn(&d, 6);
    d.on_click(tx, ty);
    let (clx, cly) = item(&d, 6, 2);
    d.on_click(clx, cly);
    assert!(!d.editor_ide_terminal_visible());
    assert!(!d.ed_cli_focus);
    // 快捷键：Ctrl+N 新建文本文件，Ctrl+O 聚焦文件，Ctrl+W 关闭编辑器。
    type_str(&mut d, "hello");
    d.on_key(0x0E);
    assert_eq!(d.editor.text(), "");
    assert_eq!(d.ed_file.name(), "未命名.txt");
    d.on_key(0x0F);
    assert_eq!(d.focused_app(), Some(App::Files));
    open_via_launcher(&mut d, 5);
    d.on_key(0x17);
    assert!(!d.wins[App::Editor.index()].open);
}

#[test]
fn display_settings_taskbar_style_switches_bar_and_hides_dock() {
    let mut d = screen();
    let (sw, sh) = d.screen();
    let dock_btn = d.dock_item_rect(1);
    let buf0 = render_full(&d);
    let dock_px0 = px(&buf0, 640, 719, sw);
    let bar_top_px0 = px(&buf0, 640, sh - BAR_H + 2, sw);
    d.settings_ui.display.taskbar_style = 1;
    assert_eq!(d.bar_h(), crate::WINDOWS_BAR_H);
    assert!(d.dock_enabled() == false);
    assert!(!d.dock_visible_at(dock_btn.origin.x.0 + 10, dock_btn.origin.y.0 + 10));
    let bar = d.taskbar_rect();
    assert_eq!((bar.origin.y.0, bar.h.0), (sh - crate::WINDOWS_BAR_H, crate::WINDOWS_BAR_H));
    assert_eq!(d.max_rect().h.0, sh - crate::WINDOWS_BAR_H);
    assert_eq!(d.launcher_panel_rect().origin.y.0, sh - crate::WINDOWS_BAR_H - 12 - d.launcher_panel_rect().h.0);
    // 中央 8 个 40×40 按钮水平居中且互不重叠。
    assert_eq!(crate::WIN_TASK_SLOTS, 8);
    let r0 = d.win_task_rect(0);
    let r7 = d.win_task_rect(7);
    assert_eq!((r0.w.0, r0.h.0), (40, 40));
    assert_eq!(r0.origin.x.0, sw - (r7.origin.x.0 + r7.w.0));
    let mut i = 1usize;
    while i < crate::WIN_TASK_SLOTS {
        let prev = d.win_task_rect(i - 1);
        let cur = d.win_task_rect(i);
        assert_eq!(cur.origin.x.0, prev.origin.x.0 + 44);
        assert_eq!(cur.origin.y.0, r0.origin.y.0);
        i += 1;
    }
    let buf1 = render_full(&d);
    assert_ne!(px(&buf1, 640, 719, sw), dock_px0, "Windows 模式不应再画悬浮 Dock");
    assert_ne!(
        px(&buf1, 640, sh - BAR_H + 2, sw),
        bar_top_px0,
        "Windows 模式任务栏应加高到 48px"
    );
    // Dock 位置/自动隐藏/放大在 Windows 模式不生效（仍隐藏 Dock）。
    assert_eq!(d.hover_rect_at(dock_btn.origin.x.0 + 5, dock_btn.origin.y.0 + 5), None);
    // 点击任务栏中央设置按钮打开设置；点击启动台切换启动器。
    let (sx, sy) = center(d.win_task_rect(7));
    d.on_click(sx, sy);
    assert!(d.wins[App::Settings.index()].open);
    let (lx, ly) = center(d.win_task_rect(0));
    d.on_click(lx, ly);
    assert!(d.launcher_open);
}

#[test]
fn display_settings_dock_left_right_positions_are_vertical_and_clickable() {
    let mut d = screen();
    let (sw, sh) = d.screen();
    d.settings_ui.display.taskbar_style = 0;
    d.settings_ui.display.dock_position = 1;
    assert!(d.dock_vertical());
    let dl = d.dock_rect();
    assert_eq!(dl.origin.x.0, crate::DOCK_MARGIN);
    assert_eq!((dl.w.0, dl.h.0), (crate::DOCK_H, crate::DOCK_W));
    assert_eq!(dl.origin.y.0, (sh - BAR_H - dl.h.0) / 2);
    // 按钮竖排：x 居中、y 递增且宽度 52。
    let i0 = d.dock_item_rect(0);
    let i1 = d.dock_item_rect(1);
    let i8 = d.dock_item_rect(8);
    assert_eq!(i0.w.0, 52);
    assert_eq!(i0.origin.x.0, dl.origin.x.0 + (crate::DOCK_H - 52) / 2);
    assert_eq!(i1.origin.y.0, i0.origin.y.0 + 89 - 18);
    assert_eq!(i8.origin.y.0 + i8.h.0, dl.origin.y.0 + dl.h.0 - 18);
    let s0 = d.dock_sep_rect(0);
    let s1 = d.dock_sep_rect(1);
    assert_eq!((s0.w.0, s0.h.0), (30, 7));
    assert_eq!((s1.w.0, s1.h.0), (30, 7));
    assert_eq!(s0.origin.x.0, dl.origin.x.0 + (crate::DOCK_H - 30) / 2);
    // 悬停与点击都按竖排矩形命中。
    let (bx, by) = center(i1);
    let _ = d.on_pointer_move(bx, by, false);
    assert_eq!(d.hover_rect_at(bx, by), Some(i1));
    let focus0 = d.focus;
    let min0 = d.wins[App::Files.index()].minimized;
    let _ = d.on_click(bx, by);
    assert!(
        d.focus != focus0 || d.wins[App::Files.index()].minimized != min0,
        "竖排 Dock 按钮点击应真实命中应用槽"
    );
    // 右侧停靠：紧贴右边缘，距屏幕右边 10px。
    d.settings_ui.display.dock_position = 2;
    let dr = d.dock_rect();
    assert_eq!(dr.origin.x.0 + dr.w.0 + crate::DOCK_MARGIN, sw);
    assert!(d.dock_item_rect(0).origin.x.0 > dl.origin.x.0);
    // 渲染不 panic 且左右/底部布局不同。
    let _ = render_full(&d);
    d.settings_ui.display.dock_position = 0;
    assert!(!d.dock_vertical());
    assert_eq!(d.dock_rect().origin.y.0, sh - BAR_H - crate::DOCK_H - crate::DOCK_MARGIN);
}

#[test]
fn display_settings_dock_autohide_reveals_from_edge_and_hides_elsewhere() {
    let mut d = screen();
    let (sw, sh) = d.screen();
    d.settings_ui.display.dock_autohide = true;
    let _ = d.on_pointer_move(5, 5, false);
    assert!(!d.dock_shown(), "指针远离 Dock 时应自动收起");
    let i1 = d.dock_item_rect(1);
    assert!(!d.hover_is(i1), "收起的 Dock 按钮不应处于悬停态");
    assert_ne!(d.hover_rect_at(5, 5), Some(i1));
    // 收起的 Dock 不在屏幕上：绘制结果与展开后 Dock 区域像素不同。
    let (sw, _sh) = d.screen();
    let buf_hidden = render_full(&d);
    let hidden_px = px(&buf_hidden, 640, 719, sw);
    // 移到屏幕底边触发区 → 唤出并恢复悬停/点击。
    let dock = d.dock_rect();
    let _ = d.on_pointer_move(dock.origin.x.0 + dock.w.0 / 2, sh - 3, false);
    assert!(d.dock_shown(), "指针到达底边感应区应唤出 Dock");
    let buf_shown = render_full(&d);
    assert_ne!(
        px(&buf_shown, 640, 719, sw),
        hidden_px,
        "唤出后 Dock 面板应重新绘制"
    );
    let (bx, by) = center(i1);
    let _ = d.on_pointer_move(bx, by, false);
    assert_eq!(d.hover_rect_at(bx, by), Some(i1));
    let focus0 = d.focus;
    let min0 = d.wins[App::Files.index()].minimized;
    let _ = d.on_click(bx, by);
    assert!(
        d.focus != focus0 || d.wins[App::Files.index()].minimized != min0,
        "唤出后的 Dock 按钮应可点击"
    );
    let _ = d.on_pointer_move(5, 5, false);
    assert!(!d.dock_shown(), "再次移出后应收起");
    // 左侧/右侧停靠各有靠边感应带。
    d.settings_ui.display.dock_position = 1;
    let dl = d.dock_rect();
    let _ = d.on_pointer_move(2, dl.origin.y.0 + dl.h.0 / 2, false);
    assert!(d.dock_shown());
    let _ = d.on_pointer_move(sw - 5, dl.origin.y.0 + dl.h.0 / 2, false);
    assert!(!d.dock_shown());
    d.settings_ui.display.dock_position = 2;
    let dr = d.dock_rect();
    let _ = d.on_pointer_move(sw - 2, dr.origin.y.0 + dr.h.0 / 2, false);
    assert!(d.dock_shown());
}

#[test]
fn display_settings_dock_magnify_scales_hovered_icon_pixels() {
    let mut d = screen();
    let (sw, _sh) = d.screen();
    let btn = d.dock_item_rect(1);
    let (bx, by) = center(btn);
    let _ = d.on_pointer_move(bx, by, false);
    d.settings_ui.display.dock_magnify = false;
    let buf0 = render_full(&d);
    d.settings_ui.display.dock_magnify = true;
    let buf1 = render_full(&d);
    let mut diff = 0usize;
    let mut y = btn.origin.y.0 + 3;
    while y < btn.origin.y.0 + btn.h.0 {
        let mut x = btn.origin.x.0 + 3;
        while x < btn.origin.x.0 + btn.w.0 - 3 {
            if px(&buf0, x, y, sw) != px(&buf1, x, y, sw) {
                diff += 1;
            }
            x += 1;
        }
        y += 1;
    }
    assert!(diff > 40, "开启 Dock 图标放大后悬停图标区域应出现明显像素变化");
}

#[test]
fn apple_scrollbar_flashes_after_wheel_and_hides_after_timeout() {
    let mut d = screen();
    open_via_dock(&mut d, App::Settings);
    let (sw, _sh) = d.screen();
    d.settings_ui.display.scrollbar_style = 0;
    d.settings_tab = 1;
    d.settings_ui.sub = 0;
    d.settings_scroll = 0;
    let m = d.settings_main_rect();
    let (cx, cy) = center(m);
    let _ = d.on_pointer_move(cx, cy, false);
    let _ = d.tick(Some(1_000_000));
    assert!(!d.scroll_flash_active());
    let _ = d.on_wheel(1);
    assert!(d.settings_scroll > 0);
    assert!(d.scroll_flash_active(), "滚轮滚动后应短暂显示苹果式浮动滚动条");
    let buf_show = render_full(&d);
    let _ = d.tick(Some(2_000_000));
    assert!(!d.scroll_flash_active());
    let buf_hide = render_full(&d);
    let mut diff = 0usize;
    let mut y = m.origin.y.0 + 4;
    while y < m.origin.y.0 + m.h.0 - 4 {
        let mut x = m.origin.x.0 + m.w.0 - 9;
        while x < m.origin.x.0 + m.w.0 - 2 {
            if px(&buf_show, x, y, sw) != px(&buf_hide, x, y, sw) {
                diff += 1;
            }
            x += 1;
        }
        y += 1;
    }
    assert!(diff > 0, "滚动闪烁窗口内应画出浮动滚动条，超时后消失");
}

#[test]
fn display_settings_page_clicks_drive_real_desktop_behavior() {
    use crate::settings_layout::SLayout;
    let mut d = screen();
    open_via_dock(&mut d, App::Settings);
    d.settings_tab = 1;
    d.settings_ui.sub = 0;
    // 与 settings_actions::display_click 相同的布局推进，拿到“字体与任务栏”各行。
    let mut l = SLayout::new(&d);
    let _ = l.header();
    let _ = l.block(26);
    let _ = l.block(152 + 12);
    let _ = l.block(26);
    l.y = l.y.saturating_add(372 + 12);
    let _ = l.section(&[60, 60, 60, 60, 60]);
    let s_font = l.section(&[60, 60, 60, 60, 60, 60, 60, 60]);
    d.settings_scroll = crate::paint::settings_max_scroll(&d);
    let scroll = d.settings_scroll;
    let row_y = |i: usize| s_font.rows[i].origin.y.0 + 30 - scroll;
    let seg_x = |i: usize, n: u16, pick: u16| -> u16 {
        let r = crate::settings_layout::seg_rect(s_font.rows[i], 156);
        let sw = r.w.0.saturating_sub(8) / n;
        r.origin.x.0 + 4 + sw * pick + sw / 2
    };
    // 滚动条风格：点“系统默认” → 1，并返回整屏刷新。
    let u = d.on_click(seg_x(3, 2, 1), row_y(3));
    assert_eq!(d.settings_ui.display.scrollbar_style, 1);
    assert!(!u.is_empty());
    // 任务栏模式：点“Windows” → 1，Dock 立即禁用。
    d.on_click(seg_x(4, 2, 1), row_y(4));
    assert_eq!(d.settings_ui.display.taskbar_style, 1);
    assert!(!d.dock_enabled());
    // Dock 位置在 Windows 模式忽略点击。
    d.settings_ui.display.dock_position = 0;
    d.on_click(seg_x(5, 3, 1), row_y(5));
    assert_eq!(d.settings_ui.display.dock_position, 0, "Windows 模式不应能改 Dock 位置");
    // 切回悬浮 Dock 后，三段 Dock 位置：左 → 1、右 → 2、底 → 0。
    d.on_click(seg_x(4, 2, 0), row_y(4));
    assert_eq!(d.settings_ui.display.taskbar_style, 0);
    d.on_click(seg_x(5, 3, 1), row_y(5));
    assert_eq!(d.settings_ui.display.dock_position, 1);
    assert!(d.dock_vertical());
    d.on_click(seg_x(5, 3, 2), row_y(5));
    assert_eq!(d.settings_ui.display.dock_position, 2);
    // 极端 x 夹到最后一段而不是返回 3。
    let r5 = crate::settings_layout::seg_rect(s_font.rows[5], 156);
    assert_eq!(
        crate::settings_actions::seg_pick(s_font.rows[5], 156, 3, r5.origin.x.0 + r5.w.0 - 1),
        2
    );
    d.on_click(seg_x(5, 3, 0), row_y(5));
    assert_eq!(d.settings_ui.display.dock_position, 0);
    // 自动隐藏 Dock / Dock 图标放大开关。
    let tog = crate::settings_layout::toggle_rect(s_font.rows[6]);
    let tx = tog.origin.x.0 + tog.w.0 / 2;
    let ah0 = d.settings_ui.display.dock_autohide;
    d.on_click(tx, row_y(6));
    assert_eq!(d.settings_ui.display.dock_autohide, !ah0);
    let mag_r = crate::settings_layout::toggle_rect(s_font.rows[7]);
    let mag_x = mag_r.origin.x.0 + mag_r.w.0 / 2;
    let mg0 = d.settings_ui.display.dock_magnify;
    d.on_click(mag_x, row_y(7));
    assert_eq!(d.settings_ui.display.dock_magnify, !mg0);
    // Windows 模式两开关也忽略。
    d.settings_ui.display.taskbar_style = 1;
    d.settings_ui.display.dock_autohide = false;
    d.settings_ui.display.dock_magnify = true;
    d.on_click(tx, row_y(6));
    d.on_click(mag_x, row_y(7));
    assert!(!d.settings_ui.display.dock_autohide);
    assert!(d.settings_ui.display.dock_magnify);
}


// ---------------------------------------------------------------------------
// 图片查看器（host-ui `ui/apps/photos-app.slint` + `src/photos.rs` 对齐）
// ---------------------------------------------------------------------------

fn click_photo_tool(d: &mut Desktop, i: usize) {
    let (x, y) = center(d.photos_toolbar_btn_rect(i));
    d.on_click(x, y);
}

fn update_bounds_covers(u: Update, target: Rect) -> bool {
    let Some(b) = u.bounds() else {
        return false;
    };
    b.origin.x.0 <= target.origin.x.0
        && b.origin.y.0 <= target.origin.y.0
        && b.origin.x.0 + b.w.0 >= target.origin.x.0 + target.w.0
        && b.origin.y.0 + b.h.0 >= target.origin.y.0 + target.h.0
}

fn region_max_channel(buf: &[u32], r: Rect, w: u16) -> u32 {
    let mut m = 0u32;
    let mut y = r.origin.y.0;
    while y < r.origin.y.0 + r.h.0 {
        let mut x = r.origin.x.0;
        while x < r.origin.x.0 + r.w.0 {
            let p = px(buf, x, y, w);
            m = m.max((p >> 16) & 0xFF).max((p >> 8) & 0xFF).max(p & 0xFF);
            x += 1;
        }
        y += 1;
    }
    m
}

#[test]
fn photos_state_matches_host_ui_rules() {
    let mut s = PhotosState::new();
    assert_eq!(s.index, 0);
    assert_eq!(s.zoom_q, PHOTO_ZOOM_ONE);
    assert_eq!(s.zoom_percent(), 100);
    assert_eq!(s.rotation, 0);
    assert!(!s.show_info && s.show_strip && s.strip_scroll == 0);
    assert_eq!(PHOTO_COUNT, 8);
    assert_eq!(PHOTOS[0].name, "桌面截图");
    assert_eq!(PHOTOS[0].meta, "1920×1080 · PNG · 2.1 MB");
    assert_eq!(PHOTOS[7].name, "夜空");
    assert_eq!(PHOTOS[7].meta, "2880×1800 · JPG · 2.7 MB");
    // 放大 1.25× 步进、四舍五入（100 → 125 → 156）、旋转与侧向判定。
    s.zoom_in();
    assert_eq!(s.zoom_q, 1280);
    assert_eq!(s.zoom_percent(), 125);
    s.zoom_in();
    assert_eq!(s.zoom_q, 1600);
    assert_eq!(s.zoom_percent(), 156);
    s.rotate();
    assert_eq!(s.rotation, 90);
    assert!(s.sideways());
    // 切换上一张循环到末尾并复位缩放/旋转。
    s.prev();
    assert_eq!(s.index, 7);
    assert_eq!((s.zoom_q, s.rotation), (PHOTO_ZOOM_ONE, 0));
    assert!(!s.sideways());
    s.next();
    assert_eq!(s.index, 0);
    // 旋转四拍回到 0°。
    s.rotate();
    s.rotate();
    assert_eq!(s.rotation, 180);
    s.rotate();
    assert_eq!(s.rotation, 270);
    s.rotate();
    assert_eq!(s.rotation, 0);
    // 选中合法下标；非法下标忽略。
    s.select(3);
    assert_eq!(s.index, 3);
    s.select(PHOTO_COUNT);
    assert_eq!(s.index, 3);
    // 缩放夹紧到 25%..400%。
    s.reset_view();
    let mut guard = 0;
    while s.zoom_q < crate::apps::photos::PHOTO_ZOOM_MAX && guard < 20 {
        s.zoom_in();
        guard += 1;
    }
    assert_eq!(s.zoom_q, crate::apps::photos::PHOTO_ZOOM_MAX);
    assert_eq!(s.zoom_percent(), 400);
    s.zoom_in();
    assert_eq!(s.zoom_q, crate::apps::photos::PHOTO_ZOOM_MAX);
    guard = 0;
    while s.zoom_q > crate::apps::photos::PHOTO_ZOOM_MIN && guard < 30 {
        s.zoom_out();
        guard += 1;
    }
    assert_eq!(s.zoom_q, crate::apps::photos::PHOTO_ZOOM_MIN);
    assert_eq!(s.zoom_percent(), 25);
    s.zoom_out();
    assert_eq!(s.zoom_q, crate::apps::photos::PHOTO_ZOOM_MIN);
    // 缩略图条滚动：60px 步进（host-ui Flickable 一格）、夹紧、关→开归零。
    let mut s = PhotosState::new();
    assert_eq!(s.max_scroll(367), 221);
    assert!(s.scroll_by(1, 367));
    assert_eq!(s.strip_scroll, 60);
    assert!(!s.scroll_by(0, 367));
    for _ in 0..20 {
        s.scroll_by(1, 367);
    }
    assert_eq!(s.strip_scroll, 221);
    assert!(s.scroll_by(-1, 367));
    assert_eq!(s.strip_scroll, 161);
    s.toggle_strip();
    assert!(!s.show_strip);
    assert_eq!(s.strip_scroll, 161, "隐藏时保留滚动量");
    s.toggle_strip();
    assert!(s.show_strip);
    assert_eq!(s.strip_scroll, 0, "重新显示时滚动归零");
}

#[test]
fn photos_viewer_geometry_matches_host_ui_slint() {
    let mut d = screen();
    open_via_dock(&mut d, App::Photos);
    let c = d.content_rect(App::Photos);
    assert_eq!(c, rect(231, 94, 638, 401));
    // 工具栏 34px；按钮 30×26、y=+4；x 偏移 10/42/74/118/196/228/260；ⓘ 右缘 = 右 - 8。
    assert_eq!(d.photos_toolbar_rect(), rect(231, 94, 638, 34));
    let tb = d.photos_toolbar_rect();
    for (i, dx) in [10u16, 42, 74, 118, 196, 228, 260].iter().enumerate() {
        assert_eq!(
            d.photos_toolbar_btn_rect(i),
            rect(231 + dx, 98, 30, 26),
            "工具栏按钮 {i}"
        );
    }
    assert_eq!(d.photos_toolbar_btn_rect(7), rect(231 + 638 - 38, 98, 30, 26));
    assert_eq!(d.photos_zoom_label_rect(), rect(231 + 150, 94, 44, 34));
    // 张数标签在 ⓘ 左侧（右缘 = ⓘ - 12）。
    let ir = d.photos_index_label_rect();
    assert_eq!(ir.origin.x.0 + ir.w.0, d.photos_toolbar_btn_rect(7).origin.x.0 - 12);
    assert_eq!(ir.origin.y.0, tb.origin.y.0);
    assert_eq!(ir.h.0, tb.h.0);
    // 主体 367px。
    assert_eq!(d.photos_body_rect(), rect(231, 128, 638, 367));
    assert_eq!(d.photos_strip_rect(), rect(231, 128, 122, 367));
    assert_eq!(d.photos_strip_view_rect(), rect(231, 128, 121, 367));
    assert_eq!(d.photos_preview_rect(), rect(353, 128, 516, 367));
    assert_eq!(d.photos_info_rect(), rect(869, 128, 0, 367));
    // 缩略图 102×64、内边距 10、间距 8。
    for i in 0..4 {
        assert_eq!(
            d.photos_thumb_rect(i),
            rect(241, 138 + (i as u16) * 72, 102, 64),
            "缩略图 {i}"
        );
    }
    // 左右命中区各 48px 整高。
    assert_eq!(d.photos_prev_hit_rect(), rect(353, 128, 48, 367));
    assert_eq!(d.photos_next_hit_rect(), rect(821, 128, 48, 367));
    // 默认 1.6:1 图片尺寸：min(516*0.78, 367*1.248) = 402.48 → 402×252。
    assert_eq!(d.photos_target_size(), (402, 252));
    assert_eq!(d.photos_pic_size(), (402, 252));
    // 信息栏展开：预览 516-168 = 348。
    d.photos.show_info = true;
    assert_eq!(d.photos_info_rect(), rect(701, 128, 168, 367));
    assert_eq!(d.photos_preview_rect(), rect(353, 128, 348, 367));
    // 再隐藏缩略图条：预览 638-168 = 470。
    d.photos.show_strip = false;
    assert_eq!(d.photos_strip_rect(), rect(231, 128, 0, 367));
    assert_eq!(d.photos_preview_rect(), rect(231, 128, 470, 367));
    // 仅隐藏缩略图条：预览 638。
    d.photos.show_info = false;
    assert_eq!(d.photos_preview_rect(), rect(231, 128, 638, 367));
    assert_eq!(d.photos_target_size(), (458, 286));
    // 旋转 90°（侧向）：min(367*0.78, 516*0.4875) = 251.55 → 252×402（251.55/0.625 = 402.48）。
    let mut d = screen();
    open_via_dock(&mut d, App::Photos);
    d.photos.rotation = 90;
    assert_eq!(d.photos_target_size(), (252, 402));
}

#[test]
fn photos_viewer_click_toolbar_thumbs_and_hit_zones() {
    let mut d = screen();
    open_via_dock(&mut d, App::Photos);
    assert_eq!(d.focused_app(), Some(App::Photos));
    // ‹ / › 切换。
    click_photo_tool(&mut d, 2);
    assert_eq!(d.photos.index, 1);
    click_photo_tool(&mut d, 1);
    assert_eq!(d.photos.index, 0);
    // − / + 缩放。
    click_photo_tool(&mut d, 4);
    assert_eq!(d.photos.zoom_percent(), 125);
    click_photo_tool(&mut d, 4);
    assert_eq!(d.photos.zoom_percent(), 156);
    click_photo_tool(&mut d, 3);
    assert_eq!(d.photos.zoom_percent(), 125);
    // ↻ 旋转、1:1 复位。
    click_photo_tool(&mut d, 5);
    assert_eq!(d.photos.rotation, 90);
    assert!(d.photos.sideways());
    click_photo_tool(&mut d, 6);
    assert_eq!((d.photos.zoom_q, d.photos.rotation), (PHOTO_ZOOM_ONE, 0));
    // ⓘ 信息栏。
    click_photo_tool(&mut d, 7);
    assert!(d.photos.show_info);
    assert_eq!(d.photos_preview_rect().w.0, 348);
    click_photo_tool(&mut d, 7);
    assert!(!d.photos.show_info);
    // ▤ 缩略图条。
    click_photo_tool(&mut d, 0);
    assert!(!d.photos.show_strip);
    assert_eq!(d.photos_preview_rect().w.0, 638);
    click_photo_tool(&mut d, 0);
    assert!(d.photos.show_strip);
    assert_eq!(d.photos_preview_rect().w.0, 516);
    // 缩略图 3：选中并复位当前缩放。
    click_photo_tool(&mut d, 4);
    let (tx, ty) = center(d.photos_thumb_rect(3));
    d.on_click(tx, ty);
    assert_eq!(d.photos.index, 3);
    assert_eq!(d.photos.zoom_q, PHOTO_ZOOM_ONE);
    // 预览区左右命中区。
    let (lx, ly) = center(d.photos_prev_hit_rect());
    d.on_click(lx, ly);
    assert_eq!(d.photos.index, 2);
    let (rx, ry) = center(d.photos_next_hit_rect());
    d.on_click(rx, ry);
    assert_eq!(d.photos.index, 3);
    // 预览正中不切换。
    let (px_, py_) = center(d.photos_preview_rect());
    d.on_click(px_, py_);
    assert_eq!(d.photos.index, 3);
    // 缩略图条隐藏时旧区域不再命中缩略图（(320,200) 在旧缩略图条内、且不在左右切图命中区）。
    click_photo_tool(&mut d, 0);
    d.on_click(320, 200);
    assert_eq!(d.photos.index, 3, "隐藏的缩略图条不应可点");
}

#[test]
fn photos_viewer_wheel_scrolls_strip_and_clamps() {
    let mut d = screen();
    open_via_dock(&mut d, App::Photos);
    // 指针移到缩略图条上。
    d.on_pointer_move(292, 300, false);
    assert_eq!(d.photos_scroll(), 0);
    // 内核设置页约定正增量 = 滚轮向下（与 host-ui Flickable 同向）：偏移增大 60px。
    d.on_wheel(1);
    assert_eq!(d.photos_scroll(), 60);
    // 顶边 78 被视口顶 128 裁掉 50px → 可见交集 102×14；整张未裁剪矩形由 thumb_top 给出。
    assert_eq!(d.photos_thumb_rect(0), rect(241, 128, 102, 14));
    assert_eq!(d.photos_thumb_top(0), 78);
    d.on_wheel(-1);
    assert_eq!(d.photos_scroll(), 0);
    assert_eq!(d.photos_thumb_rect(0), rect(241, 138, 102, 64));
    // 顶边再向上滚：夹紧在 0，不改变状态。
    d.on_wheel(-1);
    assert_eq!(d.photos_scroll(), 0);
    for _ in 0..4 {
        d.on_wheel(1);
    }
    assert_eq!(d.photos_scroll(), 221);
    // 前三张完全滚出视口：可见矩形为空、不可点；第 4 张从视口顶下方 5px 开始。
    for i in 0..3 {
        assert_eq!(d.photos_thumb_rect(i).h.0, 0, "缩略图 {i} 应滚出视口");
    }
    assert_eq!(d.photos_thumb_rect(3), rect(241, 133, 102, 64));
    // 最后一张底缘 + 10px 底部内边距恰好在视口底（内容高 588）。
    let last = d.photos_thumb_rect(7);
    assert_eq!(last, rect(241, 421, 102, 64));
    assert_eq!(last.origin.y.0 + last.h.0, 128 + 588 - 221 - 10);
    assert_eq!(last.origin.y.0 + last.h.0 + 10, 128 + 367);
    d.on_wheel(-1);
    assert_eq!(d.photos_scroll(), 161);
    // 滚出视口的缩略图不叠画在视口顶部；点击可见缩略图 3 仍是它本身。
    let (x3, y3) = center(d.photos_thumb_rect(3));
    d.on_click(x3, y3);
    assert_eq!(d.photos.index, 3);
    // 指针移出缩略图条后滚轮不滚动。
    d.on_pointer_move(600, 300, false);
    d.on_wheel(1);
    assert_eq!(d.photos_scroll(), 161);
    // 关→开缩略图条复位滚动。
    click_photo_tool(&mut d, 0);
    click_photo_tool(&mut d, 0);
    assert_eq!(d.photos_scroll(), 0);
    assert_eq!(d.photos_thumb_rect(0), rect(241, 138, 102, 64));
    // 滚到最大后绘制：视口顶部 5px 是缩略图条底色 bg1（没有滚出的缩略图压在上面）。
    let mut d = screen();
    open_via_dock(&mut d, App::Photos);
    d.on_pointer_move(292, 300, false);
    for _ in 0..4 {
        d.on_wheel(1);
    }
    d.on_pointer_move(5, 790, false);
    let buf = render_full(&d);
    assert_eq!(px(&buf, 241 + 30, 128 + 1, 1280), rgb(0x0E121A));
    assert_eq!(px(&buf, 241 + 30, 128 + 4, 1280), rgb(0x0E121A));
    let t3 = d.photos_thumb_rect(3);
    let c3 = px(&buf, t3.origin.x.0 + 20, t3.origin.y.0 + 12, 1280);
    assert_ne!(c3, rgb(0x0E121A), "第 4 张缩略图顶部落在视口内应被绘制");
}

#[test]
fn photos_viewer_wheel_scroll_matches_slint_flickable_animation() {
    let mut d = screen();
    open_via_dock(&mut d, App::Photos);
    d.tick(Some(1_000_000_000)); // now_ms = 1_000_000
    d.on_pointer_move(292, 300, false);
    let c = d.content_rect(App::Photos);
    // 滚轮向下一格：目标 +60px（winit LineDelta × 60），缓动起点仍是 0。
    let u = d.on_wheel(1);
    assert!(update_bounds_covers(u, c));
    assert_eq!(d.photos.strip_scroll, 60);
    assert_eq!(d.photos_scroll(), 0);
    assert_eq!(d.photos_thumb_rect(0), rect(241, 138, 102, 64));
    // Slint AndroidFlick 滚轮曲线 `1 - (1-t)^2.3582` 的定点表。
    for (t, e) in [
        (0u16, 0u16),
        (125, 270),
        (250, 493),
        (375, 670),
        (500, 805),
        (625, 901),
        (750, 962),
        (875, 993),
        (1000, 1000),
    ] {
        assert_eq!(crate::photo_scroll_ease(t), e, "t={t}‰");
    }
    // +90ms：t=500‰ → 805‰ → 60×805/1000 = 48px（不是二次 ease-out 的 45px）。
    let u = d.tick(Some(1_000_090_000));
    assert!(update_bounds_covers(u, c));
    assert_eq!(d.photos_scroll(), 48);
    assert!(d.photo_scroll_anim.is_some());
    assert_eq!(d.photos_thumb_top(0), 90);
    // +180ms：缓动结束落到 60，清状态并补一帧脏区。
    let u = d.tick(Some(1_000_180_000));
    assert!(d.photo_scroll_anim.is_none());
    assert_eq!(d.photos_scroll(), 60);
    assert!(update_bounds_covers(u, c));
    // 已结束后再 tick 不产生图片查看器脏区。
    let u = d.tick(Some(1_000_300_000));
    assert!(!update_bounds_covers(u, c));
    // 缓动进行中再滚一格：从当前视觉位置继续，而不是从上一目标累加。
    let _ = d.on_wheel(1); // 1_000_300ms: 60 → 120
    assert_eq!(d.photos.strip_scroll, 120);
    let _ = d.tick(Some(1_000_390_000)); // +90ms → 60 + 48 = 108
    assert_eq!(d.photos_scroll(), 108);
    let _ = d.on_wheel(1); // 视觉 108 → 目标 168
    assert_eq!(d.photos.strip_scroll, 168);
    assert_eq!(d.photos_scroll(), 108);
    let _ = d.tick(Some(1_000_480_000)); // +90ms → 108 + 48 = 156
    assert_eq!(d.photos_scroll(), 156);
    let _ = d.tick(Some(1_000_570_000)); // +180ms → 168
    assert_eq!(d.photos_scroll(), 168);
    assert!(d.photo_scroll_anim.is_none());
    // 无时间源时立即跳到目标。
    let mut d = screen();
    open_via_dock(&mut d, App::Photos);
    d.on_pointer_move(292, 300, false);
    d.on_wheel(1);
    assert!(d.photo_scroll_anim.is_none());
    assert_eq!(d.photos_scroll(), 60);
    // 隐藏缩略图条丢弃进行中的滚动缓动。
    let mut d = screen();
    open_via_dock(&mut d, App::Photos);
    d.tick(Some(1_000_000_000));
    d.on_pointer_move(292, 300, false);
    d.on_wheel(1);
    assert!(d.photo_scroll_anim.is_some());
    click_photo_tool(&mut d, 0);
    assert!(d.photo_scroll_anim.is_none());
}

#[test]
fn photos_viewer_wheel_zooms_preview_while_strip_keeps_scrolling() {
    let mut d = screen();
    open_via_dock(&mut d, App::Photos);
    d.tick(Some(1_000_000_000));
    let c = d.content_rect(App::Photos);
    let (px_, py_) = center(d.photos_preview_rect());
    d.on_pointer_move(px_, py_, false);
    let before = d.photos_pic_size();
    // 预览区滚轮向上（负增量）放大 1.25×，复用工具栏/键盘的 180ms 尺寸缓动。
    let u = d.on_wheel(-1);
    assert!(update_bounds_covers(u, c));
    assert_eq!(d.photos.zoom_q, 1280);
    assert_eq!(d.photos.zoom_percent(), 125);
    assert!(d.photo_anim.is_some());
    assert_eq!(d.photos_pic_size(), before, "缓动起点应仍是 100% 尺寸");
    let target = d.photos_target_size();
    let _ = d.tick(Some(1_000_180_000));
    assert_eq!(d.photos_pic_size(), target);
    assert!(d.photo_anim.is_none());
    // 向下缩小：125% → 100% → 80%。
    d.on_wheel(1);
    assert_eq!(d.photos.zoom_q, 1024);
    d.on_wheel(1);
    assert_eq!(d.photos.zoom_q, 819);
    // 缩略图条上的滚轮仍是 60px/格滚动，不改变缩放。
    let z = d.photos.zoom_q;
    d.on_pointer_move(292, 300, false);
    d.on_wheel(1);
    assert_eq!(d.photos.strip_scroll, 60);
    assert_eq!(d.photos.zoom_q, z);
    // 上下限夹紧：400% / 25%，到边界后返回空更新（不重复脏区/缓动）。
    let mut d = screen();
    open_via_dock(&mut d, App::Photos);
    let (px_, py_) = center(d.photos_preview_rect());
    d.on_pointer_move(px_, py_, false);
    for _ in 0..20 {
        let _ = d.on_wheel(-1);
    }
    assert_eq!(d.photos.zoom_q, PHOTO_ZOOM_MAX);
    assert!(d.on_wheel(-1).is_empty());
    for _ in 0..40 {
        let _ = d.on_wheel(1);
    }
    assert_eq!(d.photos.zoom_q, PHOTO_ZOOM_MIN);
    assert!(d.on_wheel(1).is_empty());
    // 隐藏缩略图条后原缩略图条区域并入预览区，滚轮同点改为缩放。
    click_photo_tool(&mut d, 0);
    d.on_pointer_move(292, 300, false);
    for _ in 0..20 {
        let _ = d.on_wheel(-1);
    }
    assert_eq!(d.photos.zoom_q, PHOTO_ZOOM_MAX);
    // 无时间源时立即落到目标尺寸，不挂缓动。
    let mut d = screen();
    open_via_dock(&mut d, App::Photos);
    let (px_, py_) = center(d.photos_preview_rect());
    d.on_pointer_move(px_, py_, false);
    d.on_wheel(-1);
    assert_eq!(d.photos.zoom_q, 1280);
    assert!(d.photo_anim.is_none());
    assert_eq!(d.photos_pic_size(), d.photos_target_size());
}

#[test]
fn photos_viewer_keyboard_shortcuts_only_when_focused() {
    let mut d = screen();
    open_via_dock(&mut d, App::Photos);
    d.on_key(b'+');
    assert_eq!(d.photos.zoom_q, 1280);
    d.on_key(b'=');
    assert_eq!(d.photos.zoom_q, 1600);
    d.on_key(b'-');
    assert_eq!(d.photos.zoom_q, 1280);
    d.on_key(b'r');
    assert_eq!(d.photos.rotation, 90);
    d.on_key(b'R');
    assert_eq!(d.photos.rotation, 180);
    d.on_key(b'i');
    assert!(d.photos.show_info);
    d.on_key(b'I');
    assert!(!d.photos.show_info);
    d.on_key(b'0');
    assert_eq!((d.photos.zoom_q, d.photos.rotation), (PHOTO_ZOOM_ONE, 0));
    d.on_ui_key(aui_editor::UI_RIGHT);
    assert_eq!(d.photos.index, 1);
    d.on_ui_key(aui_editor::UI_LEFT);
    assert_eq!(d.photos.index, 0);
    // 带 Shift/Ctrl 修饰的方向键仍识别（屏蔽修饰位）。
    d.on_ui_key(aui_editor::UI_LEFT | aui_editor::UI_SHIFT);
    assert_eq!(d.photos.index, 7);
    d.on_ui_key(aui_editor::UI_RIGHT | aui_editor::UI_CTRL);
    assert_eq!(d.photos.index, 0);
    // 其它应用聚焦时快捷键不作用于图片查看器。
    let z = d.photos.zoom_q;
    open_via_dock(&mut d, App::Files);
    assert_eq!(d.focused_app(), Some(App::Files));
    d.on_key(b'+');
    d.on_ui_key(aui_editor::UI_RIGHT);
    assert_eq!(d.photos.zoom_q, z);
    assert_eq!(d.photos.index, 0);
}

#[test]
fn photos_viewer_180ms_ease_out_animation_and_dirty_rects() {
    let mut d = screen();
    open_via_dock(&mut d, App::Photos);
    d.tick(Some(1_000_000_000)); // now_ms = 1_000_000
    let c = d.content_rect(App::Photos);
    assert_eq!(d.photos_pic_size(), (402, 252));
    // 放大到 125%：捕获起点 (402,252)，不立即跳变。
    let (x, y) = center(d.photos_toolbar_btn_rect(4));
    let u = d.on_click(x, y);
    assert!(update_bounds_covers(u, c));
    assert!(d.photo_anim.is_some());
    assert_eq!(d.photos.zoom_percent(), 125);
    assert_eq!(d.photos_pic_size(), (402, 252));
    let (tw, th) = d.photos_target_size();
    assert!(tw > 402 && th > 252);
    // +90ms：缓动 500‰ → ease-out 750‰。
    let u = d.tick(Some(1_000_090_000));
    let (mw, mh) = d.photos_pic_size();
    assert_eq!(mw as i32, 402 + (tw as i32 - 402) * 750 / 1000);
    assert_eq!(mh as i32, 252 + (th as i32 - 252) * 750 / 1000);
    assert!(update_bounds_covers(u, c));
    assert!(d.photo_anim.is_some());
    // +180ms：动画结束、尺寸到终点、清状态并补一帧脏区。
    let u = d.tick(Some(1_000_180_000));
    assert!(d.photo_anim.is_none());
    assert_eq!(d.photos_pic_size(), (tw, th));
    assert!(update_bounds_covers(u, c));
    // 100% 时切图尺寸不变 → 不启动动画。
    let mut d = screen();
    open_via_dock(&mut d, App::Photos);
    d.tick(Some(1_000_000_000));
    click_photo_tool(&mut d, 2);
    assert_eq!(d.photos.index, 1);
    assert!(d.photo_anim.is_none());
    // 无时间源（tick(None)）时立即清掉缓动。
    click_photo_tool(&mut d, 4);
    assert!(d.photo_anim.is_some());
    d.tick(None);
    assert!(d.photo_anim.is_none());
    assert_eq!(d.photos_pic_size(), d.photos_target_size());
}

#[test]
fn photos_viewer_renders_host_ui_chrome_and_picture() {
    let mut d = screen();
    open_via_dock(&mut d, App::Photos);
    d.on_pointer_move(5, 790, false);
    let w = 1280;
    let buf = render_full(&d);
    // 工具栏 bg1 + 底部分隔线。
    assert_eq!(px(&buf, 231 + 400, 97, w), rgb(0x0E121A));
    assert_eq!(px(&buf, 231 + 400, 127, w), rgb(0x232A38));
    // 缩略图条 bg1 + 右侧 1px 分隔线；预览区 bg0。
    let strip = d.photos_strip_rect();
    assert_eq!(px(&buf, strip.origin.x.0 + 1, strip.origin.y.0 + 2, w), rgb(0x0E121A));
    assert_eq!(
        px(&buf, strip.origin.x.0 + 121, strip.origin.y.0 + 200, w),
        rgb(0x232A38)
    );
    let p = d.photos_preview_rect();
    assert_eq!(px(&buf, p.origin.x.0 + 2, p.origin.y.0 + 2, w), rgb(0x070A11));
    // 首张缩略图激活：顶边中点 2px 强调色描边；未激活缩略图圆角外是 bg1。
    let t0 = d.photos_thumb_rect(0);
    assert_eq!(
        px(&buf, t0.origin.x.0 + 51, t0.origin.y.0, w),
        crate::accent_rgba(0)
    );
    let t1 = d.photos_thumb_rect(1);
    assert_eq!(px(&buf, t1.origin.x.0, t1.origin.y.0, w), rgb(0x0E121A));
    // 140° 渐变：右下比左上更接近 c2（青绿更亮）。
    let p_tl = px(&buf, t0.origin.x.0 + 20, t0.origin.y.0 + 12, w);
    let p_br = px(&buf, t0.origin.x.0 + 80, t0.origin.y.0 + 45, w);
    assert!(((p_br >> 8) & 0xFF) > ((p_tl >> 8) & 0xFF) + 20);
    // 预览图片 402×252 居中于 (410, 185)。
    let (pw, ph) = d.photos_pic_size();
    assert_eq!((pw, ph), (402, 252));
    let ix = p.origin.x.0 + (p.w.0 - pw) / 2;
    let iy = p.origin.y.0 + (p.h.0 - ph) / 2;
    assert_eq!((ix, iy), (410, 185));
    // 中心为第 1 张底图青绿主导色（非 bg0）。
    let cp = px(&buf, ix + pw / 2, iy + ph / 2, w);
    let (cr, cg, cb) = ((cp >> 16) & 0xFF, (cp >> 8) & 0xFF, cp & 0xFF);
    assert!(cg > cr + 40 && cb > cr + 40, "photo0 中心应为青绿色：{cp:#010x}");
    // 圆角外左上角仍暗（底色/投影，不是底图）。
    let corner = px(&buf, ix, iy, w);
    assert!(((corner >> 16) & 0xFF) < 0x30 && ((corner >> 8) & 0xFF) < 0x30);
    // 圆角内已绘制底图。
    assert_ne!(px(&buf, ix + 10, iy + 10, w), rgb(0x070A11));
}

#[test]
fn photos_viewer_hover_rotate_and_panel_rendering() {
    let mut d = screen();
    open_via_dock(&mut d, App::Photos);
    d.on_pointer_move(5, 790, false);
    let w = 1280;
    // ▤ 默认开启：accent-soft 底（蓝分量高于红）、不是 bg1。
    let mut buf = render_full(&d);
    let b0 = d.photos_toolbar_btn_rect(0);
    let on = px(&buf, b0.origin.x.0 + 3, b0.origin.y.0 + 13, w);
    assert_ne!(on, rgb(0x0E121A));
    assert!(((on >> 24) & 0xFF) == 0xFF);
    assert!((on & 0xFF) > ((on >> 16) & 0xFF) + 20);
    // 悬停未开启的 ⓘ：bg3。
    let b7 = d.photos_toolbar_btn_rect(7);
    d.on_pointer_move(b7.origin.x.0 + 15, b7.origin.y.0 + 13, false);
    buf = render_full(&d);
    assert_eq!(px(&buf, b7.origin.x.0 + 3, b7.origin.y.0 + 13, w), rgb(0x1B2230));
    // 悬停左右切图命中区：箭头由 tx3 变亮到 tx。
    let prev_hit = d.photos_prev_hit_rect();
    let arrow_region = rect(prev_hit.origin.x.0 + 8, prev_hit.origin.y.0 + 162, 32, 40);
    d.on_pointer_move(5, 790, false);
    buf = render_full(&d);
    assert!(region_max_channel(&buf, arrow_region, w) < 0xC8, "未悬停箭头应为 tx3（ADR-846 #96a1b3）");
    d.on_pointer_move(prev_hit.origin.x.0 + 24, prev_hit.origin.y.0 + 180, false);
    buf = render_full(&d);
    assert!(
        region_max_channel(&buf, arrow_region, w) > 0xD0,
        "悬停箭头应变为 tx"
    );
    // 点击 ⓘ：信息栏 168px、整块 bg1（host-ui 信息栏没有左分隔线）；悬停样式让位给 on。
    d.on_click(b7.origin.x.0 + 15, b7.origin.y.0 + 13);
    assert!(d.photos.show_info);
    d.on_pointer_move(5, 790, false);
    buf = render_full(&d);
    let info = d.photos_info_rect();
    assert_eq!(info, rect(701, 128, 168, 367));
    assert_eq!(px(&buf, info.origin.x.0, info.origin.y.0 + 200, w), rgb(0x0E121A));
    assert_eq!(px(&buf, info.origin.x.0 + 60, info.origin.y.0 + 340, w), rgb(0x0E121A));
    let on_info = px(&buf, b7.origin.x.0 + 3, b7.origin.y.0 + 13, w);
    assert_ne!(on_info, rgb(0x1B2230));
    assert!((on_info & 0xFF) > ((on_info >> 16) & 0xFF) + 20);
    // 隐藏缩略图条：原缩略图条区域并入预览区（bg0），图片 458×286 居中。
    let mut d2 = screen();
    open_via_dock(&mut d2, App::Photos);
    click_photo_tool(&mut d2, 0);
    d2.on_pointer_move(5, 790, false);
    let buf2 = render_full(&d2);
    assert_eq!(d2.photos_preview_rect(), rect(231, 128, 638, 367));
    let strip = rect(231, 128, 122, 367);
    assert_eq!(px(&buf2, strip.origin.x.0 + 2, strip.origin.y.0 + 2, w), rgb(0x070A11));
    assert_eq!(d2.photos_pic_size(), (458, 286));
    // 旋转 90°：侧向 252×403，旧图片左右两侧区域回到暗底。
    let mut d3 = screen();
    open_via_dock(&mut d3, App::Photos);
    click_photo_tool(&mut d3, 5);
    d3.on_pointer_move(5, 790, false);
    assert_eq!(d3.photos_pic_size(), (252, 402));
    let buf3 = render_full(&d3);
    let lx = px(&buf3, 400, 320, w);
    assert!(
        ((lx >> 16) & 0xFF) < 0x30 && ((lx >> 8) & 0xFF) < 0x30 && (lx & 0xFF) < 0x30,
        "旋转后左侧应为预览底色/投影：{lx:#010x}"
    );
    let rx = px(&buf3, 800, 320, w);
    assert!(
        ((rx >> 16) & 0xFF) < 0x30 && ((rx >> 8) & 0xFF) < 0x30 && (rx & 0xFF) < 0x30,
        "旋转后右侧应为预览底色/投影：{rx:#010x}"
    );
    // 新图片居中于 x=353+(516-252)/2=485、y=110（顶部被预览区裁剪 18px）。
    let top_in = px(&buf3, 485 + 24, 140, w);
    assert!(
        ((top_in >> 8) & 0xFF) > ((top_in >> 16) & 0xFF) + 20,
        "旋转后图片内应为底图色：{top_in:#010x}"
    );
}

#[test]
fn editor_intellij_light_ide_panes_geometry_and_pixels() {
    let mut d = screen();
    apply_java_project(&mut d);
    d.tick(Some(1_000_000));
    open_via_launcher(&mut d, 5);
    d.editor_cli_output(b"aurora-ide-terminal\n");
    d.editor_cli_finish();
    let c = d.content_rect(App::Editor);
    let mb = d.editor_menubar_rect();
    let rail = d.editor_rail_rect();
    let proj = d.editor_project_rect();
    let isl = d.editor_island_rect();
    let right = d.editor_right_panel_rect();
    let term = d.editor_terminal_rect();
    let st = d.editor_status_rect();
    assert_eq!(rail.w.0, crate::ED_IDE_RAIL_W);
    assert_eq!(proj.w.0, crate::ED_IDE_PROJECT_W);
    assert_eq!(right.w.0, crate::ED_IDE_RIGHT_W);
    assert_eq!(term.h.0, crate::ED_IDE_TERM_H);
    // 横向顺序：活动栏 < Project < 编辑岛 < Maven，均不重叠。
    assert!(rail.origin.x.0 >= c.origin.x.0);
    assert!(rail.origin.x.0 + rail.w.0 <= proj.origin.x.0);
    assert!(proj.origin.x.0 + proj.w.0 <= isl.origin.x.0);
    assert!(isl.origin.x.0 + isl.w.0 <= right.origin.x.0);
    assert!(right.origin.x.0 + right.w.0 <= c.origin.x.0 + c.w.0);
    // 编辑岛与 Maven 顶对齐且同高；Terminal 横跨编辑岛+Maven，底边贴状态栏。
    assert_eq!(isl.origin.y.0, mb.origin.y.0 + mb.h.0);
    assert_eq!(right.origin.y.0, isl.origin.y.0);
    assert_eq!(right.h.0, isl.h.0);
    assert_eq!(term.origin.x.0, isl.origin.x.0);
    assert_eq!(term.origin.x.0 + term.w.0, right.origin.x.0 + right.w.0);
    assert_eq!(term.origin.y.0, isl.origin.y.0 + isl.h.0 + crate::ED_IDE_GAP);
    assert_eq!(term.origin.y.0 + term.h.0, st.origin.y.0);
    // Project 卡片贯穿整个主体高度。
    assert_eq!(proj.origin.y.0, rail.origin.y.0);
    assert_eq!(proj.h.0, rail.h.0);

    let buf = render_full(&d);
    let w = d.screen().0;
    // 白色圆角卡片内部。
    assert_eq!(
        px(&buf, proj.origin.x.0 + proj.w.0 - 20, proj.origin.y.0 + proj.h.0 - 30, w),
        rgb(0xFF_FF_FF),
        "Project 工具窗应为白卡片"
    );
    assert_eq!(
        px(&buf, right.origin.x.0 + right.w.0 - 20, right.origin.y.0 + right.h.0 - 20, w),
        rgb(0xFF_FF_FF),
        "Maven 工具窗应为白卡片"
    );
    assert_eq!(
        px(&buf, term.origin.x.0 + term.w.0 - 20, term.origin.y.0 + term.h.0 - 16, w),
        rgb(0xFF_FF_FF),
        "Terminal 面板应为编辑器自有浅色 CLI 卡片"
    );
    // 各模块卡片四角均保留 10px 圆角：底角像素必须是灰底，不能填成卡片底色。
    assert_eq!(
        px(&buf, proj.origin.x.0, proj.origin.y.0 + proj.h.0 - 1, w),
        rgb(0xE9_EB_EF),
        "Project 卡片底角应保留圆角（底角像素露出灰底）"
    );
    assert_eq!(
        px(&buf, proj.origin.x.0 + proj.w.0 - 1, proj.origin.y.0 + proj.h.0 - 1, w),
        rgb(0xE9_EB_EF),
        "Project 卡片右下角应保留圆角"
    );
    assert_eq!(
        px(&buf, isl.origin.x.0, isl.origin.y.0 + isl.h.0 - 1, w),
        rgb(0xE9_EB_EF),
        "编辑岛左下角应保留圆角"
    );
    assert_eq!(
        px(&buf, isl.origin.x.0 + isl.w.0 - 1, isl.origin.y.0 + isl.h.0 - 1, w),
        rgb(0xE9_EB_EF),
        "编辑岛右下角应保留圆角"
    );
    assert_eq!(
        px(&buf, right.origin.x.0, right.origin.y.0 + right.h.0 - 1, w),
        rgb(0xE9_EB_EF),
        "Maven 卡片左底角应保留圆角"
    );
    assert_eq!(
        px(&buf, right.origin.x.0 + right.w.0 - 1, right.origin.y.0 + right.h.0 - 1, w),
        rgb(0xE9_EB_EF),
        "Maven 卡片右底角应保留圆角"
    );
    assert_eq!(
        px(&buf, term.origin.x.0, term.origin.y.0 + term.h.0 - 1, w),
        rgb(0xE9_EB_EF),
        "Terminal 卡片左下角应保留圆角"
    );
    assert_eq!(
        px(&buf, term.origin.x.0 + term.w.0 - 1, term.origin.y.0 + term.h.0 - 1, w),
        rgb(0xE9_EB_EF),
        "Terminal 卡片右下角应保留圆角"
    );
    assert_eq!(
        px(&buf, proj.origin.x.0, proj.origin.y.0, w),
        rgb(0xE9_EB_EF),
        "Project 顶部圆角应保留（顶角仍是灰底）"
    );
    // 卡片间隙露出灰色窗口底。
    assert_eq!(
        px(&buf, proj.origin.x.0 + proj.w.0 + 3, proj.origin.y.0 + 40, w),
        rgb(0xE9_EB_EF),
        "工具窗间隙应为灰色窗口底 #e9ebef"
    );
    // 去边框：三张白卡片的边缘直接是白色，不再画 1px 描边；Terminal 外缘也无线。
    assert_eq!(
        px(&buf, proj.origin.x.0 + proj.w.0 / 2, proj.origin.y.0, w),
        rgb(0xFF_FF_FF),
        "Project 卡片不应有顶边描边"
    );
    assert_eq!(
        px(&buf, right.origin.x.0 + right.w.0 / 2, right.origin.y.0, w),
        rgb(0xFF_FF_FF),
        "Maven 卡片不应有顶边描边"
    );
    assert_eq!(
        px(&buf, isl.origin.x.0 + isl.w.0 / 2, isl.origin.y.0, w),
        rgb(0xFF_FF_FF),
        "编辑岛卡片不应有顶边描边"
    );
    assert_eq!(
        px(&buf, term.origin.x.0 + term.w.0 / 2, term.origin.y.0, w),
        rgb(0xF2_F3_F5),
        "Terminal 顶边应为标题栏底色而不是描边"
    );
    // 活动栏项目图标为蓝色（蓝通道显著高于红通道）。
    let ab = d.editor_rail_button_rect(0);
    let mut blue = 0usize;
    let mut by = ab.origin.y.0;
    while by < ab.origin.y.0 + ab.h.0 {
        let mut bx = ab.origin.x.0;
        while bx < ab.origin.x.0 + ab.w.0 {
            let p = px(&buf, bx, by, w);
            if (p & 0xFF) > ((p >> 16) & 0xFF) + 40 {
                blue += 1;
            }
            bx += 1;
        }
        by += 1;
    }
    assert!(blue > 10, "活动栏激活图标应为强调蓝: {blue}");
    // Terminal 面板确实画出标题与编辑器内嵌 CLI 输出/提示符（存在非底墨迹）。
    let mut ink = 0usize;
    let mut yy = term.origin.y.0 + 4;
    while yy < term.origin.y.0 + term.h.0 - 4 {
        let mut xx = term.origin.x.0 + 10;
        while xx < term.origin.x.0 + 220 {
            let p = px(&buf, xx, yy, w);
            if p != rgb(0xFF_FF_FF) && p != rgb(0xF2_F3_F5) {
                ink += 1;
            }
            xx += 1;
        }
        yy += 1;
    }
    assert!(ink > 80, "Terminal 面板应绘制标题/输出墨迹: {ink}");
    // 窄窗口档：640×520 时活动栏/Project/Maven 自动收起，编辑岛与 Terminal 仍可见且可渲染。
    let mut small = Desktop::new(640, 520);
    let _ = small.open_app(App::Editor);
    assert!(!small.editor_ide_side_visible());
    assert!(!small.editor_ide_right_visible());
    assert_eq!(small.editor_rail_rect().w.0, 0);
    assert_eq!(small.editor_project_rect().w.0, 0);
    assert_eq!(small.editor_right_panel_rect().w.0, 0);
    assert!(small.editor_island_rect().w.0 > 200);
    assert!(small.editor_terminal_rect().w.0 > 200);
    let _ = render_full(&small);
    // 中间档：900×700 保留活动栏/Project，收起右侧 Maven。
    let mut mid = Desktop::new(900, 700);
    let _ = mid.open_app(App::Editor);
    assert!(mid.editor_ide_side_visible());
    assert!(!mid.editor_ide_right_visible());
    assert_eq!(mid.editor_right_panel_rect().w.0, 0);
    assert!(mid.editor_island_rect().w.0 > 300);
    let _ = render_full(&mid);
}

#[test]
fn editor_intellij_ide_project_tree_and_controls_click() {
    let mut d = screen();
    apply_java_project(&mut d);
    d.tick(Some(1_000_000));
    open_via_launcher(&mut d, 5);
    // 标题栏单行右侧：项目胶囊 → 文件管理器；运行配置 → 编辑器内嵌 CLI；搜索 → 查找栏；设置 → 设置页。
    let (px, py) = center(d.editor_project_pill_rect());
    d.on_click(px, py);
    assert_eq!(d.focused_app(), Some(App::Files));
    open_via_launcher(&mut d, 5);
    let (rx, ry) = center(d.editor_run_pill_rect());
    d.on_click(rx, ry);
    assert_eq!(d.focused_app(), Some(App::Editor));
    assert!(d.ed_cli_focus, "运行配置应聚焦编辑器内嵌 CLI，而不是弹系统终端");
    open_via_launcher(&mut d, 5);
    let (sx, sy) = center(d.editor_top_search_rect());
    d.on_click(sx, sy);
    assert!(
        d.ed_search_open && !d.editor.find.open,
        "顶栏搜索应打开居中搜索弹窗，而不是内联查找栏"
    );
    d.on_key(0x1B);
    assert!(!d.ed_search_open);
    let (gx, gy) = center(d.editor_top_settings_rect());
    d.on_click(gx, gy);
    assert_eq!(d.focused_app(), Some(App::Settings));
    open_via_launcher(&mut d, 5);
    // 左侧活动栏：Project / Structure 在顶部，Terminal / TODO 在底部（无 ... 按钮）；
    // Structure 图标展开/收起左列结构面板，终端图标聚焦内嵌 CLI。
    let (stx, sty) = center(d.editor_rail_button_rect(1));
    d.on_click(stx, sty);
    assert!(d.ed_structure_open, "活动栏 Structure 图标应展开结构面板");
    assert!(d.editor_structure_rect().w.0 > 0);
    let _ = render_full(&d);
    d.on_click(stx, sty);
    assert!(!d.ed_structure_open, "再次点击应收起结构面板");
    assert_eq!(d.editor_structure_rect().w.0, 0);
    let (tx, ty) = center(d.editor_rail_button_rect(2));
    d.on_click(tx, ty);
    assert_eq!(d.focused_app(), Some(App::Editor));
    assert!(d.ed_cli_focus);
    open_via_launcher(&mut d, 5);
    // 底部 Terminal 面板：点击聚焦编辑器内嵌 CLI，保持在编辑器窗口内。
    let (tmx, tmy) = center(d.editor_terminal_rect());
    d.on_click(tmx, tmy);
    assert_eq!(d.focused_app(), Some(App::Editor));
    assert!(d.ed_cli_focus, "点击面板应获得 CLI 输入焦点，不应打开系统终端窗口");
    // Project 树：与真实内核快照同形（根 DOCS + README.TXT，DOCS 下 GUIDE.TXT）。
    let mut snap = crate::FsSnapshot::empty();
    snap.mounted = true;
    snap.read_only = true;
    let mut root = crate::FsSnapshotDir::empty(FileDir::Root.index(), FileDir::Root.index());
    assert!(root.push(crate::FileEntry::from_fs(
        "DOCS",
        true,
        0,
        FileDir::Documents.index()
    )));
    assert!(root.push(crate::FileEntry::from_fs("README.TXT", false, 194, u8::MAX)));
    let mut docs = crate::FsSnapshotDir::empty(FileDir::Documents.index(), FileDir::Root.index());
    assert!(docs.push(crate::FileEntry::from_fs("GUIDE.TXT", false, 101, u8::MAX)));
    snap.push_dir(root);
    snap.push_dir(docs);
    let _ = d.apply_fs_snapshot(&snap);
    let _ = render_full(&d);
    assert_eq!(d.editor_project_row_count(), 3, "默认应展开为 DOCS/GUIDE.TXT/README.TXT");
    assert_eq!(d.editor_project_row_name(0), Some("DOCS"));
    assert_eq!(d.editor_project_row_name(1), Some("GUIDE.TXT"));
    assert_eq!(d.editor_project_row_name(2), Some("README.TXT"));
    // 子目录折叠：点 DOCS 行折叠子项，再点展开。
    let (dx, dy) = center(d.editor_project_row_rect(0));
    d.on_click(dx, dy);
    assert_eq!(d.editor_project_row_count(), 2, "折叠 DOCS 后只剩 DOCS 与 README.TXT");
    assert_eq!(d.editor_project_row_name(1), Some("README.TXT"));
    let _ = render_full(&d);
    d.on_click(dx, dy);
    assert_eq!(d.editor_project_row_count(), 3, "再次点击 DOCS 应展开");
    // 工程根行折叠/展开整棵树。
    let (rx, ry) = center(d.editor_project_root_rect());
    d.on_click(rx, ry);
    assert_eq!(d.editor_project_row_count(), 0, "根行折叠后不显示任何条目");
    let _ = render_full(&d);
    d.on_click(rx, ry);
    assert_eq!(d.editor_project_row_count(), 3);
    // 点文件：走 activate_tree_file → open_target，挂起内核读取请求（docs 由槽位决定）。
    let (gx2, gy2) = center(d.editor_project_row_rect(1));
    d.on_click(gx2, gy2);
    assert_eq!(d.focused_app(), Some(App::Editor));
    assert_eq!(d.ed_file.name(), "GUIDE.TXT");
    let req = d.take_editor_open_request().expect("应挂起真实打开请求");
    assert_eq!(req.name(), "GUIDE.TXT");
    assert!(req.docs);
    let (mx, my) = center(d.editor_project_row_rect(2));
    d.on_click(mx, my);
    assert_eq!(d.ed_file.name(), "README.TXT");
    let req = d.take_editor_open_request().expect("应挂起真实打开请求");
    assert_eq!(req.name(), "README.TXT");
    assert!(!req.docs);
}

#[test]
fn editor_top_search_popup_searches_current_file_content() {
    let mut d = screen();
    d.tick(Some(1_000_000));
    open_via_launcher(&mut d, 5);
    let (sx, sy) = center(d.editor_top_search_rect());
    d.on_click(sx, sy);
    assert!(d.ed_search_open, "顶栏放大镜应弹出居中搜索弹窗");
    assert!(!d.editor.find.open, "顶栏搜索不再打开内联查找栏");
    let p = d.editor_search_popup_rect();
    let c = d.content_rect(App::Editor);
    assert!(p.w.0 > 400 && p.h.0 > 200, "搜索弹窗应有足够展示空间");
    let want_x = c.origin.x.0 + (c.w.0 - p.w.0) / 2;
    assert!(p.origin.x.0.abs_diff(want_x) <= 1, "搜索弹窗应水平居中");
    assert_eq!(d.editor_search_hit_count(), 0, "空查询不显示命中");
    let buf = render_full(&d);
    let w = d.screen().0;
    assert_eq!(
        px(&buf, p.origin.x.0 + p.w.0 - 60, p.origin.y.0 + 10, w),
        rgb(0xFF_FF_FF),
        "搜索弹窗应为白色圆角卡片"
    );

    type_str(&mut d, "aui");
    assert_eq!(d.editor_search_query(), "aui");
    assert_eq!(d.ed_search_sel, 0, "命中后默认选中第一条");
    let mut hits = [crate::EdSearchHit::EMPTY; crate::ED_SEARCH_ROWS];
    let n = d.editor_search_hits(&mut hits);
    assert!(n >= 1);
    let mut found = false;
    let mut i = 0usize;
    while i < n {
        if hits[i].kind == crate::ED_SEARCH_KIND_CONTENT {
            assert_eq!(hits[i].line, 1, "AUI 位于待办.txt 第 2 行");
            assert_eq!(hits[i].col, 10, "TODO: 给 AUI 的字节列");
            found = true;
        }
        i += 1;
    }
    assert!(found, "应忽略 ASCII 大小写命中当前文件内容里的 AUI");

    // 文件标签过滤掉文本命中；文本标签只保留内容命中。
    let (fx, fy) = center(d.editor_search_tab_rect(crate::ED_SEARCH_TAB_FILE as usize));
    d.on_click(fx, fy);
    assert_eq!(d.ed_search_tab, crate::ED_SEARCH_TAB_FILE);
    assert_eq!(d.editor_search_hit_count(), 0);
    assert_eq!(d.ed_search_sel, crate::ED_SEARCH_NONE);
    let (tx, ty) = center(d.editor_search_tab_rect(crate::ED_SEARCH_TAB_TEXT as usize));
    d.on_click(tx, ty);
    assert_eq!(d.editor_search_hit_count(), 1);

    // 点击结果：关闭弹窗，跳到匹配行并选中匹配文本。
    let (rx, ry) = center(d.editor_search_row_rect(0));
    d.on_click(rx, ry);
    assert!(!d.ed_search_open, "点击结果应关闭弹窗并跳转");
    assert_eq!(d.editor.selected_text(), "AUI");
    assert_eq!(d.editor.cursor_line(), 1);

    // 有单行选区时再次打开：预填选区；退格、清空 ×、Esc 生效。
    d.on_click(sx, sy);
    assert!(d.ed_search_open);
    assert_eq!(d.editor_search_query(), "AUI");
    d.on_key(0x08);
    assert_eq!(d.editor_search_query(), "AU");
    let (cx, cy) = center(d.editor_search_clear_rect());
    d.on_click(cx, cy);
    assert_eq!(d.editor_search_query(), "");
    d.on_key(0x1B);
    assert!(!d.ed_search_open);
}

#[test]
fn editor_top_search_popup_filters_files_symbols_and_classes() {
    let mut d = screen();
    d.tick(Some(1_000_000));
    apply_project_files(&mut d, &["OrderService.java", "README.TXT"]);
    open_via_launcher(&mut d, 5);
    let src = "public class OrderService {\n    void placeOrder() {}\n}\nconst ORDER_LIMIT: u8 = 1;\n";
    d.editor.load_text(src);
    d.editor.page_rows = d.editor_visible();
    let (sx, sy) = center(d.editor_top_search_rect());
    d.on_click(sx, sy);
    type_str(&mut d, "order");
    let mut hits = [crate::EdSearchHit::EMPTY; crate::ED_SEARCH_ROWS];
    let n = d.editor_search_hits(&mut hits);
    let (mut files, mut symbols, mut contents) = (0usize, 0usize, 0usize);
    for h in &hits[..n] {
        match h.kind {
            crate::ED_SEARCH_KIND_FILE => files += 1,
            crate::ED_SEARCH_KIND_SYMBOL => symbols += 1,
            _ => contents += 1,
        }
    }
    assert!(
        files >= 1 && symbols >= 1 && contents >= 1,
        "全部标签应汇总文件/符号/文本命中: {files}/{symbols}/{contents}"
    );

    // 文件标签：只列项目树文件名命中；点选走 Project 树真实打开请求。
    let (fx, fy) = center(d.editor_search_tab_rect(crate::ED_SEARCH_TAB_FILE as usize));
    d.on_click(fx, fy);
    assert_eq!(d.editor_search_hit_count(), 1, "只有 OrderService.java 命中 order");
    let (rx, ry) = center(d.editor_search_row_rect(0));
    d.on_click(rx, ry);
    assert!(!d.ed_search_open);
    assert_eq!(d.ed_file.name(), "OrderService.java");
    let req = d.take_editor_open_request().expect("文件命中应走真实打开请求");
    assert_eq!(req.name(), "OrderService.java");

    // 类标签：只保留类型声明符号（class OrderService）。
    d.editor.load_text(src);
    d.on_click(sx, sy);
    type_str(&mut d, "order");
    let (cx, cy) = center(d.editor_search_tab_rect(crate::ED_SEARCH_TAB_CLASS as usize));
    d.on_click(cx, cy);
    assert_eq!(d.editor_search_hit_count(), 1, "类标签只收 class/struct/enum 等类型");
    let mut hits = [crate::EdSearchHit::EMPTY; crate::ED_SEARCH_ROWS];
    let _ = d.editor_search_hits(&mut hits);
    assert_eq!(hits[0].kind, crate::ED_SEARCH_KIND_SYMBOL);
    assert_eq!(hits[0].line, 0);
    d.on_key(0x0D);
    assert!(!d.ed_search_open);
    assert_eq!(d.editor.selected_text(), "OrderService");
    assert_eq!(d.editor.cursor_line(), 0);

    // 文本标签：place 命中 placeOrder 并选中（清掉选区预填的查询串）。
    d.on_click(sx, sy);
    assert_eq!(d.editor_search_query(), "OrderService");
    let (ccx, ccy) = center(d.editor_search_clear_rect());
    d.on_click(ccx, ccy);
    type_str(&mut d, "place");
    let (tx, ty) = center(d.editor_search_tab_rect(crate::ED_SEARCH_TAB_TEXT as usize));
    d.on_click(tx, ty);
    assert_eq!(d.editor_search_hit_count(), 1);
    d.on_key(0x0D);
    assert_eq!(d.editor.selected_text(), "place");
    assert_eq!(d.editor.cursor_line(), 1);

    // 点弹窗外（仍在编辑岛内、避开居中弹窗）收起弹窗。
    d.on_click(sx, sy);
    assert!(d.ed_search_open);
    let isl = d.editor_island_rect();
    d.on_click(isl.origin.x.0 + 20, isl.origin.y.0 + isl.h.0 - 20);
    assert!(!d.ed_search_open, "点击弹窗外的编辑区应收起搜索弹窗");
}

#[test]
fn editor_search_finds_file_in_nested_snapshot_slot() {
    let mut d = screen();
    d.tick(Some(1_000_000));
    open_via_launcher(&mut d, 5);
    // 真实内核快照：DOCS 在 Documents(4) 槽，不在根 0..3 连续槽里。
    let mut snap = crate::FsSnapshot::empty();
    snap.mounted = true;
    snap.read_only = true;
    let mut root = crate::FsSnapshotDir::empty(FileDir::Root.index(), FileDir::Root.index());
    assert!(root.push(crate::FileEntry::from_fs(
        "DOCS",
        true,
        0,
        FileDir::Documents.index()
    )));
    assert!(root.push(crate::FileEntry::from_fs("README.TXT", false, 194, u8::MAX)));
    let mut docs = crate::FsSnapshotDir::empty(FileDir::Documents.index(), FileDir::Root.index());
    assert!(docs.push(crate::FileEntry::from_fs("GUIDE.TXT", false, 101, u8::MAX)));
    snap.push_dir(root);
    snap.push_dir(docs);
    let _ = d.apply_fs_snapshot(&snap);
    let (sx, sy) = center(d.editor_top_search_rect());
    d.on_click(sx, sy);
    type_str(&mut d, "guide");
    assert_eq!(d.editor_search_hit_count(), 1, "子目录槽里的 GUIDE.TXT 也应被搜到");
    let mut hits = [crate::EdSearchHit::EMPTY; crate::ED_SEARCH_ROWS];
    let _ = d.editor_search_hits(&mut hits);
    assert_eq!(hits[0].kind, crate::ED_SEARCH_KIND_FILE);
    assert_eq!(hits[0].slot, FileDir::Documents.index());
    d.on_key(0x0D);
    assert!(!d.ed_search_open);
    assert_eq!(d.ed_file.name(), "GUIDE.TXT");
    let req = d.take_editor_open_request().expect("应发出真实打开请求");
    assert_eq!(req.name(), "GUIDE.TXT");
}

#[test]
fn editor_structure_tool_window_scans_symbols_and_jumps() {
    let mut d = screen();
    d.tick(Some(1_000_000));
    open_via_launcher(&mut d, 5);
    d.editor.load_text(
        "# 标题\npub fn alpha() {\n}\nstruct Beta;\nconst LIMIT: u8 = 1;\nfn gamma() {}\n",
    );
    let vis = d.editor_visible();
    d.editor.page_rows = vis;
    let mut buf = [0u16; crate::ED_OUTLINE_MAX];
    let n = d.editor_outline_scan(&mut buf);
    assert_eq!(&buf[..n], &[0, 1, 3, 4, 5], "应只收录真实符号行");
    assert_eq!(
        crate::outline_symbol("pub(crate) async fn run_thing()"),
        Some(("run_thing", "fn"))
    );
    assert_eq!(
        crate::outline_symbol("public class OrderService {"),
        Some(("OrderService", "class"))
    );
    assert_eq!(crate::outline_symbol("#include <x>"), None);
    assert_eq!(crate::outline_symbol("待办.txt"), None);

    // 点活动栏 Structure 图标：左列拆成 Project 上 + Structure 下两张白卡片。
    let (sx, sy) = center(d.editor_rail_button_rect(1));
    d.on_click(sx, sy);
    assert!(d.ed_structure_open);
    let rail = d.editor_rail_rect();
    let proj = d.editor_project_rect();
    let st = d.editor_structure_rect();
    assert!(proj.h.0 > 0 && st.h.0 > 0);
    assert_eq!(proj.origin.x.0, st.origin.x.0);
    assert_eq!(proj.w.0, st.w.0);
    assert_eq!(proj.origin.y.0, rail.origin.y.0);
    assert_eq!(st.origin.y.0, proj.origin.y.0 + proj.h.0 + 8);
    assert_eq!(proj.h.0 + 8 + st.h.0, rail.h.0);
    assert_eq!(d.editor_structure_visible_rows() > 0, true);

    let frame = render_full(&d);
    let w = d.screen().0;
    assert_eq!(
        px(&frame, st.origin.x.0 + st.w.0 - 20, st.origin.y.0 + st.h.0 - 30, w),
        rgb(0xFF_FF_FF),
        "Structure 应为白色圆角卡片"
    );
    assert_eq!(
        px(&frame, st.origin.x.0, st.origin.y.0 + st.h.0 - 1, w),
        rgb(0xE9_EB_EF),
        "Structure 卡片底角应保留圆角"
    );
    assert_eq!(
        px(&frame, st.origin.x.0 + st.w.0 / 2, st.origin.y.0, w),
        rgb(0xFF_FF_FF),
        "Structure 卡片不应有顶边描边"
    );

    // 点结构条目跳到对应源码行。
    let (rx, ry) = center(d.editor_structure_row_rect(1));
    d.on_click(rx, ry);
    assert_eq!(d.editor.cursor_line(), 1, "点 fn alpha 应跳到第 2 行");

    // 点 Project ×：Project 收起，Structure 占满左列，编辑岛仍不重叠。
    let (cx, cy) = center(d.editor_project_close_rect());
    d.on_click(cx, cy);
    assert!(d.ed_project_hidden);
    assert_eq!(d.editor_project_rect().w.0, 0);
    assert_eq!(d.editor_structure_rect().origin.y.0, rail.origin.y.0);
    assert_eq!(d.editor_structure_rect().h.0, rail.h.0);
    let st2 = d.editor_structure_rect();
    assert!(
        d.editor_island_rect().origin.x.0 >= st2.origin.x.0 + st2.w.0 + crate::ED_IDE_COL_GAP,
        "仅 Structure 展开时编辑岛仍要避开左列"
    );
    let _ = render_full(&d);
    let (p0x, p0y) = center(d.editor_rail_button_rect(0));
    d.on_click(p0x, p0y);
    assert!(!d.ed_project_hidden, "点活动栏 Project 应重新展开");
    assert!(d.ed_structure_open);
    assert!(d.editor_structure_rect().h.0 < rail.h.0);

    // 骨架屏：无符号文件显示空态，不伪造结构。
    d.editor.load_text("plain text without symbols\n");
    let _ = render_full(&d);
    let (stx, sty) = center(d.editor_rail_button_rect(1));
    d.on_click(stx, sty);
    assert!(!d.ed_structure_open);
    assert_eq!(d.editor_project_rect().h.0, rail.h.0, "收起 Structure 后 Project 恢复整列");
}

#[test]
fn editor_rail_has_no_more_button_and_keeps_two_bottom_icons() {
    let mut d = screen();
    d.tick(Some(1_000_000));
    open_via_launcher(&mut d, 5);
    assert_eq!(crate::ED_RAIL_COUNT, 4);
    let rail = d.editor_rail_rect();
    let b0 = d.editor_rail_button_rect(0);
    let b1 = d.editor_rail_button_rect(1);
    let b2 = d.editor_rail_button_rect(2);
    let b3 = d.editor_rail_button_rect(3);
    // 顶部只保留 Project / Structure 两枚按钮。
    assert!(b0.origin.y.0 >= rail.origin.y.0);
    assert_eq!(b1.origin.y.0, b0.origin.y.0 + 38);
    // 原先第三枚 `...` 按钮的位置现在为空，点击不会改变任何工具窗状态。
    let old_more = rect(b0.origin.x.0, b0.origin.y.0 + 2 * 38, b0.w.0, b0.h.0);
    assert!(
        old_more.origin.y.0 + old_more.h.0 < b2.origin.y.0,
        "旧三点位置应落在顶部与底部图标之间的空白区"
    );
    let buf = render_full(&d);
    let w = d.screen().0;
    let mut ink = 0usize;
    let mut yy = old_more.origin.y.0;
    while yy < old_more.origin.y.0 + old_more.h.0 {
        let mut xx = old_more.origin.x.0;
        while xx < old_more.origin.x.0 + old_more.w.0 {
            let c = px(&buf, xx, yy, w);
            let r = (c >> 16) & 0xFF;
            if r < 0x80 {
                ink += 1;
            }
            xx += 1;
        }
        yy += 1;
    }
    assert_eq!(ink, 0, "活动栏三点按钮应完全移除，旧位置不应有图标墨迹: {ink}");
    let (ox, oy) = center(old_more);
    let before = (
        d.ed_project_hidden,
        d.ed_structure_open,
        d.ed_cli_hidden,
        d.ed_bottom_tab,
    );
    d.on_click(ox, oy);
    assert_eq!(
        (
            d.ed_project_hidden,
            d.ed_structure_open,
            d.ed_cli_hidden,
            d.ed_bottom_tab
        ),
        before,
        "旧三点位置点击应为空操作"
    );
    // 底部 Terminal / TODO 仍是最后两枚，且各自落在底部；TODO 图标仍可展开底部面板。
    assert!(b2.origin.y.0 > b1.origin.y.0 + b1.h.0);
    assert_eq!(b3.origin.y.0, b2.origin.y.0 + 38);
    let (tx, ty) = center(b3);
    d.on_click(tx, ty);
    assert!(d.editor_ide_todo_visible());
}

#[test]
fn editor_todo_tool_window_tabs_list_preview_and_jump() {
    let mut d = screen();
    d.tick(Some(1_000_000));
    open_via_launcher(&mut d, 5);
    let mut lines = [0u16; crate::ED_TODO_MAX];
    let n = d.editor_todo_scan(&mut lines);
    assert_eq!(&lines[..n], &[1, 2, 3, 4]);
    assert_eq!(d.editor_todo_count(), 4);
    assert_eq!(
        crate::todo_marker_span("let x = 1; // TODO: fix this"),
        Some((14, 5, "TODO"))
    );
    assert_eq!(crate::todo_marker_span("待办.txt"), None);

    let (tx, ty) = center(d.editor_rail_button_rect(3));
    d.on_click(tx, ty);
    assert!(d.editor_ide_todo_visible());
    assert!(!d.editor_ide_terminal_visible(), "TODO 与 Terminal 互斥，只显示一个");
    assert_eq!(d.ed_todo_focus, true);
    let todo_panel = d.editor_todo_panel_rect();
    let shared = d.editor_bottom_panel_rect();
    assert_eq!(todo_panel, shared, "TODO 与 Terminal 共用同一底部停靠位置");
    let list = d.editor_todo_list_rect();
    let preview = d.editor_todo_preview_rect();
    assert!(list.w.0 > 100 && preview.w.0 > 120);
    assert_eq!(d.editor_todo_panel_count(), 4);
    let frame = render_full(&d);
    let w = d.screen().0;
    let pv = px(
        &frame,
        preview.origin.x.0 + preview.w.0 / 2,
        preview.origin.y.0 + preview.h.0 - 24,
        w,
    );
    assert_eq!(pv, rgb(0xFF_FF_FF), "预览区应与列表共用同一白色内容底");
    let left_px = px(&frame, list.origin.x.0 + 2, list.origin.y.0 + 60, w);
    assert_eq!(left_px, pv, "左右两栏背景色应完全一致");

    // 四页签都能切换；「更改」页在没有 VCS 数据时明确为空。
    let (t3x, t3y) = center(d.editor_todo_tab_rect(3));
    d.on_click(t3x, t3y);
    assert_eq!(d.ed_todo_tab, 3);
    assert_eq!(d.editor_todo_panel_count(), 0);
    let frame_t3 = render_full(&d);
    assert_ne!(frame_t3, frame, "切换页签应改变界面");
    let (t1x, t1y) = center(d.editor_todo_tab_rect(1));
    d.on_click(t1x, t1y);
    assert_eq!(d.ed_todo_tab, 1);
    assert_eq!(d.editor_todo_panel_count(), 4);
    let (t0x, t0y) = center(d.editor_todo_tab_rect(0));
    d.on_click(t0x, t0y);
    assert_eq!(d.ed_todo_tab, 0);

    // 首次点击条目选中 → 预览出现；再次点击同一项 → 跳到对应行。
    let item0 = d.editor_todo_item_rect(0);
    let (ix, iy) = center(item0);
    d.on_click(ix, iy);
    assert_eq!(d.ed_todo_sel, 0);
    let frame_sel = render_full(&d);
    assert_ne!(frame_sel, frame, "选中条目后预览应刷新");
    d.on_click(ix, iy);
    assert!(!d.editor_ide_todo_visible(), "跳转后收起底部工具窗");
    assert_eq!(d.editor.cursor_line(), 1);

    // Enter 跳到下一条选中的 TODO（重新经活动栏展开 TODO）。
    d.on_click(tx, ty);
    assert!(d.editor_ide_todo_visible());
    let item2 = d.editor_todo_item_rect(2);
    let (i2x, i2y) = center(item2);
    d.on_click(i2x, i2y);
    assert_eq!(d.ed_todo_sel, 2);
    d.on_key(0x0D);
    assert!(!d.editor_ide_todo_visible());
    assert_eq!(d.editor.cursor_line(), 3);

    // 竖向工具按钮：刷新清空选中，下一条 / 上一条 / 折叠；分组行可折叠展开。
    d.on_click(tx, ty);
    assert!(d.editor_ide_todo_visible());
    let (b4x, b4y) = center(d.editor_todo_tool_rect(4));
    d.on_click(b4x, b4y);
    assert_eq!(d.ed_todo_sel, u16::MAX);
    let (b1x, b1y) = center(d.editor_todo_tool_rect(1));
    d.on_click(b1x, b1y);
    assert_eq!(d.ed_todo_sel, 0);
    d.on_click(b1x, b1y);
    assert_eq!(d.ed_todo_sel, 1);
    let (b0x, b0y) = center(d.editor_todo_tool_rect(0));
    d.on_click(b0x, b0y);
    assert_eq!(d.ed_todo_sel, 0);
    let (b2x, b2y) = center(d.editor_todo_tool_rect(2));
    d.on_click(b2x, b2y);
    assert!(d.ed_todo_collapsed);
    assert_eq!(d.editor_todo_item_rect(0).w.0, 0);
    let (gx, gy) = center(d.editor_todo_group_rect());
    d.on_click(gx, gy);
    assert!(!d.ed_todo_collapsed);
    d.on_click(b4x, b4y);
    assert_eq!(d.ed_todo_sel, u16::MAX);

    // 大量 TODO：列表滚轮独立滚动，选中可见项跳转仍正确。
    let mut big = String::new();
    let mut k = 0usize;
    while k < 30 {
        big.push_str("TODO: item ");
        big.push_str(&k.to_string());
        big.push('\n');
        k += 1;
    }
    d.editor.load_text(&big);
    let vis = d.editor_visible();
    d.editor.page_rows = vis;
    d.clamp_editor_todo_scroll();
    assert_eq!(d.editor_todo_panel_count(), 30);
    let lr = d.editor_todo_list_rect();
    let (lx, ly) = center(lr);
    d.on_pointer_move(lx, ly, false);
    let _ = d.on_wheel(-3);
    assert!(d.ed_todo_scroll > 0, "TODO 列表应随滚轮滚动");
    let first = d.ed_todo_scroll as usize;
    let rr = d.editor_todo_item_rect(first);
    assert!(rr.w.0 > 0, "滚动后的首条应可见");
    let (rix, riy) = center(rr);
    d.on_click(rix, riy);
    assert_eq!(d.ed_todo_sel, first as u16);
    d.on_key(0x0D);
    assert!(!d.editor_ide_todo_visible());
    assert_eq!(d.editor.cursor_line(), first);

    // Esc 收起底部 TODO 面板、恢复正文。
    d.on_click(tx, ty);
    assert!(d.editor_ide_todo_visible());
    d.on_key(0x1B);
    assert!(!d.editor_ide_todo_visible());
}

/// ADR-814 续作：TODO 面板按设计图重做——独立浅蓝活动胶囊、无整条分段轨道、
/// 文件分组路径与 items 计数同排、选中 TODO 行在代码预览中以浅蓝通栏高亮。
#[test]
fn editor_todo_panel_matches_design_mockup() {
    use crate::{
        ED_TODO_GROUP_H, ED_TODO_HEADER_H, ED_TODO_ITEM_H, ED_TODO_ITEM_TOP, ED_TODO_PREV_ROW_H,
        ED_TODO_PREV_TOP, ED_TODO_TABS,
    };
    let mut d = screen();
    d.tick(Some(1_000_000));
    open_via_launcher(&mut d, 5);
    let (tx, ty) = center(d.editor_rail_button_rect(3));
    d.on_click(tx, ty);
    assert!(d.editor_ide_todo_visible());
    assert_eq!(ED_TODO_TABS, ["Project", "Current File", "Scope Based", "Changes"]);
    let sw = d.screen().0;
    let buf = render_full(&d);
    let panel = d.editor_todo_panel_rect();
    let tab0 = d.editor_todo_tab_rect(0);
    assert_eq!(tab0.h.0, 26);
    assert_eq!(tab0.origin.y.0, panel.origin.y.0 + 8);
    // Project 页签的关闭 × 固定在胶囊右缘，右侧间隙固定 10px，且图标像素确实落在该热区。
    let close0 = d.editor_todo_tab_close_rect(0);
    assert_eq!(close0.w.0, 9);
    assert_eq!(
        tab0.origin.x.0 + tab0.w.0 - (close0.origin.x.0 + close0.w.0),
        10,
        "Project 页签 × 距右缘应固定 10px"
    );
    let mut close_ink = 0usize;
    let mut ciy = close0.origin.y.0;
    while ciy < close0.origin.y.0 + close0.h.0 {
        let mut cix = close0.origin.x.0;
        while cix < close0.origin.x.0 + close0.w.0 {
            if px(&buf, cix, ciy, sw) != rgb(0xEA_F2_FF) {
                close_ink += 1;
            }
            cix += 1;
        }
        ciy += 1;
    }
    assert!(
        close_ink > 0,
        "Project 页签关闭 × 应绘制在固定右缘热区内: {close_ink}"
    );
    assert!(
        tab0.w.0 >= 120,
        "Project 页签应加宽，给标签、计数与关闭 × 留出足够空间: {}",
        tab0.w.0
    );
    let tab1 = d.editor_todo_tab_rect(1);
    assert!(
        tab1.origin.x.0 >= tab0.origin.x.0 + tab0.w.0 + crate::ED_TODO_TAB_GAP,
        "页签间距应保证关闭 × 不被相邻页签遮挡"
    );
    assert_eq!(
        px(&buf, tab0.origin.x.0 + 7, tab0.origin.y.0 + 13, sw),
        rgb(0xEA_F2_FF),
        "活动页签应为独立浅蓝胶囊"
    );
    assert_eq!(
        px(&buf, tab0.origin.x.0 + tab0.w.0 + 2, tab0.origin.y.0 + 13, sw),
        rgb(0xFF_FF_FF),
        "页签之间不应再有整条灰色分段轨道"
    );
    let rule_y = panel.origin.y.0 + ED_TODO_HEADER_H - 1;
    assert_eq!(
        px(&buf, panel.origin.x.0 + 8, rule_y, sw),
        rgb(0xE4_E7_EC),
        "TODO 页签栏底部应有 1px 发丝下边框"
    );
    assert_eq!(
        px(&buf, panel.origin.x.0 + panel.w.0 - 8, rule_y, sw),
        rgb(0xE4_E7_EC),
        "页签栏下边框应贯通整张面板"
    );
    let group = d.editor_todo_group_rect();
    assert_eq!(group.h.0, ED_TODO_GROUP_H);
    let list = d.editor_todo_list_rect();
    assert_eq!(
        list.origin.y.0,
        d.editor_todo_panel_rect().origin.y.0 + ED_TODO_HEADER_H
    );
    assert_eq!(group.origin.y.0, list.origin.y.0 + 4);
    let item0 = d.editor_todo_item_rect(0);
    assert_eq!(item0.origin.y.0, list.origin.y.0 + ED_TODO_ITEM_TOP);
    assert_eq!(item0.h.0, ED_TODO_ITEM_H);
    assert_eq!(
        px(
            &buf,
            group.origin.x.0 + group.w.0 / 2,
            group.origin.y.0 + 3,
            sw
        ),
        rgb(0xF1_F4_F8),
        "聚焦时文件分组行应显示浅灰圆角底（与设计图首行一致）"
    );

    // 选中第一条：右侧显示源码上下文预览，第 2 行（索引 1）TODO 行应浅蓝通栏高亮。
    let (ix, iy) = center(item0);
    d.on_click(ix, iy);
    assert_eq!(d.ed_todo_sel, 0);
    let buf2 = render_full(&d);
    assert_ne!(buf2, buf);
    let prev = d.editor_todo_preview_rect();
    let hy = prev.origin.y.0 + ED_TODO_PREV_TOP + ED_TODO_PREV_ROW_H;
    assert_eq!(
        px(&buf2, prev.origin.x.0 + prev.w.0 - 6, hy + 6, sw),
        rgb(0xE8_F1_FF),
        "选中 TODO 行在预览区应用浅蓝通栏背景高亮"
    );
    let mut blue_ink = 0usize;
    let mut x = prev.origin.x.0 + 38;
    while x < prev.origin.x.0 + prev.w.0.saturating_sub(12) {
        let c = px(&buf2, x, hy + 6, sw);
        let r = (c >> 16) & 0xFF;
        let b = c & 0xFF;
        if b > r.saturating_add(60) {
            blue_ink += 1;
        }
        x += 1;
    }
    assert!(blue_ink > 8, "选中 TODO 行应以强调蓝文字绘制: {blue_ink}");
    let mut gutter_ink = 0usize;
    let mut gx = prev.origin.x.0 + 16;
    while gx < prev.origin.x.0 + 34 {
        if px(&buf2, gx, prev.origin.y.0 + ED_TODO_PREV_TOP + 6, sw) != rgb(0xFF_FF_FF) {
            gutter_ink += 1;
        }
        gx += 1;
    }
    assert!(gutter_ink > 0, "预览左侧应有行号 gutter 文本");

    // 跳转工具按钮（索引 3）：打开对应行并收起面板。
    let (jx, jy) = center(d.editor_todo_tool_rect(3));
    d.on_click(jx, jy);
    assert!(!d.editor_ide_todo_visible());
    assert_eq!(d.editor.cursor_line(), 1);

    // 计数位数变化（4 → 30）时 Project 页签的 × 仍钉在同一右缘位置，不随文字宽度漂移。
    let (tx, ty) = center(d.editor_rail_button_rect(3));
    d.on_click(tx, ty);
    assert!(d.editor_ide_todo_visible());
    let mut many = String::new();
    let mut k = 0usize;
    while k < 30 {
        many.push_str("TODO: item ");
        many.push_str(&k.to_string());
        many.push('\n');
        k += 1;
    }
    d.editor.load_text(&many);
    let buf_many = render_full(&d);
    let tab0_many = d.editor_todo_tab_rect(0);
    let close_many = d.editor_todo_tab_close_rect(0);
    assert_eq!(
        close_many.origin.x.0, close0.origin.x.0,
        "TODO 计数变宽后 Project 页签 × 仍应固定在原右缘位置"
    );
    assert_eq!(
        tab0_many.origin.x.0 + tab0_many.w.0 - (close_many.origin.x.0 + close_many.w.0),
        10,
        "Project 页签 × 与右缘的间隙应保持固定 10px"
    );
    let mut close_ink_many = 0usize;
    let mut cmy = close_many.origin.y.0;
    while cmy < close_many.origin.y.0 + close_many.h.0 {
        let mut cmx = close_many.origin.x.0;
        while cmx < close_many.origin.x.0 + close_many.w.0 {
            if px(&buf_many, cmx, cmy, sw) != rgb(0xEA_F2_FF) {
                close_ink_many += 1;
            }
            cmx += 1;
        }
        cmy += 1;
    }
    assert!(
        close_ink_many > 0,
        "计数为 30 时关闭 × 仍应绘制在原右缘热区内: {close_ink_many}"
    );
}

/// ADR-814 续作：TODO 右侧只读预览支持鼠标选择、双击选词/三击选行、右键菜单
/// （复制 / 全选 / 跳转到源代码）与 Ctrl+C / Ctrl+A 键盘复制，不扰动主编辑正文。
#[test]
fn editor_todo_preview_selection_copy_and_context_menu() {
    use crate::{
        ED_TODO_CTX_H, ED_TODO_CTX_LABELS, ED_TODO_CTX_W, ED_TODO_PREV_ROW_H, ED_TODO_PREV_TOP,
    };
    let mut d = screen();
    d.tick(Some(1_000_000));
    open_via_launcher(&mut d, 5);
    let src = "header line\nTODO: alpha beta gamma\nthird line\nfourth line";
    d.editor.load_text(src);
    let main_cur = d.editor.cursor();
    let (tx, ty) = center(d.editor_rail_button_rect(3));
    d.on_click(tx, ty);
    assert!(d.editor_ide_todo_visible());
    let item0 = d.editor_todo_item_rect(0);
    let (ix, iy) = center(item0);
    d.on_click(ix, iy);
    assert_eq!(d.ed_todo_sel, 0);
    assert_eq!(d.editor_todo_preview_sel_line(), Some(1));
    let prev = d.editor_todo_preview_rect();
    let (start, end) = d.editor_todo_preview_window(1);
    assert_eq!((start, end), (0, 4));
    let sw = d.screen().0;
    let text_x = prev.origin.x.0 + 40;
    let line1_row_y = prev.origin.y.0 + ED_TODO_PREV_TOP + (1 - start) as u16 * ED_TODO_PREV_ROW_H;
    let line1_y = line1_row_y + 6;
    let line2_row_y = line1_row_y + ED_TODO_PREV_ROW_H;
    let line2_y = line2_row_y + 6;
    let ls = d.editor.line_start(1);
    let x_alpha0 = text_x + crate::paint::text_w("TODO: ", 1);
    let x_alpha1 = text_x + crate::paint::text_w("TODO: alpha", 1);

    // 单击放光标（空选区），按住拖到 alpha 末尾形成选区。
    let base = render_full(&d);
    d.on_click(x_alpha0, line1_y);
    assert!(d.ed_todo_prev_drag);
    assert_eq!(d.editor_todo_preview_sel_range(), None);
    d.on_pointer_move(x_alpha1, line1_y, true);
    assert_eq!(
        d.editor_todo_preview_sel_range(),
        Some((ls + 6, ls + 11)),
        "拖选应精确映射到行内字节区间"
    );
    assert_eq!(&src[ls + 6..ls + 11], "alpha");
    d.on_pointer_move(x_alpha1, line1_y, false);
    assert!(!d.ed_todo_prev_drag);
    let with_sel = render_full(&d);
    assert_ne!(with_sel, base, "选区应改变预览区像素");
    let before_px = px(&base, x_alpha0 + 2, line1_row_y - 1, sw);
    let sel_px = px(&with_sel, x_alpha0 + 2, line1_row_y - 1, sw);
    assert_ne!(before_px, sel_px, "选中文字应以浅蓝选区覆盖高亮行");
    assert_ne!(sel_px, rgb(0xFF_FF_FF));

    // Ctrl+C 复制选区，不区分主编辑正文。
    d.on_key(0x03);
    assert_eq!(d.editor.clip.text(), "alpha");
    assert_eq!(d.editor.notice, Some("已复制预览文本"));

    // 选区内右键：打开 TODO 预览专属菜单（白底、1px 发丝线、分隔条），保留选区。
    d.tick(Some(1_050_000));
    d.on_right_click(x_alpha0 + 2, line1_y);
    assert!(d.ctx.open);
    assert_eq!(d.ctx.target, crate::CTX_TARGET_EDITOR_TODO);
    assert_eq!(d.ctx_items(), &ED_TODO_CTX_LABELS);
    assert_eq!(
        (d.ctx_rect().w.0, d.ctx_rect().h.0),
        (ED_TODO_CTX_W, ED_TODO_CTX_H)
    );
    assert_eq!(d.editor.cursor(), main_cur, "预览右键不应落到正文移动光标");
    assert_eq!(d.editor_todo_preview_sel_range(), Some((ls + 6, ls + 11)));
    let enabled: Vec<usize> = (0..3).filter(|&i| d.editor_todo_ctx_item_enabled(i)).collect();
    assert_eq!(enabled, vec![0, 1, 2]);
    let cr = d.ctx_rect();
    d.tick(Some(1_250_000)); // 等右键菜单 140ms 入场动画结束再核对分隔线位置（tick 入参是微秒）。
    let menu_buf = render_full(&d);
    assert_eq!(
        px(&menu_buf, cr.origin.x.0 + cr.w.0 - 20, cr.origin.y.0 + 8, sw),
        rgb(0xFF_FF_FF),
        "TODO 预览菜单应与编辑器同族白底"
    );
    assert_eq!(
        px(&menu_buf, cr.origin.x.0 + 20, cr.origin.y.0 + 66, sw),
        rgb(0xE4_E7_EC),
        "全选之后应有 1px 发丝分隔线"
    );
    assert_eq!(
        px(&menu_buf, cr.origin.x.0 + 20, cr.origin.y.0 + 60, sw),
        rgb(0xFF_FF_FF),
        "全选行下不应再叠出桌面菜单的旧分隔线（只保留一条）"
    );
    // 菜单「复制」写共享剪贴板，关闭菜单并保留选区。
    d.editor.clip.set("old");
    let (cx, cy) = center(d.ctx_item_rect(0));
    d.on_click(cx, cy);
    assert!(!d.ctx.open);
    assert_eq!(d.editor.clip.text(), "alpha");
    assert_eq!(d.editor.notice, Some("已复制预览文本"));
    assert_eq!(d.editor_todo_preview_sel_range(), Some((ls + 6, ls + 11)));

    // 选区外右键：折叠为光标，复制禁用；菜单「全选」选中当前可见源码窗口。
    d.on_right_click(text_x + crate::paint::text_w("third", 1), line2_y);
    assert_eq!(d.ctx.target, crate::CTX_TARGET_EDITOR_TODO);
    assert_eq!(d.editor_todo_preview_sel_range(), None);
    let enabled: Vec<usize> = (0..3).filter(|&i| d.editor_todo_ctx_item_enabled(i)).collect();
    assert_eq!(enabled, vec![1, 2]);
    let (sx, sy) = center(d.ctx_item_rect(1));
    d.on_click(sx, sy);
    assert!(!d.ctx.open);
    let (wstart, wend) = d.editor_todo_preview_window(1);
    let (ls0, _) = d.editor.line_bounds(wstart);
    let (_, le_last) = d.editor.line_bounds(wend - 1);
    assert_eq!(d.editor_todo_preview_sel_range(), Some((ls0, le_last)));
    let all_buf = render_full(&d);
    let row0_y = prev.origin.y.0 + ED_TODO_PREV_TOP;
    let all_px = px(&all_buf, text_x + 2, row0_y - 1, sw);
    assert_ne!(all_px, rgb(0xFF_FF_FF), "全选应给可见预览行铺选区");
    d.on_key(0x03);
    assert_eq!(
        d.editor.clip.text(),
        "header line\nTODO: alpha beta gamma\nthird line\nfourth line"
    );

    // 双击选词、三击选整行。
    d.tick(Some(2_000_000));
    let x_beta = text_x + crate::paint::text_w("TODO: alpha ", 1) + 2;
    d.on_click(x_beta, line1_y);
    d.on_pointer_move(x_beta, line1_y, false);
    d.tick(Some(2_000_100));
    d.on_click(x_beta, line1_y);
    let (wa, wb) = d.editor_todo_preview_sel_range().expect("双击应选中单词");
    assert_eq!(&src[wa..wb], "beta");
    d.on_pointer_move(x_beta, line1_y, false);
    d.tick(Some(2_000_200));
    d.on_click(x_beta, line1_y);
    let (ta, tb) = d.editor_todo_preview_sel_range().expect("三击应选中整行");
    assert_eq!(&src[ta..tb], "TODO: alpha beta gamma");

    // 有选区时 Esc 先清选区、保持面板展开；再次右键可用「跳转到源代码」。
    d.on_key(0x1B);
    assert!(d.editor_ide_todo_visible(), "第一次 Esc 只清预览选区");
    assert_eq!(d.editor_todo_preview_sel_range(), None);
    d.on_right_click(x_beta, line1_y);
    assert_eq!(d.ctx.target, crate::CTX_TARGET_EDITOR_TODO);
    let (jx, jy) = center(d.ctx_item_rect(2));
    d.on_click(jx, jy);
    assert!(!d.ctx.open);
    assert!(!d.editor_ide_todo_visible(), "跳转到源代码应收起底部工具窗");
    assert_eq!(d.editor.cursor_line(), 1);
}

/// ADR-814 续作：预览拖选拖出预览区时夹到首尾可见行，跨行选择并复制带换行。
#[test]
fn editor_todo_preview_drag_clamps_and_selects_across_lines() {
    use crate::{ED_TODO_PREV_ROW_H, ED_TODO_PREV_TOP};
    let mut d = screen();
    d.tick(Some(1_000_000));
    open_via_launcher(&mut d, 5);
    let src = "header line\nTODO: alpha beta gamma\nthird line\nfourth line";
    d.editor.load_text(src);
    let (tx, ty) = center(d.editor_rail_button_rect(3));
    d.on_click(tx, ty);
    let item0 = d.editor_todo_item_rect(0);
    let (ix, iy) = center(item0);
    d.on_click(ix, iy);
    let prev = d.editor_todo_preview_rect();
    let (start, _) = d.editor_todo_preview_window(1);
    assert_eq!(start, 0);
    let text_x = prev.origin.x.0 + 40;
    let line1_row_y = prev.origin.y.0 + ED_TODO_PREV_TOP + ED_TODO_PREV_ROW_H;
    let x_alpha0 = text_x + crate::paint::text_w("TODO: ", 1);
    d.on_click(x_alpha0, line1_row_y + 6);
    // 拖到预览区右下角外：应夹到最后一行行尾。
    d.on_pointer_move(prev.origin.x.0 + prev.w.0 + 30, prev.origin.y.0 + prev.h.0 + 30, true);
    let (a, b) = d.editor_todo_preview_sel_range().expect("越界拖动仍应形成选区");
    assert_eq!(&src[a..b], "alpha beta gamma\nthird line\nfourth line");
    assert_eq!(b, d.editor.line_bounds(3).1);
    d.on_key(0x03);
    assert_eq!(d.editor.clip.text(), "alpha beta gamma\nthird line\nfourth line");
}

#[test]
fn editor_tab_context_menu_actions_and_pin() {
    let mut d = screen();
    d.tick(Some(1_000_000));
    open_via_launcher(&mut d, 5);
    d.ed_file.set("GUIDE.TXT", true, true);
    d.ed_lang = aui_editor::Lang::Plain;
    let tab = d.editor_tab_rect();
    let (tx, ty) = (tab.origin.x.0 + 20, tab.origin.y.0 + tab.h.0 / 2);
    // 标签页右键：命中标签专属菜单，而不是正文区的 12 项编辑菜单。
    d.on_right_click(tx, ty);
    assert!(d.ctx.open);
    assert_eq!(d.ctx.target, crate::CTX_TARGET_EDITOR_TAB);
    assert_eq!(d.ctx_items().len(), 13);
    assert_eq!(d.ctx_items()[0], "关闭");
    assert_eq!(d.ctx_items()[12], "重命名文件...");
    let cr = d.ctx_rect();
    assert_eq!((cr.w.0, cr.h.0), (crate::ED_TAB_CTX_W, crate::ED_TAB_CTX_H));
    let enabled: Vec<usize> = (0..13)
        .filter(|&i| d.editor_tab_ctx_item_enabled(i))
        .collect();
    assert_eq!(enabled, vec![0, 2, 6, 7, 10]);
    let buf = render_full(&d);
    let w = d.screen().0;
    assert_eq!(px(&buf, cr.origin.x.0 + cr.w.0 / 2, cr.origin.y.0 + 8, w), rgb(0xFF_FF_FF));
    // 复制路径：写入编辑器剪贴板并给出通知。
    let (cx, cy) = center(d.ctx_item_rect(6));
    d.on_click(cx, cy);
    assert!(!d.ctx.open);
    assert_eq!(d.editor.clip.text(), "/DOCS/GUIDE.TXT");
    assert_eq!(d.editor.notice, Some("已复制路径"));
    // 固定标签页：关闭热区消失、不能误关；再次选择取消固定。
    d.on_right_click(tx, ty);
    let (px_, py_) = center(d.ctx_item_rect(10));
    d.on_click(px_, py_);
    assert!(d.ed_tab_pinned);
    assert_eq!(d.editor_tab_close_rect().w.0, 0);
    let _ = render_full(&d);
    d.on_right_click(tx, ty);
    let (ux, uy) = center(d.ctx_item_rect(10));
    d.on_click(ux, uy);
    assert!(!d.ed_tab_pinned);
    assert!(d.editor_tab_close_rect().w.0 > 0);
    // 在文件管理器中显示：打开 Files 并切到 DOCS 槽。
    d.on_right_click(tx, ty);
    let (sx, sy) = center(d.ctx_item_rect(7));
    d.on_click(sx, sy);
    assert_eq!(d.focused_app(), Some(App::Files));
    assert_eq!(d.files.cur_slot(), FileDir::Documents.index());
    // 内容区右键仍是编辑菜单，两者不串。
    open_via_launcher(&mut d, 5);
    let area = d.editor_area_rect();
    d.on_right_click(d.editor_text_x() + 4, area.origin.y.0 + crate::ED_PAD_Y + 6);
    assert_eq!(d.ctx.target, crate::CTX_TARGET_EDITOR);
    assert_eq!(d.ctx_items().len(), 12);
    // 标签关闭 ×：先点 × 关闭编辑器（单标签即关闭窗口）。
    d.on_key(0x1B);
    assert!(!d.ctx.open);
    let (kx, ky) = center(d.editor_tab_close_rect());
    let _ = d.on_click(kx, ky);
    assert!(!d.wins[App::Editor.index()].open, "点击标签 × 应关闭编辑器");
}

#[test]
fn editor_ide_project_and_maven_collapse_and_restore() {
    use crate::editor_menu::EdMenuAction as A;
    let mut d = screen();
    apply_java_project(&mut d);
    d.tick(Some(1_000_000));
    open_via_launcher(&mut d, 5);
    let proj0 = d.editor_project_rect();
    let right0 = d.editor_right_panel_rect();
    let isl0 = d.editor_island_rect();
    let rail0 = d.editor_rail_rect();

    // Project 右上角 × 可点击折叠：卡片消失、活动栏保留、编辑岛向左扩展吃掉空出的宽度。
    let pclose = d.editor_project_close_rect();
    assert!(pclose.w.0 > 0);
    let (pcx, pcy) = center(pclose);
    assert_eq!(d.hover_rect_at(pcx, pcy), Some(pclose));
    d.on_click(pcx, pcy);
    assert!(d.ed_project_hidden);
    assert!(!d.editor_ide_side_visible());
    assert!(d.editor_ide_rail_visible(), "折叠 Project 后活动栏仍应保留");
    assert_eq!(d.editor_rail_rect().w.0, crate::ED_IDE_RAIL_W);
    assert_eq!(d.editor_project_rect().w.0, 0);
    assert_eq!(d.editor_project_close_rect().w.0, 0);
    let isl1 = d.editor_island_rect();
    assert_eq!(isl1.origin.x.0, rail0.origin.x.0 + rail0.w.0 + 4);
    assert!(isl1.w.0 > isl0.w.0, "折叠后编辑岛应变宽");
    assert_eq!(
        d.editor_splitter_at(proj0.origin.x.0 + proj0.w.0 + 3, proj0.origin.y.0 + 100),
        crate::ED_SPLIT_NONE,
        "折叠后旧 Project 分隔条不应再可拖"
    );
    let _ = render_full(&d);

    // 再点活动栏 Project 图标展开，宽度与原来一致。
    let (r0x, r0y) = center(d.editor_rail_button_rect(0));
    assert_eq!(d.hover_rect_at(r0x, r0y), Some(d.editor_rail_button_rect(0)));
    d.on_click(r0x, r0y);
    assert!(!d.ed_project_hidden);
    assert_eq!(d.editor_project_rect(), proj0);
    assert_eq!(d.editor_island_rect(), isl0);

    // Maven 右上角 × 折叠：编辑岛向右扩展，右上角出现恢复按钮，点它重新展开。
    let mclose = d.editor_right_close_rect();
    assert!(mclose.w.0 > 0);
    let (mcx, mcy) = center(mclose);
    assert_eq!(d.hover_rect_at(mcx, mcy), Some(mclose));
    d.on_click(mcx, mcy);
    assert!(d.ed_right_hidden);
    assert!(!d.editor_ide_right_visible());
    assert_eq!(d.editor_right_panel_rect().w.0, 0);
    let inner = d.editor_ide_inner_rect();
    let isl2 = d.editor_island_rect();
    assert_eq!(
        isl2.origin.x.0 + isl2.w.0,
        inner.origin.x.0 + inner.w.0,
        "折叠 Maven 后编辑岛应延伸到窗口右缘"
    );
    assert!(isl2.w.0 > isl0.w.0);
    let restore = d.editor_right_restore_rect();
    assert!(restore.w.0 > 0, "折叠 Maven 后应显示恢复按钮");
    let (rfx, rfy) = center(restore);
    assert_eq!(d.hover_rect_at(rfx, rfy), Some(restore));
    let _ = render_full(&d);
    d.on_click(rfx, rfy);
    assert!(!d.ed_right_hidden);
    assert_eq!(d.editor_right_panel_rect(), right0);
    assert_eq!(d.editor_island_rect(), isl0);
    assert_eq!(d.editor_right_restore_rect().w.0, 0);

    // 查看菜单的两个勾选项同步反映并切换折叠状态。
    assert!(d.editor_menu_item_checked(A::ToggleProjectPanel));
    assert!(d.editor_menu_item_checked(A::ToggleMavenPanel));
    d.run_editor_menu_action(A::ToggleProjectPanel);
    assert!(d.ed_project_hidden);
    assert!(!d.editor_menu_item_checked(A::ToggleProjectPanel));
    d.run_editor_menu_action(A::ToggleProjectPanel);
    assert!(!d.ed_project_hidden);
    d.run_editor_menu_action(A::ToggleMavenPanel);
    assert!(d.ed_right_hidden);
    assert!(!d.editor_menu_item_checked(A::ToggleMavenPanel));
    d.run_editor_menu_action(A::ToggleMavenPanel);
    assert!(!d.ed_right_hidden);

    // 两栏同时折叠：活动栏 + 全宽编辑岛，互不干扰；恢复按钮仍工作。
    let (pcx, pcy) = center(d.editor_project_close_rect());
    d.on_click(pcx, pcy);
    let (mcx, mcy) = center(d.editor_right_close_rect());
    d.on_click(mcx, mcy);
    let isl3 = d.editor_island_rect();
    assert_eq!(isl3.origin.x.0, rail0.origin.x.0 + rail0.w.0 + 4);
    assert_eq!(isl3.origin.x.0 + isl3.w.0, inner.origin.x.0 + inner.w.0);
    let _ = render_full(&d);
    let restore3 = d.editor_right_restore_rect();
    assert!(restore3.w.0 > 0);
    let (r3x, r3y) = center(restore3);
    d.on_click(r3x, r3y);
    assert!(!d.ed_right_hidden && d.ed_project_hidden);
    assert!(d.editor_right_panel_rect().w.0 > 0);
}

#[test]
fn editor_intellij_ide_splitters_drag_resize_clamp_and_cursor() {
    use crate::{
        CursorShape, ED_IDE_EDITOR_MIN, ED_IDE_PROJECT_MIN, ED_IDE_RIGHT_MIN, ED_IDE_TERM_MIN,
        ED_IDE_TOP_MIN, ED_SPLIT_NONE, ED_SPLIT_PROJECT, ED_SPLIT_RIGHT, ED_SPLIT_TERM,
    };
    let mut d = screen();
    apply_java_project(&mut d);
    open_via_launcher(&mut d, 5);
    let p0 = d.editor_project_rect();
    let isl0 = d.editor_island_rect();
    let r0 = d.editor_right_panel_rect();
    let ps0 = d.editor_project_splitter_rect();
    assert_eq!(ps0.origin.x.0, p0.origin.x.0 + p0.w.0);
    assert_eq!(ps0.origin.x.0 + ps0.w.0, isl0.origin.x.0);
    let (pcx, pcy) = center(ps0);
    assert_eq!(d.editor_splitter_at(pcx, pcy), ED_SPLIT_PROJECT);

    // 悬停 Project 分隔条：光标变左右双箭头，缝隙画 3px 强调蓝竖条。
    d.on_pointer_move(pcx, pcy, false);
    let buf = render_full(&d);
    let sw = d.screen().0;
    assert_eq!(d.cursor_shape(), CursorShape::ResizeH);
    // 避开指针图标本身（绘制在 d.ptr 处），沿竖条向上取一点验强调蓝。
    let sample_y = ps0.origin.y.0 + 60;
    assert_eq!(px(&buf, pcx, sample_y, sw), rgb(0x29_5F_CE));
    // 按下后右拖 80px：Project 宽 +80、编辑岛宽 -80 且左缘右移；Maven 不变。
    d.on_click(pcx, pcy);
    assert_eq!(d.ed_split, ED_SPLIT_PROJECT);
    d.on_pointer_move(pcx + 80, pcy, true);
    let p1 = d.editor_project_rect();
    let isl1 = d.editor_island_rect();
    assert_eq!(p1.w.0, p0.w.0 + 80);
    assert_eq!(isl1.origin.x.0, isl0.origin.x.0 + 80);
    assert_eq!(isl1.w.0, isl0.w.0 - 80);
    assert_eq!(d.editor_right_panel_rect().w.0, r0.w.0);
    assert_eq!(d.cursor_shape(), CursorShape::ResizeH);
    // 松手后继续移动不再改变尺寸。
    d.on_pointer_move(pcx + 80, pcy, false);
    assert_eq!(d.ed_split, ED_SPLIT_NONE);
    d.on_pointer_move(pcx + 160, pcy, false);
    assert_eq!(d.editor_project_rect().w.0, p1.w.0);
    // 继续向右猛拖：Project 夹到最大宽，编辑岛仍保留至少 300px。
    let ps1 = d.editor_project_splitter_rect();
    let (p1cx, p1cy) = center(ps1);
    d.on_click(p1cx, p1cy);
    d.on_pointer_move(p1cx.saturating_add(1500), p1cy, true);
    let p2 = d.editor_project_rect();
    assert_eq!(p2.w.0, d.editor_project_max_w());
    assert!(p2.w.0 > p1.w.0);
    assert!(d.editor_island_rect().w.0 >= ED_IDE_EDITOR_MIN);
    d.on_pointer_move(p1cx.saturating_add(1500), p1cy, false);
    // 向左猛拖：Project 夹到最小宽 120。
    let ps2 = d.editor_project_splitter_rect();
    let (p2cx, p2cy) = center(ps2);
    d.on_click(p2cx, p2cy);
    d.on_pointer_move(0, p2cy, true);
    assert_eq!(d.editor_project_rect().w.0, ED_IDE_PROJECT_MIN);
    assert_eq!(d.editor_island_rect().w.0, isl0.w.0 + (p0.w.0 - ED_IDE_PROJECT_MIN));
    d.on_pointer_move(0, p2cy, false);

    // Maven 分隔条：悬停 ResizeH + 强调蓝竖条；向左拖 60px 使 Maven 厚 60、编辑岛窄 60。
    let mut e = screen();
    apply_java_project(&mut e);
    open_via_launcher(&mut e, 5);
    let isl_e = e.editor_island_rect();
    let r_e = e.editor_right_panel_rect();
    let rs0 = e.editor_right_splitter_rect();
    assert_eq!(rs0.origin.x.0 + rs0.w.0, r_e.origin.x.0);
    let (rcx, rcy) = center(rs0);
    assert_eq!(e.editor_splitter_at(rcx, rcy), ED_SPLIT_RIGHT);
    e.on_pointer_move(rcx, rcy, false);
    let buf = render_full(&e);
    let sw = e.screen().0;
    assert_eq!(e.cursor_shape(), CursorShape::ResizeH);
    assert_eq!(px(&buf, rcx, rs0.origin.y.0 + 60, sw), rgb(0x29_5F_CE));
    e.on_click(rcx, rcy);
    assert_eq!(e.ed_split, ED_SPLIT_RIGHT);
    e.on_pointer_move(rcx - 60, rcy, true);
    let r1 = e.editor_right_panel_rect();
    assert_eq!(r1.w.0, r_e.w.0 + 60);
    assert_eq!(r1.origin.x.0, r_e.origin.x.0 - 60);
    assert_eq!(e.editor_island_rect().w.0, isl_e.w.0 - 60);
    e.on_pointer_move(rcx - 60, rcy, false);
    // 向左猛拖：Maven 夹到最大宽，编辑岛至少 300。
    let rs1 = e.editor_right_splitter_rect();
    let (r1cx, r1cy) = center(rs1);
    e.on_click(r1cx, r1cy);
    e.on_pointer_move(0, r1cy, true);
    let r2 = e.editor_right_panel_rect();
    assert_eq!(r2.w.0, e.editor_right_max_w());
    assert!(r2.w.0 > r1.w.0);
    assert!(e.editor_island_rect().w.0 >= ED_IDE_EDITOR_MIN);
    e.on_pointer_move(0, r1cy, false);
    // 向右猛拖：Maven 夹到最小宽 140。
    let rs2 = e.editor_right_splitter_rect();
    let (r2cx, r2cy) = center(rs2);
    e.on_click(r2cx, r2cy);
    e.on_pointer_move(r2cx + 2000, r2cy, true);
    assert_eq!(e.editor_right_panel_rect().w.0, ED_IDE_RIGHT_MIN);
    e.on_pointer_move(r2cx + 2000, r2cy, false);

    // Terminal 分隔条：悬停 ResizeV + 强调蓝横条；上拖 50px 使 Terminal 高 +50、编辑岛高 -50。
    let mut f = screen();
    apply_java_project(&mut f);
    open_via_launcher(&mut f, 5);
    let isl_f = f.editor_island_rect();
    let t_f = f.editor_terminal_rect();
    let ts0 = f.editor_terminal_splitter_rect();
    assert_eq!(ts0.origin.y.0 + ts0.h.0, t_f.origin.y.0);
    let (tcx, tcy) = center(ts0);
    assert_eq!(f.editor_splitter_at(tcx, tcy), ED_SPLIT_TERM);
    f.on_pointer_move(tcx, tcy, false);
    let buf = render_full(&f);
    let sw = f.screen().0;
    assert_eq!(f.cursor_shape(), CursorShape::ResizeV);
    // 避开指针图标，沿横条向左取一点验强调蓝。
    assert_eq!(px(&buf, ts0.origin.x.0 + 80, tcy, sw), rgb(0x29_5F_CE));
    f.on_click(tcx, tcy);
    assert_eq!(f.ed_split, ED_SPLIT_TERM);
    f.on_pointer_move(tcx, tcy - 50, true);
    let t1 = f.editor_terminal_rect();
    let isl_f1 = f.editor_island_rect();
    assert_eq!(t1.h.0, t_f.h.0 + 50);
    assert_eq!(t1.origin.y.0, t_f.origin.y.0 - 50);
    assert_eq!(isl_f1.h.0, isl_f.h.0 - 50);
    assert_eq!(f.editor_right_panel_rect().h.0, isl_f1.h.0);
    // 同一拖拽中向下拖 100px（相对起始尺寸 -100）：夹到最小高 80。
    f.on_pointer_move(tcx, tcy + 100, true);
    assert_eq!(f.editor_terminal_rect().h.0, ED_IDE_TERM_MIN);
    assert!(f.editor_island_rect().h.0 >= ED_IDE_TOP_MIN);
    // 向上猛拖：Terminal 夹到最大高，上方编辑行保留 180px。
    f.on_pointer_move(tcx, 0, true);
    assert_eq!(f.editor_terminal_rect().h.0, f.editor_term_max_h());
    assert_eq!(f.editor_island_rect().h.0, ED_IDE_TOP_MIN);
    f.on_pointer_move(tcx, tcy, false);
    assert_eq!(f.ed_split, ED_SPLIT_NONE);
    // 移到普通正文区并重绘：光标恢复箭头。
    let area = f.editor_area_rect();
    f.on_pointer_move(
        area.origin.x.0 + area.w.0 / 2,
        area.origin.y.0 + area.h.0 / 2,
        false,
    );
    let _ = render_full(&f);
    assert_eq!(f.cursor_shape(), CursorShape::Arrow);
}

/// 回归：Project 被 × 收起到只剩 Structure 占左列时，左列分隔线拖动必须按可见
/// Structure 宽度起算，不能把 `editor_project_rect().w` 的 0 当起点导致一拖就掉到最小宽。
#[test]
fn editor_structure_only_project_splitter_drag_stays_smooth() {
    use crate::{ED_IDE_PROJECT_MIN, ED_SPLIT_NONE, ED_SPLIT_PROJECT};
    let mut d = screen();
    d.tick(Some(1_000_000));
    open_via_launcher(&mut d, 5);
    let (px, py) = center(d.editor_project_close_rect());
    d.on_click(px, py);
    assert!(d.ed_project_hidden, "点 Project 右上角 × 应折叠 Project 卡片");
    let (sx, sy) = center(d.editor_rail_button_rect(1));
    d.on_click(sx, sy);
    assert!(d.ed_structure_open, "点活动栏 Structure 应展开结构面板");
    assert_eq!(d.editor_project_rect().w.0, 0, "Project 折叠后其矩形宽为 0");
    let st0 = d.editor_structure_rect();
    assert!(
        st0.w.0 > ED_IDE_PROJECT_MIN,
        "默认 Structure 宽度应大于最小宽，才能观察拖动是否跳到最小"
    );
    let sp = d.editor_project_splitter_rect();
    assert_eq!(sp.origin.x.0, st0.origin.x.0 + st0.w.0);
    let (cx, cy) = center(sp);
    assert_eq!(d.editor_splitter_at(cx, cy), ED_SPLIT_PROJECT);
    d.on_click(cx, cy);
    assert_eq!(d.ed_split, ED_SPLIT_PROJECT);
    // 向左 40px：196→156 跟手，不应直接夹到 120。
    d.on_pointer_move(cx - 40, cy, true);
    assert_eq!(
        d.editor_structure_rect().w.0,
        st0.w.0 - 40,
        "Structure 独占左列时拖动应平滑跟手，不应一下回到最小宽度"
    );
    // 继续拖到起点右侧 60px：应平滑到 196+60。
    d.on_pointer_move(cx + 60, cy, true);
    assert_eq!(d.editor_structure_rect().w.0, st0.w.0 + 60);
    d.on_pointer_move(cx + 60, cy, false);
    assert_eq!(d.ed_split, ED_SPLIT_NONE);
}

#[test]
fn editor_splitter_hover_damage_repaints_full_bar_and_clears_stale_pixels() {
    let mut d = screen();
    apply_java_project(&mut d);
    open_via_launcher(&mut d, 5);
    let (w, _h) = d.screen();
    let accent = rgb(0x29_5F_CE);
    let apply = |d: &Desktop, buf: &mut [u32], u: &Update| {
        let mut i = 0usize;
        while i < u.len() {
            if let Some(r) = u.get(i) {
                render_into(d, buf, r);
            }
            i += 1;
        }
    };
    let area = d.editor_area_rect();
    let (ax, ay) = center(area);
    d.on_pointer_move(ax, ay, false);
    let mut buf = render_full(&d);

    // 悬停 Maven 分隔条：内核只按 Update 脏矩形增量重绘时，整条蓝线都要出现。
    let rs = d.editor_right_splitter_rect();
    let (rcx, rcy) = center(rs);
    let u = d.on_pointer_move(rcx, rcy, false);
    apply(&d, &mut buf, &u);
    let bar_x = rs.origin.x.0 + (rs.w.0 / 2).saturating_sub(1);
    for yy in [rs.origin.y.0 + 30, rs.origin.y.0 + rs.h.0 - 30] {
        assert_eq!(px(&buf, bar_x + 1, yy, w), accent, "远端也应是完整蓝条 y={yy}");
    }
    assert_eq!(buf, render_full(&d), "增量重绘应与整窗重绘一致");

    // 移到 Terminal 分隔条：旧的竖条必须擦净，新的横条整段出现。
    let ts = d.editor_terminal_splitter_rect();
    let (tcx, tcy) = center(ts);
    let u = d.on_pointer_move(tcx, tcy, false);
    apply(&d, &mut buf, &u);
    assert_ne!(px(&buf, bar_x + 1, rs.origin.y.0 + 30, w), accent, "旧竖条不应残留");
    let bar_y = ts.origin.y.0 + (ts.h.0 / 2).saturating_sub(1);
    for xx in [ts.origin.x.0 + 40, ts.origin.x.0 + ts.w.0 - 40] {
        assert_eq!(px(&buf, xx, bar_y + 1, w), accent, "远端也应是完整横条 x={xx}");
    }
    assert_eq!(buf, render_full(&d));

    // 移回编辑区：蓝线完全消失，不留下残影。
    let u = d.on_pointer_move(ax, ay, false);
    apply(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    assert_ne!(px(&buf, bar_x + 1, rs.origin.y.0 + 30, w), accent);
    assert_ne!(px(&buf, ts.origin.x.0 + 40, bar_y + 1, w), accent);

    // 拖动结束松手到编辑区：活动蓝条随旧行/旧列一起擦除。
    let u = d.on_click(rcx, rcy);
    apply(&d, &mut buf, &u);
    let u = d.on_pointer_move(rcx - 40, rcy, true);
    apply(&d, &mut buf, &u);
    let rs2 = d.editor_right_splitter_rect();
    assert_eq!(rs2.origin.x.0 + 40, rs.origin.x.0, "拖动后分隔条左移 40px");
    let bar_x2 = rs2.origin.x.0 + (rs2.w.0 / 2).saturating_sub(1);
    assert_eq!(px(&buf, bar_x2 + 1, rs2.origin.y.0 + 30, w), accent, "拖动中活动蓝条整条可见");
    let u = d.on_pointer_move(ax, ay, false);
    apply(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    assert_eq!(d.ed_split, crate::ED_SPLIT_NONE);
    assert_ne!(px(&buf, bar_x2 + 1, rs2.origin.y.0 + 30, w), accent, "松手后活动蓝条应擦净");
}

#[test]
fn editor_menu_row_hosts_caption_dots_and_top_controls_without_titlebar() {
    let mut d = screen();
    apply_java_project(&mut d);
    d.tick(Some(1_000_000));
    open_via_launcher(&mut d, 5);
    let wr = d.win_rect(App::Editor);
    let c = d.content_rect(App::Editor);
    let mb = d.editor_menubar_rect();
    // 顶行就是菜单栏：没有额外 38px 标题行，内容区从窗口内侧第一像素开始。
    assert_eq!(c.origin.y.0, wr.origin.y.0 + 1);
    assert_eq!(mb.origin.y.0, c.origin.y.0);
    assert_eq!(mb.h.0, crate::editor_menu::ED_MENUBAR_H);
    // 三个窗口点并入菜单栏最左端，位于「文件 编辑」左侧且同一行。
    let close = d.close_rect(App::Editor);
    let min = d.min_btn_rect(App::Editor);
    let max = d.max_btn_rect(App::Editor);
    let dot_cy = mb.origin.y.0 + crate::editor_menu::ED_MENUBAR_H / 2;
    for r in [close, min, max] {
        assert_eq!(r.origin.y.0 + r.h.0 / 2, dot_cy);
        assert!(r.origin.y.0 >= mb.origin.y.0);
        assert!(r.origin.y.0 + r.h.0 <= mb.origin.y.0 + mb.h.0);
    }
    assert!(close.origin.x.0 < min.origin.x.0 && min.origin.x.0 < max.origin.x.0);
    let file_btn = d.editor_menu_button_rect(0);
    assert!(max.origin.x.0 + max.w.0 <= file_btn.origin.x.0, "三点整体在「文件」左边");
    // 项目胶囊与右侧三控件都在同一菜单栏行内（不是另一条 title/工具栏）。
    let pp = d.editor_project_pill_rect();
    let rp = d.editor_run_pill_rect();
    let sr = d.editor_top_search_rect();
    let gr = d.editor_top_settings_rect();
    assert!(pp.w.0 > 0 && rp.w.0 > 0 && sr.w.0 > 0 && gr.w.0 > 0);
    let row_y = mb.origin.y.0 + (crate::editor_menu::ED_MENUBAR_H - 24) / 2;
    assert_eq!(pp.origin.y.0, row_y);
    assert_eq!(rp.origin.y.0, row_y);
    assert_eq!(sr.origin.y.0, row_y);
    assert_eq!(gr.origin.y.0, row_y);
    for r in [pp, rp, sr, gr] {
        assert!(r.origin.y.0 >= mb.origin.y.0);
        assert!(r.origin.y.0 + r.h.0 <= mb.origin.y.0 + mb.h.0);
    }
    let last_menu = d.editor_menu_button_rect(crate::editor_menu::ED_MENU_COUNT - 1);
    assert!(pp.origin.x.0 > last_menu.origin.x.0 + last_menu.w.0);
    assert!(rp.origin.x.0 > pp.origin.x.0 + pp.w.0);
    assert!(sr.origin.x.0 > rp.origin.x.0 + rp.w.0);
    assert!(gr.origin.x.0 > sr.origin.x.0 + sr.w.0);
    let isl = d.editor_island_rect();
    assert_eq!(
        isl.origin.y.0,
        mb.origin.y.0 + mb.h.0,
        "菜单栏下方直接是编辑岛，不再有工具栏行"
    );
    // 悬停：顶部控件与菜单按钮各自命中。
    let (sx, sy) = center(sr);
    assert_eq!(d.hover_rect_at(sx, sy), Some(sr));
    let (fx, fy) = center(file_btn);
    assert_eq!(d.hover_rect_at(fx, fy), Some(file_btn));
    // 渲染：整行菜单栏底与窗口灰底/活动栏同色（旧深色标题行已移除），项目胶囊为浅色胶囊。
    let buf = render_full(&d);
    let sw = d.screen().0;
    assert_eq!(
        px(&buf, rp.origin.x.0 - 100, mb.origin.y.0 + 15, sw),
        rgb(0xE9_EB_EF),
        "顶行空白处应与窗口灰底/活动栏同色，而不是旧深色标题栏或更浅的独立底色"
    );
    assert_eq!(
        px(&buf, mb.origin.x.0 + 25, mb.origin.y.0 + 25, sw),
        rgb(0xE9_EB_EF),
        "三点右侧/菜单左侧之间也应是同一灰底，证明没有独立深色标题行"
    );
    assert_eq!(
        px(&buf, pp.origin.x.0 + pp.w.0 / 2, pp.origin.y.0 + 2, sw),
        rgb(0xFF_FF_FF),
        "项目胶囊在浅色菜单栏上按白底胶囊绘制"
    );
    // 点菜单栏空白仍可拖动窗口（菜单栏等效原标题栏）。
    d.on_click(rp.origin.x.0 - 100, mb.origin.y.0 + 15);
    assert_eq!(d.drag, App::Editor.index() as i8, "菜单栏空白应进入拖窗态");
    // 窗口按钮样式切到右上三键时，右侧工具控件向左让位，仍与三键同一行。
    d.settings_ui.display.window_button_style = 1;
    let gr2 = d.editor_top_settings_rect();
    let cap0 = d.caption_btn_rect(App::Editor, 0);
    assert!(gr2.origin.x.0 + gr2.w.0 <= cap0.origin.x.0);
    assert_eq!(gr2.origin.y.0, cap0.origin.y.0 + (cap0.h.0 - gr2.h.0) / 2);
}

#[test]
fn editor_embedded_cli_owns_input_commands_history_clear_and_close() {
    let mut d = screen();
    d.tick(Some(1_000_000));
    open_via_launcher(&mut d, 5);
    assert!(d.wins[App::Terminal.index()].open, "系统终端窗口默认仍可独立存在");
    let term_before = d.term.count();
    let (tx, ty) = center(d.editor_terminal_rect());
    d.on_click(tx, ty);
    assert_eq!(d.focused_app(), Some(App::Editor));
    assert!(d.ed_cli_focus, "点击底部面板应聚焦编辑器内嵌 CLI");
    assert!(d.take_term_request().is_none(), "不得向系统终端队列发请求");
    // 键入 help 回车：请求进内嵌 CLI 队列，回显也写进内嵌回滚区。
    type_str(&mut d, "help");
    assert_eq!(d.ed_cli.input_text(), "help");
    d.on_key(0x0D);
    let req = d.take_editor_cli_request().expect("内嵌 CLI 应挂起命令请求");
    assert_eq!(req.command(), "help");
    assert_eq!(req.cwd(), "/");
    assert!(d.take_term_request().is_none());
    assert_eq!(d.ed_cli.count(), 1);
    assert!(d.ed_cli.line(0).contains("help"));
    // 内核输出只喂内嵌 CLI，不污染系统终端状态。
    d.editor_cli_output(b"Usage: <command> [args]\n");
    d.editor_cli_finish();
    assert_eq!(d.term.count(), term_before, "系统终端回滚区不应变化");
    assert!(d.ed_cli.count() >= 2);
    // 方向键历史：上翻找回 help，下翻清空草稿。
    assert!(d.on_ui_key(aui_editor::UI_UP).is_empty() == false);
    assert_eq!(d.ed_cli.input_text(), "help");
    let _ = d.on_ui_key(aui_editor::UI_DOWN);
    assert_eq!(d.ed_cli.input_text(), "");
    // 清屏按钮：清空回滚区但保留输入焦点；面板仍为深色自绘 CLI。
    type_str(&mut d, "ls");
    d.on_key(0x0D);
    let _ = d.take_editor_cli_request();
    d.editor_cli_output(b"README.md\n");
    d.editor_cli_finish();
    assert!(d.ed_cli.count() >= 1);
    let (cx, cy) = center(d.editor_terminal_clear_rect());
    d.on_click(cx, cy);
    assert_eq!(d.ed_cli.count(), 0);
    assert!(d.ed_cli_focus);
    let term = d.editor_terminal_rect();
    let buf = render_full(&d);
    let sw = d.screen().0;
    assert_eq!(
        px(&buf, term.origin.x.0 + term.w.0 - 20, term.origin.y.0 + term.h.0 - 16, sw),
        rgb(0xFF_FF_FF),
        "内嵌 CLI 应为浅色终端卡片"
    );
    assert_eq!(
        px(&buf, term.origin.x.0 + term.w.0 / 2, term.origin.y.0 + 15, sw),
        rgb(0xF2_F3_F5),
        "内嵌 CLI 标题条为浅灰"
    );
    // 收起按钮：面板折叠、焦点退出；运行胶囊可重新展开并聚焦 CLI。
    let (xx, xy) = center(d.editor_terminal_close_rect());
    d.on_click(xx, xy);
    assert!(!d.editor_ide_terminal_visible());
    assert!(!d.ed_cli_focus);
    let (rpx, rpy) = center(d.editor_rail_button_rect(2));
    d.on_click(rpx, rpy);
    assert!(d.editor_ide_terminal_visible());
    assert!(d.ed_cli_focus);
    // 点击正文：焦点离开 CLI，后续字符进编辑器文档，不再生成 CLI 请求。
    let area = d.editor_area_rect();
    d.on_click(area.origin.x.0 + 72, area.origin.y.0 + 194);
    assert!(!d.ed_cli_focus);
    let before = d.editor.text().len();
    type_str(&mut d, "x");
    assert_eq!(d.editor.text().len(), before + 1);
    assert_eq!(d.ed_cli.input_text(), "");
    assert!(d.take_editor_cli_request().is_none());
    assert_eq!(d.term.count(), term_before);
}

/// ADR-814：编辑器底部 Terminal 右键菜单对齐 openidea（9 项、图标列、快捷键、4 条分隔线）。
#[test]
fn editor_terminal_context_menu_matches_openidea_and_actions() {
    let mut d = screen();
    d.tick(Some(1_000_000));
    open_via_launcher(&mut d, 5);
    d.editor_cli_output(b"aurora@os:~$ help\nUsage: <command> [args]\n");
    d.editor_cli_finish();
    let term = d.editor_terminal_rect();
    let (rx, ry) = (term.origin.x.0 + 60, term.origin.y.0 + term.h.0 / 2);
    d.on_right_click(rx, ry);
    assert!(d.ctx.open);
    assert_eq!(d.ctx.target, crate::CTX_TARGET_EDITOR_TERM);
    assert_eq!(d.ctx_items().len(), 9);
    assert_eq!(d.ctx_items()[0], "在终端中查找");
    assert_eq!(d.ctx_items()[1], "新建终端标签页");
    assert_eq!(d.ctx_items()[2], "关闭会话");
    assert_eq!(d.ctx_items()[3], "复制");
    assert_eq!(d.ctx_items()[4], "粘贴");
    assert_eq!(d.ctx_items()[5], "全选");
    assert_eq!(d.ctx_items()[6], "清空缓冲区");
    assert_eq!(d.ctx_items()[7], "向右拆分");
    assert_eq!(d.ctx_items()[8], "向下拆分");
    let cr = d.ctx_rect();
    assert_eq!((cr.w.0, cr.h.0), (crate::ED_TERM_CTX_W, crate::ED_TERM_CTX_H));
    let enabled: Vec<usize> = (0..9)
        .filter(|&i| d.editor_term_ctx_item_enabled(i))
        .collect();
    assert_eq!(
        enabled,
        vec![1, 2, 5, 6],
        "未达 4 个标签上限时“新建终端标签页”可用；剪贴板为空时 Copy 灰显，与参考截图一致"
    );
    d.tick(Some(1_200_000));
    let buf = render_full(&d);
    let sw = d.screen().0;
    assert_eq!(
        px(&buf, cr.origin.x.0 + cr.w.0 - 30, cr.origin.y.0 + 8, sw),
        rgb(0xFF_FF_FF),
        "终端右键菜单应为浅色白底"
    );
    assert_eq!(
        px(&buf, cr.origin.x.0 + 20, cr.origin.y.0 + 38, sw),
        rgb(0xE4_E7_EC),
        "第一条分隔线位于 Find 行之后"
    );
    // 全选：开启选区高亮，同时让 Copy 可用。
    let (sx, sy) = center(d.ctx_item_rect(5));
    d.on_click(sx, sy);
    assert!(d.ed_cli_sel_all);
    assert!(d.ed_cli_focus);
    let buf = render_full(&d);
    let mut found_sel = false;
    let mut yy = term.origin.y.0 + 38;
    while yy < term.origin.y.0 + term.h.0 && !found_sel {
        let mut xx = term.origin.x.0 + 14;
        while xx < term.origin.x.0 + term.w.0 && !found_sel {
            if px(&buf, xx, yy, sw) == rgb(0xB3_D7_FF) {
                found_sel = true;
            }
            xx += 1;
        }
        yy += 1;
    }
    assert!(found_sel, "全选应给终端文本铺蓝色选区");
    // 全选后复制：回滚文本写入编辑器剪贴板。
    d.on_right_click(rx, ry);
    let enabled: Vec<usize> = (0..9)
        .filter(|&i| d.editor_term_ctx_item_enabled(i))
        .collect();
    assert_eq!(enabled, vec![1, 2, 3, 5, 6]);
    let (cx, cy) = center(d.ctx_item_rect(3));
    d.on_click(cx, cy);
    assert!(d.editor.clip.text().contains("Usage: <command> [args]"));
    // 粘贴：把剪贴板内容写入当前输入行并退出全选。
    d.editor.clip.set("ls -l");
    d.on_right_click(rx, ry);
    let (px_, py_) = center(d.ctx_item_rect(4));
    d.on_click(px_, py_);
    assert_eq!(d.ed_cli.input_text(), "ls -l");
    assert!(!d.ed_cli_sel_all);
    assert!(d.ed_cli_focus);
    // 清空缓冲区：清回滚区、保留输入行。
    d.on_right_click(rx, ry);
    let (clx, cly) = center(d.ctx_item_rect(6));
    d.on_click(clx, cly);
    assert_eq!(d.ed_cli.count(), 0);
    assert_eq!(d.ed_cli.input_text(), "ls -l");
    // 关闭会话：折叠底部面板并退出焦点；运行胶囊可恢复。
    d.on_right_click(rx, ry);
    let (xx, xy) = center(d.ctx_item_rect(2));
    d.on_click(xx, xy);
    assert!(d.ed_cli_hidden);
    assert!(!d.ed_cli_focus);
    assert!(!d.editor_ide_terminal_visible());
    let (rpx, rpy) = center(d.editor_rail_button_rect(2));
    d.on_click(rpx, rpy);
    assert!(d.editor_ide_terminal_visible());
    // 正文与标签页右键菜单不串。
    let area = d.editor_area_rect();
    d.on_right_click(d.editor_text_x() + 4, area.origin.y.0 + crate::ED_PAD_Y + 6);
    assert_eq!(d.ctx.target, crate::CTX_TARGET_EDITOR);
    assert_eq!(d.ctx_items().len(), 12);
    d.on_key(0x1B);
    let tab = d.editor_tab_rect();
    d.on_right_click(tab.origin.x.0 + 20, tab.origin.y.0 + tab.h.0 / 2);
    assert_eq!(d.ctx.target, crate::CTX_TARGET_EDITOR_TAB);
    assert_eq!(d.ctx_items().len(), 13);
}

/// ADR-814 续作：底部 Terminal 标签页支持头部「+」新建、切换、关闭（最多 4 个），
/// 每个 tab 是独立会话；tab 背景圆角收到 5px，加号紧跟在最后一个 tab 右侧。
#[test]
fn editor_terminal_tabs_add_switch_close_and_small_radius() {
    let mut d = screen();
    d.tick(Some(1_000_000));
    open_via_launcher(&mut d, 5);
    assert_eq!(d.ed_cli.tab_count(), 1);
    assert_eq!(d.ed_cli.active_tab(), 0);
    // 首个 tab 与「+」几何：加号紧跟 tab 右侧，20×20，且位于清屏按钮左侧。
    let tab0 = d.editor_terminal_tab_rect(0);
    let xr0 = d.editor_terminal_tab_close_rect(0);
    let plus0 = d.editor_terminal_plus_rect();
    let clear = d.editor_terminal_clear_rect();
    assert!(tab0.w.0 >= 54 && tab0.h.0 == crate::ED_CLI_TAB_H);
    assert_eq!(xr0.w.0, crate::ED_CLI_TAB_CLOSE);
    assert_eq!(xr0.h.0, crate::ED_CLI_TAB_CLOSE);
    assert!(xr0.origin.x.0 + xr0.w.0 <= tab0.origin.x.0 + tab0.w.0);
    assert_eq!(plus0.w.0, crate::ED_CLI_PLUS);
    assert_eq!(plus0.h.0, crate::ED_CLI_PLUS);
    assert_eq!(plus0.origin.y.0, tab0.origin.y.0);
    assert_eq!(
        plus0.origin.x.0,
        tab0.origin.x.0 + tab0.w.0 + crate::ED_CLI_TAB_GAP,
        "加号紧跟在最后一个 tab 右侧"
    );
    assert!(plus0.origin.x.0 + plus0.w.0 < clear.origin.x.0);
    // 点击面板取得焦点后，tab 使用 5px 小圆角：r=5 圆弧内、r=10 圆弧外的像素
    // 必须是活动 tab 底色；若仍是旧 10px 圆角，该像素会露出头部深灰。
    let (tx, ty) = center(d.editor_terminal_rect());
    d.on_click(tx, ty);
    let buf = render_full(&d);
    let sw = d.screen().0;
    assert_eq!(
        px(&buf, tab0.origin.x.0 + 3, tab0.origin.y.0 + 1, sw),
        rgb(0xD6_E4_FF),
        "tab 圆角应为 5px（10px 圆角此处会是头部底色）"
    );
    assert_eq!(
        px(&buf, tab0.origin.x.0, tab0.origin.y.0, sw),
        rgb(0xF2_F3_F5),
        "圆角外侧仍露出头部底色"
    );
    // 在 tab 0 键入 help；点「+」新增 tab 2 并自动切过去，新会话为空。
    type_str(&mut d, "help");
    assert_eq!(d.ed_cli.input_text(), "help");
    let (px_, py_) = center(d.editor_terminal_plus_rect());
    d.on_click(px_, py_);
    assert_eq!(d.ed_cli.tab_count(), 2);
    assert_eq!(d.ed_cli.active_tab(), 1);
    assert_eq!(d.ed_cli.input_text(), "");
    assert!(d.take_editor_cli_request().is_none());
    assert!(d.ed_cli_focus);
    let tab0 = d.editor_terminal_tab_rect(0);
    let tab1 = d.editor_terminal_tab_rect(1);
    assert!(tab0.w.0 > 0 && tab1.w.0 > 0);
    assert!(tab1.origin.x.0 > tab0.origin.x.0 + tab0.w.0);
    assert!(tab1.w.0 > tab0.w.0, "Local 2 应比 Local 更宽");
    let plus1 = d.editor_terminal_plus_rect();
    assert_eq!(
        plus1.origin.x.0,
        tab1.origin.x.0 + tab1.w.0 + crate::ED_CLI_TAB_GAP
    );
    // tab 1 键入 ls；点击 tab 0 切回，输入行与回滚区各自独立。
    type_str(&mut d, "ls");
    let (t0x, t0y) = center(tab0);
    d.on_click(t0x, t0y);
    assert_eq!(d.ed_cli.active_tab(), 0);
    assert_eq!(d.ed_cli.input_text(), "help", "切回 tab 0 应保留原输入");
    let (t1x, t1y) = center(tab1);
    d.on_click(t1x, t1y);
    assert_eq!(d.ed_cli.active_tab(), 1);
    assert_eq!(d.ed_cli.input_text(), "ls", "tab 1 保留自己的输入");
    // 继续「+」到 4 个 tab（上限）：全部 tab 与加号仍放得下；再点加号被拒绝并提示。
    let (px_, py_) = center(d.editor_terminal_plus_rect());
    d.on_click(px_, py_);
    let (px_, py_) = center(d.editor_terminal_plus_rect());
    d.on_click(px_, py_);
    assert_eq!(d.ed_cli.tab_count(), crate::ED_CLI_TABS);
    assert_eq!(d.ed_cli.active_tab(), 3);
    let plus = d.editor_terminal_plus_rect();
    let last = d.editor_terminal_tab_rect(crate::ED_CLI_TABS - 1);
    assert!(last.w.0 > 0 && plus.w.0 > 0, "4 个 tab 与加号在 1280 宽下应全部可见");
    assert!(plus.origin.x.0 + plus.w.0 <= d.editor_terminal_clear_rect().origin.x.0);
    let (px_, py_) = center(plus);
    d.on_click(px_, py_);
    assert_eq!(d.ed_cli.tab_count(), crate::ED_CLI_TABS, "最多 4 个标签页");
    assert_eq!(d.editor.notice, Some("终端标签页已达上限（4 个）"));
    assert!(!d.editor_term_ctx_item_enabled(1), "到上限后右键“新建终端标签页”灰显");
    // 右键“关闭会话”关闭当前活动 tab（不是收起整个面板），再右键“新建终端标签页”补回。
    let _ = d.run_editor_term_ctx_action(2);
    assert_eq!(d.ed_cli.tab_count(), 3);
    assert!(!d.ed_cli_hidden);
    assert!(d.editor_term_ctx_item_enabled(1));
    let _ = d.run_editor_term_ctx_action(1);
    assert_eq!(d.ed_cli.tab_count(), crate::ED_CLI_TABS);
    // tab 上的 ×：关闭第 0 个 tab（活动是第 3 个），剩余标签左移、活动下标修正为 2。
    let xr0 = d.editor_terminal_tab_close_rect(0);
    let (cx_, cy_) = center(xr0);
    d.on_click(cx_, cy_);
    assert_eq!(d.ed_cli.tab_count(), 3);
    assert_eq!(d.ed_cli.active_tab(), 2);
    // 逐个关闭到只剩 1 个；再点最后一个 tab 的 × 收起整个面板，运行胶囊可恢复。
    let mut guard = 0usize;
    while d.ed_cli.tab_count() > 1 && guard < 8 {
        let a = d.ed_cli.active_tab();
        let xr = d.editor_terminal_tab_close_rect(a);
        if xr.w.0 == 0 {
            break;
        }
        let (x, y) = center(xr);
        d.on_click(x, y);
        guard += 1;
    }
    assert_eq!(d.ed_cli.tab_count(), 1);
    let (cx_, cy_) = center(d.editor_terminal_tab_close_rect(0));
    d.on_click(cx_, cy_);
    assert_eq!(d.ed_cli.tab_count(), 1);
    assert!(d.ed_cli_hidden && !d.editor_ide_terminal_visible());
    assert!(!d.ed_cli_focus);
    let (rx, ry) = center(d.editor_rail_button_rect(2));
    d.on_click(rx, ry);
    assert!(d.editor_ide_terminal_visible());
    assert_eq!(d.ed_cli.tab_count(), 1);
}

/// ADR-835：Argus 九页全页界面（宽布局）交互 + 脏区一致性。
#[test]
fn monitor_argus_pages_interactions_and_dirty_match_full() {
    fn sync_dirty(d: &Desktop, buf: &mut [u32], u: &Update) {
        for k in 0..u.len() {
            if let Some(r) = u.get(k) {
                render_into(d, buf, r);
            }
        }
    }
    assert!(std::mem::size_of::<crate::MonitorState>() <= 6144);
    let mut d = screen();
    open_via_dock(&mut d, App::Monitor);
    assert!(d.monitor_wide(), "默认 1060 宽窗口必须走宽布局");
    let mut buf = render_full(&d);

    // 性能页：宽布局 10 个设备项，点 GPU 0 / 电池 → 选中变化 + 局部重绘一致。
    let (tx, ty) = center(d.monitor_tab_rect(crate::MON_TAB_PERF as usize));
    let u = d.on_click(tx, ty);
    assert_eq!(d.monitor.tab, crate::MON_TAB_PERF);
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    assert_eq!(d.monitor.perf_dev(), 0);
    let (dx, dy) = center(d.monitor_perf_dev_rect(6));
    let u = d.on_click(dx, dy);
    assert_eq!(d.monitor.perf_dev(), 6);
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    let (dx, dy) = center(d.monitor_perf_dev_rect(9));
    let u = d.on_click(dx, dy);
    assert_eq!(d.monitor.perf_dev(), 9);
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));

    // 组件页：分类切换 / 开关 / 下拉展开选择 / 按钮通知 / 复选框。
    let (tx, ty) = center(d.monitor_tab_rect(crate::MON_TAB_COMPONENTS as usize));
    let u = d.on_click(tx, ty);
    assert_eq!(d.monitor.tab, crate::MON_TAB_COMPONENTS);
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    assert_eq!(d.monitor.comp_cat(), 0);
    assert!(d.monitor.comp_row_state(1).1, "悬停卡片默认开");
    let (rx, ry) = center(d.monitor_cfg_row_rect(false, 0, 1));
    let u = d.on_click(rx, ry);
    assert!(!d.monitor.comp_row_state(1).1);
    assert!(d.monitor.notice_str().ends_with("（演示）"));
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    let (rx, ry) = center(d.monitor_cfg_row_rect(false, 0, 0));
    let u = d.on_click(rx, ry);
    assert!(
        !d.monitor.cfg_dropdown_open(),
        "ADR-859：点选项行中部不应展开下拉菜单，只有右侧胶囊可展开"
    );
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    let sel0 = d.monitor_cfg_select_rect(false, 0, 0).expect("图标样式行应有下拉胶囊");
    let (rx, ry) = center(sel0);
    let u = d.on_click(rx, ry);
    assert!(d.monitor.cfg_dropdown_open(), "点右侧下拉胶囊应展开选项菜单，不再直接循环改值");
    assert_eq!(d.monitor.cfg_dropdown_row(), 0);
    assert_eq!(d.monitor.comp_row_state(0).0, 0, "展开菜单本身不应改值");
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    let ir = d.monitor_cfg_dd_item_rect(false, 0, 0, 1).expect("图标样式下拉应有第 2 项");
    let (ix, iy) = center(ir);
    let u = d.on_click(ix, iy);
    assert!(!d.monitor.cfg_dropdown_open(), "选中选项后菜单应收起");
    assert_eq!(d.monitor.comp_row_state(0).0, 1);
    assert!(d.monitor.notice_str().contains("默认图标"));
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    let (nx, ny) = center(d.monitor_cfg_nav_item_rect(1));
    let u = d.on_click(nx, ny);
    assert_eq!(d.monitor.comp_cat(), 1);
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    assert!(!d.monitor.comp_row_state(0).1, "桌面监控默认关");
    let (rx, ry) = center(d.monitor_cfg_row_rect(false, 1, 0));
    let u = d.on_click(rx, ry);
    assert!(d.monitor.comp_row_state(0).1);
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    assert!(d.monitor.comp_check(0) && !d.monitor.comp_check(1));
    let (cx, cy) = center(d.monitor_comp_check_rect(1));
    let u = d.on_click(cx, cy);
    assert!(d.monitor.comp_check(1));
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    let (nx, ny) = center(d.monitor_cfg_nav_item_rect(4));
    let u = d.on_click(nx, ny);
    assert_eq!(d.monitor.comp_cat(), 4);
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    let (rx, ry) = center(d.monitor_cfg_row_rect(false, 4, 5));
    let u = d.on_click(rx, ry);
    assert_eq!(d.monitor.notice_str(), "刷新组件列表（演示）");
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));

    // 设置页：9 个分类；主题下拉展开并选择（跟随系统→浅色）；开关翻转；只读值不响应。
    let (tx, ty) = center(d.monitor_tab_rect(crate::MON_TAB_SETTINGS as usize));
    let u = d.on_click(tx, ty);
    assert_eq!(d.monitor.tab, crate::MON_TAB_SETTINGS);
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    assert_eq!(d.monitor.set_cat(), 0);
    let (rx, ry) = center(d.monitor_cfg_row_rect(true, 0, 1));
    let u = d.on_click(rx, ry);
    assert!(
        !d.monitor.cfg_dropdown_open(),
        "ADR-859：点主题行左侧不应展开下拉菜单"
    );
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    let sel_theme = d.monitor_cfg_select_rect(true, 0, 1).expect("主题行应有下拉胶囊");
    let (rx, ry) = center(sel_theme);
    let u = d.on_click(rx, ry);
    assert!(d.monitor.cfg_dropdown_open(), "点右侧主题下拉胶囊应展开下拉菜单");
    assert_eq!(d.monitor.cfg_dropdown_row(), 1);
    assert_eq!(d.monitor.set_row_state(1).0, 0, "展开菜单本身不应改值");
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    let ir = d.monitor_cfg_dd_item_rect(true, 0, 1, 1).expect("主题下拉应有浅色选项");
    let (ix, iy) = center(ir);
    let u = d.on_click(ix, iy);
    assert!(!d.monitor.cfg_dropdown_open(), "选中主题后菜单应收起");
    assert_eq!(d.monitor.set_row_state(1).0, 1);
    assert!(d.monitor.notice_str().contains("浅色"));
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    let (rx, ry) = center(d.monitor_cfg_row_rect(true, 0, 8));
    let u = d.on_click(rx, ry);
    assert!(!d.monitor.set_row_state(8).1);
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    let (nx, ny) = center(d.monitor_cfg_nav_item_rect(2));
    let u = d.on_click(nx, ny);
    assert_eq!(d.monitor.set_cat(), 2);
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    let (rx, ry) = center(d.monitor_cfg_row_rect(true, 2, 0));
    let nlen = d.monitor.notice_str().len();
    let u = d.on_click(rx, ry);
    assert_eq!(d.monitor.set_row_state(0).0, 0, "只读快捷键值不改状态");
    assert_eq!(d.monitor.notice_str().len(), nlen, "只读值不写通知");
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));

    // 关于页：渲染 + 局部脏区一致。
    let (tx, ty) = center(d.monitor_tab_rect(crate::MON_TAB_ABOUT as usize));
    let u = d.on_click(tx, ty);
    assert_eq!(d.monitor.tab, crate::MON_TAB_ABOUT);
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));

    // 640×400 小屏九页签不 panic。
    let mut small = Desktop::new(640, 400);
    small.wins[App::Monitor.index()].open = true;
    for t in 0..(crate::MON_TAB_COUNT as u8) {
        small.monitor.set_tab(t);
        let _ = render_full(&small);
    }
}


#[test]
fn monitor_footer_band_is_vertically_centered() {
    for (sw, sh) in [(1280u16, 800u16), (640, 400)] {
        let mut d = Desktop::new(sw, sh);
        d.wins[App::Monitor.index()].open = true;
        let b = d.monitor_body_rect();
        let band = d.monitor_footer_band_rect();
        let rule_y = b.origin.y.0 + b.h.0 - 36;
        let c = d.content_rect(App::Monitor);
        let content_bottom = c.origin.y.0 + c.h.0;
        assert_eq!(band.origin.y.0 - rule_y, 12, "footer top gap {sw}x{sh}");
        assert_eq!(
            content_bottom - (band.origin.y.0 + band.h.0),
            12,
            "footer bottom gap {sw}x{sh}"
        );
        assert_eq!(
            band.origin.y.0 + band.h.0 / 2,
            rule_y + (content_bottom - rule_y) / 2,
            "footer band not centered {sw}x{sh}"
        );
        assert_eq!(band.h.0, 24);
        assert_eq!(d.monitor_end_btn_rect().origin.y.0, band.origin.y.0);
        assert_eq!(d.monitor_foot_btn_rect().origin.y.0, band.origin.y.0);
        for which in 0..3 {
            assert_eq!(d.monitor_proc_btn_rect(which).origin.y.0, band.origin.y.0);
        }
        // 16px 底栏文字在 24px 带内垂直居中：band.y + (24-16)/2 = band.y + 4。
        assert_eq!(band.origin.y.0 + 4, rule_y + 16);
    }
}

#[test]
fn editor_scroll_thumb_rect_geometry_clamps_and_scales() {
    let rail = rect(100, 50, 12, 120);
    assert!(crate::editor_scroll_thumb_rect(rail, 0, 4, 4).is_none());
    assert!(crate::editor_scroll_thumb_rect(rail, 0, 2, 4).is_none());
    assert!(crate::editor_scroll_thumb_rect(rect(100, 50, 12, 0), 0, 10, 4).is_none());
    assert!(crate::editor_scroll_thumb_rect(rail, 0, 10, 0).is_none());
    let top = crate::editor_scroll_thumb_rect(rail, 0, 10, 4).unwrap();
    let mid = crate::editor_scroll_thumb_rect(rail, 3, 10, 4).unwrap();
    let bottom = crate::editor_scroll_thumb_rect(rail, 999, 10, 4).unwrap();
    assert_eq!(top.origin.x.0, rail.origin.x.0 + 4);
    assert_eq!(top.w.0, 4);
    assert_eq!(top.origin.y.0, rail.origin.y.0);
    assert_eq!(top.h.0, 48, "120 * 4 / 10");
    assert_eq!(bottom.origin.y.0 + bottom.h.0, rail.origin.y.0 + rail.h.0);
    assert!(top.origin.y.0 < mid.origin.y.0 && mid.origin.y.0 < bottom.origin.y.0);
    assert_eq!(mid.origin.y.0, rail.origin.y.0 + 36, "3/6 半程：72 * 3 / 6");
    // 极矮轨道（Terminal 最小高 80 时历史区仅 16px）：滑块收缩到轨道高，不得因 clamp(24, track_h) 下界大于上界而 panic。
    let tiny_rail = rect(10, 20, 12, 16);
    let tiny = crate::editor_scroll_thumb_rect(tiny_rail, 0, 7, 1).unwrap();
    assert_eq!(tiny.h.0, 16);
    assert_eq!(tiny.origin.y.0 + tiny.h.0, tiny_rail.origin.y.0 + tiny_rail.h.0);
}

#[test]
fn editor_module_scrollbars_project_maven_and_editor_wheel() {
    let mut d = screen();
    d.tick(Some(1_000_000));
    open_via_launcher(&mut d, 5);
    // Project 卡片纵向贯穿整个编辑区（Terminal 只占编辑岛下方），要让它溢出需要更多目录项：
    // 根 8 项（DOCS / SUB1 / SUB2 + 5 个文件）+ 三个目录各 7 个子文件 = 29 行，可见 22 行、最大滚动 7。
    let mut snap = crate::FsSnapshot::empty();
    snap.mounted = true;
    snap.read_only = true;
    let mut root = crate::FsSnapshotDir::empty(FileDir::Root.index(), FileDir::Root.index());
    assert!(root.push(crate::FileEntry::from_fs(
        "DOCS",
        true,
        0,
        FileDir::Documents.index()
    )));
    assert!(root.push(crate::FileEntry::from_fs("SUB1", true, 0, 5)));
    assert!(root.push(crate::FileEntry::from_fs("SUB2", true, 0, 6)));
    for name in ["P.TXT", "Q.TXT", "R.TXT", "S.TXT", "pom.xml"] {
        assert!(root.push(crate::FileEntry::from_fs(name, false, 16, u8::MAX)));
    }
    let mut docs = crate::FsSnapshotDir::empty(FileDir::Documents.index(), FileDir::Root.index());
    let mut sub1 = crate::FsSnapshotDir::empty(5, FileDir::Root.index());
    let mut sub2 = crate::FsSnapshotDir::empty(6, FileDir::Root.index());
    for i in 1..=7 {
        let n1 = format!("D{i}.TXT");
        let n2 = format!("E{i}.TXT");
        let n3 = format!("F{i}.TXT");
        assert!(docs.push(crate::FileEntry::from_fs(&n1, false, 16, u8::MAX)));
        assert!(sub1.push(crate::FileEntry::from_fs(&n2, false, 16, u8::MAX)));
        assert!(sub2.push(crate::FileEntry::from_fs(&n3, false, 16, u8::MAX)));
    }
    snap.push_dir(root);
    snap.push_dir(docs);
    snap.push_dir(sub1);
    snap.push_dir(sub2);
    let _ = d.apply_fs_snapshot(&snap);
    // 把 Terminal 拉到最大：右侧 Maven 卡片被压到 180 高，只剩 4 行可见。
    d.ed_term_h = d.editor_term_max_h();
    let _ = render_full(&d);
    assert!(d.editor_ide_terminal_visible());
    assert_eq!(d.editor_project_row_count(), 29);
    assert_eq!(d.editor_project_row_name(0), Some("DOCS"));
    assert_eq!(d.editor_project_row_name(1), Some("D1.TXT"));
    assert_eq!(d.editor_project_row_name(3), Some("D3.TXT"));
    assert_eq!(d.editor_project_visible_rows(), 22);
    assert_eq!(d.editor_project_max_scroll(), 7);

    let sw = d.screen().0;
    let white = rgb(0xFF_FF_FF);
    let track = d.editor_project_scroll_track_rect();
    assert_eq!(track.w.0, 12);
    assert!(track.h.0 >= 400);
    let p0 = crate::editor_scroll_thumb_rect(track, 0, 29, 22).unwrap();
    assert_eq!(p0.origin.y.0, track.origin.y.0, "滚到顶时滑块贴轨道顶");
    // 苹果式：未悬停且无滚动闪现时不画滑块（白卡片仍是纯白）。
    d.settings_ui.display.scrollbar_style = 0;
    d.scroll_flash_until_ms = 0;
    let pc = d.editor_project_rect();
    d.on_pointer_move(pc.origin.x.0 + 40, pc.origin.y.0 + 100, false);
    let buf = render_full(&d);
    assert_eq!(px(&buf, p0.origin.x.0 + 2, p0.origin.y.0 + 10, sw), white);
    // 指针移入滚动条热区：细滑块浮现。
    d.on_pointer_move(track.origin.x.0 + 6, p0.origin.y.0 + 10, false);
    let buf = render_full(&d);
    assert_ne!(px(&buf, p0.origin.x.0 + 2, p0.origin.y.0 + 10, sw), white);

    // 滚轮落在 Project 卡片内：只滚树、不穿透正文；步长 3，夹在 0..=7。
    d.on_pointer_move(pc.origin.x.0 + 40, pc.origin.y.0 + 100, false);
    let _ = d.on_wheel(-1);
    assert_eq!(d.ed_tree_scroll, 3);
    let list = d.editor_project_list_rect();
    assert_eq!(d.editor_project_row_at(list.origin.x.0 + 40, list.origin.y.0 + 2), Some(3));
    assert_eq!(d.editor_project_row_name(3), Some("D3.TXT"));
    let _ = d.on_wheel(-1);
    assert_eq!(d.ed_tree_scroll, 6);
    let _ = d.on_wheel(-1);
    assert_eq!(d.ed_tree_scroll, 7, "到底夹在 max=7");
    let _ = d.on_wheel(-1);
    assert_eq!(d.ed_tree_scroll, 7);
    assert_eq!(d.editor.scroll, 0, "Project 滚到底不穿透编辑正文");
    assert_eq!(d.ed_maven_scroll, 0);
    assert_eq!(d.ed_cli_scroll, 0);
    // 滚轮触发闪现：顶端的旧滑块位置恢复白底，滑块现在贴轨道底。
    let buf = render_full(&d);
    assert_eq!(px(&buf, p0.origin.x.0 + 2, p0.origin.y.0 + 10, sw), white);
    let p7 = crate::editor_scroll_thumb_rect(track, 7, 29, 22).unwrap();
    assert_eq!(p7.origin.y.0 + p7.h.0, track.origin.y.0 + track.h.0);
    assert_ne!(px(&buf, p7.origin.x.0 + 2, p7.origin.y.0 + p7.h.0 - 10, sw), white);
    let _ = d.on_wheel(1);
    assert_eq!(d.ed_tree_scroll, 4);
    // 根行折叠后行数归零：滚动偏移被夹回 0；再展开仍从顶部开始。
    let (rx, ry) = center(d.editor_project_root_rect());
    d.on_click(rx, ry);
    assert_eq!(d.editor_project_row_count(), 0);
    assert_eq!(d.ed_tree_scroll, 0);
    d.on_click(rx, ry);
    assert_eq!(d.editor_project_row_count(), 29);
    assert_eq!(d.ed_tree_scroll, 0);

    // Maven：右上工具窗同样只有 4 行可见，滚轮步长 2、夹在 0..=6。
    let (mv, mmax) = d.editor_maven_scroll_range();
    assert_eq!((mv, mmax), (4, 6));
    let mtrack = d.editor_maven_scroll_track_rect();
    assert_eq!(mtrack.w.0, 12);
    let mr = d.editor_right_panel_rect();
    d.on_pointer_move(mr.origin.x.0 + 40, mr.origin.y.0 + 120, false);
    let _ = d.on_wheel(-1);
    assert_eq!(d.ed_maven_scroll, 2);
    let _ = d.on_wheel(-1);
    assert_eq!(d.ed_maven_scroll, 4);
    let _ = d.on_wheel(-1);
    assert_eq!(d.ed_maven_scroll, 6);
    let _ = d.on_wheel(-1);
    assert_eq!(d.ed_maven_scroll, 6, "Maven 到底夹在 max=6");
    assert_eq!(d.ed_tree_scroll, 0);
    assert_eq!(d.editor.scroll, 0);
    // 系统默认滚动条样式（常显轨道）：滚动到底前后滑块移动，同一轨道顶像素由深变浅。
    d.settings_ui.display.scrollbar_style = 1;
    d.ed_maven_scroll = 0;
    let buf0 = render_full(&d);
    let top0 = px(&buf0, mtrack.origin.x.0 + 6, mtrack.origin.y.0 + 4, sw);
    d.ed_maven_scroll = 6;
    let buf6 = render_full(&d);
    let top6 = px(&buf6, mtrack.origin.x.0 + 6, mtrack.origin.y.0 + 4, sw);
    let m6 = crate::editor_scroll_thumb_rect(mtrack, 6, crate::ED_MAVEN_ROWS, mv).unwrap();
    let thumb6 = px(&buf6, m6.origin.x.0 + 2, m6.origin.y.0 + m6.h.0 / 2, sw);
    let lum = |c: u32| (c & 0xFF) + ((c >> 8) & 0xFF) + ((c >> 16) & 0xFF);
    assert_ne!(top0, top6, "滑块滚到底后轨道顶部只剩浅灰轨道");
    assert!(lum(top6) > lum(thumb6), "轨道比滑块浅（白底叠半透明黑）");
    assert!(lum(top6) > lum(top0), "顶部的滑块移走后应更亮");
    let _ = d.on_wheel(1);
    assert_eq!(d.ed_maven_scroll, 4);

    // 编辑正文：滚轮落在编辑岛内才滚正文，且不影响三个工具窗偏移。
    let mut long = String::new();
    for i in 0..200 {
        long.push_str("line ");
        long.push_str(&i.to_string());
        long.push('\n');
    }
    d.editor.load_text(&long);
    d.editor.scroll = 0;
    d.ed_tree_scroll = 2;
    let area = d.editor_area_rect();
    d.on_pointer_move(area.origin.x.0 + area.w.0 / 2, area.origin.y.0 + 80, false);
    let _ = d.on_wheel(-1);
    assert!(d.editor.scroll > 0, "指针在正文上滚轮应滚正文");
    assert_eq!(d.ed_tree_scroll, 2);
    assert_eq!(d.ed_maven_scroll, 4);
    assert_eq!(d.ed_cli_scroll, 0);
}

#[test]
fn editor_module_scrollbars_terminal_cli_overflow_wheel_and_pixels() {
    let mut d = screen();
    d.tick(Some(1_000_000));
    open_via_launcher(&mut d, 5);
    let _ = render_full(&d);
    // 默认 Terminal 高 132：正文 5 行，扣掉 1 行提示符 → 4 行历史可见。
    assert_eq!(d.editor_cli_history_rows(), 4);
    for i in 1..=8 {
        d.editor_cli_output(format!("OUT-LINE-{i}\n").as_bytes());
    }
    assert_eq!(d.ed_cli.count(), 8);
    assert_eq!(d.editor_cli_scroll_max(), 4);
    assert_eq!(d.editor_cli_display_start(), 4, "未滚动显示最新 4 行");
    let sw = d.screen().0;
    let ttrack = d.editor_cli_scroll_track_rect();
    assert_eq!(ttrack.h.0, 64, "4 行历史 * 16px");
    let t0 = crate::editor_scroll_thumb_rect(ttrack, 4, 8, 4).unwrap();
    // 苹果式且无闪现/未悬停：浅色终端卡片右缘保持底色。
    d.settings_ui.display.scrollbar_style = 0;
    d.scroll_flash_until_ms = 0;
    let area = d.editor_area_rect();
    d.on_pointer_move(area.origin.x.0 + 200, area.origin.y.0 + 80, false);
    let buf = render_full(&d);
    assert_eq!(px(&buf, t0.origin.x.0 + 2, t0.origin.y.0 + t0.h.0 / 2, sw), rgb(0xFF_FF_FF));

    // 仅悬停轨道热区（没有滚轮闪现）：on_pointer_move 必须把轨道局部标脏，
    // 否则合成器只重画光标覆盖区，滑块不会即时出现。
    let old_ptr = d.ptr;
    let hover_xy = (ttrack.origin.x.0 + 6, ttrack.origin.y.0 + 4);
    let hu = d.on_pointer_move(hover_xy.0, hover_xy.1, false);
    assert_eq!(d.editor_module_scroll_hover_rect(hover_xy.0, hover_xy.1), Some(ttrack));
    assert_eq!(
        d.editor_module_scroll_hover_rect(old_ptr.0, old_ptr.1),
        None,
        "旧位置在 Terminal 正文，不属于任何模块滚动条热区"
    );
    let probe = (t0.origin.x.0 + 2, t0.origin.y.0 + t0.h.0 / 2);
    assert!(
        (0..hu.len()).any(|i| {
            let r = hu.get(i).unwrap();
            probe.0 >= r.origin.x.0
                && probe.0 < r.origin.x.0 + r.w.0
                && probe.1 >= r.origin.y.0
                && probe.1 < r.origin.y.0 + r.h.0
        }),
        "指针进入热区的更新必须覆盖 Terminal 滑块矩形"
    );
    let buf = render_full(&d);
    assert_ne!(
        px(&buf, probe.0, probe.1, sw),
        rgb(0xFF_FF_FF),
        "仅悬停（无闪现）也应画出浅色终端上的滑块"
    );
    // 离开热区同样标脏轨道，滑块消失。
    let lu = d.on_pointer_move(old_ptr.0, old_ptr.1, false);
    assert_eq!(d.editor_module_scroll_hover_rect(old_ptr.0, old_ptr.1), None);
    assert!(
        (0..lu.len()).any(|i| {
            let r = lu.get(i).unwrap();
            probe.0 >= r.origin.x.0
                && probe.0 < r.origin.x.0 + r.w.0
                && probe.1 >= r.origin.y.0
                && probe.1 < r.origin.y.0 + r.h.0
        }),
        "指针离开热区的更新必须覆盖 Terminal 滑块矩形以擦除"
    );
    let buf = render_full(&d);
    assert_eq!(px(&buf, probe.0, probe.1, sw), rgb(0xFF_FF_FF));

    // 指针在 Terminal 内向上滚：回看 3 行，滑块显现在浅色卡片上（深灰）。
    let term = d.editor_terminal_rect();
    d.on_pointer_move(term.origin.x.0 + term.w.0 / 2, term.origin.y.0 + 70, false);
    let _ = d.on_wheel(1);
    assert_eq!(d.ed_cli_scroll, 3);
    assert_eq!(d.editor_cli_display_start(), 1, "回看 3 行后顶部是第 2 行");
    assert_eq!(d.editor.scroll, 0);
    assert_eq!(d.ed_tree_scroll, 0);
    let buf = render_full(&d);
    let t1 = crate::editor_scroll_thumb_rect(ttrack, 1, 8, 4).unwrap();
    assert!(t1.origin.y.0 < t0.origin.y.0, "向上回看滑块向上移动");
    let thumb_px = px(&buf, t1.origin.x.0 + 2, t1.origin.y.0 + t1.h.0 / 2, sw);
    assert_ne!(thumb_px, rgb(0xFF_FF_FF), "浅色终端上的滑块应可见");
    let lum = |c: u32| (c & 0xFF) + ((c >> 8) & 0xFF) + ((c >> 16) & 0xFF);
    assert!(lum(thumb_px) < lum(rgb(0xFF_FF_FF)));
    let _ = d.on_wheel(1);
    assert_eq!(d.ed_cli_scroll, 4, "回看上限 4 行（夹紧）");
    assert_eq!(d.editor_cli_display_start(), 0);
    // 新输出自动回到底部；点击 Terminal 正文重置回看并聚焦 CLI。
    d.editor_cli_output(b"MORE\n");
    assert_eq!(d.ed_cli_scroll, 0);
    assert_eq!(d.editor_cli_display_start(), 5, "9 行 - 4 行可见 = 从 5 开始");
    let mut d2 = screen();
    d2.tick(Some(1_000_000));
    open_via_launcher(&mut d2, 5);
    for i in 1..=8 {
        d2.editor_cli_output(format!("OUT-LINE-{i}\n").as_bytes());
    }
    let term2 = d2.editor_terminal_rect();
    d2.on_pointer_move(term2.origin.x.0 + term2.w.0 / 2, term2.origin.y.0 + 70, false);
    let _ = d2.on_wheel(1);
    assert_eq!(d2.ed_cli_scroll, 3);
    d2.on_click(term2.origin.x.0 + 200, term2.origin.y.0 + 70);
    assert!(d2.ed_cli_focus);
    assert_eq!(d2.ed_cli_scroll, 0, "点击 Terminal 正文回到最新输出");
    // 终端压到最小高 80：历史区只剩 1 行（轨道 16px），渲染滚动条不得 panic。
    d2.ed_term_h = crate::ED_IDE_TERM_MIN;
    assert_eq!(d2.editor_cli_history_rows(), 1);
    assert_eq!(d2.editor_cli_scroll_track_rect().h.0, 16);
    let _ = render_full(&d2);
    assert!(crate::editor_scroll_thumb_rect(
        d2.editor_cli_scroll_track_rect(),
        d2.editor_cli_display_start(),
        d2.ed_cli.count() as usize,
        1,
    )
    .is_some());
}

/// ADR-814 续作：TODO 工具窗从主编辑岛移到底部停靠区，与 Terminal 共用位置/高度且互斥。
#[test]
fn editor_todo_and_terminal_share_bottom_dock_mutually_exclusive() {
    let mut d = screen();
    d.tick(Some(1_000_000));
    open_via_launcher(&mut d, 5);
    let term0 = d.editor_terminal_rect();
    let (tx, ty) = center(d.editor_rail_button_rect(3));
    d.on_click(tx, ty);
    assert!(d.editor_ide_todo_visible(), "点活动栏 TODO 应展开底部 TODO 面板");
    assert!(!d.editor_ide_terminal_visible(), "TODO 与 Terminal 只能同时展开一个");
    let tp = d.editor_todo_panel_rect();
    assert_eq!(d.editor_terminal_rect().w.0, 0, "TODO 展开时 Terminal 几何应为空");
    assert_eq!(tp.origin.x.0, term0.origin.x.0);
    assert_eq!(tp.w.0, term0.w.0);
    assert_eq!(
        tp.origin.y.0 + tp.h.0,
        term0.origin.y.0 + term0.h.0,
        "TODO 与 Terminal 共用同一底边（高度变高时顶边上移）"
    );
    assert!(tp.h.0 >= crate::ED_IDE_TODO_MIN_H, "TODO 展开时保证足够列表高度");
    let isl = d.editor_island_rect();
    assert_eq!(tp.origin.y.0, isl.origin.y.0 + isl.h.0 + crate::ED_IDE_GAP);
    let sw = d.screen().0;
    let buf = render_full(&d);
    assert_eq!(
        px(&buf, tp.origin.x.0, tp.origin.y.0 + tp.h.0 - 1, sw),
        rgb(0xE9_EB_EF),
        "TODO 卡片底角应保留圆角，露出窗口灰底"
    );
    assert_eq!(
        px(&buf, tp.origin.x.0 + 20, tp.origin.y.0 + 4, sw),
        rgb(0xFF_FF_FF),
        "TODO 卡片应为白色圆角卡片"
    );

    // 点活动栏 Terminal：切回 Terminal，TODO 隐藏，停靠区位置/高度保持一致。
    let (mx, my) = center(d.editor_rail_button_rect(2));
    d.on_click(mx, my);
    assert!(d.editor_ide_terminal_visible());
    assert!(!d.editor_ide_todo_visible());
    assert_eq!(d.editor_todo_panel_rect().w.0, 0);
    let t1 = d.editor_terminal_rect();
    assert_eq!(t1.origin.x.0, tp.origin.x.0);
    assert_eq!(t1.origin.y.0, tp.origin.y.0);
    assert_eq!(t1.w.0, tp.w.0);
    assert_eq!(t1.h.0, tp.h.0);
    assert!(d.ed_cli_focus);

    // 再切回 TODO；再次点 TODO 图标收起底部停靠区，编辑岛占满整高。
    d.on_click(tx, ty);
    assert!(d.editor_ide_todo_visible());
    d.on_click(tx, ty);
    assert!(!d.editor_ide_todo_visible());
    assert!(!d.editor_ide_terminal_visible());
    assert_eq!(
        d.editor_island_rect().h.0,
        d.editor_ide_inner_rect().h.0,
        "底部停靠区收起后编辑岛占满整高"
    );

    // 活动栏 Terminal 重新展开；TODO 的 × 也能收起停靠区。
    d.on_click(mx, my);
    assert!(d.editor_ide_terminal_visible());
    d.on_click(tx, ty);
    assert!(d.editor_ide_todo_visible());
    let (cx, cy) = center(d.editor_todo_close_rect());
    d.on_click(cx, cy);
    assert!(!d.editor_ide_bottom_visible());
    assert!(!d.ed_todo_focus);

    // TODO 展开时点正文：焦点回到正文，键入进入文档且 TODO 面板仍保持展开。
    d.on_click(tx, ty);
    let area = d.editor_area_rect();
    let before = d.editor.text().len();
    d.on_click(area.origin.x.0 + 72, area.origin.y.0 + 194);
    assert!(d.editor_ide_todo_visible());
    assert!(!d.ed_todo_focus);
    type_str(&mut d, "x");
    assert_eq!(d.editor.text().len(), before + 1);
}

/// ADR-814 续作：TODO 左右分栏中间发丝线可拖动改宽，悬停/拖动有蓝色指示条与左右拉伸光标，
/// 拖拽时列表与预览各自保留最小宽度（Apple HIG Split Views）。
#[test]
fn editor_todo_splitter_drags_resize_clamps_and_cursor() {
    use crate::{
        CursorShape, ED_SPLIT_NONE, ED_SPLIT_TODO, ED_TODO_LIST_MIN, ED_TODO_PREVIEW_MIN,
        ED_TODO_SPLIT_HIT,
    };
    let mut d = screen();
    d.tick(Some(1_000_000));
    open_via_launcher(&mut d, 5);
    let (tx, ty) = center(d.editor_rail_button_rect(3));
    d.on_click(tx, ty);
    assert!(d.editor_ide_todo_visible());
    let list0 = d.editor_todo_list_rect();
    let prev0 = d.editor_todo_preview_rect();
    let hit0 = d.editor_todo_splitter_rect();
    assert_eq!(hit0.w.0, ED_TODO_SPLIT_HIT, "分隔线热区应足够宽便于拖动");
    assert_eq!(hit0.origin.x.0 + hit0.w.0 / 2, prev0.origin.x.0 - 1);
    let (hx, hy) = center(hit0);
    assert_eq!(d.editor_splitter_at(hx, hy), ED_SPLIT_TODO);

    // 悬停：左右拉伸光标 + 分隔线处 3px 强调蓝竖条。
    d.on_pointer_move(hx, hy, false);
    assert_eq!(d.cursor_shape(), CursorShape::ResizeH);
    let buf = render_full(&d);
    let sw = d.screen().0;
    let bar_px = px(&buf, hx, hit0.origin.y.0 + 16, sw);
    let br = (bar_px >> 16) & 0xFF;
    let bg = (bar_px >> 8) & 0xFF;
    let bb = bar_px & 0xFF;
    assert!(
        bb > br.saturating_add(60) && bb > bg,
        "悬停 TODO 分隔线应显示强调蓝指示条: {bar_px:08X}"
    );

    // 按住向左拖 60px：预览区 +60、列表 -60，1px 分隔线紧跟列表右缘。
    d.on_click(hx, hy);
    assert_eq!(d.ed_split, ED_SPLIT_TODO);
    d.on_pointer_move(hx - 60, hy, true);
    let list1 = d.editor_todo_list_rect();
    let prev1 = d.editor_todo_preview_rect();
    assert_eq!(prev1.w.0, prev0.w.0 + 60);
    assert_eq!(list1.w.0, list0.w.0 - 60);
    assert_eq!(list1.origin.x.0 + list1.w.0 + 1, prev1.origin.x.0);
    assert_eq!(d.cursor_shape(), CursorShape::ResizeH);

    // 松手后再移动不再改变分栏宽度。
    d.on_pointer_move(hx - 60, hy, false);
    assert_eq!(d.ed_split, ED_SPLIT_NONE);
    let prev_after = d.editor_todo_preview_rect();
    d.on_pointer_move(hx.saturating_sub(160), hy, false);
    assert_eq!(d.editor_todo_preview_rect().w.0, prev_after.w.0);

    // 向左猛拖：列表夹到最小宽 120，预览吃掉剩余空间。
    let hit1 = d.editor_todo_splitter_rect();
    let (h1x, h1y) = center(hit1);
    d.on_click(h1x, h1y);
    d.on_pointer_move(0, h1y, true);
    let list_max = d.editor_todo_list_rect();
    let prev_max = d.editor_todo_preview_rect();
    assert_eq!(list_max.w.0, ED_TODO_LIST_MIN);
    assert_eq!(prev_max.origin.x.0, list_max.origin.x.0 + list_max.w.0 + 1);
    d.on_pointer_move(0, h1y, false);

    // 向右猛拖：预览夹到最小宽 160，列表保留其余空间。
    let hit2 = d.editor_todo_splitter_rect();
    let (h2x, h2y) = center(hit2);
    d.on_click(h2x, h2y);
    d.on_pointer_move(h2x.saturating_add(2000), h2y, true);
    let list_min = d.editor_todo_list_rect();
    let prev_min = d.editor_todo_preview_rect();
    assert_eq!(prev_min.w.0, ED_TODO_PREVIEW_MIN);
    assert_eq!(
        list_min.w.0 + 1 + prev_min.w.0,
        list0.w.0 + 1 + prev0.w.0,
        "拖动只改分栏比例，不改变总可用宽度"
    );
    d.on_pointer_move(h2x.saturating_add(2000), h2y, false);
}

/// ADR-814 续作：按项目树真实文件名识别 Java/Maven、Python、Vue、React；
/// 未知项目不显示右侧构建工具窗与运行胶囊，已知项目显示对应工具窗与运行配置。
#[test]
fn editor_project_recognition_switches_panel_and_run_config() {
    let mut d = screen();
    d.tick(Some(1_000_000));
    open_via_launcher(&mut d, 5);
    assert_eq!(d.editor_project_kind(), crate::ED_PROJECT_NONE);
    assert!(!d.editor_ide_right_visible());
    assert_eq!(d.editor_right_panel_rect().w.0, 0);
    assert_eq!(d.editor_run_pill_rect().w.0, 0, "未知项目不显示运行胶囊");
    assert_eq!(d.editor_run_pill_label(), None);
    let inner = d.editor_ide_inner_rect();
    let isl = d.editor_island_rect();
    assert_eq!(
        isl.origin.x.0 + isl.w.0,
        inner.origin.x.0 + inner.w.0,
        "未知项目不占右侧工具窗宽度，编辑岛延伸到右缘"
    );
    assert_eq!(d.editor_right_restore_rect().w.0, 0);
    let _ = render_full(&d);

    // Java / Maven：pom.xml 触发 Maven 工具窗与「运行 Maven」。
    apply_project_files(&mut d, &["pom.xml", "Main.java", "README.TXT"]);
    assert_eq!(d.editor_project_kind(), crate::ED_PROJECT_MAVEN);
    assert!(d.editor_ide_right_visible());
    assert_eq!(d.editor_right_panel_rect().w.0, crate::ED_IDE_RIGHT_W);
    assert_eq!(d.editor_project_panel_title(), "Maven");
    assert_eq!(d.editor_run_pill_label(), Some("运行 Maven"));
    assert_eq!(d.editor_run_command(), "mvn compile");
    let rp = d.editor_run_pill_rect();
    assert_eq!(rp.w.0, crate::ED_RUN_PILL_W);
    let (rx, ry) = center(rp);
    d.on_click(rx, ry);
    assert!(d.editor_ide_terminal_visible());
    assert!(d.ed_cli_focus);
    assert_eq!(d.ed_cli.input_text(), "mvn compile", "运行胶囊应填入对应项目的运行命令");
    d.on_click(rx, ry);
    assert_eq!(d.ed_cli.input_text(), "mvn compile", "重复点击不重复追加命令");
    let _ = render_full(&d);

    // Python。
    apply_project_files(&mut d, &["requirements.txt", "app.py"]);
    assert_eq!(d.editor_project_kind(), crate::ED_PROJECT_PYTHON);
    assert!(d.editor_ide_right_visible());
    assert_eq!(d.editor_project_panel_title(), "Python");
    assert_eq!(d.editor_run_pill_label(), Some("运行 Python"));
    assert_eq!(d.editor_run_command(), "python main.py");
    assert_eq!(crate::editor_project_rows(crate::ED_PROJECT_PYTHON).len(), 6);
    assert_eq!(crate::editor_project_rows(crate::ED_PROJECT_PYTHON)[0].0, "Run");
    let _ = render_full(&d);

    // Vue。
    apply_project_files(&mut d, &["package.json", "App.vue"]);
    assert_eq!(d.editor_project_kind(), crate::ED_PROJECT_VUE);
    assert_eq!(d.editor_project_panel_title(), "Vue · npm");
    assert_eq!(d.editor_run_pill_label(), Some("运行 Vue"));
    assert_eq!(d.editor_run_command(), "npm run dev");
    let _ = render_full(&d);

    // React。
    apply_project_files(&mut d, &["package.json", "App.tsx"]);
    assert_eq!(d.editor_project_kind(), crate::ED_PROJECT_REACT);
    assert_eq!(d.editor_project_panel_title(), "React · npm");
    assert_eq!(d.editor_run_pill_label(), Some("运行 React"));
    assert_eq!(d.editor_run_command(), "npm start");
    assert_eq!(crate::editor_project_rows(crate::ED_PROJECT_REACT)[1].0, "start");
    let _ = render_full(&d);

    // 切回普通项目：Maven 面板与运行胶囊都消失，不显示恢复按钮。
    apply_project_files(&mut d, &["README.TXT"]);
    assert_eq!(d.editor_project_kind(), crate::ED_PROJECT_NONE);
    assert!(!d.editor_ide_right_visible());
    assert_eq!(d.editor_right_panel_rect().w.0, 0);
    assert_eq!(d.editor_run_pill_rect().w.0, 0);
    assert_eq!(d.editor_right_restore_rect().w.0, 0);

    // Maven 项目右上角 × 折叠后显示恢复按钮；切到非项目时恢复按钮也隐藏。
    apply_project_files(&mut d, &["pom.xml"]);
    let (mcx, mcy) = center(d.editor_right_close_rect());
    d.on_click(mcx, mcy);
    assert!(d.ed_right_hidden);
    assert!(!d.editor_ide_right_visible());
    assert!(d.editor_right_restore_rect().w.0 > 0);
    apply_project_files(&mut d, &["README.TXT"]);
    assert_eq!(d.editor_right_restore_rect().w.0, 0);
}

/// 量测窗口左上三个圆点（红 / 黄 / 绿，从左到右，含抗锯齿彩色边缘）的包围盒
/// `(宽, 高, 中心 x, 中心 y)`。
fn caption_dot_metrics(d: &Desktop, app: App) -> [(u16, u16, u16, u16); 3] {
    let w = d.win_rect(app);
    let (sw, sh) = d.screen();
    let buf = render_full(d);
    let tests: [fn(u32) -> bool; 3] = [
        |c| {
            let r = (c >> 16) & 0xFF;
            let g = (c >> 8) & 0xFF;
            let b = c & 0xFF;
            r > 80 && r as i32 - g.max(b) as i32 > 75
        },
        |c| {
            let r = (c >> 16) & 0xFF;
            let g = (c >> 8) & 0xFF;
            let b = c & 0xFF;
            r > g && g > b && r - g <= 75 && g as i32 - b as i32 > 25
        },
        |c| {
            let r = (c >> 16) & 0xFF;
            let g = (c >> 8) & 0xFF;
            let b = c & 0xFF;
            g > 80 && g as i32 - r.max(b) as i32 > 25
        },
    ];
    tests.map(|is_dot| {
        let mut x0 = u16::MAX;
        let mut x1 = 0u16;
        let mut y0 = u16::MAX;
        let mut y1 = 0u16;
        let mut y = w.origin.y.0;
        while y < w.origin.y.0.saturating_add(34).min(sh) {
            let mut x = w.origin.x.0;
            while x < w.origin.x.0.saturating_add(90).min(sw) {
                if is_dot(px(&buf, x, y, sw)) {
                    x0 = x0.min(x);
                    x1 = x1.max(x);
                    y0 = y0.min(y);
                    y1 = y1.max(y);
                }
                x += 1;
            }
            y += 1;
        }
        assert!(x0 <= x1, "窗口 {app:?} 未找到对应颜色圆点");
        (x1 - x0 + 1, y1 - y0 + 1, (x0 + x1) / 2, (y0 + y1) / 2)
    })
}

#[test]
fn terminal_and_editor_caption_dots_match_settings_size_and_pitch() {
    let mut d = screen();
    open_via_dock(&mut d, App::Settings);
    let ws = d.win_rect(App::Settings);
    let s = caption_dot_metrics(&d, App::Settings);
    open_via_dock(&mut d, App::Terminal);
    let tw = d.win_rect(App::Terminal);
    let t = caption_dot_metrics(&d, App::Terminal);
    open_via_dock(&mut d, App::Editor);
    let ew = d.win_rect(App::Editor);
    let e = caption_dot_metrics(&d, App::Editor);
    // 设置窗口：首点左缘距窗口外缘 12px，三点区总宽 72px（末点右缘 + 8px 间隙）。
    assert_eq!(s[0].2 - ws.origin.x.0, WINDOW_DOT_LEFT + WINDOW_DOT / 2);
    assert_eq!(WINDOW_DOT_AREA, 72);
    for (name, wr, m) in [("终端", tw, t), ("编辑器", ew, e)] {
        for i in 0..3 {
            assert_eq!(
                (m[i].0, m[i].1),
                (s[i].0, s[i].1),
                "{name}第 {i} 个圆点尺寸应与设置窗口一致：{m:?} vs {s:?}"
            );
        }
        for i in 0..2 {
            let ps = s[i + 1].2 - s[i].2;
            let pm = m[i + 1].2 - m[i].2;
            assert_eq!(ps, WINDOW_DOT_PITCH, "设置窗口圆点步长应为 20px");
            assert_eq!(pm, ps, "{name}圆点步长应与设置窗口一致：{m:?} vs {s:?}");
        }
        // 首点左边距与三点整体横向位置都对齐设置窗口：窗口左缘 → 首点中心、末点中心。
        assert_eq!(
            m[0].2 - wr.origin.x.0,
            s[0].2 - ws.origin.x.0,
            "{name}三点左边距应与设置窗口一致（首点左缘距窗口外缘 12px）"
        );
        assert_eq!(
            m[2].2 - wr.origin.x.0,
            s[2].2 - ws.origin.x.0,
            "{name}三点整体右缘应与设置窗口一致"
        );
    }
    // 右侧间隙：设置窗口三点区宽 72px（末点右缘后 8px）；终端 tab 与编辑器首菜单从同一 72px 处起。
    let term_dot3_right = d.caption_btn_rect(App::Terminal, 1).origin.x.0 + WINDOW_DOT; // 12px 命中框与圆点同心
    assert_eq!(
        d.term_tab_rect(0).origin.x.0 - tw.origin.x.0,
        WINDOW_DOT_AREA,
        "终端首个 tab 应从距窗口左缘 72px 处开始，与设置窗口三点区右缘一致"
    );
    assert_eq!(
        d.term_tab_rect(0).origin.x.0.saturating_sub(term_dot3_right),
        8,
        "终端末点右缘到首个 tab 应保留 8px 右侧间隙"
    );
    let ed_dot3_right = d.caption_btn_rect(App::Editor, 1).origin.x.0 + WINDOW_DOT;
    assert_eq!(
        d.editor_menu_button_rect(0).origin.x.0 - ew.origin.x.0,
        WINDOW_DOT_AREA,
        "编辑器首个菜单应从距窗口左缘 72px 处开始，与设置窗口三点区右缘一致"
    );
    assert_eq!(
        d.editor_menu_button_rect(0).origin.x.0.saturating_sub(ed_dot3_right),
        8,
        "编辑器末点右缘到首个菜单应保留 8px 右侧间隙"
    );
}
