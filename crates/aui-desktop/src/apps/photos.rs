//! 图片查看器状态模型（对齐 host-ui `photos.rs` 与 `photos-app.slint`）。
//!
//! 8 张固定演示照片；缩放用 Q10 定点（1024 = 1.0），步进 ×1.25 / ÷1.25 并夹在
//! 0.25×..=4.0×；旋转 90° 步进；切换照片与「1:1」复位视图。

/// 照片张数（host-ui `photos::COUNT`）。
pub const PHOTO_COUNT: usize = 8;
/// 缩放定点单位：1024 = 1.0（Q10）。
pub const PHOTO_ZOOM_ONE: u32 = 1024;
/// 最小缩放 0.25×。
pub const PHOTO_ZOOM_MIN: u32 = 256;
/// 最大缩放 4.0×。
pub const PHOTO_ZOOM_MAX: u32 = 4096;
/// 缩略图条内容总高：padding 10×2 + 8×64 + 7×8（host-ui VerticalLayout）。
pub const PHOTOS_STRIP_CONTENT_H: u16 = 20 + 8 * 64 + 7 * 8;
/// 滚轮一格在缩略图条上的滚动距离（像素）。
///
/// host-ui 用 Slint `Flickable`：winit 把 `LineDelta` 每格换算成 60 逻辑像素
/// （`i-slint-backend-winit` `LineDelta * 60.`），再交给 `Flickable` 以
/// 180ms 缓动完成（见 `lib.rs` 的 `PhotoScrollAnim`）。
pub const PHOTO_SCROLL_STEP: i32 = 60;

/// 一张演示照片的元信息与三色基色（host-ui `photos.rs::PALETTES`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PhotoMeta {
    /// 照片名称（缩略图角标、底部名称栏、信息栏）。
    pub name: &'static str,
    /// 尺寸/格式/大小文案（底部名称栏、信息栏）。
    pub meta: &'static str,
    /// 底图渐变色 1（左上）。
    pub c1: u32,
    /// 底图渐变色 2（右下）。
    pub c2: u32,
    /// 高光/光晕混入色（host-ui 调色板第三色）。
    pub c3: u32,
}

/// 8 张演示照片：顺序、名称、尺寸文案与配色逐项对齐 host-ui。
pub const PHOTOS: [PhotoMeta; PHOTO_COUNT] = [
    PhotoMeta {
        name: "桌面截图",
        meta: "1920×1080 · PNG · 2.1 MB",
        c1: 0x0E6F7A,
        c2: 0x1FB5A4,
        c3: 0x6A4FD0,
    },
    PhotoMeta {
        name: "设计稿",
        meta: "2560×1440 · PNG · 3.4 MB",
        c1: 0x6A4FD0,
        c2: 0xA55FD6,
        c3: 0x2F6FD0,
    },
    PhotoMeta {
        name: "拓扑图",
        meta: "1600×900 · SVG · 86 KB",
        c1: 0xD08A2F,
        c2: 0xE0B35A,
        c3: 0xD0502F,
    },
    PhotoMeta {
        name: "原型",
        meta: "1440×900 · PNG · 1.2 MB",
        c1: 0x2F6FD0,
        c2: 0x5FA5E0,
        c3: 0x1FB5A4,
    },
    PhotoMeta {
        name: "晨光",
        meta: "3840×2160 · JPG · 4.8 MB",
        c1: 0xF2B36B,
        c2: 0xD9777A,
        c3: 0x41507E,
    },
    PhotoMeta {
        name: "深海",
        meta: "3000×2000 · JPG · 3.9 MB",
        c1: 0xBFE3F5,
        c2: 0x4F9BD1,
        c3: 0x1B4F86,
    },
    PhotoMeta {
        name: "森林",
        meta: "2400×1600 · JPG · 3.1 MB",
        c1: 0x2F6B4A,
        c2: 0x3F8F62,
        c3: 0x173A2C,
    },
    PhotoMeta {
        name: "夜空",
        meta: "2880×1800 · JPG · 2.7 MB",
        c1: 0x0B1030,
        c2: 0x3B2A77,
        c3: 0xC76A9A,
    },
];

/// 图片查看器状态（host-ui `Photos`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PhotosState {
    /// 当前照片下标 0..PHOTO_COUNT。
    pub index: u8,
    /// 缩放 Q10：1024 = 100%。
    pub zoom_q: u32,
    /// 旋转角度：0 / 90 / 180 / 270。
    pub rotation: u16,
    /// 右侧「信息」栏是否展开。
    pub show_info: bool,
    /// 左侧缩略图条是否显示。
    pub show_strip: bool,
    /// 缩略图条纵向滚动偏移（像素）。
    pub strip_scroll: u16,
}

impl PhotosState {
    /// 默认状态：第 1 张、100%、0°、缩略图条显示、信息栏收起（host-ui 默认值）。
    pub const fn new() -> Self {
        Self {
            index: 0,
            zoom_q: PHOTO_ZOOM_ONE,
            rotation: 0,
            show_info: false,
            show_strip: true,
            strip_scroll: 0,
        }
    }

    /// 当前照片元信息。
    pub fn current(&self) -> &'static PhotoMeta {
        &PHOTOS[(self.index as usize) % PHOTO_COUNT]
    }

    /// 当前是否 90°/270°（图片宽高互换，host-ui `sideways`）。
    pub fn sideways(&self) -> bool {
        self.rotation == 90 || self.rotation == 270
    }

    /// 缩放百分比（四舍五入，对齐 host-ui 的 `Math.round(zoom * 100)`）。
    pub fn zoom_percent(&self) -> u32 {
        (self.zoom_q * 100 + 512) / PHOTO_ZOOM_ONE
    }

    /// 选中第 `i` 张并复位缩放/旋转（host-ui `select`：仅下标合法时生效）。
    pub fn select(&mut self, i: usize) {
        if i < PHOTO_COUNT {
            self.index = i as u8;
            self.reset_view();
        }
    }

    /// 上一张（循环），并复位视图。
    pub fn prev(&mut self) {
        self.index = if self.index == 0 {
            PHOTO_COUNT as u8 - 1
        } else {
            self.index - 1
        };
        self.reset_view();
    }

    /// 下一张（循环），并复位视图。
    pub fn next(&mut self) {
        self.index = if self.index as usize + 1 >= PHOTO_COUNT {
            0
        } else {
            self.index + 1
        };
        self.reset_view();
    }

    /// 放大 1.25×，上限 4.0×。
    pub fn zoom_in(&mut self) {
        self.zoom_q = ((self.zoom_q * 5 + 2) / 4).min(PHOTO_ZOOM_MAX);
    }

    /// 缩小 ÷1.25，下限 0.25×。
    pub fn zoom_out(&mut self) {
        self.zoom_q = ((self.zoom_q * 4 + 2) / 5).max(PHOTO_ZOOM_MIN);
    }

    /// 顺时针旋转 90°。
    pub fn rotate(&mut self) {
        self.rotation = (self.rotation + 90) % 360;
    }

    /// 「1:1」：缩放 100%、旋转 0°。
    pub fn reset_view(&mut self) {
        self.zoom_q = PHOTO_ZOOM_ONE;
        self.rotation = 0;
    }

    /// 切换右侧信息栏。
    pub fn toggle_info(&mut self) {
        self.show_info = !self.show_info;
    }

    /// 切换左侧缩略图条；host-ui 用 `if` 重建 Flickable，重新显示时滚动归零。
    pub fn toggle_strip(&mut self) {
        self.show_strip = !self.show_strip;
        if self.show_strip {
            self.strip_scroll = 0;
        }
    }

    /// 缩略图条最大滚动量（内容高 − 视口高）。
    pub fn max_scroll(&self, body_h: u16) -> u16 {
        PHOTOS_STRIP_CONTENT_H.saturating_sub(body_h)
    }

    /// 按滚轮增量滚动缩略图条（host-ui Flickable 语义：正增量 = 向下滚，偏移增大）。
    pub fn scroll_by(&mut self, delta: i32, body_h: u16) -> bool {
        let max = self.max_scroll(body_h) as i32;
        let next = (self.strip_scroll as i32 + delta.saturating_mul(PHOTO_SCROLL_STEP))
            .clamp(0, max) as u16;
        let changed = next != self.strip_scroll;
        self.strip_scroll = next;
        changed
    }
}

impl Default for PhotosState {
    fn default() -> Self {
        Self::new()
    }
}