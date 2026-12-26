//! 设置应用的点击命中与状态推进——与 `paint/settings_pages.rs` 共用
//! `settings_layout::SLayout` 的同一套布局推进，保证画在哪里就点哪里。

use crate::apps::settings::settings_sub_parent;
use crate::apps::settings::{
    app_visible, env_row_visible, firewall_rule_visible, APPLIST_APPS, ENV_VARS,
};
use crate::settings_dropdown::*;
use crate::settings_input::*;
use crate::settings_layout::*;
use crate::*;

// 设置滑块拖动 id（0 = 无）。点击时记住轨道和整行矩形，按住移动时即使
// 指针滑出 20px 高的轨道也继续按 x 更新，保证拖动连续不中断。
const SLIDER_BAR_OPACITY: u8 = 1;
const SLIDER_GLASS_STRENGTH: u8 = 2;
const SLIDER_FONT_SIZE: u8 = 3;
const SLIDER_MAIN_VOLUME: u8 = 4;
const SLIDER_BALANCE: u8 = 5;
const SLIDER_INPUT_VOLUME: u8 = 6;
const SLIDER_KEY_DELAY: u8 = 7;
const SLIDER_KEY_SPEED: u8 = 8;
const SLIDER_POINTER_SPEED: u8 = 9;
const SLIDER_CURSOR_SIZE: u8 = 10;

pub(crate) fn settings_click(d: &mut Desktop, x: u16, y: u16) -> Update {
    let c = d.content_rect(App::Settings);
    // 下拉浮层优先：点选项回写并关闭；点别处先收起，再照常处理这次点击。
    let had_dd = d.settings_ui.dd.open;
    let u = if had_dd {
        if let Some(u) = settings_dropdown::intercept_click(d, x, y, c) {
            u
        } else {
            let u = settings_click_inner(d, x, y, c);
            if u.is_empty() {
                Update::one(c)
            } else {
                u
            }
        }
    } else {
        settings_click_inner(d, x, y, c)
    };
    // 任何会重绘设置内容区的点击都视为一次设置状态修订：内核桥接层据此
    // 把完整快照同步到 `kernel::sysctl`（下拉选项回写也走这条路径）。
    if !u.is_empty() {
        d.mark_settings_changed();
    }
    u
}

fn settings_click_inner(d: &mut Desktop, x: u16, y: u16, c: Rect) -> Update {
    // 侧栏全局搜索浮层优先：点结果跳转，点浮层空白只消费事件，不穿透到下方导航/页面。
    if crate::settings_search::overlay_visible(d) {
        if let Some(entry) = crate::settings_search::result_entry_at(d, x, y) {
            crate::settings_search::navigate_entry(d, entry);
            return Update::one(c);
        }
        if crate::settings_search::panel_contains(d, x, y) {
            return Update::one(c);
        }
    }
    // 侧栏搜索框：点击聚焦；非空时点右侧 × 清空但仍保持焦点。
    let sr = d.settings_search_rect();
    if hit(sr, x, y) {
        if !d.settings_ui.inputs.sidebar.is_empty() && hit(search_clear_rect(sr), x, y) {
            d.settings_ui.inputs.sidebar.clear();
        }
        d.settings_ui.inputs.focus(INPUT_SIDEBAR);
        d.settings_ui.dd.open = false;
        return Update::one(c);
    }
    // 侧栏 12 项：点击主页面会回到一级页并复位滚动。
    let mut i = 0usize;
    while i < SETTINGS_NAV.len() {
        if hit(d.settings_tab_rect(i), x, y) {
            d.settings_tab = i as u8;
            d.settings_ui.sub = 0;
            d.settings_scroll = 0;
            d.settings_ui.inputs.blur();
            return Update::one(c);
        }
        i += 1;
    }
    let sub = SettingsSub::from_u8(d.settings_ui.sub);
    // 内容区布局是“滚动偏移为 0”的坐标；把指针 y 加回滚动偏移后再命中。
    // 侧栏固定不动，仍用原始屏幕 y（上面已经处理完）。
    let yc = y.saturating_add(d.settings_scroll);
    if sub != SettingsSub::None {
        let (parent, _, _) = settings_sub_parent(sub);
        let mut l = SLayout::new(d);
        let ptxt = SETTINGS_NAV[parent as usize].2;
        if hit(l.breadcrumb(ptxt), x, yc) {
            d.settings_ui.sub = 0;
            d.settings_tab = parent;
            d.settings_scroll = 0;
            return Update::one(c);
        }
        return sub_click(d, sub, x, yc, c);
    }
    let page = SETTINGS_NAV[d.settings_tab as usize].1;
    match page {
        SettingsPage::Overview => overview_click(d, x, yc, c),
        SettingsPage::Display => display_click(d, x, yc, c),
        SettingsPage::Sound => sound_click(d, x, yc, c),
        SettingsPage::Input => input_click(d, x, yc, c),
        SettingsPage::Network => network_click(d, x, yc, c),
        SettingsPage::Power => power_click(d, x, yc, c),
        SettingsPage::Storage => storage_click(d, x, yc, c),
        SettingsPage::Apps => apps_click(d, x, yc, c),
        SettingsPage::Account => account_click(d, x, yc, c),
        SettingsPage::Time => time_click(d, x, yc, c),
        SettingsPage::Access => access_click(d, x, yc, c),
        SettingsPage::System => system_click(d, x, yc, c),
    }
}

pub(crate) fn settings_scroll_by(d: &mut Desktop, delta: i32) -> bool {
    // 滚轮滚动时收起下拉浮层，免得它停在旧锚点上错位。
    let closed_dd = settings_dropdown::close(d);
    let max_scroll = crate::paint::settings_max_scroll(d);
    let cur = d.settings_scroll as i32;
    // 滚轮方向与真实硬件/QEMU 一致：正增量 = 向下滚（内容上移、offset 增大）。
    let next = (cur + delta.signum() * 64).clamp(0, max_scroll as i32) as u16;
    if next != d.settings_scroll {
        d.settings_scroll = next;
        return true;
    }
    closed_dd
}

fn hit_toggle(row: Rect, x: u16, y: u16) -> bool {
    hit(toggle_rect(row), x, y)
}
fn hit_button(row: Rect, label: &str, x: u16, y: u16) -> bool {
    hit(button_rect(row, label), x, y)
}
fn hit_select(row: Rect, x: u16, y: u16) -> bool {
    hit(select_rect(row), x, y)
}
fn hit_seg(row: Rect, w: u16, x: u16, y: u16) -> bool {
    hit(seg_rect(row, w), x, y)
}
fn hit_slider(row: Rect, x: u16, y: u16) -> bool {
    hit(slider_rect(row), x, y)
}
/// 分段控件点击后落在第几段。
/// 分段控件点击落到第几段（0-based，越界夹到最后一段）。
pub(crate) fn seg_pick(row: Rect, w: u16, n: u16, x: u16) -> usize {
    let r = seg_rect(row, w);
    let rel = x.saturating_sub(r.origin.x.0 + 4);
    let sw = r.w.0.saturating_sub(8) / n.max(1);
    (rel / sw.max(1)).min(n.saturating_sub(1) as u16) as usize
}
/// 滑块点击换算为千分比。
fn slider_pick_rect(r: Rect, x: u16) -> u16 {
    let rel = x.saturating_sub(r.origin.x.0).min(r.w.0) as u32;
    ((rel * 1000) / r.w.0.max(1) as u32) as u16
}

/// 记录一次滑块按下：后续 `on_pointer_move(left_down=true)` 用同一矩形继续算值。
fn start_slider(
    drag: &mut u8,
    track: &mut Rect,
    rowr: &mut Rect,
    id: u8,
    row: Rect,
    x: u16,
) -> u16 {
    *drag = id;
    *track = slider_rect(row);
    *rowr = row;
    slider_pick_rect(*track, x)
}

/// 按拖动 id 写回对应设置项；返回是否真的改变了值。
fn slider_set(d: &mut Desktop, id: u8, r: Rect, x: u16) -> bool {
    let p = slider_pick_rect(r, x);
    let old;
    match id {
        SLIDER_BAR_OPACITY => {
            old = d.settings_ui.display.bar_opacity_permille;
            d.settings_ui.display.bar_opacity_permille = p;
        }
        SLIDER_GLASS_STRENGTH => {
            old = d.settings_ui.display.glass_strength_permille;
            d.settings_ui.display.glass_strength_permille = p;
        }
        SLIDER_FONT_SIZE => {
            old = d.settings_ui.display.font_size_permille;
            d.settings_ui.display.font_size_permille = p;
        }
        SLIDER_MAIN_VOLUME => {
            old = d.settings_ui.sound.main_volume_permille;
            d.settings_ui.sound.main_volume_permille = p;
        }
        SLIDER_BALANCE => {
            old = d.settings_ui.sound.balance_permille;
            d.settings_ui.sound.balance_permille = p;
        }
        SLIDER_INPUT_VOLUME => {
            old = d.settings_ui.sound.input_volume_permille;
            d.settings_ui.sound.input_volume_permille = p;
        }
        SLIDER_KEY_DELAY => {
            old = d.settings_ui.input.key_repeat_delay_permille;
            d.settings_ui.input.key_repeat_delay_permille = p;
        }
        SLIDER_KEY_SPEED => {
            old = d.settings_ui.input.key_repeat_speed_permille;
            d.settings_ui.input.key_repeat_speed_permille = p;
        }
        SLIDER_POINTER_SPEED => {
            old = d.settings_ui.input.pointer_speed_permille;
            d.settings_ui.input.pointer_speed_permille = p;
        }
        SLIDER_CURSOR_SIZE => {
            old = d.settings_ui.access.cursor_size_permille;
            d.settings_ui.access.cursor_size_permille = p;
        }
        _ => return false,
    }
    old != p
}

pub(crate) fn settings_slider_drag_move(d: &mut Desktop, x: u16) -> bool {
    if d.settings_slider_drag == 0 {
        return false;
    }
    let changed = slider_set(d, d.settings_slider_drag, d.settings_slider_track, x);
    if changed {
        d.mark_settings_changed();
    }
    changed
}

fn overview_click(d: &mut Desktop, x: u16, y: u16, c: Rect) -> Update {
    let mut l = SLayout::new(d);
    let _ = l.header();
    let s0 = l.section(&[60, 60, 60, 60]);
    let s1 = l.section(&[60, 60]);
    if hit_toggle(s0.rows[0], x, y) {
        d.settings_overview.file_history = !d.settings_overview.file_history;
        return Update::one(c);
    }
    if hit_button(s0.rows[1], "立即备份", x, y) {
        let secs = d.uptime_secs.unwrap_or(0);
        d.settings_overview.backup_now(((secs / 3600) % 24) as u8, ((secs / 60) % 60) as u8);
        return Update::one(c);
    }
    if hit_button(s1.rows[1], "重建", x, y) {
        d.settings_overview.rebuild_index();
        return Update::one(c);
    }
    Update::none()
}

fn display_click(d: &mut Desktop, x: u16, y: u16, c: Rect) -> Update {
    let mut i = 0usize;
    while i < WALLPAPER_COUNT {
        if hit(d.settings_swatch_rect(i), x, y) {
            if d.wallpaper != i as u8 {
                d.wallpaper = i as u8;
                return Update::full(d.screen_w, d.screen_h);
            }
            return Update::one(c);
        }
        i += 1;
    }
    let mut i = 0usize;
    while i < 4 {
        if hit(d.settings_accent_rect(i), x, y) {
            if d.accent != i as u8 {
                d.accent = i as u8;
                return Update::full(d.screen_w, d.screen_h);
            }
            return Update::one(c);
        }
        i += 1;
    }
    let mut l = SLayout::new(d);
    let _ = l.header();
    let _ = l.block(26);
    let _ = l.block(152 + 12);
    let _ = l.block(26);
    let s1 = rect(l.x, l.y, l.w, 372);
    l.y = l.y.saturating_add(372 + 12);
    let s_disp = l.section(&[60, 60, 60, 60, 60]);
    let s_font = l.section(&[60, 60, 60, 60, 60, 60, 60, 60]);
    let th = rect(s1.origin.x.0 + 1, s1.origin.y.0 + 6, s1.w.0.saturating_sub(2), 60);
    if hit_seg(th, 156, x, y) {
        let pick = seg_pick(th, 156, 2, x);
        d.settings_ui.display.dark = pick == 0;
        return Update::one(c);
    }
    let app_rows = [
        rect(s1.origin.x.0 + 1, s1.origin.y.0 + 6 + 120, s1.w.0 - 2, 60),
        rect(s1.origin.x.0 + 1, s1.origin.y.0 + 6 + 180, s1.w.0 - 2, 60),
        rect(s1.origin.x.0 + 1, s1.origin.y.0 + 6 + 240, s1.w.0 - 2, 60),
    ];
    if hit_slider(app_rows[0], x, y) {
        d.settings_ui.display.bar_opacity_permille = start_slider(
            &mut d.settings_slider_drag,
            &mut d.settings_slider_track,
            &mut d.settings_slider_row,
            SLIDER_BAR_OPACITY,
            app_rows[0],
            x,
        );
        return Update::one(c);
    }
    if hit_slider(app_rows[1], x, y) {
        d.settings_ui.display.glass_strength_permille = start_slider(
            &mut d.settings_slider_drag,
            &mut d.settings_slider_track,
            &mut d.settings_slider_row,
            SLIDER_GLASS_STRENGTH,
            app_rows[1],
            x,
        );
        return Update::one(c);
    }
    if hit_toggle(app_rows[2], x, y) {
        d.settings_ui.display.reduce_transparency = !d.settings_ui.display.reduce_transparency;
        return Update::one(c);
    }
    if hit_select(s_disp.rows[0], x, y) {
        settings_dropdown::open(
            &mut d.settings_ui.dd,
            DD_DISPLAY_RES,
            select_rect(s_disp.rows[0]),
            &DISPLAY_RES,
            d.settings_ui.display.resolution,
        );
        return Update::one(c);
    }
    if hit_select(s_disp.rows[1], x, y) {
        settings_dropdown::open(
            &mut d.settings_ui.dd,
            DD_DISPLAY_SCALE,
            select_rect(s_disp.rows[1]),
            &DISPLAY_SCALE,
            d.settings_ui.display.ui_scale,
        );
        return Update::one(c);
    }
    if hit_select(s_disp.rows[2], x, y) {
        settings_dropdown::open(
            &mut d.settings_ui.dd,
            DD_DISPLAY_HZ,
            select_rect(s_disp.rows[2]),
            &DISPLAY_HZ,
            d.settings_ui.display.refresh_rate,
        );
        return Update::one(c);
    }
    if hit_toggle(s_disp.rows[3], x, y) {
        d.settings_ui.display.night_shift = !d.settings_ui.display.night_shift;
        return Update::one(c);
    }
    if hit_select(s_disp.rows[4], x, y) {
        settings_dropdown::open(
            &mut d.settings_ui.dd,
            DD_DISPLAY_COLOR,
            select_rect(s_disp.rows[4]),
            &DISPLAY_CPROF,
            d.settings_ui.display.color_profile,
        );
        return Update::one(c);
    }
    if hit_select(s_font.rows[0], x, y) {
        settings_dropdown::open(
            &mut d.settings_ui.dd,
            DD_DISPLAY_FONT,
            select_rect(s_font.rows[0]),
            &DISPLAY_FONT,
            d.settings_ui.display.system_font,
        );
        return Update::one(c);
    }
    if hit_slider(s_font.rows[1], x, y) {
        d.settings_ui.display.font_size_permille = start_slider(
            &mut d.settings_slider_drag,
            &mut d.settings_slider_track,
            &mut d.settings_slider_row,
            SLIDER_FONT_SIZE,
            s_font.rows[1],
            x,
        );
        return Update::one(c);
    }
    let mut k = 0usize;
    while k < 4 {
        if hit_seg(s_font.rows[2 + k], 156, x, y) {
            if k == 3 && d.settings_ui.display.taskbar_style != 0 {
                // Dock 位置仅在悬浮 Dock 模式可用。
                return Update::none();
            }
            let pick = seg_pick(s_font.rows[2 + k], 156, if k == 3 { 3 } else { 2 }, x) as u8;
            match k {
                0 => {
                    let changed = d.settings_ui.display.window_button_style != pick;
                    d.settings_ui.display.window_button_style = pick;
                    if changed {
                        // 标题栏三键/左上圆点是窗口级绘制，必须把整个窗口标脏，不能只重绘内容区。
                        let mut u = Update::one(d.win_dirty_rect(App::Settings));
                        u.push(d.content_rect(App::Settings));
                        return u;
                    }
                }
                1 => {
                    d.settings_ui.display.scrollbar_style = pick;
                    // 滚动条风格影响设置、文件、编辑器、监视器窗口正文，整屏重绘最稳妥。
                    return Update::full(d.screen_w, d.screen_h);
                }
                2 => {
                    d.settings_ui.display.taskbar_style = pick;
                    // 任务栏高度/中央应用按钮与 Dock 显隐都变了，整屏重绘并重算工作区。
                    return Update::full(d.screen_w, d.screen_h);
                }
                _ => {
                    d.settings_ui.display.dock_position = pick;
                    return Update::full(d.screen_w, d.screen_h);
                }
            }
            return Update::one(c);
        }
        k += 1;
    }
    if hit_toggle(s_font.rows[6], x, y) {
        if d.settings_ui.display.taskbar_style != 0 {
            return Update::none();
        }
        d.settings_ui.display.dock_autohide = !d.settings_ui.display.dock_autohide;
        return Update::full(d.screen_w, d.screen_h);
    }
    if hit_toggle(s_font.rows[7], x, y) {
        if d.settings_ui.display.taskbar_style != 0 {
            return Update::none();
        }
        d.settings_ui.display.dock_magnify = !d.settings_ui.display.dock_magnify;
        return Update::full(d.screen_w, d.screen_h);
    }
    Update::none()
}

fn sound_click(d: &mut Desktop, x: u16, y: u16, c: Rect) -> Update {
    let mut l = SLayout::new(d);
    let _ = l.header();
    let s0 = l.section(&[60, 60, 52]);
    let s1 = l.section(&[60, 60, 60]);
    let s2 = l.section(&[60, 60, 60]);
    let s = &mut d.settings_ui.sound;
    if hit_select(s0.rows[0], x, y) {
        settings_dropdown::open(
            &mut d.settings_ui.dd,
            DD_SOUND_OUT,
            select_rect(s0.rows[0]),
            &SOUND_OUT,
            s.output_device,
        );
        return Update::one(c);
    }
    if hit_slider(s0.rows[1], x, y) {
        s.main_volume_permille = start_slider(
            &mut d.settings_slider_drag,
            &mut d.settings_slider_track,
            &mut d.settings_slider_row,
            SLIDER_MAIN_VOLUME,
            s0.rows[1],
            x,
        );
        return Update::one(c);
    }
    if hit_slider(s0.rows[2], x, y) {
        s.balance_permille = start_slider(
            &mut d.settings_slider_drag,
            &mut d.settings_slider_track,
            &mut d.settings_slider_row,
            SLIDER_BALANCE,
            s0.rows[2],
            x,
        );
        return Update::one(c);
    }
    if hit_select(s1.rows[0], x, y) {
        settings_dropdown::open(
            &mut d.settings_ui.dd,
            DD_SOUND_IN,
            select_rect(s1.rows[0]),
            &SOUND_IN,
            s.input_device,
        );
        return Update::one(c);
    }
    if hit_slider(s1.rows[1], x, y) {
        s.input_volume_permille = start_slider(
            &mut d.settings_slider_drag,
            &mut d.settings_slider_track,
            &mut d.settings_slider_row,
            SLIDER_INPUT_VOLUME,
            s1.rows[1],
            x,
        );
        return Update::one(c);
    }
    if hit_toggle(s1.rows[2], x, y) {
        s.noise_reduction = !s.noise_reduction;
        return Update::one(c);
    }
    if hit_select(s2.rows[0], x, y) {
        settings_dropdown::open(
            &mut d.settings_ui.dd,
            DD_SOUND_ALERT,
            select_rect(s2.rows[0]),
            &SOUND_ALERT,
            s.alert_sound,
        );
        return Update::one(c);
    }
    if hit_toggle(s2.rows[1], x, y) {
        s.notification_sound = !s.notification_sound;
        return Update::one(c);
    }
    if hit_toggle(s2.rows[2], x, y) {
        s.startup_sound = !s.startup_sound;
        return Update::one(c);
    }
    Update::none()
}

fn input_click(d: &mut Desktop, x: u16, y: u16, c: Rect) -> Update {
    let mut l = SLayout::new(d);
    let _ = l.header();
    let s0 = l.section(&[60, 60, 60]);
    let s1 = l.section(&[60, 60, 60, 60]);
    let s3 = l.section(&[64, 64, 64]);
    let s4 = l.section(&[60]);
    let s = &mut d.settings_ui.input;
    if hit_select(s0.rows[0], x, y) {
        settings_dropdown::open(
            &mut d.settings_ui.dd,
            DD_INPUT_KB,
            select_rect(s0.rows[0]),
            &INPUT_KB,
            s.keyboard_layout,
        );
        return Update::one(c);
    }
    if hit_slider(s0.rows[1], x, y) {
        s.key_repeat_delay_permille = start_slider(
            &mut d.settings_slider_drag,
            &mut d.settings_slider_track,
            &mut d.settings_slider_row,
            SLIDER_KEY_DELAY,
            s0.rows[1],
            x,
        );
        return Update::one(c);
    }
    if hit_slider(s0.rows[2], x, y) {
        s.key_repeat_speed_permille = start_slider(
            &mut d.settings_slider_drag,
            &mut d.settings_slider_track,
            &mut d.settings_slider_row,
            SLIDER_KEY_SPEED,
            s0.rows[2],
            x,
        );
        return Update::one(c);
    }
    if hit_slider(s1.rows[0], x, y) {
        s.pointer_speed_permille = start_slider(
            &mut d.settings_slider_drag,
            &mut d.settings_slider_track,
            &mut d.settings_slider_row,
            SLIDER_POINTER_SPEED,
            s1.rows[0],
            x,
        );
        return Update::one(c);
    }
    if hit_seg(s1.rows[1], 156, x, y) {
        s.primary_button_left = seg_pick(s1.rows[1], 156, 2, x) == 0;
        return Update::one(c);
    }
    if hit_toggle(s1.rows[2], x, y) {
        s.natural_scroll = !s.natural_scroll;
        return Update::one(c);
    }
    if hit_toggle(s1.rows[3], x, y) {
        s.tap_to_click = !s.tap_to_click;
        return Update::one(c);
    }
    if hit_button(s3.rows[0], "设为默认", x, y) || hit_button(s3.rows[1], "弹出", x, y)
        || hit_button(s3.rows[2], "断开", x, y)
    {
        return Update::one(c);
    }
    if hit_select(s4.rows[0], x, y) {
        settings_dropdown::open(
            &mut d.settings_ui.dd,
            DD_INPUT_AUTO,
            select_rect(s4.rows[0]),
            &INPUT_AUTO,
            s.autoplay_action,
        );
        return Update::one(c);
    }
    Update::none()
}

fn network_click(d: &mut Desktop, x: u16, y: u16, c: Rect) -> Update {
    let mut l = SLayout::new(d);
    let _ = l.header();
    let s0 = l.section(&[60, 60, 60, 60]);
    let s1 = l.section(&[60, 60, 60, 60]);
    let s2 = l.section(&[60, 60, 60]);
    let s3 = l.section(&[60, 60]);
    // Wi-Fi 行：右侧“可用网络”按钮在开关左边。
    let wifi = s0.rows[0];
    let t = toggle_rect(wifi);
    let aw = button_width("可用网络");
    let avail = rect(t.origin.x.0.saturating_sub(8 + aw), t.origin.y.0, aw, 26);
    if hit(avail, x, y) {
        d.settings_ui.sub = 1;
        d.settings_scroll = 0;
        return Update::one(c);
    }
    if hit_toggle(s0.rows[0], x, y) {
        d.settings_ui.network.wifi_on = !d.settings_ui.network.wifi_on;
        return Update::one(c);
    }
    if hit_toggle(s0.rows[1], x, y) {
        d.settings_ui.network.ethernet_on = !d.settings_ui.network.ethernet_on;
        return Update::one(c);
    }
    if hit_button(s0.rows[2], "管理 VPN", x, y) {
        d.settings_ui.sub = 2;
        d.settings_scroll = 0;
        return Update::one(c);
    }
    if hit_toggle(s0.rows[3], x, y) {
        d.settings_ui.network.network_sharing_on = !d.settings_ui.network.network_sharing_on;
        return Update::one(c);
    }
    if hit_toggle(s1.rows[0], x, y) {
        d.settings_ui.network.firewall_on = !d.settings_ui.network.firewall_on;
        return Update::one(c);
    }
    if hit_button(s1.rows[1], "管理规则", x, y) {
        d.settings_ui.sub = 3;
        d.settings_scroll = 0;
        return Update::one(c);
    }
    if hit_toggle(s2.rows[0], x, y) {
        d.settings_ui.network.remote_desktop_on = !d.settings_ui.network.remote_desktop_on;
        return Update::one(c);
    }
    if hit_select(s3.rows[0], x, y) {
        settings_dropdown::open(
            &mut d.settings_ui.dd,
            DD_NET_PROXY,
            select_rect(s3.rows[0]),
            &NET_PROXY,
            d.settings_ui.network.proxy_mode,
        );
        return Update::one(c);
    }
    if hit_select(s3.rows[1], x, y) {
        settings_dropdown::open(
            &mut d.settings_ui.dd,
            DD_NET_DNS,
            select_rect(s3.rows[1]),
            &NET_DNS,
            d.settings_ui.network.dns_mode,
        );
        return Update::one(c);
    }
    Update::none()
}

fn power_click(d: &mut Desktop, x: u16, y: u16, c: Rect) -> Update {
    let mut l = SLayout::new(d);
    let _ = l.header();
    let s0 = l.section(&[60, 60]);
    let s1 = l.section(&[60, 60, 60, 60]);
    let s = &mut d.settings_ui.power;
    if hit_seg(s0.rows[0], 180, x, y) {
        s.power_mode = seg_pick(s0.rows[0], 180, 3, x) as u8;
        return Update::one(c);
    }
    if hit_toggle(s0.rows[1], x, y) {
        s.show_battery_percent = !s.show_battery_percent;
        return Update::one(c);
    }
    let mut i = 0usize;
    while i < 4 {
        if hit_select(s1.rows[i], x, y) {
            let anchor = select_rect(s1.rows[i]);
            match i {
                0 => settings_dropdown::open(&mut d.settings_ui.dd, DD_POWER_MIN, anchor, &POWER_MIN, s.display_off_ac),
                1 => settings_dropdown::open(&mut d.settings_ui.dd, DD_POWER_SLEEP, anchor, &POWER_SLEEP, s.sleep_battery),
                2 => settings_dropdown::open(&mut d.settings_ui.dd, DD_POWER_LID, anchor, &POWER_LID, s.lid_action),
                _ => settings_dropdown::open(&mut d.settings_ui.dd, DD_POWER_PBTN, anchor, &POWER_PBTN, s.power_button_action),
            }
            return Update::one(c);
        }
        i += 1;
    }
    Update::none()
}

fn storage_click(d: &mut Desktop, x: u16, y: u16, c: Rect) -> Update {
    let mut l = SLayout::new(d);
    let _ = l.header();
    let _ = l.block(26);
    let _ = l.block(STORAGE_USAGE_H + 12);
    let s1 = l.section(&[60, 60]);
    let s2 = l.section(&[60, 60, 60, 60]);
    let _ = l.section(&[60, 60, 60]);
    if hit_button(s1.rows[0], "管理", x, y) {
        d.settings_ui.sub = 5;
        d.settings_scroll = 0;
        return Update::one(c);
    }
    if hit_toggle(s1.rows[1], x, y) {
        d.settings_ui.storage.storage_sense = !d.settings_ui.storage.storage_sense;
        return Update::one(c);
    }
    if hit_toggle(s2.rows[0], x, y) {
        d.settings_ui.storage.file_history = !d.settings_ui.storage.file_history;
        return Update::one(c);
    }
    if hit_button(s2.rows[1], "立即备份", x, y) {
        d.settings_overview.rebuild_index();
        return Update::one(c);
    }
    if hit_button(s2.rows[2], "管理快照", x, y) {
        d.settings_ui.sub = 5;
        d.settings_scroll = 0;
        return Update::one(c);
    }
    if hit_button(s2.rows[3], "重置系统…", x, y) {
        d.settings_ui.sub = 5;
        d.settings_scroll = 0;
        return Update::one(c);
    }
    Update::none()
}

fn apps_click(d: &mut Desktop, x: u16, y: u16, c: Rect) -> Update {
    let mut l = SLayout::new(d);
    let _ = l.header();
    let s0 = l.section(&[60, 60, 60, 60]);
    let s1 = l.section(&[60, 60, 60, 60, 60]);
    let s2 = l.section(&[60, 60, 60]);
    let s = &mut d.settings_ui.apps;
    let mut i = 0usize;
    while i < 4 {
        if hit_select(s0.rows[i], x, y) {
            let anchor = select_rect(s0.rows[i]);
            match i {
                0 => settings_dropdown::open(&mut d.settings_ui.dd, DD_APPS_BR, anchor, &APPS_BR, s.default_browser),
                1 => settings_dropdown::open(&mut d.settings_ui.dd, DD_APPS_ED, anchor, &APPS_ED, s.default_editor),
                2 => settings_dropdown::open(&mut d.settings_ui.dd, DD_APPS_IMG, anchor, &APPS_IMG, s.default_image),
                _ => settings_dropdown::open(&mut d.settings_ui.dd, DD_APPS_MUS, anchor, &APPS_MUS, s.default_music),
            }
            return Update::one(c);
        }
        i += 1;
    }
    let mut k = 0usize;
    while k < 5 {
        if hit_button(s1.rows[k], "默认项", x, y) {
            d.settings_ui.sub = 6;
            d.settings_scroll = 0;
            return Update::one(c);
        }
        k += 1;
    }
    if hit_toggle(s2.rows[0], x, y) {
        s.restore_windows = !s.restore_windows;
        return Update::one(c);
    }
    if hit_toggle(s2.rows[1], x, y) {
        s.auto_update_apps = !s.auto_update_apps;
        return Update::one(c);
    }
    if hit_toggle(s2.rows[2], x, y) {
        s.app_store_only = !s.app_store_only;
        return Update::one(c);
    }
    Update::none()
}

fn account_click(d: &mut Desktop, x: u16, y: u16, c: Rect) -> Update {
    let mut l = SLayout::new(d);
    let _ = l.header();
    let s0 = l.section(&[62]);
    let s1 = l.section(&[60]);
    let _ = l.section(&[60]);
    let s3 = l.section(&[60, 60]);
    let s4 = l.section(&[60, 60, 60]);
    let s5 = l.section(&[60, 60, 60]);
    if hit_button(s0.rows[0], "管理用户", x, y) {
        d.settings_ui.sub = 4;
        d.settings_scroll = 0;
        return Update::one(c);
    }
    if hit_seg(s1.rows[0], 180, x, y) {
        d.settings_ui.account.login_option = seg_pick(s1.rows[0], 180, 3, x) as u8;
        return Update::one(c);
    }
    if hit_toggle(s3.rows[1], x, y) {
        d.settings_ui.account.use_keychain = !d.settings_ui.account.use_keychain;
        return Update::one(c);
    }
    if hit_toggle(s4.rows[0], x, y) {
        d.settings_ui.account.disk_encryption_on = !d.settings_ui.account.disk_encryption_on;
        return Update::one(c);
    }
    if hit_button(s5.rows[1], "环境变量", x, y) {
        d.settings_ui.sub = 9;
        d.settings_scroll = 0;
        return Update::one(c);
    }
    if hit_button(s5.rows[2], "管理", x, y) {
        d.settings_ui.sub = 6;
        d.settings_scroll = 0;
        return Update::one(c);
    }
    Update::none()
}

fn time_click(d: &mut Desktop, x: u16, y: u16, c: Rect) -> Update {
    let mut l = SLayout::new(d);
    let _ = l.header();
    let s0 = l.section(&[60, 60, 60]);
    let s1 = l.section(&[60, 60, 60, 60]);
    let s2 = l.section(&[60, 60]);
    let s = &mut d.settings_ui.time;
    if hit_toggle(s0.rows[0], x, y) {
        s.auto_time = !s.auto_time;
        return Update::one(c);
    }
    if hit_toggle(s0.rows[1], x, y) {
        s.auto_zone = !s.auto_zone;
        return Update::one(c);
    }
    if hit_select(s0.rows[2], x, y) {
        settings_dropdown::open(
            &mut d.settings_ui.dd,
            DD_TIME_TZ,
            select_rect(s0.rows[2]),
            &TIME_TZ,
            s.timezone,
        );
        return Update::one(c);
    }
    if hit_seg(s1.rows[0], 156, x, y) {
        s.clock_24h = seg_pick(s1.rows[0], 156, 2, x) == 0;
        return Update::one(c);
    }
    if hit_toggle(s1.rows[1], x, y) {
        s.show_seconds = !s.show_seconds;
        return Update::one(c);
    }
    if hit_select(s1.rows[2], x, y) {
        settings_dropdown::open(
            &mut d.settings_ui.dd,
            DD_TIME_DF,
            select_rect(s1.rows[2]),
            &TIME_DF,
            s.date_format,
        );
        return Update::one(c);
    }
    if hit_select(s1.rows[3], x, y) {
        settings_dropdown::open(
            &mut d.settings_ui.dd,
            DD_TIME_WD,
            select_rect(s1.rows[3]),
            &TIME_WD,
            s.first_weekday,
        );
        return Update::one(c);
    }
    if hit_select(s2.rows[0], x, y) {
        settings_dropdown::open(
            &mut d.settings_ui.dd,
            DD_TIME_LANG,
            select_rect(s2.rows[0]),
            &TIME_LANG,
            s.language,
        );
        return Update::one(c);
    }
    if hit_select(s2.rows[1], x, y) {
        settings_dropdown::open(
            &mut d.settings_ui.dd,
            DD_TIME_REG,
            select_rect(s2.rows[1]),
            &TIME_REG,
            s.region,
        );
        return Update::one(c);
    }
    Update::none()
}

fn access_click(d: &mut Desktop, x: u16, y: u16, c: Rect) -> Update {
    let mut l = SLayout::new(d);
    let _ = l.header();
    let s0 = l.section(&[60, 60, 60, 60, 60]);
    let s1 = l.section(&[60, 60, 60]);
    let s2 = l.section(&[60, 60, 60, 60, 60]);
    let s = &mut d.settings_ui.access;
    if hit_toggle(s0.rows[0], x, y) {
        s.reduce_transparency = !s.reduce_transparency;
        return Update::one(c);
    }
    if hit_toggle(s0.rows[1], x, y) {
        s.reduce_motion = !s.reduce_motion;
        return Update::one(c);
    }
    if hit_toggle(s0.rows[2], x, y) {
        s.high_contrast = !s.high_contrast;
        return Update::one(c);
    }
    if hit_seg(s0.rows[3], 180, x, y) {
        s.text_size = seg_pick(s0.rows[3], 180, 3, x) as u8;
        return Update::one(c);
    }
    if hit_slider(s0.rows[4], x, y) {
        s.cursor_size_permille = start_slider(
            &mut d.settings_slider_drag,
            &mut d.settings_slider_track,
            &mut d.settings_slider_row,
            SLIDER_CURSOR_SIZE,
            s0.rows[4],
            x,
        );
        return Update::one(c);
    }
    if hit_toggle(s1.rows[0], x, y) {
        s.mono_audio = !s.mono_audio;
        return Update::one(c);
    }
    if hit_toggle(s1.rows[1], x, y) {
        s.visual_alerts = !s.visual_alerts;
        return Update::one(c);
    }
    if hit_toggle(s1.rows[2], x, y) {
        s.captions = !s.captions;
        return Update::one(c);
    }
    if hit_toggle(s2.rows[0], x, y) {
        s.screen_reader = !s.screen_reader;
        return Update::one(c);
    }
    if hit_toggle(s2.rows[1], x, y) {
        s.sticky_keys = !s.sticky_keys;
        return Update::one(c);
    }
    if hit_toggle(s2.rows[2], x, y) {
        s.slow_keys = !s.slow_keys;
        return Update::one(c);
    }
    if hit_toggle(s2.rows[3], x, y) {
        s.keyboard_nav = !s.keyboard_nav;
        return Update::one(c);
    }
    if hit_seg(s2.rows[4], 180, x, y) {
        s.key_repeat = seg_pick(s2.rows[4], 180, 3, x) as u8;
        return Update::one(c);
    }
    Update::none()
}

fn system_click(d: &mut Desktop, x: u16, y: u16, c: Rect) -> Update {
    let mut l = SLayout::new(d);
    let _ = l.header();
    let s0 = l.section(&[40, 40, 40, 40, 40, 40, 58]);
    let br = s0.rows[6];
    let bw = [112u16, 92, 96, 96];
    let bx = br.origin.x.0 + 16;
    let mut x0 = bx;
    let mut k = 0usize;
    while k < 4 {
        let r = rect(x0, br.origin.y.0 + 14, bw[k], 30);
        if hit(r, x, y) {
            match k {
                2 => {
                    d.settings_ui.sub = 7;
                    d.settings_scroll = 0;
                    return Update::one(c);
                }
                3 => {
                    d.settings_ui.sub = 8;
                    d.settings_scroll = 0;
                    return Update::one(c);
                }
                _ => return Update::one(c),
            }
        }
        x0 = x0.saturating_add(bw[k] + 8);
        k += 1;
    }
    Update::none()
}

// ---------------------------------------------------------------------------
// 二级页面
// ---------------------------------------------------------------------------

fn sub_click(d: &mut Desktop, sub: SettingsSub, x: u16, y: u16, c: Rect) -> Update {
    let mut l = SLayout::new(d);
    let _ = l.breadcrumb(SETTINGS_NAV[settings_sub_parent(sub).0 as usize].2);
    match sub {
        SettingsSub::Wifi => {
            let s0 = l.section(&[60]);
            let s1 = l.section(&[56, 56, 56, 56, 56, 56]);
            let s2 = l.section(&[60, 60, 60]);
            let w = &mut d.settings_ui.wifi;
            if hit_toggle(s0.rows[0], x, y) {
                w.on = !w.on;
                return Update::one(c);
            }
            let mut i = 0usize;
            while i < 6 {
                let row = s1.rows[i];
                let label = if w.connected == i as u8 { "断开" } else { "连接" };
                if hit_button(row, label, x, y) {
                    if w.connected == i as u8 {
                        w.connected = 255;
                    } else {
                        w.connected = i as u8;
                    }
                    return Update::one(c);
                }
                i += 1;
            }
            if hit_toggle(s2.rows[0], x, y) {
                w.auto_join = !w.auto_join;
                return Update::one(c);
            }
            if hit_toggle(s2.rows[1], x, y) {
                w.random_mac = !w.random_mac;
                return Update::one(c);
            }
            if hit_select(s2.rows[2], x, y) {
                settings_dropdown::open(
                    &mut d.settings_ui.dd,
                    DD_WIFI_SORT,
                    select_rect(s2.rows[2]),
                    &WIFI_SORT,
                    if w.sort_by_name { 1 } else { 0 },
                );
                return Update::one(c);
            }
        }
        SettingsSub::Vpn => {
            let s0 = l.section(&[64, 64]);
            let s1 = l.section(&[60]);
            let v = &mut d.settings_ui.vpn;
            let mut i = 0usize;
            while i < 2 {
                let label = if v.connected == i as u8 { "断开" } else { "连接" };
                if hit_button(s0.rows[i], label, x, y) {
                    v.connected = if v.connected == i as u8 { 255 } else { i as u8 };
                    return Update::one(c);
                }
                i += 1;
            }
            if hit_button(s1.rows[0], if v.form_open { "收起" } else { "添加 VPN" }, x, y) {
                v.form_open = !v.form_open;
                return Update::one(c);
            }
            if v.form_open {
                let form = l.block(crate::settings_layout::VPN_FORM_BLOCK_H);
                let card = rect(
                    form.origin.x.0,
                    form.origin.y.0,
                    form.w.0,
                    crate::settings_layout::VPN_FORM_H,
                );
                let fields = vpn_form_field_rects(card);
                if hit(fields[0], x, y) {
                    d.settings_ui.inputs.focus(INPUT_VPN_NAME);
                    return Update::one(c);
                }
                if hit(fields[1], x, y) {
                    d.settings_ui.inputs.blur();
                    v.kind = (v.kind + 1) % 3;
                    return Update::one(c);
                }
                if hit(fields[2], x, y) {
                    d.settings_ui.inputs.focus(INPUT_VPN_SERVER);
                    return Update::one(c);
                }
                let (cancel, save) = crate::settings_layout::vpn_form_rects(card);
                if hit(save, x, y) || hit(cancel, x, y) {
                    v.form_open = false;
                    d.settings_ui.inputs.blur();
                    return Update::one(c);
                }
            }
            let s2 = l.section(&[60]);
            if hit_toggle(s2.rows[0], x, y) {
                v.all_traffic = !v.all_traffic;
                return Update::one(c);
            }
        }
        SettingsSub::Firewall => {
            let s0 = l.section(&[60]);
            let tool = l.block(48);
            let f = &mut d.settings_ui.firewall;
            if hit_toggle(s0.rows[0], x, y) {
                f.on = !f.on;
                return Update::one(c);
            }
            // 工具行：搜索规则 + 分段 全部/入站/出站 + 新建规则按钮。
            let (qsf, seg, add) = firewall_toolbar_rects(tool);
            if hit(qsf, x, y) {
                if !d.settings_ui.inputs.firewall_query.is_empty()
                    && hit(search_clear_rect(qsf), x, y)
                {
                    d.settings_ui.inputs.firewall_query.clear();
                }
                d.settings_ui.inputs.focus(INPUT_FW_QUERY);
                return Update::one(c);
            }
            if hit(add, x, y) {
                f.add_open = !f.add_open;
                d.settings_ui.inputs.blur();
                return Update::one(c);
            }
            if hit(seg, x, y) {
                let rel = x.saturating_sub(seg.origin.x.0);
                f.filter = (rel / (seg.w.0 / 3).max(1)).min(2) as u8;
                d.settings_ui.inputs.blur();
                return Update::one(c);
            }
            if f.add_open {
                let form = l.block(176);
                let fields = firewall_form_field_rects(form);
                if hit(fields[0], x, y) {
                    d.settings_ui.inputs.focus(INPUT_FW_NAME);
                    return Update::one(c);
                }
                if hit(fields[1], x, y) {
                    d.settings_ui.inputs.blur();
                    f.new_dir = (f.new_dir + 1) % 2;
                    return Update::one(c);
                }
                if hit(fields[2], x, y) {
                    d.settings_ui.inputs.blur();
                    f.new_action = (f.new_action + 1) % 2;
                    return Update::one(c);
                }
                if hit(fields[3], x, y) {
                    d.settings_ui.inputs.focus(INPUT_FW_PORT);
                    return Update::one(c);
                }
                let save = rect(form.origin.x.0 + form.w.0 - 16 - 96, form.origin.y.0 + 126, 96, 32);
                if hit(save, x, y) {
                    f.add_open = false;
                    d.settings_ui.inputs.blur();
                    return Update::one(c);
                }
            }
            let mut vis = 0usize;
            let mut i = 0usize;
            while i < 6 {
                if firewall_rule_visible(&d.settings_ui.inputs, f, i) {
                    vis += 1;
                }
                i += 1;
            }
            let rules = l.section(&[56; 6][..vis.max(1)]);
            let mut ri = 0usize;
            let mut i = 0usize;
            while i < 6 {
                if firewall_rule_visible(&d.settings_ui.inputs, f, i) && ri < rules.n {
                    if hit_toggle(rules.rows[ri], x, y) {
                        f.rules_on[i] = !f.rules_on[i];
                        return Update::one(c);
                    }
                    ri += 1;
                }
                i += 1;
            }
            let pol = l.section(&[60, 60]);
            let mut i = 0usize;
            while i < 2 {
                let row = pol.rows[i];
                let b0 = rect(row.origin.x.0 + row.w.0 - 16 - 70 * 2 - 8, row.origin.y.0 + 17, 70, 26);
                let b1 = rect(b0.origin.x.0 + 78, row.origin.y.0 + 17, 70, 26);
                if hit(b0, x, y) {
                    if i == 0 { f.default_in = 0; } else { f.default_out = 0; }
                    return Update::one(c);
                }
                if hit(b1, x, y) {
                    if i == 0 { f.default_in = 1; } else { f.default_out = 1; }
                    return Update::one(c);
                }
                i += 1;
            }
        }
        SettingsSub::Users => {
            let s0 = l.section(&[60, 60]);
            let s1 = l.section(&[64]);
            let s2 = l.section(&[56, 60, 52, 52, 52, 52, 52, 52]);
            let _ = l.block(34);
            let s3 = l.section(&[56, 56, 56]);
            let u = &mut d.settings_ui.users;
            if hit(s0.rows[0], x, y) {
                u.selected = 0;
                return Update::one(c);
            }
            if hit(s0.rows[1], x, y) {
                u.selected = 1;
                return Update::one(c);
            }
            let (name_r, role_r, add_r) = users_add_rects(s1.rows[0]);
            if hit(name_r, x, y) {
                d.settings_ui.inputs.focus(INPUT_USER_NAME);
                return Update::one(c);
            }
            if hit(role_r, x, y) {
                d.settings_ui.inputs.blur();
                d.settings_ui.inputs.users_role = (d.settings_ui.inputs.users_role + 1) % 2;
                return Update::one(c);
            }
            if hit(add_r, x, y) {
                d.settings_ui.inputs.blur();
                d.settings_ui.inputs.users_name.clear();
                return Update::one(c);
            }
            if hit_button(s2.rows[0], "完成", x, y) {
                u.editing = !u.editing;
                return Update::one(c);
            }
            if hit_button(s2.rows[1], "恢复预设", x, y) {
                u.role = 0;
                u.caps = [true, true, true, true, true, false];
                return Update::one(c);
            }
            if hit_seg(s2.rows[1], 180, x, y) {
                u.role = seg_pick(s2.rows[1], 180, 3, x) as u8;
                return Update::one(c);
            }
            let mut i = 0usize;
            while i < 6 {
                if hit_toggle(s2.rows[2 + i], x, y) {
                    u.caps[i] = !u.caps[i];
                    return Update::one(c);
                }
                i += 1;
            }
            if hit_button(s3.rows[0], "查看", x, y) || hit_button(s3.rows[1], "查看", x, y)
                || hit_button(s3.rows[2], "更新", x, y)
            {
                return Update::one(c);
            }
        }
        SettingsSub::Pool => {
            let p = &mut d.settings_ui.pool;
            let n_disks = p.disks;
            let rows: [u16; 4] = [60, 60, 60, 60];
            let s0 = l.section(&rows[..(n_disks as usize + 2).min(4)]);
            let add_btn_row = if n_disks >= 3 { s0.rows[2] } else { s0.rows[3 - 1] };
            let _ = add_btn_row;
            let add_row = s0.rows[(n_disks as usize + 1).min(3)];
            let add = button_rect(add_row, "添加磁盘");
            if hit(add, x, y) && p.disks < 3 {
                p.disks += 1;
                return Update::one(c);
            }
            if hit(pool_disk_select_rect(add_row), x, y) {
                settings_dropdown::open(
                    &mut d.settings_ui.dd,
                    DD_POOL_DISK,
                    pool_disk_select_rect(add_row),
                    &POOL_DISK,
                    p.disk_choice,
                );
                return Update::one(c);
            }
            let n_snap = p.snapshots.min(4);
            let hdr = l.block(44);
            let create = rect(hdr.origin.x.0 + hdr.w.0 - 16 - 108, hdr.origin.y.0 + 6, 108, 30);
            if hit(create, x, y) && p.snapshots < 7 {
                p.snapshots += 1;
                return Update::one(c);
            }
            let snaps = l.section(&[56, 56, 56, 56]);
            let mut i = 0usize;
            while i < n_snap as usize {
                let row = snaps.rows[i];
                let del = button_rect(row, "删除");
                let rb = rect(del.origin.x.0.saturating_sub(8 + 48), del.origin.y.0, 48, 26);
                if hit(del, x, y) && p.snapshots > 0 {
                    p.snapshots -= 1;
                    return Update::one(c);
                }
                if hit(rb, x, y) {
                    return Update::one(c);
                }
                i += 1;
            }
            let s2 = l.section(&[60]);
            if hit_toggle(s2.rows[0], x, y) {
                p.auto_snapshot = !p.auto_snapshot;
                return Update::one(c);
            }
        }
        SettingsSub::Applist => {
            let top = l.block(44);
            let (sf, sort) = applist_toolbar_rects(top);
            let inputs_snap = d.settings_ui.inputs;
            if hit(sf, x, y) {
                if !d.settings_ui.inputs.applist_query.is_empty()
                    && hit(search_clear_rect(sf), x, y)
                {
                    d.settings_ui.inputs.applist_query.clear();
                }
                d.settings_ui.inputs.focus(INPUT_APPLIST);
                return Update::one(c);
            }
            let a = &mut d.settings_ui.applist;
            if hit(sort, x, y) {
                settings_dropdown::open(
                    &mut d.settings_ui.dd,
                    DD_APPLIST_SORT,
                    sort,
                    &APPLIST_SORT,
                    a.sort,
                );
                return Update::one(c);
            }
            let mut live = 0usize;
            let mut i = 0usize;
            while i < APPLIST_APPS.len() {
                if app_visible(&inputs_snap, a, i) {
                    live += 1;
                }
                i += 1;
            }
            let s0 = l.section(&[62, 62, 62, 62][..live.max(1)]);
            let mut ri = 0usize;
            let mut i = 0usize;
            while i < APPLIST_APPS.len() {
                if app_visible(&inputs_snap, a, i) && ri < s0.n {
                    let row = s0.rows[ri];
                    let (perm, un) = applist_action_rects(row, a.confirm_uninstall == i as u8);
                    if hit(perm, x, y) {
                        a.selected = i as u8;
                        return Update::one(c);
                    }
                    if hit(un, x, y) {
                        if a.confirm_uninstall == i as u8 {
                            a.removed |= 1 << i;
                            a.confirm_uninstall = 255;
                        } else {
                            a.confirm_uninstall = i as u8;
                        }
                        return Update::one(c);
                    }
                    ri += 1;
                }
                i += 1;
            }
            let s1 = l.section(&[60, 60, 60, 52]);
            let sel = a.selected as usize;
            if sel < APPLIST_APPS.len() && app_visible(&inputs_snap, a, sel) {
                let mut k = 0usize;
                while k < 3 {
                    if hit_toggle(s1.rows[k], x, y) {
                        a.perm[k] = !a.perm[k];
                        return Update::one(c);
                    }
                    k += 1;
                }
                if hit_button(s1.rows[3], "完成", x, y) {
                    return Update::one(c);
                }
            }
        }
        SettingsSub::Updates => {
            let s0 = l.section(&[92]);
            let _s1 = l.section(&[62, 62, 62, 62]);
            let s2 = l.section(&[60, 60, 60, 60]);
            let u = &mut d.settings_ui.updates;
            if hit_button(s0.rows[0], if u.status == 1 { "检查中…" } else { "检查更新" }, x, y) {
                u.status = if u.status == 2 { 0 } else { 2 };
                return Update::one(c);
            }
            if hit_select(s2.rows[0], x, y) {
                settings_dropdown::open(
                    &mut d.settings_ui.dd,
                    DD_UPDATES_CH,
                    select_rect(s2.rows[0]),
                    &UPDATES_CH,
                    u.channel,
                );
                return Update::one(c);
            }
            let row1 = s2.rows[1];
            let b0 = rect(row1.origin.x.0 + row1.w.0 - 16 - 96 * 2 - 8, row1.origin.y.0 + 17, 96, 26);
            let b1 = rect(b0.origin.x.0 + 104, row1.origin.y.0 + 17, 96, 26);
            if hit(b0, x, y) {
                u.auto_rollback = true;
                return Update::one(c);
            }
            if hit(b1, x, y) {
                u.keep_new = true;
                return Update::one(c);
            }
            if hit_seg(s2.rows[2], 180, x, y) {
                u.snapshot_policy = seg_pick(s2.rows[2], 180, 3, x) as u8;
                return Update::one(c);
            }
        }
        SettingsSub::Trouble => {
            let _s0 = l.section(&[46, 46, 46, 46, 46]);
            let ctl = l.block(72);
            let run = rect(ctl.origin.x.0 + 16, ctl.origin.y.0 + 8, 100, 32);
            let t = &mut d.settings_ui.trouble;
            if hit(run, x, y) {
                t.ran = true;
                return Update::one(c);
            }
            let s1 = l.section(&[52, 52, 52, 52, 52]);
            let _ = s1;
            let _ = l.section(&[40]);
            let reps = l.section(&[58, 58]);
            let mut i = 0usize;
            while i < 2 {
                let label = if t.expanded == i as u8 { "收起" } else { "查看" };
                if hit_button(reps.rows[i], label, x, y) {
                    t.expanded = if t.expanded == i as u8 { 255 } else { i as u8 };
                    return Update::one(c);
                }
                i += 1;
            }
            if t.expanded < 2 {
                let _ = l.block(74);
            }
        }
        SettingsSub::Env => {
            let _ = l.block(38);
            let tool = l.block(44);
            let (seg, sf, newb) = env_toolbar_rects(tool);
            if hit(sf, x, y) {
                if !d.settings_ui.inputs.env_query.is_empty()
                    && hit(search_clear_rect(sf), x, y)
                {
                    d.settings_ui.inputs.env_query.clear();
                }
                d.settings_ui.inputs.focus(INPUT_ENV_QUERY);
                return Update::one(c);
            }
            if hit(newb, x, y) {
                let open = !d.settings_ui.env.form_open;
                d.settings_ui.env.form_open = open;
                d.settings_ui.inputs.blur();
                if open {
                    d.settings_ui.env.edit_idx = 255;
                    d.settings_ui.inputs.env_name.clear();
                    d.settings_ui.inputs.env_value.clear();
                    d.settings_ui.inputs.env_scope_mode = if d.settings_ui.env.scope == 1 { 1 } else { 0 };
                    d.settings_ui.inputs.env_visibility = 0;
                }
                return Update::one(c);
            }
            if hit(seg, x, y) {
                let rel = x.saturating_sub(seg.origin.x.0 + 4);
                let sw = seg.w.0.saturating_sub(8) / 3;
                d.settings_ui.env.scope = (rel / sw.max(1)).min(2) as u8;
                d.settings_ui.inputs.blur();
                return Update::one(c);
            }
            if d.settings_ui.env.form_open {
                let form = l.block(crate::settings_layout::ENV_FORM_BLOCK_H);
                let card = rect(
                    form.origin.x.0,
                    form.origin.y.0,
                    form.w.0,
                    crate::settings_layout::ENV_FORM_H,
                );
                let fields = env_form_field_rects(card);
                if hit(fields[0], x, y) {
                    d.settings_ui.inputs.focus(INPUT_ENV_NAME);
                    return Update::one(c);
                }
                if hit(fields[1], x, y) {
                    d.settings_ui.inputs.blur();
                    d.settings_ui.inputs.env_scope_mode = (d.settings_ui.inputs.env_scope_mode + 1) % 3;
                    return Update::one(c);
                }
                if hit(fields[2], x, y) {
                    d.settings_ui.inputs.focus(INPUT_ENV_VALUE);
                    return Update::one(c);
                }
                if hit(fields[3], x, y) {
                    d.settings_ui.inputs.blur();
                    d.settings_ui.inputs.env_visibility = (d.settings_ui.inputs.env_visibility + 1) % 3;
                    return Update::one(c);
                }
                let (cancel, save) = crate::settings_layout::env_form_button_rects(card);
                if hit(save, x, y) || hit(cancel, x, y) {
                    d.settings_ui.env.form_open = false;
                    d.settings_ui.inputs.blur();
                    return Update::one(c);
                }
            }
            let inputs_snap = d.settings_ui.inputs;
            let mut vis_n = 0usize;
            let mut i = 0usize;
            while i < ENV_VARS.len() {
                if env_row_visible(&inputs_snap, &d.settings_ui.env, i) {
                    vis_n += 1;
                }
                i += 1;
            }
            let s0 = l.section(&[56, 56, 56, 56, 56][..vis_n.max(1)]);
            let mut ri = 0usize;
            let mut i = 0usize;
            while i < ENV_VARS.len() {
                if env_row_visible(&inputs_snap, &d.settings_ui.env, i) && ri < s0.n {
                    let row = s0.rows[ri];
                    let del = button_rect(row, "删除");
                    let ed = rect(del.origin.x.0.saturating_sub(8 + 48), del.origin.y.0, 48, 26);
                    if hit(del, x, y) {
                        d.settings_ui.env.deleted[i] = true;
                        return Update::one(c);
                    }
                    if hit(ed, x, y) {
                        let var = ENV_VARS[i];
                        d.settings_ui.env.edit_idx = i as u8;
                        d.settings_ui.env.form_open = true;
                        d.settings_ui.inputs.env_name.set_str(var.0);
                        d.settings_ui.inputs.env_value.set_str(var.1);
                        d.settings_ui.inputs.env_scope_mode = var.2.min(1);
                        d.settings_ui.inputs.env_visibility = if var.3 { 1 } else { 0 };
                        d.settings_ui.inputs.blur();
                        return Update::one(c);
                    }
                    ri += 1;
                }
                i += 1;
            }
            let s1 = l.section(&[60]);
            if hit_button(s1.rows[0], "复制到剪贴板", x, y) {
                return Update::one(c);
            }
        }
        SettingsSub::None => {}
    }
    Update::none()
}