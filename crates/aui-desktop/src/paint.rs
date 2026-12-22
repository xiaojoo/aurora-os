//! 桌面绘制：壁纸、顶栏、桌面图标、窗口与六个内置应用、启动器、控制中心、右键菜单、指针。
//!
//! 所有绘制都经由 [`ClipTarget`] 裁剪到调用方给的脏矩形；构件优先用 `aui-shell` /
//! `aui-widgets` 的既有控件（`dock_button`、`window_frame`、`window_dot`、`sidebar_row`、
//! `file_row`、`segmented3`、`breadcrumb`），其余用常量矩形与 `draw_text` 拼装。

use aui_core::{Anim, PixelTarget, Point, Px, Rect};
use aui_render::TextStyle;
use aui_text::Metrics;
use aui_widgets::theme::color as tc;

use crate::apps::{EditorState, IconSize, SortKey, FILE_DIRS, ICONS, ICON_COUNT};
use crate::{
    accent_rgba, fmt_uptime, mix, on_accent, rect, rect_intersect, rgb, App, ClipTarget, Desktop,
    ACCENTS, ACCENT_NAMES, APP_COUNT, CALC_KEYS, DOCK_SLOTS, FILES_SIDEBAR_W, SETTINGS_SIDEBAR_W,
    TOPBAR_H, WALLPAPER_NAMES, WINDOW_TITLEBAR_H,
};

// 主题 token（24 位）提升为不透明 32 位，与 aui-widgets::theme 同值。
const C_BG0: u32 = rgb(tc::BG0);
const C_BG1: u32 = rgb(tc::BG1);
const C_BG2: u32 = rgb(tc::BG2);
const C_BG3: u32 = rgb(tc::BG3);
const C_LINE: u32 = rgb(tc::LINE);
const C_CARD: u32 = rgb(tc::CARD);
const C_DIVIDER: u32 = rgb(tc::DIVIDER);
const C_BTN: u32 = rgb(tc::BTN);
const C_TX: u32 = rgb(tc::TX);
const C_TX2: u32 = rgb(tc::TX2);
const C_TX3: u32 = rgb(tc::TX3);
const C_WARN: u32 = rgb(tc::WARN);
const C_WHITE: u32 = 0xFFFF_FFFF;
const C_BLACK: u32 = 0xFF07_0A11;
const C_TERM_BG: u32 = 0xFF07_0A10;
const C_SCRIM: u32 = 0xFF08_0B14;
const C_CLOSE: u32 = 0xFFE0_5F5A;
const C_MIN: u32 = 0xFFF2_B04C;
const C_MAX: u32 = 0xFF3D_D67C;

// ---------------------------------------------------------------------------
// 基础绘制
// ---------------------------------------------------------------------------

fn fill<T: PixelTarget>(t: &mut T, r: Rect, rgba: u32) {
    if r.w.0 == 0 || r.h.0 == 0 {
        return;
    }
    let x0 = r.origin.x.0;
    let x1 = x0.saturating_add(r.w.0);
    let y0 = r.origin.y.0;
    let y1 = y0.saturating_add(r.h.0);
    let mut y = y0;
    while y < y1 {
        t.fill_span(y, x0, x1, rgba);
        y += 1;
    }
}

fn stroke<T: PixelTarget>(t: &mut T, r: Rect, color: u32) {
    if r.w.0 < 2 || r.h.0 < 2 {
        return;
    }
    let x0 = r.origin.x.0;
    let y0 = r.origin.y.0;
    let x1 = x0 + r.w.0;
    let y1 = y0 + r.h.0;
    fill(t, rect(x0, y0, r.w.0, 1), color);
    fill(t, rect(x0, y1 - 1, r.w.0, 1), color);
    fill(t, rect(x0, y0, 1, r.h.0), color);
    fill(t, rect(x1 - 1, y0, 1, r.h.0), color);
}

fn stroke2<T: PixelTarget>(t: &mut T, r: Rect, color: u32) {
    if r.w.0 < 4 || r.h.0 < 4 {
        stroke(t, r, color);
        return;
    }
    stroke(t, r, color);
    stroke(
        t,
        rect(r.origin.x.0 + 1, r.origin.y.0 + 1, r.w.0 - 2, r.h.0 - 2),
        color,
    );
}

fn text<T: PixelTarget>(t: &mut T, s: &str, x: u16, y: u16, fg: u32, bg: Option<u32>) {
    let style = match bg {
        Some(b) => TextStyle::with_bg(fg, b),
        None => TextStyle::fg(fg),
    };
    let _ = aui_render::draw_text(t, s, Point { x: Px(x), y: Px(y) }, style);
}

fn text_w(s: &str) -> u16 {
    aui_text::line_width(s, Metrics::DEFAULT).0
}

fn text_center<T: PixelTarget>(t: &mut T, s: &str, cx: u16, y: u16, fg: u32, bg: Option<u32>) {
    let w = text_w(s);
    text(t, s, cx.saturating_sub(w / 2), y, fg, bg);
}

fn text_right<T: PixelTarget>(t: &mut T, s: &str, right: u16, y: u16, fg: u32, bg: Option<u32>) {
    let w = text_w(s);
    text(t, s, right.saturating_sub(w), y, fg, bg);
}

fn apply<T: PixelTarget>(t: &mut T, r: &aui_widgets::Rendered) {
    let _ = aui_render::execute(t, r.cmds());
}

fn dec(v: u32, out: &mut [u8]) -> usize {
    let mut tmp = [0u8; 10];
    let mut i = 10usize;
    let mut x = v;
    loop {
        i -= 1;
        tmp[i] = b'0' + (x % 10) as u8;
        x /= 10;
        if x == 0 {
            break;
        }
    }
    let n = (10 - i).min(out.len());
    out[..n].copy_from_slice(&tmp[i..i + n]);
    n
}

fn dec_str(v: u32, out: &mut [u8; 12]) -> &str {
    let mut n = dec(v, out);
    if n == 0 {
        out[0] = b'0';
        n = 1;
    }
    core::str::from_utf8(&out[..n]).unwrap_or("0")
}

fn join_into<'a>(buf: &'a mut [u8; 96], parts: &[&str]) -> &'a str {
    let mut n = 0usize;
    for p in parts {
        let b = p.as_bytes();
        let c = b.len().min(96 - n);
        buf[n..n + c].copy_from_slice(&b[..c]);
        n += c;
    }
    core::str::from_utf8(&buf[..n]).unwrap_or("")
}

fn dims_str(buf: &mut [u8; 24], w: u16, h: u16) -> &str {
    let mut n = dec(w as u32, &mut buf[..8]);
    for &b in " × ".as_bytes() {
        if n < 24 {
            buf[n] = b;
            n += 1;
        }
    }
    n += dec(h as u32, &mut buf[n..]);
    core::str::from_utf8(&buf[..n]).unwrap_or("")
}

fn app_desc(app: App) -> &'static str {
    match app {
        App::Files => "演示目录",
        App::Terminal => "auish 演示",
        App::Settings => "外观 — 桌面 — 系统",
        App::Calculator => "aui-calc",
        App::Editor => "待办.txt",
        App::About => "关于本机",
    }
}

// ---------------------------------------------------------------------------
// 入口
// ---------------------------------------------------------------------------

pub(crate) fn render<T: PixelTarget>(d: &Desktop, target: &mut T, clip: Rect) {
    let screen = rect(0, 0, d.screen().0, d.screen().1);
    let Some(clip) = rect_intersect(clip, screen) else {
        return;
    };
    let mut t = ClipTarget::new(target, clip);

    draw_wallpaper(d, &mut t);
    if d.launcher_open {
        fill(&mut t, screen, C_SCRIM);
        fill(&mut t, rect(0, 0, d.screen().0, 2), accent_rgba(d.accent));
        draw_launcher(d, &mut t);
    } else {
        draw_desktop_icons(d, &mut t);
        draw_windows(d, &mut t);
        if d.control_open {
            draw_control_panel(d, &mut t);
        }
    }
    draw_topbar(d, &mut t);
    draw_dock(d, &mut t);
    if !d.launcher_open && d.ctx.open {
        draw_ctx(d, &mut t);
    }
    draw_cursor(&mut t, d.ptr.0, d.ptr.1);
}

// ---------------------------------------------------------------------------
// 壁纸 / 顶栏 / Dock
// ---------------------------------------------------------------------------

fn draw_wallpaper<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let (w, h) = d.screen();
    let wp = d.wallpaper as usize;
    let mut y = 0u16;
    while y < h {
        let c = crate::wallpaper_color(wp, y, h);
        t.fill_span(y, 0, w, c);
        y += 1;
    }
}

fn draw_topbar<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let (w, _) = d.screen();
    let bar = d.topbar_rect();
    fill(t, bar, C_BG1);
    fill(t, rect(0, TOPBAR_H - 1, w, 1), C_LINE);
    let ac = accent_rgba(d.accent);
    fill(t, rect(8, 7, 22, 22), ac);
    text(t, "A", 15, 10, on_accent(d.accent), Some(ac));
    text(t, "Aurora OS", 38, 9, C_TX, Some(C_BG1));
    fill(t, rect(126, 9, 1, 18), C_LINE);
    let title = match d.focused_app() {
        Some(a) => a.title(),
        None => "桌面",
    };
    text(t, title, 138, 9, C_TX2, Some(C_BG1));

    let mut ub = [0u8; 32];
    let n = fmt_uptime(d.uptime_secs, &mut ub);
    let up = core::str::from_utf8(&ub[..n]).unwrap_or("");
    let cc = d.cc_rect();
    text_right(
        t,
        up,
        cc.origin.x.0.saturating_sub(10),
        9,
        C_TX2,
        Some(C_BG1),
    );
    let cc_hover = d.hover_is(cc);
    let ccbg = if d.control_open {
        ac
    } else if cc_hover {
        C_BG3
    } else {
        C_BTN
    };
    fill(t, cc, ccbg);
    stroke(
        t,
        cc,
        if d.control_open || cc_hover {
            ac
        } else {
            C_LINE
        },
    );
    text_center(
        t,
        "控制中心",
        cc.origin.x.0 + cc.w.0 / 2,
        cc.origin.y.0 + 5,
        if d.control_open {
            on_accent(d.accent)
        } else {
            C_TX
        },
        Some(ccbg),
    );
}

fn draw_dock<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let dr = d.dock_rect();
    fill(t, dr, C_BG1);
    stroke(t, dr, C_LINE);
    let ac_tok = ACCENTS[d.accent as usize];
    let ac = accent_rgba(d.accent);
    let sel_bg = mix(ac_tok, tc::BG2, 35);
    let mut slot = 0usize;
    while slot < DOCK_SLOTS {
        let r = d.dock_item_rect(slot);
        let hov = d.hover_is(r);
        let base = if hov { C_BG2 } else { C_BG1 };
        let active_bg = if hov { mix(ac_tok, tc::BG3, 55) } else { C_BG3 };
        if slot == 0 {
            let rd = aui_shell::dock_button(
                r,
                false,
                d.launcher_open,
                false,
                base,
                active_bg,
                sel_bg,
                C_BG2,
                ac,
            );
            apply(t, &rd);
            draw_launcher_glyph(
                t,
                r.origin.x.0 + r.w.0.saturating_sub(24) / 2,
                r.origin.y.0 + 8,
                24,
                d.accent,
            );
        } else if let Some(app) = App::from_index(slot - 1) {
            let wi = &d.wins[app.index()];
            let is_open = wi.open;
            let is_focused = d.focused_app() == Some(app);
            let rd = aui_shell::dock_button(
                r, is_open, is_focused, false, base, active_bg, sel_bg, C_BG2, ac,
            );
            apply(t, &rd);
            let ix = r.origin.x.0 + r.w.0.saturating_sub(24) / 2;
            draw_app_icon(t, rect(ix, r.origin.y.0 + 8, 24, 24), app, d.accent, None);
            if is_focused {
                fill(t, rect(r.origin.x.0, r.origin.y.0, r.w.0, 2), ac);
            }
        }
        slot += 1;
    }
}

// ---------------------------------------------------------------------------
// 桌面图标
// ---------------------------------------------------------------------------

fn draw_desktop_icons<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let ac_tok = ACCENTS[d.accent as usize];
    let ac = accent_rgba(d.accent);
    let mut i = 0usize;
    while i < ICON_COUNT {
        let boxr = d.icon_box_rect(i);
        let cell = d.icon_cell_rect(i);
        let selected = d.selected_icon == i as i8;
        let hovered = !d.ctx.open && !d.launcher_open && !d.control_open && d.hover_is(cell);
        let bg = if selected {
            mix(ac_tok, tc::BG2, 38)
        } else if hovered {
            mix(ac_tok, tc::BG2, 22)
        } else {
            mix(ac_tok, 0x0A_0F_1A, 16)
        };
        fill(t, boxr, bg);
        if selected {
            stroke2(t, boxr, ac);
        } else if hovered {
            stroke(t, boxr, mix(ac_tok, tc::LINE, 55));
        } else {
            stroke(t, boxr, mix(ac_tok, tc::LINE, 22));
        }
        draw_desktop_glyph(t, boxr, i, d.accent);
        let cx = cell.origin.x.0 + cell.w.0 / 2;
        let ly = cell.origin.y.0 + cell.h.0.saturating_sub(21);
        let name = ICONS[i].name;
        if selected {
            let tw = text_w(name);
            fill(
                t,
                rect(
                    cx.saturating_sub(tw / 2 + 3),
                    ly.saturating_sub(1),
                    tw + 6,
                    18,
                ),
                ac,
            );
            text_center(t, name, cx, ly, on_accent(d.accent), Some(ac));
        } else {
            text_center(t, name, cx, ly, C_TX, None);
        }
        i += 1;
    }
}

fn draw_launcher_glyph<T: PixelTarget>(t: &mut T, x: u16, y: u16, s: u16, accent: u8) {
    let ac = accent_rgba(accent);
    let cell = s * 5 / 12;
    let gap = s - cell * 2;
    fill(t, rect(x, y, cell, cell), ac);
    fill(t, rect(x + cell + gap, y, cell, cell), C_TX2);
    fill(t, rect(x, y + cell + gap, cell, cell), C_TX2);
    fill(t, rect(x + cell + gap, y + cell + gap, cell, cell), C_TX2);
}

fn draw_desktop_glyph<T: PixelTarget>(t: &mut T, b: Rect, icon: usize, accent: u8) {
    let x = b.origin.x.0;
    let y = b.origin.y.0;
    let s = b.w.0.min(b.h.0);
    let ac_tok = ACCENTS[accent as usize];
    let ac = accent_rgba(accent);
    let ac_l = mix(ac_tok, 0xFF_FF_FF, 65);
    match icon {
        0 => {
            // 此电脑：显示器 + 底座
            let sx = x + s * 12 / 100;
            let sy = y + s * 16 / 100;
            let sw = s * 76 / 100;
            let sh = s * 46 / 100;
            fill(t, rect(sx, sy, sw, sh), ac_l);
            fill(
                t,
                rect(
                    sx + s * 4 / 100,
                    sy + s * 4 / 100,
                    sw.saturating_sub(s * 8 / 100),
                    sh.saturating_sub(s * 8 / 100),
                ),
                C_BG1,
            );
            fill(
                t,
                rect(x + s * 42 / 100, sy + sh, s * 16 / 100, s * 10 / 100),
                C_TX2,
            );
            fill(
                t,
                rect(
                    x + s * 28 / 100,
                    sy + sh + s * 10 / 100,
                    s * 44 / 100,
                    s * 6 / 100,
                ),
                C_TX2,
            );
        }
        1 | 4 => {
            // 文档 / 项目资料：文件夹
            fill(
                t,
                rect(
                    x + s * 8 / 100,
                    y + s * 22 / 100,
                    s * 38 / 100,
                    s * 12 / 100,
                ),
                ac,
            );
            fill(
                t,
                rect(
                    x + s * 8 / 100,
                    y + s * 30 / 100,
                    s * 64 / 100,
                    s * 44 / 100,
                ),
                ac_l,
            );
            if icon == 4 {
                fill(
                    t,
                    rect(
                        x + s * 16 / 100,
                        y + s * 44 / 100,
                        s * 48 / 100,
                        s * 3 / 100,
                    ),
                    C_BG2,
                );
                fill(
                    t,
                    rect(
                        x + s * 16 / 100,
                        y + s * 54 / 100,
                        s * 32 / 100,
                        s * 3 / 100,
                    ),
                    C_BG2,
                );
            }
        }
        2 => draw_terminal_glyph(t, rect(x, y, s, s), accent),
        3 => {
            // 回收站
            fill(
                t,
                rect(
                    x + s * 18 / 100,
                    y + s * 24 / 100,
                    s * 64 / 100,
                    s * 7 / 100,
                ),
                C_TX2,
            );
            fill(
                t,
                rect(
                    x + s * 38 / 100,
                    y + s * 16 / 100,
                    s * 24 / 100,
                    s * 8 / 100,
                ),
                C_TX2,
            );
            fill(
                t,
                rect(
                    x + s * 26 / 100,
                    y + s * 34 / 100,
                    s * 48 / 100,
                    s * 48 / 100,
                ),
                C_TX2,
            );
            fill(
                t,
                rect(
                    x + s * 40 / 100,
                    y + s * 44 / 100,
                    s * 5 / 100,
                    s * 28 / 100,
                ),
                C_BG2,
            );
            fill(
                t,
                rect(
                    x + s * 55 / 100,
                    y + s * 44 / 100,
                    s * 5 / 100,
                    s * 28 / 100,
                ),
                C_BG2,
            );
        }
        _ => {
            // 待办.txt：带复选框的文档
            fill(
                t,
                rect(
                    x + s * 22 / 100,
                    y + s * 12 / 100,
                    s * 56 / 100,
                    s * 76 / 100,
                ),
                C_TX2,
            );
            fill(
                t,
                rect(
                    x + s * 28 / 100,
                    y + s * 18 / 100,
                    s * 44 / 100,
                    s * 64 / 100,
                ),
                C_BG2,
            );
            fill(
                t,
                rect(x + s * 33 / 100, y + s * 28 / 100, s * 9 / 100, s * 9 / 100),
                ac,
            );
            fill(
                t,
                rect(
                    x + s * 47 / 100,
                    y + s * 30 / 100,
                    s * 20 / 100,
                    s * 4 / 100,
                ),
                C_TX2,
            );
            fill(
                t,
                rect(x + s * 33 / 100, y + s * 44 / 100, s * 9 / 100, s * 9 / 100),
                ac,
            );
            fill(
                t,
                rect(
                    x + s * 47 / 100,
                    y + s * 46 / 100,
                    s * 20 / 100,
                    s * 4 / 100,
                ),
                C_TX2,
            );
            fill(
                t,
                rect(x + s * 33 / 100, y + s * 60 / 100, s * 9 / 100, s * 9 / 100),
                ac,
            );
            fill(
                t,
                rect(
                    x + s * 47 / 100,
                    y + s * 62 / 100,
                    s * 20 / 100,
                    s * 4 / 100,
                ),
                C_TX2,
            );
        }
    }
}

fn draw_terminal_glyph<T: PixelTarget>(t: &mut T, b: Rect, accent: u8) {
    let x = b.origin.x.0;
    let y = b.origin.y.0;
    let s = b.w.0.min(b.h.0);
    let ac = accent_rgba(accent);
    let u = (s / 12).max(1);
    // ">" 的两段阶梯
    let cx = x + s * 3 / 10;
    let cy = y + s * 26 / 100;
    fill(t, rect(cx, cy, u * 2, u), ac);
    fill(t, rect(cx + u * 2, cy + u, u * 2, u), ac);
    fill(t, rect(cx + u * 2, cy + u * 2, u * 2, u), ac);
    fill(t, rect(cx + u * 2, cy + u * 3, u * 2, u), ac);
    fill(t, rect(cx, cy + u * 4, u * 2, u), ac);
    // "_" 光标
    fill(
        t,
        rect(x + s * 56 / 100, y + s * 66 / 100, s * 26 / 100, u),
        C_TX2,
    );
}

fn draw_app_icon<T: PixelTarget>(t: &mut T, b: Rect, app: App, accent: u8, tile_bg: Option<u32>) {
    let x = b.origin.x.0;
    let y = b.origin.y.0;
    let s = b.w.0.min(b.h.0);
    let ac = accent_rgba(accent);
    let ac_tok = ACCENTS[accent as usize];
    let ac_l = mix(ac_tok, 0xFF_FF_FF, 70);
    let _ = tile_bg;
    match app {
        App::Files => {
            fill(
                t,
                rect(
                    x + s * 8 / 100,
                    y + s * 22 / 100,
                    s * 38 / 100,
                    s * 12 / 100,
                ),
                ac,
            );
            fill(
                t,
                rect(
                    x + s * 8 / 100,
                    y + s * 30 / 100,
                    s * 64 / 100,
                    s * 44 / 100,
                ),
                ac_l,
            );
        }
        App::Terminal => draw_terminal_glyph(t, b, accent),
        App::Settings => {
            let line_h = (s / 16).max(2);
            let knob = (s / 6).max(3);
            let mut k = 0u16;
            while k < 3 {
                let yy = y + s * (26 + 20 * k) / 100;
                fill(t, rect(x + s * 18 / 100, yy, s * 64 / 100, line_h), C_TX3);
                let pos = [42u16, 16, 54][k as usize];
                let kx = x + s * 18 / 100 + s * 64 / 100 * pos / 100;
                fill(
                    t,
                    rect(kx, yy.saturating_sub(knob / 2), knob, knob),
                    if k == 0 { ac } else { C_TX2 },
                );
                k += 1;
            }
        }
        App::Calculator => {
            fill(
                t,
                rect(
                    x + s * 18 / 100,
                    y + s * 14 / 100,
                    s * 64 / 100,
                    s * 18 / 100,
                ),
                ac_l,
            );
            let mut row = 0u16;
            while row < 2 {
                let mut col = 0u16;
                while col < 3 {
                    let bx = x + s * 20 / 100 + col * s * 22 / 100;
                    let by = y + s * 42 / 100 + row * s * 22 / 100;
                    fill(t, rect(bx, by, s * 14 / 100, s * 14 / 100), C_TX2);
                    col += 1;
                }
                row += 1;
            }
        }
        App::Editor => {
            fill(
                t,
                rect(
                    x + s * 22 / 100,
                    y + s * 12 / 100,
                    s * 56 / 100,
                    s * 76 / 100,
                ),
                C_TX2,
            );
            fill(
                t,
                rect(
                    x + s * 30 / 100,
                    y + s * 20 / 100,
                    s * 40 / 100,
                    s * 60 / 100,
                ),
                C_BG2,
            );
            fill(
                t,
                rect(
                    x + s * 30 / 100,
                    y + s * 22 / 100,
                    s * 5 / 100,
                    s * 36 / 100,
                ),
                ac,
            );
            fill(
                t,
                rect(
                    x + s * 40 / 100,
                    y + s * 30 / 100,
                    s * 24 / 100,
                    s * 4 / 100,
                ),
                C_TX2,
            );
            fill(
                t,
                rect(
                    x + s * 40 / 100,
                    y + s * 44 / 100,
                    s * 24 / 100,
                    s * 4 / 100,
                ),
                C_TX2,
            );
            fill(
                t,
                rect(
                    x + s * 40 / 100,
                    y + s * 58 / 100,
                    s * 16 / 100,
                    s * 4 / 100,
                ),
                C_TX2,
            );
        }
        App::About => {
            fill(
                t,
                rect(
                    x + s * 18 / 100,
                    y + s * 18 / 100,
                    s * 64 / 100,
                    s * 64 / 100,
                ),
                ac,
            );
            let tx = x + s * 50 / 100;
            let ty = y + s * 50 / 100;
            text_center(
                t,
                "i",
                tx,
                ty.saturating_sub(8),
                on_accent(accent),
                Some(ac),
            );
        }
    }
}

// ---------------------------------------------------------------------------
// 窗口与内置应用
// ---------------------------------------------------------------------------

fn draw_windows<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let focused = d.focused_app();
    // 按窗口栈从底到顶绘制；聚焦窗口在栈顶，最后一次绘制自然置顶。
    let stack = d.window_stack();
    let mut k = 0usize;
    while k < stack.len() {
        let idx = stack[k] as usize;
        if idx < APP_COUNT {
            let app = App::ALL[idx];
            let w = &d.wins[idx];
            if w.open && !w.minimized {
                draw_window(d, t, app, Some(app) == focused);
            }
        }
        k += 1;
    }
}

fn draw_window<T: PixelTarget>(d: &Desktop, t: &mut T, app: App, focused: bool) {
    let wr = d.win_rect(app);
    if wr.w.0 < 8 || wr.h.0 < 8 {
        return;
    }
    // 投影（不透明深色，向右下 3px）
    let sh = Desktop::WINDOW_SHADOW;
    fill(
        t,
        rect(wr.origin.x.0 + sh, wr.origin.y.0 + sh, wr.w.0, wr.h.0),
        0xFF04_060B,
    );
    let frame = aui_shell::window_frame(
        wr,
        aui_shell::FRAME_NORMAL,
        Px(WINDOW_TITLEBAR_H),
        C_BG2,
        C_BG1,
    );
    apply(t, &frame);
    let ac_tok = ACCENTS[d.accent as usize];
    let ac = accent_rgba(d.accent);
    fill(
        t,
        rect(wr.origin.x.0, wr.origin.y.0, wr.w.0, 2),
        if focused { ac } else { C_LINE },
    );
    stroke(
        t,
        wr,
        if focused {
            mix(ac_tok, tc::BG2, 60)
        } else {
            C_LINE
        },
    );
    text(
        t,
        app.title(),
        wr.origin.x.0 + 12,
        wr.origin.y.0 + 8,
        if focused { C_TX } else { C_TX2 },
        Some(C_BG1),
    );
    // 三个窗口按钮（顺序与命中一致：左 最小化 / 中 最大化 / 右 关闭）
    draw_dots(d, t, app);

    let cr = d.content_rect(app);
    if cr.w.0 == 0 || cr.h.0 == 0 {
        return;
    }
    let mut sub = ClipTarget::new(&mut *t, cr);
    match app {
        App::Files => draw_files(d, &mut sub, cr),
        App::Terminal => draw_terminal(d, &mut sub, cr),
        App::Settings => draw_settings(d, &mut sub, cr),
        App::Calculator => draw_calculator(d, &mut sub, cr),
        App::Editor => draw_editor(d, &mut sub, cr),
        App::About => draw_about(d, &mut sub, cr),
    }
}

fn draw_dots<T: PixelTarget>(d: &Desktop, t: &mut T, app: App) {
    let buttons = [
        (d.min_btn_rect(app), aui_widgets::DOT_MIN),
        (d.max_btn_rect(app), aui_widgets::DOT_MAX),
        (d.close_rect(app), aui_widgets::DOT_CLOSE),
    ];
    let dot = 12u16;
    let mut k = 0usize;
    while k < buttons.len() {
        let (btn, kind) = buttons[k];
        if d.hover_is(btn) {
            fill(t, btn, C_BTN);
        }
        let rectp = rect(
            btn.origin.x.0 + (btn.w.0 - dot) / 2,
            btn.origin.y.0 + 11,
            dot,
            dot,
        );
        let rd = aui_widgets::window_dot(rectp, kind, C_CLOSE, C_MIN, C_MAX);
        apply(t, &rd);
        k += 1;
    }
}

// ---- 文件 ----

fn draw_files<T: PixelTarget>(d: &Desktop, t: &mut T, c: Rect) {
    fill(t, c, C_BG2);
    let ac_tok = ACCENTS[d.accent as usize];
    let ac = accent_rgba(d.accent);
    // 侧栏
    fill(
        t,
        rect(c.origin.x.0, c.origin.y.0, FILES_SIDEBAR_W, c.h.0),
        C_BG1,
    );
    fill(
        t,
        rect(c.origin.x.0 + FILES_SIDEBAR_W - 1, c.origin.y.0, 1, c.h.0),
        C_LINE,
    );
    let mut i = 0usize;
    while i < FILE_DIRS.len() {
        let r = d.files_sidebar_rect(i);
        let selected = d.files.dir == FILE_DIRS[i];
        let sel_bg = mix(ac_tok, tc::BG2, 30);
        let rest_bg = if d.hover_is(r) { C_BG2 } else { C_BG1 };
        let rd = aui_widgets::sidebar_row(
            r,
            selected,
            false,
            i + 1 == FILE_DIRS.len(),
            sel_bg,
            rest_bg,
            C_TX3,
            C_LINE,
        );
        apply(t, &rd);
        let ic = rect(r.origin.x.0 + 12, r.origin.y.0 + 11, 16, 16);
        fill(t, ic, if selected { ac } else { C_TX3 });
        fill(t, rect(ic.origin.x.0 + 3, ic.origin.y.0 + 3, 10, 10), C_BG1);
        text(
            t,
            FILE_DIRS[i].title(),
            r.origin.x.0 + 38,
            r.origin.y.0 + 11,
            if selected { C_TX } else { C_TX2 },
            Some(if selected { sel_bg } else { rest_bg }),
        );
        i += 1;
    }
    // 主区
    let mx = c.origin.x.0 + FILES_SIDEBAR_W;
    let mw = c.w.0.saturating_sub(FILES_SIDEBAR_W);
    fill(t, rect(mx, c.origin.y.0, mw, c.h.0), C_BG2);
    // 面包屑行
    let br = d.files_breadcrumb_rect();
    text(
        t,
        d.files.dir.breadcrumb(),
        br.origin.x.0,
        br.origin.y.0 + 4,
        C_TX,
        Some(C_BG2),
    );
    let mut nb = [0u8; 12];
    let count = d.files.dir.entries().len() as u32;
    let cn = dec_str(count, &mut nb);
    let mut sb = [0u8; 96];
    let cnt = join_into(&mut sb, &[cn, " 项"]);
    text_right(
        t,
        cnt,
        br.origin.x.0 + br.w.0,
        br.origin.y.0 + 4,
        C_TX3,
        Some(C_BG2),
    );
    fill(t, rect(mx, c.origin.y.0 + 38, mw, 1), C_LINE);
    // 列头
    let ch = d.files_colhdr_rect();
    text(
        t,
        "名称",
        ch.origin.x.0 + 26,
        ch.origin.y.0 + 3,
        C_TX3,
        Some(C_BG2),
    );
    let r0 = d.files_row_rect(0);
    let size_right = r0.origin.x.0 + r0.w.0.saturating_sub(104);
    let kind_right = r0.origin.x.0 + r0.w.0.saturating_sub(12);
    text_right(t, "大小", size_right, ch.origin.y.0 + 3, C_TX3, Some(C_BG2));
    text_right(t, "类型", kind_right, ch.origin.y.0 + 3, C_TX3, Some(C_BG2));
    // 行
    let entries = d.files.dir.entries();
    let mut row = 0usize;
    while row < entries.len() {
        let e = &entries[row];
        let r = d.files_row_rect(row);
        let selected = d.files.sel == row as i16;
        let rowbg = if selected {
            mix(ac_tok, tc::BG2, 30)
        } else if d.hover_is(r) {
            mix(ac_tok, tc::BG2, 14)
        } else {
            C_BG2
        };
        let rd = aui_widgets::file_row(r, selected, false, rowbg, rowbg, C_BG2);
        apply(t, &rd);
        if e.is_dir {
            fill(t, rect(r.origin.x.0 + 8, r.origin.y.0 + 12, 16, 10), ac);
            fill(t, rect(r.origin.x.0 + 10, r.origin.y.0 + 9, 6, 4), ac);
        } else {
            fill(t, rect(r.origin.x.0 + 9, r.origin.y.0 + 8, 12, 16), C_TX2);
            fill(t, rect(r.origin.x.0 + 11, r.origin.y.0 + 12, 8, 2), C_BG2);
            fill(t, rect(r.origin.x.0 + 11, r.origin.y.0 + 16, 8, 2), C_BG2);
        }
        text(
            t,
            e.name,
            r.origin.x.0 + 32,
            r.origin.y.0 + 8,
            C_TX,
            Some(rowbg),
        );
        text_right(t, e.size, size_right, r.origin.y.0 + 8, C_TX2, Some(rowbg));
        text_right(t, e.kind, kind_right, r.origin.y.0 + 8, C_TX2, Some(rowbg));
        row += 1;
    }
    if entries.is_empty() {
        let cx = mx + mw / 2;
        let cy = c.origin.y.0 + c.h.0 / 2;
        text_center(
            t,
            "回收站为空",
            cx,
            cy.saturating_sub(20),
            C_TX2,
            Some(C_BG2),
        );
        text_center(
            t,
            "演示目录模型里没有可恢复的文件",
            cx,
            cy,
            C_TX3,
            Some(C_BG2),
        );
    }
    // 页脚：诚实标注未接 VFS
    text(
        t,
        "演示目录模型 — 未接 VFS",
        mx + 10,
        c.origin.y.0 + c.h.0.saturating_sub(22),
        C_TX3,
        Some(C_BG2),
    );
}

// ---- 终端 ----

fn draw_terminal<T: PixelTarget>(d: &Desktop, t: &mut T, c: Rect) {
    fill(t, c, C_TERM_BG);
    text(
        t,
        "auish — 演示终端（进程内，未连接 shell 进程）",
        c.origin.x.0 + 10,
        c.origin.y.0 + 5,
        C_TX3,
        Some(C_TERM_BG),
    );
    fill(
        t,
        rect(c.origin.x.0, c.origin.y.0 + 26, c.w.0, 1),
        C_DIVIDER,
    );
    let area = d.term_lines_area();
    let vis = d.term_visible();
    let count = d.term.count() as usize;
    let scroll = (d.term.scroll as usize).min(count);
    let end = count - scroll;
    let start = end.saturating_sub(vis);
    let mut row = 0usize;
    while start + row < end {
        let line = d.term.line(start + row);
        text(
            t,
            line,
            area.origin.x.0,
            area.origin.y.0 + (row as u16) * 19,
            C_TX,
            Some(C_TERM_BG),
        );
        row += 1;
    }
    // 输入行
    let iy = c.origin.y.0 + c.h.0.saturating_sub(26);
    let ac_l = mix(ACCENTS[d.accent as usize], 0xFF_FF_FF, 70);
    let prompt = "aurora> ";
    text(t, prompt, c.origin.x.0 + 10, iy, ac_l, Some(C_TERM_BG));
    let pw = text_w(prompt);
    let input = d.term.input_text();
    text(t, input, c.origin.x.0 + 10 + pw, iy, C_TX, Some(C_TERM_BG));
    if d.focused_app() == Some(App::Terminal) {
        let cx = c.origin.x.0 + 10 + pw + text_w(input);
        fill(t, rect(cx, iy + 1, 8, 16), accent_rgba(d.accent));
    }
}

// ---- 设置 ----

fn draw_settings<T: PixelTarget>(d: &Desktop, t: &mut T, c: Rect) {
    fill(t, c, C_BG2);
    let ac_tok = ACCENTS[d.accent as usize];
    let ac = accent_rgba(d.accent);
    fill(
        t,
        rect(c.origin.x.0, c.origin.y.0, SETTINGS_SIDEBAR_W, c.h.0),
        C_BG1,
    );
    fill(
        t,
        rect(
            c.origin.x.0 + SETTINGS_SIDEBAR_W - 1,
            c.origin.y.0,
            1,
            c.h.0,
        ),
        C_LINE,
    );
    let tabs = ["外观", "桌面", "系统"];
    let mut i = 0usize;
    while i < 3 {
        let r = d.settings_tab_rect(i);
        let selected = d.settings_tab == i as u8;
        let sel_bg = mix(ac_tok, tc::BG2, 30);
        let rest_bg = if d.hover_is(r) { C_BG2 } else { C_BG1 };
        let rd =
            aui_widgets::sidebar_row(r, selected, false, i == 2, sel_bg, rest_bg, C_TX3, C_LINE);
        apply(t, &rd);
        let ic = rect(r.origin.x.0 + 12, r.origin.y.0 + 12, 16, 16);
        fill(t, ic, if selected { ac } else { C_TX3 });
        fill(t, rect(ic.origin.x.0 + 3, ic.origin.y.0 + 3, 10, 10), C_BG1);
        text(
            t,
            tabs[i],
            r.origin.x.0 + 38,
            r.origin.y.0 + 12,
            if selected { C_TX } else { C_TX2 },
            Some(if selected { sel_bg } else { rest_bg }),
        );
        i += 1;
    }
    let mx = c.origin.x.0 + SETTINGS_SIDEBAR_W;
    let mw = c.w.0.saturating_sub(SETTINGS_SIDEBAR_W);
    let my = c.origin.y.0;
    fill(t, rect(mx, my, mw, c.h.0), C_BG2);
    match d.settings_tab {
        0 => {
            // 外观：壁纸 + 强调色
            text(t, "壁纸", mx + 18, my + 14, C_TX3, Some(C_BG2));
            let mut k = 0usize;
            while k < 3 {
                let r = d.settings_swatch_rect(k);
                let mut dy = 0u16;
                while dy < r.h.0 {
                    let col = crate::wallpaper_color(k, dy, r.h.0);
                    t.fill_span(r.origin.y.0 + dy, r.origin.x.0, r.origin.x.0 + r.w.0, col);
                    dy += 1;
                }
                if d.wallpaper == k as u8 {
                    stroke2(t, r, ac);
                } else if d.hover_is(r) {
                    stroke(t, r, ac);
                } else {
                    stroke(t, r, C_LINE);
                }
                text_center(
                    t,
                    WALLPAPER_NAMES[k],
                    r.origin.x.0 + r.w.0 / 2,
                    r.origin.y.0 + r.h.0 + 5,
                    if d.wallpaper == k as u8 { C_TX } else { C_TX2 },
                    Some(C_BG2),
                );
                k += 1;
            }
            text(t, "强调色", mx + 18, my + 140, C_TX3, Some(C_BG2));
            let mut k = 0usize;
            while k < 3 {
                let r = d.settings_accent_rect(k);
                let bg = accent_rgba(k as u8);
                fill(t, r, bg);
                stroke(
                    t,
                    r,
                    if d.accent == k as u8 || d.hover_is(r) {
                        C_WHITE
                    } else {
                        C_LINE
                    },
                );
                text(
                    t,
                    ACCENT_NAMES[k],
                    r.origin.x.0 + 10,
                    r.origin.y.0 + 9,
                    on_accent(k as u8),
                    Some(bg),
                );
                k += 1;
            }
            let mut sb = [0u8; 96];
            let cur = join_into(
                &mut sb,
                &[
                    "当前：",
                    WALLPAPER_NAMES[d.wallpaper as usize],
                    " — ",
                    ACCENT_NAMES[d.accent as usize],
                ],
            );
            text(t, cur, mx + 18, my + 208, C_TX2, Some(C_BG2));
            text(
                t,
                "更改立即作用于桌面、顶栏与 Dock",
                mx + 18,
                my + 236,
                C_TX3,
                Some(C_BG2),
            );
        }
        1 => {
            // 桌面：图标大小 + 排序方式
            text(t, "图标大小", mx + 18, my + 14, C_TX3, Some(C_BG2));
            let seg = d.settings_seg_rect();
            let cur = d.icon_size.index();
            let rd = aui_widgets::segmented3(seg, cur, ac, C_BTN);
            apply(t, &rd);
            stroke(t, seg, C_LINE);
            let third = seg.w.0 / 3;
            let mut k = 0usize;
            while k < 3 {
                let sx = seg.origin.x.0 + third * k as u16;
                let sw = if k == 2 {
                    seg.w.0.saturating_sub(third * 2)
                } else {
                    third
                };
                let label = IconSize::ALL[k].label();
                let tabr = rect(sx, seg.origin.y.0, sw, seg.h.0);
                let hovered = cur != k as u8 && d.hover_is(tabr);
                if hovered {
                    stroke(t, tabr, ac);
                }
                text_center(
                    t,
                    label,
                    sx + sw / 2,
                    seg.origin.y.0 + 7,
                    if cur == k as u8 {
                        on_accent(d.accent)
                    } else {
                        C_TX2
                    },
                    Some(if cur == k as u8 { ac } else { C_BTN }),
                );
                k += 1;
            }
            text(t, "排序方式", mx + 18, my + 90, C_TX3, Some(C_BG2));
            let mut k = 0usize;
            while k < 4 {
                let r = d.settings_sort_rect(k);
                let selected = d.sort_key == SortKey::from_index(k as u8);
                let hovered = !selected && d.hover_is(r);
                let bg = if selected {
                    mix(ac_tok, tc::BG2, 32)
                } else if hovered {
                    mix(ac_tok, tc::BTN, 16)
                } else {
                    C_BTN
                };
                fill(t, r, bg);
                stroke(
                    t,
                    r,
                    if selected {
                        ac
                    } else if hovered {
                        mix(ac_tok, tc::LINE, 55)
                    } else {
                        C_LINE
                    },
                );
                text_center(
                    t,
                    SortKey::from_index(k as u8).label(),
                    r.origin.x.0 + r.w.0 / 2,
                    r.origin.y.0 + 8,
                    if selected { C_TX } else { C_TX2 },
                    Some(bg),
                );
                k += 1;
            }
            text(
                t,
                "网格：列优先自动排列（host-ui 桌面语义）",
                mx + 18,
                my + 206,
                C_TX3,
                Some(C_BG2),
            );
            text(
                t,
                "排序与图标大小即时重排桌面图标",
                mx + 18,
                my + 228,
                C_TX3,
                Some(C_BG2),
            );
        }
        _ => {
            // 系统：诚实信息
            let (sw, sh) = d.screen();
            let mut rb = [0u8; 24];
            let dims = dims_str(&mut rb, sw, sh);
            let mut ub = [0u8; 32];
            let un = fmt_uptime(d.uptime_secs, &mut ub);
            let up = core::str::from_utf8(&ub[..un]).unwrap_or("");
            let rows: [(&str, &str); 7] = [
                ("系统", "Aurora OS — AUI 桌面"),
                ("桌面库", "aui-desktop（自研 GUI）"),
                ("分辨率", dims),
                ("输入", "PS/2 键盘 — PS/2 鼠标"),
                ("显示", "Frame 双缓冲 — 脏矩形重绘"),
                ("内核", "aurora-kernel — live-iso + desktop-ui"),
                ("时钟", up),
            ];
            let mut k = 0usize;
            while k < rows.len() {
                let y = my + 16 + k as u16 * 36;
                text(t, rows[k].0, mx + 20, y, C_TX3, Some(C_BG2));
                text(t, rows[k].1, mx + 104, y, C_TX, Some(C_BG2));
                k += 1;
            }
            text(
                t,
                "设置改动即时生效，未持久化（重启复位）",
                mx + 20,
                my + 16 + 7 * 36,
                C_TX3,
                Some(C_BG2),
            );
        }
    }
}

// ---- 计算器 ----

fn draw_calculator<T: PixelTarget>(d: &Desktop, t: &mut T, c: Rect) {
    fill(t, c, C_BG2);
    let disp = d.calc_display_rect();
    fill(t, disp, C_BG0);
    stroke(t, disp, C_LINE);
    let ac = accent_rgba(d.accent);
    let right = disp.origin.x.0 + disp.w.0.saturating_sub(10);
    let ty = disp.origin.y.0 + 19;
    if d.calc_err {
        text_right(t, "错误", right, ty, C_WARN, Some(C_BG0));
    } else {
        let mut nb = [0u8; 24];
        let n = aui_calc::itoa(&mut nb, d.calc.current());
        let s = core::str::from_utf8(&nb[..n]).unwrap_or("0");
        text_right(t, s, right, ty, C_TX, Some(C_BG0));
    }
    if let Some(op) = d.calc.pending_op() {
        let sym = match op {
            aui_calc::Op::Add => "+",
            aui_calc::Op::Sub => "−",
            aui_calc::Op::Mul => "×",
            aui_calc::Op::Div => "÷",
        };
        text(t, sym, disp.origin.x.0 + 10, ty, ac, Some(C_BG0));
    }
    let ac_tok = ACCENTS[d.accent as usize];
    let op_light = mix(ac_tok, 0xFF_FF_FF, 62);
    let mut i = 0usize;
    while i < 16 {
        let r = d.calc_key_rect(i);
        let label = CALC_KEYS[i];
        let is_op = i == 3 || i == 7 || i == 11 || i == 15;
        let is_eq = i == 14;
        let is_clear = i == 12;
        let active_op = matches!(
            (i, d.calc.pending_op()),
            (3, Some(aui_calc::Op::Div))
                | (7, Some(aui_calc::Op::Mul))
                | (11, Some(aui_calc::Op::Sub))
                | (15, Some(aui_calc::Op::Add))
        );
        let hovered = d.hover_is(r);
        let bg = if is_eq || active_op {
            ac
        } else if hovered {
            mix(ac_tok, tc::BTN, 16)
        } else {
            C_BTN
        };
        fill(t, r, bg);
        stroke(
            t,
            r,
            if is_eq || active_op {
                ac
            } else if hovered {
                mix(ac_tok, tc::LINE, 55)
            } else {
                C_LINE
            },
        );
        let fg = if is_eq || active_op {
            on_accent(d.accent)
        } else if is_clear {
            C_WARN
        } else if is_op {
            op_light
        } else {
            C_TX
        };
        let w = text_w(label);
        let tx = r.origin.x.0 + r.w.0.saturating_sub(w) / 2;
        let tyy = r.origin.y.0 + r.h.0.saturating_sub(16) / 2;
        text(t, label, tx, tyy, fg, Some(bg));
        i += 1;
    }
}

// ---- 编辑器 ----

fn draw_editor<T: PixelTarget>(d: &Desktop, t: &mut T, c: Rect) {
    fill(t, c, C_BG0);
    let tb = d.editor_toolbar_rect();
    fill(t, tb, C_BG1);
    fill(
        t,
        rect(
            tb.origin.x.0,
            tb.origin.y.0 + tb.h.0.saturating_sub(1),
            tb.w.0,
            1,
        ),
        C_LINE,
    );
    text(
        t,
        "待办.txt",
        tb.origin.x.0 + 12,
        tb.origin.y.0 + 8,
        C_TX,
        Some(C_BG1),
    );
    let tw = text_w("待办.txt");
    fill(
        t,
        rect(
            tb.origin.x.0 + 8,
            tb.origin.y.0 + tb.h.0.saturating_sub(2),
            tw + 8,
            2,
        ),
        accent_rgba(d.accent),
    );
    // 右侧状态
    let ed: &EditorState = &d.editor;
    let mut nb1 = [0u8; 12];
    let cs = dec_str(ed.chars(), &mut nb1);
    let mut nb2 = [0u8; 12];
    let ls = dec_str(ed.line_count() as u32, &mut nb2);
    let mut sb = [0u8; 96];
    let stat = join_into(
        &mut sb,
        &[
            "字符 ",
            cs,
            " — 行 ",
            ls,
            if ed.dirty {
                " — 已修改"
            } else {
                " — 已保存"
            },
        ],
    );
    text_right(
        t,
        stat,
        tb.origin.x.0 + tb.w.0.saturating_sub(12),
        tb.origin.y.0 + 8,
        if ed.dirty { C_WARN } else { C_TX3 },
        Some(C_BG1),
    );
    // 文本区
    let a = d.editor_area_rect();
    let gutter = 42u16.min(a.w.0);
    fill(t, rect(a.origin.x.0, a.origin.y.0, gutter, a.h.0), C_BG1);
    fill(
        t,
        rect(a.origin.x.0 + gutter, a.origin.y.0, 1, a.h.0),
        C_LINE,
    );
    let y0 = a.origin.y.0 + 8;
    let text_x = a.origin.x.0 + gutter + 10;
    let vis = d.editor_visible();
    let scroll = ed.scroll;
    let lc = ed.line_count();
    let mut row = 0u16;
    while row < vis {
        let li = scroll + row;
        if li >= lc {
            break;
        }
        let ly = y0 + row * 19;
        let mut nb = [0u8; 12];
        let ns = dec_str(li as u32 + 1, &mut nb);
        text_right(
            t,
            ns,
            a.origin.x.0 + gutter.saturating_sub(8),
            ly,
            C_TX3,
            Some(C_BG1),
        );
        text(t, ed.line(li), text_x, ly, C_TX, Some(C_BG0));
        row += 1;
    }
    if d.focused_app() == Some(App::Editor) {
        let cur = ed.cursor_line();
        if cur >= scroll && cur < scroll.saturating_add(vis) {
            let crow = cur - scroll;
            let txt = ed.line(cur);
            let cx = text_x.saturating_add(text_w(txt));
            let cy = y0 + crow * 19 + 2;
            fill(t, rect(cx, cy, 2, 16), accent_rgba(d.accent));
        }
    }
}

// ---- 关于 ----

fn draw_about<T: PixelTarget>(d: &Desktop, t: &mut T, c: Rect) {
    fill(t, c, C_BG2);
    let ac = accent_rgba(d.accent);
    let cx = c.origin.x.0 + c.w.0 / 2;
    let lx = cx.saturating_sub(44);
    let ly = c.origin.y.0 + 16;
    fill(t, rect(lx, ly, 88, 88), ac);
    text_center(t, "A", cx, ly + 36, on_accent(d.accent), Some(ac));
    text_center(t, "Aurora OS", cx, ly + 98, C_TX, Some(C_BG2));
    text_center(
        t,
        "自研内核 — 自研图形界面",
        cx,
        ly + 122,
        C_TX2,
        Some(C_BG2),
    );
    fill(
        t,
        rect(
            c.origin.x.0 + c.w.0 / 6,
            ly + 150,
            c.w.0.saturating_sub(c.w.0 / 3),
            1,
        ),
        C_DIVIDER,
    );
    text_center(
        t,
        "AuroraUI Desktop 0.1 — AUI 桌面",
        cx,
        ly + 162,
        C_TX,
        Some(C_BG2),
    );
    let (sw, sh) = d.screen();
    let mut rb = [0u8; 24];
    let dims = dims_str(&mut rb, sw, sh);
    let mut sb = [0u8; 96];
    let res = join_into(&mut sb, &["分辨率 ", dims]);
    text_center(t, res, cx, ly + 184, C_TX2, Some(C_BG2));
    let mut ub = [0u8; 32];
    let n = fmt_uptime(d.uptime_secs, &mut ub);
    let up = core::str::from_utf8(&ub[..n]).unwrap_or("");
    text_center(t, up, cx, ly + 206, C_TX2, Some(C_BG2));
}

// ---------------------------------------------------------------------------
// 启动器 / 控制中心 / 右键菜单 / 指针
// ---------------------------------------------------------------------------

fn reveal_clip(d: &Desktop, anim: Option<Anim>, full: Rect) -> Rect {
    let permille = d.overlay_progress(anim);
    let scaled = (u32::from(full.h.0) * u32::from(permille)) / 1000;
    let h = scaled.max(1).min(u32::from(full.h.0)) as u16;
    rect(full.origin.x.0, full.origin.y.0, full.w.0, h)
}

fn draw_launcher<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let p = d.launcher_panel_rect();
    let reveal = reveal_clip(d, d.launcher_anim, p);
    let mut sub = ClipTarget::new(t, reveal);
    draw_launcher_inner(d, &mut sub, p);
}

fn draw_launcher_inner<T: PixelTarget>(d: &Desktop, t: &mut T, p: Rect) {
    let ac_tok = ACCENTS[d.accent as usize];
    let ac = accent_rgba(d.accent);
    fill(t, p, C_BG1);
    stroke(t, p, C_LINE);
    fill(t, rect(p.origin.x.0, p.origin.y.0, p.w.0, 2), ac);
    text(
        t,
        "应用",
        p.origin.x.0 + 20,
        p.origin.y.0 + 16,
        C_TX,
        Some(C_BG1),
    );
    text_right(
        t,
        "AuroraUI — 启动器",
        p.origin.x.0 + p.w.0.saturating_sub(20),
        p.origin.y.0 + 16,
        C_TX3,
        Some(C_BG1),
    );
    let mut i = 0usize;
    while i < APP_COUNT {
        let app = App::ALL[i];
        let r = d.launcher_tile_rect(i);
        let hovered = d.hover_is(r);
        let bg = if hovered {
            mix(ac_tok, tc::CARD, 24)
        } else {
            mix(ac_tok, tc::CARD, 12)
        };
        fill(t, r, bg);
        stroke(
            t,
            r,
            if hovered {
                mix(ac_tok, tc::LINE, 55)
            } else {
                C_LINE
            },
        );
        let ib = rect(
            r.origin.x.0 + r.w.0.saturating_sub(48) / 2,
            r.origin.y.0 + 18,
            48,
            48,
        );
        let tile_bg = mix(ac_tok, tc::TILE, 25);
        fill(t, ib, tile_bg);
        stroke(t, ib, mix(ac_tok, tc::LINE, 45));
        draw_app_icon(t, ib, app, d.accent, Some(tile_bg));
        text_center(
            t,
            app.title(),
            r.origin.x.0 + r.w.0 / 2,
            r.origin.y.0 + 84,
            C_TX,
            Some(bg),
        );
        text_center(
            t,
            app_desc(app),
            r.origin.x.0 + r.w.0 / 2,
            r.origin.y.0 + 104,
            C_TX3,
            Some(bg),
        );
        i += 1;
    }
    fill(
        t,
        rect(
            p.origin.x.0 + 18,
            p.origin.y.0 + p.h.0.saturating_sub(26),
            p.w.0.saturating_sub(36),
            1,
        ),
        C_DIVIDER,
    );
    text_center(
        t,
        "点击磁贴打开应用 — Esc 或点击空白关闭",
        p.origin.x.0 + p.w.0 / 2,
        p.origin.y.0 + p.h.0.saturating_sub(22),
        C_TX3,
        Some(C_BG1),
    );
}

fn draw_control_panel<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let p = d.control_panel_rect();
    let reveal = reveal_clip(d, d.control_anim, p);
    let mut sub = ClipTarget::new(t, reveal);
    draw_control_panel_inner(d, &mut sub, p);
}

fn draw_control_panel_inner<T: PixelTarget>(d: &Desktop, t: &mut T, p: Rect) {
    fill(t, p, C_BG2);
    stroke(t, p, C_LINE);
    fill(
        t,
        rect(p.origin.x.0, p.origin.y.0, p.w.0, 2),
        accent_rgba(d.accent),
    );
    text(
        t,
        "控制中心",
        p.origin.x.0 + 16,
        p.origin.y.0 + 12,
        C_TX,
        Some(C_BG2),
    );
    text(
        t,
        "壁纸",
        p.origin.x.0 + 16,
        p.origin.y.0 + 44,
        C_TX3,
        Some(C_BG2),
    );
    let ac = accent_rgba(d.accent);
    let mut i = 0usize;
    while i < 3 {
        let r = d.cc_swatch_rect(i);
        let mut dy = 0u16;
        while dy < r.h.0 {
            let col = crate::wallpaper_color(i, dy, r.h.0);
            t.fill_span(r.origin.y.0 + dy, r.origin.x.0, r.origin.x.0 + r.w.0, col);
            dy += 1;
        }
        if d.wallpaper == i as u8 {
            stroke2(t, r, ac);
        } else if d.hover_is(r) {
            stroke(t, r, ac);
        } else {
            stroke(t, r, C_LINE);
        }
        text_center(
            t,
            WALLPAPER_NAMES[i],
            r.origin.x.0 + r.w.0 / 2,
            r.origin.y.0 + r.h.0 + 5,
            if d.wallpaper == i as u8 { C_TX } else { C_TX2 },
            Some(C_BG2),
        );
        i += 1;
    }
    text(
        t,
        "强调色",
        p.origin.x.0 + 16,
        p.origin.y.0 + 140,
        C_TX3,
        Some(C_BG2),
    );
    let mut i = 0usize;
    while i < 3 {
        let r = d.cc_accent_rect(i);
        let bg = accent_rgba(i as u8);
        fill(t, r, bg);
        stroke(
            t,
            r,
            if d.accent == i as u8 || d.hover_is(r) {
                C_WHITE
            } else {
                C_LINE
            },
        );
        text(
            t,
            ACCENT_NAMES[i],
            r.origin.x.0 + 10,
            r.origin.y.0 + 9,
            on_accent(i as u8),
            Some(bg),
        );
        i += 1;
    }
    let sb = d.cc_settings_rect();
    let sb_bg = if d.hover_is(sb) { C_BG3 } else { C_BTN };
    fill(t, sb, sb_bg);
    stroke(t, sb, if d.hover_is(sb) { ac } else { C_LINE });
    text_center(
        t,
        "打开设置",
        sb.origin.x.0 + sb.w.0 / 2,
        sb.origin.y.0 + 9,
        C_TX,
        Some(sb_bg),
    );
}

fn draw_ctx<T: PixelTarget>(d: &Desktop, t: &mut T) {
    let r = d.ctx_rect();
    let reveal = reveal_clip(d, d.ctx_anim, r);
    let mut sub = ClipTarget::new(t, reveal);
    draw_ctx_inner(d, &mut sub, r);
}

fn draw_ctx_inner<T: PixelTarget>(d: &Desktop, t: &mut T, r: Rect) {
    fill(t, r, C_CARD);
    stroke(t, r, C_LINE);
    fill(
        t,
        rect(r.origin.x.0, r.origin.y.0, 2, r.h.0),
        accent_rgba(d.accent),
    );
    let items = d.ctx_items();
    let mut i = 0usize;
    while i < items.len() {
        let ir = d.ctx_item_rect(i);
        let hovered = d.hover_is(ir);
        if hovered {
            fill(t, ir, C_BTN);
        }
        text(
            t,
            items[i],
            ir.origin.x.0 + 12,
            ir.origin.y.0 + 8,
            C_TX,
            Some(if hovered { C_BTN } else { C_CARD }),
        );
        i += 1;
    }
}

fn cursor_run(r: u16) -> (u16, u16) {
    if r <= 10 {
        (0, r + 1)
    } else {
        let k = r - 11;
        let s = 5 + k / 3;
        (s, s + 3)
    }
}

fn draw_cursor<T: PixelTarget>(t: &mut T, x: u16, y: u16) {
    // 黑色描边
    fill(t, rect(x, y.saturating_sub(1), 3, 1), C_BLACK);
    let mut r = 0u16;
    while r < 19 {
        let (a, b) = cursor_run(r);
        let oa = x.saturating_add(a.saturating_sub(1));
        let ob = x.saturating_add(b).saturating_add(1);
        fill(t, rect(oa, y.saturating_add(r), ob - oa, 1), C_BLACK);
        r += 1;
    }
    // 白色箭头
    let mut r = 0u16;
    while r < 19 {
        let (a, b) = cursor_run(r);
        fill(
            t,
            rect(x.saturating_add(a), y.saturating_add(r), b - a, 1),
            C_WHITE,
        );
        r += 1;
    }
}
