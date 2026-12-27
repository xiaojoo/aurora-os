//! 安全中心布局、命中、滚轮与绘制入口（绘制细节在同目录 `ui/paint.rs`）。

use aui_core::{Point, Px, Rect};

mod paint;

/// `aui_core::Rect` 的左上角在 `origin` 里；布局代码统一用 `x()/y()` 读取。
pub(crate) trait RectExt {
    fn x(&self) -> u16;
    fn y(&self) -> u16;
}

impl RectExt for Rect {
    fn x(&self) -> u16 {
        self.origin.x.0
    }
    fn y(&self) -> u16 {
        self.origin.y.0
    }
}

pub use paint::paint;

use crate::{
    LogKind, Page, ScanKind, ScanState, Security, UpdateState, FINDING_PENDING,
};

/// 侧栏宽度（像素）。
pub const SIDEBAR_W: u16 = 212;

/// 日志筛选胶囊文案；下标与 `Security::set_log_filter` 的 0..=4 对齐。
pub const LOG_FILTERS: [&str; 5] = ["全部", "威胁", "扫描", "更新", "系统"];

/// 安全中心固定配色（ClamAV 红 + 深色侧栏 + 浅色主画布）。
pub struct Palette;

impl Palette {
    pub const MAIN_BG: u32 = 0xFF_F3_F5_F8;
    pub const SIDEBAR_BG: u32 = 0xFF_15191F;
    pub const SIDEBAR_HOVER: u32 = 0xFF_222831;
    pub const SIDEBAR_LINE: u32 = 0xFF_252C35;
    pub const SIDEBAR_CARD: u32 = 0xFF_1C222A;
    pub const SIDEBAR_TEXT: u32 = 0xFF_F4F6FA;
    pub const SIDEBAR_TEXT2: u32 = 0xFF_8C97A6;
    pub const SIDEBAR_BADGE: u32 = 0xFF_2B333F;
    pub const CARD: u32 = 0xFF_FFFFFF;
    pub const CARD_SOFT: u32 = 0xFF_F8FAFC;
    pub const BORDER: u32 = 0xFF_E1E5EB;
    pub const BORDER_SOFT: u32 = 0xFF_EDF0F4;
    pub const TEXT: u32 = 0xFF_18202B;
    pub const TEXT2: u32 = 0xFF_4D5968;
    pub const TEXT3: u32 = 0xFF_8793A2;
    pub const ACCENT: u32 = 0xFF_D23A2C;
    pub const ACCENT_HOVER: u32 = 0xFF_B82E22;
    pub const ACCENT_SOFT: u32 = 0xFF_FCEAE7;
    pub const ACCENT_SOFT2: u32 = 0xFF_F6D6D1;
    pub const ACCENT_BORDER: u32 = 0xFF_F0BFB8;
    pub const OK: u32 = 0xFF_1C9867;
    pub const OK_SOFT: u32 = 0xFF_E6F5EE;
    pub const WARN: u32 = 0xFF_D28718;
    pub const WARN_SOFT: u32 = 0xFF_FCF1DE;
    pub const INFO: u32 = 0xFF_3478D4;
    pub const INFO_SOFT: u32 = 0xFF_E8F0FB;
    pub const CHIP_BG: u32 = 0xFF_EBEEF3;
    pub const WHITE: u32 = 0xFF_FFFFFF;
    pub const TRACK: u32 = 0xFF_E8EBF0;
    pub const HOVER: u32 = 0xFF_F1F3F6;
    pub const DANGER_SOFT: u32 = 0xFF_FDF1EF;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

/// 安全中心用到的图标（桌面适配器映射到既有 `paint::Icon`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SecurityIcon {
    Shield,
    Search,
    Activity,
    Refresh,
    FileText,
    Gear,
    Folder,
    Trash,
    Check,
    Info,
}

/// 绘制抽象：由 `aui-desktop` 的像素适配器实现，crate 自身保持零渲染依赖。
pub trait SecurityDraw {
    fn fill(&mut self, r: Rect, color: u32);
    fn fill_round(&mut self, r: Rect, radius: u16, color: u32);
    fn stroke_round(&mut self, r: Rect, radius: u16, thickness: u16, color: u32);
    fn text(
        &mut self,
        r: Rect,
        s: &str,
        color: u32,
        scale: u16,
        bold: bool,
        align: TextAlign,
    );
    fn text_width(&self, s: &str, scale: u16, bold: bool) -> u16;
    fn icon(&mut self, r: Rect, icon: SecurityIcon, color: u32);
    fn set_clip(&mut self, clip: Rect);
    fn clear_clip(&mut self);
    fn clickable(&mut self, r: Rect);
}

/// 可交互控件标识。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Nav(Page),
    DashPrimary,
    DashSecondary,
    DashLogsLink,
    ScanProfile(ScanKind),
    ScanAction,
    QuarantineFinding(u8),
    IgnoreFinding(u8),
    QuarantineRestore(u8),
    QuarantineDelete(u8),
    QuarantineClear,
    CheckUpdate,
    LogFilter(u8),
    Toggle(u8),
    Heuristic(u8),
}

// ----------------------------------------------------------------------
// 基础几何 / 文本工具
// ----------------------------------------------------------------------

pub(crate) const fn rect(x: u16, y: u16, w: u16, h: u16) -> Rect {
    Rect {
        origin: Point {
            x: Px(x),
            y: Px(y),
        },
        w: Px(w),
        h: Px(h),
    }
}

pub(crate) fn rright(r: Rect) -> u16 {
    r.x().saturating_add(r.w.0)
}

pub(crate) fn rbottom(r: Rect) -> u16 {
    r.y().saturating_add(r.h.0)
}

pub(crate) fn contains(r: Rect, x: u16, y: u16) -> bool {
    x >= r.x() && x < rright(r) && y >= r.y() && y < rbottom(r)
}

/// 按字节边界截断并追加省略号（返回原串切片或截断前缀，不分配）。
pub(crate) fn fit_text<'a>(
    d: &dyn SecurityDraw,
    s: &'a str,
    max_w: u16,
    scale: u16,
    bold: bool,
) -> &'a str {
    if max_w == 0 {
        return "";
    }
    if d.text_width(s, scale, bold) <= max_w {
        return s;
    }
    let ell_w = d.text_width("…", scale, bold);
    if ell_w >= max_w {
        return "";
    }
    let budget = max_w - ell_w;
    let mut end = 0usize;
    for (i, ch) in s.char_indices() {
        let next = i + ch.len_utf8();
        if d.text_width(&s[..next], scale, bold) > budget {
            break;
        }
        end = next;
    }
    if end == 0 {
        ""
    } else {
        &s[..end]
    }
}

pub(crate) fn fmt_u32(mut n: u32, out: &mut [u8; 12]) -> &str {
    let mut tmp = [0u8; 12];
    let mut k = 0usize;
    if n == 0 {
        tmp[0] = b'0';
        k = 1;
    } else {
        while n > 0 && k < tmp.len() {
            tmp[k] = b'0' + (n % 10) as u8;
            n /= 10;
            k += 1;
        }
    }
    let mut n_out = 0usize;
    while k > 0 && n_out < out.len() {
        k -= 1;
        out[n_out] = tmp[k];
        n_out += 1;
    }
    core::str::from_utf8(&out[..n_out]).unwrap_or("")
}

/// 把字节数写成 `68 B` / `2.3 MB` / `62.9 MB`。
pub(crate) fn fmt_size(size: u32, out: &mut [u8; 16]) -> &str {
    if size < 1024 {
        let mut nb = [0u8; 12];
        let s = fmt_u32(size, &mut nb);
        let mut n = 0usize;
        for &b in s.as_bytes() {
            if n + 2 < out.len() {
                out[n] = b;
                n += 1;
            }
        }
        if n + 2 <= out.len() {
            out[n] = b' ';
            n += 1;
            out[n] = b'B';
            n += 1;
        }
        return core::str::from_utf8(&out[..n]).unwrap_or("");
    }
    let (div, unit): (u32, &[u8]) = if size >= 1024 * 1024 {
        (1024 * 1024, b"MB")
    } else {
        (1024, b"KB")
    };
    let whole = size / div;
    let frac = ((size % div) * 10 / div) as u32;
    let mut n = 0usize;
    let mut wb = [0u8; 12];
    let ws = fmt_u32(whole, &mut wb);
    for &b in ws.as_bytes() {
        if n < out.len() {
            out[n] = b;
            n += 1;
        }
    }
    if n + 4 <= out.len() {
        out[n] = b'.';
        n += 1;
        out[n] = b'0' + frac as u8;
        n += 1;
        out[n] = b' ';
        n += 1;
        out[n] = unit[0];
        n += 1;
        out[n] = unit[1];
        n += 1;
    }
    core::str::from_utf8(&out[..n]).unwrap_or("")
}

// ----------------------------------------------------------------------
// 共享布局
// ----------------------------------------------------------------------

pub(crate) struct Frame {
    pub sidebar: Rect,
    pub head: Rect,
    pub body: Rect,
}

pub(crate) fn frame(content: Rect) -> Frame {
    let sw = SIDEBAR_W.min(content.w.0);
    let sidebar = rect(content.x(), content.y(), sw, content.h.0);
    let main_x = content.x().saturating_add(sw);
    let main_w = content.w.0.saturating_sub(sw);
    let mx = main_x.saturating_add(26);
    let my = content.y().saturating_add(20);
    let mw = main_w.saturating_sub(52);
    let mh = content.h.0.saturating_sub(40);
    let head = rect(mx, my, mw, 44);
    let body_y = my.saturating_add(50);
    let body = rect(mx, body_y, mw, mh.saturating_sub(50));
    Frame { sidebar, head, body }
}

pub(crate) fn status_pill_rect(f: &Frame) -> Rect {
    let w = 182.min(f.head.w.0.saturating_sub(120));
    rect(
        rright(f.head).saturating_sub(w),
        f.head.y().saturating_add(2),
        w,
        30,
    )
}

pub(crate) fn nav_rect(content: Rect, i: usize) -> Rect {
    let sw = SIDEBAR_W.min(content.w.0);
    rect(
        content.x().saturating_add(12),
        content.y().saturating_add(96).saturating_add((i as u16) * 44),
        sw.saturating_sub(24),
        40,
    )
}

pub(crate) fn sidebar_status_rect(content: Rect) -> Rect {
    let sw = SIDEBAR_W.min(content.w.0);
    let h = 64.min(content.h.0);
    rect(
        content.x().saturating_add(14),
        content
            .y()
            .saturating_add(content.h.0.saturating_sub(h + 16)),
        sw.saturating_sub(28),
        h,
    )
}

pub(crate) struct DashLayout {
    pub hero: Rect,
    pub primary: Rect,
    pub secondary: Rect,
    pub comp_title: Rect,
    pub comps: [Rect; 4],
    pub recent_title: Rect,
    pub recent_link: Rect,
    pub recent: Rect,
    pub recent_rows: usize,
}

pub(crate) fn dash_layout(f: &Frame) -> DashLayout {
    let b = f.body;
    let compact = b.h.0 < 500 || b.w.0 < 700;
    let hero_h = if compact { 142 } else { 168 };
    let hero = rect(b.x(), b.y(), b.w.0, hero_h.min(b.h.0));
    let primary = rect(
        hero.x().saturating_add(22),
        rbottom(hero).saturating_sub(46),
        120,
        34,
    );
    let secondary = rect(rright(primary).saturating_add(10), primary.y(), 96, 34);
    let comp_title = rect(b.x(), rbottom(hero).saturating_add(14), b.w.0, 20);
    let cols = if b.w.0 >= 760 { 4usize } else { 2usize };
    let rows = if cols == 4 { 1usize } else { 2usize };
    let card_h = if cols == 4 { 86 } else { 72 };
    let gap = 10u16;
    let card_w = b.w.0.saturating_sub(((cols - 1) as u16) * gap) / cols as u16;
    let cards_y = rbottom(comp_title).saturating_add(4);
    let mut comps = [rect(0, 0, 0, 0); 4];
    let mut i = 0usize;
    while i < 4 {
        let row = (i / cols) as u16;
        let col = (i % cols) as u16;
        comps[i] = rect(
            b.x().saturating_add(col * (card_w + gap)),
            cards_y.saturating_add(row * (card_h + 8)),
            card_w,
            card_h,
        );
        i += 1;
    }
    let comp_bottom = cards_y.saturating_add((rows as u16) * (card_h + 8) - 8);
    let recent_title = rect(b.x(), comp_bottom.saturating_add(12), b.w.0, 20);
    let recent_link = rect(
        rright(recent_title).saturating_sub(64),
        recent_title.y(),
        64,
        20,
    );
    let recent_y = rbottom(recent_title).saturating_add(4);
    let recent_h = rbottom(b).saturating_sub(recent_y).min(220);
    let recent = rect(b.x(), recent_y, b.w.0, recent_h);
    let recent_rows = (recent_h.saturating_sub(14) / 30).min(5) as usize;
    DashLayout {
        hero,
        primary,
        secondary,
        comp_title,
        comps,
        recent_title,
        recent_link,
        recent,
        recent_rows,
    }
}

pub(crate) struct ScanLayout {
    pub profiles: [Rect; 3],
    pub action: Rect,
    pub progress: Rect,
    pub results: Rect,
    pub results_rows: usize,
}

pub(crate) fn scan_layout(f: &Frame) -> ScanLayout {
    let b = f.body;
    let compact = b.h.0 < 500;
    let ph = if compact { 76 } else { 84 };
    let gap = 10u16;
    let pw = b.w.0.saturating_sub(20) / 3;
    let profiles = [
        rect(b.x(), b.y(), pw, ph),
        rect(b.x().saturating_add(pw + gap), b.y(), pw, ph),
        rect(b.x().saturating_add((pw + gap) * 2), b.y(), pw, ph),
    ];
    let action_y = b.y().saturating_add(ph + 10);
    let action = rect(b.x(), action_y, 124, 34);
    let progress_h = if compact { 88 } else { 96 };
    let progress = rect(b.x(), action_y.saturating_add(34 + 10), b.w.0, progress_h);
    let results_y = rbottom(progress).saturating_add(10);
    let results = rect(
        b.x(),
        results_y,
        b.w.0,
        rbottom(b).saturating_sub(results_y),
    );
    let results_rows = (results.h.0.saturating_sub(38) / 44).min(4) as usize;
    ScanLayout {
        profiles,
        action,
        progress,
        results,
        results_rows,
    }
}

pub(crate) fn finding_row(l: &ScanLayout, i: usize) -> Option<Rect> {
    if i >= l.results_rows {
        return None;
    }
    Some(rect(
        l.results.x().saturating_add(8),
        l.results
            .y()
            .saturating_add(30 + 8)
            .saturating_add((i as u16) * 44),
        l.results.w.0.saturating_sub(16),
        42,
    ))
}

pub(crate) fn finding_ignore_btn(l: &ScanLayout, i: usize) -> Option<Rect> {
    let row = finding_row(l, i)?;
    Some(rect(
        rright(row).saturating_sub(10 + 56),
        row.y().saturating_add(8),
        56,
        26,
    ))
}

pub(crate) fn finding_quarantine_btn(l: &ScanLayout, i: usize) -> Option<Rect> {
    let ign = finding_ignore_btn(l, i)?;
    Some(rect(
        ign.x().saturating_sub(8 + 56),
        ign.y(),
        56,
        26,
    ))
}

pub(crate) struct QuarLayout {
    pub summary: Rect,
    pub clear: Rect,
    pub table: Rect,
    pub visible_rows: usize,
}

pub(crate) fn quar_layout(f: &Frame) -> QuarLayout {
    let b = f.body;
    let summary = rect(b.x(), b.y(), b.w.0, 72.min(b.h.0));
    let clear = rect(
        rright(summary).saturating_sub(112),
        summary.y().saturating_add(20),
        92,
        32,
    );
    let table_y = rbottom(summary).saturating_add(12);
    let table = rect(
        b.x(),
        table_y,
        b.w.0,
        rbottom(b).saturating_sub(table_y),
    );
    let visible_rows = (table.h.0.saturating_sub(38) / 48) as usize;
    QuarLayout {
        summary,
        clear,
        table,
        visible_rows,
    }
}

pub(crate) fn q_row_rect(l: &QuarLayout, slot: usize) -> Rect {
    rect(
        l.table.x().saturating_add(8),
        l.table
            .y()
            .saturating_add(34)
            .saturating_add((slot as u16) * 48),
        l.table.w.0.saturating_sub(16),
        44,
    )
}

pub(crate) fn q_delete_btn(l: &QuarLayout, slot: usize) -> Rect {
    let row = q_row_rect(l, slot);
    rect(
        rright(row).saturating_sub(10 + 54),
        row.y().saturating_add(9),
        54,
        26,
    )
}

pub(crate) fn q_restore_btn(l: &QuarLayout, slot: usize) -> Rect {
    let del = q_delete_btn(l, slot);
    rect(del.x().saturating_sub(8 + 54), del.y(), 54, 26)
}

pub(crate) struct UpdatesLayout {
    pub top: Rect,
    pub check: Rect,
    pub versions: [Rect; 3],
    pub bottom: Rect,
    pub bottom_rows: usize,
}

pub(crate) fn updates_layout(f: &Frame) -> UpdatesLayout {
    let b = f.body;
    let compact = b.h.0 < 500;
    let top_h = if compact { 128 } else { 150 };
    let top = rect(b.x(), b.y(), b.w.0, top_h.min(b.h.0));
    let check = rect(
        rright(top).saturating_sub(128),
        top.y().saturating_add(24),
        108,
        34,
    );
    let ver_y = rbottom(top).saturating_add(12);
    let vh = if compact { 78 } else { 88 };
    let vw = b.w.0.saturating_sub(20) / 3;
    let versions = [
        rect(b.x(), ver_y, vw, vh),
        rect(b.x().saturating_add(vw + 10), ver_y, vw, vh),
        rect(b.x().saturating_add((vw + 10) * 2), ver_y, vw, vh),
    ];
    let bottom_y = ver_y.saturating_add(vh + 12);
    let bottom = rect(
        b.x(),
        bottom_y,
        b.w.0,
        rbottom(b).saturating_sub(bottom_y),
    );
    let bottom_rows = (bottom.h.0.saturating_sub(54) / 24).min(6) as usize;
    UpdatesLayout {
        top,
        check,
        versions,
        bottom,
        bottom_rows,
    }
}

pub(crate) struct LogsLayout {
    pub chips: [Rect; 5],
    pub card: Rect,
    pub visible_rows: usize,
}

pub(crate) fn logs_layout(f: &Frame) -> LogsLayout {
    let b = f.body;
    let mut chips = [rect(0, 0, 0, 0); 5];
    let mut i = 0usize;
    while i < 5 {
        chips[i] = rect(
            b.x().saturating_add((i as u16) * (56 + 8)),
            b.y(),
            56,
            30,
        );
        i += 1;
    }
    let card_y = b.y().saturating_add(42);
    let card = rect(b.x(), card_y, b.w.0, rbottom(b).saturating_sub(card_y));
    let visible_rows = (card.h.0.saturating_sub(16) / 36).max(1) as usize;
    LogsLayout {
        chips,
        card,
        visible_rows,
    }
}

pub(crate) struct SettingsLayout {
    pub cards: [Rect; 4],
    pub toggles: [Rect; 6],
    pub heur: [Rect; 3],
}

pub(crate) fn settings_layout(f: &Frame) -> SettingsLayout {
    let b = f.body;
    let gap = 12u16;
    let col_w = b.w.0.saturating_sub(gap) / 2;
    let lx = b.x();
    let rx = b.x().saturating_add(col_w + gap);
    let c0 = rect(lx, b.y(), col_w, 150.min(b.h.0));
    let c1_y = rbottom(c0).saturating_add(12);
    let c1 = rect(
        lx,
        c1_y,
        col_w,
        156.min(rbottom(b).saturating_sub(c1_y)),
    );
    let c2 = rect(rx, b.y(), col_w, 102.min(b.h.0));
    let c3_y = rbottom(c2).saturating_add(12);
    let c3 = rect(rx, c3_y, col_w, rbottom(b).saturating_sub(c3_y));

    // 保护卡片三行开关：id 0/1/2。
    let mut toggles = [rect(0, 0, 0, 0); 6];
    let t0_x = rright(c0).saturating_sub(56);
    let mut i = 0usize;
    while i < 3 {
        let row_y = c0.y().saturating_add(34 + (i as u16) * 38);
        toggles[i] = rect(t0_x, row_y.saturating_add(8), 40, 22);
        i += 1;
    }
    // 扫描与更新：启发式三档 + 自动更新/隔离前备份。
    let seg_y = c1.y().saturating_add(42);
    let seg_x = rright(c1).saturating_sub(16 + 134);
    let mut heur = [rect(0, 0, 0, 0); 3];
    let mut k = 0usize;
    while k < 3 {
        heur[k] = rect(
            seg_x.saturating_add((k as u16) * (42 + 4)),
            seg_y,
            42,
            26,
        );
        k += 1;
    }
    let t1_x = rright(c1).saturating_sub(56);
    toggles[3] = rect(t1_x, c1.y().saturating_add(78 + 7), 40, 22);
    toggles[4] = rect(t1_x, c1.y().saturating_add(112 + 7), 40, 22);
    // 守护进程卡片开关：id 5。
    toggles[5] = rect(
        rright(c2).saturating_sub(56),
        c2.y().saturating_add(48),
        40,
        22,
    );
    SettingsLayout {
        cards: [c0, c1, c2, c3],
        toggles,
        heur,
    }
}

// ----------------------------------------------------------------------
// 命中与控件矩形
// ----------------------------------------------------------------------

pub(crate) fn hit_at(sec: &Security, content: Rect, x: u16, y: u16) -> Option<(Hit, Rect)> {
    let f = frame(content);
    if contains(f.sidebar, x, y) {
        let mut i = 0usize;
        while i < Page::COUNT {
            let r = nav_rect(content, i);
            if contains(r, x, y) {
                return Some((Hit::Nav(Page::ALL[i]), r));
            }
            i += 1;
        }
        return None;
    }
    if !contains(f.body, x, y) {
        return None;
    }
    match sec.page() {
        Page::Dashboard => {
            let l = dash_layout(&f);
            if contains(l.primary, x, y) {
                return Some((Hit::DashPrimary, l.primary));
            }
            if contains(l.secondary, x, y) {
                return Some((Hit::DashSecondary, l.secondary));
            }
            if contains(l.recent_link, x, y) {
                return Some((Hit::DashLogsLink, l.recent_link));
            }
            None
        }
        Page::Scan => {
            let l = scan_layout(&f);
            if sec.scan_state() != ScanState::Scanning {
                let mut i = 0usize;
                while i < 3 {
                    if contains(l.profiles[i], x, y) {
                        return Some((Hit::ScanProfile(ScanKind::ALL[i]), l.profiles[i]));
                    }
                    i += 1;
                }
            }
            if contains(l.action, x, y) {
                return Some((Hit::ScanAction, l.action));
            }
            let mut i = 0usize;
            while i < sec.finding_len() && i < l.results_rows {
                if let Some(fi) = sec.finding(i) {
                    if fi.resolved == FINDING_PENDING {
                        if let Some(qr) = finding_quarantine_btn(&l, i) {
                            if contains(qr, x, y) {
                                return Some((Hit::QuarantineFinding(i as u8), qr));
                            }
                        }
                        if let Some(ir) = finding_ignore_btn(&l, i) {
                            if contains(ir, x, y) {
                                return Some((Hit::IgnoreFinding(i as u8), ir));
                            }
                        }
                    }
                }
                i += 1;
            }
            None
        }
        Page::Quarantine => {
            let l = quar_layout(&f);
            if sec.quarantine_len() > 0 && contains(l.clear, x, y) {
                return Some((Hit::QuarantineClear, l.clear));
            }
            if contains(l.table, x, y) {
                let scroll = sec.q_scroll() as usize;
                let mut slot = 0usize;
                while slot < l.visible_rows {
                    let abs = scroll + slot;
                    if abs >= sec.quarantine_len() {
                        break;
                    }
                    let rr = q_restore_btn(&l, slot);
                    if contains(rr, x, y) {
                        return Some((Hit::QuarantineRestore(abs as u8), rr));
                    }
                    let dr = q_delete_btn(&l, slot);
                    if contains(dr, x, y) {
                        return Some((Hit::QuarantineDelete(abs as u8), dr));
                    }
                    slot += 1;
                }
            }
            None
        }
        Page::Updates => {
            let l = updates_layout(&f);
            if sec.update_state() != UpdateState::Checking && contains(l.check, x, y) {
                return Some((Hit::CheckUpdate, l.check));
            }
            None
        }
        Page::Logs => {
            let l = logs_layout(&f);
            let mut i = 0usize;
            while i < 5 {
                if contains(l.chips[i], x, y) {
                    return Some((Hit::LogFilter(i as u8), l.chips[i]));
                }
                i += 1;
            }
            None
        }
        Page::Settings => {
            let l = settings_layout(&f);
            let mut i = 0usize;
            while i < 6 {
                if contains(l.toggles[i], x, y) {
                    return Some((Hit::Toggle(i as u8), l.toggles[i]));
                }
                i += 1;
            }
            let mut k = 0usize;
            while k < 3 {
                if contains(l.heur[k], x, y) {
                    return Some((Hit::Heuristic(k as u8), l.heur[k]));
                }
                k += 1;
            }
            None
        }
    }
}

pub(crate) fn control_rect(sec: &Security, content: Rect, hit: Hit) -> Option<Rect> {
    let f = frame(content);
    match hit {
        Hit::Nav(p) => Some(nav_rect(content, p.index())),
        Hit::DashPrimary => Some(dash_layout(&f).primary),
        Hit::DashSecondary => Some(dash_layout(&f).secondary),
        Hit::DashLogsLink => Some(dash_layout(&f).recent_link),
        Hit::ScanProfile(k) => Some(scan_layout(&f).profiles[k.index()]),
        Hit::ScanAction => Some(scan_layout(&f).action),
        Hit::QuarantineFinding(i) => finding_quarantine_btn(&scan_layout(&f), i as usize),
        Hit::IgnoreFinding(i) => finding_ignore_btn(&scan_layout(&f), i as usize),
        Hit::QuarantineRestore(i) => {
            let l = quar_layout(&f);
            let idx = i as usize;
            if idx >= sec.quarantine_len() || idx < sec.q_scroll() as usize {
                return None;
            }
            let slot = idx - sec.q_scroll() as usize;
            if slot < l.visible_rows {
                Some(q_restore_btn(&l, slot))
            } else {
                None
            }
        }
        Hit::QuarantineDelete(i) => {
            let l = quar_layout(&f);
            let idx = i as usize;
            if idx >= sec.quarantine_len() || idx < sec.q_scroll() as usize {
                return None;
            }
            let slot = idx - sec.q_scroll() as usize;
            if slot < l.visible_rows {
                Some(q_delete_btn(&l, slot))
            } else {
                None
            }
        }
        Hit::QuarantineClear => Some(quar_layout(&f).clear),
        Hit::CheckUpdate => Some(updates_layout(&f).check),
        Hit::LogFilter(i) => {
            let l = logs_layout(&f);
            l.chips.get(i as usize).copied()
        }
        Hit::Toggle(id) => {
            let l = settings_layout(&f);
            l.toggles.get(id as usize).copied()
        }
        Hit::Heuristic(k) => {
            let l = settings_layout(&f);
            l.heur.get(k as usize).copied()
        }
    }
}

impl Security {
    /// 返回指针下的可交互控件矩形（供桌面 hover 脏区与手形光标）。
    pub fn hover_rect(&self, content: Rect, x: u16, y: u16) -> Option<Rect> {
        hit_at(self, content, x, y).map(|(_, r)| r)
    }

    /// 处理一次点击；命中可交互控件并产生状态变化时返回 true。
    pub fn click(&mut self, content: Rect, x: u16, y: u16) -> bool {
        let Some((hit, _)) = hit_at(self, content, x, y) else {
            return false;
        };
        match hit {
            Hit::Nav(p) => self.set_page(p),
            Hit::DashPrimary => {
                if self.pending_findings() > 0 {
                    self.set_page(Page::Scan)
                } else if !self.realtime_on() {
                    self.toggle_setting(0)
                } else {
                    let a = self.start_scan(ScanKind::Quick);
                    let b = self.set_page(Page::Scan);
                    a || b
                }
            }
            Hit::DashSecondary => {
                let a = self.start_scan(ScanKind::Full);
                let b = self.set_page(Page::Scan);
                a || b
            }
            Hit::DashLogsLink => self.set_page(Page::Logs),
            Hit::ScanProfile(k) => self.select_scan_kind(k),
            Hit::ScanAction => {
                if self.scan_state() == ScanState::Scanning {
                    self.stop_scan()
                } else {
                    self.start_scan(self.scan_kind())
                }
            }
            Hit::QuarantineFinding(i) => self.quarantine_finding(i as usize),
            Hit::IgnoreFinding(i) => self.ignore_finding(i as usize),
            Hit::QuarantineRestore(i) => self.restore_quarantine(i as usize),
            Hit::QuarantineDelete(i) => self.delete_quarantine(i as usize),
            Hit::QuarantineClear => self.clear_quarantine(),
            Hit::CheckUpdate => self.start_update(),
            Hit::LogFilter(i) => self.set_log_filter(i),
            Hit::Toggle(id) => self.toggle_setting(id),
            Hit::Heuristic(k) => self.set_heuristic(k),
        }
    }

    /// 滚轮：按行滚动日志/隔离区列表；正 delta 表示向下。
    pub fn wheel(&mut self, content: Rect, delta: i32) -> bool {
        if delta == 0 {
            return false;
        }
        let f = frame(content);
        let step = if delta > 0 { 1i32 } else { -1i32 };
        match self.page() {
            Page::Logs => {
                let l = logs_layout(&f);
                let max = self.filtered_log_len().saturating_sub(l.visible_rows);
                let cur = self.log_scroll() as i32;
                let next = (cur + step).clamp(0, max as i32) as u16;
                self.set_log_scroll(next)
            }
            Page::Quarantine => {
                let l = quar_layout(&f);
                let max = self.quarantine_len().saturating_sub(l.visible_rows);
                let cur = self.q_scroll() as i32;
                let next = (cur + step).clamp(0, max as i32) as u16;
                self.set_q_scroll(next)
            }
            _ => false,
        }
    }
}

/// 日志分类的颜色（供绘制与测试复用）。
pub(crate) fn log_kind_color(kind: LogKind) -> u32 {
    match kind {
        LogKind::Threat => Palette::ACCENT,
        LogKind::Scan => Palette::INFO,
        LogKind::Update => Palette::OK,
        LogKind::System => Palette::TEXT2,
    }
}

/// 便于 `paint.rs` 判断当前筛选是否选中。
pub(crate) fn log_filter_active(sec: &Security, i: usize) -> bool {
    sec.log_filter() as usize == i
}

/// 便于 `paint.rs` 访问的日志时间格式。
pub(crate) fn log_time<'a>(entry: &crate::LogEntry, out: &'a mut [u8; 8]) -> &'a str {
    let n = crate::fmt_secs(entry.secs(), out);
    core::str::from_utf8(&out[..n]).unwrap_or("")
}