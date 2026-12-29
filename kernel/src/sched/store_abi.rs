//! ADR-900（S3.3）：Ring3 `.aurpkg` 安装 ABI（127 号）。
//!
//! 127 `store_install(device, root_lba, pkg_ptr, pkg_len) -> 0`：
//! - 权限：与块设备写/刷一致，要 `CAP_DEV|CAP_WRITE`；
//! - 设备号同 122–125（AHCI 口 / virtio-blk 槽 / NVMe）；
//! - `root_lba` 是 AuroraFS 卷在该设备上的起始绝对 LBA；
//! - 包必须通过 `aurorafs_pkg::Package::parse`（含 `TEST_ANCHOR` 开发锚点验签，
//!   不是生产信任锚），整批走 `host_aurorafs::write::execute_install` 的 COW 事务：
//!   任何一步失败在 `PublishRoot` 之前返回错误，旧根保持可见。
//!
//! 用户包缓冲经 `Scratch<[u8; 65536]>`（32 KiB–101 KiB 静态一次性缓冲的既有形状，
//! ADR-760）整段拷入，不占内核栈、不走 2048 字节堆上限。首版产品上限 64 KiB，
//! 超过直接 `-EINVAL`，不静默截断。

use aurorafs_mkfs::{SectorIo, VOLUME_BLOCKS};
use aurorafs_pkg::Package;
use host_aurorafs::alloc::{AllocatorRecord, CowAllocator};
use host_aurorafs::btree::NodeAllocator;
use host_aurorafs::namespace::{decode_manifest, EntryKind, Namespace};
use host_aurorafs::write::{execute_install, InstallEntry, InstallStep, INSTALL_STEPS, MAX_INSTALL_ENTRIES};
use host_aurorafs::{BlockData, DataStore, RecordStore, Slot, Store, SLOT_BYTES};

use super::user::{blk_backend, blk_privileged, copy_from_user, BlkBackend, COPY_MAX, E_FAULT, E_INVALID, E_IO};
use crate::filesystem::vfs::SECTOR_BYTES;

/// 首版产品安装缓冲上限（与 `user/aurora-tools` 的 `PKG_BUF` 对齐）。
pub const STORE_PKG_MAX: usize = 65536;

static STORE_PKG: crate::scratch::Scratch<[u8; STORE_PKG_MAX]> =
    crate::scratch::Scratch::new([0u8; STORE_PKG_MAX]);

#[derive(Clone, Copy)]
struct DevIo {
    dev: BlkBackend,
    base: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DevError {
    Io,
    Refused,
}

impl DevIo {
    fn read_sector(&self, lba: u64) -> Result<[u8; SECTOR_BYTES], DevError> {
        let Some(at) = self.base.checked_add(lba) else { return Err(DevError::Io) };
        let mut buf = [0u8; SECTOR_BYTES];
        let ok = match self.dev {
            BlkBackend::Ahci(port) => crate::driver::ahci::read_bytes(port, at, &mut buf).is_ok(),
            BlkBackend::Virtio(i) => crate::driver::virtio::read_block_at(i, at, &mut buf).is_ok(),
            BlkBackend::Nvme => {
                #[cfg(feature = "nvme")]
                {
                    crate::driver::nvme::read_lba(at, &mut buf).is_ok()
                }
                #[cfg(not(feature = "nvme"))]
                {
                    false
                }
            }
        };
        if ok { Ok(buf) } else { Err(DevError::Io) }
    }

    fn write_sector(&self, lba: u64, bytes: &[u8; SECTOR_BYTES]) -> Result<(), DevError> {
        let Some(at) = self.base.checked_add(lba) else { return Err(DevError::Io) };
        let ok = match self.dev {
            BlkBackend::Ahci(port) => crate::driver::ahci::write_bytes(port, at, bytes).is_ok(),
            BlkBackend::Virtio(i) => crate::driver::virtio::write_block_at(i, at, bytes).is_ok(),
            BlkBackend::Nvme => {
                #[cfg(feature = "nvme")]
                {
                    crate::driver::nvme::write_lba(at, bytes).is_ok()
                }
                #[cfg(not(feature = "nvme"))]
                {
                    false
                }
            }
        };
        if ok { Ok(()) } else { Err(DevError::Io) }
    }

    fn flush_dev(&self) -> Result<(), DevError> {
        let ok = match self.dev {
            BlkBackend::Ahci(port) => crate::driver::ahci::flush(port).is_ok(),
            BlkBackend::Virtio(i) => crate::driver::virtio::flush_block_at(i).is_ok(),
            BlkBackend::Nvme => {
                #[cfg(feature = "nvme")]
                {
                    crate::driver::nvme::flush().is_ok()
                }
                #[cfg(not(feature = "nvme"))]
                {
                    false
                }
            }
        };
        if ok { Ok(()) } else { Err(DevError::Io) }
    }
}

impl SectorIo for DevIo {
    type Error = DevError;
    fn write_sector(&mut self, lba: u64, bytes: &[u8; SECTOR_BYTES]) -> Result<(), DevError> {
        DevIo::write_sector(self, lba, bytes)
    }
    fn flush(&mut self) -> Result<(), DevError> {
        DevIo::flush_dev(self)
    }
}

impl BlockData for DevIo {
    type Error = DevError;
    fn read_data(&self, lba: u64, bytes: &mut [u8]) -> Result<(), DevError> {
        if bytes.is_empty() || bytes.len() % SECTOR_BYTES != 0 {
            return Err(DevError::Refused);
        }
        let mut off = 0usize;
        while off < bytes.len() {
            let sec = self.read_sector(lba + (off / SECTOR_BYTES) as u64)?;
            bytes[off..off + SECTOR_BYTES].copy_from_slice(&sec);
            off += SECTOR_BYTES;
        }
        Ok(())
    }
    fn write_data(&self, lba: u64, bytes: &[u8]) -> Result<(), DevError> {
        if bytes.is_empty() || bytes.len() % SECTOR_BYTES != 0 {
            return Err(DevError::Refused);
        }
        let mut off = 0usize;
        while off < bytes.len() {
            let mut sec = [0u8; SECTOR_BYTES];
            sec.copy_from_slice(&bytes[off..off + SECTOR_BYTES]);
            self.write_sector(lba + (off / SECTOR_BYTES) as u64, &sec)?;
            off += SECTOR_BYTES;
        }
        Ok(())
    }
}

impl Store for DevIo {
    fn read_slot(&self, slot: Slot) -> Result<[u8; SLOT_BYTES], DevError> {
        self.read_sector(match slot { Slot::A => 0, Slot::B => 1 })
    }
    fn write_slot(&self, slot: Slot, bytes: &[u8; SLOT_BYTES]) -> Result<(), DevError> {
        self.write_sector(match slot { Slot::A => 0, Slot::B => 1 }, bytes)
    }
    fn flush(&self) -> Result<(), DevError> {
        self.flush_dev()
    }
}

impl RecordStore for DevIo {
    fn read_record_slot(&self, slot: Slot) -> Result<[u8; SLOT_BYTES], DevError> {
        self.read_sector(match slot { Slot::A => 2, Slot::B => 3 })
    }
    fn write_record_slot(&self, slot: Slot, bytes: &[u8; SLOT_BYTES]) -> Result<(), DevError> {
        self.write_sector(match slot { Slot::A => 2, Slot::B => 3 }, bytes)
    }
}

impl DataStore for DevIo {}

struct DevAlloc(CowAllocator<2048>);

impl NodeAllocator for DevAlloc {
    type Error = host_aurorafs::alloc::AllocError;
    fn allocate(&mut self) -> Result<u64, Self::Error> {
        self.0.allocate(1).map(|a| u64::from(a.start))
    }
    fn allocate_run(&mut self, count: u64) -> Result<u64, Self::Error> {
        let n = u32::try_from(count).map_err(|_| host_aurorafs::alloc::AllocError::InvalidCount)?;
        self.0.allocate(n).map(|a| u64::from(a.start))
    }
    fn record(&self) -> Option<AllocatorRecord> {
        Some(self.0.record())
    }
    fn record_for_publish(&self) -> Option<AllocatorRecord> {
        Some(self.0.record_for_publish())
    }
}

/// 在已经格式化好的 AuroraFS 根卷上安装一个 `.aurpkg`（整批一次 COW 发布）。
/// 返回安装条目数（>0）；失败由调用方映射为 ABI 错误码。
pub(crate) fn install_package(dev_id: u64, root_lba: u64, pkg_bytes: &[u8]) -> Result<usize, &'static str> {
    let Some(dev) = blk_backend(dev_id) else { return Err("bad-dev") };
    if pkg_bytes.is_empty() || pkg_bytes.len() > STORE_PKG_MAX {
        return Err("bad-len");
    }
    if root_lba == 0 || root_lba.checked_add(u64::from(VOLUME_BLOCKS)).is_none() {
        return Err("bad-root");
    }
    let pkg = Package::parse(pkg_bytes, &aurorafs_pkg::TEST_ANCHOR).map_err(|_| "bad-pkg")?;
    let io = DevIo { dev, base: root_lba };
    let old_txn = host_aurorafs::read_transaction(&io).map_err(|_| "read-txn")?;
    let old_sb = old_txn.root.superblock;
    let mut manifest_bytes = [0u8; SLOT_BYTES];
    io.read_data(old_sb.root_lba.checked_add(1).ok_or("manifest")?, &mut manifest_bytes)
        .map_err(|_| "read-manifest")?;
    let manifest = decode_manifest(&manifest_bytes).map_err(|_| "decode-manifest")?;
    // 先确认旧根可挂载（根目录存在），拒绝把包安装到未格式化/损坏卷。
    let ns = Namespace::mount(&io, old_sb.root_lba, old_sb.root_generation).map_err(|_| "mount")?;
    if ns.lookup_at(b"/").ok().flatten().is_none() {
        return Err("no-root");
    }
    let mut entries = [InstallEntry { path: b"", data: b"", kind: EntryKind::Dir, mode: 0 }; MAX_INSTALL_ENTRIES];
    let mut count = 0usize;
    for (i, entry) in pkg.entries().iter().enumerate() {
        if i >= MAX_INSTALL_ENTRIES {
            break;
        }
        let kind = match entry.kind {
            aurorafs_pkg::EntryKind::File => EntryKind::File,
            aurorafs_pkg::EntryKind::Dir => EntryKind::Dir,
        };
        entries[i] = InstallEntry { path: entry.path, data: entry.data, kind, mode: entry.mode };
        count += 1;
    }
    if count == 0 {
        return Err("empty");
    }
    let mut alloc = DevAlloc(CowAllocator::new());
    alloc.0.restore_record(old_txn.allocator).map_err(|_| "restore-alloc")?;
    let mut tree = manifest.btree_root_lba;
    let mut txn = old_txn;
    let rec = alloc.0.record();
    let installed = execute_install(&io, &mut alloc, &mut tree, &mut txn, &entries[..count], rec, manifest.entry_count)
        .map_err(|_| "install")?;
    if installed.steps_done != INSTALL_STEPS.len() || installed.entries != count {
        return Err("incomplete");
    }
    if !matches!(INSTALL_STEPS.as_slice(), [
        InstallStep::Validate, InstallStep::AllocData, InstallStep::WriteData,
        InstallStep::AllocInodes, InstallStep::WriteInodes, InstallStep::InsertTree,
        InstallStep::AllocManifest, InstallStep::WriteManifest, InstallStep::FlushBeforePublish,
        InstallStep::PublishRoot, InstallStep::FlushAfterPublish,
    ]) {
        return Err("steps");
    }
    Ok(count)
}

/// 127（ADR-900）：`store_install(device, root_lba, pkg_ptr, pkg_len) -> 0 | -errno`。
#[inline(never)]
pub(super) fn sys_store_install(frame: &crate::arch::x86_64::trap::TrapFrame) -> u64 {
    if let Err(e) = blk_privileged(true) {
        crate::log_info!("store-install: 权限拒绝 e={}", e);
        return e;
    }
    let len = frame.r10 as usize;
    if len == 0 || len > STORE_PKG_MAX {
        crate::log_info!("store-install: 长度非法 len={}", len);
        return E_INVALID;
    }
    let ptr = frame.rdx;
    let fault = {
        let mut fault_off = usize::MAX;
        let res = STORE_PKG.with(|buf| {
            // copy_from_user 单次上限 COPY_MAX=4096，按 4 KiB 分段拷入整块静态缓冲。
            let mut off = 0usize;
            while off < len {
                let end = (off + COPY_MAX).min(len);
                match copy_from_user(ptr + off as u64, &mut buf[off..end]) {
                    Ok(n) if n == end - off => {}
                    Ok(_) | Err(_) => {
                        fault_off = off;
                        return None;
                    }
                }
                off = end;
            }
            Some(install_package(frame.rdi, frame.rsi, &buf[..len]))
        });
        match res {
            Some(Some(r)) => r,
            _ => {
                crate::log_info!(
                    "store-install: 用户拷贝失败 ptr={:#x} len={} off={} scratch_none={}",
                    ptr, len, fault_off, res.is_none()
                );
                return E_FAULT;
            }
        }
    };
    let result = fault;
    match result {
        Ok(count) => count as u64,
        Err(reason) => {
            crate::log_info!("store-install: 失败 reason={}", reason);
            E_IO
        }
    }
}
