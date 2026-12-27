//! ADR-881：ClamAV 风格安全中心（独立 crate `aui-security`）在 AUI 桌面里的接入验收。
//!
//! 覆盖：启动器第 15 项入口（下标 14）、1100×660 窗口几何与最小尺寸、六页渲染与
//! 局部脏区逐像素一致、桌面点击驱动的快速扫描/隔离/Esc 停止、滚轮与方向键滚动，
//! 以及软件中心卸载 → 立即关窗清状态 → 无法打开 → 重装 → 以全新状态再次打开的
//! 运行期安装/卸载往返。

use aui_core::Rect;
use aui_render::MemoryTarget;

use aui_security::{Hit, Page, ScanKind, ScanState};

use crate::{rect, App, CursorShape, Desktop, Update};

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

fn center(r: Rect) -> (u16, u16) {
    (r.origin.x.0 + r.w.0 / 2, r.origin.y.0 + r.h.0 / 2)
}

fn click_center(d: &mut Desktop, r: Rect) -> Update {
    let (x, y) = center(r);
    d.on_click(x, y)
}

fn open_security(d: &mut Desktop) {
    click_center(d, d.dock_item_rect(0));
    assert!(d.launcher_open);
    let tile = d.launcher_tile_rect(14);
    let u = click_center(d, tile);
    assert!(!u.is_empty(), "点启动器「安全中心」应打开窗口并关闭启动器");
    assert!(!d.launcher_open);
    assert_eq!(d.focused_app(), Some(App::Security));
    assert!(d.wins[App::Security.index()].open);
}

fn open_store(d: &mut Desktop) {
    click_center(d, d.dock_item_rect(0));
    assert!(d.launcher_open);
    let tile = d.launcher_tile_rect(13);
    let u = click_center(d, tile);
    assert!(!u.is_empty(), "点启动器「软件中心」应打开窗口并关闭启动器");
    assert!(!d.launcher_open);
    assert_eq!(d.focused_app(), Some(App::Store));
    assert!(d.wins[App::Store.index()].open);
}

fn content(d: &Desktop) -> Rect {
    d.content_rect(App::Security)
}

fn hit_rect(d: &Desktop, hit: Hit) -> Rect {
    d.security
        .control_rect(content(d), hit)
        .unwrap_or_else(|| panic!("缺少控件矩形 {hit:?}"))
}

fn click_hit(d: &mut Desktop, hit: Hit) -> Update {
    let r = hit_rect(d, hit);
    click_center(d, r)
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

fn update_covers(u: &Update, target: Rect) -> bool {
    let mut k = 0usize;
    while k < u.len() {
        if let Some(r) = u.get(k) {
            if rect_inside(target, r) {
                return true;
            }
        }
        k += 1;
    }
    false
}

/// 与 tests_store 一致的软件中心几何：已安装/推荐网格卡片与右侧按钮。
fn store_content(d: &Desktop) -> Rect {
    d.content_rect(App::Store)
}

fn store_rail_center(d: &Desktop, i: u16) -> (u16, u16) {
    let c = store_content(d);
    (c.origin.x.0 + 32, c.origin.y.0 + 34 + i * 52)
}

fn store_card_rect_at(d: &Desktop, slot: u16, banner: bool, scroll: u16) -> Rect {
    let c = store_content(d);
    let inner_x = c.origin.x.0 + 80;
    let inner_w = c.w.0 - 96;
    let card_w = (inner_w - 10) / 2;
    let grid_top = c.origin.y.0 as i32 + 92 - scroll as i32 + if banner { 100 } else { 0 };
    let row = (slot / 2) as i32;
    let x = inner_x + (slot % 2) * (card_w + 10);
    let y = (grid_top + row * 80) as u16;
    rect(x, y, card_w, 70)
}

fn store_card_button_rect(card: Rect) -> Rect {
    rect(
        card.origin.x.0 + card.w.0 - 12 - 78,
        card.origin.y.0 + 21,
        78,
        28,
    )
}

#[test]
fn security_launches_from_launcher_with_clamav_center_window_geometry() {
    let mut d = Desktop::new(1280, 800);
    assert!(!d.wins[App::Security.index()].open, "安全中心默认关闭");
    assert_eq!(App::Security.title(), "安全中心");
    assert_eq!(App::Security.index(), 12);
    assert_eq!(App::from_index(12), Some(App::Security));
    assert_eq!(crate::launcher_app(14), Some(App::Security));
    assert!(d.store.is_installed("安全中心"), "初始状态安全中心已安装");

    open_security(&mut d);
    assert_eq!(d.win_rect(App::Security), rect(90, 54, 1100, 660));
    assert_eq!(d.win_min_size(App::Security), (860, 600));
    let c = content(&d);
    assert_eq!(c, rect(91, 92, 1098, 621));

    // 六页导航 + 关键控件都落在内容区内，且 hover 命中返回同一矩形。
    for p in Page::ALL {
        let nav = hit_rect(&d, Hit::Nav(p));
        assert!(rect_inside(nav, c), "{p:?} 导航项越界：{nav:?}");
        let (nx, ny) = center(nav);
        d.on_pointer_move(nx, ny, false);
        assert_eq!(d.hover_rect_at(nx, ny), Some(nav), "{p:?} 导航项应可悬停");
        let u = d.security.hover_rect(c, nx, ny);
        assert_eq!(u, Some(nav));
    }
    // 悬停时桌面光标应为手形（SecurityCanvas::clickable 已登记的窗口命中）。
    let r = hit_rect(&d, Hit::Nav(Page::Scan));
    let (x, y) = center(r);
    d.on_pointer_move(x, y, false);
    let _ = render_full(&d);
    assert_eq!(d.cursor_shape(), CursorShape::Hand);
}

#[test]
fn security_all_pages_render_and_partial_redraw_matches_full() {
    let mut d = Desktop::new(1280, 800);
    open_security(&mut d);
    let c = content(&d);
    for p in Page::ALL {
        let u = click_hit(&mut d, Hit::Nav(p));
        assert!(!u.is_empty(), "切到 {p:?} 应返回脏区");
        let before = render_full(&d);
        let mut buf = before.clone();
        apply_dirty_compare(&mut d, &mut buf, &u, &format!("切页 {p:?}"));
        assert_eq!(d.security.page(), p);
        // 页面主画布非空（不是全白/全黑单色屏）。
        let px = |x: u16, y: u16| before[y as usize * 1280 + x as usize];
        let mut colors = std::collections::BTreeSet::new();
        let mut yy = c.origin.y.0;
        while yy < c.origin.y.0 + c.h.0 {
            let mut xx = c.origin.x.0;
            while xx < c.origin.x.0 + c.w.0 {
                colors.insert(px(xx, yy));
                xx += 7;
            }
            yy += 7;
        }
        assert!(colors.len() > 8, "{p:?} 页绘制颜色过少：{}", colors.len());
    }
    // 控件在不同页上命中矩形都在内容区内。
    let probe = [
        Hit::DashPrimary,
        Hit::DashSecondary,
        Hit::ScanProfile(ScanKind::Quick),
        Hit::ScanProfile(ScanKind::Full),
        Hit::ScanProfile(ScanKind::Custom),
    ];
    d.security.set_page(Page::Dashboard);
    for h in probe {
        let r = hit_rect(&d, h);
        assert!(rect_inside(r, c), "{h:?} 越界：{r:?}");
    }
    d.security.set_page(Page::Scan);
    let action = hit_rect(&d, Hit::ScanAction);
    assert!(rect_inside(action, c));
}

#[test]
fn security_quick_scan_from_dashboard_quarantines_and_ticks_over_desktop() {
    let mut d = Desktop::new(1280, 800);
    d.tick(Some(0));
    open_security(&mut d);
    let c = content(&d);
    let mut buf = render_full(&d);
    assert_eq!(d.security.page(), Page::Dashboard);
    assert_eq!(d.security.scan_state(), ScanState::Idle);

    // 桌面点击总览主按钮：启动快速扫描并跳到病毒扫描页。
    let primary = hit_rect(&d, Hit::DashPrimary);
    let u = click_center(&mut d, primary);
    assert!(!u.is_empty());
    assert_eq!(d.security.page(), Page::Scan);
    assert_eq!(d.security.scan_kind(), ScanKind::Quick);
    assert_eq!(d.security.scan_state(), ScanState::Scanning);
    apply_dirty_compare(&mut d, &mut buf, &u, "启动快速扫描");

    // 桌面 tick 按真实经过毫秒推进扫描（每次最多 250ms）。
    let mut now_us = 250_000u64;
    let mut guard = 0;
    while d.security.scan_state() == ScanState::Scanning && guard < 40 {
        let u = d.tick(Some(now_us));
        apply_dirty_compare(&mut d, &mut buf, &u, &format!("扫描推进 #{guard}"));
        now_us += 250_000;
        guard += 1;
    }
    assert!(guard > 0 && guard < 40, "快速扫描应在有限拍内完成");
    assert_eq!(d.security.scan_state(), ScanState::Done);
    assert_eq!(d.security.files_scanned(), 5);
    assert_eq!(d.security.pending_findings(), 1);
    assert_eq!(d.security.finding_len(), 1);
    assert_eq!(d.security.last_scan_kind(), Some(ScanKind::Quick));
    assert!(d.security.last_scan_completed());

    // 隔离唯一一条快速扫描发现：窗口内点击 → 隔离区 1 条、待处理 0 条。
    let q = hit_rect(&d, Hit::QuarantineFinding(0));
    let _ = d.on_pointer_move(q.origin.x.0 + q.w.0 / 2, q.origin.y.0 + q.h.0 / 2, false);
    let u = click_center(&mut d, q);
    assert!(!u.is_empty());
    apply_dirty_compare(&mut d, &mut buf, &u, "隔离第一条发现");
    assert_eq!(d.security.pending_findings(), 0);
    assert_eq!(d.security.quarantine_len(), 1);
    let _ = c;

    // 开始全盘扫描后按 Esc：桌面 on_key 路由到安全中心并停止扫描。
    let _ = click_hit(&mut d, Hit::Nav(Page::Dashboard));
    let _ = click_hit(&mut d, Hit::DashSecondary);
    assert_eq!(d.security.page(), Page::Scan);
    assert_eq!(d.security.scan_kind(), ScanKind::Full);
    assert_eq!(d.security.scan_state(), ScanState::Scanning);
    d.tick(Some(now_us + 180_000));
    now_us += 500_000;
    let u = d.on_key(0x1B);
    assert!(!u.is_empty(), "Esc 停止扫描应返回内容区脏区");
    assert_eq!(d.security.scan_state(), ScanState::Stopped);
    apply_dirty_compare(&mut d, &mut buf, &u, "Esc 停止扫描");
    let _ = now_us;
}

#[test]
fn security_wheel_and_ui_keys_scroll_logs_and_quarantine() {
    let mut d = Desktop::new(1280, 800);
    open_security(&mut d);
    let _ = click_hit(&mut d, Hit::Nav(Page::Logs));
    // 预置日志不足一屏：先做几次更新/扫描无法快速堆满；直接验证滚轮边界不越界。
    let c = content(&d);
    let before = render_full(&d);
    let _ = d.on_wheel(120);
    let _ = d.on_ui_key(aui_editor::UI_PAGE_DOWN);
    let _ = d.on_ui_key(aui_editor::UI_PAGE_UP);
    assert_eq!(d.security.log_scroll(), 0, "日志不足一屏时滚动应夹在 0");
    let after = render_full(&d);
    assert_eq!(before, after, "边界滚动不应改变画面");

    // 隔离区页面：没条目时滚轮同样保持 0；切回总览后 UI 键不误改扫描状态。
    let _ = click_hit(&mut d, Hit::Nav(Page::Quarantine));
    let _ = d.on_wheel(-120);
    assert_eq!(d.security.q_scroll(), 0);
    let _ = click_hit(&mut d, Hit::Nav(Page::Settings));
    let t = hit_rect(&d, Hit::Toggle(0));
    let u = click_center(&mut d, t);
    assert!(!u.is_empty());
    assert!(!d.security.realtime_on());

    // 滚轮正向/负向在日志页不 panic。
    let _ = click_hit(&mut d, Hit::Nav(Page::Logs));
    let px = c.origin.x.0 + c.w.0 / 2;
    let py = c.origin.y.0 + c.h.0 / 2;
    let _ = d.on_pointer_move(px, py, false);
    let _ = d.on_wheel(120);
    let _ = d.on_wheel(-120);
    let _ = render_full(&d);
}

#[test]
fn security_uninstall_from_store_closes_window_clears_state_and_reinstall_opens_fresh() {
    let mut d = Desktop::new(1280, 800);
    d.tick(Some(0));
    open_security(&mut d);
    // 改掉若干默认状态，证明卸载会清空而不是仅关窗。
    let _ = click_hit(&mut d, Hit::Nav(Page::Settings));
    let t = hit_rect(&d, Hit::Toggle(0));
    let _ = click_center(&mut d, t);
    assert!(!d.security.realtime_on());
    d.security.set_heuristic(2);
    assert_eq!(d.security.heuristic(), 2);
    let _ = click_hit(&mut d, Hit::Nav(Page::Scan));
    let _ = click_hit(&mut d, Hit::ScanAction);
    assert_eq!(d.security.scan_state(), ScanState::Scanning);

    // 打开软件中心（安全中心窗口留在后台），切到「已安装」分区。
    open_store(&mut d);
    assert!(d.wins[App::Security.index()].open);
    let r2 = store_rail_center(&d, 2);
    d.on_pointer_move(r2.0, r2.1, false);
    let _ = d.on_click(r2.0, r2.1);

    // 已安装分区初始顺序：终端/浏览器/文本编辑/相机/安全中心/磁盘工具 → 安全中心 slot 4。
    let sec_btn = store_card_button_rect(store_card_rect_at(&d, 4, false, 0));
    let (ux, uy) = center(sec_btn);
    d.on_pointer_move(ux, uy, false);
    assert_eq!(
        d.hover_rect_at(ux, uy),
        Some(sec_btn),
        "安全中心已安装时软件中心应显示可点的「卸载」按钮"
    );
    let closing_rect = d.win_dirty_rect(App::Security);
    let u = d.on_click(ux, uy);
    assert!(!u.is_empty(), "点卸载应更新桌面（含关闭安全中心窗口）");
    assert!(
        update_covers(&u, closing_rect),
        "卸载点击的脏区必须覆盖关闭前的安全中心窗口：{u:?} / {closing_rect:?}"
    );
    assert!(!d.store.is_installed("安全中心"), "卸载后安全中心应为未安装");
    assert!(!d.wins[App::Security.index()].open, "卸载后安全中心窗口应立即关闭");
    assert_ne!(d.focused_app(), Some(App::Security), "卸载后焦点不能留在安全中心");
    assert_eq!(d.focused_app(), Some(App::Store));
    // 状态已清空为全新初始值。
    assert_eq!(d.security.page(), Page::Dashboard);
    assert_eq!(d.security.scan_state(), ScanState::Idle);
    assert!(d.security.realtime_on());
    assert_eq!(d.security.heuristic(), 1);
    assert_eq!(d.security.quarantine_len(), 0);
    assert_eq!(d.security.finding_len(), 0);
    assert_eq!(d.security.daily_version(), 27560);

    // 卸载后启动器入口/外部打开都不能再打开安全中心：改开软件中心。
    let _ = d.on_key(0x1B);
    let u = d.open_app(App::Security);
    assert!(!u.is_empty());
    assert!(!d.wins[App::Security.index()].open, "未安装时不应打开安全中心窗口");
    assert_eq!(d.focused_app(), Some(App::Store), "未安装时打开安全中心应落到软件中心");
    assert_eq!(crate::launcher_app(14), Some(App::Security));

    // 软件中心回推荐分区：安全中心未安装，排在音乐之后 slot 1；点「安装」。
    let r0 = store_rail_center(&d, 0);
    d.on_pointer_move(r0.0, r0.1, false);
    let _ = d.on_click(r0.0, r0.1);
    let install_btn = store_card_button_rect(store_card_rect_at(&d, 1, true, 0));
    let (ix, iy) = center(install_btn);
    d.on_pointer_move(ix, iy, false);
    let u = d.on_click(ix, iy);
    assert!(!u.is_empty(), "点安全中心「安装」应进入安装中");
    assert!(d.store.busy(), "安全中心应进入安装中");
    assert!(!d.store.is_installed("安全中心"), "安装中不算已安装");
    assert!(!d.wins[App::Security.index()].open, "安装中不应自动打开安全中心");

    // 80ms 节拍推进到安装完成。
    let mut now_us = 80_000u64;
    let mut guard = 0;
    while d.store.busy() && guard < 100 {
        let _ = d.tick(Some(now_us));
        now_us += 80_000;
        guard += 1;
    }
    assert!(!d.store.busy(), "安全中心安装应在有限步内完成");
    assert!(guard > 0 && guard < 100);
    assert!(d.store.is_installed("安全中心"), "安装完成后恢复已安装");
    assert!(!d.wins[App::Security.index()].open, "安装完成不自动打开窗口");

    // 通过启动器再次打开：窗口正常打开，且是全新初始状态。
    open_security(&mut d);
    assert_eq!(d.security.page(), Page::Dashboard);
    assert_eq!(d.security.scan_state(), ScanState::Idle);
    assert!(d.security.realtime_on());
    assert_eq!(d.security.heuristic(), 1);
    assert_eq!(d.security.daily_version(), 27560);
    let _ = render_full(&d);
}
