//! Modern VirtIO GPU. Single owner, one outstanding fenced command.
//! Resources stay in the DriverCtx table until completion or confirmed reset.

mod control;
mod cursor;
mod device;
mod protocol;
mod backing;
pub(crate) mod layout;
#[cfg(feature = "gpu-async")]
mod flip;
#[cfg(feature = "gpu-async")]
mod swap;
#[cfg(feature = "gpu-async")]
pub(crate) use flip::BATCH_RECTS;

use self::control::{QueueError, QueueTransport};
use self::device::{GpuDevice, GpuDeviceError};
use self::protocol::DISPLAY_RESPONSE_BYTES;
use self::backing::Resource;
pub(crate) use self::protocol::Rect;
pub(crate) use self::backing::Key;
use self::layout::BufferLayout;
use crate::driver::{DriverCtx, DriverError};
use crate::pci::Dev;
use crate::virtio::{queue::SplitQueue, transport::Transport, VirtioError, MOD_VIRTIO};

#[derive(Debug)]
pub(crate) enum Error {
    Transport(VirtioError),
    Driver(DriverError),
    Device(GpuDeviceError),
    Queue(QueueError),
    NoScanout,
    Geometry,
    InvalidResource,
    ConfigUnstable,
}

impl From<DriverError> for Error {
    fn from(e: DriverError) -> Self { Self::Driver(e) }
}
impl From<VirtioError> for Error {
    fn from(e: VirtioError) -> Self { Self::Transport(e) }
}
impl From<GpuDeviceError> for Error {
    fn from(e: GpuDeviceError) -> Self { Self::Device(e) }
}
impl From<QueueError> for Error {
    fn from(e: QueueError) -> Self { Self::Queue(e) }
}

struct Ring {
    ctx: DriverCtx,
    queue: SplitQueue,
}

impl QueueTransport for Ring {
    fn submit(&mut self, req: &[u8], resp: &mut [u8]) -> Result<usize, QueueError> {
        self.queue.submit(&self.ctx, req, resp).map_err(|e| {
            crate::log_warn!("gpu: split queue error {:?}", e);
            QueueError::Transport
        })
    }
}

#[cfg(feature = "gpu-async")]
impl control::AsyncTransport for Ring {
    fn publish(&mut self, request: &[u8], capacity: usize) -> Result<(), QueueError> {
        self.queue.publish(&self.ctx, request, capacity).map_err(|e| {
            crate::log_warn!("gpu: split queue publish error {:?}", e);
            QueueError::Transport
        })
    }

    fn try_complete(&mut self, response: &mut [u8]) -> Result<Option<usize>, QueueError> {
        self.queue.try_complete(&self.ctx, response).map_err(|e| {
            crate::log_warn!("gpu: split queue completion error {:?}", e);
            QueueError::Transport
        })
    }
}

pub(crate) struct Scanout {
    ctx: DriverCtx,
    transport: Transport,
    device: GpuDevice<Ring, Ring>,
    resource: Option<Resource>,
    #[cfg(feature = "gpu-async")]
    swap: Option<swap::Swap>,
    cursor: cursor::Cursor,
    generation: u32,
}

/// Standalone G7 probe. A missing VIRGL bit selects the 2D control and
/// must not result in GET_CAPSET requests. Never bind a live framebuffer.
#[cfg(all(feature = "gpu-virgl", not(feature = "framebuffer")))]
pub(crate) fn probe_virgl(
    dev: &Dev,
    observe: impl FnMut(u32, protocol::CapsetInfo, &[u8]),
) -> Result<(), Error> {
    const VIRGL: u64 = 1 << 0;
    if dev.class() != 3 || dev.cfg32(0) != 0x1050_1af4 {
        return Err(Error::NoScanout);
    }
    let ctx = DriverCtx::for_device(MOD_VIRTIO, *dev);
    let (mut transport, offered, selected) = Transport::open_with_features(&ctx, dev, VIRGL)?;
    let run = (|| -> Result<(), Error> {
        let ring = Ring { ctx, queue: transport.setup_queue(&ctx, 0)? };
        transport.finish_init(&ctx)?;
        let count = transport.config_read32(&ctx, 12)?;
        crate::log_info!("gpu-virgl: offered={:016x} selected={:016x} count={}", offered, selected, count);
        if selected & VIRGL != 0 {
            let mut reply = [0u8; crate::driver::PAGE];
            control::ControlQueue::new(ring).virgl_pair(count, &mut reply, observe)?;
        } else if count != 0 || offered & VIRGL != 0 {
            return Err(QueueError::Protocol(protocol::ProtocolError::InvalidCapset).into());
        }
        if transport.config_read32(&ctx, 12)? != count {
            return Err(Error::ConfigUnstable);
        }
        Ok(())
    })();
    // A timed out command can still own the DMA pages until reset succeeds.
    transport.shutdown(&ctx)?;
    run
}

/// Standalone G7 lifecycle probe. It deliberately creates no guest backing
/// pages and submits no opaque VirGL stream. The host-side resources are
/// created, attached to one context, detached in order, unreferenced, and the
/// context is destroyed before the transport reset.
#[cfg(all(feature = "gpu-virgl-lifecycle", not(feature = "framebuffer")))]
pub(crate) fn probe_virgl_lifecycle(
    dev: &Dev,
    mut observe: impl FnMut(&'static str, u64),
) -> Result<(), Error> {
    const VIRGL: u64 = 1 << 0;
    if dev.class() != 3 || dev.cfg32(0) != 0x1050_1af4 {
        return Err(Error::NoScanout);
    }
    let ctx_id = 1;
    let resource_id = 1;
    let ctx = DriverCtx::for_device(MOD_VIRTIO, *dev);
    let (mut transport, offered, selected) = Transport::open_with_features(&ctx, dev, VIRGL)?;
    let run = (|| -> Result<(), Error> {
        let ring = Ring { ctx, queue: transport.setup_queue(&ctx, 0)? };
        transport.finish_init(&ctx)?;
        let count = transport.config_read32(&ctx, 12)?;
        crate::log_info!(
            "gpu-virgl-lifecycle: offered={:016x} selected={:016x} count={}",
            offered, selected, count
        );
        if selected & VIRGL == 0 || count != 2 {
            return Err(QueueError::Protocol(protocol::ProtocolError::InvalidCapset).into());
        }
        let mut queue = control::ControlQueue::new(ring);
        queue.virgl_lifecycle(ctx_id, resource_id, |step, fence| {
            observe(step, fence);
            crate::log_info!("gpu-virgl-lifecycle: step={} fence={}", step, fence);
        })?;
        if transport.config_read32(&ctx, 12)? != count {
            return Err(Error::ConfigUnstable);
        }
        Ok(())
    })();
    transport.shutdown(&ctx)?;
    run
}

impl Scanout {
    pub(crate) fn open(dev: &Dev) -> Result<Self, Error> {
        if dev.class() != 3 || dev.cfg32(0) != 0x1050_1af4 {
            return Err(Error::NoScanout);
        }
        let ctx = DriverCtx::for_device(MOD_VIRTIO, *dev);
        let mut transport = Transport::open(&ctx, dev)?;
        let init = (|| -> Result<_, Error> {
            let control = Ring { ctx, queue: transport.setup_queue(&ctx, 0)? };
            let cursor = Ring { ctx, queue: transport.setup_queue(&ctx, 1)? };
            transport.finish_init(&ctx)?;
            let count = transport.config_read32(&ctx, 8)? as usize;
            let mut device = GpuDevice::new(control, Some(cursor), count)?;
            crate::log_info!("gpu: version_1=true controlq=ready cursorq={} scanouts={}",
                device.cursor_queue_ready(), count);
            // Clear only DISPLAY and re-read after GET_DISPLAY_INFO. A change
            // while querying invalidates the snapshot, so retry boundedly.
            for _ in 0..4 {
                if transport.config_read32(&ctx, 0)? & 1 != 0 {
                    transport.config_write32(&ctx, 4, 1)?;
                }
                let info = device.get_display_info(&mut [0; DISPLAY_RESPONSE_BYTES])?;
                if transport.config_read32(&ctx, 0)? & 1 != 0 {
                    continue;
                }
                let head = info.entries[0];
                if !head.enabled || head.rect.width == 0 || head.rect.height == 0 {
                    return Err(Error::NoScanout);
                }
                crate::log_info!("gpu: display_info=ok scanout=0 enabled=true preferred={}x{}",
                    head.rect.width, head.rect.height);
                return Ok(device);
            }
            Err(Error::ConfigUnstable)
        })();
        match init {
            Ok(device) => Ok(Self {
                ctx, transport, device, resource: None,
                #[cfg(feature = "gpu-async")]
                swap: None,
                cursor: cursor::Cursor::default(), generation: 0,
            }),
            Err(e) => {
                transport.shutdown(&ctx)?;
                Err(e)
            }
        }
    }

    pub(crate) fn create(&mut self, layout: BufferLayout) -> Result<Key, Error> {
        if self.resource.is_some() {
            return Err(Error::InvalidResource);
        }
        self.generation = self.generation.checked_add(1).ok_or(Error::InvalidResource)?;
        let r = self.resource.insert(Resource::allocate(&self.ctx, 1, self.generation, layout)?);
        r.attach(&self.ctx, self.device.control_queue_mut()).inspect_err(|_| r.quarantine())
    }

    // Once paired, both resources belong exclusively to the flip sequence.
    // In particular copy_rect must reject a busy slot *before* touching DMA.
    fn check_single(&self) -> Result<(), Error> {
        #[cfg(feature = "gpu-async")]
        if self.swap.is_some() {
            return Err(Error::InvalidResource);
        }
        Ok(())
    }

    #[cfg(feature = "gpu-async")]
    pub(crate) fn accepts_sync(&self, key: Key) -> bool {
        self.swap.is_none() && self.resource.as_ref().is_some_and(|r| r.check(key).is_ok())
    }

    pub(crate) fn fill(&self, key: Key, rect: Rect, color: u32) -> Result<(), Error> {
        self.check_single()?;
        let r = self.resource.as_ref().ok_or(Error::InvalidResource)?;
        r.check(key)?;
        r.fill(&self.ctx, rect, color)
    }

    pub(crate) fn present(&mut self, key: Key, rect: Rect) -> Result<u64, Error> {
        self.check_single()?;
        let r = self.resource.as_mut().ok_or(Error::InvalidResource)?;
        r.check(key)?;
        r.present(self.device.control_queue_mut(), rect).inspect_err(|_| r.quarantine())
    }

    pub(crate) fn retire(&mut self, key: Key) -> Result<(), Error> {
        self.check_single()?;
        let r = self.resource.as_mut().ok_or(Error::InvalidResource)?;
        r.check(key)?;
        r.retire(self.device.control_queue_mut()).inspect_err(|_| r.quarantine())?;
        r.release(&self.ctx)?;
        self.resource = None;
        Ok(())
    }

    pub(crate) fn shutdown(self) -> Result<(), Error> {
        // No Drop-based DMA release. If reset times out, keep all mappings
        // pinned, including the backing used by the failed command.
        self.transport.shutdown(&self.ctx)?;
        let mut result = self.cursor.release(&self.ctx);
        #[cfg(feature = "gpu-async")]
        if let Some(pair) = self.swap {
            result = result.and(pair.spare.release(&self.ctx));
        }
        if let Some(r) = self.resource {
            result = result.and(r.release(&self.ctx));
        }
        result
    }
}

#[cfg(feature = "framebuffer")]
impl Scanout {
    pub(crate) fn copy_rect(
        &mut self, key: Key, rect: Rect, pixels: &[core::sync::atomic::AtomicU32],
    ) -> Result<u64, Error> {
        self.check_single()?;
        let r = self.resource.as_ref().ok_or(Error::InvalidResource)?;
        r.check(key)?;
        r.upload(&self.ctx, rect, pixels)?;
        self.present(key, rect)
    }

    pub(crate) fn read_pixel(&self, key: Key, x: u32, y: u32) -> Result<u32, Error> {
        #[cfg(feature = "gpu-async")]
        if self.flip_pending() {
            return Err(Error::InvalidResource);
        }
        let r = self.resource.as_ref().ok_or(Error::InvalidResource)?;
        r.check(key)?;
        r.pixel(&self.ctx, x, y)
    }
}
