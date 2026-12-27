//! **ADR-870**：参考 RustMusic Desktop 实现的 AUI 音乐播放器 —— 独立可插拔 crate `aui-music`。
//!
//! - `no_std`、零堆、零 `unsafe`，只依赖 `aui-core`；整个目录可删除。
//! - 模型：会话内曲库（曲目/专辑/艺人/流派/文件夹/歌单）、播放队列、随机与循环、
//!   进度推进、喜欢/最近播放/播放次数、智能歌单、同步歌词、搜索与音频输出设置。
//! - 界面（`ui` 模块）：顶部 ORIGIN 全局导航（返回/搜索/功能标签/头像/设置，无侧栏）、
//!   专辑/艺人/流派/文件夹/歌单/曲目页、播放栏、歌词浮层、队列页与音频设置页。
//! - 边界：没有内核声卡驱动与文件系统接入，播放进度与会话状态在内存中推进，不发声、
//!   不落盘；封面为程序化绘制，不读取真实图片文件。

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![allow(missing_docs)]

use aui_core::Rect;

pub mod ui;
#[cfg(test)]
mod tests;

pub use ui::{
    desktop_lyrics_close_rect, desktop_lyrics_hit_close, mini_click, mini_hit_at, mini_hit_rect, paint,
    paint_desktop_lyrics, paint_mini_player, Hit, MiniHit, MusicDraw, MusicIcon, Palette, PlayerHit, TextAlign,
    DESKTOP_LYRICS_H, DESKTOP_LYRICS_W, MINI_PLAYER_H, MINI_PLAYER_W,
};

/// 曲目数。
pub const TRACK_COUNT: usize = 20;
/// 专辑数。
pub const ALBUM_COUNT: usize = 11;
/// 艺人数。
pub const ARTIST_COUNT: usize = 7;
/// 流派数。
pub const GENRE_COUNT: usize = 7;
/// 文件夹数。
pub const FOLDER_COUNT: usize = 4;
/// 歌单数。
pub const PLAYLIST_COUNT: usize = 6;
/// 首页推荐卡片数。
pub const MIX_COUNT: usize = 4;
/// 队列容量。
pub const QUEUE_CAP: usize = TRACK_COUNT;
/// 页面返回栈容量。
pub const HISTORY_CAP: usize = 12;
/// 搜索框容量（字节）。
pub const SEARCH_CAP: usize = 32;
/// 最近播放容量。
pub const RECENT_CAP: usize = 12;
/// 歌词行上限。
pub const LYRICS_CAP: usize = 10;
/// 歌词组数。
pub const LYRICS_SETS: usize = 4;
/// 音频解码质量档位数。
pub const QUALITY_COUNT: usize = 4;
/// 输出设备数。
pub const DAC_COUNT: usize = 4;

// ---------------------------------------------------------------------------
// 封面图案
// ---------------------------------------------------------------------------

/// 封面图案：同心环。
pub const PAT_RINGS: u8 = 0;
/// 封面图案：横条纹 + 圆。
pub const PAT_STRIPES: u8 = 1;
/// 封面图案：三角形 + 圆。
pub const PAT_TRIANGLES: u8 = 2;
/// 封面图案：点阵 + 斜线。
pub const PAT_DOTS: u8 = 3;
/// 封面图案：波浪线。
pub const PAT_WAVES: u8 = 4;

/// 专辑封面调色板与图案。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cover {
    pub bg: u32,
    pub bg2: u32,
    pub fg1: u32,
    pub fg2: u32,
    pub pattern: u8,
}

/// 专辑结构。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Album {
    pub id: u8,
    pub title: &'static str,
    pub artist: u8,
    pub year: u16,
    pub genre: u8,
    pub cover: Cover,
}

/// 曲目结构。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Track {
    pub id: u8,
    pub title: &'static str,
    pub artist: u8,
    pub album: u8,
    pub genre: u8,
    pub year: u16,
    pub dur_ms: u32,
    pub format: &'static str,
    pub bits: u16,
    pub sample_khz: u16,
    pub bitrate_kbps: u16,
    pub size_mb: u16,
    pub path: &'static str,
    pub track_no: u8,
    pub folder: u8,
    pub added_rank: u8,
    pub base_plays: u16,
    pub rating: u8,
    pub lyrics: u8,
}

/// 歌单结构。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Playlist {
    pub id: u8,
    pub name: &'static str,
    pub desc: &'static str,
    /// 0=普通歌单；1=最常播放；2=最近添加；3=高解析精选。
    pub smart: u8,
    pub tracks: [u8; 8],
    pub len: u8,
}

/// 歌词行。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LyricLine {
    pub ms: u32,
    pub text: &'static str,
}

/// 固定的曲目 id 列表（无堆）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IdList {
    ids: [u8; TRACK_COUNT],
    len: u8,
}

impl IdList {
    pub const fn new() -> Self {
        IdList {
            ids: [0; TRACK_COUNT],
            len: 0,
        }
    }

    pub fn as_slice(&self) -> &[u8] {
        &self.ids[..usize::from(self.len)]
    }

    pub fn len(&self) -> usize {
        usize::from(self.len)
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn contains(&self, id: u8) -> bool {
        let mut i = 0usize;
        while i < usize::from(self.len) {
            if self.ids[i] == id {
                return true;
            }
            i += 1;
        }
        false
    }

    /// 追加曲目 id（满则忽略）。
    pub fn push(&mut self, id: u8) {
        let n = usize::from(self.len);
        if n < TRACK_COUNT {
            self.ids[n] = id;
            self.len += 1;
        }
    }

    }

impl Default for IdList {
    fn default() -> Self {
        IdList::new()
    }
}

/// 专辑表。
pub static ALBUMS: [Album; ALBUM_COUNT] = [
    Album {
        id: 0,
        title: "Golden Hours",
        artist: 0,
        year: 2021,
        genre: 6,
        cover: Cover {
            bg: 0x00_1A_12_36,
            bg2: 0x00_33_20_6B,
            fg1: 0x00_8E_6D_F2,
            fg2: 0x00_D6_B8_FF,
            pattern: PAT_RINGS,
        },
    },
    Album {
        id: 1,
        title: "Amber Fires",
        artist: 2,
        year: 1988,
        genre: 1,
        cover: Cover {
            bg: 0x00_35_26_12,
            bg2: 0x00_5A_3E_18,
            fg1: 0x00_D9_9B_2B,
            fg2: 0x00_E8_D8_B0,
            pattern: PAT_TRIANGLES,
        },
    },
    Album {
        id: 2,
        title: "Static Rivers",
        artist: 1,
        year: 2019,
        genre: 2,
        cover: Cover {
            bg: 0x00_10_28_1D,
            bg2: 0x00_1E_45_31,
            fg1: 0x00_62_D4_8A,
            fg2: 0x00_B9_F5_CF,
            pattern: PAT_STRIPES,
        },
    },
    Album {
        id: 3,
        title: "The Mirrors of Slow",
        artist: 3,
        year: 2017,
        genre: 3,
        cover: Cover {
            bg: 0x00_2A_15_28,
            bg2: 0x00_49_20_3F,
            fg1: 0x00_B0_4C_9A,
            fg2: 0x00_E7_A6_D8,
            pattern: PAT_DOTS,
        },
    },
    Album {
        id: 4,
        title: "Blue Bridges",
        artist: 1,
        year: 2015,
        genre: 1,
        cover: Cover {
            bg: 0x00_0E_1A_32,
            bg2: 0x00_16_31_5E,
            fg1: 0x00_5C_9B_FF,
            fg2: 0x00_B6_D8_FF,
            pattern: PAT_WAVES,
        },
    },
    Album {
        id: 5,
        title: "Amber Roads",
        artist: 4,
        year: 2015,
        genre: 4,
        cover: Cover {
            bg: 0x00_3A_2E_0E,
            bg2: 0x00_6E_53_17,
            fg1: 0x00_B5_8B_22,
            fg2: 0x00_D9_EA_D8,
            pattern: PAT_STRIPES,
        },
    },
    Album {
        id: 6,
        title: "Running Underwater",
        artist: 5,
        year: 2012,
        genre: 5,
        cover: Cover {
            bg: 0x00_0D_1E_33,
            bg2: 0x00_17_35_5A,
            fg1: 0x00_4B_7B_FF,
            fg2: 0x00_9C_C4_FF,
            pattern: PAT_RINGS,
        },
    },
    Album {
        id: 7,
        title: "Calling on Glass",
        artist: 5,
        year: 2022,
        genre: 5,
        cover: Cover {
            bg: 0x00_3A_23_0E,
            bg2: 0x00_73_43_1B,
            fg1: 0x00_B3_6E_20,
            fg2: 0x00_F3_E2_C0,
            pattern: PAT_STRIPES,
        },
    },
    Album {
        id: 8,
        title: "Open Windows",
        artist: 5,
        year: 2018,
        genre: 5,
        cover: Cover {
            bg: 0x00_21_12_2E,
            bg2: 0x00_3B_21_4F,
            fg1: 0x00_9A_56_C8,
            fg2: 0x00_E0_8C_D5,
            pattern: PAT_TRIANGLES,
        },
    },
    Album {
        id: 9,
        title: "Night Drive",
        artist: 0,
        year: 2024,
        genre: 0,
        cover: Cover {
            bg: 0x00_0D_1B_1C,
            bg2: 0x00_10_33_3B,
            fg1: 0x00_2B_D4_C4,
            fg2: 0x00_9A_F5_E8,
            pattern: PAT_WAVES,
        },
    },
    Album {
        id: 10,
        title: "Falling in Blue",
        artist: 6,
        year: 2020,
        genre: 3,
        cover: Cover {
            bg: 0x00_16_20_2E,
            bg2: 0x00_2B_40_5C,
            fg1: 0x00_6E_A8_D8,
            fg2: 0x00_C9_E6_F5,
            pattern: PAT_DOTS,
        },
    },
];

/// 艺人表。
pub static ARTISTS: [&str; ARTIST_COUNT] = [
    "The Velvet Harbor",
    "Paper Echoes",
    "Winter Foxes",
    "Lena Brisset",
    "The Pale Owls",
    "Winter Tides",
    "Ezra Lindgaard",
];

/// 流派表。
pub static GENRES: [&str; GENRE_COUNT] = [
    "Electronic",
    "Ambient",
    "Indie",
    "Dream Pop",
    "Folk",
    "Alternative Rock",
    "Synthwave",
];

/// 文件夹名称表。
pub static FOLDER_NAMES: [&str; FOLDER_COUNT] = [
    "The Velvet Harbor",
    "Paper Echoes",
    "Winter Tides",
    "Various Artists",
];

/// 文件夹路径表。
pub static FOLDER_PATHS: [&str; FOLDER_COUNT] = [
    "D:\\Music\\The Velvet Harbor",
    "D:\\Music\\Paper Echoes",
    "D:\\Music\\Winter Tides",
    "D:\\Music\\Various Artists",
];

/// 歌单表。
pub static PLAYLISTS: [Playlist; PLAYLIST_COUNT] = [
    Playlist {
        id: 0,
        name: "夜间驾驶",
        desc: "合成器与夜路，音量刚好。",
        smart: 0,
        tracks: [0, 17, 11, 2, 0, 0, 0, 0],
        len: 4,
    },
    Playlist {
        id: 1,
        name: "专注写码",
        desc: "无人声，适合长时间专注。",
        smart: 0,
        tracks: [2, 4, 9, 16, 0, 0, 0, 0],
        len: 4,
    },
    Playlist {
        id: 2,
        name: "周末清晨",
        desc: "慢一点，从一张专辑开始。",
        smart: 0,
        tracks: [6, 7, 10, 13, 15, 0, 0, 0],
        len: 5,
    },
    Playlist {
        id: 3,
        name: "最常播放",
        desc: "按播放次数自动生成。",
        smart: 1,
        tracks: [0; 8],
        len: 0,
    },
    Playlist {
        id: 4,
        name: "最近添加",
        desc: "最近入库的曲目自动进入。",
        smart: 2,
        tracks: [0; 8],
        len: 0,
    },
    Playlist {
        id: 5,
        name: "高解析精选",
        desc: "24-bit / Hi-Res 曲目。",
        smart: 3,
        tracks: [0; 8],
        len: 0,
    },
];

/// 首页推荐卡片名称。
pub static MIX_NAMES: [&str; MIX_COUNT] = ["夜晚氛围", "高解析精选", "最近添加", "我的收藏"];
/// 首页推荐卡片副标题。
pub static MIX_SUBS: [&str; MIX_COUNT] = [
    "Synthwave · Electronic",
    "24-bit 母带音质",
    "本周新入库",
    "你喜欢的曲目",
];

/// 输出设备名称。
pub static DAC_NAMES: [&str; DAC_COUNT] = ["Monitor", "USB DAC", "USB Headset", "Digital Output"];
/// 输出设备说明。
pub static DAC_SUBS: [&str; DAC_COUNT] = ["HDMI Audio", "Speakers · USB", "Headset · USB", "S/PDIF"];
/// 输出设备最高规格。
pub static DAC_SPECS: [&str; DAC_COUNT] = ["48 kHz · 24 bit", "384 kHz · 32 bit", "48 kHz · 32 bit", "192 kHz · 24 bit"];
/// 解码质量档位。
pub static QUALITY_NAMES: [&str; QUALITY_COUNT] = ["自动", "最高", "均衡", "兼容"];

#[allow(clippy::too_many_arguments)]
const fn tr(
    id: u8,
    title: &'static str,
    artist: u8,
    album: u8,
    genre: u8,
    year: u16,
    dur_ms: u32,
    format: &'static str,
    bits: u16,
    sample_khz: u16,
    bitrate_kbps: u16,
    size_mb: u16,
    path: &'static str,
    track_no: u8,
    folder: u8,
    added_rank: u8,
    base_plays: u16,
    rating: u8,
    lyrics: u8,
) -> Track {
    Track {
        id,
        title,
        artist,
        album,
        genre,
        year,
        dur_ms,
        format,
        bits,
        sample_khz,
        bitrate_kbps,
        size_mb,
        path,
        track_no,
        folder,
        added_rank,
        base_plays,
        rating,
        lyrics,
    }
}

/// 曲目表（20 首演示曲目，元数据与会话内状态分离）。
pub static TRACKS: [Track; TRACK_COUNT] = [
    tr(
        0,
        "Northern Lights",
        0,
        0,
        6,
        2021,
        279_000,
        "FLAC",
        24,
        96,
        3100,
        107,
        "D:\\Music\\The Velvet Harbor\\Golden Hours\\01 Northern Lights.flac",
        1,
        0,
        1,
        18,
        5,
        2,
    ),
    tr(
        1,
        "Silver Echoes",
        0,
        0,
        6,
        2021,
        264_000,
        "FLAC",
        24,
        96,
        2900,
        99,
        "D:\\Music\\The Velvet Harbor\\Golden Hours\\02 Silver Echoes.flac",
        2,
        0,
        1,
        11,
        4,
        1,
    ),
    tr(
        2,
        "Drifting Again",
        1,
        2,
        2,
        2019,
        265_000,
        "FLAC",
        16,
        44,
        950,
        31,
        "D:\\Music\\Paper Echoes\\Static Rivers\\01 Drifting Again.flac",
        1,
        1,
        4,
        9,
        4,
        0,
    ),
    tr(
        3,
        "Falling in Blue",
        6,
        10,
        3,
        2020,
        412_000,
        "FLAC",
        24,
        48,
        1700,
        84,
        "D:\\Music\\Various Artists\\Falling in Blue\\01 Falling in Blue.flac",
        1,
        3,
        2,
        16,
        5,
        3,
    ),
    tr(
        4,
        "Harbor Letters",
        1,
        2,
        2,
        2019,
        282_000,
        "FLAC",
        16,
        44,
        920,
        33,
        "D:\\Music\\Paper Echoes\\Static Rivers\\02 Harbor Letters.flac",
        2,
        1,
        5,
        7,
        4,
        4,
    ),
    tr(
        5,
        "Static Rivers",
        1,
        2,
        2,
        2019,
        238_000,
        "MP3",
        16,
        44,
        320,
        9,
        "D:\\Music\\Paper Echoes\\Static Rivers\\03 Static Rivers.mp3",
        3,
        1,
        5,
        6,
        3,
        0,
    ),
    tr(
        6,
        "Amber Fires",
        2,
        1,
        1,
        1988,
        252_000,
        "FLAC",
        16,
        44,
        900,
        28,
        "D:\\Music\\Various Artists\\Amber Fires\\01 Amber Fires.flac",
        1,
        3,
        8,
        12,
        4,
        0,
    ),
    tr(
        7,
        "Amber Roads",
        4,
        5,
        4,
        2015,
        227_000,
        "ALAC",
        16,
        48,
        1000,
        27,
        "D:\\Music\\Various Artists\\Amber Roads\\01 Amber Roads.m4a",
        1,
        3,
        6,
        10,
        4,
        0,
    ),
    tr(
        8,
        "Amber Rooms",
        4,
        5,
        4,
        2015,
        201_000,
        "ALAC",
        16,
        48,
        980,
        24,
        "D:\\Music\\Various Artists\\Amber Roads\\02 Amber Rooms.m4a",
        2,
        3,
        6,
        4,
        3,
        0,
    ),
    tr(
        9,
        "Blue Bridges",
        1,
        4,
        1,
        2015,
        296_000,
        "WAV",
        24,
        96,
        4600,
        162,
        "D:\\Music\\Paper Echoes\\Blue Bridges\\01 Blue Bridges.wav",
        1,
        1,
        9,
        13,
        5,
        0,
    ),
    tr(
        10,
        "Blue Gardens",
        1,
        4,
        1,
        2015,
        312_000,
        "WAV",
        24,
        96,
        4600,
        171,
        "D:\\Music\\Paper Echoes\\Blue Bridges\\02 Blue Gardens.wav",
        2,
        1,
        9,
        5,
        4,
        0,
    ),
    tr(
        11,
        "Running Underwater",
        5,
        6,
        5,
        2012,
        288_000,
        "FLAC",
        16,
        44,
        1050,
        36,
        "D:\\Music\\Winter Tides\\Running Underwater\\01 Running Underwater.flac",
        1,
        2,
        12,
        14,
        4,
        0,
    ),
    tr(
        12,
        "Calling on Glass",
        5,
        7,
        5,
        2022,
        238_000,
        "FLAC",
        24,
        96,
        3150,
        90,
        "D:\\Music\\Winter Tides\\Calling on Glass\\01 Calling on Glass.flac",
        1,
        2,
        3,
        15,
        5,
        0,
    ),
    tr(
        13,
        "Open Windows",
        5,
        8,
        5,
        2018,
        242_000,
        "FLAC",
        24,
        48,
        1800,
        52,
        "D:\\Music\\Winter Tides\\Open Windows\\01 Open Windows.flac",
        1,
        2,
        7,
        8,
        4,
        0,
    ),
    tr(
        14,
        "The Echoes of Burning",
        5,
        8,
        5,
        2018,
        260_000,
        "FLAC",
        24,
        48,
        1750,
        55,
        "D:\\Music\\Winter Tides\\Open Windows\\02 The Echoes of Burning.flac",
        2,
        2,
        7,
        4,
        3,
        0,
    ),
    tr(
        15,
        "Velvet Dawn",
        0,
        0,
        6,
        2021,
        216_000,
        "FLAC",
        24,
        96,
        3000,
        81,
        "D:\\Music\\The Velvet Harbor\\Golden Hours\\03 Velvet Dawn.flac",
        3,
        0,
        1,
        9,
        4,
        2,
    ),
    tr(
        16,
        "Paper Moons",
        3,
        3,
        3,
        2017,
        248_000,
        "FLAC",
        16,
        44,
        980,
        29,
        "D:\\Music\\Various Artists\\The Mirrors of Slow\\01 Paper Moons.flac",
        1,
        3,
        10,
        6,
        4,
        0,
    ),
    tr(
        17,
        "Night Drive",
        0,
        9,
        0,
        2024,
        232_000,
        "FLAC",
        24,
        192,
        5800,
        62,
        "D:\\Music\\The Velvet Harbor\\Night Drive\\01 Night Drive.flac",
        1,
        0,
        0,
        21,
        5,
        3,
    ),
    tr(
        18,
        "Amber Skies",
        4,
        5,
        4,
        2015,
        255_000,
        "ALAC",
        16,
        48,
        990,
        30,
        "D:\\Music\\Various Artists\\Amber Roads\\03 Amber Skies.m4a",
        3,
        3,
        6,
        3,
        3,
        0,
    ),
    tr(
        19,
        "Blue Hours",
        1,
        4,
        1,
        2015,
        268_000,
        "WAV",
        24,
        96,
        4600,
        147,
        "D:\\Music\\Paper Echoes\\Blue Bridges\\03 Blue Hours.wav",
        3,
        1,
        9,
        7,
        4,
        0,
    ),
];

/// 歌词组（0=Silver Echoes，1=Northern Lights / Velvet Dawn，2=Falling in Blue / Night Drive，3=Harbor Letters）。
pub static LYRICS: [&[LyricLine]; LYRICS_SETS] = [
    &[
        LyricLine { ms: 0, text: "Silver echoes in the hallway" },
        LyricLine { ms: 28_000, text: "Every footstep knows your name" },
        LyricLine { ms: 66_000, text: "Static rivers run beneath us" },
        LyricLine { ms: 112_000, text: "Hold the quiet, hold the flame" },
        LyricLine { ms: 160_000, text: "If the morning finds us sleeping" },
        LyricLine { ms: 206_000, text: "Let the silver echoes stay" },
    ],
    &[
        LyricLine { ms: 0, text: "霓虹沉入海面" },
        LyricLine { ms: 18_000, text: "夜风穿过城市的天线" },
        LyricLine { ms: 42_000, text: "北方的光 在云层里回旋" },
        LyricLine { ms: 78_000, text: "把此刻 留在这条街" },
        LyricLine { ms: 120_000, text: "灯火像潮汐 慢慢退远" },
        LyricLine { ms: 162_000, text: "我们沿着星光 驶向午夜" },
        LyricLine { ms: 208_000, text: "Northern lights, don't fade away" },
        LyricLine { ms: 250_000, text: "让这首歌 把黑夜点亮" },
    ],
    &[
        LyricLine { ms: 0, text: "Blue hour on the empty road" },
        LyricLine { ms: 32_000, text: "Your shadow learns to let go" },
        LyricLine { ms: 76_000, text: "Every wave remembers the shore" },
        LyricLine { ms: 132_000, text: "Falling in blue, once more" },
        LyricLine { ms: 210_000, text: "Hold on to the quiet sound" },
        LyricLine { ms: 300_000, text: "Till the morning comes around" },
    ],
    &[
        LyricLine { ms: 0, text: "Harbor letters on the table" },
        LyricLine { ms: 30_000, text: "Salt and ink across the page" },
        LyricLine { ms: 74_000, text: "Every line a little lighter" },
        LyricLine { ms: 128_000, text: "Every word a quieter age" },
        LyricLine { ms: 190_000, text: "Send it out across the water" },
        LyricLine { ms: 242_000, text: "Let the harbor keep the change" },
    ],

];

/// 页面。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Home,
    Tracks,
    Albums,
    AlbumDetail(u8),
    Artists,
    ArtistDetail(u8),
    Genres,
    GenreDetail(u8),
    Folders,
    FolderDetail(u8),
    Playlists,
    PlaylistDetail(u8),
    Liked,
    Recent,
    Queue,
    Search,
    Settings,
}

/// 侧栏导航目标。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Nav {
    Home,
    Tracks,
    Albums,
    Artists,
    Genres,
    Folders,
    Library,
    Liked,
    Recent,
    Playlist(u8),
    PinnedAlbum(u8),
    Profile,
    Settings,
}

/// 循环模式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepeatMode {
    Off,
    All,
    One,
}

impl RepeatMode {
    pub fn next(self) -> RepeatMode {
        match self {
            RepeatMode::Off => RepeatMode::All,
            RepeatMode::All => RepeatMode::One,
            RepeatMode::One => RepeatMode::Off,
        }
    }
}

/// 音乐播放器状态机。
#[derive(Clone)]
pub struct Music {
    page: Page,
    history: [Page; HISTORY_CAP],
    hist_len: u8,
    scroll: u16,
    search_focus: bool,
    search: [u8; SEARCH_CAP],
    search_len: u8,
    queue: [u8; QUEUE_CAP],
    q_len: u8,
    q_pos: u8,
    current: Option<u8>,
    playing: bool,
    pos_ms: u32,
    volume: u8,
    shuffle: bool,
    repeat: RepeatMode,
    liked: [bool; TRACK_COUNT],
    plays: [u16; TRACK_COUNT],
    recent: [u8; RECENT_CAP],
    recent_len: u8,
    lyrics_open: bool,
    desktop_lyrics: bool,
    hires_only: bool,
    dac_device: u8,
    exclusive: bool,
    dsd_dop: bool,
    quality: u8,
    dac_test: u8,
    rng: u32,
}

impl Music {
    /// 新建会话内音乐播放器：默认停在 Golden Hours 的 Northern Lights（暂停于 1:36），
    /// 队列为整张专辑，方便直接点击继续播放。
    pub fn new() -> Self {
        let mut liked = [false; TRACK_COUNT];
        liked[0] = true;
        liked[3] = true;
        liked[4] = true;
        liked[12] = true;
        liked[17] = true;
        let mut plays = [0u16; TRACK_COUNT];
        let mut i = 0usize;
        while i < TRACK_COUNT {
            plays[i] = TRACKS[i].base_plays;
            i += 1;
        }
        let mut recent = [0u8; RECENT_CAP];
        recent[0] = 0;
        recent[1] = 3;
        recent[2] = 17;
        recent[3] = 4;
        recent[4] = 11;
        // 默认队列：Golden Hours 专辑曲目（0,1,15），当前第 1 首。
        let mut queue = [0u8; QUEUE_CAP];
        queue[0] = 0;
        queue[1] = 1;
        queue[2] = 15;
        Music {
            page: Page::Home,
            history: [Page::Home; HISTORY_CAP],
            hist_len: 0,
            scroll: 0,
            search_focus: false,
            search: [0; SEARCH_CAP],
            search_len: 0,
            queue,
            q_len: 3,
            q_pos: 0,
            current: Some(0),
            playing: false,
            pos_ms: 96_000,
            volume: 72,
            shuffle: false,
            repeat: RepeatMode::Off,
            liked,
            plays,
            recent,
            recent_len: 5,
            lyrics_open: false,
            desktop_lyrics: false,
            hires_only: false,
            dac_device: 1,
            exclusive: true,
            dsd_dop: true,
            quality: 0,
            dac_test: 0,
            rng: 0x1234_5678,
        }
    }

    // ---- 只读访问器 ----

    pub fn page(&self) -> Page {
        self.page
    }

    pub fn scroll(&self) -> u16 {
        self.scroll
    }

    pub fn search_text(&self) -> &str {
        core::str::from_utf8(&self.search[..usize::from(self.search_len)]).unwrap_or("")
    }

    pub fn search_focused(&self) -> bool {
        self.search_focus
    }

    pub fn back_enabled(&self) -> bool {
        self.hist_len > 0
    }

    pub fn queue(&self) -> &[u8] {
        &self.queue[..usize::from(self.q_len)]
    }

    pub fn queue_pos(&self) -> usize {
        usize::from(self.q_pos).min(usize::from(self.q_len))
    }

    pub fn current(&self) -> Option<u8> {
        self.current
    }

    pub fn is_playing(&self) -> bool {
        self.playing
    }

    pub fn pos_ms(&self) -> u32 {
        self.pos_ms
    }

    pub fn duration_ms(&self) -> u32 {
        match self.current {
            Some(id) => track(id).dur_ms,
            None => 0,
        }
    }

    pub fn volume(&self) -> u8 {
        self.volume
    }

    pub fn shuffle(&self) -> bool {
        self.shuffle
    }

    pub fn repeat(&self) -> RepeatMode {
        self.repeat
    }

    pub fn lyrics_open(&self) -> bool {
        self.lyrics_open
    }

    /// 桌面歌词悬浮条是否开启（最小化/窗口打开时都可显示）。
    pub fn desktop_lyrics(&self) -> bool {
        self.desktop_lyrics
    }

    pub fn hires_only(&self) -> bool {
        self.hires_only
    }

    pub fn dac_device(&self) -> u8 {
        self.dac_device
    }

    pub fn exclusive(&self) -> bool {
        self.exclusive
    }

    pub fn dsd_dop(&self) -> bool {
        self.dsd_dop
    }

    pub fn quality(&self) -> u8 {
        self.quality
    }

    pub fn dac_test(&self) -> u8 {
        self.dac_test
    }

    pub fn is_liked(&self, id: u8) -> bool {
        self.liked.get(usize::from(id)).copied().unwrap_or(false)
    }

    pub fn plays(&self, id: u8) -> u16 {
        self.plays.get(usize::from(id)).copied().unwrap_or(0)
    }

    pub fn recent(&self) -> &[u8] {
        &self.recent[..usize::from(self.recent_len)]
    }

    // ---- 静态曲库查询 ----

    pub fn track(id: u8) -> &'static Track {
        &TRACKS[usize::from(id).min(TRACK_COUNT - 1)]
    }

    pub fn album(id: u8) -> &'static Album {
        &ALBUMS[usize::from(id).min(ALBUM_COUNT - 1)]
    }

    pub fn artist_name(id: u8) -> &'static str {
        ARTISTS.get(usize::from(id)).copied().unwrap_or("未知艺人")
    }

    pub fn genre_name(id: u8) -> &'static str {
        GENRES.get(usize::from(id)).copied().unwrap_or("未知流派")
    }

    pub fn playlist(id: u8) -> &'static Playlist {
        &PLAYLISTS[usize::from(id).min(PLAYLIST_COUNT - 1)]
    }

    pub fn album_tracks(album: u8) -> IdList {
        let mut out = IdList::new();
        let mut i = 0usize;
        while i < TRACK_COUNT {
            if TRACKS[i].album == album {
                out.push(TRACKS[i].id);
            }
            i += 1;
        }
        out
    }

    pub fn artist_albums(artist: u8) -> IdList {
        let mut out = IdList::new();
        let mut i = 0usize;
        while i < ALBUM_COUNT {
            if ALBUMS[i].artist == artist {
                out.push(ALBUMS[i].id);
            }
            i += 1;
        }
        out
    }

    pub fn artist_tracks(artist: u8) -> IdList {
        let mut out = IdList::new();
        let mut i = 0usize;
        while i < TRACK_COUNT {
            if TRACKS[i].artist == artist {
                out.push(TRACKS[i].id);
            }
            i += 1;
        }
        out
    }

    pub fn genre_tracks(genre: u8) -> IdList {
        let mut out = IdList::new();
        let mut i = 0usize;
        while i < TRACK_COUNT {
            if TRACKS[i].genre == genre {
                out.push(TRACKS[i].id);
            }
            i += 1;
        }
        out
    }

    pub fn genre_albums(genre: u8) -> IdList {
        let mut out = IdList::new();
        let mut i = 0usize;
        while i < ALBUM_COUNT {
            if ALBUMS[i].genre == genre {
                out.push(ALBUMS[i].id);
            }
            i += 1;
        }
        out
    }

    pub fn folder_tracks(folder: u8) -> IdList {
        let mut out = IdList::new();
        let mut i = 0usize;
        while i < TRACK_COUNT {
            if TRACKS[i].folder == folder {
                out.push(TRACKS[i].id);
            }
            i += 1;
        }
        out
    }

    pub fn album_count_for_artist(artist: u8) -> usize {
        let mut n = 0usize;
        let mut i = 0usize;
        while i < ALBUM_COUNT {
            if ALBUMS[i].artist == artist {
                n += 1;
            }
            i += 1;
        }
        n
    }

    pub fn album_count_for_genre(genre: u8) -> usize {
        let mut n = 0usize;
        let mut i = 0usize;
        while i < ALBUM_COUNT {
            if ALBUMS[i].genre == genre {
                n += 1;
            }
            i += 1;
        }
        n
    }

    pub fn hires_album_ids() -> IdList {
        let mut out = IdList::new();
        let mut i = 0usize;
        while i < ALBUM_COUNT {
            let tracks = Music::album_tracks(ALBUMS[i].id);
            let mut hot = false;
            let mut k = 0usize;
            while k < tracks.len() {
                if track(tracks.as_slice()[k]).bits >= 24 {
                    hot = true;
                }
                k += 1;
            }
            if hot {
                out.push(ALBUMS[i].id);
            }
            i += 1;
        }
        out
    }

    /// 普通歌单与智能歌单展开后的曲目 id。
    pub fn playlist_tracks(&self, id: u8) -> IdList {
        let p = Music::playlist(id);
        if p.smart == 0 {
            let mut out = IdList::new();
            let mut i = 0usize;
            while i < usize::from(p.len) {
                out.push(p.tracks[i]);
                i += 1;
            }
            return out;
        }
        match p.smart {
            1 => self.most_played(),
            2 => self.recently_added(),
            _ => Self::hires_tracks(),
        }
    }

    fn most_played(&self) -> IdList {
        let mut ids = [0u8; TRACK_COUNT];
        let mut i = 0usize;
        while i < TRACK_COUNT {
            ids[i] = i as u8;
            i += 1;
        }
        // 稳定插入排序：播放次数降序，其次 rating 降序，其次 id 升序。
        let mut a = 1usize;
        while a < TRACK_COUNT {
            let key = ids[a];
            let mut b = a;
            while b > 0 && self.plays_more(key, ids[b - 1]) {
                ids[b] = ids[b - 1];
                b -= 1;
            }
            ids[b] = key;
            a += 1;
        }
        let mut out = IdList::new();
        let mut k = 0usize;
        while k < 8 {
            out.push(ids[k]);
            k += 1;
        }
        out
    }

    fn plays_more(&self, a: u8, b: u8) -> bool {
        let pa = self.plays(a);
        let pb = self.plays(b);
        if pa != pb {
            return pa > pb;
        }
        let ra = track(a).rating;
        let rb = track(b).rating;
        if ra != rb {
            return ra > rb;
        }
        a < b
    }

    fn recently_added(&self) -> IdList {
        let mut ids = [0u8; TRACK_COUNT];
        let mut i = 0usize;
        while i < TRACK_COUNT {
            ids[i] = i as u8;
            i += 1;
        }
        let mut a = 1usize;
        while a < TRACK_COUNT {
            let key = ids[a];
            let mut b = a;
            while b > 0 && TRACKS[usize::from(key)].added_rank < TRACKS[usize::from(ids[b - 1])].added_rank {
                ids[b] = ids[b - 1];
                b -= 1;
            }
            ids[b] = key;
            a += 1;
        }
        let mut out = IdList::new();
        let mut k = 0usize;
        while k < 8 {
            out.push(ids[k]);
            k += 1;
        }
        out
    }

    fn hires_tracks() -> IdList {
        let mut out = IdList::new();
        let mut i = 0usize;
        while i < TRACK_COUNT {
            if TRACKS[i].bits >= 24 {
                out.push(TRACKS[i].id);
            }
            i += 1;
        }
        out
    }

    fn liked_tracks(&self) -> IdList {
        let mut out = IdList::new();
        let mut i = 0usize;
        while i < TRACK_COUNT {
            if self.liked[i] {
                out.push(TRACKS[i].id);
            }
            i += 1;
        }
        out
    }

    fn recent_tracks(&self) -> IdList {
        let mut out = IdList::new();
        let mut i = 0usize;
        while i < usize::from(self.recent_len) {
            out.push(self.recent[i]);
            i += 1;
        }
        out
    }

    /// 首页推荐卡片曲目。
    pub fn mix_tracks(&self, mix: usize) -> IdList {
        match mix {
            0 => {
                let mut out = IdList::new();
                let mut i = 0usize;
                while i < TRACK_COUNT {
                    let g = TRACKS[i].genre;
                    if g == 0 || g == 6 {
                        out.push(TRACKS[i].id);
                    }
                    i += 1;
                }
                out
            }
            1 => Self::hires_tracks(),
            2 => {
                let mut out = IdList::new();
                let mut i = 0usize;
                while i < TRACK_COUNT {
                    if TRACKS[i].added_rank <= 2 {
                        out.push(TRACKS[i].id);
                    }
                    i += 1;
                }
                out
            }
            _ => self.liked_tracks(),
        }
    }

    pub fn search_tracks(&self) -> IdList {
        let q = self.search_text();
        let mut out = IdList::new();
        if q.is_empty() {
            return out;
        }
        let mut i = 0usize;
        while i < TRACK_COUNT {
            let t = &TRACKS[i];
            if contains_ci(t.title, q)
                || contains_ci(Music::artist_name(t.artist), q)
                || contains_ci(Music::album(t.album).title, q)
                || contains_ci(Music::genre_name(t.genre), q)
            {
                out.push(t.id);
            }
            i += 1;
        }
        out
    }

    pub fn search_albums(&self) -> IdList {
        let q = self.search_text();
        let mut out = IdList::new();
        if q.is_empty() {
            return out;
        }
        let mut i = 0usize;
        while i < ALBUM_COUNT {
            let a = &ALBUMS[i];
            if contains_ci(a.title, q) || contains_ci(Music::artist_name(a.artist), q) {
                out.push(a.id);
            }
            i += 1;
        }
        out
    }

    pub fn search_artists(&self) -> IdList {
        let q = self.search_text();
        let mut out = IdList::new();
        if q.is_empty() {
            return out;
        }
        let mut i = 0usize;
        while i < ARTIST_COUNT {
            if contains_ci(ARTISTS[i], q) {
                out.push(i as u8);
            }
            i += 1;
        }
        out
    }

    /// 当前页面（上下文）的曲目列表；用于列表绘制、命中与“全部播放/点击曲目”队列。
    pub fn page_tracks(&self, page: Page) -> IdList {
        match page {
            Page::Tracks => {
                let mut out = IdList::new();
                let mut i = 0usize;
                while i < TRACK_COUNT {
                    out.push(i as u8);
                    i += 1;
                }
                out
            }
            Page::AlbumDetail(a) => Self::album_tracks(a),
            Page::ArtistDetail(a) => Self::artist_tracks(a),
            Page::GenreDetail(g) => Self::genre_tracks(g),
            Page::FolderDetail(f) => Self::folder_tracks(f),
            Page::PlaylistDetail(p) => self.playlist_tracks(p),
            Page::Liked => self.liked_tracks(),
            Page::Recent => self.recent_tracks(),
            Page::Queue => {
                let mut out = IdList::new();
                let q = self.queue();
                let mut i = 0usize;
                while i < q.len() {
                    out.push(q[i]);
                    i += 1;
                }
                out
            }
            Page::Search => self.search_tracks(),
            _ => IdList::new(),
        }
    }

    /// 当前页面标题（用于绘制与测试）。
    pub fn page_title(&self) -> &'static str {
        match self.page {
            Page::Home => "首页",
            Page::Tracks => "全部曲目",
            Page::Albums => "专辑",
            Page::AlbumDetail(_) => "专辑详情",
            Page::Artists => "艺人",
            Page::ArtistDetail(_) => "艺人详情",
            Page::Genres => "流派",
            Page::GenreDetail(_) => "流派详情",
            Page::Folders => "文件夹",
            Page::FolderDetail(_) => "文件夹详情",
            Page::Playlists => "歌单",
            Page::PlaylistDetail(_) => "歌单详情",
            Page::Liked => "我的收藏",
            Page::Recent => "最近播放",
            Page::Queue => "播放队列",
            Page::Search => "搜索",
            Page::Settings => "音频设置",
        }
    }

    /// 当前曲目的下一首候选（最多 4 首，按队列顺序；队列末尾按循环模式补足）。
    pub fn up_next(&self, limit: usize) -> IdList {
        let mut out = IdList::new();
        if self.q_len == 0 || limit == 0 {
            return out;
        }
        let n = usize::from(self.q_len);
        let mut k = 1usize;
        while k <= n && out.len() < limit {
            let idx = (usize::from(self.q_pos) + k) % n;
            let id = self.queue[idx];
            if k < n || self.repeat == RepeatMode::All {
                if Some(id) != self.current {
                    out.push(id);
                }
            }
            k += 1;
        }
        out
    }

    /// 当前曲目的歌词组编号（0 = 无歌词，1..=3 对应 [`LYRICS`] 下标 +1）。
    pub fn current_lyrics(&self) -> Option<&'static [LyricLine]> {
        let id = self.current?;
        let set = Music::track(id).lyrics;
        if set == 0 {
            None
        } else {
            LYRICS.get(usize::from(set - 1)).copied()
        }
    }

    /// 歌词当前高亮行：最后一个 `ms <= pos_ms` 的行；尚未到第一行返回 0。
    pub fn lyrics_index(&self) -> usize {
        let Some(lines) = self.current_lyrics() else {
            return 0;
        };
        let mut idx = 0usize;
        let mut i = 0usize;
        while i < lines.len() {
            if lines[i].ms <= self.pos_ms {
                idx = i;
            }
            i += 1;
        }
        idx
    }

    // ---- 播放控制 ----

    /// 播放/暂停；没有当前曲目时从全部曲目第一首开始。
    pub fn toggle_play(&mut self) -> bool {
        if self.current.is_none() {
            let all = self.page_tracks(Page::Tracks);
            return self.play_list(all.as_slice(), all.as_slice().first().copied().unwrap_or(0));
        }
        if !self.playing && self.pos_ms >= self.duration_ms() {
            self.pos_ms = 0;
        }
        self.playing = !self.playing;
        true
    }

    /// 按当前页面上下文播放指定曲目：队列设为当前页面的曲目列表，若曲目不在列表里则回退全部曲目。
    pub fn play_track(&mut self, id: u8) -> bool {
        let mut list = self.page_tracks(self.page);
        if !list.contains(id) {
            list = self.page_tracks(Page::Tracks);
        }
        if !list.contains(id) {
            return false;
        }
        self.play_list(list.as_slice(), id)
    }

    /// 用给定曲目列表重建队列并从 `start` 开始播放。
    pub fn play_list(&mut self, list: &[u8], start: u8) -> bool {
        if list.is_empty() {
            return false;
        }
        let mut q_len = 0usize;
        let mut start_pos = 0usize;
        let mut i = 0usize;
        while i < list.len() && q_len < QUEUE_CAP {
            let id = list[i];
            if usize::from(id) < TRACK_COUNT {
                if id == start && q_len > 0 {
                    start_pos = q_len;
                }
                self.queue[q_len] = id;
                q_len += 1;
            }
            i += 1;
        }
        if q_len == 0 {
            return false;
        }
        // 如果 start 不在列表里，回到第一首。
        if !list.contains(&start) {
            start_pos = 0;
        }
        self.q_len = q_len as u8;
        self.q_pos = start_pos as u8;
        let id = self.queue[start_pos];
        self.start_track(id);
        true
    }

    /// 播放当前页面列表的第一首（按钮「全部播放」）。
    pub fn play_all(&mut self) -> bool {
        let list = self.page_tracks(self.page);
        let first = list.as_slice().first().copied().unwrap_or(0);
        if list.is_empty() {
            return false;
        }
        self.play_list(list.as_slice(), first)
    }

    /// 随机播放当前页面列表：开启随机并随机选一首起步。
    pub fn shuffle_play(&mut self) -> bool {
        let list = self.page_tracks(self.page);
        if list.is_empty() {
            return false;
        }
        self.shuffle = true;
        let n = list.len() as u32;
        let pick = (self.next_rand() % n) as usize;
        let id = list.as_slice()[pick];
        self.play_list(list.as_slice(), id)
    }

    fn start_track(&mut self, id: u8) {
        if usize::from(id) >= TRACK_COUNT {
            return;
        }
        self.current = Some(id);
        self.pos_ms = 0;
        self.playing = true;
        let slot = &mut self.plays[usize::from(id)];
        *slot = slot.saturating_add(1);
        self.push_recent(id);
        self.dac_test = 0;
    }

    fn push_recent(&mut self, id: u8) {
        let cur = usize::from(self.recent_len);
        let mut kept = [0u8; RECENT_CAP];
        let mut n = 1usize;
        kept[0] = id;
        let mut i = 0usize;
        while i < cur && n < RECENT_CAP {
            if self.recent[i] != id {
                kept[n] = self.recent[i];
                n += 1;
            }
            i += 1;
        }
        self.recent = kept;
        self.recent_len = n as u8;
    }

    fn next_rand(&mut self) -> u32 {
        self.rng = self.rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        self.rng
    }

    /// 下一首：随机时从队列随机挑一首（不与当前重复），否则顺序前进；
    /// 末尾按循环模式回绕，关闭循环时停在末尾并暂停。
    pub fn next(&mut self) -> bool {
        if self.q_len == 0 {
            return false;
        }
        let qn = usize::from(self.q_len);
        if self.shuffle && qn > 1 {
            let mut pick = usize::from(self.q_pos);
            let mut guard = 0usize;
            while pick == usize::from(self.q_pos) && guard < 8 {
                pick = (self.next_rand() as usize) % qn;
                guard += 1;
            }
            if pick == usize::from(self.q_pos) {
                pick = (pick + 1) % qn;
            }
            self.q_pos = pick as u8;
            let id = self.queue[pick];
            self.start_track(id);
            return true;
        }
        let cur = usize::from(self.q_pos);
        if cur + 1 < qn {
            self.q_pos = (cur + 1) as u8;
            let id = self.queue[cur + 1];
            self.start_track(id);
            return true;
        }
        if self.repeat == RepeatMode::All {
            self.q_pos = 0;
            let id = self.queue[0];
            self.start_track(id);
            return true;
        }
        self.playing = false;
        if self.current.is_some() {
            self.pos_ms = self.duration_ms();
        }
        true
    }

    /// 上一首：播放超过 3 秒时回到当前曲目开头，否则退回队列上一首。
    pub fn prev(&mut self) -> bool {
        if self.current.is_none() {
            return false;
        }
        if self.pos_ms > 3_000 {
            self.pos_ms = 0;
            return true;
        }
        if self.q_len == 0 {
            self.pos_ms = 0;
            return true;
        }
        let cur = usize::from(self.q_pos);
        if cur > 0 {
            self.q_pos = (cur - 1) as u8;
        } else if self.repeat == RepeatMode::All {
            self.q_pos = self.q_len - 1;
        } else {
            self.pos_ms = 0;
            return true;
        }
        let id = self.queue[usize::from(self.q_pos)];
        self.start_track(id);
        true
    }

    /// 跳到播放位置（千分比 0..=1000）。
    pub fn seek_permille(&mut self, permille: u16) -> bool {
        let dur = self.duration_ms();
        if self.current.is_none() || dur == 0 {
            return false;
        }
        let p = permille.min(1000) as u32;
        self.pos_ms = (dur / 1000).saturating_mul(p).min(dur.saturating_sub(1).max(0));
        if p == 1000 {
            self.pos_ms = dur;
        }
        true
    }

    /// 跳到指定毫秒（夹在 [0, duration]）。
    pub fn seek_ms(&mut self, ms: u32) -> bool {
        if self.current.is_none() {
            return false;
        }
        let dur = self.duration_ms();
        self.pos_ms = ms.min(dur);
        true
    }

    /// 相对跳转（毫秒，可为负）；用于左右方向键。
    pub fn seek_by(&mut self, delta_ms: i32) -> bool {
        if self.current.is_none() {
            return false;
        }
        let cur = self.pos_ms as i64 + i64::from(delta_ms);
        let next = cur.clamp(0, i64::from(self.duration_ms())) as u32;
        if next == self.pos_ms {
            return false;
        }
        self.pos_ms = next;
        true
    }

    /// 设置音量（0..=100）。
    pub fn set_volume(&mut self, v: u8) -> bool {
        let nv = v.min(100);
        if nv == self.volume {
            return false;
        }
        self.volume = nv;
        true
    }

    /// 相对调节音量（方向键上下）。
    pub fn volume_step(&mut self, d: i16) -> bool {
        let nv = (i16::from(self.volume) + d).clamp(0, 100) as u8;
        self.set_volume(nv)
    }

    pub fn toggle_shuffle(&mut self) -> bool {
        self.shuffle = !self.shuffle;
        true
    }

    pub fn cycle_repeat(&mut self) -> bool {
        self.repeat = self.repeat.next();
        true
    }

    /// 切换喜欢状态；返回是否有变化。
    pub fn toggle_like(&mut self, id: u8) -> bool {
        let i = usize::from(id);
        if i >= TRACK_COUNT {
            return false;
        }
        self.liked[i] = !self.liked[i];
        true
    }

    pub fn toggle_like_current(&mut self) -> bool {
        match self.current {
            Some(id) => self.toggle_like(id),
            None => false,
        }
    }

    pub fn toggle_lyrics(&mut self) -> bool {
        self.lyrics_open = !self.lyrics_open;
        self.scroll = 0;
        true
    }

    /// 开启/关闭桌面歌词悬浮条；返回是否有变化。
    pub fn toggle_desktop_lyrics(&mut self) -> bool {
        self.desktop_lyrics = !self.desktop_lyrics;
        true
    }

    /// 直接设置桌面歌词开关；返回是否有变化。
    pub fn set_desktop_lyrics(&mut self, on: bool) -> bool {
        if self.desktop_lyrics == on {
            return false;
        }
        self.desktop_lyrics = on;
        true
    }

    pub fn toggle_hires_filter(&mut self) -> bool {
        self.hires_only = !self.hires_only;
        true
    }

    /// 跳到队列中第 `idx` 项并开始播放（队列页点击行）。
    pub fn jump_queue(&mut self, idx: u8) -> bool {
        let i = usize::from(idx);
        if i >= usize::from(self.q_len) {
            return false;
        }
        self.q_pos = idx;
        let id = self.queue[i];
        self.start_track(id);
        true
    }

    /// 播放进度推进：`dt_ms` 毫秒。返回是否需要重绘。
    pub fn tick(&mut self, dt_ms: u32) -> bool {
        if !self.playing || self.current.is_none() {
            return false;
        }
        let dt = dt_ms.min(2_000);
        let dur = self.duration_ms();
        if self.pos_ms.saturating_add(dt) < dur {
            self.pos_ms += dt;
            return true;
        }
        if self.repeat == RepeatMode::One {
            // 循环单曲：按溢出时间继续当前曲目（整首重播，保留余量）。
            let over = self.pos_ms.saturating_add(dt).saturating_sub(dur);
            self.pos_ms = if dur > 0 { over % dur } else { 0 };
            return true;
        }
        // 自然播完：播下一首；如果队列末尾且未开启列表循环，则停在末尾。
        let cur = usize::from(self.q_pos);
        if self.shuffle && self.q_len > 1 {
            self.next();
            return true;
        }
        if cur + 1 < usize::from(self.q_len) {
            self.q_pos = (cur + 1) as u8;
            let id = self.queue[cur + 1];
            let over = self.pos_ms.saturating_add(dt).saturating_sub(dur);
            self.start_track(id);
            self.pos_ms = over.min(self.duration_ms());
            return true;
        }
        if self.repeat == RepeatMode::All {
            self.q_pos = 0;
            let id = self.queue[0];
            let over = self.pos_ms.saturating_add(dt).saturating_sub(dur);
            self.start_track(id);
            self.pos_ms = over.min(self.duration_ms());
            return true;
        }
        self.pos_ms = dur;
        self.playing = false;
        true
    }

    // ---- 搜索 ----

    pub fn begin_search(&mut self) -> bool {
        if self.page != Page::Search {
            self.push_history(self.page);
            self.page = Page::Search;
            self.scroll = 0;
        }
        self.lyrics_open = false;
        self.search_focus = true;
        true
    }

    pub fn blur_search(&mut self) -> bool {
        if !self.search_focus {
            return false;
        }
        self.search_focus = false;
        true
    }

    pub fn clear_search(&mut self) -> bool {
        if self.search_len == 0 {
            return false;
        }
        self.search = [0; SEARCH_CAP];
        self.search_len = 0;
        true
    }

    /// 普通键盘输入：搜索框聚焦时编辑查询；否则空格播放/暂停、`/` 聚焦搜索、Esc 返回/关闭。
    pub fn key(&mut self, b: u8) -> bool {
        if self.search_focus {
            match b {
                0x1B => {
                    self.search_focus = false;
                    if self.page == Page::Search {
                        let had_query = self.search_len > 0;
                        self.clear_search();
                        if had_query {
                            return true;
                        }
                        return self.back();
                    }
                    self.clear_search();
                    return true;
                }
                b'\n' | b'\r' => {
                    self.search_focus = false;
                    return true;
                }
                0x08 | 0x7F => {
                    if self.search_len > 0 {
                        self.search_len -= 1;
                        let i = usize::from(self.search_len);
                        self.search[i] = 0;
                        return true;
                    }
                    return false;
                }
                0x20..=0x7E => {
                    let n = usize::from(self.search_len);
                    if n < SEARCH_CAP {
                        self.search[n] = b;
                        self.search_len += 1;
                        return true;
                    }
                    return false;
                }
                _ => return false,
            }
        }
        match b {
            b' ' => self.toggle_play(),
            b'/' => self.begin_search(),
            0x1B => {
                if self.lyrics_open {
                    self.lyrics_open = false;
                    return true;
                }
                if self.page != Page::Home {
                    return self.back();
                }
                false
            }
            _ => false,
        }
    }

    // ---- 导航 ----

    fn push_history(&mut self, page: Page) {
        let n = usize::from(self.hist_len);
        if n > 0 && self.history[n - 1] == page {
            return;
        }
        if n < HISTORY_CAP {
            self.history[n] = page;
            self.hist_len += 1;
        } else {
            let mut i = 1usize;
            while i < HISTORY_CAP {
                self.history[i - 1] = self.history[i];
                i += 1;
            }
            self.history[HISTORY_CAP - 1] = page;
        }
    }

    /// 进入子页面（入返回栈）。整页歌词是页面级视图，切到任何其他页面都会退出。
    pub fn goto(&mut self, page: Page) -> bool {
        if page == self.page {
            if self.lyrics_open {
                self.lyrics_open = false;
                return true;
            }
            return false;
        }
        self.push_history(self.page);
        self.page = page;
        self.scroll = 0;
        self.search_focus = false;
        self.lyrics_open = false;
        if page != Page::Search {
            self.clear_search();
        }
        true
    }

    fn open_root(&mut self, page: Page) -> bool {
        self.history = [Page::Home; HISTORY_CAP];
        self.hist_len = 0;
        self.search_focus = false;
        self.clear_search();
        let changed = self.page != page || self.scroll != 0 || self.lyrics_open;
        self.page = page;
        self.scroll = 0;
        self.lyrics_open = false;
        changed
    }

    /// 侧栏导航。
    pub fn nav(&mut self, nav: Nav) -> bool {
        match nav {
            Nav::Home => self.open_root(Page::Home),
            Nav::Tracks | Nav::Library => self.open_root(Page::Tracks),
            Nav::Albums => self.open_root(Page::Albums),
            Nav::Artists => self.open_root(Page::Artists),
            Nav::Genres => self.open_root(Page::Genres),
            Nav::Folders => self.open_root(Page::Folders),
            Nav::Liked => self.open_root(Page::Liked),
            Nav::Recent => self.open_root(Page::Recent),
            Nav::Playlist(p) => self.open_root(Page::PlaylistDetail(p)),
            Nav::PinnedAlbum(a) => self.open_root(Page::AlbumDetail(a)),
            Nav::Profile | Nav::Settings => self.open_root(Page::Settings),
        }
    }

    /// 返回上一页；没有历史时返回 false。
    pub fn back(&mut self) -> bool {
        if self.lyrics_open {
            self.lyrics_open = false;
            return true;
        }
        if self.hist_len == 0 {
            return false;
        }
        let n = usize::from(self.hist_len) - 1;
        self.hist_len = n as u8;
        self.page = self.history[n];
        self.scroll = 0;
        self.search_focus = false;
        self.clear_search();
        true
    }

    // ---- 音频输出设置（会话内界面状态） ----

    pub fn select_device(&mut self, dev: u8) -> bool {
        let d = dev.min(DAC_COUNT as u8 - 1);
        if d == self.dac_device {
            return false;
        }
        self.dac_device = d;
        self.dac_test = 0;
        true
    }

    pub fn set_exclusive(&mut self, on: bool) -> bool {
        if on == self.exclusive {
            return false;
        }
        self.exclusive = on;
        true
    }

    pub fn toggle_dsd_dop(&mut self) -> bool {
        self.dsd_dop = !self.dsd_dop;
        true
    }

    pub fn set_quality(&mut self, q: u8) -> bool {
        let q = q.min((QUALITY_COUNT - 1) as u8);
        if q == self.quality {
            return false;
        }
        self.quality = q;
        true
    }

    pub fn test_dac(&mut self) -> bool {
        self.dac_test = 1;
        true
    }

    /// 点击：委托 ui 层做几何命中与动作分发。
    pub fn click(&mut self, content: Rect, x: u16, y: u16) -> bool {
        ui::click(self, content, x, y)
    }

    /// 悬停命中矩形。
    pub fn hover_rect(&self, content: Rect, x: u16, y: u16) -> Option<Rect> {
        let hit = ui::hit_at(self, content, x, y)?;
        ui::control_rect(self, content, hit)
    }

    /// 单个命中项对应的控件矩形（供测试与悬停/无障碍定位复用）。
    pub fn control_rect(&self, content: Rect, hit: Hit) -> Option<Rect> {
        ui::control_rect(self, content, hit)
    }

    /// 滚轮：`delta` 正数向上，内容滚动位置减小。
    pub fn wheel(&mut self, content: Rect, delta: i32) -> bool {
        // 每格滚轮 72px（原 3px 几乎不动、手感发涩）；上限 ±600px 防止大增量一次跳过整页。
        let step = delta.saturating_mul(72).clamp(-600, 600);
        self.scroll_by_pixels(content, -step)
    }

    /// 像素滚动。
    pub fn scroll_by_pixels(&mut self, content: Rect, pixels: i32) -> bool {
        let max = ui::max_scroll(self, content) as i32;
        let next = (i32::from(self.scroll) + pixels).clamp(0, max) as u16;
        if next == self.scroll {
            return false;
        }
        self.scroll = next;
        true
    }
}

impl Default for Music {
    fn default() -> Self {
        Music::new()
    }
}

/// 把毫秒格式化为 `m:ss`（写入调用者缓冲区，无堆）。
pub fn fmt_time(ms: u32, buf: &mut [u8; 8]) -> &str {
    let total = (ms / 1000) as u32;
    let m = total / 60;
    let s = total % 60;
    let mut n = 0usize;
    if m >= 10 {
        buf[n] = b'0' + ((m / 10) % 10) as u8;
        n += 1;
    }
    buf[n] = b'0' + (m % 10) as u8;
    n += 1;
    buf[n] = b':';
    n += 1;
    buf[n] = b'0' + (s / 10) as u8;
    n += 1;
    buf[n] = b'0' + (s % 10) as u8;
    n += 1;
    core::str::from_utf8(&buf[..n]).unwrap_or("0:00")
}

/// 写入无堆整数到缓冲区（用于「N 首」等标签）。
pub fn fmt_u16(mut v: u16, buf: &mut [u8; 8]) -> &str {
    if v == 0 {
        buf[0] = b'0';
        return core::str::from_utf8(&buf[..1]).unwrap_or("0");
    }
    let mut tmp = [0u8; 6];
    let mut n = 0usize;
    while v > 0 && n < tmp.len() {
        tmp[n] = b'0' + (v % 10) as u8;
        v /= 10;
        n += 1;
    }
    let mut i = 0usize;
    while i < n {
        buf[i] = tmp[n - 1 - i];
        i += 1;
    }
    core::str::from_utf8(&buf[..n]).unwrap_or("0")
}

/// `a` 与 `b` 按 `t/255` 线性混合（RGB，alpha 固定 0xFF）。
pub fn mix_rgb(a: u32, b: u32, t: u8) -> u32 {
    let tt = u32::from(t);
    let mix = |sh: u32| -> u32 {
        let av = (a >> sh) & 0xFF;
        let bv = (b >> sh) & 0xFF;
        (av * (255 - tt) + bv * tt) / 255
    };
    0xFF00_0000 | (mix(16) << 16) | (mix(8) << 8) | mix(0)
}

/// ASCII 大小写不敏感的子串匹配（UTF-8 多字节内容按原字节比较）。
pub fn contains_ci(hay: &str, needle: &str) -> bool {
    let h = hay.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() {
        return true;
    }
    if n.len() > h.len() {
        return false;
    }
    let lower = |b: u8| -> u8 {
        if b.is_ascii_uppercase() {
            b + 32
        } else {
            b
        }
    };
    let mut i = 0usize;
    while i + n.len() <= h.len() {
        let mut j = 0usize;
        let mut ok = true;
        while j < n.len() {
            if lower(h[i + j]) != lower(n[j]) {
                ok = false;
                break;
            }
            j += 1;
        }
        if ok {
            return true;
        }
        i += 1;
    }
    false
}

fn track(id: u8) -> &'static Track {
    Music::track(id)
}