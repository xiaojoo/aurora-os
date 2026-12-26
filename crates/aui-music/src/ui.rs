//! RustMusic 风格界面布局、绘制与交互命中（`aui-music`）。
//!
//! 布局分四块：顶栏（品牌/返回/搜索/头像/设置）、左侧栏（快捷磁贴/资料库/歌单/固定专辑/资料卡）、
//! 主区域（首页/专辑/艺人/流派/文件夹/歌单/收藏/最近/队列/搜索/音频设置）与底部播放栏。
//! 所有坐标都从内容矩形 `content` 推导，适配 800×600 起的窗口尺寸。

use aui_core::{Point, Px, Rect};

use crate::{
    fmt_time, fmt_u16, mix_rgb, Album, Cover, IdList, LyricLine, Music, Nav, Page, Playlist, Track,
    ALBUM_COUNT, ARTIST_COUNT, DAC_NAMES, DAC_SPECS, DAC_SUBS, FOLDER_COUNT, FOLDER_NAMES, FOLDER_PATHS,
    GENRE_COUNT, MIX_COUNT, MIX_NAMES, MIX_SUBS, PLAYLIST_COUNT, QUALITY_NAMES, TRACK_COUNT,
};

// ---------------------------------------------------------------------------
// 配色、图标与绘制后端抽象
// ---------------------------------------------------------------------------

/// 深色 RustMusic 风格配色。
pub struct Palette;

impl Palette {
    pub const TOP: u32 = 0xFF_0A_0F_0C;
    pub const SIDEBAR: u32 = 0xFF_09_0E_0B;
    pub const MAIN: u32 = 0xFF_0D_13_10;
    pub const PLAYER: u32 = 0xFF_0B_11_0E;
    pub const PLAYER_STRIP: u32 = 0xFF_08_0D_0A;
    pub const CARD: u32 = 0xFF_14_1E_19;
    pub const CARD2: u32 = 0xFF_1A_27_21;
    pub const HOVER: u32 = 0xFF_1B_2A_22;
    pub const ROW_CURRENT: u32 = 0xFF_12_25_1B;
    pub const CHIP: u32 = 0xFF_18_24_1E;
    pub const CHIP_ACTIVE: u32 = 0xFF_20_46_32;
    pub const BORDER: u32 = 0xFF_22_31_29;
    pub const TEXT: u32 = 0xFF_EE_F5_F0;
    pub const TEXT2: u32 = 0xFF_A8_B7_AE;
    pub const TEXT3: u32 = 0xFF_70_83_78;
    pub const ACCENT: u32 = 0xFF_2B_D8_7A;
    pub const ACCENT_SOFT: u32 = 0xFF_18_3A_28;
    pub const ACCENT_DIM: u32 = 0xFF_2A_5A_3F;
    pub const DARK: u32 = 0xFF_06_12_0B;
    pub const OVERLAY: u32 = 0xD8_05_0A_07;
}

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
    Seek,
    Volume,
    Output,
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

pub(crate) const TOP_H: u16 = 42;
pub(crate) const SIDEBAR_W: u16 = 196;
pub(crate) const PLAYER_H: u16 = 92;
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
    pub top: Rect,
    pub sidebar: Rect,
    pub main: Rect,
    pub body: Rect,
    pub player: Rect,
}

pub(crate) fn frame(c: Rect) -> Frame {
    let top = rect(c.origin.x.0, c.origin.y.0, c.w.0, TOP_H.min(c.h.0));
    let player_h = PLAYER_H.min(c.h.0.saturating_sub(TOP_H));
    let player_y = c.origin.y.0.saturating_add(c.h.0).saturating_sub(player_h);
    let player = rect(c.origin.x.0, player_y, c.w.0, player_h);
    let mid_y = top.origin.y.0.saturating_add(top.h.0);
    let mid_h = player_y.saturating_sub(mid_y);
    let side_w = SIDEBAR_W.min(c.w.0 / 3);
    let sidebar = rect(c.origin.x.0, mid_y, side_w, mid_h);
    let main_x = c.origin.x.0.saturating_add(side_w);
    let main_w = c.w.0.saturating_sub(side_w);
    let main = rect(main_x, mid_y, main_w, mid_h);
    let body = rect(main_x, mid_y.saturating_add(8), main_w, mid_h.saturating_sub(14));
    Frame {
        c,
        top,
        sidebar,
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
        | Page::Playlists => rect(mx, my + 68, mw, mh.saturating_sub(74)),
    }
}

// ---- 顶栏几何 ----

pub(crate) fn top_search_rect(f: &Frame) -> Rect {
    let sx = f.sidebar.origin.x.0 + 42;
    let limit = f.c.origin.x.0.saturating_add(f.c.w.0).saturating_sub(170);
    let sw = limit.saturating_sub(sx);
    rect(sx, f.top.origin.y.0 + 7, sw, 28)
}

pub(crate) fn top_back_rect(f: &Frame) -> Rect {
    rect(f.sidebar.origin.x.0 + 8, f.top.origin.y.0 + 8, 26, 26)
}

pub(crate) fn top_profile_rect(f: &Frame) -> Rect {
    let right = f.c.origin.x.0.saturating_add(f.c.w.0);
    rect(right.saturating_sub(146), f.top.origin.y.0 + 7, 96, 28)
}

pub(crate) fn top_gear_rect(f: &Frame) -> Rect {
    let right = f.c.origin.x.0.saturating_add(f.c.w.0);
    rect(right.saturating_sub(42), f.top.origin.y.0 + 7, 30, 30)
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
    pub vol_icon: Rect,
    pub vol_bar: Rect,
    pub strip: Rect,
    pub fmt_chip: Rect,
    pub quality: Rect,
    pub path: Rect,
    pub output_chip: Rect,
}

pub(crate) fn player_layout(f: &Frame) -> PlayerL {
    let p = f.player;
    let px = p.origin.x.0;
    let py = p.origin.y.0;
    let pw = p.w.0;
    let ph = p.h.0;
    let cover = rect(px + 12, py + 9, 44, 44);
    let left_w = ((u32::from(pw) * 23 / 100) as u16).clamp(150, 240);
    let lx = px + 64;
    let lw = left_w.saturating_sub(72);
    let title = rect(lx, py + 9, lw, 18);
    let artist = rect(lx, py + 28, lw, 14);
    let right_w: u16 = if pw >= 1000 { 232 } else { 212 };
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
    let vol_icon = rect(right_x + 88, py + 9, 22, 22);
    let vol_bar = rect(right_x + 114, py + 13, right_w.saturating_sub(114), 16);
    let strip = rect(px, py + 62, pw, ph.saturating_sub(62));
    let fmt_chip = rect(px + 12, strip.origin.y.0 + 7, 44, 18);
    let quality = rect(px + 62, strip.origin.y.0 + 7, 238, 18);
    let output_chip = rect(rright(p).saturating_sub(142), strip.origin.y.0 + 6, 132, 20);
    let path_x = px + 306;
    let path_w = output_chip.origin.x.0.saturating_sub(8).saturating_sub(path_x);
    let path = rect(path_x, strip.origin.y.0 + 7, path_w, 16);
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
        vol_icon,
        vol_bar,
        strip,
        fmt_chip,
        quality,
        path,
        output_chip,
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

// ---- 侧栏几何 ----

pub(crate) const QUICK_LABELS: [&str; 6] = ["首页", "曲目", "专辑", "艺人", "流派", "文件夹"];

pub(crate) fn quick_rects(f: &Frame) -> [[Rect; 3]; 2] {
    let sx = f.sidebar.origin.x.0 + 8;
    let sy = f.sidebar.origin.y.0 + 8;
    let sw = f.sidebar.w.0.saturating_sub(16);
    let gap = 5u16;
    let tw = sw.saturating_sub(gap * 2) / 3;
    let mut out = [[rect(0, 0, 0, 0); 3]; 2];
    let mut row = 0usize;
    while row < 2 {
        let mut col = 0usize;
        while col < 3 {
            let x = sx + (col as u16) * (tw + gap);
            let y = sy + (row as u16) * 42;
            out[row][col] = rect(x, y, tw, 38);
            col += 1;
        }
        row += 1;
    }
    out
}

pub(crate) fn sidebar_library_rect(f: &Frame) -> Rect {
    let q = quick_rects(f);
    rect(
        f.sidebar.origin.x.0 + 8,
        rbottom(q[1][0]).saturating_add(8),
        f.sidebar.w.0.saturating_sub(16),
        34,
    )
}

pub(crate) const SIDEBAR_ROWS: usize = 5;

#[derive(Clone, Copy)]
pub(crate) enum SideRow {
    Liked,
    Recent,
    Playlist(u8),
}

pub(crate) const SIDEBAR_ROW_SPECS: [SideRow; SIDEBAR_ROWS] = [
    SideRow::Liked,
    SideRow::Recent,
    SideRow::Playlist(0),
    SideRow::Playlist(1),
    SideRow::Playlist(3),
];

pub(crate) fn sidebar_playlist_header_y(f: &Frame) -> u16 {
    rbottom(sidebar_library_rect(f)).saturating_add(10)
}

pub(crate) fn sidebar_row_rects(f: &Frame) -> [Rect; SIDEBAR_ROWS] {
    let start = sidebar_playlist_header_y(f).saturating_add(18);
    let mut out = [rect(0, 0, 0, 0); SIDEBAR_ROWS];
    let mut i = 0usize;
    while i < SIDEBAR_ROWS {
        out[i] = rect(
            f.sidebar.origin.x.0 + 8,
            start + (i as u16) * 22,
            f.sidebar.w.0.saturating_sub(16),
            22,
        );
        i += 1;
    }
    out
}

pub(crate) const PINNED_ALBUMS: [u8; 2] = [0, 2];

pub(crate) fn sidebar_pinned_header_y(f: &Frame) -> u16 {
    let rows = sidebar_row_rects(f);
    rbottom(rows[SIDEBAR_ROWS - 1]).saturating_add(8)
}

pub(crate) fn sidebar_pinned_rects(f: &Frame) -> [Rect; 2] {
    let start = sidebar_pinned_header_y(f).saturating_add(20);
    [
        rect(f.sidebar.origin.x.0 + 8, start, f.sidebar.w.0.saturating_sub(16), 20),
        rect(f.sidebar.origin.x.0 + 8, start + 22, f.sidebar.w.0.saturating_sub(16), 20),
    ]
}

pub(crate) fn sidebar_profile_rect(f: &Frame) -> Rect {
    rect(
        f.sidebar.origin.x.0 + 8,
        rbottom(f.sidebar).saturating_sub(42),
        f.sidebar.w.0.saturating_sub(16),
        34,
    )
}

// ---- 首页几何 ----

#[derive(Clone, Copy)]
pub(crate) struct HomeL {
    pub inner_x: u16,
    pub inner_w: u16,
    pub hero: Rect,
    pub cover: Rect,
    pub cover_sz: u16,
    pub panel: Rect,
    pub info_x: u16,
    pub info_w: u16,
    pub hero_seek: Rect,
    pub hero_play: Rect,
    pub hero_shuffle: Rect,
    pub hero_like: Rect,
    pub upnext_rows: [Rect; 2],
    pub recent_rows: [Rect; 2],
    pub mix_sec_y: u16,
    pub mix_cards: [Rect; 4],
    pub mix_art_h: u16,
}

pub(crate) fn home_layout(f: &Frame) -> HomeL {
    let inner_x = f.main.origin.x.0 + MAIN_PAD;
    let inner_w = f.main.w.0.saturating_sub(MAIN_PAD * 2);
    let top = f.body.origin.y.0;
    let hero = rect(inner_x, top + 40, inner_w, 184);
    let compact = inner_w < 730;
    let cover_sz: u16 = if compact { 108 } else { 132 };
    let cover = rect(
        hero.origin.x.0 + 16,
        hero.origin.y.0 + (184 - cover_sz) / 2,
        cover_sz,
        cover_sz,
    );
    let panel_w: u16 = if compact { 172 } else { 204 };
    let panel = rect(
        rright(hero).saturating_sub(12 + panel_w),
        hero.origin.y.0 + 10,
        panel_w,
        164,
    );
    let info_x = rright(cover).saturating_add(18);
    let info_w = panel.origin.x.0.saturating_sub(18).saturating_sub(info_x);
    let hero_seek = rect(info_x, hero.origin.y.0 + 86, info_w, 16);
    let hero_play = rect(info_x, hero.origin.y.0 + 120, 94, 32);
    let hero_shuffle = rect(info_x + 102, hero.origin.y.0 + 120, 32, 32);
    let hero_like = rect(info_x + 142, hero.origin.y.0 + 120, 32, 32);
    let up_y = panel.origin.y.0 + 26;
    let upnext_rows = [
        rect(panel.origin.x.0 + 8, up_y, panel.w.0.saturating_sub(16), 20),
        rect(panel.origin.x.0 + 8, up_y + 22, panel.w.0.saturating_sub(16), 20),
    ];
    let rec_y = panel.origin.y.0 + 88;
    let recent_rows = [
        rect(panel.origin.x.0 + 8, rec_y, panel.w.0.saturating_sub(16), 18),
        rect(panel.origin.x.0 + 8, rec_y + 20, panel.w.0.saturating_sub(16), 18),
    ];
    let mix_sec_y = rbottom(hero).saturating_add(14);
    let (mix_cards, mix_art_h) = mix_cards_rects(f, mix_sec_y + 62);
    HomeL {
        inner_x,
        inner_w,
        hero,
        cover,
        cover_sz,
        panel,
        info_x,
        info_w,
        hero_seek,
        hero_play,
        hero_shuffle,
        hero_like,
        upnext_rows,
        recent_rows,
        mix_sec_y,
        mix_cards,
        mix_art_h,
    }
}

pub(crate) fn mix_cards_rects(f: &Frame, art_y: u16) -> ([Rect; 4], u16) {
    let inner_x = f.main.origin.x.0 + MAIN_PAD;
    let inner_w = f.main.w.0.saturating_sub(MAIN_PAD * 2);
    let gap = 10u16;
    let cw = inner_w.saturating_sub(gap * 3) / 4;
    let art_h = 86u16;
    let mut out = [rect(0, 0, 0, 0); 4];
    let mut i = 0usize;
    while i < 4 {
        let x = inner_x + (i as u16) * (cw + gap);
        out[i] = rect(x, art_y, cw, art_h);
        i += 1;
    }
    (out, art_h)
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
    if r.w.0 < 4 || r.h.0 < 4 {
        return;
    }
    d.set_clip_round(r, radius);
    let x = i32::from(r.origin.x.0);
    let y = i32::from(r.origin.y.0);
    let w = i32::from(r.w.0);
    let h = i32::from(r.h.0);
    d.fill(r, 0xFF00_0000 | cover.bg);
    match cover.pattern {
        crate::PAT_RINGS => {
            let cx = x + w * 72 / 100;
            let cy = y + h * 46 / 100;
            d.circle(cx, cy, (w * 58 / 100).max(4), 0xFF00_0000 | cover.bg2);
            d.ring(cx, cy, (w * 46 / 100).max(3), (w / 38).max(2), 0xFF00_0000 | cover.fg1);
            d.ring(cx, cy, (w * 33 / 100).max(2), (w / 46).max(2), 0xFF00_0000 | cover.fg2);
            d.ring(cx, cy, (w * 21 / 100).max(2), (w / 30).max(2), 0xFF00_0000 | cover.fg1);
            d.circle(cx, cy, (w * 10 / 100).max(1), 0xFF00_0000 | cover.fg2);
        }
        crate::PAT_STRIPES => {
            let band = (h / 7).max(4);
            let mut by = y + band / 2;
            let mut k = 0usize;
            while by < y + h && k < 8 {
                let yy = by.max(0) as u16;
                let bh = band.min(y + h - by).max(1) as u16;
                d.fill(rect(r.origin.x.0, yy, r.w.0, bh), 0xFF00_0000 | cover.bg2);
                by += band * 2;
                k += 1;
            }
            let cx = x + w * 70 / 100;
            let cy = y + h * 55 / 100;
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
            let cx = x + w * 66 / 100;
            let cy = y + h * 44 / 100;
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
            d.circle(x + w * 76 / 100, y + h * 24 / 100, (w * 11 / 100).max(2), 0xFF00_0000 | cover.fg2);
        }
    }
    match outer {
        Some((o, rad)) => d.set_clip_round(o, rad),
        None => d.clear_clip(),
    }
}

fn mini_cover(d: &mut dyn MusicDraw, r: Rect, album: u8, radius: u16, outer: Option<(Rect, u16)>) {
    let a: &Album = Music::album(album);
    draw_cover(d, r, a.cover, radius, outer);
}

// ---------------------------------------------------------------------------
// 顶栏
// ---------------------------------------------------------------------------

fn paint_top(d: &mut dyn MusicDraw, m: &Music, f: &Frame, hover: Option<Hit>) {
    let top = f.top;
    d.fill(top, Palette::TOP);
    let ty = top.origin.y.0;
    let bx = f.c.origin.x.0 + 14;
    let logo = rect(bx, top.origin.y.0 + (TOP_H - 18) / 2, 18, 18);
    d.fill_round(logo, 5, Palette::ACCENT);
    d.icon(rect(logo.origin.x.0 + 2, logo.origin.y.0 + 2, 14, 14), MusicIcon::Music, Palette::DARK);
    let brand_x = bx + 26;
    let brand_w = d.text_width("Aurora Music", 1, true);
    t_left(d, brand_x, ty, 120, TOP_H, "Aurora Music", Palette::TEXT, 1, true);
    let beta = rect(brand_x + brand_w + 6, top.origin.y.0 + 15, 34, 13);
    d.fill_round(beta, 6, Palette::CHIP_ACTIVE);
    t_center(d, beta.origin.x.0, beta.origin.y.0, beta.w.0, beta.h.0, "BETA", Palette::ACCENT, 1, true);

    let back = top_back_rect(f);
    let back_enabled = m.back_enabled() || m.page() != Page::Home;
    if hover == Some(Hit::Back) && back_enabled {
        d.fill_round(back, 7, Palette::HOVER);
    }
    let back_col = if back_enabled { Palette::TEXT } else { Palette::TEXT3 };
    d.icon(rect(back.origin.x.0 + 5, back.origin.y.0 + 5, 16, 16), MusicIcon::Back, back_col);
    if back_enabled {
        d.clickable(back);
    }

    let sr = top_search_rect(f);
    let focus = m.search_focused();
    d.fill_round(sr, 8, Palette::CHIP);
    d.stroke_round(sr, 8, 1, if focus { Palette::ACCENT } else { Palette::BORDER });
    d.icon(rect(sr.origin.x.0 + 8, sr.origin.y.0 + 6, 15, 15), MusicIcon::Search, Palette::TEXT3);
    let q = m.search_text();
    let tx = sr.origin.x.0 + 28;
    let tw = sr.w.0.saturating_sub(36);
    if q.is_empty() {
        let ph = if focus { "输入曲目、专辑或艺人" } else { "搜索曲目、专辑、艺人" };
        t_left(d, tx, sr.origin.y.0, tw, sr.h.0, ph, Palette::TEXT3, 1, false);
    } else if focus {
        let s = Txt::new().push(q).push("|");
        t_left(d, tx, sr.origin.y.0, tw, sr.h.0, s.as_str(), Palette::TEXT, 1, false);
    } else {
        t_left(d, tx, sr.origin.y.0, tw, sr.h.0, q, Palette::TEXT, 1, false);
    }
    d.clickable(sr);

    let pf = top_profile_rect(f);
    if hover == Some(Hit::Profile) {
        d.fill_round(pf, 8, Palette::HOVER);
    }
    let av_cx = i32::from(pf.origin.x.0) + 15;
    let av_cy = i32::from(pf.origin.y.0) + 14;
    d.circle(av_cx, av_cy, 10, Palette::ACCENT);
    t_center(d, pf.origin.x.0 + 5, pf.origin.y.0 + 5, 20, 18, "A", Palette::DARK, 1, true);
    t_left(d, pf.origin.x.0 + 31, pf.origin.y.0, 54, pf.h.0, "Alex", Palette::TEXT, 1, true);
    d.clickable(pf);

    let gear = top_gear_rect(f);
    if hover == Some(Hit::SettingsGear) {
        d.fill_round(gear, 8, Palette::HOVER);
    }
    let gcol = if m.page() == Page::Settings { Palette::ACCENT } else { Palette::TEXT2 };
    d.icon(rect(gear.origin.x.0 + 7, gear.origin.y.0 + 7, 16, 16), MusicIcon::Gear, gcol);
    d.clickable(gear);
}

// ---------------------------------------------------------------------------
// 侧栏
// ---------------------------------------------------------------------------

fn quick_selected(idx: usize, page: Page) -> bool {
    match idx {
        0 => page == Page::Home,
        1 => matches!(page, Page::Tracks | Page::Liked | Page::Recent | Page::Queue | Page::Search),
        2 => matches!(page, Page::Albums | Page::AlbumDetail(_)),
        3 => matches!(page, Page::Artists | Page::ArtistDetail(_)),
        4 => matches!(page, Page::Genres | Page::GenreDetail(_)),
        _ => matches!(page, Page::Folders | Page::FolderDetail(_)),
    }
}

fn quick_icon(idx: usize) -> MusicIcon {
    match idx {
        0 => MusicIcon::Home,
        1 => MusicIcon::Tracks,
        2 => MusicIcon::Albums,
        3 => MusicIcon::Artists,
        4 => MusicIcon::Genres,
        _ => MusicIcon::Folder,
    }
}

fn side_row_spec(i: usize) -> (SideRow, &'static str, Hit, MusicIcon) {
    match SIDEBAR_ROW_SPECS[i] {
        SideRow::Liked => (SideRow::Liked, "我的收藏", Hit::Nav(Nav::Liked), MusicIcon::Heart),
        SideRow::Recent => (SideRow::Recent, "最近播放", Hit::Nav(Nav::Recent), MusicIcon::Clock),
        SideRow::Playlist(p) => {
            let pl: &Playlist = Music::playlist(p);
            let ic = if pl.smart != 0 { MusicIcon::Sparkle } else { MusicIcon::Music };
            (SideRow::Playlist(p), pl.name, Hit::Nav(Nav::Playlist(p)), ic)
        }
    }
}

fn side_row_selected(m: &Music, spec: SideRow) -> bool {
    match spec {
        SideRow::Liked => m.page() == Page::Liked,
        SideRow::Recent => m.page() == Page::Recent,
        SideRow::Playlist(p) => matches!(m.page(), Page::PlaylistDetail(x) if x == p),
    }
}

fn paint_sidebar(d: &mut dyn MusicDraw, m: &Music, f: &Frame, hover: Option<Hit>) {
    let side = f.sidebar;
    d.fill(side, Palette::SIDEBAR);
    let quick = quick_rects(f);
    let mut idx = 0usize;
    while idx < 6 {
        let r = quick[idx / 3][idx % 3];
        let sel = quick_selected(idx, m.page());
        let hot = hover == Some(Hit::Quick(idx as u8));
        let bg = if sel {
            Palette::ACCENT_SOFT
        } else if hot {
            Palette::CARD2
        } else {
            Palette::CARD
        };
        d.fill_round(r, 8, bg);
        if sel {
            d.stroke_round(r, 8, 1, Palette::ACCENT_DIM);
        }
        let fg = if sel { Palette::ACCENT } else if hot { Palette::TEXT } else { Palette::TEXT2 };
        d.icon(
            rect(r.origin.x.0 + r.w.0.saturating_sub(16) / 2, r.origin.y.0 + 5, 16, 16),
            quick_icon(idx),
            fg,
        );
        t_center(d, r.origin.x.0, r.origin.y.0 + 22, r.w.0, 12, QUICK_LABELS[idx], fg, 1, sel);
        d.clickable(r);
        idx += 1;
    }

    let lib = sidebar_library_rect(f);
    let lib_on = hover == Some(Hit::Nav(Nav::Library)) || m.page() == Page::Tracks;
    d.fill_round(lib, 8, if lib_on { Palette::CARD2 } else { Palette::CARD });
    if lib_on {
        d.stroke_round(lib, 8, 1, Palette::ACCENT_DIM);
    }
    d.icon(
        rect(lib.origin.x.0 + 8, lib.origin.y.0 + 9, 16, 16),
        MusicIcon::Library,
        if lib_on { Palette::ACCENT } else { Palette::TEXT2 },
    );
    t_left(d, lib.origin.x.0 + 30, lib.origin.y.0 + 2, lib.w.0.saturating_sub(36), 16, "音乐资料库", Palette::TEXT, 1, true);
    t_left(d, lib.origin.x.0 + 30, lib.origin.y.0 + 16, lib.w.0.saturating_sub(36), 14, "本地 · 20 首", Palette::TEXT3, 1, false);
    d.clickable(lib);

    let phy = sidebar_playlist_header_y(f);
    t_left(d, side.origin.x.0 + 14, phy, 90, 14, "歌单", Palette::TEXT3, 1, true);
    let mut cb = [0u8; 8];
    let cs = fmt_u16((PLAYLIST_COUNT - 1) as u16, &mut cb);
    t_right(d, side.origin.x.0 + side.w.0 - 50, phy, 36, 14, cs, Palette::TEXT3, 1, false);

    let rows = sidebar_row_rects(f);
    let mut i = 0usize;
    while i < SIDEBAR_ROWS {
        let r = rows[i];
        let (spec, label, hit, icon) = side_row_spec(i);
        let selected = side_row_selected(m, spec);
        let hot = hover == Some(hit);
        if selected {
            d.fill_round(r, 6, Palette::ACCENT_SOFT);
        } else if hot {
            d.fill_round(r, 6, Palette::HOVER);
        }
        let fg = if selected { Palette::ACCENT } else if hot { Palette::TEXT } else { Palette::TEXT2 };
        d.icon(rect(r.origin.x.0 + 6, r.origin.y.0 + 4, 14, 14), icon, fg);
        let cnt_w: u16 = 26;
        let name_w = r.w.0.saturating_sub(24 + cnt_w + 4);
        t_left(d, r.origin.x.0 + 24, r.origin.y.0, name_w, r.h.0, label, fg, 1, selected);
        let count: Option<u16> = match spec {
            SideRow::Liked => {
                let mut c = 0u16;
                let mut k = 0u8;
                while usize::from(k) < TRACK_COUNT {
                    if m.is_liked(k) {
                        c += 1;
                    }
                    k += 1;
                }
                Some(c)
            }
            SideRow::Recent => Some(m.recent().len() as u16),
            SideRow::Playlist(_) => None,
        };
        if let Some(n) = count {
            let mut nb = [0u8; 8];
            let ns = fmt_u16(n, &mut nb);
            t_right(d, r.origin.x.0 + r.w.0 - 30, r.origin.y.0, cnt_w, r.h.0, ns, Palette::TEXT3, 1, false);
        }
        d.clickable(r);
        i += 1;
    }

    let piny = sidebar_pinned_header_y(f);
    t_left(d, side.origin.x.0 + 14, piny, 120, 14, "固定专辑", Palette::TEXT3, 1, true);
    let pins = sidebar_pinned_rects(f);
    let mut k = 0usize;
    while k < PINNED_ALBUMS.len() {
        let r = pins[k];
        let a_id = PINNED_ALBUMS[k];
        let a: &Album = Music::album(a_id);
        let sel = m.page() == Page::AlbumDetail(a_id);
        let hit = Hit::Nav(Nav::PinnedAlbum(a_id));
        let hot = hover == Some(hit);
        if sel {
            d.fill_round(r, 6, Palette::ACCENT_SOFT);
        } else if hot {
            d.fill_round(r, 6, Palette::HOVER);
        }
        let mc = rect(r.origin.x.0 + 6, r.origin.y.0 + 3, 14, 14);
        d.fill_round(mc, 3, 0xFF00_0000 | a.cover.bg2);
        d.circle(i32::from(mc.origin.x.0) + 9, i32::from(mc.origin.y.0) + 7, 3, 0xFF00_0000 | a.cover.fg1);
        let fg = if sel { Palette::ACCENT } else if hot { Palette::TEXT } else { Palette::TEXT2 };
        t_left(d, r.origin.x.0 + 26, r.origin.y.0, r.w.0.saturating_sub(30), r.h.0, a.title, fg, 1, sel);
        d.clickable(r);
        k += 1;
    }

    let prof = sidebar_profile_rect(f);
    let ph = hover == Some(Hit::Nav(Nav::Profile)) || m.page() == Page::Settings;
    d.fill_round(prof, 8, if ph { Palette::CARD2 } else { Palette::CARD });
    d.stroke_round(prof, 8, 1, if ph { Palette::ACCENT_DIM } else { Palette::BORDER });
    let cx = i32::from(prof.origin.x.0) + 17;
    let cy = i32::from(prof.origin.y.0) + 17;
    d.circle(cx, cy, 11, Palette::ACCENT);
    t_center(d, prof.origin.x.0 + 7, prof.origin.y.0 + 8, 20, 18, "A", Palette::DARK, 1, true);
    t_left(d, prof.origin.x.0 + 34, prof.origin.y.0 + 3, prof.w.0.saturating_sub(38), 16, "Alex", Palette::TEXT, 1, true);
    t_left(d, prof.origin.x.0 + 34, prof.origin.y.0 + 17, prof.w.0.saturating_sub(38), 14, "本地资料库", Palette::TEXT3, 1, false);
    d.clickable(prof);
}

// ---------------------------------------------------------------------------
// 播放栏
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

    if let Some(id) = m.current() {
        let t: &Track = Music::track(id);
        mini_cover(d, l.cover, t.album, 8, Some(outer));
        t_left(d, l.title.origin.x.0, l.title.origin.y.0, l.title.w.0, l.title.h.0, t.title, Palette::TEXT, 1, true);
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

    d.icon(rect(l.vol_icon.origin.x.0 + 3, l.vol_icon.origin.y.0 + 3, 16, 16), MusicIcon::Volume, Palette::TEXT2);
    let vb = rect(l.vol_bar.origin.x.0, l.vol_bar.origin.y.0 + 6, l.vol_bar.w.0, 4);
    d.fill_round(vb, 2, Palette::CHIP);
    let vw = (u32::from(vb.w.0) * u32::from(m.volume()) / 100) as u16;
    if vw > 0 {
        d.fill_round(rect(vb.origin.x.0, vb.origin.y.0, vw.max(2).min(vb.w.0), 4), 2, Palette::ACCENT);
    }
    d.clickable(l.vol_bar);

    d.fill(l.strip, Palette::PLAYER_STRIP);
    let sy = l.strip.origin.y.0;
    if let Some(id) = cur_id {
        let t: &Track = Music::track(id);
        d.fill_round(l.fmt_chip, 5, Palette::CHIP_ACTIVE);
        t_center(d, l.fmt_chip.origin.x.0, l.fmt_chip.origin.y.0, l.fmt_chip.w.0, l.fmt_chip.h.0, t.format, Palette::ACCENT, 1, true);
        let qs = quality_text(t);
        t_left(d, l.quality.origin.x.0, sy + 7, l.quality.w.0, 18, qs.as_str(), Palette::TEXT2, 1, false);
        t_left(d, l.path.origin.x.0, sy + 7, l.path.w.0, 16, t.path, Palette::TEXT3, 1, false);
    } else {
        d.fill_round(l.fmt_chip, 5, Palette::CHIP);
        t_center(d, l.fmt_chip.origin.x.0, l.fmt_chip.origin.y.0, l.fmt_chip.w.0, l.fmt_chip.h.0, "--", Palette::TEXT3, 1, true);
        t_left(d, l.quality.origin.x.0, sy + 7, l.quality.w.0, 18, "无输出信号", Palette::TEXT3, 1, false);
    }
    let oc = l.output_chip;
    let out_hot = hover == Some(Hit::Top(PlayerHit::Output));
    d.fill_round(oc, 9, if out_hot { Palette::CARD2 } else { Palette::CHIP });
    d.stroke_round(oc, 9, 1, if m.exclusive() { Palette::ACCENT_DIM } else { Palette::BORDER });
    let dev = DAC_NAMES[usize::from(m.dac_device()).min(DAC_NAMES.len() - 1)];
    let os = Txt::new().push(dev).push(if m.exclusive() { " · 位完美" } else { " · 共享" });
    t_center(d, oc.origin.x.0 + 4, oc.origin.y.0, oc.w.0.saturating_sub(8), oc.h.0, os.as_str(), Palette::TEXT, 1, false);
    d.clickable(oc);
}

// ---------------------------------------------------------------------------
// 主区域
// ---------------------------------------------------------------------------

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

fn paint_home(d: &mut dyn MusicDraw, m: &Music, f: &Frame, hover: Option<Hit>) {
    let l = home_layout(f);
    let body_clip = rect(f.body.origin.x.0, f.body.origin.y.0, f.body.w.0, f.body.h.0);
    let outer = (body_clip, 0u16);
    d.set_clip(body_clip);
    let top = f.body.origin.y.0;
    t_left(d, l.inner_x, top, l.inner_w.saturating_sub(220), 28, "下午好，Alex", Palette::TEXT, 2, true);
    t_right(d, rright(f.body).saturating_sub(260), top + 10, 236, 16, "20 首曲目 · 11 张专辑 · 本地资料库", Palette::TEXT3, 1, false);

    let hero = l.hero;
    d.fill_round(hero, 16, 0xFF_14_24_1D);
    d.stroke_round(hero, 16, 1, 0xFF_2B_3F_35);
    if let Some(id) = m.current() {
        let t: &Track = Music::track(id);
        let album: &Album = Music::album(t.album);
        draw_cover(d, l.cover, album.cover, 12, Some(outer));
        let hy = hero.origin.y.0;
        t_left(d, l.info_x, hy + 14, l.info_w, 14, "正在播放", Palette::ACCENT, 1, true);
        t_left(d, l.info_x, hy + 31, l.info_w, 28, t.title, Palette::TEXT, 2, true);
        let mut yb = [0u8; 8];
        let ys = fmt_u16(t.year, &mut yb);
        let meta = Txt::new()
            .push(Music::artist_name(t.artist))
            .push(" · ")
            .push(album.title)
            .push(" · ")
            .push(ys);
        t_left(d, l.info_x, hy + 66, l.info_w, 14, meta.as_str(), Palette::TEXT2, 1, false);

        let dur = m.duration_ms();
        let pos = m.pos_ms().min(dur);
        let sb = l.hero_seek;
        let bar_y = sb.origin.y.0 + 6;
        d.fill_round(rect(sb.origin.x.0, bar_y, sb.w.0, 4), 2, Palette::CHIP);
        let frac = if dur > 0 {
            (u64::from(pos) * u64::from(sb.w.0) / u64::from(dur)) as u16
        } else {
            0
        };
        if frac > 0 && dur > 0 {
            d.fill_round(rect(sb.origin.x.0, bar_y, frac.max(2).min(sb.w.0), 4), 2, Palette::ACCENT);
        }
        if dur > 0 && sb.w.0 > 0 {
            d.circle(
                i32::from(sb.origin.x.0) + i32::from(frac),
                i32::from(bar_y) + 2,
                if hover == Some(Hit::HeroSeek) { 5 } else { 4 },
                Palette::ACCENT,
            );
        }
        let mut tb = [0u8; 8];
        let es = fmt_time(pos, &mut tb);
        t_left(d, l.info_x, hy + 102, 40, 14, es, Palette::TEXT3, 1, false);
        let mut tb2 = [0u8; 8];
        let ds = fmt_time(dur, &mut tb2);
        t_right(d, rright(sb).saturating_sub(40), hy + 102, 40, 14, ds, Palette::TEXT3, 1, false);
        d.clickable(sb);

        let playing = m.is_playing();
        paint_pill_button(
            d,
            l.hero_play,
            if playing { "暂停" } else { "播放" },
            Some(if playing { MusicIcon::Pause } else { MusicIcon::Play }),
            hover == Some(Hit::HeroPlay),
            true,
        );
        d.clickable(l.hero_play);
        let sh = l.hero_shuffle;
        let sh_hot = hover == Some(Hit::HeroShuffle);
        d.fill_round(sh, 9, if m.shuffle() { Palette::ACCENT_SOFT } else if sh_hot { Palette::CARD2 } else { Palette::CHIP });
        d.stroke_round(sh, 9, 1, if m.shuffle() || sh_hot { Palette::ACCENT_DIM } else { Palette::BORDER });
        d.icon(rect(sh.origin.x.0 + 8, sh.origin.y.0 + 8, 16, 16), MusicIcon::Shuffle, if m.shuffle() { Palette::ACCENT } else { Palette::TEXT2 });
        d.clickable(sh);
        let lk = l.hero_like;
        let lk_hot = hover == Some(Hit::HeroLike);
        let liked = m.is_liked(id);
        d.fill_round(lk, 9, if liked { Palette::ACCENT_SOFT } else if lk_hot { Palette::CARD2 } else { Palette::CHIP });
        d.stroke_round(lk, 9, 1, if liked || lk_hot { Palette::ACCENT_DIM } else { Palette::BORDER });
        d.icon(
            rect(lk.origin.x.0 + 8, lk.origin.y.0 + 8, 16, 16),
            if liked { MusicIcon::HeartFilled } else { MusicIcon::Heart },
            if liked { Palette::ACCENT } else { Palette::TEXT2 },
        );
        d.clickable(lk);
    } else {
        d.fill_round(l.cover, 12, Palette::CHIP);
        d.icon(rect(l.cover.origin.x.0 + l.cover_sz / 2 - 12, l.cover.origin.y.0 + l.cover_sz / 2 - 12, 24, 24), MusicIcon::Music, Palette::TEXT3);
        t_left(d, l.info_x, hero.origin.y.0 + 30, l.info_w, 28, "选择一首曲目开始", Palette::TEXT, 2, true);
    }

    let panel = l.panel;
    d.fill_round(panel, 12, 0xFF_0E_19_14);
    d.stroke_round(panel, 12, 1, Palette::BORDER);
    let px = panel.origin.x.0 + 10;
    let pw = panel.w.0.saturating_sub(20);
    let py = panel.origin.y.0;
    t_left(d, px, py + 8, pw, 14, "接下来播放", Palette::TEXT3, 1, true);
    let up = m.up_next(2);
    let mut k = 0usize;
    while k < 2 {
        let r = l.upnext_rows[k];
        if k < up.len() {
            let id = up.as_slice()[k];
            let t: &Track = Music::track(id);
            let hit = Hit::UpNext(id);
            let hot = hover == Some(hit);
            if hot {
                d.fill_round(r, 6, Palette::HOVER);
            }
            let a: &Album = Music::album(t.album);
            let mc = rect(r.origin.x.0 + 2, r.origin.y.0 + 3, 14, 14);
            d.fill_round(mc, 3, 0xFF00_0000 | a.cover.bg2);
            d.circle(i32::from(mc.origin.x.0) + 8, i32::from(mc.origin.y.0) + 7, 3, 0xFF00_0000 | a.cover.fg1);
            t_left(d, r.origin.x.0 + 20, r.origin.y.0, r.w.0.saturating_sub(22), r.h.0, t.title, if hot { Palette::TEXT } else { Palette::TEXT2 }, 1, false);
            d.clickable(r);
        } else {
            t_left(d, r.origin.x.0 + 2, r.origin.y.0, r.w.0, r.h.0, "队列已到末尾", Palette::TEXT3, 1, false);
        }
        k += 1;
    }
    t_left(d, px, py + 74, pw, 14, "最近播放", Palette::TEXT3, 1, true);
    let recent = m.recent();
    let mut j = 0usize;
    while j < 2 {
        let r = l.recent_rows[j];
        if j < recent.len() {
            let id = recent[j];
            let t: &Track = Music::track(id);
            let hit = Hit::RecentTrack(id);
            let hot = hover == Some(hit);
            if hot {
                d.fill_round(r, 5, Palette::HOVER);
            }
            let mut nb = [0u8; 8];
            let ns = fmt_u16((j + 1) as u16, &mut nb);
            t_left(d, r.origin.x.0 + 2, r.origin.y.0, 14, r.h.0, ns, Palette::TEXT3, 1, false);
            t_left(d, r.origin.x.0 + 18, r.origin.y.0, r.w.0.saturating_sub(20), r.h.0, t.title, if hot { Palette::TEXT } else { Palette::TEXT2 }, 1, false);
            d.clickable(r);
        } else {
            t_left(d, r.origin.x.0 + 2, r.origin.y.0, r.w.0, r.h.0, "暂无记录", Palette::TEXT3, 1, false);
        }
        j += 1;
    }

    t_left(d, l.inner_x, l.mix_sec_y, 200, 20, "为你推荐", Palette::TEXT, 1, true);
    t_right(d, l.inner_x + l.inner_w.saturating_sub(160), l.mix_sec_y + 2, 160, 16, "点击卡片立即播放", Palette::TEXT3, 1, false);
    let mut i = 0usize;
    while i < MIX_COUNT {
        let art = l.mix_cards[i];
        let hit = Hit::MixCard(i as u8);
        let hot = hover == Some(hit);
        draw_cover(d, art, mix_cover(i), 10, Some(outer));
        if hot {
            d.stroke_round(art, 10, 2, Palette::ACCENT);
        }
        let pcx = i32::from(rright(art).saturating_sub(16));
        let pcy = i32::from(art.origin.y.0) + 16;
        d.circle(pcx, pcy, 11, 0xE0_0A_12_0E);
        d.icon(
            rect((pcx - 6).max(0) as u16, (pcy - 6).max(0) as u16, 12, 12),
            MusicIcon::Play,
            Palette::ACCENT,
        );
        let yy = art.origin.y.0 + l.mix_art_h;
        t_left(d, art.origin.x.0, yy + 6, art.w.0, 16, MIX_NAMES[i], if hot { Palette::ACCENT } else { Palette::TEXT }, 1, true);
        t_left(d, art.origin.x.0, yy + 22, art.w.0, 14, MIX_SUBS[i], Palette::TEXT3, 1, false);
        d.clickable(art);
        i += 1;
    }
    d.set_clip(body_clip);
    d.clear_clip();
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
    let meta_w = if hi { info_w.saturating_sub(84) } else { info_w };
    t_left(d, info_x, iy + 54, meta_w, 14, meta.as_str(), Palette::TEXT3, 1, false);
    if hi {
        let chip = rect(rright(header_rect(f)).saturating_sub(74), iy + 53, 74, 16);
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
// 歌词浮层
// ---------------------------------------------------------------------------

pub(crate) fn lyrics_layout(content: Rect) -> (Rect, Rect) {
    let w = content.w.0.saturating_sub(80).min(540);
    let h = content.h.0.saturating_sub(140).min(350);
    let x = content.origin.x.0 + content.w.0.saturating_sub(w) / 2;
    let y = content.origin.y.0 + content.h.0.saturating_sub(h) / 2;
    (
        rect(x, y, w, h),
        rect(x + 20, y + 48, w.saturating_sub(40), h.saturating_sub(68)),
    )
}

pub(crate) fn lyrics_close_rect(content: Rect) -> Rect {
    let (card, _) = lyrics_layout(content);
    rect(rright(card).saturating_sub(38), card.origin.y.0 + 10, 28, 28)
}

fn paint_lyrics(d: &mut dyn MusicDraw, m: &Music, f: &Frame, hover: Option<Hit>) {
    d.clear_clip();
    d.fill(f.c, Palette::OVERLAY);
    let (card, lines_area) = lyrics_layout(f.c);
    d.fill_round(card, 18, Palette::CARD2);
    d.stroke_round(card, 18, 1, Palette::ACCENT_DIM);
    let title = match m.current() {
        Some(id) => Music::track(id).title,
        None => "未在播放",
    };
    t_left(d, card.origin.x.0 + 22, card.origin.y.0 + 14, card.w.0.saturating_sub(100), 16, "歌词", Palette::TEXT3, 1, true);
    t_left(d, card.origin.x.0 + 22, card.origin.y.0 + 30, card.w.0.saturating_sub(100), 18, title, Palette::TEXT, 1, true);
    let close = lyrics_close_rect(f.c);
    let chot = hover == Some(Hit::Top(PlayerHit::Lyrics));
    if chot {
        d.fill_round(close, 7, Palette::HOVER);
    }
    d.icon(rect(close.origin.x.0 + 6, close.origin.y.0 + 6, 16, 16), MusicIcon::Close, if chot { Palette::TEXT } else { Palette::TEXT3 });

    let Some(lines) = m.current_lyrics() else {
        let cy = lines_area.origin.y.0 + lines_area.h.0 / 2;
        d.icon(rect(lines_area.origin.x.0 + lines_area.w.0 / 2 - 16, cy.saturating_sub(48), 32, 32), MusicIcon::Lyrics, Palette::TEXT3);
        t_center(d, lines_area.origin.x.0, cy.saturating_sub(8), lines_area.w.0, 18, "这首曲目没有同步歌词", Palette::TEXT, 1, true);
        t_center(d, lines_area.origin.x.0, cy.saturating_add(12), lines_area.w.0, 16, "LRC / LRCLIB 抓取未在会话内实现", Palette::TEXT3, 1, false);
        return;
    };
    let active = m.lyrics_index();
    let row_h = 34u16;
    let center_y = i32::from(lines_area.origin.y.0) + i32::from(lines_area.h.0) / 2;
    let first_visible = active.saturating_sub(3);
    let mut i = first_visible;
    while i < lines.len() && i <= active + 5 {
        let l: &LyricLine = &lines[i];
        let rel = (i as i32) - (active as i32);
        let y = center_y - i32::from(row_h / 2) + rel * i32::from(row_h);
        if y < i32::from(lines_area.origin.y.0) - i32::from(row_h) || y > i32::from(rbottom(lines_area)) {
            i += 1;
            continue;
        }
        if y >= 0 {
            let r = rect(lines_area.origin.x.0, y as u16, lines_area.w.0, row_h - 4);
            if i == active {
                d.fill_round(r, 10, Palette::ACCENT_SOFT);
                t_center(d, r.origin.x.0, r.origin.y.0, r.w.0, r.h.0, l.text, Palette::ACCENT, 1, true);
            } else {
                let a = if i < active { Palette::TEXT3 } else { Palette::TEXT2 };
                t_center(d, r.origin.x.0, r.origin.y.0, r.w.0, r.h.0, l.text, a, 1, false);
            }
        }
        i += 1;
    }
}

// ---------------------------------------------------------------------------
// 入口
// ---------------------------------------------------------------------------

/// 绘制整个音乐播放器界面。
pub fn paint(d: &mut dyn MusicDraw, m: &Music, content: Rect, pointer: Option<(u16, u16)>) {
    d.clear_clip();
    d.fill(content, Palette::MAIN);
    let f = frame(content);
    let hover = pointer.and_then(|(x, y)| crate::ui::hit_at(m, content, x, y));
    paint_main(d, m, &f, hover);
    paint_sidebar(d, m, &f, hover);
    paint_top(d, m, &f, hover);
    paint_player(d, m, &f, hover);
    d.clear_clip();
    d.fill(
        rect(f.c.origin.x.0, f.top.origin.y.0 + TOP_H.saturating_sub(1), f.c.w.0, 1),
        Palette::BORDER,
    );
    d.fill(
        rect(f.c.origin.x.0, f.player.origin.y.0, f.c.w.0, 1),
        Palette::BORDER,
    );
    d.fill(
        rect(f.sidebar.origin.x.0 + SIDEBAR_W.saturating_sub(1), f.sidebar.origin.y.0, 1, f.sidebar.h.0),
        Palette::BORDER,
    );
    if m.lyrics_open() {
        paint_lyrics(d, m, &f, hover);
    }
    d.clear_clip();
}

mod input;
pub use input::{click, control_rect, hit_at, max_scroll};