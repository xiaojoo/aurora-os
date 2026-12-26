#![allow(missing_docs)]
//! 日历布局与绘制（ADR-863）。
//!
//! 信息架构参考 dayflow-js/calendar：左侧日历分类与迷你月历、顶部「新建 / 日周月年
//! 分段 / 搜索」工具栏、月/周/日/年四种视图与新建/编辑弹窗。布局只依赖 [`Calendar`]
//! 状态和窗口正文矩形；绘制通过 [`CalendarDraw`] 输出，桌面适配器将矩形、文字、图标
//! 落到 AUI 像素目标上。

use aui_core::{Px, Point, Rect};

use crate::lunar;
use crate::{
    add_days, fmt_hhmm, month_cell_date, week_start,
    weekday_mon0, Calendar, Date, Event, Title, View, CAL_COUNT, CAL_NAMES, DAY_END_MIN,
    DAY_HOURS, DAY_START_MIN, VIEW_NAMES, WEEKDAY_NAMES,
};

/// 侧栏宽度。
pub const SIDEBAR_W: u16 = 196;
/// 顶部工具栏高度。
pub const TOOLBAR_H: u16 = 46;
/// 月/周/年视图标题行高度。
pub const HEADER_H: u16 = 44;
/// 日视图标题行高度（标题 + 星期/农历副标题）。
pub const DAY_HEADER_H: u16 = 58;
/// 周视图星期行高度。
pub const WEEK_DAY_H: u16 = 30;
/// 月视图星期行高度。
pub const MONTH_WEEKDAY_H: u16 = 24;
/// 全天栏高度。
pub const ALLDAY_H: u16 = 30;
/// 日视图右侧面板宽度。
pub const RIGHT_W: u16 = 232;
/// 时间网格左侧刻度槽宽度。
pub const TIME_GUTTER: u16 = 56;
/// 迷你月历高度。
pub const MINI_H: u16 = 170;
/// 弹窗宽高（默认内容区下）。
pub const MODAL_W: u16 = 420;
pub const MODAL_H: u16 = 376;

const VIEW_TAB_W: u16 = 52;
const VIEW_TAB_H: u16 = 28;
const VIEW_TABS_W: u16 = VIEW_TAB_W * 4;
const SEARCH_W: u16 = 164;
const NEW_BTN: u16 = 28;
const NAV_W: u16 = 118;
const CHIP_H: u16 = 16;
const CHIP_GAP: u16 = 2;

/// 日历分类色（日/周/月/年四种视图共用；暗色主题下与 DayFlow 参考的七色分类一致）。
pub const CAL_COLORS: [u32; CAL_COUNT] = [
    0xFF5B8DEF, // Product Team - blue
    0xFF35C4E8, // Personal - cyan
    0xFFA78BFA, // Learning - purple
    0xFFFB923C, // Travel - orange
    0xFF34D399, // Wellness - green
    0xFFF472B6, // Marketing - pink
    0xFF2DD4BF, // Support - teal
];

/// 分类色（不透明）。
pub fn cal_color(cal: u8) -> u32 {
    CAL_COLORS
        .get(usize::from(cal))
        .copied()
        .unwrap_or(CAL_COLORS[0])
}

/// 分类色的半透明填充（用于事件条/选中背景）。
pub fn cal_soft(cal: u8, alpha: u8) -> u32 {
    (u32::from(alpha) << 24) | (cal_color(cal) & 0x00FF_FFFF)
}

/// 分类色的浅色文字（把分类色向白色混合 40%，保证暗色底上的可读性）。
pub fn cal_ink(cal: u8) -> u32 {
    let c = cal_color(cal);
    let mix = |sh: u16| -> u32 {
        let v = (c >> sh) & 0xFF;
        let out = v + (255 - v) * 96 / 255;
        out.min(255)
    };
    (0xFF << 24) | (mix(16) << 16) | (mix(8) << 8) | mix(0)
}

/// 文字对齐方式（右对齐用于时间刻度与月格日期）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

/// 日历绘制所需图标。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalendarIcon {
    Plus,
    Search,
    Check,
    ChevronLeft,
    ChevronRight,
    Close,
    Trash,
}

/// 日历绘制后端抽象（桌面像素后端与测试记录器都实现它）。
pub trait CalendarDraw {
    fn fill(&mut self, r: Rect, color: u32);
    fn fill_round(&mut self, r: Rect, radius: u16, color: u32);
    fn stroke_round(&mut self, r: Rect, radius: u16, thickness: u16, color: u32);
    fn text(&mut self, r: Rect, s: &str, color: u32, scale: u16, bold: bool, align: TextAlign);
    fn text_width(&self, s: &str, scale: u16, bold: bool) -> u16;
    fn icon(&mut self, r: Rect, icon: CalendarIcon, color: u32);
    fn set_clip(&mut self, clip: Rect);
    fn clear_clip(&mut self);
    fn clickable(&mut self, r: Rect);
}

/// 桌面主题到日历调色板的映射。
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub bg1: u32,
    pub bg2: u32,
    pub bg3: u32,
    pub line: u32,
    pub tx: u32,
    pub tx2: u32,
    pub tx3: u32,
    pub accent: u32,
    pub accent_soft: u32,
    pub accent_ink: u32,
    pub on_accent: u32,
    pub pop: u32,
    pub pop_edge: u32,
    pub btn_hover: u32,
    pub warn: u32,
}

fn rect(x: u16, y: u16, w: u16, h: u16) -> Rect {
    Rect {
        origin: Point {
            x: Px(x),
            y: Px(y),
        },
        w: Px(w),
        h: Px(h),
    }
}

fn right(r: Rect) -> u16 {
    r.origin.x.0.saturating_add(r.w.0)
}

fn bottom(r: Rect) -> u16 {
    r.origin.y.0.saturating_add(r.h.0)
}

fn contains(r: Rect, x: u16, y: u16) -> bool {
    x >= r.origin.x.0
        && y >= r.origin.y.0
        && x < right(r)
        && y < bottom(r)
}

fn inset(r: Rect, dx: u16, dy: u16) -> Rect {
    rect(
        r.origin.x.0.saturating_add(dx),
        r.origin.y.0.saturating_add(dy),
        r.w.0.saturating_sub(dx.saturating_mul(2)),
        r.h.0.saturating_sub(dy.saturating_mul(2)),
    )
}

fn col_rect(area: Rect, cols: u16, i: u16) -> Rect {
    let x0 = area.origin.x.0.saturating_add(
        (u32::from(area.w.0) * u32::from(i) / u32::from(cols.max(1))) as u16,
    );
    let x1 = area.origin.x.0.saturating_add(
        (u32::from(area.w.0) * u32::from(i + 1) / u32::from(cols.max(1))) as u16,
    );
    rect(x0, area.origin.y.0, x1.saturating_sub(x0), area.h.0)
}

fn row_rect(area: Rect, rows: u16, i: u16) -> Rect {
    let y0 = area.origin.y.0.saturating_add(
        (u32::from(area.h.0) * u32::from(i) / u32::from(rows.max(1))) as u16,
    );
    let y1 = area.origin.y.0.saturating_add(
        (u32::from(area.h.0) * u32::from(i + 1) / u32::from(rows.max(1))) as u16,
    );
    rect(area.origin.x.0, y0, area.w.0, y1.saturating_sub(y0))
}

/// 可点击/可悬停控件标识。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Hit {
    CalToggle(u8),
    MiniPrev,
    MiniNext,
    MiniDay(u8),
    New,
    View(u8),
    Search,
    SearchClear,
    Prev,
    Today,
    Next,
    MonthDay(u8),
    YearMonth(u8),
    Event(usize),
    ModalTitle,
    ModalClose,
    ModalColor(u8),
    ModalDatePrev,
    ModalDateNext,
    ModalStartMinus,
    ModalStartPlus,
    ModalEndMinus,
    ModalEndPlus,
    ModalAllDay,
    ModalDelete,
    ModalCancel,
    ModalSave,
}

#[allow(dead_code)]
struct Layout {
    content: Rect,
    sidebar: Rect,
    main: Rect,
    new_btn: Rect,
    view_tabs: [Rect; 4],
    search: Rect,
    search_clear: Option<Rect>,
    body: Rect,
    center: Rect,
    right_panel: Option<Rect>,
    header: Rect,
    prev_btn: Rect,
    today_btn: Rect,
    next_btn: Rect,
    weekday: Rect,
    allday: Rect,
    grid: Rect,
    modal: Option<ModalLayout>,
}

#[allow(dead_code)]
struct MiniLayout {
    area: Rect,
    prev: Rect,
    next: Rect,
    grid: Rect,
}

struct ModalLayout {
    card: Rect,
    title_input: Rect,
    close: Rect,
    colors: [Rect; CAL_COUNT],
    date_box: Rect,
    date_prev: Rect,
    date_next: Rect,
    all_day: Rect,
    start_box: Rect,
    start_minus: Rect,
    start_plus: Rect,
    end_box: Rect,
    end_minus: Rect,
    end_plus: Rect,
    delete: Option<Rect>,
    cancel: Rect,
    save: Rect,
}

impl Layout {
    fn new(cal: &Calendar, content: Rect) -> Layout {
        let side_w = SIDEBAR_W.min(content.w.0);
        let sidebar = rect(content.origin.x.0, content.origin.y.0, side_w, content.h.0);
        let main_x = content.origin.x.0.saturating_add(side_w);
        let main_w = content.w.0.saturating_sub(side_w);
        let main = rect(main_x, content.origin.y.0, main_w, content.h.0);
        let toolbar_h = TOOLBAR_H.min(content.h.0);
        let body_y = content.origin.y.0.saturating_add(toolbar_h);
        let body_h = content.h.0.saturating_sub(toolbar_h);
        let body = rect(main.origin.x.0, body_y, main_w, body_h);

        let new_btn = rect(
            main.origin.x.0.saturating_add(14),
            content.origin.y.0.saturating_add((toolbar_h.saturating_sub(NEW_BTN)) / 2),
            NEW_BTN,
            NEW_BTN,
        );
        let tabs_x = main.origin.x.0.saturating_add(main_w.saturating_sub(VIEW_TABS_W) / 2);
        let tabs_y = content.origin.y.0.saturating_add((toolbar_h.saturating_sub(VIEW_TAB_H)) / 2);
        let view_tabs = [
            rect(tabs_x, tabs_y, VIEW_TAB_W, VIEW_TAB_H),
            rect(tabs_x.saturating_add(VIEW_TAB_W), tabs_y, VIEW_TAB_W, VIEW_TAB_H),
            rect(
                tabs_x.saturating_add(VIEW_TAB_W * 2),
                tabs_y,
                VIEW_TAB_W,
                VIEW_TAB_H,
            ),
            rect(
                tabs_x.saturating_add(VIEW_TAB_W * 3),
                tabs_y,
                VIEW_TAB_W,
                VIEW_TAB_H,
            ),
        ];
        let search = rect(
            right(main).saturating_sub(16 + SEARCH_W),
            content.origin.y.0.saturating_add((toolbar_h.saturating_sub(VIEW_TAB_H)) / 2),
            SEARCH_W,
            VIEW_TAB_H,
        );
        let search_clear = if cal.query().is_empty() {
            None
        } else {
            Some(rect(
                right(search).saturating_sub(24),
                search.origin.y.0.saturating_add(4),
                20,
                20,
            ))
        };

        let (center, right_panel) = if cal.view() == View::Day {
            let rw = RIGHT_W.min(main_w.saturating_sub(300));
            let rp = rect(
                right(main).saturating_sub(rw),
                body_y,
                rw,
                body_h,
            );
            let c = rect(main.origin.x.0, body_y, main_w.saturating_sub(rw), body_h);
            (c, Some(rp))
        } else {
            (body, None)
        };

        let header_h = if cal.view() == View::Day {
            DAY_HEADER_H
        } else {
            HEADER_H
        }
        .min(center.h.0);
        let header = rect(center.origin.x.0, center.origin.y.0, center.w.0, header_h);
        let nav_y = header
            .origin
            .y.0
            .saturating_add(header.h.0.saturating_sub(28) / 2);
        let nav_x = right(header).saturating_sub(16 + NAV_W);
        let prev_btn = rect(nav_x, nav_y, 28, 28);
        let today_btn = rect(nav_x.saturating_add(32), nav_y, 54, 28);
        let next_btn = rect(nav_x.saturating_add(90), nav_y, 28, 28);

        let after_header = bottom(header);
        let (weekday, allday, grid) = match cal.view() {
            View::Month => {
                let wh = MONTH_WEEKDAY_H.min(center.h.0.saturating_sub(header.h.0));
                let wd = rect(center.origin.x.0, after_header, center.w.0, wh);
                let gy = bottom(wd);
                let g = rect(
                    center.origin.x.0,
                    gy,
                    center.w.0,
                    bottom(center).saturating_sub(gy),
                );
                (wd, rect(0, 0, 0, 0), g)
            }
            View::Week => {
                let wh = WEEK_DAY_H.min(center.h.0.saturating_sub(header.h.0));
                let wd = rect(center.origin.x.0, after_header, center.w.0, wh);
                let ah = ALLDAY_H.min(bottom(center).saturating_sub(bottom(wd)));
                let ad = rect(center.origin.x.0, bottom(wd), center.w.0, ah);
                let gy = bottom(ad);
                let g = rect(
                    center.origin.x.0,
                    gy,
                    center.w.0,
                    bottom(center).saturating_sub(gy),
                );
                (wd, ad, g)
            }
            View::Day => {
                let ah = ALLDAY_H.min(center.h.0.saturating_sub(header.h.0));
                let ad = rect(center.origin.x.0, after_header, center.w.0, ah);
                let gy = bottom(ad);
                let g = rect(
                    center.origin.x.0,
                    gy,
                    center.w.0,
                    bottom(center).saturating_sub(gy),
                );
                (rect(0, 0, 0, 0), ad, g)
            }
            View::Year => (
                rect(0, 0, 0, 0),
                rect(0, 0, 0, 0),
                rect(
                    center.origin.x.0.saturating_add(12),
                    after_header.saturating_add(4),
                    center.w.0.saturating_sub(24),
                    bottom(center)
                        .saturating_sub(after_header.saturating_add(4))
                        .saturating_sub(10),
                ),
            ),
        };

        let modal = match cal.edit() {
            None => None,
            Some(form) => Some(modal_layout(content, form.is_existing())),
        };

        Layout {
            content,
            sidebar,
            main,
            new_btn,
            view_tabs,
            search,
            search_clear,
            body,
            center,
            right_panel,
            header,
            prev_btn,
            today_btn,
            next_btn,
            weekday,
            allday,
            grid,
            modal,
        }
    }

    fn month_cell(&self, idx: u16) -> Rect {
        let row = idx / 7;
        let col = idx % 7;
        let r = row_rect(self.grid, 6, row);
        col_rect(r, 7, col)
    }

    fn timed_cols(&self, gutter: u16) -> Rect {
        rect(
            self.grid.origin.x.0.saturating_add(gutter),
            self.grid.origin.y.0,
            self.grid.w.0.saturating_sub(gutter),
            self.grid.h.0,
        )
    }
}

fn modal_layout(content: Rect, existing: bool) -> ModalLayout {
    let mw = MODAL_W.min(content.w.0.saturating_sub(16));
    let mh = MODAL_H.min(content.h.0.saturating_sub(8));
    let mx = content.origin.x.0.saturating_add(content.w.0.saturating_sub(mw) / 2);
    let my = content.origin.y.0.saturating_add(content.h.0.saturating_sub(mh) / 2);
    let card = rect(mx, my, mw, mh);
    let pad = 22u16;
    let inner_x = card.origin.x.0.saturating_add(pad);
    let inner_w = card.w.0.saturating_sub(pad.saturating_mul(2));
    let title_input = rect(inner_x, card.origin.y.0.saturating_add(68), inner_w, 36);
    let close = rect(
        right(card).saturating_sub(pad).saturating_sub(24),
        card.origin.y.0.saturating_add(14),
        24,
        24,
    );
    let colors_y = card.origin.y.0.saturating_add(132);
    let colors = [
        rect(inner_x, colors_y, 26, 26),
        rect(inner_x.saturating_add(30), colors_y, 26, 26),
        rect(inner_x.saturating_add(60), colors_y, 26, 26),
        rect(inner_x.saturating_add(90), colors_y, 26, 26),
        rect(inner_x.saturating_add(120), colors_y, 26, 26),
        rect(inner_x.saturating_add(150), colors_y, 26, 26),
        rect(inner_x.saturating_add(180), colors_y, 26, 26),
    ];
    let box_y = card.origin.y.0.saturating_add(188);
    let date_box = rect(inner_x, box_y, inner_w, 32);
    let date_prev = rect(date_box.origin.x.0.saturating_add(2), date_box.origin.y.0.saturating_add(2), 28, 28);
    let date_next = rect(right(date_box).saturating_sub(30), date_box.origin.y.0.saturating_add(2), 28, 28);
    let all_day = rect(
        right(card).saturating_sub(pad).saturating_sub(66),
        card.origin.y.0.saturating_add(229),
        66,
        22,
    );
    let start_box = rect(inner_x, card.origin.y.0.saturating_add(270), 180, 32);
    let end_x = inner_x.saturating_add(180 + 16);
    let end_box = rect(end_x, start_box.origin.y.0, inner_w.saturating_sub(196), 32);
    let start_minus = rect(start_box.origin.x.0, start_box.origin.y.0, 26, 32);
    let start_plus = rect(right(start_box).saturating_sub(26), start_box.origin.y.0, 26, 32);
    let end_minus = rect(end_box.origin.x.0, end_box.origin.y.0, 26, 32);
    let end_plus = rect(right(end_box).saturating_sub(26), end_box.origin.y.0, 26, 32);
    let footer_y = card.origin.y.0.saturating_add(322);
    let save = rect(right(card).saturating_sub(pad + 76), footer_y, 76, 30);
    let cancel_w = 72u16.min(save.origin.x.0.saturating_sub(inner_x));
    let cancel = rect(save.origin.x.0.saturating_sub(8 + cancel_w), footer_y, cancel_w, 30);
    let delete = if existing {
        Some(rect(inner_x, footer_y, 72, 30))
    } else {
        None
    };
    ModalLayout {
        card,
        title_input,
        close,
        colors,
        date_box,
        date_prev,
        date_next,
        all_day,
        start_box,
        start_minus,
        start_plus,
        end_box,
        end_minus,
        end_plus,
        delete,
        cancel,
        save,
    }
}

fn mini_area(cal: &Calendar, _content: Rect, layout: &Layout) -> Rect {
    if cal.view() == View::Day {
        if let Some(rp) = layout.right_panel {
            return rect(
                rp.origin.x.0.saturating_add(12),
                rp.origin.y.0.saturating_add(14),
                rp.w.0.saturating_sub(24),
                MINI_H.min(rp.h.0),
            );
        }
    }
    rect(
        layout.sidebar.origin.x.0.saturating_add(12),
        bottom(layout.sidebar).saturating_sub(12 + MINI_H),
        layout.sidebar.w.0.saturating_sub(24),
        MINI_H,
    )
}

fn mini_layout(area: Rect) -> MiniLayout {
    let prev = rect(area.origin.x.0, area.origin.y.0, 22, 22);
    let next = rect(right(area).saturating_sub(22), area.origin.y.0, 22, 22);
    let gy = area.origin.y.0.saturating_add(44);
    let grid = rect(
        area.origin.x.0,
        gy,
        area.w.0,
        bottom(area).saturating_sub(gy),
    );
    MiniLayout {
        area,
        prev,
        next,
        grid,
    }
}

fn mini_cell(mini: &MiniLayout, idx: u16) -> Rect {
    let row = idx / 7;
    let col = idx % 7;
    let r = row_rect(mini.grid, 6, row);
    col_rect(r, 7, col)
}

fn year_card(layout: &Layout, m: u8) -> Rect {
    let cols = 4u16;
    let rows = 3u16;
    let gap = 10u16;
    let cell_w = layout
        .grid
        .w
        .0
        .saturating_sub(gap.saturating_mul(cols - 1))
        / cols;
    let cell_h = layout
        .grid
        .h
        .0
        .saturating_sub(gap.saturating_mul(rows - 1))
        / rows;
    let col = u16::from(m) % cols;
    let row = u16::from(m) / cols;
    rect(
        layout.grid.origin.x.0.saturating_add(col.saturating_mul(cell_w + gap)),
        layout.grid.origin.y.0.saturating_add(row.saturating_mul(cell_h + gap)),
        cell_w,
        cell_h,
    )
}

fn hour_h(grid: Rect) -> u16 {
    (grid.h.0 / DAY_HOURS).max(12)
}

fn week_day_col(layout: &Layout, day: u16) -> Rect {
    let area = rect(
        layout.weekday.origin.x.0.saturating_add(TIME_GUTTER),
        layout.weekday.origin.y.0,
        layout.weekday.w.0.saturating_sub(TIME_GUTTER),
        layout.weekday.h.0,
    );
    col_rect(area, 7, day)
}

fn day_col_area(layout: &Layout) -> Rect {
    layout.timed_cols(TIME_GUTTER)
}

/// 第 `idx` 条日程在时间网格中的矩形（仅处理可见的定时日程）；使用简单双列错位避免重叠完全遮挡。
fn timed_event_rect(cal: &Calendar, idx: usize, date: Date, col: Rect, grid: Rect) -> Option<Rect> {
    let ev = cal.event(idx)?;
    if ev.all_day() || ev.date() != date || !cal.event_visible(idx) {
        return None;
    }
    let hh = hour_h(grid);
    let start = u32::from(ev.start().max(DAY_START_MIN).min(DAY_END_MIN));
    let end = u32::from(ev.end().max(DAY_START_MIN).min(DAY_END_MIN));
    if end <= start {
        return None;
    }
    let top = grid.origin.y.0.saturating_add(
        ((start - u32::from(DAY_START_MIN)) * u32::from(hh) / 60) as u16,
    );
    let bot = grid.origin.y.0.saturating_add(
        ((end - u32::from(DAY_START_MIN)) * u32::from(hh) / 60) as u16,
    )
    .min(bottom(grid));
    let h = bot.saturating_sub(top).max(16);
    // 同一天前面与其重叠的可见定时日程数 → 最多右移 2 档。
    let (evs, n) = cal.events_on(date);
    let mut overlaps = 0u16;
    let mut k = 0usize;
    while k < n {
        let other = evs[k];
        if other == idx {
            break;
        }
        if let Some(o) = cal.event(other) {
            if !o.all_day() && o.start() < ev.end() && ev.start() < o.end() {
                overlaps += 1;
            }
        }
        k += 1;
    }
    let shift = overlaps.min(2) * 6;
    let x = col.origin.x.0.saturating_add(3 + shift);
    let w = col.w.0.saturating_sub(6 + shift).max(18);
    Some(rect(x, top, w, h))
}

fn week_all_day_rect(cal: &Calendar, idx: usize, layout: &Layout) -> Option<Rect> {
    let ev = cal.event(idx)?;
    if !ev.all_day() || !cal.event_visible(idx) {
        return None;
    }
    let ws = week_start(cal.cursor());
    let mut day = 0u16;
    let mut found = false;
    while day < 7 {
        if add_days(ws, i32::from(day)) == ev.date() {
            found = true;
            break;
        }
        day += 1;
    }
    if !found {
        return None;
    }
    let col = week_day_col(layout, day);
    let (evs, n) = cal.events_on(ev.date());
    let mut slot = 0u16;
    let mut k = 0usize;
    while k < n && evs[k] != idx {
        if let Some(o) = cal.event(evs[k]) {
            if o.all_day() {
                slot += 1;
            }
        }
        k += 1;
    }
    let y = layout.allday.origin.y.0.saturating_add(4 + slot.min(1) * 13);
    Some(rect(
        col.origin.x.0.saturating_add(3),
        y.min(bottom(layout.allday).saturating_sub(16)),
        col.w.0.saturating_sub(6).max(16),
        16,
    ))
}

fn day_all_day_rect(cal: &Calendar, idx: usize, layout: &Layout) -> Option<Rect> {
    let ev = cal.event(idx)?;
    if !ev.all_day() || ev.date() != cal.selected() || !cal.event_visible(idx) {
        return None;
    }
    let col = day_col_area(layout);
    let (evs, n) = cal.events_on(ev.date());
    let mut slot = 0u16;
    let mut k = 0usize;
    while k < n && evs[k] != idx {
        if let Some(o) = cal.event(evs[k]) {
            if o.all_day() {
                slot += 1;
            }
        }
        k += 1;
    }
    let y = layout.allday.origin.y.0.saturating_add(4 + slot.min(1) * 13);
    Some(rect(
        col.origin.x.0.saturating_add(3),
        y.min(bottom(layout.allday).saturating_sub(16)),
        col.w.0.saturating_sub(6).max(16),
        16,
    ))
}

struct MonthChips {
    count: usize,
    indices: [usize; 4],
    rects: [Rect; 4],
    more: usize,
    more_rect: Rect,
}

fn month_chips(cal: &Calendar, layout: &Layout, cell: u16) -> MonthChips {
    let cell_r = layout.month_cell(cell);
    let date = month_cell_date(cal.cursor().y, cal.cursor().m, cell);
    let (evs, n) = cal.events_on(date);
    let max_lines = ((cell_r.h.0.saturating_sub(25)) / (CHIP_H + CHIP_GAP)).min(4) as usize;
    let (shown, more) = if max_lines == 0 {
        (0, 0)
    } else if n > max_lines {
        (max_lines - 1, n - (max_lines - 1))
    } else {
        (n, 0)
    };
    let mut indices = [0usize; 4];
    let mut rects = [rect(0, 0, 0, 0); 4];
    let mut i = 0usize;
    while i < shown && i < 4 {
        indices[i] = evs[i];
        rects[i] = rect(
            cell_r.origin.x.0.saturating_add(6),
            cell_r.origin.y.0.saturating_add(26 + (i as u16) * (CHIP_H + CHIP_GAP)),
            cell_r.w.0.saturating_sub(12),
            CHIP_H,
        );
        i += 1;
    }
    let more_y = cell_r.origin.y.0.saturating_add(26 + (shown as u16) * (CHIP_H + CHIP_GAP));
    MonthChips {
        count: shown.min(4),
        indices,
        rects,
        more,
        more_rect: rect(
            cell_r.origin.x.0.saturating_add(9),
            more_y,
            cell_r.w.0.saturating_sub(18),
            14,
        ),
    }
}

fn agenda_item_rect(layout: &Layout, pos: u16) -> Option<Rect> {
    let rp = layout.right_panel?;
    let y = bottom(mini_area_for_panel(rp))
        .saturating_add(66)
        .saturating_add(pos.saturating_mul(50));
    let r = rect(
        rp.origin.x.0.saturating_add(12),
        y,
        rp.w.0.saturating_sub(24),
        44,
    );
    if bottom(r) > bottom(rp) {
        None
    } else {
        Some(r)
    }
}

fn mini_area_for_panel(rp: Rect) -> Rect {
    rect(
        rp.origin.x.0.saturating_add(12),
        rp.origin.y.0.saturating_add(14),
        rp.w.0.saturating_sub(24),
        MINI_H.min(rp.h.0),
    )
}

fn modal_hit(m: &ModalLayout, form_has_delete: bool, x: u16, y: u16) -> Option<(Hit, Rect)> {
    let hit = |h: Hit, r: Rect| -> Option<(Hit, Rect)> {
        if contains(r, x, y) {
            Some((h, r))
        } else {
            None
        }
    };
    if let Some((h, r)) = hit(Hit::ModalClose, m.close) {
        return Some((h, r));
    }
    if let Some((h, r)) = hit(Hit::ModalSave, m.save) {
        return Some((h, r));
    }
    if let Some((h, r)) = hit(Hit::ModalCancel, m.cancel) {
        return Some((h, r));
    }
    if form_has_delete {
        if let Some(d) = m.delete {
            if let Some((h, r)) = hit(Hit::ModalDelete, d) {
                return Some((h, r));
            }
        }
    }
    for (i, c) in m.colors.iter().enumerate() {
        if let Some((h, r)) = hit(Hit::ModalColor(i as u8), *c) {
            return Some((h, r));
        }
    }
    if let Some((h, r)) = hit(Hit::ModalDatePrev, m.date_prev) {
        return Some((h, r));
    }
    if let Some((h, r)) = hit(Hit::ModalDateNext, m.date_next) {
        return Some((h, r));
    }
    if let Some((h, r)) = hit(Hit::ModalStartMinus, m.start_minus) {
        return Some((h, r));
    }
    if let Some((h, r)) = hit(Hit::ModalStartPlus, m.start_plus) {
        return Some((h, r));
    }
    if let Some((h, r)) = hit(Hit::ModalEndMinus, m.end_minus) {
        return Some((h, r));
    }
    if let Some((h, r)) = hit(Hit::ModalEndPlus, m.end_plus) {
        return Some((h, r));
    }
    if let Some((h, r)) = hit(Hit::ModalAllDay, m.all_day) {
        return Some((h, r));
    }
    if let Some((h, r)) = hit(Hit::ModalTitle, m.title_input) {
        return Some((h, r));
    }
    None
}

/// 命中测试：返回最上层可点击控件及用于悬停重绘的矩形。
pub(crate) fn hit_at(cal: &Calendar, content: Rect, x: u16, y: u16) -> Option<(Hit, Rect)> {
    if !contains(content, x, y) {
        return None;
    }
    let layout = Layout::new(cal, content);
    if let Some(m) = &layout.modal {
        let existing = cal.edit().map(|e| e.is_existing()).unwrap_or(false);
        return modal_hit(m, existing, x, y);
    }
    let hit = |h: Hit, r: Rect| -> Option<(Hit, Rect)> {
        if contains(r, x, y) {
            Some((h, r))
        } else {
            None
        }
    };
    // 工具栏
    if let Some((h, r)) = hit(Hit::New, layout.new_btn) {
        return Some((h, r));
    }
    for (i, tab) in layout.view_tabs.iter().enumerate() {
        if let Some((h, r)) = hit(Hit::View(i as u8), *tab) {
            return Some((h, r));
        }
    }
    if let Some(clear) = layout.search_clear {
        if let Some((h, r)) = hit(Hit::SearchClear, clear) {
            return Some((h, r));
        }
    }
    if let Some((h, r)) = hit(Hit::Search, layout.search) {
        return Some((h, r));
    }
    // 标题行导航
    if let Some((h, r)) = hit(Hit::Prev, layout.prev_btn) {
        return Some((h, r));
    }
    if let Some((h, r)) = hit(Hit::Today, layout.today_btn) {
        return Some((h, r));
    }
    if let Some((h, r)) = hit(Hit::Next, layout.next_btn) {
        return Some((h, r));
    }
    // 侧栏日历开关
    let mut c = 0u16;
    while c < CAL_COUNT as u16 {
        let row = rect(
            layout.sidebar.origin.x.0.saturating_add(8),
            layout.sidebar.origin.y.0.saturating_add(12 + c * 32),
            layout.sidebar.w.0.saturating_sub(16),
            30,
        );
        if let Some((h, r)) = hit(Hit::CalToggle(c as u8), row) {
            return Some((h, r));
        }
        c += 1;
    }
    // 迷你月历（日视图在右侧面板，其他视图在侧栏底部）
    let mini = mini_layout(mini_area(cal, content, &layout));
    if let Some((h, r)) = hit(Hit::MiniPrev, mini.prev) {
        return Some((h, r));
    }
    if let Some((h, r)) = hit(Hit::MiniNext, mini.next) {
        return Some((h, r));
    }
    let mut mc = 0u16;
    while mc < 42 {
        if let Some((h, r)) = hit(Hit::MiniDay(mc as u8), mini_cell(&mini, mc)) {
            return Some((h, r));
        }
        mc += 1;
    }

    match cal.view() {
        View::Month => {
            let mut cell = 0u16;
            while cell < 42 {
                let chips = month_chips(cal, &layout, cell);
                let mut k = 0usize;
                while k < chips.count {
                    if let Some((h, r)) = hit(Hit::Event(chips.indices[k]), chips.rects[k]) {
                        return Some((h, r));
                    }
                    k += 1;
                }
                cell += 1;
            }
            let mut cell = 0u16;
            while cell < 42 {
                if let Some((h, r)) = hit(Hit::MonthDay(cell as u8), layout.month_cell(cell)) {
                    return Some((h, r));
                }
                cell += 1;
            }
        }
        View::Week => {
            let ws = week_start(cal.cursor());
            let mut i = 0i32;
            while i < 7 {
                let date = add_days(ws, i);
                let (evs, n) = cal.events_on(date);
                let mut k = n;
                while k > 0 {
                    k -= 1;
                    let idx = evs[k];
                    let r = if cal.event(idx).map(|e| e.all_day()).unwrap_or(false) {
                        week_all_day_rect(cal, idx, &layout)
                    } else {
                        timed_event_rect(
                            cal,
                            idx,
                            date,
                            week_day_col(&layout, i as u16),
                            layout.grid,
                        )
                    };
                    if let Some(r) = r {
                        if let Some((h, rr)) = hit(Hit::Event(idx), r) {
                            return Some((h, rr));
                        }
                    }
                }
                i += 1;
            }
        }
        View::Day => {
            // 右侧面板：迷你月历已在上面处理，下面检查当日议程列表。
            let selected = cal.selected();
            let (evs, n) = cal.events_on(selected);
            let mut k = 0usize;
            while k < n {
                if let Some(r) = agenda_item_rect(&layout, k as u16) {
                    if let Some((h, rr)) = hit(Hit::Event(evs[k]), r) {
                        return Some((h, rr));
                    }
                }
                k += 1;
            }
            // 主时间轴：逆序检查（后画的在上层）。
            let mut k = n;
            let col = day_col_area(&layout);
            while k > 0 {
                k -= 1;
                let idx = evs[k];
                let r = if cal.event(idx).map(|e| e.all_day()).unwrap_or(false) {
                    day_all_day_rect(cal, idx, &layout)
                } else {
                    timed_event_rect(cal, idx, selected, col, layout.grid)
                };
                if let Some(r) = r {
                    if let Some((h, rr)) = hit(Hit::Event(idx), r) {
                        return Some((h, rr));
                    }
                }
            }
        }
        View::Year => {
            let mut m = 0u8;
            while m < 12 {
                if let Some((h, r)) = hit(Hit::YearMonth(m), year_card(&layout, m)) {
                    return Some((h, r));
                }
                m += 1;
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// 文本缓冲辅助（零堆）
// ---------------------------------------------------------------------------

fn push_bytes(out: &mut [u8], len: &mut usize, s: &str) {
    for &b in s.as_bytes() {
        if *len < out.len() {
            out[*len] = b;
            *len += 1;
        }
    }
}

fn buf_str(out: &[u8], len: usize) -> &str {
    core::str::from_utf8(&out[..len.min(out.len())]).unwrap_or("")
}

fn push_u32(out: &mut [u8], len: &mut usize, mut v: u32) {
    let mut tmp = [0u8; 10];
    let mut n = 0usize;
    if v == 0 {
        tmp[0] = b'0';
        n = 1;
    } else {
        while v > 0 && n < 10 {
            tmp[n] = b'0' + (v % 10) as u8;
            v /= 10;
            n += 1;
        }
    }
    while n > 0 {
        n -= 1;
        if *len < out.len() {
            out[*len] = tmp[n];
            *len += 1;
        }
    }
}

fn fmt_month_title<'a>(y: i16, m: u8, out: &'a mut [u8; 32]) -> &'a str {
    let mut len = 0usize;
    push_u32(out, &mut len, u32::from(y.max(0) as u16));
    push_bytes(out, &mut len, "年");
    push_u32(out, &mut len, u32::from(m));
    push_bytes(out, &mut len, "月");
    buf_str(out, len)
}

fn fmt_year_title<'a>(y: i16, out: &'a mut [u8; 32]) -> &'a str {
    let mut len = 0usize;
    push_u32(out, &mut len, u32::from(y.max(0) as u16));
    push_bytes(out, &mut len, "年");
    buf_str(out, len)
}

fn fmt_day_full<'a>(d: Date, out: &'a mut [u8; 32]) -> &'a str {
    let mut len = 0usize;
    push_u32(out, &mut len, u32::from(d.y.max(0) as u16));
    push_bytes(out, &mut len, "年");
    push_u32(out, &mut len, u32::from(d.m));
    push_bytes(out, &mut len, "月");
    push_u32(out, &mut len, u32::from(d.d));
    push_bytes(out, &mut len, "日");
    buf_str(out, len)
}

fn fmt_day_short<'a>(d: Date, out: &'a mut [u8; 24]) -> &'a str {
    let mut len = 0usize;
    push_u32(out, &mut len, u32::from(d.m));
    push_bytes(out, &mut len, "月");
    push_u32(out, &mut len, u32::from(d.d));
    push_bytes(out, &mut len, "日");
    buf_str(out, len)
}

fn fmt_month_short<'a>(m: u8, out: &'a mut [u8; 16]) -> &'a str {
    let mut len = 0usize;
    push_u32(out, &mut len, u32::from(m));
    push_bytes(out, &mut len, "月");
    buf_str(out, len)
}

fn fmt_time_range<'a>(start: u16, end: u16, out: &'a mut [u8; 20]) -> &'a str {
    let mut len = 0usize;
    let mut a = [0u8; 5];
    let mut b = [0u8; 5];
    push_bytes(out, &mut len, fmt_hhmm(start, &mut a));
    push_bytes(out, &mut len, " - ");
    push_bytes(out, &mut len, fmt_hhmm(end, &mut b));
    buf_str(out, len)
}

fn fmt_more<'a>(n: usize, out: &'a mut [u8; 20]) -> &'a str {
    let mut len = 0usize;
    push_bytes(out, &mut len, "+");
    push_u32(out, &mut len, n as u32);
    push_bytes(out, &mut len, " more");
    buf_str(out, len)
}

/// 截断到 `max_w`；溢出时用省略号。`out` 为栈缓冲（最多约 90 字节）。
fn fit_text<'a, D: CalendarDraw + ?Sized>(
    d: &D,
    s: &str,
    max_w: u16,
    scale: u16,
    bold: bool,
    out: &'a mut [u8; 96],
) -> &'a str {
    if s.len() >= out.len() {
        return "";
    }
    if d.text_width(s, scale, bold) <= max_w {
        out[..s.len()].copy_from_slice(s.as_bytes());
        return core::str::from_utf8(&out[..s.len()]).unwrap_or("");
    }
    let ew = d.text_width("…", scale, bold);
    if max_w <= ew {
        return "";
    }
    let mut len = 0usize;
    let mut used = 0u16;
    for ch in s.chars() {
        let mut b = [0u8; 4];
        let piece = ch.encode_utf8(&mut b);
        let w = d.text_width(piece, scale, bold);
        if used.saturating_add(w).saturating_add(ew) > max_w || len + piece.len() + 3 > out.len() {
            break;
        }
        out[len..len + piece.len()].copy_from_slice(piece.as_bytes());
        len += piece.len();
        used = used.saturating_add(w);
    }
    if len == 0 {
        return "";
    }
    let ell = "…".as_bytes();
    out[len..len + ell.len()].copy_from_slice(ell);
    len += ell.len();
    core::str::from_utf8(&out[..len]).unwrap_or("")
}

/// 标题输入框尾部适配：超长时保留尾部字符（模拟水平滚动到光标处）。
fn fit_tail<'a, D: CalendarDraw + ?Sized>(
    d: &D,
    s: &str,
    max_w: u16,
    scale: u16,
    bold: bool,
    out: &'a mut [u8; 96],
) -> &'a str {
    if d.text_width(s, scale, bold) <= max_w {
        if s.len() >= out.len() {
            return "";
        }
        out[..s.len()].copy_from_slice(s.as_bytes());
        return core::str::from_utf8(&out[..s.len()]).unwrap_or("");
    }
    let chars: usize = s.chars().count();
    let mut start = 0usize;
    while start < chars {
        let mut byte_idx = s.len();
        for (n, (i, _)) in s.char_indices().enumerate() {
            if n == start {
                byte_idx = i;
                break;
            }
        }
        let sub = &s[byte_idx..];
        if d.text_width(sub, scale, bold) <= max_w && sub.len() < out.len() {
            out[..sub.len()].copy_from_slice(sub.as_bytes());
            return core::str::from_utf8(&out[..sub.len()]).unwrap_or("");
        }
        start += 1;
    }
    ""
}

// ---------------------------------------------------------------------------
// 绘制
// ---------------------------------------------------------------------------

fn hovered(pointer: (u16, u16), r: Rect, active: bool) -> bool {
    active && contains(r, pointer.0, pointer.1)
}

fn clickable<D: CalendarDraw + ?Sized>(d: &mut D, r: Rect, active: bool) {
    if active {
        d.clickable(r);
    }
}

fn draw_nav_buttons<D: CalendarDraw + ?Sized>(
    d: &mut D,
    layout: &Layout,
    pointer: (u16, u16),
    pal: &Palette,
    active: bool,
) {
    for (r, icon, hit) in [
        (layout.prev_btn, CalendarIcon::ChevronLeft, Hit::Prev),
        (layout.next_btn, CalendarIcon::ChevronRight, Hit::Next),
    ] {
        let hv = hovered(pointer, r, active);
        if hv {
            d.fill_round(r, 7, pal.btn_hover);
        }
        d.icon(
            rect(
                r.origin.x.0.saturating_add((r.w.0.saturating_sub(14)) / 2),
                r.origin.y.0.saturating_add((r.h.0.saturating_sub(14)) / 2),
                14,
                14,
            ),
            icon,
            pal.tx2,
        );
        let _ = hit;
        clickable(d, r, active);
    }
    let t = layout.today_btn;
    let hv = hovered(pointer, t, active);
    d.fill_round(t, 7, if hv { pal.btn_hover } else { pal.bg1 });
    d.stroke_round(t, 7, 1, pal.line);
    d.text(t, "今天", pal.tx, 1, true, TextAlign::Center);
    clickable(d, t, active);
}

fn draw_sidebar<D: CalendarDraw + ?Sized>(
    d: &mut D,
    cal: &Calendar,
    layout: &Layout,
    pointer: (u16, u16),
    pal: &Palette,
    active: bool,
) {
    d.fill(layout.sidebar, pal.bg1);
    d.fill(
        rect(right(layout.sidebar).saturating_sub(1), layout.sidebar.origin.y.0, 1, layout.sidebar.h.0),
        pal.line,
    );
    let mut i = 0u16;
    while i < CAL_COUNT as u16 {
        let row = rect(
            layout.sidebar.origin.x.0.saturating_add(8),
            layout.sidebar.origin.y.0.saturating_add(12 + i * 32),
            layout.sidebar.w.0.saturating_sub(16),
            30,
        );
        if hovered(pointer, row, active) {
            d.fill_round(row, 8, pal.btn_hover);
        }
        let box_r = rect(
            row.origin.x.0.saturating_add(8),
            row.origin.y.0.saturating_add(7),
            16,
            16,
        );
        let on = cal.enabled(i as u8);
        let col = cal_color(i as u8);
        if on {
            d.fill_round(box_r, 4, col);
            d.icon(
                rect(box_r.origin.x.0 + 2, box_r.origin.y.0 + 2, 12, 12),
                CalendarIcon::Check,
                0xFFFF_FFFF,
            );
        } else {
            d.stroke_round(box_r, 4, 1, col);
        }
        d.text(
            rect(
                box_r.origin.x.0.saturating_add(24),
                row.origin.y.0,
                row.w.0.saturating_sub(60),
                row.h.0,
            ),
            CAL_NAMES[usize::from(i)],
            if on { pal.tx } else { pal.tx3 },
            1,
            false,
            TextAlign::Left,
        );
        clickable(d, row, active);
        i += 1;
    }
    if cal.view() != View::Day {
        draw_mini(d, cal, layout, pointer, pal, active, false);
    }
}

fn draw_mini<D: CalendarDraw + ?Sized>(
    d: &mut D,
    cal: &Calendar,
    layout: &Layout,
    pointer: (u16, u16),
    pal: &Palette,
    active: bool,
    right_panel: bool,
) {
    let area = if right_panel {
        match layout.right_panel {
            Some(rp) => mini_area_for_panel(rp),
            None => return,
        }
    } else {
        rect(
            layout.sidebar.origin.x.0.saturating_add(12),
            bottom(layout.sidebar).saturating_sub(12 + MINI_H),
            layout.sidebar.w.0.saturating_sub(24),
            MINI_H,
        )
    };
    let mini = mini_layout(area);
    for (r, icon, is_prev) in [
        (mini.prev, CalendarIcon::ChevronLeft, true),
        (mini.next, CalendarIcon::ChevronRight, false),
    ] {
        if hovered(pointer, r, active) {
            d.fill_round(r, 6, pal.btn_hover);
        }
        d.icon(
            rect(r.origin.x.0 + 5, r.origin.y.0 + 5, 12, 12),
            icon,
            pal.tx2,
        );
        clickable(d, r, active);
        let _ = is_prev;
    }
    let mut b = [0u8; 32];
    let title = fmt_month_title(cal.cursor().y, cal.cursor().m, &mut b);
    d.text(
        rect(
            mini.prev.origin.x.0.saturating_add(22),
            area.origin.y.0,
            area.w.0.saturating_sub(44),
            22,
        ),
        title,
        pal.tx,
        1,
        true,
        TextAlign::Center,
    );
    let wd = ["一", "二", "三", "四", "五", "六", "日"];
    let mut c = 0u16;
    while c < 7 {
        let cr = col_rect(
            rect(area.origin.x.0, area.origin.y.0.saturating_add(26), area.w.0, 16),
            7,
            c,
        );
        d.text(cr, wd[usize::from(c)], pal.tx3, 1, false, TextAlign::Center);
        c += 1;
    }
    let mut idx = 0u16;
    while idx < 42 {
        let cell = mini_cell(&mini, idx);
        let date = month_cell_date(cal.cursor().y, cal.cursor().m, idx);
        let today = date == cal.today();
        let selected = date == cal.selected();
        if today {
            d.fill_round(
                rect(
                    cell.origin.x.0.saturating_add(cell.w.0 / 2).saturating_sub(9),
                    cell.origin.y.0.saturating_add((cell.h.0.saturating_sub(18)) / 2),
                    18,
                    18,
                ),
                9,
                pal.accent,
            );
        }
        let mut nb = [0u8; 8];
        let ns = {
            let mut l = 0usize;
            push_u32(&mut nb, &mut l, u32::from(date.d));
            buf_str(&nb, l)
        };
        let color = if today {
            pal.on_accent
        } else if selected {
            pal.accent_ink
        } else if date.m != cal.cursor().m || date.y != cal.cursor().y {
            pal.tx3
        } else {
            pal.tx
        };
        d.text(cell, ns, color, 1, today || selected, TextAlign::Center);
        clickable(d, cell, active);
        idx += 1;
    }
}

fn draw_toolbar<D: CalendarDraw + ?Sized>(
    d: &mut D,
    cal: &Calendar,
    layout: &Layout,
    pointer: (u16, u16),
    pal: &Palette,
    active: bool,
) {
    let nb = layout.new_btn;
    let hv = hovered(pointer, nb, active);
    d.fill_round(nb, 8, if hv { pal.btn_hover } else { pal.bg1 });
    d.stroke_round(nb, 8, 1, pal.line);
    d.icon(
        rect(nb.origin.x.0 + 7, nb.origin.y.0 + 7, 14, 14),
        CalendarIcon::Plus,
        pal.tx,
    );
    clickable(d, nb, active);

    let tabs_bg = rect(
        layout.view_tabs[0].origin.x.0,
        layout.view_tabs[0].origin.y.0,
        VIEW_TABS_W,
        VIEW_TAB_H,
    );
    d.fill_round(tabs_bg, 8, pal.bg1);
    d.stroke_round(tabs_bg, 8, 1, pal.line);
    let active_view = cal.view().index();
    let mut i = 0usize;
    while i < 4 {
        let t = layout.view_tabs[i];
        let on = i == active_view;
        if on {
            d.fill_round(inset(t, 2, 2), 6, pal.bg3);
        } else if hovered(pointer, t, active) {
            d.fill_round(inset(t, 2, 2), 6, pal.btn_hover);
        }
        d.text(
            t,
            VIEW_NAMES[i],
            if on { pal.tx } else { pal.tx2 },
            1,
            on,
            TextAlign::Center,
        );
        clickable(d, t, active);
        i += 1;
    }

    let s = layout.search;
    let focus = cal.search_focus() && active;
    d.fill_round(s, 8, pal.bg1);
    d.stroke_round(s, 8, 1, if focus { pal.accent_ink } else { pal.line });
    d.icon(
        rect(s.origin.x.0 + 9, s.origin.y.0 + 7, 14, 14),
        CalendarIcon::Search,
        pal.tx3,
    );
    let text_area = rect(
        s.origin.x.0.saturating_add(29),
        s.origin.y.0,
        s.w.0.saturating_sub(55),
        s.h.0,
    );
    let q = cal.query();
    let mut fade_buf = [0u8; 96];
    if q.is_empty() {
        d.text(text_area, "搜索日程", pal.tx3, 1, false, TextAlign::Left);
    } else {
        let fit = fit_text(d, q, text_area.w.0, 1, false, &mut fade_buf);
        d.text(text_area, fit, pal.tx, 1, false, TextAlign::Left);
    }
    if focus {
        let shown = if q.is_empty() { "" } else { q };
        let qw = d.text_width(shown, 1, false).min(text_area.w.0.saturating_sub(1));
        let cx = text_area.origin.x.0.saturating_add(qw.saturating_add(1));
        d.fill(
            rect(cx, s.origin.y.0.saturating_add(9), 1, 10),
            pal.accent_ink,
        );
    }
    if let Some(clr) = layout.search_clear {
        if hovered(pointer, clr, active) {
            d.fill_round(clr, 6, pal.btn_hover);
        }
        d.icon(
            rect(clr.origin.x.0 + 5, clr.origin.y.0 + 5, 10, 10),
            CalendarIcon::Close,
            pal.tx3,
        );
        clickable(d, clr, active);
    }
    clickable(d, s, active);
}

fn draw_month_grid_lines<D: CalendarDraw + ?Sized>(d: &mut D, layout: &Layout, pal: &Palette) {
    let mut i = 1u16;
    while i < 7 {
        let x = layout.grid.origin.x.0.saturating_add(
            (u32::from(layout.grid.w.0) * u32::from(i) / 7) as u16,
        );
        d.fill(
            rect(x, layout.grid.origin.y.0, 1, layout.grid.h.0),
            pal.line,
        );
        i += 1;
    }
    let mut r = 1u16;
    while r < 6 {
        let y = layout.grid.origin.y.0.saturating_add(
            (u32::from(layout.grid.h.0) * u32::from(r) / 6) as u16,
        );
        d.fill(
            rect(layout.grid.origin.x.0, y, layout.grid.w.0, 1),
            pal.line,
        );
        r += 1;
    }
}

fn draw_month<D: CalendarDraw + ?Sized>(
    d: &mut D,
    cal: &Calendar,
    layout: &Layout,
    pointer: (u16, u16),
    pal: &Palette,
    active: bool,
) {
    // 标题
    let mut tb = [0u8; 32];
    let title = fmt_month_title(cal.cursor().y, cal.cursor().m, &mut tb);
    d.text(
        rect(
            layout.header.origin.x.0.saturating_add(18),
            layout.header.origin.y.0,
            layout.header.w.0.saturating_sub(150),
            layout.header.h.0,
        ),
        title,
        pal.tx,
        2,
        true,
        TextAlign::Left,
    );
    draw_nav_buttons(d, layout, pointer, pal, active);

    // 星期行
    let mut c = 0u16;
    while c < 7 {
        let cr = col_rect(layout.weekday, 7, c);
        d.text(
            cr,
            WEEKDAY_NAMES[usize::from(c)],
            pal.tx3,
            1,
            false,
            TextAlign::Center,
        );
        c += 1;
    }

    // 选中格底色
    let mut cell = 0u16;
    while cell < 42 {
        let r = layout.month_cell(cell);
        let date = month_cell_date(cal.cursor().y, cal.cursor().m, cell);
        if date == cal.selected() {
            d.fill_round(inset(r, 1, 1), 6, pal.accent_soft);
        }
        cell += 1;
    }
    draw_month_grid_lines(d, layout, pal);

    // 每格内容
    cell = 0;
    while cell < 42 {
        let r = layout.month_cell(cell);
        let date = month_cell_date(cal.cursor().y, cal.cursor().m, cell);
        let in_month = date.m == cal.cursor().m && date.y == cal.cursor().y;
        let today = date == cal.today();
        let sel = date == cal.selected();
        // 日号（右侧）
        let mut nb = [0u8; 8];
        let ns = {
            let mut l = 0usize;
            push_u32(&mut nb, &mut l, u32::from(date.d));
            buf_str(&nb, l)
        };
        if today {
            let cr = rect(
                right(r).saturating_sub(32),
                r.origin.y.0.saturating_add(6),
                22,
                22,
            );
            d.fill_round(cr, 11, pal.accent);
            d.text(cr, ns, pal.on_accent, 1, true, TextAlign::Center);
        } else {
            d.text(
                rect(
                    right(r).saturating_sub(48),
                    r.origin.y.0.saturating_add(8),
                    38,
                    18,
                ),
                ns,
                if in_month {
                    if sel { pal.accent_ink } else { pal.tx }
                } else {
                    pal.tx3
                },
                1,
                sel,
                TextAlign::Right,
            );
        }
        // 农历/节气/节日小字（左侧）
        if in_month && r.w.0 > 84 {
            let mut lb = [0u8; 24];
            let lunar_s = lunar::label(i32::from(date.y), i32::from(date.m), i32::from(date.d), &mut lb);
            if !lunar_s.is_empty() {
                let mut fb = [0u8; 96];
                let fit = fit_text(d, lunar_s, r.w.0.saturating_sub(64), 1, false, &mut fb);
                d.text(
                    rect(
                        r.origin.x.0.saturating_add(8),
                        r.origin.y.0.saturating_add(8),
                        r.w.0.saturating_sub(64),
                        16,
                    ),
                    fit,
                    pal.tx3,
                    1,
                    false,
                    TextAlign::Left,
                );
            }
        }
        // 日程条
        let chips = month_chips(cal, layout, cell);
        let mut k = 0usize;
        while k < chips.count {
            let idx = chips.indices[k];
            let cr = chips.rects[k];
            let Some(ev) = cal.event(idx) else {
                k += 1;
                continue;
            };
            let hv = hovered(pointer, cr, active);
            d.fill_round(
                cr,
                4,
                cal_soft(ev.cal(), if hv { 0x4A } else { 0x30 }),
            );
            d.fill(
                rect(cr.origin.x.0, cr.origin.y.0.saturating_add(2), 2, cr.h.0.saturating_sub(4)),
                cal_color(ev.cal()),
            );
            let show_time = cr.w.0 >= 128 && !ev.all_day();
            let title_w = if show_time {
                cr.w.0.saturating_sub(52)
            } else {
                cr.w.0.saturating_sub(12)
            };
            let mut fb = [0u8; 96];
            let fit = fit_text(d, ev.title(), title_w, 1, false, &mut fb);
            d.text(
                rect(
                    cr.origin.x.0.saturating_add(7),
                    cr.origin.y.0,
                    title_w,
                    cr.h.0,
                ),
                fit,
                cal_ink(ev.cal()),
                1,
                false,
                TextAlign::Left,
            );
            if show_time {
                let mut hb = [0u8; 5];
                let ts = fmt_hhmm(ev.start(), &mut hb);
                d.text(
                    rect(
                        right(cr).saturating_sub(42),
                        cr.origin.y.0,
                        38,
                        cr.h.0,
                    ),
                    ts,
                    pal.tx2,
                    1,
                    false,
                    TextAlign::Right,
                );
            }
            clickable(d, cr, active);
            k += 1;
        }
        if chips.more > 0 {
            let mut mb = [0u8; 20];
            let more = fmt_more(chips.more, &mut mb);
            d.text(chips.more_rect, more, pal.tx3, 1, false, TextAlign::Left);
        }
        clickable(d, r, active);
        cell += 1;
    }
}

fn draw_hour_grid<D: CalendarDraw + ?Sized>(
    d: &mut D,
    layout: &Layout,
    pal: &Palette,
) {
    let cols = layout.timed_cols(TIME_GUTTER);
    let hh = hour_h(layout.grid);
    let rows = DAY_HOURS;
    let mut h = 0u16;
    while h <= rows {
        let y = layout
            .grid
            .origin
            .y
            .0
            .saturating_add(h.saturating_mul(hh));
        if h < rows {
            d.fill(rect(cols.origin.x.0, y, cols.w.0, 1), pal.line);
            let mins = DAY_START_MIN + h * 60;
            let mut tb = [0u8; 5];
            let ts = fmt_hhmm(mins, &mut tb);
            d.text(
                rect(
                    layout.grid.origin.x.0.saturating_add(2),
                    y.saturating_sub(8).max(layout.grid.origin.y.0),
                    TIME_GUTTER.saturating_sub(8),
                    16,
                ),
                ts,
                pal.tx3,
                1,
                false,
                TextAlign::Right,
            );
        }
        h += 1;
    }
    // 列分隔线
    let cols_n = if layout.center.w.0 == layout.grid.w.0 && layout.weekday.w.0 > 0 && layout.weekday.h.0 == WEEK_DAY_H {
        7
    } else {
        1
    };
    let mut c = 1u16;
    while c < cols_n {
        let x = cols.origin.x.0.saturating_add(
            (u32::from(cols.w.0) * u32::from(c) / u32::from(cols_n)) as u16,
        );
        d.fill(rect(x, layout.grid.origin.y.0, 1, layout.grid.h.0), pal.line);
        c += 1;
    }
}

fn draw_event_block<D: CalendarDraw + ?Sized>(
    d: &mut D,
    ev: &Event,
    r: Rect,
    pointer: (u16, u16),
    pal: &Palette,
    active: bool,
    spacious: bool,
) {
    if r.h.0 == 0 || r.w.0 == 0 {
        return;
    }
    let hv = hovered(pointer, r, active);
    d.fill_round(
        r,
        6,
        cal_soft(ev.cal(), if hv { 0x52 } else { 0x3A }),
    );
    let radius = 6u16.min(r.h.0 / 2);
    d.fill_round(
        rect(r.origin.x.0, r.origin.y.0, 3, r.h.0),
        radius,
        cal_color(ev.cal()),
    );
    let text_x = r.origin.x.0.saturating_add(8);
    let text_w = r.w.0.saturating_sub(14);
    let mut fb = [0u8; 96];
    let fit = fit_text(d, ev.title(), text_w, 1, true, &mut fb);
    d.text(
        rect(text_x, r.origin.y.0.saturating_add(2), text_w, 16),
        fit,
        cal_ink(ev.cal()),
        1,
        true,
        TextAlign::Left,
    );
    if r.h.0 >= 30 {
        let mut tb = [0u8; 20];
        let ts = if ev.all_day() {
            "全天"
        } else {
            fmt_time_range(ev.start(), ev.end(), &mut tb)
        };
        let tw = d.text_width(ts, 1, false);
        if tw <= text_w {
            d.text(
                rect(text_x, r.origin.y.0.saturating_add(17), text_w, 16),
                ts,
                pal.tx2,
                1,
                false,
                TextAlign::Left,
            );
        }
    }
    let _ = spacious;
}

fn draw_week<D: CalendarDraw + ?Sized>(
    d: &mut D,
    cal: &Calendar,
    layout: &Layout,
    pointer: (u16, u16),
    pal: &Palette,
    active: bool,
) {
    let mut tb = [0u8; 32];
    let title = fmt_month_title(cal.cursor().y, cal.cursor().m, &mut tb);
    d.text(
        rect(
            layout.header.origin.x.0.saturating_add(18),
            layout.header.origin.y.0,
            layout.header.w.0.saturating_sub(150),
            layout.header.h.0,
        ),
        title,
        pal.tx,
        2,
        true,
        TextAlign::Left,
    );
    draw_nav_buttons(d, layout, pointer, pal, active);

    let ws = week_start(cal.cursor());
    // 选中列浅色底
    let mut i = 0u16;
    while i < 7 {
        let date = add_days(ws, i32::from(i));
        if date == cal.selected() {
            let col = rect(
                week_day_col(layout, i).origin.x.0,
                layout.weekday.origin.y.0.saturating_add(24),
                week_day_col(layout, i).w.0,
                bottom(layout.grid).saturating_sub(layout.weekday.origin.y.0 + 24),
            );
            d.fill(col, pal.accent_soft);
        }
        i += 1;
    }
    // 星期/日期行
    i = 0;
    while i < 7 {
        let col = week_day_col(layout, i);
        let date = add_days(ws, i32::from(i));
        let mut pb = [0u8; 24];
        let text = {
            let mut l = 0usize;
            push_bytes(&mut pb, &mut l, WEEKDAY_NAMES[usize::from(i)]);
            push_bytes(&mut pb, &mut l, " ");
            push_u32(&mut pb, &mut l, u32::from(date.d));
            buf_str(&pb, l)
        };
        let today = date == cal.today();
        let sel = date == cal.selected();
        if today || sel {
            let pill = rect(
                col.origin.x.0.saturating_add(col.w.0.saturating_sub(66) / 2),
                layout.weekday.origin.y.0.saturating_add((layout.weekday.h.0.saturating_sub(22)) / 2),
                66,
                22,
            );
            d.fill_round(
                pill,
                11,
                if today { pal.accent } else { pal.accent_soft },
            );
            d.text(
                pill,
                text,
                if today { pal.on_accent } else { pal.accent_ink },
                1,
                true,
                TextAlign::Center,
            );
        } else {
            d.text(col, text, pal.tx2, 1, false, TextAlign::Center);
        }
        i += 1;
    }
    // 全天栏
    d.fill(layout.allday, pal.bg2);
    d.text(
        rect(
            layout.allday.origin.x.0.saturating_add(4),
            layout.allday.origin.y.0,
            TIME_GUTTER.saturating_sub(10),
            layout.allday.h.0,
        ),
        "全天",
        pal.tx3,
        1,
        false,
        TextAlign::Right,
    );
    d.fill(
        rect(
            layout.allday.origin.x.0,
            bottom(layout.allday).saturating_sub(1),
            layout.allday.w.0,
            1,
        ),
        pal.line,
    );
    // 时间网格
    draw_hour_grid(d, layout, pal);
    // 全天事件
    let mut idx = 0usize;
    while idx < cal.len() {
        if let Some(r) = week_all_day_rect(cal, idx, layout) {
            if let Some(ev) = cal.event(idx) {
                draw_event_block(d, ev, r, pointer, pal, active, false);
                clickable(d, r, active);
            }
        }
        idx += 1;
    }
    // 定时事件
    i = 0;
    while i < 7 {
        let date = add_days(ws, i32::from(i));
        let col = week_day_col(layout, i);
        let (evs, n) = cal.events_on(date);
        let mut k = 0usize;
        while k < n {
            let idx = evs[k];
            if let Some(r) = timed_event_rect(cal, idx, date, col, layout.grid) {
                if let Some(ev) = cal.event(idx) {
                    draw_event_block(d, ev, r, pointer, pal, active, false);
                    clickable(d, r, active);
                }
            }
            k += 1;
        }
        i += 1;
    }
}

fn draw_day<D: CalendarDraw + ?Sized>(
    d: &mut D,
    cal: &Calendar,
    layout: &Layout,
    pointer: (u16, u16),
    pal: &Palette,
    active: bool,
) {
    let sel = cal.selected();
    let mut tb = [0u8; 32];
    let title = fmt_day_full(sel, &mut tb);
    d.text(
        rect(
            layout.header.origin.x.0.saturating_add(18),
            layout.header.origin.y.0.saturating_add(3),
            layout.header.w.0.saturating_sub(150),
            32,
        ),
        title,
        pal.tx,
        2,
        true,
        TextAlign::Left,
    );
    let mut sb = [0u8; 24];
    let mut sub = [0u8; 96];
    let mut sl = 0usize;
    let wd = WEEKDAY_NAMES[usize::from(weekday_mon0(sel))];
    push_bytes(&mut sub, &mut sl, wd);
    push_bytes(&mut sub, &mut sl, " · 农历");
    push_bytes(&mut sub, &mut sl, lunar::detail(i32::from(sel.y), i32::from(sel.m), i32::from(sel.d), &mut sb));
    if sel == cal.today() {
        push_bytes(&mut sub, &mut sl, " · 今天");
    }
    let sub_s = buf_str(&sub, sl);
    d.text(
        rect(
            layout.header.origin.x.0.saturating_add(18),
            layout.header.origin.y.0.saturating_add(33),
            layout.header.w.0.saturating_sub(150),
            18,
        ),
        sub_s,
        pal.tx3,
        1,
        false,
        TextAlign::Left,
    );
    draw_nav_buttons(d, layout, pointer, pal, active);

    // 全天栏
    d.fill(layout.allday, pal.bg2);
    d.text(
        rect(
            layout.allday.origin.x.0.saturating_add(4),
            layout.allday.origin.y.0,
            TIME_GUTTER.saturating_sub(10),
            layout.allday.h.0,
        ),
        "全天",
        pal.tx3,
        1,
        false,
        TextAlign::Right,
    );
    d.fill(
        rect(
            layout.allday.origin.x.0,
            bottom(layout.allday).saturating_sub(1),
            layout.allday.w.0,
            1,
        ),
        pal.line,
    );
    // 时间网格
    draw_hour_grid(d, layout, pal);

    let (evs, n) = cal.events_on(sel);
    let mut k = 0usize;
    while k < n {
        let idx = evs[k];
        if let Some(ev) = cal.event(idx) {
            if ev.all_day() {
                if let Some(r) = day_all_day_rect(cal, idx, layout) {
                    draw_event_block(d, ev, r, pointer, pal, active, true);
                    clickable(d, r, active);
                }
            } else if let Some(r) = timed_event_rect(cal, idx, sel, day_col_area(layout), layout.grid) {
                draw_event_block(d, ev, r, pointer, pal, active, true);
                // 宽版额外显示所属日历名
                if r.w.0 > 180 && r.h.0 >= 50 {
                    let mut cb = [0u8; 96];
                    let cname = fit_text(d, CAL_NAMES[usize::from(ev.cal())], r.w.0.saturating_sub(18), 1, false, &mut cb);
                    d.text(
                        rect(r.origin.x.0 + 8, r.origin.y.0 + 33, r.w.0.saturating_sub(16), 16),
                        cname,
                        pal.tx3,
                        1,
                        false,
                        TextAlign::Left,
                    );
                }
                clickable(d, r, active);
            }
        }
        k += 1;
    }

    // 右侧面板
    if let Some(rp) = layout.right_panel {
        d.fill(rp, pal.bg1);
        d.fill(rect(rp.origin.x.0, rp.origin.y.0, 1, rp.h.0), pal.line);
        draw_mini(d, cal, layout, pointer, pal, active, true);
        let mini = mini_area_for_panel(rp);
        let dy = bottom(mini).saturating_add(10);
        d.fill(rect(rp.origin.x.0, dy, rp.w.0, 1), pal.line);
        let heading_y = dy.saturating_add(12);
        let mut hb = [0u8; 24];
        let mut hs = [0u8; 64];
        let mut hl = 0usize;
        push_bytes(&mut hs, &mut hl, fmt_day_short(sel, &mut hb));
        push_bytes(&mut hs, &mut hl, " ");
        push_bytes(&mut hs, &mut hl, wd);
        d.text(
            rect(rp.origin.x.0.saturating_add(16), heading_y, rp.w.0.saturating_sub(32), 20),
            buf_str(&hs, hl),
            pal.tx,
            1,
            true,
            TextAlign::Left,
        );
        let mut lb = [0u8; 24];
        let mut ls = [0u8; 48];
        let mut ll = 0usize;
        push_bytes(&mut ls, &mut ll, "农历");
        push_bytes(&mut ls, &mut ll, lunar::detail(i32::from(sel.y), i32::from(sel.m), i32::from(sel.d), &mut lb));
        d.text(
            rect(rp.origin.x.0.saturating_add(16), heading_y.saturating_add(20), rp.w.0.saturating_sub(32), 16),
            buf_str(&ls, ll),
            pal.tx3,
            1,
            false,
            TextAlign::Left,
        );
        if n == 0 {
            d.text(
                rect(rp.origin.x.0.saturating_add(16), heading_y.saturating_add(52), rp.w.0.saturating_sub(32), 18),
                "这一天没有日程",
                pal.tx3,
                1,
                false,
                TextAlign::Left,
            );
            d.text(
                rect(rp.origin.x.0.saturating_add(16), heading_y.saturating_add(72), rp.w.0.saturating_sub(32), 16),
                "点击 + 新建日程",
                pal.tx3,
                1,
                false,
                TextAlign::Left,
            );
        } else {
            let mut pos = 0u16;
            while pos < n as u16 {
                if let Some(r) = agenda_item_rect(layout, pos) {
                    let idx = evs[usize::from(pos)];
                    if let Some(ev) = cal.event(idx) {
                        let hv = hovered(pointer, r, active);
                        d.fill_round(r, 8, if hv { pal.btn_hover } else { pal.bg2 });
                        d.stroke_round(r, 8, 1, pal.line);
                        d.fill_round(
                            rect(r.origin.x.0, r.origin.y.0 + 4, 3, r.h.0.saturating_sub(8)),
                            1,
                            cal_color(ev.cal()),
                        );
                        let mut fb = [0u8; 96];
                        let fit = fit_text(d, ev.title(), r.w.0.saturating_sub(22), 1, true, &mut fb);
                        d.text(
                            rect(r.origin.x.0 + 11, r.origin.y.0 + 4, r.w.0.saturating_sub(18), 16),
                            fit,
                            cal_ink(ev.cal()),
                            1,
                            true,
                            TextAlign::Left,
                        );
                        let mut line = [0u8; 64];
                        let mut ll2 = 0usize;
                        if ev.all_day() {
                            push_bytes(&mut line, &mut ll2, "全天");
                        } else {
                            let mut tr = [0u8; 20];
                            push_bytes(&mut line, &mut ll2, fmt_time_range(ev.start(), ev.end(), &mut tr));
                        }
                        push_bytes(&mut line, &mut ll2, " · ");
                        push_bytes(&mut line, &mut ll2, CAL_NAMES[usize::from(ev.cal())]);
                        let mut tf = [0u8; 96];
                        let line_s = fit_text(d, buf_str(&line, ll2), r.w.0.saturating_sub(20), 1, false, &mut tf);
                        d.text(
                            rect(r.origin.x.0 + 11, r.origin.y.0 + 22, r.w.0.saturating_sub(18), 16),
                            line_s,
                            pal.tx3,
                            1,
                            false,
                            TextAlign::Left,
                        );
                        clickable(d, r, active);
                    }
                }
                pos += 1;
            }
        }
    }
}

fn draw_year<D: CalendarDraw + ?Sized>(
    d: &mut D,
    cal: &Calendar,
    layout: &Layout,
    pointer: (u16, u16),
    pal: &Palette,
    active: bool,
) {
    let mut tb = [0u8; 32];
    let title = fmt_year_title(cal.cursor().y, &mut tb);
    d.text(
        rect(
            layout.header.origin.x.0.saturating_add(18),
            layout.header.origin.y.0,
            layout.header.w.0.saturating_sub(150),
            layout.header.h.0,
        ),
        title,
        pal.tx,
        2,
        true,
        TextAlign::Left,
    );
    draw_nav_buttons(d, layout, pointer, pal, active);
    let y = cal.cursor().y;
    let wd = ["一", "二", "三", "四", "五", "六", "日"];
    let mut m = 0u8;
    while m < 12 {
        let card = year_card(layout, m);
        if card.w.0 < 30 || card.h.0 < 40 {
            m += 1;
            continue;
        }
        let hv = hovered(pointer, card, active);
        d.fill_round(card, 10, if hv { pal.btn_hover } else { pal.bg1 });
        d.stroke_round(card, 10, 1, pal.line);
        let mut mb = [0u8; 16];
        let mt = fmt_month_short(m + 1, &mut mb);
        d.text(
            rect(card.origin.x.0 + 10, card.origin.y.0 + 7, card.w.0.saturating_sub(20), 18),
            mt,
            pal.tx,
            1,
            true,
            TextAlign::Left,
        );
        let pad = 8u16;
        let inner_x = card.origin.x.0.saturating_add(pad);
        let inner_w = card.w.0.saturating_sub(pad * 2);
        let wd_y = card.origin.y.0.saturating_add(26);
        let mut c = 0u16;
        while c < 7 {
            let cr = col_rect(rect(inner_x, wd_y, inner_w, 14), 7, c);
            d.text(cr, wd[usize::from(c)], pal.tx3, 1, false, TextAlign::Center);
            c += 1;
        }
        let gy = wd_y.saturating_add(16);
        let gh = bottom(card).saturating_sub(6).saturating_sub(gy);
        if gh < 20 {
            clickable(d, card, active);
            m += 1;
            continue;
        }
        let grid = rect(inner_x, gy, inner_w, gh);
        let mut idx = 0u16;
        while idx < 42 {
            let row = idx / 7;
            let col = idx % 7;
            let rr = col_rect(row_rect(grid, 6, row), 7, col);
            let date = month_cell_date(y, m + 1, idx);
            if date.m == m + 1 && date.y == y {
                let today = date == cal.today();
                let has_ev = cal.visible_count_on(date) > 0;
                let mut nb = [0u8; 8];
                let ns = {
                    let mut l = 0usize;
                    push_u32(&mut nb, &mut l, u32::from(date.d));
                    buf_str(&nb, l)
                };
                if today {
                    let cr = rect(
                        rr.origin.x.0.saturating_add(rr.w.0 / 2).saturating_sub(8),
                        rr.origin.y.0.saturating_add((rr.h.0.saturating_sub(16)) / 2),
                        16,
                        16,
                    );
                    d.fill_round(cr, 8, pal.accent);
                    d.text(rr, ns, pal.on_accent, 1, true, TextAlign::Center);
                } else {
                    d.text(
                        rr,
                        ns,
                        if has_ev { pal.tx } else { pal.tx2 },
                        1,
                        false,
                        TextAlign::Center,
                    );
                    if has_ev && rr.w.0 >= 20 {
                        let dot = rect(
                            rr.origin.x.0.saturating_add(rr.w.0 / 2).saturating_add(8),
                            rr.origin.y.0.saturating_add(rr.h.0 / 2),
                            3,
                            3,
                        );
                        d.fill_round(dot, 1, pal.accent_ink);
                    }
                }
            }
            idx += 1;
        }
        clickable(d, card, active);
        m += 1;
    }
}

fn draw_modal<D: CalendarDraw + ?Sized>(
    d: &mut D,
    cal: &Calendar,
    layout: &Layout,
    pointer: (u16, u16),
    pal: &Palette,
) {
    let Some(m) = &layout.modal else {
        return;
    };
    let Some(form) = cal.edit() else {
        return;
    };
    // 半透明遮罩 + 柔和阴影
    d.fill(layout.content, 0x9900_0000);
    d.fill_round(
        rect(
            m.card.origin.x.0.saturating_sub(2),
            m.card.origin.y.0.saturating_add(4),
            m.card.w.0.saturating_add(4),
            m.card.h.0,
        ),
        14,
        0x4400_0000,
    );
    d.fill_round(m.card, 12, pal.pop);
    d.stroke_round(m.card, 12, 1, pal.pop_edge);
    // 标题栏
    d.text(
        rect(
            m.card.origin.x.0.saturating_add(22),
            m.card.origin.y.0.saturating_add(16),
            m.card.w.0.saturating_sub(80),
            24,
        ),
        if form.is_existing() { "编辑日程" } else { "新建日程" },
        pal.tx,
        1,
        true,
        TextAlign::Left,
    );
    if contains(m.close, pointer.0, pointer.1) {
        d.fill_round(m.close, 6, pal.btn_hover);
    }
    d.icon(
        rect(m.close.origin.x.0 + 5, m.close.origin.y.0 + 5, 14, 14),
        CalendarIcon::Close,
        pal.tx2,
    );
    d.clickable(m.close);

    // 标题输入
    d.text(
        rect(m.title_input.origin.x.0, m.card.origin.y.0.saturating_add(50), 120, 16),
        "标题",
        pal.tx3,
        1,
        false,
        TextAlign::Left,
    );
    d.fill_round(m.title_input, 8, pal.bg2);
    d.stroke_round(m.title_input, 8, 1, pal.accent_ink);
    let inner = inset(m.title_input, 10, 0);
    let mut fb = [0u8; 96];
    if form.title_placeholder() {
        d.text(inner, "添加标题", pal.tx3, 1, false, TextAlign::Left);
    } else {
        let shown = fit_tail(d, form.title(), inner.w.0.saturating_sub(2), 1, false, &mut fb);
        d.text(inner, shown, pal.tx, 1, false, TextAlign::Left);
    }
    let tw = d.text_width(form.title(), 1, false).min(inner.w.0.saturating_sub(1));
    d.fill(
        rect(inner.origin.x.0 + tw + 1, m.title_input.origin.y.0 + 11, 1, 14),
        pal.accent_ink,
    );
    d.clickable(m.title_input);

    // 日历颜色
    d.text(
        rect(m.title_input.origin.x.0, m.card.origin.y.0.saturating_add(114), 120, 16),
        "日历",
        pal.tx3,
        1,
        false,
        TextAlign::Left,
    );
    let mut ci = 0usize;
    while ci < CAL_COUNT {
        let r = m.colors[ci];
        let dot = rect(r.origin.x.0 + 2, r.origin.y.0 + 2, 22, 22);
        if contains(r, pointer.0, pointer.1) {
            d.fill_round(r, 8, pal.btn_hover);
        }
        d.fill_round(dot, 11, cal_color(ci as u8));
        if form.cal() as usize == ci {
            d.stroke_round(r, 8, 2, pal.tx);
            d.icon(
                rect(dot.origin.x.0 + 5, dot.origin.y.0 + 5, 12, 12),
                CalendarIcon::Check,
                0xFFFF_FFFF,
            );
        }
        d.clickable(r);
        ci += 1;
    }
    let cname_x = right(m.colors[CAL_COUNT - 1]).saturating_add(12);
    let cname_w = right(m.card).saturating_sub(22).saturating_sub(cname_x);
    let mut cbuf = [0u8; 96];
    let cname = fit_text(d, CAL_NAMES[usize::from(form.cal())], cname_w, 1, false, &mut cbuf);
    d.text(
        rect(cname_x, m.colors[0].origin.y.0 + 3, cname_w, 20),
        cname,
        pal.tx3,
        1,
        false,
        TextAlign::Right,
    );

    // 日期
    d.text(
        rect(m.date_box.origin.x.0, m.card.origin.y.0.saturating_add(170), 120, 16),
        "日期",
        pal.tx3,
        1,
        false,
        TextAlign::Left,
    );
    d.fill_round(m.date_box, 7, pal.bg2);
    d.stroke_round(m.date_box, 7, 1, pal.line);
    for (r, icon) in [
        (m.date_prev, CalendarIcon::ChevronLeft),
        (m.date_next, CalendarIcon::ChevronRight),
    ] {
        if contains(r, pointer.0, pointer.1) {
            d.fill_round(r, 6, pal.btn_hover);
        }
        d.icon(rect(r.origin.x.0 + 7, r.origin.y.0 + 7, 14, 14), icon, pal.tx2);
        d.clickable(r);
    }
    let mut db = [0u8; 32];
    let mut ds = [0u8; 64];
    let mut dl = 0usize;
    push_bytes(&mut ds, &mut dl, fmt_day_full(form.date(), &mut db));
    push_bytes(&mut ds, &mut dl, " ");
    push_bytes(&mut ds, &mut dl, WEEKDAY_NAMES[usize::from(weekday_mon0(form.date()))]);
    d.text(
        rect(
            m.date_box.origin.x.0.saturating_add(32),
            m.date_box.origin.y.0,
            m.date_box.w.0.saturating_sub(64),
            m.date_box.h.0,
        ),
        buf_str(&ds, dl),
        pal.tx,
        1,
        false,
        TextAlign::Center,
    );

    // 时间区标题 + 全天开关
    d.text(
        rect(m.title_input.origin.x.0, m.card.origin.y.0.saturating_add(232), 120, 16),
        "时间",
        pal.tx3,
        1,
        false,
        TextAlign::Left,
    );
    let ad = m.all_day;
    if contains(ad, pointer.0, pointer.1) {
        d.fill_round(ad, 6, pal.btn_hover);
    }
    let box_r = rect(ad.origin.x.0 + 6, ad.origin.y.0 + 4, 14, 14);
    if form.all_day() {
        d.fill_round(box_r, 4, pal.accent);
        d.icon(
            rect(box_r.origin.x.0 + 2, box_r.origin.y.0 + 2, 10, 10),
            CalendarIcon::Check,
            0xFFFF_FFFF,
        );
    } else {
        d.stroke_round(box_r, 4, 1, pal.tx3);
    }
    d.text(
        rect(ad.origin.x.0 + 26, ad.origin.y.0, ad.w.0.saturating_sub(26), ad.h.0),
        "全天",
        if form.all_day() { pal.tx } else { pal.tx2 },
        1,
        false,
        TextAlign::Left,
    );
    d.clickable(ad);

    // 开始/结束时间
    let dim = form.all_day();
    let text_col = if dim { pal.tx3 } else { pal.tx };
    let draw_time_box = |d: &mut D,
                          r: Rect,
                          minus: Rect,
                          plus: Rect,
                          minutes: u16,
                          is_start: bool,
                          pointer: (u16, u16)| {
        d.fill_round(r, 7, pal.bg2);
        d.stroke_round(r, 7, 1, pal.line);
        for (br, icon) in [(minus, CalendarIcon::ChevronLeft), (plus, CalendarIcon::ChevronRight)] {
            if !dim && contains(br, pointer.0, pointer.1) {
                d.fill_round(br, 6, pal.btn_hover);
            }
            d.icon(
                rect(br.origin.x.0 + 7, br.origin.y.0 + 9, 12, 12),
                icon,
                if dim { pal.tx3 } else { pal.tx2 },
            );
            d.clickable(br);
        }
        let mut hb = [0u8; 5];
        let ts = fmt_hhmm(if dim { 0 } else { minutes }, &mut hb);
        d.text(
            rect(
                r.origin.x.0.saturating_add(26),
                r.origin.y.0,
                r.w.0.saturating_sub(52),
                r.h.0,
            ),
            if dim { "--:--" } else { ts },
            text_col,
            1,
            false,
            TextAlign::Center,
        );
        let _ = is_start;
    };
    // 输入框上方的小标签
    d.text(
        rect(m.start_box.origin.x.0, m.card.origin.y.0.saturating_add(252), 100, 14),
        "开始",
        pal.tx3,
        1,
        false,
        TextAlign::Left,
    );
    d.text(
        rect(m.end_box.origin.x.0, m.card.origin.y.0.saturating_add(252), 100, 14),
        "结束",
        pal.tx3,
        1,
        false,
        TextAlign::Left,
    );
    draw_time_box(d, m.start_box, m.start_minus, m.start_plus, form.start(), true, pointer);
    draw_time_box(d, m.end_box, m.end_minus, m.end_plus, form.end(), false, pointer);

    // 底部按钮
    if form.is_existing() {
        if let Some(del) = m.delete {
            let hv = contains(del, pointer.0, pointer.1);
            d.fill_round(del, 7, if hv { pal.btn_hover } else { pal.bg2 });
            d.stroke_round(del, 7, 1, pal.line);
            d.icon(
                rect(del.origin.x.0 + 9, del.origin.y.0 + 7, 14, 14),
                CalendarIcon::Trash,
                pal.warn,
            );
            d.text(
                rect(del.origin.x.0 + 26, del.origin.y.0, del.w.0.saturating_sub(28), del.h.0),
                "删除",
                pal.warn,
                1,
                false,
                TextAlign::Left,
            );
            d.clickable(del);
        }
    }
    let ch = contains(m.cancel, pointer.0, pointer.1);
    d.fill_round(m.cancel, 7, if ch { pal.btn_hover } else { pal.bg2 });
    d.stroke_round(m.cancel, 7, 1, pal.line);
    d.text(m.cancel, "取消", pal.tx, 1, false, TextAlign::Center);
    d.clickable(m.cancel);
    let sh = contains(m.save, pointer.0, pointer.1);
    d.fill_round(m.save, 7, if sh { pal.accent_ink } else { pal.accent });
    d.text(m.save, "保存", pal.on_accent, 1, true, TextAlign::Center);
    d.clickable(m.save);
}

/// 绘制日历正文。`pointer` 为窗口内鼠标坐标（用于悬停底色与点击区域注册）。
pub fn paint<D: CalendarDraw + ?Sized>(
    d: &mut D,
    cal: &Calendar,
    content: Rect,
    pointer: (u16, u16),
    pal: &Palette,
) {
    let layout = Layout::new(cal, content);
    let active = cal.edit().is_none();
    d.fill(content, pal.bg2);
    draw_sidebar(d, cal, &layout, pointer, pal, active);
    draw_toolbar(d, cal, &layout, pointer, pal, active);
    match cal.view() {
        View::Month => draw_month(d, cal, &layout, pointer, pal, active),
        View::Week => draw_week(d, cal, &layout, pointer, pal, active),
        View::Day => draw_day(d, cal, &layout, pointer, pal, active),
        View::Year => draw_year(d, cal, &layout, pointer, pal, active),
    }
    if !active {
        draw_modal(d, cal, &layout, pointer, pal);
    }
}

/// 将视图标题格式化为文本（供桌面标题/测试使用）。
pub fn title_text(cal: &Calendar) -> TitleText {
    match cal.title() {
        Title::Month(y, m) => TitleText::Month(y, m),
        Title::Day(d) => TitleText::Day(d),
        Title::Year(y) => TitleText::Year(y),
    }
}

/// 视图标题的轻量值类型。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitleText {
    Month(i16, u8),
    Day(Date),
    Year(i16),
}

#[cfg(test)]
mod tests;