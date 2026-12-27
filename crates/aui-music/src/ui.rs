//! RustMusic 风格界面布局、绘制与交互命中（`aui-music`）。
//!
//! 布局分三块：顶部 ORIGIN 全局导航条（返回/搜索/9 个功能标签/品牌/头像/设置）、
//! 主区域（首页/专辑/艺人/流派/文件夹/歌单/收藏/最近/队列/搜索/音频设置）与底部播放栏（无侧栏）。
//! 所有坐标都从内容矩形 `content` 推导，适配 800×600 起的窗口尺寸。

use aui_core::{Point, Px, Rect};

use crate::{
    fmt_time, fmt_u16, mix_rgb, Album, Cover, IdList, LyricLine, Music, Nav, Page, Playlist, Track,
    ALBUM_COUNT, ARTIST_COUNT, DAC_NAMES, DAC_SPECS, DAC_SUBS, FOLDER_COUNT, FOLDER_NAMES, FOLDER_PATHS,
    GENRE_COUNT, MIX_COUNT, PLAYLIST_COUNT, QUALITY_NAMES, TRACK_COUNT, TRACKS,
};

// ---------------------------------------------------------------------------
// 配色、图标与绘制后端抽象
// ---------------------------------------------------------------------------

/// ORIGIN 深色配色（#1F1F1F 底 + #8482F8 紫强调；2026-12-27 首页改版）。
pub struct Palette;

impl Palette {
    pub const TOP: u32 = 0xFF_1F_1F_1F;
    pub const SIDEBAR: u32 = 0xFF_1A_1A_1B;
    pub const MAIN: u32 = 0xFF_1F_1F_1F;
    pub const PLAYER: u32 = 0xFF_1A_1A_1B;
    pub const CARD: u32 = 0xFF_2A_2A_2C;
    pub const CARD2: u32 = 0xFF_32_32_35;
    pub const HOVER: u32 = 0xFF_2E_2E_31;
    pub const ROW_CURRENT: u32 = 0xFF_2B_2A_4E;
    pub const CHIP: u32 = 0xFF_2A_2A_2D;
    pub const CHIP_ACTIVE: u32 = 0xFF_35_33_66;
    pub const BORDER: u32 = 0xFF_3A_3A_3D;
    pub const TEXT: u32 = 0xFF_F5_F5_F7;
    pub const TEXT2: u32 = 0xFF_C7_C7_CC;
    pub const TEXT3: u32 = 0xFF_8E_8E_93;
    pub const ACCENT: u32 = 0xFF_84_82_F8;
    pub const ACCENT_SOFT: u32 = 0xFF_2C_2B_57;
    pub const ACCENT_DIM: u32 = 0xFF_4A_48_7F;
    pub const DARK: u32 = 0xFF_14_14_16;
    pub const OVERLAY: u32 = 0xD8_10_10_12;
    /// ORIGIN 首页顶部胶囊标签组底色与工具条分隔线。
    pub const TAB_BG: u32 = 0xFF_38_38_3A;
    pub const DIVIDER: u32 = 0xFF_3F_3F_42;
    /// 最小化迷你播放器卡片与桌面歌词悬浮条（不透明深色底，保证局部脏区重绘幂等）。
    pub const MINI_BG: u32 = 0xFF_1B_1B_1F;
    pub const MINI_BORDER: u32 = 0xFF_36_36_3B;
    pub const DESKTOP_LYRICS_BG: u32 = 0xFF_15_15_18;
    pub const DESKTOP_LYRICS_BORDER: u32 = 0xFF_45_43_8A;
    /// 整页歌词（Now Playing）：深青黑底 + 青色光晕封面 + 灰白歌词。
    pub const NOW_BG_TOP: u32 = 0xFF_0D_19_1B;
    pub const NOW_BG_BOTTOM: u32 = 0xFF_10_14_17;
    pub const NOW_TITLE: u32 = 0xFF_A9_E8_E4;
    pub const NOW_GLOW: u32 = 0xFF_2F_9E_9A;
    pub const NOW_PILL_BG: u32 = 0xFF_16_37_3B;
    pub const NOW_PILL_TEXT: u32 = 0xFF_7F_E3_DC;
    pub const NOW_WAVE: u32 = 0xFF_63_E2_DA;
    pub const NOW_WAVE_HOT: u32 = 0xFF_8C_F3_EC;
    pub const NOW_WAVE_DIM: u32 = 0xFF_2B_6A_6B;
    pub const NOW_LYRIC: u32 = 0xFF_8B_97_99;
    pub const NOW_LYRIC_ACTIVE: u32 = 0xFF_F5_F7_F7;
    /// 整页歌词右上角折叠（收起歌词页）按钮。
    pub const NOW_BTN_BG: u32 = 0xFF_16_33_36;
    pub const NOW_BTN_HOVER: u32 = 0xFF_22_4B_4E;
}

/// 最小化迷你播放器卡片尺寸（参考 360×180 深色圆角卡片）。
pub const MINI_PLAYER_W: u16 = 360;
pub const MINI_PLAYER_H: u16 = 180;
/// 桌面歌词悬浮条尺寸。
pub const DESKTOP_LYRICS_W: u16 = 680;
pub const DESKTOP_LYRICS_H: u16 = 86;

/// 文本对齐。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

/// 音乐播放器自绘图标集合。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MusicIcon {
    Search,
    Back,
    Gear,
    Music,
    Home,
    Tracks,
    Albums,
    Artists,
    Genres,
    Folder,
    Library,
    Heart,
    HeartFilled,
    Play,
    Pause,
    Prev,
    Next,
    Shuffle,
    Repeat,
    RepeatOne,
    Lyrics,
    Queue,
    Volume,
    Plus,
    Check,
    Close,
    Sparkle,
    Clock,
    Device,
    /// ORIGIN 首页工具条：四宫格视图、列表视图、筛选漏斗、前进箭头。
    Grid,
    List,
    Funnel,
    Forward,
    /// 播放栏/迷你卡片：桌面歌词开关、恢复/画中画。
    DesktopLyrics,
    MiniPlayer,
}

/// 音乐播放器绘制后端抽象（桌面像素后端与测试记录器都实现它）。
pub trait MusicDraw {
    fn fill(&mut self, r: Rect, color: u32);
    fn fill_round(&mut self, r: Rect, radius: u16, color: u32);
    fn stroke_round(&mut self, r: Rect, radius: u16, thickness: u16, color: u32);
    fn circle(&mut self, cx: i32, cy: i32, r: i32, color: u32);
    fn ring(&mut self, cx: i32, cy: i32, r: i32, thickness: i32, color: u32);
    fn triangle(&mut self, ax: i32, ay: i32, bx: i32, by: i32, cx: i32, cy: i32, color: u32);
    fn line(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, thickness: i32, color: u32);
    fn text(&mut self, r: Rect, s: &str, color: u32, scale: u16, bold: bool, align: TextAlign);
    fn text_width(&self, s: &str, scale: u16, bold: bool) -> u16;
    fn icon(&mut self, r: Rect, icon: MusicIcon, color: u32);
    fn set_clip(&mut self, clip: Rect);
    fn set_clip_round(&mut self, clip: Rect, radius: u16);
    fn clear_clip(&mut self);
    fn clickable(&mut self, r: Rect);
    /// 外层滚动裁剪区：与当前圆角裁剪叠加，不覆盖自身裁剪。
    fn set_scissor(&mut self, _scissor: Rect) {}
    fn clear_scissor(&mut self) {}
}

/// 播放栏命中。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayerHit {
    PlayPause,
    Next,
    Prev,
    Shuffle,
    Repeat,
    Like,
    Lyrics,
    Queue,
    /// 桌面歌词悬浮条开关。
    DesktopLyrics,
    Seek,
    Volume,
    Output,
    /// 播放栏左侧歌曲封面图标：点击进入歌词界面。
    Cover,
}

/// 界面命中项。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Top(PlayerHit),
    Back,
    Search,
    SettingsGear,
    Profile,
    Nav(Nav),
    Quick(u8),
    Track(u8),
    LikeTrack(u8),
    AlbumCard(u8),
    ArtistCard(u8),
    GenreCard(u8),
    FolderCard(u8),
    PlaylistCard(u8),
    PlayAll,
    ShuffleAll,
    QueueRow(u8),
    UpNext(u8),
    RecentTrack(u8),
    MixCard(u8),
    HeroPlay,
    HeroShuffle,
    HeroLike,
    HeroSeek,
    HiresFilter,
    Device(u8),
    Exclusive,
    DsdDop,
    Quality(u8),
    DacTest,
    /// ORIGIN 首页：顶部 7 个胶囊标签、品牌标识、Favorites、视图切换与专辑卡。
    HomeTab(u8),
    HomeLogo,
    HomeFav,
    HomeGrid,
    HomeList,
    /// 整页歌词左侧波形条：点击按位置跳转进度。
    LyricsWave,
    /// 整页歌词右上角折叠按钮：点击关闭歌词页回到原页面。
    LyricsCollapse,
}

// ---------------------------------------------------------------------------
// 字符串构建与几何助手
// ---------------------------------------------------------------------------

/// 固定容量字符串缓冲（no_std / 无堆）。
#[derive(Clone, Copy)]
pub(crate) struct Txt {
    b: [u8; 96],
    n: usize,
}

impl Txt {
    pub(crate) fn new() -> Txt {
        Txt { b: [0; 96], n: 0 }
    }

    pub(crate) fn push(mut self, s: &str) -> Txt {
        for &c in s.as_bytes() {
            if self.n < self.b.len() {
                self.b[self.n] = c;
                self.n += 1;
            }
        }
        self
    }

    pub(crate) fn as_str(&self) -> &str {
        core::str::from_utf8(&self.b[..self.n]).unwrap_or("")
    }
}

pub(crate) const PLAYER_H: u16 = 72;
pub(crate) const MAIN_PAD: u16 = 16;
pub(crate) const ROW_H: u16 = 30;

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
    r.origin.x.0.saturating_add(r.w.0)
}

pub(crate) fn rbottom(r: Rect) -> u16 {
    r.origin.y.0.saturating_add(r.h.0)
}

pub(crate) const fn contains(r: Rect, x: u16, y: u16) -> bool {
    let rx = r.origin.x.0;
    let ry = r.origin.y.0;
    x >= rx && y >= ry && x < rx.saturating_add(r.w.0) && y < ry.saturating_add(r.h.0)
}

/// 把可能为负的顶部坐标折算成可绘制的 `Rect`（保留底边位置，超出部分由 clip 裁掉）。
pub(crate) fn shifted_rect(x: u16, y: i32, w: u16, h: u16) -> Option<Rect> {
    if w == 0 || h == 0 {
        return None;
    }
    let bottom = y + i32::from(h);
    if bottom <= 0 || y > 65_000 {
        return None;
    }
    if y >= 0 {
        Some(rect(x, y as u16, w, h))
    } else {
        Some(rect(x, 0, w, bottom.min(i32::from(h)) as u16))
    }
}

pub(crate) fn fit<'a>(d: &dyn MusicDraw, s: &'a str, max_w: u16, scale: u16, bold: bool) -> &'a str {
    if max_w == 0 || s.is_empty() {
        return "";
    }
    if d.text_width(s, scale, bold) <= max_w {
        return s;
    }
    let mut end = 0usize;
    for (i, ch) in s.char_indices() {
        let next = i + ch.len_utf8();
        if d.text_width(&s[..next], scale, bold) > max_w {
            break;
        }
        end = next;
    }
    s[..end].trim_end()
}

fn t_left(d: &mut dyn MusicDraw, x: u16, y: u16, w: u16, h: u16, s: &str, color: u32, scale: u16, bold: bool) {
    if s.is_empty() || w == 0 {
        return;
    }
    let t = fit(d, s, w, scale, bold);
    if !t.is_empty() {
        d.text(rect(x, y, w, h), t, color, scale, bold, TextAlign::Left);
    }
}

fn t_center(d: &mut dyn MusicDraw, x: u16, y: u16, w: u16, h: u16, s: &str, color: u32, scale: u16, bold: bool) {
    if s.is_empty() || w == 0 {
        return;
    }
    let t = fit(d, s, w, scale, bold);
    if !t.is_empty() {
        d.text(rect(x, y, w, h), t, color, scale, bold, TextAlign::Center);
    }
}

fn t_right(d: &mut dyn MusicDraw, x: u16, y: u16, w: u16, h: u16, s: &str, color: u32, scale: u16, bold: bool) {
    if s.is_empty() || w == 0 {
        return;
    }
    let t = fit(d, s, w, scale, bold);
    if !t.is_empty() {
        d.text(rect(x, y, w, h), t, color, scale, bold, TextAlign::Right);
    }
}

// ---------------------------------------------------------------------------
// 框架布局
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
pub(crate) struct Frame {
    pub c: Rect,
    pub main: Rect,
    pub body: Rect,
    pub player: Rect,
}

/// ORIGIN 顶部导航占用的高度（全宽单行 / 紧凑双行）。
pub(crate) fn origin_header_h(c: Rect) -> u16 {
    if c.w.0 >= 1180 { 60 } else { 82 }
}

/// 全宽框架（无侧栏）：顶部 ORIGIN 导航条 + 主区 + 底部播放栏。
pub(crate) fn frame_home(c: Rect) -> Frame {
    let player_h = PLAYER_H.min(c.h.0);
    let player_y = c.origin.y.0.saturating_add(c.h.0).saturating_sub(player_h);
    let player = rect(c.origin.x.0, player_y, c.w.0, player_h);
    let hdr = origin_header_h(c).min(player_y.saturating_sub(c.origin.y.0));
    let main_y = c.origin.y.0.saturating_add(hdr);
    let main_h = player_y.saturating_sub(main_y);
    let main = rect(c.origin.x.0, main_y, c.w.0, main_h);
    let body = rect(
        main.origin.x.0,
        main.origin.y.0.saturating_add(8),
        main.w.0,
        main.h.0.saturating_sub(14),
    );
    Frame {
        c,
        main,
        body,
        player,
    }
}

pub(crate) fn header_rect(f: &Frame) -> Rect {
    rect(
        f.main.origin.x.0 + MAIN_PAD,
        f.main.origin.y.0 + 10,
        f.main.w.0.saturating_sub(MAIN_PAD * 2),
        40,
    )
}

pub(crate) fn header_play_btn(f: &Frame) -> Rect {
    let h = header_rect(f);
    rect(rright(h).saturating_sub(100), h.origin.y.0 + 5, 100, 30)
}

pub(crate) fn header_shuffle_btn(f: &Frame) -> Rect {
    let h = header_rect(f);
    rect(rright(h).saturating_sub(200), h.origin.y.0 + 5, 92, 30)
}

pub(crate) fn view_rect(f: &Frame, page: Page) -> Rect {
    let mx = f.main.origin.x.0;
    let my = f.main.origin.y.0;
    let mw = f.main.w.0;
    let mh = f.main.h.0;
    match page {
        Page::Home | Page::Settings => rect(mx, my + 4, mw, mh.saturating_sub(8)),
        Page::AlbumDetail(_) => rect(mx, my + 164, mw, mh.saturating_sub(170)),
        Page::ArtistDetail(_) => rect(mx, my + 126, mw, mh.saturating_sub(132)),
        Page::PlaylistDetail(_) => rect(mx, my + 100, mw, mh.saturating_sub(106)),
        Page::Search => rect(mx, my + 66, mw, mh.saturating_sub(72)),
        Page::Tracks
        | Page::Liked
        | Page::Recent
        | Page::Queue
        | Page::GenreDetail(_)
        | Page::FolderDetail(_)
        | Page::Albums
        | Page::Artists
        | Page::Genres
        | Page::Folders
        | Page::Playlists => rect(mx, my + 84, mw, mh.saturating_sub(90)),
    }
}

// ---- 播放栏几何 ----

#[derive(Clone, Copy)]
pub(crate) struct PlayerL {
    pub cover: Rect,
    pub title: Rect,
    pub artist: Rect,
    pub shuffle: Rect,
    pub prev: Rect,
    pub play: Rect,
    pub next: Rect,
    pub repeat: Rect,
    pub elapsed: Rect,
    pub seek: Rect,
    pub duration: Rect,
    pub like: Rect,
    pub lyrics: Rect,
    pub queue: Rect,
    pub dlyrics: Rect,
    pub vol_icon: Rect,
    pub vol_bar: Rect,
}

pub(crate) fn player_layout(f: &Frame) -> PlayerL {
    let p = f.player;
    let px = p.origin.x.0;
    let py = p.origin.y.0;
    let pw = p.w.0;
    // 左侧封面 + 曲名/艺人作为一组在 72px 播放栏内垂直居中（原先贴顶对齐，
    // 去掉底条后下方留白明显多于上方）；右侧控件与中间进度条保持原几何。
    let cover = rect(px + 12, py + (PLAYER_H - 44) / 2, 44, 44);
    let left_w = ((u32::from(pw) * 23 / 100) as u16).clamp(150, 240);
    let lx = px + 64;
    let lw = left_w.saturating_sub(72);
    let title = rect(lx, py + 19, lw, 18);
    let artist = rect(lx, py + 38, lw, 14);
    let right_w: u16 = if pw >= 1000 { 260 } else { 240 };
    let right_x = rright(p).saturating_sub(right_w + 10);
    let avail = pw.saturating_sub(left_w + right_w + 24);
    let cw = avail.min(420);
    let cx = px
        .saturating_add(left_w)
        .saturating_add(12)
        .saturating_add(avail.saturating_sub(cw) / 2);
    let play = rect(cx + cw / 2 - 17, py + 6, 34, 34);
    let prev = rect(play.origin.x.0.saturating_sub(40), py + 9, 28, 28);
    let next = rect(rright(play).saturating_add(12), py + 9, 28, 28);
    let shuffle = rect(prev.origin.x.0.saturating_sub(38), py + 9, 28, 28);
    let repeat = rect(rright(next).saturating_add(12), py + 9, 28, 28);
    let elapsed = rect(cx, py + 46, 34, 16);
    let duration = rect(cx + cw.saturating_sub(34), py + 46, 34, 16);
    let seek = rect(cx + 38, py + 42, cw.saturating_sub(76), 24);
    let like = rect(right_x, py + 8, 24, 24);
    let lyrics = rect(right_x + 28, py + 8, 24, 24);
    let queue = rect(right_x + 56, py + 8, 24, 24);
    let dlyrics = rect(right_x + 84, py + 8, 24, 24);
    let vol_icon = rect(right_x + 116, py + 9, 22, 22);
    let vol_bar = rect(right_x + 142, py + 13, right_w.saturating_sub(142), 16);
    PlayerL {
        cover,
        title,
        artist,
        shuffle,
        prev,
        play,
        next,
        repeat,
        elapsed,
        seek,
        duration,
        like,
        lyrics,
        queue,
        dlyrics,
        vol_icon,
        vol_bar,
    }
}

pub(crate) fn seek_permille(l: &PlayerL, x: u16) -> u16 {
    if l.seek.w.0 == 0 {
        return 0;
    }
    let dx = x.saturating_sub(l.seek.origin.x.0);
    ((u64::from(dx) * 1000) / u64::from(l.seek.w.0)).min(1000) as u16
}

pub(crate) fn volume_at(l: &PlayerL, x: u16) -> u8 {
    if l.vol_bar.w.0 == 0 {
        return 0;
    }
    let dx = x.saturating_sub(l.vol_bar.origin.x.0).min(l.vol_bar.w.0);
    ((u32::from(dx) * 100) / u32::from(l.vol_bar.w.0)) as u8
}

// ---- ORIGIN 顶部导航与首页几何（全宽：搜索 / 胶囊标签 / 品牌 / 工具条 / 5 列专辑网格） ----

/// 顶部全局导航标签（与各页实际功能一一对应；侧栏所有入口都在这里）。
pub(crate) const NAV_TABS: [&str; 9] = [
    "首页",
    "曲目",
    "专辑",
    "艺人",
    "流派",
    "文件夹",
    "歌单",
    "收藏",
    "最近",
];
pub(crate) const NAV_TAB_COUNT: usize = NAV_TABS.len();
const NAV_TAB_W_FULL: [u16; 9] = [54, 54, 54, 54, 54, 68, 54, 54, 54];
const NAV_TAB_W_COMPACT: [u16; 9] = [50, 50, 50, 50, 50, 64, 50, 50, 50];
pub(crate) const HOME_COLS: usize = 5;
const HOME_PAD: u16 = 20;
const HOME_HEADER_H: u16 = 60;
const HOME_HEADER_H_COMPACT: u16 = 82;

/// 当前页面高亮的顶部标签下标；非导航页（设置/搜索）不高亮。
pub(crate) fn nav_active_tab(page: Page) -> Option<usize> {
    match page {
        Page::Home => Some(0),
        Page::Tracks | Page::Queue => Some(1),
        Page::Albums | Page::AlbumDetail(_) => Some(2),
        Page::Artists | Page::ArtistDetail(_) => Some(3),
        Page::Genres | Page::GenreDetail(_) => Some(4),
        Page::Folders | Page::FolderDetail(_) => Some(5),
        Page::Playlists | Page::PlaylistDetail(_) => Some(6),
        Page::Liked => Some(7),
        Page::Recent => Some(8),
        _ => None,
    }
}

#[derive(Clone, Copy)]
#[allow(dead_code)]
pub(crate) struct HomeL {
    pub inner_x: u16,
    pub inner_w: u16,
    pub compact: bool,
    pub search: Rect,
    pub search_line: Rect,
    pub tab_group: Rect,
    pub tabs: [Rect; NAV_TAB_COUNT],
    pub logo: Rect,
    pub logo_mark: Rect,
    pub brand: Rect,
    pub profile: Rect,
    pub gear: Rect,
    pub toolbar_y: u16,
    pub back: Rect,
    pub fwd: Rect,
    pub fav: Rect,
    pub grid_btn: Rect,
    pub list_btn: Rect,
    pub artist_filter: Rect,
    pub add_filter: Rect,
    pub stats: Rect,
    pub view: Rect,
    pub gx0: u16,
    pub gy0: u16,
    pub cols: u16,
    pub cell_w: u16,
    pub art_h: u16,
    pub cell_h: u16,
    pub gap_x: u16,
    pub gap_y: u16,
    pub step_x: u16,
    pub step_y: u16,
}

pub(crate) fn home_layout(f: &Frame) -> HomeL {
    let c = f.c;
    let x = c.origin.x.0;
    let y = c.origin.y.0;
    let w = c.w.0;
    let full = w >= 1180;
    let pad = if full { 20 } else { 12 };
    let inner_x = x.saturating_add(pad);
    let inner_w = w.saturating_sub(pad * 2);

    // 第一行右侧：齿轮 / 用户头像 / ORIGIN 品牌。
    let gear = rect(x + w - pad - 26, y + 14, 26, 26);
    let profile = rect(gear.origin.x.0.saturating_sub(34), y + 14, 26, 26);
    let mark_sz: u16 = 22;
    let brand_w: u16 = if full { 58 } else { 0 };
    let logo_w = mark_sz + if full { 6 + brand_w } else { 0 };
    let logo_x = profile.origin.x.0.saturating_sub(12 + logo_w);
    let logo = rect(logo_x, y + 8, logo_w, 38);
    let logo_mark = rect(logo_x, y + 16, mark_sz, mark_sz);
    let brand = rect(logo_x + mark_sz + 6, y + 12, brand_w, 32);

    // 第一行左侧：搜索（图标 + 输入 + 底线；整框可悬停/聚焦）；紧凑模式标签另起一行。
    let search_w: u16 = if full { 232 } else { 104 };
    let search = rect(inner_x, y + 8, search_w, 40);
    let search_line = rect(inner_x + 10, y + 42, search_w.saturating_sub(20), 2);

    let widths: &[u16; NAV_TAB_COUNT] = if full { &NAV_TAB_W_FULL } else { &NAV_TAB_W_COMPACT };
    let mut total = 0u16;
    let mut i = 0usize;
    while i < NAV_TAB_COUNT {
        total = total.saturating_add(widths[i]);
        i += 1;
    }
    let (gx, tab_y, group_h) = if full {
        let left = rright(search) + 8;
        let right = profile.origin.x.0.saturating_sub(8);
        let avail = right.saturating_sub(left);
        (left + avail.saturating_sub(total) / 2, y + 10, 38u16)
    } else {
        (inner_x + inner_w.saturating_sub(total) / 2, y + 44, 34u16)
    };
    let tab_group = rect(gx, tab_y, total, group_h);
    let mut tabs = [rect(0, 0, 0, 0); NAV_TAB_COUNT];
    let mut tx = gx;
    i = 0;
    while i < NAV_TAB_COUNT {
        tabs[i] = rect(tx + 2, tab_y + 2, widths[i].saturating_sub(4), group_h - 4);
        tx = tx.saturating_add(widths[i]);
        i += 1;
    }

    // 第二行工具条：前进/后退 | Favorites | 网格/列表 | Album Artist | Add filter | 右对齐统计。
    let ty = y + if full { HOME_HEADER_H } else { HOME_HEADER_H_COMPACT };
    let by = ty + 8;
    let back = rect(inner_x + 2, by, 24, 28);
    let fwd = rect(back.origin.x.0 + 28, by, 24, 28);
    let sep1 = rright(fwd) + 12;
    let fav = rect(sep1 + 14, by, 118, 28);
    let sep2 = rright(fav) + 12;
    let grid_btn = rect(sep2 + 10, by, 28, 28);
    let list_btn = rect(rright(grid_btn) + 4, by, 28, 28);
    let sep3 = rright(list_btn) + 12;
    let artist_filter;
    let add_filter;
    let stats;
    if full {
        artist_filter = rect(sep3 + 10, ty + 4, 112, 36);
        let sep4 = rright(artist_filter) + 8;
        add_filter = rect(sep4 + 10, by, 122, 28);
        stats = rect(inner_x + inner_w.saturating_sub(280), ty, 280, 44);
    } else {
        artist_filter = rect(0, 0, 0, 0);
        add_filter = rect(0, 0, 0, 0);
        let sw = 220u16.min(inner_w.saturating_sub(280));
        stats = rect(inner_x + inner_w.saturating_sub(sw), ty, sw, 44);
    }

    // 内容区：5 列等宽方形封面网格，列距/行距按窗口宽度收缩。
    let area_y = ty + 44;
    let bottom = f.player.origin.y.0.saturating_sub(4);
    let view = rect(x, area_y, w, bottom.saturating_sub(area_y));
    let gap_x: u16 = if full { 28 } else { 12 };
    let cols = HOME_COLS as u16;
    let grid_w = view.w.0.saturating_sub(HOME_PAD * 2);
    let cell_w = grid_w.saturating_sub(gap_x * (cols - 1)) / cols;
    let step_x = cell_w + gap_x;
    let art_h = cell_w;
    let cell_h = art_h + 58;
    let gap_y: u16 = 18;
    let step_y = cell_h + gap_y;
    HomeL {
        inner_x,
        inner_w,
        compact: !full,
        search,
        search_line,
        tab_group,
        tabs,
        logo,
        logo_mark,
        brand,
        profile,
        gear,
        toolbar_y: ty,
        back,
        fwd,
        fav,
        grid_btn,
        list_btn,
        artist_filter,
        add_filter,
        stats,
        view,
        gx0: view.origin.x.0 + HOME_PAD,
        gy0: view.origin.y.0 + 6,
        cols,
        cell_w,
        art_h,
        cell_h,
        gap_x,
        gap_y,
        step_x,
        step_y,
    }
}

/// 第 `i` 张专辑卡在首页网格中的位置（含滚动偏移）。
pub(crate) fn home_card_pos(l: &HomeL, i: usize, scroll: u16) -> (u16, i32) {
    let col = (i % HOME_COLS) as u16;
    let row = (i / HOME_COLS) as u16;
    let x = l.gx0 + col * l.step_x;
    let y = i32::from(l.gy0) + i32::from(row) * i32::from(l.step_y) - i32::from(scroll);
    (x, y)
}

#[allow(dead_code)]
pub(crate) fn home_card_rect(l: &HomeL, i: usize, scroll: u16) -> Rect {
    let (x, y) = home_card_pos(l, i, scroll);
    rect(x, y.max(0) as u16, l.cell_w, l.cell_h)
}

pub(crate) fn home_grid_total(l: &HomeL, n: usize) -> u16 {
    if n == 0 {
        return 0;
    }
    let rows = (n + HOME_COLS - 1) / HOME_COLS;
    (rows as u16)
        .saturating_mul(l.step_y)
        .saturating_sub(l.gap_y)
        .saturating_add(l.gy0.saturating_sub(l.view.origin.y.0))
}

// ---- 列表列几何 ----

#[derive(Clone, Copy)]
pub(crate) struct RowCols {
    pub idx_x: u16,
    pub title_x: u16,
    pub title_w: u16,
    pub artist_x: u16,
    pub artist_w: u16,
    pub album_x: u16,
    pub album_w: u16,
    pub dur_x: u16,
    pub dur_w: u16,
    pub fmt_x: u16,
    pub fmt_w: u16,
    pub like_x: u16,
}

pub(crate) fn row_cols(area: Rect) -> RowCols {
    let x = area.origin.x.0;
    let w = area.w.0;
    let title_w = w * 36 / 100;
    let artist_w = w * 20 / 100;
    let album_w = w * 20 / 100;
    let title_x = x + 26;
    let artist_x = title_x + title_w + 8;
    let album_x = artist_x + artist_w + 8;
    RowCols {
        idx_x: x,
        title_x,
        title_w,
        artist_x,
        artist_w,
        album_x,
        album_w,
        dur_x: x + w.saturating_sub(104),
        dur_w: 40,
        fmt_x: x + w.saturating_sub(60),
        fmt_w: 36,
        like_x: x + w.saturating_sub(22),
    }
}

pub(crate) fn row_rect_at(view: Rect, scroll: u16, y0_offset: u16, i: usize) -> (Rect, i32) {
    let y = i32::from(view.origin.y.0) - i32::from(scroll)
        + i32::from(y0_offset)
        + (i as i32) * i32::from(ROW_H);
    let area_x = view.origin.x.0 + MAIN_PAD;
    let area_w = view.w.0.saturating_sub(MAIN_PAD * 2);
    let r = if y >= 0 {
        rect(area_x, y as u16, area_w, ROW_H)
    } else {
        rect(area_x, 0, area_w, ROW_H)
    };
    (r, y)
}

// ---- 网格几何 ----

#[derive(Clone, Copy)]
pub(crate) struct GridL {
    pub cols: u16,
    pub w: u16,
    pub art_h: u16,
    pub h: u16,
    pub gap_x: u16,
    pub gap_y: u16,
    pub step: u16,
}

pub(crate) fn album_grid(f: &Frame) -> GridL {
    let inner_w = f.main.w.0.saturating_sub(MAIN_PAD * 2);
    let cols: u16 = if inner_w >= 760 { 4 } else { 3 };
    let gap = 14u16;
    let w = inner_w.saturating_sub(gap * (cols - 1)) / cols;
    let h = w + 48;
    GridL {
        cols,
        w,
        art_h: w,
        h,
        gap_x: gap,
        gap_y: 14,
        step: h + 14,
    }
}

pub(crate) fn artist_grid(f: &Frame) -> GridL {
    let inner_w = f.main.w.0.saturating_sub(MAIN_PAD * 2);
    let gap = 12u16;
    let w = inner_w.saturating_sub(gap) / 2;
    GridL {
        cols: 2,
        w,
        art_h: 0,
        h: 76,
        gap_x: gap,
        gap_y: 12,
        step: 88,
    }
}

pub(crate) fn genre_grid(f: &Frame) -> GridL {
    let inner_w = f.main.w.0.saturating_sub(MAIN_PAD * 2);
    let gap = 12u16;
    let w = inner_w.saturating_sub(gap) / 2;
    GridL {
        cols: 2,
        w,
        art_h: 0,
        h: 56,
        gap_x: gap,
        gap_y: 12,
        step: 68,
    }
}

pub(crate) fn playlist_grid(f: &Frame) -> GridL {
    let inner_w = f.main.w.0.saturating_sub(MAIN_PAD * 2);
    let gap = 12u16;
    let w = inner_w.saturating_sub(gap) / 2;
    GridL {
        cols: 2,
        w,
        art_h: 54,
        h: 80,
        gap_x: gap,
        gap_y: 12,
        step: 92,
    }
}

pub(crate) fn grid_pos(f: &Frame, view: Rect, g: &GridL, i: usize, scroll: u16) -> (u16, i32) {
    let col = (i as u16) % g.cols;
    let row = (i as u16) / g.cols;
    let x = f.main.origin.x.0 + MAIN_PAD + col * (g.w + g.gap_x);
    let y = i32::from(view.origin.y.0) - i32::from(scroll) + (row as i32) * i32::from(g.step);
    (x, y)
}

pub(crate) fn folder_row_at(f: &Frame, view: Rect, i: usize, scroll: u16) -> (Rect, i32) {
    let y = i32::from(view.origin.y.0) - i32::from(scroll) + (i as i32) * 64;
    let x = f.main.origin.x.0 + MAIN_PAD;
    let w = f.main.w.0.saturating_sub(MAIN_PAD * 2);
    let r = if y >= 0 {
        rect(x, y as u16, w, 56)
    } else {
        rect(x, 0, w, 56)
    };
    (r, y)
}

// ---- 详情头部几何 ----

pub(crate) fn album_detail_layout(f: &Frame) -> (Rect, u16, u16, Rect, Rect) {
    let cover = rect(f.main.origin.x.0 + MAIN_PAD, f.main.origin.y.0 + 14, 120, 120);
    let info_x = rright(cover).saturating_add(18);
    let info_w = rright(header_rect(f)).saturating_sub(info_x);
    let play = rect(info_x, f.main.origin.y.0 + 14 + 92, 104, 32);
    let shuffle = rect(info_x.saturating_add(112), f.main.origin.y.0 + 14 + 92, 96, 32);
    (cover, info_x, info_w, play, shuffle)
}

pub(crate) fn artist_detail_layout(f: &Frame) -> (Rect, u16, u16, Rect, Rect) {
    let avatar_box = rect(f.main.origin.x.0 + MAIN_PAD, f.main.origin.y.0 + 10, 76, 76);
    let info_x = f.main.origin.x.0 + MAIN_PAD + 92;
    let info_w = rright(header_rect(f)).saturating_sub(info_x);
    let play = rect(info_x, f.main.origin.y.0 + 10 + 62, 104, 30);
    let shuffle = rect(info_x.saturating_add(110), f.main.origin.y.0 + 10 + 62, 96, 30);
    (avatar_box, info_x, info_w, play, shuffle)
}

pub(crate) fn playlist_detail_layout(f: &Frame) -> (Rect, Rect, Rect, Rect) {
    let panel = rect(
        f.main.origin.x.0 + MAIN_PAD,
        f.main.origin.y.0 + 12,
        f.main.w.0.saturating_sub(MAIN_PAD * 2),
        78,
    );
    let cover = rect(panel.origin.x.0 + 12, panel.origin.y.0 + 12, 54, 54);
    let play = rect(rright(panel).saturating_sub(112), panel.origin.y.0 + 23, 100, 32);
    let shuffle = rect(rright(panel).saturating_sub(216), panel.origin.y.0 + 23, 96, 32);
    (panel, cover, play, shuffle)
}

// ---- 搜索布局 ----

pub(crate) const SEARCH_MAX_TRACKS: usize = 6;
pub(crate) const SEARCH_MAX_ALBUMS: usize = 4;
pub(crate) const SEARCH_MAX_ARTISTS: usize = 4;

#[derive(Clone, Copy)]
pub(crate) struct SearchL {
    pub tracks: IdList,
    pub albums: IdList,
    pub artists: IdList,
    pub tracks_header_y: i32,
    pub tracks_y: i32,
    pub albums_header_y: i32,
    pub albums_y: i32,
    pub artists_header_y: i32,
    pub artists_y: i32,
    pub total_h: u16,
}

pub(crate) fn search_layout(m: &Music, f: &Frame) -> SearchL {
    let view = view_rect(f, Page::Search);
    let base = i32::from(view.origin.y.0) - i32::from(m.scroll()) + 2;
    let mut tracks = IdList::new();
    let mut albums = IdList::new();
    let mut artists = IdList::new();
    if !m.search_text().is_empty() {
        let all_t = m.search_tracks();
        let mut i = 0usize;
        while i < all_t.len() && i < SEARCH_MAX_TRACKS {
            tracks.push(all_t.as_slice()[i]);
            i += 1;
        }
        let all_a = m.search_albums();
        i = 0;
        while i < all_a.len() && i < SEARCH_MAX_ALBUMS {
            albums.push(all_a.as_slice()[i]);
            i += 1;
        }
        let all_r = m.search_artists();
        i = 0;
        while i < all_r.len() && i < SEARCH_MAX_ARTISTS {
            artists.push(all_r.as_slice()[i]);
            i += 1;
        }
    }
    let mut y = base;
    let tracks_header_y = y;
    if !tracks.is_empty() {
        y += 22 + (tracks.len() as i32) * i32::from(ROW_H) + 10;
    }
    let albums_header_y = y;
    if !albums.is_empty() {
        y += 22 + (albums.len() as i32) * 44 + 10;
    }
    let artists_header_y = y;
    if !artists.is_empty() {
        y += 22 + (artists.len() as i32) * 40 + 10;
    }
    let tracks_y = tracks_header_y + 22;
    let albums_y = albums_header_y + 22;
    let artists_y = artists_header_y + 22;
    let total_h = if tracks.is_empty() && albums.is_empty() && artists.is_empty() {
        0
    } else {
        (y - base).max(0) as u16
    };
    SearchL {
        tracks,
        albums,
        artists,
        tracks_header_y,
        tracks_y,
        albums_header_y,
        albums_y,
        artists_header_y,
        artists_y,
        total_h,
    }
}

// ---- 设置页几何 ----

pub(crate) const SET_BASE_REL: u16 = 8;
pub(crate) const SET_TOTAL_H: u16 = 706;
pub(crate) const SET_PROFILE_Y: u16 = 60;
pub(crate) const SET_PROFILE_H: u16 = 50;
pub(crate) const SET_DEV_HDR_Y: u16 = 122;
pub(crate) const SET_DEV_Y: u16 = 146;
pub(crate) const SET_DEV_H: u16 = 64;
pub(crate) const SET_DEV_STEP: u16 = 76;
pub(crate) const SET_OUT_HDR_Y: u16 = 298;
pub(crate) const SET_OUT_Y: u16 = 322;
pub(crate) const SET_OUT_H: u16 = 148;
pub(crate) const SET_TEST_HDR_Y: u16 = 482;
pub(crate) const SET_TEST_Y: u16 = 506;
pub(crate) const SET_TEST_H: u16 = 150;
pub(crate) const SET_FOOTER_Y: u16 = 666;

#[derive(Clone, Copy)]
pub(crate) struct SetL {
    pub yoff: i32,
    pub dev_card: [Option<Rect>; 4],
    pub out_card: Option<Rect>,
    pub excl_toggle: Option<Rect>,
    pub dsd_toggle: Option<Rect>,
    pub qual_opts: [Option<Rect>; 4],
    pub test_card: Option<Rect>,
    pub test_btn: Option<Rect>,
}

pub(crate) fn settings_layout(m: &Music, f: &Frame) -> SetL {
    let yoff = i32::from(f.body.origin.y.0) + i32::from(SET_BASE_REL) - i32::from(m.scroll());
    let x = f.main.origin.x.0 + MAIN_PAD;
    let inner_w = f.main.w.0.saturating_sub(MAIN_PAD * 2);
    let gap = 12u16;
    let dev_w = inner_w.saturating_sub(gap) / 2;
    let mut dev_card = [None; 4];
    let mut i = 0usize;
    while i < 4 {
        let col = (i as u16) % 2;
        let row = (i as u16) / 2;
        let dx = x + col * (dev_w + gap);
        let dy = yoff + i32::from(SET_DEV_Y) + i32::from(row) * i32::from(SET_DEV_STEP);
        dev_card[i] = shifted_rect(dx, dy, dev_w, SET_DEV_H);
        i += 1;
    }
    let out_card = shifted_rect(x, yoff + i32::from(SET_OUT_Y), inner_w, SET_OUT_H);
    let card_right = x + inner_w;
    let out_y = yoff + i32::from(SET_OUT_Y);
    let toggle_x = card_right.saturating_sub(14 + 38);
    let excl_toggle = shifted_rect(toggle_x, out_y + 12 + 7, 38, 22);
    let dsd_toggle = shifted_rect(toggle_x, out_y + 52 + 7, 38, 22);
    let seg_w = 208u16;
    let seg_x = card_right.saturating_sub(14 + seg_w);
    let seg_y = out_y + 96;
    let mut qual_opts = [None; 4];
    i = 0;
    let ow = seg_w / 4;
    while i < 4 {
        let ox = seg_x + (i as u16) * ow;
        let w = if i == 3 { seg_w - ow * 3 } else { ow };
        qual_opts[i] = shifted_rect(ox, seg_y, w, 28);
        i += 1;
    }
    let test_card = shifted_rect(x, yoff + i32::from(SET_TEST_Y), inner_w, SET_TEST_H);
    let test_btn = shifted_rect(x + 14, yoff + i32::from(SET_TEST_Y) + i32::from(SET_TEST_H) - 44, 104, 30);
    SetL {
        yoff,
        dev_card,
        out_card,
        excl_toggle,
        dsd_toggle,
        qual_opts,
        test_card,
        test_btn,
    }
}

// ---------------------------------------------------------------------------
// 封面图案
// ---------------------------------------------------------------------------

pub(crate) fn mix_cover(k: usize) -> Cover {
    match k % MIX_COUNT {
        0 => Cover {
            bg: 0xFF_12_1A_3A,
            bg2: 0xFF_2E_23_65,
            fg1: 0xFF_7C_5C_F0,
            fg2: 0xFF_E1_D4_FF,
            pattern: crate::PAT_RINGS,
        },
        1 => Cover {
            bg: 0xFF_2C_1A_0C,
            bg2: 0xFF_54_30_16,
            fg1: 0xFF_E0_90_2B,
            fg2: 0xFF_FF_E2_B0,
            pattern: crate::PAT_STRIPES,
        },
        2 => Cover {
            bg: 0xFF_0D_28_1D,
            bg2: 0xFF_16_4D_34,
            fg1: 0xFF_2B_D8_7A,
            fg2: 0xFF_B6_F5_CC,
            pattern: crate::PAT_WAVES,
        },
        _ => Cover {
            bg: 0xFF_2B_10_24,
            bg2: 0xFF_56_1E_43,
            fg1: 0xFF_D6_45_8E,
            fg2: 0xFF_FF_C0_DD,
            pattern: crate::PAT_DOTS,
        },
    }
}

/// 程序化封面图案。`outer` 是绘制完成后恢复的裁剪区。
pub(crate) fn draw_cover(d: &mut dyn MusicDraw, r: Rect, cover: Cover, radius: u16, outer: Option<(Rect, u16)>) {
    draw_cover_at(
        d,
        i32::from(r.origin.x.0),
        i32::from(r.origin.y.0),
        i32::from(r.w.0),
        i32::from(r.h.0),
        cover,
        radius,
        outer,
    );
}

/// 程序化封面图案（顶部 `y` 允许为负：滚动时只露出下半截的专辑卡图案保持原位，不被上移）。
pub(crate) fn draw_cover_at(
    d: &mut dyn MusicDraw,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    cover: Cover,
    radius: u16,
    outer: Option<(Rect, u16)>,
) {
    draw_cover_inner(d, x, y, w, h, cover, radius, outer, false);
}

/// 程序化封面图案（居中缩略版）：播放栏/迷你卡片的小封面把主视觉居中，
/// 避免直接从大封面按原偏置比例裁切后图案偏到右侧、边缘被切掉。
fn draw_cover_centered(d: &mut dyn MusicDraw, r: Rect, cover: Cover, radius: u16, outer: Option<(Rect, u16)>) {
    draw_cover_inner(
        d,
        i32::from(r.origin.x.0),
        i32::from(r.origin.y.0),
        i32::from(r.w.0),
        i32::from(r.h.0),
        cover,
        radius,
        outer,
        true,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_cover_inner(
    d: &mut dyn MusicDraw,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    cover: Cover,
    radius: u16,
    outer: Option<(Rect, u16)>,
    centered: bool,
) {
    if w < 4 || h < 4 || x < 0 || x + w > 50_000 {
        return;
    }
    let top = y.max(0);
    let bottom = (y + h).min(50_000);
    if bottom <= top {
        return;
    }
    let vis = rect(x as u16, top as u16, w as u16, (bottom - top) as u16);
    if y >= 0 && bottom == y + h {
        d.set_clip_round(vis, radius);
    } else {
        d.set_clip(vis);
    }
    d.fill(vis, 0xFF00_0000 | cover.bg);
    match cover.pattern {
        crate::PAT_RINGS => {
            let cx = if centered { x + w / 2 } else { x + w * 72 / 100 };
            let cy = if centered { y + h / 2 } else { y + h * 46 / 100 };
            let (bg_pct, r1_pct, r2_pct, r3_pct) = if centered {
                (45, 41, 29, 18)
            } else {
                (58, 46, 33, 21)
            };
            d.circle(cx, cy, (w * bg_pct / 100).max(4), 0xFF00_0000 | cover.bg2);
            d.ring(cx, cy, (w * r1_pct / 100).max(3), (w / 38).max(2), 0xFF00_0000 | cover.fg1);
            d.ring(cx, cy, (w * r2_pct / 100).max(2), (w / 46).max(2), 0xFF00_0000 | cover.fg2);
            d.ring(cx, cy, (w * r3_pct / 100).max(2), (w / 30).max(2), 0xFF00_0000 | cover.fg1);
            d.circle(cx, cy, (w * 10 / 100).max(1), 0xFF00_0000 | cover.fg2);
        }
        crate::PAT_STRIPES => {
            let band = (h / 7).max(4);
            let mut by = y + band / 2;
            let mut k = 0usize;
            while by < y + h && k < 8 {
                let y0 = by.max(0);
                let y1 = (by + band).min(y + h).min(50_000);
                if y1 > y0 {
                    d.fill(
                        rect(x as u16, y0 as u16, w as u16, (y1 - y0) as u16),
                        0xFF00_0000 | cover.bg2,
                    );
                }
                by += band * 2;
                k += 1;
            }
            let cx = if centered { x + w / 2 } else { x + w * 70 / 100 };
            let cy = if centered { y + h / 2 } else { y + h * 55 / 100 };
            d.circle(cx, cy, (w * 34 / 100).max(3), 0xFF00_0000 | cover.fg1);
            d.circle(cx, cy, (w * 17 / 100).max(2), 0xFF00_0000 | cover.bg);
            d.circle(cx, cy, (w * 8 / 100).max(1), 0xFF00_0000 | cover.fg2);
        }
        crate::PAT_TRIANGLES => {
            d.triangle(
                x,
                y + h,
                x + w * 52 / 100,
                y + h,
                x + w * 22 / 100,
                y + h * 16 / 100,
                0xFF00_0000 | cover.fg1,
            );
            d.triangle(
                x + w * 36 / 100,
                y + h,
                x + w,
                y + h,
                x + w * 70 / 100,
                y + h * 34 / 100,
                0xFF00_0000 | cover.bg2,
            );
            d.circle(x + w * 76 / 100, y + h * 24 / 100, (w * 10 / 100).max(2), 0xFF00_0000 | cover.fg2);
        }
        crate::PAT_DOTS => {
            let step = (w / 9).max(8);
            let dot = (step / 4).max(2);
            let mut gy = y + step / 2;
            let mut row = 0i32;
            while gy < y + h && row < 12 {
                let mut gx = x + step / 2;
                while gx < x + w {
                    let c = if row % 2 == 0 { cover.fg1 } else { cover.fg2 };
                    d.circle(gx, gy, dot, 0xFF00_0000 | c);
                    gx += step;
                }
                gy += step;
                row += 1;
            }
            let cx = if centered { x + w / 2 } else { x + w * 66 / 100 };
            let cy = if centered { y + h / 2 } else { y + h * 44 / 100 };
            d.ring(cx, cy, (w * 28 / 100).max(3), (w / 24).max(2), 0xFF00_0000 | cover.fg2);
        }
        _ => {
            let mut k = 0usize;
            while k < 4 {
                let base_y = y + h * (24 + (k as i32) * 18) / 100;
                let amp = (h / 16).max(3);
                let c = if k % 2 == 0 { cover.fg1 } else { cover.fg2 };
                let seg = (w / 8).max(4);
                let mut n = 0i32;
                let mut px = x;
                let mut py = base_y;
                while px < x + w {
                    let nx = (px + seg).min(x + w);
                    let ny = if n % 2 == 0 { base_y + amp } else { base_y - amp };
                    d.line(px, py, nx, ny, (w / 34).max(2), 0xFF00_0000 | c);
                    px = nx;
                    py = ny;
                    n += 1;
                }
                k += 1;
            }
            let cx = if centered { x + w / 2 } else { x + w * 76 / 100 };
            let cy = if centered { y + h / 2 } else { y + h * 24 / 100 };
            d.circle(cx, cy, (w * 11 / 100).max(2), 0xFF00_0000 | cover.fg2);
        }
    }
    match outer {
        Some((o, rad)) => d.set_clip_round(o, rad),
        None => d.clear_clip(),
    }
}

fn mini_cover(d: &mut dyn MusicDraw, r: Rect, album: u8, radius: u16, outer: Option<(Rect, u16)>) {
    let a: &Album = Music::album(album);
    draw_cover_centered(d, r, a.cover, radius, outer);
}

// ---------------------------------------------------------------------------
// 顶栏
// ---------------------------------------------------------------------------

fn quality_text(t: &Track) -> Txt {
    let mut nb = [0u8; 8];
    let kbps = t.bitrate_kbps;
    let s = Txt::new()
        .push(fmt_u16(t.bits, &mut nb))
        .push(" bit · ");
    let mut nb2 = [0u8; 8];
    let s = s.push(fmt_u16(t.sample_khz, &mut nb2)).push(" kHz · ");
    let mut nb3 = [0u8; 8];
    let whole = kbps / 1000;
    let frac = (kbps % 1000) / 10;
    let s = s.push(fmt_u16(whole, &mut nb3)).push(".");
    let mut nb4 = [0u8; 8];
    let s = if frac % 10 == 0 {
        s.push(fmt_u16(frac / 10, &mut nb4))
    } else if frac < 10 {
        s.push("0").push(fmt_u16(frac, &mut nb4))
    } else {
        s.push(fmt_u16(frac, &mut nb4))
    };
    let s = s.push(" Mb/s");
    s
}

fn paint_player(d: &mut dyn MusicDraw, m: &Music, f: &Frame, hover: Option<Hit>) {
    let l = player_layout(f);
    let p = f.player;
    let outer = (p, 0u16);
    d.fill(p, Palette::PLAYER);

    let cover_hot = hover == Some(Hit::Top(PlayerHit::Cover)) && m.current().is_some();
    if let Some(id) = m.current() {
        let t: &Track = Music::track(id);
        mini_cover(d, l.cover, t.album, 8, Some(outer));
        if cover_hot || m.lyrics_open() {
            d.stroke_round(
                rect(l.cover.origin.x.0.saturating_sub(1), l.cover.origin.y.0.saturating_sub(1), l.cover.w.0 + 2, l.cover.h.0 + 2),
                9,
                1,
                if cover_hot { Palette::ACCENT } else { Palette::ACCENT_DIM },
            );
        }
        d.clickable(l.cover);
        t_left(d, l.title.origin.x.0, l.title.origin.y.0, l.title.w.0, l.title.h.0, t.title, if cover_hot { Palette::ACCENT } else { Palette::TEXT }, 1, true);
        let s = Txt::new()
            .push(Music::artist_name(t.artist))
            .push(" · ")
            .push(Music::album(t.album).title);
        t_left(d, l.artist.origin.x.0, l.artist.origin.y.0, l.artist.w.0, 14, s.as_str(), Palette::TEXT2, 1, false);
    } else {
        d.fill_round(l.cover, 8, Palette::CHIP);
        d.icon(rect(l.cover.origin.x.0 + 14, l.cover.origin.y.0 + 14, 16, 16), MusicIcon::Music, Palette::TEXT3);
        t_left(d, l.title.origin.x.0, l.title.origin.y.0, l.title.w.0, l.title.h.0, "未在播放", Palette::TEXT, 1, true);
        t_left(d, l.artist.origin.x.0, l.artist.origin.y.0, l.artist.w.0, 14, "选择一首曲目开始", Palette::TEXT3, 1, false);
    }

    if hover == Some(Hit::Top(PlayerHit::Shuffle)) {
        d.fill_round(l.shuffle, 6, Palette::HOVER);
    }
    d.icon(
        rect(l.shuffle.origin.x.0 + 6, l.shuffle.origin.y.0 + 6, 16, 16),
        MusicIcon::Shuffle,
        if m.shuffle() { Palette::ACCENT } else { Palette::TEXT2 },
    );
    d.clickable(l.shuffle);

    let prev_hot = hover == Some(Hit::Top(PlayerHit::Prev));
    if prev_hot {
        d.fill_round(l.prev, 6, Palette::HOVER);
    }
    d.icon(rect(l.prev.origin.x.0 + 6, l.prev.origin.y.0 + 6, 16, 16), MusicIcon::Prev, if prev_hot { Palette::TEXT } else { Palette::TEXT2 });
    d.clickable(l.prev);

    let play_hot = hover == Some(Hit::Top(PlayerHit::PlayPause));
    let pcol = if play_hot { mix_rgb(Palette::ACCENT, 0xFF_FF_FF_FF, 40) } else { Palette::ACCENT };
    let pcx = i32::from(l.play.origin.x.0) + 17;
    let pcy = i32::from(l.play.origin.y.0) + 17;
    d.circle(pcx, pcy, 16, pcol);
    d.icon(
        rect(l.play.origin.x.0 + 9, l.play.origin.y.0 + 9, 16, 16),
        if m.is_playing() { MusicIcon::Pause } else { MusicIcon::Play },
        Palette::DARK,
    );
    d.clickable(l.play);

    let next_hot = hover == Some(Hit::Top(PlayerHit::Next));
    if next_hot {
        d.fill_round(l.next, 6, Palette::HOVER);
    }
    d.icon(rect(l.next.origin.x.0 + 6, l.next.origin.y.0 + 6, 16, 16), MusicIcon::Next, if next_hot { Palette::TEXT } else { Palette::TEXT2 });
    d.clickable(l.next);

    let rep_hot = hover == Some(Hit::Top(PlayerHit::Repeat));
    if rep_hot {
        d.fill_round(l.repeat, 6, Palette::HOVER);
    }
    let (ric, rcol) = match m.repeat() {
        crate::RepeatMode::Off => (MusicIcon::Repeat, Palette::TEXT2),
        crate::RepeatMode::All => (MusicIcon::Repeat, Palette::ACCENT),
        crate::RepeatMode::One => (MusicIcon::RepeatOne, Palette::ACCENT),
    };
    d.icon(rect(l.repeat.origin.x.0 + 6, l.repeat.origin.y.0 + 6, 16, 16), ric, rcol);
    d.clickable(l.repeat);

    let dur = m.duration_ms();
    let pos = m.pos_ms().min(dur);
    let mut tb = [0u8; 8];
    let es = fmt_time(pos, &mut tb);
    t_center(d, l.elapsed.origin.x.0, l.elapsed.origin.y.0, l.elapsed.w.0, l.elapsed.h.0, es, Palette::TEXT3, 1, false);
    let mut tb2 = [0u8; 8];
    let ds = fmt_time(dur, &mut tb2);
    t_center(d, l.duration.origin.x.0, l.duration.origin.y.0, l.duration.w.0, l.duration.h.0, ds, Palette::TEXT3, 1, false);
    let seek_hot = hover == Some(Hit::Top(PlayerHit::Seek));
    let bar_h: u16 = if seek_hot { 6 } else { 4 };
    let bar_y = l.seek.origin.y.0 + (l.seek.h.0 - bar_h) / 2;
    let bar = rect(l.seek.origin.x.0, bar_y, l.seek.w.0, bar_h);
    d.fill_round(bar, bar_h / 2, Palette::CHIP);
    let frac = if dur > 0 {
        (u64::from(pos) * u64::from(l.seek.w.0) / u64::from(dur)) as u16
    } else {
        0
    };
    if frac > 0 && dur > 0 {
        d.fill_round(rect(bar.origin.x.0, bar_y, frac.max(2).min(bar.w.0), bar_h), bar_h / 2, Palette::ACCENT);
    }
    if dur > 0 && l.seek.w.0 > 0 {
        d.circle(
            i32::from(bar.origin.x.0) + i32::from(frac),
            i32::from(bar_y) + i32::from(bar_h) / 2,
            if seek_hot { 5 } else { 4 },
            Palette::ACCENT,
        );
    }
    d.clickable(l.seek);

    let cur_id = m.current();
    let liked = cur_id.map(|id| m.is_liked(id)).unwrap_or(false);
    let like_hot = hover == Some(Hit::Top(PlayerHit::Like));
    if like_hot {
        d.fill_round(l.like, 6, Palette::HOVER);
    }
    d.icon(
        rect(l.like.origin.x.0 + 4, l.like.origin.y.0 + 4, 16, 16),
        if liked { MusicIcon::HeartFilled } else { MusicIcon::Heart },
        if liked { Palette::ACCENT } else if like_hot { Palette::TEXT } else { Palette::TEXT2 },
    );
    d.clickable(l.like);

    let lyr_hot = hover == Some(Hit::Top(PlayerHit::Lyrics));
    if lyr_hot || m.lyrics_open() {
        d.fill_round(l.lyrics, 6, Palette::HOVER);
    }
    d.icon(
        rect(l.lyrics.origin.x.0 + 4, l.lyrics.origin.y.0 + 4, 16, 16),
        MusicIcon::Lyrics,
        if m.lyrics_open() { Palette::ACCENT } else if lyr_hot { Palette::TEXT } else { Palette::TEXT2 },
    );
    d.clickable(l.lyrics);

    let q_hot = hover == Some(Hit::Top(PlayerHit::Queue));
    if q_hot || m.page() == Page::Queue {
        d.fill_round(l.queue, 6, Palette::HOVER);
    }
    d.icon(
        rect(l.queue.origin.x.0 + 4, l.queue.origin.y.0 + 4, 16, 16),
        MusicIcon::Queue,
        if m.page() == Page::Queue { Palette::ACCENT } else if q_hot { Palette::TEXT } else { Palette::TEXT2 },
    );
    d.clickable(l.queue);

    let dl_hot = hover == Some(Hit::Top(PlayerHit::DesktopLyrics));
    if dl_hot || m.desktop_lyrics() {
        d.fill_round(
            l.dlyrics,
            6,
            if m.desktop_lyrics() { Palette::ACCENT_SOFT } else { Palette::HOVER },
        );
    }
    d.icon(
        rect(l.dlyrics.origin.x.0 + 4, l.dlyrics.origin.y.0 + 4, 16, 16),
        MusicIcon::DesktopLyrics,
        if m.desktop_lyrics() { Palette::ACCENT } else if dl_hot { Palette::TEXT } else { Palette::TEXT2 },
    );
    d.clickable(l.dlyrics);

    d.icon(rect(l.vol_icon.origin.x.0 + 3, l.vol_icon.origin.y.0 + 3, 16, 16), MusicIcon::Volume, Palette::TEXT2);
    let vb = rect(l.vol_bar.origin.x.0, l.vol_bar.origin.y.0 + 6, l.vol_bar.w.0, 4);
    d.fill_round(vb, 2, Palette::CHIP);
    let vw = (u32::from(vb.w.0) * u32::from(m.volume()) / 100) as u16;
    if vw > 0 {
        d.fill_round(rect(vb.origin.x.0, vb.origin.y.0, vw.max(2).min(vb.w.0), 4), 2, Palette::ACCENT);
    }
    d.clickable(l.vol_bar);
}

// ---------------------------------------------------------------------------
// 主区域
// ---------------------------------------------------------------------------

/// 滚动条几何：(轨道, 滑块)。无滚动或视口过小时返回 None。
pub(crate) fn scrollbar_rects(view: Rect, scroll: u16, max_scroll: u16) -> Option<(Rect, Rect)> {
    if max_scroll == 0 || view.h.0 < 24 {
        return None;
    }
    let x = rright(view).saturating_sub(10);
    let track = rect(x, view.origin.y.0 + 4, 4, view.h.0.saturating_sub(8));
    if track.h.0 < 12 {
        return None;
    }
    let content_h = u32::from(view.h.0) + u32::from(max_scroll);
    let th = ((u32::from(track.h.0) * u32::from(view.h.0) / content_h) as u16)
        .clamp(28, track.h.0)
        .min(track.h.0);
    let max_off = track.h.0 - th;
    let off = ((u32::from(max_off) * u32::from(scroll.min(max_scroll))) / u32::from(max_scroll)) as u16;
    Some((track, rect(x, track.origin.y.0 + off, 4, th)))
}

fn paint_scrollbar(d: &mut dyn MusicDraw, m: &Music, f: &Frame) {
    let page = m.page();
    let view = if page == Page::Home {
        home_layout(f).view
    } else {
        view_rect(f, page)
    };
    let ms = input::max_scroll(m, f.c);
    if let Some((track, thumb)) = scrollbar_rects(view, m.scroll(), ms) {
        d.fill_round(track, 2, Palette::CHIP);
        d.fill_round(thumb, 2, Palette::ACCENT);
    }
}

fn paint_main(d: &mut dyn MusicDraw, m: &Music, f: &Frame, hover: Option<Hit>) {
    let clip = rect(f.main.origin.x.0, f.main.origin.y.0, f.main.w.0, f.main.h.0);
    d.set_clip(clip);
    d.fill(clip, Palette::MAIN);
    match m.page() {
        Page::Home => paint_home(d, m, f, hover),
        Page::Tracks | Page::Liked | Page::Recent | Page::Queue | Page::GenreDetail(_) | Page::FolderDetail(_) => {
            paint_standard_list(d, m, f, hover)
        }
        Page::Albums => paint_albums(d, m, f, hover),
        Page::AlbumDetail(a) => paint_album_detail(d, m, f, a, hover),
        Page::Artists => paint_artists(d, m, f, hover),
        Page::ArtistDetail(a) => paint_artist_detail(d, m, f, a, hover),
        Page::Genres => paint_genres(d, m, f, hover),
        Page::Folders => paint_folders(d, m, f, hover),
        Page::Playlists => paint_playlists(d, m, f, hover),
        Page::PlaylistDetail(p) => paint_playlist_detail(d, m, f, p, hover),
        Page::Search => paint_search(d, m, f, hover),
        Page::Settings => paint_settings(d, m, f, hover),
    }
    d.clear_scissor();
    paint_scrollbar(d, m, f);
    d.clear_clip();
}

fn paint_pill_button(d: &mut dyn MusicDraw, r: Rect, label: &str, icon: Option<MusicIcon>, hot: bool, primary: bool) {
    let bg = if primary {
        if hot {
            mix_rgb(Palette::ACCENT, 0xFF_FF_FF_FF, 40)
        } else {
            Palette::ACCENT
        }
    } else if hot {
        Palette::CARD2
    } else {
        Palette::CHIP
    };
    let fg = if primary { Palette::DARK } else if hot { Palette::TEXT } else { Palette::TEXT2 };
    d.fill_round(r, 9, bg);
    if !primary {
        d.stroke_round(r, 9, 1, if hot { Palette::ACCENT_DIM } else { Palette::BORDER });
    }
    let tw = d.text_width(label, 1, true);
    let iw: u16 = if icon.is_some() { 16 } else { 0 };
    let total = tw.saturating_add(iw);
    let start = r.origin.x.0 + r.w.0.saturating_sub(total) / 2;
    if let Some(ic) = icon {
        let ix = start.saturating_sub(2);
        d.icon(rect(ix, r.origin.y.0 + r.h.0.saturating_sub(14) / 2, 14, 14), ic, fg);
    }
    t_left(d, start.saturating_add(iw), r.origin.y.0, tw.saturating_add(6), r.h.0, label, fg, 1, true);
}

fn paint_standard_header(d: &mut dyn MusicDraw, f: &Frame, title: &str, subtitle: &str, actions: bool, hover: Option<Hit>) {
    let h = header_rect(f);
    let hx = h.origin.x.0;
    let hy = h.origin.y.0;
    let reserve = if actions { 208 } else { 0 };
    t_left(d, hx, hy, h.w.0.saturating_sub(reserve), 34, title, Palette::TEXT, 2, true);
    t_left(d, hx, hy + 36, h.w.0.saturating_sub(reserve), 14, subtitle, Palette::TEXT2, 1, false);
    if actions {
        let play = header_play_btn(f);
        let shuf = header_shuffle_btn(f);
        paint_pill_button(d, shuf, "随机播放", Some(MusicIcon::Shuffle), hover == Some(Hit::ShuffleAll), false);
        d.clickable(shuf);
        paint_pill_button(d, play, "全部播放", Some(MusicIcon::Play), hover == Some(Hit::PlayAll), true);
        d.clickable(play);
    }
}

fn draw_col_header(d: &mut dyn MusicDraw, cols: &RowCols, y: u16) {
    t_center(d, cols.idx_x, y, 20, 14, "#", Palette::TEXT3, 1, true);
    t_left(d, cols.title_x, y, cols.title_w, 14, "标题", Palette::TEXT3, 1, true);
    t_left(d, cols.artist_x, y, cols.artist_w, 14, "艺人", Palette::TEXT3, 1, true);
    t_left(d, cols.album_x, y, cols.album_w, 14, "专辑", Palette::TEXT3, 1, true);
    t_center(d, cols.dur_x, y, cols.dur_w, 14, "时长", Palette::TEXT3, 1, true);
    t_center(d, cols.fmt_x, y, cols.fmt_w, 14, "格式", Palette::TEXT3, 1, true);
}

#[allow(clippy::too_many_arguments)]
fn draw_track_rows(
    d: &mut dyn MusicDraw,
    m: &Music,
    view: Rect,
    rows: &[u8],
    queue_page: bool,
    hover: Option<Hit>,
    scroll: u16,
    y0_offset: u16,
    header_y: Option<u16>,
) {
    let area_x = view.origin.x.0 + MAIN_PAD;
    let area_w = view.w.0.saturating_sub(MAIN_PAD * 2);
    let cols = row_cols(rect(area_x, view.origin.y.0, area_w, ROW_H));
    if let Some(hy) = header_y {
        draw_col_header(d, &cols, hy);
    }
    d.set_clip(view);
    let mut i = 0usize;
    while i < rows.len() && i < 255 {
        let id = rows[i];
        if usize::from(id) >= TRACK_COUNT {
            i += 1;
            continue;
        }
        let (row, y) = row_rect_at(view, scroll, y0_offset, i);
        if y + i32::from(ROW_H) <= i32::from(view.origin.y.0) || y >= i32::from(rbottom(view)) || y < 0 {
            i += 1;
            continue;
        }
        let t: &Track = Music::track(id);
        let is_cur = if queue_page {
            i == m.queue_pos()
        } else {
            m.current() == Some(id)
        };
        let hit_self = if queue_page { Hit::QueueRow(i as u8) } else { Hit::Track(id) };
        let like_hit = Hit::LikeTrack(id);
        let row_hot = hover == Some(hit_self) || hover == Some(like_hit);
        if is_cur {
            d.fill_round(rect(row.origin.x.0, row.origin.y.0, row.w.0, ROW_H - 2), 8, Palette::ROW_CURRENT);
            d.fill_round(rect(row.origin.x.0, row.origin.y.0 + 6, 2, ROW_H - 14), 1, Palette::ACCENT);
        } else if row_hot {
            d.fill_round(rect(row.origin.x.0, row.origin.y.0, row.w.0, ROW_H - 2), 8, Palette::HOVER);
        }
        let yy = row.origin.y.0;
        let mut nb = [0u8; 8];
        let ns = fmt_u16((i + 1) as u16, &mut nb);
        t_center(d, cols.idx_x, yy, 20, ROW_H, ns, if is_cur { Palette::ACCENT } else { Palette::TEXT3 }, 1, is_cur);
        t_left(d, cols.title_x, yy, cols.title_w, ROW_H, t.title, if is_cur { Palette::ACCENT } else { Palette::TEXT }, 1, true);
        t_left(d, cols.artist_x, yy, cols.artist_w, ROW_H, Music::artist_name(t.artist), Palette::TEXT2, 1, false);
        t_left(d, cols.album_x, yy, cols.album_w, ROW_H, Music::album(t.album).title, Palette::TEXT3, 1, false);
        let mut db = [0u8; 8];
        let ds = fmt_time(t.dur_ms, &mut db);
        t_center(d, cols.dur_x, yy, cols.dur_w, ROW_H, ds, Palette::TEXT2, 1, false);
        let chip = rect(cols.fmt_x, row.origin.y.0 + 8, cols.fmt_w, 14);
        d.fill_round(chip, 4, Palette::CHIP);
        t_center(d, chip.origin.x.0, chip.origin.y.0, chip.w.0, chip.h.0, t.format, Palette::TEXT2, 1, false);
        let liked = m.is_liked(id);
        let like_r = rect(cols.like_x, row.origin.y.0 + 5, 22, 20);
        let lhot = hover == Some(like_hit);
        if lhot {
            d.fill_round(like_r, 8, Palette::HOVER);
        }
        d.icon(
            rect(like_r.origin.x.0 + 3, like_r.origin.y.0 + 2, 16, 16),
            if liked { MusicIcon::HeartFilled } else { MusicIcon::Heart },
            if liked { Palette::ACCENT } else if lhot { Palette::TEXT } else { Palette::TEXT3 },
        );
        d.clickable(row);
        d.clickable(like_r);
        i += 1;
    }
    d.clear_clip();
}

fn draw_empty_state(d: &mut dyn MusicDraw, view: Rect, icon: MusicIcon, title: &str, sub: &str) {
    let cy = view.origin.y.0 + view.h.0 / 2;
    let cx = view.origin.x.0 + view.w.0 / 2;
    let ic = rect(cx.saturating_sub(16), cy.saturating_sub(52), 32, 32);
    d.icon(ic, icon, Palette::TEXT3);
    t_center(d, view.origin.x.0, cy.saturating_sub(10), view.w.0, 18, title, Palette::TEXT, 1, true);
    t_center(d, view.origin.x.0, cy.saturating_add(12), view.w.0, 16, sub, Palette::TEXT3, 1, false);
}

fn standard_meta(m: &Music) -> (&'static str, Txt, IdList) {
    let page = m.page();
    let rows = m.page_tracks(page);
    match page {
        Page::Tracks => ("全部曲目", Txt::new().push("本地资料库 · 按入库顺序排列"), rows),
        Page::Liked => ("我的收藏", Txt::new().push("喜欢的曲目会出现在这里"), rows),
        Page::Recent => ("最近播放", Txt::new().push("按播放时间倒序排列"), rows),
        Page::Queue => ("播放队列", Txt::new().push("点击任意曲目立即切换"), rows),
        Page::GenreDetail(g) => {
            let albums = Music::genre_albums(g).len();
            let mut nb = [0u8; 8];
            let mut nb2 = [0u8; 8];
            let t = Txt::new()
                .push(Music::genre_name(g))
                .push(" · ")
                .push(fmt_u16(albums as u16, &mut nb))
                .push(" 张专辑 · ")
                .push(fmt_u16(rows.len() as u16, &mut nb2))
                .push(" 首曲目");
            (Music::genre_name(g), t, rows)
        }
        Page::FolderDetail(fd) => (
            FOLDER_NAMES.get(usize::from(fd)).copied().unwrap_or("文件夹"),
            Txt::new().push(FOLDER_PATHS.get(usize::from(fd)).copied().unwrap_or("")),
            rows,
        ),
        _ => ("", Txt::new(), rows),
    }
}

fn paint_standard_list(d: &mut dyn MusicDraw, m: &Music, f: &Frame, hover: Option<Hit>) {
    let page = m.page();
    let (title, subtitle, rows) = standard_meta(m);
    paint_standard_header(d, f, title, subtitle.as_str(), !rows.is_empty(), hover);
    let view = view_rect(f, page);
    if rows.is_empty() {
        let (ic, t, s) = match page {
            Page::Liked => (MusicIcon::Heart, "还没有喜欢的曲目", "点击曲目右侧的心形图标即可收藏"),
            Page::Recent => (MusicIcon::Clock, "还没有播放记录", "播放一首曲目后会出现在这里"),
            Page::Queue => (MusicIcon::Queue, "播放队列为空", "从任意列表点击「全部播放」加入队列"),
            _ => (MusicIcon::Music, "这里还没有曲目", "换一个页面看看"),
        };
        draw_empty_state(d, view, ic, t, s);
        return;
    }
    let cols = row_cols(rect(
        view.origin.x.0 + MAIN_PAD,
        view.origin.y.0,
        view.w.0.saturating_sub(MAIN_PAD * 2),
        ROW_H,
    ));
    draw_col_header(d, &cols, view.origin.y.0.saturating_sub(16));
    draw_track_rows(d, m, view, rows.as_slice(), page == Page::Queue, hover, m.scroll(), 0, None);
}

// ---- 首页 ----

fn library_stats_text() -> Txt {
    let mut total_ms = 0u32;
    let mut i = 0usize;
    while i < TRACK_COUNT {
        total_ms = total_ms.saturating_add(TRACKS[i].dur_ms);
        i += 1;
    }
    let mins = total_ms / 60_000;
    let mut ab = [0u8; 8];
    let mut tb = [0u8; 8];
    let mut hb = [0u8; 8];
    let mut mb = [0u8; 8];
    let mut t = Txt::new()
        .push(fmt_u16(ALBUM_COUNT as u16, &mut ab))
        .push(" albums  |  ")
        .push(fmt_u16(TRACK_COUNT as u16, &mut tb))
        .push(" tracks  |  ");
    if mins >= 60 {
        t = t
            .push(fmt_u16((mins / 60) as u16, &mut hb))
            .push("h ")
            .push(fmt_u16((mins % 60) as u16, &mut mb))
            .push("m");
    } else {
        t = t.push(fmt_u16(mins as u16, &mut mb)).push("m");
    }
    t
}

/// 全页面共用的 ORIGIN 顶部导航条（搜索 / 9 个中文功能标签 / ORIGIN 标识 / 头像 / 齿轮；无返回按钮）。
fn paint_nav_header(d: &mut dyn MusicDraw, m: &Music, f: &Frame, hover: Option<Hit>) {
    let l = home_layout(f);

    // 搜索（整框悬停/聚焦高亮 + 图标 + 输入/占位 + 底线；底线完整落在交互矩形内）。
    let sr = l.search;
    let s_hot = hover == Some(Hit::Search);
    let s_focus = m.search_focused();
    let s_act = s_hot || s_focus;
    if s_hot || s_focus {
        d.fill_round(sr, 9, if s_focus { Palette::CARD2 } else { Palette::HOVER });
        d.stroke_round(sr, 9, 1, if s_focus { Palette::ACCENT_DIM } else { Palette::BORDER });
    }
    let s_col = if s_act {
        mix_rgb(Palette::ACCENT, 0xFF_FF_FF_FF, if s_focus { 36 } else { 20 })
    } else {
        Palette::ACCENT
    };
    d.icon(
        rect(sr.origin.x.0 + 8, sr.origin.y.0 + 11, 18, 18),
        MusicIcon::Search,
        s_col,
    );
    let q = m.search_text();
    if !q.is_empty() {
        let s = if s_focus {
            Txt::new().push(q).push("|")
        } else {
            Txt::new().push(q)
        };
        t_left(
            d,
            sr.origin.x.0 + 32,
            sr.origin.y.0 + 3,
            sr.w.0.saturating_sub(40),
            34,
            s.as_str(),
            Palette::TEXT,
            1,
            false,
        );
    } else {
        let hint = if l.compact { "搜索" } else { "搜索歌曲、专辑、艺人" };
        t_left(
            d,
            sr.origin.x.0 + 32,
            sr.origin.y.0 + 3,
            sr.w.0.saturating_sub(40),
            34,
            hint,
            if s_act { Palette::TEXT2 } else { Palette::TEXT3 },
            1,
            false,
        );
    }
    let line = if s_act {
        l.search_line
    } else {
        rect(
            l.search_line.origin.x.0,
            l.search_line.origin.y.0 + 1,
            l.search_line.w.0,
            1,
        )
    };
    d.fill(
        line,
        if s_focus {
            Palette::ACCENT
        } else if s_hot {
            Palette::TEXT2
        } else {
            Palette::DIVIDER
        },
    );
    d.clickable(sr);

    // 9 个胶囊标签：当前页高亮，标签文字与实际页面一一对应。
    d.fill_round(l.tab_group, 19, Palette::TAB_BG);
    let active = nav_active_tab(m.page());
    let mut i = 0usize;
    while i < NAV_TAB_COUNT {
        let tab = l.tabs[i];
        let hit = Hit::HomeTab(i as u8);
        if active == Some(i) {
            let bg = if hover == Some(hit) {
                mix_rgb(Palette::ACCENT, 0xFF_FF_FF_FF, 24)
            } else {
                Palette::ACCENT
            };
            d.fill_round(tab, 17, bg);
            t_center(
                d,
                tab.origin.x.0 + 3,
                tab.origin.y.0,
                tab.w.0.saturating_sub(6),
                tab.h.0,
                NAV_TABS[i],
                Palette::TEXT,
                1,
                true,
            );
        } else {
            if hover == Some(hit) {
                d.fill_round(tab, 17, Palette::HOVER);
            }
            t_center(
                d,
                tab.origin.x.0 + 3,
                tab.origin.y.0,
                tab.w.0.saturating_sub(6),
                tab.h.0,
                NAV_TABS[i],
                Palette::TEXT2,
                1,
                false,
            );
        }
        d.clickable(tab);
        i += 1;
    }

    // ORIGIN 圆盘标志。
    let lm = l.logo_mark;
    let lcx = i32::from(lm.origin.x.0) + 11;
    let lcy = i32::from(lm.origin.y.0) + 11;
    d.circle(lcx, lcy, 11, Palette::ACCENT);
    d.circle(lcx, lcy, 6, 0xFF_2A_2A_56);
    d.circle(lcx, lcy, 2, Palette::ACCENT);
    if hover == Some(Hit::HomeLogo) {
        d.ring(lcx, lcy, 12, 1, Palette::ACCENT_DIM);
    }
    if !l.compact {
        t_left(
            d,
            l.brand.origin.x.0,
            l.brand.origin.y.0,
            l.brand.w.0,
            l.brand.h.0,
            "ORIGIN",
            Palette::TEXT2,
            1,
            false,
        );
    }
    d.clickable(l.logo);

    // 用户头像（替代旧侧栏底部的 Alex 用户条）。
    let pf = l.profile;
    let p_hot = hover == Some(Hit::Profile);
    let pcx = i32::from(pf.origin.x.0) + 13;
    let pcy = i32::from(pf.origin.y.0) + 13;
    d.circle(pcx, pcy, 12, if p_hot { Palette::ACCENT_SOFT } else { Palette::CARD2 });
    if p_hot {
        d.ring(pcx, pcy, 12, 1, Palette::ACCENT);
    }
    t_center(
        d,
        pf.origin.x.0,
        pf.origin.y.0,
        pf.w.0,
        pf.h.0,
        "A",
        Palette::TEXT,
        1,
        true,
    );
    d.clickable(pf);

    // 设置齿轮。
    let gear = l.gear;
    if hover == Some(Hit::SettingsGear) {
        d.fill_round(gear, 7, Palette::HOVER);
    }
    d.icon(
        rect(gear.origin.x.0 + 4, gear.origin.y.0 + 4, 18, 18),
        MusicIcon::Gear,
        Palette::TEXT2,
    );
    d.clickable(gear);
}

fn paint_home(d: &mut dyn MusicDraw, m: &Music, f: &Frame, hover: Option<Hit>) {
    let l = home_layout(f);
    let ty = l.toolbar_y;

    // ---- 第二行工具条：前进/后退 | Favorites | 网格/列表 | Album Artist | Add filter | 统计 ----
    let back_on = m.back_enabled() || m.page() != Page::Home;
    if hover == Some(Hit::Back) && back_on {
        d.fill_round(l.back, 7, Palette::HOVER);
    }
    d.icon(
        rect(l.back.origin.x.0 + 4, l.back.origin.y.0 + 6, 16, 16),
        MusicIcon::Back,
        if back_on { Palette::TEXT2 } else { Palette::TEXT3 },
    );
    if back_on {
        d.clickable(l.back);
    }
    d.icon(
        rect(l.fwd.origin.x.0 + 4, l.fwd.origin.y.0 + 6, 16, 16),
        MusicIcon::Forward,
        Palette::TEXT3,
    );
    let mut sep_x = rright(l.fwd) + 12;
    d.fill(rect(sep_x, ty + 11, 1, 22), Palette::DIVIDER);

    let fav = l.fav;
    let fav_hot = hover == Some(Hit::HomeFav);
    if fav_hot {
        d.fill_round(fav, 14, Palette::HOVER);
    }
    d.stroke_round(
        fav,
        14,
        1,
        if fav_hot { Palette::TEXT3 } else { Palette::BORDER },
    );
    d.icon(
        rect(fav.origin.x.0 + 14, fav.origin.y.0 + 7, 14, 14),
        MusicIcon::Heart,
        if fav_hot { Palette::TEXT } else { Palette::TEXT2 },
    );
    t_left(
        d,
        fav.origin.x.0 + 32,
        fav.origin.y.0,
        fav.w.0.saturating_sub(38),
        fav.h.0,
        "Favorites",
        if fav_hot { Palette::TEXT } else { Palette::TEXT2 },
        1,
        false,
    );
    d.clickable(fav);
    sep_x = rright(fav) + 12;
    d.fill(rect(sep_x, ty + 11, 1, 22), Palette::DIVIDER);

    let gb = l.grid_btn;
    if hover == Some(Hit::HomeGrid) {
        d.fill_round(gb, 7, Palette::HOVER);
    }
    d.icon(
        rect(gb.origin.x.0 + 5, gb.origin.y.0 + 5, 18, 18),
        MusicIcon::Grid,
        Palette::ACCENT,
    );
    d.clickable(gb);
    let lb = l.list_btn;
    if hover == Some(Hit::HomeList) {
        d.fill_round(lb, 7, Palette::HOVER);
    }
    d.icon(
        rect(lb.origin.x.0 + 5, lb.origin.y.0 + 5, 18, 18),
        MusicIcon::List,
        Palette::TEXT2,
    );
    d.clickable(lb);
    sep_x = rright(lb) + 12;
    d.fill(rect(sep_x, ty + 11, 1, 22), Palette::DIVIDER);

    if !l.compact {
        let af = l.artist_filter;
        d.icon(
            rect(af.origin.x.0 + 2, af.origin.y.0 + 11, 14, 14),
            MusicIcon::Funnel,
            Palette::TEXT3,
        );
        t_left(
            d,
            af.origin.x.0 + 22,
            af.origin.y.0,
            af.w.0.saturating_sub(22),
            af.h.0,
            "Album Artist",
            Palette::TEXT2,
            1,
            false,
        );
        sep_x = rright(af) + 8;
        d.fill(rect(sep_x, ty + 11, 1, 22), Palette::DIVIDER);
        let ad = l.add_filter;
        d.stroke_round(ad, 14, 1, Palette::BORDER);
        let pcx = i32::from(ad.origin.x.0) + 16;
        let pcy = i32::from(ad.origin.y.0) + 14;
        d.ring(pcx, pcy, 7, 1, Palette::TEXT2);
        d.icon(
            rect((pcx - 4) as u16, (pcy - 4) as u16, 8, 8),
            MusicIcon::Plus,
            Palette::TEXT2,
        );
        t_left(
            d,
            ad.origin.x.0 + 30,
            ad.origin.y.0,
            ad.w.0.saturating_sub(34),
            ad.h.0,
            "Add filter",
            Palette::TEXT2,
            1,
            false,
        );
    }

    let stats = library_stats_text();
    t_right(
        d,
        l.stats.origin.x.0,
        l.stats.origin.y.0,
        l.stats.w.0,
        l.stats.h.0,
        stats.as_str(),
        Palette::TEXT3,
        1,
        false,
    );

    // ---- 专辑网格：5 列方形封面 + 标题 + 艺人，支持滚轮滚动 ----
    // 与可视区相交就画（顶部/底部被裁的卡不再整张跳过），外层 scissor 保证文字/封面不溢出。
    let view = l.view;
    let ids = all_albums();
    let scroll = m.scroll();
    let vtop = i32::from(view.origin.y.0);
    let vbot = i32::from(rbottom(view));
    d.set_scissor(view);
    d.set_clip(view);
    let mut k = 0usize;
    while k < ids.len() {
        let id = ids.as_slice()[k];
        let (x, y) = home_card_pos(&l, k, scroll);
        let card_bottom = y + i32::from(l.cell_h);
        if card_bottom > vtop && y < vbot {
            let a: &Album = Music::album(id);
            let hit = Hit::AlbumCard(id);
            let hot = hover == Some(hit);
            draw_cover_at(
                d,
                i32::from(x),
                y,
                i32::from(l.cell_w),
                i32::from(l.art_h),
                a.cover,
                6,
                Some((view, 0)),
            );
            if hot {
                let cy0 = y.max(0) as u16;
                let cy1 = (y + i32::from(l.art_h)).max(0) as u16;
                if cy1 > cy0 {
                    d.stroke_round(
                        rect(x, cy0, l.cell_w, cy1 - cy0),
                        if y >= 0 { 6 } else { 0 },
                        2,
                        Palette::ACCENT,
                    );
                }
            }
            let text_y = y + i32::from(l.art_h);
            if text_y >= 0 {
                t_left(
                    d,
                    x,
                    text_y as u16 + 10,
                    l.cell_w,
                    18,
                    a.title,
                    if hot { Palette::ACCENT } else { Palette::TEXT },
                    1,
                    true,
                );
                t_left(
                    d,
                    x,
                    text_y as u16 + 29,
                    l.cell_w,
                    16,
                    Music::artist_name(a.artist),
                    if hot { Palette::TEXT2 } else { Palette::TEXT3 },
                    1,
                    false,
                );
            }
            let ctop = y.max(vtop).max(0) as u16;
            let cbot = card_bottom.min(vbot).max(0) as u16;
            if cbot > ctop {
                d.clickable(rect(x, ctop, l.cell_w, cbot - ctop));
            }
        }
        k += 1;
    }
    d.clear_clip();
    d.clear_scissor();
}

// ---- 专辑 ----

fn all_albums() -> IdList {
    let mut out = IdList::new();
    let mut i = 0u8;
    while usize::from(i) < ALBUM_COUNT {
        out.push(i);
        i += 1;
    }
    out
}

fn paint_albums(d: &mut dyn MusicDraw, m: &Music, f: &Frame, hover: Option<Hit>) {
    let h = header_rect(f);
    let on = m.hires_only();
    let count = if on { Music::hires_album_ids().len() } else { ALBUM_COUNT };
    let mut nb = [0u8; 8];
    let sub = Txt::new()
        .push(fmt_u16(count as u16, &mut nb))
        .push(" 张专辑 · 点击封面查看曲目");
    paint_standard_header(d, f, "专辑", sub.as_str(), false, hover);
    let fr = rect(rright(h).saturating_sub(96), h.origin.y.0 + 6, 96, 28);
    let fhot = hover == Some(Hit::HiresFilter);
    d.fill_round(fr, 9, if on { Palette::ACCENT_SOFT } else if fhot { Palette::CARD2 } else { Palette::CHIP });
    d.stroke_round(fr, 9, 1, if on || fhot { Palette::ACCENT_DIM } else { Palette::BORDER });
    t_center(d, fr.origin.x.0, fr.origin.y.0, fr.w.0, fr.h.0, "仅 24-bit", if on { Palette::ACCENT } else { Palette::TEXT2 }, 1, true);
    d.clickable(fr);

    let ids = if on { Music::hires_album_ids() } else { all_albums() };
    let g = album_grid(f);
    let view = view_rect(f, Page::Albums);
    let vtop = i32::from(view.origin.y.0);
    let vbot = i32::from(rbottom(view));
    d.set_clip(view);
    let mut i = 0usize;
    while i < ids.len() {
        let (x, y) = grid_pos(f, view, &g, i, m.scroll());
        if y >= 0 && y < vbot && y + i32::from(g.h) > vtop {
            let id = ids.as_slice()[i];
            let a: &Album = Music::album(id);
            let art = rect(x, y as u16, g.w, g.art_h);
            let hit = Hit::AlbumCard(id);
            let hot = hover == Some(hit);
            let cur_album = m.current().map(|c| Music::track(c).album == id).unwrap_or(false);
            draw_cover(d, art, a.cover, 12, Some((view, 0)));
            if hot || cur_album {
                d.stroke_round(art, 12, if hot { 2 } else { 1 }, if hot { Palette::ACCENT } else { Palette::ACCENT_DIM });
            }
            let ty = y + i32::from(g.art_h);
            t_left(d, x, ty as u16 + 6, g.w, 17, a.title, if hot { Palette::ACCENT } else { Palette::TEXT }, 1, true);
            let mut yb = [0u8; 8];
            let ys = fmt_u16(a.year, &mut yb);
            let meta = Txt::new()
                .push(Music::artist_name(a.artist))
                .push(" · ")
                .push(ys);
            t_left(d, x, ty as u16 + 23, g.w, 14, meta.as_str(), Palette::TEXT3, 1, false);
            d.clickable(rect(x, y as u16, g.w, g.h));
        }
        i += 1;
    }
    d.clear_clip();
}

fn paint_album_detail(d: &mut dyn MusicDraw, m: &Music, f: &Frame, album: u8, hover: Option<Hit>) {
    let a: &Album = Music::album(album);
    let (cover, info_x, info_w, play, shuffle) = album_detail_layout(f);
    let clip = rect(f.main.origin.x.0, f.main.origin.y.0, f.main.w.0, f.main.h.0);
    draw_cover(d, cover, a.cover, 12, Some((clip, 0)));
    let iy = f.main.origin.y.0 + 14;
    t_left(d, info_x, iy, info_w, 34, a.title, Palette::TEXT, 2, true);
    t_left(d, info_x, iy + 34, info_w, 16, Music::artist_name(a.artist), Palette::TEXT2, 1, false);
    let tracks = Music::album_tracks(album);
    let mut total_ms = 0u32;
    let mut hi = false;
    let mut i = 0usize;
    while i < tracks.len() {
        let t: &Track = Music::track(tracks.as_slice()[i]);
        total_ms += t.dur_ms;
        if t.bits >= 24 {
            hi = true;
        }
        i += 1;
    }
    let mut yb = [0u8; 8];
    let ys = fmt_u16(a.year, &mut yb);
    let mut nb = [0u8; 8];
    let ns = fmt_u16(tracks.len() as u16, &mut nb);
    let mut tb = [0u8; 8];
    let ts = fmt_time(total_ms, &mut tb);
    let meta = Txt::new()
        .push(ys)
        .push(" · ")
        .push(Music::genre_name(a.genre))
        .push(" · ")
        .push(ns)
        .push(" 首 · ")
        .push(ts);
    let meta_w = if hi { info_w.saturating_sub(106) } else { info_w };
    t_left(d, info_x, iy + 54, meta_w, 14, meta.as_str(), Palette::TEXT3, 1, false);
    if hi {
        let chip = rect(rright(header_rect(f)).saturating_sub(96), iy + 53, 96, 16);
        d.fill_round(chip, 5, Palette::CHIP_ACTIVE);
        t_center(d, chip.origin.x.0, chip.origin.y.0, chip.w.0, chip.h.0, "24-bit Hi-Res", Palette::ACCENT, 1, true);
    }
    paint_pill_button(d, play, "全部播放", Some(MusicIcon::Play), hover == Some(Hit::PlayAll), true);
    d.clickable(play);
    paint_pill_button(d, shuffle, "随机播放", Some(MusicIcon::Shuffle), hover == Some(Hit::ShuffleAll), false);
    d.clickable(shuffle);

    let view = view_rect(f, Page::AlbumDetail(album));
    let cols = row_cols(rect(
        view.origin.x.0 + MAIN_PAD,
        view.origin.y.0,
        view.w.0.saturating_sub(MAIN_PAD * 2),
        ROW_H,
    ));
    draw_col_header(d, &cols, view.origin.y.0.saturating_sub(16));
    draw_track_rows(d, m, view, tracks.as_slice(), false, hover, m.scroll(), 0, None);
}

// ---- 艺人 ----

fn artist_initial(name: &str) -> &str {
    match name.char_indices().next() {
        Some((_, ch)) => &name[..ch.len_utf8()],
        None => "",
    }
}

fn paint_artists(d: &mut dyn MusicDraw, m: &Music, f: &Frame, hover: Option<Hit>) {
    paint_standard_header(d, f, "艺人", "7 位艺人 · 点击查看专辑与曲目", false, hover);
    let g = artist_grid(f);
    let view = view_rect(f, Page::Artists);
    let vtop = i32::from(view.origin.y.0);
    let vbot = i32::from(rbottom(view));
    d.set_clip(view);
    let mut i = 0usize;
    while i < ARTIST_COUNT {
        let (x, y) = grid_pos(f, view, &g, i, m.scroll());
        if y >= 0 && y < vbot && y + i32::from(g.h) > vtop {
            let r = rect(x, y as u16, g.w, g.h);
            let hit = Hit::ArtistCard(i as u8);
            let hot = hover == Some(hit);
            let sel = m.page() == Page::ArtistDetail(i as u8);
            d.fill_round(r, 12, if sel { Palette::ACCENT_SOFT } else if hot { Palette::CARD2 } else { Palette::CARD });
            d.stroke_round(r, 12, 1, if sel || hot { Palette::ACCENT_DIM } else { Palette::BORDER });
            let cv = mix_cover(i);
            let cx = i32::from(x) + 38;
            let cy = i32::from(y) + 38;
            d.circle(cx, cy, 22, 0xFF00_0000 | cv.bg2);
            d.ring(cx, cy, 22, 2, 0xFF00_0000 | cv.fg1);
            t_center(d, x + 16, y as u16 + 24, 44, 28, artist_initial(Music::artist_name(i as u8)), 0xFF00_0000 | cv.fg2, 2, true);
            let albums = Music::album_count_for_artist(i as u8);
            let song_n = Music::artist_tracks(i as u8).len();
            t_left(d, x + 70, y as u16 + 16, g.w.saturating_sub(78), 18, Music::artist_name(i as u8), if hot || sel { Palette::ACCENT } else { Palette::TEXT }, 1, true);
            let mut ab = [0u8; 8];
            let mut sb = [0u8; 8];
            let meta = Txt::new()
                .push(fmt_u16(albums as u16, &mut ab))
                .push(" 张专辑 · ")
                .push(fmt_u16(song_n as u16, &mut sb))
                .push(" 首曲目");
            t_left(d, x + 70, y as u16 + 36, g.w.saturating_sub(78), 16, meta.as_str(), Palette::TEXT3, 1, false);
            d.clickable(r);
        }
        i += 1;
    }
    d.clear_clip();
}

fn paint_artist_detail(d: &mut dyn MusicDraw, m: &Music, f: &Frame, artist: u8, hover: Option<Hit>) {
    let (avatar_box, info_x, info_w, play, shuffle) = artist_detail_layout(f);
    let cv = mix_cover(usize::from(artist));
    let cx = i32::from(avatar_box.origin.x.0) + 38;
    let cy = i32::from(avatar_box.origin.y.0) + 38;
    d.circle(cx, cy, 36, 0xFF00_0000 | cv.bg2);
    d.ring(cx, cy, 36, 3, 0xFF00_0000 | cv.fg1);
    t_center(d, avatar_box.origin.x.0 + 18, avatar_box.origin.y.0 + 24, 40, 28, artist_initial(Music::artist_name(artist)), 0xFF00_0000 | cv.fg2, 2, true);
    let iy = f.main.origin.y.0 + 10;
    t_left(d, info_x, iy, info_w, 34, Music::artist_name(artist), Palette::TEXT, 2, true);
    let albums = Music::artist_albums(artist);
    let songs = Music::artist_tracks(artist);
    let mut ab = [0u8; 8];
    let mut sb = [0u8; 8];
    let meta = Txt::new()
        .push(fmt_u16(albums.len() as u16, &mut ab))
        .push(" 张专辑 · ")
        .push(fmt_u16(songs.len() as u16, &mut sb))
        .push(" 首曲目");
    t_left(d, info_x, iy + 34, info_w, 16, meta.as_str(), Palette::TEXT2, 1, false);
    paint_pill_button(d, play, "全部播放", Some(MusicIcon::Play), hover == Some(Hit::PlayAll), true);
    d.clickable(play);
    paint_pill_button(d, shuffle, "随机播放", Some(MusicIcon::Shuffle), hover == Some(Hit::ShuffleAll), false);
    d.clickable(shuffle);

    let view = view_rect(f, Page::ArtistDetail(artist));
    d.set_clip(view);
    let area_x = f.main.origin.x.0 + MAIN_PAD;
    let area_w = f.main.w.0.saturating_sub(MAIN_PAD * 2);
    let base = i32::from(view.origin.y.0) - i32::from(m.scroll()) + 2;
    let mut y = base;
    if !albums.is_empty() {
        if y >= 0 {
            t_left(d, area_x, y as u16, area_w, 16, "专辑", Palette::TEXT3, 1, true);
        }
        let row_y = y + 20;
        let mut i = 0usize;
        while i < albums.len() {
            let aid = albums.as_slice()[i];
            let ax = area_x + (i as u16) * 128;
            if row_y >= 0 && ax + 112 <= rright(view) {
                let art = rect(ax, row_y as u16, 64, 64);
                let a: &Album = Music::album(aid);
                draw_cover(d, art, a.cover, 10, Some((view, 0)));
                let hit_a = Hit::AlbumCard(aid);
                let hot_a = hover == Some(hit_a);
                if hot_a {
                    d.stroke_round(art, 10, 2, Palette::ACCENT);
                }
                t_left(d, ax, row_y as u16 + 68, 112, 16, a.title, if hot_a { Palette::ACCENT } else { Palette::TEXT2 }, 1, false);
                d.clickable(rect(ax, row_y as u16, 112, 88));
            }
            i += 1;
        }
        y += 20 + 88 + 12;
    }
    if y >= 0 {
        t_left(d, area_x, y as u16, area_w, 16, "曲目", Palette::TEXT3, 1, true);
    }
    let rows_yoff: u16 = if albums.is_empty() { 22 } else { 142 };
    draw_track_rows(d, m, view, songs.as_slice(), false, hover, m.scroll(), rows_yoff, None);
}

// ---- 流派 ----

fn genre_sub(genre: u8) -> Txt {
    let albums = Music::album_count_for_genre(genre);
    let tracks = Music::genre_tracks(genre).len();
    let mut ab = [0u8; 8];
    let mut tb = [0u8; 8];
    Txt::new()
        .push(fmt_u16(albums as u16, &mut ab))
        .push(" 张专辑 · ")
        .push(fmt_u16(tracks as u16, &mut tb))
        .push(" 首曲目")
}

fn paint_genres(d: &mut dyn MusicDraw, m: &Music, f: &Frame, hover: Option<Hit>) {
    paint_standard_header(d, f, "流派", "7 种流派 · 点击查看曲目", false, hover);
    let g = genre_grid(f);
    let view = view_rect(f, Page::Genres);
    let vtop = i32::from(view.origin.y.0);
    let vbot = i32::from(rbottom(view));
    d.set_clip(view);
    let mut i = 0usize;
    while i < GENRE_COUNT {
        let (x, y) = grid_pos(f, view, &g, i, m.scroll());
        if y >= 0 && y < vbot && y + i32::from(g.h) > vtop {
            let r = rect(x, y as u16, g.w, g.h);
            let hit = Hit::GenreCard(i as u8);
            let hot = hover == Some(hit);
            let sel = m.page() == Page::GenreDetail(i as u8);
            d.fill_round(r, 10, if sel { Palette::ACCENT_SOFT } else if hot { Palette::CARD2 } else { Palette::CARD });
            d.stroke_round(r, 10, 1, if sel || hot { Palette::ACCENT_DIM } else { Palette::BORDER });
            let cv = mix_cover(i + 1);
            let dot = rect(x + 14, y as u16 + 16, 24, 24);
            d.fill_round(dot, 7, 0xFF00_0000 | cv.bg2);
            d.circle(i32::from(dot.origin.x.0) + 12, i32::from(dot.origin.y.0) + 12, 6, 0xFF00_0000 | cv.fg1);
            t_left(d, x + 50, y as u16 + 10, g.w.saturating_sub(58), 18, Music::genre_name(i as u8), if hot || sel { Palette::ACCENT } else { Palette::TEXT }, 1, true);
            let sub = genre_sub(i as u8);
            t_left(d, x + 50, y as u16 + 29, g.w.saturating_sub(58), 16, sub.as_str(), Palette::TEXT3, 1, false);
            d.clickable(r);
        }
        i += 1;
    }
    d.clear_clip();
}

// ---- 文件夹 ----

fn paint_folders(d: &mut dyn MusicDraw, m: &Music, f: &Frame, hover: Option<Hit>) {
    paint_standard_header(d, f, "文件夹", "按磁盘目录浏览本地曲库", false, hover);
    let view = view_rect(f, Page::Folders);
    let vtop = i32::from(view.origin.y.0);
    let vbot = i32::from(rbottom(view));
    d.set_clip(view);
    let mut i = 0usize;
    while i < FOLDER_COUNT {
        let (card, y) = folder_row_at(f, view, i, m.scroll());
        if y >= 0 && y < vbot && y + 56 > vtop {
            let hit = Hit::FolderCard(i as u8);
            let hot = hover == Some(hit);
            let sel = m.page() == Page::FolderDetail(i as u8);
            d.fill_round(card, 10, if sel { Palette::ACCENT_SOFT } else if hot { Palette::CARD2 } else { Palette::CARD });
            d.stroke_round(card, 10, 1, if sel || hot { Palette::ACCENT_DIM } else { Palette::BORDER });
            let tile = rect(card.origin.x.0 + 12, card.origin.y.0 + 10, 36, 36);
            d.fill_round(tile, 8, Palette::ACCENT_SOFT);
            d.icon(rect(tile.origin.x.0 + 10, tile.origin.y.0 + 10, 16, 16), MusicIcon::Folder, Palette::ACCENT);
            t_left(d, card.origin.x.0 + 60, card.origin.y.0 + 7, 300, 20, FOLDER_NAMES[i], if hot || sel { Palette::ACCENT } else { Palette::TEXT }, 1, true);
            t_left(d, card.origin.x.0 + 60, card.origin.y.0 + 28, card.w.0.saturating_sub(150), 18, FOLDER_PATHS[i], Palette::TEXT3, 1, false);
            let mut nb = [0u8; 8];
            let cnt = Txt::new()
                .push(fmt_u16(Music::folder_tracks(i as u8).len() as u16, &mut nb))
                .push(" 首曲目");
            t_right(d, rright(card).saturating_sub(100), card.origin.y.0, 88, card.h.0, cnt.as_str(), Palette::TEXT3, 1, false);
            d.clickable(card);
        }
        i += 1;
    }
    d.clear_clip();
}

// ---- 歌单 ----

fn playlist_sub(m: &Music, id: u8) -> Txt {
    let pl: &Playlist = Music::playlist(id);
    let n = m.playlist_tracks(id).len();
    let mut nb = [0u8; 8];
    let mut t = Txt::new()
        .push(fmt_u16(n as u16, &mut nb))
        .push(" 首曲目");
    if pl.smart != 0 {
        t = t.push(" · 自动生成");
    }
    t
}

fn paint_playlists(d: &mut dyn MusicDraw, m: &Music, f: &Frame, hover: Option<Hit>) {
    paint_standard_header(d, f, "歌单", "3 个普通歌单 · 3 个智能歌单（随播放记录更新）", false, hover);
    let g = playlist_grid(f);
    let view = view_rect(f, Page::Playlists);
    let vtop = i32::from(view.origin.y.0);
    let vbot = i32::from(rbottom(view));
    d.set_clip(view);
    let mut i = 0usize;
    while i < PLAYLIST_COUNT {
        let (x, y) = grid_pos(f, view, &g, i, m.scroll());
        if y >= 0 && y < vbot && y + i32::from(g.h) > vtop {
            let card = rect(x, y as u16, g.w, g.h);
            let pl: &Playlist = Music::playlist(i as u8);
            let hit = Hit::PlaylistCard(i as u8);
            let hot = hover == Some(hit);
            let sel = m.page() == Page::PlaylistDetail(i as u8);
            d.fill_round(card, 12, if sel { Palette::ACCENT_SOFT } else if hot { Palette::CARD2 } else { Palette::CARD });
            d.stroke_round(card, 12, 1, if sel || hot { Palette::ACCENT_DIM } else { Palette::BORDER });
            let mini = rect(x + 12, y as u16 + 13, 54, 54);
            draw_cover(d, mini, mix_cover(i + 1), 10, Some((view, 0)));
            let tx = x + 78;
            let tw = g.w.saturating_sub(90);
            t_left(d, tx, y as u16 + 10, tw, 18, pl.name, if hot || sel { Palette::ACCENT } else { Palette::TEXT }, 1, true);
            t_left(d, tx, y as u16 + 29, tw, 16, pl.desc, Palette::TEXT2, 1, false);
            let sub = playlist_sub(m, i as u8);
            t_left(d, tx, y as u16 + 48, tw, 16, sub.as_str(), Palette::TEXT3, 1, false);
            if pl.smart != 0 {
                let badge = rect(rright(card).saturating_sub(58), y as u16 + 10, 48, 16);
                d.fill_round(badge, 6, Palette::CHIP_ACTIVE);
                t_center(d, badge.origin.x.0, badge.origin.y.0, badge.w.0, badge.h.0, "智能", Palette::ACCENT, 1, true);
            }
            d.clickable(card);
        }
        i += 1;
    }
    d.clear_clip();
}

fn paint_playlist_detail(d: &mut dyn MusicDraw, m: &Music, f: &Frame, id: u8, hover: Option<Hit>) {
    let pl: &Playlist = Music::playlist(id);
    let (panel, cover, play, shuffle) = playlist_detail_layout(f);
    let clip = rect(f.main.origin.x.0, f.main.origin.y.0, f.main.w.0, f.main.h.0);
    d.fill_round(panel, 14, 0xFF_13_21_1B);
    d.stroke_round(panel, 14, 1, Palette::BORDER);
    draw_cover(d, cover, mix_cover(usize::from(id) + 1), 10, Some((clip, 0)));
    let tx = rright(cover).saturating_add(14);
    let tw = shuffle.origin.x.0.saturating_sub(12).saturating_sub(tx);
    let py = panel.origin.y.0;
    t_left(d, tx, py + 10, tw, 28, pl.name, Palette::TEXT, 2, true);
    t_left(d, tx, py + 42, tw, 14, pl.desc, Palette::TEXT2, 1, false);
    let sub = playlist_sub(m, id);
    t_left(d, tx, py + 59, tw, 14, sub.as_str(), Palette::TEXT3, 1, false);
    paint_pill_button(d, play, "全部播放", Some(MusicIcon::Play), hover == Some(Hit::PlayAll), true);
    d.clickable(play);
    paint_pill_button(d, shuffle, "随机播放", Some(MusicIcon::Shuffle), hover == Some(Hit::ShuffleAll), false);
    d.clickable(shuffle);

    let rows = m.playlist_tracks(id);
    let view = view_rect(f, Page::PlaylistDetail(id));
    if rows.is_empty() {
        draw_empty_state(d, view, MusicIcon::Music, "歌单还是空的", "从曲目中点击心形或使用「全部播放」");
        return;
    }
    draw_track_rows(d, m, view, rows.as_slice(), false, hover, m.scroll(), 0, Some(view.origin.y.0.saturating_sub(16)));
}

// ---- 搜索 ----

fn paint_search(d: &mut dyn MusicDraw, m: &Music, f: &Frame, hover: Option<Hit>) {
    let h = header_rect(f);
    let hx = h.origin.x.0;
    let hy = h.origin.y.0;
    let q = m.search_text();
    t_left(d, hx, hy, 140, 34, "搜索", Palette::TEXT, 2, true);
    if q.is_empty() {
        t_left(d, hx, hy + 36, h.w.0, 14, "输入关键词搜索曲目、专辑与艺人", Palette::TEXT2, 1, false);
    } else {
        let s = Txt::new().push("“").push(q).push("” 的搜索结果");
        t_left(d, hx, hy + 36, h.w.0, 14, s.as_str(), Palette::TEXT2, 1, false);
    }
    let view = view_rect(f, Page::Search);
    if q.is_empty() {
        draw_empty_state(d, view, MusicIcon::Search, "搜索你的资料库", "点击顶部搜索框输入关键词，按 Esc 返回");
        return;
    }
    let sl = search_layout(m, f);
    if sl.tracks.is_empty() && sl.albums.is_empty() && sl.artists.is_empty() {
        draw_empty_state(d, view, MusicIcon::Search, "没有找到匹配内容", "换一个关键词试试");
        return;
    }
    let vtop = i32::from(view.origin.y.0);
    let vbot = i32::from(rbottom(view));
    d.set_clip(view);
    let area_x = f.main.origin.x.0 + MAIN_PAD;
    let area_w = f.main.w.0.saturating_sub(MAIN_PAD * 2);
    let cols = row_cols(rect(area_x, view.origin.y.0, area_w, ROW_H));

    if !sl.tracks.is_empty() {
        if sl.tracks_header_y >= vtop && sl.tracks_header_y < vbot {
            t_left(d, area_x, sl.tracks_header_y as u16, area_w, 18, "曲目", Palette::TEXT3, 1, true);
        }
        let mut i = 0usize;
        while i < sl.tracks.len() {
            let id = sl.tracks.as_slice()[i];
            let y = sl.tracks_y + (i as i32) * i32::from(ROW_H);
            if y >= vtop && y < vbot && y >= 0 {
                let row = rect(area_x, y as u16, area_w, ROW_H);
                let t: &Track = Music::track(id);
                let hit = Hit::Track(id);
                let like_hit = Hit::LikeTrack(id);
                let hot = hover == Some(hit) || hover == Some(like_hit);
                let is_cur = m.current() == Some(id);
                if is_cur {
                    d.fill_round(rect(row.origin.x.0, row.origin.y.0, row.w.0, ROW_H - 2), 8, Palette::ROW_CURRENT);
                } else if hot {
                    d.fill_round(rect(row.origin.x.0, row.origin.y.0, row.w.0, ROW_H - 2), 8, Palette::HOVER);
                }
                let yy = row.origin.y.0;
                t_left(d, cols.title_x, yy, cols.title_w, ROW_H, t.title, if is_cur { Palette::ACCENT } else { Palette::TEXT }, 1, true);
                t_left(d, cols.artist_x, yy, cols.artist_w, ROW_H, Music::artist_name(t.artist), Palette::TEXT2, 1, false);
                t_left(d, cols.album_x, yy, cols.album_w, ROW_H, Music::album(t.album).title, Palette::TEXT3, 1, false);
                let mut db = [0u8; 8];
                let ds = fmt_time(t.dur_ms, &mut db);
                t_center(d, cols.dur_x, yy, cols.dur_w, ROW_H, ds, Palette::TEXT2, 1, false);
                let liked = m.is_liked(id);
                let lr = rect(cols.like_x, row.origin.y.0 + 5, 22, 20);
                let lhot = hover == Some(like_hit);
                if lhot {
                    d.fill_round(lr, 8, Palette::HOVER);
                }
                d.icon(
                    rect(lr.origin.x.0 + 3, lr.origin.y.0 + 2, 16, 16),
                    if liked { MusicIcon::HeartFilled } else { MusicIcon::Heart },
                    if liked { Palette::ACCENT } else if lhot { Palette::TEXT } else { Palette::TEXT3 },
                );
                d.clickable(row);
                d.clickable(lr);
            }
            i += 1;
        }
    }
    if !sl.albums.is_empty() {
        if sl.albums_header_y >= vtop && sl.albums_header_y < vbot {
            t_left(d, area_x, sl.albums_header_y as u16, area_w, 18, "专辑", Palette::TEXT3, 1, true);
        }
        let mut i = 0usize;
        while i < sl.albums.len() {
            let id = sl.albums.as_slice()[i];
            let y = sl.albums_y + (i as i32) * 44;
            if y >= vtop && y < vbot && y >= 0 {
                let row = rect(area_x, y as u16, area_w, 42);
                let hit = Hit::AlbumCard(id);
                let hot = hover == Some(hit);
                if hot {
                    d.fill_round(row, 8, Palette::HOVER);
                }
                let a: &Album = Music::album(id);
                let cover = rect(row.origin.x.0 + 4, row.origin.y.0 + 5, 32, 32);
                draw_cover(d, cover, a.cover, 6, Some((view, 0)));
                t_left(d, row.origin.x.0 + 46, row.origin.y.0 + 4, row.w.0.saturating_sub(52), 18, a.title, if hot { Palette::ACCENT } else { Palette::TEXT }, 1, true);
                let mut yb = [0u8; 8];
                let ys = fmt_u16(a.year, &mut yb);
                let meta = Txt::new().push(Music::artist_name(a.artist)).push(" · ").push(ys);
                t_left(d, row.origin.x.0 + 46, row.origin.y.0 + 22, row.w.0.saturating_sub(52), 14, meta.as_str(), Palette::TEXT3, 1, false);
                d.clickable(row);
            }
            i += 1;
        }
    }
    if !sl.artists.is_empty() {
        if sl.artists_header_y >= vtop && sl.artists_header_y < vbot {
            t_left(d, area_x, sl.artists_header_y as u16, area_w, 18, "艺人", Palette::TEXT3, 1, true);
        }
        let mut i = 0usize;
        while i < sl.artists.len() {
            let id = sl.artists.as_slice()[i];
            let y = sl.artists_y + (i as i32) * 40;
            if y >= vtop && y < vbot && y >= 0 {
                let row = rect(area_x, y as u16, area_w, 38);
                let hit = Hit::ArtistCard(id);
                let hot = hover == Some(hit);
                if hot {
                    d.fill_round(row, 8, Palette::HOVER);
                }
                let cv = mix_cover(usize::from(id));
                let av = rect(row.origin.x.0 + 4, row.origin.y.0 + 5, 28, 28);
                d.circle(i32::from(av.origin.x.0) + 14, i32::from(av.origin.y.0) + 14, 14, 0xFF00_0000 | cv.bg2);
                t_center(d, av.origin.x.0, av.origin.y.0, 28, 28, artist_initial(Music::artist_name(id)), 0xFF00_0000 | cv.fg2, 1, true);
                t_left(d, row.origin.x.0 + 42, row.origin.y.0, row.w.0.saturating_sub(48), row.h.0, Music::artist_name(id), if hot { Palette::ACCENT } else { Palette::TEXT }, 1, true);
                d.clickable(row);
            }
            i += 1;
        }
    }
    d.clear_clip();
}

// ---- 音频设置 ----

fn paint_toggle(d: &mut dyn MusicDraw, tg: Rect, on: bool, hot: bool) {
    d.fill_round(tg, 11, if on { Palette::ACCENT } else if hot { Palette::CARD2 } else { Palette::CHIP });
    d.stroke_round(tg, 11, 1, if on { Palette::ACCENT } else { Palette::BORDER });
    let kx = if on {
        i32::from(rright(tg)) - 11
    } else {
        i32::from(tg.origin.x.0) + 11
    };
    d.circle(kx, i32::from(tg.origin.y.0) + 11, 7, if on { Palette::DARK } else { Palette::TEXT2 });
}

fn paint_settings(d: &mut dyn MusicDraw, m: &Music, f: &Frame, hover: Option<Hit>) {
    let l = settings_layout(m, f);
    let body_clip = f.body;
    d.set_clip(body_clip);
    let x = f.main.origin.x.0 + MAIN_PAD;
    let inner_w = f.main.w.0.saturating_sub(MAIN_PAD * 2);
    let yo = l.yoff;
    let card_right = x + inner_w;

    // 标题与模拟徽标
    if let Some(tr) = shifted_rect(x, yo, inner_w.saturating_sub(190), 34) {
        t_left(d, x, tr.origin.y.0, inner_w.saturating_sub(190), 34, "音频设置", Palette::TEXT, 2, true);
    }
    if let Some(sr) = shifted_rect(x, yo + 36, inner_w.saturating_sub(190), 14) {
        t_left(d, x, sr.origin.y.0, inner_w.saturating_sub(190), 14, "选择输出设备与解码方式，曲目直通设备不经过系统混音", Palette::TEXT2, 1, false);
    }
    if let Some(br) = shifted_rect(card_right.saturating_sub(176), yo + 8, 176, 24) {
        d.fill_round(br, 8, Palette::CHIP_ACTIVE);
        t_center(d, br.origin.x.0, br.origin.y.0, br.w.0, br.h.0, "会话内模拟 · 未接声卡", Palette::ACCENT, 1, true);
    }

    // 资料库卡片
    let py = yo + i32::from(SET_PROFILE_Y);
    if let Some(pr) = shifted_rect(x, py, inner_w, SET_PROFILE_H) {
        d.fill_round(pr, 12, Palette::CARD);
        d.stroke_round(pr, 12, 1, Palette::BORDER);
        let cy = py + i32::from(SET_PROFILE_H) / 2;
        let ax = i32::from(x) + 26;
        let ay = cy - 15;
        if ay >= 0 {
            d.circle(ax, cy, 15, Palette::ACCENT);
            t_center(d, x + 11, (cy - 10).max(0) as u16, 30, 20, "A", Palette::DARK, 1, true);
            t_left(d, x + 52, (cy - 17).max(0) as u16, inner_w.saturating_sub(200), 18, "Alex", Palette::TEXT, 1, true);
            t_left(d, x + 52, (cy + 1).max(0) as u16, inner_w.saturating_sub(200), 14, "本地资料库 · 20 首曲目 · 11 张专辑", Palette::TEXT2, 1, false);
        }
        let chip = rect(rright(pr).saturating_sub(122), pr.origin.y.0 + pr.h.0.saturating_sub(20) / 2, 110, 16);
        d.fill_round(chip, 6, Palette::CHIP);
        t_center(d, chip.origin.x.0, chip.origin.y.0, chip.w.0, chip.h.0, "离线演示曲库", Palette::TEXT3, 1, false);
    }

    // 输出设备
    if let Some(hr) = shifted_rect(x, yo + i32::from(SET_DEV_HDR_Y), inner_w, 18) {
        t_left(d, x, hr.origin.y.0, inner_w, 18, "输出设备", Palette::TEXT, 1, true);
        t_right(d, x, hr.origin.y.0 + 2, inner_w, 16, "点击选择，设置立即生效", Palette::TEXT3, 1, false);
    }
    let gap = 12u16;
    let dev_w = inner_w.saturating_sub(gap) / 2;
    let mut i = 0usize;
    while i < 4 {
        let dev = i as u8;
        if let Some(r) = l.dev_card[i] {
            let selected = m.dac_device() == dev;
            let hit = Hit::Device(dev);
            let hot = hover == Some(hit);
            let y = yo + i32::from(SET_DEV_Y) + i32::from((i as u16) / 2) * i32::from(SET_DEV_STEP);
            let x0 = x + ((i as u16) % 2) * (dev_w + gap);
            d.fill_round(r, 12, if selected { Palette::ACCENT_SOFT } else if hot { Palette::CARD2 } else { Palette::CARD });
            d.stroke_round(r, 12, if selected { 2 } else { 1 }, if selected { Palette::ACCENT } else if hot { Palette::ACCENT_DIM } else { Palette::BORDER });
            let rx = i32::from(x0) + 22;
            let ry = y + 24;
            if ry >= 0 {
                d.ring(rx, ry, 8, 2, if selected { Palette::ACCENT } else { Palette::TEXT3 });
                if selected {
                    d.circle(rx, ry, 4, Palette::ACCENT);
                }
                t_left(d, x0 + 40, (y + 10).max(0) as u16, dev_w.saturating_sub(46), 18, DAC_NAMES[i], if selected { Palette::ACCENT } else { Palette::TEXT }, 1, true);
                t_left(d, x0 + 40, (y + 30).max(0) as u16, dev_w.saturating_sub(46), 16, DAC_SUBS[i], Palette::TEXT3, 1, false);
                let sp = if selected { Palette::ACCENT } else { Palette::TEXT3 };
                t_right(d, rright(r).saturating_sub(114), (y + 10).max(0) as u16, 104, 16, DAC_SPECS[i], sp, 1, false);
            }
            d.clickable(r);
        }
        i += 1;
    }

    // 音频输出
    if let Some(hr) = shifted_rect(x, yo + i32::from(SET_OUT_HDR_Y), inner_w, 18) {
        t_left(d, x, hr.origin.y.0, inner_w, 18, "音频输出", Palette::TEXT, 1, true);
    }
    let out_y = yo + i32::from(SET_OUT_Y);
    if let Some(card) = l.out_card {
        d.fill_round(card, 12, Palette::CARD);
        d.stroke_round(card, 12, 1, Palette::BORDER);
        let rx = x + 14;
        let rw = inner_w.saturating_sub(28);
        if out_y + 36 > 0 {
            let yy0 = (out_y + 12).max(0) as u16;
            t_left(d, rx, yy0.saturating_sub(2), rw.saturating_sub(90), 18, "独占模式 (Exclusive)", Palette::TEXT, 1, true);
            t_left(d, rx, yy0.saturating_add(16), rw.saturating_sub(90), 14, "直接接管输出设备，阻止其他应用混音", Palette::TEXT3, 1, false);
        }
        if let Some(tg) = l.excl_toggle {
            paint_toggle(d, tg, m.exclusive(), hover == Some(Hit::Exclusive));
            d.clickable(tg);
        }
        if out_y + 76 > 0 {
            let yy1 = (out_y + 52).max(0) as u16;
            t_left(d, rx, yy1.saturating_sub(2), rw.saturating_sub(90), 18, "DSD over PCM (DoP)", Palette::TEXT, 1, true);
            t_left(d, rx, yy1.saturating_add(16), rw.saturating_sub(90), 14, "以 PCM 封装传输 DSD64 / DSD128 码流", Palette::TEXT3, 1, false);
        }
        if let Some(tg) = l.dsd_toggle {
            paint_toggle(d, tg, m.dsd_dop(), hover == Some(Hit::DsdDop));
            d.clickable(tg);
        }
        if out_y + 122 > 0 {
            let yy2 = (out_y + 94).max(0) as u16;
            t_left(d, rx, yy2, rw.saturating_sub(230), 18, "解码质量", Palette::TEXT, 1, true);
            t_left(d, rx, yy2.saturating_add(18), rw.saturating_sub(230), 14, "自动按设备能力选择位深与采样率", Palette::TEXT3, 1, false);
        }
        let seg_w = 208u16;
        let seg_x = card_right.saturating_sub(14 + seg_w);
        let seg_y = out_y + 96;
        if let Some(sr) = shifted_rect(seg_x, seg_y, seg_w, 28) {
            d.fill_round(sr, 8, Palette::CHIP);
            let ow = seg_w / 4;
            let mut k = 0usize;
            while k < 4 {
                if let Some(opt) = l.qual_opts[k] {
                    let on = m.quality() == k as u8;
                    let hot = hover == Some(Hit::Quality(k as u8));
                    if on {
                        let ox = seg_x + (k as u16) * ow;
                        let w = if k == 3 { seg_w - ow * 3 } else { ow };
                        if let Some(or) = shifted_rect(ox, seg_y, w, 28) {
                            d.fill_round(or, 7, Palette::ACCENT);
                            t_center(d, or.origin.x.0, or.origin.y.0, or.w.0, or.h.0, QUALITY_NAMES[k], Palette::DARK, 1, true);
                        }
                    } else {
                        if hot {
                            d.fill_round(opt, 7, 0xFF_1B_2A_22);
                        }
                        t_center(d, opt.origin.x.0, opt.origin.y.0, opt.w.0, opt.h.0, QUALITY_NAMES[k], if hot { Palette::TEXT } else { Palette::TEXT2 }, 1, false);
                    }
                    d.clickable(opt);
                }
                k += 1;
            }
        }
    }

    // 设备测试与状态
    if let Some(hr) = shifted_rect(x, yo + i32::from(SET_TEST_HDR_Y), inner_w, 18) {
        t_left(d, x, hr.origin.y.0, inner_w, 18, "设备测试与状态", Palette::TEXT, 1, true);
    }
    let test_y = yo + i32::from(SET_TEST_Y);
    if let Some(card) = l.test_card {
        d.fill_round(card, 12, Palette::CARD);
        d.stroke_round(card, 12, 1, Palette::BORDER);
        let rx = x + 14;
        let rw = inner_w.saturating_sub(28);
        let dev = DAC_NAMES[usize::from(m.dac_device()).min(DAC_NAMES.len() - 1)];
        let spec = DAC_SPECS[usize::from(m.dac_device()).min(DAC_SPECS.len() - 1)];
        // 行 1 位完美路径
        if test_y + 38 > 0 {
            let yy = (test_y + 12).max(0) as u16;
            t_left(d, rx, yy, 130, 24, "位完美路径", Palette::TEXT2, 1, false);
            if let Some(id) = m.current() {
                let q = quality_text(Music::track(id));
                let val = Txt::new().push(dev).push(" ← ").push(q.as_str());
                t_right(d, rx + 140, yy, rw.saturating_sub(146), 24, val.as_str(), Palette::ACCENT, 1, false);
            } else {
                t_right(d, rx + 140, yy, rw.saturating_sub(146), 24, "当前无播放", Palette::TEXT3, 1, false);
            }
        }
        // 行 2 输出设备
        if test_y + 66 > 0 {
            let yy = (test_y + 40).max(0) as u16;
            t_left(d, rx, yy, 130, 24, "输出设备", Palette::TEXT2, 1, false);
            let val = Txt::new().push(dev).push(" · ").push(spec);
            t_right(d, rx + 140, yy, rw.saturating_sub(146), 24, val.as_str(), Palette::TEXT, 1, false);
        }
        // 行 3 DSD
        if test_y + 94 > 0 {
            let yy = (test_y + 68).max(0) as u16;
            t_left(d, rx, yy, 130, 24, "DSD 码流", Palette::TEXT2, 1, false);
            let (val, col) = if m.dsd_dop() {
                ("DSD64 · DoP 封装", Palette::TEXT)
            } else {
                ("关闭", Palette::TEXT3)
            };
            t_right(d, rx + 140, yy, rw.saturating_sub(146), 24, val, col, 1, false);
        }
        // 测试按钮与状态
        if let Some(btn) = l.test_btn {
            let hot = hover == Some(Hit::DacTest);
            let done = m.dac_test() != 0;
            d.fill_round(btn, 9, if hot { Palette::CARD2 } else { Palette::CHIP });
            d.stroke_round(btn, 9, 1, if hot || done { Palette::ACCENT_DIM } else { Palette::BORDER });
            d.icon(
                rect(btn.origin.x.0 + 12, btn.origin.y.0 + 8, 14, 14),
                if done { MusicIcon::Check } else { MusicIcon::Device },
                if done { Palette::ACCENT } else { Palette::TEXT2 },
            );
            t_left(d, btn.origin.x.0 + 32, btn.origin.y.0, btn.w.0.saturating_sub(36), btn.h.0, if done { "已测试" } else { "测试输出" }, Palette::TEXT, 1, true);
            d.clickable(btn);
        }
        if let Some(st) = shifted_rect(rx + 114, test_y + i32::from(SET_TEST_H) - 40, rw.saturating_sub(114), 22) {
            if m.dac_test() != 0 {
                let msg = Txt::new()
                    .push("测试音已发送到 ")
                    .push(dev)
                    .push("（会话内模拟，未接声卡）");
                t_left(d, st.origin.x.0, st.origin.y.0, st.w.0, st.h.0, msg.as_str(), Palette::ACCENT, 1, false);
            } else {
                t_left(d, st.origin.x.0, st.origin.y.0, st.w.0, st.h.0, "尚未测试输出", Palette::TEXT3, 1, false);
            }
        }
    }

    // 底部说明
    if let Some(fr) = shifted_rect(x, yo + i32::from(SET_FOOTER_Y), inner_w, 32) {
        t_left(
            d,
            x,
            fr.origin.y.0,
            inner_w,
            30,
            "说明：Aurora OS 尚无内核声卡子系统，播放进度、队列与音频设置只在会话内存中模拟，不发声、不落盘。",
            Palette::TEXT3,
            1,
            false,
        );
    }
    d.clear_clip();
}

// ---------------------------------------------------------------------------
// 整页歌词（Now Playing，非弹窗：与 tab 页一样整片切换）
// ---------------------------------------------------------------------------

/// 整页歌词布局：左侧大封面 + 标题 + 艺人胶囊 + 波形条，右侧多行歌词。
#[derive(Clone, Copy)]
pub(crate) struct LyricsPageL {
    pub page: Rect,
    pub title: Rect,
    pub cover: Rect,
    pub artist: Rect,
    pub wave: Rect,
    pub lyrics: Rect,
    /// 右上角折叠按钮（关闭歌词页）。
    pub collapse: Rect,
    /// 右栏底部的曲目信息区（原播放栏底条：格式/码率/路径/输出设备）。
    pub info: Rect,
    pub info_fmt: Rect,
    pub info_quality: Rect,
    pub info_path: Rect,
    pub info_output: Rect,
}

pub(crate) fn lyrics_page_layout(content: Rect) -> LyricsPageL {
    let f = frame_home(content);
    let py = f.c.origin.y.0;
    let ph = f.player.origin.y.0.saturating_sub(py);
    let page = rect(f.c.origin.x.0, py, f.c.w.0, ph);
    let split = (u32::from(page.w.0) * 50 / 100) as u16;
    let left_cx = page.origin.x.0 + split / 2;
    let cover_s = ((u32::from(page.w.0) * 28 / 100) as u16)
        .min((u32::from(page.h.0) * 58 / 100) as u16)
        .min(360)
        .max(160);
    let title_y = page.origin.y.0 + (u32::from(page.h.0) * 4 / 100) as u16;
    let cover_y = page.origin.y.0 + (u32::from(page.h.0) * 15 / 100) as u16;
    let cover = rect(
        left_cx.saturating_sub(cover_s / 2),
        cover_y,
        cover_s,
        cover_s,
    );
    let title = rect(
        page.origin.x.0 + 12,
        title_y,
        split.saturating_sub(24),
        26,
    );
    let gap = (u32::from(page.h.0) * 7 / 100) as u16;
    let pill_w = ((u32::from(page.w.0) * 19 / 100) as u16).clamp(140, 220);
    let pill_y = cover_y.saturating_add(cover_s).saturating_add(gap);
    let artist = rect(left_cx.saturating_sub(pill_w / 2), pill_y, pill_w, 22);
    let wave_h = 46u16.min(page.h.0 / 8);
    let wave_y = page
        .origin.y.0
        .saturating_add(page.h.0)
        .saturating_sub(wave_h)
        .saturating_sub(24);
    let wave = rect(
        page.origin.x.0 + 16,
        wave_y,
        split.saturating_sub(30),
        wave_h,
    );
    let lyrics_x = page.origin.x.0 + (u32::from(page.w.0) * 51 / 100) as u16;
    let lyrics_y = page.origin.y.0 + (u32::from(page.h.0) * 3 / 100) as u16;
    let lyrics_w = page.w.0.saturating_sub(lyrics_x.saturating_sub(page.origin.x.0) + 16);
    // 右栏底部信息区（对应参考图右下区域）：两行排布，上行为输出设备/格式/码率，下行为文件路径。
    let info_h = 44u16.min(page.h.0).max(36);
    let info_y = wave.origin.y.0.saturating_sub(10 + info_h);
    let info = rect(lyrics_x, info_y, lyrics_w, info_h);
    let oc_w = 132u16.min(info.w.0);
    // 输出设备胶囊放在最前（左），其后依次是格式胶囊和码率/采样率文本。
    let info_output = rect(info.origin.x.0, info.origin.y.0.saturating_add(2), oc_w, 20);
    let fmt_x = info_output.origin.x.0.saturating_add(oc_w).saturating_add(10);
    let info_fmt = rect(fmt_x, info.origin.y.0.saturating_add(3), 44, 18);
    let info_quality = rect(
        fmt_x.saturating_add(52),
        info.origin.y.0.saturating_add(3),
        rright(info).saturating_sub(fmt_x.saturating_add(52)),
        18,
    );
    let info_path = rect(
        info.origin.x.0,
        info.origin.y.0.saturating_add(25),
        info.w.0,
        16,
    );
    let lyrics_h = info
        .origin
        .y
        .0
        .saturating_sub(lyrics_y)
        .saturating_sub(8)
        .max(60)
        .min(page.h.0.saturating_sub(32));
    let lyrics = rect(lyrics_x, lyrics_y, lyrics_w, lyrics_h);
    let collapse_size = 36u16.min(page.w.0 / 8).max(28);
    let collapse = rect(
        page.origin.x.0
            .saturating_add(page.w.0)
            .saturating_sub(16 + collapse_size),
        page.origin.y.0.saturating_add(14),
        collapse_size,
        collapse_size,
    );
    LyricsPageL {
        page,
        title,
        cover,
        artist,
        wave,
        lyrics,
        collapse,
        info,
        info_fmt,
        info_quality,
        info_path,
        info_output,
    }
}

pub(crate) fn lyrics_wave_permille(area: Rect, x: u16) -> u16 {
    if area.w.0 == 0 {
        return 0;
    }
    let dx = x.saturating_sub(area.origin.x.0).min(area.w.0);
    ((u64::from(dx) * 1000) / u64::from(area.w.0)).min(1000) as u16
}

fn paint_lyrics_bg(d: &mut dyn MusicDraw, area: Rect) {
    const BANDS: u16 = 24;
    let mut i = 0u16;
    while i < BANDS {
        let t = (u32::from(i) * 255 / u32::from(BANDS - 1)) as u8;
        let col = mix_rgb(Palette::NOW_BG_TOP, Palette::NOW_BG_BOTTOM, t);
        let y = area.origin.y.0 + area.h.0 * i / BANDS;
        let y2 = area.origin.y.0 + area.h.0 * (i + 1) / BANDS;
        d.fill(rect(area.origin.x.0, y, area.w.0, y2.saturating_sub(y)), col);
        i += 1;
    }
    // 左上青色柔光渐变（设计图封面后的深青亮区）。
    let gx = area.origin.x.0 + area.w.0 * 15 / 100;
    let gy = area.origin.y.0 + area.h.0 * 12 / 100;
    let r = (u32::from(area.w.0) * 30 / 100) as i32;
    d.circle(gx as i32, gy as i32, r, 0x10_2F_9E_9A);
    d.circle(gx as i32, gy as i32, r * 3 / 4, 0x14_2F_9E_9A);
}

fn paint_lyrics_wave(d: &mut dyn MusicDraw, m: &Music, area: Rect, hot: bool) {
    if area.w.0 < 8 || area.h.0 < 8 {
        return;
    }
    let n = (usize::from(area.w.0) / 7).clamp(24, 84);
    let step = area.w.0 / n as u16;
    if step == 0 {
        return;
    }
    let bw = step.saturating_sub(3).clamp(2, 4);
    let dur = m.duration_ms();
    let permille: u32 = if dur == 0 {
        0
    } else {
        ((u64::from(m.pos_ms()) * 1000) / u64::from(dur)).min(1000) as u32
    };
    let phase = (m.pos_ms() / 140) as u32;
    let inner_h = area.h.0.saturating_sub(2).max(1);
    let cy = area.origin.y.0 + area.h.0 / 2;
    let dim = if hot {
        mix_rgb(Palette::NOW_WAVE_DIM, Palette::NOW_WAVE, 33)
    } else {
        Palette::NOW_WAVE_DIM
    };
    let lit = if hot { Palette::NOW_WAVE_HOT } else { Palette::NOW_WAVE };
    let mut i = 0usize;
    while i < n {
        let tri = {
            let v = (i as u32 * 37 + phase * 11) % 22;
            if v < 11 { v } else { 22 - v }
        };
        let env = if i * 10 < n * 3 {
            100u32
        } else {
            let k = (((i * 10 - n * 3) * 100) / (n * 7).max(1)) as u32;
            100u32.saturating_sub(k * 84 / 100)
        };
        let h = 3 + (u32::from(inner_h) * env / 100) * (38 + tri * 55 / 11) / 100;
        let h = h.min(u32::from(inner_h)).max(3) as u16;
        let x = area.origin.x.0 + (i as u16).saturating_mul(step) + step.saturating_sub(bw) / 2;
        let played = (i as u32) * 1000 <= permille * n as u32;
        d.fill_round(
            rect(x, cy.saturating_sub(h / 2), bw, h),
            (bw / 2).max(1),
            if played { lit } else { dim },
        );
        i += 1;
    }
    d.clickable(area);
}

fn paint_lyrics_info(d: &mut dyn MusicDraw, m: &Music, lp: &LyricsPageL, hover: Option<Hit>) {
    d.set_clip(lp.info);
    let out_hot = hover == Some(Hit::Top(PlayerHit::Output));
    if let Some(id) = m.current() {
        let t: &Track = Music::track(id);
        d.fill_round(lp.info_fmt, 5, Palette::CHIP_ACTIVE);
        t_center(
            d,
            lp.info_fmt.origin.x.0,
            lp.info_fmt.origin.y.0,
            lp.info_fmt.w.0,
            lp.info_fmt.h.0,
            t.format,
            Palette::ACCENT,
            1,
            true,
        );
        let qs = quality_text(t);
        t_left(
            d,
            lp.info_quality.origin.x.0,
            lp.info_quality.origin.y.0,
            lp.info_quality.w.0,
            lp.info_quality.h.0,
            qs.as_str(),
            Palette::TEXT2,
            1,
            false,
        );
        t_left(
            d,
            lp.info_path.origin.x.0,
            lp.info_path.origin.y.0,
            lp.info_path.w.0,
            lp.info_path.h.0,
            t.path,
            Palette::TEXT3,
            1,
            false,
        );
    } else {
        d.fill_round(lp.info_fmt, 5, Palette::CHIP);
        t_center(
            d,
            lp.info_fmt.origin.x.0,
            lp.info_fmt.origin.y.0,
            lp.info_fmt.w.0,
            lp.info_fmt.h.0,
            "--",
            Palette::TEXT3,
            1,
            true,
        );
        t_left(
            d,
            lp.info_quality.origin.x.0,
            lp.info_quality.origin.y.0,
            lp.info_quality.w.0,
            lp.info_quality.h.0,
            "无输出信号",
            Palette::TEXT3,
            1,
            false,
        );
    }
    let oc = lp.info_output;
    d.fill_round(oc, 4, if out_hot { Palette::CARD2 } else { Palette::CHIP });
    d.stroke_round(oc, 4, 1, if m.exclusive() { Palette::ACCENT_DIM } else { Palette::BORDER });
    let dev = DAC_NAMES[usize::from(m.dac_device()).min(DAC_NAMES.len() - 1)];
    let os = Txt::new()
        .push(dev)
        .push(if m.exclusive() { " · 位完美" } else { " · 共享" });
    t_center(
        d,
        oc.origin.x.0 + 4,
        oc.origin.y.0,
        oc.w.0.saturating_sub(8),
        oc.h.0,
        os.as_str(),
        Palette::TEXT,
        1,
        false,
    );
    d.clickable(oc);
    d.clear_clip();
}

fn paint_lyrics_page(d: &mut dyn MusicDraw, m: &Music, content: Rect, hover: Option<Hit>) {
    let lp = lyrics_page_layout(content);
    d.clear_clip();
    paint_lyrics_bg(d, lp.page);

    let cur = m.current();
    let title = match cur {
        Some(id) => Music::track(id).title,
        None => "未在播放",
    };
    t_center(
        d,
        lp.title.origin.x.0,
        lp.title.origin.y.0,
        lp.title.w.0,
        lp.title.h.0,
        title,
        Palette::NOW_TITLE,
        2,
        true,
    );

    // 左侧大封面：青色发光外圈 + 圆角封面。
    if let Some(id) = cur {
        let t = Music::track(id);
        let cw = lp.cover.w.0;
        // 多层低透明度圆角外扩叠出柔和青色光晕（不出现生硬的双层描边）。
        let layers: [(u16, u16, u32); 6] = [
            (34, 30, 0x0C),
            (28, 26, 0x10),
            (22, 21, 0x15),
            (16, 16, 0x1B),
            (10, 13, 0x22),
            (5, 11, 0x2A),
        ];
        let mut li = 0usize;
        while li < layers.len() {
            let (pad, rad, a) = layers[li];
            let lx = lp.cover.origin.x.0.saturating_sub(pad);
            let ly = lp.cover.origin.y.0.saturating_sub(pad);
            d.fill_round(
                rect(lx, ly, cw.saturating_add(pad * 2), cw.saturating_add(pad * 2)),
                rad,
                (a << 24) | 0x00_2F_9E_9A,
            );
            li += 1;
        }
        draw_cover(d, lp.cover, Music::album(t.album).cover, 10, None);
        d.stroke_round(
            rect(
                lp.cover.origin.x.0.saturating_sub(1),
                lp.cover.origin.y.0.saturating_sub(1),
                lp.cover.w.0.saturating_add(2),
                lp.cover.h.0.saturating_add(2),
            ),
            11,
            1,
            Palette::NOW_GLOW,
        );
        // 艺人胶囊。
        let label = Txt::new()
            .push("Artist: ")
            .push(Music::artist_name(t.artist));
        let tw = d.text_width(label.as_str(), 1, false);
        let pw = tw.saturating_add(24).min(lp.artist.w.0.max(1));
        let pill = rect(
            lp.artist
                .origin
                .x
                .0
                .saturating_add(lp.artist.w.0.saturating_sub(pw) / 2),
            lp.artist.origin.y.0,
            pw,
            lp.artist.h.0,
        );
        d.fill_round(pill, 4, Palette::NOW_PILL_BG);
        d.stroke_round(pill, 4, 1, 0x55_3F_8F_92);
        t_center(
            d,
            pill.origin.x.0,
            pill.origin.y.0,
            pill.w.0,
            pill.h.0,
            label.as_str(),
            Palette::NOW_PILL_TEXT,
            1,
            false,
        );
    } else {
        d.fill_round(lp.cover, 10, Palette::CARD);
        d.icon(
            rect(lp.cover.origin.x.0 + lp.cover.w.0 / 2 - 16, lp.cover.origin.y.0 + lp.cover.h.0 / 2 - 16, 32, 32),
            MusicIcon::Music,
            Palette::NOW_LYRIC,
        );
    }

    // 左侧底部波形进度条（可点击跳转）。
    paint_lyrics_wave(d, m, lp.wave, hover == Some(Hit::LyricsWave));

    // 右上角折叠按钮：向下角标，点击关闭整页歌词回到原页面；悬停提亮。
    let chot = hover == Some(Hit::LyricsCollapse);
    d.fill_round(lp.collapse, 10, if chot { Palette::NOW_BTN_HOVER } else { Palette::NOW_BTN_BG });
    d.stroke_round(lp.collapse, 10, 1, if chot { Palette::NOW_GLOW } else { 0x66_2F_6E_70 });
    let ccx = i32::from(lp.collapse.origin.x.0) + i32::from(lp.collapse.w.0) / 2;
    let ccy = i32::from(lp.collapse.origin.y.0) + i32::from(lp.collapse.h.0) / 2;
    let ccol = if chot { Palette::NOW_LYRIC_ACTIVE } else { Palette::NOW_PILL_TEXT };
    d.line(ccx - 7, ccy - 3, ccx, ccy + 4, 2, ccol);
    d.line(ccx, ccy + 4, ccx + 7, ccy - 3, 2, ccol);
    d.clickable(lp.collapse);

    // 右栏底部曲目信息（从播放栏底条移到歌词页右下区域）。
    paint_lyrics_info(d, m, &lp, hover);

    // 右侧歌词列表：当前行白色加粗，其余行灰色。
    let Some(lines) = m.current_lyrics() else {
        let cy = lp.lyrics.origin.y.0 + lp.lyrics.h.0 / 2;
        let cx = lp.lyrics.origin.x.0 + lp.lyrics.w.0 / 2;
        d.icon(
            rect(cx.saturating_sub(16), cy.saturating_sub(48), 32, 32),
            MusicIcon::Lyrics,
            Palette::NOW_LYRIC,
        );
        t_center(
            d,
            lp.lyrics.origin.x.0,
            cy.saturating_sub(8),
            lp.lyrics.w.0,
            18,
            "这首曲目没有同步歌词",
            Palette::NOW_LYRIC_ACTIVE,
            1,
            true,
        );
        t_center(
            d,
            lp.lyrics.origin.x.0,
            cy.saturating_add(12),
            lp.lyrics.w.0,
            16,
            "LRC / LRCLIB 抓取未在会话内实现",
            Palette::NOW_LYRIC,
            1,
            false,
        );
        return;
    };
    let active = m.lyrics_index();
    let row_h = ((u32::from(lp.lyrics.h.0) * 6) / 100).clamp(28, 34) as u16;
    let mut y = lp.lyrics.origin.y.0;
    let mut i = 0usize;
    while i < lines.len() {
        if y >= rbottom(lp.lyrics) {
            break;
        }
        let l: &LyricLine = &lines[i];
        if i == active {
            t_left(
                d,
                lp.lyrics.origin.x.0,
                y,
                lp.lyrics.w.0,
                row_h,
                l.text,
                Palette::NOW_LYRIC_ACTIVE,
                1,
                true,
            );
        } else {
            t_left(
                d,
                lp.lyrics.origin.x.0,
                y,
                lp.lyrics.w.0,
                row_h,
                l.text,
                Palette::NOW_LYRIC,
                1,
                false,
            );
        }
        y = y.saturating_add(row_h);
        i += 1;
    }
}

// ---------------------------------------------------------------------------
// 最小化迷你播放器与桌面歌词悬浮条
// ---------------------------------------------------------------------------

/// 迷你播放器卡片内的命中项（Restore/Queue 由桌面层处理窗口恢复）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MiniHit {
    Restore,
    Queue,
    Like,
    Prev,
    PlayPause,
    Next,
    DesktopLyrics,
    Seek,
}

#[derive(Clone, Copy)]
pub(crate) struct MiniL {
    pub card: Rect,
    pub cover: Rect,
    pub title: Rect,
    pub artist: Rect,
    pub restore: Rect,
    pub queue: Rect,
    pub seek: Rect,
    pub elapsed: Rect,
    pub duration: Rect,
    pub like: Rect,
    pub prev: Rect,
    pub play: Rect,
    pub next: Rect,
    pub dlyrics: Rect,
}

pub(crate) fn mini_layout(area: Rect) -> MiniL {
    let x = area.origin.x.0;
    let y = area.origin.y.0;
    let w = area.w.0;
    let h = area.h.0;
    let cover = rect(x + 14, y + 14, 52, 52);
    let title = rect(x + 78, y + 12, w.saturating_sub(78 + 50), 26);
    let artist = rect(x + 78, y + 39, w.saturating_sub(78 + 50), 16);
    let restore = rect(x + w.saturating_sub(38), y + 14, 24, 24);
    let queue = rect(x + w.saturating_sub(38), y + 44, 24, 24);
    let seek = rect(x + 14, y + 78, w.saturating_sub(28), 20);
    let elapsed = rect(x + 14, y + 97, 42, 14);
    let duration = rect(x + w.saturating_sub(14 + 42), y + 97, 42, 14);
    let play = rect(x + w / 2 - 22, y + 116, 44, 44);
    let prev = rect(play.origin.x.0.saturating_sub(48), y + 122, 32, 32);
    let next = rect(play.origin.x.0 + 44 + 4, y + 122, 32, 32);
    let like = rect(x + 40, y + 124, 28, 28);
    let dlyrics = rect(x + w.saturating_sub(40 + 28), y + 124, 28, 28);
    let _ = h;
    MiniL {
        card: area,
        cover,
        title,
        artist,
        restore,
        queue,
        seek,
        elapsed,
        duration,
        like,
        prev,
        play,
        next,
        dlyrics,
    }
}

/// 迷你播放器命中项对应的卡片内矩形（供桌面悬停脏区与测试复用）。
pub fn mini_hit_rect(area: Rect, hit: MiniHit) -> Rect {
    let l = mini_layout(area);
    match hit {
        MiniHit::Restore => l.restore,
        MiniHit::Queue => l.queue,
        MiniHit::Like => l.like,
        MiniHit::Prev => l.prev,
        MiniHit::PlayPause => l.play,
        MiniHit::Next => l.next,
        MiniHit::DesktopLyrics => l.dlyrics,
        MiniHit::Seek => l.seek,
    }
}

/// 迷你播放器点击命中；卡片空白区域返回 None（桌面层用于拖动卡片）。
pub fn mini_hit_at(area: Rect, x: u16, y: u16) -> Option<MiniHit> {
    let l = mini_layout(area);
    if !contains(l.card, x, y) {
        return None;
    }
    let checks: [(Rect, MiniHit); 8] = [
        (l.restore, MiniHit::Restore),
        (l.queue, MiniHit::Queue),
        (l.like, MiniHit::Like),
        (l.prev, MiniHit::Prev),
        (l.play, MiniHit::PlayPause),
        (l.next, MiniHit::Next),
        (l.dlyrics, MiniHit::DesktopLyrics),
        (l.seek, MiniHit::Seek),
    ];
    let mut i = 0usize;
    while i < checks.len() {
        if contains(checks[i].0, x, y) {
            return Some(checks[i].1);
        }
        i += 1;
    }
    None
}

/// 处理迷你播放器内除 Restore/Queue 外的控件动作；返回是否有状态变化。
pub fn mini_click(m: &mut Music, area: Rect, x: u16, y: u16) -> bool {
    let Some(hit) = mini_hit_at(area, x, y) else {
        return false;
    };
    match hit {
        MiniHit::Restore | MiniHit::Queue => false,
        MiniHit::Like => m.toggle_like_current(),
        MiniHit::Prev => m.prev(),
        MiniHit::PlayPause => m.toggle_play(),
        MiniHit::Next => m.next(),
        MiniHit::DesktopLyrics => m.toggle_desktop_lyrics(),
        MiniHit::Seek => {
            if m.current().is_none() {
                return false;
            }
            let l = mini_layout(area);
            let sx = l.seek.origin.x.0;
            let sw = l.seek.w.0;
            let rel = x.saturating_sub(sx).min(sw);
            let denom = sw.saturating_sub(1).max(1);
            let permille = ((u32::from(rel.min(denom)) * 1000) / u32::from(denom)).min(1000) as u16;
            m.seek_permille(permille)
        }
    }
}

/// 绘制最小化时的 360×180 深色圆角迷你播放器卡片。
pub fn paint_mini_player(d: &mut dyn MusicDraw, m: &Music, area: Rect, pointer: Option<(u16, u16)>) {
    d.clear_clip();
    d.clear_scissor();
    let l = mini_layout(area);
    let card = l.card;
    let hover = pointer.and_then(|(x, y)| mini_hit_at(area, x, y));

    let x = card.origin.x.0;
    let y = card.origin.y.0;
    let w = card.w.0;
    let h = card.h.0;
    // 不透明深色圆角卡片底：局部脏区重绘时先铺满卡片底再画内容，结果与整屏一致。
    d.fill_round(card, 16, Palette::MINI_BG);
    d.stroke_round(card, 16, 1, Palette::MINI_BORDER);
    d.set_clip_round(rect(x + 1, y + 1, w.saturating_sub(2), h.saturating_sub(2)), 15);

    let cur = m.current().map(Music::track);
    if let Some(t) = cur {
        mini_cover(d, l.cover, t.album, 9, Some((card, 16)));
        d.stroke_round(
            rect(l.cover.origin.x.0.saturating_sub(1), l.cover.origin.y.0.saturating_sub(1), l.cover.w.0 + 2, l.cover.h.0 + 2),
            10,
            1,
            0x33_FF_FF_FF,
        );
        t_left(d, l.title.origin.x.0, l.title.origin.y.0, l.title.w.0, l.title.h.0, t.title, Palette::TEXT, 2, true);
        t_left(d, l.artist.origin.x.0, l.artist.origin.y.0, l.artist.w.0, l.artist.h.0, Music::artist_name(t.artist), Palette::TEXT3, 1, false);
    } else {
        d.fill_round(l.cover, 9, Palette::CARD);
        d.icon(rect(l.cover.origin.x.0 + 18, l.cover.origin.y.0 + 18, 16, 16), MusicIcon::Music, Palette::TEXT3);
        t_left(d, l.title.origin.x.0, l.title.origin.y.0, l.title.w.0, l.title.h.0, "未在播放", Palette::TEXT, 2, true);
        t_left(d, l.artist.origin.x.0, l.artist.origin.y.0, l.artist.w.0, l.artist.h.0, "选择一首歌曲开始播放", Palette::TEXT3, 1, false);
    }

    // 右上角：恢复窗口（画中画）与播放队列。
    let restore_hot = hover == Some(MiniHit::Restore);
    if restore_hot {
        d.fill_round(l.restore, 7, Palette::HOVER);
    }
    d.icon(
        rect(l.restore.origin.x.0 + 4, l.restore.origin.y.0 + 4, 16, 16),
        MusicIcon::MiniPlayer,
        if restore_hot { Palette::TEXT } else { Palette::TEXT2 },
    );
    d.clickable(l.restore);

    let queue_hot = hover == Some(MiniHit::Queue);
    if queue_hot {
        d.fill_round(l.queue, 7, Palette::HOVER);
    }
    d.icon(
        rect(l.queue.origin.x.0 + 4, l.queue.origin.y.0 + 4, 16, 16),
        MusicIcon::Queue,
        if queue_hot { Palette::TEXT } else { Palette::TEXT2 },
    );
    d.clickable(l.queue);

    // 进度条 + 圆点滑块 + 左右时间。
    let dur = m.duration_ms();
    let pos = m.pos_ms().min(dur);
    let ratio = if dur == 0 { 0u16 } else { ((u64::from(pos) * 1000) / u64::from(dur)).min(1000) as u16 };
    let bar = rect(l.seek.origin.x.0 + 4, l.seek.origin.y.0 + 8, l.seek.w.0.saturating_sub(8), 4);
    d.fill_round(bar, 2, Palette::BORDER);
    let pw = ((u32::from(bar.w.0) * u32::from(ratio)) / 1000) as u16;
    if pw > 0 && cur.is_some() {
        d.fill_round(rect(bar.origin.x.0, bar.origin.y.0, pw.max(2).min(bar.w.0), 4), 2, Palette::TEXT);
    }
    let kx = (i32::from(bar.origin.x.0) + i32::from(pw)).clamp(i32::from(bar.origin.x.0), i32::from(rright(bar)));
    let kr = if hover == Some(MiniHit::Seek) { 5 } else { 4 };
    if cur.is_some() {
        d.circle(kx, i32::from(bar.origin.y.0) + 2, kr, Palette::TEXT);
    }
    d.clickable(l.seek);

    let mut tb = [0u8; 8];
    let es = fmt_time(pos, &mut tb);
    t_left(d, l.elapsed.origin.x.0, l.elapsed.origin.y.0, l.elapsed.w.0, l.elapsed.h.0, es, Palette::TEXT3, 1, false);
    let mut tb2 = [0u8; 8];
    let ds = fmt_time(dur, &mut tb2);
    t_right(d, l.duration.origin.x.0, l.duration.origin.y.0, l.duration.w.0, l.duration.h.0, ds, Palette::TEXT3, 1, false);

    // 底部控件：喜欢 / 上一首 / 大圆播放 / 下一首 / 桌面歌词。
    let cur_id = m.current();
    let liked = cur_id.map(|id| m.is_liked(id)).unwrap_or(false);
    let like_hot = hover == Some(MiniHit::Like);
    if like_hot {
        d.fill_round(l.like, 8, Palette::HOVER);
    }
    d.icon(
        rect(l.like.origin.x.0 + 6, l.like.origin.y.0 + 6, 16, 16),
        if liked { MusicIcon::HeartFilled } else { MusicIcon::Heart },
        if liked { Palette::ACCENT } else if like_hot { Palette::TEXT } else { Palette::TEXT2 },
    );
    d.clickable(l.like);

    let prev_hot = hover == Some(MiniHit::Prev);
    if prev_hot {
        d.fill_round(l.prev, 9, Palette::HOVER);
    }
    d.icon(
        rect(l.prev.origin.x.0 + 8, l.prev.origin.y.0 + 8, 16, 16),
        MusicIcon::Prev,
        if prev_hot { Palette::TEXT } else { Palette::TEXT2 },
    );
    d.clickable(l.prev);

    let play_hot = hover == Some(MiniHit::PlayPause);
    let pcx = i32::from(l.play.origin.x.0) + 22;
    let pcy = i32::from(l.play.origin.y.0) + 22;
    d.circle(pcx, pcy, 18, if play_hot { 0xFFFF_FFFF } else { Palette::TEXT });
    d.icon(
        rect((pcx - 9) as u16, (pcy - 9) as u16, 18, 18),
        if m.is_playing() { MusicIcon::Pause } else { MusicIcon::Play },
        Palette::DARK,
    );
    d.clickable(l.play);

    let next_hot = hover == Some(MiniHit::Next);
    if next_hot {
        d.fill_round(l.next, 9, Palette::HOVER);
    }
    d.icon(
        rect(l.next.origin.x.0 + 8, l.next.origin.y.0 + 8, 16, 16),
        MusicIcon::Next,
        if next_hot { Palette::TEXT } else { Palette::TEXT2 },
    );
    d.clickable(l.next);

    let dl_on = m.desktop_lyrics();
    let dl_hot = hover == Some(MiniHit::DesktopLyrics);
    if dl_on || dl_hot {
        d.fill_round(l.dlyrics, 8, if dl_on { Palette::ACCENT_SOFT } else { Palette::HOVER });
    }
    d.icon(
        rect(l.dlyrics.origin.x.0 + 6, l.dlyrics.origin.y.0 + 6, 16, 16),
        MusicIcon::DesktopLyrics,
        if dl_on { Palette::ACCENT } else if dl_hot { Palette::TEXT } else { Palette::TEXT2 },
    );
    d.clickable(l.dlyrics);

    d.clear_clip();
}

/// 桌面歌词悬浮条右上角关闭按钮矩形。
pub fn desktop_lyrics_close_rect(area: Rect) -> Rect {
    rect(
        area.origin.x.0 + area.w.0.saturating_sub(12 + 24),
        area.origin.y.0 + 10,
        24,
        24,
    )
}

/// 桌面歌词悬浮条关闭按钮命中。
pub fn desktop_lyrics_hit_close(area: Rect, x: u16, y: u16) -> bool {
    contains(desktop_lyrics_close_rect(area), x, y)
}

/// 绘制悬浮在桌面上的歌词条：当前行高亮 + 下一行弱化 + 底部进度线。
pub fn paint_desktop_lyrics(d: &mut dyn MusicDraw, m: &Music, area: Rect, pointer: Option<(u16, u16)>) {
    d.clear_clip();
    d.clear_scissor();
    let card = area;
    let x = card.origin.x.0;
    let y = card.origin.y.0;
    let w = card.w.0;
    let h = card.h.0;
    // 不透明深色圆角底（桌面可见歌词条）：局部重绘先铺底，避免半透明叠加重绘。
    d.fill_round(card, 16, Palette::DESKTOP_LYRICS_BG);
    d.stroke_round(card, 16, 1, Palette::DESKTOP_LYRICS_BORDER);
    d.set_clip_round(rect(x + 1, y + 1, w.saturating_sub(2), h.saturating_sub(2)), 15);

    let cur = m.current().map(Music::track);
    // 顶行：歌词图标 + 曲名 · 艺人。
    d.icon(rect(x + 14, y + 12, 14, 14), MusicIcon::Lyrics, Palette::ACCENT);
    let header = match cur {
        Some(t) => Txt::new()
            .push(t.title)
            .push(" · ")
            .push(Music::artist_name(t.artist)),
        None => Txt::new().push("未在播放"),
    };
    t_left(d, x + 34, y + 10, w.saturating_sub(34 + 46), 18, header.as_str(), Palette::TEXT2, 1, false);

    let close = desktop_lyrics_close_rect(card);
    let chot = pointer.map_or(false, |(px, py)| contains(close, px, py));
    if chot {
        d.fill_round(close, 6, Palette::HOVER);
    }
    d.icon(
        rect(close.origin.x.0 + 5, close.origin.y.0 + 5, 14, 14),
        MusicIcon::Close,
        if chot { Palette::TEXT } else { Palette::TEXT3 },
    );
    d.clickable(close);

    let body_x = x + 16;
    let body_w = w.saturating_sub(32);
    let inset = rect(x + 1, y + 1, w.saturating_sub(2), h.saturating_sub(2));
    match (cur, m.current_lyrics()) {
        (Some(_), Some(lines)) if !lines.is_empty() => {
            let idx = m.lyrics_index().min(lines.len() - 1);
            let line = lines[idx].text;
            d.set_clip(rect(body_x, y + 27, body_w, 30));
            t_center(d, body_x, y + 27, body_w, 30, line, Palette::TEXT, 2, true);
            d.set_clip(rect(body_x, y + 58, body_w, 18));
            if let Some(next) = lines.get(idx + 1) {
                t_center(d, body_x, y + 58, body_w, 18, next.text, Palette::TEXT3, 1, false);
            }
            d.set_clip_round(inset, 15);
        }
        (Some(_), _) => {
            d.set_clip(rect(body_x, y + 27, body_w, 30));
            t_center(d, body_x, y + 27, body_w, 30, "这首歌暂无歌词", Palette::TEXT2, 1, true);
            d.set_clip_round(inset, 15);
        }
        (None, _) => {
            d.set_clip(rect(body_x, y + 27, body_w, 30));
            t_center(d, body_x, y + 27, body_w, 30, "未在播放", Palette::TEXT2, 1, true);
            d.set_clip_round(inset, 15);
        }
    }

    // 底部细进度线。
    let dur = m.duration_ms();
    let pos = m.pos_ms().min(dur);
    let bx = x + 16;
    let bw = w.saturating_sub(32);
    let by = y + h.saturating_sub(8);
    d.fill_round(rect(bx, by, bw, 2), 1, 0x33_FF_FF_FF);
    if cur.is_some() && dur > 0 {
        let ratio = ((u64::from(pos) * 1000) / u64::from(dur)).min(1000) as u16;
        let pw = ((u32::from(bw) * u32::from(ratio)) / 1000) as u16;
        if pw > 0 {
            d.fill_round(rect(bx, by, pw.max(2).min(bw), 2), 1, 0xCC_84_82_F8);
        }
    }
    d.clear_clip();
}

// ---------------------------------------------------------------------------
// 入口
// ---------------------------------------------------------------------------

/// 绘制整个音乐播放器界面。
pub fn paint(d: &mut dyn MusicDraw, m: &Music, content: Rect, pointer: Option<(u16, u16)>) {
    d.clear_clip();
    d.clear_scissor();
    d.fill(content, Palette::MAIN);
    let f = frame_home(content);
    let hover = pointer.and_then(|(x, y)| crate::ui::hit_at(m, content, x, y));
    if m.lyrics_open() {
        // 整页歌词：整片替换主区与顶栏（与 tab 页一致），仅保留底部播放栏。
        paint_lyrics_page(d, m, content, hover);
    } else {
        paint_main(d, m, &f, hover);
        paint_nav_header(d, m, &f, hover);
    }
    paint_player(d, m, &f, hover);
    d.clear_clip();
    d.fill(
        rect(f.c.origin.x.0, f.player.origin.y.0, f.c.w.0, 1),
        Palette::BORDER,
    );
    d.clear_clip();
    d.clear_scissor();
}

mod input;
pub use input::{click, control_rect, hit_at, max_scroll};