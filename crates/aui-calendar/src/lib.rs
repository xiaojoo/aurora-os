//! Aurora 日历：模型、日期运算、日程状态机与交互命中（ADR-863）。
//!
//! 参考 dayflow-js/calendar 的信息架构与交互：左侧日历分类 + 迷你月历、顶部新建/
//! 日周月年视图切换/搜索、月/周/日/年四种视图、日程新建/编辑/删除弹窗，并保留
//! host-ui 日历已有的农历/节气/节日标签。本 crate 零堆、零 unsafe、只依赖 `aui-core`；
//! 绘制指令在 [`ui`] 中，桌面像素适配在 `aui-desktop`，可独立删除或在编译期通过
//! `calendar` feature 插拔。

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![allow(missing_docs)]

pub mod lunar;
pub mod ui;

pub use ui::{paint, CalendarDraw, CalendarIcon, Palette, TextAlign};

use aui_core::Rect;

/// 日历分类数量（Product Team / Personal / Learning / Travel / Wellness / Marketing / Support）。
pub const CAL_COUNT: usize = 7;
/// 日程容量上限（固定数组，零堆）。
pub const EVENT_CAP: usize = 96;
/// 日程标题字节上限（UTF-8）。
pub const TITLE_CAP: usize = 48;
/// 搜索词字节上限。
pub const QUERY_CAP: usize = 32;
/// 日历分类名（与 dayflow 参考一致，便于与筛选测试对齐）。
pub const CAL_NAMES: [&str; CAL_COUNT] = [
    "Product Team",
    "Personal",
    "Learning",
    "Travel",
    "Wellness",
    "Marketing",
    "Support",
];
/// 星期名（周一起始）。
pub const WEEKDAY_NAMES: [&str; 7] = ["周一", "周二", "周三", "周四", "周五", "周六", "周日"];
/// 视图标签（日/周/月/年）。
pub const VIEW_NAMES: [&str; 4] = ["日", "周", "月", "年"];
/// 固定演示「今天」：与 2026-12-26 仓库日期一致（AUI 尚无 RTC 墙钟通道）。
pub const TODAY: Date = Date { y: 2026, m: 12, d: 26 };
/// 时间网格起始小时（08:00）与结束小时（20:00）。
pub const DAY_START_MIN: u16 = 8 * 60;
pub const DAY_END_MIN: u16 = 20 * 60;
pub const DAY_HOURS: u16 = 12;

/// 公历日期（本地日期，无时区；与宿主 RTC/纪元无关）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Date {
    /// 年份。
    pub y: i16,
    /// 月份 1..=12。
    pub m: u8,
    /// 日 1..=31。
    pub d: u8,
}

impl Date {
    /// 构造日期（不校验，调用方保证范围；越界由日期运算饱和处理）。
    pub const fn new(y: i16, m: u8, d: u8) -> Date {
        Date { y, m, d }
    }
}

/// 一年中某月的天数（公历）。
pub fn days_in_month(y: i16, m: u8) -> u8 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            let yy = i32::from(y);
            if (yy % 4 == 0 && yy % 100 != 0) || yy % 400 == 0 {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

/// 某天是星期几：0 = 周日，1 = 周一 … 6 = 周六（Sakamoto）。
pub fn weekday_sun0(y: i16, m: u8, d: u8) -> u8 {
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let yy = i32::from(y) - if m < 3 { 1 } else { 0 };
    let t = T.get(usize::from(m.saturating_sub(1)) % 12).copied().unwrap_or(0);
    (yy + yy / 4 - yy / 100 + yy / 400 + t + i32::from(d)).rem_euclid(7) as u8
}

/// 周一起始的星期下标：0 = 周一 … 6 = 周日。
pub fn weekday_mon0(date: Date) -> u8 {
    (weekday_sun0(date.y, date.m, date.d) + 6) % 7
}

/// 日期加天数（处理跨月/跨年，并夹在 1900..=2100 内避免农历表越界）。
pub fn add_days(date: Date, delta: i32) -> Date {
    let mut d = date;
    if d.y < 1900 || d.y > 2100 || d.m < 1 || d.m > 12 {
        return d;
    }
    let step = if delta < 0 { -1 } else { 1 };
    let mut remaining = delta.abs();
    let mut guard = 0i32;
    while remaining > 0 && guard < 100_000 {
        guard += 1;
        if step > 0 {
            if d.d < days_in_month(d.y, d.m) {
                d.d += 1;
            } else if d.m < 12 {
                d.m += 1;
                d.d = 1;
            } else if d.y < 2100 {
                d.y += 1;
                d.m = 1;
                d.d = 1;
            } else {
                break;
            }
        } else if d.d > 1 {
            d.d -= 1;
        } else if d.m > 1 {
            d.m -= 1;
            d.d = days_in_month(d.y, d.m);
        } else if d.y > 1900 {
            d.y -= 1;
            d.m = 12;
            d.d = 31;
        } else {
            break;
        }
        remaining -= 1;
    }
    d
}

/// 月份加减（保持日号并夹到目标月最后一天）。
pub fn add_months(date: Date, delta: i32) -> Date {
    let mut idx = i32::from(date.y) * 12 + i32::from(date.m.saturating_sub(1)) + delta;
    idx = idx.clamp(1900 * 12, 2100 * 12 + 11);
    let y = (idx / 12) as i16;
    let m = (idx % 12 + 1) as u8;
    let d = date.d.min(days_in_month(y, m));
    Date::new(y, m, d)
}

/// 年份加减（2 月 29 日夹到 28 日）。
pub fn add_years(date: Date, delta: i32) -> Date {
    let y = (i32::from(date.y) + delta).clamp(1900, 2100) as i16;
    let d = date.d.min(days_in_month(y, date.m));
    Date::new(y, date.m, d)
}

/// 包含该日期的周（周一起始）的第一天。
pub fn week_start(date: Date) -> Date {
    add_days(date, -i32::from(weekday_mon0(date)))
}

/// 显示某月时 6×7 月格的第一天（包含上月末，周一起始）。
pub fn month_grid_start(y: i16, m: u8) -> Date {
    let first = Date::new(y, m, 1);
    add_days(first, -i32::from(weekday_mon0(first)))
}

/// 月历 42 格对应的公历日期。
pub fn month_cell_date(y: i16, m: u8, cell: u16) -> Date {
    add_days(month_grid_start(y, m), i32::from(cell.min(41)))
}

/// 某日分钟数格式化为 `HH:MM`（写入 5 字节栈缓冲）。
pub fn fmt_hhmm<'a>(minutes: u16, out: &'a mut [u8; 5]) -> &'a str {
    let m = minutes.min(23 * 60 + 59);
    let hh = m / 60;
    let mm = m % 60;
    out[0] = b'0' + (hh / 10) as u8;
    out[1] = b'0' + (hh % 10) as u8;
    out[2] = b':';
    out[3] = b'0' + (mm / 10) as u8;
    out[4] = b'0' + (mm % 10) as u8;
    core::str::from_utf8(out).unwrap_or("00:00")
}

/// 视图：日 / 周 / 月 / 年。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    /// 日视图：单日时间轴 + 右侧迷你月历和当日议程。
    Day,
    /// 周视图：7 天时间网格 + 全天栏。
    Week,
    /// 月视图：6×7 月格 + 日程条。
    Month,
    /// 年视图：12 个月缩略卡。
    Year,
}

impl View {
    /// 数值下标 0..4。
    pub const fn index(self) -> usize {
        match self {
            View::Day => 0,
            View::Week => 1,
            View::Month => 2,
            View::Year => 3,
        }
    }
    /// 由视图切换按钮下标恢复视图。
    pub const fn from_index(i: usize) -> View {
        match i {
            0 => View::Day,
            1 => View::Week,
            2 => View::Month,
            _ => View::Year,
        }
    }
}

/// 一条日程（固定栈存储，不分配堆）。
#[derive(Clone, Copy, Debug)]
pub struct Event {
    pub(crate) title: [u8; TITLE_CAP],
    pub(crate) title_len: u8,
    pub(crate) cal: u8,
    pub(crate) date: Date,
    pub(crate) start: u16,
    pub(crate) end: u16,
    pub(crate) all_day: bool,
}

impl Event {
    /// 标题文本（保证合法 UTF-8；写入端只接受完整 UTF-8）。
    pub fn title(&self) -> &str {
        let n = usize::from(self.title_len).min(TITLE_CAP);
        core::str::from_utf8(&self.title[..n]).unwrap_or("")
    }
    /// 所属分类下标 0..7。
    pub fn cal(&self) -> u8 {
        self.cal.min((CAL_COUNT - 1) as u8)
    }
    /// 所在日期。
    pub fn date(&self) -> Date {
        self.date
    }
    /// 开始分钟（全天日程为 0）。
    pub fn start(&self) -> u16 {
        if self.all_day { 0 } else { self.start }
    }
    /// 结束分钟（全天日程为 1440）。
    pub fn end(&self) -> u16 {
        if self.all_day { 1440 } else { self.end }
    }
    /// 是否全天。
    pub fn all_day(&self) -> bool {
        self.all_day
    }
    fn set_title(&mut self, s: &str) {
        let mut n = 0usize;
        for ch in s.chars() {
            let l = ch.len_utf8();
            if n + l > TITLE_CAP {
                break;
            }
            let mut b = [0u8; 4];
            let encoded = ch.encode_utf8(&mut b).as_bytes();
            self.title[n..n + l].copy_from_slice(encoded);
            n += l;
        }
        self.title_len = n as u8;
    }
}

/// 复制日程标题的原始字节，用于回填编辑框。
fn copy_title_bytes(ev: &Event, out: &mut [u8; TITLE_CAP]) -> u8 {
    let n = usize::from(ev.title_len).min(TITLE_CAP);
    let mut i = 0;
    while i < n {
        out[i] = ev.title[i];
        i += 1;
    }
    n as u8
}

fn pop_utf8(buf: &[u8], len: &mut u8) {
    let mut n = usize::from(*len);
    if n == 0 {
        return;
    }
    n -= 1;
    while n > 0 && (buf[n] & 0xC0) == 0x80 {
        n -= 1;
    }
    *len = n as u8;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EditMode {
    New,
    Existing(usize),
}

/// 新建/编辑日程弹窗的可变状态。
#[derive(Clone, Copy, Debug)]
pub struct EditState {
    pub(crate) mode: EditMode,
    pub(crate) title: [u8; TITLE_CAP],
    pub(crate) title_len: u8,
    pub(crate) cal: u8,
    pub(crate) date: Date,
    pub(crate) start: u16,
    pub(crate) end: u16,
    pub(crate) all_day: bool,
}

impl EditState {
    /// 是否编辑既有日程（否则为新建）。
    pub fn is_existing(&self) -> bool {
        matches!(self.mode, EditMode::Existing(_))
    }
    /// 输入框标题。
    pub fn title(&self) -> &str {
        let n = usize::from(self.title_len).min(TITLE_CAP);
        core::str::from_utf8(&self.title[..n]).unwrap_or("")
    }
    /// 选中的分类。
    pub fn cal(&self) -> u8 {
        self.cal.min((CAL_COUNT - 1) as u8)
    }
    /// 日期。
    pub fn date(&self) -> Date {
        self.date
    }
    /// 开始分钟。
    pub fn start(&self) -> u16 {
        self.start
    }
    /// 结束分钟。
    pub fn end(&self) -> u16 {
        self.end
    }
    /// 是否全天。
    pub fn all_day(&self) -> bool {
        self.all_day
    }
    /// 标题为空时是否使用占位文案。
    pub fn title_placeholder(&self) -> bool {
        self.title_len == 0
    }
}

/// 日历应用状态机。
pub struct Calendar {
    events: [Event; EVENT_CAP],
    len: usize,
    enabled: [bool; CAL_COUNT],
    view: View,
    cursor: Date,
    selected: Date,
    today: Date,
    query: [u8; QUERY_CAP],
    query_len: u8,
    search_focus: bool,
    edit: Option<EditState>,
    version: u32,
}

impl Default for Calendar {
    fn default() -> Self {
        Self::new()
    }
}

impl Calendar {
    /// 新建日历应用：2026-12-26 为今天、月视图、7 个分类全部开启、载入演示日程。
    pub fn new() -> Calendar {
        let mut c = Calendar {
            events: [Event {
                title: [0u8; TITLE_CAP],
                title_len: 0,
                cal: 0,
                date: TODAY,
                start: 0,
                end: 60,
                all_day: false,
            }; EVENT_CAP],
            len: 0,
            enabled: [true; CAL_COUNT],
            view: View::Month,
            cursor: TODAY,
            selected: TODAY,
            today: TODAY,
            query: [0u8; QUERY_CAP],
            query_len: 0,
            search_focus: false,
            edit: None,
            version: 1,
        };
        c.seed();
        c
    }

    fn push_seed(&mut self, title: &str, cal: u8, date: Date, start: u16, end: u16, all_day: bool) {
        if self.len >= EVENT_CAP {
            return;
        }
        let mut ev = Event {
            title: [0u8; TITLE_CAP],
            title_len: 0,
            cal: cal.min((CAL_COUNT - 1) as u8),
            date,
            start: if all_day { 0 } else { start.min(23 * 60 + 59) },
            end: if all_day { 1440 } else { end.clamp(start + 1, 24 * 60) },
            all_day,
        };
        ev.set_title(title);
        self.events[self.len] = ev;
        self.len += 1;
    }

    /// 与 dayflow 参考同风格的演示日程（覆盖 2026-11-30 .. 2027-01-08）。
    fn seed(&mut self) {
        use Date as D;
        const E: bool = false;
        // Product Sync / Design Review / Code Review …
        self.push_seed("Product Sync", 0, D::new(2026, 11, 30), 9 * 60, 10 * 60, E);
                self.push_seed("Product Sync", 0, D::new(2026, 12, 1), 8 * 60 + 30, 9 * 60 + 30, E);
        self.push_seed("Design Review", 2, D::new(2026, 12, 1), 10 * 60 + 30, 13 * 60 + 30, E);
        self.push_seed("Lunch & Learn", 1, D::new(2026, 12, 1), 13 * 60, 14 * 60, E);
        self.push_seed("Customer Call", 6, D::new(2026, 12, 1), 18 * 60, 19 * 60, E);
        self.push_seed("Brainstorm", 4, D::new(2026, 12, 2), 9 * 60, 10 * 60, E);
                self.push_seed("Code Review", 0, D::new(2026, 12, 3), 8 * 60, 9 * 60, E);
        self.push_seed("Weekly Planning", 0, D::new(2026, 12, 3), 10 * 60, 11 * 60, E);
        self.push_seed("Brainstorm", 4, D::new(2026, 12, 3), 14 * 60 + 30, 15 * 60 + 30, E);
        self.push_seed("Design Review", 2, D::new(2026, 12, 4), 10 * 60, 11 * 60, E);
        self.push_seed("Team Retro", 0, D::new(2026, 12, 4), 15 * 60, 16 * 60, E);
        self.push_seed("Code Review", 0, D::new(2026, 12, 4), 16 * 60 + 30, 17 * 60 + 30, E);
        self.push_seed("Yoga Break", 4, D::new(2026, 12, 5), 9 * 60, 10 * 60, E);
                self.push_seed("Customer Call", 6, D::new(2026, 12, 7), 10 * 60, 11 * 60, E);
                self.push_seed("Code Review", 0, D::new(2026, 12, 8), 8 * 60, 9 * 60, E);
        self.push_seed("Product Sync", 0, D::new(2026, 12, 8), 10 * 60 + 30, 11 * 60 + 30, E);
        self.push_seed("Launch Day", 5, D::new(2026, 12, 9), 0, 1440, true);
        self.push_seed("Customer Visit", 6, D::new(2026, 12, 9), 11 * 60, 12 * 60, E);
                self.push_seed("Brainstorm", 4, D::new(2026, 12, 10), 15 * 60, 16 * 60, E);
        self.push_seed("Weekly Planning", 0, D::new(2026, 12, 11), 9 * 60, 10 * 60, E);
                self.push_seed("Family Day", 1, D::new(2026, 12, 12), 10 * 60, 12 * 60, E);
        self.push_seed("Design Sprint", 2, D::new(2026, 12, 14), 9 * 60, 12 * 60, E);
        self.push_seed("Code Review", 0, D::new(2026, 12, 14), 14 * 60, 15 * 60, E);
        self.push_seed("Product Sync", 0, D::new(2026, 12, 15), 8 * 60 + 30, 9 * 60 + 30, E);
                self.push_seed("Design Review", 2, D::new(2026, 12, 15), 13 * 60, 14 * 60 + 30, E);
        self.push_seed("Tech Conference", 2, D::new(2026, 12, 16), 0, 1440, true);
        self.push_seed("Product Sync", 0, D::new(2026, 12, 16), 16 * 60, 17 * 60, E);
        self.push_seed("Yoga Break", 4, D::new(2026, 12, 17), 8 * 60 + 30, 9 * 60 + 30, E);
        self.push_seed("Weekly Planning", 0, D::new(2026, 12, 17), 10 * 60, 11 * 60, E);
                self.push_seed("Team Retro", 0, D::new(2026, 12, 18), 16 * 60, 17 * 60, E);
                self.push_seed("Code Review", 0, D::new(2026, 12, 21), 10 * 60, 11 * 60, E);
                self.push_seed("Design Review", 2, D::new(2026, 12, 22), 9 * 60, 10 * 60 + 30, E);
        self.push_seed("Product Sync", 0, D::new(2026, 12, 22), 13 * 60, 14 * 60, E);
                        self.push_seed("Yoga Break", 4, D::new(2026, 12, 23), 12 * 60 + 30, 13 * 60 + 30, E);
        self.push_seed("Code Review", 0, D::new(2026, 12, 24), 8 * 60, 9 * 60, E);
        self.push_seed("Lunch & Learn", 1, D::new(2026, 12, 24), 12 * 60 + 30, 13 * 60 + 30, E);
        self.push_seed("Brainstorm", 4, D::new(2026, 12, 24), 17 * 60, 18 * 60, E);
        self.push_seed("Client Visit", 6, D::new(2026, 12, 25), 11 * 60 + 30, 12 * 60 + 30, E);
        self.push_seed("Product Sync", 0, D::new(2026, 12, 25), 14 * 60, 15 * 60, E);
        self.push_seed("Aurora Release", 5, D::new(2026, 12, 26), 0, 1440, true);
        self.push_seed("Brainstorm", 4, D::new(2026, 12, 26), 10 * 60, 11 * 60, E);
        self.push_seed("Design Review", 2, D::new(2026, 12, 26), 14 * 60, 15 * 60 + 30, E);
        self.push_seed("Code Review", 0, D::new(2026, 12, 26), 16 * 60, 17 * 60, E);
        self.push_seed("Product Sync", 0, D::new(2026, 12, 28), 9 * 60, 10 * 60, E);
        self.push_seed("Travel Block", 3, D::new(2026, 12, 28), 11 * 60, 12 * 60, E);
        self.push_seed("Code Review", 0, D::new(2026, 12, 29), 8 * 60 + 30, 9 * 60 + 30, E);
        self.push_seed("Design Review", 2, D::new(2026, 12, 29), 10 * 60 + 30, 12 * 60, E);
                self.push_seed("Weekly Planning", 0, D::new(2026, 12, 30), 10 * 60, 11 * 60, E);
                self.push_seed("Year End Review", 0, D::new(2026, 12, 31), 14 * 60, 15 * 60 + 30, E);
        self.push_seed("Team Dinner", 1, D::new(2026, 12, 31), 18 * 60, 19 * 60 + 30, E);
        self.push_seed("New Year Holiday", 1, D::new(2027, 1, 1), 0, 1440, true);
        self.push_seed("Product Sync", 0, D::new(2027, 1, 4), 9 * 60 + 30, 10 * 60 + 30, E);
        self.push_seed("Code Review", 0, D::new(2027, 1, 4), 14 * 60, 15 * 60, E);
        self.push_seed("Design Review", 2, D::new(2027, 1, 5), 10 * 60, 11 * 60 + 30, E);
                self.push_seed("Product Sync", 0, D::new(2027, 1, 6), 13 * 60, 14 * 60, E);
        self.push_seed("Lunch & Learn", 1, D::new(2027, 1, 7), 12 * 60, 13 * 60, E);
        self.push_seed("Yoga Break", 4, D::new(2027, 1, 8), 9 * 60, 10 * 60, E);
        self.push_seed("Team Retro", 0, D::new(2027, 1, 8), 15 * 60, 16 * 60, E);
    }

    /// 当前视图。
    pub fn view(&self) -> View {
        self.view
    }
    /// 当前锚定日期（月/年视图决定显示哪个月/年，周视图决定哪一周）。
    pub fn cursor(&self) -> Date {
        self.cursor
    }
    /// 当前选中日期（月格高亮 / 日视图日期）。
    pub fn selected(&self) -> Date {
        self.selected
    }
    /// 今天（固定演示日期）。
    pub fn today(&self) -> Date {
        self.today
    }
    /// 日程数量。
    pub fn len(&self) -> usize {
        self.len
    }
    /// 是否没有任何日程。
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    /// 第 `idx` 条日程。
    pub fn event(&self, idx: usize) -> Option<&Event> {
        if idx < self.len { Some(&self.events[idx]) } else { None }
    }
    /// 第 `idx` 条日程的可变引用（测试/桌面只读场景外不直接改）。
    pub fn event_mut(&mut self, idx: usize) -> Option<&mut Event> {
        if idx < self.len { Some(&mut self.events[idx]) } else { None }
    }
    /// 分类是否开启显示。
    pub fn enabled(&self, cal: u8) -> bool {
        self.enabled.get(usize::from(cal)).copied().unwrap_or(false)
    }
    /// 搜索词文本。
    pub fn query(&self) -> &str {
        let n = usize::from(self.query_len).min(QUERY_CAP);
        core::str::from_utf8(&self.query[..n]).unwrap_or("")
    }
    /// 搜索框是否聚焦。
    pub fn search_focus(&self) -> bool {
        self.search_focus
    }
    /// 当前弹窗状态。
    pub fn edit(&self) -> Option<&EditState> {
        self.edit.as_ref()
    }
    /// 状态版本号（每次可见变化递增，供桌面做脏区/测试断言）。
    pub fn version(&self) -> u32 {
        self.version
    }
    fn touch(&mut self) {
        self.version = self.version.wrapping_add(1);
    }

    /// 标题是否匹配搜索词（ASCII 大小写不敏感子串；查询为空恒真）。
    pub fn query_matches(&self, title: &str) -> bool {
        let qn = usize::from(self.query_len).min(QUERY_CAP);
        if qn == 0 {
            return true;
        }
        let q = &self.query[..qn];
        let t = title.as_bytes();
        if q.len() > t.len() {
            return false;
        }
        let mut i = 0usize;
        while i + q.len() <= t.len() {
            let mut k = 0usize;
            while k < q.len() && q[k].to_ascii_lowercase() == t[i + k].to_ascii_lowercase() {
                k += 1;
            }
            if k == q.len() {
                return true;
            }
            i += 1;
        }
        false
    }

    /// 第 `idx` 条日程当前是否可见（分类开启且命中搜索）。
    pub fn event_visible(&self, idx: usize) -> bool {
        let Some(ev) = self.event(idx) else {
            return false;
        };
        self.enabled(ev.cal()) && self.query_matches(ev.title())
    }

    /// 某天符合筛选条件的日程下标，按「全天优先、开始时间升序」排序；返回数量。
    pub fn events_on(&self, date: Date) -> ([usize; EVENT_CAP], usize) {
        let mut out = [0usize; EVENT_CAP];
        let mut n = 0usize;
        let mut i = 0usize;
        while i < self.len {
            if self.events[i].date == date && self.event_visible(i) {
                // 插入排序：全天优先，然后开始时间升序，最后下标稳定。
                let key = i;
                let mut j = n;
                while j > 0 {
                    let prev = out[j - 1];
                    let pe = &self.events[prev];
                    let ke = &self.events[key];
                    let prev_key = (!pe.all_day, pe.start(), prev);
                    let key_key = (!ke.all_day, ke.start(), key);
                    if prev_key <= key_key {
                        break;
                    }
                    out[j] = prev;
                    j -= 1;
                }
                out[j] = key;
                n += 1;
            }
            i += 1;
        }
        (out, n)
    }

    /// 某天可见日程数。
    pub fn visible_count_on(&self, date: Date) -> usize {
        self.events_on(date).1
    }

    /// 当前视图标题（月/周/年/日）。
    pub fn title(&self) -> Title {
        match self.view {
            View::Month => Title::Month(self.cursor.y, self.cursor.m),
            View::Week => Title::Month(self.cursor.y, self.cursor.m),
            View::Day => Title::Day(self.selected),
            View::Year => Title::Year(self.cursor.y),
        }
    }

    /// 切换到指定视图；切到日视图时把锚定日期对齐到选中日期。
    pub fn set_view(&mut self, view: View) -> bool {
        if self.view == view {
            return false;
        }
        self.view = view;
        if view == View::Day {
            self.cursor = self.selected;
        }
        self.touch();
        true
    }

    /// 按当前视图前后翻页（月 ±1 月 / 周 ±7 天 / 日 ±1 天 / 年 ±1 年），并选中新锚点。
    pub fn navigate(&mut self, dir: i8) -> bool {
        if dir == 0 {
            return false;
        }
        let step = i32::from(dir);
        self.cursor = match self.view {
            View::Month => add_months(self.cursor, step),
            View::Week => add_days(self.cursor, step * 7),
            View::Day => add_days(self.cursor, step),
            View::Year => add_years(self.cursor, step),
        };
        self.selected = self.cursor;
        self.touch();
        true
    }

    /// 回到今天（保持当前视图）。
    pub fn goto_today(&mut self) -> bool {
        if self.cursor == self.today && self.selected == self.today {
            return false;
        }
        self.cursor = self.today;
        self.selected = self.today;
        self.touch();
        true
    }

    /// 选择某个日期：更新 selected/cursor（若在年视图则切回月视图便于查看）。
    pub fn select_date(&mut self, date: Date) -> bool {
        let changed = self.selected != date || self.cursor != date || self.view == View::Year;
        self.selected = date;
        self.cursor = date;
        if self.view == View::Year {
            self.view = View::Month;
        }
        if changed {
            self.touch();
        }
        changed
    }

    /// 切换分类显示开关。
    pub fn toggle_cal(&mut self, cal: u8) -> bool {
        let Some(slot) = self.enabled.get_mut(usize::from(cal)) else {
            return false;
        };
        *slot = !*slot;
        self.touch();
        true
    }

    /// 聚焦搜索框。
    pub fn focus_search(&mut self) -> bool {
        self.search_focus = true;
        true
    }

    /// 失焦搜索框。
    pub fn blur_search(&mut self) -> bool {
        if self.search_focus {
            self.search_focus = false;
            self.touch();
            true
        } else {
            false
        }
    }

    /// 清空搜索词。
    pub fn clear_query(&mut self) -> bool {
        if self.query_len == 0 {
            return false;
        }
        self.query_len = 0;
        self.query = [0u8; QUERY_CAP];
        self.touch();
        true
    }

    /// 打开新建日程弹窗：默认选中日期、第一个开启的分类、09:00–10:00。
    pub fn open_new(&mut self) -> bool {
        let mut cal = 0u8;
        for (i, on) in self.enabled.iter().enumerate() {
            if *on {
                cal = i as u8;
                break;
            }
        }
        self.search_focus = false;
        self.edit = Some(EditState {
            mode: EditMode::New,
            title: [0u8; TITLE_CAP],
            title_len: 0,
            cal,
            date: self.selected,
            start: 9 * 60,
            end: 10 * 60,
            all_day: false,
        });
        self.touch();
        true
    }

    /// 打开既有日程的编辑弹窗。
    pub fn open_edit(&mut self, idx: usize) -> bool {
        let Some(ev) = self.event(idx) else {
            return false;
        };
        let (mut title, cal, date, start, end, all_day) = (
            [0u8; TITLE_CAP],
            ev.cal(),
            ev.date,
            if ev.all_day { 9 * 60 } else { ev.start },
            if ev.all_day { 10 * 60 } else { ev.end },
            ev.all_day,
        );
        let title_len = copy_title_bytes(ev, &mut title);
        self.search_focus = false;
        self.edit = Some(EditState {
            mode: EditMode::Existing(idx),
            title,
            title_len,
            cal,
            date,
            start,
            end,
            all_day,
        });
        self.touch();
        true
    }

    /// 关闭弹窗（取消）。
    pub fn cancel_edit(&mut self) -> bool {
        if self.edit.take().is_some() {
            self.touch();
            true
        } else {
            false
        }
    }

    /// 保存弹窗：新建追加（满容量则拒绝），既有则原位更新；保存后跳到该日期。
    pub fn save_edit(&mut self) -> bool {
        let Some(mut form) = self.edit else {
            return false;
        };
        if form.cal >= CAL_COUNT as u8 {
            form.cal = 0;
        }
        if form.all_day {
            form.start = 0;
            form.end = 1440;
        } else {
            form.start = form.start.min(23 * 60 + 30);
            form.end = form.end.clamp(form.start + 1, 24 * 60);
        }
        let mut ev = Event {
            title: [0u8; TITLE_CAP],
            title_len: 0,
            cal: form.cal,
            date: form.date,
            start: form.start,
            end: form.end,
            all_day: form.all_day,
        };
        if form.title_len == 0 {
            ev.set_title("新建日程");
        } else {
            let n = usize::from(form.title_len).min(TITLE_CAP);
            ev.title[..n].copy_from_slice(&form.title[..n]);
            ev.title_len = n as u8;
        }
        match form.mode {
            EditMode::New => {
                if self.len >= EVENT_CAP {
                    return false;
                }
                self.events[self.len] = ev;
                self.len += 1;
            }
            EditMode::Existing(idx) => {
                if idx >= self.len {
                    return false;
                }
                self.events[idx] = ev;
            }
        }
        self.selected = form.date;
        self.cursor = form.date;
        self.edit = None;
        self.touch();
        true
    }

    /// 删除正在编辑的既有日程；新建弹窗下等效取消。
    pub fn delete_edit(&mut self) -> bool {
        let Some(form) = self.edit.take() else {
            return false;
        };
        if let EditMode::Existing(idx) = form.mode {
            if idx < self.len {
                let mut i = idx;
                while i + 1 < self.len {
                    self.events[i] = self.events[i + 1];
                    i += 1;
                }
                self.len -= 1;
                self.touch();
                return true;
            }
        }
        self.touch();
        false
    }

    // ---- 弹窗内字段操作（供 ui 命中与测试直接调用） ----

    pub(crate) fn edit_type_byte(&mut self, b: u8) -> bool {
        if !(0x20..=0x7E).contains(&b) {
            return false;
        }
        let Some(form) = self.edit.as_mut() else {
            return false;
        };
        if usize::from(form.title_len) >= TITLE_CAP {
            return false;
        }
        form.title[usize::from(form.title_len)] = b;
        form.title_len += 1;
        self.touch();
        true
    }

    pub(crate) fn edit_backspace(&mut self) -> bool {
        let Some(form) = self.edit.as_mut() else {
            return false;
        };
        if form.title_len == 0 {
            return false;
        }
        pop_utf8(&form.title, &mut form.title_len);
        self.touch();
        true
    }

    pub(crate) fn edit_set_cal(&mut self, cal: u8) -> bool {
        if cal >= CAL_COUNT as u8 {
            return false;
        }
        let Some(form) = self.edit.as_mut() else {
            return false;
        };
        if form.cal == cal {
            return false;
        }
        form.cal = cal;
        self.touch();
        true
    }

    pub(crate) fn edit_shift_date(&mut self, dir: i8) -> bool {
        let Some(form) = self.edit.as_mut() else {
            return false;
        };
        let delta = if dir < 0 { -1 } else { 1 };
        form.date = add_days(form.date, delta);
        self.touch();
        true
    }

    pub(crate) fn edit_shift_start(&mut self, dir: i8) -> bool {
        let Some(form) = self.edit.as_mut() else {
            return false;
        };
        if form.all_day {
            return false;
        }
        let step = if dir < 0 { -30 } else { 30 };
        let next = (i32::from(form.start) + step).clamp(0, 23 * 60 + 30) as u16;
        if next == form.start {
            return false;
        }
        form.start = next;
        if form.end <= form.start {
            form.end = (form.start + 30).min(24 * 60);
        }
        self.touch();
        true
    }

    pub(crate) fn edit_shift_end(&mut self, dir: i8) -> bool {
        let Some(form) = self.edit.as_mut() else {
            return false;
        };
        if form.all_day {
            return false;
        }
        let step = if dir < 0 { -30 } else { 30 };
        let next = (i32::from(form.end) + step).clamp(0, 24 * 60) as u16;
        if next == form.end {
            return false;
        }
        if next <= form.start {
            // 结束时间至少比开始晚 30 分钟；必要时把开始时间一起前移。
            if form.start >= 30 {
                form.start -= 30;
            } else {
                return false;
            }
        }
        form.end = next;
        self.touch();
        true
    }

    pub(crate) fn edit_toggle_all_day(&mut self) -> bool {
        let Some(form) = self.edit.as_mut() else {
            return false;
        };
        form.all_day = !form.all_day;
        if form.all_day {
            form.start = 0;
            form.end = 1440;
        } else {
            form.start = 9 * 60;
            form.end = 10 * 60;
        }
        self.touch();
        true
    }

    /// 点击正文坐标 `(x, y)`；返回状态是否变化。
    pub fn click(&mut self, content: Rect, x: u16, y: u16) -> bool {
        let hit = ui::hit_at(self, content, x, y);
        if self.edit.is_some() {
            let Some((h, _)) = hit else {
                // 点击弹窗卡片外（正文内）关闭弹窗，点击正文外忽略。
                let inside = x >= content.origin.x.0
                    && y >= content.origin.y.0
                    && x < content.origin.x.0.saturating_add(content.w.0)
                    && y < content.origin.y.0.saturating_add(content.h.0);
                if inside {
                    return self.cancel_edit();
                }
                return false;
            };
            return self.activate(h);
        }
        let Some((h, _)) = hit else {
            return false;
        };
        self.activate(h)
    }

    fn activate(&mut self, hit: ui::Hit) -> bool {
        use ui::Hit;
        if let Some(changed) = self.handle_modal_hit(hit) {
            if changed {
                self.touch();
            }
            return changed;
        }
        if self.edit.is_some() {
            return false;
        }
        match hit {
            Hit::CalToggle(c) => self.toggle_cal(c),
            Hit::MiniPrev => self.navigate(-1),
            Hit::MiniNext => self.navigate(1),
            Hit::MiniDay(i) => {
                let d = add_days(month_grid_start(self.cursor.y, self.cursor.m), i32::from(i));
                self.select_date(d)
            }
            Hit::New => self.open_new(),
            Hit::View(i) => self.set_view(View::from_index(usize::from(i))),
            Hit::Search => self.focus_search(),
            Hit::SearchClear => self.clear_query(),
            Hit::Prev => self.navigate(-1),
            Hit::Next => self.navigate(1),
            Hit::Today => self.goto_today(),
            Hit::MonthDay(i) => {
                let d = month_cell_date(self.cursor.y, self.cursor.m, u16::from(i));
                self.select_date(d)
            }
            Hit::YearMonth(m) => {
                if m >= 12 {
                    return false;
                }
                let y = self.cursor.y;
                let day = self.selected.d.min(days_in_month(y, m + 1));
                self.cursor = Date::new(y, m + 1, day);
                self.selected = self.cursor;
                self.view = View::Month;
                self.touch();
                true
            }
            Hit::Event(idx) => self.open_edit(idx),
            Hit::ModalTitle
            | Hit::ModalClose
            | Hit::ModalColor(_)
            | Hit::ModalDatePrev
            | Hit::ModalDateNext
            | Hit::ModalStartMinus
            | Hit::ModalStartPlus
            | Hit::ModalEndMinus
            | Hit::ModalEndPlus
            | Hit::ModalAllDay
            | Hit::ModalDelete
            | Hit::ModalCancel
            | Hit::ModalSave => false,
        }
    }

    /// 弹窗命中处理；返回 `Some(changed)` 表示已消费该命中，`None` 表示非弹窗命中。
    fn handle_modal_hit(&mut self, hit: ui::Hit) -> Option<bool> {
        use ui::Hit;
        if self.edit.is_none() {
            return match hit {
                Hit::ModalTitle
                | Hit::ModalClose
                | Hit::ModalColor(_)
                | Hit::ModalDatePrev
                | Hit::ModalDateNext
                | Hit::ModalStartMinus
                | Hit::ModalStartPlus
                | Hit::ModalEndMinus
                | Hit::ModalEndPlus
                | Hit::ModalAllDay
                | Hit::ModalDelete
                | Hit::ModalCancel
                | Hit::ModalSave => Some(false),
                _ => None,
            };
        }
        let changed = match hit {
            Hit::ModalTitle => false,
            Hit::ModalClose | Hit::ModalCancel => self.cancel_edit(),
            Hit::ModalColor(c) => self.edit_set_cal(c),
            Hit::ModalDatePrev => self.edit_shift_date(-1),
            Hit::ModalDateNext => self.edit_shift_date(1),
            Hit::ModalStartMinus => self.edit_shift_start(-1),
            Hit::ModalStartPlus => self.edit_shift_start(1),
            Hit::ModalEndMinus => self.edit_shift_end(-1),
            Hit::ModalEndPlus => self.edit_shift_end(1),
            Hit::ModalAllDay => self.edit_toggle_all_day(),
            Hit::ModalDelete => self.delete_edit(),
            Hit::ModalSave => self.save_edit(),
            _ => false,
        };
        Some(changed)
    }

    /// 键盘输入（ASCII/控制键）。弹窗打开时输入标题，`Enter` 保存、`Esc` 取消；
    /// 搜索聚焦时输入搜索词；否则 `N` 新建、`T` 今天、`/` 聚焦搜索。
    pub fn key(&mut self, key: u8) -> bool {
        if self.edit.is_some() {
            return match key {
                0x1B => self.cancel_edit(),
                0x0D => self.save_edit(),
                0x08 => self.edit_backspace(),
                0x20..=0x7E => self.edit_type_byte(key),
                _ => false,
            };
        }
        if self.search_focus {
            return match key {
                0x1B | 0x0D => self.blur_search(),
                0x08 => {
                    let mut n = usize::from(self.query_len).min(QUERY_CAP);
                    if n == 0 {
                        return false;
                    }
                    n -= 1;
                    while n > 0 && (self.query[n] & 0xC0) == 0x80 {
                        n -= 1;
                    }
                    self.query_len = n as u8;
                    self.touch();
                    true
                }
                0x20..=0x7E => {
                    if usize::from(self.query_len) >= QUERY_CAP {
                        return false;
                    }
                    self.query[usize::from(self.query_len)] = key;
                    self.query_len += 1;
                    self.touch();
                    true
                }
                _ => false,
            };
        }
        match key {
            b'n' | b'N' => self.open_new(),
            b't' | b'T' => self.goto_today(),
            b'/' => self.focus_search(),
            _ => false,
        }
    }

    /// 方向键/翻页键（内核 UI 键槽编码 0x80..=0x88，与 aui-editor 对齐）。
    pub fn handle_ui_key(&mut self, key: u8) -> bool {
        match key & !0x30 {
            0x82 => {
                if self.edit.is_some() {
                    self.edit_shift_date(-1)
                } else if !self.search_focus {
                    self.navigate(-1)
                } else {
                    false
                }
            }
            0x83 => {
                if self.edit.is_some() {
                    self.edit_shift_date(1)
                } else if !self.search_focus {
                    self.navigate(1)
                } else {
                    false
                }
            }
            0x81 => {
                if self.edit.is_some() {
                    self.edit_shift_start(1)
                } else if !self.search_focus {
                    self.move_selected(7)
                } else {
                    false
                }
            }
            0x80 => {
                if self.edit.is_some() {
                    self.edit_shift_start(-1)
                } else if !self.search_focus {
                    self.move_selected(-7)
                } else {
                    false
                }
            }
            0x86 => {
                if self.edit.is_none() && !self.search_focus {
                    self.navigate(-1)
                } else {
                    false
                }
            }
            0x87 => {
                if self.edit.is_none() && !self.search_focus {
                    self.navigate(1)
                } else {
                    false
                }
            }
            0x84 => {
                if self.edit.is_none() && !self.search_focus {
                    self.goto_today()
                } else {
                    false
                }
            }
            _ => false,
        }
    }

    fn move_selected(&mut self, days: i32) -> bool {
        let next = add_days(self.selected, days);
        if next == self.selected {
            return false;
        }
        self.selected = next;
        if self.view == View::Day {
            self.cursor = next;
        }
        self.touch();
        true
    }

    /// 悬停可点击区域：返回鼠标下方最上层可点击控件的矩形（没有则 None）。
    pub fn hover_rect(&self, content: Rect, x: u16, y: u16) -> Option<Rect> {
        ui::hit_at(self, content, x, y).map(|(_, r)| r)
    }

    /// 滚轮切换周期（月/年视图 ±1 周期，周/日视图 ±7/±1 天）；弹窗打开时忽略。
    pub fn wheel(&mut self, dir: i8) -> bool {
        if self.edit.is_some() || dir == 0 {
            return false;
        }
        self.navigate(dir)
    }
}

/// 视图标题类型（由 UI 格式化为中文字符串）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Title {
    /// 月/周视图：某年某月。
    Month(i16, u8),
    /// 日视图：某一天。
    Day(Date),
    /// 年视图：某年。
    Year(i16),
}

#[cfg(test)]
mod tests;