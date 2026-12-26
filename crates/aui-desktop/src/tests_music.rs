//! ADR-871：RustMusic 风格音乐播放器（独立 crate `aui-music`）在 AUI 桌面里的接入验收。
//!
//! 覆盖：启动器第 10 项入口（下标 9）、1200×660 窗口几何、可点击控件布局、
//! 播放/暂停/切歌/进度推进/方向键 seek 与音量、搜索与歌词浮层、侧栏导航与设置页、
//! 悬停手形、滚轮滚动、局部脏区重绘与全屏逐像素一致，并支持
//! `AURORA_MUSIC_DUMP_DIR` 导出 PPM 目检。

use aui_core::Rect;
use aui_render::MemoryTarget;

use aui_music::{Hit, Nav, Page, Palette, PlayerHit};

use crate::{rect, App, CursorShape, Desktop, Update};

fn render_full(d: &Desktop) -> Vec<u32> {
    let (w, h) = d.screen();
    let mut buf = vec![0u32; w as usize * h as usize];
    {
        let mut mt = MemoryTarget::new(&mut buf, w, h, w as usize);
        d.render(&mut mt, rect(0, 0, w, h));
    }
    buf
}

fn render_into(d: &Desktop, buf: &mut [u32], clip: Rect) {
    let (w, h) = d.screen();
    let mut mt = MemoryTarget::new(buf, w, h, w as usize);
    d.render(&mut mt, clip);
}

fn px(buf: &[u32], x: u16, y: u16) -> u32 {
    buf[y as usize * 1280 + x as usize]
}

fn center(r: Rect) -> (u16, u16) {
    (r.origin.x.0 + r.w.0 / 2, r.origin.y.0 + r.h.0 / 2)
}

fn click_center(d: &mut Desktop, r: Rect) -> Update {
    let (x, y) = center(r);
    d.on_click(x, y)
}

fn maybe_dump(d: &Desktop, label: &str) {
    let Ok(dir) = std::env::var("AURORA_MUSIC_DUMP_DIR") else {
        return;
    };
    let _ = std::fs::create_dir_all(&dir);
    let (w, h) = d.screen();
    let buf = render_full(d);
    dump_ppm(&format!("{dir}/{label}.ppm"), &buf, w, h);
}

fn dump_ppm(path: &str, buf: &[u32], w: u16, h: u16) {
    let mut out = format!("P6\n{w} {h}\n255\n").into_bytes();
    for &p in buf {
        out.push(((p >> 16) & 0xFF) as u8);
        out.push(((p >> 8) & 0xFF) as u8);
        out.push((p & 0xFF) as u8);
    }
    let _ = std::fs::write(path, out);
}

fn open_music(d: &mut Desktop) {
    click_center(d, d.dock_item_rect(0));
    assert!(d.launcher_open);
    let tile = d.launcher_tile_rect(9);
    let u = click_center(d, tile);
    assert!(!u.is_empty(), "点启动器「音乐」应打开窗口并关闭启动器");
    assert!(!d.launcher_open);
    assert_eq!(d.focused_app(), Some(App::Music));
    assert!(d.wins[App::Music.index()].open);
}

fn content(d: &Desktop) -> Rect {
    d.content_rect(App::Music)
}

fn hit_rect(d: &Desktop, hit: Hit) -> Rect {
    d.music
        .control_rect(content(d), hit)
        .unwrap_or_else(|| panic!("缺少控件矩形 {hit:?}"))
}

fn click_hit(d: &mut Desktop, hit: Hit) -> Update {
    let r = hit_rect(d, hit);
    let (x, y) = center(r);
    d.on_click(x, y)
}

fn apply_dirty_compare(d: &mut Desktop, buf: &mut Vec<u32>, u: &Update, label: &str) {
    for k in 0..u.len() {
        if let Some(r) = u.get(k) {
            render_into(d, buf, r);
        }
    }
    let fresh = render_full(d);
    for y in 0..d.screen().1 {
        for x in 0..d.screen().0 {
            let i = y as usize * 1280 + x as usize;
            assert_eq!(
                buf[i], fresh[i],
                "局部脏区重绘与全屏不一致：{label} 首个差异像素 ({x},{y})"
            );
        }
    }
}

fn rect_inside(inner: Rect, outer: Rect) -> bool {
    inner.origin.x.0 >= outer.origin.x.0
        && inner.origin.y.0 >= outer.origin.y.0
        && inner.origin.x.0.saturating_add(inner.w.0) <= outer.origin.x.0.saturating_add(outer.w.0)
        && inner.origin.y.0.saturating_add(inner.h.0) <= outer.origin.y.0.saturating_add(outer.h.0)
}

#[test]
fn music_launches_from_launcher_with_rustmusic_window_geometry_and_layout() {
    let mut d = Desktop::new(1280, 800);
    assert!(!d.wins[App::Music.index()].open, "音乐默认关闭");
    assert_eq!(App::Music.title(), "音乐");
    open_music(&mut d);
    assert_eq!(d.win_rect(App::Music), rect(40, 40, 1200, 660));
    assert_eq!(d.win_min_size(App::Music), (760, 560));
    let c = content(&d);
    assert_eq!(c, rect(41, 78, 1198, 621));
    let hits = [
        Hit::Top(PlayerHit::PlayPause),
        Hit::Top(PlayerHit::Next),
        Hit::Top(PlayerHit::Prev),
        Hit::Top(PlayerHit::Shuffle),
        Hit::Top(PlayerHit::Repeat),
        Hit::Top(PlayerHit::Like),
        Hit::Top(PlayerHit::Lyrics),
        Hit::Top(PlayerHit::Queue),
        Hit::Top(PlayerHit::Seek),
        Hit::Top(PlayerHit::Volume),
        Hit::Top(PlayerHit::Output),
        Hit::Back,
        Hit::Search,
        Hit::SettingsGear,
        Hit::Profile,
        Hit::Quick(0),
        Hit::Quick(1),
        Hit::Quick(2),
        Hit::Quick(3),
        Hit::Quick(4),
        Hit::Quick(5),
        Hit::Nav(Nav::Liked),
        Hit::Nav(Nav::Recent),
        Hit::PlayAll,
    ];
    for hit in hits {
        let r = hit_rect(&d, hit);
        assert!(r.w.0 > 0 && r.h.0 > 0, "控件 {hit:?} 尺寸为零: {r:?}");
        assert!(rect_inside(r, c), "控件 {hit:?} 越出正文: {r:?} vs {c:?}");
    }
    let buf = render_full(&d);
    // 顶栏底为 Palette::TOP。
    assert_eq!(
        px(&buf, c.origin.x.0 + 100, c.origin.y.0 + 5),
        Palette::TOP,
        "顶栏应为 RustMusic 深绿黑底"
    );
    maybe_dump(&d, "music-home");
}

#[test]
fn music_play_pause_next_prev_tick_seek_volume_and_toggles() {
    let mut d = Desktop::new(1280, 800);
    open_music(&mut d);
    let mut buf = render_full(&d);
    assert!(!d.music.is_playing(), "默认暂停于 1:36");
    assert_eq!(d.music.pos_ms(), 96_000);

    let u = click_hit(&mut d, Hit::Top(PlayerHit::PlayPause));
    assert!(!u.is_empty());
    apply_dirty_compare(&mut d, &mut buf, &u, "play");
    assert!(d.music.is_playing());

    // 进度按真实经过毫秒推进（会话内模拟，不发声）。首拍建立桌面时间基线。
    let _ = d.tick(Some(1_000_000));
    buf = render_full(&d);
    let u = d.tick(Some(1_250_000));
    assert!(!u.is_empty(), "播放中 tick 应产生脏区");
    apply_dirty_compare(&mut d, &mut buf, &u, "tick advance");
    assert!(d.music.pos_ms() > 96_000, "tick 应推进进度: {}", d.music.pos_ms());

    let cur = d.music.current();
    let u = click_hit(&mut d, Hit::Top(PlayerHit::Next));
    apply_dirty_compare(&mut d, &mut buf, &u, "next");
    assert_ne!(d.music.current(), cur, "下一首应切歌");
    let u = click_hit(&mut d, Hit::Top(PlayerHit::Prev));
    apply_dirty_compare(&mut d, &mut buf, &u, "prev");
    assert_eq!(d.music.current(), cur, "上一首应回到原曲");

    let p0 = d.music.pos_ms();
    let u = d.on_ui_key(aui_editor::UI_RIGHT);
    assert!(!u.is_empty());
    apply_dirty_compare(&mut d, &mut buf, &u, "ui right seek");
    assert!(d.music.pos_ms() > p0, "右方向键应向后 seek 5 秒");
    let p1 = d.music.pos_ms();
    let u = d.on_ui_key(aui_editor::UI_LEFT);
    apply_dirty_compare(&mut d, &mut buf, &u, "ui left seek");
    assert!(d.music.pos_ms() < p1, "左方向键应向前 seek 5 秒");

    let v0 = d.music.volume();
    let u = d.on_ui_key(aui_editor::UI_UP);
    apply_dirty_compare(&mut d, &mut buf, &u, "ui up volume");
    assert_eq!(d.music.volume(), (v0 + 5).min(100));

    let u = click_hit(&mut d, Hit::Top(PlayerHit::Shuffle));
    apply_dirty_compare(&mut d, &mut buf, &u, "shuffle");
    assert!(d.music.shuffle());
    let u = click_hit(&mut d, Hit::Top(PlayerHit::Repeat));
    apply_dirty_compare(&mut d, &mut buf, &u, "repeat");
    assert_ne!(d.music.repeat(), aui_music::RepeatMode::Off);

    let liked = d.music.is_liked(cur.unwrap());
    let u = click_hit(&mut d, Hit::Top(PlayerHit::Like));
    apply_dirty_compare(&mut d, &mut buf, &u, "like");
    assert_eq!(d.music.is_liked(cur.unwrap()), !liked);
}

#[test]
fn music_search_keyboard_lyrics_overlay_and_dirty_repaint() {
    let mut d = Desktop::new(1280, 800);
    open_music(&mut d);
    let mut buf = render_full(&d);

    let u = click_hit(&mut d, Hit::Search);
    apply_dirty_compare(&mut d, &mut buf, &u, "focus search");
    assert!(d.music.search_focused());
    for b in b"lo" {
        let u = d.on_key(*b);
        apply_dirty_compare(&mut d, &mut buf, &u, "type search");
    }
    assert_eq!(d.music.search_text(), "lo");
    maybe_dump(&d, "music-search");

    let u = d.on_key(0x1B);
    apply_dirty_compare(&mut d, &mut buf, &u, "esc search blur");
    assert!(!d.music.search_focused());
    assert_eq!(d.music.search_text(), "");
    assert_eq!(d.music.page(), Page::Search);
    let u = d.on_key(0x1B);
    apply_dirty_compare(&mut d, &mut buf, &u, "esc search leave");
    assert_eq!(d.music.page(), Page::Home);

    let u = click_hit(&mut d, Hit::Top(PlayerHit::Lyrics));
    apply_dirty_compare(&mut d, &mut buf, &u, "open lyrics");
    assert!(d.music.lyrics_open());
    maybe_dump(&d, "music-lyrics");
    let u = d.on_key(0x1B);
    apply_dirty_compare(&mut d, &mut buf, &u, "esc lyrics");
    assert!(!d.music.lyrics_open());
    assert_eq!(d.music.page(), Page::Home);

    // 空格键播放/暂停。
    let was = d.music.is_playing();
    let u = d.on_key(b' ');
    apply_dirty_compare(&mut d, &mut buf, &u, "space toggle");
    assert_eq!(d.music.is_playing(), !was);
}

#[test]
fn music_sidebar_directories_tracks_and_settings_controls() {
    let mut d = Desktop::new(1280, 800);
    open_music(&mut d);
    let mut buf = render_full(&d);

    let u = click_hit(&mut d, Hit::Quick(2));
    apply_dirty_compare(&mut d, &mut buf, &u, "nav albums");
    assert_eq!(d.music.page(), Page::Albums);
    maybe_dump(&d, "music-albums");

    let u = click_hit(&mut d, Hit::Quick(1));
    apply_dirty_compare(&mut d, &mut buf, &u, "nav tracks");
    assert_eq!(d.music.page(), Page::Tracks);
    let u = click_hit(&mut d, Hit::Track(0));
    apply_dirty_compare(&mut d, &mut buf, &u, "play track row");
    assert_eq!(d.music.current(), Some(0));
    assert!(d.music.is_playing());

    let u = click_hit(&mut d, Hit::SettingsGear);
    apply_dirty_compare(&mut d, &mut buf, &u, "open settings");
    assert_eq!(d.music.page(), Page::Settings);
    maybe_dump(&d, "music-settings");

    // 设置页滚到底部后点击音频开关（会话内模拟，不接声卡）。
    let c = content(&d);
    let (cx, cy) = center(c);
    d.on_pointer_move(cx, cy, false);
    for _ in 0..8 {
        let _ = d.on_wheel(1);
    }
    buf = render_full(&d);
    let ex0 = d.music.exclusive();
    let u = click_hit(&mut d, Hit::Exclusive);
    apply_dirty_compare(&mut d, &mut buf, &u, "toggle exclusive");
    assert_eq!(d.music.exclusive(), !ex0);
    let dsd0 = d.music.dsd_dop();
    let u = click_hit(&mut d, Hit::DsdDop);
    apply_dirty_compare(&mut d, &mut buf, &u, "toggle dsd");
    assert_eq!(d.music.dsd_dop(), !dsd0);
}

#[test]
fn music_hover_hand_cursor_and_wheel_scroll() {
    let mut d = Desktop::new(1280, 800);
    open_music(&mut d);
    let _ = click_hit(&mut d, Hit::Quick(1));
    let mut buf = render_full(&d);
    assert_eq!(d.music.page(), Page::Tracks);

    let r = hit_rect(&d, Hit::Top(PlayerHit::PlayPause));
    let (hx, hy) = center(r);
    let u = d.on_pointer_move(hx, hy, false);
    assert_eq!(d.hover_rect_at(hx, hy), Some(r));
    apply_dirty_compare(&mut d, &mut buf, &u, "hover play");
    assert_eq!(d.cursor_shape(), CursorShape::Hand);
    maybe_dump(&d, "music-hover");

    // 悬停移到下一首按钮：命中矩形随之切换，仍为手形光标。
    let nr = hit_rect(&d, Hit::Top(PlayerHit::Next));
    let (nx, ny) = center(nr);
    let u = d.on_pointer_move(nx, ny, false);
    assert_eq!(d.hover_rect_at(nx, ny), Some(nr));
    apply_dirty_compare(&mut d, &mut buf, &u, "hover next");
    assert_eq!(d.cursor_shape(), CursorShape::Hand);

    // 滚轮：指针在主区，向下滚一格应滚动曲目列表并有脏区。
    let c = content(&d);
    let ex = c.origin.x.0 + 196 + 400;
    let ey = c.origin.y.0 + 260;
    let _ = d.on_pointer_move(ex, ey, false);
    assert_eq!(d.music.scroll(), 0);
    let u = d.on_wheel(1);
    assert!(!u.is_empty(), "滚轮应产生脏区");
    assert!(d.music.scroll() > 0, "向下滚轮应增加滚动偏移");
    let u = d.on_wheel(-1);
    let _ = u;
    assert_eq!(d.music.scroll(), 0, "向上滚轮应滚回顶部");
}

#[test]
fn music_minimum_window_keeps_player_bar_and_sidebar_legible() {
    let d = Desktop::new(1280, 800);
    let c = d.content_rect(App::Music);
    assert!(c.w.0 >= 760 - 2 && c.h.0 >= 560 - 40);
    // 760×560 最小窗口正文约 758×521，仍能容纳播放栏与侧栏控件。
    let min_c = rect(0, 0, 758, 521);
    let play = d
        .music
        .control_rect(min_c, Hit::Top(PlayerHit::PlayPause))
        .expect("min play");
    assert!(play.w.0 >= 30 && play.h.0 >= 30, "最小窗口播放键过小: {play:?}");
    let sidebar = d
        .music
        .control_rect(min_c, Hit::Quick(0))
        .expect("min quick");
    assert!(sidebar.w.0 >= 30 && sidebar.h.0 >= 24, "最小窗口侧栏磁贴过小: {sidebar:?}");
}