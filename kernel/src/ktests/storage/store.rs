//! ADR-897（S3.3）：在 AHCI 口 3 的 GPT 根分区上做 `.aurpkg` 批事务安装、
//! 校验回读、旧代保留，以及“写盘中途注入失败 ⇒ 旧根不变 ⇒ 重启后重试成功”的真盘取证。
//!
//! 本用例自足：先把 `INSTALL_TARGET` 的口 3 盘根分区（LBA 6144..8191）重新格式化为
//! AuroraFS 新卷，再读取 `kernel/fixtures/store-demo.aurpkg`（ADR-895 D9 夹具）。

use core::cell::Cell;

use aurorafs_mkfs::{write_format, SectorIo, VOLUME_BLOCKS};
use aurorafs_pkg::{EntryKind as PkgEntryKind, Package, TEST_ANCHOR};
use host_aurorafs::alloc::{AllocatorRecord, CowAllocator};
use host_aurorafs::btree::NodeAllocator;
use host_aurorafs::namespace::{decode_manifest, EntryKind, Namespace};
use host_aurorafs::write::{execute_install, InstallEntry, Installed, InstallStep, INSTALL_STEPS, MAX_INSTALL_ENTRIES};
use host_aurorafs::{BlockData, DataStore, RecordStore, Slot, Store, SLOT_BYTES};

use crate::filesystem::vfs::{AhciDisk, Block, BlockError, Partition, PartitionView, SECTOR_BYTES};

const STORE_PORT: u8 = 3;
const ROOT_FIRST: u64 = 6144;
const ROOT_SECTORS: u64 = 2048;
const STORE_DEMO_PKG: &[u8] = include_bytes!("../../../fixtures/store-demo.aurpkg");

fn slot_lba(slot: Slot) -> u64 {
    match slot {
        Slot::A => 0,
        Slot::B => 1,
    }
}

fn record_lba(slot: Slot) -> u64 {
    match slot {
        Slot::A => 2,
        Slot::B => 3,
    }
}

struct PartIo<'a> {
    part: &'a PartitionView<'a>,
}

impl SectorIo for PartIo<'_> {
    type Error = BlockError;
    fn write_sector(&mut self, lba: u64, bytes: &[u8; SECTOR_BYTES]) -> Result<(), BlockError> {
        self.part.write_sectors(lba, bytes)
    }
    fn flush(&mut self) -> Result<(), BlockError> {
        self.part.flush()
    }
}

struct PartStore<'a> {
    part: &'a PartitionView<'a>,
}

impl BlockData for PartStore<'_> {
    type Error = BlockError;
    fn read_data(&self, lba: u64, bytes: &mut [u8]) -> Result<(), BlockError> {
        if bytes.is_empty() || bytes.len() % SECTOR_BYTES != 0 {
            return Err(BlockError::Refused);
        }
        self.part.read_sectors(lba, bytes)
    }
    fn write_data(&self, lba: u64, bytes: &[u8]) -> Result<(), BlockError> {
        if bytes.is_empty() || bytes.len() % SECTOR_BYTES != 0 {
            return Err(BlockError::Refused);
        }
        self.part.write_sectors(lba, bytes)
    }
}

impl Store for PartStore<'_> {
    fn read_slot(&self, slot: Slot) -> Result<[u8; SLOT_BYTES], BlockError> {
        let mut bytes = [0u8; SLOT_BYTES];
        self.part.read_sectors(slot_lba(slot), &mut bytes)?;
        Ok(bytes)
    }
    fn write_slot(&self, slot: Slot, bytes: &[u8; SLOT_BYTES]) -> Result<(), BlockError> {
        self.part.write_sectors(slot_lba(slot), bytes)
    }
    fn flush(&self) -> Result<(), BlockError> {
        self.part.flush()
    }
}

impl RecordStore for PartStore<'_> {
    fn read_record_slot(&self, slot: Slot) -> Result<[u8; SLOT_BYTES], BlockError> {
        let mut bytes = [0u8; SLOT_BYTES];
        self.part.read_sectors(record_lba(slot), &mut bytes)?;
        Ok(bytes)
    }
    fn write_record_slot(&self, slot: Slot, bytes: &[u8; SLOT_BYTES]) -> Result<(), BlockError> {
        self.part.write_sectors(record_lba(slot), bytes)
    }
}

impl DataStore for PartStore<'_> {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FaultError {
    Disk(BlockError),
    Injected,
}

struct FaultStore<'a> {
    inner: &'a PartStore<'a>,
    writes_left: Cell<u32>,
}

impl FaultStore<'_> {
    fn consume(&self) -> Result<(), FaultError> {
        let left = self.writes_left.get();
        if left == 0 {
            return Err(FaultError::Injected);
        }
        self.writes_left.set(left - 1);
        Ok(())
    }
}

impl BlockData for FaultStore<'_> {
    type Error = FaultError;
    fn read_data(&self, lba: u64, bytes: &mut [u8]) -> Result<(), FaultError> {
        self.inner.read_data(lba, bytes).map_err(FaultError::Disk)
    }
    fn write_data(&self, lba: u64, bytes: &[u8]) -> Result<(), FaultError> {
        self.consume()?;
        self.inner.write_data(lba, bytes).map_err(FaultError::Disk)
    }
}

impl Store for FaultStore<'_> {
    fn read_slot(&self, slot: Slot) -> Result<[u8; SLOT_BYTES], FaultError> {
        self.inner.read_slot(slot).map_err(FaultError::Disk)
    }
    fn write_slot(&self, slot: Slot, bytes: &[u8; SLOT_BYTES]) -> Result<(), FaultError> {
        self.consume()?;
        self.inner.write_slot(slot, bytes).map_err(FaultError::Disk)
    }
    fn flush(&self) -> Result<(), FaultError> {
        self.inner.flush().map_err(FaultError::Disk)
    }
}

impl RecordStore for FaultStore<'_> {
    fn read_record_slot(&self, slot: Slot) -> Result<[u8; SLOT_BYTES], FaultError> {
        self.inner.read_record_slot(slot).map_err(FaultError::Disk)
    }
    fn write_record_slot(&self, slot: Slot, bytes: &[u8; SLOT_BYTES]) -> Result<(), FaultError> {
        self.consume()?;
        self.inner.write_record_slot(slot, bytes).map_err(FaultError::Disk)
    }
}

impl DataStore for FaultStore<'_> {}

struct StoreAlloc(CowAllocator<2048>);

impl NodeAllocator for StoreAlloc {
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

fn payload_matches(store: &PartStore<'_>, data_lba: u64, expected: &[u8]) -> bool {
    let mut off = 0usize;
    let mut lba = data_lba + 1;
    let mut sector = [0u8; SLOT_BYTES];
    while off < expected.len() {
        if store.read_data(lba, &mut sector).is_err() {
            return false;
        }
        let take = (expected.len() - off).min(SLOT_BYTES);
        if sector[..take] != expected[off..off + take] {
            return false;
        }
        off += take;
        lba += 1;
    }
    true
}

fn copy_entries<'a>(pkg: &Package<'a>) -> ([InstallEntry<'a>; MAX_INSTALL_ENTRIES], usize, u64) {
    let mut entries = [InstallEntry { path: b"", data: b"", kind: EntryKind::Dir, mode: 0 }; MAX_INSTALL_ENTRIES];
    let mut blocks = 0u64;
    let mut count = 0usize;
    for (i, entry) in pkg.entries().iter().enumerate() {
        if i >= MAX_INSTALL_ENTRIES {
            break;
        }
        let kind = match entry.kind {
            PkgEntryKind::File => EntryKind::File,
            PkgEntryKind::Dir => EntryKind::Dir,
        };
        entries[i] = InstallEntry { path: entry.path, data: entry.data, kind, mode: entry.mode };
        if kind == EntryKind::File {
            blocks += 1 + ((entry.data.len() + SLOT_BYTES - 1) / SLOT_BYTES) as u64;
        }
        count += 1;
    }
    (entries, count, blocks)
}

fn verify_installed(
    store: &PartStore<'_>,
    txn: &host_aurorafs::TransactionSelection,
    pkg: &Package<'_>,
    old_entry_count: u64,
) -> bool {
    let sb = txn.root.superblock;
    let ns = match Namespace::mount(store, sb.root_lba, sb.root_generation) {
        Ok(ns) => ns,
        Err(e) => {
            crate::log_fatal!("store-install: 新根挂载失败 {:?}", e);
            return false;
        }
    };
    if ns.entry_count() != old_entry_count + pkg.entries().len() as u64 {
        crate::log_fatal!("store-install: entry_count 不符 got={} want={}", ns.entry_count(), old_entry_count + pkg.entries().len() as u64);
        return false;
    }
    let mut ok = true;
    for entry in pkg.entries() {
        match ns.lookup_at(entry.path) {
            Ok(Some((_lba, ino))) => {
                if ino.path().map(|p| p.as_bytes() != entry.path).unwrap_or(true) {
                    ok = false;
                }
                match entry.kind {
                    PkgEntryKind::Dir => {
                        if ino.kind != EntryKind::Dir || ino.data_lba != 0 || ino.size_bytes != 0 {
                            ok = false;
                        }
                    }
                    PkgEntryKind::File => {
                        if ino.kind != EntryKind::File || ino.size_bytes as usize != entry.data.len() {
                            ok = false;
                        }
                        let mut hdr = [0u8; SLOT_BYTES];
                        if store.read_data(ino.data_lba, &mut hdr).is_err() {
                            ok = false;
                        } else if let Ok(decoded) = host_aurorafs::data::decode_header(&hdr) {
                            if decoded.generation != sb.root_generation || decoded.payload_bytes as usize != entry.data.len() {
                                ok = false;
                            }
                        } else {
                            ok = false;
                        }
                        if !payload_matches(store, ino.data_lba, entry.data) {
                            ok = false;
                        }
                    }
                }
            }
            _ => ok = false,
        }
    }
    ok
}

fn t_store_install() -> bool {
    let disk = AhciDisk { port: STORE_PORT };
    let part = PartitionView {
        inner: &disk,
        part: Partition { base: ROOT_FIRST, last: ROOT_FIRST + ROOT_SECTORS - 1 },
    };
    let mut io = PartIo { part: &part };
    if let Err(e) = write_format(VOLUME_BLOCKS, &mut io) {
        crate::log_fatal!("store-install: 格式化根分区失败 {:?}", e);
        return false;
    }
    crate::log_info!("store-install: 根分区格式化 LBA={}..={} blocks={}", ROOT_FIRST, ROOT_FIRST + ROOT_SECTORS - 1, VOLUME_BLOCKS);

    let store = PartStore { part: &part };
    let old_txn = match host_aurorafs::read_transaction(&store) {
        Ok(t) => t,
        Err(e) => {
            crate::log_fatal!("store-install: 读取格式化事务失败 {:?}", e);
            return false;
        }
    };
    let old_sb = old_txn.root.superblock;
    let old_slot = old_txn.root.slot;
    let old_slot_bytes = match store.read_slot(old_slot) {
        Ok(b) => b,
        Err(e) => {
            crate::log_fatal!("store-install: 读取旧槽失败 {:?}", e);
            return false;
        }
    };
    let mut manifest_bytes = [0u8; SLOT_BYTES];
    if store.read_data(old_sb.root_lba + 1, &mut manifest_bytes).is_err() {
        crate::log_fatal!("store-install: 读取旧 manifest 失败");
        return false;
    }
    let old_manifest = match decode_manifest(&manifest_bytes) {
        Ok(m) => m,
        Err(e) => {
            crate::log_fatal!("store-install: 旧 manifest 解码失败 {:?}", e);
            return false;
        }
    };
    let old_ns = match Namespace::mount(&store, old_sb.root_lba, old_sb.root_generation) {
        Ok(ns) => ns,
        Err(e) => {
            crate::log_fatal!("store-install: 旧根挂载失败 {:?}", e);
            return false;
        }
    };
    if old_ns.lookup_at(b"/").ok().flatten().is_none() {
        crate::log_fatal!("store-install: 新卷缺少根目录");
        return false;
    }

    let pkg = match Package::parse(STORE_DEMO_PKG, &TEST_ANCHOR) {
        Ok(p) => p,
        Err(e) => {
            crate::log_fatal!("store-install: 夹具包解析失败 {:?}", e);
            return false;
        }
    };
    let (entries, count, expected_blocks) = copy_entries(&pkg);
    if count != 6 {
        crate::log_fatal!("store-install: 夹具条目数不符 count={}", count);
        return false;
    }
    crate::log_info!(
        "store-install: pkg bytes={} name={:?} release={} entries={} data_blocks={}",
        STORE_DEMO_PKG.len(), pkg.name(), pkg.release(), count, expected_blocks
    );

    let mut alloc = StoreAlloc(CowAllocator::new());
    if alloc.0.restore_record(old_txn.allocator).is_err() {
        crate::log_fatal!("store-install: 旧分配器恢复失败");
        return false;
    }
    let mut tree = old_manifest.btree_root_lba;
    let mut txn = old_txn;
    let rec = alloc.0.record();
    let installed: Installed = match execute_install(
        &store,
        &mut alloc,
        &mut tree,
        &mut txn,
        &entries[..count],
        rec,
        old_manifest.entry_count,
    ) {
        Ok(v) => v,
        Err(e) => {
            crate::log_fatal!("store-install: 首次安装失败 {:?}", e);
            return false;
        }
    };
    if installed.steps_done != INSTALL_STEPS.len() || installed.entries != count || installed.data_blocks != expected_blocks {
        crate::log_fatal!(
            "store-install: 安装结果不符 steps={} entries={} data_blocks={}/{}",
            installed.steps_done, installed.entries, installed.data_blocks, expected_blocks
        );
        return false;
    }
    if !matches!(INSTALL_STEPS.as_slice(), [InstallStep::Validate, InstallStep::AllocData, InstallStep::WriteData, InstallStep::AllocInodes, InstallStep::WriteInodes, InstallStep::InsertTree, InstallStep::AllocManifest, InstallStep::WriteManifest, InstallStep::FlushBeforePublish, InstallStep::PublishRoot, InstallStep::FlushAfterPublish]) {
        return false;
    }

    let new_txn = match host_aurorafs::read_transaction(&store) {
        Ok(t) => t,
        Err(e) => {
            crate::log_fatal!("store-install: 读取新事务失败 {:?}", e);
            return false;
        }
    };
    let new_sb = new_txn.root.superblock;
    let old_kept = store.read_slot(old_slot).map(|b| b == old_slot_bytes).unwrap_or(false)
        && Namespace::mount(&store, old_sb.root_lba, old_sb.root_generation)
            .ok()
            .and_then(|ns| ns.lookup_at(b"/pkgs").ok())
            .map(|v| v.is_none())
            .unwrap_or(false);
    let txn_ok = new_txn.root.slot != old_slot
        && new_sb.generation == old_sb.generation + 1
        && new_sb.root_generation == new_txn.allocator.generation;
    let readback_ok = verify_installed(&store, &new_txn, &pkg, old_manifest.entry_count);
    crate::log_info!(
        "store-install: 首次安装 steps={} entries={} data_blocks={} txn_ok={} old_kept={} readback={} gen={}->{} root_gen={} slot={:?}->{:?}",
        installed.steps_done, installed.entries, installed.data_blocks, txn_ok, old_kept, readback_ok,
        old_sb.generation, new_sb.generation, new_sb.root_generation, old_slot, new_txn.root.slot
    );

    // ---- 第二批次：写盘中途注入失败 ⇒ 不发布；重启读回旧根；重试成功。
    let fail_entries = [
        InstallEntry { path: b"/upgrade", data: b"", kind: EntryKind::Dir, mode: 0 },
        InstallEntry { path: b"/upgrade/note.txt", data: b"rollback-me", kind: EntryKind::File, mode: 0 },
    ];
    let mut manifest2_bytes = [0u8; SLOT_BYTES];
    if store.read_data(new_sb.root_lba + 1, &mut manifest2_bytes).is_err() {
        return false;
    }
    let manifest2 = match decode_manifest(&manifest2_bytes) {
        Ok(m) => m,
        Err(_) => return false,
    };
    let mut alloc2 = StoreAlloc(CowAllocator::new());
    if alloc2.0.restore_record(new_txn.allocator).is_err() {
        return false;
    }
    let mut tree2 = manifest2.btree_root_lba;
    let mut txn2 = new_txn;
    let rec2 = alloc2.0.record();
    let fault = FaultStore { inner: &store, writes_left: Cell::new(2) };
    let failed = execute_install(
        &fault,
        &mut alloc2,
        &mut tree2,
        &mut txn2,
        &fail_entries,
        rec2,
        manifest2.entry_count,
    );
    let fault_failed = failed.is_err();
    let after_fail = match host_aurorafs::read_transaction(&store) {
        Ok(t) => t,
        Err(_) => return false,
    };
    let fail_kept_old = after_fail.root.slot == new_txn.root.slot
        && after_fail.root.superblock == new_sb
        && after_fail.allocator == new_txn.allocator;
    let invisible = Namespace::mount(&store, new_sb.root_lba, new_sb.root_generation)
        .ok()
        .and_then(|ns| ns.lookup_at(b"/upgrade").ok())
        .map(|v| v.is_none())
        .unwrap_or(false);
    crate::log_info!(
        "store-install: 故障注入 failed={} fail_kept_old={} 中断批次不可见={}",
        fault_failed, fail_kept_old, invisible
    );

    // 重启（从盘上旧根恢复 allocator/tree）后重试同一批。
    let mut alloc3 = StoreAlloc(CowAllocator::new());
    if alloc3.0.restore_record(after_fail.allocator).is_err() {
        return false;
    }
    let mut manifest3_bytes = [0u8; SLOT_BYTES];
    if store.read_data(after_fail.root.superblock.root_lba + 1, &mut manifest3_bytes).is_err() {
        return false;
    }
    let manifest3 = match decode_manifest(&manifest3_bytes) {
        Ok(m) => m,
        Err(_) => return false,
    };
    let mut tree3 = manifest3.btree_root_lba;
    let mut txn3 = after_fail;
    let rec3 = alloc3.0.record();
    let retried = execute_install(&store, &mut alloc3, &mut tree3, &mut txn3, &fail_entries, rec3, manifest3.entry_count);
    let retry_ok = retried.is_ok();
    let final_txn = match host_aurorafs::read_transaction(&store) {
        Ok(t) => t,
        Err(_) => return false,
    };
    let final_sb = final_txn.root.superblock;
    let final_ok = retry_ok
        && final_txn.root.slot != new_txn.root.slot
        && final_sb.generation == new_sb.generation + 1
        && final_sb.root_generation == final_txn.allocator.generation
        && Namespace::mount(&store, final_sb.root_lba, final_sb.root_generation)
            .ok()
            .map(|ns| {
                let has_note = ns.lookup_at(b"/upgrade/note.txt").ok().flatten()
                    .map(|(_, ino)| ino.data_lba != 0 && payload_matches(&store, ino.data_lba, b"rollback-me"))
                    .unwrap_or(false);
                let has_pkg = ns.lookup_at(b"/pkgs/demo/share/readme.txt").ok().flatten().is_some();
                has_note && has_pkg
            })
            .unwrap_or(false);
    crate::log_info!(
        "store-install: 重启重试 retry_ok={} final_ok={} final_gen={} final_root_gen={} slot={:?}",
        retry_ok, final_ok, final_sb.generation, final_sb.root_generation, final_txn.root.slot
    );

    let ok = txn_ok && old_kept && readback_ok && fault_failed && fail_kept_old && invisible && final_ok;
    crate::log_info!(
        "store-install: 判据 首次={} 旧代={} 回读={} 注入失败={} 失败保留旧根={} 失败不可见={} 重启重试={} ⇒ {}",
        txn_ok, old_kept, readback_ok, fault_failed, fail_kept_old, invisible, final_ok, ok
    );
    if ok {
        crate::log_info!("store-install: PASS");
    } else {
        crate::log_fatal!("store-install: FAIL");
    }
    ok
}

#[used]
#[link_section = ".ktests_late"]
static KT_STORE_INSTALL: crate::ktest::KTest = crate::ktest::KTest {
    name: stringify!(t_store_install),
    run: t_store_install,
};