//! 设置页下拉框：状态、弹出菜单几何、全部选项表与选值回写。
//!
//! 所有控件共用同一套 `DropdownState`：点击选择框只把「锚点矩形 + 选项表 + 当前项」
//! 记下来，渲染层在页面内容之后统一画浮层，点击层优先消费浮层里的选项。
//! 不分配堆内存，状态是定长 `Copy` 结构，选项表全部是 `&'static [&'static str]`。

use crate::settings_layout::hit;
use crate::*;

/// 还没有下拉框在展开时的空状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DropdownState {
    pub open: bool,
    pub id: u8,
    pub anchor: Rect,
    pub options: &'static [&'static str],
    pub selected: u8,
}

impl DropdownState {
    pub(crate) const fn closed() -> Self {
        Self {
            open: false,
            id: 0,
            anchor: rect(0, 0, 0, 0),
            options: &[],
            selected: 0,
        }
    }
}

// ---- 控件 id（每个下拉框一个稳定编号，用于选值回写） ----

pub(crate) const DD_DISPLAY_RES: u8 = 0;
pub(crate) const DD_DISPLAY_SCALE: u8 = 1;
pub(crate) const DD_DISPLAY_HZ: u8 = 2;
pub(crate) const DD_DISPLAY_COLOR: u8 = 3;
pub(crate) const DD_DISPLAY_FONT: u8 = 4;
pub(crate) const DD_SOUND_OUT: u8 = 5;
pub(crate) const DD_SOUND_IN: u8 = 6;
pub(crate) const DD_SOUND_ALERT: u8 = 7;
pub(crate) const DD_INPUT_KB: u8 = 8;
pub(crate) const DD_INPUT_AUTO: u8 = 9;
pub(crate) const DD_NET_PROXY: u8 = 10;
pub(crate) const DD_NET_DNS: u8 = 11;
pub(crate) const DD_POWER_MIN: u8 = 12;
pub(crate) const DD_POWER_SLEEP: u8 = 13;
pub(crate) const DD_POWER_LID: u8 = 14;
pub(crate) const DD_POWER_PBTN: u8 = 15;
pub(crate) const DD_APPS_BR: u8 = 16;
pub(crate) const DD_APPS_ED: u8 = 17;
pub(crate) const DD_APPS_IMG: u8 = 18;
pub(crate) const DD_APPS_MUS: u8 = 19;
pub(crate) const DD_TIME_TZ: u8 = 20;
pub(crate) const DD_TIME_DF: u8 = 21;
pub(crate) const DD_TIME_WD: u8 = 22;
pub(crate) const DD_TIME_LANG: u8 = 23;
pub(crate) const DD_TIME_REG: u8 = 24;
pub(crate) const DD_WIFI_SORT: u8 = 25;
pub(crate) const DD_APPLIST_SORT: u8 = 26;
pub(crate) const DD_UPDATES_CH: u8 = 27;
pub(crate) const DD_POOL_DISK: u8 = 28;

// ---- 选项表（渲染与点击共用同一份，避免两边顺序漂移） ----

pub(crate) const DISPLAY_RES: [&str; 3] = ["2560×1440", "1920×1080", "1280×720"];
pub(crate) const DISPLAY_SCALE: [&str; 3] = ["100%", "125%", "150%"];
pub(crate) const DISPLAY_HZ: [&str; 3] = ["144 Hz", "120 Hz", "60 Hz"];
pub(crate) const DISPLAY_CPROF: [&str; 3] = ["sRGB", "Display P3", "自定义…"];
pub(crate) const DISPLAY_FONT: [&str; 3] = ["Noto Sans SC", "系统默认", "等宽 JetBrains Mono"];

pub(crate) const SOUND_OUT: [&str; 4] = ["扬声器 (内置)", "耳机 (3.5mm)", "HDMI 显示器", "蓝牙耳机"];
pub(crate) const SOUND_IN: [&str; 2] = ["麦克风 (内置)", "USB 麦克风"];
pub(crate) const SOUND_ALERT: [&str; 3] = ["默认", "安静", "无"];

pub(crate) const INPUT_KB: [&str; 3] = ["美式 QWERTY", "中文拼音", "日语"];
pub(crate) const INPUT_AUTO: [&str; 3] = ["询问", "打开文件", "不执行任何操作"];

pub(crate) const NET_PROXY: [&str; 3] = ["自动检测", "手动", "关闭"];
pub(crate) const NET_DNS: [&str; 3] = ["自动 (DHCP)", "1.1.1.1", "8.8.8.8"];

pub(crate) const POWER_MIN: [&str; 3] = ["5 分钟", "10 分钟", "从不"];
pub(crate) const POWER_SLEEP: [&str; 3] = ["15 分钟", "30 分钟", "从不"];
pub(crate) const POWER_LID: [&str; 3] = ["睡眠", "休眠", "不执行任何操作"];
pub(crate) const POWER_PBTN: [&str; 3] = ["关机", "睡眠", "询问"];

pub(crate) const APPS_BR: [&str; 2] = ["Aurora 浏览器", "文本编辑"];
pub(crate) const APPS_ED: [&str; 2] = ["文本编辑", "终端"];
pub(crate) const APPS_IMG: [&str; 2] = ["图片", "浏览器"];
pub(crate) const APPS_MUS: [&str; 2] = ["音乐", "浏览器"];

pub(crate) const TIME_TZ: [&str; 5] = [
    "(UTC+08:00) 北京、上海",
    "(UTC+09:00) 东京",
    "(UTC+00:00) 伦敦",
    "(UTC-05:00) 纽约",
    "(UTC-08:00) 洛杉矶",
];
pub(crate) const TIME_DF: [&str; 4] = ["2026/11/29", "2026-11-29", "29/11/2026", "11/29/2026"];
pub(crate) const TIME_WD: [&str; 3] = ["星期日", "星期一", "星期六"];
pub(crate) const TIME_LANG: [&str; 3] = ["简体中文", "English", "日本語"];
pub(crate) const TIME_REG: [&str; 3] = ["中国大陆", "United States", "日本"];

pub(crate) const WIFI_SORT: [&str; 2] = ["最近使用", "按名称"];
pub(crate) const APPLIST_SORT: [&str; 3] = ["按名称", "按大小", "按日期"];
pub(crate) const UPDATES_CH: [&str; 3] = ["稳定通道", "LTS 通道", "预览通道"];
pub(crate) const POOL_DISK: [&str; 2] = ["SATA 2 · 1 TB", "USB 备份盘"];

const ITEM_H: u16 = 32;
const MENU_PAD: u16 = 6;

/// 打开某个选择框的下拉菜单。
pub(crate) fn open(
    dd_slot: &mut DropdownState,
    id: u8,
    anchor: Rect,
    options: &'static [&'static str],
    selected: u8,
) {
    if options.is_empty() {
        return;
    }
    let max_idx = options.len().saturating_sub(1) as u8;
    *dd_slot = DropdownState {
        open: true,
        id,
        anchor,
        options,
        selected: selected.min(max_idx),
    };
}

/// 关闭当前下拉菜单（返回它之前是否开着）。
pub(crate) fn close(d: &mut Desktop) -> bool {
    let was_open = d.settings_ui.dd.open;
    if was_open {
        d.settings_ui.dd.open = false;
    }
    was_open
}

/// 下拉锚点保存的是未滚动的内容坐标；换成屏幕坐标再算浮层位置/命中。
fn anchor_on_screen(d: &Desktop, anchor: Rect) -> Rect {
    let mut a = anchor;
    a.origin.y.0 = anchor.origin.y.0.saturating_sub(d.settings_scroll);
    a
}

/// 下拉浮层的屏幕矩形：优先向下展开；下面放不下就翻到选择框上方，
/// 左右与上下都夹在设置内容区里，避免被窗口边缘裁掉。
pub(crate) fn menu_rect(d: &Desktop, anchor: Rect, options: &[&str]) -> Rect {
    let main = d.settings_main_rect();
    let anchor = anchor_on_screen(d, anchor);
    let mut text_w = anchor.w.0.saturating_sub(28);
    let mut i = 0usize;
    while i < options.len() {
        let w = (options[i].chars().count() as u16).saturating_mul(8);
        if w > text_w {
            text_w = w;
        }
        i += 1;
    }
    let want_w = text_w.saturating_add(28).max(anchor.w.0);
    let max_w = main.w.0.saturating_sub(16);
    let w = if want_w > max_w { max_w } else { want_w };
    let h = MENU_PAD
        .saturating_mul(2)
        .saturating_add(ITEM_H.saturating_mul(options.len() as u16));
    let min_x = main.origin.x.0.saturating_add(8);
    let max_x = main.origin.x.0.saturating_add(main.w.0.saturating_sub(8 + w));
    let x = if max_x < min_x {
        min_x
    } else {
        anchor.origin.x.0.clamp(min_x, max_x)
    };
    let min_y = main.origin.y.0.saturating_add(6);
    let max_bottom = main.origin.y.0.saturating_add(main.h.0.saturating_sub(6));
    let below = anchor.origin.y.0.saturating_add(anchor.h.0).saturating_add(6);
    let y = if below.saturating_add(h) <= max_bottom {
        below
    } else {
        anchor.origin.y.0.saturating_sub(h.saturating_add(6)).max(min_y)
    };
    rect(x, y, w, h)
}

/// 浮层里第 `i` 项的矩形。
pub(crate) fn item_rect(menu: Rect, i: usize) -> Rect {
    rect(
        menu.origin.x.0.saturating_add(4),
        menu.origin.y.0
            .saturating_add(MENU_PAD)
            .saturating_add(1)
            .saturating_add((i as u16).saturating_mul(ITEM_H)),
        menu.w.0.saturating_sub(8),
        30,
    )
}

/// 指针落在浮层第几项上。
pub(crate) fn item_at(menu: Rect, x: u16, y: u16) -> Option<usize> {
    let top = menu.origin.y.0.saturating_add(MENU_PAD);
    if x < menu.origin.x.0.saturating_add(4)
        || x >= menu.origin.x.0.saturating_add(menu.w.0.saturating_sub(4))
        || y < top
    {
        return None;
    }
    let rel = y - top;
    let idx = (rel / ITEM_H) as usize;
    let item = item_rect(menu, idx);
    if hit(item, x, y) {
        Some(idx)
    } else {
        None
    }
}

/// 点击浮层/锚点时的处理：
/// - 点中选项：回写值、关闭、消费点击并返回 `Some(Update)`；
/// - 点在选择框本身：收起菜单并消费点击；
/// - 点在其他地方：关闭菜单并返回 `None`，让调用方继续处理这次点击（点侧栏可一次生效）。
pub(crate) fn intercept_click(d: &mut Desktop, x: u16, y: u16, c: Rect) -> Option<Update> {
    if !d.settings_ui.dd.open {
        return None;
    }
    let dd = d.settings_ui.dd;
    let menu = menu_rect(d, dd.anchor, dd.options);
    if let Some(idx) = item_at(menu, x, y) {
        close(d);
        apply_choice(d, dd.id, idx);
        return Some(Update::one(c));
    }
    if rect_contains(menu, x, y) {
        return Some(Update::one(c));
    }
    if hit(anchor_on_screen(d, dd.anchor), x, y) {
        close(d);
        return Some(Update::one(c));
    }
    close(d);
    None
}

fn set_u8(dst: &mut u8, pick: usize, max: u8) {
    *dst = pick.min(max as usize) as u8;
}

/// 把下拉选项下标回写到对应设置字段。
fn apply_choice(d: &mut Desktop, id: u8, pick: usize) {
    match id {
        DD_DISPLAY_RES => set_u8(&mut d.settings_ui.display.resolution, pick, 2),
        DD_DISPLAY_SCALE => set_u8(&mut d.settings_ui.display.ui_scale, pick, 2),
        DD_DISPLAY_HZ => set_u8(&mut d.settings_ui.display.refresh_rate, pick, 2),
        DD_DISPLAY_COLOR => set_u8(&mut d.settings_ui.display.color_profile, pick, 2),
        DD_DISPLAY_FONT => set_u8(&mut d.settings_ui.display.system_font, pick, 2),
        DD_SOUND_OUT => set_u8(&mut d.settings_ui.sound.output_device, pick, 3),
        DD_SOUND_IN => set_u8(&mut d.settings_ui.sound.input_device, pick, 1),
        DD_SOUND_ALERT => set_u8(&mut d.settings_ui.sound.alert_sound, pick, 2),
        DD_INPUT_KB => set_u8(&mut d.settings_ui.input.keyboard_layout, pick, 2),
        DD_INPUT_AUTO => set_u8(&mut d.settings_ui.input.autoplay_action, pick, 2),
        DD_NET_PROXY => set_u8(&mut d.settings_ui.network.proxy_mode, pick, 2),
        DD_NET_DNS => set_u8(&mut d.settings_ui.network.dns_mode, pick, 2),
        DD_POWER_MIN => set_u8(&mut d.settings_ui.power.display_off_ac, pick, 2),
        DD_POWER_SLEEP => set_u8(&mut d.settings_ui.power.sleep_battery, pick, 2),
        DD_POWER_LID => set_u8(&mut d.settings_ui.power.lid_action, pick, 2),
        DD_POWER_PBTN => set_u8(&mut d.settings_ui.power.power_button_action, pick, 2),
        DD_APPS_BR => set_u8(&mut d.settings_ui.apps.default_browser, pick, 1),
        DD_APPS_ED => set_u8(&mut d.settings_ui.apps.default_editor, pick, 1),
        DD_APPS_IMG => set_u8(&mut d.settings_ui.apps.default_image, pick, 1),
        DD_APPS_MUS => set_u8(&mut d.settings_ui.apps.default_music, pick, 1),
        DD_TIME_TZ => set_u8(&mut d.settings_ui.time.timezone, pick, 4),
        DD_TIME_DF => set_u8(&mut d.settings_ui.time.date_format, pick, 3),
        DD_TIME_WD => set_u8(&mut d.settings_ui.time.first_weekday, pick, 2),
        DD_TIME_LANG => set_u8(&mut d.settings_ui.time.language, pick, 2),
        DD_TIME_REG => set_u8(&mut d.settings_ui.time.region, pick, 2),
        DD_WIFI_SORT => d.settings_ui.wifi.sort_by_name = pick == 1,
        DD_APPLIST_SORT => set_u8(&mut d.settings_ui.applist.sort, pick, 2),
        DD_UPDATES_CH => set_u8(&mut d.settings_ui.updates.channel, pick, 2),
        DD_POOL_DISK => set_u8(&mut d.settings_ui.pool.disk_choice, pick, 1),
        _ => {}
    }
}