//! 安全中心各页面绘制实现。所有坐标都由 `ui.rs` 的共享布局函数给出，
//! 确保 `paint` / `hit_at` / `control_rect` 使用同一套几何。

use aui_core::Rect;

use super::*;
use crate::{
    Component, Page, ScanKind, ScanState, Security, UpdateState, COMPONENTS, COMPONENT_COUNT,
    FINDING_IGNORED, FINDING_PENDING, FINDING_QUARANTINED, TARGETS,
};

struct Buf {
    b: [u8; 160],
    n: usize,
}

impl Buf {
    fn new() -> Self {
        Self {
            b: [0; 160],
            n: 0,
        }
    }

    fn push_str(mut self, s: &str) -> Self {
        for &c in s.as_bytes() {
            if self.n < self.b.len() {
                self.b[self.n] = c;
                self.n += 1;
            }
        }
        self
    }

    fn push_u32(mut self, mut v: u32) -> Self {
        let mut tmp = [0u8; 12];
        let mut k = 0usize;
        if v == 0 {
            tmp[0] = b'0';
            k = 1;
        } else {
            while v > 0 && k < tmp.len() {
                tmp[k] = b'0' + (v % 10) as u8;
                v /= 10;
                k += 1;
            }
        }
        while k > 0 {
            k -= 1;
            if self.n < self.b.len() {
                self.b[self.n] = tmp[k];
                self.n += 1;
            }
        }
        self
    }

    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.b[..self.n]).unwrap_or("")
    }
}

// ----------------------------------------------------------------------
// 基础绘制单元
// ----------------------------------------------------------------------

fn card(d: &mut dyn SecurityDraw, r: Rect, radius: u16) {
    d.fill_round(r, radius, Palette::CARD);
    d.stroke_round(r, radius, 1, Palette::BORDER);
}

fn icon_badge(
    d: &mut dyn SecurityDraw,
    r: Rect,
    radius: u16,
    bg: u32,
    icon: SecurityIcon,
    color: u32,
    icon_size: u16,
) {
    d.fill_round(r, radius, bg);
    let pad = r.w.0.saturating_sub(icon_size) / 2;
    let pad_y = r.h.0.saturating_sub(icon_size) / 2;
    d.icon(
        rect(r.x().saturating_add(pad), r.y().saturating_add(pad_y), icon_size, icon_size),
        icon,
        color,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_button(
    d: &mut dyn SecurityDraw,
    r: Rect,
    label: &str,
    fill: u32,
    fill_hover: u32,
    stroke: u32,
    text_color: u32,
    hovered: bool,
    enabled: bool,
) {
    let bg = if !enabled {
        Palette::CARD_SOFT
    } else if hovered {
        fill_hover
    } else {
        fill
    };
    d.fill_round(r, 8, bg);
    if stroke != 0 {
        d.stroke_round(r, 8, 1, stroke);
    }
    let tc = if enabled { text_color } else { Palette::TEXT3 };
    d.text(
        rect(r.x().saturating_add(2), r.y(), r.w.0.saturating_sub(4), r.h.0),
        label,
        tc,
        1,
        true,
        TextAlign::Center,
    );
    if enabled {
        d.clickable(r);
    }
}

fn primary_button(
    d: &mut dyn SecurityDraw,
    r: Rect,
    label: &str,
    hovered: bool,
    enabled: bool,
) {
    draw_button(
        d,
        r,
        label,
        Palette::ACCENT,
        Palette::ACCENT_HOVER,
        0,
        Palette::WHITE,
        hovered,
        enabled,
    );
}

fn outline_button(
    d: &mut dyn SecurityDraw,
    r: Rect,
    label: &str,
    hovered: bool,
    enabled: bool,
) {
    draw_button(
        d,
        r,
        label,
        Palette::CARD,
        Palette::HOVER,
        Palette::BORDER,
        Palette::TEXT,
        hovered,
        enabled,
    );
}

fn soft_button(d: &mut dyn SecurityDraw, r: Rect, label: &str, hovered: bool) {
    draw_button(
        d,
        r,
        label,
        Palette::CARD_SOFT,
        Palette::HOVER,
        Palette::BORDER,
        Palette::TEXT2,
        hovered,
        true,
    );
}

fn danger_button(d: &mut dyn SecurityDraw, r: Rect, label: &str, hovered: bool, enabled: bool) {
    draw_button(
        d,
        r,
        label,
        Palette::CARD,
        Palette::ACCENT_SOFT,
        if enabled {
            Palette::ACCENT_BORDER
        } else {
            Palette::BORDER
        },
        Palette::ACCENT,
        hovered,
        enabled,
    );
}

fn pill(d: &mut dyn SecurityDraw, r: Rect, bg: u32, label: &str, fg: u32) {
    d.fill_round(r, r.h.0 / 2, bg);
    d.text(r, label, fg, 1, true, TextAlign::Center);
}

fn toggle(d: &mut dyn SecurityDraw, r: Rect, on: bool, hovered: bool) {
    let bg = if on {
        if hovered {
            Palette::ACCENT_HOVER
        } else {
            Palette::ACCENT
        }
    } else if hovered {
        0xFF_D9DEE6
    } else {
        Palette::TRACK
    };
    d.fill_round(r, r.h.0 / 2, bg);
    let k = r.h.0.saturating_sub(4);
    let kx = if on {
        rright(r).saturating_sub(k + 2)
    } else {
        r.x().saturating_add(2)
    };
    d.fill_round(
        rect(kx, r.y().saturating_add(2), k, k),
        k / 2,
        Palette::WHITE,
    );
    d.clickable(r);
}

fn progress_bar(d: &mut dyn SecurityDraw, r: Rect, permille: u16, fill: u32) {
    d.fill_round(r, r.h.0 / 2, Palette::TRACK);
    let p = permille.min(1000) as u32;
    if p == 0 {
        return;
    }
    let w = ((r.w.0 as u32 * p) / 1000) as u16;
    let w = w.max(r.h.0).min(r.w.0);
    if w > 0 {
        d.fill_round(rect(r.x(), r.y(), w, r.h.0), r.h.0 / 2, fill);
    }
}

fn hline(d: &mut dyn SecurityDraw, x: u16, y: u16, w: u16, color: u32) {
    if w > 0 {
        d.fill(rect(x, y, w, 1), color);
    }
}

fn vline(d: &mut dyn SecurityDraw, x: u16, y: u16, h: u16, color: u32) {
    if h > 0 {
        d.fill(rect(x, y, 1, h), color);
    }
}

fn active_text(d: &mut dyn SecurityDraw, r: Rect, s: &str, color: u32, scale: u16, bold: bool) {
    let s = fit_text(&*d, s, r.w.0, scale, bold);
    d.text(r, s, color, scale, bold, TextAlign::Left);
}

fn centered_text(d: &mut dyn SecurityDraw, r: Rect, s: &str, color: u32, scale: u16, bold: bool) {
    let s = fit_text(&*d, s, r.w.0, scale, bold);
    d.text(r, s, color, scale, bold, TextAlign::Center);
}

fn right_text(d: &mut dyn SecurityDraw, r: Rect, s: &str, color: u32, scale: u16, bold: bool) {
    let s = fit_text(&*d, s, r.w.0, scale, bold);
    d.text(r, s, color, scale, bold, TextAlign::Right);
}

// ----------------------------------------------------------------------
// 根绘制
// ----------------------------------------------------------------------

pub fn paint(
    sec: &Security,
    d: &mut dyn SecurityDraw,
    content: Rect,
    pointer: Option<(u16, u16)>,
) {
    if content.w.0 == 0 || content.h.0 == 0 {
        return;
    }
    d.set_clip(content);
    d.fill(content, Palette::MAIN_BG);
    let f = frame(content);
    let hover: Option<Hit> = pointer.and_then(|(px, py)| hit_at(sec, content, px, py).map(|(h, _)| h));
    paint_sidebar(sec, d, content, &f, hover);
    paint_header(sec, d, &f);
    match sec.page() {
        Page::Dashboard => paint_dashboard(sec, d, &f, hover),
        Page::Scan => paint_scan(sec, d, &f, hover),
        Page::Quarantine => paint_quarantine(sec, d, &f, hover),
        Page::Updates => paint_updates(sec, d, &f, hover),
        Page::Logs => paint_logs(sec, d, &f, hover),
        Page::Settings => paint_settings(sec, d, &f, hover),
    }
    d.clear_clip();
}

fn paint_sidebar(
    sec: &Security,
    d: &mut dyn SecurityDraw,
    content: Rect,
    f: &Frame,
    hover: Option<Hit>,
) {
    let sb = f.sidebar;
    d.fill(sb, Palette::SIDEBAR_BG);
    vline(d, rright(sb).saturating_sub(1), sb.y(), sb.h.0, Palette::SIDEBAR_LINE);

    // 品牌区
    let brand_x = sb.x().saturating_add(18);
    let brand_y = sb.y().saturating_add(18);
    icon_badge(
        d,
        rect(brand_x, brand_y, 34, 34),
        10,
        Palette::ACCENT,
        SecurityIcon::Shield,
        Palette::WHITE,
        20,
    );
    let tw = sb.w.0.saturating_sub(62 + 8);
    active_text(
        d,
        rect(brand_x.saturating_add(44), brand_y.saturating_sub(4), tw, 28),
        "安全中心",
        Palette::SIDEBAR_TEXT,
        2,
        true,
    );
    active_text(
        d,
        rect(brand_x.saturating_add(44), brand_y.saturating_add(26), tw, 16),
        "ClamAV 参考版",
        Palette::SIDEBAR_TEXT2,
        1,
        false,
    );

    // 导航
    let mut i = 0usize;
    while i < Page::COUNT {
        let p = Page::ALL[i];
        let r = nav_rect(content, i);
        let active = sec.page() == p;
        let hovered = hover == Some(Hit::Nav(p));
        if active {
            d.fill_round(r, 8, Palette::ACCENT);
        } else if hovered {
            d.fill_round(r, 8, Palette::SIDEBAR_HOVER);
        }
        let icon = match p {
            Page::Dashboard => SecurityIcon::Shield,
            Page::Scan => SecurityIcon::Activity,
            Page::Quarantine => SecurityIcon::Folder,
            Page::Updates => SecurityIcon::Refresh,
            Page::Logs => SecurityIcon::FileText,
            Page::Settings => SecurityIcon::Gear,
        };
        d.icon(
            rect(r.x().saturating_add(12), r.y().saturating_add(11), 18, 18),
            icon,
            if active {
                Palette::WHITE
            } else {
                Palette::SIDEBAR_TEXT2
            },
        );
        let label_w = r.w.0.saturating_sub(40 + 34);
        active_text(
            d,
            rect(r.x().saturating_add(40), r.y(), label_w, r.h.0),
            p.nav_label(),
            if active {
                Palette::WHITE
            } else {
                Palette::SIDEBAR_TEXT
            },
            1,
            active,
        );
        if p == Page::Quarantine && sec.quarantine_len() > 0 {
            let n = sec.quarantine_len() as u32;
            let badge = rect(rright(r).saturating_sub(32), r.y().saturating_add(11), 22, 18);
            let mut num = [0u8; 12];
            let ns = fmt_u32(n, &mut num);
            d.fill_round(
                badge,
                9,
                if active {
                    Palette::WHITE
                } else {
                    Palette::SIDEBAR_BADGE
                },
            );
            d.text(
                badge,
                ns,
                if active {
                    Palette::ACCENT
                } else {
                    Palette::SIDEBAR_TEXT
                },
                1,
                true,
                TextAlign::Center,
            );
        }
        d.clickable(r);
        i += 1;
    }

    // 底部状态卡
    let st = sidebar_status_rect(content);
    d.fill_round(st, 10, Palette::SIDEBAR_CARD);
    let pending = sec.pending_findings();
    let (dot, title) = if pending > 0 {
        (Palette::ACCENT, "需要处理威胁")
    } else if !sec.realtime_on() {
        (Palette::WARN, "实时防护已关闭")
    } else {
        (Palette::OK, "防护运行中")
    };
    d.fill_round(
        rect(st.x().saturating_add(14), st.y().saturating_add(16), 8, 8),
        4,
        dot,
    );
    active_text(
        d,
        rect(st.x().saturating_add(28), st.y().saturating_add(9), st.w.0.saturating_sub(38), 18),
        title,
        Palette::SIDEBAR_TEXT,
        1,
        true,
    );
    let mut ver = [0u8; 12];
    let vs = fmt_u32(sec.daily_version(), &mut ver);
    let sub_buf = Buf::new()
        .push_str("引擎 1.0 · 特征库 ")
        .push_str(vs);
    active_text(
        d,
        rect(st.x().saturating_add(14), st.y().saturating_add(34), st.w.0.saturating_sub(26), 16),
        sub_buf.as_str(),
        Palette::SIDEBAR_TEXT2,
        1,
        false,
    );
}

fn paint_header(sec: &Security, d: &mut dyn SecurityDraw, f: &Frame) {
    let h = f.head;
    let title_w = h.w.0.saturating_sub(196);
    active_text(
        d,
        rect(h.x(), h.y(), title_w, 28),
        sec.page().title(),
        Palette::TEXT,
        2,
        true,
    );
    active_text(
        d,
        rect(h.x(), h.y().saturating_add(30), title_w, 16),
        sec.page().subtitle(),
        Palette::TEXT3,
        1,
        false,
    );

    let pill_r = status_pill_rect(f);
    let pending = sec.pending_findings() as u32;
    let (bg, fg, label) = if pending > 0 {
        (Palette::ACCENT_SOFT, Palette::ACCENT, 0u8)
    } else if !sec.realtime_on() {
        (Palette::WARN_SOFT, Palette::WARN, 1u8)
    } else {
        (Palette::OK_SOFT, Palette::OK, 2u8)
    };
    d.fill_round(pill_r, pill_r.h.0 / 2, bg);
    d.fill_round(
        rect(pill_r.x().saturating_add(12), pill_r.y().saturating_add(11), 8, 8),
        4,
        fg,
    );
    let text_r = rect(
        pill_r.x().saturating_add(26),
        pill_r.y(),
        pill_r.w.0.saturating_sub(34),
        pill_r.h.0,
    );
    match label {
        0 => {
            let mut num = [0u8; 12];
            let ns = fmt_u32(pending, &mut num);
            let txt = Buf::new()
                .push_str(ns)
                .push_str(" 个威胁待处理");
            let ss = fit_text(&*d, txt.as_str(), text_r.w.0, 1, true);
            d.text(text_r, ss, fg, 1, true, TextAlign::Left);
        }
        1 => active_text(d, text_r, "实时防护已关闭", fg, 1, true),
        _ => active_text(d, text_r, "实时防护已开启", fg, 1, true),
    }
}

// ----------------------------------------------------------------------
// 总览
// ----------------------------------------------------------------------

fn paint_dashboard(sec: &Security, d: &mut dyn SecurityDraw, f: &Frame, hover: Option<Hit>) {
    let l = dash_layout(f);
    let pending = sec.pending_findings();
    let hero = l.hero;
    let alert = pending > 0;
    let realtime_off = pending == 0 && !sec.realtime_on();
    let hero_bg = if alert {
        0xFF_FFF8F6
    } else if realtime_off {
        0xFF_FFFBF2
    } else {
        Palette::CARD
    };
    let hero_border = if alert {
        Palette::ACCENT_BORDER
    } else if realtime_off {
        0xFF_F0D9B4
    } else {
        Palette::BORDER
    };
    d.fill_round(hero, 16, hero_bg);
    d.stroke_round(hero, 16, 1, hero_border);

    let badge = rect(hero.x().saturating_add(24), hero.y().saturating_add(28), 58, 58);
    let (badge_bg, badge_icon) = if alert {
        (Palette::ACCENT, Palette::WHITE)
    } else if realtime_off {
        (Palette::WARN, Palette::WHITE)
    } else {
        (Palette::OK, Palette::WHITE)
    };
    icon_badge(d, badge, 18, badge_bg, SecurityIcon::Shield, badge_icon, 32);

    let stats_w = 246u16.min(hero.w.0.saturating_sub(300));
    let text_x = hero.x().saturating_add(100);
    let text_w = rright(hero)
        .saturating_sub(20 + stats_w + 16)
        .saturating_sub(text_x);
    if alert {
        let mut num = [0u8; 12];
        let ns = fmt_u32(pending as u32, &mut num);
        let buf = Buf::new()
            .push_str("发现 ")
            .push_str(ns)
            .push_str(" 个威胁待处理");
        active_text(
            d,
            rect(text_x, hero.y().saturating_add(26), text_w, 28),
            buf.as_str(),
            Palette::TEXT,
            2,
            true,
        );
    } else if realtime_off {
        active_text(
            d,
            rect(text_x, hero.y().saturating_add(26), text_w, 28),
            "实时防护已关闭",
            Palette::TEXT,
            2,
            true,
        );
    } else {
        active_text(
            d,
            rect(text_x, hero.y().saturating_add(26), text_w, 28),
            "设备安全",
            Palette::TEXT,
            2,
            true,
        );
    }

    // 副标题
    let sub_buf = if alert {
        Buf::new().push_str("最近扫描检出本地测试样本，请隔离或忽略")
    } else if realtime_off {
        Buf::new().push_str("开启 clamonacc 后将继续监控文件访问")
    } else if let Some(kind) = sec.last_scan_kind() {
        if !sec.last_scan_completed() {
            Buf::new()
                .push_str("上次")
                .push_str(kind.title())
                .push_str("已停止 · 可重新扫描")
        } else if sec.last_scan_found() > 0 {
            Buf::new()
                .push_str("上次")
                .push_str(kind.title())
                .push_str("检出的威胁已处置")
        } else {
            Buf::new()
                .push_str("上次")
                .push_str(kind.title())
                .push_str("未发现威胁 · 实时防护已开启")
        }
    } else {
        Buf::new().push_str("实时防护已开启 · 尚无扫描记录")
    };
    active_text(
        d,
        rect(text_x, hero.y().saturating_add(60), text_w, 18),
        sub_buf.as_str(),
        Palette::TEXT2,
        1,
        false,
    );

    // 主/次按钮
    let primary_label = if alert {
        "查看并处理"
    } else if realtime_off {
        "开启实时防护"
    } else {
        "快速扫描"
    };
    primary_button(
        d,
        l.primary,
        primary_label,
        hover == Some(Hit::DashPrimary),
        true,
    );
    outline_button(
        d,
        l.secondary,
        "全盘扫描",
        hover == Some(Hit::DashSecondary),
        true,
    );

    // 三列统计
    if stats_w >= 180 && hero.w.0 >= 420 {
        let sx = rright(hero).saturating_sub(20 + stats_w);
        let col_w = stats_w / 3;
        let mut i = 0usize;
        let mut num = [0u8; 12];
        while i < 3 {
            let cx = sx.saturating_add((i as u16) * col_w);
            if i > 0 {
                vline(
                    d,
                    cx.saturating_sub(4),
                    hero.y().saturating_add(38),
                    48,
                    Palette::BORDER_SOFT,
                );
            }
            let value = match i {
                0 => fmt_u32(sec.files_scanned(), &mut num),
                1 => fmt_u32(sec.quarantine_len() as u32, &mut num),
                _ => fmt_u32(sec.daily_version(), &mut num),
            };
            let caption = match i {
                0 => "已扫描",
                1 => "隔离区",
                _ => "特征库",
            };
            centered_text(
                d,
                rect(cx, hero.y().saturating_add(34), col_w, 28),
                value,
                Palette::TEXT,
                2,
                true,
            );
            centered_text(
                d,
                rect(cx, hero.y().saturating_add(66), col_w, 16),
                caption,
                Palette::TEXT3,
                1,
                false,
            );
            i += 1;
        }
    }

    // 防护组件
    active_text(
        d,
        l.comp_title,
        "防护组件",
        Palette::TEXT2,
        1,
        true,
    );
    right_text(
        d,
        l.comp_title,
        "ClamAV 组件映射",
        Palette::TEXT3,
        1,
        false,
    );
    let mut i = 0usize;
    while i < 4 {
        let c = l.comps[i];
        card(d, c, 12);
        let (icon, soft_bg, fg, status, status_color) = match i {
            0 => {
                if sec.scan_state() == ScanState::Scanning {
                    (SecurityIcon::Search, Palette::INFO_SOFT, Palette::INFO, "扫描中", Palette::INFO)
                } else {
                    (SecurityIcon::Search, Palette::INFO_SOFT, Palette::INFO, "就绪", Palette::OK)
                }
            }
            1 => {
                if sec.daemon_on() {
                    (SecurityIcon::Activity, Palette::OK_SOFT, Palette::OK, "运行中", Palette::OK)
                } else {
                    (SecurityIcon::Activity, Palette::WARN_SOFT, Palette::WARN, "已停止", Palette::WARN)
                }
            }
            2 => {
                if sec.update_state() == UpdateState::Checking {
                    (SecurityIcon::Refresh, Palette::ACCENT_SOFT, Palette::ACCENT, "更新中", Palette::INFO)
                } else if sec.just_updated() {
                    (SecurityIcon::Refresh, Palette::ACCENT_SOFT, Palette::ACCENT, "已更新", Palette::OK)
                } else {
                    (SecurityIcon::Refresh, Palette::ACCENT_SOFT, Palette::ACCENT, "最新", Palette::OK)
                }
            }
            _ => {
                if sec.realtime_on() {
                    (SecurityIcon::Shield, Palette::OK_SOFT, Palette::OK, "已开启", Palette::OK)
                } else {
                    (SecurityIcon::Shield, Palette::WARN_SOFT, Palette::WARN, "已关闭", Palette::WARN)
                }
            }
        };
        let compact_card = c.h.0 < 80;
        let ib = rect(c.x().saturating_add(12), c.y().saturating_add(11), 32, 32);
        icon_badge(d, ib, 9, soft_bg, icon, fg, 18);
        let tx = c.x().saturating_add(52);
        let name = COMPONENTS[i].name;
        active_text(
            d,
            rect(tx, c.y().saturating_add(10), c.w.0.saturating_sub(52 + 52), 18),
            name,
            Palette::TEXT,
            1,
            true,
        );
        right_text(
            d,
            rect(rright(c).saturating_sub(52), c.y().saturating_add(10), 42, 18),
            status,
            status_color,
            1,
            true,
        );
        active_text(
            d,
            rect(tx, c.y().saturating_add(28), c.w.0.saturating_sub(52 + 12), 14),
            COMPONENTS[i].role,
            Palette::TEXT3,
            1,
            false,
        );
        let detail_y = if compact_card { 44 } else { 54 };
        if c.h.0 >= detail_y + 16 {
            active_text(
                d,
                rect(
                    c.x().saturating_add(12),
                    c.y().saturating_add(detail_y),
                    c.w.0.saturating_sub(24),
                    16,
                ),
                COMPONENTS[i].detail,
                Palette::TEXT2,
                1,
                false,
            );
        }
        i += 1;
    }

    // 最近活动
    active_text(d, l.recent_title, "最近活动", Palette::TEXT2, 1, true);
    let link_hover = hover == Some(Hit::DashLogsLink);
    if link_hover {
        d.fill_round(l.recent_link, 6, Palette::HOVER);
    }
    centered_text(
        d,
        l.recent_link,
        "查看全部",
        Palette::ACCENT,
        1,
        true,
    );
    d.clickable(l.recent_link);
    card(d, l.recent, 12);
    let mut slot = 0usize;
    while slot < l.recent_rows {
        let Some(entry) = sec.log(slot) else {
            break;
        };
        let row_y = l.recent.y().saturating_add(10 + (slot as u16) * 30);
        d.fill_round(
            rect(l.recent.x().saturating_add(18), row_y.saturating_add(11), 6, 6),
            3,
            log_kind_color(entry.kind()),
        );
        let text_x = l.recent.x().saturating_add(32);
        let text_w = rright(l.recent).saturating_sub(72).saturating_sub(text_x);
        active_text(
            d,
            rect(text_x, row_y, text_w, 28),
            entry.text(),
            Palette::TEXT,
            1,
            false,
        );
        let mut tb = [0u8; 8];
        let ts = log_time(&entry, &mut tb);
        right_text(
            d,
            rect(rright(l.recent).saturating_sub(64), row_y, 48, 28),
            ts,
            Palette::TEXT3,
            1,
            false,
        );
        if slot + 1 < l.recent_rows {
            hline(
                d,
                l.recent.x().saturating_add(16),
                row_y.saturating_add(29),
                l.recent.w.0.saturating_sub(32),
                Palette::BORDER_SOFT,
            );
        }
        slot += 1;
    }
}

// ----------------------------------------------------------------------
// 扫描
// ----------------------------------------------------------------------

fn paint_scan(sec: &Security, d: &mut dyn SecurityDraw, f: &Frame, hover: Option<Hit>) {
    let l = scan_layout(f);
    let scanning = sec.scan_state() == ScanState::Scanning;

    let mut i = 0usize;
    while i < 3 {
        let kind = ScanKind::ALL[i];
        let r = l.profiles[i];
        let selected = sec.scan_kind() == kind;
        let hovered = !scanning && hover == Some(Hit::ScanProfile(kind));
        let bg = if selected {
            0xFF_FFF8F6
        } else if hovered {
            Palette::CARD_SOFT
        } else {
            Palette::CARD
        };
        d.fill_round(r, 12, bg);
        d.stroke_round(
            r,
            12,
            if selected { 2 } else { 1 },
            if selected { Palette::ACCENT } else { Palette::BORDER },
        );
        let icon = match kind {
            ScanKind::Quick => SecurityIcon::Search,
            ScanKind::Full => SecurityIcon::Activity,
            ScanKind::Custom => SecurityIcon::Folder,
        };
        let ib = rect(r.x().saturating_add(12), r.y().saturating_add(12), 32, 32);
        icon_badge(
            d,
            ib,
            9,
            if selected {
                Palette::ACCENT_SOFT
            } else {
                Palette::INFO_SOFT
            },
            icon,
            if selected {
                Palette::ACCENT
            } else {
                Palette::INFO
            },
            18,
        );
        let tx = r.x().saturating_add(52);
        active_text(
            d,
            rect(tx, r.y().saturating_add(11), r.w.0.saturating_sub(52 + 46), 20),
            kind.title(),
            Palette::TEXT,
            1,
            true,
        );
        active_text(
            d,
            rect(tx, r.y().saturating_add(31), r.w.0.saturating_sub(52 + 12), 16),
            kind.detail(),
            Palette::TEXT2,
            1,
            false,
        );
        if selected {
            pill(
                d,
                rect(rright(r).saturating_sub(44), r.y().saturating_add(11), 34, 18),
                Palette::ACCENT_SOFT,
                "已选",
                Palette::ACCENT,
            );
        }
        let hint_y = rbottom(r).saturating_sub(24);
        active_text(
            d,
            rect(r.x().saturating_add(12), hint_y, r.w.0.saturating_sub(24), 16),
            kind.hint(),
            Palette::TEXT3,
            1,
            false,
        );
        if !scanning {
            d.clickable(r);
        }
        i += 1;
    }

    // 操作按钮
    if scanning {
        draw_button(
            d,
            l.action,
            "停止扫描",
            Palette::ACCENT_SOFT,
            Palette::ACCENT_SOFT2,
            Palette::ACCENT_BORDER,
            Palette::ACCENT,
            hover == Some(Hit::ScanAction),
            true,
        );
    } else {
        let label = match sec.scan_state() {
            ScanState::Done | ScanState::Stopped => "重新扫描",
            _ => "开始扫描",
        };
        primary_button(
            d,
            l.action,
            label,
            hover == Some(Hit::ScanAction),
            true,
        );
    }
    let action_text_x = rright(l.action).saturating_add(14);
    let action_text_w = rright(f.body).saturating_sub(action_text_x);
    let action_buf = match sec.scan_state() {
        ScanState::Scanning => Buf::new().push_str("正在检查 · 本地特征库 daily.cvd"),
        ScanState::Done => Buf::new()
            .push_str("上次扫描完成 · 检出 ")
            .push_u32(sec.last_scan_found() as u32)
            .push_str(" 项"),
        ScanState::Stopped => Buf::new().push_str("扫描已停止 · 已保留检出结果"),
        ScanState::Idle => Buf::new().push_str("选择扫描方式后开始检查"),
    };
    active_text(
        d,
        rect(action_text_x, l.action.y(), action_text_w, l.action.h.0),
        action_buf.as_str(),
        Palette::TEXT2,
        1,
        false,
    );

    // 进度卡
    let pr = l.progress;
    card(d, pr, 12);
    let mut ver = [0u8; 12];
    let vs = fmt_u32(sec.daily_version(), &mut ver);
    match sec.scan_state() {
        ScanState::Scanning => {
            let pct = (sec.scan_progress() as u32 + 5) / 10;
            let mut pct_buf = [0u8; 12];
            let ps = fmt_u32(pct, &mut pct_buf);
            let path = sec.scan_current_path().unwrap_or("准备中");
            let title_buf = Buf::new().push_str("正在扫描：").push_str(path);
            active_text(
                d,
                rect(pr.x().saturating_add(18), pr.y().saturating_add(12), pr.w.0.saturating_sub(112), 22),
                title_buf.as_str(),
                Palette::TEXT,
                1,
                true,
            );
            let pct_str = Buf::new().push_str(ps).push_str("%");
            right_text(
                d,
                rect(rright(pr).saturating_sub(76), pr.y().saturating_add(12), 58, 22),
                pct_str.as_str(),
                Palette::ACCENT,
                1,
                true,
            );
            progress_bar(
                d,
                rect(pr.x().saturating_add(18), pr.y().saturating_add(42), pr.w.0.saturating_sub(36), 8),
                sec.scan_progress(),
                Palette::ACCENT,
            );
            let checked = Buf::new()
                .push_str("已检查 ")
                .push_u32(sec.scan_pos() as u32)
                .push_str(" / ")
                .push_u32(sec.scan_len() as u32)
                .push_str(" 项 · 检出 ")
                .push_u32(sec.finding_len() as u32)
                .push_str(" 项");
            active_text(
                d,
                rect(pr.x().saturating_add(18), pr.y().saturating_add(58), pr.w.0.saturating_sub(150), 16),
                checked.as_str(),
                Palette::TEXT2,
                1,
                false,
            );
            let db = Buf::new().push_str("daily.cvd ").push_str(vs);
            right_text(
                d,
                rect(rright(pr).saturating_sub(130), pr.y().saturating_add(58), 112, 16),
                db.as_str(),
                Palette::TEXT3,
                1,
                false,
            );
        }
        ScanState::Done | ScanState::Stopped => {
            let done = sec.scan_state() == ScanState::Done;
            let pending = sec.pending_findings() as u32;
            let handled = sec.finding_len().saturating_sub(sec.pending_findings()) as u32;
            let (title_buf, color, fill) = if done {
                if pending > 0 {
                    (
                        Buf::new()
                            .push_str("扫描完成 · 发现 ")
                            .push_u32(pending)
                            .push_str(" 项威胁"),
                        Palette::ACCENT,
                        Palette::ACCENT,
                    )
                } else {
                    (
                        Buf::new().push_str("扫描完成 · 未发现待处理威胁"),
                        Palette::OK,
                        Palette::OK,
                    )
                }
            } else {
                (
                    Buf::new()
                        .push_str("扫描已停止 · 已检查 ")
                        .push_u32(sec.last_scan_files() as u32)
                        .push_str(" 项"),
                    Palette::WARN,
                    Palette::WARN,
                )
            };
            active_text(
                d,
                rect(pr.x().saturating_add(18), pr.y().saturating_add(14), pr.w.0.saturating_sub(150), 22),
                title_buf.as_str(),
                color,
                1,
                true,
            );
            let db = Buf::new().push_str("daily.cvd ").push_str(vs);
            right_text(
                d,
                rect(rright(pr).saturating_sub(130), pr.y().saturating_add(14), 112, 22),
                db.as_str(),
                Palette::TEXT3,
                1,
                false,
            );
            progress_bar(
                d,
                rect(pr.x().saturating_add(18), pr.y().saturating_add(44), pr.w.0.saturating_sub(36), 8),
                sec.scan_progress(),
                fill,
            );
            let detail = Buf::new()
                .push_str("共检查 ")
                .push_u32(sec.last_scan_files() as u32)
                .push_str(" 项 · 待处理 ")
                .push_u32(pending)
                .push_str(" 项 · 已处置 ")
                .push_u32(handled)
                .push_str(" 项");
            active_text(
                d,
                rect(pr.x().saturating_add(18), pr.y().saturating_add(60), pr.w.0.saturating_sub(36), 16),
                detail.as_str(),
                Palette::TEXT2,
                1,
                false,
            );
        }
        ScanState::Idle => {
            let ib = rect(pr.x().saturating_add(18), pr.y().saturating_add(16), 38, 38);
            icon_badge(
                d,
                ib,
                11,
                Palette::ACCENT_SOFT,
                SecurityIcon::Shield,
                Palette::ACCENT,
                20,
            );
            active_text(
                d,
                rect(pr.x().saturating_add(68), pr.y().saturating_add(14), pr.w.0.saturating_sub(86), 20),
                "等待开始扫描",
                Palette::TEXT,
                1,
                true,
            );
            active_text(
                d,
                rect(pr.x().saturating_add(68), pr.y().saturating_add(36), pr.w.0.saturating_sub(86), 18),
                "扫描仅使用本地特征库，不联网上传文件",
                Palette::TEXT2,
                1,
                false,
            );
            right_text(
                d,
                rect(rright(pr).saturating_sub(150), pr.y().saturating_add(14), 132, 20),
                "clamscan 参考",
                Palette::TEXT3,
                1,
                false,
            );
        }
    }

    // 结果卡
    let res = l.results;
    card(d, res, 12);
    active_text(
        d,
        rect(res.x().saturating_add(18), res.y().saturating_add(8), 140, 22),
        "扫描结果",
        Palette::TEXT,
        1,
        true,
    );
    let pending = sec.pending_findings() as u32;
    let handled = (sec.finding_len() as u32).saturating_sub(pending);
    let summary = Buf::new()
        .push_str("待处理 ")
        .push_u32(pending)
        .push_str(" · 已处置 ")
        .push_u32(handled);
    right_text(
        d,
        rect(rright(res).saturating_sub(218), res.y().saturating_add(8), 200, 22),
        summary.as_str(),
        Palette::TEXT2,
        1,
        false,
    );

    if sec.finding_len() == 0 {
        let empty_y = res.y().saturating_add(38);
        let center_x = res.x().saturating_add(res.w.0 / 2).saturating_sub(22);
        let (bg, icon, color, title) = if scanning {
            (
                Palette::INFO_SOFT,
                SecurityIcon::Search,
                Palette::INFO,
                "扫描进行中，暂未检出威胁",
            )
        } else if sec.scan_state() == ScanState::Done {
            (Palette::OK_SOFT, SecurityIcon::Check, Palette::OK, "未发现威胁")
        } else {
            (
                Palette::ACCENT_SOFT,
                SecurityIcon::Shield,
                Palette::ACCENT,
                "尚无扫描结果",
            )
        };
        icon_badge(d, rect(center_x, empty_y, 44, 44), 13, bg, icon, color, 22);
        centered_text(
            d,
            rect(res.x().saturating_add(16), empty_y.saturating_add(52), res.w.0.saturating_sub(32), 20),
            title,
            Palette::TEXT,
            1,
            true,
        );
        let sub = if scanning {
            "检出条目会实时出现在这里"
        } else {
            "选择扫描方式并开始检查"
        };
        centered_text(
            d,
            rect(res.x().saturating_add(16), empty_y.saturating_add(74), res.w.0.saturating_sub(32), 18),
            sub,
            Palette::TEXT3,
            1,
            false,
        );
    } else {
        let mut i = 0usize;
        while i < sec.finding_len() && i < l.results_rows {
            let Some(fi) = sec.finding(i) else {
                break;
            };
            let Some(row) = finding_row(&l, i) else {
                break;
            };
            d.fill_round(row, 10, Palette::CARD_SOFT);
            let target = TARGETS
                .get(fi.target as usize)
                .copied()
                .unwrap_or(TARGETS[0]);
            let pending_row = fi.resolved == FINDING_PENDING;
            let (ib_bg, ib_fg) = if pending_row {
                (Palette::ACCENT_SOFT, Palette::ACCENT)
            } else {
                (Palette::OK_SOFT, Palette::OK)
            };
            icon_badge(
                d,
                rect(row.x().saturating_add(10), row.y().saturating_add(7), 28, 28),
                8,
                if fi.resolved == FINDING_IGNORED {
                    Palette::CHIP_BG
                } else {
                    ib_bg
                },
                SecurityIcon::FileText,
                if fi.resolved == FINDING_IGNORED {
                    Palette::TEXT3
                } else {
                    ib_fg
                },
                15,
            );
            let tx = row.x().saturating_add(48);
            let right_area = 164u16.min(row.w.0 / 2);
            let text_w = row.w.0.saturating_sub(48 + right_area + 8);
            active_text(
                d,
                rect(tx, row.y().saturating_add(4), text_w, 18),
                target.path,
                Palette::TEXT,
                1,
                true,
            );
            active_text(
                d,
                rect(tx, row.y().saturating_add(21), text_w, 16),
                target.verdict.threat_name(),
                if pending_row {
                    Palette::ACCENT
                } else {
                    Palette::TEXT3
                },
                1,
                false,
            );
            if pending_row {
                if let Some(qr) = finding_quarantine_btn(&l, i) {
                    draw_button(
                        d,
                        qr,
                        "隔离",
                        Palette::ACCENT,
                        Palette::ACCENT_HOVER,
                        0,
                        Palette::WHITE,
                        hover == Some(Hit::QuarantineFinding(i as u8)),
                        true,
                    );
                }
                if let Some(ir) = finding_ignore_btn(&l, i) {
                    soft_button(
                        d,
                        ir,
                        "忽略",
                        hover == Some(Hit::IgnoreFinding(i as u8)),
                    );
                }
            } else {
                let (bg, fg, label) = match fi.resolved {
                    FINDING_QUARANTINED => (Palette::OK_SOFT, Palette::OK, "已隔离"),
                    FINDING_IGNORED => (Palette::CHIP_BG, Palette::TEXT2, "已忽略"),
                    _ => (Palette::ACCENT_SOFT, Palette::ACCENT, "已删除"),
                };
                pill(
                    d,
                    rect(rright(row).saturating_sub(76), row.y().saturating_add(9), 64, 24),
                    bg,
                    label,
                    fg,
                );
            }
            i += 1;
        }
    }
}

// ----------------------------------------------------------------------
// 隔离区
// ----------------------------------------------------------------------

fn paint_quarantine(sec: &Security, d: &mut dyn SecurityDraw, f: &Frame, hover: Option<Hit>) {
    let l = quar_layout(f);
    let qn = sec.quarantine_len();

    // 顶部摘要卡
    let s = l.summary;
    card(d, s, 12);
    icon_badge(
        d,
        rect(s.x().saturating_add(18), s.y().saturating_add(16), 40, 40),
        12,
        Palette::ACCENT_SOFT,
        SecurityIcon::Folder,
        Palette::ACCENT,
        22,
    );
    active_text(
        d,
        rect(s.x().saturating_add(70), s.y().saturating_add(10), s.w.0.saturating_sub(190), 20),
        "隔离区文件",
        Palette::TEXT,
        1,
        true,
    );
    let sub = Buf::new()
        .push_u32(qn as u32)
        .push_str(" 个文件 · 已从原路径移除，可恢复或彻底删除");
    active_text(
        d,
        rect(s.x().saturating_add(70), s.y().saturating_add(32), s.w.0.saturating_sub(190), 18),
        sub.as_str(),
        Palette::TEXT2,
        1,
        false,
    );
    danger_button(
        d,
        l.clear,
        "全部删除",
        hover == Some(Hit::QuarantineClear),
        qn > 0,
    );

    // 表卡
    let t = l.table;
    card(d, t, 12);
    let hdr_y = t.y().saturating_add(8);
    active_text(
        d,
        rect(t.x().saturating_add(18), hdr_y, 180, 22),
        "原文件路径",
        Palette::TEXT3,
        1,
        true,
    );
    active_text(
        d,
        rect(t.x().saturating_add(t.w.0 * 48 / 100), hdr_y, 180, 22),
        "威胁名称",
        Palette::TEXT3,
        1,
        true,
    );
    right_text(
        d,
        rect(rright(t).saturating_sub(260), hdr_y, 70, 22),
        "大小",
        Palette::TEXT3,
        1,
        true,
    );
    right_text(
        d,
        rect(rright(t).saturating_sub(144), hdr_y, 126, 22),
        "操作",
        Palette::TEXT3,
        1,
        true,
    );
    hline(
        d,
        t.x().saturating_add(12),
        t.y().saturating_add(32),
        t.w.0.saturating_sub(24),
        Palette::BORDER_SOFT,
    );

    if qn == 0 {
        let empty_y = t.y().saturating_add(54);
        let cx = t.x().saturating_add(t.w.0 / 2).saturating_sub(24);
        icon_badge(
            d,
            rect(cx, empty_y, 48, 48),
            14,
            Palette::OK_SOFT,
            SecurityIcon::Check,
            Palette::OK,
            24,
        );
        centered_text(
            d,
            rect(t.x().saturating_add(18), empty_y.saturating_add(58), t.w.0.saturating_sub(36), 20),
            "隔离区为空",
            Palette::TEXT,
            1,
            true,
        );
        centered_text(
            d,
            rect(t.x().saturating_add(18), empty_y.saturating_add(80), t.w.0.saturating_sub(36), 18),
            "扫描检出的威胁隔离后会显示在这里",
            Palette::TEXT3,
            1,
            false,
        );
        return;
    }

    let start = sec.q_scroll() as usize;
    d.set_clip(rect(
        t.x().saturating_add(2),
        t.y().saturating_add(34),
        t.w.0.saturating_sub(4),
        t.h.0.saturating_sub(36),
    ));
    let mut slot = 0usize;
    while slot < l.visible_rows {
        let abs = start + slot;
        let Some(entry) = sec.quarantine_entry(abs) else {
            break;
        };
        let row = q_row_rect(&l, slot);
        d.fill_round(row, 10, Palette::CARD_SOFT);
        icon_badge(
            d,
            rect(row.x().saturating_add(8), row.y().saturating_add(9), 26, 26),
            8,
            Palette::ACCENT_SOFT,
            SecurityIcon::FileText,
            Palette::ACCENT,
            14,
        );
        let path_x = row.x().saturating_add(40);
        let path_w = (row.w.0 * 30 / 100).clamp(150, 200);
        active_text(
            d,
            rect(path_x, row.y().saturating_add(13), path_w, 18),
            entry.path(),
            Palette::TEXT,
            1,
            true,
        );
        let threat_x = path_x.saturating_add(path_w).saturating_add(10);
        let del_r = q_delete_btn(&l, slot);
        let res_r = q_restore_btn(&l, slot);
        let size_x = res_r.x().saturating_sub(10 + 58);
        let threat_w = size_x.saturating_sub(threat_x).saturating_sub(8);
        active_text(
            d,
            rect(threat_x, row.y().saturating_add(13), threat_w, 18),
            entry.threat(),
            Palette::ACCENT,
            1,
            false,
        );
        let mut sb = [0u8; 16];
        let ss = fmt_size(entry.size(), &mut sb);
        right_text(
            d,
            rect(size_x, row.y().saturating_add(13), 58, 18),
            ss,
            Palette::TEXT2,
            1,
            false,
        );
        soft_button(
            d,
            res_r,
            "恢复",
            hover == Some(Hit::QuarantineRestore(abs as u8)),
        );
        danger_button(
            d,
            del_r,
            "删除",
            hover == Some(Hit::QuarantineDelete(abs as u8)),
            true,
        );
        slot += 1;
    }
    d.clear_clip();

    // 滚动条
    if qn > l.visible_rows && l.visible_rows > 0 {
        let track_y = t.y().saturating_add(40);
        let track_h = t.h.0.saturating_sub(52);
        if track_h > 8 {
            let x = rright(t).saturating_sub(10);
            d.fill_round(rect(x, track_y, 3, track_h), 1, Palette::TRACK);
            let th = ((track_h as u32 * l.visible_rows as u32) / qn as u32).max(12) as u16;
            let max_start = qn.saturating_sub(l.visible_rows) as u32;
            let off = if max_start == 0 {
                0
            } else {
                (((track_h - th) as u32 * sec.q_scroll() as u32) / max_start) as u16
            };
            d.fill_round(
                rect(x, track_y.saturating_add(off), 3, th),
                1,
                Palette::TEXT3,
            );
        }
    }
}

// ----------------------------------------------------------------------
// 更新
// ----------------------------------------------------------------------

fn paint_updates(sec: &Security, d: &mut dyn SecurityDraw, f: &Frame, hover: Option<Hit>) {
    let l = updates_layout(f);
    let checking = sec.update_state() == UpdateState::Checking;
    let updated = sec.just_updated();

    // 顶部状态卡
    let top = l.top;
    card(d, top, 12);
    icon_badge(
        d,
        rect(top.x().saturating_add(22), top.y().saturating_add(20), 52, 52),
        16,
        Palette::ACCENT_SOFT,
        SecurityIcon::Refresh,
        Palette::ACCENT,
        28,
    );
    let tx = top.x().saturating_add(92);
    let title = if checking {
        "正在检查更新"
    } else if updated {
        "特征库已更新"
    } else {
        "特征库已是最新"
    };
    active_text(
        d,
        rect(tx, top.y().saturating_add(20), top.w.0.saturating_sub(92 + 144), 28),
        title,
        Palette::TEXT,
        2,
        true,
    );
    let mut ver = [0u8; 12];
    let vs = fmt_u32(sec.daily_version(), &mut ver);
    let sub = if checking {
        let pct = (sec.update_progress() as u32 + 5) / 10;
        let mut pb = [0u8; 12];
        let ps = fmt_u32(pct, &mut pb);
        Buf::new()
            .push_str("freshclam 正在同步 daily.cvd · ")
            .push_str(ps)
            .push_str("%")
    } else if updated {
        Buf::new()
            .push_str("daily.cvd 已更新至 ")
            .push_str(vs)
            .push_str(" · 重新加载完成")
    } else {
        Buf::new().push_str("上次检查：刚刚 · 更新源 database.clamav.net")
    };
    active_text(
        d,
        rect(tx, top.y().saturating_add(52), top.w.0.saturating_sub(92 + 144), 18),
        sub.as_str(),
        Palette::TEXT2,
        1,
        false,
    );
    if checking {
        progress_bar(
            d,
            rect(tx, top.y().saturating_add(82), top.w.0.saturating_sub(92 + 148), 8),
            sec.update_progress(),
            Palette::ACCENT,
        );
        if top.h.0 >= 140 {
            active_text(
                d,
                rect(tx, top.y().saturating_add(100), top.w.0.saturating_sub(92 + 148), 16),
                "保持窗口打开，freshclam 完成后自动切换特征库版本",
                Palette::TEXT3,
                1,
                false,
            );
        }
    }
    if checking {
        draw_button(
            d,
            l.check,
            "更新中",
            Palette::CARD_SOFT,
            Palette::CARD_SOFT,
            Palette::BORDER,
            Palette::TEXT3,
            false,
            false,
        );
    } else {
        primary_button(
            d,
            l.check,
            "检查更新",
            hover == Some(Hit::CheckUpdate),
            true,
        );
    }

    // 三张特征库版本卡
    let names = ["daily.cvd", "main.cvd", "bytecode.cvd"];
    let roles = ["病毒特征库 · 62.9 MB", "基础特征库 · 161.2 MB", "字节码规则 · 3.4 MB"];
    let vals = [sec.daily_version(), sec.main_version(), sec.bytecode_version()];
    let mut i = 0usize;
    while i < 3 {
        let c = l.versions[i];
        card(d, c, 12);
        active_text(
            d,
            rect(c.x().saturating_add(16), c.y().saturating_add(10), c.w.0.saturating_sub(76), 18),
            names[i],
            Palette::TEXT,
            1,
            true,
        );
        pill(
            d,
            rect(rright(c).saturating_sub(54), c.y().saturating_add(10), 38, 18),
            Palette::OK_SOFT,
            "最新",
            Palette::OK,
        );
        let mut vb = [0u8; 12];
        let value = fmt_u32(vals[i], &mut vb);
        active_text(
            d,
            rect(c.x().saturating_add(16), c.y().saturating_add(30), c.w.0.saturating_sub(32), 28),
            value,
            Palette::TEXT,
            2,
            true,
        );
        let role_y = if c.h.0 < 82 { 58 } else { 62 };
        if c.h.0 >= role_y + 14 {
            active_text(
                d,
                rect(c.x().saturating_add(16), c.y().saturating_add(role_y), c.w.0.saturating_sub(32), 14),
                roles[i],
                Palette::TEXT3,
                1,
                false,
            );
        }
        i += 1;
    }

    // 组件与引擎卡
    let b = l.bottom;
    if b.h.0 < 60 || b.w.0 < 200 {
        return;
    }
    card(d, b, 12);
    active_text(
        d,
        rect(b.x().saturating_add(18), b.y().saturating_add(12), 240, 20),
        "ClamAV 组件与引擎",
        Palette::TEXT,
        1,
        true,
    );
    right_text(
        d,
        rect(rright(b).saturating_sub(218), b.y().saturating_add(12), 200, 20),
        "本地签名引擎原型",
        Palette::TEXT3,
        1,
        false,
    );
    let split_x = b.x().saturating_add(b.w.0 * 55 / 100);
    let mut row = 0usize;
    while row < l.bottom_rows && row < COMPONENT_COUNT {
        let ry = b.y().saturating_add(40).saturating_add((row as u16) * 24);
        if ry + 16 > rbottom(b).saturating_sub(8) {
            break;
        }
        let comp: Component = COMPONENTS[row];
        active_text(
            d,
            rect(b.x().saturating_add(18), ry, 80, 16),
            comp.name,
            Palette::TEXT,
            1,
            true,
        );
        active_text(
            d,
            rect(b.x().saturating_add(100), ry, 72, 16),
            comp.role,
            Palette::TEXT3,
            1,
            false,
        );
        let detail_x = b.x().saturating_add(176);
        let detail_w = split_x.saturating_sub(14 + detail_x);
        if detail_w > 20 {
            active_text(
                d,
                rect(detail_x, ry, detail_w, 16),
                comp.detail,
                Palette::TEXT2,
                1,
                false,
            );
        }
        row += 1;
    }
    if b.h.0 >= 96 && b.w.0 >= 420 {
        vline(
            d,
            split_x,
            b.y().saturating_add(38),
            b.h.0.saturating_sub(50),
            Palette::BORDER_SOFT,
        );
        let rx = split_x.saturating_add(16);
        let rw = rright(b).saturating_sub(16).saturating_sub(rx);
        let lines = [
            "引擎   Aurora 安全中心 1.0.0",
            "参考   Cisco-Talos / ClamAV 组件拆分",
            "范围   clamscan · clamd · freshclam · clamonacc",
            "       clamdtop · sigtool",
            "说明   本地签名原型，未集成 libclamav",
            "更新源 database.clamav.net",
        ];
        let mut k = 0usize;
        while k < lines.len() {
            let ly = b.y().saturating_add(40).saturating_add((k as u16) * 22);
            if ly + 16 > rbottom(b).saturating_sub(8) {
                break;
            }
            active_text(
                d,
                rect(rx, ly, rw, 16),
                lines[k],
                if k == 0 { Palette::TEXT } else { Palette::TEXT2 },
                1,
                k == 0,
            );
            k += 1;
        }
    }
}

// ----------------------------------------------------------------------
// 日志
// ----------------------------------------------------------------------

fn paint_logs(sec: &Security, d: &mut dyn SecurityDraw, f: &Frame, hover: Option<Hit>) {
    let l = logs_layout(f);
    let mut i = 0usize;
    while i < 5 {
        let r = l.chips[i];
        let active = log_filter_active(sec, i);
        let hovered = hover == Some(Hit::LogFilter(i as u8));
        if active {
            d.fill_round(r, 15, Palette::ACCENT);
        } else if hovered {
            d.fill_round(r, 15, Palette::HOVER);
            d.stroke_round(r, 15, 1, Palette::BORDER);
        } else {
            d.fill_round(r, 15, Palette::CARD);
            d.stroke_round(r, 15, 1, Palette::BORDER);
        }
        centered_text(
            d,
            r,
            LOG_FILTERS[i],
            if active {
                Palette::WHITE
            } else {
                Palette::TEXT2
            },
            1,
            active,
        );
        d.clickable(r);
        i += 1;
    }

    let c = l.card;
    card(d, c, 12);
    let total = sec.filtered_log_len();
    if total == 0 {
        let cy = c.y().saturating_add(c.h.0 / 4);
        let cx = c.x().saturating_add(c.w.0 / 2).saturating_sub(22);
        icon_badge(
            d,
            rect(cx, cy, 44, 44),
            13,
            Palette::CHIP_BG,
            SecurityIcon::FileText,
            Palette::TEXT3,
            22,
        );
        centered_text(
            d,
            rect(c.x().saturating_add(18), cy.saturating_add(54), c.w.0.saturating_sub(36), 20),
            "暂无该类别日志",
            Palette::TEXT,
            1,
            true,
        );
        centered_text(
            d,
            rect(c.x().saturating_add(18), cy.saturating_add(76), c.w.0.saturating_sub(36), 18),
            "切换筛选或执行扫描、更新后会记录事件",
            Palette::TEXT3,
            1,
            false,
        );
        return;
    }

    let start = sec.log_scroll() as usize;
    d.set_clip(rect(
        c.x().saturating_add(2),
        c.y().saturating_add(4),
        c.w.0.saturating_sub(4),
        c.h.0.saturating_sub(8),
    ));
    let mut slot = 0usize;
    while slot < l.visible_rows {
        let Some(entry) = sec.filtered_log(start + slot) else {
            break;
        };
        let row_y = c.y().saturating_add(8 + (slot as u16) * 36);
        d.fill_round(
            rect(c.x().saturating_add(18), row_y.saturating_add(15), 6, 6),
            3,
            log_kind_color(entry.kind()),
        );
        let tx = c.x().saturating_add(34);
        let tw = rright(c).saturating_sub(80).saturating_sub(tx);
        active_text(
            d,
            rect(tx, row_y, tw, 36),
            entry.text(),
            Palette::TEXT,
            1,
            false,
        );
        let mut tb = [0u8; 8];
        let ts = log_time(&entry, &mut tb);
        right_text(
            d,
            rect(rright(c).saturating_sub(68), row_y, 52, 36),
            ts,
            Palette::TEXT3,
            1,
            false,
        );
        hline(
            d,
            c.x().saturating_add(16),
            row_y.saturating_add(35),
            c.w.0.saturating_sub(32),
            Palette::BORDER_SOFT,
        );
        slot += 1;
    }
    d.clear_clip();

    if total > l.visible_rows && l.visible_rows > 0 {
        let track_y = c.y().saturating_add(14);
        let track_h = c.h.0.saturating_sub(28);
        if track_h > 8 {
            let x = rright(c).saturating_sub(10);
            d.fill_round(rect(x, track_y, 3, track_h), 1, Palette::TRACK);
            let th = ((track_h as u32 * l.visible_rows as u32) / total as u32).max(12) as u16;
            let max_start = total.saturating_sub(l.visible_rows) as u32;
            let off = if max_start == 0 {
                0
            } else {
                (((track_h - th) as u32 * sec.log_scroll() as u32) / max_start) as u16
            };
            d.fill_round(
                rect(x, track_y.saturating_add(off), 3, th),
                1,
                Palette::TEXT3,
            );
        }
    }
}

// ----------------------------------------------------------------------
// 设置
// ----------------------------------------------------------------------

fn settings_row(
    d: &mut dyn SecurityDraw,
    x: u16,
    y: u16,
    w: u16,
    label: &str,
    desc: &str,
    toggle_r: Rect,
    on: bool,
    hover: Option<Hit>,
    hit: Hit,
) {
    active_text(d, rect(x, y.saturating_add(3), w, 18), label, Palette::TEXT, 1, true);
    active_text(
        d,
        rect(x, y.saturating_add(20), w, 14),
        desc,
        Palette::TEXT3,
        1,
        false,
    );
    toggle(d, toggle_r, on, hover == Some(hit));
}

fn paint_settings(sec: &Security, d: &mut dyn SecurityDraw, f: &Frame, hover: Option<Hit>) {
    let l = settings_layout(f);

    // 卡片 0：防护
    let c0 = l.cards[0];
    card(d, c0, 12);
    active_text(
        d,
        rect(c0.x().saturating_add(16), c0.y().saturating_add(12), 160, 18),
        "防护",
        Palette::TEXT,
        1,
        true,
    );
    let row_w0 = c0.w.0.saturating_sub(16 + 56 + 12);
    let rows0 = [
        ("实时防护", "clamonacc · 监控文件访问", sec.realtime_on()),
        ("压缩包扫描", "libclamav · 递归检查归档", sec.archive_on()),
        ("系统通知", "发现威胁时显示提醒", sec.notify_on()),
    ];
    let mut i = 0usize;
    while i < 3 {
        let ry = c0.y().saturating_add(34 + (i as u16) * 38);
        settings_row(
            d,
            c0.x().saturating_add(16),
            ry,
            row_w0,
            rows0[i].0,
            rows0[i].1,
            l.toggles[i],
            rows0[i].2,
            hover,
            Hit::Toggle(i as u8),
        );
        i += 1;
    }

    // 卡片 1：扫描与更新
    let c1 = l.cards[1];
    if c1.h.0 >= 60 {
        card(d, c1, 12);
        active_text(
            d,
            rect(c1.x().saturating_add(16), c1.y().saturating_add(12), 180, 18),
            "扫描与更新",
            Palette::TEXT,
            1,
            true,
        );
        let label_w = c1.w.0.saturating_sub(16 + 150 + 12);
        active_text(
            d,
            rect(c1.x().saturating_add(16), c1.y().saturating_add(37), label_w, 18),
            "启发式等级",
            Palette::TEXT,
            1,
            true,
        );
        let cur = Buf::new()
            .push_str("当前：")
            .push_str(sec.heuristic_label())
            .push_str(" · 控制启发式检出敏感度");
        active_text(
            d,
            rect(c1.x().saturating_add(16), c1.y().saturating_add(54), label_w, 14),
            cur.as_str(),
            Palette::TEXT3,
            1,
            false,
        );
        let segs = ["低", "平衡", "高"];
        let mut k = 0usize;
        while k < 3 {
            let r = l.heur[k];
            let active = sec.heuristic() as usize == k;
            let hovered = hover == Some(Hit::Heuristic(k as u8));
            let bg = if active {
                Palette::ACCENT
            } else if hovered {
                Palette::HOVER
            } else {
                Palette::CHIP_BG
            };
            d.fill_round(r, 13, bg);
            centered_text(
                d,
                r,
                segs[k],
                if active {
                    Palette::WHITE
                } else {
                    Palette::TEXT2
                },
                1,
                active,
            );
            d.clickable(r);
            k += 1;
        }
        let row_w1 = c1.w.0.saturating_sub(16 + 56 + 12);
        let t1_y = c1.y().saturating_add(78);
        settings_row(
            d,
            c1.x().saturating_add(16),
            t1_y,
            row_w1,
            "自动更新特征库",
            "freshclam · 启动后检查",
            l.toggles[3],
            sec.auto_update(),
            hover,
            Hit::Toggle(3),
        );
        let t2_y = c1.y().saturating_add(112);
        settings_row(
            d,
            c1.x().saturating_add(16),
            t2_y,
            row_w1,
            "隔离前备份",
            "保留原始文件以便恢复",
            l.toggles[4],
            sec.backup_on(),
            hover,
            Hit::Toggle(4),
        );
    }

    // 卡片 2：守护进程
    let c2 = l.cards[2];
    card(d, c2, 12);
    active_text(
        d,
        rect(c2.x().saturating_add(16), c2.y().saturating_add(12), 180, 18),
        "守护进程",
        Palette::TEXT,
        1,
        true,
    );
    let row_w2 = c2.w.0.saturating_sub(16 + 56 + 12);
    active_text(
        d,
        rect(c2.x().saturating_add(16), c2.y().saturating_add(40), row_w2, 18),
        "clamd 守护进程",
        Palette::TEXT,
        1,
        true,
    );
    active_text(
        d,
        rect(c2.x().saturating_add(16), c2.y().saturating_add(57), row_w2, 14),
        "本地扫描服务 · 端口 3310",
        Palette::TEXT3,
        1,
        false,
    );
    toggle(
        d,
        l.toggles[5],
        sec.daemon_on(),
        hover == Some(Hit::Toggle(5)),
    );

    // 卡片 3：关于与卸载
    let c3 = l.cards[3];
    if c3.h.0 >= 60 {
        card(d, c3, 12);
        active_text(
            d,
            rect(c3.x().saturating_add(16), c3.y().saturating_add(12), 200, 18),
            "关于与卸载",
            Palette::TEXT,
            1,
            true,
        );
        let lines = [
            "Aurora 安全中心 1.0.0",
            "参考 Cisco-Talos / ClamAV 组件架构",
            "本地签名引擎原型 · 不集成 libclamav",
            "卸载：软件中心 → 已安装 → 安全中心 → 卸载",
            "卸载后窗口关闭，隔离区与日志状态全部清空",
        ];
        let mut k = 0usize;
        while k < lines.len() {
            let ly = c3.y().saturating_add(38).saturating_add((k as u16) * 24);
            if ly + 16 > rbottom(c3).saturating_sub(8) {
                break;
            }
            active_text(
                d,
                rect(c3.x().saturating_add(16), ly, c3.w.0.saturating_sub(32), 16),
                lines[k],
                if k == 0 { Palette::TEXT } else { Palette::TEXT2 },
                1,
                k == 0,
            );
            k += 1;
        }
    }
}