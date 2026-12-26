//! ADR-862：软件中心（独立 crate `aui-store`）在 AUI 桌面里的接入验收。
//!
//! 覆盖：启动器入口、780×480 窗口几何、安装/更新/卸载独立状态、80ms 进度推进、
//! 搜索键盘与 Esc、滚轮/键盘滚动、悬停手形与禁用按钮、局部脏区重绘与全屏一致、
//! 以及和 host-ui `store-app.slint` 对齐的关键像素（侧栏/卡片/横幅渐变/强调按钮）。

use aui_core::Rect;
use aui_render::MemoryTarget;

use crate::{
    accent_rgba, rect, rgb, Desktop, App, CursorShape, Update, T_BG1, T_BG2, T_LINE,
};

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

fn dump_ppm(path: &str, buf: &[u32], w: u16, h: u16) {
    let mut out = format!("P6\n{w} {h}\n255\n").into_bytes();
    for &p in buf {
        out.push(((p >> 16) & 0xFF) as u8);
        out.push(((p >> 8) & 0xFF) as u8);
        out.push((p & 0xFF) as u8);
    }
    let _ = std::fs::write(path, out);
}

fn open_store(d: &mut Desktop) {
    let dock0 = d.dock_item_rect(0);
    click_center(d, dock0);
    assert!(d.launcher_open);
    let tile = d.launcher_tile_rect(13);
    let u = click_center(d, tile);
    assert!(!u.is_empty(), "点启动器「软件中心」应打开窗口并关闭启动器");
    assert!(!d.launcher_open);
    assert_eq!(d.focused_app(), Some(App::Store));
    assert!(d.wins[App::Store.index()].open);
}

fn content(d: &Desktop) -> Rect {
    d.content_rect(App::Store)
}

/// 与 `aui-store::ui` 的 host-ui 布局公式独立地对账：侧栏按钮中心。
fn rail_center(d: &Desktop, i: u16) -> (u16, u16) {
    let c = content(d);
    (c.origin.x.0 + 32, c.origin.y.0 + 34 + i * 52)
}

fn rail_rect(d: &Desktop, i: u16) -> Rect {
    let c = content(d);
    rect(c.origin.x.0 + 10, c.origin.y.0 + 12 + i * 52, 44, 44)
}

/// 分类胶囊中心（全部/系统/工具/媒体/开发）。
fn chip_center(d: &Desktop, i: u16) -> (u16, u16) {
    let c = content(d);
    (c.origin.x.0 + 106 + i * 58, c.origin.y.0 + 69)
}

fn search_center(d: &Desktop) -> (u16, u16) {
    let c = content(d);
    (c.origin.x.0 + 662, c.origin.y.0 + 31)
}

/// 与 host-ui 布局一致：780×480 下 inner_w=682、卡片宽 336、视口 y=content.y+92。
/// `banner` = 当前推荐分区且分类=全部；`scroll` 为已滚动像素。
fn card_rect_at(d: &Desktop, slot: u16, banner: bool, scroll: u16) -> Rect {
    let c = content(d);
    let inner_x = c.origin.x.0 + 80;
    let inner_w = c.w.0 - 96;
    let card_w = (inner_w - 10) / 2;
    let grid_top = c.origin.y.0 as i32 + 92 - scroll as i32 + if banner { 100 } else { 0 };
    let row = (slot / 2) as i32;
    let x = inner_x + (slot % 2) * (card_w + 10);
    let y = (grid_top + row * 80) as u16;
    rect(x, y, card_w, 70)
}

fn card_button_rect(card: Rect) -> Rect {
    rect(
        card.origin.x.0 + card.w.0 - 12 - 78,
        card.origin.y.0 + 21,
        78,
        28,
    )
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
fn store_launches_from_launcher_with_hostui_window_geometry() {
    let mut d = Desktop::new(1280, 800);
    assert!(!d.wins[App::Store.index()].open, "软件中心默认关闭");
    open_store(&mut d);
    assert_eq!(d.win_rect(App::Store), rect(250, 110, 780, 480));
    assert_eq!(d.win_min_size(App::Store), (640, 360));
    let c = content(&d);
    assert_eq!(c, rect(251, 148, 778, 441));
    let buf = render_full(&d);
    // 侧栏 bg1 + 右侧 1px 分隔线 + 正文 bg2。
    assert_eq!(px(&buf, c.origin.x.0 + 4, c.origin.y.0 + 300), rgb(T_BG1));
    assert_eq!(
        px(&buf, c.origin.x.0 + 63, c.origin.y.0 + 300),
        rgb(T_LINE)
    );
    assert_eq!(
        px(&buf, c.origin.x.0 + c.w.0 - 4, c.origin.y.0 + 300),
        rgb(T_BG2)
    );
    // 推荐分区横幅渐变不是单色（左右取色不同），且卡片边框为 T_LINE、卡面为 bg1。
    let inner_x = c.origin.x.0 + 80;
    let banner_y = c.origin.y.0 + 92;
    let left = px(&buf, inner_x + 30, banner_y + 80);
    let right = px(&buf, inner_x + 682 - 30, banner_y + 80);
    assert_ne!(left, right, "横幅应绘制横向渐变");
    let card0 = card_rect_at(&d, 0, true, 0);
    assert_eq!(
        px(&buf, card0.origin.x.0 + 120, card0.origin.y.0),
        rgb(T_LINE),
        "卡片顶边应为 1px T_LINE 描边"
    );
    assert_eq!(
        px(&buf, card0.origin.x.0 + 120, card0.origin.y.0 + 10),
        rgb(T_BG1),
        "卡面底色应为 T_BG1"
    );
    // 「安装」主按钮使用当前强调色。
    let btn = card_button_rect(card0);
    assert!(
        rect_has_color(&buf, btn, accent_rgba(d.accent)),
        "推荐卡片安装按钮应为强调色实底"
    );
    // 侧栏选中项（推荐）为强调色圆角块。
    let r0 = rail_rect(&d, 0);
    assert!(
        rect_has_color(&buf, r0, accent_rgba(d.accent)),
        "侧栏当前分区应为强调色底"
    );
    // 更新角标使用警示色。
    let r3 = rail_rect(&d, 3);
    let badge = rect(
        r3.origin.x.0 + 44 - 18,
        r3.origin.y.0 + 2,
        16,
        16,
    );
    assert_eq!(
        px(&buf, badge.origin.x.0 + 3, badge.origin.y.0 + 8),
        rgb(crate::T_WARN),
        "更新角标应为警告色圆形"
    );
    if let Ok(path) = std::env::var("AUI_STORE_DUMP") {
        let (w, h) = d.screen();
        dump_ppm(&path, &buf, w, h);
    }
}

#[test]
fn store_installs_progresses_and_uninstalls_independently() {
    let mut d = Desktop::new(1280, 800);
    d.tick(Some(0));
    open_store(&mut d);
    let c = content(&d);

    // 推荐：音乐 slot0。点按钮 → Installing，busy=true。
    let music_btn = card_button_rect(card_rect_at(&d, 0, true, 0));
    let (mx, my) = center(music_btn);
    let u = d.on_click(mx, my);
    assert!(!u.is_empty());
    assert!(d.store.busy(), "点「安装」后应进入安装中");
    // 系统内置按钮不响应：切到已安装分区，点终端（slot0）右侧「系统内置」。
    let r2 = rail_center(&d, 2);
    d.on_pointer_move(r2.0, r2.1, false);
    let u = d.on_click(r2.0, r2.1);
    assert!(!u.is_empty());
    assert!(
        d.store.busy(),
        "切换分区不应打断音乐安装"
    );
    let term_btn = card_button_rect(card_rect_at(&d, 0, false, 0));
    let (tx, ty) = center(term_btn);
    d.on_pointer_move(tx, ty, false);
    assert_eq!(d.hover_rect_at(tx, ty), None, "系统内置按钮不可悬停/不可点");
    // 原地点击会把指针覆盖区重新标脏（用于刷新手形/箭头），所以不要求 Update 为空；
    // 但画面不应变化，且音乐安装继续。
    let before_builtin_click = render_full(&d);
    let _ = d.on_click(tx, ty);
    let after_builtin_click = render_full(&d);
    assert_eq!(
        before_builtin_click, after_builtin_click,
        "点系统内置按钮不应改变画面"
    );
    assert!(d.store.busy(), "音乐仍在后台安装");

    // 80ms 推进：进度增加并触发脏区重绘；到 1000 后转 Installed。
    let _ = d.tick(Some(0));
    // 注意 tick 已把 now_ms 置 0；第一次 80ms 节拍推进一次。
    assert!(!d.tick(Some(80_000)).is_empty(), "安装进度推进应返回软件中心脏区");
    assert!(d.store.busy());
    let mut guard = 0;
    while d.store.busy() && guard < 100 {
        let _ = d.tick(Some(80_000 * (guard as u64 + 2)));
        guard += 1;
    }
    assert!(!d.store.busy(), "安装应在有限步内完成");
    assert!(guard > 0 && guard < 100);

    // 完成后在「已安装」分区第 4 个位置（目录顺序保留：音乐排在文本编辑之后 → slot3），
    // 按钮变为「卸载」。
    let m_btn = card_button_rect(card_rect_at(&d, 3, false, 0));
    let (mx2, my2) = center(m_btn);
    d.on_pointer_move(mx2, my2, false);
    assert_eq!(
        d.hover_rect_at(mx2, my2),
        Some(m_btn),
        "音乐已安装后应显示可点的「卸载」按钮"
    );
    let before_uninstall = render_full(&d);
    let u = d.on_click(mx2, my2);
    assert!(!u.is_empty(), "点卸载应更新");
    assert!(!d.store.busy());
    let after_uninstall = render_full(&d);
    assert_ne!(
        before_uninstall, after_uninstall,
        "卸载后已安装分区画面应变化"
    );
    // 回推荐分区：音乐重新出现在 slot0 且按钮回到「安装」（点击会 busy）。
    let r0 = rail_center(&d, 0);
    d.on_click(r0.0, r0.1);
    let music_btn2 = card_button_rect(card_rect_at(&d, 0, true, 0));
    let (mx3, my3) = center(music_btn2);
    d.on_click(mx3, my3);
    assert!(d.store.busy(), "卸载后音乐应回到未安装并可再次安装");

    // 更新：切到更新分区，点浏览器（slot0）→ Updating；全部更新不存在禁用问题。
    let r3 = rail_center(&d, 3);
    d.on_click(r3.0, r3.1);
    let browser_btn = card_button_rect(card_rect_at(&d, 0, false, 0));
    let (bx, by) = center(browser_btn);
    d.on_click(bx, by);
    assert!(d.store.busy(), "浏览器更新应进入更新中");
    let mut now = 100_000u64;
    let mut guard = 0;
    while d.store.busy() && guard < 200 {
        now += 80_000;
        d.tick(Some(now));
        guard += 1;
    }
    assert!(!d.store.busy(), "更新应在有限步内完成");
    let _ = c;
}

#[test]
fn store_search_keyboard_esc_and_wheel_scroll() {
    let mut d = Desktop::new(1280, 800);
    open_store(&mut d);
    let base = render_full(&d);
    let (sx, sy) = search_center(&d);
    let u = d.on_click(sx, sy);
    assert!(!u.is_empty());
    assert!(d.store.search_focus(), "点搜索框应聚焦");
    for b in b"0.9.3" {
        let u = d.on_key(*b);
        assert!(!u.is_empty(), "输入 {:?} 应更新", *b as char);
    }
    assert!(d.store.search_focus());
    // 推荐分区没有匹配项 → 空态；画面与基准不同。
    let searched = render_full(&d);
    assert_ne!(base, searched, "搜索无结果应重绘为空态");
    // 切换「全部应用」：点侧栏会收起搜索焦点但保留查询，出现 5 个系统应用匹配。
    let r1 = rail_center(&d, 1);
    d.on_click(r1.0, r1.1);
    assert!(!d.store.search_focus(), "切换分区应收起搜索焦点");
    let all_filtered = render_full(&d);
    assert_ne!(searched, all_filtered, "全部应用下 0.9.3 应显示匹配卡片");
    // 再点搜索框 → Esc → 失焦并重绘。
    d.on_click(sx, sy);
    assert!(d.store.search_focus());
    let u = d.on_key(0x1B);
    assert!(!u.is_empty(), "Esc 应收起搜索焦点");
    assert!(!d.store.search_focus());
    // 清空查询：重新聚焦，5 次退格清掉 "0.9.3"。
    d.on_click(sx, sy);
    for _ in 0..5 {
        let u = d.on_key(0x08);
        assert!(!u.is_empty());
    }
    d.on_key(0x1B);
    assert!(!d.store.search_focus());
    let all_unfiltered = render_full(&d);
    assert_ne!(all_unfiltered, all_filtered, "清空搜索后应恢复 10 个条目");

    // 滚轮向下滚：全部分区 5 行超出视口，第一格滚轮应重绘。
    d.on_pointer_move(sx, sy, false);
    let u = d.on_wheel(-1);
    assert!(!u.is_empty(), "滚轮向下应滚动软件中心内容");
    let scrolled = render_full(&d);
    assert_ne!(all_unfiltered, scrolled, "滚动后卡片位置应变化");
    let u = d.on_wheel(-1);
    assert!(u.is_empty(), "已到最大滚动量时滚轮不再产生更新");
    // 键盘 ↑ 向上滚回顶部（或至少滚动）；PageDown 向下。
    let u = d.on_ui_key(aui_editor::UI_UP);
    assert!(!u.is_empty(), "方向键 ↑ 应向上滚动");
    let _ = render_full(&d);
    let u = d.on_ui_key(aui_editor::UI_PAGE_DOWN);
    assert!(!u.is_empty(), "PageDown 应向下翻页");
    let _ = render_full(&d);
    let u = d.on_ui_key(aui_editor::UI_PAGE_UP);
    assert!(!u.is_empty(), "PageUp 应向上翻页");
    let _ = render_full(&d);
}

#[test]
fn store_hover_cursor_and_partial_redraw_match_full() {
    let mut d = Desktop::new(1280, 800);
    d.tick(Some(0));
    open_store(&mut d);
    let mut buf = render_full(&d);

    // 悬停侧栏按钮 → hover_rect 与手形；离开 → 箭头。
    let rail1 = rail_center(&d, 1);
    let u = d.on_pointer_move(rail1.0, rail1.1, false);
    let c = content(&d);
    let rr = rail_rect(&d, 1);
    let bubble = rect(c.origin.x.0 + 72, rr.origin.y.0 + 8, c.w.0 - 72, 28);
    let expect_hover = rect(
        rr.origin.x.0.min(bubble.origin.x.0),
        rr.origin.y.0.min(bubble.origin.y.0),
        (rr.origin.x.0 + rr.w.0).max(bubble.origin.x.0 + bubble.w.0)
            - rr.origin.x.0.min(bubble.origin.x.0),
        (rr.origin.y.0 + rr.h.0).max(bubble.origin.y.0 + bubble.h.0)
            - rr.origin.y.0.min(bubble.origin.y.0),
    );
    assert_eq!(
        d.hover_rect_at(rail1.0, rail1.1),
        Some(expect_hover),
        "侧栏悬停脏区应同时覆盖按钮与右侧气泡"
    );
    apply_dirty_compare(&mut d, &mut buf, &u, "hover rail");
    let _ = render_full(&d);
    assert_eq!(d.cursor_shape(), CursorShape::Hand, "侧栏按钮悬停应为手形");
    // 推荐卡片的安装按钮也可悬停 → 手形。
    let music_btn = card_button_rect(card_rect_at(&d, 0, true, 0));
    let (mx, my) = center(music_btn);
    let u = d.on_pointer_move(mx, my, false);
    assert_eq!(d.hover_rect_at(mx, my), Some(music_btn));
    apply_dirty_compare(&mut d, &mut buf, &u, "hover install button");
    let _ = render_full(&d);
    assert_eq!(d.cursor_shape(), CursorShape::Hand, "可安装按钮悬停应为手形");

    // 点安装 → 进度条出现；每次 tick 局部重绘与全屏一致。
    let u = d.on_click(mx, my);
    apply_dirty_compare(&mut d, &mut buf, &u, "click install");
    assert!(d.store.busy());
    let mut now = 80_000u64;
    let mut guard = 0;
    while d.store.busy() && guard < 100 {
        now += 80_000;
        let u = d.tick(Some(now));
        if !u.is_empty() {
            apply_dirty_compare(&mut d, &mut buf, &u, "tick progress");
        }
        guard += 1;
    }
    assert!(!d.store.busy());

    // 切换已安装分区 → 悬停系统内置按钮仍是箭头，且 hover_rect=None。
    let rail2 = rail_center(&d, 2);
    let u = d.on_click(rail2.0, rail2.1);
    apply_dirty_compare(&mut d, &mut buf, &u, "click installed rail");
    let term_btn = card_button_rect(card_rect_at(&d, 0, false, 0));
    let (tx, ty) = center(term_btn);
    let _ = d.on_pointer_move(tx, ty, false);
    assert_eq!(d.hover_rect_at(tx, ty), None);
    let _ = render_full(&d);
    assert_eq!(
        d.cursor_shape(),
        CursorShape::Arrow,
        "禁用的「系统内置」按钮应显示箭头而非手形"
    );

    // 分类胶囊 + 全部应用 + 滚轮 + 键盘滚动都走脏区重绘对账。
    let chip4 = chip_center(&d, 4);
    let u = d.on_click(chip4.0, chip4.1);
    apply_dirty_compare(&mut d, &mut buf, &u, "click category");
    let rail1 = rail_center(&d, 1);
    let u = d.on_click(rail1.0, rail1.1);
    apply_dirty_compare(&mut d, &mut buf, &u, "click all rail");
    let chip0 = chip_center(&d, 0);
    let u = d.on_click(chip0.0, chip0.1);
    apply_dirty_compare(&mut d, &mut buf, &u, "click all category");
    d.on_pointer_move(content(&d).origin.x.0 + 300, content(&d).origin.y.0 + 250, false);
    let u = d.on_wheel(-1);
    apply_dirty_compare(&mut d, &mut buf, &u, "wheel down");
    let u = d.on_ui_key(aui_editor::UI_PAGE_UP);
    apply_dirty_compare(&mut d, &mut buf, &u, "page up");
    let u = d.on_ui_key(aui_editor::UI_PAGE_DOWN);
    apply_dirty_compare(&mut d, &mut buf, &u, "page down");
}

#[test]
fn store_empty_state_and_update_all_render() {
    let mut d = Desktop::new(1280, 800);
    open_store(&mut d);
    // 搜索一个不存在的 ASCII 查询，断言空态区域与之前不同。
    let base = render_full(&d);
    let (sx, sy) = search_center(&d);
    d.on_click(sx, sy);
    for b in b"zzz" {
        d.on_key(*b);
    }
    let empty = render_full(&d);
    assert_ne!(base, empty);
    // 退格清空并失焦。
    for _ in 0..3 {
        d.on_key(0x08);
    }
    d.on_key(0x1B);
    // 更新分区：点「全部更新」按钮（位于分类行最右，78×26）。
    let c = content(&d);
    let r3 = rail_center(&d, 3);
    d.on_click(r3.0, r3.1);
    let btn = rect(
        c.origin.x.0 + 80 + 682 - 78,
        c.origin.y.0 + 56,
        78,
        26,
    );
    let (bx, by) = center(btn);
    assert_eq!(d.hover_rect_at(bx, by), Some(btn));
    let before = render_full(&d);
    d.on_click(bx, by);
    assert!(d.store.busy(), "全部更新后两款可更新应用应进入更新中");
    let after = render_full(&d);
    assert_ne!(before, after);
}