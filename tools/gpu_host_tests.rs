//! Pure G1–G3 and G6 tests. From the repository root, run
//! `rustc --edition=2021 --test tools/gpu_host_tests.rs -o build/gpu_host_tests`
//! and then `build/gpu_host_tests`. MMIO, DMA and scanout require the guest ktests.

#![forbid(unsafe_code)]
#![allow(dead_code)] // Only the hardware-independent subset has callers here.

#[path = "../kernel/src/driver/virtio/gpu/layout.rs"]
mod layout;
#[path = "../kernel/src/driver/virtio/gpu/flip.rs"]
mod flip;
#[path = "../kernel/src/display/flip_history.rs"]
mod flip_history;
#[path = "../kernel/src/display/damage.rs"]
mod damage;
#[path = "../kernel/src/driver/virtio/gpu/control.rs"]
mod control;
#[path = "../kernel/src/driver/virtio/gpu/device.rs"]
mod device;
#[path = "../kernel/src/driver/virtio/gpu/protocol.rs"]
mod protocol;
#[path = "../kernel/src/driver/virtio/queue.rs"]
mod queue;
#[path = "../kernel/src/driver/virtio/transport.rs"]
mod transport;

#[test]
fn padded_row_copy_validates_both_buffers_before_writing() {
    use layout::{BufferLayout, PixelFormat};

    let layout = BufferLayout::new(2, 3, 12, PixelFormat::B8G8R8X8Unorm).unwrap();
    assert_eq!(layout.row_bytes(), 8);
    assert_eq!(layout.rect_offset(1, 1, 1, 1), Some(16));
    let src = [0x55; 36];
    let mut dst = [0xaa; 36];
    assert!(layout.copy_rows(&src[..23], &mut dst, 1, 1).is_err());
    assert!(layout.copy_rows(&src, &mut dst[..23], 1, 1).is_err());
    assert!(layout.copy_rows(&src, &mut dst, 2, 2).is_err());
    assert_eq!(dst, [0xaa; 36]);
    assert_eq!(layout.copy_rows(&src, &mut dst, 1, 1), Ok(12));
    assert_eq!(&dst[..12], &[0xaa; 12]);
    assert_eq!(&dst[12..24], &[0x55; 12]);
    assert_eq!(&dst[24..], &[0xaa; 12]);
}

/// Exercise the desktop damage history and the GPU command chain together.
/// The simulated transport accepts every command but withholds one completion.
#[test]
fn timeout_at_each_stage_never_retires_or_reuses_queue() {
    use control::{AsyncTransport, ControlQueue, QueueError, QueueTransport};
    use core::cell::Cell;
    use damage::Damage;
    use flip::Flip;
    use flip_history::FlipHistory;
    use layout::{BufferLayout, PixelFormat};
    use protocol as wire;

    const COMMANDS: [u32; 5] = [
        wire::CMD_TRANSFER_TO_HOST_2D,
        wire::CMD_TRANSFER_TO_HOST_2D,
        wire::CMD_SET_SCANOUT,
        wire::CMD_RESOURCE_FLUSH,
        wire::CMD_RESOURCE_FLUSH,
    ];
    const MODE: (u32, u32) = (64, 32);
    const BUDGET: u64 = 5;

    #[derive(Default)]
    struct Device {
        issued: Cell<usize>,
        reply: Cell<Option<u64>>,
    }

    impl QueueTransport for &Device {
        fn submit(&mut self, _: &[u8], _: &mut [u8]) -> Result<usize, QueueError> {
            panic!("synchronous reuse of the busy control queue")
        }
    }

    impl AsyncTransport for &Device {
        fn publish(&mut self, req: &[u8], capacity: usize) -> Result<(), QueueError> {
            let i = self.issued.get();
            assert_eq!(capacity, wire::HEADER_BYTES);
            assert_eq!(u32::from_le_bytes(req[..4].try_into().unwrap()), COMMANDS[i]);
            assert_eq!(u64::from_le_bytes(req[8..16].try_into().unwrap()), i as u64 + 1);
            self.issued.set(i + 1);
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

    let layout = BufferLayout::new(MODE.0, MODE.1, 256, PixelFormat::B8G8R8X8Unorm).unwrap();
    for stalled in 1..=COMMANDS.len() {
        let device = Device::default();
        let mut queue = ControlQueue::new(&device);
        let mut previous = Damage::new();
        previous.add(1, 2, 3, 4, MODE.0, MODE.1);
        let mut history = FlipHistory::Available(previous);
        let mut dirty = Damage::new();
        dirty.add(60, 30, 4, 2, MODE.0, MODE.1);
        let submitted = dirty;
        let mut flight = None;
        let sent = history.submit(&mut dirty, MODE, |upload| {
            let rects = upload.rects().iter().map(|r| wire::Rect::new(r.x, r.y, r.width, r.height));
            let mut flip = Flip::prepare(3, layout, false, rects)?;
            flip.start(&mut queue, 0)?;
            flight = Some(flip);
            Ok::<_, QueueError>(())
        });
        assert_eq!(sent, Ok(true));
        assert!(dirty.is_empty());
        let mut flip = flight.unwrap();
        dirty.add(20, 8, 4, 3, MODE.0, MODE.1);
        let deferred = dirty;

        // Each successor gets a full budget, even after a slow predecessor.
        let mut now = 0;
        let mut poll = |history: &mut FlipHistory, at| {
            history.poll(|| flip.poll(&mut queue, at, BUDGET).map(|f| f.is_some()))
        };
        for n in 1..=stalled {
            assert_eq!(device.issued.get(), n);
            now += BUDGET - 1;
            if n < stalled {
                device.reply.set(Some(n as u64));
            }
            poll(&mut history, now).unwrap();
            assert!(history.pending());
        }
        assert_eq!(poll(&mut history, now + 1), Err(QueueError::Timeout), "fence {stalled}");
        device.reply.set(Some(stalled as u64));
        assert_eq!(poll(&mut history, now + 2), Err(QueueError::Transport));
        assert_eq!(device.reply.get(), Some(stalled as u64));
        let FlipHistory::InFlight(delta) = &history else { panic!("retired fence {stalled}") };
        assert_eq!(delta.rects(), submitted.rects());
        assert_eq!(history.submit(&mut dirty, MODE, |_| Err(())), Ok(false));
        assert_eq!(dirty.rects(), deferred.rects());
        assert_eq!(flip.start(&mut queue, now + 3), Err(QueueError::Busy));
        let rect = wire::Rect::new(0, 0, 1, 1);
        assert_eq!(queue.flush(3, rect), Err(QueueError::Busy));
        assert_eq!(queue.start_flush(3, rect), Err(QueueError::Busy));
        assert_eq!(device.issued.get(), stalled);
    }
}
