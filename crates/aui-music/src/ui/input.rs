//! 命中测试、点击分发、悬停矩形与滚动上限。

use super::*;
use crate::Music;

/// 指针位置的命中项（用于绘制悬停态与点击分发）。
pub fn hit_at(m: &Music, content: Rect, x: u16, y: u16) -> Option<Hit> {
    let f = frame_home(content);
    if m.lyrics_open() {
        // 整页歌词覆盖顶栏与主区，但底部播放栏仍然可用；左侧波形条可点击跳转。
        if contains(f.player, x, y) {
            return player_hit(m, &f, x, y);
        }
        let lp = lyrics_page_layout(content);
        if contains(lp.collapse, x, y) {
            return Some(Hit::LyricsCollapse);
        }
        if contains(lp.wave, x, y) {
            return Some(Hit::LyricsWave);
        }
        if contains(lp.info_output, x, y) {
            return Some(Hit::Top(PlayerHit::Output));
        }
        return None;
    }
    if contains(f.player, x, y) {
        return player_hit(m, &f, x, y);
    }
    if let Some(h) = nav_hit(m, &f, x, y) {
        return Some(h);
    }
    if m.page() == Page::Home {
        return home_body_hit(m, &f, x, y);
    }
    if contains(f.main, x, y) {
        return main_hit(m, &f, x, y);
    }
    None
}

/// 全页面共用的顶部导航条命中（搜索 / 9 个中文功能标签 / ORIGIN / 头像 / 齿轮）。
fn nav_hit(m: &Music, f: &Frame, x: u16, y: u16) -> Option<Hit> {
    let l = home_layout(f);
    let _ = m;
    if contains(l.search, x, y) || contains(l.search_line, x, y) {
        return Some(Hit::Search);
    }
    let mut i = 0usize;
    while i < NAV_TAB_COUNT {
        if contains(l.tabs[i], x, y) {
            return Some(Hit::HomeTab(i as u8));
        }
        i += 1;
    }
    if contains(l.logo, x, y) {
        return Some(Hit::HomeLogo);
    }
    if contains(l.profile, x, y) {
        return Some(Hit::Profile);
    }
    if contains(l.gear, x, y) {
        return Some(Hit::SettingsGear);
    }
    None
}

fn player_hit(m: &Music, f: &Frame, x: u16, y: u16) -> Option<Hit> {
    let l = player_layout(f);
    let checks: [(Rect, PlayerHit); 12] = [
        (l.cover, PlayerHit::Cover),
        (l.like, PlayerHit::Like),
        (l.lyrics, PlayerHit::Lyrics),
        (l.queue, PlayerHit::Queue),
        (l.dlyrics, PlayerHit::DesktopLyrics),
        (l.shuffle, PlayerHit::Shuffle),
        (l.prev, PlayerHit::Prev),
        (l.play, PlayerHit::PlayPause),
        (l.next, PlayerHit::Next),
        (l.repeat, PlayerHit::Repeat),
        (l.seek, PlayerHit::Seek),
        (l.vol_bar, PlayerHit::Volume),
    ];
    let mut i = 0usize;
    while i < checks.len() {
        if contains(checks[i].0, x, y) {
            return Some(Hit::Top(checks[i].1));
        }
        i += 1;
    }
    let _ = m;
    None
}

/// 首页第二行工具条（后退 / Favorites / 网格 / 列表）与专辑网格命中。
fn home_body_hit(m: &Music, f: &Frame, x: u16, y: u16) -> Option<Hit> {
    let l = home_layout(f);
    if (m.back_enabled() || m.page() != Page::Home) && contains(l.back, x, y) {
        return Some(Hit::Back);
    }
    if contains(l.fav, x, y) {
        return Some(Hit::HomeFav);
    }
    if contains(l.grid_btn, x, y) {
        return Some(Hit::HomeGrid);
    }
    if contains(l.list_btn, x, y) {
        return Some(Hit::HomeList);
    }
    if contains(l.view, x, y) {
        let scroll = m.scroll();
        let vtop = i32::from(l.view.origin.y.0);
        let vbot = i32::from(rbottom(l.view));
        let x32 = i32::from(x);
        let y32 = i32::from(y);
        let mut k = 0usize;
        while k < ALBUM_COUNT {
            let (cx, cy) = home_card_pos(&l, k, scroll);
            if cy < vbot && cy + i32::from(l.cell_h) > vtop {
                if x32 >= i32::from(cx)
                    && x32 < i32::from(cx) + i32::from(l.cell_w)
                    && y32 >= cy
                    && y32 < cy + i32::from(l.cell_h)
                {
                    return Some(Hit::AlbumCard(k as u8));
                }
            }
            k += 1;
        }
    }
    None
}

fn like_rect_for(view: Rect, row: Rect) -> Rect {
    let cols = row_cols(rect(
        view.origin.x.0 + MAIN_PAD,
        view.origin.y.0,
        view.w.0.saturating_sub(MAIN_PAD * 2),
        ROW_H,
    ));
    rect(cols.like_x, row.origin.y.0 + 5, 22, 20)
}

fn hit_rows(
    _m: &Music,
    view: Rect,
    rows: &[u8],
    scroll: u16,
    y0_offset: u16,
    queue_page: bool,
    x: u16,
    y: u16,
) -> Option<Hit> {
    if !contains(view, x, y) {
        return None;
    }
    let vtop = i32::from(view.origin.y.0);
    let vbot = i32::from(rbottom(view));
    let mut i = 0usize;
    while i < rows.len() && i < 255 {
        let (row, ry) = row_rect_at(view, scroll, y0_offset, i);
        if ry >= 0 && ry < vbot && ry + i32::from(ROW_H) > vtop && contains(row, x, y) {
            let id = rows[i];
            if contains(like_rect_for(view, row), x, y) {
                return Some(Hit::LikeTrack(id));
            }
            return Some(if queue_page {
                Hit::QueueRow(i as u8)
            } else {
                Hit::Track(id)
            });
        }
        i += 1;
    }
    None
}

fn main_hit(m: &Music, f: &Frame, x: u16, y: u16) -> Option<Hit> {
    match m.page() {
        Page::Home => home_body_hit(m, f, x, y),
        Page::Settings => settings_hit(m, f, x, y),
        Page::Albums => albums_hit(m, f, x, y),
        Page::AlbumDetail(a) => album_detail_hit(m, f, a, x, y),
        Page::Artists => artists_hit(m, f, x, y),
        Page::ArtistDetail(a) => artist_detail_hit(m, f, a, x, y),
        Page::Genres => genres_hit(m, f, x, y),
        Page::Folders => folders_hit(m, f, x, y),
        Page::Playlists => playlists_hit(m, f, x, y),
        Page::PlaylistDetail(p) => playlist_detail_hit(m, f, p, x, y),
        Page::Search => search_hit(m, f, x, y),
        _ => standard_list_hit(m, f, x, y),
    }
}

// ---- 设置页 ----

fn settings_hit(m: &Music, f: &Frame, x: u16, y: u16) -> Option<Hit> {
    let l = settings_layout(m, f);
    let mut i = 0usize;
    while i < 4 {
        if let Some(r) = l.dev_card[i] {
            if contains(r, x, y) {
                return Some(Hit::Device(i as u8));
            }
        }
        i += 1;
    }
    if let Some(r) = l.excl_toggle {
        if contains(r, x, y) {
            return Some(Hit::Exclusive);
        }
    }
    if let Some(r) = l.dsd_toggle {
        if contains(r, x, y) {
            return Some(Hit::DsdDop);
        }
    }
    let mut k = 0usize;
    while k < 4 {
        if let Some(r) = l.qual_opts[k] {
            if contains(r, x, y) {
                return Some(Hit::Quality(k as u8));
            }
        }
        k += 1;
    }
    if let Some(r) = l.test_btn {
        if contains(r, x, y) {
            return Some(Hit::DacTest);
        }
    }
    None
}

// ---- 专辑 ----

fn albums_hit(m: &Music, f: &Frame, x: u16, y: u16) -> Option<Hit> {
    let h = header_rect(f);
    let fr = rect(rright(h).saturating_sub(96), h.origin.y.0 + 6, 96, 28);
    if contains(fr, x, y) {
        return Some(Hit::HiresFilter);
    }
    let view = view_rect(f, Page::Albums);
    if !contains(view, x, y) {
        return None;
    }
    let ids = if m.hires_only() {
        Music::hires_album_ids()
    } else {
        all_albums()
    };
    let g = album_grid(f);
    let mut i = 0usize;
    while i < ids.len() {
        let (gx, gy) = grid_pos(f, view, &g, i, m.scroll());
        if gy >= 0 && gy < i32::from(rbottom(view)) && gy + i32::from(g.h) > i32::from(view.origin.y.0) {
            let r = rect(gx, gy as u16, g.w, g.h);
            if contains(r, x, y) {
                return Some(Hit::AlbumCard(ids.as_slice()[i]));
            }
        }
        i += 1;
    }
    None
}

fn album_detail_hit(m: &Music, f: &Frame, album: u8, x: u16, y: u16) -> Option<Hit> {
    let (_, _, _, play, shuffle) = album_detail_layout(f);
    if contains(play, x, y) {
        return Some(Hit::PlayAll);
    }
    if contains(shuffle, x, y) {
        return Some(Hit::ShuffleAll);
    }
    let tracks = Music::album_tracks(album);
    let view = view_rect(f, Page::AlbumDetail(album));
    hit_rows(m, view, tracks.as_slice(), m.scroll(), 0, false, x, y)
}

// ---- 艺人 ----

fn artists_hit(m: &Music, f: &Frame, x: u16, y: u16) -> Option<Hit> {
    let view = view_rect(f, Page::Artists);
    if !contains(view, x, y) {
        return None;
    }
    let g = artist_grid(f);
    let mut i = 0usize;
    while i < ARTIST_COUNT {
        let (gx, gy) = grid_pos(f, view, &g, i, m.scroll());
        if gy >= 0 && gy < i32::from(rbottom(view)) && gy + i32::from(g.h) > i32::from(view.origin.y.0) {
            if contains(rect(gx, gy as u16, g.w, g.h), x, y) {
                return Some(Hit::ArtistCard(i as u8));
            }
        }
        i += 1;
    }
    None
}

fn artist_detail_hit(m: &Music, f: &Frame, artist: u8, x: u16, y: u16) -> Option<Hit> {
    let (_, _, _, play, shuffle) = artist_detail_layout(f);
    if contains(play, x, y) {
        return Some(Hit::PlayAll);
    }
    if contains(shuffle, x, y) {
        return Some(Hit::ShuffleAll);
    }
    let view = view_rect(f, Page::ArtistDetail(artist));
    if !contains(view, x, y) {
        return None;
    }
    let albums = Music::artist_albums(artist);
    let songs = Music::artist_tracks(artist);
    let base = i32::from(view.origin.y.0) - i32::from(m.scroll()) + 2;
    let mut yoff: u16 = 22;
    if !albums.is_empty() {
        let row_y = base + 20;
        if row_y >= 0 {
            let mut i = 0usize;
            while i < albums.len() {
                let ax = view.origin.x.0 + MAIN_PAD + (i as u16) * 128;
                let r = rect(ax, row_y as u16, 112, 88);
                if ax + 112 <= rright(view) && contains(r, x, y) {
                    return Some(Hit::AlbumCard(albums.as_slice()[i]));
                }
                i += 1;
            }
        }
        yoff = 142;
    }
    hit_rows(m, view, songs.as_slice(), m.scroll(), yoff, false, x, y)
}

// ---- 流派 ----

fn genres_hit(m: &Music, f: &Frame, x: u16, y: u16) -> Option<Hit> {
    let view = view_rect(f, Page::Genres);
    if !contains(view, x, y) {
        return None;
    }
    let g = genre_grid(f);
    let mut i = 0usize;
    while i < GENRE_COUNT {
        let (gx, gy) = grid_pos(f, view, &g, i, m.scroll());
        if gy >= 0 && gy < i32::from(rbottom(view)) && gy + i32::from(g.h) > i32::from(view.origin.y.0) {
            if contains(rect(gx, gy as u16, g.w, g.h), x, y) {
                return Some(Hit::GenreCard(i as u8));
            }
        }
        i += 1;
    }
    None
}

// ---- 文件夹 ----

fn folders_hit(m: &Music, f: &Frame, x: u16, y: u16) -> Option<Hit> {
    let view = view_rect(f, Page::Folders);
    if !contains(view, x, y) {
        return None;
    }
    let mut i = 0usize;
    while i < FOLDER_COUNT {
        let (card, ry) = folder_row_at(f, view, i, m.scroll());
        if ry >= 0 && ry < i32::from(rbottom(view)) && ry + 56 > i32::from(view.origin.y.0) && contains(card, x, y) {
            return Some(Hit::FolderCard(i as u8));
        }
        i += 1;
    }
    None
}

// ---- 歌单 ----

fn playlists_hit(m: &Music, f: &Frame, x: u16, y: u16) -> Option<Hit> {
    let view = view_rect(f, Page::Playlists);
    if !contains(view, x, y) {
        return None;
    }
    let g = playlist_grid(f);
    let mut i = 0usize;
    while i < PLAYLIST_COUNT {
        let (gx, gy) = grid_pos(f, view, &g, i, m.scroll());
        if gy >= 0 && gy < i32::from(rbottom(view)) && gy + i32::from(g.h) > i32::from(view.origin.y.0) {
            if contains(rect(gx, gy as u16, g.w, g.h), x, y) {
                return Some(Hit::PlaylistCard(i as u8));
            }
        }
        i += 1;
    }
    None
}

fn playlist_detail_hit(m: &Music, f: &Frame, id: u8, x: u16, y: u16) -> Option<Hit> {
    let (_, _, play, shuffle) = playlist_detail_layout(f);
    if contains(play, x, y) {
        return Some(Hit::PlayAll);
    }
    if contains(shuffle, x, y) {
        return Some(Hit::ShuffleAll);
    }
    let rows = m.playlist_tracks(id);
    if rows.is_empty() {
        return None;
    }
    let view = view_rect(f, Page::PlaylistDetail(id));
    hit_rows(m, view, rows.as_slice(), m.scroll(), 0, false, x, y)
}

// ---- 搜索 ----

fn search_hit(m: &Music, f: &Frame, x: u16, y: u16) -> Option<Hit> {
    let view = view_rect(f, Page::Search);
    if !contains(view, x, y) || m.search_text().is_empty() {
        return None;
    }
    let sl = search_layout(m, f);
    let vtop = i32::from(view.origin.y.0);
    let vbot = i32::from(rbottom(view));
    let area_x = f.main.origin.x.0 + MAIN_PAD;
    let area_w = f.main.w.0.saturating_sub(MAIN_PAD * 2);
    let cols = row_cols(rect(area_x, view.origin.y.0, area_w, ROW_H));

    let mut i = 0usize;
    while i < sl.tracks.len() {
        let ry = sl.tracks_y + (i as i32) * i32::from(ROW_H);
        if ry >= vtop && ry < vbot && ry >= 0 {
            let row = rect(area_x, ry as u16, area_w, ROW_H);
            if contains(row, x, y) {
                let id = sl.tracks.as_slice()[i];
                let lr = rect(cols.like_x, row.origin.y.0 + 5, 22, 20);
                if contains(lr, x, y) {
                    return Some(Hit::LikeTrack(id));
                }
                return Some(Hit::Track(id));
            }
        }
        i += 1;
    }
    let mut j = 0usize;
    while j < sl.albums.len() {
        let ry = sl.albums_y + (j as i32) * 44;
        if ry >= vtop && ry < vbot && ry >= 0 {
            let row = rect(area_x, ry as u16, area_w, 42);
            if contains(row, x, y) {
                return Some(Hit::AlbumCard(sl.albums.as_slice()[j]));
            }
        }
        j += 1;
    }
    let mut k = 0usize;
    while k < sl.artists.len() {
        let ry = sl.artists_y + (k as i32) * 40;
        if ry >= vtop && ry < vbot && ry >= 0 {
            let row = rect(area_x, ry as u16, area_w, 38);
            if contains(row, x, y) {
                return Some(Hit::ArtistCard(sl.artists.as_slice()[k]));
            }
        }
        k += 1;
    }
    None
}

// ---- 标准列表 ----

fn standard_list_hit(m: &Music, f: &Frame, x: u16, y: u16) -> Option<Hit> {
    let page = m.page();
    let rows = m.page_tracks(page);
    if !rows.is_empty() {
        let play = header_play_btn(f);
        let shuf = header_shuffle_btn(f);
        if contains(play, x, y) {
            return Some(Hit::PlayAll);
        }
        if contains(shuf, x, y) {
            return Some(Hit::ShuffleAll);
        }
    }
    let view = view_rect(f, page);
    hit_rows(m, view, rows.as_slice(), m.scroll(), 0, page == Page::Queue, x, y)
}

// ---------------------------------------------------------------------------
// 滚动上限
// ---------------------------------------------------------------------------

fn grid_total(g: &GridL, n: usize) -> u16 {
    if n == 0 {
        return 0;
    }
    let rows = (n + usize::from(g.cols) - 1) / usize::from(g.cols);
    (rows as u16)
        .saturating_mul(g.step)
        .saturating_sub(g.gap_y)
}

/// 当前页面最大纵向滚动量（像素）。
pub fn max_scroll(m: &Music, content: Rect) -> u16 {
    let f = frame_home(content);
    let page = m.page();
    let view = view_rect(&f, page);
    match page {
        Page::Home => {
            let hl = home_layout(&f);
            home_grid_total(&hl, ALBUM_COUNT).saturating_sub(hl.view.h.0)
        }
        Page::Settings => SET_TOTAL_H.saturating_sub(f.body.h.0),
        Page::Albums => {
            let n = if m.hires_only() {
                Music::hires_album_ids().len()
            } else {
                ALBUM_COUNT
            };
            grid_total(&album_grid(&f), n).saturating_sub(view.h.0)
        }
        Page::Artists => grid_total(&artist_grid(&f), ARTIST_COUNT).saturating_sub(view.h.0),
        Page::Genres => grid_total(&genre_grid(&f), GENRE_COUNT).saturating_sub(view.h.0),
        Page::Playlists => grid_total(&playlist_grid(&f), PLAYLIST_COUNT).saturating_sub(view.h.0),
        Page::Folders => ((FOLDER_COUNT as u16) * 64 - 8).saturating_sub(view.h.0),
        Page::AlbumDetail(a) => (Music::album_tracks(a).len() as u16)
            .saturating_mul(ROW_H)
            .saturating_sub(view.h.0),
        Page::ArtistDetail(a) => {
            let mut h = 22u16;
            if !Music::artist_albums(a).is_empty() {
                h = h.saturating_add(120);
            }
            h.saturating_add((Music::artist_tracks(a).len() as u16).saturating_mul(ROW_H))
                .saturating_sub(view.h.0)
        }
        Page::PlaylistDetail(p) => {
            let rows = m.playlist_tracks(p);
            if rows.is_empty() {
                0
            } else {
                (rows.len() as u16).saturating_mul(ROW_H).saturating_sub(view.h.0)
            }
        }
        Page::Search => {
            let sl = search_layout(m, &f);
            sl.total_h.saturating_sub(view.h.0)
        }
        _ => (m.page_tracks(page).len() as u16)
            .saturating_mul(ROW_H)
            .saturating_sub(view.h.0),
    }
}

// ---------------------------------------------------------------------------
// 悬停矩形
// ---------------------------------------------------------------------------

/// 命中项对应的屏幕矩形（供桌面端做悬停重绘/光标反馈）。
pub fn control_rect(m: &Music, content: Rect, hit: Hit) -> Option<Rect> {
    let f = frame_home(content);
    let hl = home_layout(&f);
    let l = player_layout(&f);
    match hit {
        Hit::Top(ph) => match ph {
            PlayerHit::PlayPause => Some(l.play),
            PlayerHit::Next => Some(l.next),
            PlayerHit::Prev => Some(l.prev),
            PlayerHit::Shuffle => Some(l.shuffle),
            PlayerHit::Repeat => Some(l.repeat),
            PlayerHit::Like => Some(l.like),
            PlayerHit::Lyrics => Some(l.lyrics),
            PlayerHit::Queue => Some(l.queue),
            PlayerHit::DesktopLyrics => Some(l.dlyrics),
            PlayerHit::Seek => Some(l.seek),
            PlayerHit::Volume => Some(l.vol_bar),
            PlayerHit::Output => {
                if m.lyrics_open() {
                    Some(lyrics_page_layout(content).info_output)
                } else {
                    None
                }
            }
            PlayerHit::Cover => Some(l.cover),
        },
        Hit::Back => {
            if m.page() == Page::Home {
                Some(hl.back)
            } else {
                None
            }
        }
        Hit::Search => Some(hl.search),
        Hit::SettingsGear => Some(hl.gear),
        Hit::Profile => Some(hl.profile),
        Hit::HomeTab(i) => {
            let idx = usize::from(i);
            if idx < NAV_TAB_COUNT {
                Some(hl.tabs[idx])
            } else {
                None
            }
        }
        Hit::HomeLogo => Some(hl.logo),
        Hit::HomeFav => Some(hl.fav),
        Hit::HomeGrid => Some(hl.grid_btn),
        Hit::HomeList => Some(hl.list_btn),
        Hit::LyricsWave => Some(lyrics_page_layout(content).wave),
        Hit::LyricsCollapse => Some(lyrics_page_layout(content).collapse),
        Hit::Quick(_) => None,
        Hit::Nav(Nav::Home) => Some(hl.tabs[0]),
        Hit::Nav(Nav::Tracks) | Hit::Nav(Nav::Library) => Some(hl.tabs[1]),
        Hit::Nav(Nav::Albums) => Some(hl.tabs[2]),
        Hit::Nav(Nav::Artists) => Some(hl.tabs[3]),
        Hit::Nav(Nav::Genres) => Some(hl.tabs[4]),
        Hit::Nav(Nav::Folders) => Some(hl.tabs[5]),
        Hit::Nav(Nav::Playlist(_)) => Some(hl.tabs[6]),
        Hit::Nav(Nav::Liked) => Some(hl.tabs[7]),
        Hit::Nav(Nav::Recent) => Some(hl.tabs[8]),
        Hit::Nav(Nav::Profile) => Some(hl.profile),
        Hit::Nav(Nav::Settings) => Some(hl.gear),
        Hit::Nav(Nav::PinnedAlbum(_)) => Some(hl.tabs[2]),
        Hit::HeroPlay | Hit::HeroShuffle | Hit::HeroLike | Hit::HeroSeek => None,
        Hit::UpNext(_) | Hit::RecentTrack(_) | Hit::MixCard(_) => None,
        Hit::HiresFilter => {
            let h = header_rect(&f);
            Some(rect(rright(h).saturating_sub(96), h.origin.y.0 + 6, 96, 28))
        }
        Hit::PlayAll | Hit::ShuffleAll => {
            let play = matches!(hit, Hit::PlayAll);
            match m.page() {
                Page::AlbumDetail(a) => {
                    let (_, _, _, p, s) = album_detail_layout(&f);
                    let _ = a;
                    Some(if play { p } else { s })
                }
                Page::ArtistDetail(a) => {
                    let (_, _, _, p, s) = artist_detail_layout(&f);
                    let _ = a;
                    Some(if play { p } else { s })
                }
                Page::PlaylistDetail(p) => {
                    let (_, _, pb, sb) = playlist_detail_layout(&f);
                    let _ = p;
                    Some(if play { pb } else { sb })
                }
                _ => Some(if play {
                    header_play_btn(&f)
                } else {
                    header_shuffle_btn(&f)
                }),
            }
        }
        Hit::Track(id) | Hit::LikeTrack(id) => track_hit_rect(m, &f, hit, id),
        Hit::QueueRow(idx) => {
            let view = view_rect(&f, Page::Queue);
            let (row, _) = row_rect_at(view, m.scroll(), 0, usize::from(idx));
            Some(row)
        }
        Hit::AlbumCard(a) => match m.page() {
            Page::Home => {
                let idx = usize::from(a);
                if idx < ALBUM_COUNT {
                    let (gx, gy) = home_card_pos(&hl, idx, m.scroll());
                    let vtop = i32::from(hl.view.origin.y.0);
                    let vbot = i32::from(rbottom(hl.view));
                    let cy0 = gy.max(vtop).max(0);
                    let cy1 = (gy + i32::from(hl.cell_h)).min(vbot).max(0);
                    if gy < vbot && cy1 > cy0 {
                        return Some(rect(gx, cy0 as u16, hl.cell_w, (cy1 - cy0) as u16));
                    }
                }
                None
            }
            Page::Albums => {
                let ids = if m.hires_only() {
                    Music::hires_album_ids()
                } else {
                    all_albums()
                };
                let mut i = 0usize;
                while i < ids.len() {
                    if ids.as_slice()[i] == a {
                        let g = album_grid(&f);
                        let view = view_rect(&f, Page::Albums);
                        let (gx, gy) = grid_pos(&f, view, &g, i, m.scroll());
                        if gy >= 0 {
                            return Some(rect(gx, gy as u16, g.w, g.h));
                        }
                        return None;
                    }
                    i += 1;
                }
                None
            }
            Page::AlbumDetail(_) | Page::ArtistDetail(_) | Page::Search => {
                // 详情页与搜索页中的专辑行按当前可见位置返回大致条目矩形（由卡片布局决定）
                let view = view_rect(&f, m.page());
                if matches!(m.page(), Page::AlbumDetail(_)) {
                    Some(view)
                } else {
                    None
                }
            }
            _ => None,
        },
        Hit::ArtistCard(a) => {
            if m.page() == Page::Artists {
                let g = artist_grid(&f);
                let view = view_rect(&f, Page::Artists);
                let (gx, gy) = grid_pos(&f, view, &g, usize::from(a), m.scroll());
                if gy >= 0 {
                    return Some(rect(gx, gy as u16, g.w, g.h));
                }
            }
            None
        }
        Hit::GenreCard(g) => {
            if m.page() == Page::Genres {
                let gl = genre_grid(&f);
                let view = view_rect(&f, Page::Genres);
                let (gx, gy) = grid_pos(&f, view, &gl, usize::from(g), m.scroll());
                if gy >= 0 {
                    return Some(rect(gx, gy as u16, gl.w, gl.h));
                }
            }
            None
        }
        Hit::FolderCard(fd) => {
            if m.page() == Page::Folders {
                let view = view_rect(&f, Page::Folders);
                let (card, _) = folder_row_at(&f, view, usize::from(fd), m.scroll());
                return Some(card);
            }
            None
        }
        Hit::PlaylistCard(p) => {
            if m.page() == Page::Playlists {
                let g = playlist_grid(&f);
                let view = view_rect(&f, Page::Playlists);
                let (gx, gy) = grid_pos(&f, view, &g, usize::from(p), m.scroll());
                if gy >= 0 {
                    return Some(rect(gx, gy as u16, g.w, g.h));
                }
            }
            None
        }
        Hit::Device(d) => {
            let sl = settings_layout(m, &f);
            let idx = usize::from(d);
            if idx < 4 {
                sl.dev_card[idx]
            } else {
                None
            }
        }
        Hit::Exclusive => settings_layout(m, &f).excl_toggle,
        Hit::DsdDop => settings_layout(m, &f).dsd_toggle,
        Hit::Quality(q) => {
            let idx = usize::from(q);
            let sl = settings_layout(m, &f);
            if idx < 4 {
                sl.qual_opts[idx]
            } else {
                None
            }
        }
        Hit::DacTest => settings_layout(m, &f).test_btn,
    }
}

fn track_hit_rect(m: &Music, f: &Frame, hit: Hit, id: u8) -> Option<Rect> {
    let page = m.page();
    if page == Page::Search {
        return search_track_rect(m, f, id, hit);
    }
    let view = view_rect(f, page);
    let rows = m.page_tracks(page);
    let yoff: u16 = match page {
        Page::ArtistDetail(a) => {
            if Music::artist_albums(a).is_empty() {
                22
            } else {
                142
            }
        }
        _ => 0,
    };
    let mut i = 0usize;
    while i < rows.len() {
        let row_id = rows.as_slice()[i];
        if row_id == id {
            let (row, ry) = row_rect_at(view, m.scroll(), yoff, i);
            if ry < 0 {
                return None;
            }
            if matches!(hit, Hit::LikeTrack(_)) {
                return Some(like_rect_for(view, row));
            }
            return Some(row);
        }
        i += 1;
    }
    None
}

fn search_track_rect(m: &Music, f: &Frame, id: u8, hit: Hit) -> Option<Rect> {
    let sl = search_layout(m, f);
    let view = view_rect(f, Page::Search);
    let area_x = f.main.origin.x.0 + MAIN_PAD;
    let area_w = f.main.w.0.saturating_sub(MAIN_PAD * 2);
    let cols = row_cols(rect(area_x, view.origin.y.0, area_w, ROW_H));
    let mut i = 0usize;
    while i < sl.tracks.len() {
        if sl.tracks.as_slice()[i] == id {
            let ry = sl.tracks_y + (i as i32) * i32::from(ROW_H);
            if ry < 0 {
                return None;
            }
            let row = rect(area_x, ry as u16, area_w, ROW_H);
            if matches!(hit, Hit::LikeTrack(_)) {
                return Some(rect(cols.like_x, row.origin.y.0 + 5, 22, 20));
            }
            return Some(row);
        }
        i += 1;
    }
    None
}

// ---------------------------------------------------------------------------
// 点击分发
// ---------------------------------------------------------------------------

/// 处理鼠标左键点击；返回界面状态是否发生变化（是否需要重绘）。
pub fn click(m: &mut Music, content: Rect, x: u16, y: u16) -> bool {
    let f = frame_home(content);
    let Some(hit) = hit_at(m, content, x, y) else {
        return false;
    };
    let l = player_layout(&f);
    match hit {
        Hit::Top(PlayerHit::Cover) => {
            if m.current().is_some() {
                m.toggle_lyrics()
            } else {
                false
            }
        }
        Hit::Top(PlayerHit::PlayPause) | Hit::HeroPlay => m.toggle_play(),
        Hit::Top(PlayerHit::Next) => m.next(),
        Hit::Top(PlayerHit::Prev) => m.prev(),
        Hit::Top(PlayerHit::Shuffle) | Hit::HeroShuffle => m.toggle_shuffle(),
        Hit::Top(PlayerHit::Repeat) => m.cycle_repeat(),
        Hit::Top(PlayerHit::Like) | Hit::HeroLike => m.toggle_like_current(),
        Hit::Top(PlayerHit::Lyrics) => m.toggle_lyrics(),
        Hit::LyricsCollapse => m.toggle_lyrics(),
        Hit::Top(PlayerHit::Queue) => m.goto(Page::Queue),
        Hit::Top(PlayerHit::DesktopLyrics) => m.toggle_desktop_lyrics(),
        Hit::Top(PlayerHit::Seek) => {
            let p = seek_permille(&l, x);
            m.seek_permille(p)
        }
        Hit::Top(PlayerHit::Volume) => {
            let v = volume_at(&l, x);
            m.set_volume(v)
        }
        Hit::Top(PlayerHit::Output) => m.goto(Page::Settings),
        Hit::LyricsWave => {
            let lp = lyrics_page_layout(content);
            let p = lyrics_wave_permille(lp.wave, x);
            m.seek_permille(p)
        }
        Hit::HeroSeek => false,
        Hit::Back => {
            if m.lyrics_open() {
                m.toggle_lyrics()
            } else if m.back() {
                true
            } else if m.page() != Page::Home {
                m.nav(Nav::Home)
            } else {
                false
            }
        }
        Hit::Search => m.begin_search(),
        Hit::SettingsGear => m.goto(Page::Settings),
        Hit::Profile => m.nav(Nav::Profile),
        Hit::HomeTab(i) => match i {
            0 => m.nav(Nav::Home),
            1 => m.nav(Nav::Tracks),
            2 => m.nav(Nav::Albums),
            3 => m.nav(Nav::Artists),
            4 => m.nav(Nav::Genres),
            5 => m.nav(Nav::Folders),
            6 => m.goto(Page::Playlists),
            7 => m.nav(Nav::Liked),
            _ => m.nav(Nav::Recent),
        },
        Hit::HomeLogo => m.nav(Nav::Home),
        Hit::HomeFav => m.nav(Nav::Liked),
        Hit::HomeGrid => false,
        Hit::HomeList => m.nav(Nav::Tracks),
        Hit::Nav(n) => m.nav(n),
        Hit::Quick(i) => {
            let n = match i {
                0 => Nav::Home,
                1 => Nav::Tracks,
                2 => Nav::Albums,
                3 => Nav::Artists,
                4 => Nav::Genres,
                _ => Nav::Folders,
            };
            m.nav(n)
        }
        Hit::Track(id) => m.play_track(id),
        Hit::LikeTrack(id) => m.toggle_like(id),
        Hit::AlbumCard(a) => m.goto(Page::AlbumDetail(a)),
        Hit::ArtistCard(a) => m.goto(Page::ArtistDetail(a)),
        Hit::GenreCard(g) => m.goto(Page::GenreDetail(g)),
        Hit::FolderCard(fd) => m.goto(Page::FolderDetail(fd)),
        Hit::PlaylistCard(p) => m.goto(Page::PlaylistDetail(p)),
        Hit::PlayAll => m.play_all(),
        Hit::ShuffleAll => m.shuffle_play(),
        Hit::QueueRow(idx) => m.jump_queue(idx),
        Hit::UpNext(id) => {
            let pos = m.queue().iter().position(|&v| v == id);
            match pos {
                Some(p) => m.jump_queue(p as u8),
                None => m.play_track(id),
            }
        }
        Hit::RecentTrack(id) => {
            let list = m.recent_tracks();
            m.play_list(list.as_slice(), id)
        }
        Hit::MixCard(k) => {
            let list = m.mix_tracks(usize::from(k));
            if list.is_empty() {
                false
            } else {
                let first = list.as_slice()[0];
                m.play_list(list.as_slice(), first)
            }
        }
        Hit::HiresFilter => m.toggle_hires_filter(),
        Hit::Device(i) => m.select_device(i),
        Hit::Exclusive => {
            let next = !m.exclusive();
            m.set_exclusive(next)
        }
        Hit::DsdDop => m.toggle_dsd_dop(),
        Hit::Quality(q) => m.set_quality(q),
        Hit::DacTest => m.test_dac(),
    }
}