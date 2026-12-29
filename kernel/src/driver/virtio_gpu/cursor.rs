//! G5/G6：64×64 ARGB 硬件光标资源与独立 cursorq（UPDATE_CURSOR / MOVE_CURSOR）。
//!
//! 光标资源固定 64×64×4 = 16 KiB（4 页，页数是 2 的幂）；位图形状与软件
//! 指针（`fbcon::draw_pointer` 的 10×16 箭头）同向，但硬件光标独立成 12×19
//! 轮廓 + 白芯，避免设备缩放限制。任何一步失败都由调用方回退软件指针。
#![forbid(unsafe_code)]

use super::gpu_proto::{self, Rect};
use super::transport::cursor_cmd;
use super::{Core, GpuError, State, CURSOR_BYTES, CURSOR_DIM, RES_CURSOR};
use core::sync::atomic::{AtomicU32, Ordering};

static UPDATES: AtomicU32 = AtomicU32::new(0);
static MOVES: AtomicU32 = AtomicU32::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CursorStats {
    pub id: u32,
    pub w: u32,
    pub h: u32,
    pub bytes: u32,
    pub updates: u32,
    pub moves: u32,
}

#[allow(dead_code)]
pub(super) struct CursorRes {
    pub dma: crate::driver::DmaHandle,
    pub bus: u64,
    pub w: u32,
    pub h: u32,
}

/// 箭头轮廓每行从左起连续像素数（12×19）。
const ARROW_ROWS: [u8; 19] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 11, 10, 8, 6, 5, 4, 3];

fn arrow_mask(x: u32, y: u32) -> bool {
    let Some(&len) = ARROW_ROWS.get(y as usize) else { return false };
    x < u32::from(len)
}

/// 光标像素：0xAARRGGBB（小端写内存即 B,G,R,A）。
pub fn arrow_pixel(x: u32, y: u32) -> u32 {
    if !arrow_mask(x, y) {
        return 0;
    }
    let border = x == 0
        || !arrow_mask(x - 1, y)
        || !arrow_mask(x + 1, y)
        || y == 0
        || !arrow_mask(x, y - 1)
        || !arrow_mask(x, y + 1);
    if border {
        0xFF00_0000
    } else {
        0xFFFF_FFFF
    }
}

impl Core {
    fn fill_cursor_backing(&self, dma: crate::driver::DmaHandle) -> Result<(), GpuError> {
        let mut row = [0u8; (CURSOR_DIM as usize) * 4];
        let mut y = 0u32;
        while y < CURSOR_DIM {
            let mut x = 0u32;
            while x < CURSOR_DIM {
                let b = arrow_pixel(x, y).to_le_bytes();
                let i = x as usize * 4;
                row[i..i + 4].copy_from_slice(&b);
                x += 1;
            }
            self.ctx.dma_copy_in(dma, y as usize * CURSOR_DIM as usize * 4, &row).map_err(GpuError::Ctx)?;
            y += 1;
        }
        Ok(())
    }

    pub fn ensure_cursor_impl(&self, x: u32, y: u32) -> Result<CursorStats, GpuError> {
        {
            let mut st = self.state.lock();
            if st.get().cursor.is_some() {
                return self.cursor_send_update_locked(st, x, y);
            }
        }
        let dma = self.ctx.alloc_dma(CURSOR_BYTES)?;
        let bus = match self.ctx.bus_addr(dma) {
            Ok(b) => b,
            Err(e) => {
                let _ = self.ctx.release_dma(dma);
                return Err(GpuError::Ctx(e));
            }
        };
        if let Err(e) = self.fill_cursor_backing(dma) {
            let _ = self.ctx.release_dma(dma);
            return Err(e);
        }
        let mut st = self.state.lock();
        if st.get().cursor.is_some() {
            return self.cursor_send_update_locked(st, x, y);
        }
        let mut req = [0u8; gpu_proto::SMALL_REQ];
        let n = gpu_proto::resource_create_2d(&mut req, RES_CURSOR, gpu_proto::FORMAT_B8G8R8A8_UNORM, CURSOR_DIM, CURSOR_DIM)
            .ok_or(GpuError::BadCommand)?;
        if let Err(e) = self.nodata(st.get(), &req[..n]) {
            drop(st);
            let _ = self.ctx.release_dma(dma);
            return Err(e);
        }
        let n = gpu_proto::resource_attach_backing(&mut req, RES_CURSOR, bus, CURSOR_BYTES as u32).ok_or(GpuError::BadCommand)?;
        if let Err(e) = self.nodata(st.get(), &req[..n]) {
            let _ = gpu_proto::resource_detach_backing(&mut req, RES_CURSOR)
                .ok_or(GpuError::BadCommand)
                .and_then(|n| self.nodata(st.get(), &req[..n]));
            drop(st);
            let _ = self.ctx.release_dma(dma);
            return Err(e);
        }
        st.get().cursor = Some(CursorRes { dma, bus, w: CURSOR_DIM, h: CURSOR_DIM });
        self.cursor_send_update_locked(st, x, y)
    }

    fn cursor_send_update_locked(
        &self,
        mut st: crate::sync::OpenGuard<'_, State>,
        x: u32,
        y: u32,
    ) -> Result<CursorStats, GpuError> {
        let mut req = [0u8; gpu_proto::SMALL_REQ];
        let n = gpu_proto::update_cursor(&mut req, x, y, 0, 0, RES_CURSOR).ok_or(GpuError::BadCommand)?;
        cursor_cmd(&self.ctx, &self.link, self.cmd, &mut st.get().cursor_q, &req[..n])?;
        let u = UPDATES.fetch_add(1, Ordering::Relaxed) + 1;
        st.get().cursor_visible = true;
        Ok(CursorStats { id: RES_CURSOR, w: CURSOR_DIM, h: CURSOR_DIM, bytes: CURSOR_BYTES as u32, updates: u, moves: MOVES.load(Ordering::Relaxed) })
    }

    pub fn move_cursor_impl(&self, x: u32, y: u32) -> Result<CursorStats, GpuError> {
        let mut st = self.state.lock();
        if st.get().cursor.is_none() || !st.get().cursor_visible {
            return Err(GpuError::NotReady);
        }
        let mut req = [0u8; gpu_proto::SMALL_REQ];
        let n = gpu_proto::move_cursor(&mut req, x, y).ok_or(GpuError::BadCommand)?;
        cursor_cmd(&self.ctx, &self.link, self.cmd, &mut st.get().cursor_q, &req[..n])?;
        let m = MOVES.fetch_add(1, Ordering::Relaxed) + 1;
        Ok(CursorStats { id: RES_CURSOR, w: CURSOR_DIM, h: CURSOR_DIM, bytes: CURSOR_BYTES as u32, updates: UPDATES.load(Ordering::Relaxed), moves: m })
    }

    pub fn hide_cursor_impl(&self) -> Result<(), GpuError> {
        let mut st = self.state.lock();
        let mut req = [0u8; gpu_proto::SMALL_REQ];
        // UPDATE_CURSOR(resource_id=0) 隐藏设备光标；位置保持当前，不再引用资源。
        let n = gpu_proto::update_cursor(&mut req, 0, 0, 0, 0, 0).ok_or(GpuError::BadCommand)?;
        cursor_cmd(&self.ctx, &self.link, self.cmd, &mut st.get().cursor_q, &req[..n])?;
        st.get().cursor_visible = false;
        Ok(())
    }
}

pub fn ensure_cursor(x: u32, y: u32) -> Result<CursorStats, GpuError> {
    super::CORE.get().ok_or(GpuError::NotReady)?.ensure_cursor_impl(x, y)
}

pub fn move_cursor(x: u32, y: u32) -> Result<CursorStats, GpuError> {
    super::CORE.get().ok_or(GpuError::NotReady)?.move_cursor_impl(x, y)
}

pub fn hide_cursor() -> Result<(), GpuError> {
    super::CORE.get().ok_or(GpuError::NotReady)?.hide_cursor_impl()
}

pub fn stats() -> Option<CursorStats> {
    let c = super::CORE.get()?;
    let mut st = c.state.lock();
    if st.get().cursor.is_none() || !st.get().cursor_visible {
        return None;
    }
    Some(CursorStats {
        id: RES_CURSOR,
        w: CURSOR_DIM,
        h: CURSOR_DIM,
        bytes: CURSOR_BYTES as u32,
        updates: UPDATES.load(Ordering::Relaxed),
        moves: MOVES.load(Ordering::Relaxed),
    })
}

pub fn cursor_bounds() -> Rect {
    Rect::new(0, 0, CURSOR_DIM, CURSOR_DIM)
}