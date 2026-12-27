//! `aui-security` 单元测试：状态机、共享布局命中与六页绘制冒烟。

use crate::ui::rect;
use crate::*;
use aui_core::Rect;

struct MockDraw {
    fills: usize,
    texts: usize,
    icons: usize,
    clicks: Vec<Rect>,
    clip_depth: usize,
    clip_sets: usize,
}

impl MockDraw {
    fn new() -> Self {
        Self {
            fills: 0,
            texts: 0,
            icons: 0,
            clicks: Vec::new(),
            clip_depth: 0,
            clip_sets: 0,
        }
    }
}

impl SecurityDraw for MockDraw {
    fn fill(&mut self, r: Rect, _color: u32) {
        if r.w.0 > 0 && r.h.0 > 0 {
            self.fills += 1;
        }
    }

    fn fill_round(&mut self, r: Rect, _radius: u16, _color: u32) {
        if r.w.0 > 0 && r.h.0 > 0 {
            self.fills += 1;
        }
    }

    fn stroke_round(&mut self, r: Rect, _radius: u16, _thickness: u16, _color: u32) {
        if r.w.0 == 0 || r.h.0 == 0 {
            self.fills += 0;
        }
    }

    fn text(
        &mut self,
        r: Rect,
        s: &str,
        _color: u32,
        _scale: u16,
        _bold: bool,
        _align: TextAlign,
    ) {
        if r.w.0 > 0 && r.h.0 > 0 && !s.is_empty() {
            self.texts += 1;
        }
    }

    fn text_width(&self, s: &str, scale: u16, bold: bool) -> u16 {
        let mut w = 0u32;
        for ch in s.chars() {
            let cw = if (ch as u32) < 0x80 { 6 } else { 12 };
            w += cw * scale as u32;
        }
        if bold {
            w += 1;
        }
        w.min(u16::MAX as u32) as u16
    }

    fn icon(&mut self, r: Rect, _icon: SecurityIcon, _color: u32) {
        if r.w.0 > 0 && r.h.0 > 0 {
            self.icons += 1;
        }
    }

    fn set_clip(&mut self, clip: Rect) {
        if clip.w.0 > 0 && clip.h.0 > 0 {
            self.clip_depth += 1;
            self.clip_sets += 1;
        }
    }

    fn clear_clip(&mut self) {
        self.clip_depth = 0;
    }

    fn clickable(&mut self, r: Rect) {
        if r.w.0 > 0 && r.h.0 > 0 {
            self.clicks.push(r);
        }
    }
}

fn center(r: Rect) -> (u16, u16) {
    (
        r.origin.x.0 + r.w.0 / 2,
        r.origin.y.0 + r.h.0 / 2,
    )
}

fn click_hit(sec: &mut Security, content: Rect, hit: Hit) -> bool {
    let r = sec.control_rect(content, hit).expect("control rect");
    let (x, y) = center(r);
    sec.click(content, x, y)
}

fn content_default() -> Rect {
    rect(0, 0, 1100, 620)
}

fn content_min() -> Rect {
    rect(0, 0, 860, 560)
}

fn run_ticks(sec: &mut Security, step: u32, n: usize) {
    let mut i = 0usize;
    while i < n {
        sec.tick(step);
        i += 1;
    }
}

fn paint_page(sec: &Security, content: Rect) -> MockDraw {
    let mut d = MockDraw::new();
    paint(sec, &mut d, content, Some((10, 10)));
    assert_eq!(d.clip_depth, 0, "paint 结束时必须清掉裁剪");
    assert!(d.fills > 4, "页面应有基础填充");
    assert!(d.texts > 3, "页面应有文本");
    assert!(!d.clicks.is_empty(), "页面应有可交互控件");
    for c in &d.clicks {
        assert!(c.w.0 > 0 && c.h.0 > 0);
        assert!(c.origin.x.0 + c.w.0 <= content.w.0 + 2, "控件越出右缘");
        assert!(c.origin.y.0 + c.h.0 <= content.h.0 + 2, "控件越出下缘");
    }
    d
}

#[test]
fn new_starts_on_dashboard_with_expected_defaults() {
    let s = Security::new();
    assert_eq!(s.page(), Page::Dashboard);
    assert_eq!(s.scan_kind(), ScanKind::Quick);
    assert_eq!(s.scan_state(), ScanState::Idle);
    assert_eq!(s.scan_len(), 0);
    assert_eq!(s.finding_len(), 0);
    assert_eq!(s.pending_findings(), 0);
    assert_eq!(s.quarantine_len(), 0);
    assert_eq!(s.log_len(), 3);
    assert_eq!(s.log_filter(), 0);
    assert_eq!(s.log_scroll(), 0);
    assert_eq!(s.q_scroll(), 0);
    assert_eq!(s.files_scanned(), 0);
    assert_eq!(s.threats_found_total(), 0);
    assert!(s.last_scan_kind().is_none());
    assert!(!s.last_scan_completed());
    assert_eq!(s.daily_version(), 27_560);
    assert_eq!(s.main_version(), 62);
    assert_eq!(s.bytecode_version(), 341);
    assert!(s.realtime_on());
    assert!(s.archive_on());
    assert!(s.notify_on());
    assert!(s.auto_update());
    assert!(s.backup_on());
    assert!(s.daemon_on());
    assert_eq!(s.heuristic(), 1);
    assert_eq!(s.heuristic_label(), "平衡");
    assert_eq!(s.ignored_mask(), 0);
    assert_eq!(s.update_state(), UpdateState::Idle);
    assert!(!s.just_updated());
}

#[test]
fn catalog_maps_clamav_components_and_honest_verdicts() {
    assert_eq!(TARGET_COUNT, TARGETS.len());
    assert_eq!(COMPONENT_COUNT, COMPONENTS.len());
    assert_eq!(COMPONENTS[0].name, "clamscan");
    assert_eq!(COMPONENTS[1].name, "clamd");
    assert_eq!(COMPONENTS[2].name, "freshclam");
    assert_eq!(COMPONENTS[3].name, "clamonacc");
    assert_eq!(COMPONENTS[4].name, "clamdtop");
    assert_eq!(COMPONENTS[5].name, "sigtool");
    assert_eq!(TARGETS[0].path, "/tmp/eicar.com");
    assert_eq!(TARGETS[0].verdict, Verdict::EicarTest);
    assert!(TARGETS[0].verdict.is_threat());
    assert_eq!(
        TARGETS[0].verdict.threat_name(),
        "Eicar-Test-Signature"
    );
    assert_eq!(TARGETS[1].path, "/w/下载/setup_patch.bin");
    assert_eq!(TARGETS[1].verdict, Verdict::TestPacked);
    assert_eq!(
        TARGETS[1].verdict.threat_name(),
        "Test.Trojan.Packed-1"
    );
    assert!(!Verdict::Clean.is_threat());
    assert_eq!(Verdict::Clean.threat_name(), "");
    let threats = TARGETS.iter().filter(|t| t.verdict.is_threat()).count();
    assert_eq!(threats, 2);
    assert_eq!(Page::COUNT, 6);
    assert_eq!(Page::ALL.len(), 6);
    assert_eq!(ScanKind::ALL.len(), 3);
    assert_eq!(
        LOG_FILTERS,
        ["全部", "威胁", "扫描", "更新", "系统"]
    );
    assert_eq!(LogKind::Threat.filter_id(), 1);
    assert_eq!(LogKind::Scan.filter_id(), 2);
    assert_eq!(LogKind::Update.filter_id(), 3);
    assert_eq!(LogKind::System.filter_id(), 4);
    for (i, p) in Page::ALL.iter().enumerate() {
        assert_eq!(p.index(), i);
        assert!(!p.title().is_empty());
        assert!(!p.subtitle().is_empty());
        assert!(!p.nav_label().is_empty());
    }
}

#[test]
fn page_navigation_click_switches_all_six_pages() {
    let c = content_default();
    let mut s = Security::new();
    // 初始就在 Dashboard：点击当前页不产生变化。
    assert!(!click_hit(&mut s, c, Hit::Nav(Page::Dashboard)));
    assert_eq!(s.page(), Page::Dashboard);
    for p in Page::ALL.iter().skip(1) {
        let hit = Hit::Nav(*p);
        let r = s.control_rect(c, hit).expect("nav rect");
        assert!(r.w.0 > 100 && r.h.0 >= 36);
        assert!(click_hit(&mut s, c, hit), "点击导航 {p:?} 应切换");
        assert_eq!(s.page(), *p);
        assert!(!click_hit(&mut s, c, hit), "再次点击当前页不产生变化");
        assert!(!s.click(c, 5, 500), "侧栏空白不命中");
    }
    // 从 Settings 再切回 Dashboard。
    assert!(click_hit(&mut s, c, Hit::Nav(Page::Dashboard)));
    assert_eq!(s.page(), Page::Dashboard);
}

#[test]
fn all_pages_paint_and_expose_controls_default_and_min_sizes() {
    let sizes = [content_default(), content_min(), rect(0, 0, 700, 480)];
    for c in sizes {
        let mut s = Security::new();
        for p in Page::ALL {
            s.set_page(p);
            let d = paint_page(&s, c);
            assert!(d.icons >= 3 || p == Page::Settings);
            assert!(d.clip_sets >= 1);
        }
        // 悬停在每个可点控件的中心，绘制不 panic 且仍能给出 hover 轨迹。
        s.set_page(Page::Dashboard);
        for hit in [
            Hit::Nav(Page::Scan),
            Hit::DashPrimary,
            Hit::DashSecondary,
            Hit::DashLogsLink,
        ] {
            let r = s.control_rect(c, hit).expect("dash rect");
            let (x, y) = center(r);
            assert_eq!(s.hover_rect(c, x, y).is_some(), true, "hover {hit:?}");
            let mut d = MockDraw::new();
            paint(&s, &mut d, c, Some((x, y)));
        }
    }
}

#[test]
fn dashboard_primary_opens_quick_scan_and_secondary_full_scan() {
    let c = content_default();
    let mut s = Security::new();
    assert!(click_hit(&mut s, c, Hit::DashPrimary));
    assert_eq!(s.page(), Page::Scan);
    assert_eq!(s.scan_state(), ScanState::Scanning);
    assert_eq!(s.scan_kind(), ScanKind::Quick);
    assert_eq!(s.scan_len(), 5);
    assert_eq!(s.scan_pos(), 0);
    assert!(s.scan_progress() < 1000);
    assert!(s.scan_current_path().is_some());

    // 扫描中重复开始被拒绝，选扫描方式被拒绝。
    assert!(!s.start_scan(ScanKind::Full));
    assert!(!s.select_scan_kind(ScanKind::Full));

    run_ticks(&mut s, SCAN_STEP_MS, 5);
    assert_eq!(s.scan_state(), ScanState::Done);
    assert_eq!(s.scan_progress(), 1000);
    assert_eq!(s.scan_len(), 5);
    assert_eq!(s.scan_pos(), 5);
    assert_eq!(s.files_scanned(), 5);
    assert_eq!(s.finding_len(), 1);
    assert_eq!(s.pending_findings(), 1);
    assert_eq!(s.finding(0).unwrap().path(), "/tmp/eicar.com");
    assert_eq!(
        s.finding(0).unwrap().threat(),
        "Eicar-Test-Signature"
    );
    assert!(s.last_scan_completed());
    assert_eq!(s.last_scan_kind(), Some(ScanKind::Quick));
    assert_eq!(s.last_scan_files(), 5);
    assert_eq!(s.last_scan_found(), 1);
    assert!(s.threats_found_total() >= 1);

    // 回到总览，有待处理时主按钮变成“查看并处理”，只跳扫描页不重开扫描。
    s.set_page(Page::Dashboard);
    assert!(click_hit(&mut s, c, Hit::DashPrimary));
    assert_eq!(s.page(), Page::Scan);
    assert_eq!(s.scan_state(), ScanState::Done);

    // 忽略这条检出后，再从总览触发全盘扫描。
    s.set_page(Page::Scan);
    assert!(click_hit(&mut s, c, Hit::IgnoreFinding(0)));
    assert_eq!(s.pending_findings(), 0);
    assert_eq!(s.finding(0).unwrap().resolved, FINDING_IGNORED);
    s.set_page(Page::Dashboard);
    assert!(click_hit(&mut s, c, Hit::DashSecondary));
    assert_eq!(s.page(), Page::Scan);
    assert_eq!(s.scan_kind(), ScanKind::Full);
    assert_eq!(s.scan_state(), ScanState::Scanning);
    assert_eq!(s.scan_len(), 12);
    run_ticks(&mut s, SCAN_STEP_MS, 12);
    assert_eq!(s.scan_state(), ScanState::Done);
    assert_eq!(s.finding_len(), 1);
    assert_eq!(s.finding(0).unwrap().path(), "/w/下载/setup_patch.bin");
    assert_eq!(s.finding(0).unwrap().threat(), "Test.Trojan.Packed-1");
    assert_eq!(s.pending_findings(), 1);
}

#[test]
fn scan_profile_and_action_controls_work_via_clicks() {
    let c = content_default();
    let mut s = Security::new();
    s.set_page(Page::Scan);
    assert!(click_hit(&mut s, c, Hit::ScanProfile(ScanKind::Full)));
    assert_eq!(s.scan_kind(), ScanKind::Full);
    assert!(!click_hit(&mut s, c, Hit::ScanProfile(ScanKind::Full)));
    assert!(click_hit(&mut s, c, Hit::ScanProfile(ScanKind::Custom)));
    assert_eq!(s.scan_kind(), ScanKind::Custom);
    assert_eq!(s.scan_len(), 0);

    assert!(click_hit(&mut s, c, Hit::ScanAction));
    assert_eq!(s.scan_state(), ScanState::Scanning);
    assert_eq!(s.scan_len(), 3);
    // 扫描中点击 profile 无效。
    let profile_r = s.control_rect(c, Hit::ScanProfile(ScanKind::Quick)).unwrap();
    let (px, py) = center(profile_r);
    assert!(!s.click(c, px, py));
    // 停止按钮。
    assert!(click_hit(&mut s, c, Hit::ScanAction));
    assert_eq!(s.scan_state(), ScanState::Stopped);
    assert!(!s.last_scan_completed());
    assert_eq!(s.last_scan_kind(), Some(ScanKind::Custom));
    // 重新扫描按钮。
    assert!(click_hit(&mut s, c, Hit::ScanAction));
    assert_eq!(s.scan_state(), ScanState::Scanning);
    run_ticks(&mut s, SCAN_STEP_MS, 3);
    assert_eq!(s.scan_state(), ScanState::Done);
    assert_eq!(s.finding_len(), 1);
    assert_eq!(s.finding(0).unwrap().path(), "/w/下载/setup_patch.bin");
}

#[test]
fn quick_scan_quarantine_restore_and_delete_roundtrip() {
    let c = content_default();
    let mut s = Security::new();
    s.start_scan(ScanKind::Quick);
    run_ticks(&mut s, SCAN_STEP_MS, 5);
    s.set_page(Page::Scan);
    assert!(click_hit(&mut s, c, Hit::QuarantineFinding(0)));
    assert_eq!(s.pending_findings(), 0);
    assert_eq!(s.finding(0).unwrap().resolved, FINDING_QUARANTINED);
    assert_eq!(s.quarantine_len(), 1);
    assert_eq!(s.quarantine_entry(0).unwrap().path(), "/tmp/eicar.com");
    assert_eq!(
        s.quarantine_entry(0).unwrap().threat(),
        "Eicar-Test-Signature"
    );
    assert_eq!(s.quarantine_entry(0).unwrap().size(), 68);
    assert!(!s.quarantine_finding(0), "已隔离条目不能重复隔离");

    // 隔离区页：恢复。
    s.set_page(Page::Quarantine);
    let _ = paint_page(&s, c);
    assert!(click_hit(&mut s, c, Hit::QuarantineRestore(0)));
    assert_eq!(s.quarantine_len(), 0);
    assert_eq!(s.finding(0).unwrap().resolved, FINDING_IGNORED);
    assert_ne!(s.ignored_mask() & 1, 0);
    // 空隔离区：全部删除按钮不可用。
    assert!(!click_hit(&mut s, c, Hit::QuarantineClear));

    // 全盘扫描找到打包样本，隔离后彻底删除。
    let _ = s.start_scan(ScanKind::Full);
    run_ticks(&mut s, SCAN_STEP_MS, 12);
    assert_eq!(s.scan_state(), ScanState::Done);
    let idx = (0..s.finding_len())
        .find(|&i| s.finding(i).unwrap().threat() == "Test.Trojan.Packed-1")
        .expect("找到打包样本");
    s.quarantine_finding(idx);
    assert_eq!(s.quarantine_len(), 1);
    s.set_page(Page::Quarantine);
    let before = s.quarantine_entry(0).unwrap();
    assert_eq!(before.path(), "/w/下载/setup_patch.bin");
    assert_eq!(before.size(), 2_416_640);
    assert!(click_hit(&mut s, c, Hit::QuarantineDelete(0)));
    assert_eq!(s.quarantine_len(), 0);
    let after = s.finding(idx).unwrap();
    assert_eq!(after.resolved, FINDING_DELETED);
}

#[test]
fn quarantine_clear_marks_all_deleted_and_logs() {
    let c = content_default();
    let mut s = Security::new();
    s.start_scan(ScanKind::Full);
    run_ticks(&mut s, SCAN_STEP_MS, 12);
    assert_eq!(s.finding_len(), 2);
    // 忽略第一条，再隔离两条（忽略不影响已存在的检出）。
    s.ignore_finding(0);
    let idx = (0..s.finding_len())
        .find(|&i| s.finding(i).unwrap().resolved == FINDING_PENDING)
        .unwrap();
    assert!(s.quarantine_finding(idx));
    assert_eq!(s.quarantine_len(), 1);
    s.set_page(Page::Quarantine);
    let logs0 = s.log_len();
    assert!(click_hit(&mut s, c, Hit::QuarantineClear));
    assert_eq!(s.quarantine_len(), 0);
    assert_eq!(s.q_scroll(), 0);
    assert!(s.log_len() > logs0);
    assert!(!s.clear_quarantine());
    assert_eq!(s.finding(idx).unwrap().resolved, FINDING_DELETED);
}

#[test]
fn ignored_target_is_skipped_by_future_scans() {
    let mut s = Security::new();
    s.start_scan(ScanKind::Quick);
    run_ticks(&mut s, SCAN_STEP_MS, 5);
    assert_eq!(s.finding_len(), 1);
    assert!(s.ignore_finding(0));
    assert_eq!(s.finding(0).unwrap().resolved, FINDING_IGNORED);
    assert_ne!(s.ignored_mask() & 1, 0);
    assert!(s.start_scan(ScanKind::Quick));
    assert_eq!(s.finding_len(), 0);
    run_ticks(&mut s, SCAN_STEP_MS, 5);
    assert_eq!(s.scan_state(), ScanState::Done);
    assert_eq!(s.finding_len(), 0);
    assert_eq!(s.last_scan_found(), 0);
    assert_eq!(s.scan_progress(), 1000);
}

#[test]
fn stop_scan_keeps_findings_and_esc_stops() {
    let mut s = Security::new();
    s.start_scan(ScanKind::Quick);
    assert!(s.tick(SCAN_STEP_MS));
    assert_eq!(s.scan_pos(), 1);
    assert_eq!(s.finding_len(), 1);
    assert!(s.key(0x1B));
    assert_eq!(s.scan_state(), ScanState::Stopped);
    assert_eq!(s.finding_len(), 1);
    assert!(!s.last_scan_completed());
    assert!(!s.key(0x1B));
    assert!(!s.stop_scan());
    assert_eq!(s.last_scan_files(), 1);

    // Stopped 后再启动，从头扫描。
    assert!(!s.key(0x41));
    assert!(s.start_scan(ScanKind::Quick));
    assert_eq!(s.scan_state(), ScanState::Scanning);
    assert_eq!(s.scan_pos(), 0);
}

#[test]
fn update_flow_checks_progress_versions_and_log() {
    let c = content_default();
    let mut s = Security::new();
    s.set_page(Page::Updates);
    let logs0 = s.log_len();
    assert!(click_hit(&mut s, c, Hit::CheckUpdate));
    assert_eq!(s.update_state(), UpdateState::Checking);
    assert!(!s.just_updated());
    assert!(!s.start_update());
    assert!(!click_hit(&mut s, c, Hit::CheckUpdate));
    assert_eq!(s.update_progress(), 0);

    let (d0, m0, b0) = (s.daily_version(), s.main_version(), s.bytecode_version());
    run_ticks(&mut s, 600, 2);
    assert_eq!(s.update_state(), UpdateState::Checking);
    assert_eq!(s.daily_version(), d0);
    run_ticks(&mut s, 600, 1);
    assert_eq!(s.update_state(), UpdateState::Idle);
    assert!(s.just_updated());
    assert_eq!(s.daily_version(), d0 + 1);
    assert_eq!(s.main_version(), m0 + 1);
    assert_eq!(s.bytecode_version(), b0 + 1);
    assert_eq!(s.log_len(), logs0 + 2);
    let _ = paint_page(&s, c);
    assert!(click_hit(&mut s, c, Hit::CheckUpdate));
    assert_eq!(s.update_state(), UpdateState::Checking);
}

#[test]
fn settings_clicks_toggle_five_switches_and_heuristic() {
    let c = content_default();
    let mut s = Security::new();
    s.set_page(Page::Settings);
    let _ = paint_page(&s, c);

    assert!(click_hit(&mut s, c, Hit::Toggle(0)));
    assert!(!s.realtime_on());
    assert!(click_hit(&mut s, c, Hit::Toggle(1)));
    assert!(!s.archive_on());
    assert!(click_hit(&mut s, c, Hit::Toggle(2)));
    assert!(!s.notify_on());
    assert!(click_hit(&mut s, c, Hit::Toggle(3)));
    assert!(!s.auto_update());
    assert!(click_hit(&mut s, c, Hit::Toggle(4)));
    assert!(!s.backup_on());
    assert!(click_hit(&mut s, c, Hit::Toggle(5)));
    assert!(!s.daemon_on());
    assert!(!s.toggle_setting(6));

    // 再点一次实时防护确认恢复。
    assert!(click_hit(&mut s, c, Hit::Toggle(0)));
    assert!(s.realtime_on());

    assert_eq!(s.heuristic(), 1);
    assert!(click_hit(&mut s, c, Hit::Heuristic(2)));
    assert_eq!(s.heuristic(), 2);
    assert_eq!(s.heuristic_label(), "高");
    assert!(!click_hit(&mut s, c, Hit::Heuristic(2)));
    assert!(click_hit(&mut s, c, Hit::Heuristic(0)));
    assert_eq!(s.heuristic_label(), "低");
    assert!(s.set_heuristic(9));
    assert_eq!(s.heuristic(), 2);
    assert!(!s.set_heuristic(2));
}

#[test]
fn dashboard_primary_when_realtime_off_turns_it_on_before_scanning() {
    let c = content_default();
    let mut s = Security::new();
    assert!(s.toggle_setting(0));
    assert!(!s.realtime_on());
    s.set_page(Page::Dashboard);
    assert!(click_hit(&mut s, c, Hit::DashPrimary));
    assert!(s.realtime_on());
    assert_eq!(s.page(), Page::Dashboard);
    assert_eq!(s.scan_state(), ScanState::Idle);
    // 第二次主按钮才开始快速扫描。
    assert!(click_hit(&mut s, c, Hit::DashPrimary));
    assert_eq!(s.page(), Page::Scan);
    assert_eq!(s.scan_state(), ScanState::Scanning);
}

#[test]
fn logs_filter_clicks_and_wheel_scroll() {
    let c = content_default();
    let mut s = Security::new();
    // 初始 3 条日志：1 条更新、2 条系统。
    s.set_page(Page::Logs);
    assert_eq!(s.log_filter(), 0);
    assert_eq!(s.filtered_log_len(), 3);
    assert!(click_hit(&mut s, c, Hit::LogFilter(3)));
    assert_eq!(s.log_filter(), 3);
    assert_eq!(s.filtered_log_len(), 1);
    assert!(!s.wheel(c, 1), "单条日志无需滚动");
    assert!(click_hit(&mut s, c, Hit::LogFilter(2)));
    assert_eq!(s.filtered_log_len(), 0);
    let _ = paint_page(&s, c);
    assert!(click_hit(&mut s, c, Hit::LogFilter(0)));
    assert_eq!(s.log_filter(), 0);

    // 多造一些日志（设置开关 16 次 => 16 条），使总条数超过一屏。
    let mut i = 0usize;
    while i < 16 {
        s.toggle_setting(2);
        i += 1;
    }
    assert!(s.log_len() >= 19);
    s.set_log_scroll(0);
    let total = s.filtered_log_len();
    assert!(total >= 19);
    assert!(s.wheel(c, 1), "向下滚轮应滚动日志");
    assert!(s.wheel(c, 1), "再次向下滚轮继续滚动");
    assert_eq!(s.log_scroll(), 2);
    assert!(s.wheel(c, -1));
    assert_eq!(s.log_scroll(), 1);
    assert!(s.wheel(c, -1));
    assert_eq!(s.log_scroll(), 0);
    assert!(!s.wheel(c, -1));
    assert!(!s.wheel(c, 0));

    // 切换筛选会清零滚动位置。
    s.set_log_scroll(3);
    assert!(click_hit(&mut s, c, Hit::LogFilter(1)));
    assert_eq!(s.log_scroll(), 0);
    assert_eq!(s.log_filter(), 1);
}

#[test]
fn wheel_on_non_scrollable_pages_is_ignored() {
    let c = content_default();
    let mut s = Security::new();
    for p in [Page::Dashboard, Page::Scan, Page::Updates, Page::Settings] {
        s.set_page(p);
        assert!(!s.wheel(c, 1));
        assert!(!s.wheel(c, -2));
    }
    s.set_page(Page::Quarantine);
    assert!(!s.wheel(c, 1));
}

#[test]
fn painting_tracks_hover_over_clickable_controls() {
    let c = content_default();
    let mut s = Security::new();
    // 总览：主按钮中心 -> clickable。
    let r = s.control_rect(c, Hit::DashPrimary).unwrap();
    let (x, y) = center(r);
    let mut d = MockDraw::new();
    paint(&s, &mut d, c, Some((x, y)));
    assert!(d.clicks.iter().any(|cr| cr == &r || (cr.origin == r.origin && cr.w.0 == r.w.0 && cr.h.0 == r.h.0)));

    // 设置：toggle 0 与启发式分段。
    s.set_page(Page::Settings);
    let t = s.control_rect(c, Hit::Toggle(0)).unwrap();
    let (tx, ty) = center(t);
    let mut d2 = MockDraw::new();
    paint(&s, &mut d2, c, Some((tx, ty)));
    assert!(d2.clicks.iter().any(|cr| cr == &t));

    // 扫描：开始按钮。
    s.set_page(Page::Scan);
    let a = s.control_rect(c, Hit::ScanAction).unwrap();
    let (ax, ay) = center(a);
    let mut d3 = MockDraw::new();
    paint(&s, &mut d3, c, Some((ax, ay)));
    assert!(d3.clicks.iter().any(|cr| cr == &a));
    assert!(s.hover_rect(c, ax, ay).is_some());
    assert!(s.hover_rect(c, 1, 1).is_none());
}

#[test]
fn finding_buttons_respect_visible_rows_and_content_bounds() {
    let c = content_min();
    let mut s = Security::new();
    s.start_scan(ScanKind::Full);
    run_ticks(&mut s, SCAN_STEP_MS, 12);
    assert_eq!(s.finding_len(), 2);
    s.set_page(Page::Scan);
    for i in 0..2 {
        let q = s.control_rect(c, Hit::QuarantineFinding(i as u8)).unwrap();
        let ig = s.control_rect(c, Hit::IgnoreFinding(i as u8)).unwrap();
        assert!(q.w.0 > 0 && ig.w.0 > 0);
        assert!(q.origin.x.0 + q.w.0 + 6 <= ig.origin.x.0);
        assert_eq!(q.origin.y.0, ig.origin.y.0);
    }
    let d = MockDraw::new();
    let mut d = d;
    paint(&s, &mut d, c, None);
    assert!(d.clicks.iter().filter(|r| r.h.0 == 26 && r.w.0 == 56).count() >= 4);
}

#[test]
fn compact_settings_and_updates_layout_stays_within_min_window() {
    let c = content_min();
    let mut s = Security::new();
    s.set_page(Page::Settings);
    for id in 0..6u8 {
        let r = s.control_rect(c, Hit::Toggle(id)).expect("toggle rect");
        assert!(r.origin.x.0 + r.w.0 <= c.w.0);
        assert!(r.origin.y.0 + r.h.0 <= c.h.0);
    }
    for k in 0..3u8 {
        let r = s.control_rect(c, Hit::Heuristic(k)).expect("heur rect");
        assert!(r.origin.x.0 + r.w.0 <= c.w.0);
        assert!(r.origin.y.0 + r.h.0 <= c.h.0);
    }
    s.set_page(Page::Updates);
    let chk = s.control_rect(c, Hit::CheckUpdate).unwrap();
    assert!(chk.origin.x.0 + chk.w.0 <= c.w.0);
    // 渲染一次更新页，确认四张卡都在内容内。
    let _ = paint_page(&s, c);
}

#[test]
fn text_helpers_format_numbers_and_times() {
    let mut num = [0u8; 12];
    assert_eq!(crate::ui::fmt_u32(0, &mut num), "0");
    assert_eq!(crate::ui::fmt_u32(27_560, &mut num), "27560");
    let mut sz = [0u8; 16];
    assert_eq!(crate::ui::fmt_size(68, &mut sz), "68 B");
    assert_eq!(crate::ui::fmt_size(2_416_640, &mut sz), "2.3 MB");
    assert_eq!(crate::ui::fmt_size(62_914_560, &mut sz), "60.0 MB");
    let mut tb = [0u8; 8];
    let n = fmt_secs(0, &mut tb);
    assert_eq!(&tb[..n], b"0:00");
    let n = fmt_secs(65, &mut tb);
    assert_eq!(&tb[..n], b"1:05");
    let n = fmt_secs(3599, &mut tb);
    assert_eq!(&tb[..n], b"59:59");
}

#[test]
fn log_filtered_view_returns_newest_first_matching_kinds() {
    let mut s = Security::new();
    assert_eq!(s.log(0).unwrap().kind(), LogKind::System);
    assert_eq!(s.log(2).unwrap().kind(), LogKind::Update);
    assert_eq!(s.filtered_log(0).unwrap().kind(), LogKind::System);
    s.set_log_filter(3);
    let one = s.filtered_log(0).unwrap();
    assert_eq!(one.kind(), LogKind::Update);
    assert!(one.text().contains("daily.cvd"));
    assert!(s.filtered_log(1).is_none());
    s.set_log_filter(1);
    assert_eq!(s.filtered_log_len(), 0);
    // 扫描产生 Threat 日志后能筛到。
    s.set_log_filter(0);
    s.start_scan(ScanKind::Quick);
    run_ticks(&mut s, SCAN_STEP_MS, 5);
    s.set_log_filter(1);
    assert_eq!(s.filtered_log_len(), 1);
    assert_eq!(s.filtered_log(0).unwrap().kind(), LogKind::Threat);
}

#[test]
fn default_trait_and_ignored_bitset_are_consistent() {
    let s = Security::default();
    assert_eq!(s.page(), Page::Dashboard);
    let mut t = Security::new();
    t.ignore_finding(0);
    assert!(!t.ignore_finding(0));
    assert!(!t.ignore_finding(99));
    assert!(!t.quarantine_finding(99));
    assert!(!t.restore_quarantine(99));
    assert!(!t.delete_quarantine(99));
    t.start_scan(ScanKind::Quick);
    run_ticks(&mut t, SCAN_STEP_MS, 5);
    assert!(t.ignore_finding(0));
    assert_eq!(t.ignored_mask() & (1 << 0), 1);
    assert!(!t.ignore_finding(0));
}

#[test]
fn every_control_rect_is_inside_content_at_min_size() {
    let c = content_min();
    let mut s = Security::new();
    s.start_scan(ScanKind::Full);
    run_ticks(&mut s, SCAN_STEP_MS, 12);
    s.quarantine_finding(0);
    s.set_page(Page::Quarantine);

    let hits: &[Hit] = &[
        Hit::Nav(Page::Scan),
        Hit::QuarantineClear,
        Hit::QuarantineRestore(0),
        Hit::QuarantineDelete(0),
        Hit::DashPrimary,
        Hit::DashSecondary,
        Hit::DashLogsLink,
        Hit::ScanProfile(ScanKind::Quick),
        Hit::ScanAction,
        Hit::QuarantineFinding(0),
        Hit::IgnoreFinding(0),
        Hit::CheckUpdate,
        Hit::LogFilter(4),
        Hit::Toggle(5),
        Hit::Heuristic(2),
    ];
    for &h in hits {
        let r = s.control_rect(c, h).unwrap_or_else(|| panic!("missing rect for {h:?}"));
        assert!(r.w.0 > 0 && r.h.0 > 0, "zero rect {h:?}");
        assert!(r.origin.x.0 + r.w.0 <= c.w.0, "right overflow {h:?}");
        assert!(r.origin.y.0 + r.h.0 <= c.h.0, "bottom overflow {h:?}");
    }
}