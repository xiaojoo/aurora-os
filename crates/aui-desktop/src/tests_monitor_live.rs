//! ADR-839/840：任务监视器性能/服务/启动/30 天历史 live 视图的宿主验收。
//!
//! 单列文件，避免和并行编辑器改动的 `tests.rs` 尾部互相覆盖。

use aui_core::Rect;
use aui_render::MemoryTarget;

use crate::{rect, App, Desktop, Update};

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

fn render_into(d: &Desktop, buf: &mut [u32], clip: Rect) {
    let (w, h) = d.screen();
    let mut mt = MemoryTarget::new(buf, w, h, w as usize);
    d.render(&mut mt, clip);
}

fn open_monitor(d: &mut Desktop) {
    let (x, y) = center(d.dock_item_rect(3));
    d.on_click(x, y);
}

fn sync_dirty(d: &Desktop, buf: &mut [u32], u: &Update) {
    for k in 0..u.len() {
        if let Some(r) = u.get(k) {
            render_into(d, buf, r);
        }
    }
}

#[test]
fn monitor_live_perf_view_uses_real_snapshots() {
    let mut d = screen();
    open_monitor(&mut d);
    let mut buf = render_full(&d);

    let mut p1 = crate::PerfSnapshot::EMPTY;
    p1.tsc = 1_000_000_000_000;
    p1.uptime_ms = 10_000;
    p1.cores_online = 4;
    p1.core_busy[0] = 10_000_000_000;
    p1.core_busy[1] = 10_000_000_000;
    p1.core_busy[2] = 10_000_000_000;
    p1.core_busy[3] = 10_000_000_000;
    p1.mem_total_pages = 1000;
    p1.mem_free_pages = 400;
    p1.root_mounted = true;
    p1.root_read_only = true;
    p1.root_total_bytes = 10_000;
    p1.root_used_bytes = 2_500;
    p1.root_files = 3;
    p1.root_dirs = 2;
    p1.net_present = true;
    p1.net_ip = [10, 0, 2, 15];
    p1.net_mac = [0x52, 0x54, 0x00, 0x12, 0x34, 0x56];
    p1.net_rx_bytes = 4096;
    p1.net_tx_bytes = 1024;
    p1.net_rx_packets = 10;
    p1.net_tx_packets = 4;
    let u = d.apply_perf_snapshot(&p1);
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    assert!(d.monitor.perf_live());
    assert_eq!(d.monitor.perf_device_count(), crate::MOCK_DEV_COUNT);
    assert_eq!(d.monitor.perf_device_count(), 10);
    assert_eq!(d.monitor.root_files(), 3);
    assert_eq!(d.monitor.root_dirs(), 2);
    assert!(d.monitor.net_present());
    assert_eq!(d.monitor.net_ip(), [10, 0, 2, 15]);
    assert_eq!(d.monitor.net_rx_packets(), 10);

    let mut p2 = p1;
    p2.tsc += 100_000_000; // 100 ms
    p2.uptime_ms += 100;
    p2.core_busy[0] += 50_000_000;
    p2.core_busy[1] += 50_000_000;
    p2.core_busy[2] += 50_000_000;
    p2.core_busy[3] += 50_000_000; // 每核 50% 忙
    p2.net_rx_bytes += 51_200;
    p2.net_tx_bytes += 5_120;
    let u = d.apply_perf_snapshot(&p2);
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    assert!(d.monitor.cpu_now() > 0, "第二拍必须有真实 CPU 占用");
    assert!(d.monitor.net_rx_kib() > 0, "第二拍必须有真实接收速率");
    assert!(d.monitor.net_tx_kib() > 0);

    // 切到性能页后再点设备栏。
    let (tx, ty) = center(d.monitor_tab_rect(crate::MON_TAB_PERF as usize));
    let u = d.on_click(tx, ty);
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));

    // ADR-847：live 宽布局与演示模式统一 10 项设备栏（第 4 项 WLAN 承载实时网络）。
    let (px, py) = center(d.monitor_perf_dev_rect(3));
    let u = d.on_click(px, py);
    assert_eq!(d.monitor.perf_dev(), 3);
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));

    let (wx, wy) = center(d.monitor_perf_dev_rect(4));
    let u = d.on_click(wx, wy);
    assert_eq!(d.monitor.perf_dev(), 4);
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));

    // 详情分段在 live 模式下也可切换，并用 10 项设备档案渲染（缺失字段标演示）。
    let seg = d.monitor_perf_view_rect();
    let u = d.on_click(seg.origin.x.0 + seg.w.0 * 3 / 4, seg.origin.y.0 + seg.h.0 / 2);
    assert_eq!(d.monitor.perf_view(), 1);
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));

    let (gx, gy) = center(d.monitor_perf_dev_rect(9));
    let u = d.on_click(gx, gy);
    assert_eq!(d.monitor.perf_dev(), 9);
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
}

#[test]
fn monitor_live_services_startup_are_readonly_bitmaps() {
    let mut d = screen();
    open_monitor(&mut d);
    let mut buf = render_full(&d);

    let u = d.apply_service_snapshot(&crate::ServiceSnapshot {
        running_mask: 0b0101,
        total: 4,
    });
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    assert!(d.monitor.services_live());
    assert_eq!(d.monitor.service_count(), 4);
    assert_eq!(d.monitor.service_running_count(), 2);
    assert!(d.monitor.service_running(0));
    assert!(!d.monitor.service_running(1));
    let (tx, ty) = center(d.monitor_tab_rect(crate::MON_TAB_SERVICES as usize));
    let u = d.on_click(tx, ty);
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    let (rx, ry) = center(d.monitor_row_rect(0));
    let u = d.on_click(rx, ry);
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(d.monitor.service_selected(), Some(0));
    let (bx, by) = center(d.monitor_foot_btn_rect());
    let u = d.on_click(bx, by);
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    assert_eq!(
        d.monitor.service_running_count(),
        2,
        "live 服务位图不得被翻转"
    );
    assert!(d.monitor.notice_str().contains("只读"));

    let u = d.apply_startup_snapshot(&crate::StartupSnapshot {
        active_mask: 0b10101,
        len: 5,
    });
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    assert!(d.monitor.startups_live());
    assert_eq!(d.monitor.startup_count(), 5);
    assert_eq!(d.monitor.startup_enabled_count(), 3);
    let (tx, ty) = center(d.monitor_tab_rect(crate::MON_TAB_STARTUP as usize));
    let u = d.on_click(tx, ty);
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    let (bx, by) = center(d.monitor_foot_btn_rect());
    let u = d.on_click(bx, by);
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    assert_eq!(
        d.monitor.startup_enabled_count(),
        3,
        "live 启动位图不得被翻转"
    );
}

#[test]
fn monitor_live_history_recent_and_30day_views_render() {
    let mut d = screen();
    open_monitor(&mut d);
    let mut buf = render_full(&d);
    // 先走一遍 live 性能快照，让最近 40 拍图有真实样本。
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
    let u = d.apply_perf_snapshot(&p);
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));

    let mut h = crate::HistorySnapshot::EMPTY;
    h.len = 2;
    h.rows[0] = crate::HistoryRow {
        day: 7,
        cpu_pct: 23,
        mem_pct: 41,
        disk_pct: 12,
        tasks: 9,
    };
    h.rows[1] = crate::HistoryRow {
        day: 8,
        cpu_pct: 35,
        mem_pct: 44,
        disk_pct: 13,
        tasks: 11,
    };
    h.writable = true;
    h.persisted = true;
    let u = d.apply_history_snapshot(&h);
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    assert!(d.monitor.hist_live());
    assert!(d.monitor.hist_persisted());
    assert_eq!(d.monitor.hist_day_len(), 2);
    assert_eq!(d.monitor.hist_rows()[0].day, 7);
    let (tx, ty) = center(d.monitor_tab_rect(crate::MON_TAB_HIST as usize));
    let u = d.on_click(tx, ty);
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    // 切到 30 天视图（live 表 30 行可滚动）
    let (rx, ry) = center(d.monitor_hist_range_rect(1));
    let u = d.on_click(rx, ry);
    sync_dirty(&d, &mut buf, &u);
    assert_eq!(buf, render_full(&d));
    d.monitor.scroll = 5;
    let _ = render_full(&d); // 滚动到 live 30 天表尾部不得 panic
}