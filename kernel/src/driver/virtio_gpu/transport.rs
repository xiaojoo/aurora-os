//! VirtIO-GPU modern PCI 传输层：能力链、特性协商、两条 split 队列与有界轮询。
//!
//! 刻意**不复用** `virtio.rs` 的 `handshake()`：那条路径只写 `driver_feature=0`
//! 且只写第 0 个字，连 `VIRTIO_F_VERSION_1`（bit32）都没协商；块设备靠 legacy
//! 兼容扛过去了，virtio-gpu 的 24 字节控制头必须走 modern。
#![forbid(unsafe_code)]

use super::GpuError;
use crate::driver::virtio::{
    self, Cap, CAP_COMMON_CFG, CAP_DEVICE_CFG, CAP_NOTIFY_CFG, ACKNOWLEDGE, CC_DF, CC_DFSELECT,
    CC_NUM_QUEUES, CC_QUEUE_DESC_HI, CC_QUEUE_DESC_LO, CC_QUEUE_DEVICE_HI, CC_QUEUE_DEVICE_LO,
    CC_QUEUE_DRIVER_HI, CC_QUEUE_DRIVER_LO, CC_QUEUE_ENABLE, CC_QUEUE_NOTIFY_OFF,
    CC_QUEUE_SELECT, CC_QUEUE_SIZE, CC_STATUS, CC_GF, CC_GFSELECT, DRIVER, DRIVER_OK, FAILED,
    FEATURES_OK, VENDOR,
};
use crate::driver::{DriverCtx, DmaHandle, DriverError, MmioHandle};
use crate::mm::{ModuleId, PAGE};
use crate::pci::Dev;

/// 控制队列取 64 项；游标队列 QEMU 上限只有 16 项，按设备实测上限取 16。
/// 两者都装进**一页 DMA**（desc@0、avail@0x400、used@0x800）里。
pub const CTRL_QUEUE_SIZE: u16 = 64;
pub const CURSOR_QUEUE_SIZE: u16 = 16;
pub const QUEUE_SIZE: u16 = CTRL_QUEUE_SIZE;
pub const CTRL_Q: u16 = 0;
pub const CURSOR_Q: u16 = 1;

// 60 字节？不：单页布局写死三个偏移，宿主机与内核按同一张表重算。
pub const O_DESC: usize = 0x000;
pub const O_AVAIL: usize = 0x400;
pub const O_USED: usize = 0x800;

/// 一个 split virtqueue 的运行时状态（全部在控制页里，不占 .bss 大数组）。
#[derive(Clone, Copy)]
pub struct Queue {
    pub ring: DmaHandle,
    pub qindex: u16,
    pub qsize: u16,
    pub max: u16,
    pub notify_off: u16,
    /// 下一次要写入 `avail.idx` 的值（也就是已提交数）。
    pub avail_next: u16,
    /// 上一次看到的 `used.idx`。
    pub used_seen: u16,
    /// 最近一条完成的 used 元素（日志/判据用）。
    pub last_used_id: u32,
    pub last_used_len: u32,
}

/// 协商与两条队列建立完成后的传输句柄。
#[derive(Clone, Copy)]
pub struct Link {
    pub common: MmioHandle,
    pub notify: MmioHandle,
    pub common_off: u32,
    pub notify_off: u32,
    pub notify_mult: u32,
    pub device_cfg: Option<MmioHandle>,
    pub device_off: u32,
    pub vendor: u16,
    pub device: u16,
    pub df0: u32,
    pub df1: u32,
    pub num_queues: u16,
    pub status: u8,
    pub q0_max: u16,
    pub q1_max: u16,
}

fn map_bar(ctx: &DriverCtx, dev: &Dev, c: &Cap, have: &mut [Option<(u8, MmioHandle)>; 3]) -> Result<MmioHandle, GpuError> {
    for e in have.iter().flatten() {
        if e.0 == c.bar {
            return Ok(e.1);
        }
    }
    let bs = dev.size_mem_bar(u32::from(c.bar));
    if !bs.restored || bs.size == 0 {
        return Err(GpuError::BadBar(c.bar));
    }
    let end = u64::from(c.offset) + u64::from(c.length);
    if c.length != 0 && end > bs.size {
        return Err(GpuError::StructBeyondBar { cap: c.cfg_type, off: c.offset, len: c.length, size: bs.size });
    }
    let h = ctx.map_mmio(c.bar).map_err(GpuError::Ctx)?;
    for slot in have.iter_mut() {
        if slot.is_none() {
            *slot = Some((c.bar, h));
            return Ok(h);
        }
    }
    let _ = ctx.release_mmio(h);
    Err(GpuError::BadBar(c.bar))
}

fn release_bars(ctx: &DriverCtx, have: &[Option<(u8, MmioHandle)>; 3]) {
    for e in have.iter().flatten() {
        let _ = ctx.release_mmio(e.1);
    }
}

fn cc(link: &Link, inner: usize) -> usize {
    link.common_off as usize + inner
}

fn notify_at(link: &Link, q: &Queue) -> Result<usize, GpuError> {
    let off = u64::from(link.notify_off)
        .checked_add(u64::from(q.notify_off).checked_mul(u64::from(link.notify_mult)).ok_or(GpuError::NotifyTooLarge)?)
        .ok_or(GpuError::NotifyTooLarge)?;
    let off = usize::try_from(off).map_err(|_| GpuError::NotifyTooLarge)?;
    // 能力声明的区间至少 2 字节；具体 BAR 越界交给 DriverCtx::write16 的边界检查。
    if off < link.notify_off as usize {
        return Err(GpuError::NotifyTooLarge);
    }
    Ok(off)
}

fn wait_ms(ctx: &DriverCtx, ring: DmaHandle, seen: u16, ms: u64) -> Result<u16, GpuError> {
    virtio::wait_u16(|| ctx.dma_read16(ring, O_USED + 2), |v| v != seen, ms)
        .ok_or(GpuError::UsedTimeout)
}

/// 写一个描述符（16 字节）。
fn write_desc(ctx: &DriverCtx, ring: DmaHandle, idx: usize, addr: u64, len: u32, flags: u16, next: u16) -> Result<(), GpuError> {
    let o = O_DESC + idx * 16;
    let lo = addr as u32;
    let hi = (addr >> 32) as u32;
    ctx.dma_write32(ring, o, lo).map_err(GpuError::Ctx)?;
    ctx.dma_write32(ring, o + 4, hi).map_err(GpuError::Ctx)?;
    ctx.dma_write32(ring, o + 8, len).map_err(GpuError::Ctx)?;
    ctx.dma_write16(ring, o + 12, flags).map_err(GpuError::Ctx)?;
    ctx.dma_write16(ring, o + 14, next).map_err(GpuError::Ctx)?;
    Ok(())
}

/// 收一条 used 元素并返回 `(id, len)`。`got_idx` 是设备自增后的 `used.idx`；
/// 元素写在**上一个**下标 `(got_idx - 1) % qsize`，不是 `got_idx % qsize`
/// （首条 got=1 而元素在 0 号格；按 got 取会读到全 0 的下一格，症状是 len=0）。
fn take_used(ctx: &DriverCtx, q: &mut Queue, got_idx: u16) -> Result<(u32, u32), GpuError> {
    let slot = usize::from(got_idx.wrapping_sub(1) % q.qsize);
    let o = O_USED + 4 + slot * 8;
    let id = ctx.dma_read32(q.ring, o).map_err(GpuError::Ctx)?;
    let len = ctx.dma_read32(q.ring, o + 4).map_err(GpuError::Ctx)?;
    q.used_seen = got_idx;
    q.last_used_id = id;
    q.last_used_len = len;
    Ok((id, len))
}

fn kick(ctx: &DriverCtx, link: &Link, q: &Queue) -> Result<(), GpuError> {
    let off = notify_at(link, q)?;
    ctx.write16(link.notify, off, q.qindex).map_err(GpuError::Ctx)
}

/// 控制队列：两个描述符（请求只读、响应只写），有界轮询 used.idx。
pub fn control_cmd(
    ctx: &DriverCtx,
    link: &Link,
    core_cmd: DmaHandle,
    q: &mut Queue,
    req: &[u8],
    resp: &mut [u8],
) -> Result<u32, GpuError> {
    if q.qsize < 2 || req.is_empty() || req.len() > super::gpu_proto::REQ_LIMIT || resp.len() > super::gpu_proto::RESP_LIMIT {
        return Err(GpuError::BadCommand);
    }
    if resp.len() < super::gpu_proto::HDR_BYTES {
        return Err(GpuError::BadCommand);
    }
    ctx.dma_copy_in(core_cmd, 0, req).map_err(GpuError::Ctx)?;
    ctx.dma_fill(core_cmd, super::gpu_proto::RESP_OFF, 0, super::gpu_proto::RESP_LIMIT).map_err(GpuError::Ctx)?;
    let cmd_bus = ctx.bus_addr(core_cmd).map_err(GpuError::Ctx)?;
    let req_len = u32::try_from(req.len()).map_err(|_| GpuError::BadCommand)?;
    let resp_len = u32::try_from(resp.len()).map_err(|_| GpuError::BadCommand)?;
    write_desc(ctx, q.ring, 0, cmd_bus, req_len, 1, 1)?;
    write_desc(ctx, q.ring, 1, cmd_bus + super::gpu_proto::RESP_OFF as u64, resp_len, 2, 0)?;
    let slot = usize::from(q.avail_next % q.qsize);
    ctx.dma_write16(q.ring, O_AVAIL + 4 + slot * 2, 0).map_err(GpuError::Ctx)?;
    let new_avail = q.avail_next.wrapping_add(1);
    ctx.dma_write16(q.ring, O_AVAIL + 2, new_avail).map_err(GpuError::Ctx)?;
    q.avail_next = new_avail;
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    kick(ctx, link, q)?;
    let seen = q.used_seen;
    let got = wait_ms(ctx, q.ring, seen, 500)?;
    let (id, len) = take_used(ctx, q, got)?;
    if id != 0 {
        return Err(GpuError::BadUsedId(id));
    }
    let n = len as usize;
    if n < super::gpu_proto::HDR_BYTES || n > resp.len() {
        return Err(GpuError::BadRespLen(len));
    }
    ctx.dma_copy_out(core_cmd, super::gpu_proto::RESP_OFF, &mut resp[..n]).map_err(GpuError::Ctx)?;
    if let (Some(rf), Some(cf)) = (super::gpu_proto::fence_of(resp), super::gpu_proto::fence_of(req)) {
        if rf != cf {
            return Err(GpuError::BadFence { want: cf, got: rf });
        }
    } else {
        return Err(GpuError::BadRespLen(len));
    }
    let ty = super::gpu_proto::resp_type(resp).ok_or(GpuError::BadRespLen(len))?;
    let req_ty = super::gpu_proto::get_u32(req, 0).ok_or(GpuError::BadCommand)?;
    if let Some(want) = super::gpu_proto::expected_ok(req_ty) {
        if ty != want && !super::gpu_proto::is_error_resp(ty) {
            return Err(GpuError::BadRespType(ty));
        }
        if ty == want && ty == super::gpu_proto::RESP_OK_DISPLAY_INFO && n < super::gpu_proto::DISPLAY_INFO_BYTES {
            return Err(GpuError::BadRespLen(len));
        }
    }
    Ok(ty)
}

/// 游标队列：无响应体，一个只读描述符；等待设备消费 used 元素。
pub fn cursor_cmd(
    ctx: &DriverCtx,
    link: &Link,
    core_cmd: DmaHandle,
    q: &mut Queue,
    req: &[u8],
) -> Result<(), GpuError> {
    if q.qsize < 1 || req.is_empty() || req.len() > super::gpu_proto::REQ_LIMIT {
        return Err(GpuError::BadCommand);
    }
    ctx.dma_copy_in(core_cmd, 0, req).map_err(GpuError::Ctx)?;
    let cmd_bus = ctx.bus_addr(core_cmd).map_err(GpuError::Ctx)?;
    let req_len = u32::try_from(req.len()).map_err(|_| GpuError::BadCommand)?;
    write_desc(ctx, q.ring, 0, cmd_bus, req_len, 0, 0)?;
    let slot = usize::from(q.avail_next % q.qsize);
    ctx.dma_write16(q.ring, O_AVAIL + 4 + slot * 2, 0).map_err(GpuError::Ctx)?;
    let new_avail = q.avail_next.wrapping_add(1);
    ctx.dma_write16(q.ring, O_AVAIL + 2, new_avail).map_err(GpuError::Ctx)?;
    q.avail_next = new_avail;
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    kick(ctx, link, q)?;
    let seen = q.used_seen;
    let got = wait_ms(ctx, q.ring, seen, 500)?;
    let (id, _len) = take_used(ctx, q, got)?;
    if id != 0 {
        return Err(GpuError::BadUsedId(id));
    }
    Ok(())
}

/// 读设备配置空间的 `events_read`（偏移 0）；无 DEVICE_CFG 能力时返回错误。
pub fn events_read(ctx: &DriverCtx, link: &Link) -> Result<u32, GpuError> {
    let h = link.device_cfg.ok_or(GpuError::NoDeviceCap)?;
    ctx.read32(h, link.device_off as usize).map_err(GpuError::Ctx)
}

/// 写 `events_clear`（偏移 4）确认事件位；无 DEVICE_CFG 能力时返回错误。
pub fn events_clear(ctx: &DriverCtx, link: &Link, mask: u32) -> Result<(), GpuError> {
    let h = link.device_cfg.ok_or(GpuError::NoDeviceCap)?;
    ctx.write32(h, link.device_off as usize + 4, mask).map_err(GpuError::Ctx)
}

fn reset_and_features(ctx: &DriverCtx, link: &Link) -> Result<(u32, u32, u16), GpuError> {
    ctx.write8(link.common, cc(link, CC_STATUS), 0).map_err(GpuError::Ctx)?;
    let st = ctx.read8(link.common, cc(link, CC_STATUS)).map_err(GpuError::Ctx)?;
    if st != 0 {
        return Err(GpuError::StatusStuck(st));
    }
    ctx.write8(link.common, cc(link, CC_STATUS), ACKNOWLEDGE).map_err(GpuError::Ctx)?;
    ctx.write8(link.common, cc(link, CC_STATUS), ACKNOWLEDGE | DRIVER).map_err(GpuError::Ctx)?;
    let num_queues = ctx.read16(link.common, cc(link, CC_NUM_QUEUES)).map_err(GpuError::Ctx)?;
    if num_queues < 2 {
        return Err(GpuError::NotEnoughQueues(num_queues));
    }
    ctx.write32(link.common, cc(link, CC_DFSELECT), 0).map_err(GpuError::Ctx)?;
    let df0 = ctx.read32(link.common, cc(link, CC_DF)).map_err(GpuError::Ctx)?;
    ctx.write32(link.common, cc(link, CC_DFSELECT), 1).map_err(GpuError::Ctx)?;
    let df1 = ctx.read32(link.common, cc(link, CC_DF)).map_err(GpuError::Ctx)?;
    // G7：接 VERSION_1（第 1 字 bit0）与设备提供的 VIRTIO_GPU_F_VIRGL（第 0 字 bit0）；
    // 其余设备专有位不接。非 GL 设备不提供 VIRGL（want0=0），照常初始化 2D。
    if df1 & 1 == 0 {
        return Err(GpuError::NoVersion1 { df0, df1 });
    }
    let want0 = df0 & 1;
    ctx.write32(link.common, cc(link, CC_GFSELECT), 0).map_err(GpuError::Ctx)?;
    ctx.write32(link.common, cc(link, CC_GF), want0).map_err(GpuError::Ctx)?;
    let g0 = ctx.read32(link.common, cc(link, CC_GF)).map_err(GpuError::Ctx)?;
    ctx.write32(link.common, cc(link, CC_GFSELECT), 1).map_err(GpuError::Ctx)?;
    ctx.write32(link.common, cc(link, CC_GF), 1).map_err(GpuError::Ctx)?;
    let g1 = ctx.read32(link.common, cc(link, CC_GF)).map_err(GpuError::Ctx)?;
    if g0 != want0 || g1 != 1 {
        return Err(GpuError::DeviceRefused((g1 << 8) | g0));
    }
    let st = ctx.read8(link.common, cc(link, CC_STATUS)).map_err(GpuError::Ctx)?;
    let st = st | FEATURES_OK;
    ctx.write8(link.common, cc(link, CC_STATUS), st).map_err(GpuError::Ctx)?;
    let st = ctx.read8(link.common, cc(link, CC_STATUS)).map_err(GpuError::Ctx)?;
    if st & FEATURES_OK == 0 || st & FAILED != 0 {
        return Err(GpuError::DeviceRefused(u32::from(st)));
    }
    Ok((df0, df1, num_queues))
}

fn check_half(ctx: &DriverCtx, link: &Link, off: usize, want: u64) -> Result<(), GpuError> {
    let lo = ctx.read32(link.common, off).map_err(GpuError::Ctx)?;
    let hi = ctx.read32(link.common, off + 4).map_err(GpuError::Ctx)?;
    let got = u64::from(lo) | (u64::from(hi) << 32);
    if got != want {
        return Err(GpuError::QueueAddrMismatch { off, want, got });
    }
    Ok(())
}

fn setup_queue(ctx: &DriverCtx, link: &Link, qindex: u16, want: u16) -> Result<Queue, GpuError> {
    ctx.write16(link.common, cc(link, CC_QUEUE_SELECT), qindex).map_err(GpuError::Ctx)?;
    let max = ctx.read16(link.common, cc(link, CC_QUEUE_SIZE)).map_err(GpuError::Ctx)?;
    if max < want {
        return Err(GpuError::BadQueue { qindex, size: max });
    }
    ctx.write16(link.common, cc(link, CC_QUEUE_SIZE), want).map_err(GpuError::Ctx)?;
    let back = ctx.read16(link.common, cc(link, CC_QUEUE_SIZE)).map_err(GpuError::Ctx)?;
    if back != want {
        return Err(GpuError::BadQueue { qindex, size: back });
    }
    let ring = ctx.alloc_dma(PAGE).map_err(GpuError::Ctx)?;
    if let Err(e) = ctx.dma_fill(ring, 0, 0, PAGE) {
        let _ = ctx.release_dma(ring);
        return Err(GpuError::Ctx(e));
    }
    let bus = match ctx.bus_addr(ring) {
        Ok(b) => b,
        Err(e) => {
            let _ = ctx.release_dma(ring);
            return Err(GpuError::Ctx(e));
        }
    };
    // 三段环都在 ring 页里：desc 0x000 / avail 0x400 / used 0x800。
    let setup = (|| -> Result<(), GpuError> {
        let lo = bus as u32;
        let hi = (bus >> 32) as u32;
        ctx.dma_write16(ring, O_AVAIL + 2, 0).map_err(GpuError::Ctx)?;
        ctx.dma_write16(ring, O_USED + 2, 0).map_err(GpuError::Ctx)?;
        ctx.write32(link.common, cc(link, CC_QUEUE_DESC_LO), lo).map_err(GpuError::Ctx)?;
        ctx.write32(link.common, cc(link, CC_QUEUE_DESC_HI), hi).map_err(GpuError::Ctx)?;
        ctx.write32(link.common, cc(link, CC_QUEUE_DRIVER_LO), lo + O_AVAIL as u32).map_err(GpuError::Ctx)?;
        ctx.write32(link.common, cc(link, CC_QUEUE_DRIVER_HI), hi).map_err(GpuError::Ctx)?;
        ctx.write32(link.common, cc(link, CC_QUEUE_DEVICE_LO), lo + O_USED as u32).map_err(GpuError::Ctx)?;
        ctx.write32(link.common, cc(link, CC_QUEUE_DEVICE_HI), hi).map_err(GpuError::Ctx)?;
        check_half(ctx, link, cc(link, CC_QUEUE_DESC_LO), bus)?;
        check_half(ctx, link, cc(link, CC_QUEUE_DRIVER_LO), bus + O_AVAIL as u64)?;
        check_half(ctx, link, cc(link, CC_QUEUE_DEVICE_LO), bus + O_USED as u64)?;
        ctx.write16(link.common, cc(link, CC_QUEUE_ENABLE), 1).map_err(GpuError::Ctx)?;
        let en = ctx.read16(link.common, cc(link, CC_QUEUE_ENABLE)).map_err(GpuError::Ctx)?;
        if en != 1 {
            return Err(GpuError::QueueEnableRefused(en));
        }
        let notify_off = ctx.read16(link.common, cc(link, CC_QUEUE_NOTIFY_OFF)).map_err(GpuError::Ctx)?;
        Ok(())
    })();
    if let Err(e) = setup {
        let _ = ctx.release_dma(ring);
        return Err(e);
    }
    let notify_off = ctx.read16(link.common, cc(link, CC_QUEUE_NOTIFY_OFF)).unwrap_or(0);
    Ok(Queue { ring, qindex, qsize: want, max, notify_off, avail_next: 0, used_seen: 0, last_used_id: 0, last_used_len: 0 })
}

/// 成功后的全部传输对象；失败时不留下任何已映射 BAR 或已分配 DMA。
pub fn start(ctx: &DriverCtx, dev: &Dev) -> Result<(Link, Queue, Queue, DmaHandle), GpuError> {
    let (n, caps) = virtio::read_caps(dev).map_err(GpuError::Virtio)?;
    let common = virtio::find_cap(&caps, n, CAP_COMMON_CFG).ok_or(GpuError::NoCommonCap)?;
    let notify = virtio::find_cap(&caps, n, CAP_NOTIFY_CFG).ok_or(GpuError::NoNotifyCap)?;
    let device_cap = virtio::find_cap(&caps, n, CAP_DEVICE_CFG);
    crate::log_info!(
        "virtio-gpu(caps): common bar={} off={:#x} len={:#x} notify bar={} off={:#x} len={:#x} mult={} caps={}",
        common.bar, common.offset, common.length, notify.bar, notify.offset, notify.length, notify.notify_mult, n
    );
    let mut bars: [Option<(u8, MmioHandle)>; 3] = [None, None, None];
    let common_h = match map_bar(ctx, dev, &common, &mut bars) {
        Ok(h) => h,
        Err(e) => {
            release_bars(ctx, &bars);
            return Err(e);
        }
    };
    let notify_h = match map_bar(ctx, dev, &notify, &mut bars) {
        Ok(h) => h,
        Err(e) => {
            release_bars(ctx, &bars);
            return Err(e);
        }
    };
    let (device_cfg, device_off) = match device_cap {
        Some(dc) => match map_bar(ctx, dev, &dc, &mut bars) {
            Ok(h) => (Some(h), dc.offset),
            Err(e) => {
                release_bars(ctx, &bars);
                return Err(e);
            }
        },
        None => (None, 0),
    };
    let mut link = Link {
        common: common_h,
        notify: notify_h,
        common_off: common.offset,
        notify_off: notify.offset,
        notify_mult: notify.notify_mult,
        device_cfg,
        device_off,
        vendor: dev.vendor,
        device: dev.device,
        df0: 0,
        df1: 0,
        num_queues: 0,
        status: 0,
        q0_max: 0,
        q1_max: 0,
    };
    let (df0, df1, num_queues) = match reset_and_features(ctx, &link) {
        Ok(v) => v,
        Err(e) => {
            release_bars(ctx, &bars);
            return Err(e);
        }
    };
    link.df0 = df0;
    link.df1 = df1;
    link.num_queues = num_queues;
    let q0 = match setup_queue(ctx, &link, CTRL_Q, CTRL_QUEUE_SIZE) {
        Ok(q) => q,
        Err(e) => {
            release_bars(ctx, &bars);
            return Err(e);
        }
    };
    let q1 = match setup_queue(ctx, &link, CURSOR_Q, CURSOR_QUEUE_SIZE) {
        Ok(q) => q,
        Err(e) => {
            let _ = ctx.release_dma(q0.ring);
            release_bars(ctx, &bars);
            return Err(e);
        }
    };
    link.q0_max = q0.max;
    link.q1_max = q1.max;
    let cmd = match ctx.alloc_dma(PAGE) {
        Ok(h) => h,
        Err(e) => {
            let _ = ctx.release_dma(q0.ring);
            let _ = ctx.release_dma(q1.ring);
            release_bars(ctx, &bars);
            return Err(GpuError::Ctx(e));
        }
    };
    if let Err(e) = ctx.dma_fill(cmd, 0, 0, PAGE) {
        let _ = ctx.release_dma(cmd);
        let _ = ctx.release_dma(q0.ring);
        let _ = ctx.release_dma(q1.ring);
        release_bars(ctx, &bars);
        return Err(GpuError::Ctx(e));
    }
    let st = ctx.read8(link.common, cc(&link, CC_STATUS)).unwrap_or(0) | DRIVER_OK;
    if let Err(e) = ctx.write8(link.common, cc(&link, CC_STATUS), st) {
        let _ = ctx.release_dma(cmd);
        let _ = ctx.release_dma(q0.ring);
        let _ = ctx.release_dma(q1.ring);
        release_bars(ctx, &bars);
        return Err(GpuError::Ctx(e));
    }
    let st = ctx.read8(link.common, cc(&link, CC_STATUS)).unwrap_or(0);
    if st & DRIVER_OK == 0 || st & FAILED != 0 {
        let _ = ctx.release_dma(cmd);
        let _ = ctx.release_dma(q0.ring);
        let _ = ctx.release_dma(q1.ring);
        release_bars(ctx, &bars);
        return Err(GpuError::DeviceRefused(u32::from(st)));
    }
    link.status = st;
    // q0/q1_max 是 handshake 外给日志用的读数（setup 前读的 queue_size）。
    // 这里在 setup 之前没量，改为写常量前的读数已丢失；日志用 QUEUE_SIZE 即可。
    Ok((link, q0, q1, cmd))
}

/// 找到一个 virtio-gpu PCI 设备（vendor 1af4，device 1050，base class 0x03）。
pub fn find_gpu() -> Result<Dev, GpuError> {
    let info = crate::pci::info().ok_or(GpuError::NoDevice)?;
    for i in 0..info.n {
        if let Some(d) = crate::pci::dev(i) {
            if d.vendor == VENDOR && d.device == 0x1050 && d.class() == 0x03 {
                return Ok(d);
            }
        }
    }
    Err(GpuError::NoDevice)
}

/// 占用该模块的 owner 编号（与既有 virtio 共用资源台账）。
pub const fn module_owner() -> ModuleId {
    crate::driver::virtio::MOD_VIRTIO
}