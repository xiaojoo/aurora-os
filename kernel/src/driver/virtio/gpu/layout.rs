//! GPU/display buffer geometry and bounded row copies.
//!
//! This module deliberately contains no device access.  It turns a display
//! mode into checked byte ranges so a backend can use the same arithmetic for
//! framebuffer and VirtIO-GPU resources.

#![forbid(unsafe_code)]

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelFormat {
    /// 32-bit little-endian XRGB8888 as used by the first VirtIO-GPU path.
    B8G8R8X8Unorm,
}

impl PixelFormat {
    pub const fn bytes_per_pixel(self) -> u32 {
        match self {
            Self::B8G8R8X8Unorm => 4,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BufferLayout {
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub size: usize,
    pub format: PixelFormat,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BufferError {
    ZeroExtent,
    StrideTooSmall { stride: u32, minimum: u32 },
    SizeOverflow,
    SourceTooShort { have: usize, need: usize },
    DestinationTooShort { have: usize, need: usize },
    RowOutOfBounds { row: u32, height: u32 },
}

impl BufferLayout {
    pub fn new(width: u32, height: u32, stride: u32, format: PixelFormat) -> Result<Self, BufferError> {
        if width == 0 || height == 0 {
            return Err(BufferError::ZeroExtent);
        }
        let minimum = width
            .checked_mul(format.bytes_per_pixel())
            .ok_or(BufferError::SizeOverflow)?;
        if stride < minimum {
            return Err(BufferError::StrideTooSmall { stride, minimum });
        }
        let size = usize::try_from(u64::from(stride) * u64::from(height))
            .map_err(|_| BufferError::SizeOverflow)?;
        Ok(Self { width, height, stride, size, format })
    }

    pub const fn row_bytes(self) -> u32 {
        self.width * self.format.bytes_per_pixel()
    }

    /// The allocation is rounded up, the device-visible payload is not.
    pub fn dma_size(self, page: usize) -> Option<usize> {
        if !page.is_power_of_two() {
            return None;
        }
        self.size.div_ceil(page).checked_next_power_of_two()?.checked_mul(page)
    }

    pub fn rect_offset(self, x: u32, y: u32, width: u32, height: u32) -> Option<usize> {
        if width == 0 || height == 0 || x.checked_add(width)? > self.width
            || y.checked_add(height)? > self.height
        {
            return None;
        }
        let row = self.row_range(y).ok()?;
        row.start.checked_add((x * self.format.bytes_per_pixel()) as usize)
    }

    pub fn row_range(self, row: u32) -> Result<core::ops::Range<usize>, BufferError> {
        if row >= self.height {
            return Err(BufferError::RowOutOfBounds { row, height: self.height });
        }
        let start = usize::try_from(u64::from(row) * u64::from(self.stride))
            .map_err(|_| BufferError::SizeOverflow)?;
        Ok(start..start + self.stride as usize)
    }

    /// Copy complete rows while validating both backing buffers and the row range.
    pub fn copy_rows(
        self,
        src: &[u8],
        dst: &mut [u8],
        first_row: u32,
        row_count: u32,
    ) -> Result<usize, BufferError> {
        let end_row = first_row.checked_add(row_count).ok_or(BufferError::SizeOverflow)?;
        if end_row > self.height {
            return Err(BufferError::RowOutOfBounds { row: end_row, height: self.height });
        }
        let start = usize::try_from(u64::from(first_row) * u64::from(self.stride))
            .map_err(|_| BufferError::SizeOverflow)?;
        let bytes = usize::try_from(u64::from(row_count) * u64::from(self.stride))
            .map_err(|_| BufferError::SizeOverflow)?;
        let end = start.checked_add(bytes).ok_or(BufferError::SizeOverflow)?;
        if src.len() < end {
            return Err(BufferError::SourceTooShort { have: src.len(), need: end });
        }
        if dst.len() < end {
            return Err(BufferError::DestinationTooShort { have: dst.len(), need: end });
        }
        dst[start..end].copy_from_slice(&src[start..end]);
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn geometry_and_order() {
        let layout = BufferLayout::new(1280, 800, 5120, PixelFormat::B8G8R8X8Unorm).unwrap();
        assert_eq!(layout.size, 1000 * 4096);
        assert_eq!(layout.dma_size(4096), Some(1024 * 4096));
        assert_eq!(layout.dma_size(0), None);
        assert_eq!(layout.rect_offset(1279, 799, 1, 1), Some(layout.size - 4));
        assert_eq!(layout.rect_offset(1, 1, u32::MAX, 1), None);
        assert_eq!(layout.rect_offset(1280, 799, 1, 1), None);
        assert_eq!(layout.rect_offset(20, 799, 0, 1), None);
        assert_eq!(layout.rect_offset(20, 799, 1, 2), None);
        assert!(BufferLayout::new(1280, 800, 5119, layout.format).is_err());
    }
}
