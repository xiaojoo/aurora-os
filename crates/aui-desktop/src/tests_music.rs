//! ADR-871：RustMusic 风格音乐播放器（独立 crate `aui-music`）在 AUI 桌面里的接入验收。
//!
//! 覆盖：启动器第 10 项入口（下标 9）、1200×660 窗口几何、可点击控件布局、
//! 播放/暂停/切歌/进度推进/方向键 seek 与音量、搜索与歌词浮层、侧栏导航与设置页、
//! 悬停手形、滚轮滚动、局部脏区重绘与全屏逐像素一致，并支持
//! `AURORA_MUSIC_DUMP_DIR` 导出 PPM 目检。

use aui_core::Rect;
use aui_render::MemoryTarget;

use aui_music::{Hit, Page, Palette, PlayerHit};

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
        Hit::Top(PlayerHit::Cover),
        Hit::Top(PlayerHit::Lyrics),
        Hit::Top(PlayerHit::Queue),
        Hit::Top(PlayerHit::DesktopLyrics),
        Hit::Top(PlayerHit::Seek),
        Hit::Top(PlayerHit::Volume),
        Hit::Back,
        Hit::Search,
        Hit::SettingsGear,
        Hit::HomeLogo,
        Hit::Profile,
        Hit::HomeTab(0),
        Hit::HomeTab(1),
        Hit::HomeTab(2),
        Hit::HomeTab(3),
        Hit::HomeTab(4),
        Hit::HomeTab(5),
        Hit::HomeTab(6),
        Hit::HomeTab(7),
        Hit::HomeTab(8),
        Hit::HomeFav,
        Hit::HomeGrid,
        Hit::HomeList,
        Hit::AlbumCard(0),
        Hit::AlbumCard(4),
    ];
    for hit in hits {
        let r = hit_rect(&d, hit);
        assert!(r.w.0 > 0 && r.h.0 > 0, "控件 {hit:?} 尺寸为零: {r:?}");
        assert!(rect_inside(r, c), "控件 {hit:?} 越出正文: {r:?} vs {c:?}");
    }
    let buf = render_full(&d);
    // 首页全宽深灰底（无侧栏/旧顶栏）。
    assert_eq!(
        px(&buf, c.origin.x.0 + 100, c.origin.y.0 + 5),
        Palette::TOP,
        "首页背景应为 ORIGIN 深灰底"
    );
    // 激活标签（Home）是紫色胶囊。
    let tab = hit_rect(&d, Hit::HomeTab(0));
    assert_eq!(
        px(&buf, tab.origin.x.0 + 12, tab.origin.y.0 + 10),
        Palette::ACCENT,
        "激活标签胶囊应为紫色"
    );
    maybe_dump(&d, "music-home");
}

#[test]
fn music_player_bar_icons_are_antialiased_and_cover_centered() {
    let mut d = Desktop::new(1280, 800);
    open_music(&mut d);
    let buf = render_full(&d);
    let c = content(&d);
    let bar_y = c.origin.y.0 + c.h.0 - 72;

    // 左侧 44×44 缩略封面在 72px 播放栏内垂直居中：上下各 14px。
    let cover = hit_rect(&d, Hit::Top(PlayerHit::Cover));
    assert_eq!(cover, rect(53, bar_y + 14, 44, 44));
    assert_eq!(cover.origin.y.0 - bar_y, bar_y + 72 - (cover.origin.y.0 + cover.h.0));

    // 缩略封面内的程序化图案居中：外圈图案包围盒相对封面中心偏移不超过 0.5px，
    // 且四边至少留 2px，不能像旧版按大封面 72%/46% 偏置后被右缘裁掉。
    let cx0 = cover.origin.x.0;
    let cy0 = cover.origin.y.0;
    let mut min_x = 44u16;
    let mut max_x = 0u16;
    let mut min_y = 44u16;
    let mut max_y = 0u16;
    let mut found = 0u32;
    for y in 0..44u16 {
        for x in 0..44u16 {
            let p = px(&buf, cx0 + x, cy0 + y) & 0x00FF_FFFF;
            // 只把亮色图案算进包围盒；圆角处的底色/播放栏抗锯齿混色亮度低于阈值。
            let lum = (p & 0xFF) + ((p >> 8) & 0xFF) + ((p >> 16) & 0xFF);
            if lum > 140 {
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
                found += 1;
            }
        }
    }
    assert!(found > 400, "封面图案应占据缩略图主体，实得 {found} 像素");
    assert!(min_x >= 2 && min_y >= 2 && max_x <= 41 && max_y <= 41, "封面图案贴边被裁: x {min_x}..{max_x} y {min_y}..{max_y}");
    let dx = (min_x + max_x) as i32 - 43;
    let dy = (min_y + max_y) as i32 - 43;
    assert!(dx.abs() <= 1 && dy.abs() <= 1, "封面图案未居中: dx={dx} dy={dy}");

    // 播放栏全部控件图标走抗锯齿绘制：16×16 图标区域内应出现多种覆盖率混色，
    // 而非旧版硬边图元的纯前景/纯背景两色。
    let mut icons = vec![
        ("shuffle", hit_rect(&d, Hit::Top(PlayerHit::Shuffle))),
        ("prev", hit_rect(&d, Hit::Top(PlayerHit::Prev))),
        ("play", hit_rect(&d, Hit::Top(PlayerHit::PlayPause))),
        ("next", hit_rect(&d, Hit::Top(PlayerHit::Next))),
        ("repeat", hit_rect(&d, Hit::Top(PlayerHit::Repeat))),
        ("like", hit_rect(&d, Hit::Top(PlayerHit::Like))),
        ("lyrics", hit_rect(&d, Hit::Top(PlayerHit::Lyrics))),
        ("queue", hit_rect(&d, Hit::Top(PlayerHit::Queue))),
        ("dlyrics", hit_rect(&d, Hit::Top(PlayerHit::DesktopLyrics))),
    ];
    let vb = hit_rect(&d, Hit::Top(PlayerHit::Volume));
    // 音量图标 22×22 在滑条左侧 26px、上方 4px，点击热区是右侧滑条。
    icons.push((
        "volume",
        rect(vb.origin.x.0.saturating_sub(26), vb.origin.y.0.saturating_sub(4), 22, 22),
    ));
    for (name, r) in icons {
        let cx = r.origin.x.0 + r.w.0 / 2;
        let cy = r.origin.y.0 + r.h.0 / 2;
        let mut cols = [0u32; 64];
        let mut n = 0usize;
        for y in cy - 8..cy + 8 {
            for x in cx - 8..cx + 8 {
                let p = px(&buf, x, y);
                if !cols[..n].contains(&p) {
                    if n < cols.len() {
                        cols[n] = p;
                        n += 1;
                    }
                }
            }
        }
        assert!(n >= 8, "控件 {name} 缺少抗锯齿混色，仅 {n} 色");
    }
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
fn music_search_keyboard_lyrics_page_and_dirty_repaint() {
    let mut d = Desktop::new(1280, 800);
    open_music(&mut d);
    let mut buf = render_full(&d);

    // 搜索框悬停：整框圆角底 + 图标/底线提亮，且点击热区覆盖下划线所在行。
    let sr = hit_rect(&d, Hit::Search);
    let shx = sr.origin.x.0 + sr.w.0 / 2;
    let u = d.on_pointer_move(shx, sr.origin.y.0 + 12, false);
    apply_dirty_compare(&mut d, &mut buf, &u, "hover search");
    assert_eq!(d.cursor_shape(), CursorShape::Hand);
    assert_eq!(px(&buf, sr.origin.x.0 + 8, sr.origin.y.0 + 20), Palette::HOVER, "search hover fill");
    maybe_dump(&d, "music-search-hover");
    let line_y = sr.origin.y.0 + sr.h.0 - 4;
    assert_eq!(d.hover_rect_at(sr.origin.x.0 + 20, line_y), Some(sr), "underline row stays inside search hit rect");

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

    // 点击底部播放栏歌词按钮：整页切换到歌词页（非弹窗），右上角折叠按钮关闭回原页。
    let u = click_hit(&mut d, Hit::Top(PlayerHit::Lyrics));
    apply_dirty_compare(&mut d, &mut buf, &u, "open lyrics page");
    assert!(d.music.lyrics_open());
    maybe_dump(&d, "music-lyrics");
    // 底栏信息行移到歌词页右下：输出设备 chip 位于播放栏上方，悬停手形 + 脏区一致。
    let c_rect = content(&d);
    let info_out = hit_rect(&d, Hit::Top(PlayerHit::Output));
    assert!(
        info_out.origin.y.0 + info_out.h.0 < c_rect.origin.y.0 + c_rect.h.0 - 72,
        "歌词页输出设备 chip 应在右栏底部、72px 播放栏上方"
    );
    // 输出设备胶囊背景圆角从 9px 收小到 4px：左上角 (2,2) 像素应落在填充内，而不是被圆角切掉露底。
    assert_eq!(
        px(&buf, info_out.origin.x.0 + 2, info_out.origin.y.0 + 2),
        Palette::CHIP,
        "输出设备 chip 背景圆角应更小"
    );
    let (iox, ioy) = center(info_out);
    let u = d.on_pointer_move(iox, ioy, false);
    apply_dirty_compare(&mut d, &mut buf, &u, "hover lyrics info output");
    assert_eq!(d.cursor_shape(), CursorShape::Hand, "信息行输出设备 chip 悬停应为手形");
    maybe_dump(&d, "music-lyrics-info-output");
    let collapse = hit_rect(&d, Hit::LyricsCollapse);
    let (ccx, ccy) = center(collapse);
    let u = d.on_pointer_move(ccx, ccy, false);
    apply_dirty_compare(&mut d, &mut buf, &u, "hover lyrics collapse");
    assert_eq!(d.cursor_shape(), CursorShape::Hand, "折叠按钮悬停应为手形");
    assert_eq!(
        px(&buf, collapse.origin.x.0 + 8, collapse.origin.y.0 + collapse.h.0 / 2),
        Palette::NOW_BTN_HOVER,
        "折叠按钮悬停底色"
    );
    // 折叠 chevron 必须是完整对称的两臂：两臂上端点与底部尖点都落在字形上
    // （music_line 曾把投影参数上限截成一半，导致只画出左半边/变形）。
    // 先把指针移开，避免鼠标光标盖住字形尖点。
    let u = d.on_pointer_move(5, 5, false);
    apply_dirty_compare(&mut d, &mut buf, &u, "leave lyrics collapse");
    let chevron = Palette::NOW_PILL_TEXT;
    let col_x = collapse.origin.x.0 + collapse.w.0 / 2;
    let col_y = collapse.origin.y.0 + collapse.h.0 / 2;
    for (dx, dy) in [(-7i16, -3i16), (7, -3), (0, 4)] {
        let x = (col_x as i16 + dx) as u16;
        let y = (col_y as i16 + dy) as u16;
        assert_eq!(
            px(&buf, x, y),
            chevron,
            "折叠 chevron 端点 ({dx},{dy}) 应被完整绘制"
        );
    }
    maybe_dump(&d, "music-lyrics-collapse-hover");
    let u = click_hit(&mut d, Hit::LyricsCollapse);
    apply_dirty_compare(&mut d, &mut buf, &u, "collapse lyrics page");
    assert!(!d.music.lyrics_open(), "右上角折叠按钮应关闭歌词页");
    assert_eq!(d.music.page(), Page::Home);

    // 点击底部播放栏左侧歌曲封面图标：整页进入歌词界面；再次点击封面退出。
    let u = click_hit(&mut d, Hit::Top(PlayerHit::Cover));
    apply_dirty_compare(&mut d, &mut buf, &u, "cover opens lyrics page");
    assert!(d.music.lyrics_open(), "封面图标应进入歌词界面");
    maybe_dump(&d, "music-cover-lyrics");
    let u = click_hit(&mut d, Hit::Top(PlayerHit::Queue));
    apply_dirty_compare(&mut d, &mut buf, &u, "queue leaves lyrics page");
    assert_eq!(d.music.page(), Page::Queue);
    assert!(!d.music.lyrics_open(), "切到队列 tab 页自动退出歌词");
    let u = click_hit(&mut d, Hit::Top(PlayerHit::Cover));
    apply_dirty_compare(&mut d, &mut buf, &u, "cover opens lyrics from queue");
    assert!(d.music.lyrics_open());
    let u = d.on_key(0x1B);
    apply_dirty_compare(&mut d, &mut buf, &u, "esc cover lyrics");
    assert!(!d.music.lyrics_open());
    assert_eq!(d.music.page(), Page::Queue, "Esc 退出歌词后留在原 tab 页");

    // 空格键播放/暂停。
    let was = d.music.is_playing();
    let u = d.on_key(b' ');
    apply_dirty_compare(&mut d, &mut buf, &u, "space toggle");
    assert_eq!(d.music.is_playing(), !was);
    // 歌词页右下信息行的输出设备 chip 保持可点，进入设置页并退出歌词页。
    let u = click_hit(&mut d, Hit::Top(PlayerHit::Lyrics));
    apply_dirty_compare(&mut d, &mut buf, &u, "open lyrics for info output");
    assert!(d.music.lyrics_open());
    let u = click_hit(&mut d, Hit::Top(PlayerHit::Output));
    apply_dirty_compare(&mut d, &mut buf, &u, "lyrics info output opens settings");
    assert_eq!(d.music.page(), Page::Settings);
    assert!(!d.music.lyrics_open(), "从歌词页信息行点输出设备进入设置页");
}

#[test]
fn music_top_nav_directories_tracks_and_settings_controls() {
    let mut d = Desktop::new(1280, 800);
    open_music(&mut d);
    let mut buf = render_full(&d);

    let u = click_hit(&mut d, Hit::AlbumCard(0));
    apply_dirty_compare(&mut d, &mut buf, &u, "open album");
    assert_eq!(d.music.page(), Page::AlbumDetail(0));
    maybe_dump(&d, "music-album");

    // 顶部导航已去掉返回按钮，改用「首页」标签返回。
    let u = click_hit(&mut d, Hit::HomeTab(0));
    apply_dirty_compare(&mut d, &mut buf, &u, "tab home");
    assert_eq!(d.music.page(), Page::Home);

    let u = click_hit(&mut d, Hit::HomeTab(1));
    apply_dirty_compare(&mut d, &mut buf, &u, "nav tracks");
    assert_eq!(d.music.page(), Page::Tracks);
    maybe_dump(&d, "music-tracks");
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
    let _ = click_hit(&mut d, Hit::HomeTab(1));
    let mut buf = render_full(&d);
    assert_eq!(d.music.page(), Page::Tracks);
    // 列表滚动条实绘：右侧竖列同时出现轨道色与滑块强调色。
    let c0 = content(&d);
    let sx = c0.origin.x.0 + c0.w.0 - 8;
    let mut chips = 0usize;
    let mut thumbs = 0usize;
    for y in c0.origin.y.0..(c0.origin.y.0 + c0.h.0) {
        let p = px(&buf, sx, y);
        if p == Palette::CHIP {
            chips += 1;
        } else if p == Palette::ACCENT {
            thumbs += 1;
        }
    }
    assert!(thumbs >= 20, "曲目列表右侧应绘制滚动条滑块: {thumbs}");
    assert!(chips >= 40, "曲目列表右侧应绘制滚动条轨道: {chips}");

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
    let ex = c.origin.x.0 + c.w.0 / 2;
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
fn music_minimum_window_keeps_player_bar_and_top_nav_legible() {
    let d = Desktop::new(1280, 800);
    let c = d.content_rect(App::Music);
    assert!(c.w.0 >= 760 - 2 && c.h.0 >= 560 - 40);
    // 760×560 最小窗口正文约 758×521，紧凑双行顶部导航仍容纳 9 个标签与专辑卡。
    let min_c = rect(0, 0, 758, 521);
    let play = d
        .music
        .control_rect(min_c, Hit::Top(PlayerHit::PlayPause))
        .expect("min play");
    assert!(play.w.0 >= 30 && play.h.0 >= 30, "最小窗口播放键过小: {play:?}");
    for i in 0..9u8 {
        let tab = d
            .music
            .control_rect(min_c, Hit::HomeTab(i))
            .unwrap_or_else(|| panic!("min tab {i}"));
        assert!(
            tab.w.0 >= 45 && rect_inside(tab, min_c),
            "最小窗口标签 {i} 过窄或越界: {tab:?}"
        );
    }
    let gear = d
        .music
        .control_rect(min_c, Hit::SettingsGear)
        .expect("min gear");
    let profile = d
        .music
        .control_rect(min_c, Hit::Profile)
        .expect("min profile");
    assert!(rect_inside(gear, min_c) && rect_inside(profile, min_c));
    let tab8 = d
        .music
        .control_rect(min_c, Hit::HomeTab(8))
        .expect("min last tab");
    assert!(
        tab8.origin.y.0 >= profile.origin.y.0 + profile.h.0,
        "紧凑模式标签另起一行，不应压住头像/齿轮: tab={tab8:?} profile={profile:?}"
    );
    let card = d
        .music
        .control_rect(min_c, Hit::AlbumCard(0))
        .expect("min album card");
    assert!(
        card.w.0 >= 100 && rect_inside(card, min_c),
        "最小窗口专辑卡过小或越界: {card:?}"
    );
}

#[test]
fn music_home_wheel_scroll_keeps_partial_row_painted() {
    let mut d = Desktop::new(1280, 800);
    open_music(&mut d);
    let c = content(&d);
    let _ = d.on_pointer_move(c.origin.x.0 + c.w.0 / 2, c.origin.y.0 + 200, false);
    // 滚轮每格 72px：5 格后第二行卡顶部越过可视区上沿，只露出下半截。
    for _ in 0..5 {
        let u = d.on_wheel(1);
        assert!(!u.is_empty(), "滚轮应产生脏区");
    }
    assert_eq!(d.music.scroll(), 360, "每格滚轮应走 72px");
    let card5 = hit_rect(&d, Hit::AlbumCard(5));
    // 可视裁剪后的卡片从可视区上沿开始（局部露出），而不是整张消失。
    let top = c.origin.y.0 + 104;
    assert_eq!(card5.origin.y.0, top, "半露专辑卡应从可视区上沿开始: {card5:?}");
    let buf = render_full(&d);
    let mut painted = 0usize;
    for dy in [6u16, 20, 40, 60] {
        for dx in [10u16, 40, 80, 120, 160] {
            let p = px(&buf, card5.origin.x.0 + dx, card5.origin.y.0 + dy);
            if p != Palette::MAIN {
                painted += 1;
            }
        }
    }
    assert!(painted >= 4, "半露专辑卡应真实绘制封面（非背景色），仅 {painted} 个采样点有内容");
    maybe_dump(&d, "music-home-scrolled");
}

#[test]
fn music_minimize_shows_mini_player_card_and_controls_work() {
    let mut d = Desktop::new(1280, 800);
    open_music(&mut d);
    let mut buf = render_full(&d);
    let min_btn = d.min_btn_rect(App::Music);
    let u = click_center(&mut d, min_btn);
    assert!(d.wins[App::Music.index()].minimized, "点标题栏最小化应最小化音乐窗口");
    assert!(d.music_mini_visible(), "最小化后应显示迷你播放器卡片");
    apply_dirty_compare(&mut d, &mut buf, &u, "minimize shows mini card");
    let mr = d.music_mini_rect();
    assert_eq!(mr.w.0, aui_music::MINI_PLAYER_W);
    assert_eq!(mr.h.0, aui_music::MINI_PLAYER_H);
    assert!(mr.origin.x.0 + mr.w.0 <= 1280);
    assert!(mr.origin.y.0 + mr.h.0 <= d.max_rect().h.0);
    // 卡片左侧留白处应绘制深色卡片底。
    assert_eq!(
        px(&buf, mr.origin.x.0 + 10, mr.origin.y.0 + 90),
        Palette::MINI_BG,
        "迷你卡片背景应为 MINI_BG"
    );
    maybe_dump(&d, "music-mini");

    // 悬停播放按钮：局部脏区重绘 + 手形光标。
    let play_c = center(aui_music::mini_hit_rect(mr, aui_music::MiniHit::PlayPause));
    let u = d.on_pointer_move(play_c.0, play_c.1, false);
    apply_dirty_compare(&mut d, &mut buf, &u, "mini hover play");
    let _ = render_full(&d);
    assert_eq!(d.cursor_shape(), CursorShape::Hand, "迷你卡片播放按钮应显示手形");

    // 点击播放：开始播放；最小化状态下 tick 仍推进进度并产生卡片脏区。
    let u = d.on_click(play_c.0, play_c.1);
    apply_dirty_compare(&mut d, &mut buf, &u, "mini play");
    assert!(d.music.is_playing(), "迷你卡片播放按钮应开始播放");
    let u = d.tick(Some(5_000_000));
    apply_dirty_compare(&mut d, &mut buf, &u, "mini tick start");
    let pos0 = d.music.pos_ms();
    let u = d.tick(Some(5_250_000));
    assert!(d.music.pos_ms() > pos0, "最小化时播放进度应继续推进");
    assert!(!u.is_empty(), "最小化 tick 应产生迷你卡片脏区");
    apply_dirty_compare(&mut d, &mut buf, &u, "mini tick");

    // 下一首。
    let cur0 = d.music.current();
    let next_c = center(aui_music::mini_hit_rect(mr, aui_music::MiniHit::Next));
    let u = d.on_click(next_c.0, next_c.1);
    apply_dirty_compare(&mut d, &mut buf, &u, "mini next");
    assert_ne!(d.music.current(), cur0, "迷你卡片下一首应切歌");

    // 桌面歌词开关：开启后悬浮条出现。
    let dl_c = center(aui_music::mini_hit_rect(mr, aui_music::MiniHit::DesktopLyrics));
    let u = d.on_click(dl_c.0, dl_c.1);
    assert!(d.music.desktop_lyrics() && d.music_desktop_lyrics_visible());
    apply_dirty_compare(&mut d, &mut buf, &u, "mini toggle desktop lyrics");
    maybe_dump(&d, "music-mini-lyrics");

    // 拖动卡片空白标题区：位置改变、旧新区域都重绘正确。
    let gx = mr.origin.x.0 + 150;
    let gy = mr.origin.y.0 + 30;
    assert_eq!(aui_music::mini_hit_at(mr, gx, gy), None, "标题区应为拖动空白区");
    let u = d.on_click(gx, gy);
    apply_dirty_compare(&mut d, &mut buf, &u, "mini drag start");
    let u = d.on_pointer_move(gx - 300, gy - 120, true);
    apply_dirty_compare(&mut d, &mut buf, &u, "mini drag move");
    let mr2 = d.music_mini_rect();
    assert!(
        mr2.origin.x.0 != mr.origin.x.0 || mr2.origin.y.0 != mr.origin.y.0,
        "拖动迷你卡片应改变位置: {mr:?} -> {mr2:?}"
    );
    let _ = d.on_pointer_move(gx - 300, gy - 120, false);

    // 恢复窗口：迷你卡片消失、窗口回到前台。
    let restore_c = center(aui_music::mini_hit_rect(mr2, aui_music::MiniHit::Restore));
    let u = d.on_click(restore_c.0, restore_c.1);
    assert!(!d.wins[App::Music.index()].minimized, "恢复按钮应还原音乐窗口");
    assert!(!d.music_mini_visible(), "恢复窗口后迷你卡片应隐藏");
    assert_eq!(d.focused_app(), Some(App::Music));
    apply_dirty_compare(&mut d, &mut buf, &u, "mini restore");
}

#[test]
fn music_desktop_lyrics_overlay_toggle_drag_tick_queue_and_close() {
    let mut d = Desktop::new(1280, 800);
    open_music(&mut d);
    let mut buf = render_full(&d);
    assert!(!d.music_desktop_lyrics_visible(), "默认不显示桌面歌词");
    let u = click_hit(&mut d, Hit::Top(PlayerHit::DesktopLyrics));
    assert!(d.music.desktop_lyrics(), "播放栏桌面歌词按钮应开启悬浮条");
    assert!(d.music_desktop_lyrics_visible());
    apply_dirty_compare(&mut d, &mut buf, &u, "toggle desktop lyrics on");
    let lr = d.music_desktop_lyrics_rect();
    assert_eq!(lr.w.0, aui_music::DESKTOP_LYRICS_W);
    assert_eq!(lr.h.0, aui_music::DESKTOP_LYRICS_H);
    assert_eq!(lr.origin.x.0, (1280 - lr.w.0) / 2, "默认顶部居中");
    // 悬浮条左侧内边距应覆盖在原窗口/壁纸之上（与关闭前背景像素不同）。
    let probe_x = lr.origin.x.0 + 8;
    let probe_y = lr.origin.y.0 + lr.h.0 / 2;
    assert_ne!(
        px(&buf, probe_x, probe_y),
        Palette::MAIN,
        "桌面歌词面板不应还是主窗口底色"
    );
    maybe_dump(&d, "music-desktop-lyrics");

    // 关闭按钮悬停：手形光标；移到面板正文：箭头（可拖动）。
    let close = aui_music::desktop_lyrics_close_rect(lr);
    let (cx, cy) = center(close);
    let u = d.on_pointer_move(cx, cy, false);
    apply_dirty_compare(&mut d, &mut buf, &u, "desktop lyrics hover close");
    let _ = render_full(&d);
    assert_eq!(d.cursor_shape(), CursorShape::Hand, "桌面歌词关闭按钮应显示手形");
    let u = d.on_pointer_move(lr.origin.x.0 + 300, lr.origin.y.0 + 50, false);
    apply_dirty_compare(&mut d, &mut buf, &u, "desktop lyrics hover body");
    let _ = render_full(&d);
    assert_eq!(d.cursor_shape(), CursorShape::Arrow, "桌面歌词正文应可拖动（箭头）");

    // 窗口打开时 tick 同时补窗口内容与桌面歌词脏区。
    let _ = d.music.toggle_play();
    let u = Update::one(content(&d));
    apply_dirty_compare(&mut d, &mut buf, &u, "desktop lyrics play");
    let u = d.tick(Some(9_000_000));
    apply_dirty_compare(&mut d, &mut buf, &u, "desktop lyrics tick start");
    let pos0 = d.music.pos_ms();
    let u = d.tick(Some(9_250_000));
    assert!(d.music.pos_ms() > pos0);
    assert!(!u.is_empty());
    apply_dirty_compare(&mut d, &mut buf, &u, "desktop lyrics tick");

    // 拖动歌词条正文：位置改变。
    let gx = lr.origin.x.0 + 200;
    let gy = lr.origin.y.0 + 24;
    let u = d.on_click(gx, gy);
    apply_dirty_compare(&mut d, &mut buf, &u, "desktop lyrics drag start");
    let u = d.on_pointer_move(gx - 150, gy + 300, true);
    apply_dirty_compare(&mut d, &mut buf, &u, "desktop lyrics drag move");
    let lr2 = d.music_desktop_lyrics_rect();
    assert!(
        lr2.origin.x.0 != lr.origin.x.0 || lr2.origin.y.0 != lr.origin.y.0,
        "拖动桌面歌词应改变位置: {lr:?} -> {lr2:?}"
    );
    let _ = d.on_pointer_move(gx - 150, gy + 300, false);

    // 点关闭 X：悬浮条消失。
    let close2 = aui_music::desktop_lyrics_close_rect(lr2);
    let u = click_center(&mut d, close2);
    assert!(!d.music.desktop_lyrics(), "关闭按钮应关闭桌面歌词");
    assert!(!d.music_desktop_lyrics_visible());
    apply_dirty_compare(&mut d, &mut buf, &u, "desktop lyrics close");

    // 再次开启 → 最小化 → 点迷你卡片队列按钮：恢复窗口并跳队列页，桌面歌词保持开启。
    let u = click_hit(&mut d, Hit::Top(PlayerHit::DesktopLyrics));
    apply_dirty_compare(&mut d, &mut buf, &u, "desktop lyrics on again");
    assert!(d.music.desktop_lyrics());
    let min_btn = d.min_btn_rect(App::Music);
    let u = click_center(&mut d, min_btn);
    apply_dirty_compare(&mut d, &mut buf, &u, "minimize with desktop lyrics");
    assert!(d.music_mini_visible());
    let mr = d.music_mini_rect();
    let qc = center(aui_music::mini_hit_rect(mr, aui_music::MiniHit::Queue));
    let u = d.on_click(qc.0, qc.1);
    assert!(!d.wins[App::Music.index()].minimized, "队列按钮应恢复窗口");
    assert!(!d.music_mini_visible());
    assert_eq!(d.music.page(), Page::Queue, "队列按钮应跳到队列页");
    assert!(d.music.desktop_lyrics(), "恢复窗口不应关闭桌面歌词");
    apply_dirty_compare(&mut d, &mut buf, &u, "mini queue restore");

    // 关闭音乐窗口：桌面歌词自动关闭、悬浮条区域重绘正确。
    let close_btn = d.close_rect(App::Music);
    let u = click_center(&mut d, close_btn);
    assert!(!d.wins[App::Music.index()].open);
    assert!(!d.music.desktop_lyrics(), "关闭音乐窗口应自动关闭桌面歌词");
    assert!(!d.music_desktop_lyrics_visible());
    apply_dirty_compare(&mut d, &mut buf, &u, "close app clears desktop lyrics");
    maybe_dump(&d, "music-desktop-lyrics-off");
}
