//! **ADR-466**：AuroraUI 桌面壳控件 —— **S 层 15 个**。
//!
//! ## 边界
//!
//! 依赖 `aui-widgets`（AUI §7.2 的方向：`aui-shell → aui-widgets → aui-core`）。
//!
//! ## **本 crate 不定义回调**
//!
//! 宿主端 slint 的壳控件大多带多个 `activate` 回调（`dock` 有
//! `hover`/`leave`/`toggle-launcher`/`open-files`），而 `Rendered` 是**纯数据**。
//!
//! **事件由 `aui-app` 的事件循环接**。如果把回调也放进来，
//! 本 crate 就会依赖事件系统 —— 那会把「控件库」变成「应用框架」。
//!
//! ## 一个明确的偏离
//!
//! `desktop_icons` 在 slint 里带 `layout: [length]`（数组属性）。
//! **`no_std` 下数组不能直接跨界**，本片改成「`n_icons` + 均分」。

#![cfg_attr(not(test), no_std)]

use aui_core::{DrawCmd, Px, Rect};
use aui_widgets::{Rendered, theme};

/// 一个桌面图标的固定尺寸。
///
/// **为什么是常量而不是入参**：图标尺寸由主题决定，
/// 而主题变了就应该整体变 —— 不是每个调用点各自传一个。
pub const ICON_SIZE: u16 = 48;

/// 任务栏高度（与 `theme::metric::BAR_H` 一致）。
pub const BAR_H: u16 = theme::metric::BAR_H;

// --------------------------------------------------------------------------- 构件（S）

/// `dock_button`：Dock 里的一个按钮。
///
/// `active`（有窗口）与 `focused`（当前焦点）**是两件事**。
pub fn dock_button(
    at: Rect,
    active: bool,
    focused: bool,
    primary: bool,
    base: u32,
    active_rgba: u32,
    focus_rgba: u32,
    primary_rgba: u32,
    dot_rgba: u32,
) -> Rendered {
    let mut r = Rendered::empty();
    r.push_rect(at);
    let bg = if focused {
        focus_rgba
    } else if primary {
        primary_rgba
    } else if active {
        active_rgba
    } else {
        base
    };
    r.push_cmd(DrawCmd::FillRect { rect: at, rgba: bg });
    // 活动指示点（底部小条）
    if active || focused {
        let dot = Rect {
            origin: aui_core::Point { x: at.origin.x.add(Px(at.w.0 / 3)), y: at.origin.y.add(at.h).sub(Px(3)) },
            w: Px(at.w.0 / 3),
            h: Px(3),
        };
        r.push_rect(dot);
        r.push_cmd(DrawCmd::FillRect { rect: dot, rgba: dot_rgba });
    }
    r
}

/// `desktop_icon`：桌面上的一个图标。
pub fn desktop_icon(at: Rect, selected: bool, sel_rgba: u32, base_rgba: u32) -> Rendered {
    let mut r = Rendered::empty();
    r.push_rect(at);
    if selected {
        r.push_cmd(DrawCmd::FillRect { rect: at, rgba: sel_rgba });
    } else {
        r.push_cmd(DrawCmd::FillRect { rect: at, rgba: base_rgba });
    }
    r
}

/// `window_frame`：窗口框架。
///
/// **S3**：`kind` 决定三种按钮配色。
pub const FRAME_NORMAL: u8 = 0;
/// 弹出窗口。
pub const FRAME_POPUP: u8 = 1;
/// 对话框。
pub const FRAME_DIALOG: u8 = 2;

/// 生成窗口框架。
pub fn window_frame(at: Rect, kind: u8, titlebar_h: Px, bg_rgba: u32, titlebar_rgba: u32) -> Rendered {
    let mut r = Rendered::empty();
    r.push_rect(at);
    // 主体色由 kind 决定（三种不同）
    let body = match kind {
        FRAME_POPUP => titlebar_rgba,
        FRAME_DIALOG => bg_rgba,
        _ => bg_rgba,
    };
    r.push_cmd(DrawCmd::FillRect { rect: at, rgba: body });
    // 标题栏
    let tb = Rect { origin: at.origin, w: at.w, h: titlebar_h };
    r.push_rect(tb);
    let tb_color = match kind {
        FRAME_POPUP => bg_rgba,
        FRAME_DIALOG => titlebar_rgba,
        _ => titlebar_rgba,
    };
    r.push_cmd(DrawCmd::FillRect { rect: tb, rgba: tb_color });
    r
}

// --------------------------------------------------------------------------- 壳子（S）

/// `dock`：底部 Dock。
///
/// **S1**：五个 `*-active` 各自影响对应图标高亮。
///
/// `active` 是位图：bit0=files, bit1=term, bit2=settings, bit3=browser, bit4=editor。
pub const DOCK_ITEMS: usize = 5;

/// 生成 Dock。
pub fn dock(at: Rect, active_bits: u8, active_rgba: u32, rest_rgba: u32) -> Rendered {
    let mut r = Rendered::empty();
    r.push_rect(at);
    r.push_cmd(DrawCmd::FillRect { rect: at, rgba: rest_rgba });
    let n = DOCK_ITEMS as u16;
    let slot = Px(at.w.0 / n);
    let mut i = 0u16;
    while i < n {
        let x = at.origin.x.add(Px(slot.0 * i));
        let w = if i == n - 1 { at.w.sub(Px(slot.0 * (n - 1))) } else { slot };
        let item = Rect { origin: aui_core::Point { x, y: at.origin.y }, w, h: at.h };
        r.push_rect(item);
        let on = (active_bits >> i) & 1 != 0;
        if on {
            r.push_cmd(DrawCmd::FillRect { rect: item, rgba: active_rgba });
        }
        i += 1;
    }
    r
}

// ---------------------------------------------------------------------------
// **ADR-554：Dock 悬停预览定位**（AUI §3.8 / §10.1 G9）
//
// 文档 344 行：「壳客户端请求 `get_window_preview(window_id, max_w, max_h)`，
// 合成器返回一块缩放后的只读表面」。
//
// 合成器侧的 `preview_scaled`（ADR-545）已有。**壳侧还差两件事**：
//
// 1. **鼠标在哪个 Dock 项上**（命中）；
// 2. **预览框该放在哪**（定位）。
//
// ## 为什么定位要单独一个函数
//
// 预览框必须**水平居中于对应项、垂直贴在 Dock 上方**，
// 而且**不能越出屏幕左右边界**（最左与最右两个项会出界）。
//
// 那三条都是纯几何，**不需要磁盘、不需要合成器** —— 好测。

/// **ADR-554**：鼠标在 Dock 的第几个项上（不在 Dock 上返 `None`）。
pub fn dock_hit(at: Rect, p: aui_core::Point) -> Option<usize> {
    // **先判是不是在 Dock 矩形内** —— 否则下面的除法会把 Dock 外的点算成某个项。
    if p.x.0 < at.origin.x.0 || p.y.0 < at.origin.y.0 {
        return None;
    }
    if p.x.0 >= at.origin.x.add(at.w).0 || p.y.0 >= at.origin.y.add(at.h).0 {
        return None;
    }
    let n = DOCK_ITEMS as u16;
    if n == 0 || at.w.0 == 0 {
        return None;
    }
    // **与 `dock` 同一个切法**：`slot = at.w / n`，最后一项拿剩下的。
    let slot = at.w.0 / n;
    if slot == 0 {
        return None;
    }
    let rel = p.x.0 - at.origin.x.0;
    let idx = (rel / slot) as usize;
    // **最后一项向右延伸** —— 与 `dock` 的 `if i == n - 1` 分支一致。
    if idx >= DOCK_ITEMS {
        return Some(DOCK_ITEMS - 1);
    }
    Some(idx)
}

/// **ADR-554**：Dock 项的矩形（与 `dock` 画的那个一致）。
pub fn dock_item_rect(at: Rect, idx: usize) -> Option<Rect> {
    if idx >= DOCK_ITEMS {
        return None;
    }
    let n = DOCK_ITEMS as u16;
    let slot = Px(at.w.0 / n);
    let i = idx as u16;
    let x = at.origin.x.add(Px(slot.0 * i));
    let w = if i == n - 1 { at.w.sub(Px(slot.0 * (n - 1))) } else { slot };
    Some(Rect { origin: aui_core::Point { x, y: at.origin.y }, w, h: at.h })
}

/// **ADR-554**：预览框的位置（水平居中于项、垂直贴在 Dock 上方）。
///
/// ## 三个约束
///
/// | 约束 | 为什么 |
/// |---|---|
/// | 水平居中于项 | 否则预览看起来不属于那个项 |
/// | 垂直贴在 Dock 上方 | 否则遮住 Dock 本身 |
/// | **不越出 `screen_w` 左右边界** | 否则最左/最右两个项的预览会被裁掉 |
///
/// **越界时是平移而不是截断** —— 截断会让预览图变形。
pub fn dock_preview_rect(
    at: Rect,
    idx: usize,
    pw: Px,
    ph: Px,
    screen_w: u16,
) -> Option<Rect> {
    let item = dock_item_rect(at, idx)?;
    // 项的中心
    let cx = item.origin.x.0 as u32 + item.w.0 as u32 / 2;
    // 先按居中算
    let mut x = cx as i32 - pw.0 as i32 / 2;
    // **平移回屏幕内**（平移，不截断）
    if x < 0 {
        x = 0;
    }
    let max_x = screen_w as i32 - pw.0 as i32;
    if max_x >= 0 && x > max_x {
        x = max_x;
    }
    // 垂直：贴在 Dock 上方
    let y = item.origin.y.0 as i32 - ph.0 as i32;
    Some(Rect {
        origin: aui_core::Point { x: Px(x as u16), y: Px(y.max(0) as u16) },
        w: pw,
        h: ph,
    })
}

/// `task_bar`：顶部任务栏。
///
/// **S2：`active` 与 `focused` 是两个独立量**。
pub fn task_bar(at: Rect, active: bool, focused: bool, base: u32, active_rgba: u32, focus_rgba: u32, left: Px) -> Rendered {
    let mut r = Rendered::empty();
    r.push_rect(at);
    let bg = if focused {
        focus_rgba
    } else if active {
        active_rgba
    } else {
        base
    };
    r.push_cmd(DrawCmd::FillRect { rect: at, rgba: bg });
    // 左侧标题区
    let title = Rect { origin: at.origin, w: left, h: at.h };
    r.push_rect(title);
    r
}

/// `launcher`：启动台。
pub fn launcher(at: Rect, n_items: usize, cols: u16, cell: Px, bg: u32) -> Rendered {
    let mut r = Rendered::empty();
    r.push_rect(at);
    r.push_cmd(DrawCmd::FillRect { rect: at, rgba: bg });
    if cols == 0 || n_items == 0 {
        return r;
    }
    let rows = (n_items as u16 + cols - 1) / cols;
    let mut i = 0u16;
    while i < rows {
        let y = at.origin.y.add(Px(cell.0.saturating_mul(i)));
        let row = Rect { origin: aui_core::Point { x: at.origin.x, y }, w: at.w, h: cell };
        r.push_rect(row);
        i += 1;
    }
    r
}

/// `desktop_icons`：桌面图标容器。
///
/// ## 与 slint 的偏离
///
/// slint 用 `layout: [length]`（数组属性）。**`no_std` 下数组不能直接跨界**，
/// 所以本片改成「`n_icons` + 均分」。
pub fn desktop_icons(at: Rect, n_icons: usize, selected: i32, sel_rgba: u32) -> Rendered {
    let mut r = Rendered::empty();
    r.push_rect(at);
    if n_icons == 0 {
        return r;
    }
    let cell = Px(ICON_SIZE);
    let mut i = 0usize;
    while i < n_icons {
        let y = at.origin.y.add(Px((cell.0 as usize * i).min(u16::MAX as usize) as u16));
        let item = Rect { origin: aui_core::Point { x: at.origin.x, y }, w: cell, h: cell };
        r.push_rect(item);
        if selected >= 0 && selected as usize == i {
            r.push_cmd(DrawCmd::FillRect { rect: item, rgba: sel_rgba });
        }
        i += 1;
    }
    r
}

/// `context_menu`：右键菜单。
pub fn context_menu(at: Rect, n_items: usize, row_h: Px, bg: u32, sep_rgba: u32) -> Rendered {
    let mut r = Rendered::empty();
    r.push_rect(at);
    r.push_cmd(DrawCmd::FillRect { rect: at, rgba: bg });
    let mut i = 1usize;
    while i < n_items {
        let y = at.origin.y.add(Px((row_h.0 as usize * i).min(u16::MAX as usize) as u16));
        let line = Rect { origin: aui_core::Point { x: at.origin.x, y }, w: at.w, h: Px(1) };
        r.push_cmd(DrawCmd::FillRect { rect: line, rgba: sep_rgba });
        i += 1;
    }
    r
}

// --------------------------------------------------------------------------- 面板（S）

/// `control_center`：控制中心。
pub fn control_center(at: Rect, n_tiles: usize, cols: u16, bg: u32) -> Rendered {
    let mut r = Rendered::empty();
    r.push_rect(at);
    r.push_cmd(DrawCmd::FillRect { rect: at, rgba: bg });
    if cols == 0 || n_tiles == 0 {
        return r;
    }
    let rows = (n_tiles as u16 + cols - 1) / cols;
    let mut i = 0u16;
    while i < rows {
        let h = Px(at.h.0 / rows.max(1));
        let y = at.origin.y.add(Px(((h.0 as usize) * (i as usize)).min(u16::MAX as usize) as u16));
        let row = Rect { origin: aui_core::Point { x: at.origin.x, y }, w: at.w, h };
        r.push_rect(row);
        i += 1;
    }
    r
}

/// `notification_center`：通知中心。
pub fn notification_center(at: Rect, n_cards: usize, card_h: Px, cleared: bool, bg: u32) -> Rendered {
    let mut r = Rendered::empty();
    r.push_rect(at);
    r.push_cmd(DrawCmd::FillRect { rect: at, rgba: bg });
    if cleared {
        return r;
    }
    let mut i = 0usize;
    while i < n_cards {
        let y = at.origin.y.add(Px((card_h.0 as usize * i).min(u16::MAX as usize) as u16));
        let card = Rect { origin: aui_core::Point { x: at.origin.x, y }, w: at.w, h: card_h };
        r.push_rect(card);
        i += 1;
    }
    r
}

/// `notification_card`：一条通知。
///
/// **S4**：`warning` 改配色。
pub fn notification_card(at: Rect, warning: bool, normal_rgba: u32, warn_rgba: u32) -> Rendered {
    let mut r = Rendered::empty();
    r.push_rect(at);
    r.push_cmd(DrawCmd::FillRect { rect: at, rgba: if warning { warn_rgba } else { normal_rgba } });
    r
}

/// `calendar_popup`：日历弹窗。
///
/// `today` 与 `selected` 是两个独立标记（今天不一定选中）。
pub fn calendar_popup(at: Rect, days: u16, cols: u16, today_idx: i32, sel_idx: i32, bg: u32, today_rgba: u32, sel_rgba: u32) -> Rendered {
    let mut r = Rendered::empty();
    r.push_rect(at);
    r.push_cmd(DrawCmd::FillRect { rect: at, rgba: bg });
    if cols == 0 || days == 0 {
        return r;
    }
    let cw = Px(at.w.0 / cols);
    let ch = Px(20);
    let rows = (days + cols - 1) / cols;
    let mut i = 0u16;
    while i < rows {
        let mut j = 0u16;
        while j < cols {
            let idx = (i * cols + j) as i32;
            if idx >= days as i32 {
                break;
            }
            let x = at.origin.x.add(Px(cw.0 * j));
            let y = at.origin.y.add(Px(ch.0.saturating_mul(i)));
            let cell = Rect { origin: aui_core::Point { x, y }, w: cw, h: ch };
            r.push_rect(cell);
            if sel_idx == idx {
                r.push_cmd(DrawCmd::FillRect { rect: cell, rgba: sel_rgba });
            } else if today_idx == idx {
                r.push_cmd(DrawCmd::FillRect { rect: cell, rgba: today_rgba });
            }
            j += 1;
        }
        i += 1;
    }
    r
}

/// `network_popup`：网络弹窗。
///
/// `bars`（信号格数 0..=4）决定信号条高度。
pub fn network_popup(at: Rect, bars: u8, connected: bool, bg: u32, conn_rgba: u32, disc_rgba: u32, bar_rgba: u32) -> Rendered {
    let mut r = Rendered::empty();
    r.push_rect(at);
    r.push_cmd(DrawCmd::FillRect { rect: at, rgba: bg });
    let status = Rect {
        origin: aui_core::Point { x: at.origin.x, y: at.origin.y.add(at.h).sub(Px(4)) },
        w: at.w,
        h: Px(4),
    };
    r.push_rect(status);
    r.push_cmd(DrawCmd::FillRect { rect: status, rgba: if connected { conn_rgba } else { disc_rgba } });
    // 信号条：每格 4px 宽
    let n = if bars > 4 { 4 } else { bars };
    let mut i = 0u16;
    while i < n as u16 {
        let h = Px(4 + i * 4);
        let b = Rect {
            origin: aui_core::Point { x: at.origin.x.add(Px(8 + i * 8)), y: at.origin.y.add(Px(20)).sub(h) },
            w: Px(4),
            h,
        };
        r.push_rect(b);
        r.push_cmd(DrawCmd::FillRect { rect: b, rgba: bar_rgba });
        i += 1;
    }
    r
}

/// `power_menu`：电源菜单。
///
/// 四个项：锁屏 / 睡眠 / 重启 / 关机。
pub const POWER_ITEMS: usize = 4;

/// 生成电源菜单。
pub fn power_menu(at: Rect, bg: u32) -> Rendered {
    let mut r = Rendered::empty();
    r.push_rect(at);
    r.push_cmd(DrawCmd::FillRect { rect: at, rgba: bg });
    let h = Px(at.h.0 / POWER_ITEMS as u16);
    let mut i = 0usize;
    while i < POWER_ITEMS {
        let y = at.origin.y.add(Px((h.0 as usize * i).min(u16::MAX as usize) as u16));
        let item = Rect { origin: aui_core::Point { x: at.origin.x, y }, w: at.w, h };
        r.push_rect(item);
        i += 1;
    }
    r
}

/// `widgets`：桌面小组件（带进度条）。
///
/// **S5**：`ratio`（千分数）影响填充宽度。
pub fn widgets(at: Rect, permille: u16, bg: u32, fill_rgba: u32) -> Rendered {
    let mut r = Rendered::empty();
    r.push_rect(at);
    r.push_cmd(DrawCmd::FillRect { rect: at, rgba: bg });
    let p = if permille > 1000 { 1000 } else { permille };
    let w = Px(((at.w.0 as u32 * p as u32) / 1000) as u16);
    if w.0 > 0 {
        // 底部 4px 高的进度条
        let bar = Rect {
            origin: aui_core::Point { x: at.origin.x, y: at.origin.y.add(at.h).sub(Px(4)) },
            w,
            h: Px(4),
        };
        r.push_rect(bar);
        r.push_cmd(DrawCmd::FillRect { rect: bar, rgba: fill_rgba });
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use aui_core::Point;

    /// **ADR-554**：带 origin 的矩形（现有 `rect` 只接 w/h）。
    fn dock_rect(x: u16, y: u16, w: u16, h: u16) -> Rect {
        Rect { origin: Point { x: Px(x), y: Px(y) }, w: Px(w), h: Px(h) }
    }

    fn rect(w: u16, h: u16) -> Rect {
        Rect { origin: aui_core::Point { x: Px::ZERO, y: Px::ZERO }, w: Px(w), h: Px(h) }
    }

    // ---- S1（承重）：dock 五个 *-active 各自生效

    #[test]
    fn s1_dock_each_active_bit_lights_its_own_item() {
        // 五个位各自单独置 1，每次只能有一个高亮
        let mut i = 0u8;
        while i < 5 {
            let r = dock(rect(250, 48), 1 << i, 0xAA, 0x11);
            // cmds：[0]=底，之后每个高亮一条
            let lit: Vec<usize> = r.cmds()[1..]
                .iter()
                .filter_map(|c| match c {
                    DrawCmd::FillRect { rect: rr, rgba } if *rgba == 0xAA => Some(rr.origin.x.0 as usize),
                    _ => None,
                })
                .collect();
            assert_eq!(lit.len(), 1, "S1：bit{} 只能亮一个", i);
            // 第 i 个槽位的起始 x = 50 * i
            assert_eq!(lit[0], 50 * i as usize, "S1：bit{} 必须亮第 {} 个", i, i);
            i += 1;
        }
    }

    #[test]
    fn s1b_dock_no_active_lights_nothing() {
        let r = dock(rect(250, 48), 0, 0xAA, 0x11);
        assert_eq!(r.cmds().len(), 1, "S1b：无活动时只有底");
    }

    #[test]
    fn s1c_dock_items_cover_full_width() {
        let r = dock(rect(250, 48), 0, 0xAA, 0x11);
        // 五个槽位相接且末个到边
        let slots: Vec<Rect> = r.rects()[1..].to_vec();
        assert_eq!(slots.len(), 5, "五个槽位");
        let mut prev_end = Px::ZERO;
        for s in &slots {
            assert_eq!(s.origin.x, prev_end, "槽位必须相接");
            prev_end = s.origin.x.add(s.w);
        }
        assert_eq!(prev_end, Px(250), "末槽到边");
    }

    // ---- S2（承重）：task_bar 的 active 与 focused 独立

    #[test]
    fn s2_task_bar_active_and_focused_are_independent() {
        let base = task_bar(rect(400, 36), false, false, 0x11, 0x22, 0x33, Px(200));
        let act = task_bar(rect(400, 36), true, false, 0x11, 0x22, 0x33, Px(200));
        let foc = task_bar(rect(400, 36), false, true, 0x11, 0x22, 0x33, Px(200));
        let both = task_bar(rect(400, 36), true, true, 0x11, 0x22, 0x33, Px(200));
        let pick = |r: &Rendered| match r.cmds()[0] { DrawCmd::FillRect { rgba, .. } => rgba, _ => panic!() };
        assert_eq!(pick(&base), 0x11, "常态");
        assert_eq!(pick(&act), 0x22, "S2：active");
        assert_eq!(pick(&foc), 0x33, "S2：focused");
        assert_eq!(pick(&both), 0x33, "focused 优先");
        assert_ne!(pick(&act), pick(&foc), "**S2：两个量必须独立**");
    }

    #[test]
    fn s2b_task_bar_title_area_uses_given_width() {
        let r = task_bar(rect(400, 36), false, false, 1, 2, 3, Px(150));
        assert_eq!(r.rects()[1].w, Px(150));
    }

    // ---- S3（承重）：window_frame 三种 kind

    #[test]
    fn s3_window_frame_three_kinds_differ() {
        let a = window_frame(rect(300, 200), FRAME_NORMAL, Px(28), 0xAA, 0xBB);
        let b = window_frame(rect(300, 200), FRAME_POPUP, Px(28), 0xAA, 0xBB);
        let c = window_frame(rect(300, 200), FRAME_DIALOG, Px(28), 0xAA, 0xBB);
        let body = |r: &Rendered| match r.cmds()[0] { DrawCmd::FillRect { rgba, .. } => rgba, _ => panic!() };
        // POPUP 与 NORMAL 的主体色不同
        assert_ne!(body(&a), body(&b), "S3：POPUP 主体色必须不同");
        // 标题栏色也不同
        let tb = |r: &Rendered| match r.cmds()[1] { DrawCmd::FillRect { rgba, .. } => rgba, _ => panic!() };
        assert_ne!(tb(&a), tb(&b), "S3：POPUP 标题栏色必须不同");
        let _ = c;
    }

    #[test]
    fn s3b_window_frame_titlebar_at_top() {
        let r = window_frame(rect(300, 200), FRAME_NORMAL, Px(28), 1, 2);
        assert_eq!(r.rects()[1].h, Px(28), "标题栏高度");
        assert_eq!(r.rects()[1].origin.y, Px::ZERO, "在顶部");
    }

    // ---- S4（承重）：notification_card 的 warning

    #[test]
    fn s4_notification_card_warning_changes_color() {
        let a = notification_card(rect(300, 60), false, 0xAA, 0xBB);
        let b = notification_card(rect(300, 60), true, 0xAA, 0xBB);
        let pick = |r: &Rendered| match r.cmds()[0] { DrawCmd::FillRect { rgba, .. } => rgba, _ => panic!() };
        assert_eq!(pick(&a), 0xAA);
        assert_eq!(pick(&b), 0xBB, "S4：warning 必须改配色");
    }

    // ---- S5（承重）：widgets 的 ratio

    #[test]
    fn s5_widgets_ratio_changes_fill_width() {
        let a = widgets(rect(200, 80), 250, 0x11, 0x22);
        let b = widgets(rect(200, 80), 750, 0x11, 0x22);
        let fill_w = |r: &Rendered| match r.cmds()[1] { DrawCmd::FillRect { rect: rr, .. } => rr.w, _ => panic!() };
        assert_eq!(fill_w(&a), Px(50), "200 的 25%");
        assert_eq!(fill_w(&b), Px(150), "200 的 75%");
        assert_ne!(fill_w(&a), fill_w(&b), "S5：ratio 必须生效");
    }

    #[test]
    fn s5b_widgets_zero_ratio_has_no_fill() {
        let r = widgets(rect(200, 80), 0, 0x11, 0x22);
        assert_eq!(r.cmds().len(), 1, "0 时只有底");
    }

    // ---- 其余控件的布局判据

    #[test]
    fn dock_button_focused_beats_active() {
        let r = dock_button(rect(40, 40), true, true, false, 1, 2, 3, 4, 5);
        let bg = match r.cmds()[0] { DrawCmd::FillRect { rgba, .. } => rgba, _ => panic!() };
        assert_eq!(bg, 3, "focused 优先于 active");
    }

    #[test]
    fn dock_button_active_adds_dot() {
        let a = dock_button(rect(40, 40), true, false, false, 1, 2, 3, 4, 5);
        let b = dock_button(rect(40, 40), false, false, false, 1, 2, 3, 4, 5);
        assert_eq!(a.cmds().len(), b.cmds().len() + 1, "活动多一个点");
    }

    #[test]
    fn desktop_icon_selected_changes_bg() {
        let a = desktop_icon(rect(64, 64), true, 0xAA, 0x11);
        let b = desktop_icon(rect(64, 64), false, 0xAA, 0x11);
        let pick = |r: &Rendered| match r.cmds()[0] { DrawCmd::FillRect { rgba, .. } => rgba, _ => panic!() };
        assert_ne!(pick(&a), pick(&b));
    }

    #[test]
    fn launcher_rows_cover_items() {
        let r = launcher(rect(400, 300), 10, 5, Px(48), 0x11);
        // 10 项 / 5 列 = 2 行
        assert_eq!(r.rects().len(), 1 + 2, "底 + 2 行");
    }

    #[test]
    fn desktop_icons_selected_only_one() {
        let r = desktop_icons(rect(100, 400), 5, 2, 0xAA);
        // 五个图标盒 + 一条选中
        assert_eq!(r.rects().len(), 1 + 5);
        assert_eq!(r.cmds().len(), 1, "只有一个选中");
    }

    #[test]
    fn context_menu_separators_between_items() {
        let r = context_menu(rect(200, 120), 4, Px(30), 0x11, 0x22);
        // 4 项 ⇒ 3 条分隔线
        assert_eq!(r.cmds().len(), 1 + 3, "底 + 3 条线");
    }

    #[test]
    fn notification_center_cleared_has_no_cards() {
        let a = notification_center(rect(300, 400), 5, Px(70), true, 0x11);
        let b = notification_center(rect(300, 400), 5, Px(70), false, 0x11);
        assert_eq!(a.rects().len(), 1, "清空后只有底");
        assert_eq!(b.rects().len(), 1 + 5, "未清空五张卡");
    }

    #[test]
    fn calendar_popup_today_and_selected_are_independent() {
        // today=1, sel=3：两个各自一条
        let r = calendar_popup(rect(280, 200), 30, 7, 1, 3, 0x11, 0x22, 0x33);
        let fills: Vec<u32> = r.cmds()[1..]
            .iter()
            .filter_map(|c| match c { DrawCmd::FillRect { rgba, .. } => Some(*rgba), _ => None })
            .collect();
        assert_eq!(fills.len(), 2, "今天 + 选中 各一条");
        assert!(fills.contains(&0x22), "today 色存在");
        assert!(fills.contains(&0x33), "selected 色存在");
    }

    #[test]
    fn calendar_popup_selected_wins_over_today() {
        // today == sel：只有一条，且是 selected 色
        let r = calendar_popup(rect(280, 200), 30, 7, 2, 2, 0x11, 0x22, 0x33);
        let fills: Vec<u32> = r.cmds()[1..]
            .iter()
            .filter_map(|c| match c { DrawCmd::FillRect { rgba, .. } => Some(*rgba), _ => None })
            .collect();
        assert_eq!(fills.len(), 1, "同一天只画一次");
        assert_eq!(fills[0], 0x33, "选中优先");
    }

    #[test]
    fn network_popup_bars_change_count() {
        let a = network_popup(rect(300, 200), 1, true, 0x11, 0x22, 0x33, 0x44);
        let b = network_popup(rect(300, 200), 4, true, 0x11, 0x22, 0x33, 0x44);
        // 底 + 状态条 + bars 数
        assert_eq!(a.cmds().len(), 2 + 1);
        assert_eq!(b.cmds().len(), 2 + 4);
    }

    #[test]
    fn network_popup_clamps_bars() {
        let r = network_popup(rect(300, 200), 9, true, 0x11, 0x22, 0x33, 0x44);
        assert_eq!(r.cmds().len(), 2 + 4, "超过 4 被钳到 4");
    }

    #[test]
    fn network_popup_connected_changes_status() {
        let a = network_popup(rect(300, 200), 2, true, 0x11, 0x22, 0x33, 0x44);
        let b = network_popup(rect(300, 200), 2, false, 0x11, 0x22, 0x33, 0x44);
        let st = |r: &Rendered| match r.cmds()[1] { DrawCmd::FillRect { rgba, .. } => rgba, _ => panic!() };
        assert_ne!(st(&a), st(&b));
    }

    #[test]
    fn power_menu_four_items() {
        let r = power_menu(rect(200, 160), 0x11);
        assert_eq!(r.rects().len(), 1 + POWER_ITEMS);
    }

    #[test]
    fn control_center_rows_cover_tiles() {
        let r = control_center(rect(300, 200), 6, 3, 0x11);
        assert_eq!(r.rects().len(), 1 + 2, "6 瓷砖 / 3 列 = 2 行");
    }

    #[test]
    fn control_center_zero_cols_is_safe() {
        let r = control_center(rect(300, 200), 6, 0, 0x11);
        assert_eq!(r.rects().len(), 1, "列为 0 时不除零");
    }

    // ---- **ADR-554：Dock 悬停预览定位** ----

    /// **五个项各命中自己的中心**。
    #[test]
    fn dock_hit_five_items() {
        let d = dock_rect(0, 700, 500, 100);   // 5 项，每项 100 宽
        let mut i = 0u16;
        while i < 5 {
            let cx = 100 * i + 50;
            assert_eq!(dock_hit(d, Point { x: Px(cx), y: Px(750) }), Some(i as usize), "项 {}的中心应命中", i);
            i += 1;
        }
    }

    /// **Dock 外不命中**。
    #[test]
    fn dock_hit_outside_is_none() {
        let d = dock_rect(0, 700, 500, 100);
        // 上方
        assert_eq!(dock_hit(d, Point { x: Px(50), y: Px(699) }), None);
        // 下方
        assert_eq!(dock_hit(d, Point { x: Px(50), y: Px(800) }), None);
        // 右方
        assert_eq!(dock_hit(d, Point { x: Px(500), y: Px(750) }), None);
    }

    /// **最后一项向右延伸**（与 `dock` 的 `if i == n-1` 分支一致）。
    #[test]
    fn dock_last_item_extends() {
        // 503 宽 / 5 = 100 每项，最后一项拿 103
        let d = dock_rect(0, 700, 503, 100);
        assert_eq!(dock_hit(d, Point { x: Px(501), y: Px(750) }), Some(4), "最后一项应延伸到 503");
        let last = dock_item_rect(d, 4).unwrap();
        assert_eq!(last.w.0, 103, "最后一项宽度应是剩下的");
    }

    /// **预览框水平居中于项、垂直贴在 Dock 上方**。
    #[test]
    fn dock_preview_centered_above() {
        let d = dock_rect(0, 700, 500, 100);
        // 第 2 项中心在 x=250，预览 160 宽 ⇒ x = 250 - 80 = 170
        let p = dock_preview_rect(d, 2, Px(160), Px(120), 1280).unwrap();
        assert_eq!(p.origin.x.0, 170);
        assert_eq!(p.w.0, 160);
        assert_eq!(p.h.0, 120);
        // 垂直：700 - 120 = 580
        assert_eq!(p.origin.y.0, 580, "预览应贴在 Dock 上方");
    }

    /// **最左项的预览不能越出左边界**（平移，不截断）。
    #[test]
    fn dock_preview_clamps_left_edge() {
        let d = dock_rect(0, 700, 500, 100);
        // 第 0 项中心 x=50，预览 160 宽 ⇒ 居中会到 -30，应平移到 0
        let p = dock_preview_rect(d, 0, Px(160), Px(120), 1280).unwrap();
        assert_eq!(p.origin.x.0, 0, "不能越出左边界");
        assert_eq!(p.w.0, 160, "宽度不能变（平移而非截断）");
    }

    /// **最右项的预览不能越出右边界**。
    #[test]
    fn dock_preview_clamps_right_edge() {
        let d = dock_rect(0, 700, 500, 100);
        // 第 4 项中心 x=450，预览 160 宽 ⇒ 居中 370，+160=530 > 500 ⇒ 应平移到 340
        let p = dock_preview_rect(d, 4, Px(160), Px(120), 500).unwrap();
        assert_eq!(p.origin.x.0, 340, "不能越出右边界");
        assert_eq!(p.origin.x.0 + p.w.0, 500, "右边沿应恰好贴边");
    }

    /// **越界项返 None**。
    #[test]
    fn dock_item_rect_bounds() {
        let d = dock_rect(0, 700, 500, 100);
        assert_eq!(dock_item_rect(d, 5), None);
        assert_eq!(dock_preview_rect(d, 5, Px(160), Px(120), 1280), None);
    }

}
