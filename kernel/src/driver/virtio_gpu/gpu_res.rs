//! G3：2D 资源、backing、TRANSFER_TO_HOST_2D 与 RESOURCE_FLUSH。
#![forbid(unsafe_code)]

use super::gpu_proto::{self, Rect};
use super::{Core, GpuError, PrimaryRes, BACKING_BYTES, RES_PRIMARY};
use crate::driver::DmaHandle;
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
        // ADR-908：产品路径必须自己把主资源绑到 scanout 0；只做 FLUSH 不 SET_SCANOUT
        // 时 QEMU 扫描端没有绑定源，桌面截屏会是全黑（G5 端到端抓到）。
        let full = Rect::new(0, 0, w, h);
        let n = gpu_proto::set_scanout(&mut req, 0, RES_PRIMARY, full).ok_or(GpuError::BadCommand)?;
        if let Err(e) = self.nodata(st.get(), &req[..n]) {
            let _ = gpu_proto::resource_detach_backing(&mut req, RES_PRIMARY)
                .ok_or(GpuError::BadCommand)
                .and_then(|n| self.nodata(st.get(), &req[..n]));
            let _ = gpu_proto::resource_unref(&mut req, RES_PRIMARY)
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

/// G3 定长资源表容量（ADR-906）。8 个槽足以覆盖主资源之外的临时创建/释放循环与隔离态。
pub const MAX_GPU_RESOURCES: usize = 8;
const RESOURCE_ID_BASE: u32 = 0x100;

/// 资源生命周期状态机：Free → Created → BackingAttached → Ready ⇄ InFlight；
/// Ready/InFlight/Created → Retired（正常释放）或 Quarantined（设备错误/超时，保留 DMA）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResourceState {
    Free,
    Created,
    BackingAttached,
    Ready,
    InFlight,
    Retired,
    Quarantined,
}

impl ResourceState {
    pub fn name(self) -> &'static str {
        match self {
            ResourceState::Free => "Free",
            ResourceState::Created => "Created",
            ResourceState::BackingAttached => "BackingAttached",
            ResourceState::Ready => "Ready",
            ResourceState::InFlight => "InFlight",
            ResourceState::Retired => "Retired",
            ResourceState::Quarantined => "Quarantined",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResourceHandle {
    pub id: u32,
    pub generation: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResourceInfo {
    pub handle: ResourceHandle,
    pub state: ResourceState,
    pub w: u32,
    pub h: u32,
    pub stride: u32,
    pub bytes: u32,
    pub bus: u64,
    pub pages: u32,
    pub dma_kept: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResourceStats {
    pub live: u32,
    pub quarantined: u32,
    pub max_generation: u32,
}

#[derive(Clone, Copy)]
struct ResourceSlot {
    id: u32,
    dev_id: u32,
    generation: u32,
    state: ResourceState,
    w: u32,
    h: u32,
    stride: u32,
    bytes: u32,
    pages: u32,
    bus: u64,
    dma: Option<DmaHandle>,
}

impl ResourceSlot {
    const fn new() -> Self {
        Self { id: 0, dev_id: 0, generation: 0, state: ResourceState::Free, w: 0, h: 0, stride: 0, bytes: 0, pages: 0, bus: 0, dma: None }
    }
    fn info(&self) -> ResourceInfo {
        ResourceInfo {
            handle: ResourceHandle { id: self.id, generation: self.generation },
            state: self.state, w: self.w, h: self.h, stride: self.stride,
            bytes: self.bytes, bus: self.bus, pages: self.pages, dma_kept: self.dma.is_some(),
        }
    }
}

/// G3：定长资源表 + 代次。所有公开操作必须先按 (id, generation) 查表；
/// 已释放槽被复用后 generation 递增，旧句柄以 `StaleGeneration` 拒绝。
pub struct ResourceTable {
    slots: [ResourceSlot; MAX_GPU_RESOURCES],
    next_dev_id: u32,
}

impl ResourceTable {
    pub const fn new() -> Self {
        Self { slots: [ResourceSlot::new(); MAX_GPU_RESOURCES], next_dev_id: RESOURCE_ID_BASE }
    }

    fn slot_idx(&self, h: ResourceHandle) -> Result<usize, GpuError> {
        let mut i = 0usize;
        while i < MAX_GPU_RESOURCES {
            let sl = &self.slots[i];
            if sl.id == h.id && sl.state != ResourceState::Free && sl.state != ResourceState::Retired {
                if sl.generation != h.generation {
                    return Err(GpuError::StaleGeneration);
                }
                return Ok(i);
            }
            i += 1;
        }
        Err(GpuError::InvalidResource)
    }

    fn alloc(&mut self, w: u32, h: u32, stride: u32, bytes: u32, pages: u32, bus: u64, dma: DmaHandle) -> Result<ResourceHandle, GpuError> {
        let mut i = 0usize;
        while i < MAX_GPU_RESOURCES {
            let st = self.slots[i].state;
            if st == ResourceState::Free || st == ResourceState::Retired {
                let gen = if st == ResourceState::Retired {
                    self.slots[i].generation.wrapping_add(1).max(1)
                } else { 1 };
                let id = RESOURCE_ID_BASE + i as u32;
                let dev_id = self.next_dev_id;
                self.next_dev_id = self.next_dev_id.wrapping_add(1);
                self.slots[i] = ResourceSlot {
                    id, dev_id, generation: gen, state: ResourceState::Created,
                    w, h, stride, bytes, pages, bus, dma: Some(dma),
                };
                return Ok(ResourceHandle { id, generation: gen });
            }
            i += 1;
        }
        Err(GpuError::ResourceTableFull)
    }

    fn transition(&mut self, h: ResourceHandle, from: ResourceState, to: ResourceState) -> Result<(), GpuError> {
        let i = self.slot_idx(h)?;
        if self.slots[i].state != from {
            return Err(GpuError::ResourceStateInvalid);
        }
        self.slots[i].state = to;
        Ok(())
    }

    fn quarantine(&mut self, h: ResourceHandle) -> Result<(), GpuError> {
        let i = self.slot_idx(h)?;
        match self.slots[i].state {
            ResourceState::Created | ResourceState::BackingAttached | ResourceState::Ready
            | ResourceState::InFlight => {
                self.slots[i].state = ResourceState::Quarantined;
                Ok(())
            }
            _ => Err(GpuError::ResourceStateInvalid),
        }
    }

    fn retire(&mut self, h: ResourceHandle, allow_quarantined: bool) -> Result<Option<DmaHandle>, GpuError> {
        let i = self.slot_idx(h)?;
        let ok = match self.slots[i].state {
            ResourceState::Ready | ResourceState::BackingAttached => true,
            ResourceState::Quarantined => allow_quarantined,
            _ => false,
        };
        if !ok {
            return Err(GpuError::ResourceStateInvalid);
        }
        self.slots[i].state = ResourceState::Retired;
        let dma = self.slots[i].dma.take();
        self.slots[i].bus = 0;
        Ok(dma)
    }

    fn stats(&self) -> ResourceStats {
        let mut live = 0u32;
        let mut quarantined = 0u32;
        let mut max_generation = 0u32;
        for sl in self.slots.iter() {
            if sl.generation > max_generation {
                max_generation = sl.generation;
            }
            match sl.state {
                ResourceState::Free | ResourceState::Retired => {}
                ResourceState::Quarantined => {
                    live += 1;
                    quarantined += 1;
                }
                _ => live += 1,
            }
        }
        ResourceStats { live, quarantined, max_generation }
    }
}

impl Core {
    fn dev_id_of(&self, st: &super::State, h: ResourceHandle) -> Result<u32, GpuError> {
        let i = st.resources.slot_idx(h)?;
        Ok(st.resources.slots[i].dev_id)
    }

    fn info_of(&self, st: &super::State, h: ResourceHandle) -> Result<ResourceInfo, GpuError> {
        let i = st.resources.slot_idx(h)?;
        Ok(st.resources.slots[i].info())
    }

    fn quarantine_if_err<T>(&self, st: &mut super::State, h: ResourceHandle, r: Result<T, GpuError>) -> Result<T, GpuError> {
        match r {
            Ok(v) => Ok(v),
            Err(e) => {
                let _ = st.resources.quarantine(h);
                Err(e)
            }
        }
    }
}

/// 创建一块通用 2D 资源：CREATE_2D → ATTACH_BACKING，状态 Created → BackingAttached → Ready。
/// DMA 页数按像素字节向上取整到 2 的幂，满足 `DriverCtx::alloc_dma` 契约。
pub fn create_resource(w: u32, h: u32) -> Result<ResourceInfo, GpuError> {
    let c = super::CORE.get().ok_or(GpuError::NotReady)?;
    if w == 0 || h == 0 {
        return Err(GpuError::BadMode { w, h });
    }
    let stride = w.checked_mul(4).ok_or(GpuError::BadMode { w, h })?;
    let bytes = stride.checked_mul(h).ok_or(GpuError::BadMode { w, h })?;
    if bytes as usize > BACKING_BYTES {
        return Err(GpuError::ModeTooLarge { w, h });
    }
    let need_pages = (bytes as usize).div_ceil(PAGE);
    let pages = need_pages.next_power_of_two();
    let alloc_bytes = pages * PAGE;
    let dma = c.ctx.alloc_dma(alloc_bytes)?;
    let bus = match c.ctx.bus_addr(dma) {
        Ok(b) => b,
        Err(e) => {
            let _ = c.ctx.release_dma(dma);
            return Err(GpuError::Ctx(e));
        }
    };
    let mut st = c.state.lock();
    let handle = match st.get().resources.alloc(w, h, stride, bytes, pages as u32, bus, dma) {
        Ok(h) => h,
        Err(e) => {
            drop(st);
            let _ = c.ctx.release_dma(dma);
            return Err(e);
        }
    };
    let dev_id = c.dev_id_of(st.get(), handle)?;
    let mut req = [0u8; gpu_proto::SMALL_REQ];
    let n = gpu_proto::resource_create_2d(&mut req, dev_id, gpu_proto::FORMAT_B8G8R8A8_UNORM, w, h)
        .ok_or(GpuError::BadCommand)?;
    let r = c.nodata_with_guard(st.get(), &req[..n]);
    if let Err(e) = r {
        crate::log_info!("virtio-gpu(resource): create_2d dev_id={:#x} err={:?}", dev_id, e);
        let _ = c.quarantine_if_err(st.get(), handle, Err::<(), GpuError>(e));
        return Err(e);
    }
    if let Err(e) = st.get().resources.transition(handle, ResourceState::Created, ResourceState::BackingAttached) {
        return Err(e);
    }
    let n = gpu_proto::resource_attach_backing(&mut req, dev_id, bus, bytes).ok_or(GpuError::BadCommand)?;
    let r = c.nodata_with_guard(st.get(), &req[..n]);
    if let Err(e) = r {
        crate::log_info!("virtio-gpu(resource): attach dev_id={:#x} err={:?}", dev_id, e);
        let _ = c.quarantine_if_err(st.get(), handle, Err::<(), GpuError>(e));
        return Err(e);
    }
    st.get().resources.transition(handle, ResourceState::BackingAttached, ResourceState::Ready)?;
    c.info_of(st.get(), handle)
}

/// 在通用资源上执行 `TRANSFER_TO_HOST_2D + RESOURCE_FLUSH`，验证 Ready ⇄ InFlight 状态机。
pub fn resource_flush(handle: ResourceHandle, rect: Rect) -> Result<Rect, GpuError> {
    let c = super::CORE.get().ok_or(GpuError::NotReady)?;
    let mut st = c.state.lock();
    let Some(cl) = gpu_proto::clip_rect(c.info.screen_w, c.info.screen_h, rect) else {
        return Ok(Rect::new(0, 0, 0, 0));
    };
    let (bytes, stride, dev_id) = {
        let i = st.get().resources.slot_idx(handle)?;
        (st.get().resources.slots[i].bytes, st.get().resources.slots[i].stride, st.get().resources.slots[i].dev_id)
    };
    if u64::from(cl.y + cl.h) * u64::from(stride) > u64::from(bytes) {
        return Err(GpuError::ResourceStateInvalid);
    }
    st.get().resources.transition(handle, ResourceState::Ready, ResourceState::InFlight)?;
    let off = u64::from(cl.y) * u64::from(stride) + u64::from(cl.x) * 4;
    let mut req = [0u8; gpu_proto::SMALL_REQ];
    let n = gpu_proto::transfer_to_host_2d(&mut req, dev_id, cl, off).ok_or(GpuError::BadCommand)?;
    let r = c.nodata_with_guard(st.get(), &req[..n]);
    if let Err(e) = c.quarantine_if_err(st.get(), handle, r) { return Err(e); }
    let n = gpu_proto::resource_flush(&mut req, dev_id, cl).ok_or(GpuError::BadCommand)?;
    let r = c.nodata_with_guard(st.get(), &req[..n]);
    if let Err(e) = c.quarantine_if_err(st.get(), handle, r) { return Err(e); }
    st.get().resources.transition(handle, ResourceState::InFlight, ResourceState::Ready)?;
    Ok(cl)
}

/// 正常释放：DETACH_BACKING → RESOURCE_UNREF → 归还 DMA → Retired（保留代次）。
/// 任一设备命令失败都把资源标成 Quarantined 并保留 DMA，绝不提前归还。
pub fn release_resource(handle: ResourceHandle) -> Result<(), GpuError> {
    let c = super::CORE.get().ok_or(GpuError::NotReady)?;
    let dma = {
        let mut st = c.state.lock();
        let dev_id = c.dev_id_of(st.get(), handle)?;
        let mut req = [0u8; gpu_proto::SMALL_REQ];
        let n = gpu_proto::resource_detach_backing(&mut req, dev_id).ok_or(GpuError::BadCommand)?;
        let r = c.nodata_with_guard(st.get(), &req[..n]);
        if let Err(e) = c.quarantine_if_err(st.get(), handle, r) { return Err(e); }
        let n = gpu_proto::resource_unref(&mut req, dev_id).ok_or(GpuError::BadCommand)?;
        let r = c.nodata_with_guard(st.get(), &req[..n]);
        if let Err(e) = c.quarantine_if_err(st.get(), handle, r) { return Err(e); }
        st.get().resources.retire(handle, false)?
    };
    if let Some(d) = dma {
        c.ctx.release_dma(d).map_err(GpuError::Ctx)?;
    }
    Ok(())
}

/// 把资源标成 Quarantined 并保留 DMA（设备错误/超时路径；kdump 式隔离不提前释放）。
pub fn quarantine_resource(handle: ResourceHandle) -> Result<ResourceInfo, GpuError> {
    let c = super::CORE.get().ok_or(GpuError::NotReady)?;
    let mut st = c.state.lock();
    st.get().resources.quarantine(handle)?;
    c.info_of(st.get(), handle)
}

/// 运维/测试清理：仅允许从 Quarantined 释放，先 best-effort UNREF 再归还 DMA。
pub fn release_quarantined(handle: ResourceHandle) -> Result<(), GpuError> {
    let c = super::CORE.get().ok_or(GpuError::NotReady)?;
    let dma = {
        let mut st = c.state.lock();
        let i = st.get().resources.slot_idx(handle)?;
        if st.get().resources.slots[i].state != ResourceState::Quarantined {
            return Err(GpuError::ResourceStateInvalid);
        }
        let dev_id = st.get().resources.slots[i].dev_id;
        let mut req = [0u8; gpu_proto::SMALL_REQ];
        if let Some(n) = gpu_proto::resource_detach_backing(&mut req, dev_id) {
            let _ = c.nodata_with_guard(st.get(), &req[..n]);
        }
        if let Some(n) = gpu_proto::resource_unref(&mut req, dev_id) {
            let _ = c.nodata_with_guard(st.get(), &req[..n]);
        }
        st.get().resources.retire(handle, true)?
    };
    if let Some(d) = dma {
        c.ctx.release_dma(d).map_err(GpuError::Ctx)?;
    }
    Ok(())
}

/// 查表读取资源快照（代次失效/非法 id 明确拒绝）。
pub fn resource_info(handle: ResourceHandle) -> Result<ResourceInfo, GpuError> {
    let c = super::CORE.get().ok_or(GpuError::NotReady)?;
    let mut st = c.state.lock();
    c.info_of(st.get(), handle)
}

/// 资源表统计：live=非 Free/Retired 槽数，quarantined=隔离槽数，max_generation=最大代次。
pub fn resource_count() -> ResourceStats {
    match super::CORE.get() {
        Some(c) => {
            let mut st = c.state.lock();
            st.get().resources.stats()
        }
        None => ResourceStats { live: 0, quarantined: 0, max_generation: 0 },
    }
}
