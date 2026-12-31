//! Checked split-ring layout and single-chain publication/completion.

pub const MAX_QUEUE_SIZE: u16 = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueSizeError {
    Zero,
    TooLarge(u16),
    NotPowerOfTwo(u16),
}

pub const fn validate_queue_size(size: u16, max: u16) -> Result<u16, QueueSizeError> {
    if size == 0 {
        Err(QueueSizeError::Zero)
    } else if size > max {
        Err(QueueSizeError::TooLarge(size))
    } else if !size.is_power_of_two() {
        Err(QueueSizeError::NotPowerOfTwo(size))
    } else {
        Ok(size)
    }
}

pub fn descriptor_offset(base: usize, index: usize) -> Option<usize> {
    base.checked_add(index.checked_mul(16)?)
}

/// No NOTIFICATION_DATA negotiated, so each doorbell occupies two bytes.
/// A zero multiplier means all queues share the same doorbell.
pub fn notify_offset(base: u32, length: u32, multiplier: u32, off: u16) -> Option<usize> {
    if base % 2 != 0 || (multiplier != 0 && (multiplier < 2 || !multiplier.is_power_of_two())) {
        return None;
    }
    let inner = multiplier.checked_mul(u32::from(off))?;
    if inner.checked_add(2)? > length {
        return None;
    }
    doorbell_at(base as usize, inner as usize)
}

// DriverCtx writes a u16. Even if the first byte is addressable, the
// exclusive end must also fit in a pointer-sized BAR offset.
fn doorbell_at(base: usize, inner: usize) -> Option<usize> {
    let at = base.checked_add(inner)?;
    at.checked_add(2)?;
    Some(at)
}

fn completion_ok(previous: u16, used: u16, head: u32, len: u32, capacity: usize) -> bool {
    used == previous.wrapping_add(1) && head == 0 && len as usize <= capacity
}

#[cfg(not(test))]
use super::{
    DriverCtx, DmaHandle, MmioHandle, VirtioError, CC_NUM_QUEUES, CC_QUEUE_SELECT,
    CC_QUEUE_ENABLE, CC_QUEUE_NOTIFY_OFF, CC_QUEUE_SIZE, CC_QUEUE_DESC_LO, CC_QUEUE_DRIVER_LO,
    CC_QUEUE_DEVICE_LO, O_DESC, O_AVAIL, O_USED, O_DATA,
};

/// Address and readback witnesses also consumed by the block and network tests.
#[cfg(not(test))]
pub(crate) struct Ring {
    pub(super) dma: DmaHandle,
    pub(super) bus: u64,
    pub(super) size: u16,
    pub(super) noff: u16,
    pub(super) notify: usize,
    pub(super) addr_readback: bool,
    pub(super) enable_readback: u16,
}

#[cfg(not(test))]
pub(super) fn setup_vq(
    ctx: &DriverCtx,
    mmio: MmioHandle,
    cc: usize,
    dma: DmaHandle,
    index: u16,
    notify: super::Cap,
    required: u16,
) -> Result<Ring, VirtioError> {
    let bus = ctx.bus_addr(dma)?;
    let len = ctx.dma_len(dma)?;
    if bus == 0 || bus % 4096 != 0 || len < O_DATA || bus.checked_add(len as u64).is_none() {
        return Err(VirtioError::BadLen(len));
    }
    if index >= ctx.read16(mmio, cc + CC_NUM_QUEUES)? {
        return Err(VirtioError::BadQueue(index));
    }
    ctx.write16(mmio, cc + CC_QUEUE_SELECT, index)?;
    if ctx.read16(mmio, cc + CC_QUEUE_SELECT)? != index
        || ctx.read16(mmio, cc + CC_QUEUE_ENABLE)? != 0
    {
        return Err(VirtioError::BadQueue(index));
    }
    let size = ctx.read16(mmio, cc + CC_QUEUE_SIZE)?;
    if size < required || validate_queue_size(size, MAX_QUEUE_SIZE).is_err() {
        return Err(VirtioError::BadQueue(size));
    }
    let noff = ctx.read16(mmio, cc + CC_QUEUE_NOTIFY_OFF)?;
    let notify = notify_offset(notify.offset, notify.length, notify.notify_mult, noff)
        .ok_or(VirtioError::BadQueue(noff))?;

    // Three private pages, each large enough for a full 256-entry ring.
    ctx.dma_fill(dma, O_DESC, 0, O_DATA)?;
    let mut addr_readback = true;
    for (reg, offset) in [
        (CC_QUEUE_DESC_LO, O_DESC),
        (CC_QUEUE_DRIVER_LO, O_AVAIL),
        (CC_QUEUE_DEVICE_LO, O_USED),
    ] {
        let addr = bus + offset as u64;
        ctx.write32(mmio, cc + reg, addr as u32)?;
        ctx.write32(mmio, cc + reg + 4, (addr >> 32) as u32)?;
        let lo = ctx.read32(mmio, cc + reg)?;
        let hi = ctx.read32(mmio, cc + reg + 4)?;
        addr_readback &= u64::from(lo) | (u64::from(hi) << 32) == addr;
    }
    if !addr_readback {
        return Err(VirtioError::BadQueue(index));
    }
    core::sync::atomic::fence(core::sync::atomic::Ordering::Release);
    ctx.write16(mmio, cc + CC_QUEUE_ENABLE, 1)?;
    let enable_readback = ctx.read16(mmio, cc + CC_QUEUE_ENABLE)?;
    if enable_readback != 1 {
        return Err(VirtioError::BadQueue(index));
    }
    Ok(Ring { dma, bus, size, noff, notify, addr_readback, enable_readback })
}

/// Zero capacity is a valid send-only request (cursorq).
#[cfg(all(not(test), feature = "virtio-gpu"))]
enum Chain {
    Idle,
    Pending(usize),
    Quarantined,
}

/// One outstanding chain per queue. DMA belongs to Transport until confirmed reset.
#[cfg(all(not(test), feature = "virtio-gpu"))]
pub(crate) struct SplitQueue {
    ring: Ring,
    index: u16,
    doorbell: MmioHandle,
    seen: u16,
    chain: Chain,
}

#[cfg(all(not(test), feature = "virtio-gpu"))]
impl SplitQueue {
    const RESPONSE: usize = O_DATA + super::PAGE;

    pub(super) fn polled(
        ctx: &DriverCtx, ring: Ring, index: u16, doorbell: MmioHandle,
    ) -> Result<Self, VirtioError> {
        // EVENT_IDX is not negotiated. Request IRQ suppression before
        // DRIVER_OK for these polled queues only, leaving network RX alone.
        const AVAIL_F_NO_INTERRUPT: u16 = 1;
        ctx.dma_write16(ring.dma, O_AVAIL, AVAIL_F_NO_INTERRUPT)?;
        Ok(Self { ring, index, doorbell, seen: 0, chain: Chain::Idle })
    }

    pub(crate) fn submit(
        &mut self,
        ctx: &DriverCtx,
        request: &[u8],
        response: &mut [u8],
    ) -> Result<usize, VirtioError> {
        self.publish(ctx, request, response.len())?;
        self.complete(ctx, response, true)?.ok_or(VirtioError::UsedTimeout)
    }

    /// Copy the request into queue-owned DMA and ring the doorbell. Neither
    /// the request nor the eventual response slice is borrowed by the device.
    pub(crate) fn publish(
        &mut self,
        ctx: &DriverCtx,
        request: &[u8],
        capacity: usize,
    ) -> Result<(), VirtioError> {
        use super::{put_desc, DESC_F_NEXT, DESC_F_WRITE};
        use core::sync::atomic::{fence, Ordering};
        let ring = &self.ring;
        let dma = ring.dma;
        if !matches!(self.chain, Chain::Idle) {
            return Err(VirtioError::AsyncBusy);
        }
        if request.is_empty() || request.len() > super::PAGE {
            return Err(VirtioError::BadLen(request.len()));
        }
        if capacity > ctx.dma_len(dma)?.saturating_sub(Self::RESPONSE) || capacity > u32::MAX as usize {
            return Err(VirtioError::BadLen(capacity));
        }
        if ctx.dma_read16(dma, O_USED + 2)? != self.seen {
            self.chain = Chain::Quarantined;
            return Err(VirtioError::BadQueue(self.index));
        }
        ctx.dma_copy_in(dma, O_DATA, request)?;
        let (flags, next) = if capacity == 0 {
            (0, 0)
        } else {
            ctx.dma_fill(dma, Self::RESPONSE, 0, capacity)?;
            put_desc(ctx, dma, O_DESC, 1, ring.bus + Self::RESPONSE as u64, capacity as u32,
                     DESC_F_WRITE, 0)?;
            (DESC_F_NEXT, 1)
        };
        put_desc(ctx, dma, O_DESC, 0, ring.bus + O_DATA as u64, request.len() as u32, flags, next)?;
        let slot = usize::from(self.seen % ring.size);
        ctx.dma_write16(dma, O_AVAIL + 4 + slot * 2, 0)?;
        fence(Ordering::Release);
        // From publication until successful completion, every error quarantines
        // the queue. Never overwrite a descriptor still visible to the device.
        self.chain = Chain::Quarantined;
        ctx.dma_write16(dma, O_AVAIL + 2, self.seen.wrapping_add(1))?;
        fence(Ordering::SeqCst);
        ctx.write16(self.doorbell, ring.notify, self.index)?;
        self.chain = Chain::Pending(capacity);
        Ok(())
    }

    /// A single used.idx read. None keeps both descriptors and the entire
    /// DMA response window reserved, even across multiple desktop ticks.
    #[cfg(feature = "gpu-async")]
    pub(crate) fn try_complete(
        &mut self,
        ctx: &DriverCtx,
        response: &mut [u8],
    ) -> Result<Option<usize>, VirtioError> {
        self.complete(ctx, response, false)
    }

    fn complete(
        &mut self,
        ctx: &DriverCtx,
        response: &mut [u8],
        wait: bool,
    ) -> Result<Option<usize>, VirtioError> {
        use core::sync::atomic::{fence, Ordering};
        let Chain::Pending(capacity) = self.chain else {
            return Err(VirtioError::BadQueue(self.index));
        };
        if response.len() < capacity {
            return Err(VirtioError::BadLen(response.len()));
        }
        let dma = self.ring.dma;
        self.chain = Chain::Quarantined;
        let read = || ctx.dma_read16(dma, O_USED + 2);
        let used = if wait {
            super::transport::poll(read, |v| v != self.seen)?.ok_or(VirtioError::UsedTimeout)?
        } else {
            let used = read()?;
            if used == self.seen {
                self.chain = Chain::Pending(capacity);
                return Ok(None);
            }
            used
        };
        fence(Ordering::Acquire);
        let slot = usize::from(self.seen % self.ring.size);
        let head = ctx.dma_read32(dma, O_USED + 4 + slot * 8)?;
        let len = ctx.dma_read32(dma, O_USED + 8 + slot * 8)?;
        // A larger caller slice cannot enlarge the published descriptor.
        if !completion_ok(self.seen, used, head, len, capacity) {
            return Err(VirtioError::BadCompletion { used, head, len });
        }
        if len != 0 {
            ctx.dma_copy_out(dma, Self::RESPONSE, &mut response[..len as usize])?;
        }
        self.seen = used;
        self.chain = Chain::Idle;
        Ok(Some(len as usize))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_sizes_are_bounded() {
        assert_eq!(validate_queue_size(0, MAX_QUEUE_SIZE), Err(QueueSizeError::Zero));
        assert_eq!(validate_queue_size(256, MAX_QUEUE_SIZE), Ok(256));
        assert_eq!(validate_queue_size(257, MAX_QUEUE_SIZE), Err(QueueSizeError::TooLarge(257)));
        assert_eq!(validate_queue_size(3, MAX_QUEUE_SIZE), Err(QueueSizeError::NotPowerOfTwo(3)));
    }

    #[test]
    fn descriptor_offsets_are_checked() {
        assert_eq!(descriptor_offset(0x1000, 2), Some(0x1020));
        assert_eq!(descriptor_offset(usize::MAX, 1), None);
        assert_eq!(descriptor_offset(0, usize::MAX), None);
    }

    #[test]
    fn doorbell_requires_a_representable_two_byte_span() {
        assert_eq!(doorbell_at(usize::MAX - 5, 2), Some(usize::MAX - 3));
        assert_eq!(doorbell_at(usize::MAX - 3, 2), None);
        assert_eq!(doorbell_at(usize::MAX - 1, 2), None);
        assert_eq!(notify_offset(0, 1, 0, u16::MAX), None);
        assert_eq!(notify_offset(0, 2, 1, 0), None);
        assert_eq!(notify_offset(0, u32::MAX, 1 << 31, 2), None);
        #[cfg(target_pointer_width = "64")]
        assert_eq!(notify_offset(u32::MAX - 1, 4, 2, 1), Some(1usize << 32));
    }

    #[test]
    fn doorbell_must_fit_capability_and_be_aligned() {
        assert_eq!(notify_offset(0x100, 14, 4, 3), Some(0x10c));
        assert_eq!(notify_offset(0x100, 13, 4, 3), None);
        assert_eq!(notify_offset(0x101, 14, 4, 3), None);
        assert_eq!(notify_offset(0x100, 32, 3, 3), None);
        assert_eq!(notify_offset(0x100, 2, 0, u16::MAX), Some(0x100));
        assert_eq!(notify_offset(0, u32::MAX, 1 << 31, u16::MAX), None);
    }

    #[test]
    fn reject_bad_completion_including_wraparound() {
        assert!(completion_ok(u16::MAX, 0, 0, 24, 24));
        assert!(completion_ok(0, 1, 0, 0, 0));
        assert!(!completion_ok(0, 0, 0, 0, 0));
        assert!(!completion_ok(0, 1, 1, 1, 1));
        assert!(!completion_ok(u16::MAX, 1, 0, 1, 1));
        assert!(!completion_ok(0, 1, 0, 25, 24));
        assert!(!completion_ok(0, 1, 0, 1, 0));
    }
}
