//! ADR-846：Apple HIG 收口（空状态、窗口三点命中区）宿主验收。
//!
//! 单列文件，避免和并行编辑器改动的 `tests.rs` 尾部互相覆盖。

use aui_core::Rect;
use aui_render::MemoryTarget;

use crate::{
    accent_ink, rect, rgb, App, ConnSnapshot, Desktop, ServiceSnapshot, StartupSnapshot,
    MON_TAB_CONNS, MON_TAB_SERVICES, MON_TAB_STARTUP, T_BG2, T_BG3, T_CARD, T_TX2, T_TX3,
    WINDOW_DOT, WINDOW_DOT_LEFT, WINDOW_DOT_PITCH, WINDOW_TITLEBAR_H,
};

fn screen() -> Desktop {
    Desktop::new(1280, 800)
}

fn center(r: Rect) -> (u16, u16) {
    (r.origin.x.0 + r.w.0 / 2, r.origin.y.0 + r.h.0 / 2)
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

fn open_monitor(d: &mut Desktop) {
    let (x, y) = center(d.dock_item_rect(3));
    d.on_click(x, y);
}

fn click_monitor_tab(d: &mut Desktop, tab: u8) {
    let (x, y) = center(d.monitor_tab_rect(tab as usize));
    d.on_click(x, y);
}

fn count_color(buf: &[u32], area: Rect, color: u32) -> usize {
    let mut n = 0usize;
    let mut y = area.origin.y.0;
    while y < area.origin.y.0.saturating_add(area.h.0) {
        let mut x = area.origin.x.0;
        while x < area.origin.x.0.saturating_add(area.w.0) {
            if buf[y as usize * 1280 + x as usize] == color {
                n += 1;
            }
            x += 1;
        }
        y += 1;
    }
    n
}

fn count_not_color(buf: &[u32], area: Rect, color: u32) -> usize {
    let total = area.w.0 as usize * area.h.0 as usize;
    total.saturating_sub(count_color(buf, area, color))
}

/// 统计偏强调蓝的抗锯齿像素（图标描边带覆盖率，未必出现与 token 完全相等的满覆盖像素）。
fn count_accent_ish(buf: &[u32], area: Rect, w: u16) -> usize {
    let mut n = 0usize;
    let mut y = area.origin.y.0;
    while y < area.origin.y.0.saturating_add(area.h.0) {
        let mut x = area.origin.x.0;
        while x < area.origin.x.0.saturating_add(area.w.0) {
            let p = buf[y as usize * w as usize + x as usize];
            let r = (p >> 16) & 0xFF;
            let g = (p >> 8) & 0xFF;
            let b = p & 0xFF;
            if b >= 0x78 && b > r + 0x28 && b > g + 0x18
                && buf[y as usize * w as usize + x as usize] != rgb(T_BG3)
            {
                n += 1;
            }
            x += 1;
        }
        y += 1;
    }
    n
}

/// 空状态：列表 0 行时在列表区域中心绘制 48px 底圆、强调蓝图标、标题与提示。
fn assert_monitor_empty_state(d: &Desktop, label: &str) {
    let buf = render_full(d);
    let sw = d.screen().0;
    let bg2 = rgb(T_BG2);
    let bg3 = rgb(T_BG3);
    // 每个页签的列表矩形不同（连接/服务/启动是全宽列表，不是进程页左侧卡片），必须按当前页签取。
    let list = d.monitor_list_rect();
    let cx = list.origin.x.0 + list.w.0 / 2;
    let top = list.origin.y.0 + list.h.0 / 2 - 52;
    let icon_box = rect(cx.saturating_sub(12), top + 12, 24, 24);
    let circle_box = rect(cx.saturating_sub(24), top, 48, 48);
    let title_box = rect(cx.saturating_sub(160), top + 58, 320, 18);
    let hint_box = rect(cx.saturating_sub(200), top + 80, 400, 18);
    assert!(
        count_accent_ish(&buf, icon_box, sw) >= 20,
        "{label}空状态图标应使用强调蓝绘制: {}",
        count_accent_ish(&buf, icon_box, sw)
    );
    assert!(
        count_color(&buf, circle_box, bg3) >= 200,
        "{label}空状态应有 48px C_BG3 圆形底: {}",
        count_color(&buf, circle_box, bg3)
    );
    assert!(
        count_not_color(&buf, title_box, bg2) > 20,
        "{label}空状态标题不应为空"
    );
    assert!(
        count_not_color(&buf, hint_box, bg2) > 20,
        "{label}空状态提示不应为空"
    );
}

/// 空状态：列表 0 行时在列表区域中心绘制空状态图标、标题与提示，而不是只留表头空白。
#[test]
fn monitor_empty_lists_show_hig_empty_state() {
    let mut d = screen();
    open_monitor(&mut d);

    // 连接页：内核快照为空 → conn_visible_count()==0。
    let _ = d.apply_conn_snapshot(&ConnSnapshot::EMPTY);
    assert_eq!(d.monitor.conn_visible_count(), 0);
    click_monitor_tab(&mut d, MON_TAB_CONNS);
    assert_eq!(d.monitor.tab, MON_TAB_CONNS);
    assert_monitor_empty_state(&d, "连接");

    // 服务页：total=0 → service_count()==0。
    let u = d.apply_service_snapshot(&ServiceSnapshot { running_mask: 0, total: 0 });
    assert!(!u.is_empty());
    assert_eq!(d.monitor.service_count(), 0);
    click_monitor_tab(&mut d, MON_TAB_SERVICES);
    assert_eq!(d.monitor.tab, MON_TAB_SERVICES);
    assert_monitor_empty_state(&d, "服务");

    // 启动页：len=0 → startup_count()==0。
    let u = d.apply_startup_snapshot(&StartupSnapshot { active_mask: 0, len: 0 });
    assert!(!u.is_empty());
    assert_eq!(d.monitor.startup_count(), 0);
    click_monitor_tab(&mut d, MON_TAB_STARTUP);
    assert_eq!(d.monitor.tab, MON_TAB_STARTUP);
    assert_monitor_empty_state(&d, "启动");
}

/// 窗口左上三点：视觉仍 12px，命中区至少 20×20；点击视觉圆点外、命中区内仍能关闭。
#[test]
fn window_dot_hit_area_meets_hig_minimum_without_moving_visuals() {
    let mut d = screen();
    let fw = d.win_rect(App::Files);
    // slot：2=关闭（最左 x+12），0=最小化（x+32），1=最大化（x+52）。
    for (slot, offset) in [(2u8, 0u16), (0, 1), (1, 2)] {
        let r = d.caption_btn_rect(App::Files, slot);
        assert!(r.w.0 >= 20 && r.h.0 >= 20, "窗口圆点命中区应 ≥ 20×20: {r:?}");
        let dot_cx = fw.origin.x.0 + WINDOW_DOT_LEFT + offset * WINDOW_DOT_PITCH + WINDOW_DOT / 2;
        let dot_cy = fw.origin.y.0 + WINDOW_TITLEBAR_H / 2;
        assert_eq!(r.origin.x.0 + r.w.0 / 2, dot_cx, "命中区中心应与视觉圆点重合");
        assert_eq!(r.origin.y.0 + r.h.0 / 2, dot_cy, "命中区中心应与视觉圆点重合");
    }
    let close = d.caption_btn_rect(App::Files, 2);
    let (cx, cy) = center(close);
    // +9/+11 落在原 12×12 视觉圆点之外、新 20×24 命中区之内。
    d.on_click(cx + 9, cy + 11);
    assert!(!d.wins[App::Files.index()].open, "命中区外沿也应能点到关闭");
}

fn lum(c: u32) -> f64 {
    let r = ((c >> 16) & 0xFF) as f64 / 255.0;
    let g = ((c >> 8) & 0xFF) as f64 / 255.0;
    let b = (c & 0xFF) as f64 / 255.0;
    fn lin(v: f64) -> f64 {
        if v <= 0.03928 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
}

fn contrast(a: u32, b: u32) -> f64 {
    let l1 = lum(a);
    let l2 = lum(b);
    let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
    (hi + 0.05) / (lo + 0.05)
}

/// ADR-846：深色三级文字与四档强调色 ink/on-accent 在全部深色表面上 ≥ 4.5:1。
#[test]
fn dark_theme_text_and_accent_contrast_meet_wcag_aa() {
    let surfaces = [
        rgb(crate::T_BG0),
        rgb(crate::T_BG1),
        rgb(T_BG2),
        rgb(crate::T_BG3),
        rgb(T_CARD),
        rgb(0x28_31_42), // C_TILE
        rgb(crate::T_BTN),
        rgb(crate::T_BTN_HOVER),
    ];
    for fg in [rgb(crate::T_TX), rgb(T_TX2), rgb(T_TX3)] {
        for bg in surfaces {
            let ratio = contrast(fg, bg);
            assert!(
                ratio >= 4.5,
                "文字 0x{fg:06X} on 0x{bg:06X} 仅 {ratio:.2}:1，低于 4.5:1"
            );
        }
    }
    for accent in 0u8..4 {
        let ink = rgb(accent_ink(accent));
        for bg in surfaces {
            let ratio = contrast(ink, bg);
            assert!(
                ratio >= 4.5,
                "accent_ink({accent}) 0x{ink:06X} on 0x{bg:06X} 仅 {ratio:.2}:1"
            );
        }
        for fill in [rgb(crate::ACCENTS[accent as usize]), rgb(crate::ACCENT_DARKS[accent as usize])] {
            let ratio = contrast(crate::on_accent(accent), fill);
            assert!(
                ratio >= 4.5,
                "on_accent({accent}) on 0x{fill:06X} 仅 {ratio:.2}:1"
            );
        }
    }
}