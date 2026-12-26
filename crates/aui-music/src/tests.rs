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
    icons: Vec<MusicIcon>,
    clickables: Vec<Rect>,
    clips: usize,
}

impl MusicDraw for Rec {
    fn fill(&mut self, _r: Rect, _c: u32) {
        self.fills += 1;
    }
    fn fill_round(&mut self, _r: Rect, _rad: u16, _c: u32) {
        self.rounds += 1;
        self.fills += 1;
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
    ui::frame(c)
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
    assert!(rec.rounds > 10);
    assert!(rec.clickables.len() > 20);
    assert!(has_text(&rec, "Aurora Music"));
    assert!(has_text(&rec, "BETA"));
    assert!(has_text(&rec, "Alex"));
    assert!(has_text(&rec, "下午好，Alex"));
    assert!(has_text(&rec, "正在播放"));
    assert!(has_text(&rec, "Northern Lights"));
    assert!(has_text(&rec, "The Velvet Harbor · Golden Hours · 2021"));
    assert!(has_text(&rec, "接下来播放"));
    assert!(has_text(&rec, "最近播放"));
    assert!(has_text(&rec, "为你推荐"));
    assert!(has_text(&rec, "音乐资料库"));
    assert!(has_text(&rec, "我的收藏"));
    assert!(has_text(&rec, "固定专辑"));
    assert!(has_text(&rec, "全部播放") == false); // 首页无列表头按钮
    assert!(rec.icons.iter().any(|i| *i == MusicIcon::Play));
    assert!(rec.icons.iter().any(|i| *i == MusicIcon::Search));
    assert!(has_text(&rec, "24 bit · 96 kHz · 3.1 Mb/s"));
    assert!(has_text(&rec, "位完美"));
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
        assert!(rec.fills > 30, "{name} should paint backgrounds");
        assert!(rec.clickables.len() > 15, "{name} should expose click targets");
        assert!(has_text(&rec, "Aurora Music"), "{name} keeps top bar");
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
fn paint_lyrics_overlay_and_empty_lyrics() {
    let mut m = Music::new();
    m.toggle_lyrics();
    let c = content();
    let rec = render(&m, c);
    assert!(has_text(&rec, "歌词"));
    assert!(has_text(&rec, "Northern lights, don't fade away"));
    // 切到无歌词曲目：空态。
    m.toggle_lyrics();
    m.play_track(2);
    m.toggle_lyrics();
    let rec = render(&m, c);
    assert!(has_text(&rec, "这首曲目没有同步歌词"));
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
            assert!(has_text(&rec, "Aurora Music"));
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
    assert_eq!(ui::hit_at(&m, c, center(l.like).0, center(l.like).1), Some(Hit::Top(PlayerHit::Like)));
    assert_eq!(ui::hit_at(&m, c, center(l.output_chip).0, center(l.output_chip).1), Some(Hit::Top(PlayerHit::Output)));
    // 顶栏。
    assert_eq!(ui::hit_at(&m, c, center(ui::top_search_rect(&f)).0, center(ui::top_search_rect(&f)).1), Some(Hit::Search));
    assert_eq!(ui::hit_at(&m, c, center(ui::top_gear_rect(&f)).0, center(ui::top_gear_rect(&f)).1), Some(Hit::SettingsGear));
    assert_eq!(ui::hit_at(&m, c, center(ui::top_profile_rect(&f)).0, center(ui::top_profile_rect(&f)).1), Some(Hit::Profile));
    // 品牌处无命中。
    assert_eq!(ui::hit_at(&m, c, 10, 10), None);
    // 首页主视觉按钮。
    let hl = ui::home_layout(&f);
    assert_eq!(ui::hit_at(&m, c, center(hl.hero_play).0, center(hl.hero_play).1), Some(Hit::HeroPlay));
    assert_eq!(ui::hit_at(&m, c, center(hl.hero_like).0, center(hl.hero_like).1), Some(Hit::HeroLike));
    // 悬停矩形与操作尺寸一致。
    assert_eq!(m.hover_rect(c, center(l.play).0, center(l.play).1), Some(l.play));
    assert_eq!(m.hover_rect(c, 10, 10), None);
    assert_eq!(m.hover_rect(c, center(hl.hero_play).0, center(hl.hero_play).1), Some(hl.hero_play));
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
    // 歌词浮层开关。
    assert!(click_at(&mut m, c, l.lyrics));
    assert!(m.lyrics_open());
    // 关闭（再次点歌词按钮在浮层打开时 hit_at 返回 None，所以点浮层外关闭）。
    assert!(m.click(c, 4, 4));
    assert!(!m.lyrics_open());
    assert!(click_at(&mut m, c, l.lyrics));
    let close = ui::lyrics_close_rect(c);
    assert!(click_at(&mut m, c, close));
    assert!(!m.lyrics_open());
    // 点击歌词卡片内侧不关闭。
    assert!(click_at(&mut m, c, l.lyrics));
    let (card, _) = ui::lyrics_layout(c);
    assert!(!m.click(c, card.origin.x.0 + card.w.0 / 2, card.origin.y.0 + card.h.0 / 2));
    assert!(m.lyrics_open());
    assert!(m.click(c, 4, 4));
    // 队列按钮 + 输出设备 chip。
    assert!(click_at(&mut m, c, l.queue));
    assert_eq!(m.page(), Page::Queue);
    assert!(click_at(&mut m, c, l.output_chip));
    assert_eq!(m.page(), Page::Settings);
}

#[test]
fn click_topbar_search_and_back() {
    let c = content();
    let f = frame(c);
    let mut m = Music::new();
    assert!(click_at(&mut m, c, ui::top_search_rect(&f)));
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
    // 返回按钮。
    assert!(click_at(&mut m, c, ui::top_back_rect(&f)));
    assert_eq!(m.page(), Page::Home);
    // 设置齿轮与头像。
    assert!(click_at(&mut m, c, ui::top_gear_rect(&f)));
    assert_eq!(m.page(), Page::Settings);
    m.nav(Nav::Home);
    assert!(click_at(&mut m, c, ui::top_profile_rect(&f)));
    assert_eq!(m.page(), Page::Settings);
}

#[test]
fn click_sidebar_quick_tiles_library_pins_and_playlists() {
    let c = content();
    let f = frame(c);
    let mut m = Music::new();
    let quick = ui::quick_rects(&f);
    let expect = [
        Page::Home,
        Page::Tracks,
        Page::Albums,
        Page::Artists,
        Page::Genres,
        Page::Folders,
    ];
    for i in 0..6usize {
        // 先离开目标页，确保点击磁贴会真正触发导航（首页磁贴在首页时是无操作）。
        m.nav(Nav::Settings);
        assert!(click_at(&mut m, c, quick[i / 3][i % 3]), "quick {i}");
        assert_eq!(m.page(), expect[i], "quick {i}");
    }
    assert!(click_at(&mut m, c, ui::sidebar_library_rect(&f)));
    assert_eq!(m.page(), Page::Tracks);
    let rows = ui::sidebar_row_rects(&f);
    assert!(click_at(&mut m, c, rows[0]));
    assert_eq!(m.page(), Page::Liked);
    assert!(click_at(&mut m, c, rows[1]));
    assert_eq!(m.page(), Page::Recent);
    assert!(click_at(&mut m, c, rows[2]));
    assert_eq!(m.page(), Page::PlaylistDetail(0));
    assert!(click_at(&mut m, c, rows[4]));
    assert_eq!(m.page(), Page::PlaylistDetail(3));
    let pins = ui::sidebar_pinned_rects(&f);
    assert!(click_at(&mut m, c, pins[0]));
    assert_eq!(m.page(), Page::AlbumDetail(0));
    assert!(click_at(&mut m, c, pins[1]));
    assert_eq!(m.page(), Page::AlbumDetail(2));
    assert!(click_at(&mut m, c, ui::sidebar_profile_rect(&f)));
    assert_eq!(m.page(), Page::Settings);
}

#[test]
fn click_home_hero_panel_and_mix_cards() {
    let c = content();
    let f = frame(c);
    let mut m = Music::new();
    let hl = ui::home_layout(&f);
    assert!(click_at(&mut m, c, hl.hero_play));
    assert!(m.is_playing());
    assert!(click_at(&mut m, c, hl.hero_shuffle));
    assert!(m.shuffle());
    assert!(click_at(&mut m, c, hl.hero_like));
    assert!(!m.is_liked(0));
    let hx = hl.hero_seek.origin.x.0 + hl.hero_seek.w.0 / 2;
    let hy = hl.hero_seek.origin.y.0 + hl.hero_seek.h.0 / 2;
    assert!(m.click(c, hx, hy));
    let dur = m.duration_ms();
    assert!(m.pos_ms() > dur * 4 / 10 && m.pos_ms() < dur * 6 / 10, "pos={}", m.pos_ms());

    // 接下来播放第一行 -> 跳到队列下一首。
    let up = m.up_next(2);
    let target = up.as_slice()[0];
    assert!(click_at(&mut m, c, hl.upnext_rows[0]));
    assert_eq!(m.current(), Some(target));

    // 最近播放第二行 -> 用最近列表作为队列播放。
    let recent = m.recent().to_vec();
    let target2 = recent[1];
    assert!(click_at(&mut m, c, hl.recent_rows[1]));
    assert_eq!(m.current(), Some(target2));
    assert_eq!(m.queue()[0], recent[0]);

    // 推荐卡片 1 -> 播放对应 mix 列表。
    let mix = m.mix_tracks(1);
    let first = mix.as_slice()[0];
    let art = hl.mix_cards[1];
    let full = Rect {
        origin: art.origin,
        w: art.w,
        h: Px(hl.mix_art_h + 34),
    };
    assert!(click_at(&mut m, c, full));
    assert_eq!(m.current(), Some(first));
    assert_eq!(m.queue(), mix.as_slice());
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
    // 首页不滚动。
    assert!(!m.wheel(c, -1));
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