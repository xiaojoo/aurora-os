//! G3：2D 资源、backing、TRANSFER_TO_HOST_2D 与 RESOURCE_FLUSH。
#![forbid(unsafe_code)]

use super::gpu_proto::{self, Rect};
use super::{Core, GpuError, PrimaryRes, BACKING_BYTES, RES_PRIMARY};
use crate::driver::virtio_gpu::transport::control_cmd;
use crate::mm::PAGE;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrimaryInfo {
    pub id: u32,
    pub w: u32,
    pub h: u32,
    pub stride: u32,
    pub bytes: u32,
    pub bus: u64,
    pub backing_pages: u32,
}

impl PrimaryInfo {
    pub fn row_off(&self, x: u32, y: u32) -> Option<usize> {
        if x >= self.w || y >= self.h {
            return None;
        }
        let off = u64::from(y) * u64::from(self.stride) + u64::from(x) * 4;
        usize::try_from(off).ok()
    }
}

impl Core {
    fn primary_info_of(&self, r: &PrimaryRes) -> PrimaryInfo {
        PrimaryInfo {
            id: RES_PRIMARY,
            w: r.w,
            h: r.h,
            stride: r.stride,
            bytes: r.stride * r.h,
            bus: r.bus,
            backing_pages: (BACKING_BYTES / PAGE) as u32,
        }
    }

    pub fn ensure_primary_impl(&self) -> Result<PrimaryInfo, GpuError> {
        {
            let mut st = self.state.lock();
            if let Some(r) = st.get().primary.as_ref() {
                return Ok(self.primary_info_of(r));
            }
        }
        let w = self.info.screen_w;
        let h = self.info.screen_h;
        if w == 0 || h == 0 || u64::from(w) * u64::from(h) * 4 > BACKING_BYTES as u64 {
            return Err(GpuError::ModeTooLarge { w, h });
        }
        // 分配必须在锁外做：alloc_dma 内部走 PMM/VMM 与台账；虽然 rank 4 可嵌套，
        // 但把可能失败的分配夹在命令序列中间会让清理分支更难证明。
        let dma = self.ctx.alloc_dma(BACKING_BYTES)?;
        let bus = match self.ctx.bus_addr(dma) {
            Ok(b) => b,
            Err(e) => {
                let _ = self.ctx.release_dma(dma);
                return Err(GpuError::Ctx(e));
            }
        };
        let stride = w * 4;
        let len = stride * h;
        let mut st = self.state.lock();
        if let Some(r) = st.get().primary.as_ref() {
            let info = self.primary_info_of(r);
            drop(st);
            let _ = self.ctx.release_dma(dma);
            return Ok(info);
        }
        let mut req = [0u8; gpu_proto::SMALL_REQ];
        let n = gpu_proto::resource_create_2d(&mut req, RES_PRIMARY, gpu_proto::FORMAT_B8G8R8A8_UNORM, w, h)
            .ok_or(GpuError::BadCommand)?;
        if let Err(e) = self.nodata(st.get(), &req[..n]) {
            drop(st);
            let _ = self.ctx.release_dma(dma);
            return Err(e);
        }
        let n = gpu_proto::resource_attach_backing(&mut req, RES_PRIMARY, bus, len).ok_or(GpuError::BadCommand)?;
        if let Err(e) = self.nodata(st.get(), &req[..n]) {
            // 资源已建但 backing 没挂上：先 DETACH 再交还 DMA，避免设备侧留悬挂 resource。
            let _ = gpu_proto::resource_detach_backing(&mut req, RES_PRIMARY)
                .ok_or(GpuError::BadCommand)
                .and_then(|n| self.nodata(st.get(), &req[..n]));
            drop(st);
            let _ = self.ctx.release_dma(dma);
            return Err(e);
        }
        let r = PrimaryRes { dma, bus, w, h, stride };
        let info = self.primary_info_of(&r);
        st.get().primary = Some(r);
        Ok(info)
    }

    fn present_impl<F: Fn(u32, u32) -> u32>(&self, rect: Rect, f: F, flush: bool) -> Result<Rect, GpuError> {
        let Some(c) = gpu_proto::clip_rect(self.info.screen_w, self.info.screen_h, rect) else {
            return Ok(Rect::new(0, 0, 0, 0));
        };
        let _ = self.ensure_primary_impl()?;
        let mut st = self.state.lock();
        let Some(r) = st.get().primary.as_ref().copied() else {
            return Err(GpuError::NotReady);
        };
        let mut row = [0u8; 256 * 4];
        let mut y = c.y;
        while y < c.y + c.h {
            let mut x = c.x;
            while x < c.x + c.w {
                let n = (c.x + c.w - x).min(256) as usize;
                let mut i = 0usize;
                while i < n {
                    let px = f(x + i as u32, y);
                    let b = px.to_le_bytes();
                    row[i * 4] = b[0];
                    row[i * 4 + 1] = b[1];
                    row[i * 4 + 2] = b[2];
                    row[i * 4 + 3] = b[3];
                    i += 1;
                }
                let off = y as usize * r.stride as usize + x as usize * 4;
                self.ctx.dma_copy_in(r.dma, off, &row[..n * 4]).map_err(GpuError::Ctx)?;
                x += n as u32;
            }
            y += 1;
        }
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        if flush {
            self.transfer_locked(st.get(), &r, c)?;
        }
        Ok(c)
    }

    fn transfer_locked(&self, st: &mut super::State, r: &PrimaryRes, c: Rect) -> Result<(), GpuError> {
        // **offset 是矩形左上角在 backing 里的字节偏移**，不是 0：QEMU 按
        // `offset + y*stride + x*4` 取源。局部 rect 仍传 0 时，宿主截图会把
        // 左上角红色复制进中心（ADR-907 由 QMP 第二台仪器当场抓到）。
        let off = u64::from(c.y) * u64::from(r.stride) + u64::from(c.x) * 4;
        let _ = st; // state 由外层 guard 持有；这里只发命令，避免二次取锁。
        let mut req = [0u8; gpu_proto::SMALL_REQ];
        let n = gpu_proto::transfer_to_host_2d(&mut req, RES_PRIMARY, c, off).ok_or(GpuError::BadCommand)?;
        self.nodata_with_guard(st, &req[..n])?;
        let n = gpu_proto::resource_flush(&mut req, RES_PRIMARY, c).ok_or(GpuError::BadCommand)?;
        self.nodata_with_guard(st, &req[..n])?;
        Ok(())
    }

    fn nodata_with_guard(&self, st: &mut super::State, req: &[u8]) -> Result<(), GpuError> {
        let mut resp = [0u8; gpu_proto::HDR_BYTES];
        let ty = control_cmd(&self.ctx, &self.link, self.cmd, &mut st.ctrl_q, req, &mut resp)?;
        if ty == gpu_proto::RESP_OK_NODATA {
            Ok(())
        } else {
            Err(GpuError::DeviceResp(ty))
        }
    }
}

/// M3：确保主扫描资源已创建并挂好 4 MiB backing（幂等）。
pub fn ensure_primary() -> Result<PrimaryInfo, GpuError> {
    super::CORE.get().ok_or(GpuError::NotReady)?.ensure_primary_impl()
}

/// 写一块矩形像素到 backing 并 `TRANSFER_TO_HOST_2D + RESOURCE_FLUSH`。
/// 返回实际裁剪后的矩形；完全在屏幕外或零面积时返回零矩形且不发命令。
pub fn present_rect_with<F: Fn(u32, u32) -> u32>(rect: Rect, f: F) -> Result<Rect, GpuError> {
    super::CORE.get().ok_or(GpuError::NotReady)?.present_impl(rect, f, true)
}

/// 只写 backing 不传输（M3 负样本：不 flush 则宿主机看不到）。
pub fn write_rect_with<F: Fn(u32, u32) -> u32>(rect: Rect, f: F) -> Result<Rect, GpuError> {
    super::CORE.get().ok_or(GpuError::NotReady)?.present_impl(rect, f, false)
}

/// 把屏幕区域 `rect` 设为 scanout 0 的扫描源；`rect` 按主模式 `(0,0,w,h)`。
pub fn set_scanout_full(visible: Rect) -> Result<(), GpuError> {
    let c = super::CORE.get().ok_or(GpuError::NotReady)?;
    let _ = c.ensure_primary_impl()?;
    let mut st = c.state.lock();
    let mut req = [0u8; gpu_proto::SMALL_REQ];
    let n = gpu_proto::set_scanout(&mut req, 0, RES_PRIMARY, visible).ok_or(GpuError::BadCommand)?;
    c.nodata_with_guard(st.get(), &req[..n])
}

/// 只发 `TRANSFER_TO_HOST_2D + RESOURCE_FLUSH`，不重写像素。
pub fn flush_rect(rect: Rect) -> Result<Rect, GpuError> {
    let c = super::CORE.get().ok_or(GpuError::NotReady)?;
    let Some(cl) = gpu_proto::clip_rect(c.info.screen_w, c.info.screen_h, rect) else {
        return Ok(Rect::new(0, 0, 0, 0));
    };
    let mut st = c.state.lock();
    let Some(r) = st.get().primary.as_ref().copied() else {
        return Err(GpuError::NotReady);
    };
    c.transfer_locked(st.get(), &r, cl)?;
    Ok(cl)
}

/// 拆掉主资源（负样本/重初始化用）。失败也会把局部状态与 DMA 还回去。
pub fn release_primary() -> Result<(), GpuError> {
    let c = super::CORE.get().ok_or(GpuError::NotReady)?;
    let taken = {
        let mut st = c.state.lock();
        let taken = st.get().primary.take();
        if taken.is_some() {
            let mut req = [0u8; gpu_proto::SMALL_REQ];
            if let Some(n) = gpu_proto::resource_detach_backing(&mut req, RES_PRIMARY) {
                let _ = c.nodata_with_guard(st.get(), &req[..n]);
            }
        }
        taken
    };
    if let Some(r) = taken {
        c.ctx.release_dma(r.dma).map_err(GpuError::Ctx)?;
    }
    Ok(())
}