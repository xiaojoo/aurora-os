//! One boot-selected scanout for the live desktop and DISPLAY_PRESENT.
//! The existing SCAN slot only protects ownership. No DMA allocation, device
//! polling, or fw_cfg access runs with the slot (or a surface lock) held.

#![forbid(unsafe_code)]

#[cfg(feature = "virtio-gpu")]
use super::frame::{Frame, FrameError};
use super::ramfb::ScanBuffer;
use crate::sync::{IrqSpinLock, RANK_VMM};

#[cfg(feature = "virtio-gpu")]
use crate::driver::virtio_gpu::{Error, Key, Rect, Scanout};
#[cfg(feature = "virtio-gpu")]
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

enum DisplayOutput {
    Cold,
    Framebuffer(Option<ScanBuffer>),
    #[cfg(feature = "virtio-gpu")]
    VirtioGpu(Scanout, Key),
    #[cfg(feature = "virtio-gpu")]
    InUse,
}

static SCAN: IrqSpinLock<DisplayOutput> = IrqSpinLock::new(RANK_VMM, DisplayOutput::Cold);

/// The normal startup path calls this before enabling input. The legacy
/// framebuffer-only variants can still initialize the fallback lazily.
pub(super) fn firmware_scan() -> Option<ScanBuffer> {
    {
        let mut guard = SCAN.lock();
        match guard.get() {
            DisplayOutput::Framebuffer(buf) => return *buf,
            DisplayOutput::Cold => *guard.get() = DisplayOutput::Framebuffer(None),
            #[cfg(feature = "virtio-gpu")]
            _ => return None,
        }
    }
    let info = crate::limine::framebuffer()?;
    match super::ramfb::register(info.width as u32, info.height as u32) {
        Ok(buf) => {
            super::ramfb::note_registered((buf.pages * crate::mm::PAGE) as u64);
            crate::log_info!(
                "frame: ramfb 注册 pa={:#x} {}x{} stride={} 页={}（QEMU 从这块扫描）",
                buf.pa, buf.width, buf.height, buf.stride, buf.pages
            );
            *SCAN.lock().get() = DisplayOutput::Framebuffer(Some(buf));
            Some(buf)
        }
        Err(e) => {
            crate::log_info!("frame: ramfb 不可用（{:?}）⇒ 继续用 Limine 的帧缓冲", e);
            None
        }
    }
}

#[cfg(feature = "virtio-gpu")]
static ACTIVE: AtomicBool = AtomicBool::new(false);

pub(crate) fn is_gpu() -> bool {
    #[cfg(feature = "virtio-gpu")]
    return ACTIVE.load(Ordering::Acquire);
    #[cfg(not(feature = "virtio-gpu"))]
    false
}

#[cfg(feature = "virtio-gpu")]
pub(super) const GPU_MODE: (u32, u32) = (1280, 800);

#[cfg(feature = "virtio-gpu")]
fn open() -> Result<DisplayOutput, Error> {
    use super::buffer::{BufferLayout, PixelFormat};
    let count = crate::pci::info().ok_or(Error::NoScanout)?.n;
    let dev = (0..count).filter_map(crate::pci::dev)
        .find(|dev| dev.class() == 3 && dev.cfg32(0) == 0x1050_1af4)
        .ok_or(Error::NoScanout)?;
    let (w, h) = GPU_MODE;
    let layout = BufferLayout::new(w, h, w * 4, PixelFormat::B8G8R8X8Unorm)
        .map_err(|_| Error::Geometry)?;
    let mut gpu = Scanout::open(&dev)?;
    // Explicitly initialize every visible byte before SET_SCANOUT. A first
    // userspace PRESENT may be a single pixel on a previously unused screen.
    let start = (|| -> Result<Key, Error> {
        let key = gpu.create(layout)?;
        gpu.copy_rect(key, Rect::new(0, 0, w, h), super::frame::back_buffer())?;
        Ok(key)
    })();
    match start {
        Ok(key) => Ok(DisplayOutput::VirtioGpu(gpu, key)),
        Err(error) => {
            gpu.shutdown()?;
            Err(error)
        }
    }
}

/// Called once on the bootstrap CPU, after PCI and before PS/2 or userspace.
#[cfg(feature = "virtio-gpu")]
pub(crate) fn start() {
    if !matches!(SCAN.lock().get(), DisplayOutput::Cold) {
        return;
    }
    match open() {
        Ok(output) => {
            *SCAN.lock().get() = output;
            ACTIVE.store(true, Ordering::Release);
            crate::log_info!("display-output: virtio-gpu ready {}x{}", GPU_MODE.0, GPU_MODE.1);
        }
        Err(e) => {
            crate::log_warn!("display-output: GPU unavailable {:?}, trying framebuffer", e);
            match Frame::init() {
                Ok(frame) => {
                    let (w, h, _) = frame.geom();
                    crate::log_info!("display-output: framebuffer ready {}x{}", w, h);
                }
                Err(e) => crate::log_warn!("display-output: serial only {:?}", e),
            }
        }
    }
}

#[cfg(feature = "virtio-gpu")]
fn with_gpu<T>(f: impl FnOnce(&mut Scanout, &mut Key) -> Result<T, Error>) -> Result<T, FrameError> {
    // Move the sole owner out for the duration of the command. An overlapping
    // request fails immediately instead of resetting or spinning on the queue.
    let mut slot = {
        let mut guard = SCAN.lock();
        if !matches!(guard.get(), DisplayOutput::VirtioGpu(..)) {
            return Err(FrameError::Unavailable);
        }
        core::mem::replace(guard.get(), DisplayOutput::InUse)
    };
    let result = match &mut slot {
        DisplayOutput::VirtioGpu(gpu, key) => f(gpu, key).map_err(|e| {
            crate::log_warn!("display-output: GPU command failed {:?}", e);
            FrameError::Unavailable
        }),
        _ => Err(FrameError::Unavailable),
    };
    *SCAN.lock().get() = slot;
    result
}

#[cfg(feature = "virtio-gpu")]
pub(super) fn present(pixels: &[AtomicU32], damage: &super::damage::Damage) -> Result<(), FrameError> {
    with_gpu(|gpu, key| {
        for r in damage.rects() {
            gpu.copy_rect(*key, Rect::new(r.x, r.y, r.width, r.height), pixels)?;
        }
        Ok(())
    })
}

#[cfg(feature = "virtio-gpu")]
pub(super) fn read_pixel(x: u32, y: u32) -> Result<u32, FrameError> {
    with_gpu(|gpu, key| gpu.read_pixel(*key, x, y))
}

/// A fresh Frame would share BACK. Refuse synchronous writers while the
/// desktop owns the pair, including after a fatal error on either queue.
#[cfg(feature = "gpu-async")]
pub(super) fn accepts_sync() -> bool {
    matches!(SCAN.lock().get(), DisplayOutput::VirtioGpu(gpu, key) if gpu.accepts_sync(*key))
}

#[cfg(feature = "gpu-async")]
pub(super) fn enable_flips() -> Result<bool, FrameError> {
    with_gpu(|gpu, key| gpu.enable_flips(*key))
}

#[cfg(feature = "gpu-async")]
pub(super) fn submit_flip(damage: &super::damage::Damage) -> Result<(), FrameError> {
    const _: () = assert!(super::damage::CAPACITY <= crate::driver::virtio_gpu::BATCH_RECTS);
    with_gpu(|gpu, key| {
        let rects = damage.rects().iter().map(|r| Rect::new(r.x, r.y, r.width, r.height));
        gpu.submit_flip(*key, super::frame::back_buffer(), rects)
    })
}

#[cfg(feature = "gpu-async")]
pub(super) fn poll_flip() -> Result<bool, FrameError> {
    with_gpu(|gpu, key| {
        let Some(front) = gpu.poll_flip()? else {
            return Ok(false);
        };
        *key = front;
        Ok(true)
    })
}

#[cfg(all(feature = "virtio-gpu", feature = "desktop-ui"))]
pub(crate) fn cursor(x: u16, y: u16, pixels: Option<&[u32]>) -> Result<(), FrameError> {
    with_gpu(|gpu, _| {
        if let Err(err) = gpu.cursor(x.into(), y.into(), pixels) {
            if let Err(hide) = gpu.hide_cursor() {
                crate::log_warn!("display-output: cursor hide failed {:?}", hide);
            }
            return Err(err);
        }
        Ok(())
    })
}
