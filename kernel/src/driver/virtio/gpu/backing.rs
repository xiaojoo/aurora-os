//! One 2D resource with independently owned DMA. The device may still own backing after a bad
//! response or timeout. Only a successful detach+unref or a confirmed reset
//! permits reuse of that memory.

use super::control::{ControlQueue, QueueTransport};
use super::protocol::{Backing, Rect, FORMAT_B8G8R8X8_UNORM};
use super::Error;
use super::layout::{BufferLayout, PixelFormat};
use crate::driver::{DmaHandle, DriverCtx};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Key {
    pub(super) id: u32,
    generation: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Allocated,
    Created,
    Ready,
    InFlight,
    Displayed,
    Retiring,
    Quarantined,
}

pub(super) struct Resource {
    key: Key,
    layout: BufferLayout,
    dma: DmaHandle,
    state: State,
    last_fence: u64,
}

impl Resource {
    pub(super) fn allocate(ctx: &DriverCtx, id: u32, generation: u32, layout: BufferLayout) -> Result<Self, Error> {
        let size = layout.dma_size(crate::driver::PAGE).ok_or(Error::Geometry)?;
        if layout.stride != layout.row_bytes() || layout.size > u32::MAX as usize {
            return Err(Error::Geometry);
        }
        let dma = ctx.alloc_dma(size)?;
        Ok(Self {
            key: Key { id, generation },
            layout, dma, state: State::Allocated, last_fence: 0,
        })
    }

    pub(super) fn attach<T: QueueTransport>(&mut self, ctx: &DriverCtx, queue: &mut ControlQueue<T>) -> Result<Key, Error> {
        let id = self.key.id;
        let format = match self.layout.format {
            PixelFormat::B8G8R8X8Unorm => FORMAT_B8G8R8X8_UNORM,
        };
        let backing = Backing { address: ctx.bus_addr(self.dma)?, length: self.layout.size as u32 };
        self.last_fence = queue.create(id, format, self.layout.width, self.layout.height)?;
        self.state = State::Created;
        self.last_fence = queue.attach(id, &[backing])?;
        self.state = State::Ready;
        Ok(self.key)
    }

    pub(super) fn check(&self, key: Key) -> Result<(), Error> {
        if key != self.key || !matches!(self.state, State::Ready | State::Displayed) {
            return Err(Error::InvalidResource);
        }
        Ok(())
    }

    fn offset(&self, r: Rect) -> Result<usize, Error> {
        self.layout.rect_offset(r.x, r.y, r.width, r.height).ok_or(Error::Geometry)
    }

    pub(super) fn check_cursor(&self, x: u32, y: u32) -> Result<(), Error> {
        self.check(self.key)?;
        self.offset(Rect::new(x, y, 1, 1))?;
        Ok(())
    }

    #[cfg(feature = "framebuffer")]
    pub(super) fn upload(
        &self, ctx: &DriverCtx, rect: Rect, pixels: &[core::sync::atomic::AtomicU32],
    ) -> Result<(), Error> {
        let mut offset = self.offset(rect)?;
        // Both the scanout and the CPU image are tightly packed. Check
        // the whole source before changing the first row of the backing.
        if pixels.len() < self.layout.size / 4 {
            return Err(Error::Geometry);
        }
        for _ in 0..rect.height {
            let start = offset / 4;
            ctx.dma_write_pixels(self.dma, offset, &pixels[start..start + rect.width as usize])?;
            offset += self.layout.stride as usize;
        }
        Ok(())
    }

    #[cfg(feature = "framebuffer")]
    pub(super) fn pixel(&self, ctx: &DriverCtx, x: u32, y: u32) -> Result<u32, Error> {
        let off = self.offset(Rect::new(x, y, 1, 1))?;
        Ok(ctx.dma_read32(self.dma, off)?)
    }

    pub(super) fn fill(&self, ctx: &DriverCtx, r: Rect, rgb: u32) -> Result<(), Error> {
        let mut off = self.offset(r)?;
        // Fixed-size tile, independent of screen width and the kernel heap.
        let pixel = (rgb & 0x00ff_ffff).to_le_bytes();
        let mut tile = [0u8; 256];
        for chunk in tile.chunks_exact_mut(4) {
            chunk.copy_from_slice(&pixel);
        }
        for _ in 0..r.height {
            let mut left = r.width as usize * 4;
            let mut dst = off;
            while left != 0 {
                let n = left.min(tile.len());
                ctx.dma_copy_in(self.dma, dst, &tile[..n])?;
                left -= n;
                dst += n;
            }
            off += self.layout.stride as usize;
        }
        Ok(())
    }

    pub(super) fn present<T: QueueTransport>(&mut self, queue: &mut ControlQueue<T>, r: Rect) -> Result<u64, Error> {
        let off = self.offset(r)?;
        let first = self.state == State::Ready;
        if first && r != Rect::new(0, 0, self.layout.width, self.layout.height) {
            return Err(Error::Geometry);
        }
        self.state = State::InFlight;
        let id = self.key.id;
        if !cfg!(feature = "fault-gpu-skip-transfer") {
            self.last_fence = queue.transfer(id, off as u64, r)?;
        }
        if first {
            self.last_fence = queue.set_scanout(0, id, r)?;
        }
        self.last_fence = queue.flush(id, r)?;
        self.state = State::Displayed;
        Ok(self.last_fence)
    }

    pub(super) fn retire<T: QueueTransport>(&mut self, queue: &mut ControlQueue<T>) -> Result<(), Error> {
        let displayed = self.state == State::Displayed;
        self.state = State::Retiring;
        if displayed {
            self.last_fence = queue.set_scanout(0, 0, Rect::new(0, 0, 0, 0))?;
        }
        self.last_fence = queue.detach(self.key.id)?;
        self.last_fence = queue.unref(self.key.id)?;
        Ok(())
    }

    #[cfg(feature = "gpu-async")]
    pub(super) fn displayed_layout(&self, key: Key) -> Result<BufferLayout, Error> {
        self.check(key)?;
        if self.state != State::Displayed {
            return Err(Error::InvalidResource);
        }
        Ok(self.layout)
    }

    #[cfg(feature = "gpu-async")]
    pub(super) fn uncreated(&self) -> bool {
        self.state == State::Allocated
    }

    #[cfg(feature = "gpu-async")]
    pub(super) fn ready_key(&self) -> Result<Key, Error> {
        if self.state != State::Ready {
            return Err(Error::InvalidResource);
        }
        Ok(self.key)
    }

    #[cfg(feature = "gpu-async")]
    pub(super) fn begin_upload(&mut self) -> Result<(), Error> {
        self.ready_key()?;
        self.state = State::InFlight;
        Ok(())
    }

    #[cfg(feature = "gpu-async")]
    pub(super) fn complete_flip(&mut self, old: &mut Self, fence: u64) -> Result<Key, Error> {
        if self.state != State::InFlight || old.state != State::Displayed {
            return Err(Error::InvalidResource);
        }
        self.last_fence = fence;
        self.state = State::Displayed;
        old.state = State::Ready;
        Ok(self.key)
    }

    pub(super) fn quarantine(&mut self) {
        self.state = State::Quarantined;
    }

    /// Caller has proof of successful retirement or device reset.
    pub(super) fn release(&self, ctx: &DriverCtx) -> Result<(), Error> {
        Ok(ctx.release_dma(self.dma)?)
    }
}
