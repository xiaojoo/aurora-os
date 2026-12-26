//! ADR-842：任务监视器「进程表」与历史页「最新的进程」卡片面板验收。

use aui_core::Rect;
use aui_render::MemoryTarget;

use crate::{
    rect, rgb, Desktop, MON_TAB_ABOUT, MON_TAB_COMPONENTS, MON_TAB_CONNS, MON_TAB_HIST, MON_TAB_PERF,
    MON_TAB_PROCS, MON_TAB_SERVICES, MON_TAB_SETTINGS, MON_TAB_STARTUP,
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

fn px(buf: &[u32], x: u16, y: u16) -> u32 {
    buf[y as usize * 1280 + x as usize]
}

fn open_monitor(d: &mut Desktop) {
    let r = d.dock_item_rect(3);
    d.on_click(r.origin.x.0 + r.w.0 / 2, r.origin.y.0 + r.h.0 / 2);
}

fn center(r: Rect) -> (u16, u16) {
    (r.origin.x.0 + r.w.0 / 2, r.origin.y.0 + r.h.0 / 2)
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

fn assert_card_edges(buf: &[u32], card: Rect, name: &str) {
    let bg2 = rgb(crate::T_BG2);
    let line = rgb(crate::T_LINE);
    // ADR-844：整页背景已是 C_BG2，卡片与背景同色；卡面内部保持 T_BG2。
    assert_eq!(
        px(buf, card.origin.x.0 + 4, card.origin.y.0 + card.h.0 / 2),
        bg2,
        "{name} 内部应为卡片底色 T_BG2"
    );
    // 顶边中点 1px 描边为 C_LINE。
    assert_eq!(
        px(buf, card.origin.x.0 + card.w.0 / 2, card.origin.y.0),
        line,
        "{name} 顶边应有 1px 卡片描边 T_LINE"
    );
    // 左上角外缘应为背景底色（10px 圆角未画到角点）。
    assert_eq!(
        px(buf, card.origin.x.0, card.origin.y.0),
        bg2,
        "{name} 左上角应保留 10px 圆角"
    );
    // 底边同样有描边（1px 环带在末行有半覆盖率，与底色混合，因此只断言它不同于背景底色）。
    let bottom = px(buf, card.origin.x.0 + card.w.0 / 2, card.origin.y.0 + card.h.0 - 1);
    assert_ne!(bottom, bg2, "{name} 底边应保留卡片描边");
    assert_ne!(bottom, rgb(crate::T_CARD), "{name} 底边应为描边混色而非 C_CARD 底板");
}

#[test]
fn monitor_proc_table_fills_full_width_and_side_panel_is_removed() {
    let mut d = Desktop::new(1280, 800);
    open_monitor(&mut d);
    let _ = d.on_pointer_move(5, 5, false);
    let buf = render_full(&d);
    if let Ok(path) = std::env::var("AUI_CARD_DUMP") {
        dump_ppm(&format!("{path}-procs.ppm"), &buf, 1280, 800);
    }
    let body = d.monitor_body_rect();
    let card = d.monitor_proc_card_rect();
    let gpu = d.monitor_proc_gauge_rect(4);
    assert!(card.w.0 > 400 && card.h.0 > 300, "宽布局进程表卡片应有足够尺寸");
    // ADR-847：删除本机配置 / 操作提示整栏，进程表卡片铺满正文宽度并与仪表卡右缘对齐。
    assert_eq!(card.origin.x.0, body.origin.x.0, "进程表卡片左缘应贴正文左缘");
    assert_eq!(card.w.0, body.w.0, "进程表卡片应铺满正文宽度（不再给本机配置留位）");
    assert_eq!(card.origin.x.0 + card.w.0, gpu.origin.x.0 + gpu.w.0, "进程表卡片右缘应与 GPU 卡片右缘对齐");
    assert_eq!(card.origin.y.0, body.origin.y.0 + 72, "进程表卡片应位于五张仪表卡下方");

    // ADR-843 / ADR-844：进程表卡片不再单独铺底色，且整个界面背景已统一为 C_BG2，
    // 卡内、卡下页脚带与卡片间隙都透出同一 C_BG2 背景。
    let card_bg = rgb(crate::T_BG2);
    let line = rgb(crate::T_LINE);
    assert_eq!(
        px(&buf, card.origin.x.0 + 4, card.origin.y.0 + card.h.0 / 2),
        card_bg,
        "进程表卡片内边距应透出界面背景 T_BG2，不得再铺 C_CARD 底板"
    );
    assert_eq!(
        px(&buf, card.origin.x.0 + 30, card.origin.y.0 + card.h.0 - 20),
        card_bg,
        "进程表空白区应透出界面背景 T_BG2"
    );
    assert_eq!(
        px(&buf, card.origin.x.0 + card.w.0 / 2, card.origin.y.0),
        line,
        "进程表卡片顶边应保留 1px 描边 T_LINE"
    );
    assert_eq!(
        px(&buf, card.origin.x.0, card.origin.y.0),
        card_bg,
        "进程表卡片左上角应保留圆角且不得铺底色"
    );
    let bottom = px(&buf, card.origin.x.0 + card.w.0 / 2, card.origin.y.0 + card.h.0 - 1);
    assert_ne!(bottom, card_bg, "进程表卡片底边应保留描边而非界面背景");
    assert_ne!(
        bottom,
        rgb(crate::T_CARD),
        "进程表卡片底边不应再出现 C_CARD 底板"
    );
    // 旧本机配置栏所在区域现在位于进程表卡片内部，不再出现独立的栏位描边/提示卡。
    let old_side_x = body.origin.x.0 + body.w.0 - 242;
    assert!(
        old_side_x > card.origin.x.0 && old_side_x < card.origin.x.0 + card.w.0 - 100,
        "旧侧栏区域应被进程表卡片铺满"
    );
    assert_eq!(
        px(&buf, old_side_x, card.origin.y.0 + card.h.0 - 2),
        card_bg,
        "旧本机配置栏底部不应再有操作提示卡片描边"
    );

    // 表头与任务行都必须在卡片内边距之内，避免行高亮/表头文字压在描边上。
    let list = d.monitor_list_rect();
    assert_eq!(list.w.0, card.w.0.saturating_sub(20), "进程列表应随卡片铺满宽度");
    assert!(list.origin.x.0 >= card.origin.x.0 + 10);
    assert!(list.origin.x.0 + list.w.0 <= card.origin.x.0 + card.w.0 - 10);
    assert!(list.origin.y.0 >= card.origin.y.0 + 32);
    assert!(list.origin.y.0 + list.h.0 <= card.origin.y.0 + card.h.0 - 8);
    for h in 0..11 {
        let hr = d.monitor_head_rect(h);
        assert!(hr.origin.x.0 >= card.origin.x.0 + 10, "列头 {h} 越出卡片左内边距");
        assert!(
            hr.origin.x.0 + hr.w.0 <= card.origin.x.0 + card.w.0 - 10,
            "列头 {h} 越出卡片右内边距"
        );
    }
    // 顶部五张仪表卡仍应满铺正文宽度（卡片间隙露出 background）。
    for g in 0..5 {
        let gr = d.monitor_proc_gauge_rect(g);
        assert_eq!(gr.origin.x.0 + gr.w.0, if g == 4 { body.origin.x.0 + body.w.0 } else { d.monitor_proc_gauge_rect(g + 1).origin.x.0.saturating_sub(8) });
    }
}

#[test]
fn monitor_hist_latest_is_card_in_demo_and_live() {
    let mut d = Desktop::new(1280, 800);
    open_monitor(&mut d);
    let (tx, ty) = center(d.monitor_tab_rect(MON_TAB_HIST as usize));
    d.on_click(tx, ty);

    // 演示数据路径（默认未接 PerfSnapshot）。
    let buf = render_full(&d);
    if let Ok(path) = std::env::var("AUI_CARD_DUMP") {
        dump_ppm(&format!("{path}-hist-demo.ppm"), &buf, 1280, 800);
    }
    let card = d.monitor_hist_latest_card_rect();
    assert!(card.h.0 > 120, "最新进程卡片应有足够高度");
    assert_card_edges(&buf, card, "最新进程卡片（演示）");
    // 「最近 / 30 天」按钮与页脚说明都应包在卡片里（用户红框范围）。
    for i in 0..2 {
        let br = d.monitor_hist_range_rect(i);
        assert!(br.origin.x.0 >= card.origin.x.0 + 12, "历史切换按钮 {i} 应缩进卡片内边距");
        assert!(br.origin.y.0 >= card.origin.y.0 + 10);
        assert!(
            br.origin.y.0 + br.h.0 <= card.origin.y.0 + card.h.0 - 4,
            "历史切换按钮 {i} 应被最新进程卡片包住"
        );
    }

    // live 路径（接入 PerfSnapshot 后走 paint_monitor_hist_recent_live）。
    let mut p = crate::PerfSnapshot::EMPTY;
    p.tsc = 1_000_000_000_000;
    p.uptime_ms = 1_000;
    p.cores_online = 2;
    p.core_busy[0] = 10_000_000;
    p.mem_total_pages = 1000;
    p.mem_free_pages = 500;
    p.root_mounted = true;
    p.root_total_bytes = 10_000;
    p.root_used_bytes = 3_000;
    d.apply_perf_snapshot(&p);
    assert!(d.monitor.perf_live());
    let buf = render_full(&d);
    if let Ok(path) = std::env::var("AUI_CARD_DUMP") {
        dump_ppm(&format!("{path}-hist-live.ppm"), &buf, 1280, 800);
    }
    let card = d.monitor_hist_latest_card_rect();
    assert_card_edges(&buf, card, "最新进程卡片（live）");
    let br = d.monitor_hist_range_rect(1);
    assert!(br.origin.y.0 + br.h.0 <= card.origin.y.0 + card.h.0 - 4);
}

#[test]
fn monitor_history_bg2_fills_margins_and_gaps() {
    let mut d = Desktop::new(1280, 800);
    open_monitor(&mut d);
    let _ = d.on_pointer_move(5, 5, false);
    let (tx, ty) = center(d.monitor_tab_rect(MON_TAB_HIST as usize));
    d.on_click(tx, ty);
    // 明确切到「最近」视图，避免默认进入 30 天页。
    let (rx, ry) = center(d.monitor_hist_range_rect(0));
    d.on_click(rx, ry);
    assert!(!d.monitor.hist30_on(), "点击「最近」后应切回最近视图");
    let _ = d.on_pointer_move(5, 5, false);

    // ADR-844：历史页不再铺 C_CARD 正文底板；整页背景为 C_BG2，
    // 卡片左右/顶部/底部页边距与卡片上下间隙全部是同色背景。
    let buf = render_full(&d);
    if let Ok(path) = std::env::var("AUI_CARD_DUMP") {
        dump_ppm(&format!("{path}-hist-bg.ppm"), &buf, 1280, 800);
    }
    let body = d.monitor_body_rect();
    let chart = d.monitor_hist_chart_rect();
    let latest = d.monitor_hist_latest_card_rect();
    let bg2 = rgb(crate::T_BG2);
    let card_col = rgb(crate::T_CARD);
    let right = body.origin.x.0 + body.w.0 - 1;
    let bottom = body.origin.y.0 + body.h.0 - 1;
    let cx = body.origin.x.0 + body.w.0 / 2;
    let pts = [
        (body.origin.x.0 + 4, body.origin.y.0 + 4),
        (cx, body.origin.y.0 + 3),
        (body.origin.x.0 + 4, chart.origin.y.0 + chart.h.0 / 2),
        (body.origin.x.0 + 4, latest.origin.y.0 + latest.h.0 / 2),
        (right - 4, latest.origin.y.0 + latest.h.0 / 2),
        (cx, chart.origin.y.0 + chart.h.0 + 2),
        (cx, latest.origin.y.0 - 3),
        (body.origin.x.0 + 4, bottom - 2),
        (right - 4, bottom - 2),
    ];
    let mut i = 0usize;
    while i < pts.len() {
        let (x, y) = pts[i];
        assert_eq!(
            px(&buf, x, y),
            bg2,
            "历史页背景点 {i} ({x},{y}) 应为 C_BG2，不得露出 C_CARD 底板"
        );
        assert_ne!(bg2, card_col, "C_BG2 与 C_CARD 必须不同色以证明确实移除底板");
        i += 1;
    }

    // 30 天视图同样不能回退为 C_CARD 底板。
    let br = d.monitor_hist_range_rect(1);
    let (bx, by) = center(br);
    d.on_click(bx, by);
    let _ = d.on_pointer_move(5, 5, false);
    let buf30 = render_full(&d);
    if let Ok(path) = std::env::var("AUI_CARD_DUMP") {
        dump_ppm(&format!("{path}-hist30-bg.ppm"), &buf30, 1280, 800);
    }
    for (x, y) in [
        (body.origin.x.0 + 4, body.origin.y.0 + 4),
        (cx, body.origin.y.0 + 3),
        (right - 4, body.origin.y.0 + body.h.0 / 2),
        (body.origin.x.0 + 4, bottom - 2),
        (right - 4, bottom - 2),
    ] {
        assert_eq!(
            px(&buf30, x, y),
            bg2,
            "30 天历史页背景点 ({x},{y}) 应为 C_BG2，不得露出 C_CARD 底板"
        );
    }
}

// ---------------------------------------------------------------------------
// ADR-845：监视器右键菜单（进程二级 flyout、服务 / 启动 / 连接）
// ---------------------------------------------------------------------------

fn render_rect_into(d: &Desktop, buf: &mut [u32], r: Rect) {
    let (w, h) = d.screen();
    let mut mt = MemoryTarget::new(buf, w, h, w as usize);
    d.render(&mut mt, r);
}

fn sync_update(d: &Desktop, buf: &mut [u32], u: &crate::Update) {
    let mut k = 0usize;
    while k < u.len() {
        if let Some(r) = u.get(k) {
            render_rect_into(d, buf, r);
        }
        k += 1;
    }
}

#[test]
fn monitor_context_flyout_dirty_matches_full() {
    let mut d = Desktop::new(1280, 800);
    open_monitor(&mut d);
    let _ = d.on_pointer_move(5, 5, false);
    let mut buf = render_full(&d);
    let rr = d.monitor_row_rect(0);
    let (x, y) = center(rr);
    let u = d.on_right_click(x, y);
    sync_update(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d), "右键打开进程菜单后脏区重绘应与全量一致");
    let pr = d.ctx_item_rect(1);
    let (px, py) = center(pr);
    let u = d.on_pointer_move(px, py, false);
    assert_eq!(d.ctx.sub, crate::MON_SUB_PRIO);
    sync_update(&d, &mut buf, &u);
    assert_eq!(
        buf,
        render_full(&d),
        "悬停展开 flyout 后脏区重绘必须覆盖主菜单+子面板+阴影"
    );
    let jr = d.mon_sub_item_rect(0);
    let (jx, jy) = center(jr);
    let u = d.on_click(jx, jy);
    sync_update(&d, &mut buf, &u);
    assert_eq!(
        buf,
        render_full(&d),
        "点选子项关闭菜单后脏区重绘不得留下 flyout 残影"
    );
}

fn rclick_row(d: &mut Desktop, i: usize) {
    let rr = d.monitor_row_rect(i);
    let (x, y) = center(rr);
    d.on_right_click(x, y);
}

#[test]
fn monitor_proc_context_menu_submenus_copy_and_detail() {
    let mut d = Desktop::new(1280, 800);
    open_monitor(&mut d);
    let _ = d.on_pointer_move(5, 5, false);
    let row = d.monitor_row_rect(0);
    let (rx, ry) = center(row);
    let u = d.on_right_click(rx, ry);
    assert!(d.ctx.open, "进程行右键应打开菜单");
    assert_eq!(d.ctx.target, crate::CTX_TARGET_MON_PROC);
    assert!(!u.is_empty(), "打开菜单应产生脏区");
    let task = d.monitor.selected_task().expect("右键应选中该行进程");
    // 菜单必须整体落在监视器内容区内。
    let cr = d.content_rect(crate::App::Monitor);
    let mr = d.ctx_rect();
    assert!(mr.origin.x.0 >= cr.origin.x.0 && mr.origin.x.0 + mr.w.0 <= cr.origin.x.0 + cr.w.0);
    assert!(mr.origin.y.0 >= cr.origin.y.0 && mr.origin.y.0 + mr.h.0 <= cr.origin.y.0 + cr.h.0);

    // 悬停「设置优先级」父项展开 flyout，再点「实时」。
    let pr = d.ctx_item_rect(1);
    let (px, py) = center(pr);
    let _ = d.on_pointer_move(px, py, false);
    assert_eq!(d.ctx.sub, crate::MON_SUB_PRIO, "悬停父项应展开优先级 flyout");
    let fly = d.mon_ctx_flyout_rect();
    assert!(fly.w.0 > 0 && fly.h.0 > 0, "flyout 应有非零尺寸");
    assert!(
        fly.origin.x.0 >= cr.origin.x.0 && fly.origin.x.0 + fly.w.0 <= cr.origin.x.0 + cr.w.0,
        "flyout 应夹在监视器内容区 x 范围内"
    );
    assert!(
        fly.origin.y.0 >= cr.origin.y.0 && fly.origin.y.0 + fly.h.0 <= cr.origin.y.0 + cr.h.0,
        "flyout 应夹在监视器内容区 y 范围内"
    );
    let jr = d.mon_sub_item_rect(0);
    let (jx, jy) = center(jr);
    assert_eq!(d.hover_rect_at(jx, jy), Some(jr), "flyout 行应可命中悬停");
    let dj = d.on_click(jx, jy);
    assert!(!d.ctx.open, "点选子项后菜单应关闭");
    assert!(!dj.is_empty());
    assert_eq!(d.monitor.prio_of(&task), Some(3), "实时优先级值应为 3");
    assert!(d.monitor.notice_str().contains("优先级"), "应写入优先级通知");
    assert!(d.monitor.notice_str().contains("实时"));
    // 菜单与 flyout 的脏区清理后重绘应恢复。
    assert_eq!(d.ctx.sub, 0);

    // I/O 与内存优先级子菜单值分别落到独立位段。
    let (rx, ry) = center(d.monitor_row_rect(0));
    d.on_right_click(rx, ry);
    let p2 = d.ctx_item_rect(2);
    let (x2, y2) = center(p2);
    let _ = d.on_pointer_move(x2, y2, false);
    assert_eq!(d.ctx.sub, crate::MON_SUB_IO);
    let j = d.mon_sub_item_rect(0);
    let (jx, jy) = center(j);
    d.on_click(jx, jy);
    assert_eq!(d.monitor.io_prio_of(&task), Some(3));

    let (rx, ry) = center(d.monitor_row_rect(0));
    d.on_right_click(rx, ry);
    let p3 = d.ctx_item_rect(3);
    let (x3, y3) = center(p3);
    let _ = d.on_pointer_move(x3, y3, false);
    assert_eq!(d.ctx.sub, crate::MON_SUB_MEM);
    let j = d.mon_sub_item_rect(0);
    let (jx, jy) = center(j);
    d.on_click(jx, jy);
    assert_eq!(d.monitor.mem_prio_of(&task), Some(3));

    // 「复制“名称”」写入共享剪贴板。
    let (rx, ry) = center(d.monitor_row_rect(0));
    d.on_right_click(rx, ry);
    let ci = d.ctx_item_rect(11);
    let (cx, cy) = center(ci);
    d.on_click(cx, cy);
    assert!(!d.ctx.open);
    assert_eq!(d.editor.clip.text(), task.name());

    // 「详细信息」打开模态浮层，点击监视器内任意处关闭。
    let (rx, ry) = center(d.monitor_row_rect(0));
    d.on_right_click(rx, ry);
    let di = d.ctx_item_rect(12);
    let (dx, dy) = center(di);
    d.on_click(dx, dy);
    assert!(!d.ctx.open);
    assert!(d.monitor.detail_open(), "详细信息应打开详情浮层");
    let before = render_full(&d);
    let (mx, my) = center(cr);
    let du = d.on_click(mx, my);
    assert!(d.monitor.detail_open() == false, "点击监视器内容区应关闭详情浮层");
    assert!(!du.is_empty());
    let after = render_full(&d);
    assert_ne!(before, after, "关闭详情浮层后像素应变化");
}

#[test]
fn monitor_proc_context_menu_end_group_pause_and_efficiency() {
    let mut d = Desktop::new(1280, 800);
    open_monitor(&mut d);
    let _ = d.on_pointer_move(5, 5, false);
    // 找一行有子树的进程验证「结束全部 N 个进程」。
    let rows = d.monitor.row_count() as usize;
    let mut pick = None;
    let mut k = 0usize;
    while k < rows {
        if let Some(t) = d.monitor.row_task(k) {
            let cnt = d.monitor.end_group_count(&t);
            if cnt > 1 && d.monitor.row_has_children(k) {
                pick = Some((k, cnt));
                break;
            }
        }
        k += 1;
    }
    let (row, cnt) = pick.expect("演示进程树应存在带子节点的可结束子组");
    let before = d.monitor.row_count() as usize;
    let rr = d.monitor_row_rect(row);
    let (x, y) = center(rr);
    d.on_right_click(x, y);
    assert_eq!(d.ctx.target, crate::CTX_TARGET_MON_PROC);
    assert!(d.ctx.sub == 0);
    let it = d.ctx_item_rect(0);
    let (ix, iy) = center(it);
    d.on_click(ix, iy);
    assert!(!d.ctx.open);
    let after = d.monitor.row_count() as usize;
    assert!(
        after + cnt as usize <= before,
        "结束全部应至少移除该子树 {cnt} 行：before={before} after={after}"
    );
    assert!(d.monitor.notice_str().contains("已结束"));

    // 暂停/恢复与效率模式开关。
    let rr = d.monitor_row_rect(0);
    let (x, y) = center(rr);
    d.on_right_click(x, y);
    let task = d.monitor.selected_task().expect("右键选中");
    let eff = d.monitor.efficiency_of(&task);
    let it = d.ctx_item_rect(4);
    let (ix, iy) = center(it);
    d.on_click(ix, iy);
    assert_eq!(d.monitor.efficiency_of(&task), !eff);

    let (x, y) = center(d.monitor_row_rect(0));
    d.on_right_click(x, y);
    let it = d.ctx_item_rect(5);
    let (ix, iy) = center(it);
    d.on_click(ix, iy);
    let task = d.monitor.selected_task().expect("暂停后仍选中");
    assert!(d.monitor.suspended_of(&task), "暂停进程后该行应处于暂停态");
    let buf = render_full(&d);
    if let Ok(path) = std::env::var("AUI_CARD_DUMP") {
        dump_ppm(&format!("{path}-ctx-paused.ppm"), &buf, 1280, 800);
    }
    // 再右键应显示「恢复进程」，点击恢复。
    let (x, y) = center(d.monitor_row_rect(0));
    d.on_right_click(x, y);
    let it = d.ctx_item_rect(5);
    let (ix, iy) = center(it);
    d.on_click(ix, iy);
    assert!(!d.monitor.suspended_of(&task), "恢复后应取消暂停");
}

#[test]
fn monitor_service_startup_conn_context_menus() {
    let mut d = Desktop::new(1280, 800);
    open_monitor(&mut d);
    let _ = d.on_pointer_move(5, 5, false);

    // 服务：停止 → 重新启动 → 复制服务名称。
    let tab = d.monitor_tab_rect(crate::MON_TAB_SERVICES as usize);
    let (tx, ty) = center(tab);
    d.on_click(tx, ty);
    rclick_row(&mut d, 0);
    assert_eq!(d.ctx.target, crate::CTX_TARGET_MON_SVC);
    let si = d.monitor.service_selected().expect("右键选中服务");
    assert!(d.monitor.service_running(si));
    let it = d.ctx_item_rect(0);
    let (ix, iy) = center(it);
    d.on_click(ix, iy);
    assert!(!d.monitor.service_running(si), "启动/停止服务应切换运行位");
    rclick_row(&mut d, 0);
    let it = d.ctx_item_rect(1);
    let (ix, iy) = center(it);
    d.on_click(ix, iy);
    assert!(d.monitor.service_running(si), "重新启动服务应拉到运行位");
    rclick_row(&mut d, 0);
    let it = d.ctx_item_rect(2);
    let (ix, iy) = center(it);
    d.on_click(ix, iy);
    let sname = d.monitor.service_name(si);
    assert_eq!(d.editor.clip.text(), sname);

    // 启动项：切换启用位 → 复制命令。
    let tab = d.monitor_tab_rect(crate::MON_TAB_STARTUP as usize);
    let (tx, ty) = center(tab);
    d.on_click(tx, ty);
    rclick_row(&mut d, 0);
    assert_eq!(d.ctx.target, crate::CTX_TARGET_MON_START);
    let ti = d.monitor.startup_selected().expect("右键选中启动项");
    let en = d.monitor.startup_enabled(ti);
    let it = d.ctx_item_rect(0);
    let (ix, iy) = center(it);
    d.on_click(ix, iy);
    assert_eq!(d.monitor.startup_enabled(ti), !en);
    rclick_row(&mut d, 0);
    let it = d.ctx_item_rect(1);
    let (ix, iy) = center(it);
    d.on_click(ix, iy);
    let cmd = d.monitor.startup_desc(ti);
    assert_eq!(d.editor.clip.text(), cmd);

    // 连接：复制本地地址、断开此连接。
    let tab = d.monitor_tab_rect(crate::MON_TAB_CONNS as usize);
    let (tx, ty) = center(tab);
    d.on_click(tx, ty);
    let n0 = d.monitor.conn_visible_count();
    rclick_row(&mut d, 0);
    assert_eq!(d.ctx.target, crate::CTX_TARGET_MON_CONN);
    let it = d.ctx_item_rect(2);
    let (ix, iy) = center(it);
    d.on_click(ix, iy);
    assert!(d.editor.clip.text().contains(':'), "本地地址应含端口分隔冒号");
    rclick_row(&mut d, 0);
    let it = d.ctx_item_rect(1);
    let (ix, iy) = center(it);
    d.on_click(ix, iy);
    assert_eq!(d.monitor.conn_visible_count(), n0 - 1, "断开此连接应减少一行");
    // 右键菜单清理后重绘无残留。
    let buf = render_full(&d);
    if let Ok(path) = std::env::var("AUI_CARD_DUMP") {
        dump_ppm(&format!("{path}-ctx-conns.ppm"), &buf, 1280, 800);
    }
}

// ---------------------------------------------------------------------------
// ADR-848：右键二级 flyout 对齐、历史时间窗口选择、各页左右外间隙统一
// ---------------------------------------------------------------------------

fn count_rect_diff(a: &[u32], b: &[u32], r: Rect, stride: usize) -> usize {
    let mut n = 0usize;
    let mut y = r.origin.y.0 as usize;
    while y < (r.origin.y.0 + r.h.0) as usize {
        let mut x = r.origin.x.0 as usize;
        while x < (r.origin.x.0 + r.w.0) as usize {
            if a[y * stride + x] != b[y * stride + x] {
                n += 1;
            }
            x += 1;
        }
        y += 1;
    }
    n
}

#[test]
fn monitor_ctx_flyout_first_row_aligns_with_parent_row() {
    let mut d = Desktop::new(1280, 800);
    open_monitor(&mut d);
    let _ = d.on_pointer_move(5, 5, false);
    rclick_row(&mut d, 0);
    assert!(d.ctx.open);
    // 父项：(1 优先级, 2 IO 优先级, 3 内存优先级, 6 观察规则, 7 观察进程, 10 复制)。
    for &(parent, sub) in &[
        (1usize, crate::MON_SUB_PRIO),
        (2, crate::MON_SUB_IO),
        (3, crate::MON_SUB_MEM),
        (6, crate::MON_SUB_RULE),
        (7, crate::MON_SUB_WATCH),
        (10, crate::MON_SUB_COPY),
    ] {
        let pr = d.ctx_item_rect(parent);
        let (px, py) = center(pr);
        let _ = d.on_pointer_move(px, py, false);
        assert_eq!(d.ctx.sub, sub, "父项 {parent} 应展开子菜单 {sub}");
        let fly = d.mon_ctx_flyout_rect();
        let first = d.mon_sub_item_rect(0);
        // flyout 面板上内边距为 6px：首行顶必须与父项行顶在同一水平线，不得出现 6px 漂移。
        assert_eq!(
            fly.origin.y.0 + 6,
            pr.origin.y.0,
            "父项 {parent} 的 flyout 首行应与父项行水平对齐"
        );
        assert_eq!(
            first.origin.y.0, pr.origin.y.0,
            "父项 {parent} 的第一条子项顶边应等于父项顶边"
        );
        assert_eq!(first.origin.x.0, fly.origin.x.0 + 4, "子项应位于面板 4px 内边距内");
        // 菜单底不得越出窗口内容区。
        assert!(fly.origin.y.0 + fly.h.0 <= d.monitor_body_rect().origin.y.0 + d.monitor_body_rect().h.0);
        if parent == 1 {
            if let Ok(path) = std::env::var("AUI_CARD_DUMP") {
                dump_ppm(&format!("{path}-848-ctx.ppm"), &render_full(&d), 1280, 800);
            }
        }
    }
}

#[test]
fn monitor_hist_window_dropdown_selects_range_and_repaints_cleanly() {
    let mut d = Desktop::new(1280, 800);
    open_monitor(&mut d);
    let (tx, ty) = center(d.monitor_tab_rect(MON_TAB_HIST as usize));
    d.on_click(tx, ty);
    let (rx, ry) = center(d.monitor_hist_range_rect(0));
    d.on_click(rx, ry);
    let _ = d.on_pointer_move(5, 5, false);
    assert!(!d.monitor.hist30_on());
    assert_eq!(d.monitor.hist_window_secs(), 40, "历史默认窗口应为 40 秒");
    let mut buf = render_full(&d);
    let baseline = render_full(&d);

    let btn = d.monitor_hist_window_btn_rect();
    let (bx, by) = center(btn);
    assert_eq!(d.hover_rect_at(bx, by), Some(btn), "时间窗口按钮应可悬停命中");
    let u = d.on_click(bx, by);
    assert!(d.monitor.hist_window_open(), "点击按钮应打开下拉");
    sync_update(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d), "打开时间窗口下拉后脏区重绘应与全量一致");
    if let Ok(path) = std::env::var("AUI_CARD_DUMP") {
        dump_ppm(&format!("{path}-848-hist-menu.ppm"), &buf, 1280, 800);
    }
    let menu = d.monitor_hist_window_menu_rect();
    assert_eq!(menu.h.0, 4 * 26 + 8);
    assert!(menu.origin.y.0 > btn.origin.y.0 + btn.h.0, "下拉应位于按钮下方");

    // 下拉行悬停命中与脏区一致。
    let it1 = d.monitor_hist_window_item_rect(1);
    let (ix, iy) = center(it1);
    let u = d.on_pointer_move(ix, iy, false);
    assert_eq!(d.hover_rect_at(ix, iy), Some(it1), "下拉行应可悬停命中");
    sync_update(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d), "下拉行悬停脏区重绘应与全量一致");

    // 选择「10 秒」：关闭下拉，窗口变为 10 秒，绘图区曲线/数据必须真实切换。
    let it3 = d.monitor_hist_window_item_rect(3);
    let (x3, y3) = center(it3);
    let u = d.on_click(x3, y3);
    assert_eq!(d.monitor.hist_window_secs(), 10, "点选第 4 档应切到 10 秒");
    assert!(!d.monitor.hist_window_open(), "选档后应关闭下拉");
    sync_update(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d), "选档后脏区重绘应与全量一致");
    if let Ok(path) = std::env::var("AUI_CARD_DUMP") {
        dump_ppm(&format!("{path}-848-hist-10s.ppm"), &buf, 1280, 800);
    }
    let after10 = render_full(&d);
    let chart = d.monitor_hist_chart_rect();
    let plot = rect(
        chart.origin.x.0 + 44,
        chart.origin.y.0 + 28,
        chart.w.0.saturating_sub(44 + 16),
        chart.h.0.saturating_sub(28 + 24),
    );
    assert!(
        count_rect_diff(&baseline, &after10, plot, 1280) > 300,
        "窗口 40 秒→10 秒后绘图区曲线应真实变化"
    );

    // 重新打开并选择「40 秒」应恢复原曲线。
    d.on_click(bx, by);
    let it0 = d.monitor_hist_window_item_rect(0);
    let (x0, y0) = center(it0);
    let u = d.on_click(x0, y0);
    assert_eq!(d.monitor.hist_window_secs(), 40);
    sync_update(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    let back40 = render_full(&d);
    assert!(
        count_rect_diff(&baseline, &back40, plot, 1280) == 0,
        "恢复 40 秒窗口后绘图区应与初始 40 秒画面一致"
    );

    // Esc 关闭。
    d.on_click(bx, by);
    assert!(d.monitor.hist_window_open());
    let u = d.on_key(0x1B);
    assert!(!d.monitor.hist_window_open(), "Esc 应优先关闭时间窗口下拉");
    sync_update(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d), "Esc 关闭下拉后不得留下残影");

    // 点菜单外（监视器内）关闭。
    d.on_click(bx, by);
    assert!(d.monitor.hist_window_open());
    let (ox, oy) = center(d.monitor_hist_chips_rect());
    let u = d.on_click(ox, oy);
    assert!(!d.monitor.hist_window_open(), "点击菜单外应关闭并消费该次点击");
    sync_update(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));

    // 选中 30 秒并切到 live：真实快照下的历史窗口同样生效且脏区一致。
    d.on_click(bx, by);
    let it1 = d.monitor_hist_window_item_rect(1);
    let (x1, y1) = center(it1);
    let u = d.on_click(x1, y1);
    assert_eq!(d.monitor.hist_window_secs(), 30);
    sync_update(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));

    let mut p = crate::PerfSnapshot::EMPTY;
    p.tsc = 1_000_000_000_000;
    p.uptime_ms = 10_000;
    p.cores_online = 4;
    p.mem_total_pages = 1000;
    p.mem_free_pages = 400;
    let u = d.apply_perf_snapshot(&p);
    sync_update(&d, &mut buf, &u);
    let mut k = 0u32;
    while k < 36 {
        p.tsc += 100_000_000; // 100ms 一拍
        p.uptime_ms += 100;
        // 交替高低负载，让 live 环形缓冲末 40 拍有清晰不同的形状。
        let busy = if (k / 4) % 2 == 0 { 15_000_000 } else { 85_000_000 };
        let mut c = 0usize;
        while c < 8 {
            if c < 4 {
                p.core_busy[c] += busy;
            }
            c += 1;
        }
        let u = d.apply_perf_snapshot(&p);
        sync_update(&d, &mut buf, &u);
        k += 1;
    }
    assert_eq!(buf, render_full(&d), "live 快照刷新后历史页脏区重绘应与全量一致");
    assert_eq!(d.monitor.hist_len() as usize, crate::MON_HIST, "live 历史应已填满 40 拍");
    assert_eq!(d.monitor.hist_window_secs(), 30);

    // live：先选 40 秒作基准，再切 10 秒，绘图区必须真实变化（覆盖 live 分支的窗口切片）。
    d.on_click(bx, by);
    let it0 = d.monitor_hist_window_item_rect(0);
    let (x0, y0) = center(it0);
    let u = d.on_click(x0, y0);
    assert_eq!(d.monitor.hist_window_secs(), 40);
    sync_update(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    let live40 = render_full(&d);
    d.on_click(bx, by);
    let it3 = d.monitor_hist_window_item_rect(3);
    let (x3, y3) = center(it3);
    let u = d.on_click(x3, y3);
    assert_eq!(d.monitor.hist_window_secs(), 10);
    assert!(!d.monitor.hist_window_open());
    sync_update(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d), "live 历史页切换窗口后脏区重绘应与全量一致");
    let live10 = render_full(&d);
    assert!(
        count_rect_diff(&live40, &live10, plot, 1280) > 200,
        "live 历史窗口 40 秒→10 秒后绘图区曲线应真实变化"
    );
    // 切到 20 秒供后续交互检查。
    d.on_click(bx, by);
    let it2 = d.monitor_hist_window_item_rect(2);
    let (x2, y2) = center(it2);
    let u = d.on_click(x2, y2);
    assert_eq!(d.monitor.hist_window_secs(), 20);
    assert!(!d.monitor.hist_window_open());
    sync_update(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d), "live 历史页切换窗口后脏区重绘应与全量一致");

    // 再次点按钮应收起下拉。
    d.on_click(bx, by);
    assert!(d.monitor.hist_window_open());
    let u = d.on_click(bx, by);
    assert!(!d.monitor.hist_window_open(), "再次点按钮应收起下拉");
    sync_update(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));

    // 下拉展开时点「30 天」：先收起下拉并继续切换视图。
    d.on_click(bx, by);
    assert!(d.monitor.hist_window_open());
    let (r1x, r1y) = center(d.monitor_hist_range_rect(1));
    let u = d.on_click(r1x, r1y);
    assert!(d.monitor.hist30_on(), "下拉展开时点 30 天按钮应切到 30 天视图");
    assert!(!d.monitor.hist_window_open(), "切到 30 天应关闭时间窗口下拉");
    sync_update(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    assert_eq!(d.monitor.hist_window_secs(), 20, "切视图不应改动已选窗口");

    // 回到最近视图后，点监视器外部关闭下拉。
    let (r0x, r0y) = center(d.monitor_hist_range_rect(0));
    d.on_click(r0x, r0y);
    assert!(!d.monitor.hist30_on());
    d.on_click(bx, by);
    assert!(d.monitor.hist_window_open());
    let u = d.on_click(1270, 400);
    assert!(!d.monitor.hist_window_open(), "点击监视器外部应关闭时间窗口下拉");
    sync_update(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
}

fn assert_body_left_right(d: &Desktop, r: Rect, name: &str) {
    let b = d.monitor_body_rect();
    assert_eq!(r.origin.x.0, b.origin.x.0, "{name} 左缘应贴正文左缘");
    assert_eq!(
        r.origin.x.0 + r.w.0,
        b.origin.x.0 + b.w.0,
        "{name} 右缘应贴正文右缘"
    );
}

fn assert_right_edge(d: &Desktop, r: Rect, name: &str) {
    let b = d.monitor_body_rect();
    assert_eq!(
        r.origin.x.0 + r.w.0,
        b.origin.x.0 + b.w.0,
        "{name} 右缘应贴正文右缘"
    );
}

#[test]
fn monitor_all_tabs_align_outer_gaps_with_body() {
    let mut d = Desktop::new(1280, 800);
    open_monitor(&mut d);
    let _ = d.on_pointer_move(5, 5, false);
    let body = d.monitor_body_rect();
    let card = d.monitor_proc_card_rect();
    assert_body_left_right(&d, card, "进程表卡片");

    // 历史 · 最近：读数条 / 图表 / 范围行 / 最新进程卡片 / 底部按钮起点。
    let (tx, ty) = center(d.monitor_tab_rect(MON_TAB_HIST as usize));
    d.on_click(tx, ty);
    let (rx, ry) = center(d.monitor_hist_range_rect(0));
    d.on_click(rx, ry);
    assert_body_left_right(&d, d.monitor_hist_chips_rect(), "历史最近读数条");
    assert_body_left_right(&d, d.monitor_hist_chart_rect(), "历史最近图表");
    assert_body_left_right(&d, d.monitor_hist_range_row_rect(), "历史最近范围行");
    assert_body_left_right(&d, d.monitor_hist_latest_card_rect(), "历史最新进程卡片");
    let btn = d.monitor_hist_window_btn_rect();
    assert_eq!(btn.origin.x.0, body.origin.x.0, "时间窗口按钮左缘应贴正文左缘");

    // 历史 · 30 天：趋势图与列表。
    let (r1x, r1y) = center(d.monitor_hist_range_rect(1));
    d.on_click(r1x, r1y);
    assert!(d.monitor.hist30_on());
    assert_body_left_right(&d, d.monitor_hist30_chart_rect(), "历史 30 天趋势图");
    assert_body_left_right(&d, d.monitor_list_rect(), "历史 30 天列表");
    if let Ok(path) = std::env::var("AUI_CARD_DUMP") {
        dump_ppm(&format!("{path}-848-hist30.ppm"), &render_full(&d), 1280, 800);
    }

    // 服务 / 启动 / 连接：列表与列头首列贴正文同一内边距。
    for &(tab, name) in &[
        (MON_TAB_SERVICES, "服务"),
        (MON_TAB_STARTUP, "启动"),
        (MON_TAB_CONNS, "连接"),
    ] {
        let (x, y) = center(d.monitor_tab_rect(tab as usize));
        d.on_click(x, y);
        assert_body_left_right(&d, d.monitor_list_rect(), name);
        let head0 = match tab {
            MON_TAB_SERVICES => d.monitor_svc_head_rect(0),
            MON_TAB_STARTUP => d.monitor_startup_head_rect(0),
            _ => d.monitor_conn_head_rect(0),
        };
        assert_eq!(head0.origin.x.0, body.origin.x.0 + 12, "{name}页首列应从正文左+12 起");
        if let Ok(path) = std::env::var("AUI_CARD_DUMP") {
            dump_ppm(&format!("{path}-848-tab{tab}.ppm"), &render_full(&d), 1280, 800);
        }
    }

    // 性能：左设备栏贴正文左缘；右面板（概览与详情）右缘贴正文右缘。
    let (x, y) = center(d.monitor_tab_rect(MON_TAB_PERF as usize));
    d.on_click(x, y);
    assert_eq!(d.monitor.tab, MON_TAB_PERF as u8, "应已切到性能页签");
    assert_eq!(d.monitor.perf_view(), 0, "性能页默认应为概览");
    let rail = d.monitor_perf_rail_rect();
    let panel = d.monitor_perf_panel_rect();
    assert_eq!(rail.origin.x.0, body.origin.x.0, "性能设备栏左缘应贴正文左缘");
    assert_eq!(panel.origin.x.0 - (rail.origin.x.0 + rail.w.0), 8, "设备栏与面板间距应为 8px");
    assert_eq!(panel.origin.x.0 + panel.w.0, body.origin.x.0 + body.w.0, "性能面板右缘应贴正文右缘");
    assert_right_edge(&d, d.monitor_perf_chart_rect(), "性能概览图卡");
    assert_eq!(d.monitor_perf_chart_rect().origin.x.0, panel.origin.x.0, "性能概览图卡左缘应从面板左缘起");
    assert_right_edge(&d, d.monitor_perf_stats_rect(), "性能概览统计卡");
    assert_eq!(d.monitor_perf_stats_rect().origin.x.0, panel.origin.x.0);
    // 设备栏选中卡实际绘制贴正文左缘：取左侧中点应为选中描边而非背景。
    let buf = render_full(&d);
    if let Ok(path) = std::env::var("AUI_CARD_DUMP") {
        dump_ppm(&format!("{path}-848-perf.ppm"), &buf, 1280, 800);
    }
    let dev0 = d.monitor_perf_dev_rect(0);
    let left_mid = px(&buf, body.origin.x.0, dev0.origin.y.0 + dev0.h.0 / 2);
    assert_ne!(left_mid, rgb(crate::T_BG2), "性能设备栏选中卡左边框应画在正文左缘");
    let chart = d.monitor_perf_chart_rect();
    let top_mid = px(&buf, chart.origin.x.0 + chart.w.0 / 2, chart.origin.y.0);
    assert_eq!(top_mid, rgb(crate::T_LINE), "性能概览图卡顶边描边应存在");
    // 详情视图：档案卡 / 双曲线 / 底部传感器全部与面板左右缘对齐。
    let vr = d.monitor_perf_view_rect();
    d.on_click(vr.origin.x.0 + vr.w.0 * 3 / 4, vr.origin.y.0 + vr.h.0 / 2);
    assert_eq!(d.monitor.perf_view(), 1, "点击分段右侧应进入性能详情视图");
    assert_eq!(d.monitor_perf_info_rect().origin.x.0, panel.origin.x.0);
    assert_right_edge(&d, d.monitor_perf_info_rect(), "性能详情档案卡");
    let c0 = d.monitor_perf_detail_chart_rect(0);
    let c1 = d.monitor_perf_detail_chart_rect(1);
    assert_eq!(c0.origin.x.0, panel.origin.x.0, "详情左曲线卡左缘应从面板左缘起");
    assert_right_edge(&d, c1, "性能详情右曲线卡");
    assert_eq!(c0.origin.x.0 + c0.w.0 + 10, c1.origin.x.0, "双曲线卡间距应保持 10px");
    assert_right_edge(&d, d.monitor_perf_sensors_rect(), "性能详情传感器卡");
    assert_eq!(d.monitor_perf_sensors_rect().origin.x.0, panel.origin.x.0);
    if let Ok(path) = std::env::var("AUI_CARD_DUMP") {
        dump_ppm(&format!("{path}-848-perf-detail.ppm"), &render_full(&d), 1280, 800);
    }

    // 配置页（组件 / 设置）：ADR-857 左导航（132）+ 固定 8px 间隙 + 右侧卡片列（720）
    // 作为整体在正文内左右居中；ADR-855 卡片列固定 720px、上下顶底仍与导航对齐。
    for &(tab, is_set, name) in &[(MON_TAB_COMPONENTS, false, "组件"), (MON_TAB_SETTINGS, true, "设置")] {
        let (x, y) = center(d.monitor_tab_rect(tab as usize));
        d.on_click(x, y);
        let nav = d.monitor_cfg_nav_rect();
        let pane = d.monitor_cfg_pane_rect();
        let p = d.monitor_cfg_panel_rect();
        assert_eq!(d.monitor_cfg_nav_item_rect(0).origin.x.0, nav.origin.x.0, "{name}页导航卡片应铺满导航栏");
        assert_eq!(p.w.0, 720, "{name}页右侧卡片列应固定 720px 宽");
        assert_eq!(p.origin.y.0, pane.origin.y.0, "{name}页卡片列顶边应与导航对齐");
        assert_eq!(p.h.0, pane.h.0, "{name}页卡片列底边应与导航对齐");
        let nav_gap = p.origin.x.0 - (nav.origin.x.0 + nav.w.0);
        assert_eq!(
            nav_gap, crate::MON_CFG_NAV_GAP,
            "{name}页左导航与右侧卡片列间隙应固定为 8px"
        );
        assert_eq!(
            p.origin.x.0, pane.origin.x.0,
            "{name}页卡片列应从导航固定间隙后的可用区域左缘开始"
        );
        // 整体左右居中：导航左缘到正文左缘 == 卡片列右缘到正文右缘（整数余数差 ≤1px）。
        assert_eq!(p.origin.x.0 + p.w.0 - nav.origin.x.0, 860, "{name}页左导航+8px间隙+卡片列组宽应固定 860px");
        let left_margin = nav.origin.x.0 - body.origin.x.0;
        let right_margin = (body.origin.x.0 + body.w.0) - (p.origin.x.0 + p.w.0);
        assert!(
            left_margin.abs_diff(right_margin) <= 1,
            "{name}页左导航+卡片列整体应在正文内左右居中：左留白 {left_margin}px 右留白 {right_margin}px"
        );
        let row = d.monitor_cfg_row_rect(is_set, 0, 0);
        assert_eq!(row.origin.x.0, p.origin.x.0, "{name}页卡片行左缘应从右卡片列左缘起");
        assert_eq!(row.origin.x.0 + row.w.0, p.origin.x.0 + p.w.0, "{name}页卡片行右缘应与右卡片列右缘一致");
        let buf = render_full(&d);
        let nav0 = d.monitor_cfg_nav_item_rect(0);
        let ymid = nav0.origin.y.0 + nav0.h.0 / 2;
        let left = px(&buf, nav.origin.x.0, ymid);
        assert_ne!(left, rgb(crate::T_BG2), "{name}页导航选中卡片左边框应画在居中后的导航栏左缘");
        if is_set {
            if let Ok(path) = std::env::var("AUI_CARD_DUMP") {
                dump_ppm(&format!("{path}-848-config.ppm"), &buf, 1280, 800);
            }
        }
    }
}

/// ADR-849：历史最近视图双轴图的左右 Y 轴数字、底部时间刻度都不得越过卡片描边。
#[test]
fn monitor_hist_chart_axis_labels_stay_inside_card_border() {
    fn check(d: &Desktop, buf: &[u32], tag: &str) {
        let chart = d.monitor_hist_chart_rect();
        let plot = d.monitor_hist_chart_plot_rect();
        let bg = rgb(crate::T_BG2);
        // 绘图区四边都要留出足够内边距；顶部刻度还要与图例 chips 留出间隙。
        assert!(chart.w.0 > 116, "{tag} 图表宽度应足够容纳左右轴");
        assert!(plot.origin.x.0 >= chart.origin.x.0 + 50, "{tag} 左轴区过窄");
        assert!(
            plot.origin.x.0 + plot.w.0 <= chart.origin.x.0 + chart.w.0 - 50,
            "{tag} 右轴区过窄"
        );
        assert!(
            plot.origin.y.0 >= chart.origin.y.0 + 7 + 18 + 4 + 6,
            "{tag} 绘图区顶部应与图例 chips 保持间隙"
        );
        assert!(
            plot.origin.y.0 + plot.h.0 <= chart.origin.y.0 + chart.h.0 - 24,
            "{tag} 底部时间刻度区应留足内边距"
        );

        // 卡片内侧左右 3..=8px 竖向安全带内只能是卡片底色：任何轴数字伸出都会打破断言。
        let mut x = chart.origin.x.0 + 3;
        while x <= chart.origin.x.0 + 8 {
            let mut y = chart.origin.y.0 + 12;
            while y < chart.origin.y.0 + chart.h.0 - 12 {
                assert_eq!(px(buf, x, y), bg, "{tag} 左轴数字越出图表卡片左边框（x={x}, y={y}）");
                y += 1;
            }
            x += 1;
        }
        let right = chart.origin.x.0 + chart.w.0;
        let mut x = right - 8;
        while x <= right - 3 {
            let mut y = chart.origin.y.0 + 12;
            while y < chart.origin.y.0 + chart.h.0 - 12 {
                assert_eq!(px(buf, x, y), bg, "{tag} 右轴数字越出图表卡片右边框（x={x}, y={y}）");
                y += 1;
            }
            x += 1;
        }
        // 底部 3..=6px 安全带内同样不得出现时间刻度文字。
        let mut y = chart.origin.y.0 + chart.h.0 - 6;
        while y <= chart.origin.y.0 + chart.h.0 - 3 {
            let mut x = plot.origin.x.0 + 10;
            while x + 10 <= plot.origin.x.0 + plot.w.0 {
                assert_eq!(px(buf, x, y), bg, "{tag} 底部时间刻度越出图表卡片下边框（x={x}, y={y}）");
                x += 1;
            }
            y += 1;
        }

        // 安全带内侧必须真的有轴数字/时间刻度像素，避免把标签删掉也能通过。
        let mut left_ink = 0u32;
        let mut x = chart.origin.x.0 + 10;
        while x < plot.origin.x.0 - 9 {
            let mut y = plot.origin.y.0.saturating_sub(8);
            while y <= plot.origin.y.0 + plot.h.0 + 8 {
                if px(buf, x, y) != bg {
                    left_ink += 1;
                }
                y += 1;
            }
            x += 1;
        }
        assert!(left_ink > 40, "{tag} 左侧 Y 轴刻度文字应按在卡片内部可见（ink={left_ink}）");
        let mut right_ink = 0u32;
        let mut x = plot.origin.x.0 + plot.w.0 + 9;
        while x < right - 9 {
            let mut y = plot.origin.y.0.saturating_sub(8);
            while y <= plot.origin.y.0 + plot.h.0 + 8 {
                if px(buf, x, y) != bg {
                    right_ink += 1;
                }
                y += 1;
            }
            x += 1;
        }
        assert!(right_ink > 40, "{tag} 右侧 Y 轴刻度文字应按在卡片内部可见（ink={right_ink}）");
        let mut bottom_ink = 0u32;
        let mut x = plot.origin.x.0;
        while x < plot.origin.x.0 + plot.w.0 {
            let mut y = plot.origin.y.0 + plot.h.0 + 2;
            while y < chart.origin.y.0 + chart.h.0 - 8 {
                if px(buf, x, y) != bg {
                    bottom_ink += 1;
                }
                y += 1;
            }
            x += 1;
        }
        assert!(bottom_ink > 60, "{tag} 底部时间刻度文字应按在卡片内部可见（ink={bottom_ink}）");
    }

    let mut d = Desktop::new(1280, 800);
    open_monitor(&mut d);
    let (tx, ty) = center(d.monitor_tab_rect(MON_TAB_HIST as usize));
    d.on_click(tx, ty);
    let (rx, ry) = center(d.monitor_hist_range_rect(0));
    d.on_click(rx, ry);
    let _ = d.on_pointer_move(5, 5, false);

    let demo = render_full(&d);
    check(&d, &demo, "历史演示");
    if let Ok(path) = std::env::var("AUI_CARD_DUMP") {
        dump_ppm(&format!("{path}-849-hist-demo.ppm"), &demo, 1280, 800);
    }

    let mut p = crate::PerfSnapshot::EMPTY;
    p.tsc = 1_000_000_000_000;
    p.uptime_ms = 10_000;
    p.cores_online = 4;
    p.mem_total_pages = 1000;
    p.mem_free_pages = 600;
    p.root_mounted = true;
    p.root_total_bytes = 17 * 1024;
    p.root_used_bytes = 0;
    d.apply_perf_snapshot(&p);
    let live = render_full(&d);
    check(&d, &live, "历史 live");
    if let Ok(path) = std::env::var("AUI_CARD_DUMP") {
        dump_ppm(&format!("{path}-849-hist-live.ppm"), &live, 1280, 800);
    }
}

/// ADR-850：历史最近视图红框两行（顶部读数条 / 图表下方时间范围条）
/// 模块间距一致，行盒与内容上下留白对称、内容垂直居中。
#[test]
fn monitor_hist_readout_and_range_bars_even_gaps_and_centered() {
    let mut d = Desktop::new(1280, 800);
    open_monitor(&mut d);
    let (tx, ty) = center(d.monitor_tab_rect(MON_TAB_HIST as usize));
    d.on_click(tx, ty);
    let (rx, ry) = center(d.monitor_hist_range_rect(0));
    d.on_click(rx, ry);
    let _ = d.on_pointer_move(5, 5, false);

    let body = d.monitor_body_rect();
    let chips = d.monitor_hist_chips_rect();
    let chips_c = d.monitor_hist_chips_content_rect();
    let chart = d.monitor_hist_chart_rect();
    let rr = d.monitor_hist_range_row_rect();
    let btn = d.monitor_hist_window_btn_rect();
    let latest = d.monitor_hist_latest_card_rect();

    // 两个行盒都是 26px，22px 内容在盒内上下各留 2px（严格垂直居中）。
    assert_eq!(chips.h.0, 26, "顶部读数行盒高度应为 26px");
    assert_eq!(chips_c.h.0, 22, "读数药丸内容高度应为 22px");
    assert_eq!(chips_c.origin.y.0 - chips.origin.y.0, 2);
    assert_eq!(chips.origin.y.0 + chips.h.0 - (chips_c.origin.y.0 + chips_c.h.0), 2);
    assert_eq!(rr.h.0, 26, "时间范围行盒高度应为 26px");
    assert_eq!(btn.h.0, 22, "时间窗口按钮高度应为 22px");
    assert_eq!(btn.origin.y.0 - rr.origin.y.0, 2);
    assert_eq!(rr.origin.y.0 + rr.h.0 - (btn.origin.y.0 + btn.h.0), 2);

    // 模块之间统一 6px；换算到可见内容（药丸 / 按钮）与相邻模块的上下间隙均为 8px。
    // ADR-853：读数行盒内 22px 药丸上下各留 2px，因此行盒上移 2px，使药丸顶正好落在正文顶，
    // 从 Tab 栏底到首个可见内容保持与进程页一致的 8px。
    let tabs = d.monitor_tabs_rect();
    let tabs_bottom = tabs.origin.y.0 + tabs.h.0;
    assert_eq!(body.origin.y.0 - tabs_bottom, 8, "正文顶应距 Tab 栏底 8px");
    assert_eq!(chips.origin.y.0 + 2, body.origin.y.0, "读数行盒应上移 2px 抵消内边距，使药丸贴正文顶");
    assert_eq!(chart.origin.y.0 - (chips.origin.y.0 + chips.h.0), 6, "读数行盒到图表应 6px");
    assert_eq!(rr.origin.y.0 - (chart.origin.y.0 + chart.h.0), 6, "图表到时间范围行盒应 6px");
    assert_eq!(latest.origin.y.0 - (rr.origin.y.0 + rr.h.0), 6, "时间范围行盒到最新进程卡应 6px");
    let top_gap = chips_c.origin.y.0 - tabs_bottom;
    let mid_gap = chart.origin.y.0 - (chips_c.origin.y.0 + chips_c.h.0);
    let range_top_gap = btn.origin.y.0 - (chart.origin.y.0 + chart.h.0);
    let range_bottom_gap = latest.origin.y.0 - (btn.origin.y.0 + btn.h.0);
    assert_eq!(top_gap, 8, "读数药丸上方间隙应为 8px");
    assert_eq!(mid_gap, 8, "读数药丸下方间隙应为 8px");
    assert_eq!(range_top_gap, 8, "时间范围内容上方间隙应为 8px");
    assert_eq!(range_bottom_gap, 8, "时间范围内容下方间隙应为 8px");
    assert_eq!(top_gap, range_top_gap, "上下两个红框模块的可见上下间隙必须一致");

    let bg = rgb(crate::T_BG2);

    fn check_pixels(d: &Desktop, buf: &[u32], tag: &str) {
        let body = d.monitor_body_rect();
        let chips = d.monitor_hist_chips_rect();
        let chips_c = d.monitor_hist_chips_content_rect();
        let chart = d.monitor_hist_chart_rect();
        let rr = d.monitor_hist_range_row_rect();
        let btn = d.monitor_hist_window_btn_rect();
        let latest = d.monitor_hist_latest_card_rect();
        let bg = rgb(crate::T_BG2);
        let cx = body.origin.x.0 + body.w.0 / 2;

        // 模块之间的背景带整段无内容：四段间隙都只透出 C_BG2。
        let tabs = d.monitor_tabs_rect();
        let tabs_bottom = tabs.origin.y.0 + tabs.h.0;
        for (y, name) in [
            (tabs_bottom + 2, "Tab 栏/读数条"),
            (chips.origin.y.0 + chips.h.0 + 2, "读数条/图表"),
            (chart.origin.y.0 + chart.h.0 + 2, "图表/时间范围"),
            (rr.origin.y.0 + rr.h.0 + 2, "时间范围/最新进程卡"),
        ] {
            assert_eq!(px(buf, cx, y), bg, "{tag} {name} 间隙应为背景");
        }

        // 读数药丸：实际绘制的 22px 药丸正好占满内容区，上下背景留白对称。
        let px_x = chips.origin.x.0 + 20;
        assert_eq!(px(buf, px_x, chips_c.origin.y.0 - 1), bg, "{tag} 读数药丸上方应为背景留白");
        assert_ne!(px(buf, px_x, chips_c.origin.y.0), bg, "{tag} 读数药丸顶边应落在内容区顶");
        assert_ne!(
            px(buf, px_x, chips_c.origin.y.0 + chips_c.h.0 - 1),
            bg,
            "{tag} 读数药丸底边应落在内容区底"
        );
        assert_eq!(
            px(buf, px_x, chips_c.origin.y.0 + chips_c.h.0),
            bg,
            "{tag} 读数药丸下方应为背景留白"
        );

        // 时间窗口按钮：22px 正好占满范围行内容区，上下各留 2px 背景。
        let bx = btn.origin.x.0 + btn.w.0 / 2;
        assert_eq!(px(buf, bx, btn.origin.y.0 - 1), bg, "{tag} 时间范围按钮上方应为背景留白");
        assert_ne!(px(buf, bx, btn.origin.y.0), bg, "{tag} 时间范围按钮顶边应落在居中位置");
        assert_ne!(px(buf, bx, btn.origin.y.0 + btn.h.0 - 1), bg, "{tag} 时间范围按钮底边应落在居中位置");
        assert_eq!(px(buf, bx, btn.origin.y.0 + btn.h.0), bg, "{tag} 时间范围按钮下方应为背景留白");

        // 滑轨滑块（默认 40 秒满窗）圆心正好在范围行垂直中线上。
        let track_x1 = rr.origin.x.0 + rr.w.0.saturating_sub(44);
        let cy = rr.origin.y.0 + rr.h.0 / 2;
        assert_eq!(px(buf, track_x1, cy), rgb(0xFFFFFF), "{tag} 滑块圆心应位于范围行垂直中线");
        // 半径 5 的滑块以行中线对称：中线上下各 4px 都必须是白色，偏上 2px 的旧位置会在这里露出背景。
        assert_eq!(px(buf, track_x1, cy - 4), rgb(0xFFFFFF), "{tag} 滑块上半应关于行中线对称");
        assert_eq!(px(buf, track_x1, cy + 4), rgb(0xFFFFFF), "{tag} 滑块下半应关于行中线对称");
        assert_eq!(cy, rr.origin.y.0 + rr.h.0 / 2, "{tag} 滑块圆心应取范围行中线");
        let _ = latest;
    }

    let demo = render_full(&d);
    check_pixels(&d, &demo, "历史演示");
    if let Ok(path) = std::env::var("AUI_CARD_DUMP") {
        dump_ppm(&format!("{path}-850-hist-demo.ppm"), &demo, 1280, 800);
    }

    let mut p = crate::PerfSnapshot::EMPTY;
    p.tsc = 1_000_000_000_000;
    p.uptime_ms = 10_000;
    p.cores_online = 4;
    p.mem_total_pages = 1000;
    p.mem_free_pages = 600;
    p.root_mounted = true;
    p.root_total_bytes = 17 * 1024;
    p.root_used_bytes = 0;
    d.apply_perf_snapshot(&p);
    let live = render_full(&d);
    check_pixels(&d, &live, "历史 live");
    if let Ok(path) = std::env::var("AUI_CARD_DUMP") {
        dump_ppm(&format!("{path}-850-hist-live.ppm"), &live, 1280, 800);
    }
}

/// ADR-851：圈出的紧凑控件背景圆角与「此刻 / 区间」分段控件外框一致（4px），
/// 且内部标签墨迹在背景内垂直居中（上下留白差 ≤ 1px）。
#[test]
fn monitor_hist_circled_backgrounds_match_tab_radius_and_text_vcenter() {
    assert_eq!(
        crate::paint::MON_CTRL_RADIUS,
        4,
        "统一圆角应与「此刻 / 区间」分段控件外框 4px 一致"
    );

    // 左上角外轮廓：每行从左起第一个非背景像素的 dx，用于精确比对圆角形状。
    fn corner_profile(buf: &[u32], r: Rect, bg: u32) -> [i16; 10] {
        let mut out = [99i16; 10];
        let mut dy = 0u16;
        while dy < 10 {
            let mut dx = 0u16;
            while dx < 24 {
                if px(buf, r.origin.x.0 + dx, r.origin.y.0 + dy) != bg {
                    out[dy as usize] = dx as i16;
                    break;
                }
                dx += 1;
            }
            dy += 1;
        }
        out
    }

    fn assert_same_radius(buf: &[u32], r: Rect, bg: u32, reference: [i16; 10], tag: &str) {
        let got = corner_profile(buf, r, bg);
        let mut row = 0usize;
        while row < 10 {
            assert!(
                (got[row] - reference[row]).abs() <= 1,
                "{tag} 圆角轮廓与「此刻/区间」不一致（行 {row}）：got={got:?} ref={reference:?}"
            );
            row += 1;
        }
        // 4px 圆角：角点必须是背景（旧 8/9/11px 圆角在 dx=2..3 处也为背景，这里先兜底外轮廓非空）。
        assert_eq!(px(buf, r.origin.x.0, r.origin.y.0), bg, "{tag} 角点应保留圆角");
    }

    fn assert_text_vcenter(buf: &[u32], r: Rect, x0: u16, x1: u16, tag: &str) {
        let cy = r.origin.y.0 + r.h.0 / 2;
        let fill = px(buf, r.origin.x.0 + 5, cy);
        let mut min_y = u16::MAX;
        let mut max_y = 0u16;
        let mut y = r.origin.y.0 + 1;
        while y < r.origin.y.0 + r.h.0 - 1 {
            let mut x = x0;
            while x < x1 {
                if px(buf, x, y) != fill {
                    if y < min_y {
                        min_y = y;
                    }
                    if y > max_y {
                        max_y = y;
                    }
                }
                x += 1;
            }
            y += 1;
        }
        assert!(min_y != u16::MAX, "{tag} 应存在文字墨迹");
        let top = min_y - r.origin.y.0;
        let bottom = r.origin.y.0 + r.h.0 - 1 - max_y;
        assert!(
            top.abs_diff(bottom) <= 1,
            "{tag} 文字未垂直居中：上留白 {top}px，下留白 {bottom}px（r.y={} h={}）",
            r.origin.y.0,
            r.h.0
        );
    }

    fn check_page(d: &Desktop, buf: &[u32], live: bool, tag: &str) {
        let bg2 = rgb(crate::T_BG2);
        let body = d.monitor_body_rect();
        let chips_r = d.monitor_hist_chips_rect();
        let chips_c = d.monitor_hist_chips_content_rect();
        let chart = d.monitor_hist_chart_rect();
        let lr = d.monitor_hist_latest_rect();
        let seg = rect(lr.origin.x.0 + 86, lr.origin.y.0, 88, 22);
        let reference = corner_profile(buf, seg, bg2);
        // 4px 圆角的参考轮廓不是退化矩形：首行应从 dx≥1 开始、次行贴到左边。
        assert!(
            reference[0] >= 1 && reference[0] <= 2 && reference[1] == 0,
            "「此刻/区间」参考圆角轮廓异常：{reference:?}"
        );

        let cpu_label = if live {
            format!("CPU {}%", d.monitor.cpu_now())
        } else {
            String::from("CPU 22%")
        };
        let chip = rect(
            chips_r.origin.x.0,
            chips_c.origin.y.0,
            crate::paint::text_w(&cpu_label, 1) + 22,
            22,
        );
        assert_same_radius(buf, chip, bg2, reference, &format!("{tag} 顶部读数药丸"));
        assert_text_vcenter(buf, chip, chip.origin.x.0 + 15, chip.origin.x.0 + chip.w.0 - 4, &format!("{tag} 顶部读数药丸"));
        // 左侧圆点仍在垂直中线附近（中心 y+11），不受文字调整影响。
        assert_eq!(px(buf, chip.origin.x.0 + 9, chip.origin.y.0 + 11), {
            let p = px(buf, chip.origin.x.0 + 9, chip.origin.y.0 + 11);
            assert_ne!(p, px(buf, chip.origin.x.0 + 9, chip.origin.y.0 + 3), "{tag} 药丸圆点应垂直居中");
            p
        });

        let live_pill = rect(
            chips_r.origin.x.0 + chips_r.w.0.saturating_sub(74),
            chips_c.origin.y.0,
            74,
            22,
        );
        assert_same_radius(buf, live_pill, bg2, reference, &format!("{tag} 实时药丸"));
        assert_text_vcenter(buf, live_pill, live_pill.origin.x.0 + 18, live_pill.origin.x.0 + live_pill.w.0 - 4, &format!("{tag} 实时药丸"));

        let lg1 = if live {
            let label = format!("CPU 使用率 {}%", d.monitor.cpu_now());
            rect(
                chart.origin.x.0 + 12,
                chart.origin.y.0 + 7,
                (crate::paint::text_w(&label, 1) + 22).max(110),
                18,
            )
        } else {
            rect(chart.origin.x.0 + 12, chart.origin.y.0 + 7, 132, 18)
        };
        assert_same_radius(buf, lg1, bg2, reference, &format!("{tag} 图例药丸"));
        assert_text_vcenter(buf, lg1, lg1.origin.x.0 + 15, lg1.origin.x.0 + lg1.w.0 - 4, &format!("{tag} 图例药丸"));
        if !live {
            let lg2 = rect(chart.origin.x.0 + 152, chart.origin.y.0 + 7, 176, 18);
            assert_same_radius(buf, lg2, bg2, reference, &format!("{tag} 第二图例药丸"));
            assert_text_vcenter(buf, lg2, lg2.origin.x.0 + 15, lg2.origin.x.0 + lg2.w.0 - 4, &format!("{tag} 第二图例药丸"));
        }

        let dd = d.monitor_hist_window_btn_rect();
        assert_same_radius(buf, dd, bg2, reference, &format!("{tag} 时间窗口按钮"));
        assert_text_vcenter(buf, dd, dd.origin.x.0 + 5, dd.origin.x.0 + 60, &format!("{tag} 时间窗口按钮"));

        let search = rect(lr.origin.x.0 + 184, lr.origin.y.0 + 1, 140, 20);
        assert_same_radius(buf, search, bg2, reference, &format!("{tag} 快照框"));
        assert_text_vcenter(buf, search, search.origin.x.0 + 5, search.origin.x.0 + search.w.0 - 5, &format!("{tag} 快照框"));

        let mut which = 0usize;
        while which < 2 {
            let br = d.monitor_hist_range_rect(which);
            let name = if which == 0 { "最近" } else { "30 天" };
            assert_same_radius(buf, br, bg2, reference, &format!("{tag} {name} 按钮"));
            assert_text_vcenter(buf, br, br.origin.x.0 + 8, br.origin.x.0 + br.w.0 - 8, &format!("{tag} {name} 按钮"));
            which += 1;
        }
        let _ = body;
    }

    let mut d = Desktop::new(1280, 800);
    open_monitor(&mut d);
    let (tx, ty) = center(d.monitor_tab_rect(MON_TAB_HIST as usize));
    d.on_click(tx, ty);
    let (rx, ry) = center(d.monitor_hist_range_rect(0));
    d.on_click(rx, ry);
    let _ = d.on_pointer_move(5, 5, false);

    let demo = render_full(&d);
    check_page(&d, &demo, false, "历史演示");
    if let Ok(path) = std::env::var("AUI_CARD_DUMP") {
        dump_ppm(&format!("{path}-851-hist-demo.ppm"), &demo, 1280, 800);
    }

    let mut p = crate::PerfSnapshot::EMPTY;
    p.tsc = 1_000_000_000_000;
    p.uptime_ms = 10_000;
    p.cores_online = 4;
    p.mem_total_pages = 1000;
    p.mem_free_pages = 600;
    p.root_mounted = true;
    p.root_total_bytes = 17 * 1024;
    p.root_used_bytes = 0;
    d.apply_perf_snapshot(&p);
    let live = render_full(&d);
    check_page(&d, &live, true, "历史 live");
    if let Ok(path) = std::env::var("AUI_CARD_DUMP") {
        dump_ppm(&format!("{path}-851-hist-live.ppm"), &live, 1280, 800);
    }
}

#[test]
fn monitor_hist_segmented_text_vcenter() {
    fn assert_segment_label(buf: &[u32], sr: Rect, tag: &str) {
        let fill = px(buf, sr.origin.x.0 + 4, sr.origin.y.0 + sr.h.0 / 2);
        let mut min_y = u16::MAX;
        let mut max_y = 0u16;
        let mut y = sr.origin.y.0;
        while y < sr.origin.y.0 + sr.h.0 {
            let mut x = sr.origin.x.0 + 4;
            while x < sr.origin.x.0 + sr.w.0 - 4 {
                if px(buf, x, y) != fill {
                    if y < min_y {
                        min_y = y;
                    }
                    if y > max_y {
                        max_y = y;
                    }
                }
                x += 1;
            }
            y += 1;
        }
        assert!(min_y != u16::MAX, "{tag} 应存在文字墨迹");
        let top = min_y - sr.origin.y.0;
        let bottom = sr.origin.y.0 + sr.h.0 - 1 - max_y;
        assert!(
            top.abs_diff(bottom) <= 1,
            "{tag} 文字未垂直居中：上留白 {top}px，下留白 {bottom}px（y={} h={}）",
            sr.origin.y.0,
            sr.h.0
        );
    }

    fn check_seg(buf: &[u32], d: &Desktop, tag: &str) {
        let lr = d.monitor_hist_latest_rect();
        let seg = rect(lr.origin.x.0 + 86, lr.origin.y.0, 88, 22);
        // segmented(): 88 宽拆成两个 44px 项；选中首项内块 x+3、宽 41，未选中项从 x+44 起、宽 44，内块 y+3、高 16。
        let active = rect(seg.origin.x.0 + 3, seg.origin.y.0 + 3, 41, 16);
        let idle = rect(seg.origin.x.0 + 44, seg.origin.y.0 + 3, 44, 16);
        assert_segment_label(buf, active, &format!("{tag}「此刻」"));
        assert_segment_label(buf, idle, &format!("{tag}「区间」"));
    }

    let mut d = Desktop::new(1280, 800);
    open_monitor(&mut d);
    let (tx, ty) = center(d.monitor_tab_rect(MON_TAB_HIST as usize));
    d.on_click(tx, ty);
    let (rx, ry) = center(d.monitor_hist_range_rect(0));
    d.on_click(rx, ry);
    let _ = d.on_pointer_move(5, 5, false);

    let demo = render_full(&d);
    check_seg(&demo, &d, "历史演示");
    if let Ok(path) = std::env::var("AUI_CARD_DUMP") {
        dump_ppm(&format!("{path}-852-hist-demo.ppm"), &demo, 1280, 800);
    }

    let mut p = crate::PerfSnapshot::EMPTY;
    p.tsc = 1_000_000_000_000;
    p.uptime_ms = 10_000;
    p.cores_online = 4;
    p.mem_total_pages = 1000;
    p.mem_free_pages = 600;
    p.root_mounted = true;
    p.root_total_bytes = 17 * 1024;
    p.root_used_bytes = 0;
    d.apply_perf_snapshot(&p);
    let live = render_full(&d);
    check_seg(&live, &d, "历史 live");
    if let Ok(path) = std::env::var("AUI_CARD_DUMP") {
        dump_ppm(&format!("{path}-852-hist-live.ppm"), &live, 1280, 800);
    }
}

/// ADR-853：从 Tab 栏底边向下扫描第一行非 C_BG2 像素，返回首个可见内容距 Tab 栏底的间隙。
fn top_visible_gap_from_tabs(d: &Desktop, buf: &[u32], w: u16, tag: &str) -> u16 {
    let body = d.monitor_body_rect();
    let tabs = d.monitor_tabs_rect();
    let tabs_bottom = tabs.origin.y.0 + tabs.h.0;
    let bg = rgb(crate::T_BG2);
    let stride = w as usize;
    let mut y = tabs_bottom;
    while y < body.origin.y.0 + body.h.0 {
        let mut x = body.origin.x.0;
        while x < body.origin.x.0 + body.w.0 {
            let pv = buf[y as usize * stride + x as usize];
            if pv != bg {
                assert!(
                    y >= body.origin.y.0,
                    "{tag}：首个可见内容 y={y}（x={x} px={pv:#x}）高于正文顶 {}",
                    body.origin.y.0
                );
                return y - tabs_bottom;
            }
            x += 1;
        }
        y += 1;
    }
    panic!("{tag}：正文区域未找到可见内容");
}

/// ADR-853：九个页签及其历史/性能子状态，Tab 栏底到首个可见内容的间隙统一等于进程页的 8px。
#[test]
fn monitor_all_tabs_top_gap_equals_process_8px() {
    let mut d = Desktop::new(1280, 800);
    open_monitor(&mut d);
    let _ = d.on_pointer_move(5, 5, false);
    assert!(d.monitor_wide(), "1280×800 应进入宽布局");
    let body = d.monitor_body_rect();
    let tabs = d.monitor_tabs_rect();
    assert_eq!(body.origin.y.0 - (tabs.origin.y.0 + tabs.h.0), 8, "正文几何顶应距 Tab 栏底 8px");

    let (px, py) = center(d.monitor_tab_rect(MON_TAB_PROCS as usize));
    d.on_click(px, py);
    let _ = d.on_pointer_move(5, 5, false);
    assert_eq!(d.monitor_proc_gauge_rect(0).origin.y.0, body.origin.y.0, "进程页仪表卡顶应贴正文顶");
    let buf = render_full(&d);
    let base = top_visible_gap_from_tabs(&d, &buf, 1280, "进程");
    assert_eq!(base, 8, "进程页 Tab 栏到首个可见内容应为 8px");

    let tabs_list = [
        (MON_TAB_PERF, "性能"),
        (MON_TAB_SERVICES, "服务"),
        (MON_TAB_STARTUP, "启动"),
        (MON_TAB_CONNS, "连接"),
        (MON_TAB_COMPONENTS, "组件"),
        (MON_TAB_SETTINGS, "设置"),
        (MON_TAB_ABOUT, "关于"),
    ];
    for (tab, name) in tabs_list {
        let (tx, ty) = center(d.monitor_tab_rect(tab as usize));
        d.on_click(tx, ty);
        let _ = d.on_pointer_move(5, 5, false);
        let buf = render_full(&d);
        if let Ok(path) = std::env::var("AUI_CARD_DUMP") {
            dump_ppm(&format!("{path}-853-tab{tab}.ppm"), &buf, 1280, 800);
        }
        let gap = top_visible_gap_from_tabs(&d, &buf, 1280, name);
        assert_eq!(gap, base, "{name}页 Tab 栏到首个可见内容间隙应与进程页一致");
        match tab {
            MON_TAB_PERF => {
                assert_eq!(d.monitor_perf_view_rect().origin.y.0, body.origin.y.0, "性能页分段控件顶应贴正文顶");
                assert_eq!(
                    d.monitor_perf_chart_rect().origin.y.0,
                    body.origin.y.0 + 38,
                    "性能页概览图卡顶应距正文顶 38px（与页头保持 12px 可见间隙）"
                );
                let rail = d.monitor_perf_rail_rect();
                let top_px = buf[body.origin.y.0 as usize * 1280 + (rail.origin.x.0 + rail.w.0 / 2) as usize];
                assert_ne!(top_px, rgb(crate::T_BG2), "性能设备栏选中卡顶边应画在正文顶");
            }
            MON_TAB_SERVICES | MON_TAB_STARTUP | MON_TAB_CONNS => {
                assert_eq!(
                    d.monitor_list_rect().origin.y.0,
                    body.origin.y.0 + 22,
                    "{name}页列表应贴表头分隔线下方 2px"
                );
            }
            MON_TAB_COMPONENTS | MON_TAB_SETTINGS => {
                assert_eq!(d.monitor_cfg_nav_item_rect(0).origin.y.0, body.origin.y.0, "{name}页导航首项顶应贴正文顶");
                let row0 = d.monitor_cfg_row_rect(tab == MON_TAB_SETTINGS, 0, 0);
                assert_eq!(row0.origin.y.0, body.origin.y.0, "{name}页设置首行顶应贴正文顶");
            }
            _ => {}
        }
    }

    // 历史页：最近子态与 30 天子态都要对齐。
    let (hx, hy) = center(d.monitor_tab_rect(MON_TAB_HIST as usize));
    d.on_click(hx, hy);
    let (r0x, r0y) = center(d.monitor_hist_range_rect(0));
    d.on_click(r0x, r0y);
    let _ = d.on_pointer_move(5, 5, false);
    let buf = render_full(&d);
    if let Ok(path) = std::env::var("AUI_CARD_DUMP") {
        dump_ppm(&format!("{path}-853-hist-recent.ppm"), &buf, 1280, 800);
    }
    assert_eq!(
        top_visible_gap_from_tabs(&d, &buf, 1280, "历史·最近"),
        base,
        "历史页最近视图 Tab 栏到首个可见内容间隙应与进程页一致"
    );
    let (r1x, r1y) = center(d.monitor_hist_range_rect(1));
    d.on_click(r1x, r1y);
    let _ = d.on_pointer_move(5, 5, false);
    let buf = render_full(&d);
    if let Ok(path) = std::env::var("AUI_CARD_DUMP") {
        dump_ppm(&format!("{path}-853-hist30.ppm"), &buf, 1280, 800);
    }
    assert_eq!(
        top_visible_gap_from_tabs(&d, &buf, 1280, "历史·30 天"),
        base,
        "历史页 30 天视图 Tab 栏到首个可见内容间隙应与进程页一致"
    );
    assert_eq!(d.monitor_list_rect().origin.y.0, body.origin.y.0 + 118, "历史 30 天列表顶应距正文顶 118px");

    // 性能页：概览与详情共用页头，详情态也要保持同一顶部间隙。
    let (px, py) = center(d.monitor_tab_rect(MON_TAB_PERF as usize));
    d.on_click(px, py);
    let vr = d.monitor_perf_view_rect();
    d.on_click(vr.origin.x.0 + vr.w.0 * 3 / 4, vr.origin.y.0 + vr.h.0 / 2);
    let _ = d.on_pointer_move(5, 5, false);
    assert_eq!(d.monitor.perf_view(), 1, "性能页应已切到详情视图");
    let buf = render_full(&d);
    if let Ok(path) = std::env::var("AUI_CARD_DUMP") {
        dump_ppm(&format!("{path}-853-perf-detail.ppm"), &buf, 1280, 800);
    }
    assert_eq!(
        top_visible_gap_from_tabs(&d, &buf, 1280, "性能·详情"),
        base,
        "性能详情页 Tab 栏到首个可见内容间隙应与进程页一致"
    );
}

/// ADR-853：800×600 窄布局下九个页签与历史 30 天子态同样保持 8px 顶部间隙。
#[test]
fn monitor_all_tabs_top_gap_equals_process_8px_narrow() {
    let mut d = Desktop::new(800, 600);
    open_monitor(&mut d);
    let _ = d.on_pointer_move(5, 5, false);
    assert!(!d.monitor_wide(), "800×600 应进入窄布局");
    let body = d.monitor_body_rect();
    let tabs = d.monitor_tabs_rect();
    assert_eq!(body.origin.y.0 - (tabs.origin.y.0 + tabs.h.0), 8, "窄布局正文顶应距 Tab 栏底 8px");
    let buf = render_full(&d);
    let base = top_visible_gap_from_tabs(&d, &buf, 800, "进程窄布局");
    assert_eq!(base, 8, "窄布局进程页 Tab 栏到首个可见内容应为 8px");
    for (tab, name) in [
        (MON_TAB_PERF, "性能"),
        (MON_TAB_SERVICES, "服务"),
        (MON_TAB_STARTUP, "启动"),
        (MON_TAB_CONNS, "连接"),
        (MON_TAB_COMPONENTS, "组件"),
        (MON_TAB_SETTINGS, "设置"),
        (MON_TAB_ABOUT, "关于"),
    ] {
        let (tx, ty) = center(d.monitor_tab_rect(tab as usize));
        d.on_click(tx, ty);
        let _ = d.on_pointer_move(5, 5, false);
        let buf = render_full(&d);
        let gap = top_visible_gap_from_tabs(&d, &buf, 800, name);
        assert_eq!(gap, base, "{name}页窄布局 Tab 栏到首个可见内容间隙应与进程页一致");
    }
    let (hx, hy) = center(d.monitor_tab_rect(MON_TAB_HIST as usize));
    d.on_click(hx, hy);
    let (r0x, r0y) = center(d.monitor_hist_range_rect(0));
    d.on_click(r0x, r0y);
    let _ = d.on_pointer_move(5, 5, false);
    let buf = render_full(&d);
    assert_eq!(
        top_visible_gap_from_tabs(&d, &buf, 800, "历史·最近窄布局"),
        base,
        "窄布局历史最近视图应与进程页一致"
    );
    // 窄布局下 30 天按钮落在 Dock 覆盖区，直接切状态避免测试点击被 Dock 抢走。
    d.monitor.set_hist30(true);
    let _ = d.on_pointer_move(5, 5, false);
    let buf = render_full(&d);
    if let Ok(path) = std::env::var("AUI_CARD_DUMP") {
        dump_ppm(&format!("{path}-853-narrow-hist30.ppm"), &buf, 800, 600);
    }
    assert_eq!(
        top_visible_gap_from_tabs(&d, &buf, 800, "历史·30 天窄布局"),
        base,
        "窄布局历史 30 天视图应与进程页一致"
    );
}
/// ADR-854：性能概览底部规格网格的外框，与上方图表卡片左右边框像素对齐。
#[test]
fn monitor_perf_stats_grid_outer_borders_align_with_chart_card() {
    fn scan_vline(buf: &[u32], y: u16, x0: u16, x1: u16, line: u32) -> u16 {
        let mut x = x0;
        while x <= x1 {
            if px(buf, x, y) == line {
                return x;
            }
            x += 1;
        }
        panic!("y={y} 在 x={x0}..={x1} 范围内未找到卡片描边");
    }
    fn check(d: &Desktop, buf: &[u32], tag: &str) {
        let chart = d.monitor_perf_chart_rect();
        let stats = d.monitor_perf_stats_rect();
        assert_eq!(chart.origin.x.0, stats.origin.x.0, "{tag}：统计网格左缘应与图表卡片同起点");
        assert_eq!(
            chart.origin.x.0 + chart.w.0,
            stats.origin.x.0 + stats.w.0,
            "{tag}：统计网格右缘应与图表卡片同宽"
        );
        let line = rgb(crate::T_LINE);
        let chart_y = chart.origin.y.0 + chart.h.0 / 2;
        let cx0 = scan_vline(buf, chart_y, chart.origin.x.0, chart.origin.x.0 + 4, line);
        let cx1 = scan_vline(
            buf,
            chart_y,
            chart.origin.x.0 + chart.w.0 - 8,
            chart.origin.x.0 + chart.w.0 - 1,
            line,
        );
        let mut row = 0u16;
        while row < 2 {
            let y = stats.origin.y.0 + stats.h.0 * (2 * row + 1) / 4;
            let sx0 = scan_vline(buf, y, stats.origin.x.0, stats.origin.x.0 + 4, line);
            let sx1 = scan_vline(
                buf,
                y,
                stats.origin.x.0 + stats.w.0 - 8,
                stats.origin.x.0 + stats.w.0 - 1,
                line,
            );
            assert_eq!(sx0, cx0, "{tag}：第 {} 行最左统计卡左边框应与上方图卡左边框像素对齐", row + 1);
            assert_eq!(sx1, cx1, "{tag}：第 {} 行最右统计卡右边框应与上方图卡右边框像素对齐", row + 1);
            row += 1;
        }
    }

    let mut d = Desktop::new(1280, 800);
    open_monitor(&mut d);
    // CPU 0：live 实时规格格（paint_perf_stat_cell）。
    let g0 = d.monitor_proc_gauge_rect(0);
    let (gx, gy) = center(g0);
    d.on_click(gx, gy);
    let _ = d.on_pointer_move(5, 5, false);
    assert_eq!(d.monitor.tab, MON_TAB_PERF, "点击 CPU 指标卡应进入性能页");
    assert_eq!(d.monitor.perf_dev(), 0, "CPU 指标卡应选中 CPU 0");
    let buf = render_full(&d);
    check(&d, &buf, "CPU 0 概览");

    // GPU 0：演示静态规格格（paint_static_stats_grid，4×2 共 8 项，对应用户截图）。
    let gpu = d.monitor_perf_dev_rect(6);
    let (ux, uy) = center(gpu);
    d.on_click(ux, uy);
    let _ = d.on_pointer_move(5, 5, false);
    assert_eq!(d.monitor.perf_dev(), 6, "点击设备栏应选中 GPU 0");
    let buf = render_full(&d);
    if let Ok(path) = std::env::var("AUI_CARD_DUMP") {
        dump_ppm(&format!("{path}-854-gpu0.ppm"), &buf, 1280, 800);
    }
    check(&d, &buf, "GPU 0 概览");
}

// ---- ADR-855：设置 / 组件页固定宽卡片、真正下拉菜单、导航圆角与文字垂直居中 ----

fn cfg855_sync(d: &Desktop, buf: &mut [u32], u: &crate::Update) {
    let (w, h) = d.screen();
    for k in 0..u.len() {
        if let Some(r) = u.get(k) {
            let mut mt = MemoryTarget::new(buf, w, h, w as usize);
            d.render(&mut mt, r);
        }
    }
}

fn cfg855_assert_vcenter(buf: &[u32], r: Rect, x0: u16, x1: u16, fill: u32, tag: &str) {
    let mut min_y = u16::MAX;
    let mut max_y = 0u16;
    let mut y = r.origin.y.0 + 1;
    while y < r.origin.y.0 + r.h.0 - 1 {
        let mut x = x0;
        while x < x1 {
            if px(buf, x, y) != fill {
                if y < min_y {
                    min_y = y;
                }
                if y > max_y {
                    max_y = y;
                }
            }
            x += 1;
        }
        y += 1;
    }
    assert!(min_y != u16::MAX, "{tag} 应存在文字墨迹");
    let top = min_y - r.origin.y.0;
    let bottom = r.origin.y.0 + r.h.0 - 1 - max_y;
    // 整数像素居中：余数 1px 落在下方（top <= bottom），上下留白差不得超过 1px。
    assert!(
        top <= bottom && bottom - top <= 1,
        "{tag} 文字未垂直居中：上留白 {top}px，下留白 {bottom}px（y={} h={}）",
        r.origin.y.0,
        r.h.0
    );
}

/// ADR-857：组件 / 设置页左导航（132）+ 固定 8px 间隙 + 右侧卡片列（上限 720）作为整体
/// 在正文内左右居中；固定间隙不随界面宽度变化，卡片列宽固定 720 上限（窄屏收缩），顶/底对齐导航。
#[test]
fn monitor_cfg_group_centered_with_fixed_nav_gap_across_sizes() {
    let mut wide_widths = Vec::new();
    let mut nav_gaps = Vec::new();
    let mut wide_group_widths = Vec::new();
    let mut margins = Vec::new();
    for (sw, sh) in [(1280u16, 800u16), (1600, 1000), (800, 600)] {
        let mut d = Desktop::new(sw, sh);
        d.wins[crate::App::Monitor.index()].open = true;
        d.monitor.set_tab(MON_TAB_SETTINGS);
        let body = d.monitor_body_rect();
        let nav = d.monitor_cfg_nav_rect();
        let pane = d.monitor_cfg_pane_rect();
        let p = d.monitor_cfg_panel_rect();
        let expect_w = pane.w.0.min(crate::MON_CFG_CARD_MAX_W);
        assert_eq!(p.w.0, expect_w, "{sw}x{sh} 卡片列宽度应为 min(可用宽, 720)");
        assert!(p.w.0 <= 720, "{sw}x{sh} 卡片列不得超过 720px 固定上限");
        assert_eq!(p.origin.y.0, pane.origin.y.0, "{sw}x{sh} 卡片列顶边应与导航对齐");
        assert_eq!(p.h.0, pane.h.0, "{sw}x{sh} 卡片列底边应与导航对齐");
        // 左导航右缘到右侧卡片列左缘固定 8px，不因窗口/屏幕变宽而增大。
        let nav_gap = p.origin.x.0 - (nav.origin.x.0 + nav.w.0);
        assert_eq!(
            nav_gap, crate::MON_CFG_NAV_GAP,
            "{sw}x{sh} 左导航与右侧卡片列间隙应固定为 8px（不得随界面变化）"
        );
        assert_eq!(nav_gap, 8, "{sw}x{sh} 固定间隙数值应为 8px");
        assert_eq!(
            p.origin.x.0, pane.origin.x.0,
            "{sw}x{sh} 卡片列应紧贴导航固定间隙后的可用区起点"
        );
        // ADR-857：整体（导航 + 8px + 卡片列）在正文内左右居中，左留白 == 右留白（余数 ≤1px）。
        let left_margin = nav.origin.x.0 - body.origin.x.0;
        let right_margin = (body.origin.x.0 + body.w.0) - (p.origin.x.0 + p.w.0);
        assert!(
            left_margin.abs_diff(right_margin) <= 1,
            "{sw}x{sh} 左导航+卡片列整体应左右居中：左留白 {left_margin}px 右留白 {right_margin}px"
        );
        assert_eq!(
            p.origin.x.0 + p.w.0 - nav.origin.x.0,
            nav.w.0 + crate::MON_CFG_NAV_GAP + p.w.0,
            "{sw}x{sh} 组宽应 = 导航宽 + 8px 间隙 + 卡片列宽"
        );
        margins.push((left_margin, right_margin, sw > 800));
        nav_gaps.push(nav_gap);
        assert!(
            p.origin.x.0 + p.w.0 <= pane.origin.x.0 + pane.w.0,
            "{sw}x{sh} 卡片列不得越过可用区域右界"
        );
        let row = d.monitor_cfg_row_rect(true, 0, 0);
        assert_eq!(row.origin.x.0, p.origin.x.0, "{sw}x{sh} 卡片行应与卡片列左缘对齐");
        assert_eq!(row.w.0, p.w.0, "{sw}x{sh} 卡片行应与卡片列等宽");
        if pane.w.0 >= 720 {
            assert_eq!(p.w.0, 720, "{sw}x{sh} 宽布局卡片列应固定 720px");
            wide_widths.push(p.w.0);
            let group_w = p.origin.x.0 + p.w.0 - nav.origin.x.0;
            assert_eq!(group_w, 860, "{sw}x{sh} 宽布局整体组宽应固定 860px");
            wide_group_widths.push(group_w);
            assert!(left_margin > 0, "{sw}x{sh} 宽布局导航不得再贴正文左缘，应整体居中");
        }
    }
    assert_eq!(nav_gaps.len(), 3);
    assert!(nav_gaps.iter().all(|g| *g == 8), "三种尺寸下导航到卡片列间隙必须恒为 8px");
    assert_eq!(wide_widths.len(), 2, "应覆盖 1280 与 1600 两种宽屏");
    assert_eq!(wide_widths[0], wide_widths[1], "窗口/屏幕变宽时卡片列宽度不得跟着扩大");
    assert_eq!(wide_group_widths[0], wide_group_widths[1], "窗口/屏幕变宽时整体组宽不得跟着扩大");
    for (l, r, wide) in margins {
        assert!(l.abs_diff(r) <= 1, "左右留白必须对称：左 {l}px 右 {r}px");
        if wide {
            assert!(l > 0 || r > 0, "宽屏应留出左右居中边距");
        }
    }
}

/// ADR-855：设置页「字体大小」与组件页首行下拉：点击展开、浮层优先悬停/命中、选具体项生效、
/// 点菜单外只收起、Esc 收起、点监视器外收起；每次交互的脏区渲染都与整屏一致。
#[test]
fn monitor_cfg_dropdown_opens_picks_hover_and_closes() {
    let mut d = Desktop::new(1280, 800);
    open_monitor(&mut d);
    d.monitor.set_tab(MON_TAB_SETTINGS);
    let _ = d.on_pointer_move(5, 5, false);
    let mut buf = render_full(&d);

    // 1) ADR-859：点「字体大小」选项行左侧/文字区域不展开也不改值；只有点右侧胶囊才展开。
    let row4 = d.monitor_cfg_row_rect(true, 0, 4);
    let sel = d.monitor_cfg_select_rect(true, 0, 4).expect("字体大小行应有下拉胶囊");
    let (lx, ly) = (row4.origin.x.0 + 40, row4.origin.y.0 + row4.h.0 / 2);
    assert!(!crate::rect_contains(sel, lx, ly), "负样本点击点应落在胶囊外");
    let u = d.on_click(lx, ly);
    assert!(!d.monitor.cfg_dropdown_open(), "点选项行左侧文字不应展开下拉菜单");
    assert_eq!(d.monitor.set_row_state(4).0, 0, "点行左侧不应改值");
    cfg855_sync(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d), "点行左侧后的脏区渲染应匹配整屏");
    let (rx, ry) = center(sel);
    let u = d.on_click(rx, ry);
    assert!(d.monitor.cfg_dropdown_open(), "点右侧下拉胶囊应展开下拉菜单");
    assert_eq!(d.monitor.cfg_dropdown_row(), 4, "应记住展开的是字体大小行");
    assert_eq!(d.monitor.set_row_state(4).0, 0, "展开菜单本身不应直接改值");
    cfg855_sync(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d), "打开下拉菜单后的脏区渲染应匹配整屏");
    assert_eq!(sel.origin.y.0, row4.origin.y.0 + 12, "下拉胶囊应位于行内 y+12");
    assert!(
        sel.origin.x.0 >= row4.origin.x.0
            && sel.origin.x.0 + sel.w.0 <= row4.origin.x.0 + row4.w.0,
        "下拉胶囊应完整落在固定宽卡片内"
    );
    let menu = d.monitor_cfg_dd_menu_rect(true, 0, 4).expect("展开后应可计算菜单矩形");
    assert_eq!(menu.origin.y.0, sel.origin.y.0 + sel.h.0 + 4, "菜单应贴胶囊下方 4px");
    let body = d.monitor_body_rect();
    assert!(
        menu.origin.x.0 >= body.origin.x.0
            && menu.origin.x.0 + menu.w.0 <= body.origin.x.0 + body.w.0
            && menu.origin.y.0 + menu.h.0 <= body.origin.y.0 + body.h.0,
        "下拉菜单应完整落在监视器正文内"
    );
    let i0 = d.monitor_cfg_dd_item_rect(true, 0, 4, 0).expect("第 1 项");
    let i1 = d.monitor_cfg_dd_item_rect(true, 0, 4, 1).expect("第 2 项");
    let i2 = d.monitor_cfg_dd_item_rect(true, 0, 4, 2).expect("第 3 项");
    assert_eq!(i1.origin.y.0, i0.origin.y.0 + 26);
    assert_eq!(i2.origin.y.0, i1.origin.y.0 + 26);
    assert_eq!(i0.origin.x.0, menu.origin.x.0 + 4);
    assert_eq!(i0.w.0, menu.w.0 - 8);

    // 2) 悬停菜单项：浮层优先于下方卡片行命中。
    let (hx, hy) = center(i1);
    let u = d.on_pointer_move(hx, hy, false);
    assert_eq!(d.hover_rect_at(hx, hy), Some(i1), "悬停菜单项应返回该项矩形");
    cfg855_sync(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d), "悬停下拉菜单项的脏区渲染应匹配整屏");

    // 3) 点第 2 项「12 px」：直接选中该项而不是循环到下一项。
    let u = d.on_click(hx, hy);
    assert!(!d.monitor.cfg_dropdown_open(), "选中选项后菜单应收起");
    assert_eq!(d.monitor.set_row_state(4).0, 1, "点 12 px 应直接选中第 2 项");
    assert!(d.monitor.notice_str().contains("12 px"), "选中后应写演示通知");
    cfg855_sync(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));

    // 4) 点胶囊本身重新展开；点下方其它行只收起并消费本次点击。
    let sel2 = d.monitor_cfg_select_rect(true, 0, 4).unwrap();
    let (sx, sy) = center(sel2);
    let u = d.on_click(sx, sy);
    assert!(d.monitor.cfg_dropdown_open() && d.monitor.cfg_dropdown_row() == 4, "点胶囊应展开菜单");
    cfg855_sync(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    let row2 = d.monitor_cfg_row_rect(true, 0, 2);
    let (rx2, ry2) = center(row2);
    let u = d.on_click(rx2, ry2);
    assert!(!d.monitor.cfg_dropdown_open(), "点菜单外应只收起菜单");
    assert_eq!(d.monitor.set_row_state(2).0, 0, "收起菜单的点击不应触发下方行");
    cfg855_sync(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));

    // 4b) 展开状态下点当前分类导航项：收起菜单并重绘（同分类也必须清掉浮层）。
    let sel_nav = d.monitor_cfg_select_rect(true, 0, 4).unwrap();
    let (sx, sy) = center(sel_nav);
    let u = d.on_click(sx, sy);
    assert!(d.monitor.cfg_dropdown_open());
    cfg855_sync(&d, &mut buf, &u);
    let (n0x, n0y) = center(d.monitor_cfg_nav_item_rect(0));
    let u = d.on_click(n0x, n0y);
    assert!(!d.monitor.cfg_dropdown_open(), "点当前分类导航项应收起菜单");
    assert_eq!(d.monitor.set_cat(), 0);
    cfg855_sync(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d), "收起菜单后应重绘，不能留下菜单鬼影");

    // 5) Esc 收起。
    let sel3 = d.monitor_cfg_select_rect(true, 0, 4).unwrap();
    let (sx, sy) = center(sel3);
    let u = d.on_click(sx, sy);
    assert!(d.monitor.cfg_dropdown_open());
    cfg855_sync(&d, &mut buf, &u);
    let u = d.on_key(0x1B);
    assert!(!d.monitor.cfg_dropdown_open(), "Esc 应收起设置页下拉菜单");
    cfg855_sync(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));

    // 6) 点监视器内容区之外收起。
    let sel4 = d.monitor_cfg_select_rect(true, 0, 4).unwrap();
    let (sx, sy) = center(sel4);
    let u = d.on_click(sx, sy);
    assert!(d.monitor.cfg_dropdown_open());
    cfg855_sync(&d, &mut buf, &u);
    let u = d.on_click(1270, 10);
    assert!(!d.monitor.cfg_dropdown_open(), "点监视器外应收起下拉菜单");
    cfg855_sync(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));

    // 7) 组件页共用同一套下拉：点行左侧不展开；点右侧胶囊展开并选第 2 项「默认图标」。
    let (tx, ty) = center(d.monitor_tab_rect(MON_TAB_COMPONENTS as usize));
    let u = d.on_click(tx, ty);
    assert_eq!(d.monitor.tab, MON_TAB_COMPONENTS);
    cfg855_sync(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    let crow0 = d.monitor_cfg_row_rect(false, 0, 0);
    let csel0 = d.monitor_cfg_select_rect(false, 0, 0).expect("组件页首行应有下拉胶囊");
    let (clx, cly) = (crow0.origin.x.0 + 40, crow0.origin.y.0 + crow0.h.0 / 2);
    let u = d.on_click(clx, cly);
    assert!(!d.monitor.cfg_dropdown_open(), "组件页点行左侧文字不应展开下拉菜单");
    cfg855_sync(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    let (cx, cy) = center(csel0);
    let u = d.on_click(cx, cy);
    assert!(d.monitor.cfg_dropdown_open() && d.monitor.cfg_dropdown_row() == 0);
    cfg855_sync(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    let ci1 = d.monitor_cfg_dd_item_rect(false, 0, 0, 1).expect("组件页图标样式第 2 项");
    let (ix, iy) = center(ci1);
    let u = d.on_click(ix, iy);
    assert!(!d.monitor.cfg_dropdown_open());
    assert_eq!(d.monitor.comp_row_state(0).0, 1, "组件页应直接选中默认图标");
    assert!(d.monitor.notice_str().contains("默认图标"));
    cfg855_sync(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
}

/// ADR-855：左侧分类导航圆角收到 4px；导航项、下拉胶囊与下拉菜单项文字按墨迹垂直居中。
#[test]
fn monitor_cfg_nav_radius_and_text_vcenter() {
    let mut d = Desktop::new(1280, 800);
    open_monitor(&mut d);
    d.monitor.set_tab(MON_TAB_SETTINGS);
    let _ = d.on_pointer_move(5, 5, false);
    let buf = render_full(&d);
    let bg = rgb(crate::T_BG2);
    let nav0 = d.monitor_cfg_nav_item_rect(0);
    assert_eq!(
        px(&buf, nav0.origin.x.0, nav0.origin.y.0),
        bg,
        "导航选中卡片角点应保留圆角，不能是直角"
    );
    let nav_fill = px(&buf, nav0.origin.x.0 + 8, nav0.origin.y.0 + nav0.h.0 / 2);
    assert_ne!(nav_fill, bg, "导航选中卡片内部应有强调底色");
    assert_eq!(
        px(&buf, nav0.origin.x.0 + 2, nav0.origin.y.0 + 2),
        nav_fill,
        "导航选中卡片 (2,2) 应铺满选中底色（4px 圆角；旧 8px 圆角该点只在圆角边缘外侧）"
    );
    if let Ok(path) = std::env::var("AUI_CARD_DUMP") {
        dump_ppm(&format!("{path}-855-config.ppm"), &buf, 1280, 800);
    }
    cfg855_assert_vcenter(
        &buf,
        nav0,
        nav0.origin.x.0 + 12,
        nav0.origin.x.0 + nav0.w.0 - 6,
        nav_fill,
        "左侧导航选中项",
    );

    // 「字体大小」下拉胶囊（截图红框②）：13 px 文字在 22px 高度内按墨迹居中。
    let sel = d.monitor_cfg_select_rect(true, 0, 4).expect("字体大小下拉胶囊");
    let sel_fill = px(&buf, sel.origin.x.0 + 5, sel.origin.y.0 + sel.h.0 / 2);
    cfg855_assert_vcenter(
        &buf,
        sel,
        sel.origin.x.0 + 8,
        sel.origin.x.0 + sel.w.0 - 22,
        sel_fill,
        "字体大小下拉胶囊",
    );

    // 展开下拉菜单：三项文字在 26px 选项行内垂直居中。
    let (rx, ry) = center(d.monitor_cfg_select_rect(true, 0, 4).expect("字体大小下拉胶囊"));
    let _ = d.on_click(rx, ry);
    let _ = d.on_pointer_move(5, 5, false);
    let buf2 = render_full(&d);
    assert!(d.monitor.cfg_dropdown_open(), "字体大小下拉应处于展开状态");
    if let Ok(path) = std::env::var("AUI_CARD_DUMP") {
        dump_ppm(&format!("{path}-855-dropdown.ppm"), &buf2, 1280, 800);
    }
    let mut i = 0usize;
    while i < 3 {
        let ir = d.monitor_cfg_dd_item_rect(true, 0, 4, i).expect("字体大小菜单项");
        let fill = px(&buf2, ir.origin.x.0 + 4, ir.origin.y.0 + ir.h.0 / 2);
        cfg855_assert_vcenter(
            &buf2,
            ir,
            ir.origin.x.0 + 26,
            ir.origin.x.0 + ir.w.0 - 6,
            fill,
            &format!("字体大小菜单第 {} 项", i + 1),
        );
        i += 1;
    }
}

/// ADR-859：① CFG_CYCLE 行只允许点右侧下拉胶囊展开，点左侧标题/说明和行内其它位置不弹菜单；
/// ② 设置页与组件页所有 46px 普通选项行左侧「标题 + 说明」两行墨迹块在行内垂直居中。
#[test]
fn monitor_cfg_row_label_vcenter_and_capsule_only_click() {
    let mut d = Desktop::new(1280, 800);
    open_monitor(&mut d);
    d.monitor.set_tab(MON_TAB_SETTINGS);
    let _ = d.on_pointer_move(5, 5, false);
    let card_fill = rgb(crate::T_BG2);

    // 设置页：全部普通行左侧两行文字居中；下拉行仅点右侧胶囊展开。
    let mut set_rows = 0usize;
    let mut set_cycles = 0usize;
    let mut cat = 0usize;
    while cat < crate::SET_CAT_COUNT {
        let _ = d.monitor.set_set_cat(cat);
        let _ = d.on_pointer_move(5, 5, false);
        let buf = render_full(&d);
        let rows = crate::SET_CATS[cat].rows;
        let mut row = 0usize;
        while row < rows.len() {
            let rr = d.monitor_cfg_row_rect(true, cat, row);
            assert_eq!(rr.h.0, 46, "设置页选项行高度应为 46px");
            cfg855_assert_vcenter(
                &buf,
                rr,
                rr.origin.x.0 + 14,
                rr.origin.x.0 + 14 + 260,
                card_fill,
                &format!("设置页分类 {cat} 第 {row} 行左侧文字"),
            );
            set_rows += 1;
            if let Some(sel) = d.monitor_cfg_select_rect(true, cat, row) {
                let (lx, ly) = (rr.origin.x.0 + 40, rr.origin.y.0 + rr.h.0 / 2);
                assert!(!crate::rect_contains(sel, lx, ly), "负样本点击点应落在胶囊外");
                let mut b2 = render_full(&d);
                let u = d.on_click(lx, ly);
                assert!(!d.monitor.cfg_dropdown_open(), "设置页点选项行左侧不应展开下拉");
                cfg855_sync(&d, &mut b2, &u);
                assert_eq!(b2, render_full(&d), "点行左侧后的脏区渲染应匹配整屏");
                let (sx, sy) = center(sel);
                let mut b2 = render_full(&d);
                let u = d.on_click(sx, sy);
                assert!(d.monitor.cfg_dropdown_open(), "设置页点右侧胶囊应展开下拉");
                assert_eq!(d.monitor.cfg_dropdown_row(), row);
                cfg855_sync(&d, &mut b2, &u);
                assert_eq!(b2, render_full(&d), "展开下拉后的脏区渲染应匹配整屏");
                let _ = d.on_key(0x1B);
                assert!(!d.monitor.cfg_dropdown_open(), "Esc 应收起下拉");
                set_cycles += 1;
            }
            row += 1;
        }
        cat += 1;
    }
    assert!(set_rows >= 10, "应扫描覆盖设置页全部普通行");
    assert!(set_cycles >= 1, "设置页应至少覆盖一个下拉行");

    // 组件页：46px 普通行居中；84px 复选组行保留标题在上；下拉同样仅胶囊可展开。
    let (tx, ty) = center(d.monitor_tab_rect(MON_TAB_COMPONENTS as usize));
    let _ = d.on_click(tx, ty);
    assert_eq!(d.monitor.tab, MON_TAB_COMPONENTS);
    let _ = d.on_pointer_move(5, 5, false);
    let mut comp_rows = 0usize;
    let mut comp_cycles = 0usize;
    let mut c2 = 0usize;
    while c2 < crate::COMP_CAT_COUNT {
        let _ = d.monitor.set_comp_cat(c2);
        let _ = d.on_pointer_move(5, 5, false);
        let buf = render_full(&d);
        let rows = crate::COMP_CATS[c2].rows;
        let mut row = 0usize;
        while row < rows.len() {
            let rr = d.monitor_cfg_row_rect(false, c2, row);
            if rr.h.0 == 46 {
                cfg855_assert_vcenter(
                    &buf,
                    rr,
                    rr.origin.x.0 + 14,
                    rr.origin.x.0 + 14 + 260,
                    card_fill,
                    &format!("组件页分类 {c2} 第 {row} 行左侧文字"),
                );
                comp_rows += 1;
            } else {
                assert_eq!(rr.h.0, 84, "组件页非普通行应为 84px 复选组");
            }
            if let Some(sel) = d.monitor_cfg_select_rect(false, c2, row) {
                let (lx, ly) = (rr.origin.x.0 + 40, rr.origin.y.0 + rr.h.0 / 2);
                let mut b2 = render_full(&d);
                let u = d.on_click(lx, ly);
                assert!(!d.monitor.cfg_dropdown_open(), "组件页点选项行左侧不应展开下拉");
                cfg855_sync(&d, &mut b2, &u);
                assert_eq!(b2, render_full(&d), "点行左侧后的脏区渲染应匹配整屏");
                let (sx, sy) = center(sel);
                let mut b2 = render_full(&d);
                let u = d.on_click(sx, sy);
                assert!(d.monitor.cfg_dropdown_open(), "组件页点右侧胶囊应展开下拉");
                assert_eq!(d.monitor.cfg_dropdown_row(), row);
                cfg855_sync(&d, &mut b2, &u);
                assert_eq!(b2, render_full(&d), "展开下拉后的脏区渲染应匹配整屏");
                let _ = d.on_key(0x1B);
                comp_cycles += 1;
            }
            row += 1;
        }
        c2 += 1;
    }
    assert!(comp_rows >= 6, "应扫描覆盖组件页全部普通行");
    assert!(comp_cycles >= 1, "组件页应至少覆盖一个下拉行");
}
