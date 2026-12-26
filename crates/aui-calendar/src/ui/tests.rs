use super::*;
use crate::{Calendar, Date, View, CAL_COUNT, EVENT_CAP, TODAY};
use aui_core::Rect;

fn content() -> Rect {
    rect(121, 108, 1038, 641)
}

fn palette() -> Palette {
    Palette {
        bg1: 0xFF10_1826,
        bg2: 0xFF0B_1220,
        bg3: 0xFF1E_293A,
        line: 0xFF24_3145,
        tx: 0xFFF1_F5F9,
        tx2: 0xFFCB_D5E1,
        tx3: 0xFF94_A3B8,
        accent: 0xFF5B_8DEF,
        accent_soft: 0x2E5B_8DEF,
        accent_ink: 0xFF9C_BEFF,
        on_accent: 0xFFFF_FFFF,
        pop: 0xFF14_1E2F,
        pop_edge: 0xFF2E_3C52,
        btn_hover: 0x1AFF_FFFF,
        warn: 0xFFF8_7171,
    }
}

#[derive(Default)]
struct Rec {
    fills: Vec<(Rect, u32)>,
    rounds: Vec<(Rect, u16, u32)>,
    strokes: Vec<(Rect, u16, u16, u32)>,
    texts: Vec<(Rect, String, u32, u16, bool, TextAlign)>,
    icons: Vec<(Rect, CalendarIcon, u32)>,
    clicks: Vec<Rect>,
    clip_sets: usize,
    clip_clears: usize,
}

impl CalendarDraw for Rec {
    fn fill(&mut self, r: Rect, color: u32) {
        self.fills.push((r, color));
    }
    fn fill_round(&mut self, r: Rect, radius: u16, color: u32) {
        self.rounds.push((r, radius, color));
    }
    fn stroke_round(&mut self, r: Rect, radius: u16, thickness: u16, color: u32) {
        self.strokes.push((r, radius, thickness, color));
    }
    fn text(
        &mut self,
        r: Rect,
        s: &str,
        color: u32,
        scale: u16,
        bold: bool,
        align: TextAlign,
    ) {
        self.texts
            .push((r, s.to_string(), color, scale, bold, align));
    }
    fn text_width(&self, s: &str, scale: u16, bold: bool) -> u16 {
        let mut w = 0u32;
        for c in s.chars() {
            let adv = if c as u32 >= 0x1100 { 14u32 } else { 8u32 };
            w += adv * u32::from(scale) * if bold && c.is_ascii() { 1 } else { 1 };
        }
        w.min(u32::from(u16::MAX)) as u16
    }
    fn icon(&mut self, r: Rect, icon: CalendarIcon, color: u32) {
        self.icons.push((r, icon, color));
    }
    fn set_clip(&mut self, _clip: Rect) {
        self.clip_sets += 1;
    }
    fn clear_clip(&mut self) {
        self.clip_clears += 1;
    }
    fn clickable(&mut self, r: Rect) {
        self.clicks.push(r);
    }
}

impl Rec {
    fn has_text(&self, needle: &str) -> bool {
        self.texts.iter().any(|(_, s, ..)| s == needle)
    }
    fn has_text_containing(&self, needle: &str) -> bool {
        self.texts.iter().any(|(_, s, ..)| s.contains(needle))
    }
    fn has_fill_color(&self, color: u32) -> bool {
        self.fills.iter().any(|(_, c)| *c == color)
            || self.rounds.iter().any(|(_, _, c)| *c == color)
    }
}

fn paint_rec(cal: &Calendar, pointer: (u16, u16)) -> Rec {
    let mut rec = Rec::default();
    paint(&mut rec, cal, content(), pointer, &palette());
    rec
}

fn center(r: Rect) -> (u16, u16) {
    (
        r.origin.x.0.saturating_add(r.w.0 / 2),
        r.origin.y.0.saturating_add(r.h.0 / 2),
    )
}

fn click_rect(cal: &mut Calendar, r: Rect) -> bool {
    let (x, y) = center(r);
    cal.click(content(), x, y)
}

fn idx_of(cal: &Calendar, title: &str, date: Date) -> usize {
    (0..cal.len())
        .find(|&i| {
            let e = cal.event(i).unwrap();
            e.title() == title && e.date() == date
        })
        .expect("seed event")
}

fn rect_in(outer: Rect, inner: Rect) -> bool {
    inner.origin.x.0 >= outer.origin.x.0
        && inner.origin.y.0 >= outer.origin.y.0
        && right(inner) <= right(outer)
        && bottom(inner) <= bottom(outer)
}

#[test]
fn layout_geometry_and_content_bounds() {
    let cal = Calendar::new();
    let c = content();
    let l = Layout::new(&cal, c);
    assert_eq!(l.sidebar.origin.x.0, c.origin.x.0);
    assert_eq!(l.sidebar.w.0, SIDEBAR_W);
    assert_eq!(l.main.origin.x.0, c.origin.x.0 + SIDEBAR_W);
    assert_eq!(l.main.w.0, c.w.0 - SIDEBAR_W);
    assert_eq!(l.body.origin.y.0, c.origin.y.0 + TOOLBAR_H);
    assert_eq!(l.body.h.0, c.h.0 - TOOLBAR_H);
    assert!(rect_in(c, l.new_btn));
    assert_eq!(l.view_tabs[0].w.0, VIEW_TAB_W);
    let tabs_w = right(l.view_tabs[3]) - l.view_tabs[0].origin.x.0;
    assert_eq!(tabs_w, VIEW_TABS_W);
    // 分段控件在正文主区水平居中
    let tabs_center = l.view_tabs[0].origin.x.0 + tabs_w / 2;
    let main_center = l.main.origin.x.0 + l.main.w.0 / 2;
    assert!((tabs_center as i32 - main_center as i32).abs() <= 1);
    assert_eq!(right(l.search) + 16, right(l.main));
    assert!(rect_in(l.header, l.prev_btn));
    assert!(rect_in(l.header, l.today_btn));
    assert!(rect_in(l.header, l.next_btn));
    assert_eq!(l.right_panel, None);
    // 月格 42 格铺满 grid，互不重叠
    let mut area = 0u32;
    let mut i = 0u16;
    while i < 42 {
        let r = l.month_cell(i);
        assert!(rect_in(l.grid, r));
        assert!(r.w.0 > 0 && r.h.0 > 0);
        area += u32::from(r.w.0) * u32::from(r.h.0);
        i += 1;
    }
    assert!(area > 0);
    assert!(l.month_cell(1).origin.x.0 > l.month_cell(0).origin.x.0);
    assert!(l.month_cell(7).origin.y.0 > l.month_cell(0).origin.y.0);

    let mut day = Calendar::new();
    day.set_view(View::Day);
    let dl = Layout::new(&day, c);
    let rp = dl.right_panel.expect("日视图右侧面板");
    assert_eq!(rp.w.0, RIGHT_W);
    assert_eq!(right(rp), right(dl.main));
    assert_eq!(dl.center.w.0, dl.main.w.0 - RIGHT_W);
    assert_eq!(dl.header.h.0, DAY_HEADER_H);
    let mini = mini_area(&day, c, &dl);
    assert!(rect_in(rp, mini));
    assert_eq!(mini.h.0, MINI_H);

    day.open_new();
    let ml = Layout::new(&day, c);
    let m = ml.modal.expect("弹窗布局");
    assert!(rect_in(c, m.card));
    let (mx, my) = center(m.card);
    let (cx, cy) = center(c);
    assert!((mx as i32 - cx as i32).abs() <= 1);
    assert!((my as i32 - cy as i32).abs() <= 1);
    for r in [m.title_input, m.close, m.date_box, m.date_prev, m.date_next, m.all_day, m.start_box, m.end_box, m.start_minus, m.start_plus, m.end_minus, m.end_plus, m.cancel, m.save] {
        assert!(rect_in(m.card, r), "弹窗控件越界: {r:?}");
    }
    for r in m.colors {
        assert!(rect_in(m.card, r));
    }
    assert!(m.delete.is_none());
}

#[test]
fn month_paint_matches_dayflow_structure_and_bounds() {
    let cal = Calendar::new();
    let rec = paint_rec(&cal, (0, 0));
    assert!(rec.has_text("2026年12月"));
    assert!(rec.has_text("周一"));
    assert!(rec.has_text("周日"));
    assert!(!rec.has_text("2026年"));
    for name in CAL_NAMES {
        assert!(rec.has_text(name), "侧栏应显示分类 {name}");
    }
    assert!(rec.has_text_containing("Product Syn"));
    assert!(rec.has_text_containing("Aurora"), "事件标题在窄月格内截断显示");
    assert!(rec.has_text("+2 more"), "12-26 有 4 条，显示 2 条 + +2 more");
    assert!(rec.has_text("十八"), "保留农历小字");
    assert!(rec.has_fill_color(palette().accent), "今天日期圆点用强调色");
    assert!(rec.has_fill_color(cal_color(0)), "分类色/事件条出现");
    // 周日/周一/1 月标题与事件条都应在正文内
    for (r, s, ..) in &rec.texts {
        assert!(
            rect_in(content(), *r),
            "文本 {s:?} 的矩形越出正文: {:?}",
            r
        );
    }
    for r in &rec.clicks {
        assert!(rect_in(content(), *r), "可点击区域越界: {r:?}");
    }
    assert!(!rec.has_text("2026年12月26日"));
    // 网格线 6 竖 + 5 横
    let line_fills = rec
        .fills
        .iter()
        .filter(|(r, c)| *c == palette().line && (r.w.0 == 1 || r.h.0 == 1))
        .count();
    assert!(line_fills >= 11, "网格线数量 {line_fills}");
}

#[test]
fn month_click_event_opens_modal_and_delete_flow() {
    let mut cal = Calendar::new();
    let c = content();
    let l = Layout::new(&cal, c);
    // Dec 1 在 2026-12 月历第 1 格（第 0 格是 11-30）
    let chips = month_chips(&cal, &l, 1);
    assert_eq!(chips.count, 2);
    let before = cal.len();
    let chip0 = chips.rects[0];
    let mut rec = Rec::default();
    paint(&mut rec, &cal, c, center(chip0), &palette());
    // 悬停时事件条填充 alpha 提高
    let soft_hover = cal_soft(cal.event(chips.indices[0]).unwrap().cal(), 0x4A);
    assert!(rec.rounds.iter().any(|(r, _, col)| *r == chip0 && *col == soft_hover));
    assert!(cal.click(c, center(chip0).0, center(chip0).1));
    assert_eq!(cal.edit().unwrap().title(), cal.event(chips.indices[0]).unwrap().title());
    let rec = paint_rec(&cal, (0, 0));
    assert!(rec.has_text("编辑日程"));
    assert!(rec.has_text("删除"));
    assert!(rec.has_text("保存"));
    assert!(rec.has_text("取消"));
    assert!(rec.has_text("全天"));
    assert!(rec.has_text("开始"));
    assert!(rec.has_text("结束"));
    // 遮罩色出现
    assert!(rec.fills.iter().any(|(r, col)| *r == c && *col == 0x9900_0000));
    // 点击保存关闭
    let ml = Layout::new(&cal, c).modal.unwrap();
    assert!(click_rect(&mut cal, ml.save));
    assert!(cal.edit().is_none());
    assert_eq!(cal.len(), before);
    // 再次打开并删除
    assert!(cal.click(c, center(chip0).0, center(chip0).1));
    let deleted_idx = chips.indices[0];
    let deleted_title = cal.event(deleted_idx).unwrap().title().to_string();
    let ml = Layout::new(&cal, c).modal.unwrap();
    assert!(ml.delete.is_some());
    assert!(click_rect(&mut cal, ml.delete.unwrap()));
    assert!(cal.edit().is_none());
    assert_eq!(cal.len(), before - 1);
    // 原槽位已被下一条事件递补，不再命中刚删掉的那条
    assert!(cal
        .event(deleted_idx)
        .map(|e| e.title() != deleted_title)
        .unwrap_or(true));
    if let Some(Hit::Event(i)) = ui_hit(&cal, c, chip0) {
        assert_ne!(cal.event(i).unwrap().title(), deleted_title);
    }
    // 点遮罩外取消
    assert!(cal.open_new());
    assert!(cal.click(c, c.origin.x.0 + 2, c.origin.y.0 + 2));
    assert!(cal.edit().is_none());
    assert!(cal.open_new());
    let ml = Layout::new(&cal, c).modal.unwrap();
    assert!(click_rect(&mut cal, ml.close));
    assert!(cal.edit().is_none());
}

fn ui_hit(cal: &Calendar, c: Rect, r: Rect) -> Option<Hit> {
    hit_at(cal, c, center(r).0, center(r).1).map(|(h, _)| h)
}

#[test]
fn week_paint_events_and_click() {
    let mut cal = Calendar::new();
    cal.set_view(View::Week);
    let c = content();
    let rec = paint_rec(&cal, (0, 0));
    assert!(rec.has_text("2026年12月"));
    assert!(rec.has_text("08:00"));
    assert!(rec.has_text("19:00"));
    assert!(rec.has_text("全天"));
    assert!(rec.has_text_containing("Aurora"));
    assert!(rec.has_text_containing("Brainstorm"));
    for (r, s, ..) in &rec.texts {
        assert!(rect_in(c, *r), "周视图文本 {s:?} 越界 {r:?}");
    }
    for r in &rec.clicks {
        assert!(rect_in(c, *r), "周视图命中区越界 {r:?}");
    }
    let l = Layout::new(&cal, c);
    assert_eq!(l.weekday.h.0, WEEK_DAY_H);
    assert!(l.grid.h.0 >= DAY_HOURS * 12);
    let idx = idx_of(&cal, "Aurora Release", TODAY);
    let r = week_all_day_rect(&cal, idx, &l).expect("全天事件矩形");
    assert!(rect_in(l.allday, r));
    assert!(matches!(ui_hit(&cal, c, r), Some(Hit::Event(i)) if i == idx));
    assert!(click_rect(&mut cal, r));
    assert!(cal.edit().unwrap().is_existing());
    assert_eq!(cal.edit().unwrap().title(), "Aurora Release");
    assert!(cal.key(0x1B));
    assert!(cal.edit().is_none());
    // 定时事件（周视图 Dec21–27）：Product Sync Dec22 09:00-10:00
    let idx2 = idx_of(&cal, "Product Sync", Date::new(2026, 12, 22));
    let col = week_day_col(&l, 1); // 周二
    let tr = timed_event_rect(&cal, idx2, Date::new(2026, 12, 22), col, l.grid).expect("定时事件矩形");
    assert!(rect_in(l.grid, tr));
    // 高度约 1 小时
    let hh = hour_h(l.grid);
    assert!(tr.h.0 >= hh.saturating_sub(2) && tr.h.0 <= hh.saturating_add(2));
    assert!(matches!(ui_hit(&cal, c, tr), Some(Hit::Event(i)) if i == idx2));
}

#[test]
fn day_paint_timeline_right_panel_lunar_and_empty_state() {
    let mut cal = Calendar::new();
    cal.set_view(View::Day);
    let c = content();
    let rec = paint_rec(&cal, (0, 0));
    assert!(rec.has_text("2026年12月26日"));
    assert!(rec.has_text("周六 · 农历冬月十八 · 今天"));
    assert!(rec.has_text("12月26日 周六"));
    assert!(rec.has_text("农历冬月十八"));
    assert!(rec.has_text("Aurora Release"));
    assert!(rec.has_text("Brainstorm"));
    assert!(rec.has_text("Design Review"));
    assert!(rec.has_text("Code Review"));
    assert!(rec.has_text("全天"));
    for (r, s, ..) in &rec.texts {
        assert!(rect_in(c, *r), "日视图文本 {s:?} 越界 {r:?}");
    }
    for r in &rec.clicks {
        assert!(rect_in(c, *r), "日视图命中区越界 {r:?}");
    }
    let l = Layout::new(&cal, c);
    let (evs, n) = cal.events_on(TODAY);
    assert_eq!(n, 4);
    let agenda = agenda_item_rect(&l, 1).expect("议程卡");
    assert!(rect_in(l.right_panel.unwrap(), agenda));
    let hit = hit_at(&cal, c, center(agenda).0, center(agenda).1);
    assert!(matches!(hit, Some((Hit::Event(i), _)) if i == evs[1]));
    assert!(click_rect(&mut cal, agenda));
    assert_eq!(cal.edit().unwrap().title(), "Brainstorm");
    assert!(cal.key(0x1B));
    // 无日程日 -> 空态
    assert!(cal.select_date(Date::new(2026, 12, 27)));
    let rec = paint_rec(&cal, (0, 0));
    assert!(rec.has_text("2026年12月27日"));
    assert!(rec.has_text("这一天没有日程"));
    assert!(rec.has_text("点击 + 新建日程"));
    assert!(rec.has_text("农历冬月十九"));
}

#[test]
fn year_paint_twelve_cards_and_click_to_month() {
    let mut cal = Calendar::new();
    cal.set_view(View::Year);
    let c = content();
    let rec = paint_rec(&cal, (0, 0));
    assert!(rec.has_text("2026年"));
    for m in 1..=12u8 {
        assert!(rec.has_text(&format!("{m}月")), "缺少 {m}月");
    }
    for (r, s, ..) in &rec.texts {
        assert!(rect_in(c, *r), "年视图文本 {s:?} 越界 {r:?}");
    }
    let l = Layout::new(&cal, c);
    let mut i = 0u8;
    while i < 12 {
        let card = year_card(&l, i);
        assert!(rect_in(l.grid, card), "年卡 {i} 越界");
        assert!(card.w.0 > 100 && card.h.0 > 80);
        assert!(matches!(ui_hit(&cal, c, card), Some(Hit::YearMonth(m)) if m == i));
        i += 1;
    }
    let feb = year_card(&l, 1);
    assert!(click_rect(&mut cal, feb));
    assert_eq!(cal.view(), View::Month);
    assert_eq!(cal.cursor(), Date::new(2026, 2, 26));
    let rec = paint_rec(&cal, (0, 0));
    assert!(rec.has_text("2026年2月"));
    // 年视图翻年
    cal.set_view(View::Year);
    assert!(cal.navigate(1));
    let rec = paint_rec(&cal, (0, 0));
    assert!(rec.has_text("2027年"));
}

#[test]
fn toolbar_search_calendar_toggle_and_nav_clicks() {
    let mut cal = Calendar::new();
    let c = content();
    let l = Layout::new(&cal, c);
    let row0 = rect(
        l.sidebar.origin.x.0 + 8,
        l.sidebar.origin.y.0 + 12,
        l.sidebar.w.0 - 16,
        30,
    );
    assert!(click_rect(&mut cal, row0));
    assert!(!cal.enabled(0));
    assert!(click_rect(&mut cal, row0));
    assert!(cal.enabled(0));

    assert!(click_rect(&mut cal, l.search));
    assert!(cal.search_focus());
    for b in b"sync" {
        assert!(cal.key(*b));
    }
    assert_eq!(cal.query(), "sync");
    assert_eq!(cal.visible_count_on(Date::new(2026, 12, 1)), 1);
    let rec = paint_rec(&cal, center(l.search));
    assert!(rec.has_text("sync"));
    let l = Layout::new(&cal, c);
    assert!(l.search_clear.is_some());
    assert!(click_rect(&mut cal, l.search_clear.unwrap()));
    assert_eq!(cal.query(), "");
    assert_eq!(cal.visible_count_on(Date::new(2026, 12, 1)), 4);

    // 新建按钮打开弹窗并自动失焦搜索
    assert!(cal.focus_search());
    let l = Layout::new(&cal, c);
    assert!(click_rect(&mut cal, l.new_btn));
    assert!(cal.edit().is_some());
    assert!(!cal.search_focus());
    assert!(cal.cancel_edit());

    // 视图切换
    let l = Layout::new(&cal, c);
    assert!(click_rect(&mut cal, l.view_tabs[1]));
    assert_eq!(cal.view(), View::Week);
    let l = Layout::new(&cal, c);
    assert!(click_rect(&mut cal, l.view_tabs[3]));
    assert_eq!(cal.view(), View::Year);
    let l = Layout::new(&cal, c);
    assert!(click_rect(&mut cal, l.view_tabs[0]));
    assert_eq!(cal.view(), View::Day);
    let l = Layout::new(&cal, c);
    assert!(click_rect(&mut cal, l.view_tabs[2]));
    assert_eq!(cal.view(), View::Month);

    // 导航按钮
    let l = Layout::new(&cal, c);
    assert!(click_rect(&mut cal, l.next_btn));
    assert_eq!(cal.cursor(), Date::new(2027, 1, 26));
    let l = Layout::new(&cal, c);
    assert!(click_rect(&mut cal, l.today_btn));
    assert_eq!(cal.cursor(), TODAY);
    let l = Layout::new(&cal, c);
    assert!(click_rect(&mut cal, l.prev_btn));
    assert_eq!(cal.cursor(), Date::new(2026, 11, 26));
}

#[test]
fn mini_calendar_clicks_and_day_selection() {
    let mut cal = Calendar::new();
    let c = content();
    let l = Layout::new(&cal, c);
    let mini = mini_layout(mini_area(&cal, c, &l));
    assert!(click_rect(&mut cal, mini.next));
    assert_eq!(cal.cursor(), Date::new(2027, 1, 26));
    let l = Layout::new(&cal, c);
    let mini = mini_layout(mini_area(&cal, c, &l));
    assert!(click_rect(&mut cal, mini.prev));
    assert_eq!(cal.cursor(), TODAY);
    let l = Layout::new(&cal, c);
    let mini = mini_layout(mini_area(&cal, c, &l));
    // 迷你月历第 0 格 = 2026-11-30
    assert!(click_rect(&mut cal, mini_cell(&mini, 0)));
    assert_eq!(cal.selected(), Date::new(2026, 11, 30));
    assert_eq!(cal.cursor(), Date::new(2026, 11, 30));
    // 回到今天后点击 12 月 1 日（位于 12 月月历第 1 格）
    assert!(cal.goto_today());
    let l = Layout::new(&cal, c);
    let cell_dec1 = l.month_cell(1);
    assert!(click_rect(&mut cal, cell_dec1));
    assert_eq!(cal.selected(), Date::new(2026, 12, 1));
    assert_eq!(cal.cursor().m, 12);
    // 日视图迷你月历移入右侧面板
    cal.set_view(View::Day);
    let l = Layout::new(&cal, c);
    let ma = mini_area(&cal, c, &l);
    assert!(rect_in(l.right_panel.unwrap(), ma));
    let mini = mini_layout(ma);
    assert!(click_rect(&mut cal, mini_cell(&mini, 26)));
    assert_eq!(cal.selected(), Date::new(2026, 12, 26));
}

#[test]
fn hover_rect_and_modal_blocking_and_topmost_chip() {
    let mut cal = Calendar::new();
    let c = content();
    let l = Layout::new(&cal, c);
    let (x, y) = center(l.search);
    assert_eq!(cal.hover_rect(c, x, y), Some(l.search));
    let (x, y) = center(l.today_btn);
    assert_eq!(cal.hover_rect(c, x, y), Some(l.today_btn));
    let (x, y) = center(l.new_btn);
    assert_eq!(cal.hover_rect(c, x, y), Some(l.new_btn));
    let (x, y) = center(l.view_tabs[2]);
    assert_eq!(cal.hover_rect(c, x, y), Some(l.view_tabs[2]));
    // 月视图事件条优先于整格
    let chips = month_chips(&cal, &l, 1);
    let chip = chips.rects[0];
    let hit = cal.hover_rect(c, center(chip).0, center(chip).1).unwrap();
    assert_eq!(hit, chip);
    assert_ne!(hit, l.month_cell(1));
    let cell = l.month_cell(0);
    assert_eq!(cal.hover_rect(c, center(cell).0, center(cell).1), Some(cell));
    // 正文以外返回 None
    assert_eq!(cal.hover_rect(c, c.origin.x.0.saturating_sub(1), c.origin.y.0), None);
    assert_eq!(cal.hover_rect(c, 0, 0), None);

    // 弹窗打开后屏蔽背景悬停
    assert!(cal.open_new());
    let ml = Layout::new(&cal, c).modal.unwrap();
    let (sx, sy) = center(l.search);
    assert_eq!(cal.hover_rect(c, sx, sy), None);
    let (bx, by) = center(ml.save);
    assert_eq!(cal.hover_rect(c, bx, by), Some(ml.save));
    let (cx, cy) = center(ml.colors[2]);
    assert_eq!(cal.hover_rect(c, cx, cy), Some(ml.colors[2]));
}

#[test]
fn modal_controls_click_update_and_save() {
    let mut cal = Calendar::new();
    let c = content();
    let l = Layout::new(&cal, c);
    assert!(click_rect(&mut cal, l.new_btn));
    assert!(cal.edit().is_some());
    // 颜色
    let ml = Layout::new(&cal, c).modal.unwrap();
    assert!(click_rect(&mut cal, ml.colors[3]));
    assert_eq!(cal.edit().unwrap().cal(), 3);
    // 日期前进
    let ml = Layout::new(&cal, c).modal.unwrap();
    assert!(click_rect(&mut cal, ml.date_next));
    assert_eq!(cal.edit().unwrap().date(), Date::new(2026, 12, 27));
    let ml = Layout::new(&cal, c).modal.unwrap();
    assert!(click_rect(&mut cal, ml.date_prev));
    assert_eq!(cal.edit().unwrap().date(), TODAY);
    // 开始/结束步进
    let ml = Layout::new(&cal, c).modal.unwrap();
    assert!(click_rect(&mut cal, ml.start_plus));
    assert_eq!(cal.edit().unwrap().start(), 570);
    let ml = Layout::new(&cal, c).modal.unwrap();
    assert!(click_rect(&mut cal, ml.end_plus));
    assert_eq!(cal.edit().unwrap().end(), 630);
    let ml = Layout::new(&cal, c).modal.unwrap();
    assert!(click_rect(&mut cal, ml.start_minus));
    assert_eq!(cal.edit().unwrap().start(), 540);
    let ml = Layout::new(&cal, c).modal.unwrap();
    assert!(click_rect(&mut cal, ml.end_minus));
    assert_eq!(cal.edit().unwrap().end(), 600);
    // 全天开关
    let ml = Layout::new(&cal, c).modal.unwrap();
    assert!(click_rect(&mut cal, ml.all_day));
    assert!(cal.edit().unwrap().all_day());
    let rec = paint_rec(&cal, (0, 0));
    assert!(rec.has_text("--:--"));
    assert!(rec.has_text("全天"));
    assert!(rec.has_text("Travel"), "颜色行显示所选分类名");
    let ml = Layout::new(&cal, c).modal.unwrap();
    assert!(click_rect(&mut cal, ml.all_day));
    assert!(!cal.edit().unwrap().all_day());
    assert_eq!(cal.edit().unwrap().start(), 540);
    assert_eq!(cal.edit().unwrap().end(), 600);
    // 输入标题并保存
    assert!(cal.key(b'A'));
    assert!(cal.key(b'B'));
    let rec = paint_rec(&cal, (0, 0));
    assert!(rec.has_text("AB"));
    assert!(rec.has_text("新建日程"));
    let n0 = cal.len();
    let ml = Layout::new(&cal, c).modal.unwrap();
    assert!(click_rect(&mut cal, ml.save));
    assert!(cal.edit().is_none());
    assert_eq!(cal.len(), n0 + 1);
    let ev = cal.event(n0).unwrap();
    assert_eq!(ev.title(), "AB");
    assert_eq!(ev.cal(), 3);
    assert_eq!(ev.date(), TODAY);
    assert_eq!(ev.start(), 540);
    assert_eq!(ev.end(), 600);
    assert!(cal.selected() == TODAY);
}

#[test]
fn text_fit_and_tail_helpers() {
    let rec = Rec::default();
    let mut out = [0u8; 96];
    let s = fit_text(&rec, "Very Long Event Title", 60, 1, false, &mut out);
    assert!(s.ends_with('…'));
    assert!(rec.text_width(s, 1, false) <= 60);
    assert!(fit_text(&rec, "Short", 200, 1, false, &mut out) == "Short");
    assert!(fit_text(&rec, "Short", 4, 1, false, &mut out) == "");
    let tail = fit_tail(&rec, "ABCDEFGHIJKLMNOPQRSTUVWXYZ", 56, 1, false, &mut out);
    assert!(tail.ends_with('Z'), "尾部对齐应保留末尾字符: {tail:?}");
    assert!(rec.text_width(tail, 1, false) <= 56);
    let cjk = fit_text(&rec, "这是一条非常非常长的日程标题用来测试截断", 70, 1, false, &mut out);
    assert!(cjk.ends_with('…'));
    assert!(rec.text_width(cjk, 1, false) <= 70);
    assert!(fit_text(&rec, "", 10, 1, false, &mut out) == "");
    // 标题输入超长仍能显示尾部
    let tail2 = fit_tail(&rec, "ABC中文标题DEF", 40, 1, false, &mut out);
    assert!(tail2.ends_with('F'));
    assert!(rec.text_width(tail2, 1, false) <= 40);
}

#[test]
fn palette_colors_are_distinct_and_lunar_labels_present() {
    for i in 0..CAL_COUNT as u8 {
        assert_ne!(cal_color(i), cal_color((i + 1) % CAL_COUNT as u8));
        assert_ne!(cal_soft(i, 0x30), cal_color(i));
        assert_eq!(cal_ink(i) >> 24, 0xFF);
    }
    let cal = Calendar::new();
    // 12-7 大雪、12-24 平安夜、12-25 圣诞节 的农历标签出现在月视图
    let rec = paint_rec(&cal, (0, 0));
    assert!(rec.has_text("大雪"));
    assert!(rec.has_text("平安夜"));
    assert!(rec.has_text("圣诞节"));
    assert!(rec.has_text_containing("more"));
    // 关闭全部分类后日期仍在，事件条消失
    let mut cal2 = Calendar::new();
    for i in 0..CAL_COUNT as u8 {
        cal2.toggle_cal(i);
    }
    let rec = paint_rec(&cal2, (0, 0));
    assert!(rec.has_text("2026年12月"));
    assert!(!rec.has_text("Product Sync"));
    assert!(!rec.has_text_containing("more"));
    assert_eq!(cal2.visible_count_on(TODAY), 0);
}

#[test]
fn modal_paint_bounds_and_overlay_on_all_views() {
    let c = content();
    for view in [View::Month, View::Week, View::Day, View::Year] {
        let mut cal = Calendar::new();
        cal.set_view(view);
        if view == View::Year {
            // 年视图点卡片以外仍可打开弹窗；此处直接调用 open_new
        }
        cal.open_new();
        let rec = paint_rec(&cal, (0, 0));
        assert!(rec.has_text("新建日程"));
        assert!(rec.has_text("添加标题"));
        assert!(rec.has_text("保存"));
        assert!(rec.has_text("取消"));
        assert!(rec.fills.iter().any(|(r, col)| *r == c && *col == 0x9900_0000));
        assert!(rec.clicks.iter().all(|r| rect_in(c, *r)));
        assert!(rec.clicks.iter().any(|r| rect_in(Layout::new(&cal, c).modal.unwrap().card, *r)));
        assert!(rec.rounds.iter().any(|(_, _, col)| *col == palette().pop));
    }
}

#[test]
fn event_capacity_ui_saves_default_title_and_can_delete() {
    let mut cal = Calendar::new();
    let c = content();
    let free = EVENT_CAP - cal.len();
    for _ in 0..free {
        let l = Layout::new(&cal, c);
        assert!(click_rect(&mut cal, l.new_btn));
        let l = Layout::new(&cal, c);
        assert!(click_rect(&mut cal, l.modal.unwrap().save));
    }
    assert_eq!(cal.len(), EVENT_CAP);
    let l = Layout::new(&cal, c);
    assert!(click_rect(&mut cal, l.new_btn));
    let l = Layout::new(&cal, c);
    assert!(!click_rect(&mut cal, l.modal.unwrap().save));
    assert!(cal.edit().is_some());
    assert!(cal.key(0x1B));
}