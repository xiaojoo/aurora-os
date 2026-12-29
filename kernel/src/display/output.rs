//! ADR-908：统一显示输出抽象（Framebuffer / VirtIO-GPU 2D）。
//!
//! `Frame::present()` 与 `SYS_DISPLAY_PRESENT(95)` 都经这里决定上屏后端：
//! - `virtio-gpu` 特性编入且设备初始化成功 ⇒ `VirtioGpu`（经 `DriverCtx` DMA + 控制队列）；
//! - 否则 ⇒ `Framebuffer`（沿用既有 PAT5=WC MMIO 路径）。
//!
//! 分辨率查询也在这里统一：GPU 就绪时取设备自报模式，否则取 `Frame::geom()`。
//! `stage_mouse()` 与桌面循环用它同步鼠标准界，不再直接读 Limine 帧缓冲。
#![forbid(unsafe_code)]

use crate::display::frame::Frame;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputKind {
    Framebuffer,
    VirtioGpu,
}

/// 当前上屏后端。`virtio-gpu` 未编入时恒为 `Framebuffer`。
pub fn active_kind() -> OutputKind {
    #[cfg(feature = "virtio-gpu")]
    {
        if crate::driver::virtio_gpu::init().is_ok() {
            return OutputKind::VirtioGpu;
        }
    }
    OutputKind::Framebuffer
}

/// 是否走 GPU 输出（供 `Frame::present` / `submit::present_rects` 快速判断）。
pub fn use_gpu() -> bool {
    active_kind() == OutputKind::VirtioGpu
}

/// 当前有效显示几何 `(宽, 高, pitch)`。
pub fn geometry() -> Option<(u32, u32, u32)> {
    #[cfg(feature = "virtio-gpu")]
    {
        if let Ok(info) = crate::driver::virtio_gpu::init() {
            if info.screen_w != 0 && info.screen_h != 0 {
                return Some((info.screen_w, info.screen_h, info.screen_w.saturating_mul(4)));
            }
        }
    }
    Frame::init().ok().map(|f| {
        let (w, h, pitch) = f.geom();
        (w as u32, h as u32, pitch as u32)
    })
}

/// 通过 GPU 上屏一块矩形；`f(x, y)` 返回 `0xAARRGGBB`（BGRA 内存序）。
///
/// 未编入 `virtio-gpu` 或设备未就绪/命令失败时返回 `Err(())`，调用方回退软件路径。
pub fn gpu_present_rect<F: Fn(u32, u32) -> u32>(x: u32, y: u32, w: u32, h: u32, f: F) -> Result<(), ()> {
    #[cfg(feature = "virtio-gpu")]
    {
        use crate::driver::virtio_gpu;
        virtio_gpu::init().map_err(|_| ())?;
        virtio_gpu::gpu_res::ensure_primary().map_err(|_| ())?;
        let r = virtio_gpu::gpu_proto::Rect::new(x, y, w, h);
        virtio_gpu::gpu_res::present_rect_with(r, f).map(|_| ()).map_err(|_| ())
    }
    #[cfg(not(feature = "virtio-gpu"))]
    {
        let _ = (x, y, w, h, f);
        Err(())
    }
}

/// 硬件光标是否已激活（cursorq 资源建立成功）。
pub fn hardware_cursor_active() -> bool {
    #[cfg(feature = "virtio-gpu")]
    {
        return crate::driver::virtio_gpu::cursor::stats().is_some();
    }
    #[cfg(not(feature = "virtio-gpu"))]
    {
        false
    }
}

/// 更新硬件光标位置；首次调用建立 64×64 ARGB 资源并 `UPDATE_CURSOR`，之后 `MOVE_CURSOR`。
/// 返回 `true` 表示设备硬件光标已接管，调用方应跳过软件指针绘制/擦除。
pub fn cursor_update(x: u32, y: u32) -> bool {
    #[cfg(feature = "virtio-gpu")]
    {
        use crate::driver::virtio_gpu;
        if virtio_gpu::init().is_err() {
            return false;
        }
        if virtio_gpu::cursor::stats().is_some() {
            virtio_gpu::cursor::move_cursor(x, y).is_ok()
        } else {
            virtio_gpu::cursor::ensure_cursor(x, y).is_ok()
        }
    }
    #[cfg(not(feature = "virtio-gpu"))]
    {
        let _ = (x, y);
        false
    }
}

/// 隐藏硬件光标（切回软件指针或退出桌面时用）。
pub fn cursor_hide() -> bool {
    #[cfg(feature = "virtio-gpu")]
    {
        use crate::driver::virtio_gpu;
        if virtio_gpu::init().is_err() {
            return false;
        }
        virtio_gpu::cursor::hide_cursor().is_ok()
    }
    #[cfg(not(feature = "virtio-gpu"))]
    {
        false
    }
}

/// 分辨率同步：把当前有效显示几何写进鼠标驱动边界（`stage_mouse` 与桌面循环共用）。
pub fn sync_mouse_bounds() -> Option<(u32, u32)> {
    let (w, h, _) = geometry()?;
    #[cfg(feature = "ps2-mouse")]
    {
        crate::mouse::set_bounds(w, h);
    }
    Some((w, h))
}