//! Scanout 0 has a separate, reusable ARGB cursor. Its DMA lifetime extends
//! through the last cursorq operation, even if the host stops responding.

use super::protocol::{Backing, CursorImage, CursorPosition, Rect, CURSOR_SIDE, FORMAT_B8G8R8A8_UNORM};
use super::{Error, Scanout};
use crate::driver::{DmaHandle, DriverCtx};

// Resources 1 and 3 are reserved for scanout.
const CURSOR_ID: u32 = 2;
const SIDE: usize = CURSOR_SIDE as usize;
const CURSOR_BYTES: usize = SIDE * SIDE * 4;

#[derive(Default)]
pub(super) struct Cursor {
    dma: Option<DmaHandle>,
    quarantined: bool,
}

impl Cursor {
    /// Only called after the transport has confirmed reset of both queues.
    pub(super) fn release(self, ctx: &DriverCtx) -> Result<(), Error> {
        if let Some(dma) = self.dma {
            ctx.release_dma(dma)?;
        }
        Ok(())
    }
}

impl Scanout {
    /// Supply 64x64 ARGB pixels when the shape changes, or None for MOVE.
    /// The caller can switch to software drawing on error. A cursor failure
    /// never resets the shared transport or releases a live DMA mapping.
    pub(crate) fn cursor(&mut self, x: u32, y: u32, image: Option<&[u32]>) -> Result<(), Error> {
        self.resource.as_ref().ok_or(Error::InvalidResource)?.check_cursor(x, y)?;
        #[cfg(feature = "gpu-async")]
        if image.is_some() && self.flip_pending() {
            return Err(super::QueueError::Busy.into());
        }
        if self.cursor.quarantined || (image.is_none() && !self.device.cursor_queue_mut()?.visible()) {
            return Err(Error::InvalidResource);
        }
        if image.is_some_and(|pixels| pixels.len() != SIDE * SIDE) {
            return Err(Error::Geometry);
        }
        let pos = CursorPosition { scanout_id: 0, x, y };
        self.submit_cursor(pos, image).inspect_err(|_| self.cursor.quarantined = true)
    }

    fn submit_cursor(&mut self, pos: CursorPosition, image: Option<&[u32]>) -> Result<(), Error> {
        let update = if let Some(pixels) = image {
            let dma = match self.cursor.dma {
                Some(dma) => dma,
                None => {
                    let dma = self.ctx.alloc_dma(CURSOR_BYTES)?;
                    // Retain the handle before sending even the first command.
                    self.cursor.dma = Some(dma);
                    let backing = Backing {
                        address: self.ctx.bus_addr(dma)?,
                        length: CURSOR_BYTES as u32,
                    };
                    let control = self.device.control_queue_mut();
                    control.create(CURSOR_ID, FORMAT_B8G8R8A8_UNORM, CURSOR_SIDE, CURSOR_SIDE)?;
                    control.attach(CURSOR_ID, &[backing])?;
                    dma
                }
            };
            // x86 little-endian 0xAARRGGBB is B,G,R,A in the device image.
            // Only a single row is staged on the kernel stack.
            let mut row = [0u8; SIDE * 4];
            for (y, source) in pixels.chunks_exact(SIDE).enumerate() {
                for (dst, px) in row.chunks_exact_mut(4).zip(source) {
                    dst.copy_from_slice(&px.to_le_bytes());
                }
                self.ctx.dma_copy_in(dma, y * row.len(), &row)?;
            }
            // controlq.transfer verifies both the fence and response before
            // cursorq can consume the image. MOVE skips this entire branch.
            let full = Rect::new(0, 0, CURSOR_SIDE, CURSOR_SIDE);
            self.device.control_queue_mut().transfer(CURSOR_ID, 0, full)?;
            Some(CursorImage { resource_id: CURSOR_ID, hot_x: 16, hot_y: 16 })
        } else {
            None
        };
        self.device.cursor_queue_mut()?.submit(pos, update)?;
        Ok(())
    }

    /// A hide is allowed after failed uploads. It doesn't touch image DMA.
    /// A timed-out cursorq refuses new submissions until a confirmed reset.
    pub(crate) fn hide_cursor(&mut self) -> Result<(), Error> {
        if self.cursor.dma.is_none() {
            return Ok(());
        }
        let pos = CursorPosition { scanout_id: 0, x: 0, y: 0 };
        let hide = CursorImage { resource_id: 0, hot_x: 0, hot_y: 0 };
        self.device.cursor_queue_mut()?.submit(pos, Some(hide))
            .inspect_err(|_| self.cursor.quarantined = true)?;
        Ok(())
    }
}
