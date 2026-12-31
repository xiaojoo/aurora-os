//! Shared VirtIO modern-PCI transport helpers.
//!
//! The device and driver feature registers are exposed as two 32-bit pages in
//! the common configuration structure. Keeping the selection rules here gives
//! every VirtIO device the same fail-closed negotiation behaviour and makes
//! the rules testable without touching MMIO.

/// VirtIO 1.x modern transport feature. Feature bits 32 and above are read
/// and written through feature page 1.
pub const VIRTIO_F_VERSION_1: u64 = 1u64 << 32;

/// Every modern PCI VirtIO device handled by Aurora must support the 1.x
/// transport. Device-specific features can be added by each driver later.
pub const REQUIRED_TRANSPORT_FEATURES: u64 = VIRTIO_F_VERSION_1;

/// A feature selection failure. `missing` contains required bits the device
/// did not advertise.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MissingFeatures {
    pub missing: u64,
}

/// Select the features a driver may accept from a device advertisement.
/// Required bits must all be present. Optional bits are enabled only when the
/// device advertises them. Unknown device bits are deliberately ignored.
pub const fn select_features(
    device_features: u64,
    required_features: u64,
    optional_features: u64,
) -> Result<u64, MissingFeatures> {
    let missing = required_features & !device_features;
    if missing != 0 {
        return Err(MissingFeatures { missing });
    }
    Ok(required_features | (optional_features & device_features))
}

/// Return the 32-bit register value for a feature page.
pub const fn feature_word(features: u64, page: u32) -> u32 {
    match page {
        0 => features as u32,
        1 => (features >> 32) as u32,
        _ => 0,
    }
}

/// Reconstruct a 64-bit feature value from the two register pages.
pub const fn feature_bits(page0: u32, page1: u32) -> u64 {
    (page0 as u64) | ((page1 as u64) << 32)
}

/// A status read is valid after FEATURES_OK only if the device retained the
/// bit and did not enter FAILED.
pub const fn features_accepted(status: u8, features_ok: u8, failed: u8) -> bool {
    status & features_ok == features_ok && status & failed == 0
}


/// PCI vendor capabilities must fit in the conventional 256-byte configuration
/// space. Larger headers are permitted, but the notification multiplier is mandatory.
fn valid_header(ptr: u8, length: u8, extended: bool) -> bool {
    ptr >= 0x40 && ptr % 4 == 0 && length >= if extended { 20 } else { 16 }
        && u16::from(ptr) + u16::from(length) <= 256
}

/// A 64-bit memory BAR consumes two slots. Its high word can look like
/// another memory BAR, but sizing that slot separately would clobber it.
fn memory_bar_slot(bar: u8, read: impl Fn(u32) -> u32) -> bool {
    let mut slot = 0;
    while slot < 6 && slot <= u32::from(bar) {
        let raw = read(slot);
        let wide = raw & 7 == 4;
        if slot == u32::from(bar) {
            return raw != 0 && matches!(raw & 7, 0 | 4) && (!wide || slot < 5);
        }
        slot += if wide { 2 } else { 1 };
    }
    false
}

// mem_bar decodes the requested DWORD in isolation. Walk from BAR0 first:
// even a nonzero, page-aligned DWORD can be the high half of a 64-bit BAR.
fn memory_bar_base(dev: &Dev, bar: u8) -> Option<u64> {
    if !memory_bar_slot(bar, |i| dev.bar_raw(i)) {
        return None;
    }
    let (base, _) = dev.mem_bar(u32::from(bar))?;
    (base != 0 && base % PAGE as u64 == 0).then_some(base)
}

/// All direct accesses use naturally aligned 1, 2 or 4 byte transactions.
/// Check the capability boundary even when there is room left in the BAR.
pub(super) fn off_in(cap: &Cap, inner: usize, width: usize) -> Result<usize, VirtioError> {
    let bad = VirtioError::BadLen(inner);
    if !matches!(width, 1 | 2 | 4) || inner.checked_add(width).ok_or(bad)? > cap.length as usize {
        return Err(bad);
    }
    let at = (cap.offset as usize).checked_add(inner).ok_or(bad)?;
    if at % width != 0 || at.checked_add(width).is_none() {
        return Err(bad);
    }
    Ok(at)
}

#[cfg(test)]
use tests::{
    Cap, Dev, DmaHandle, DriverCtx, MmioHandle, VirtioError, PAGE,
    CAP_COMMON_CFG, CAP_NOTIFY_CFG, CAP_ISR_CFG, CAP_DEVICE_CFG, CAP_PCI_CFG,
    CC_QUEUE_DEVICE_HI, PCI_CLASS_NETWORK, PCI_CLASS_STORAGE, NC_MAC, NC_STATUS, NC_MAX_PAIRS, NC_MTU,
};

#[cfg(not(test))]
use super::{
    Cap, Dev, DmaHandle, DriverCtx, DriverError, MmioHandle, VirtioError, PAGE,
    PCI_CLASS_NETWORK, PCI_CLASS_STORAGE, NC_MAC, NC_STATUS, NC_MAX_PAIRS, NC_MTU,
    CAP_COMMON_CFG, CAP_NOTIFY_CFG, CAP_ISR_CFG, CAP_DEVICE_CFG, CAP_PCI_CFG,
    ACKNOWLEDGE, DRIVER, FEATURES_OK, DRIVER_OK, FAILED, DEVICE_NEEDS_RESET,
    CC_STATUS, CC_DFSELECT, CC_DF, CC_GFSELECT, CC_GF, CC_QUEUE_DEVICE_HI,
    queue,
};

/// The PCI header is shared by block, network and GPU devices. Follow only
/// aligned pointers, check lengths before reading fields, and keep the first
/// supported instance of each capability type (VirtIO PCI §4.1.4).
pub(super) fn read_caps(dev: &Dev) -> Result<(u8, [Cap; 8]), VirtioError> {
    // Only a type 0 header has six BARs. Check Status.Capabilities List
    // before interpreting byte 0x34 as the first conventional pointer.
    if dev.hdr & 0x7f != 0 || dev.cfg32(4) & (1 << 20) == 0 {
        return Err(VirtioError::NoCommonCap);
    }
    let mut caps = [Cap { cfg_type: 0, bar: 0, offset: 0, length: 0, notify_mult: 0 }; 8];
    let mut n = 0;
    let mut ptr = dev.cfg_byte(0x34);
    let mut visited = 0u64;
    let mut occupied = 0u64;
    while ptr != 0 {
        if ptr < 0x40 || ptr % 4 != 0 {
            return Err(VirtioError::BadCapability(ptr));
        }
        let bit = 1u64 << (ptr >> 2);
        if visited & bit != 0 {
            return Err(VirtioError::CapLoop);
        }
        if occupied & bit != 0 {
            return Err(VirtioError::BadCapability(ptr));
        }
        visited |= bit;
        let at = u32::from(ptr);
        let header = dev.cfg32(at);
        ptr = (header >> 8) as u8;
        if header as u8 != 0x09 {
            continue;
        }
        let kind = (header >> 24) as u8;
        if !(CAP_COMMON_CFG..=CAP_PCI_CFG).contains(&kind) {
            continue;
        }
        let len = (header >> 16) as u8;
        if !valid_header(at as u8, len, matches!(kind, CAP_NOTIFY_CFG | CAP_PCI_CFG)) {
            return Err(VirtioError::BadCapability(at as u8));
        }
        // A chain can run backwards. Check both a new pointer into an old
        // body and a new body that would consume an earlier header.
        let words = u32::from(len).div_ceil(4);
        let body = ((1u64 << words) - 1) << (at / 4);
        if body & (visited ^ bit) != 0 {
            return Err(VirtioError::BadCapability(at as u8));
        }
        occupied |= body;
        if caps[..n].iter().any(|c| c.cfg_type == kind) {
            continue;
        }
        let bar = dev.cfg_byte(at + 4);
        // An unsupported I/O alternative must not shadow a later MMIO
        // capability. PCI_CFG contains writable selectors, not a mapping.
        if kind != CAP_PCI_CFG && memory_bar_base(dev, bar).is_none() {
            continue;
        }
        caps[n] = Cap {
            cfg_type: kind, bar,
            offset: dev.cfg32(at + 8), length: dev.cfg32(at + 12),
            notify_mult: if kind == CAP_NOTIFY_CFG { dev.cfg32(at + 16) } else { 0 },
        };
        if kind != CAP_PCI_CFG {
            let cap = caps[n];
            if !valid_layout(dev, cap) {
                return Err(VirtioError::BadCapability(at as u8));
            }
            for prior in &caps[..n] {
                if prior.cfg_type != CAP_PCI_CFG && prior.bar == bar
                    && u64::from(prior.offset) < u64::from(cap.offset) + u64::from(cap.length)
                    && u64::from(cap.offset) < u64::from(prior.offset) + u64::from(prior.length)
                {
                    return Err(VirtioError::BadCapability(at as u8));
                }
            }
        }
        n += 1;
    }
    Ok((n as u8, caps))
}

pub(super) fn find_cap(caps: &[Cap; 8], n: u8, cfg_type: u8) -> Option<Cap> {
    caps[..usize::from(n)].iter().copied().find(|c| c.cfg_type == cfg_type)
}

fn valid_layout(dev: &Dev, cap: Cap) -> bool {
    let (required, align) = match cap.cfg_type {
        CAP_COMMON_CFG => ((CC_QUEUE_DEVICE_HI + 4) as u32, 4),
        CAP_NOTIFY_CFG => {
            let mult = cap.notify_mult;
            if mult != 0 && (mult < 2 || !mult.is_power_of_two()) {
                return false;
            }
            (2, 2)
        }
        CAP_ISR_CFG => (1, 1),
        CAP_DEVICE_CFG => match dev.class() {
            PCI_CLASS_STORAGE => (8, 4), // capacity
            PCI_CLASS_NETWORK => (6, 4), // MAC, remaining fields are optional
            0x03 => (12, 4),             // GPU num_scanouts at offset 8
            _ => (4, 4),
        },
        _ => return false,
    };
    cap.offset % align == 0 && cap.length >= required
}

#[cfg(not(test))]
pub(crate) fn poll_budget() -> u64 {
    super::tsc_hz().unwrap_or(4_000_000_000).saturating_mul(2)
}

#[cfg(not(test))]
pub(super) fn poll<T: Copy>(
    read: impl Fn() -> Result<T, DriverError>,
    done: impl Fn(T) -> bool,
) -> Result<Option<T>, VirtioError> {
    let start = crate::instructions::rdtsc();
    let budget = poll_budget();
    loop {
        let value = read()?;
        if done(value) {
            return Ok(Some(value));
        }
        if crate::instructions::rdtsc().wrapping_sub(start) >= budget {
            return Ok(None);
        }
        core::hint::spin_loop();
    }
}

#[cfg(not(test))]
fn reset(ctx: &DriverCtx, mmio: MmioHandle, cc: usize) -> Result<(), VirtioError> {
    ctx.write8(mmio, cc + CC_STATUS, 0)?;
    if poll(|| ctx.read8(mmio, cc + CC_STATUS), |v| v == 0)?.is_none() {
        return Err(VirtioError::StatusStuck(ctx.read8(mmio, cc + CC_STATUS)?));
    }
    Ok(())
}

#[cfg(not(test))]
pub(super) fn handshake(ctx: &DriverCtx, mmio: MmioHandle, cc: usize) -> Result<(), VirtioError> {
    negotiate(ctx, mmio, cc, 0).map(|_| ())
}

#[cfg(not(test))]
fn negotiate(
    ctx: &DriverCtx, mmio: MmioHandle, cc: usize, optional: u64,
) -> Result<(u64, u64), VirtioError> {
    reset(ctx, mmio, cc)?;
    ctx.write8(mmio, cc + CC_STATUS, ACKNOWLEDGE)?;
    ctx.write8(mmio, cc + CC_STATUS, ACKNOWLEDGE | DRIVER)?;
    ctx.write32(mmio, cc + CC_DFSELECT, 0)?;
    let df0 = ctx.read32(mmio, cc + CC_DF)?;
    ctx.write32(mmio, cc + CC_DFSELECT, 1)?;
    let df1 = ctx.read32(mmio, cc + CC_DF)?;
    let offered = feature_bits(df0, df1);
    let accepted = select_features(offered, REQUIRED_TRANSPORT_FEATURES, optional)
        .map_err(|e| VirtioError::MissingFeatures(e.missing))?;
    for page in 0..=1 {
        let word = feature_word(accepted, page);
        ctx.write32(mmio, cc + CC_GFSELECT, page)?;
        ctx.write32(mmio, cc + CC_GF, word)?;
        let back = ctx.read32(mmio, cc + CC_GF)?;
        if back != word {
            return Err(VirtioError::DeviceRefused(back));
        }
    }
    set_status(ctx, mmio, cc, ACKNOWLEDGE | DRIVER | FEATURES_OK)?;
    Ok((offered, accepted))
}

#[cfg(not(test))]
pub(super) fn set_status(
    ctx: &DriverCtx, mmio: MmioHandle, cc: usize, want: u8,
) -> Result<(), VirtioError> {
    ctx.write8(mmio, cc + CC_STATUS, want)?;
    let now = ctx.read8(mmio, cc + CC_STATUS)?;
    if !features_accepted(now, want, FAILED | DEVICE_NEEDS_RESET) {
        return Err(VirtioError::DeviceRefused(u32::from(now)));
    }
    Ok(())
}

/// All capabilities on the same BAR share one mapping. Mapping failures
/// unwind independently of negotiation, before any DMA can be published.
struct MappedBar {
    handle: MmioHandle,
    base: u64,
    end: u64,
}

pub(super) struct Windows([Option<MappedBar>; 6]);

impl Windows {
    pub(super) fn map(ctx: &DriverCtx, caps: &[Cap]) -> Result<Self, VirtioError> {
        let mut windows = Self([const { None }; 6]);
        for &cap in caps {
            if let Err(error) = windows.map_one(ctx, cap) {
                windows.release(ctx)?;
                return Err(error);
            }
        }
        Ok(windows)
    }

    fn map_one(&mut self, ctx: &DriverCtx, cap: Cap) -> Result<(), VirtioError> {
        if cap.cfg_type == CAP_PCI_CFG {
            return Ok(());
        }
        let index = usize::from(cap.bar);
        let bad = VirtioError::BadBar(cap.bar);
        if self.0.get(index).ok_or(bad)?.is_none() {
            // Recheck the live slot before map_mmio writes sizing masks.
            let base = memory_bar_base(&ctx.device(), cap.bar).ok_or(bad)?;
            let handle = ctx.map_mmio(cap.bar)?;
            // Record ownership before even querying the size. The outer
            // rollback must include this handle if any later step fails.
            self.0[index] = Some(MappedBar { handle, base, end: base });
            let size = ctx.mmio_len(handle)? as u64;
            let end = base.checked_add(size).ok_or(bad)?;
            if !size.is_power_of_two() || base % size != 0
                || self.0.iter().flatten().any(|other| other.base < end && base < other.end)
            {
                return Err(bad);
            }
            self.0[index] = Some(MappedBar { handle, base, end });
        }
        let bar = self.0[index].as_ref().ok_or(bad)?;
        let size = bar.end - bar.base;
        if u64::from(cap.offset) + u64::from(cap.length) > size {
            return Err(VirtioError::StructBeyondBar {
                cap: cap.cfg_type, off: cap.offset, len: cap.length, size,
            });
        }
        Ok(())
    }

    pub(super) fn handle(&self, cap: Cap) -> Result<MmioHandle, VirtioError> {
        self.0.get(usize::from(cap.bar)).and_then(Option::as_ref)
            .map(|bar| bar.handle).ok_or(VirtioError::BadBar(cap.bar))
    }

    pub(super) fn release(self, ctx: &DriverCtx) -> Result<(), VirtioError> {
        let mut result = Ok(());
        for bar in self.0.into_iter().flatten() {
            result = result.and(ctx.release_mmio(bar.handle).map_err(VirtioError::Ctx));
        }
        result
    }
}

/// One device, up to two independent queues (block, network RX/TX or GPU
/// control/cursor). Keep every allocated DMA handle until a confirmed reset.
pub(crate) struct Transport {
    windows: Windows,
    pub(super) mmio: MmioHandle,
    pub(super) cc: usize,
    pub(super) doorbell: MmioHandle,
    pub(super) notify: Cap,
    pub(super) config: MmioHandle,
    pub(super) dc: Cap,
    dma: [Option<DmaHandle>; 2],
}

pub(super) struct NetConfig {
    pub(super) cfg_raw: [u8; 16],
    pub(super) mac: [u8; 6],
    pub(super) mac_width_ok: bool,
    pub(super) link: u16,
    pub(super) max_pairs: u16,
    pub(super) mtu: u16,
    pub(super) pairs_width_ok: Option<bool>,
}

impl Transport {
    fn map(ctx: &DriverCtx, dev: &Dev) -> Result<Self, VirtioError> {
        let (n, caps) = read_caps(dev)?;
        let required = |kind| find_cap(&caps, n, kind).ok_or(VirtioError::NoCommonCap);
        let common = required(CAP_COMMON_CFG)?;
        let notify = required(CAP_NOTIFY_CFG)?;
        required(CAP_ISR_CFG)?;
        let dc = required(CAP_DEVICE_CFG)?;
        let windows = Windows::map(ctx, &caps[..usize::from(n)])?;
        let handles = (windows.handle(common), windows.handle(notify), windows.handle(dc));
        let (Ok(mmio), Ok(doorbell), Ok(config)) = handles else {
            windows.release(ctx)?;
            return Err(VirtioError::NoCommonCap);
        };
        Ok(Self {
            windows, mmio, cc: common.offset as usize, doorbell, notify, config, dc, dma: [None; 2],
        })
    }

    pub(super) fn read_net_config(&self, ctx: &DriverCtx) -> Result<NetConfig, VirtioError> {
        let cfg_len = self.dc.length;
        // The device may expose just the MAC. Keep absent diagnostic bytes at
        // the existing 0xff sentinel, without reading past DEVICE_CFG.
        let mut cfg_raw = [0xFFu8; 16];
        for (i, b) in cfg_raw.iter_mut().take(cfg_len as usize).enumerate() {
            *b = self.config_read8(ctx, i)?;
        }
        let mut mac = [0u8; 6];
        mac.copy_from_slice(&cfg_raw[0..6]);
        // 宽度证人：`mac[6]` 跨了 dword 边界，所以"逐字节读"与"`dword(0)` + `word(4)`"必须同数。
        // 这一格钉的是偏移与字节序；值本身对不对由 pcap 那台仪器判
        let mac_d0 = self.config_read32(ctx, NC_MAC)?;
        let mac_w4 = self.config_read16(ctx, NC_MAC + 4)?;
        let by_width = [
            (mac_d0 & 0xFF) as u8,
            ((mac_d0 >> 8) & 0xFF) as u8,
            ((mac_d0 >> 16) & 0xFF) as u8,
            ((mac_d0 >> 24) & 0xFF) as u8,
            (mac_w4 & 0xFF) as u8,
            ((mac_w4 >> 8) & 0xFF) as u8,
        ];
        let mac_width_ok = by_width == mac;
        let optional_word = |off: usize| {
            if off.checked_add(2).ok_or(VirtioError::BadLen(off))? <= cfg_len as usize {
                self.config_read16(ctx, off)
            } else {
                Ok(u16::MAX)
            }
        };
        let link = optional_word(NC_STATUS)?;
        let max_pairs = optional_word(NC_MAX_PAIRS)?;
        let mtu = optional_word(NC_MTU)?;
        // A partial or all-ones pair is not a width witness (ADR-032).
        let pairs_width_ok = if cfg_len >= 12 && cfg_raw[8..12] != [0xFF; 4] {
            let pair_dword = self.config_read32(ctx, NC_MAX_PAIRS)?;
            Some(pair_dword == u32::from(max_pairs) | (u32::from(mtu) << 16))
        } else {
            None
        };

        Ok(NetConfig {
            cfg_raw, mac, mac_width_ok, link, max_pairs, mtu, pairs_width_ok,
        })
    }

    pub(super) fn config_read8(&self, ctx: &DriverCtx, off: usize) -> Result<u8, VirtioError> {
        Ok(ctx.read8(self.config, off_in(&self.dc, off, 1)?)?)
    }

    pub(super) fn config_read16(&self, ctx: &DriverCtx, off: usize) -> Result<u16, VirtioError> {
        Ok(ctx.read16(self.config, off_in(&self.dc, off, 2)?)?)
    }

    pub(crate) fn config_read32(&self, ctx: &DriverCtx, off: usize) -> Result<u32, VirtioError> {
        Ok(ctx.read32(self.config, off_in(&self.dc, off, 4)?)?)
    }

    #[cfg(any(test, feature = "virtio-gpu"))]
    pub(crate) fn config_write32(
        &self, ctx: &DriverCtx, off: usize, value: u32,
    ) -> Result<(), VirtioError> {
        Ok(ctx.write32(self.config, off_in(&self.dc, off, 4)?, value)?)
    }
}

#[cfg(not(test))]
impl Transport {
    pub(crate) fn open(ctx: &DriverCtx, dev: &Dev) -> Result<Self, VirtioError> {
        Self::open_with_features(ctx, dev, 0).map(|(transport, _, _)| transport)
    }

    /// Return the actual device offer and the two verified driver feature words.
    pub(crate) fn open_with_features(
        ctx: &DriverCtx, dev: &Dev, optional: u64,
    ) -> Result<(Self, u64, u64), VirtioError> {
        if dev.vendor != super::VENDOR || ctx.device().bdf != dev.bdf {
            return Err(VirtioError::NoDevice);
        }
        let transport = Self::map(ctx, dev)?;
        let (offered, accepted) = match negotiate(ctx, transport.mmio, transport.cc, optional) {
            Ok(bits) => bits,
            Err(error) => {
                let reset_result = transport.reset(ctx);
                transport.windows.release(ctx)?;
                reset_result?;
                return Err(error);
            }
        };
        Ok((transport, offered, accepted))
    }

    /// Boot-time block/network bindings keep their mappings for the device's
    /// lifetime. Until publication, every error goes through the same rollback.
    pub(super) fn bind(
        ctx: &DriverCtx,
        init: impl FnOnce(&mut Self) -> Result<(), VirtioError>,
    ) -> Result<(), VirtioError> {
        let mut transport = Self::open(ctx, &ctx.device())?;
        if let Err(error) = init(&mut transport) {
            transport.shutdown(ctx)?;
            return Err(error);
        }
        Ok(())
    }

    pub(super) fn ring(
        &mut self, ctx: &DriverCtx, index: u16, pages: usize, required: u16,
    ) -> Result<queue::Ring, VirtioError> {
        let slot = self.dma.get_mut(index as usize).ok_or(VirtioError::BadQueue(index))?;
        if slot.is_some() {
            return Err(VirtioError::BadQueue(index));
        }
        let bytes = pages.checked_mul(super::PAGE).ok_or(VirtioError::BadLen(pages))?;
        let dma = ctx.alloc_dma(bytes)?;
        *slot = Some(dma);
        queue::setup_vq(ctx, self.mmio, self.cc, dma, index, self.notify, required)
    }

    #[cfg(feature = "virtio-gpu")]
    pub(crate) fn setup_queue(
        &mut self, ctx: &DriverCtx, index: u16,
    ) -> Result<queue::SplitQueue, VirtioError> {
        let ring = self.ring(ctx, index, super::DMA_PAGES, 2)?;
        queue::SplitQueue::polled(ctx, ring, index, self.doorbell)
    }

    pub(crate) fn finish_init(&self, ctx: &DriverCtx) -> Result<(), VirtioError> {
        set_status(ctx, self.mmio, self.cc, ACKNOWLEDGE | DRIVER | FEATURES_OK | DRIVER_OK)
    }

    pub(crate) fn reset(&self, ctx: &DriverCtx) -> Result<(), VirtioError> {
        reset(ctx, self.mmio, self.cc)
    }

    pub(crate) fn shutdown(self, ctx: &DriverCtx) -> Result<(), VirtioError> {
        // Failure to observe a reset must leave all potentially live DMA pinned.
        self.reset(ctx)?;
        let mut result = Ok(());
        for dma in self.dma.into_iter().flatten() {
            result = result.and(ctx.release_dma(dma).map_err(VirtioError::Ctx));
        }
        self.windows.release(ctx).and(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_one_is_required() {
        assert_eq!(
            select_features(0, REQUIRED_TRANSPORT_FEATURES, 0),
            Err(MissingFeatures {
                missing: VIRTIO_F_VERSION_1,
            })
        );
        assert_eq!(
            select_features(VIRTIO_F_VERSION_1, REQUIRED_TRANSPORT_FEATURES, 0),
            Ok(VIRTIO_F_VERSION_1)
        );
    }

    #[test]
    fn optional_bits_are_intersected() {
        let optional = 1u64 | (1u64 << 40);
        assert_eq!(
            select_features(
                VIRTIO_F_VERSION_1 | 1,
                REQUIRED_TRANSPORT_FEATURES,
                optional
            ),
            Ok(VIRTIO_F_VERSION_1 | 1)
        );
    }

    #[test]
    fn feature_pages_round_trip() {
        let bits = VIRTIO_F_VERSION_1 | 0xA5A5_0001;
        assert_eq!(
            feature_bits(feature_word(bits, 0), feature_word(bits, 1)),
            bits
        );
        assert_eq!(feature_word(bits, 2), 0);
    }

    #[test]
    fn status_validation_is_fail_closed() {
        assert!(features_accepted(8, 8, 128));
        assert!(!features_accepted(0, 8, 128));
        assert!(!features_accepted(136, 8, 128));
        assert!(!features_accepted(8, 11, 192));
        assert!(!features_accepted(75, 11, 192));
        assert!(features_accepted(11, 11, 192));
    }

    #[test]
    fn capability_cannot_address_a_high_word_or_io_port() {
        let bars = [0x8000_000c, 0x4000, 0xc001, 0xa000_0000, 0x6, 0x4];
        let supported = |bar| memory_bar_slot(bar, |i| bars[i as usize]);
        assert!(supported(0));
        assert!(!supported(1)); // High word of BAR0 is not another BAR.
        assert!(!supported(2)); // Port I/O.
        assert!(supported(3));
        assert!(!supported(4)); // Reserved memory type.
        assert!(!supported(5)); // No room for high word.
        assert!(!supported(6));
    }

    #[test]
    fn cap_headers_and_register_widths_are_checked() {
        assert!(valid_header(0xec, 20, true));
        assert!(!valid_header(0xec, 16, true));
        assert!(!valid_header(0xf0, 20, true));
        assert!(!valid_header(0xea, 20, true));
    }

    use std::cell::RefCell;

    // The host crate includes this file without the kernel. Only the PCI
    // image and DriverCtx boundary are simulated. read_caps, Windows,
    // Transport::map and the register accessors above are production code.
    pub(super) const PAGE: usize = 4096;
    pub(super) const CC_QUEUE_DEVICE_HI: usize = 0x34;
    pub(super) const PCI_CLASS_STORAGE: u8 = 1;
    pub(super) const PCI_CLASS_NETWORK: u8 = 2;
    pub(super) const NC_MAC: usize = 0;
    pub(super) const NC_STATUS: usize = 6;
    pub(super) const NC_MAX_PAIRS: usize = 8;
    pub(super) const NC_MTU: usize = 10;
    pub(super) const CAP_COMMON_CFG: u8 = 1;
    pub(super) const CAP_NOTIFY_CFG: u8 = 2;
    pub(super) const CAP_ISR_CFG: u8 = 3;
    pub(super) const CAP_DEVICE_CFG: u8 = 4;
    pub(super) const CAP_PCI_CFG: u8 = 5;

    #[derive(Clone, Copy, Debug)]
    pub(super) struct Cap {
        pub cfg_type: u8,
        pub bar: u8,
        pub offset: u32,
        pub length: u32,
        pub notify_mult: u32,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(super) enum VirtioError {
        NoCommonCap,
        CapLoop,
        BadCapability(u8),
        BadBar(u8),
        BadLen(usize),
        StructBeyondBar { cap: u8, off: u32, len: u32, size: u64 },
        Ctx(u8),
    }

    impl From<u8> for VirtioError {
        fn from(code: u8) -> Self { Self::Ctx(code) }
    }

    #[derive(Clone, Copy)]
    pub(super) struct Dev {
        pub hdr: u8,
        words: [u32; 64],
    }

    impl Dev {
        fn split() -> Self {
            let mut words = [0; 64];
            words[1] = 1 << 20;
            words[2] = 3 << 24;
            // No BAR0. BAR4 is a 64-bit BAR above 4 GiB. All four direct
            // capabilities have the same (or nearly the same) offset.
            words[4..10].copy_from_slice(&[0, 0x1000, 0x2000, 0x3000, 0x0c, 1]);
            words[0x34 / 4] = 0x40;
            words[16..38].copy_from_slice(&[
                0x0110_5009, 4, 0x100, 56,
                0x0214_6409, 2, 0x100, 16, 4,
                0x0310_7409, 1, 0x103, 1,
                0x0410_8409, 3, 0x100, 12,
                0x0514_0009, 0, 0, 0, 0,
            ]);
            Self { hdr: 0x80, words }
        }

        pub fn class(&self) -> u8 { (self.words[2] >> 24) as u8 }
        pub fn cfg32(&self, reg: u32) -> u32 {
            assert_eq!(reg % 4, 0);
            self.words[reg as usize / 4]
        }
        pub fn cfg_byte(&self, reg: u32) -> u8 {
            (self.cfg32(reg & !3) >> (8 * (reg & 3))) as u8
        }
        pub fn bar_raw(&self, bar: u32) -> u32 {
            assert!(bar < 6);
            self.words[4 + bar as usize]
        }
        pub fn mem_bar(&self, bar: u32) -> Option<(u64, bool)> {
            let raw = self.bar_raw(bar);
            let wide = raw & 7 == 4;
            let mut base = u64::from(raw & !15);
            if wide {
                base |= u64::from(self.bar_raw(bar + 1)) << 32;
            }
            Some((base, wide))
        }
    }

    pub(super) type MmioHandle = u8;
    pub(super) type DmaHandle = ();

    #[derive(Debug, PartialEq)]
    enum Event {
        Map(u8),
        Release(u8),
        Read(u8, usize, usize),
        Write32(u8, usize, u32),
    }

    pub(super) struct DriverCtx {
        dev: Dev,
        events: RefCell<Vec<Event>>,
        fail_map: Option<u8>,
        fail_len: Option<u8>,
        fail_release: Option<u8>,
    }

    impl DriverCtx {
        fn new(dev: Dev) -> Self {
            Self { dev, events: RefCell::default(), fail_map: None, fail_len: None, fail_release: None }
        }
        pub fn device(&self) -> Dev { self.dev }
        pub fn map_mmio(&self, bar: u8) -> Result<MmioHandle, u8> {
            if self.fail_map == Some(bar) { return Err(bar); }
            self.events.borrow_mut().push(Event::Map(bar));
            Ok(bar + 10)
        }
        pub fn mmio_len(&self, h: MmioHandle) -> Result<usize, u8> {
            if self.fail_len == Some(h) { return Err(h); }
            Ok(if h == 14 { 16384 } else { 4096 })
        }
        pub fn release_mmio(&self, h: MmioHandle) -> Result<(), u8> {
            self.events.borrow_mut().push(Event::Release(h));
            if self.fail_release == Some(h) { return Err(h); }
            Ok(())
        }
        pub fn read8(&self, h: MmioHandle, at: usize) -> Result<u8, u8> {
            self.events.borrow_mut().push(Event::Read(h, at, 1));
            Ok(1)
        }
        pub fn read16(&self, h: MmioHandle, at: usize) -> Result<u16, u8> {
            self.events.borrow_mut().push(Event::Read(h, at, 2));
            Ok(2)
        }
        pub fn read32(&self, h: MmioHandle, at: usize) -> Result<u32, u8> {
            self.events.borrow_mut().push(Event::Read(h, at, 4));
            Ok(4)
        }
        pub fn write32(&self, h: MmioHandle, at: usize, value: u32) -> Result<(), u8> {
            self.events.borrow_mut().push(Event::Write32(h, at, value));
            Ok(())
        }
    }

    #[test]
    fn pci_chain_is_bounded_and_non_overlapping() {
        use VirtioError::*;
        let mut dev = Dev::split();
        dev.hdr = 1;
        assert_eq!(read_caps(&dev).unwrap_err(), NoCommonCap);
        dev.hdr = 0;
        dev.words[1] = 0;
        assert_eq!(read_caps(&dev).unwrap_err(), NoCommonCap);
        for (index, value, error) in [
            (13, 0x3c, BadCapability(0x3c)),
            (13, 0x41, BadCapability(0x41)),
            (16, 0x0110_4009, CapLoop),
            (33, 0x0514_5009, CapLoop),
            (16, 0x0110_4409, BadCapability(0x44)),
            (20, 0x0210_6409, BadCapability(0x50)),
            (33, 0x0510_0009, BadCapability(0x84)),
        ] {
            let mut dev = Dev::split();
            dev.words[index] = value;
            assert_eq!(read_caps(&dev).unwrap_err(), error);
        }
        let mut dev = Dev::split();
        dev.words[13] = 0xfc;
        dev.words[63] = 0x0214_0009;
        assert_eq!(read_caps(&dev).unwrap_err(), BadCapability(0xfc));
        dev.words[63] = 0x0000_f005; // non-VirtIO header inside the following body
        dev.words[60] = 0x0110_0009;
        assert_eq!(read_caps(&dev).unwrap_err(), BadCapability(0xf0));
    }

    #[test]
    fn pci_first_supported_memory_alternative_wins() {
        let mut dev = Dev::split();
        dev.words[13] = 0xa0;
        dev.words[4] = 0xc001; // I/O BAR0, before the supported BAR4
        dev.words[40..44].copy_from_slice(&[0x0110_4009, 0, 0, 56]);
        dev.words[33] = 0x0514_b009;
        dev.words[44..48].copy_from_slice(&[0x0110_c009, 3, 0, 56]);
        dev.words[48] = 0x7f04_0009; // unknown vendor type
        let (n, caps) = read_caps(&dev).unwrap();
        assert_eq!(n, 5);
        assert_eq!(find_cap(&caps, n, 1).unwrap().bar, 4);
        for invalid in [0, 5, 6, 255] {
            let mut dev = Dev::split();
            dev.words[17] = invalid;
            let ctx = DriverCtx::new(dev);
            assert_eq!(Transport::map(&ctx, &dev).err(), Some(VirtioError::NoCommonCap));
            assert!(ctx.events.borrow().is_empty());
        }
    }

    #[test]
    fn pci_routes_each_capability_to_its_own_bar() {
        use Event::*;
        let dev = Dev::split();
        let ctx = DriverCtx::new(dev);
        let t = Transport::map(&ctx, &dev).unwrap();
        assert_eq!((t.mmio, t.cc), (14, 0x100));
        assert_eq!((t.doorbell, t.notify.offset, t.notify.notify_mult), (12, 0x100, 4));
        assert_eq!(t.config, 13);
        let (n, caps) = read_caps(&dev).unwrap();
        let isr = find_cap(&caps, n, CAP_ISR_CFG).unwrap();
        ctx.read8(t.windows.handle(isr).unwrap(), off_in(&isr, 0, 1).unwrap()).unwrap();
        assert!(t.dma.iter().all(Option::is_none));
        t.config_read8(&ctx, 11).unwrap();
        t.config_read16(&ctx, 10).unwrap();
        t.config_read32(&ctx, 8).unwrap();
        t.config_write32(&ctx, 4, 1).unwrap();
        t.windows.release(&ctx).unwrap();
        assert_eq!(*ctx.events.borrow(), [
            Map(4), Map(2), Map(1), Map(3), Read(11, 0x103, 1),
            Read(13, 0x10b, 1), Read(13, 0x10a, 2), Read(13, 0x108, 4),
            Write32(13, 0x104, 1), Release(11), Release(12), Release(13), Release(14),
        ]);
    }

    #[test]
    fn pci_shared_bar_reuses_mapping_and_rejects_overlap() {
        let mut dev = Dev::split();
        // QEMU block shape with descending pointers, PCI_CFG bar=0, len=0.
        dev.words[2] = 1 << 24;
        dev.words[13] = 0x84;
        dev.words[16..33].copy_from_slice(&[
            0x0110_0009, 4, 0, 4096,
            0x0214_4009, 4, 0x3000, 4096, 4,
            0x0310_5009, 4, 0x1000, 4096,
            0x0410_6409, 4, 0x2000, 4096,
        ]);
        dev.words[33] = 0x0514_7409;
        let ctx = DriverCtx::new(dev);
        let t = Transport::map(&ctx, &dev).unwrap();
        assert_eq!((t.mmio, t.config, t.doorbell), (14, 14, 14));
        t.windows.release(&ctx).unwrap();
        assert_eq!(*ctx.events.borrow(), [Event::Map(4), Event::Release(14)]);
        dev.words[27] = 4095;
        assert_eq!(read_caps(&dev).unwrap_err(), VirtioError::BadCapability(0x40));
    }

    #[test]
    fn pci_high_word_is_not_a_bar_even_when_page_aligned() {
        use Event::*;
        let mut dev = Dev::split();
        // BAR4 and BAR1 share the same low address bits, but not the same
        // physical range. BAR5 looks like a valid 32-bit BAR in isolation.
        dev.words[5] = 0x4000;
        dev.words[8] = 0x400c;
        dev.words[9] = 0x4000;
        assert_eq!(memory_bar_base(&dev, 4), Some(0x4000_0000_4000));
        let ctx = DriverCtx::new(dev);
        Transport::map(&ctx, &dev).unwrap().windows.release(&ctx).unwrap();
        assert_eq!(*ctx.events.borrow(), [
            Map(4), Map(2), Map(1), Map(3), Release(11), Release(12), Release(13), Release(14),
        ]);
        dev.words[17] = 5;
        let ctx = DriverCtx::new(dev);
        assert_eq!(Transport::map(&ctx, &dev).err(), Some(VirtioError::NoCommonCap));
        assert!(ctx.events.borrow().is_empty());

        // The live BAR1 became 64-bit after discovery. BAR2 must never be
        // sized as NOTIFY, and the already mapped common window must unwind.
        let dev = Dev::split();
        let mut live = dev;
        live.words[5] = 0x1004;
        let ctx = DriverCtx::new(live);
        assert_eq!(Transport::map(&ctx, &dev).err(), Some(VirtioError::BadBar(2)));
        assert_eq!(*ctx.events.borrow(), [Map(4), Release(14)]);
    }

    #[test]
    fn pci_reused_bar_checks_every_range_and_releases_once() {
        use Event::*;
        let mut dev = Dev::split();
        // BAR5 is now an independent slot. Only NOTIFY and DEVICE share BAR3.
        dev.words[8] = 0x4000;
        dev.words[9] = 0x5000;
        dev.words[17] = 5;
        dev.words[18] = 0x80;
        dev.words[21] = 3;
        dev.words[22] = 0x40;
        dev.words[31] = 0xff4;
        let ctx = DriverCtx::new(dev);
        let t = Transport::map(&ctx, &dev).unwrap();
        assert_eq!((t.mmio, t.cc), (15, 0x80));
        assert_eq!((t.doorbell, t.notify.offset), (13, 0x40));
        assert_eq!((t.config, t.dc.offset), (13, 0xff4));
        t.config_read32(&ctx, 8).unwrap();
        t.windows.release(&ctx).unwrap();
        assert_eq!(*ctx.events.borrow(), [
            Map(5), Map(3), Map(1), Read(13, 0xffc, 4), Release(11), Release(13), Release(15),
        ]);

        dev.words[32] += 1;
        let ctx = DriverCtx::new(dev);
        assert_eq!(Transport::map(&ctx, &dev).err(), Some(VirtioError::StructBeyondBar {
            cap: 4, off: 0xff4, len: 13, size: 4096,
        }));
        assert_eq!(*ctx.events.borrow(), [
            Map(5), Map(3), Map(1), Release(11), Release(13), Release(15),
        ]);
    }

    #[test]
    fn pci_layout_rejects_short_or_misaligned_windows() {
        for (index, value, at) in [
            (18, 2, 0x40), (19, 55, 0x40), (22, 1, 0x50), (23, 1, 0x50),
            (24, 1, 0x50), (24, 6, 0x50), (28, 0, 0x64), (31, 2, 0x74), (32, 11, 0x74),
        ] {
            let mut dev = Dev::split();
            dev.words[index] = value;
            assert_eq!(read_caps(&dev).unwrap_err(), VirtioError::BadCapability(at));
        }
        for (class, minimum) in [(1, 8), (2, 6), (3, 12)] {
            let mut dev = Dev::split();
            dev.words[2] = class << 24;
            dev.words[24] = 0; // shared doorbell
            dev.words[32] = minimum;
            let ctx = DriverCtx::new(dev);
            Transport::map(&ctx, &dev).unwrap().windows.release(&ctx).unwrap();
            dev.words[32] -= 1;
            assert_eq!(read_caps(&dev).unwrap_err(), VirtioError::BadCapability(0x74));
        }
    }

    #[test]
    fn pci_net_reads_only_complete_optional_fields() {
        use Event::Read;
        for len in 6..=17 {
            let mut dev = Dev::split();
            dev.words[2] = 2 << 24;
            dev.words[32] = len;
            let ctx = DriverCtx::new(dev);
            let t = Transport::map(&ctx, &dev).unwrap();
            ctx.events.borrow_mut().clear();
            let cfg = t.read_net_config(&ctx).unwrap();
            let bytes = (len as usize).min(16);
            let mut raw = [0xff; 16];
            raw[..bytes].fill(1);
            assert_eq!(cfg.cfg_raw, raw);
            assert_eq!(cfg.mac, [1; 6]);
            // The mock returns the access width, deliberately disagreeing
            // with repeated byte reads. Absent words must still be 0xffff.
            assert!(!cfg.mac_width_ok);
            assert_eq!(cfg.link, if len >= 8 { 2 } else { u16::MAX });
            assert_eq!(cfg.max_pairs, if len >= 10 { 2 } else { u16::MAX });
            assert_eq!(cfg.mtu, if len >= 12 { 2 } else { u16::MAX });
            assert_eq!(cfg.pairs_width_ok, (len >= 12).then_some(false));
            let mut reads: Vec<_> = (0..bytes).map(|i| Read(13, 0x100 + i, 1)).collect();
            reads.extend([Read(13, 0x100, 4), Read(13, 0x104, 2)]);
            if len >= 8 { reads.push(Read(13, 0x106, 2)); }
            if len >= 10 { reads.push(Read(13, 0x108, 2)); }
            if len >= 12 { reads.extend([Read(13, 0x10a, 2), Read(13, 0x108, 4)]); }
            assert_eq!(*ctx.events.borrow(), reads, "DEVICE_CFG length={len}");
            t.windows.release(&ctx).unwrap();
        }
    }

    #[test]
    fn pci_config_access_stops_at_the_capability_end() {
        let dev = Dev::split();
        let ctx = DriverCtx::new(dev);
        let t = Transport::map(&ctx, &dev).unwrap();
        let before = ctx.events.borrow().len();
        for off in [1, 10, 12, usize::MAX - 3] {
            assert_eq!(t.config_read32(&ctx, off), Err(VirtioError::BadLen(off)));
            assert_eq!(t.config_write32(&ctx, off, 1), Err(VirtioError::BadLen(off)));
        }
        assert!(t.config_read16(&ctx, 11).is_err());
        assert!(t.config_read8(&ctx, 12).is_err());
        assert!(off_in(&t.dc, 0, 0).is_err());
        assert!(off_in(&t.dc, 0, 8).is_err());
        assert_eq!(ctx.events.borrow().len(), before);
        t.windows.release(&ctx).unwrap();
    }

    #[test]
    fn pci_failed_mapping_releases_every_acquired_handle() {
        use Event::*;
        let dev = Dev::split();
        let mut ctx = DriverCtx::new(dev);
        ctx.fail_map = Some(1);
        assert_eq!(Transport::map(&ctx, &dev).err(), Some(VirtioError::Ctx(1)));
        assert_eq!(*ctx.events.borrow(), [Map(4), Map(2), Release(12), Release(14)]);
        let mut ctx = DriverCtx::new(dev);
        ctx.fail_len = Some(11);
        ctx.fail_release = Some(12);
        assert_eq!(Transport::map(&ctx, &dev).err(), Some(VirtioError::Ctx(12)));
        assert_eq!(*ctx.events.borrow(), [Map(4), Map(2), Map(1), Release(11), Release(12), Release(14)]);
    }

    #[test]
    fn pci_range_uses_the_selected_bar_and_wide_arithmetic() {
        use Event::*;
        for (off, len) in [(0xff4, 13), (0xff8, 12), (u32::MAX - 3, 12)] {
            let mut dev = Dev::split();
            dev.words[31] = off;
            dev.words[32] = len;
            let ctx = DriverCtx::new(dev);
            assert_eq!(Transport::map(&ctx, &dev).err(), Some(VirtioError::StructBeyondBar {
                cap: 4, off, len, size: 4096,
            }));
            assert_eq!(*ctx.events.borrow(), [
                Map(4), Map(2), Map(1), Map(3), Release(11), Release(12), Release(13), Release(14),
            ]);
        }
        let mut dev = Dev::split();
        dev.words[31] = 0xff4;
        dev.words[32] = 12;
        let ctx = DriverCtx::new(dev);
        let result = Transport::map(&ctx, &dev).and_then(|t| t.windows.release(&ctx));
        // Verify release even when the boundary fixture is mutated to fail.
        assert_eq!(*ctx.events.borrow(), [
            Map(4), Map(2), Map(1), Map(3), Release(11), Release(12), Release(13), Release(14),
        ]);
        assert_eq!(result, Ok(()), "events={:?}", ctx.events.borrow());
        dev.words[7] = dev.words[6]; // physical alias of BAR2
        let ctx = DriverCtx::new(dev);
        assert_eq!(Transport::map(&ctx, &dev).err(), Some(VirtioError::BadBar(3)));
        assert_eq!(*ctx.events.borrow(), [
            Map(4), Map(2), Map(1), Map(3), Release(11), Release(12), Release(13), Release(14),
        ]);
    }
}
