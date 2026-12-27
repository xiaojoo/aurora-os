//! 软件中心布局 + 绘制（ADR-862）。
//!
//! 布局只依赖 `Store` 状态与窗口正文矩形；绘制通过 [`StoreDraw`] 输出，桌面适配器
//! 负责把矩形/文字/图标画到 AUI 像素目标上，因此本文件可以完全留在独立目录中。

use aui_core::{Px, Point, Rect};

use crate::{App, AppState, Section, Store, StoreIcon, CATEGORIES, RAIL_LABELS, STORE_APP_COUNT};
use crate::STORE_CATEGORIES;

const RAIL_W: u16 = 64;
const MAIN_PAD: u16 = 16;
const HEADER_H: u16 = 30;
const SECTION_GAP: u16 = 10;
const CHIPS_H: u16 = 26;
const CHIP_W: u16 = 52;
const CHIP_GAP: u16 = 6;
const SEARCH_W: u16 = 200;
const UPDATE_ALL_W: u16 = 78;
const BANNER_H: u16 = 90;
const CARD_H: u16 = 70;
const CARD_GAP: u16 = 10;
const CARD_BTN_W: u16 = 78;
const CARD_BTN_H: u16 = 28;
const RAIL_BTN_SIZE: u16 = 44;
const RAIL_BTN_GAP: u16 = 8;
const RAIL_PAD_TOP: u16 = 12;

const CARD_RADIUS: u16 = 10;
const BANNER_RADIUS: u16 = 12;

const fn rect(x: u16, y: u16, w: u16, h: u16) -> Rect {
    Rect {
        origin: Point {
            x: Px(x),
            y: Px(y),
        },
        w: Px(w),
        h: Px(h),
    }
}

fn contains(r: Rect, x: u16, y: u16) -> bool {
    x >= r.origin.x.0
        && y >= r.origin.y.0
        && x < r.origin.x.0.saturating_add(r.w.0)
        && y < r.origin.y.0.saturating_add(r.h.0)
}

/// 可点击/可悬停的控件。`Action` 带软件在目录里的全局下标。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Hit {
    Rail(u8),
    Search,
    Category(u8),
    UpdateAll,
    Action(usize),
}

/// 软件中心正文布局（窗口圆角内区、标题栏以下）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Layout {
    pub(crate) content: Rect,
    pub(crate) rail: Rect,
    pub(crate) rail_btns: [Rect; 4],
    pub(crate) inner_x: u16,
    pub(crate) inner_w: u16,
    pub(crate) title: Rect,
    pub(crate) search: Rect,
    pub(crate) chips: [Rect; 5],
    pub(crate) update_all: Option<Rect>,
    pub(crate) viewport: Rect,
    pub(crate) scroll: u16,
    pub(crate) total_h: u16,
    pub(crate) max_scroll: u16,
    pub(crate) show_banner: bool,
    pub(crate) banner: Option<Rect>,
    pub(crate) grid_top: i32,
    pub(crate) visible: usize,
}

impl Layout {
    pub(crate) fn new(store: &Store, content: Rect) -> Layout {
        let rail_w = RAIL_W.min(content.w.0);
        let rail = rect(content.origin.x.0, content.origin.y.0, rail_w, content.h.0);
        let main_x = content.origin.x.0.saturating_add(rail_w);
        let inner_x = main_x.saturating_add(MAIN_PAD);
        let inner_w = content
            .w
            .0
            .saturating_sub(rail_w.saturating_add(MAIN_PAD * 2));
        let y0 = content.origin.y.0.saturating_add(MAIN_PAD);

        let mut rail_btns = [rect(0, 0, 0, 0); 4];
        let mut i = 0usize;
        while i < 4 {
            rail_btns[i] = rect(
                rail.origin.x.0.saturating_add((rail_w.saturating_sub(RAIL_BTN_SIZE)) / 2),
                content
                    .origin
                    .y
                    .0
                    .saturating_add(RAIL_PAD_TOP)
                    .saturating_add((i as u16) * (RAIL_BTN_SIZE + RAIL_BTN_GAP)),
                RAIL_BTN_SIZE,
                RAIL_BTN_SIZE,
            );
            i += 1;
        }

        let title = rect(inner_x, y0, inner_w, HEADER_H);
        let search_w = SEARCH_W.min(inner_w);
        let search = rect(
            inner_x.saturating_add(inner_w.saturating_sub(search_w)),
            y0.saturating_add((HEADER_H.saturating_sub(30)) / 2),
            search_w,
            30,
        );

        let chips_y = y0.saturating_add(HEADER_H + SECTION_GAP);
        let mut chips = [rect(0, 0, 0, 0); 5];
        let mut c = 0usize;
        while c < 5 {
            chips[c] = rect(
                inner_x
                    .saturating_add((c as u16) * (CHIP_W + CHIP_GAP)),
                chips_y,
                CHIP_W,
                CHIPS_H,
            );
            c += 1;
        }
        let update_all = if store.section() == Section::Updates && store.update_count() > 0 {
            Some(rect(
                inner_x
                    .saturating_add(inner_w.saturating_sub(UPDATE_ALL_W)),
                chips_y,
                UPDATE_ALL_W,
                CHIPS_H,
            ))
        } else {
            None
        };

        let viewport_y = chips_y.saturating_add(CHIPS_H + SECTION_GAP);
        let bottom = content
            .origin
            .y
            .0
            .saturating_add(content.h.0)
            .saturating_sub(MAIN_PAD);
        let viewport = rect(
            inner_x,
            viewport_y,
            inner_w,
            bottom.saturating_sub(viewport_y),
        );

        let visible = store.visible_count();
        let show_banner = store.section() == Section::Featured && store.category() == 0;
        let grid_offset = if show_banner { BANNER_H + CARD_GAP } else { 0 };
        let list_h = if visible == 0 {
            36
        } else {
            let rows = ((visible + 1) / 2) as u16;
            rows.saturating_mul(CARD_H)
                .saturating_add(rows.saturating_sub(1).saturating_mul(CARD_GAP))
        };
        let total_h = grid_offset.saturating_add(list_h);
        let max_scroll = total_h.saturating_sub(viewport.h.0);
        let scroll = store.scroll().min(max_scroll);
        let grid_top = viewport.origin.y.0 as i32 - scroll as i32 + grid_offset as i32;

        let banner = if show_banner {
            scroll_y(viewport, viewport.origin.y.0 as i32 - scroll as i32, BANNER_H)
                .map(|y| rect(inner_x, y, inner_w, BANNER_H))
        } else {
            None
        };

        Layout {
            content,
            rail,
            rail_btns,
            inner_x,
            inner_w,
            title,
            search,
            chips,
            update_all,
            viewport,
            scroll,
            total_h,
            max_scroll,
            show_banner,
            banner,
            grid_top,
            visible,
        }
    }

    /// 卡片内右侧操作按钮（安装/更新/卸载）。卡片太窄时仍保证按钮不越界。
    pub(crate) fn action_rect(&self, card: Rect) -> Rect {
        let x = card
            .origin
            .x
            .0
            .saturating_add(card.w.0)
            .saturating_sub(12 + CARD_BTN_W)
            .max(card.origin.x.0);
        rect(
            x,
            card.origin.y.0.saturating_add((CARD_H.saturating_sub(CARD_BTN_H)) / 2),
            CARD_BTN_W,
            CARD_BTN_H,
        )
    }

    /// 第 `slot` 个可见条目的卡片矩形（已应用滚动；完全不可见返回 None）。
    pub(crate) fn card_rect(&self, store: &Store, slot: usize) -> Option<Rect> {
        if slot >= self.visible {
            return None;
        }
        let card_w = self.inner_w.saturating_sub(CARD_GAP) / 2;
        if card_w == 0 {
            return None;
        }
        let col = (slot % 2) as u16;
        let row = (slot / 2) as i32;
        let top = self.grid_top + row * (CARD_H + CARD_GAP) as i32;
        // 卡片保持完整 70px 高度，由外层视口裁剪；只有顶部滚出可见区才隐藏。
        let y = scroll_y(self.viewport, top, CARD_H)?;
        let x = self
            .inner_x
            .saturating_add(col.saturating_mul(card_w + CARD_GAP));
        let _ = store;
        Some(rect(x, y, card_w, CARD_H))
    }

    /// 空态提示行矩形（在滚动内容顶部）。
    pub(crate) fn empty_rect(&self, store: &Store) -> Option<Rect> {
        let _ = store;
        let y = scroll_y(self.viewport, self.grid_top, 36)?;
        Some(rect(self.inner_x, y, self.inner_w, 36))
    }

    fn hit_with_rect(&self, store: &Store, x: u16, y: u16) -> Option<(Hit, Rect)> {
        if !contains(self.content, x, y) {
            return None;
        }
        let mut i = 0usize;
        while i < 4 {
            let r = self.rail_btns[i];
            if contains(r, x, y) {
                return Some((Hit::Rail(i as u8), r));
            }
            i += 1;
        }
        if contains(self.search, x, y) {
            return Some((Hit::Search, self.search));
        }
        let mut c = 0usize;
        while c < 5 {
            let r = self.chips[c];
            if contains(r, x, y) {
                return Some((Hit::Category(c as u8), r));
            }
            c += 1;
        }
        if let Some(r) = self.update_all {
            if contains(r, x, y) {
                return Some((Hit::UpdateAll, r));
            }
        }
        if !contains(self.viewport, x, y) {
            return None;
        }
        let mut slot = 0usize;
        while slot < self.visible {
            if let Some((idx, app)) = store.visible_at(slot) {
                if action_enabled(app) {
                    if let Some(card) = self.card_rect(store, slot) {
                        let btn = self.action_rect(card);
                        // 按钮必须实际落在视口内才可点（卡片可能只露出顶部）。
                        if contains(self.viewport, x, y) && contains(btn, x, y) {
                            return Some((Hit::Action(idx), btn));
                        }
                    }
                }
            }
            slot += 1;
        }
        None
    }

    /// 指针命中的可交互控件（只禁用按钮不参与命中/手形指针）。
    pub(crate) fn hit_test(&self, store: &Store, x: u16, y: u16) -> Option<Hit> {
        self.hit_with_rect(store, x, y).map(|(hit, _)| hit)
    }

    /// 指针命中的控件矩形（用于 hover 脏区比较）。
    pub(crate) fn hover_rect(&self, store: &Store, x: u16, y: u16) -> Option<Rect> {
        self.hit_with_rect(store, x, y).map(|(_, r)| r)
    }
}

/// 滚动内容的纵向可见性：返回原始顶部坐标（保持完整高度，交给视口裁剪）。
/// 完全在视口外或顶部已滚出屏幕（u16 无法表示负坐标）时返回 None。
fn scroll_y(viewport: Rect, top: i32, h: u16) -> Option<u16> {
    let vy0 = viewport.origin.y.0 as i32;
    let vy1 = vy0 + viewport.h.0 as i32;
    if h == 0 || viewport.h.0 == 0 || top < 0 || top + h as i32 <= vy0 || top >= vy1 {
        None
    } else {
        Some(top as u16)
    }
}

/// 操作按钮是否可点击。
pub(crate) fn action_enabled(app: &App) -> bool {
    !app.state.busy() && !(app.state == AppState::Installed && app.system)
}

/// 操作按钮文案。
pub(crate) fn action_label(app: &App) -> &'static str {
    match app.state {
        AppState::NotInstalled => "安装",
        AppState::Installing => "安装中",
        AppState::UpdateAvailable => "更新",
        AppState::Updating => "更新中",
        AppState::Installed => {
            if app.system {
                "系统内置"
            } else {
                "卸载"
            }
        }
    }
}

/// 颜色表（由桌面按当前强调色/主题 token 构造）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    /// 卡片/侧栏底色（ARGB）。
    pub bg1: u32,
    /// 正文与搜索框底色。
    pub bg2: u32,
    /// 图标块、进度条轨道与未激活按钮底色。
    pub bg3: u32,
    /// 描边分割线。
    pub line: u32,
    /// 主文字。
    pub tx: u32,
    /// 次级文字。
    pub tx2: u32,
    /// 辅助文字/占位/详情。
    pub tx3: u32,
    /// 当前强调色。
    pub accent: u32,
    /// 强调色悬停/按下变体。
    pub accent_dark: u32,
    /// 强调色柔和底（由强调色带透明度生成）。
    pub accent_soft: u32,
    /// 强调色底上的图标/选中文字色。
    pub accent_ink: u32,
    /// 强调色实底上的文字色。
    pub on_accent: u32,
    /// 更新角标警示色。
    pub warn: u32,
    /// 气泡底色。
    pub pop: u32,
    /// 气泡描边。
    pub pop_edge: u32,
    /// 气泡文字。
    pub glass_ink: u32,
    /// 中性按钮悬停底色。
    pub btn_hover: u32,
}

/// 文字在矩形内的对齐方式（纵向统一按文字墨迹居中）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextAlign {
    /// 左对齐（文字在矩形内纵向居中）。
    Left,
    /// 水平垂直居中。
    Center,
}

/// 桌面绘制适配器。所有方法都接受 ARGB（0xFFRRGGBB 不透明，其余 alpha 混合）。
pub trait StoreDraw {
    /// 填充直角矩形。
    fn fill(&mut self, r: Rect, color: u32);
    /// 填充抗锯齿圆角矩形。
    fn fill_round(&mut self, r: Rect, radius: u16, color: u32);
    /// 画圆角矩形描边。
    fn stroke_round(&mut self, r: Rect, radius: u16, thickness: u16, color: u32);
    /// 填充圆角三色水平渐变（横幅）。
    fn fill_round_gradient(&mut self, r: Rect, radius: u16, c0: u32, c1: u32, c2: u32);
    /// 在矩形区域内绘制文字；`scale` 为字号倍率（1=基础字号），`bold` 为半粗体。
    fn text(&mut self, r: Rect, s: &str, color: u32, scale: u16, bold: bool, align: TextAlign);
    /// 量取文字像素宽度（用于光标位置与气泡宽度）。
    fn text_width(&self, s: &str, scale: u16, bold: bool) -> u16;
    /// 画 24×24 线性图标。
    fn icon(&mut self, r: Rect, icon: StoreIcon, color: u32);
    /// 设置矩形裁剪区（滚动视口）。
    fn set_clip(&mut self, clip: Rect);
    /// 清除裁剪区。
    fn clear_clip(&mut self);
    /// 声明一个可点击矩形（用于手形指针）。
    fn clickable(&mut self, r: Rect);
}

struct Buf<const N: usize> {
    b: [u8; N],
    len: usize,
}

impl<const N: usize> Buf<N> {
    fn new() -> Self {
        Buf {
            b: [0u8; N],
            len: 0,
        }
    }

    fn push_str(&mut self, s: &str) {
        for &c in s.as_bytes() {
            if self.len < N {
                self.b[self.len] = c;
                self.len += 1;
            }
        }
    }

    fn push_usize(&mut self, mut n: usize) {
        let mut tmp = [0u8; 20];
        let mut i = 0usize;
        if n == 0 {
            self.push_str("0");
            return;
        }
        while n > 0 && i < tmp.len() {
            tmp[i] = b'0' + (n % 10) as u8;
            n /= 10;
            i += 1;
        }
        while i > 0 {
            i -= 1;
            if self.len < N {
                self.b[self.len] = tmp[i];
                self.len += 1;
            }
        }
    }

    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.b[..self.len]).unwrap_or("")
    }
}

fn rail_icon(i: usize) -> StoreIcon {
    match i {
        0 => StoreIcon::Store,
        1 => StoreIcon::Grid,
        2 => StoreIcon::Drive,
        _ => StoreIcon::Refresh,
    }
}

const RAIL_BADGE_INK: u32 = 0xFF_1A_12_03;
const BANNER_C0: u32 = 0xFF_0E_6F_7A;
const BANNER_C1: u32 = 0xFF_1F_B5_A4;
const BANNER_C2: u32 = 0xFF_3F_7D_E0;

/// 绘制整个软件中心正文（调用方已按窗口标题栏裁切到圆角内区）。
pub fn paint<D: StoreDraw>(
    d: &mut D,
    store: &Store,
    content: Rect,
    pointer: (u16, u16),
    pal: &Palette,
) {
    let layout = Layout::new(store, content);
    let hover = layout.hit_test(store, pointer.0, pointer.1);

    // 整页底色 + 左侧栏。
    d.fill(content, pal.bg2);
    d.fill(layout.rail, pal.bg1);
    if layout.rail.w.0 > 1 {
        d.fill(
            rect(
                layout.rail.origin.x.0 + layout.rail.w.0 - 1,
                layout.rail.origin.y.0,
                1,
                layout.rail.h.0,
            ),
            pal.line,
        );
    }
    let upd = store.update_count();
    let mut i = 0usize;
    while i < 4 {
        let r = layout.rail_btns[i];
        let selected = store.section().index() == i;
        let hov = hover == Some(Hit::Rail(i as u8));
        if selected {
            d.fill_round(r, 12, pal.accent);
        } else if hov {
            d.fill_round(r, 12, pal.bg3);
        }
        let color = if selected {
            pal.on_accent
        } else if hov {
            pal.tx
        } else {
            pal.tx2
        };
        d.icon(
            rect(
                r.origin.x.0.saturating_add((RAIL_BTN_SIZE - 22) / 2),
                r.origin.y.0.saturating_add((RAIL_BTN_SIZE - 22) / 2),
                22,
                22,
            ),
            rail_icon(i),
            color,
        );
        if i == 3 && upd > 0 {
            let badge = rect(
                r.origin.x.0.saturating_add(RAIL_BTN_SIZE).saturating_sub(18),
                r.origin.y.0.saturating_add(2),
                16,
                16,
            );
            d.fill_round(badge, 8, pal.warn);
            let mut b = Buf::<4>::new();
            if upd > 9 {
                b.push_str("9+");
            } else {
                b.push_usize(upd);
            }
            d.text(badge, b.as_str(), RAIL_BADGE_INK, 1, true, TextAlign::Center);
        }
        d.clickable(r);
        i += 1;
    }

    // 标题 + 搜索框。
    let title_w = layout
        .inner_w
        .saturating_sub(SEARCH_W.saturating_add(12));
    d.text(
        rect(layout.title.origin.x.0, layout.title.origin.y.0, title_w, HEADER_H),
        store.section().title(),
        pal.tx,
        1,
        true,
        TextAlign::Left,
    );
    let sr = layout.search;
    d.fill_round(sr, 7, pal.bg2);
    d.stroke_round(
        sr,
        7,
        1,
        if store.search_focus() {
            pal.accent
        } else {
            pal.line
        },
    );
    let inner_text = rect(
        sr.origin.x.0.saturating_add(10),
        sr.origin.y.0.saturating_add(4),
        sr.w.0.saturating_sub(20),
        sr.h.0.saturating_sub(8),
    );
    let q = store.query();
    if q.is_empty() {
        d.text(inner_text, "搜索应用", pal.tx3, 1, false, TextAlign::Left);
    } else {
        d.text(inner_text, q, pal.tx, 1, false, TextAlign::Left);
    }
    if store.search_focus() {
        let tw = if q.is_empty() {
            0
        } else {
            d.text_width(q, 1, false)
        };
        let cx = inner_text.origin.x.0.saturating_add(tw).saturating_add(1);
        if cx.saturating_add(2) <= inner_text.origin.x.0.saturating_add(inner_text.w.0) {
            d.fill(
                rect(cx, inner_text.origin.y.0.saturating_add(1), 1, 16),
                pal.tx,
            );
        }
    }
    d.clickable(sr);

    // 分类筛选。
    let mut c = 0usize;
    while c < STORE_CATEGORIES {
        let r = layout.chips[c];
        let selected = store.category() == c as i32;
        let hov = hover == Some(Hit::Category(c as u8));
        if selected {
            d.fill_round(r, 7, pal.accent_soft);
        } else if hov {
            d.fill_round(r, 7, pal.bg3);
        }
        d.stroke_round(
            r,
            7,
            1,
            if selected { pal.accent } else { pal.line },
        );
        d.text(
            r,
            CATEGORIES[c],
            if selected { pal.accent_ink } else { pal.tx2 },
            1,
            false,
            TextAlign::Center,
        );
        d.clickable(r);
        c += 1;
    }
    if let Some(r) = layout.update_all {
        let hov = hover == Some(Hit::UpdateAll);
        d.fill_round(r, 7, if hov { pal.accent_dark } else { pal.accent });
        d.text(
            r,
            "全部更新",
            pal.on_accent,
            1,
            false,
            TextAlign::Center,
        );
        d.clickable(r);
    }

    // 滚动内容区：只在这里裁切到视口。
    d.set_clip(layout.viewport);
    if let Some(b) = layout.banner {
        d.fill_round_gradient(b, BANNER_RADIUS, BANNER_C0, BANNER_C1, BANNER_C2);
        d.text(
            rect(
                b.origin.x.0.saturating_add(16),
                b.origin.y.0.saturating_add(24),
                b.w.0.saturating_sub(32),
                20,
            ),
            "Aurora 0.9.3 现已发布",
            0xFFFF_FFFF,
            1,
            true,
            TextAlign::Left,
        );
        d.text(
            rect(
                b.origin.x.0.saturating_add(16),
                b.origin.y.0.saturating_add(46),
                b.w.0.saturating_sub(32),
                18,
            ),
            "修复多项问题，优化桌面流畅度",
            0xCCFF_FFFF,
            1,
            false,
            TextAlign::Left,
        );
    }

    let n = layout.visible;
    if n == 0 {
        if let Some(er) = layout.empty_rect(store) {
            let mut b = Buf::<160>::new();
            let q = store.query();
            if q.is_empty() {
                b.push_str("这里还没有内容");
            } else {
                b.push_str("没有找到与“");
                b.push_str(q);
                b.push_str("”相关的应用");
            }
            d.text(er, b.as_str(), pal.tx3, 1, false, TextAlign::Left);
        }
    } else {
        let mut slot = 0usize;
        while slot < n && slot < STORE_APP_COUNT {
            if let Some((idx, app)) = store.visible_at(slot) {
                if let Some(card) = layout.card_rect(store, slot) {
                    d.fill_round(card, CARD_RADIUS, pal.bg1);
                    d.stroke_round(card, CARD_RADIUS, 1, pal.line);
                    let tile = rect(
                        card.origin.x.0.saturating_add(12),
                        card.origin.y.0.saturating_add(13),
                        44,
                        44,
                    );
                    d.fill_round(tile, 11, pal.bg3);
                    d.icon(
                        rect(
                            tile.origin.x.0.saturating_add(11),
                            tile.origin.y.0.saturating_add(11),
                            21,
                            21,
                        ),
                        app.icon,
                        pal.accent_ink,
                    );
                    let tx = card.origin.x.0.saturating_add(68);
                    let tw = card
                        .origin
                        .x
                        .0
                        .saturating_add(card.w.0)
                        .saturating_sub(12 + CARD_BTN_W + 12)
                        .saturating_sub(tx);
                    let name_y = if app.state.busy() {
                        card.origin.y.0.saturating_add(21)
                    } else {
                        card.origin.y.0.saturating_add(17)
                    };
                    d.text(
                        rect(tx, name_y, tw, 18),
                        app.name,
                        pal.tx,
                        1,
                        true,
                        TextAlign::Left,
                    );
                    if app.state.busy() {
                        let bar = rect(tx, card.origin.y.0.saturating_add(42), tw, 4);
                        d.fill_round(bar, 2, pal.bg3);
                        let fw = ((tw as u32) * app.progress as u32 / 1000) as u16;
                        if app.progress > 0 && fw >= 2 {
                            d.fill_round(rect(tx, bar.origin.y.0, fw.min(tw), 4), 2, pal.accent);
                        }
                    } else {
                        d.text(
                            rect(tx, card.origin.y.0.saturating_add(36), tw, 16),
                            app.detail,
                            pal.tx3,
                            1,
                            false,
                            TextAlign::Left,
                        );
                    }
                    let btn = layout.action_rect(card);
                    let enabled = action_enabled(app);
                    let primary = matches!(
                        app.state,
                        AppState::NotInstalled | AppState::UpdateAvailable
                    );
                    let hov = enabled && hover == Some(Hit::Action(idx));
                    let bg = if primary {
                        if hov {
                            pal.accent_dark
                        } else {
                            pal.accent
                        }
                    } else if hov {
                        pal.btn_hover
                    } else {
                        pal.bg3
                    };
                    d.fill_round(btn, 7, bg);
                    d.text(
                        btn,
                        action_label(app),
                        if primary { pal.on_accent } else { pal.tx2 },
                        1,
                        false,
                        TextAlign::Center,
                    );
                    if enabled {
                        d.clickable(btn);
                    }
                }
            }
            slot += 1;
        }
    }
    d.clear_clip();

    // 侧栏悬停气泡（自绘，位于按钮右侧 8px、垂直居中）。
    if let Some(Hit::Rail(ri)) = hover {
        let ri = ri as usize;
        if ri < 4 {
            let mut b = Buf::<40>::new();
            b.push_str(RAIL_LABELS[ri]);
            if ri == 3 && upd > 0 {
                b.push_str(" (");
                b.push_usize(upd);
                b.push_str(")");
            }
            let bw = d.text_width(b.as_str(), 1, false).saturating_add(24);
            let bx = layout
                .content
                .origin
                .x
                .0
                .saturating_add(layout.rail.w.0)
                .saturating_add(8)
                .min(
                    layout
                        .content
                        .origin
                        .x
                        .0
                        .saturating_add(layout.content.w.0)
                        .saturating_sub(bw),
                );
            let by = layout.rail_btns[ri]
                .origin
                .y
                .0
                .saturating_add((RAIL_BTN_SIZE.saturating_sub(28)) / 2);
            let bubble = rect(bx, by, bw, 28);
            d.fill_round(bubble, 8, pal.pop);
            d.stroke_round(bubble, 8, 1, pal.pop_edge);
            d.text(
                rect(
                    bubble.origin.x.0.saturating_add(12),
                    bubble.origin.y.0,
                    bubble.w.0.saturating_sub(24),
                    28,
                ),
                b.as_str(),
                pal.glass_ink,
                1,
                false,
                TextAlign::Left,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn content() -> Rect {
        // 与桌面 780x480 窗口标题栏以下正文一致（边框内 778x441，绝对 y=38）。
        rect(1, 38, 778, 441)
    }

    fn center(r: Rect) -> (u16, u16) {
        (
            r.origin.x.0 + r.w.0 / 2,
            r.origin.y.0 + r.h.0 / 2,
        )
    }

    #[test]
    fn layout_matches_host_ui_metrics() {
        let s = Store::new();
        let c = content();
        let l = Layout::new(&s, c);
        assert_eq!(l.rail.origin.x.0, c.origin.x.0);
        assert_eq!(l.rail.w.0, 64);
        assert_eq!(l.inner_x, c.origin.x.0 + 64 + 16);
        assert_eq!(l.title.origin.y.0, c.origin.y.0 + 16);
        assert_eq!(l.title.h.0, 30);
        assert_eq!(l.search.w.0, 200);
        assert_eq!(l.search.h.0, 30);
        assert_eq!(
            l.search.origin.x.0 + l.search.w.0,
            l.inner_x + l.inner_w
        );
        assert_eq!(l.chips[0].origin.y.0, c.origin.y.0 + 16 + 30 + 10);
        assert_eq!(l.chips[0].w.0, 52);
        assert_eq!(l.chips[1].origin.x.0, l.chips[0].origin.x.0 + 52 + 6);
        assert_eq!(l.chips[4].origin.x.0, l.chips[0].origin.x.0 + 4 * 58);
        assert_eq!(l.viewport.origin.y.0, c.origin.y.0 + 16 + 30 + 10 + 26 + 10);
        assert_eq!(l.viewport.h.0, c.h.0 - 16 - 76 - 16);
        assert!(l.show_banner);
        let b = l.banner.unwrap();
        assert_eq!(b.w.0, l.inner_w);
        assert_eq!(b.h.0, 90);
        assert_eq!(b.origin.y.0, l.viewport.origin.y.0);
        // 10 个条目最多 5 行 → 可滚动。
        let mut all = s.clone();
        all.set_section(Section::All);
        let la = Layout::new(&all, c);
        assert_eq!(la.visible, 10);
        assert_eq!(la.total_h, 5 * 70 + 4 * 10, "全部分区不显示横幅");
        assert_eq!(la.max_scroll, la.total_h - la.viewport.h.0);
        let c0 = la.card_rect(&all, 0).unwrap();
        let c1 = la.card_rect(&all, 1).unwrap();
        assert_eq!(c0.origin.x.0, la.inner_x);
        assert_eq!(c1.origin.x.0, la.inner_x + c0.w.0 + 10);
        assert_eq!(c0.origin.y.0, la.viewport.origin.y.0);
        let c2 = la.card_rect(&all, 2).unwrap();
        assert_eq!(c2.origin.y.0, c0.origin.y.0 + 80);
    }

    #[test]
    fn click_rail_search_chip_and_action_buttons() {
        let mut s = Store::new();
        let c = content();
        let l = Layout::new(&s, c);

        // 点「全部应用」侧栏按钮
        let (x, y) = center(l.rail_btns[1]);
        assert!(s.click(c, x, y));
        assert_eq!(s.section(), Section::All);
        assert_eq!(s.visible_count(), 10);

        // 点分类「媒体」
        let l = Layout::new(&s, c);
        let (x, y) = center(l.chips[3]);
        assert!(s.click(c, x, y));
        assert_eq!(s.category(), 3);
        assert_eq!(s.visible_count(), 2);

        // 点搜索框聚焦，然后键盘输入
        let l = Layout::new(&s, c);
        let (x, y) = center(l.search);
        assert!(s.click(c, x, y));
        assert!(s.search_focus());
        assert!(s.key(b'y'));
        assert_eq!(s.query(), "y");
        assert_eq!(s.visible_count(), 0);

        // 点外部失焦
        assert!(s.click(c, c.origin.x.0 + 1, c.origin.y.0 + 1));
        assert!(!s.search_focus());

        // 清空搜索并回到推荐，点「音乐」卡片右侧安装按钮
        s.clear_query();
        s.set_section(Section::Featured);
        let l = Layout::new(&s, c);
        let slot = s.visible_slot_of(3).unwrap();
        let card = l.card_rect(&s, slot).unwrap();
        let btn = l.action_rect(card);
        // 点卡片左侧文字区不触发安装
        assert!(!s.click(c, card.origin.x.0 + 80, card.origin.y.0 + 35));
        assert_eq!(s.apps()[3].state, AppState::NotInstalled);
        let (x, y) = center(btn);
        assert!(s.click(c, x, y));
        assert_eq!(s.apps()[3].state, AppState::Installing);
        // 进行中再点无效；系统内置按钮也不可点
        assert!(!s.click(c, x, y));
        assert_eq!(s.apps()[3].state, AppState::Installing);
    }

    #[test]
    fn system_builtin_and_disabled_buttons_are_not_hover_targets() {
        let mut s = Store::new();
        let c = content();
        s.set_section(Section::Installed);
        let l = Layout::new(&s, c);
        // 终端：系统内置，不可卸载
        let slot = s.visible_slot_of(0).unwrap();
        let card = l.card_rect(&s, slot).unwrap();
        let btn = l.action_rect(card);
        let (x, y) = center(btn);
        assert_eq!(l.hit_test(&s, x, y), None);
        assert!(!s.click(c, x, y));
        assert_eq!(s.apps()[0].state, AppState::Installed);
        // 浏览器：有更新，可点
        let slot = s.visible_slot_of(1).unwrap();
        let card = l.card_rect(&s, slot).unwrap();
        let btn = l.action_rect(card);
        let (x, y) = center(btn);
        assert_eq!(l.hit_test(&s, x, y), Some(Hit::Action(1)));
    }

    #[test]
    fn wheel_scrolls_and_clamps_to_content() {
        let mut s = Store::new();
        let c = rect(1, 38, 778, 360);
        s.set_section(Section::All);
        let l = Layout::new(&s, c);
        assert!(l.max_scroll > 0);
        assert!(s.wheel(c, 1));
        assert_eq!(s.scroll(), 60);
        // 一次滚轮事件只走一格（±60px），大 delta 也归一为 signum；
        // 连续滚动到边界后夹紧。
        assert!(s.wheel(c, 100));
        assert_eq!(s.scroll(), 120);
        assert!(s.wheel(c, 1));
        assert_eq!(s.scroll(), l.max_scroll);
        assert!(!s.wheel(c, 1));
        assert!(s.wheel(c, -1));
        assert_eq!(s.scroll(), l.max_scroll - 60);
        assert!(s.scroll_by_pixels(c, 10000));
        assert_eq!(s.scroll(), l.max_scroll);
        // 滚到底后点下半区卡片仍命中（使用有效滚动偏移）
        let l2 = Layout::new(&s, c);
        let last = s.visible_count() - 1;
        let card = l2.card_rect(&s, last).unwrap();
        assert!(card.origin.y.0 + card.h.0 <= l2.viewport.origin.y.0 + l2.viewport.h.0);
        let btn = l2.action_rect(card);
        let (x, y) = center(btn);
        assert!(contains(l2.viewport, x, y), "最后一张卡按钮应落在视口内");
        assert_eq!(l2.hit_test(&s, x, y), Some(Hit::Action(last)));
    }

    #[test]
    fn updates_section_has_update_all_button() {
        let mut s = Store::new();
        let c = content();
        s.set_section(Section::Updates);
        let l = Layout::new(&s, c);
        let r = l.update_all.expect("更新分区有全部更新按钮");
        assert_eq!(r.w.0, 78);
        assert_eq!(r.h.0, 26);
        assert_eq!(r.origin.x.0 + r.w.0, l.inner_x + l.inner_w);
        let (x, y) = center(r);
        assert_eq!(l.hit_test(&s, x, y), Some(Hit::UpdateAll));
        assert!(s.click(c, x, y));
        assert_eq!(s.apps()[1].state, AppState::Updating);
        assert_eq!(s.apps()[5].state, AppState::Installed);
        let l2 = Layout::new(&s, c);
        assert!(l2.update_all.is_some(), "更新中仍保留全部更新按钮");
        s.set_section(Section::Installed);
        let l3 = Layout::new(&s, c);
        assert!(l3.update_all.is_none());
    }

    struct Rec {
        texts: std::vec::Vec<(Rect, String, u32)>,
        clips: std::vec::Vec<Rect>,
        clears: usize,
        clickables: std::vec::Vec<Rect>,
        gradients: usize,
    }

    impl Rec {
        fn new() -> Self {
            Rec {
                texts: std::vec::Vec::new(),
                clips: std::vec::Vec::new(),
                clears: 0,
                clickables: std::vec::Vec::new(),
                gradients: 0,
            }
        }
        fn has_text(&self, s: &str) -> bool {
            self.texts.iter().any(|(_, t, _)| t == s)
        }
        fn text_color(&self, s: &str) -> Option<u32> {
            self.texts.iter().find(|(_, t, _)| t == s).map(|(_, _, c)| *c)
        }
    }

    impl StoreDraw for Rec {
        fn fill(&mut self, _r: Rect, _color: u32) {}
        fn fill_round(&mut self, _r: Rect, _radius: u16, _color: u32) {}
        fn stroke_round(&mut self, _r: Rect, _radius: u16, _thickness: u16, _color: u32) {}
        fn fill_round_gradient(&mut self, _r: Rect, _radius: u16, _c0: u32, _c1: u32, _c2: u32) {
            self.gradients += 1;
        }
        fn text(&mut self, r: Rect, s: &str, color: u32, _scale: u16, _bold: bool, _align: TextAlign) {
            self.texts.push((r, s.to_string(), color));
        }
        fn text_width(&self, s: &str, _scale: u16, _bold: bool) -> u16 {
            s.chars().count() as u16 * 16
        }
        fn icon(&mut self, _r: Rect, _icon: StoreIcon, _color: u32) {}
        fn set_clip(&mut self, clip: Rect) {
            self.clips.push(clip);
        }
        fn clear_clip(&mut self) {
            self.clears += 1;
        }
        fn clickable(&mut self, r: Rect) {
            self.clickables.push(r);
        }
    }

    fn palette() -> Palette {
        Palette {
            bg1: 0xFF00_0001,
            bg2: 0xFF00_0002,
            bg3: 0xFF00_0003,
            line: 0xFF00_0004,
            tx: 0xFF00_0005,
            tx2: 0xFF00_0006,
            tx3: 0xFF00_0007,
            accent: 0xFF3D_5AFE,
            accent_dark: 0xFF2F_49D8,
            accent_soft: 0x293D_5AFE,
            accent_ink: 0xFF91_AAFF,
            on_accent: 0xFFFF_FFFF,
            warn: 0xFFF5_A524,
            pop: 0xFF0B_1220,
            pop_edge: 0xFF3D_5AFE,
            glass_ink: 0xFFFF_FFFF,
            btn_hover: 0xFF2C_3547,
        }
    }

    #[test]
    fn paint_featured_has_banner_clip_and_install_buttons() {
        let s = Store::new();
        let c = content();
        let mut rec = Rec::new();
        let pal = palette();
        paint(&mut rec, &s, c, (0, 0), &pal);
        assert_eq!(rec.gradients, 1, "推荐分区默认画发布横幅");
        assert_eq!(rec.clips, std::vec![Layout::new(&s, c).viewport]);
        assert_eq!(rec.clears, 1);
        assert!(rec.has_text("推荐"));
        assert!(rec.has_text("Aurora 0.9.3 现已发布"));
        assert!(rec.has_text("修复多项问题，优化桌面流畅度"));
        assert!(rec.has_text("搜索应用"));
        for cat in CATEGORIES {
            assert!(rec.has_text(cat), "缺少分类 {cat}");
        }
        assert!(rec.has_text("音乐"));
        assert!(rec.has_text("图片"));
        assert!(rec.has_text("代码编辑器"));
        assert!(rec.has_text("调试器"));
        assert_eq!(
            rec.texts.iter().filter(|(_, t, _)| t == "安装").count(),
            4,
            "推荐分区四款未安装软件都应显示安装按钮"
        );
        // 搜索框、四个侧栏按钮、5 个分类和 4 个卡片按钮都可点
        assert_eq!(rec.clickables.len(), 1 + 4 + 5 + 4);
        // 角标文字「1」为警示色底上的深色字
        assert_eq!(rec.text_color("1"), Some(RAIL_BADGE_INK));
        // 推荐页无动态列表文字应落在视口外
        assert_eq!(rec.gradients, 1);
    }

    #[test]
    fn paint_installed_and_updates_and_uninstall_labels() {
        let mut s = Store::new();
        let c = content();
        let pal = palette();

        s.set_section(Section::Installed);
        let mut rec = Rec::new();
        paint(&mut rec, &s, c, (0, 0), &pal);
        assert_eq!(rec.gradients, 0, "已安装分区不画横幅");
        assert_eq!(
            rec.texts.iter().filter(|(_, t, _)| t == "系统内置").count(),
            4,
            "终端/文本编辑/相机/磁盘工具显示系统内置"
        );
        assert_eq!(rec.texts.iter().filter(|(_, t, _)| t == "更新").count(), 1);
        assert!(rec.has_text("安全中心"));
        assert!(rec.has_text("社区软件 · 1.0.0"));
        assert_eq!(
            rec.texts.iter().filter(|(_, t, _)| t == "卸载").count(),
            1,
            "安全中心作为社区软件在已安装区显示卸载"
        );

        s.set_section(Section::Updates);
        let mut rec = Rec::new();
        paint(&mut rec, &s, c, (0, 0), &pal);
        assert!(rec.has_text("全部更新"));
        assert!(rec.has_text("浏览器"));
        assert!(!rec.has_text("安全中心"), "安全中心不再有可更新版本");

        // 安装音乐后「已安装」出现第二个卸载按钮
        s.set_section(Section::All);
        assert!(s.act(3));
        while s.apps()[3].state != AppState::Installed {
            s.tick();
        }
        s.set_section(Section::Installed);
        let mut rec = Rec::new();
        paint(&mut rec, &s, c, (0, 0), &pal);
        assert_eq!(rec.texts.iter().filter(|(_, t, _)| t == "卸载").count(), 2);
        assert!(rec.has_text("社区软件 · 2.1.0"));
    }

    #[test]
    fn paint_busy_shows_progress_state_and_not_clickable() {
        let mut s = Store::new();
        let c = content();
        let pal = palette();
        s.set_section(Section::Featured);
        assert!(s.act(3));
        s.tick();
        let mut rec = Rec::new();
        paint(&mut rec, &s, c, (0, 0), &pal);
        assert!(rec.has_text("安装中"));
        assert_eq!(rec.texts.iter().filter(|(_, t, _)| t == "安装").count(), 3);
        // 4 个卡片按钮里只有 3 个可点（进行中的音乐禁用）
        let l = Layout::new(&s, c);
        let clickable_card_btns = rec
            .clickables
            .iter()
            .filter(|&&r| l.visible > 0 && r.h.0 == CARD_BTN_H)
            .count();
        assert_eq!(clickable_card_btns, 3);
        // 完成后恢复可卸载
        while s.apps()[3].state != AppState::Installed {
            s.tick();
        }
        s.set_section(Section::Installed);
        let mut rec = Rec::new();
        paint(&mut rec, &s, c, (0, 0), &pal);
        assert!(rec.has_text("卸载"));
    }

    #[test]
    fn paint_empty_state_and_rail_tooltip() {
        let mut s = Store::new();
        let c = content();
        let pal = palette();
        s.set_query("不存在的应用");
        let mut rec = Rec::new();
        paint(&mut rec, &s, c, (0, 0), &pal);
        assert!(rec.has_text("没有找到与“不存在的应用”相关的应用"));
        // 悬停在侧栏「更新」按钮：画气泡
        let l = Layout::new(&s, c);
        let (x, y) = center(l.rail_btns[3]);
        let mut rec = Rec::new();
        paint(&mut rec, &s, c, (x, y), &pal);
        assert!(rec.has_text("更新 (1)"));
        s.clear_query();
        // 搜索框聚焦且为空时显示占位 + 光标
        s.focus_search();
        let mut rec = Rec::new();
        paint(&mut rec, &s, c, (0, 0), &pal);
        assert!(rec.has_text("搜索应用"));
    }

    #[test]
    fn paint_uses_accent_soft_and_badge_busy_states() {
        let mut s = Store::new();
        let c = content();
        let pal = palette();
        s.set_section(Section::Updates);
        assert!(s.act(1));
        let mut rec = Rec::new();
        paint(&mut rec, &s, c, (0, 0), &pal);
        // 选中项分类「全部」文字用 accent_ink；更新中条目按钮显示「更新中」
        assert_eq!(rec.text_color("全部"), Some(pal.accent_ink));
        assert_eq!(rec.texts.iter().filter(|(_, t, _)| t == "更新中").count(), 1);
        assert_eq!(STORE_CATEGORIES, 5);
    }
}