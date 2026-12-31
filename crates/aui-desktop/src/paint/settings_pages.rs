//! 设置应用页面渲染——按 host-ui `page-*.slint` 的 12 个主页面 + 9 个二级页面
//! 全部实现，视觉对齐深蓝黑主题（`theme.slint`）与第一张参照截图。
//! 布局推进走 `settings_layout::SLayout`，与 `settings_actions` 点击命中共用。

use super::*;
use crate::apps::settings::{
    app_visible, env_row_visible, firewall_rule_visible, settings_sub_parent, APPLIST_APPS,
    APPLIST_SIZE_MB, ENV_VARS, FIREWALL_RULES,
};
use crate::settings_dropdown::*;
use crate::settings_layout::*;

const TILE: u32 = rgb(0x28_31_42);

/// 单行右侧控件。
enum Ctl<'a> {
    None,
    Toggle(bool),
    Button(&'a str),
    Select(&'a str),
    Seg(&'a [&'a str], usize, u16),
    Slider(u16),
    Value(&'a str),
    Ok(&'a str),
    TwoBtn(&'a str, bool, &'a str, bool),
}

struct Row<'a> {
    title: &'a str,
    detail: &'a str,
    ctl: Ctl<'a>,
}

fn row<'a>(title: &'a str, detail: &'a str, ctl: Ctl<'a>) -> Row<'a> {
    Row { title, detail, ctl }
}

fn bottom_of(d: &Desktop) -> u16 {
    let m = d.settings_main_rect();
    m.origin.y.0.saturating_add(m.h.0).saturating_sub(1)
}

fn visible(d: &Desktop, r: Rect) -> bool {
    let m = d.settings_main_rect();
    let y = r.origin.y.0 as i32 - d.settings_scroll as i32;
    y < bottom_of(d) as i32 && y + r.h.0 as i32 > m.origin.y.0 as i32 && r.w.0 > 0
}

/// 卡片可见时返回原矩形；滚动产生的部分遮挡交给绘制目标 `ScrollTarget` 做像素裁剪，
/// 这样卡片滚动到视口边缘时仍保持自己的圆角/描边，而不是在视口边界重新长一个圆角。
fn clip_card(d: &Desktop, r: Rect) -> Option<Rect> {
    if visible(d, r) {
        Some(r)
    } else {
        None
    }
}

fn tile_block<T: PixelTarget>(t: &mut T, d: &Desktop, r: Rect, icon: Icon, title: &str, sub: &str) {
    if !visible(d, r) {
        return;
    }
    draw_tile(t, d, r, icon, title, sub);
}

fn draw_tile<T: PixelTarget>(t: &mut T, d: &Desktop, r: Rect, icon: Icon, title: &str, sub: &str) {
    let tr = rect(r.origin.x.0, r.origin.y.0, 64, 64);
    fill_round(t, tr, 16, accent_rgb(d.accent));
    draw_icon(
        t,
        rect(tr.origin.x.0 + 17, tr.origin.y.0 + 17, 30, 30),
        icon,
        on_accent(d.accent),
        false,
    );
    draw_text_semi(t, tr.origin.x.0 + 80, tr.origin.y.0 + 6, title, C_TX, 2);
    draw_text(t, tr.origin.x.0 + 80, tr.origin.y.0 + 38, sub, C_TX2, 1);
}

fn header<T: PixelTarget>(t: &mut T, d: &Desktop, l: &mut SLayout, icon: Icon, title: &str, sub: &str) {
    let r = l.header();
    tile_block(t, d, r, icon, title, sub);
}

fn breadcrumb<T: PixelTarget>(t: &mut T, d: &Desktop, l: &mut SLayout, parent: &str, cur: &str) {
    let back = l.breadcrumb(parent);
    if !visible(d, back) {
        return;
    }
    d.note_settings_clickable(back);
    let hov = d.hover_is(back);
    if hov {
        fill_round(
            t,
            rect(back.origin.x.0.saturating_sub(7), back.origin.y.0, back.w.0.saturating_add(14), back.h.0),
            7,
            TILE,
        );
    }
    // 左缘与下方卡片对齐（无箭头/额外缩进）；斜杠左右各 8px 等距。
    draw_text(t, back.origin.x.0, back.origin.y.0 + 8, parent, if hov { C_TX } else { C_TX2 }, 1);
    let slash_x = back.origin.x.0 + back.w.0 + 8;
    draw_text(t, slash_x, back.origin.y.0 + 8, "/", C_TX3, 1);
    let cur_x = slash_x + text_w("/", 1) + 8;
    draw_text(t, cur_x, back.origin.y.0 + 8, cur, C_TX, 1);
}

fn section_box<T: PixelTarget>(t: &mut T, d: &Desktop, l: &mut SLayout, title: &str, heights: &[u16]) -> Section {
    let s = l.section(heights);
    if visible(d, s.title) {
        draw_text_semi(t, s.title.origin.x.0 + 6, s.title.origin.y.0 + 7, title, C_TX3, 1);
    }
    if let Some(c) = clip_card(d, s.card) {
        fill_round(t, c, 8, C_CARD);
    }
    s
}

fn link_btn<T: PixelTarget>(t: &mut T, d: &Desktop, r: Rect, label: &str, accent: u8, primary: bool) {
    d.note_settings_clickable(r);
    let (bg, fg, border) = if primary {
        (accent_rgb(accent), on_accent(accent), accent_rgb(accent))
    } else {
        (C_BTN, C_TX, C_LINE)
    };
    fill_round(t, r, 7, bg);
    stroke_round(t, r, 7, 1, border, false);
    draw_text_center(t, r.origin.x.0 + r.w.0 / 2, r.origin.y.0 + (r.h.0.saturating_sub(14)) / 2, label, fg, 1);
}

/// 真实输入框：统一背景/描边、聚焦强调色、占位文字、光标与可选的搜索图标/清除按钮。
fn draw_input_box<T: PixelTarget>(
    t: &mut T,
    d: &Desktop,
    r: Rect,
    id: u8,
    placeholder: &str,
    bg: u32,
    rad: u16,
    search_icon: bool,
    clearable: bool,
) {
    let focus = d.settings_ui.inputs.is_focus(id);
    fill_round(t, r, rad, bg);
    stroke_round(t, r, rad, 1, if focus { C_LINE_FOCUS } else { C_LINE }, false);
    let ty = r.origin.y.0.saturating_add(r.h.0.saturating_sub(14) / 2);
    let mut tx = r.origin.x.0.saturating_add(10);
    if search_icon {
        draw_icon(
            t,
            rect(tx, ty, 14, 14),
            Icon::Search,
            if focus { accent_rgb(d.accent) } else { C_TX3 },
            false,
        );
        tx = tx.saturating_add(22);
    }
    let txt = d.settings_ui.inputs.str_of(id);
    let right = r.origin.x.0 + r.w.0 - if clearable && !txt.is_empty() { 28 } else { 8 };
    if txt.is_empty() {
        draw_text_clipped(t, tx, ty, placeholder, C_TX3, 1, Some(right.max(tx)));
    } else {
        draw_text_clipped(t, tx, ty, txt, C_TX, 1, Some(right.max(tx)));
    }
    if focus {
        let cx = (tx + text_w(txt, 1) + 1).min(right.max(tx));
        blend_rect(t, rect(cx, ty, 2, 14), accent_rgba(d.accent));
    }
    if clearable && !txt.is_empty() {
        let cr = search_clear_rect(r);
        d.note_settings_clickable(cr);
        if d.hover_is(cr) {
            fill_round(t, cr, 4, C_BTN_HOVER);
        }
        draw_icon(
            t,
            rect(cr.origin.x.0 + 6, cr.origin.y.0 + 6, 10, 10),
            Icon::CloseGlyph,
            C_TX2,
            false,
        );
    }
}

/// 真实可点选选择框（点击循环/切换选项）：与输入框同底色，右侧带下拉箭头。
fn draw_choice_box<T: PixelTarget>(t: &mut T, r: Rect, value: &str, bg: u32, rad: u16) {
    fill_round(t, r, rad, bg);
    stroke_round(t, r, rad, 1, C_LINE, false);
    let ty = r.origin.y.0.saturating_add(r.h.0.saturating_sub(14) / 2);
    draw_text_clipped(
        t,
        r.origin.x.0 + 10,
        ty,
        value,
        C_TX,
        1,
        Some(r.origin.x.0 + r.w.0.saturating_sub(24)),
    );
    draw_icon(
        t,
        rect(
            r.origin.x.0 + r.w.0.saturating_sub(18),
            r.origin.y.0.saturating_add(r.h.0.saturating_sub(10) / 2),
            10,
            10,
        ),
        Icon::ChevronDown,
        C_TX3,
        false,
    );
}

fn draw_seg<T: PixelTarget>(t: &mut T, r: Rect, labels: &[&str], selected: usize, accent: u8) {
    fill_round(t, r, 9, C_BG2);
    stroke_round(t, r, 9, 1, C_LINE, false);
    let n = labels.len().max(1) as u16;
    let sw = r.w.0.saturating_sub(8) / n;
    let mut i = 0usize;
    while i < labels.len() {
        let sr = rect(r.origin.x.0 + 4 + sw * i as u16, r.origin.y.0 + 4, sw, r.h.0.saturating_sub(8));
        let sel = i == selected;
        if sel {
            fill_round(t, sr, 5, accent_rgb(accent));
        }
        let col = if sel { on_accent(accent) } else { C_TX2 };
        draw_text_center(t, sr.origin.x.0 + sr.w.0 / 2, sr.origin.y.0 + (sr.h.0.saturating_sub(14)) / 2, labels[i], col, 1);
        i += 1;
    }
}

fn draw_slider<T: PixelTarget>(t: &mut T, r: Rect, permille: u16, accent: u8) {
    let acc = accent_rgb(accent);
    let ty = r.origin.y.0 + r.h.0 / 2;
    fill_round(t, rect(r.origin.x.0, ty.saturating_sub(2), r.w.0, 4), 2, C_BTN);
    let fw = ((r.w.0 as u32 * permille.min(1000) as u32) / 1000).max(2) as u16;
    fill_round(t, rect(r.origin.x.0, ty.saturating_sub(2), fw.min(r.w.0), 4), 2, acc);
    let kx = r.origin.x.0 + (((r.w.0.saturating_sub(14)) as u32 * permille.min(1000) as u32) / 1000) as u16;
    fill_circle(t, kx + 7, ty, 7, acc);
    fill_circle(t, kx + 7, ty, 5, C_WHITE);
}

/// 千分比 → `NN%`（四舍五入，与 host-ui `Math.round(value * 100)` 同口径）。
/// `fmt_u32` 把数字右对齐写在缓冲区尾部，这里必须取 `&b[12 - n..]` 的尾段；
/// 旧实现取的是前面的 NUL 字节，于是滑块右侧只画出了 `%`、没有数字。
fn pct_str(p: u16) -> ([u8; 5], usize) {
    let mut b = [0u8; 12];
    let v = ((p.min(1000) + 5) / 10) as u32;
    let n = fmt_u32(v, &mut b).len();
    let mut s = [0u8; 5];
    s[..n].copy_from_slice(&b[12 - n..12]);
    s[n] = b'%';
    (s, n + 1)
}

fn draw_pct_right<T: PixelTarget>(t: &mut T, right: u16, y: u16, p: u16) {
    let (s, n) = pct_str(p);
    if let Ok(txt) = core::str::from_utf8(&s[..n]) {
        draw_text_right(t, right, y, txt, C_TX2, 1);
    }
}

/// 设置卡片行底分隔线：左右各缩进 16px，与行内容左右边距对齐（1px、`Theme.divider`）。
fn inset_divider<T: PixelTarget>(t: &mut T, r: Rect) {
    if r.w.0 > 32 {
        let dy = r.origin.y.0 + r.h.0.saturating_sub(1);
        blend_rect(
            t,
            rect(r.origin.x.0 + 16, dy, r.w.0 - 32, 1),
            C_DIVIDER,
        );
    }
}

fn row_divider<T: PixelTarget>(t: &mut T, _d: &Desktop, r: Rect) {
    inset_divider(t, r);
}

fn badge<T: PixelTarget>(t: &mut T, right: u16, cy: u16, text: &str, warn: bool, accent: u8) {
    let w = text.chars().count() as u16 * 8 + 18;
    let r = rect(right.saturating_sub(w), cy.saturating_sub(10), w, 20);
    if warn {
        blend_round(t, r, 10, argb(0x2E, 0xF5A524));
        draw_text_center(t, r.origin.x.0 + r.w.0 / 2, r.origin.y.0 + 4, text, C_WARN, 1);
    } else {
        blend_round(t, r, 10, accent_soft(accent));
        draw_text_center(t, r.origin.x.0 + r.w.0 / 2, r.origin.y.0 + 4, text, accent_ink(accent), 1);
    }
}

fn draw_row_ctl<T: PixelTarget>(t: &mut T, d: &Desktop, rowr: Rect, ctl: &Ctl) {
    match ctl {
        Ctl::None => {}
        Ctl::Toggle(on) => {
            d.note_settings_clickable(toggle_rect(rowr));
            toggle_pill(t, toggle_rect(rowr), *on, accent_rgba(d.accent))
        }
        Ctl::Button(label) => link_btn(t, d, button_rect(rowr, label), label, d.accent, false),
        Ctl::Select(val) => {
            let r = select_rect(rowr);
            d.note_settings_clickable(r);
            fill_round(t, r, 7, C_BG3);
            stroke_round(t, r, 7, 1, C_LINE, false);
            draw_text_clipped(t, r.origin.x.0 + 10, r.origin.y.0 + 8, val, C_TX, 1, Some(r.origin.x.0 + r.w.0 - 22));
            draw_icon(t, rect(r.origin.x.0 + r.w.0 - 18, r.origin.y.0 + 9, 10, 10), Icon::ChevronDown, C_TX3, false);
        }
        Ctl::Seg(labels, sel, w) => {
            let r = seg_rect(rowr, *w);
            d.note_settings_clickable(r);
            draw_seg(t, r, labels, *sel, d.accent)
        }
        Ctl::Slider(p) => {
            let r = slider_rect(rowr);
            draw_slider(t, r, *p, d.accent);
            draw_pct_right(t, rowr.origin.x.0 + rowr.w.0.saturating_sub(16), rowr.origin.y.0 + 23, *p);
        }
        Ctl::Value(v) => draw_text_right(t, rowr.origin.x.0 + rowr.w.0 - 16, rowr.origin.y.0 + 23, v, C_TX2, 1),
        Ctl::Ok(v) => draw_text_right(t, rowr.origin.x.0 + rowr.w.0 - 16, rowr.origin.y.0 + 23, v, accent_ink(d.accent), 1),
        Ctl::TwoBtn(a, ok_a, b, ok_b) => {
            let right = rowr.origin.x.0 + rowr.w.0 - 16;
            let w1 = button_width(b);
            let w0 = button_width(a);
            let ry = rowr.origin.y.0 + (rowr.h.0.saturating_sub(26)) / 2;
            let r1 = rect(right.saturating_sub(w1), ry, w1, 26);
            let r0 = rect(r1.origin.x.0.saturating_sub(w0 + 8), ry, w0, 26);
            link_btn(t, d, r0, a, d.accent, *ok_a);
            link_btn(t, d, r1, b, d.accent, *ok_b);
        }
    }
}

fn draw_rows<T: PixelTarget>(t: &mut T, d: &Desktop, sec: &Section, rows: &[Row]) {
    let mut i = 0usize;
    let n = sec.n.min(rows.len());
    while i < n {
        let r = sec.rows[i];
        if !visible(d, r) {
            i += 1;
            continue;
        }
        let desc = &rows[i];
        let ty = if desc.detail.is_empty() { r.origin.y.0 + 18 } else { r.origin.y.0 + 13 };
        let ctl_w = match &desc.ctl {
            Ctl::Toggle(_) => 16 + 44 + 16,
            Ctl::Button(l) => 16 + button_width(l) + 16,
            Ctl::Select(_) => 16 + 148 + 16,
            Ctl::Seg(_, _, w) => 16 + *w + 16,
            Ctl::Slider(_) => 16 + 52 + 160 + 16,
            Ctl::TwoBtn(a, _, b, _) => 16 + button_width(a) + 8 + button_width(b) + 16,
            Ctl::Value(v) | Ctl::Ok(v) => 16 + v.chars().count() as u16 * 8 + 20,
            Ctl::None => 16,
        };
        let max_x = r.origin.x.0 + r.w.0 - ctl_w;
        draw_text_clipped(t, r.origin.x.0 + 16, ty, desc.title, C_TX, 1, Some(max_x));
        if !desc.detail.is_empty() {
            draw_text_clipped(t, r.origin.x.0 + 16, r.origin.y.0 + 31, desc.detail, C_TX3, 1, Some(max_x));
        }
        draw_row_ctl(t, d, r, &desc.ctl);
        if i + 1 < n {
            row_divider(t, d, r);
        }
        i += 1;
    }
}

fn h_of(rows: &[Row], heights: &mut [u16; 12]) -> usize {
    let n = rows.len().min(12);
    let mut i = 0usize;
    while i < n {
        heights[i] = if rows[i].detail.is_empty() { 52 } else { 60 };
        i += 1;
    }
    n
}

fn panel_auto<T: PixelTarget>(t: &mut T, d: &Desktop, l: &mut SLayout, title: &str, rows: &[Row]) {
    let mut hs = [0u16; 12];
    let n = h_of(rows, &mut hs);
    let sec = section_box(t, d, l, title, &hs[..n]);
    draw_rows(t, d, &sec, rows);
}

// ===========================================================================
// 入口
// ===========================================================================

/// 设置内容区的滚动绘制目标：把未滚动的布局坐标整体上移 `scroll` 像素，
/// 并裁剪到主内容矩形。这样内容滚出视口顶部/底部时被精确裁掉，不会画到标题栏或侧栏上，
/// 同时部分可见的卡片/行保持自己的圆角与字形位置（不是把坐标 clamp 到 0 后贴住顶部）。
struct ScrollTarget<'a, T: PixelTarget> {
    inner: &'a mut T,
    clip: Rect,
    scroll: u16,
}

impl<T: PixelTarget> PixelTarget for ScrollTarget<'_, T> {
    fn size(&self) -> (aui_core::Px, aui_core::Px) {
        let (sw, sh) = self.inner.size();
        // 页面布局仍是未滚动坐标：内容滚到屏幕内时，圆角卡片/图标等图元的 y 可能
        // 超过物理屏高（例如存储页“同步与索引”卡片在 y=810，屏幕高 800）。
        // fill_round/blend_round 会用 size().1 截断 y，这里必须给出虚拟高度
        // （屏高 + 当前滚动偏移），实际屏幕裁剪由 fill_span/blend_span 的 clip 完成。
        (sw, aui_core::Px(sh.0.saturating_add(self.scroll)))
    }

    fn fill_span(&mut self, y: u16, x0: u16, x1: u16, rgba: u32) {
        let sy = y as i32 - self.scroll as i32;
        let cy0 = self.clip.origin.y.0 as i32;
        let cy1 = cy0 + self.clip.h.0 as i32;
        if sy < cy0 || sy >= cy1 {
            return;
        }
        let cx0 = self.clip.origin.x.0;
        let cx1 = cx0.saturating_add(self.clip.w.0);
        let a = x0.max(cx0);
        let b = x1.min(cx1);
        if a < b {
            self.inner.fill_span(sy as u16, a, b, rgba);
        }
    }

    fn blend_span(&mut self, y: u16, x0: u16, x1: u16, argb: u32) {
        let sy = y as i32 - self.scroll as i32;
        let cy0 = self.clip.origin.y.0 as i32;
        let cy1 = cy0 + self.clip.h.0 as i32;
        if sy < cy0 || sy >= cy1 {
            return;
        }
        let cx0 = self.clip.origin.x.0;
        let cx1 = cx0.saturating_add(self.clip.w.0);
        let a = x0.max(cx0);
        let b = x1.min(cx1);
        if a < b {
            self.inner.blend_span(sy as u16, a, b, argb);
        }
    }
}

fn paint_page<T: PixelTarget>(d: &Desktop, t: &mut T) -> u16 {
    let sub = SettingsSub::from_u8(d.settings_ui.sub);
    if sub != SettingsSub::None {
        let (parent, ptxt, cur) = settings_sub_parent(sub);
        let mut l = SLayout::new(d);
        breadcrumb(t, d, &mut l, ptxt, cur);
        let page = SETTINGS_NAV[parent as usize].1;
        match sub {
            SettingsSub::Wifi => page_wifi(t, d, &mut l, page),
            SettingsSub::Vpn => page_vpn(t, d, &mut l, page),
            SettingsSub::Firewall => page_firewall(t, d, &mut l, page),
            SettingsSub::Users => page_users(t, d, &mut l, page),
            SettingsSub::Pool => page_pool(t, d, &mut l, page),
            SettingsSub::Applist => page_applist(t, d, &mut l, page),
            SettingsSub::Updates => page_updates(t, d, &mut l, page),
            SettingsSub::Trouble => page_trouble(t, d, &mut l, page),
            SettingsSub::Env => page_env(t, d, &mut l, page),
            SettingsSub::None => {}
        }
        return l.y;
    }
    let page = SETTINGS_NAV[d.settings_tab as usize].1;
    match page {
        SettingsPage::Overview => page_overview(t, d),
        SettingsPage::Display => page_display(t, d),
        SettingsPage::Sound => page_sound(t, d),
        SettingsPage::Input => page_input(t, d),
        SettingsPage::Network => page_network(t, d),
        SettingsPage::Power => page_power(t, d),
        SettingsPage::Storage => page_storage(t, d),
        SettingsPage::Apps => page_apps(t, d),
        SettingsPage::Account => page_account(t, d),
        SettingsPage::Time => page_time(t, d),
        SettingsPage::Access => page_access(t, d),
        SettingsPage::System => page_system(t, d),
    }
}

pub(super) fn paint_content<T: PixelTarget>(d: &Desktop, t: &mut T) -> u16 {
    let m = d.settings_main_rect();
    let bottom = {
        let mut ct = ScrollTarget {
            inner: t,
            clip: m,
            scroll: d.settings_scroll,
        };
        paint_page(d, &mut ct)
    };
    paint_scrollbar(t, d, bottom);
    paint_dropdown(t, d);
    bottom
}

/// 当前页内容总高度（含上下内边距的口径，单位像素，与视口 `main_rect.h` 比较）。
/// `bottom` 是未滚动布局的底部坐标；内容高度与滚动偏移无关。
fn content_height_from(d: &Desktop, bottom: u16) -> u16 {
    let m = d.settings_main_rect();
    bottom.saturating_sub(m.origin.y.0).saturating_add(12)
}

/// 当前页可滚动的最大偏移；内容不足一屏时为 0。
pub(crate) fn max_scroll(d: &Desktop) -> u16 {
    let m = d.settings_main_rect();
    if d.access_page_open() {
        return content_height_from(d, crate::settings_access::Layout::new(d).bottom)
            .saturating_sub(m.h.0);
    }
    let mut target = MeasureTarget {
        w: d.screen_w,
        h: d.screen_h,
    };
    let bottom = paint_content(d, &mut target);
    content_height_from(d, bottom).saturating_sub(m.h.0)
}

/// 只测量布局、不写像素的空目标（滚轮夹取最大滚动距离时用）。
struct MeasureTarget {
    w: u16,
    h: u16,
}

impl PixelTarget for MeasureTarget {
    fn size(&self) -> (aui_core::Px, aui_core::Px) {
        (aui_core::Px(self.w), aui_core::Px(self.h))
    }

    fn fill_span(&mut self, _y: u16, _x0: u16, _x1: u16, _rgba: u32) {}
}

/// host-ui `components/scroll-area.slint`：主内容区右侧覆盖式细滚动条。
/// 可滚动才出现；轨道高 = 视口 - 8，滑块高 = max(24, 轨道 * 视口 / 内容高)，
/// 宽 4、圆角 2，默认白色 15% / 悬停白色 35%，右侧 14px 为悬停热区。
fn paint_scrollbar<T: PixelTarget>(t: &mut T, d: &Desktop, bottom: u16) {
    let m = d.settings_main_rect();
    let content_h = content_height_from(d, bottom);
    if content_h <= m.h.0 || m.h.0 < 8 || m.w.0 < 14 {
        return;
    }
    let track_h = m.h.0.saturating_sub(8);
    let thumb_h = ((track_h as u32 * m.h.0 as u32) / content_h.max(1) as u32)
        .max(24)
        .min(track_h as u32) as u16;
    let max_scroll = content_h.saturating_sub(m.h.0);
    let travel = track_h.saturating_sub(thumb_h);
    let ratio = if max_scroll > 0 {
        ((d.settings_scroll.min(max_scroll) as u32 * travel as u32) / max_scroll as u32) as u16
    } else {
        0
    };
    let hot = d.settings_scroll_hot_rect();
    let hovering = d.hover_is(hot);
    let style = d.settings_ui.display.scrollbar_style.min(1);
    if style == 1 {
        // 系统默认：常显 8px 轨道 + 4px 滑块（悬停更亮）。
        let track = rect(
            m.origin.x.0 + m.w.0.saturating_sub(12),
            m.origin.y.0 + 4,
            8,
            track_h,
        );
        fill_round(t, track, 4, C_BTN);
        let thumb = rect(
            m.origin.x.0 + m.w.0.saturating_sub(10),
            m.origin.y.0 + 4 + ratio,
            4,
            thumb_h,
        );
        blend_round(
            t,
            thumb,
            2,
            argb(if hovering { 0xD8 } else { 0x99 }, rgb(0xFF_FFFF)),
        );
    } else {
        // 苹果式：无轨道浮动细条，靠近右侧热区或滚动后短暂显示。
        if !hovering && !d.scroll_flash_active() {
            return;
        }
        let thumb = rect(
            m.origin.x.0 + m.w.0.saturating_sub(7),
            m.origin.y.0 + 4 + ratio,
            4,
            thumb_h,
        );
        blend_round(
            t,
            thumb,
            2,
            argb(if hovering { 0x80 } else { 0x55 }, rgb(0xFF_FFFF)),
        );
    }
}

/// 画当前展开的下拉浮层——在页面内容之后调用，保证压在所有行与卡片上面。
fn paint_dropdown<T: PixelTarget>(t: &mut T, d: &Desktop) {
    let dd = &d.settings_ui.dd;
    if !dd.open || dd.options.is_empty() {
        return;
    }
    let menu = crate::settings_dropdown::menu_rect(d, dd.anchor, dd.options);
    // 与 host-ui MiniSelect 一致：bg3 底、10px 圆角、1px 描边；不画黑色投影/阴影。
    fill_round(t, menu, 10, C_BG3);
    stroke_round(t, menu, 10, 1, C_LINE, false);
    let mut i = 0usize;
    while i < dd.options.len() {
        let ir = crate::settings_dropdown::item_rect(menu, i);
        d.note_clickable(ir);
        let selected = i == dd.selected as usize;
        let hov = d.hover_is(ir);
        if selected {
            blend_round(t, ir, 6, accent_soft(d.accent));
        } else if hov {
            fill_round(t, ir, 6, C_BTN);
        }
        let fg = if selected || hov { C_TX } else { C_TX2 };
        draw_text_clipped(
            t,
            ir.origin.x.0 + 10,
            ir.origin.y.0 + 8,
            dd.options[i],
            fg,
            1,
            Some(ir.origin.x.0 + ir.w.0.saturating_sub(28)),
        );
        if selected {
            draw_icon(
                t,
                rect(
                    ir.origin.x.0 + ir.w.0.saturating_sub(22),
                    ir.origin.y.0 + 10,
                    10,
                    10,
                ),
                Icon::Check,
                accent_rgb(d.accent),
                false,
            );
        }
        i += 1;
    }
}

// ===========================================================================
// 主页面
// ===========================================================================

fn page_overview<T: PixelTarget>(t: &mut T, d: &Desktop) -> u16 {
    let mut l = SLayout::new(d);
    header(t, d, &mut l, Icon::Grid, "总览", "系统概览与状态");
    let ov = &d.settings_overview;
    let mut tb = [0u8; 40];
    let mut l0 = 0usize;
    push_bytes(&mut tb, &mut l0, "外接硬盘 · 上次 ");
    let (bh, bm) = ov.last_backup_hm();
    let mut hm = [0u8; 12];
    let s = fmt_u32(bh as u32, &mut hm);
    if bh < 10 { push_bytes(&mut tb, &mut l0, "0"); }
    push_bytes(&mut tb, &mut l0, s);
    push_bytes(&mut tb, &mut l0, ":");
    let mut hm2 = [0u8; 12];
    let s2 = fmt_u32(bm as u32, &mut hm2);
    if bm < 10 { push_bytes(&mut tb, &mut l0, "0"); }
    push_bytes(&mut tb, &mut l0, s2);
    let backup = buf_as_str(&tb, l0);
    let mut ib = [0u8; 40];
    let mut i0 = 0usize;
    push_bytes(&mut ib, &mut i0, "已索引 ");
    let mut nb = [0u8; 12];
    let ns = fmt_u32(ov.indexed_items, &mut nb);
    push_bytes(&mut ib, &mut i0, ns);
    push_bytes(&mut ib, &mut i0, " 个项目");
    let idxs = buf_as_str(&ib, i0);
    let rows0 = [
        row("文件历史记录", "每小时备份文档", Ctl::Toggle(ov.file_history)),
        row("备份位置", backup, Ctl::Button("立即备份")),
        row("系统恢复", "保留 7 个,可回滚", Ctl::Button("管理恢复")),
        row("恢复", "重置系统将删除所有个人数据", Ctl::Button("重置系统…")),
    ];
    panel_auto(t, d, &mut l, "存储管理", &rows0);
    let rows1 = [
        row("工作文件夹", "公共文件夹同步", Ctl::Button("设置")),
        row("搜索索引", idxs, Ctl::Button("重建")),
    ];
    panel_auto(t, d, &mut l, "同步与索引", &rows1);
    l.y
}

fn page_display<T: PixelTarget>(t: &mut T, d: &Desktop) -> u16 {
    let mut l = SLayout::new(d);
    header(t, d, &mut l, Icon::Monitor, "显示与外观", "屏幕与外观设置");
    // 桌面壁纸卡片（网格）
    let _ = l.block(26);
    let s0 = d.settings_wallpaper_section();
    if visible(d, s0) {
        draw_text_semi(t, s0.origin.x.0 + 6, s0.origin.y.0 - 19, "桌面壁纸", C_TX3, 1);
        if let Some(c) = clip_card(d, s0) {
            fill_round(t, c, 8, C_CARD);
        }
        let mut k = 0usize;
        while k < WALLPAPER_COUNT {
            let sw = d.settings_swatch_rect(k);
            if visible(d, sw) {
                d.note_settings_clickable(sw);
                let selected = d.wallpaper == k as u8;
                if selected {
                    fill_round(t, sw, 4, accent_rgb(d.accent));
                }
                let inner = if selected { rect(sw.origin.x.0 + 2, sw.origin.y.0 + 2, sw.w.0 - 4, sw.h.0 - 4) } else { sw };
                paint_wallpaper_rect(t, inner, k, if selected { 2 } else { 4 });
                draw_text_center(t, sw.origin.x.0 + sw.w.0 / 2, sw.origin.y.0 + sw.h.0 - 21, WALLPAPER_NAMES[k], C_WHITE, 1);
            }
            k += 1;
        }
        let add = d.settings_swatch_rect(6);
        if visible(d, add) {
            d.note_settings_clickable(add);
            fill_round(t, add, 4, C_BG3);
            stroke_round(t, add, 4, 1, C_LINE, false);
            draw_icon(t, rect(add.origin.x.0 + add.w.0 / 2 - 8, add.origin.y.0 + 10, 16, 16), Icon::Image, C_TX2, false);
            draw_text_center(t, add.origin.x.0 + add.w.0 / 2, add.origin.y.0 + 30, "添加图片", C_TX3, 1);
        }
    }
    l.y = s0.origin.y.0.saturating_add(s0.h.0).saturating_add(12);
    // 外观卡片
    let _ = l.block(26);
    let s1 = d.settings_appearance_section();
    if visible(d, s1) {
        draw_text_semi(t, s1.origin.x.0 + 6, s1.origin.y.0 - 19, "外观", C_TX3, 1);
        if let Some(c) = clip_card(d, s1) {
            fill_round(t, c, 8, C_CARD);
        }
        let row_y = |i: u16| rect(s1.origin.x.0 + 1, s1.origin.y.0 + 6 + i * 60, s1.w.0 - 2, 60);
        let r0 = row_y(0);
        draw_text(t, r0.origin.x.0 + 16, r0.origin.y.0 + 23, "主题", C_TX, 1);
        draw_seg(t, d.settings_theme_seg_rect(), &["深色", "浅色"], if d.settings_ui.display.dark { 0 } else { 1 }, d.accent);
        row_divider(t, d, r0);
        let r1 = row_y(1);
        draw_text(t, r1.origin.x.0 + 16, r1.origin.y.0 + 13, "强调色", C_TX, 1);
        draw_text(t, r1.origin.x.0 + 16, r1.origin.y.0 + 31, "用于选中项、开关与高亮", C_TX3, 1);
        let mut a = 0usize;
        while a < 4 {
            let ar = d.settings_accent_rect(a);
            d.note_settings_clickable(ar);
            let selected = d.accent == a as u8;
            let cx_c = ar.origin.x.0 + 13;
            let cy_c = ar.origin.y.0 + 13;
            if selected {
                stroke_circle(t, cx_c, cy_c, 15, 2, rgb(0xF4_F8_FF));
            }
            fill_circle(t, cx_c, cy_c, 13, rgb(ACCENTS[a].min(0xFF_FFFF)));
            a += 1;
        }
        row_divider(t, d, r1);
        let r2 = row_y(2);
        draw_text(t, r2.origin.x.0 + 16, r2.origin.y.0 + 13, "状态栏透明度", C_TX, 1);
        draw_text(t, r2.origin.x.0 + 16, r2.origin.y.0 + 31, "悬浮 Dock 与顶栏背景的透明程度", C_TX3, 1);
        draw_slider(t, slider_rect(r2), d.settings_ui.display.bar_opacity_permille, d.accent);
        draw_pct_right(t, r2.origin.x.0 + r2.w.0.saturating_sub(16), r2.origin.y.0 + 23, d.settings_ui.display.bar_opacity_permille);
        row_divider(t, d, r2);
        let r3 = row_y(3);
        draw_text(t, r3.origin.x.0 + 16, r3.origin.y.0 + 13, "玻璃效果强度", C_TX, 1);
        draw_text(t, r3.origin.x.0 + 16, r3.origin.y.0 + 31, "窗口与面板的毛玻璃模糊强度", C_TX3, 1);
        draw_slider(t, slider_rect(r3), d.settings_ui.display.glass_strength_permille, d.accent);
        draw_pct_right(t, r3.origin.x.0 + r3.w.0.saturating_sub(16), r3.origin.y.0 + 23, d.settings_ui.display.glass_strength_permille);
        row_divider(t, d, r3);
        let r4 = row_y(4);
        draw_text(t, r4.origin.x.0 + 16, r4.origin.y.0 + 13, "减少透明度", C_TX, 1);
        draw_text(t, r4.origin.x.0 + 16, r4.origin.y.0 + 31, "使用不透明的窗口与面板背景", C_TX3, 1);
        toggle_pill(t, toggle_rect(r4), d.settings_ui.display.reduce_transparency, accent_rgba(d.accent));
        row_divider(t, d, r4);
        let r5 = row_y(5);
        draw_text(t, r5.origin.x.0 + 16, r5.origin.y.0 + 23, "桌面背景", C_TX, 1);
        link_btn(t, d, button_rect(r5, "恢复默认壁纸"), "恢复默认壁纸", d.accent, false);
    }
    l.y = s1.origin.y.0.saturating_add(s1.h.0).saturating_add(12);
    let du = &d.settings_ui.display;
    let rows_d = [
        row("分辨率", "显示器输出的像素尺寸", Ctl::Select(DISPLAY_RES[du.resolution.min(2) as usize])),
        row("界面缩放", "放大窗口、文字与图标", Ctl::Select(DISPLAY_SCALE[du.ui_scale.min(2) as usize])),
        row("刷新率", "支持的动态刷新范围", Ctl::Select(DISPLAY_HZ[du.refresh_rate.min(2) as usize])),
        row("夜间护眼", "降低蓝光，减少夜间用眼疲劳", Ctl::Toggle(du.night_shift)),
        row("颜色配置文件", "影响图像与视频的色彩还原", Ctl::Select(DISPLAY_CPROF[du.color_profile.min(2) as usize])),
    ];
    panel_auto(t, d, &mut l, "显示器", &rows_d);
    let rows_f = [
        row("系统字体", "界面文字使用的字体家族", Ctl::Select(DISPLAY_FONT[du.system_font.min(2) as usize])),
        row("字体大小", "全局文字缩放", Ctl::Slider(du.font_size_permille)),
        row("窗口按钮风格", "左上圆点（macOS 风）或右上三键（Windows 风）", Ctl::Seg(&["左上圆点", "右上三键"], du.window_button_style.min(1) as usize, 156)),
        row("滚动条风格", "覆盖式细滚动条或系统默认", Ctl::Seg(&["苹果式", "系统默认"], du.scrollbar_style.min(1) as usize, 156)),
        row("任务栏模式", "悬浮 Dock 或 Windows 任务栏", Ctl::Seg(&["悬浮 Dock", "Windows"], du.taskbar_style.min(1) as usize, 156)),
        row("Dock 位置", "仅悬浮 Dock 模式可用", Ctl::Seg(&["底部", "左侧", "右侧"], du.dock_position.min(2) as usize, 156)),
        row("自动隐藏 Dock", "鼠标移出后自动收起", Ctl::Toggle(du.dock_autohide)),
        row("Dock 图标放大", "指针悬停时图标放大", Ctl::Toggle(du.dock_magnify)),
    ];
    panel_auto(t, d, &mut l, "字体与任务栏", &rows_f);
    l.y
}

fn page_sound<T: PixelTarget>(t: &mut T, d: &Desktop) -> u16 {
    let mut l = SLayout::new(d);
    header(t, d, &mut l, Icon::Volume, "声音", "音频与提示音");
    let s = &d.settings_ui.sound;
    let r0 = [
        row("输出设备", "选择播放声音的设备", Ctl::Select(SOUND_OUT[s.output_device.min(3) as usize])),
        row("主音量", "所有输出设备的音量", Ctl::Slider(s.main_volume_permille)),
        row("左右平衡", "", Ctl::Slider(s.balance_permille)),
    ];
    panel_auto(t, d, &mut l, "输出", &r0);
    let r1 = [
        row("输入设备", "选择录音使用的麦克风", Ctl::Select(SOUND_IN[s.input_device.min(1) as usize])),
        row("输入音量", "录音与通话的音量", Ctl::Slider(s.input_volume_permille)),
        row("降噪", "抑制环境噪声与回声", Ctl::Toggle(s.noise_reduction)),
    ];
    panel_auto(t, d, &mut l, "输入", &r1);
    let r2 = [
        row("提示音", "系统事件与提示音风格", Ctl::Select(SOUND_ALERT[s.alert_sound.min(2) as usize])),
        row("通知声音", "应用发送通知时播放声音", Ctl::Toggle(s.notification_sound)),
        row("开机声音", "系统启动完成时播放提示音", Ctl::Toggle(s.startup_sound)),
    ];
    panel_auto(t, d, &mut l, "系统提示音", &r2);
    l.y
}

fn page_input<T: PixelTarget>(t: &mut T, d: &Desktop) -> u16 {
    let mut l = SLayout::new(d);
    header(t, d, &mut l, Icon::Sliders, "输入与设备", "键盘、鼠标与设备");
    let s = &d.settings_ui.input;
    let r0 = [
        row("键盘布局", "决定按键映射与输入法", Ctl::Select(INPUT_KB[s.keyboard_layout.min(2) as usize])),
        row("按键重复延迟", "按住按键多久后开始重复", Ctl::Slider(s.key_repeat_delay_permille)),
        row("按键重复速度", "按住按键时字符重复的快慢", Ctl::Slider(s.key_repeat_speed_permille)),
    ];
    panel_auto(t, d, &mut l, "键盘", &r0);
    let r1 = [
        row("指针速度", "鼠标移动的灵敏度", Ctl::Slider(s.pointer_speed_permille)),
        row("主按键", "左键或右键作为主按键", Ctl::Seg(&["左键", "右键"], if s.primary_button_left { 0 } else { 1 }, 156)),
        row("自然滚动", "内容随手指方向滚动", Ctl::Toggle(s.natural_scroll)),
        row("轻点点按", "轻触触摸板即视为单击", Ctl::Toggle(s.tap_to_click)),
    ];
    panel_auto(t, d, &mut l, "鼠标与触摸板", &r1);
    // 已连接设备
    let mut ldev = l.y;
    let _ = &mut ldev;
    let sec = section_box(t, d, &mut l, "已连接设备", &[64, 64, 64]);
    if visible(d, sec.card) {
        let devs = [
            ("HP LaserJet 打印机", "就绪 · 已设为默认", "设为默认"),
            ("USB 存储 32GB", "已挂载 · /mnt/usb", "弹出"),
            ("蓝牙耳机", "已连接 · 电量 78%", "断开"),
        ];
        let mut i = 0usize;
        while i < 3 {
            let r = sec.rows[i];
            if visible(d, r) {
                fill_round(t, rect(r.origin.x.0 + 14, r.origin.y.0 + 16, 32, 32), 8, TILE);
                draw_icon(t, rect(r.origin.x.0 + 23, r.origin.y.0 + 25, 14, 14), Icon::Grid, C_TX2, false);
                draw_text(t, r.origin.x.0 + 58, r.origin.y.0 + 14, devs[i].0, C_TX, 1);
                draw_text(t, r.origin.x.0 + 58, r.origin.y.0 + 34, devs[i].1, C_TX3, 1);
                link_btn(t, d, button_rect(r, devs[i].2), devs[i].2, d.accent, false);
                if i < 2 {
                    inset_divider(t, r);
                }
            }
            i += 1;
        }
    }
    let r2 = [row("插入设备时", "自动播放的处理方式", Ctl::Select(INPUT_AUTO[s.autoplay_action.min(2) as usize]))];
    panel_auto(t, d, &mut l, "自动播放", &r2);
    // 设备管理器
    let sec2 = section_box(t, d, &mut l, "设备管理器", &[30, 30, 30, 30, 30, 30]);
    if visible(d, sec2.card) {
        let items = [
            ("▾ 处理器", "Aurora vCPU × 8"),
            ("   处理器 0", "Aurora vCPU 2.4 GHz"),
            ("▾ 存储控制器", "AHCI · NVMe · virtio-blk"),
            ("▸ 网络适配器", "1 个设备"),
            ("▸ 显示适配器", "1 个设备"),
            ("▸ 输入设备", "键盘 · 鼠标 · 触摸板"),
        ];
        let mut i = 0usize;
        while i < 6 {
            let r = sec2.rows[i];
            if visible(d, r) {
                draw_text(t, r.origin.x.0 + 18, r.origin.y.0 + 8, items[i].0, C_TX, 1);
                draw_text_right(t, r.origin.x.0 + r.w.0 - 16, r.origin.y.0 + 8, items[i].1, C_TX3, 1);
            }
            i += 1;
        }
    }
    l.y
}

fn page_network<T: PixelTarget>(t: &mut T, d: &Desktop) -> u16 {
    let mut l = SLayout::new(d);
    header(t, d, &mut l, Icon::Network, "网络与防火墙", "网络与安全设置");
    let n = &d.settings_ui.network;
    // 连接（Wi-Fi 行带“可用网络”按钮 + 开关）
    let sec = section_box(t, d, &mut l, "连接", &[60, 60, 60, 60]);
    if visible(d, sec.card) {
        let rows = [
            row("Wi-Fi", if n.wifi_on { "Aurora-5G · 信号良好" } else { "已关闭" }, Ctl::None),
            row("以太网", if n.ethernet_on { "已连接 · 1 Gbps" } else { "未连接" }, Ctl::Toggle(n.ethernet_on)),
            row("VPN", "安全连接与配置", Ctl::Button("管理 VPN")),
            row("网络共享", "允许其他设备通过本机上网", Ctl::Toggle(n.network_sharing_on)),
        ];
        let mut i = 0usize;
        while i < 4 {
            let r = sec.rows[i];
            if visible(d, r) {
                draw_text(t, r.origin.x.0 + 16, r.origin.y.0 + 13, rows[i].title, C_TX, 1);
                draw_text(t, r.origin.x.0 + 16, r.origin.y.0 + 31, rows[i].detail, C_TX3, 1);
                if i == 0 {
                    let tr = toggle_rect(r);
                    let aw = button_width("可用网络");
                    let avail = rect(tr.origin.x.0.saturating_sub(8 + aw), tr.origin.y.0, aw, 26);
                    link_btn(t, d, avail, "可用网络", d.accent, false);
                    toggle_pill(t, tr, n.wifi_on, accent_rgba(d.accent));
                } else {
                    draw_row_ctl(t, d, r, &rows[i].ctl);
                }
                if i < 3 {
                    inset_divider(t, r);
                }
            }
            i += 1;
        }
    }
    let r1 = [
        row("防火墙", "默认拒绝入站连接", Ctl::Toggle(n.firewall_on)),
        row("入站规则", "12 条已启用", Ctl::Button("管理规则")),
        row("应用联网权限", "按应用授权网络能力", Ctl::Button("查看")),
        row("阻止的连接", "过去 24 小时 37 次", Ctl::Button("查看日志")),
    ];
    panel_auto(t, d, &mut l, "防火墙", &r1);
    let r2 = [
        row("允许远程连接", "仅限局域网", Ctl::Toggle(n.remote_desktop_on)),
        row("远程应用", "允许从其他设备打开应用", Ctl::Button("管理")),
        row("端口", "远程桌面监听端口", Ctl::Value("3389")),
    ];
    panel_auto(t, d, &mut l, "远程桌面", &r2);
    let r3 = [
        row("代理", "影响系统与应用的网络请求", Ctl::Select(NET_PROXY[n.proxy_mode.min(2) as usize])),
        row("DNS", "域名解析服务器", Ctl::Select(NET_DNS[n.dns_mode.min(2) as usize])),
    ];
    panel_auto(t, d, &mut l, "代理与 DNS", &r3);
    l.y
}

fn page_power<T: PixelTarget>(t: &mut T, d: &Desktop) -> u16 {
    let mut l = SLayout::new(d);
    header(t, d, &mut l, Icon::Power, "电源", "电源管理设置");
    let p = &d.settings_ui.power;
    let r0 = [
        row("模式", "节能降低性能，性能优先响应速度", Ctl::Seg(&["节能", "平衡", "性能"], p.power_mode.min(2) as usize, 180)),
        row("电池百分比", "在状态栏显示剩余电量", Ctl::Toggle(p.show_battery_percent)),
    ];
    panel_auto(t, d, &mut l, "电源模式", &r0);
    let r1 = [
        row("接通电源时关闭显示器", "空闲时自动熄屏", Ctl::Select(POWER_MIN[p.display_off_ac.min(2) as usize])),
        row("使用电池时进入睡眠", "空闲时自动睡眠", Ctl::Select(POWER_SLEEP[p.sleep_battery.min(2) as usize])),
        row("合上盖子时", "笔记本合盖动作", Ctl::Select(POWER_LID[p.lid_action.min(2) as usize])),
        row("按下电源键时", "按下电源键的动作", Ctl::Select(POWER_PBTN[p.power_button_action.min(2) as usize])),
    ];
    panel_auto(t, d, &mut l, "睡眠与关闭", &r1);
    // 电池卡片
    let sec = section_box(t, d, &mut l, "电池", &[112]);
    if visible(d, sec.card) {
        let r = sec.rows[0];
        draw_text(t, r.origin.x.0 + 18, r.origin.y.0 + 16, "82%", C_TX, 2);
        draw_text(t, r.origin.x.0 + 18, r.origin.y.0 + 50, "预计剩余 6 小时 12 分 · 健康度 94%", C_TX3, 1);
        let br = rect(r.origin.x.0 + 18, r.origin.y.0 + 80, r.w.0.saturating_sub(36), 6);
        fill_round(t, br, 3, C_BG3);
        let fw = ((br.w.0 as u32 * 82) / 100) as u16;
        fill_round(t, rect(br.origin.x.0, br.origin.y.0, fw, 6), 3, accent_rgb(d.accent));
    }
    l.y
}

/// 把字节数格式化成一位小数的 KiB/MiB/GiB（纯栈缓冲，无分配）。
fn fmt_byte_size(bytes: u64, out: &mut [u8; 32]) -> &str {
    let mut l = 0usize;
    let mut tmp = [0u8; 12];
    let (unit, suffix) = if bytes >= 1024 * 1024 * 1024 {
        (1024u64 * 1024 * 1024, " GiB")
    } else if bytes >= 1024 * 1024 {
        (1024u64 * 1024, " MiB")
    } else if bytes >= 1024 {
        (1024u64, " KiB")
    } else {
        (1u64, " B")
    };
    let whole = (bytes / unit).min(u64::from(u32::MAX)) as u32;
    push_bytes(out, &mut l, fmt_u32(whole, &mut tmp));
    if unit > 1 {
        let frac = ((bytes % unit) * 10 / unit) as u32;
        push_bytes(out, &mut l, ".");
        push_bytes(out, &mut l, fmt_u32(frac, &mut tmp));
    }
    push_bytes(out, &mut l, suffix);
    buf_as_str(out, l)
}

fn page_storage<T: PixelTarget>(t: &mut T, d: &Desktop) -> u16 {
    let mut l = SLayout::new(d);
    header(t, d, &mut l, Icon::Disk, "存储与备份", "存储与数据管理");
    // 磁盘使用堆叠条——数据来自内核根文件系统真实用量（ADR-811）。
    let _ = l.block(26);
    let c = l.block(STORAGE_USAGE_H);
    if visible(d, c) {
        let si = d.storage_info;
        draw_text_semi(t, c.origin.x.0 + 6, c.origin.y.0 - 19, "磁盘使用", C_TX3, 1);
        if let Some(cc) = clip_card(d, c) {
            fill_round(t, cc, 8, C_CARD);
        }
        let bx = c.origin.x.0 + 16;
        let by = c.origin.y.0 + 18;
        let bw = c.w.0.saturating_sub(32);
        let bh = 14u16;
        fill_round(t, rect(bx, by, bw, bh), 7, C_BG3);
        let used_w = if si.mounted && si.total_bytes > 0 {
            let ratio = (u128::from(si.data_bytes) * u128::from(bw)) / u128::from(si.total_bytes);
            (ratio.min(u128::from(bw)) as u16).max(2)
        } else {
            0
        };
        if used_w > 0 {
            fill_rect(t, rect(bx, by, used_w, bh), accent_rgb(d.accent));
        }
        let mut fb = [0u8; 32];
        let mut fl = 0usize;
        let mut nbuf = [0u8; 12];
        push_bytes(&mut fb, &mut fl, "文件 ");
        push_bytes(&mut fb, &mut fl, fmt_u32(si.files, &mut nbuf));
        let files_s = buf_as_str(&fb, fl);
        let mut db = [0u8; 32];
        let mut dl = 0usize;
        push_bytes(&mut db, &mut dl, "目录 ");
        push_bytes(&mut db, &mut dl, fmt_u32(si.dirs, &mut nbuf));
        let dirs_s = buf_as_str(&db, dl);
        let mut ub = [0u8; 32];
        let used_s = fmt_byte_size(si.data_bytes, &mut ub);
        let mut tb = [0u8; 32];
        let total_s = fmt_byte_size(si.total_bytes, &mut tb);
        draw_text(t, bx, c.origin.y.0 + 46, files_s, C_TX2, 1);
        draw_text(t, bx + 120, c.origin.y.0 + 46, dirs_s, C_TX2, 1);
        draw_text(t, bx + 240, c.origin.y.0 + 46, used_s, C_TX2, 1);
        draw_text(t, bx + 350, c.origin.y.0 + 46, if si.read_only { "只读卷" } else { "可写卷" }, C_TX2, 1);
        let mut lb = [0u8; 80];
        let mut ll = 0usize;
        if si.mounted {
            push_bytes(&mut lb, &mut ll, "FAT32 · 已用 ");
            push_bytes(&mut lb, &mut ll, used_s);
            push_bytes(&mut lb, &mut ll, " / 总容量 ");
            push_bytes(&mut lb, &mut ll, total_s);
            if si.read_only {
                push_bytes(&mut lb, &mut ll, "（只读根卷）");
            } else {
                push_bytes(&mut lb, &mut ll, "（可写卷）");
            }
        } else {
            push_bytes(&mut lb, &mut ll, "未挂载根文件系统");
        }
        draw_text(t, bx, c.origin.y.0 + 72, buf_as_str(&lb, ll), C_TX3, 1);
    }
    l.y = c.origin.y.0.saturating_add(c.h.0).saturating_add(12);
    let st = &d.settings_ui.storage;
    let si = d.storage_info;
    let mut ib = [0u8; 48];
    let mut il = 0usize;
    let mut nbuf = [0u8; 12];
    push_bytes(&mut ib, &mut il, "已索引 ");
    push_bytes(&mut ib, &mut il, fmt_u32(si.files, &mut nbuf));
    push_bytes(&mut ib, &mut il, " 个项目");
    let idx_s = buf_as_str(&ib, il);
    let r1 = [
        row("根文件系统", if si.mounted { "FAT32 · 只读根卷" } else { "未挂载" }, Ctl::Button("管理")),
        row("存储感知", "自动清理临时文件", Ctl::Toggle(st.storage_sense)),
    ];
    panel_auto(t, d, &mut l, "存储池", &r1);
    let r2 = [
        row("文件历史记录", "每小时备份文档", Ctl::Toggle(st.file_history)),
        row("备份位置", "外接硬盘 · 上次 今天 09:12", Ctl::Button("立即备份")),
        row("系统快照", "保留 7 个,可回滚", Ctl::Button("管理快照")),
        row("恢复", "重置系统将删除所有个人数据", Ctl::Button("重置系统…")),
    ];
    panel_auto(t, d, &mut l, "备份与历史", &r2);
    let r3 = [
        row("工作文件夹", "公司文件同步", Ctl::Button("设置")),
        row("搜索索引", idx_s, Ctl::Button("重建")),
        row("同步中心", "3 个同步伙伴", Ctl::Button("查看")),
    ];
    panel_auto(t, d, &mut l, "同步与索引", &r3);
    l.y
}

fn page_apps<T: PixelTarget>(t: &mut T, d: &Desktop) -> u16 {
    let mut l = SLayout::new(d);
    header(t, d, &mut l, Icon::Store, "应用与默认项", "应用与默认设置");
    let a = &d.settings_ui.apps;
    let r0 = [
        row("网页浏览器", "打开网页时默认使用", Ctl::Select(APPS_BR[a.default_browser.min(1) as usize])),
        row("文本文件", "打开 .txt / .md 文件时默认使用", Ctl::Select(APPS_ED[a.default_editor.min(1) as usize])),
        row("图片", "打开图片文件时默认使用", Ctl::Select(APPS_IMG[a.default_image.min(1) as usize])),
        row("音乐", "打开音频文件时默认使用", Ctl::Select(APPS_MUS[a.default_music.min(1) as usize])),
    ];
    panel_auto(t, d, &mut l, "默认应用", &r0);
    // 已安装应用
    let sec = section_box(t, d, &mut l, "已安装应用", &[60, 60, 60, 60, 60]);
    if visible(d, sec.card) {
        let apps = [("文件", "0.9.3 · 系统应用"), ("终端", "0.9.3 · 系统应用"), ("浏览器", "0.9.3 · 系统应用"), ("文本编辑", "0.9.3 · 系统应用"), ("音乐", "0.9.3 · 系统应用")];
        let mut i = 0usize;
        while i < 5 {
            let r = sec.rows[i];
            if visible(d, r) {
                blend_round(t, rect(r.origin.x.0 + 14, r.origin.y.0 + 14, 32, 32), 8, accent_soft(d.accent));
                draw_text_center(t, r.origin.x.0 + 30, r.origin.y.0 + 23, "A", accent_ink(d.accent), 1);
                draw_text(t, r.origin.x.0 + 58, r.origin.y.0 + 13, apps[i].0, C_TX, 1);
                draw_text(t, r.origin.x.0 + 58, r.origin.y.0 + 31, apps[i].1, C_TX3, 1);
                link_btn(t, d, button_rect(r, "默认项"), "默认项", d.accent, false);
                if i < 4 {
                    inset_divider(t, r);
                }
            }
            i += 1;
        }
    }
    let r2 = [
        row("登录后恢复上次打开的窗口", "重新打开上次会话中的应用", Ctl::Toggle(a.restore_windows)),
        row("自动更新应用", "在后台安装应用更新", Ctl::Toggle(a.auto_update_apps)),
        row("仅允许来自软件中心的应用", "阻止侧载或未知来源的应用", Ctl::Toggle(a.app_store_only)),
    ];
    panel_auto(t, d, &mut l, "启动与更新", &r2);
    let b = l.block(44);
    if visible(d, b) {
        let br = rect(b.origin.x.0 + 16, b.origin.y.0 + 6, 140, 32);
        link_btn(t, d, br, "打开软件中心", d.accent, true);
    }
    l.y
}

fn page_account<T: PixelTarget>(t: &mut T, d: &Desktop) -> u16 {
    let mut l = SLayout::new(d);
    header(t, d, &mut l, Icon::Shield, "账户与安全", "账户与隐私设置");
    let a = &d.settings_ui.account;
    let sec = section_box(t, d, &mut l, "我的账户", &[62]);
    if visible(d, sec.card) {
        let r = sec.rows[0];
        fill_circle(t, r.origin.x.0 + 34, r.origin.y.0 + 31, 18, accent_rgb(d.accent));
        draw_text_center(t, r.origin.x.0 + 34, r.origin.y.0 + 24, "X", on_accent(d.accent), 1);
        draw_text(t, r.origin.x.0 + 62, r.origin.y.0 + 12, "xiao", C_TX, 1);
        draw_text(t, r.origin.x.0 + 62, r.origin.y.0 + 30, "管理员 · 本地账户", C_TX3, 1);
        link_btn(t, d, button_rect(r, "管理用户"), "管理用户", d.accent, false);
    }
    let r1 = [row("登录选项", "验证身份的方式", Ctl::Seg(&["密码", "PIN", "指纹"], a.login_option.min(2) as usize, 180))];
    panel_auto(t, d, &mut l, "登录选项", &r1);
    let r2 = [row("修改密码", "上次修改 30 天前", Ctl::Button("修改"))];
    panel_auto(t, d, &mut l, "密码", &r2);
    let r3 = [
        row("已保存的凭据", "14 项", Ctl::Button("管理")),
        row("使用系统密钥链", "由硬件安全模块保护", Ctl::Toggle(a.use_keychain)),
    ];
    panel_auto(t, d, &mut l, "凭据管理器", &r3);
    let r4 = [
        row("系统盘加密", "AuroraFS · 已加密 (AES-256)", Ctl::Toggle(a.disk_encryption_on)),
        row("恢复密钥", "未备份 · 建议立即备份", Ctl::Button("备份密钥")),
        row("U 盘加密", "加密可移动存储设备", Ctl::Button("加密…")),
    ];
    panel_auto(t, d, &mut l, "磁盘加密", &r4);
    let r5 = [
        row("安全启动", "固件验签 · 已启用", Ctl::Ok("已启用")),
        row("权限审计", "最近 24 小时 0 次拒绝", Ctl::Button("环境变量")),
        row("应用权限", "按应用授权文件与设备", Ctl::Button("管理")),
    ];
    panel_auto(t, d, &mut l, "安全与维护", &r5);
    l.y
}

fn page_time<T: PixelTarget>(t: &mut T, d: &Desktop) -> u16 {
    let mut l = SLayout::new(d);
    header(t, d, &mut l, Icon::Calendar, "时间与区域", "时间与区域设置");
    let s = &d.settings_ui.time;
    let r0 = [
        row("自动设置时间", "通过网络时间服务同步", Ctl::Toggle(s.auto_time)),
        row("自动设置时区", "根据网络位置自动选择时区", Ctl::Toggle(s.auto_zone)),
        row("时区", "系统当前使用的时区", Ctl::Select(TIME_TZ[s.timezone.min(4) as usize])),
    ];
    panel_auto(t, d, &mut l, "日期与时间", &r0);
    let r1 = [
        row("时间制式", "24 小时或 12 小时显示", Ctl::Seg(&["24 小时", "12 小时"], if s.clock_24h { 0 } else { 1 }, 156)),
        row("显示秒", "在状态栏时钟显示秒数", Ctl::Toggle(s.show_seconds)),
        row("日期格式", "日期在文件管理器与状态栏中的显示方式", Ctl::Select(TIME_DF[s.date_format.min(3) as usize])),
        row("每周第一天", "日历每周的起始日", Ctl::Select(TIME_WD[s.first_weekday.min(2) as usize])),
    ];
    panel_auto(t, d, &mut l, "显示格式", &r1);
    let r2 = [
        row("系统语言", "界面文字使用的语言", Ctl::Select(TIME_LANG[s.language.min(2) as usize])),
        row("区域格式", "数字、货币与日期的区域习惯", Ctl::Select(TIME_REG[s.region.min(2) as usize])),
    ];
    panel_auto(t, d, &mut l, "语言与区域", &r2);
    l.y
}

/// 本页只用填充与混色图元。字体、图标和控件都通过同一变换，再由 ScrollTarget 裁剪。
struct AccessTarget<'a, T> {
    inner: &'a mut T,
    scale: crate::settings_access::Scale,
    width: u16,
}

impl<T: PixelTarget> PixelTarget for AccessTarget<'_, T> {
    fn size(&self) -> (Px, Px) {
        (Px(self.width), Px(u16::MAX))
    }

    fn fill_span(&mut self, y: u16, x0: u16, x1: u16, color: u32) {
        let s = self.scale;
        for line in s.y(y)..s.y(y.saturating_add(1)) {
            self.inner.fill_span(line, s.x(x0), s.x(x1.min(self.width)), color);
        }
    }

    fn blend_span(&mut self, y: u16, x0: u16, x1: u16, color: u32) {
        let s = self.scale;
        for line in s.y(y)..s.y(y.saturating_add(1)) {
            self.inner.blend_span(line, s.x(x0), s.x(x1.min(self.width)), color);
        }
    }
}

fn page_access<T: PixelTarget>(t: &mut T, d: &Desktop) -> u16 {
    use crate::settings_access::{AccessValue, Layout, GROUPS};
    let layout = Layout::new(d);
    let scale = layout.scale;
    let t = &mut AccessTarget { inner: t, scale, width: layout.header.w.0 };
    if visible(d, scale.map(layout.header)) {
        draw_tile(t, d, layout.header, Icon::Accessibility, "辅助功能", "无障碍与辅助功能");
    }
    let focus = d.access_active().then_some(d.access_focus).flatten();
    for (group, sec) in GROUPS.iter().zip(&layout.sections) {
        if visible(d, scale.map(sec.title)) {
            draw_text_semi(t, sec.title.origin.x.0 + 6, sec.title.origin.y.0 + 7, group.label, C_TX3, 1);
        }
        if !visible(d, scale.map(sec.card)) {
            continue;
        }
        fill_round(t, sec.card, 8, C_CARD);
        for (i, item) in group.items.iter().enumerate() {
            let r = sec.rows[i];
            if !visible(d, scale.map(r)) {
                continue;
            }
            let control = item.control(r);
            let max_x = Some(control.origin.x.0.saturating_sub(16));
            draw_text_clipped(t, r.origin.x.0 + 16, r.origin.y.0 + 13, item.label, C_TX, 1, max_x);
            draw_text_clipped(t, r.origin.x.0 + 16, r.origin.y.0 + 31, item.hint, C_TX3, 1, max_x);
            d.note_settings_clickable(scale.map(control));
            match item.value(d.settings_ui.access) {
                AccessValue::Toggle(on) => toggle_pill(t, control, on, accent_rgba(d.accent)),
                AccessValue::Choice(labels, selected) => draw_seg(t, control, labels, selected as usize, d.accent),
                AccessValue::Slider(value) => {
                    draw_slider(t, control, value, d.accent);
                    draw_pct_right(t, r.origin.x.0 + r.w.0.saturating_sub(16), r.origin.y.0 + 23, value);
                }
            }
            if focus == Some(item.id) {
                let ring = rect(control.origin.x.0.saturating_sub(4), control.origin.y.0 - 4,
                    control.w.0 + 8, control.h.0 + 8);
                stroke_round(t, ring, 9, 2, accent_ink(d.accent), false);
            }
            if i + 1 < sec.n {
                row_divider(t, d, r);
            }
        }
    }
    layout.bottom
}

fn page_system<T: PixelTarget>(t: &mut T, d: &Desktop) -> u16 {
    let mut l = SLayout::new(d);
    header(t, d, &mut l, Icon::Info, "系统与诊断", "设备信息与维护");
    let sec = section_box(t, d, &mut l, "设备信息", &[40, 40, 40, 40, 40, 40, 58]);
    if visible(d, sec.card) {
        // 处理器/内存来自内核 `sysctl` 桥接回填的真实帧账本与在线 CPU 数；
        // 宿主机测试或首帧尚未回填时使用设计稿占位值（`SystemInfo::design_default`）。
        let info = d.system_info;
        let mut nbuf = [0u8; 12];
        let mut cbuf = [0u8; 24];
        let mut clen = 0usize;
        push_bytes(&mut cbuf, &mut clen, fmt_u32(u32::from(info.cpu_cores), &mut nbuf));
        push_bytes(&mut cbuf, &mut clen, " 核 vCPU");
        let cpu_s = buf_as_str(&cbuf, clen);
        let mut mbuf = [0u8; 56];
        let mut mlen = 0usize;
        push_bytes(&mut mbuf, &mut mlen, fmt_u32(info.mem_total_mib, &mut nbuf));
        push_bytes(&mut mbuf, &mut mlen, " MiB · 可用 ");
        push_bytes(&mut mbuf, &mut mlen, fmt_u32(info.mem_free_mib, &mut nbuf));
        push_bytes(&mut mbuf, &mut mlen, " MiB");
        let mem_s = buf_as_str(&mbuf, mlen);
        let si = d.storage_info;
        let mut dbuf = [0u8; 48];
        let mut dlen = 0usize;
        let mut sbuf = [0u8; 32];
        if si.mounted {
            push_bytes(&mut dbuf, &mut dlen, "FAT32 · ");
            push_bytes(&mut dbuf, &mut dlen, fmt_byte_size(si.total_bytes, &mut sbuf));
            push_bytes(&mut dbuf, &mut dlen, if si.read_only { " · 只读根卷" } else { " · 可写卷" });
        } else {
            push_bytes(&mut dbuf, &mut dlen, "未挂载");
        }
        let disk_s = buf_as_str(&dbuf, dlen);
        let kv = [
            ("设备名称", "aurora-desktop"),
            ("系统版本", "Aurora 0.9.3"),
            ("内核", "aurora-kernel · x86_64"),
            ("处理器", cpu_s),
            ("内存", mem_s),
            ("系统盘", disk_s),
        ];
        let mut i = 0usize;
        while i < 6 {
            let r = sec.rows[i];
            if visible(d, r) {
                draw_text(t, r.origin.x.0 + 16, r.origin.y.0 + 12, kv[i].0, C_TX2, 1);
                draw_text_right(t, r.origin.x.0 + r.w.0 - 16, r.origin.y.0 + 12, kv[i].1, C_TX, 1);
                if i < 5 {
                    inset_divider(t, r);
                }
            }
            i += 1;
        }
        let br = sec.rows[6];
        if visible(d, br) {
            let bw = [112u16, 92, 96, 96];
            let labels = ["首次启动向导", "恢复环境", "系统更新", "故障诊断"];
            let mut x0 = br.origin.x.0 + 16;
            let mut k = 0usize;
            while k < 4 {
                let r = rect(x0, br.origin.y.0 + 14, bw[k], 30);
                link_btn(t, d, r, labels[k], d.accent, k == 2);
                x0 = x0.saturating_add(bw[k] + 8);
                k += 1;
            }
        }
    }
    let _ = tab_runtime(t, d, &mut l);
    l.y
}

fn tab_runtime<T: PixelTarget>(_t: &mut T, _d: &Desktop, l: &mut SLayout) -> bool {
    let _ = l;
    false
}

// ===========================================================================
// 二级页面
// ===========================================================================

fn page_wifi<T: PixelTarget>(t: &mut T, d: &Desktop, l: &mut SLayout, _parent: SettingsPage) {
    let w = &d.settings_ui.wifi;
    let r0 = [row("Wi-Fi", if w.on { "已开启 · 找到 6 个网络" } else { "已关闭 · 所有无线网络不可用" }, Ctl::Toggle(w.on))];
    panel_auto(t, d, l, "无线网卡", &r0);
    let sec = section_box(t, d, l, "可用网络", &[56, 56, 56, 56, 56, 56]);
    if visible(d, sec.card) {
        let nets = [
            ("Aurora-5G", "WPA3 · 信号良好", 4u16, true),
            ("Office-Guest", "WPA2", 3, false),
            ("CMCC-Home", "WPA2", 3, false),
            ("TP-LINK_8F2A", "WPA2", 2, false),
            ("Starbucks_WiFi", "开放网络 · 无加密", 2, false),
            ("iPhone-Hotspot", "WPA3", 1, false),
        ];
        let mut i = 0usize;
        while i < 6 {
            let r = sec.rows[i];
            if visible(d, r) {
                if w.connected == i as u8 {
                    blend_round(t, rect(r.origin.x.0 + 6, r.origin.y.0 + 4, r.w.0 - 12, r.h.0 - 8), 6, accent_soft(d.accent));
                }
                let title_col = if w.on { C_TX } else { C_TX3 };
                draw_text(t, r.origin.x.0 + 16, r.origin.y.0 + 12, nets[i].0, title_col, 1);
                let detail = if w.connected == i as u8 { "已连接 · WPA3" } else { nets[i].1 };
                draw_text(t, r.origin.x.0 + 16, r.origin.y.0 + 31, detail, if w.connected == i as u8 { accent_ink(d.accent) } else { C_TX3 }, 1);
                // 4 格信号柱
                let bx = r.origin.x.0 + r.w.0.saturating_sub(16 + 118 + 46);
                let mut k = 0usize;
                while k < 4 {
                    let bh = 4 + k as u16 * 3;
                    let col = if k < nets[i].2 as usize && w.on { C_TX2 } else { C_BTN };
                    fill_round(t, rect(bx + k as u16 * 5, r.origin.y.0 + 32 - bh, 3, bh), 1, col);
                    k += 1;
                }
                let label = if w.connected == i as u8 { "断开" } else { "连接" };
                link_btn(t, d, button_rect(r, label), label, d.accent, w.connected != i as u8);
                if i < 5 {
                    inset_divider(t, r);
                }
            }
            i += 1;
        }
    }
    let r2 = [
        row("自动连接已知网络", "在范围内时自动连接", Ctl::Toggle(w.auto_join)),
        row("随机硬件地址", "连接时使用随机 MAC，保护隐私", Ctl::Toggle(w.random_mac)),
        row("已保存的网络", "12 个 · 按最近使用排序", Ctl::Select(WIFI_SORT[if w.sort_by_name { 1 } else { 0 }])),
    ];
    panel_auto(t, d, l, "连接偏好", &r2);
}

fn page_vpn<T: PixelTarget>(t: &mut T, d: &Desktop, l: &mut SLayout, _parent: SettingsPage) {
    let v = &d.settings_ui.vpn;
    let sec = section_box(t, d, l, "已添加的 VPN", &[64, 64]);
    if visible(d, sec.card) {
        let profs = [("公司内网", "WireGuard · vpn.example.com"), ("家庭服务器", "OpenVPN · home.example.net")];
        let mut i = 0usize;
        while i < 2 {
            let r = sec.rows[i];
            if visible(d, r) {
                blend_round(t, rect(r.origin.x.0 + 14, r.origin.y.0 + 16, 32, 32), 8, accent_soft(d.accent));
                draw_text_center(t, r.origin.x.0 + 30, r.origin.y.0 + 25, "V", accent_ink(d.accent), 1);
                draw_text(t, r.origin.x.0 + 58, r.origin.y.0 + 13, profs[i].0, C_TX, 1);
                let mut dt = [0u8; 48];
                let mut dl = 0usize;
                push_bytes(&mut dt, &mut dl, profs[i].1);
                if v.connected == i as u8 {
                    push_bytes(&mut dt, &mut dl, " · 已连接");
                }
                draw_text(t, r.origin.x.0 + 58, r.origin.y.0 + 33, buf_as_str(&dt, dl), C_TX3, 1);
                let label = if v.connected == i as u8 { "断开" } else { "连接" };
                link_btn(t, d, button_rect(r, label), label, d.accent, v.connected != i as u8);
                if i == 0 {
                    inset_divider(t, r);
                }
            }
            i += 1;
        }
    }
    let s1 = section_box(t, d, l, "添加 VPN 连接", &[60]);
    if visible(d, s1.card) {
        let r = s1.rows[0];
        draw_text(t, r.origin.x.0 + 16, r.origin.y.0 + 13, "新的 VPN 连接", C_TX, 1);
        draw_text(t, r.origin.x.0 + 16, r.origin.y.0 + 31, "WireGuard / OpenVPN / IKEv2", C_TX3, 1);
        let label = if v.form_open { "收起" } else { "添加 VPN" };
        link_btn(t, d, button_rect(r, label), label, d.accent, false);
    }
    if v.form_open {
        let form = l.block(crate::settings_layout::VPN_FORM_BLOCK_H);
        let inner = rect(
            form.origin.x.0,
            form.origin.y.0,
            form.w.0,
            crate::settings_layout::VPN_FORM_H,
        );
        if visible(d, inner) {
            fill_round(t, inner, 8, C_CARD);
            let fields = vpn_form_field_rects(inner);
            let labels = ["名称", "类型", "服务器地址"];
            let vpn_types = ["WireGuard", "OpenVPN", "IKEv2"];
            let mut i = 0usize;
            while i < 3 {
                let y = inner.origin.y.0 + 12 + i as u16 * 44;
                draw_text(t, inner.origin.x.0 + 16, y + 10, labels[i], C_TX2, 1);
                match i {
                    0 => draw_input_box(
                        t,
                        d,
                        fields[0],
                        INPUT_VPN_NAME,
                        "名称",
                        C_BG2,
                        7,
                        false,
                        false,
                    ),
                    1 => draw_choice_box(
                        t,
                        fields[1],
                        vpn_types[v.kind.min(2) as usize],
                        C_BG2,
                        7,
                    ),
                    _ => draw_input_box(
                        t,
                        d,
                        fields[2],
                        INPUT_VPN_SERVER,
                        "服务器地址，例如 vpn.example.com",
                        C_BG2,
                        7,
                        false,
                        false,
                    ),
                }
                i += 1;
            }
            let (cancel, save) = crate::settings_layout::vpn_form_rects(inner);
            link_btn(t, d, cancel, "取消", d.accent, false);
            link_btn(t, d, save, "保存", d.accent, true);
        }
    }
    let r2 = [row("流量策略", "所有流量走 VPN（断线时自动阻止联网）", Ctl::Toggle(v.all_traffic))];
    panel_auto(t, d, l, "流量策略", &r2);
}

fn page_firewall<T: PixelTarget>(t: &mut T, d: &Desktop, l: &mut SLayout, _parent: SettingsPage) {
    let f = &d.settings_ui.firewall;
    let r0 = [row("启用防火墙", if f.on { "规则正在生效 · 入站默认阻止" } else { "所有规则已暂停" }, Ctl::Toggle(f.on))];
    panel_auto(t, d, l, "防火墙", &r0);
    // 工具行：搜索规则 + 三段方向筛选 + 新建规则
    let tool = l.block(48);
    if visible(d, tool) {
        let (search_r, seg, add) = firewall_toolbar_rects(tool);
        draw_input_box(
            t,
            d,
            search_r,
            INPUT_FW_QUERY,
            "搜索规则",
            C_BG3,
            7,
            true,
            true,
        );
        draw_seg(t, seg, &["全部", "入站", "出站"], f.filter.min(2) as usize, d.accent);
        link_btn(t, d, add, if f.add_open { "收起" } else { "+ 新建规则" }, d.accent, false);
    }
    if f.add_open {
        let form = l.block(176);
        if visible(d, rect(form.origin.x.0, form.origin.y.0, form.w.0, 160)) {
            let inner = rect(form.origin.x.0, form.origin.y.0, form.w.0, 160);
            fill_round(t, inner, 8, C_CARD);
            let fields = firewall_form_field_rects(form);
            let labels = ["规则名称", "方向", "动作", "TCP 端口"];
            let mut i = 0usize;
            while i < 4 {
                let field = fields[i];
                draw_text(t, field.origin.x.0, field.origin.y.0.saturating_sub(20), labels[i], C_TX2, 1);
                match i {
                    0 => draw_input_box(
                        t,
                        d,
                        field,
                        INPUT_FW_NAME,
                        "规则名称",
                        C_BG2,
                        7,
                        false,
                        false,
                    ),
                    1 => draw_choice_box(
                        t,
                        field,
                        if f.new_dir == 0 { "出站" } else { "入站" },
                        C_BG2,
                        7,
                    ),
                    2 => draw_choice_box(
                        t,
                        field,
                        if f.new_action == 0 { "允许" } else { "阻止" },
                        C_BG2,
                        7,
                    ),
                    _ => draw_input_box(
                        t,
                        d,
                        field,
                        INPUT_FW_PORT,
                        "例如 80,443",
                        C_BG2,
                        7,
                        false,
                        false,
                    ),
                }
                i += 1;
            }
            link_btn(t, d, rect(inner.origin.x.0 + inner.w.0 - 16 - 96, inner.origin.y.0 + 126, 96, 32), "添加规则", d.accent, true);
        }
    }
    let _ = l.block(12);
    let mut vis = 0usize;
    let mut i = 0usize;
    while i < FIREWALL_RULES.len() {
        if firewall_rule_visible(&d.settings_ui.inputs, f, i) {
            vis += 1;
        }
        i += 1;
    }
    let sec = section_box(t, d, l, firewall_list_title(vis), &[56, 56, 56, 56, 56, 56][..vis.max(1)]);
    if visible(d, sec.card) {
        if vis == 0 {
            draw_text(t, sec.rows[0].origin.x.0 + 16, sec.rows[0].origin.y.0 + 20, "没有匹配的规则", C_TX3, 1);
        }
        let mut ri = 0usize;
        let mut i = 0usize;
        while i < FIREWALL_RULES.len() {
            if firewall_rule_visible(&d.settings_ui.inputs, f, i) && ri < sec.n {
                let r = sec.rows[ri];
                if visible(d, r) {
                    let rule = FIREWALL_RULES[i];
                    let blocked = rule.3 == 1;
                    badge(t, r.origin.x.0 + 14 + 44, r.origin.y.0 + r.h.0 / 2, if blocked { "阻止" } else { "允许" }, blocked, d.accent);
                    draw_text(t, r.origin.x.0 + 78, r.origin.y.0 + 12, rule.0, C_TX, 1);
                    draw_text(t, r.origin.x.0 + 78, r.origin.y.0 + 31, rule.1, C_TX3, 1);
                    toggle_pill(t, toggle_rect(r), f.rules_on[i], accent_rgba(d.accent));
                    if ri + 1 < vis {
                        inset_divider(t, r);
                    }
                }
                ri += 1;
            }
            i += 1;
        }
    }
    let pol = section_box(t, d, l, "默认策略", &[60, 60]);
    if visible(d, pol.card) {
        let rows = [("入站连接", "未匹配规则时", f.default_in), ("出站连接", "未匹配规则时", f.default_out)];
        let mut i = 0usize;
        while i < 2 {
            let r = pol.rows[i];
            if visible(d, r) {
                draw_text(t, r.origin.x.0 + 16, r.origin.y.0 + 13, rows[i].0, C_TX, 1);
                draw_text(t, r.origin.x.0 + 16, r.origin.y.0 + 31, rows[i].1, C_TX3, 1);
                let b1 = rect(r.origin.x.0 + r.w.0 - 16 - 70, r.origin.y.0 + 17, 70, 26);
                let b0 = rect(b1.origin.x.0.saturating_sub(78), b1.origin.y.0, 70, 26);
                link_btn(t, d, b0, if rows[i].2 == 0 { "阻止 ✓" } else { "阻止" }, d.accent, rows[i].2 == 0);
                link_btn(t, d, b1, if rows[i].2 == 1 { "允许 ✓" } else { "允许" }, d.accent, rows[i].2 == 1);
                if i == 0 {
                    inset_divider(t, r);
                }
            }
            i += 1;
        }
    }
}

fn firewall_list_title(n: usize) -> &'static str {
    match n {
        0 => "规则列表 · 0 条",
        1 => "规则列表 · 1 条",
        2 => "规则列表 · 2 条",
        3 => "规则列表 · 3 条",
        4 => "规则列表 · 4 条",
        5 => "规则列表 · 5 条",
        _ => "规则列表 · 6 条",
    }
}

fn env_list_title(n: usize) -> &'static str {
    match n {
        0 => "变量列表 · 0 项",
        1 => "变量列表 · 1 项",
        2 => "变量列表 · 2 项",
        3 => "变量列表 · 3 项",
        4 => "变量列表 · 4 项",
        _ => "变量列表 · 5 项",
    }
}

fn page_users<T: PixelTarget>(t: &mut T, d: &Desktop, l: &mut SLayout, _parent: SettingsPage) {
    let u = &d.settings_ui.users;
    let sec = section_box(t, d, l, "用户", &[60, 60]);
    if visible(d, sec.card) {
        let users = [("xiao", "管理员 · 能力可逐项收回", "X"), ("guest", "标准账户 · 本地账户", "G")];
        let mut i = 0usize;
        while i < 2 {
            let r = sec.rows[i];
            if visible(d, r) {
                if u.selected == i as u8 {
                    blend_round(t, rect(r.origin.x.0 + 6, r.origin.y.0 + 4, r.w.0 - 12, r.h.0 - 8), 7, accent_soft(d.accent));
                    stroke_round(t, rect(r.origin.x.0 + 6, r.origin.y.0 + 4, r.w.0 - 12, r.h.0 - 8), 7, 1, accent_rgb(d.accent), false);
                }
                fill_circle(t, r.origin.x.0 + 34, r.origin.y.0 + 30, 15, if i == 0 { accent_rgb(d.accent) } else { TILE });
                draw_text_center(t, r.origin.x.0 + 34, r.origin.y.0 + 23, users[i].2, on_accent(d.accent), 1);
                draw_text(t, r.origin.x.0 + 60, r.origin.y.0 + 13, users[i].0, C_TX, 1);
                draw_text(t, r.origin.x.0 + 60, r.origin.y.0 + 31, users[i].1, C_TX3, 1);
                if u.selected == i as u8 {
                    draw_text_right(t, r.origin.x.0 + r.w.0 - 16, r.origin.y.0 + 23, if u.editing { "编辑中" } else { "已选中" }, accent_ink(d.accent), 1);
                }
            }
            i += 1;
        }
    }
    let s1 = section_box(t, d, l, "添加用户", &[64]);
    if visible(d, s1.card) {
        let r = s1.rows[0];
        let (f1, f2, add) = users_add_rects(r);
        draw_input_box(
            t,
            d,
            f1,
            INPUT_USER_NAME,
            "用户名",
            C_BG2,
            7,
            false,
            false,
        );
        let role = if d.settings_ui.inputs.users_role == 0 { "管理员" } else { "标准账户" };
        draw_choice_box(t, f2, role, C_BG2, 7);
        link_btn(t, d, add, "添加", d.accent, true);
    }
    let sec2 = section_box(t, d, l, "权限模型", &[56, 60, 52, 52, 52, 52, 52, 52]);
    if visible(d, sec2.card) {
        let r = sec2.rows[0];
        draw_text(t, r.origin.x.0 + 16, r.origin.y.0 + 13, "xiao · 管理员", C_TX, 1);
        link_btn(t, d, button_rect(r, "完成"), if u.editing { "完成 ✓" } else { "完成" }, d.accent, false);
        let rp = sec2.rows[1];
        draw_text(t, rp.origin.x.0 + 16, rp.origin.y.0 + 13, "角色预设", C_TX, 1);
        draw_text(t, rp.origin.x.0 + 16, rp.origin.y.0 + 31, "已自定义 · 与预设不同", C_TX3, 1);
        let right = rp.origin.x.0 + rp.w.0 - 16;
        let restore = rect(right.saturating_sub(88), rp.origin.y.0 + 17, 88, 26);
        link_btn(t, d, restore, "恢复预设", d.accent, false);
        draw_seg(t, rect(restore.origin.x.0.saturating_sub(188), rp.origin.y.0 + 13, 180, 34), &["管理员", "标准", "受限"], u.role.min(2) as usize, d.accent);
        let caps = [
            ("管理用户", "user.manage · 创建、修改与移除账户"),
            ("写入系统区", "sys.write · 更新、快照与恢复"),
            ("读取环境", "env.read · 查看授权的环境变量"),
            ("管理设备", "device.manage · 配置磁盘、网络与显示"),
            ("安装应用", "app.install · 从软件中心安装"),
            ("审计日志", "audit.read · 读取安全与系统事件"),
        ];
        let mut i = 0usize;
        while i < 6 {
            let rr = sec2.rows[2 + i];
            if visible(d, rr) {
                draw_text(t, rr.origin.x.0 + 16, rr.origin.y.0 + 10, caps[i].0, C_TX, 1);
                draw_text(t, rr.origin.x.0 + 16, rr.origin.y.0 + 28, caps[i].1, C_TX3, 1);
                toggle_pill(t, toggle_rect(rr), u.caps[i], accent_rgba(d.accent));
                if i < 5 {
                    inset_divider(t, rr);
                }
            }
            i += 1;
        }
    }
    let note = l.block(34);
    if visible(d, note) {
        draw_text(t, note.origin.x.0 + 6, note.origin.y.0 + 10, "Aurora 按能力授权；管理员的能力也可以逐项收回。", C_TX3, 1);
    }
    let sec3 = section_box(t, d, l, "已保存的凭据", &[56, 56, 56]);
    if visible(d, sec3.card) {
        let cr = [("mail.example.com", "xiao · 密码 · 最近使用 今天", "查看"), ("git@github.com", "ed25519 · 创建于 2026-03", "查看"), ("VPN 证书", "2026-10-01 到期 · 已过期", "更新")];
        let mut i = 0usize;
        while i < 3 {
            let r = sec3.rows[i];
            if visible(d, r) {
                draw_text(t, r.origin.x.0 + 16, r.origin.y.0 + 12, cr[i].0, C_TX, 1);
                draw_text(t, r.origin.x.0 + 16, r.origin.y.0 + 30, cr[i].1, C_TX3, 1);
                link_btn(t, d, button_rect(r, cr[i].2), cr[i].2, d.accent, false);
                if i < 2 {
                    inset_divider(t, r);
                }
            }
            i += 1;
        }
    }
}

fn page_pool<T: PixelTarget>(t: &mut T, d: &Desktop, l: &mut SLayout, _parent: SettingsPage) {
    let p = &d.settings_ui.pool;
    let n = p.disks.min(3) as usize;
    let mut hs = [0u16; 4];
    let mut i = 0usize;
    while i < n + 2 {
        hs[i] = 60;
        i += 1;
    }
    let sec = section_box(t, d, l, "存储池 1 · 镜像", &hs[..n + 2]);
    if visible(d, sec.card) {
        let mut i = 0usize;
        while i < n {
            let r = sec.rows[i];
            if visible(d, r) {
                draw_icon(t, rect(r.origin.x.0 + 16, r.origin.y.0 + 22, 16, 16), Icon::Disk, C_TX2, false);
                draw_text(t, r.origin.x.0 + 40, r.origin.y.0 + 13, if i == 0 { "NVMe 0 · 512 GB" } else if i == 1 { "NVMe 1 · 512 GB" } else { "SATA 2 · 1 TB" }, C_TX, 1);
                let dt = if i == 0 { "健康 · 38°C" } else if i == 1 { "健康 · 40°C" } else { "健康 · 32°C · 已加入镜像池" };
                draw_text(t, r.origin.x.0 + 40, r.origin.y.0 + 31, dt, C_TX3, 1);
                draw_text_right(t, r.origin.x.0 + r.w.0 - 16, r.origin.y.0 + 23, "在线", accent_ink(d.accent), 1);
                inset_divider(t, r);
            }
            i += 1;
        }
        let caprow = sec.rows[n];
        if visible(d, caprow) {
            draw_text(t, caprow.origin.x.0 + 16, caprow.origin.y.0 + 13, "可用容量", C_TX, 1);
            draw_text(t, caprow.origin.x.0 + 16, caprow.origin.y.0 + 31, "镜像后 512 GB · 已用 412 GB", C_TX3, 1);
            let add = button_rect(caprow, "添加磁盘");
            let _ = add;
            link_btn(t, d, add, if p.disks >= 3 { "已添加" } else { "添加磁盘" }, d.accent, p.disks < 3);
            let sel = pool_disk_select_rect(caprow);
            fill_round(t, sel, 7, C_BG3);
            stroke_round(t, sel, 7, 1, C_LINE, false);
            draw_text_clipped(t, sel.origin.x.0 + 10, sel.origin.y.0 + 8, POOL_DISK[p.disk_choice.min(1) as usize], C_TX, 1, Some(sel.origin.x.0 + sel.w.0 - 22));
            draw_icon(t, rect(sel.origin.x.0 + sel.w.0 - 18, sel.origin.y.0 + 9, 10, 10), Icon::ChevronDown, C_TX3, false);
            inset_divider(t, caprow);
        }
        let last = sec.rows[n + 1];
        if visible(d, last) {
            draw_text(t, last.origin.x.0 + 16, last.origin.y.0 + 13, "数据保护", C_TX, 1);
            draw_text(t, last.origin.x.0 + 16, last.origin.y.0 + 31, "镜像 + 定期快照", C_TX3, 1);
            draw_text_right(t, last.origin.x.0 + last.w.0 - 16, last.origin.y.0 + 23, "健康", accent_ink(d.accent), 1);
        }
    }
    let hdr = l.block(44);
    if visible(d, hdr) {
        draw_text_semi(t, hdr.origin.x.0 + 6, hdr.origin.y.0 + 15, "系统快照 · 保留 7 个", C_TX3, 1);
        let create = rect(hdr.origin.x.0 + hdr.w.0 - 16 - 108, hdr.origin.y.0 + 6, 108, 30);
        link_btn(t, d, create, "立即创建快照", d.accent, true);
        let mut cb = [0u8; 16];
        let mut cl = 0usize;
        let mut d1 = [0u8; 12];
        let ds = fmt_u32(p.snapshots as u32, &mut d1);
        push_bytes(&mut cb, &mut cl, ds);
        push_bytes(&mut cb, &mut cl, " / 7");
        draw_text(t, create.origin.x.0.saturating_sub(60), hdr.origin.y.0 + 15, buf_as_str(&cb, cl), C_TX3, 1);
    }
    let nsnap = p.snapshots.min(4) as usize;
    let mut sh = [0u16; 4];
    let mut i = 0usize;
    while i < nsnap { sh[i] = 56; i += 1; }
    if nsnap > 0 {
        let snaps = section_box(t, d, l, "快照列表", &sh[..nsnap]);
        let list = [("#42 更新前", "今天 02:00 · 3.1 GB"), ("#41 每日", "昨天 02:00 · 2.8 GB"), ("#40 每日", "11-23 02:00 · 2.8 GB"), ("#35 每周", "11-17 02:00 · 3.4 GB")];
        let mut i = 0usize;
        while i < nsnap {
            let r = snaps.rows[i];
            if visible(d, r) {
                badge(t, r.origin.x.0 + 14 + 44, r.origin.y.0 + 28, "快照", false, d.accent);
                draw_text(t, r.origin.x.0 + 74, r.origin.y.0 + 12, list[i].0, C_TX, 1);
                draw_text(t, r.origin.x.0 + 74, r.origin.y.0 + 31, list[i].1, C_TX3, 1);
                let del = button_rect(r, "删除");
                link_btn(t, d, del, "删除", d.accent, false);
                let rb = rect(del.origin.x.0.saturating_sub(8 + 48), del.origin.y.0, 48, 26);
                link_btn(t, d, rb, "回滚", d.accent, false);
                if i + 1 < nsnap {
                    inset_divider(t, r);
                }
            }
            i += 1;
        }
    }
    let r2 = [row("自动保护", "更新前自动创建快照（失败时可一键回滚）", Ctl::Toggle(p.auto_snapshot))];
    panel_auto(t, d, l, "自动保护", &r2);
}

fn page_applist<T: PixelTarget>(t: &mut T, d: &Desktop, l: &mut SLayout, _parent: SettingsPage) {
    let a = &d.settings_ui.applist;
    let inputs = &d.settings_ui.inputs;
    let top = l.block(44);
    if visible(d, top) {
        // 搜索框与排序下拉的左右缘与下方应用卡片外缘对齐（不再缩进 16px）。
        let (sf, sel) = applist_toolbar_rects(top);
        draw_input_box(
            t,
            d,
            sf,
            INPUT_APPLIST,
            "搜索应用",
            C_BG3,
            7,
            true,
            true,
        );
        draw_choice_box(t, sel, APPLIST_SORT[a.sort.min(2) as usize], C_BG3, 7);
    }
    let mut live = 0usize;
    let mut total_mb = 0u32;
    let mut i = 0usize;
    while i < APPLIST_APPS.len() {
        if app_visible(inputs, a, i) {
            live += 1;
            total_mb = total_mb.saturating_add(APPLIST_SIZE_MB[i]);
        }
        i += 1;
    }
    let mut tb = [0u8; 48];
    let mut tl = 0usize;
    let mut nb = [0u8; 12];
    push_bytes(&mut tb, &mut tl, fmt_u32(live as u32, &mut nb));
    push_bytes(&mut tb, &mut tl, " 个应用 · 共 ");
    let mut n2 = [0u8; 12];
    push_bytes(&mut tb, &mut tl, fmt_u32(total_mb, &mut n2));
    push_bytes(&mut tb, &mut tl, " MB");
    let sec = section_box(t, d, l, buf_as_str(&tb, tl), &[62, 62, 62, 62][..live.max(1)]);
    if visible(d, sec.card) {
        if live == 0 {
            draw_text(t, sec.rows[0].origin.x.0 + 16, sec.rows[0].origin.y.0 + 22, "没有匹配的应用", C_TX3, 1);
        }
        let mut ri = 0usize;
        let mut i = 0usize;
        while i < APPLIST_APPS.len() {
            if !app_visible(inputs, a, i) {
                i += 1;
                continue;
            }
            if ri < sec.n {
                let r = sec.rows[ri];
                if visible(d, r) {
                    let selected = a.selected == i as u8;
                    if selected {
                        blend_round(t, rect(r.origin.x.0 + 6, r.origin.y.0 + 4, r.w.0 - 12, r.h.0 - 8), 7, accent_soft(d.accent));
                    }
                    let ir = rect(r.origin.x.0 + 14, r.origin.y.0 + 12, 38, 38);
                    blend_round(t, ir, 9, accent_soft(d.accent));
                    stroke_round(t, ir, 9, 1, accent_rgb(d.accent), false);
                    let icon = match i {
                        0 => Icon::Folder,
                        1 => Icon::Terminal,
                        2 => Icon::Globe,
                        _ => Icon::FileText,
                    };
                    draw_icon(t, rect(ir.origin.x.0 + 9, ir.origin.y.0 + 9, 20, 20), icon, accent_rgb(d.accent), false);
                    // 三行文字在 62px 行高里上下留白一致（7 / 24 / 41），不再把能力行压到行底。
                    let app = APPLIST_APPS[i];
                    draw_text(t, r.origin.x.0 + 64, r.origin.y.0 + 7, app.0, C_TX, 1);
                    draw_text(t, r.origin.x.0 + 64, r.origin.y.0 + 24, app.1, C_TX3, 1);
                    draw_text(t, r.origin.x.0 + 64, r.origin.y.0 + 41, app.2, C_TX2, 1);
                    // “权限”和“卸载”同一行并排靠右，垂直居中，不再上下叠放越过行界。
                    let confirm = a.confirm_uninstall == i as u8;
                    let (perm, un) = applist_action_rects(r, confirm);
                    link_btn(t, d, un, if confirm { "确认卸载?" } else { "卸载" }, d.accent, confirm);
                    link_btn(t, d, perm, "权限", d.accent, false);
                    if ri + 1 < live {
                        inset_divider(t, r);
                    }
                }
                ri += 1;
            }
            i += 1;
        }
    }
    let sel = a.selected as usize;
    if sel < APPLIST_APPS.len() && app_visible(inputs, a, sel) {
        let p = &a.perm;
        let r1 = [
            row("读写文档", "访问授予的文档目录", Ctl::Toggle(p[0])),
            row("访问网络", "仅通过防火墙允许的端口", Ctl::Toggle(p[1])),
            row("读取环境变量", "只返回明确授权的变量", Ctl::Toggle(p[2])),
            row("权限配置", "更改立即作用于新启动的应用进程", Ctl::Button("完成")),
        ];
        panel_auto(t, d, l, "应用权限", &r1);
    }
}


fn page_updates<T: PixelTarget>(t: &mut T, d: &Desktop, l: &mut SLayout, _parent: SettingsPage) {
    let u = &d.settings_ui.updates;
    let sec = section_box(t, d, l, "系统更新", &[92]);
    if visible(d, sec.card) {
        let r = sec.rows[0];
        draw_text_semi(t, r.origin.x.0 + 18, r.origin.y.0 + 16, "Aurora 0.9.3", C_TX, 1);
        let (st, dt) = match u.status {
            1 => ("正在检查更新…", "上次检查 今天 09:40"),
            2 => ("Aurora 0.9.3 已是最新版本", "检查完成 · 刚刚"),
            _ => ("当前版本 · 已是最新", "上次检查 今天 09:40"),
        };
        draw_text(t, r.origin.x.0 + 18, r.origin.y.0 + 36, st, C_TX2, 1);
        draw_text(t, r.origin.x.0 + 18, r.origin.y.0 + 56, dt, C_TX3, 1);
        let label = if u.status == 1 { "检查中…" } else { "检查更新" };
        let btn = button_rect(r, "检查更新");
        link_btn(t, d, btn, label, d.accent, true);
        let pr = rect(r.origin.x.0 + 18, r.origin.y.0 + 78, r.w.0 - 36, 5);
        fill_round(t, pr, 3, C_BG3);
        if u.status == 1 {
            fill_round(t, rect(pr.origin.x.0, pr.origin.y.0, pr.w.0 / 2, 5), 3, accent_rgb(d.accent));
        }
    }
    let sec1 = section_box(t, d, l, "更新历史", &[62, 62, 62, 62]);
    if visible(d, sec1.card) {
        let hist = [
            ("Aurora 0.9.3", "今天 02:12 · 内核调度器修复、网络栈 TCP 重传改进", "成功", false),
            ("Aurora 0.9.2", "11-18 02:08 · 文件系统写路径稳定性", "成功", false),
            ("Aurora 0.9.1", "11-10 02:15 · 启动健康检查失败，已自动回滚到 0.9.0", "已回滚", true),
            ("Aurora 0.9.0", "11-02 02:10 · 首个技术预览版", "成功", false),
        ];
        let mut i = 0usize;
        while i < 4 {
            let r = sec1.rows[i];
            if visible(d, r) {
                draw_text(t, r.origin.x.0 + 16, r.origin.y.0 + 12, hist[i].0, C_TX, 1);
                draw_text(t, r.origin.x.0 + 16, r.origin.y.0 + 31, hist[i].1, C_TX3, 1);
                badge(t, r.origin.x.0 + r.w.0 - 16, r.origin.y.0 + 31, hist[i].2, hist[i].3, d.accent);
                if i < 3 {
                    inset_divider(t, r);
                }
            }
            i += 1;
        }
    }
    let det = ["仅接收经过充分验证的稳定版本", "长期支持版本，更新更少但更稳定", "提前体验新功能，可能不够稳定"];
    let snapdet = ["不自动创建快照", "更新前自动创建快照，可一键回滚", "手动选择是否创建快照"];
    let r2 = [
        row("更新通道", det[u.channel.min(2) as usize], Ctl::Select(UPDATES_CH[u.channel.min(2) as usize])),
        row("更新失败时", "启动后 5 分钟内未通过健康检查", Ctl::TwoBtn("自动回滚", u.auto_rollback, "保留新版", u.keep_new)),
        row("更新前快照", snapdet[u.snapshot_policy.min(2) as usize], Ctl::Seg(&["关闭", "自动", "手动"], u.snapshot_policy.min(2) as usize, 180)),
    ];
    panel_auto(t, d, l, "更新策略", &r2);
}

fn page_trouble<T: PixelTarget>(t: &mut T, d: &Desktop, l: &mut SLayout, _parent: SettingsPage) {
    let tr = &d.settings_ui.trouble;
    let sec = section_box(t, d, l, "检测项目", &[46, 46, 46, 46, 46]);
    if visible(d, sec.card) {
        let items = ["网络连接", "声音输出", "磁盘健康", "防火墙与安全启动", "系统更新"];
        let mut i = 0usize;
        while i < 5 {
            let r = sec.rows[i];
            if visible(d, r) {
                draw_text(t, r.origin.x.0 + 16, r.origin.y.0 + 14, items[i], C_TX, 1);
                let res = if !tr.ran { ("待检测", C_TX3) } else if i == 1 { ("警告", C_WARN) } else { ("通过", accent_rgb(d.accent)) };
                draw_text_right(t, r.origin.x.0 + r.w.0 - 16, r.origin.y.0 + 14, res.0, res.1, 1);
                if i < 4 {
                    inset_divider(t, r);
                }
            }
            i += 1;
        }
    }
    let ctl = l.block(72);
    if visible(d, ctl) {
        let run = rect(ctl.origin.x.0 + 16, ctl.origin.y.0 + 8, 100, 32);
        link_btn(t, d, run, if tr.ran { "重新检测" } else { "开始检测" }, d.accent, true);
        draw_text(t, run.origin.x.0 + 116, ctl.origin.y.0 + 17, if tr.ran { "检测完成 · 4 项通过，1 项警告" } else { "5 项检查 · 约需 3 秒" }, C_TX2, 1);
        let pr = rect(ctl.origin.x.0 + 16, ctl.origin.y.0 + 52, ctl.w.0 - 32, 5);
        fill_round(t, pr, 3, C_BG3);
        if tr.ran {
            fill_round(t, pr, 3, accent_rgb(d.accent));
        }
    }
    let sec1 = section_box(t, d, l, "结果", &[52, 52, 52, 52, 52]);
    if visible(d, sec1.card) {
        let res = [
            ("网络连接", "默认路由与 DNS 解析正常"),
            ("声音输出", "未检测到音频输出设备"),
            ("磁盘健康", "NVMe 0/1 健康，无坏块"),
            ("防火墙与安全启动", "防火墙运行中，验签已执行"),
            ("系统更新", "Aurora 0.9.3 已是最新"),
        ];
        let mut i = 0usize;
        while i < 5 {
            let r = sec1.rows[i];
            if visible(d, r) {
                let ok = i != 1;
                badge(t, r.origin.x.0 + 14 + 44, r.origin.y.0 + 26, if !tr.ran { "待检测" } else if ok { "通过" } else { "警告" }, tr.ran && !ok, d.accent);
                draw_text(t, r.origin.x.0 + 78, r.origin.y.0 + 10, res[i].0, C_TX, 1);
                draw_text(t, r.origin.x.0 + 78, r.origin.y.0 + 28, if tr.ran { res[i].1 } else { "待检测" }, C_TX3, 1);
                if i < 4 {
                    inset_divider(t, r);
                }
            }
            i += 1;
        }
    }
    let hdr = l.block(40);
    if visible(d, hdr) {
        draw_text_semi(t, hdr.origin.x.0 + 6, hdr.origin.y.0 + 10, "最近的崩溃报告", C_TX3, 1);
    }
    let sec2 = section_box(t, d, l, "崩溃记录", &[58, 58]);
    if visible(d, sec2.card) {
        let reps = [
            ("内核 kdump #5 · 11-25 03:12", "锁等待超时 · 已自动重启", "未解决", true),
            ("kdump #4 · 11-22 21:40", "AHCI 完成中断丢失", "已解决", false),
        ];
        let mut i = 0usize;
        while i < 2 {
            let r = sec2.rows[i];
            if visible(d, r) {
                draw_text(t, r.origin.x.0 + 16, r.origin.y.0 + 12, reps[i].0, C_TX, 1);
                draw_text(t, r.origin.x.0 + 16, r.origin.y.0 + 31, reps[i].1, C_TX3, 1);
                badge(t, r.origin.x.0 + r.w.0 - 16 - 64, r.origin.y.0 + 29, reps[i].2, reps[i].3, d.accent);
                let label = if tr.expanded == i as u8 { "收起" } else { "查看" };
                link_btn(t, d, button_rect(r, "查看"), label, d.accent, false);
                if i == 0 {
                    inset_divider(t, r);
                }
            }
            i += 1;
        }
    }
    if tr.expanded < 2 {
        let d0 = l.block(74);
        if visible(d, d0) {
            fill_round(t, d0, 6, C_CARD);
            let path = if tr.expanded == 0 { "/var/crash/kdump-5" } else { "/var/crash/kdump-4" };
            draw_text_semi(t, d0.origin.x.0 + 16, d0.origin.y.0 + 12, "报告摘要", C_TX, 1);
            draw_text(t, d0.origin.x.0 + 16, d0.origin.y.0 + 32, "详细描述与本地路径", C_TX3, 1);
            draw_text(t, d0.origin.x.0 + 16, d0.origin.y.0 + 50, path, accent_ink(d.accent), 1);
        }
    }
}

fn page_env<T: PixelTarget>(t: &mut T, d: &Desktop, l: &mut SLayout, _parent: SettingsPage) {
    let e = &d.settings_ui.env;
    let note = l.block(38);
    if visible(d, note) {
        // 左右缘与下方卡片外缘对齐；左侧标签与右侧说明都按 38px 行高垂直居中。
        draw_text_semi(t, note.origin.x.0, note.origin.y.0 + 12, "能力隔离", C_TX, 1);
        let tt = rect(note.origin.x.0 + 64, note.origin.y.0 + 9, note.w.0.saturating_sub(64), 20);
        fill_round(t, tt, 6, C_BG3);
        draw_text(t, tt.origin.x.0 + 12, tt.origin.y.0 + 3, "只有具备 env.read 能力的应用才能看到变量；未授权应用得到空环境。", C_TX3, 1);
    }
    let tool = l.block(44);
    if visible(d, tool) {
        // 左右缘与下方卡片外缘对齐；三段切换、搜索框、+新建/收起统一 34px 高（与 host-ui 一致）。
        let (seg, sf, nb) = env_toolbar_rects(tool);
        draw_seg(t, seg, &["用户变量", "系统变量", "全部"], e.scope.min(2) as usize, d.accent);
        draw_input_box(
            t,
            d,
            sf,
            INPUT_ENV_QUERY,
            "搜索名称或值",
            C_BG3,
            7,
            true,
            true,
        );
        link_btn(t, d, nb, if e.form_open { "收起" } else { "+ 新建" }, d.accent, false);
    }
    if e.form_open {
        let form = l.block(crate::settings_layout::ENV_FORM_BLOCK_H);
        let inner = rect(
            form.origin.x.0,
            form.origin.y.0,
            form.w.0,
            crate::settings_layout::ENV_FORM_H,
        );
        if visible(d, inner) {
            fill_round(t, inner, 8, C_CARD);
            let labels = ["名称", "作用域", "值", "可见范围"];
            let fields = env_form_field_rects(inner);
            let scopes = ["用户", "系统", "会话"];
            let vis = ["所有应用", "已授权", "仅自身"];
            let mut i = 0usize;
            while i < 4 {
                let f = fields[i];
                draw_text(t, f.origin.x.0, f.origin.y.0.saturating_sub(20), labels[i], C_TX2, 1);
                match i {
                    0 => draw_input_box(
                        t,
                        d,
                        f,
                        INPUT_ENV_NAME,
                        "例如 JAVA_HOME",
                        C_BG2,
                        7,
                        false,
                        false,
                    ),
                    1 => draw_choice_box(
                        t,
                        f,
                        scopes[d.settings_ui.inputs.env_scope_mode.min(2) as usize],
                        C_BG2,
                        7,
                    ),
                    2 => draw_input_box(
                        t,
                        d,
                        f,
                        INPUT_ENV_VALUE,
                        "变量值",
                        C_BG2,
                        7,
                        false,
                        false,
                    ),
                    _ => draw_choice_box(
                        t,
                        f,
                        vis[d.settings_ui.inputs.env_visibility.min(2) as usize],
                        C_BG2,
                        7,
                    ),
                }
                i += 1;
            }
            let (cancel, save) = crate::settings_layout::env_form_button_rects(inner);
            link_btn(t, d, save, "保存", d.accent, true);
            link_btn(t, d, cancel, "取消", d.accent, false);
        }
    }
    let mut vis_n = 0usize;
    let mut i = 0usize;
    while i < ENV_VARS.len() {
        if env_row_visible(&d.settings_ui.inputs, e, i) {
            vis_n += 1;
        }
        i += 1;
    }
    let sec = section_box(t, d, l, env_list_title(vis_n), &[56, 56, 56, 56, 56][..vis_n.max(1)]);
    if visible(d, sec.card) {
        if vis_n == 0 {
            draw_text(t, sec.rows[0].origin.x.0 + 16, sec.rows[0].origin.y.0 + 20, "没有匹配的变量", C_TX3, 1);
        }
        let mut ri = 0usize;
        let mut i = 0usize;
        while i < ENV_VARS.len() {
            if !env_row_visible(&d.settings_ui.inputs, e, i) {
                i += 1;
                continue;
            }
            if ri < sec.n {
                let r = sec.rows[ri];
                if visible(d, r) {
                    let var = ENV_VARS[i];
                    draw_text(t, r.origin.x.0 + 16, r.origin.y.0 + 12, var.0, accent_ink(d.accent), 1);
                    draw_text(t, r.origin.x.0 + 16, r.origin.y.0 + 31, var.1, C_TX, 1);
                    let tag = if var.2 == 0 {
                        if var.3 { "用户 · 已授权应用" } else { "用户 · 所有应用" }
                    } else {
                        "系统 · 所有应用"
                    };
                    draw_text_right(t, r.origin.x.0 + r.w.0 - 16 - 48 - 8 - 48 - 12, r.origin.y.0 + 23, tag, C_TX3, 1);
                    let del = button_rect(r, "删除");
                    link_btn(t, d, del, "删除", d.accent, false);
                    let ed = rect(del.origin.x.0.saturating_sub(8 + 48), del.origin.y.0, 48, 26);
                    link_btn(t, d, ed, "编辑", d.accent, false);
                    if ri + 1 < vis_n {
                        inset_divider(t, r);
                    }
                }
                ri += 1;
            }
            i += 1;
        }
    }
    let r1 = [row("导入与导出", "把当前作用域的变量保存为 .env 文本", Ctl::Button("复制到剪贴板"))];
    panel_auto(t, d, l, "导出", &r1);
}
