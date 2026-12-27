//! aui-music 宿主测试：模型状态机、布局/命中共用几何、点击分发与整页绘制（无 GPU、无窗口）。

use aui_core::{Point, Px, Rect};

use crate::ui;
use crate::{
    paint, Album, Hit, Music, MusicDraw, MusicIcon, Nav, Page, Palette, PlayerHit, RepeatMode, TextAlign,
    ALBUM_COUNT, ARTIST_COUNT, FOLDER_COUNT, MIX_COUNT, PLAYLIST_COUNT, TRACK_COUNT,
};

fn content() -> Rect {
    Rect {
        origin: Point {
            x: Px(0),
            y: Px(0),
        },
        w: Px(1280),
        h: Px(800),
    }
}

fn center(r: Rect) -> (u16, u16) {
    (r.origin.x.0 + r.w.0 / 2, r.origin.y.0 + r.h.0 / 2)
}

fn click_at(m: &mut Music, c: Rect, r: Rect) -> bool {
    let (x, y) = center(r);
    m.click(c, x, y)
}

#[derive(Default)]
struct Rec {
    fills: usize,
    rounds: usize,
    strokes: usize,
    circles: usize,
    lines: usize,
    texts: Vec<(String, u32, u16, bool, TextAlign)>,
    text_boxes: Vec<(String, Rect, u32, u16, bool)>,
    icons: Vec<MusicIcon>,
    clickables: Vec<Rect>,
    clips: usize,
    round_rects: Vec<(Rect, u32)>,
}

impl MusicDraw for Rec {
    fn fill(&mut self, _r: Rect, _c: u32) {
        self.fills += 1;
    }
    fn fill_round(&mut self, _r: Rect, _rad: u16, _c: u32) {
        self.rounds += 1;
        self.fills += 1;
        self.round_rects.push((_r, _c));
    }
    fn stroke_round(&mut self, _r: Rect, _rad: u16, _t: u16, _c: u32) {
        self.strokes += 1;
    }
    fn circle(&mut self, _cx: i32, _cy: i32, _r: i32, _c: u32) {
        self.circles += 1;
    }
    fn ring(&mut self, _cx: i32, _cy: i32, _r: i32, _t: i32, _c: u32) {
        self.circles += 1;
    }
    fn triangle(&mut self, _ax: i32, _ay: i32, _bx: i32, _by: i32, _cx: i32, _cy: i32, _c: u32) {
        self.fills += 1;
    }
    fn line(&mut self, _x0: i32, _y0: i32, _x1: i32, _y1: i32, _t: i32, _c: u32) {
        self.lines += 1;
    }
    fn text(&mut self, _r: Rect, s: &str, color: u32, scale: u16, bold: bool, align: TextAlign) {
        self.texts.push((s.to_string(), color, scale, bold, align));
        self.text_boxes.push((s.to_string(), _r, color, scale, bold));
    }
    fn text_width(&self, s: &str, scale: u16, _bold: bool) -> u16 {
        let mut w = 0u32;
        for ch in s.chars() {
            w += if ch.is_ascii() { 6 } else { 12 };
        }
        (w * u32::from(scale)).min(65_535) as u16
    }
    fn icon(&mut self, _r: Rect, icon: MusicIcon, _c: u32) {
        self.icons.push(icon);
    }
    fn set_clip(&mut self, _clip: Rect) {
        self.clips += 1;
    }
    fn set_clip_round(&mut self, _clip: Rect, _rad: u16) {
        self.clips += 1;
    }
    fn clear_clip(&mut self) {
        self.clips += 1;
    }
    fn clickable(&mut self, r: Rect) {
        self.clickables.push(r);
    }
}

fn has_text(rec: &Rec, needle: &str) -> bool {
    rec.texts.iter().any(|t| t.0.contains(needle))
}

fn render(m: &Music, c: Rect) -> Rec {
    let mut rec = Rec::default();
    paint(&mut rec, m, c, Some((4, 4)));
    rec
}

fn frame(c: Rect) -> ui::Frame {
    ui::frame_home(c)
}

fn player(c: Rect) -> ui::PlayerL {
    ui::player_layout(&frame(c))
}

// ===========================================================================
// 模型 / 状态机
// ===========================================================================

#[test]
fn default_state_matches_reference_home() {
    let m = Music::new();
    assert_eq!(m.page(), Page::Home);
    assert_eq!(m.page_title(), "首页");
    assert_eq!(m.current(), Some(0));
    assert!(!m.is_playing());
    assert_eq!(m.pos_ms(), 96_000);
    assert_eq!(m.duration_ms(), 279_000);
    assert_eq!(m.volume(), 72);
    assert_eq!(m.queue(), &[0, 1, 15]);
    assert_eq!(m.queue_pos(), 0);
    assert_eq!(m.up_next(2).as_slice(), &[1, 15]);
    assert_eq!(m.repeat(), RepeatMode::Off);
    assert!(!m.shuffle());
    assert!(!m.back_enabled());
    assert_eq!(m.dac_device(), 1);
    assert!(m.exclusive());
    assert!(m.dsd_dop());
    assert_eq!(m.quality(), 0);
    assert_eq!(m.dac_test(), 0);
    for id in [0u8, 3, 4, 12, 17] {
        assert!(m.is_liked(id), "track {id} should start liked");
    }
    assert!(!m.is_liked(1));
    assert_eq!(m.recent(), &[0, 3, 17, 4, 11]);
    assert_eq!(m.current_lyrics().map(|l| l.len()), Some(8));
}

#[test]
fn play_pause_tick_and_seek() {
    let mut m = Music::new();
    assert!(m.toggle_play());
    assert!(m.is_playing());
    let p0 = m.pos_ms();
    assert!(m.tick(250));
    assert_eq!(m.pos_ms(), p0 + 250);
    assert!(m.seek_permille(500));
    assert!(m.pos_ms() >= 139_000 && m.pos_ms() <= 140_000);
    assert!(m.seek_ms(1_000_000));
    assert_eq!(m.pos_ms(), m.duration_ms());
    // 已到末尾且正在播放：再按一次暂停；再按一次从头开始。
    assert!(m.toggle_play());
    assert!(!m.is_playing());
    assert!(m.toggle_play());
    assert!(m.is_playing());
    assert_eq!(m.pos_ms(), 0);
    assert!(m.seek_by(5_000));
    assert_eq!(m.pos_ms(), 5_000);
    assert!(m.seek_by(-10_000));
    assert_eq!(m.pos_ms(), 0);
    assert!(!m.seek_by(-1));
}

#[test]
fn tick_auto_advances_and_respects_repeat_modes() {
    let mut m = Music::new();
    m.toggle_play();
    m.seek_ms(m.duration_ms() - 100);
    assert!(m.tick(150));
    assert_eq!(m.current(), Some(1));
    assert!(m.is_playing());
    // 跳到队列末尾，循环关闭时停在末尾并暂停。
    assert!(m.next());
    assert_eq!(m.current(), Some(15));
    m.seek_ms(m.duration_ms() - 10);
    assert!(m.tick(20));
    assert_eq!(m.current(), Some(15));
    assert!(!m.is_playing());
    assert_eq!(m.pos_ms(), m.duration_ms());
    // next() 在队列末尾且未循环时停在末尾并暂停。
    assert!(m.next());
    assert_eq!(m.current(), Some(15));
    assert!(!m.is_playing());
    // 循环全部：next() 从末尾回绕到队首。
    m.cycle_repeat();
    assert_eq!(m.repeat(), RepeatMode::All);
    let first = m.queue()[0];
    let last_idx = (m.queue().len() - 1) as u8;
    assert!(m.jump_queue(last_idx));
    assert!(m.next());
    assert_eq!(m.current(), Some(first));
    assert!(m.is_playing());
    // tick 在循环全部下也从末尾回绕。
    assert!(m.jump_queue(last_idx));
    m.seek_ms(m.duration_ms() - 10);
    assert!(m.tick(20));
    assert_eq!(m.current(), Some(first));
    assert!(m.is_playing());
    // 单曲循环：重复当前曲目。
    m.cycle_repeat();
    assert_eq!(m.repeat(), RepeatMode::One);
    m.seek_ms(m.duration_ms() - 10);
    assert!(m.tick(20));
    assert_eq!(m.current(), Some(first));
    assert!(m.is_playing());
    assert!(m.pos_ms() < 1_000);
}

#[test]
fn next_prev_shuffle_and_queue() {
    let mut m = Music::new();
    let q = [m.queue()[0], m.queue()[1], m.queue()[2]];
    assert!(m.next());
    assert_eq!(m.current(), Some(q[1]));
    assert_eq!(m.queue_pos(), 1);
    // 未满 3 秒 -> 上一首。
    assert!(m.next());
    assert_eq!(m.current(), Some(q[2]));
    // 播过 3 秒再按上一首：回到当前曲目开头，不切歌。
    m.seek_ms(4_000);
    assert!(m.prev());
    assert_eq!(m.current(), Some(q[2]));
    assert_eq!(m.pos_ms(), 0);
    // 未满 3 秒（即使不在开头）按上一首：切到上一首，而不是回到当前开头。
    m.seek_ms(1_000);
    assert!(m.prev());
    assert_eq!(m.current(), Some(q[1]));
    assert!(m.prev());
    assert_eq!(m.current(), Some(q[0]));
    // 随机模式下下一首不能等于当前。
    m.toggle_shuffle();
    assert!(m.shuffle());
    for _ in 0..8 {
        let before = m.current();
        assert!(m.next());
        assert_ne!(m.current(), before);
        assert!(m.queue().contains(&m.current().unwrap()));
    }
    // 队列点击直接跳转。
    assert!(m.jump_queue(2));
    assert_eq!(m.current(), Some(15));
    assert_eq!(m.queue_pos(), 2);
    assert!(!m.jump_queue(9));
}

#[test]
fn play_track_play_list_play_all_and_shuffle_play() {
    let mut m = Music::new();
    m.goto(Page::AlbumDetail(2));
    let albums = Music::album_tracks(2);
    assert!(m.play_track(albums.as_slice()[1]));
    assert_eq!(m.current(), Some(albums.as_slice()[1]));
    assert_eq!(m.queue(), albums.as_slice());
    assert!(m.is_playing());
    assert!(m.plays(m.current().unwrap()) >= 1);

    let list = [4u8, 6, 8];
    assert!(m.play_list(&list, 6));
    assert_eq!(m.current(), Some(6));
    assert_eq!(m.queue(), &[4, 6, 8]);
    assert_eq!(m.queue_pos(), 1);
    assert!(!m.play_list(&[], 0));

    m.nav(Nav::Albums);
    m.goto(Page::AlbumDetail(1));
    assert!(m.play_all());
    assert_eq!(m.current(), Some(Music::album_tracks(1).as_slice()[0]));

    m.goto(Page::PlaylistDetail(0));
    assert!(m.shuffle_play());
    assert!(m.is_playing());
    let q = m.queue().to_vec();
    assert_eq!(q.len(), m.playlist_tracks(0).len().min(20));
    let mut sorted = q.clone();
    sorted.sort_unstable();
    let mut expect = m.playlist_tracks(0).as_slice().to_vec();
    expect.sort_unstable();
    assert_eq!(sorted, expect);
}

#[test]
fn likes_recent_and_smart_playlists() {
    let mut m = Music::new();
    let liked_before = m.page_tracks(Page::Liked).len();
    assert!(m.toggle_like(1));
    assert!(m.is_liked(1));
    assert!(m.toggle_like_current()); // track 0
    assert!(!m.is_liked(0));
    assert_eq!(m.page_tracks(Page::Liked).len(), liked_before);
    assert!(!m.toggle_like(200));

    // 最近播放：start_track 置顶。
    m.play_track(7);
    assert_eq!(m.recent()[0], 7);
    assert_eq!(m.plays(7), Music::track(7).base_plays + 1);
    assert_eq!(m.page_tracks(Page::Recent).as_slice()[0], 7);

    // 智能歌单 1（最常播放）长度 8 且按播放次数不增。
    let most = m.playlist_tracks(3);
    assert_eq!(most.len(), 8);
    for w in most.as_slice().windows(2) {
        assert!(m.plays(w[0]) >= m.plays(w[1]));
    }
    // 智能歌单 2（最近添加）8 首，added_rank 不降。
    let recent_added = m.playlist_tracks(4);
    assert_eq!(recent_added.len(), 8);
    for w in recent_added.as_slice().windows(2) {
        assert!(Music::track(w[0]).added_rank <= Music::track(w[1]).added_rank);
    }
    // 智能歌单 3（高解析）：全部 >= 24 bit。
    let hires = m.playlist_tracks(5);
    assert!(!hires.is_empty());
    for &id in hires.as_slice() {
        assert!(Music::track(id).bits >= 24);
    }
    // 普通歌单 0 固定曲目。
    assert_eq!(m.playlist_tracks(0).len(), usize::from(Music::playlist(0).len));
}

#[test]
fn search_keyboard_and_escape_layers() {
    let mut m = Music::new();
    assert_eq!(m.search_text(), "");
    assert!(m.key(b'/'));
    assert_eq!(m.page(), Page::Search);
    assert!(m.search_focused());
    for b in b"night" {
        assert!(m.key(*b));
    }
    assert_eq!(m.search_text(), "night");
    let hits = m.search_tracks();
    assert!(!hits.is_empty());
    assert!(hits.as_slice().iter().any(|&id| Music::track(id).title.to_lowercase().contains("night")));
    assert!(m.search_albums().is_empty() || m.search_albums().len() <= ALBUM_COUNT);
    // 退格。
    assert!(m.key(0x08));
    assert_eq!(m.search_text(), "nigh");
    // Esc：先失焦并清空查询，页面留在搜索；再次 Esc 返回上一页。
    assert!(m.key(0x1B));
    assert!(!m.search_focused());
    assert_eq!(m.search_text(), "");
    assert_eq!(m.page(), Page::Search);
    assert!(m.key(0x1B));
    assert_eq!(m.page(), Page::Home);
    // 非聚焦时空格播放/暂停。
    assert!(m.key(b' '));
    assert!(m.is_playing());
    // 搜索上限 32 字节。
    m.begin_search();
    for _ in 0..40 {
        m.key(b'a');
    }
    assert_eq!(m.search_text().len(), 32);
}

#[test]
fn navigation_history_and_open_root() {
    let mut m = Music::new();
    assert!(!m.back());
    assert!(m.goto(Page::Albums));
    assert!(m.back_enabled());
    assert!(m.goto(Page::AlbumDetail(0)));
    assert_eq!(m.page(), Page::AlbumDetail(0));
    assert!(m.back());
    assert_eq!(m.page(), Page::Albums);
    assert!(m.back());
    assert_eq!(m.page(), Page::Home);
    assert!(!m.back_enabled());

    let navs: [(Nav, Page); 11] = [
        (Nav::Home, Page::Home),
        (Nav::Tracks, Page::Tracks),
        (Nav::Library, Page::Tracks),
        (Nav::Albums, Page::Albums),
        (Nav::Artists, Page::Artists),
        (Nav::Genres, Page::Genres),
        (Nav::Folders, Page::Folders),
        (Nav::Liked, Page::Liked),
        (Nav::Recent, Page::Recent),
        (Nav::Playlist(2), Page::PlaylistDetail(2)),
        (Nav::PinnedAlbum(0), Page::AlbumDetail(0)),
    ];
    for (nav, page) in navs {
        m.nav(nav);
        assert_eq!(m.page(), page);
        assert!(!m.back_enabled(), "nav resets history");
    }
    m.nav(Nav::Profile);
    assert_eq!(m.page(), Page::Settings);
    m.nav(Nav::Settings);
    assert_eq!(m.page(), Page::Settings);
    // page_tracks 覆盖全部页面种类。
    for p in [
        Page::Tracks,
        Page::Liked,
        Page::Recent,
        Page::Queue,
        Page::AlbumDetail(0),
        Page::ArtistDetail(0),
        Page::GenreDetail(0),
        Page::FolderDetail(0),
        Page::PlaylistDetail(0),
    ] {
        assert!(!m.page_tracks(p).is_empty(), "page {p:?} should have tracks");
    }
}

#[test]
fn audio_settings_state_machine() {
    let mut m = Music::new();
    assert!(m.select_device(0));
    assert_eq!(m.dac_device(), 0);
    assert!(!m.select_device(0));
    assert!(m.select_device(99));
    assert_eq!(m.dac_device(), 3);
    assert!(m.set_exclusive(false));
    assert!(!m.exclusive());
    assert!(!m.set_exclusive(false));
    assert!(m.toggle_dsd_dop());
    assert!(!m.dsd_dop());
    assert!(m.set_quality(2));
    assert_eq!(m.quality(), 2);
    assert!(m.set_quality(99));
    assert_eq!(m.quality(), 3);
    assert!(!m.set_quality(3));
    assert!(m.test_dac());
    assert_eq!(m.dac_test(), 1);
    // 换设备清空测试状态。
    m.select_device(1);
    assert_eq!(m.dac_test(), 0);
}

#[test]
fn tick_advances_lyrics_index() {
    let mut m = Music::new();
    // Northern Lights 歌词组（8 行）：0 / 18 / 42 / 78 / 120 / 162 / 208 / 250 秒。
    m.seek_ms(0);
    assert_eq!(m.lyrics_index(), 0);
    m.seek_ms(70_000);
    assert_eq!(m.lyrics_index(), 2);
    m.seek_ms(280_000);
    assert_eq!(m.lyrics_index(), 7);
}

// ===========================================================================
// 绘制
// ===========================================================================

#[test]
fn paint_home_and_shared_chrome() {
    let m = Music::new();
    let c = content();
    let rec = render(&m, c);
    assert!(rec.fills > 40);
    assert!(rec.rounds >= 2);
    assert!(rec.clickables.len() > 20);
    // 顶部 9 个功能胶囊标签与 ORIGIN 品牌（旧侧栏入口全部在顶部，文案与页面一一对应）。
    assert_eq!(ui::NAV_TAB_COUNT, 9);
    for tab in ui::NAV_TABS {
        assert!(has_text(&rec, tab), "nav tab {tab}");
    }
    assert!(has_text(&rec, "ORIGIN"));
    assert!(!has_text(&rec, "Channels"));
    assert!(!has_text(&rec, "Audio Formats"));
    assert!(has_text(&rec, "ORIGIN"));
    // 第二行工具条。
    assert!(has_text(&rec, "Favorites"));
    assert!(has_text(&rec, "Album Artist"));
    assert!(has_text(&rec, "Add filter"));
    assert!(has_text(&rec, "11 albums"));
    assert!(has_text(&rec, "20 tracks"));
    // 专辑网格：专辑标题与艺人。
    let a0 = Music::album(0);
    assert!(has_text(&rec, a0.title));
    assert!(has_text(&rec, Music::artist_name(a0.artist)));
    // 播放器底栏仍然存在，但底部信息条（格式/码率/路径/输出设备）已整体移除。
    assert!(has_text(&rec, "Northern Lights"));
    assert!(!has_text(&rec, "24 bit · 96 kHz · 3.1 Mb/s"));
    assert!(!has_text(&rec, "位完美"));
    let f = frame(c);
    let stray: Vec<_> = rec.text_boxes.iter()
        .filter(|(_, r, _, _, _)| {
            r.origin.y.0 >= f.player.origin.y.0 + 62
                && r.origin.y.0 < f.player.origin.y.0 + f.player.h.0
        })
        .map(|(s, r, _, _, _)| (s.as_str(), r.origin.y.0))
        .collect();
    assert!(stray.is_empty(), "普通页面播放栏不再绘制底部信息条文字: {stray:?}");
    // 旧首页/侧栏/顶栏文案在首页不再出现。
    assert!(!has_text(&rec, "Aurora Music"));
    assert!(!has_text(&rec, "BETA"));
    assert!(!has_text(&rec, "下午好，Alex"));
    assert!(!has_text(&rec, "音乐资料库"));
    assert!(!has_text(&rec, "固定专辑"));
    assert!(!has_text(&rec, "我的收藏"));
    assert!(!has_text(&rec, "最近播放"));
    assert!(!has_text(&rec, "全部播放"));
    assert!(rec.icons.iter().any(|i| *i == MusicIcon::Play));
    assert!(rec.icons.iter().any(|i| *i == MusicIcon::Search));
    assert!(rec.icons.iter().any(|i| *i == MusicIcon::Grid));
    assert!(rec.icons.iter().any(|i| *i == MusicIcon::List));
    assert!(rec.icons.iter().any(|i| *i == MusicIcon::Funnel));
    assert!(rec.icons.iter().any(|i| *i == MusicIcon::Back));
    assert!(rec.icons.iter().any(|i| *i == MusicIcon::Gear));
}

#[test]
fn paint_every_page_has_content_and_clickables() {
    let c = content();
    let routes: &[(&str, Nav)] = &[
        ("Tracks", Nav::Tracks),
        ("Albums", Nav::Albums),
        ("Artists", Nav::Artists),
        ("Genres", Nav::Genres),
        ("Folders", Nav::Folders),
        ("Liked", Nav::Liked),
        ("Recent", Nav::Recent),
        ("Settings", Nav::Settings),
    ];
    for (name, nav) in routes {
        let mut m = Music::new();
        m.nav(*nav);
        let rec = render(&m, c);
        assert!(rec.fills > 8, "{name} should paint backgrounds");
        assert!(rec.clickables.len() > 15, "{name} should expose click targets");
        for tab in ui::NAV_TABS {
            assert!(has_text(&rec, tab), "{name} keeps shared top nav tab {tab}");
        }
        assert!(!has_text(&rec, "Aurora Music"), "{name} drops old top bar");
        assert!(!has_text(&rec, "音乐资料库"), "{name} drops old sidebar");
        assert_ne!(rec.texts.len(), 0, "{name}");
    }
    // 详情页与队列/搜索/歌词。
    let mut m = Music::new();
    let details: &[(Page, &str)] = &[
        (Page::AlbumDetail(0), "Golden Hours"),
        (Page::ArtistDetail(0), "The Velvet Harbor"),
        (Page::GenreDetail(0), "Electronic"),
        (Page::FolderDetail(0), "Music"),
        (Page::PlaylistDetail(0), "夜间驾驶"),
        (Page::PlaylistDetail(3), "最常播放"),
        (Page::Queue, "播放队列"),
    ];
    for (page, needle) in details {
        m.goto(*page);
        let rec = render(&m, c);
        assert!(has_text(&rec, needle), "{page:?} should contain {needle}");
        assert!(rec.clickables.len() > 15);
        m.nav(Nav::Home);
    }
    // 搜索页（空查询 + 有结果）。
    m.begin_search();
    let rec = render(&m, c);
    assert!(has_text(&rec, "搜索你的资料库"));
    for b in b"velvet" {
        m.key(*b);
    }
    assert_eq!(m.page(), Page::Search);
    let rec = render(&m, c);
    assert!(has_text(&rec, "的搜索结果"));
    assert!(has_text(&rec, "曲目"));
}

#[test]
fn paint_settings_page_full_details() {
    let mut m = Music::new();
    m.nav(Nav::Settings);
    let rec = render(&m, content());
    for needle in [
        "音频设置",
        "会话内模拟 · 未接声卡",
        "输出设备",
        "USB DAC",
        "Speakers · USB",
        "384 kHz · 32 bit",
        "Monitor",
        "音频输出",
        "独占模式 (Exclusive)",
        "DSD over PCM (DoP)",
        "解码质量",
        "自动",
        "最高",
        "均衡",
        "兼容",
        "设备测试与状态",
        "位完美路径",
        "输出设备",
        "DSD 码流",
        "DSD64 · DoP 封装",
        "测试输出",
        "尚未测试输出",
    ] {
        assert!(has_text(&rec, needle), "settings page should show {needle}");
    }
    m.test_dac();
    let rec = render(&m, content());
    assert!(has_text(&rec, "已测试"));
    assert!(has_text(&rec, "测试音已发送到"));
}

#[test]
fn paint_lyrics_page_matches_reference_layout_and_empty_state() {
    let mut m = Music::new();
    m.toggle_lyrics();
    let c = content();
    let rec = render(&m, c);
    let lp = ui::lyrics_page_layout(c);
    // 整页切换：顶栏被整片替代，不再出现旧弹窗标题与关闭 X。
    assert!(!has_text(&rec, "全部曲目"));
    assert!(!has_text(&rec, "首页"));
    assert!(!rec.text_boxes.iter().any(|t| t.0 == "歌词"), "must not be a modal titled 歌词");
    assert!(!rec.icons.contains(&MusicIcon::Close), "no popup close X on full-page lyrics");

    // 左侧：标题在大封面上方，封面居中于左半区；艺人胶囊位于封面下方、波形条上方。
    let (_, title_box, title_col, title_scale, title_bold) = rec
        .text_boxes
        .iter()
        .find(|t| t.0 == "Northern Lights")
        .map(|t| (&t.0, t.1, t.2, t.3, t.4))
        .expect("track title on lyrics page");
    assert_eq!(title_col, Palette::NOW_TITLE);
    assert_eq!(title_scale, 2);
    assert!(title_bold);
    assert!(title_box.origin.y.0 + title_box.h.0 <= lp.cover.origin.y.0);
    let mid = lp.page.origin.x.0 + lp.page.w.0 / 2;
    assert!(lp.cover.origin.x.0 + lp.cover.w.0 <= mid, "cover stays in left column");
    assert!(lp.cover.w.0 >= 200 && lp.cover.h.0 == lp.cover.w.0);
    let (_, artist_box, artist_col, _, _) = rec
        .text_boxes
        .iter()
        .find(|t| t.0 == "Artist: The Velvet Harbor")
        .map(|t| (&t.0, t.1, t.2, t.3, t.4))
        .expect("artist capsule label");
    assert_eq!(artist_col, Palette::NOW_PILL_TEXT);
    assert!(artist_box.origin.y.0 >= lp.cover.origin.y.0 + lp.cover.h.0);
    assert!(artist_box.origin.y.0 + artist_box.h.0 <= lp.wave.origin.y.0);
    assert!(rec.clickables.contains(&lp.wave), "waveform is clickable seek");
    assert!(
        rec.round_rects.iter().any(|(r, col)| *col == Palette::NOW_PILL_BG
            && r.origin.x.0 >= lp.artist.origin.x.0
            && r.origin.x.0 + r.w.0 <= lp.artist.origin.x.0 + lp.artist.w.0
            && r.origin.y.0 == lp.artist.origin.y.0
            && r.h.0 == lp.artist.h.0),
        "artist pill background"
    );
    assert!(
        rec.round_rects.iter().any(|(_, col)| *col == Palette::NOW_WAVE),
        "played waveform bars use bright cyan"
    );
    assert!(
        rec.round_rects.iter().any(|(_, col)| *col == Palette::NOW_WAVE_DIM),
        "unplayed waveform bars use dim teal"
    );
    // 右上角折叠按钮：页内右上留 16px 右边距/14px 上边距，36×36 圆角底，可点击。
    assert_eq!(lp.collapse.w.0, 36);
    assert_eq!(lp.collapse.h.0, 36);
    assert_eq!(lp.collapse.origin.x.0 + lp.collapse.w.0, lp.page.origin.x.0 + lp.page.w.0 - 16);
    assert_eq!(lp.collapse.origin.y.0, lp.page.origin.y.0 + 14);
    assert!(rec.clickables.contains(&lp.collapse), "collapse button clickable");
    assert!(
        rec.round_rects.iter().any(|(r, col)| *r == lp.collapse && *col == Palette::NOW_BTN_BG),
        "collapse button base fill"
    );
    assert!(rec.lines >= 2, "collapse chevron drawn with two strokes");

    // 播放栏底条信息整体移除，仅在歌词页右栏底部绘制格式/码率/路径/输出设备；播放栏缩为 72px。
    let f = frame(c);
    assert_eq!(f.player.h.0, 72, "移除底条后播放栏只保留主控制区高度");
    assert!(
        !rec.text_boxes.iter().any(|(_, r, _, _, _)| {
            r.origin.y.0 >= f.player.origin.y.0 + 62
                && r.origin.y.0 < f.player.origin.y.0 + f.player.h.0
        }),
        "player bar has no footer text row on any page"
    );
    assert!(
        !rec.clickables.iter().any(|r| {
            r.origin.y.0 >= f.player.origin.y.0 + 62
                && r.origin.y.0 < f.player.origin.y.0 + f.player.h.0
        }),
        "player bar has no clickable footer chip on any page"
    );
    assert_eq!(lp.info.origin.x.0, lp.lyrics.origin.x.0);
    assert_eq!(
        lp.info.origin.x.0 + lp.info.w.0,
        lp.page.origin.x.0 + lp.page.w.0 - 16
    );
    assert_eq!(lp.info.origin.y.0 + lp.info.h.0 + 10, lp.wave.origin.y.0);
    assert!(lp.lyrics.origin.y.0 + lp.lyrics.h.0 <= lp.info.origin.y.0);
    let fmt_box = rec
        .text_boxes
        .iter()
        .find(|t| t.0 == "FLAC")
        .map(|t| t.1)
        .expect("format chip text moved to lyrics info");
    assert_eq!(fmt_box, lp.info_fmt);
    let quality_box = rec
        .text_boxes
        .iter()
        .find(|t| t.0 == "24 bit · 96 kHz · 3.1 Mb/s")
        .map(|t| t.1)
        .expect("quality text moved to lyrics info");
    assert_eq!(quality_box, lp.info_quality);
    let t0 = Music::track(0);
    let path_box = rec
        .text_boxes
        .iter()
        .find(|t| t.0 == t0.path)
        .map(|t| t.1)
        .expect("track path moved to lyrics info");
    assert_eq!(path_box, lp.info_path);
    let out_box = rec
        .text_boxes
        .iter()
        .find(|t| t.0.contains("USB DAC"))
        .map(|t| t.1)
        .expect("output chip text moved to lyrics info");
    assert!(out_box.origin.x.0 >= lp.info_output.origin.x.0
        && out_box.origin.x.0 + out_box.w.0 <= lp.info_output.origin.x.0 + lp.info_output.w.0);
    assert!(out_box.origin.y.0 >= lp.info_output.origin.y.0
        && out_box.origin.y.0 + out_box.h.0 <= lp.info_output.origin.y.0 + lp.info_output.h.0);
    // 输出设备胶囊排在格式胶囊/码率文本之前（用户截图：把 1 放到 2 前面）。
    assert!(
        lp.info_output.origin.x.0 + lp.info_output.w.0 < lp.info_fmt.origin.x.0,
        "output chip must precede format chip"
    );
    assert!(
        lp.info_fmt.origin.x.0 + lp.info_fmt.w.0 <= lp.info_quality.origin.x.0,
        "format chip must precede quality text"
    );
    assert_eq!(lp.info_output.origin.x.0, lp.info.origin.x.0);
    assert!(rec.clickables.contains(&lp.info_output), "moved output chip clickable");

    // 右侧：当前行（96s → 第 4 行）白色加粗，其余行灰色；全部在右半区。
    let (_, active_box, active_col, active_scale, active_bold) = rec
        .text_boxes
        .iter()
        .find(|t| t.0 == "把此刻 留在这条街")
        .map(|t| (&t.0, t.1, t.2, t.3, t.4))
        .expect("active lyric line");
    assert_eq!(active_col, Palette::NOW_LYRIC_ACTIVE);
    assert_eq!(active_scale, 1);
    assert!(active_bold, "current lyric must be bold");
    assert!(active_box.origin.x.0 >= lp.lyrics.origin.x.0);
    assert!(active_box.origin.x.0 >= lp.cover.origin.x.0 + lp.cover.w.0);
    let (_, other_col, _, other_bold) = rec
        .text_boxes
        .iter()
        .find(|t| t.0 == "霓虹沉入海面")
        .map(|t| (&t.0, t.2, t.3, t.4))
        .expect("inactive lyric line");
    assert_eq!(other_col, Palette::NOW_LYRIC);
    assert!(!other_bold);

    // 不同窗口尺寸（含 760×560 最小窗口）下两栏不重叠，标题/胶囊/波形/歌词都留在页面内。
    for (w, h) in [(760u16, 560u16), (1200, 660), (1440, 900)] {
        let cc = Rect {
            origin: Point { x: Px(0), y: Px(0) },
            w: Px(w),
            h: Px(h),
        };
        let lp2 = ui::lyrics_page_layout(cc);
        let mid2 = lp2.page.origin.x.0 + lp2.page.w.0 / 2;
        assert!(lp2.title.origin.y.0 + lp2.title.h.0 <= lp2.cover.origin.y.0, "{w}x{h} title above cover");
        assert!(lp2.cover.origin.x.0 + lp2.cover.w.0 <= mid2, "{w}x{h} cover left");
        assert!(lp2.artist.origin.y.0.checked_add(lp2.artist.h.0).unwrap() <= lp2.wave.origin.y.0, "{w}x{h} pill above wave");
        assert!(lp2.wave.origin.x.0 + lp2.wave.w.0 <= lp2.lyrics.origin.x.0, "{w}x{h} wave left of lyrics");
        assert!(lp2.lyrics.origin.x.0 > lp2.cover.origin.x.0 + lp2.cover.w.0, "{w}x{h} lyrics right of cover");
        assert!(lp2.lyrics.origin.y.0 + lp2.lyrics.h.0 <= lp2.page.origin.y.0 + lp2.page.h.0, "{w}x{h} lyrics inside page");
        assert_eq!(lp2.info.origin.x.0, lp2.lyrics.origin.x.0, "{w}x{h} info aligned with lyrics");
        assert_eq!(
            lp2.info.origin.x.0 + lp2.info.w.0,
            lp2.page.origin.x.0 + lp2.page.w.0 - 16,
            "{w}x{h} info right aligned"
        );
        assert!(lp2.lyrics.origin.y.0 + lp2.lyrics.h.0 <= lp2.info.origin.y.0, "{w}x{h} info below lyrics");
        assert!(lp2.info.origin.y.0 + lp2.info.h.0 <= lp2.wave.origin.y.0, "{w}x{h} info above wave");
        assert!(lp2.info.origin.y.0 + lp2.info.h.0 <= lp2.page.origin.y.0 + lp2.page.h.0, "{w}x{h} info inside page");
        assert!(lp2.info_fmt.w.0 > 0 && lp2.info_quality.w.0 > 0 && lp2.info_path.w.0 > 0, "{w}x{h} info rects sized");
        assert!(
            lp2.info_output.origin.x.0 + lp2.info_output.w.0 < lp2.info_fmt.origin.x.0
                && lp2.info_fmt.origin.x.0 + lp2.info_fmt.w.0 <= lp2.info_quality.origin.x.0,
            "{w}x{h} info order output-format-quality"
        );
        let rec2 = render(&m, cc);
        assert!(rec2.text_boxes.iter().any(|t| t.0 == "把此刻 留在这条街" && t.4), "{w}x{h} active lyric visible");
        assert!(rec2.text_boxes.iter().any(|t| t.0 == "Northern Lights"), "{w}x{h} title visible");
    }

    // 切到无歌词曲目：整页空态。
    m.toggle_lyrics();
    m.play_track(2);
    m.toggle_lyrics();
    let rec = render(&m, c);
    assert!(has_text(&rec, "这首曲目没有同步歌词"));
    assert!(!has_text(&rec, "把此刻 留在这条街"));
    // 空歌词态也保留右下信息行（当前曲目的格式/路径/输出设备）。
    let t2 = Music::track(2);
    assert!(rec.text_boxes.iter().any(|t| t.0 == t2.path));
    assert!(rec.text_boxes.iter().any(|t| t.0.contains("USB DAC")));
    assert!(rec.clickables.contains(&lp.info_output));
}

#[test]
fn paint_survives_multiple_window_sizes_and_hover() {
    let mut m = Music::new();
    for (w, h) in [(800u16, 600u16), (1024, 720), (1440, 900)] {
        let c = Rect {
            origin: Point {
                x: Px(10),
                y: Px(20),
            },
            w: Px(w),
            h: Px(h),
        };
        for pointer in [None, Some((10, 20)), Some((w / 2, h / 2))] {
            let mut rec = Rec::default();
            paint(&mut rec, &m, c, pointer);
            assert!(rec.fills > 20);
            assert!(has_text(&rec, "专辑"));
            assert!(has_text(&rec, "艺人"));
        }
        m.nav(Nav::Settings);
        let rec = render(&m, c);
        assert!(has_text(&rec, "音频设置"));
        m.nav(Nav::Home);
    }
}

// ===========================================================================
// 命中 / 悬停 / 点击
// ===========================================================================

#[test]
fn hit_at_reports_expected_targets() {
    let m = Music::new();
    let c = content();
    let f = frame(c);
    let l = player(c);
    assert_eq!(m.hit_at_for_test(c, &center(l.play)), Some(Hit::Top(PlayerHit::PlayPause)));
    assert_eq!(ui::hit_at(&m, c, center(l.next).0, center(l.next).1), Some(Hit::Top(PlayerHit::Next)));
    assert_eq!(ui::hit_at(&m, c, center(l.prev).0, center(l.prev).1), Some(Hit::Top(PlayerHit::Prev)));
    assert_eq!(ui::hit_at(&m, c, center(l.cover).0, center(l.cover).1), Some(Hit::Top(PlayerHit::Cover)));
    assert_eq!(ui::hit_at(&m, c, center(l.like).0, center(l.like).1), Some(Hit::Top(PlayerHit::Like)));
    assert_eq!(ui::hit_at(&m, c, center(l.dlyrics).0, center(l.dlyrics).1), Some(Hit::Top(PlayerHit::DesktopLyrics)));
    // 普通页面播放栏已无底条信息，底部留白区不再命中输出设备 chip。
    assert_eq!(
        ui::hit_at(&m, c, f.player.origin.x.0 + f.player.w.0 - 40, f.player.origin.y.0 + f.player.h.0 - 6),
        None
    );
    assert_eq!(ui::control_rect(&m, c, Hit::Top(PlayerHit::Output)), None);
    // 首页顶栏与第二行工具条。
    let hl = ui::home_layout(&f);
    assert_eq!(ui::hit_at(&m, c, center(hl.search).0, center(hl.search).1), Some(Hit::Search));
    // 顶栏左侧已去掉返回按钮：旧返回位置现在是搜索热区（返回只在首页第二行工具条保留）。
    assert_eq!(
        ui::hit_at(&m, c, hl.inner_x + 4, f.c.origin.y.0 + 22),
        Some(Hit::Search),
        "顶栏左侧旧返回区域应归搜索，不再返回 Hit::Back"
    );
    assert_eq!(ui::hit_at(&m, c, center(hl.gear).0, center(hl.gear).1), Some(Hit::SettingsGear));
    assert_eq!(ui::hit_at(&m, c, center(hl.logo).0, center(hl.logo).1), Some(Hit::HomeLogo));
    assert_eq!(ui::hit_at(&m, c, center(hl.profile).0, center(hl.profile).1), Some(Hit::Profile));
    assert!((hl.tabs[8].origin.x.0 + hl.tabs[8].w.0) <= hl.profile.origin.x.0, "tabs must not overlap profile");
    assert_eq!(ui::hit_at(&m, c, center(hl.tabs[1]).0, center(hl.tabs[1]).1), Some(Hit::HomeTab(1)));
    assert_eq!(ui::hit_at(&m, c, center(hl.tabs[6]).0, center(hl.tabs[6]).1), Some(Hit::HomeTab(6)));
    assert_eq!(ui::hit_at(&m, c, center(hl.fav).0, center(hl.fav).1), Some(Hit::HomeFav));
    assert_eq!(ui::hit_at(&m, c, center(hl.grid_btn).0, center(hl.grid_btn).1), Some(Hit::HomeGrid));
    assert_eq!(ui::hit_at(&m, c, center(hl.list_btn).0, center(hl.list_btn).1), Some(Hit::HomeList));
    // 第一张专辑卡命中。
    let card0 = ui::home_card_rect(&hl, 0, 0);
    assert_eq!(ui::hit_at(&m, c, center(card0).0, center(card0).1), Some(Hit::AlbumCard(0)));
    // 品牌处无命中。
    assert_eq!(ui::hit_at(&m, c, 10, 10), None);
    // 悬停矩形与操作尺寸一致。
    assert_eq!(m.hover_rect(c, center(l.play).0, center(l.play).1), Some(l.play));
    assert_eq!(m.hover_rect(c, 10, 10), None);
    assert_eq!(m.hover_rect(c, center(hl.fav).0, center(hl.fav).1), Some(hl.fav));
    assert_eq!(m.hover_rect(c, center(card0).0, center(card0).1), Some(card0));
}

trait HitTestExt {
    fn hit_at_for_test(&self, c: Rect, p: &(u16, u16)) -> Option<Hit>;
}

impl HitTestExt for Music {
    fn hit_at_for_test(&self, c: Rect, p: &(u16, u16)) -> Option<Hit> {
        ui::hit_at(self, c, p.0, p.1)
    }
}

#[test]
fn click_player_bar_controls() {
    let c = content();
    let l = player(c);
    let mut m = Music::new();
    assert!(click_at(&mut m, c, l.play));
    assert!(m.is_playing());
    assert!(click_at(&mut m, c, l.play));
    assert!(!m.is_playing());
    assert!(click_at(&mut m, c, l.next));
    assert_eq!(m.current(), Some(1));
    assert!(click_at(&mut m, c, l.prev));
    assert_eq!(m.current(), Some(0));
    assert!(click_at(&mut m, c, l.shuffle));
    assert!(m.shuffle());
    assert!(click_at(&mut m, c, l.shuffle));
    assert!(!m.shuffle());
    assert!(click_at(&mut m, c, l.repeat));
    assert_eq!(m.repeat(), RepeatMode::All);
    assert!(click_at(&mut m, c, l.repeat));
    assert_eq!(m.repeat(), RepeatMode::One);
    assert!(click_at(&mut m, c, l.like));
    assert!(!m.is_liked(0));
    // 进度条 75%。
    let sx = l.seek.origin.x.0 + l.seek.w.0 * 3 / 4;
    let sy = l.seek.origin.y.0 + l.seek.h.0 / 2;
    assert!(m.click(c, sx, sy));
    let dur = m.duration_ms();
    assert!(m.pos_ms() > dur / 2, "seek should move near 75%: {}", m.pos_ms());
    // 音量条 50%。
    let vx = l.vol_bar.origin.x.0 + l.vol_bar.w.0 / 2;
    let vy = l.vol_bar.origin.y.0 + l.vol_bar.h.0 / 2;
    assert!(m.click(c, vx, vy));
    assert!(m.volume() >= 45 && m.volume() <= 55, "volume={}", m.volume());
    // 整页歌词开关：封面/歌词按钮进入，再点同一按钮或 Esc 退出；不再有弹窗关闭 X。
    assert!(click_at(&mut m, c, l.lyrics));
    assert!(m.lyrics_open());
    let lp = ui::lyrics_page_layout(c);
    // 点击歌词正文不会像弹窗那样“点外面就关”。
    assert!(!m.click(c, lp.lyrics.origin.x.0 + 40, lp.lyrics.origin.y.0 + 40));
    assert!(m.lyrics_open());
    // 整页歌词里底部播放栏仍可用：点播放键切换播放状态。
    let was_playing = m.is_playing();
    assert!(click_at(&mut m, c, l.play));
    assert_eq!(m.is_playing(), !was_playing);
    // 点击队列按钮整页切到队列页（自动退出歌词）。
    assert!(click_at(&mut m, c, l.queue));
    assert_eq!(m.page(), Page::Queue);
    assert!(!m.lyrics_open());
    // 回到首页重新进入，再点歌词按钮退出。
    assert!(m.nav(Nav::Home));
    assert!(click_at(&mut m, c, l.lyrics));
    assert!(m.lyrics_open());
    assert!(click_at(&mut m, c, l.lyrics));
    assert!(!m.lyrics_open());
    // Esc 也退出整页歌词。
    assert!(click_at(&mut m, c, l.lyrics));
    assert!(m.key(0x1B));
    assert!(!m.lyrics_open());
    // 队列按钮；普通页面已无底条输出设备 chip。
    assert!(click_at(&mut m, c, l.queue));
    assert_eq!(m.page(), Page::Queue);
    let f = frame(c);
    assert!(
        !m.click(c, f.player.origin.x.0 + f.player.w.0 - 40, f.player.origin.y.0 + f.player.h.0 - 6),
        "底条留白区点击不应触发输出设备 chip"
    );
    assert_eq!(m.page(), Page::Queue);
}

#[test]
fn click_topbar_search_and_back() {
    let c = content();
    let f = frame(c);
    let mut m = Music::new();
    assert!(click_at(&mut m, c, ui::home_layout(&f).search));
    assert_eq!(m.page(), Page::Search);
    assert!(m.search_focused());
    for b in b"night" {
        m.key(*b);
    }
    let sl = ui::search_layout(&m, &f);
    assert!(!sl.tracks.is_empty());
    let v = ui::view_rect(&f, Page::Search);
    let row = Rect {
        origin: Point {
            x: Px(v.origin.x.0 + ui::MAIN_PAD),
            y: Px(sl.tracks_y as u16),
        },
        w: Px(v.w.0 - ui::MAIN_PAD * 2),
        h: Px(ui::ROW_H),
    };
    let first = sl.tracks.as_slice()[0];
    assert!(click_at(&mut m, c, row));
    assert_eq!(m.current(), Some(first));
    // 顶部导航已去掉返回按钮：点「首页」标签回首页。
    assert!(click_at(&mut m, c, ui::home_layout(&f).tabs[0]));
    assert_eq!(m.page(), Page::Home);
    // 设置齿轮与 ORIGIN 标志。
    assert!(click_at(&mut m, c, ui::home_layout(&f).gear));
    assert_eq!(m.page(), Page::Settings);
    m.nav(Nav::Home);
    assert!(!click_at(&mut m, c, ui::home_layout(&f).logo));
    assert_eq!(m.page(), Page::Home);
}

#[test]
fn click_top_nav_tabs_cover_all_former_sidebar_entries() {
    let c = content();
    let f = frame(c);
    let hl = ui::home_layout(&f);
    let mut m = Music::new();
    // 旧侧栏六大磁贴 + 音乐资料库 + 3 个歌单行 + 收藏/最近 + 固定专辑 + 用户条：
    // 全部改由顶部 9 个功能标签 / 头像入口承载，标签文案与目标页面一一对应。
    let expect = [
        Page::Home,
        Page::Tracks,
        Page::Albums,
        Page::Artists,
        Page::Genres,
        Page::Folders,
        Page::Playlists,
        Page::Liked,
        Page::Recent,
    ];
    for (i, page) in expect.iter().enumerate() {
        // 先离开目标页，确保点击标签会真正触发导航。
        m.nav(Nav::Settings);
        assert!(click_at(&mut m, c, hl.tabs[i]), "tab {i} ({})", ui::NAV_TABS[i]);
        assert_eq!(m.page(), *page, "tab {i} ({})", ui::NAV_TABS[i]);
    }
    // 旧侧栏底部的用户条 → 顶部头像。
    m.nav(Nav::Home);
    assert!(click_at(&mut m, c, hl.profile));
    assert_eq!(m.page(), Page::Settings);
    // 固定专辑仍可从歌单/专辑页进入。
    m.nav(Nav::PinnedAlbum(0));
    assert_eq!(m.page(), Page::AlbumDetail(0));
    m.nav(Nav::PinnedAlbum(2));
    assert_eq!(m.page(), Page::AlbumDetail(2));
    m.nav(Nav::Library);
    assert_eq!(m.page(), Page::Tracks);
}

#[test]
fn click_home_tabs_toolbar_and_album_grid() {
    let c = content();
    let f = frame(c);
    let mut m = Music::new();
    let hl = ui::home_layout(&f);

    // 搜索入口。
    assert!(click_at(&mut m, c, hl.search));
    assert_eq!(m.page(), Page::Search);
    m.nav(Nav::Home);

    // 9 个胶囊标签逐一点击，文案与页面一一对应。
    let expect = [
        Page::Home,
        Page::Tracks,
        Page::Albums,
        Page::Artists,
        Page::Genres,
        Page::Folders,
        Page::Playlists,
        Page::Liked,
        Page::Recent,
    ];
    for (i, page) in expect.iter().enumerate() {
        m.nav(Nav::Settings);
        assert!(click_at(&mut m, c, hl.tabs[i]), "tab {i}");
        assert_eq!(m.page(), *page, "tab {i}");
    }
    m.nav(Nav::Home);
    // 当前页（Home）标签不改变页面。
    assert!(!click_at(&mut m, c, hl.tabs[0]));
    assert_eq!(m.page(), Page::Home);

    // 工具条：Favorites → Liked → 顶部「首页」标签回首页；网格/列表按钮。
    assert!(click_at(&mut m, c, hl.fav));
    assert_eq!(m.page(), Page::Liked);
    assert!(click_at(&mut m, c, hl.tabs[0]));
    assert_eq!(m.page(), Page::Home);
    assert!(!click_at(&mut m, c, hl.grid_btn));
    assert!(click_at(&mut m, c, hl.list_btn));
    assert_eq!(m.page(), Page::Tracks);
    m.nav(Nav::Home);

    // 点击第一张专辑卡 → 专辑详情 → 顶部「首页」标签回首页。
    let card0 = ui::home_card_rect(&hl, 0, 0);
    assert!(click_at(&mut m, c, card0));
    assert_eq!(m.page(), Page::AlbumDetail(0));
    assert!(click_at(&mut m, c, hl.tabs[0]));
    assert_eq!(m.page(), Page::Home);

    // 滚轮滚动后第二行专辑卡可命中。
    assert!(m.wheel(c, -1));
    let scrolled = m.scroll();
    assert!(scrolled > 0);
    let card5 = ui::home_card_rect(&hl, 5, scrolled);
    assert!(click_at(&mut m, c, card5));
    assert_eq!(m.page(), Page::AlbumDetail(5));
}

#[test]
fn home_scroll_keeps_partially_visible_row_hit_and_painted() {
    // 1200×660 窗口（与桌面嵌入窗口同尺寸）下滚到中段：第二行卡顶部越过可视区上沿，
    // 仍应可命中、可点击，且绘制不跳过整张卡（旧实现只画 y>=vtop 导致整行消失）。
    let c = Rect {
        origin: Point { x: Px(0), y: Px(0) },
        w: Px(1200),
        h: Px(660),
    };
    let f = ui::frame_home(c);
    let hl = ui::home_layout(&f);
    let mut m = Music::new();
    let (_, row1_y0) = ui::home_card_pos(&hl, 5, 0);
    let vtop = i32::from(hl.view.origin.y.0);
    let scroll = (row1_y0 - vtop + 30).max(0) as u16;
    assert!(m.scroll_by_pixels(c, i32::from(scroll)));
    let (x5, y5) = ui::home_card_pos(&hl, 5, m.scroll());
    assert!(y5 < vtop && y5 + i32::from(hl.cell_h) > vtop, "row1 must straddle viewport top: y={y5} vtop={vtop}");
    let hit_x = x5 + hl.cell_w / 2;
    let hit_y = vtop as u16 + 20;
    assert_eq!(ui::hit_at(&m, c, hit_x, hit_y), Some(Hit::AlbumCard(5)));
    let r = ui::control_rect(&m, c, Hit::AlbumCard(5)).expect("partial card rect");
    assert_eq!(r.origin.y.0, hl.view.origin.y.0);
    let vbot = i32::from(hl.view.origin.y.0 + hl.view.h.0);
    assert_eq!(r.origin.y.0 + r.h.0, (y5 + i32::from(hl.art_h) + 58).min(vbot) as u16);
    let rec = render(&m, c);
    assert!(
        rec.clickables.iter().any(|cr| *cr == r),
        "绘制应记录部分可见专辑卡的可点击区 {r:?}"
    );
    // 同一行右侧相邻卡 6 也应在画面内（整行未被丢弃）且标题/艺人照常绘制。
    assert!(ui::hit_at(&m, c, x5 + hl.step_x + hl.cell_w / 2, hit_y) == Some(Hit::AlbumCard(6)));
    assert!(has_text(&rec, Music::album(5).title));
}

#[test]
fn click_catalog_grids_and_detail_buttons() {
    let c = content();
    let f = frame(c);
    let mut m = Music::new();

    // 专辑网格 + 仅 24-bit 过滤。
    m.nav(Nav::Albums);
    let g = ui::album_grid(&f);
    let view = ui::view_rect(&f, Page::Albums);
    let (gx, gy) = ui::grid_pos(&f, view, &g, 0, 0);
    assert!(click_at(&mut m, c, Rect {
        origin: Point { x: Px(gx), y: Px(gy as u16) },
        w: Px(g.w),
        h: Px(g.h),
    }));
    assert_eq!(m.page(), Page::AlbumDetail(0));
    // 专辑详情全部播放/随机播放。
    let (_, _, _, play, shuffle) = ui::album_detail_layout(&f);
    assert!(click_at(&mut m, c, shuffle));
    assert!(m.is_playing());
    assert_eq!(m.queue().len(), Music::album_tracks(0).len());
    assert!(click_at(&mut m, c, play));
    assert_eq!(m.current(), Some(Music::album_tracks(0).as_slice()[0]));
    // 专辑详情曲目行。
    let view = ui::view_rect(&f, Page::AlbumDetail(0));
    let (row, _) = ui::row_rect_at(view, 0, 0, 1);
    let t1 = Music::album_tracks(0).as_slice()[1];
    assert!(click_at(&mut m, c, row));
    assert_eq!(m.current(), Some(t1));

    // 过滤按钮。
    m.nav(Nav::Albums);
    let h = ui::header_rect(&f);
    let fr = Rect {
        origin: Point { x: Px(h.origin.x.0 + h.w.0 - 96), y: Px(h.origin.y.0 + 6) },
        w: Px(96),
        h: Px(28),
    };
    assert!(click_at(&mut m, c, fr));
    assert!(m.hires_only());
    assert!(click_at(&mut m, c, fr));
    assert!(!m.hires_only());

    // 艺人网格 -> 艺人详情 -> 专辑卡 / 曲目。
    m.nav(Nav::Artists);
    let ag = ui::artist_grid(&f);
    let av = ui::view_rect(&f, Page::Artists);
    let (ax, ay) = ui::grid_pos(&f, av, &ag, 0, 0);
    assert!(click_at(&mut m, c, Rect {
        origin: Point { x: Px(ax), y: Px(ay as u16) },
        w: Px(ag.w),
        h: Px(ag.h),
    }));
    assert_eq!(m.page(), Page::ArtistDetail(0));
    let (_, _, _, aplay, _) = ui::artist_detail_layout(&f);
    assert!(click_at(&mut m, c, aplay));
    assert!(m.is_playing());
    assert_eq!(m.current(), Some(Music::artist_tracks(0).as_slice()[0]));
    let av2 = ui::view_rect(&f, Page::ArtistDetail(0));
    let first_album = Music::artist_albums(0).as_slice()[0];
    let album_y = av2.origin.y.0 as i32 + 2 + 20;
    let album_card = Rect {
        origin: Point { x: Px(av2.origin.x.0 + ui::MAIN_PAD), y: Px(album_y as u16) },
        w: Px(112),
        h: Px(88),
    };
    assert!(click_at(&mut m, c, album_card));
    assert_eq!(m.page(), Page::AlbumDetail(first_album));

    // 流派网格 -> 流派详情。
    m.nav(Nav::Genres);
    let gg = ui::genre_grid(&f);
    let gv = ui::view_rect(&f, Page::Genres);
    let (gx2, gy2) = ui::grid_pos(&f, gv, &gg, 2, 0);
    assert!(click_at(&mut m, c, Rect {
        origin: Point { x: Px(gx2), y: Px(gy2 as u16) },
        w: Px(gg.w),
        h: Px(gg.h),
    }));
    assert_eq!(m.page(), Page::GenreDetail(2));

    // 文件夹行 -> 文件夹详情。
    m.nav(Nav::Folders);
    let fv = ui::view_rect(&f, Page::Folders);
    let (frow, _) = ui::folder_row_at(&f, fv, 1, 0);
    assert!(click_at(&mut m, c, frow));
    assert_eq!(m.page(), Page::FolderDetail(1));

    // 歌单网格 -> 歌单详情 -> 全部播放。
    m.goto(Page::Playlists);
    let pg = ui::playlist_grid(&f);
    let pv = ui::view_rect(&f, Page::Playlists);
    let (px, py) = ui::grid_pos(&f, pv, &pg, 0, 0);
    assert!(click_at(&mut m, c, Rect {
        origin: Point { x: Px(px), y: Px(py as u16) },
        w: Px(pg.w),
        h: Px(pg.h),
    }));
    assert_eq!(m.page(), Page::PlaylistDetail(0));
    let (_, _, pplay, _) = ui::playlist_detail_layout(&f);
    assert!(click_at(&mut m, c, pplay));
    assert!(m.is_playing());
    assert_eq!(m.current(), Some(Music::playlist_tracks_plain_first(0)));
}

trait PlainPlaylistExt {
    fn playlist_tracks_plain_first(id: u8) -> u8;
}
impl PlainPlaylistExt for Music {
    fn playlist_tracks_plain_first(id: u8) -> u8 {
        let p = Music::playlist(id);
        p.tracks[0]
    }
}

#[test]
fn click_standard_list_rows_and_likes() {
    let c = content();
    let f = frame(c);
    let mut m = Music::new();
    m.nav(Nav::Tracks);
    let view = ui::view_rect(&f, Page::Tracks);
    // 第 2 行曲目 1。
    let (row, _) = ui::row_rect_at(view, 0, 0, 1);
    assert!(click_at(&mut m, c, row));
    assert_eq!(m.current(), Some(1));
    assert_eq!(m.queue().len(), TRACK_COUNT);
    // 同一行的喜欢按钮。
    let cols = ui::row_cols(Rect {
        origin: Point { x: Px(view.origin.x.0 + ui::MAIN_PAD), y: Px(view.origin.y.0) },
        w: Px(view.w.0 - ui::MAIN_PAD * 2),
        h: Px(ui::ROW_H),
    });
    let like = Rect {
        origin: Point { x: Px(cols.like_x), y: Px(row.origin.y.0 + 5) },
        w: Px(22),
        h: Px(20),
    };
    assert!(click_at(&mut m, c, like));
    assert!(m.is_liked(1));
    assert!(click_at(&mut m, c, like));
    assert!(!m.is_liked(1));

    // 队列页：点击行按行号跳转。
    m.nav(Nav::Home);
    m.play_list(&[2, 4, 6, 8], 2);
    m.goto(Page::Queue);
    let qview = ui::view_rect(&f, Page::Queue);
    let (qrow, _) = ui::row_rect_at(qview, 0, 0, 2);
    assert!(click_at(&mut m, c, qrow));
    assert_eq!(m.current(), Some(6));
    assert_eq!(m.queue_pos(), 2);

    // 列表头「全部播放」/「随机播放」。
    m.nav(Nav::Liked);
    let h = ui::header_rect(&f);
    let play = ui::header_play_btn(&f);
    let shuf = ui::header_shuffle_btn(&f);
    assert!(play.origin.x.0 >= h.origin.x.0);
    assert!(click_at(&mut m, c, shuf));
    assert!(m.is_playing());
    assert!(click_at(&mut m, c, play));
    assert_eq!(m.current(), Some(m.page_tracks(Page::Liked).as_slice()[0]));
}

#[test]
fn click_playlist_detail_rows() {
    let c = content();
    let f = frame(c);
    let mut m = Music::new();
    m.nav(Nav::Playlist(0));
    let rows = m.playlist_tracks(0);
    let view = ui::view_rect(&f, Page::PlaylistDetail(0));
    let (row, _) = ui::row_rect_at(view, 0, 0, 1);
    assert!(click_at(&mut m, c, row));
    assert_eq!(m.current(), Some(rows.as_slice()[1]));
    // 智能歌单（最常播放）不为空且可点击。
    m.nav(Nav::Playlist(3));
    let smart = m.playlist_tracks(3);
    assert!(!smart.is_empty());
    let view = ui::view_rect(&f, Page::PlaylistDetail(3));
    let (row, _) = ui::row_rect_at(view, 0, 0, 0);
    assert!(click_at(&mut m, c, row));
    assert_eq!(m.current(), Some(smart.as_slice()[0]));
}

#[test]
fn click_settings_page_controls() {
    let c = content();
    let f = frame(c);
    let mut m = Music::new();
    m.nav(Nav::Settings);
    let l = ui::settings_layout(&m, &f);
    // 设置页设备卡两行间距固定 76px（绝对读数，避免用常量自身自证）。
    assert_eq!(l.dev_card[2].unwrap().origin.y.0 - l.dev_card[0].unwrap().origin.y.0, 76);
    assert!(click_at(&mut m, c, l.dev_card[0].unwrap()));
    assert_eq!(m.dac_device(), 0);
    assert!(click_at(&mut m, c, l.dev_card[3].unwrap()));
    assert_eq!(m.dac_device(), 3);
    let excl_before = m.exclusive();
    assert!(click_at(&mut m, c, l.excl_toggle.unwrap()));
    assert_ne!(m.exclusive(), excl_before);
    let dsd_before = m.dsd_dop();
    assert!(click_at(&mut m, c, l.dsd_toggle.unwrap()));
    assert_ne!(m.dsd_dop(), dsd_before);
    assert!(click_at(&mut m, c, l.qual_opts[2].unwrap()));
    assert_eq!(m.quality(), 2);
    assert!(click_at(&mut m, c, l.qual_opts[1].unwrap()));
    assert_eq!(m.quality(), 1);
    assert!(click_at(&mut m, c, l.test_btn.unwrap()));
    assert_eq!(m.dac_test(), 1);
}

#[test]
fn wheel_scroll_respects_page_max() {
    let c = content();
    let f = frame(c);
    let mut m = Music::new();
    // 首页专辑网格可滚动并夹在最大值。
    assert!(ui::max_scroll(&m, c) > 0);
    assert!(m.wheel(c, -1));
    assert_eq!(m.scroll(), 72, "每格滚轮应滚动 72px（原 3px 发涩）");
    for _ in 0..100 {
        m.wheel(c, -1);
    }
    assert_eq!(m.scroll(), ui::max_scroll(&m, c));
    m.nav(Nav::Home);
    assert_eq!(m.scroll(), 0);
    // 设置页可滚动并夹在最大值（滚轮负数向下滚）。
    m.nav(Nav::Settings);
    assert!(m.wheel(c, -1));
    assert!(m.scroll() > 0);
    for _ in 0..100 {
        m.wheel(c, -1);
    }
    let max = ui::max_scroll(&m, c);
    assert_eq!(m.scroll(), max);
    assert!(max > 0);
    let sl = ui::settings_layout(&m, &f);
    assert!(sl.yoff < f.body.origin.y.0 as i32 + ui::SET_BASE_REL as i32);
    for _ in 0..100 {
        m.wheel(c, 1);
    }
    assert_eq!(m.scroll(), 0);
    // 曲目列表滚动。
    m.nav(Nav::Tracks);
    assert!(ui::max_scroll(&m, c) > 0);
    assert!(m.wheel(c, 0) == false);
    assert!(m.scroll_by_pixels(c, 100_000));
    assert_eq!(m.scroll(), ui::max_scroll(&m, c));
    // 点击滚动后列表中的行仍能命中正确曲目。
    let view = ui::view_rect(&f, Page::Tracks);
    let scrolled = m.scroll();
    let mut hit_row = None;
    for i in 0..TRACK_COUNT {
        let (row, ry) = ui::row_rect_at(view, scrolled, 0, i);
        if ry >= view.origin.y.0 as i32 + 1 && ry + i32::from(ui::ROW_H) < view.origin.y.0 as i32 + view.h.0 as i32 - 1 {
            hit_row = Some((i, row));
            break;
        }
    }
    let (idx, row) = hit_row.expect("some visible row after scroll");
    assert!(click_at(&mut m, c, row));
    assert_eq!(m.current(), Some(idx as u8));
}

#[test]
fn palette_constants_are_opaque_and_distinct() {
    let cols = [
        Palette::TOP,
        Palette::SIDEBAR,
        Palette::MAIN,
        Palette::CARD,
        Palette::TEXT,
        Palette::ACCENT,
    ];
    for c in cols {
        assert_eq!(c >> 24, 0xFF, "color {c:#X} should be opaque");
    }
    assert_ne!(Palette::MAIN, Palette::CARD);
    assert_ne!(Palette::ACCENT, Palette::TEXT);
}

#[test]
fn counts_match_public_constants() {
    assert_eq!(crate::ALBUMS.len(), ALBUM_COUNT);
    assert_eq!(crate::ARTISTS.len(), ARTIST_COUNT);
    assert_eq!(crate::FOLDER_NAMES.len(), FOLDER_COUNT);
    assert_eq!(crate::PLAYLISTS.len(), PLAYLIST_COUNT);
    assert_eq!(crate::MIX_NAMES.len(), MIX_COUNT);
    let _: &Album = Music::album(0);
    let _ = ui::mix_cover(0);
}

#[test]
fn search_field_hover_paints_round_fill_and_covers_underline() {
    let c = content();
    let f = frame(c);
    let m = Music::new();
    let hl = ui::home_layout(&f);
    let (sx, sy) = center(hl.search);
    let mut rec = Rec::default();
    paint(&mut rec, &m, c, Some((sx, sy)));
    assert!(
        rec.round_rects.iter().any(|(r, col)| *r == hl.search && *col == Palette::HOVER),
        "hovering the search field should paint a rounded hover background"
    );
    // 下划线完整落在悬停/点击矩形内（避免旧像素残留成分段）。
    let cr = ui::control_rect(&m, c, Hit::Search).expect("search control rect");
    assert_eq!(cr, hl.search);
    assert!(cr.origin.y.0 <= hl.search_line.origin.y.0
        && cr.origin.y.0 + cr.h.0 >= hl.search_line.origin.y.0 + hl.search_line.h.0);
    assert_eq!(
        ui::hit_at(&m, c, hl.search_line.origin.x.0 + 4, hl.search_line.origin.y.0),
        Some(Hit::Search)
    );
    // 聚焦后底线变强调色、整框用聚焦底色。
    let mut mf = Music::new();
    assert!(click_at(&mut mf, c, hl.search));
    assert!(mf.key(b'a'));
    let mut recf = Rec::default();
    paint(&mut recf, &mf, c, Some((4, 4)));
    assert!(recf.round_rects.iter().any(|(r, _)| *r == hl.search));
    assert!(has_text(&recf, "a|"), "focused search shows query with caret");
}

#[test]
fn list_pages_paint_scrollbar_that_moves_with_scroll() {
    let c = content();
    let f = frame(c);
    let mut m = Music::new();
    m.nav(Nav::Tracks);
    let view = ui::view_rect(&f, Page::Tracks);
    let ms = ui::max_scroll(&m, c);
    assert!(ms > 0, "tracks page must overflow at 1280x800");
    let (track, thumb0) = ui::scrollbar_rects(view, m.scroll(), ms).expect("scrollbar geometry");
    assert_eq!(track.w.0, 4);
    assert!(thumb0.h.0 >= 28 && thumb0.h.0 < track.h.0);
    let rec = render(&m, c);
    assert!(rec.round_rects.iter().any(|(r, col)| *r == track && *col == Palette::CHIP));
    assert!(rec.round_rects.iter().any(|(r, col)| *r == thumb0 && *col == Palette::ACCENT));
    assert!(m.wheel(c, -1));
    let (_, thumb1) = ui::scrollbar_rects(view, m.scroll(), ms).unwrap();
    assert!(thumb1.origin.y.0 > thumb0.origin.y.0, "thumb must move down with scroll");
    let rec1 = render(&m, c);
    assert!(rec1.round_rects.iter().any(|(r, col)| *r == thumb1 && *col == Palette::ACCENT));
    // 首页网格溢出时也画滚动条。
    m.nav(Nav::Home);
    let hv = ui::home_layout(&f).view;
    let hms = ui::max_scroll(&m, c);
    assert!(hms > 0);
    let (_, hthumb) = ui::scrollbar_rects(hv, 0, hms).unwrap();
    let rec2 = render(&m, c);
    assert!(rec2.round_rects.iter().any(|(r, col)| *r == hthumb && *col == Palette::ACCENT));
}

#[test]
fn player_cover_icon_opens_and_closes_lyrics_view() {
    let c = content();
    let l = player(c);
    let mut m = Music::new();
    assert_eq!(m.current(), Some(0));
    assert!(!m.lyrics_open());
    assert!(click_at(&mut m, c, l.cover));
    assert!(m.lyrics_open(), "clicking player cover icon enters lyrics page");
    // 再次点击底部封面图标退出整页歌词，回到原页面。
    assert_eq!(m.page(), Page::Home);
    assert!(click_at(&mut m, c, l.cover));
    assert!(!m.lyrics_open());
    assert_eq!(m.page(), Page::Home);
    // 从非首页（曲目页）进入：右上角折叠按钮关闭歌词页并留在原页面。
    assert!(m.nav(Nav::Tracks));
    assert!(click_at(&mut m, c, l.cover));
    assert!(m.lyrics_open());
    assert_eq!(m.page(), Page::Tracks);
    let lp = ui::lyrics_page_layout(c);
    assert_eq!(ui::control_rect(&m, c, Hit::LyricsCollapse), Some(lp.collapse));
    assert!(click_at(&mut m, c, lp.collapse));
    assert!(!m.lyrics_open(), "collapse button closes lyrics page");
    assert_eq!(m.page(), Page::Tracks);
    // 再进入后 Esc 退出同样留在原页面。
    assert!(click_at(&mut m, c, l.cover));
    assert!(m.lyrics_open());
    assert!(m.key(0x1B));
    assert!(!m.lyrics_open());
    assert_eq!(m.page(), Page::Tracks);
}

#[test]
fn player_bar_left_group_is_vertically_centered() {
    let c = content();
    let f = frame(c);
    let l = ui::player_layout(&f);
    let p = f.player;
    assert_eq!(p.h.0, ui::PLAYER_H);
    assert_eq!(ui::PLAYER_H, 72);
    // 封面 44×44 在 72px 播放栏内上下各留 14px。
    assert_eq!(l.cover.origin.x.0, p.origin.x.0 + 12);
    assert_eq!(l.cover.origin.y.0 - p.origin.y.0, 14);
    assert_eq!(p.origin.y.0 + p.h.0 - (l.cover.origin.y.0 + l.cover.h.0), 14);
    // 曲名/艺人两行与封面作为同一左组视觉居中：组高 33px，上下留白 19/20px。
    let group_top = l.title.origin.y.0 - p.origin.y.0;
    let group_bottom = p.origin.y.0 + p.h.0 - (l.artist.origin.y.0 + l.artist.h.0);
    assert_eq!(group_top, 19);
    assert_eq!(group_bottom, 20);
    assert!(l.artist.origin.y.0 >= l.title.origin.y.0 + l.title.h.0);
}

#[test]
fn lyrics_page_wave_seeks_and_clicking_body_does_not_close() {
    let c = content();
    let mut m = Music::new();
    assert!(m.toggle_lyrics());
    let lp = ui::lyrics_page_layout(c);
    // 波形条 75% 位置：点击后跳转进度。
    let wx = lp.wave.origin.x.0 + lp.wave.w.0 * 3 / 4;
    let wy = lp.wave.origin.y.0 + lp.wave.h.0 / 2;
    assert_eq!(ui::hit_at(&m, c, wx, wy), Some(Hit::LyricsWave));
    assert_eq!(ui::control_rect(&m, c, Hit::LyricsWave), Some(lp.wave));
    let dur = m.duration_ms();
    assert!(m.click(c, wx, wy));
    assert!(m.pos_ms() > dur * 7 / 10 && m.pos_ms() < dur * 8 / 10, "wave seek pos={}", m.pos_ms());
    assert!(m.lyrics_open(), "wave click must not close lyrics page");
    // 歌词空白正文区域不响应弹窗式关闭。
    let bx = lp.lyrics.origin.x.0 + lp.lyrics.w.0 / 2;
    let by = lp.lyrics.origin.y.0 + lp.lyrics.h.0 - 20;
    assert_eq!(ui::hit_at(&m, c, bx, by), None);
    assert!(!m.click(c, bx, by));
    assert!(m.lyrics_open());
    // 右上角折叠按钮：命中、悬停矩形与点击关闭。
    let cbx = lp.collapse.origin.x.0 + lp.collapse.w.0 / 2;
    let cby = lp.collapse.origin.y.0 + lp.collapse.h.0 / 2;
    assert_eq!(ui::hit_at(&m, c, cbx, cby), Some(Hit::LyricsCollapse));
    assert_eq!(ui::control_rect(&m, c, Hit::LyricsCollapse), Some(lp.collapse));
    assert!(m.click(c, cbx, cby));
    assert!(!m.lyrics_open(), "top-right collapse closes lyrics page");
    // 重新进入后 `/` 搜索作为页面切换也会退出整页歌词。
    assert!(m.toggle_lyrics());
    assert!(m.key(b'/'));
    assert_eq!(m.page(), Page::Search);
    assert!(!m.lyrics_open());
    // 输出设备 chip 仅存在于歌词页右栏底部：普通页面无输出 chip，歌词页新位置可点进设置。
    assert!(m.nav(Nav::Home));
    let f = frame(c);
    assert_eq!(ui::control_rect(&m, c, Hit::Top(PlayerHit::Output)), None);
    let oldx = f.player.origin.x.0 + f.player.w.0 - 80;
    let oldy = f.player.origin.y.0 + f.player.h.0 - 10;
    assert_eq!(ui::hit_at(&m, c, oldx, oldy), None);
    assert!(!m.click(c, oldx, oldy), "旧底条信息区已移除，点击应无动作");
    assert!(m.toggle_lyrics());
    let (ox, oy) = center(lp.info_output);
    assert_eq!(ui::hit_at(&m, c, ox, oy), Some(Hit::Top(PlayerHit::Output)));
    assert_eq!(
        ui::control_rect(&m, c, Hit::Top(PlayerHit::Output)),
        Some(lp.info_output)
    );
    assert!(m.click(c, ox, oy));
    assert_eq!(m.page(), Page::Settings);
    assert!(!m.lyrics_open());
}

#[test]
fn mini_player_hits_actions_and_seek() {
    let area = Rect {
        origin: Point {
            x: Px(100),
            y: Px(120),
        },
        w: Px(ui::MINI_PLAYER_W),
        h: Px(ui::MINI_PLAYER_H),
    };
    let center_of = |hit: ui::MiniHit| center(ui::mini_hit_rect(area, hit));
    let hits = [
        (ui::MiniHit::Restore, "restore"),
        (ui::MiniHit::Queue, "queue"),
        (ui::MiniHit::Like, "like"),
        (ui::MiniHit::Prev, "prev"),
        (ui::MiniHit::PlayPause, "play"),
        (ui::MiniHit::Next, "next"),
        (ui::MiniHit::DesktopLyrics, "dlyrics"),
        (ui::MiniHit::Seek, "seek"),
    ];
    for (hit, name) in hits {
        let r = ui::mini_hit_rect(area, hit);
        assert!(r.w.0 > 0 && r.h.0 > 0, "mini hit {name} zero size");
        assert!(r.origin.x.0 >= area.origin.x.0 && r.origin.x.0 + r.w.0 <= area.origin.x.0 + area.w.0);
        assert!(r.origin.y.0 >= area.origin.y.0 && r.origin.y.0 + r.h.0 <= area.origin.y.0 + area.h.0);
        let (x, y) = center_of(hit);
        assert_eq!(ui::mini_hit_at(area, x, y), Some(hit), "mini hit {name}");
    }
    // 卡片空白区域（标题行）不是控件，桌面层据此拖动卡片。
    assert_eq!(ui::mini_hit_at(area, area.origin.x.0 + 180, area.origin.y.0 + 30), None);
    assert_eq!(ui::mini_hit_at(area, 2, 2), None);

    let mut m = Music::new();
    assert!(!m.is_playing());
    let p = center_of(ui::MiniHit::PlayPause);
    assert!(ui::mini_click(&mut m, area, p.0, p.1));
    assert!(m.is_playing(), "mini play toggles playback on");
    assert!(ui::mini_click(&mut m, area, p.0, p.1));
    assert!(!m.is_playing());

    // 下一首 / 上一首回到队列前一项。
    let n = center_of(ui::MiniHit::Next);
    assert!(ui::mini_click(&mut m, area, n.0, n.1));
    assert_ne!(m.current(), Some(0));
    let pv = center_of(ui::MiniHit::Prev);
    assert!(ui::mini_click(&mut m, area, pv.0, pv.1));
    assert_eq!(m.current(), Some(0));

    // 喜欢当前曲目（默认曲目 0 已喜欢）。
    let lk = center_of(ui::MiniHit::Like);
    assert!(ui::mini_click(&mut m, area, lk.0, lk.1));
    assert!(!m.is_liked(0));
    assert!(ui::mini_click(&mut m, area, lk.0, lk.1));
    assert!(m.is_liked(0));

    // 进度条点击到约 50%。
    let seek = ui::mini_hit_rect(area, ui::MiniHit::Seek);
    let x50 = seek.origin.x.0 + (seek.w.0 - 1) / 2;
    let yseek = seek.origin.y.0 + seek.h.0 / 2;
    assert!(ui::mini_click(&mut m, area, x50, yseek));
    let dur = m.duration_ms();
    let want = (dur as i64 * 500) / 1000;
    assert!((m.pos_ms() as i64 - want).abs() <= 600, "seek ~50%: got {} want {}", m.pos_ms(), want);

    // 桌面歌词开关。
    let dl = center_of(ui::MiniHit::DesktopLyrics);
    assert!(!m.desktop_lyrics());
    assert!(ui::mini_click(&mut m, area, dl.0, dl.1));
    assert!(m.desktop_lyrics());
    assert!(ui::mini_click(&mut m, area, dl.0, dl.1));
    assert!(!m.desktop_lyrics());

    // 恢复/队列由桌面层处理，mini_click 返回 false。
    let rs = center_of(ui::MiniHit::Restore);
    assert!(!ui::mini_click(&mut m, area, rs.0, rs.1));
}

#[test]
fn mini_player_paints_cover_title_times_and_controls() {
    let area = Rect {
        origin: Point {
            x: Px(20),
            y: Px(30),
        },
        w: Px(ui::MINI_PLAYER_W),
        h: Px(ui::MINI_PLAYER_H),
    };
    let m = Music::new();
    let l = ui::mini_layout(area);
    let mut rec = Rec::default();
    ui::paint_mini_player(&mut rec, &m, area, None);
    assert!(has_text(&rec, "Northern Lights"));
    assert!(has_text(&rec, "The Velvet Harbor"));
    assert!(has_text(&rec, "1:36"), "elapsed at default 96s");
    assert!(has_text(&rec, "4:39"), "duration 279s");
    assert!(rec.round_rects.iter().any(|(r, c)| *r == area && *c == Palette::MINI_BG));
    for hit in [
        ui::MiniHit::Restore,
        ui::MiniHit::Queue,
        ui::MiniHit::Like,
        ui::MiniHit::Prev,
        ui::MiniHit::PlayPause,
        ui::MiniHit::Next,
        ui::MiniHit::DesktopLyrics,
        ui::MiniHit::Seek,
    ] {
        assert!(
            rec.clickables.contains(&ui::mini_hit_rect(area, hit)),
            "mini clickable {hit:?} not registered"
        );
    }
    for icon in [
        MusicIcon::MiniPlayer,
        MusicIcon::Queue,
        MusicIcon::HeartFilled,
        MusicIcon::Prev,
        MusicIcon::Play,
        MusicIcon::Next,
        MusicIcon::DesktopLyrics,
    ] {
        assert!(rec.icons.contains(&icon), "mini icon {icon:?} missing");
    }
    assert!(rec.clips > 0, "mini card uses rounded clipping");

    // 悬停喜欢按钮：出现 HOVER 圆角底；悬停播放：白色圆底（无法直接读颜色，仅确认不 panic 且结构完整）。
    let (lx, ly) = center(l.like);
    let mut hover = Rec::default();
    ui::paint_mini_player(&mut hover, &m, area, Some((lx, ly)));
    assert!(hover.round_rects.iter().any(|(r, c)| *r == l.like && *c == Palette::HOVER));
    let (px, py) = center(l.play);
    let mut hover_play = Rec::default();
    ui::paint_mini_player(&mut hover_play, &m, area, Some((px, py)));
    assert!(hover_play.circles >= 2);

    // 无当前曲目时的空态。
    let mut empty = m.clone();
    empty.current = None;
    empty.playing = false;
    empty.pos_ms = 0;
    let mut rec_empty = Rec::default();
    ui::paint_mini_player(&mut rec_empty, &empty, area, None);
    assert!(has_text(&rec_empty, "未在播放"));
    assert!(has_text(&rec_empty, "选择一首歌曲开始播放"));
    assert!(has_text(&rec_empty, "0:00"));
}

#[test]
fn desktop_lyrics_paints_current_next_line_close_and_progress() {
    let area = Rect {
        origin: Point {
            x: Px(300),
            y: Px(72),
        },
        w: Px(ui::DESKTOP_LYRICS_W),
        h: Px(ui::DESKTOP_LYRICS_H),
    };
    let mut m = Music::new();
    assert!(!m.desktop_lyrics());
    assert!(m.toggle_desktop_lyrics());
    assert!(m.desktop_lyrics());

    let mut rec = Rec::default();
    ui::paint_desktop_lyrics(&mut rec, &m, area, None);
    assert!(has_text(&rec, "把此刻 留在这条街"), "current lyric at 96s");
    assert!(has_text(&rec, "灯火像潮汐 慢慢退远"), "next lyric at 96s");
    assert!(has_text(&rec, "Northern Lights · The Velvet Harbor"));
    assert!(rec.round_rects.iter().any(|(r, c)| *r == area && *c == Palette::DESKTOP_LYRICS_BG));
    let close = ui::desktop_lyrics_close_rect(area);
    assert!(rec.clickables.contains(&close), "close button clickable");
    assert!(ui::desktop_lyrics_hit_close(area, center(close).0, center(close).1));
    assert!(!ui::desktop_lyrics_hit_close(area, area.origin.x.0 + 40, area.origin.y.0 + 40));

    // 关闭按钮悬停：出现 HOVER 圆角底。
    let (cx, cy) = center(close);
    let mut hot = Rec::default();
    ui::paint_desktop_lyrics(&mut hot, &m, area, Some((cx, cy)));
    assert!(hot.round_rects.iter().any(|(r, c)| *r == close && *c == Palette::HOVER));

    // 进度推进到下一行：当前/下一行同步切换。
    assert!(m.seek_ms(121_000));
    let mut rec2 = Rec::default();
    ui::paint_desktop_lyrics(&mut rec2, &m, area, None);
    assert!(has_text(&rec2, "灯火像潮汐 慢慢退远"));
    assert!(has_text(&rec2, "我们沿着星光 驶向午夜"));
    assert!(!has_text(&rec2, "把此刻 留在这条街"));

    // 无歌词曲目：显示占位文案；无当前曲目：未在播放。
    let mut no_lyrics = None;
    let mut id = 0u8;
    while id < TRACK_COUNT as u8 {
        if Music::track(id).lyrics == 0 {
            no_lyrics = Some(id);
            break;
        }
        id += 1;
    }
    let bad = no_lyrics.expect("fixture should contain a track without lyrics");
    assert!(m.play_track(bad));
    let mut rec3 = Rec::default();
    ui::paint_desktop_lyrics(&mut rec3, &m, area, None);
    assert!(has_text(&rec3, "这首歌暂无歌词"));
    let mut empty = m.clone();
    empty.current = None;
    empty.playing = false;
    empty.pos_ms = 0;
    let mut rec4 = Rec::default();
    ui::paint_desktop_lyrics(&mut rec4, &empty, area, None);
    assert!(has_text(&rec4, "未在播放"));
}

#[test]
fn desktop_lyrics_toggle_survives_track_changes_and_goto() {
    let mut m = Music::new();
    assert!(m.toggle_desktop_lyrics());
    assert!(m.next());
    assert!(m.desktop_lyrics(), "desktop lyrics stays on after next track");
    assert!(m.goto(Page::Settings));
    assert!(m.desktop_lyrics(), "desktop lyrics stays on after page switch");
    assert!(m.toggle_lyrics());
    assert!(m.desktop_lyrics(), "modal lyrics toggle does not affect desktop lyrics");
    assert!(m.set_desktop_lyrics(false));
    assert!(!m.desktop_lyrics());
    assert!(!m.set_desktop_lyrics(false), "set same value reports no change");
}
