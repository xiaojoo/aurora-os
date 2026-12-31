//! The visible resource stays in Scanout::resource. The spare is writable
//! only between successful flips. Neither mapping is freed on a failed flip.

use super::flip::Flip;
use super::protocol::{GpuError, ProtocolError};
use super::{DriverError, Error, Key, QueueError, Rect, Resource, Scanout};
use core::sync::atomic::AtomicU32;

pub(super) struct Swap {
    pub(super) spare: Resource,
    flight: Option<Flip>,
    fresh: bool,
    budget: u64,
}

impl Scanout {
    /// Called after the synchronous desktop and cursor have been initialized.
    /// Only definite pre-attachment shortages permit a synchronous fallback.
    pub(crate) fn enable_flips(&mut self, front: Key) -> Result<bool, Error> {
        self.check_single()?;
        let layout = self.resource.as_ref().ok_or(Error::InvalidResource)?.displayed_layout(front)?;
        self.generation = self.generation.checked_add(1).ok_or(Error::InvalidResource)?;
        let spare = match Resource::allocate(&self.ctx, 3, self.generation, layout) {
            Ok(r) => r,
            Err(Error::Driver(DriverError::ResourceExhausted)) => return Ok(false),
            Err(e) => return Err(e),
        };
        let pair = self.swap.insert(Swap {
            spare,
            flight: None,
            fresh: true,
            budget: crate::virtio::transport::poll_budget(),
        });
        match pair.spare.attach(&self.ctx, self.device.control_queue_mut()) {
            Ok(_) => Ok(true),
            Err(Error::Queue(QueueError::Protocol(ProtocolError::ResponseError(
                GpuError::OutOfMemory,
            )))) if pair.spare.uncreated() => {
                // A matching CREATE error proves ATTACH was never sent.
                pair.spare.release(&self.ctx)?;
                self.swap = None;
                Ok(false)
            }
            Err(e) => {
                pair.spare.quarantine();
                Err(e)
            }
        }
    }

    pub(super) fn flip_pending(&self) -> bool {
        self.swap.as_ref().is_some_and(|pair| pair.flight.is_some())
    }

    pub(crate) fn submit_flip(
        &mut self, front: Key, pixels: &[AtomicU32], rects: impl Iterator<Item = Rect>,
    ) -> Result<(), Error> {
        let visible = self.resource.as_mut().ok_or(Error::InvalidResource)?;
        let layout = visible.displayed_layout(front)?;
        let pair = self.swap.as_mut().ok_or(Error::InvalidResource)?;
        if pair.flight.is_some() {
            return Err(QueueError::Busy.into());
        }
        let back = pair.spare.ready_key()?;
        let mut flip = Flip::prepare(back.id, layout, pair.fresh, rects)?;
        // Finish the snapshot before publishing any descriptor. Even the
        // last rectangle must not read a pixel from the next CPU frame.
        for &rect in flip.rects() {
            pair.spare.upload(&self.ctx, rect, pixels)?;
        }
        pair.spare.begin_upload()?;
        let queue = self.device.control_queue_mut();
        if let Err(e) = flip.start(queue, crate::instructions::rdtsc()) {
            visible.quarantine();
            pair.spare.quarantine();
            return Err(e.into());
        }
        pair.flight = Some(flip);
        Ok(())
    }

    /// None means the old and new buffers are both still reserved.
    pub(crate) fn poll_flip(&mut self) -> Result<Option<Key>, Error> {
        let pair = self.swap.as_mut().ok_or(Error::InvalidResource)?;
        let visible = self.resource.as_mut().ok_or(Error::InvalidResource)?;
        let flip = pair.flight.as_mut().ok_or(Error::InvalidResource)?;
        let queue = self.device.control_queue_mut();
        let fence = match flip.poll(queue, crate::instructions::rdtsc(), pair.budget) {
            Ok(None) => return Ok(None),
            Ok(Some(fence)) => fence,
            Err(e) => {
                visible.quarantine();
                pair.spare.quarantine();
                return Err(e.into());
            }
        };
        let key = pair.spare.complete_flip(visible, fence)?;
        core::mem::swap(visible, &mut pair.spare);
        pair.flight = None;
        pair.fresh = false;
        Ok(Some(key))
    }
}
