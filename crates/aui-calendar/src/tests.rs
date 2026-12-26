use super::*;

fn title_idx(cal: &Calendar, title: &str, date: Date) -> Option<usize> {
    (0..cal.len()).find(|&i| {
        let e = cal.event(i).unwrap();
        e.title() == title && e.date() == date
    })
}

#[test]
fn default_state_is_dec_2026_month_with_seed_events() {
    let c = Calendar::new();
    assert_eq!(c.view(), View::Month);
    assert_eq!(c.today(), TODAY);
    assert_eq!(c.cursor(), TODAY);
    assert_eq!(c.selected(), TODAY);
    assert_eq!(c.len(), 58);
    assert!(c.len() < EVENT_CAP);
    assert!(c.edit().is_none());
    assert!(!c.search_focus());
    for cal in 0..CAL_COUNT as u8 {
        assert!(c.enabled(cal), "分类 {cal} 默认开启");
    }
    let (evs, n) = c.events_on(TODAY);
    assert_eq!(n, 4, "12-26 应有全天+3 条定时日程");
    assert_eq!(c.event(evs[0]).unwrap().title(), "Aurora Release");
    assert!(c.event(evs[0]).unwrap().all_day());
    assert_eq!(c.event(evs[1]).unwrap().title(), "Brainstorm");
    assert_eq!(c.event(evs[1]).unwrap().start(), 600);
    assert_eq!(c.visible_count_on(Date::new(2026, 12, 27)), 0);
    assert_eq!(c.event(0).unwrap().title(), "Product Sync");
}

#[test]
fn date_math_weekday_and_month_grid() {
    assert_eq!(days_in_month(2026, 2), 28);
    assert_eq!(days_in_month(2024, 2), 29);
    assert_eq!(days_in_month(1900, 2), 28);
    assert_eq!(days_in_month(2000, 2), 29);
    assert_eq!(weekday_sun0(2026, 12, 1), 2);
    assert_eq!(weekday_mon0(Date::new(2026, 12, 1)), 1);
    assert_eq!(weekday_mon0(Date::new(2026, 12, 26)), 5);
    assert_eq!(month_grid_start(2026, 12), Date::new(2026, 11, 30));
    assert_eq!(month_cell_date(2026, 12, 0), Date::new(2026, 11, 30));
    assert_eq!(month_cell_date(2026, 12, 41), Date::new(2027, 1, 10));
    assert_eq!(month_cell_date(2026, 12, 1), Date::new(2026, 12, 1));
    assert_eq!(week_start(Date::new(2026, 12, 26)), Date::new(2026, 12, 21));
    assert_eq!(add_days(Date::new(2026, 12, 31), 1), Date::new(2027, 1, 1));
    assert_eq!(add_days(Date::new(2027, 1, 1), -1), Date::new(2026, 12, 31));
    assert_eq!(add_months(Date::new(2026, 1, 31), 1), Date::new(2026, 2, 28));
    assert_eq!(add_months(Date::new(2024, 1, 31), 1), Date::new(2024, 2, 29));
    assert_eq!(add_months(Date::new(2026, 12, 31), 1), Date::new(2027, 1, 31));
    assert_eq!(add_years(Date::new(2024, 2, 29), 1), Date::new(2025, 2, 28));
    let mut b = [0u8; 5];
    assert_eq!(fmt_hhmm(0, &mut b), "00:00");
    assert_eq!(fmt_hhmm(9 * 60 + 5, &mut b), "09:05");
    assert_eq!(fmt_hhmm(23 * 60 + 59, &mut b), "23:59");
}

#[test]
fn view_navigation_titles_and_today() {
    let mut c = Calendar::new();
    assert_eq!(c.title(), Title::Month(2026, 12));
    assert!(c.navigate(-1));
    assert_eq!(c.cursor(), Date::new(2026, 11, 26));
    assert_eq!(c.selected(), c.cursor());
    assert_eq!(c.title(), Title::Month(2026, 11));
    assert!(c.navigate(1));
    assert!(c.navigate(1));
    assert_eq!(c.cursor(), Date::new(2027, 1, 26));
    assert_eq!(c.title(), Title::Month(2027, 1));
    assert!(c.goto_today());
    assert_eq!(c.cursor(), TODAY);
    assert!(!c.goto_today());

    assert!(c.set_view(View::Week));
    assert_eq!(c.title(), Title::Month(2026, 12));
    assert!(c.navigate(1));
    assert_eq!(c.cursor(), Date::new(2027, 1, 2));
    assert!(c.navigate(-1));
    assert_eq!(c.cursor(), TODAY);

    assert!(c.set_view(View::Day));
    assert_eq!(c.title(), Title::Day(TODAY));
    assert!(c.navigate(1));
    assert_eq!(c.selected(), Date::new(2026, 12, 27));
    assert!(c.navigate(-1));
    assert_eq!(c.cursor(), TODAY);

    assert!(c.set_view(View::Year));
    assert_eq!(c.title(), Title::Year(2026));
    assert!(c.navigate(1));
    assert_eq!(c.cursor(), Date::new(2027, 12, 26));
    assert_eq!(c.title(), Title::Year(2027));
    assert!(c.goto_today());
    assert_eq!(c.title(), Title::Year(2026));

    // 月视图跨年：12 月 31 日 → 1 月 31 日；1 月 31 日 → 2 月 28 日
    let mut d = Calendar::new();
    assert!(d.select_date(Date::new(2026, 12, 31)));
    assert!(d.navigate(1));
    assert_eq!(d.cursor(), Date::new(2027, 1, 31));
    assert!(d.navigate(1));
    assert_eq!(d.cursor(), Date::new(2027, 2, 28));
    assert!(!d.set_view(View::Month));
}

#[test]
fn calendar_toggle_search_filter_and_clear() {
    let mut c = Calendar::new();
    assert_eq!(c.visible_count_on(TODAY), 4);
    assert!(c.toggle_cal(5)); // Marketing：Aurora Release 全天
    assert!(!c.enabled(5));
    assert_eq!(c.visible_count_on(TODAY), 3);
    assert_eq!(c.event_visible(title_idx(&c, "Aurora Release", TODAY).unwrap()), false);
    assert!(c.toggle_cal(5));
    assert_eq!(c.visible_count_on(TODAY), 4);

    assert!(c.focus_search());
    assert!(c.search_focus());
    for b in b"design" {
        assert!(c.key(*b));
    }
    assert_eq!(c.query(), "design");
    assert_eq!(c.visible_count_on(TODAY), 1, "仅 Design Review 命中");
    let idx = title_idx(&c, "Design Review", TODAY).unwrap();
    assert!(c.event_visible(idx));
    assert!(!c.event_visible(title_idx(&c, "Code Review", TODAY).unwrap()));
    assert!(c.query_matches("DESIGN Review"), "大小写不敏感");
    assert!(!c.query_matches("Aurora"));
    assert!(c.key(0x08)); // 删除一个字符
    assert_eq!(c.query(), "desig");
    assert!(c.key(0x1B)); // Esc 失焦但保留查询
    assert!(!c.search_focus());
    assert_eq!(c.query(), "desig");
    assert!(c.clear_query());
    assert_eq!(c.query(), "");
    assert!(!c.clear_query());
    assert_eq!(c.visible_count_on(TODAY), 4);
    // 非搜索态快捷输入
    assert!(c.key(b'/'));
    assert!(c.search_focus());
    assert!(c.key(0x1B));
    assert!(!c.key(b'x'));
    assert_eq!(c.query(), "", "失焦后普通字母不进入搜索");

    // 搜索空格/UTF-8 截断保护：空查询不误伤
    assert!(c.focus_search());
    for _ in 0..40 {
        c.key(b'a');
    }
    assert!(c.query().len() <= QUERY_CAP);
    assert_eq!(c.query(), "a".repeat(QUERY_CAP));
}

#[test]
fn new_event_modal_save_and_all_day_toggle() {
    let mut c = Calendar::new();
    assert!(c.open_new());
    {
        let e = c.edit().unwrap();
        assert!(!e.is_existing());
        assert_eq!(e.date(), TODAY);
        assert_eq!(e.cal(), 0);
        assert_eq!(e.start(), 540);
        assert_eq!(e.end(), 600);
        assert!(e.title_placeholder());
    }
    assert!(c.key(b' '));
    assert!(c.key(0x08));
    for b in b"Demo" {
        assert!(c.key(*b));
    }
    assert_eq!(c.edit().unwrap().title(), "Demo");
    assert!(!c.edit().unwrap().title_placeholder());
    assert!(c.edit_set_cal(2));
    assert!(!c.edit_set_cal(2));
    assert!(c.edit_shift_date(1));
    assert_eq!(c.edit().unwrap().date(), Date::new(2026, 12, 27));
    assert!(c.edit_shift_start(1));
    assert_eq!(c.edit().unwrap().start(), 570);
    assert!(c.edit_shift_end(1));
    assert_eq!(c.edit().unwrap().end(), 630);
    assert!(c.edit_toggle_all_day());
    assert!(c.edit().unwrap().all_day());
    assert_eq!(c.edit().unwrap().start(), 0);
    assert_eq!(c.edit().unwrap().end(), 1440);
    assert!(!c.edit_shift_start(1));
    assert!(!c.edit_shift_end(-1));
    assert!(c.edit_toggle_all_day());
    assert!(!c.edit().unwrap().all_day());
    assert_eq!(c.edit().unwrap().start(), 540);
    assert_eq!(c.edit().unwrap().end(), 600);
    assert!(c.edit_shift_start(1));
    assert!(c.edit_shift_end(1));
    assert!(c.save_edit());
    assert!(c.edit().is_none());
    assert_eq!(c.len(), 59);
    assert_eq!(c.selected(), Date::new(2026, 12, 27));
    assert_eq!(c.cursor(), Date::new(2026, 12, 27));
    let idx = title_idx(&c, "Demo", Date::new(2026, 12, 27)).unwrap();
    let ev = c.event(idx).unwrap();
    assert_eq!(ev.cal(), 2);
    assert_eq!(ev.start(), 570);
    assert_eq!(ev.end(), 630);
    assert!(!ev.all_day());
}

#[test]
fn empty_title_uses_default_and_enter_saves_escape_cancels() {
    let mut c = Calendar::new();
    assert!(c.open_new());
    assert!(c.key(0x0D));
    assert!(c.edit().is_none());
    assert_eq!(c.len(), 59);
    assert_eq!(c.event(c.len() - 1).unwrap().title(), "新建日程");
    assert!(c.event(c.len() - 1).unwrap().all_day() == false);

    assert!(c.open_new());
    for b in b"abc" {
        c.key(*b);
    }
    assert!(c.key(0x08));
    assert_eq!(c.edit().unwrap().title(), "ab");
    assert!(c.key(0x1B));
    assert!(c.edit().is_none());
    assert_eq!(c.len(), 59);

    // 快捷 N / T / 方向键
    assert!(c.key(b'n'));
    assert!(c.edit().is_some());
    assert!(c.key(0x1B));
    assert!(c.navigate(1));
    assert!(c.key(b't'));
    assert_eq!(c.cursor(), TODAY);
    assert!(c.handle_ui_key(0x83)); // right
    assert_eq!(c.cursor(), Date::new(2027, 1, 26));
    assert!(c.handle_ui_key(0x84)); // home
    assert_eq!(c.cursor(), TODAY);
    assert!(c.handle_ui_key(0x81)); // down -> +7 days
    assert_eq!(c.selected(), Date::new(2027, 1, 2));
    assert_eq!(c.cursor(), TODAY, "月视图下若未跨月仅移动 selected");
    assert!(c.handle_ui_key(0x80));
    assert_eq!(c.selected(), TODAY);
    // 日视图 selected 与 cursor 同步
    assert!(c.set_view(View::Day));
    assert!(c.handle_ui_key(0x81));
    assert_eq!(c.cursor(), Date::new(2027, 1, 2));
    assert_eq!(c.selected(), Date::new(2027, 1, 2));
}

#[test]
fn edit_existing_update_delete_and_cancel() {
    let mut c = Calendar::new();
    let idx0 = 0usize;
    let old_title = c.event(idx0).unwrap().title().to_string();
    assert!(c.open_edit(idx0));
    assert!(c.edit().unwrap().is_existing());
    assert_eq!(c.edit().unwrap().title(), old_title);
    assert!(c.key(0x08));
    assert!(c.key(b'!'));
    assert_eq!(c.edit().unwrap().title(), "Product Syn!");
    assert!(c.edit_set_cal(3));
    assert!(c.save_edit());
    assert_eq!(c.event(idx0).unwrap().title(), "Product Syn!");
    assert_eq!(c.event(idx0).unwrap().cal(), 3);
    assert_eq!(c.len(), 58);

    assert!(c.open_edit(idx0));
    assert!(c.cancel_edit());
    assert_eq!(c.event(idx0).unwrap().title(), "Product Syn!");
    assert!(!c.cancel_edit());

    assert!(c.open_edit(idx0));
    assert!(c.delete_edit());
    assert!(c.edit().is_none());
    assert_eq!(c.len(), 57);
    assert!(title_idx(&c, "Product Syn!", Date::new(2026, 11, 30)).is_none());
    assert!(!c.open_edit(999));
    assert!(!c.save_edit());
    assert!(!c.delete_edit());
}

#[test]
fn delete_new_event_is_cancel_and_capacity_is_bounded() {
    let mut c = Calendar::new();
    assert!(c.open_new());
    assert!(!c.delete_edit());
    assert!(c.edit().is_none());
    assert_eq!(c.len(), 58);

    let free = EVENT_CAP - c.len();
    for _ in 0..free {
        assert!(c.open_new());
        assert!(c.save_edit());
    }
    assert_eq!(c.len(), EVENT_CAP);
    assert_eq!(c.visible_count_on(TODAY), 4 + free);
    assert!(c.open_new());
    assert!(!c.save_edit(), "满容量拒绝保存并保留弹窗");
    assert!(c.edit().is_some());
    assert_eq!(c.len(), EVENT_CAP);
    assert!(c.cancel_edit());
    assert_eq!(c.len(), EVENT_CAP);
}

#[test]
fn time_and_date_stepper_clamps() {
    let mut c = Calendar::new();
    assert!(c.open_new());
    // 开始时间下移到 00:00，结束跟随保持 > start
    for _ in 0..40 {
        c.edit_shift_start(-1);
    }
    let e = c.edit().unwrap();
    assert_eq!(e.start(), 0);
    assert!(e.end() >= 30);
    // 结束上移到 24:00
    for _ in 0..80 {
        c.edit_shift_end(1);
    }
    assert_eq!(c.edit().unwrap().end(), 1440);
    // 开始上移到 23:30；结束保持 24:00
    for _ in 0..80 {
        c.edit_shift_start(1);
    }
    let e = c.edit().unwrap();
    assert_eq!(e.start(), 23 * 60 + 30);
    assert_eq!(e.end(), 1440);
    // 结束下压到不能低于 start+30
    for _ in 0..80 {
        c.edit_shift_end(-1);
    }
    let e = c.edit().unwrap();
    assert!(e.end() > e.start(), "结束始终晚于开始");
    assert!(e.start() < 23 * 60 + 30);
    assert!(c.edit_toggle_all_day());
    assert!(!c.edit_shift_end(1));
    assert!(!c.edit_shift_start(-1));
}

#[test]
fn wheel_and_palette_and_lunar_accessors_do_not_panic() {
    let mut c = Calendar::new();
    assert!(!c.wheel(0));
    assert!(c.wheel(1));
    assert_eq!(c.cursor(), Date::new(2027, 1, 26));
    assert!(c.open_new());
    assert!(!c.wheel(-1), "弹窗打开时滚轮忽略");
    assert!(c.cancel_edit());
    assert_eq!(c.query_matches("anything"), true);
    assert_eq!(c.hover_rect(aui_core::Rect::default(), 0, 0), None);
    assert_eq!(c.click(aui_core::Rect::default(), 0, 0), false);
    assert!(c.event(999).is_none());
    assert!(c.event_mut(0).is_some());
    assert!(fmt_hhmm(3000, &mut [0u8; 5]) == "23:59");
}