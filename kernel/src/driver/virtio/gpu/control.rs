//! VirtIO-GPU control commands share a single fence sequence across blocking
//! and polled submissions. QEMU's cursorq completes without a response body.

use super::protocol::{
    self as wire, Backing, CapsetInfo, CursorImage, CursorPosition, DisplayInfoSet, ProtocolError,
    Resource3dDesc, Rect, HEADER_BYTES,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueError {
    Transport,
    #[cfg(any(feature = "gpu-async", test))]
    Busy,
    #[cfg(any(feature = "gpu-async", test))]
    Timeout,
    Protocol(ProtocolError),
    ResponseTooLarge { returned: usize, capacity: usize },
}

impl From<ProtocolError> for QueueError {
    fn from(value: ProtocolError) -> Self {
        Self::Protocol(value)
    }
}

/// Return the used length. An empty response denotes a send-only descriptor
/// chain. Implementors own the DMA storage even if a command times out.
pub(crate) trait QueueTransport {
    fn submit(&mut self, request: &[u8], response: &mut [u8]) -> Result<usize, QueueError>;
}

/// Copy the request before returning. A pending completion keeps ownership
/// of both DMA windows in the transport.
#[cfg(any(feature = "gpu-async", test))]
pub(crate) trait AsyncTransport: QueueTransport {
    fn publish(&mut self, request: &[u8], capacity: usize) -> Result<(), QueueError>;
    fn try_complete(&mut self, response: &mut [u8]) -> Result<Option<usize>, QueueError>;
}

#[cfg(any(feature = "gpu-async", test))]
enum Command {
    Idle,
    Pending(u64),
    Quarantined,
}

pub(crate) struct ControlQueue<T> {
    transport: T,
    next_fence_id: u64,
    #[cfg(any(feature = "gpu-async", test))]
    command: Command,
}

impl<T: QueueTransport> ControlQueue<T> {
    pub(crate) fn new(transport: T) -> Self {
        Self {
            transport,
            next_fence_id: 1,
            #[cfg(any(feature = "gpu-async", test))]
            command: Command::Idle,
        }
    }

    /// Fixed stack space for all 2D commands, including up to two backing
    /// entries. Larger scatter lists fail at encoding, before submission.
    fn prepare(
        &mut self,
        request: &mut [u8; 128],
        encode: impl FnOnce(u64, &mut [u8]) -> Result<usize, ProtocolError>,
    ) -> Result<(u64, usize), QueueError> {
        #[cfg(any(feature = "gpu-async", test))]
        match self.command {
            Command::Idle => {}
            Command::Pending(_) => return Err(QueueError::Busy),
            Command::Quarantined => return Err(QueueError::Transport),
        }
        let fence = self.next_fence_id;
        let len = encode(fence, request)?;
        self.next_fence_id = fence.wrapping_add(1).max(1);
        Ok((fence, len))
    }

    fn exchange<'a>(
        &mut self,
        response: &'a mut [u8],
        needed: usize,
        encode: impl FnOnce(u64, &mut [u8]) -> Result<usize, ProtocolError>,
    ) -> Result<(u64, &'a [u8]), QueueError> {
        let capacity = response.len();
        let response = response
            .get_mut(..needed)
            .ok_or(ProtocolError::BufferTooSmall {
                needed,
                actual: capacity,
            })?;
        self.exchange_context(0, response, needed, encode)
    }

    fn exchange_context<'a>(
        &mut self,
        _ctx_id: u32,
        response: &'a mut [u8],
        needed: usize,
        encode: impl FnOnce(u64, &mut [u8]) -> Result<usize, ProtocolError>,
    ) -> Result<(u64, &'a [u8]), QueueError> {
        let capacity = response.len();
        let response = response
            .get_mut(..needed)
            .ok_or(ProtocolError::BufferTooSmall {
                needed,
                actual: capacity,
            })?;
        let mut request = [0u8; 128];
        let (fence, len) = self.prepare(&mut request, encode)?;
        // A short or failed DMA write must never reuse an earlier header.
        response.fill(0);
        let returned = self.transport.submit(&request[..len], response)?;
        let used = response
            .get(..returned)
            .ok_or(QueueError::ResponseTooLarge {
                returned,
                capacity: needed,
            })?;
        Ok((fence, used))
    }

    fn nodata(
        &mut self,
        encode: impl FnOnce(u64, &mut [u8]) -> Result<usize, ProtocolError>,
    ) -> Result<u64, QueueError> {
        self.nodata_context(0, encode)
    }

    fn nodata_context(
        &mut self,
        ctx_id: u32,
        encode: impl FnOnce(u64, &mut [u8]) -> Result<usize, ProtocolError>,
    ) -> Result<u64, QueueError> {
        let mut response = [0u8; HEADER_BYTES];
        let (fence, used) = self.exchange_context(ctx_id, &mut response, HEADER_BYTES, encode)?;
        if ctx_id == 0 {
            wire::validate_response(used, fence, wire::RESP_OK_NODATA)?;
        } else {
            wire::validate_context_response(used, fence, wire::RESP_OK_NODATA, ctx_id)?;
        }
        Ok(fence)
    }

    fn nodata_3d(
        &mut self,
        ctx_id: u32,
        encode: impl FnOnce(u64, &mut [u8]) -> Result<usize, ProtocolError>,
    ) -> Result<u64, QueueError> {
        self.nodata_context(ctx_id, encode)
    }

    pub(crate) fn get_display_info(
        &mut self,
        response: &mut [u8],
    ) -> Result<DisplayInfoSet, QueueError> {
        let (fence, used) = self.exchange(
            response,
            wire::DISPLAY_RESPONSE_BYTES,
            wire::encode_get_display_info,
        )?;
        Ok(wire::parse_display_info(used, fence)?)
    }

    pub(crate) fn create(
        &mut self,
        id: u32,
        format: u32,
        width: u32,
        height: u32,
    ) -> Result<u64, QueueError> {
        self.nodata(|f, out| wire::encode_resource_create_2d(f, id, format, width, height, out))
    }

    pub(crate) fn attach(&mut self, id: u32, backing: &[Backing]) -> Result<u64, QueueError> {
        self.nodata(|f, out| wire::encode_resource_attach_backing(f, id, backing, out))
    }

    pub(crate) fn transfer(&mut self, id: u32, offset: u64, rect: Rect) -> Result<u64, QueueError> {
        self.nodata(|f, out| wire::encode_transfer_to_host_2d(f, id, offset, rect, out))
    }

    pub(crate) fn set_scanout(
        &mut self,
        scanout: u32,
        id: u32,
        rect: Rect,
    ) -> Result<u64, QueueError> {
        self.nodata(|f, out| wire::encode_set_scanout(f, scanout, id, rect, out))
    }

    pub(crate) fn flush(&mut self, id: u32, rect: Rect) -> Result<u64, QueueError> {
        self.nodata(|f, out| wire::encode_resource_flush(f, id, rect, out))
    }

    pub(crate) fn detach(&mut self, id: u32) -> Result<u64, QueueError> {
        self.nodata(|f, out| wire::encode_resource_detach_backing(f, id, out))
    }

    pub(crate) fn unref(&mut self, id: u32) -> Result<u64, QueueError> {
        self.nodata(|f, out| wire::encode_resource_unref(f, id, out))
    }

    pub(crate) fn get_capset_info(
        &mut self,
        index: u32,
        num_capsets: u32,
    ) -> Result<CapsetInfo, QueueError> {
        let mut response = [0u8; 40];
        let (fence, used) = self.exchange(&mut response, 40, |f, out| {
            wire::encode_get_capset_info(f, index, num_capsets, out)
        })?;
        let info = wire::parse_capset_info(used, fence)?;
        if used[16..HEADER_BYTES] != [0; 8] || used[36..40] != [0; 4] {
            return Err(ProtocolError::InvalidCapset.into());
        }
        Ok(info)
    }

    pub(crate) fn get_capset<'a>(
        &mut self,
        info: CapsetInfo,
        version: u32,
        response: &'a mut [u8],
    ) -> Result<&'a [u8], QueueError> {
        let needed = HEADER_BYTES
            .checked_add(info.max_size as usize)
            .ok_or(ProtocolError::InvalidCapset)?;
        let (fence, used) = self.exchange(response, needed, |f, out| {
            wire::encode_get_capset(f, info, version, out)
        })?;
        wire::validate_response(used, fence, wire::RESP_OK_CAPSET)?;
        if used[16..HEADER_BYTES] != [0; 8] {
            return Err(ProtocolError::InvalidCapset.into());
        }
        Ok(&used[HEADER_BYTES..])
    }

    /// G7's two-capset fixture. Query by index, then request the advertised
    /// maximum version by ID. The caller supplies a bounded, reusable buffer.
    #[cfg(any(feature = "gpu-virgl", test))]
    pub(crate) fn virgl_pair(
        &mut self,
        count: u32,
        reply: &mut [u8],
        mut observe: impl FnMut(u32, CapsetInfo, &[u8]),
    ) -> Result<(), QueueError> {
        if count != 2 {
            return Err(ProtocolError::InvalidCapset.into());
        }
        let mut seen = 0u8;
        for index in 0..count {
            let info = self.get_capset_info(index, count)?;
            if !matches!(info.id, 1 | 2) || seen & (1 << info.id) != 0 || info.max_version == 0 {
                return Err(ProtocolError::InvalidCapset.into());
            }
            seen |= 1 << info.id;
            let data = self.get_capset(info, info.max_version, reply)?;
            if data.len() != info.max_size as usize || data.iter().all(|&b| b == 0) {
                return Err(ProtocolError::InvalidCapset.into());
            }
            observe(index, info, data);
        }
        Ok(())
    }

    /// Call only after negotiating VIRTIO_GPU_F_EDID.
    pub(crate) fn get_edid<'a>(
        &mut self,
        scanout: u32,
        response: &'a mut [u8],
    ) -> Result<&'a [u8], QueueError> {
        let (fence, used) = self.exchange(response, wire::EDID_RESPONSE_BYTES, |f, out| {
            wire::encode_get_edid(f, scanout, out)
        })?;
        Ok(wire::parse_edid(used, fence)?)
    }

    pub(crate) fn ctx_create(&mut self, ctx_id: u32, debug_name: &[u8]) -> Result<u64, QueueError> {
        self.nodata_3d(ctx_id, |f, out| wire::encode_ctx_create(f, ctx_id, debug_name, out))
    }

    pub(crate) fn ctx_destroy(&mut self, ctx_id: u32) -> Result<u64, QueueError> {
        self.nodata_3d(ctx_id, |f, out| wire::encode_ctx_destroy(f, ctx_id, out))
    }

    pub(crate) fn ctx_attach_resource(
        &mut self,
        ctx_id: u32,
        resource_id: u32,
    ) -> Result<u64, QueueError> {
        self.nodata_3d(ctx_id, |f, out| {
            wire::encode_ctx_resource(wire::Command::CtxAttachResource, f, ctx_id, resource_id, out)
        })
    }

    pub(crate) fn ctx_detach_resource(
        &mut self,
        ctx_id: u32,
        resource_id: u32,
    ) -> Result<u64, QueueError> {
        self.nodata_3d(ctx_id, |f, out| {
            wire::encode_ctx_resource(wire::Command::CtxDetachResource, f, ctx_id, resource_id, out)
        })
    }

    pub(crate) fn resource_create_3d(
        &mut self,
        ctx_id: u32,
        resource_id: u32,
        desc: Resource3dDesc,
    ) -> Result<u64, QueueError> {
        self.nodata_3d(ctx_id, |f, out| {
            wire::encode_resource_create_3d(f, ctx_id, resource_id, desc, out)
        })
    }

    /// The first 3D proof deliberately stops before SUBMIT_3D. It exercises
    /// host context and resource ownership without introducing a command
    /// stream or a pixel claim. Every step is fenced, and the caller can only
    /// release the device after the full detach/unref/destroy sequence.
    pub(crate) fn virgl_lifecycle(
        &mut self,
        ctx_id: u32,
        resource_id: u32,
        mut observe: impl FnMut(&'static str, u64),
    ) -> Result<(), QueueError> {
        let fence = self.ctx_create(ctx_id, b"aurora-lifecycle")?;
        observe("ctx-create", fence);
        let desc = Resource3dDesc {
            target: 2,  // PIPE_TEXTURE_2D
            format: 2,  // VIRGL_FORMAT_B8G8R8X8_UNORM
            bind: 1 << 1, // VIRGL_BIND_RENDER_TARGET
            width: 4,
            height: 4,
            depth: 1,
            array_size: 1,
            last_level: 0,
            nr_samples: 1,
            flags: 0,
        };
        let fence = self.resource_create_3d(ctx_id, resource_id, desc)?;
        observe("resource-create-3d", fence);
        let fence = self.ctx_attach_resource(ctx_id, resource_id)?;
        observe("ctx-attach-resource", fence);
        let fence = self.ctx_detach_resource(ctx_id, resource_id)?;
        observe("ctx-detach-resource", fence);
        let fence = self.unref(resource_id)?;
        observe("resource-unref", fence);
        let fence = self.ctx_destroy(ctx_id)?;
        observe("ctx-destroy", fence);
        Ok(())
    }
}

#[cfg(any(feature = "gpu-async", test))]
impl<T: AsyncTransport> ControlQueue<T> {
    fn start(
        &mut self,
        encode: impl FnOnce(u64, &mut [u8]) -> Result<usize, ProtocolError>,
    ) -> Result<u64, QueueError> {
        let mut request = [0u8; 128];
        let (fence, len) = self.prepare(&mut request, encode)?;
        // Publication can fail after the device has seen the descriptor.
        self.command = Command::Quarantined;
        self.transport.publish(&request[..len], HEADER_BYTES)?;
        self.command = Command::Pending(fence);
        Ok(fence)
    }

    pub(crate) fn start_transfer(
        &mut self,
        id: u32,
        offset: u64,
        rect: Rect,
    ) -> Result<u64, QueueError> {
        self.start(|f, out| wire::encode_transfer_to_host_2d(f, id, offset, rect, out))
    }

    pub(crate) fn start_scanout(
        &mut self,
        scanout: u32,
        id: u32,
        rect: Rect,
    ) -> Result<u64, QueueError> {
        self.start(|f, out| wire::encode_set_scanout(f, scanout, id, rect, out))
    }

    pub(crate) fn start_flush(&mut self, id: u32, rect: Rect) -> Result<u64, QueueError> {
        self.start(|f, out| wire::encode_resource_flush(f, id, rect, out))
    }

    /// A stale caller cannot consume the current reply. A bad device reply
    /// leaves the queue quarantined even if the ring already advanced.
    pub(crate) fn poll_fence(&mut self, fence: u64) -> Result<bool, QueueError> {
        let Command::Pending(expected) = self.command else {
            return Err(QueueError::Transport);
        };
        if expected != fence {
            return Err(ProtocolError::FenceMismatch { expected, actual: fence }.into());
        }
        self.command = Command::Quarantined;
        let mut response = [0u8; HEADER_BYTES];
        let Some(returned) = self.transport.try_complete(&mut response)? else {
            self.command = Command::Pending(expected);
            return Ok(false);
        };
        let used = response
            .get(..returned)
            .ok_or(QueueError::ResponseTooLarge { returned, capacity: HEADER_BYTES })?;
        wire::validate_response(used, expected, wire::RESP_OK_NODATA)?;
        self.command = Command::Idle;
        Ok(true)
    }
}

pub(crate) struct CursorQueue<T> {
    transport: T,
    // MOVE must refer to the last image accepted by this queue. An UPDATE
    // with id 0 hides it, after which only a new UPDATE can make it visible.
    active_id: u32,
}

impl<T: QueueTransport> CursorQueue<T> {
    pub(crate) fn new(transport: T) -> Self {
        Self { transport, active_id: 0 }
    }

    pub(crate) fn visible(&self) -> bool {
        self.active_id != 0
    }

    /// Supply a 64x64 image after its controlq transfer fence, or None
    /// to move the existing image. QEMU does not write a response header.
    pub(crate) fn submit(
        &mut self,
        pos: CursorPosition,
        image: Option<CursorImage>,
    ) -> Result<(), QueueError> {
        let mut request = [0u8; 56];
        let action = match image {
            Some(image) => wire::CursorAction::Update(image),
            None => wire::CursorAction::Move(self.active_id),
        };
        let len = wire::encode_cursor(pos, action, &mut request)?;
        let returned = self.transport.submit(&request[..len], &mut [])?;
        if returned != 0 {
            return Err(QueueError::ResponseTooLarge {
                returned,
                capacity: 0,
            });
        }
        if let Some(image) = image {
            self.active_id = image.resource_id;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Mock<F>(F);

    impl<F: FnMut(&[u8], &mut [u8]) -> Result<usize, QueueError>> QueueTransport for Mock<F> {
        fn submit(&mut self, request: &[u8], response: &mut [u8]) -> Result<usize, QueueError> {
            (self.0)(request, response)
        }
    }

    #[derive(Default)]
    struct Delayed {
        reply: [u8; HEADER_BYTES],
        length: Option<usize>,
        opcode: u32,
        polls: usize,
        fail: bool,
    }

    impl QueueTransport for Delayed {
        fn submit(&mut self, req: &[u8], resp: &mut [u8]) -> Result<usize, QueueError> {
            resp[..4].copy_from_slice(&wire::RESP_OK_NODATA.to_le_bytes());
            resp[4..16].copy_from_slice(&req[4..16]);
            Ok(HEADER_BYTES)
        }
    }

    impl AsyncTransport for Delayed {
        fn publish(&mut self, req: &[u8], capacity: usize) -> Result<(), QueueError> {
            assert_eq!(capacity, HEADER_BYTES);
            self.opcode = u32::from_le_bytes(req[..4].try_into().unwrap());
            self.reply[..4].copy_from_slice(&wire::RESP_OK_NODATA.to_le_bytes());
            self.reply[4..16].copy_from_slice(&req[4..16]);
            if self.fail { Err(QueueError::Transport) } else { Ok(()) }
        }

        fn try_complete(&mut self, resp: &mut [u8]) -> Result<Option<usize>, QueueError> {
            self.polls += 1;
            if self.fail {
                return Err(QueueError::Transport);
            }
            resp.copy_from_slice(&self.reply);
            Ok(self.length)
        }
    }

    #[test]
    fn delayed_fence_excludes_sync_and_async_reuse() {
        let mut q = ControlQueue::new(Delayed::default());
        let rect = Rect::new(0, 0, 16, 16);
        q.next_fence_id = u64::MAX;
        assert!(q.start_transfer(0, 0, rect).is_err());
        assert_eq!(q.start_transfer(3, 0, rect), Ok(u64::MAX));
        assert_eq!(q.transport.opcode, 0x105);
        assert_eq!(q.transport.polls, 0);
        assert_eq!(q.poll_fence(u64::MAX), Ok(false));
        assert_eq!(q.transfer(2, 0, rect), Err(QueueError::Busy));
        assert_eq!(q.start_scanout(0, 3, rect), Err(QueueError::Busy));
        assert!(q.poll_fence(1).is_err());
        assert_eq!(q.transport.polls, 1);
        q.transport.length = Some(HEADER_BYTES);
        assert_eq!(q.poll_fence(u64::MAX), Ok(true));
        assert!(q.poll_fence(u64::MAX).is_err());
        assert_eq!(q.start_scanout(0, 3, rect), Ok(1));
        assert_eq!(q.transport.opcode, 0x103);
        assert_eq!(q.poll_fence(1), Ok(true));
        assert_eq!(q.start_flush(3, rect), Ok(2));
        assert_eq!(q.transport.opcode, 0x104);
        assert_eq!(q.poll_fence(2), Ok(true));
        assert_eq!(q.transfer(2, 0, rect), Ok(3));
    }

    #[test]
    fn invalid_async_completion_or_transport_failure_quarantines_controlq() {
        let rect = Rect::new(0, 0, 16, 16);
        for fault in ["publish", "poll", "short", "long", "fence", "flags", "error"] {
            let mut q = ControlQueue::new(Delayed {
                length: Some(HEADER_BYTES),
                fail: fault == "publish",
                ..Delayed::default()
            });
            let start = q.start_flush(3, rect);
            if fault == "publish" {
                assert_eq!(start, Err(QueueError::Transport));
            } else {
                assert_eq!(start, Ok(1));
                match fault {
                    "poll" => q.transport.fail = true,
                    "short" => q.transport.length = Some(HEADER_BYTES - 1),
                    "long" => q.transport.length = Some(HEADER_BYTES + 1),
                    "fence" => q.transport.reply[8] ^= 1,
                    "flags" => q.transport.reply[4] = 0,
                    "error" => q.transport.reply[..4]
                        .copy_from_slice(&wire::RESP_ERR_OUT_OF_MEMORY.to_le_bytes()),
                    _ => unreachable!(),
                }
                assert!(q.poll_fence(1).is_err(), "{fault}");
            }
            q.transport = Delayed { length: Some(HEADER_BYTES), ..Delayed::default() };
            assert_eq!(q.unref(3), Err(QueueError::Transport), "{fault}");
            assert_eq!(q.start_flush(3, rect), Err(QueueError::Transport), "{fault}");
            assert!(q.poll_fence(1).is_err());
            assert_eq!(q.transport.polls, 0);
        }
    }

    #[test]
    fn two_dimensional_sequence_uses_exact_layout_and_monotone_fences() {
        let mut commands = [
            (0x101u32, 40),
            (0x106, 48),
            (0x105, 56),
            (0x103, 48),
            (0x104, 48),
            (0x103, 48),
            (0x107, 32),
            (0x102, 32),
        ]
        .into_iter();
        let mut control = ControlQueue::new(Mock(|req: &[u8], resp: &mut [u8]| {
            let Some((opcode, len)) = commands.next() else {
                return Err(QueueError::Transport);
            };
            assert_eq!(&req[..4], &opcode.to_le_bytes());
            assert_eq!(req.len(), len);
            assert_eq!(&req[4..8], &[1, 0, 0, 0]);
            if opcode == 0x107 || opcode == 0x102 {
                assert_eq!(&req[28..], &[0; 4]);
            }
            assert_eq!(resp.len(), 24);
            resp[0..4].copy_from_slice(&0x1100u32.to_le_bytes());
            resp[4..16].copy_from_slice(&req[4..16]);
            Ok(24)
        }));
        let r = Rect::new(0, 0, 32, 32);
        let page = Backing {
            address: 4096,
            length: 4096,
        };
        assert_eq!(control.create(9, 2, 32, 32), Ok(1));
        assert_eq!(control.attach(9, &[page]), Ok(2));
        assert_eq!(control.transfer(9, 0, r), Ok(3));
        assert_eq!(control.set_scanout(0, 9, r), Ok(4));
        assert_eq!(control.flush(9, r), Ok(5));
        assert_eq!(control.set_scanout(0, 0, Rect::new(0, 0, 0, 0)), Ok(6));
        assert_eq!(control.detach(9), Ok(7));
        assert_eq!(control.unref(9), Ok(8));
        assert!(commands.next().is_none());
    }

    #[test]
    fn wrapped_fence_skips_zero_and_bad_lengths_fail() {
        let mut control = ControlQueue::new(Mock(|req: &[u8], resp: &mut [u8]| {
            resp[0..4].copy_from_slice(&0x1100u32.to_le_bytes());
            resp[4..16].copy_from_slice(&req[4..16]);
            Ok(24)
        }));
        control.next_fence_id = u64::MAX;
        assert_eq!(control.unref(1), Ok(u64::MAX));
        assert_eq!(control.unref(2), Ok(1));
        let mut control = ControlQueue::new(Mock(|_: &[u8], _: &mut [u8]| Ok(25)));
        assert_eq!(
            control.unref(3),
            Err(QueueError::ResponseTooLarge {
                returned: 25,
                capacity: 24
            })
        );
        assert!(control.get_display_info(&mut [0; 407]).is_err());
        let mut control =
            ControlQueue::new(Mock(|_: &[u8], _: &mut [u8]| Err(QueueError::Transport)));
        assert_eq!(control.unref(3), Err(QueueError::Transport));
    }

    #[test]
    fn cursor_uses_send_only_full_size_descriptors() {
        let pos = CursorPosition {
            scanout_id: 0,
            x: 17,
            y: 23,
        };
        let image = CursorImage {
            resource_id: 1,
            hot_x: 5,
            hot_y: 9,
        };
        let mut cursor = CursorQueue::new(Mock(|req: &[u8], resp: &mut [u8]| {
            assert!(resp.is_empty());
            assert_eq!(req.len(), 56);
            assert_eq!(&req[4..28], &[0; 24]);
            assert_eq!(&req[28..40], &[17, 0, 0, 0, 23, 0, 0, 0, 0, 0, 0, 0]);
            if req[..4] == 0x300u32.to_le_bytes() {
                assert_eq!(
                    &req[40..],
                    &[1, 0, 0, 0, 5, 0, 0, 0, 9, 0, 0, 0, 0, 0, 0, 0]
                );
            } else {
                assert_eq!(&req[..4], &0x301u32.to_le_bytes());
                assert_eq!(&req[40..44], &1u32.to_le_bytes());
                assert_eq!(&req[44..], &[0; 12]);
            }
            Ok(0)
        }));
        assert_eq!(cursor.submit(pos, Some(image)), Ok(()));
        assert_eq!(cursor.submit(pos, None), Ok(()));
        assert!(cursor
            .submit(pos, Some(CursorImage { hot_x: 64, ..image }))
            .is_err());
        let mut cursor = CursorQueue::new(Mock(|_: &[u8], _: &mut [u8]| Ok(1)));
        assert_eq!(cursor.submit(pos, Some(image)),
            Err(QueueError::ResponseTooLarge { returned: 1, capacity: 0 }));
        assert_eq!(cursor.submit(pos, None),
            Err(QueueError::Protocol(ProtocolError::InvalidResourceId)));
    }

    #[test]
    fn cursor_rejects_hidden_moves_and_invalid_updates_before_publication() {
        let pos = CursorPosition { scanout_id: 0, x: 1279, y: 799 };
        let image = CursorImage { resource_id: 2, hot_x: 16, hot_y: 16 };
        let hide = CursorImage { resource_id: 0, hot_x: 0, hot_y: 0 };
        let mut commands = [(0x300u32, 2u32), (0x301, 2), (0x300, 0)].into_iter();
        let mut cursor = CursorQueue::new(Mock(|req: &[u8], resp: &mut [u8]| {
            let (opcode, id) = commands.next().expect("unexpected cursor command");
            assert_eq!(&req[..4], &opcode.to_le_bytes());
            assert_eq!(&req[40..44], &id.to_le_bytes());
            let hotspot = if opcode == 0x300 && id != 0 { 16u32 } else { 0 };
            assert_eq!(&req[44..48], &hotspot.to_le_bytes());
            assert_eq!(&req[48..52], &hotspot.to_le_bytes());
            assert!(resp.is_empty());
            Ok(0)
        }));
        let hidden = Err(QueueError::Protocol(ProtocolError::InvalidResourceId));
        assert!(!cursor.visible());
        assert_eq!(cursor.submit(pos, None), hidden);
        assert_eq!(cursor.submit(pos, Some(image)), Ok(()));
        assert!(cursor.visible());
        for invalid in [CursorImage { hot_y: 64, ..image }, CursorImage { resource_id: 0, ..image }] {
            assert_eq!(cursor.submit(pos, Some(invalid)),
                Err(QueueError::Protocol(ProtocolError::InvalidCursor)));
        }
        let invalid = CursorPosition { scanout_id: 16, ..pos };
        assert_eq!(cursor.submit(invalid, None),
            Err(QueueError::Protocol(ProtocolError::InvalidScanoutId(16))));
        assert_eq!(cursor.submit(pos, None), Ok(()));
        assert_eq!(cursor.submit(pos, Some(hide)), Ok(()));
        assert!(!cursor.visible());
        assert_eq!(cursor.submit(pos, None), hidden);
        assert!(commands.next().is_none());
    }
}
