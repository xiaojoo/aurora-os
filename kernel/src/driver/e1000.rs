//! Intel 8254x (e1000) legacy RX/TX 轮询驱动——给 VMware 默认虚拟网卡用。
//!
//! 只做 shell `ping` 需要的三件事：初始化 BAR0/描述符环、发一帧、轮询收一帧。
//! 不使用中断、不分配额外锁；所有 MMIO/DMA 访问都经 `DriverCtx`，因此不需要
//! `unsafe`。绑定后会在初始化阶段跑一次 DHCP DISCOVER/REQUEST，把拿到的主机地址、
//! 掩码、网关与 DNS 交给 `sys_net_info`（否则 shell 仍会用 QEMU user-net 的 10.0.2.x）。
#![forbid(unsafe_code)]

use core::cell::Cell;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use crate::driver::{DmaHandle, DriverCtx, MmioHandle};
use crate::once::Once;

use super::virtio::{
    build_dhcp_discover, build_dhcp_request, parse_reply, wait_u16, Reply, VirtioError, BOOTREPLY,
    DHCP_ACK, DHCP_OFFER,
};

const VENDOR_INTEL: u16 = 0x8086;

// e1000 寄存器（BAR0 偏移）
const REG_CTRL: usize = 0x0000;
const REG_STATUS: usize = 0x0008;
const REG_EERD: usize = 0x0014;
const REG_ICR: usize = 0x00C0;
const REG_IMC: usize = 0x00D8;
const REG_RCTL: usize = 0x0100;
const REG_TCTL: usize = 0x0400;
const REG_TIPG: usize = 0x0410;
const REG_RDBAL: usize = 0x2800;
const REG_RDBAH: usize = 0x2804;
const REG_RDLEN: usize = 0x2808;
const REG_RDH: usize = 0x2810;
const REG_RDT: usize = 0x2818;
const REG_TDBAL: usize = 0x3800;
const REG_TDBAH: usize = 0x3804;
const REG_TDLEN: usize = 0x3808;
const REG_TDH: usize = 0x3810;
const REG_TDT: usize = 0x3818;
const REG_MTA: usize = 0x5200;
const REG_RAL0: usize = 0x5400;
const REG_RAH0: usize = 0x5404;

const CTRL_SLU: u32 = 1 << 6;
const CTRL_RST: u32 = 1 << 26;
const STATUS_LU: u32 = 1 << 1;
const RCTL_EN: u32 = 1 << 1;
const RCTL_SBP: u32 = 1 << 2;
const RCTL_UPE: u32 = 1 << 3;
const RCTL_MPE: u32 = 1 << 4;
const RCTL_BAM: u32 = 1 << 15;
const RCTL_SECRC: u32 = 1 << 26;
const TCTL_EN: u32 = 1 << 1;
const TCTL_PSP: u32 = 1 << 3;
const TCTL_CT: u32 = 0x0F << 4;
const TCTL_COLD: u32 = 0x40 << 12;
const TIPG_DEFAULT: u32 = 10 | (8 << 10) | (6 << 20);

const TX_CMD_EOP: u8 = 1 << 0;
const TX_CMD_IFCS: u8 = 1 << 1;
const TX_CMD_RS: u8 = 1 << 3;
const DESC_STATUS_DD: u8 = 1 << 0;
const RAH_AV: u32 = 1 << 31;

const TX_COUNT: usize = 8;
const RX_COUNT: usize = 8;
const RING_BYTES: usize = RX_COUNT * 16;
const TX_DESC_OFF: usize = 0x0000;
const RX_DESC_OFF: usize = 0x0100;
const TX_BUF_OFF: usize = 0x1000;
const RX_BUF_OFF: usize = 0x2000;
const RX_BUF_BYTES: usize = 2048;
/// 8 页连续 DMA 区：环 + 发送缓冲 + 8 个 2 KiB 接收缓冲。
const DMA_LEN: usize = 0x8000;
/// 与 `virtio::RX_MAX_BYTES` 同值：以太网最大帧（不含 FCS）。
const RX_MAX_BYTES: usize = 1514;
const _: () = assert!(TX_DESC_OFF + RING_BYTES <= RX_DESC_OFF);
const _: () = assert!(RX_DESC_OFF + RING_BYTES <= TX_BUF_OFF);
const _: () = assert!(TX_BUF_OFF + 2048 <= RX_BUF_OFF);
const _: () = assert!(RX_BUF_OFF + RX_COUNT * RX_BUF_BYTES <= DMA_LEN);

/// e1000 的 `bdf/device/class/mac/link/mtu` 读数；包装层把它映成 `NetInfo`。
#[derive(Clone, Copy, Debug)]
pub struct E1000Info {
    pub bdf: u32,
    pub device_id: u16,
    pub class: u8,
    pub mac: [u8; 6],
    pub link: u16,
    pub mtu: u16,
    /// ADR-791：DHCP option 51 的租约秒数（0 = 没拿到 option 51）。
    pub lease_secs: u32,
    /// ADR-791：从 DHCP 完成到当前读数的秒数（时钟不可用时为 0）。
    pub lease_age_secs: u32,
    pub dhcp_server: [u8; 4],
}

struct E1000Net {
    ctx: DriverCtx,
    mmio: MmioHandle,
    dma: DmaHandle,
    bus: u64,
    bdf: u32,
    device_id: u16,
    class: u8,
    mac: [u8; 6],
    mtu: u16,
    tx_tail: AtomicU32,
    rx_next: AtomicU32,
    ip: [u8; 4],
    gateway: [u8; 4],
    mask: [u8; 4],
    dns: [u8; 4],
    dhcp_server: [u8; 4],
    lease_secs: u32,
    obtained_us: u64,
}

#[derive(Clone, Copy)]
struct LeaseConfig {
    ip: [u8; 4],
    gateway: [u8; 4],
    mask: [u8; 4],
    dns: [u8; 4],
    server: [u8; 4],
    lease_secs: u32,
}

const NO_LEASE: LeaseConfig = LeaseConfig {
    ip: [0; 4],
    gateway: [0; 4],
    mask: [0; 4],
    dns: [0; 4],
    server: [0; 4],
    lease_secs: 0,
};

static DEV: Once<E1000Net> = Once::new();
static BUSY: AtomicBool = AtomicBool::new(false);
static RX_FRAMES: AtomicU64 = AtomicU64::new(0);

struct BusyGuard;

impl Drop for BusyGuard {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::Release);
    }
}

fn lock_busy() -> Option<BusyGuard> {
    let got = Cell::new(false);
    let _ = wait_u16(
        || {
            if !got.get()
                && BUSY
                    .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
                    .is_ok()
            {
                got.set(true);
            }
            Ok(if got.get() { 1 } else { 0 })
        },
        |v| v != 0,
        2000,
    );
    if got.get() {
        Some(BusyGuard)
    } else {
        None
    }
}

fn supported_device(id: u16) -> bool {
    matches!(id, 0x1000 | 0x1001 | 0x1004 | 0x100E | 0x100F | 0x1026 | 0x1027 | 0x1028 | 0x10D3)
}

fn mmio_read32(net: &E1000Net, off: usize) -> Result<u32, VirtioError> {
    net.ctx.read32(net.mmio, off).map_err(VirtioError::Ctx)
}

fn mmio_write32(net: &E1000Net, off: usize, v: u32) -> Result<(), VirtioError> {
    net.ctx.write32(net.mmio, off, v).map_err(VirtioError::Ctx)
}

fn write_desc_addr(net: &E1000Net, desc_off: usize, addr: u64) -> Result<(), VirtioError> {
    net.ctx.dma_write32(net.dma, desc_off, addr as u32).map_err(VirtioError::Ctx)?;
    net.ctx.dma_write32(net.dma, desc_off + 4, (addr >> 32) as u32).map_err(VirtioError::Ctx)
}

fn read_mac_direct(ctx: &DriverCtx, mmio: MmioHandle) -> Result<[u8; 6], VirtioError> {
    let ral = ctx.read32(mmio, REG_RAL0).map_err(VirtioError::Ctx)?;
    let rah = ctx.read32(mmio, REG_RAH0).map_err(VirtioError::Ctx)?;
    Ok([
        (ral & 0xFF) as u8,
        ((ral >> 8) & 0xFF) as u8,
        ((ral >> 16) & 0xFF) as u8,
        ((ral >> 24) & 0xFF) as u8,
        (rah & 0xFF) as u8,
        ((rah >> 8) & 0xFF) as u8,
    ])
}

fn eeprom_read(ctx: &DriverCtx, mmio: MmioHandle, addr: u32) -> Option<u16> {
    ctx.write32(mmio, REG_EERD, 1 | ((addr & 0x3F) << 2)).ok()?;
    let done = Cell::new(false);
    let val = Cell::new(0u16);
    let _ = wait_u16(
        || {
            let v = ctx.read32(mmio, REG_EERD)?;
            if v & 0x10 != 0 {
                val.set((v >> 16) as u16);
                done.set(true);
            }
            Ok(if done.get() { 1 } else { 0 })
        },
        |v| v != 0,
        50,
    );
    if done.get() {
        Some(val.get())
    } else {
        None
    }
}

fn read_mac(ctx: &DriverCtx, mmio: MmioHandle) -> Result<[u8; 6], VirtioError> {
    let direct = read_mac_direct(ctx, mmio)?;
    if direct != [0; 6] && direct != [0xFF; 6] {
        return Ok(direct);
    }
    if let (Some(w0), Some(w1), Some(w2)) = (
        eeprom_read(ctx, mmio, 0),
        eeprom_read(ctx, mmio, 1),
        eeprom_read(ctx, mmio, 2),
    ) {
        let mac = [
            (w0 & 0xFF) as u8,
            (w0 >> 8) as u8,
            (w1 & 0xFF) as u8,
            (w1 >> 8) as u8,
            (w2 & 0xFF) as u8,
            (w2 >> 8) as u8,
        ];
        if mac != [0; 6] && mac != [0xFF; 6] {
            return Ok(mac);
        }
    }
    Err(VirtioError::NoDevice)
}

fn send_raw_net(net: &E1000Net, frame: &[u8]) -> Result<(), VirtioError> {
    if frame.is_empty() || frame.len() > 1514 {
        return Err(VirtioError::BadLen(frame.len()));
    }
    let _guard = lock_busy().ok_or(VirtioError::UsedTimeout)?;
    let tail = net.tx_tail.load(Ordering::Acquire) as usize % TX_COUNT;
    let desc = TX_DESC_OFF + tail * 16;
    net.ctx.dma_copy_in(net.dma, TX_BUF_OFF, frame).map_err(VirtioError::Ctx)?;
    write_desc_addr(net, desc, net.bus + TX_BUF_OFF as u64)?;
    net.ctx.dma_write16(net.dma, desc + 8, frame.len() as u16).map_err(VirtioError::Ctx)?;
    net.ctx.dma_write8(net.dma, desc + 10, 0).map_err(VirtioError::Ctx)?;
    net.ctx
        .dma_write8(net.dma, desc + 11, TX_CMD_EOP | TX_CMD_IFCS | TX_CMD_RS)
        .map_err(VirtioError::Ctx)?;
    net.ctx.dma_write8(net.dma, desc + 12, 0).map_err(VirtioError::Ctx)?;
    net.ctx.dma_write8(net.dma, desc + 13, 0).map_err(VirtioError::Ctx)?;
    net.ctx.dma_write16(net.dma, desc + 14, 0).map_err(VirtioError::Ctx)?;
    let next = (tail + 1) % TX_COUNT;
    mmio_write32(net, REG_TDT, next as u32)?;
    let done = wait_u16(
        || {
            net.ctx
                .dma_read8(net.dma, desc + 12)
                .map(|st| if st & DESC_STATUS_DD != 0 { 1u16 } else { 0 })
        },
        |v| v != 0,
        500,
    );
    if done.is_none() {
        return Err(VirtioError::UsedTimeout);
    }
    net.tx_tail.store(next as u32, Ordering::Release);
    // ADR-839：TX 成功等到 DD 后按 L2 帧长计一次（virtio 路径不计 e1000 分支）。
    crate::driver::virtio::note_net_tx(frame.len());
    Ok(())
}

fn poll_rx_net(net: &E1000Net) -> Result<Option<([u8; RX_MAX_BYTES], usize)>, VirtioError> {
    let _guard = lock_busy().ok_or(VirtioError::UsedTimeout)?;
    poll_rx_locked(net)
}

fn poll_rx_locked(net: &E1000Net) -> Result<Option<([u8; RX_MAX_BYTES], usize)>, VirtioError> {
    let next = net.rx_next.load(Ordering::Acquire) as usize % RX_COUNT;
    let head = mmio_read32(net, REG_RDH)? as usize % RX_COUNT;
    if head == next {
        return Ok(None);
    }
    let desc = RX_DESC_OFF + next * 16;
    let status = net.ctx.dma_read8(net.dma, desc + 12).map_err(VirtioError::Ctx)?;
    if status & DESC_STATUS_DD == 0 {
        return Ok(None);
    }
    let errors = net.ctx.dma_read8(net.dma, desc + 13).map_err(VirtioError::Ctx)?;
    let len = net.ctx.dma_read16(net.dma, desc + 8).map_err(VirtioError::Ctx)? as usize;
    let n = len.min(RX_MAX_BYTES);
    let mut data = [0u8; RX_MAX_BYTES];
    if errors == 0 && n > 0 {
        net.ctx
            .dma_copy_out(net.dma, RX_BUF_OFF + next * RX_BUF_BYTES, &mut data[..n])
            .map_err(VirtioError::Ctx)?;
    }
    net.ctx.dma_write8(net.dma, desc + 12, 0).map_err(VirtioError::Ctx)?;
    net.ctx.dma_write8(net.dma, desc + 13, 0).map_err(VirtioError::Ctx)?;
    // 刚用完的槽位成为新的 tail：硬件按环序继续用下一个槽。
    mmio_write32(net, REG_RDT, next as u32)?;
    let after = (next + 1) % RX_COUNT;
    net.rx_next.store(after as u32, Ordering::Release);
    if errors != 0 || n == 0 {
        return Ok(None);
    }
    RX_FRAMES.fetch_add(1, Ordering::Relaxed);
    // ADR-839：有效 RX 帧按收到的帧长计一次。
    crate::driver::virtio::note_net_rx(n);
    Ok(Some((data, n)))
}

fn rx_ready_net(net: &E1000Net) -> bool {
    let next = net.rx_next.load(Ordering::Acquire) as usize % RX_COUNT;
    let Ok(head) = mmio_read32(net, REG_RDH) else {
        return false;
    };
    if head as usize % RX_COUNT == next {
        return false;
    }
    let desc = RX_DESC_OFF + next * 16;
    net.ctx
        .dma_read8(net.dma, desc + 12)
        .map_or(false, |s| s & DESC_STATUS_DD != 0)
}

fn dhcp_wait_reply(
    net: &E1000Net,
    msg_type: u8,
    want_yiaddr: [u8; 4],
    ms: u64,
) -> Option<Reply> {
    let found = Cell::new(None);
    let zero = [0u8; 4];
    let _ = wait_u16(
        || {
            if found.get().is_some() {
                return Ok(1);
            }
            if let Ok(Some((data, n))) = poll_rx_net(net) {
                if let Ok(r) = parse_reply(&data[..n], 0, n as u32, 0) {
                    if r.op == BOOTREPLY
                        && r.msg_type == msg_type
                        && r.yiaddr != zero
                        && (want_yiaddr == zero || r.yiaddr == want_yiaddr)
                    {
                        found.set(Some(r));
                        return Ok(1);
                    }
                }
            }
            Ok(0)
        },
        |v| v != 0,
        ms,
    );
    found.get()
}

fn dhcp_negotiate(net: &E1000Net) -> LeaseConfig {
    let zero = [0u8; 4];
    let (discover, _) = build_dhcp_discover(&net.mac);
    if send_raw_net(net, &discover).is_err() {
        return NO_LEASE;
    }
    let Some(offer) = dhcp_wait_reply(net, DHCP_OFFER, zero, 3000) else {
        return NO_LEASE;
    };
    let (request, _) = build_dhcp_request(&net.mac, offer.yiaddr, offer.server_id);
    if send_raw_net(net, &request).is_err() {
        return LeaseConfig {
            ip: offer.yiaddr,
            gateway: offer.router,
            mask: if offer.subnet_mask == zero { [255, 255, 255, 0] } else { offer.subnet_mask },
            dns: offer.dns,
            server: offer.server_id,
            lease_secs: offer.lease_secs,
        };
    }
    let chosen = dhcp_wait_reply(net, DHCP_ACK, offer.yiaddr, 3000).unwrap_or(offer);
    let mask = if chosen.subnet_mask == zero { [255, 255, 255, 0] } else { chosen.subnet_mask };
    let gateway = if chosen.router == zero { offer.router } else { chosen.router };
    let dns = if chosen.dns == zero { offer.dns } else { chosen.dns };
    let server = if chosen.server_id == zero { offer.server_id } else { chosen.server_id };
    LeaseConfig {
        ip: chosen.yiaddr,
        gateway,
        mask,
        dns,
        server,
        lease_secs: chosen.lease_secs,
    }
}

/// 认领一台 VMware/e1000 网卡并完成初始化（含一次 DHCP）。幂等。
pub fn bind() -> Result<(), VirtioError> {
    if DEV.get().is_some() {
        return Ok(());
    }
    let dev = super::virtio::claim_intel_net()?;
    if dev.vendor != VENDOR_INTEL || !supported_device(dev.device) {
        return Err(VirtioError::NoDevice);
    }
    let ctx = DriverCtx::for_device(super::virtio::MOD_VIRTIO, dev);
    let mmio = ctx.map_mmio(0).map_err(VirtioError::Ctx)?;
    let dma = ctx.alloc_dma(DMA_LEN).map_err(VirtioError::Ctx)?;
    let bus = ctx.bus_addr(dma).map_err(VirtioError::Ctx)?;
    if bus == 0 || bus + DMA_LEN as u64 > (u32::MAX as u64) + 1 {
        return Err(VirtioError::BadBar(0));
    }
    // 复位并等 RST 位自清。
    ctx.write32(mmio, REG_CTRL, CTRL_RST).map_err(VirtioError::Ctx)?;
    if wait_u16(
        || {
            ctx.read32(mmio, REG_CTRL)
                .map(|c| if c & CTRL_RST == 0 { 1u16 } else { 0 })
        },
        |v| v != 0,
        200,
    )
    .is_none()
    {
        return Err(VirtioError::UsedTimeout);
    }
    let mac = read_mac(&ctx, mmio)?;
    ctx.write32(mmio, REG_IMC, 0xFFFF_FFFF).map_err(VirtioError::Ctx)?;
    let _ = ctx.read32(mmio, REG_ICR).map_err(VirtioError::Ctx)?;
    ctx.write32(mmio, REG_CTRL, CTRL_SLU).map_err(VirtioError::Ctx)?;
    for i in 0..128 {
        ctx.write32(mmio, REG_MTA + i * 4, 0).map_err(VirtioError::Ctx)?;
    }
    let ral = u32::from_le_bytes([mac[0], mac[1], mac[2], mac[3]]);
    let rah = u32::from_le_bytes([mac[4], mac[5], 0, 0]) | RAH_AV;
    ctx.write32(mmio, REG_RAL0, ral).map_err(VirtioError::Ctx)?;
    ctx.write32(mmio, REG_RAH0, rah).map_err(VirtioError::Ctx)?;

    // 清零描述符环与缓冲区，挂上 RX 缓冲地址。
    ctx.dma_fill(dma, 0, 0, RX_BUF_OFF).map_err(VirtioError::Ctx)?;
    for i in 0..RX_COUNT {
        let desc = RX_DESC_OFF + i * 16;
        let addr = bus + (RX_BUF_OFF + i * RX_BUF_BYTES) as u64;
        ctx.dma_write32(dma, desc, addr as u32).map_err(VirtioError::Ctx)?;
        ctx.dma_write32(dma, desc + 4, (addr >> 32) as u32).map_err(VirtioError::Ctx)?;
        ctx.dma_write16(dma, desc + 8, 0).map_err(VirtioError::Ctx)?;
        ctx.dma_write8(dma, desc + 12, 0).map_err(VirtioError::Ctx)?;
        ctx.dma_write8(dma, desc + 13, 0).map_err(VirtioError::Ctx)?;
    }
    ctx.write32(mmio, REG_RDBAL, (bus + RX_DESC_OFF as u64) as u32).map_err(VirtioError::Ctx)?;
    ctx.write32(mmio, REG_RDBAH, ((bus + RX_DESC_OFF as u64) >> 32) as u32).map_err(VirtioError::Ctx)?;
    ctx.write32(mmio, REG_RDLEN, RING_BYTES as u32).map_err(VirtioError::Ctx)?;
    ctx.write32(mmio, REG_RDH, 0).map_err(VirtioError::Ctx)?;
    ctx.write32(mmio, REG_RDT, (RX_COUNT - 1) as u32).map_err(VirtioError::Ctx)?;
    ctx.write32(mmio, REG_TDBAL, (bus + TX_DESC_OFF as u64) as u32).map_err(VirtioError::Ctx)?;
    ctx.write32(mmio, REG_TDBAH, ((bus + TX_DESC_OFF as u64) >> 32) as u32).map_err(VirtioError::Ctx)?;
    ctx.write32(mmio, REG_TDLEN, (TX_COUNT * 16) as u32).map_err(VirtioError::Ctx)?;
    ctx.write32(mmio, REG_TDH, 0).map_err(VirtioError::Ctx)?;
    ctx.write32(mmio, REG_TDT, 0).map_err(VirtioError::Ctx)?;
    ctx.write32(mmio, REG_TIPG, TIPG_DEFAULT).map_err(VirtioError::Ctx)?;
    ctx.write32(mmio, REG_RCTL, RCTL_EN | RCTL_SBP | RCTL_UPE | RCTL_MPE | RCTL_BAM | RCTL_SECRC)
        .map_err(VirtioError::Ctx)?;
    ctx.write32(mmio, REG_TCTL, TCTL_EN | TCTL_PSP | TCTL_CT | TCTL_COLD).map_err(VirtioError::Ctx)?;

    // 等链路就绪（有界；没等到也继续）；`info()` 每次实时读 STATUS.LU，不缓存这一刻。
    let _ = wait_u16(
        || {
            ctx.read32(mmio, REG_STATUS)
                .map(|st| if st & STATUS_LU != 0 { 1u16 } else { 0 })
        },
        |v| v != 0,
        1000,
    );
    let mut net = E1000Net {
        ctx,
        mmio,
        dma,
        bus,
        bdf: dev.bdf,
        device_id: dev.device,
        class: dev.class(),
        mac,
        mtu: 1500,
        tx_tail: AtomicU32::new(0),
        rx_next: AtomicU32::new(0),
        ip: [0; 4],
        gateway: [0; 4],
        mask: [0; 4],
        dns: [0; 4],
        dhcp_server: [0; 4],
        lease_secs: 0,
        obtained_us: 0,
    };
    let lease = dhcp_negotiate(&net);
    net.ip = lease.ip;
    net.gateway = lease.gateway;
    net.mask = lease.mask;
    net.dns = lease.dns;
    net.dhcp_server = lease.server;
    net.lease_secs = lease.lease_secs;
    net.obtained_us = crate::time::clock::uptime_micros().unwrap_or(0);
    let _ = DEV.init(net);
    Ok(())
}

pub fn bound() -> bool {
    DEV.get().is_some()
}

pub fn info() -> Option<E1000Info> {
    DEV.get().map(|d| {
        let link = match mmio_read32(d, REG_STATUS) {
            Ok(st) if st & STATUS_LU != 0 => 1,
            _ => 0,
        };
        let age = if d.obtained_us == 0 {
            0
        } else {
            let dt = crate::time::clock::uptime_micros()
                .unwrap_or(d.obtained_us)
                .saturating_sub(d.obtained_us)
                / 1_000_000;
            dt.min(u64::from(u32::MAX)) as u32
        };
        E1000Info {
            bdf: d.bdf,
            device_id: d.device_id,
            class: d.class,
            mac: d.mac,
            link,
            mtu: d.mtu,
            lease_secs: d.lease_secs,
            lease_age_secs: age,
            dhcp_server: d.dhcp_server,
        }
    })
}

pub fn ip_config() -> Option<([u8; 4], [u8; 4], [u8; 4], [u8; 4])> {
    DEV.get().map(|d| (d.ip, d.gateway, d.mask, d.dns)).filter(|(ip, _, _, _)| *ip != [0; 4])
}

pub fn send_raw(frame: &[u8]) -> Result<(), VirtioError> {
    let d = DEV.get().ok_or(VirtioError::NoDevice)?;
    send_raw_net(d, frame)
}

pub fn poll_rx_raw() -> Result<Option<([u8; RX_MAX_BYTES], usize)>, VirtioError> {
    let d = DEV.get().ok_or(VirtioError::NoDevice)?;
    poll_rx_net(d)
}

pub fn rx_ready() -> bool {
    DEV.get().map_or(false, rx_ready_net)
}

pub fn rx_frames() -> u64 {
    RX_FRAMES.load(Ordering::Relaxed)
}

/// 有界等一帧，形状与 `virtio::receive` 对齐。
pub fn receive(wait_ms: u64) -> Result<([u8; RX_MAX_BYTES], usize, u16, u32, u32), VirtioError> {
    let d = DEV.get().ok_or(VirtioError::NoDevice)?;
    if let Some((data, n)) = poll_rx_net(d)? {
        return Ok((data, n, 0, n as u32, 0));
    }
    if wait_ms == 0 {
        return Err(VirtioError::UsedTimeout);
    }
    let found = Cell::new(None);
    let _ = wait_u16(
        || {
            if found.get().is_some() {
                return Ok(1);
            }
            if let Ok(Some((data, n))) = poll_rx_net(d) {
                found.set(Some((data, n)));
                return Ok(1);
            }
            Ok(0)
        },
        |v| v != 0,
        wait_ms,
    );
    match found.get() {
        Some((data, n)) => Ok((data, n, 0, n as u32, 0)),
        None => Err(VirtioError::UsedTimeout),
    }
}