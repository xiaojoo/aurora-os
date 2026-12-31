//! 标题只写入服务自己的快照，随窗口一起合成，不能盖住更高层窗口。
//! 指针最后画，移动时由合成器恢复旧位置和被遮挡的内容。

use super::{Check, Compositor, Frame, Px, XrgbFrame};
use crate::display::fbcon::ascii_row;
use aui_core::PixelTarget;

fn text(label: &[u8], mut dot: impl FnMut(u16, u16, u32)) {
    for (i, &ch) in label.iter().enumerate() {
        for y in 0..16 {
            let row = ascii_row(ch, y);
            for x in 0..8 {
                let alpha = (row >> (28 - x * 4)) & 15;
                if alpha != 0 { dot(i as u16 * 8 + x, y as u16, alpha); }
            }
        }
    }
}

pub(super) fn title(pixels: &mut [u8], index: usize, focused: bool) {
    let bar = &mut pixels[..240 * 28 * 4];
    let bg = if focused { 0x394e62u32 } else { 0x273744u32 };
    for pixel in bar.chunks_exact_mut(4) { pixel.copy_from_slice(&bg.to_le_bytes()); }
    let label = if index == 0 { b"A   /   Canvas 01" } else { b"B   /   Canvas 02" };
    text(label, |x, y, a| {
        let offset = (usize::from(y + 6) * 240 + usize::from(x + 12)) * 4;
        for c in &mut bar[offset..offset+3] {
            *c = ((u32::from(*c) * (15 - a) + 255 * a) / 15) as u8;
        }
    });
    if focused {
        for px in bar[26 * 240 * 4..].chunks_exact_mut(4) {
            px.copy_from_slice(&0x70e0d5u32.to_le_bytes());
        }
    }
}

struct Canvas<'a> {
    frame: &'a Frame,
    size: (u16, u16),
    failed: bool,
}

impl PixelTarget for Canvas<'_> {
    fn size(&self) -> (Px, Px) { (Px(self.size.0), Px(self.size.1)) }

    fn fill_span(&mut self, y: u16, x0: u16, x1: u16, rgba: u32) {
        // 合成器发预乘 RGBA，此处不透明。Frame 的低 24 位是 RGB。
        if self.frame.fill_span(x0, y, x1 - x0, rgba >> 8).is_err() { self.failed = true; }
    }
}

pub(super) fn scene(frame: &Frame, size: (u16, u16), pos: (u16, u16),
                    comp: &mut Compositor, views: &[XrgbFrame<'_>]) -> Check {
    let header = comp.damage().iter().any(|r| r.origin.y.0 < 80);
    let mut canvas = Canvas { frame, size, failed: false };
    let stats = comp.composite_xrgb(&mut canvas, views).map_err(|_| "交互合成")?;
    if stats.spans == 0 || stats.skipped_uncommitted != 0 || canvas.failed {
        return Err("交互合成目标");
    }
    if header {
        // 先还原整条文字背景，避免旧指针只碰到半个字时重复混色。
        let label = b"AUI   /   Drag title     Space  Color     X  Close     Esc  Exit";
        let w = label.len() as u16 * 8;
        let x0 = (size.0 - w) / 2;
        for y in 32..48 {
            frame.fill_span(x0, y, w, 0x172330).map_err(|_| "交互提示背景")?;
        }
        text(label, |x, y, a| {
            if frame.put_mix((x0 + x).into(), (32 + y).into(), 0xd4e6ed, a).is_err() {
                canvas.failed = true;
            }
        });
        if canvas.failed { return Err("交互提示文字"); }
    }
    // 箭头边界采用屏幕裁剪，热点在左上角。
    let widths = [1u16, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 9, 9, 10, 10, 11, 11];
    for (dy, end) in widths.into_iter().enumerate() {
        let start = if dy < 14 { 0 } else { end - 4 };
        for dx in start..end {
            let x = pos.0 + dx;
            let y = pos.1 + dy as u16;
            if x < size.0 && y < size.1 {
                let edge = dx == start || dx + 1 == end || dy == 19 || (dy == 13 && dx > 8);
                frame.put(x.into(), y.into(), if edge { 0x0a111a } else { 0xffffff })
                    .map_err(|_| "交互指针")?;
            }
        }
    }
    Ok(())
}
