//! Bind a pair of GPU queues to the scanout count in device configuration.

use super::control::{ControlQueue, CursorQueue, QueueError, QueueTransport};
use super::protocol::{DisplayInfoSet, MAX_SCANOUTS};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GpuDeviceError {
    InvalidScanoutCount(usize),
    MissingCursorQueue,
    Queue(QueueError),
    ScanoutCountExceeded { reported: usize, configured: usize },
}

impl From<QueueError> for GpuDeviceError {
    fn from(value: QueueError) -> Self {
        Self::Queue(value)
    }
}

pub(crate) struct GpuDevice<C, U> {
    control: ControlQueue<C>,
    cursor: Option<CursorQueue<U>>,
    scanout_limit: usize,
}

impl<C: QueueTransport, U: QueueTransport> GpuDevice<C, U> {
    pub(crate) fn new(
        control: C,
        cursor: Option<U>,
        scanout_count: usize,
    ) -> Result<Self, GpuDeviceError> {
        if !(1..=MAX_SCANOUTS).contains(&scanout_count) {
            return Err(GpuDeviceError::InvalidScanoutCount(scanout_count));
        }
        Ok(Self {
            control: ControlQueue::new(control),
            cursor: cursor.map(CursorQueue::new),
            scanout_limit: scanout_count,
        })
    }

    pub(crate) fn cursor_queue_ready(&self) -> bool {
        self.cursor.is_some()
    }

    pub(crate) fn get_display_info(
        &mut self,
        response: &mut [u8],
    ) -> Result<DisplayInfoSet, GpuDeviceError> {
        let mut set = self.control.get_display_info(response)?;
        // The response contains 16 slots even when num_scanouts is 1.
        // An enabled slot outside the advertised range is inconsistent.
        for (index, entry) in set.entries.iter().enumerate().skip(self.scanout_limit) {
            if entry.enabled {
                return Err(GpuDeviceError::ScanoutCountExceeded {
                    reported: index + 1,
                    configured: self.scanout_limit,
                });
            }
        }
        set.count = self.scanout_limit;
        Ok(set)
    }

    pub(crate) fn control_queue_mut(&mut self) -> &mut ControlQueue<C> {
        &mut self.control
    }

    pub(crate) fn cursor_queue_mut(&mut self) -> Result<&mut CursorQueue<U>, GpuDeviceError> {
        self.cursor
            .as_mut()
            .ok_or(GpuDeviceError::MissingCursorQueue)
    }
}

#[cfg(test)]
mod tests {
    use super::super::protocol::DISPLAY_RESPONSE_BYTES;
    use super::*;

    struct Display(usize);

    impl QueueTransport for Display {
        fn submit(&mut self, req: &[u8], resp: &mut [u8]) -> Result<usize, QueueError> {
            assert_eq!(req.len(), 24);
            assert_eq!(&req[..4], &0x100u32.to_le_bytes());
            assert_eq!(resp.len(), 408);
            resp[..4].copy_from_slice(&0x1101u32.to_le_bytes());
            resp[4..16].copy_from_slice(&req[4..16]);
            let offset = 24 + self.0 * 24;
            resp[offset + 8..offset + 12].copy_from_slice(&1280u32.to_le_bytes());
            resp[offset + 12..offset + 16].copy_from_slice(&800u32.to_le_bytes());
            resp[offset + 16] = 1;
            Ok(resp.len())
        }
    }

    #[test]
    fn bounds_and_optional_cursor_queue() -> Result<(), GpuDeviceError> {
        for count in [0, 17] {
            assert!(
                matches!(GpuDevice::new(Display(0), Some(Display(0)), count),
                Err(GpuDeviceError::InvalidScanoutCount(n)) if n == count)
            );
        }
        let mut device = GpuDevice::new(Display(0), None::<Display>, 1)?;
        assert!(!device.cursor_queue_ready());
        assert!(matches!(
            device.cursor_queue_mut(),
            Err(GpuDeviceError::MissingCursorQueue)
        ));
        Ok(())
    }

    #[test]
    fn fixed_wire_length_does_not_override_num_scanouts() -> Result<(), GpuDeviceError> {
        let mut response = [0xff; DISPLAY_RESPONSE_BYTES];
        let mut device = GpuDevice::new(Display(0), Some(Display(0)), 1)?;
        assert!(device.cursor_queue_ready());
        let set = device.get_display_info(&mut response)?;
        assert_eq!(set.count, 1);
        assert!(set.entries[0].enabled);
        assert_eq!(set.entries[0].rect.width, 1280);
        let mut device = GpuDevice::new(Display(15), Some(Display(0)), 16)?;
        let set = device.get_display_info(&mut response)?;
        assert_eq!(set.count, 16);
        assert!(set.entries[15].enabled);
        assert!(!set.entries[0].enabled);
        let mut device = GpuDevice::new(Display(1), Some(Display(0)), 1)?;
        assert_eq!(
            device.get_display_info(&mut response),
            Err(GpuDeviceError::ScanoutCountExceeded {
                reported: 2,
                configured: 1
            })
        );
        Ok(())
    }
}
