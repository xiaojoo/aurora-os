use core::cell::{Cell, RefCell};

use crate::filesystem::aurorafs::{self, BlockStore};
use crate::filesystem::vfs::{Block, BlockError, DiskKey, SECTOR_BYTES};
use crate::ktest;
use host_aurorafs::{encode_slot, SelectionReason, Slot, StoreError, Superblock};

struct TestDisk {
    bytes: RefCell<[u8; SECTOR_BYTES * 2]>,
    flushes: Cell<u32>,
    fail_flush: Cell<bool>,
}

impl TestDisk {
    fn new() -> Self {
        Self { bytes: RefCell::new([0u8; SECTOR_BYTES * 2]), flushes: Cell::new(0), fail_flush: Cell::new(false) }
    }
}

impl Block for TestDisk {
    fn read_sectors(&self, lba: u64, dst: &mut [u8]) -> Result<(), BlockError> {
        let start = lba as usize * SECTOR_BYTES;
        let end = start + dst.len();
        let bytes = self.bytes.borrow();
        let source = bytes.get(start..end).ok_or(BlockError::Refused)?;
        dst.copy_from_slice(source);
        Ok(())
    }

    fn write_sectors(&self, lba: u64, src: &[u8]) -> Result<(), BlockError> {
        let start = lba as usize * SECTOR_BYTES;
        let end = start + src.len();
        let mut bytes = self.bytes.borrow_mut();
        let target = bytes.get_mut(start..end).ok_or(BlockError::Refused)?;
        target.copy_from_slice(src);
        Ok(())
    }

    fn flush(&self) -> Result<(), BlockError> {
        self.flushes.set(self.flushes.get() + 1);
        if self.fail_flush.get() { Err(BlockError::NotSettled) } else { Ok(()) }
    }

    fn disk_key(&self) -> DiskKey {
        DiskKey::Mem
    }
}

fn t_aurorafs_store() -> bool {
    let disk = TestDisk::new();
    let older = Superblock {
        feature_flags: 0x5a5a,
        generation: 7,
        root_lba: 0x1234,
        root_generation: 7,
        snapshot_id: 0x8877,
        snapshot_parent: 0,
    };
    let mut seed = [0u8; SECTOR_BYTES];
    if encode_slot(&older, &mut seed).is_err() || disk.write_sectors(0, &seed).is_err() {
        crate::log_fatal!("aurorafs-store: 种子槽写入失败");
        return false;
    }
    let store = BlockStore::new(&disk, 0, 1);
    let current = match aurorafs::read_latest(&store) {
        Ok(value) => value,
        Err(error) => {
            crate::log_fatal!("aurorafs-store: 初读失败 {:?}", error);
            return false;
        }
    };
    let next = Superblock { generation: 8, root_lba: 0x9999, ..older };
    let published = aurorafs::publish_root(&store, &current, &next);
    let published_ok = matches!(published, Ok(value) if value.slot == Slot::B && value.reason == SelectionReason::Latest);
    let flush_after_publish = disk.flushes.get();
    let selected = aurorafs::read_latest(&store);
    let selected_ok = matches!(selected, Ok(value) if value.slot == Slot::B && value.superblock.generation == 8);
    let current_after_publish = match &published {
        Ok(value) => *value,
        Err(_) => current,
    };
    disk.fail_flush.set(true);
    let failed = aurorafs::publish_root(&store, &current_after_publish, &Superblock { generation: 9, ..next });
    let failure_ok = matches!(failed, Err(StoreError::Io(BlockError::NotSettled)));
    let ok = published_ok && flush_after_publish == 1 && selected_ok && failure_ok;
    crate::log_info!(
        "aurorafs-store: 发布={} flush={} 选择={} 失败不伪提交={} ⇒ {}",
        published_ok, flush_after_publish, selected_ok, failure_ok, ok
    );
    if !ok {
        crate::log_fatal!("aurorafs-store: 判据不成立");
    }
    ok
}

ktest!(KT_AURORAFS_STORE, t_aurorafs_store);
