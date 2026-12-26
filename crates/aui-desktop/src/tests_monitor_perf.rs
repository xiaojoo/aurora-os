//! ADR-847：任务监视器性能页详情、顶部指标卡跳转、图表悬停与进程页去侧栏宿主验收。

use aui_core::Rect;
use aui_render::MemoryTarget;

use crate::{rect, rgb, Desktop, Update, MON_TAB_PERF, MON_TAB_PROCS, MOCK_DEVICES, MOCK_DEV_COUNT};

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

fn sync_dirty(d: &Desktop, buf: &mut [u32], u: &Update) {
    for k in 0..u.len() {
        if let Some(r) = u.get(k) {
            render_into(d, buf, r);
        }
    }
}

fn px(buf: &[u32], x: u16, y: u16) -> u32 {
    buf[y as usize * 1280 + x as usize]
}

fn center(r: Rect) -> (u16, u16) {
    (r.origin.x.0 + r.w.0 / 2, r.origin.y.0 + r.h.0 / 2)
}

fn open_monitor(d: &mut Desktop) {
    let r = d.dock_item_rect(3);
    d.on_click(r.origin.x.0 + r.w.0 / 2, r.origin.y.0 + r.h.0 / 2);
}

fn open_perf(d: &mut Desktop) {
    open_monitor(d);
    let (tx, ty) = center(d.monitor_tab_rect(MON_TAB_PERF as usize));
    d.on_click(tx, ty);
}

fn click_detail_seg(d: &mut Desktop, detail: bool) {
    let seg = d.monitor_perf_view_rect();
    let x = if detail {
        seg.origin.x.0 + seg.w.0 * 3 / 4
    } else {
        seg.origin.x.0 + seg.w.0 / 4
    };
    d.on_click(x, seg.origin.y.0 + seg.h.0 / 2);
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

fn maybe_dump(suffix: &str, buf: &[u32]) {
    if let Ok(path) = std::env::var("AUI_PERF_DUMP") {
        dump_ppm(&format!("{path}-{suffix}.ppm"), buf, 1280, 800);
    }
}

fn count_diff(a: &[u32], b: &[u32], r: Rect) -> usize {
    let mut n = 0usize;
    let mut y = r.origin.y.0;
    while y < r.origin.y.0 + r.h.0 {
        let mut x = r.origin.x.0;
        while x < r.origin.x.0 + r.w.0 {
            if px(a, x, y) != px(b, x, y) {
                n += 1;
            }
            x += 1;
        }
        y += 1;
    }
    n
}

#[test]
fn monitor_gauge_cards_jump_to_perf_options() {
    let mut d = Desktop::new(1280, 800);
    open_monitor(&mut d);
    // CPU→0 / 内存→1 / 磁盘→2 / 网络→4(WLAN) / GPU→6(GPU 0)
    let expected = [0usize, 1, 2, 4, 6];
    for (g, want) in expected.iter().enumerate() {
        assert_eq!(d.monitor.tab, MON_TAB_PROCS);
        let gr = d.monitor_proc_gauge_rect(g);
        let (x, y) = center(gr);
        assert_eq!(d.hover_rect_at(x, y), Some(gr), "第 {g} 张仪表卡应参与悬停命中");
        let u = d.on_click(x, y);
        assert_eq!(d.monitor.tab, MON_TAB_PERF, "点击第 {g} 张指标卡应切到性能页");
        assert_eq!(d.monitor.perf_dev() as usize, *want, "第 {g} 张指标卡应选中对应设备");
        assert!(u.len() > 0, "跳转必须返回脏区");
        sync_dirty(&d, &mut render_full(&d), &u);
        let (tx, ty) = center(d.monitor_tab_rect(MON_TAB_PROCS as usize));
        d.on_click(tx, ty);
        assert_eq!(d.monitor.tab, MON_TAB_PROCS);
    }
    // 越界卡号不得改 tab / 设备。
    let saved = d.monitor.tab;
    assert!(!d.monitor.open_perf_from_gauge(5));
    assert_eq!(d.monitor.tab, saved);
}

#[test]
fn monitor_perf_view_segment_toggles_overview_and_detail() {
    let mut d = Desktop::new(1280, 800);
    open_perf(&mut d);
    let _ = d.on_pointer_move(5, 5, false);
    assert_eq!(d.monitor.perf_view(), 0);
    let overview = render_full(&d);
    maybe_dump("overview-cpu-demo", &overview);

    let seg = d.monitor_perf_view_rect();
    let panel = d.monitor_perf_panel_rect();
    assert!(seg.origin.y.0 >= panel.origin.y.0);
    assert!(seg.origin.x.0 + seg.w.0 < panel.origin.x.0 + panel.w.0, "分段控件应在面板内");

    let mut buf = overview.clone();
    let u = d.on_click(seg.origin.x.0 + seg.w.0 * 3 / 4, seg.origin.y.0 + seg.h.0 / 2);
    assert_eq!(d.monitor.perf_view(), 1, "点分段右侧应进入详情");
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d), "切到详情的脏区必须与全量一致");
    let detail = render_full(&d);
    maybe_dump("detail-cpu-demo", &detail);
    assert!(
        count_diff(&overview, &detail, panel) > 20_000,
        "详情页应呈现明显多于概览的档案/曲线/传感器内容"
    );

    let u = d.on_click(seg.origin.x.0 + seg.w.0 / 4, seg.origin.y.0 + seg.h.0 / 2);
    assert_eq!(d.monitor.perf_view(), 0, "点分段左侧应回到概览");
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
}

#[test]
fn monitor_perf_detail_has_full_device_profile_and_charts() {
    let mut d = Desktop::new(1280, 800);
    open_perf(&mut d);
    click_detail_seg(&mut d, true);
    let _ = d.on_pointer_move(5, 5, false);
    let panel = d.monitor_perf_panel_rect();
    let info = d.monitor_perf_info_rect();
    let c0 = d.monitor_perf_detail_chart_rect(0);
    let c1 = d.monitor_perf_detail_chart_rect(1);
    let sensors = d.monitor_perf_sensors_rect();
    for r in [info, c0, c1, sensors] {
        assert!(r.origin.x.0 >= panel.origin.x.0 && r.origin.x.0 + r.w.0 <= panel.origin.x.0 + panel.w.0);
        assert!(r.origin.y.0 >= panel.origin.y.0 && r.origin.y.0 + r.h.0 <= panel.origin.y.0 + panel.h.0);
    }
    assert_eq!(c0.origin.y.0, c1.origin.y.0, "双曲线应同顶");
    assert_eq!(c0.h.0, c1.h.0, "双曲线应等高");
    assert!(c0.w.0 > 350 && c1.w.0 > 350, "双曲线宽度应充分利用面板");
    assert_eq!(c0.origin.y.0 + c0.h.0 + 8, sensors.origin.y.0, "传感器卡应紧接双曲线下方并留 8px");
    assert!(info.h.0 >= 118, "处理器信息卡应容纳 5 行档案 + 指令集标签");

    // 10 项设备都要有完整档案：≥5 行信息、标签、双曲线元数据、4 组传感器。
    for i in 0..MOCK_DEV_COUNT {
        let d = &MOCK_DEVICES[i].detail;
        assert!(!d.chip.is_empty(), "设备 {i} 缺型号标签");
        assert!(d.info.len() >= 5, "设备 {i} 档案不足 5 行");
        assert!(!d.tags.is_empty(), "设备 {i} 缺能力标签");
        assert!(d.sensor_groups.len() == 4, "设备 {i} 应有 4 列指标组");
        for g in d.sensor_groups {
            assert!(g.rows.len() >= 3, "设备 {i} 分组 {} 行数不足", g.title);
        }
    }
    assert_eq!(MOCK_DEVICES[0].detail.info_title, "处理器信息");
    assert_eq!(MOCK_DEVICES[0].detail.sensor_title, "内部传感器");
    assert!(MOCK_DEVICES[0].detail.tags.contains(&"AVX-VNNI"));
    assert!(MOCK_DEVICES[0].detail.chart_sub.contains("°C"));
    assert!(MOCK_DEVICES[0].detail.chart_sub.contains("W"));

    let cpu_buf = render_full(&d);
    assert_eq!(
        px(&cpu_buf, info.origin.x.0 + info.w.0 / 2, info.origin.y.0),
        rgb(crate::T_LINE),
        "详情页设备档案卡顶边应有卡片描边"
    );
    assert_eq!(
        px(&cpu_buf, sensors.origin.x.0 + sensors.w.0 / 2, sensors.origin.y.0),
        rgb(crate::T_LINE),
        "详情页传感器卡顶边应有卡片描边"
    );

    // 切到 GPU 0 后仍保持详情视图，且内容随设备切换。
    let (gx, gy) = center(d.monitor_perf_dev_rect(6));
    let u = d.on_click(gx, gy);
    assert_eq!(d.monitor.perf_dev(), 6);
    assert_eq!(d.monitor.perf_view(), 1, "切设备应保留详情视图");
    let mut buf = cpu_buf.clone();
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    let gpu_buf = render_full(&d);
    maybe_dump("detail-gpu-demo", &gpu_buf);
    assert!(
        count_diff(&cpu_buf, &gpu_buf, panel) > 8_000,
        "GPU 详情页应与 CPU 详情页明显不同"
    );
}

#[test]
fn monitor_perf_chart_hover_has_crosshair_tooltip_and_dirty_matches_full() {
    let mut d = Desktop::new(1280, 800);
    open_perf(&mut d);
    click_detail_seg(&mut d, false);
    let _ = d.on_pointer_move(5, 5, false);
    let base = render_full(&d);
    let chart = d.monitor_perf_chart_rect();
    let plot = d.monitor_perf_overview_plot_rect();
    let hx = plot.origin.x.0 + plot.w.0 * 2 / 3;
    let hy = plot.origin.y.0 + plot.h.0 / 2;

    // 图例/标题区域不是绘图区，不触发图表悬停。
    assert_eq!(d.monitor_perf_chart_hover_rect(chart.origin.x.0 + 8, chart.origin.y.0 + 8), None);
    let u = d.on_pointer_move(hx, hy, false);
    assert!(u.len() > 0, "进入绘图区必须标脏图表");
    assert_eq!(d.monitor_perf_chart_hover_rect(hx, hy), Some(chart));
    let mut buf = base.clone();
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d), "悬停局部重绘必须与全量一致");
    maybe_dump("hover-overview", &buf);

    // 十字线贯穿绘图区，tooltip 出现在图表顶部区域。
    let mut line_changed = 0usize;
    let mut y = plot.origin.y.0 + 2;
    while y < plot.origin.y.0 + plot.h.0 - 2 {
        if px(&buf, hx, y) != px(&base, hx, y) {
            line_changed += 1;
        }
        y += 1;
    }
    assert!(
        line_changed > (plot.h.0 as usize) / 2,
        "十字线应贯穿绘图区（changed={line_changed}）"
    );
    let tip_band = rect(chart.origin.x.0 + 6, chart.origin.y.0 + 6, chart.w.0 - 12, 58);
    assert!(
        count_diff(&base, &buf, tip_band) > 200,
        "悬停应绘制时间/数值 tooltip 浮层"
    );

    // 同一张图内移动：旧新图表卡相同，也必须返回图表脏区并跟随鼠标。
    let hx2 = plot.origin.x.0 + plot.w.0 / 3;
    let u = d.on_pointer_move(hx2, hy, false);
    assert!(u.len() > 0, "同一图表内移动也必须标脏");
    let mut buf2 = buf.clone();
    sync_dirty(&d, &mut buf2, &u);
    assert_eq!(buf2, render_full(&d), "图内移动局部重绘必须与全量一致");
    assert_ne!(
        px(&buf2, hx2, plot.origin.y.0 + 10),
        px(&base, hx2, plot.origin.y.0 + 10),
        "十字线应跟随指针到新列"
    );
    assert_eq!(
        px(&buf2, hx, plot.origin.y.0 + 10),
        px(&base, hx, plot.origin.y.0 + 10),
        "离开旧列后旧十字线应消失"
    );

    // 移出图表后恢复 baseline（无残影）。
    let u = d.on_pointer_move(5, 5, false);
    let mut buf3 = buf2.clone();
    sync_dirty(&d, &mut buf3, &u);
    assert_eq!(buf3, base, "移出图表后应恢复无悬停画面");
    assert_eq!(buf3, render_full(&d));

    // 详情页两张曲线也分别支持悬停与脏区重绘。
    click_detail_seg(&mut d, true);
    let _ = d.on_pointer_move(5, 5, false);
    let detail_base = render_full(&d);
    for i in 0..2 {
        let ch = d.monitor_perf_detail_chart_rect(i);
        let pl = d.monitor_perf_detail_plot_rect(i);
        let (cx, cy) = center(pl);
        let u = d.on_pointer_move(cx, cy, false);
        assert_eq!(d.monitor_perf_chart_hover_rect(cx, cy), Some(ch));
        assert!(u.len() > 0);
        let mut db = detail_base.clone();
        sync_dirty(&d, &mut db, &u);
        assert_eq!(db, render_full(&d));
        maybe_dump(&format!("hover-detail-{i}"), &db);
        assert!(count_diff(&detail_base, &db, ch) > 300, "详情曲线 {i} 应显示悬停提示");
        let _ = d.on_pointer_move(5, 5, false);
    }
}

#[test]
fn monitor_proc_page_removed_side_panel_but_keeps_gauge_hover() {
    let mut d = Desktop::new(1280, 800);
    open_monitor(&mut d);
    let body = d.monitor_body_rect();
    let card = d.monitor_proc_card_rect();
    let old_side_point = (
        body.origin.x.0 + body.w.0 - 120,
        body.origin.y.0 + 240,
    );
    // 旧「本机配置」区域落点现在属于进程列表行，不再是独立侧栏控件。
    let hit = d.hover_rect_at(old_side_point.0, old_side_point.1);
    assert_ne!(hit, Some(card), "旧侧栏区域不应返回整块侧栏命中");
    if let Some(r) = hit {
        assert!(r.origin.x.0 >= card.origin.x.0 && r.origin.x.0 + r.w.0 <= card.origin.x.0 + card.w.0);
        assert!(r.w.0 > 400, "旧侧栏区域应命中进程列表行/表头");
    }
    // 仪表卡悬停仍按原几何命中（用于可点击反馈）。
    let gr = d.monitor_proc_gauge_rect(3);
    let (gx, gy) = center(gr);
    assert_eq!(d.hover_rect_at(gx, gy), Some(gr));
    assert_eq!(d.monitor.tab, MON_TAB_PROCS);

    // 窗口未打开时，性能图表悬停不得生效。
    let closed = Desktop::new(1280, 800);
    assert_eq!(closed.monitor_perf_chart_hover_rect(200, 200), None);
}