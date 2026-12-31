//! A single immutable batch for the non-visible resource. No allocation or
//! polling loop. Each successful response publishes at most one successor.

use super::control::{AsyncTransport, ControlQueue, QueueError};
use super::layout::BufferLayout;
use super::protocol::{ProtocolError, Rect};

pub(crate) const BATCH_RECTS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Prepared,
    Transfer(usize),
    Bind,
    Flush(usize),
    Finished,
    Failed,
}

pub(super) struct Flip {
    id: u32,
    layout: BufferLayout,
    rects: [Rect; BATCH_RECTS],
    len: usize,
    step: Step,
    fence: u64,
    since: u64,
}

impl Flip {
    /// Preflight the entire batch before the first DMA write. In particular,
    /// a newly attached host image has no valid pixels outside the update.
    pub(super) fn prepare(
        id: u32,
        layout: BufferLayout,
        fresh: bool,
        rects: impl Iterator<Item = Rect>,
    ) -> Result<Self, QueueError> {
        let mut batch = Self {
            id,
            layout,
            rects: [Rect::new(0, 0, 0, 0); BATCH_RECTS],
            len: 0,
            step: Step::Prepared,
            fence: 0,
            since: 0,
        };
        for r in rects {
            batch.offset(r)?;
            let slot = batch.rects.get_mut(batch.len).ok_or(ProtocolError::InvalidRect)?;
            *slot = r;
            batch.len += 1;
        }
        if batch.len == 0 || (fresh && batch.rects() != [batch.full()]) {
            return Err(ProtocolError::InvalidRect.into());
        }
        Ok(batch)
    }

    pub(super) fn rects(&self) -> &[Rect] {
        &self.rects[..self.len]
    }

    fn full(&self) -> Rect {
        Rect::new(0, 0, self.layout.width, self.layout.height)
    }

    fn offset(&self, r: Rect) -> Result<u64, QueueError> {
        let off = self.layout.rect_offset(r.x, r.y, r.width, r.height)
            .ok_or(ProtocolError::InvalidRect)?;
        Ok(off as u64)
    }

    fn issue<T: AsyncTransport>(
        &mut self, queue: &mut ControlQueue<T>, next: Step, now: u64,
    ) -> Result<(), QueueError> {
        self.step = Step::Failed;
        self.fence = match next {
            Step::Transfer(i) => {
                let r = self.rects[i];
                queue.start_transfer(self.id, self.offset(r)?, r)?
            }
            Step::Bind => queue.start_scanout(0, self.id, self.full())?,
            Step::Flush(i) => queue.start_flush(self.id, self.rects[i])?,
            _ => return Err(QueueError::Transport),
        };
        self.since = now;
        self.step = next;
        Ok(())
    }

    pub(super) fn start<T: AsyncTransport>(
        &mut self, queue: &mut ControlQueue<T>, now: u64,
    ) -> Result<(), QueueError> {
        if self.step != Step::Prepared {
            return Err(QueueError::Busy);
        }
        self.issue(queue, Step::Transfer(0), now)
    }

    /// Only the last FLUSH can return a retirement fence. A timeout leaves
    /// the chain owned by the device, even if it subsequently writes used.
    pub(super) fn poll<T: AsyncTransport>(
        &mut self, queue: &mut ControlQueue<T>, now: u64, budget: u64,
    ) -> Result<Option<u64>, QueueError> {
        let step = self.step;
        if matches!(step, Step::Prepared | Step::Finished | Step::Failed) {
            return Err(QueueError::Transport);
        }
        self.step = Step::Failed;
        if !queue.poll_fence(self.fence)? {
            if now.wrapping_sub(self.since) >= budget {
                return Err(QueueError::Timeout);
            }
            self.step = step;
            return Ok(None);
        }
        let next = match step {
            Step::Transfer(i) if i + 1 < self.len => Step::Transfer(i + 1),
            Step::Transfer(_) => Step::Bind,
            Step::Bind => Step::Flush(0),
            Step::Flush(i) if i + 1 < self.len => Step::Flush(i + 1),
            Step::Flush(_) => {
                self.step = Step::Finished;
                return Ok(Some(self.fence));
            }
            _ => return Err(QueueError::Transport),
        };
        self.issue(queue, next, now)?;
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::{control::QueueTransport, layout::PixelFormat, protocol as wire};
    use core::cell::Cell;

    const FULL: Rect = Rect::new(0, 0, 64, 32);
    const A: Rect = Rect::new(1, 2, 3, 4);
    const B: Rect = Rect::new(60, 30, 4, 2);

    fn layout() -> BufferLayout {
        BufferLayout::new(64, 32, 256, PixelFormat::B8G8R8X8Unorm).unwrap()
    }

    struct Device<'a> {
        issued: &'a Cell<u64>,
        reply: &'a Cell<Option<u64>>,
    }

    impl QueueTransport for Device<'_> {
        fn submit(&mut self, _: &[u8], _: &mut [u8]) -> Result<usize, QueueError> {
            panic!("a flip must never wait synchronously")
        }
    }

    impl AsyncTransport for Device<'_> {
        fn publish(&mut self, req: &[u8], capacity: usize) -> Result<(), QueueError> {
            assert_eq!(capacity, wire::HEADER_BYTES);
            let fence = self.issued.get() + 1;
            let word = |i: usize| u32::from_le_bytes(req[i..i + 4].try_into().unwrap());
            let (op, rect, id_at) = match fence {
                1 => (wire::CMD_TRANSFER_TO_HOST_2D, A, 48),
                2 => (wire::CMD_TRANSFER_TO_HOST_2D, B, 48),
                3 => (wire::CMD_SET_SCANOUT, FULL, 44),
                4 => (wire::CMD_RESOURCE_FLUSH, A, 40),
                5 => (wire::CMD_RESOURCE_FLUSH, B, 40),
                _ => panic!("unexpected command after final flush"),
            };
            assert_eq!(word(0), op);
            assert_eq!(&req[8..16], &fence.to_le_bytes());
            assert_eq!(Rect::new(word(24), word(28), word(32), word(36)), rect);
            assert_eq!(word(id_at), 3);
            if fence <= 2 {
                let offset = if fence == 1 { 516u64 } else { 7920u64 };
                assert_eq!(&req[40..48], &offset.to_le_bytes());
            } else if fence == 3 {
                assert_eq!(word(40), 0);
            }
            self.issued.set(fence);
            Ok(())
        }

        fn try_complete(&mut self, dst: &mut [u8]) -> Result<Option<usize>, QueueError> {
            let Some(fence) = self.reply.take() else { return Ok(None) };
            dst[..4].copy_from_slice(&wire::RESP_OK_NODATA.to_le_bytes());
            dst[4..8].copy_from_slice(&wire::FLAG_FENCE.to_le_bytes());
            dst[8..16].copy_from_slice(&fence.to_le_bytes());
            Ok(Some(wire::HEADER_BYTES))
        }
    }

    #[test]
    fn only_the_final_matching_flush_retires_the_frame() {
        for last in [5, 4] {
            let issued = Cell::new(0);
            let reply = Cell::new(None);
            let mut q = ControlQueue::new(Device { issued: &issued, reply: &reply });
            let mut flip = Flip::prepare(3, layout(), false, [A, B].into_iter()).unwrap();
            flip.start(&mut q, 0).unwrap();
            for n in 1..=5 {
                assert_eq!(issued.get(), n);
                assert_eq!(flip.start(&mut q, n), Err(QueueError::Busy));
                assert_eq!(flip.poll(&mut q, 2 * n - 1, 3), Ok(None));
                assert_eq!(issued.get(), n);
                if n < 5 {
                    reply.set(Some(n));
                    assert_eq!(flip.poll(&mut q, 2 * n, 3), Ok(None));
                }
            }
            reply.set(Some(last));
            let result = flip.poll(&mut q, 10, 3);
            if last == 5 {
                assert_eq!(result, Ok(Some(5)));
            } else {
                assert_eq!(result, Err(QueueError::Protocol(
                    ProtocolError::FenceMismatch { expected: 5, actual: 4 },
                )));
            }
            assert!(flip.poll(&mut q, 11, 3).is_err());
            assert!(flip.start(&mut q, 11).is_err());
        }
    }

    #[test]
    fn timeout_across_clock_wrap_rejects_late_completion() {
        let issued = Cell::new(0);
        let reply = Cell::new(None);
        let mut q = ControlQueue::new(Device { issued: &issued, reply: &reply });
        let mut flip = Flip::prepare(3, layout(), false, [A, B].into_iter()).unwrap();
        flip.start(&mut q, u64::MAX - 2).unwrap();
        assert_eq!(flip.poll(&mut q, 1, 5), Ok(None));
        assert_eq!(flip.poll(&mut q, 2, 5), Err(QueueError::Timeout));
        reply.set(Some(1));
        assert!(flip.poll(&mut q, 3, 5).is_err());
        assert!(flip.start(&mut q, 3).is_err());
        assert_eq!(issued.get(), 1);
    }

    #[test]
    fn reject_incomplete_first_frame_and_invalid_batch_before_upload() {
        let prepare = |fresh, rects: &[Rect]| Flip::prepare(3, layout(), fresh, rects.iter().copied());
        assert!(prepare(true, &[FULL]).is_ok());
        assert!(prepare(true, &[A]).is_err());
        assert!(prepare(false, &[]).is_err());
        assert!(prepare(false, &[A, Rect::new(60, 30, 5, 2)]).is_err());
        assert!(prepare(false, &[A; BATCH_RECTS]).is_ok());
        assert!(prepare(false, &[A; BATCH_RECTS + 1]).is_err());
    }
}
