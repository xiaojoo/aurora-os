//! 可选的宿主任务栏模糊试验。背板内容在壁纸、窗口和阴影画完之后逐像素核对。
//! 两块切片分别存未模糊的输入和模糊结果，始终由调用者提供存储。

use super::{
    blur_backdrop, paint_below_taskbar, paint_from_taskbar, render_clip, GLASS_BLUR_PASSES,
    GLASS_BLUR_RADIUS,
};
use crate::{rect_covers, rect_intersect, ClipTarget, Desktop, PixelTarget, Px, Rect};
use aui_render::MemoryTarget;
use core::cell::Cell;

/// 单次绘制的实际裁剪区域与任务栏计量。时间单位为调用者提供的纳秒。
#[derive(Default, Debug)]
pub struct GlassStats {
    /// 扩充玻璃面板后与屏幕相交的区域。
    pub clip: Option<Rect>,
    /// 裁剪布局的耗时。窗口内部的控件布局仍属于绘制阶段。
    pub clip_ns: u64,
    /// 仅任务栏的模糊耗时，不含缓存读写及核对。
    pub blur_ns: u64,
    /// 仅任务栏模糊算法发起的像素读回次数。
    pub blur_reads: u64,
    /// 本次从两块都有效的缓存恢复了背板。
    pub reused: bool,
}

// 只在试验路径上包住 blur_backdrop。它只需要尺寸、读回和写入。
struct Meter<'a, T>(&'a mut T, Cell<u64>);

impl<T: PixelTarget> PixelTarget for Meter<'_, T> {
    fn size(&self) -> (Px, Px) {
        self.0.size()
    }

    fn read_pixel(&self, x: u16, y: u16) -> Option<u32> {
        self.1.set(self.1.get() + 1);
        self.0.read_pixel(x, y)
    }

    fn fill_span(&mut self, y: u16, x0: u16, x1: u16, color: u32) {
        self.0.fill_span(y, x0, x1, color);
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Key {
    bar: Rect,
    wallpaper: u8,
    accent: u8,
    dark: bool,
    scale: u8,
    radius: i32,
    passes: usize,
}

/// 单条任务栏的固定容量背板。只用于紧密排列的宿主 ARGB 内存帧。
pub struct TaskbarCache<'a> {
    storage: &'a mut [u32],
    key: Option<Key>,
}

impl<'a> TaskbarCache<'a> {
    /// 传入空切片可测量无缓存路径。空间不足时仍执行原有模糊。
    pub fn new(storage: &'a mut [u32]) -> Self {
        Self { storage, key: None }
    }

    /// 使下一次任务栏绘制冷启动，保留调用者分配的存储。
    pub fn invalidate(&mut self) {
        self.key = None;
    }

    /// 当前任务栏所需的 u32 数量，两张 1280×36 的背板共 368640 字节。
    pub fn required_pixels(d: &Desktop) -> usize {
        let bar = d.taskbar_rect();
        2 * usize::from(bar.w.0) * usize::from(bar.h.0)
    }

    /// 在紧密排列的整屏缓冲中绘制。只有整条任务栏的底图逐像素一致才能命中。
    /// `now_ns` 提供单调纳秒时钟；无需计时时可传 `|| 0`。
    pub fn render(
        &mut self,
        d: &Desktop,
        pixels: &mut [u32],
        dirty: Rect,
        mut now_ns: impl FnMut() -> u64,
    ) -> GlassStats {
        d.hover_clickable.set(false);
        let start = now_ns();
        let mut stats = GlassStats {
            clip: render_clip(d, dirty),
            clip_ns: now_ns().saturating_sub(start),
            ..GlassStats::default()
        };
        let Some(clip) = stats.clip else { return stats };
        let (w, h) = d.screen();
        let stride = usize::from(w);
        paint_below_taskbar(d, &mut MemoryTarget::new(pixels, w, h, stride), clip);
        let bar = d.taskbar_rect();
        if rect_intersect(clip, bar).is_some() {
            let key = Key {
                bar,
                wallpaper: d.wallpaper,
                accent: d.accent,
                dark: d.settings_ui.display.dark,
                scale: d.settings_ui.display.ui_scale,
                radius: GLASS_BLUR_RADIUS,
                passes: GLASS_BLUR_PASSES,
            };
            let range = usize::from(bar.origin.y.0) * stride..usize::from(h) * stride;
            let required = Self::required_pixels(d);
            // 宽度/位置有变时不假定任务栏仍占最后一整段连续扫描线。
            let usable = rect_covers(clip, bar)
                && bar.origin.x.0 == 0 && bar.w.0 == w
                && range.len() == required / 2 && range.end <= pixels.len()
                && self.storage.len() >= required;
            if usable {
                let (before, after) = self.storage[..required].split_at_mut(required / 2);
                let input = &mut pixels[range.clone()];
                if self.key == Some(key) && input == before {
                    input.copy_from_slice(after);
                    stats.reused = true;
                } else {
                    before.copy_from_slice(input);
                }
            }
            if !stats.reused {
                self.key = None;
                let mut target = MemoryTarget::new(pixels, w, h, stride);
                let mut clipped = ClipTarget::new(&mut target, clip);
                let mut meter = Meter(&mut clipped, Cell::new(0));
                let start = now_ns();
                blur_backdrop(&mut meter, bar, 0);
                stats.blur_ns = now_ns().saturating_sub(start);
                stats.blur_reads = meter.1.get();
                if usable {
                    self.storage[required / 2..required].copy_from_slice(&pixels[range]);
                    self.key = Some(key);
                }
            }
        }
        paint_from_taskbar(d, &mut MemoryTarget::new(pixels, w, h, stride), clip);
        stats
    }
}
